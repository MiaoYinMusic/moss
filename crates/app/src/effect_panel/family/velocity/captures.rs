//! The factory, playing and editing states of Velocity for `--capture`.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare};
use gpui::{MouseButton, MouseUpEvent, PlatformInput};
use midi::bench::{Bench, drag, held};

const DEVICE: Face = Face::Midi(MidiEffect::Velocity);
const PLAIN: FamilyCapture = prepared(|panels, data, cx| softer(panels, data, &[], cx));
// 47 and 48 give the same height, and the one nearer to the press is taken.
const BEFORE: FamilyCapture = prepared(|p, d, cx| softer(p, d, &[(CURVE, 60.)], cx));

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-velocity", PLAIN),
    (
        "effect-velocity-playing",
        prepared(|p, d, cx| play(p, d, &[], 4., cx)),
    ),
    (
        "effect-velocity-last",
        prepared(|p, d, cx| play(p, d, &[], 4.5, cx)),
    ),
    (
        "effect-velocity-chord",
        prepared(|p, d, cx| {
            let slot = d.slot;
            let mut bench = show(p, d, ("Softer Touch", &[(KEY_TRACK, 64.)]), cx);
            bench.notes = [(60, 84), (64, 73), (67, 94)]
                .map(|(key, velocity)| PlayNote {
                    velocity,
                    ..held(key, 0., 2.)
                })
                .into();
            bench.play_to(0.5);
            p.hear(slot, &bench.news(), cx);
        }),
    ),
    ("effect-velocity-before", BEFORE),
    (
        "effect-velocity-pulled",
        FamilyCapture {
            input: Some(|p, w, cx| pull(p, w, cx, false)),
            ..BEFORE
        },
    ),
    (
        "effect-velocity-after",
        FamilyCapture {
            input: Some(|p, w, cx| pull(p, w, cx, true)),
            ..BEFORE
        },
    ),
    (
        "effect-velocity-crossed",
        prepared(|p, d, cx| softer(p, d, &[(MINIMUM, 90.), (MAXIMUM, 40.)], cx)),
    ),
    (
        "effect-velocity-close",
        prepared(|p, d, cx| softer(p, d, &[(MINIMUM, 60.), (MAXIMUM, 70.)], cx)),
    ),
    (
        "effect-velocity-pass-playing",
        prepared(|p, d, cx| play(p, d, &[(HIGH, 48.)], 4., cx)),
    ),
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

fn play(
    panels: &mut Panels,
    data: PanelData,
    own: &[(u16, f64)],
    beat: f64,
    cx: &mut Context<Panels>,
) {
    let slot = data.slot;
    let mut bench = show(panels, data, ("Softer Touch", own), cx);
    let inputs = [
        56, 118, 45, 96, 31, 60, 81, 121, 40, 66, 92, 106, 37, 68, 24, 84,
    ];
    bench.notes = inputs
        .into_iter()
        .enumerate()
        .map(|(n, velocity)| {
            let from = n as f64 * 0.25;
            let duration = if n + 1 == inputs.len() { 0.5 } else { 0.125 };
            PlayNote {
                velocity,
                ..held(60, from, from + duration)
            }
        })
        .collect();
    bench.play_to(beat);
    panels.hear(slot, &bench.news(), cx);
}

fn pull(panels: &Entity<Panels>, w: &mut Window, cx: &mut App, released: bool) {
    let window = panels.read(cx).get(1).expect("the window");
    let panel = window.panel.read(cx);
    let mut values = panel.parameters.read(cx).values().clone();
    let key = panel.own::<Velocity>(cx).shown_key(true);
    let at = |values: &BTreeMap<u16, f64>| pictures::velocity_y(touch(values, key, 64));
    let before = at(&values);
    let mut bench = Bench::new(MidiEffect::Velocity, &[]);
    bench.values.clone_from(&values);
    values.insert(CURVE, 48.);
    let after = at(&values);
    let x = pictures::curve_x(64);
    cx.subscribe(panels, move |panels, event, cx| {
        if let PanelEvent::Turn { knobs, .. } = event {
            bench.values.extend(knobs.iter().copied());
            panels.update(cx, |panels, cx| panels.hear(1, &bench.news(), cx));
        }
    })
    .detach();
    drag(panels, &[(x, before), (x, after)], w, cx);
    if released {
        let origin = panels
            .read(cx)
            .get(1)
            .and_then(|window| window.origin)
            .expect("the window has a place");
        let event = MouseUpEvent {
            position: origin + point(px(x), px(after)),
            button: MouseButton::Left,
            click_count: 1,
            ..MouseUpEvent::default()
        };
        w.dispatch_event(PlatformInput::MouseUp(event), cx);
        w.refresh();
        w.draw(cx).clear(cx);
    }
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
