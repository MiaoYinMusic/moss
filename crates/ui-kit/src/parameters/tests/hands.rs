//! Try each way to be at a number, and how each comes to its end.
use super::*;
use gpui::MouseUpEvent;

const NONE: [Option<u16>; 2] = [None; 2];

fn in_use(view: &Entity<Parameters>, cx: &mut VisualTestContext) -> [Option<u16>; 2] {
    cx.run_until_parked();
    cx.read(|cx| view.read(cx).in_use())
}

#[gpui::test]
fn a_number_is_in_use_from_the_press_until_it_is_over(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    cx.update(|w, _| w.activate_window());
    let none = Modifiers::none();
    assert_eq!(in_use(&view, cx), NONE);
    let grip = [Some(2007), Some(2008)];
    for (id, both) in [
        ("knob-2006", [Some(2006), None]),
        ("envelope-2006-decay", grip),
    ] {
        let at = center(cx, id);
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        assert_eq!(in_use(&view, cx), both, "{id} before it moves");
        // Only the decay changes, and it is still the same grip.
        cx.simulate_mouse_move(at + point(px(9.), px(0.)), MouseButton::Left, none);
        assert_eq!(in_use(&view, cx), both, "{id} moves");
        cx.simulate_mouse_up(at + point(px(9.), px(0.)), MouseButton::Left, none);
        assert_eq!(in_use(&view, cx), NONE, "{id} let go");
        let at = center(cx, id);
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        view.update(cx, |p, cx| assert!(p.escape(cx)));
        assert_eq!(in_use(&view, cx), NONE, "{id} after Escape");
        cx.simulate_event(MouseUpEvent::default());
    }
    double(cx, "knob-2008");
    assert_eq!(in_use(&view, cx), [Some(2008), None], "a field");
    cx.simulate_keystrokes("escape");
    assert_eq!(in_use(&view, cx), NONE);
    view.update(cx, |p, cx| p.open_choices(2040, cx));
    assert_eq!(in_use(&view, cx), [Some(2040), None], "a list");
    // It stays open while he is in another app, for hours maybe.
    cx.deactivate_window();
    assert!(cx.read(|cx| view.read(cx).has_menu()));
    assert_eq!(in_use(&view, cx), NONE, "in another app");
    cx.update(|w, _| w.activate_window());
    assert_eq!(in_use(&view, cx), [Some(2040), None], "back at the list");
    view.update(cx, |p, cx| p.close_menu(cx));
    assert_eq!(in_use(&view, cx), NONE);
}

#[gpui::test]
fn the_wheel_waits_until_the_hand_lets_go(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let mut events = cx.events::<Edit, _>(&view);
    let from = center(cx, "knob-2007");
    let other = center(cx, "knob-2009");
    let none = Modifiers::none();
    let wheel = |cx: &mut VisualTestContext, position| {
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(30.))),
            ..Default::default()
        });
    };
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    assert_eq!(in_use(&view, cx), [Some(2007), None]);
    let to = from - point(px(0.), px(9.));
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    assert!(matches!(
        events.try_recv().unwrap(),
        Edit::Turn {
            finished: false,
            ..
        }
    ));
    let values = |cx: &VisualTestContext| cx.read(|cx| view.read(cx).values().clone());
    let held = values(cx);
    wheel(cx, from);
    wheel(cx, other);
    assert_eq!(values(cx), held);
    assert!(events.try_recv().is_err());
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert!(matches!(
        events.try_recv().unwrap(),
        Edit::Turn { finished: true, .. }
    ));
    wheel(cx, other);
    assert_ne!(values(cx)[&2009], held[&2009]);
    assert!(matches!(
        events.try_recv().unwrap(),
        Edit::Turn { finished: true, .. }
    ));
}

/// Somebody else holds these in a window that has no look of its own for it.
#[gpui::test]
fn a_frame_and_a_name_stand_where_somebody_else_is(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let anna = || Note {
        hand: Some("Anna".into()),
        ..Note::default()
    };
    let mut show = |is_framed: bool, held: &[u16]| {
        view.update(cx, |p, cx| {
            p.is_framed = is_framed;
            p.set_notes(held.iter().map(|&id| (id, anna())).collect());
            cx.notify();
        });
        cx.run_until_parked();
        let mut seen = |id: &'static str| cx.debug_bounds(id);
        let tab = seen("tab-2040-0").unwrap();
        let tag = seen("hand-2040");
        assert!(tag.is_none_or(|tag| tab.contains(&point(tag.center().x, tab.center().y))));
        [tag, seen("hand-2007"), seen("hand-2008")].map(|tag| tag.is_some())
    };
    assert_eq!(show(true, &[]), [false; 3]);
    assert_eq!(show(false, &[2007, 2040]), [false; 3]);
    assert_eq!(show(true, &[2040]), [true, false, false], "the lit one");
    assert_eq!(show(true, &[2007]), [false, true, false]);
    assert_eq!(show(true, &[2008]), [false, false, true]);
    assert_eq!(show(true, &[]), [false; 3]);

    // To a screen reader the knob says it, and each grip that turns it, also as its second number.
    cx.simulate_accessibility_activation();
    for (held, count) in [(vec![], 0), (vec![2007], 2), (vec![2008], 3)] {
        view.update(cx, |p, _| {
            p.set_notes(held.iter().map(|&id| (id, anna())).collect());
        });
        let tree = cx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
            w.debug_a11y_tree_json().unwrap()
        });
        let said = tree.matches("Anna is turning this control").count();
        assert_eq!(said, count, "{held:?}");
    }
}

#[gpui::test]
fn what_would_be_drawn_is_known_without_drawing_it(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    cx.read(|cx| {
        let p = view.read(cx);
        let row = || p.tabs(div(), 2040);
        // Return opens the list of a choice, but not where it is a row.
        p.stops.rows.take();
        assert_eq!(p.drawn_by(|| drop(row())), [2040].into());
        assert_eq!(p.drawn_by(|| ()), [].into());
        let knob = || p.control(2009, false);
        let fields = p.stops.fields.borrow().clone();
        assert_eq!(p.drawn_by(|| drop((row(), knob()))), [2009, 2040].into());
        assert_eq!(*p.stops.fields.borrow(), fields);
        assert!(p.stops.rows.borrow().is_empty());
        drop(row());
        assert_eq!(*p.stops.rows.borrow(), [2040].into());
    });
}
