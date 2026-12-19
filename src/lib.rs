//! venom: a small, fast HTTP/1.1 server framework for Rattle, over the coil runtime.

mod request;
mod response;
mod router;
mod server;
mod signals;
#[cfg(test)]
mod tests;

pub use request::{Method, Request};
pub use response::Response;
pub use server::{App, Handler, Pending, Scope};
