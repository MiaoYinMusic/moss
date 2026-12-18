//! Exercise effect panel gestures.

use super::*;
use gpui::{FocusHandle, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext};
use std::{cell::Cell, rc::Rc};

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
    }
}

fn setup(cx: &mut TestAppContext, effect: Effect) -> (Entity<Panels>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut layer = Panels::default();
        layer.open(data(effect), cx);
        layer
    });
    cx.simulate_resize(size(px(1120.), px(480.)));
    (view, cx)
}

fn center(cx: &mut VisualTestContext, id: &'static str) -> Pos {
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center()
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    let at = center(cx, id);
    cx.simulate_click(at, Modifiers::none());
}

fn double(cx: &mut VisualTestContext, id: &'static str) {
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
        assert_eq!(p.value(0), knobs[0].1);
        assert_eq!(p.value(1), 8.);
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
        assert_eq!(v.get(7).unwrap().panel.read(cx).value(0), -60.);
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
                ..data(Effect::Gain)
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
    cx.simulate_resize(size(px(1120.), px(480.)));
    assert_eq!(
        cx.debug_bounds("effect-7").unwrap().bottom_right(),
        point(px(1120.), px(480.))
    );
    view.update(cx, |v, cx| {
        v.open(
            PanelData {
                slot: 8,
                ..data(Effect::Gain)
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
                7,
                Meters {
                    input: [input; 2],
                    output: [0.6, 0.3],
                    reduction: 0.,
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
            v.open(data(Effect::Gain), cx);
            v
        });
        Project {
            focus,
            layer,
            clicks: 0,
            plays: 0,
        }
    });
    cx.simulate_resize(size(px(1120.), px(480.)));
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
    for &effect in Effect::ALL {
        let (_, cx) = cx.add_window_view(|_, cx| capture::example(effect, cx));
        cx.simulate_resize(size(px(1120.), px(480.)));
        let controls = cx.update(|w, cx| {
            cx.set_global(widgets::Registry::default());
            w.refresh();
            w.draw(cx).clear(cx);
            cx.remove_global::<widgets::Registry>().0
        });
        let frame = cx.debug_bounds("effect-1").unwrap();
        let screen = Rect::new(Pos::default(), size(px(1120.), px(480.)));
        assert_eq!(screen.intersect(&frame), frame);
        let mut seen = vec![];
        for param in effect.parameters() {
            let id = format!("knob-{}", param.id);
            let control = controls
                .iter()
                .find(|c| c.id.as_ref() == id)
                .unwrap_or_else(|| panic!("{effect:?} missing {id}"));
            assert_eq!(control.text.as_ref(), param.name);
            let b = control.bounds;
            assert_eq!(b.intersect(&frame), b);
            assert!(
                b.size.width >= px(70.) && b.size.height >= px(20.),
                "{effect:?} {id} {b:?}"
            );
            for (other, bounds) in &seen {
                assert!(
                    b.intersect(bounds).is_empty(),
                    "{effect:?} {id} intersects {other}"
                );
            }
            seen.push((id, b));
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
    view.update(cx, |v, cx| v.set_data(Vec::new(), cx));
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
