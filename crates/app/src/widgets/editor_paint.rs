//! What the editors below the tracks draw in the same way.

use gpui::{
    App, Bounds, Hsla, Pixels, Point, TextAlign, TextRun, Window, fill, font, point, px, size,
};
use moss_project_model::{Bars, Ticks};

use crate::timeline::grid::{Grid, Line, bars_between};
use crate::timeline::viewport::Viewport;
use crate::widgets::theme;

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
        gpui::PathBuilder::fill()
    } else {
        gpui::PathBuilder::stroke(px(width))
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

/// The bar numbers and lines of a ruler, and the lines below it down to `bottom`.
pub fn paint_lines(
    ruler: Rect,
    bottom: Pixels,
    viewport: &Viewport,
    grid: &Grid,
    bars: &Bars,
    window: &mut Window,
    cx: &mut App,
) {
    let scale = viewport.ticks_per_px();
    let first = viewport.tick_at(0.0) as Ticks;
    let last = viewport.tick_at(ruler.size.width.into()).ceil() as Ticks;
    grid.lines(bars, scale, first, last, |tick, line| {
        let x = ruler.left() + px(viewport.x_of(tick as f64));
        let (height, bg) = match line {
            Line::Bar(i) => {
                let signature = bars.get(i).signature;
                if i % bars_between(signature, 56.0, scale) == 0 {
                    label(
                        window,
                        cx,
                        (i + 1).to_string(),
                        x + px(4.0),
                        ruler.center().y + px(7.0),
                        theme::text_dim(),
                    );
                }
                (16.0, theme::control_hover())
            }
            Line::Beat => (6.0, theme::grid_bar()),
            Line::Division => (3.0, theme::grid_bar().opacity(0.42)),
        };
        vertical(
            window,
            x,
            ruler.bottom() - px(height),
            ruler.bottom(),
            theme::text_dim().opacity(0.6),
        );
        vertical(window, x, ruler.bottom(), bottom, bg);
    });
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
