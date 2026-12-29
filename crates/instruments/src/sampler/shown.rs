//! What a window can see of a Sampler: where its notes are in their samples. These are atomics
//! that are written once in a block, but only while somebody looks.

use crate::wave::{Passing, Stage};
use moss_project_model::ZoneId;
use std::sync::atomic::{
    AtomicBool, AtomicU32,
    Ordering::{Acquire, Relaxed, Release},
};

/// So many notes can be seen at once.
const MOST: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// The newest notes, the last one first. The rest is `None`.
    pub voices: [Option<Seen>; MOST],
    /// How many sound.
    pub count: usize,
    /// Amp Env, Filter Env and Mod Env of the newest note.
    pub envelopes: [Passing; 3],
    /// What its two LFOs say, from -1 to 1.
    pub lfos: [f32; 2],
}

impl View {
    pub const SILENT: Self = {
        let over = Passing {
            stage: Stage::Over,
            way: 1.,
            level: 0.,
        };
        Self {
            voices: [None; _],
            count: 0,
            envelopes: [over; 3],
            lfos: [0.; 2],
        }
    };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    pub zone: ZoneId,
    /// Which one of its file it plays.
    pub frame: u32,
    /// With its envelope and its velocity.
    pub level: f32,
}

/// Four words for the zone, then the frame and the level. Behind the last note is a zone of 0.
type Row = [AtomicU32; 6];

#[derive(Default)]
pub struct Shown {
    is_asked: AtomicBool,
    /// Whether the rest is new.
    is_there: AtomicBool,
    rows: [Row; MOST],
    count: AtomicU32,
    /// For each envelope its stage, its way and its level.
    envelopes: [[AtomicU32; 3]; 3],
    lfos: [AtomicU32; 2],
}

impl Shown {
    /// Asks for one more second. The first time nothing is there yet.
    pub fn read(&self) -> Option<View> {
        self.is_asked.store(true, Relaxed);
        // What is read before this may be older.
        if !self.is_there.load(Acquire) {
            return None;
        }
        let number = |cell: &AtomicU32| f32::from_bits(cell.load(Relaxed));
        let seen = |row: &Row| {
            let words = row[..4].iter().map(|word| word.load(Relaxed));
            let zone = words.fold(0, |all, word| all << 32 | u128::from(word));
            (zone != 0).then(|| Seen {
                zone: ZoneId::from_raw(zone),
                frame: row[4].load(Relaxed),
                level: number(&row[5]),
            })
        };
        Some(View {
            voices: self.rows.each_ref().map(seen),
            count: self.count.load(Relaxed) as usize,
            envelopes: self
                .envelopes
                .each_ref()
                .map(|[stage, way, level]| Passing {
                    stage: Stage::ALL[stage.load(Relaxed) as usize],
                    way: number(way),
                    level: number(level),
                }),
            lfos: self.lfos.each_ref().map(number),
        })
    }

    /// Whether somebody has asked since the last time.
    pub fn is_asked(&self) -> bool {
        self.is_asked.swap(false, Relaxed)
    }

    pub fn write(&self, view: &View) {
        let set = |cell: &AtomicU32, x: f32| cell.store(x.to_bits(), Relaxed);
        for (row, seen) in self.rows.iter().zip(&view.voices) {
            let zone = seen.map_or(0, |seen| seen.zone.raw());
            for (i, word) in row[..4].iter().enumerate() {
                word.store((zone >> (96 - 32 * i)) as u32, Relaxed);
            }
            if let Some(seen) = seen {
                row[4].store(seen.frame, Relaxed);
                set(&row[5], seen.level);
            }
        }
        self.count.store(view.count as u32, Relaxed);
        for ([stage, way, level], envelope) in self.envelopes.iter().zip(&view.envelopes) {
            stage.store(envelope.stage as u32, Relaxed);
            set(way, envelope.way);
            set(level, envelope.level);
        }
        for (cell, lfo) in self.lfos.iter().zip(view.lfos) {
            set(cell, lfo);
        }
        self.is_there.store(true, Release);
    }

    /// Nobody has looked for a while, and the next one shall not see what is old.
    pub fn end(&self) {
        self.is_there.store(false, Relaxed);
    }
}
