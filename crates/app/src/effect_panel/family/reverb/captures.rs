//! The window of the Reverb for `--capture`.

use super::bench::{Bench, FRAMES, SONG, noise, silence};
use super::*;
use crate::effect_panel::capture::{FamilyCapture, Input, open_list, parameters};
use gpui::{MouseMoveEvent, PlatformInput};

const DEVICE: Face = Face::Fx(Effect::Reverb);
const PLAIN: FamilyCapture = FamilyCapture::new(DEVICE, LAYOUT, &REVERB);
const HALL: FamilyCapture = FamilyCapture {
    prepare: Some(hall),
    ..PLAIN
};

/// Each with a preset of ours, or as a new Reverb is.
pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    (
        "effect-reverb-new",
        preset(|panels, data, cx| load(panels, data, "", cx)),
    ),
    ("effect-reverb", HALL),
    (
        "effect-reverb-plate",
        preset(|panels, data, cx| load(panels, data, "Vocal Plate", cx)),
    ),
    (
        "effect-reverb-foil",
        preset(|panels, data, cx| load(panels, data, "Guitar Solo", cx)),
    ),
    (
        "effect-reverb-choir",
        preset(|panels, data, cx| load(panels, data, "Choir", cx)),
    ),
    (
        "effect-reverb-bloom",
        preset(|panels, data, cx| load(panels, data, "Synth Pad", cx)),
    ),
    (
        "effect-reverb-list",
        after(|panels, w, cx| open_list(panels, TYPE, w, cx)),
    ),
    (
        "effect-reverb-notes",
        FamilyCapture {
            input: Some(|panels, w, cx| open_list(panels, NOTE, w, cx)),
            ..preset(|panels, data, cx| load(panels, data, "Guitar Solo", cx))
        },
    ),
    (
        "effect-reverb-presets",
        FamilyCapture {
            browse: true,
            ..HALL
        },
    ),
    ("effect-reverb-pulled", after(pull)),
    ("effect-reverb-sounding", preset(sounding)),
    ("effect-reverb-held", preset(held)),
    (
        "effect-reverb-others",
        FamilyCapture {
            family: &OTHERS,
            ..HALL
        },
    ),
    ("effect-reverb-off", preset(off)),
    ("effect-reverb-bus", preset(bus)),
    ("effect-reverb-widest", preset(widest)),
];

/// Anna pulls the end of the lows, and Ben has turned two others.
const OTHERS: Family = Family {
    notes: |shown| {
        let mut notes = notes(shown);
        let anna = [LOW_DECAY, LOW_DECAY_HZ].map(|id| (id, "Anna"));
        let hands = anna
            .into_iter()
            .chain([SIZE, HIGH_CUT].map(|id| (id, "Ben")));
        for (id, name) in hands {
            notes.entry(id).or_default().hand = Some(name.into());
        }
        notes
    },
    ..REVERB
};

const fn preset(prepare: capture::Prepare) -> FamilyCapture {
    FamilyCapture {
        prepare: Some(prepare),
        ..PLAIN
    }
}

const fn after(input: Input) -> FamilyCapture {
    FamilyCapture {
        input: Some(input),
        ..HALL
    }
}

fn hall(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    load(panels, data, "Vocal Hall", cx);
}

fn load(panels: &mut Panels, mut data: PanelData, name: &str, cx: &mut Context<Panels>) {
    set_preset(&mut data, name);
    show(panels, data, cx);
}

fn set_preset(data: &mut PanelData, name: &str) {
    if let Some(preset) = DEVICE.presets().iter().find(|preset| preset.name == name) {
        data.sound = preset.to_sound().expect("one of ours");
        data.values = data.sound.knobs.clone();
    }
}

fn show(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    let heard = BTreeMap::new();
    panels.set_data(vec![data], cx);
    let news = News {
        song: SONG,
        ..News::quiet(&heard)
    };
    panels.hear(slot, &news, cx);
}

fn off(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    data.bypassed = true;
    hall(panels, data, cx);
}

/// A drum plays into it.
fn sounding(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    load(panels, data, "Vocal Hall", cx);
    let mut bench = listen(panels, slot, cx);
    bench.set(DUCKING, 9.);
    panels.set_values(slot, &bench.values, cx);
    // The last hit is a quarter of a second old.
    drum(panels, slot, &mut bench, 68, cx);
}

/// Somebody presses Freeze under a wide sound.
fn held(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    load(panels, data, "Vocal Hall", cx);
    let mut bench = listen(panels, slot, cx);
    for n in 0..30 {
        bench.play(|i| 0.9 * noise(n * FRAMES + i));
        panels.hear(slot, &bench.news(), cx);
    }
    bench.set(FREEZE, 1.);
    panels.set_values(slot, &bench.values, cx);
    for _ in 0..30 {
        bench.play(silence);
        panels.hear(slot, &bench.news(), cx);
    }
}

fn listen(panels: &Panels, slot: u128, cx: &App) -> Bench {
    let panel = panels.get(slot).expect("the window").panel.read(cx);
    Bench::new(panel.parameters.read(cx).values().clone())
}

/// Two hits in each second, for so many pictures.
fn drum(panels: &mut Panels, slot: u128, bench: &mut Bench, pictures: usize, cx: &mut App) {
    for n in 0..pictures {
        let fades = |i: usize| (-((n % 15 * FRAMES + i) as f32) / 1500.).exp();
        bench.play(|i| 0.8 * fades(i) * noise(n * FRAMES + i));
        panels.hear(slot, &bench.news(), cx);
    }
}

/// The widest text in each field, to see that it has room.
fn widest(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    set_preset(&mut data, "Drum Ambience");
    data.values.extend([
        (TYPE, 3.),
        (DECAY, 18.8),
        (LOW_DECAY, 180.),
        (LOW_DECAY_HZ, 888.8),
        (DAMPING, 0.),
        (DAMPING_HZ, 12_880.),
        (LOW_CUT, 888.8),
        (HIGH_CUT, 12_880.),
        (DIFFUSION, 100.),
        (MODULATION, 100.),
        (WIDTH, 100.),
        (SHIMMER, 100.),
        (SYNC, 1.),
        (NOTE, 9.),
        (DUCKING, 18.8),
        (DUCKING_RELEASE, 888.),
    ]);
    show(panels, data, cx);
}

/// On a strip that only gets sends, where the song asks for no Dry.
fn bus(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    let fitted = [(DRY, 0.), (WET, 100.)];
    data.values.extend(fitted);
    data.sound.knobs.extend(fitted);
    data.fitted = fitted.map(|(id, value)| (id, Some(value))).to_vec();
    show(panels, data, cx);
}

/// A hand has the end of the lows and pulls it out and up.
fn pull(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    let at = {
        let params = parameters(panels, cx);
        let floating = panels.read(cx).get(1).expect("the window");
        let panel = floating.panel.read(cx);
        let layout = panel.layout(w).expect("its layout");
        let (_, live) = panel.family.as_ref().expect("a family window");
        let shown = live.read(cx).shown();
        let numbers = Numbers::of(params.read(cx).values(), shown.song);
        let room = Room::new(numbers);
        let [low, ..] = room.corners;
        let (x, y) = room.end(low, f64::from(shown.scale(ROOM)));
        let (left, top, ..) = layout.stage();
        floating.origin.expect("the window has been placed") + point(px(left + x), px(top + y))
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
            position: at + point(px(70.), px(-14.)),
            pressed_button: Some(MouseButton::Left),
            ..MouseMoveEvent::default()
        }),
        cx,
    );
}
