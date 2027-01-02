//! What a hand and the keys write, in a session that answers.

use super::*;
use crate::effect_panel::tests::name_in_focus;
use family::tests::Whole;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use midi::bench::held;
use moss_project_model::{DrawnSteps, TICKS_PER_WHOLE, UndoScope};
use pattern::{between, column_at, value_at};

type Hands<'a> = midi::desk::Hands<'a, Arpeggio>;

/// An Arpeggiator in a song, with these steps and numbers.
fn hands<'a>(cx: &'a mut TestAppContext, own: &[(u16, f64)]) -> Hands<'a> {
    Hands::open(cx, (MidiEffect::Arpeggiator, &ARPEGGIATOR), |desk, slot| {
        for &(id, value) in own {
            let Some((lane, step)) = StepLane::of(id) else {
                desk.rig.turn_knobs(slot, &[(id, Some(value))]).unwrap();
                continue;
            };
            let values = [(step, value as i32)].into();
            let steps = DrawnSteps { slot, lane, values };
            desk.rig.edit(|e| e.set_midi_steps(&steps)).unwrap();
        }
    })
}

impl Hands<'_> {
    /// The middle of a column, at the height of a value.
    fn place(&self, lane: StepLane, column: usize, value: i32) -> Pos {
        let x = LEFT + (column as f32 + 0.5) * (RIGHT - LEFT) / 16.;
        self.at(x, height_of(lane, value))
    }

    fn choose(&mut self, lane: StepLane) {
        self.panel.update(self.cx, |panel, cx| {
            let place = Place { lane, column: 0 };
            panel.show(place.open(panel.open), cx);
        });
        self.settle();
    }

    /// What the lane has in the song and for the player.
    fn lane(&self, lane: StepLane, count: usize) -> Vec<i32> {
        let fields = self.desk.rig.midi_fields(self.slot);
        (0..count).map(|n| Numbers(&fields).step(lane, n)).collect()
    }

    fn kinds(&self, count: usize) -> String {
        let letters: Vec<_> = StepLane::LETTERS.chars().collect();
        let kinds = self.lane(StepLane::Kind, count).into_iter();
        kinds.map(|kind| letters[kind as usize]).collect()
    }

    fn focus_pattern(&mut self) {
        let Self { panel, cx, .. } = self;
        cx.update(|w, cx| {
            let params = panel.read(cx).parameters.clone();
            let focus = params.read(cx).stop_focus(pattern::PATTERN, cx);
            focus.focus(w, cx);
        });
        self.settle();
    }
}

const VELOCITY: StepLane = StepLane::Velocity;

#[test]
fn a_line_gives_each_column_the_height_at_its_middle() {
    let at = |x: f32, y: f32| point(px(x), px(y));
    let columns = between(at(70., 200.), at(70. + 4. * 46., 240.), 46., 16);
    assert_eq!(
        columns.iter().map(|it| it.0).collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    assert!(columns.windows(2).all(|two| two[0].1 < two[1].1));
    assert_eq!(columns[3].1, 240.);
    let back = between(at(70. + 4. * 46., 240.), at(70., 200.), 46., 16);
    assert_eq!(back.iter().map(|it| it.0).collect::<Vec<_>>(), [3, 2, 1, 0]);
    assert_eq!(back[2].1, columns[0].1, "the same line from the other end");
    assert_eq!(between(at(70., 200.), at(75., 210.), 46., 16), [(0, 210.)]);
    // Outside of the pattern the edge counts.
    assert_eq!(column_at(-20., 46., 16), 0);
    assert_eq!(column_at(2000., 46., 16), 15);
}

#[test]
fn each_value_is_found_where_it_is_drawn() {
    for lane in StepLane::ALL {
        for value in lane.range() {
            let y = match lane {
                // In the middle of its block.
                StepLane::Hits => height_of(lane, value) + 6.,
                _ => height_of(lane, value),
            };
            assert_eq!(value_at(lane, y), value, "{lane:?}");
        }
    }
}

#[gpui::test]
fn a_fast_stroke_leaves_no_step_out(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[]);
    let [from, to] =
        [(1, 40), (9, 200)].map(|(column, value)| hands.place(VELOCITY, column, value));
    hands.down(from, Modifiers::none());
    hands.move_to(to);
    let heard = hands.lane(VELOCITY, 12);
    assert_eq!(heard[0], 100);
    assert_eq!(heard[1..10], [40, 60, 80, 100, 120, 140, 160, 180, 200]);
    assert_eq!(heard[10..], [100, 100]);
    hands.up(to);
    assert_eq!(hands.lane(VELOCITY, 12), heard);

    // The engine makes the same notes of it as of the steps that an agent writes.
    let notes = |hands: &Hands| {
        let fields = hands.desk.rig.midi_fields(hands.slot);
        let chain = MidiChain::alone(MidiEffect::Arpeggiator, &fields);
        chain.plays(&[held(60, 0., 8.), held(64, 0., 8.)], 2 * TICKS_PER_WHOLE)
    };
    let drawn = notes(&hands);
    hands.undo(UndoScope::Edits);
    assert_ne!(notes(&hands), drawn);
    let steps = DrawnSteps {
        slot: hands.slot,
        lane: VELOCITY,
        values: (1..10).map(|n| (n, 20 * n as i32 + 20)).collect(),
    };
    hands.desk.rig.edit(|e| e.set_midi_steps(&steps)).unwrap();
    assert_eq!(notes(&hands), drawn);
}

#[gpui::test]
fn a_stroke_writes_the_step_that_sounds_on_the_second_page(cx: &mut TestAppContext) {
    let mut own = drawn(VELOCITY, &[100, 90, 80, 70, 60]);
    own.extend([(RESTART, SONG), (VELOCITY_STEPS, 5.)]);
    let mut hands = hands(cx, &own);
    hands.desk.run();
    hands.desk.rig.play_from(TICKS_PER_WHOLE);
    hands.settle();
    let now = hands.own(|own| own.now).unwrap();
    assert_eq!((now.column, now.step), (0, 0));
    let at = hands.place(VELOCITY, now.column, 120);
    hands.down(at, Modifiers::none());
    hands.up(at);
    assert_eq!(hands.lane(VELOCITY, 5), [100, 120, 80, 70, 60]);
}

#[gpui::test]
fn shift_holds_the_first_value_and_option_wipes(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &drawn(VELOCITY, &[10; 16]));
    let [from, to] =
        [(0, 150), (3, 30)].map(|(column, value)| hands.place(VELOCITY, column, value));
    hands.down(from, Modifiers::shift());
    hands.move_to(to);
    hands.up(to);
    assert_eq!(hands.lane(VELOCITY, 5), [150, 150, 150, 150, 10]);
    let [from, to] =
        [(1, 20), (2, 190)].map(|(column, value)| hands.place(VELOCITY, column, value));
    hands.down(from, Modifiers::alt());
    hands.move_to(to);
    hands.up(to);
    assert_eq!(hands.lane(VELOCITY, 5), [150, 100, 100, 150, 10]);
}

#[gpui::test]
fn a_stroke_is_one_step_and_escape_none(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[]);
    let before = hands.history();
    for ends in [false, true] {
        let places = [(2, 30), (4, 60), (7, 20)];
        let [from, over, to] = places.map(|(column, value)| hands.place(VELOCITY, column, value));
        hands.down(from, Modifiers::none());
        hands.move_to(over);
        hands.move_to(to);
        assert_eq!(hands.history(), before);
        let touch = hands.own(|own| own.touch).unwrap();
        assert_eq!((touch.column, touch.value), (7, 20));
        assert!(hands.cx.debug_bounds("step-in-hand").is_some());
        if !ends {
            let panels = hands.desk.effects.panels.clone();
            assert!(panels.update(hands.cx, |panels, cx| panels.escape(cx)));
            hands.settle();
            assert_eq!(hands.lane(VELOCITY, 16), [100; 16]);
        }
        hands.up(to);
        assert_eq!(hands.own(|own| own.touch), None);
    }
    assert_eq!(hands.lane(VELOCITY, 8), [100, 100, 30, 45, 60, 47, 33, 20]);
    assert_eq!(hands.history(), before + 1);
    hands.undo(UndoScope::Edits);
    assert_eq!(hands.lane(VELOCITY, 16), [100; 16]);
}

/// Another lane ends it, and the rest of the movement goes into none.
#[gpui::test]
fn a_stroke_keeps_the_lane_in_which_it_began(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[]);
    let [from, to] = [(0, 50), (2, 50)].map(|(column, value)| hands.place(VELOCITY, column, value));
    hands.down(from, Modifiers::none());
    hands.choose(StepLane::Pitch);
    hands.move_to(to);
    hands.up(to);
    assert_eq!(hands.lane(VELOCITY, 4), [50, 100, 100, 100]);
    assert_eq!(hands.lane(StepLane::Pitch, 4), [0; 4]);
}

#[gpui::test]
fn the_first_cell_decides_for_the_whole_wipe(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &rhythm("x.Cx-xxx"));
    let cells = FOOT + CELL * 0.5;
    let x = |column: f32| LEFT + (column + 0.5) * (RIGHT - LEFT) / 16.;
    let [first, second, last] = [0., 1., 4.].map(|column| hands.at(x(column), cells));
    hands.down(first, Modifiers::none());
    hands.move_to(last);
    hands.up(last);
    assert_eq!(hands.kinds(8), ".....xxx");
    hands.undo(UndoScope::Edits);
    hands.down(second, Modifiers::none());
    hands.move_to(last);
    hands.up(last);
    assert_eq!(hands.kinds(8), "xxxxxxxx");
    hands.undo(UndoScope::Edits);
    // A click alone.
    hands.down(second, Modifiers::none());
    hands.up(second);
    assert_eq!(hands.kinds(8), "xxCx-xxx");
}

/// The tag of a step stands clear of the grip at the end of the lane and of its name.
#[gpui::test]
fn the_tag_of_a_step_leaves_the_grip_of_the_lane_free(cx: &mut TestAppContext) {
    for steps in [1_u8, 2, 3, 8, 15] {
        let mut cx = cx.new_app();
        let mut hands = hands(&mut cx, &[(VELOCITY_STEPS, steps.into())]);
        let grip = hands.at(LEFT + f32::from(steps) * 46., BAR + 16.);
        for column in 0..16 {
            for value in [200, 150, 100] {
                let at = hands.place(VELOCITY, column, value);
                hands
                    .cx
                    .simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
                let Some(_) = hands.own(|own| own.touch) else {
                    continue; // It is the grip itself.
                };
                hands.settle();
                let tag = hands.cx.debug_bounds("step-in-hand").unwrap();
                let free = Rect::new(grip - point(px(7.), px(9.)), size(px(110.), px(18.)));
                assert!(
                    !tag.intersects(&free),
                    "{steps}, {column}, {value}: {tag:?} {free:?}"
                );
                hands.up(at);
            }
        }
    }
}

/// Where high steps are behind the grip, its name has no room there and none below the tag.
#[gpui::test]
fn the_name_of_the_grip_does_not_cover_the_tag_of_a_step(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(VELOCITY_STEPS, 8.)]);
    let [first, third] = [0, 2].map(|column| hands.place(VELOCITY, column, 200));
    hands.down(first, Modifiers::none());
    hands.move_to(third);
    hands.up(third);
    let name_of = |hands: &mut Hands| hands.cx.debug_bounds("tag-Velocity Steps");
    assert!(name_of(&mut hands).is_some());
    for value in [200, 160, 130, 110] {
        let at = hands.place(VELOCITY, 7, value);
        hands.down(at, Modifiers::none());
        let tag = hands.cx.debug_bounds("step-in-hand").unwrap();
        let name = name_of(&mut hands);
        let is_clear = name.is_none_or(|name| !name.intersects(&tag));
        assert!(is_clear, "{value}: {name:?} {tag:?}");
        hands.up(at);
    }
}

/// A lane that is shorter than the pattern repeats, and a hand draws the step that it sees.
#[gpui::test]
fn behind_its_end_a_lane_is_drawn_from_its_beginning(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(VELOCITY_STEPS, 3.)]);
    let at = hands.place(VELOCITY, 4, 60);
    hands.down(at, Modifiers::none());
    hands.up(at);
    assert_eq!(hands.lane(VELOCITY, 5), [100, 60, 100, 100, 100]);
}

/// The lanes have different lengths, and a press can come before the next news.
#[gpui::test]
fn a_lane_that_has_just_been_opened_has_its_own_steps(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(VELOCITY_STEPS, 3.)]);
    let at = hands.place(StepLane::Pitch, 4, 12);
    hands.panel.update(hands.cx, |panel, cx| {
        let place = Place {
            lane: StepLane::Pitch,
            column: 4,
        };
        panel.show(place.open(panel.open), cx);
    });
    let keys = |hands: &Hands| {
        let panel = hands.panel.clone();
        hands.cx.read(|cx| pattern::at_keys(panel.read(cx), cx))
    };
    assert_eq!(keys(&hands).unwrap().step, 4);
    hands.down(at, Modifiers::none());
    hands.up(at);
    assert_eq!(hands.lane(StepLane::Pitch, 5), [0, 0, 0, 0, 12]);
}

#[gpui::test]
fn the_bracket_runs_to_32_while_16_columns_stay(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[]);
    let width = |hands: &Hands| hands.cx.read(|cx| hands.panel.read(cx).scale(COLUMN, cx));
    let number = |hands: &Hands, id: u16| {
        let Hands { panel, cx, .. } = hands;
        cx.read(|cx| panel.read(cx).parameters.read(cx).value(id))
    };
    let steps = |hands: &Hands| number(hands, STEPS);
    let from = hands.at(RIGHT, RULER);
    hands.down(from, Modifiers::none());
    hands.move_to(from - point(px(4. * 46.), px(0.)));
    assert_eq!((steps(&hands), width(&hands)), (12., 46.));
    let to = from + point(px(16. * 46.), px(0.));
    hands.move_to(to);
    assert_eq!((steps(&hands), width(&hands)), (32., 46.));
    hands.up(to);
    for _ in 0..3 {
        (hands.cx.executor()).advance_clock(std::time::Duration::from_secs(1));
        hands.cx.update(|w, cx| w.simulate_next_frame(cx));
        hands.settle();
    }
    assert_eq!((steps(&hands), width(&hands)), (32., 23.));

    // The grips of the lane and of Swing.
    let from = hands.at(RIGHT, BAR + 16.);
    let to = from - point(px(22. * 23.), px(0.));
    hands.down(from, Modifiers::none());
    hands.move_to(to);
    hands.up(to);
    assert_eq!(number(&hands, VELOCITY_STEPS), 10.);
    let from = hands.at(LEFT + 23., (BASE + BAR) * 0.5);
    let to = from + point(px(23. * 0.2), px(0.));
    hands.down(from, Modifiers::none());
    hands.move_to(to);
    hands.up(to);
    let swing = number(&hands, SWING);
    assert!((swing - 60.).abs() < 0.5, "{swing}");
    let second = hands.own(|own| own.pass.lines[1]);
    assert!((second - swing / 50.).abs() < 0.01);
}

#[gpui::test]
fn a_lane_as_steps_stays_so_until_the_hand_comes_to_another_step(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(STEPS, 8.)]);
    let before = hands.history();
    let from = hands.at(LEFT + 8. * 46., BAR + 16.);
    for (x, y, steps) in [(0., 12., 0.), (4., 0., 0.), (-46., 12., 7.)] {
        let to = from + point(px(x), px(y));
        hands.down(from, Modifiers::none());
        hands.move_to(to);
        hands.up(to);
        let now = (hands.cx).read(|cx| {
            let params = hands.panel.read(cx).parameters.read(cx);
            params.value(VELOCITY_STEPS)
        });
        assert_eq!(now, steps, "{x}, {y}");
    }
    assert_eq!(hands.history(), before + 1);
}

#[gpui::test]
fn the_keys_add_history_only_when_the_step_changes(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &drawn(VELOCITY, &[90, 100]));
    hands.focus_pattern();
    let before = hands.history();

    hands.press("enter");
    assert!(hands.cx.debug_bounds("text-field").is_some());
    hands.cx.simulate_keystrokes("enter");
    hands.settle();
    assert_eq!(hands.history(), before);
    hands.press("right");
    hands.press("delete");
    assert_eq!(hands.history(), before);

    hands.press("up");
    assert_eq!(hands.lane(VELOCITY, 2), [90, 101]);
    assert_eq!(hands.history(), before + 1);
    hands.undo(UndoScope::Edits);
    assert_eq!(hands.lane(VELOCITY, 2), [90, 100]);
}

#[gpui::test]
fn the_keys_change_one_step_after_the_other(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[]);
    hands.focus_pattern();
    let before = hands.history();
    for name in [
        "right", "up", "up", "right", "pagedown", "left", "left", "left", "down",
    ] {
        hands.press(name);
    }
    assert!(hands.cx.debug_bounds("step-at-keys").is_some());
    assert_eq!(hands.lane(VELOCITY, 4), [99, 102, 90, 100]);
    assert_eq!(hands.history(), before + 4, "each press is one step");
    hands.press("delete");
    assert_eq!(hands.lane(VELOCITY, 4), [100, 102, 90, 100]);
    hands.undo(UndoScope::Edits);
    assert_eq!(hands.lane(VELOCITY, 4), [99, 102, 90, 100]);

    // Return takes a number, and says no to what is none.
    for name in ["right", "enter"] {
        hands.press(name);
    }
    hands.cx.simulate_keystrokes("cmd-a");
    hands.cx.simulate_input("144 %");
    hands.cx.simulate_keystrokes("enter");
    hands.settle();
    assert_eq!(hands.lane(VELOCITY, 4), [99, 144, 90, 100]);

    // The kinds go up and down as they are drawn, and Return opens their menu.
    hands.choose(StepLane::Kind);
    hands.focus_pattern();
    hands.press("up");
    assert_eq!(hands.kinds(2), "Cx");
    hands.press("down");
    hands.press("down");
    assert_eq!(hands.kinds(2), "Lx");
    hands.press("enter");
    assert_eq!(hands.kinds(2), "Lx");
    for name in ["down", "down", "enter"] {
        hands.press(name);
    }
    assert_ne!(hands.kinds(2), "Lx");
}

/// The menu of a cell, with a click of the right button.
#[gpui::test]
fn a_cell_has_a_menu_of_six_kinds(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[]);
    let at = hands.at(LEFT + 2.5 * 46., FOOT + CELL * 0.5);
    for (n, sign) in "HCxL-.".chars().enumerate() {
        hands
            .cx
            .simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        (hands.cx).simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        hands.settle();
        assert_eq!(hands.kinds(2), "xx", "the right button draws nothing");
        // The first one is lit when it opens.
        for _ in 0..n {
            hands.press("down");
        }
        hands.press("enter");
        let kinds = hands.kinds(4);
        assert_eq!(kinds, format!("xx{sign}x"));
    }
}

/// The page turns while it is open, or somebody else makes the pattern shorter.
#[gpui::test]
fn the_menu_of_a_cell_keeps_its_step(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[]);
    let at = hands.at(LEFT + 4.5 * 46., FOOT + CELL * 0.5);
    (hands.cx).simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    (hands.cx).simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    hands.settle();
    let slot = hands.slot;
    let knobs = [(STEPS, Some(3.))];
    hands.desk.rig.turn_knobs(slot, &knobs).unwrap();
    hands.settle();
    assert_eq!(hands.own(|own| own.pass.steps(StepLane::Kind)[4]), 1);
    hands.press("down");
    hands.press("enter");
    assert_eq!(hands.kinds(5), "xxxxC");
}

/// In the window of a song, where Space and Delete belong to the tracks.
#[gpui::test]
fn one_draws_a_step_with_the_keys_alone(cx: &mut TestAppContext) {
    let device = Face::Midi(MidiEffect::Arpeggiator);
    let (whole, cx) = Whole::open(cx, device, &ARPEGGIATOR, None);
    let region = whole.document.update(cx, |document, cx| {
        let region = document.project().clips().next().unwrap().id;
        document.select(None, vec![region], cx);
        region
    });
    let frame = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|w, cx| whole.shell.update(cx, |shell, cx| shell.tick(w, cx)));
        cx.run_until_parked();
    };
    frame(cx);
    let mut tabs = 0;
    while !name_in_focus(cx).starts_with("Step 1, ") {
        cx.simulate_keystrokes("tab");
        frame(cx);
        tabs += 1;
        assert!(tabs < 60, "Tab does not reach the pattern");
    }
    let steps = |cx: &VisualTestContext| {
        cx.read(|cx| {
            let session = whole.document.read(cx).session();
            let fields = session.midi_fields(whole.slot);
            let steps = (0..3).map(|n| Numbers(&fields).step(VELOCITY, n));
            (steps.collect::<Vec<_>>(), session.editor().history_len())
        })
    };
    let (_, before) = steps(cx);
    for (name, heard, changes) in [
        ("right", [100, 100, 100], 0),
        ("up", [100, 101, 100], 1),
        ("up", [100, 102, 100], 2),
        ("backspace", [100, 100, 100], 3),
        ("pagedown", [100, 90, 100], 4),
    ] {
        cx.simulate_keystrokes(name);
        frame(cx);
        assert_eq!(steps(cx), (heard.to_vec(), before + changes), "{name}");
    }
    for _ in 0..4 {
        frame(cx);
    }
    assert_eq!(name_in_focus(cx), "Step 2, Velocity, 90 %");
    cx.simulate_keystrokes("space");
    frame(cx);
    cx.read(|cx| {
        let document = whole.document.read(cx);
        assert!(document.session().transport().playing);
        assert!(
            document.project().clip(region).is_some(),
            "Delete stays here"
        );
        assert!(document.is_selected(region));
    });
    whole.close(cx);
}

/// So long one frame needs while a stroke is drawn over 32 steps that play four notes each: the
/// move of the hand, what the engine makes of the new steps, the pictures and the window. The
/// number is for the notes of a change and no limit, because the computers of the tests are not
/// as fast as each other. Run it with `--release`.
#[gpui::test]
fn the_time_of_a_frame_while_a_stroke_is_drawn(cx: &mut TestAppContext) {
    let mut own = rhythm(&"C".repeat(32));
    own.push((STEPS, 32.));
    let mut hands = hands(cx, &own);
    let first = hands.at(LEFT + 5., height_of(VELOCITY, 100));
    hands.down(first, Modifiers::none());
    let mut times = Vec::new();
    for n in 1..200_i32 {
        let (x, value) = (LEFT + 5. + (n * 23 % 730) as f32, 20 + n * 37 % 160);
        let next = hands.at(x, height_of(VELOCITY, value));
        let start = std::time::Instant::now();
        hands.move_to(next);
        times.push(start.elapsed().as_secs_f64() * 1000.);
        assert!(hands.own(|own| own.touch.is_some()));
    }
    times.sort_by(f64::total_cmp);
    println!(
        "a frame: {:.2} ms, the slowest of 199: {:.2} ms",
        times[99], times[198]
    );
}
