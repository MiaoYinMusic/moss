//! The resting, playing and editing states of the Note Repeater for `--capture`.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare};
use midi::bench::{Bench, drag, held, let_go, tab};

const DEVICE: Face = Face::Midi(EFFECT);
const MAIN: FamilyCapture = prepared(|p, d, cx| show(p, d, ("Dotted Echo", &[]), cx));

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-repeater", MAIN),
    (
        "effect-repeater-playing",
        prepared(|p, d, cx| {
            let slot = d.slot;
            let mut bench = Bench::show(EFFECT, p, d, ("Dotted Echo", &[]), cx);
            bench.notes = vec![PlayNote {
                velocity: 108,
                ..held(60, 0., 0.4125)
            }];
            bench.play_to(0.8);
            p.hear(slot, &bench.news(), cx);
        }),
    ),
    (
        "effect-repeater-after",
        FamilyCapture {
            input: Some(|p, w, cx| pull_ratio(p, w, cx, true)),
            ..MAIN
        },
    ),
    (
        "effect-repeater-cursor",
        FamilyCapture {
            input: Some(|_, w, cx| tab(w, cx)),
            ..MAIN
        },
    ),
    (
        "effect-repeater-automation",
        prepared(|p, mut d, cx| {
            d.automated = [RATIO, CHANCE].into();
            show(p, d, ("Dotted Echo", &[]), cx);
        }),
    ),
    (
        "effect-repeater-pulled",
        FamilyCapture {
            input: Some(|p, w, cx| pull_ratio(p, w, cx, false)),
            ..MAIN
        },
    ),
    (
        "effect-repeater-spacing",
        FamilyCapture {
            input: Some(|p, w, cx| {
                let (x, y, width, height) = LAYOUT.knobs();
                drag(p, &[(x + width * 0.7, y + height * 0.5)], w, cx);
            }),
            ..prepared(|p, d, cx| show(p, d, ("Dotted Echo", &[(SPACING, 110.)]), cx))
        },
    ),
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
            ..prepared(|p, d, cx| show(p, d, ("Dotted Echo", &[(PITCH, 12.)]), cx))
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

fn pull_ratio(panels: &Entity<Panels>, w: &mut Window, cx: &mut App, released: bool) {
    let panel = panels.read(cx).get(1).unwrap().panel.read(cx);
    let (_, live) = panel.family.as_ref().unwrap();
    let shown = live.read(cx).shown();
    let own = shown.own::<Repeater>();
    let row = own.row(State::Example);
    let plot = own.plot(row, shown.scale("beats"));
    let from = pictures::guides(row, plot, shown.heard)[1];
    let mut values = shown.heard.clone();
    values.insert(RATIO, 85.);
    let to = pictures::guides(row, plot, &values)[1];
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
