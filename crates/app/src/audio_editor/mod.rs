//! The audio editor: the audio regions of one track, large enough to see and to
//! move each hit. It owns the view and what is being dragged. The presenter applies
//! the edits and supplies fresh content with `set_content`.

pub(super) mod commands;

mod pitch;
pub use paint::mode_name;
pub use pitch::PitchAction;
mod paint;
#[cfg(test)]
mod tests;

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, KeyUpEvent,
    Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollEvent,
    Subscription, TouchPhase, Window, point, prelude::*, px, size,
};
use moss_media_files::{Channel, Peaks};
use moss_project_model::{
    Bars, Clip, ClipId, FlexMap, FlexMode, FlexPoint, Recording, TempoMap, Ticks, TrackId,
    flex_room,
};
use moss_project_session::Analysis;

use crate::commands::as_mac;
use crate::menus::{OpenMenu, Popup};
use crate::timeline::grid::{Grid, Snap};
use crate::timeline::viewport::{Extent, FormerViews, Viewport};
use crate::widgets::theme::TrackColors;
use crate::widgets::{self, Menus};

type Pt = Point<Pixels>;
type Rect = Bounds<Pixels>;

/// One audio region, with what is known about its file so far.
#[derive(Clone)]
pub struct AudioRegion {
    pub clip: Clip,
    /// Sections repeat together, once per pass of their folder.
    pub period: Ticks,
    pub recording: Recording,
    /// Also while Flex is off.
    pub flex: FlexMap,
    pub edges: (FlexPoint, FlexPoint),
    pub analysis: Option<Arc<Analysis>>,
    pub pitches: Option<Arc<moss_project_session::Pitches>>,
    pub peaks: Option<Arc<Peaks>>,
    /// The file itself in interleaved stereo, for a close look.
    pub frames: Option<Arc<[f32]>>,
    pub name: String,
    pub colors: TrackColors,
}

#[derive(Clone)]
pub struct AudioContent {
    pub track: TrackId,
    pub name: String,
    pub mode: Option<FlexMode>,
    /// From left to right.
    pub regions: Vec<AudioRegion>,
    pub bars: Bars,
    pub tempo: TempoMap,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AudioEvent {
    Select {
        clip: ClipId,
        extend: bool,
    },
    /// Puts markers there, or moves those that are on these frames.
    Flex {
        clip: ClipId,
        points: Vec<FlexPoint>,
        label: &'static str,
    },
    DeleteMarker {
        clip: ClipId,
        frame: i64,
    },
    /// As it was before it was switched off, or in the way that suits the sound.
    ToggleFlex,
    /// Moves the hits of the selected regions.
    Quantize(Ticks),
    SelectAll,
    Pitch {
        clip: ClipId,
        notes: Vec<moss_project_model::PitchNote>,
        action: PitchAction,
    },
    SetMode(FlexMode),
    GoTo(Ticks),
    Close,
}

impl EventEmitter<AudioEvent> for AudioEditor {}
impl EventEmitter<OpenMenu> for AudioEditor {}

impl Focusable for AudioEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

const RULER: f32 = 32.0;
/// The name of a region.
const TITLE: f32 = 18.0;
/// The pointer is on a marker or a hit if it is at most this far away.
const NEAR: f32 = 5.0;
/// How much higher than its file a waveform can be shown.
const WAVE_ZOOM: Range<f32> = 1.0..16.0;

impl AudioRegion {
    /// When this frame of the file is heard, in the first pass of a loop.
    fn tick_of(&self, map: &FlexMap, frame: i64) -> f64 {
        let heard = map.heard_at(frame as f64);
        self.clip.tick_of_frame(&self.recording, heard)
    }

    /// The frame that would be heard at this time without markers.
    fn heard_at(&self, tick: f64) -> f64 {
        self.clip.frame_of_tick(&self.recording, tick)
    }

    /// Where it ends, with what its loop repeats.
    fn until(&self) -> Ticks {
        self.clip.repeats_until.max(self.clip.end())
    }

    pub fn plays_at(&self, tick: f64) -> bool {
        let start = self.clip.start as f64;
        (start..self.until() as f64).contains(&tick)
            && (tick - start) % (self.period as f64) < self.clip.length as f64
    }

    /// All of it, as [`Self::heard_at`] counts.
    fn whole(&self) -> (f64, f64) {
        let (first, last) = self.edges;
        (first.heard_at as f64, last.heard_at as f64)
    }

    /// The markers that are heard in this part of the region. One on its edge only
    /// holds the edge, and is not shown. A long recording has thousands, and each
    /// of the pieces it was cut into only a few.
    fn markers<'a>(&self, map: &'a FlexMap, part: (f64, f64)) -> &'a [FlexPoint] {
        let (from, to) = self.inside(part);
        let all = map.points();
        let start = all.partition_point(|point| point.heard_at as f64 <= from);
        let end = all.partition_point(|point| (point.heard_at as f64) < to);
        &all[start.min(end)..end]
    }

    /// The hits that are heard in this part of the region, on the same side of a cut as for
    /// quantizing. A marker on an attack is its place: up to 0.2.14, Moss has put it on the loudest
    /// moment.
    fn hits<'a>(
        &'a self,
        map: &'a FlexMap,
        part: (f64, f64),
    ) -> impl DoubleEndedIterator<Item = i64> + use<'a> {
        let analysis = self.analysis.as_ref();
        let all = analysis.map_or(&[][..], |analysis| &analysis.transients);
        let (from, to) = self.inside(part);
        let (from, to) = (map.frame_at(from), map.frame_at(to));
        let start = all.partition_point(|hit| hit.loudest as f64 <= from);
        let end = all.partition_point(|hit| (hit.frame as f64) < to);
        let (first, last) = self.whole();
        let edges = [first, last].map(|edge| map.frame_at(edge).round() as i64);
        let places = all[start.min(end)..end].iter().map(move |hit| {
            let place = hit.place_between(&edges);
            let points = map.points();
            let next = points.get(points.partition_point(|point| point.frame < place));
            let marker = next.filter(|point| point.frame <= hit.loudest as i64);
            marker.map_or(place, |point| point.frame)
        });
        places.filter(move |&place| from < place as f64 && (place as f64) < to)
    }

    fn inside(&self, (from, to): (f64, f64)) -> (f64, f64) {
        let (first, last) = self.whole();
        (from.min(to).max(first), from.max(to).min(last))
    }

    fn is_stereo(&self) -> bool {
        self.peaks.as_ref().is_some_and(|peaks| peaks.is_stereo())
    }

    /// The lowest and the highest sample between two frames of the file, of one channel or of
    /// both together.
    fn range(&self, channel: Option<Channel>, from: f64, to: f64) -> (f32, f32) {
        const FINEST: f64 = 256.0;
        let (from, to) = (from.min(to).max(0.), from.max(to).max(0.));
        if let Some(samples) = self.frames.as_ref().filter(|_| to - from < FINEST) {
            let last = samples.len() / 2;
            let first = (from as usize).min(last);
            // One more, so that neighbouring columns touch.
            let end = (to.ceil() as usize + 1).clamp(first, last);
            let part = &samples[first * 2..end * 2];
            let (skip, step) = channel.map_or((0, 1), |channel| (channel as usize, 2));
            let part = part.iter().skip(skip).step_by(step);
            return part.fold((0.0_f32, 0.0_f32), |(low, high), sample| {
                (low.min(*sample), high.max(*sample))
            });
        }
        let Some(peaks) = &self.peaks else {
            return (0.0, 0.0);
        };
        // The peaks may have been made at another sample rate.
        let rate = peaks.frames() as f64 / self.recording.frames.max(1) as f64;
        let (from, to) = (from * rate, to * rate);
        let level = peaks.level_for((to - from) as usize);
        let frames = from as usize..to.ceil() as usize;
        match channel {
            Some(channel) => peaks.range_of(channel, level, frames),
            None => peaks.range(level, frames),
        }
    }
}

/// Markers that are being put somewhere or moved. The project changes when the
/// button is released.
#[derive(Clone)]
struct Held {
    clip: ClipId,
    /// The marker under the pointer.
    frame: i64,
    /// With it, others that hold what lies around it.
    points: Vec<FlexPoint>,
    is_new: bool,
    /// When it was heard before.
    tick: f64,
    /// Where it can go between its neighbours.
    room: Option<(i64, i64)>,
    /// All markers of the recording, as they are now.
    map: FlexMap,
}

impl Held {
    fn heard_at(&self) -> i64 {
        let point = self.points.iter().find(|p| p.frame == self.frame);
        point.map_or(self.frame, |point| point.heard_at)
    }
}

enum Drag {
    Seek(Ticks),
    Marker(Held, DragTime),
    Zoom,
    /// In the ruler. The release goes to `at`, and `view` is the one from before.
    RulerZoom {
        at: Ticks,
        view: Viewport,
    },
}

struct DragTime {
    pressed_tick: f64,
    pointer_tick: f64,
    scale: f64,
    modifiers: Modifiers,
    was_aside: bool,
}

impl DragTime {
    fn new(editor: &AudioEditor, at: Pt, modifiers: Modifiers) -> Self {
        let tick = editor.tick(at.x);
        Self {
            pressed_tick: tick,
            pointer_tick: tick,
            scale: editor.viewport.ticks_per_px(),
            modifiers,
            was_aside: false,
        }
    }

    fn view_changed(&self, editor: &AudioEditor, at: Pt) -> bool {
        self.pointer_tick != editor.tick(at.x) || self.scale != editor.viewport.ticks_per_px()
    }

    fn move_to(
        &mut self,
        editor: &AudioEditor,
        at: Pt,
        dx: f32,
        modifiers: Modifiers,
    ) -> (f64, bool) {
        self.pointer_tick = editor.tick(at.x);
        self.scale = editor.viewport.ticks_per_px();
        self.modifiers = modifiers;
        let way = self.pointer_tick - self.pressed_tick;
        let is_aside = editor.grid.goes_aside(dx, modifiers, &mut self.was_aside);
        (way, is_aside)
    }
}

struct Gesture {
    pressed: Pt,
    now: Pt,
    moved: bool,
    drag: Drag,
}

#[derive(Default, Clone, Copy)]
struct Areas {
    ruler: Rect,
    /// Where the regions lie.
    lane: Rect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Root,
    Scale,
    Mode,
    Snap,
}

pub struct AudioEditor {
    pitch: pitch::PitchState,
    focus: FocusHandle,
    content: Option<AudioContent>,
    selected: Vec<ClipId>,
    /// The marker that was pressed last.
    marker: Option<(ClipId, i64)>,
    /// The key that has deleted a marker is still down, and has nothing to do with anything else.
    delete_is_down: bool,
    /// Whether the last key that went down was that one, and not Enter in a menu.
    last_key_deletes: bool,
    _keys: Subscription,
    /// The marker at the pointer when a double click began.
    first_click: Option<(ClipId, i64)>,
    viewport: Viewport,
    former: FormerViews,
    areas: Areas,
    fit_pending: bool,
    wave_zoom: f32,
    grid: Grid,
    menu: Option<Menu>,
    menu_keys: widgets::MenuKeys,
    playhead: f64,
    gesture: Option<Gesture>,
    scroll_zoom: bool,
    scrolled_at: Option<Instant>,
    watching_focus: bool,
    pointer_inside: bool,
}

fn deletes(key: &Keystroke) -> bool {
    matches!(key.key.as_str(), "backspace" | "delete")
}

impl AudioEditor {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, _, cx| {
            let _ = this.update(cx, |editor, cx| {
                editor.last_key_deletes = deletes(&event.keystroke);
                // Only the last key repeats.
                if !editor.last_key_deletes {
                    editor.end_delete(cx);
                }
            });
        });
        Self {
            pitch: Default::default(),
            focus: cx.focus_handle(),
            content: None,
            selected: Vec::new(),
            marker: None,
            delete_is_down: false,
            last_key_deletes: false,
            _keys: keys,
            first_click: None,
            viewport: Viewport::default(),
            former: FormerViews::default(),
            areas: Areas::default(),
            fit_pending: true,
            wave_zoom: WAVE_ZOOM.start,
            grid: Grid::default(),
            menu: None,
            menu_keys: widgets::MenuKeys::default(),
            playhead: 0.0,
            gesture: None,
            scroll_zoom: false,
            scrolled_at: None,
            watching_focus: false,
            pointer_inside: false,
        }
    }

    /// The view stays where it is, unless it would show nothing of what is
    /// selected now.
    pub fn set_content(
        &mut self,
        content: Option<AudioContent>,
        selected: Vec<ClipId>,
        cx: &mut Context<Self>,
    ) {
        let track = |content: &Option<AudioContent>| content.as_ref().map(|c| c.track);
        let is_other = track(&self.content) != track(&content);
        let was_selected = std::mem::replace(&mut self.selected, selected);
        let mode_changed = self.pitch_mode()
            != content
                .as_ref()
                .is_some_and(|c| c.mode == Some(FlexMode::Pitch));
        self.content = content;
        self.refresh_pitch(is_other || mode_changed);
        self.fit_pending |= mode_changed || is_other;
        if was_selected != self.selected && !self.fit_pending {
            let left = self.viewport.tick_at(0.0);
            let right = self.viewport.tick_at(self.areas.lane.size.width.into());
            let is_seen =
                |r: &AudioRegion| (r.clip.start as f64) < right && r.clip.end() as f64 > left;
            let has_some = self.selected_regions().next().is_some();
            let is_out_of_sight = has_some && !self.selected_regions().any(is_seen);
            self.fit_pending = is_out_of_sight;
        }
        if self.fit_pending {
            self.former = FormerViews::default();
            // Its end would bring back the view of before.
            (self.gesture).take_if(|g| matches!(g.drag, Drag::Zoom | Drag::RulerZoom { .. }));
        }
        // What is being dragged may be gone, or somebody else may have moved it.
        if let Some(Drag::Marker(held, _)) = self.gesture.as_ref().map(|g| &g.drag) {
            let again = self.region(held.clip).and_then(|region| {
                let markers = (region.flex.points().iter())
                    .filter(|p| held.points.iter().any(|h| h.frame == p.frame));
                let is_same = held.is_new == (markers.count() == 0);
                let is_ready = is_same && self.flex_is_on();
                let map = is_ready.then(|| region.flex.with(region.edges, &held.points))??;
                Some((map, region.tick_of(&region.flex, held.frame)))
            });
            match again {
                Some((map, tick)) => {
                    if let Some(Gesture {
                        drag: Drag::Marker(held, _),
                        ..
                    }) = &mut self.gesture
                    {
                        // The region may have been moved, too.
                        (held.map, held.tick) = (map, tick);
                    }
                }
                None => self.gesture = None,
            }
        }
        if !self.marker.is_some_and(|marker| self.can_delete(marker)) {
            self.marker = None;
        }
        cx.notify();
    }

    /// Whether ⌫ means this marker, and not the selected regions.
    fn can_delete(&self, (clip, frame): (ClipId, i64)) -> bool {
        if let Some(Drag::Marker(held, _)) = self.gesture.as_ref().map(|g| &g.drag)
            && (held.clip, held.frame) == (clip, frame)
        {
            // It may not be in the project yet.
            return true;
        }
        let has_it = |r: &AudioRegion| {
            let points = r.flex.points();
            points.binary_search_by_key(&frame, |p| p.frame).is_ok()
        };
        self.flex_is_on() && self.is_selected(clip) && self.region(clip).is_some_and(has_it)
    }

    /// The lines are those of the tracks area.
    pub fn set_division(&mut self, division: u8, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.grid.division, division) != division {
            cx.notify();
        }
    }

    /// The owner drives the redraw together with the transport.
    pub fn set_playhead(&mut self, tick: f64) -> bool {
        std::mem::replace(&mut self.playhead, tick) != tick
    }

    #[cfg(test)]
    pub fn playhead(&self) -> f64 {
        self.playhead
    }

    /// Where this frame of a file is heard, in window coordinates.
    #[cfg(test)]
    pub fn place_of(&self, clip: ClipId, frame: i64) -> Option<Pt> {
        let region = self.region(clip)?;
        let x = self.x(region.tick_of(&self.map(region), frame));
        Some(point(x, self.waves().center().y))
    }

    pub fn regions(&self) -> &[AudioRegion] {
        self.content.as_ref().map_or(&[], |c| &c.regions)
    }

    fn region(&self, clip: ClipId) -> Option<&AudioRegion> {
        self.regions().iter().find(|r| r.clip.id == clip)
    }

    fn is_selected(&self, clip: ClipId) -> bool {
        self.selected.contains(&clip)
    }

    fn selected_regions(&self) -> impl Iterator<Item = &AudioRegion> {
        self.regions()
            .iter()
            .filter(|r| self.is_selected(r.clip.id))
    }

    fn flex_is_on(&self) -> bool {
        self.content.as_ref().is_some_and(|c| c.mode.is_some())
    }

    /// The markers as they are heard, with those that are being dragged.
    fn map(&self, region: &AudioRegion) -> FlexMap {
        match self.gesture.as_ref().map(|g| &g.drag) {
            Some(Drag::Marker(held, _)) if held.clip == region.clip.id => held.map.clone(),
            _ if self.flex_is_on() => region.flex.clone(),
            _ => FlexMap::default(),
        }
    }

    // ---- where things are --------------------------------------------------

    fn extent(&self) -> Extent {
        let ends = self.regions().iter();
        Extent {
            width: self.areas.lane.size.width.into(),
            height: self.areas.lane.size.height.into(),
            end: ends.map(AudioRegion::until).max().unwrap_or(0),
            tracks: 1,
            between: 0.0,
        }
    }

    fn prepare(&mut self, bounds: Rect) {
        let mut bounds = bounds;
        if self.pitch_mode() {
            let width = px(50.).min(bounds.size.width);
            bounds.origin.x += width;
            bounds.size.width -= width;
        }
        let ruler = Rect::new(bounds.origin, size(bounds.size.width, px(RULER)));
        let lane = Rect::from_corners(ruler.bottom_left(), bounds.bottom_right());
        self.areas = Areas { ruler, lane };
        let extent = self.extent();
        if self.fit_pending && extent.width > 1.0 {
            self.fit();
        }
        self.viewport.clamp(extent);
        self.follow_pointer();
    }

    /// Shows what is selected, or everything.
    fn fit(&mut self) {
        let is_selected = self.selected_regions().next().is_some();
        let regions = || {
            let regions = self.regions().iter();
            regions.filter(|r| !is_selected || self.is_selected(r.clip.id))
        };
        let start = regions().map(|r| r.clip.start).min();
        let end = regions().map(|r| r.clip.end()).max();
        let (Some(start), Some(end)) = (start, end) else {
            return;
        };
        self.fit_pending = false;
        let extent = self.extent();
        self.viewport.fit_time(start..end, extent);
    }

    /// As in the tracks area, but only sideways: there is just one lane.
    fn zoom_to(&mut self, area: Rect) {
        let area = area.intersect(&self.areas.lane);
        let (before, extent) = (self.viewport, self.extent());
        if area.size.width >= widgets::MIN_ZOOM_AREA {
            let time = self.tick(area.left()) as Ticks..self.tick(area.right()).ceil() as Ticks;
            self.viewport.fit_time(time, extent);
            self.former.keep(before, self.viewport);
        } else if area.size.height < widgets::MIN_ZOOM_AREA {
            self.former.go_back(&mut self.viewport, extent);
        }
    }

    fn tick(&self, x: Pixels) -> f64 {
        let x = x - self.areas.lane.left();
        self.viewport.tick_at(x.into())
    }

    fn x(&self, tick: f64) -> Pixels {
        self.areas.lane.left() + px(self.viewport.x_of(tick))
    }

    /// Where the waveforms are.
    fn waves(&self) -> Rect {
        let lane = self.areas.lane;
        let top = (lane.top() + px(TITLE)).min(lane.bottom());
        Rect::from_corners(point(lane.left(), top), lane.bottom_right())
    }

    /// The region there, also in what it repeats. Of those that overlap, it is the
    /// one that is heard.
    fn region_at(&self, p: Pt) -> Option<&AudioRegion> {
        if !self.areas.lane.contains(&p) {
            return None;
        }
        let tick = self.tick(p.x);
        self.regions().iter().rfind(|r| r.plays_at(tick))
    }

    /// The closest of these frames that is heard right at the pointer.
    fn nearest(
        &self,
        region: &AudioRegion,
        map: &FlexMap,
        x: Pixels,
        frames: impl Iterator<Item = i64>,
    ) -> Option<i64> {
        let away = |frame: i64| (self.x(region.tick_of(map, frame)) - x).abs();
        frames
            .filter(|frame| away(*frame) <= px(NEAR))
            .min_by(|a, b| f32::from(away(*a)).total_cmp(&away(*b).into()))
    }

    fn marker_at(&self, region: &AudioRegion, p: Pt) -> Option<i64> {
        if !self.flex_is_on() || !self.waves().contains(&p) {
            return None;
        }
        let markers = region.markers(&region.flex, region.whole());
        let markers = markers.iter().map(|point| point.frame);
        self.nearest(region, &region.flex, p.x, markers)
    }

    fn hit_at(&self, region: &AudioRegion, p: Pt) -> Option<i64> {
        let map = self.map(region);
        self.nearest(region, &map, p.x, region.hits(&map, region.whole()))
    }

    /// What a press there takes hold of: the marker at the pointer, or else a new
    /// one. As in Logic, one that is made in the lower half comes with two more,
    /// on the hits before and after it, which keep everything else in its place.
    /// While several regions are selected, a press chooses one of them first.
    fn hold(&self, p: Pt) -> Option<Held> {
        let region = self.region_at(p)?;
        let (clip, map) = (region.clip.id, &region.flex);
        let is_ready = self.flex_is_on() && self.is_selected(clip) && self.waves().contains(&p);
        // In what a loop repeats, there is nothing to take hold of.
        if !is_ready || self.tick(p.x) >= region.clip.end() as f64 {
            return None;
        }
        let there = self.marker_at(region, p);
        if there.is_none() && self.selected.len() > 1 {
            return None;
        }
        let frame = there
            .or_else(|| self.hit_at(region, p))
            .unwrap_or_else(|| map.frame_at(region.heard_at(self.tick(p.x))).round() as i64);
        let pin = there.is_none() && p.y > self.waves().center().y;
        let hits = pin.then(|| map.hit_frames(region.edges, region.hits(map, region.whole())));
        let hits = hits.into_iter().flatten();
        let (points, [before, after]) = map.hold_marker(region.edges, frame, hits);
        Some(Held {
            clip,
            frame,
            is_new: there.is_none(),
            tick: region.tick_of(map, frame),
            room: flex_room(frame, before, after),
            map: map.with(region.edges, &points)?,
            points,
        })
    }

    // ---- the pointer -------------------------------------------------------

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn selection_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.gesture.is_some() || self.pitch.drag.is_some() {
            return;
        }
        let lane = self.areas.lane;
        if let Some(region) = self.pitch_region().filter(|_| self.pitch_mode()) {
            let x = self.x((region.clip.start as f64 + region.clip.end() as f64) / 2.0);
            let note = region
                .notes()
                .find(|note| self.pitch.selected.contains(&note.from));
            let at = note.map_or(point(x, lane.center().y), |note| {
                self.bar(region, note, 0).center()
            });
            let at = crate::app_menu::menu_position(at, self.waves());
            cx.emit(OpenMenu {
                popup: Popup::Pitch,
                at,
            });
            return;
        }
        let marker = self.marker.filter(|(clip, _)| self.is_selected(*clip));
        let region = marker
            .and_then(|(clip, _)| self.region(clip))
            .or_else(|| self.selected_regions().next())
            .or_else(|| self.regions().first());
        let Some(region) = region else { return };
        let x = match marker {
            Some((_, frame)) => self.x(region.tick_of(&region.flex, frame)),
            None => self.x((region.clip.start as f64 + region.clip.end() as f64) / 2.0),
        };
        let at = crate::app_menu::menu_position(point(x, lane.center().y), lane);
        self.show_region_menu(region.clip.id, marker, None, at, window, cx);
    }

    /// As in the tracks area.
    pub fn press_for_menu(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let at = event.position;
        let asks = widgets::wants_menu(event) && !self.wants_zoom(event);
        if !asks || self.gesture.is_some() {
            return false;
        }
        if self.pitch_mode() && self.pitch_press(at, event.modifiers, true, window, cx) {
            return true;
        }
        let Some(region) = self.region_at(at) else {
            return false;
        };
        let clip = region.clip.id;
        let marker = self.marker_at(region, at).map(|frame| (clip, frame));
        let hit = self.hit_at(region, at).map(|frame| (clip, frame));
        self.show_region_menu(clip, marker, hit, at, window, cx);
        true
    }

    fn show_region_menu(
        &mut self,
        clip: ClipId,
        marker: Option<(ClipId, i64)>,
        hit: Option<(ClipId, i64)>,
        at: Pt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        self.marker = marker;
        if !self.is_selected(clip) {
            cx.emit(AudioEvent::Select {
                clip,
                extend: false,
            });
        }
        let popup = Popup::Audio { marker, hit };
        cx.emit(OpenMenu { popup, at });
        cx.notify();
    }

    fn wants_zoom(&self, event: &MouseDownEvent) -> bool {
        widgets::wants_zoom(event) && self.areas.lane.contains(&event.position)
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (p, m) = (event.position, event.modifiers);
        let is_free = self.gesture.is_none() && self.pitch.drag.is_none();
        let zooms = is_free && self.wants_zoom(event);
        if !zooms && (self.press_for_menu(event, window, cx) || event.button != MouseButton::Left) {
            return;
        }
        self.focus.focus(window, cx);
        self.cancel(cx);
        if !zooms && self.pitch_mode() && self.waves().contains(&p) {
            self.pitch_press(p, m, false, window, cx);
            return;
        }
        let drag = if zooms {
            Some(Drag::Zoom)
        } else if self.areas.ruler.contains(&p) {
            self.seek(p, m).map(|at| {
                if m == Modifiers::alt() {
                    let view = self.viewport;
                    Drag::RulerZoom { at, view }
                } else {
                    Drag::Seek(at)
                }
            })
        } else if let Some(region) = self.region_at(p) {
            let clip = region.clip.id;
            let marker = self.marker_at(region, p).map(|frame| (clip, frame));
            let is_first = event.click_count == 1;
            if is_first {
                self.first_click = marker;
            }
            let extend = widgets::adds_to_selection(m);
            if extend || !self.is_selected(clip) {
                // The first press only says which region is meant.
                self.marker = None;
                return cx.emit(AudioEvent::Select { clip, extend });
            }
            if let (Some((clip, frame)), false) = (marker, is_first)
                && self.first_click.take() == marker
            {
                return cx.emit(AudioEvent::DeleteMarker { clip, frame });
            }
            // Who double-clicks next to a marker does not want one more.
            let held = self.hold(p).filter(|held| is_first || !held.is_new);
            self.marker = held.as_ref().map(|held| (held.clip, held.frame));
            if held.is_none() && self.selected.len() > 1 {
                let extend = false;
                return cx.emit(AudioEvent::Select { clip, extend });
            }
            held.map(|held| Drag::Marker(held, DragTime::new(self, p, m)))
        } else {
            self.marker = None;
            None
        };
        self.gesture = drag.map(|drag| Gesture {
            pressed: p,
            now: p,
            moved: false,
            drag,
        });
        cx.notify();
    }

    fn seek(&self, p: Pt, modifiers: Modifiers) -> Option<Ticks> {
        let bars = &self.content.as_ref()?.bars;
        let scale = self.viewport.ticks_per_px();
        Some(self.grid.snap(self.tick(p.x), bars, scale, modifiers))
    }

    /// Whether the drag goes on while this button is down. The Zoom tool has either one,
    /// see [`widgets::wants_zoom`].
    fn is_held_with(&self, button: MouseButton) -> bool {
        let zooms = matches!(&self.gesture, Some(g) if matches!(g.drag, Drag::Zoom));
        button == MouseButton::Left || button == MouseButton::Right && zooms
    }

    fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.pitch.drag.is_some() {
            if event.pressed_button == Some(MouseButton::Left) {
                self.pitch_move(event.position, event.modifiers);
                cx.notify();
            } else {
                self.release(cx)
            }
            return;
        }
        if !(event.pressed_button).is_some_and(|button| self.is_held_with(button)) {
            self.release(cx);
        }
        let (p, m) = (event.position, event.modifiers);
        let Some(mut gesture) = self.gesture.take() else {
            // It shows what a press would do.
            let inside = self.areas.lane.contains(&p) || self.areas.ruler.contains(&p);
            if self.content.is_some() && (inside || self.pointer_inside) {
                cx.notify();
            }
            self.pointer_inside = inside;
            return;
        };
        gesture.now = p;
        // The same three pixels as in the tracks area.
        gesture.moved |= (p - gesture.pressed).magnitude() > 3.0;
        match &mut gesture.drag {
            Drag::Seek(tick) => *tick = self.seek(p, m).unwrap_or(*tick),
            Drag::Marker(held, time) if gesture.moved => {
                self.drag_marker(held, time, gesture.pressed, p, m);
            }
            Drag::RulerZoom { view, .. } => {
                let x = (gesture.pressed.x - self.areas.lane.left()).into();
                let way = (p.y - gesture.pressed.y).into();
                self.viewport = view.zoomed_by_drag(x, way, self.extent());
            }
            Drag::Marker(..) | Drag::Zoom => {}
        }
        self.gesture = Some(gesture);
        cx.notify();
    }

    fn drag_marker(&self, held: &mut Held, time: &mut DragTime, from: Pt, to: Pt, m: Modifiers) {
        let (delta, is_aside) = time.move_to(self, to, (to.x - from.x).into(), m);
        let (Some(c), Some(region), Some((low, high))) =
            (&self.content, self.region(held.clip), held.room)
        else {
            return;
        };
        let heard_at = if is_aside {
            let wanted = held.tick + delta;
            let tick = self.grid.snap(wanted, &c.bars, time.scale, m);
            let heard_at = region.heard_at(tick as f64).round() as i64;
            heard_at.clamp(low, high)
        } else {
            region.flex.heard_at(held.frame as f64).round() as i64
        };
        if heard_at == held.heard_at() {
            return;
        }
        let mut points = held.points.clone();
        for point in points.iter_mut().filter(|p| p.frame == held.frame) {
            point.heard_at = heard_at;
        }
        if let Some(map) = region.flex.with(region.edges, &points) {
            (held.points, held.map) = (points, map);
        }
    }

    /// Refresh the preview when the time under a still pointer changes.
    fn follow_pointer(&mut self) {
        if let Some(mut g) = self.gesture.take() {
            if let Drag::Marker(held, time) = &mut g.drag
                && g.moved
                && time.view_changed(self, g.now)
            {
                let modifiers = time.modifiers;
                self.drag_marker(held, time, g.pressed, g.now, modifiers);
            }
            self.gesture = Some(g);
        }
        if let Some(drag) = &self.pitch.drag
            && matches!(drag.action, Some(PitchAction::Move(..)))
            && drag.time.view_changed(self, drag.now)
        {
            self.pitch_move(drag.now, drag.time.modifiers);
        }
    }

    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.pitch.drag = None;
        if let Some(Drag::RulerZoom { view, .. }) = self.gesture.take().map(|g| g.drag) {
            self.viewport = view;
        }
        self.menu = None;
        self.menu_keys.reset();
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        self.follow_pointer();
        if self.pitch.drag.is_some() {
            return self.pitch_release(cx);
        }
        let Some(gesture) = self.gesture.take() else {
            return;
        };
        cx.notify();
        match gesture.drag {
            Drag::Zoom => self.zoom_to(widgets::area_between(gesture.pressed, gesture.now)),
            Drag::Seek(at) | Drag::RulerZoom { at, .. } => cx.emit(AudioEvent::GoTo(at)),
            Drag::Marker(held, _) => {
                let region = self.region(held.clip);
                let before = region.map(|r| r.flex.heard_at(held.frame as f64).round() as i64);
                let is_moved = before != Some(held.heard_at());
                if is_moved || held.is_new {
                    let label = match (is_moved, held.points.len()) {
                        (true, _) => n!("Move Flex Marker"),
                        (false, 1) => n!("Add Flex Marker"),
                        (false, _) => n!("Add Flex Markers"),
                    };
                    cx.emit(AudioEvent::Flex {
                        clip: held.clip,
                        label: label.0,
                        points: held.points,
                    });
                }
            }
        }
    }

    // ---- the keyboard and the view -----------------------------------------

    /// To the grid that was chosen here, and to the division if none was. A division counts
    /// even where it has no lines, as with Q in the Tracks area.
    fn quantize(&mut self, cx: &mut Context<Self>) {
        let Some(c) = &self.content else { return };
        let start = self.selected_regions().next().map(|r| r.clip.start);
        let signature = c.bars.at(start.unwrap_or(0).max(0)).signature;
        let grid = match self.grid.snap {
            Snap::Smart | Snap::Division => self.grid.division_length(),
            _ => self.grid.step(signature, self.viewport.ticks_per_px()),
        };
        cx.emit(AudioEvent::Quantize(grid));
    }

    /// Not while the mouse holds it. A menu has no key that comes up, see `by_key`.
    fn delete_marker(&mut self, by_key: bool, cx: &mut Context<Self>) {
        let is_repeat = by_key && self.delete_is_down;
        if self.gesture.is_some() || is_repeat {
            return;
        }
        if let Some((clip, frame)) = self.marker.take() {
            self.delete_is_down = by_key;
            cx.emit(AudioEvent::DeleteMarker { clip, frame });
            cx.notify();
        }
    }

    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if deletes(&event.keystroke) {
            self.end_delete(cx);
        }
    }

    /// The key has come up, or it can do so unseen.
    fn end_delete(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.delete_is_down) {
            // Until it is drawn again, the next press would still end here.
            cx.notify();
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if widgets::is_window_system_key(&event.keystroke) {
            return;
        }
        if self.menu_key(event, window, cx) {
            return cx.stop_propagation();
        }
        let key = event.keystroke.key.as_str();
        let modifiers = as_mac(event.keystroke.modifiers);
        let is_for_others = !cfg!(target_os = "macos") && modifiers.control;
        if self.pitch_mode() && !is_for_others && self.pitch_key(key, modifiers, cx) {
            cx.stop_propagation();
            return;
        }
        if key == "escape" && self.gesture.is_some() {
            self.cancel(cx);
            cx.stop_propagation();
        }
    }

    /// Around the playhead if it can be seen.
    fn zoom_by(&mut self, factor: f64, cx: &mut Context<Self>) {
        let extent = self.extent();
        let playhead = self.viewport.x_of(self.playhead);
        let is_seen = (0.0..=extent.width).contains(&playhead);
        let x = if is_seen {
            playhead
        } else {
            extent.width / 2.0
        };
        self.viewport.zoom_at(x, factor, extent);
        cx.notify();
    }

    fn zoom_waves_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        self.wave_zoom = (self.wave_zoom * factor).clamp(WAVE_ZOOM.start, WAVE_ZOOM.end);
        cx.notify();
    }

    fn zoom_at(&mut self, p: Pt, factor: f64, cx: &mut Context<Self>) {
        let x = (p.x - self.areas.lane.left()).into();
        self.viewport.zoom_at(x, factor, self.extent());
        cx.notify();
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        if self.gesture.is_some() {
            return;
        }
        let paused = self
            .scrolled_at
            .is_none_or(|at| at.elapsed() > Duration::from_millis(150));
        if paused || event.touch_phase == TouchPhase::Started {
            self.scroll_zoom = widgets::wheel_zooms(event.modifiers);
        }
        self.scrolled_at = Some(Instant::now());
        let delta = event.delta.pixel_delta(px(20.0));
        let extent = self.extent();
        if self.scroll_zoom {
            let x = (event.position.x - self.areas.lane.left()).into();
            self.viewport
                .zoom_by_way(x, widgets::wheel_zoom(event), extent);
        } else {
            if self.pitch_mode() {
                self.pitch.centre =
                    (self.pitch.centre - f32::from(delta.y) / self.pitch_height()).clamp(0., 127.);
            }
            self.viewport.pan(delta.x.into(), 0.0, extent);
        }
        cx.notify();
    }
}
