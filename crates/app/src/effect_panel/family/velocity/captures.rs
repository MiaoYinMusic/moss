//! The resting looks of the Velocity window for `--capture`.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare};
use midi::bench::Bench;

const DEVICE: Face = Face::Midi(MidiEffect::Velocity);
const PLAIN: FamilyCapture = prepared(|panels, data, cx| softer(panels, data, &[], cx));

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-velocity", PLAIN),
    (
        "effect-velocity-new",
        prepared(|panels, data, cx| {
            show(panels, data, ("", &[]), cx);
        }),
    ),
    (
        "effect-velocity-even",
        prepared(|panels, data, cx| {
            show(panels, data, ("Even Piano", &[]), cx);
        }),
    ),
    (
        "effect-velocity-organ",
        prepared(|panels, data, cx| {
            show(panels, data, ("Organ", &[]), cx);
        }),
    ),
    (
        "effect-velocity-bright-highs",
        prepared(|panels, data, cx| {
            show(panels, data, ("Bright Highs", &[]), cx);
        }),
    ),
    (
        "effect-velocity-track",
        prepared(|panels, data, cx| softer(panels, data, &[(KEY_TRACK, -96.)], cx)),
    ),
    (
        "effect-velocity-limits",
        prepared(|panels, data, cx| softer(panels, data, &[(MINIMUM, 36.), (MAXIMUM, 90.)], cx)),
    ),
    (
        "effect-velocity-pass",
        prepared(|panels, data, cx| softer(panels, data, &[(LOW, 90.), (HIGH, 20.)], cx)),
    ),
    (
        "effect-velocity-off",
        prepared(|panels, mut data, cx| {
            data.bypassed = true;
            softer(panels, data, &[], cx);
        }),
    ),
    (
        "effect-velocity-presets",
        FamilyCapture {
            browse: true,
            ..PLAIN
        },
    ),
    ("effect-velocity-widest", prepared(widest)),
    (
        "effect-velocity-others",
        FamilyCapture {
            family: &OTHERS,
            ..PLAIN
        },
    ),
];

const OTHERS: Family = Family {
    notes: |shown| {
        let mut notes = notes(shown);
        for id in [CURVE, CENTER, KEY_TRACK, LOW, MAXIMUM] {
            notes.entry(id).or_default().hand = Some("Ben".into());
        }
        notes
    },
    ..VELOCITY
};

const fn prepared(prepare: Prepare) -> FamilyCapture {
    FamilyCapture {
        prepare: Some(prepare),
        ..FamilyCapture::new(DEVICE, LAYOUT, &VELOCITY)
    }
}

fn show(
    panels: &mut Panels,
    data: PanelData,
    numbers: (&str, &[(u16, f64)]),
    cx: &mut Context<Panels>,
) -> Bench {
    Bench::show(MidiEffect::Velocity, panels, data, numbers, cx)
}

fn softer(panels: &mut Panels, data: PanelData, own: &[(u16, f64)], cx: &mut Context<Panels>) {
    show(panels, data, ("Softer Touch", own), cx);
}

fn widest(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    data.track = "Upper keys and quiet notes of the chamber ensemble".into();
    let wide = [
        (CURVE, -100.),
        (DYNAMICS, 200.),
        (CENTER, 127.),
        (SCALE, 200.),
        (FIXED, 127.),
        (LOW, 1.),
        (HIGH, 10.),
        (KEY_TRACK, -127.),
        (MINIMUM, 120.),
        (MAXIMUM, 127.),
    ];
    show(panels, data, ("Quieter Ghosts", &wide), cx);
}
