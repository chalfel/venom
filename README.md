# venom

An HTTP/1.1 server framework for [Rattle](https://github.com/anthropics/rattle), built for throughput.

> **Status: early, but real.** It builds with Rattle's compiler with every proof checked, so the
> library and the example are proved memory safe. It has no functional contracts yet, and Rattle itself
> is a research preview that isn't security audited.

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
`accept4`, `recvfrom`, `sendto`). Rattle proves it memory safe with its default tactic alone: the one
place that needed a change was `epoll_wait`, whose buffer now has its size in its type.

## Numbers

`examples/hello`, built by Rattle at O3 with proofs, against the same sources built by
`rustc -C opt-level=3 -C target-cpu=native` over the libc shim. Both on an i7-14700F (28 threads), with
`wrk -t8 -c256` on the same machine over loopback, so the load generator takes part of the processor.

| | Rattle, verified | rustc |
|---|---|---|
| `GET /plaintext` | 1.71M req/s | 1.71M req/s |
| The same, 16 requests pipelined | 16.3M req/s | 16.3M req/s |
| `GET /users/:id` (a param and an allocation) | 1.69M req/s, p99 196 µs | 1.71M req/s, p99 196 µs |

These are one machine's loopback numbers, not a comparison with other frameworks.

## Building

Rattle only targets x86-64 Linux. Build its compiler first (see Rattle's README; it took about an hour
and a half here), check this repository out beside it, and point `local_path_override` in
`MODULE.bazel` at Rattle's `rattle/` folder.

```sh
bazel build //:venom         # checks every proof
bazel run //examples/hello   # an O3 executable, on port 8080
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
