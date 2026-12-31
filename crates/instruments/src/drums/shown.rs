//! What a window can see of the Drums while they play: atomics that are written once in a block,
//! but only while somebody looks.

use super::parameters::PADS;
use crate::wave::Numbers;
use std::sync::atomic::{
    AtomicBool, AtomicU8, AtomicU32,
    Ordering::{Acquire, Relaxed, Release},
};

const PAD: usize = PADS.len();

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    /// How often each pad was hit.
    pub hits: [u32; PAD],
    /// How hard the last of these hits was, as MIDI counts it. 0 before the first one.
    pub velocities: [u8; PAD],
    /// The seconds since the last of these hits, for a line that moves over the picture.
    pub ages: [f32; PAD],
    /// How loud each pad is now, where 1 is full scale.
    pub levels: [f32; PAD],
    /// The same of both sides of the whole kit.
    pub output: [f32; 2],
    /// Whether the gate of the room is open, from 0 to 1.
    pub room: f32,
    /// By how many decibels Glue makes the kit softer.
    pub reduction: f32,
}

#[derive(Default)]
pub struct Shown {
    is_asked: AtomicBool,
    /// Whether the rest is new.
    is_there: AtomicBool,
    hits: [AtomicU32; PAD],
    velocities: [AtomicU8; PAD],
    ages: Numbers<PAD>,
    levels: Numbers<PAD>,
    /// Both sides, the gate and Glue.
    kit: Numbers<4>,
}

impl Shown {
    /// Asks for one more second. The first time nothing is there yet.
    pub fn read(&self) -> Option<View> {
        self.is_asked.store(true, Relaxed);
        // What is read before this may be older.
        if !self.is_there.load(Acquire) {
            return None;
        }
        let [left, right, room, reduction] = self.kit.read();
        Some(View {
            // The velocity is that of this hit or of a later one.
            hits: self.hits.each_ref().map(|hits| hits.load(Acquire)),
            velocities: self.velocities.each_ref().map(|it| it.load(Relaxed)),
            ages: self.ages.read(),
            levels: self.levels.read(),
            output: [left, right],
            room,
            reduction,
        })
    }

    /// Whether somebody has asked since the last time.
    pub fn is_asked(&self) -> bool {
        self.is_asked.swap(false, Relaxed)
    }

    pub fn write(&self, view: &View) {
        for (cell, velocity) in self.velocities.iter().zip(view.velocities) {
            cell.store(velocity, Relaxed);
        }
        for (cell, hits) in self.hits.iter().zip(view.hits) {
            cell.store(hits, Release);
        }
        self.ages.write(&view.ages);
        self.levels.write(&view.levels);
        let [left, right] = view.output;
        self.kit.write(&[left, right, view.room, view.reduction]);
        self.is_there.store(true, Release);
    }

    /// Nobody has looked for a while, and the next one shall not see what is old.
    pub fn end(&self) {
        self.is_there.store(false, Relaxed);
    }
}
