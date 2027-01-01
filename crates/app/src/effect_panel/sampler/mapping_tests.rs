//! What can be reached on the map and what it says of the Sampler's sound.

use super::*;
use crate::effect_panel::family::homes::{self, Look};
use crate::effect_panel::sampler::ends_tests::escape;
use crate::effect_panel::sampler::heard::{Plays, notes};
use crate::effect_panel::sampler::tests::{SIZES, Stand, let_go, paint, place, pull};
use crate::effect_panel::sampler::wave_tests::made;
use crate::effect_panel::tests::center;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use moss_project_session::sampler::layer_gain;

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

#[test]
fn the_fades_end_where_the_engine_reaches_silence_and_full_gain() {
    let velocities = (44, 87);
    for width in [2., 7.5, 16., 40.] {
        for upper in [false, true] {
            let (silent, full) = art::fade_ends(velocities, [true, true], upper, width).unwrap();
            let towards = |v: u8| if upper { v - 1 } else { v + 1 };
            let gain = |v| layer_gain(v, velocities, [true, true], width);
            assert_eq!(gain(silent), 0., "{width}, {upper}");
            assert_eq!(gain(full), 1., "{width}, {upper}");
            let after = gain(towards(silent));
            let before = gain(if upper { full + 1 } else { full - 1 });
            assert!(
                0. < after && after < 1. && 0. < before && before < 1.,
                "{width}, {upper}"
            );
        }
    }
}

#[gpui::test]
fn layer_fade_draws_only_where_two_zones_meet_on_a_key(cx: &mut TestAppContext) {
    let (mut stand, cx) = open_map(cx, LARGE, example::piano, 8);
    let ink: gpui::Background = look::signal(true, 0xabc698).into();
    let marks = |stand: &Stand, cx: &VisualTestContext| {
        picture(stand, cx, 1)
            .into_iter()
            .filter(|shape| shape.1 == ink)
            .collect::<Vec<_>>()
    };
    let first = marks(&stand, cx);
    assert_eq!(first.len(), 4);
    for shape in &first {
        let points = drawing::places(shape);
        let velocity = |y| (0.5 + (361. - f32::from(y)) * 127. / 264.).round() as u8;
        let top = points
            .iter()
            .map(|at| at.y)
            .reduce(|a, b| a.min(b))
            .unwrap();
        let foot = points
            .iter()
            .map(|at| at.y)
            .reduce(|a, b| a.max(b))
            .unwrap();
        let mut gain = [top, foot].map(|y| layer_gain(velocity(y), (44, 87), [true; 2], 16.));
        gain.sort_by(f64::total_cmp);
        assert_eq!(
            gain,
            [0., 1.],
            "the ends of the drawn line match the engine's gains"
        );
    }
    stand.change(cx, |data| data.zones[6].zone.velocities.1 -= 1);
    assert_eq!(marks(&stand, cx).len(), 2);
    stand.change(cx, |data| {
        data.values.insert(LAYER_FADE, 0.);
    });
    assert!(marks(&stand, cx).is_empty());
}

#[gpui::test]
fn the_keyboard_plays_the_key_and_velocity_under_the_pointer(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (stand, cx) = open_map(cx, layout, example::piano, 8);
        let b = place(cx, "mapping-keys").unwrap();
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
    let looks = [
        (8, example::piano as fn(&mut PanelData)),
        (7, example::kit),
        (8, example::stacked),
    ]
    .map(|(chosen, data)| Look {
        open: example::mapped(chosen),
        data: Some(data),
        ..Look::default()
    });
    let device = Face::Instrument(Instrument::Sampler);
    homes::nothing_vanishes_without_retina(device, &SAMPLER, &looks, cx);
}
