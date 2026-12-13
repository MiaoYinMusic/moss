//! The timeline view: state and input. Drawing is in [`crate::timeline_paint`].

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Bounds, Context, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, PinchEvent, Pixels,
    Point, Render, ScrollEvent, TouchPhase, Window, point, prelude::*, px, size,
};
use moss_model::{
    Clip, ClipContent, ClipId, Command, TICKS_PER_BAR, TICKS_PER_BEAT, Ticks, TrackId,
};

use crate::bench::Bench;
use crate::document::Document;
use crate::frame_stats::{FrameStats, Summary};
use crate::peaks::PeakPyramid;
use crate::rack::Rack;
use crate::timeline_paint::TimelineElement;
use crate::viewport::{Extent, Viewport};

pub const HEADER_WIDTH: f32 = 132.0;
pub const RULER_HEIGHT: f32 = 26.0;

/// Clips snap to sixteenth notes.
const SNAP: Ticks = TICKS_PER_BEAT / 4;
const CYCLE_BARS: i64 = 4;

/// A clip stays put until the pointer has moved this far, so that a click with
/// an unsteady hand only selects it.
const DRAG_THRESHOLD: f32 = 3.0;

/// The view stops following the playhead for this long after a manual scroll.
const FOLLOW_AFTER_SCROLL: Duration = Duration::from_secs(2);

/// Rebuilding the statistics text every frame would make it unreadable.
const SUMMARY_INTERVAL: Duration = Duration::from_millis(250);

pub struct Timeline {
    pub document: Entity<Document>,
    pub rack: Rc<Rack>,
    pub viewport: Viewport,
    pub areas: Areas,
    pub peaks: HashMap<ClipId, PeakPyramid>,
    pub drag: Option<ClipDrag>,
    pub hovered: Option<ClipId>,
    pub selected: Option<ClipId>,
    pub cycle: Option<(Ticks, Ticks)>,
    pub summary: Option<Summary>,
    pub bench: Option<Bench>,
    /// The latest point that playback or a loop has reached. It can lie after
    /// the last clip, and one must be able to scroll there. Never shrinks, or
    /// the view would jump on a seek back.
    reached: Ticks,
    playing: bool,
    stats: FrameStats,
    summary_at: Option<Instant>,
    scrolled_at: Option<Instant>,
    scroll_zooms: bool,
}

/// Where the parts of the timeline were last laid out, in window coordinates.
#[derive(Clone, Copy, Debug, Default)]
pub struct Areas {
    pub headers: Bounds<Pixels>,
    pub ruler: Bounds<Pixels>,
    pub lanes: Bounds<Pixels>,
}

impl Areas {
    pub fn split(bounds: Bounds<Pixels>) -> Self {
        let (left, top) = (px(HEADER_WIDTH), px(RULER_HEIGHT));
        let width = (bounds.size.width - left).max(px(1.0));
        let height = (bounds.size.height - top).max(px(1.0));
        Self {
            headers: Bounds::new(bounds.origin + point(px(0.0), top), size(left, height)),
            ruler: Bounds::new(bounds.origin + point(left, px(0.0)), size(width, top)),
            lanes: Bounds::new(bounds.origin + point(left, top), size(width, height)),
        }
    }
}

/// A clip being moved. The project changes once, when the button is released,
/// so one drag is one undo step and one operation for collaborators.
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
        let mut this = Self {
            document,
            rack,
            viewport: Viewport::default(),
            areas: Areas::default(),
            peaks: HashMap::new(),
            drag: None,
            hovered: None,
            selected: None,
            cycle: None,
            summary: None,
            bench,
            reached: 0,
            playing: false,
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
            if let ClipContent::Tone { seed } = clip.content {
                self.peaks
                    .entry(clip.id)
                    .or_insert_with(|| PeakPyramid::synthetic(seed, clip.length));
            }
        }
        self.selected = self.selected.filter(|id| project.clip(*id).is_some());
    }

    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
    }

    /// Cycles four bars from the bar under the playhead, or stops cycling.
    pub fn toggle_cycle(&mut self, cx: &mut Context<Self>) {
        self.cycle = match self.cycle {
            Some(_) => None,
            None => {
                let playhead = self.rack.engine(|engine| engine.playhead()) as Ticks;
                let start = playhead.div_euclid(TICKS_PER_BAR) * TICKS_PER_BAR;
                Some((start, start + CYCLE_BARS * TICKS_PER_BAR))
            }
        };
        self.rack.engine(|engine| engine.set_loop(self.cycle));
        cx.notify();
    }

    pub fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(clip) = self.selected.take() {
            self.perform(Command::RemoveClip(clip), cx);
        }
    }

    fn perform(&self, command: Command, cx: &mut Context<Self>) {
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
        self.areas = Areas::split(bounds);
        let cycle_end = self.cycle.map_or(0, |(_, end)| end);
        self.reached = self.reached.max(playhead as Ticks).max(cycle_end);
        let extent = self.extent(cx);
        if let Some(bench) = &mut self.bench {
            bench.animate(&mut self.viewport, extent);
        }
        self.viewport.clamp(extent);
        let left_alone = self
            .scrolled_at
            .is_none_or(|at| at.elapsed() > FOLLOW_AFTER_SCROLL);
        if self.playing && self.drag.is_none() && self.bench.is_none() && left_alone {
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
        let project = self.document.read(cx).project();
        let selected = self.selected.and_then(|id| project.clip(id));
        let playhead = self.rack.engine(|engine| engine.playhead());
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

    pub fn pressed(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left {
            return;
        }
        let tick = self.tick_under(event.position);
        if let Some(clip) = self.clip_under(event.position, cx) {
            self.selected = Some(clip.id);
            self.drag = Some(ClipDrag {
                clip: clip.id,
                pressed: event.position,
                moving: false,
                grab: tick - clip.start as f64,
                track: clip.track,
                start: clip.start,
            });
        } else if self.areas.ruler.contains(&event.position)
            || (self.areas.lanes.contains(&event.position) && event.modifiers.shift)
        {
            self.rack.engine(|engine| engine.seek(snap(tick)));
        } else {
            self.selected = None;
        }
        cx.notify();
    }

    pub fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.drag.is_some() && event.pressed_button.is_none() {
            // The release happened where we could not see it.
            self.released(cx);
        }
        let Some(mut drag) = self.drag else {
            let hovered = self.clip_under(event.position, cx).map(|clip| clip.id);
            if hovered != self.hovered {
                self.hovered = hovered;
                cx.notify();
            }
            return;
        };
        let distance = (event.position - drag.pressed).magnitude();
        drag.moving |= distance > f64::from(DRAG_THRESHOLD);
        if !drag.moving {
            return;
        }
        drag.start = snap(self.tick_under(event.position) - drag.grab);
        if let Some(track) = self.compatible_track_under(event.position, drag.clip, cx) {
            drag.track = track;
        }
        self.drag = Some(drag);
        cx.notify();
    }

    pub fn released(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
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
        cx.notify();
    }

    fn lane_position(&self, position: Point<Pixels>) -> Point<Pixels> {
        position - self.areas.lanes.origin
    }

    fn tick_under(&self, position: Point<Pixels>) -> f64 {
        self.viewport.tick_at(self.lane_position(position).x.into())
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

fn snap(tick: f64) -> Ticks {
    ((tick / SNAP as f64).round() as Ticks * SNAP).max(0)
}

impl Render for Timeline {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        TimelineElement(cx.entity())
    }
}
