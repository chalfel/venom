//! Responses are written straight into the connection's output buffer, so a
//! batch of pipelined requests is answered with a single `send`.

pub const DATE_LEN: usize = 29;

pub struct Response<'a> {
    out: &'a mut Vec<u8>,
    date: &'a [u8; DATE_LEN],
    head_only: bool,
    pub sent: bool,
}

fn reason(status: u16) -> &'static [u8] {
    match status {
        200 => b"200 OK",
        201 => b"201 Created",
        202 => b"202 Accepted",
        204 => b"204 No Content",
        301 => b"301 Moved Permanently",
        302 => b"302 Found",
        304 => b"304 Not Modified",
        400 => b"400 Bad Request",
        401 => b"401 Unauthorized",
        403 => b"403 Forbidden",
        404 => b"404 Not Found",
        405 => b"405 Method Not Allowed",
        409 => b"409 Conflict",
        413 => b"413 Content Too Large",
        422 => b"422 Unprocessable Content",
        429 => b"429 Too Many Requests",
        431 => b"431 Request Header Fields Too Large",
        500 => b"500 Internal Server Error",
        502 => b"502 Bad Gateway",
        503 => b"503 Service Unavailable",
        _ => b"",
    }
}

pub fn push_decimal(out: &mut Vec<u8>, mut value: usize) {
    let mut digits = [0u8; 20];
    let mut at = 20;
    loop {
        at -= 1;
        digits[at] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    out.extend_from_slice(&digits[at..20]);
}

impl<'a> Response<'a> {
    pub fn new(out: &'a mut Vec<u8>, date: &'a [u8; DATE_LEN], head_only: bool) -> Response<'a> {
        Response { out, date, head_only, sent: false }
    }

    /// Writes a whole response. `headers` are extra `(name, value)` pairs.
    pub fn send_with(&mut self, status: u16, content_type: &[u8], headers: &[(&[u8], &[u8])], body: &[u8]) {
        if self.sent {
            return;
        }
        self.sent = true;
        let out = &mut *self.out;
        out.extend_from_slice(b"HTTP/1.1 ");
        let line = reason(status);
        if line.is_empty() {
            push_decimal(out, status as usize);
            out.extend_from_slice(b" Status");
        } else {
            out.extend_from_slice(line);
        }
        out.extend_from_slice(b"\r\nServer: venom\r\nDate: ");
        out.extend_from_slice(self.date);
        if !content_type.is_empty() {
            out.extend_from_slice(b"\r\nContent-Type: ");
            out.extend_from_slice(content_type);
        }
        let mut i = 0;
        while i < headers.len() {
            let (name, value) = headers[i];
            out.extend_from_slice(b"\r\n");
            out.extend_from_slice(name);
            out.extend_from_slice(b": ");
            out.extend_from_slice(value);
            i += 1;
        }
        out.extend_from_slice(b"\r\nContent-Length: ");
        push_decimal(out, body.len());
        out.extend_from_slice(b"\r\n\r\n");
        if !self.head_only {
            out.extend_from_slice(body);
        }
    }

    pub fn send(&mut self, status: u16, content_type: &[u8], body: &[u8]) {
        self.send_with(status, content_type, &[], body);
    }

    pub fn text(&mut self, body: &[u8]) {
        self.send(200, b"text/plain; charset=utf-8", body);
    }

    pub fn json(&mut self, body: &[u8]) {
        self.send(200, b"application/json", body);
    }

    pub fn html(&mut self, body: &[u8]) {
        self.send(200, b"text/html; charset=utf-8", body);
    }

    /// A response with no body, such as a 204 or a 404.
    pub fn status(&mut self, status: u16) {
        self.send(status, b"", b"");
    }
}

const DAYS: &[u8; 21] = b"ThuFriSatSunMonTueWed";
const MONTHS: &[u8; 36] = b"JanFebMarAprMayJunJulAugSepOctNovDec";

fn two(out: &mut [u8; DATE_LEN], at: usize, value: u64) {
    out[at] = b'0' + (value / 10 % 10) as u8;
    out[at + 1] = b'0' + (value % 10) as u8;
}

/// `Thu, 01 Jan 1970 00:00:00 GMT`, for seconds since the Unix epoch.
pub fn http_date(seconds: u64) -> [u8; DATE_LEN] {
    let mut out = *b"Thu, 01 Jan 1970 00:00:00 GMT";
    let days = seconds / 86_400;
    let rest = seconds % 86_400;
    // Howard Hinnant's civil-from-days, for dates from 1970 on.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };

    let weekday = (days % 7) as usize * 3;
    out[0] = DAYS[weekday];
    out[1] = DAYS[weekday + 1];
    out[2] = DAYS[weekday + 2];
    two(&mut out, 5, day);
    let name = (month as usize - 1) * 3;
    out[8] = MONTHS[name];
    out[9] = MONTHS[name + 1];
    out[10] = MONTHS[name + 2];
    two(&mut out, 12, year / 100);
    two(&mut out, 14, year);
    two(&mut out, 17, rest / 3_600);
    two(&mut out, 20, rest / 60 % 60);
    two(&mut out, 23, rest % 60);
    out
}
