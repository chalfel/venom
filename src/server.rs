//! One event loop per thread. Each owns a `SO_REUSEPORT` listener and an
//! edge-triggered epoll, so threads share nothing but the routes and a clock.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::request::{Method, Parsed, parse};
use crate::response::{DATE_LEN, Response, http_date};
use crate::router::{Handler, Router};
use crate::sys;

const EVENTS: usize = 512;
const INITIAL_BUFFER: usize = 16 * 1024;
const MAX_HEAD: usize = 64 * 1024;
const BACKLOG: u32 = 4096;
/// Once this much output is waiting, it is sent before more is read.
const HIGH_WATER: usize = 256 * 1024;

const BAD_REQUEST: &[u8] = b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
const TOO_LARGE: &[u8] =
    b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";

pub struct App {
    router: Router,
    threads: usize,
    max_body: usize,
}

struct Connection {
    is_open: bool,
    /// Set once the response in `output` is the last one.
    is_closing: bool,
    input: Vec<u8>,
    filled: usize,
    output: Vec<u8>,
    sent: usize,
}

enum Read {
    /// The socket has no more for now.
    Drained,
    /// There is output to send before reading on.
    Paused,
    /// The peer is gone.
    Ended,
}

enum Flushed {
    All,
    /// The socket is full, and an edge will say when it has room.
    Some,
    Failed,
}

struct Worker {
    epoll: u32,
    listener: u32,
    router: Arc<Router>,
    clock: Arc<AtomicU64>,
    max_body: usize,
    /// Indexed by descriptor. A slot keeps its buffers when its connection ends.
    connections: Vec<Connection>,
    seconds: u64,
    date: [u8; DATE_LEN],
}

fn now() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_secs(),
        Err(_) => 0,
    }
}

impl App {
    pub fn new() -> App {
        App { router: Router::new(), threads: 0, max_body: 1024 * 1024 }
    }

    pub fn route(mut self, method: Method, pattern: &str, handler: Handler) -> App {
        self.router.add(method, pattern.as_bytes(), handler);
        self
    }

    pub fn get(self, pattern: &str, handler: Handler) -> App {
        self.route(Method::Get, pattern, handler)
    }

    pub fn post(self, pattern: &str, handler: Handler) -> App {
        self.route(Method::Post, pattern, handler)
    }

    pub fn put(self, pattern: &str, handler: Handler) -> App {
        self.route(Method::Put, pattern, handler)
    }

    pub fn patch(self, pattern: &str, handler: Handler) -> App {
        self.route(Method::Patch, pattern, handler)
    }

    pub fn delete(self, pattern: &str, handler: Handler) -> App {
        self.route(Method::Delete, pattern, handler)
    }

    pub fn not_found(mut self, handler: Handler) -> App {
        self.router.set_not_found(handler);
        self
    }

    /// How many event loops to run. The default, 0, is one per processor.
    pub fn threads(mut self, count: usize) -> App {
        self.threads = count;
        self
    }

    /// The largest request body that is accepted, in bytes.
    pub fn max_body(mut self, bytes: usize) -> App {
        self.max_body = bytes;
        self
    }

    /// Serves on every interface. It returns only if a listener can't start,
    /// with the negated error number.
    pub fn listen(self, port: u16) -> isize {
        let mut router = self.router;
        router.seal();
        let router = Arc::new(router);
        let clock = Arc::new(AtomicU64::new(now()));
        let max_body = self.max_body;
        let threads = if self.threads > 0 {
            self.threads
        } else {
            match thread::available_parallelism() {
                Ok(count) => count.get(),
                Err(_) => 1,
            }
        };

        let ticking = clock.clone();
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_millis(250));
                ticking.store(now(), Ordering::Relaxed);
            }
        });

        let mut i = 1;
        while i < threads {
            let router = router.clone();
            let clock = clock.clone();
            thread::spawn(move || {
                serve(port, router, clock, max_body);
            });
            i += 1;
        }
        serve(port, router, clock, max_body)
    }
}

fn serve(port: u16, router: Arc<Router>, clock: Arc<AtomicU64>, max_body: usize) -> isize {
    let listener = sys::listener(port, true, BACKLOG);
    if listener < 0 {
        return listener;
    }
    let epoll = sys::epoll_new();
    if epoll < 0 {
        return epoll;
    }
    let added = sys::epoll_add(epoll as u32, listener as u32, sys::EPOLLIN);
    if added < 0 {
        return added;
    }
    let seconds = clock.load(Ordering::Relaxed);
    let mut worker = Worker {
        epoll: epoll as u32,
        listener: listener as u32,
        router,
        clock,
        max_body,
        connections: Vec::new(),
        seconds,
        date: http_date(seconds),
    };
    worker.run()
}

impl Worker {
    fn run(&mut self) -> isize {
        let mut events = vec![0u8; EVENTS * 12];
        loop {
            let count = sys::epoll_wait(self.epoll, &mut events, EVENTS as u32);
            if count < 0 {
                return count;
            }
            let seconds = self.clock.load(Ordering::Relaxed);
            if seconds != self.seconds {
                self.seconds = seconds;
                self.date = http_date(seconds);
            }
            let mut i = 0;
            while i < count as usize {
                let at = i * 12;
                let flags = u32::from_le_bytes([events[at], events[at + 1], events[at + 2], events[at + 3]]);
                let fd = u32::from_le_bytes([events[at + 4], events[at + 5], events[at + 6], events[at + 7]]);
                if fd == self.listener {
                    self.accept_all();
                } else {
                    self.ready(fd, flags);
                }
                i += 1;
            }
        }
    }

    fn accept_all(&mut self) {
        loop {
            let answer = sys::accept(self.listener);
            if answer < 0 {
                return;
            }
            let fd = answer as u32;
            sys::set_nodelay(fd);
            let slot = fd as usize;
            while self.connections.len() <= slot {
                self.connections.push(Connection {
                    is_open: false,
                    is_closing: false,
                    input: Vec::new(),
                    filled: 0,
                    output: Vec::new(),
                    sent: 0,
                });
            }
            let connection = &mut self.connections[slot];
            connection.is_open = true;
            connection.is_closing = false;
            connection.filled = 0;
            connection.sent = 0;
            connection.output.clear();
            if connection.input.len() < INITIAL_BUFFER {
                connection.input.resize(INITIAL_BUFFER, 0);
            }
            let events = sys::EPOLLIN | sys::EPOLLOUT | sys::EPOLLRDHUP | sys::EPOLLET;
            if sys::epoll_add(self.epoll, fd, events) < 0 {
                connection.is_open = false;
                sys::close(fd);
            }
        }
    }

    fn ready(&mut self, fd: u32, flags: u32) {
        let slot = fd as usize;
        if slot >= self.connections.len() || !self.connections[slot].is_open {
            return;
        }
        let mut is_alive = flags & (sys::EPOLLERR | sys::EPOLLHUP) == 0;
        while is_alive {
            // Nothing is read while the peer has yet to take what it was sent,
            // so a client that never reads can't make the output grow.
            match flush(fd, &mut self.connections[slot]) {
                Flushed::All => {}
                Flushed::Some => return,
                Flushed::Failed => break,
            }
            if self.connections[slot].is_closing {
                break;
            }
            match self.read(fd) {
                Read::Drained => {
                    is_alive = !matches!(flush(fd, &mut self.connections[slot]), Flushed::Failed)
                        && !(self.connections[slot].is_closing && self.connections[slot].output.is_empty());
                    if is_alive {
                        return;
                    }
                }
                Read::Paused => {}
                Read::Ended => break,
            }
        }
        self.connections[slot].is_open = false;
        sys::close(fd);
    }

    /// Reads until the socket is empty, answering each whole request into the
    /// output buffer.
    fn read(&mut self, fd: u32) -> Read {
        let connection = &mut self.connections[fd as usize];
        loop {
            if connection.is_closing || connection.output.len() >= HIGH_WATER {
                return Read::Paused;
            }
            let room = connection.input.len() - connection.filled;
            let answer = sys::recv(fd, &mut connection.input[connection.filled..]);
            if answer == sys::EAGAIN {
                return Read::Drained;
            }
            if answer <= 0 {
                return Read::Ended;
            }
            let received = answer as usize;
            connection.filled += received;

            let mut at = 0;
            while at < connection.filled {
                match parse(&connection.input[at..connection.filled], self.max_body) {
                    Parsed::Complete(mut request, used) => {
                        let handler = self.router.find(&mut request);
                        let head_only = request.method == Method::Head;
                        let mut response = Response::new(&mut connection.output, &self.date, head_only);
                        handler(&request, &mut response);
                        if !response.sent {
                            response.status(204);
                        }
                        at += used;
                        if !request.keep_alive {
                            connection.is_closing = true;
                            break;
                        }
                    }
                    Parsed::Partial => break,
                    Parsed::Bad => {
                        connection.output.extend_from_slice(BAD_REQUEST);
                        connection.is_closing = true;
                        break;
                    }
                }
            }
            if connection.is_closing {
                return Read::Paused;
            }

            // Keep what is left of an unfinished request at the front.
            if at > 0 {
                connection.input.copy_within(at..connection.filled, 0);
                connection.filled -= at;
            }
            if connection.filled == connection.input.len() {
                let size = connection.input.len();
                if size >= MAX_HEAD + self.max_body {
                    connection.output.extend_from_slice(TOO_LARGE);
                    connection.is_closing = true;
                    return Read::Paused;
                }
                connection.input.resize(size * 2, 0);
            } else if received < room {
                // A short read means the socket is empty, and the next edge
                // will say when it isn't. That saves a `recv` per request.
                return Read::Drained;
            }
        }
    }
}

/// Sends what is pending.
fn flush(fd: u32, connection: &mut Connection) -> Flushed {
    while connection.sent < connection.output.len() {
        let answer = sys::send(fd, &connection.output[connection.sent..]);
        if answer == sys::EAGAIN {
            return Flushed::Some;
        }
        if answer < 0 {
            return Flushed::Failed;
        }
        connection.sent += answer as usize;
    }
    connection.output.clear();
    connection.sent = 0;
    Flushed::All
}
