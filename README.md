# venom

An HTTP/1.1 server framework for [Rattle](https://github.com/anthropics/rattle), built for throughput,
on the [coil](https://github.com/chalfel/coil) runtime.

> **Status: alpha.** It builds with Rattle's compiler with every proof checked, so the library and the
> example are proved memory safe. Its API may still change, it has no functional contracts yet, and
> Rattle itself is a research preview that isn't security audited. Put it behind a proxy that
> terminates TLS.

```rust
use venom::{App, Pending, Request, Response, Scope};

/// What each thread keeps for its handlers: here, a pool of database connections.
struct State {
    pool: fang::Pool,
}

fn state(handle: &coil::Handle) -> State {
    State { pool: fang::Pool::new(handle, fang::Config::new("app"), 4) }
}

/// A handler that answers at once.
fn hello(_request: &Request<'_>, response: &mut Response<'_>, _state: &State) {
    response.text(b"Hello, World!");
}

/// A handler that waits for the database, while its thread serves other connections.
fn user(mut scope: Scope<'_, State>) -> Pending<'_> {
    Box::pin(async move {
        let id = scope.request.param(0);
        match scope.state.pool.execute("select name from users where id = $1::bigint", &[Some(id)]).await {
            Ok(rows) => scope.response.text(rows.get(0, 0).unwrap_or(b"nobody")),
            Err(_) => scope.response.status(503),
        }
    })
}

fn main() {
    App::with_state(state)
        .get("/", hello)
        .get_async("/users/:id", user)
        .listen(8080); // returns after SIGINT or SIGTERM, once requests have finished
}
```

[venom-todo](https://github.com/chalfel/venom-todo) is a whole app written this way.

## Design

- **One event loop per thread, nothing shared.** Each thread runs a coil runtime with its own
  `SO_REUSEPORT` listener, so the kernel spreads connections and no lock is taken per request.
- **State per thread.** `App::with_state` has each thread build its own state, which handlers get by
  reference. It never crosses threads, so it needs no `Arc`, no `Mutex` and no `Send`.
- **Two kinds of handler.** A sync handler is a plain function call that allocates nothing. An async
  handler costs one allocation, and may wait on anything that coil can wait on.
- **Zero-copy parsing.** A `Request` borrows the connection's read buffer and stores offsets into it.
  Parsing a request allocates nothing.
- **Pipelining in one write.** Every complete request in the read buffer is answered into one output
  buffer, which is flushed once.
- **No system call that isn't needed.** A short read ends the read loop without a second `recv`, epoll
  registrations are never modified, and the `Date` header comes from a clock thread.
- **Buffers are reused** from one connection to the next, so a steady-state server doesn't allocate.
- **O(1) static routes.** Paths without `:name` or `*` are found with one hash and one comparison.
  Dynamic routes are matched segment by segment.

## Staying up

- **Timeouts.** A client gets `timeout` (30 seconds by default) to send a whole request, counting the
  time its connection sat idle, and as long again to read each response. A client that trickles bytes
  doesn't reset the clock, so it can't hold a connection open.
- **Limits.** Bodies over `max_body` and heads over 64 KiB are refused. Each thread keeps at most
  `max_connections` open. A client that asks faster than it reads is paused, not buffered for.
- **Stopping.** On `SIGINT` or `SIGTERM` the server stops accepting, lets the requests that are under
  way finish, for up to `grace`, and `listen` returns 0.

## Numbers

`examples/hello`, built by Rattle at O3 with proofs, against the same sources built by
`rustc -C opt-level=3 -C target-cpu=native` over the libc shim. Both on an i7-14700F (28 threads), with
`wrk -t8 -c256` on the same machine over loopback, so the load generator takes part of the processor.

| | Rattle, verified | rustc |
|---|---|---|
| `GET /plaintext` | 1.74M req/s | 1.70M req/s |
| The same, 16 requests pipelined | 16.5M req/s | 16.1M req/s |
| `GET /users/:id` (a param and an allocation) | 1.75M req/s, p99 195 µs | 1.68M req/s, p99 196 µs |
| `GET /slow/0` (an async handler) | 1.73M req/s | 1.68M req/s |

With a query to PostgreSQL per request, [venom-todo](https://github.com/chalfel/venom-todo) answers
214K req/s on the same machine. These are one machine's loopback numbers, not a comparison with other
frameworks.

## API

| | |
|---|---|
| `App::new()`, `App::with_state(make)` | An app, with no state or with one per thread |
| `get`, `post`, `put`, `patch`, `delete` | A route to a sync handler |
| `get_async`, `post_async`, ... | A route to an async handler |
| `not_found(handler)` | What answers when no route fits |
| `threads`, `max_body`, `max_connections`, `timeout`, `grace` | Settings |
| `listen(port)` | Serves until the process is told to stop |
| `Request::path`, `query`, `param(i)`, `header(name)`, `body`, `method` | Borrowed from the read buffer |
| `Response::text`, `json`, `html`, `status`, `send`, `send_with` | One call writes the whole response |
| `Scope` | What an async handler gets: `request`, `response`, `state` and the runtime's `handle` |

## Building

Rattle only targets x86-64 Linux. Build its compiler first (see Rattle's README; it took about an hour
and a half here), check this repository out beside it, and point `local_path_override` in
`MODULE.bazel` at Rattle's `rattle/` folder. Bazel fetches coil by itself.

```sh
bazel build //:venom         # checks every proof
bazel run //examples/hello   # an O3 executable, on port 8080
```

To use it from your own module, add this to your `MODULE.bazel`, with coil the same way, and
`"@venom"` to your target's `deps`:

```python
bazel_dep(name = "venom")
git_override(
    module_name = "venom",
    remote = "https://github.com/chalfel/venom.git",
    commit = "...",
)
```

## Testing

```sh
bazel test //:venom_test   # the unit tests, under Rattle
./shim/test.sh             # the same sources under rustc, plus the socket tests
```

`src/tests.rs` has the unit tests for the parser, the router and the response writer, with two
deterministic fuzzers. `tests/integration.py` starts `examples/hello` and talks to it over real sockets:
keep-alive, pipelining, requests split byte by byte, large bodies, malformed input, slow readers,
abrupt disconnects, async handlers that wait side by side, the timeouts, and stopping on a signal.
`shim/` stands in for what only Rattle has, so that all of it runs with plain rustc beside a checkout
of coil. CI runs both: the rustc build, and Rattle's build with every proof checked, in the
[rattlec](https://github.com/chalfel/rattlec) image.

## Not there yet

TLS, HTTP/2, chunked request bodies, streaming responses, middleware, and a handler that panics takes
the process with it.

## License

Apache-2.0
