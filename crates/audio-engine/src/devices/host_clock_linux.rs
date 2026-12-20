//! Host time on Linux: nanoseconds of `CLOCK_MONOTONIC`. cpal's PipeWire host puts
//! this clock on its callbacks. Linux MIDI input must stamp events with it too,
//! so audio and MIDI timestamps can be compared directly.

/// The host time now, in nanoseconds of `CLOCK_MONOTONIC`.
pub fn host_time() -> u64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the pointer is to a local timespec. With a valid pointer and a clock
    // that every Linux has, the call cannot fail.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    // Both fields are non-negative for CLOCK_MONOTONIC.
    (now.tv_sec as u64) * 1_000_000_000 + now.tv_nsec as u64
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

    #[test]
    fn host_time_is_nanoseconds_both_ways() {
        for nanos in [0, 1, 41_666, 1 << 40, u64::MAX] {
            assert_eq!(host_time_from_nanos(nanos), nanos);
            assert_eq!(nanos_from_host(nanos), nanos);
        }
    }

    fn monotonic_nanos() -> u64 {
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: the pointer is to a local timespec.
        assert_eq!(
            unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) },
            0
        );
        (now.tv_sec as u64) * 1_000_000_000 + now.tv_nsec as u64
    }

    #[test]
    fn host_time_reads_the_monotonic_clock() {
        let before = monotonic_nanos();
        let host = host_time();
        let after = monotonic_nanos();
        assert!(
            before <= host && host <= after,
            "{before} <= {host} <= {after}"
        );
    }

    #[test]
    fn host_time_never_goes_back() {
        let mut last = host_time();
        assert!(last > 0);
        for _ in 0..10_000 {
            let now = host_time();
            assert!(now >= last, "{last} -> {now}");
            last = now;
        }
        assert!(now_nanos() >= last);
    }
}
