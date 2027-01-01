//! The resting states of the Note Repeater for `--capture`.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare};
use midi::bench::Bench;

const DEVICE: Face = Face::Midi(EFFECT);
const MAIN: FamilyCapture = prepared(|p, d, cx| show(p, d, ("Dotted Echo", &[]), cx));

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-repeater", MAIN),
    (
        "effect-repeater-new",
        prepared(|p, d, cx| show(p, d, ("", &[]), cx)),
    ),
    (
        "effect-repeater-dropped-ball",
        prepared(|p, d, cx| show(p, d, ("Dropped Ball", &[]), cx)),
    ),
    (
        "effect-repeater-climbing-octaves",
        prepared(|p, d, cx| show(p, d, ("Climbing Octaves", &[]), cx)),
    ),
    (
        "effect-repeater-dub-luck",
        prepared(|p, d, cx| show(p, d, ("Dub Luck", &[]), cx)),
    ),
    (
        "effect-repeater-snare-roll",
        prepared(|p, d, cx| show(p, d, ("Snare Roll", &[]), cx)),
    ),
    (
        "effect-repeater-off",
        prepared(|p, mut d, cx| {
            d.bypassed = true;
            show(p, d, ("Dotted Echo", &[]), cx);
        }),
    ),
    (
        "effect-repeater-presets",
        FamilyCapture {
            browse: true,
            ..MAIN
        },
    ),
    (
        "effect-repeater-pass",
        prepared(|p, d, cx| show(p, d, ("Dotted Echo", &[(LOW, 90.), (HIGH, 20.)]), cx)),
    ),
    (
        "effect-repeater-early",
        prepared(|p, d, cx| show(p, d, ("Dotted Echo", &[(REPEATS, 16.), (RATIO, 40.)]), cx)),
    ),
    (
        "effect-repeater-long",
        prepared(|p, d, cx| show(p, d, ("Dotted Echo", &[(REPEATS, 16.), (INTERVAL, 0.)]), cx)),
    ),
    (
        "effect-repeater-others",
        FamilyCapture {
            family: &OTHERS,
            ..MAIN
        },
    ),
    ("effect-repeater-widest", prepared(widest)),
];

const OTHERS: Family = Family {
    notes: |shown| {
        let mut notes = notes(shown);
        for id in [
            INTERVAL, REPEATS, RATIO, SPACING, PITCH, STEP, CHANCE, SEED, LOW, HIGH,
        ] {
            notes.entry(id).or_default().hand = Some("Ben".into());
        }
        notes
    },
    ..REPEATER
};

const fn prepared(prepare: Prepare) -> FamilyCapture {
    FamilyCapture {
        prepare: Some(prepare),
        ..FamilyCapture::new(DEVICE, LAYOUT, &REPEATER)
    }
}

fn show(
    panels: &mut Panels,
    data: PanelData,
    numbers: (&str, &[(u16, f64)]),
    cx: &mut Context<Panels>,
) {
    Bench::show(EFFECT, panels, data, numbers, cx);
}

fn widest(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    data.track = "Upper keys and quiet notes of the chamber ensemble".into();
    let bench = Bench::new(
        EFFECT,
        &[
            (INTERVAL, 11.),
            (REPEATS, 16.),
            (RATIO, 100.),
            (SPACING, 150.),
            (PITCH, -24.),
            (STEP, -127.),
            (CHANCE, 100.),
            (SEED, 65535.),
            (LOW, 1.),
            (HIGH, 126.),
        ],
    );
    data.values.clone_from(&bench.values);
    panels.set_data(vec![data], cx);
    panels.hear(slot, &bench.news(), cx);
}
