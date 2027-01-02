//! Drives the real window with synthetic input. There is no audio device and no
//! real plugin involved.

mod alternative_pictures;
pub(crate) mod alternatives;
mod audio;
pub(crate) mod automation;
mod calls;
#[cfg(not(target_os = "macos"))]
mod ctrl_drags;
mod drums;
mod dynamics;
mod eq;
mod favorites;
mod fields;
mod file_drag;
mod freeze;
mod gain;
mod global_tracks;
#[cfg(target_os = "linux")]
mod held_keys;
mod loops;
mod lower_area;
mod menus;
mod midi_light;
mod new_track;
mod project_audio;
mod question;
mod region_drags;
mod ruler_zoom;
mod sampler_keys;
mod six_eight;
mod stack_dialog;
mod stacks;
mod takes;
mod title_row;
mod together;
mod use_mine;
mod wave_presets;
mod wave_synth;
pub(crate) mod zoom;

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Entity, KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    Point, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, VisualTestContext, point,
    prelude::*, px, size,
};
use moss_project_model::{
    ClipId, ClipTarget, Project, TICKS_PER_QUARTER, TICKS_PER_SHOWN_TICK, TICKS_PER_WHOLE, Ticks,
    TimeSignature, TrackId, TrackKind, demo,
};
use moss_project_session::{Job, JobKind, Session, SharingStatus, Silence, Transport};

use crate::application::{MIN_WINDOW, WINDOW};
use crate::commands::{TogglePianoRoll, bind_keys, listen};
use crate::menus::Popup;
use crate::presenters::devices::SessionDevices;
use crate::presenters::library::Library;
use crate::presenters::support;
use crate::presenters::together::{Me, Together};
use crate::project_window::ProjectWindow;
use crate::project_window::bounce_dialog::BounceDialog;
use crate::project_window::control_bar_input::Subject;
use crate::project_window::layout::{
    BELOW_TITLE_ROW, INSPECTOR_WIDTH, MENUS_HEIGHT, SIDE_WIDTH, Side,
};
use crate::project_window::workspace::{Command, Workspace};
use crate::settings_window::{self, SettingsWindow};
use crate::timeline::Timeline;
use crate::timeline::global_tracks::GlobalTrack;
use crate::timeline::grid::Snap;
use crate::timeline::paint::clip_title_bottom;
use crate::timeline::ruler::Locators;
use crate::timeline::viewport::Viewport;

struct Rig<'a> {
    document: Entity<Workspace>,
    timeline: Entity<Timeline>,
    shell: Entity<ProjectWindow>,
    cx: &'a mut VisualTestContext,
    _closing: Closing,
    /// The profile, the keyboards and the fake plugins.
    parts: support::Rig,
    /// The menus follow it as long as it is there.
    _library: Library,
}

/// GPUI keeps the window of a test until the process ends. So nothing else closes the project,
/// and its temporary folder would stay.
struct Closing(TestAppContext, Entity<Workspace>);

impl Drop for Closing {
    fn drop(&mut self) {
        let Self(cx, document) = self;
        if !std::thread::panicking() {
            let _ = cx.update(|cx| document.update(cx, |w, _| w.close()));
        }
    }
}

impl<'a> Rig<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        let parts = support::Rig::without_project("window");
        let session = Session::with_editor(demo::editor(40, 7), parts.setup()).unwrap();
        Self::with(session, parts, cx)
    }

    fn with(session: Session, parts: support::Rig, cx: &'a mut TestAppContext) -> Self {
        Self::with_window(session, parts, None, cx)
    }

    /// The window of a person whose project is closed.
    fn open(parts: support::Rig, cx: &'a mut TestAppContext) -> Self {
        let (session, _) = Session::open(&parts.song(), parts.setup()).unwrap();
        Self::with(session, parts, cx)
    }

    fn close_and_reopen(&mut self) -> Session {
        let shell = self.shell.clone();
        let document = self.document.clone();
        self.cx.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.put_away(window, cx));
            assert_eq!(document.update(cx, |w, _| w.close()).unwrap(), None);
            window.remove_window();
        });
        let (session, _) = Session::open(&self.parts.song(), self.parts.setup()).unwrap();
        session
    }

    fn with_punch(range: (Ticks, Ticks), cx: &'a mut TestAppContext) -> Self {
        let parts = support::Rig::without_project("window");
        let session = Session::with_editor(demo::editor(40, 7), parts.setup()).unwrap();
        let saved = crate::project_window::layout::SavedWindow {
            punch: Some(range),
            punch_is_on: true,
            ..Default::default()
        };
        Self::with_window(session, parts, Some(saved), cx)
    }

    fn with_window(
        session: Session,
        parts: support::Rig,
        saved: Option<crate::project_window::layout::SavedWindow>,
        cx: &'a mut TestAppContext,
    ) -> Self {
        let document = cx.new(|_| Workspace::demo(session));
        let closing = Closing(cx.clone(), document.clone());
        let library = cx.update(|cx| {
            bind_keys(cx);
            listen(cx);
            let devices = SessionDevices::new(parts.profile.clone(), parts.keyboards.clone());
            devices.attach(&document);
            settings_window::install(parts.folder().into(), Rc::new(devices), cx);
            crate::favorites::install(parts.profile.clone(), cx);
            crate::effect_panel::install_presets(&parts.profile, cx);
            Library::new(Rc::default(), cx)
        });
        let (shell, cx) = cx.add_window_view(|window, cx| {
            ProjectWindow::new(document.clone(), &library, saved, None, window, cx)
        });
        cx.simulate_resize(WINDOW);
        Self {
            document,
            timeline: cx.read(|cx| shell.read(cx).timeline.clone()),
            shell,
            cx,
            _closing: closing,
            parts,
            _library: library,
        }
    }

    /// What the window does every 10 ms.
    fn tick(&mut self) {
        let shell = self.shell.clone();
        self.cx
            .update(|window, cx| shell.update(cx, |shell, cx| shell.tick(window, cx)));
        self.cx.run_until_parked();
    }

    /// The demo does this first, and until then something takes time.
    fn look_for_sounds(&mut self) {
        let started = std::time::Instant::now();
        for is_idle in [false, true] {
            while self.shell(|shell| shell.jobs.is_idle()) != is_idle {
                assert!(started.elapsed() < support::LIMIT);
                self.tick();
            }
        }
    }

    fn transport(&self) -> Transport {
        self.cx
            .read(|cx| self.document.read(cx).session().transport().clone())
    }

    fn selected(&self) -> Vec<ClipId> {
        self.cx
            .read(|cx| self.document.read(cx).selection().regions.clone())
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

    fn shell<R>(&mut self, read: impl FnOnce(&ProjectWindow) -> R) -> R {
        self.cx.read(|cx| read(self.shell.read(cx)))
    }

    /// Window position of a time and track.
    fn at(&mut self, tick: Ticks, row: usize) -> Point<Pixels> {
        self.cx.read(|cx| {
            let timeline = self.timeline.read(cx);
            timeline.areas.lanes.origin
                + point(
                    px(timeline.viewport.x_of(tick as f64)),
                    px(timeline.y_of_row(row) + 40.0),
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

    fn click_and_draw(&mut self, selector: &'static str) {
        self.click_widget(selector);
        self.frames();
    }

    fn is_shown(&mut self, selector: &'static str) -> bool {
        self.cx.debug_bounds(selector).is_some()
    }

    /// What is there gets selected, and its menu opens once that is drawn.
    fn right_click(&mut self, position: Point<Pixels>) {
        let none = Modifiers::default();
        self.cx
            .simulate_mouse_down(position, MouseButton::Right, none);
        self.cx
            .simulate_mouse_up(position, MouseButton::Right, none);
        self.frames();
    }

    fn frames(&mut self) {
        for _ in 0..2 {
            self.cx.update(|window, cx| window.simulate_next_frame(cx));
            self.cx.run_until_parked();
        }
    }

    fn double_click(&mut self, position: Point<Pixels>) {
        self.click(position);
        self.second_click(position);
    }

    fn second_click(&mut self, position: Point<Pixels>) {
        self.second_click_with(position, Modifiers::default());
    }

    fn second_click_with(&mut self, position: Point<Pixels>, modifiers: Modifiers) {
        self.cx.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            modifiers,
            click_count: 2,
            first_mouse: false,
        });
        self.cx.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            modifiers,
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
        self.global(GlobalTrack::Signature, tick) - point(px(0.), px(10.))
    }

    fn in_seek_strip(&mut self, tick: Ticks) -> Point<Pixels> {
        let x = self.at(tick, 0).x;
        point(x, self.timeline(|timeline| timeline.areas.seek.center().y))
    }

    fn advance(&mut self, millis: u64) -> Vec<f32> {
        let time = Duration::from_millis(millis);
        let heard = self
            .document
            .update(self.cx, |document, _| document.session_mut().advance(time));
        self.tick();
        heard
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
            keystroke: crate::commands::pressed_keystroke(key),
            is_held,
            prefer_character_input: false,
        });
    }

    fn is_playing(&mut self) -> bool {
        self.transport().playing
    }

    fn is_cycling(&mut self) -> bool {
        self.transport().cycle_is_on
    }

    fn playhead(&mut self) -> f64 {
        self.cx
            .read(|cx| self.document.read(cx).session().playhead())
    }

    fn cycle(&mut self) -> (Ticks, Ticks, bool) {
        let transport = self.transport();
        let (start, end) = transport.cycle.unwrap();
        (start, end, transport.cycle_is_on)
    }

    /// Window position of a time at the top of the ruler.
    fn in_cycle_strip(&mut self, tick: Ticks) -> Point<Pixels> {
        let x = self.at(tick, 0).x;
        let y = self
            .cx
            .read(|cx| self.timeline.read(cx).areas.cycle.center().y);
        point(x, y)
    }

    fn in_punch_strip(&mut self, tick: Ticks) -> Point<Pixels> {
        let x = self.at(tick, 0).x;
        point(x, self.timeline(|t| t.areas.punch.center().y))
    }

    /// Starts typing in a text field: the tempo in the LCD.
    fn edit_tempo(&mut self) {
        let tempo = self.center("lcd-tempo");
        self.double_click(tempo);
        self.cx
            .simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    }

    fn typed(&mut self) -> String {
        self.cx.read(|cx| {
            let entry = self.shell.read(cx).entry.as_ref().unwrap();
            entry.field.read(cx).text().to_owned()
        })
    }

    fn view(&mut self) -> Viewport {
        self.timeline(|t| t.viewport)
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

pub(crate) const MOUSE_COMMAND: Modifiers = Modifiers {
    platform: cfg!(target_os = "macos"),
    control: cfg!(not(target_os = "macos")),
    ..zoom::NONE
};

/// Exercise the Mac's Control-click fallback or the PC's ordinary context click.
pub(crate) fn context_click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    if cfg!(target_os = "macos") {
        cx.simulate_click(at, Modifiers::control());
    } else {
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    }
}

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

    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-z"));
    assert_eq!(rig.clip(DRUMS), (home, start));
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-shift-z"));
    assert_eq!(rig.clip(DRUMS), (track, moved));
}

#[gpui::test]
fn a_drag_continues_outside_the_window_and_stops_at_the_start(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (track, start) = rig.clip(DRUMS);
    let from = rig.at(start + 100 * T, 1);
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
    let from = rig.at(before.1 + 100 * T, 1);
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
    let from = rig.at(before.1 + 100 * T, 1);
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
    let (from, to) = (rig.at(start + 100 * T, 0), rig.at(start + 2_020 * T, 4));
    rig.drag(from, to);
    assert_eq!(rig.clip(MIDI), (track, start + 1_920 * T));
}

#[gpui::test]
fn control_option_scroll_zooms_around_the_pointer(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let pointer = rig.at(20_000 * T, 2);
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
fn shortcuts_type_into_a_text_field_instead(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let before = rig.clip(DRUMS);
    let from = rig.at(before.1 + 100 * T, 1);
    rig.drag(from, from + point(px(200.0), px(0.0)));
    let moved = rig.clip(DRUMS);

    rig.edit_tempo();
    rig.cx.simulate_keystrokes(&crate::commands::pressed(
        "ctrl-alt-cmd-p ctrl-alt-cmd-i ctrl-alt-cmd-o",
    ));
    assert_eq!(rig.transport().punch, None);
    rig.cx.simulate_input("o c");
    assert!(!rig.is_playing() && !rig.is_cycling());
    rig.cx.simulate_keystrokes("backspace backspace");
    assert_eq!(rig.typed(), "o");
    // Undo must not reach the project from here.
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-z"));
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
    let clip = rig.at(start + 100 * T, 1);
    rig.cx.simulate_click(clip, Modifiers::default());
    let edge = rig.at(start, 1);
    let scale = |rig: &mut Rig| {
        rig.cx
            .read(|cx| rig.timeline.read(cx).viewport.ticks_per_px())
    };
    let before = scale(&mut rig);
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-right"));
    assert!(scale(&mut rig) < before);
    assert!((rig.at(start, 1).x - edge.x).abs() < px(0.5));
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-left"));
    assert!((scale(&mut rig) - before).abs() < 1e-9);
}

#[gpui::test]
fn a_click_on_empty_space_only_deselects(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let selected = |rig: &mut Rig| rig.selected().first().copied();
    let clip = rig.at(100 * T, 1);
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
    let empty = rig.at(100 * T, 1) + point(px(0.0), px(2_000.0));
    let bottom = rig.cx.read(|cx| rig.timeline.read(cx).areas.lanes.bottom());
    rig.cx
        .simulate_click(point(empty.x, bottom - px(2.0)), Modifiers::default());
    assert_eq!(selected(&mut rig), None);
}

#[gpui::test]
fn backspace_deletes_the_selected_clip(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let position = rig.at(100 * T, 1);
    rig.cx.simulate_click(position, Modifiers::default());
    rig.cx.simulate_keystrokes("backspace");
    let count = |rig: &mut Rig| {
        rig.cx
            .read(|cx| rig.document.read(cx).project().clips().len())
    };
    assert_eq!(count(&mut rig), 39);
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-z"));
    assert_eq!(count(&mut rig), 40);
}

const BAR: Ticks = TICKS_PER_WHOLE;
const T: Ticks = TICKS_PER_SHOWN_TICK;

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
fn autopunch_shares_the_ruler_without_moving_the_tracks(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let before = r.timeline(|t| t.areas);
    assert_eq!(before.cycle.size.height, px(16.));
    assert_eq!(before.seek.size.height, px(22.));
    let here = r.in_seek_strip(BAR + BAR / 4);
    r.click(here);
    r.click_widget("autopunch");
    let range = Some((2 * BAR, 3 * BAR));
    assert_eq!(r.transport().active_punch(), range);
    let on = r.timeline(|t| t.areas);
    assert_eq!(on.cycle.size.height, px(12.));
    assert_eq!(on.punch.size.height, px(10.));
    assert_eq!(on.seek.size.height, px(16.));
    assert_eq!(on.lanes, before.lanes);

    let toggle = Modifiers {
        alt: true,
        ..MOUSE_COMMAND
    };
    for (at, on) in [
        (r.in_punch_strip(2 * BAR), false),
        (r.in_cycle_strip(BAR), true),
        (r.in_seek_strip(0), false),
    ] {
        r.cx.simulate_click(at, toggle);
        assert_eq!(r.transport().punch_is_on, on);
    }
    assert_eq!(r.transport().punch, range);
    assert_eq!(r.cycle(), (0, 4 * BAR, false));
    assert_eq!(r.playhead(), (BAR + BAR / 4) as f64);
    assert_eq!(r.timeline(|t| t.areas.seek), before.seek);
    r.press("ctrl-alt-cmd-p", false);
    assert_eq!(r.transport().active_punch(), range);
}

#[gpui::test]
fn punch_locators_use_the_playhead_and_carry_the_other_end_past_it(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let at = 2 * BAR + 123 * T;
    r.document.update(r.cx, |w, _| w.session_mut().seek(at - 1));
    r.press("ctrl-alt-cmd-i", false);
    assert_eq!(r.transport().active_punch(), Some((at, at + BAR)));
    r.press("ctrl-alt-cmd-p", false);
    assert!(!r.transport().punch_is_on);
    r.press("ctrl-alt-cmd-o", false);
    assert_eq!(r.transport().active_punch(), Some((at - BAR, at)));
    let end = r.in_seek_strip(4 * BAR);
    r.click(end);
    r.press("ctrl-alt-cmd-o", false);
    assert_eq!(r.transport().active_punch(), Some((at - BAR, 4 * BAR)));
    r.press("ctrl-alt-cmd-i", false);
    assert_eq!(r.transport().active_punch(), Some((4 * BAR, 9 * BAR - at)));
    // The song has no room for the whole length on the left of the playhead.
    let end = r.in_seek_strip(BAR / 2);
    r.click(end);
    r.press("ctrl-alt-cmd-o", false);
    assert_eq!(r.transport().active_punch(), Some((0, BAR / 2)));
}

#[gpui::test]
fn drawing_moving_and_resizing_a_punch_leaves_the_cycle_alone(cx: &mut TestAppContext) {
    let mut r = Rig::with_punch((BAR, 2 * BAR), cx);
    assert_eq!(r.transport().active_punch(), Some((BAR, 2 * BAR)));
    let a = r.in_punch_strip(3 * BAR + 120 * T);
    let b = r.in_punch_strip(5 * BAR);
    r.drag(a, b);
    assert_eq!(r.transport().active_punch(), Some((3 * BAR, 5 * BAR)));
    let middle = r.in_punch_strip(4 * BAR);
    r.click(middle);
    assert_eq!(r.transport().active_punch(), Some((3 * BAR, 5 * BAR)));
    r.drag(middle, b);
    assert_eq!(r.transport().active_punch(), Some((4 * BAR, 6 * BAR)));
    r.drag(middle + point(px(2.), px(0.)), a);
    assert_eq!(r.transport().active_punch(), Some((3 * BAR, 6 * BAR)));
    // It stays under the pointer where it was taken.
    let inside = point(px(2.), px(0.));
    let right = r.in_punch_strip(6 * BAR) - inside;
    let end = 5 * BAR + 123 * T;
    let to = r.in_punch_strip(end) - inside;
    let fine = Modifiers {
        control: true,
        shift: true,
        ..Modifiers::default()
    };
    r.drag_moves(right, to, fine);
    r.cx.simulate_mouse_up(to, MouseButton::Left, fine);
    assert_eq!(r.transport().active_punch(), Some((3 * BAR, end)));
    let to = r.in_punch_strip(2 * BAR);
    r.cx.simulate_click(to, Modifiers::shift());
    assert_eq!(r.transport().active_punch(), Some((2 * BAR, end)));
    assert_eq!(r.cycle(), (0, 4 * BAR, false));
}

#[gpui::test]
fn a_bad_saved_punch_is_ignored_and_the_ruler_follows_the_session(cx: &mut TestAppContext) {
    let mut r = Rig::with_punch((0, T - 1), cx);
    assert_eq!(r.transport().punch, None);
    assert!(!r.transport().punch_is_on);
    assert!(
        r.document
            .read_with(r.cx, |w, _| w.notices.banner().is_none())
    );
    let range = Some((BAR, 3 * BAR));
    r.document.update(r.cx, |w, _| {
        w.session_mut().set_punch(range, true).unwrap();
    });
    r.tick();
    r.frames();
    assert_eq!(r.timeline(|t| t.areas.punch.size.height), px(10.));
    let (a, b) = (r.in_punch_strip(2 * BAR), r.in_punch_strip(4 * BAR));
    r.drag_moves(a, b, Modifiers::default());
    r.document.update(r.cx, |w, _| {
        w.session_mut().set_punch(None, false).unwrap();
    });
    r.tick();
    r.frames();
    r.cx.simulate_mouse_up(b, MouseButton::Left, Modifiers::default());
    assert_eq!(r.transport().punch, range);
    assert_eq!(r.timeline(|t| t.areas.punch.size.height), px(0.));
}

#[gpui::test]
fn only_a_visible_punch_extends_the_timeline(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let end = r.timeline.update(r.cx, |t, cx| t.extent(cx).end);
    for on in [false, true, false] {
        r.document.update(r.cx, |w, _| {
            w.session_mut()
                .set_punch(Some((end, end + BAR)), on)
                .unwrap();
        });
        r.tick();
        r.frames();
        let shown = r.timeline.update(r.cx, |t, cx| t.extent(cx).end);
        assert_eq!(shown, if on { end + BAR } else { end });
    }
}

#[gpui::test]
fn undo_cancels_a_recording_waiting_for_punch_in(cx: &mut TestAppContext) {
    let mut r = Rig::with_punch((BAR, 2 * BAR), cx);
    r.document.update(r.cx, |w, cx| {
        w.session_mut().use_offline_input(1);
        w.select_track(TrackId::from_raw(2), cx);
    });
    r.press("r", false);
    r.tick();
    r.frames();
    assert!(r.transport().recording);
    r.document.read_with(r.cx, |w, _| {
        let session = w.session();
        assert!(session.recording().is_empty());
        let edits = moss_project_model::UndoScope::Edits;
        assert!(session.editor().undo_label(edits).is_none());
    });
    r.press("cmd-z", false);
    assert!(!r.transport().recording);
}

#[gpui::test]
fn a_punch_drag_while_recording_is_refused_once(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.document.update(r.cx, |w, cx| {
        w.session_mut().use_offline_input(1);
        w.select_track(TrackId::from_raw(2), cx);
    });
    r.press("ctrl-alt-cmd-p", false);
    r.press("r", false);
    assert!(r.transport().recording);
    let (a, b) = (r.in_punch_strip(3 * BAR), r.in_punch_strip(4 * BAR));
    r.drag_moves(a, b, Modifiers::default());
    let notice = |r: &Rig| {
        r.cx.read(|cx| r.document.read(cx).notices.banner().cloned())
    };
    let refused = notice(&r).unwrap();
    assert_eq!(
        refused.text.as_ref(),
        "Stop recording first, and then change Autopunch."
    );
    r.document.update(r.cx, Workspace::dismiss_notice);
    r.cx.simulate_mouse_move(a, MouseButton::Left, Modifiers::default());
    r.cx.simulate_mouse_up(a, MouseButton::Left, Modifiers::default());
    assert!(notice(&r).is_none());
    assert_eq!(r.transport().active_punch(), Some((BAR, 2 * BAR)));
    assert!(r.transport().recording);
    r.press("cmd-.", false);
}

#[gpui::test]
fn a_recording_ends_the_drawing_of_a_punch_range(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.document.update(r.cx, |w, cx| {
        w.session_mut().use_offline_input(1);
        w.select_track(TrackId::from_raw(2), cx);
    });
    r.press("ctrl-alt-cmd-p", false);
    let range = Some((BAR, 2 * BAR));
    assert_eq!(r.transport().active_punch(), range);
    let (a, b) = (r.in_punch_strip(3 * BAR), r.in_punch_strip(5 * BAR));
    r.drag_moves(a, b, Modifiers::default());
    assert!(r.timeline(|t| t.gesture.is_some()));
    r.press("r", false);
    r.tick();
    r.frames();
    assert!(r.transport().recording);
    assert!(
        r.timeline(|t| t.gesture.is_none()),
        "the ruler shows the new range"
    );

    // What the hand still does changes nothing, and nobody has to hear of it.
    r.cx.simulate_mouse_move(a, MouseButton::Left, Modifiers::default());
    r.cx.simulate_mouse_up(a, MouseButton::Left, Modifiers::default());
    assert_eq!(r.transport().active_punch(), range);
    let notices = |r: &Rig| {
        r.cx.read(|cx| r.document.read(cx).notices.banner().cloned())
    };
    assert!(notices(&r).is_none());
    assert!(r.transport().recording);
    r.press("cmd-.", false);
}

#[gpui::test]
fn locators_follow_the_selected_clip(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let before = rig.cycle();
    rig.press("u", false);
    assert_eq!(rig.cycle(), before, "nothing is selected");
    let (_, start) = rig.clip(DRUMS);
    let clip = rig.at(start + 100 * T, 1);
    rig.cx.simulate_click(clip, Modifiers::default());
    let end = rig
        .cx
        .read(|cx| rig.document.read(cx).project().clip(DRUMS).unwrap().end());
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-u"));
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
                rig.document.read(cx).session().transport().metronome,
                shell.layout.inspector,
                timeline.globals.is_shown,
                timeline.catch,
                timeline.grid.is_on,
            ]
        })
    };
    let before = state(&mut rig);
    rig.edit_tempo();
    rig.cx.simulate_input("kig`");
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-g"));
    assert_eq!(state(&mut rig), before);
    rig.cx.simulate_keystrokes("escape");
    for key in ["k", "i", "g", "`"] {
        rig.press(key, false);
    }
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-g"));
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
fn a_slip_on_the_cycle_off_the_grid_keeps_the_range(cx: &mut TestAppContext) {
    let (start, end) = (BAR + 100 * T, 4 * BAR + 100 * T);
    for part in ["start", "middle", "end"] {
        let mut cx = cx.clone();
        let mut rig = Rig::new(&mut cx);
        rig.document.update(rig.cx, |w, _| {
            w.session_mut().set_cycle(Some((start, end)), false);
        });
        rig.tick();
        let inside = point(px(2.), px(0.));
        let from = match part {
            "start" => rig.in_cycle_strip(start) + inside,
            "middle" => rig.in_cycle_strip((start + end) / 2),
            _ => rig.in_cycle_strip(end) - inside,
        };
        // It is a click, and those switch it on and off.
        rig.drag(from, from + point(px(2.), px(3.)));
        assert_eq!(rig.cycle(), (start, end, true), "{part}");

        global_tracks::check_small_time_drags(&mut rig, from, |r| match part {
            "end" => r.cycle().1,
            _ => r.cycle().0,
        });
        let (now_start, now_end, _) = rig.cycle();
        match part {
            "start" => assert_eq!(now_end, end),
            "middle" => assert_eq!(now_end - now_start, end - start),
            _ => assert_eq!(now_start, start),
        }
    }
}

#[gpui::test]
fn moving_a_cycle_keeps_a_length_changed_during_the_drag(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("c", false);
    let middle = r.in_cycle_strip(2 * BAR);
    let to = r.in_cycle_strip(3 * BAR);
    let none = Modifiers::default();
    r.cx.simulate_mouse_down(middle, MouseButton::Left, none);
    r.document.update(r.cx, |w, _| {
        w.session_mut().set_cycle(Some((0, 5 * BAR)), true);
    });
    r.tick();
    r.cx.simulate_mouse_move(to, MouseButton::Left, none);
    r.cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(r.cycle(), (BAR, 6 * BAR, true));
}

#[gpui::test]
fn a_cycle_thinner_than_a_pixel_is_there_on_every_display(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    for scale in [1., 1.25, 1.5, 2.] {
        let window = rig.cx.window_handle();
        rig.cx.simulate_window_scale_factor_change(window, scale);
        rig.cx.run_until_parked();
        for step in 0..16 {
            let start = (400 + 17 * step) * BAR / 100;
            let cycle = Locators {
                start,
                end: start + TICKS_PER_QUARTER,
                is_on: true,
            };
            rig.timeline.update(rig.cx, |timeline, cx| {
                let extent = timeline.extent(cx);
                timeline.viewport.zoom_at(0., 1e-9, extent);
                timeline.set_cycle(cycle, cx);
            });
            rig.cx.run_until_parked();
            let strip = rig.timeline(|timeline| timeline.areas.cycle);
            let is_there = rig.cx.update(|window, _| {
                window.painted_quads().iter().any(|quad| {
                    let bounds = quad.bounds.map(|v| px(v.0 / scale));
                    quad.background.as_solid() == Some(crate::widgets::theme::cycle())
                        && strip.contains(&bounds.center())
                        && quad.bounds.size.width.0 >= 1.
                        && quad.bounds.size.height.0 >= 1.
                })
            });
            assert!(is_there, "at {scale}, step {step}");
        }
    }
}

/// A project with one more track, whose regions have a note of a sixteenth each. They
/// are `(start, length, note)`, and the note counts from the start of its region.
fn with_sixteenths(
    regions: impl Iterator<Item = (Ticks, Ticks, Ticks)>,
    cx: &mut TestAppContext,
) -> (Rig<'_>, TrackId) {
    let parts = support::Rig::without_project("window");
    let session = Session::with_editor(demo::editor(2, 7), parts.setup()).unwrap();
    let rig = Rig::with(session, parts, cx);
    let track = rig.document.update(rig.cx, |w, cx| {
        let track = w.edit(cx, |e| {
            let track = e.add_track(TrackKind::Instrument, "Sixteenths", None)?;
            for (start, length, note) in regions {
                let clip = e.add_midi_clip(track, start, length, "")?;
                let clip = e.project().clip(clip).unwrap().clone();
                let note = moss_project_model::NewNote {
                    start: clip.source_start + note,
                    length: BAR / 16,
                    key: 60,
                    velocity: 100,
                    hold: Default::default(),
                };
                e.add_notes(clip.source, &[note])?;
            }
            Ok(track)
        });
        track.unwrap()
    });
    (rig, track)
}

/// The right edges of the notes of this track, and where `ticks` lie, in whole pixels.
fn notes_and_places(
    rig: &mut Rig,
    track: TrackId,
    scale: f32,
    points_for_a_bar: f64,
    ticks: impl Iterator<Item = Ticks>,
) -> [Vec<f32>; 2] {
    let window = rig.cx.window_handle();
    rig.cx.simulate_window_scale_factor_change(window, scale);
    rig.cx.run_until_parked();
    rig.timeline.update(rig.cx, |timeline, cx| {
        let extent = timeline.extent(cx);
        let factor = timeline.viewport.ticks_per_px() * points_for_a_bar / BAR as f64;
        timeline.viewport.zoom_at(0., factor, extent);
        timeline.viewport.pan(0., -1e6, extent);
        cx.notify();
    });
    rig.cx.run_until_parked();
    let (row, ink) = rig.project(|project| {
        let tracks = project.tracks_in_order();
        let row = tracks.iter().position(|it| it.id == track).unwrap();
        let colors = crate::timeline::paint::colors(tracks[row].created, None, false);
        (row, colors.wave)
    });
    let (lane, places) = rig.timeline(|timeline| {
        let left = timeline.areas.lanes.left();
        let places = ticks.map(|tick| left + px(timeline.viewport.x_of(tick as f64)));
        (timeline.lane_bounds(row), places.collect::<Vec<_>>())
    });
    rig.cx.update(|window, _| {
        let quads = window.painted_quads();
        let notes = quads.iter().filter(|quad| {
            let bounds = quad.bounds.map(|v| px(v.0 / scale));
            quad.background.as_solid() == Some(ink) && lane.contains(&bounds.center())
        });
        let places = places.iter().map(|&x| window.pixel_snap(x) * scale);
        [
            notes.map(|quad| quad.bounds.right().0).collect(),
            places.map(|x| f32::from(x).round()).collect(),
        ]
    })
}

#[gpui::test]
fn a_note_at_the_end_of_its_region_is_there_and_not_beside_it(cx: &mut TestAppContext) {
    // So that they end everywhere between two pixels.
    let starts = (0..60).map(|i| i * 337 * BAR / 100);
    let regions = starts
        .clone()
        .map(|start| (start, 2 * BAR, 2 * BAR - BAR / 16));
    let (mut rig, track) = with_sixteenths(regions, cx);
    for scale in [1., 1.25, 1.5, 2.] {
        for zoom in [2., 4.] {
            let ends = starts.clone().map(|start| start + 2 * BAR);
            let [notes, ends] = notes_and_places(&mut rig, track, scale, zoom, ends);
            assert_eq!(notes, ends, "at {scale}, {zoom} points for a bar");
        }
    }
}

/// A pixel between two others can be lost, if its edges are no exact numbers.
#[gpui::test]
fn each_short_note_of_a_song_is_there_on_every_display(cx: &mut TestAppContext) {
    let regions = (0..200).map(|i| (i * 2 * BAR, 2 * BAR, 0));
    let (mut rig, track) = with_sixteenths(regions, cx);
    for scale in [1., 1.1, 1.25, 1.5, 1.75, 2.] {
        let [notes, _] = notes_and_places(&mut rig, track, scale, 1.5, std::iter::empty());
        assert_eq!(notes.len(), 200, "at {scale}");
    }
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
    let from = rig.at(start + 120 * T, 1);
    let control = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    let control_shift = Modifiers {
        shift: true,
        ..control
    };
    for (offset, modifiers, expected) in [
        (1_287 * T, Modifiers::default(), 960 * T),
        (1_287 * T, control, 1_200 * T),
        (1_287 * T, control_shift, 1_287 * T),
    ] {
        let to = rig.at(start + 120 * T + offset, 1);
        rig.drag_moves(from, to, modifiers);
        rig.cx
            .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        assert_eq!(rig.clip(DRUMS), (track, start + expected), "{modifiers:?}");
        rig.press("cmd-z", false);
    }

    rig.press("cmd-g", false);
    let to = rig.at(start + (120 + 1_413) * T, 1);
    rig.drag(from, to);
    assert_eq!(rig.clip(DRUMS), (track, start + 1_413 * T));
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
    let position = rig.at(100 * T, 1);
    rig.click(position);
    assert_eq!(rig.selected().first().copied(), Some(DRUMS));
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
    assert_eq!(rig.selected().first().copied(), None);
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
    let position = rig.at(start + 100 * T, 1);
    rig.click(position);
    assert_eq!(rig.selected().first().copied(), Some(later_drums));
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
    let clips: Vec<_> = rig.project(|project| project.clips().map(|clip| clip.id).collect());
    rig.cx.update(|_, cx| {
        rig.document.update(cx, |document, cx| {
            document.edit(cx, |editor| editor.delete_clips(&clips));
        });
    });
    assert_eq!(rig.project(|project| project.clips().len()), 0);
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
fn closing_the_piano_roll_while_it_has_the_focus_gives_the_keys_back(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("p", false);
    // As the menu bar does it.
    rig.cx.dispatch_action(TogglePianoRoll);
    assert_eq!(rig.shell(|shell| shell.layout.lower), None);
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
    assert!(((5 * BAR + 470 * T) as f64..(5 * BAR + 500 * T) as f64).contains(&rig.playhead()));
}

#[gpui::test]
fn rounded_locators_span_a_bar_for_a_short_clip(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (track, _) = rig.clip(DRUMS);
    rig.document.update(rig.cx, |document, cx| {
        document.edit(cx, |editor| {
            let (clip, start) = (DRUMS, 0);
            editor.move_clips(&[ClipTarget { clip, track, start }])?;
            editor.trim_right(&[(clip, TICKS_PER_QUARTER)])
        });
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

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_drag_extends_the_region_selection_without_moving_the_playhead(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let midi = r.at(BAR / 4, 0);
    r.click(midi);
    let drums = r.at(BAR / 4, 1);
    let bottom = r.timeline(|t| t.areas.lanes.bottom()) - px(2.);
    let empty = point(drums.x + px(15.), bottom);
    let control = Modifiers::control();
    r.cx.simulate_click(empty, control);
    assert_eq!(r.selected(), [MIDI]);
    assert_eq!(r.playhead(), 0.);
    r.modified_drag(empty, drums, control);
    assert!(r.selected().contains(&MIDI) && r.selected().contains(&DRUMS));
    assert_eq!(r.playhead(), 0.);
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

    let lane = rig.at(100 * T, 1);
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

impl Rig<'_> {
    fn header(&mut self, row: usize, x: f32, y: f32) -> Point<Pixels> {
        self.timeline(|t| t.areas.headers.origin + point(px(x), px(t.y_of_row(row) + y)))
    }

    fn tracks(&self) -> Vec<TrackId> {
        self.cx
            .read(|cx| self.document.read(cx).session().selected_tracks())
    }

    fn pick(&mut self, row: usize, modifiers: Modifiers) {
        let p = self.header(
            row,
            40.,
            self.cx
                .read(|cx| self.timeline.read(cx).viewport.track_height())
                / 2.,
        );
        self.cx.simulate_click(p, modifiers);
        self.frames();
    }

    fn selected_track(&self) -> TrackId {
        self.cx
            .read(|cx| self.document.read(cx).selection().track.unwrap())
    }

    fn state(&self, id: TrackId) -> crate::project_window::workspace::TrackState {
        self.cx.read(|cx| self.document.read(cx).track_state(id))
    }

    fn silence(&self, id: TrackId) -> Option<Silence> {
        (self.cx).read(|cx| self.document.read(cx).session().silence(id))
    }

    fn modified_drag(&mut self, from: Point<Pixels>, to: Point<Pixels>, m: Modifiers) {
        self.cx.simulate_mouse_down(from, MouseButton::Left, m);
        self.cx.simulate_mouse_move(to, MouseButton::Left, m);
        self.cx.simulate_mouse_up(to, MouseButton::Left, m);
    }
}

#[gpui::test]
fn track_order_with_a_bus_compact_headers_and_scrolling(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let [a, b] = [2, 3].map(TrackId::from_raw);
    let bus = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            let bus = e.add_track(TrackKind::Bus, "Room", Some(a))?;
            e.show_in_tracks(&[bus], true)?;
            for _ in 0..24 {
                e.add_track(TrackKind::Audio, "", None)?;
            }
            Ok(bus)
        })
        .unwrap()
    });
    r.tick();
    for _ in 0..5 {
        r.press("cmd-up", false);
    }
    assert!(r.timeline(|t| t.viewport.track_height() < 48.));
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    r.pick(1, Default::default());
    r.pick(3, shift);
    assert_eq!(r.tracks(), [a, bus, b]);
    let p = r.header(2, 40., 10.);
    r.scroll(p, point(px(0.), px(-160.)), Default::default());
    r.frames();
    assert!(r.timeline(|t| t.y_of_row(0) < 0.));
    let row = r.timeline(|t| t.row_at(60.).unwrap());
    r.pick(row, shift);
    assert_eq!(r.selected_track(), a);
    assert_eq!(r.tracks().len(), row);
    r.press("x", false);
    r.tick();
    let strip = |i: f32| point(px(280. + 112. * i), px(841. + BELOW_TITLE_ROW));
    r.click(strip(1.));
    r.cx.simulate_click(strip(2.), shift);
    assert_eq!(
        r.tracks(),
        [a, b],
        "mixer order puts the bus after both audio tracks"
    );
    assert_eq!(r.selected().len(), 10);
    r.cx.simulate_click(
        strip(1.),
        Modifiers {
            alt: true,
            ..MOUSE_COMMAND
        },
    );
    assert_eq!(r.tracks(), [b]);
    assert_eq!(r.selected().len(), 10);
    r.right_click(strip(1.));
    assert_eq!(r.tracks(), [a]);
    assert_eq!(r.selected().len(), 5);
}

#[gpui::test]
fn track_automation_and_flex_are_one_edit_each(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let ids = [2, 3].map(TrackId::from_raw);
    r.pick(1, Default::default());
    r.press("shift-down", false);
    let flex = r.header(2, 201., 28.);
    r.click(flex);
    r.frames();
    r.click_widget("Slicing");
    assert!(r.project(|p| {
        ids.iter()
            .all(|&id| p.track(id).unwrap().flex == Some(moss_project_model::FlexMode::Slicing))
    }));
    r.press("cmd-z", false);
    assert!(r.project(|p| ids.iter().all(|&id| p.track(id).unwrap().flex.is_none())));
    r.document.update(r.cx, |w, cx| {
        for id in ids {
            w.edit(cx, |e| {
                e.add_points(moss_project_model::Automated::Volume(id), &[(0, -3.)])
            })
            .unwrap();
        }
    });
    r.press("a", false);
    let mode = r.header(2, 210., 63.);
    r.click(mode);
    r.frames();
    r.click_widget("Touch");
    assert!(r.document.read_with(r.cx, |w, _| ids.iter().all(
        |&id| w.session().automation_mode(id) == moss_project_session::AutomationMode::Touch
    )));
    let triangle = r.header(1, 17., 63.);
    r.click(triangle);
    assert!(r.timeline(|t| ids.iter().all(|&id| t.automation.is_open(id))));
    r.click(triangle);
    assert!(r.timeline(|t| ids.iter().all(|&id| !t.automation.is_open(id))));
    for key in ["ctrl-cmd-backspace", "ctrl-shift-cmd-backspace"] {
        r.press(key, false);
        assert!(r.project(|p| ids.iter().all(|&id| p.automated(id).is_empty())));
        r.press("cmd-z", false);
        assert!(r.project(|p| ids.iter().all(|&id| !p.automated(id).is_empty())));
    }
}

#[gpui::test]
fn track_export_and_bounce_capture_all_sources(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(1, Default::default());
    r.press("shift-down", false);
    for key in ["cmd-e", "ctrl-cmd-b"] {
        r.press(key, false);
        r.frames();
        let title = if key == "cmd-e" {
            "Export 2 Tracks as Audio Files"
        } else {
            "Bounce 2 Tracks in Place"
        };
        assert!(r.cx.debug_bounds("audio-ok").is_some(), "{key}");
        assert!(r.cx.debug_bounds(title).is_some(), "{key}");
        r.press("escape", false);
        r.frames();
        assert!(r.cx.debug_bounds("audio-ok").is_none(), "{key}");
    }
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn control_e_keeps_the_caret_in_place_and_does_not_export(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.edit_tempo();
    r.cx.simulate_input("12");
    r.press("home", false);
    r.press("cmd-e", false);
    r.cx.simulate_input("3");
    r.frames();
    assert_eq!(r.typed(), "312");
    assert!(!r.is_shown("audio-ok"));
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_toggles_a_track_without_changing_other_tracks(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let [a, b] = [2, 4].map(TrackId::from_raw);
    r.pick(1, Modifiers::none());
    r.pick(3, Modifiers::control());
    assert_eq!(r.tracks(), [a, b]);
    assert_eq!(r.shell(|s| s.open_popup), None);
    r.pick(3, Modifiers::control());
    assert_eq!(r.tracks(), [a]);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_toggles_a_strip_without_changing_other_strips(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let [a, b] = [2, 3].map(TrackId::from_raw);
    r.press("x", false);
    r.tick();
    let strip = |i: f32| point(px(280. + 112. * i), px(841. + BELOW_TITLE_ROW));
    r.click(strip(1.));
    r.cx.simulate_click(strip(2.), Modifiers::control());
    assert_eq!(r.tracks(), [a, b]);
    assert_eq!(r.shell(|s| s.open_popup), None);
    r.cx.simulate_click(strip(2.), Modifiers::control());
    assert_eq!(r.tracks(), [a]);
    r.right_click(strip(2.));
    assert!(r.shell(|s| s.open_popup).is_some());
}

#[gpui::test]
fn track_range_toggle_focus_and_regions(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let [a, b, c] = [2, 3, 4].map(TrackId::from_raw);
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    let cmd = MOUSE_COMMAND;
    r.pick(1, Default::default());
    assert_eq!(r.selected().len(), 5);
    r.pick(3, shift);
    assert_eq!(r.tracks(), [a, b, c]);
    assert_eq!(r.selected_track(), a);
    assert_eq!(r.selected().len(), 15);
    r.press("shift-up", false);
    assert_eq!(r.tracks(), [a, b]);
    r.press("shift-down", false);
    assert_eq!(r.tracks(), [a, b, c]);
    let number = r.header(2, 14., 40.);
    r.click(number);
    assert_eq!(r.selected_track(), b);
    assert_eq!(r.tracks(), [a, b, c]);
    r.pick(2, cmd);
    assert_eq!(r.selected_track(), c);
    assert_eq!(r.tracks(), [a, c]);
    let regions = r.selected();
    r.pick(1, Modifiers { alt: true, ..cmd });
    assert_eq!(r.tracks(), [c]);
    r.pick(1, Modifiers { alt: true, ..shift });
    assert_eq!(r.tracks(), [a, b, c]);
    r.pick(
        2,
        Modifiers {
            alt: true,
            ..Default::default()
        },
    );
    assert_eq!(r.tracks(), [b]);
    assert_eq!(r.selected(), regions);
    r.pick(2, cmd);
    assert_eq!(r.tracks(), [b]);
    r.press("shift-up", false);
    assert_eq!(r.tracks(), [a, b]);
    r.press("down", false);
    assert_eq!(r.tracks(), [c]);
    r.pick(1, shift);
    let region = r.at(BAR / 4, 1);
    r.click(region);
    assert_eq!(r.tracks(), [a]);
    r.press("cmd-a", false);
    assert_eq!(r.selected().len(), 40);
}

#[gpui::test]
fn track_drag_keeps_the_selection_until_release_and_uses_live_ids(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let [a, b, c, d] = [2, 3, 4, 5].map(TrackId::from_raw);
    let cmd = MOUSE_COMMAND;
    r.pick(1, Default::default());
    r.pick(3, cmd);
    let p = r.header(3, 95., 28.);
    r.cx.simulate_mouse_down(p, MouseButton::Left, Default::default());
    assert_eq!(r.tracks(), [a, c]);
    r.cx.simulate_mouse_up(p, MouseButton::Left, Default::default());
    assert_eq!(r.tracks(), [c]);
    r.pick(1, cmd);
    let to = r.header(4, 60., 72.);
    r.drag(p, to);
    let rows = |r: &mut Rig| {
        r.project(|p| {
            p.tracks_in_order()[1..5]
                .iter()
                .map(|t| t.id)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(rows(&mut r), [b, d, a, c]);
    r.press("cmd-z", false);
    assert_eq!(rows(&mut r), [a, b, c, d]);
    r.drag_moves(p, to, Default::default());
    r.document
        .update(r.cx, |w, cx| w.edit(cx, |e| e.delete_tracks(&[c])));
    r.tick();
    assert_eq!(r.tracks(), [a]);
    r.cx.simulate_mouse_up(to, MouseButton::Left, Default::default());
    assert!(r.project(|p| p.tracks_in_order()[1].id != a));
    let first = r.header(1, 40., 30.);
    r.drag_moves(first, to, Default::default());
    let gone = r.tracks();
    r.document
        .update(r.cx, |w, cx| w.edit(cx, |e| e.delete_tracks(&gone)));
    r.tick();
    assert!(r.timeline(|t| t.gesture.is_none()));
    r.cx.simulate_mouse_up(to, MouseButton::Left, Default::default());
}

#[gpui::test]
fn track_menu_duplicate_rename_colour_and_delete(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(1, Default::default());
    r.press("shift-down", false);
    let ids = r.tracks();
    let p = r.header(2, 95., 28.);
    r.right_click(p);
    assert_eq!(r.tracks(), ids);
    r.click_widget("Track Color…");
    r.frames();
    r.click_widget("Purple");
    assert!(r.project(|p| {
        ids.iter()
            .all(|&id| p.track(id).unwrap().colour == Some(0x9874d9))
    }));
    r.press("cmd-z", false);
    assert!(r.project(|p| ids.iter().all(|&id| p.track(id).unwrap().colour.is_none())));
    r.right_click(p);
    r.click_widget("Rename 2 Tracks…");
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    r.enter_text("Pair");
    assert!(r.project(|p| ids.iter().all(|&id| p.track(id).unwrap().name == "Pair")));
    r.double_click(p);
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    r.enter_text("Kit");
    assert!(r.project(|p| ids.iter().all(|&id| p.track(id).unwrap().name == "Kit")));
    r.press("cmd-d", false);
    let copies = r.tracks();
    assert_eq!(copies.len(), 2);
    assert_eq!(
        r.project(|p| p.tracks_in_order()[3..5]
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>()),
        copies
    );
    assert!(r.selected().is_empty());
    r.press("cmd-z", false);
    r.pick(1, Default::default());
    r.press("shift-down", false);
    r.right_click(p);
    r.click_widget("Delete 2 Tracks");
    r.click_widget("confirm-delete");
    assert!(r.project(|p| ids.iter().all(|&id| p.track(id).is_none())));
    r.press("cmd-z", false);
    assert!(r.project(|p| ids.iter().all(|&id| p.clips_on(id).count() == 5)));
}

#[gpui::test]
fn track_inspector_routing_and_independent_effects(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(1, Default::default());
    r.press("shift-down", false);
    let [a, b] = [2, 3].map(TrackId::from_raw);
    for (slot, item) in [
        ("Audio FX", "menu-Gain"),
        ("output-slot", "New Bus"),
        ("new-send", "New Bus"),
    ] {
        r.tick();
        let y = r.center(slot).y;
        r.click(point(px(55.), y));
        r.frames();
        r.click_widget(item);
        r.tick();
        if slot == "Audio FX" {
            r.click_widget("effect-close");
            r.tick();
            let p = point(px(55.), y);
            r.cx.simulate_click(
                p,
                Modifiers {
                    alt: true,
                    ..Default::default()
                },
            );
            assert_eq!(
                r.project(|p| [a, b].map(|id| p.slots(id)[0].bypassed)),
                [true, false]
            );
        }
    }
    r.project(|p| {
        let output = p.track(a).unwrap().output;
        assert_ne!(output, Some(TrackId::OUTPUT));
        assert_eq!(output, p.track(b).unwrap().output);
        assert_eq!(p.sends(a).len(), 1);
        assert_eq!(p.sends(b).len(), 1);
        assert_eq!(p.buses().len(), 2);
    });
}

#[gpui::test]
fn track_group_created_from_selection_and_volume_with_groups_off(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(1, Default::default());
    r.press("shift-down", false);
    let ids = [2, 3].map(TrackId::from_raw);
    r.tick();
    let y = r.center("output-slot").y + px(21.);
    r.click(point(px(55.), y));
    r.frames();
    r.click_widget("new-group");
    r.frames();
    r.project(|p| {
        let group = p.groups().next().unwrap();
        assert_eq!(p.group_members(group.id).count(), 2);
        assert!(
            ids.iter()
                .all(|&id| p.groups_of(id).any(|g| g.id == group.id))
        );
    });
    r.press("enter", false);
    r.frames();
    r.click_widget("close-groups");
    r.tick();
    // With the group active its second strip follows even outside the selection.
    r.pick(1, Default::default());
    r.pick(3, MOUSE_COMMAND);
    let all = [2, 3, 4].map(TrackId::from_raw);
    r.press("m", false);
    assert!(r.project(|p| all.iter().all(|&id| p.track(id).unwrap().muted)));
    r.press("m", false);
    r.pick(1, Default::default());
    r.press("shift-down", false);
    r.tick();
    r.click(point(px(55.), y));
    r.frames();
    r.click_widget("groups-active");
    r.tick();
    assert!(
        !r.document
            .read_with(r.cx, |w, _| w.session().groups_active())
    );
    let fader = r.header(2, 201., 53.);
    r.drag(fader, fader - point(px(15.), px(0.)));
    let [a, b] = r.project(|p| ids.map(|id| p.track(id).unwrap().volume_db));
    assert!(a < 0. && a == b);
}

#[gpui::test]
fn track_record_enable_leaves_a_locked_instrument_to_its_owner(cx: &mut TestAppContext) {
    use moss_project_model::{Device, Person, PersonId};
    let mut r = Rig::new(cx);
    let (instrument, _) = r.clip(MIDI);
    let kim = Person {
        id: PersonId::from_raw(333),
        name: "Kim".into(),
        colour: None,
    };
    let _interface = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.introduce(&kim)?;
            let id = e.add_slot(
                instrument,
                Device::Plugin(support::instrument()),
                None,
                None,
            )?;
            e.hand_over_slot(id, kim.id)
        })
        .unwrap();
        w.session_mut().use_offline_input(2)
    });
    r.tick();
    r.pick(0, Default::default());
    r.press("ctrl-r", false);
    assert!(!r.state(instrument).armed);
    assert!(r.document.read_with(r.cx, |w, _| {
        w.notices
            .newest_first()
            .any(|n| n.text.contains("Take Over"))
    }));
    r.press("shift-down", false);
    r.press("ctrl-r", false);
    assert!(!r.state(instrument).armed && r.state(TrackId::from_raw(2)).armed);
    assert_eq!(r.selected_track(), instrument);
}

#[gpui::test]
fn track_inputs_switches_and_groups_off(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let [a, b] = [2, 3].map(TrackId::from_raw);
    let _interface = r.document.update(r.cx, |w, _| {
        w.session_mut().set_groups_active(false);
        w.session_mut().use_offline_input(4)
    });
    r.pick(1, Default::default());
    r.press("shift-down", false);
    r.tick();
    r.click_widget("input-slot");
    r.frames();
    r.click_widget("Input 1–2 and following");
    r.tick();
    assert_eq!(
        r.document
            .read_with(r.cx, |w, _| w.session().track_input(b).first),
        2
    );
    r.click_widget("input-slot");
    r.frames();
    r.click_widget("Input 3–4 and following");
    assert_eq!(
        r.document
            .read_with(r.cx, |w, _| w.session().track_input(a).first),
        0
    );
    r.press("ctrl-i", false);
    r.press("ctrl-r", false);
    r.press("s", false);
    r.press("m", false);
    for id in [a, b] {
        assert!(r.state(id).armed && r.state(id).soloed);
        assert!(
            r.document
                .read_with(r.cx, |w, _| w.session().track_state(id).monitoring)
        );
        assert!(r.project(|p| p.track(id).unwrap().muted));
    }
    r.press("ctrl-r", false);
    let record = r.header(2, 126., 53.);
    r.cx.simulate_click(
        record,
        Modifiers {
            alt: true,
            ..Default::default()
        },
    );
    assert!(!r.state(a).armed && r.state(b).armed);
    let mute = r.header(2, 78., 52.);
    r.click(mute);
    assert!(r.project(|p| [a, b].iter().all(|&id| !p.track(id).unwrap().muted)));
    let pan = r.header(2, 231., 52.);
    r.drag(pan, pan + point(px(20.), px(0.)));
    assert!(r.project(|p| [a, b].iter().all(|&id| p.track(id).unwrap().pan > 0.)));
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_toggles_a_region_without_changing_other_regions(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let a = r.at(BAR / 4, 1);
    let b = r.at(BAR / 4, 2);
    r.click(a);
    r.cx.simulate_click(b, Modifiers::control());
    assert_eq!(r.selected(), [DRUMS, ClipId::from_raw(0x1002)]);
    assert_eq!(r.shell(|s| s.open_popup), None);
    r.cx.simulate_click(b, Modifiers::control());
    assert_eq!(r.selected(), [DRUMS]);
    r.right_click(b);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Region));
}

#[gpui::test]
fn shift_click_group_drag_cancel_and_undo(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let a = r.at(BAR / 4, 1);
    let b = r.at(BAR / 4, 2);
    let other = ClipId::from_raw(0x1002);
    r.click(a);
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    r.cx.simulate_click(b, shift);
    assert_eq!(r.selected(), [DRUMS, other]);
    r.cx.simulate_click(a, shift);
    assert_eq!(r.selected(), [other]);
    r.cx.simulate_click(a, shift);
    let to = r.at(BAR + BAR / 4, 2);
    let before = [r.clip(DRUMS), r.clip(other)];
    r.drag_moves(a, to, Modifiers::default());
    assert_eq!(r.timeline(|t| t.preview.len()), 2);
    assert_eq!([r.clip(DRUMS), r.clip(other)], before);
    r.press("escape", false);
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!([r.clip(DRUMS), r.clip(other)], before);
    r.drag(a, to);
    assert_eq!(r.clip(DRUMS), (before[1].0, BAR));
    assert_eq!(r.clip(other), (TrackId::from_raw(4), BAR));
    r.press("cmd-z", false);
    assert_eq!([r.clip(DRUMS), r.clip(other)], before);
}

#[gpui::test]
fn regions_of_a_group_stay_selected_together(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let other = ClipId::from_raw(0x1002);
    let tracks = [r.clip(DRUMS).0, r.clip(other).0];
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.add_group("Kit", 1, &tracks)).unwrap();
        // As two microphones record them.
        w.edit(cx, |e| e.trim_right(&[(DRUMS, BAR / 2), (other, BAR / 2)]))
            .unwrap();
    });
    r.frames();
    let a = r.at(BAR / 4, 1);
    let both = [DRUMS, other];
    // However often one of them is clicked.
    for _ in 0..3 {
        r.click(a);
        r.frames();
        assert_eq!(r.selected(), both);
    }
    r.double_click(a);
    r.frames();
    assert_eq!(r.selected(), both);
    // The editor takes room. Scroll back to the tracks.
    let a = r.at(BAR / 4, 1);
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    r.document.update(r.cx, |w, cx| w.select(None, vec![], cx));
    r.frames();
    r.cx.simulate_click(a, shift);
    r.frames();
    assert_eq!(r.selected(), both);
    r.cx.simulate_click(a, shift);
    r.frames();
    assert!(r.selected().is_empty());
    // A band over one lane, with many moves on the way.
    let lane = r.timeline(|t| t.lane_bounds(1));
    let start = point(r.at(BAR * 3 / 4, 1).x, lane.top() + px(2.));
    let none = Modifiers::default();
    r.cx.simulate_mouse_down(start, MouseButton::Left, none);
    for step in 1..=4 {
        let x = start.x + (a.x - start.x) * (step as f32 / 4.);
        let to = point(x, lane.bottom() - px(2.));
        r.cx.simulate_mouse_move(to, MouseButton::Left, none);
        r.frames();
    }
    assert_eq!(r.selected(), both);
    r.cx.simulate_mouse_up(a, MouseButton::Left, none);
    // The header selects all of its track, and nobody is left behind.
    r.click(a);
    let head = r.header(1, 90., 28.);
    r.click(head);
    r.frames();
    let chosen = r.selected();
    let partners = r.cx.read(|cx| {
        let w = r.document.read(cx);
        w.with_partners(w.project().clips_on(tracks[0]).map(|c| c.id))
    });
    assert!(partners.len() > 5);
    assert_eq!(chosen, partners);
    // Alone again without groups.
    r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| s.set_groups_active(false));
    });
    r.click(a);
    r.frames();
    assert_eq!(r.selected(), [DRUMS]);
}

#[gpui::test]
fn band_header_and_keyboard_selection(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let from = r.at(BAR / 4, 1);
    let bottom = r.timeline(|t| t.areas.lanes.bottom()) - px(2.);
    r.drag(point(from.x + px(15.), bottom), from);
    assert_eq!(r.selected().len(), 7);
    let head = r.header(1, 90., 28.);
    r.click(head);
    assert_eq!(r.selected().len(), 5);
    r.press("cmd-a", false);
    assert_eq!(r.selected().len(), 40);
    r.click(from);
    r.press("right", false);
    assert_eq!(r.selected(), [ClipId::from_raw(0x1009)]);
    r.press("left", false);
    assert_eq!(r.selected(), [DRUMS]);
    r.press("alt-right", false);
    assert_eq!(r.clip(DRUMS).1, BAR / 4);
    r.press("alt-left", false);
    assert_eq!(r.clip(DRUMS).1, 0);
    r.press(".", false);
    r.press(";", false);
    assert_eq!(r.clip(DRUMS).1, BAR);
}

#[gpui::test]
fn option_copies_and_option_shift_links_the_source(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let from = r.at(BAR / 4, 0);
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    for shift in [false, true] {
        let end = r.at(3 * BAR + BAR / 4, 0);
        r.modified_drag(
            from,
            end,
            Modifiers {
                alt: true,
                shift,
                ..Default::default()
            },
        );
        let id = r.selected()[0];
        assert_ne!(id, MIDI);
        assert_eq!(r.clip(id).1, 3 * BAR);
        assert_eq!(r.project(|p| p.clip(id).unwrap().source == source), shift);
        if shift {
            r.press("ctrl-a", false);
            assert_ne!(r.project(|p| p.clip(id).unwrap().source), source);
        }
    }
}

/// Alt and Ctrl together are AltGr for a key, which types a sign. In a drag they are a copy with
/// finer steps, also on a keyboard where the right Alt sends both.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_during_an_alt_drag_makes_finer_steps_and_opens_no_menus(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.update(|window, cx| {
        let menus = crate::commands::app_menus(&[], &[], &[], None, Default::default());
        cx.set_menus(menus);
        crate::app_menu::pretend_alt_opens_menus(cx);
        window.refresh();
    });
    r.cx.run_until_parked();
    let from = r.at(BAR / 4, 0);
    let to = r.at(3 * BAR + BAR / 4 + BAR / 16, 0);
    let before = r.project(|p| p.clip(MIDI).unwrap().clone());
    let both = Modifiers {
        control: true,
        ..Modifiers::alt()
    };
    r.cx.simulate_modifiers_change(Modifiers::alt());
    r.cx.executor().advance_clock(Duration::from_millis(30));
    r.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::alt());
    r.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::alt());
    r.cx.simulate_modifiers_change(both);
    r.cx.simulate_mouse_move(to, MouseButton::Left, both);
    r.cx.simulate_mouse_up(to, MouseButton::Left, both);
    r.cx.simulate_modifiers_change(Modifiers::alt());
    r.cx.simulate_modifiers_change(Modifiers::default());
    r.frames();
    assert!(!r.is_shown("app-menu-list"));
    assert_eq!(r.shell(|s| s.open_popup), None);
    let copy = r.selected()[0];
    assert_ne!(copy, MIDI);
    assert_eq!(r.clip(copy).1, 3 * BAR + BAR / 16);
    assert_eq!(r.project(|p| p.clip(MIDI).unwrap().clone()), before);
}

#[gpui::test]
fn corners_and_audio_fades_commit_on_release(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let edge = |r: &mut Rig, tick, y| r.at(tick, 0) + point(px(0.), px(y));
    let left = edge(&mut r, 32 * T, 36.);
    let to = edge(&mut r, BAR + 32 * T, 36.);
    r.drag(left, to);
    assert_eq!(r.clip(MIDI).1, BAR);
    let end = r.project(|p| p.clip(MIDI).unwrap().end());
    let right = edge(&mut r, end - 32 * T, 36.);
    let to = edge(&mut r, 2 * BAR - 32 * T, 36.);
    r.drag(right, to);
    assert_eq!(r.project(|p| p.clip(MIDI).unwrap().end()), 2 * BAR);
    let corner = edge(&mut r, 2 * BAR - 32 * T, -30.);
    let to = edge(&mut r, 3 * BAR, -30.);
    r.drag(corner, to);
    assert_eq!(r.project(|p| p.clip(MIDI).unwrap().repeats_until), 3 * BAR);
    r.press("ctrl-l", false);
    assert_eq!(
        r.project(|p| p.clip(MIDI).unwrap().looped),
        moss_project_model::Loop::Off
    );
    r.press("ctrl-l", false);
    assert_eq!(
        r.project(|p| p.clip(MIDI).unwrap().looped),
        moss_project_model::Loop::UntilNext
    );
    let from = r.at(64 * T, 1);
    let to = r.at(BAR / 4, 1);
    r.modified_drag(
        from,
        to,
        Modifiers {
            control: true,
            shift: true,
            ..Default::default()
        },
    );
    assert!((r.project(|p| p.clip(DRUMS).unwrap().fade_in_ms) - 500.).abs() < 1e-6);
}

#[gpui::test]
fn split_join_repeat_mute_and_rename(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let a = r.at(BAR / 4, 0);
    r.click(a);
    r.cx.simulate_keystrokes(&crate::commands::pressed(". cmd-t"));
    assert_eq!(r.selected().len(), 2);
    r.press("cmd-j", false);
    assert_eq!(r.selected().len(), 1);
    let joined = r.selected()[0];
    let end = r.project(|p| p.clip(joined).unwrap().end());
    r.press("cmd-r", false);
    let repeated = r.selected()[0];
    assert_eq!(r.clip(repeated).1, end);
    r.press("ctrl-m", false);
    assert!(r.project(|p| p.clip(repeated).unwrap().muted));
    r.press("alt-shift-r", false);
    r.enter_text("Verse");
    assert_eq!(
        r.project(|p| p.clip(repeated).unwrap().name.clone()),
        "Verse"
    );
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn f2_renames_the_regions_or_the_track_when_no_region_is_selected(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let at = r.at(BAR / 4, 0);
    r.click(at);
    let region = r.selected()[0];
    let (track, _) = r.clip(region);
    let old_track_name = r.project(|p| p.track(track).unwrap().name.clone());
    r.press("f2", false);
    r.frames();
    r.enter_text("Verse");
    assert_eq!(r.project(|p| p.clip(region).unwrap().name.clone()), "Verse");
    assert_eq!(
        r.project(|p| p.track(track).unwrap().name.clone()),
        old_track_name
    );

    r.document
        .update(r.cx, |w, cx| w.select(Some(track), vec![], cx));
    r.frames();
    r.press("f2", false);
    r.frames();
    r.enter_text("Lead");
    assert_eq!(r.project(|p| p.track(track).unwrap().name.clone()), "Lead");
    assert_eq!(r.project(|p| p.clip(region).unwrap().name.clone()), "Verse");

    // In the mixer one sees tracks, whatever is selected above it.
    r.click(at);
    assert_eq!(r.selected(), [region]);
    r.press("x", false);
    r.frames();
    r.press("f2", false);
    r.frames();
    r.enter_text("Melody");
    assert_eq!(
        r.project(|p| p.track(track).unwrap().name.clone()),
        "Melody"
    );
    assert_eq!(r.project(|p| p.clip(region).unwrap().name.clone()), "Verse");
}

/// The commands that are Shift with a letter on a PC: a new audio track, Input Monitoring, takes.
#[cfg(not(target_os = "macos"))]
const SHIFTED_LETTERS: [&str; 4] = ["alt-cmd-a", "ctrl-i", "alt-f", "ctrl-shift-cmd-u"];

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn capital_letters_in_a_text_field_are_only_text(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.edit_tempo();
    let field = r.shell(|shell| shell.entry.as_ref().unwrap().field.clone());
    field.update(r.cx, |field, cx| field.set_value(String::new(), false, cx));
    let track = r.selected_track();
    let state = |r: &mut Rig| {
        let monitors = (r.cx).read(|cx| {
            let session = r.document.read(cx).session();
            session.track_state(track).monitoring
        });
        (r.project(|p| p.clone()), monitors)
    };
    let before = state(&mut r);
    for key in SHIFTED_LETTERS {
        r.press(key, false);
    }
    r.frames();
    assert_eq!(r.typed(), "");
    // A keyboard sends the letter with the key.
    r.cx.simulate_input("AIFU");
    r.frames();
    assert_eq!(r.typed(), "AIFU");
    assert!(before == state(&mut r), "a command has run");
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn capital_letters_play_nothing_in_musical_typing_and_leave_no_note_hanging(
    cx: &mut TestAppContext,
) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.press("cmd-k", false);
    r.tick();
    let sounding = |r: &mut Rig| {
        r.cx.read(|cx| {
            let roll = r.shell.read(cx).roll.read(cx);
            (0..=127).filter(|&key| roll.key_is_held(key)).count()
        })
    };
    let let_go = |r: &mut Rig, key: &'static str| {
        r.cx.simulate_event(gpui::KeyUpEvent {
            keystroke: Keystroke::parse(key).unwrap(),
        });
        r.tick();
    };
    // Somebody holds a note, and Shift comes down while the key repeats.
    r.press("a", false);
    r.tick();
    assert_eq!(sounding(&mut r), 1);
    let tracks = r.project(|p| p.tracks_in_order().len());
    r.press("alt-cmd-a", true);
    r.tick();
    assert_eq!(sounding(&mut r), 1);
    assert_eq!(r.project(|p| p.tracks_in_order().len()), tracks);
    let_go(&mut r, "shift-a");
    assert_eq!(sounding(&mut r), 0);

    for key in SHIFTED_LETTERS {
        r.press(key, false);
        r.tick();
        assert_eq!(sounding(&mut r), 0, "{key}");
    }
    for key in ["shift-a", "shift-i", "shift-f", "shift-u"] {
        let_go(&mut r, key);
        assert_eq!(sounding(&mut r), 0, "{key}");
    }
}

#[gpui::test]
fn cut_paste_survives_deletion_and_preserves_the_notes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let a = r.at(BAR / 4, 0);
    r.click(a);
    let original = r.project(|p| p.notes(p.clip(MIDI).unwrap().source));
    r.press("cmd-x", false);
    assert!(r.project(|p| p.clip(MIDI).is_none()));
    r.press("alt-cmd-s", false);
    let track = r.selected_track();
    r.press(".", false);
    r.press("cmd-v", false);
    let pasted = r.selected()[0];
    assert_eq!(r.clip(pasted), (track, BAR));
    let notes = r.project(|p| p.notes(p.clip(pasted).unwrap().source));
    assert_eq!(notes.len(), original.len());
    assert_eq!(notes[1].start, original[1].start);
    r.press("cmd-z", false);
    assert!(r.project(|p| p.clip(pasted).is_none()));
    r.press("cmd-z", false);
    r.press("cmd-z", false);
    assert!(r.project(|p| p.clip(MIDI).is_some()));
}

#[gpui::test]
fn tracks_are_inserted_below_the_selection_and_delete_asks_only_for_content(
    cx: &mut TestAppContext,
) {
    let mut r = Rig::new(cx);
    r.press("alt-cmd-n", false);
    r.click_widget("new-instrument");
    r.click_widget("create-track");
    let instrument = r.selected_track();
    assert_eq!(r.project(|p| p.tracks_in_order()[1].id), instrument);
    let blank = r.at(2 * BAR, 1);
    r.double_click(blank);
    let clip = r.selected()[0];
    assert_eq!(r.clip(clip), (instrument, 2 * BAR));
    assert_eq!(r.project(|p| p.clip(clip).unwrap().length), BAR);
    r.press("cmd-d", false);
    let duplicate = r.selected_track();
    assert_ne!(duplicate, instrument);
    assert_eq!(r.project(|p| p.clips_on(duplicate).count()), 0);
    r.press("cmd-backspace", false);
    assert!(r.project(|p| p.track(duplicate).is_none()));
    r.press("up", false);
    assert_eq!(r.selected_track(), instrument);
    r.press("cmd-backspace", false);
    r.click_widget("cancel-track");
    assert!(r.project(|p| p.clip(clip).is_some()));
    r.press("cmd-backspace", false);
    r.click_widget("confirm-delete");
    assert!(r.project(|p| p.clip(clip).is_none()));
    r.press("cmd-z", false);
    assert!(r.project(|p| p.clip(clip).is_some()));
}

#[gpui::test]
fn mute_solo_arm_and_header_drags(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (a, b) = (TrackId::from_raw(2), TrackId::from_raw(3));
    let button = r.header(1, 78., 52.);
    r.click(button);
    assert!(r.project(|p| p.track(a).unwrap().muted));
    assert_eq!(r.selected_track(), TrackId::from_raw(1));
    r.press("down", false);
    r.press("m", false);
    assert!(!r.project(|p| p.track(a).unwrap().muted));
    r.press("s", false);
    r.press("ctrl-r", false);
    assert!(r.state(a).armed && r.state(a).soloed);
    assert_eq!(r.silence(b), Some(Silence::Solo));
    let solo = r.header(1, 103., 52.);
    r.cx.simulate_click(
        solo,
        Modifiers {
            alt: true,
            ..Default::default()
        },
    );
    assert_eq!(r.silence(b), None);
    // Both have the same input.
    let arm = r.header(2, 134., 52.);
    r.click(arm);
    assert!(!r.state(a).armed && r.state(b).armed);
    let from = r.header(1, 200., 52.);
    let to = r.header(1, 164., 52.);
    r.drag_moves(from, to, Modifiers::default());
    assert_eq!(r.project(|p| p.track(a).unwrap().volume_db), 0.);
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert!(r.project(|p| p.track(a).unwrap().volume_db) < -20.);
    let pan = r.header(1, 231., 52.);
    r.drag(pan, pan + point(px(32.), px(0.)));
    assert_eq!(r.project(|p| p.track(a).unwrap().pan), 0.5);
    let name = r.header(1, 90., 29.);
    r.double_click(name);
    r.enter_text("Kit");
    assert_eq!(r.project(|p| p.track(a).unwrap().name.clone()), "Kit");
    let to = r.header(2, 90., 69.);
    r.drag(name, to);
    assert_eq!(r.project(|p| p.tracks_in_order()[2].id), a);
    r.press("cmd-z", false);
    assert_eq!(r.project(|p| p.tracks_in_order()[1].id), a);
}

#[gpui::test]
fn the_record_button_of_a_strip_arms_and_disarms(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    let (first, second) = (TrackId::from_raw(2), TrackId::from_raw(3));
    for (track, armed) in [
        (first, true),
        (second, true),
        (second, false),
        (first, false),
    ] {
        let shell = r.shell.clone();
        let event = crate::mixer::channel_strip::StripEvent::SetArmed {
            track: track.raw(),
            armed,
            exclusive: false,
        };
        r.cx.update(|_, cx| shell.update(cx, |shell, cx| shell.strip_event(&event, cx)));
        r.cx.run_until_parked();
        assert_eq!(r.state(track).armed, armed, "{event:?}");
    }
}

#[gpui::test]
fn each_audio_track_chooses_its_input_in_its_strip(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut interface = None;
    r.document.update(r.cx, |w, _| {
        interface = Some(w.session_mut().use_offline_input(4));
    });
    let mut interface = interface.unwrap();
    let (first, second) = (TrackId::from_raw(2), TrackId::from_raw(3));
    let select = |r: &mut Rig, track| {
        r.document.update(r.cx, |w, cx| w.select_track(track, cx));
        r.tick();
    };
    let input = |r: &Rig, track| {
        let document = r
            .document
            .read_with(r.cx, |w, _| w.session().track_input(track));
        document.to_string()
    };
    // An instrument has none.
    assert!(r.cx.debug_bounds("input-slot").is_none());
    select(&mut r, first);
    r.click_widget("input-slot");
    r.frames();
    assert_eq!(
        r.shell(|s| s.open_popup.map(Popup::id)),
        Some("menu-inputs")
    );
    assert!(r.cx.debug_bounds("Input 4").is_some() && r.cx.debug_bounds("Input 3–4").is_some());
    assert!(r.cx.debug_bounds("Input 5").is_none());
    r.click_widget("Input 3–4");
    r.tick();
    assert_eq!(r.shell(|s| s.open_popup), None);
    assert_eq!(
        [first, second].map(|id| input(&r, id)),
        ["Input 3–4", "Input 1"]
    );

    // Both at once. The second stays armed although another one is selected.
    for track in [first, second] {
        r.document
            .update(r.cx, |w, cx| w.toggle_arm(track, false, cx));
    }
    assert!(r.state(first).armed && r.state(second).armed);
    let before: Vec<_> = r.project(|p| p.clips().map(|clip| clip.id).collect());
    let end = r.project(|p| p.end());
    r.document.update(r.cx, |w, _| w.session_mut().seek(end));
    r.press("r", false);
    for _ in 0..300 {
        let host_time = r.document.read_with(r.cx, |w, _| w.session().host_time());
        r.advance(10);
        interface.feed(&[0.1, 0.0, 0.3, 0.4].repeat(480), host_time);
    }
    r.document.read_with(r.cx, |w, _| {
        let tracks: Vec<_> = w.recording().iter().map(|it| it.track).collect();
        assert_eq!(tracks, [first, second]);
        assert!(w.recording()[0].end > end);
    });
    // The meters of their strips show what comes in, although nobody hears it.
    let level = r.shell(|s| s.mixing.levels().iter().find(|it| it.0 == 2).unwrap().1);
    assert_eq!(level, [0.3, 0.4]);
    r.press("space", false);
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while !r.document.read_with(r.cx, |w, _| w.recording().is_empty()) {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
        let host_time = r.document.read_with(r.cx, |w, _| w.session().host_time());
        r.advance(10);
        interface.feed(&[0.0; 4 * 480], host_time);
    }
    r.tick();
    let selected = r.selected();
    assert_eq!(selected.len(), 2);
    assert!(selected.iter().all(|id| !before.contains(id)));
    let tracks: Vec<_> = selected.iter().map(|id| r.clip(*id).0).collect();
    assert_eq!(tracks, [first, second]);
    assert_eq!(r.selected_track(), first);
    // A loud old region must not hide the level of a quiet microphone.
    while !r.document.read_with(r.cx, |w, _| {
        selected.iter().all(|id| {
            w.session().region_sound(*id) == Some(moss_project_session::RegionSound::UpToDate)
        })
    }) {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
        r.tick();
    }
    r.document
        .update(r.cx, |w, _| w.session_mut().play_from(end));
    for _ in 0..6 {
        let at = r.document.read_with(r.cx, |w, _| w.session().host_time());
        interface.feed(&[0.01; 4 * 480], at);
        let audio = r.advance(10);
        assert!(support::peak(&audio) > 0.1);
    }
    let level = r.shell(|s| s.mixing.levels().iter().find(|it| it.0 == 2).unwrap().1);
    assert_eq!(level, [0.01; 2]);
    r.press("space", false);
    r.press("cmd-z", false);
    assert!(r.project(|p| p.clips().count()) == before.len());

    // The same input can only be recorded once.
    select(&mut r, second);
    r.click_widget("input-slot");
    r.frames();
    r.click_widget("Input 3–4");
    assert!(!r.state(first).armed && r.state(second).armed);
}

#[gpui::test]
fn the_key_r_records_on_the_selected_audio_track(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.document.update(r.cx, |w, _| {
        w.session_mut().use_offline_input(1);
    });
    let (first, second) = (TrackId::from_raw(2), TrackId::from_raw(3));
    let select = |r: &mut Rig, track| {
        r.document.update(r.cx, |w, cx| w.select_track(track, cx));
    };
    for track in [first, second] {
        select(&mut r, track);
        r.press("r", false);
        let recorded = r.document.read_with(r.cx, |w, _| {
            w.session().recording().first().map(|it| it.track)
        });
        assert_eq!(recorded, Some(track));
        // No file to wait for.
        r.press("cmd-.", false);
        assert!(r.state(track).armed);
    }
    select(&mut r, first);
    assert!(!r.state(second).armed);

    // What the user has armed stays armed, also after the key has done it.
    select(&mut r, second);
    r.press("r", false);
    r.press("cmd-.", false);
    for armed in [false, true] {
        r.document
            .update(r.cx, |w, cx| w.toggle_arm(second, false, cx));
        assert_eq!(r.state(second).armed, armed);
    }
    select(&mut r, first);
    assert!(r.state(second).armed);

    // Also if the user then arms an instrument, to play and sing together.
    r.document
        .update(r.cx, |w, _| w.session_mut().disarm_tracks());
    select(&mut r, second);
    r.press("r", false);
    r.press("cmd-.", false);
    let keys = r.document.update(r.cx, |w, _| {
        let add =
            |e: &mut moss_project_model::Editor| e.add_track(TrackKind::Instrument, "Keys", None);
        w.session_mut().edit(add).unwrap()
    });
    r.document
        .update(r.cx, |w, cx| w.toggle_arm(keys, false, cx));
    select(&mut r, keys);
    assert!(r.state(second).armed && r.state(keys).armed);
}

#[gpui::test]
fn only_regions_that_share_their_notes_are_aliases(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for kind in [TrackKind::Instrument, TrackKind::Audio] {
        let clip = r.project(|p| {
            let clip = p.clips().find(|c| c.kind == kind).unwrap();
            (clip.id, clip.track)
        });
        let target = ClipTarget {
            clip: clip.0,
            track: clip.1,
            start: r.project(|p| p.end()),
        };
        let is_alias = |r: &mut Rig, id| r.document.read_with(r.cx, |w, _| w.is_alias(id));
        for alias in [false, true] {
            let edit = |w: &mut Workspace, cx: &mut gpui::Context<Workspace>| {
                w.edit(cx, |e| e.copy_clips(&[target], alias)).unwrap()[0]
            };
            let copy = r.document.update(r.cx, edit);
            r.tick();
            let expected = alias && kind == TrackKind::Instrument;
            assert_eq!(is_alias(&mut r, copy), expected);
            assert_eq!(is_alias(&mut r, clip.0), expected);
        }
    }
}

#[gpui::test]
fn text_clipboard_actions_do_not_change_the_region_clipboard(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let pos = r.at(BAR / 4, 0);
    r.click(pos);
    r.press("cmd-c", false);
    r.edit_tempo();
    r.cx.simulate_input("99");
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a cmd-x cmd-v"));
    assert_eq!(r.typed(), "99");
    r.press("escape", false);
    assert_eq!(r.selected(), [MIDI]);
    r.click(pos);
    r.press(".", false);
    r.press("cmd-v", false);
    let pasted = r.selected()[0];
    assert_ne!(pasted, MIDI);
    let end = r.project(|p| p.clip(MIDI).unwrap().end());
    assert_eq!(r.clip(pasted).1, end, "the playhead was in the original");
    assert_eq!(r.project(|p| p.clips().len()), 41);
}

#[gpui::test]
fn wrong_kind_paste_shows_the_model_error_and_leaves_the_project_alone(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let pos = r.at(BAR / 4, 0);
    r.click(pos);
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-c down cmd-v"));
    assert_eq!(r.project(|p| p.clips().len()), 40);
    assert!(r.cx.debug_bounds("notice").is_some());
    r.click_widget("dismiss-notice");
    assert!(r.cx.debug_bounds("notice").is_none());
}

#[gpui::test]
fn a_double_click_opens_notes_or_edits_the_region_name(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    let opened = std::rc::Rc::new(std::cell::Cell::new(None));
    let result = opened.clone();
    r.shell.update(r.cx, |_, cx| {
        cx.subscribe(
            &r.timeline,
            move |_, _, event: &crate::timeline::OpenEditor, _| result.set(Some(event.0)),
        )
        .detach();
    });
    r.double_click(body);
    assert_eq!(opened.get(), Some(MIDI));
    let title = body - point(px(0.), px(30.));
    r.double_click(title);
    r.enter_text("Keys");
    assert_eq!(r.project(|p| p.clip(MIDI).unwrap().name.clone()), "Keys");
}

#[gpui::test]
fn an_instrument_owner_locks_notes_but_the_region_can_still_move(cx: &mut TestAppContext) {
    use moss_project_model::{Device, Person, PersonId, Plugin};
    let mut r = Rig::new(cx);
    r.press("alt-cmd-s", false);
    let track = r.selected_track();
    let pos = r.at(0, 1) + point(px(1.), px(0.));
    r.double_click(pos);
    let id = r.selected()[0];
    let owner = Person {
        id: PersonId::from_raw(333),
        name: "Kim".into(),
        colour: None,
    };
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.introduce(&owner)?;
            let slot = e.add_slot(
                track,
                Device::Plugin(Plugin {
                    format: moss_project_model::PluginFormat::Vst3,
                    id: String::new(),
                    class_id: [1; 16],
                    name: "Test Piano".into(),
                    version: "1".into(),
                    vendor: "Moss".into(),
                    is_instrument: true,
                }),
                None,
                None,
            )?;
            e.hand_over_slot(slot, owner.id)
        })
        .unwrap();
        assert_eq!(
            w.notes_locked_by(w.project().clip(id).unwrap().source),
            Some(owner.id)
        );
    });
    let to = r.at(BAR, 1);
    r.drag(pos, to);
    assert_eq!(r.clip(id).1, BAR);
    let blank = r.at(3 * BAR, 1);
    r.double_click(blank);
    assert_eq!(r.project(|p| p.clips_on(track).count()), 1);
    let notice =
        r.cx.read(|cx| r.document.read(cx).notices.banner().cloned());
    assert!(notice.unwrap().text.contains("Kim"));
    assert!(r.cx.debug_bounds("notice").is_some());
}

#[gpui::test]
fn piano_roll_edits_notes_without_deleting_the_region(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    assert!(r.cx.debug_bounds("region-editor").is_some());
    // The piano roll gets its notes.
    r.tick();
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    let count = r.project(|p| p.notes(source).len());
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a backspace"));
    assert!(r.project(|p| p.clip(MIDI).is_some()));
    assert_eq!(r.project(|p| p.notes(source).len()), 0);
    r.press("cmd-z", false);
    assert_eq!(r.project(|p| p.notes(source).len()), count);
    r.press("p", false);
    assert!(r.cx.debug_bounds("region-editor").is_none());
    r.press("backspace", false);
    assert!(r.project(|p| p.clip(MIDI).is_none()));
}

#[gpui::test]
fn the_pedal_is_played_in_the_strip_of_the_piano_roll(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.tick();
    r.click_widget("roll-strip");
    r.frames();
    r.click_widget("roll-show-sustain");
    r.frames();
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    let old = r.project(|p| p.controls(source).len());
    let at = r.center("roll-strip") + point(px(300.0), px(10.0));
    r.click(at);
    assert_eq!(r.project(|p| p.controls(source).len()), old + 2);
    // The region is selected, too, but the keys are for the strip.
    r.press("backspace", false);
    assert!(r.project(|p| p.clip(MIDI).is_some()));
    assert_eq!(r.project(|p| p.controls(source).len()), old);
    r.press("cmd-z", false);
    assert_eq!(r.project(|p| p.controls(source).len()), old + 2);
    r.press("cmd-z", false);
    assert_eq!(r.project(|p| p.controls(source).len()), old);
    r.press("cmd-shift-z", false);
    assert_eq!(r.project(|p| p.controls(source).len()), old + 2);
}

#[gpui::test]
fn scissors_split_at_the_pointer_without_seeking(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.click_widget("tool-scissors");
    let at = r.at(BAR, 0);
    r.click(at);
    assert_eq!(r.project(|p| p.clip(MIDI).unwrap().end()), BAR);
    assert_eq!(r.playhead(), 0.);
    r.press("escape", false);
    assert_eq!(r.timeline(|t| t.tool), crate::timeline::Tool::Pointer);
}

#[gpui::test]
fn empty_project_offers_both_kinds_and_keeps_the_choice_until_created(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let ids: Vec<_> = r.project(|p| p.tracks_in_order().iter().map(|t| t.id).collect());
    r.document
        .update(r.cx, |w, cx| w.edit(cx, |e| e.delete_tracks(&ids)))
        .unwrap();
    assert!(r.cx.debug_bounds("new-instrument").is_some());
    r.click_widget("new-audio");
    r.click_widget("create-track");
    assert_eq!(
        r.project(|p| p.tracks_in_order()[0].kind),
        moss_project_model::TrackKind::Audio
    );
    assert!(r.cx.debug_bounds("new-instrument").is_none());
    let empty = r.at(BAR, 0);
    r.double_click(empty);
    assert_eq!(r.project(|p| p.clips().len()), 0);
    r.press("cmd-backspace", false);
    r.click_widget("new-instrument");
    r.click_widget("create-track");
    assert_eq!(
        r.project(|p| p.tracks_in_order()[0].kind),
        moss_project_model::TrackKind::Instrument
    );
}

#[gpui::test]
fn confirmation_blocks_region_commands_and_escape_cancels_it(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let pos = r.at(BAR / 4, 0);
    r.click(pos);
    r.cx.simulate_keystrokes(&crate::commands::pressed(
        "cmd-backspace backspace cmd-x escape",
    ));
    assert!(r.project(|p| p.clip(MIDI).is_some()));
    assert!(r.cx.debug_bounds("confirm-delete").is_none());
    assert_eq!(r.selected(), [MIDI]);
}

#[gpui::test]
fn a_take_is_selected_when_it_is_done(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("shift-k", false);
    let track = r.selected_track();
    r.document.update(r.cx, |w, cx| {
        let insert =
            |session: &mut Session| session.insert_plugin(track, support::instrument(), None);
        w.change(cx, insert).unwrap();
    });
    r.tick();
    let before: Vec<_> = r.project(|p| p.clips().map(|clip| clip.id).collect());
    // Behind everything, so that a region of its own is made.
    let end = r.project(|p| p.end());
    r.document.update(r.cx, |w, _| w.session_mut().seek(end));
    r.press("r", false);
    r.advance(100);
    let (key, velocity) = (60, 90);
    for event in [
        moss_project_session::LiveEvent::NoteOn { key, velocity },
        moss_project_session::LiveEvent::NoteOff { key },
    ] {
        r.document
            .update(r.cx, |w, _| w.session_mut().play_live(event));
        r.advance(200);
    }
    r.press("space", false);
    r.tick();
    let selected = r.selected();
    assert_eq!(selected.len(), 1);
    assert!(!before.contains(&selected[0]));
    assert_eq!(r.clip(selected[0]).0, track);
}

#[gpui::test]
fn a_track_can_be_rendered_from_the_menu(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let last = |r: &mut Rig| {
        r.tick();
        r.document
            .read_with(r.cx, |w, _| w.notices.newest_first().next().cloned())
    };
    r.cx.dispatch_action(crate::commands::RenderTrack);
    let notice = last(&mut r).expect("it has no instrument yet");
    assert!(notice.is_problem && notice.text.contains("no instrument"));
    let track = r.selected_track();
    r.document.update(r.cx, |w, cx| {
        let insert =
            |session: &mut Session| session.insert_plugin(track, support::instrument(), None);
        w.change(cx, insert).unwrap();
    });
    r.press("shift-down", false);
    assert_eq!(r.tracks().len(), 2);
    r.cx.dispatch_action(crate::commands::RenderTrack);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !last(&mut r).is_some_and(|notice| notice.text.contains("is rendered")) {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[gpui::test]
fn a_recording_preview_can_extend_past_the_song_without_an_edit(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    r.document.update(r.cx, |w, cx| {
        let end = w.project().end();
        let track = w.project().clip(DRUMS).unwrap().track;
        let file = w
            .project()
            .recording(w.project().clip(DRUMS).unwrap().source)
            .unwrap()
            .file;
        let peaks = w.peaks(file).unwrap();
        w.example_recording = Some(moss_project_session::RecordingPreview {
            track,
            start: 0,
            end: end + BAR,
            notes: vec![],
            peaks: Some(peaks),
            first_frame: 0,
            frames: 48_000,
            pass: 0,
            midi_take: None,
            new_region: false,
            previous: None,
            passes: vec![(0, end + BAR)],
            complete_until: None,
        });
        cx.notify();
        assert_eq!(w.project().end(), end);
    });
    r.timeline.update(r.cx, |t, cx| {
        assert_eq!(t.extent(cx).end, t.document.read(cx).project().end() + BAR);
    });
}

#[gpui::test]
fn a_region_whose_file_is_not_here_says_so(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    let file = moss_project_model::FileHash([42; 32]);
    r.document.update(r.cx, |w, cx| {
        let id = w
            .edit(cx, |e| {
                e.add_recording(
                    track,
                    moss_project_model::NewRecording {
                        file,
                        frames: 48000,
                        beat_zero: 0,
                        bpm: None,
                        follow_tempo: false,
                    },
                    0,
                    0,
                    "Lead",
                )
            })
            .unwrap();
        let clip = w.project().clip(id).unwrap();
        let label = w.sound_mark(clip).unwrap().label();
        let hint = w.sound_hint(clip).unwrap();
        // Linux and Windows can read none, so nobody should wait there.
        let says = match cfg!(target_os = "macos") {
            true => ("Waiting for sound · ", "It arrives by itself."),
            false => ("Can't be read yet · ", "Audio files can't be read on"),
        };
        assert_eq!(label, says.0);
        assert!(hint.contains(says.1), "{hint}");
        assert!(w.peaks(file).is_none());
    });
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn a_region_whose_file_is_damaged_says_so(cx: &mut TestAppContext) {
    use moss_media_files::Store;
    use moss_project_model::{Choice, FileHash, NewRecording, NewTake, NewTakes, Stroke};
    use moss_project_session::FileState;

    let mut parts = support::Rig::new("Anna");
    let store = Store::open(parts.song().join("files")).unwrap();
    let file = FileHash(store.put_bytes(b"RIFF", "wav").unwrap().0);
    let (id, comp, missing_take) = parts
        .edit(|e| {
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            let recording = NewRecording {
                file,
                frames: 192_000,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            let id = e.add_recording(track, recording, 0, 0, "Verse")?;
            let track = e.add_track(TrackKind::Audio, "Choir", None)?;
            let bpm = e.project().bpm();
            let takes = |file| NewTakes {
                file,
                frames: 192_000,
                bpm,
                takes: vec![NewTake {
                    start: 0,
                    end: BAR,
                    frame: 0.,
                }],
            };
            let comp = e.record_takes(track, &takes(FileHash([42; 32])), "Choir")?[0];
            e.record_takes(track, &takes(file), "Choir")?;
            let project = e.project();
            let folder = project.takes_of(project.clip(comp).unwrap()).unwrap();
            let missing_take = folder.takes[0].id;
            e.comp(
                comp,
                &[Stroke {
                    start: 0,
                    end: BAR / 2,
                    take: Some(missing_take),
                }],
            )?;
            Ok((id, comp, missing_take))
        })
        .unwrap();
    parts.close();
    let (session, _) = Session::open(&parts.song(), parts.setup()).unwrap();
    let document = cx.new(|_| Workspace::new(session));
    document.update(cx, |w, cx| {
        let clip = w.project().clip(id).unwrap();
        assert_eq!(w.sound_mark(clip).unwrap().label(), "Waiting for sound · ");
        for () in support::attempts() {
            w.tick(cx);
            if w.file_state(file) == FileState::Damaged {
                for region in [id, comp] {
                    let clip = w.project().clip(region).unwrap();
                    assert_eq!(w.sound_mark(clip).unwrap().label(), "Damaged sound · ");
                    let hint = w.sound_hint(clip).unwrap();
                    assert!(
                        hint.contains("is damaged") && hint.contains("Restore"),
                        "{hint}"
                    );
                }
                w.edit(cx, |e| e.choose_take(comp, Choice::Take(missing_take)))
                    .unwrap();
                let label = |w: &Workspace| {
                    w.sound_mark(w.project().clip(comp).unwrap())
                        .unwrap()
                        .label()
                };
                assert_eq!(label(w), "Waiting for sound · ");
                w.undo(cx);
                assert_eq!(label(w), "Damaged sound · ");
                w.redo(cx);
                assert_eq!(label(w), "Waiting for sound · ");
                w.close().unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("Moss did not report the damaged file");
    });
}

#[gpui::test]
fn cut_audio_keeps_the_file_window_and_fades_when_pasted(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.document
        .update(r.cx, |w, cx| {
            w.edit(cx, |e| {
                e.trim_left(&[(DRUMS, BAR / 4)])?;
                e.trim_right(&[(DRUMS, BAR)])?;
                e.set_clip_fades(&[DRUMS], 25., 50.)
            })
        })
        .unwrap();
    let pos = r.at(BAR / 2, 1);
    r.click(pos);
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-x alt-cmd-a cmd-v"));
    let id = r.selected()[0];
    let c = r.project(|p| p.clip(id).unwrap().clone());
    assert_eq!((c.start, c.source_start, c.source_end), (0, BAR / 4, BAR));
    assert_eq!((c.fade_in_ms, c.fade_out_ms), (25., 50.));
    assert_eq!(r.selected_track(), c.track);
}

#[gpui::test]
fn the_settings_open_once_and_playback_goes_on(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.simulate_keystrokes(&crate::commands::pressed("space cmd-, cmd-,"));
    let settings =
        r.cx.windows()
            .into_iter()
            .find(|window| window.downcast::<SettingsWindow>().is_some())
            .unwrap();
    assert_eq!(r.cx.windows().len(), 2);
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-,"));
    r.cx.cx
        .simulate_keystrokes(settings, &crate::commands::pressed("cmd-,"));
    assert_eq!(r.cx.windows().len(), 2);
    r.cx.cx
        .simulate_keystrokes(settings, &crate::commands::pressed("cmd-w"));
    assert_eq!(r.cx.windows().len(), 1);
    assert!(r.is_playing());
}

/// No two of these lie on each other, and all are within `width`.
fn lie_apart(rig: &mut Rig, width: f32, selectors: &[&'static str]) {
    let bounds: Vec<_> = (selectors.iter())
        .map(|it| {
            let bounds = rig.cx.debug_bounds(it);
            (*it, bounds.unwrap_or_else(|| panic!("missing {it}")))
        })
        .collect();
    for (index, (name, one)) in bounds.iter().enumerate() {
        assert!(
            one.left() >= px(0.0) && one.right() <= px(width),
            "{name} {one:?}"
        );
        assert!(one.size.width > px(0.0), "{name}");
        for (other_name, other) in &bounds[index + 1..] {
            let common = one.intersect(other).size;
            let apart = common.width <= px(0.0) || common.height <= px(0.0);
            assert!(apart, "{name} {one:?}, {other_name} {other:?}");
        }
    }
}

const CONTROL_BAR: [&str; 16] = [
    "inspector",
    "mixer-toggle",
    "editor-toggle",
    "stop",
    "play",
    "record",
    "cycle",
    "autopunch",
    "lcd",
    "count-in",
    "metronome",
    "show-share",
    "side-audio",
    "side-people",
    "side-history",
    "side-messages",
];

/// As if these others were online in a shared project, and what the engine might say.
fn pretend(rig: &mut Rig, others: &[&str], job: Option<JobKind>, has_dropouts: bool) {
    rig.shell.clone().update(rig.cx, |shell, cx| {
        if shell.people.together().is_some() {
            let together = Together::pretend(Me::Alone, others, 0);
            shell.people.pretend(together);
        }
        shell.has_dropouts = has_dropouts;
        shell.meters.underruns = 128;
        let name = "A song with a long name".to_owned();
        let job = job.map(|kind| Job {
            kind,
            name,
            fraction: None,
        });
        shell.jobs.set(job.into_iter().collect());
        cx.notify();
    });
    rig.frames();
}

#[gpui::test]
fn the_control_bar_keeps_its_spacing_when_autopunch_fits(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for (width, gap) in [(1535., 6.), (1536., 10.)] {
        r.cx.simulate_resize(size(px(width), WINDOW.height));
        r.frames();
        // Four pixels from the edge of the capsule to the first button.
        assert_eq!(r.cx.debug_bounds("inspector").unwrap().left(), px(gap + 4.));
    }
}

#[gpui::test]
fn a_narrow_window_has_a_place_for_what_is_urgent(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    together::share(&mut rig);
    calls::check_bar(&mut rig, false);
}

#[gpui::test]
fn dropouts_count_late_plugins_and_name_the_track(cx: &mut TestAppContext) {
    use moss_project_session::SlotStatus;

    let parts = support::Rig::without_project("window");
    let editor = moss_project_model::Editor::in_memory(parts.profile.me().clone());
    let mut session = Session::with_editor(editor, parts.setup()).unwrap();
    let track = session
        .edit(|editor| {
            let track = editor.add_track(TrackKind::Instrument, "Keys", None)?;
            let clip = editor.add_midi_clip(track, 0, BAR, "")?;
            let source = editor.project().clip(clip).unwrap().source;
            editor.add_notes(
                source,
                &[moss_project_model::NewNote {
                    hold: Default::default(),
                    start: 0,
                    length: BAR,
                    key: 60,
                    velocity: 100,
                }],
            )?;
            Ok(track)
        })
        .unwrap();
    let slot = session
        .insert_plugin(track, support::instrument(), None)
        .unwrap();
    let mut r = Rig::with(session, parts, cx);
    let started = std::time::Instant::now();
    while !r
        .cx
        .read(|cx| r.document.read(cx).session().slot_state(slot).status == SlotStatus::Ready)
    {
        assert!(started.elapsed() < support::LIMIT);
        r.tick();
    }
    r.cx.simulate_resize(MIN_WINDOW);
    assert!(!r.shell(|shell| shell.has_dropouts));
    r.parts.plugin().miss_blocks(2);
    r.document.update(r.cx, |w, _| w.session_mut().play_from(0));
    r.advance(50);
    for _ in 0..3 {
        r.tick();
    }
    assert!(r.shell(|shell| shell.has_dropouts && shell.meters.underruns == 0));

    r.frames();
    let load = r.center("load");
    r.cx.simulate_mouse_move(load, None, Modifiers::default());
    r.cx.executor().advance_clock(Duration::from_secs(1));
    r.frames();
    assert!(r.is_shown(concat!(
        "Offline\n48.0 kHz, 256 frames, 0 ms\n2 dropouts\n",
        "2 late plug-in blocks\nMost late blocks on “Keys”",
    )));

    r.document.update(r.cx, |w, cx| {
        w.change(cx, |s| s.edit(|editor| editor.rename_track(track, "Piano")))
            .unwrap();
    });
    for _ in 0..3 {
        r.tick();
    }
    r.frames();
    assert!(r.is_shown(concat!(
        "Offline\n48.0 kHz, 256 frames, 0 ms\n2 dropouts\n",
        "2 late plug-in blocks\nMost late blocks on “Piano”",
    )));

    r.cx.simulate_mouse_move(point(px(0.), px(0.)), None, Modifiers::default());
    r.shell.clone().update(r.cx, |shell, cx| {
        shell.output_problem = Some("No output device".into());
        cx.notify();
    });
    r.frames();
    let load = r.center("load");
    r.cx.simulate_mouse_move(load, None, Modifiers::default());
    r.cx.executor().advance_clock(Duration::from_secs(1));
    r.frames();
    r.shell.clone().update(r.cx, |shell, cx| {
        shell.meters.underruns = 1;
        cx.notify();
    });
    r.frames();
    assert!(r.is_shown(concat!(
        "No output device\n3 dropouts\n",
        "2 late plug-in blocks\nMost late blocks on “Piano”",
    )));

    r.cx.executor().advance_clock(Duration::from_secs(10));
    for _ in 0..3 {
        r.tick();
    }
    assert!(!r.shell(|shell| shell.has_dropouts));
}

#[gpui::test]
fn what_takes_time_is_a_ring_that_says_more_when_asked(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.cx.simulate_resize(size(px(1120.0), WINDOW.height));
    rig.look_for_sounds();
    pretend(&mut rig, &[], None, false);
    assert!(rig.cx.debug_bounds("busy").is_none());
    let before = rig.center("metronome");
    pretend(&mut rig, &[], Some(JobKind::Rendering), false);
    let all = [&CONTROL_BAR[..], &["busy"]].concat();
    lie_apart(&mut rig, 1120.0, &all);
    // Nothing that can be pressed moves away from the pointer.
    assert_eq!(rig.center("metronome"), before);
    assert!(rig.cx.debug_bounds("status").is_none());
    assert!(rig.cx.debug_bounds("busy").unwrap().size.width < px(20.0));

    let ring = rig.center("busy");
    rig.cx.simulate_mouse_move(ring, None, Modifiers::default());
    rig.cx.executor().advance_clock(Duration::from_millis(200));
    rig.frames();
    let list = rig.cx.debug_bounds("busy-list").unwrap();
    assert!(list.right() <= px(1120.0), "{list:?}");
    pretend(&mut rig, &[], None, false);
    assert!(rig.cx.debug_bounds("busy-list").is_none());
}

/// Shows this notice with each panel, in the smallest window and in a large one. It has to lie over
/// the tracks, with everything that belongs to it.
fn notice_lies_over_the_tracks(rig: &mut Rig, notice: &moss_project_session::Notice) {
    let sides = [None].into_iter().chain(Side::ALL.map(Some));
    let places = sides.flat_map(|side| [(side, true), (side, false)]);
    for (side, inspector) in places {
        for window in [MIN_WINDOW, size(px(1920.), px(1000.))] {
            rig.cx.simulate_resize(window);
            rig.shell.clone().update(rig.cx, |shell, cx| {
                shell.layout.inspector = inspector;
                shell.layout.side = side;
                cx.notify();
            });
            let (document, shown) = (rig.document.clone(), notice.clone());
            document.update(rig.cx, |w, cx| w.complain(shown, cx));
            rig.frames();
            let mut at = |id| rig.cx.debug_bounds(id);
            let place = format!("{side:?}, inspector {inspector}, {window:?}");
            let left = px(if inspector { INSPECTOR_WIDTH } else { 0. });
            let right = at("side").map_or(window.width, |side| side.left());
            assert_eq!(side.is_some(), right < window.width, "{place}");
            let whole = at("notice").unwrap();
            assert!(
                left <= whole.left() && whole.right() <= right,
                "{place}: {whole:?}"
            );
            let offer = at("unfreeze");
            assert_eq!(notice.offer.is_some(), offer.is_some(), "{place}");
            let parts = [at("notice-text"), offer, at("dismiss-notice")];
            for part in parts.into_iter().flatten() {
                let is_inside = whole.left() <= part.left() && part.right() <= whole.right();
                assert!(is_inside, "{place}: {part:?} in {whole:?}");
            }
        }
    }
}

const LONG_NOTICES: [&str; 3] = [
    "The server is missing part of this project's history. Stop using the old invitation. Compare \
     everyone's copies for missing edits and recordings that haven't arrived. In a verified copy, \
     choose File → Save As… and share the new project. Send a new invitation.",
    "服务器缺少这个项目的部分历史记录。请不要再使用旧的邀请。请比较大家的副本，看看有没有缺少的编辑\
     和没有传到的录音。然后在核对过的副本中选取“文件 > 保存为…”，共享新的项目，并发送新的邀请。",
    // Nowhere to break.
    "Vocals_of_the_second_chorus_with_the_other_microphone_before_the_break_and_after_it_take_0001\
     .wav could not be sent to the others.",
];

#[gpui::test]
fn a_long_notice_lies_between_the_panels(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    for text in LONG_NOTICES.into_iter().chain(["Record something first."]) {
        notice_lies_over_the_tracks(&mut rig, &text.into());
    }
}

#[gpui::test]
fn the_toolbar_fits_between_the_panels(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.cx.simulate_resize(MIN_WINDOW);
    rig.shell.clone().update(rig.cx, |shell, cx| {
        shell.layout.inspector = true;
        shell.layout.show_side(Side::People);
        shell
            .timeline
            .update(cx, |timeline, _| timeline.grid.snap = Snap::Division);
        cx.notify();
    });
    rig.frames();
    let middle = 1120.0 - SIDE_WIDTH;
    let all = [
        Popup::Edit.id(),
        Popup::View.id(),
        "catch",
        "tool-scissors",
        "tool-gain",
        Popup::Drag.id(),
        Popup::Snap.id(),
        "zoom-vertical",
        "zoom-horizontal",
    ];
    lie_apart(&mut rig, middle, &all);
    (rig.document).update(rig.cx, |w, _| w.session_mut().set_keyboard_transpose(-24));
    rig.tick();
    rig.frames();
    lie_apart(
        &mut rig,
        middle,
        &[&all[..], &[Popup::Transpose.id()]].concat(),
    );

    // The long labels come only where there is room for them, also with one more button.
    (rig.timeline.clone()).update(rig.cx, |timeline, _| {
        timeline.drag_mode = moss_project_model::DragMode::NoOverlap;
    });
    for semitones in [0, -11] {
        (rig.document).update(rig.cx, |w, _| {
            w.session_mut().set_keyboard_transpose(semitones);
        });
        rig.tick();
        for width in (1120..1480).step_by(8) {
            rig.cx
                .simulate_resize(size(px(width as f32), MIN_WINDOW.height));
            rig.frames();
            lie_apart(&mut rig, width as f32 - SIDE_WIDTH, &all);
        }
    }
}

/// The tracks have almost no room here.
#[gpui::test]
fn a_dialog_about_tracks_can_be_closed_in_a_low_window(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.cx.simulate_resize(MIN_WINDOW);
    rig.click_widget("mixer-toggle");
    rig.frames();
    let timeline = rig.timeline.clone();
    rig.cx.update(|window, cx| {
        timeline.update(cx, |timeline, cx| timeline.new_tracks(window, cx));
    });
    rig.frames();
    rig.click_widget("cancel-track");
    assert!(rig.timeline(|timeline| timeline.dialog.is_none()));
}

#[gpui::test]
fn tools_above_the_tracks_are_pressed_only_where_they_are(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let tracks = rig.project(Project::track_count);
    let (left, top, bottom) = rig.timeline(|timeline| {
        let areas = &timeline.areas;
        let bounds = (areas.cycle.top(), areas.seek.bottom());
        (areas.headers.left(), bounds.0, bounds.1)
    });
    rig.click(point(left + px(69.0), top + (bottom - top) / 2.0));
    rig.click(point(left + px(54.0), top + px(2.0)));
    assert_eq!(rig.project(Project::track_count), tracks);
    rig.click(point(left + px(54.0), top + (bottom - top) / 2.0));
    assert_eq!(rig.project(Project::track_count), tracks + 1);
}

#[gpui::test]
fn the_whole_title_of_a_region_renames_it(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (id, middle) = rig.project(|project| {
        let track = project.tracks_in_order()[0].id;
        let clip = project.clips_on(track).next().unwrap();
        (clip.id, clip.start + clip.length / 2)
    });
    // This is 40 px below the top of the track.
    let middle = rig.at(middle, 0);
    let height = rig.timeline(|timeline| timeline.viewport.track_height());
    let title = middle - point(px(0.0), px(40.0 - clip_title_bottom(height) + 0.5));
    rig.double_click(title);
    rig.enter_text("Hook");
    assert_eq!(
        rig.project(|project| project.clip(id).unwrap().name.clone()),
        "Hook"
    );
}

#[gpui::test]
fn track_meters_have_two_channels(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let track = rig.project(|project| project.tracks_in_order()[0].id);
    rig.timeline.clone().update(rig.cx, |timeline, cx| {
        timeline.set_levels(&[(track.raw(), [0.8, 0.0], 0.0)], cx);
        assert_eq!(timeline.levels[&track], [0.8, 0.0]);
    });
}

// ---- how the window is put together ----------------------------------------------

#[gpui::test]
fn panels_open_with_their_keys_and_come_back_with_the_project(cx: &mut TestAppContext) {
    let parts = support::Rig::without_project("window");
    let session = Session::create(&parts.song(), parts.setup()).unwrap();
    let mut r = Rig::with(session, parts, cx);
    r.press("x", false);
    assert_eq!(
        r.shell(|shell| shell.layout.lower),
        Some(crate::project_window::layout::Lower::Mixer)
    );
    r.press("i", false);
    r.press("alt-cmd-ctrl-z", false);
    r.press("c", false);
    r.click_widget("autopunch");
    assert!(r.cx.debug_bounds("side").is_some());
    let edge = r.center("splitter");
    r.drag(edge, edge - point(px(0.), px(60.)));
    let shell = r.shell.clone();
    r.cx.update(|window, cx| shell.update(cx, |shell, cx| shell.put_away(window, cx)));
    let layout = r.shell(|shell| shell.layout.clone());
    assert!(!layout.inspector);
    assert_eq!(
        layout.side,
        Some(crate::project_window::layout::Side::History)
    );
    let saved = r.cx.read(|cx| {
        let session = r.document.read(cx).session();
        crate::project_window::layout::SavedWindow::read(session.window_state())
            .unwrap()
            .with_extra(session.window_extra())
    });
    assert_eq!(saved.layout, layout);
    assert_ne!(
        saved.layout,
        crate::project_window::layout::Layout::default(),
        "dragging the edge changes the height"
    );
    assert!(saved.cycle_is_on);
    assert_eq!(saved.punch, Some((BAR, 2 * BAR)));
    assert!(saved.punch_is_on);
}

#[gpui::test]
fn a_song_opens_at_its_playhead_and_a_new_one_at_the_first_bar(cx: &mut TestAppContext) {
    use crate::project_window::layout::SavedWindow;
    // A template takes over the window of its song, but what begins from it has no regions yet.
    for (regions, bar) in [(1, 9), (0, 1)] {
        let parts = support::Rig::without_project("window");
        let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
        let keys = |e: &mut moss_project_model::Editor| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            (0..regions).try_for_each(|_| e.add_midi_clip(track, 0, BAR, "").map(|_| ()))
        };
        session.edit(keys).unwrap();
        let r = Rig::with(session, parts, cx);
        r.document
            .update(r.cx, |w, _| w.session_mut().seek(8 * BAR));
        let (shell, document) = (r.shell.clone(), r.document.clone());
        r.cx.update(|window, cx| shell.update(cx, |shell, cx| shell.put_away(window, cx)));
        document.update(r.cx, |w, _| w.close()).unwrap();
        let Rig { parts, .. } = r;

        let (session, _) = Session::open(&parts.song(), parts.setup()).unwrap();
        let saved = SavedWindow::read(session.window_state()).unwrap();
        let saved = saved.with_extra(session.window_extra());
        assert_eq!(saved.playhead, 8 * BAR);
        let r = Rig::with_window(session, parts, Some(saved), cx);
        let playhead = r.cx.read(|cx| r.document.read(cx).playhead());
        assert_eq!(playhead, ((bar - 1) * BAR) as f64);
    }
}

#[gpui::test]
fn a_plugin_window_opens_with_v_and_passes_on_the_transport_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("alt-cmd-s", false);
    let track = r.selected_track();
    let slot = r.document.update(r.cx, |w, cx| {
        w.change(cx, |session| {
            session.insert_plugin(track, support::instrument(), None)
        })
        .unwrap()
    });
    r.tick();
    r.press("v", false);
    r.tick();
    let is_open = |r: &mut Rig| {
        r.cx.read(|cx| {
            let session = r.document.read(cx).session();
            session.slot_state(slot).window_is_open
        })
    };
    assert!(is_open(&mut r));
    let plugin = r.parts.plugins.running().pop().unwrap();
    for characters in [" ", "s"] {
        plugin.press_key(moss_project_session::KeyPress {
            key_code: 0,
            characters: characters.into(),
            modifiers: 0,
        });
    }
    r.tick();
    assert!(r.is_playing());
    assert!(!r.state(track).soloed, "only what is needed there");
    r.press("v", false);
    r.tick();
    assert!(!is_open(&mut r));
}

#[gpui::test]
fn the_count_in_button_changes_the_settings(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let bars = |r: &mut Rig| {
        r.cx.read(|cx| {
            let session = r.document.read(cx).session();
            session.preferences().count_in_bars
        })
    };
    assert_eq!(bars(&mut r), 1);
    r.press("shift-k", false);
    assert_eq!(bars(&mut r), 0);
    r.click_widget("count-in");
    assert_eq!(bars(&mut r), 1);
}

/// Musical Typing would play the letters, and Space the song.
#[gpui::test]
fn no_key_reaches_the_song_behind_the_bounce_window(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.press("cmd-k", false);
    r.press("cmd-b", false);
    let before = r.project(|p| p.clone());
    // Once through the whole window, and beside all that takes keys.
    for _ in 0..11 {
        for key in ["a", "space", "delete", "r", "c"] {
            r.press(key, false);
            r.tick();
            let is_heard =
                r.cx.read(|cx| r.shell.read(cx).roll.read(cx).key_is_held(60));
            assert!(!is_heard && !r.is_playing(), "{key}");
        }
        if r.cx.did_prompt_for_new_path() {
            r.cx.simulate_new_path_selection(|_| None);
        }
        r.press("tab", false);
    }
    assert!(r.cx.debug_bounds("bounce").is_some());
    assert_eq!(r.project(|p| p.clone()), before);
}

#[gpui::test]
fn bounce_asks_for_a_range_and_gives_the_keys_back(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("cmd-b", false);
    assert!(r.cx.debug_bounds("bounce").is_some());
    // The end comes before the start.
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    r.cx.simulate_input("900");
    r.press("enter", false);
    assert!(!r.cx.did_prompt_for_new_path());
    assert!(!r.is_playing());
    r.press("escape", false);
    assert!(r.cx.debug_bounds("bounce").is_none());
    r.press("space", false);
    assert!(r.is_playing());
}

/// The save panel can only ask about the name that is typed. Moss adds the ending after that.
#[gpui::test]
fn a_bounce_asks_before_it_replaces_a_file(cx: &mut TestAppContext) {
    const EARLIER: &[u8] = b"the earlier mix";
    let mut r = alternatives::song(&[], cx);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            let keys = e.add_track(TrackKind::Instrument, "Keys", None)?;
            e.add_midi_clip(keys, 0, TICKS_PER_QUARTER, "Phrase")
        })
        .unwrap();
    });
    r.tick();
    let folder = r.parts.folder().to_owned();
    let bounce_as = |r: &mut Rig, name: &str| {
        if !r.is_shown("bounce") {
            r.press("cmd-b", false);
            r.frames();
        }
        r.click_and_draw("bounce-ok");
        assert!(r.cx.did_prompt_for_new_path());
        (r.cx).simulate_new_path_selection(|_| Some(folder.join(name)));
        r.frames();
        let is_busy = |w: &Workspace| w.session().bounce_jobs().next().is_some();
        let start = std::time::Instant::now();
        while r.document.read_with(r.cx, |w, _| is_busy(w)) {
            assert!(start.elapsed() < support::LIMIT);
            r.tick();
            std::thread::sleep(Duration::from_millis(2));
        }
        r.frames();
    };
    let says = |r: &mut Rig| {
        let dialog = r.shell(|shell| shell.bounce_dialog.clone())?;
        let dialog = dialog.downcast::<BounceDialog>().unwrap();
        (r.cx).read(|cx| dialog.read(cx).problem().map(str::to_owned))
    };
    let refusal = |whole| format!("There is already a file named “{whole}”. Choose another name.");
    let mut replaced = Vec::new();
    for (typed, whole) in [("Mix 2", "Mix 2.wav"), ("Song 1.2", "Song 1.2.wav")] {
        let file = folder.join(whole);
        std::fs::write(&file, EARLIER).unwrap();
        bounce_as(&mut r, typed);
        if std::fs::read(&file).unwrap() != EARLIER {
            replaced.push((typed, r.is_shown("bounce")));
            std::fs::write(&file, EARLIER).unwrap();
        }
        assert_eq!(says(&mut r), Some(refusal(whole)));
        // The panel has asked about this one.
        bounce_as(&mut r, whole);
        assert!(!r.is_shown("bounce"), "{whole}");
        assert!(std::fs::read(&file).unwrap().starts_with(b"RIFF"));
    }
    // A link to a disk that is not there now is an earlier mix, too.
    let (link, away) = (folder.join("Away.wav"), folder.join("not there.wav"));
    if crate::links::symlink(&away, &link) {
        bounce_as(&mut r, "Away");
        if std::fs::read_link(&link).ok() != Some(away) {
            replaced.push(("Away", r.is_shown("bounce")));
        }
        assert_eq!(says(&mut r), Some(refusal("Away.wav")));
    }
    // A name that nobody has used needs no question.
    bounce_as(&mut r, "Mix 3");
    assert!(folder.join("Mix 3.wav").exists());
    assert_eq!(replaced, [], "without a question");
}

#[gpui::test]
fn musical_typing_lights_the_roll_until_closed_or_the_window_loses_focus(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.cx.update(|window, _| window.activate_window());
    r.double_click(body);
    r.tick();
    assert!(r.cx.update(|window, _| window.is_window_active()));
    let held = |r: &mut Rig| {
        r.cx.read(|cx| r.shell.read(cx).roll.read(cx).key_is_held(60))
    };
    for close in [true, false] {
        r.press("cmd-k", false);
        r.press("a", false);
        r.tick();
        assert!(held(&mut r));
        if close {
            r.press("cmd-k", false);
        } else {
            r.cx.deactivate_window();
        }
        r.tick();
        assert!(!held(&mut r));
    }
}

#[gpui::test]
fn musical_typing_plays_e_and_p_over_the_piano_roll(cx: &mut TestAppContext) {
    use gpui::Focusable;

    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.document
        .update(r.cx, |w, _| w.session_mut().seek(BAR / 4));
    r.tick();
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    let first = r.project(|p| *p.notes(source).iter().min_by_key(|n| n.start).unwrap());
    let roll = r.shell(|shell| shell.roll.clone());

    r.press("cmd-k", false);
    r.frames();
    let at =
        r.cx.read(|cx| roll.read(cx).middle_of(first.id.raw()).unwrap());
    r.click(at);
    let held = |r: &Rig, pitch| r.cx.read(|cx| roll.read(cx).key_is_held(pitch));
    let steps = |r: &Rig| {
        r.cx.read(|cx| r.document.read(cx).session().history().len())
    };
    let has_keys =
        r.cx.update(|window, cx| roll.focus_handle(cx).is_focused(window));
    assert!(has_keys);
    r.cx.read(|cx| {
        assert_eq!(roll.read(cx).selection(), &[first.id.raw()]);
    });
    assert_ne!(first.start as f64, r.playhead());
    let before = steps(&r);
    for (key, pitch) in [("e", 63), ("p", 75), (";", 76)] {
        r.press(key, false);
        r.tick();
        assert!(r.is_shown("region-editor"), "{key}");
        assert_eq!(steps(&r), before, "{key}");
        assert!(held(&r, pitch), "{key}");
        question::release(&mut r, key);
        r.tick();
        assert!(!held(&r, pitch), "{key}");
    }

    r.press("cmd-k", false);
    r.press(";", false);
    assert_eq!(steps(&r), before + 1);
    let moved = r.project(|p| {
        let notes = p.notes(source);
        notes.iter().find(|n| n.id == first.id).unwrap().start
    });
    assert_eq!(moved, BAR / 4);
    r.press("e", false);
    assert!(!r.is_shown("region-editor"));
    r.double_click(body);
    assert!(r.is_shown("region-editor"));
    r.press("p", false);
    assert!(!r.is_shown("region-editor"));
}

#[gpui::test]
fn a_piano_roll_menu_keeps_its_keys_from_musical_typing(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.tick();
    r.press("cmd-k", false);
    r.click_and_draw("roll-menu");
    assert!(r.is_shown("roll-Bar"));
    let held = |r: &Rig| {
        r.cx.read(|cx| r.shell.read(cx).roll.read(cx).key_is_held(63))
    };
    r.press("e", false);
    r.tick();
    assert!(r.is_shown("roll-Bar"));
    assert!(!held(&r));
    question::release(&mut r, "e");
    r.press("escape", false);
    assert!(!r.is_shown("roll-Bar"));
    r.press("e", false);
    r.tick();
    assert!(held(&r));
    question::release(&mut r, "e");
}

#[gpui::test]
fn fields_keep_their_text_while_musical_typing_is_open(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.tick();
    r.press("cmd-k", false);
    r.click_and_draw("roll-Q-Strength");
    assert!(r.is_shown("musical-typing"));
    assert!(r.is_shown("text-field"));
    r.cx.simulate_keystrokes("backspace 1->1 enter");
    r.frames();
    assert!(!r.is_shown("text-field"));

    let track = r.selected_track();
    r.timeline.update_in(r.cx, |timeline, window, cx| {
        timeline.rename_selected_track(window, cx);
    });
    r.frames();
    assert!(r.is_shown("text-field"));
    r.cx.simulate_keystrokes("e->e p->p enter");
    assert_eq!(r.project(|p| p.track(track).unwrap().name.clone()), "ep");
}

#[gpui::test]
fn the_keyboard_transpose_is_seen_in_the_window_and_kept_on_this_mac(cx: &mut TestAppContext) {
    use crate::commands::{KeyboardTransposeDown, KeyboardTransposeUp};
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.press("cmd-k", false);
    r.tick();
    let before = r.project(|p| p.clone());
    let steps = |r: &mut Rig| {
        r.cx.read(|cx| r.document.read(cx).session().history().len())
    };
    let history = steps(&mut r);
    let saved = |r: &Rig| {
        let (settings, _) = crate::settings::Settings::load(r.parts.folder()).unwrap();
        settings.keyboard_transpose
    };
    let held = |r: &mut Rig, key| {
        r.cx.read(|cx| r.shell.read(cx).roll.read(cx).key_is_held(key))
    };
    let chip = Popup::Transpose.id();
    assert!(r.cx.debug_bounds(chip).is_none());

    // A finger is down while it changes, from the menu bar and in the panel.
    r.press("a", false);
    r.cx.dispatch_action(KeyboardTransposeUp);
    r.click_widget("transpose-up");
    r.tick();
    assert!(r.cx.debug_bounds(chip).is_some());
    assert_eq!(saved(&r), 2);
    assert!(held(&mut r, 60));
    r.cx.simulate_event(gpui::KeyUpEvent {
        keystroke: Keystroke::parse("a").unwrap(),
    });
    r.tick();
    assert!(!held(&mut r, 60));
    r.press("a", false);
    let send = |r: &mut Rig, message| {
        r.parts.keyboards.inject(moss_project_session::MidiEvent {
            source: 1,
            host_time: 1,
            channel: 0,
            message,
        });
        r.tick();
    };
    let (key, velocity) = (64, 90);
    send(&mut r, moss_midi_input::Message::NoteOn { key, velocity });
    assert!(held(&mut r, 62) && held(&mut r, 66));
    assert!(!held(&mut r, 60) && !held(&mut r, 64));
    send(&mut r, moss_midi_input::Message::NoteOff { key, velocity });

    r.click_widget(chip);
    r.click_widget("Reset Keyboard Transpose");
    r.tick();
    assert!(r.cx.debug_bounds(chip).is_none());
    assert_eq!(saved(&r), 0);
    assert!(held(&mut r, 62), "until the finger goes up");
    r.press("cmd-k", false);
    r.tick();
    assert!(!held(&mut r, 62));

    // An agent has only the session.
    (r.document).update(r.cx, |w, _| w.session_mut().set_keyboard_transpose(-5));
    r.tick();
    r.press("cmd-k", false);
    r.press("a", false);
    r.tick();
    assert!(held(&mut r, 55));
    r.click_widget(chip);
    (r.document).update(r.cx, |w, _| w.session_mut().set_keyboard_transpose(0));
    r.tick();
    assert_eq!(r.shell(|shell| shell.open_popup), None);
    r.cx.dispatch_action(KeyboardTransposeDown);
    assert_eq!(saved(&r), -1);
    (r.document).update(r.cx, |w, _| w.session_mut().set_keyboard_transpose(-7));
    let shell = r.shell.clone();
    r.cx.update(|window, cx| shell.update(cx, |shell, cx| shell.put_away(window, cx)));
    assert_eq!(saved(&r), -7);
    assert_eq!(steps(&mut r), history);
    assert!(r.project(|p| *p == before));
}

#[gpui::test]
fn the_list_of_alternatives_keeps_its_letters_from_musical_typing(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.press("cmd-k", false);
    let held = |r: &mut Rig| {
        r.press("a", false);
        r.tick();
        r.cx.read(|cx| r.shell.read(cx).roll.read(cx).key_is_held(60))
    };
    r.cx.dispatch_action(crate::commands::EditAlternatives);
    assert!(!held(&mut r));
    r.press("escape", false);
    assert!(held(&mut r));
}

#[gpui::test]
fn musical_typing_takes_its_keys_from_the_commands(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let track = r.selected_track();
    r.press("cmd-k", false);
    r.press("s", false);
    assert!(!r.state(track).soloed);
    r.press("cmd-k", false);
    r.press("s", false);
    assert!(r.state(track).soloed);
}

#[gpui::test]
fn musical_typing_follows_the_bottom_middle_until_it_is_dragged(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("cmd-k", false);
    let panel = |r: &mut Rig| r.cx.debug_bounds("musical-typing").unwrap();
    let none = Modifiers::default();
    for (width, height, x, y, w, h) in [
        (1440., 860., 410., 634., 620., 194.),
        (410., 328., 8., 70., 394., 226.),
        (
            320.,
            320. + MENUS_HEIGHT,
            8.,
            30. + MENUS_HEIGHT,
            304.,
            258.,
        ),
        (1001., 700., 190.5, 474., 620., 194.),
    ] {
        r.cx.simulate_resize(size(px(width), px(height)));
        let expected = gpui::Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        assert_eq!(panel(&mut r), expected);
        let at = expected.origin + point(px(100.), px(20.));
        r.click(at);
        r.cx.simulate_mouse_down(at, MouseButton::Left, none);
        r.cx.simulate_mouse_move(at, MouseButton::Left, none);
        r.cx.simulate_mouse_up(at, MouseButton::Left, none);
        assert_eq!(panel(&mut r), expected);
    }
    let before = panel(&mut r);
    let at = before.origin + point(px(100.), px(20.));
    let by = point(px(1.), px(-1.));
    r.drag(at, at + by);
    assert_eq!(panel(&mut r), before + by);
}

#[gpui::test]
fn moving_musical_typing_leaves_the_tracks_and_piano_roll_alone(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.tick();
    r.press("cmd-a", false);
    r.press("cmd-k", false);
    let tracks = r.timeline(|t| t.focus.clone());
    r.cx.update(|window, cx| tracks.focus(window, cx));
    let state = |r: &Rig| {
        r.cx.read(|cx| {
            let w = r.document.read(cx);
            let roll = r.shell.read(cx).roll.read(cx);
            (
                w.selection().clone(),
                roll.selection().to_vec(),
                w.playhead(),
                w.session().history().len(),
            )
        })
    };
    let before = state(&r);
    assert!(!before.1.is_empty());
    let project = r.project(Clone::clone);
    let panel = |r: &mut Rig| r.cx.debug_bounds("musical-typing").unwrap();
    let start = panel(&mut r);
    let at = start.origin + point(px(100.), px(20.));
    let by = point(px(80.), px(-410.));
    r.drag(at, at + by);
    assert_eq!(panel(&mut r), start + by);
    assert!(r.cx.update(|window, _| tracks.is_focused(window)));
    let none = Modifiers::default();
    r.drag_moves(at + by, point(px(-20.), px(-20.)), none);
    // Not over the title bar.
    assert_eq!(panel(&mut r).origin, point(px(0.), px(BELOW_TITLE_ROW)));
    let edge = point(px(1500.), px(900.));
    r.cx.simulate_mouse_move(edge, MouseButton::Left, none);
    let moved = panel(&mut r);
    assert_eq!(moved.bottom_right(), point(px(1440.), WINDOW.height));
    r.press("cmd-k", false);
    assert!(r.cx.debug_bounds("musical-typing").is_none());
    r.press("cmd-k", false);
    r.cx.simulate_mouse_move(body, MouseButton::Left, none);
    r.cx.simulate_mouse_up(body, MouseButton::Left, none);
    assert_eq!(panel(&mut r), moved);
    assert!(r.project(|p| *p == project));
    assert!(state(&r) == before);
}

#[gpui::test]
fn messages_stay_in_the_list_when_the_banner_is_gone(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.document.update(r.cx, |w, cx| {
        w.complain("The disk is full.", cx);
    });
    r.cx.run_until_parked();
    r.click_widget("dismiss-notice");
    let unread = |r: &mut Rig| r.cx.read(|cx| r.document.read(cx).notices.unread());
    assert_eq!(unread(&mut r), 1);
    r.cx.dispatch_action(crate::commands::ToggleMessages);
    assert!(r.cx.debug_bounds("messages").is_some());
    assert_eq!(unread(&mut r), 0);
}

#[gpui::test]
fn option_drag_on_a_trim_handle_stretches_the_same_source_window(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let old = r.project(|p| p.clip(DRUMS).unwrap().clone());
    let end = old.end();
    let edge = r.at(end - 32 * T, 1) + point(px(0.), px(36.));
    r.modified_drag(edge, edge - point(px(30.), px(0.)), Modifiers::alt());
    let changed = r.project(|p| p.clip(DRUMS).unwrap().clone());
    assert_eq!(changed.start, old.start);
    assert!(changed.end() < end && changed.stretch < 1.);
    assert_eq!(
        (changed.source_start, changed.source_end),
        (old.source_start, old.source_end)
    );
    r.press("cmd-z", false);
    assert_eq!(r.project(|p| p.clip(DRUMS).unwrap().clone()), old);
}

#[gpui::test]
fn discard_returns_to_the_position_before_recording(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let track = r.selected_track();
    r.document.update(r.cx, |w, cx| {
        w.change(cx, |s| s.insert_plugin(track, support::instrument(), None))
            .unwrap();
    });
    r.tick();
    r.cx.simulate_keystrokes("shift-k .");
    r.advance(50);
    let start = r.playhead();
    r.press("r", false);
    r.advance(300);
    assert!(r.transport().recording && r.playhead() > start);
    r.press("cmd-。", false);
    r.advance(50);
    assert!(!r.is_playing() && !r.transport().recording);
    assert!((r.playhead() - start).abs() < 1.);
}

#[gpui::test]
fn the_mixer_keeps_region_edits_out_and_passes_transport_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let at = r.at(BAR / 4, 0);
    r.click(at);
    r.cx.simulate_keystrokes(&crate::commands::pressed("x cmd-x backspace"));
    assert_eq!(r.selected(), [MIDI]);
    r.click(at);
    r.click_widget("mixer");
    r.press("backspace", false);
    assert_eq!(r.selected(), [MIDI]);
    r.cx.simulate_keystrokes("p x space");
    assert!(r.is_playing());
    r.click(at);
    r.press("backspace", false);
    assert!(r.project(|p| p.clip(MIDI).is_none()));
}

#[gpui::test]
fn menus_in_the_roll_cannot_cut_the_region(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let at = r.at(BAR / 4, 0);
    r.double_click(at);
    r.tick();
    r.press("right", false);
    r.click_widget("menu-functions");
    r.click_widget("Transpose +1 Semitone");
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    assert_eq!(
        r.project(|p| p.notes(source).iter().filter(|n| n.key == 58).count()),
        1
    );
    r.click_widget("menu-edit");
    r.click_widget("Cut");
    assert_eq!(r.selected(), [MIDI]);
}

#[gpui::test]
fn octaves_move_regions_and_notes_in_one_step_each(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (source, start) = r.project(|p| {
        let clip = p.clip(MIDI).unwrap();
        (clip.source, clip.source_start)
    });
    let keys =
        |r: &mut Rig| -> Vec<u8> { r.project(|p| p.notes(source).iter().map(|n| n.key).collect()) };
    let up = |keys: &[u8], by: u8| -> Vec<u8> { keys.iter().map(|k| k + by).collect() };
    let steps =
        |r: &mut Rig| (r.cx).read(|cx| r.document.read(cx).session().editor().history().len());
    let below_semitones = |r: &mut Rig, popup: Popup| {
        let shell = r.shell.clone();
        let labels =
            (r.cx).update(|window, cx| shell.update(cx, |s, cx| s.labels(popup, window, cx)));
        let at = labels.iter().position(|l| l == "Transpose −1 Semitone");
        labels[at.unwrap() + 1..][..2].to_vec()
    };
    let octaves = ["Transpose +1 Octave", "Transpose −1 Octave"];
    let before = keys(&mut r);

    // The selected region in the Tracks area.
    let at = r.at(BAR / 4, 0);
    r.click(at);
    assert_eq!(r.selected(), [MIDI]);
    assert_eq!(below_semitones(&mut r, Popup::Region), octaves);
    assert_eq!(below_semitones(&mut r, Popup::Functions), octaves);
    let first = steps(&mut r);
    r.press("alt-shift-up", false);
    assert_eq!(keys(&mut r), up(&before, 12));
    assert_eq!(steps(&mut r), first + 1);
    r.press("alt-shift-down", false);
    assert_eq!(keys(&mut r), before);
    r.press("cmd-z", false);
    assert_eq!(keys(&mut r), up(&before, 12), "one step");
    r.press("cmd-z", false);
    assert_eq!(keys(&mut r), before);

    // C8 has no octave above it. The region stays, without a step, as for a
    // semitone above the top key.
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            let note = moss_project_model::NewNote {
                hold: Default::default(),
                start,
                length: 100,
                key: 120,
                velocity: 90,
            };
            e.add_notes(source, &[note])
        })
        .unwrap();
    });
    let high = keys(&mut r);
    let first = steps(&mut r);
    r.press("alt-shift-up", false);
    assert_eq!((keys(&mut r), steps(&mut r)), (high.clone(), first));
    r.press("alt-up", false);
    assert_eq!((keys(&mut r), steps(&mut r)), (up(&high, 1), first + 1));
    r.press("cmd-z", false);
    r.press("cmd-z", false);
    assert_eq!(keys(&mut r), before);

    // The menus of the Piano Roll, for the selected note.
    r.double_click(at);
    r.tick();
    r.press("right", false);
    let note = |r: &mut Rig| {
        let selected =
            r.cx.read(|cx| r.shell.read(cx).roll.read(cx).selection().to_vec());
        let [id] = selected.as_slice() else {
            panic!("{selected:?}")
        };
        r.project(|p| {
            p.notes(source)
                .iter()
                .find(|n| n.id.raw() == *id)
                .unwrap()
                .key
        })
    };
    let key = note(&mut r);
    assert_eq!(below_semitones(&mut r, Popup::Notes), octaves);
    assert_eq!(below_semitones(&mut r, Popup::Functions), octaves);
    r.click_widget("menu-functions");
    r.click_widget("Transpose +1 Octave");
    assert_eq!(note(&mut r), key + 12);
    r.press("alt-shift-down", false);
    assert_eq!(note(&mut r), key);
    r.press("cmd-z", false);
    assert_eq!(note(&mut r), key + 12);
    r.click_widget("menu-functions");
    r.click_widget("Transpose −1 Octave");
    assert_eq!(note(&mut r), key);
}

#[gpui::test]
fn a_transposition_without_room_says_what_stayed(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (track, _) = r.clip(MIDI);
    // Two halves of one source: C3 in bar 1, and C8 in bar 2, which has no octave above it.
    let (left, right) = r.document.update(r.cx, |w, cx| {
        let halves = w.edit(cx, |e| {
            let ids: Vec<_> = e.project().clips_on(track).map(|c| c.id).collect();
            e.delete_clips(&ids)?;
            let left = e.add_midi_clip(track, 0, 2 * BAR, "Verse")?;
            let source = e.project().clip(left).unwrap().source;
            let notes = [(0, 60), (BAR, 120)].map(|(start, key)| moss_project_model::NewNote {
                hold: Default::default(),
                start,
                length: BAR / 4,
                key,
                velocity: 90,
            });
            e.add_notes(source, &notes)?;
            Ok((left, e.split_clips(&[left], BAR)?[0]))
        });
        halves.unwrap()
    });
    r.tick();
    let source = r.project(|p| p.clip(left).unwrap().source);
    let keys =
        |r: &mut Rig| -> Vec<u8> { r.project(|p| p.notes(source).iter().map(|n| n.key).collect()) };
    let steps =
        |r: &mut Rig| (r.cx).read(|cx| r.document.read(cx).session().editor().history().len());
    // What the banner says, which goes away with the next edit that works.
    let said = |r: &mut Rig| {
        let notice = (r.cx).read(|cx| r.document.read(cx).notices.banner().cloned());
        notice.map(|n| n.text.to_string())
    };
    let select = |r: &mut Rig, regions: &[ClipId]| {
        (r.document).update(r.cx, |w, cx| w.select(Some(track), regions.to_vec(), cx));
        r.tick();
    };
    let right_stayed = "“Verse” at bar 2 did not move, because a note would leave C−2 to G8. \
                        Transpose by less.";

    // The left half has room. The right one shows other notes, and does not hold it back.
    select(&mut r, &[left, right]);
    let first = steps(&mut r);
    r.press("alt-shift-up", false);
    assert_eq!((keys(&mut r), steps(&mut r)), (vec![72, 120], first + 1));
    assert_eq!(said(&mut r).as_deref(), Some(right_stayed));
    r.press("alt-shift-down", false);
    assert_eq!((keys(&mut r), said(&mut r)), (vec![60, 108], None));
    r.press("cmd-z", false);
    r.press("cmd-z", false);
    assert_eq!(keys(&mut r), [60, 120]);

    // Nothing moves, by key and by a number in the inspector.
    select(&mut r, &[right]);
    let first = steps(&mut r);
    r.press("alt-shift-up", false);
    assert_eq!(said(&mut r).as_deref(), Some(right_stayed));
    r.click_widget("dismiss-notice");
    let field = r.center("Transpose");
    r.double_click(field);
    r.frames();
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    r.enter_text("10");
    assert_eq!(said(&mut r).as_deref(), Some(right_stayed));
    assert_eq!((keys(&mut r), steps(&mut r)), (vec![60, 120], first));

    // The Piano Roll says it, too.
    r.click_widget("dismiss-notice");
    let at = r.at(BAR + BAR / 2, 0);
    r.double_click(at);
    r.tick();
    r.press("cmd-a", false);
    r.press("alt-shift-up", false);
    assert_eq!(
        said(&mut r).as_deref(),
        Some(
            "Nothing moved, because a note would leave C−2 to G8. Transpose by less or leave \
             that note out."
        )
    );
    assert_eq!((keys(&mut r), steps(&mut r)), (vec![60, 120], first));
}

#[gpui::test]
fn cut_is_unavailable_without_a_region(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let can_cut = |r: &mut Rig| {
        r.cx.update(|window, cx| window.is_action_available(&crate::commands::Cut, cx))
    };
    assert!(!can_cut(&mut r));
    let can_split = |r: &mut Rig| {
        r.cx.update(|window, cx| window.is_action_available(&crate::commands::Split, cx))
    };
    assert!(!can_split(&mut r));
    r.press(".", false);
    assert!(can_split(&mut r));
    let at = r.at(BAR / 4, 0);
    r.click(at);
    assert!(can_cut(&mut r));
    r.press("p", false);
    assert!(!can_cut(&mut r));
}

#[gpui::test]
fn closing_a_dialog_returns_delete_to_the_notes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let at = r.at(BAR / 4, 0);
    r.double_click(at);
    r.tick();
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    for command in ["/", "cmd-b"] {
        let count = r.project(|p| p.notes(source).len());
        r.press("right", false);
        r.press(command, false);
        r.cx.simulate_keystrokes("escape backspace");
        assert_eq!(r.selected(), [MIDI]);
        assert_eq!(r.project(|p| p.notes(source).len()), count - 1);
        r.tick();
    }
}

#[gpui::test]
fn the_right_button_opens_the_menu_of_a_track(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (track, _) = r.clip(DRUMS);
    let muted = |r: &mut Rig| r.project(|p| p.track(track).unwrap().muted);
    let count = r.project(|p| p.track_count());
    assert_ne!(
        r.cx.read(|cx| r.document.read(cx).selection().track),
        Some(track)
    );
    let header = r.header(1, 90., 29.);
    r.right_click(header);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Track));
    assert_eq!(
        r.cx.read(|cx| r.document.read(cx).selection().track),
        Some(track)
    );
    // Nothing was pressed yet.
    assert!(r.timeline(|t| t.gesture.is_none()));
    r.click_widget("Mute");
    assert!(muted(&mut r));
    assert_eq!(r.shell(|s| s.open_popup), None);

    // Audio goes on an audio track. Only instruments are rendered for others.
    r.right_click(header);
    assert!(r.cx.debug_bounds("Import Audio File…").is_some());
    assert!(r.cx.debug_bounds("Render for Others").is_none());
    r.click_widget("Rename Track…");
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    r.enter_text("Kick");
    assert_eq!(r.project(|p| p.track(track).unwrap().name.clone()), "Kick");
    // The key command of Logic for the same.
    r.cx.simulate_keystrokes(&crate::commands::pressed("shift-enter cmd-a"));
    r.enter_text("Snare");
    assert_eq!(r.project(|p| p.track(track).unwrap().name.clone()), "Snare");

    r.right_click(header);
    r.click_widget("New Track with Duplicate Settings");
    assert_eq!(r.project(|p| p.track_count()), count + 1);
}

#[gpui::test]
fn the_right_button_selects_a_region_unless_it_is_selected(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let start = r.clip(DRUMS).1;
    let drums = r.at(start + 100 * T, 1);
    r.right_click(drums);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Region));
    assert_eq!(r.selected(), [DRUMS]);
    // It was not selected before, and the menu already knows what can be done now.
    r.click_widget("Cut");
    assert!(r.project(|p| p.clip(DRUMS).is_none()));
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-z cmd-a"));
    let all = r.selected();
    assert!(all.len() > 1);
    r.right_click(drums);
    assert_eq!(r.selected(), all);
    r.click_widget("Mute");
    assert!(r.project(|p| p.clips().all(|clip| clip.muted)));
    assert_eq!(r.clip(DRUMS).1, start, "nothing has moved");

    // Notes have more commands than audio.
    let midi = r.at(BAR / 4, 0);
    r.press("escape", false);
    r.click(drums);
    r.right_click(drums);
    assert!(r.cx.debug_bounds("Open in Piano Roll").is_none());
    r.right_click(midi);
    assert_eq!(r.selected(), [MIDI]);
    r.click_widget("Open in Piano Roll");
    assert!(r.cx.debug_bounds("region-editor").is_some());
}

#[gpui::test]
fn an_empty_place_has_a_menu_too(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a backspace"));
    assert_eq!(r.project(|p| p.clips().len()), 0);
    let track = r.project(|p| p.tracks_in_order()[0].id);
    let at = r.at(BAR + T, 0);
    context_click(r.cx, at);
    r.frames();
    assert!(matches!(
        r.shell(|s| s.open_popup),
        Some(Popup::Lane(Some((id, _)))) if id == track
    ));
    assert!(r.timeline(|t| t.gesture.is_none()));
    r.click_widget("Create Empty MIDI Region");
    let clips = r.project(|p| p.clips().map(|c| (c.track, c.start)).collect::<Vec<_>>());
    assert_eq!(clips, [(track, BAR)]);

    // The next one opens where the pointer is, without a click to close the first.
    r.right_click(at);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Region));
    // Beside the menu that is open.
    let audio = r.at(BAR / 2, 2);
    r.right_click(audio);
    assert!(matches!(r.shell(|s| s.open_popup), Some(Popup::Lane(_))));
    assert!(r.cx.debug_bounds("Create Empty MIDI Region").is_none());
    r.press("escape", false);
    assert_eq!(r.shell(|s| s.open_popup), None);
    // There is no menu for the ruler.
    let ruler = r.in_seek_strip(2 * BAR);
    r.right_click(ruler);
    assert_eq!(r.shell(|s| s.open_popup), None);
    assert_eq!(r.playhead(), 0.0);
}

#[gpui::test]
fn the_right_button_opens_the_menu_of_the_notes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.tick();
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    let notes = r.project(|p| p.notes(source).len());
    let first = r.project(|p| {
        let notes = p.notes(source);
        *notes.iter().min_by_key(|n| (n.start, n.key)).unwrap()
    });
    let selected = |r: &mut Rig| {
        r.cx.read(|cx| r.shell.read(cx).roll.read(cx).selection().to_vec())
    };
    let shell = r.shell.clone();
    let at = r.cx.read(|cx| {
        let roll = shell.read(cx).roll.read(cx);
        roll.middle_of(first.id.raw()).unwrap()
    });
    r.right_click(at);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Notes));
    assert_eq!(selected(&mut r), [first.id.raw()]);
    r.click_widget("Delete");
    assert_eq!(r.project(|p| p.notes(source).len()), notes - 1);
    assert!(r.project(|p| p.clip(MIDI).is_some()));
    r.tick();

    // Where the note was, there is nothing now. Notes are small: to miss one must not
    // cost the selection.
    r.right_click(at);
    assert_eq!(selected(&mut r), [0; 0]);
    r.click_widget("Select All");
    r.right_click(at);
    assert_eq!(selected(&mut r).len(), notes - 1);
    let keys = |r: &mut Rig| -> u32 {
        r.project(|p| p.notes(source).iter().map(|n| u32::from(n.key)).sum())
    };
    let before = keys(&mut r);
    r.click_widget("Transpose +1 Semitone");
    assert_eq!(keys(&mut r), before + notes as u32 - 1);
}

#[gpui::test]
fn take_over_is_in_the_menus_and_in_the_piano_roll(cx: &mut TestAppContext) {
    use moss_project_model::{Device, Person, PersonId};
    let mut r = Rig::new(cx);
    let kim = Person {
        id: PersonId::from_raw(333),
        name: "Kim".into(),
        colour: None,
    };
    let (track, _) = r.clip(MIDI);
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.introduce(&kim)?;
            let organ = Device::Plugin(support::instrument());
            let slot = e.add_slot(track, organ, None, None)?;
            e.hand_over_slot(slot, kim.id)
        })
        .unwrap();
    });
    let lock = |r: &mut Rig| r.cx.read(|cx| r.document.read(cx).notes_locked_by(source));
    const TAKE_OVER: &str = "Take Over “Fake Organ” from Kim";
    let (header, region) = (r.header(0, 90., 29.), r.at(BAR / 4, 0));
    for place in [header, region] {
        assert_eq!(lock(&mut r), Some(kim.id));
        r.right_click(place);
        r.click_widget(TAKE_OVER);
        assert_eq!(lock(&mut r), None);
        r.right_click(place);
        assert!(r.cx.debug_bounds(TAKE_OVER).is_none());
        r.press("escape", false);
        r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-z"));
    }
    assert_eq!(lock(&mut r), Some(kim.id));
    r.double_click(region);
    r.tick();
    r.click_widget("roll-take-over");
    assert_eq!(lock(&mut r), None);
    r.tick();
    assert!(r.cx.debug_bounds("roll-take-over").is_none());

    // Nothing of that is there without somebody else.
    let drums = r.header(1, 90., 29.);
    r.right_click(drums);
    assert!(r.cx.debug_bounds(TAKE_OVER).is_none());
}

#[gpui::test]
fn an_open_input_menu_follows_a_smaller_interface(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.document.update(r.cx, |w, cx| {
        w.session_mut().use_offline_input(18);
        w.select_track(TrackId::from_raw(2), cx);
    });
    r.tick();
    r.click_widget("input-slot");
    r.frames();
    assert!(r.cx.debug_bounds("Input 17–18").is_some());
    r.document.update(r.cx, |w, _| {
        w.session_mut().use_offline_input(1);
    });
    r.tick();
    r.frames();
    assert!(r.cx.debug_bounds("Input 17–18").is_none());
    assert!(r.cx.debug_bounds("Input 1").is_some());
}

#[gpui::test]
fn redo_works_while_the_recording_is_still_being_written(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.document.update(r.cx, |w, cx| {
        w.session_mut().use_offline_input(2);
        w.select_track(TrackId::from_raw(2), cx);
    });
    r.tick();
    r.press("r", false);
    r.press("space", false);
    let previews = |r: &Rig| r.document.read_with(r.cx, |w, _| w.recording().len());
    assert_eq!(previews(&r), 1);
    r.press("cmd-z", false);
    r.frames();
    assert_eq!(previews(&r), 0);
    r.press("cmd-shift-z", false);
    assert_eq!(previews(&r), 1);
    r.document
        .update(r.cx, |w, _| w.session_mut().cancel_recording());
}

#[gpui::test]
fn the_last_pair_of_a_64_channel_interface_is_reachable(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let track = TrackId::from_raw(2);
    r.document.update(r.cx, |w, cx| {
        w.session_mut().use_offline_input(64);
        w.select_track(track, cx);
    });
    r.tick();
    r.click_widget("input-slot");
    r.frames();
    let list = r.cx.debug_bounds("menu-inputs-list").unwrap();
    r.scroll(
        list.center(),
        point(px(0.), px(-3000.)),
        Modifiers::default(),
    );
    r.frames();
    let last = r.cx.debug_bounds("Input 63–64").unwrap();
    assert!(list.contains(&last.center()), "{last:?} in {list:?}");
    assert_eq!(last.size.height, px(24.));
    r.click_widget("Input 63–64");
    r.tick();
    let chosen = r
        .document
        .read_with(r.cx, |w, _| w.session().track_input(track));
    assert_eq!(chosen.to_string(), "Input 63–64");
}

#[gpui::test]
fn replace_selects_the_new_track_before_refresh(cx: &mut TestAppContext) {
    use moss_project_session::{BounceSource, Destination, InPlaceOptions};
    let parts = support::Rig::without_project("replace");
    let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
    let keys = session
        .edit(|e| {
            e.add_track(TrackKind::Audio, "Drums", None)?;
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            let clip = e.add_midi_clip(track, 0, TICKS_PER_QUARTER, "Phrase")?;
            let source = e.project().clip(clip).unwrap().source;
            e.add_notes(
                source,
                &[moss_project_model::NewNote {
                    hold: Default::default(),
                    start: 0,
                    length: 1000,
                    key: 60,
                    velocity: 90,
                }],
            )?;
            Ok(track)
        })
        .unwrap();
    session
        .insert_plugin(keys, support::instrument(), None)
        .unwrap();
    let mut rig = Rig::with(session, parts, cx);
    rig.document.update(rig.cx, |w, cx| {
        w.select_track(keys, cx);
        let options = InPlaceOptions {
            destination: Destination::Replace,
            ..Default::default()
        };
        w.session_mut()
            .bounce_in_place(BounceSource::Tracks(vec![keys]), options)
            .unwrap();
    });
    let start = std::time::Instant::now();
    while rig.cx.read(|cx| {
        rig.document
            .read(cx)
            .session()
            .bounce_jobs()
            .next()
            .is_some()
    }) {
        assert!(start.elapsed() < support::LIMIT);
        rig.tick();
        std::thread::sleep(Duration::from_millis(2));
    }
    let (new, region) = rig.project(|p| {
        assert!(p.track(keys).is_none());
        let c = p.clips().next().unwrap();
        (c.track, c.id)
    });
    assert_eq!(rig.selected_track(), new);
    assert_eq!(rig.selected(), [region]);
    assert_eq!(
        rig.cx
            .read(|cx| rig.document.read(cx).session().selected_track()),
        Some(new)
    );
}

#[gpui::test]
fn cancel_belongs_to_the_displayed_job(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let folder = rig.parts.folder().to_owned();
    let ids = rig.document.update(rig.cx, |w, _| {
        ["A", "B", "C"].map(|name| {
            w.session_mut()
                .bounce(
                    &folder.join(name),
                    moss_project_session::BounceRange::Ticks(0, 1000),
                    moss_media_files::Format::Float32,
                )
                .unwrap()
        })
    });
    rig.tick();
    let pos = rig.center("cancel-bounce");
    rig.cx
        .simulate_mouse_down(pos, MouseButton::Left, Modifiers::default());
    rig.document
        .update(rig.cx, |w, _| assert!(w.session_mut().cancel(ids[0])));
    rig.tick();
    rig.cx
        .simulate_mouse_up(pos, MouseButton::Left, Modifiers::default());
    let front = |rig: &Rig| {
        rig.cx.read(|cx| {
            rig.document
                .read(cx)
                .session()
                .bounce_jobs()
                .next()
                .map(|j| j.0)
        })
    };
    assert_eq!(front(&rig), Some(ids[1]));
    rig.click(pos);
    rig.tick();
    rig.second_click(pos);
    assert_eq!(front(&rig), Some(ids[2]));
}
