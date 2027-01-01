//! The pictures of `--capture`.

use super::controls::{AFTER, CROSSFADE, LOOP, REVERSE};
use super::example::{one_hit, samples, second};
use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare};
use moss_project_session::Instrument;

const FACE: Face = Face::Instrument(Instrument::Sampler);

/// One part of a slow pad.
macro_rules! part {
    ($part:expr) => {
        |panels, data, cx| slow_pad(panels, data, second(Some($part)), cx)
    };
}

const fn large(prepare: Prepare) -> FamilyCapture {
    FamilyCapture {
        prepare: Some(prepare),
        ..FamilyCapture::new(FACE, super::LARGE, &SAMPLER)
    }
}

const fn small(capture: FamilyCapture) -> FamilyCapture {
    FamilyCapture {
        layout: super::LOW,
        ..capture
    }
}

const PLAIN: FamilyCapture = large(|panels, data, cx| slow_pad(panels, data, second(None), cx));
const FILTER_ROW: FamilyCapture = large(part!(0));
const AMP_ROW: FamilyCapture = large(part!(1));
const CHARACTER_ROW: FamilyCapture = large(part!(2));
const PLAY_ROW: FamilyCapture = large(part!(3));
const HITS: FamilyCapture = large(|panels, mut data, cx| {
    one_hit(&mut data);
    show(panels, data, "Living Hits", Open::default(), cx);
});
const NO_SAMPLE: FamilyCapture =
    large(|panels, data, cx| show(panels, data, "Plain Notes", Open::default(), cx));
const HAND: FamilyCapture = large(|panels, data, cx| {
    slow_pad(panels, data, second(Some(1)), cx);
    give_to_anna(panels, cx);
});

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-sampler", PLAIN),
    ("effect-sampler-small", small(PLAIN)),
    ("effect-sampler-filter", FILTER_ROW),
    ("effect-sampler-small-filter", small(FILTER_ROW)),
    ("effect-sampler-amp", AMP_ROW),
    ("effect-sampler-small-amp", small(AMP_ROW)),
    ("effect-sampler-character", CHARACTER_ROW),
    ("effect-sampler-small-character", small(CHARACTER_ROW)),
    ("effect-sampler-play", PLAY_ROW),
    ("effect-sampler-small-play", small(PLAY_ROW)),
    ("effect-sampler-oneshot", HITS),
    ("effect-sampler-small-oneshot", small(HITS)),
    ("effect-sampler-empty", NO_SAMPLE),
    ("effect-sampler-small-empty", small(NO_SAMPLE)),
    (
        "effect-sampler-presets",
        FamilyCapture {
            browse: true,
            ..PLAIN
        },
    ),
    ("effect-sampler-hand", HAND),
    ("effect-sampler-small-hand", small(HAND)),
    (
        "effect-sampler-no-loop",
        large(|panels, mut data, cx| {
            samples(&mut data);
            show(panels, data, "Worn Keys", second(Some(2)), cx);
            let first = panels.get(1).expect("the window").panel.clone();
            first.update(cx, |panel, cx| {
                let open = Open {
                    chosen: Some(1),
                    ..panel.open
                };
                panel.show(open, cx);
            });
        }),
    ),
    (
        "effect-sampler-off",
        large(|panels, mut data, cx| {
            data.bypassed = true;
            slow_pad(panels, data, second(None), cx);
        }),
    ),
];

fn slow_pad(panels: &mut Panels, mut data: PanelData, open: Open, cx: &mut Context<Panels>) {
    samples(&mut data);
    show(panels, data, "Slow Pad", open, cx);
}

/// This preset with this page and tile.
fn show(
    panels: &mut Panels,
    mut data: PanelData,
    preset: &str,
    open: Open,
    cx: &mut Context<Panels>,
) {
    let mut presets = FACE.presets().iter();
    let preset = presets.find(|it| it.name == preset);
    data.sound = (preset.expect("a factory preset").to_sound()).expect("it is whole");
    data.values.extend(&data.sound.knobs);
    panels.set_data(vec![data], cx);
    let panel = panels.get(1).expect("the window").panel.clone();
    panel.update(cx, |panel, cx| panel.show(open, cx));
}

/// One hand holds only one or two numbers, but this shows each place where one sees it.
fn give_to_anna(panels: &mut Panels, cx: &mut Context<Panels>) {
    let held = [
        LEVEL, MODE, TUNE, RESONANCE, AMP_HOLD, AMP_ENV[1], GATE, GLIDE, LOOP, CROSSFADE, AFTER,
        REVERSE,
    ];
    let hands = held.map(|id| ((1, id), "Anna".into()));
    panels.set_hands(hands.into(), cx);
}
