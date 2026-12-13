//! Draws the timeline.
//!
//! Waveforms are one opaque quad per device-pixel column. GPUI batches quads
//! into a single instanced draw call, and on this machine that measured about
//! four times cheaper than one path per clip. Only visible columns are
//! emitted, so the number of quads follows the window width. On top of that,
//! every frame looks at each clip once, and at each note of a visible clip.

use std::panic::Location;
use std::time::Instant;

use gpui::{
    App, Bounds, ContentMask, Context, CursorStyle, DispatchPhase, Element, ElementId, Entity,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, Point, ScrollEvent,
    SharedString, Style, TextAlign, TextRun, Window, fill, font, point, px, relative, size,
};
use moss_model::{Clip, Note, Project, Ticks, TrackKind};

use crate::grid::{Line, bars_between};
use crate::peaks::PeakPyramid;
use crate::ruler::marker_width;
use crate::theme::{self, TrackColors};
use crate::timeline::{Gesture, HEADER_WIDTH, Timeline};
use crate::viewport::Viewport;

const CLIP_TITLE_HEIGHT: f32 = 15.0;
/// Narrower clips get no name.
const MIN_LABEL_WIDTH: f32 = 34.0;
/// Bar numbers are at least this far apart.
const BAR_NUMBER_SPACING: f64 = 56.0;
const LABEL_HEIGHT: f32 = 14.0;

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
            let playhead = timeline.rack.engine(|engine| engine.playhead());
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
            match timeline.gesture {
                Some(Gesture::Clip(_) | Gesture::Signature(_)) => {
                    window.set_window_cursor_style(CursorStyle::ClosedHand);
                }
                Some(Gesture::Cycle(drag)) => window.set_window_cursor_style(drag.cursor()),
                Some(Gesture::Playhead { .. }) => {}
                None => {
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
                timeline.update(cx, |timeline, cx| timeline.pressed(event, cx));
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
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                timeline.update(cx, |timeline, cx| timeline.released(cx));
            }
        });
    }
}

/// Text to draw once all quads are down: shaping needs `&mut App`, which is
/// not available while the project is being read.
struct Label {
    text: SharedString,
    origin: Point<Pixels>,
    clip: Bounds<Pixels>,
    color: Hsla,
}

/// Counts what it draws, for the frame statistics.
struct Painter<'a> {
    window: &'a mut Window,
    /// Size of a device pixel in logical pixels.
    device_pixel: f32,
    quads: usize,
    labels: Vec<Label>,
}

impl Painter<'_> {
    fn rect(&mut self, bounds: Bounds<Pixels>, color: Hsla) {
        self.quads += 1;
        self.window.paint_quad(fill(bounds, color));
    }

    /// A line exactly one device pixel wide.
    fn vertical_line(&mut self, x: Pixels, top: Pixels, bottom: Pixels, color: Hsla) {
        let x = self.window.pixel_snap(x);
        let width = px(self.device_pixel);
        self.rect(
            Bounds::from_corners(point(x, top), point(x + width, bottom)),
            color,
        );
    }

    fn horizontal_line(&mut self, y: Pixels, left: Pixels, right: Pixels, color: Hsla) {
        let y = self.window.pixel_snap(y);
        let height = px(self.device_pixel);
        self.rect(
            Bounds::from_corners(point(left, y), point(right, y + height)),
            color,
        );
    }

    /// Cuts the collected labels where `bounds`, which was drawn after them,
    /// covers them.
    fn cover_labels(&mut self, bounds: Bounds<Pixels>) {
        for label in &mut self.labels {
            let clip = &mut label.clip;
            if !clip.intersects(&bounds) {
                continue;
            }
            *clip = if clip.left() < bounds.left() {
                Bounds::from_corners(clip.origin, point(bounds.left(), clip.bottom()))
            } else {
                let left = bounds.right().min(clip.right());
                Bounds::from_corners(point(left, clip.top()), clip.bottom_right())
            };
        }
    }

    fn label(
        &mut self,
        text: impl Into<SharedString>,
        origin: Point<Pixels>,
        clip: Bounds<Pixels>,
        color: Hsla,
    ) {
        self.labels.push(Label {
            text: text.into(),
            origin,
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
    let mut painter = Painter {
        device_pixel: 1.0 / window.scale_factor(),
        window,
        quads: 0,
        labels: Vec::new(),
    };
    paint_lanes(timeline, &mut painter, cx);
    paint_ruler(timeline, &mut painter, cx);
    paint_signatures(timeline, &mut painter, cx);
    paint_headers(timeline, &mut painter, cx);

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

fn paint_lanes(timeline: &Timeline, painter: &mut Painter, cx: &Context<Timeline>) {
    let project = timeline.document.read(cx).project();
    let viewport = &timeline.viewport;
    let lanes = timeline.areas.lanes;
    let tracks = project.tracks_in_order();

    painter.rect(lanes, theme::window());
    for (index, _) in tracks.iter().enumerate() {
        let lane = lane_bounds(index, viewport, lanes);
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
            Line::Beat => theme::grid_beat(),
            Line::Division => theme::grid_beat().opacity(0.55),
        };
        let x = lanes.left() + px(viewport.x_of(tick as f64));
        if x >= lanes.left() {
            painter.vertical_line(x, lanes.top(), lanes.bottom(), color);
        }
    });

    let row_of = |clip: &Clip| tracks.iter().position(|t| t.id == clip.track);
    let drag = match timeline.gesture {
        Some(Gesture::Clip(drag)) => Some(drag),
        _ => None,
    };
    let dragged = drag.map(|drag| drag.clip);
    for clip in project.clips().filter(|clip| Some(clip.id) != dragged) {
        if let Some(row) = row_of(clip) {
            let selected = timeline.selected == Some(clip.id);
            paint_clip(timeline, project, clip, row, selected, painter);
        }
    }
    // The dragged clip is drawn last, on top, where it would land.
    if let Some(drag) = drag
        && let Some(clip) = project.clip(drag.clip)
    {
        let mut moved = clip.clone();
        (moved.track, moved.start) = (drag.track, drag.start);
        if let Some(row) = row_of(&moved) {
            paint_clip(timeline, project, &moved, row, true, painter);
        }
    }

    for index in 1..=tracks.len() {
        let y = lanes.top() + px(viewport.y_of_track(index));
        if y > lanes.top() && y < lanes.bottom() {
            painter.horizontal_line(y, lanes.left(), lanes.right(), theme::border());
        }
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

fn lane_bounds(row: usize, viewport: &Viewport, lanes: Bounds<Pixels>) -> Bounds<Pixels> {
    let top = lanes.top() + px(viewport.y_of_track(row));
    Bounds::new(
        point(lanes.left(), top),
        size(lanes.size.width, px(viewport.track_height())),
    )
}

fn paint_clip(
    timeline: &Timeline,
    project: &Project,
    clip: &Clip,
    row: usize,
    selected: bool,
    painter: &mut Painter,
) {
    let (viewport, lanes) = (&timeline.viewport, timeline.areas.lanes);
    let lane = lane_bounds(row, viewport, lanes);
    let bounds = Bounds::from_corners(
        point(
            lanes.left() + px(viewport.x_of(clip.start as f64)),
            lane.top() + px(3.0),
        ),
        point(
            lanes.left() + px(viewport.x_of(clip.end() as f64)),
            lane.bottom() - px(3.0),
        ),
    );
    let visible = bounds.intersect(&lanes);
    if visible.size.width <= px(0.0) || visible.size.height <= px(0.0) {
        return;
    }

    let colors = theme::track(row);
    let title_bottom = bounds.top() + px(CLIP_TITLE_HEIGHT);
    let title = Bounds::from_corners(bounds.origin, point(bounds.right(), title_bottom));
    let body = Bounds::from_corners(point(bounds.left(), title_bottom), bounds.bottom_right());
    painter.cover_labels(visible);
    painter.rect(visible, colors.body);
    let title_color = if selected {
        theme::accent()
    } else {
        colors.title
    };
    painter.rect(title.intersect(&lanes), title_color);

    match clip.kind {
        TrackKind::Audio => {
            if let Some(peaks) = timeline.peaks.get(&clip.id) {
                paint_waveform(peaks, clip, body, viewport, lanes, colors, painter);
            }
        }
        TrackKind::Instrument => {
            paint_notes(
                &project.notes(clip.source),
                clip,
                body,
                viewport,
                lanes,
                colors,
                painter,
            );
        }
    }

    // A gap on the right keeps neighbouring clips apart.
    painter.vertical_line(
        bounds.right().min(lanes.right()) - px(painter.device_pixel),
        visible.top(),
        visible.bottom(),
        theme::window(),
    );
    if visible.size.width > px(MIN_LABEL_WIDTH) {
        let left = visible.left() + px(4.0);
        let name = match clip.kind {
            TrackKind::Instrument => "MIDI",
            TrackKind::Audio => "Audio",
        };
        painter.label(
            format!("{name} {}", clip.id.raw() & 0xfff),
            point(left, bounds.top() + px(1.0)),
            title.intersect(&lanes),
            theme::text(),
        );
    }
}

/// One quad per device pixel.
///
/// Columns sit at whole multiples of the column width in *project* time. While
/// scrolling, a column then always covers the same samples and only moves, so
/// the waveform does not shimmer.
fn paint_waveform(
    peaks: &PeakPyramid,
    clip: &Clip,
    body: Bounds<Pixels>,
    viewport: &Viewport,
    lanes: Bounds<Pixels>,
    colors: TrackColors,
    painter: &mut Painter,
) {
    let body_visible = body.intersect(&lanes);
    if body_visible.size.height <= px(0.0) {
        return;
    }
    let device_pixel = painter.device_pixel;
    let per_column = viewport.ticks_per_px() * f64::from(device_pixel);
    let level = peaks.at_zoom(per_column);

    let first_on_screen = (viewport.tick_at(0.0) / per_column).round() as i64;
    let on_screen = (f32::from(lanes.size.width) / device_pixel) as i64;
    let first = ((clip.start as f64 / per_column).ceil() as i64).max(first_on_screen);
    let last = ((clip.end() as f64 / per_column).floor() as i64).min(first_on_screen + on_screen);

    let left = painter.window.pixel_snap(lanes.left());
    let middle = body.center().y;
    let scale = body.size.height * 0.5 / 127.0;
    for column in first..last {
        let from = column as f64 * per_column - clip.start as f64;
        let peak = level.over(from, from + per_column);
        let top = middle - scale * f32::from(peak.max);
        // At least one device pixel, or silence would vanish.
        let bottom = (middle - scale * f32::from(peak.min)).max(top + px(device_pixel));
        let top = top.max(body_visible.top());
        let bottom = bottom.min(body_visible.bottom());
        if bottom > top {
            let x = left + px((column - first_on_screen) as f32 * device_pixel);
            painter.rect(
                Bounds::from_corners(point(x, top), point(x + px(device_pixel), bottom)),
                colors.wave,
            );
        }
    }
}

fn paint_notes(
    notes: &[Note],
    clip: &Clip,
    body: Bounds<Pixels>,
    viewport: &Viewport,
    lanes: Bounds<Pixels>,
    colors: TrackColors,
    painter: &mut Painter,
) {
    let keys = notes.iter().map(|note| note.key);
    let (Some(lowest), Some(highest)) = (keys.clone().min(), keys.max()) else {
        return;
    };
    let rows = f32::from(highest - lowest + 1);
    let row_height = (body.size.height - px(6.0)) / rows;
    for note in notes {
        // What lies outside the clip is not played.
        let start = note.start.max(clip.source_start);
        let end = note.end().min(clip.source_end);
        if start >= end {
            continue;
        }
        let x_of = |tick| px(viewport.x_of(clip.to_timeline(tick) as f64));
        let left = lanes.left() + x_of(start);
        let right = lanes.left() + x_of(end);
        let top = body.top() + px(3.0) + row_height * f32::from(highest - note.key);
        let bounds = Bounds::from_corners(
            point(left, top),
            point(
                right.max(left + px(painter.device_pixel)),
                top + row_height.max(px(1.5)),
            ),
        )
        .intersect(&lanes);
        if bounds.size.width > px(0.0) && bounds.size.height > px(0.0) {
            painter.rect(bounds, colors.wave);
        }
    }
}

fn paint_ruler(timeline: &Timeline, painter: &mut Painter, cx: &Context<Timeline>) {
    let viewport = &timeline.viewport;
    let (cycle_area, seek_area) = (timeline.areas.cycle, timeline.areas.seek);
    painter.rect(cycle_area, theme::lane());
    painter.rect(seek_area, theme::panel());

    let cycle = match timeline.gesture {
        Some(Gesture::Cycle(drag)) => drag.shown,
        _ => timeline.cycle,
    };
    let x_of = |tick: Ticks| cycle_area.left() + px(viewport.x_of(tick as f64));
    let range = Bounds::from_corners(
        point(x_of(cycle.start), cycle_area.top() + px(1.0)),
        point(x_of(cycle.end), cycle_area.bottom() - px(1.0)),
    )
    .intersect(&cycle_area);
    if range.size.width > px(0.0) {
        painter.rect(
            range,
            if cycle.is_on {
                theme::cycle()
            } else {
                theme::control_hover()
            },
        );
    }

    let bars = timeline.document.read(cx).project().bars();
    lines_on_screen(timeline, cx, |tick, line| {
        let x = x_of(tick);
        let height = match line {
            Line::Bar(_) => seek_area.size.height,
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
    for area in [cycle_area, seek_area] {
        painter.horizontal_line(
            area.bottom() - px(painter.device_pixel),
            area.left(),
            area.right(),
            theme::border(),
        );
    }
}

fn paint_signatures(timeline: &Timeline, painter: &mut Painter, cx: &Context<Timeline>) {
    let area = timeline.areas.globals;
    if area.size.height <= px(0.0) {
        return;
    }
    painter.rect(area, theme::lane());
    let drag = match timeline.gesture {
        Some(Gesture::Signature(drag)) => Some(drag),
        _ => None,
    };
    for (start, signature) in timeline.document.read(cx).project().bars().signatures() {
        let dragged = drag.filter(|drag| drag.start == start);
        let shown = dragged.map_or(start, |drag| drag.shown);
        let left = area.left() + px(timeline.viewport.x_of(shown as f64));
        let marker = Bounds::new(
            point(left, area.top() + px(3.0)),
            size(px(marker_width(signature)), area.size.height - px(7.0)),
        );
        let visible = marker.intersect(&area);
        if visible.size.width <= px(0.0) {
            continue;
        }
        let color = if timeline.selected_signature == Some(start) {
            theme::accent()
        } else {
            theme::control_hover()
        };
        painter.cover_labels(visible);
        painter.rect(visible, color);
        painter.label(
            signature.to_string(),
            marker.origin + point(px(6.0), px(0.5)),
            visible,
            theme::text(),
        );
    }
    painter.horizontal_line(
        area.bottom() - px(painter.device_pixel),
        area.left(),
        area.right(),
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
    let globals = timeline.areas.globals;
    if globals.size.height > px(0.0) {
        let row = Bounds::from_corners(
            point(headers.left(), globals.top()),
            point(headers.right(), globals.bottom()),
        );
        let origin = row.origin + point(px(14.0), px(3.0));
        painter.label("Signature", origin, row, theme::text_dim());
    }
    for y in [globals.top(), globals.bottom()] {
        let y = y - px(painter.device_pixel);
        painter.horizontal_line(y, headers.left(), headers.right(), theme::border());
    }
    let track_height = timeline.viewport.track_height();
    // In the middle of a low track, near the top of a high one.
    let name_top = ((track_height - LABEL_HEIGHT) / 2.0).min(12.0);
    for (index, track) in timeline
        .document
        .read(cx)
        .project()
        .tracks_in_order()
        .iter()
        .enumerate()
    {
        let top = headers.top() + px(timeline.viewport.y_of_track(index));
        let row = Bounds::new(
            point(headers.left(), top),
            size(px(HEADER_WIDTH), px(track_height)),
        );
        let visible = row.intersect(&headers);
        if visible.size.height <= px(0.0) {
            continue;
        }
        let stripe = Bounds::new(row.origin, size(px(4.0), row.size.height));
        painter.rect(stripe.intersect(&headers), theme::track(index).wave);
        painter.label(
            track.name.clone(),
            row.origin + point(px(14.0), px(name_top)),
            visible,
            theme::text(),
        );
        let kind = match track.kind {
            TrackKind::Instrument => "instrument",
            TrackKind::Audio => "test tone",
        };
        if track_height >= name_top + 2.0 * LABEL_HEIGHT + 4.0 {
            painter.label(
                kind,
                row.origin + point(px(14.0), px(name_top + 18.0)),
                visible,
                theme::text_dim(),
            );
        }
        if row.bottom() < headers.bottom() {
            painter.horizontal_line(
                row.bottom(),
                headers.left(),
                headers.right(),
                theme::border(),
            );
        }
    }
    painter.vertical_line(
        corner.right() - px(painter.device_pixel),
        corner.top(),
        corner.bottom(),
        theme::border(),
    );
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
    let head = Bounds::new(
        point(x - px(3.0), seek_area.bottom() - px(7.0)),
        size(px(7.0), px(7.0)),
    );
    window.paint_quad(fill(line, theme::playhead()));
    window.paint_quad(fill(head, theme::playhead()));
    2
}

fn paint_label(label: Label, window: &mut Window, cx: &mut App) {
    let run = TextRun {
        len: label.text.len(),
        font: font(".SystemUIFont"),
        color: label.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(label.text, px(11.0), &[run], None);
    let mask = ContentMask { bounds: label.clip };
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
