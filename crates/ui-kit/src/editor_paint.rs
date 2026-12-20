//! Shapes and labels shared by editors.

use crate::theme;
use gpui::{
    App, Bounds, Hsla, PathBuilder, Pixels, Point, TextAlign, TextRun, Window, fill, font, point,
    px, size,
};
use std::f32::consts::TAU;

type Rect = Bounds<Pixels>;

pub fn path(
    w: &mut Window,
    points: impl IntoIterator<Item = Point<Pixels>>,
    width: f32,
    color: Hsla,
) {
    let mut points = points.into_iter();
    let Some(start) = points.next() else {
        return;
    };
    let mut line = if width == 0. {
        PathBuilder::fill()
    } else {
        PathBuilder::stroke(px(width))
    };
    line.move_to(start);
    for point in points {
        line.line_to(point);
    }
    if width == 0. {
        line.close();
    }
    if let Ok(path) = line.build() {
        w.paint_path(path, color);
    }
}

pub fn rect(window: &mut Window, b: Rect, color: Hsla) {
    if b.size.width > px(0.0) && b.size.height > px(0.0) {
        window.paint_quad(fill(b, color));
    }
}

pub fn vertical(window: &mut Window, x: Pixels, top: Pixels, bottom: Pixels, color: Hsla) {
    rect(
        window,
        Rect::new(
            point(window.pixel_snap(x), top),
            size(px(1.0), bottom - top),
        ),
        color,
    );
}

pub fn label(
    window: &mut Window,
    cx: &mut App,
    text: String,
    x: Pixels,
    center: Pixels,
    color: Hsla,
) {
    let run = TextRun {
        len: text.len(),
        font: font(".SystemUIFont"),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.into(), px(11.0), &[run], None);
    line.paint(
        point(x, center - px(7.0)),
        px(14.0),
        TextAlign::Left,
        None,
        window,
        cx,
    )
    .ok();
}

/// Clockwise from the top.
pub fn paint_arc(bounds: Rect, done: f32, width: f32, window: &mut Window) {
    let radius = (bounds.size.width - px(width)) / 2.0;
    let at = |part: f32| {
        let (sin, cos) = (part * TAU).sin_cos();
        bounds.center() + point(radius * sin, -radius * cos)
    };
    // A whole circle would end where it begins, which is no arc.
    let end = done.min(0.999);
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(at(0.0));
    path.arc_to(point(radius, radius), px(0.0), end > 0.5, true, at(end));
    if let Ok(path) = path.build() {
        window.paint_path(path, theme::accent());
    }
}

/// What is being dragged, in words next to the pointer.
pub fn paint_tag(text: String, at: Point<Pixels>, bounds: Rect, window: &mut Window, cx: &mut App) {
    let w = px(text.chars().count() as f32 * 6.0 + 18.0);
    let x = (at.x + px(12.0)).min(bounds.right() - w).max(bounds.left());
    let y = if at.y - bounds.top() > px(40.0) {
        at.y - px(36.0)
    } else {
        at.y + px(15.0)
    };
    let b = Rect::new(point(x, y), size(w, px(24.0)));
    window.paint_quad(
        fill(b, theme::lcd())
            .corner_radii(px(4.0))
            .border_widths(px(1.0))
            .border_color(theme::text_dim()),
    );
    label(window, cx, text, x + px(8.0), b.center().y, theme::text());
}
