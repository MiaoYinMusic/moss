//! A source that somebody pulls to a knob.

use super::rings::{ENV_2, LFO_1, assigned, moves, rings, set};
use super::*;
use moss_project_session::wave_synth;
use std::time::Duration;

/// All that the window has said since.
pub(super) fn events(
    layer: &Entity<Panels>,
    cx: &mut VisualTestContext,
) -> Rc<RefCell<Vec<PanelEvent>>> {
    let events = Rc::<RefCell<Vec<PanelEvent>>>::default();
    let all = events.clone();
    layer.update(cx, |_, cx| {
        let hear = move |_: &mut Panels, _, event: &PanelEvent, _: &mut Context<Panels>| {
            all.borrow_mut().push(event.clone());
        };
        cx.subscribe(&cx.entity(), hear).detach();
    });
    events
}

pub(super) fn middle(cx: &mut VisualTestContext, id: &str) -> Pos {
    find(cx, id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center()
}

pub(super) fn lift(cx: &mut VisualTestContext, id: &str) {
    let grip = middle(cx, id);
    cx.simulate_mouse_down(grip, MouseButton::Left, Modifiers::none());
}

pub(super) fn to(cx: &mut VisualTestContext, at: Pos) {
    cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
}

pub(super) fn drop_at(cx: &mut VisualTestContext, at: Pos) {
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
}

fn assigns(modulation: Modulation) -> PanelEvent {
    PanelEvent::Assign {
        slot: SLOT,
        modulation,
    }
}

#[gpui::test]
fn the_pointer_turns_the_amount_before_it_lets_go(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Osc A");
    let events = events(&layer, cx);
    let knob = middle(cx, "knob-4102");
    let down = |y: f32| knob + point(px(0.), px(y));
    for (grip, source) in [("grip-1", ENV_2), ("grip-3", LFO_1)] {
        lift(cx, grip);
        for at in [down(0.), down(20.), down(10.)] {
            to(cx, at);
        }
        // A tenth of the way with Shift.
        cx.simulate_mouse_move(down(-10.), MouseButton::Left, Modifiers::shift());
        drop_at(cx, down(-10.));
        assert_eq!(events.take(), [assigns(moves(source, 4102, 17.))]);
    }
    // One that is there already goes on from where it is and keeps the rest.
    let there = Modulation {
        both: true,
        via: Some(11),
        ..moves(ENV_2, 4102, -60.)
    };
    set(&layer, assigned(&[], &[there]), cx);
    lift(cx, "grip-1");
    to(cx, down(0.));
    to(cx, down(-100.));
    to(cx, down(-95.));
    drop_at(cx, down(-95.));
    let amount = 35.;
    assert_eq!(events.take(), [assigns(Modulation { amount, ..there })]);
}

#[gpui::test]
fn a_press_on_an_arc_turns_its_amount_alone(cx: &mut TestAppContext) {
    let all = [moves(ENV_2, 4102, 50.), moves(LFO_1, 4114, 30.)];
    let (layer, cx) = setup_with(assigned(&[], &all), cx);
    open(cx, "Osc A");
    let events = events(&layer, cx);
    let pair = (all[0].source, all[0].target);
    let arc = layer.read_with(cx, |layer, cx| layer.on_arc(SLOT, pair, cx));
    cx.simulate_mouse_down(arc, MouseButton::Left, Modifiers::none());
    to(cx, arc - point(px(0.), px(8.)));
    let shown = rings(&layer, cx).read_with(cx, |rings, cx| {
        let shown = &rings.live.read(cx).modulations;
        shown.iter().map(|m| m.amount.round()).collect::<Vec<_>>()
    });
    assert_eq!(shown, [60., 30.]);
    drop_at(cx, arc);
    let id = wave_synth::pair(pair.0, pair.1, wave_synth::Part::Amount);
    for (event, is_last) in events.take().iter().zip([false, true]) {
        let PanelEvent::Turn {
            knobs, finished, ..
        } = event
        else {
            panic!("{event:?}");
        };
        assert_eq!((knobs[0].0, knobs.len(), *finished), (id, 1, is_last));
    }
}

#[gpui::test]
fn escape_changes_nothing(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Osc A");
    let events = events(&layer, cx);
    let knob = middle(cx, "knob-4102");
    lift(cx, "grip-3");
    to(cx, knob);
    let has_chip = |cx: &mut VisualTestContext| {
        rings(&layer, cx).read_with(cx, |rings, _| rings.carry.is_some())
    };
    assert!(has_chip(cx));
    assert!(layer.update(cx, |layer, cx| layer.escape(cx)));
    cx.run_until_parked();
    assert!(!has_chip(cx));
    drop_at(cx, knob);
    assert_eq!(events.take(), []);
    // The part is still open.
    assert!(find(cx, "knob-4102").is_some());
}

#[gpui::test]
fn a_switch_takes_nothing(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Osc A");
    let events = events(&layer, cx);
    // The switch and the menu of the table, the kind of warp, and nothing at all.
    let title = middle(cx, "wave-Matrix") - point(px(120.), px(0.));
    let mut places: Vec<_> = ["knob-4100", "knob-4101", "knob-4103"]
        .map(|id| middle(cx, id))
        .into();
    places.push(title);
    for at in places {
        lift(cx, "grip-3");
        to(cx, at);
        drop_at(cx, at);
        assert_eq!(events.take(), []);
    }
    // A press that goes nowhere opens nothing either.
    let grip = middle(cx, "grip-3");
    cx.simulate_click(grip, Modifiers::none());
    assert_eq!(events.take(), []);
    assert!(find(cx, "lfo-picture").is_none());
}

#[gpui::test]
fn a_part_opens_below_a_source_that_rests_on_its_tile(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let events = events(&layer, cx);
    let tile = middle(cx, "wave-Filter");
    let rest = |millis, cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_millis(millis));
        cx.run_until_parked();
    };
    lift(cx, "grip-7");
    to(cx, tile);
    rest(400, cx);
    // Another tile on the way begins again.
    let other = middle(cx, "wave-Osc-B");
    to(cx, other);
    rest(400, cx);
    to(cx, tile);
    rest(400, cx);
    assert!(find(cx, "knob-4202").is_none());
    to(cx, tile + point(px(9.), px(3.)));
    rest(101, cx);
    let knob = middle(cx, "knob-4202");
    to(cx, knob);
    drop_at(cx, knob);
    assert_eq!(events.take(), [assigns(moves(7, 4202, 25.))]);
    // Without a source in the hand nothing opens by itself.
    open(cx, "Sound");
    cx.simulate_mouse_move(tile, None, Modifiers::none());
    rest(900, cx);
    assert!(find(cx, "knob-4202").is_none());
}
