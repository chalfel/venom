//! Routes with no `:name` or `*` are found by one hash and one comparison.
//! The others are matched segment by segment, in the order they were added.

use crate::request::{METHODS, Method, Request};
use crate::response::Response;

pub type Handler = fn(&Request<'_>, &mut Response<'_>);

struct Route {
    pattern: Vec<u8>,
    handler: Handler,
}

struct Table {
    exact: Vec<Route>,
    /// Open addressing: 0 is empty, and `n` is `exact[n - 1]`.
    slots: Vec<u32>,
    mask: usize,
    dynamic: Vec<Route>,
}

pub struct Router {
    tables: Vec<Table>,
    not_found: Handler,
}

fn default_not_found(_request: &Request<'_>, response: &mut Response<'_>) {
    response.status(404);
}

fn hash(bytes: &[u8]) -> usize {
    // FNV-1a
    let mut state: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0;
    while i < bytes.len() {
        state = (state ^ bytes[i] as u64).wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    (state ^ (state >> 32)) as usize
}

fn is_dynamic(pattern: &[u8]) -> bool {
    let mut i = 0;
    while i < pattern.len() {
        if pattern[i] == b':' || pattern[i] == b'*' {
            return true;
        }
        i += 1;
    }
    false
}

/// Whether `path` fits `pattern`. Each `:name` takes one non-empty segment,
/// and a final `*` takes the rest. The matches become the request's params.
fn fits(pattern: &[u8], path: &[u8], request: &mut Request<'_>) -> bool {
    request.clear_params();
    let mut p = 0;
    let mut s = 0;
    while p < pattern.len() {
        let byte = pattern[p];
        if byte == b'*' {
            request.push_param(s, path.len() - s);
            return true;
        }
        if byte == b':' {
            while p < pattern.len() && pattern[p] != b'/' {
                p += 1;
            }
            let start = s;
            while s < path.len() && path[s] != b'/' {
                s += 1;
            }
            if s == start {
                return false;
            }
            request.push_param(start, s - start);
        } else {
            if s >= path.len() || path[s] != byte {
                return false;
            }
            p += 1;
            s += 1;
        }
    }
    s == path.len()
}

impl Router {
    pub fn new() -> Router {
        let mut tables = Vec::with_capacity(METHODS);
        let mut i = 0;
        while i < METHODS {
            tables.push(Table { exact: Vec::new(), slots: Vec::new(), mask: 0, dynamic: Vec::new() });
            i += 1;
        }
        Router { tables, not_found: default_not_found }
    }

    pub fn add(&mut self, method: Method, pattern: &[u8], handler: Handler) {
        let table = &mut self.tables[method.index()];
        let route = Route { pattern: pattern.to_vec(), handler };
        if is_dynamic(pattern) {
            table.dynamic.push(route);
        } else {
            table.exact.push(route);
        }
    }

    pub fn set_not_found(&mut self, handler: Handler) {
        self.not_found = handler;
    }

    /// Builds the hash tables. Call it once, after the last `add`.
    pub fn seal(&mut self) {
        let mut m = 0;
        while m < METHODS {
            let table = &mut self.tables[m];
            let mut capacity = 8;
            while capacity < table.exact.len() * 4 {
                capacity *= 2;
            }
            table.slots.clear();
            table.slots.resize(capacity, 0);
            table.mask = capacity - 1;
            let mut i = 0;
            while i < table.exact.len() {
                let mut slot = hash(&table.exact[i].pattern) & table.mask;
                while table.slots[slot] != 0 {
                    slot = (slot + 1) & table.mask;
                }
                table.slots[slot] = i as u32 + 1;
                i += 1;
            }
            m += 1;
        }
    }

    /// The handler for a request, whose params it fills in.
    pub fn find(&self, request: &mut Request<'_>) -> Handler {
        // HEAD is answered by the GET route, without its body.
        let method = if request.method == Method::Head { Method::Get } else { request.method };
        let table = &self.tables[method.index()];
        let path = request.path();
        if !table.slots.is_empty() {
            let mut slot = hash(path) & table.mask;
            loop {
                let entry = table.slots[slot];
                if entry == 0 {
                    break;
                }
                let route = &table.exact[entry as usize - 1];
                if route.pattern.as_slice() == path {
                    return route.handler;
                }
                slot = (slot + 1) & table.mask;
            }
        }
        let mut i = 0;
        while i < table.dynamic.len() {
            let route = &table.dynamic[i];
            if fits(&route.pattern, path, request) {
                return route.handler;
            }
            i += 1;
        }
        request.clear_params();
        self.not_found
    }
}
