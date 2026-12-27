//! Shapes and labels shared by editors.

use crate::{theme, words};
use gpui::{
    App, Bounds, Hsla, PathBuilder, Pixels, Point, ShapedLine, TextAlign, TextRun, Window, fill,
    font, point, px, size,
};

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
    let line = shaped(text, color, window);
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

fn shaped(text: String, color: Hsla, window: &Window) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font(".SystemUIFont"),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let system = window.text_system();
    system.shape_line(text.into(), px(11.0), &[run], None)
}

/// How wide [`label`] draws it.
pub fn label_width(text: &str, window: &Window) -> Pixels {
    shaped(text.into(), theme::text(), window).width
}

/// Of a box with such a label and `margins` on both sides together. The guess is only for English.
pub fn tag_width(text: &str, guess: f32, margins: f32, window: &Window) -> Pixels {
    match words::is_english() {
        true => px(guess),
        false => in_steps(label_width(text, window) + px(margins)),
    }
}

/// So that a box is still while the numbers in it change.
fn in_steps(needed: Pixels) -> Pixels {
    const STEP: Pixels = px(12.0);
    STEP * (needed / STEP).ceil()
}

/// What is being dragged, in words next to the pointer.
pub fn paint_tag(text: String, at: Point<Pixels>, bounds: Rect, window: &mut Window, cx: &mut App) {
    let guess = text.chars().count() as f32 * 6.0 + 18.0;
    let w = tag_width(&text, guess, 16.0, window);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_tag_in_english_is_as_wide_as_guessed(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| gpui::Empty);
        cx.update(|window, _| {
            for text in ["Move", "Move Notes to Playhead"] {
                assert_eq!(tag_width(text, 40.0, 8.0, window), px(40.0));
            }
        });
    }

    #[test]
    fn a_measured_tag_has_room_and_is_still_while_numbers_change() {
        assert_eq!(in_steps(px(60.0)), px(60.0));
        assert_eq!(in_steps(px(61.0)), px(72.0));
        assert_eq!(in_steps(px(70.0)), px(72.0));
    }
}
