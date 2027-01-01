//! Draws the timeline.
//!
//! Waveforms use one opaque quad per pixel column. GPUI batches quads
//! into a single instanced draw call, and on this machine that measured about
//! four times cheaper than one path per clip. Only visible columns are
//! emitted, so the number of quads follows the window width. On top of that,
//! the lane index skips regions that cannot intersect the screen.

use std::collections::HashMap;
use std::panic::Location;
use std::time::Instant;

use gpui::{
    App, Bounds, ContentMask, Context, Corners, CursorStyle, DispatchPhase, Element, ElementId,
    Entity, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, PinchEvent, Pixels,
    Point, ScrollEvent, SharedString, Style, TextAlign, TextRun, TransformationMatrix, Window,
    fill, point, px, relative, size,
};
use moss_project_model::{
    Clip, ClipId, Loop, NewNote, Note, OverlappingAudio, Placed, Project, TICKS_PER_SHOWN_TICK,
    Ticks, TrackId, TrackKind, gain_of,
};
use moss_project_session::RecordingPreview;

use crate::musical_time::Position;
use crate::project_window::workspace::Workspace;
use crate::timeline::automation;
use crate::timeline::global_tracks;
use crate::timeline::grid::{Line, bars_between};
use crate::timeline::regions::Preview;
use crate::timeline::ruler::Strip;
use crate::timeline::takes;
use crate::timeline::track_header;
use crate::timeline::viewport::Viewport;
use crate::timeline::waveform::Waveform;
use crate::timeline::{Gesture, Timeline, Tool};
use crate::widgets;
use crate::widgets::editor_paint;
use crate::widgets::icons::Icon;
use crate::widgets::theme::{self, TrackColors};

const CLIP_TITLE_HEIGHT: f32 = 16.0;
/// Of the corners of a region.
const CLIP_RADIUS: f32 = 5.0;
/// How much room an icon in the title of a region takes.
const SIGN: f32 = 13.0;
/// Narrower clips get no name.
const MIN_LABEL_WIDTH: f32 = 34.0;
/// Bar numbers are at least this far apart.
const BAR_NUMBER_SPACING: f64 = 56.0;
pub(super) const LABEL_HEIGHT: f32 = 14.0;

/// Between a region and the next track.
pub fn clip_inset(track_height: f32) -> f32 {
    if track_height < 40. { 1. } else { 3. }
}

/// How far the title of a region goes down from the top of its track.
pub fn clip_title_bottom(track_height: f32) -> f32 {
    clip_inset(track_height) + CLIP_TITLE_HEIGHT
}

pub struct TimelineElement(pub Entity<Timeline>);

impl Element for TimelineElement {
    type RequestLayoutState = ();
    type PrepaintState = (Hitbox, f64);

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let playhead = self.0.update(cx, |timeline, cx| {
            let playhead = timeline.document.read(cx).playhead();
            timeline.prepare_frame(bounds, playhead, cx);
            playhead
        });
        (
            window.insert_hitbox(bounds, HitboxBehavior::Normal),
            playhead,
        )
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        (hitbox, playhead): &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let started = Instant::now();
        let quads = window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.0
                .update(cx, |timeline, cx| paint(timeline, *playhead, window, cx))
        });
        self.0.update(cx, |timeline, cx| {
            match &timeline.gesture {
                Some(Gesture::Gain(_) | Gesture::RulerZoom { .. }) => {
                    window.set_window_cursor_style(CursorStyle::ResizeUpDown);
                }
                Some(Gesture::Region(d)) => window.set_window_cursor_style(d.cursor()),
                Some(Gesture::Band(_) | Gesture::Zoom { .. }) => {
                    window.set_window_cursor_style(CursorStyle::Crosshair);
                }
                Some(Gesture::Header(_) | Gesture::Signature(_)) => {
                    window.set_window_cursor_style(CursorStyle::ClosedHand);
                }
                Some(Gesture::Range(drag)) => window.set_window_cursor_style(drag.cursor()),
                Some(Gesture::Swipe(swipe)) => window.set_window_cursor_style(swipe.cursor()),
                Some(Gesture::Listen(_)) => {
                    window.set_window_cursor_style(CursorStyle::PointingHand);
                }
                Some(Gesture::Curve(drag)) => window.set_window_cursor_style(drag.cursor()),
                Some(Gesture::Tempo(drag)) => window.set_window_cursor_style(drag.cursor()),
                Some(Gesture::Chord(drag)) => window.set_window_cursor_style(drag.cursor()),
                Some(Gesture::Box(drag)) => window.set_window_cursor_style(drag.cursor()),
                Some(Gesture::Playhead { .. }) => {}
                None => {
                    // What is under the pointer also changes when the view scrolls.
                    let pointer = window.mouse_position();
                    if bounds.contains(&pointer) {
                        timeline.cursor = timeline.cursor_over(pointer, window.modifiers(), cx);
                    }
                    if let Some(cursor) = timeline.cursor {
                        window.set_cursor_style(cursor, hitbox);
                    }
                }
            }
            timeline.finish_frame(started, quads, window.refresh_interval(cx));
        });
        self.listen(hitbox, window);
    }
}

impl TimelineElement {
    /// Listeners last for one frame, so every paint registers them again.
    fn listen(&self, hitbox: &Hitbox, window: &mut Window) {
        let (timeline, hit) = (self.0.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hit.should_handle_scroll(window) {
                timeline.update(cx, |timeline, cx| timeline.scrolled(event, cx));
            }
        });
        let (timeline, hit) = (self.0.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
            // Not `is_hovered`: that is false after a key press until the
            // mouse moves, so pinching right after the space bar would fail.
            if phase == DispatchPhase::Bubble && hit.should_handle_scroll(window) {
                timeline.update(cx, |timeline, cx| timeline.pinched(event, cx));
            }
        });
        let (timeline, hit) = (self.0.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hit.is_hovered(window) {
                timeline.update(cx, |timeline, cx| timeline.pressed(event, window, cx));
            }
        });
        let timeline = self.0.clone();
        window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture
                && matches!(timeline.read(cx).gesture, Some(Gesture::Gain(_)))
            {
                // Its release was lost. Without one it would stay loud.
                timeline.update(cx, |timeline, cx| timeline.released(cx));
            }
        });
        // Moves and releases are watched everywhere, so that a drag survives
        // leaving the timeline or the window.
        let timeline = self.0.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                timeline.update(cx, |timeline, cx| timeline.moved(event, cx));
            }
        });
        let timeline = self.0.clone();
        window.on_mouse_event(move |event: &gpui::FileDropEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture
                && matches!(
                    event,
                    gpui::FileDropEvent::Exited | gpui::FileDropEvent::Ended
                )
                && timeline.read(cx).files.is_some()
            {
                timeline.update(cx, Timeline::clear_files);
                cx.stop_active_drag(window);
            }
        });
        let timeline = self.0.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            timeline.update(cx, |timeline, cx| match event.button {
                MouseButton::Left => {
                    timeline.clear_files(cx);
                    timeline.released(cx)
                }
                MouseButton::Right => timeline.released_right(event.position, window, cx),
                _ => {}
            });
        });
    }
}

/// Text and icons to draw once all quads are down: shaping needs `&mut App`, which
/// is not available while the project is being read.
struct Label {
    content: Content,
    origin: Point<Pixels>,
    clip: Bounds<Pixels>,
    color: Hsla,
}

enum Content {
    Text(SharedString),
    /// How large it is.
    Icon(Icon, f32),
}

/// Counts what it draws, for the frame statistics.
pub struct Painter<'a> {
    window: &'a mut Window,
    /// Size of a device pixel in logical pixels.
    pub device_pixel: f32,
    quads: usize,
    labels: Vec<Label>,
    /// Those before this one belong to other tracks, where nothing more is drawn.
    first_label: usize,
}

impl Painter<'_> {
    /// Nothing that `paint` draws is seen outside of `bounds`.
    pub fn clipped(&mut self, bounds: Bounds<Pixels>, paint: impl FnOnce(&mut Painter)) {
        let Self {
            window,
            device_pixel,
            quads,
            labels,
            first_label,
        } = self;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let mut inner = Painter {
                window,
                device_pixel: *device_pixel,
                quads: *quads,
                labels: std::mem::take(labels),
                first_label: *first_label,
            };
            paint(&mut inner);
            *quads = inner.quads;
            *labels = inner.labels;
        });
    }

    /// The volume of a track with its level, and the handle at `knob`.
    pub fn level_groove(
        &mut self,
        groove: Bounds<Pixels>,
        levels: [f32; 2],
        knob: Pixels,
        color: Hsla,
    ) {
        self.quads += 5;
        let knob = point(knob, groove.center().y);
        widgets::paint_level_groove(groove, levels, knob, color, self.window);
    }

    /// A shape whose corners are not all as round.
    pub fn shape(&mut self, bounds: Bounds<Pixels>, corners: Corners<Pixels>, color: Hsla) {
        self.quads += 1;
        self.window
            .paint_quad(fill(bounds, color).corner_radii(corners));
    }

    /// A line through these points.
    pub fn line(&mut self, points: &[Point<Pixels>], width: f32, color: Hsla) {
        self.path(PathBuilder::stroke(px(width)), points, color);
    }

    /// What is between a line and the height `bottom`.
    pub fn area(&mut self, line: &[Point<Pixels>], bottom: Pixels, color: Hsla) {
        let (Some(first), Some(last)) = (line.first(), line.last()) else {
            return;
        };
        let mut outline = line.to_vec();
        outline.extend([point(last.x, bottom), point(first.x, bottom), *first]);
        self.path(PathBuilder::fill(), &outline, color);
    }

    fn path(&mut self, mut path: PathBuilder, points: &[Point<Pixels>], color: Hsla) {
        let [first, rest @ ..] = points else {
            return;
        };
        path.move_to(*first);
        for point in rest {
            path.line_to(*point);
        }
        // Fails only for a path without any length.
        if let Ok(path) = path.build() {
            self.quads += 1;
            self.window.paint_path(path, color);
        }
    }

    pub fn column_ticks(&self, t: &Timeline) -> f64 {
        t.viewport.ticks_per_px() * f64::from(wave_column(&t.viewport, self.device_pixel))
    }

    pub fn rounded(&mut self, bounds: Bounds<Pixels>, radius: f32, color: Hsla) {
        self.quads += 1;
        self.window
            .paint_quad(fill(bounds, color).corner_radii(px(radius)));
    }

    pub fn rect(&mut self, bounds: Bounds<Pixels>, color: Hsla) {
        self.quads += 1;
        self.window.paint_quad(fill(bounds, color));
    }

    /// A line exactly one device pixel wide.
    pub fn vertical_line(&mut self, x: Pixels, top: Pixels, bottom: Pixels, color: Hsla) {
        let x = self.window.pixel_snap(x);
        let width = px(self.device_pixel);
        self.rect(
            Bounds::from_corners(point(x, top), point(x + width, bottom)),
            color,
        );
    }

    pub fn horizontal_line(&mut self, y: Pixels, left: Pixels, right: Pixels, color: Hsla) {
        let y = self.window.pixel_snap(y);
        let height = px(self.device_pixel);
        self.rect(
            Bounds::from_corners(point(left, y), point(right, y + height)),
            color,
        );
    }

    /// Cuts the collected labels where `bounds`, which was drawn after them,
    /// covers them.
    pub fn cover_labels(&mut self, bounds: Bounds<Pixels>) {
        for label in &mut self.labels[self.first_label..] {
            let clip = &mut label.clip;
            if !clip.intersects(&bounds) {
                continue;
            }
            let height = match label.content {
                Content::Text(_) => LABEL_HEIGHT,
                Content::Icon(_, size) => size,
            };
            *clip = if bounds.top() >= label.origin.y + px(height) {
                Bounds::from_corners(clip.origin, point(clip.right(), bounds.top()))
            } else if bounds.bottom() <= label.origin.y {
                Bounds::from_corners(point(clip.left(), bounds.bottom()), clip.bottom_right())
            } else if clip.left() < bounds.left() {
                Bounds::from_corners(clip.origin, point(bounds.left(), clip.bottom()))
            } else {
                let left = bounds.right().min(clip.right());
                Bounds::from_corners(point(left, clip.top()), clip.bottom_right())
            };
        }
    }

    pub fn label(
        &mut self,
        text: impl Into<SharedString>,
        origin: Point<Pixels>,
        clip: Bounds<Pixels>,
        color: Hsla,
    ) {
        self.labels.push(Label {
            content: Content::Text(text.into()),
            origin,
            clip,
            color,
        });
    }

    pub fn label_width(&self, text: &str) -> Pixels {
        editor_paint::label_width(text, self.window)
    }

    pub fn tag_width(&self, text: &str, guess: f32, margins: f32) -> Pixels {
        editor_paint::tag_width(text, guess, margins, self.window)
    }

    pub fn icon(
        &mut self,
        icon: Icon,
        center: Point<Pixels>,
        size: f32,
        clip: Bounds<Pixels>,
        color: Hsla,
    ) {
        self.labels.push(Label {
            content: Content::Icon(icon, size),
            origin: center - point(px(size / 2.0), px(size / 2.0)),
            clip,
            color,
        });
    }
}

/// Returns the number of quads drawn.
fn paint(
    timeline: &mut Timeline,
    playhead: f64,
    window: &mut Window,
    cx: &mut Context<Timeline>,
) -> usize {
    if timeline.tool == Tool::Gain {
        // Another region is under the pointer after scrolling, too.
        let at = window.mouse_position();
        timeline.hover = timeline.clip_under(at, cx).map(|c| (c.id, at));
    }
    let mut painter = Painter {
        device_pixel: 1.0 / window.scale_factor(),
        window,
        quads: 0,
        labels: Vec::new(),
        first_label: 0,
    };
    paint_lanes(timeline, &mut painter, cx);
    paint_ruler(timeline, &mut painter, cx);
    global_tracks::paint::rows(timeline, &mut painter, cx);
    paint_headers(timeline, &mut painter, cx);
    paint_tag(timeline, &mut painter, cx);

    let Painter {
        window,
        quads,
        labels,
        ..
    } = painter;
    for label in labels {
        paint_label(label, window, cx);
    }
    quads + paint_playhead(timeline, playhead, window)
}

fn peer_tag(lane: Bounds<Pixels>, x: Pixels, width: Pixels) -> Option<Bounds<Pixels>> {
    // The cursor often starts exactly where the name of a region starts.
    // On very short rows keep just the line rather than obscure the title.
    let top = lane.top() + px(clip_title_bottom(lane.size.height.into()) + 1.);
    let height = px(LABEL_HEIGHT + 2.);
    if top + height > lane.bottom() || x >= lane.right() {
        return None;
    }
    let width = width.min(lane.size.width);
    let left = (x + px(2.)).min(lane.right() - width);
    Some(Bounds::new(point(left, top), size(width, height)))
}

#[test]
fn peer_name_leaves_the_region_title_clear() {
    for height in [28., 60., 84.] {
        let lane = Bounds::new(point(px(475.), px(130.)), size(px(600.), px(height)));
        for x in [lane.left(), lane.right() - px(8.)] {
            if let Some(tag) = peer_tag(lane, x, px(36.)) {
                assert!(tag.top() >= lane.top() + px(clip_title_bottom(height)));
                assert!(tag.bottom() <= lane.bottom() && tag.right() <= lane.right());
            } else {
                assert!(height < 40.);
            }
        }
    }
}

fn paint_lanes(timeline: &Timeline, painter: &mut Painter, cx: &Context<Timeline>) {
    let viewport = &timeline.viewport;
    let lanes = timeline.areas.lanes;
    let tracks = timeline.document.read(cx).session().visible_tracks(false);

    painter.rect(lanes, theme::window());
    for (index, _) in tracks.iter().enumerate() {
        let mut lane = timeline.lane_bounds(index);
        lane.size.height += px(timeline.lanes_below(index));
        let color = if index % 2 == 0 {
            theme::lane()
        } else {
            theme::lane_alternate()
        };
        painter.rect(lane.intersect(&lanes), color);
    }

    lines_on_screen(timeline, cx, |tick, line| {
        let color = match line {
            Line::Bar(_) => theme::grid_bar(),
            Line::Group => theme::grid_bar().opacity(0.7),
            Line::Beat => theme::grid_beat(),
            Line::Division => theme::grid_beat().opacity(0.55),
        };
        let x = lanes.left() + px(viewport.x_of(tick as f64));
        if x >= lanes.left() {
            painter.vertical_line(x, lanes.top(), lanes.bottom(), color);
        }
    });

    let w = timeline.document.read(cx);
    let from = viewport.tick_at(0.) as Ticks;
    let to = viewport.tick_at(lanes.size.width.into()).ceil() as Ticks;
    let copying = matches!(timeline.gesture, Some(Gesture::Region(d)) if d.copy);
    for index in 1..=tracks.len() {
        let y = lanes.top() + px(timeline.y_of_row(index));
        if y > lanes.top() && y < lanes.bottom() {
            painter.horizontal_line(y, lanes.left(), lanes.right(), theme::border());
        }
    }
    painter.clipped(lanes, |painter| {
        let mut rows = HashMap::new();
        let mut shadows = None;
        for (row, track) in tracks.iter().enumerate() {
            let mut lane = timeline.lane_bounds(row);
            lane.size.height += px(timeline.lanes_below(row));
            if !lane.intersects(&lanes) {
                continue;
            }
            let is_silent = w.session().silence(track.id).is_some();
            rows.insert(track.id, (row, is_silent));
            if w.session().closed(track.id, false) {
                let shadows = shadows.get_or_insert_with(|| shadows_in_stacks(timeline, w));
                paint_overview(timeline, w, row, track, shadows, painter);
            }
            painter.first_label = painter.labels.len();
            for clip in w.between(track.id, from, to) {
                if !copying && timeline.preview.get(clip.id).is_some() {
                    continue;
                }
                let is_selected = w.is_selected(clip.id);
                paint_clip(
                    timeline,
                    w,
                    clip,
                    (row, is_silent),
                    is_selected,
                    painter,
                    cx,
                );
            }
        }
        painter.first_label = 0;
        let dragged = timeline.preview.iter();
        for clip in dragged.filter(|c| c.start < to && c.repeats_until > from) {
            if let Some(&row) = rows.get(&clip.track) {
                paint_clip(timeline, w, clip, row, true, painter, cx);
            }
        }
        // Somebody in another alternative is at another place of another song.
        let here = Some(w.session().editor().alternative());
        for peer in w
            .session()
            .people()
            .into_iter()
            .filter(|p| !p.is_me && p.alternative == here)
        {
            let color = w.colour_of(peer.id).unwrap_or(theme::accent());
            // Both armed tracks can be inside the same closed stack.
            let parents = [peer.recording, peer.also_recording, peer.selected_track]
                .map(|track| track.map(|id| w.session().visible_parent(id, false)));
            for (i, parent) in parents.iter().copied().enumerate() {
                let Some(parent) = parent else { continue };
                if parents[..i].contains(&Some(parent)) {
                    continue;
                }
                let record = i < 2;
                let Some(row) = tracks.iter().position(|t| t.id == parent) else {
                    continue;
                };
                let lane = timeline.lane_bounds(row);
                let x = lanes.left() + px(viewport.x_of(peer.playhead.unwrap_or_default()).max(0.));
                let color = if record { theme::alarm() } else { color };
                painter.vertical_line(x, lane.top(), lane.bottom(), color);
                let label = if record {
                    format!("● {}", peer.name)
                } else {
                    peer.name.clone()
                };
                let guess = 12. + 8. * label.chars().count() as f32;
                let width = painter.tag_width(&label, guess, 8.);
                if let Some(tag) = peer_tag(lane, x, width) {
                    painter.rounded(tag, 3., theme::window());
                    painter.label(
                        label,
                        tag.origin + point(px(4.), px(1.)),
                        tag.intersect(&lanes),
                        color,
                    );
                }
            }
        }
        for preview in w.recording() {
            paint_recording(timeline, w, preview, painter);
        }
        for (row, track) in tracks.iter().enumerate() {
            automation::paint::lanes(timeline, row, track, painter, cx);
        }
        timeline.paint_gains(w, &tracks, painter);
    });
    match timeline.gesture {
        Some(Gesture::Band(band)) => {
            if let Some(area) = timeline.band_bounds(band, &tracks) {
                painter.rect(area.intersect(&lanes), theme::text().opacity(0.16));
            }
        }
        Some(Gesture::Zoom { pressed, now }) => {
            let area = widgets::area_between(pressed, now).intersect(&lanes);
            painter.quads += 1;
            painter.window.paint_quad(widgets::drawn_area(area));
        }
        _ => {}
    }
}

/// Calls `draw` for every grid line that is visible.
fn lines_on_screen(timeline: &Timeline, cx: &Context<Timeline>, draw: impl FnMut(Ticks, Line)) {
    let viewport = &timeline.viewport;
    let bars = timeline.document.read(cx).project().bars();
    let left = viewport.tick_at(0.0) as Ticks;
    let right = viewport
        .tick_at(timeline.areas.lanes.size.width.into())
        .ceil() as Ticks;
    (timeline.grid).lines(bars, viewport.ticks_per_px(), left, right, draw);
}

/// Of a track, or of a region on it. What nobody hears is gray.
pub fn colors(created: usize, colour: Option<u32>, is_silent: bool) -> TrackColors {
    if is_silent {
        return TrackColors {
            body: theme::control(),
            title: theme::control_hover(),
            wave: theme::text_dim(),
        };
    }
    let Some(colour) = colour else {
        return theme::track(created);
    };
    let mut wave: Hsla = gpui::rgb(colour).into();
    let body = Hsla {
        l: 0.25,
        s: wave.s * 0.55,
        ..wave
    };
    let title = Hsla {
        l: 0.37,
        s: wave.s * 0.7,
        ..wave
    };
    wave.l = wave.l.max(0.7);
    TrackColors { body, title, wave }
}

impl Timeline {
    /// Share geometry between the tall track display and its pitch gesture.
    pub(crate) fn pitch_bars(
        &self,
        w: &Workspace,
        c: &Clip,
        row: usize,
        pass: Ticks,
    ) -> Vec<(moss_project_model::PitchNote, Bounds<Pixels>)> {
        let h = self.viewport.track_height();
        if h < 128.
            || c.chosen.is_some()
            || w.project().track(c.track).and_then(|t| t.flex)
                != Some(moss_project_model::FlexMode::Pitch)
        {
            return Vec::new();
        }
        let Some(rec) = w.project().recording(c.source) else {
            return Vec::new();
        };
        let Some(found) = w.session().pitches_for(c.source) else {
            return Vec::new();
        };
        let map = w.project().flex(c.source);
        let lane = self.lane_bounds(row);
        let x = |t| self.areas.lanes.left() + px(self.viewport.x_of(t));
        let edge = |f| x(c.tick_of_frame(rec, map.heard_at(f as f64)) + (pass - c.start) as f64);
        let top = lane.top() + px(clip_title_bottom(h));
        let bottom = lane.bottom() - px(clip_inset(h));
        let area = Bounds::from_corners(
            point(x(pass as f64), top),
            point(x((pass + c.length).min(c.repeats_until) as f64), bottom),
        )
        .intersect(&self.areas.lanes);
        let keys = found.notes.iter().map(|n| n.cents());
        let (Some(lo), Some(hi)) = (keys.clone().min(), keys.max()) else {
            return Vec::new();
        };
        let centre = (lo + hi) / 2;
        let step = (f32::from(bottom - top) / ((hi - lo) as f32 / 100. + 3.)).min(12.);
        found
            .notes
            .into_iter()
            .filter_map(|n| {
                let delta = match self.gesture {
                    Some(Gesture::Region(d)) => d.pitch_offset(c.id, n),
                    _ => 0,
                };
                let y = (top + bottom) / 2. - px((n.cents() + delta - centre) as f32 / 100. * step);
                let (a, b) = (edge(n.from), edge(n.to));
                let rect = Bounds::from_corners(
                    point(a.min(b), y - px(4.)),
                    point(a.max(b) - px(1.), y + px(4.)),
                )
                .intersect(&area);
                (!rect.is_empty()).then_some((n, rect))
            })
            .collect()
    }
}

fn paint_clip(
    t: &Timeline,
    w: &Workspace,
    c: &Clip,
    (row, is_silent): (usize, bool),
    selected: bool,
    p: &mut Painter,
    cx: &App,
) {
    #[cfg(test)]
    super::regions::PAINTED.set(super::regions::PAINTED.get() + 1);
    let lane = t.lane_bounds(row);
    let project = w.project();
    let Some(track) = project.track(c.track) else {
        return;
    };
    let palette = colors(
        track.created,
        c.colour.or(track.colour),
        c.muted || is_silent,
    );
    let recording = project.recording(c.source);
    let peaks = recording.and_then(|r| w.peaks(r.file));
    let flex = track.flex.map(|_| project.flex(c.source));
    let wave = recording
        .zip(peaks.as_deref())
        .map(|(r, peaks)| Waveform::recording(peaks, r, c, flex.as_ref(), p.column_ticks(t)));
    let takes = project.takes_of(c).zip(c.chosen);
    let is_midi = c.kind == TrackKind::Instrument;
    let sections = takes.map(|_| takes::paint::sections(t, w, c, cx));
    let owner = recording
        .map(|r| r.author)
        .or_else(|| project.instrument(c.sound_from)?.owner);
    let stripe = owner
        .filter(|_| project.people().len() > 1)
        .and_then(|id| w.colour_of(id));
    let status = w.sound_mark(c).map_or("", |mark| mark.label());
    let left = t.viewport.tick_at(0.) as Ticks;
    let right = t.viewport.tick_at(lane.size.width.into()).ceil() as Ticks;
    // Jump to the first visible pass. At extreme zoom-out, skip repeats
    // that would draw into the same device pixel.
    let mut pass = (left - c.start).max(0) / c.length;
    let stride = (p.column_ticks(t) / c.length as f64).floor().max(1.) as Ticks;
    loop {
        let start = c.start + pass * c.length;
        if start >= c.repeats_until.min(right) {
            break;
        }
        let end = (start + c.length * stride).min(c.repeats_until);
        let mut colors = palette;
        if pass > 0 {
            colors.body.l += 0.07;
            colors.title.l += 0.07;
        }
        let Some(body) = region(t, lane, start, end, colors, selected, p) else {
            pass += stride;
            continue;
        };
        if is_midi && (takes.is_none() || stride != 1) {
            body.notes_of(project, c, start, p);
        }
        if let Some(sections) = sections.as_ref().filter(|_| stride == 1) {
            takes::paint::comp(t, w, &body, c, sections, start - c.start, p);
            body.fades(c, start, w, &t.preview, p);
        } else if let Some(wave) = wave {
            let gain = gain_of(w.session().region_gain(c));
            body.wave(wave.at_pass(start), start, end, gain, p);
            for (_, bar) in t.pitch_bars(w, c, row, start) {
                p.rounded(bar, 2., theme::window());
                p.rounded(bar.dilate(px(-1.)), 1., theme::selected(colors.wave));
            }
            body.fades(c, start, w, &t.preview, p);
        }
        if let Some(color) = stripe {
            let at = point(body.visible.left(), body.bounds.top());
            p.rect(
                Bounds::new(at, size(body.visible.size.width, px(2.))),
                color,
            );
        }
        if body.visible.size.width > px(MIN_LABEL_WIDTH) || (takes.is_some() && pass == 0) {
            let name = if c.name.is_empty() {
                &track.name
            } else {
                &c.name
            };
            let signs = [
                (Icon::Lock, w.notes_locked_by(c.source).is_some()),
                (Icon::Alias, w.is_alias(c.id)),
                (Icon::Cycle, c.looped != Loop::Off),
            ];
            let signs = signs.into_iter().filter(|(_, is_on)| *is_on);
            let signs = signs.map(|(icon, _)| icon);
            let Some((folder, chosen)) = takes else {
                body.title(signs, format!("{status}{name}"), 0., p);
                pass += stride;
                continue;
            };
            let choice = folder.name_of(chosen.choice);
            let indent = if pass == 0 { SIGN } else { 0. };
            body.title(signs, format!("{status}{name}: {choice}"), indent, p);
            if pass == 0 && body.bounds.top() - px(CLIP_TITLE_HEIGHT) >= t.areas.lanes.top() {
                let top = body.bounds.top() - px(CLIP_TITLE_HEIGHT);
                let title = Bounds::new(
                    point(body.visible.left(), top),
                    size(body.visible.size.width, px(CLIP_TITLE_HEIGHT)),
                );
                takes::paint::title_buttons(t, c, title, body.title, p);
            }
        }
        pass += stride;
    }
    if let (Some((folder, _)), Some(sections)) = (takes, &sections)
        && t.shows_takes(c.id)
    {
        takes::paint::lanes(t, w, c, folder, sections, row, (track, palette), p);
    }
}

/// What can be seen of closed stacks. A block is at least two pixels wide.
fn range_of_blocks(t: &Timeline) -> (Ticks, Ticks) {
    let width = t.areas.lanes.size.width;
    let to = t.viewport.tick_at(width.into()).ceil();
    (t.viewport.tick_at(-2.).floor() as Ticks, to as Ticks)
}

/// The dragged regions that are seen in closed stacks, by the tracks on which they still are.
fn shadows_in_stacks(t: &Timeline, w: &Workspace) -> HashMap<TrackId, Vec<(Ticks, ClipId)>> {
    let (from, to) = range_of_blocks(t);
    let moved = t.preview.iter();
    let moved = moved.filter(|c| c.start < to && c.repeats_until > from);
    let mut shadows = HashMap::<_, Vec<_>>::new();
    for clip in moved.filter_map(|c| w.project().clip(c.id)) {
        let on_track = shadows.entry(clip.track).or_default();
        on_track.push((clip.start, clip.id));
    }
    shadows
}

fn paint_overview(
    t: &Timeline,
    w: &Workspace,
    row: usize,
    main: &moss_project_model::Track,
    shadows: &HashMap<TrackId, Vec<(Ticks, ClipId)>>,
    p: &mut Painter,
) {
    let lane = t.lane_bounds(row);
    let is_silent = |id| w.session().silence(id).is_some();
    let palette = colors(main.created, main.colour, is_silent(main.id));
    // Something in it can be heard although the stack is muted.
    let heard = colors(main.created, main.colour, false).wave;
    let x = |tick: Ticks| lane.left() + px(t.viewport.x_of(tick as f64));
    let bounds = |start, end| {
        Bounds::from_corners(
            point(x(start), lane.top() + px(4.)),
            point(x(end).max(x(start) + px(2.)), lane.bottom() - px(4.)),
        )
    };
    let overview = w.overview(main.id);
    let children = &overview.children;
    let silent: Vec<_> = children.iter().map(|&id| is_silent(id)).collect();
    let project = w.project();
    let (from, to) = range_of_blocks(t);
    let mut shown = Vec::new();
    for id in children {
        let clips = Placed::between(project.placed_on(*id), from, to);
        shown.extend(clips.map(|c| (c.start, c.id)));
        shown.extend(shadows.get(id).into_iter().flatten());
    }
    shown.sort_unstable();
    shown.dedup();
    let mut shown = shown.into_iter().peekable();
    let step = f32::from(lane.size.height - px(16.)) / children.len().max(1) as f32;
    let first = overview.blocks.partition_point(|b| b.end <= from);
    let blocks = overview.blocks[first..].iter().take_while(|b| b.start < to);
    for block in blocks {
        // Those whose shadow is seen, but whose block is not.
        while shown.next_if(|(start, _)| *start < block.start).is_some() {}
        let rect = bounds(block.start, block.end).intersect(&lane);
        if rect.is_empty() {
            continue;
        }
        let selected = block.is_selected;
        p.rounded(
            rect,
            4.,
            if selected {
                palette.title
            } else {
                palette.body
            },
        );
        let in_block = std::iter::from_fn(|| shown.next_if(|(start, _)| *start <= block.end));
        for (_, id) in in_block {
            #[cfg(test)]
            super::regions::OVERVIEW_LOOKS.set(super::regions::OVERVIEW_LOOKS.get() + 1);
            let Some(clip) = w.project().clip(id) else {
                continue;
            };
            let Some(i) = children.iter().position(|&id| id == clip.track) else {
                continue;
            };
            let y = lane.top() + px(8. + step * (i as f32 + 0.5));
            let h = px((step * 0.41).clamp(0.5, 15.));
            let bar = Bounds::from_corners(
                point(x(clip.start) + px(2.), y - h),
                point(x(clip.repeats_until) - px(2.), y + h),
            )
            .intersect(&rect);
            if !bar.is_empty() {
                let ink = if clip.muted || silent[i] {
                    theme::text_dim()
                } else if selected {
                    theme::text()
                } else {
                    heard
                };
                if h < px(4.) || clip.looped != Loop::Off {
                    p.rounded(bar, 2., ink);
                } else {
                    p.rounded(bar, 2., ink.opacity(0.18));
                    let body = Body {
                        visible: bar,
                        bounds: bar,
                        lanes: t.areas.lanes,
                        viewport: &t.viewport,
                        ink,
                        title: ink,
                    };
                    let project = w.project();
                    if clip.kind == TrackKind::Instrument {
                        body.notes_of(project, clip, clip.start, p);
                    } else if let Some(rec) = project.recording(clip.source)
                        && let Some(peaks) = w.peaks(rec.file)
                    {
                        let flex = project
                            .track(clip.track)
                            .and_then(|t| t.flex)
                            .map(|_| project.flex(clip.source));
                        let wave = Waveform::recording(
                            &peaks,
                            rec,
                            clip,
                            flex.as_ref(),
                            p.column_ticks(t),
                        );
                        body.wave(
                            wave.at_pass(clip.start),
                            clip.start,
                            clip.repeats_until,
                            gain_of(w.session().region_gain(clip)),
                            p,
                        );
                    }
                }
            }
            if let Some(moved) = t.preview.get(id) {
                let shadow = bounds(moved.start, moved.repeats_until).intersect(&lane);
                if !shadow.is_empty() {
                    p.rounded(shadow, 3., palette.wave.opacity(0.4));
                }
            }
        }
    }
}

/// Of this pass and of the one before.
pub fn recording_names(w: &Workspace, preview: &RecordingPreview) -> [String; 2] {
    let numbers = match preview.passes.is_empty() {
        true => [take_of_notes(w, preview), None],
        false => takes_of_audio(w, preview),
    };
    numbers.map(|number| match number {
        Some(number) => format!("Take {number}"),
        None => t!("Recording").into(),
    })
}

/// As if the recording stopped now. The model decides this for both, so that no name changes then.
fn takes_of_audio(w: &Workspace, preview: &RecordingPreview) -> [Option<usize>; 2] {
    let overlapping = match preview.new_region {
        true => OverlappingAudio::NewRegion,
        false => OverlappingAudio::TakeFolder,
    };
    let passes = &preview.passes;
    let editor = w.session().editor();
    let numbers = editor.take_numbers(preview.track, passes, overlapping, preview.complete_until);
    let before = preview.previous.and_then(|it| {
        // The pass of now can be just as long.
        let (_, earlier) = passes.split_last()?;
        let index = earlier.iter().rposition(|pass| *pass == (it.start, it.end));
        numbers[index?]
    });
    [numbers.last().copied().flatten(), before]
}

fn take_of_notes(w: &Workspace, preview: &RecordingPreview) -> Option<usize> {
    let under = w.between(preview.track, preview.start, preview.end);
    // Over the repetitions of a loop, notes begin a new region.
    let under = under.filter(|clip| !clip.muted && preview.start < clip.end());
    let before = under.map(|clip| w.project().takes_ever(clip)).max();
    let number = before.unwrap_or(0) + preview.pass as usize + 1;
    (preview.makes_takes && number > 1).then_some(number)
}

fn paint_recording(t: &Timeline, w: &Workspace, preview: &RecordingPreview, p: &mut Painter) {
    let Some(row) = w
        .session()
        .visible_tracks(false)
        .iter()
        .position(|t| t.id == w.session().visible_parent(preview.track, false))
    else {
        return;
    };
    let lane = t.lane_bounds(row);
    let [name, name_before] = recording_names(w, preview);
    // What has just been recorded stays behind it, so one sees that it is kept.
    if let Some((previous, peaks)) = preview.previous.zip(preview.peaks.as_ref()) {
        let (start, end) = (previous.start, previous.end);
        let track = w.project().track(preview.track);
        let (created, colour) = track.map_or((0, None), |t| (t.created, t.colour));
        let is_silent = w.session().silence(preview.track).is_some();
        let palette = colors(created, colour, is_silent);
        if let Some(body) = region(t, lane, start, end, palette, false, p) {
            let frames = previous.first_frame..previous.first_frame + previous.frames;
            let wave = Waveform::preview(
                peaks,
                frames,
                start..end,
                w.project().tempo(),
                p.column_ticks(t),
            );
            body.wave(wave, start, end, 1., p);
            body.title([].into_iter(), name_before, 0., p);
        }
    }
    let palette = colors(0, Some(0xf4574c), false);
    let Some(body) = region(t, lane, preview.start, preview.end, palette, false, p) else {
        return;
    };
    body.notes(preview.notes.iter().map(BarNote::from), 0, p);
    if let Some(peaks) = &preview.peaks {
        let wave = Waveform::preview(
            peaks,
            preview.first_frame..preview.first_frame + preview.frames,
            preview.start..preview.end,
            w.project().tempo(),
            p.column_ticks(t),
        );
        body.wave(wave, preview.start, preview.end, 1., p);
    }
    body.title([Icon::Record].into_iter(), name, 0., p);
}

/// What a region shows of a note.
#[derive(Clone, Copy)]
struct BarNote {
    start: Ticks,
    end: Ticks,
    key: u8,
}

impl From<&Note> for BarNote {
    fn from(note: &Note) -> Self {
        Self {
            start: note.start,
            end: note.end(),
            key: note.key,
        }
    }
}

impl From<&NewNote> for BarNote {
    fn from(note: &NewNote) -> Self {
        Self {
            start: note.start,
            end: note.start + note.length,
            key: note.key,
        }
    }
}

pub struct Body<'a> {
    pub visible: Bounds<Pixels>,
    /// Below the title.
    pub bounds: Bounds<Pixels>,
    pub lanes: Bounds<Pixels>,
    pub viewport: &'a Viewport,
    pub ink: Hsla,
    /// Of the name.
    pub title: Hsla,
}

fn region<'a>(
    t: &'a Timeline,
    lane: Bounds<Pixels>,
    start: Ticks,
    end: Ticks,
    colors: TrackColors,
    selected: bool,
    p: &mut Painter,
) -> Option<Body<'a>> {
    let lanes = t.areas.lanes;
    let x = |tick| lanes.left() + px(t.viewport.x_of(tick as f64));
    let inset = px(clip_inset(lane.size.height.into()));
    let bounds = Bounds::from_corners(
        point(x(start), lane.top() + inset),
        point(
            x(end).max(x(start) + px(p.device_pixel)),
            lane.bottom() - inset,
        ),
    );
    let visible = bounds.intersect(&lanes);
    if visible.size.width <= px(0.) || visible.size.height <= px(0.) {
        return None;
    }
    p.cover_labels(visible);
    // What is drawn keeps its corners out of sight where the region goes on, but
    // stays small enough for the graphics card to be exact. A gap as narrow as
    // possible keeps it apart from the next one.
    let gap = match visible.size.width > px(3.) {
        true => px(p.device_pixel),
        false => px(0.),
    };
    let beyond = px(CLIP_RADIUS * 2.);
    let shown = Bounds::from_corners(
        point(bounds.left().max(lanes.left() - beyond), bounds.top()),
        point(
            (bounds.right() - gap).min(lanes.right() + beyond),
            bounds.bottom(),
        ),
    );
    let title_bottom = (bounds.top() + px(CLIP_TITLE_HEIGHT)).min(bounds.bottom());
    let round = px(CLIP_RADIUS).min(shown.size.width / 2.);
    let (title_color, name) = match selected {
        true => (theme::selected(colors.wave), theme::on(theme::text())),
        false => (theme::under_text(colors.title), theme::text()),
    };
    p.shape(
        Bounds::from_corners(shown.origin, point(shown.right(), title_bottom)),
        Corners {
            top_left: round,
            top_right: round,
            ..Corners::default()
        },
        title_color,
    );
    if title_bottom < shown.bottom() {
        let mut color = colors.body;
        color.l += if selected { 0.08 } else { 0. };
        p.shape(
            Bounds::from_corners(point(shown.left(), title_bottom), shown.bottom_right()),
            Corners {
                bottom_left: round,
                bottom_right: round,
                ..Corners::default()
            },
            color,
        );
    }
    let bounds = Bounds::from_corners(point(bounds.left(), title_bottom), bounds.bottom_right());
    Some(Body {
        visible,
        bounds,
        lanes,
        viewport: &t.viewport,
        ink: colors.wave,
        title: name,
    })
}

// In an overview one column covers many samples. Include both extrema
// per logical pixel, switching to device pixels for close editing.
fn wave_column(view: &Viewport, device_pixel: f32) -> f32 {
    if view.ticks_per_px() >= 12. * TICKS_PER_SHOWN_TICK as f64 {
        1.
    } else {
        device_pixel
    }
}

/// The visible part of a column and whether it exceeds full scale before zoom.
pub fn wave_span(
    body: Bounds<Pixels>,
    visible: Bounds<Pixels>,
    gain: f32,
    zoom: f32,
    minimum: Pixels,
) -> impl Fn((f32, f32)) -> (Pixels, Pixels, bool) {
    let middle = body.center().y;
    let scale = body.size.height * 0.5 * gain * zoom;
    // The peaks are rounded to 16 bits, so they can be half a step too high.
    let full = 1. + 0.5 * gain / 32767.;
    move |(min, max): (f32, f32)| {
        // What is wholly beyond an edge leaves a line there instead of a gap.
        let top = (middle - scale * max)
            .min(body.bottom() - minimum)
            .max(body.top());
        let bottom = (middle - scale * min).min(body.bottom()).max(top + minimum);
        let over = max * gain > full || min * gain < -full;
        (top.max(visible.top()), bottom.min(visible.bottom()), over)
    }
}

/// At the lower edge: the upper one belongs to the person who has recorded it.
pub fn mark_peak(
    marks: &mut Vec<Bounds<Pixels>>,
    body: Bounds<Pixels>,
    left: Pixels,
    right: Pixels,
) {
    if let Some(last) = marks.last_mut()
        && last.right() == left
    {
        last.size.width = right - last.left();
    } else {
        let top = (body.bottom() - px(2.)).max(body.top());
        marks.push(Bounds::from_corners(
            point(left, top),
            point(right, body.bottom()),
        ));
    }
}

#[test]
fn gain_scales_the_waveform_and_zoom_alone_never_marks_a_peak() {
    let body = Bounds::new(point(px(0.), px(0.)), size(px(10.), px(80.)));
    let span = |db, zoom| wave_span(body, body, gain_of(db), zoom, px(1.));
    let peak = (-0.25, 0.25);
    assert_eq!(span(0., 1.)(peak), (px(30.), px(50.), false));
    let louder = span(6.0206, 1.);
    assert_eq!(louder(peak), (px(20.), px(60.), false));
    assert_eq!(louder((-0.5, 0.5)), (px(0.), px(80.), false));
    assert_eq!(louder((-0.75, 0.25)), (px(20.), px(80.), true));
    assert_eq!(louder((-0.25, 0.75)), (px(0.), px(60.), true));
    assert_eq!(span(0., 8.)(peak), (px(0.), px(80.), false));
    // Normalized to full scale: the peak was rounded up to 16 bits, not the sound.
    let rounded = (0.1_f32 * 32767.).ceil() / 32767.;
    assert!(!span(20., 1.)((0., rounded)).2);
    // What is wholly beyond the edge stays there, as in a recording that is clipped.
    assert_eq!(louder((0.6, 0.75)), (px(0.), px(1.), true));
    assert_eq!(louder((-0.75, -0.6)), (px(79.), px(80.), true));
    // What is only scrolled out of view is not drawn at the edge of the view.
    let lower = Bounds::new(point(px(0.), px(40.)), size(px(10.), px(40.)));
    let (top, bottom, _) = wave_span(body, lower, 1., 1., px(1.))((0.25, 0.5));
    assert!(bottom <= top);
}

#[gpui::test]
fn silence_is_a_line_on_every_display_wherever_it_lies(cx: &mut gpui::TestAppContext) {
    use gpui::{IntoElement, Styled, VisualContext};

    struct Silence(moss_media_files::Peaks);
    impl gpui::Render for Silence {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let view = cx.entity();
            let paint = move |place: Bounds<Pixels>, (), window: &mut Window, cx: &mut App| {
                let mut viewport = Viewport::default();
                let extent = crate::timeline::viewport::Extent {
                    width: 100.,
                    height: 100.,
                    end: 100 * TICKS_PER_SHOWN_TICK,
                    tracks: 1,
                    between: 0.,
                };
                viewport.zoom_at(0., 1e9, extent);
                let mut painter = Painter {
                    device_pixel: 1.0 / window.scale_factor(),
                    window,
                    quads: 0,
                    labels: Vec::new(),
                    first_label: 0,
                };
                for i in 0..2_000 {
                    // One column, whose middle is on a pixel or just between two.
                    let pixel = painter.device_pixel;
                    let origin = place.origin + point(px(0.), px(i as f32 / 2. * pixel));
                    let bounds = Bounds::new(origin, size(px(pixel), px(60.)));
                    let body = Body {
                        visible: bounds,
                        bounds,
                        lanes: bounds,
                        viewport: &viewport,
                        ink: gpui::white(),
                        title: gpui::white(),
                    };
                    let wave = Waveform::Even {
                        peaks: &view.read(cx).0,
                        level: 0,
                        ticks_per_column: viewport.ticks_per_px(),
                        offset: 0.,
                        scale: 1.,
                    };
                    body.wave(wave, 0, extent.end, 1., &mut painter);
                }
            };
            gpui::canvas(|_, _, _| (), paint).w(px(100.)).h(px(1_060.))
        }
    }
    let mut peaks = moss_media_files::Peaks::new();
    peaks.append(&[0.; 2 * 48_000]).unwrap();
    let (_, cx) = cx.add_window_view(|_, _| Silence(peaks));
    cx.simulate_resize(size(px(100.), px(1_060.)));
    for scale in [1., 1.25, 1.5, 1.75, 2.] {
        let window = cx.window_handle();
        cx.simulate_window_scale_factor_change(window, scale);
        cx.run_until_parked();
        let quads = cx.update(|window, _| window.painted_quads());
        let there = quads.iter().filter(|quad| quad.bounds.size.height.0 == 1.);
        assert_eq!(there.count(), 2_000, "at {scale}");
    }
}

impl Body<'_> {
    /// The `signs` come before the name, and before them is room for `indent`.
    fn title(&self, signs: impl Iterator<Item = Icon>, name: String, indent: f32, p: &mut Painter) {
        let top = self.bounds.top() - px(CLIP_TITLE_HEIGHT);
        if top < self.lanes.top() || self.visible.size.width <= px(MIN_LABEL_WIDTH) {
            return;
        }
        let mut left = self.visible.left() + px(6. + indent);
        for icon in signs {
            let center = point(left + px(5.), top + px(CLIP_TITLE_HEIGHT / 2.));
            p.icon(icon, center, 11., self.visible, self.title);
            left += px(SIGN);
        }
        p.label(name, point(left, top + px(1.)), self.visible, self.title);
    }

    /// The notes of a region, or of a pass of its loop, that begins at `start`.
    pub fn notes_of(&self, project: &Project, clip: &Clip, start: Ticks, p: &mut Painter) {
        let notes = project.notes(clip.source);
        let notes = notes.iter().map(BarNote::from);
        self.notes(notes, start - clip.source_start, p);
    }

    fn notes(&self, notes: impl Iterator<Item = BarNote> + Clone, offset: Ticks, p: &mut Painter) {
        let keys = notes.clone().map(|n| n.key);
        let (Some(low), Some(high)) = (keys.clone().min(), keys.max()) else {
            return;
        };
        let body = self.bounds;
        let row = (body.size.height - px(4.)) / f32::from(high - low + 1);
        let height = row.clamp(px(1.5), px(4.));
        let x = |tick| self.lanes.left() + px(self.viewport.x_of((tick + offset) as f64));
        let last = p.window.pixel_snap(body.right()) - px(p.device_pixel);
        for note in notes {
            let left = x(note.start);
            let right = x(note.end).max(left + px(p.device_pixel));
            let y = body.top() + px(2.) + row * (f32::from(high - note.key) + 0.5);
            let rect =
                Bounds::from_corners(point(left, y - height / 2.), point(right, y + height / 2.))
                    .intersect(&body)
                    .intersect(&self.lanes);
            if rect.size.width > px(0.) && rect.size.height > px(0.) {
                // The end of the region can leave less than a pixel of a note.
                let start = point(rect.left().min(last), rect.top());
                let rect = Bounds::from_corners(start, rect.bottom_right());
                let rect = editor_paint::at_least_a_pixel(p.window, rect);
                p.rounded(rect, 1., self.ink);
            }
        }
    }

    // Columns are aligned in project time so scrolling never changes which
    // samples land in the same column.
    pub fn wave(&self, wave: Waveform, start: Ticks, end: Ticks, gain: f32, p: &mut Painter) {
        // The last pass of a loop can stop in the middle of a comp section.
        let visible = self.bounds.intersect(&self.visible);
        if visible.size.height <= px(0.) {
            return;
        }
        let pixel = wave_column(self.viewport, p.device_pixel);
        let per_column = self.viewport.ticks_per_px() * f64::from(pixel);
        let first_on_screen = (self.viewport.tick_at(0.) / per_column).round() as i64;
        let on_screen = (f32::from(self.lanes.size.width) / pixel) as i64;
        let first = ((start as f64 / per_column).floor() as i64).max(first_on_screen);
        let last = ((end as f64 / per_column).ceil() as i64).min(first_on_screen + on_screen);
        let left = p.window.pixel_snap(self.lanes.left());
        let span = wave_span(self.bounds, visible, gain, 1., px(pixel));
        let x = |column| left + px((column - first_on_screen) as f32 * pixel);
        let mut run: Option<Bounds<Pixels>> = None;
        // A run can span both marked and unmarked columns. Draw the marks last.
        let mut marks = Vec::new();
        for column in first..last {
            let from = column as f64 * per_column - start as f64;
            let to = (from + per_column).min((end - start) as f64);
            let (mut top, mut bottom, over) = span(wave.column(from.max(0.)..to));
            // The line of silence is as thin as a pixel, and between two it could be lost.
            if bottom == top + px(pixel) {
                top = p.window.pixel_snap(top);
                bottom = top + px(pixel);
            }
            // The columns stay where they are while a region is trimmed, so the
            // first and the last can lie partly outside of it.
            let right = (x(column) + px(pixel)).min(visible.right());
            let x = x(column).max(visible.left());
            if over && right > x {
                mark_peak(&mut marks, self.bounds, x, right);
            }
            if bottom > top && right > x {
                // Near the finest level many adjacent columns have exactly
                // the same samples. Submit just one rectangle for the run.
                if let Some(previous) = &mut run
                    && previous.top() == top
                    && previous.bottom() == bottom
                    && previous.right() == x
                {
                    previous.size.width = right - previous.left();
                    continue;
                }
                let rect = Bounds::from_corners(point(x, top), point(right, bottom));
                if let Some(previous) = run.replace(rect) {
                    p.rect(previous, self.ink);
                }
            }
        }
        if let Some(rect) = run {
            p.rect(rect, self.ink);
        }
        for mark in marks {
            p.rect(mark, theme::alarm());
        }
    }

    fn fades(&self, c: &Clip, start: Ticks, w: &Workspace, preview: &Preview, p: &mut Painter) {
        let b = self.bounds;
        let tempo = w.project().tempo();
        let visible = b.intersect(&self.lanes);
        for incoming in [true, false] {
            let Some(fade) = w.region_fade(c, start, incoming, preview) else {
                continue;
            };
            let (edge, dir) = if incoming {
                (b.left(), 1.)
            } else {
                (b.right(), -1.)
            };
            let at = fade.edge;
            let duration = fade.frames;
            let frames = duration * fade.extent();
            let width = px(
                (tempo.after_frames(at, frames * dir).abs() / self.viewport.ticks_per_px()) as f32
            )
            .min(b.size.width);
            let far = edge + width * dir as f32;
            let mut x = edge.min(far).max(visible.left());
            let right = edge.max(far).min(visible.right());
            let mut last = [None; 2];
            while x <= right {
                let tick = at as f64 + f32::from(x - edge) as f64 * self.viewport.ticks_per_px();
                let elapsed = (tempo.frames_at(tick) - tempo.frames_at(at as f64)) / duration;
                for (i, prior) in last.iter_mut().enumerate() {
                    if !fade.is_crossfade() && i > 0 {
                        break;
                    }
                    let gain = fade.gain(elapsed, i == 0);
                    let y = b.bottom() - b.size.height * gain;
                    let old = prior.replace(y).unwrap_or(y);
                    p.rect(
                        Bounds::new(
                            point(x, y.min(old)),
                            size(px(1.5), (y - old).abs() + px(1.5)),
                        ),
                        theme::text(),
                    );
                }
                x += px(1.);
            }
        }
    }
}

fn paint_ruler(timeline: &Timeline, painter: &mut Painter, cx: &Context<Timeline>) {
    let viewport = &timeline.viewport;
    let seek_area = timeline.areas.seek;
    let x_of = |tick: Ticks| seek_area.left() + px(viewport.x_of(tick as f64));
    for (strip, area, color) in [
        (Strip::Cycle, timeline.areas.cycle, theme::cycle()),
        (Strip::Punch, timeline.areas.punch, theme::alarm()),
    ] {
        if area.size.height == px(0.) {
            continue;
        }
        painter.rect(area, theme::bar());
        let shown = match timeline.gesture {
            Some(Gesture::Range(drag)) if drag.strip == strip => drag.shown,
            _ => timeline.locators(strip),
        };
        let far = px(20.0);
        let range = Bounds::from_corners(
            point(
                x_of(shown.start).max(area.left() - far),
                area.top() + px(2.0),
            ),
            point(
                x_of(shown.end).min(area.right() + far),
                area.bottom() - px(2.0),
            ),
        );
        if range.intersects(&area) {
            let range = editor_paint::at_least_a_pixel(painter.window, range);
            let color = if shown.is_on { color } else { theme::control() };
            painter.clipped(area, |painter| painter.rounded(range, 4.0, color));
        }
    }
    painter.rect(seek_area, theme::bar());
    let bars = timeline.document.read(cx).project().bars();
    lines_on_screen(timeline, cx, |tick, line| {
        let x = x_of(tick);
        let height = match line {
            Line::Bar(_) => seek_area.size.height,
            Line::Group => px(10.0),
            Line::Beat => px(6.0),
            Line::Division => px(3.0),
        };
        if x >= seek_area.left() {
            let top = seek_area.bottom() - height;
            painter.vertical_line(x, top, seek_area.bottom(), theme::text_dim().opacity(0.4));
        }
        if let Line::Bar(index) = line {
            let signature = bars.get(index).signature;
            let every = bars_between(signature, BAR_NUMBER_SPACING, viewport.ticks_per_px());
            if index % every == 0 {
                painter.label(
                    (index + 1).to_string(),
                    point(x + px(4.0), seek_area.top() + px(2.0)),
                    seek_area,
                    theme::text_dim(),
                );
            }
        }
    });
    painter.horizontal_line(
        seek_area.bottom() - px(painter.device_pixel),
        seek_area.left(),
        seek_area.right(),
        theme::border(),
    );
}

fn paint_headers(timeline: &Timeline, painter: &mut Painter, cx: &Context<Timeline>) {
    let headers = timeline.areas.headers;
    let corner = Bounds::from_corners(
        point(headers.left(), timeline.areas.cycle.top()),
        headers.bottom_right(),
    );
    painter.rect(corner, theme::panel());
    let y = timeline.areas.seek.bottom() - px(painter.device_pixel);
    painter.horizontal_line(y, headers.left(), headers.right(), theme::border());
    global_tracks::paint::headers(timeline, painter, cx);
    track_header::tools(timeline, painter);
    let session = timeline.document.read(cx).session();
    let rows = session.visible_tracks(false);
    // Closed stacks count their tracks, so a number means the same to everybody.
    let mut all = session.project().tracks_in_order().into_iter().zip(1..);
    let mut bars = HashMap::new();
    painter.clipped(headers, |painter| {
        for (i, track) in rows.iter().enumerate() {
            let number = all.find(|(t, _)| t.id == track.id).map_or(i + 1, |t| t.1);
            track_header::paint_header(timeline, i, number, track, &mut bars, painter, cx);
        }
    });
    track_header::insertion(timeline, painter, cx);
    painter.vertical_line(
        corner.right() - px(painter.device_pixel),
        corner.top(),
        corner.bottom(),
        theme::border(),
    );
}

fn paint_files(
    t: &Timeline,
    p: &mut Painter,
    cx: &Context<Timeline>,
) -> Option<(Point<Pixels>, String)> {
    use super::files::Data;
    let drag = t.files.as_ref()?;
    let plan = t.file_preview(p.window.modifiers(), cx)?;
    let lanes = t.areas.lanes;
    let headers = t.areas.headers;
    // New rows can be below the window. Then they stand at its lower edge.
    let hidden = (t.lane_bounds(plan.first_new).bottom() - lanes.bottom()).max(px(0.));
    let lane_bounds = |row| {
        let mut lane = t.lane_bounds(row);
        if row >= plan.first_new {
            lane.origin.y -= hidden;
        }
        lane
    };
    let mut header = |row, label: String| {
        let lane = lane_bounds(row);
        let area = Bounds::new(
            point(headers.left(), lane.top()),
            size(headers.size.width, lane.size.height),
        )
        .intersect(&headers);
        if area.size.height > px(0.) {
            p.cover_labels(area);
            p.rect(area, theme::window());
            p.rounded(area, 5., theme::accent().opacity(0.75));
            p.label(
                label,
                point(area.left() + px(12.), area.center().y - px(8.)),
                area,
                theme::text(),
            );
        }
    };
    if let Some((row, text)) = plan.header {
        // All of them land on one new track.
        let mut files = (drag.files.iter()).filter(|f| !matches!(f.data, Data::Invalid));
        let count = files.clone().count();
        header(
            row,
            match files.next() {
                Some(file) if row == plan.first_new && count == 1 => {
                    format!("{text}  ·  {}", file.name)
                }
                _ if count > 1 => t!(
                    count,
                    "{action}  ·  {n} sample" | "{action}  ·  {n} samples",
                    action = text
                ),
                _ => text.into(),
            },
        );
    }
    for r in &plan.regions {
        if r.row >= plan.first_new {
            header(r.row, format!("+  {}", r.file.name));
        }
    }
    for r in &plan.regions {
        let lane = lane_bounds(r.row);
        if r.row >= plan.first_new && lane.bottom() > lanes.top() && lane.top() < lanes.bottom() {
            let area = lane.intersect(&lanes);
            p.cover_labels(area);
            p.rect(area, theme::window());
            p.rect(area, theme::accent_soft());
        }
        let mut palette = colors(
            0,
            Some(if r.notes.is_empty() {
                0x419aff
            } else {
                0x62c889
            }),
            false,
        );
        palette.body = palette.body.opacity(0.65);
        palette.title = palette.title.opacity(0.8);
        let end = r
            .end
            .unwrap_or_else(|| r.start + (t.viewport.ticks_per_px() * 72.) as Ticks);
        if let Some(body) = region(t, lane, r.start, end, palette, false, p) {
            if r.end.is_some()
                && let Data::Audio(_, Some(peaks)) = &r.file.data
            {
                let wave = Waveform::preview(
                    peaks,
                    r.file.first..peaks.frames() as u64,
                    r.start..end,
                    &plan.tempo,
                    p.column_ticks(t),
                );
                body.wave(wave, r.start, end, 1., p);
            }
            body.notes(r.notes.iter().map(BarNote::from), r.start, p);
            body.title([].into_iter(), r.file.name.clone(), 0., p);
        }
    }
    let mut last = None;
    for r in &plan.regions {
        if last != Some(r.start) {
            let x = lanes.left() + px(t.viewport.x_of(r.start as f64));
            if x >= lanes.left() && x < lanes.right() {
                p.vertical_line(x, lanes.top(), lanes.bottom(), theme::accent());
            }
            last = Some(r.start);
        }
    }
    if let Some(error) = plan.error {
        return Some((drag.position, error));
    }
    let r = plan.regions.first()?;
    Some((drag.position, r.tag(&plan.bars, t.grid.division_length())))
}

fn paint_tag(t: &Timeline, p: &mut Painter, cx: &Context<Timeline>) {
    let w = t.document.read(cx);
    let project = w.project();
    let (at, text, guess) = if let Some(Gesture::Region(d)) = t.gesture
        && let Some(c) = t.preview.get(d.target())
    {
        let position = Position::of(c.start, project.bars(), t.grid.division_length());
        let length = (c.repeats_until - c.start) / TICKS_PER_SHOWN_TICK;
        let label = if d.is_loop() {
            let passes = (c.repeats_until - c.start) as f64 / c.length as f64;
            // As many digits as it needs: 4, or 3.5.
            format!("{} × {}", d.label(), (passes * 100.).round() / 100.)
        } else {
            d.label().to_owned()
        };
        (
            d.now,
            t!(
                "{action}   Position  {position}     Length  {length} ticks",
                action = label,
                position,
                length
            ),
            if d.is_loop() { 344. } else { 308. },
        )
    } else if let Some((at, text)) = paint_files(t, p, cx)
        .or_else(|| t.tempo_tag(cx))
        .or_else(|| t.box_tag(cx))
        .or_else(|| t.chord_tag(cx))
    {
        let guess = 20.0 + 6.4 * text.chars().count() as f32;
        (at, text, guess)
    } else if t.gesture.is_none()
        && t.files.is_none()
        && let Some((id, at)) = t.hover
        && let Some(c) = project.clip(id)
        && let Some(hint) = w.sound_hint(c)
    {
        let guess = match hint.chars().count() {
            ..70 => 400.,
            length => 6. * length as f32,
        };
        (at, hint, guess)
    } else {
        return;
    };
    let area = Bounds::from_corners(t.areas.headers.origin, t.areas.lanes.bottom_right());
    let width = p.tag_width(&text, guess, 14.).min(area.size.width);
    let x = (at.x + px(12.)).min(area.right() - width).max(area.left());
    let y = (at.y + px(14.))
        .min(area.bottom() - px(26.))
        .max(area.top());
    let tag = Bounds::new(point(x, y), size(width, px(25.)));
    p.cover_labels(tag);
    p.rounded(tag, 6., theme::raised());
    p.label(text, tag.origin + point(px(7.), px(5.)), tag, theme::text());
}

fn paint_playhead(timeline: &Timeline, playhead: f64, window: &mut Window) -> usize {
    let (seek_area, lanes) = (timeline.areas.seek, timeline.areas.lanes);
    let x = window.pixel_snap(lanes.left() + px(timeline.viewport.x_of(playhead)));
    if x < lanes.left() || x >= lanes.right() {
        return 0;
    }
    let line = Bounds::from_corners(
        point(x, seek_area.top()),
        point(x + px(1.0), lanes.bottom()),
    );
    window.paint_quad(fill(line, theme::playhead()));
    paint_playhead_handle(point(x, seek_area.bottom()), window);
    2
}

/// A drop that hangs in a ruler, with its lowest point at `at`.
pub fn paint_playhead_handle(at: Point<Pixels>, window: &mut Window) {
    let head = Bounds::new(at - point(px(4.0), px(10.0)), size(px(9.0), px(10.0)));
    let corners = Corners {
        top_left: px(3.0),
        top_right: px(3.0),
        bottom_left: px(4.5),
        bottom_right: px(4.5),
    };
    window.paint_quad(fill(head, theme::playhead()).corner_radii(corners));
}

fn paint_label(label: Label, window: &mut Window, cx: &mut App) {
    let mask = ContentMask { bounds: label.clip };
    let text = match label.content {
        Content::Text(text) => text,
        Content::Icon(icon, width) => {
            let bounds = Bounds::new(label.origin, size(px(width), px(width)));
            if bounds.intersects(&label.clip) {
                let data = Some(icon.svg().as_bytes());
                let still = TransformationMatrix::unit();
                window.with_content_mask(Some(mask), |window| {
                    // Fails only if the icon is not valid, which a test makes sure of.
                    window
                        .paint_svg(bounds, icon.path().into(), data, still, label.color, cx)
                        .ok();
                });
            }
            return;
        }
    };
    let run = TextRun {
        len: text.len(),
        font: widgets::font(),
        color: label.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let width = label.clip.right() - label.origin.x;
    if width <= px(0.) || label.clip.size.height <= px(0.) {
        return;
    }
    let system = window.text_system();
    let runs = [run];
    let mut line = system.shape_line(text, px(11.), &runs, None);
    if line.width > width && width > px(20.) {
        let mut wrapper = system.line_wrapper(runs[0].font.clone(), px(11.));
        let (short, runs) = wrapper.truncate_line(
            line.text,
            width - px(3.),
            "…",
            &runs,
            gpui::TruncateFrom::End,
        );
        line = system.shape_line(short, px(11.), &runs, None);
    }
    window.with_content_mask(Some(mask), |window| {
        // Fails only if a glyph cannot be rasterised; the label is then missing.
        line.paint(
            label.origin,
            px(LABEL_HEIGHT),
            TextAlign::Left,
            None,
            window,
            cx,
        )
        .ok();
    });
}
