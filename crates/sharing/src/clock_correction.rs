//! Dates edits in the time of the server, also while nobody can ask it.

use crate::wire;

/// Server time minus the time of this computer, as it was measured the last time.
///
/// It fits the clock of this computer as it was then. When somebody sets that clock,
/// `Client::clock_correction` moves a measurement of this run of Moss along. For a saved one,
/// nobody can tell a clock that was put right from a computer that was started again. Then
/// nothing is corrected, as on a computer that was never connected, until the server answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockCorrection {
    pub milliseconds: i64,
    /// When this computer was started, in the time of its own clock. Setting the clock moves
    /// this by as much, and nothing else does.
    pub started_ms: i64,
}

impl ClockCorrection {
    /// Less than this makes no difference: a delayed answer of the server, or a clock that the
    /// system keeps right in small steps.
    pub const TOLERANCE_MS: i64 = 1_000;

    /// Measured just now.
    pub fn new(milliseconds: i64) -> Self {
        Self {
            milliseconds,
            started_ms: started_ms(),
        }
    }

    /// Only for a measurement from this run. The computer cannot have restarted since.
    pub(crate) fn adjusted(self) -> Self {
        let started_ms = started_ms();
        let set_by = started_ms.saturating_sub(self.started_ms);
        Self {
            milliseconds: self.milliseconds.saturating_sub(set_by),
            started_ms,
        }
    }

    /// What to add to the time of this computer now, in milliseconds.
    pub fn now(&self) -> i64 {
        let set_by = started_ms().saturating_sub(self.started_ms);
        match set_by.saturating_abs() < Self::TOLERANCE_MS {
            true => self.milliseconds,
            false => 0,
        }
    }
}

fn started_ms() -> i64 {
    wire::calendar() / 1_000 - since_start_ms()
}

#[cfg(windows)]
use crate::windows::since_start_ms;

#[cfg(unix)]
fn since_start_ms() -> i64 {
    // Both count sleep, and go on evenly when somebody sets the clock. `Instant` stops on a
    // Mac that sleeps.
    #[cfg(target_os = "macos")]
    const SINCE_START: libc::clockid_t = libc::CLOCK_MONOTONIC;
    #[cfg(not(target_os = "macos"))]
    const SINCE_START: libc::clockid_t = libc::CLOCK_BOOTTIME;
    clock_us(SINCE_START) / 1_000
}

#[cfg(unix)]
pub(crate) fn clock_us(clock: libc::clockid_t) -> i64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the call only writes to `time`. It cannot fail with a clock that exists.
    unsafe { libc::clock_gettime(clock, &mut time) };
    time.tv_sec * 1_000_000 + time.tv_nsec / 1_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_correction_ends_when_the_clock_is_set_or_the_computer_starts_again() {
        let measured = ClockCorrection::new(-300_000);
        assert_eq!(measured.now(), -300_000);
        // The five minutes were put right, by hand or by the system, or it was started later.
        for set_by in [-300_000, -2_000, 2_000, 86_400_000] {
            let before = ClockCorrection {
                started_ms: measured.started_ms - set_by,
                ..measured
            };
            assert_eq!(before.now(), 0, "{set_by}");
        }
        // The system steers the clock a little all the time.
        for steered_by in [-300, 300] {
            let before = ClockCorrection {
                started_ms: measured.started_ms - steered_by,
                ..measured
            };
            assert_eq!(before.now(), -300_000, "{steered_by}");
        }
    }

    /// The system says when it was started, and moves that when somebody sets the clock.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_start_is_the_one_that_the_system_moves_with_the_clock() {
        let mut start = libc::timeval {
            tv_sec: 0,
            tv_usec: 0,
        };
        let mut size = size_of::<libc::timeval>();
        // SAFETY: the name ends with a zero, and `size` is the size of `start`.
        let result = unsafe {
            libc::sysctlbyname(
                c"kern.boottime".as_ptr(),
                (&raw mut start).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        assert_eq!(result, 0);
        let expected = start.tv_sec * 1_000 + i64::from(start.tv_usec) / 1_000;
        assert!((started_ms() - expected).abs() < 100);
    }
}
