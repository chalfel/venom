//! Stands in for src/signals.rs, which uses Rattle's `std::signal`, so the
//! same sources can be built with rustc for testing.

use std::ffi::{c_int, c_void};

unsafe extern "C" {
    fn sigprocmask(how: c_int, set: *const c_void, old: *mut c_void) -> c_int;
    fn signalfd(fd: c_int, mask: *const c_void, flags: c_int) -> c_int;
    fn read(fd: c_int, buffer: *mut c_void, size: usize) -> isize;
}

const SIG_BLOCK: c_int = 0;
const SFD_CLOEXEC: c_int = 0x8_0000;

pub struct Stop(c_int);

pub fn subscribe() -> Option<Stop> {
    // A `sigset_t`, in which signal `n` is bit `n - 1`: `SIGINT` is 2 and `SIGTERM` is 15.
    let mut set = [0u64; 16];
    set[0] = (1 << 1) | (1 << 14);
    let start = set.as_ptr() as *const c_void;
    let fd = unsafe { signalfd(-1, start, SFD_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    if unsafe { sigprocmask(SIG_BLOCK, start, std::ptr::null_mut()) } < 0 {
        return None;
    }
    Some(Stop(fd))
}

impl Stop {
    pub fn wait(&self) -> bool {
        let mut details = [0u8; 128];
        loop {
            let count = unsafe { read(self.0, details.as_mut_ptr() as *mut c_void, 128) };
            if count > 0 {
                return true;
            }
            if count == 0 || std::io::Error::last_os_error().raw_os_error() != Some(4) {
                return false;
            }
        }
    }
}
