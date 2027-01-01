//! The window of the Arpeggiator for `--capture`.

use super::bench::{Bench, drawn, rhythm};
use super::*;
use crate::effect_panel::capture::{FamilyCapture, Prepare, open_list};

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
        lane(|p, data, cx| in_lane(p, data, 0, cx)),
    ),
    (
        "effect-arpeggiator-length",
        lane(|p, data, cx| in_lane(p, data, 2, cx)),
    ),
    (
        "effect-arpeggiator-pitch",
        lane(|p, data, cx| in_lane(p, data, 3, cx)),
    ),
    (
        "effect-arpeggiator-hits",
        lane(|p, data, cx| in_lane(p, data, 4, cx)),
    ),
    (
        "effect-arpeggiator-chance",
        lane(|p, data, cx| in_lane(p, data, 5, cx)),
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

const fn lane(prepare: Prepare) -> FamilyCapture {
    preset(prepare)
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
    let bench = Bench::new(&all);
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
