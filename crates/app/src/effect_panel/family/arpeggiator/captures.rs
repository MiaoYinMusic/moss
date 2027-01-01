//! The window of the Arpeggiator for `--capture`.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare, open_list, parameters};
use gpui::{Keystroke, MouseMoveEvent, PlatformInput};
use midi::bench::{Bench, held};

const DEVICE: Face = Face::Midi(MidiEffect::Arpeggiator);
const PLAIN: FamilyCapture = FamilyCapture {
    prepare: Some(rubber_line),
    ..FamilyCapture::new(DEVICE, LAYOUT, &ARPEGGIATOR)
};

/// Each with a preset of ours, or as a new Arpeggiator is.
pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-arpeggiator", PLAIN),
    (
        "effect-arpeggiator-new",
        preset(|panels, data, cx| {
            show(panels, data, "", &[], cx);
        }),
    ),
    (
        "effect-arpeggiator-32",
        preset(|panels, data, cx| {
            show(panels, data, "Rubber Line", &long(), cx);
        }),
    ),
    (
        "effect-arpeggiator-step",
        preset(|p, data, cx| in_lane(p, data, 0, cx)),
    ),
    (
        "effect-arpeggiator-length",
        preset(|p, data, cx| in_lane(p, data, 2, cx)),
    ),
    (
        "effect-arpeggiator-pitch",
        preset(|p, data, cx| in_lane(p, data, 3, cx)),
    ),
    (
        "effect-arpeggiator-hits",
        preset(|p, data, cx| in_lane(p, data, 4, cx)),
    ),
    (
        "effect-arpeggiator-chance",
        preset(|p, data, cx| in_lane(p, data, 5, cx)),
    ),
    (
        "effect-arpeggiator-long-name",
        preset(|panels, data, cx| {
            show(panels, data, "Left Hand, Right Hand", &[], cx);
        }),
    ),
    (
        "effect-arpeggiator-rests",
        preset(|panels, data, cx| {
            show(panels, data, "", &rhythm(&".".repeat(16)), cx);
        }),
    ),
    (
        "effect-arpeggiator-order",
        FamilyCapture {
            input: Some(|panels, w, cx| open_list(panels, ORDER, w, cx)),
            ..PLAIN
        },
    ),
    (
        "effect-arpeggiator-presets",
        FamilyCapture {
            browse: true,
            ..PLAIN
        },
    ),
    (
        "effect-arpeggiator-off",
        preset(|panels, mut data, cx| {
            data.bypassed = true;
            rubber_line(panels, data, cx);
        }),
    ),
    (
        "effect-arpeggiator-others",
        FamilyCapture {
            family: &OTHERS,
            ..PLAIN
        },
    ),
    ("effect-arpeggiator-widest", preset(widest)),
    ("effect-arpeggiator-playing", preset(playing)),
    (
        "effect-arpeggiator-pulled",
        FamilyCapture {
            input: Some(|panels, w, cx| {
                let stroke = [(3, 65), (4, 116), (5, 165), (6, 138)];
                let places = stroke
                    .map(|(column, value)| (middle(column), height_of(StepLane::Velocity, value)));
                pull(panels, &places, w, cx);
            }),
            ..PLAIN
        },
    ),
    (
        "effect-arpeggiator-bracket",
        FamilyCapture {
            input: Some(|panels, w, cx| {
                let end = |steps: f32| (LEFT + steps * 46., RULER);
                pull(panels, &[end(16.), end(13.)], w, cx);
            }),
            ..PLAIN
        },
    ),
    (
        "effect-arpeggiator-keys",
        FamilyCapture {
            input: Some(|panels, w, cx| {
                let focus = parameters(panels, cx)
                    .read(cx)
                    .stop_focus(pattern::PATTERN, cx);
                w.draw(cx).clear(cx);
                focus.focus(w, cx);
                for _ in 0..4 {
                    w.draw(cx).clear(cx);
                    w.dispatch_keystroke(Keystroke::parse("right").expect("a key"), cx);
                }
            }),
            ..PLAIN
        },
    ),
    (
        "effect-arpeggiator-menu",
        FamilyCapture {
            input: Some(|panels, w, cx| {
                w.draw(cx).clear(cx);
                let panel = panels.read(cx).get(1).expect("the window").panel.clone();
                panel.update(cx, |panel, cx| panel.open_menu_of("cell-2", cx));
            }),
            ..PLAIN
        },
    ),
];

/// Anna pulls the end of the lane, and Ben has turned some others.
const OTHERS: Family = Family {
    notes: |shown| {
        let mut notes = notes(shown);
        let ben = [ORDER, LATCH, STEPS, RATE, RESTART, SEED].map(|id| (id, "Ben"));
        for (id, name) in ben
            .into_iter()
            .chain([(VELOCITY_STEPS, "Anna"), (SWING, "Anna")])
        {
            notes.entry(id).or_default().hand = Some(name.into());
        }
        notes
    },
    ..ARPEGGIATOR
};

const fn preset(prepare: Prepare) -> FamilyCapture {
    FamilyCapture {
        prepare: Some(prepare),
        ..PLAIN
    }
}

fn rubber_line(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    show(panels, data, "Rubber Line", &[], cx);
}

/// A preset of ours with these numbers over it. Gives what plays it.
fn show(
    panels: &mut Panels,
    mut data: PanelData,
    name: &str,
    own: &[(u16, f64)],
    cx: &mut Context<Panels>,
) -> Bench {
    if let Some(preset) = DEVICE.presets().iter().find(|preset| preset.name == name) {
        data.sound = preset.to_sound().expect("one of ours");
        data.values = data.sound.knobs.clone();
    }
    data.track = t!("Lead").into();
    data.values.extend(own.iter().copied());
    let all: Vec<_> = data
        .values
        .iter()
        .map(|(id, value)| (*id, *value))
        .collect();
    let bench = Bench::new(MidiEffect::Arpeggiator, &all);
    data.values.clone_from(&bench.values);
    let slot = data.slot;
    panels.set_data(vec![data], cx);
    panels.hear(slot, &bench.news(), cx);
    bench
}

/// 32 steps with something in each lane, as in the design.
fn long() -> Vec<(u16, f64)> {
    let accents = [
        118, 74, 68, 96, 82, 64, 87, 103, 110, 65, 78, 91, 113, 72, 83, 61,
    ];
    let velocity = |n: i32| {
        let again = if n % 4 == 0 { -8 } else { 7 };
        accents[n as usize % 16] + if n >= 16 { again } else { 0 }
    };
    let length = |n| match (n % 8, n % 4) {
        (0, _) => 148,
        (_, 3) => 74,
        _ => 100,
    };
    let pitch = |n| match n {
        0 | 16 => -12,
        6 | 13 | 21 | 29 => 12,
        _ => 0,
    };
    let hits = |n| match n {
        6 | 19 | 27 => 2,
        14 => 3,
        31 => 4,
        _ => 1,
    };
    let chance = |n| match n {
        2 => 72,
        9 => 64,
        14 => 88,
        18 => 70,
        23 => 85,
        29 => 58,
        _ => 100,
    };
    let lanes: [(StepLane, &dyn Fn(i32) -> i32); 5] = [
        (StepLane::Velocity, &velocity),
        (StepLane::Length, &length),
        (StepLane::Pitch, &pitch),
        (StepLane::Hits, &hits),
        (StepLane::Chance, &chance),
    ];
    let mut own = rhythm("L.xx-.xHxx.xC.x.L.xx.x-H.xCx.xHx");
    for (lane, value) in lanes {
        own.extend(drawn(lane, &(0..32).map(value).collect::<Vec<_>>()));
    }
    own.extend([
        (STEPS, 32.),
        (VELOCITY_STEPS, 0.),
        (PITCH_STEPS, 0.),
        (SWING, 58.),
        (RESTART, 1.),
        (LENGTH, 68.),
    ]);
    own
}

fn in_lane(panels: &mut Panels, data: PanelData, lane: usize, cx: &mut Context<Panels>) {
    let slot = data.slot;
    let bench = show(panels, data, "Rubber Line", &[], cx);
    open_lane(panels, slot, StepLane::ALL[lane], cx);
    panels.hear(slot, &bench.news(), cx);
}

fn open_lane(panels: &Panels, slot: u128, lane: StepLane, cx: &mut Context<Panels>) {
    let panel = panels.get(slot).expect("the window").panel.clone();
    panel.update(cx, |panel, cx| {
        let place = Place { lane, column: 0 };
        panel.show(place.open(panel.open), cx);
    });
}

/// In the middle of the fifth step, as in the design.
fn playing(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    let mut bench = show(panels, data, "Rubber Line", &[], cx);
    let keys = example().into_iter().enumerate();
    // One after the other, because the order of the strikes counts.
    let keys = keys.map(|(n, down)| held(down.key, n as f64 * 0.005, 64.));
    bench.notes = keys.collect();
    for n in 1..8 {
        bench.play_to(f64::from(n) * 0.125 + 0.15);
        panels.hear(slot, &bench.news(), cx);
    }
}

/// In the middle of a column, with 16 of them.
fn middle(column: usize) -> f32 {
    LEFT + (column as f32 + 0.5) * (RIGHT - LEFT) / 16.
}

/// Takes hold at the first of these places of the layout and goes on to the last one. The steps
/// that are drawn on the way are heard, as in a song.
fn pull(panels: &Entity<Panels>, places: &[(f32, f32)], w: &mut Window, cx: &mut App) {
    let knobs = (parameters(panels, cx).read(cx).values().clone().into_iter()).collect::<Vec<_>>();
    let mut bench = Bench::new(MidiEffect::Arpeggiator, &knobs);
    let panel = panels.read(cx).get(1).expect("the window").panel.clone();
    let lanes = pattern::with_heard(panel.read(cx), cx, |heard| heard.0.clone());
    bench.values.extend(lanes);
    cx.subscribe(panels, move |panels, event, cx| {
        if let PanelEvent::Draw { steps, .. } = event {
            let drawn = steps.values.iter();
            (bench.values).extend(drawn.map(|(n, value)| (steps.lane.id(*n), f64::from(*value))));
            panels.update(cx, |panels, cx| panels.hear(1, &bench.news(), cx));
        }
    })
    .detach();
    w.draw(cx).clear(cx);
    let origin = panels.read(cx).get(1).expect("the window").origin;
    let origin = origin.expect("it has been placed");
    for (n, (x, y)) in places.iter().enumerate() {
        let position = origin + point(px(*x), px(*y));
        let event = if n == 0 {
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..MouseDownEvent::default()
            })
        } else {
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: Some(MouseButton::Left),
                ..MouseMoveEvent::default()
            })
        };
        w.dispatch_event(event, cx);
        w.refresh();
        w.draw(cx).clear(cx);
    }
}

/// The widest text in each field, to see that it has room.
fn widest(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    let wide = [
        (ORDER, 2.),
        (RATE, 6.),
        (VARIATION, 1.),
        (RESTART, 4.),
        (CATCH, 119.),
        (SEED, 58888.),
        (PITCH_STEPS, 0.),
        (STEPS, 28.),
    ];
    let bench = show(panels, data, "Left Hand, Right Hand", &wide, cx);
    open_lane(panels, slot, StepLane::Pitch, cx);
    panels.hear(slot, &bench.news(), cx);
}
