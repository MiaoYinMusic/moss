//! Drives the real window with synthetic input. There is no audio device and
//! no plugin involved.

use std::time::Duration;

use gpui::{
    Entity, KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    Point, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, VisualTestContext, point,
    prelude::*, px, size,
};
use moss_engine::Engine;
use moss_model::{
    ClipId, Command, Project, TICKS_PER_QUARTER, TICKS_PER_WHOLE, Ticks, TimeSignature, TrackId,
    demo,
};

use crate::commands::{ToggleBrowser, bind_keys};
use crate::document::Document;
use crate::entry::Subject;
use crate::grid::Snap;
use crate::menus::Popup;
use crate::plan;
use crate::plugin_panel::PluginPanel;
use crate::rack::Rack;
use crate::shell::Shell;
use crate::timeline::Timeline;

struct Rig<'a> {
    document: Entity<Document>,
    timeline: Entity<Timeline>,
    shell: Entity<Shell>,
    cx: &'a mut VisualTestContext,
}

impl<'a> Rig<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        cx.update(bind_keys);
        let project = demo::project(40, 7);
        let rack = Rack::new(Some(Engine::offline(
            plan::of_project(&project),
            plan::SAMPLE_RATE,
        )));
        let document = cx.new(|_| Document::new(project));
        let timeline = cx.new(|cx| Timeline::new(document.clone(), rack.clone(), None, cx));
        let panel = cx.new(|cx| PluginPanel::new(rack.clone(), vec!["/Organ.vst3".into()], cx));
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(
                document.clone(),
                rack,
                timeline.clone(),
                panel,
                true,
                window,
                cx,
            )
        });
        cx.simulate_resize(size(px(1440.0), px(800.0)));
        Self {
            document,
            timeline,
            shell,
            cx,
        }
    }

    fn clip(&mut self, id: ClipId) -> (TrackId, Ticks) {
        self.project(|project| {
            let clip = project.clip(id).unwrap();
            (clip.track, clip.start)
        })
    }

    fn project<R>(&mut self, read: impl FnOnce(&Project) -> R) -> R {
        self.cx.read(|cx| read(self.document.read(cx).project()))
    }

    fn timeline<R>(&mut self, read: impl FnOnce(&Timeline) -> R) -> R {
        self.cx.read(|cx| read(self.timeline.read(cx)))
    }

    fn shell<R>(&mut self, read: impl FnOnce(&Shell) -> R) -> R {
        self.cx.read(|cx| read(self.shell.read(cx)))
    }

    /// Window position of a time and track.
    fn at(&mut self, tick: Ticks, row: usize) -> Point<Pixels> {
        self.cx.read(|cx| {
            let timeline = self.timeline.read(cx);
            timeline.areas.lanes.origin
                + point(
                    px(timeline.viewport.x_of(tick as f64)),
                    px(timeline.viewport.y_of_track(row) + 40.0),
                )
        })
    }

    fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.drag_moves(from, to, Modifiers::default());
        self.cx
            .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    }

    fn drag_moves(&mut self, from: Point<Pixels>, to: Point<Pixels>, modifiers: Modifiers) {
        let none = Modifiers::default();
        self.cx.simulate_mouse_down(from, MouseButton::Left, none);
        for step in 1..=4 {
            let position = from + (to - from) * (step as f32 / 4.0);
            self.cx
                .simulate_mouse_move(position, MouseButton::Left, modifiers);
        }
    }

    fn click(&mut self, position: Point<Pixels>) {
        self.cx.simulate_click(position, Modifiers::default());
    }

    fn center(&mut self, selector: &'static str) -> Point<Pixels> {
        self.cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"))
            .center()
    }

    fn click_widget(&mut self, selector: &'static str) {
        let position = self.center(selector);
        self.click(position);
    }

    fn double_click(&mut self, position: Point<Pixels>) {
        self.click(position);
        self.cx.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            click_count: 2,
            first_mouse: false,
        });
        self.cx.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            click_count: 2,
        });
    }

    fn enter_text(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.press("enter", false);
    }

    fn signatures(&mut self) -> Vec<(Ticks, TimeSignature)> {
        self.project(|project| project.bars().signatures().collect())
    }

    fn in_signature_track(&mut self, tick: Ticks) -> Point<Pixels> {
        let x = self.at(tick, 0).x;
        point(
            x,
            self.timeline(|timeline| timeline.areas.globals.center().y),
        )
    }

    fn in_seek_strip(&mut self, tick: Ticks) -> Point<Pixels> {
        let x = self.at(tick, 0).x;
        point(x, self.timeline(|timeline| timeline.areas.seek.center().y))
    }

    fn advance(&mut self, millis: u64) -> Vec<f32> {
        self.shell(|shell| {
            shell
                .rack
                .engine(|engine| engine.advance(Duration::from_millis(millis)))
        })
    }

    fn scroll(&mut self, position: Point<Pixels>, delta: Point<Pixels>, modifiers: Modifiers) {
        self.cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(delta),
            modifiers,
            touch_phase: TouchPhase::Started,
            ..Default::default()
        });
    }

    fn press(&mut self, key: &'static str, is_held: bool) {
        self.cx.simulate_event(KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap(),
            is_held,
            prefer_character_input: false,
        });
    }

    fn is_playing(&mut self) -> bool {
        self.cx.read(|cx| self.shell.read(cx).playing)
    }

    fn is_cycling(&mut self) -> bool {
        self.cx.read(|cx| self.timeline.read(cx).cycle.is_on)
    }

    fn playhead(&mut self) -> f64 {
        self.cx
            .read(|cx| self.shell.read(cx).rack.engine(|engine| engine.playhead()))
    }

    fn cycle(&mut self) -> (Ticks, Ticks, bool) {
        self.cx.read(|cx| {
            let cycle = self.timeline.read(cx).cycle;
            (cycle.start, cycle.end, cycle.is_on)
        })
    }

    /// Window position of a time in the upper half of the ruler.
    fn in_cycle_strip(&mut self, tick: Ticks) -> Point<Pixels> {
        let x = self.at(tick, 0).x;
        let y = self
            .cx
            .read(|cx| self.timeline.read(cx).areas.cycle.center().y);
        point(x, y)
    }

    fn search_query(&mut self) -> String {
        self.cx.read(|cx| self.shell.read(cx).search_query(cx))
    }

    fn tick_at(&mut self, position: Point<Pixels>) -> f64 {
        self.cx.read(|cx| {
            let timeline = self.timeline.read(cx);
            let x = position.x - timeline.areas.lanes.left();
            timeline.viewport.tick_at(x.into())
        })
    }
}

/// The first clip of the first audio track, and of the instrument track.
const DRUMS: ClipId = ClipId::from_raw(0x1001);
const MIDI: ClipId = ClipId::from_raw(0x1000);

const ZOOM: Modifiers = Modifiers {
    control: true,
    alt: true,
    shift: false,
    platform: false,
    function: false,
};

#[gpui::test]
fn dragging_moves_a_clip_in_one_undoable_step(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (home, start) = rig.clip(DRUMS);
    let from = rig.at(start + TICKS_PER_QUARTER, 1);
    let to = rig.at(start + 3 * TICKS_PER_QUARTER + 10, 3);
    rig.drag(from, to);

    let (track, moved) = rig.clip(DRUMS);
    assert_ne!(track, home);
    assert_eq!(moved, start + 2 * TICKS_PER_QUARTER, "snapped to the grid");

    rig.cx.simulate_keystrokes("cmd-z");
    assert_eq!(rig.clip(DRUMS), (home, start));
    rig.cx.simulate_keystrokes("cmd-shift-z");
    assert_eq!(rig.clip(DRUMS), (track, moved));
}

#[gpui::test]
fn a_drag_continues_outside_the_window_and_stops_at_the_start(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (track, start) = rig.clip(DRUMS);
    let from = rig.at(start + 100, 1);
    rig.drag(from, point(px(-500.0), from.y));
    assert_eq!(rig.clip(DRUMS), (track, 0));
    rig.drag(from, point(px(2_000.0), px(-300.0)));
    let (track_after, moved) = rig.clip(DRUMS);
    assert_eq!(track_after, track);
    assert!(moved > start);
}

#[gpui::test]
fn a_click_with_an_unsteady_hand_moves_nothing(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    // Zoomed out, two pixels are more than a grid step.
    let pointer = rig.at(0, 1);
    rig.scroll(pointer, point(px(0.0), px(-300.0)), ZOOM);
    let before = rig.clip(DRUMS);
    let from = rig.at(before.1 + 100, 1);
    rig.drag(from, from + point(px(2.0), px(1.0)));
    assert_eq!(rig.clip(DRUMS), before);
    // Past the threshold it follows the pointer.
    rig.drag(from, from + point(px(8.0), px(0.0)));
    assert_ne!(rig.clip(DRUMS), before);
}

#[gpui::test]
fn only_the_left_button_ends_a_drag(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let before = rig.clip(DRUMS);
    let from = rig.at(before.1 + 100, 1);
    let to = from + point(px(200.0), px(0.0));
    let none = Modifiers::default();
    rig.cx.simulate_mouse_down(from, MouseButton::Left, none);
    rig.cx.simulate_mouse_move(to, MouseButton::Left, none);
    rig.cx.simulate_mouse_up(to, MouseButton::Right, none);
    assert_eq!(rig.clip(DRUMS), before);
    rig.cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert_ne!(rig.clip(DRUMS), before);
}

#[gpui::test]
fn notes_cannot_be_dropped_on_an_audio_track(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (track, start) = rig.clip(MIDI);
    let (from, to) = (rig.at(start + 100, 0), rig.at(start + 2_020, 4));
    rig.drag(from, to);
    assert_eq!(rig.clip(MIDI), (track, start + 1_920));
}

#[gpui::test]
fn control_option_scroll_zooms_around_the_pointer(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let pointer = rig.at(20_000, 2);
    let scale = |rig: &mut Rig| {
        rig.cx
            .read(|cx| rig.timeline.read(cx).viewport.ticks_per_px())
    };
    let (tick, before) = (rig.tick_at(pointer), scale(&mut rig));
    rig.scroll(pointer, point(px(0.0), px(40.0)), ZOOM);
    assert!(scale(&mut rig) < before);
    assert!((rig.tick_at(pointer) - tick).abs() < 0.5);

    let zoomed = scale(&mut rig);
    rig.scroll(pointer, point(px(-100.0), px(0.0)), Modifiers::default());
    assert_eq!(scale(&mut rig), zoomed);
    assert!((rig.tick_at(pointer) - tick - 100.0 * zoomed).abs() < 0.5);
}

#[gpui::test]
fn shortcuts_type_into_the_search_field_instead(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let before = rig.clip(DRUMS);
    let from = rig.at(before.1 + 100, 1);
    rig.drag(from, from + point(px(200.0), px(0.0)));
    let moved = rig.clip(DRUMS);

    let search = rig.cx.debug_bounds("text-field").unwrap().center();
    rig.cx.simulate_click(search, Modifiers::default());
    rig.cx.simulate_input("o c");
    assert!(!rig.is_playing() && !rig.is_cycling());
    rig.cx.simulate_keystrokes("backspace backspace");
    assert_eq!(rig.search_query(), "o");
    // Undo must not reach the project from here.
    rig.cx.simulate_keystrokes("cmd-z");
    assert_eq!(rig.clip(DRUMS), moved);
}

#[gpui::test]
fn holding_a_key_toggles_once(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    for is_held in [false, true, true] {
        rig.press("space", is_held);
        rig.press("c", is_held);
        assert!(rig.is_playing() && rig.is_cycling());
    }
    rig.press("space", false);
    rig.press("c", false);
    assert!(!rig.is_playing() && !rig.is_cycling());
}

#[gpui::test]
fn command_arrows_zoom_and_keep_the_selected_clip_in_place(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (_, start) = rig.clip(DRUMS);
    let clip = rig.at(start + 100, 1);
    rig.cx.simulate_click(clip, Modifiers::default());
    let edge = rig.at(start, 1);
    let scale = |rig: &mut Rig| {
        rig.cx
            .read(|cx| rig.timeline.read(cx).viewport.ticks_per_px())
    };
    let before = scale(&mut rig);
    rig.cx.simulate_keystrokes("cmd-right");
    assert!(scale(&mut rig) < before);
    assert!((rig.at(start, 1).x - edge.x).abs() < px(0.5));
    rig.cx.simulate_keystrokes("cmd-left");
    assert!((scale(&mut rig) - before).abs() < 1e-9);
}

#[gpui::test]
fn a_click_on_empty_space_only_deselects(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let selected = |rig: &mut Rig| rig.cx.read(|cx| rig.timeline.read(cx).selected);
    let clip = rig.at(100, 1);
    rig.cx.simulate_click(clip, Modifiers::default());
    assert_eq!(selected(&mut rig), Some(DRUMS));
    // The ruler moves the playhead and leaves the selection alone.
    let ruler = point(
        clip.x,
        rig.cx
            .read(|cx| rig.timeline.read(cx).areas.seek.center().y),
    );
    rig.cx.simulate_click(ruler, Modifiers::default());
    assert_eq!(selected(&mut rig), Some(DRUMS));
    let empty = rig.at(100, 1) + point(px(0.0), px(2_000.0));
    let bottom = rig.cx.read(|cx| rig.timeline.read(cx).areas.lanes.bottom());
    rig.cx
        .simulate_click(point(empty.x, bottom - px(2.0)), Modifiers::default());
    assert_eq!(selected(&mut rig), None);
}

#[gpui::test]
fn backspace_deletes_the_selected_clip(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let position = rig.at(100, 1);
    rig.cx.simulate_click(position, Modifiers::default());
    rig.cx.simulate_keystrokes("backspace");
    let count = |rig: &mut Rig| {
        rig.cx
            .read(|cx| rig.document.read(cx).project().clips().len())
    };
    assert_eq!(count(&mut rig), 39);
    rig.cx.simulate_keystrokes("cmd-z");
    assert_eq!(count(&mut rig), 40);
}

const BAR: Ticks = TICKS_PER_WHOLE;

#[gpui::test]
fn transport_keys_move_the_playhead(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    for (key, bar) in [(".", 1), ("。", 2), (",", 1), ("，", 0), (",", 0)] {
        rig.cx.simulate_event(KeyDownEvent {
            keystroke: Keystroke {
                key: key.to_owned(),
                ..Keystroke::parse("a").unwrap()
            },
            is_held: false,
            prefer_character_input: false,
        });
        assert_eq!(rig.playhead(), (bar * BAR) as f64, "{key}");
    }
    let end = rig.cx.read(|cx| rig.document.read(cx).project().end());
    rig.cx.simulate_keystrokes("alt-enter");
    assert_eq!(rig.playhead(), end as f64);
    rig.cx.simulate_keystrokes("enter");
    assert_eq!(rig.playhead(), 0.0);
}

#[gpui::test]
fn dragging_in_the_cycle_strip_makes_a_range_that_a_click_keeps(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    // Next to the range that is there from the start.
    let (from, to) = (rig.in_cycle_strip(5 * BAR), rig.in_cycle_strip(7 * BAR));
    rig.drag(from, to);
    assert_eq!(rig.cycle(), (5 * BAR, 7 * BAR, true));
    let middle = rig.in_cycle_strip(6 * BAR);
    rig.cx.simulate_click(middle, Modifiers::default());
    assert_eq!(rig.cycle(), (5 * BAR, 7 * BAR, false));
    rig.press("c", false);
    rig.press("space", false);
    assert!(rig.is_playing());
    assert_eq!(
        rig.playhead(),
        (5 * BAR) as f64,
        "starts at the left locator"
    );
}

#[gpui::test]
fn locators_follow_the_selected_clip(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let before = rig.cycle();
    rig.press("u", false);
    assert_eq!(rig.cycle(), before, "nothing is selected");
    let (_, start) = rig.clip(DRUMS);
    let clip = rig.at(start + 100, 1);
    rig.cx.simulate_click(clip, Modifiers::default());
    let end = rig
        .cx
        .read(|cx| rig.document.read(cx).project().clip(DRUMS).unwrap().end());
    rig.cx.simulate_keystrokes("cmd-u");
    assert_eq!(rig.cycle(), (start, end, true));
    rig.press("u", false);
    let (start, end, is_on) = rig.cycle();
    assert!(is_on && start < end && start % BAR == 0 && end % BAR == 0);
}

#[gpui::test]
fn view_keys_toggle_and_do_not_fire_while_typing(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let state = |rig: &mut Rig| {
        rig.cx.read(|cx| {
            let (shell, timeline) = (rig.shell.read(cx), rig.timeline.read(cx));
            [
                shell.metronome,
                shell.shows_browser,
                timeline.shows_globals,
                timeline.catch,
                timeline.grid.is_on,
            ]
        })
    };
    let before = state(&mut rig);
    let search = rig.cx.debug_bounds("text-field").unwrap().center();
    rig.cx.simulate_click(search, Modifiers::default());
    rig.cx.simulate_input("kbg`");
    rig.cx.simulate_keystrokes("cmd-g");
    assert_eq!(state(&mut rig), before);
    rig.cx.simulate_keystrokes("escape");
    for key in ["k", "b", "g", "`"] {
        rig.press(key, false);
    }
    rig.cx.simulate_keystrokes("cmd-g");
    assert_eq!(state(&mut rig), before.map(|on| !on));
}

#[gpui::test]
fn slash_asks_for_a_position(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("/", false);
    assert!(rig.cx.debug_bounds("dialog").is_some());
    rig.cx.simulate_input("5");
    rig.cx.simulate_keystrokes("enter");
    assert_eq!(rig.playhead(), (4 * BAR) as f64);
    assert!(rig.cx.read(|cx| rig.shell.read(cx).entry.is_none()));
    // The keys work again.
    rig.press(".", false);
    assert_eq!(rig.playhead(), (5 * BAR) as f64);
}

#[gpui::test]
fn signature_edits_undo_one_at_a_time_and_keep_clips_in_place(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let clip_positions = |rig: &mut Rig| {
        rig.project(|project| {
            project
                .clips()
                .map(|clip| (clip.id, clip.start, clip.end()))
                .collect::<Vec<_>>()
        })
    };
    let clips = clip_positions(&mut rig);
    let first = (0, TimeSignature::new(4, 4).unwrap());
    let added = (2 * BAR, TimeSignature::new(7, 8).unwrap());
    let edited = (added.0, TimeSignature::new(3, 4).unwrap());
    let moved = (4 * BAR, edited.1);

    rig.press("g", false);
    let inside_bar = rig.in_signature_track(added.0 + BAR / 2);
    rig.double_click(inside_bar);
    assert!(rig.cx.debug_bounds("dialog").is_some());
    rig.enter_text("7/8");
    assert_eq!(rig.signatures(), [first, added]);
    assert_eq!(clip_positions(&mut rig), clips);

    let inside_box = rig.in_signature_track(added.0) + point(px(10.0), px(0.0));
    rig.double_click(inside_box);
    assert!(rig.cx.debug_bounds("dialog").is_some());
    rig.enter_text("3/4");
    assert_eq!(rig.signatures(), [first, edited]);
    assert_eq!(clip_positions(&mut rig), clips);

    let to = rig.in_signature_track(moved.0 + TICKS_PER_QUARTER);
    rig.drag(inside_box, to);
    assert_eq!(rig.signatures(), [first, moved]);
    assert_eq!(clip_positions(&mut rig), clips);
    let moved_box = rig.in_signature_track(moved.0) + point(px(10.0), px(0.0));
    rig.click(moved_box);
    rig.press("backspace", false);
    assert_eq!(rig.signatures(), [first]);
    assert_eq!(clip_positions(&mut rig), clips);

    for signature in [Some(moved), Some(edited), Some(added), None] {
        rig.press("cmd-z", false);
        let expected: Vec<_> = std::iter::once(first).chain(signature).collect();
        assert_eq!(rig.signatures(), expected);
        assert_eq!(clip_positions(&mut rig), clips);
    }
}

#[gpui::test]
fn the_first_signature_cannot_be_deleted_or_dragged(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let before = rig.signatures();
    rig.press("g", false);
    let inside_box = rig.in_signature_track(0) + point(px(10.0), px(0.0));
    rig.double_click(inside_box);
    rig.enter_text("7/8");
    let changed = [(0, TimeSignature::new(7, 8).unwrap())];
    assert_eq!(rig.signatures(), changed);

    rig.click(inside_box);
    rig.press("backspace", false);
    assert_eq!(rig.signatures(), changed);
    let to = rig.in_signature_track(2 * BAR);
    rig.drag(inside_box, to);
    assert_eq!(rig.signatures(), changed);
    rig.press("cmd-z", false);
    assert_eq!(rig.signatures(), before);
}

#[gpui::test]
fn dragging_each_cycle_edge_resizes_and_dragging_the_middle_keeps_its_length(
    cx: &mut TestAppContext,
) {
    let mut rig = Rig::new(cx);
    rig.press("c", false);
    let left = rig.in_cycle_strip(0) + point(px(2.0), px(0.0));
    let to = rig.in_cycle_strip(BAR);
    rig.drag(left, to);
    assert_eq!(rig.cycle(), (BAR, 4 * BAR, true));

    let right = rig.in_cycle_strip(4 * BAR) - point(px(2.0), px(0.0));
    let to = rig.in_cycle_strip(6 * BAR);
    rig.drag(right, to);
    assert_eq!(rig.cycle(), (BAR, 6 * BAR, true));

    let middle = rig.in_cycle_strip(3 * BAR);
    let to = rig.in_cycle_strip(5 * BAR);
    rig.drag(middle, to);
    assert_eq!(rig.cycle(), (3 * BAR, 8 * BAR, true));
}

#[gpui::test]
fn shift_click_resizes_an_inactive_cycle_and_a_shaky_click_only_toggles_it(
    cx: &mut TestAppContext,
) {
    let mut rig = Rig::new(cx);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    assert_eq!(rig.cycle(), (0, 4 * BAR, false));
    let to = rig.in_cycle_strip(5 * BAR);
    rig.cx.simulate_click(to, shift);
    assert_eq!(rig.cycle(), (0, 5 * BAR, false));

    rig.press("cmd-g", false);
    let middle = rig.in_cycle_strip(2 * BAR);
    rig.drag(middle, middle + point(px(2.0), px(0.0)));
    assert_eq!(rig.cycle(), (0, 5 * BAR, true));
    let to = rig.in_cycle_strip(BAR);
    rig.cx.simulate_click(to, shift);
    assert_eq!(rig.cycle(), (BAR, 5 * BAR, true));
}

#[gpui::test]
fn clip_drag_modifiers_override_the_grid_and_snap_can_be_turned_off(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (track, start) = rig.clip(DRUMS);
    let from = rig.at(start + 120, 1);
    let control = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    let control_shift = Modifiers {
        shift: true,
        ..control
    };
    for (offset, modifiers, expected) in [
        (1_287, Modifiers::default(), 960),
        (1_287, control, 1_200),
        (1_287, control_shift, 1_287),
    ] {
        let to = rig.at(start + 120 + offset, 1);
        rig.drag_moves(from, to, modifiers);
        rig.cx
            .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        assert_eq!(rig.clip(DRUMS), (track, start + expected), "{modifiers:?}");
        rig.press("cmd-z", false);
    }

    rig.press("cmd-g", false);
    let to = rig.at(start + 120 + 1_413, 1);
    rig.drag(from, to);
    assert_eq!(rig.clip(DRUMS), (track, start + 1_413));
}

#[gpui::test]
fn horizontal_scroll_turns_off_catch_only_while_playing_and_play_restores_it(
    cx: &mut TestAppContext,
) {
    let mut rig = Rig::new(cx);
    let pointer = rig.at(4 * BAR, 2);
    let scroll = |rig: &mut Rig| {
        rig.scroll(pointer, point(px(-100.0), px(0.0)), Modifiers::default());
    };
    scroll(&mut rig);
    assert!(rig.timeline(|timeline| timeline.catch));

    rig.press("space", false);
    assert!(rig.is_playing());
    scroll(&mut rig);
    assert!(!rig.timeline(|timeline| timeline.catch));
    rig.press("space", false);
    assert!(!rig.is_playing());
    scroll(&mut rig);
    assert!(!rig.timeline(|timeline| timeline.catch));

    rig.press("space", false);
    assert!(rig.is_playing());
    assert!(rig.timeline(|timeline| timeline.catch));
}

#[gpui::test]
fn zoom_to_fit_frames_the_selection_then_restores_the_view_or_shows_everything(
    cx: &mut TestAppContext,
) {
    let mut rig = Rig::new(cx);
    let position = rig.at(100, 1);
    rig.click(position);
    assert_eq!(rig.timeline(|timeline| timeline.selected), Some(DRUMS));
    rig.press("cmd-right", false);
    rig.scroll(position, point(px(-100.0), px(0.0)), Modifiers::default());
    let (before, lanes) = rig.timeline(|timeline| (timeline.viewport, timeline.areas.lanes));
    let end = rig.project(|project| project.clip(DRUMS).unwrap().end()) as f64;
    let width = f32::from(lanes.size.width);
    let height = f32::from(lanes.size.height);

    rig.press("z", false);
    let fitted = rig.timeline(|timeline| timeline.viewport);
    assert!((0.0..0.05 * width).contains(&fitted.x_of(0.0)));
    assert!((0.90 * width..=width).contains(&fitted.x_of(end)));
    assert!(fitted.y_of_track(1).abs() < 0.5);
    assert!(fitted.track_height() > before.track_height());
    rig.press("z", false);
    assert_eq!(rig.timeline(|timeline| timeline.viewport), before);

    rig.click(point(position.x, lanes.bottom() - px(2.0)));
    assert_eq!(rig.timeline(|timeline| timeline.selected), None);
    let (end, tracks) = rig.project(|project| (project.end() as f64, project.track_count()));
    rig.press("z", false);
    let fitted = rig.timeline(|timeline| timeline.viewport);
    assert!((0.0..0.05 * width).contains(&fitted.x_of(0.0)));
    assert!((0.90 * width..=width).contains(&fitted.x_of(end)));
    assert!(fitted.y_of_track(0).abs() < 0.5);
    assert!((0.95 * height..=height + 0.5).contains(&fitted.y_of_track(tracks)));
}

#[gpui::test]
fn shift_space_starts_at_the_selected_clip(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let later_drums = ClipId::from_raw(0x1009);
    let (_, start) = rig.clip(later_drums);
    assert!(start > 0);
    let position = rig.at(start + 100, 1);
    rig.click(position);
    assert_eq!(
        rig.timeline(|timeline| timeline.selected),
        Some(later_drums)
    );
    assert_eq!(rig.playhead(), 0.0);
    rig.press("shift-space", false);
    assert!(rig.is_playing());
    assert_eq!(rig.playhead(), start as f64);
}

#[gpui::test]
fn command_down_makes_tracks_taller_and_command_up_restores_their_height(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let height = |rig: &mut Rig| rig.timeline(|timeline| timeline.viewport.track_height());
    let before = height(&mut rig);
    rig.press("cmd-down", false);
    assert!(height(&mut rig) > before);
    rig.press("cmd-up", false);
    assert!((height(&mut rig) - before).abs() < 0.01);
}

#[gpui::test]
fn dragging_the_lcd_tempo_commits_once_on_release(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let tempo = |rig: &mut Rig| rig.project(|project| project.bpm().get());
    let before = tempo(&mut rig);
    let from = rig.center("lcd-tempo");
    let to = from - point(px(0.0), px(20.0));
    rig.cx
        .simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    for distance in [5.0, 10.0, 15.0, 20.0] {
        rig.cx.simulate_mouse_move(
            from - point(px(0.0), px(distance)),
            MouseButton::Left,
            Modifiers::default(),
        );
        assert_eq!(tempo(&mut rig), before);
    }
    rig.cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(tempo(&mut rig), before + 4.0);
    rig.press("cmd-z", false);
    assert_eq!(tempo(&mut rig), before);
    rig.press("cmd-shift-z", false);
    assert_eq!(tempo(&mut rig), before + 4.0);
}

#[gpui::test]
fn dragging_the_lcd_bar_moves_the_playhead_by_whole_bars(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let seek = rig.in_seek_strip(BAR + TICKS_PER_QUARTER);
    rig.click(seek);
    assert_eq!(rig.playhead(), (BAR + TICKS_PER_QUARTER) as f64);
    let from = rig.center("lcd-bar");
    rig.drag(from, from - point(px(0.0), px(10.0)));
    assert_eq!(rig.playhead(), (3 * BAR + TICKS_PER_QUARTER) as f64);
}

#[gpui::test]
fn typing_in_the_lcd_changes_the_signature_that_applies_at_the_playhead(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let [four_four, seven_eight, three_four] =
        [(4, 4), (7, 8), (3, 4)].map(|(beats, unit)| TimeSignature::new(beats, unit).unwrap());
    rig.press("g", false);
    let third_bar = rig.in_signature_track(2 * BAR + BAR / 2);
    rig.double_click(third_bar);
    rig.enter_text("7/8");
    // In the bar after it, where no signature starts.
    for _ in 0..3 {
        rig.press(".", false);
    }
    let playhead = rig.playhead();
    assert_eq!(playhead, (2 * BAR + seven_eight.bar_length()) as f64);

    let signature = rig.center("lcd-signature");
    rig.double_click(signature);
    assert!(rig.shell(|shell| shell.entry.as_ref().is_some_and(|entry| !entry.in_dialog)));
    rig.enter_text("3/4");
    assert!(rig.shell(|shell| shell.entry.is_none()));
    assert_eq!(rig.signatures(), [(0, four_four), (2 * BAR, three_four)]);
    assert_eq!(rig.playhead(), playhead);
}

#[gpui::test]
fn invalid_lcd_signature_text_stays_open_until_escape_without_changing_the_project(
    cx: &mut TestAppContext,
) {
    let mut rig = Rig::new(cx);
    let before = rig.signatures();
    let signature = rig.center("lcd-signature");
    rig.double_click(signature);
    rig.enter_text("3/5");
    assert!(rig.cx.read(|cx| {
        rig.shell.read(cx).entry.as_ref().is_some_and(|entry| {
            matches!(entry.subject, Subject::Signature { .. }) && entry.field.read(cx).is_wrong
        })
    }));
    assert_eq!(rig.signatures(), before);
    rig.press("escape", false);
    assert!(rig.shell(|shell| shell.entry.is_none()));
    assert_eq!(rig.signatures(), before);
    assert_eq!(rig.playhead(), 0.0);
}

#[gpui::test]
fn choosing_a_snap_popup_row_enables_that_grid_and_closes_the_menu(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("cmd-g", false);
    assert!(!rig.timeline(|timeline| timeline.grid.is_on));
    rig.click_widget("menu-snap");
    assert_eq!(rig.shell(|shell| shell.open_popup), Some(Popup::Snap));
    rig.click_widget("Bar");
    let grid = rig.timeline(|timeline| timeline.grid);
    assert_eq!(grid.snap, Snap::Bar);
    assert!(grid.is_on);
    assert_eq!(rig.shell(|shell| shell.open_popup), None);
    assert!(rig.cx.debug_bounds("Bar").is_none());
}

#[gpui::test]
fn escape_and_outside_clicks_dismiss_the_snap_popup_without_reaching_the_timeline(
    cx: &mut TestAppContext,
) {
    let mut rig = Rig::new(cx);
    let grid = rig.timeline(|timeline| timeline.grid);
    rig.click_widget("menu-snap");
    assert_eq!(rig.shell(|shell| shell.open_popup), Some(Popup::Snap));
    rig.press("escape", false);
    assert_eq!(rig.shell(|shell| shell.open_popup), None);
    assert_eq!(rig.timeline(|timeline| timeline.grid), grid);

    rig.click_widget("menu-snap");
    assert_eq!(rig.shell(|shell| shell.open_popup), Some(Popup::Snap));
    let ruler = rig.in_seek_strip(2 * BAR);
    rig.click(ruler);
    assert_eq!(rig.shell(|shell| shell.open_popup), None);
    assert_eq!(rig.timeline(|timeline| timeline.grid), grid);
    assert_eq!(rig.playhead(), 0.0);
    rig.click(ruler);
    assert_eq!(rig.playhead(), (2 * BAR) as f64);
}

#[gpui::test]
fn the_metronome_is_audible_in_an_otherwise_silent_project(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let removals = rig.project(|project| {
        project
            .clips()
            .map(|clip| Command::RemoveClip(clip.id))
            .collect()
    });
    rig.cx.update(|_, cx| {
        rig.document.update(cx, |document, cx| {
            document.perform(Command::Batch(removals), cx);
        });
    });
    assert_eq!(rig.project(|project| project.clips().len()), 0);
    rig.click_widget("mute");
    rig.press("space", false);
    assert!(rig.is_playing());
    let silent = rig.advance(600);
    assert!(!silent.is_empty());
    assert!(silent.iter().all(|sample| *sample == 0.0));
    rig.press("k", false);
    assert!(rig.advance(600).iter().any(|sample| sample.abs() > 0.001));
}

#[gpui::test]
fn stop_holds_the_playhead_then_returns_to_the_cycle_start_or_zero(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let from = rig.in_cycle_strip(5 * BAR);
    let to = rig.in_cycle_strip(7 * BAR);
    rig.drag(from, to);
    for (active, return_to) in [(true, 5 * BAR), (false, 0)] {
        assert_eq!(rig.cycle(), (5 * BAR, 7 * BAR, active));
        rig.click_widget("play");
        assert!(rig.is_playing());
        rig.advance(300);
        let stopped_at = rig.playhead();
        assert!(stopped_at > (5 * BAR) as f64);
        rig.click_widget("stop");
        assert!(!rig.is_playing());
        rig.advance(100);
        assert!((rig.playhead() - stopped_at).abs() < 0.01);
        rig.click_widget("stop");
        assert_eq!(rig.playhead(), return_to as f64);
        if active {
            rig.press("c", false);
        }
    }
}

#[gpui::test]
fn hiding_the_browser_while_typing_in_it_gives_the_keys_back(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.click_widget("text-field");
    // As the menu bar does it.
    rig.cx.dispatch_action(ToggleBrowser);
    assert!(!rig.shell(|shell| shell.shows_browser));
    rig.press("space", false);
    assert!(rig.is_playing());
}

#[gpui::test]
fn shift_space_without_a_selection_is_the_same_as_space(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("shift-space", false);
    assert!(rig.is_playing());
    rig.press("shift-space", false);
    assert!(!rig.is_playing());
}

#[gpui::test]
fn a_cycle_drag_that_ends_where_it_began_changes_nothing(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let before = rig.cycle();
    let (from, to) = (rig.in_cycle_strip(6 * BAR), rig.in_cycle_strip(8 * BAR));
    rig.drag_moves(from, to, Modifiers::default());
    rig.cx
        .simulate_mouse_move(from, MouseButton::Left, Modifiers::default());
    rig.cx
        .simulate_mouse_up(from, MouseButton::Left, Modifiers::default());
    assert_eq!(rig.cycle(), before);
}

#[gpui::test]
fn confirming_an_unchanged_value_keeps_the_redo_steps(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let tempo = |rig: &mut Rig| rig.project(|project| project.bpm().get());
    let before = tempo(&mut rig);
    let number = rig.center("lcd-tempo");
    rig.double_click(number);
    rig.enter_text("97.5");
    rig.press("cmd-z", false);
    assert_eq!(tempo(&mut rig), before);
    rig.double_click(number);
    rig.press("enter", false);
    rig.press("cmd-shift-z", false);
    assert_eq!(tempo(&mut rig), 97.5);
}

#[gpui::test]
fn playback_repeats_the_range_drawn_in_the_ruler(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let from = rig.in_cycle_strip(5 * BAR);
    let to = rig.in_cycle_strip(6 * BAR);
    rig.drag(from, to);
    rig.press("space", false);
    assert_eq!(rig.playhead(), (5 * BAR) as f64);
    rig.advance(2_250);
    assert!(((5 * BAR + 470) as f64..(5 * BAR + 500) as f64).contains(&rig.playhead()));
}

#[gpui::test]
fn rounded_locators_span_a_bar_for_a_short_clip(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (track, _) = rig.clip(DRUMS);
    rig.document.update(rig.cx, |document, cx| {
        document.perform(
            Command::Batch(vec![
                Command::RemoveClip(DRUMS),
                Command::AddClip(moss_model::Clip {
                    id: DRUMS,
                    track,
                    start: 0,
                    length: TICKS_PER_QUARTER,
                    content: moss_model::ClipContent::Tone { seed: 0 },
                }),
            ]),
            cx,
        );
    });
    let clip = rig.at(TICKS_PER_QUARTER / 2, 1);
    rig.click(clip);
    rig.press("u", false);
    assert_eq!(rig.cycle(), (0, BAR, true));
}

#[gpui::test]
fn rewind_during_the_first_beat_goes_to_the_previous_bar(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let start = rig.in_seek_strip(2 * BAR);
    rig.click(start);
    rig.press("space", false);
    rig.advance(100);
    assert!(((2 * BAR) as f64..(2 * BAR + TICKS_PER_QUARTER) as f64).contains(&rig.playhead()));
    rig.press(",", false);
    assert_eq!(rig.playhead(), BAR as f64);
}

#[gpui::test]
fn shift_click_seeks_in_empty_space_and_the_lower_ruler_scrubs(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let x = rig.at(2 * BAR, 0).x;
    let bottom = rig.timeline(|timeline| timeline.areas.lanes.bottom());
    rig.cx.simulate_click(
        point(x, bottom - px(2.0)),
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(rig.playhead(), (2 * BAR) as f64);

    let from = rig.in_seek_strip(BAR);
    let to = rig.in_seek_strip(3 * BAR);
    rig.drag(from, to);
    assert_eq!(rig.playhead(), (3 * BAR) as f64);
}

#[gpui::test]
fn an_lcd_tempo_can_be_typed_corrected_and_undone(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let before = rig.project(|project| project.bpm());
    let tempo = rig.center("lcd-tempo");
    rig.double_click(tempo);
    rig.cx.simulate_input("968");
    rig.press("backspace", false);
    rig.press("enter", false);
    assert_eq!(rig.project(|project| project.bpm().get()), 96.0);
    assert!(rig.shell(|shell| shell.entry.is_none()));
    rig.press("cmd-z", false);
    assert_eq!(rig.project(|project| project.bpm()), before);
}

#[gpui::test]
fn dragging_the_lcd_beat_in_seven_eight_steps_by_an_eighth(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let signature = rig.center("lcd-signature");
    rig.double_click(signature);
    rig.enter_text("7/8");

    let beat = rig.center("lcd-beat");
    rig.drag(beat, beat - point(px(0.0), px(5.0)));
    assert_eq!(rig.playhead(), (TICKS_PER_QUARTER / 2) as f64);
}

#[gpui::test]
fn a_new_edit_after_undo_discards_the_old_redo_step(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let original = rig.signatures();
    let signature = rig.center("lcd-signature");
    rig.double_click(signature);
    rig.enter_text("7/8");
    rig.press("cmd-z", false);
    assert_eq!(rig.signatures(), original);

    let signature = rig.center("lcd-signature");
    rig.double_click(signature);
    rig.enter_text("3/4");
    rig.press("cmd-shift-z", false);
    assert_eq!(rig.signatures(), [(0, TimeSignature::new(3, 4).unwrap())]);
}

#[gpui::test]
fn a_right_button_move_cannot_continue_an_lcd_drag(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let from = rig.center("lcd-tempo");
    let to = from - point(px(0.0), px(20.0));
    let before = rig.project(|project| project.bpm());
    rig.cx
        .simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    rig.cx
        .simulate_mouse_move(to, MouseButton::Right, Modifiers::default());
    rig.cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(rig.project(|project| project.bpm()), before);
}

#[gpui::test]
fn dragging_elsewhere_after_releasing_the_zoom_slider_keeps_the_zoom(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let slider = rig.center("zoom-horizontal");
    let scale = |rig: &mut Rig| rig.timeline(|timeline| timeline.viewport.ticks_per_px());
    let before = scale(&mut rig);
    rig.drag(slider, point(px(2_000.0), slider.y));
    let after = scale(&mut rig);
    assert!(after < before);

    let lane = rig.at(100, 1);
    rig.drag(lane, point(px(0.0), lane.y));
    assert_eq!(scale(&mut rig), after);
}

#[gpui::test]
fn dragging_the_lcd_beat_follows_a_new_signature_across_the_bar_line(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.document.update(rig.cx, |document, cx| {
        document.perform(
            Command::SetSignature {
                start: BAR,
                signature: TimeSignature::new(7, 8),
            },
            cx,
        );
    });
    let end_of_bar = rig.in_seek_strip(3 * TICKS_PER_QUARTER);
    rig.click(end_of_bar);

    let beat = rig.center("lcd-beat");
    rig.drag(beat, beat - point(px(0.0), px(10.0)));
    assert_eq!(rig.playhead(), (BAR + TICKS_PER_QUARTER / 2) as f64);
    rig.drag(beat, beat + point(px(0.0), px(10.0)));
    assert_eq!(rig.playhead(), (3 * TICKS_PER_QUARTER) as f64);
    rig.drag(beat, beat + point(px(0.0), px(50.0)));
    assert_eq!(rig.playhead(), 0.0);
}
