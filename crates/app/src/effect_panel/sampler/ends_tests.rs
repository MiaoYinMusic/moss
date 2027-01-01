//! What a hand pulls on the wave: the ends of a sample, its loop, and the fade.

use super::controls::{CROSSFADE, END, LOOP_END, LOOP_START, START};
use super::tests::{Stand, let_go, paint, place, pull};
use super::wave::WIDE;
use super::wave_tests::part;
use super::*;
use crate::effect_panel::tests::center;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use moss_project_model::Zone;
use moss_project_session::SAMPLE_RATE as FRAMES;
use parts::look::VIOLET;

const ID: u128 = 2;

/// A step of the wheel with the keys for zooming.
pub(super) fn zoom_at(at: Pos, cx: &mut VisualTestContext) {
    cx.simulate_event(gpui::ScrollEvent {
        position: at,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(24.))),
        modifiers: Modifiers {
            alt: cfg!(target_os = "macos"),
            control: true,
            ..Modifiers::none()
        },
        touch_phase: gpui::TouchPhase::Started,
        ..Default::default()
    });
}

#[gpui::test]
fn the_zoom_wheel_changes_the_view_at_each_grip_and_the_start_label(cx: &mut TestAppContext) {
    let (mut stand, cx) = stand(cx);
    stand.set(cx, &[(START_OFFSET, 20.)]);
    stand.told();
    for selector in [START, END, LOOP_START, LOOP_END, CROSSFADE, START_OFFSET]
        .map(|id| format!("grip-{id}"))
        .into_iter()
        .chain([format!("name-{START}")])
    {
        let frames = stand.data.zones[1].frames();
        look_at(&stand, frames as f64 * 0.5, 1., cx);
        let at = place(cx, selector.clone()).unwrap().center();
        let before = part(&stand, cx);
        zoom_at(at, cx);
        paint(cx);
        assert!(part(&stand, cx).span < before.span, "{selector}");
        assert!(stand.told().is_empty(), "{selector}");
    }
}

#[gpui::test]
fn a_press_on_the_label_of_an_end_gives_it_the_keys(cx: &mut TestAppContext) {
    let (stand, cx) = stand(cx);
    for id in [START, END] {
        let at = place(cx, format!("name-{id}")).unwrap().center();
        cx.simulate_click(at, Modifiers::none());
        paint(cx);
        let panel = stand.panel(cx);
        let focused = cx.update(|w, cx| panel.read(cx).numbers(cx).focused(w));
        assert_eq!(focused, Some(id));
    }
}

/// The second sample with room on all sides of each end.
fn stand(cx: &mut TestAppContext) -> (Stand, &mut VisualTestContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| data.zones[1].zone = zone(&data.zones[1]));
    stand.told();
    (stand, cx)
}

fn zone(view: &ZoneView) -> Zone {
    Zone {
        start: 24_000,
        end: 182_400,
        sustain: Some((72_000, 144_000)),
        crossfade: 14_400,
        ..view.zone
    }
}

pub(super) fn grip(cx: &mut VisualTestContext, id: u16) -> Pos {
    center(cx, format!("grip-{id}").leak())
}

/// With this frame in the middle, so many times closer than the whole file.
fn look_at(stand: &Stand, frame: f64, closer: f64, cx: &mut VisualTestContext) {
    let view = stand.data.zones[1].clone();
    stand.panel(cx).update(cx, |panel, cx| {
        panel.tell(cx, |own: &mut live::Sounding| {
            own.zoom.look_at(&view, frame, closer)
        });
        panel.follow_notes(cx);
    });
    paint(cx);
}

/// The frame that stands for this number.
fn frame_of(zone: &Zone, id: u16) -> u64 {
    let (from, to) = zone.sustain.unwrap();
    match id {
        START => zone.start,
        END => zone.end,
        LOOP_START => from,
        LOOP_END => to,
        _ => to - zone.crossfade,
    }
}

fn last_held(stand: &Stand) -> Option<Zone> {
    stand
        .told()
        .into_iter()
        .rev()
        .find_map(|event| match event {
            PanelEvent::HoldZone(id, zone) if id.raw() == ID => Some(zone),
            _ => None,
        })
}

pub(super) fn escape(stand: &Stand, cx: &mut VisualTestContext) {
    assert!((stand.panels).update(cx, |panels, cx| panels.escape(cx)));
    paint(cx);
}

#[gpui::test]
fn the_grip_stays_under_the_hand(cx: &mut TestAppContext) {
    let (stand, cx) = stand(cx);
    let old = stand.data.zones[1].zone;
    for id in [START, END, LOOP_START, LOOP_END, CROSSFADE] {
        for closer in [1., 6., 400.] {
            look_at(&stand, frame_of(&old, id) as f64, closer, cx);
            for by in [-38., -7., 3., 12., 40.] {
                let from = grip(cx, id);
                let to = pull(cx, from, (by, 4.));
                let now = grip(cx, id);
                let case = format!("{id} at {closer}, pulled by {by}");
                assert!(
                    (now.x - to.x).abs() <= px(0.9),
                    "{case}: {now:?} and {to:?}"
                );
                // What sounds is what lies there in the picture.
                let held = last_held(&stand).unwrap_or_else(|| panic!("{case} is not heard"));
                let wave = place(cx, "wave").unwrap();
                let there = part(&stand, cx).frame_at(f32::from(now.x - wave.left()));
                let point = part(&stand, cx).span / f64::from(WIDE);
                let heard = frame_of(&held, id) as f64;
                assert!(
                    (heard - there).abs() <= point.max(1.),
                    "{case}: {heard} and {there}"
                );
                escape(&stand, cx);
                let_go(cx, to);
                assert_eq!(stand.told(), [PanelEvent::DropZones], "{case}");
                assert!((grip(cx, id).x - from.x).abs() < px(0.01), "{case}");
            }
        }
    }
}

/// Backwards a note begins at the end, and the offset counts from there.
#[gpui::test]
fn the_offset_stays_under_the_hand_in_both_directions(cx: &mut TestAppContext) {
    let (mut stand, cx) = stand(cx);
    stand.set(cx, &[(START_OFFSET, 30.)]);
    for reverse in [false, true] {
        stand.change(cx, |data| data.zones[1].zone.reverse = reverse);
        let Zone { start, end, .. } = stand.data.zones[1].zone;
        let [start, end] = [start, end].map(|frame| frame as f64);
        for by in [-60., 35.] {
            let from = grip(cx, START_OFFSET);
            let to = pull(cx, from, (by, 3.));
            let now = grip(cx, START_OFFSET);
            let case = format!("reverse {reverse}, pulled by {by}");
            assert!(
                (now.x - to.x).abs() <= px(0.9),
                "{case}: {now:?} and {to:?}"
            );
            let wave = place(cx, "wave").unwrap();
            let there = part(&stand, cx).frame_at(f32::from(now.x - wave.left()));
            let late = stand.panel_value(START_OFFSET, cx) / 100. * (end - start);
            let first = if reverse { end - late } else { start + late };
            assert!((there - first).abs() < 250., "{case}: {there} and {first}");
            let_go(cx, to);
        }
    }
}

#[gpui::test]
fn a_hand_that_lets_go_writes_what_was_heard(cx: &mut TestAppContext) {
    let (stand, cx) = stand(cx);
    let from = grip(cx, LOOP_END);
    let to = pull(cx, from, (-25., 0.));
    let held = last_held(&stand).unwrap();
    assert!(held.sustain.unwrap().1 < 144_000);
    let_go(cx, to);
    let id = ZoneId::from_raw(ID);
    assert_eq!(stand.told(), [PanelEvent::Zone(id, held)]);
    // Who takes it and does not move writes nothing.
    let at = grip(cx, START);
    pull(cx, at, (0., 0.));
    let_go(cx, at);
    assert_eq!(stand.told(), []);
}

#[gpui::test]
fn with_option_both_ends_go_as_far_as_there_is_room(cx: &mut TestAppContext) {
    let (stand, cx) = stand(cx);
    let old = stand.data.zones[1].zone;
    for (id, by, way) in [
        (LOOP_START, 20., None),
        (LOOP_END, -4000., Some(-48_000)),
        (START, -10., None),
        (END, 4000., Some(19_200)),
    ] {
        let from = grip(cx, id);
        let to = from + point(px(by), px(0.));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::alt());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::alt());
        paint(cx);
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::alt());
        paint(cx);
        let told = stand.told();
        let Some(PanelEvent::Zone(_, now)) = told.last() else {
            panic!("{id}: {told:?}");
        };
        let way = way.unwrap_or((f64::from(by) * 201_600. / f64::from(WIDE)).round() as i64);
        let moved = |frame: u64| frame.saturating_add_signed(way);
        let (from, to) = old.sustain.unwrap();
        let (start, end) = match id {
            START | END => (moved(old.start), moved(old.end)),
            _ => (old.start, old.end),
        };
        let wanted = Zone {
            start,
            end,
            sustain: Some((moved(from), moved(to))),
            ..old
        };
        assert_eq!(*now, wanted, "{id}");
        // The song has not changed, so the next one begins where this one did.
        stand
            .panel(cx)
            .update(cx, |panel, cx| panel.sync_numbers(cx));
        paint(cx);
    }
}

#[gpui::test]
fn a_fade_has_no_place_back_and_forth(cx: &mut TestAppContext) {
    let (mut stand, cx) = stand(cx);
    let fade = "grip-60102";
    assert!(place(cx, fade).is_some());
    stand.change(cx, |data| data.zones[1].bounce = true);
    assert!(place(cx, fade).is_none());
    assert!(place(cx, "grip-60107").is_some());
    stand.change(cx, |data| data.zones[1].bounce = false);
    stand.set(cx, &[(MODE, ONE_SHOT)]);
    for id in [fade, "grip-60107", "grip-60108"] {
        assert!(place(cx, id).is_none(), "{id}: nobody hears the loop");
    }
    assert!(place(cx, "grip-60105").is_some());
}

/// Its fade lies inside, where there is always room, and a new one needs what lies before it.
#[gpui::test]
fn an_old_loop_keeps_its_fade_when_it_moves(cx: &mut TestAppContext) {
    for release in [None, Some(true)] {
        let (mut stand, cx) = stand(cx);
        stand.change(cx, |data| {
            let view = &mut data.zones[1];
            view.release = release;
            (view.zone.start, view.zone.end) = (0, 201_600);
            view.zone.sustain = Some((19_200, 201_600));
        });
        stand.told();
        let from = grip(cx, LOOP_START);
        let by = (-14_400. * f64::from(WIDE) / 201_600.) as f32;
        let to = from + point(px(by), px(0.));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        paint(cx);
        let held = last_held(&stand).unwrap();
        let start = held.sustain.unwrap().0;
        assert!(start.abs_diff(4_800) <= 1, "{start}");
        let wanted = if release.is_none() { 14_400 } else { start };
        assert_eq!(held.crossfade, wanted, "{release:?}");
        let_go(cx, to);
    }
}

#[gpui::test]
fn escape_in_a_pull_writes_nothing(cx: &mut TestAppContext) {
    let (stand, cx) = stand(cx);
    look_at(&stand, 144_000., 6., cx);
    let before = part(&stand, cx);
    let from = grip(cx, LOOP_END);
    let wave = place(cx, "wave").unwrap();
    // Beside the wave, so the wave moves as well.
    let to = pull(cx, from, (f32::from(wave.right() - from.x) + 30., 0.));
    assert!(part(&stand, cx).first > before.first);
    escape(&stand, cx);
    let_go(cx, to);
    let told = stand.told();
    assert_eq!(told.last(), Some(&PanelEvent::DropZones));
    let is_written = |event: &PanelEvent| matches!(event, PanelEvent::Zone(..));
    assert!(!told.iter().any(is_written), "{told:?}");
    assert_eq!(part(&stand, cx), before, "one looks at the same part");
    assert!((grip(cx, LOOP_END).x - from.x).abs() < px(0.01));
}

/// Both ends have no room, so no number changes while the wave moves.
#[gpui::test]
fn escape_brings_the_wave_back_also_if_nothing_was_turned(cx: &mut TestAppContext) {
    let (mut stand, cx) = stand(cx);
    stand.change(cx, |data| {
        let view = &mut data.zones[1];
        (view.zone.start, view.zone.end) = (0, view.frames());
    });
    let frames = stand.data.zones[1].frames();
    look_at(&stand, frames as f64, 6., cx);
    stand.told();
    let before = part(&stand, cx);
    let thumb = place(cx, "wave-thumb").unwrap();
    let drawn = |stand: &Stand, cx: &VisualTestContext| {
        stand.read(cx, |panel, cx| {
            let (_, live) = panel.family.as_ref().unwrap();
            live.read(cx).kept.made_of(0)
        })
    };
    let picture = drawn(&stand, cx);
    let from = grip(cx, END);
    let wave = place(cx, "wave").unwrap();
    let to = point(wave.left() - px(30.), from.y);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::alt());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::alt());
    paint(cx);
    assert!(part(&stand, cx).first < before.first);
    assert_ne!(drawn(&stand, cx), picture);
    // The next picture has the wave and its bar at the old place.
    assert!((stand.panels).update(cx, |panels, cx| panels.escape(cx)));
    assert_eq!(place(cx, "wave-thumb"), Some(thumb));
    assert_eq!(drawn(&stand, cx), picture);
    let_go(cx, to);
    assert_eq!(stand.told(), []);
    assert_eq!(part(&stand, cx), before, "one looks at the same part");
    assert!((grip(cx, END).x - from.x).abs() < px(0.01));
}

#[gpui::test]
fn a_friend_removes_the_zone_in_my_hand(cx: &mut TestAppContext) {
    let (mut stand, cx) = stand(cx);
    let from = grip(cx, START);
    let to = pull(cx, from, (30., 0.));
    stand.told();
    stand.change(cx, |data| {
        data.zones.remove(1);
    });
    assert_eq!(stand.told(), [PanelEvent::DropZones]);
    cx.simulate_mouse_move(
        to + point(px(9.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    let_go(cx, to);
    assert_eq!(stand.told(), [], "the next sample is not in the hand");
    let next = sample(&stand.data, stand.open(cx)).unwrap();
    assert_eq!(stand.own_value(START, cx), next.zone.start as f64 / FRAMES);
}

/// What a hand pulls ends in each of these, and nothing stays heard that is not written.
#[gpui::test]
fn whatever_takes_the_picture_away_ends_the_pull(cx: &mut TestAppContext) {
    type Leave = fn(&Stand, &mut VisualTestContext);
    let leaves: [(Leave, bool); 5] = [
        (
            |stand, cx| {
                let page = Open {
                    page: 1,
                    ..stand.open(cx)
                };
                stand.show(cx, page);
            },
            true,
        ),
        (|stand, cx| stand.show(cx, example::open(4)), true),
        (
            |stand, cx| stand.panels.update(cx, |panels, cx| panels.close(7, cx)),
            true,
        ),
        (|_, cx| cx.deactivate_window(), true),
        (
            |stand, cx| {
                stand
                    .panels
                    .update(cx, |panels, cx| panels.song_changed(cx))
            },
            false,
        ),
    ];
    for (n, (leave, is_written)) in leaves.into_iter().enumerate() {
        let (stand, cx) = self::stand(cx);
        let from = grip(cx, END);
        let to = pull(cx, from, (-30., 0.));
        let held = last_held(&stand).unwrap();
        leave(&stand, cx);
        cx.run_until_parked();
        let wanted = match is_written {
            true => PanelEvent::Zone(ZoneId::from_raw(ID), held),
            false => PanelEvent::DropZones,
        };
        let told = stand.told();
        let ends = |event: &&PanelEvent| {
            matches!(
                event,
                PanelEvent::Zone(..) | PanelEvent::DropZones | PanelEvent::HoldZone(..)
            )
        };
        let told: Vec<_> = told.iter().filter(ends).collect();
        assert_eq!(told, [&wanted], "{n}");
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(stand.told(), [], "{n}");
    }
}

#[gpui::test]
fn the_ends_are_one_stop_and_the_arrows_go_through_them(cx: &mut TestAppContext) {
    let (mut stand, cx) = stand(cx);
    let numbers = stand.read(cx, |panel, _| panel.numbers.clone().unwrap());
    let focused = |cx: &mut VisualTestContext| cx.update(|w, cx| numbers.read(cx).focused(w));
    let panel = stand.panel(cx);
    cx.update(|w, cx| panel.update(cx, |panel, cx| ends::focus(panel, START, w, cx)));
    paint(cx);
    for id in [LOOP_START, LOOP_END, END, END] {
        cx.simulate_keystrokes("right");
        paint(cx);
        assert_eq!(focused(cx), Some(id));
    }
    cx.simulate_keystrokes("left");
    paint(cx);
    assert_eq!(focused(cx), Some(LOOP_END));
    assert_eq!(stand.told(), []);
    // One point of the picture, and with Shift one sample.
    let mut last = 144_000;
    let point = (201_600. / f64::from(WIDE)).round() as i64;
    for (key, way) in [
        ("up", point),
        ("down", -point),
        ("shift-down", -1),
        ("shift-up", 1),
    ] {
        cx.simulate_keystrokes(key);
        paint(cx);
        let told = stand.told();
        let [PanelEvent::Zone(id, zone)] = told[..] else {
            panic!("{key}: {told:?}");
        };
        stand.change(cx, |data| {
            let view = data.zones.iter_mut().find(|view| view.id == id);
            view.unwrap().zone = zone;
        });
        let end = zone.sustain.unwrap().1;
        assert_eq!(end as i64 - last as i64, way, "{key}");
        last = end;
    }
}

/// A number can be typed or turned further than the sample goes. The next step begins at the end.
#[gpui::test]
fn a_number_beyond_the_file_comes_back_to_its_end(cx: &mut TestAppContext) {
    let (stand, cx) = stand(cx);
    let numbers = stand.read(cx, |panel, _| panel.numbers.clone().unwrap());
    numbers.update(cx, |numbers, cx| numbers.set(vec![(END, 400.)], cx));
    paint(cx);
    let told = stand.told();
    assert!(
        matches!(told[..], [PanelEvent::Zone(_, Zone { end: 201_600, .. })]),
        "{told:?}"
    );
    assert_eq!(stand.own_value(END, cx), 4.2);
    numbers.update(cx, |numbers, cx| numbers.set(vec![(START, 400.)], cx));
    paint(cx);
    let told = stand.told();
    let [PanelEvent::Zone(_, now)] = told[..] else {
        panic!("{told:?}");
    };
    assert!(now.start < now.end);
    assert_eq!(stand.own_value(START, cx), now.start as f64 / FRAMES);
}

/// A place reads as the times on the axis do, and a number alone means the same.
#[test]
fn a_place_is_typed_as_it_is_read() {
    use controls::{read_place, seconds};
    let of = |span: f64| {
        let mut part = instrument::waveform::View::whole(201_600);
        (part.first, part.span) = (171_000., span);
        part
    };
    let (far, close) = (of(20_000.), of(300.));
    assert_eq!(seconds(172_801, far), "3.600 s");
    assert_eq!(seconds(172_801, close), "3600.02 ms");
    for part in [far, close] {
        assert_eq!(read_place("3600 ms", part), Some(3.6));
        assert_eq!(read_place("3,6 s", part), Some(3.6));
        assert_eq!(read_place(" 3.6秒", part), Some(3.6));
        for wrong in ["", "here", "-1", "3 st", "NaN", "inf"] {
            assert_eq!(read_place(wrong, part), None, "{wrong}");
        }
        let said = seconds(172_801, part);
        let typed = read_place(said.split(' ').next().unwrap(), part).unwrap();
        assert!((typed * FRAMES - 172_801.).abs() < 24., "{said}");
    }
}

/// Each says where it is, beside it and in one row with the others.
#[gpui::test]
fn the_ends_say_their_names(cx: &mut TestAppContext) {
    for layout in [LARGE, LOW] {
        let (mut stand, cx) = Stand::new(cx, layout);
        stand.change(cx, |data| data.zones[1].zone = zone(&data.zones[1]));
        for id in [START, LOOP_START, LOOP_END, END] {
            let grip = grip(cx, id);
            let name = place(cx, format!("name-{id}")).unwrap_or_else(|| panic!("{id}"));
            assert!(name.size.width > px(60.), "{id}: {name:?}");
            let way = (grip.x - name.left())
                .abs()
                .min((grip.x - name.right()).abs());
            assert!(way < px(24.), "{id}: {name:?} at {grip:?}");
            assert!((grip.y - name.center().y).abs() < px(14.), "{id}");
        }
    }
}

#[gpui::test]
fn grips_make_room_for_each_other(cx: &mut TestAppContext) {
    let (mut stand, cx) = stand(cx);
    stand.change(cx, |data| {
        let zone = &mut data.zones[1].zone;
        zone.sustain = Some((72_000, 73_000));
        zone.crossfade = 400;
    });
    let all = [START, END, LOOP_START, LOOP_END, CROSSFADE, START_OFFSET];
    let places = all.map(|id| grip(cx, id));
    for (n, one) in places.iter().enumerate() {
        for other in &places[n + 1..] {
            let way = *one - *other;
            let is_apart = way.x.abs() >= px(23.9) || way.y.abs() >= px(23.9);
            assert!(is_apart, "{one:?} and {other:?}");
        }
    }
    // The one in the hand is where it belongs.
    let from = places[3];
    let home = place(cx, "wave").unwrap().top() - px(7.);
    assert!(from.y > home);
    let to = pull(cx, from, (2., 0.));
    assert!((grip(cx, LOOP_END).y - home).abs() < px(0.01));
    let_go(cx, to);
}

/// The owner of Moss looks at it with one pixel for a point.
/// From its grip to the axis, also on a display that is not sharp.
#[gpui::test]
fn the_line_that_somebody_else_holds_is_violet(cx: &mut TestAppContext) {
    let (stand, cx) = stand(cx);
    let window = cx.update(|w, _| w.window_handle());
    cx.simulate_window_scale_factor_change(window, 1.);
    let lines = |cx: &mut VisualTestContext| {
        cx.update(|w, _| {
            let quads = w.painted_quads();
            let quads = quads.iter().filter(|quad| {
                let size = quad.bounds.size;
                quad.background == VIOLET.into() && size.width.0 == 1. && size.height.0 > 200.
            });
            quads.map(|quad| quad.bounds.origin.x.0).collect::<Vec<_>>()
        })
    };
    for id in [START, LOOP_START, LOOP_END, END] {
        stand.give_to_anna(&[id], cx);
        let lines = lines(cx);
        let x = f32::from(grip(cx, id).x);
        assert!(
            matches!(lines[..], [line] if (line + 0.5 - x).abs() <= 1.),
            "{id} at {x}: {lines:?}"
        );
    }
    stand.give_to_anna(&[], cx);
    assert!(lines(cx).is_empty());
}

#[gpui::test]
fn each_line_is_seen_with_one_pixel_for_a_point(cx: &mut TestAppContext) {
    let (stand, cx) = stand(cx);
    let window = cx.update(|w, _| w.window_handle());
    cx.simulate_window_scale_factor_change(window, 1.);
    look_at(&stand, 100_000., 1., cx);
    for id in [START, END, LOOP_START, LOOP_END, CROSSFADE, START_OFFSET] {
        assert!(place(cx, format!("grip-{id}")).is_some());
    }
    let thin = cx.update(|w, _| {
        let quads = w.painted_quads();
        let sizes = quads.iter().map(|quad| quad.bounds.size);
        let is_thin = |it: f32| it > 0. && it < 1.;
        let thin = sizes.map(|it| [it.width.0, it.height.0]);
        thin.filter(|it| it.iter().any(|it| is_thin(*it))).count()
    });
    assert_eq!(thin, 0);
}

#[gpui::test]
fn another_mode_takes_the_start_of_all_slices_out_of_the_hand(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, example::slices);
    stand.show(cx, example::open(5));
    stand.told();

    let from = grip(cx, START);
    let to = pull(cx, from, (16., 0.));
    assert!(
        matches!(stand.told().last(), Some(PanelEvent::HoldZone(id, zone))
            if id.raw() == 1 && zone.start > 0)
    );
    stand.set(cx, &[(MODE, CLASSIC)]);
    assert_eq!(stand.told(), [PanelEvent::DropZones]);
    let_go(cx, to);
    assert_eq!(stand.told(), []);
}

#[gpui::test]
fn a_shifted_fade_counts_the_pull_from_its_grip(cx: &mut TestAppContext) {
    let (mut stand, cx) = stand(cx);
    for before in [2_400, 0] {
        for reverse in [false, true] {
            stand.change(cx, |data| {
                let view = &mut data.zones[1];
                let frames = view.frames();
                view.zone.start = 0;
                view.zone.end = frames;
                view.zone.reverse = reverse;
                view.zone.sustain = Some(if reverse {
                    (frames - 144_000, frames - before)
                } else {
                    (before, 144_000)
                });
            });
            stand.told();
            let from = grip(cx, CROSSFADE);
            let at = pull(cx, from, (0., 4.));
            let_go(cx, at);
            assert_eq!(stand.told(), []);

            let sign = if reverse { 1. } else { -1. };
            let to = pull(cx, from, (sign, 4.));
            let pace = part(&stand, cx).span / f64::from(WIDE);
            let held = last_held(&stand).unwrap();
            assert_eq!(held.crossfade, 14_400 + pace.round() as u64);
            assert!((grip(cx, CROSSFADE).x - from.x).abs() < px(0.01));

            if before > 0 {
                // Short enough, the fade lies before the unshifted seam again.
                let shorter = from - point(px(sign * (13_200. / pace) as f32), px(0.));
                cx.simulate_mouse_move(shorter, MouseButton::Left, Modifiers::none());
                paint(cx);
                let held = last_held(&stand).unwrap();
                assert!(held.crossfade.abs_diff(1_200) <= 1);
                let moved = f64::from((grip(cx, CROSSFADE).x - from.x) / px(-sign));
                assert!((moved * pace - 1_200.).abs() <= pace);
            }
            escape(&stand, cx);
            let_go(cx, to);
            assert_eq!(stand.told(), [PanelEvent::DropZones]);
        }
    }
}

#[gpui::test]
fn a_long_fade_leaves_start_free_to_move(cx: &mut TestAppContext) {
    let (mut stand, cx) = stand(cx);
    let second = FRAMES as u64;
    let fade = 90 * second;
    stand.change(cx, |data| {
        let mut view = example::long_take();
        // The time scale needs the length of the file, and the picture can use these peaks.
        view.peaks.clone_from(&data.zones[1].peaks);
        view.zone.sustain = Some((180 * second, 540 * second));
        view.zone.crossfade = fade;
        data.zones[1] = view;
    });
    stand.told();
    let from = grip(cx, START);
    let to = pull(cx, from, (15., 0.));
    let_go(cx, to);
    let told = stand.told();
    assert!(
        matches!(told.last(), Some(PanelEvent::Zone(id, zone))
            if id.raw() == ID && zone.start > 0 && zone.crossfade == fade),
        "{told:?}"
    );
    let label = stand.read(cx, |panel, cx| {
        let (_, live) = panel.family.as_ref().unwrap();
        controls::notes(&live.read(cx).shown())[&CROSSFADE]
            .says
            .clone()
    });
    assert_eq!(label, Some(crate::widgets::parameters::ms(90_000.)));
}

#[gpui::test]
fn option_moves_both_ends_when_start_is_out_of_sight(cx: &mut TestAppContext) {
    let (stand, cx) = stand(cx);
    let old = stand.data.zones[1].zone;
    look_at(&stand, 60_000., 400., cx);
    assert!(place(cx, "grip-60106").is_none());
    let from = grip(cx, START);
    let wave = place(cx, "wave").unwrap();
    assert!((from.x - wave.left()).abs() < px(0.01));
    let option = Modifiers::alt();

    cx.simulate_mouse_down(from, MouseButton::Left, option);
    paint(cx);
    cx.simulate_mouse_up(from, MouseButton::Left, option);
    paint(cx);
    assert_eq!(stand.told(), []);

    cx.simulate_mouse_down(from, MouseButton::Left, option);
    let to = from + point(px(20.), px(0.));
    cx.simulate_mouse_move(to, MouseButton::Left, option);
    paint(cx);
    let shift = (20. * part(&stand, cx).span / f64::from(WIDE)).round() as u64;
    assert!(shift > 0);
    let held = last_held(&stand).unwrap();
    assert_eq!((held.start, held.end), (old.start + shift, old.end + shift));
    cx.simulate_mouse_up(to, MouseButton::Left, option);
    paint(cx);
    assert_eq!(stand.told(), [PanelEvent::Zone(ZoneId::from_raw(ID), held)]);
}
