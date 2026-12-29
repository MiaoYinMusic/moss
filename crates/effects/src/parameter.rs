//! Define effect parameters, units and conversions.

use moss_sound_kit::{Parameter, Unit::*, choice, percent, range, switch};

/// The numbers are in project files: append only, never change a meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u16)]
pub enum Effect {
    Gain = 0,
    Eq = 1,
    Compressor = 2,
    Reverb = 3,
    Delay = 4,
    Limiter = 5,
    Gate = 6,
}

impl Effect {
    pub const ALL: &[Effect] = &[
        Self::Gain,
        Self::Eq,
        Self::Compressor,
        Self::Reverb,
        Self::Delay,
        Self::Limiter,
        Self::Gate,
    ];

    pub fn from_number(number: u16) -> Option<Self> {
        Self::ALL.iter().copied().find(|e| e.number() == number)
    }

    pub fn number(self) -> u16 {
        self as u16
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Gain => "Gain",
            Self::Eq => "EQ",
            Self::Compressor => "Compressor",
            Self::Reverb => "Reverb",
            Self::Delay => "Delay",
            Self::Limiter => "Limiter",
            Self::Gate => "Gate",
        }
    }

    pub fn parameters(self) -> &'static [Parameter] {
        match self {
            Self::Gain => GAIN,
            Self::Eq => &EQ,
            Self::Compressor => COMPRESSOR,
            Self::Reverb => REVERB,
            Self::Delay => DELAY,
            Self::Limiter => LIMITER,
            Self::Gate => GATE,
        }
    }

    pub fn parameter(self, id: u16) -> Option<&'static Parameter> {
        self.parameters().iter().find(|p| p.id == id)
    }
}

const GAIN: &[Parameter] = &[
    range(0, "Gain", Decibels, -96., -12., 24., 0.),
    range(1, "Balance", Percent, -100., 0., 100., 0.),
    range(2, "Stereo Width", Percent, 0., 100., 200., 100.),
    switch(3, "Mono", false),
    switch(4, "Invert Left", false),
    switch(5, "Invert Right", false),
    switch(6, "Swap Channels", false),
    choice(7, "Channel", &["Stereo", "Left", "Right"], 0.),
    range(8, "Mid Level", Decibels, -96., -12., 24., 0.),
    range(9, "Side Level", Decibels, -96., -12., 24., 0.),
    range(10, "Bass Mono", Hertz, 0., 120., 500., 0.),
    switch(11, "DC Filter", false),
];

const EQ: [Parameter; 33] = {
    let mut params = [range(0, "Output Gain", Decibels, -24., 0., 24., 0.); 33];
    let groups = [
        "Low Cut",
        "Low Shelf",
        "Band 3",
        "Band 4",
        "Band 5",
        "Band 6",
        "High Shelf",
        "High Cut",
    ];
    let frequencies = [30., 100., 250., 600., 1500., 3500., 8000., 18000.];
    let mut i = 0;
    while i < 8 {
        let id = (i as u16 + 1) * 100;
        let cut = i == 0 || i == 7;
        let start = i * 4;
        params[start] = switch(id, "On", !cut);
        params[start + 1] = range(
            id + 1,
            "Frequency",
            Hertz,
            20.,
            1000.,
            20000.,
            frequencies[i],
        );
        params[start + 2] = if cut {
            choice(
                id + 2,
                "Slope",
                &["12 dB/oct", "24 dB/oct", "48 dB/oct"],
                0.,
            )
        } else {
            range(id + 2, "Gain", Decibels, -24., 0., 24., 0.)
        };
        params[start + 3] = range(
            id + 3,
            "Q",
            Factor,
            0.1,
            2.,
            100.,
            if i >= 2 && i <= 5 {
                1.
            } else {
                std::f64::consts::FRAC_1_SQRT_2
            },
        );
        let mut j = 0;
        while j < 4 {
            params[start + j].group = groups[i];
            j += 1;
        }
        i += 1;
    }
    params
};

const FILTER: Parameter = choice(21, "Filter", &["Off", "Low Cut", "High Cut"], 0.);
const FREQUENCY: Parameter = range(22, "Frequency", Hertz, 20., 1000., 20000., 100.);
const LISTEN: Parameter = switch(23, "Listen", false);
const DETECTOR_LOW_CUT: Parameter = range(12, "Detector Low Cut", Hertz, 0., 100., 1000., 0.);
const LOOKAHEAD: Parameter = choice(26, "Lookahead", &["Off", "1 ms", "5 ms"], 0.).fixed();
const DELTA: Parameter = switch(28, "Delta", false);

// The DSP reads these tables by place, so new rows go to their ends.

const GATE: &[Parameter] = &[
    range(0, "Threshold", Decibels, -90., -45., 0., -40.),
    range(1, "Hysteresis", Decibels, 0., 10., 30., 3.),
    range(2, "Attack", Milliseconds, 0.1, 5., 200., 1.),
    range(3, "Hold", Milliseconds, 0., 50., 2000., 40.),
    range(4, "Release", Milliseconds, 1., 100., 3000., 100.),
    range(5, "Range", Decibels, 0., 48., 96., 80.),
    FILTER,
    FREQUENCY,
    LISTEN,
    DETECTOR_LOW_CUT,
    choice(24, "Mode", &["Gate", "Duck"], 0.),
    LOOKAHEAD,
];

const COMPRESSOR: &[Parameter] = &[
    range(0, "Threshold", Decibels, -60., -30., 0., -18.),
    range(1, "Ratio", Ratio, 1., 4., 30., 4.),
    range(2, "Knee", Decibels, 0., 12., 24., 6.),
    range(3, "Attack", Milliseconds, 0.1, 10., 200., 10.),
    range(4, "Release", Milliseconds, 5., 100., 3000., 150.),
    switch(5, "Auto Release", false),
    range(6, "Makeup Gain", Decibels, -24., 0., 24., 0.),
    switch(7, "Auto Gain", false),
    percent(8, "Mix", 100.),
    choice(10, "Detector", &["Peak", "RMS"], 0.),
    percent(11, "Stereo Link", 100.),
    DETECTOR_LOW_CUT,
    choice(20, "Character", &["Digital", "Opto", "VCA"], 0.).at(&[0., 1., 1. / 3.]),
    FILTER,
    FREQUENCY,
    LISTEN,
    range(24, "Range", Decibels, 0., 12., 60., 60.),
    range(25, "Hold", Milliseconds, 0., 50., 500., 0.),
    LOOKAHEAD,
    DELTA,
];

const REVERB: &[Parameter] = &[
    choice(0, "Type", &["Room", "Hall", "Plate"], 1.),
    range(1, "Size", Percent, 25., 100., 175., 100.),
    range(2, "Decay", Seconds, 0.2, 2., 20., 2.4),
    range(3, "Pre-Delay", Milliseconds, 0., 35., 250., 24.),
    percent(4, "Damping", 40.),
    range(5, "Low Cut", Hertz, 20., 160., 2000., 120.),
    range(6, "High Cut", Hertz, 1000., 6000., 20000., 10500.),
    percent(7, "Modulation", 30.),
    percent(8, "Diffusion", 85.),
    range(9, "Width", Percent, 0., 100., 200., 100.),
    percent(10, "Dry", 100.),
    percent(11, "Wet", 25.),
];

const DELAY: &[Parameter] = &[
    switch(0, "Sync", true),
    choice(
        1,
        "Note",
        &[
            "1/64 T", "1/64", "1/64 D", "1/32 T", "1/32", "1/32 D", "1/16 T", "1/16", "1/16 D",
            "1/8 T", "1/8", "1/8 D", "1/4 T", "1/4", "1/4 D", "1/2 T", "1/2", "1/2 D", "1/1 T",
            "1/1", "1/1 D",
        ],
        10.,
    ),
    range(2, "Time", Milliseconds, 1., 250., 2000., 250.),
    range(3, "Feedback", Percent, 0., 55., 110., 35.),
    switch(4, "Ping-Pong", false),
    range(5, "L/R Offset", Percent, -50., 0., 50., 0.),
    range(6, "Low Cut", Hertz, 20., 160., 2000., 80.),
    range(7, "High Cut", Hertz, 1000., 6000., 20000., 12000.),
    percent(8, "Modulation", 0.),
    choice(9, "Time Change", &["Tape", "Crossfade"], 1.),
    percent(10, "Dry", 100.),
    percent(11, "Wet", 25.),
];

const LIMITER: &[Parameter] = &[
    range(0, "Input Gain", Decibels, -24., 0., 24., 0.),
    range(1, "Ceiling", Decibels, -24., -6., 0., -1.),
    range(2, "Release", Milliseconds, 5., 100., 3000., 100.),
    switch(3, "Auto Release", true),
    choice(26, "Lookahead", &["2 ms", "6 ms"], 0.).fixed(),
    DELTA,
];
