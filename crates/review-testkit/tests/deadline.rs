//! Tests for `with_timeout`, the limit that makes a scale test fail instead of
//! hang (#14).

use std::time::{Duration, Instant};

use review_testkit::with_timeout;

#[test]
fn a_fast_closure_returns_its_value() {
    let got = with_timeout(Duration::from_secs(30), "fast", || 6 * 7);
    assert_eq!(got, 42);
}

#[test]
#[should_panic(expected = "slow thing: took more than 100ms")]
fn a_closure_that_outlasts_the_limit_fails_with_a_clear_message() {
    with_timeout(Duration::from_millis(100), "slow thing", || {
        std::thread::sleep(Duration::from_secs(60));
    });
}

#[test]
fn a_timeout_returns_at_the_limit_and_does_not_wait_for_the_worker() {
    let started = Instant::now();
    let result = std::panic::catch_unwind(|| {
        with_timeout(Duration::from_millis(100), "abandoned", || {
            std::thread::sleep(Duration::from_secs(60));
        });
    });
    assert!(result.is_err());
    // 60 s is the worker's sleep. Any wait near it means the call joined it.
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
}

#[test]
#[should_panic(expected = "the worker's own panic")]
fn a_panic_in_the_closure_is_passed_on_unchanged() {
    with_timeout(Duration::from_secs(30), "panicking", || {
        panic!("the worker's own panic");
    });
}
