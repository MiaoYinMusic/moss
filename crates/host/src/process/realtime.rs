//! Scheduling for the plugin process's audio thread.

use std::time::Duration;

/// Makes the calling thread as urgent as the app's own audio thread, which waits
/// for it. Without this, other programs delay it by up to several milliseconds.
///
/// `period` is how often it has work to do. Returns whether macOS agreed.
pub fn make_realtime(period: Duration) -> bool {
    // An estimate. A thread that uses more is not stopped. macOS refuses less.
    let computation = (period / 2).max(Duration::from_micros(50));
    let mut policy = libc::thread_time_constraint_policy {
        period: to_ticks(period),
        computation: to_ticks(computation),
        constraint: to_ticks(period.max(computation)),
        preemptible: 1,
    };
    // SAFETY: applies to the calling thread. The pointer is to a local with the
    // layout and the size that this kind of policy has.
    let result = unsafe {
        libc::thread_policy_set(
            libc::pthread_mach_thread_np(libc::pthread_self()),
            libc::THREAD_TIME_CONSTRAINT_POLICY as libc::thread_policy_flavor_t,
            (&raw mut policy).cast(),
            libc::THREAD_TIME_CONSTRAINT_POLICY_COUNT,
        )
    };
    result == libc::KERN_SUCCESS
}

/// Converts to the unit of `mach_absolute_time`.
fn to_ticks(time: Duration) -> u32 {
    #[expect(deprecated, reason = "a crate only for this would be excessive")]
    let (nanos, ticks) = {
        let mut base = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: the pointer is to a local.
        unsafe { libc::mach_timebase_info(&mut base) };
        (u128::from(base.numer.max(1)), u128::from(base.denom))
    };
    (time.as_nanos() * ticks / nanos) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_accepts_the_policy() {
        // 16 frames at 192 kHz, and 4096 at 44.1 kHz.
        for period in [83, 92_880].map(Duration::from_micros) {
            std::thread::spawn(move || assert!(make_realtime(period), "{period:?}"))
                .join()
                .unwrap();
        }
    }
}
