//! All knobs of the Sampler. Songs hold these numbers: what is here never changes.

use moss_sound_kit::{
    Kind, Parameter,
    Unit::{self, *},
    choice, log2, octaves, percent, range,
};
use std::f64::consts::LOG2_E;

use crate::{clock::FRAMES, db};

const fn linear(
    id: u16,
    name: &'static str,
    unit: Unit,
    min: f64,
    max: f64,
    default: f64,
) -> Parameter {
    range(id, name, unit, min, (min + max) * 0.5, max, default)
}
const fn time(id: u16, name: &'static str, default: f64) -> Parameter {
    range(id, name, Milliseconds, 0., 200., 6600., default)
}

/// In the order of their ids. The first 17 are as old as the Sampler.
pub static KNOBS: [Parameter; 17] = [
    choice(
        2000,
        "Filter",
        &["Low Pass", "Band Pass", "High Pass", "Off"],
        3.,
    ),
    range(2001, "Cutoff", Hertz, 20., 1200., 20080., 1800.),
    percent(2002, "Resonance", 15.),
    linear(2003, "Env Depth", Semitones, -72., 72., 22.),
    percent(2004, "Key Track", 35.),
    percent(2005, "Velocity", 65.),
    time(2006, "Amp Attack", 0.),
    time(2007, "Amp Decay", 380.),
    percent(2008, "Amp Sustain", 100.),
    time(2009, "Amp Release", 240.),
    time(2010, "Filter Attack", 3.),
    time(2011, "Filter Decay", 320.),
    percent(2012, "Filter Sustain", 15.),
    time(2013, "Filter Release", 250.),
    linear(2014, "Level", Decibels, -60., 6., 0.),
    linear(2015, "Voices", Factor, 1., 64., 64.),
    choice(2040, "Mode", &["Classic", "One Shot", "Slice"], 0.),
];
const COUNT: usize = KNOBS.len();

const FIRST: u16 = KNOBS[0].id;

/// Where each knob is in [`KNOBS`], counted by id from the first one.
static PLACES: [u8; (KNOBS[COUNT - 1].id - FIRST) as usize + 1] = {
    let mut places = [u8::MAX; _];
    let mut i = 0;
    while i < COUNT {
        assert!(i == 0 || KNOBS[i - 1].id < KNOBS[i].id);
        places[(KNOBS[i].id - FIRST) as usize] = i as u8;
        i += 1;
    }
    places
};

#[inline(always)]
fn number(id: u16) -> usize {
    usize::from(PLACES[usize::from(id - FIRST)])
}

/// How a knob gets to where it was turned.
#[derive(Clone, Copy, PartialEq)]
enum Law {
    /// At once: a menu, a switch, or what a note only asks at its beginning.
    Jump,
    /// In a smooth way, in its own unit.
    Own,
    /// As a gain. In decibels the way down would end in a click.
    Gain,
    /// In octaves.
    Pitch,
}

impl Law {
    fn of(knob: &Parameter) -> Self {
        match (knob.id, knob.kind) {
            (2014, _) => Self::Gain,
            (2001, _) => Self::Pitch,
            (2015, _) => Self::Jump,
            (_, Kind::Range { unit, .. }) if unit != Milliseconds => Self::Own,
            _ => Self::Jump,
        }
    }

    fn apply(self, value: f64) -> f64 {
        match self {
            Self::Jump | Self::Own => value,
            Self::Gain => db(value),
            Self::Pitch => log2(value),
        }
    }
}

/// Two low passes in a row, from step to step. Whatever can jump goes through it, and the
/// jump is no click any more. It is there after some 20 ms.
#[derive(Clone, Copy, Default)]
pub struct Smooth {
    first: f64,
    now: f64,
}

impl Smooth {
    pub fn at(value: f64) -> Self {
        Self {
            first: value,
            now: value,
        }
    }

    pub fn now(&self) -> f64 {
        self.now
    }

    /// How much of the way each of the two goes in a step.
    pub fn part(rate: f64) -> f64 {
        1. - octaves(-(FRAMES as f64) / (0.003 * rate) * LOG2_E)
    }

    /// Goes on for a step. Returns whether it is there.
    pub fn go(&mut self, goal: f64, part: f64) -> bool {
        self.first += part * (goal - self.first);
        self.now += part * (self.first - self.now);
        let near = 1e-7 * (goal.abs() + 1e-3);
        let is_there = (goal - self.now).abs() <= near && (goal - self.first).abs() <= near;
        if is_there {
            *self = Self::at(goal);
        }
        is_there
    }
}

/// Where the knobs are, those with [`Law::Gain`] and [`Law::Pitch`] in that unit.
pub struct Knobs {
    laws: [Law; COUNT],
    goals: [f64; COUNT],
    ways: [Smooth; COUNT],
    /// Those that are on their way.
    moving: u128,
}

impl Knobs {
    pub fn new(value: impl Fn(usize) -> f64) -> Self {
        let laws = KNOBS.each_ref().map(Law::of);
        let goals = std::array::from_fn(|i| laws[i].apply(value(i)));
        Self {
            laws,
            goals,
            ways: goals.map(Smooth::at),
            moving: 0,
        }
    }

    /// Turns the knob at this place in [`KNOBS`].
    pub fn turn(&mut self, i: usize, value: f64) {
        let value = self.laws[i].apply(value);
        self.goals[i] = value;
        if self.laws[i] == Law::Jump {
            self.ways[i] = Smooth::at(value);
        } else {
            self.moving |= 1 << i;
        }
    }

    pub fn go(&mut self, part: f64) {
        let mut moving = self.moving;
        while moving != 0 {
            let i = moving.trailing_zeros() as usize;
            moving &= moving - 1;
            if self.ways[i].go(self.goals[i], part) {
                self.moving &= !(1 << i);
            }
        }
    }

    /// Nothing sounds, so nobody hears a jump.
    pub fn arrive(&mut self) {
        if self.moving != 0 {
            self.ways = self.goals.map(Smooth::at);
            self.moving = 0;
        }
    }

    /// Where it is heard.
    #[inline(always)]
    pub fn now(&self, id: u16) -> f64 {
        self.ways[number(id)].now
    }

    /// Where it was turned. A note takes this for what it asks only at its beginning.
    #[inline(always)]
    pub fn goal(&self, id: u16) -> f64 {
        self.goals[number(id)]
    }
}
