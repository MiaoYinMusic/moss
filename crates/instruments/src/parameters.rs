//! Define instrument patches, parameters and presets.

use moss_sound_kit::{
    Parameter,
    Unit::{self, *},
    choice, percent, range,
};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::wave;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Instrument {
    Synth = 0,
    Drums = 1,
    Sampler = 2,
    WaveSynth = 3,
}

/// While the Wave Synth is not finished, only somebody who asks for it can see it. Without
/// that, this version treats it as an older one does.
static WAVE_SYNTH: AtomicBool = AtomicBool::new(false);

/// Stays until Moss quits.
pub fn offer_wave_synth() {
    WAVE_SYNTH.store(true, Relaxed);
}

pub const PADS: [(u8, &str); 16] = [
    (36, "Kick"),
    (38, "Snare"),
    (37, "Rim"),
    (39, "Clap"),
    (42, "Closed Hat"),
    (44, "Pedal Hat"),
    (46, "Open Hat"),
    (40, "Tight Snare"),
    (41, "Low Tom"),
    (45, "Mid Tom"),
    (50, "High Tom"),
    (56, "Cowbell"),
    (49, "Crash"),
    (51, "Ride"),
    (54, "Tambourine"),
    (82, "Shaker"),
];

const fn knob(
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
const WAVES: &[&str] = &["Saw", "Pulse", "Triangle", "Sine"];
const SYNTH: [Parameter; 32] = [
    choice(
        2000,
        "Filter",
        &["Low Pass", "Band Pass", "High Pass", "Off"],
        0.,
    ),
    range(2001, "Cutoff", Hertz, 20., 1200., 20080., 1800.),
    percent(2002, "Resonance", 15.),
    knob(2003, "Env Depth", Semitones, -72., 72., 22.),
    percent(2004, "Key Track", 35.),
    percent(2005, "Velocity", 65.),
    time(2006, "Amp Attack", 6.),
    time(2007, "Amp Decay", 380.),
    percent(2008, "Amp Sustain", 62.),
    time(2009, "Amp Release", 240.),
    time(2010, "Filter Attack", 3.),
    time(2011, "Filter Decay", 320.),
    percent(2012, "Filter Sustain", 15.),
    time(2013, "Filter Release", 250.),
    knob(2014, "Level", Decibels, -60., 6., -12.),
    knob(2015, "Voices", Factor, 1., 16., 16.),
    choice(2016, "Osc A", WAVES, 0.),
    choice(2017, "Osc B", WAVES, 1.),
    percent(2018, "Mix B", 35.),
    knob(2019, "Width", Percent, 5., 95., 48.),
    knob(2020, "Detune", Semitones, -1., 1., 0.07),
    choice(2021, "Octave B", &["−2", "−1", "0", "+1", "+2"], 2.),
    percent(2022, "Sub", 10.),
    percent(2023, "Noise", 0.),
    choice(2024, "LFO To", &["Pitch", "Filter", "Level"], 0.),
    knob(2025, "Rate", Hertz, 0.05, 20., 5.),
    percent(2026, "Depth", 0.),
    choice(2027, "Unison", &["1", "2", "3", "4"], 0.),
    percent(2028, "Spread", 45.),
    time(2029, "Glide", 70.),
    knob(2030, "Bend", Semitones, 0., 24., 2.),
    percent(2031, "Vel Filter", 40.),
];
const SAMPLER: [Parameter; 17] = {
    let mut p = [SYNTH[0]; 17];
    let mut i = 0;
    while i < 16 {
        p[i] = SYNTH[i];
        i += 1;
    }
    p[0].default = 3.;
    p[6].default = 0.;
    p[8].default = 100.;
    p[14].default = 0.;
    p[15] = knob(2015, "Voices", Factor, 1., 64., 64.);
    p[16] = choice(2040, "Mode", &["Classic", "One Shot", "Slice"], 0.);
    p
};
const DRUMS: [Parameter; 80] = {
    let mut p = [SYNTH[0]; 80];
    let mut i = 0;
    while i < 16 {
        let j = i * 5;
        let id = 2100 + j as u16;
        p[j] = knob(id, "Tune", Semitones, -12., 12., 0.);
        p[j + 1] = knob(id + 1, "Decay", Percent, 10., 220., 100.);
        p[j + 2] = percent(id + 2, "Tone", 50.);
        p[j + 3] = knob(id + 3, "Level", Decibels, -60., 6., 0.);
        p[j + 4] = knob(
            id + 4,
            "Pan",
            Percent,
            -100.,
            100.,
            [
                0., 0., -10., 8., -20., -20., -20., 0., 28., 0., -25., 25., -30., 25., 12., -15.,
            ][i],
        );
        let mut k = j;
        while k < j + 5 {
            p[k].group = PADS[i].1;
            k += 1;
        }
        i += 1;
    }
    p
};

type Patch = (&'static str, &'static [(u16, f64)]);
const PATCHES: &[Patch] = &[
    ("Soft Saw Keys", &[]),
    (
        "Round Sub Bass",
        &[
            (2016, 2.),
            (2022, 75.),
            (2001, 340.),
            (2003, 12.),
            (2015, 1.),
            (2009, 65.),
        ],
    ),
    (
        "Rubber Bass",
        &[
            (2001, 170.),
            (2002, 64.),
            (2003, 49.),
            (2011, 160.),
            (2015, 1.),
            (2018, 12.),
            (2022, 43.),
        ],
    ),
    (
        "Slow Air Pad",
        &[
            (2006, 700.),
            (2009, 1750.),
            (2010, 1200.),
            (2023, 12.),
            (2027, 3.),
            (2024, 1.),
            (2025, 0.24),
            (2026, 25.),
        ],
    ),
    (
        "Warm Pulse Pad",
        &[
            (2016, 1.),
            (2019, 28.),
            (2006, 420.),
            (2001, 850.),
            (2009, 1100.),
            (2027, 2.),
        ],
    ),
    (
        "Reed Piano",
        &[
            (2016, 3.),
            (2017, 2.),
            (2021, 3.),
            (2022, 0.),
            (2008, 15.),
            (2007, 1300.),
            (2001, 3500.),
        ],
    ),
    (
        "Hollow Keys",
        &[
            (2016, 1.),
            (2017, 3.),
            (2018, 55.),
            (2001, 900.),
            (2011, 110.),
        ],
    ),
    (
        "Glass Pluck",
        &[
            (2016, 2.),
            (2017, 3.),
            (2021, 4.),
            (2008, 0.),
            (2007, 220.),
            (2006, 1.),
            (2009, 150.),
        ],
    ),
    (
        "Short Wire",
        &[
            (2001, 550.),
            (2003, 54.),
            (2011, 85.),
            (2008, 0.),
            (2007, 145.),
            (2006, 0.5),
            (2023, 12.),
        ],
    ),
    (
        "Sliding Lead",
        &[
            (2015, 1.),
            (2029, 120.),
            (2027, 2.),
            (2001, 4200.),
            (2026, 6.),
            (2008, 91.),
        ],
    ),
    (
        "Narrow Pulse Lead",
        &[
            (2015, 1.),
            (2016, 1.),
            (2019, 15.),
            (2021, 3.),
            (2026, 8.),
            (2001, 4900.),
        ],
    ),
    (
        "Bowed Strings",
        &[
            (2017, 0.),
            (2027, 3.),
            (2006, 310.),
            (2009, 800.),
            (2008, 88.),
            (2026, 5.),
            (2023, 5.),
        ],
    ),
    (
        "Rising Brass",
        &[
            (2017, 0.),
            (2001, 680.),
            (2003, 39.),
            (2010, 105.),
            (2006, 60.),
            (2027, 1.),
            (2012, 40.),
        ],
    ),
    (
        "Flute Organ",
        &[
            (2016, 3.),
            (2017, 3.),
            (2021, 3.),
            (2020, 0.),
            (2022, 30.),
            (2008, 100.),
            (2009, 46.),
            (2024, 2.),
            (2026, 9.),
        ],
    ),
    (
        "Chiming Bell",
        &[
            (2016, 3.),
            (2017, 3.),
            (2021, 4.),
            (2020, 0.82),
            (2022, 0.),
            (2008, 0.),
            (2007, 2100.),
            (2009, 1600.),
            (2001, 8200.),
        ],
    ),
];
const KITS: [(&str, f64, f64, f64); 6] = [
    ("Studio", 0., 100., 50.),
    ("Dry Pocket", -1., 58., 38.),
    ("Bright Club", 2., 90., 82.),
    ("Deep Room", -4., 154., 37.),
    ("Tin Roof", 5., 69., 93.),
    ("Soft Tape", -2., 113., 15.),
];

impl Instrument {
    pub const ALL: [Self; 4] = [Self::Synth, Self::Drums, Self::Sampler, Self::WaveSynth];
    /// Those that menus and agents offer and that a song can play.
    pub fn known() -> &'static [Self] {
        let all = &Self::ALL;
        if WAVE_SYNTH.load(Relaxed) {
            all
        } else {
            &all[..3]
        }
    }
    pub fn number(self) -> u16 {
        self as u16
    }
    pub fn from_number(n: u16) -> Option<Self> {
        Self::known().get(n as usize).copied()
    }
    pub fn name(self) -> &'static str {
        ["Synth", "Drums", "Sampler", "Wave Synth"][self as usize]
    }
    pub fn parameters(self) -> &'static [Parameter] {
        match self {
            Self::Synth => &SYNTH,
            Self::Drums => &DRUMS,
            Self::Sampler => &SAMPLER,
            Self::WaveSynth => &wave::KNOBS,
        }
    }
    /// Also finds the amounts of modulations, which are not among the parameters.
    pub fn parameter(self, id: u16) -> Option<&'static Parameter> {
        match self {
            Self::WaveSynth => wave::parameter(id),
            _ => self.parameters().iter().find(|p| p.id == id),
        }
    }
    pub fn presets(self) -> Vec<&'static str> {
        match self {
            Self::Synth => PATCHES.iter().map(|p| p.0).collect(),
            Self::Drums => KITS.iter().map(|p| p.0).collect(),
            Self::Sampler => vec!["Classic", "One Shot", "Slice"],
            Self::WaveSynth => vec![],
        }
    }
    pub fn preset(self, index: usize) -> Option<Vec<(u16, f64)>> {
        self.presets().get(index)?;
        Some(
            self.parameters()
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let value = match self {
                        Self::Synth => PATCHES[index]
                            .1
                            .iter()
                            .find(|k| k.0 == p.id)
                            .map_or(p.default, |k| k.1),
                        Self::Drums => {
                            let (_, t, d, b) = KITS[index];
                            match i % 5 {
                                0 => {
                                    if i == 0 {
                                        t * 0.6
                                    } else {
                                        t
                                    }
                                }
                                1 => d,
                                2 => b,
                                _ => p.default,
                            }
                        }
                        Self::Sampler if p.id == 2040 => index as f64,
                        _ => p.default,
                    };
                    (p.id, value)
                })
                .collect(),
        )
    }
}
