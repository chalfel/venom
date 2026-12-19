//! Stands in for Rattle's `std::os::linux` so the same sources can be built
//! with rustc for testing. Each call answers a count or a negated error number.

use std::ffi::{c_int, c_void};

unsafe extern "C" {
    fn socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn setsockopt(fd: c_int, level: c_int, name: c_int, value: *const c_void, size: u32) -> c_int;
    fn bind(fd: c_int, address: *const c_void, size: u32) -> c_int;
    fn listen(fd: c_int, backlog: c_int) -> c_int;
    fn accept4(fd: c_int, address: *mut c_void, size: *mut u32, flags: c_int) -> c_int;
    fn epoll_create1(flags: c_int) -> c_int;
    fn epoll_ctl(epoll: c_int, operation: c_int, fd: c_int, event: *const c_void) -> c_int;
    fn epoll_wait(epoll: c_int, events: *mut c_void, capacity: c_int, timeout: c_int) -> c_int;
    fn recvfrom(fd: c_int, buffer: *mut c_void, size: usize, flags: c_int, address: *mut c_void, length: *mut u32) -> isize;
    fn sendto(fd: c_int, bytes: *const c_void, size: usize, flags: c_int, address: *const c_void, length: u32) -> isize;
    fn close(fd: c_int) -> c_int;
    fn __errno_location() -> *mut c_int;
}

fn answer(value: isize) -> isize {
    if value < 0 { -(unsafe { *__errno_location() } as isize) } else { value }
}

fn start(bytes: Option<&[u8]>) -> *const c_void {
    match bytes {
        Some(bytes) => bytes.as_ptr() as *const c_void,
        None => std::ptr::null(),
    }
}

pub fn socket_(a: u32, b: u32, c: u32) -> isize {
    answer(unsafe { socket(a as c_int, b as c_int, c as c_int) } as isize)
}
pub use socket_ as socket;

fn set(fd: u32, level: u32, name: u32, value: Option<&[u8]>, size: u32) -> isize {
    answer(unsafe { setsockopt(fd as c_int, level as c_int, name as c_int, start(value), size) } as isize)
}
pub fn setsockopt_reuseaddr(fd: u32, level: u32, name: u32, value: Option<&[u8]>, size: u32) -> isize {
    set(fd, level, name, value, size)
}
pub fn setsockopt_reuseport(fd: u32, level: u32, name: u32, value: Option<&[u8]>, size: u32) -> isize {
    set(fd, level, name, value, size)
}
pub fn setsockopt_nodelay(fd: u32, level: u32, name: u32, value: Option<&[u8]>, size: u32) -> isize {
    set(fd, level, name, value, size)
}
pub fn bind_(fd: u32, address: Option<&[u8]>, size: u32) -> isize {
    answer(unsafe { bind(fd as c_int, start(address), size) } as isize)
}
pub use bind_ as bind;
pub fn listen_(fd: u32, backlog: u32) -> isize {
    answer(unsafe { listen(fd as c_int, backlog as c_int) } as isize)
}
pub use listen_ as listen;
pub fn accept4_no_address(fd: u32, _address: usize, _size: usize, flags: u32) -> isize {
    answer(unsafe { accept4(fd as c_int, std::ptr::null_mut(), std::ptr::null_mut(), flags as c_int) } as isize)
}
pub fn epoll_create1_(flags: u32) -> isize {
    answer(unsafe { epoll_create1(flags as c_int) } as isize)
}
pub use epoll_create1_ as epoll_create1;
pub fn epoll_ctl_add(epoll: u32, operation: u32, fd: u32, event: Option<&[u8]>) -> isize {
    answer(unsafe { epoll_ctl(epoll as c_int, operation as c_int, fd as c_int, start(event)) } as isize)
}
pub fn epoll_wait_(epoll: u32, events: &mut [u8], capacity: u32, timeout: u32) -> isize {
    answer(unsafe { epoll_wait(epoll as c_int, events.as_mut_ptr() as *mut c_void, capacity as c_int, timeout as c_int) } as isize)
}
pub use epoll_wait_ as epoll_wait;
pub fn recvfrom_no_address(fd: u32, buffer: &mut [u8], flags: u32, _address: usize) -> isize {
    answer(unsafe {
        recvfrom(fd as c_int, buffer.as_mut_ptr() as *mut c_void, buffer.len(), flags as c_int, std::ptr::null_mut(), std::ptr::null_mut())
    })
}
pub fn sendto_(fd: u32, bytes: &[u8], flags: u32, _address: Option<&[u8]>, _size: u32) -> isize {
    answer(unsafe { sendto(fd as c_int, bytes.as_ptr() as *const c_void, bytes.len(), flags as c_int, std::ptr::null(), 0) })
}
pub use sendto_ as sendto;
pub unsafe fn close_(fd: u32) -> isize {
    answer(unsafe { close(fd as c_int) } as isize)
}
pub use close_ as close;
