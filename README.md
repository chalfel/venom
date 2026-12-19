# venom

An HTTP/1.1 server framework for [Rattle](https://github.com/anthropics/rattle), built for throughput.

> **Status: work in progress.** The code is written against Rattle's standard library but has not been
> through the compiler yet (bootstrapping it takes hours). Expect fixes. No benchmark numbers until it runs.

```rust
use venom::{App, Request, Response};

fn hello(_request: &Request<'_>, response: &mut Response<'_>) {
    response.text(b"Hello, World!");
}

fn user(request: &Request<'_>, response: &mut Response<'_>) {
    response.json(request.param(0));
}

fn main() {
    App::new()
        .get("/", hello)
        .get("/users/:id", user)
        .listen(8080);
}
```

## Design

- **One event loop per thread, nothing shared.** Each thread owns a `SO_REUSEPORT` listener and an
  edge-triggered epoll, so the kernel spreads connections and no lock is taken per request.
- **Zero-copy parsing.** A `Request` borrows the connection's read buffer and stores offsets into it.
  Parsing a request allocates nothing.
- **Pipelining in one `send`.** Every complete request in the read buffer is answered into one output
  buffer, which is flushed once.
- **No syscall that isn't needed.** A short read ends the read loop without a second `recv`, epoll
  registrations are never modified, and the `Date` header comes from a clock thread instead of a
  `clock_gettime` per request.
- **Buffers are reused.** Connection slots are indexed by descriptor and keep their buffers, so a
  steady-state server doesn't allocate.
- **O(1) static routes.** Paths without `:name` or `*` are found with one hash and one comparison.
  Dynamic routes are matched segment by segment.

It is written in Rattle's Rust dialect on top of raw `std::os::linux` system calls (`epoll_*`,
`accept4`, `recvfrom`, `sendto`), so Rattle proves it memory safe; it has no functional contracts yet.

## Building

Rattle only targets x86-64 Linux. Build its compiler first (see Rattle's README), check this repository
out beside it, and point `local_path_override` in `MODULE.bazel` at Rattle's `rattle/` folder.

```sh
bazel run //examples/hello
```

## Testing

```sh
bazel test //:venom_test   # the unit tests, under Rattle
./shim/test.sh             # the same sources under rustc, plus the socket tests
```

`src/tests.rs` has the unit tests for the parser, the router and the response writer, with two
deterministic fuzzers. `tests/integration.py` starts `examples/hello` and talks to it over real sockets:
keep-alive, pipelining, requests split byte by byte, large bodies, malformed input, slow readers and
abrupt disconnects. `shim/` swaps Rattle's `std::os::linux` for libc so that all of it runs with plain
rustc, which is what CI does.

## Not there yet

Chunked request bodies, TLS, HTTP/2, streaming responses, timeouts for idle connections, middleware.

## License

Apache-2.0
