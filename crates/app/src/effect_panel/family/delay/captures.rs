//! The window of the Delay for `--capture`.

use super::*;
use crate::effect_panel::capture::{FamilyCapture, Input, open_list};
use crate::effect_panel::dynamics::bench::{Bench, drums};
use gpui::{MouseMoveEvent, PlatformInput};

const DEVICE: Face = Face::Fx(Effect::Delay);
const PLAIN: FamilyCapture = FamilyCapture::new(DEVICE, LAYOUT, &DELAY);
const LEAD: FamilyCapture = FamilyCapture {
    prepare: Some(lead),
    ..PLAIN
};

/// Each with a preset of ours, or as a new Delay is.
pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    (
        "effect-delay-new",
        preset(|panels, data, cx| load(panels, data, "", &[], cx)),
    ),
    ("effect-delay", LEAD),
    (
        "effect-delay-ping-pong",
        preset(|panels, data, cx| load(panels, data, "Drum Ping", &[], cx)),
    ),
    (
        "effect-delay-width",
        preset(|panels, data, cx| load(panels, data, "Drum Ping", &[(WIDTH, 50.)], cx)),
    ),
    (
        "effect-delay-dual",
        preset(|panels, data, cx| load(panels, data, "Guitar Dual", &[], cx)),
    ),
    (
        "effect-delay-ambient",
        preset(|panels, data, cx| load(panels, data, "Guitar Ambient", &[], cx)),
    ),
    (
        "effect-delay-cloud",
        preset(|panels, data, cx| load(panels, data, "Pad Cloud", &[], cx)),
    ),
    (
        "effect-delay-silent",
        preset(|panels, data, cx| load(panels, data, "", &[(WET, 0.), (FEEDBACK, 0.)], cx)),
    ),
    (
        "effect-delay-notes",
        after(|panels, w, cx| open_list(panels, NOTE, w, cx)),
    ),
    (
        "effect-delay-presets",
        FamilyCapture {
            browse: true,
            ..LEAD
        },
    ),
    ("effect-delay-pulled", after(pull)),
    ("effect-delay-sounding", preset(sounding)),
    ("effect-delay-held", preset(held)),
    (
        "effect-delay-others",
        FamilyCapture {
            family: &OTHERS,
            ..LEAD
        },
    ),
    ("effect-delay-off", preset(off)),
    ("effect-delay-bus", preset(bus)),
    ("effect-delay-widest", preset(widest)),
];

/// Anna pulls Feedback, and Ben has turned two others.
pub(super) const OTHERS: Family = Family {
    notes: |shown| {
        let mut notes = notes(shown);
        for (id, name) in [(FEEDBACK, "Anna"), (HIGH_CUT, "Ben"), (WIDTH, "Ben")] {
            notes.entry(id).or_default().hand = Some(name.into());
        }
        notes
    },
    ..DELAY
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
        ..LEAD
    }
}

fn lead(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    load(panels, data, "Lead Dotted", &[], cx);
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
    let slot = data.slot;
    panels.set_data(vec![data], cx);
    panels.hear(slot, &News::quiet(&BTreeMap::new()), cx);
}

fn off(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    data.bypassed = true;
    lead(panels, data, cx);
}

/// For one picture of thirty in a second.
const PICTURE: usize = 1600;

/// Drums play into it, and the echoes step back behind them.
fn sounding(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    load(panels, data, "Lead Dotted", &[(DUCKING, 9.)], cx);
    let mut bench = listen(panels, slot, cx);
    // The last hit is a tenth of a second old.
    play(panels, slot, &mut bench, 153, drums, cx);
}

/// Somebody presses Freeze, and then only the loop sounds.
fn held(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let slot = data.slot;
    load(panels, data, "Lead Dotted", &[], cx);
    let mut bench = listen(panels, slot, cx);
    play(panels, slot, &mut bench, 60, drums, cx);
    bench.controls.set(FREEZE, 1.);
    panels.set_values(slot, &[(FREEZE, 1.)].into(), cx);
    play(panels, slot, &mut bench, 37, |_| [0.; 2], cx);
}

fn listen(panels: &Panels, slot: u128, cx: &App) -> Bench {
    let panel = panels.get(slot).expect("the window").panel.read(cx);
    Bench::new(Effect::Delay, panel.parameters.read(cx).values())
}

fn play(
    panels: &mut Panels,
    slot: u128,
    bench: &mut Bench,
    pictures: usize,
    sound: impl Fn(i64) -> [f32; 2] + Copy + 'static,
    cx: &mut App,
) {
    for _ in 0..pictures {
        bench.play(PICTURE, &sound, None);
        bench.tell(|news| panels.hear(slot, news, cx));
    }
}

/// The widest text in each field, to see that it has room.
fn widest(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let own = [
        (SYNC, 1.),
        (NOTE, 9.),
        (DUAL, 1.),
        (RIGHT_NOTE, 12.),
        (FEEDBACK, 108.8),
        (OFFSET, -38.8),
        (LOW_CUT, 888.8),
        (HIGH_CUT, 12_880.),
        (MODULATION, 100.),
        (RATE, 7.88),
        (TIME_CHANGE, 1.),
        (DRIVE, 18.8),
        (DIFFUSION, 100.),
        (INPUT, 100.),
        (DRY, 100.),
        (WET, 88.8),
        (WIDTH, 88.8),
        (DUCKING, 18.8),
        (DUCKING_RELEASE, 888.),
    ];
    load(panels, data, "Guitar Ambient", &own, cx);
}

/// On a strip that only gets sends, where the song asks for no Dry.
fn bus(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    data.fitted = vec![(DRY, Some(0.)), (WET, Some(100.))];
    load(panels, data, "Vocal Quarter", &[(DRY, 0.), (WET, 100.)], cx);
}

/// A hand has Feedback and pulls it up, and the echoes do not end on the stage any more.
fn pull(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    let at = {
        let floating = panels.read(cx).get(1).expect("the window");
        let panel = floating.panel.read(cx);
        let layout = panel.layout(w).expect("its layout");
        let (_, live) = panel.family.as_ref().expect("a family window");
        let own: &Delay = panel.own(cx);
        let places = grips::places(&own.scene(&live.read(cx).shown()));
        let place = places.iter().find(|place| place.id == FEEDBACK);
        let (left, top, ..) = layout.stage();
        let stage = floating.origin.expect("the window has been placed") + point(px(left), px(top));
        stage + place.expect("its grip").at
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
            position: at + point(px(0.), px(-32.)),
            pressed_button: Some(MouseButton::Left),
            ..MouseMoveEvent::default()
        }),
        cx,
    );
}
