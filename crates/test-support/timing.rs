//! For measurements that must use real time, such as a round trip over TCP.

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Retry a missed timing target only if an independent thread also stalled.
/// Ordinary assertions in the test always fail immediately.
#[track_caller]
pub fn check(mut test: impl FnMut() -> bool) {
    for _ in 0..5 {
        let (stop, wait) = mpsc::channel::<()>();
        let start = Instant::now();
        let monitor = thread::spawn(move || {
            let mut last = start;
            let mut longest = Duration::ZERO;
            loop {
                let result = wait.recv_timeout(Duration::from_millis(2));
                let now = Instant::now();
                longest = longest.max(now - last);
                last = now;
                if result != Err(mpsc::RecvTimeoutError::Timeout) {
                    return longest;
                }
            }
        });
        let passed = test();
        drop(stop);
        let gap = monitor.join().unwrap();
        if passed {
            return;
        }
        assert!(
            gap >= Duration::from_millis(5),
            "missed deadline, longest scheduler gap {gap:?}"
        );
    }
    panic!("missed the deadline five times. The scheduler stalled each time");
}
