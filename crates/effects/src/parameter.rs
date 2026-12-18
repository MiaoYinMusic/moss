//! Define effect parameters, units and conversions.

use Unit::*;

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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parameter {
    /// Stable within the effect. In project files.
    pub id: u16,
    pub name: &'static str,
    /// Empty for controls outside a group.
    pub group: &'static str,
    pub kind: Kind,
    /// Plain units, like all values outside this crate except knob positions.
    pub default: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Range {
        min: f64,
        max: f64,
        mid: f64,
        unit: Unit,
    },
    Choice(&'static [&'static str]),
    Switch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Decibels,
    Hertz,
    Milliseconds,
    Seconds,
    Percent,
    Ratio,
    Factor,
    Degrees,
    Semitones,
    Beats,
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

const fn range(
    id: u16,
    name: &'static str,
    unit: Unit,
    min: f64,
    mid: f64,
    max: f64,
    default: f64,
) -> Parameter {
    Parameter {
        id,
        name,
        group: "",
        kind: Kind::Range {
            min,
            mid,
            max,
            unit,
        },
        default,
    }
}
const fn switch(id: u16, name: &'static str, on: bool) -> Parameter {
    Parameter {
        id,
        name,
        group: "",
        kind: Kind::Switch,
        default: if on { 1. } else { 0. },
    }
}
const fn choice(
    id: u16,
    name: &'static str,
    options: &'static [&'static str],
    default: f64,
) -> Parameter {
    Parameter {
        id,
        name,
        group: "",
        kind: Kind::Choice(options),
        default,
    }
}
const fn percent(id: u16, name: &'static str, default: f64) -> Parameter {
    range(id, name, Percent, 0., 50., 100., default)
}

const GAIN: &[Parameter] = &[
    range(0, "Gain", Decibels, -96., -12., 24., 0.),
    range(1, "Balance", Percent, -100., 0., 100., 0.),
    range(2, "Stereo Width", Percent, 0., 100., 200., 100.),
    switch(3, "Mono", false),
    switch(4, "Invert Left", false),
    switch(5, "Invert Right", false),
    switch(6, "Swap Channels", false),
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
    range(12, "Detector Low Cut", Hertz, 0., 100., 1000., 0.),
    choice(20, "Character", &["Digital", "Opto"], 0.),
    FILTER,
    FREQUENCY,
    LISTEN,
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
];

fn choice_label(text: &str) -> String {
    let mut label = text.replace(char::is_whitespace, "").replace('−', "-");
    if label.starts_with('+') {
        label.remove(0);
    }
    label
}

impl Parameter {
    /// A number could mean either the label or its position in the menu.
    pub fn has_numeric_choices(&self) -> bool {
        matches!(self.kind, Kind::Choice(items) if items.iter().all(|item| choice_label(item).parse::<f64>().is_ok()))
    }

    pub fn clamp(&self, plain: f64) -> f64 {
        if plain.is_nan() {
            return self.default;
        }
        match self.kind {
            Kind::Range { min, max, .. } => plain.clamp(min, max),
            Kind::Switch => plain.round().clamp(0., 1.),
            Kind::Choice(items) => plain.round().clamp(0., (items.len() - 1) as f64),
        }
    }

    pub fn to_unit(&self, plain: f64) -> f64 {
        let v = self.clamp(plain);
        match self.kind {
            Kind::Range { min, mid, max, .. } => {
                // A shifted exponential passes through all three points, even with a zero minimum.
                let ratio = (max - mid) / (mid - min);
                let fraction = (v - min) / (max - min);
                if (ratio - 1.).abs() < 1e-8 {
                    fraction
                } else {
                    ((fraction * (ratio * ratio - 1.)).ln_1p() / (2. * ratio.ln())).clamp(0., 1.)
                }
            }
            Kind::Choice(items) => v / (items.len() - 1) as f64,
            Kind::Switch => v,
        }
    }

    pub fn from_unit(&self, position: f64) -> f64 {
        if position.is_nan() {
            return self.default;
        }
        let t = position.clamp(0., 1.);
        self.clamp(match self.kind {
            Kind::Range { min, mid, max, .. } => {
                if t == 0. {
                    return min;
                }
                if t == 1. {
                    return max;
                }
                if t == 0.5 {
                    return mid;
                }
                let ratio = (max - mid) / (mid - min);
                let fraction = if (ratio - 1.).abs() < 1e-8 {
                    t
                } else {
                    (2. * t * ratio.ln()).exp_m1() / (ratio * ratio - 1.)
                };
                min + (max - min) * fraction
            }
            Kind::Choice(items) => t * (items.len() - 1) as f64,
            Kind::Switch => t,
        })
    }

    pub fn text(&self, plain: f64) -> String {
        let v = self.clamp(plain);
        match self.kind {
            Kind::Switch => if v == 0. { "Off" } else { "On" }.into(),
            Kind::Choice(items) => items[v as usize].into(),
            Kind::Range { unit, .. } => {
                let (number, suffix, precision) = match unit {
                    Hertz if v >= 1000. => (v / 1000., " kHz", 3),
                    Hertz => (v, " Hz", 1),
                    Decibels => (v, " dB", 1),
                    Milliseconds => (v, " ms", 2),
                    Seconds => (v, " s", 2),
                    Percent => (v, " %", 1),
                    Ratio => (v, ":1", 2),
                    Factor => (v, "", 3),
                    Degrees => (v, "°", 1),
                    Semitones => (v, " st", 2),
                    Beats => (v, " beats", 3),
                };
                let s = format!("{number:.precision$}");
                let s = s.trim_end_matches('0').trim_end_matches('.');
                let s = if s == "-0" { "0" } else { s };
                format!("{s}{suffix}").replace('-', "−")
            }
        }
    }

    pub fn parse(&self, text: &str) -> Option<f64> {
        self.parse_unclamped(text).map(|value| self.clamp(value))
    }

    /// Like parse, but lets a caller point out a value outside the range.
    pub fn parse_unclamped(&self, text: &str) -> Option<f64> {
        let text = text.trim().to_ascii_lowercase().replace('−', "-");
        let mut value = text.as_str();
        let mut scale = 1.;
        match self.kind {
            Kind::Switch => match value {
                "on" | "true" | "yes" => return Some(1.),
                "off" | "false" | "no" => return Some(0.),
                _ => {}
            },
            Kind::Choice(items) => {
                let label = choice_label(value);
                if let Some(i) = items
                    .iter()
                    .position(|item| choice_label(item).eq_ignore_ascii_case(&label))
                {
                    return Some(i as f64);
                }
                if self.has_numeric_choices() {
                    return None;
                }
            }
            Kind::Range { unit, .. } => {
                let suffix = match unit {
                    Hertz => {
                        value = value.strip_suffix("hz").unwrap_or(value).trim_end();
                        if value.ends_with('k') {
                            scale = 1000.;
                        }
                        "k"
                    }
                    Milliseconds if value.ends_with('s') && !value.ends_with("ms") => {
                        scale = 1000.;
                        "s"
                    }
                    Seconds if value.ends_with("ms") => {
                        scale = 0.001;
                        "ms"
                    }
                    Milliseconds => "ms",
                    Seconds => "s",
                    Decibels => "db",
                    Percent => "%",
                    Ratio => ":1",
                    Factor => "x",
                    Degrees => "°",
                    Semitones => "st",
                    Beats => "beats",
                };
                value = value.strip_suffix(suffix).unwrap_or(value);
            }
        }
        let v = value.trim().parse::<f64>().ok()? * scale;
        v.is_finite().then_some(v)
    }
}
