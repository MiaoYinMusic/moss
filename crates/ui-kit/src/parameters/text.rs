//! Display and entry of parameter values.

use crate::words;
use moss_sound_kit::{Kind, Parameter, Unit};

/// The value of a parameter of Moss in the language of the window.
pub fn value_of(p: &Parameter, value: f64) -> String {
    match p.kind {
        Kind::Range {
            unit: Unit::Milliseconds,
            ..
        } => ms(p.clamp(value)),
        Kind::Range { .. } => p.text(value),
        Kind::Choice(items) | Kind::List { items, .. } => {
            let item = items.get(p.clamp(value) as usize);
            item.map_or_else(|| p.text(value), |item| item_of(p, item).into())
        }
        Kind::Switch if p.clamp(value) == 0. => crate::t!("Off").into(),
        Kind::Switch => crate::t!("On").into(),
    }
}

pub(super) fn item_of(p: &Parameter, item: &'static str) -> &'static str {
    if p.name == "Warp" && item == "Bend" {
        // What it does to a wave, and not to a pitch.
        crate::t!("Bend" as warp)
    } else if p.name == "Play Mode" && item == "Mono" {
        // One note at a time, and not one channel.
        crate::t!("Mono" as notes)
    } else {
        words::text("", item)
    }
}

/// What somebody types for a value, in English or as `value_of` says it.
pub(super) fn typed(p: &Parameter, text: &str) -> Option<f64> {
    if matches!(
        p.kind,
        Kind::Range {
            unit: Unit::Milliseconds,
            ..
        }
    ) {
        return read_ms(text).map(|value| p.clamp(value));
    }
    let shown = || (p.items()?.iter()).position(|item| item_of(p, item) == text);
    p.parse(text).or_else(|| Some(shown()? as f64))
}

/// Display a time given in milliseconds, using seconds once it rounds to 1000 ms.
pub fn ms(ms: f64) -> String {
    let seconds = ms.abs() >= 999.5;
    let rounded = if seconds {
        (ms / 10.).round() / 100.
    } else if ms.abs() >= 100. {
        ms.round()
    } else {
        (ms * 10.).round() / 10.
    };
    let length = if rounded == 0. { 0. } else { rounded };
    let length = length.to_string().replace('-', "−");
    if seconds {
        crate::t!("{length} s", length)
    } else {
        crate::t!("{length} ms", length)
    }
}

/// Read a finite time in milliseconds, with an optional unit.
pub fn read_ms(text: &str) -> Option<f64> {
    let text = text.trim().to_ascii_lowercase().replace('−', "-");
    let (number, scale) = if let Some(number) = text.strip_suffix("ms") {
        (number, 1.)
    } else if let Some(number) = text.strip_suffix('s') {
        (number, 1000.)
    } else {
        (text.as_str(), 1.)
    };
    let value = number.trim_end().parse::<f64>().ok()? * scale;
    value.is_finite().then_some(value)
}
