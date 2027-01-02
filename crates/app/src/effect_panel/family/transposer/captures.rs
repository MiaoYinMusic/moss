//! The Transposer in its factory, playing and editing states.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare, parameters};
use crate::widgets::parameters::Press;
use gpui::{Keystroke, MouseMoveEvent, PlatformInput};
use midi::bench::{Bench, drag, held};

const PLAIN: FamilyCapture = FamilyCapture {
    prepare: Some(|panels, data, cx| {
        show(panels, data, ("Song Key", &[]), cx);
    }),
    ..FamilyCapture::new(DEVICE, LAYOUT, &TRANSPOSER)
};

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-transposer", PLAIN),
    ("effect-transposer-playing", PLAYING),
    (
        "effect-transposer-playing-many",
        prepared(|p, d, cx| play(p, d, &[60, 62, 66, 69, 70, 102], cx)),
    ),
    (
        "effect-transposer-pulled",
        FamilyCapture {
            input: Some(pull),
            ..PLAIN
        },
    ),
    (
        "effect-transposer-cursor",
        FamilyCapture {
            input: Some(cursor),
            ..PLAYING
        },
    ),
    (
        "effect-transposer-hover",
        FamilyCapture {
            input: Some(hover),
            ..PLAYING
        },
    ),
    (
        "effect-transposer-new",
        prepared(|p, d, cx| {
            show(p, d, ("", &[]), cx);
        }),
    ),
    (
        "effect-transposer-leave-out",
        prepared(|p, d, cx| {
            show(p, d, ("Only Song Notes", &[]), cx);
        }),
    ),
    (
        "effect-transposer-own",
        prepared(|p, d, cx| {
            show(
                p,
                d,
                ("", &[(MORE, OWN_NOTES), (TONES[4], 0.), (TONES[10], 1.)]),
                cx,
            );
        }),
    ),
    (
        "effect-transposer-empty",
        prepared(|p, d, cx| {
            let empty: Vec<_> = [(MORE, OWN_NOTES)]
                .into_iter()
                .chain(TONES.map(|id| (id, 0.)))
                .collect();
            show(p, d, ("", &empty), cx);
        }),
    ),
    (
        "effect-transposer-up",
        prepared(|p, d, cx| {
            show(p, d, ("Octave Up", &[]), cx);
        }),
    ),
    (
        "effect-transposer-far",
        prepared(|p, d, cx| {
            show(p, d, ("Up a Third", &[(BY, -19.)]), cx);
        }),
    ),
    (
        "effect-transposer-whole-tones",
        prepared(|p, d, cx| {
            show(p, d, ("Whole Tones", &[]), cx);
        }),
    ),
    (
        "effect-transposer-off",
        prepared(|p, mut d, cx| {
            d.bypassed = true;
            show(p, d, ("Song Key", &[]), cx);
        }),
    ),
    (
        "effect-transposer-presets",
        FamilyCapture {
            browse: true,
            ..PLAIN
        },
    ),
    (
        "effect-transposer-widest",
        prepared(|p, d, cx| {
            show(p, d, ("Dominant Desert", &[(ROOT, 6.)]), cx);
        }),
    ),
    (
        "effect-transposer-scale-list",
        FamilyCapture {
            input: Some(open_scale),
            ..PLAIN
        },
    ),
    (
        "effect-transposer-others",
        FamilyCapture {
            prepare: Some(|panels, data, cx| {
                let slot = data.slot;
                show(
                    panels,
                    data,
                    ("Dominant Desert", &[(ROOT, 6.), (BY, 5.)]),
                    cx,
                );
                let ids = [
                    (BY, "Anna"),
                    (MORE, "Ben"),
                    (ROOT, "Anna"),
                    (OUTSIDE, "Ben"),
                    (TONES[6], "Anna"),
                ];
                panels.set_hands(ids.map(|(id, name)| ((slot, id), name.into())).into(), cx);
            }),
            ..PLAIN
        },
    ),
];

const PLAYING: FamilyCapture = prepared(|p, d, cx| play(p, d, &EXAMPLE, cx));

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
    let slot = data.slot;
    let mut bench = Bench::show(MidiEffect::Transposer, panels, data, numbers, cx);
    let minor = KeySignature::new(-1, true).expect("D minor");
    bench.keys.push((0, minor));
    panels.hear(slot, &bench.news(), cx);
    bench
}

fn play(panels: &mut Panels, data: PanelData, keys: &[u8], cx: &mut Context<Panels>) {
    let slot = data.slot;
    let mut bench = show(panels, data, ("Song Key", &[]), cx);
    bench.notes = keys.iter().map(|&key| held(key, 0., 2.)).collect();
    bench.play_to(0.5);
    panels.hear(slot, &bench.news(), cx);
}

fn pull(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    let mut bench = Bench::new(MidiEffect::Transposer, &[(MORE, SONG_KEY)]);
    bench
        .keys
        .push((0, KeySignature::new(-1, true).expect("D minor")));
    cx.subscribe(panels, move |panels, event, cx| {
        if let PanelEvent::Turn { knobs, .. } = event {
            bench.values.extend(knobs.iter().copied());
            panels.update(cx, |panels, cx| panels.hear(1, &bench.news(), cx));
        }
    })
    .detach();
    let at = |by| (pictures::ruler_x(by), pictures::RULER_Y);
    drag(panels, &[at(0), at(5)], w, cx);
}

fn cursor(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    w.draw(cx).clear(cx);
    let focus = parameters(panels, cx).read(cx).stop_focus(EDIT_SCALE, cx);
    focus.focus(w, cx);
    for _ in 0..4 {
        w.draw(cx).clear(cx);
        w.dispatch_keystroke(Keystroke::parse("right").expect("the Right arrow"), cx);
    }
}

fn hover(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    w.draw(cx).clear(cx);
    let window = panels.read(cx).get(1).expect("the window");
    let origin = window.origin.expect("it has been placed");
    let lower = window.panel.read(cx).own::<Transposer>(cx).map().lower();
    let at = lower
        .place(live::bounds(pictures::BELOW), 66)
        .expect("F sharp is drawn");
    let event = MouseMoveEvent {
        position: origin + at.center(),
        ..MouseMoveEvent::default()
    };
    w.dispatch_event(PlatformInput::MouseMove(event), cx);
}

fn open_scale(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    w.draw(cx).clear(cx);
    let panel = &panels.read(cx).get(1).expect("the window").panel;
    let numbers = panel.read(cx).numbers.clone().expect("the Scale menu");
    numbers.update(cx, |numbers, cx| {
        numbers.apply(SCALE_MENU, Press::Click, Pos::default(), w, cx)
    });
}
