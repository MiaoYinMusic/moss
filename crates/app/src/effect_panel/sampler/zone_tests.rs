//! The Mapping cards, and the recordings the engine plays from them.

use super::controls::{
    CHOKE, FINE, GAIN, KEYS_HIGH, KEYS_LOW, PAN, REVERSE, ROOT, VELOCITY_HIGH, VELOCITY_LOW,
};
use super::heard_tests::hear;
use super::tests::{Stand, let_go, numbers, paint, place, played_as, pull};
use super::wave_tests::made;
use super::*;
use crate::effect_panel::family::homes::{self, Look};
use crate::effect_panel::tests::{center, click, double};
use gpui::{Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext};
use moss_audio_engine::{NoteEvent, NoteKind, Transport};
use moss_project_model::{Sound as Recording, Zone};
use moss_project_session::{FileState, SAMPLE_RATE, sampler as engine};
use std::f64::consts::TAU;
use std::time::Instant;

pub(super) fn looks() -> [Look; 4] {
    [
        (8, example::piano as fn(&mut PanelData)),
        (7, example::kit),
        (8, example::stacked),
        (21, example::many_turns),
    ]
    .map(|(chosen, data)| Look {
        open: example::mapped(chosen),
        data: Some(data),
        ..Look::default()
    })
}

fn map(
    cx: &mut TestAppContext,
    layout: Layout,
    chosen: u128,
    data: fn(&mut PanelData),
) -> (Stand, &mut VisualTestContext) {
    let (mut stand, cx) = Stand::new(cx, layout);
    stand.change(cx, data);
    stand.show(cx, example::mapped(chosen));
    stand.told();
    (stand, cx)
}

fn set(stand: &Stand, cx: &mut VisualTestContext, id: u16, value: f64) {
    stand.panel(cx).update(cx, |panel, cx| {
        panel.numbers.as_ref().unwrap().update(cx, |numbers, cx| {
            numbers.set(vec![(id, value)], cx);
        });
    });
    paint(cx);
}

fn written(stand: &Stand, id: u128) -> Zone {
    let events = stand.told();
    match events.as_slice() {
        [PanelEvent::Zone(zone, changed)] if zone.raw() == id => *changed,
        _ => panic!("one write to recording {id}: {events:?}"),
    }
}

fn focus(stand: &Stand, cx: &mut VisualTestContext, stop: &str) {
    let panel = stand.panel(cx);
    cx.update(|w, cx| panel.read(cx).numbers(cx).stop_focus(stop, cx).focus(w, cx));
}

#[gpui::test]
fn a_field_and_a_side_are_one_number(cx: &mut TestAppContext) {
    let (mut stand, cx) = map(cx, LARGE, 8, example::piano);
    let grip = "mapping-grip-60120";
    assert!(place(cx, format!("knob-{KEYS_HIGH}")).is_some());
    let from = center(cx, grip);
    let to = pull(cx, from, (-14., 0.));
    assert_eq!(stand.own_value(KEYS_HIGH, cx), 70.);
    assert!(
        matches!(stand.told().as_slice(), [PanelEvent::HoldZone(id, z)]
        if id.raw() == 8 && z.keys.1 == 70)
    );
    let_go(cx, to);
    let by_grip = written(&stand, 8);

    stand.change(cx, |data| data.zones[7].zone = by_grip);
    let from = center(cx, grip);
    let to = pull(cx, from, (-14., 0.));
    super::ends_tests::escape(&stand, cx);
    let_go(cx, to);
    assert!(matches!(stand.told().last(), Some(PanelEvent::DropZones)));
    assert_eq!(stand.own_value(KEYS_HIGH, cx), 70.);

    stand.change(cx, |data| data.zones[7].zone.keys.1 = 71);
    let before = center(cx, grip);
    double(cx, "knob-60120");
    cx.simulate_input("A♯3");
    cx.simulate_keystrokes("enter");
    paint(cx);
    assert_eq!(written(&stand, 8), by_grip);
    assert_eq!(center(cx, grip).x, before.x - px(14.));
}

#[gpui::test]
fn the_chosen_recording_is_the_one_in_the_wave(cx: &mut TestAppContext) {
    let (mut stand, cx) = map(cx, LARGE, 8, example::piano);
    stand.change(cx, |data| {
        let turn = &mut data.turns[0];
        let (samples, peaks) = example::sound(0.4, |t, _| {
            let volume = if t < 0.24 { 0.8 } else { 0.04 };
            volume * (TAU * 440. * t).sin()
        });
        turn.zone.end = (samples.len() / 2) as u64;
        (turn.samples, turn.peaks) = (Some(samples), Some(peaks));
        let zone = &mut turn.zone;
        (zone.gain_db, zone.pan, zone.cents, zone.reverse) = (-6., 0.2, 12., true);
    });
    stand.show(cx, example::mapped(8));
    click(cx, "mapping-turn-17");
    paint(cx);
    assert_eq!(stand.open(cx).chosen, Some(17));
    assert!(homes::said(cx).contains("Felt Piano F3 mf 2"));
    assert_eq!(
        [GAIN, PAN, FINE, REVERSE].map(|id| stand.own_value(id, cx)),
        [-6., 20., 12., 1.]
    );
    assert_eq!(
        [
            ROOT,
            KEYS_LOW,
            KEYS_HIGH,
            VELOCITY_LOW,
            VELOCITY_HIGH,
            CHOKE
        ]
        .map(|id| stand.own_value(id, cx)),
        [65., 60., 71., 44., 87., 0.]
    );
    let check_wave = |stand: &Stand, cx: &VisualTestContext| {
        let turn = &stand.data.turns[0];
        let recording = Recording::new(turn.id, turn.zone);
        let knobs = numbers(&[(FILTER, FILTER_OFF)]);
        let output = played_as(recording, turn.samples.as_ref().unwrap().to_vec(), &knobs);
        let sound_starts_soft = level(&output[1000..4000]) < level(&output[14000..17000]);
        let (start, end) = wave_ends(stand, cx);
        assert_eq!(start < end, sound_starts_soft, "{start}, {end}");
    };
    check_wave(&stand, cx);
    for (id, value, recording) in [
        (GAIN, -8., 17),
        (PAN, -20., 17),
        (FINE, 50., 17),
        (ROOT, 66., 8),
        (KEYS_LOW, 61., 8),
        (KEYS_HIGH, 72., 8),
        (VELOCITY_LOW, 43., 8),
        (VELOCITY_HIGH, 88., 8),
        (CHOKE, 3., 8),
    ] {
        set(&stand, cx, id, value);
        let zone = written(&stand, recording);
        stand.change(cx, |data| {
            let view = data
                .zones
                .iter_mut()
                .chain(&mut data.turns)
                .find(|view| view.id.raw() == recording)
                .unwrap();
            view.zone = zone;
        });
    }
    click(cx, "knob-60104");
    let work = written(&stand, 17);
    assert!(!work.reverse);
    stand.change(cx, |data| data.turns[0].zone = work);
    check_wave(&stand, cx);
    click(cx, "mapping-sample-wave");
    paint(cx);
    let open = stand.open(cx);
    assert_eq!((open.page, open.chosen), (SAMPLE, Some(17)));
    assert!(homes::said(cx).contains("Felt Piano F3 mf 2"));
}

fn wave_ends(stand: &Stand, cx: &VisualTestContext) -> (f32, f32) {
    let picture = pictures_from(stand, cx).swap_remove(4);
    let at = family::live::bounds(picture.at);
    let wave: gpui::Background = look::signal(true, 0xb9c9c7).into();
    let shapes = (picture.draw)(at);
    let wave = shapes.iter().find(|shape| shape.1 == wave).unwrap();
    let heights = drawing::places(wave);
    let height = |near: &dyn Fn(Pos) -> bool| {
        heights
            .iter()
            .copied()
            .filter(|p| near(*p))
            .map(|p| f32::from((p.y - at.center().y).abs()))
            .fold(0., f32::max)
    };
    (
        height(&|p| p.x < at.left() + px(100.)),
        height(&|p| p.x > at.right() - px(100.)),
    )
}

fn pictures_from(stand: &Stand, cx: &VisualTestContext) -> Vec<family::live::Picture> {
    pictures_in(stand, cx, LARGE_PAGE)
}

fn pictures_in(
    stand: &Stand,
    cx: &VisualTestContext,
    layout: Layout,
) -> Vec<family::live::Picture> {
    stand.read(cx, |panel, cx| {
        let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
        let own = shown.own::<live::Sounding>();
        family::live::Alive::pictures(own, &shown, layout)
    })
}

fn transport() -> Transport {
    Transport {
        playing: false,
        bpm: 120.,
        position_beats: 0.,
        time_signature: (4, 4),
        bar_start_beats: 0.,
        bar: 0,
        position_samples: 0,
        continuous_samples: 0,
        loop_beats: None,
    }
}

fn tone(hz: f64) -> Arc<[f32]> {
    example::sound(0.4, |t, _| (TAU * hz * t).sin() * 0.5).0
}

fn tone_of(block: &[f32]) -> f64 {
    let crossings = block
        .windows(2)
        .filter(|pair| pair[0] <= 0. && pair[1] > 0.)
        .count();
    crossings as f64 * SAMPLE_RATE / block.len() as f64
}

fn level(block: &[f32]) -> f64 {
    let energy: f64 = block.iter().map(|&n| f64::from(n).powi(2)).sum();
    (energy / block.len() as f64).sqrt()
}

#[gpui::test]
fn a_recording_that_takes_turns_is_heard_as_it_is_turned(cx: &mut TestAppContext) {
    let (mut stand, cx) = map(cx, LARGE, 17, example::piano);
    let input = tone(440.);
    let mut before = stand.data.turns[0].zone;
    before.end = (input.len() / 2) as u64;
    stand.change(cx, |data| data.turns[0].zone = before);
    let knobs: Vec<_> = numbers(&[(FILTER, FILTER_OFF), (VELOCITY, 0.)])
        .into_iter()
        .collect();
    let play = |zone| {
        let sound = Recording::new(ZoneId::from_raw(17), zone);
        let (mut player, _) = engine::preview((sound, input.clone()), &knobs);
        let (mut l, mut r) = (vec![0.; 8400], vec![0.; 8400]);
        player.process(&transport(), &[], Instant::now(), &mut l, &mut r);
        (l.split_off(2400), r.split_off(2400))
    };
    let (normal, _) = play(before);
    for (id, value) in [(GAIN, -6.), (PAN, 100.), (FINE, 1200.)] {
        assert!(place(cx, format!("knob-{id}")).is_some());
        set(&stand, cx, id, value);
        assert_eq!(stand.own_value(id, cx), value);
        let zone = written(&stand, 17);
        stand.change(cx, |data| data.turns[0].zone = zone);
    }
    let (left, right) = play(stand.data.turns[0].zone);
    assert!(level(&left) < 0.001);
    let db = 20. * (level(&right) / level(&normal)).log10();
    let gain = stand.own_value(GAIN, cx);
    assert!((db - gain).abs() < 0.3, "{db}");
    let pitch = 440. * (stand.own_value(FINE, cx) / 1200.).exp2();
    // An eighth of a second counts whole waves, so to 8 Hz.
    let heard = tone_of(&right);
    assert!((heard - pitch).abs() < 10., "{heard} Hz, not {pitch}");
}

#[gpui::test]
fn the_row_that_lights_is_the_recording_that_plays(cx: &mut TestAppContext) {
    let (stand, cx) = map(cx, LARGE, 8, example::piano);
    let tones = [240., 480., 720.];
    let takes = stand
        .data
        .samples()
        .filter(|view| view.id.raw() == 8 || view.turn_of.is_some());
    let samples = takes
        .zip(tones)
        .map(|(view, hz)| {
            let data = tone(hz);
            let mut zone = view.zone;
            zone.end = (data.len() / 2) as u64;
            (
                Recording {
                    turn_of: view.turn_of,
                    ..Recording::new(view.id, zone)
                },
                data,
            )
        })
        .collect();
    let knobs: Vec<_> = numbers(&[(FILTER, FILTER_OFF), (MODE, ONE_SHOT)])
        .into_iter()
        .collect();
    let (mut player, control) = engine::create(SAMPLE_RATE, &knobs, samples);
    let _ = control.sampler_shown();
    let mut clock = transport();
    let play = NoteEvent {
        key: 65,
        offset: 0,
        kind: NoteKind::On { velocity: 0.55 },
    };
    let ink: gpui::Background = look::signal(true, 0x3c5130).into();
    for _ in 0..6 {
        let (mut left, mut right) = (vec![0.; 4800], vec![0.; 4800]);
        player.process(&clock, &[play], Instant::now(), &mut left, &mut right);
        clock.continuous_samples += 4800;
        let hz = tone_of(&left[960..]);
        let row = tones
            .iter()
            .position(|tone| (hz - tone).abs() < 15.)
            .unwrap();
        let control_row = place(cx, format!("mapping-turn-{}", [8, 17, 18][row])).unwrap();
        hear(&stand, control.sampler_shown().unwrap(), cx);
        let picture = pictures_from(&stand, cx).swap_remove(5);
        let shapes = (picture.draw)(family::live::bounds(picture.at));
        let lit: Vec<_> = shapes.iter().filter(|shape| shape.1 == ink).collect();
        assert_eq!(lit.len(), 1);
        let y = drawing::places(lit[0])
            .iter()
            .map(|p| f32::from(p.y))
            .fold(f32::INFINITY, f32::min);
        let origin = stand.read(cx, |panel, cx| {
            panel.parameters.read(cx).inside(control_row.origin)
        });
        assert!(
            (y - f32::from(origin.y)).abs() < 2.,
            "{hz}, {y}, {origin:?}"
        );
        let silence = vec![0.; 19200];
        let (mut left, mut right) = (silence.clone(), silence);
        player.process(
            &clock,
            &[NoteEvent {
                kind: NoteKind::Off,
                ..play
            }],
            Instant::now(),
            &mut left,
            &mut right,
        );
        clock.continuous_samples += 19200;
    }
}

#[gpui::test]
fn the_seventeenth_recording_is_refused_with_a_sentence(cx: &mut TestAppContext) {
    let (stand, cx) = map(cx, LARGE, 21, example::many_turns);
    click(cx, "add-turns");
    assert_eq!(
        stand.told(),
        [PanelEvent::Complain(moss_project_model::TURNS_FULL.into())]
    );
    click(cx, "mapping-map");
    paint(cx);
    click(cx, "option-2");
    paint(cx);
    assert_eq!(
        stand.told(),
        [PanelEvent::Complain(moss_project_model::TURNS_FULL.into())]
    );
}

#[gpui::test]
fn removing_a_row_leaves_the_others(cx: &mut TestAppContext) {
    let (mut stand, cx) = map(cx, LARGE, 17, |data| {
        example::piano(data);
        let file = data.zones[0].zone.file;
        for view in data.zones.iter_mut().chain(&mut data.turns) {
            view.zone.file = file;
        }
    });
    assert!(place(cx, "mapping-remove-8").is_none());
    click(cx, "mapping-remove-17");
    assert_eq!(stand.told(), [PanelEvent::Remove(ZoneId::from_raw(17))]);
    stand.change(cx, |data| data.turns.retain(|view| view.id.raw() != 17));
    assert_eq!(stand.open(cx).chosen, Some(8));
    assert!(place(cx, "mapping-turn-18").is_some());
    let panel = stand.panel(cx);
    assert!(cx.update(|w, cx| zone::rows_have_focus(panel.read(cx), w, cx)));
    cx.simulate_keystrokes("delete");
    assert!(stand.told().is_empty());
    click(cx, "preset-name");
    paint(cx);
    focus(&stand, cx, "mapping-turns");
    cx.simulate_keystrokes("down delete");
    assert_eq!(stand.told(), [PanelEvent::Remove(ZoneId::from_raw(18))]);
    stand.change(cx, |data| data.turns.clear());
    assert_eq!(stand.open(cx).chosen, Some(8));
    assert!(cx.update(|w, cx| zone::rows_have_focus(panel.read(cx), w, cx)));
    assert_eq!(stand.data.zones.len(), 15);
}

#[gpui::test]
fn a_friend_takes_the_recording_out_of_my_hand(cx: &mut TestAppContext) {
    for removed in [false, true] {
        let (mut stand, cx) = map(cx, LARGE, 17, example::piano);
        let from = center(cx, "knob-60124");
        let to = pull(cx, from, (0., 35.));
        assert!(matches!(stand.told().as_slice(), [PanelEvent::HoldZone(id, _)] if id.raw() == 17));
        stand.change(cx, |data| {
            if removed {
                data.turns.remove(0);
            } else {
                data.turns[0].zone.gain_db = -13.;
            }
        });
        let_go(cx, to);
        assert_eq!(stand.told(), [PanelEvent::DropZones]);
    }
}

#[gpui::test]
fn an_old_number_keeps_its_digits(cx: &mut TestAppContext) {
    let (mut stand, cx) = map(cx, LARGE, 8, example::piano);
    stand.change(cx, |data| {
        for view in [&mut data.zones[7], &mut data.turns[0]] {
            (view.zone.pan, view.zone.gain_db, view.zone.cents) = (1. / 3., -3.217, 12.5);
        }
    });
    set(&stand, cx, ROOT, 66.);
    let zone = written(&stand, 8);
    assert_eq!(
        (zone.pan, zone.gain_db, zone.cents),
        (1. / 3., -3.217, 12.5)
    );
    stand.show(cx, example::mapped(17));
    set(&stand, cx, FINE, 25.);
    let zone = written(&stand, 17);
    assert_eq!((zone.pan, zone.gain_db), (1. / 3., -3.217));
}

#[gpui::test]
fn later_rows_can_be_reached_by_wheel_and_keys(cx: &mut TestAppContext) {
    for layout in [LARGE, LOW] {
        let (stand, cx) = map(cx, layout, 8, example::many_turns);
        assert!(place(cx, "mapping-turn-20").is_none());
        let position = center(cx, "mapping-turns");
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., -4.)),
            modifiers: Modifiers::none(),
            ..ScrollEvent::default()
        });
        paint(cx);
        assert!(place(cx, "mapping-turn-8").is_none());
        click(cx, "mapping-turn-20");
        assert_eq!(stand.open(cx).chosen, Some(20));
        focus(&stand, cx, "mapping-turns");
        cx.simulate_keystrokes("down down");
        paint(cx);
        assert_eq!(stand.open(cx).chosen, Some(22));
        let row = place(cx, "mapping-turn-22").unwrap();
        let y = stand.read(cx, |panel, cx| {
            panel.parameters.read(cx).inside(row.origin).y
        });
        let on: gpui::Background = look::signal(true, look::GREEN).into();
        let page = if layout == LOW { LOW_PAGE } else { LARGE_PAGE };
        let picture = pictures_in(&stand, cx, page).swap_remove(5);
        let shapes = (picture.draw)(family::live::bounds(picture.at));
        assert!(shapes.iter().filter(|shape| shape.1 == on).any(|shape| {
            drawing::places(shape)
                .iter()
                .any(|p| (p.y - y).abs() < px(2.))
        }));
    }
}

#[gpui::test]
fn map_commands_send_events_and_a_second_press_ends_the_search(cx: &mut TestAppContext) {
    let (stand, cx) = map(cx, LARGE, 17, example::piano);
    click(cx, "mapping-map");
    paint(cx);
    click(cx, "option-0");
    assert_eq!(stand.told(), [PanelEvent::Map(7)]);
    let panel = stand.panel(cx);
    cx.update(|w, cx| {
        panel
            .read(cx)
            .parameters
            .read(cx)
            .stop_focus("mapping-map", cx)
            .focus(w, cx);
    });
    cx.simulate_keystrokes("enter down enter");
    paint(cx);
    let search = PanelEvent::MapByPitch(7);
    assert_eq!(stand.told(), std::slice::from_ref(&search));
    stand.panels.update(cx, |panels, cx| {
        panels.set_running(
            7,
            Some(Running {
                event: search.clone(),
                percent: 35,
            }),
            cx,
        );
    });
    paint(cx);
    assert!(homes::said(cx).contains("Map, 35 %"));
    click(cx, "mapping-map");
    assert_eq!(stand.told(), [search]);
    stand
        .panels
        .update(cx, |panels, cx| panels.set_running(7, None, cx));
    paint(cx);
    click(cx, "mapping-map");
    cx.simulate_keystrokes("down down enter");
    paint(cx);
    assert_eq!(stand.told(), [PanelEvent::AddTurns(ZoneId::from_raw(8))]);
}

#[gpui::test]
fn add_reports_its_progress_and_a_second_press_ends_it(cx: &mut TestAppContext) {
    let (stand, cx) = map(cx, LARGE, 17, example::piano);
    let event = PanelEvent::AddTurns(ZoneId::from_raw(8));
    click(cx, "add-turns");
    assert_eq!(stand.told(), std::slice::from_ref(&event));
    stand.panels.update(cx, |panels, cx| {
        panels.set_running(
            7,
            Some(Running {
                event: event.clone(),
                percent: 70,
            }),
            cx,
        );
    });
    paint(cx);
    assert!(homes::said(cx).contains("Add, 70 %"));
    click(cx, "add-turns");
    assert_eq!(stand.told(), [event]);
}

#[gpui::test]
fn the_card_plays_the_open_recording_and_offers_to_replace_its_file(cx: &mut TestAppContext) {
    let (mut stand, cx) = map(cx, LARGE, 17, example::piano);
    let id = ZoneId::from_raw(17);
    let play = center(cx, "play-sample");
    cx.simulate_mouse_down(play, MouseButton::Left, Modifiers::none());
    assert_eq!(stand.told(), [PanelEvent::Preview(id, true)]);
    let_go(cx, play);
    assert_eq!(stand.told(), [PanelEvent::Preview(id, false)]);
    stand.change(cx, |data| {
        data.turns[0].state = FileState::Downloading(0.43)
    });
    assert!(homes::said(cx).contains("43 %"));
    stand.change(cx, |data| data.turns[0].state = FileState::Damaged);
    click(cx, "replace-sample");
    let file = stand.data.turns[0].zone.file;
    assert_eq!(stand.told(), [PanelEvent::ReplaceSample(id, file)]);
    click(cx, "mapping-remove-zone");
    assert_eq!(stand.told(), [PanelEvent::Remove(ZoneId::from_raw(8))]);
}

#[gpui::test]
fn a_row_picture_changes_only_when_its_recording_changes(cx: &mut TestAppContext) {
    let (mut stand, cx) = map(cx, LARGE, 8, example::piano);
    let counts = |stand: &Stand, cx: &VisualTestContext| [4, 5].map(|n| made(stand, n, cx));
    let [wave, rows] = counts(&stand, cx);
    stand.change(cx, |data| data.turns[0].zone.reverse = true);
    assert_eq!(counts(&stand, cx), [wave, rows + 1]);
    hear(&stand, heard::notes(&[(8, 100, 0.5)]), cx);
    let [wave, rows] = counts(&stand, cx);
    for frame in 101..111 {
        hear(&stand, heard::notes(&[(8, frame, 0.5)]), cx);
    }
    assert_eq!(counts(&stand, cx), [wave, rows]);
    // The key, map zone and level stay the same. Only the recording changes.
    hear(&stand, heard::notes(&[(17, 100, 0.5)]), cx);
    assert_eq!(counts(&stand, cx), [wave, rows + 1]);
}

#[gpui::test]
fn the_rows_keys_and_velocity_say_low_and_high(cx: &mut TestAppContext) {
    let (stand, cx) = map(cx, LARGE, 8, example::piano);
    stand.read(cx, |panel, cx| {
        let numbers = panel.numbers(cx);
        for (ids, whole) in [
            ([KEYS_LOW, KEYS_HIGH], [t!("Key Low"), t!("Key High")]),
            (
                [VELOCITY_LOW, VELOCITY_HIGH],
                [t!("Velocity Low"), t!("Velocity High")],
            ),
        ] {
            assert_eq!(ids.map(|id| numbers.name(id)), [t!("Low"), t!("High")]);
            assert_eq!(ids.map(|id| numbers.whole_name(id)), whole);
        }
    });
}

#[gpui::test]
fn before_the_first_sample_one_card_has_a_button_as_wide_as_its_words(cx: &mut TestAppContext) {
    for layout in [LARGE, LOW] {
        let (stand, cx) = map(cx, layout, 1, |data| {
            data.zones.clear();
            data.turns.clear();
        });
        let button = place(cx, "add-first-sample").unwrap();
        assert!(button.size.width < px(160.), "{button:?}");
        let (x, _, wide, _) = layout.knobs();
        let window = place(cx, "effect-7").unwrap();
        let middle = window.left() + px(x + wide / 2.);
        assert!((button.center().x - middle).abs() < px(1.));
        click(cx, "add-first-sample");
        assert_eq!(stand.told(), [PanelEvent::AddSamples(7)]);
    }
}

#[gpui::test]
fn a_root_leaves_any_choke_group_as_it_is(cx: &mut TestAppContext) {
    let (mut stand, cx) = map(cx, LARGE, 8, example::piano);
    stand.change(cx, |data| data.zones[7].zone.choke = 200);
    assert_eq!(stand.own_value(CHOKE, cx), 200.);
    set(&stand, cx, ROOT, 66.);
    assert_eq!(written(&stand, 8).choke, 200);
}

#[gpui::test]
fn a_gain_on_the_map_leaves_the_way_of_cutting_alone(cx: &mut TestAppContext) {
    use super::cuts::CUT_BY;
    let (mut stand, cx) = map(cx, LARGE, 1, example::one_break);
    let sample = Open {
        page: SAMPLE,
        ..stand.open(cx)
    };
    stand.change(cx, |data| {
        data.values.insert(MODE, SLICE);
    });
    stand.show(cx, sample);
    set(&stand, cx, CUT_BY, 2.);
    stand.show(cx, example::mapped(1));
    stand.told();
    set(&stand, cx, GAIN, -3.);
    written(&stand, 1);
    stand.show(cx, sample);
    assert_eq!(stand.own_value(CUT_BY, cx), 2.);
}

#[gpui::test]
fn return_plays_the_row_that_is_open(cx: &mut TestAppContext) {
    let (stand, cx) = map(cx, LARGE, 17, example::piano);
    focus(&stand, cx, "mapping-turns");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        stand.told(),
        [PanelEvent::Preview(ZoneId::from_raw(17), true)]
    );
}
