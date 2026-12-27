//! Host time on Windows: nanoseconds of the performance counter, in steps of 100 as WASAPI
//! gives them. cpal puts this clock on its callbacks.

use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// The host time now, in nanoseconds of the performance counter.
pub fn host_time() -> u64 {
    let (mut counter, mut per_second) = (0, 0);
    // SAFETY: both pointers are to locals. The calls cannot fail since Windows XP.
    unsafe {
        QueryPerformanceCounter(&mut counter);
        QueryPerformanceFrequency(&mut per_second);
    }
    let steps = i128::from(counter) * 10_000_000 / i128::from(per_second.max(1));
    steps as u64 * 100
}

/// Nanoseconds on the clock that the engine counts with.
pub(crate) fn nanos_from_host(host_time: u64) -> u64 {
    host_time
}

/// The host time that is `nanos` after the start of the clock. Good for tests with
/// [`Engine::offline`](crate::Engine::offline), where the clock starts at zero.
pub fn host_time_from_nanos(nanos: u64) -> u64 {
    nanos
}

/// Nanoseconds on this clock, which all processes share.
pub fn now_nanos() -> u64 {
    nanos_from_host(host_time())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn host_time_goes_as_fast_as_the_clock_of_rust_and_never_back() {
        let (start, before) = (Instant::now(), host_time());
        let mut last = before;
        assert!(last > 0);
        while start.elapsed() < Duration::from_millis(50) {
            let now = host_time();
            assert!(now >= last, "{last} -> {now}");
            last = now;
        }
        let (counted, elapsed) = (host_time() - before, start.elapsed().as_nanos() as u64);
        assert!(counted.abs_diff(elapsed) < 5_000_000, "{counted} {elapsed}");
    }
}
