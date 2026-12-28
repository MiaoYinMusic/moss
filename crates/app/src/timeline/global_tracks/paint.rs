//! Draws the global tracks and their headers.

use gpui::{Bounds, Context, Hsla, Pixels, Point, point, px, size};
use moss_project_model::{TempoPoint, Ticks};

use super::tempo::{TempoLane, way};
use super::{GlobalTrack, USUAL_NAMES};
use crate::musical_time::bpm_text;
use crate::timeline::Timeline;
use crate::timeline::paint::Painter;
use crate::widgets::icons::Icon;
use crate::widgets::theme;

/// Of a tempo point.
const DOT: f32 = 7.0;
/// A ramp is drawn with this many straight lines.
const RAMP_LINES: i32 = 24;
/// What the number of a tempo needs.
const NUMBER_WIDTH: f32 = 44.0;

pub fn rows(t: &Timeline, p: &mut Painter, cx: &Context<Timeline>) {
    for (track, area) in t.global_rows() {
        p.rect(area, theme::bar());
        match track {
            GlobalTrack::Arrangement | GlobalTrack::Marker => boxes(t, track, area, p, cx),
            GlobalTrack::Signature => {
                let mut lane = area;
                lane.size.height /= 2.0;
                signatures(t, lane, false, p, cx);
                lane.origin.y += lane.size.height;
                signatures(t, lane, true, p, cx);
            }
            GlobalTrack::Chord => chords(t, area, p, cx),
            GlobalTrack::Tempo => {
                if let Some(lane) = t.tempo_lane(cx) {
                    p.clipped(area, |p| tempo(t, &lane, p, cx));
                }
            }
        }
        border_below(area, p);
    }
}

/// On the left of them, in the same column as the headers of the tracks.
pub fn headers(t: &Timeline, p: &mut Painter, cx: &Context<Timeline>) {
    let headers = t.areas.headers;
    for (track, area) in t.global_rows() {
        let row = Bounds::from_corners(
            point(headers.left(), area.top()),
            point(headers.right(), area.bottom()),
        );
        let top = match track {
            GlobalTrack::Tempo => px(8.0),
            _ => (row.size.height - px(16.0)) / 2.0,
        };
        let origin = row.origin + point(px(14.0), top);
        p.label(track.name().look_up(), origin, row, theme::text_dim());
        if let (GlobalTrack::Tempo, Some(lane)) = (track, t.tempo_lane(cx)) {
            for bpm in [lane.low, lane.high] {
                let text = format!("{bpm:.0}");
                let width = 6.6 * text.len() as f32;
                let at = point(row.right() - px(10.0 + width), lane.y_of(bpm) - px(8.0));
                p.label(text, at, row, theme::text_dim().opacity(0.7));
            }
        }
        if let Some(button) = t.add_button(track, area) {
            p.rounded(button, 5.0, theme::control());
            p.icon(Icon::Plus, button.center(), 12.0, button, theme::text());
        }
        border_below(row, p);
    }
}

fn border_below(row: Bounds<Pixels>, p: &mut Painter) {
    let y = row.bottom() - px(p.device_pixel);
    p.horizontal_line(y, row.left(), row.right(), theme::border());
}

/// A section keeps its colour wherever it goes, and so do all others of its name.
fn hue_of(name: &str) -> usize {
    let usual = USUAL_NAMES.iter().position(|usual| *usual == name);
    usual.unwrap_or_else(|| name.chars().map(|c| c as usize).sum())
}

fn boxes(
    t: &Timeline,
    track: GlobalTrack,
    area: Bounds<Pixels>,
    p: &mut Painter,
    cx: &Context<Timeline>,
) {
    let shown = t.shown_boxes(track, cx);
    for it in &shown {
        let colour = match (t.is_box_selected(it.id), it.colour, track) {
            (true, _, _) => theme::accent(),
            (_, Some(rgb), _) => gpui::rgb(rgb).into(),
            (_, _, GlobalTrack::Arrangement) => theme::track(hue_of(&it.name)).title,
            _ => theme::control_hover(),
        };
        let mut bounds = t.box_bounds(it, area);
        bounds.origin.y += px(2.0);
        bounds.size.height -= px(5.0);
        // A line of the background between two of them.
        bounds.size.width = (bounds.size.width - px(1.0)).max(px(1.0));
        if bounds.right() > area.left() && bounds.left() < area.right() {
            // The name of one that begins further to the left can still be read.
            let start = bounds.left().max(area.left() - px(4.0));
            let end = bounds.right().min(area.right() + px(4.0));
            bounds = Bounds::from_corners(
                point(start, bounds.top()),
                point(end.max(start + px(1.0)), bounds.bottom()),
            );
            tile(it.name.clone(), bounds, area, colour, p);
        }
    }
    if track == GlobalTrack::Arrangement
        && let Some(at) = t.section_insertion(cx)
    {
        let x = area.left() + px(t.viewport.x_of(at as f64));
        let bottom = t.areas.lanes.bottom();
        if (area.left()..area.right()).contains(&x) {
            let line =
                Bounds::from_corners(point(x - px(1.0), area.top()), point(x + px(1.0), bottom));
            p.rect(line, theme::accent());
        }
    }
}

fn chords(t: &Timeline, area: Bounds<Pixels>, p: &mut Painter, cx: &Context<Timeline>) {
    let from = t.tick_under(area.origin).floor() as Ticks;
    let to = t.tick_under(area.top_right()).ceil() as Ticks;
    let x = |tick| area.left() + px(t.viewport.x_of(tick as f64));
    t.shown_chords(from, to, cx, |c, selected| {
        let left = x(c.start).max(area.left() - px(4.0));
        let right = (x(c.end()) - px(1.0)).min(area.right() + px(4.0));
        let bounds = Bounds::from_corners(
            point(left, area.top() + px(3.0)),
            point(
                right.max(left + px(p.device_pixel)),
                area.bottom() - px(4.0),
            ),
        );
        let colour = if selected {
            theme::accent()
        } else {
            theme::control_hover()
        };
        tile(c.chord.symbol(), bounds, area, colour, p);
    });
}

fn signatures(
    t: &Timeline,
    area: Bounds<Pixels>,
    keys: bool,
    p: &mut Painter,
    cx: &Context<Timeline>,
) {
    for (start, signature, span) in t.signature_boxes(keys, cx) {
        let marker = Bounds::new(
            point(area.left() + px(span.start), area.top() + px(1.5)),
            size(px(span.end - span.start), area.size.height - px(3.5)),
        );
        let is_selected = t.globals.selected == signature.selected(start);
        let color = match is_selected {
            true => theme::accent(),
            false => theme::control_hover(),
        };
        if marker.size.width >= px(signature.width() - 0.5) {
            tile(signature.text(), marker, area, color, p);
        } else if marker.size.width > px(0.) {
            // Several adjacent short bars may only have room for ticks.
            p.clipped(area, |p| {
                p.vertical_line(marker.left(), marker.top(), marker.bottom(), theme::text())
            });
        }
        // A label can extend into the previous bar. Mark the exact change.
        let x = area.left() + px(t.viewport.x_of(start as f64));
        if x > marker.left() && x < marker.right() && x >= area.left() && x < area.right() {
            p.vertical_line(x, area.top(), marker.top(), theme::text());
            p.vertical_line(x, marker.bottom(), area.bottom(), theme::text());
        }
    }
}

/// A box with a text, over whatever was drawn at its place before.
fn tile(text: String, bounds: Bounds<Pixels>, area: Bounds<Pixels>, color: Hsla, p: &mut Painter) {
    let visible = bounds.intersect(&area);
    if visible.size.width <= px(0.0) {
        return;
    }
    p.cover_labels(visible);
    p.clipped(area, |p| p.rounded(bounds, 4.0, color));
    let origin = bounds.origin + point(px(6.0), px(0.5));
    p.label(text, origin, visible, theme::on(color));
}

fn tempo(t: &Timeline, lane: &TempoLane, p: &mut Painter, cx: &Context<Timeline>) {
    let area = lane.bounds;
    if let Some((from, to)) = t.tempo_range() {
        let range = Bounds::from_corners(point(from, area.top()), point(to, area.bottom()));
        p.rect(range, theme::text().opacity(0.12));
    }
    let shown = t.shown_tempo(cx);
    let points = &shown.points;
    let x = |point: &TempoPoint| t.tempo_place(lane, point.tick as f64, 0.0).x;

    // Only what one can see, with one point more on each side.
    let first = points.partition_point(|point| x(point) < area.left());
    let first = first.saturating_sub(1);
    let end = points.partition_point(|point| x(point) <= area.right());
    let visible = &points[first..points.len().min(end + 1)];

    let mut line = Vec::new();
    for (i, point) in visible.iter().enumerate() {
        let (tick, bpm) = (point.tick as f64, point.bpm.get());
        line.push(t.tempo_place(lane, tick, bpm));
        let Some(next) = visible.get(i + 1) else {
            break;
        };
        let (length, rise) = (next.tick as f64 - tick, next.bpm.get() - bpm);
        match point.bend {
            None => line.push(t.tempo_place(lane, next.tick as f64, bpm)),
            Some(bend) => line.extend((1..RAMP_LINES).map(|step| {
                let along = f64::from(step) / f64::from(RAMP_LINES);
                t.tempo_place(lane, tick + along * length, bpm + rise * way(bend, along))
            })),
        }
    }
    if let Some(last) = line.last().copied() {
        line.push(point(last.x.max(area.right()), last.y));
    }
    let colour = theme::accent();
    p.area(&line, area.bottom(), colour.opacity(0.13));
    p.line(&line, 1.5, colour);

    for (a, b) in visible.iter().zip(visible.iter().skip(1)) {
        if let Some(at) = t.ramp_handle(lane, a, b) {
            p.rounded(around(at, DOT), DOT / 2.0, colour);
            p.rounded(around(at, DOT - 3.0), (DOT - 3.0) / 2.0, theme::bar());
        }
    }
    for (i, it) in visible.iter().enumerate() {
        let at = t.tempo_place(lane, it.tick as f64, it.bpm.get());
        let is_marked = t.is_tempo_selected(it.id) || shown.grabbed == Some(it.id);
        let (width, fill) = match is_marked {
            true => (DOT + 2.0, theme::text()),
            false => (DOT, colour),
        };
        p.rounded(around(at, width + 2.0), (width + 2.0) / 2.0, theme::lcd());
        p.rounded(around(at, width), width / 2.0, fill);

        let room = match visible.get(i + 1) {
            Some(next) => x(next) - at.x,
            None => area.right() - at.x,
        };
        if room >= px(NUMBER_WIDTH) {
            // Above the line, or below it if it goes up from here.
            let has_room_above = at.y - px(17.0) >= area.top();
            let goes_up = it.bend.is_some()
                && visible
                    .get(i + 1)
                    .is_some_and(|next| next.bpm.get() > it.bpm.get());
            let y = match has_room_above && !goes_up {
                true => at.y - px(17.0),
                false => at.y + px(1.0),
            };
            let place = Bounds::new(point(at.x, y), size(room, px(18.0)));
            let origin = point(at.x + px(6.0), y);
            p.label(
                bpm_text(it.bpm),
                origin,
                place.intersect(&area),
                theme::text_dim(),
            );
        }
    }
}

fn around(at: Point<Pixels>, width: f32) -> Bounds<Pixels> {
    let half = point(px(width / 2.0), px(width / 2.0));
    Bounds::new(at - half, size(px(width), px(width)))
}
