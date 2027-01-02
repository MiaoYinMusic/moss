//! All knobs of the Sampler. Songs hold these numbers: what is here never changes.

use moss_sound_kit::{
    Kind, Parameter,
    Unit::{self, *},
    choice, list, log2, octaves, percent, range, switch,
};
use std::f64::consts::LOG2_E;

use crate::{clock::FRAMES, db, wave::parameters::NOTES};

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
pub static KNOBS: [Parameter; COUNT] = {
    let mut all = [OLD[0]; COUNT];
    let at = put(&mut all, 0, "", &OLD);
    let at = put(&mut all, at, "", &PLAYED);
    let at = put(&mut all, at, "", &SHAPED);
    let at = put(&mut all, at, "", &HELD);
    let at = put(&mut all, at, "LFO 1", &lfo(2060));
    let at = put(&mut all, at, "LFO 2", &lfo(2070));
    let at = put(&mut all, at, "LFO 1", &all_targets(7000));
    let at = put(&mut all, at, "LFO 2", &all_targets(7010));
    let at = put(&mut all, at, "Random", &all_targets(7020));
    let at = put(&mut all, at, "Mod Env", &FROM_MOD_ENV);
    let at = put(&mut all, at, "Velocity", &FROM_VELOCITY);
    let at = put(&mut all, at, "Key", &FROM_KEY);
    let at = put(&mut all, at, "Mod Wheel", &FROM_MOD_WHEEL);
    let at = put(&mut all, at, "Pressure", &FROM_PRESSURE);
    assert!(at == COUNT);
    all
};
const COUNT: usize = OLD.len() + PLAYED.len() + SHAPED.len() + HELD.len() + 12 + AMOUNTS;

const OLD: [Parameter; 17] = [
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

const PLAYED: [Parameter; 9] = [
    list(2041, "Play Mode", &["Poly", "Mono", "Legato"], 8, 0.),
    time(2042, "Glide", 0.),
    linear(2043, "Bend Range", Semitones, 0., 24., 2.),
    linear(2044, "Tune", Semitones, -24., 24., 0.),
    switch(2045, "Fixed Pitch", false),
    switch(2046, "Gate", false),
    percent(2047, "Start Offset", 0.),
    linear(2048, "Layer Fade", Factor, 0., 40., 0.),
    linear(2049, "Wheel Vibrato", Cents, 0., 100., 50.),
];

const SHAPED: [Parameter; 4] = [
    list(2050, "Slope", &["12 dB", "24 dB"], 8, 0.),
    linear(2051, "Drive", Decibels, 0., 24., 0.),
    range(2052, "Sample Rate", Hertz, 6000., 20000., 48000., 48000.),
    linear(2053, "Bits", Factor, 4., 16., 16.),
];

const HELD: [Parameter; 5] = [
    time(2054, "Amp Hold", 0.),
    time(2055, "Mod Env Attack", 0.),
    time(2056, "Mod Env Decay", 380.),
    percent(2057, "Mod Env Sustain", 0.),
    time(2058, "Mod Env Release", 240.),
];

const fn lfo(first: u16) -> [Parameter; 6] {
    [
        list(
            first,
            "Shape",
            &["Sine", "Triangle", "Saw Up", "Saw Down", "Square", "Random"],
            16,
            0.,
        ),
        range(first + 1, "Rate", Hertz, 0., 2., 34., 2.),
        switch(first + 2, "Sync", false),
        list(first + 3, "Note", NOTES, 64, 13.),
        list(first + 4, "Mode", &["Free", "Retrigger", "Once"], 8, 1.),
        time(first + 5, "Fade In", 0.),
    ]
}

/// How far each source moves each target: 7000 + 10 × source + target. All are off at first.
pub const FIRST_AMOUNT: u16 = 7000;
const AMOUNTS: usize = 32;

const fn to_pitch(id: u16, most: f64) -> Parameter {
    linear(id, "to Pitch", Semitones, -most, most, 0.)
}
const fn to_cutoff(id: u16) -> Parameter {
    linear(id, "to Cutoff", Semitones, -72., 72., 0.)
}
const fn to_level(id: u16) -> Parameter {
    linear(id, "to Level", Decibels, -24., 24., 0.)
}
const fn to_pan(id: u16) -> Parameter {
    linear(id, "to Pan", Percent, -100., 100., 0.)
}
const fn to_start(id: u16) -> Parameter {
    linear(id, "to Start Offset", Percent, -100., 100., 0.)
}
const fn all_targets(first: u16) -> [Parameter; 5] {
    [
        to_pitch(first, 12.),
        to_cutoff(first + 1),
        to_level(first + 2),
        to_pan(first + 3),
        to_start(first + 4),
    ]
}
const FROM_MOD_ENV: [Parameter; 4] = [
    to_pitch(7030, 48.),
    to_cutoff(7031),
    to_level(7032),
    to_pan(7033),
];
const FROM_VELOCITY: [Parameter; 4] = [
    to_pitch(7040, 12.),
    to_cutoff(7041),
    to_level(7042),
    to_start(7044),
];
/// Key Track is that to Cutoff.
const FROM_KEY: [Parameter; 2] = [to_level(7052), to_pan(7053)];
const FROM_MOD_WHEEL: [Parameter; 4] = [
    to_pitch(7060, 12.),
    to_cutoff(7061),
    to_level(7062),
    to_start(7064),
];
const FROM_PRESSURE: [Parameter; 3] = [to_pitch(7070, 12.), to_cutoff(7071), to_level(7072)];

/// Puts a group behind the others and returns where the next one begins.
const fn put(
    all: &mut [Parameter],
    mut at: usize,
    group: &'static str,
    knobs: &[Parameter],
) -> usize {
    let mut i = 0;
    while i < knobs.len() {
        all[at] = Parameter { group, ..knobs[i] };
        (at, i) = (at + 1, i + 1);
    }
    at
}

/// The ids of all amounts, and where they are heard.
pub fn amounts(knobs: &Knobs) -> impl Iterator<Item = (u16, f64)> {
    let all = KNOBS.iter().zip(&knobs.ways).skip(COUNT - AMOUNTS);
    all.map(|(knob, way)| (knob.id, way.now))
}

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
            (2014 | 2051, _) => Self::Gain,
            (2001, _) => Self::Pitch,
            (2015 | 2047 | 2048 | 7004 | 7014 | 7024 | 7044 | 7064, _) => Self::Jump,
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

/// Something that people move, and where it is heard.
#[derive(Clone, Copy, Default)]
pub struct Way {
    pub goal: f64,
    at: Smooth,
}

impl Way {
    pub fn go(&mut self, part: f64) {
        self.at.go(self.goal, part);
    }

    pub fn arrive(&mut self) {
        self.at = Smooth::at(self.goal);
    }

    pub fn now(&self) -> f64 {
        self.at.now()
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
