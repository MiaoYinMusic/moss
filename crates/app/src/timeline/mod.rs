//! The timeline view: state and input. Drawing is in [`crate::timeline::paint`].

pub(super) mod automation;
#[cfg(feature = "capture")]
pub(super) mod capture;
pub(super) mod files;
mod gain;
pub(super) mod global_tracks;
pub(super) mod grid;
pub(super) mod paint;
pub(super) mod region_automation;
pub(super) mod region_clipboard;
pub(super) mod regions;
pub(super) mod ruler;
pub(super) mod takes;
pub(super) mod track_header;
pub(super) mod viewport;
pub(super) mod waveform;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, CursorStyle, Entity, EventEmitter, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, PinchEvent, Pixels, Point, Render, ScrollEvent, TouchPhase,
    Window, point, prelude::*, px, size,
};
use moss_project_model::{ChangeId, Clip, ClipId, EditError, Ticks, TrackId};
use serde::{Deserialize, Serialize};

use crate::benchmark::Bench;
use crate::benchmark::frame_stats::FrameClock;
use crate::menus::{OpenMenu, Popup};
use crate::mixer::channel_strip::StripEvent;
use crate::mixer::plugin_menu::PluginCatalog;
use crate::project_window::new_track::NewTrack;
use crate::project_window::track_dialogs::Dialog;
use crate::project_window::workspace::{Command, ProjectChanged, Recorded, Selection, Workspace};
use crate::timeline::automation::{Automation, CurveDrag};
use crate::timeline::global_tracks::{BoxDrag, ChordDrag, Globals, Selected, TempoDrag, Visible};
use crate::timeline::grid::Grid;
use crate::timeline::paint::TimelineElement;
use crate::timeline::region_clipboard::Clipboard;
use crate::timeline::regions::{Band, Preview, RegionDrag};
use crate::timeline::ruler::{Locators, RangeDrag, SignatureDrag, Strip};
use crate::timeline::takes::{Swipe, Takes};
use crate::timeline::track_header::HeaderDrag;
use crate::timeline::viewport::{Extent, FormerViews, TRACK_HEIGHT, Viewport, ZoomLevels};
use crate::widgets::{self, CtrlOfPress};

pub const HEADER_WIDTH: f32 = 250.0;
pub const RULER_HEIGHT: f32 = 38.0;

/// Things stay put until the pointer has moved this far, so that a click with
/// an unsteady hand moves nothing.
const DRAG_THRESHOLD: f32 = 3.0;

/// From this far aside, a drag is about time or length. Closer, it is one up or down, or a slip.
/// Song sections, signatures and the tempo have no such rule.
pub const SIDEWAYS: f32 = 4.0;

/// What a press in the lanes does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// Selects, moves and trims.
    #[default]
    Pointer,
    /// Draws automation, and adds regions.
    Pencil,
    /// Splits regions.
    Scissors,
    /// Changes the volume of audio regions.
    Gain,
}

pub struct Timeline {
    /// For the instrument of a new track.
    pub catalog: Entity<Rc<PluginCatalog>>,
    pub panels: Option<Entity<crate::effect_panel::Panels>>,
    pub document: Entity<Workspace>,
    pub viewport: Viewport,
    pub areas: Areas,
    pub levels: HashMap<TrackId, [f32; 2]>,
    pub files: Option<files::FileDrag>,
    pub preview: Preview,
    pub clipboard: Clipboard,
    /// The originals and each paste since the last copy or cut.
    pasted: Vec<Vec<ClipId>>,
    /// The start and end of a stopped paste, by alternative and change, for undo and redo.
    paste_playheads: HashMap<(ChangeId, ChangeId), (Ticks, Ticks)>,
    pub before_drag: Selection,
    /// Of the last press.
    ctrl: CtrlOfPress,
    /// The regions that were selected when the button went down on one of them. These move,
    /// whatever is selected meanwhile.
    held: Vec<ClipId>,
    pub moving_tracks: Vec<TrackId>,
    pub focus: gpui::FocusHandle,
    pub dialog: Option<Dialog>,
    /// The cards for the first track, as long as there is none.
    pub first: Option<Entity<NewTrack>>,
    /// The same cards, when somebody else has added a track. If they are in use, the window
    /// puts them into the dialog as soon as nothing else has the keys.
    pub waiting: Option<Entity<NewTrack>>,
    pub tool: Tool,
    pub drag_mode: moss_project_model::DragMode,
    pub takes: Takes,
    stack_view: moss_project_session::StackView,
    pub automation: Automation,
    pub hover: Option<(ClipId, Point<Pixels>)>,
    pub gesture: Option<Gesture>,
    /// For what is under the pointer.
    pub cursor: Option<CursorStyle>,

    /// As in the session, see [`Workspace::session`].
    pub cycle: Locators,
    pub punch: Locators,
    pub grid: Grid,
    /// Whether the view follows the playhead.
    pub catch: bool,
    pub globals: Globals,
    pub bench: Option<Bench>,
    /// The latest point that playback or a loop has reached. It can lie after
    /// the last clip, and one must be able to scroll there. Never shrinks, or
    /// the view would jump on a seek back.
    reached: Ticks,
    pub playing: bool,
    /// A command has moved the playhead, maybe out of view.
    has_jumped: bool,
    former: FormerViews,
    /// The view after the last zoom to fit.
    fitted: Option<Viewport>,
    frames: FrameClock,
    scrolled_at: Option<Instant>,
    scroll_zooms: bool,
}

/// How the timeline is looked at. Comes back when the project is opened again.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    viewport: Viewport,
    grid: Grid,
    catch: bool,
    shows_globals: bool,
    // Saved separately so 0.2.1 can still change the window layout.
    #[serde(skip)]
    pub(crate) shows_automation: bool,
    #[serde(skip)]
    pub(crate) globals: Visible,
}

impl Default for View {
    fn default() -> Self {
        Self {
            viewport: Viewport::default(),
            grid: Grid::default(),
            catch: true,
            shows_globals: false,
            shows_automation: false,
            globals: Visible::default(),
        }
    }
}

impl EventEmitter<crate::project_window::control_bar_input::Subject> for Timeline {}

/// The user wants to look into this region.
pub struct OpenEditor(pub ClipId);

/// The timeline's clipboard now takes precedence over the Piano Roll's.
pub struct Copied;

impl EventEmitter<OpenEditor> for Timeline {}
impl EventEmitter<Copied> for Timeline {}
impl EventEmitter<OpenMenu> for Timeline {}
impl EventEmitter<StripEvent> for Timeline {}

/// Where the parts of the timeline were last laid out, in window coordinates.
#[derive(Clone, Copy, Debug, Default)]
pub struct Areas {
    pub headers: Bounds<Pixels>,
    pub cycle: Bounds<Pixels>,
    /// Empty while Autopunch is off.
    pub punch: Bounds<Pixels>,
    pub seek: Bounds<Pixels>,
    /// The global tracks. Empty if they are hidden.
    pub globals: Bounds<Pixels>,
    pub lanes: Bounds<Pixels>,
}

impl Areas {
    fn split(bounds: Bounds<Pixels>, globals: f32, autopunch: bool) -> Self {
        let left = px(HEADER_WIDTH);
        let width = (bounds.size.width - left).max(px(1.0));
        let mut top = px(0.0);
        let mut row = |height: Pixels| {
            let row = Bounds::new(bounds.origin + point(left, top), size(width, height));
            top += height;
            row
        };
        let (cycle, punch) = if autopunch { (12., 10.) } else { (16., 0.) };
        let seek = RULER_HEIGHT - cycle - punch;
        let cycle = row(px(cycle));
        let punch = row(px(punch));
        let seek = row(px(seek));
        let globals = row(px(globals));
        let height = (bounds.bottom() - globals.bottom()).max(px(1.0));
        Self {
            headers: Bounds::new(point(bounds.left(), globals.bottom()), size(left, height)),
            cycle,
            punch,
            seek,
            globals,
            lanes: row(height),
        }
    }

    fn strip_at(&self, at: Point<Pixels>) -> Option<Strip> {
        if self.cycle.contains(&at) {
            Some(Strip::Cycle)
        } else if self.punch.size.height > px(0.) && self.punch.contains(&at) {
            Some(Strip::Punch)
        } else {
            None
        }
    }
}

/// What is being dragged. Nothing in the project changes until the button is
/// released, so one drag is one undo step and one operation for collaborators.
#[derive(Clone, Debug)]
pub enum Gesture {
    Region(RegionDrag),
    Gain(gain::GainDrag),
    Band(Band),
    Header(HeaderDrag),
    Range(RangeDrag),
    Signature(SignatureDrag),
    /// Of a marker or a section.
    Box(BoxDrag),
    Chord(ChordDrag),
    Tempo(TempoDrag),
    Swipe(Swipe),
    Listen(ClipId),
    Curve(CurveDrag),
    Playhead {
        at: Ticks,
    },
    /// An area drawn with the Zoom tool.
    Zoom {
        pressed: Point<Pixels>,
        now: Point<Pixels>,
    },
    /// Down or up from `pressed`. `view` is the one from before.
    RulerZoom {
        pressed: Point<Pixels>,
        view: Viewport,
    },
}

impl Timeline {
    pub fn new(
        document: Entity<Workspace>,
        catalog: Entity<Rc<PluginCatalog>>,
        bench: Option<Bench>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&document, |this, _, cx| {
            this.sync_with_document(cx);
            cx.notify();
        })
        .detach();
        // Shared edits can change both lane counts and track order.
        cx.subscribe(&document, |this, _, _: &ProjectChanged, cx| {
            this.show_initial_globals(false, cx);
            this.layout_lanes(cx);
        })
        .detach();
        // As in Logic, one sees at once what there is to choose from.
        cx.subscribe(&document, |this, _, Recorded(regions), cx| {
            this.show_takes(regions, true, cx);
        })
        .detach();
        let mut this = Self {
            catalog,
            panels: None,
            drag_mode: document.read(cx).session().drag_mode(),
            document,
            viewport: Viewport::default(),
            areas: Areas::default(),
            levels: HashMap::new(),
            files: None,
            preview: Preview::default(),
            clipboard: Clipboard::default(),
            pasted: Vec::new(),
            paste_playheads: HashMap::new(),
            before_drag: Selection::default(),
            ctrl: CtrlOfPress::default(),
            held: Vec::new(),
            moving_tracks: Vec::new(),
            focus: cx.focus_handle(),
            dialog: None,
            first: None,
            waiting: None,
            tool: Tool::default(),
            takes: Takes::default(),
            stack_view: moss_project_session::StackView::default(),
            automation: Automation::default(),
            hover: None,
            gesture: None,
            cursor: None,
            cycle: Locators::default(),
            punch: Locators::default(),
            grid: Grid::default(),
            catch: true,
            globals: Globals::default(),
            bench,
            reached: 0,
            playing: false,
            has_jumped: false,
            former: FormerViews::default(),
            fitted: None,
            frames: FrameClock::default(),
            scrolled_at: None,
            scroll_zooms: false,
        };
        this.sync_with_document(cx);
        this
    }

    pub fn view(&self) -> View {
        View {
            viewport: self.viewport,
            grid: self.grid,
            catch: self.catch,
            shows_globals: self.globals.is_shown,
            shows_automation: self.automation.is_shown,
            globals: self.globals.visible,
        }
    }

    pub fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.viewport = view.viewport;
        self.grid = view.grid;
        self.catch = view.catch;
        self.globals.is_shown = view.shows_globals;
        self.globals.visible = view.globals;
        self.automation.is_shown = view.shows_automation;
        self.layout_lanes(cx);
        cx.notify();
    }

    fn sync_with_document(&mut self, cx: &mut Context<Self>) {
        let document = self.document.read(cx);
        if document.is_closed() {
            self.dialog = None;
            self.clear_files(cx);
            return;
        }
        // Disclosure is local. Even a mixer click can change the row of
        // every take and automation lane below the stack without an edit.
        if self.stack_view != document.session().stack_view {
            self.stack_view.clone_from(&document.session().stack_view);
            self.layout_lanes(cx);
        }
        let transport = document.session().transport();
        if let Some((start, end)) = transport.cycle {
            let is_on = transport.cycle_is_on;
            self.cycle = Locators { start, end, is_on };
        }
        let previous_punch = self.punch;
        let (start, end) = transport.punch.unwrap_or_default();
        self.punch = Locators {
            start,
            end,
            is_on: transport.punch_is_on,
        };
        self.catch |= transport.playing && !self.playing;
        self.playing = transport.playing;
        let project = document.project();
        self.levels.retain(|id, _| project.track(*id).is_some());
        if let Some(Dialog::Delete(ids)) = &mut self.dialog {
            ids.retain(|id| project.track(*id).is_some());
            if ids.is_empty() {
                self.dialog = None;
            }
        }
        self.moving_tracks
            .retain(|id| project.track(*id).is_some_and(|t| t.is_shown));
        if self.moving_tracks.is_empty()
            && matches!(self.gesture, Some(Gesture::Header(drag)) if drag.ordering())
        {
            self.gesture = None;
        }
        let is_gone = |gesture: &mut Gesture| match gesture {
            Gesture::Gain(drag) => project.clip(drag.id).is_none(),
            Gesture::Region(drag) => {
                project.clip(drag.id).is_none()
                    || project.clip(drag.target()).is_none()
                    || !drag.crossfade_is_current(document)
            }
            Gesture::Header(drag) => !drag.ordering() && project.track(drag.track).is_none(),
            // A recording keeps the range that it began with, so the ruler shows that one.
            Gesture::Range(drag) => {
                drag.strip == Strip::Punch
                    && (self.punch != previous_punch || drag.moving && transport.recording)
            }
            Gesture::Box(drag) => !drag.is_in(project),
            Gesture::Chord(drag) => !drag.refresh(project),
            Gesture::Signature(drag) => !drag.is_in(project),
            Gesture::Swipe(swipe) => !swipe.is_current(project),
            Gesture::Curve(drag) => {
                project.track(drag.lane.track).is_none() || drag.is_gone(project)
            }
            _ => false,
        };
        self.automation.follow_selection(document);
        if !document.selection().regions.is_empty() {
            self.globals.selected = Selected::Nothing;
        }
        let gone = self.gesture.as_mut().is_some_and(is_gone);
        // Nobody has chosen the track that comes up in its place.
        let mut targets = self.preview.iter().map(|clip| clip.track);
        let target = targets.find(|track| project.track(*track).is_none());
        if let Some(Dialog::Automation(placement, _)) = &self.dialog
            && let Some(error) = placement.missing(project)
        {
            self.dialog = None;
            self.complain(error, cx);
        }
        if let Some(track) = target.filter(|_| !gone) {
            self.complain(EditError::NoSuchTrack(track), cx);
        }
        if gone || target.is_some() {
            self.cancel_gain(cx);
            if let Some(Gesture::Header(drag)) = self.gesture {
                self.cancel_header(drag, cx);
            }
            self.gesture = None;
            self.preview.clear();
            self.show_sample(None, cx);
        }
        // The rows can have moved under a still pointer, and those of the lanes are only laid out
        // after this if the same change also selected something.
        if let Some(Gesture::Region(drag)) = &mut self.gesture {
            drag.other_regions_end = None;
            self.layout_lanes(cx);
            self.follow_pointer(cx);
        }
        self.check_selected_global(cx);
        self.offer_first_track(cx);
    }

    pub fn selected_clip<'a>(&self, cx: &'a Context<Self>) -> Option<&'a Clip> {
        self.document
            .read(cx)
            .selected_regions()
            .min_by_key(|c| c.start)
    }

    // ---- playhead --------------------------------------------------------

    /// Moves the playhead, and brings it into view.
    pub fn go_to(&mut self, tick: Ticks, cx: &mut Context<Self>) {
        self.seek(tick, cx);
        self.show_playhead(cx);
    }

    /// Brings it into view, after a command has moved it.
    pub fn show_playhead(&mut self, cx: &mut Context<Self>) {
        self.has_jumped = true;
        self.catch = true;
        cx.notify();
    }

    pub fn seek(&mut self, tick: Ticks, cx: &mut Context<Self>) {
        self.catch = true;
        self.document
            .update(cx, |w, cx| w.with_session(cx, |session| session.seek(tick)));
        cx.notify();
    }

    pub fn go_to_previous_bar(&mut self, cx: &mut Context<Self>) {
        let playhead = self.document.read(cx).playhead() as Ticks;
        let bars = self.document.read(cx).project().bars();
        let bar = bars.at(playhead);
        // During playback the playhead has left the bar line before one can
        // press the key again.
        let is_at_start = match self.playing {
            true => playhead < bar.start + bar.signature.beat_length(),
            false => playhead == bar.start,
        };
        let back = i64::from(is_at_start);
        self.go_to(bars.get(bar.index - back).start, cx);
    }

    pub fn go_to_next_bar(&mut self, cx: &mut Context<Self>) {
        let playhead = self.document.read(cx).playhead() as Ticks;
        let end = self.document.read(cx).project().bars().at(playhead).end;
        self.go_to(end, cx);
    }

    pub fn toggle_snap(&mut self, cx: &mut Context<Self>) {
        self.grid.is_on = !self.grid.is_on;
        cx.notify();
    }

    pub fn toggle_catch(&mut self, cx: &mut Context<Self>) {
        self.catch = !self.catch;
        self.has_jumped = self.catch;
        cx.notify();
    }

    // ---- editing ---------------------------------------------------------

    pub fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if !self.delete_selected_points(cx) && !self.delete_selected_global(cx) {
            self.edit_selection(cx, |e, ids| e.delete_clips(ids));
        }
    }

    pub fn perform(&self, command: Command, cx: &mut Context<Self>) {
        self.document
            .update(cx, |document, cx| document.perform(command, cx));
    }

    pub fn extent(&self, cx: &Context<Self>) -> Extent {
        let project = self.document.read(cx).project();
        let recording = self.document.read(cx).recording();
        Extent {
            width: self.areas.lanes.size.width.into(),
            height: self.areas.lanes.size.height.into(),
            end: project
                .end()
                .max(self.end_of_globals(project))
                .max(self.reached)
                .max(if self.punch.is_on { self.punch.end } else { 0 })
                .max(recording.iter().map(|r| r.end).max().unwrap_or(0)),
            tracks: self.document.read(cx).session().visible_tracks(false).len(),
            between: self.lanes_above(self.document.read(cx).session().visible_tracks(false).len()),
        }
    }

    /// Called once per frame, before painting.
    pub fn prepare_frame(&mut self, bounds: Bounds<Pixels>, playhead: f64, cx: &Context<Self>) {
        self.areas = Areas::split(bounds, self.globals.height(), self.punch.is_on);
        self.reached = self.reached.max(playhead as Ticks).max(self.cycle.end);
        let extent = self.extent(cx);
        if let Some(bench) = &mut self.bench {
            bench.animate(&mut self.viewport, extent);
        }
        self.viewport.clamp(extent);
        let is_moving = self.playing || std::mem::take(&mut self.has_jumped);
        if self.catch && is_moving && self.gesture.is_none() && self.bench.is_none() {
            self.viewport.follow(playhead, extent);
        }
        // Whatever has scrolled or zoomed it, what one sees is what lands.
        if matches!(self.gesture, Some(Gesture::Region(drag)) if drag.view != self.viewport) {
            self.follow_pointer(cx);
        }
    }

    /// Called once per frame, after painting. `refresh` is the time between
    /// refreshes of the display, if known.
    pub fn finish_frame(&mut self, started: Instant, quads: usize, refresh: Option<Duration>) {
        let frame = self.frames.finish(started, quads);
        if let (Some(bench), Some(frame)) = (&mut self.bench, frame) {
            bench.record(frame, refresh);
        }
    }

    // ---- input -----------------------------------------------------------

    pub fn scrolled(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        // Decide between scrolling and zooming once per gesture. Momentum
        // events keep arriving after the keys are released and must not switch.
        // Mouse wheels report no phases, hence the pause test.
        let paused = self
            .scrolled_at
            .is_none_or(|at| at.elapsed() > Duration::from_millis(150));
        if event.touch_phase == TouchPhase::Started || paused {
            self.scroll_zooms = widgets::wheel_zooms(event.modifiers);
        }
        self.scrolled_at = Some(Instant::now());

        let delta = event.delta.pixel_delta(px(20.0));
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        let extent = self.extent(cx);
        if self.scroll_zooms {
            let x = self.lane_position(event.position).x;
            self.viewport
                .zoom_by_way(x.into(), widgets::wheel_zoom(event), extent);
        } else {
            self.viewport.pan(dx, dy, extent);
            // Otherwise the view would jump back at once.
            if self.playing && dx != 0.0 {
                self.catch = false;
            }
        }
        cx.notify();
    }

    pub fn pinched(&mut self, event: &PinchEvent, cx: &mut Context<Self>) {
        self.scrolled_at = Some(Instant::now());
        let x = self.lane_position(event.position).x;
        let factor = 1.0 + f64::from(event.delta);
        let extent = self.extent(cx);
        self.viewport.zoom_at(x.into(), factor, extent);
        cx.notify();
    }

    /// Zooms with the keyboard. What the user works on stays where it is: the
    /// selected clip, or else the playhead, or else the middle of the view.
    pub fn zoom_by(&mut self, factor: f64, cx: &mut Context<Self>) {
        let width = f32::from(self.areas.lanes.size.width);
        let playhead = self.document.read(cx).playhead();
        let selected = self.selected_clip(cx);
        let x = [
            selected.map_or(playhead, |clip| clip.start as f64),
            playhead,
        ]
        .map(|tick| self.viewport.x_of(tick))
        .into_iter()
        .find(|x| (0.0..=width).contains(x))
        .unwrap_or(width / 2.0);
        let extent = self.extent(cx);
        self.viewport.zoom_at(x, factor, extent);
        cx.notify();
    }

    /// Makes the tracks higher. The selected clip, or else the middle of the
    /// view, stays where it is.
    pub fn zoom_tracks_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        let height = f32::from(self.areas.lanes.size.height);
        let y = self
            .selected_clip(cx)
            .and_then(|clip| self.visible_row(clip.track, cx))
            .map(|row| self.y_of_row(row))
            .filter(|y| (0.0..=height).contains(y))
            .unwrap_or(height / 2.0);
        // The lanes of takes keep their height.
        let takes = self.row_at(y).map_or(0.0, |row| {
            let below = y - self.y_of_row(row) - self.viewport.track_height();
            self.lanes_above(row) + below.clamp(0.0, self.lanes_below(row))
        });
        let extent = self.extent(cx);
        (self.viewport).zoom_tracks_at(y - takes, factor, extent);
        cx.notify();
    }

    pub fn set_zoom_levels(&mut self, levels: ZoomLevels, cx: &mut Context<Self>) {
        let (horizontal, vertical) = self.viewport.factors_to(levels, TRACK_HEIGHT);
        if levels.horizontal != self.viewport.zoom_levels(TRACK_HEIGHT).horizontal {
            self.zoom_by(horizontal, cx);
        } else {
            self.zoom_tracks_by(vertical, cx);
        }
    }

    /// Fills the view with the selection, or else with everything. Doing it
    /// again brings back the view as it was before.
    pub fn zoom_to_fit(&mut self, cx: &mut Context<Self>) {
        let extent = self.extent(cx);
        if self.fitted.take() == Some(self.viewport)
            && self.former.go_back(&mut self.viewport, extent)
        {
            return cx.notify();
        }
        let before = self.viewport;
        let project = self.document.read(cx).project();
        let (time, rows) = if let Some((start, end)) = self.selection_range(cx) {
            let rows = self
                .document
                .read(cx)
                .selected_regions()
                .filter_map(|c| self.visible_row(c.track, cx));
            let (a, b) = rows.fold(
                (
                    self.document.read(cx).session().visible_tracks(false).len(),
                    0,
                ),
                |(a, b), i| (a.min(i), b.max(i + 1)),
            );
            (start..end, a..b)
        } else {
            let (start, end) = self
                .selected_boxes_range(cx)
                .unwrap_or((0, project.end().max(1)));
            (
                start..end,
                0..self.document.read(cx).session().visible_tracks(false).len(),
            )
        };
        let between = self.lanes_above(rows.start)..self.lanes_above(rows.end);
        self.viewport.fit(time, rows, between, extent);
        let has_changed = self.former.keep(before, self.viewport);
        self.fitted = has_changed.then_some(self.viewport);
        self.leave_playhead(cx);
        cx.notify();
    }

    /// Fills the view with what the Zoom tool has drawn around. A click brings back the
    /// view before.
    fn zoom_to(&mut self, area: Bounds<Pixels>, cx: &mut Context<Self>) {
        let area = area.intersect(&self.areas.lanes);
        let is_long = |side: Pixels| side >= widgets::MIN_ZOOM_AREA;
        let (is_wide, is_high) = (is_long(area.size.width), is_long(area.size.height));
        let (before, extent) = (self.viewport, self.extent(cx));
        if !is_wide && !is_high {
            if self.former.go_back(&mut self.viewport, extent) {
                self.leave_playhead(cx);
            }
            return;
        }
        if is_wide {
            let [start, end] = [area.origin, area.bottom_right()].map(|at| self.tick_under(at));
            (self.viewport).fit_time(start as Ticks..end.ceil() as Ticks, extent);
        }
        // Its lowest pixel is still inside.
        let bottom = area.bottom() - self.areas.lanes.top() - px(1.0);
        let top = f32::from(area.top() - self.areas.lanes.top());
        if is_high
            && let Some((first, last)) = self.row_at(top).zip(self.row_at(bottom.into()))
            && first < extent.tracks
        {
            let last = last.min(extent.tracks - 1);
            let begin = self.lane_below(first, top);
            let end = self.lane_below(last, bottom.into());
            // What begins in the lanes below a track does not mean the track itself.
            let rows = first + usize::from(!begin.is_empty())..last + 1;
            let between = self.lanes_above(first) + begin.start..self.lanes_above(last) + end.end;
            (self.viewport).fit_rows(rows, between, extent, TRACK_HEIGHT);
        }
        self.former.keep(before, self.viewport);
        self.leave_playhead(cx);
    }

    /// Otherwise the view would go back to the playhead at once.
    pub fn leave_playhead(&mut self, cx: &Context<Self>) {
        let playhead = self.document.read(cx).playhead();
        if self.playing && self.viewport.turns_at(playhead, self.extent(cx)) {
            self.catch = false;
        }
    }

    fn wants_zoom(&self, event: &MouseDownEvent) -> bool {
        widgets::wants_zoom(event) && self.areas.lanes.contains(&event.position)
    }

    pub fn pressed(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let position = event.position;
        let zooms = self.wants_zoom(event) && self.gesture.is_none();
        let is_meant = zooms || self.bends_with_keys(event, cx);
        if !is_meant
            && (self.press_for_menu(event, window, cx) || event.button != MouseButton::Left)
        {
            return;
        }
        self.focus.focus(window, cx);
        self.hover = None;
        self.document.update(cx, Workspace::dismiss_notice);
        let strip = self.areas.strip_at(position);
        if zooms {
            self.gesture = Some(Gesture::Zoom {
                pressed: position,
                now: position,
            });
        } else if Self::has_autopunch_keys(event.modifiers, cx)
            && (strip.is_some() || self.areas.seek.contains(&position))
        {
            self.toggle_autopunch(cx);
        } else if let Some(strip) = strip {
            self.press_range(strip, event, cx);
        } else if self.areas.seek.contains(&position) {
            let at = self.snapped_tick_under(position, event.modifiers, cx);
            self.gesture = Some(if event.modifiers == Modifiers::alt() {
                Gesture::RulerZoom {
                    pressed: position,
                    view: self.viewport,
                }
            } else {
                Gesture::Playhead { at }
            });
            self.seek(at, cx);
        } else if self.areas.globals.contains(&position) {
            self.press_global(event, cx);
        } else if self.areas.headers.contains(&position) {
            self.press_header(event, window, cx);
        } else if self.areas.lanes.contains(&position) {
            self.press_lane(event, window, cx);
        } else if position.x < self.areas.lanes.left() && !self.press_global_header(position, cx) {
            self.press_tools(position, window, cx);
        }
        self.ctrl = match &self.gesture {
            // In the ruler it means nothing else.
            Some(Gesture::Playhead { .. } | Gesture::Range(_)) => CtrlOfPress::default(),
            // As on the Mac, it has asked for these together with Shift.
            Some(Gesture::Region(drag)) if event.modifiers.shift && drag.sets_fade() => {
                CtrlOfPress::default()
            }
            Some(Gesture::Curve(drag)) if event.modifiers.shift && drag.bends_line() => {
                CtrlOfPress::default()
            }
            _ => CtrlOfPress::new(event.modifiers),
        };
        cx.notify();
    }

    /// Also while the pointer stands still.
    pub fn keys_changed(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        self.ctrl.leave_out(modifiers);
        cx.notify();
    }

    /// Selects what is under the pointer, unless it is part of the selection, and
    /// asks for its menu. Returns false if there is none, or if this press does not
    /// ask for one.
    pub fn press_for_menu(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let at = event.position;
        let asks = widgets::wants_menu(event) && !self.wants_zoom(event);
        if !asks || self.gesture.is_some() || self.dialog.is_some() {
            return false;
        }
        let track = self.track_under(at, cx);
        let popup = if let Some(popup) = self.global_popup(at, cx) {
            popup
        } else if self.areas.headers.contains(&at) {
            match track {
                Some(track) => {
                    self.globals.selected = Selected::Nothing;
                    self.document
                        .update(cx, |w, cx| w.select_for_menu(track, cx));
                    Popup::Track
                }
                None => Popup::Lane(None),
            }
        } else if !self.areas.lanes.contains(&at) {
            return false;
        } else if let Some(popup) = self.curve_popup(at, cx) {
            self.select(track, vec![], cx);
            popup
        } else if let Some((main, block)) = self.block_under(at, cx) {
            let w = self.document.read(cx);
            let regions = if block.clips.iter().all(|&id| w.is_selected(id)) {
                w.selection().regions.clone()
            } else {
                w.with_partners(block.clips)
            };
            self.select(Some(main), regions, cx);
            Popup::Region
        } else if let Some(clip) = self.clip_under(at, cx) {
            let fade = self.fade_under(clip, at, cx);
            let id = clip.id;
            let w = self.document.read(cx);
            if !w.is_selected(id) {
                self.select(track, w.with_partners([id]), cx);
            }
            fade.map_or(Popup::Region, |(owner, incoming, _)| {
                Popup::Fade(owner, incoming)
            })
        } else if let Some(under) = self.take_under(at, cx) {
            let w = self.document.read(cx);
            if !w.is_selected(under.clip) {
                self.select(track, w.with_partners([under.clip]), cx);
            }
            Popup::Takes {
                clip: under.clip,
                take: Some(under.take),
            }
        } else {
            let track = track.or(self.document.read(cx).selection().track);
            self.select(track, vec![], cx);
            let start = self.snapped_tick_under(at, Modifiers::default(), cx);
            Popup::Lane(track.map(|track| (track, start)))
        };
        self.show_context_menu(popup, at, window, cx);
        true
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn selection_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A selected marker or point does not mean the track that is selected, too.
        let has_other = self.globals.has_any_selected() || self.automation.has_selection();
        if self.gesture.is_some() || has_other {
            return;
        }
        let w = self.document.read(cx);
        let selected = w.selection();
        let region = selected.regions.iter().find_map(|&id| w.project().clip(id));
        let track = region.map(|clip| clip.track).or(selected.track);
        let Some(row) = track.and_then(|id| self.visible_row(id, cx)) else {
            return;
        };
        let lane = self.lane_bounds(row);
        let (popup, x, visible) = match region {
            Some(clip) => {
                let middle = (clip.start as f64 + clip.end() as f64) / 2.0;
                let x = lane.left() + px(self.viewport.x_of(middle));
                (Popup::Region, x, self.areas.lanes)
            }
            None => (
                Popup::Track,
                self.areas.headers.center().x,
                self.areas.headers,
            ),
        };
        // The selection can be out of sight or covered by another region.
        let at = crate::app_menu::menu_position(point(x, lane.center().y), visible);
        self.show_context_menu(popup, at, window, cx);
    }

    fn show_context_menu(
        &mut self,
        popup: Popup,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        self.hover = None;
        self.document.update(cx, Workspace::dismiss_notice);
        cx.emit(OpenMenu { popup, at });
        cx.notify();
    }

    // A release after undo must not write the old preview over the restored values.
    pub(crate) fn cancel_before_history(&mut self, cx: &mut Context<Self>) {
        self.cancel_gain(cx);
        match self.gesture {
            Some(
                Gesture::Gain(_)
                | Gesture::Curve(_)
                | Gesture::Listen(_)
                | Gesture::Header(_)
                | Gesture::Tempo(_)
                | Gesture::Box(_)
                | Gesture::Chord(_)
                | Gesture::Signature(_),
            ) => {
                if let Some(Gesture::Header(drag)) = self.gesture.take() {
                    self.cancel_header(drag, cx);
                }
                cx.notify();
            }
            _ => self.cancel_swipe(cx),
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.cancel_gain(cx);
        if let Some(Gesture::Header(drag)) = self.gesture {
            self.cancel_header(drag, cx);
        }
        if let Some(Gesture::RulerZoom { view, .. }) = self.gesture {
            self.viewport = view;
            self.leave_playhead(cx);
        }
        if matches!(
            self.gesture.take(),
            Some(Gesture::Region(_) | Gesture::Gain(_) | Gesture::Band(_) | Gesture::Swipe(_))
        ) {
            let before = std::mem::take(&mut self.before_drag);
            self.select(before.track, before.regions, cx);
        }
        self.show_sample(None, cx);
        self.dialog = None;
        for form in self.first.iter().chain(&self.waiting) {
            form.update(cx, |form, _| form.call_off());
        }
        self.tool = Tool::default();
        self.preview.clear();
        self.document.update(cx, Workspace::dismiss_notice);
        cx.notify();
    }

    pub fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.gesture.is_some() && event.pressed_button.is_none() {
            // The release happened where we could not see it.
            self.released(cx);
        }
        // The scale of the tempo stays as it is while one drags.
        let Some(gesture) = self.gesture.clone() else {
            let cursor = self.cursor_over(event.position, event.modifiers, cx);
            let hover = self
                .clip_under(event.position, cx)
                .map(|c| (c.id, event.position));
            if cursor != self.cursor || hover.map(|h| h.0) != self.hover.map(|h| h.0) {
                self.hover = hover;
                self.cursor = cursor;
                cx.notify();
            }
            return;
        };
        let event = &MouseMoveEvent {
            modifiers: self.ctrl.leave_out(event.modifiers),
            ..event.clone()
        };
        let gesture = match gesture {
            Gesture::Gain(drag) => Gesture::Gain(self.move_gain(drag, event, cx)),
            Gesture::Region(drag) => {
                let drag = self.move_region(drag, event.position, event.modifiers, cx);
                self.show_sample(self.region_sample(drag, cx), cx);
                Gesture::Region(drag)
            }
            Gesture::Band(band) => Gesture::Band(self.move_band(band, event.position, cx)),
            Gesture::Header(drag) => Gesture::Header(self.move_header(drag, event.position, cx)),
            Gesture::Range(drag) => return self.move_range(drag, event, cx),
            Gesture::Signature(drag) => Gesture::Signature(self.move_signature(drag, event, cx)),
            Gesture::Chord(drag) => Gesture::Chord(self.move_chord(drag, event, cx)),
            Gesture::Box(drag) => Gesture::Box(self.move_box(drag, event)),
            Gesture::Tempo(drag) => Gesture::Tempo(self.move_tempo(drag, event)),
            Gesture::Swipe(swipe) => Gesture::Swipe(self.move_swipe(swipe, event)),
            Gesture::Listen(_) => return,
            Gesture::Curve(drag) => Gesture::Curve(self.move_curve(drag, event, cx)),
            Gesture::Playhead { at } => {
                let to = self.snapped_tick_under(event.position, event.modifiers, cx);
                if to != at {
                    self.seek(to, cx);
                }
                Gesture::Playhead { at: to }
            }
            Gesture::Zoom { pressed, .. } => Gesture::Zoom {
                pressed,
                now: event.position,
            },
            Gesture::RulerZoom { pressed, view } => {
                let x = self.lane_position(pressed).x.into();
                let way = (event.position.y - pressed.y).into();
                self.viewport = view.zoomed_by_drag(x, way, self.extent(cx));
                Gesture::RulerZoom { pressed, view }
            }
        };
        let tracks = self.tracks_in_hand(&gesture, cx);
        self.gesture = Some(gesture);
        // At once, and not when it is let go in its new place.
        let editor = self.document.read(cx).session().editor();
        if let Err(error) = editor.check_not_frozen(tracks) {
            self.cancel_gain(cx);
            self.gesture = None;
            self.preview.clear();
            self.show_sample(None, cx);
            self.document.update(cx, |w, cx| w.complain(error, cx));
        }
        cx.notify();
    }

    /// The tracks that would play something else if a drag of their regions or of a curve
    /// ended here. A copy leaves its original as it is.
    fn tracks_in_hand(&self, gesture: &Gesture, cx: &App) -> Vec<TrackId> {
        let project = self.document.read(cx).project();
        let clips = match gesture {
            Gesture::Region(drag) if drag.copy => vec![],
            Gesture::Region(drag) if drag.moves_pitch() => vec![drag.id],
            Gesture::Region(_) => self.preview.iter().map(|clip| clip.id).collect(),
            Gesture::Gain(drag) => drag.in_hand(),
            Gesture::Swipe(swipe) if swipe.has_moved() => vec![swipe.clip],
            Gesture::Curve(drag) => return drag.changed_track(project).into_iter().collect(),
            _ => vec![],
        };
        let clips = clips.into_iter().filter_map(|id| project.clip(id));
        // Nobody hears a muted one, so it is not in the file.
        clips.filter(|c| !c.muted).map(|c| c.track).collect()
    }

    fn has_autopunch_keys(m: Modifiers, cx: &App) -> bool {
        m.alt && m.secondary(cx) && m.number_of_modifiers() == 2
    }

    pub fn cursor_over(
        &self,
        position: Point<Pixels>,
        modifiers: Modifiers,
        cx: &Context<Self>,
    ) -> Option<CursorStyle> {
        if widgets::has_zoom_tool(modifiers) && self.areas.lanes.contains(&position) {
            Some(CursorStyle::Crosshair)
        } else if modifiers == Modifiers::alt() && self.areas.seek.contains(&position) {
            Some(CursorStyle::ResizeUpDown)
        } else if cfg!(not(target_os = "macos"))
            && Self::has_autopunch_keys(modifiers, cx)
            && (self.areas.strip_at(position).is_some() || self.areas.seek.contains(&position))
        {
            None
        } else if let Some(strip) = self.areas.strip_at(position) {
            self.range_cursor(strip, position)
        } else if self.areas.globals.contains(&position) {
            self.global_cursor(position, cx)
        } else {
            (self.curve_cursor(position, cx))
                .or_else(|| self.take_cursor(position, cx))
                .or_else(|| self.region_cursor(position, cx))
        }
    }

    pub fn released(&mut self, cx: &mut Context<Self>) {
        match self.gesture.take() {
            Some(Gesture::Gain(drag)) => self.release_gain(drag, cx),
            Some(Gesture::Region(drag)) => {
                self.show_sample(None, cx);
                self.release_region(drag, cx);
            }
            Some(Gesture::Band(band)) => self.release_band(band, cx),
            Some(Gesture::Header(drag)) => self.release_header(drag, cx),
            Some(Gesture::Range(drag)) => self.release_range(drag, cx),
            Some(Gesture::Signature(drag)) => self.release_signature(drag, cx),
            Some(Gesture::Chord(drag)) => self.release_chord(drag, cx),
            Some(Gesture::Box(drag)) => self.release_box(drag, cx),
            Some(Gesture::Tempo(drag)) => self.release_tempo(drag, cx),
            Some(Gesture::Swipe(swipe)) => self.release_swipe(swipe, cx),
            Some(Gesture::Curve(drag)) => self.release_curve(drag, cx),
            Some(Gesture::Zoom { pressed, now }) => {
                self.zoom_to(widgets::area_between(pressed, now), cx);
            }
            Some(Gesture::RulerZoom { view, .. }) => {
                // Without a zoom it was a click.
                if self.viewport != view {
                    self.leave_playhead(cx);
                }
            }
            Some(Gesture::Playhead { .. } | Gesture::Listen(_)) => {}
            None => return,
        }
        cx.notify();
    }

    // ---- geometry --------------------------------------------------------

    fn lane_position(&self, position: Point<Pixels>) -> Point<Pixels> {
        position - self.areas.lanes.origin
    }

    pub fn tick_under(&self, position: Point<Pixels>) -> f64 {
        self.viewport.tick_at(self.lane_position(position).x.into())
    }

    /// The point of the grid nearest to `tick`. `modifiers` can ask for a finer
    /// one.
    pub fn snapped(&self, tick: f64, modifiers: Modifiers, cx: &Context<Self>) -> Ticks {
        let bars = self.document.read(cx).project().bars();
        self.grid
            .snap(tick, bars, self.viewport.ticks_per_px(), modifiers)
    }

    pub fn snapped_tick_under(
        &self,
        position: Point<Pixels>,
        modifiers: Modifiers,
        cx: &Context<Self>,
    ) -> Ticks {
        self.snapped(self.tick_under(position), modifiers, cx)
    }

    pub(crate) fn visible_row(&self, track: TrackId, cx: &Context<Self>) -> Option<usize> {
        self.row_of(
            self.document
                .read(cx)
                .session()
                .visible_parent(track, false),
            cx,
        )
    }

    pub fn row_of(&self, track: TrackId, cx: &Context<Self>) -> Option<usize> {
        let tracks = self.document.read(cx).session().visible_tracks(false);
        tracks.iter().position(|t| t.id == track)
    }
}

/// Whether a press at `pressed` has become a drag.
pub fn passed_threshold(pressed: Point<Pixels>, now: Point<Pixels>) -> bool {
    (now - pressed).magnitude() > f64::from(DRAG_THRESHOLD)
}

impl Render for Timeline {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        gpui::div()
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .child(TimelineElement(cx.entity()))
            .children(self.render_first_track(cx))
    }
}
