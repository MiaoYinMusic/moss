//! The timeline view: state and input. Drawing is in [`crate::timeline_paint`].

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Bounds, Context, CursorStyle, Entity, EventEmitter, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, PinchEvent, Pixels, Point, Render, ScrollEvent, TouchPhase, Window, point,
    prelude::*, px, size,
};
use moss_model::{Clip, ClipId, Ticks, TrackId};

use crate::bench::Bench;
use crate::document::{Command, Document};
use crate::frame_stats::{FrameStats, Summary};
use crate::grid::Grid;
use crate::peaks::PeakPyramid;
use crate::rack::Rack;
use crate::ruler::{Cycle, CycleDrag, SignatureDrag};
use crate::timeline_paint::TimelineElement;
use crate::viewport::{Extent, Viewport, ZoomLevels};

pub const HEADER_WIDTH: f32 = 132.0;
/// The upper part of the ruler, for the cycle range.
const CYCLE_HEIGHT: f32 = 16.0;
/// The lower part, for the playhead.
const SEEK_HEIGHT: f32 = 22.0;
/// The time signatures. The other global tracks of Logic Pro are still missing.
const GLOBALS_HEIGHT: f32 = 22.0;

/// The length of the cycle range before anybody has changed it.
const CYCLE_BARS: i64 = 4;

/// Things stay put until the pointer has moved this far, so that a click with
/// an unsteady hand moves nothing.
const DRAG_THRESHOLD: f32 = 3.0;

/// Rebuilding the statistics text every frame would make it unreadable.
const SUMMARY_INTERVAL: Duration = Duration::from_millis(250);

pub struct Timeline {
    pub document: Entity<Document>,
    pub rack: Rc<Rack>,
    pub viewport: Viewport,
    pub areas: Areas,
    pub peaks: HashMap<ClipId, PeakPyramid>,
    pub gesture: Option<Gesture>,
    /// For what is under the pointer.
    pub cursor: Option<CursorStyle>,
    pub selected: Option<ClipId>,
    /// The start of the selected time signature. Nothing else is selected then.
    pub selected_signature: Option<Ticks>,
    pub cycle: Cycle,
    pub grid: Grid,
    /// Whether the view follows the playhead.
    pub catch: bool,
    pub shows_globals: bool,
    pub summary: Option<Summary>,
    pub bench: Option<Bench>,
    /// The latest point that playback or a loop has reached. It can lie after
    /// the last clip, and one must be able to scroll there. Never shrinks, or
    /// the view would jump on a seek back.
    reached: Ticks,
    playing: bool,
    /// A command has moved the playhead, maybe out of view.
    has_jumped: bool,
    /// The view before and after the last zoom to fit.
    fitted: Option<(Viewport, Viewport)>,
    stats: FrameStats,
    summary_at: Option<Instant>,
    scrolled_at: Option<Instant>,
    scroll_zooms: bool,
}

/// The user wants to edit the time signature at this bar line, or add one.
pub struct EditSignature(pub Ticks);

impl EventEmitter<EditSignature> for Timeline {}

/// Where the parts of the timeline were last laid out, in window coordinates.
#[derive(Clone, Copy, Debug, Default)]
pub struct Areas {
    pub headers: Bounds<Pixels>,
    /// The upper half of the ruler.
    pub cycle: Bounds<Pixels>,
    /// The lower half of the ruler.
    pub seek: Bounds<Pixels>,
    /// The global tracks. Empty if they are hidden.
    pub globals: Bounds<Pixels>,
    pub lanes: Bounds<Pixels>,
}

impl Areas {
    fn split(bounds: Bounds<Pixels>, shows_globals: bool) -> Self {
        let left = px(HEADER_WIDTH);
        let width = (bounds.size.width - left).max(px(1.0));
        let mut top = px(0.0);
        let mut row = |height: Pixels| {
            let row = Bounds::new(bounds.origin + point(left, top), size(width, height));
            top += height;
            row
        };
        let cycle = row(px(CYCLE_HEIGHT));
        let seek = row(px(SEEK_HEIGHT));
        let globals = row(px(if shows_globals { GLOBALS_HEIGHT } else { 0.0 }));
        let height = (bounds.bottom() - globals.bottom()).max(px(1.0));
        Self {
            headers: Bounds::new(point(bounds.left(), globals.bottom()), size(left, height)),
            cycle,
            seek,
            globals,
            lanes: row(height),
        }
    }
}

/// What is being dragged. Nothing in the project changes until the button is
/// released, so one drag is one undo step and one operation for collaborators.
#[derive(Clone, Copy, Debug)]
pub enum Gesture {
    Clip(ClipDrag),
    Cycle(CycleDrag),
    Signature(SignatureDrag),
    Playhead { at: Ticks },
}

#[derive(Clone, Copy, Debug)]
pub struct ClipDrag {
    pub clip: ClipId,
    pressed: Point<Pixels>,
    /// Whether the pointer ever left the threshold.
    moving: bool,
    /// Where inside the clip it was grabbed.
    grab: f64,
    pub track: TrackId,
    pub start: Ticks,
}

impl Timeline {
    pub fn new(
        document: Entity<Document>,
        rack: Rc<Rack>,
        bench: Option<Bench>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&document, |this, _, cx| {
            this.sync_with_document(cx);
            cx.notify();
        })
        .detach();
        let cycle = Cycle {
            start: 0,
            end: document.read(cx).project().bars().get(CYCLE_BARS).start,
            is_on: false,
        };
        let mut this = Self {
            document,
            rack,
            viewport: Viewport::default(),
            areas: Areas::default(),
            peaks: HashMap::new(),
            gesture: None,
            cursor: None,
            selected: None,
            selected_signature: None,
            cycle,
            grid: Grid::default(),
            catch: true,
            shows_globals: false,
            summary: None,
            bench,
            reached: 0,
            playing: false,
            has_jumped: false,
            fitted: None,
            stats: FrameStats::default(),
            summary_at: None,
            scrolled_at: None,
            scroll_zooms: false,
        };
        this.sync_with_document(cx);
        this
    }

    /// Builds waveform overviews for new clips and forgets deleted ones.
    fn sync_with_document(&mut self, cx: &Context<Self>) {
        let project = self.document.read(cx).project();
        self.peaks.retain(|id, _| project.clip(*id).is_some());
        for clip in project.clips() {
            if let Some(recording) = project.recording(clip.source) {
                // The demo project has no files, only these random numbers.
                let seed = recording.file.0.first_chunk().copied().unwrap_or_default();
                let seed = u64::from_le_bytes(seed);
                self.peaks
                    .entry(clip.id)
                    .or_insert_with(|| PeakPyramid::synthetic(seed, clip.length));
            }
        }
        self.selected = self.selected.filter(|id| project.clip(*id).is_some());
        self.selected_signature = self.selected_signature.filter(|selected| {
            let mut signatures = project.bars().signatures();
            signatures.any(|(start, _)| start == *selected)
        });
    }

    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        self.catch |= playing;
    }

    pub fn selected_clip<'a>(&self, cx: &'a Context<Self>) -> Option<&'a Clip> {
        self.document.read(cx).project().clip(self.selected?)
    }

    // ---- playhead --------------------------------------------------------

    /// Moves the playhead, and brings it into view.
    pub fn go_to(&mut self, tick: Ticks, cx: &mut Context<Self>) {
        self.has_jumped = true;
        self.seek(tick, cx);
    }

    fn seek(&mut self, tick: Ticks, cx: &mut Context<Self>) {
        self.catch = true;
        self.rack.engine(|engine| engine.seek(tick));
        cx.notify();
    }

    pub fn go_to_previous_bar(&mut self, cx: &mut Context<Self>) {
        let playhead = self.rack.engine(|engine| engine.playhead()) as Ticks;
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
        let playhead = self.rack.engine(|engine| engine.playhead()) as Ticks;
        let end = self.document.read(cx).project().bars().at(playhead).end;
        self.go_to(end, cx);
    }

    pub fn toggle_snap(&mut self, cx: &mut Context<Self>) {
        self.grid.is_on = !self.grid.is_on;
        cx.notify();
    }

    pub fn toggle_globals(&mut self, cx: &mut Context<Self>) {
        self.shows_globals = !self.shows_globals;
        self.selected_signature = None;
        cx.notify();
    }

    pub fn toggle_catch(&mut self, cx: &mut Context<Self>) {
        self.catch = !self.catch;
        self.has_jumped = self.catch;
        cx.notify();
    }

    // ---- editing ---------------------------------------------------------

    pub fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(clip) = self.selected.take() {
            self.perform(Command::RemoveClip(clip), cx);
        }
        // The signature at the start can only be replaced.
        if let Some(start) = self.selected_signature
            && start > 0
        {
            let signature = None;
            self.perform(Command::SetSignature { start, signature }, cx);
        }
    }

    pub fn perform(&self, command: Command, cx: &mut Context<Self>) {
        self.document
            .update(cx, |document, cx| document.perform(command, cx));
    }

    fn extent(&self, cx: &Context<Self>) -> Extent {
        let project = self.document.read(cx).project();
        Extent {
            width: self.areas.lanes.size.width.into(),
            height: self.areas.lanes.size.height.into(),
            end: project.end().max(self.reached),
            tracks: project.track_count(),
        }
    }

    /// Called once per frame, before painting.
    pub fn prepare_frame(&mut self, bounds: Bounds<Pixels>, playhead: f64, cx: &Context<Self>) {
        self.areas = Areas::split(bounds, self.shows_globals);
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
    }

    /// Called once per frame, after painting. `refresh` is the time between
    /// refreshes of the display, if known.
    pub fn finish_frame(&mut self, started: Instant, quads: usize, refresh: Option<Duration>) {
        let Some(frame) = self.stats.record(started, quads) else {
            return;
        };
        if let Some(bench) = &mut self.bench {
            bench.record(frame, refresh);
        }
        if self
            .summary_at
            .is_none_or(|at| at.elapsed() > SUMMARY_INTERVAL)
        {
            self.summary = self.stats.summary();
            self.summary_at = Some(started);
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
            self.scroll_zooms = event.modifiers.control && event.modifiers.alt;
        }
        self.scrolled_at = Some(Instant::now());

        let delta = event.delta.pixel_delta(px(20.0));
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        let extent = self.extent(cx);
        if self.scroll_zooms {
            let x = self.lane_position(event.position).x;
            let factor = (f64::from(dy) * 0.01).exp();
            self.viewport.zoom_at(x.into(), factor, extent);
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
        let playhead = self.rack.engine(|engine| engine.playhead());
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
            .and_then(|clip| self.row_of(clip.track, cx))
            .map(|row| self.viewport.y_of_track(row))
            .filter(|y| (0.0..=height).contains(y))
            .unwrap_or(height / 2.0);
        let extent = self.extent(cx);
        self.viewport.zoom_tracks_at(y, factor, extent);
        cx.notify();
    }

    pub fn set_zoom_levels(&mut self, levels: ZoomLevels, cx: &mut Context<Self>) {
        let (horizontal, vertical) = self.viewport.factors_to(levels);
        if levels.horizontal != self.viewport.zoom_levels().horizontal {
            self.zoom_by(horizontal, cx);
        } else {
            self.zoom_tracks_by(vertical, cx);
        }
    }

    /// Fills the view with the selected clip, or else with everything. Doing it
    /// again brings back the view as it was before.
    pub fn zoom_to_fit(&mut self, cx: &mut Context<Self>) {
        if let Some((before, after)) = self.fitted.take()
            && self.viewport == after
        {
            self.viewport = before;
            return cx.notify();
        }
        let before = self.viewport;
        let project = self.document.read(cx).project();
        let (time, rows) = self
            .selected_clip(cx)
            .and_then(|clip| {
                let row = self.row_of(clip.track, cx)?;
                Some((clip.start..clip.end(), row..row + 1))
            })
            .unwrap_or((0..project.end().max(1), 0..project.track_count()));
        let extent = self.extent(cx);
        self.viewport.fit(time, rows, extent);
        self.fitted = Some((before, self.viewport));
        // Otherwise the view would go back to the playhead at once.
        let playhead = self.rack.engine(|engine| engine.playhead());
        let x = self.viewport.x_of(playhead);
        if self.playing && !(0.0..extent.width).contains(&x) {
            self.catch = false;
        }
        cx.notify();
    }

    pub fn pressed(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left {
            return;
        }
        let position = event.position;
        let tick = self.tick_under(position);
        if self.areas.cycle.contains(&position) {
            self.press_cycle(event, cx);
        } else if self.areas.seek.contains(&position) {
            let at = self.snapped(tick, event.modifiers, cx);
            self.gesture = Some(Gesture::Playhead { at });
            self.seek(at, cx);
        } else if self.areas.globals.contains(&position) {
            self.press_signature(event, cx);
        } else if let Some(clip) = self.clip_under(position, cx) {
            self.gesture = Some(Gesture::Clip(ClipDrag {
                clip: clip.id,
                pressed: position,
                moving: false,
                grab: tick - clip.start as f64,
                track: clip.track,
                start: clip.start,
            }));
            self.selected = Some(clip.id);
            self.selected_signature = None;
        } else if self.areas.lanes.contains(&position) && event.modifiers.shift {
            // Shift is what asks for this, not for a finer grid.
            self.seek(self.snapped(tick, Modifiers::default(), cx), cx);
        } else {
            self.selected = None;
            self.selected_signature = None;
        }
        cx.notify();
    }

    pub fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.gesture.is_some() && event.pressed_button.is_none() {
            // The release happened where we could not see it.
            self.released(cx);
        }
        let Some(gesture) = self.gesture else {
            let cursor = self.cursor_over(event.position, cx);
            if cursor != self.cursor {
                self.cursor = cursor;
                cx.notify();
            }
            return;
        };
        self.gesture = Some(match gesture {
            Gesture::Clip(drag) => Gesture::Clip(self.move_clip(drag, event, cx)),
            Gesture::Cycle(drag) => Gesture::Cycle(self.move_cycle(drag, event, cx)),
            Gesture::Signature(drag) => Gesture::Signature(self.move_signature(drag, event, cx)),
            Gesture::Playhead { at } => {
                let to = self.snapped_tick_under(event.position, event.modifiers, cx);
                if to != at {
                    self.seek(to, cx);
                }
                Gesture::Playhead { at: to }
            }
        });
        cx.notify();
    }

    fn cursor_over(&self, position: Point<Pixels>, cx: &Context<Self>) -> Option<CursorStyle> {
        if self.areas.cycle.contains(&position) {
            self.cycle_cursor(position)
        } else if self.areas.globals.contains(&position) {
            self.signature_cursor(position, cx)
        } else {
            self.clip_under(position, cx).map(|_| CursorStyle::OpenHand)
        }
    }

    fn move_clip(
        &self,
        mut drag: ClipDrag,
        event: &MouseMoveEvent,
        cx: &Context<Self>,
    ) -> ClipDrag {
        drag.moving |= passed_threshold(drag.pressed, event.position);
        if drag.moving {
            let tick = self.tick_under(event.position) - drag.grab;
            drag.start = self.snapped(tick, event.modifiers, cx);
            if let Some(track) = self.compatible_track_under(event.position, drag.clip, cx) {
                drag.track = track;
            }
        }
        drag
    }

    pub fn released(&mut self, cx: &mut Context<Self>) {
        match self.gesture.take() {
            Some(Gesture::Clip(drag)) => self.release_clip(drag, cx),
            Some(Gesture::Cycle(drag)) => self.release_cycle(drag, cx),
            Some(Gesture::Signature(drag)) => self.release_signature(drag, cx),
            Some(Gesture::Playhead { .. }) => {}
            None => return,
        }
        cx.notify();
    }

    fn release_clip(&self, drag: ClipDrag, cx: &mut Context<Self>) {
        let project = self.document.read(cx).project();
        let moved = drag.moving
            && project
                .clip(drag.clip)
                .is_some_and(|clip| (clip.track, clip.start) != (drag.track, drag.start));
        if moved {
            let command = Command::MoveClip {
                clip: drag.clip,
                track: drag.track,
                start: drag.start,
            };
            self.perform(command, cx);
        }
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

    fn row_of(&self, track: TrackId, cx: &Context<Self>) -> Option<usize> {
        let tracks = self.document.read(cx).project().tracks_in_order();
        tracks.iter().position(|t| t.id == track)
    }

    fn clip_under<'a>(&self, position: Point<Pixels>, cx: &'a Context<Self>) -> Option<&'a Clip> {
        if !self.areas.lanes.contains(&position) {
            return None;
        }
        let project = self.document.read(cx).project();
        let index = self
            .viewport
            .track_at(self.lane_position(position).y.into())?;
        let track = project.tracks_in_order().get(index)?.id;
        let tick = self.tick_under(position);
        // Later clips are painted on top, so they win.
        project
            .clips()
            .filter(|c| c.track == track && c.start as f64 <= tick && tick < c.end() as f64)
            .last()
    }

    /// The track under the pointer, if `clip` could live there.
    fn compatible_track_under(
        &self,
        position: Point<Pixels>,
        clip: ClipId,
        cx: &Context<Self>,
    ) -> Option<TrackId> {
        let project = self.document.read(cx).project();
        let index = self
            .viewport
            .track_at(self.lane_position(position).y.into())?;
        let home = project.track(project.clip(clip)?.track)?;
        project
            .tracks_in_order()
            .get(index)
            .filter(|track| track.kind == home.kind)
            .map(|track| track.id)
    }
}

/// Whether a press at `pressed` has become a drag.
pub fn passed_threshold(pressed: Point<Pixels>, now: Point<Pixels>) -> bool {
    (now - pressed).magnitude() > f64::from(DRAG_THRESHOLD)
}

impl Render for Timeline {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        TimelineElement(cx.entity())
    }
}
