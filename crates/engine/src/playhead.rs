//! Publishes the transport position from the audio thread to the UI.
//!
//! A callback renders audio that is heard some 20 ms later. Publishing only the
//! newest position would therefore make the UI guess backwards across starts,
//! seeks and loop wraps. Instead every block leaves an [`Anchor`] saying which
//! position is heard when, and the UI looks up the one that is audible now.
//!
//! Anchors sit in an overwriting ring of small seqlocks. Writing is wait-free;
//! a reader that races with the writer notices and gives up.

use std::sync::atomic::{AtomicU64, Ordering::*, fence};

/// Must hold every anchor between rendering and hearing, or the playhead never
/// moves. Usually that is about ten, but wireless outputs can add seconds, and
/// this covers 2.7 s even with 32-frame blocks at 48 kHz.
const SLOTS: usize = 4096;

/// How far to extrapolate past an anchor. The playhead freezes if the audio
/// thread stalls for longer than this.
const MAX_EXTRAPOLATION_NANOS: u64 = 50_000_000;

/// "Position `ticks` is heard at `host_nanos`, advancing at this rate."
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Anchor {
    pub host_nanos: u64,
    pub ticks: f64,
    /// Zero while stopped.
    pub ticks_per_second: f64,
    /// How many jumps the transport had made.
    pub seeks: u64,
}

#[derive(Default)]
struct Slot {
    /// `2n + 1` while anchor `n` is being written, `2n + 2` once it is done.
    sequence: AtomicU64,
    host_nanos: AtomicU64,
    ticks: AtomicU64,
    ticks_per_second: AtomicU64,
    seeks: AtomicU64,
}

pub(crate) struct Playhead {
    written: AtomicU64,
    slots: [Slot; SLOTS],
}

impl Default for Playhead {
    fn default() -> Self {
        Self {
            written: AtomicU64::new(0),
            slots: std::array::from_fn(|_| Slot::default()),
        }
    }
}

impl Playhead {
    /// Only one thread may publish.
    pub fn publish(&self, anchor: Anchor) {
        let n = self.written.load(Relaxed);
        let slot = &self.slots[n as usize % SLOTS];
        slot.sequence.store(2 * n + 1, Relaxed);
        fence(Release);
        slot.host_nanos.store(anchor.host_nanos, Relaxed);
        slot.ticks.store(anchor.ticks.to_bits(), Relaxed);
        slot.ticks_per_second
            .store(anchor.ticks_per_second.to_bits(), Relaxed);
        slot.seeks.store(anchor.seeks, Relaxed);
        slot.sequence.store(2 * n + 2, Release);
        self.written.store(n + 1, Release);
    }

    fn read(&self, n: u64) -> Option<Anchor> {
        let slot = &self.slots[n as usize % SLOTS];
        if slot.sequence.load(Acquire) != 2 * n + 2 {
            return None;
        }
        let anchor = Anchor {
            host_nanos: slot.host_nanos.load(Relaxed),
            ticks: f64::from_bits(slot.ticks.load(Relaxed)),
            ticks_per_second: f64::from_bits(slot.ticks_per_second.load(Relaxed)),
            seeks: slot.seeks.load(Relaxed),
        };
        fence(Acquire);
        (slot.sequence.load(Relaxed) == 2 * n + 2).then_some(anchor)
    }

    /// The position heard at `host_nanos`, in ticks, and the number of jumps
    /// before it. `None` if nothing published is audible yet.
    pub fn at(&self, host_nanos: u64) -> Option<(f64, u64)> {
        let written = self.written.load(Acquire);
        for n in (written.saturating_sub(SLOTS as u64)..written).rev() {
            // `None` means the writer lapped us, so older anchors are gone too.
            let anchor = self.read(n)?;
            if anchor.host_nanos <= host_nanos {
                let elapsed = (host_nanos - anchor.host_nanos).min(MAX_EXTRAPOLATION_NANOS);
                let covered = elapsed as f64 * 1e-9 * anchor.ticks_per_second;
                return Some((anchor.ticks + covered, anchor.seeks));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    const MS: u64 = 1_000_000;

    #[test]
    fn follows_what_is_heard_across_a_loop_and_a_stop() {
        let playhead = Playhead::default();
        assert_eq!(playhead.at(5), None);
        for (ms, ticks, ticks_per_second) in [
            (100, 0.0, 1_000.0),
            (110, 10.0, 1_000.0),
            (115, 2.0, 1_000.0), // the loop wraps
            (120, 7.0, 0.0),     // stop
        ] {
            playhead.publish(Anchor {
                host_nanos: ms * MS,
                ticks,
                ticks_per_second,
                seeks: 0,
            });
        }
        assert_eq!(playhead.at(99 * MS), None);
        assert_eq!(playhead.at(105 * MS), Some((5.0, 0)));
        assert_eq!(playhead.at(114 * MS), Some((14.0, 0)));
        assert_eq!(playhead.at(116 * MS), Some((3.0, 0)));
        assert_eq!(playhead.at(900 * MS), Some((7.0, 0)));
    }

    #[test]
    fn works_with_seconds_of_latency() {
        let playhead = Playhead::default();
        for n in 0..10_000u64 {
            playhead.publish(Anchor {
                host_nanos: 2_000 * MS + n * MS,
                ticks: n as f64,
                ticks_per_second: 1_000.0,
                seeks: 0,
            });
            if n >= 2_000 {
                assert_eq!(playhead.at(n * MS), Some(((n - 2_000) as f64, 0)));
            }
        }
    }

    #[test]
    fn freezes_when_the_audio_thread_stalls() {
        let playhead = Playhead::default();
        playhead.publish(Anchor {
            host_nanos: 0,
            ticks: 0.0,
            ticks_per_second: 1_000.0,
            seeks: 0,
        });
        assert_eq!(playhead.at(10_000 * MS), Some((50.0, 0)));
    }

    #[test]
    fn a_racing_reader_never_sees_a_torn_anchor() {
        let playhead = Playhead::default();
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for n in 0..2_000_000u64 {
                    playhead.publish(Anchor {
                        host_nanos: n,
                        ticks: n as f64,
                        ticks_per_second: -(n as f64),
                        seeks: n,
                    });
                }
                done.store(true, Relaxed);
            });
            while !done.load(Relaxed) {
                let written = playhead.written.load(Acquire);
                if let Some(a) = written.checked_sub(1).and_then(|n| playhead.read(n)) {
                    assert_eq!(a.ticks, a.host_nanos as f64);
                    assert_eq!((a.ticks_per_second, a.seeks), (-a.ticks, a.host_nanos));
                }
            }
        });
    }
}
