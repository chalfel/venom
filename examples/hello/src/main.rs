use std::time::Duration;

use venom::{App, Pending, Request, Response, Scope};

fn hello(_request: &Request<'_>, response: &mut Response<'_>, _state: &()) {
    response.text(b"Hello, World!");
}

fn json(_request: &Request<'_>, response: &mut Response<'_>, _state: &()) {
    response.json(b"{\"message\":\"Hello, World!\"}");
}

fn user(request: &Request<'_>, response: &mut Response<'_>, _state: &()) {
    let mut body = Vec::with_capacity(64);
    body.extend_from_slice(b"{\"id\":\"");
    body.extend_from_slice(request.param(0));
    body.extend_from_slice(b"\"}");
    response.json(&body);
}

fn echo(request: &Request<'_>, response: &mut Response<'_>, _state: &()) {
    response.send(200, b"application/octet-stream", request.body());
}

/// Waits for as many milliseconds as the path says, up to a second, while the
/// thread serves its other connections.
fn slow(mut scope: Scope<'_, ()>) -> Pending<'_> {
    Box::pin(async move {
        let mut millis: u64 = 0;
        for digit in scope.request.param(0) {
            if digit.is_ascii_digit() && millis < 1000 {
                millis = millis * 10 + (*digit - b'0') as u64;
            }
        }
        scope.handle.sleep(Duration::from_millis(millis.min(1000))).await;
        scope.response.text(b"done");
    })
}

fn main() {
    // `VENOM_TIMEOUT_MS` shortens the timeout, which the tests use.
    let timeout = match std::env::var("VENOM_TIMEOUT_MS") {
        Ok(text) => text.parse::<u64>().unwrap_or(30_000),
        Err(_) => 30_000,
    };
    let status = App::new()
        .get("/", hello)
        .get("/plaintext", hello)
        .get("/json", json)
        .get("/users/:id", user)
        .post("/echo", echo)
        .get_async("/slow/:millis", slow)
        .timeout(Duration::from_millis(timeout))
        .listen(8080);
    if status < 0 {
        println!("venom: could not listen on 8080 (error {})", -status);
    }
}
