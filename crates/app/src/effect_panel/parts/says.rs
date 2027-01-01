//! Short words for the numbers of a field, for the windows that have little room.

use super::super::Note;
use crate::widgets::parameters::{name_of, value_of};
use moss_effects::{Kind, Parameter, Unit};
use std::rc::Rc;

/// Three digits of a frequency, and no part of a per cent.
fn short(p: &Parameter, value: f64) -> String {
    let is_hertz = matches!(p.kind, Kind::Range { unit, .. } if unit == Unit::Hertz);
    let step = match is_hertz {
        true => 10_f64.powi(value.max(1.).log10().floor() as i32 - 2),
        false => 1.,
    };
    value_of(p, (value / step).round() * step)
}

/// For a number of a card whose field has no room for all digits beside the name. The tip has them.
pub(in crate::effect_panel) fn say_short(note: &mut Note, p: &Parameter, value: f64) {
    let (exact, says) = (value_of(p, value), short(p, value));
    if says != exact {
        note.tip = Some(format!("{} {exact}", name_of(p)));
        note.says = Some(says);
    }
}

/// At `off` the number takes no part in the sound. One can type the word, too.
pub(in crate::effect_panel) fn say_off(note: &mut Note, off: f64, value: f64) {
    let is_off = |text: &str| text.eq_ignore_ascii_case("off") || text == t!("Off");
    if value == off {
        note.says = Some(t!("Off").into());
    }
    note.typed = Some(Rc::new(move |text| is_off(text.trim()).then_some(off)));
}

/// The lowest level of a Gain is silence, which can also be typed.
pub(in crate::effect_panel) fn say_silence(note: &mut Note, value: f64) {
    if value == -96. {
        note.says = Some(t!("{db} dB", db = "−∞"));
    }
    note.typed = Some(Rc::new(|text| {
        let text = text.trim().to_ascii_lowercase();
        let text = text.strip_suffix("db").unwrap_or(&text).trim_end();
        matches!(text, "-inf" | "−inf" | "-∞" | "−∞").then_some(-96.)
    }));
}
