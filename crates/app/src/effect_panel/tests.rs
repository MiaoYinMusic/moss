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
pub(super) fn name_in_focus(cx: &mut VisualTestContext) -> String {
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
    click(cx, "knob-0");
    assert_eq!(events.try_recv().unwrap(), turn(0, 0., true));
    click(cx, "knob-1");
    click(cx, "option-20");
    assert_eq!(events.try_recv().unwrap(), turn(1, 20., true));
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
fn the_panel_shows_a_pattern_of_rests(cx: &mut TestAppContext) {
    use moss_project_model::{MIDI_STEPS, MidiEffect, StepLane};
    let drawn = |lane: StepLane, value: f64| PanelData {
        effect: Face::Midi(MidiEffect::Arpeggiator),
        values: (0..MIDI_STEPS).map(|i| (lane.id(i), value)).collect(),
        ..data(Effect::Compressor)
    };
    let (view, cx) = setup(cx, Effect::Compressor);
    let mut show = |data: PanelData| {
        view.update(cx, |layer, cx| {
            *layer = Panels::default();
            layer.open(data, cx);
        });
        cx.run_until_parked();
        let names: [&'static str; 2] = ["arpeggio-note-0", "arpeggio-note-15"];
        names.map(|name| cx.debug_bounds(name))
    };
    let plain = show(drawn(StepLane::Kind, 0.));
    let [Some(first), Some(last)] = plain else {
        panic!("{plain:?}");
    };
    assert!(first.origin.x < last.origin.x);
    assert_eq!(show(drawn(StepLane::Kind, 1.)), [None, None]);
    // Two octaves below the lowest key, and still in the picture.
    let [Some(low), _] = show(drawn(StepLane::Pitch, -24.)) else {
        panic!("a low note is missing");
    };
    assert!(low.origin.y >= first.origin.y);
    assert!(low.origin.y - first.origin.y < px(94.));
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

fn sampler_panel(cx: &mut TestAppContext, start: u64) -> (Entity<Panels>, &mut VisualTestContext) {
    let mut zone = moss_project_model::Zone::new(moss_project_model::FileHash([1; 32]), 48000);
    zone.start = start;
    zone.end = start + 1;
    zone.sustain = Some((start, start + 1));
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut layer = Panels::default();
        layer.open(
            PanelData {
                effect: Face::Instrument(Instrument::Sampler),
                zones: vec![ZoneView {
                    analysis: None,
                    tempo: (120., false),
                    id: moss_project_model::ZoneId::from_raw(1),
                    zone,
                    has_old_loop: false,
                    name: "Test.wav".into(),
                    samples: Some(vec![0.; 96000].into()),
                    peaks: None,
                    state: moss_project_session::FileState::Ready,
                }],
                ..data(Effect::Compressor)
            },
            cx,
        );
        layer
    });
    cx.simulate_resize(size(px(1280.), px(800.)));
    (view, cx)
}

#[gpui::test]
fn sampler_panel_one_frame_handles_stay_in_order(cx: &mut TestAppContext) {
    let (_view, cx) = sampler_panel(cx, 47999);
    let a = cx.debug_bounds("sample-0").unwrap();
    let b = cx.debug_bounds("sample-1").unwrap();
    assert!(a.right() <= b.left(), "{a:?} {b:?}");
}
#[gpui::test]
fn sampler_panel_can_zoom_to_one_frame(cx: &mut TestAppContext) {
    let (_view, cx) = sampler_panel(cx, 47999);
    check_sample_handles(cx);
    click(cx, "sample-zoom");
    check_sample_handles(cx);
    assert!(cx.debug_bounds("sample-bar").unwrap().size.width <= px(15.));
}

fn check_sample_handles(cx: &mut VisualTestContext) {
    let controls = ["sample-0", "sample-1", "sample-2", "sample-3", "sample-4"]
        .map(|id| cx.debug_bounds(id).unwrap());
    let panel = cx.debug_bounds("effect-7").unwrap();
    for (i, a) in controls.iter().enumerate() {
        assert!(a.size.width >= px(14.) && a.size.height >= px(14.));
        assert!(a.left() >= panel.left() && a.right() <= panel.right());
        for b in &controls[i + 1..] {
            assert!(
                a.right() <= b.left() || a.bottom() <= b.top(),
                "{a:?} overlaps {b:?}"
            );
        }
    }
}

#[gpui::test]
fn sampler_panel_first_frame_has_five_separate_targets_at_both_zooms(cx: &mut TestAppContext) {
    let (_view, cx) = sampler_panel(cx, 0);
    check_sample_handles(cx);
    let width = cx.debug_bounds("sample-bar").unwrap().size.width;
    click(cx, "sample-zoom");
    check_sample_handles(cx);
    assert!(cx.debug_bounds("sample-bar").unwrap().size.width < width);
    click(cx, "sample-height");
    click(cx, "sample-zoom");
    assert_eq!(cx.debug_bounds("sample-bar").unwrap().size.width, width);
}

#[gpui::test]
fn sampler_panel_option_moves_a_frame_and_its_loop_and_escape_cancels(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 24000);
    let mut events = cx.events(&view);
    click(cx, "sample-zoom");
    let at = center(cx, "sample-0");
    let to = at + point(px(84.), px(0.));
    let option = Modifiers {
        alt: true,
        ..Modifiers::none()
    };
    cx.simulate_mouse_down(at, MouseButton::Left, option);
    cx.simulate_mouse_move(to, MouseButton::Left, option);
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(to, MouseButton::Left, option);
    assert_eq!(center(cx, "sample-0"), at);
    assert!(events.try_recv().is_err());
    cx.simulate_mouse_down(at, MouseButton::Left, option);
    cx.simulate_mouse_move(to, MouseButton::Left, option);
    cx.simulate_mouse_up(to, MouseButton::Left, option);
    let PanelEvent::Zone(_, z) = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!((z.start, z.end), (24010, 24011));
    assert_eq!(z.sustain, Some((24010, 24011)));
}

#[gpui::test]
fn sampler_panel_accepts_typed_length_and_clicks_use_zone_identity(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    let mut events = cx.events(&view);
    double(cx, "sample-time-2");
    cx.simulate_input("0.125");
    cx.simulate_keystrokes("enter");
    let PanelEvent::Zone(id, z) = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(z.end, 6000);
    click(cx, "zone-0");
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Preview(id, true));
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Preview(id, false));
    click(cx, "effect-close");
    assert_eq!(events.try_recv().unwrap(), PanelEvent::StopSample(7));
}

#[gpui::test]
fn sampler_panel_zoom_follows_the_file_and_zone_buttons_play_only_their_id(
    cx: &mut TestAppContext,
) {
    let (view, cx) = sampler_panel(cx, 24000);
    let other = moss_project_model::ZoneId::from_raw(2);
    view.update(cx, |v, cx| {
        let mut data = v.get(7).unwrap().panel.read(cx).data.clone();
        let mut next = data.zones[0].clone();
        next.id = other;
        next.name = "Another.wav".into();
        data.zones.push(next.clone());
        next.id = moss_project_model::ZoneId::from_raw(3);
        next.zone.file = moss_project_model::FileHash([2; 32]);
        data.zones.push(next);
        v.set_data(vec![data], cx);
    });
    let mut events = cx.events(&view);
    let full = cx.debug_bounds("sample-bar").unwrap().size.width;
    click(cx, "sample-zoom");
    click(cx, "zone-1");
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Preview(other, true));
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Preview(other, false)
    );
    assert!(cx.debug_bounds("sample-bar").unwrap().size.width < full);
    click(cx, "zone-2");
    assert_eq!(cx.debug_bounds("sample-bar").unwrap().size.width, full);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_wheel_zooms_the_sampler(cx: &mut TestAppContext) {
    let (_view, cx) = sampler_panel(cx, 24000);
    let position = center(cx, "sample-0") + point(px(9.), px(-60.));
    let before = cx.debug_bounds("sample-bar").unwrap().size.width;
    cx.simulate_event(ScrollEvent {
        position,
        modifiers: Modifiers::control(),
        delta: ScrollDelta::Lines(point(0., 4.)),
        ..Default::default()
    });
    let after = cx.debug_bounds("sample-bar").unwrap().size.width;
    assert!(after < before);
}

#[gpui::test]
fn sampler_panel_scroll_keeps_the_pointer_frame_and_the_bar_pans(cx: &mut TestAppContext) {
    let (_view, cx) = sampler_panel(cx, 24000);
    let at = center(cx, "sample-0");
    let position = at + point(px(9.), px(-60.));
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(80.))),
        modifiers: Modifiers {
            alt: true,
            control: true,
            ..Modifiers::none()
        },
        ..Default::default()
    });
    assert!((center(cx, "sample-0").x - at.x).abs() < px(1.));
    let bar = cx.debug_bounds("sample-bar").unwrap();
    assert!(bar.size.width < px(500.));
    let to = bar.center() + point(px(40.), px(0.));
    cx.simulate_mouse_down(bar.center(), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    assert!(center(cx, "sample-0").x < at.x);
}

#[gpui::test]
fn sampler_panel_line_drag_uses_frames_and_cannot_invert_the_range(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 24000);
    let mut events = cx.events(&view);
    click(cx, "sample-zoom");
    let at = center(cx, "sample-line-1");
    let none = Modifiers::none();
    for dx in [-80., 84.] {
        let to = at + point(px(dx), px(0.));
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        if dx < 0. {
            assert!(events.try_recv().is_err());
        } else {
            let PanelEvent::Zone(_, z) = events.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!((z.start, z.end), (24000, 24011));
        }
    }
}

#[gpui::test]
fn sampler_panel_pinch_anchors_the_pointer_and_dragging_past_the_edge_pans(
    cx: &mut TestAppContext,
) {
    let (_view, cx) = sampler_panel(cx, 24000);
    let at = center(cx, "sample-1");
    let none = Modifiers::none();
    cx.simulate_event(gpui::PinchEvent {
        position: at - point(px(9.), px(65.)),
        delta: 1.,
        modifiers: none,
        phase: gpui::TouchPhase::Started,
    });
    let bar = cx.debug_bounds("sample-bar").unwrap();
    assert!((bar.size.width - px(419.)).abs() < px(1.));
    assert!((center(cx, "sample-1").x - at.x).abs() < px(1.));
    let to = at + point(px(455.), px(0.));
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    assert!(center(cx, "sample-bar").x > bar.center().x);
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(center(cx, "sample-bar"), bar.center());
}

pub(super) fn sliced_panel(cx: &mut TestAppContext) -> (Entity<Panels>, &mut VisualTestContext) {
    let (view, cx) = sampler_panel(cx, 12000);
    view.update(cx, |v, cx| {
        let mut data = v.get(7).unwrap().panel.read(cx).data.clone();
        let first = &mut data.zones[0];
        first.zone.end = 24000;
        first.zone.sustain = None;
        first.zone.root = 36;
        first.zone.keys = (36, 36);
        let mut right = first.clone();
        right.id = moss_project_model::ZoneId::from_raw(2);
        right.zone.start = 24000;
        right.zone.end = 36000;
        right.zone.root = 37;
        right.zone.keys = (37, 37);
        data.zones.push(right);
        v.set_data(vec![data], cx);
    });
    (view, cx)
}

#[gpui::test]
fn sampler_panel_slice_borders_preview_cancel_move_join_and_play(cx: &mut TestAppContext) {
    use moss_project_model::{SliceEdit::*, ZoneId};
    let (view, cx) = sliced_panel(cx);
    let id = ZoneId::from_raw(2);
    let mut events = cx.events(&view);
    assert!(cx.debug_bounds("effect-7").unwrap().size.height <= px(720.));
    click(cx, "slice-play-1");
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Preview(id, true));
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Preview(id, false));
    click(cx, "sample-zoom");
    click(cx, "slice-area-1");
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Slice(
            id,
            Insert(30000, moss_project_model::SliceMapping::Chromatic)
        )
    );
    let at = center(cx, "slice-line-1");
    let to = at + point(px(84.), px(0.));
    let none = Modifiers::none();
    for cancel in [true, false] {
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        assert!(center(cx, "slice-line-1").x > at.x);
        assert!(events.try_recv().is_err());
        if cancel {
            cx.simulate_keystrokes("escape");
        }
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        if !cancel {
            assert_eq!(
                events.try_recv().unwrap(),
                PanelEvent::Slice(id, Move(26406))
            );
        }
        assert!(events.try_recv().is_err());
    }
    click(cx, "slice-line-1");
    double(cx, "slice-line-1");
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Slice(id, Join));
    assert!(events.try_recv().is_err());
    double(cx, "slice-Key");
    cx.simulate_input("D1");
    cx.simulate_keystrokes("enter");
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Slice(id, Key(38)));
}

#[gpui::test]
fn sampler_panel_slice_count_drag_only_commits_on_release(cx: &mut TestAppContext) {
    use moss_project_model::SliceEdit::Cut;
    let (view, cx) = sliced_panel(cx);
    let mut events = cx.events(&view);
    click(cx, "slice-Equal");
    assert!(matches!(
        events.try_recv().unwrap(),
        PanelEvent::Slice(_, Cut(..))
    ));
    let at = center(cx, "slice-Parts");
    let to = at - point(px(0.), px(2.));
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    assert!(cx.debug_bounds("slice-line-3").is_some());
    assert!(events.try_recv().is_err());
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    let PanelEvent::Slice(_, Cut(cuts, 36, _)) = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(cuts, [18000, 24000, 30000]);
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn sampler_panel_selects_first_drop_and_shows_more_decimals_when_zoomed(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    click(cx, "zone-0");
    view.update(cx, |v, cx| {
        let mut data = v.get(7).unwrap().panel.read(cx).data.clone();
        for n in 2..4 {
            let mut next = data.zones[0].clone();
            next.id = moss_project_model::ZoneId::from_raw(n);
            next.zone.file = moss_project_model::FileHash([n as u8; 32]);
            data.zones.push(next);
        }
        v.set_data(vec![data], cx);
    });
    let mut events = cx.events(&view);
    click(cx, "sampler-Reverse");
    let PanelEvent::Zone(id, _) = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(id.raw(), 2);
    assert!(cx.debug_bounds("precision-0-3").is_some());
    click(cx, "sample-zoom");
    assert!(cx.debug_bounds("precision-0-6").is_some());
    click(cx, "sampler-Slice");
    assert!(cx.debug_bounds("slice-By hand").is_some());
}

#[gpui::test]
fn sampler_panel_learns_one_new_key_and_ignores_already_held_notes(cx: &mut TestAppContext) {
    let (view, cx) = sliced_panel(cx);
    let mut events = cx.events(&view);
    view.update(cx, |v, cx| v.held_keys([38].into_iter(), cx));
    click(cx, "slice-learn");
    view.update(cx, |v, cx| v.held_keys([38, 42].into_iter(), cx));
    view.update(cx, |v, cx| v.held_keys([38, 42, 44].into_iter(), cx));
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Slice(
            moss_project_model::ZoneId::from_raw(2),
            moss_project_model::SliceEdit::Key(42)
        )
    );
    assert!(events.try_recv().is_err());
}

/// The hits can come when another alternative is open, with the same sample.
#[gpui::test]
fn sampler_panel_cuts_nothing_in_another_song(cx: &mut TestAppContext) {
    use moss_project_session::{Analysis, Transient};
    let (view, cx) = sliced_panel(cx);
    let mut events = cx.events(&view);
    let mut data = view.read_with(cx, |v, cx| v.get(7).unwrap().panel.read(cx).data.clone());
    let transients = [18_000, 24_000].map(|frame| Transient {
        frame,
        strength: 0.5,
    });
    let hits = std::sync::Arc::new(Analysis {
        mode: moss_project_model::FlexMode::Slicing,
        transients: transients.to_vec(),
    });
    for zone in &mut data.zones {
        zone.analysis = Some(hits.clone());
    }
    click(cx, "slice-Transients");
    assert!(cx.debug_bounds("slice-notice").is_some());
    view.update(cx, |v, cx| v.song_changed(cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("slice-notice").is_none());
    view.update(cx, |v, cx| v.set_data(vec![data], cx));
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn sampler_panel_sensitivity_previews_cached_hits_and_escape_keeps_the_set(
    cx: &mut TestAppContext,
) {
    use moss_project_model::{FlexMode, SliceEdit::Cut};
    use moss_project_session::{Analysis, Transient};
    let (view, cx) = sliced_panel(cx);
    view.update(cx, |v, cx| {
        let mut data = v.get(7).unwrap().panel.read(cx).data.clone();
        data.zones[1].analysis = Some(
            Analysis {
                mode: FlexMode::Slicing,
                transients: vec![
                    Transient {
                        frame: 18000,
                        strength: 0.2,
                    },
                    Transient {
                        frame: 24000,
                        strength: 1.,
                    },
                ],
            }
            .into(),
        );
        v.set_data(vec![data], cx);
    });
    let mut events = cx.events(&view);
    click(cx, "slice-Transients");
    let PanelEvent::Slice(_, Cut(cuts, _, _)) = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(cuts, [24000]);
    let at = center(cx, "slice-Sensitivity");
    let to = at + point(px(25.), px(0.));
    let none = Modifiers::none();
    for cancel in [true, false] {
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        assert!(cx.debug_bounds("slice-line-2").is_some());
        assert!(events.try_recv().is_err());
        if cancel {
            cx.simulate_keystrokes("escape");
        }
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        if !cancel {
            let PanelEvent::Slice(_, Cut(cuts, _, _)) = events.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!(cuts, [18000, 24000]);
        }
        assert!(events.try_recv().is_err());
        assert!(cx.debug_bounds("slice-line-2").is_none());
    }
}

#[gpui::test]
fn sampler_panel_edits_the_grid_first_key_and_mapping(cx: &mut TestAppContext) {
    use moss_project_model::{SliceEdit::Cut, SliceMapping::*};
    let (view, cx) = sliced_panel(cx);
    let mut events = cx.events(&view);
    click(cx, "slice-Beats");
    assert!(matches!(
        events.try_recv().unwrap(),
        PanelEvent::Slice(_, Cut(_, 36, Chromatic))
    ));
    click(cx, "slice-division");
    let PanelEvent::Slice(_, Cut(cuts, _, _)) = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(cuts, [24000]);
    double(cx, "slice-Project BPM");
    cx.simulate_input("240");
    cx.simulate_keystrokes("enter");
    let PanelEvent::Slice(_, Cut(cuts, _, _)) = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(cuts, [18000, 24000, 30000]);
    double(cx, "slice-First Key");
    cx.simulate_input("D1");
    cx.simulate_keystrokes("enter");
    assert!(matches!(
        events.try_recv().unwrap(),
        PanelEvent::Slice(_, Cut(_, 38, Chromatic))
    ));
    click(cx, "slice-map");
    assert!(matches!(
        events.try_recv().unwrap(),
        PanelEvent::Slice(_, Cut(_, 36, White))
    ));
}

#[gpui::test]
fn sampler_panel_outer_handles_target_the_ends_and_option_moves_all_slices(
    cx: &mut TestAppContext,
) {
    use moss_project_model::SliceEdit::{Key, Shift};
    let (view, cx) = sliced_panel(cx);
    let mut events = cx.events(&view);
    let none = Modifiers::none();
    for (handle, zone, dx) in [("sample-0", 1, 42.), ("sample-1", 2, -42.)] {
        let at = center(cx, handle);
        let to = at + point(px(dx), px(0.));
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        let PanelEvent::Zone(id, z) = events.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(id.raw(), zone);
        assert!(z.start == 24000 || z.end == 24000);
    }
    let option = Modifiers { alt: true, ..none };
    let line = center(cx, "slice-line-1");
    let at = center(cx, "sample-0");
    let to = at + point(px(42.), px(0.));
    cx.simulate_mouse_down(at, MouseButton::Left, option);
    cx.simulate_mouse_move(to, MouseButton::Left, option);
    assert!(center(cx, "slice-line-1").x > line.x);
    cx.simulate_mouse_up(to, MouseButton::Left, option);
    assert!(matches!(
        events.try_recv().unwrap(),
        PanelEvent::Slice(_, Shift(2406))
    ));
    let at = center(cx, "slice-Key");
    let to = at - point(px(0.), px(3.));
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert!(matches!(
        events.try_recv().unwrap(),
        PanelEvent::Slice(_, Key(40))
    ));
}

#[gpui::test]
fn sampler_panel_zoom_makes_crowded_play_buttons_reachable(cx: &mut TestAppContext) {
    let (view, cx) = sliced_panel(cx);
    view.update(cx, |v, cx| {
        let mut data = v.get(7).unwrap().panel.read(cx).data.clone();
        data.zones[0].zone.start = 23800;
        data.zones[1].zone.end = 24200;
        v.set_data(vec![data], cx);
    });
    assert!(cx.debug_bounds("slice-play-1").is_none());
    assert!(cx.debug_bounds("zone-1").is_some());
    click(cx, "sample-zoom");
    assert!(cx.debug_bounds("slice-play-1").is_some());
}

pub(super) fn change_zones(
    view: &Entity<Panels>,
    cx: &mut VisualTestContext,
    change: impl FnOnce(&mut Vec<ZoneView>),
) {
    view.update(cx, |v, cx| {
        let mut data = v.get(7).unwrap().panel.read(cx).data.clone();
        change(&mut data.zones);
        v.set_data(vec![data], cx);
    });
}

#[gpui::test]
fn sampler_panel_cuts_at_hits_as_soon_as_they_are_known(cx: &mut TestAppContext) {
    use moss_project_model::SliceEdit::Cut;
    use moss_project_session::{Analysis, Transient};
    let (view, cx) = sliced_panel(cx);
    let mut events = cx.events(&view);
    click(cx, "slice-Transients");
    assert!(events.try_recv().is_err());
    let hit = |frame| Transient {
        frame,
        strength: 1.,
    };
    let analysis = std::sync::Arc::new(Analysis {
        mode: moss_project_model::FlexMode::Slicing,
        transients: vec![hit(16000), hit(20000)],
    });
    change_zones(&view, cx, |zones| {
        zones
            .iter_mut()
            .for_each(|z| z.analysis = Some(analysis.clone()));
    });
    let PanelEvent::Slice(_, Cut(cuts, ..)) = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(cuts, [16000, 20000]);
    // Once only.
    change_zones(&view, cx, |zones| zones[0].zone.pan = 0.5);
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn sampler_panel_slices_leave_the_keys_of_other_samples_alone(cx: &mut TestAppContext) {
    use moss_project_model::{SliceEdit::Cut, ZoneId};
    let (view, cx) = sampler_panel(cx, 0);
    change_zones(&view, cx, |zones| {
        let first = &mut zones[0];
        (first.zone.end, first.zone.sustain) = (48000, None);
        (first.zone.root, first.zone.keys) = (48, (48, 48));
        let mut other = first.clone();
        other.id = ZoneId::from_raw(2);
        other.zone.file = moss_project_model::FileHash([2; 32]);
        (other.zone.root, other.zone.keys) = (49, (49, 49));
        zones.push(other);
    });
    click(cx, "zone-0");
    click(cx, "sampler-Slice");
    let mut events = cx.events(&view);
    let mut first_key = |cx: &mut VisualTestContext, id| {
        click(cx, id);
        let PanelEvent::Slice(_, Cut(_, first, _)) = events.try_recv().unwrap() else {
            panic!()
        };
        first
    };
    assert_eq!(first_key(cx, "slice-Equal"), 36);
    click(cx, "slice-area-0");
    assert!(matches!(
        events.try_recv(),
        Ok(PanelEvent::Slice(
            _,
            moss_project_model::SliceEdit::Insert(..)
        ))
    ));
}

#[gpui::test]
fn sampler_panel_trim_keeps_what_somebody_else_changed(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    change_zones(&view, cx, |zones| {
        (zones[0].zone.end, zones[0].zone.sustain) = (48000, None);
    });
    let mut events = cx.events(&view);
    let none = Modifiers::none();
    let at = center(cx, "sample-0");
    let to = at + point(px(84.), px(0.));
    for remove in [false, true] {
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        change_zones(&view, cx, |zones| {
            if remove {
                zones.clear()
            } else {
                zones[0].zone.pan = -0.5;
                zones[0].zone.end = 40000;
            }
        });
        cx.simulate_mouse_move(to + point(px(1.), px(0.)), MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        if remove {
            assert!(events.try_recv().is_err());
        } else {
            let PanelEvent::Zone(_, z) = events.try_recv().unwrap() else {
                panic!()
            };
            assert!(z.start > 0);
            assert_eq!((z.end, z.pan), (40000, -0.5));
        }
    }
}

#[gpui::test]
fn sampler_panel_zooms_to_the_chosen_slice_when_slices_fill_the_file(cx: &mut TestAppContext) {
    let (view, cx) = sliced_panel(cx);
    change_zones(&view, cx, |zones| {
        zones[0].zone.start = 0;
        zones[1].zone.end = 48000;
    });
    click(cx, "slice-play-1");
    let whole = cx.debug_bounds("slice-area-1").unwrap().size.width;
    click(cx, "sample-zoom");
    assert!(cx.debug_bounds("slice-area-1").unwrap().size.width > whole * 1.5);
    assert!(cx.debug_bounds("slice-play-0").is_none());
    click(cx, "sample-zoom");
    assert_eq!(cx.debug_bounds("slice-area-1").unwrap().size.width, whole);
}

#[gpui::test]
fn sampler_panel_does_not_cut_at_hits_after_the_slice_row_was_closed(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    click(cx, "sampler-Slice");
    click(cx, "slice-Transients");
    click(cx, "sampler-Slice");
    let mut events = cx.events(&view);
    let analysis = std::sync::Arc::new(moss_project_session::Analysis {
        mode: moss_project_model::FlexMode::Slicing,
        transients: vec![],
    });
    change_zones(&view, cx, |zones| {
        zones[0].analysis = Some(analysis.clone())
    });
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn sampler_panel_text_uses_the_slices_of_now(cx: &mut TestAppContext) {
    use moss_project_model::{SliceEdit::Cut, SliceMapping::*};
    let (view, cx) = sliced_panel(cx);
    click(cx, "slice-Equal");
    double(cx, "slice-Parts");
    // Somebody else has chosen white keys from D1 meanwhile.
    change_zones(&view, cx, |zones| {
        for (z, key) in zones.iter_mut().zip([38, 40]) {
            (z.zone.root, z.zone.keys) = (key, (key, key));
        }
    });
    let mut events = cx.events(&view);
    cx.simulate_input("3");
    cx.simulate_keystrokes("enter");
    let PanelEvent::Slice(_, Cut(cuts, 38, White)) = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(cuts.len(), 2);
}

#[gpui::test]
fn sampler_panel_option_drag_goes_on_when_a_shorter_sample_arrives(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    change_zones(&view, cx, |zones| {
        (zones[0].zone.end, zones[0].zone.sustain) = (40000, None);
    });
    let mut events = cx.events(&view);
    let option = Modifiers {
        alt: true,
        ..Modifiers::none()
    };
    let at = center(cx, "sample-0");
    cx.simulate_mouse_down(at, MouseButton::Left, option);
    let to = at + point(px(42.), px(0.));
    cx.simulate_mouse_move(to, MouseButton::Left, option);
    change_zones(&view, cx, |zones| {
        let mut short = zones[0].clone();
        short.id = moss_project_model::ZoneId::from_raw(2);
        short.zone = moss_project_model::Zone::new(moss_project_model::FileHash([2; 32]), 4000);
        short.samples = Some(vec![0.; 8000].into());
        zones.push(short);
    });
    let to = at + point(px(84.), px(0.));
    cx.simulate_mouse_move(to, MouseButton::Left, option);
    cx.simulate_mouse_up(to, MouseButton::Left, option);
    let PanelEvent::Zone(id, z) = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(id.raw(), 1);
    assert_eq!(z.end - z.start, 40000);
    assert!(z.start > 0 && z.end <= 48000);
}

#[gpui::test]
fn sampler_panel_drops_a_trim_that_no_longer_fits(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    change_zones(&view, cx, |zones| {
        (zones[0].zone.end, zones[0].zone.sustain) = (48000, None);
    });
    let mut events = cx.events(&view);
    let none = Modifiers::none();
    let at = center(cx, "sample-0");
    let to = at + point(px(500.), px(0.));
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    change_zones(&view, cx, |zones| zones[0].zone.end = 12000);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert!(events.try_recv().is_err());
    // Typed text starts from the zone of now as well.
    double(cx, "sample-time-2");
    change_zones(&view, cx, |zones| {
        (zones[0].zone.start, zones[0].zone.pan) = (4800, 0.5);
    });
    cx.simulate_input("0.1");
    cx.simulate_keystrokes("enter");
    let PanelEvent::Zone(_, z) = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!((z.start, z.end, z.pan), (4800, 9600, 0.5));
}

#[gpui::test]
fn sampler_panel_hits_that_arrive_during_a_drag_wait_for_its_end(cx: &mut TestAppContext) {
    use moss_project_model::SliceEdit::Cut;
    use moss_project_session::{Analysis, Transient};
    for cancel in [true, false] {
        let (view, cx) = sliced_panel(cx);
        click(cx, "slice-Transients");
        let mut events = cx.events(&view);
        let none = Modifiers::none();
        let at = center(cx, "slice-Sensitivity");
        let to = at + point(px(30.), px(0.));
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        let hit = |frame, strength| Transient { frame, strength };
        let analysis = std::sync::Arc::new(Analysis {
            mode: moss_project_model::FlexMode::Slicing,
            transients: vec![hit(16000, 1.), hit(20000, 0.1)],
        });
        change_zones(&view, cx, |zones| {
            zones
                .iter_mut()
                .for_each(|z| z.analysis = Some(analysis.clone()));
        });
        assert!(events.try_recv().is_err());
        if cancel {
            cx.simulate_keystrokes("escape");
        }
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        let PanelEvent::Slice(_, Cut(cuts, ..)) = events.try_recv().unwrap() else {
            panic!()
        };
        // Without the drag the weak hit stays out.
        let expected: &[u64] = if cancel { &[16000] } else { &[16000, 20000] };
        assert_eq!(cuts, expected);
        assert!(events.try_recv().is_err());
    }
}

#[gpui::test]
fn concurrent_drop_disarms_learn_on_the_previous_sample(cx: &mut TestAppContext) {
    let (view, cx) = sliced_panel(cx);
    click(cx, "slice-learn");
    let mut events = cx.events(&view);
    change_zones(&view, cx, |zones| {
        let mut new = zones[0].clone();
        new.id = moss_project_model::ZoneId::from_raw(3);
        new.zone.file = moss_project_model::FileHash([3; 32]);
        zones.push(new);
    });
    view.update(cx, |v, cx| v.held_keys([44].into_iter(), cx));
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn concurrent_extension_limits_shift_to_the_remaining_frames(cx: &mut TestAppContext) {
    let (view, cx) = sliced_panel(cx);
    let mut events = cx.events(&view);
    let option = Modifiers {
        alt: true,
        ..Modifiers::none()
    };
    let at = center(cx, "sample-0");
    let to = at + point(px(42.), px(0.));
    cx.simulate_mouse_down(at, MouseButton::Left, option);
    cx.simulate_mouse_move(to, MouseButton::Left, option);
    change_zones(&view, cx, |zones| zones[1].zone.end = 47500);
    cx.simulate_mouse_up(to, MouseButton::Left, option);
    assert!(matches!(
        events.try_recv().unwrap(),
        PanelEvent::Slice(_, moss_project_model::SliceEdit::Shift(500))
    ));
}

#[gpui::test]
fn concurrent_cut_on_the_left_cancels_the_border_drag(cx: &mut TestAppContext) {
    let (view, cx) = sliced_panel(cx);
    let mut events = cx.events(&view);
    let none = Modifiers::none();
    let at = center(cx, "slice-line-1");
    let to = at + point(px(42.), px(0.));
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    change_zones(&view, cx, |zones| {
        let mut middle = zones[0].clone();
        middle.id = moss_project_model::ZoneId::from_raw(3);
        middle.zone.start = 18000;
        middle.zone.root = 38;
        middle.zone.keys = (38, 38);
        zones[0].zone.end = 18000;
        zones.push(middle);
    });
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn decay_drag_holds_both_values_and_finishes_once_even_on_close(cx: &mut TestAppContext) {
    for close in [false, true] {
        let (view, cx) = sampler_panel(cx, 0);
        let mut events = cx.events(&view);
        let start = center(cx, "envelope-2006-decay");
        let none = Modifiers::none();
        let end = start + point(px(20.), px(27.));
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        cx.simulate_mouse_move(end, MouseButton::Left, none);
        let PanelEvent::Turn {
            knobs,
            finished: false,
            ..
        } = events.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(knobs.len(), 2);
        assert_eq!(knobs[0].0, 2007);
        assert!(knobs[0].1 > 380.);
        assert_eq!(knobs[1], (2008, 50.));
        view.update(cx, |v, cx| {
            let mut data = v.get(7).unwrap().panel.read(cx).data.clone();
            data.values.extend([(2007, 0.), (2008, 0.), (2009, 150.)]);
            v.set_values(7, &data.values, cx);
            data.values.insert(2009, 120.);
            v.set_data(vec![data], cx);
            let p = v.get(7).unwrap().panel.read(cx);
            for &(id, value) in &knobs {
                assert_eq!(p.value(id, cx), value);
            }
            assert_eq!(p.value(2009, cx), 120.);
            if close {
                v.close(7, cx);
            }
        });
        if close {
            assert_eq!(events.try_recv().unwrap(), PanelEvent::StopSample(7));
        }
        cx.simulate_mouse_up(end, MouseButton::Left, none);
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
}

#[gpui::test]
fn mode_tabs_keep_release_and_slice_opens_without_cutting(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    let mut events = cx.events(&view);
    assert!(cx.debug_bounds("envelope-2010-dim").is_some());
    let at = center(cx, "envelope-2010-attack");
    let end = at + point(px(20.), px(0.));
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(
        end,
        MouseButton::Left,
        Modifiers {
            shift: true,
            ..none
        },
    );
    cx.simulate_mouse_move(end, None, none);
    let PanelEvent::Turn {
        knobs,
        finished: false,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!()
    };
    assert_eq!(knobs[0].0, 2010);
    assert!(knobs[0].1 > 3. && knobs[0].1 < 5.);
    assert_eq!(events.try_recv().unwrap(), turn(2010, knobs[0].1, true));
    view.update(cx, |v, cx| {
        v.set_values(7, &BTreeMap::from([(2000, 0.), (2009, 555.)]), cx)
    });
    assert!(cx.debug_bounds("envelope-2010-on").is_some());
    for (tab, mode) in [("tab-2040-1", 1.), ("tab-2040-2", 2.), ("tab-2040-0", 0.)] {
        click(cx, tab);
        assert_eq!(events.try_recv().unwrap(), turn(2040, mode, true));
        assert!(events.try_recv().is_err());
        for id in [
            "envelope-2006-release",
            "envelope-2010-release",
            "knob-2009",
            "knob-2013",
        ] {
            assert_eq!(cx.debug_bounds(id).is_some(), mode == 0.);
        }
        assert_eq!(cx.debug_bounds("slice-By hand").is_some(), mode == 2.);
    }
    view.update(cx, |v, cx| {
        assert_eq!(v.get(7).unwrap().panel.read(cx).value(2009, cx), 555.)
    });
}

#[gpui::test]
fn instrument_controls_fit_separately_in_every_mode(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    let sample = view.update(cx, |v, cx| v.get(7).unwrap().panel.read(cx).data.clone());
    for loaded in [true, false] {
        for mode in 0..=3 {
            let synth = mode == 3;
            if loaded && synth {
                continue;
            }
            let mut d = sample.clone();
            if !loaded {
                d.zones.clear();
            }
            if synth {
                d.effect = Face::Instrument(Instrument::Synth);
            } else {
                d.values.insert(2040, mode as f64);
            }
            view.update(cx, |v, cx| v.set_data(vec![d], cx));
            let frame = cx.debug_bounds("effect-7").unwrap();
            assert_eq!(frame.size.width, px(900.));
            assert!(frame.size.height <= px(if synth { 520. } else { 664. }));
            let mut ids = vec![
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
            ];
            if synth || mode == 0 {
                ids.extend([
                    "knob-2009",
                    "knob-2013",
                    "envelope-2006-release",
                    "envelope-2010-release",
                ]);
            }
            if synth {
                ids.extend([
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
                ]);
            } else {
                ids.extend(["tab-2040-0", "tab-2040-1", "tab-2040-2"]);
            }
            if loaded {
                ids.extend([
                    "sample-zoom",
                    "sample-height",
                    "sample-0",
                    "sample-1",
                    "sample-time-0",
                    "sample-time-1",
                    "sample-time-2",
                    "sample-bar",
                    "zone-0",
                    "zone-field-0",
                    "zone-field-1",
                    "zone-field-2",
                    "zone-field-3",
                    "zone-field-4",
                    "zone-field-5",
                    "zone-field-6",
                    "zone-field-7",
                    "zone-field-8",
                    "sampler-Loop",
                    "sampler-Reverse",
                    "sampler-Map from C1",
                    "sampler-Remove",
                ]);
                if mode == 2 {
                    ids.extend([
                        "slice-Transients",
                        "slice-Beats",
                        "slice-Equal",
                        "slice-By hand",
                        "slice-First Key",
                        "slice-Key",
                        "slice-map",
                        "slice-learn",
                    ]);
                    // The tools are there already, so the button would do nothing.
                    assert!(cx.debug_bounds("sampler-Slice").is_none());
                } else {
                    ids.extend(["sampler-Slice", "sample-2", "sample-3", "sample-4"]);
                }
            }
            let mut seen = vec![];
            for id in ids {
                let b = cx
                    .debug_bounds(id)
                    .unwrap_or_else(|| panic!("missing {id} in mode {mode}"));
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
    }
}

fn sampler_session() -> (crate::presenters::support::Rig, moss_project_model::SlotId) {
    let mut rig = crate::presenters::support::Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(moss_project_model::TrackKind::Instrument, "Keys", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::Sampler).unwrap();
    (rig, slot)
}

#[gpui::test]
fn decay_holds_only_moved_axes_even_after_returning(cx: &mut TestAppContext) {
    use moss_project_model::UndoScope;
    let (mut rig, slot) = sampler_session();
    let (view, cx) = sampler_panel(cx, 0);
    let mut events = cx.events(&view);
    let none = Modifiers::none();
    let start = center(cx, "envelope-2006-decay");
    let to = start + point(px(20.), px(0.));
    cx.simulate_mouse_down(start, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    let PanelEvent::Turn {
        knobs,
        finished: false,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!()
    };
    assert_eq!(knobs.len(), 1);
    assert_eq!(knobs[0].0, 2007);
    rig.turn_by_hand(slot, &knobs, false).unwrap();
    rig.turn_knobs(slot, &[(2008, Some(30.))]).unwrap();
    view.update(cx, |v, cx| {
        v.set_values(7, &BTreeMap::from([(2008, 30.)]), cx)
    });
    cx.simulate_mouse_move(start, MouseButton::Left, none);
    let PanelEvent::Turn { knobs, .. } = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(knobs.len(), 1);
    view.update(cx, |v, cx| {
        v.set_values(7, &BTreeMap::from([(2007, 0.)]), cx);
        let p = v.get(7).unwrap().panel.read(cx);
        assert_eq!(p.value(2007, cx), knobs[0].1);
        assert_eq!(p.value(2008, cx), 30.);
    });
    cx.simulate_mouse_up(start, MouseButton::Left, none);
    let PanelEvent::Turn {
        knobs,
        finished: true,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!()
    };
    rig.turn_by_hand(slot, &knobs, true).unwrap();
    assert_eq!(rig.knob(slot, 2008), Some(30.));
    rig.undo(UndoScope::Everything).unwrap();
    assert_eq!(rig.knob(slot, 2008), Some(30.));
}

#[gpui::test]
fn hiding_release_finishes_the_displayed_drag_or_text_once(cx: &mut TestAppContext) {
    for typed in [false, true] {
        let (mut rig, slot) = sampler_session();
        let (view, cx) = sampler_panel(cx, 0);
        let mut events = cx.events(&view);
        let none = Modifiers::none();
        let start = center(cx, "envelope-2006-release");
        let value = if typed {
            double(cx, "knob-2009");
            cx.simulate_input("555 ms");
            555.
        } else {
            cx.simulate_mouse_down(start, MouseButton::Left, none);
            cx.simulate_mouse_move(start + point(px(10.), px(0.)), MouseButton::Left, none);
            let PanelEvent::Turn {
                knobs,
                finished: false,
                ..
            } = events.try_recv().unwrap()
            else {
                panic!()
            };
            rig.turn_by_hand(slot, &knobs, false).unwrap();
            knobs[0].1
        };
        view.update(cx, |v, cx| {
            v.set_values(7, &BTreeMap::from([(2040, 1.)]), cx)
        });
        let event = events.try_recv().unwrap();
        assert_eq!(event, turn(2009, value, true));
        let PanelEvent::Turn {
            knobs, finished, ..
        } = event
        else {
            panic!()
        };
        rig.turn_by_hand(slot, &knobs, finished).unwrap();
        assert_eq!(rig.knob(slot, 2009), Some(value));
        rig.undo(moss_project_model::UndoScope::Everything).unwrap();
        assert!(rig.project().slot(slot).unwrap().knobs.is_empty());
        cx.simulate_mouse_move(start, MouseButton::Left, none);
        cx.simulate_mouse_up(start, MouseButton::Left, none);
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, cx| {
            v.set_values(7, &BTreeMap::from([(2040, 0.)]), cx)
        });
        assert!(cx.debug_bounds("text-field").is_none());
        assert!(events.try_recv().is_err());
    }
}

#[gpui::test]
fn losing_either_slice_cancels_a_set_shift(cx: &mut TestAppContext) {
    for index in [1, 0] {
        let (view, cx) = sliced_panel(cx);
        let mut events = cx.events(&view);
        let option = Modifiers {
            alt: true,
            ..Modifiers::none()
        };
        let at = center(cx, "sample-0");
        let to = at + point(px(42.), px(0.));
        cx.simulate_mouse_down(at, MouseButton::Left, option);
        cx.simulate_mouse_move(to, MouseButton::Left, option);
        change_zones(&view, cx, |zones| {
            zones.remove(index);
        });
        cx.simulate_mouse_up(to, MouseButton::Left, option);
        assert!(events.try_recv().is_err());
    }
}

#[gpui::test]
fn leaving_slice_mode_cancels_the_wait_for_hits(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    change_zones(&view, cx, |zones| zones[0].zone.end = 48000);
    click(cx, "tab-2040-2");
    click(cx, "slice-Transients");
    click(cx, "tab-2040-0");
    assert!(cx.debug_bounds("slice-Transients").is_none());
    let mut events = cx.events(&view);
    change_zones(&view, cx, |zones| {
        zones[0].analysis = Some(std::sync::Arc::new(moss_project_session::Analysis {
            mode: moss_project_model::FlexMode::Slicing,
            transients: vec![moss_project_session::Transient {
                frame: 24000,
                strength: 1.,
            }],
        }))
    });
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn another_person_leaving_slice_mode_cancels_the_drag_of_its_tools(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    change_zones(&view, cx, |zones| zones[0].zone.end = 48000);
    let slot = view.read_with(cx, |v, _| v.stack[0].slot);
    for leaves in [false, true] {
        click(cx, "tab-2040-2");
        let mut events = cx.events(&view);
        let at = center(cx, "slice-First Key");
        let to = at - point(px(0.), px(40.));
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        if leaves {
            view.update(cx, |v, cx| v.set_values(slot, &[(2040, 0.)].into(), cx));
            cx.run_until_parked();
            assert!(cx.debug_bounds("slice-First Key").is_none());
        }
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        assert_eq!(events.try_recv().is_err(), leaves);
    }
}

#[gpui::test]
fn first_waveform_click_uses_an_isolated_free_key(cx: &mut TestAppContext) {
    use moss_project_model::{FileHash, Zone};
    let (mut rig, slot) = sampler_session();
    let (view, cx) = sampler_panel(cx, 0);
    change_zones(&view, cx, |zones| {
        let template = zones.pop().unwrap();
        for (low, high) in [(48, 48), (36, 47), (49, 60), (62, 127)] {
            let zone = Zone {
                root: low,
                keys: (low, high),
                ..Zone::new(FileHash([low; 32]), 48000)
            };
            let id = rig
                .edit(|e| e.add_named_zone(slot, zone, "Sample"))
                .unwrap();
            zones.push(ZoneView {
                id,
                zone,
                ..template.clone()
            });
        }
    });
    click(cx, "zone-0");
    click(cx, "sampler-Slice");
    let mut events = cx.events(&view);
    click(cx, "slice-area-0");
    let PanelEvent::Slice(id, edit) = events.try_recv().unwrap() else {
        panic!()
    };
    let set = rig.edit(|e| e.edit_slices(id, edit)).unwrap();
    assert_eq!((set[0].1.keys, set[1].1.keys), ((48, 48), (61, 61)));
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
fn the_drop_preview_scrolls_with_the_sample(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    cx.simulate_resize(MIN_WINDOW);
    view.update(cx, |v, cx| {
        v.show_sample(
            Some(SamplePreview::new(
                moss_project_model::SlotId::from_raw(7),
                "Drop.wav".into(),
            )),
            cx,
        );
    });
    let preview = center(cx, "sample-preview");
    let sample = center(cx, "sample-bar");
    cx.simulate_event(ScrollEvent {
        position: point(px(550.), px(420.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-90.))),
        ..Default::default()
    });
    let movement = center(cx, "sample-bar") - sample;
    assert!(movement.y < px(0.));
    assert_eq!(center(cx, "sample-preview"), preview + movement);
}

#[gpui::test]
fn minimum_window_scroll_reaches_the_envelope_and_leaves_controls_the_wheel(
    cx: &mut TestAppContext,
) {
    let (view, cx) = sampler_panel(cx, 0);
    let mut events = cx.events(&view);
    cx.simulate_resize(MIN_WINDOW);
    let scroll = |cx: &mut VisualTestContext, position, dy| {
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            ..Default::default()
        })
    };
    let tab = center(cx, "tab-2040-0");
    scroll(cx, point(px(550.), px(175.)), -300.);
    assert_eq!(center(cx, "tab-2040-0"), tab);
    scroll(cx, point(px(550.), px(420.)), -300.);
    assert!(cx.debug_bounds("knob-2009").unwrap().bottom() <= MIN_WINDOW.height);
    let at = center(cx, "knob-2009");
    scroll(cx, at, 50.);
    assert!(matches!(events.try_recv(), Ok(PanelEvent::Turn { knobs, .. }) if knobs[0].0 == 2009));
    assert_eq!(center(cx, "knob-2009"), at);
    double(cx, "knob-2009");
    assert!(cx.debug_bounds("text-field").is_some());
}

#[cfg(feature = "drive")]
#[gpui::test]
fn sampler_scripts_identify_each_range_and_the_selected_mode(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(widgets::Registry::default()));
    let (_view, cx) = sampler_panel(cx, 0);
    cx.read(|cx| {
        let controls = &cx.global::<widgets::Registry>().0;
        for name in [
            "Velocity Low",
            "Velocity High",
            "Key Low",
            "Key High",
            "Classic selected",
        ] {
            assert!(controls.iter().any(|c| c.text.starts_with(name)), "{name}");
        }
    });
}

#[gpui::test]
fn too_many_equal_parts_fit_on_one_notice_line(cx: &mut TestAppContext) {
    let (_view, cx) = sampler_panel(cx, 0);
    click(cx, "sampler-Slice");
    click(cx, "slice-Equal");
    let notice = cx.debug_bounds("slice-notice").unwrap();
    assert!(notice.size.width <= px(142.) && notice.size.height <= px(16.));
}

#[gpui::test]
fn choosing_one_shot_commits_typed_release(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    let mut events = cx.events(&view);
    double(cx, "knob-2013");
    cx.simulate_input("555 ms");
    click(cx, "tab-2040-1");
    assert_eq!(events.try_recv().unwrap(), turn(2013, 555., true));
    assert_eq!(events.try_recv().unwrap(), turn(2040, 1., true));
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn selecting_another_sample_cancels_the_hidden_cut(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    change_zones(&view, cx, |zones| {
        zones[0].zone.end = 48000;
        let mut other = zones[0].clone();
        other.id = moss_project_model::ZoneId::from_raw(2);
        other.zone.file = moss_project_model::FileHash([2; 32]);
        zones.push(other);
    });
    click(cx, "zone-0");
    click(cx, "sampler-Slice");
    click(cx, "slice-Transients");
    click(cx, "zone-1");
    assert!(cx.debug_bounds("slice-Transients").is_none());
    let mut events = cx.events(&view);
    change_zones(&view, cx, |zones| {
        zones[0].analysis = Some(std::sync::Arc::new(moss_project_session::Analysis {
            mode: moss_project_model::FlexMode::Slicing,
            transients: vec![],
        }))
    });
    assert!(events.try_recv().is_err());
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
fn tabs_cancel_text_that_stays_visible(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    let mut events = cx.events(&view);
    for (tab, mode) in [("tab-2040-0", 0.), ("tab-2040-1", 1.)] {
        double(cx, "knob-2007");
        cx.simulate_input("125 ms");
        click(cx, tab);
        assert_eq!(events.try_recv().unwrap(), turn(2040, mode, true));
        assert!(events.try_recv().is_err());
        assert!(cx.debug_bounds("text-field").is_none());
    }
}

#[gpui::test]
fn wheel_finishes_release_before_one_shot(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    let mut events = cx.events(&view);
    double(cx, "knob-2009");
    cx.simulate_input("555 ms");
    let position = center(cx, "tab-2040-1");
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., 1.)),
        ..Default::default()
    });
    assert_eq!(events.try_recv().unwrap(), turn(2009, 555., true));
    assert_eq!(events.try_recv().unwrap(), turn(2040, 1., true));
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn another_pad_cancels_text_and_finishes_a_drag_before_play(cx: &mut TestAppContext) {
    for drag in [false, true] {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut layer = Panels::default();
            layer.open(
                PanelData {
                    effect: Face::Instrument(Instrument::Drums),
                    ..data(Effect::Compressor)
                },
                cx,
            );
            layer
        });
        cx.simulate_resize(MIN_WINDOW);
        let mut events = cx.events(&view);
        let none = Modifiers::none();
        if drag {
            let at = center(cx, "knob-2100");
            cx.simulate_mouse_down(at, MouseButton::Left, none);
            cx.simulate_mouse_move(at - point(px(0.), px(40.)), MouseButton::Left, none);
            assert_eq!(events.try_recv().unwrap(), turn(2100, 6., false));
        } else {
            double(cx, "knob-2100");
            cx.simulate_input("5");
        }
        click(cx, "pad-38");
        if drag {
            assert_eq!(events.try_recv().unwrap(), turn(2100, 6., true));
        }
        assert_eq!(events.try_recv().unwrap(), PanelEvent::Play(7, 38, None));
        assert_eq!(events.try_recv().unwrap(), PanelEvent::Release(7, 38));
        assert!(events.try_recv().is_err());
    }
}

#[gpui::test]
fn a_quick_tap_lets_go_of_its_pad(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut layer = Panels::default();
        layer.open(
            PanelData {
                effect: Face::Instrument(Instrument::Drums),
                ..data(Effect::Compressor)
            },
            cx,
        );
        layer
    });
    cx.simulate_resize(MIN_WINDOW);
    let mut events = cx.events(&view);
    let pad = center(cx, "pad-38");
    tap(cx, pad);
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Play(7, 38, None));
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Release(7, 38));
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn a_quick_tap_lets_go_of_its_zone(cx: &mut TestAppContext) {
    let (view, cx) = sampler_panel(cx, 0);
    let mut events = cx.events(&view);
    let zone = center(cx, "zone-0");
    tap(cx, zone);
    let id = moss_project_model::ZoneId::from_raw(1);
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Preview(id, true));
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Preview(id, false));
    assert!(events.try_recv().is_err());
}

/// “V” hides all panels, also while the button is down on a pad.
#[gpui::test]
fn a_panel_that_closes_lets_go_of_its_pad(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut layer = Panels::default();
        layer.open(
            PanelData {
                effect: Face::Instrument(Instrument::Drums),
                ..data(Effect::Compressor)
            },
            cx,
        );
        layer
    });
    cx.simulate_resize(MIN_WINDOW);
    let mut events = cx.events(&view);
    let pad = center(cx, "pad-38");
    cx.simulate_mouse_down(pad, MouseButton::Left, Modifiers::none());
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Play(7, 38, None));
    view.update(cx, |panels, cx| panels.close(7, cx));
    cx.run_until_parked();
    cx.simulate_mouse_up(pad, MouseButton::Left, Modifiers::none());
    assert_eq!(
        events.try_recv().ok(),
        Some(PanelEvent::Release(7, 38)),
        "the note sounds on"
    );
}

#[cfg(feature = "drive")]
#[gpui::test]
fn sampler_knobs_precede_their_envelopes(cx: &mut TestAppContext) {
    let (_, cx) = sampler_panel(cx, 0);
    let controls = cx.update(|w, cx| {
        cx.set_global(widgets::Registry::default());
        w.refresh();
        w.draw(cx).clear(cx);
        cx.remove_global::<widgets::Registry>().0
    });
    let index = |id: &str| controls.iter().position(|c| c.id.as_ref() == id).unwrap();
    assert!(index("knob-2000") < index("knob-2001"));
    assert!(index("knob-2004") < index("envelope-2010-attack"));
    assert!(index("knob-2015") < index("envelope-2006-attack"));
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
