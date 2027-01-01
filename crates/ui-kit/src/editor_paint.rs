//! Shapes and labels shared by editors.

use crate::{theme, words};
use gpui::{
    App, Bounds, Hsla, PathBuilder, Pixels, Point, ShapedLine, TextAlign, TextRun, Window, fill,
    point, px, size,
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

/// GPUI moves the edges of a shape to whole pixels of the display. If both edges of something thin
/// come to the same place, nothing is drawn. Then it gets the whole pixel that it lies in, and
/// anything else stays as it is.
///
/// Only for what a person has to see: the level of an almost empty meter may vanish.
pub fn at_least_a_pixel(window: &Window, mut b: Rect) -> Rect {
    let scale = window.scale_factor();
    let widen = |start: &mut Pixels, length: &mut Pixels| {
        let end = *start + *length;
        if *length > px(0.0) && window.pixel_snap(*start) == window.pixel_snap(end) {
            let middle = f32::from(*start + *length / 2.0);
            *start = px((middle * scale).floor() / scale);
            *length = px(1.0 / scale);
        }
    };
    widen(&mut b.origin.x, &mut b.size.width);
    widen(&mut b.origin.y, &mut b.size.height);
    b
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
        font: crate::font(),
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
    use gpui::VisualContext as _;

    #[gpui::test]
    fn a_tag_in_english_is_as_wide_as_guessed(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| gpui::Empty);
        cx.update(|window, _| {
            for text in ["Move", "Move Notes to Playhead"] {
                assert_eq!(tag_width(text, 40.0, 8.0, window), px(40.0));
            }
        });
    }

    #[gpui::test]
    fn what_is_thinner_than_a_pixel_gets_the_one_it_lies_in(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| gpui::Empty);
        for scale in [1.0, 1.1, 1.25, 1.5, 1.75, 2.0] {
            let handle = cx.window_handle();
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.update(|window, _| {
                let snapped = |v: Pixels| f32::from(window.pixel_snap(v)) * scale;
                for step in 0..1_000 {
                    let at = px(300.0 + step as f32 * 0.037);
                    for length in [0.01, 0.3, 0.75, 1.0 / scale, 1.0, 1.3, 7.0] {
                        let before = Rect::new(point(at, at), size(px(length), px(length)));
                        let after = at_least_a_pixel(window, before);
                        let [from, to] = [after.left(), after.right()].map(snapped);
                        assert!(to - from > 0.99, "{length} at {at}, {scale}");
                        assert_eq!(after.left(), after.top());
                        assert_eq!(after.size.width, after.size.height);
                        if snapped(before.right()) - snapped(before.left()) > 0.99 {
                            assert_eq!(after, before);
                        } else {
                            assert!((to - from - 1.0).abs() < 0.01);
                            let middle = f32::from(before.center().x) * scale;
                            assert!((from - 0.01..to + 0.01).contains(&middle));
                        }
                    }
                    let nothing = Rect::new(point(at, at), size(px(0.0), px(0.0)));
                    assert_eq!(at_least_a_pixel(window, nothing), nothing);
                }
            });
        }
    }

    #[test]
    fn a_measured_tag_has_room_and_is_still_while_numbers_change() {
        assert_eq!(in_steps(px(60.0)), px(60.0));
        assert_eq!(in_steps(px(61.0)), px(72.0));
        assert_eq!(in_steps(px(70.0)), px(72.0));
    }
}
