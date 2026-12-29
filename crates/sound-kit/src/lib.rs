//! Parameters and pitched voices for built-in instruments and effects.

mod envelope;
pub mod level;
mod math;
mod voice;

pub use envelope::{Adsr, Stage, envelope_level};
pub use math::{clean, octaves, sine};
pub use voice::{Frame, Mode, Patch, Voice};

use Unit::*;
use std::sync::atomic::{
    AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parameter {
    /// Stable within a device. In project files.
    pub id: u16,
    pub name: &'static str,
    /// Empty for controls outside a group.
    pub group: &'static str,
    pub kind: Kind,
    /// Plain units, like all values outside this crate except knob positions.
    pub default: f64,
    /// Where a curve finds each item of a choice, see [`Parameter::at`]. Empty if they are
    /// spread evenly.
    pub positions: &'static [f64],
    /// Only a hand or an agent changes it, and no curve moves it: see [`Parameter::fixed`].
    pub fixed: bool,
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

pub const fn range(
    id: u16,
    name: &'static str,
    unit: Unit,
    min: f64,
    mid: f64,
    max: f64,
    default: f64,
) -> Parameter {
    assert!(
        min.is_finite() && max.is_finite() && min < mid && mid < max,
        "range needs finite limits and an interior midpoint"
    );
    assert!(min <= default && default <= max, "default outside range");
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
        positions: &[],
        fixed: false,
    }
}
pub const fn switch(id: u16, name: &'static str, on: bool) -> Parameter {
    Parameter {
        id,
        name,
        group: "",
        kind: Kind::Switch,
        default: if on { 1. } else { 0. },
        positions: &[],
        fixed: false,
    }
}
pub const fn choice(
    id: u16,
    name: &'static str,
    options: &'static [&'static str],
    default: f64,
) -> Parameter {
    assert!(options.len() >= 2, "choice needs at least two items");
    assert!(
        default >= 0.
            && default <= (options.len() - 1) as f64
            && default == default as usize as f64,
        "invalid choice default"
    );
    Parameter {
        id,
        name,
        group: "",
        kind: Kind::Choice(options),
        default,
        positions: &[],
        fixed: false,
    }
}
pub const fn percent(id: u16, name: &'static str, default: f64) -> Parameter {
    range(id, name, Percent, 0., 50., 100., default)
}

fn choice_label(text: &str) -> String {
    let mut label = text.replace(char::is_whitespace, "").replace('−', "-");
    if label.starts_with('+') {
        label.remove(0);
    }
    label
}

impl Parameter {
    /// Writes down the position from 0 to 1 of each item of a choice, because curves hold
    /// positions. So a choice can get more items at its end, and those that it had keep theirs.
    /// Keep them well apart: a ride is thinned to 0.002 of the travel, a drawn line to 0.004.
    pub const fn at(mut self, positions: &'static [f64]) -> Self {
        let Kind::Choice(items) = self.kind else {
            panic!("only a choice has items");
        };
        assert!(items.len() == positions.len(), "one position for each item");
        let mut i = 0;
        while i < positions.len() {
            assert!(0. <= positions[i] && positions[i] <= 1.);
            let mut j = 0;
            while j < i {
                assert!((positions[i] - positions[j]).abs() > 0.05);
                j += 1;
            }
            i += 1;
        }
        self.positions = positions;
        self
    }

    /// For what changes the latency: a render cuts that off once, at its end.
    pub const fn fixed(mut self) -> Self {
        self.fixed = true;
        self
    }

    /// The last setting for this ID wins.
    fn initial(&self, values: &[(u16, f64)]) -> f64 {
        values
            .iter()
            .rev()
            .find(|(id, _)| *id == self.id)
            .map_or(self.default, |v| self.clamp(v.1))
    }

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
            Kind::Choice(_) if !self.positions.is_empty() => self.positions[v as usize],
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
            Kind::Choice(_) if !self.positions.is_empty() => {
                let distance = |i: &usize| (self.positions[*i] - t).abs();
                let nearest =
                    (0..self.positions.len()).min_by(|a, b| distance(a).total_cmp(&distance(b)));
                nearest.unwrap_or(0) as f64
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

pub fn sample_rate_or_default(rate: f64) -> f64 {
    if rate.is_finite() && (8000.0..=384000.).contains(&rate) {
        rate
    } else {
        48000.
    }
}

/// A manual edit takes over from automation even if the value is unchanged.
pub struct Manual {
    pub param: &'static Parameter,
    bits: AtomicU64,
    revision: AtomicU64,
}

impl Manual {
    pub fn new(param: &'static Parameter, values: &[(u16, f64)]) -> Self {
        Self {
            param,
            bits: AtomicU64::new(param.initial(values).to_bits()),
            revision: AtomicU64::new(0),
        }
    }

    pub fn set(&self, value: f64) {
        self.bits.store(self.param.clamp(value).to_bits(), Relaxed);
        self.revision.fetch_add(1, Release);
    }

    pub fn get(&self) -> f64 {
        f64::from_bits(self.bits.load(Relaxed))
    }

    /// Each reader keeps its own revision, starting at zero.
    pub fn changed(&self, seen: &mut u64) -> Option<f64> {
        let revision = self.revision.load(Acquire);
        if revision == *seen {
            return None;
        }
        *seen = revision;
        Some(self.get())
    }
}

#[cfg(test)]
mod tests;
