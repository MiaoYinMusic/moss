//! Host time: the clock that CoreAudio and CoreMIDI put on everything they do.

#[repr(C)]
struct Timebase {
    numerator: u32,
    denominator: u32,
}

// Part of the system library, which every program on macOS is linked with.
unsafe extern "C" {
    safe fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut Timebase) -> i32;
}

fn timebase() -> Timebase {
    let mut info = Timebase {
        numerator: 1,
        denominator: 1,
    };
    // SAFETY: the pointer is to a local with the layout that the header gives. It
    // cannot fail, according to its manual, and takes a few nanoseconds.
    unsafe { mach_timebase_info(&mut info) };
    info
}

/// The host time now, in the units of `mach_absolute_time`.
pub fn host_time() -> u64 {
    mach_absolute_time()
}

/// Nanoseconds on the clock that the engine counts with.
pub(crate) fn nanos_from_host(host_time: u64) -> u64 {
    let Timebase {
        numerator,
        denominator,
    } = timebase();
    (u128::from(host_time) * u128::from(numerator) / u128::from(denominator.max(1))) as u64
}

/// The host time that is `nanos` after the start of the clock. Good for tests with
/// [`Engine::offline`](crate::Engine::offline), where the clock starts at zero.
pub fn host_time_from_nanos(nanos: u64) -> u64 {
    let Timebase {
        numerator,
        denominator,
    } = timebase();
    // Rounded up, so that converting back does not end one nanosecond early.
    (u128::from(nanos) * u128::from(denominator)).div_ceil(u128::from(numerator.max(1))) as u64
}

/// Nanoseconds on this clock, which all processes share.
pub fn now_nanos() -> u64 {
    nanos_from_host(host_time())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_time_converts_both_ways() {
        for nanos in [0, 1_000, 41_666, 1 << 40, 1 << 60] {
            let back = nanos_from_host(host_time_from_nanos(nanos));
            assert!((nanos..nanos + 100).contains(&back), "{nanos} -> {back}");
        }
        assert!(host_time() > 0 && now_nanos() > 0);
    }
}
