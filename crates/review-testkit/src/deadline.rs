//! A time limit for tests that guard against slow code (#14).
//!
//! A quadratic regression in the code under test stalls `task ci` for minutes
//! unless the test gives up on its own. `with_timeout` runs the work on a
//! worker thread and fails the test at the limit. It cannot stop the worker:
//! the thread is abandoned and ends when the test process exits.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

/// Runs `f` on a worker thread and returns its result, or panics with
/// "`what`: took more than `limit`" if it is not done in time. A panic inside
/// `f` is re-raised here unchanged.
///
/// Pick `limit` at least five times the time the work takes on a slow machine,
/// so that the limit catches a regression and not a busy CI runner. The caller
/// states the time it measured in a comment.
pub fn with_timeout<T, F>(limit: Duration, what: &str, f: F) -> T
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::Builder::new()
        .name(format!("timed: {what}"))
        .spawn(move || {
            // The receiver is gone if the limit passed. Nobody is waiting.
            let _ = tx.send(f());
        })
        .unwrap_or_else(|e| panic!("{what}: cannot start a worker thread: {e}"));
    match rx.recv_timeout(limit) {
        Ok(value) => value,
        Err(RecvTimeoutError::Timeout) => {
            panic!("{what}: took more than {limit:?} (the worker thread is abandoned)")
        }
        // The worker ended without a result: `f` panicked. Pass the panic on.
        Err(RecvTimeoutError::Disconnected) => match worker.join() {
            Err(payload) => std::panic::resume_unwind(payload),
            Ok(()) => panic!("{what}: the worker ended without a result"),
        },
    }
}
