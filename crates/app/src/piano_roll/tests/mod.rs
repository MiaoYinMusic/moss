//! Test piano roll focus and editing.

use super::*;
use crate::ui_tests::MOUSE_COMMAND as CMD;
mod controller_lane;
mod ruler_zoom;
mod size;
mod zoom_tool;
use gpui::{
    Entity, MouseUpEvent, PinchEvent, Render, ScrollDelta, TestAppContext, VisualTestContext, div,
};
use moss_project_model::{TICKS_PER_SHOWN_TICK as T, TICKS_PER_WHOLE as BAR};
use std::cell::RefCell;
use std::rc::Rc;

const NONE: Modifiers = Modifiers {
    platform: false,
    shift: false,
    alt: false,
    control: false,
    function: false,
};
const SHIFT: Modifiers = Modifiers {
    shift: true,
    ..NONE
};

fn content() -> RollContent {
    let note = |id, start, key, velocity| RollNote {
        hold: Default::default(),
        id,
        start,
        length: 480 * T,
        key,
        velocity,
    };
    RollContent {
        id: 42,
        name: "Keys".into(),
        color: crate::widgets::theme::accent(),
        region: (2 * BAR, 4 * BAR),
        offset: 2 * BAR,
        notes: Arc::from([
            note(3, 2880 * T, 64, 100),
            note(1, 960 * T, 60, 65),
            note(2, 1920 * T, 62, 90),
        ]),
        controls: Arc::default(),
        before: BTreeMap::new(),
        bars: Bars::default(),
        locked_by: None,
    }
}

// Exercise the application's key bindings and ensure the focused view
// consumes them before they can reach the tracks area.
struct Parent(Entity<PianoRoll>);
impl Render for Parent {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .key_context("Daw")
            .child(self.0.clone())
            .on_action(|_: &crate::commands::DeleteSelection, _, _| panic!("deleted from tracks"))
            .on_action(|_: &crate::commands::ZoomIn, _, _| panic!("zoomed tracks"))
    }
}

struct Rig<'a> {
    roll: Entity<PianoRoll>,
    cx: &'a mut VisualTestContext,
    events: Rc<RefCell<Vec<RollEvent>>>,
}

impl<'a> Rig<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        cx.update(crate::commands::bind_keys);
        let roll = cx.new(PianoRoll::new);
        let events = Rc::new(RefCell::new(Vec::new()));
        let queue = events.clone();
        cx.update(|cx| {
            cx.subscribe(&roll, move |_, e: &RollEvent, _| {
                queue.borrow_mut().push(e.clone())
            })
            .detach()
        });
        let (_, cx) = cx.add_window_view(|_, _| Parent(roll.clone()));
        cx.simulate_resize(size(px(1040.0), px(320.0)));
        let mut s = Self { roll, cx, events };
        s.set(Some(content()));
        s
    }

    fn set(&mut self, c: Option<RollContent>) {
        self.roll.update(self.cx, |r, cx| r.set_content(c, cx));
        self.cx.run_until_parked();
    }

    fn read<T>(&self, f: impl FnOnce(&PianoRoll) -> T) -> T {
        self.cx.read(|cx| f(self.roll.read(cx)))
    }

    fn view(&self) -> Viewport {
        self.read(|r| r.viewport)
    }

    fn at(&self, t: Ticks, k: u8) -> Pt {
        self.read(|r| {
            point(
                r.x((t + r.offset()) as f64),
                r.y(k) + px(r.viewport.track_height() / 2.0),
            )
        })
    }

    fn selected(&self) -> Vec<u128> {
        self.read(|r| r.selection().to_vec())
    }

    fn take(&self) -> Vec<RollEvent> {
        std::mem::take(&mut *self.events.borrow_mut())
    }

    fn edits(&self) -> Vec<RollEvent> {
        self.take()
            .into_iter()
            .filter(|e| {
                !matches!(
                    e,
                    RollEvent::PreviewOn { .. } | RollEvent::PreviewOff { .. }
                )
            })
            .collect()
    }

    fn widget(&mut self, id: &'static str) {
        let p = self
            .cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
            .center();
        self.cx.simulate_click(p, NONE);
    }

    fn key(&mut self, s: &'static str) {
        self.cx.simulate_event(KeyDownEvent {
            keystroke: crate::commands::pressed_keystroke(s),
            is_held: false,
            prefer_character_input: false,
        });
    }

    fn drag(&mut self, a: Pt, b: Pt, m: Modifiers) {
        // These drags press Control for the grid after the button goes down.
        let pressed = Modifiers {
            control: false,
            ..m
        };
        self.drag_with(a, b, pressed, m);
    }

    fn drag_with(&mut self, a: Pt, b: Pt, pressed: Modifiers, m: Modifiers) {
        self.cx.simulate_mouse_down(a, MouseButton::Left, pressed);
        self.cx.simulate_mouse_move(b, MouseButton::Left, m);
        self.cx.simulate_mouse_up(b, MouseButton::Left, m);
    }

    fn double(&mut self, position: Pt) {
        self.cx.simulate_click(position, NONE);
        self.cx.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            modifiers: NONE,
            click_count: 2,
            first_mouse: false,
        });
        self.cx.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            modifiers: NONE,
            click_count: 2,
        });
    }
}

#[test]
#[cfg(target_os = "macos")]
fn the_pointer_tip_names_the_mac_key() {
    assert_eq!(paint::pointer_tip(), "Pointer tool. ⌘ gives the Pencil");
}

#[test]
#[cfg(not(target_os = "macos"))]
fn the_pointer_tip_names_ctrl() {
    assert_eq!(paint::pointer_tip(), "Pointer tool. Ctrl gives the Pencil");
}

#[gpui::test]
fn keyboard_glissando_and_escape_pair_every_preview(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let x = r.read(|v| v.areas.keys.right() - px(10.0));
    let a = point(x, r.at(0, 60).y);
    let b = point(x, r.at(0, 61).y);
    r.cx.simulate_mouse_down(a, MouseButton::Left, NONE);
    r.cx.simulate_mouse_move(b, MouseButton::Left, NONE);
    r.key("escape");
    r.cx.simulate_mouse_up(b, MouseButton::Left, NONE);
    assert_eq!(
        r.take(),
        [
            RollEvent::PreviewOn {
                keyboard: true,
                key: 60,
                velocity: 96
            },
            RollEvent::PreviewOff { key: 60 },
            RollEvent::PreviewOn {
                keyboard: true,
                key: 61,
                velocity: 96
            },
            RollEvent::PreviewOff { key: 61 },
        ]
    );
    assert_eq!(super::key_name(60), "C3");
    assert_eq!(super::key_name(0), "C-2");
}

#[gpui::test]
fn pencil_remembers_the_last_note_and_double_click_is_safe(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.double(r.at(1200 * T, 60));
    assert_eq!(r.selected(), [1]);
    assert!(r.edits().is_empty());
    let a = r.at(2430 * T, 61);
    r.cx.simulate_click(a, CMD);
    assert_eq!(
        r.edits(),
        [RollEvent::Add {
            start: 2400 * T,
            length: 480 * T,
            key: 61,
            velocity: 65
        }]
    );
    r.drag_with(a, r.at(3120 * T, 61), CMD, CMD);
    assert_eq!(
        r.edits(),
        [RollEvent::Add {
            start: 2400 * T,
            length: 720 * T,
            key: 61,
            velocity: 65
        }]
    );
    r.double(r.at(4800 * T, 63));
    assert_eq!(
        r.edits(),
        [RollEvent::Add {
            start: 4800 * T,
            length: 720 * T,
            key: 63,
            velocity: 65
        }]
    );
    r.cx.simulate_mouse_down(a, MouseButton::Left, CMD);
    r.key("escape");
    r.cx.simulate_mouse_up(a, MouseButton::Left, NONE);
    assert!(r.edits().is_empty());
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_toggles_a_note_without_changing_other_notes(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    let a = r.at(1200 * T, 60);
    let b = r.at(2100 * T, 62);
    r.cx.simulate_click(a, NONE);
    r.cx.simulate_click(b, Modifiers::control());
    assert_eq!(r.selected(), [1, 2]);
    r.cx.simulate_click(b, Modifiers::control());
    assert_eq!(r.selected(), [1]);
    assert!(r.edits().is_empty());
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_shows_the_pencil_beside_a_note_and_the_pointer_over_it(cx: &mut TestAppContext) {
    use crate::ui_tests::zoom::cursor_style;

    let r = Rig::new(cx);
    let note = r.at(1200 * T, 60);
    let empty = r.at(2430 * T, 61);
    r.cx.simulate_click(note, NONE);
    r.cx.simulate_mouse_move(empty, None, NONE);
    assert_ne!(cursor_style(r.cx), "Crosshair");
    r.cx.simulate_modifiers_change(Modifiers::control());
    r.cx.update(|window, cx| window.simulate_next_frame(cx));
    r.cx.run_until_parked();
    assert_eq!(cursor_style(r.cx), "Crosshair");
    r.cx.simulate_mouse_move(note, None, Modifiers::control());
    assert_eq!(cursor_style(r.cx), "OpenHand");
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_draws_a_note_on_the_grid_until_released_and_pressed_again(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    let from = r.at(2468 * T, 61);
    let to = r.at(3191 * T, 61);
    let control = Modifiers::control();
    let snap = |p: Pt, m| r.read(|v| v.snap(v.tick(p.x), m) - v.offset());
    let start = snap(from, NONE);
    let end = snap(to, NONE);
    let fine_end = snap(to, control);
    assert_ne!(snap(from, control), start);
    assert_ne!(fine_end, end);
    for (lets_go, end) in [(false, end), (true, fine_end)] {
        r.cx.simulate_mouse_down(from, MouseButton::Left, control);
        if lets_go {
            r.cx.simulate_modifiers_change(NONE);
            r.cx.simulate_modifiers_change(control);
        }
        r.cx.simulate_mouse_move(to, MouseButton::Left, control);
        r.cx.simulate_mouse_up(to, MouseButton::Left, control);
        let edits = r.edits();
        let [
            RollEvent::Add {
                start: actual,
                length,
                ..
            },
        ] = edits[..]
        else {
            panic!("{edits:?}");
        };
        assert_eq!((actual, actual + length), (start, end));
    }
}

/// Ctrl has added the note to the selection. Until it goes down again, it does not mean finer steps.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn a_note_that_ctrl_adds_goes_to_the_grid_with_the_others(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    let other = r.at(2160 * T, 62);
    let control = Modifiers::control();
    // The middle, the start and the end of the note.
    for tick in [1200 * T, 970 * T, 1430 * T] {
        let [from, to] = [tick, tick + 330 * T].map(|tick| r.at(tick, 60));
        let mut dragged = |pressed: Modifiers, then: &[Modifiers]| {
            r.cx.simulate_click(other, NONE);
            r.cx.simulate_mouse_down(from, MouseButton::Left, pressed);
            for &keys in then {
                r.cx.simulate_modifiers_change(keys);
            }
            let now = then.last().copied().unwrap_or(pressed);
            r.cx.simulate_mouse_move(to, MouseButton::Left, now);
            r.cx.simulate_mouse_up(to, MouseButton::Left, now);
            let edits = r.edits();
            let [RollEvent::Move { ids, ticks, .. } | RollEvent::Resize { ids, ticks, .. }] =
                &edits[..]
            else {
                panic!("{edits:?}");
            };
            assert_eq!(ids[..], [1, 2]);
            *ticks
        };
        let plain = dragged(SHIFT, &[NONE]);
        let fine = dragged(SHIFT, &[control]);
        assert_ne!(fine, plain);
        assert_eq!(dragged(control, &[]), plain);
        assert_eq!(dragged(control, &[NONE, control]), fine);
    }
}

/// The Audio Editor has the same ruler.
#[gpui::test]
fn the_ruler_shows_the_groups_of_six_eight_apart_from_bars_and_beats(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut bars = Bars::default();
    bars.set(0, moss_project_model::TimeSignature::new(6, 8));
    r.set(Some(RollContent {
        id: 43,
        bars,
        ..content()
    }));
    let (ruler, xs) = r.read(|r| {
        // The view begins with the region, in the third bar.
        let bar = r.content.as_ref().unwrap().bars.get(3).start;
        let xs = [0, 1, 2, 3, 4, 5].map(|eighth| r.x((bar + eighth * 480 * T) as f64));
        (r.areas.ruler, xs)
    });
    let heights = r.cx.update(|window, _| {
        let quads = window.painted_quads();
        xs.map(|x| {
            let lines = quads.iter().filter_map(|quad| {
                let at = quad.bounds.map(|v| px(v.0 / window.scale_factor()));
                let is_line = at.size.width == px(1.) && at.bottom() == ruler.bottom();
                (is_line && (at.left() - x).abs() < px(1.)).then_some(at.size.height)
            });
            lines.collect::<Vec<_>>()
        })
    });
    let due = [16., 6., 6., 10., 6., 6.].map(|height| vec![px(height)]);
    assert_eq!(heights, due);
}

/// Nobody can choose another division there than sixteenths, which fit.
#[gpui::test]
fn a_new_note_is_a_sixteenth_in_six_eight_and_begins_on_a_line(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut bars = Bars::default();
    bars.set(0, moss_project_model::TimeSignature::new(6, 8));
    r.set(Some(RollContent {
        id: 43,
        bars,
        ..content()
    }));
    // An eighth has 5 pixels, so only the groups and the bars have lines.
    r.roll.update(r.cx, |r, cx| {
        let extent = r.extent();
        let factor = r.viewport.ticks_per_px() / (96 * T) as f64;
        r.viewport.zoom_at(0., factor, extent);
        cx.notify();
    });
    r.cx.run_until_parked();
    // In the middle of the fourth bar.
    r.cx.simulate_click(r.at(2600 * T, 61), CMD);
    let [RollEvent::Add { start, length, .. }] = r.edits()[..] else {
        panic!("no new note")
    };
    assert_eq!((start, length), (2400 * T, 240 * T));
}

#[gpui::test]
fn a_slip_of_the_pencil_draws_a_whole_note(cx: &mut TestAppContext) {
    const FREE: Modifiers = Modifiers {
        control: true,
        shift: true,
        ..CMD
    };
    let mut r = Rig::new(cx);
    r.roll.update(r.cx, |r, _| r.last_length = 480 * T);
    let slip = |x, y| point(px(x), px(y));
    for (what, tick, slip, m) in [
        ("down", 2430, slip(0., 5.), CMD),
        ("up", 2430, slip(0., -5.), CMD),
        ("left", 2430, slip(-4., 0.), CMD),
        ("far left", 2430, slip(-20., 0.), CMD),
        // To the next line of the grid, where the note begins.
        ("right, up to a line", 2385, slip(4., 0.), CMD),
        // Without the grid, each pixel is a length.
        ("down and a little right", 2430, slip(2., 5.), FREE),
    ] {
        let at = r.at(tick * T, 61);
        let pressed = Modifiers {
            shift: m.shift,
            ..CMD
        };
        r.drag_with(at, at + slip, pressed, m);
        r.cx.simulate_click(at, CMD);
        let lengths: Vec<_> = (r.edits().into_iter())
            .map(|event| match event {
                RollEvent::Add { length, .. } => length / T,
                other => panic!("{what}: {other:?}"),
            })
            .collect();
        assert_eq!(lengths, [480, 480], "{what}, and a click after it");
    }
    // A way to the right is a length, and coming back takes it away again.
    let (a, b) = (r.at(2430 * T, 61), r.at(3120 * T, 61));
    for (to, length) in [(b, 720), (a, 480)] {
        r.roll.update(r.cx, |r, _| r.last_length = 480 * T);
        r.cx.simulate_mouse_down(a, MouseButton::Left, CMD);
        for at in [b, to] {
            r.cx.simulate_mouse_move(at, MouseButton::Left, CMD);
        }
        r.cx.simulate_mouse_up(to, MouseButton::Left, CMD);
        let edits = r.edits();
        let is_right = matches!(edits[..], [RollEvent::Add { length: l, .. }] if l == length * T);
        assert!(is_right, "{length}: {edits:?}");
    }
}

#[gpui::test]
fn a_note_off_the_grid_keeps_its_time_on_another_key(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut c = content();
    c.notes = Arc::from([RollNote {
        hold: Default::default(),
        id: 9,
        start: 1000 * T,
        length: 500 * T,
        key: 60,
        velocity: 90,
    }]);
    r.set(Some(c));
    let from = r.at(1200 * T, 60);
    let up = r.at(1200 * T, 62);
    for aside in [0., 1., -3.] {
        r.drag(from, up + point(px(aside), px(0.)), NONE);
        let moved = RollEvent::Move {
            ids: vec![9],
            ticks: 0,
            keys: 2,
        };
        assert_eq!(r.edits(), [moved], "{aside} pixels aside");
    }
    // Both edges lie off the grid.
    for edge in [1010, 1490] {
        let from = r.at(edge * T, 60);
        r.drag(from, from + point(px(1.), px(5.)), NONE);
        assert_eq!(r.edits(), [], "the edge at {edge}");
    }
    // A drag aside goes to the grid.
    r.drag(from, from + point(px(5.), px(0.)), NONE);
    let edits = r.edits();
    let [RollEvent::Move { ticks, keys: 0, .. }] = edits[..] else {
        panic!("{edits:?}");
    };
    assert_ne!(ticks, 0);
    assert_eq!((1000 * T + ticks) % (60 * T), 0);
}

/// No line pulls at it then, so the last pixels count as much as the first.
#[gpui::test]
fn without_a_grid_a_note_can_go_a_little_aside(cx: &mut TestAppContext) {
    const FREE: Modifiers = Modifiers {
        control: true,
        shift: true,
        ..NONE
    };
    let mut r = Rig::new(cx);
    let mut c = content();
    c.notes = Arc::from([RollNote {
        hold: Default::default(),
        id: 9,
        start: 1000 * T + 3,
        length: 500 * T,
        key: 60,
        velocity: 90,
    }]);
    r.set(Some(c));
    let from = r.at(1200 * T, 60);
    let per_px = r.roll.read_with(r.cx, |r, _| r.viewport.ticks_per_px());
    for (first, aside) in [(10., 1.), (10., 2.), (-10., 3.), (10., 0.), (3., 3.)] {
        r.cx.simulate_mouse_down(from, MouseButton::Left, NONE);
        for x in [first, aside] {
            let at = from + point(px(x), px(0.));
            r.cx.simulate_mouse_move(at, MouseButton::Left, FREE);
        }
        let to = from + point(px(aside), px(0.));
        r.cx.simulate_mouse_up(to, MouseButton::Left, FREE);
        let edits = r.edits();
        // Three pixels are a slip as long as it was never further.
        if aside == 0. || first == aside {
            assert_eq!(edits, [], "{first} pixels, and back to {aside}");
            continue;
        }
        let [RollEvent::Move { ticks, keys: 0, .. }] = edits[..] else {
            panic!("{first} pixels, and back to {aside}: {edits:?}");
        };
        let wanted = f64::from(aside) * per_px;
        assert!(
            (ticks as f64 - wanted).abs() <= T as f64,
            "{aside}: {ticks}"
        );
    }
}

/// Songs from earlier versions have some. Another one like it would be heard as a click.
#[gpui::test]
fn a_note_too_short_to_see_is_no_model_for_the_pencil(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut c = content();
    c.notes = Arc::from([RollNote {
        hold: Default::default(),
        id: 9,
        start: 960 * T,
        length: 1,
        key: 60,
        velocity: 90,
    }]);
    r.set(Some(c));
    r.roll.update(r.cx, |r, _| r.last_length = 480 * T);
    // It is one pixel wide.
    let short = r.at(960 * T, 60) + point(px(0.5), px(0.));
    let up = short + (r.at(960 * T, 62) - r.at(960 * T, 60));
    let place = r.at(2430 * T, 61);
    let strip = r.roll.read_with(r.cx, |r, _| r.areas.strip);
    for what in ["click", "move", "velocity"] {
        match what {
            "click" => r.cx.simulate_click(short, NONE),
            "move" => r.drag(short, up, NONE),
            _ => r.cx.simulate_click(point(short.x, strip.center().y), NONE),
        }
        assert_eq!(r.edits().len(), usize::from(what != "click"), "{what}");
        r.cx.simulate_click(place, CMD);
        let edits = r.edits();
        let is_whole = matches!(edits[..], [RollEvent::Add { length, .. }] if length == 480 * T);
        assert!(is_whole, "{what}: {edits:?}");
    }
}

#[gpui::test]
fn selection_band_shift_click_and_navigation_follow_time(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let a = r.at(1200 * T, 60);
    let b = r.at(2100 * T, 62);
    r.cx.simulate_click(a, NONE);
    r.cx.simulate_click(b, SHIFT);
    assert_eq!(r.selected(), [1, 2]);
    r.cx.simulate_click(a, SHIFT);
    assert_eq!(r.selected(), [2]);
    r.key("right");
    assert_eq!(r.selected(), [3]);
    r.key("left");
    assert_eq!(r.selected(), [2]);
    r.drag(r.at(2600 * T, 63), r.at(720 * T, 59), NONE);
    assert_eq!(r.selected(), [1, 2]);
    r.key("cmd-a");
    assert_eq!(r.selected(), [1, 2, 3]);
    r.key("backspace");
    assert_eq!(r.edits(), [RollEvent::Delete { ids: vec![1, 2, 3] }]);
    r.cx.simulate_click(r.at(4100 * T, 61), NONE);
    assert!(r.selected().is_empty());
}

#[gpui::test]
fn the_number_of_selected_notes_stays_in_a_narrow_window(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    r.cx.simulate_click(r.at(1200 * T, 60), NONE);
    let wide = r.cx.debug_bounds("roll-chosen").unwrap().size.width;
    r.cx.simulate_resize(size(px(400.0), px(320.0)));
    let narrow = r.cx.debug_bounds("roll-chosen").unwrap().size.width;
    assert_eq!(narrow, wide);
}

#[gpui::test]
fn move_copy_and_resize_apply_one_delta_to_the_chord(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let a = r.at(1200 * T, 60);
    r.cx.simulate_click(a, NONE);
    assert_eq!(
        r.take(),
        [
            RollEvent::PreviewOn {
                keyboard: false,
                key: 60,
                velocity: 65
            },
            RollEvent::PreviewOff { key: 60 }
        ]
    );
    r.key("cmd-a");
    let ids = vec![1, 2, 3];
    let b = r.at(1700 * T, 62);
    r.cx.simulate_mouse_down(a, MouseButton::Left, NONE);
    r.cx.simulate_mouse_move(b, MouseButton::Left, NONE);
    assert_eq!(
        r.take(),
        [
            RollEvent::PreviewOn {
                keyboard: false,
                key: 60,
                velocity: 65
            },
            RollEvent::PreviewOff { key: 60 },
            RollEvent::PreviewOn {
                keyboard: false,
                key: 62,
                velocity: 65
            }
        ]
    );
    r.cx.simulate_mouse_up(b, MouseButton::Left, NONE);
    assert_eq!(
        r.take(),
        [
            RollEvent::PreviewOff { key: 62 },
            RollEvent::Move {
                ids: ids.clone(),
                ticks: 480 * T,
                keys: 2
            }
        ]
    );
    r.drag(a, r.at(700 * T, 59), Modifiers::alt());
    assert_eq!(
        r.edits(),
        [RollEvent::Copy {
            ids: ids.clone(),
            ticks: -480 * T,
            keys: -1
        }]
    );
    r.drag(r.at(970 * T, 60), r.at(730 * T, 60), NONE);
    r.drag(r.at(1430 * T, 60), r.at(1910 * T, 60), NONE);
    assert_eq!(
        r.edits(),
        [
            RollEvent::Resize {
                ids: ids.clone(),
                left: true,
                ticks: -240 * T
            },
            RollEvent::Resize {
                ids,
                left: false,
                ticks: 480 * T
            }
        ]
    );
}

#[gpui::test]
fn axis_lock_and_fine_snap_work_during_a_drag(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let a = r.at(1200 * T, 60);
    r.drag(a, r.at(1920 * T, 61), SHIFT);
    r.drag(a, r.at(1360 * T, 63), SHIFT);
    r.drag(
        a,
        r.at(1328 * T, 60),
        Modifiers {
            control: true,
            ..NONE
        },
    );
    r.drag(
        a,
        r.at(1473 * T, 60),
        Modifiers {
            control: true,
            ..SHIFT
        },
    );
    let movement = |ticks, keys| RollEvent::Move {
        ids: vec![1],
        ticks,
        keys,
    };
    assert_eq!(
        r.edits(),
        [
            movement(720 * T, 0),
            movement(0, 3),
            movement(120 * T, 0),
            movement(273 * T, 0)
        ]
    );
}

#[gpui::test]
fn escape_and_lock_change_cancel_the_edit(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let a = r.at(1200 * T, 60);
    let b = r.at(2190 * T, 62);
    for lock in [false, true] {
        r.cx.simulate_mouse_down(a, MouseButton::Left, NONE);
        r.cx.simulate_mouse_move(b, MouseButton::Left, NONE);
        if lock {
            r.set(Some(RollContent {
                locked_by: Some("Lin".into()),
                ..content()
            }));
        } else {
            r.key("escape");
        }
        r.cx.simulate_mouse_up(b, MouseButton::Left, NONE);
        assert_eq!(r.take().last(), Some(&RollEvent::PreviewOff { key: 62 }));
        assert!(r.selected().is_empty());
    }
    r.drag(a, b, NONE);
    r.drag(r.at(970 * T, 60), b, NONE);
    r.cx.simulate_click(r.at(2600 * T, 62), CMD);
    r.double(r.at(2600 * T, 62));
    r.key("cmd-a");
    for k in ["backspace", "delete", "q", "alt-up", "alt-right"] {
        r.key(k);
    }
    assert!(r.edits().is_empty());
    r.set(None);
    assert!(r.selected().is_empty());
    r.cx.simulate_click(a, CMD);
    assert!(r.take().is_empty());
}

#[gpui::test]
fn lower_ruler_seeks_in_project_time_once_and_respects_snap_menu(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let ruler = r.read(|v| v.areas.ruler);
    let a = point(r.at(1040 * T, 60).x, ruler.bottom() - px(6.0));
    let b = point(r.at(2740 * T, 60).x, a.y);
    r.cx.simulate_click(point(a.x, ruler.top() + px(5.0)), NONE);
    assert!(r.take().is_empty());
    r.cx.simulate_click(a, NONE);
    assert_eq!(r.take(), [RollEvent::GoTo(2 * BAR + 960 * T)]);
    r.cx.simulate_mouse_down(a, MouseButton::Left, NONE);
    r.cx.simulate_mouse_move(b, MouseButton::Left, NONE);
    assert!(r.take().is_empty());
    r.cx.simulate_mouse_up(b, MouseButton::Left, NONE);
    assert_eq!(r.take(), [RollEvent::GoTo(2 * BAR + 2640 * T)]);
    r.widget("roll-snap");
    r.cx.simulate_click(b, NONE);
    assert_eq!(r.take(), [RollEvent::GoTo(2 * BAR + 2740 * T)]);
    for (selector, at) in [
        ("roll-Bar", BAR),
        ("roll-Beat", 2880 * T),
        ("roll-Division", 2640 * T),
        ("roll-Smart", 2640 * T),
    ] {
        r.widget("roll-menu");
        r.widget(selector);
        r.cx.simulate_click(b, NONE);
        assert_eq!(r.take(), [RollEvent::GoTo(2 * BAR + at)], "{selector}");
    }
    r.key("cmd-g");
    r.cx.simulate_click(b, NONE);
    assert_eq!(r.take(), [RollEvent::GoTo(2 * BAR + 2740 * T)]);
}

#[gpui::test]
fn velocity_interpolates_over_skipped_notes_and_cancels(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let area = r.read(|v| v.areas.strip);
    let a = point(r.at(960 * T, 60).x, area.bottom() - px(10.0));
    let b = point(r.at(2880 * T, 60).x, area.bottom() - px(50.0));
    r.drag(a, b, NONE);
    assert_eq!(
        r.take(),
        [RollEvent::SetVelocity {
            values: vec![(1, 21), (2, 64), (3, 106)]
        }]
    );
    r.drag(a, point(a.x, area.bottom() + px(10.0)), NONE);
    assert_eq!(
        r.take(),
        [RollEvent::SetVelocity {
            values: vec![(1, 1)]
        }]
    );
    r.cx.simulate_mouse_down(b, MouseButton::Left, NONE);
    r.cx.simulate_mouse_move(a, MouseButton::Left, NONE);
    r.key("escape");
    r.cx.simulate_mouse_up(a, MouseButton::Left, NONE);
    assert!(r.take().is_empty());
    let height = r.read(|v| v.areas.lanes.size.height);
    r.widget("roll-velocity");
    assert_eq!(r.read(|v| v.areas.lanes.size.height), height + px(60.0));
    r.widget("roll-velocity");
    assert_eq!(r.read(|v| v.areas.lanes.size.height), height);
    r.set(Some(RollContent {
        locked_by: Some("Lin".into()),
        ..content()
    }));
    r.drag(a, b, NONE);
    assert!(r.take().is_empty());
}

#[gpui::test]
fn edit_keys_target_the_roll_and_use_its_grid(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.simulate_click(r.at(1200 * T, 60), NONE);
    for key in [
        "alt-left",
        "alt-right",
        "q",
        "alt-down",
        "alt-up",
        "alt-shift-up",
        "alt-shift-down",
        "delete",
    ] {
        r.key(key);
    }
    let transpose = |semitones| RollEvent::Transpose {
        ids: vec![1],
        semitones,
    };
    assert_eq!(
        r.edits(),
        [
            RollEvent::Move {
                ids: vec![1],
                ticks: -240 * T,
                keys: 0
            },
            RollEvent::Move {
                ids: vec![1],
                ticks: 240 * T,
                keys: 0
            },
            RollEvent::Quantize {
                options: Default::default(),
                ids: vec![1],
                grid: 240 * T
            },
            transpose(-1),
            transpose(1),
            transpose(12),
            transpose(-12),
            RollEvent::Delete { ids: vec![1] },
        ]
    );
    r.widget("roll-menu");
    r.widget("roll-Beat");
    r.key("q");
    r.key("p");
    r.key("e");
    r.widget("roll-close");
    assert_eq!(
        r.take(),
        [
            RollEvent::Quantize {
                options: Default::default(),
                ids: vec![1],
                grid: 960 * T
            },
            RollEvent::Close
        ]
    );
}

#[gpui::test]
fn edit_keys_reach_the_focused_roll(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    r.cx.simulate_click(r.at(1200 * T, 60), NONE);
    r.take();
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    assert_eq!(r.selected(), [1, 2, 3]);
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-c cmd-x cmd-v cmd-r"));
    let edits = r.edits();
    let [
        RollEvent::Cut { ids: cut },
        RollEvent::Paste { notes },
        RollEvent::Repeat {
            ids: repeated,
            grid,
        },
    ] = &edits[..]
    else {
        panic!("{edits:?}")
    };
    assert_eq!(cut, &[1, 2, 3]);
    assert_eq!(repeated, &[1, 2, 3]);
    assert_eq!(*grid, 240 * T);
    assert_eq!(notes.len(), 3);
    assert_eq!(
        notes[0],
        NewNote {
            start: 0,
            length: 480 * T,
            key: 60,
            velocity: 65,
            hold: Default::default(),
        }
    );
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn altgr_and_the_desktop_modifier_do_not_edit_notes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.simulate_click(r.at(1200 * T, 60), NONE);
    r.take();
    r.cx.simulate_keystrokes("ctrl-alt-m ctrl-alt-a ctrl-alt-x ctrl-alt-r ctrl-alt-shift-a");
    r.cx.simulate_keystrokes("super-a super-x super-r super-j super-alt-up super-right");
    assert_eq!(r.selected(), [1]);
    assert!(r.edits().is_empty());
    r.key("cmd-a");
    assert_eq!(r.selected(), [1, 2, 3]);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_wheel_zooms_the_piano_roll(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    let position = r.read(|v| v.areas.lanes.center());
    let before = r.view().ticks_per_px();
    r.cx.simulate_event(ScrollEvent {
        position,
        modifiers: Modifiers::control(),
        delta: ScrollDelta::Lines(point(0., 3.)),
        touch_phase: TouchPhase::Started,
        ..Default::default()
    });
    assert!(r.view().ticks_per_px() < before);
}

#[gpui::test]
fn scrolling_zoom_and_refitting_a_different_region(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let a = r.at(1200 * T, 60);
    r.cx.simulate_click(a, NONE);
    let view = |r: &Rig| r.read(|v| v.viewport);
    let before = view(&r);
    for (closer, back) in [
        ("cmd-right", "cmd-left"),
        ("cmd-=", "cmd--"),
        ("cmd-+", "cmd--"),
    ] {
        r.key(closer);
        assert!(view(&r).ticks_per_px() < before.ticks_per_px(), "{closer}");
        r.key(back);
        assert!((view(&r).ticks_per_px() - before.ticks_per_px()).abs() < 0.001);
    }
    r.key("cmd-down");
    assert!(view(&r).track_height() > before.track_height());
    r.key("cmd-up");
    assert!((view(&r).track_height() - before.track_height()).abs() < 0.001);
    assert!((view(&r).ticks_per_px() - before.ticks_per_px()).abs() < 0.001);
    let p = r.read(|v| v.areas.lanes.center());
    let scroll = |modifiers| ScrollEvent {
        position: p,
        delta: ScrollDelta::Pixels(point(px(-25.0), px(30.0))),
        modifiers,
        touch_phase: TouchPhase::Started,
        ..Default::default()
    };
    r.cx.simulate_event(scroll(NONE));
    assert!((r.at(1200 * T, 60) - a - point(px(-25.0), px(30.0))).magnitude() < 0.01);
    let anchor = r.read(|v| v.tick(p.x));
    r.cx.simulate_event(scroll(Modifiers {
        control: true,
        alt: true,
        ..NONE
    }));
    let zoomed = view(&r);
    assert!(zoomed.ticks_per_px() < before.ticks_per_px());
    r.cx.simulate_event(PinchEvent {
        position: p,
        delta: 0.2,
        modifiers: NONE,
        phase: TouchPhase::Started,
    });
    assert!(view(&r).ticks_per_px() < zoomed.ticks_per_px());
    assert!((r.read(|v| v.tick(p.x)) - anchor).abs() < 0.01);
    let retained = view(&r);
    r.set(Some(content()));
    assert_eq!(r.selected(), [1]);
    assert_eq!(view(&r), retained);
    let mut c = content();
    c.name = "Renamed".into();
    r.set(Some(c.clone()));
    assert_eq!(r.selected(), [1]);
    assert_eq!(view(&r), retained);
    c.id = 43;
    c.region = (20 * BAR, 21 * BAR);
    c.offset = 20 * BAR;
    for n in Arc::make_mut(&mut c.notes) {
        n.key += 40;
    }
    r.set(Some(c));
    assert!(r.selected().is_empty());
    let area = r.read(|v| v.areas.lanes);
    assert!(area.contains(&r.at(0, 100)));
    assert!(area.contains(&r.at(BAR, 104)));
    assert!(r.at(BAR, 104).x > area.right() - px(30.0));
}

#[gpui::test]
fn source_offset_is_independent_of_the_left_border(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut c = content();
    c.offset -= 113 * T;
    r.set(Some(c));
    r.cx.simulate_click(r.at(2500 * T, 61), CMD);
    assert_eq!(
        r.edits(),
        [RollEvent::Add {
            start: 2513 * T,
            length: 240 * T,
            key: 61,
            velocity: 96
        }]
    );
    r.roll.update(r.cx, |v, cx| v.select([2, 2, 3, 99], cx));
    assert_eq!(r.selected(), [2, 3]);
    let mut c = content();
    c.offset -= 113 * T;
    c.notes = c.notes[..2].into();
    r.set(Some(c));
    assert_eq!(r.selected(), [3]);
}

#[test]
fn index_keeps_sustains_and_skips_invisible_notes() {
    let mut notes: Vec<_> = (0..20000)
        .map(|i| RollNote {
            hold: Default::default(),
            id: i as u128,
            key: 60,
            velocity: 80,
            start: i * 240 * T,
            length: 120 * T,
        })
        .collect();
    notes[1000].length = 1000 * T;
    notes.reverse();
    let index = Notes::new(&notes);
    let ids = |from, to| {
        index
            .between(from as f64, to as f64)
            .map(|n| n.note.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(1002 * 240 * T, 1004 * 240 * T), [1000, 1002, 1003]);
    assert_eq!(ids(19000 * 240 * T + 120 * T, 19002 * 240 * T), [19001]);
}

/// A display without Retina has one pixel for each point, so a thinner line can fall between two.
#[gpui::test]
fn each_white_key_has_its_edge_on_every_display(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    for (scale, height) in [1., 1.25, 1.5, 2.]
        .into_iter()
        .flat_map(|scale| [5.3, 9.5, 16.].map(|height| (scale, height)))
    {
        let window = r.cx.window_handle();
        r.cx.simulate_window_scale_factor_change(window, scale);
        r.roll.update(r.cx, |v, cx| {
            let factor = height / v.viewport.track_height();
            let extent = v.extent();
            v.viewport
                .zoom_rows_at(150., factor, extent, v.key_heights());
            cx.notify();
        });
        for step in 0..24 {
            let (lanes, keys) = r.read(|v| (v.areas.lanes, v.areas.keys));
            r.cx.simulate_event(ScrollEvent {
                position: lanes.center(),
                delta: ScrollDelta::Pixels(point(px(0.), px(0.37))),
                ..Default::default()
            });
            // One of the keys is lit.
            let over = point(keys.left() + px(5.), keys.center().y);
            r.cx.simulate_mouse_move(over, None, NONE);
            r.cx.run_until_parked();
            let edges: Vec<_> = r.read(|v| {
                let h = px(v.viewport.track_height());
                let whites = (1..=127).filter(|&key| !black(key));
                let edges = whites.map(|key| {
                    let behind_black = if black(key - 1) { h / 2. } else { px(0.) };
                    (key, v.y(key) + h + behind_black)
                });
                let shown = keys.top() + px(2.)..keys.bottom() - px(2.);
                edges.filter(|(_, y)| shown.contains(y)).collect()
            });
            assert!(edges.len() > 5, "{edges:?}");
            let lines: Vec<_> = r.cx.update(|window, _| {
                let quads = window.painted_quads().into_iter();
                let of_edges = Some(crate::widgets::theme::text_dim());
                let lines = quads.filter(|q| q.background.as_solid() == of_edges);
                let lines = lines.map(|q| q.bounds.map(|v| px(v.0 / scale)));
                let lines = lines.filter(|b| b.size.width == keys.size.width);
                lines.filter(|b| b.size.height > px(0.)).collect()
            });
            for (key, y) in edges {
                let is_there = lines
                    .iter()
                    .any(|line| (line.bottom() - y).abs() <= px(0.51));
                let name = key_name(key);
                assert!(is_there, "{name} at {scale}, {height} high, step {step}");
            }
        }
    }
}

#[gpui::test]
fn each_note_is_there_on_every_display_however_small_it_is(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.simulate_resize(size(px(1040.0), px(274.0)));
    r.cx.run_until_parked();
    let velocity = 101;
    let notes = (0..100).map(|i| RollNote {
        hold: Default::default(),
        id: 1 + i as u128,
        // So that they begin everywhere between two pixels.
        start: i * 337 * BAR / 100,
        length: 240 * T,
        key: 20 + i as u8,
        velocity,
    });
    r.set(Some(RollContent {
        region: (0, 400 * BAR),
        offset: 0,
        notes: notes.collect(),
        ..content()
    }));
    for scale in [1., 1.25, 1.5, 2.] {
        let window = r.cx.window_handle();
        r.cx.simulate_window_scale_factor_change(window, scale);
        r.cx.run_until_parked();
        r.roll.update(r.cx, |v, cx| {
            let extent = v.extent();
            v.viewport.zoom_at(0., 1e-9, extent);
            // Low rows that do not begin on whole pixels.
            let factor = 1.2 / v.viewport.track_height();
            v.viewport.zoom_rows_at(0., factor, extent, v.key_heights());
            cx.notify();
        });
        r.cx.run_until_parked();
        let lanes = r.read(|v| v.areas.lanes);
        let there = r.cx.update(|window, _| {
            let quads = window.painted_quads().into_iter();
            let notes = quads.filter(|q| q.background.as_solid() == Some(paint::color(velocity)));
            let notes = notes.map(|q| q.bounds.map(|v| px(v.0 / scale)));
            notes.filter(|b| lanes.contains(&b.center())).count()
        });
        assert_eq!(there, 100, "at {scale}");
    }
}

/// In the lowest rows some white keys are a single pixel high without Retina.
#[gpui::test]
fn a_white_key_that_sounds_is_seen_however_low_it_is(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    r.cx.simulate_resize(size(px(1040.0), px(250.0)));
    r.cx.run_until_parked();
    for scale in [1., 1.1, 1.25, 1.5, 2.] {
        let window = r.cx.window_handle();
        r.cx.simulate_window_scale_factor_change(window, scale);
        r.roll.update(r.cx, |v, _| {
            let extent = v.extent();
            v.viewport.zoom_rows_at(0., 1e-9, extent, v.key_heights());
        });
        for key in (36..84).filter(|&key| !black(key)) {
            r.roll
                .update(r.cx, |v, cx| v.set_held_keys([key].into_iter(), cx));
            r.cx.run_until_parked();
            let keys = r.read(|v| v.areas.keys);
            let quads = r.cx.update(|window, _| window.painted_quads());
            let of = |color| {
                let wide = f32::from(keys.size.width) * scale - 1.;
                let quads = quads.iter().filter(move |q| q.bounds.size.width.0 >= wide);
                let quads = quads.filter(move |q| q.background.as_solid() == Some(color));
                quads.map(|q| (q.bounds.top().0, q.bounds.bottom().0))
            };
            let (top, bottom) = of(crate::widgets::theme::accent())
                .find(|(top, _)| *top > f32::from(keys.top()) * scale)
                .unwrap();
            let edges = of(crate::widgets::theme::text_dim());
            let covered: f32 = edges
                .map(|(from, to)| (to.min(bottom) - from.max(top)).max(0.))
                .sum();
            let name = key_name(key);
            assert!(bottom - top - covered >= 1., "{name} at {scale}");
        }
    }
}

#[gpui::test]
fn each_velocity_is_there_on_every_display_however_near_the_notes_are(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let velocity = 101;
    // As far zoomed out as possible, a point is a bar. At 125 %, 0.8 of it is a pixel.
    for every in [BAR / 4, BAR * 4 / 5] {
        let notes = (1..=1_000).map(|i| RollNote {
            hold: Default::default(),
            id: i as u128,
            start: i * every,
            length: 240 * T,
            key: 60,
            velocity,
        });
        r.set(Some(RollContent {
            region: (0, 1_000 * BAR),
            offset: 0,
            notes: notes.collect(),
            ..content()
        }));
        for scale in [1., 1.1, 1.25, 1.5, 2.] {
            let window = r.cx.window_handle();
            r.cx.simulate_window_scale_factor_change(window, scale);
            r.cx.run_until_parked();
            r.roll.update(r.cx, |v, cx| {
                let extent = v.extent();
                v.viewport.zoom_at(0., 1e-9, extent);
                cx.notify();
            });
            r.cx.run_until_parked();
            let top = r.read(|v| f32::from(v.areas.strip.top())) * scale;
            let quads = r.cx.update(|window, _| window.painted_quads());
            let there = quads.iter().filter(|q| {
                let is_stem = q.background.as_solid() == Some(paint::color(velocity));
                is_stem && q.bounds.top().0 >= top && q.bounds.size.width.0 >= 1.
            });
            assert_eq!(there.count(), 1_000, "every {every} ticks at {scale}");
        }
    }
}

#[gpui::test]
fn painting_tracks_hover_and_the_half_open_sounding_interval(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let count = |r: &mut Rig, color: Hsla| {
        r.cx.update(|w, _| {
            w.painted_quads()
                .iter()
                .filter(|q| q.background.as_solid() == Some(color))
                .count()
        })
    };
    r.cx.simulate_mouse_move(r.at(240 * T, 60), None, NONE);
    let accent = crate::widgets::theme::accent();
    assert_eq!(count(&mut r, accent.opacity(0.5)), 1);
    let baseline = count(&mut r, accent);
    for (held, extra) in [(vec![60, 61, 65], 3), (vec![61], 1), (vec![], 0)] {
        r.roll
            .update(r.cx, |v, cx| v.set_held_keys(held.into_iter(), cx));
        r.cx.run_until_parked();
        assert_eq!(count(&mut r, accent), baseline + extra);
    }
    for (tick, playing, extra) in [
        (960 * T, true, 1),
        (1439 * T, true, 1),
        (1440 * T, true, 0),
        (960 * T, false, 0),
    ] {
        r.roll.update(r.cx, |v, cx| {
            v.set_playhead((2 * BAR + tick) as f64, playing);
            cx.notify();
        });
        r.cx.run_until_parked();
        assert_eq!(count(&mut r, accent), baseline + extra);
    }
}

#[gpui::test]
fn escape_restores_the_band_and_abandons_ruler_and_resize(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.simulate_click(r.at(1200 * T, 60), NONE);
    let ruler = r.read(|v| v.areas.ruler);
    for a in [
        r.at(3800 * T, 65),
        point(r.at(3000 * T, 60).x, ruler.bottom() - px(5.0)),
        r.at(1430 * T, 60),
    ] {
        let b = r.at(1600 * T, 61);
        r.cx.simulate_mouse_down(a, MouseButton::Left, NONE);
        r.cx.simulate_mouse_move(b, MouseButton::Left, NONE);
        r.key("escape");
        r.cx.simulate_mouse_up(b, MouseButton::Left, NONE);
        assert!(r.edits().is_empty());
        assert_eq!(r.selected(), [1]);
    }
}

#[gpui::test]
fn a_selected_note_lies_above_the_one_that_covers_its_end(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut c = content();
    let notes = Arc::make_mut(&mut c.notes);
    (notes[2].start, notes[2].key) = (1200 * T, 60);
    r.set(Some(c));
    let end = r.at(1430 * T, 60);
    r.cx.simulate_click(end, NONE);
    assert_eq!(r.selected(), [2], "the later one is above");
    r.cx.simulate_click(r.at(1000 * T, 60), NONE);
    assert_eq!(r.selected(), [1]);
    r.take();
    r.drag(end, r.at(1190 * T, 60), NONE);
    assert_eq!(
        r.edits(),
        [RollEvent::Resize {
            ids: vec![1],
            left: false,
            ticks: -240 * T
        }]
    );
    assert_eq!(r.selected(), [1]);
}

#[gpui::test]
fn a_selected_note_hides_none_inside_it_and_keeps_both_ends(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut c = content();
    let note = |id, start, length| RollNote {
        id,
        start: start * T,
        length: length * T,
        key: 60,
        ..c.notes[0]
    };
    // One begins with the long one, one ends with it.
    c.notes = Arc::from([
        note(9, 960, 1440),
        note(1, 960, 240),
        note(2, 1440, 240),
        note(3, 2160, 240),
    ]);
    r.set(Some(c));
    let long = r.at(1320 * T, 60);
    for (inside, id) in [(1080, 1), (1560, 2), (2280, 3)] {
        r.cx.simulate_click(long, NONE);
        assert_eq!(r.selected(), [9]);
        r.cx.simulate_click(r.at(inside * T, 60), NONE);
        assert_eq!(r.selected(), [id]);
    }
    r.cx.simulate_click(long, NONE);
    r.take();
    for (from, to, left) in [(970, 730, true), (2390, 2150, false)] {
        r.drag(r.at(from * T, 60), r.at(to * T, 60), NONE);
        assert_eq!(
            r.edits(),
            [RollEvent::Resize {
                ids: vec![9],
                left,
                ticks: -240 * T
            }]
        );
    }
}

#[gpui::test]
fn chords_keep_separate_velocity_stems_and_the_shortest_note_limits_a_trim(
    cx: &mut TestAppContext,
) {
    let mut r = Rig::new(cx);
    let mut c = content();
    let notes = Arc::make_mut(&mut c.notes);
    notes[2].start = 960 * T;
    notes[2].length = 120 * T;
    r.set(Some(c));
    let a = point(
        r.at(960 * T, 60).x + px(STEM),
        r.read(|v| v.areas.strip.center().y),
    );
    r.cx.simulate_click(a, NONE);
    assert_eq!(
        r.take(),
        [RollEvent::SetVelocity {
            values: vec![(2, 64)]
        }]
    );
    r.key("cmd-a");
    r.drag(r.at(1430 * T, 60), r.at(1110 * T, 60), NONE);
    assert_eq!(
        r.edits(),
        [RollEvent::Resize {
            ids: vec![1, 2, 3],
            left: false,
            ticks: -119 * T
        }]
    );
}

#[gpui::test]
fn fits_the_full_midi_range_and_keeps_groups_behind_the_start(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut c = content();
    c.id = 43;
    c.name = "Full range".into();
    let notes = Arc::make_mut(&mut c.notes);
    notes[0].key = 127;
    notes[1].key = 0;
    notes[1].start = 0;
    r.set(Some(c));
    let lanes = r.read(|r| r.areas.lanes);
    assert!(lanes.contains(&r.at(100 * T, 0)));
    assert!(lanes.contains(&r.at(3000 * T, 127)));
    r.cx.simulate_click(r.at(2100 * T, 62), NONE);
    r.key("cmd-a");
    r.key("alt-left");
    assert!(r.edits().is_empty());
}

#[gpui::test]
fn transposing_asks_for_the_whole_step_also_without_room(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut c = content();
    // C8, which has no octave above it. The editor refuses it and says why.
    Arc::make_mut(&mut c.notes)[0].key = 120;
    r.set(Some(c));
    r.cx.simulate_click(r.at(2100 * T, 62), NONE);
    r.key("cmd-a");
    r.key("alt-shift-up");
    r.key("alt-shift-down");
    // As from the menus.
    r.cx.dispatch_action(crate::commands::TransposeOctaveUp);
    r.cx.dispatch_action(crate::commands::TransposeOctaveDown);
    r.key("alt-up");
    r.key("alt-down");
    let asked = [12, -12, 12, -12, 1, -1].map(|semitones| RollEvent::Transpose {
        ids: vec![1, 2, 3],
        semitones,
    });
    assert_eq!(r.edits(), asked);
}

#[gpui::test]
fn a_velocity_edit_sets_the_next_pencil_velocity(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    let x = r.at(960 * T, 60).x;
    let y = r.read(|v| v.areas.strip.center().y);
    r.cx.simulate_click(point(x, y), NONE);
    r.cx.simulate_click(r.at(4800 * T, 63), CMD);
    assert_eq!(
        r.edits(),
        [
            RollEvent::SetVelocity {
                values: vec![(1, 64)]
            },
            RollEvent::Add {
                start: 4800 * T,
                length: 480 * T,
                key: 63,
                velocity: 64
            }
        ]
    );
}

#[gpui::test]
fn note_actions_follow_the_selection_playhead_and_recording(cx: &mut TestAppContext) {
    use crate::commands::{Copy, Cut, Join, MoveToPlayhead, Paste, Repeat, Split};
    use crate::menus::{ForceLegato, RemoveOverlaps};
    let mut r = Rig::new(cx);
    let mut c = content();
    let hold = moss_project_model::Hold {
        to: Some(moss_project_model::ObjectId::from_raw(42)),
        ..Default::default()
    };
    Arc::make_mut(&mut c.notes)[1].hold = hold;
    Arc::make_mut(&mut c.notes)[1].length = 2500 * T;
    Arc::make_mut(&mut c.notes)[0].key = 60;
    r.set(Some(c));
    r.cx.simulate_click(r.at(1200 * T, 60), NONE);
    let available = |r: &mut Rig, a: &dyn gpui::Action| {
        r.cx.update(|window, cx| window.is_action_available(a, cx))
    };
    assert!(available(&mut r, &Copy));
    assert!(!available(&mut r, &Paste));
    assert!(!available(&mut r, &Join));
    assert!(!available(&mut r, &Split));
    r.key("cmd-a");
    r.key("cmd-c");
    assert!(!available(&mut r, &Paste)); // before the region
    r.roll.update(r.cx, |roll, cx| {
        roll.set_playhead((2 * BAR + 1200 * T) as f64, false);
        cx.notify();
    });
    r.cx.run_until_parked();
    let edits_available = [
        &Paste as &dyn gpui::Action,
        &Cut,
        &Join,
        &Split,
        &Repeat,
        &ForceLegato,
        &RemoveOverlaps,
        &MoveToPlayhead,
    ];
    for action in edits_available {
        assert!(available(&mut r, action), "{}", action.name());
    }
    r.take();
    for k in ["cmd-v", "cmd-r", ";", "；", "cmd-t", "cmd-j", "cmd-x"] {
        r.key(k);
    }
    let edits = r.edits();
    let [
        RollEvent::Paste { notes },
        RollEvent::Repeat { grid, .. },
        RollEvent::MoveToPlayhead { .. },
        RollEvent::MoveToPlayhead { .. },
        RollEvent::Split { .. },
        RollEvent::Join { .. },
        RollEvent::Cut { .. },
    ] = &edits[..]
    else {
        panic!("{edits:?}")
    };
    assert_eq!(*grid, 240 * T);
    assert_eq!(
        notes[0],
        NewNote {
            hold,
            start: 0,
            length: 2500 * T,
            key: 60,
            velocity: 65
        }
    );
    assert_eq!(notes[2].start, 1920 * T);
    r.roll
        .update(r.cx, |roll, cx| roll.set_recording_active(true, cx));
    r.cx.run_until_parked();
    for action in edits_available {
        assert!(!available(&mut r, action));
    }
    for k in [
        "cmd-v",
        "cmd-r",
        ";",
        "cmd-t",
        "cmd-j",
        "cmd-x",
        "backspace",
        "q",
    ] {
        r.key(k);
    }
    assert!(r.edits().is_empty());
}

#[test]
fn a_late_release_can_be_selected_and_joined_but_never_strikes_a_key() {
    let mut head = content().notes[0];
    head.length = 4 * T;
    let mut tail = RollNote {
        id: 4,
        start: head.start + T,
        length: T,
        velocity: 0,
        ..head
    };
    tail.hold.from = Some(moss_project_model::ObjectId::from_raw(42));
    let notes = Notes::new(&[head, tail]);
    let info = SelectionInfo::new(&[head.id, tail.id], &notes);
    assert!(info.join);
    assert!(!info.legato && !info.overlap);
    assert_eq!((head.attack(), tail.attack()), (Some(100), None));
}
