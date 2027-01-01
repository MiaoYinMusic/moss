//! Exercise effect panel gestures.

use super::*;
use crate::application::MIN_WINDOW;
use gpui::{
    FocusHandle, InputEvent, Modifiers, MouseUpEvent, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext,
};
use std::{cell::Cell, rc::Rc};

#[test]
fn the_front_window_always_moves_and_the_two_behind_take_turns() {
    let mut count = 0;
    for behind in [1, 0, 1, 0] {
        assert_eq!(
            super::turn(vec![0, 1, 2], &mut count),
            [Some(2), Some(behind)],
        );
    }
}

fn data(effect: Effect) -> PanelData {
    PanelData {
        slot: 7,
        effect: Face::Fx(effect),
        zones: vec![],
        turns: vec![],
        track: "Vocal".into(),
        side_chain: None,
        bypassed: false,
        values: BTreeMap::new(),
        automated: BTreeSet::new(),
        sound: Sound::default(),
        is_tried: false,
        fitted: Vec::new(),
        wave: WaveView::default(),
    }
}

fn setup(cx: &mut TestAppContext, effect: Effect) -> (Entity<Panels>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut layer = Panels::default();
        layer.open(data(effect), cx);
        layer
    });
    cx.simulate_resize(MIN_WINDOW);
    (view, cx)
}

pub(super) fn center(cx: &mut VisualTestContext, id: &'static str) -> Pos {
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center()
}

pub(super) fn click(cx: &mut VisualTestContext, id: &'static str) {
    let at = center(cx, id);
    cx.simulate_click(at, Modifiers::none());
}

/// A tap that ends before the next picture is drawn.
pub(super) fn tap(cx: &mut VisualTestContext, position: Pos) {
    let button = MouseButton::Left;
    let down = MouseDownEvent {
        position,
        button,
        ..Default::default()
    };
    let up = MouseUpEvent {
        position,
        button,
        ..Default::default()
    };
    cx.update(|w, cx| {
        w.dispatch_event(down.to_platform_input(), cx);
        w.dispatch_event(up.to_platform_input(), cx);
    });
    cx.run_until_parked();
}

/// The name of what has the keys, as a screen reader says it.
pub(crate) fn name_in_focus(cx: &mut VisualTestContext) -> String {
    name_of(cx, "gpui_focus")
}

/// The line that a reader says while the list around it has the keys.
pub(super) fn line_in_focus(cx: &mut VisualTestContext) -> String {
    name_of(cx, "active_descendant_focus")
}

fn name_of(cx: &mut VisualTestContext, focus: &str) -> String {
    cx.simulate_accessibility_activation();
    let tree = cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
        w.debug_a11y_tree_json().unwrap()
    });
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    let node = tree[focus].as_str().map(|id| &tree["nodes"][id]);
    let name = node.and_then(|node| node["aria"]["label"].as_str());
    name.unwrap_or_default().to_owned()
}

pub(super) fn double(cx: &mut VisualTestContext, id: &'static str) {
    let position = center(cx, id);
    cx.simulate_event(MouseDownEvent {
        position,
        button: MouseButton::Left,
        click_count: 2,
        modifiers: Modifiers::none(),
        first_mouse: false,
    });
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
}

fn turn(id: u16, v: f64, finished: bool) -> PanelEvent {
    PanelEvent::Turn {
        slot: 7,
        knobs: vec![(id, v)],
        finished,
    }
}

#[gpui::test]
fn move_fine_then_coarse_hold_against_both_updates_and_finish_once(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, Effect::Compressor);
    let mut events = cx.events(&view);
    let start = center(cx, "knob-0");
    let none = Modifiers::none();
    cx.simulate_mouse_down(start, MouseButton::Left, none);
    assert!(events.try_recv().is_err());
    let to = start + point(px(500.), px(-40.));
    cx.simulate_mouse_move(
        to,
        MouseButton::Left,
        Modifiers {
            shift: true,
            ..none
        },
    );
    let PanelEvent::Turn {
        knobs,
        finished: false,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!()
    };
    assert!((knobs[0].1 + 16.5).abs() < 0.001);
    view.update(cx, |v, cx| {
        let mut d = data(Effect::Compressor);
        d.values = BTreeMap::from([(0, -60.), (1, 10.)]);
        v.set_values(7, &d.values, cx);
        d.values.insert(1, 8.);
        v.set_data(vec![d], cx);
        let p = v.get(7).unwrap().panel.read(cx);
        assert_eq!(p.value(0, cx), knobs[0].1);
        assert_eq!(p.value(1, cx), 8.);
    });
    let end = to - point(px(0.), px(40.));
    cx.simulate_mouse_move(end, MouseButton::Left, none);
    let PanelEvent::Turn {
        knobs,
        finished: false,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!()
    };
    assert!((knobs[0].1 + 1.5).abs() < 0.001);
    cx.simulate_mouse_up(end, MouseButton::Left, none);
    assert_eq!(events.try_recv().unwrap(), turn(0, knobs[0].1, true));
    cx.simulate_mouse_move(start, None, none);
    assert!(events.try_recv().is_err());
    view.update(cx, |v, cx| {
        v.set_values(7, &BTreeMap::from([(0, -60.)]), cx);
        assert_eq!(v.get(7).unwrap().panel.read(cx).value(0, cx), -60.);
    });
}

#[gpui::test]
fn typing_invalid_text_escape_reset_wheel_and_menu(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, Effect::Eq);
    let mut events = cx.events(&view);
    double(cx, "knob-301");
    cx.simulate_input("bad");
    cx.simulate_keystrokes("enter");
    assert!(cx.debug_bounds("text-field").is_some());
    cx.simulate_keystrokes("escape");
    assert!(events.try_recv().is_err());
    double(cx, "knob-301");
    cx.simulate_input("1.25 kHz");
    cx.simulate_keystrokes("enter");
    assert_eq!(events.try_recv().unwrap(), turn(301, 1250., true));
    let at = center(cx, "knob-301");
    cx.simulate_click(
        at,
        Modifiers {
            alt: true,
            ..Modifiers::none()
        },
    );
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Reset {
            slot: 7,
            knobs: vec![301]
        }
    );
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0., 1.)),
        ..Default::default()
    });
    let PanelEvent::Turn {
        knobs,
        finished: true,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!()
    };
    assert_eq!(knobs[0].0, 301);
    assert!(knobs[0].1 > 250. && knobs[0].1 < 500.);
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::OpenMenu {
            slot: 7,
            knob: 301,
            at
        }
    );
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn band_drag_enables_the_band_and_wheel_changes_q(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, Effect::Eq);
    let mut events = cx.events(&view);
    let from = center(cx, "point-100");
    let to = from + point(px(220.), px(-10.));
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    let PanelEvent::Turn {
        knobs,
        finished: false,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!()
    };
    assert_eq!(knobs[0], (100, 1.));
    assert_eq!(knobs[1].0, 101);
    assert!((knobs[1].1 - 300.).abs() < 0.01);
    assert_eq!(knobs[2].0, 103);
    assert!(knobs[2].1 > 0.71);
    view.update(cx, |v, cx| v.set_data(vec![data(Effect::Eq)], cx));
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Turn {
            slot: 7,
            knobs: knobs.clone(),
            finished: true
        }
    );
    let position = center(cx, "point-100");
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., 1.)),
        ..Default::default()
    });
    let PanelEvent::Turn {
        knobs: q,
        finished: true,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!()
    };
    assert_eq!(q[0].0, 103);
    assert!(q[0].1 > knobs[2].1);
    double(cx, "point-100");
    assert_eq!(events.try_recv().unwrap(), turn(100, 0., true));
    click(cx, "knob-100");
    assert_eq!(events.try_recv().unwrap(), turn(100, 1., true));
    assert!(events.try_recv().is_err());
}

#[test]
fn logarithmic_frequency_and_pixel_round_trip() {
    for (x, hz) in [(0., 20.), (220., 200.), (440., 2000.), (660., 20000.)] {
        assert!((eq::hz(x) - hz).abs() < 1e-8);
        assert!((eq::x_at(hz) - x).abs() < 1e-8);
    }
    for x in 0..=eq::WIDTH {
        assert!((eq::x_at(eq::hz(x as f64)) - x as f64).abs() < 1e-8);
    }
}

#[gpui::test]
fn discrete_controls_and_title_buttons(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, Effect::Delay);
    let mut events = cx.events(&view);
    click(cx, "knob-1");
    click(cx, "option-20");
    assert_eq!(events.try_recv().unwrap(), turn(1, 20., true));
    // Without Sync, the Time in milliseconds takes the place of the note.
    click(cx, "knob-0");
    assert_eq!(events.try_recv().unwrap(), turn(0, 0., true));
    click(cx, "effect-power");
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Bypass {
            slot: 7,
            bypassed: true
        }
    );
    click(cx, "effect-close");
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Close { slot: 7 });
    assert!(!cx.read(|cx| view.read(cx).is_open(7)));
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn raise_move_resize_and_reconcile(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, Effect::Eq);
    cx.simulate_resize(size(px(1600.), px(920.)));
    view.update(cx, |v, cx| {
        v.open(
            PanelData {
                slot: 8,
                ..data(Effect::Compressor)
            },
            cx,
        )
    });
    cx.run_until_parked();
    let start = center(cx, "title-7");
    let end = point(px(1599.), px(919.));
    let none = Modifiers::none();
    cx.simulate_mouse_down(start, MouseButton::Left, none);
    cx.simulate_mouse_move(end, MouseButton::Left, none);
    cx.simulate_mouse_up(end, MouseButton::Left, none);
    assert_eq!(cx.read(|cx| view.read(cx).slots()), vec![8, 7]);
    assert_eq!(
        cx.debug_bounds("effect-7").unwrap().bottom_right(),
        point(px(1600.), px(920.))
    );
    cx.simulate_resize(MIN_WINDOW);
    assert_eq!(
        cx.debug_bounds("effect-7").unwrap().bottom_right(),
        point(px(1120.), MIN_WINDOW.height)
    );
    view.update(cx, |v, cx| {
        v.open(
            PanelData {
                slot: 8,
                ..data(Effect::Compressor)
            },
            cx,
        );
        assert_eq!(v.slots(), vec![7, 8]);
        v.set_data(
            vec![
                data(Effect::Eq),
                PanelData {
                    slot: 9,
                    ..data(Effect::Delay)
                },
            ],
            cx,
        );
        assert_eq!(v.slots(), vec![7]);
    });
}

/// Of a `Monitor`. The last window that has one takes this test with it.
#[gpui::test]
fn only_changed_readings_notify(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, Effect::Gain);
    let changes = Rc::new(Cell::new(0));
    cx.update(|_, cx| {
        let panel = view.read(cx).get(7).unwrap().panel.clone();
        let meter = panel.read(cx).monitor.clone().unwrap();
        let count = changes.clone();
        cx.observe(&meter, move |_, _| count.set(count.get() + 1))
            .detach();
        cx.observe(&panel, |_, _| panic!("unchanged controls notified"))
            .detach();
        cx.observe(&view, |_, _| panic!("unchanged stack notified"))
            .detach();
    });
    for input in [0., 0.5, 1.] {
        view.update(cx, |v, cx| {
            v.set_data(vec![data(Effect::Gain)], cx);
            v.set_values(7, &BTreeMap::from([(0, 0.)]), cx);
            v.set_meters(
                |_| Meters {
                    input: [input; 2],
                    output: [0.6, 0.3],
                    level: 0.,
                    reduction: 0.,
                    held: false,
                },
                cx,
            );
        });
        cx.run_until_parked();
    }
    assert_eq!(changes.get(), 1);
}

#[gpui::test]
fn click_through_and_project_space_except_during_entry(cx: &mut TestAppContext) {
    struct Project {
        focus: FocusHandle,
        layer: Entity<Panels>,
        clicks: usize,
        plays: usize,
    }
    impl Render for Project {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .track_focus(&self.focus)
                        .on_key_down(cx.listener(|p, e: &gpui::KeyDownEvent, _, _| {
                            if e.keystroke.key == "space" {
                                p.plays += 1;
                            }
                        }))
                        .on_mouse_down(MouseButton::Left, cx.listener(|p, _, _, _| p.clicks += 1)),
                )
                .child(self.layer.clone())
        }
    }
    let (project, cx) = cx.add_window_view(|w, cx| {
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let layer = cx.new(|cx| {
            let mut v = Panels::default();
            v.open(data(Effect::Compressor), cx);
            v
        });
        Project {
            focus,
            layer,
            clicks: 0,
            plays: 0,
        }
    });
    cx.simulate_resize(MIN_WINDOW);
    click(cx, "knob-0");
    cx.simulate_keystrokes("space");
    double(cx, "knob-1");
    cx.simulate_keystrokes("space escape space");
    cx.simulate_click(point(px(1.), px(1.)), Modifiers::none());
    cx.read(|cx| {
        let p = project.read(cx);
        assert_eq!(p.clicks, 1);
        assert_eq!(p.plays, 2);
    });
}

#[cfg(feature = "drive")]
#[gpui::test]
fn every_parameter_has_a_label_and_separate_space_at_minimum_size(cx: &mut TestAppContext) {
    let shown = |effect: Effect, cx: &mut VisualTestContext| {
        let controls = cx.update(|w, cx| {
            cx.set_global(widgets::Registry::default());
            w.refresh();
            w.draw(cx).clear(cx);
            cx.remove_global::<widgets::Registry>().0
        });
        let frame = cx.debug_bounds("effect-1").unwrap();
        let screen = Rect::new(Pos::default(), MIN_WINDOW);
        assert_eq!(screen.intersect(&frame), frame);
        let mut seen: Vec<(u16, Rect)> = vec![];
        for control in controls {
            let id = control.id.strip_prefix("knob-");
            let Some(id) = id.and_then(|id| id.parse().ok()) else {
                continue;
            };
            assert_eq!(control.text, effect.parameter(id).unwrap().name);
            let b = control.bounds;
            assert_eq!(b.intersect(&frame), b);
            assert!(
                b.size.width >= px(70.) && b.size.height >= px(20.),
                "{id} {b:?}"
            );
            for (other, bounds) in &seen {
                assert!(b.intersect(bounds).is_empty(), "{id} intersects {other}");
            }
            seen.push((id, b));
        }
        seen
    };
    // A new window has a test of this for each of its looks: `homes`.
    let is_old = |effect: &&Effect| !shows_settings(Face::Fx(**effect));
    for &effect in Effect::ALL.iter().filter(is_old) {
        let (view, cx) = cx.add_window_view(|_, cx| capture::example(effect, cx));
        cx.simulate_resize(MIN_WINDOW);
        let mut ids = BTreeSet::new();
        let mut look = |cx: &mut VisualTestContext| {
            ids.extend(shown(effect, cx).into_iter().map(|(id, _)| id));
        };
        look(cx);
        if effect == Effect::Eq {
            // The knobs that a band has only as this type, and only while it is chosen.
            for kind in [0., 3.] {
                let kinds = (1..=8).map(|band| (moss_effects::EqBand::of(band).kind, kind));
                let kinds: BTreeMap<u16, f64> = kinds.collect();
                view.update(cx, |v, cx| v.set_values(1, &kinds, cx));
                for band in 1..=8 {
                    let at = center(cx, format!("band-{band}").leak()) - point(px(300.), px(0.));
                    cx.simulate_click(at, Modifiers::none());
                    look(cx);
                }
            }
        }
        for param in effect.parameters() {
            assert!(ids.contains(&param.id), "{effect:?} {param:?}");
        }
    }
}

#[gpui::test]
fn close_during_a_drag_sends_the_last_value_once(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, Effect::Reverb);
    let mut events = cx.events(&view);
    let start = center(cx, "knob-2");
    let end = start - point(px(0.), px(12.));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    let PanelEvent::Turn {
        knobs,
        finished: false,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!()
    };
    view.update(cx, |v, cx| v.close(7, cx));
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Turn {
            slot: 7,
            knobs,
            finished: true
        }
    );
    assert!(events.try_recv().is_err());
}

/// A friend has removed it, or has frozen the track.
#[gpui::test]
fn a_device_that_goes_during_a_drag_gets_no_last_value(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, Effect::Compressor);
    let mut events = cx.events(&view);
    let at = center(cx, "knob-0");
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(at - point(px(0.), px(20.)), MouseButton::Left, none);
    let PanelEvent::Turn {
        finished: false, ..
    } = events.try_recv().unwrap()
    else {
        panic!("one hears the hand");
    };
    view.update(cx, |panels, cx| panels.set_data(Vec::new(), cx));
    cx.simulate_mouse_up(at, MouseButton::Left, none);
    let last = PanelEvent::LetGo {
        slot: 7,
        knobs: vec![0],
    };
    assert_eq!(events.try_recv().unwrap(), last);
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn cut_slope_accepts_double_click_after_opening_its_menu(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, Effect::Eq);
    let mut events = cx.events(&view);
    click(cx, "knob-102");
    double(cx, "knob-102");
    cx.simulate_input("48 dB/oct");
    cx.simulate_keystrokes("enter");
    assert_eq!(events.try_recv().unwrap(), turn(102, 2., true));
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn a_touched_band_shows_the_knobs_of_its_type(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, Effect::Eq);
    let is_shown = |cx: &mut VisualTestContext, id| cx.debug_bounds(id).is_some();
    assert!(is_shown(cx, "knob-305") && !is_shown(cx, "knob-505"));
    click(cx, "knob-501");
    assert!(is_shown(cx, "knob-505") && !is_shown(cx, "knob-305"));
    assert!(is_shown(cx, "knob-502") && is_shown(cx, "knob-508"));

    let mut events = cx.events(&view);
    click(cx, "knob-505");
    click(cx, "option-3");
    assert_eq!(events.try_recv().unwrap(), turn(505, 3., true));
    // A cut has a slope instead of a gain, and does not follow the sound.
    let cut = BTreeMap::from([(505, 3.)]);
    view.update(cx, |v, cx| v.set_values(7, &cut, cx));
    cx.run_until_parked();
    assert!(is_shown(cx, "knob-506") && !is_shown(cx, "knob-502"));
    assert!(!is_shown(cx, "knob-508") && is_shown(cx, "knob-507"));

    // Its point has no gain either, and turns the Q.
    let mut events = cx.events(&view);
    let start = center(cx, "point-500");
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    let up = start - point(px(0.), px(20.));
    cx.simulate_mouse_move(up, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(up, MouseButton::Left, Modifiers::none());
    let mut last = None;
    while let Ok(event) = events.try_recv() {
        last = Some(event);
    }
    let Some(PanelEvent::Turn {
        knobs, finished, ..
    }) = last
    else {
        panic!("{last:?}");
    };
    assert!(finished);
    let q = knobs.iter().find(|knob| knob.0 == 503).unwrap().1;
    assert!(q > 1.5, "{q}");
    assert!(knobs.iter().all(|knob| knob.0 != 502));
}

#[gpui::test]
fn the_synth_controls_have_separate_places(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, cx| {
        let mut panels = Panels::default();
        let data = PanelData {
            effect: Face::Instrument(Instrument::Synth),
            ..data(Effect::Compressor)
        };
        panels.open(data, cx);
        panels
    });
    cx.simulate_resize(size(px(1280.), px(800.)));
    let frame = cx.debug_bounds("effect-7").unwrap();
    assert_eq!(frame.size, size(px(900.), px(520.)));
    let ids = [
        "knob-2000",
        "knob-2001",
        "knob-2002",
        "knob-2003",
        "knob-2004",
        "knob-2005",
        "knob-2006",
        "knob-2007",
        "knob-2008",
        "knob-2010",
        "knob-2011",
        "knob-2012",
        "knob-2014",
        "knob-2015",
        "envelope-2006-attack",
        "envelope-2006-decay",
        "envelope-2006-sustain",
        "envelope-2010-attack",
        "envelope-2010-decay",
        "envelope-2010-sustain",
        "knob-2009",
        "knob-2013",
        "envelope-2006-release",
        "envelope-2010-release",
        "knob-2016",
        "knob-2017",
        "knob-2018",
        "knob-2019",
        "knob-2020",
        "knob-2021",
        "knob-2022",
        "knob-2023",
        "knob-2024",
        "knob-2025",
        "knob-2026",
        "knob-2027",
        "knob-2028",
        "knob-2029",
        "knob-2030",
        "knob-2031",
    ];
    let mut seen = vec![];
    for id in ids {
        let b = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        assert!(!b.is_empty() && b.intersect(&frame) == b, "{id} {b:?}");
        for (other, bounds) in &seen {
            assert!(
                b.intersect(bounds).is_empty(),
                "{id} {b:?} overlaps {other} {bounds:?}"
            );
        }
        seen.push((id, b));
    }
}

#[gpui::test]
fn the_spectrum_and_slope_menu_scroll_with_the_eq(cx: &mut TestAppContext) {
    let (_view, cx) = setup(cx, Effect::Eq);
    cx.simulate_resize(size(px(1120.), px(360.)));
    click(cx, "knob-102");
    let spectrum = center(cx, "spectrum");
    let option = center(cx, "option-0");
    let knob = center(cx, "knob-102");
    cx.simulate_event(ScrollEvent {
        position: point(px(550.), px(175.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-60.))),
        ..Default::default()
    });
    let movement = center(cx, "knob-102") - knob;
    assert!(movement.y < px(0.));
    assert_eq!(center(cx, "spectrum"), spectrum + movement);
    assert_eq!(center(cx, "option-0"), option + movement);
}

#[gpui::test]
fn a_horizontal_band_drag_leaves_a_collaborators_q_alone(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, Effect::Eq);
    let mut events = cx.events(&view);
    let notch = f64::from(moss_effects::EqType::Notch as u8);
    let cut = f64::from(moss_effects::EqType::HighCut as u8);
    let usual = moss_effects::EqType::HighCut.usual_q();
    view.update(cx, |v, cx| {
        v.set_values(7, &[(301, 1000.), (305, notch), (303, 10.)].into(), cx);
    });
    let start = center(cx, "point-300");
    let middle = start + point(px(15.), px(0.));
    let end = start + point(px(30.), px(0.));
    let none = Modifiers::none();
    cx.simulate_mouse_down(start, MouseButton::Left, none);
    cx.simulate_mouse_move(middle, MouseButton::Left, none);
    let frequency = |event, finished| {
        let PanelEvent::Turn {
            knobs,
            finished: done,
            ..
        } = event
        else {
            panic!("expected a turn");
        };
        assert_eq!(done, finished);
        assert!(matches!(knobs.as_slice(), [(301, _)]), "{knobs:?}");
        knobs[0].1
    };
    let first = frequency(events.try_recv().unwrap(), false);
    view.update(cx, |v, cx| {
        v.set_values(7, &[(305, cut), (303, usual)].into(), cx);
    });
    cx.simulate_mouse_move(end, MouseButton::Left, none);
    let second = frequency(events.try_recv().unwrap(), false);
    assert!(second > first && first > 1000.);
    cx.simulate_mouse_up(end, MouseButton::Left, none);
    assert_eq!(frequency(events.try_recv().unwrap(), true), second);
    cx.read(|cx| {
        let panel = view.read(cx).get(7).unwrap().panel.read(cx);
        assert_eq!(panel.value(305, cx), cut);
        assert_eq!(panel.value(303, cx), usual);
    });
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn a_vertical_band_drag_keeps_turning_gain_when_it_comes_back(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, Effect::Eq);
    let mut events = cx.events(&view);
    view.update(cx, |v, cx| {
        v.set_values(7, &[(400, 1.), (401, 700.)].into(), cx)
    });
    let start = center(cx, "point-400");
    let end = start - point(px(0.), px(12.));
    let none = Modifiers::none();
    cx.simulate_mouse_down(start, MouseButton::Left, none);
    view.update(cx, |v, cx| {
        v.set_values(7, &[(400, 0.), (401, 300.), (403, 1.5)].into(), cx);
        let panel = v.get(7).unwrap().panel.read(cx);
        assert_eq!(panel.value(400, cx), 1.);
        assert_eq!(panel.value(401, cx), 300.);
        assert_eq!(panel.value(403, cx), 1.5);
    });
    cx.simulate_mouse_move(end, MouseButton::Left, none);
    let PanelEvent::Turn {
        knobs,
        finished: false,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!()
    };
    assert!(matches!(knobs.as_slice(), [(402, gain)] if *gain > 0.));
    cx.simulate_mouse_move(start, MouseButton::Left, none);
    let PanelEvent::Turn {
        knobs,
        finished: false,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!()
    };
    assert!(matches!(knobs.as_slice(), [(402, gain)] if gain.abs() < 1e-6));
    cx.simulate_mouse_up(start, MouseButton::Left, none);
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Turn {
            slot: 7,
            knobs,
            finished: true
        }
    );
    assert!(events.try_recv().is_err());
}

/// The menu asks for the name of a preset as such, and one without this context stays English.
#[test]
fn each_preset_has_its_name_and_its_use_in_chinese() {
    let words = include_str!("../../../ui-kit/languages/zh-Hans.po");
    let effects = Effect::ALL.iter().map(|&it| Face::Fx(it));
    let midi = moss_project_model::MidiEffect::ALL.map(Face::Midi);
    let instruments = moss_project_session::Instrument::ALL.map(Face::Instrument);
    // The Wave Synth has its names in English everywhere.
    let instruments =
        { instruments.into_iter() }.filter(|it| *it != Face::Instrument(Instrument::WaveSynth));
    for device in effects.chain(midi).chain(instruments) {
        for preset in device.presets() {
            let name = format!("\n\nmsgctxt \"preset\"\nmsgid \"{}\"\n", preset.name);
            assert!(words.contains(&name), "{device:?}: {}", preset.name);
            let text = preset.good_for();
            if !text.is_empty() {
                let entry = format!("\n\nmsgid \"{text}\"\n");
                assert!(words.contains(&entry), "{device:?}: {text}");
            }
        }
    }
}
