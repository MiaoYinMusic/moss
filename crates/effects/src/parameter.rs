//! Define effect parameters, units and conversions.

use moss_sound_kit::{Parameter, Unit::*, choice, list, percent, range, switch};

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

/// How steep the cuts of the EQ are: the number of poles, by the item of a Slope.
pub(crate) const EQ_POLES: [usize; 6] = [1, 2, 3, 4, 6, 8];
/// 12, 24 and 48 dB/oct are older than the others.
const EQ_SLOPES: [f64; 6] = [0.2, 0., 0.4, 1., 1.4, 2.];

/// The ids of one band of the EQ, from 1 to 8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EqBand {
    pub on: u16,
    pub kind: u16,
    pub frequency: u16,
    pub gain: u16,
    pub q: u16,
    pub slope: u16,
    pub channels: u16,
    pub range: u16,
    pub threshold: u16,
    pub attack: u16,
    pub release: u16,
}

impl EqBand {
    pub const fn of(band: u16) -> Self {
        let id = band * 100;
        // Up to 0.2.13, these were cuts and had a slope where the others had a gain.
        let is_end = band == 1 || band == 8;
        let (gain, slope) = if is_end { (4, 2) } else { (2, 6) };
        Self {
            on: id,
            kind: id + 5,
            frequency: id + 1,
            gain: id + gain,
            q: id + 3,
            slope: id + slope,
            channels: id + 7,
            range: id + 8,
            threshold: id + 9,
            attack: id + 10,
            release: id + 11,
        }
    }
    /// The one to which a number belongs, from 1 to 8.
    pub fn number_of(id: u16) -> Option<u16> {
        (matches!(id, 100..900) && id % 100 < 12).then_some(id / 100)
    }
    /// In the order of the table.
    pub const fn ids(self) -> [u16; 11] {
        [
            self.on,
            self.kind,
            self.frequency,
            self.gain,
            self.q,
            self.slope,
            self.channels,
            self.range,
            self.threshold,
            self.attack,
            self.release,
        ]
    }
}

/// The numbers of a band follow each other as in `eq::band::Knobs::of`.
static EQ: [Parameter; 91] = {
    let mut params = [range(0, "Output Gain", Decibels, -24., 0., 24., 0.); 91];
    params[89] = switch(1, "Auto Gain", false);
    params[90] = range(2, "Amount", Percent, 0., 100., 200., 100.);
    let groups = [
        "Band 1", "Band 2", "Band 3", "Band 4", "Band 5", "Band 6", "Band 7", "Band 8",
    ];
    let types = [3., 1., 0., 0., 0., 0., 2., 4.];
    let frequencies = [30., 100., 250., 600., 1500., 3500., 8000., 18000.];
    let mut i = 0;
    while i < 8 {
        let id = EqBand::of(i as u16 + 1);
        let is_end = i == 0 || i == 7;
        let q = if i >= 2 && i <= 5 {
            1.
        } else {
            std::f64::consts::FRAC_1_SQRT_2
        };
        let band = [
            switch(id.on, "On", !is_end),
            choice(
                id.kind,
                "Type",
                &[
                    "Bell",
                    "Low Shelf",
                    "High Shelf",
                    "Low Cut",
                    "High Cut",
                    "Notch",
                    "Tilt",
                ],
                types[i],
            ),
            range(
                id.frequency,
                "Frequency",
                Hertz,
                20.,
                1000.,
                20000.,
                frequencies[i],
            ),
            range(id.gain, "Gain", Decibels, -24., 0., 24., 0.),
            range(id.q, "Q", Factor, 0.1, 2., 100., q),
            choice(
                id.slope,
                "Slope",
                &[
                    "6 dB/oct",
                    "12 dB/oct",
                    "18 dB/oct",
                    "24 dB/oct",
                    "36 dB/oct",
                    "48 dB/oct",
                ],
                1.,
            )
            .stored(&EQ_SLOPES),
            choice(
                id.channels,
                "Channels",
                &["Stereo", "Left", "Right", "Mid", "Side"],
                0.,
            ),
            range(id.range, "Range", Decibels, -24., 0., 24., 0.),
            range(id.threshold, "Threshold", Decibels, -60., -30., 0., -24.),
            range(id.attack, "Attack", Milliseconds, 1., 20., 200., 10.),
            range(id.release, "Release", Milliseconds, 10., 200., 2000., 120.),
        ];
        let mut k = 0;
        while k < band.len() {
            params[i * 11 + k] = band[k];
            params[i * 11 + k].group = groups[i];
            k += 1;
        }
        i += 1;
    }
    params
};

const FILTER: Parameter = choice(21, "Filter 2", &["Off", "Low Cut", "High Cut"], 0.);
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
    choice(
        0,
        "Type",
        &["Room", "Hall", "Plate", "Chamber", "Bloom", "Foil"],
        1.,
    )
    .grown(3),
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
    percent(12, "Distance", 60.),
    range(13, "Low Decay", Percent, 25., 100., 400., 100.),
    range(14, "Low Decay Frequency", Hertz, 50., 250., 1000., 250.),
    range(15, "Damping Frequency", Hertz, 1000., 5000., 16000., 7000.),
    switch(16, "Pre-Delay Sync", false),
    choice(17, "Pre-Delay Note", NOTES.split_at(14).0, 1.),
    range(18, "Ducking", Decibels, 0., 6., 24., 0.),
    range(19, "Ducking Release", Milliseconds, 50., 300., 1500., 300.),
    switch(20, "Freeze", false),
    percent(21, "Shimmer", 0.),
];

const NOTES: &[&str] = &[
    "1/64 T", "1/64", "1/64 D", "1/32 T", "1/32", "1/32 D", "1/16 T", "1/16", "1/16 D", "1/8 T",
    "1/8", "1/8 D", "1/4 T", "1/4", "1/4 D", "1/2 T", "1/2", "1/2 D", "1/1 T", "1/1", "1/1 D",
];

/// The beats of a quarter that one of `NOTES` takes.
pub(super) fn beats(note: usize) -> f64 {
    (1 << (note / 3)) as f64 / 16. * [2. / 3., 1., 1.5][note % 3]
}

const DELAY: &[Parameter] = &[
    switch(0, "Sync", true),
    choice(1, "Note", NOTES, 10.),
    range(2, "Time", Milliseconds, 1., 250., 2000., 250.),
    range(3, "Feedback", Percent, 0., 55., 110., 35.),
    switch(4, "Ping-Pong", false),
    range(5, "L/R Offset", Percent, -50., 0., 50., 0.),
    range(6, "Low Cut", Hertz, 20., 160., 2000., 80.),
    range(7, "High Cut", Hertz, 1000., 6000., 20000., 12000.),
    percent(8, "Modulation", 0.),
    choice(9, "Time Change", &["Glide", "Crossfade"], 1.),
    percent(10, "Dry", 100.),
    percent(11, "Wet", 25.),
    list(12, "Character", &["Digital", "Tape", "Analog"], 16, 0.),
    range(13, "Drive", Decibels, 0., 12., 24., 0.),
    // Until 0.2.13 it always was as the default.
    range(14, "Modulation Rate", Hertz, 0.05, 0.6, 8., 0.37),
    percent(15, "Diffusion", 0.),
    switch(16, "Dual", false),
    choice(17, "Right Note", NOTES, 11.),
    range(18, "Right Time", Milliseconds, 1., 250., 2000., 375.),
    percent(20, "Width", 100.),
    percent(21, "Input", 100.),
    switch(22, "Freeze", false),
    range(23, "Ducking", Decibels, 0., 6., 24., 0.),
    range(24, "Ducking Release", Milliseconds, 50., 300., 1500., 300.),
];

const LIMITER: &[Parameter] = &[
    range(0, "Input Gain", Decibels, -24., 0., 24., 0.),
    range(1, "Ceiling", Decibels, -24., -6., 0., -1.),
    range(2, "Release", Milliseconds, 5., 100., 3000., 100.),
    switch(3, "Auto Release", true),
    choice(26, "Lookahead", &["2 ms", "6 ms"], 0.).fixed(),
    DELTA,
];
