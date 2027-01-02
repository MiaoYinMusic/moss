//! The resting, playing and editing states of Randomizer for `--capture`.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare};
use midi::bench::{Bench, drag, held, let_go, tab};

const MAIN: FamilyCapture =
    prepared(|panels, data, cx| show(panels, data, ("Piano Hands", &[]), cx));

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-randomizer", MAIN),
    (
        "effect-randomizer-playing",
        prepared(|p, d, cx| play(p, d, &[], 4.1, cx)),
    ),
    (
        "effect-randomizer-last-played",
        prepared(|p, d, cx| play(p, d, &[], 6., cx)),
    ),
    (
        "effect-randomizer-left-out",
        prepared(|p, d, cx| play(p, d, &[(CHANCE, 0.), (LOW, 60.)], 4.1, cx)),
    ),
    (
        "effect-randomizer-before",
        prepared(|p, d, cx| show(p, d, ("Piano Hands", &[(TIMING, 32.)]), cx)),
    ),
    (
        "effect-randomizer-after",
        FamilyCapture {
            input: Some(|p, w, cx| pull_timing(p, w, cx, true)),
            ..prepared(|p, d, cx| show(p, d, ("Piano Hands", &[(TIMING, 32.)]), cx))
        },
    ),
    (
        "effect-randomizer-cursor",
        FamilyCapture {
            input: Some(|_, w, cx| tab(w, cx)),
            ..MAIN
        },
    ),
    (
        "effect-randomizer-automation",
        prepared(|p, mut d, cx| {
            d.automated = [TIMING, CHANCE].into();
            show(p, d, ("Piano Hands", &[]), cx);
        }),
    ),
    (
        "effect-randomizer-pulled",
        FamilyCapture {
            input: Some(|p, w, cx| pull_timing(p, w, cx, false)),
            ..prepared(|p, d, cx| show(p, d, ("Piano Hands", &[(TIMING, 32.)]), cx))
        },
    ),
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

fn play(
    panels: &mut Panels,
    data: PanelData,
    own: &[(u16, f64)],
    beat: f64,
    cx: &mut Context<Panels>,
) {
    let slot = data.slot;
    let mut bench = Bench::show(EFFECT, panels, data, ("Piano Hands", own), cx);
    bench.notes = INPUTS
        .into_iter()
        .enumerate()
        .map(|(n, velocity)| {
            let start = n as f64 * 0.25;
            let last = n + 1 == INPUTS.len();
            let key = if last { 60 } else { 48 + (n % 4) as u8 };
            let end = start + if last { 0.75 } else { 0.15 };
            PlayNote {
                velocity,
                ..held(key, start, end)
            }
        })
        .collect();
    bench.play_to(beat);
    panels.hear(slot, &bench.news(), cx);
}

fn pull_timing(panels: &Entity<Panels>, w: &mut Window, cx: &mut App, released: bool) {
    let panel = panels.read(cx).get(1).unwrap().panel.read(cx);
    let (_, live) = panel.family.as_ref().unwrap();
    let shown = live.read(cx).shown();
    let field = pictures::Field::shown(&shown);
    let from = field.grip(TIMING, number(shown.values, TIMING) as f32);
    let to = field.grip(TIMING, 38.);
    let mut bench = Bench::new(EFFECT, &[]);
    bench.values.clone_from(shown.heard);
    cx.subscribe(panels, move |panels, event, cx| {
        if let PanelEvent::Turn { knobs, .. } = event {
            bench.values.extend(knobs.iter().copied());
            panels.update(cx, |panels, cx| panels.hear(1, &bench.news(), cx));
        }
    })
    .detach();
    drag(panels, &[from, to], w, cx);
    if released {
        let_go(panels, to, w, cx);
    }
}

fn widest(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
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
    let bench = Bench::new(EFFECT, &wide);
    data.track = "Upper keys and quiet notes of the chamber ensemble".into();
    data.values.clone_from(&bench.values);
    panels.set_data(vec![data], cx);
    panels.hear(slot, &bench.news(), cx);
}
