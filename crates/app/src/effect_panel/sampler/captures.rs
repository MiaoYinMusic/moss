//! The pictures of `--capture`.

use super::controls::{
    AFTER, CROSSFADE, END, GAIN, KEYS_HIGH, LOOP, LOOP_END, LOOP_START, REVERSE,
};
use super::cuts::{BORDER, FIRST_KEY};
use super::ends::across;
use super::example::{one_break, one_hit, open, samples, second, slices};
use super::heard::playing;
use super::*;
use crate::effect_panel::SamplePreview;
use crate::effect_panel::capture::{FamilyCapture, Prepare};
use gpui::{MouseMoveEvent, MouseUpEvent, PlatformInput};
use moss_project_model::SlotId;
use moss_project_session::{FileState, Instrument};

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

const SLICED: FamilyCapture = large(|panels, data, cx| tight_break(panels, data, 3, 0, cx));
const PLAYS: FamilyCapture = large(|panels, data, cx| {
    slow_pad(panels, data, second(None), cx);
    hear(panels, &[(2, 88_000, 0.9), (2, 41_000, 0.45)], cx);
});
const SLICE_PLAYS: FamilyCapture = large(|panels, data, cx| {
    tight_break(panels, data, 3, 0, cx);
    hear(panels, &[(3, 42_000, 0.8)], cx);
});
const CLOSER: FamilyCapture = large(|panels, data, cx| {
    slow_pad(panels, data, second(None), cx);
    look_at(panels, 158_000., 5., cx);
});

/// The loop of the slow pad, before somebody pulls its end, with it in the hand, and afterwards.
const BEFORE: FamilyCapture = PLAIN;
const IN_THE_HAND: FamilyCapture = FamilyCapture {
    input: Some(|panels, w, cx| pull_the_loop(panels, false, w, cx)),
    ..PLAIN
};
const LET_GO: FamilyCapture = FamilyCapture {
    input: Some(|panels, w, cx| pull_the_loop(panels, true, w, cx)),
    ..PLAIN
};

const MODULATION_PAGE: Open = Open {
    page: MODULATION,
    part: None,
    chosen: Some(2),
};

const fn modulation_page(prepare: Prepare) -> FamilyCapture {
    FamilyCapture {
        layout: LARGE_PAGE,
        ..large(prepare)
    }
}

const fn small_modulation(capture: FamilyCapture) -> FamilyCapture {
    FamilyCapture {
        layout: LOW_PAGE,
        ..capture
    }
}

const MODS: FamilyCapture = modulation_page(|panels, data, cx| {
    choir(panels, data, MODULATION_PAGE, &[], cx);
});
const MODS_PLAYING: FamilyCapture = modulation_page(|panels, data, cx| {
    choir(panels, data, MODULATION_PAGE, &[], cx);
    play_modulation(panels, cx);
});

const MAP: FamilyCapture = on_the_map(map_piano);
const MAP_KIT: FamilyCapture = on_the_map(|panels, mut data, cx| {
    example::kit(&mut data);
    show(panels, data, "Whole Hits", example::mapped(7), cx);
});

const MAP_TURNS: FamilyCapture = on_the_map(|panels, mut data, cx| {
    example::many_turns(&mut data);
    show(panels, data, "Velocity Piano", example::mapped(21), cx);
    hear(panels, &[(20, 8000, 0.75)], cx);
});

const fn on_the_map(prepare: Prepare) -> FamilyCapture {
    FamilyCapture {
        prepare: Some(prepare),
        ..FamilyCapture::new(FACE, LARGE_PAGE, &SAMPLER)
    }
}

pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
    ("effect-sampler-mapping", MAP),
    (
        "effect-sampler-small-mapping",
        FamilyCapture {
            layout: LOW_PAGE,
            ..MAP
        },
    ),
    (
        "effect-sampler-mapping-map",
        FamilyCapture {
            input: Some(|panels, w, cx| {
                if let Some(origin) = panels.read(cx).get(1).and_then(|window| window.origin) {
                    w.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            position: origin + point(px(817.), px(69.)),
                            button: MouseButton::Left,
                            click_count: 1,
                            ..MouseDownEvent::default()
                        }),
                        cx,
                    );
                }
            }),
            ..MAP
        },
    ),
    ("effect-sampler-mapping-turns", MAP_TURNS),
    (
        "effect-sampler-small-mapping-turns",
        FamilyCapture {
            layout: LOW_PAGE,
            ..MAP_TURNS
        },
    ),
    (
        "effect-sampler-mapping-turned",
        on_the_map(|panels, mut data, cx| {
            example::piano(&mut data);
            let zone = &mut data.turns[0].zone;
            (zone.gain_db, zone.pan, zone.cents, zone.reverse) = (-6., 0.2, 12., true);
            show(panels, data, "Velocity Piano", example::mapped(17), cx);
        }),
    ),
    (
        "effect-sampler-mapping-waiting",
        on_the_map(|panels, mut data, cx| {
            example::piano(&mut data);
            let turn = &mut data.turns[0];
            (turn.samples, turn.peaks, turn.state) = (None, None, FileState::Downloading(0.43));
            show(panels, data, "Velocity Piano", example::mapped(17), cx);
        }),
    ),
    ("effect-sampler-mapping-kit", MAP_KIT),
    (
        "effect-sampler-mapping-broken",
        on_the_map(|panels, mut data, cx| {
            example::kit(&mut data);
            broken(&mut data, 6, 10);
            show(panels, data, "Whole Hits", example::mapped(7), cx);
        }),
    ),
    (
        "effect-sampler-mapping-broken-piano",
        on_the_map(|panels, mut data, cx| {
            example::piano(&mut data);
            broken(&mut data, 7, 9);
            show(panels, data, "Velocity Piano", example::mapped(8), cx);
        }),
    ),
    (
        "effect-sampler-small-mapping-kit",
        FamilyCapture {
            layout: LOW_PAGE,
            ..MAP_KIT
        },
    ),
    (
        "effect-sampler-mapping-stack",
        on_the_map(|panels, mut data, cx| {
            example::stacked(&mut data);
            show(panels, data, "Velocity Piano", example::mapped(8), cx);
        }),
    ),
    (
        "effect-sampler-mapping-playing",
        on_the_map(|panels, data, cx| {
            map_piano(panels, data, cx);
            let mut view = heard::notes(&[(7, 600, 0.6), (17, 1_900, 0.95), (12, 300, 1.)]);
            for (voice, key) in view.voices.iter_mut().flatten().zip([62, 66, 82]) {
                voice.key = key;
            }
            let values = BTreeMap::new();
            let news = News {
                ask: &heard::Plays(view),
                ..News::quiet(&values)
            };
            panels.hear(1, &news, cx);
        }),
    ),
    (
        "effect-sampler-mapping-hand",
        on_the_map(|panels, data, cx| {
            map_piano(panels, data, cx);
            let hands = [KEYS_HIGH, GAIN].map(|id| ((1, id), "Anna".into()));
            panels.set_hands(hands.into(), cx);
        }),
    ),
    (
        "effect-sampler-mapping-held",
        FamilyCapture {
            input: Some(pull_the_side),
            ..MAP
        },
    ),
    (
        "effect-sampler-mapping-empty",
        on_the_map(|panels, mut data, cx| {
            data.zones.clear();
            data.turns.clear();
            show(panels, data, "Plain Notes", example::mapped(0), cx);
        }),
    ),
    (
        "effect-sampler-mapping-presets",
        FamilyCapture {
            browse: true,
            ..MAP
        },
    ),
    (
        "effect-sampler-mapping-one",
        on_the_map(|panels, mut data, cx| {
            example::one_hit(&mut data);
            show(panels, data, "Plain Notes", example::mapped(1), cx);
        }),
    ),
    (
        "effect-sampler-mapping-outside",
        on_the_map(|panels, mut data, cx| {
            example::piano(&mut data);
            data.zones[0].zone.keys.0 = 24;
            data.zones[14].zone.keys.1 = 107;
            show(panels, data, "Velocity Piano", example::mapped(8), cx);
        }),
    ),
    (
        "effect-sampler-mapping-off",
        on_the_map(|panels, mut data, cx| {
            data.bypassed = true;
            map_piano(panels, data, cx);
        }),
    ),
    ("effect-sampler-modulation", MODS),
    ("effect-sampler-small-modulation", small_modulation(MODS)),
    ("effect-sampler-modulation-playing", MODS_PLAYING),
    (
        "effect-sampler-small-modulation-playing",
        small_modulation(MODS_PLAYING),
    ),
    (
        "effect-sampler-modulation-sync",
        modulation_page(|panels, data, cx| {
            let sync = [
                (2060, 5.),
                (2062, 1.),
                (2063, 13.),
                (2064, 2.),
                (2072, 1.),
                (2073, 14.),
                (2074, 1.),
                (2075, 1800.),
            ];
            choir(panels, data, MODULATION_PAGE, &sync, cx);
            play_modulation(panels, cx);
        }),
    ),
    (
        "effect-sampler-modulation-presets",
        FamilyCapture {
            browse: true,
            ..MODS
        },
    ),
    (
        "effect-sampler-modulation-hand",
        modulation_page(|panels, data, cx| {
            choir(panels, data, MODULATION_PAGE, &[], cx);
            let hands = [7001, 2061, 2071, 2055].map(|id| ((1, id), "Anna".into()));
            panels.set_hands(hands.into(), cx);
        }),
    ),
    (
        "effect-sampler-modulation-off",
        modulation_page(|panels, mut data, cx| {
            data.bypassed = true;
            choir(panels, data, MODULATION_PAGE, &[], cx);
        }),
    ),
    (
        "effect-sampler-arcs",
        large(|panels, data, cx| choir(panels, data, second(None), &[], cx)),
    ),
    ("effect-sampler-pull-1", BEFORE),
    ("effect-sampler-pull-2", IN_THE_HAND),
    ("effect-sampler-pull-3", LET_GO),
    ("effect-sampler-slice", SLICED),
    ("effect-sampler-small-slice", small(SLICED)),
    (
        "effect-sampler-slice-beats",
        large(|panels, data, cx| tight_break(panels, data, 3, 1, cx)),
    ),
    (
        "effect-sampler-slice-equal",
        large(|panels, data, cx| tight_break(panels, data, 3, 2, cx)),
    ),
    (
        "effect-sampler-slice-hand",
        large(|panels, mut data, cx| {
            slices(&mut data);
            for (n, key) in [(3, 40), (4, 39)] {
                let zone = &mut data.zones[n].zone;
                (zone.root, zone.keys) = (key, (key, key));
            }
            cut_break(panels, data, 3, 3, cx);
            let panel = panels.get(1).expect("the window").panel.clone();
            panel.update(cx, |panel, cx| {
                panel.selection.learn = Some(panel.data.zones[2].id);
                cx.notify();
            });
        }),
    ),
    (
        // Somebody has removed the ninth slice.
        "effect-sampler-slice-gap",
        large(|panels, mut data, cx| {
            slices(&mut data);
            data.zones.remove(8);
            cut_break(panels, data, 3, 3, cx);
        }),
    ),
    (
        "effect-sampler-slice-presets",
        FamilyCapture {
            browse: true,
            ..SLICED
        },
    ),
    (
        "effect-sampler-uncut",
        large(|panels, mut data, cx| {
            one_break(&mut data);
            show(panels, data, "Tight Break", open(1), cx);
        }),
    ),
    ("effect-sampler-playing", PLAYS),
    ("effect-sampler-small-playing", small(PLAYS)),
    ("effect-sampler-slice-playing", SLICE_PLAYS),
    ("effect-sampler-small-slice-playing", small(SLICE_PLAYS)),
    ("effect-sampler-zoom", CLOSER),
    ("effect-sampler-small-zoom", small(CLOSER)),
    (
        "effect-sampler-zoom-far",
        large(|panels, data, cx| {
            slow_pad(panels, data, second(None), cx);
            look_at(panels, 172_800., 900., cx);
        }),
    ),
    (
        "effect-sampler-slice-zoom",
        large(|panels, data, cx| {
            tight_break(panels, data, 3, 0, cx);
            look_at(panels, 38_000., 5., cx);
        }),
    ),
    (
        "effect-sampler-loop-both",
        large(|panels, mut data, cx| {
            samples(&mut data);
            data.zones[1].bounce = true;
            data.zones[1].zone.crossfade = 0;
            show(panels, data, "Slow Pad", second(None), cx);
        }),
    ),
    (
        "effect-sampler-reverse",
        large(|panels, mut data, cx| {
            samples(&mut data);
            data.zones[1].zone.reverse = true;
            data.values.insert(START_OFFSET, 12.);
            show(panels, data, "Slow Pad", second(None), cx);
        }),
    ),
    (
        "effect-sampler-receiving",
        large(|panels, data, cx| waiting(panels, data, FileState::Downloading(0.43), cx)),
    ),
    (
        "effect-sampler-unreadable",
        large(|panels, data, cx| waiting(panels, data, FileState::Damaged, cx)),
    ),
    (
        "effect-sampler-drop",
        large(|panels, data, cx| {
            slow_pad(panels, data, second(None), cx);
            let preview = SamplePreview::new(SlotId::from_raw(1), "Oak Snare 1".into());
            panels.show_sample(Some(preview), cx);
        }),
    ),
    (
        "effect-sampler-slice-anna",
        large(|panels, data, cx| {
            tight_break(panels, data, 5, 0, cx);
            let hands = [BORDER, FIRST_KEY, START_OFFSET].map(|id| ((1, id), "Anna".into()));
            panels.set_hands(hands.into(), cx);
        }),
    ),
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

/// Verse Choir is the design's sound, built from Slow Pad and the example's invented samples.
fn choir(
    panels: &mut Panels,
    mut data: PanelData,
    open: Open,
    settings: &[(u16, f64)],
    cx: &mut Context<Panels>,
) {
    samples(&mut data);
    let presets = FACE.presets();
    let own = presets.iter().find(|preset| preset.name == "Verse Choir");
    let preset = own.or_else(|| presets.iter().find(|preset| preset.name == "Slow Pad"));
    data.sound = preset.unwrap().to_sound().unwrap();
    if own.is_none() {
        data.sound.name = "Verse Choir".into();
        data.sound.knobs.extend([
            (7000, 0.15),
            (7001, 10.),
            (7013, 12.),
            (7023, 85.),
            (7024, 4.),
            (7031, 24.),
            (7044, -12.),
            (7061, 30.),
            (7072, -6.),
        ]);
    }
    data.values.extend(&data.sound.knobs);
    data.values.extend(settings.iter().copied());
    panels.set_data(vec![data], cx);
    let panel = panels.get(1).unwrap().panel.clone();
    panel.update(cx, |panel, cx| panel.show(open, cx));
}

fn play_modulation(panels: &mut Panels, cx: &mut Context<Panels>) {
    use moss_audio_engine::{NoteEvent, NoteKind, Transport};
    use moss_project_model::Sound as Recording;
    use std::time::Instant;

    let panel = panels.get(1).unwrap().panel.clone();
    let reading = panel.read(cx);
    let zone = &reading.data.zones[1];
    let key = zone.zone.root;
    let sample = (
        Recording::new(zone.id, zone.zone),
        zone.samples.as_ref().unwrap().clone(),
    );
    let values = reading.parameters.read(cx).values().clone();
    let knobs: Vec<_> = values.iter().map(|(&id, &value)| (id, value)).collect();
    let rate = moss_project_session::SAMPLE_RATE;
    let (mut player, controls) = moss_project_session::sampler::create(rate, &knobs, vec![sample]);
    controls.sampler_shown();
    let note = [NoteEvent {
        offset: 0,
        key,
        kind: NoteKind::On { velocity: 1. },
    }];
    let mut transport = Transport {
        playing: true,
        bpm: 120.,
        position_beats: 16.,
        time_signature: (4, 4),
        bar_start_beats: 16.,
        bar: 4,
        position_samples: (8. * rate) as i64,
        continuous_samples: 0,
        loop_beats: None,
    };
    for step in 0..16 {
        let events = if step == 0 { &note[..] } else { &[] };
        let [mut left, mut right] = [[0.; 256]; 2];
        player.process(&transport, events, Instant::now(), &mut left, &mut right);
        transport.position_samples += 256;
        transport.position_beats += 512. / rate;
    }
    let plays = heard::Plays(controls.sampler_shown().unwrap());
    let news = News {
        ask: &plays,
        song: Song {
            beat: transport.position_beats,
            bpm: 120.,
            rate,
            is_playing: true,
        },
        ..News::quiet(&values)
    };
    panels.hear(1, &news, cx);
}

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
        REVERSE, LOOP_START, END, CUTOFF,
    ];
    let hands = held.map(|id| ((1, id), "Anna".into()));
    panels.set_hands(hands.into(), cx);
}

/// A break in sixteen slices, the one with this number open, cut in this way of the menu.
fn tight_break(
    panels: &mut Panels,
    mut data: PanelData,
    chosen: u128,
    way: usize,
    cx: &mut Context<Panels>,
) {
    slices(&mut data);
    cut_break(panels, data, chosen, way, cx);
}

fn cut_break(
    panels: &mut Panels,
    data: PanelData,
    chosen: u128,
    way: usize,
    cx: &mut Context<Panels>,
) {
    show(panels, data, "Tight Break", open(chosen), cx);
    let panel = panels.get(1).expect("the window").panel.clone();
    let choose = |own: &mut live::Sounding| own.cutting.choose(way);
    panel.update(cx, |panel, cx| {
        panel.tell(cx, choose);
        panel.sync_numbers(cx);
    });
}

/// The file of the slow pad is not here.
fn waiting(panels: &mut Panels, mut data: PanelData, state: FileState, cx: &mut Context<Panels>) {
    samples(&mut data);
    let view = &mut data.zones[1];
    (view.samples, view.peaks, view.state) = (None, None, state);
    show(panels, data, "Slow Pad", second(None), cx);
}

/// These notes sound, each with its sample, its frame and its level.
fn hear(panels: &mut Panels, notes: &[(u128, u32, f32)], cx: &mut Context<Panels>) {
    let heard = BTreeMap::new();
    let news = family::live::News {
        ask: &playing(notes),
        ..family::live::News::quiet(&heard)
    };
    panels.hear(1, &news, cx);
}

/// This frame in the middle, so many times closer than the whole file.
fn look_at(panels: &mut Panels, frame: f64, closer: f64, cx: &mut Context<Panels>) {
    let panel = panels.get(1).expect("the window").panel.clone();
    panel.update(cx, |panel, cx| {
        let view = sample(&panel.data, panel.open).expect("a sample").clone();
        panel.tell(cx, |own: &mut live::Sounding| {
            own.zoom.look_at(&view, frame, closer);
        });
        panel.follow_notes(cx);
    });
}

/// A hand takes the end of the loop, goes some points to the left and, in the end, lets go.
fn pull_the_loop(panels: &Entity<Panels>, is_done: bool, w: &mut Window, cx: &mut App) {
    let button = MouseButton::Left;
    let from = {
        let floating = panels.read(cx).get(1).expect("the window");
        let panel = floating.panel.read(cx);
        let frame = panel.numbers(cx).value(LOOP_END) * moss_project_session::SAMPLE_RATE;
        let view = sample(&panel.data, panel.open).expect("a sample");
        let x = panel.own::<live::Sounding>(cx).zoom.of(view).along(frame);
        let layout = panel.layout(w).expect("the layout");
        let at = point(across(x), px(wave::Rows::of(layout).top - 7.));
        floating.origin.expect("the window has been placed") + at
    };
    let to = from - point(px(96.), px(0.));
    let press = MouseDownEvent {
        position: from,
        button,
        click_count: 1,
        ..MouseDownEvent::default()
    };
    w.dispatch_event(PlatformInput::MouseDown(press), cx);
    w.draw(cx).clear(cx);
    let pull = MouseMoveEvent {
        position: to,
        pressed_button: Some(button),
        ..MouseMoveEvent::default()
    };
    w.dispatch_event(PlatformInput::MouseMove(pull), cx);
    w.draw(cx).clear(cx);
    if is_done {
        let release = MouseUpEvent {
            position: to,
            button,
            click_count: 1,
            ..MouseUpEvent::default()
        };
        w.dispatch_event(PlatformInput::MouseUp(release), cx);
    }
}

fn map_piano(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    example::piano(&mut data);
    show(panels, data, "Velocity Piano", example::mapped(8), cx);
}

fn broken(data: &mut PanelData, damaged: usize, missing: usize) {
    for (index, state) in [(damaged, FileState::Damaged), (missing, FileState::Missing)] {
        let zone = &mut data.zones[index];
        (zone.samples, zone.peaks, zone.state) = (None, None, state);
    }
}

/// The right side moves towards the root, and the hand stays for the picture.
fn pull_the_side(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    let Some(origin) = panels.read(cx).get(1).and_then(|window| window.origin) else {
        return;
    };
    let from = origin + point(px(544.5), px(226.));
    let button = MouseButton::Left;
    w.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            position: from,
            button,
            click_count: 1,
            ..MouseDownEvent::default()
        }),
        cx,
    );
    w.draw(cx).clear(cx);
    w.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position: from - point(px(42.), px(0.)),
            pressed_button: Some(button),
            ..MouseMoveEvent::default()
        }),
        cx,
    );
}
