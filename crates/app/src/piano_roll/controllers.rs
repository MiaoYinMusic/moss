//! The MIDI controllers of a region, as people know them: their names, and their
//! values as the numbers that MIDI has for them.

use moss_project_model::{ControlKind, Motion};
use moss_ui_kit::words::{self, Text};

pub const PEDAL: ControlKind = ControlKind::Controller(64);
const PAN: ControlKind = ControlKind::Controller(10);

/// Those that the menu always offers.
pub const COMMON: [ControlKind; 7] = [
    PEDAL,
    ControlKind::PitchBend,
    ControlKind::Controller(1),
    ControlKind::Controller(11),
    ControlKind::Controller(7),
    PAN,
    ControlKind::Pressure,
];

/// Or the number of one that has no name.
fn known(kind: ControlKind) -> Result<Text, u8> {
    Ok(match kind {
        ControlKind::PitchBend => n!("Pitch Bend" as controller),
        ControlKind::Pressure => n!("Channel Pressure" as controller),
        ControlKind::Controller(1) => n!("Modulation" as controller),
        ControlKind::Controller(7) => n!("Volume" as controller),
        ControlKind::Controller(10) => n!("Pan" as controller),
        ControlKind::Controller(11) => n!("Expression" as controller),
        ControlKind::Controller(64) => n!("Sustain" as controller),
        ControlKind::Controller(number) => return Err(number),
        ControlKind::Parameter { .. } => n!("Plug-in Parameter" as controller),
    })
}

/// In English, for ids and the history.
pub fn name(kind: ControlKind) -> String {
    known(kind).map_or_else(
        |number| n!("Controller {number}" as controller, number = number),
        |name| name.0.into(),
    )
}

/// In the language of the window.
pub fn shown_name(kind: ControlKind) -> String {
    known(kind).map_or_else(
        |number| t!("Controller {number}", number),
        |name| words::text("controller", name.0).into(),
    )
}

/// Whether the strip below the notes shows it. Parameters of plug-ins are
/// automation, and are drawn in the tracks area.
pub fn is_midi(kind: ControlKind) -> bool {
    kind.motion() == Motion::Step
}

/// The lowest and the highest number.
pub fn limits(kind: ControlKind) -> (i32, i32) {
    match kind {
        ControlKind::PitchBend => (-8_192, 8_191),
        _ => (0, 127),
    }
}

/// The travel down is one number longer than the one up, so each has its own scale.
fn scale(kind: ControlKind, is_down: bool) -> f32 {
    let (low, high) = limits(kind);
    if is_down { -low as f32 } else { high as f32 }
}

pub fn number(kind: ControlKind, amount: f32) -> i32 {
    (amount * scale(kind, amount < 0.0)).round() as i32
}

pub fn amount(kind: ControlKind, number: i32) -> f32 {
    let (low, high) = limits(kind);
    let number = number.clamp(low, high);
    number as f32 / scale(kind, number < 0)
}

pub fn text(kind: ControlKind, amount: f32) -> String {
    let number = number(kind, amount);
    let sign = if number < 0 { "−" } else { "" };
    format!("{sign}{}", number.unsigned_abs())
}

/// Reads what somebody has typed.
pub fn parse(kind: ControlKind, text: &str) -> Option<f32> {
    let number = text.trim().replace('−', "-").parse().ok()?;
    let (low, high) = limits(kind);
    (low..=high).contains(&number).then(|| amount(kind, number))
}

/// How far up a value is drawn, from 0 to 1.
pub fn height(kind: ControlKind, amount: f32) -> f32 {
    match kind {
        ControlKind::PitchBend => amount.midpoint(1.0),
        _ => amount,
    }
}

/// The nearest value that MIDI has a number for.
pub fn at_height(kind: ControlKind, height: f32) -> f32 {
    let height = height.clamp(0.0, 1.0);
    let exact = match kind {
        ControlKind::PitchBend => height * 2.0 - 1.0,
        _ => height,
    };
    amount(kind, number(kind, exact))
}

/// The value in the middle, for those that go to both sides of it.
pub fn middle(kind: ControlKind) -> Option<f32> {
    match kind {
        ControlKind::PitchBend => Some(0.0),
        PAN => Some(amount(kind, 64)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEND: ControlKind = ControlKind::PitchBend;

    #[test]
    fn values_are_the_numbers_of_midi() {
        assert_eq!([-1.0, 0.0, 1.0].map(|a| number(BEND, a)), [-8192, 0, 8191]);
        assert_eq!([-1.0, 1.0].map(|a| text(BEND, a)), ["−8192", "8191"]);
        assert_eq!(text(BEND, -0.00001), "0");
        assert_eq!([0.0, 0.5, 1.0].map(|a| number(PEDAL, a)), [0, 64, 127]);
        for kind in COMMON {
            let (low, high) = limits(kind);
            for n in low..=high {
                let exact = amount(kind, n);
                assert_eq!(number(kind, exact), n);
                assert_eq!(number(kind, at_height(kind, height(kind, exact))), n);
                assert_eq!(parse(kind, &text(kind, exact)), Some(exact));
            }
        }
        assert_eq!(at_height(BEND, 0.5), 0.0);
        assert_eq!([-1.0, 2.0].map(|h| at_height(BEND, h)), [-1.0, 1.0]);
    }

    #[test]
    fn only_numbers_that_midi_has_can_be_typed() {
        assert_eq!(parse(BEND, " -8192 "), Some(-1.0));
        assert_eq!(parse(BEND, "+8191"), Some(1.0));
        assert_eq!(parse(PEDAL, "127"), Some(1.0));
        for (kind, text) in [
            (BEND, "8192"),
            (BEND, "-8193"),
            (PEDAL, "128"),
            (PEDAL, "-1"),
            (PEDAL, "64.5"),
            (PEDAL, ""),
            (PEDAL, "up"),
        ] {
            assert_eq!(parse(kind, text), None, "{text}");
        }
    }
}
