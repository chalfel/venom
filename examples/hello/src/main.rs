use venom::{App, Request, Response};

fn hello(_request: &Request<'_>, response: &mut Response<'_>) {
    response.text(b"Hello, World!");
}

fn json(_request: &Request<'_>, response: &mut Response<'_>) {
    response.json(b"{\"message\":\"Hello, World!\"}");
}

fn user(request: &Request<'_>, response: &mut Response<'_>) {
    let mut body = Vec::with_capacity(64);
    body.extend_from_slice(b"{\"id\":\"");
    body.extend_from_slice(request.param(0));
    body.extend_from_slice(b"\"}");
    response.json(&body);
}

fn echo(request: &Request<'_>, response: &mut Response<'_>) {
    response.send(200, b"application/octet-stream", request.body());
}

fn main() {
    let status = App::new()
        .get("/", hello)
        .get("/plaintext", hello)
        .get("/json", json)
        .get("/users/:id", user)
        .post("/echo", echo)
        .listen(8080);
    println!("venom: could not listen on 8080 (error {})", -status);
}
