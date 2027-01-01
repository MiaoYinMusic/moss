//! The window of the Chord for `--capture`.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare, open_list, parameters};
use gpui::{Keystroke, MouseMoveEvent, PlatformInput};
use midi::bench::{Bench, drag, held};

const DEVICE: Face = Face::Midi(MidiEffect::Chord);
const PLAIN: FamilyCapture = FamilyCapture {
    prepare: Some(|panels, data, cx| {
        slow_harp(panels, data, &[], cx);
    }),
    ..FamilyCapture::new(DEVICE, LAYOUT, &CHORD)
};

/// Each with a preset of ours, or as a new Chord is.
pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-chord", PLAIN),
    (
        "effect-chord-new",
        prepared(|panels, data, cx| {
            show(panels, data, ("", &[]), cx);
        }),
    ),
    (
        "effect-chord-empty",
        prepared(|panels, data, cx| {
            show(panels, data, ("", &VOICES.map(|id| (id, OFF))), cx);
        }),
    ),
    (
        "effect-chord-range",
        prepared(|panels, data, cx| {
            slow_harp(panels, data, &[(RANGE[0], 24.), (RANGE[1], 72.)], cx);
        }),
    ),
    (
        "effect-chord-pass",
        prepared(|panels, data, cx| {
            let slot = data.slot;
            let range = [(RANGE[0], 48.), (RANGE[1], 72.)];
            let bench = slow_harp(panels, data, &range, cx);
            open_key(panels, slot, 76, &bench, cx);
        }),
    ),
    (
        "effect-chord-close",
        prepared(|panels, data, cx| {
            let close = [(VOICING, CLOSE_AND_BASS), (LOWEST, 52.), (DIRECTION, 1.)];
            slow_harp(panels, data, &close, cx);
        }),
    ),
    (
        "effect-chord-eighths",
        prepared(|panels, data, cx| {
            show(panels, data, ("Strummed Eighths", &[]), cx);
        }),
    ),
    (
        "effect-chord-long-name",
        prepared(|panels, data, cx| {
            show(panels, data, ("Sixth Below in Key", &[]), cx);
        }),
    ),
    (
        "effect-chord-perkey",
        prepared(|p, d, cx| per_key(p, d, 62, cx)),
    ),
    (
        "effect-chord-perkey-silent",
        prepared(|p, d, cx| per_key(p, d, 63, cx)),
    ),
    ("effect-chord-perkey-playing", prepared(per_key_playing)),
    ("effect-chord-playing", prepared(playing)),
    ("effect-chord-widest", prepared(widest)),
    (
        "effect-chord-off",
        prepared(|panels, mut data, cx| {
            data.bypassed = true;
            slow_harp(panels, data, &[], cx);
        }),
    ),
    (
        "effect-chord-presets",
        FamilyCapture {
            browse: true,
            ..PLAIN
        },
    ),
    (
        "effect-chord-others",
        FamilyCapture {
            family: &OTHERS,
            ..PLAIN
        },
    ),
    (
        "effect-chord-voicing",
        FamilyCapture {
            input: Some(|panels, w, cx| open_list(panels, VOICING, w, cx)),
            ..PLAIN
        },
    ),
    (
        "effect-chord-strum",
        FamilyCapture {
            input: Some(|panels, w, cx| {
                let (strum, _) = grips_of(panels, cx);
                pull(panels, &[strum, (strum.0 - 30., strum.1)], w, cx);
            }),
            ..PLAIN
        },
    ),
    (
        "effect-chord-tilt",
        FamilyCapture {
            input: Some(|panels, w, cx| {
                let (_, tilt) = grips_of(panels, cx);
                pull(panels, &[tilt, (tilt.0, tilt.1 - 14.)], w, cx);
            }),
            ..PLAIN
        },
    ),
    (
        "effect-chord-refused",
        FamilyCapture {
            input: Some(|panels, w, cx| {
                pull(panels, &[middle_of(panels, BELOW, 77, cx)], w, cx);
            }),
            ..PLAIN
        },
    ),
    (
        "effect-chord-hover",
        FamilyCapture {
            input: Some(|panels, w, cx| {
                w.draw(cx).clear(cx);
                let (x, y) = middle_of(panels, BELOW, 69, cx);
                let origin = panels.read(cx).get(1).expect("the window").origin;
                let position = origin.expect("it has been placed") + point(px(x), px(y));
                let event = MouseMoveEvent {
                    position,
                    ..MouseMoveEvent::default()
                };
                w.dispatch_event(PlatformInput::MouseMove(event), cx);
            }),
            ..PLAIN
        },
    ),
    (
        "effect-chord-keys",
        FamilyCapture {
            input: Some(|panels, w, cx| {
                let params = parameters(panels, cx);
                let focus = params.read(cx).stop_focus(KEYS_BELOW, cx);
                w.draw(cx).clear(cx);
                focus.focus(w, cx);
                for name in ["up", "left", "left", "left"] {
                    w.draw(cx).clear(cx);
                    w.dispatch_keystroke(Keystroke::parse(name).expect("a key"), cx);
                }
            }),
            ..PLAIN
        },
    ),
];

/// Anna pulls Strum, and Ben has turned some others.
const OTHERS: Family = Family {
    notes: |shown| {
        let mut notes = notes(shown);
        let ben = [VOICES[1], DIRECTION, RANGE[0], LOWEST, MODE].map(|id| (id, "Ben"));
        for (id, name) in ben.into_iter().chain([(STRUM, "Anna")]) {
            notes.entry(id).or_default().hand = Some(name.into());
        }
        notes
    },
    ..CHORD
};

const fn prepared(prepare: Prepare) -> FamilyCapture {
    FamilyCapture {
        prepare: Some(prepare),
        ..PLAIN
    }
}

fn show(
    panels: &mut Panels,
    data: PanelData,
    numbers: (&str, &[(u16, f64)]),
    cx: &mut Context<Panels>,
) -> Bench {
    Bench::show(MidiEffect::Chord, panels, data, numbers, cx)
}

fn slow_harp(
    panels: &mut Panels,
    data: PanelData,
    own: &[(u16, f64)],
    cx: &mut Context<Panels>,
) -> Bench {
    show(panels, data, ("Slow Harp", own), cx)
}

/// Five keys of C major with a chord each, and this one is open.
fn per_key(panels: &mut Panels, data: PanelData, key: u8, cx: &mut Context<Panels>) {
    let slot = data.slot;
    let bench = show(panels, data, ("Slow Harp", &in_c()), cx);
    open_key(panels, slot, key, &bench, cx);
}

fn in_c() -> Vec<(u16, f64)> {
    chords_of(&[
        (60, &[60, 64, 67, 71]),
        (62, &[62, 65, 69, 72, 76]),
        (64, &[64, 67, 71, 74]),
        (65, &[65, 69, 72, 76]),
        (67, &[67, 71, 74, 77]),
    ])
}

fn open_key(panels: &mut Panels, slot: u128, key: u8, bench: &Bench, cx: &mut Context<Panels>) {
    let panel = panels.get(slot).expect("the window").panel.clone();
    panel.update(cx, |panel, cx| choose(panel, key, cx));
    panels.hear(slot, &bench.news(), cx);
}

/// Four notes of the harp have begun.
fn playing(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    let mut bench = slow_harp(panels, data, &[], cx);
    bench.notes = vec![held(60, 0., 4.)];
    for beat in [0.01, 0.2, 0.36] {
        bench.play_to(beat);
        panels.hear(slot, &bench.news(), cx);
    }
}

/// The song plays C while the chord of D is open.
fn per_key_playing(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    let mut bench = show(panels, data, ("", &in_c()), cx);
    open_key(panels, slot, 62, &bench, cx);
    bench.notes = vec![held(60, 0., 4.)];
    bench.play_to(0.1);
    panels.hear(slot, &bench.news(), cx);
}

/// The widest text in each field, to see that it has room.
fn widest(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let wide = [
        (VOICING, 4.),
        (DIRECTION, 3.),
        (LOWEST, 54.),
        (TILT, -100.),
        (STRUM, 960.),
        (RANGE[0], 1.),
        (RANGE[1], 126.),
    ];
    let voices = VOICES.map(|id| (id, -24.));
    let all: Vec<_> = voices.into_iter().chain(wide).collect();
    show(panels, data, ("Sixth Below in Key", &all), cx);
}

fn grips_of(panels: &Entity<Panels>, cx: &App) -> ((f32, f32), (f32, f32)) {
    let panel = panels.read(cx).get(1).expect("the window").panel.read(cx);
    let (_, live) = panel.family.as_ref().expect("a family window");
    let plot = pictures::Plot::of(panel.own(cx), &live.read(cx).shown());
    plot.grips().expect("more than one note")
}

/// Near the foot of a key.
fn middle_of(panels: &Entity<Panels>, board: Frame, key: u8, cx: &App) -> (f32, f32) {
    let panel = panels.read(cx).get(1).expect("the window").panel.read(cx);
    let keys = panel.own::<Chords>(cx).keys();
    (pictures::middle(keys, key), board.1 + board.3 - 12.)
}

/// A hand at these places, and what it turns is heard, as in a song.
fn pull(panels: &Entity<Panels>, places: &[(f32, f32)], w: &mut Window, cx: &mut App) {
    let knobs = parameters(panels, cx).read(cx).values().clone();
    let knobs: Vec<_> = knobs.into_iter().collect();
    let mut bench = Bench::new(MidiEffect::Chord, &knobs);
    cx.subscribe(panels, move |panels, event, cx| {
        if let PanelEvent::Turn { knobs, .. } = event {
            bench.values.extend(knobs.iter().copied());
            panels.update(cx, |panels, cx| panels.hear(1, &bench.news(), cx));
        }
    })
    .detach();
    drag(panels, places, w, cx);
}
