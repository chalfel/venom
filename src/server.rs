//! One event loop per thread, each a coil runtime with its own `SO_REUSEPORT`
//! listener and a task per connection. Threads share nothing but the routes,
//! a clock and the flag that says to stop.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use coil::{Handle, Runtime, TcpListener, TcpStream};

use crate::request::{Method, Parsed, Request, parse};
use crate::response::{DATE_LEN, Response, http_date};
use crate::router::Router;
use crate::signals;

const INITIAL_BUFFER: usize = 16 * 1024;
const MAX_HEAD: usize = 64 * 1024;
/// Once this much output is waiting, it is sent before more requests are answered.
const HIGH_WATER: usize = 256 * 1024;
/// How many pairs of buffers a thread keeps for its next connections.
const SPARE_BUFFERS: usize = 1024;

const BAD_REQUEST: &[u8] = b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
const TOO_LARGE: &[u8] =
    b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";

/// What an async handler gives: its work, which may borrow from its `Scope`.
pub type Pending<'a> = Pin<Box<dyn Future<Output = ()> + 'a>>;

/// What an async handler gets.
pub struct Scope<'a, S> {
    pub request: &'a Request<'a>,
    pub response: Response<'a>,
    /// This thread's state.
    pub state: &'a S,
    /// This thread's runtime, for sleeping, spawning and connecting.
    pub handle: &'a Handle,
}

/// How a route is answered. `S` is the state that each thread keeps.
pub enum Handler<S> {
    /// Answers at once, with no allocation.
    Sync(fn(&Request<'_>, &mut Response<'_>, &S)),
    /// May wait, as for a database. Other connections go on meanwhile.
    Async(fn(Scope<'_, S>) -> Pending<'_>),
}

impl<S> Clone for Handler<S> {
    fn clone(&self) -> Handler<S> {
        *self
    }
}

impl<S> Copy for Handler<S> {}

fn not_found<S>(_request: &Request<'_>, response: &mut Response<'_>, _state: &S) {
    response.status(404);
}

fn no_state(_handle: &Handle) {}

pub struct App<S> {
    router: Router<Handler<S>>,
    make: fn(&Handle) -> S,
    threads: usize,
    max_body: usize,
    max_connections: usize,
    timeout: Duration,
    grace: Duration,
}

/// What the threads share.
struct Shared<S> {
    router: Router<Handler<S>>,
    make: fn(&Handle) -> S,
    max_body: usize,
    max_connections: usize,
    timeout: Duration,
    grace: Duration,
    /// Seconds since the Unix epoch, kept by one thread for all.
    clock: AtomicU64,
    stop: AtomicBool,
}

/// What the tasks of one thread share.
struct Worker<S> {
    shared: Arc<Shared<S>>,
    handle: Handle,
    state: S,
    /// Input and output buffers of connections that have ended.
    buffers: RefCell<Vec<(Vec<u8>, Vec<u8>)>>,
    connections: Cell<usize>,
    /// How many connections are in the middle of a request.
    busy: Cell<usize>,
    is_stopping: Cell<bool>,
    seconds: Cell<u64>,
    date: Cell<[u8; DATE_LEN]>,
}

fn now() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_secs(),
        Err(_) => 0,
    }
}

impl App<()> {
    /// An app whose handlers share no state.
    pub fn new() -> App<()> {
        App::with_state(no_state)
    }
}

impl<S: 'static> App<S> {
    /// An app in which each thread calls `make` once, and hands the result to
    /// every handler it runs. The state never leaves its thread, so it needs
    /// no locks: a pool of database connections fits here.
    pub fn with_state(make: fn(&Handle) -> S) -> App<S> {
        App {
            router: Router::new(Handler::Sync(not_found)),
            make,
            threads: 0,
            max_body: 1024 * 1024,
            max_connections: 16 * 1024,
            timeout: Duration::from_secs(30),
            grace: Duration::from_secs(10),
        }
    }

    pub fn route(mut self, method: Method, pattern: &str, handler: Handler<S>) -> App<S> {
        self.router.add(method, pattern.as_bytes(), handler);
        self
    }

    pub fn get(self, pattern: &str, handler: fn(&Request<'_>, &mut Response<'_>, &S)) -> App<S> {
        self.route(Method::Get, pattern, Handler::Sync(handler))
    }

    pub fn post(self, pattern: &str, handler: fn(&Request<'_>, &mut Response<'_>, &S)) -> App<S> {
        self.route(Method::Post, pattern, Handler::Sync(handler))
    }

    pub fn put(self, pattern: &str, handler: fn(&Request<'_>, &mut Response<'_>, &S)) -> App<S> {
        self.route(Method::Put, pattern, Handler::Sync(handler))
    }

    pub fn patch(self, pattern: &str, handler: fn(&Request<'_>, &mut Response<'_>, &S)) -> App<S> {
        self.route(Method::Patch, pattern, Handler::Sync(handler))
    }

    pub fn delete(self, pattern: &str, handler: fn(&Request<'_>, &mut Response<'_>, &S)) -> App<S> {
        self.route(Method::Delete, pattern, Handler::Sync(handler))
    }

    pub fn get_async(self, pattern: &str, handler: fn(Scope<'_, S>) -> Pending<'_>) -> App<S> {
        self.route(Method::Get, pattern, Handler::Async(handler))
    }

    pub fn post_async(self, pattern: &str, handler: fn(Scope<'_, S>) -> Pending<'_>) -> App<S> {
        self.route(Method::Post, pattern, Handler::Async(handler))
    }

    pub fn put_async(self, pattern: &str, handler: fn(Scope<'_, S>) -> Pending<'_>) -> App<S> {
        self.route(Method::Put, pattern, Handler::Async(handler))
    }

    pub fn patch_async(self, pattern: &str, handler: fn(Scope<'_, S>) -> Pending<'_>) -> App<S> {
        self.route(Method::Patch, pattern, Handler::Async(handler))
    }

    pub fn delete_async(self, pattern: &str, handler: fn(Scope<'_, S>) -> Pending<'_>) -> App<S> {
        self.route(Method::Delete, pattern, Handler::Async(handler))
    }

    /// What answers a request that no route fits. The default is an empty 404.
    pub fn not_found(mut self, handler: fn(&Request<'_>, &mut Response<'_>, &S)) -> App<S> {
        self.router.set_not_found(Handler::Sync(handler));
        self
    }

    /// How many event loops to run. The default, 0, is one per processor.
    pub fn threads(mut self, count: usize) -> App<S> {
        self.threads = count;
        self
    }

    /// The largest request body that is accepted, in bytes. The default is 1 MiB.
    pub fn max_body(mut self, bytes: usize) -> App<S> {
        self.max_body = bytes;
        self
    }

    /// How many connections each thread keeps open. Past that, new ones are
    /// closed at once. The default is 16384.
    pub fn max_connections(mut self, count: usize) -> App<S> {
        self.max_connections = count;
        self
    }

    /// How long a client may take to send a whole request, counting the time
    /// that its connection sat idle before, and how long it may take to read
    /// a response. Past that, the connection is closed. The default is 30 seconds.
    pub fn timeout(mut self, duration: Duration) -> App<S> {
        self.timeout = duration;
        self
    }

    /// How long requests that are under way get to finish once the server is
    /// told to stop. The default is 10 seconds.
    pub fn grace(mut self, duration: Duration) -> App<S> {
        self.grace = duration;
        self
    }

    /// Serves on every interface until the process gets `SIGINT` or `SIGTERM`.
    /// Then it stops accepting, lets the requests that are under way finish,
    /// and returns 0. If a listener can't start, it returns the negated error
    /// number.
    ///
    /// Call it before the program starts any thread: otherwise the signals
    /// can't be subscribed to, and they end the process as usual.
    pub fn listen(self, port: u16) -> isize {
        let stop = signals::subscribe();
        let mut router = self.router;
        router.seal();
        let shared = Arc::new(Shared {
            router,
            make: self.make,
            max_body: self.max_body,
            max_connections: self.max_connections,
            timeout: self.timeout,
            grace: self.grace,
            clock: AtomicU64::new(now()),
            stop: AtomicBool::new(false),
        });
        let threads = if self.threads > 0 {
            self.threads
        } else {
            match thread::available_parallelism() {
                Ok(count) => count.get(),
                Err(_) => 1,
            }
        };

        let ticking = shared.clone();
        thread::spawn(move || {
            while !ticking.stop.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(250));
                ticking.clock.store(now(), Ordering::Relaxed);
            }
        });
        if let Some(stop) = stop {
            let stopping = shared.clone();
            thread::spawn(move || {
                stop.wait();
                stopping.stop.store(true, Ordering::Relaxed);
            });
        }

        let mut workers = Vec::new();
        let mut i = 1;
        while i < threads {
            let shared = shared.clone();
            workers.push(thread::spawn(move || work(shared, port)));
            i += 1;
        }
        let status = work(shared.clone(), port);
        // If this thread couldn't listen, the others have no reason to go on.
        shared.stop.store(true, Ordering::Relaxed);
        for worker in workers {
            let _ = worker.join();
        }
        status
    }
}

fn work<S: 'static>(shared: Arc<Shared<S>>, port: u16) -> isize {
    let runtime = match Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => return error,
    };
    let handle = runtime.handle();
    let listener = match handle.listen(port) {
        Ok(listener) => listener,
        Err(error) => return error,
    };
    let state = (shared.make)(&handle);
    let seconds = shared.clock.load(Ordering::Relaxed);
    let worker = Rc::new(Worker {
        shared,
        handle,
        state,
        buffers: RefCell::new(Vec::new()),
        connections: Cell::new(0),
        busy: Cell::new(0),
        is_stopping: Cell::new(false),
        seconds: Cell::new(seconds),
        date: Cell::new(http_date(seconds)),
    });
    runtime.block_on(supervise(worker, listener));
    0
}

/// Runs the accept loop until the server is told to stop, then waits for the
/// requests that are under way. Returning ends the thread's runtime, which
/// closes every connection that is left.
async fn supervise<S: 'static>(worker: Rc<Worker<S>>, listener: TcpListener) {
    let accepting = worker.handle.spawn(accept(listener, worker.clone()));
    while !worker.shared.stop.load(Ordering::Relaxed) {
        worker.handle.sleep(Duration::from_millis(100)).await;
    }
    // This closes the listener, so the kernel sends new connections elsewhere.
    accepting.abort();
    worker.is_stopping.set(true);
    let limit = worker.handle.deadline(worker.shared.grace);
    while worker.busy.get() > 0 && !limit.has_passed() {
        worker.handle.sleep(Duration::from_millis(5)).await;
    }
}

async fn accept<S: 'static>(listener: TcpListener, worker: Rc<Worker<S>>) {
    loop {
        match listener.accept().await {
            Ok(stream) => {
                if worker.connections.get() >= worker.shared.max_connections {
                    drop(stream);
                } else {
                    worker.connections.set(worker.connections.get() + 1);
                    drop(worker.handle.spawn(connection(stream, worker.clone())));
                }
            }
            // Out of descriptors, most likely: wait for some to be closed.
            Err(_) => worker.handle.sleep(Duration::from_millis(10)).await,
        }
    }
}

impl<S> Worker<S> {
    /// The `Date` header's value, which changes once a second.
    fn date(&self) -> [u8; DATE_LEN] {
        let seconds = self.shared.clock.load(Ordering::Relaxed);
        if seconds != self.seconds.get() {
            self.seconds.set(seconds);
            self.date.set(http_date(seconds));
        }
        self.date.get()
    }
}

async fn connection<S: 'static>(stream: TcpStream, worker: Rc<Worker<S>>) {
    let spare = worker.buffers.borrow_mut().pop();
    let (mut input, mut output) = match spare {
        Some(buffers) => buffers,
        None => (Vec::new(), Vec::with_capacity(INITIAL_BUFFER)),
    };
    if input.len() < INITIAL_BUFFER {
        input.resize(INITIAL_BUFFER, 0);
    }
    output.clear();
    serve(&stream, &worker, &mut input, &mut output).await;
    drop(stream);
    worker.connections.set(worker.connections.get() - 1);
    // Buffers that grew for a large request aren't worth keeping.
    let mut buffers = worker.buffers.borrow_mut();
    if buffers.len() < SPARE_BUFFERS && input.len() <= MAX_HEAD && output.capacity() <= HIGH_WATER {
        buffers.push((input, output));
    }
}

/// Answers requests until the connection ends.
async fn serve<S: 'static>(stream: &TcpStream, worker: &Rc<Worker<S>>, input: &mut Vec<u8>, output: &mut Vec<u8>) {
    let shared = &worker.shared;
    let deadline = worker.handle.deadline(shared.timeout);
    let mut filled = 0;
    loop {
        let received = match stream.read_by(&mut input[filled..], &deadline).await {
            Ok(0) | Err(_) => return,
            Ok(count) => count,
        };
        filled += received;
        worker.busy.set(worker.busy.get() + 1);

        // Every whole request that has come is answered into the output
        // buffer, so a pipelined batch goes out in one write.
        let date = worker.date();
        let mut at = 0;
        let mut is_closing = false;
        let mut is_failed = false;
        while at < filled {
            match parse(&input[at..filled], shared.max_body) {
                Parsed::Complete(mut request, used) => {
                    let handler = shared.router.find(&mut request);
                    let head_only = request.method == Method::Head;
                    let before = output.len();
                    match handler {
                        Handler::Sync(handler) => {
                            let mut response = Response::new(&mut *output, &date, head_only);
                            handler(&request, &mut response, &worker.state);
                        }
                        Handler::Async(handler) => {
                            let response = Response::new(&mut *output, &date, head_only);
                            let scope =
                                Scope { request: &request, response, state: &worker.state, handle: &worker.handle };
                            handler(scope).await;
                        }
                    }
                    if output.len() == before {
                        Response::new(&mut *output, &date, head_only).status(204);
                    }
                    at += used;
                    if !request.keep_alive || worker.is_stopping.get() {
                        is_closing = true;
                        break;
                    }
                    // A client that reads slower than it asks can't make the output grow.
                    if output.len() >= HIGH_WATER {
                        deadline.reset(shared.timeout);
                        if stream.write_all_by(output, &deadline).await.is_err() {
                            is_failed = true;
                            break;
                        }
                        output.clear();
                    }
                }
                Parsed::Partial => break,
                Parsed::Bad => {
                    output.extend_from_slice(BAD_REQUEST);
                    is_closing = true;
                    break;
                }
            }
        }

        // Keep what is left of an unfinished request at the front.
        if at > 0 {
            input.copy_within(at..filled, 0);
            filled -= at;
        }
        if !is_closing && !is_failed && filled == input.len() {
            let size = input.len();
            if size >= MAX_HEAD + shared.max_body {
                output.extend_from_slice(TOO_LARGE);
                is_closing = true;
            } else {
                input.resize(size * 2, 0);
            }
        }
        if !is_failed && !output.is_empty() {
            deadline.reset(shared.timeout);
            is_failed = stream.write_all_by(output, &deadline).await.is_err();
            output.clear();
        }
        worker.busy.set(worker.busy.get() - 1);
        if is_closing || is_failed {
            return;
        }
        // The clock for the next request starts when this one is answered.
        if at > 0 {
            deadline.reset(shared.timeout);
        }
    }
}
