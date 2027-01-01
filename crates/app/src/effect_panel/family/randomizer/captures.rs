//! The resting factory states of Randomizer for `--capture`.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare};
use midi::bench::Bench;

const MAIN: FamilyCapture =
    prepared(|panels, data, cx| show(panels, data, ("Piano Hands", &[]), cx));

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-randomizer", MAIN),
    (
        "effect-randomizer-new",
        prepared(|p, d, cx| show(p, d, ("", &[]), cx)),
    ),
    (
        "effect-randomizer-dice",
        prepared(|p, d, cx| show(p, d, ("Dice", &[]), cx)),
    ),
    (
        "effect-randomizer-shimmer",
        prepared(|p, d, cx| show(p, d, ("Shimmer", &[]), cx)),
    ),
    (
        "effect-randomizer-half",
        prepared(|p, d, cx| show(p, d, ("Half of Them", &[]), cx)),
    ),
    (
        "effect-randomizer-loose",
        prepared(|p, d, cx| show(p, d, ("Loose Drummer", &[]), cx)),
    ),
    (
        "effect-randomizer-off",
        prepared(|p, mut d, cx| {
            d.bypassed = true;
            show(p, d, ("Piano Hands", &[]), cx);
        }),
    ),
    (
        "effect-randomizer-presets",
        FamilyCapture {
            browse: true,
            ..MAIN
        },
    ),
    (
        "effect-randomizer-pass",
        prepared(|p, d, cx| show(p, d, ("Piano Hands", &[(LOW, 90.), (HIGH, 20.)]), cx)),
    ),
    (
        "effect-randomizer-none",
        prepared(|p, d, cx| show(p, d, ("Piano Hands", &[(CHANCE, 0.)]), cx)),
    ),
    (
        "effect-randomizer-others",
        FamilyCapture {
            family: &OTHERS,
            ..MAIN
        },
    ),
    ("effect-randomizer-widest", prepared(widest)),
];

const OTHERS: Family = Family {
    notes: |shown| {
        let mut notes = notes(shown);
        for knob in EFFECT.knobs() {
            notes.entry(knob.id).or_default().hand = Some("Ben".into());
        }
        notes
    },
    ..RANDOMIZER
};

const fn prepared(prepare: Prepare) -> FamilyCapture {
    FamilyCapture {
        prepare: Some(prepare),
        ..FamilyCapture::new(Face::Midi(EFFECT), LAYOUT, &RANDOMIZER)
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

fn widest(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    let wide = [
        (TIMING, 60.),
        (TOUCH, 30.),
        (CHANCE, 100.),
        (VELOCITY, 127.),
        (PITCH, 24.),
        (EVERY, 4.),
        (DELAY, 960.),
        (SEED, 65535.),
        (LOW, 12.),
        (HIGH, 127.),
    ];
    show(panels, data, ("String Section", &wide), cx);
    let mut data = panels.get(slot).unwrap().panel.read(cx).data.clone();
    data.track = t!("Upper keys and quiet notes of the chamber ensemble").into();
    panels.set_data(vec![data], cx);
}
