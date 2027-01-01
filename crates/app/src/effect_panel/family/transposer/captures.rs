//! The Transposer at rest in its factory and song-key states.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare};
use crate::widgets::parameters::Press;
use midi::bench::Bench;

const PLAIN: FamilyCapture = FamilyCapture {
    prepare: Some(|panels, data, cx| show(panels, data, ("Song Key", &[]), cx)),
    ..FamilyCapture::new(DEVICE, LAYOUT, &TRANSPOSER)
};

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-transposer", PLAIN),
    (
        "effect-transposer-new",
        prepared(|p, d, cx| show(p, d, ("", &[]), cx)),
    ),
    (
        "effect-transposer-leave-out",
        prepared(|p, d, cx| show(p, d, ("Only Song Notes", &[]), cx)),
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
        prepared(|p, d, cx| show(p, d, ("Octave Up", &[]), cx)),
    ),
    (
        "effect-transposer-far",
        prepared(|p, d, cx| show(p, d, ("Up a Third", &[(BY, -19.)]), cx)),
    ),
    (
        "effect-transposer-whole-tones",
        prepared(|p, d, cx| show(p, d, ("Whole Tones", &[]), cx)),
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
        prepared(|p, d, cx| show(p, d, ("Dominant Desert", &[(ROOT, 6.)]), cx)),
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
                show(panels, data, ("Dominant Desert", &[(ROOT, 6.)]), cx);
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
) {
    let slot = data.slot;
    let mut bench = Bench::show(MidiEffect::Transposer, panels, data, numbers, cx);
    let minor = KeySignature::new(-1, true).expect("D minor");
    bench.keys.push((0, minor));
    panels.hear(slot, &bench.news(), cx);
}

fn open_scale(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    w.draw(cx).clear(cx);
    let panel = &panels.read(cx).get(1).expect("the window").panel;
    let numbers = panel.read(cx).numbers.clone().expect("the Scale menu");
    numbers.update(cx, |numbers, cx| {
        numbers.apply(SCALE_MENU, Press::Click, Pos::default(), w, cx)
    });
}
