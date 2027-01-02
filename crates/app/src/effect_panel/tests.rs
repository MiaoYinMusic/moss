//! Exercise effect panel gestures.

use super::*;
use crate::application::MIN_WINDOW;
use gpui::{
    FocusHandle, InputEvent, Modifiers, MouseUpEvent, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext,
};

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

/// Goes on with the Tab key until this is true.
pub(crate) fn tab_until(
    cx: &mut VisualTestContext,
    mut tab: impl FnMut(&mut VisualTestContext),
    mut is_there: impl FnMut(&mut VisualTestContext) -> bool,
) {
    // No window has so many stops.
    for _ in 0..100 {
        if is_there(cx) {
            return;
        }
        tab(cx);
    }
    panic!("Tab does not reach it, and is at {}", name_in_focus(cx));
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
    let (view, cx) = setup(cx, Effect::Gain);
    let mut events = cx.events(&view);
    double(cx, "knob-0");
    cx.simulate_input("bad");
    cx.simulate_keystrokes("enter");
    assert!(cx.debug_bounds("text-field").is_some());
    cx.simulate_keystrokes("escape");
    assert!(events.try_recv().is_err());
    double(cx, "knob-0");
    cx.simulate_input("6 dB");
    cx.simulate_keystrokes("enter");
    assert_eq!(events.try_recv().unwrap(), turn(0, 6., true));
    let at = center(cx, "knob-0");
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
            knobs: vec![0]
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
    assert_eq!(knobs[0].0, 0);
    assert!(knobs[0].1 > 0. && knobs[0].1 < 6.);
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::OpenMenu {
            slot: 7,
            knob: 0,
            at
        }
    );
    assert!(events.try_recv().is_err());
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
    let (view, cx) = setup(cx, Effect::Gain);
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
                data(Effect::Gain),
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
