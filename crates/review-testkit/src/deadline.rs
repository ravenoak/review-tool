//! A time limit for tests that guard against slow code (#14).

use std::time::Duration;

/// Runs `f` on a worker thread and returns its result. RED stub: fails closed.
pub fn with_timeout<T, F>(limit: Duration, what: &str, f: F) -> T
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let _ = (limit, f);
    panic!("with_timeout is not implemented ({what})");
}
