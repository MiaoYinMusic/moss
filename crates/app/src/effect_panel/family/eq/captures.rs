//! The window of the EQ for `--capture`.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Input, Prepare, open_list};
use crate::effect_panel::dynamics::bench::{Bench, RATE};
use gpui::{MouseMoveEvent, MouseUpEvent, PlatformInput};
use std::f64::consts::TAU;

const DEVICE: Face = Face::Fx(Effect::Eq);
const PLAIN: FamilyCapture = FamilyCapture::new(DEVICE, LAYOUT, &EQ);
const VOCALS: FamilyCapture = preset(|panels, data, cx| vocals(panels, data, &[], cx));
const BEFORE_PULL: FamilyCapture = preset(pull_before);
const PULL_FROM: (f64, f64) = (240., -11.);
const PULL_TO: (f64, f64) = (300., -8.);

/// Band 5 takes down what is sharp in a voice.
const SHARP: [(u16, f64); 4] = [(501, 3200.), (503, 2.), (508, -6.), (509, -33.)];

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-eq", VOCALS),
    (
        "effect-eq-fresh",
        preset(|panels, data, cx| load(panels, data, "", &[], cx)),
    ),
    (
        "effect-eq-sounding",
        preset(|panels, data, cx| {
            let slot = data.slot;
            load(panels, data, "Vocal Clear", &SHARP, cx);
            sing(panels, slot, true, cx);
        }),
    ),
    (
        "effect-eq-low-cut",
        preset(|panels, data, cx| {
            let slot = data.slot;
            vocals(panels, data, &[], cx);
            choose(panels, slot, 1, cx);
        }),
    ),
    ("effect-eq-pull-before", BEFORE_PULL),
    (
        "effect-eq-pulled",
        FamilyCapture {
            input: Some(|panels, w, cx| {
                pull(panels, w, cx);
            }),
            ..BEFORE_PULL
        },
    ),
    (
        "effect-eq-pull-after",
        FamilyCapture {
            input: Some(pull_after),
            ..BEFORE_PULL
        },
    ),
    ("effect-eq-solo", preset(solo)),
    (
        "effect-eq-notch",
        preset(|panels, data, cx| vocals(panels, data, &[(505, 5.), (503, 10.)], cx)),
    ),
    (
        "effect-eq-sides",
        preset(|panels, data, cx| {
            let own = [(307, 3.), (302, -7.), (607, 4.), (602, 5.), (1, 1.)];
            vocals(panels, data, &own, cx);
        }),
    ),
    (
        "effect-eq-crowd",
        preset(|panels, data, cx| {
            let same = BANDS.map(|band| [(band.frequency, 1000.), (band.on, 1.)]);
            load(panels, data, "", same.as_flattened(), cx);
        }),
    ),
    (
        "effect-eq-types",
        after(|panels, w, cx| open_list(panels, 505, w, cx)),
    ),
    (
        "effect-eq-presets",
        FamilyCapture {
            browse: true,
            ..VOCALS
        },
    ),
    (
        "effect-eq-hands",
        FamilyCapture {
            family: &OTHERS,
            ..VOCALS
        },
    ),
    (
        "effect-eq-off",
        preset(|panels, mut data, cx| {
            data.bypassed = true;
            vocals(panels, data, &[], cx);
        }),
    ),
    ("effect-eq-widest", preset(widest)),
];

/// Anna and Ben each have some of the numbers.
const OTHERS: Family = Family {
    notes: |shown| {
        let mut notes = notes(shown);
        for (id, name) in [(501, "Anna"), (505, "Ben"), (509, "Ben"), (302, "Anna")] {
            notes.entry(id).or_default().hand = Some(name.into());
        }
        notes
    },
    ..EQ
};

const fn preset(prepare: Prepare) -> FamilyCapture {
    FamilyCapture {
        prepare: Some(prepare),
        ..PLAIN
    }
}

const fn after(input: Input) -> FamilyCapture {
    FamilyCapture {
        input: Some(input),
        ..VOCALS
    }
}

fn load(
    panels: &mut Panels,
    mut data: PanelData,
    name: &str,
    own: &[(u16, f64)],
    cx: &mut Context<Panels>,
) {
    if let Some(preset) = DEVICE.presets().iter().find(|preset| preset.name == name) {
        data.sound = preset.to_sound().expect("one of ours");
        data.values = data.sound.knobs.clone();
    }
    data.values.extend(own.iter().copied());
    data.sound.knobs = data.values.clone();
    let slot = data.slot;
    panels.set_data(vec![data], cx);
    panels.hear(slot, &News::quiet(&BTreeMap::new()), cx);
}

/// Somebody has sung through it, and the song stands.
fn vocals(panels: &mut Panels, data: PanelData, own: &[(u16, f64)], cx: &mut Context<Panels>) {
    let slot = data.slot;
    load(panels, data, "Vocal Clear", &[&SHARP, own].concat(), cx);
    sing(panels, slot, false, cx);
}

fn choose(panels: &Panels, slot: u128, band: u128, cx: &mut App) {
    let panel = panels.get(slot).expect("the window").panel.clone();
    panel.update(cx, |panel, cx| {
        let chosen = Some(band);
        panel.show(
            Open {
                chosen,
                ..panel.open
            },
            cx,
        );
    });
}

fn pull_before(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    // Band 5 takes the place of the low bell in the reference picture.
    let own = [
        (301, 3200.),
        (302, 0.),
        (303, 2.),
        (308, -6.),
        (309, -33.),
        (501, PULL_FROM.0),
        (502, PULL_FROM.1),
        (503, 1.2),
        (508, 0.),
        (509, -24.),
        (510, 10.),
        (511, 120.),
    ];
    load(panels, data, "Vocal Clear", &own, cx);
    choose(panels, slot, 5, cx);
    sing(panels, slot, true, cx);
}

fn pull(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) -> Pos {
    let (at, to) = {
        let floating = panels.read(cx).get(1).expect("the window");
        let panel = floating.panel.read(cx);
        let (left, top, ..) = panel.layout(w).expect("its layout").stage();
        let (_, live) = panel.family.as_ref().expect("a family window");
        let shown = live.read(cx).shown();
        let eq = panel.own::<Eq>(cx);
        let band = index(chosen(panel.open));
        let plot = live::plot(&shown);
        let (x, y) = eq.places(&shown, &eq.set(&shown), plot, band).points[band];
        let at = floating.origin.expect("the window has been placed")
            + point(px(left + x as f32), px(top + y as f32));
        let dx = plot::x(PULL_TO.0) - plot::x(PULL_FROM.0);
        let dy = plot.y(PULL_TO.1) - plot.y(PULL_FROM.1);
        (at, at + point(px(dx as f32), px(dy as f32)))
    };
    w.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            click_count: 1,
            ..MouseDownEvent::default()
        }),
        cx,
    );
    w.refresh();
    w.draw(cx).clear(cx);
    w.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position: to,
            pressed_button: Some(MouseButton::Left),
            ..MouseMoveEvent::default()
        }),
        cx,
    );
    to
}

fn pull_after(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    let to = pull(panels, w, cx);
    w.refresh();
    w.draw(cx).clear(cx);
    w.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            position: to,
            button: MouseButton::Left,
            click_count: 1,
            ..MouseUpEvent::default()
        }),
        cx,
    );
}

fn solo(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    load(panels, data, "Vocal Clear", &SHARP, cx);
    choose(panels, slot, 5, cx);
    let panel = panels.get(slot).expect("the window").panel.clone();
    panel.update(cx, |panel, cx| {
        panel.solo = true;
        cx.notify();
    });
    sing(panels, slot, true, cx);
}

fn sing(panels: &mut Panels, slot: u128, goes_on: bool, cx: &mut App) {
    let panel = panels.get(slot).expect("the window").panel.read(cx);
    let mut bench = Bench::new(Effect::Eq, panel.parameters.read(cx).values());
    let quarters = if alone(panel, cx).is_some() {
        bench.controls.listen(Some(index(chosen(panel.open))));
        1. // The listen request lasts one second.
    } else {
        3.2
    };
    bench.show(quarters, (&voice, None), slot, panels, cx);
    if !goes_on {
        for _ in 0..8 {
            bench.stand(1600, &|_| [0.; 2]);
            bench.tell(|news| panels.hear(slot, news, cx));
        }
    }
}

/// A note with its overtones, louder where a mouth makes them so, and breath.
fn voice(frame: i64) -> [f32; 2] {
    const MOUTH: [(f64, f64, f64); 4] = [
        (300., 200., -14.),
        (900., 250., -24.),
        (2900., 500., -28.),
        (7000., 1500., -36.),
    ];
    let time = frame as f64 / RATE;
    let pitch = 200. + 2. * (TAU * 5.5 * time).sin() / (TAU * 5.5);
    let partials = (1..=40).map(|n| {
        let hertz = f64::from(n) * 200.;
        let gains = MOUTH.iter().map(|(at, wide, level)| {
            10_f64.powf(level / 20.) / (1. + ((hertz - at) / wide).powi(2))
        });
        let phase = TAU * f64::from(n) * (200. * time + (pitch - 200.));
        gains.sum::<f64>() * phase.sin()
    });
    let hiss = (frame.wrapping_mul(0x5851_f42d_4c95_7f2d) >> 32) as f64 / f64::from(i32::MAX);
    let sound = (partials.sum::<f64>() + 0.004 * hiss) as f32;
    [sound; 2]
}

/// The widest text in each field, to see that it has room.
fn widest(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    let own = [
        (0, -12.35),
        (1, 1.),
        (2, 188.8),
        (501, 12_880.),
        (502, -12.88),
        (503, 88.88),
        (508, -12.88),
        (509, -28.88),
        (510, 188.8),
        (511, 1888.),
        (505, 2.),
        (507, 4.),
    ];
    data.side_chain = Some("Kick".into());
    vocals(panels, data, &own, cx);
}
