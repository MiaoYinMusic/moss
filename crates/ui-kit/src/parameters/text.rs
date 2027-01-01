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
            let item = items.get(p.item(value));
            item.map_or_else(|| p.text(value), |item| item_of(p, item).into())
        }
        Kind::Switch if p.clamp(value) == 0. => crate::t!("Off").into(),
        Kind::Switch => crate::t!("On").into(),
    }
}

/// The same for an item of a menu. Each word that means something else elsewhere is here.
pub(super) fn item_of(p: &Parameter, item: &'static str) -> &'static str {
    let is_channel = p.name == "Channel" || p.name == "Channels";
    let is_voicing = p.name == "Voicing";
    match () {
        // What a warp does to a wave, and not to a pitch.
        () if p.name == "Warp" && item == "Bend" => crate::t!("Bend" as warp),
        // Not the arrows on the keyboard.
        () if is_channel && item == "Left" => crate::t!("Left" as channel),
        () if is_channel && item == "Right" => crate::t!("Right" as channel),
        // One note at a time, and not one channel.
        () if p.name == "Play Mode" && item == "Mono" => crate::t!("Mono" as notes),
        // The Gate's mode has a different label from the Sampler's Gate switch.
        () if p.name == "Mode" && item == "Gate" => crate::t!("Gate" as gate),
        // How the notes of a chord lie, and not what one does with a window.
        () if is_voicing && item == "Close" => crate::t!("Close" as voicing),
        () if is_voicing && item == "Open" => crate::t!("Open" as voicing),
        // Where a loop goes, and not the button that brings the song forward.
        () if p.name == "Loop" && item == "Forward" => crate::t!("Forward" as direction),
        // Those of a piano, and no colors.
        () if p.name == "Keys" && item == "White" => crate::t!("White" as piano),
        () if p.name == "Keys" && item == "Black" => crate::t!("Black" as piano),
        // The notes one after the other, or a line that does not bend.
        () if p.name == "Variation" && item == "Straight" => crate::t!("Straight" as arpeggiator),
        () => words::text("", item),
    }
}

/// What somebody types for a value, in English or as `value_of` says it.
pub(super) fn typed(p: &Parameter, text: &str) -> Option<f64> {
    let shown = || (p.items()?.iter()).position(|item| item_of(p, item) == text);
    p.parse(text).or_else(|| Some(p.value_of(shown()?)))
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

/// Reads a time as [`ms`] says it, in milliseconds. The unit can be left out.
pub fn read_ms(text: &str) -> Option<f64> {
    static TIME: Parameter = moss_sound_kit::range(0, "", Unit::Milliseconds, 0., 1., 2., 0.);
    TIME.parse_unclamped(text)
}
