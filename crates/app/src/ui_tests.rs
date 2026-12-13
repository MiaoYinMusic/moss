//! Drives the real window with synthetic input. There is no audio device and
//! no plugin involved.

use gpui::{
    Entity, KeyDownEvent, Keystroke, Modifiers, MouseButton, Pixels, Point, ScrollDelta,
    ScrollEvent, TestAppContext, TouchPhase, VisualTestContext, point, prelude::*, px, size,
};
use moss_model::{ClipId, TICKS_PER_BEAT, Ticks, TrackId, demo};

use crate::bind_keys;
use crate::document::Document;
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
        let document = cx.new(|_| Document::new(demo::project(40, 7)));
        let rack = Rack::new(None);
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
        self.cx.read(|cx| {
            let clip = self.document.read(cx).project().clip(id).unwrap();
            (clip.track, clip.start)
        })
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
        let none = Modifiers::default();
        self.cx.simulate_mouse_down(from, MouseButton::Left, none);
        for step in 1..=4 {
            let position = from + (to - from) * (step as f32 / 4.0);
            self.cx
                .simulate_mouse_move(position, MouseButton::Left, none);
        }
        self.cx.simulate_mouse_up(to, MouseButton::Left, none);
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
        self.cx.read(|cx| self.shell.read(cx).is_playing())
    }

    fn is_cycling(&mut self) -> bool {
        self.cx.read(|cx| self.timeline.read(cx).cycle.is_some())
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
    let from = rig.at(start + TICKS_PER_BEAT, 1);
    let to = rig.at(start + 3 * TICKS_PER_BEAT + 10, 3);
    rig.drag(from, to);

    let (track, moved) = rig.clip(DRUMS);
    assert_ne!(track, home);
    assert_eq!(moved, start + 2 * TICKS_PER_BEAT, "snapped to the grid");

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

    rig.cx
        .simulate_click(point(px(100.0), px(66.0)), Modifiers::default());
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
            .read(|cx| rig.timeline.read(cx).areas.ruler.center().y),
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
