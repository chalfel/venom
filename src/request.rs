//! A zero-copy HTTP/1.1 request parser. A `Request` borrows the connection's
//! read buffer and stores only offsets into it, so parsing allocates nothing.

pub const MAX_HEADERS: usize = 32;
pub const MAX_PARAMS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
    Patch,
    Head,
    Options,
}

pub const METHODS: usize = 7;

impl Method {
    pub fn index(self) -> usize {
        match self {
            Method::Get => 0,
            Method::Post => 1,
            Method::Put => 2,
            Method::Delete => 3,
            Method::Patch => 4,
            Method::Head => 5,
            Method::Options => 6,
        }
    }
}

/// A range of the buffer: where it starts and how long it is.
#[derive(Clone, Copy)]
pub struct Span {
    pub start: usize,
    pub len: usize,
}

const EMPTY: Span = Span { start: 0, len: 0 };

#[derive(Clone, Copy)]
struct Header {
    name: Span,
    value: Span,
}

pub struct Request<'a> {
    buffer: &'a [u8],
    pub method: Method,
    path: Span,
    query: Span,
    body: Span,
    headers: [Header; MAX_HEADERS],
    header_count: usize,
    params: [Span; MAX_PARAMS],
    param_count: usize,
    pub keep_alive: bool,
}

pub enum Parsed<'a> {
    /// A whole request, and how many bytes of the buffer it took.
    Complete(Request<'a>, usize),
    /// The buffer ends before the request does.
    Partial,
    /// Not HTTP/1.x, or over a limit. The connection gets a 400 and is closed.
    Bad,
}

impl<'a> Request<'a> {
    fn slice(&self, span: Span) -> &'a [u8] {
        &self.buffer[span.start..span.start + span.len]
    }

    pub fn path(&self) -> &'a [u8] {
        self.slice(self.path)
    }

    /// The text after `?`, or nothing.
    pub fn query(&self) -> &'a [u8] {
        self.slice(self.query)
    }

    pub fn body(&self) -> &'a [u8] {
        self.slice(self.body)
    }

    /// A header's value by name, ignoring ASCII case.
    pub fn header(&self, name: &[u8]) -> Option<&'a [u8]> {
        let mut i = 0;
        while i < self.header_count {
            let header = self.headers[i];
            if equals_ignoring_case(self.slice(header.name), name) {
                return Some(self.slice(header.value));
            }
            i += 1;
        }
        None
    }

    /// The `index`th `:name` segment of the matched route, in order.
    pub fn param(&self, index: usize) -> &'a [u8] {
        if index < self.param_count { self.slice(self.params[index]) } else { &self.buffer[0..0] }
    }

    pub fn clear_params(&mut self) {
        self.param_count = 0;
    }

    pub fn push_param(&mut self, start: usize, len: usize) {
        if self.param_count < MAX_PARAMS {
            self.params[self.param_count] = Span { start: self.path.start + start, len };
            self.param_count += 1;
        }
    }
}

fn lower(byte: u8) -> u8 {
    if byte >= b'A' && byte <= b'Z' { byte + 32 } else { byte }
}

pub fn equals_ignoring_case(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut i = 0;
    while i < left.len() {
        if lower(left[i]) != lower(right[i]) {
            return false;
        }
        i += 1;
    }
    true
}

fn find(buffer: &[u8], from: usize, byte: u8) -> Option<usize> {
    let mut i = from;
    while i < buffer.len() {
        if buffer[i] == byte {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn method_of(name: &[u8]) -> Option<Method> {
    match name {
        b"GET" => Some(Method::Get),
        b"POST" => Some(Method::Post),
        b"PUT" => Some(Method::Put),
        b"DELETE" => Some(Method::Delete),
        b"PATCH" => Some(Method::Patch),
        b"HEAD" => Some(Method::Head),
        b"OPTIONS" => Some(Method::Options),
        _ => None,
    }
}

fn decimal(digits: &[u8]) -> Option<usize> {
    if digits.is_empty() || digits.len() > 12 {
        return None;
    }
    let mut value = 0;
    let mut i = 0;
    while i < digits.len() {
        let digit = digits[i];
        if digit < b'0' || digit > b'9' {
            return None;
        }
        value = value * 10 + (digit - b'0') as usize;
        i += 1;
    }
    Some(value)
}

/// Parses the request that starts at `buffer[0]`.
pub fn parse<'a>(buffer: &'a [u8], max_body: usize) -> Parsed<'a> {
    // ---- The request line: METHOD SP target SP HTTP/1.x CRLF
    let method_end = match find(buffer, 0, b' ') {
        Some(at) => at,
        // No method is longer than seven bytes, and none holds a line's end.
        None => {
            return if buffer.len() > 8 || find(buffer, 0, b'\n').is_some() { Parsed::Bad } else { Parsed::Partial };
        }
    };
    let method = match method_of(&buffer[0..method_end]) {
        Some(method) => method,
        None => return Parsed::Bad,
    };
    let target_start = method_end + 1;
    let line_end = match find(buffer, target_start, b'\n') {
        Some(at) => at,
        None => return Parsed::Partial,
    };
    // "X HTTP/1.1\r" is the shortest tail of a valid line.
    if line_end < target_start + 11 || buffer[line_end - 1] != b'\r' {
        return Parsed::Bad;
    }
    let version_start = line_end - 9;
    let target_end = version_start - 1;
    if buffer[target_end] != b' ' || &buffer[version_start..version_start + 7] != b"HTTP/1." {
        return Parsed::Bad;
    }
    let is_1_1 = buffer[version_start + 7] == b'1';
    let mut path = Span { start: target_start, len: target_end - target_start };
    let mut query = EMPTY;
    let mut i = target_start;
    while i < target_end {
        if buffer[i] == b'?' {
            path.len = i - target_start;
            query = Span { start: i + 1, len: target_end - i - 1 };
            break;
        }
        i += 1;
    }

    // ---- Headers, up to the empty line
    let mut headers = [Header { name: EMPTY, value: EMPTY }; MAX_HEADERS];
    let mut header_count = 0;
    let mut keep_alive = is_1_1;
    let mut content_length = 0;
    let mut at = line_end + 1;
    loop {
        let end = match find(buffer, at, b'\n') {
            Some(end) => end,
            None => return Parsed::Partial,
        };
        if end == at || buffer[end - 1] != b'\r' {
            return Parsed::Bad;
        }
        let line_stop = end - 1;
        if line_stop == at {
            at = end + 1;
            break;
        }
        let colon = match find(&buffer[0..line_stop], at, b':') {
            Some(colon) => colon,
            None => return Parsed::Bad,
        };
        let mut value_start = colon + 1;
        while value_start < line_stop && (buffer[value_start] == b' ' || buffer[value_start] == b'\t') {
            value_start += 1;
        }
        let mut value_end = line_stop;
        while value_end > value_start && (buffer[value_end - 1] == b' ' || buffer[value_end - 1] == b'\t') {
            value_end -= 1;
        }
        if header_count == MAX_HEADERS {
            return Parsed::Bad;
        }
        let name = &buffer[at..colon];
        let value = &buffer[value_start..value_end];
        // Only the three headers that change framing are looked at here.
        if name.len() == 14 && equals_ignoring_case(name, b"content-length") {
            content_length = match decimal(value) {
                Some(length) => length,
                None => return Parsed::Bad,
            };
        } else if name.len() == 10 && equals_ignoring_case(name, b"connection") {
            if equals_ignoring_case(value, b"close") {
                keep_alive = false;
            } else if equals_ignoring_case(value, b"keep-alive") {
                keep_alive = true;
            }
        } else if name.len() == 17 && equals_ignoring_case(name, b"transfer-encoding") {
            // Chunked request bodies aren't supported yet.
            return Parsed::Bad;
        }
        headers[header_count] = Header {
            name: Span { start: at, len: colon - at },
            value: Span { start: value_start, len: value_end - value_start },
        };
        header_count += 1;
        at = end + 1;
    }

    // ---- The body
    if content_length > max_body {
        return Parsed::Bad;
    }
    if buffer.len() - at < content_length {
        return Parsed::Partial;
    }
    let request = Request {
        buffer,
        method,
        path,
        query,
        body: Span { start: at, len: content_length },
        headers,
        header_count,
        params: [EMPTY; MAX_PARAMS],
        param_count: 0,
        keep_alive,
    };
    Parsed::Complete(request, at + content_length)
}
