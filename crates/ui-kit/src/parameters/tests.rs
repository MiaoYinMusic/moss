use super::*;
use gpui::{Entity, Modifiers, MouseDownEvent, TestAppContext, VisualTestContext, point, size};
use moss_sound_kit::{Unit::*, choice, list, range};
use std::{cell::Cell, rc::Rc};

const TABLE: &[Parameter] = &[
    range(2006, "Attack", Milliseconds, 0., 200., 6600., 6.),
    range(2007, "Decay", Milliseconds, 0., 200., 6600., 380.),
    range(2008, "Sustain", Percent, 0., 50., 100., 100.),
    range(2009, "Release", Milliseconds, 0., 200., 6600., 240.),
    choice(2040, "Mode", &["A", "B", "C"], 0.),
];

struct View(Entity<Parameters>, FocusHandle);
impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.0.read(cx);
        let frame = div()
            .track_focus(&self.1)
            .size_full()
            .child(p.tabs(div().flex().w(px(258.)).h(px(26.)), 2040))
            .child(p.envelope_card(
                div().relative().w(px(435.)).h(px(134.)),
                "Level",
                EnvelopeKnobs {
                    ids: [2006, 2007, 2008, 2009],
                    release: true,
                    level: moss_sound_kit::envelope_level,
                },
                false,
                28.,
            ));
        p.panel(frame, size(px(435.), px(160.)))
    }
}

fn setup(cx: &mut TestAppContext) -> (Entity<Parameters>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|w, cx| {
        let p = cx.new(|cx| Parameters::new(TABLE, None, cx));
        cx.observe(&p, |_, _, cx| cx.notify()).detach();
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        View(p, focus)
    });
    cx.simulate_resize(size(px(480.), px(200.)));
    (cx.read(|cx| view.read(cx).0.clone()), cx)
}
fn turn(id: u16, v: f64, finished: bool) -> Edit {
    Edit::Turn {
        values: vec![(id, v)],
        finished,
    }
}
fn center(cx: &mut VisualTestContext, id: &'static str) -> Pos {
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center()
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

#[test]
fn times_round_to_the_precision_of_the_unit_on_screen() {
    for (time, shown) in [
        (-1250., "−1.25 s"),
        (-0.04, "0 ms"),
        (0.08, "0.1 ms"),
        (5., "5 ms"),
        (79.24, "79.2 ms"),
        (99.96, "100 ms"),
        (374.8, "375 ms"),
        (999.49, "999 ms"),
        (999.5, "1 s"),
        (1254.9, "1.25 s"),
    ] {
        assert_eq!(ms(time), shown);
    }
}

#[test]
fn typed_times_accept_optional_units_and_require_a_finite_number() {
    let time = range(1, "Time", Milliseconds, -2000., 0., 2000., 0.);
    let read = |input| text::typed(&time, input);
    for (input, time) in [
        ("250", 250.),
        ("250 ms", 250.),
        ("  250  MS  ", 250.),
        ("1.5 s", 1500.),
        ("1.5s", 1500.),
        ("−1.5S", -1500.),
    ] {
        assert_eq!(read(input), Some(time));
    }
    for input in ["", "s", "1.5 h", "NaN", "-Inf", "Infinity ms", "1e308 s"] {
        assert_eq!(read(input), None);
    }
}

#[gpui::test]
fn accepting_a_rounded_time_without_typing_keeps_the_knob_value(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let mut events = cx.events::<Edit, _>(&view);
    view.update(cx, |p, cx| {
        p.put(2007, 12.34);
        cx.notify();
    });
    double(cx, "knob-2007");
    cx.read(|cx| {
        let edit = view.read(cx).edit.as_ref().unwrap();
        assert_eq!(edit.editor.field.read(cx).text(), "12.3 ms");
    });
    cx.simulate_keystrokes("enter");
    cx.read(|cx| {
        let p = view.read(cx);
        assert!(p.edit.is_none());
        assert_eq!(p.value(2007), 12.34);
    });
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn handles_share_reset_menu_and_text_entry_with_the_values(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let mut events = cx.events::<Edit, _>(&view);
    let none = Modifiers::none();
    for (id, knob) in [
        ("envelope-2006-decay", 2007),
        ("envelope-2006-sustain", 2008),
        ("tab-2040-2", 2040),
    ] {
        let at = center(cx, id);
        cx.simulate_mouse_down(at, MouseButton::Right, none);
        cx.simulate_mouse_up(at, MouseButton::Right, none);
        assert_eq!(events.try_recv().unwrap(), Edit::Menu { id: knob, at });
    }
    double(cx, "envelope-2006-decay");
    cx.simulate_input("90 ms");
    cx.simulate_keystrokes("enter");
    assert_eq!(events.try_recv().unwrap(), turn(2007, 90., true));
    double(cx, "knob-2008");
    cx.simulate_input("25");
    cx.simulate_keystrokes("enter");
    assert_eq!(events.try_recv().unwrap(), turn(2008, 25., true));
    let at = center(cx, "envelope-2006-decay");
    cx.simulate_click(at, Modifiers { alt: true, ..none });
    assert_eq!(events.try_recv().unwrap(), Edit::Reset(vec![2007, 2008]));
    view.update(cx, |p, _| {
        assert_eq!((p.value(2007), p.value(2008)), (380., 100.));
    });
    double(cx, "envelope-2006-sustain");
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds("text-field").is_none());
    assert!(events.try_recv().is_err());
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn shift_wheel_turns_a_knob_in_finer_steps(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let position = center(cx, "knob-2008");
    let unit = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let p = view.read(cx);
            p.parameter(2008).to_unit(p.value(2008))
        })
    };
    let before = unit(cx);
    cx.simulate_event(gpui::ScrollEvent {
        position,
        modifiers: Modifiers::shift(),
        delta: gpui::ScrollDelta::Lines(point(-1., 0.)),
        ..Default::default()
    });
    assert!((before - unit(cx) - 0.002).abs() < 1e-6);
}

#[gpui::test]
fn the_keys_move_through_the_columns_of_a_long_list(cx: &mut TestAppContext) {
    const NOTES: &[Parameter] = &[choice(
        1,
        "Note",
        &["A", "B", "C", "D", "E", "F", "G", "H", "I", "J"],
        4.,
    )];
    let view = cx.new(|cx| Parameters::new(NOTES, None, cx));
    let mut events = cx.events::<Edit, _>(&view);
    let press = |key: &'static str, cx: &mut TestAppContext| {
        let event = KeyDownEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        view.update(cx, |p, cx| p.menu_key(&event, cx))
    };
    assert!(!press("down", cx));
    // A B C
    // D E F
    // G H I
    // J
    for (keys, wanted) in [
        ("enter", 4.),
        ("right enter", 5.),
        ("right right enter", 6.),
        ("down down enter", 7.),
        ("left down down enter", 9.),
        ("up up left enter", 0.),
        ("space delete escape", 4.),
    ] {
        view.update(cx, |p, cx| {
            p.put(1, 4.);
            p.open_choices(1, cx);
        });
        for key in keys.split(' ') {
            assert!(press(key, cx), "{keys}");
        }
        view.update(cx, |p, _| {
            assert!(!p.has_menu(), "{keys}");
            assert_eq!(p.value(1), wanted, "{keys}");
        });
        if !keys.ends_with("escape") {
            assert_eq!(events.try_recv().unwrap(), turn(1, wanted, true));
        }
        assert!(events.try_recv().is_err());
    }
}

#[gpui::test]
fn the_owner_can_show_a_list_itself(cx: &mut TestAppContext) {
    const TWO: &[Parameter] = &[
        choice(1, "Table", &["Saw", "Bow"], 0.),
        choice(2, "Shape", &["Sine", "Saw"], 0.),
    ];
    let view = cx.new(|cx| Parameters::new(TWO, None, cx));
    let own = Rc::new(Cell::new(0));
    let id = own.clone();
    cx.update(|cx| {
        cx.subscribe(&view, move |_, list: &OwnList, _| id.set(list.0))
            .detach();
    });
    view.update(cx, |p, cx| {
        p.set_own_lists(&[1]);
        p.open_choices(1, cx);
        assert!(!p.has_menu());
        p.open_choices(2, cx);
        assert!(p.has_menu());
    });
    assert_eq!(own.get(), 1);
}

#[gpui::test]
fn nobody_gets_beyond_the_last_item_of_a_list(cx: &mut TestAppContext) {
    const TABLE: &[Parameter] = &[list(1, "Table", &["Saw", "Glass", "Bow"], 128, 0.)];
    struct One(Entity<Parameters>);
    impl Render for One {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let p = self.0.read(cx);
            p.panel(
                div().size_full().child(p.control(1, true)),
                size(px(90.), px(90.)),
            )
        }
    }
    // Its own place for the menu leaves the field free to drag.
    let (view, cx) = cx.add_window_view(|_, cx| {
        let p = cx.new(|cx| Parameters::new(TABLE, Some(|_, _| (0., 0.)), cx));
        cx.observe(&p, |_, _, cx| cx.notify()).detach();
        One(p)
    });
    let view = cx.read(|cx| view.read(cx).0.clone());
    let at = center(cx, "knob-1");
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    for (up, item) in [(24., 1.), (48., 2.), (480., 2.), (456., 1.)] {
        cx.simulate_mouse_move(at - point(px(0.), px(up)), MouseButton::Left, none);
        cx.read(|cx| assert_eq!(view.read(cx).value(1), item, "{up}"));
    }
    cx.simulate_mouse_up(at, MouseButton::Left, none);
    for item in [2., 2.] {
        cx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(9.))),
            ..Default::default()
        });
        cx.read(|cx| assert_eq!(view.read(cx).value(1), item));
    }
}

/// The values of the items do not say where these stand.
#[gpui::test]
fn a_drag_and_the_wheel_go_through_six_items_in_order(cx: &mut TestAppContext) {
    const VALUES: [f64; 6] = [0.2, 0., 0.4, 1., 1.4, 2.];
    const TABLE: &[Parameter] =
        &[choice(1, "Slope", &["6", "12", "18", "24", "36", "48"], 1.).stored(&VALUES)];
    struct One(Entity<Parameters>);
    impl Render for One {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let p = self.0.read(cx);
            let frame = div()
                .size_full()
                .child(p.control(1, true))
                .child(p.tabs(div().absolute().top(px(60.)).w(px(300.)).h(px(20.)), 1));
            p.panel(frame, size(px(300.), px(90.)))
        }
    }
    let (view, cx) = cx.add_window_view(|_, cx| {
        let p = cx.new(|cx| Parameters::new(TABLE, Some(|_, _| (0., 0.)), cx));
        cx.observe(&p, |_, _, cx| cx.notify()).detach();
        One(p)
    });
    let view = cx.read(|cx| view.read(cx).0.clone());
    let value = |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).value(1));
    assert_eq!(value(cx), 0.);
    let at = center(cx, "knob-1");
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    for (up, item) in [(9.6, 2), (19.2, 3), (28.8, 4), (99., 5), (89.4, 4), (0., 0)] {
        cx.simulate_mouse_move(at - point(px(0.), px(up)), MouseButton::Left, none);
        assert_eq!(value(cx), VALUES[item], "{up}");
    }
    cx.simulate_mouse_up(at, MouseButton::Left, none);
    for item in [1, 2, 3, 4, 5, 5] {
        cx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(9.))),
            ..Default::default()
        });
        assert_eq!(value(cx), VALUES[item]);
    }
    let tab = center(cx, "tab-1-2");
    cx.simulate_click(tab, none);
    assert_eq!(value(cx), 0.4);
    view.update(cx, |p, cx| {
        p.open_choices(1, cx);
        for key in ["down", "enter"] {
            let event = KeyDownEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            p.menu_key(&event, cx);
        }
        assert_eq!(p.value(1), 1.);
        assert_eq!(value_of(&TABLE[0], 0.4), "18");
    });
}

#[gpui::test]
fn a_later_vertical_move_starts_at_the_sustain_now_on_screen(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let mut events = cx.events::<Edit, _>(&view);
    let none = Modifiers::none();
    let start = center(cx, "envelope-2006-decay");
    let to = start + point(px(20.), px(0.));
    cx.simulate_mouse_down(start, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    events.try_recv().unwrap();
    view.update(cx, |v, cx| {
        v.update_values(&BTreeMap::from([(2008, 60.)]));
        cx.notify();
    });
    cx.simulate_mouse_move(to + point(px(0.), px(27.)), MouseButton::Left, none);
    let Edit::Turn { values: knobs, .. } = events.try_recv().unwrap() else {
        panic!()
    };
    assert!((knobs[1].1 - 10.).abs() < 1e-6);
}

#[gpui::test]
fn escape_restores_a_pull_and_reports_every_knob_it_lets_go(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let mut events = cx.events::<Edit, _>(&view);
    let none = Modifiers::none();
    let start = center(cx, "envelope-2006-decay");
    let across = start + point(px(20.), px(0.));
    let down = across + point(px(0.), px(27.));
    cx.simulate_mouse_down(start, MouseButton::Left, none);
    cx.simulate_mouse_move(across, MouseButton::Left, none);
    assert!(matches!(
        events.try_recv(),
        Ok(Edit::Turn {
            finished: false,
            ..
        })
    ));

    // The second axis was free to follow the song until the hand moved it.
    view.update(cx, |v, cx| {
        v.update_values(&BTreeMap::from([(2008, 60.)]));
        cx.notify();
    });
    cx.simulate_mouse_move(down, MouseButton::Left, none);
    let Edit::Turn {
        values,
        finished: false,
    } = events.try_recv().unwrap()
    else {
        panic!("the second axis must turn");
    };
    assert_eq!(
        values.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [2007, 2008]
    );

    view.update(cx, |p, cx| {
        assert!(p.escape(cx));
        assert_eq!((p.value(2007), p.value(2008)), (380., 60.));
    });
    assert_eq!(events.try_recv().unwrap(), Edit::LetGo(vec![2007, 2008]));
    cx.simulate_mouse_up(down, MouseButton::Left, none);
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn losing_the_button_or_window_finishes_once(cx: &mut TestAppContext) {
    for deactivate in [false, true] {
        let (view, cx) = setup(cx);
        cx.update(|w, _| w.activate_window());
        cx.run_until_parked();
        let mut events = cx.events::<Edit, _>(&view);
        let from = center(cx, "knob-2007");
        let to = from - point(px(0.), px(20.));
        let none = Modifiers::none();
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        let Edit::Turn {
            values,
            finished: false,
        } = events.try_recv().unwrap()
        else {
            panic!()
        };
        if deactivate {
            cx.deactivate_window();
            cx.run_until_parked();
        } else {
            cx.simulate_mouse_move(to, None, none)
        }
        assert_eq!(
            events.try_recv().unwrap(),
            Edit::Turn {
                values,
                finished: true
            }
        );
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        assert!(events.try_recv().is_err());
    }
}

#[gpui::test]
fn a_tab_cancels_text_before_switching_and_restores_focus(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let mut events = cx.events::<Edit, _>(&view);
    let previous = cx.update(|w, cx| w.focused(cx).unwrap());
    double(cx, "knob-2007");
    cx.simulate_input("125 ms");
    view.update(cx, |p, _| {
        p.update_values(&[(2007, 99.)].into());
        p.sync(&Values::new(), &BTreeSet::new());
        assert_eq!(p.value(2007), 380.);
    });
    let at = center(cx, "tab-2040-1");
    cx.simulate_click(at, Modifiers::none());
    assert_eq!(events.try_recv().unwrap(), turn(2040, 1., true));
    assert!(events.try_recv().is_err());
    cx.update(|w, _| assert!(previous.is_focused(w)));
}

#[gpui::test]
fn hiding_the_second_axis_finishes_once(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let mut events = cx.events::<Edit, _>(&view);
    let at = center(cx, "envelope-2006-decay");
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        at + point(px(0.), px(27.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    let Edit::Turn { values, .. } = events.try_recv().unwrap() else {
        panic!()
    };
    view.update(cx, |p, cx| {
        assert_eq!(
            p.finish_hidden(&[2008], cx),
            Some(Edit::Turn {
                values,
                finished: true
            })
        );
        assert!(p.finish(true).is_none());
    });
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn unknown_updates_are_skipped(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    view.update(cx, |p, _| {
        assert!(!p.update_values(&[(999, 2.)].into()));
        assert!(!p.sync(&[(999, 2.)].into(), &BTreeSet::new()));
        assert!(!p.values().contains_key(&999));
    });
}

#[gpui::test]
#[should_panic(expected = "unknown parameter 999")]
fn unknown_controls_name_the_missing_id(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    view.update(cx, |p, _| p.control(999, false));
}

#[gpui::test]
#[should_panic(expected = "card needs at least one parameter")]
fn empty_cards_fail_clearly(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    view.update(cx, |p, _| p.card(div(), "Tone", &[]));
}

#[gpui::test]
#[should_panic(expected = "tabs need a choice")]
fn tabs_reject_ranges(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    view.update(cx, |p, _| p.tabs(div(), 2006));
}

#[gpui::test]
#[should_panic(expected = "duplicate parameter 2006")]
fn duplicate_ids_fail_at_construction(cx: &mut TestAppContext) {
    const BAD: &[Parameter] = &[TABLE[0], TABLE[0]];
    cx.new(|cx| Parameters::new(BAD, None, cx));
}

#[gpui::test]
fn hiding_a_field_does_not_focus_the_previous_control(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let previous = cx.update(|w, cx| w.focused(cx).unwrap());
    double(cx, "knob-2009");
    cx.simulate_input("555 ms");
    let edit = view.update(cx, |p, cx| p.finish_hidden(&[2009], cx));
    assert_eq!(edit, Some(turn(2009, 555., true)));
    cx.update(|w, _| assert!(!previous.is_focused(w)));
}

mod hands;
mod keyboard;
mod lists;
mod places;
