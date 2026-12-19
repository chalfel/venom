//! Waiting for the signals that ask a server to stop.

use std::signal::{Signal, Signals};

pub struct Stop(Signals);

/// Subscribes to `SIGINT` and `SIGTERM`, which then no longer kill the
/// process. It has to run before the program starts any thread, and gives
/// `None` if it can't.
pub fn subscribe() -> Option<Stop> {
    match Signals::new(&[Signal::Interrupt, Signal::Terminate]) {
        Ok(signals) => Some(Stop(signals)),
        Err(_) => None,
    }
}

impl Stop {
    /// Blocks until one of the signals comes. It gives `false` if waiting fails.
    pub fn wait(&self) -> bool {
        self.0.wait().is_ok()
    }
}
