//! Unit tests for the parser, the router and the response writer.
//! They need no socket, so they run under Rattle and under the rustc shim.

use crate::request::{MAX_HEADERS, Method, Parsed, Request, parse};
use crate::response::{DATE_LEN, Response, http_date, push_decimal};
use crate::router::Router;

const DATE: &[u8; DATE_LEN] = b"Thu, 01 Jan 1970 00:00:00 GMT";
const LIMIT: usize = 1024;

fn whole(bytes: &[u8]) -> (Request<'_>, usize) {
    match parse(bytes, LIMIT) {
        Parsed::Complete(request, used) => (request, used),
        Parsed::Partial => panic!("partial"),
        Parsed::Bad => panic!("bad"),
    }
}

fn is_partial(bytes: &[u8]) -> bool {
    matches!(parse(bytes, LIMIT), Parsed::Partial)
}

fn is_bad(bytes: &[u8]) -> bool {
    matches!(parse(bytes, LIMIT), Parsed::Bad)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.len() > haystack.len() {
        return false;
    }
    let mut i = 0;
    while i + needle.len() <= haystack.len() {
        if &haystack[i..i + needle.len()] == needle {
            return true;
        }
        i += 1;
    }
    false
}

// ---- The parser

#[test]
fn parses_a_minimal_get() {
    let (request, used) = whole(b"GET / HTTP/1.1\r\n\r\n");
    assert!(request.method == Method::Get);
    assert!(request.path() == b"/");
    assert!(request.query() == b"");
    assert!(request.body() == b"");
    assert!(request.keep_alive);
    assert!(used == 18);
}

#[test]
fn parses_every_method() {
    assert!(whole(b"GET / HTTP/1.1\r\n\r\n").0.method == Method::Get);
    assert!(whole(b"POST / HTTP/1.1\r\n\r\n").0.method == Method::Post);
    assert!(whole(b"PUT / HTTP/1.1\r\n\r\n").0.method == Method::Put);
    assert!(whole(b"DELETE / HTTP/1.1\r\n\r\n").0.method == Method::Delete);
    assert!(whole(b"PATCH / HTTP/1.1\r\n\r\n").0.method == Method::Patch);
    assert!(whole(b"HEAD / HTTP/1.1\r\n\r\n").0.method == Method::Head);
    assert!(whole(b"OPTIONS / HTTP/1.1\r\n\r\n").0.method == Method::Options);
}

#[test]
fn rejects_unknown_methods() {
    assert!(is_bad(b"BREW / HTTP/1.1\r\n\r\n"));
    assert!(is_bad(b"get / HTTP/1.1\r\n\r\n"));
    assert!(is_bad(b" / HTTP/1.1\r\n\r\n"));
}

#[test]
fn splits_the_query_from_the_path() {
    let (request, _) = whole(b"GET /search?q=rattle&page=2 HTTP/1.1\r\n\r\n");
    assert!(request.path() == b"/search");
    assert!(request.query() == b"q=rattle&page=2");
}

#[test]
fn keeps_later_question_marks_in_the_query() {
    let (request, _) = whole(b"GET /a?b?c HTTP/1.1\r\n\r\n");
    assert!(request.path() == b"/a");
    assert!(request.query() == b"b?c");
}

#[test]
fn allows_an_empty_query() {
    let (request, _) = whole(b"GET /a? HTTP/1.1\r\n\r\n");
    assert!(request.path() == b"/a");
    assert!(request.query() == b"");
}

#[test]
fn finds_headers_in_any_case() {
    let (request, _) = whole(b"GET / HTTP/1.1\r\nHost: example.com\r\nX-Trace-Id: abc\r\n\r\n");
    assert!(request.header(b"host") == Some(&b"example.com"[..]));
    assert!(request.header(b"HOST") == Some(&b"example.com"[..]));
    assert!(request.header(b"x-trace-id") == Some(&b"abc"[..]));
    assert!(request.header(b"missing").is_none());
    assert!(request.header(b"hos").is_none());
}

#[test]
fn trims_space_around_header_values() {
    let (request, _) = whole(b"GET / HTTP/1.1\r\nA:   padded \t \r\nB:tight\r\nC:\r\n\r\n");
    assert!(request.header(b"a") == Some(&b"padded"[..]));
    assert!(request.header(b"b") == Some(&b"tight"[..]));
    assert!(request.header(b"c") == Some(&b""[..]));
}

#[test]
fn keeps_colons_inside_header_values() {
    let (request, _) = whole(b"GET / HTTP/1.1\r\nHost: localhost:8080\r\n\r\n");
    assert!(request.header(b"host") == Some(&b"localhost:8080"[..]));
}

#[test]
fn gives_the_first_of_repeated_headers() {
    let (request, _) = whole(b"GET / HTTP/1.1\r\nAccept: a\r\nAccept: b\r\n\r\n");
    assert!(request.header(b"accept") == Some(&b"a"[..]));
}

#[test]
fn http_1_0_closes_by_default() {
    assert!(!whole(b"GET / HTTP/1.0\r\n\r\n").0.keep_alive);
    assert!(whole(b"GET / HTTP/1.0\r\nConnection: keep-alive\r\n\r\n").0.keep_alive);
}

#[test]
fn connection_close_ends_keep_alive() {
    assert!(!whole(b"GET / HTTP/1.1\r\nConnection: close\r\n\r\n").0.keep_alive);
    assert!(!whole(b"GET / HTTP/1.1\r\nconnection: CLOSE\r\n\r\n").0.keep_alive);
    assert!(whole(b"GET / HTTP/1.1\r\nConnection: upgrade\r\n\r\n").0.keep_alive);
}

#[test]
fn rejects_other_versions() {
    assert!(is_bad(b"GET / HTTP/2.0\r\n\r\n"));
    assert!(is_bad(b"GET / HTTX/1.1\r\n\r\n"));
    assert!(is_bad(b"GET / \r\n\r\n"));
    assert!(is_bad(b"GET /\r\n\r\n"));
}

#[test]
fn reads_a_body_by_content_length() {
    let raw = b"POST /items HTTP/1.1\r\nContent-Length: 11\r\n\r\nhello=world";
    let (request, used) = whole(raw);
    assert!(request.body() == b"hello=world");
    assert!(used == raw.len());
}

#[test]
fn waits_for_the_rest_of_a_body() {
    assert!(is_partial(b"POST / HTTP/1.1\r\nContent-Length: 5\r\n\r\nhell"));
    assert!(is_partial(b"POST / HTTP/1.1\r\nContent-Length: 5\r\n\r\n"));
}

#[test]
fn leaves_bytes_after_the_body_alone() {
    let (request, used) = whole(b"POST / HTTP/1.1\r\nContent-Length: 2\r\n\r\nokGET /next");
    assert!(request.body() == b"ok");
    assert!(used == 40);
}

#[test]
fn rejects_bad_content_lengths() {
    assert!(is_bad(b"POST / HTTP/1.1\r\nContent-Length: abc\r\n\r\n"));
    assert!(is_bad(b"POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n"));
    assert!(is_bad(b"POST / HTTP/1.1\r\nContent-Length: \r\n\r\n"));
    assert!(is_bad(b"POST / HTTP/1.1\r\nContent-Length: 1 2\r\n\r\n"));
    assert!(is_bad(b"POST / HTTP/1.1\r\nContent-Length: 99999999999999999999\r\n\r\n"));
}

#[test]
fn rejects_a_body_over_the_limit() {
    assert!(is_bad(b"POST / HTTP/1.1\r\nContent-Length: 1025\r\n\r\n"));
    assert!(is_partial(b"POST / HTTP/1.1\r\nContent-Length: 1024\r\n\r\n"));
}

#[test]
fn rejects_chunked_bodies() {
    assert!(is_bad(b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"));
}

#[test]
fn rejects_malformed_header_lines() {
    assert!(is_bad(b"GET / HTTP/1.1\r\nno colon here\r\n\r\n"));
    assert!(is_bad(b"GET / HTTP/1.1\nHost: x\n\n"));
    assert!(is_bad(b"GET / HTTP/1.1\r\nHost: x\n\r\n"));
}

#[test]
fn rejects_lines_with_no_space() {
    assert!(is_bad(b"BLAH\r\n\r\n"));
    assert!(is_bad(b"GETGETGETGET"));
    assert!(is_bad(b"\r\n"));
}

#[test]
fn accepts_headers_up_to_the_limit() {
    let mut raw = b"GET / HTTP/1.1\r\n".to_vec();
    let mut i = 0;
    while i < MAX_HEADERS {
        raw.extend_from_slice(b"X: y\r\n");
        i += 1;
    }
    let end = raw.len();
    raw.extend_from_slice(b"\r\n");
    assert!(matches!(parse(&raw, LIMIT), Parsed::Complete(_, _)));
    raw.truncate(end);
    raw.extend_from_slice(b"X: y\r\n\r\n");
    assert!(is_bad(&raw));
}

#[test]
fn every_prefix_of_a_request_is_partial() {
    let raw = b"POST /users/7?full=1 HTTP/1.1\r\nHost: a.b\r\nContent-Length: 4\r\n\r\nbody";
    let mut length = 0;
    while length < raw.len() {
        assert!(is_partial(&raw[0..length]));
        length += 1;
    }
    assert!(whole(raw).1 == raw.len());
}

#[test]
fn parses_pipelined_requests_one_at_a_time() {
    let raw = b"GET /a HTTP/1.1\r\n\r\nGET /b HTTP/1.1\r\n\r\nGET /c";
    let (first, used) = whole(raw);
    assert!(first.path() == b"/a");
    let (second, more) = whole(&raw[used..]);
    assert!(second.path() == b"/b");
    assert!(is_partial(&raw[used + more..]));
}

/// xorshift64, so the runs are the same everywhere.
fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn never_panics_on_random_bytes() {
    let alphabet = b"GET POST/?:\r\n\r\n HTTP/1.1Content-Length: 0123456789abc\x00\xff";
    let mut state = 0x9e37_79b9_7f4a_7c15;
    let mut round = 0;
    while round < 20_000 {
        let length = (next(&mut state) % 96) as usize;
        let mut raw = Vec::with_capacity(length);
        let mut i = 0;
        while i < length {
            raw.push(alphabet[(next(&mut state) % alphabet.len() as u64) as usize]);
            i += 1;
        }
        if let Parsed::Complete(request, used) = parse(&raw, LIMIT) {
            assert!(used <= raw.len());
            assert!(request.path().len() + request.query().len() + request.body().len() <= raw.len());
        }
        round += 1;
    }
}

#[test]
fn never_panics_on_damaged_requests() {
    let valid = b"POST /users/7?full=1 HTTP/1.1\r\nHost: a.b\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbody";
    let mut state = 0x2545_f491_4f6c_dd1d;
    let mut round = 0;
    while round < 20_000 {
        let mut raw = valid.to_vec();
        let changes = 1 + next(&mut state) % 3;
        let mut i = 0;
        while i < changes && !raw.is_empty() {
            let at = (next(&mut state) % raw.len() as u64) as usize;
            match next(&mut state) % 3 {
                0 => raw[at] = next(&mut state) as u8,
                1 => {
                    raw.remove(at);
                }
                _ => raw.truncate(at + 1),
            }
            i += 1;
        }
        if let Parsed::Complete(request, used) = parse(&raw, LIMIT) {
            assert!(used <= raw.len());
            let _ = request.header(b"host");
        }
        round += 1;
    }
}

// ---- The router

type Plain = fn(&Request<'_>, &mut Response<'_>);

fn none(_request: &Request<'_>, response: &mut Response<'_>) {
    response.status(404);
}

fn home(_request: &Request<'_>, response: &mut Response<'_>) {
    response.text(b"home");
}

fn list(_request: &Request<'_>, response: &mut Response<'_>) {
    response.text(b"list");
}

fn create(_request: &Request<'_>, response: &mut Response<'_>) {
    response.send(201, b"text/plain", b"create");
}

fn first_param(request: &Request<'_>, response: &mut Response<'_>) {
    response.text(request.param(0));
}

fn both_params(request: &Request<'_>, response: &mut Response<'_>) {
    let mut body = request.param(0).to_vec();
    body.push(b'+');
    body.extend_from_slice(request.param(1));
    response.text(&body);
}

fn missing(_request: &Request<'_>, response: &mut Response<'_>) {
    response.send(404, b"text/plain", b"custom");
}

fn silent(_request: &Request<'_>, _response: &mut Response<'_>) {}

fn router() -> Router<Plain> {
    let mut router: Router<Plain> = Router::new(none);
    router.add(Method::Get, b"/", home);
    router.add(Method::Get, b"/users", list);
    router.add(Method::Post, b"/users", create);
    router.add(Method::Get, b"/users/me", home);
    router.add(Method::Get, b"/users/:id", first_param);
    router.add(Method::Get, b"/users/:id/posts/:post", both_params);
    router.add(Method::Get, b"/files/*", first_param);
    router.seal();
    router
}

/// What the routed handler writes for one raw request.
fn answer(router: &Router<Plain>, raw: &[u8]) -> Vec<u8> {
    let (mut request, _) = whole(raw);
    let handler = router.find(&mut request);
    let mut out = Vec::new();
    let mut response = Response::new(&mut out, DATE, request.method == Method::Head);
    handler(&request, &mut response);
    out
}

fn body_is(out: &[u8], body: &[u8]) -> bool {
    out.len() >= body.len() + 4
        && &out[out.len() - body.len()..] == body
        && &out[out.len() - body.len() - 4..out.len() - body.len()] == b"\r\n\r\n"
}

#[test]
fn routes_exact_paths() {
    let router = router();
    assert!(body_is(&answer(&router, b"GET / HTTP/1.1\r\n\r\n"), b"home"));
    assert!(body_is(&answer(&router, b"GET /users HTTP/1.1\r\n\r\n"), b"list"));
}

#[test]
fn routes_by_method() {
    let router = router();
    let out = answer(&router, b"POST /users HTTP/1.1\r\n\r\n");
    assert!(body_is(&out, b"create"));
    assert!(out.starts_with(b"HTTP/1.1 201 Created\r\n"));
    assert!(answer(&router, b"DELETE /users HTTP/1.1\r\n\r\n").starts_with(b"HTTP/1.1 404 Not Found\r\n"));
}

#[test]
fn ignores_the_query_when_routing() {
    let router = router();
    assert!(body_is(&answer(&router, b"GET /users?page=2 HTTP/1.1\r\n\r\n"), b"list"));
    assert!(body_is(&answer(&router, b"GET /users/9?x=/y HTTP/1.1\r\n\r\n"), b"9"));
}

#[test]
fn answers_404_for_unknown_paths() {
    let router = router();
    assert!(answer(&router, b"GET /nope HTTP/1.1\r\n\r\n").starts_with(b"HTTP/1.1 404 Not Found\r\n"));
    assert!(answer(&router, b"GET /users/ HTTP/1.1\r\n\r\n").starts_with(b"HTTP/1.1 404 "));
    assert!(answer(&router, b"GET /Users HTTP/1.1\r\n\r\n").starts_with(b"HTTP/1.1 404 "));
    assert!(answer(&router, b"GET /users/1/posts HTTP/1.1\r\n\r\n").starts_with(b"HTTP/1.1 404 "));
    assert!(answer(&router, b"GET /users/1/posts/ HTTP/1.1\r\n\r\n").starts_with(b"HTTP/1.1 404 "));
}

#[test]
fn captures_a_param() {
    let router = router();
    assert!(body_is(&answer(&router, b"GET /users/42 HTTP/1.1\r\n\r\n"), b"42"));
    assert!(body_is(&answer(&router, b"GET /users/a-b_c.d HTTP/1.1\r\n\r\n"), b"a-b_c.d"));
}

#[test]
fn captures_two_params() {
    let router = router();
    assert!(body_is(&answer(&router, b"GET /users/7/posts/99 HTTP/1.1\r\n\r\n"), b"7+99"));
}

#[test]
fn prefers_exact_routes_over_params() {
    let router = router();
    assert!(body_is(&answer(&router, b"GET /users/me HTTP/1.1\r\n\r\n"), b"home"));
}

#[test]
fn a_wildcard_takes_the_rest() {
    let router = router();
    assert!(body_is(&answer(&router, b"GET /files/a/b/c.txt HTTP/1.1\r\n\r\n"), b"a/b/c.txt"));
    assert!(body_is(&answer(&router, b"GET /files/ HTTP/1.1\r\n\r\n"), b""));
    assert!(answer(&router, b"GET /files HTTP/1.1\r\n\r\n").starts_with(b"HTTP/1.1 404 "));
}

#[test]
fn head_uses_the_get_route_without_a_body() {
    let router = router();
    let out = answer(&router, b"HEAD /users HTTP/1.1\r\n\r\n");
    assert!(out.starts_with(b"HTTP/1.1 200 OK\r\n"));
    assert!(contains(&out, b"Content-Length: 4\r\n"));
    assert!(out.ends_with(b"\r\n\r\n"));
    assert!(!contains(&out, b"list"));
}

#[test]
fn a_missing_param_is_empty() {
    let router = router();
    let (mut request, _) = whole(b"GET /users/5 HTTP/1.1\r\n\r\n");
    router.find(&mut request);
    assert!(request.param(0) == b"5");
    assert!(request.param(1) == b"");
    assert!(request.param(100) == b"");
}

#[test]
fn uses_a_custom_not_found() {
    let mut router: Router<Plain> = Router::new(none);
    router.add(Method::Get, b"/", home);
    router.set_not_found(missing);
    router.seal();
    assert!(body_is(&answer(&router, b"GET /nope HTTP/1.1\r\n\r\n"), b"custom"));
    assert!(body_is(&answer(&router, b"PUT / HTTP/1.1\r\n\r\n"), b"custom"));
}

#[test]
fn an_empty_router_answers_404() {
    let mut router: Router<Plain> = Router::new(none);
    router.seal();
    assert!(answer(&router, b"GET / HTTP/1.1\r\n\r\n").starts_with(b"HTTP/1.1 404 "));
}

#[test]
fn finds_each_of_many_exact_routes() {
    let mut router: Router<Plain> = Router::new(none);
    let mut i = 0;
    while i < 500 {
        let mut path = b"/route/".to_vec();
        push_decimal(&mut path, i);
        router.add(Method::Get, &path, if i % 2 == 0 { home } else { list });
        i += 1;
    }
    router.seal();
    let mut i = 0;
    while i < 500 {
        let mut raw = b"GET /route/".to_vec();
        push_decimal(&mut raw, i);
        raw.extend_from_slice(b" HTTP/1.1\r\n\r\n");
        let expected: &[u8] = if i % 2 == 0 { b"home" } else { b"list" };
        assert!(body_is(&answer(&router, &raw), expected));
        i += 1;
    }
    assert!(answer(&router, b"GET /route/500 HTTP/1.1\r\n\r\n").starts_with(b"HTTP/1.1 404 "));
}

// ---- Responses

#[test]
fn writes_a_whole_response() {
    let mut out = Vec::new();
    Response::new(&mut out, DATE, false).text(b"hi");
    let expected: &[u8] = b"HTTP/1.1 200 OK\r\nServer: venom\r\nDate: Thu, 01 Jan 1970 00:00:00 GMT\r\n\
        Content-Type: text/plain; charset=utf-8\r\nContent-Length: 2\r\n\r\nhi";
    assert!(out == expected);
}

#[test]
fn a_status_has_no_content_type() {
    let mut out = Vec::new();
    Response::new(&mut out, DATE, false).status(204);
    assert!(out.starts_with(b"HTTP/1.1 204 No Content\r\n"));
    assert!(!contains(&out, b"Content-Type"));
    assert!(out.ends_with(b"Content-Length: 0\r\n\r\n"));
}

#[test]
fn writes_extra_headers() {
    let mut out = Vec::new();
    let headers: [(&[u8], &[u8]); 2] = [(b"Location", b"/next"), (b"Cache-Control", b"no-store")];
    Response::new(&mut out, DATE, false).send_with(302, b"", &headers, b"");
    assert!(out.starts_with(b"HTTP/1.1 302 Found\r\n"));
    assert!(contains(&out, b"\r\nLocation: /next\r\n"));
    assert!(contains(&out, b"\r\nCache-Control: no-store\r\n"));
}

#[test]
fn only_the_first_send_counts() {
    let mut out = Vec::new();
    let mut response = Response::new(&mut out, DATE, false);
    assert!(!response.sent);
    response.text(b"one");
    response.text(b"two");
    assert!(response.sent);
    assert!(body_is(&out, b"one"));
    assert!(!contains(&out, b"two"));
}

#[test]
fn a_silent_handler_sends_nothing() {
    let mut out = Vec::new();
    let mut response = Response::new(&mut out, DATE, false);
    let (request, _) = whole(b"GET / HTTP/1.1\r\n\r\n");
    silent(&request, &mut response);
    assert!(!response.sent);
    assert!(out.is_empty());
}

#[test]
fn names_unknown_status_codes() {
    let mut out = Vec::new();
    Response::new(&mut out, DATE, false).status(418);
    assert!(out.starts_with(b"HTTP/1.1 418 Status\r\n"));
}

#[test]
fn appends_to_what_is_already_buffered() {
    let mut out = Vec::new();
    Response::new(&mut out, DATE, false).text(b"a");
    let first = out.len();
    Response::new(&mut out, DATE, false).text(b"b");
    assert!(out.len() == first * 2);
    assert!(&out[first..first + 9] == b"HTTP/1.1 ");
}

#[test]
fn counts_a_large_body() {
    let body = vec![b'x'; 123_456];
    let mut out = Vec::new();
    Response::new(&mut out, DATE, false).send(200, b"application/octet-stream", &body);
    assert!(contains(&out[0..200], b"Content-Length: 123456\r\n"));
    assert!(out.ends_with(&body));
}

#[test]
fn writes_decimals() {
    let mut out = Vec::new();
    push_decimal(&mut out, 0);
    out.push(b' ');
    push_decimal(&mut out, 9);
    out.push(b' ');
    push_decimal(&mut out, 10);
    out.push(b' ');
    push_decimal(&mut out, 18_446_744_073_709_551_615);
    assert!(out == b"0 9 10 18446744073709551615");
}

#[test]
fn formats_http_dates() {
    assert!(&http_date(0) == b"Thu, 01 Jan 1970 00:00:00 GMT");
    assert!(&http_date(86_399) == b"Thu, 01 Jan 1970 23:59:59 GMT");
    assert!(&http_date(951_782_400) == b"Tue, 29 Feb 2000 00:00:00 GMT");
    assert!(&http_date(1_000_000_000) == b"Sun, 09 Sep 2001 01:46:40 GMT");
    assert!(&http_date(1_709_251_199) == b"Thu, 29 Feb 2024 23:59:59 GMT");
    assert!(&http_date(1_798_761_599) == b"Thu, 31 Dec 2026 23:59:59 GMT");
    assert!(&http_date(4_102_444_800) == b"Fri, 01 Jan 2100 00:00:00 GMT");
}
