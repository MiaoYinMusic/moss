//! Draws the curves of automation in the tracks area.

use gpui::{Bounds, Context, Hsla, Pixels, Point, point, px, size};
use moss_project_model::{Automated, Track};

use crate::timeline::Timeline;
use crate::timeline::automation::{Lane, control_text, course};
use crate::timeline::paint::Painter;
use crate::widgets::theme;

/// Of a point.
const DOT: f32 = 7.0;
/// From one corner of a bent line to the next. It looks round.
const CORNER: f64 = 2.0;

/// Each kind has its own colour, the same on every track.
pub fn colour(of: Automated) -> Hsla {
    match of {
        Automated::Volume(_) => theme::cycle(),
        Automated::Pan(_) | Automated::Tempo => theme::accent(),
        Automated::Mute(_) => theme::alarm(),
        Automated::Level(_) => theme::mute(),
        Automated::Knob(..) | Automated::Parameter(..) => theme::track(4).wave,
    }
}

/// All lanes of a track: over its regions, and below.
pub fn lanes(t: &Timeline, row: usize, track: &Track, p: &mut Painter, cx: &Context<Timeline>) {
    let editor = t.document.read(cx).session().editor();
    for lane in t.automation_lanes(row, track.id, editor) {
        let visible = lane.bounds.intersect(&t.areas.lanes);
        if visible.size.height <= px(0.0) {
            continue;
        }
        if lane.index == 0 {
            // The regions stay visible behind it.
            p.rect(visible, theme::lane().opacity(0.55));
        } else {
            p.rect(visible, theme::lcd().opacity(0.35));
            p.horizontal_line(
                lane.bounds.top(),
                visible.left(),
                visible.right(),
                theme::border(),
            );
        }
        p.clipped(visible, |p| curve(t, &lane, track, p, cx));
    }
}

fn curve(t: &Timeline, lane: &Lane, track: &Track, p: &mut Painter, cx: &Context<Timeline>) {
    let w = t.document.read(cx);
    let session = w.session();
    let of = lane.of;
    let bounds = lane.bounds;
    let left = t.viewport.tick_at(0.0).max(0.0);
    let right = t.viewport.tick_at(bounds.size.width.into());
    let x = |tick: f64| bounds.left() + px(t.viewport.x_of(tick));
    let bottom = lane.y_of(of.value_at(0.0));
    let top = lane.y_of(of.value_at(1.0));
    let y = |height: f64| bottom - (bottom - top) * (height / lane.end).min(1.0) as f32;

    if let Some((from, to)) = t.curve_range(lane) {
        let range = Bounds::from_corners(point(from, bounds.top()), point(to, bounds.bottom()));
        p.rect(range, theme::text().opacity(0.12));
    }
    let shown = t.shown_curve(lane, cx);
    let is_followed = !track.ignores_automation;
    let colour = match is_followed && !shown.points.is_empty() {
        true => colour(of),
        false => theme::text_dim(),
    };
    if shown.points.is_empty() {
        // Where it stands, as long as there is no curve.
        if let Some(value) = session.value_of(of) {
            let y = lane.y_of(value);
            p.horizontal_line(y, bounds.left(), bounds.right(), colour.opacity(0.7));
        }
    } else {
        let step = CORNER * t.viewport.ticks_per_px();
        let line: Vec<_> = (course(&shown.points, of, left, right, step).into_iter())
            .map(|(tick, height)| point(x(tick), y(height)))
            .collect();
        p.area(&line, bottom, colour.opacity(0.13));
        p.line(&line, 1.5, colour);
    }

    let inside = |tick: f64| tick >= left - 10.0 * t.viewport.ticks_per_px() && tick <= right;
    let marked = t.marked_points(of);
    let is_marked = |id| marked.is_some_and(|ids| ids.contains(&id));
    let selected: Vec<_> = (shown.points.iter())
        .filter(|point| is_marked(point.id))
        .map(|point| point.tick as f64)
        .collect();
    if let ([first, .., last], true) = (selected.as_slice(), selected.len() > 1) {
        let range = Bounds::from_corners(
            point(x(*first).max(bounds.left()), bounds.top()),
            point(x(*last).min(bounds.right()), bounds.bottom()),
        );
        if range.size.width > px(0.0) {
            p.rect(range, theme::text().opacity(0.1));
        }
    }
    // A ring, so that nobody takes it for a point.
    for at in t.dots(lane, &shown.points, cx) {
        p.rounded(around(at, DOT + 2.0), (DOT + 2.0) / 2.0, colour);
        p.rounded(around(at, DOT - 2.0), (DOT - 2.0) / 2.0, theme::lcd());
    }
    for it in &shown.points {
        // The pencil leaves no points before it is lifted.
        let is_drawn = it.id == moss_project_model::PointId::from_raw(0) && shown.grabbed.is_none();
        if !inside(it.tick as f64) || is_drawn {
            continue;
        }
        let at = point(x(it.tick as f64), lane.y_of(it.value));
        let highlighted = is_marked(it.id) || shown.grabbed.is_some_and(|grabbed| grabbed == *it);
        let (width, fill) = match highlighted {
            true => (DOT + 2.0, theme::text()),
            false => (DOT, colour),
        };
        p.rounded(around(at, width + 2.0), (width + 2.0) / 2.0, theme::lcd());
        p.rounded(around(at, width), width / 2.0, fill);
    }

    // What a hand writes at this moment is not in the project yet.
    if let Some(points) = session.being_written(of) {
        let mut line: Vec<_> = points
            .iter()
            .map(|(tick, value)| point(x(*tick as f64), lane.y_of(*value)))
            .collect();
        if let (Some(value), Some(last)) = (session.value_of(of), line.last().copied()) {
            let here = x(w.playhead()).max(last.x);
            line.push(point(here, lane.y_of(value)));
        }
        p.line(&line, 2.0, theme::alarm());
    }
    if let Some((at, text)) = t.bend_label(lane) {
        tag(t, lane, at.x, at.y, text, p);
    }
    if let Some(grabbed) = shown.grabbed {
        let text = control_text(session, of, grabbed.value);
        tag(
            t,
            lane,
            x(grabbed.tick as f64),
            lane.y_of(grabbed.value),
            text,
            p,
        );
    }
}

/// The value of what is dragged, next to it.
fn tag(t: &Timeline, lane: &Lane, x: Pixels, y: Pixels, text: String, p: &mut Painter) {
    let guess = 12.0 + 6.4 * text.chars().count() as f32;
    let width = p.tag_width(&text, guess, 12.0);
    let height = px(17.0);
    let lanes = t.areas.lanes;
    let left = match x + px(10.0) + width < lanes.right() {
        true => x + px(10.0),
        false => x - px(10.0) - width,
    };
    let top = (y - height - px(4.0)).max(lane.bounds.top() + px(1.0));
    let bounds = Bounds::new(point(left, top), size(width, height));
    p.rounded(bounds, 4.0, theme::lcd());
    p.label(
        text,
        point(left + px(6.0), top + px(2.0)),
        bounds,
        theme::text(),
    );
}

fn around(at: Point<Pixels>, width: f32) -> Bounds<Pixels> {
    let half = point(px(width / 2.0), px(width / 2.0));
    Bounds::new(at - half, size(px(width), px(width)))
}
