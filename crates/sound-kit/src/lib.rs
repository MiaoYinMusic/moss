//! Parameters and pitched voices for built-in instruments and effects.

mod envelope;
mod math;
mod voice;

pub use envelope::{Adsr, Stage, envelope_level};
pub use math::{clean, log2, octaves, sine};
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
    /// A menu that may get more items at its end. Its positions divide the room, which
    /// never changes, so a curve on it keeps its items.
    List {
        items: &'static [&'static str],
        room: u16,
    },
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
    /// Whole numbers. What lies between two of them counts as the nearest one.
    Count,
    Degrees,
    Semitones,
    /// Semitones that count like [`Unit::Count`].
    WholeSemitones,
    Cents,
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
    }
}
pub const fn switch(id: u16, name: &'static str, on: bool) -> Parameter {
    Parameter {
        id,
        name,
        group: "",
        kind: Kind::Switch,
        default: if on { 1. } else { 0. },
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
    }
}
pub const fn list(
    id: u16,
    name: &'static str,
    items: &'static [&'static str],
    room: u16,
    default: f64,
) -> Parameter {
    assert!(items.len() <= room as usize, "more items than room");
    Parameter {
        kind: Kind::List { items, room },
        ..choice(id, name, items, default)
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
    /// The last setting for this ID wins.
    fn initial(&self, values: &[(u16, f64)]) -> f64 {
        values
            .iter()
            .rev()
            .find(|(id, _)| *id == self.id)
            .map_or(self.default, |v| self.clamp(v.1))
    }

    /// What its menu offers.
    pub fn items(&self) -> Option<&'static [&'static str]> {
        match self.kind {
            Kind::Choice(items) | Kind::List { items, .. } => Some(items),
            Kind::Range { .. } | Kind::Switch => None,
        }
    }

    /// False for an item of a list that only a newer Moss has.
    pub fn knows(&self, plain: f64) -> bool {
        match self.kind {
            Kind::List { items, .. } => self.clamp(plain) < items.len() as f64,
            _ => true,
        }
    }

    /// A number could mean either the label or its position in the menu.
    pub fn has_numeric_choices(&self) -> bool {
        self.items().is_some_and(|items| {
            let mut labels = items.iter().map(|item| choice_label(item));
            labels.all(|label| label.parse::<f64>().is_ok())
        })
    }

    pub fn clamp(&self, plain: f64) -> f64 {
        if plain.is_nan() {
            return self.default;
        }
        match self.kind {
            Kind::Range { min, max, .. } => plain.clamp(min, max),
            Kind::Switch => plain.round().clamp(0., 1.),
            Kind::Choice(items) => plain.round().clamp(0., (items.len() - 1) as f64),
            Kind::List { room, .. } => plain.round().clamp(0., f64::from(room - 1)),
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
            Kind::List { room, .. } => v / f64::from(room - 1),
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
            Kind::List { room, .. } => t * f64::from(room - 1),
            Kind::Switch => t,
        })
    }

    pub fn text(&self, plain: f64) -> String {
        let v = self.clamp(plain);
        match self.kind {
            Kind::Switch => if v == 0. { "Off" } else { "On" }.into(),
            Kind::Choice(items) => items[v as usize].into(),
            Kind::List { items, .. } => {
                (items.get(v as usize)).map_or_else(|| v.to_string(), |item| (*item).into())
            }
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
                    Count => (v.round(), "", 1),
                    Degrees => (v, "°", 1),
                    Semitones => (v, " st", 2),
                    WholeSemitones => (v.round(), " st", 1),
                    Cents => (v, " ct", 1),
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
            Kind::Choice(items) | Kind::List { items, .. } => {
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
                    Factor | Count => "x",
                    Degrees => "°",
                    Semitones | WholeSemitones => "st",
                    Cents => "ct",
                    Beats => "beats",
                };
                value = value.strip_suffix(suffix).unwrap_or(value);
            }
        }
        let v = value.trim().parse::<f64>().ok()? * scale;
        (v.is_finite() && self.knows(v)).then_some(v)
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
