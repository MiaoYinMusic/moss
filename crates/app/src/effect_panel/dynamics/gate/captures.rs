//! Hidden pictures of the Gate, played by the device used in a song.

use super::*;
use crate::effect_panel::capture::FamilyCapture;
use bench::{Bench, Sound, bass, guitars, kick, preset, snare};

const PLAIN: FamilyCapture = FamilyCapture::new(Face::Fx(Effect::Gate), LAYOUT, &GATE);
const SNARE: FamilyCapture = FamilyCapture {
    prepare: Some(|panels, data, cx| play_snare(panels, data, &[], cx)),
    ..PLAIN
};

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-gate", SNARE),
    (
        "effect-gate-duck",
        FamilyCapture {
            prepare: Some(|panels, data, cx| {
                let mut data = preset(data, ("Kick Ducks Bass", "Bass"), &[]);
                data.side_chain = Some("Kick".into());
                let heard = data.values.clone();
                play(panels, data, &heard, (&bass, Some(&kick)), 2.58, cx);
            }),
            ..PLAIN
        },
    ),
    (
        "effect-gate-pulled",
        FamilyCapture {
            prepare: Some(|panels, data, cx| {
                play_snare(panels, data, &[(THRESHOLD, -32.)], cx);
            }),
            input: Some(hold_threshold),
            ..PLAIN
        },
    ),
    (
        "effect-gate-presets",
        FamilyCapture {
            input: Some(|panels, w, cx| {
                panels.update(cx, |panels, cx| panels.search(w, cx));
            }),
            ..SNARE
        },
    ),
    (
        "effect-gate-rest",
        FamilyCapture {
            prepare: Some(|panels, data, cx| {
                let data = snare_preset(data, &[]);
                let slot = data.slot;
                let heard = data.values.clone();
                let mut bench = play(panels, data, &heard, (&snare, None), 3.12, cx);
                bench.stand(9_600, &|_| [0.; 2]);
                bench.tell(|news| panels.hear(slot, news, cx));
            }),
            ..PLAIN
        },
    ),
    (
        "effect-gate-live",
        FamilyCapture {
            prepare: Some(|panels, data, cx| {
                let data = snare_preset(data, &[(THRESHOLD, -32.)]);
                let slot = data.slot;
                let heard = data.values.clone();
                let mut bench = play(panels, data, &heard, (&snare, None), 3.12, cx);
                bench.stand(9_600, &|_| [0.; 2]);
                bench.tell(|news| panels.hear(slot, news, cx));
                // Wait for the attack to pass out of the number's first reading.
                for _ in 0..2 {
                    bench.stand(4_800, &guitars);
                    bench.tell(|news| panels.hear(slot, news, cx));
                }
            }),
            ..PLAIN
        },
    ),
    (
        "effect-gate-fresh",
        FamilyCapture {
            prepare: Some(|panels, data, cx| {
                let slot = data.slot;
                let bench = Bench::new(Effect::Gate, &data.values);
                panels.set_data(vec![data], cx);
                bench.tell(|news| panels.hear(slot, news, cx));
            }),
            ..PLAIN
        },
    ),
    (
        "effect-gate-listen",
        FamilyCapture {
            prepare: Some(|panels, data, cx| play_snare(panels, data, &[(LISTEN, 1.)], cx)),
            ..PLAIN
        },
    ),
    (
        "effect-gate-curve",
        FamilyCapture {
            prepare: Some(|panels, mut data, cx| {
                data.automated = [THRESHOLD].into();
                let data = snare_preset(data, &[]);
                let heard = with(&data.values, &[(THRESHOLD, -32.)]);
                play(panels, data, &heard, (&snare, None), 3.12, cx);
            }),
            ..PLAIN
        },
    ),
    (
        "effect-gate-deep",
        FamilyCapture {
            prepare: Some(|panels, data, cx| {
                play_snare(panels, data, &[(THRESHOLD, -58.), (HYSTERESIS, 12.)], cx);
            }),
            ..PLAIN
        },
    ),
    (
        "effect-gate-even",
        FamilyCapture {
            prepare: Some(|panels, data, cx| play_snare(panels, data, &[(HYSTERESIS, 0.)], cx)),
            ..PLAIN
        },
    ),
    (
        "effect-gate-hands",
        FamilyCapture {
            family: &HANDS,
            ..SNARE
        },
    ),
];

const HANDS: Family = Family {
    notes: |shown| {
        let mut notes = notes(shown);
        for knob in Effect::Gate.parameters() {
            notes.entry(knob.id).or_default().hand = Some("Anna".into());
        }
        notes
    },
    ..GATE
};

fn snare_preset(data: PanelData, changes: &[(u16, f64)]) -> PanelData {
    let changes = [&[(HYSTERESIS, 6.)], changes].concat();
    preset(data, ("Snare", t!("Snare")), &changes)
}

fn play_snare(
    panels: &mut Panels,
    data: PanelData,
    changes: &[(u16, f64)],
    cx: &mut Context<Panels>,
) {
    let data = snare_preset(data, changes);
    let heard = data.values.clone();
    play(panels, data, &heard, (&snare, None), 3.12, cx);
}

/// Two bars, then part of the first bar over again.
fn play(
    panels: &mut Panels,
    data: PanelData,
    heard: &Values,
    sounds: (&Sound, Option<&Sound>),
    to: f64,
    cx: &mut Context<Panels>,
) -> Bench {
    let slot = data.slot;
    let mut bench = Bench::new(Effect::Gate, heard);
    panels.set_data(vec![data], cx);
    bench.show(8., sounds, slot, panels, cx);
    bench.at = 0;
    bench.show(to, sounds, slot, panels, cx);
    bench
}

fn hold_threshold(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    let at = |panel: &Panel, w: &Window, cx: &App| {
        let (x, y, ..) = panel.layout(w).expect("the layout").stage();
        let values = panel.parameters.read(cx).values();
        let [threshold, ..] = grip_places(values, panel.scale(SEEN, cx), false);
        place(x, y) + threshold
    };
    bench::press(panels, at, w, cx);
}
