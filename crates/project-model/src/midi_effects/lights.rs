//! What the MIDI effects do just now, for their windows.

use crate::Ticks;
use std::sync::atomic::{
    AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

/// A note on its way through the effects of a track, or what an arpeggiator does with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MidiLight {
    /// The player is ahead of what is heard, so a window shows it when this time has come.
    /// While the song stands still, the keyboard has a clock of its own, and it counts at once.
    pub tick: Ticks,
    /// How many of the active effects it has passed: 0 is what goes into the first one.
    pub passed: usize,
    pub kind: MidiLightKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiLightKind {
    /// Velocity 0 is a release.
    Note { key: u8, velocity: u8 },
    /// After a Clear, a note that sounds already and is not struck now. Its tick is the one at
    /// which it began, or that of the Clear if it is a key that the keyboard holds over the end
    /// of a loop or over a turn of a knob.
    Again { key: u8, velocity: u8 },
    /// The next effect is an arpeggiator and is at this step of its pattern, from zero on.
    Step(usize),
    /// The next effect is an arpeggiator, and at this tick its chord began, from which it counts.
    /// After a Clear it comes again, with the same tick.
    Begins,
    /// Forget earlier lights. After a stop or a jump, what still sounds follows, each as an
    /// `Again`.
    /// After missed lights, this comes at the tick of the first light still available.
    Clear,
    /// The same where a region ends. The player goes on, so a window that waits until the player
    /// has stopped or jumped goes on waiting.
    RegionEnd,
}

const RING: u64 = 256;
/// In the place of a step, which has at most [`super::MIDI_STEPS`].
const REGION_END: u64 = 60;
const AGAIN: u64 = 61;
const BEGINS: u64 = 62;
const CLEAR: u64 = 63;
/// The rest of a word is for the tick. That is enough for weeks.
const TICK_BITS: u32 = 40;
/// Of a cursor. That is enough for months of playing.
const COUNT_BITS: u32 = 32;

impl MidiLight {
    fn to_bits(self) -> u64 {
        let (key, velocity, step) = match self.kind {
            MidiLightKind::Note { key, velocity } => (key.into(), velocity.into(), 0),
            MidiLightKind::Again { key, velocity } => (key.into(), velocity.into(), AGAIN),
            MidiLightKind::Step(step) => (0, 0, step as u64 + 1),
            MidiLightKind::Begins => (0, 0, BEGINS),
            MidiLightKind::Clear => (0, 0, CLEAR),
            MidiLightKind::RegionEnd => (0, 0, REGION_END),
        };
        let what = step << 18 | (self.passed as u64) << 14 | velocity << 7 | key;
        what << TICK_BITS | self.tick as u64 & ((1 << TICK_BITS) - 1)
    }

    fn from_bits(bits: u64) -> Self {
        let what = bits >> TICK_BITS;
        // The tick can lie before the song.
        let tick = (bits << (64 - TICK_BITS)) as i64 >> (64 - TICK_BITS);
        let small = |from: u32| (what >> from & 127) as u8;
        Self {
            tick,
            passed: (what >> 14 & 15) as usize,
            kind: match what >> 18 {
                0 => MidiLightKind::Note {
                    key: small(0),
                    velocity: small(7),
                },
                AGAIN => MidiLightKind::Again {
                    key: small(0),
                    velocity: small(7),
                },
                BEGINS => MidiLightKind::Begins,
                CLEAR => MidiLightKind::Clear,
                REGION_END => MidiLightKind::RegionEnd,
                step => MidiLightKind::Step(step as usize - 1),
            },
        }
    }
}

/// The last lights of a track. Only its player writes them, and any number of windows read
/// them, each with a cursor of its own, so none takes a light away from another one. Nobody
/// waits for anybody.
#[derive(Debug)]
pub struct MidiLights {
    ring: [AtomicU64; RING as usize],
    /// The count begins at a number that no other lights of this run have.
    written: AtomicU64,
}

impl Default for MidiLights {
    fn default() -> Self {
        static MADE: AtomicU64 = AtomicU64::new(0);
        let number = MADE.fetch_add(1, Relaxed) + 1;
        Self {
            ring: [const { AtomicU64::new(0) }; RING as usize],
            written: AtomicU64::new(number << COUNT_BITS),
        }
    }
}

impl MidiLights {
    pub(super) fn show(&self, light: MidiLight) {
        let n = self.written.load(Acquire);
        self.ring[(n % RING) as usize].store(light.to_bits(), Release);
        self.written.store(n + 1, Release);
    }

    /// For a window that opens now and does not want to see what was before.
    pub fn now(&self) -> u64 {
        self.written.load(Acquire)
    }

    /// Whether this cursor is of these lights, and not of a track that was made anew since.
    pub fn knows(&self, cursor: u64) -> bool {
        cursor >> COUNT_BITS == self.now() >> COUNT_BITS
    }

    /// The lights still available since this cursor, or all of them if it is of others. A gap is
    /// followed by a `Clear` at the tick of the first light after it. If there is no light left,
    /// the cursor stays at the gap.
    pub fn read(&self, cursor: &mut u64, mut each: impl FnMut(MidiLight)) {
        let end = self.now();
        if !self.knows(*cursor) {
            *cursor = end >> COUNT_BITS << COUNT_BITS;
        }
        // The place behind the last one may be written just now.
        let start = (*cursor).max(end.saturating_sub(RING - 1));
        for n in start..end {
            let bits = self.ring[(n % RING) as usize].load(Acquire);
            if self.written.load(Acquire) < n + RING {
                let light = MidiLight::from_bits(bits);
                if n != *cursor {
                    each(MidiLight {
                        tick: light.tick,
                        passed: 0,
                        kind: MidiLightKind::Clear,
                    });
                }
                each(light);
                *cursor = n + 1;
            }
        }
    }
}
