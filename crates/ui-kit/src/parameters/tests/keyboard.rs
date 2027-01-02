//! Hidden-window checks for keys, focus and parameter gestures.
use super::*;
use moss_sound_kit::switch;

const KEYS: &[Parameter] = &[
    range(1, "Mix", Percent, 0., 50., 100., 50.),
    range(2, "Tune", Semitones, -24., 0., 24., 0.),
    list(3, "Mode", &["A", "B", "C", "D", "E"], 128, 2.),
    switch(4, "Hold", false),
];
const OTHER: &[Parameter] = &[switch(5, "On", false)];

struct Panel {
    main: Option<Entity<Parameters>>,
    other: Entity<Parameters>,
    tracks: FocusHandle,
    show: bool,
    clip: bool,
    ring: bool,
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let other = self.other.read(cx);
        let body = div()
            .flex()
            .gap(px(8.))
            .h(px(80.))
            .child(div().w(px(100.)).child(other.panel(
                div().size_full().child(other.control(5, true)),
                size(px(100.), px(80.)),
            )));
        let frame = div().size_full().track_focus(&self.tracks);
        let Some(p) = self.main.as_ref().map(|p| p.read(cx)) else {
            return frame.child(body);
        };
        let body = body.when(self.show, |body| {
            let ring = div().size(px(70.));
            let choice = if self.ring {
                p.ring_knob(ring, 3).into_any_element()
            } else {
                p.control(3, true).into_any_element()
            };
            body.child(
                div()
                    .w(px(100.))
                    .when(self.clip, |d| d.h(px(0.)).overflow_hidden())
                    .child(div().h(px(80.)).child(p.control(1, true))),
            )
            .child(div().w(px(100.)).child(p.control(2, true)))
            .child(div().w(px(100.)).child(choice))
            .child(div().w(px(100.)).child(p.control(4, true)))
        });
        let panel = p.panel(body, size(px(540.), px(160.)));
        frame.child(panel).when(self.show, |frame| {
            let button = div()
                .size(px(48.))
                .id("custom-stop")
                .debug_selector(|| "custom-stop".into());
            frame.child(
                p.stop(button, "custom", cx)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            )
        })
    }
}

fn panel(
    cx: &mut TestAppContext,
    ring: bool,
) -> (Entity<Panel>, Entity<Parameters>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|w, cx| {
        let main = cx.new(|cx| Parameters::new(KEYS, cx));
        let other = cx.new(|cx| Parameters::new(OTHER, cx));
        cx.observe(&main, |_, _, cx| cx.notify()).detach();
        cx.observe(&other, |_, _, cx| cx.notify()).detach();
        let tracks = cx.focus_handle().tab_stop(true);
        tracks.focus(w, cx);
        Panel {
            main: Some(main),
            other,
            tracks,
            show: true,
            clip: false,
            ring,
        }
    });
    cx.simulate_resize(size(px(560.), px(180.)));
    let parameters = cx.read(|cx| view.read(cx).main.as_ref().unwrap().clone());
    (view, parameters, cx)
}

fn keyboard_event(key: &'static str) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: gpui::Keystroke::parse(key).unwrap(),
        is_held: false,
        prefer_character_input: false,
    }
}

fn key(p: &Entity<Parameters>, cx: &mut VisualTestContext, key: &'static str) -> bool {
    cx.update(|w, cx| p.update(cx, |p, cx| p.key(&keyboard_event(key), w, cx)))
}

fn tab(p: &Entity<Parameters>, cx: &mut VisualTestContext) -> FocusHandle {
    cx.update(|w, cx| {
        assert!(Parameters::tab(&[p], false, w, cx));
        w.focused(cx).unwrap()
    })
}

fn check_turns(
    p: &Entity<Parameters>,
    cx: &mut VisualTestContext,
    id: u16,
    keys: &[(&'static str, f64)],
) {
    let mut events = cx.events::<Edit, _>(p);
    for &(stroke, expected) in keys {
        assert!(key(p, cx, stroke), "{stroke}");
        let Edit::Turn { values, finished } = events.try_recv().unwrap() else {
            panic!("expected a turn from {stroke}");
        };
        assert!(finished);
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].0, id);
        assert!(
            (values[0].1 - expected).abs() < 1e-8,
            "{stroke}: {values:?}"
        );
    }
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn tab_moves_through_the_knobs_in_order(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    for (id, default) in [(1, 50.), (2, 0.), (3, 2.), (4, 0.)] {
        tab(&p, cx);
        assert!(key(&p, cx, "end"));
        cx.read(|cx| {
            assert_ne!(p.read(cx).value(id), default);
        });
    }
}

#[gpui::test]
fn a_row_of_tabs_is_one_stop(cx: &mut TestAppContext) {
    let (p, cx) = setup(cx);
    let row = tab(&p, cx);
    assert!(key(&p, cx, "right"));
    cx.read(|cx| assert_eq!(p.read(cx).value(2040), 1.));
    cx.update(|w, _| assert!(row.is_focused(w)));
    // A press on the lit one does nothing either.
    assert!(key(&p, cx, "enter"));
    cx.read(|cx| assert!(!p.read(cx).has_menu()));
    let next = tab(&p, cx);
    assert_ne!(row, next);
    assert!(key(&p, cx, "end"));
    cx.read(|cx| assert_eq!(p.read(cx).value(2006), 6600.));
}

#[gpui::test]
fn a_grip_is_not_a_tab_stop(cx: &mut TestAppContext) {
    let (p, cx) = setup(cx);
    let row = tab(&p, cx);
    for _ in 0..4 {
        assert_ne!(tab(&p, cx), row);
    }
    assert_eq!(tab(&p, cx), row);
}

#[gpui::test]
fn tab_stays_with_the_given_parameters(cx: &mut TestAppContext) {
    let (view, p, cx) = panel(cx, false);
    let other = cx.read(|cx| view.read(cx).other.clone());
    let other_focus = tab(&other, cx);
    let first = tab(&p, cx);
    for _ in 0..4 {
        assert_ne!(tab(&p, cx), other_focus);
    }
    assert_eq!(tab(&p, cx), first);
    cx.update(|w, cx| {
        assert!(Parameters::tab(&[&p], true, w, cx));
        assert!(p.read(cx).has_focus(w));
        assert!(!other.read(cx).has_focus(w));
    });
}

#[gpui::test]
fn tab_between_two_parameter_sets_remembers_the_original_focus(cx: &mut TestAppContext) {
    let (view, p, cx) = panel(cx, false);
    let other = cx.read(|cx| view.read(cx).other.clone());
    cx.update(|w, cx| {
        let both = [&p, &other];
        assert!(Parameters::tab(&both, false, w, cx));
        assert!(other.read(cx).has_focus(w));
        assert!(Parameters::tab(&both, false, w, cx));
        assert!(p.read(cx).has_focus(w));
    });
    view.update(cx, |view, cx| {
        view.show = false;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|w, cx| assert!(view.read(cx).tracks.is_focused(w)));
}

#[gpui::test]
fn tab_skips_others_and_gives_the_focus_back_when_there_are_no_stops(cx: &mut TestAppContext) {
    let (view, p, cx) = panel(cx, false);
    view.update(cx, |view, cx| {
        view.show = false;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        let previous = w.focused(cx).unwrap();
        assert!(!Parameters::tab(&[&p], false, w, cx));
        assert!(previous.is_focused(w));
    });
}

#[gpui::test]
fn a_stop_that_disappears_gives_the_keys_back(cx: &mut TestAppContext) {
    let (view, p, cx) = panel(cx, false);
    for _ in 0..5 {
        tab(&p, cx);
    }
    assert!(!key(&p, cx, "up"));
    let focused = cx.update(|w, cx| w.focused(cx).unwrap());
    let at = center(cx, "custom-stop");
    cx.simulate_click(at, Modifiers::none());
    cx.update(|w, _| assert!(focused.is_focused(w)));
    cx.update(|w, cx| {
        view.update(cx, |view, cx| {
            let fallback = view.other.clone();
            cx.on_focus_lost(w, move |_, w, cx| {
                Parameters::tab(&[&fallback], false, w, cx);
            })
            .detach();
        });
    });
    view.update(cx, |view, cx| {
        view.show = false;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|w, cx| assert!(view.read(cx).tracks.is_focused(w)));
}

#[gpui::test]
fn a_released_panel_gives_the_keys_back_after_its_first_tab(cx: &mut TestAppContext) {
    let (view, p, cx) = panel(cx, false);
    tab(&p, cx);
    drop(p);
    view.update(cx, |view, cx| {
        view.main = None;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|w, cx| assert!(view.read(cx).tracks.is_focused(w)));
}

#[gpui::test]
fn a_clipped_knob_gives_back_focus_and_tab_skips_it(cx: &mut TestAppContext) {
    let (view, p, cx) = panel(cx, false);
    let hidden = tab(&p, cx);
    view.update(cx, |view, cx| {
        view.clip = true;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|w, cx| assert!(view.read(cx).tracks.is_focused(w)));
    assert_ne!(tab(&p, cx), hidden);
    check_turns(&p, cx, 2, &[("up", 1.)]);
}

#[gpui::test]
fn a_range_uses_percent_steps_and_keeps_its_focus_after_typing(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    let knob = tab(&p, cx);
    check_turns(
        &p,
        cx,
        1,
        &[
            ("up", 51.),
            ("shift-right", 51.1),
            ("pageup", 61.1),
            ("end", 100.),
        ],
    );
    let mut events = cx.events::<Edit, _>(&p);
    assert!(key(&p, cx, "end"));
    assert!(events.try_recv().is_err());
    assert!(key(&p, cx, "alt-backspace"));
    assert_eq!(events.try_recv().unwrap(), Edit::Reset(vec![1]));
    assert!(key(&p, cx, "enter"));
    assert!(!key(&p, cx, "up"));
    cx.simulate_input("25");
    cx.simulate_keystrokes("enter");
    assert_eq!(events.try_recv().unwrap(), turn(1, 25., true));
    cx.update(|w, _| assert!(knob.is_focused(w)));
}

#[gpui::test]
fn semitones_step_in_pitch_even_with_shift(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    tab(&p, cx);
    tab(&p, cx);
    check_turns(
        &p,
        cx,
        2,
        &[("up", 1.), ("shift-left", 0.9), ("pagedown", -9.1)],
    );
}

/// An older Moss can leave 2.4 voices in a song. One sees a whole number there.
#[gpui::test]
fn a_key_moves_a_whole_number_by_one(cx: &mut TestAppContext) {
    const WHOLE: &[Parameter] = &[
        range(5, "Voices", Count, 1., 8., 16., 2.4),
        range(6, "Pitch", WholeSemitones, -24., 0., 24., -2.6),
    ];
    struct Two(Entity<Parameters>);
    impl Render for Two {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let p = self.0.read(cx);
            let frame = p.row(div().size_full(), &[5, 6]);
            p.panel(frame, size(px(200.), px(90.)))
        }
    }
    let (view, cx) = cx.add_window_view(|_, cx| {
        let p = cx.new(|cx| Parameters::new(WHOLE, cx));
        cx.observe(&p, |_, _, cx| cx.notify()).detach();
        Two(p)
    });
    let p = cx.read(|cx| view.read(cx).0.clone());
    for (id, turns) in [
        (5, [("up", 3.), ("shift-up", 4.), ("down", 3.)]),
        (6, [("up", -2.), ("shift-down", -3.), ("pageup", 7.)]),
    ] {
        tab(&p, cx);
        check_turns(&p, cx, id, &turns);
    }
}

#[gpui::test]
fn whole_number_keys_keep_the_same_step_with_shift(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    p.update(cx, |p, _| p.set_whole());
    tab(&p, cx);
    check_turns(
        &p,
        cx,
        1,
        &[
            ("left", 49.),
            ("shift-down", 48.),
            ("pageup", 58.),
            ("end", 100.),
        ],
    );
    let mut events = cx.events::<Edit, _>(&p);
    assert!(key(&p, cx, "alt-delete"));
    assert_eq!(events.try_recv().unwrap(), Edit::Reset(vec![1]));
    assert!(key(&p, cx, "enter"));
    cx.simulate_input("43.6");
    cx.simulate_keystrokes("enter");
    assert_eq!(events.try_recv().unwrap(), turn(1, 44., true));
}

#[gpui::test]
fn choice_keys_end_at_the_last_known_item_and_return_opens_the_list(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    for _ in 0..3 {
        tab(&p, cx);
    }
    check_turns(
        &p,
        cx,
        3,
        &[
            ("down", 1.),
            ("shift-right", 2.),
            ("pagedown", 0.),
            ("end", 4.),
        ],
    );
    let mut events = cx.events::<Edit, _>(&p);
    assert!(key(&p, cx, "alt-delete"));
    assert_eq!(events.try_recv().unwrap(), Edit::Reset(vec![3]));
    assert!(key(&p, cx, "enter"));
    cx.read(|cx| assert!(p.read(cx).has_menu()));
    assert!(p.update(cx, |p, cx| p.escape(cx)));

    let mut lists = cx.events::<OwnList, _>(&p);
    p.update(cx, |p, _| p.set_own_lists(&[3]));
    assert!(key(&p, cx, "enter"));
    assert_eq!(lists.try_recv().unwrap().0, 3);
    cx.read(|cx| assert!(!p.read(cx).has_menu()));
}

#[gpui::test]
fn a_switch_uses_direction_and_return_toggles_it(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    for _ in 0..4 {
        tab(&p, cx);
    }
    check_turns(
        &p,
        cx,
        4,
        &[
            ("up", 1.),
            ("shift-left", 0.),
            ("pageup", 1.),
            ("home", 0.),
            ("end", 1.),
            ("enter", 0.),
        ],
    );
    let mut events = cx.events::<Edit, _>(&p);
    assert!(key(&p, cx, "enter"));
    assert_eq!(events.try_recv().unwrap(), turn(4, 1., true));
    assert!(key(&p, cx, "alt-delete"));
    assert_eq!(events.try_recv().unwrap(), Edit::Reset(vec![4]));
}

#[gpui::test]
fn parameter_keys_leave_space_escape_tab_and_letters_alone(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    tab(&p, cx);
    for stroke in [
        "space",
        "escape",
        "tab",
        "a",
        "delete",
        "alt-up",
        "shift-pageup",
        "shift-enter",
    ] {
        assert!(!key(&p, cx, stroke), "{stroke}");
    }
    let mut enter = keyboard_event("enter");
    enter.is_held = true;
    assert!(cx.update(|_, cx| Press::of(&enter, cx).is_none()));
}

#[gpui::test]
fn a_pointer_press_moves_focus_only_after_it_enters_the_panel(cx: &mut TestAppContext) {
    let (view, p, cx) = panel(cx, false);
    let at = center(cx, "knob-4");
    cx.simulate_click(at, Modifiers::none());
    cx.update(|w, cx| assert!(view.read(cx).tracks.is_focused(w)));
    assert!(!key(&p, cx, "left"));
    let first = tab(&p, cx);
    let custom = center(cx, "custom-stop");
    cx.simulate_click(custom, Modifiers::none());
    assert!(!key(&p, cx, "left"));
    cx.update(|w, cx| {
        assert!(!first.is_focused(w));
        assert!(p.read(cx).has_focus(w));
    });
    cx.simulate_click(at, Modifiers::none());
    check_turns(&p, cx, 4, &[("right", 1.)]);
}

#[gpui::test]
fn lent_keys_go_back_at_the_next_press_and_those_of_tab_stay(cx: &mut TestAppContext) {
    let (view, p, cx) = panel(cx, false);
    let lend = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| p.update(cx, |p, cx| p.lend_keys("custom", w, cx)));
    };
    let give_back = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| p.update(cx, |p, cx| p.return_keys(w, cx)));
    };
    let told = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            let params = p.read(cx);
            let has_tracks = view.read(cx).tracks.is_focused(w);
            (params.has_focus(w), params.has_lent_keys(w), has_tracks)
        })
    };
    for _ in 0..2 {
        lend(cx);
        assert_eq!(told(cx), (true, true, false));
        give_back(cx);
        assert_eq!(told(cx), (false, false, true));
    }
    // From there Tab goes on, and then they are here to stay.
    lend(cx);
    tab(&p, cx);
    lend(cx);
    assert_eq!(told(cx), (true, false, false));
    give_back(cx);
    assert_eq!(told(cx), (true, false, false));
    // A window that closes gives them back, too.
    cx.update(|w, cx| p.update(cx, |p, cx| p.leave(w, cx)));
    lend(cx);
    cx.update(|w, cx| p.update(cx, |p, cx| p.leave(w, cx)));
    assert_eq!(told(cx), (false, false, true));
}

/// A dialog that a key opens takes the keys from the stop and gives them back to it. Nobody has
/// gone there with Tab, so the next press ends it.
#[gpui::test]
fn lent_keys_stay_lent_while_a_dialog_has_them(cx: &mut TestAppContext) {
    let (view, p, cx) = panel(cx, false);
    let dialog = cx.update(|w, cx| {
        p.update(cx, |p, cx| p.lend_keys("custom", w, cx));
        let before = w.focused(cx).unwrap();
        cx.focus_handle().focus(w, cx);
        before
    });
    cx.update(|w, cx| p.update(cx, |p, cx| p.return_keys(w, cx)));
    cx.update(|w, cx| dialog.focus(w, cx));
    assert!(cx.update(|w, cx| p.read(cx).has_lent_keys(w)));
    cx.update(|w, cx| p.update(cx, |p, cx| p.return_keys(w, cx)));
    assert!(cx.update(|w, cx| view.read(cx).tracks.is_focused(w)));
}

#[gpui::test]
fn escape_dismisses_the_list_field_and_pull_in_that_order(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    let mut events = cx.events::<Edit, _>(&p);
    let at = center(cx, "knob-2");
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.update(|w, cx| {
        p.update(cx, |p, cx| {
            p.type_value(1, w, cx);
            p.open_choices(3, cx);
            assert!(p.escape(cx));
            assert!(!p.has_menu());
            assert!(p.edit.is_some());
            assert_eq!(p.in_hand(), Some(2));
            assert!(p.escape(cx));
        });
    });
    p.update(cx, |p, cx| {
        assert!(p.edit.is_none());
        assert_eq!(p.in_hand(), Some(2));
        assert!(p.escape(cx));
        assert!(p.in_hand().is_none());
        assert!(!p.escape(cx));
    });
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn escape_restores_the_latest_song_value_and_ends_the_pull(cx: &mut TestAppContext) {
    let (p, cx) = setup(cx);
    tab(&p, cx);
    tab(&p, cx);
    let mut events = cx.events::<Edit, _>(&p);
    let at = center(cx, "knob-2006");
    let to = at - point(px(0.), px(20.));
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    assert!(matches!(
        events.try_recv().unwrap(),
        Edit::Turn {
            finished: false,
            ..
        }
    ));
    assert!(key(&p, cx, "up"));
    assert!(events.try_recv().is_err());
    p.update(cx, |p, cx| {
        assert!(!p.sync(&[(2006, 21.)].into(), &BTreeSet::new()));
        assert!(!p.update_values(&[(2006, 34.)].into()));
        assert_ne!(p.value(2006), 34.);
        assert!(p.escape(cx));
        assert_eq!(p.value(2006), 34.);
    });
    assert_eq!(events.try_recv().unwrap(), Edit::LetGo(vec![2006]));
    cx.simulate_mouse_move(to - point(px(0.), px(10.)), MouseButton::Left, none);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert!(events.try_recv().is_err());
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    assert!(matches!(
        events.try_recv().unwrap(),
        Edit::Turn {
            finished: false,
            ..
        }
    ));
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert!(matches!(
        events.try_recv().unwrap(),
        Edit::Turn { finished: true, .. }
    ));
}

#[gpui::test]
fn escape_lets_go_of_both_axes_of_a_grip(cx: &mut TestAppContext) {
    let (p, cx) = setup(cx);
    let mut events = cx.events::<Edit, _>(&p);
    let at = center(cx, "envelope-2006-decay");
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(at + point(px(20.), px(16.)), MouseButton::Left, none);
    let Edit::Turn {
        values,
        finished: false,
    } = events.try_recv().unwrap()
    else {
        panic!("expected a two-axis preview");
    };
    assert_eq!(
        values.iter().map(|&(id, _)| id).collect::<Vec<_>>(),
        [2007, 2008]
    );
    p.update(cx, |p, cx| {
        assert!(!p.update_values(&[(2007, 95.), (2008, 55.)].into()));
        assert!(p.escape(cx));
        assert_eq!((p.value(2007), p.value(2008)), (95., 55.));
    });
    assert_eq!(events.try_recv().unwrap(), Edit::LetGo(vec![2007, 2008]));
    cx.simulate_mouse_up(at, MouseButton::Left, none);
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn a_key_turns_nothing_while_a_hand_pulls(cx: &mut TestAppContext) {
    let (p, cx) = setup(cx);
    tab(&p, cx);
    let mut events = cx.events::<Edit, _>(&p);
    let at = center(cx, "envelope-2006-decay");
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    while cx.update(|w, cx| p.read(cx).focused(w)) != Some(2040) {
        tab(&p, cx);
    }
    for stroke in ["right", "end", "alt-backspace", "enter"] {
        assert!(key(&p, cx, stroke), "{stroke}");
    }
    assert!(events.try_recv().is_err());
    cx.simulate_mouse_up(at, MouseButton::Left, none);
}

#[gpui::test]
fn option_delete_writes_the_usual_value_over_a_curve_too(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    tab(&p, cx);
    let mut events = cx.events::<Edit, _>(&p);
    cx.read(|cx| assert_eq!(p.read(cx).value(1), 50.));
    assert!(key(&p, cx, "alt-backspace"));
    assert_eq!(events.try_recv().unwrap(), Edit::Reset(vec![1]));
}

#[gpui::test]
fn a_slow_wheel_accumulates_whole_number_steps(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    p.update(cx, |p, _| p.set_whole());
    let mut events = cx.events::<Edit, _>(&p);
    let at = center(cx, "knob-1");
    for value in [50., 50., 51., 51., 51., 51., 51., 51., 52., 52.] {
        cx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(1.1))),
            ..Default::default()
        });
        cx.read(|cx| assert_eq!(p.read(cx).value(1), value));
    }
    assert_eq!(events.try_recv().unwrap(), turn(1, 51., true));
    assert_eq!(events.try_recv().unwrap(), turn(1, 52., true));
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn a_whole_number_pull_changes_in_whole_steps(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    p.update(cx, |p, _| p.set_whole());
    let mut events = cx.events::<Edit, _>(&p);
    let at = center(cx, "knob-1");
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(at - point(px(0.), px(0.5)), MouseButton::Left, none);
    assert!(events.try_recv().is_err());
    let to = at - point(px(0.), px(1.));
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    assert_eq!(events.try_recv().unwrap(), turn(1, 51., false));
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(events.try_recv().unwrap(), turn(1, 51., true));
}

#[gpui::test]
fn a_turned_list_reverses_keys_wheel_and_ring(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, true);
    p.update(cx, |p, _| {
        p.set_notes(
            [(
                3,
                Note {
                    turned: true,
                    ..Default::default()
                },
            )]
            .into(),
        )
    });
    for _ in 0..3 {
        tab(&p, cx);
    }
    check_turns(
        &p,
        cx,
        3,
        &[
            ("up", 1.),
            ("shift-right", 0.),
            ("pagedown", 4.),
            ("end", 0.),
            ("home", 4.),
        ],
    );
    cx.read(|cx| assert_eq!(p.read(cx).unit(3), 0.));
    let at = center(cx, "knob-3");
    let mut events = cx.events::<Edit, _>(&p);
    cx.simulate_event(gpui::ScrollEvent {
        position: at,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(100.))),
        ..Default::default()
    });
    assert_eq!(events.try_recv().unwrap(), turn(3, 3., true));
    let to = at - point(px(0.), px(40.));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    assert_eq!(events.try_recv().unwrap(), turn(3, 2., false));
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    assert_eq!(events.try_recv().unwrap(), turn(3, 2., true));
}

#[gpui::test]
fn a_turned_list_opens_in_the_order_of_its_ring(cx: &mut TestAppContext) {
    for has_field in [false, true] {
        let (_, p, cx) = panel(cx, false);
        let note = Note {
            turned: true,
            ..Default::default()
        };
        p.update(cx, |p, _| {
            p.set_notes([(3, note)].into());
            if has_field {
                p.say_places();
            }
        });
        cx.run_until_parked();
        let mut events = cx.events::<Edit, _>(&p);
        let open = |cx: &mut VisualTestContext| {
            let at = center(cx, "knob-3");
            cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        };
        open(cx);
        let first = center(cx, "option-0");
        cx.simulate_mouse_down(first, MouseButton::Left, Modifiers::none());
        assert_eq!(events.try_recv().unwrap(), turn(3, 4., true));
        // The keys begin at the line of what is chosen, which now is the first one.
        open(cx);
        for press in ["down", "enter"] {
            p.update(cx, |p, cx| p.menu_key(&keyboard_event(press), cx));
        }
        assert_eq!(events.try_recv().unwrap(), turn(3, 3., true));
    }
}

#[gpui::test]
fn a_choice_field_opens_its_list_on_the_press(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    let at = center(cx, "knob-3");
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.read(|cx| assert!(p.read(cx).has_menu()));
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
}

#[gpui::test]
fn a_ring_list_opens_at_release_after_two_points_and_turns_after_forty(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, true);
    let mut events = cx.events::<Edit, _>(&p);
    let at = center(cx, "knob-3");
    let none = Modifiers::none();
    let to = at - point(px(0.), px(2.));
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.read(|cx| assert!(!p.read(cx).has_menu()));
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    cx.read(|cx| assert!(p.read(cx).has_menu()));
    assert!(events.try_recv().is_err());
    assert!(p.update(cx, |p, cx| p.escape(cx)));

    let to = at - point(px(0.), px(40.));
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    assert_eq!(events.try_recv().unwrap(), turn(3, 3., false));
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(events.try_recv().unwrap(), turn(3, 3., true));
    cx.read(|cx| assert!(!p.read(cx).has_menu()));
}

#[gpui::test]
fn a_note_supplies_the_display_and_reads_typed_values_first(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    p.update(cx, |p, _| {
        let note = Note {
            quiet: Some(crate::t!("Off")),
            hand: Some("Anna".into()),
            says: Some(crate::t!("Off").into()),
            typed: Some(Rc::new(|_| Some(9.))),
            ..Default::default()
        };
        assert!(p.set_notes([(1, note.clone())].into()));
        let note = Note {
            typed: Some(Rc::new(|text| (text == "70").then_some(12.))),
            ..note
        };
        assert!(!p.set_notes([(1, note)].into()));
        p.sync(&Values::new(), &[1].into());
        assert_eq!(p.says(1), crate::t!("Off"));
        let description = p.description(&[1]).unwrap();
        assert!(description.contains(crate::t!("Automated")));
        assert!(description.contains("Anna"));
        assert!(description.contains(crate::t!("Off")));
    });
    tab(&p, cx);
    let mut events = cx.events::<Edit, _>(&p);
    for (input, value) in [("70", 12.), ("25", 25.)] {
        assert!(key(&p, cx, "enter"));
        cx.read(|cx| {
            let edit = p.read(cx).edit.as_ref().unwrap();
            assert_eq!(edit.editor.field.read(cx).text(), crate::t!("Off"));
        });
        cx.simulate_input(input);
        cx.simulate_keystrokes("enter");
        assert_eq!(events.try_recv().unwrap(), turn(1, value, true));
    }
}

#[gpui::test]
fn a_tip_tells_more_of_a_value_until_the_control_has_no_effect(cx: &mut TestAppContext) {
    let (_, p, cx) = panel(cx, false);
    p.update(cx, |p, _| {
        let note = Note {
            tip: Some("480 ticks".into()),
            ..Note::default()
        };
        assert!(p.set_notes([(1, note.clone())].into()));
        assert_eq!(p.hint(None, &[1]).unwrap(), "480 ticks");
        assert_eq!(
            p.hint(Some("Gain".into()), &[3, 1]).unwrap(),
            "Gain · 480 ticks"
        );
        assert_eq!(p.hint(Some("Gain".into()), &[3]).unwrap(), "Gain");
        assert_eq!(p.description(&[1]).unwrap(), "480 ticks");
        let note = Note {
            quiet: Some(crate::t!("Off")),
            ..note
        };
        assert!(p.set_notes([(1, note)].into()));
        assert_eq!(p.hint(None, &[1]).unwrap(), crate::t!("Off"));
    });
}

/// A button of a window, which is no parameter.
struct Button {
    p: Entity<Parameters>,
    presses: Rc<RefCell<Vec<Pos>>>,
}

impl Render for Button {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let button = div()
            .size(px(20.))
            .id("close")
            .debug_selector(|| "close".into());
        let presses = self.presses.clone();
        let p = self.p.read(cx);
        let button = p.stop_button(button, "close", cx, move |at, _, _| {
            presses.borrow_mut().push(at);
        });
        p.panel(div().size_full().child(button), size(px(100.), px(100.)))
    }
}

#[gpui::test]
fn return_presses_a_button_as_the_hand_does(cx: &mut TestAppContext) {
    let presses = Rc::new(RefCell::new(Vec::new()));
    let (view, cx) = cx.add_window_view(|_, cx| Button {
        p: cx.new(|cx| Parameters::new(KEYS, cx)),
        presses: presses.clone(),
    });
    let p = cx.read(|cx| view.read(cx).p.clone());
    let at = center(cx, "close");
    cx.simulate_click(at, Modifiers::none());
    cx.simulate_keystrokes("enter");
    assert_eq!(*presses.borrow(), [at]);
    tab(&p, cx);
    cx.simulate_keystrokes("space enter");
    let below = at + point(px(-10.), px(10.));
    assert_eq!(*presses.borrow(), [at, below]);
}
