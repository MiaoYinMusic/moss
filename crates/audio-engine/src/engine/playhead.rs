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

/// Where playback was at some moment, as it was heard.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Heard {
    /// The musical position. Negative during a count-in before the first bar.
    pub tick: f64,
    /// How often the cycle had jumped back since playback started. So it tells the
    /// passes of a recording apart, beginning with 0.
    pub pass: u32,
    /// Which seek this belongs to, so that what was heard before a jump can be
    /// told from what comes after it.
    pub seeks: u64,
    /// Whether the position was moving, also during a count-in.
    pub playing: bool,
}

/// A time during which the position moves evenly, or not at all. It ends with a
/// jump, a loop, a stop or another tempo.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Run {
    /// Counts up with each run.
    pub number: u64,
    /// When its beginning is heard, and the position there.
    pub nanos: u64,
    pub tick: f64,
    /// Zero while stopped.
    pub ticks_per_second: f64,
    /// See [`Heard::pass`].
    pub pass: u32,
    /// How many jumps the app had asked for.
    pub seeks: u64,
}

/// "Position `ticks` of this run is heard at `host_nanos`."
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Anchor {
    pub host_nanos: u64,
    pub ticks: f64,
    pub run: Run,
}

#[derive(Default)]
struct Slot {
    /// `2n + 1` while anchor `n` is being written, `2n + 2` once it is done.
    sequence: AtomicU64,
    words: [AtomicU64; WORDS],
}

const WORDS: usize = 8;

impl Anchor {
    fn to_words(self) -> [u64; WORDS] {
        [
            self.host_nanos,
            self.ticks.to_bits(),
            self.run.number,
            self.run.nanos,
            self.run.tick.to_bits(),
            self.run.ticks_per_second.to_bits(),
            self.run.pass.into(),
            self.run.seeks,
        ]
    }

    fn from_words(words: [u64; WORDS]) -> Self {
        Self {
            host_nanos: words[0],
            ticks: f64::from_bits(words[1]),
            run: Run {
                number: words[2],
                nanos: words[3],
                tick: f64::from_bits(words[4]),
                ticks_per_second: f64::from_bits(words[5]),
                pass: words[6] as u32,
                seeks: words[7],
            },
        }
    }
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
        for (word, value) in slot.words.iter().zip(anchor.to_words()) {
            word.store(value, Relaxed);
        }
        slot.sequence.store(2 * n + 2, Release);
        self.written.store(n + 1, Release);
    }

    fn read(&self, n: u64) -> Option<Anchor> {
        let slot = &self.slots[n as usize % SLOTS];
        if slot.sequence.load(Acquire) != 2 * n + 2 {
            return None;
        }
        let words = std::array::from_fn(|i| slot.words[i].load(Relaxed));
        fence(Acquire);
        (slot.sequence.load(Relaxed) == 2 * n + 2).then(|| Anchor::from_words(words))
    }

    /// The newest anchor that is audible at `host_nanos`. `None` if nothing
    /// published is audible yet, or if that was too long ago.
    ///
    /// Any thread may call this, also the one that records audio: it does not wait,
    /// and usually looks at no more than a few dozen anchors.
    pub fn anchor_at(&self, host_nanos: u64) -> Option<Anchor> {
        let written = self.written.load(Acquire);
        (written.saturating_sub(SLOTS as u64)..written)
            .rev()
            // `None` means the writer lapped us, so older anchors are gone too.
            .map_while(|n| self.read(n))
            .find(|anchor| anchor.host_nanos <= host_nanos)
    }

    /// What is heard at `host_nanos`.
    pub fn at(&self, host_nanos: u64) -> Option<Heard> {
        self.anchor_at(host_nanos).map(|a| a.heard_at(host_nanos))
    }
}

impl Anchor {
    pub fn heard_at(&self, host_nanos: u64) -> Heard {
        let elapsed = (host_nanos - self.host_nanos).min(MAX_EXTRAPOLATION_NANOS);
        let covered = elapsed as f64 * 1e-9 * self.run.ticks_per_second;
        Heard {
            // Right after a loop, it can be a fraction of a frame before the start.
            tick: (self.ticks + covered).max(self.run.tick),
            pass: self.run.pass,
            seeks: self.run.seeks,
            playing: self.run.ticks_per_second > 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    const MS: u64 = 1_000_000;
    const RUN: Run = Run {
        number: 1,
        nanos: 0,
        tick: 0.0,
        ticks_per_second: 1_000.0,
        pass: 0,
        seeks: 0,
    };

    #[test]
    fn follows_what_is_heard_across_a_loop_and_a_stop() {
        let playhead = Playhead::default();
        assert_eq!(playhead.at(5), None);
        for (ms, ticks, ticks_per_second, pass) in [
            (100, 0.0, 1_000.0, 0),
            (110, 10.0, 1_000.0, 0),
            (115, 1.5, 1_000.0, 1), // the loop wraps, half a frame early
            (120, 7.0, 0.0, 1),     // stop
        ] {
            playhead.publish(Anchor {
                host_nanos: ms * MS,
                ticks,
                run: Run {
                    tick: if pass == 1 && ticks < 7.0 { 2.0 } else { 0.0 },
                    ticks_per_second,
                    pass,
                    ..Run::default()
                },
            });
        }
        let heard = |ms: u64| playhead.at(ms * MS).map(|h| (h.tick, h.pass, h.playing));
        assert_eq!(heard(99), None);
        assert_eq!(heard(105), Some((5.0, 0, true)));
        assert_eq!(heard(114), Some((14.0, 0, true)));
        assert_eq!(heard(115), Some((2.0, 1, true)));
        assert_eq!(heard(117), Some((3.5, 1, true)));
        assert_eq!(heard(900), Some((7.0, 1, false)));
    }

    #[test]
    fn works_with_seconds_of_latency() {
        let playhead = Playhead::default();
        for n in 0..10_000u64 {
            playhead.publish(Anchor {
                host_nanos: 2_000 * MS + n * MS,
                ticks: n as f64,
                run: RUN,
            });
            if n >= 2_000 {
                let heard = playhead.at(n * MS).unwrap();
                assert_eq!(heard.tick, (n - 2_000) as f64);
            }
        }
    }

    #[test]
    fn freezes_when_the_audio_thread_stalls() {
        let playhead = Playhead::default();
        playhead.publish(Anchor {
            host_nanos: 0,
            ticks: 0.0,
            run: RUN,
        });
        assert_eq!(playhead.at(10_000 * MS).unwrap().tick, 50.0);
    }

    #[test]
    fn a_racing_reader_never_sees_a_torn_anchor() {
        let playhead = Playhead::default();
        const COUNT: u64 = 2_000_000;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for n in 0..COUNT {
                    playhead.publish(Anchor {
                        host_nanos: n,
                        ticks: n as f64,
                        run: Run { seeks: n, ..RUN },
                    });
                }
            });
            let start = Instant::now();
            loop {
                assert!(start.elapsed() < Duration::from_secs(60), "no final anchor");
                let written = playhead.written.load(Acquire);
                if let Some(a) = written.checked_sub(1).and_then(|n| playhead.read(n)) {
                    assert_eq!(a.ticks, a.host_nanos as f64);
                    assert_eq!(a.run.seeks, a.host_nanos);
                    if written == COUNT {
                        break;
                    }
                }
            }
        });
    }
}
