//! What can be reached on the map and what it says of the Sampler's sound.

use super::*;
use crate::effect_panel::family::homes;
use crate::effect_panel::sampler::ends_tests::escape;
use crate::effect_panel::sampler::heard::{Plays, notes};
use crate::effect_panel::sampler::tests::{SIZES, Stand, hear_mode, let_go, paint, place, pull};
use crate::effect_panel::sampler::wave_tests::made;
use crate::effect_panel::tests::center;
use crate::ui_tests::automation::in_each_language;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use moss_audio_engine::{NoteEvent, NoteKind, Transport};
use moss_project_model::{FileHash, Sound as Recording};
use moss_project_session::{FileState, SAMPLE_RATE};
use std::{f64::consts::TAU, time::Instant};

fn open_map(
    cx: &mut TestAppContext,
    layout: Layout,
    data: fn(&mut PanelData),
    chosen: u128,
) -> (Stand, &mut VisualTestContext) {
    let (mut stand, cx) = Stand::new(cx, layout);
    stand.change(cx, data);
    stand.show(cx, example::mapped(chosen));
    stand.told();
    (stand, cx)
}

fn zone_at(cx: &mut VisualTestContext, id: u128) -> Rect {
    place(cx, format!("mapping-zone-{id}")).unwrap()
}

fn map_keys(stand: &Stand, cx: &VisualTestContext) -> Keys {
    stand.read(cx, |panel, cx| {
        let lowest = panel.own::<Sounding>(cx).mapping.lowest.get().unwrap();
        Map {
            lowest,
            small: false,
        }
        .keys()
    })
}

fn seen(stand: &Stand, cx: &VisualTestContext) -> Zone {
    stand.read(cx, |panel, cx| {
        let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
        controls::InHand::of(&shown).unwrap().view.zone
    })
}

fn give_the_keys(stand: &Stand, cx: &mut VisualTestContext) {
    let panel = stand.panel(cx);
    cx.update(|w, cx| {
        panel
            .read(cx)
            .numbers(cx)
            .stop_focus(FIELD, cx)
            .focus(w, cx)
    });
}

#[gpui::test]
fn a_zone_is_pulled_to_another_key(cx: &mut TestAppContext) {
    let (mut stand, cx) = open_map(cx, LARGE, example::kit, 1);
    let from = zone_at(cx, 3).center();
    let to = pull(cx, from, (14., 0.));
    let id = ZoneId::from_raw(3);
    let held = |told: Vec<PanelEvent>, key| {
        assert!(
            matches!(told.as_slice(), [PanelEvent::HoldZone(taken, zone)]
            if *taken == id && zone.keys == (key, key) && zone.root == 38),
            "{told:?}"
        );
    };
    assert_eq!(stand.open(cx).chosen, Some(3));
    held(stand.told(), 39);
    assert_eq!(seen(&stand, cx).keys, (39, 39));

    let to = to + point(px(14.), px(0.));
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    paint(cx);
    held(stand.told(), 40);
    let_go(cx, to);
    let events = stand.told();
    let [PanelEvent::Zone(taken, saved)] = events.as_slice() else {
        panic!("one write at release: {events:?}");
    };
    assert_eq!((*taken, saved.keys, saved.root), (id, (40, 40), 38));

    stand.change(cx, |data| data.zones[2].zone = *saved);
    let from = zone_at(cx, 3).center();
    let to = pull(cx, from, (14., 0.));
    held(stand.told(), 41);
    escape(&stand, cx);
    let_go(cx, to);
    assert!(matches!(stand.told().as_slice(), [PanelEvent::DropZones]));
    assert_eq!(seen(&stand, cx).keys, (40, 40));
    let middle = zone_at(cx, 3).center();
    cx.simulate_click(middle, Modifiers::none());
    assert!(stand.told().is_empty(), "a press alone writes nothing");
}

/// A zone lies on the same keys in each mode, and a song with a curve on Mode can play meanwhile.
#[gpui::test]
fn a_zone_stays_in_the_hand_when_mode_moves(cx: &mut TestAppContext) {
    let (mut stand, cx) = open_map(cx, LARGE, example::kit, 3);
    let from = zone_at(cx, 3).center();
    let to = pull(cx, from, (14., 0.));
    stand.told();
    for mode in [SLICE, ONE_SHOT, CLASSIC] {
        hear_mode(&stand, mode, cx);
    }
    stand.set(cx, &[(MODE, ONE_SHOT)]);
    assert_eq!(stand.told(), []);
    let_go(cx, to);
    let events = stand.told();
    assert!(
        matches!(events[..], [PanelEvent::Zone(_, zone)] if zone.keys == (39, 39)),
        "{events:?}"
    );
}

/// It lies on the same keys, whatever its neighbours in the file are.
#[gpui::test]
fn a_zone_stays_in_the_hand_when_a_friend_trims_another_slice(cx: &mut TestAppContext) {
    let (mut stand, cx) = open_map(cx, LARGE, example::slices, 3);
    stand.set(cx, &[(MODE, SLICE)]);
    let from = zone_at(cx, 3).center();
    let to = pull(cx, from, (14., 0.));
    stand.told();
    stand.change(cx, |data| data.zones[15].zone.end -= 4_800);
    assert_eq!(stand.told(), []);
    let_go(cx, to);
    let events = stand.told();
    assert!(
        matches!(events[..], [PanelEvent::Zone(id, _)] if id == ZoneId::from_raw(3)),
        "{events:?}"
    );
}

#[gpui::test]
fn undo_gives_back_the_zone_in_the_hand_before_it_writes(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::kit, 3);
    let from = zone_at(cx, 3).center();
    let before = seen(&stand, cx);
    let to = pull(cx, from, (14., 0.));
    assert_eq!(seen(&stand, cx).keys, (39, 39));
    assert!(matches!(
        stand.told().as_slice(),
        [PanelEvent::HoldZone(..)]
    ));

    // Undo asks the panels first and stops when they give something back.
    assert!(cx.read(|cx| stand.panels.read(cx).has_hand(cx)));
    assert!(
        stand
            .panels
            .update(cx, |panels, cx| panels.give_up_hand(cx))
    );
    let_go(cx, to);
    assert_eq!(seen(&stand, cx), before);
    assert!(matches!(stand.told().as_slice(), [PanelEvent::DropZones]));
    assert!(!cx.read(|cx| stand.panels.read(cx).has_hand(cx)));
    assert!(
        !stand
            .panels
            .update(cx, |panels, cx| panels.give_up_hand(cx))
    );
}

#[gpui::test]
fn shift_keeps_the_first_direction_and_command_takes_the_root(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::piano, 8);
    let from = zone_at(cx, 8).center();
    let at = from + point(px(28.), px(0.));
    let modifiers = Modifiers {
        platform: true,
        shift: true,
        ..Modifiers::none()
    };
    cx.simulate_mouse_down(from, MouseButton::Left, modifiers);
    cx.simulate_mouse_move(at, MouseButton::Left, modifiers);
    cx.simulate_mouse_move(
        at - point(px(0.), px(55.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    paint(cx);
    let zone = seen(&stand, cx);
    assert_eq!(
        (zone.keys, zone.root, zone.velocities),
        ((62, 73), 67, (44, 87))
    );
    let_go(cx, at - point(px(0.), px(55.)));
}

#[gpui::test]
fn a_side_cannot_cross_the_other(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::piano, 8);
    let high = center(cx, "mapping-grip-60120");
    let at = pull(cx, high, (-400., 0.));
    assert_eq!(seen(&stand, cx).keys, (60, 60));
    assert!(stand.told().iter().any(|event| matches!(
        event, PanelEvent::HoldZone(_, zone) if zone.keys == (60, 60)
    )));
    escape(&stand, cx);
    let_go(cx, at);
    let low = center(cx, "mapping-grip-60121");
    let at = pull(cx, low, (0., -240.));
    assert_eq!(seen(&stand, cx).velocities, (87, 87));
    let_go(cx, at);
}

#[gpui::test]
fn two_zones_on_one_place_can_both_be_chosen(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::stacked, 8);
    let front = zone_at(cx, 8);
    let back = zone_at(cx, 20);
    assert_eq!(back.right() - front.right(), px(5.));
    let outside = point(back.right() - px(2.), back.bottom() - px(2.));
    cx.simulate_click(outside, Modifiers::none());
    paint(cx);
    assert_eq!(stand.open(cx).chosen, Some(20));
    let front = zone_at(cx, 20);
    assert_eq!(zone_at(cx, 8).right() - front.right(), px(5.));
    give_the_keys(&stand, cx);
    cx.simulate_keystrokes("left");
    assert_eq!(stand.open(cx).chosen, Some(8));
    cx.simulate_keystrokes("right");
    assert_eq!(stand.open(cx).chosen, Some(20));
    cx.simulate_keystrokes("delete");
    assert!(matches!(stand.told().as_slice(), [PanelEvent::Remove(id)] if id.raw() == 20));
}

#[gpui::test]
fn a_zone_inside_a_larger_zone_can_be_clicked(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        data.turns.clear();
        data.zones.truncate(3);
        data.zones[0].zone.keys = (36, 39);
        data.zones[1].zone.keys = (55, 62);
        data.zones[1].zone.velocities = (40, 90);
        data.zones[2].zone.keys = (40, 80);
        data.zones[2].zone.velocities = (1, 127);
    });
    for chosen in [Some(3), None] {
        stand.show(
            cx,
            Open {
                chosen,
                ..example::mapped(3)
            },
        );
        let inside = zone_at(cx, 2).center();
        assert!(zone_at(cx, 3).contains(&inside));
        cx.simulate_click(inside, Modifiers::none());
        paint(cx);
        assert_eq!(stand.open(cx).chosen, Some(2), "{chosen:?}");
    }
}

#[gpui::test]
fn the_map_and_page_tabs_keep_their_arrows_beside_the_presets(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::kit, 1);
    crate::effect_panel::tests::click(cx, "preset-name");
    paint(cx);
    assert!(stand.read(cx, |panel, _| panel.is_browsing()));
    let panel = stand.panel(cx);
    let (map, pages) = cx.read(|cx| {
        let panel = panel.read(cx);
        let map = panel.numbers(cx).stop_focus(FIELD, cx);
        let pages = panel.parameters.read(cx).stop_focus(n!("Page").0, cx);
        (map, pages)
    });
    let tab_to = |cx: &mut VisualTestContext, stop: gpui::FocusHandle| {
        for _ in 0..40 {
            if cx.update(|w, _| stop.is_focused(w)) {
                return;
            }
            cx.simulate_keystrokes("tab");
            paint(cx);
        }
        panic!("Tab did not reach the stop");
    };
    tab_to(cx, map);
    cx.simulate_keystrokes("right");
    paint(cx);
    assert_eq!(stand.open(cx).chosen, Some(2));

    tab_to(cx, pages);
    cx.simulate_keystrokes("right");
    paint(cx);
    assert_eq!(stand.open(cx).page, MODULATION);
}

fn many(data: &mut PanelData) {
    example::kit(data);
    let one = &data.zones[0];
    data.zones = (0..128)
        .map(|key: u8| {
            let mut view = one.clone();
            view.id = ZoneId::from_raw(u128::from(key) + 1);
            view.zone.root = key;
            view.zone.keys = (key, key);
            view
        })
        .collect();
}

fn hear(stand: &Stand, view: View, cx: &mut VisualTestContext) {
    let heard = stand.read(cx, |panel, cx| panel.parameters.read(cx).values().clone());
    let news = News {
        ask: &Plays(view),
        ..News::quiet(&heard)
    };
    stand
        .panels
        .update(cx, |panels, cx| panels.hear(7, &news, cx));
    cx.run_until_parked();
    cx.update(|w, cx| w.draw(cx).clear(cx));
}

#[gpui::test]
fn a_hundred_and_twenty_eight_zones_rest(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, many, 37);
    let counts = |cx: &VisualTestContext| [0, 1, 2, 3].map(|n| made(&stand, n, cx));
    let before = counts(cx);
    assert!(before.iter().all(|&count| count > 0));
    assert_eq!(map_keys(&stand, cx).from, 36);
    let mut view = notes(&[(39, 100, 0.5)]);
    view.voices[0].as_mut().unwrap().key = 38;
    hear(&stand, view, cx);
    let [grid, chosen, light, keyboard] = before;
    assert_eq!(counts(cx), [grid, chosen, light + 1, keyboard + 1]);

    let rests = counts(cx);
    let notified = std::rc::Rc::new(Cell::new(0));
    let observe = notified.clone();
    let live = stand.read(cx, |panel, _| panel.family.as_ref().unwrap().1.clone());
    cx.update(|_, cx| {
        cx.observe(&live, move |_, _| observe.set(observe.get() + 1))
            .detach();
    });
    for frame in 101..111 {
        let voice = view.voices[0].as_mut().unwrap();
        voice.frame = frame;
        voice.level = 0.501;
        hear(&stand, view, cx);
    }
    assert_eq!(
        (counts(cx), notified.get()),
        (rests, 0),
        "frame and fractions smaller than a light step do not ask for a picture"
    );
    hear(&stand, View::SILENT, cx);
    assert_eq!(counts(cx), [grid, chosen, light + 2, keyboard + 2]);

    let rests = counts(cx);
    let before = notified.get();
    let mut outside = notes(&[(1, 300, 1.)]);
    outside.voices[0].as_mut().unwrap().key = 0;
    hear(&stand, outside, cx);
    for _ in 0..10 {
        hear(&stand, View::SILENT, cx);
    }
    assert_eq!(
        (counts(cx), notified.get()),
        (rests, before),
        "a voice off the map and silence stay at rest"
    );
}

#[gpui::test]
fn the_keyboard_scrolls_one_octave_and_reveals_the_chosen_zone(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, many, 37);
    let wheel_at = |cx: &mut VisualTestContext, position, delta, modifiers| {
        cx.simulate_event(ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(delta),
            modifiers,
            ..ScrollEvent::default()
        });
        paint(cx);
    };
    let wheel = |cx: &mut VisualTestContext, delta, modifiers| {
        let position = zone_at(cx, 50).center();
        wheel_at(cx, position, delta, modifiers);
    };
    assert!(place(cx, "mapping-earlier").is_some());
    assert!(place(cx, "mapping-later").is_some());
    wheel(cx, point(px(-20.), px(0.)), Modifiers::none());
    assert_eq!(map_keys(&stand, cx).from, 48);
    wheel(
        cx,
        point(px(0.), px(20.)),
        Modifiers {
            shift: true,
            ..Modifiers::none()
        },
    );
    assert_eq!(map_keys(&stand, cx).from, 36);
    // A grip leaves the way that it does not use to the keyboard.
    for (way, from) in [(-20., 48), (20., 36)] {
        let grip = zone_at(cx, 50).center();
        cx.simulate_click(grip, Modifiers::none());
        paint(cx);
        let grip = center(cx, "mapping-grip-60121");
        stand.told();
        wheel_at(cx, grip, point(px(way), px(0.)), Modifiers::none());
        assert_eq!(map_keys(&stand, cx).from, from);
        assert!(stand.told().is_empty());
    }
    let earlier = center(cx, "mapping-earlier");
    cx.simulate_click(earlier, Modifiers::none());
    paint(cx);
    assert_eq!(map_keys(&stand, cx).from, 24);
    stand.show(cx, example::mapped(128));
    let keys = map_keys(&stand, cx);
    assert_eq!((keys.from, keys.count), (72, 56));
    assert!(place(cx, "mapping-later").is_none());
    assert!(zone_at(cx, 128).size.width > px(1.));
}

#[gpui::test]
fn a_zone_as_small_as_can_be_still_has_a_body(cx: &mut TestAppContext) {
    fn small(data: &mut PanelData) {
        example::kit(data);
        data.zones[2].zone.velocities = (64, 64);
    }
    let (stand, cx) = open_map(cx, LARGE, small, 3);
    let at = zone_at(cx, 3).center();
    let end = pull(cx, at, (14., 0.));
    let zone = seen(&stand, cx);
    assert_eq!((zone.keys, zone.velocities), ((39, 39), (64, 64)));
    let_go(cx, end);
}

#[gpui::test]
fn a_zone_in_the_hand_keeps_the_recording_that_was_open(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::piano, 17);
    let at = zone_at(cx, 8).center();
    let end = pull(cx, at, (14., 0.));
    let_go(cx, end);
    assert_eq!(stand.open(cx).chosen, Some(17));
    let other = zone_at(cx, 9).center();
    cx.simulate_click(other, Modifiers::none());
    assert_eq!(stand.open(cx).chosen, Some(9));
}

#[test]
fn a_zone_over_all_keys_leaves_the_keyboard_where_it_is() {
    assert_eq!(reveal((0, 127), 36), 36);
    assert_eq!(reveal((60, 127), 36), 60);
    assert_eq!(reveal((0, 50), 36), 0);
}

#[gpui::test]
fn a_friend_removes_the_zone_that_is_shown(cx: &mut TestAppContext) {
    let (mut stand, cx) = open_map(cx, LARGE, example::kit, 2);
    let from = zone_at(cx, 2).center();
    let to = pull(cx, from, (14., 0.));
    assert!(matches!(stand.told().as_slice(), [PanelEvent::HoldZone(id, _)] if id.raw() == 2));
    stand.change(cx, |data| {
        data.zones.remove(1);
    });
    assert_eq!(stand.open(cx).chosen, Some(3));
    let_go(cx, to);
    assert!(matches!(stand.told().as_slice(), [PanelEvent::DropZones]));
    assert_eq!(seen(&stand, cx).keys, (38, 38));
}

#[gpui::test]
fn each_zone_of_a_kit_can_be_taken(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (stand, cx) = open_map(cx, layout, example::kit, 1);
        for id in 1..=16 {
            let middle = zone_at(cx, id).center();
            cx.simulate_click(middle, Modifiers::none());
            paint(cx);
            assert_eq!(stand.open(cx).chosen, Some(id), "{layout:?}");
            // Now it has grips. Taking the middle must still move the whole one.
            let at = pull(cx, middle, (14., 0.));
            let key = stand.data.zones[id as usize - 1].zone.root + 1;
            let holds = stand.told();
            assert!(
                matches!(holds.as_slice(), [PanelEvent::HoldZone(taken, zone)]
                if taken.raw() == id && zone.keys == (key, key)),
                "{id}: {holds:?}"
            );
            escape(&stand, cx);
            let_go(cx, at);
            stand.told();
        }
    }
}

fn picture(stand: &Stand, cx: &VisualTestContext, n: usize) -> Vec<drawing::Shape> {
    stand.read(cx, |panel, cx| {
        let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
        let mut pictures =
            family::live::Alive::pictures(shown.own::<Sounding>(), &shown, LARGE_PAGE);
        let picture = pictures.swap_remove(n);
        (picture.draw)(bounds(picture.at))
    })
}

#[gpui::test]
fn who_cuts_off_whom_is_seen(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::kit, 7);
    let ink: gpui::Background = look::signal(true, CHOKE).into();
    let bright = |cx: &VisualTestContext, picture_at| {
        picture(&stand, cx, picture_at)
            .iter()
            .filter(|shape| shape.1 == ink)
            .count()
    };
    assert_eq!(bright(cx, 0), 4, "the other hats have the same edge");
    assert_eq!(bright(cx, 1), 0, "the selected hat keeps its green edge");
    for id in [6, 7, 8, 9, 11] {
        assert!(place(cx, format!("mapping-choke-{id}")).is_some());
    }
    stand.show(cx, example::mapped(2));
    assert_eq!(bright(cx, 0), 0, "the side stick has no choke group");
    let middle = zone_at(cx, 7).center();
    cx.simulate_mouse_move(middle, MouseButton::Left, Modifiers::none());
    paint(cx);
    assert_eq!(bright(cx, 0), 5, "pointing at a hat marks its group");
}

#[gpui::test]
fn a_broken_zone_shows_its_reason_beside_layer_fade(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::sampler::mapping::mapping_tests::a_broken_zone_shows_its_reason_beside_layer_fade";
    if !in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    let (mut stand, cx) = open_map(cx, LARGE, example::kit, 7);
    let ink: gpui::Background = look::signal(true, look::GOLD).into();
    assert!(picture(&stand, cx, 1).iter().all(|shape| shape.1 != ink));
    for (state, words) in [
        (FileState::Damaged, t!("This file cannot be read")),
        (FileState::Missing, t!("Waiting for sample")),
        (
            FileState::Unsupported("Audio files can't be read on Linux yet."),
            t!("Audio files can't be read on Linux yet."),
        ),
    ] {
        stand.change(cx, |data| {
            data.zones[6].state = state;
            data.zones[6].name = "A very long name for the second closed hi-hat".repeat(6);
        });
        assert!(picture(&stand, cx, 1).iter().any(|shape| shape.1 == ink));
        let reason = place(cx, "mapping-file-reason").unwrap();
        let fade = place(cx, "mapping-layer-fade").unwrap();
        let zone = zone_at(cx, 7);
        assert!(zone.size.width < px(56.));
        assert!(reason.right() <= fade.left() - px(11.));
        assert!(reason.size.width > px(0.));
        assert!(reason.size.width * 1.05 < px(FADE_LEFT - LINE_LEFT - 12.));
        cx.simulate_accessibility_activation();
        let tree: serde_json::Value = cx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
            serde_json::from_str(&w.debug_a11y_tree_json().unwrap()).unwrap()
        });
        let mut says = tree["nodes"]
            .as_object()
            .unwrap()
            .values()
            .filter_map(|node| node["aria"]["label"].as_str());
        let name = stand.data.zones[6].name.as_str();
        assert!(
            says.any(|label| label.starts_with(name) && label.ends_with(words)),
            "{words}"
        );
    }
}

#[gpui::test]
fn layer_fade_can_be_reached_without_a_zone(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(
        cx,
        LARGE,
        |data| {
            data.zones.clear();
            data.turns.clear();
        },
        1,
    );
    assert!(place(cx, "mapping-layer-fade").is_some());
    let panel = stand.panel(cx);
    let is_focused = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| panel.read(cx).parameters.read(cx).focused(w) == Some(LAYER_FADE))
    };
    let mut stops = 0;
    while !is_focused(cx) {
        stops += 1;
        assert!(stops < 40, "Tab never stops at Layer Fade");
        cx.simulate_keystrokes("tab");
        paint(cx);
    }
    cx.update(|w, cx| panel.update(cx, |panel, cx| panel.search(w, cx)));
    paint(cx);
    assert!(place(cx, "mapping-layer-fade").is_none());
}

#[gpui::test]
fn a_zone_shows_nothing_of_its_neighbour_in_the_same_file(cx: &mut TestAppContext) {
    let (stand, _) = open_map(cx, LARGE, example::kit, 7);
    for zone in &stand.data.zones {
        for wide in [8., 12., 60.] {
            let wave = art::Waves::default().of(zone, wide).unwrap().values;
            let [first, .., last] = &wave[..] else {
                panic!("a wave has more than two columns");
            };
            assert!(*last < 0.7 * first, "{} at {wide}: {wave:?}", zone.name);
        }
    }
}

/// Peaks stand for 256 frames or more, and a hit beside a zone can lie in the same ones.
#[gpui::test]
fn a_silent_zone_shows_no_hit_that_lies_beside_it(cx: &mut TestAppContext) {
    use moss_project_session::Peaks;
    let (stand, _) = open_map(cx, LARGE, example::kit, 7);
    let mut view = stand.data.zones[0].clone();
    for (hit, zone) in [
        (90, 100..200),
        (210, 100..200),
        (990, 1_000..9_000),
        (9_010, 1_000..9_000),
    ] {
        let mut samples = vec![0.; 2 * 20_000];
        samples[2 * hit] = 1.;
        let mut peaks = Peaks::new();
        peaks.append(&samples).unwrap();
        view.samples = Some(samples.into());
        view.peaks = Some(Arc::new(peaks));
        (view.zone.start, view.zone.end) = (zone.start, zone.end);
        for wide in [8., 60.] {
            let wave = art::Waves::default().of(&view, wide).unwrap().values;
            assert!(wave.iter().all(|it| *it == 0.), "{hit} at {wide}: {wave:?}");
        }
        // A hit inside is seen, also in the same block.
        view.zone.start = hit as u64 - 10;
        view.zone.end = zone.end.max(hit as u64 + 10);
        let wave = art::Waves::default().of(&view, 8.).unwrap().values;
        assert!(wave.contains(&1.), "{hit}: {wave:?}");
    }
}

fn fade_lines(stand: &Stand, cx: &VisualTestContext, picture_at: usize) -> Vec<drawing::Shape> {
    let ink: gpui::Background = look::signal(true, 0xabc698).into();
    picture(stand, cx, picture_at)
        .into_iter()
        .filter(|shape| shape.1 == ink)
        .collect()
}

#[gpui::test]
fn layer_fade_draws_only_where_two_zones_meet_on_a_key(cx: &mut TestAppContext) {
    let (mut stand, cx) = open_map(cx, LARGE, example::piano, 8);
    assert_eq!(fade_lines(&stand, cx, 1).len(), 4);
    stand.change(cx, |data| data.zones[6].zone.velocities.1 -= 1);
    assert_eq!(fade_lines(&stand, cx, 1).len(), 2);
    stand.change(cx, |data| {
        data.values.insert(LAYER_FADE, 0.);
    });
    assert!(fade_lines(&stand, cx, 1).is_empty());
}

#[gpui::test]
fn the_fades_end_where_the_sampler_renders_silence_and_full_gain(cx: &mut TestAppContext) {
    const TONES: [f64; 2] = [400., 700.];
    const BLOCK: usize = 480;
    let (stand, cx) = open_map(
        cx,
        LARGE,
        |data| {
            example::kit(data);
            data.zones.truncate(2);
            data.values.extend([(LAYER_FADE, 16.), (VELOCITY, 0.)]);
            for (i, zone) in data.zones.iter_mut().enumerate() {
                let (samples, peaks) =
                    example::sound(0.1, |t, _| 0.25 * (TAU * TONES[i] * t).sin());
                zone.zone = Zone::new(FileHash([i as u8 + 1; 32]), samples.len() as u64 / 2);
                zone.zone.keys = (60, 60);
                zone.zone.velocities = [(1, 64), (65, 127)][i];
                zone.samples = Some(samples);
                zone.peaks = Some(peaks);
            }
        },
        1,
    );
    let samples: Vec<_> = stand
        .data
        .zones
        .iter()
        .map(|view| {
            (
                Recording::new(view.id, view.zone),
                view.samples.clone().unwrap(),
            )
        })
        .collect();
    let knobs: Vec<_> = stand
        .data
        .values
        .iter()
        .map(|(&id, &value)| (id, value))
        .collect();
    let render = |velocity: u8| {
        let (mut sampler, _) =
            moss_project_session::sampler::create(SAMPLE_RATE, &knobs, samples.clone());
        let event = [NoteEvent {
            offset: 0,
            key: 60,
            kind: NoteKind::On {
                velocity: f32::from(velocity) / 127.,
            },
        }];
        let mut transport = Transport {
            playing: false,
            bpm: 120.,
            position_beats: 0.,
            time_signature: (4, 4),
            bar_start_beats: 0.,
            bar: 0,
            position_samples: 0,
            continuous_samples: 0,
            loop_beats: None,
        };
        let mut left = [0.; BLOCK];
        for block in 0..4 {
            left.fill(0.);
            let events = if block == 0 { &event[..] } else { &[] };
            sampler.process(
                &transport,
                events,
                Instant::now(),
                &mut left,
                &mut [0.; BLOCK],
            );
            transport.position_samples += BLOCK as i64;
        }
        TONES.map(|hz| {
            let (sin, cos) = left
                .iter()
                .enumerate()
                .fold((0., 0.), |(sin, cos), (i, &x)| {
                    let (s, c) = (TAU * hz * i as f64 / SAMPLE_RATE).sin_cos();
                    (sin + f64::from(x) * s, cos + f64::from(x) * c)
                });
            2. * sin.hypot(cos) / BLOCK as f64
        })
    };
    let reference = [render(1)[0], render(127)[1]];
    assert!(reference.iter().all(|&gain| gain > 0.1));
    let heard = |v| {
        let [soft, hard] = render(v);
        [soft / reference[0], hard / reference[1]]
    };
    let map = Map {
        lowest: 36,
        small: false,
    };
    let velocity = |y| (0.5 + (map.foot() - f32::from(y)) / map.step()).round() as u8;
    for (layer, picture_at) in [(0, 1), (1, 0)] {
        let lines: Vec<_> = fade_lines(&stand, cx, picture_at)
            .iter()
            .map(|shape| {
                let mut ends: Vec<_> = drawing::places(shape)
                    .into_iter()
                    .map(|at| velocity(at.y))
                    .collect();
                ends.sort_unstable();
                (*ends.first().unwrap(), *ends.last().unwrap())
            })
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], lines[1]);
        let (low, high) = lines[0];
        let [full, silent] = if layer == 0 { [low, high] } else { [high, low] };
        assert!((heard(full)[layer] - 1.).abs() < 0.003, "{layer} at {full}");
        assert!(heard(silent)[layer] < 0.003, "{layer} at {silent}");
        let middle = heard(u8::midpoint(low, high)).map(|gain| gain * gain);
        assert!(
            middle.iter().all(|power| (power - 0.5).abs() < 0.04),
            "{middle:?}"
        );
        assert!((middle.iter().sum::<f64>() - 1.).abs() < 0.003);
        for just_inside in [low + 1, high - 1] {
            let gain = heard(just_inside)[layer];
            assert!(
                gain > 0.01 && gain < 0.99,
                "{layer} at {just_inside}: {gain}"
            );
        }
    }
}

#[gpui::test]
fn the_keyboard_plays_the_key_and_velocity_under_the_pointer(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (stand, cx) = open_map(cx, layout, example::piano, 8);
        let b = place(cx, "mapping-keys").unwrap();
        let keys = map_keys(&stand, cx);
        for key in [36, 37] {
            let rect = cx
                .update(|w, _| drawing::made_for(w.scale_factor(), || keys.place(b, key).unwrap()));
            for (part, velocity) in [(0.01, 1), (0.5, 64), (0.999, 127)] {
                let at = point(rect.left() + px(1.), rect.top() + rect.size.height * part);
                cx.simulate_click(at, Modifiers::none());
                assert!(matches!(
                    stand.told().as_slice(),
                    [PanelEvent::Play(_, struck, Some(v)), PanelEvent::Release(_, released)]
                    if (*struck, *released, *v) == (key, key, velocity)
                ));
            }
        }
        let c = point(b.left() + px(12.), b.top() + px(0.2));
        let sharp = point(b.left() + px(24.), b.top() + b.size.height * 0.58 - px(0.5));
        let d = point(b.left() + px(36.), b.bottom() - px(0.1));
        let button = MouseButton::Left;
        let none = Modifiers::none();
        cx.simulate_mouse_down(c, button, none);
        assert!(matches!(
            stand.told().as_slice(),
            [PanelEvent::Play(_, 36, Some(1))]
        ));
        cx.simulate_mouse_move(sharp, button, none);
        assert!(matches!(stand.told().as_slice(),
            [PanelEvent::Release(_, 36), PanelEvent::Play(_, 37, Some(velocity))]
            if *velocity >= 122));
        cx.simulate_mouse_move(d, button, none);
        assert!(matches!(
            stand.told().as_slice(),
            [
                PanelEvent::Release(_, 37),
                PanelEvent::Play(_, 38, Some(127))
            ]
        ));
        let_go(cx, d);
        assert!(matches!(
            stand.told().as_slice(),
            [PanelEvent::Release(_, 38)]
        ));
    }
}

#[gpui::test]
fn a_released_key_needs_a_new_press_to_play_again(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::piano, 8);
    let b = place(cx, "mapping-keys").unwrap();
    let key = |x| point(b.left() + px(x), b.bottom() - px(2.));
    let (c, d) = (key(12.), key(36.));
    let button = MouseButton::Left;
    let none = Modifiers::none();
    cx.simulate_mouse_down(c, button, none);
    assert!(matches!(
        stand.told().as_slice(),
        [PanelEvent::Play(_, 36, _)]
    ));
    let panel = stand.panel(cx);
    cx.update(|w, cx| panel.update(cx, |panel, cx| panel.search(w, cx)));
    paint(cx);
    assert!(matches!(
        stand.told().as_slice(),
        [PanelEvent::Release(_, 36)]
    ));
    cx.simulate_mouse_move(d, button, none);
    let_go(cx, d);
    assert!(stand.told().is_empty());
    cx.simulate_click(d, none);
    assert!(matches!(
        stand.told().as_slice(),
        [PanelEvent::Play(_, 38, _), PanelEvent::Release(_, 38)]
    ));
}

#[gpui::test]
fn the_root_moves_without_moving_the_zone(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::piano, 17);
    let from = center(cx, "mapping-root");
    let to = pull(cx, from, (24., 0.));
    let changed = seen(&stand, cx);
    assert_eq!(
        (changed.root, changed.keys, changed.velocities),
        (67, (60, 71), (44, 87))
    );
    assert_eq!(
        stand.open(cx).chosen,
        Some(17),
        "the recording still takes turns"
    );
    let_go(cx, to);
    assert!(
        stand.told().iter().any(|event| matches!(
            event, PanelEvent::Zone(id, zone) if id.raw() == 8 && zone.root == 67
        )),
        "root is written to the zone that plays all three recordings"
    );
}

#[gpui::test]
fn a_recording_that_takes_turns_lights_its_zone(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::piano, 17);
    let mut view = notes(&[(17, 100, 0.75)]);
    view.voices[0].as_mut().unwrap().key = 66;
    let keyboard = picture(&stand, cx, 3).len();
    hear(&stand, view, cx);
    let light = picture(&stand, cx, 2);
    let edge: gpui::Background = look::signal(true, 0xc1f49a).into();
    assert!(
        light.iter().any(|shape| shape.1 == edge),
        "the open zone is lit by its alternate"
    );
    assert_eq!(
        picture(&stand, cx, 3).len(),
        keyboard + 1,
        "the key also has an illuminated face"
    );
}

#[gpui::test]
fn mapping_controls_survive_a_display_without_retina(cx: &mut TestAppContext) {
    let looks = zone_tests::looks();
    let device = Face::Instrument(Instrument::Sampler);
    homes::nothing_vanishes_without_retina(device, &SAMPLER, &looks, cx);
}

#[gpui::test]
fn a_key_sounds_until_the_hand_lets_go_of_it_anywhere(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::piano, 8);
    let b = place(cx, "mapping-keys").unwrap();
    let at = map_keys(&stand, cx).place(b, 37).unwrap().center();
    let away = b.origin - point(px(0.), px(60.));
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    assert!(matches!(
        stand.told().as_slice(),
        [PanelEvent::Play(_, 37, Some(_))]
    ));
    cx.simulate_mouse_move(away, MouseButton::Left, none);
    assert!(stand.told().is_empty());
    cx.simulate_mouse_up(away, MouseButton::Left, none);
    assert!(matches!(
        stand.told().as_slice(),
        [PanelEvent::Release(_, 37)]
    ));
}

#[gpui::test]
fn a_window_that_closes_lets_go_of_its_key(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::piano, 8);
    let b = place(cx, "mapping-keys").unwrap();
    let at = map_keys(&stand, cx).place(b, 37).unwrap().center();
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    assert!(matches!(
        stand.told().as_slice(),
        [PanelEvent::Play(_, 37, _)]
    ));
    let slot = stand.data.slot;
    stand.panels.update(cx, |panels, cx| panels.close(slot, cx));
    assert_eq!(
        stand.told(),
        [PanelEvent::StopSample(slot), PanelEvent::Release(slot, 37)]
    );
    cx.simulate_mouse_up(at, MouseButton::Left, none);
    assert!(stand.told().is_empty());
}

#[gpui::test]
fn a_quick_tap_lets_go_of_its_key(cx: &mut TestAppContext) {
    let (stand, cx) = open_map(cx, LARGE, example::piano, 8);
    let b = place(cx, "mapping-keys").unwrap();
    let at = map_keys(&stand, cx).place(b, 37).unwrap().center();
    crate::effect_panel::tests::tap(cx, at);
    assert!(matches!(
        stand.told().as_slice(),
        [PanelEvent::Play(_, 37, _), PanelEvent::Release(_, 37)]
    ));
}
