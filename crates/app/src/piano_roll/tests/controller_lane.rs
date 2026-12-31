//! Check how the controller lane shows and edits controller events.

use super::*;
use crate::piano_roll::controller_lane::{HEIGHT, MARGIN, Menu};
use crate::piano_roll::controllers::{self, PEDAL};
use moss_project_model::{ControlId, NewControl};
use std::ops::Range;

const BEND: ControlKind = ControlKind::PitchBend;
const WHEEL: ControlKind = ControlKind::Controller(1);
const VOLUME: ControlKind = ControlKind::Controller(7);
const BEAT: Ticks = BAR / 4;
/// A part of the grid at the zoom of these tests.
const PART: Ticks = BAR / 16;
const ALT: Modifiers = Modifiers { alt: true, ..NONE };
const CONTROL: Modifiers = Modifiers {
    control: true,
    ..NONE
};

fn control(id: u128, tick: Ticks, kind: ControlKind, number: i32) -> Control {
    Control {
        id: ControlId::from_raw(id),
        hold: Default::default(),
        tick,
        kind,
        amount: controllers::amount(kind, number),
        bend: Default::default(),
    }
}

/// Two bars with a bend in the first, a wheel and two presses of the pedal.
fn controls() -> Vec<Control> {
    let mut all = vec![
        control(10, BEAT, BEND, 4_096),
        control(11, 2 * BEAT, BEND, -4_096),
        control(12, 3 * BEAT, BEND, 0),
        control(20, BEAT, WHEEL, 100),
        control(30, BEAT, PEDAL, 127),
        control(31, 2 * BEAT, PEDAL, 0),
        control(32, BAR, PEDAL, 127),
        control(33, BAR + BEAT, PEDAL, 0),
    ];
    all.sort_by_key(|c| c.tick);
    all
}

fn with(controls: Vec<Control>) -> RollContent {
    RollContent {
        controls: Arc::new(controls),
        ..content()
    }
}

impl<'a> Rig<'a> {
    fn strip(cx: &'a mut TestAppContext, kind: ControlKind) -> Self {
        let mut r = Self::new(cx);
        r.set(Some(with(controls())));
        r.roll
            .update(r.cx, |roll, cx| roll.show_in_strip(Some(kind), cx));
        r.cx.run_until_parked();
        r
    }

    /// In the strip, for a time in the source and a value as a number.
    fn on(&self, tick: Ticks, number: i32) -> Pt {
        self.read(|r| {
            let kind = r.strip.kind.unwrap();
            let amount = controllers::amount(kind, number);
            point(r.strip_x(tick), r.strip_y(kind, amount))
        })
    }

    /// The only edit since the last time, with its verb.
    fn edit(&self) -> (&'static str, ControlEdit) {
        let mut edits = self.edits();
        assert_eq!(edits.len(), 1, "{edits:?}");
        match edits.remove(0) {
            RollEvent::Controls { verb, edit, .. } => (verb, edit),
            other => panic!("{other:?}"),
        }
    }

    fn chosen(&self) -> Vec<u128> {
        self.read(|r| r.strip.selected.iter().map(|id| id.raw()).collect())
    }

    /// `(tick, number)` of what is drawn now.
    fn shown(&self) -> Vec<(Ticks, i32)> {
        self.read(|r| {
            let kind = r.strip.kind.unwrap();
            let events = r.shown_events(kind);
            events
                .iter()
                .map(|c| (c.tick, controllers::number(kind, c.amount)))
                .collect()
        })
    }

    fn down(&mut self, at: Pt, m: Modifiers) {
        self.cx.simulate_mouse_down(at, MouseButton::Left, m);
    }

    fn to(&mut self, at: Pt, m: Modifiers) {
        self.cx.simulate_mouse_move(at, MouseButton::Left, m);
    }

    fn up(&mut self, at: Pt) {
        self.cx.simulate_mouse_up(at, MouseButton::Left, NONE);
    }
}

/// `(id, tick, number)`
fn placed(edit: ControlEdit) -> Vec<(u128, Ticks, i32)> {
    let ControlEdit::Place(controls) = edit else {
        panic!("{edit:?}");
    };
    let controls = controls.iter();
    controls
        .map(|c| (c.id.raw(), c.tick, controllers::number(c.kind, c.amount)))
        .collect()
}

/// `(tick, number)`
fn added(edit: ControlEdit) -> Vec<(Ticks, i32)> {
    let ControlEdit::Add(controls) = edit else {
        panic!("{edit:?}");
    };
    let controls = controls.iter();
    controls
        .map(|c| (c.tick, controllers::number(c.kind, c.amount)))
        .collect()
}

fn drawn(kind: ControlKind, edit: ControlEdit) -> (Range<Ticks>, Vec<(Ticks, i32)>) {
    let ControlEdit::Draw { range, steps } = edit else {
        panic!("{edit:?}");
    };
    let steps = steps.iter();
    let steps = steps.map(|(tick, value, _)| (*tick, controllers::number(kind, *value as f32)));
    (range, steps.collect())
}

fn held(range: Range<Ticks>) -> ControlEdit {
    let steps = vec![(range.start, 1.0, Default::default())];
    ControlEdit::Draw { range, steps }
}

#[gpui::test]
fn the_menu_marks_what_the_region_has_and_the_choice_stays(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let other = ControlKind::Controller(74);
    let parameter = ControlKind::Parameter {
        plugin: moss_project_model::PluginKey::Vst3([1; 16]),
        nth: 0,
        parameter: 2,
    };
    let mut all = controls();
    all.push(control(40, BAR + BEAT, other, 3));
    all.push(control(41, BAR + BEAT, parameter, 3));
    // Outside of the region.
    all.push(control(42, 2 * BAR, VOLUME, 3));
    r.set(Some(with(all)));
    assert_eq!(
        r.read(|r| r.kinds_in_region().into_iter().collect::<Vec<_>>()),
        {
            let mut kinds = vec![BEND, WHEEL, PEDAL, other];
            kinds.sort();
            kinds
        }
    );
    r.widget("roll-strip");
    assert!(r.cx.debug_bounds("roll-show-expression").is_some());
    assert!(r.cx.debug_bounds("roll-show-controller-74").is_some());
    assert!(r.cx.debug_bounds("roll-show-plug-in-parameter").is_none());
    assert!(r.cx.debug_bounds("roll-delete-all").is_none());
    r.widget("roll-show-pitch-bend");
    assert_eq!(r.read(|r| r.strip.kind), Some(BEND));
    assert!(r.cx.debug_bounds("roll-show-expression").is_none());
    // Another region, which has no events, and one that has been cut at the left.
    r.set(Some(RollContent {
        id: 43,
        ..content()
    }));
    assert_eq!(r.read(|r| r.strip.kind), Some(BEND));
    assert_eq!(r.shown(), []);
    r.set(Some(RollContent {
        region: (2 * BAR + 2 * BEAT, 4 * BAR),
        before: [(BEND, 0.5)].into(),
        ..with(controls())
    }));
    assert_eq!(r.shown(), [(2 * BEAT, -4_096), (3 * BEAT, 0)]);
    assert_eq!(r.read(|r| r.strip.before), Some(0.5));
    r.widget("roll-strip");
    r.widget("roll-delete-all");
    let ids = [11, 12].map(ControlId::from_raw).to_vec();
    let all = ControlEdit::Delete { ids, up: None };
    assert_eq!(r.edit(), ("Delete All", all));
    r.widget("roll-strip");
    r.widget("roll-thin-out");
    let part = 2 * BEAT..2 * BAR;
    assert_eq!(r.edit(), ("Thin Out", ControlEdit::ThinOut(part)));
    r.widget("roll-strip");
    r.key("escape");
    assert!(r.read(|r| r.strip.menu.is_none()));
    r.widget("roll-strip");
    r.widget("roll-show-velocity");
    assert_eq!(r.read(|r| r.strip.kind), None);
}

/// Also a long one, which takes two lines.
#[gpui::test]
fn no_name_covers_the_events(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    let left = r.read(|r| r.areas.strip.left());
    for kind in controllers::COMMON {
        r.roll
            .update(r.cx, |roll, cx| roll.show_in_strip(Some(kind), cx));
        r.cx.run_until_parked();
        let name = r.cx.debug_bounds("roll-strip").unwrap();
        assert!(name.right() <= left, "{kind:?} {name:?}");
    }
}

#[gpui::test]
fn the_upper_edge_makes_the_strip_higher(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let edge = r.read(|r| point(r.areas.strip.center().x, r.areas.strip.top()));
    let lanes = r.read(|r| r.areas.lanes.size.height);
    r.drag(edge, edge - point(px(0.0), px(50.0)), NONE);
    assert_eq!(r.read(|r| r.areas.strip.size.height), px(HEIGHT + 50.0));
    assert_eq!(r.read(|r| r.areas.lanes.size.height), lanes - px(50.0));
    let edge = r.read(|r| point(r.areas.strip.center().x, r.areas.strip.top()));
    r.down(edge, NONE);
    r.to(edge + point(px(0.0), px(500.0)), NONE);
    assert!(r.read(|r| r.areas.strip.size.height) >= px(2.0 * MARGIN + 20.0));
    r.to(edge - point(px(0.0), px(500.0)), NONE);
    assert!(r.read(|r| r.areas.lanes.size.height) > px(40.0));
    r.key("escape");
    r.cx.run_until_parked();
    assert_eq!(r.read(|r| r.areas.strip.size.height), px(HEIGHT + 50.0));
    r.up(edge);
    assert!(r.edits().is_empty());
}

#[gpui::test]
fn a_click_on_the_line_and_a_double_click_add_a_point(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, BEND);
    // Before the first event the wheel is at rest. Just beside the grid line, the new
    // point is on it.
    r.cx.simulate_click(r.on(PART + 20 * T, 0), NONE);
    assert_eq!(
        r.edit(),
        (
            "Add",
            ControlEdit::Add(vec![NewControl::new(PART, BEND, 0.0)])
        )
    );
    // On a step it keeps the value of that step.
    let on_step = r.on(BEAT + PART, 4_096) + point(px(0.0), px(3.0));
    r.cx.simulate_click(on_step, NONE);
    assert_eq!(added(r.edit().1), [(BEAT + PART, 4_096)]);
    // One can go on and drag it.
    r.down(on_step, NONE);
    r.to(
        r.on(BEAT + 2 * PART, -8_192) + point(px(0.0), px(40.0)),
        NONE,
    );
    assert!(r.shown().contains(&(BEAT + 2 * PART, -8_192)));
    r.up(on_step);
    assert_eq!(added(r.edit().1), [(BEAT + 2 * PART, -8_192)]);
    // Beside the line it takes two clicks.
    let free = r.on(BAR + PART, 5_000);
    r.cx.simulate_click(free, NONE);
    assert!(r.edits().is_empty());
    r.double(free);
    let (verb, edit) = r.edit();
    let new = added(edit);
    assert_eq!((verb, new.len(), new[0].0), ("Add", 1, BAR + PART));
    assert!((new[0].1 - 5_000).abs() < 400, "{new:?}");
    // Near the zero line it is zero.
    r.double(r.on(3 * BEAT - 2 * PART, 0) - point(px(0.0), px(2.0)));
    assert_eq!(added(r.edit().1), [(3 * BEAT - 2 * PART, 0)]);
    // Nothing is added outside of the region.
    let left = r.read(|r| r.areas.strip.left()) + px(2.0);
    r.double(point(left, free.y));
    assert!(r.edits().is_empty());
    r.cx.simulate_click(point(left, r.on(0, 0).y), NONE);
    assert!(r.edits().is_empty());
}

#[gpui::test]
fn a_point_follows_the_pointer_to_both_sides_of_zero(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, BEND);
    let from = r.on(BEAT, 4_096);
    r.down(from, NONE);
    r.to(r.on(BEAT, -2_000), NONE);
    let before_release = r.shown();
    r.up(from);
    let (verb, edit) = r.edit();
    let moved = placed(edit);
    assert_eq!(
        (verb, moved.len(), moved[0].0, moved[0].1),
        ("Change", 1, 10, BEAT)
    );
    assert!((moved[0].2 + 2_000).abs() < 400, "{moved:?}");
    assert_eq!(before_release[0], (BEAT, moved[0].2));
    // It holds on to zero, but not while Control is down.
    let near = r.on(BEAT, 0) - point(px(0.0), px(1.5));
    r.drag(from, near, NONE);
    assert_eq!(placed(r.edit().1), [(10, BEAT, 0)]);
    r.drag(from, r.on(BEAT, 0), CONTROL);
    let fine = placed(r.edit().1)[0].2;
    assert!((3_000..4_096).contains(&fine), "{fine}");
    // Up and down end at the limits, and time at the edges of the region.
    r.drag(from, from - point(px(0.0), px(300.0)), NONE);
    assert_eq!(placed(r.edit().1), [(10, BEAT, 8_191)]);
    r.drag(from, from + point(px(-900.0), px(300.0)), NONE);
    assert_eq!(placed(r.edit().1), [(10, 0, -8_192)]);
    r.drag(from, from + point(px(3_000.0), px(0.0)), NONE);
    assert_eq!(placed(r.edit().1), [(10, 2 * BAR - T, 4_096)]);
    // With Shift only one of the two changes.
    r.drag(from, r.on(BEAT + PART, 4_600), SHIFT);
    assert_eq!(placed(r.edit().1), [(10, BEAT + PART, 4_096)]);
    r.drag(from, r.on(BEAT + PART, -8_192), SHIFT);
    assert_eq!(placed(r.edit().1), [(10, BEAT, -8_192)]);
    // A little to the side does not count.
    r.drag(from, r.on(BEAT, -8_192) + point(px(3.0), px(0.0)), NONE);
    assert_eq!(placed(r.edit().1), [(10, BEAT, -8_192)]);
    r.drag(from, r.on(BEAT + PART, 4_096), ALT);
    assert_eq!(added(r.edit().1), [(BEAT + PART, 4_096)]);
    // Escape gives up.
    r.down(from, NONE);
    r.to(r.on(BEAT + PART, 0), NONE);
    r.key("escape");
    assert_eq!(r.shown()[0], (BEAT, 4_096));
    r.up(from);
    assert!(r.edits().is_empty());
}

#[gpui::test]
fn a_controller_point_can_finish_a_pixel_from_its_start(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, WHEEL);
    let tick = BEAT + 3;
    r.set(Some(with(vec![control(20, tick, WHEEL, 100)])));
    let from = r.on(tick, 100);
    let scale = r.view().ticks_per_px();
    let free = Modifiers {
        shift: true,
        ..CONTROL
    };
    for (snap_on, modifiers, moves_freely) in [
        (true, NONE, false),
        (true, free, true),
        (false, NONE, true),
        (false, CONTROL, false),
    ] {
        if !snap_on && modifiers == NONE {
            r.widget("roll-snap");
        }
        for (first_x, first_y, last, went_aside) in [
            (10., 0., 1., true),
            (10., 0., -2., true),
            (-10., 0., 3., true),
            (10., 0., 0., false),
            (3., 0., 3., false),
            (2., -12., 2., false),
        ] {
            let to = from + point(px(last), px(0.));
            r.down(from, NONE);
            r.to(from + point(px(first_x), px(first_y)), modifiers);
            r.to(to, modifiers);
            let shown = r.shown();
            r.up(to);
            if moves_freely && went_aside {
                let wanted = tick as f64 + f64::from(last) * scale;
                let (at, number) = shown[0];
                assert!((at as f64 - wanted).abs() <= T as f64);
                assert_eq!(number, 100);
                let (verb, edit) = r.edit();
                assert_eq!(verb, "Move");
                assert_eq!(placed(edit), [(20, at, 100)]);
            } else {
                assert_eq!(shown, [(tick, 100)]);
                assert!(r.edits().is_empty());
            }
        }
    }
}

#[gpui::test]
fn a_new_controller_point_can_finish_a_pixel_from_its_start(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, WHEEL);
    r.widget("roll-snap");
    let from = r.on(2 * BEAT, 100);
    let to = from + point(px(1.), px(0.));
    r.down(from, NONE);
    r.to(from + point(px(10.), px(0.)), NONE);
    r.to(to, NONE);
    let shown = r.shown();
    r.up(to);
    let wanted = (2 * BEAT) as f64 + r.view().ticks_per_px();
    assert!((shown[1].0 as f64 - wanted).abs() <= T as f64);
    assert_eq!(shown[1].1, 100);
    assert_eq!(added(r.edit().1), [shown[1]]);
}

#[gpui::test]
fn several_points_move_together_and_push_others_away(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, BEND);
    let corner = r.on(BEAT - PART, 8_191);
    r.drag(corner, r.on(2 * BEAT + PART / 2, -8_192), NONE);
    assert_eq!(r.chosen(), [10, 11]);
    r.cx.simulate_click(r.on(2 * BEAT, -4_096), SHIFT);
    assert_eq!(r.chosen(), [10]);
    r.cx.simulate_click(r.on(2 * BEAT, -4_096), SHIFT);
    assert_eq!(r.chosen(), [10, 11]);
    // They pass the third one, and all keep their distance when one is at the top.
    let from = r.on(2 * BEAT, -4_096);
    r.down(from, NONE);
    r.to(r.on(3 * BEAT + PART, 8_191), NONE);
    assert_eq!(r.shown(), [(2 * BEAT + PART, 8_191), (3 * BEAT + PART, -1)]);
    r.up(from);
    let moved = placed(r.edit().1);
    assert_eq!(
        moved,
        [(10, 2 * BEAT + PART, 8_191), (11, 3 * BEAT + PART, -1)]
    );
    // The first one stops all of them.
    r.drag(from, from - point(px(2_000.0), px(0.0)), NONE);
    assert_eq!(placed(r.edit().1), [(10, 0, 4_096), (11, BEAT, -4_096)]);
    // A click on one of them selects only that one.
    r.cx.simulate_click(from, NONE);
    assert_eq!(r.chosen(), [11]);
    r.cx.simulate_click(r.on(BAR + BEAT, 8_000), NONE);
    assert_eq!(r.chosen(), []);
}

#[gpui::test]
fn keys_mean_the_events_while_the_strip_has_the_focus(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, BEND);
    r.cx.simulate_click(r.at(1200 * T, 60), NONE);
    assert_eq!(r.selected(), [1]);
    r.take();
    r.cx.simulate_click(r.on(BEAT, 4_096), NONE);
    // One thing is selected.
    assert_eq!((r.selected(), r.chosen()), (vec![], vec![10]));
    r.key("right");
    assert_eq!(r.chosen(), [11]);
    r.key("alt-left");
    assert_eq!(placed(r.edit().1), [(11, 2 * BEAT - PART, -4_096)]);
    r.key("alt-up");
    assert_eq!(placed(r.edit().1), [(11, 2 * BEAT, -3_968)]);
    r.key("alt-shift-down");
    assert_eq!(placed(r.edit().1), [(11, 2 * BEAT, -5_376)]);
    r.key("cmd-a");
    assert_eq!(r.chosen(), [10, 11, 12]);
    r.key("alt-shift-up");
    r.key("alt-shift-up");
    let raised = r.edits();
    assert_eq!(raised.len(), 2);
    r.key("backspace");
    let ids: Vec<_> = [10, 11, 12].map(ControlId::from_raw).into();
    let all = ControlEdit::Delete { ids, up: None };
    assert_eq!(r.edit(), ("Delete", all.clone()));
    r.key("cmd-x");
    assert_eq!(r.edit(), ("Cut", all));
    r.key("cmd-c");
    // At the playhead, as far as the region goes.
    r.roll.update(r.cx, |r, _| {
        r.set_playhead((3 * BAR + 2 * BEAT) as f64, false)
    });
    r.key("cmd-v");
    let (verb, edit) = r.edit();
    let at = BAR + 2 * BEAT;
    assert_eq!(verb, "Paste");
    assert_eq!(added(edit), [(at, 4_096), (at + BEAT, -4_096)]);
    // The same shape for a controller without negative values.
    r.roll
        .update(r.cx, |r, cx| r.show_in_strip(Some(WHEEL), cx));
    r.key("cmd-v");
    assert_eq!(added(r.edit().1), [(at, 95), (at + BEAT, 32)]);
    // Notes are the target again after a click on one, and one clipboard is enough.
    r.cx.simulate_click(r.at(1200 * T, 60), NONE);
    r.take();
    r.key("cmd-c");
    assert!(r.read(|r| r.has_clipboard() && r.strip.clipboard.is_empty()));
    r.key("backspace");
    assert_eq!(r.edits(), [RollEvent::Delete { ids: vec![1] }]);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn altgr_and_the_desktop_modifier_do_not_edit_controllers(cx: &mut TestAppContext) {
    let r = Rig::strip(cx, BEND);
    r.cx.simulate_click(r.on(BEAT, 4_096), NONE);
    r.cx.simulate_keystrokes("super-a super-x super-alt-left ctrl-alt-left ctrl-alt-up");
    assert_eq!(r.chosen(), [10]);
    assert!(r.edits().is_empty());
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_toggles_controller_events_and_draws_on_the_grid_beside_them(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, BEND);
    let a = r.on(BEAT, 4_096);
    let b = r.on(2 * BEAT, -4_096);
    r.cx.simulate_click(a, NONE);
    r.cx.simulate_click(b, CONTROL);
    assert_eq!(r.chosen(), [10, 11]);
    r.cx.simulate_click(b, CONTROL);
    assert_eq!(r.chosen(), [10]);
    assert!(r.edits().is_empty());

    let from = r.on(PART / 2, 8_191);
    let to = r.on(2 * PART + PART / 2, -8_192);
    r.drag_with(from, to, CONTROL, CONTROL);
    let (range, steps) = drawn(BEND, r.edit().1);
    assert_eq!(range, 0..3 * PART);
    assert_eq!(
        steps.iter().map(|&(tick, _)| tick).collect::<Vec<_>>(),
        [0, PART, 2 * PART]
    );
}

/// Aside and up, and the start of a press of the pedal.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn events_that_ctrl_adds_keep_to_the_grid(cx: &mut TestAppContext) {
    for (kind, number, to) in [
        (BEND, 4_096, (BEAT + PART + PART / 3, 4_096)),
        (BEND, 4_096, (BEAT, 8_000)),
        (PEDAL, 127, (BEAT + PART + PART / 3, 127)),
    ] {
        let mut cx = cx.clone();
        let mut r = Rig::strip(&mut cx, kind);
        let from = r.on(BEAT, number);
        let to = r.on(to.0, to.1);
        let mut dragged = |pressed: Modifiers, then: &[Modifiers]| {
            r.down(from, pressed);
            for &keys in then {
                r.cx.simulate_modifiers_change(keys);
            }
            r.to(to, then.last().copied().unwrap_or(pressed));
            r.up(to);
            r.roll.update(r.cx, |roll, _| roll.strip.selected.clear());
            r.edit()
        };
        let plain = dragged(NONE, &[]);
        let fine = dragged(NONE, &[CONTROL]);
        assert_ne!(fine, plain);
        assert_eq!(dragged(CONTROL, &[]), plain);
        assert_eq!(dragged(CONTROL, &[NONE, CONTROL]), fine);
    }
}

#[gpui::test]
fn the_pencil_draws_a_course_in_parts_of_the_grid(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, BEND);
    r.widget("roll-pencil");
    let middle = PART / 2;
    r.down(r.on(BEAT + middle, 8_191), NONE);
    assert_eq!(r.shown()[..2], [(BEAT, 8_191), (BEAT + PART, 4_096)]);
    // So fast that two parts have no event of the mouse.
    r.to(r.on(BEAT + 3 * PART + middle, -8_192), NONE);
    let before_release = r.shown();
    r.up(r.on(BEAT + 3 * PART + middle, -8_192));
    let (verb, edit) = r.edit();
    let (range, steps) = drawn(BEND, edit);
    assert_eq!((verb, range), ("Draw", BEAT..2 * BEAT));
    assert_eq!(steps.len(), 4);
    assert_eq!(steps[0], (BEAT, 8_191));
    assert_eq!(steps[3], (BEAT + 3 * PART, -8_192));
    assert!((steps[1].1 - 2_730).abs() < 300, "{steps:?}");
    assert!((steps[2].1 + 2_730).abs() < 300, "{steps:?}");
    assert_eq!(before_release[..4], steps);
    assert_eq!(before_release[4..], [(2 * BEAT, -4_096), (3 * BEAT, 0)]);
    // A level line needs one event, and the old value comes back after it.
    let from = r.on(BEAT + PART + middle, 0);
    r.down(from, NONE);
    r.to(r.on(BEAT + 2 * PART + middle, 0), NONE);
    let expected = [
        (BEAT, 4_096),
        (BEAT + PART, 0),
        (BEAT + 3 * PART, 4_096),
        (2 * BEAT, -4_096),
        (3 * BEAT, 0),
    ];
    assert_eq!(r.shown(), expected);
    r.up(from);
    let (range, _) = drawn(BEND, r.edit().1);
    assert_eq!(range, BEAT + PART..BEAT + 3 * PART);
    // Outside of the region nothing is drawn.
    let end = r.on(2 * BAR - middle, 8_191);
    r.drag(end, end + point(px(400.0), px(0.0)), NONE);
    assert_eq!(
        drawn(BEND, r.edit().1),
        (2 * BAR - PART..2 * BAR, vec![(2 * BAR - PART, 8_191)])
    );
    let start = r.on(middle, -8_192);
    r.drag(
        start,
        point(r.read(|r| r.areas.strip.left()), start.y - px(30.0)),
        NONE,
    );
    let (range, steps) = drawn(BEND, r.edit().1);
    assert_eq!((range, steps.len()), (0..PART, 1));
    // Finer than the grid with Control.
    r.down(r.on(BAR, 0), NONE);
    r.to(r.on(BAR + BEAT, 8_191), CONTROL);
    assert!(r.shown().len() > 20);
    r.key("escape");
    r.up(r.on(BAR, 0));
    assert!(r.edits().is_empty());
    assert_eq!(r.shown().len(), 3);
    // Command gives the other tool.
    r.drag_with(
        r.on(BEAT - PART, 8_191),
        r.on(3 * BEAT + PART, -8_192),
        CMD,
        CMD,
    );
    assert_eq!(r.chosen(), [10, 11, 12]);
    r.widget("roll-pointer");
    r.drag_with(r.on(middle, 8_191), r.on(middle + 10 * T, 8_191), CMD, CMD);
    assert_eq!(drawn(BEND, r.edit().1), (0..PART, vec![(0, 8_191)]));
}

#[gpui::test]
fn the_pencil_adds_notes_too(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.widget("roll-pencil");
    r.cx.simulate_click(r.at(2430 * T, 61), NONE);
    assert!(matches!(r.edits()[..], [RollEvent::Add { key: 61, .. }]));
    r.cx.simulate_click(r.at(2430 * T, 61), CMD);
    assert!(r.edits().is_empty());
}

#[gpui::test]
fn a_click_presses_the_pedal_for_one_part_of_the_grid(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, PEDAL);
    r.cx.simulate_click(r.on(3 * BEAT + PART / 2, 100), NONE);
    assert_eq!(r.edit(), ("Add", held(3 * BEAT..3 * BEAT + PART)));
    // Not into the press beside it: they would be one.
    r.cx.simulate_click(r.on(BAR - PART / 2, 10), NONE);
    assert_eq!(r.edit(), ("Add", held(BAR - PART..BAR - T)));
    r.cx.simulate_click(r.on(2 * BEAT + PART / 2, 10), NONE);
    assert_eq!(r.edit(), ("Add", held(2 * BEAT + T..2 * BEAT + PART)));
    r.cx.simulate_click(r.on(2 * BAR - PART / 2, 10), NONE);
    assert_eq!(r.edit(), ("Add", held(2 * BAR - PART..2 * BAR)));
    // A click on a press selects it as a whole. Outside of the region, or with Shift,
    // nothing is pressed.
    r.cx.simulate_click(r.on(BEAT + PART, 30), NONE);
    assert_eq!(
        (r.chosen(), r.read(|r| r.selected_in_strip())),
        (vec![30, 31], 1)
    );
    r.cx.simulate_click(r.on(3 * BEAT, 30), SHIFT);
    assert_eq!(r.chosen(), [30, 31]);
    let outside = point(r.read(|r| r.areas.strip.left()) + px(2.0), r.on(0, 60).y);
    r.cx.simulate_click(outside, NONE);
    assert!(r.edits().is_empty());
    // The pencil holds it as long as one draws.
    r.down(r.on(2 * BEAT + PART / 2, 10), CMD);
    assert_eq!(r.shown()[2..4], [(2 * BEAT + T, 127), (2 * BEAT + PART, 0)]);
    r.to(r.on(3 * BEAT, 10), CMD);
    r.up(r.on(3 * BEAT, 10));
    assert_eq!(r.edit(), ("Add", held(2 * BEAT + T..3 * BEAT)));
    // To the left, too.
    r.drag_with(r.on(PART + PART / 2, 10), r.on(0, 10), CMD, CMD);
    assert_eq!(r.edit(), ("Add", held(0..2 * PART)));
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_on_a_pedal_edge_toggles_the_whole_press(cx: &mut TestAppContext) {
    let r = Rig::strip(cx, PEDAL);
    let first = r.on(BEAT + PART, 30);
    let edge = r.on(BAR, 60) + point(px(2.), px(0.));
    r.cx.simulate_click(first, NONE);
    r.cx.simulate_click(edge, CONTROL);
    assert_eq!(r.chosen(), [30, 31, 32, 33]);
    r.cx.simulate_click(edge, CONTROL);
    assert_eq!(r.chosen(), [30, 31]);
    assert!(r.edits().is_empty());
}

#[gpui::test]
fn edges_and_bars_of_the_pedal_stop_at_their_neighbours(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, PEDAL);
    let side = point(px(2.0), px(0.0));
    let (start, end) = (r.on(BAR, 60) + side, r.on(BAR + BEAT, 60) - side);
    r.drag(
        end,
        end + point(r.on(PART, 0).x - r.on(0, 0).x, px(20.0)),
        NONE,
    );
    let (verb, edit) = r.edit();
    assert_eq!(verb, "Change");
    assert_eq!(placed(edit), [(33, BAR + BEAT + PART, 0)]);
    r.drag(start, start - point(px(900.0), px(0.0)), NONE);
    assert_eq!(placed(r.edit().1), [(32, 2 * BEAT + T, 127)]);
    r.drag(start, start + point(px(900.0), px(0.0)), NONE);
    assert_eq!(placed(r.edit().1), [(32, BAR + BEAT - T, 127)]);
    r.drag(end, end + point(px(900.0), px(0.0)), NONE);
    assert_eq!(placed(r.edit().1), [(33, 2 * BAR, 0)]);
    // The bar moves both ends.
    let bar = r.on(BAR + BEAT / 2, 60);
    r.down(bar, NONE);
    r.to(r.on(BAR + BEAT / 2 - PART, 60), NONE);
    assert_eq!(r.shown()[2..], [(BAR - PART, 127), (BAR + BEAT - PART, 0)]);
    r.up(bar);
    assert_eq!(r.edit().0, "Move");
    r.drag(bar, bar - point(px(900.0), px(0.0)), NONE);
    assert_eq!(
        placed(r.edit().1),
        [(32, 2 * BEAT + T, 127), (33, 3 * BEAT + T, 0)]
    );
    r.key("alt-right");
    assert_eq!(
        placed(r.edit().1),
        [(32, BAR + PART, 127), (33, BAR + BEAT + PART, 0)]
    );
    // Both, with the two ends of the region as limits.
    r.key("cmd-a");
    assert_eq!(r.read(|r| r.selected_in_strip()), 2);
    r.drag(bar, bar - point(px(900.0), px(0.0)), NONE);
    let moved = placed(r.edit().1);
    assert_eq!(
        moved.iter().map(|c| c.1).collect::<Vec<_>>(),
        [0, BEAT, 3 * BEAT, BAR]
    );
    // A copy with Option.
    r.cx.simulate_click(bar, NONE);
    r.drag(bar, r.on(BAR + 2 * BEAT + BEAT / 2, 60), ALT);
    assert_eq!(r.edit(), ("Copy", held(BAR + 2 * BEAT..BAR + 3 * BEAT)));
    r.key("delete");
    let ids = [32, 33].map(ControlId::from_raw).to_vec();
    assert_eq!(r.edit(), ("Delete", ControlEdit::Delete { ids, up: None }));
    r.key("cmd-c");
    r.roll
        .update(r.cx, |r, _| r.set_playhead((4 * BAR - PART) as f64, false));
    r.key("cmd-v");
    assert_eq!(r.edit(), ("Paste", held(2 * BAR - PART..2 * BAR)));
}

#[gpui::test]
fn a_press_can_reach_over_the_edges_of_the_region(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, PEDAL);
    // From the middle of the first press to the middle of the second one.
    r.set(Some(RollContent {
        region: (2 * BAR + BEAT + 2 * PART, 3 * BAR + 2 * PART),
        before: [(PEDAL, 1.0)].into(),
        ..with(controls())
    }));
    let (left, right) = (BEAT + 2 * PART, BAR + 2 * PART);
    let side = point(px(2.0), px(0.0));
    assert_eq!(r.shown(), [(2 * BEAT, 0), (BAR, 127)]);
    // Its start lies before the region, so only its end can move.
    r.drag(r.on(left, 60) + side, r.on(left + PART, 60), NONE);
    assert!(r.edits().is_empty());
    r.drag(
        r.on(2 * BEAT, 60) - side,
        r.on(2 * BEAT - PART, 60) - side,
        NONE,
    );
    assert_eq!(placed(r.edit().1), [(31, 2 * BEAT - PART, 0)]);
    r.cx.simulate_click(r.on(left + PART, 60), NONE);
    r.key("backspace");
    let deleted = ControlEdit::Delete {
        ids: vec![ControlId::from_raw(31)],
        up: Some(left),
    };
    assert_eq!(r.edit(), ("Delete", deleted));
    // The second one goes on after the region. Its end comes into it as a new event.
    r.drag(r.on(right, 60) - side, r.on(right - PART, 60) - side, NONE);
    let up = ControlEdit::Draw {
        range: right - PART..right,
        steps: vec![(right - PART, 0.0, Default::default())],
    };
    assert_eq!(r.edit(), ("Change", up));
    let bar = r.on(BAR + PART, 60);
    r.key("cmd-a");
    r.drag(bar, r.on(BAR - BEAT + PART, 60), ALT);
    assert_eq!(r.edit(), ("Copy", held(BAR - BEAT..right - BEAT)));
}

#[gpui::test]
fn copy_keeps_the_part_of_a_press_inside_the_region(cx: &mut TestAppContext) {
    let left = BEAT + PART;
    let right = left + 3 * PART;
    let at = BAR;
    for (change, steps) in [
        (left + PART, vec![(at, 90), (at + PART, 110)]),
        (left, vec![(at, 110)]),
    ] {
        let mut r = Rig::strip(cx, PEDAL);
        r.cx.simulate_click(r.on(BEAT + PART, 60), NONE);
        r.key("cmd-c");
        r.set(Some(RollContent {
            region: (2 * BAR + left, 2 * BAR + right),
            before: [(PEDAL, controllers::amount(PEDAL, 90))].into(),
            ..with(vec![control(40, change, PEDAL, 110)])
        }));
        r.cx.simulate_click(r.on(left + PART, 60), NONE);
        r.key("cmd-c");
        assert!(r.edits().is_empty());
        r.set(Some(content()));
        r.roll
            .update(r.cx, |r, _| r.set_playhead((2 * BAR + at) as f64, false));
        r.key("cmd-v");
        let (verb, edit) = r.edit();
        assert_eq!(verb, "Paste");
        assert_eq!(drawn(PEDAL, edit), (at..at + right - left, steps));
    }
}

#[gpui::test]
fn cut_leaves_sustain_events_that_belong_to_no_selected_press(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, PEDAL);
    let mut all = vec![
        control(31, 2 * BEAT, PEDAL, 40),
        control(32, 3 * BEAT, PEDAL, 0),
        control(33, BAR, PEDAL, 127),
        control(34, BAR + BEAT, PEDAL, 0),
    ];
    let split = RollContent {
        region: (2 * BAR + BEAT + PART, 4 * BAR),
        before: [(PEDAL, 1.0)].into(),
        ..with(all.clone())
    };
    r.set(Some(split.clone()));
    r.cx.simulate_click(r.on(BEAT + 2 * PART, 60), NONE);
    r.cx.simulate_click(r.on(BAR + PART, 60), SHIFT);
    // A collaborator releases the pedal earlier. The old release and its tail
    // are still selected, but they no longer belong to either press.
    all.insert(0, control(35, BEAT + 2 * PART, PEDAL, 0));
    r.set(Some(RollContent {
        controls: Arc::new(all),
        ..split
    }));
    assert_eq!(r.chosen(), [31, 32, 33, 34]);
    r.key("cmd-x");
    let ids = [33, 34].map(ControlId::from_raw).to_vec();
    assert_eq!(r.edit(), ("Cut", ControlEdit::Delete { ids, up: None }));
}

#[gpui::test]
fn a_double_click_on_a_value_types_it(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, BEND);
    r.double(r.on(BEAT, 4_096));
    assert!(r.edits().is_empty());
    assert!(r.read(|r| r.strip.field.is_some()));
    r.cx.run_until_parked();
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    r.cx.simulate_input("9000");
    r.cx.simulate_keystrokes("enter");
    // It says that this is wrong, and waits.
    assert!(r.read(|r| r.strip.field.is_some()));
    assert!(r.edits().is_empty());
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    r.cx.simulate_input("-1234");
    r.cx.simulate_keystrokes("enter");
    let (verb, edit) = r.edit();
    assert_eq!((verb, placed(edit)), ("Change", vec![(10, BEAT, -1_234)]));
    assert!(r.read(|r| r.strip.field.is_none()));
    // The roll has the keys again.
    r.key("alt-right");
    assert_eq!(placed(r.edit().1), [(10, BEAT + PART, 4_096)]);
    r.double(r.on(BEAT, 4_096));
    r.cx.simulate_keystrokes("escape");
    assert!(r.read(|r| r.strip.field.is_none()));
    assert!(r.edits().is_empty());
}

#[gpui::test]
fn what_belongs_to_somebody_else_can_be_seen_but_not_changed(cx: &mut TestAppContext) {
    for kind in [BEND, PEDAL] {
        let mut r = Rig::strip(cx, kind);
        r.set(Some(RollContent {
            locked_by: Some("Mia".into()),
            ..with(controls())
        }));
        assert!(!r.shown().is_empty());
        let points = [r.on(BEAT + PART, 60), r.on(BEAT, 4_096), r.on(PART, 0)];
        for from in points {
            for m in [NONE, CMD, ALT] {
                r.drag_with(from, from + point(px(60.0), px(9.0)), m, m);
                r.cx.simulate_click(from, m);
            }
            r.double(from);
        }
        assert!(r.read(|r| r.strip.field.is_none()));
        r.key("cmd-a");
        assert!(!r.chosen().is_empty());
        for key in ["backspace", "cmd-x", "alt-left", "alt-up", "cmd-v"] {
            r.key(key);
        }
        assert!(r.edits().is_empty());
        // To copy it is allowed, as for notes.
        r.key("cmd-c");
        assert!(r.read(|r| r.has_clipboard()));
        r.widget("roll-strip");
        assert!(r.cx.debug_bounds("roll-delete-all").is_none());
    }
}

/// It holds nothing that the other one could take away.
#[gpui::test]
fn the_pencil_draws_on_while_somebody_else_changes_the_region(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, BEND);
    r.roll.update(r.cx, |roll, _| roll.pencil = true);
    let start = r.on(BAR, 4_096);
    r.down(start, NONE);
    let mut all = controls();
    all.retain(|c| c.id.raw() != 10);
    r.set(Some(with(all)));
    assert!(r.read(|r| r.gesture.is_some()));
    let end = r.on(BAR + PART + PART / 2, -4_096);
    r.to(end, NONE);
    r.up(end);
    let (range, steps) = drawn(BEND, r.edit().1);
    assert_eq!((range, steps.len()), (BAR..BAR + 2 * PART, 2));
}

#[gpui::test]
fn a_gesture_goes_on_while_somebody_else_changes_other_events(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, BEND);
    let from = r.on(BEAT, 4_096);
    r.down(from, NONE);
    r.to(r.on(BEAT + PART, 4_096), NONE);
    // A new event and another value for the last one.
    let mut all = controls();
    all.retain(|c| c.id.raw() != 12);
    all.push(control(12, 3 * BEAT, BEND, 99));
    all.push(control(13, BAR, BEND, 500));
    r.set(Some(with(all.clone())));
    let expected = [
        (BEAT + PART, 4_096),
        (2 * BEAT, -4_096),
        (3 * BEAT, 99),
        (BAR, 500),
    ];
    assert_eq!(r.shown(), expected);
    r.up(from);
    assert_eq!(placed(r.edit().1), [(10, BEAT + PART, 4_096)]);
    // What somebody else has moved is not in the hand any more.
    r.down(from, NONE);
    r.to(r.on(BEAT + PART, 4_096), NONE);
    all.retain(|c| c.id.raw() != 10);
    all.insert(0, control(10, PART, BEND, 1));
    r.set(Some(with(all)));
    assert_eq!(r.shown()[0], (PART, 1));
    r.up(from);
    assert!(r.edits().is_empty());
    // Nor does a drag of notes stop because of a controller.
    let note = r.at(1200 * T, 60);
    r.down(note, NONE);
    r.to(r.at(1680 * T, 60), NONE);
    let notes = r.read(|r| r.content.as_ref().unwrap().notes.clone());
    r.set(Some(RollContent {
        notes,
        ..with(vec![])
    }));
    r.up(note);
    assert!(matches!(r.edits()[..], [RollEvent::Move { .. }]));
}

#[gpui::test]
fn the_right_button_opens_the_commands_for_an_event(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, BEND);
    let at = r.on(BEAT, 4_096);
    r.cx.simulate_mouse_down(at, MouseButton::Right, NONE);
    r.cx.simulate_mouse_up(at, MouseButton::Right, NONE);
    assert_eq!(r.chosen(), [10]);
    assert!(matches!(
        r.read(|r| r.strip.menu.as_ref().map(|menu| match menu {
            Menu::Commands(at) => *at,
            Menu::Kinds => point(px(0.0), px(0.0)),
        })),
        Some(p) if p == at
    ));
    assert!(r.cx.debug_bounds("roll-paste").is_none());
    r.widget("roll-delete");
    let ids = vec![ControlId::from_raw(10)];
    assert_eq!(r.edit(), ("Delete", ControlEdit::Delete { ids, up: None }));
    assert!(r.read(|r| r.strip.menu.is_none()));
}

#[gpui::test]
fn a_controller_without_a_known_value_begins_with_its_first_event(cx: &mut TestAppContext) {
    let mut r = Rig::strip(cx, VOLUME);
    assert_eq!(r.read(|r| r.strip.before), None);
    // There is no line that one could click on.
    for number in [0, 64, 127] {
        r.cx.simulate_click(r.on(BEAT, number), NONE);
    }
    assert!(r.edits().is_empty());
    r.double(r.on(BEAT, 127));
    assert_eq!(added(r.edit().1), [(BEAT, 127)]);
    // A region before this one has said it.
    r.set(Some(RollContent {
        before: [(VOLUME, 1.0)].into(),
        ..with(vec![])
    }));
    r.cx.simulate_click(r.on(2 * BEAT, 127), NONE);
    assert_eq!(added(r.edit().1), [(2 * BEAT, 127)]);
}

// ---- with a project behind it --------------------------------------------------

use crate::presenters::notes::Notes as Bridge;
use crate::presenters::support::Rig as Session;
use moss_project_model::demo::SplitMix64;
use moss_project_model::{ClipId, ClipTarget, Loop, SourceId, TrackKind, UndoScope};

struct Song<'a> {
    session: Session,
    bridge: Bridge,
    clip: ClipId,
    roll: Entity<PianoRoll>,
    cx: &'a mut VisualTestContext,
    events: Rc<RefCell<Vec<RollEvent>>>,
}

/// How a region shows the same two bars.
#[derive(Clone, Copy, Debug)]
enum Shape {
    Plain,
    Trimmed,
    Looped,
    Moved,
}

impl<'a> Song<'a> {
    fn new(cx: &'a mut TestAppContext, shape: Shape, kind: ControlKind) -> Self {
        let mut session = Session::new("Lee");
        let clip = session
            .edit(|e| {
                let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
                let clip = e.add_midi_clip(track, 2 * BAR, 2 * BAR, "Verse")?;
                let source = e.project().clip(clip).unwrap().source;
                let new: Vec<_> = controls().iter().map(NewControl::from).collect();
                e.add_controls(source, &new)?;
                match shape {
                    Shape::Plain => {}
                    Shape::Trimmed => {
                        // Both cuts go through a press and through the bend.
                        e.trim_left(&[(clip, 2 * BAR + BEAT + PART)])?;
                        e.trim_right(&[(clip, 3 * BAR + 2 * PART)])?;
                    }
                    Shape::Looped => e.loop_clips(&[clip], Loop::Until(9 * BAR))?,
                    Shape::Moved => e.move_clips(&[ClipTarget {
                        clip,
                        track,
                        start: 5 * BAR + 3 * PART,
                    }])?,
                }
                Ok(clip)
            })
            .unwrap();
        let (roll, cx) = cx.add_window_view(|_, cx| PianoRoll::new(cx));
        cx.simulate_resize(size(px(1040.0), px(320.0)));
        let events = Rc::new(RefCell::new(Vec::new()));
        let queue = events.clone();
        cx.update(|window, cx| {
            roll.focus_handle(cx).focus(window, cx);
            cx.subscribe(&roll, move |_, e: &RollEvent, _| {
                queue.borrow_mut().push(e.clone())
            })
            .detach()
        });
        let mut song = Self {
            session,
            bridge: Bridge::default(),
            clip,
            roll,
            cx,
            events,
        };
        song.refresh();
        song.roll
            .update(song.cx, |roll, cx| roll.show_in_strip(Some(kind), cx));
        song.cx.run_until_parked();
        song
    }

    fn refresh(&mut self) {
        let changed = self.session.tick();
        let (bridge, session, roll) = (&mut self.bridge, &mut self.session, &self.roll);
        let clip = [self.clip];
        self.cx
            .update(|_, cx| bridge.changed(session, &changed, &clip, roll, cx));
        self.cx.run_until_parked();
    }

    fn split_at(&mut self, tick: Ticks) {
        let clip = self.clip;
        self.clip = self.session.edit(|e| e.split_clips(&[clip], tick)).unwrap()[0];
        self.refresh();
    }

    /// Writes what the roll has asked for, as the window does.
    fn carry_out(&mut self) -> Result<usize, moss_project_session::SessionError> {
        let events = std::mem::take(&mut *self.events.borrow_mut());
        let mut edits = 0;
        for event in events {
            edits += usize::from(matches!(event, RollEvent::Controls { .. }));
            let (bridge, session, roll) = (&mut self.bridge, &mut self.session, &self.roll);
            self.cx
                .update(|_, cx| bridge.roll_event(session, &event, roll, cx))?;
        }
        self.cx.run_until_parked();
        Ok(edits)
    }

    fn source(&self) -> SourceId {
        self.session.project().clip(self.clip).unwrap().source
    }

    fn key(&mut self, key: &str) {
        self.cx.simulate_keystrokes(&crate::commands::pressed(key));
        self.carry_out().unwrap();
    }

    fn click(&mut self, tick: Ticks, number: i32, m: Modifiers) {
        let at = self.cx.read(|cx| {
            let r = self.roll.read(cx);
            let kind = r.strip.kind.unwrap();
            point(
                r.strip_x(tick),
                r.strip_y(kind, controllers::amount(kind, number)),
            )
        });
        self.cx.simulate_click(at, m);
        self.carry_out().unwrap();
    }

    /// `(tick, number)` of one kind in the whole source.
    fn lane(&self, kind: ControlKind) -> Vec<(Ticks, i32)> {
        let controls = self.session.project().controls(self.source());
        let lane = controls.iter().filter(|c| c.kind == kind);
        lane.map(|c| (c.tick, controllers::number(kind, c.amount)))
            .collect()
    }

    fn label(&self) -> String {
        let label = self.session.editor().undo_label(UndoScope::Edits);
        label.unwrap().to_owned()
    }
}

/// Draws, drags and clicks at random places, and looks whether the strip has shown
/// before what is written then. Nothing outside of the region may change.
#[gpui::test]
fn what_a_gesture_shows_is_what_it_writes(cx: &mut TestAppContext) {
    for (seed, shape) in [Shape::Plain, Shape::Trimmed, Shape::Looped, Shape::Moved]
        .into_iter()
        .enumerate()
    {
        for kind in [BEND, PEDAL, VOLUME] {
            let mut song = Song::new(cx, shape, kind);
            let mut random = SplitMix64(seed as u64 * 100 + 7);
            let mut written = 0;
            for step in 0..120 {
                let mut any = |n: usize| (random.next() >> 33) as usize % n;
                let area = song.cx.read(|cx| song.roll.read(cx).areas.strip);
                let (wide, high) = (f32::from(area.size.width), f32::from(area.size.height));
                let mut place = || {
                    let share = [any(1_000), any(1_000)].map(|n| n as f32 / 1_000.0);
                    area.origin
                        + point(
                            px(share[0] * (wide - 1.0)),
                            px(4.0 + share[1] * (high - 5.0)),
                        )
                };
                let mut way = [place(), place(), place()];
                // Every second time it takes hold of something.
                let event = song.cx.read(|cx| {
                    let r = song.roll.read(cx);
                    let event = r.strip.events.get(any(20))?;
                    let side = px(any(5) as f32 - 2.0);
                    Some(point(
                        r.strip_x(event.tick) + side,
                        r.strip_y(kind, event.amount),
                    ))
                });
                if let Some(event) = event.filter(|at| area.contains(at)) {
                    way[0] = event;
                }
                let (first, m) = [
                    (NONE, NONE),
                    (NONE, NONE),
                    (CMD, CMD),
                    (ALT, ALT),
                    (SHIFT, SHIFT),
                    (NONE, CONTROL),
                ][any(6)];
                let region = song.cx.read(|cx| song.roll.read(cx).region());
                let outside = |song: &Song| {
                    let mut lane = song.lane(kind);
                    lane.retain(|(tick, _)| !(region.start..=region.end).contains(tick));
                    lane
                };
                let before = outside(&song);
                let steps = song.session.history().len();
                song.cx
                    .simulate_mouse_down(way[0], MouseButton::Left, first);
                song.cx.simulate_mouse_move(way[1], MouseButton::Left, m);
                song.cx.simulate_mouse_move(way[2], MouseButton::Left, m);
                let look = |song: &Song| {
                    song.cx.read(|cx| {
                        let shown = song.roll.read(cx).shown_events(kind).into_owned();
                        // What lets a pedal go at the end is for other regions.
                        let is_seen = |c: &Control| kind != PEDAL || c.tick < region.end;
                        let shown = shown.into_iter().filter(is_seen);
                        shown.map(|c| (c.tick, c.amount)).collect::<Vec<_>>()
                    })
                };
                let shown = look(&song);
                song.cx.simulate_mouse_up(way[2], MouseButton::Left, m);
                let edits = song.carry_out().unwrap();
                assert!(edits <= 1);
                let context = format!("{shape:?} {kind:?} step {step} {m:?} {way:?}");
                assert_eq!(shown, look(&song), "{context}");
                assert_eq!(before, outside(&song), "{context}");
                assert!(song.session.history().len() <= steps + edits, "{context}");
                written += song.session.history().len() - steps;
                // Presses stay in their order and do not touch.
                song.cx.read(|cx| {
                    let presses = &song.roll.read(cx).strip.presses;
                    assert!(presses.windows(2).all(|two| two[0].end <= two[1].start));
                });
                if step % 4 == 3 && song.session.history().len() > steps {
                    song.session.undo(UndoScope::Edits).unwrap();
                    song.refresh();
                }
            }
            assert!(written > 10, "{shape:?} {kind:?} {written}");
        }
    }
}

#[gpui::test]
fn a_gesture_is_one_step_with_a_name_and_can_be_undone(cx: &mut TestAppContext) {
    let mut song = Song::new(cx, Shape::Plain, PEDAL);
    let old = song.lane(PEDAL);
    let steps = song.session.history().len();
    song.click(3 * BEAT + PART / 2, 60, NONE);
    let pressed = [(3 * BEAT, 127), (3 * BEAT + PART, 0)];
    assert_eq!(song.lane(PEDAL)[2..4], pressed);
    assert_eq!(song.label(), "Add Sustain");
    // It is selected, so Delete takes both events away again.
    song.key("backspace");
    assert_eq!(
        (song.lane(PEDAL), song.label()),
        (old.clone(), "Delete Sustain".into())
    );
    song.key("cmd-a");
    song.key("alt-right");
    assert_eq!(song.label(), "Move Sustain");
    assert_eq!(song.lane(PEDAL)[0], (BEAT + PART, 127));
    assert_eq!(song.session.history().len(), steps + 3);
    for _ in 0..3 {
        song.session.undo(UndoScope::Edits).unwrap();
    }
    song.refresh();
    assert_eq!(song.lane(PEDAL), old);
    // The other controllers have never moved.
    assert_eq!(song.lane(BEND).len(), 3);
    assert_eq!(song.lane(WHEEL), [(BEAT, 100)]);
}

#[gpui::test]
fn events_are_pasted_only_into_the_region(cx: &mut TestAppContext) {
    let mut song = Song::new(cx, Shape::Trimmed, BEND);
    song.key("cmd-a");
    song.key("cmd-c");
    song.session.seek(0);
    song.refresh();
    let old = song.lane(BEND);
    song.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-v"));
    let problem = song.carry_out().unwrap_err().to_string();
    assert!(problem.contains("outside of the region"), "{problem}");
    assert_eq!(song.lane(BEND), old);
    song.session.seek(3 * BAR + PART);
    song.refresh();
    song.key("cmd-v");
    // The region ends before the second one.
    let mut expected = old;
    expected.push((BAR + PART, -4_096));
    assert_eq!(song.lane(BEND), expected);
    assert_eq!(song.label(), "Paste Pitch Bend");
}

#[gpui::test]
fn the_cut_shortcut_keeps_the_incoming_press_once_the_edit_succeeds(cx: &mut TestAppContext) {
    let mut song = Song::new(cx, Shape::Plain, PEDAL);
    let left = BEAT + PART;
    song.split_at(2 * BAR + left);
    song.click(BAR + PART, 60, NONE);
    song.key("cmd-c");
    let clipboard = |song: &Song<'_>| {
        song.cx
            .read(|cx| song.roll.read(cx).strip.clipboard.clone())
    };
    let previous = clipboard(&song);
    assert_eq!(previous.len(), 2);
    let old = song.lane(PEDAL);
    song.click(left + PART, 60, NONE);
    let track = song.session.project().clip(song.clip).unwrap().track;
    let sampler = moss_project_session::Instrument::Sampler;
    let device = moss_project_model::Device::Instrument {
        number: sampler.number(),
        name: sampler.name().into(),
    };
    song.session
        .edit(|e| e.add_slot(track, device, None, None))
        .unwrap();
    song.session.select_track(Some(track));
    song.session.record().unwrap();
    song.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-x"));
    let error = song.carry_out().unwrap_err().to_string();
    assert!(error.contains("Stop recording"), "{error}");
    assert_eq!(song.lane(PEDAL), old);
    assert_eq!(clipboard(&song), previous);
    song.session.cancel_recording();
    song.refresh();

    song.key("cmd-x");
    assert_eq!(
        song.lane(PEDAL),
        [(BEAT, 127), (left, 0), (BAR, 127), (BAR + BEAT, 0)]
    );
    let at = 2 * BEAT;
    song.session.seek(2 * BAR + at);
    song.refresh();
    song.key("cmd-v");
    assert_eq!(
        song.lane(PEDAL),
        [
            (BEAT, 127),
            (left, 0),
            (at, 127),
            (at + 2 * BEAT - left, 0),
            (BAR, 127),
            (BAR + BEAT, 0),
        ]
    );
}

#[gpui::test]
fn the_menu_cuts_and_pastes_both_selected_presses_after_a_split(cx: &mut TestAppContext) {
    let mut song = Song::new(cx, Shape::Plain, PEDAL);
    let left = BEAT + PART;
    song.split_at(2 * BAR + left);
    let old = song.lane(PEDAL);
    song.click(left + PART, 60, NONE);
    song.click(BAR + PART, 60, SHIFT);
    let at = 3 * BEAT;
    let choose = |song: &mut Song, row: &'static str| {
        let menu_at = song.cx.read(|cx| {
            let r = song.roll.read(cx);
            point(r.strip_x(at), r.strip_y(PEDAL, 0.5))
        });
        song.cx
            .simulate_mouse_down(menu_at, MouseButton::Right, NONE);
        song.cx.simulate_mouse_up(menu_at, MouseButton::Right, NONE);
        song.cx.run_until_parked();
        let row = song.cx.debug_bounds(row).unwrap().center();
        song.cx.simulate_click(row, NONE);
        song.carry_out().unwrap();
    };
    choose(&mut song, "roll-cut");
    let cut = [(BEAT, 127), (left, 0)];
    assert_eq!(song.lane(PEDAL), cut);
    song.session.seek(2 * BAR + at);
    song.refresh();
    choose(&mut song, "roll-paste");
    let pasted = [
        (BEAT, 127),
        (left, 0),
        (at, 127),
        (at + 2 * BEAT - left, 0),
        (at + BAR - left, 127),
        (at + BAR + BEAT - left, 0),
    ];
    assert_eq!(song.lane(PEDAL), pasted);
    song.session.undo(UndoScope::Edits).unwrap();
    song.refresh();
    assert_eq!(song.lane(PEDAL), cut);
    song.session.undo(UndoScope::Edits).unwrap();
    song.refresh();
    assert_eq!(song.lane(PEDAL), old);
    song.session.redo(UndoScope::Edits).unwrap();
    song.refresh();
    assert_eq!(song.lane(PEDAL), cut);
    song.session.redo(UndoScope::Edits).unwrap();
    song.refresh();
    assert_eq!(song.lane(PEDAL), pasted);
}

#[gpui::test]
fn delete_all_and_thin_out_leave_what_has_been_cut_off(cx: &mut TestAppContext) {
    let mut song = Song::new(cx, Shape::Trimmed, BEND);
    let source = song.source();
    let wobble = (0..8).map(|i| NewControl::new(3 * BEAT + PART + i * T, BEND, i as f32 * 0.002));
    let wobble: Vec<_> = wobble.collect();
    song.session
        .edit(|e| e.add_controls(source, &wobble))
        .unwrap();
    song.refresh();
    let choose = |song: &mut Song, row: &'static str| {
        for id in ["roll-strip", row] {
            let at = song.cx.debug_bounds(id).unwrap().center();
            song.cx.simulate_click(at, NONE);
        }
        song.carry_out().unwrap();
    };
    choose(&mut song, "roll-thin-out");
    assert_eq!(song.label(), "Thin Out Pitch Bend");
    let left = song.lane(BEND);
    assert_eq!(
        left[..3],
        [(BEAT, 4_096), (2 * BEAT, -4_096), (3 * BEAT, 0)]
    );
    assert!(left.len() < 6, "{left:?}");
    choose(&mut song, "roll-delete-all");
    assert_eq!(song.label(), "Delete All Pitch Bend");
    // The first one lies before the region and still holds in it.
    assert_eq!(song.lane(BEND), [(BEAT, 4_096)]);
    assert!(
        (song.cx)
            .read(|cx| song.roll.read(cx).strip.before)
            .is_some_and(|it| it > 0.4)
    );
}

/// The pedal went down before the region begins. It must not stay there for ever.
#[gpui::test]
fn delete_all_lets_go_of_a_pedal_from_before_the_region(cx: &mut TestAppContext) {
    for events in [vec![(BEAT, 1.0), (2 * BEAT, 0.0)], vec![(BEAT, 1.0)]] {
        let mut song = Song::new(cx, Shape::Trimmed, PEDAL);
        let source = song.source();
        let start = song.cx.read(|cx| song.roll.read(cx).region().start);
        let old: Vec<_> = (song.session.project().controls(source).iter())
            .filter(|c| c.kind == PEDAL)
            .map(|c| c.id)
            .collect();
        let new: Vec<_> = (events.iter())
            .map(|&(tick, amount)| NewControl::new(tick, PEDAL, amount))
            .collect();
        song.session
            .edit(|e| {
                e.delete_controls(source, &old)?;
                e.add_controls(source, &new)
            })
            .unwrap();
        song.refresh();
        let presses = |song: &Song| (song.cx).read(|cx| song.roll.read(cx).strip.presses.len());
        assert_eq!(presses(&song), 1);
        for id in ["roll-strip", "roll-delete-all"] {
            let at = song.cx.debug_bounds(id).unwrap().center();
            song.cx.simulate_click(at, NONE);
        }
        song.carry_out().unwrap();
        assert_eq!(song.lane(PEDAL), [(BEAT, 127), (start, 0)]);
        assert_eq!(presses(&song), 0);
        // And once more, with what lets it go now.
        song.key("cmd-a");
        song.key("backspace");
        assert_eq!(song.lane(PEDAL), [(BEAT, 127), (start, 0)]);
    }
}

#[gpui::test]
fn the_pedal_clipboard_keeps_the_recorded_hold(cx: &mut TestAppContext) {
    let mut song = Song::new(cx, Shape::Plain, PEDAL);
    let source = song.source();
    let hold = moss_project_model::Hold {
        to: Some(moss_project_model::ObjectId::from_raw(42)),
        ..Default::default()
    };
    song.session
        .edit(|e| {
            e.delete_control_kind(source, PEDAL)?;
            let down = NewControl {
                tick: BEAT,
                kind: PEDAL,
                amount: 1.,
                hold,
                bend: Default::default(),
            };
            let up = NewControl {
                tick: 2 * BEAT,
                amount: 0.,
                hold: Default::default(),
                ..down
            };
            e.add_controls(source, &[down, up])
        })
        .unwrap();
    song.refresh();
    song.key("cmd-a");
    song.key("cmd-c");
    song.session.seek(3 * BAR);
    song.refresh();
    song.key("cmd-v");
    let controls = song.session.project().controls(source);
    let copied = controls
        .iter()
        .find(|c| c.kind == PEDAL && c.tick == BAR)
        .unwrap();
    assert_eq!(copied.hold, hold);
}
