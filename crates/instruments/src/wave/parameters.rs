//! All knobs of the Wave Synth, and an amount for each pair of a source and a target.
//! Songs hold these numbers: what is here never changes, and more goes to the end. Each menu
//! is a list with room, because the points of a curve count its places.
//!
//! A range has no room. An older Moss would play what lies beyond its end like the end and say
//! nothing, and each point of a curve, which is a share of the range, would mean another value.
//! So a wider range is a new knob with an id of its own. A default stays as well, because songs
//! and presets hold only what differs from it.

use super::{osc::Warp, tables};
use moss_sound_kit::{
    Parameter,
    Unit::{self, *},
    list, percent, range, switch,
};
use std::sync::OnceLock;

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
const fn signed(id: u16, name: &'static str) -> Parameter {
    range(id, name, Percent, -100., 0., 100., 0.)
}
const fn gain(id: u16, name: &'static str) -> Parameter {
    range(id, name, Decibels, -24., 0., 24., 0.)
}
// The audio thread turns positions into values with `octaves` alone. So for a curved range
// (max - mid) / (mid - min) is a power of two, but not where an effect does it by itself.
const fn cutoff(id: u16, name: &'static str, default: f64) -> Parameter {
    range(id, name, Hertz, 20., 1200., 20080., default)
}
const fn stage(id: u16, name: &'static str, default: f64) -> Parameter {
    range(id, name, Milliseconds, 0., 300., 19500., default)
}
const fn slow(id: u16) -> Parameter {
    range(id, "Rate", Hertz, 0., 0.5, 8.5, 0.5)
}
const fn frequency(id: u16, name: &'static str, default: f64) -> Parameter {
    range(id, name, Hertz, 20., 1000., 20000., default)
}
const fn low_cut(id: u16, default: f64) -> Parameter {
    range(id, "Low Cut", Hertz, 20., 160., 2000., default)
}

/// Lengths of notes in a song. A Delay ends at 1/1 D, as in the mixer.
pub(crate) const NOTES: &[&str] = &[
    "1/64 T", "1/64", "1/64 D", "1/32 T", "1/32", "1/32 D", "1/16 T", "1/16", "1/16 D", "1/8 T",
    "1/8", "1/8 D", "1/4 T", "1/4", "1/4 D", "1/2 T", "1/2", "1/2 D", "1/1 T", "1/1", "1/1 D",
    "2 Bars", "4 Bars", "8 Bars",
];

const GLOBAL: [Parameter; 11] = [
    linear(4000, "Level", Decibels, -60., 6., -12.),
    linear(4001, "Voices", Count, 1., 16., 16.),
    list(4002, "Play Mode", &["Poly", "Mono", "Legato"], 16, 0.),
    range(4003, "Glide", Milliseconds, 0., 200., 6600., 0.),
    linear(4004, "Bend Range", Semitones, 0., 24., 2.),
    percent(4005, "Velocity", 65.),
    linear(4006, "Pitch", Semitones, -12., 12., 0.),
    percent(4010, "Macro 1", 0.),
    percent(4011, "Macro 2", 0.),
    percent(4012, "Macro 3", 0.),
    percent(4013, "Macro 4", 0.),
];

const fn oscillator(id: u16, is_on: bool) -> [Parameter; 16] {
    [
        switch(id, "On", is_on),
        list(id + 1, "Table", &tables::NAMES, 128, 0.),
        // A new one plays a saw, so all that shapes it is heard at once. Osc B stays a sine,
        // which is what FM is mostly made with.
        percent(id + 2, "Position", if id == 4100 { 200. / 3. } else { 0. }),
        list(id + 3, "Warp", &Warp::NAMES, 16, 0.),
        signed(id + 4, "Warp Amount"),
        linear(id + 5, "Octave", Count, -4., 4., 0.),
        linear(id + 6, "Semitone", WholeSemitones, -12., 12., 0.),
        linear(id + 7, "Fine", Cents, -100., 100., 0.),
        linear(id + 8, "Unison", Count, 1., 16., 1.),
        linear(id + 9, "Detune", Cents, 0., 100., 12.),
        percent(id + 10, "Blend", 100.),
        percent(id + 11, "Width", 50.),
        linear(id + 12, "Phase", Degrees, 0., 360., 0.),
        percent(id + 13, "Random Phase", 100.),
        signed(id + 14, "Pan"),
        percent(id + 15, "Level", 70.),
    ]
}

const SUB: [Parameter; 4] = [
    switch(4160, "On", false),
    list(
        4161,
        "Shape",
        &["Sine", "Triangle", "Saw", "Square"],
        16,
        0.,
    ),
    linear(4162, "Octave", Count, -3., 0., -1.),
    percent(4163, "Level", 50.),
];
const NOISE: [Parameter; 3] = [
    switch(4170, "On", false),
    list(4171, "Color", &["White", "Pink", "Brown"], 16, 0.),
    percent(4172, "Level", 25.),
];
const FILTERS: &[&str] = &[
    "Low Pass 12",
    "Low Pass 24",
    "High Pass 12",
    "High Pass 24",
    "Band Pass 12",
    "Band Pass 24",
    "Notch 12",
    "Notch 24",
    "Comb +",
    "Comb −",
    "Formant",
];
const FILTER: [Parameter; 11] = [
    switch(4200, "On", false),
    list(4201, "Type", FILTERS, 32, 0.),
    cutoff(4202, "Cutoff", 20080.),
    percent(4203, "Resonance", 15.),
    linear(4204, "Drive", Decibels, 0., 24., 0.),
    percent(4205, "Key Track", 0.),
    percent(4206, "Mix", 100.),
    // Which sources go through it.
    switch(4207, "Osc A", true),
    switch(4208, "Osc B", true),
    switch(4209, "Sub", true),
    switch(4210, "Noise", true),
];

/// Env 1 is the loudness of a voice.
const fn envelope(n: u16) -> [Parameter; 5] {
    let id = 4300 + 20 * (n - 1);
    [
        stage(id, "Attack", 1.),
        stage(id + 1, "Hold", 0.),
        stage(id + 2, "Decay", 500.),
        percent(id + 3, "Sustain", if n == 1 { 100. } else { 0. }),
        stage(id + 4, "Release", 30.),
    ]
}

const SHAPES: &[&str] = &[
    "Sine", "Triangle", "Saw Up", "Saw Down", "Square", "Random", "Drawn",
];
macro_rules! points {
    ($($n:literal)*) => {
        [$([
            concat!("Point ", $n, " On"),
            concat!("Point ", $n, " Time"),
            concat!("Point ", $n, " Level"),
            concat!("Point ", $n, " Curve"),
        ]),*]
    };
}
/// What a drawn shape consists of.
const POINTS: [[&str; 4]; 16] = points!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16);

const fn lfo(n: u16) -> [Parameter; 70] {
    let id = 4400 + 100 * (n - 1);
    let mut all = [list(id, "Shape", SHAPES, 32, 0.); 70];
    all[1] = range(id + 1, "Rate", Hertz, 0., 2., 34., 2.);
    all[2] = switch(id + 2, "Sync", false);
    all[3] = list(id + 3, "Note", NOTES, 32, 13.);
    all[4] = list(id + 4, "Mode", &["Free", "Retrigger", "Once"], 16, 1.);
    all[5] = linear(id + 5, "Phase", Degrees, 0., 360., 0.);
    let mut k = 0;
    while k < POINTS.len() {
        let (at, id) = (6 + 4 * k, id + 10 + 4 * k as u16);
        let [on, time, level, curve] = POINTS[k];
        all[at] = switch(id, on, false);
        all[at + 1] = percent(id + 1, time, 0.);
        all[at + 2] = percent(id + 2, level, 0.);
        all[at + 3] = signed(id + 3, curve);
        k += 1;
    }
    all
}

/// Effects follow each other by Place, from the lowest to the highest.
const fn place(id: u16, default: f64) -> Parameter {
    linear(id, "Place", Factor, 0., 100., default)
}
const DRIVE: [Parameter; 6] = [
    switch(6000, "On", false),
    place(6001, 10.),
    list(6002, "Type", &["Soft", "Hard", "Fold"], 16, 0.),
    linear(6003, "Amount", Decibels, 0., 24., 12.),
    percent(6004, "Tone", 50.),
    percent(6005, "Mix", 100.),
];
const CHORUS: [Parameter; 7] = [
    switch(6100, "On", false),
    place(6101, 20.),
    slow(6102),
    percent(6103, "Depth", 40.),
    percent(6104, "Feedback", 0.),
    percent(6105, "Mix", 50.),
    // There the echoes are half as loud. At a Mix of 100 % the sides of a bass are 17 dB softer
    // than its middle under 120 Hz, and 11 dB if Depth is at 100 %, too. With 200 Hz these would
    // be 20 and 13, but a low chord would lose more of its width.
    range(6106, "Low Cut", Hertz, 20., 240., 2000., 160.),
];
const PHASER: [Parameter; 7] = [
    switch(6200, "On", false),
    place(6201, 30.),
    slow(6202),
    percent(6203, "Depth", 50.),
    cutoff(6204, "Center", 800.),
    percent(6205, "Feedback", 30.),
    percent(6206, "Mix", 50.),
];
// These four have the ranges of the mixer's own effects, which play them.
const DELAY: [Parameter; 10] = [
    switch(6300, "On", false),
    place(6301, 60.),
    switch(6302, "Sync", true),
    list(6303, "Note", NOTES.split_at(21).0, 32, 10.),
    range(6304, "Time", Milliseconds, 1., 250., 2000., 250.),
    range(6305, "Feedback", Percent, 0., 55., 110., 35.),
    switch(6306, "Ping-Pong", false),
    low_cut(6307, 80.),
    range(6308, "High Cut", Hertz, 1000., 6000., 20000., 12000.),
    percent(6309, "Mix", 25.),
];
const REVERB: [Parameter; 9] = [
    switch(6400, "On", false),
    place(6401, 70.),
    list(
        6402,
        "Type",
        &["Room", "Hall", "Plate", "Chamber", "Bloom", "Foil"],
        16,
        1.,
    ),
    range(6403, "Size", Percent, 25., 100., 175., 100.),
    range(6404, "Decay", Seconds, 0.2, 2., 20., 2.4),
    range(6405, "Pre-Delay", Milliseconds, 0., 35., 250., 24.),
    percent(6406, "Damping", 40.),
    low_cut(6407, 120.),
    percent(6408, "Mix", 25.),
];
const EQ: [Parameter; 8] = [
    switch(6500, "On", false),
    place(6501, 40.),
    frequency(6502, "Low Frequency", 100.),
    gain(6503, "Low Gain"),
    frequency(6504, "Mid Frequency", 1000.),
    gain(6505, "Mid Gain"),
    frequency(6506, "High Frequency", 8000.),
    gain(6507, "High Gain"),
];
const COMPRESSOR: [Parameter; 8] = [
    switch(6600, "On", false),
    place(6601, 50.),
    range(6602, "Threshold", Decibels, -60., -30., 0., -18.),
    range(6603, "Ratio", Ratio, 1., 4., 30., 4.),
    range(6604, "Attack", Milliseconds, 0.1, 10., 200., 10.),
    range(6605, "Release", Milliseconds, 5., 100., 3000., 150.),
    gain(6606, "Makeup Gain"),
    percent(6607, "Mix", 100.),
];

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

/// In the order of their ids.
pub static KNOBS: [Parameter; 411] = {
    let mut all = [GLOBAL[0]; 411];
    let mut at = put(&mut all, 0, "", &GLOBAL);
    at = put(&mut all, at, "Osc A", &oscillator(4100, true));
    at = put(&mut all, at, "Osc B", &oscillator(4130, false));
    at = put(&mut all, at, "Sub", &SUB);
    at = put(&mut all, at, "Noise", &NOISE);
    at = put(&mut all, at, "Filter", &FILTER);
    at = put(&mut all, at, "Env 1", &envelope(1));
    at = put(&mut all, at, "Env 2", &envelope(2));
    at = put(&mut all, at, "Env 3", &envelope(3));
    at = put(&mut all, at, "LFO 1", &lfo(1));
    at = put(&mut all, at, "LFO 2", &lfo(2));
    at = put(&mut all, at, "LFO 3", &lfo(3));
    at = put(&mut all, at, "LFO 4", &lfo(4));
    at = put(&mut all, at, "Drive", &DRIVE);
    at = put(&mut all, at, "Chorus", &CHORUS);
    at = put(&mut all, at, "Phaser", &PHASER);
    at = put(&mut all, at, "Delay", &DELAY);
    at = put(&mut all, at, "Reverb", &REVERB);
    at = put(&mut all, at, "EQ", &EQ);
    at = put(&mut all, at, "Compressor", &COMPRESSOR);
    assert!(at == all.len());
    all
};

/// Where each knob is in [`KNOBS`], counted by id from the first one.
static PLACES: [u16; (KNOBS[KNOBS.len() - 1].id - KNOBS[0].id) as usize + 1] = {
    let mut places = [u16::MAX; _];
    let mut i = 0;
    while i < KNOBS.len() {
        places[(KNOBS[i].id - KNOBS[0].id) as usize] = i as u16;
        i += 1;
    }
    places
};

/// The value of each knob in its plain unit, for the audio thread.
pub struct Values(pub [f64; KNOBS.len()]);

impl Values {
    /// Only for an id that is in [`KNOBS`].
    #[inline(always)]
    pub fn of(&self, id: u16) -> f64 {
        self.0[number(id)]
    }

    /// The same, but the last item of a menu for one that only a newer Moss has. A synth with
    /// such an item falls silent, and a curve can be here a moment earlier.
    #[inline(always)]
    pub fn known(&self, id: u16) -> f64 {
        let at = number(id);
        let last = KNOBS[at].items().map(|items| (items.len() - 1) as f64);
        self.0[at].min(last.unwrap_or(f64::INFINITY))
    }

    /// All at their defaults but these.
    #[cfg(test)]
    pub fn with(knobs: &[(u16, f64)]) -> Self {
        let mut values = Self(KNOBS.each_ref().map(|knob| knob.default));
        for (id, value) in knobs {
            values.0[number(*id)] = *value;
        }
        values
    }
}

/// Where the knob with this id is in [`KNOBS`].
#[inline(always)]
pub fn number(id: u16) -> usize {
    usize::from(PLACES[usize::from(id - KNOBS[0].id)])
}

/// What can move a knob. There is room for 47, because the ids of knobs end at 64535.
pub const SOURCES: [&str; 17] = [
    "Env 1",
    "Env 2",
    "Env 3",
    "LFO 1",
    "LFO 2",
    "LFO 3",
    "LFO 4",
    "Macro 1",
    "Macro 2",
    "Macro 3",
    "Macro 4",
    "Velocity",
    "Key",
    "Mod Wheel",
    "Pitch Bend",
    "Pressure",
    "Random",
];

/// The knobs that a source can move. There is room for 256.
#[rustfmt::skip]
pub const TARGETS: [u16; 85] = [
    4000, 4003, 4006,
    4102, 4104, 4107, 4109, 4110, 4111, 4114, 4115, // Osc A
    4132, 4134, 4137, 4139, 4140, 4141, 4144, 4145, // Osc B
    4163, 4172,
    4202, 4203, 4204, 4205, 4206, // Filter
    4300, 4301, 4302, 4303, 4304,
    4320, 4321, 4322, 4323, 4324,
    4340, 4341, 4342, 4343, 4344,
    4401, 4501, 4601, 4701, // The rates of the LFOs
    6003, 6004, 6005,
    6102, 6103, 6104, 6105,
    6202, 6203, 6204, 6205, 6206,
    6304, 6305, 6307, 6308, 6309,
    6403, 6404, 6405, 6406, 6407, 6408,
    6502, 6503, 6504, 6505, 6506, 6507,
    6602, 6603, 6604, 6605, 6606, 6607,
    4405, 4505, 4605, 4705, // Where the LFOs begin
    6106,
];

/// The three values of a pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// How far the source moves the target, in the travel of its knob.
    Amount = 0,
    /// Around the knob instead of away from it.
    BothWays = 1,
    /// A source that turns the amount up. 0 is none, 1 is the first of [`SOURCES`].
    Via = 2,
}
impl Part {
    pub const ALL: [Self; 3] = [Self::Amount, Self::BothWays, Self::Via];
}

const PAIRS: u16 = 16384;

/// The id of a value of a pair. The numbers are places in [`SOURCES`] and [`TARGETS`].
pub fn pair(source: usize, target: usize, part: Part) -> u16 {
    PAIRS + 1024 * source as u16 + 4 * target as u16 + part as u16
}

/// `None` for a knob, and for a pair that only a newer Moss has.
pub fn unpair(id: u16) -> Option<(usize, usize, Part)> {
    let number = usize::from(id.checked_sub(PAIRS)?);
    let (source, target) = (number / 1024, number % 1024 / 4);
    let part = *Part::ALL.get(number % 4)?;
    (source < SOURCES.len() && target < TARGETS.len()).then_some((source, target, part))
}

/// All pairs with their three values, in the order of their ids.
pub fn pair_parameters() -> &'static [Parameter] {
    const VIA: [&str; SOURCES.len() + 1] = {
        let mut names = ["Off"; SOURCES.len() + 1];
        let mut i = 0;
        while i < SOURCES.len() {
            names[i + 1] = SOURCES[i];
            i += 1;
        }
        names
    };
    static TABLE: OnceLock<Vec<Parameter>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut all = Vec::with_capacity(SOURCES.len() * TARGETS.len() * Part::ALL.len());
        for (source, from) in SOURCES.iter().enumerate() {
            // These swing or have a middle, so they begin around the knob.
            let is_centred =
                from.starts_with("LFO") || ["Key", "Pitch Bend", "Random"].contains(from);
            for (target, id) in TARGETS.iter().enumerate() {
                let to = knob(*id).expect("each target is a knob");
                let name = format!("{from} to {} {}", to.group, to.name).replace("  ", " ");
                for part in Part::ALL {
                    let id = pair(source, target, part);
                    // The table is made once and stays.
                    let named = |more: &str| -> &'static str { format!("{name}{more}").leak() };
                    all.push(match part {
                        Part::Amount => signed(id, named("")),
                        Part::BothWays => switch(id, named(" Both Ways"), is_centred),
                        Part::Via => list(id, named(" Via"), &VIA, 48, 0.),
                    });
                }
            }
        }
        all
    })
}

fn knob(id: u16) -> Option<&'static Parameter> {
    let at = KNOBS.binary_search_by_key(&id, |knob| knob.id);
    Some(&KNOBS[at.ok()?])
}

/// A knob, or a value of a pair.
pub fn parameter(id: u16) -> Option<&'static Parameter> {
    let Some((source, target, part)) = unpair(id) else {
        return knob(id);
    };
    pair_parameters().get(pair_number(source, target, part))
}

/// Where a value of a pair is in [`pair_parameters`].
pub fn pair_number(source: usize, target: usize, part: Part) -> usize {
    (source * TARGETS.len() + target) * Part::ALL.len() + part as usize
}
