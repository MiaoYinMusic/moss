//! The lines and surfaces of the pictures in the windows of Moss's own devices, and the pictures
//! that are kept.

use super::{Pos, Rect};
use crate::widgets::editor_paint::path;
use crate::widgets::parameters::around;
use crate::widgets::theme;
use gpui::{Background, Hsla, Path, PathBuilder, Pixels, Window, canvas, point, px, size};
use std::collections::HashMap;
use std::hash::Hash;

/// A line or a surface of a picture.
pub(super) type Shape = (Path, Background);

/// The shapes of a picture, until something in it changes.
#[derive(Default)]
struct Picture {
    of: Option<(Rect, Vec<f64>)>,
    shapes: Vec<Shape>,
    #[cfg(test)]
    times_made: usize,
}

/// The pictures a window has drawn, by their keys.
pub(super) struct Kept<K>(HashMap<K, Picture>);

impl<K> Default for Kept<K> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<K: Eq + Hash> Kept<K> {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    /// Where a picture is, once it has been drawn.
    pub(super) fn bounds(&self, key: K) -> Option<Rect> {
        self.0.get(&key)?.of.as_ref().map(|(b, _)| *b)
    }

    /// The numbers that a picture was made of.
    #[cfg(test)]
    pub(super) fn made_of(&self, key: K) -> Vec<f64> {
        self.0[&key].of.clone().unwrap().1
    }

    #[cfg(test)]
    pub(super) fn times_made(&self, key: K) -> usize {
        self.0.get(&key).map_or(0, |picture| picture.times_made)
    }

    /// Paints what is kept of a picture, and makes it again only if its bounds or numbers change.
    pub(super) fn paint(
        &mut self,
        key: K,
        b: Rect,
        of: Vec<f64>,
        w: &mut Window,
        make: impl FnOnce() -> Vec<Shape>,
    ) {
        let mut kept = self.0.remove(&key).unwrap_or_default();
        let of = Some((b, of));
        if kept.of != of {
            kept.shapes = make();
            kept.of = of;
            #[cfg(test)]
            {
                kept.times_made += 1;
            }
        }
        for (path, color) in &kept.shapes {
            w.paint_path(path.clone(), *color);
        }
        self.0.insert(key, kept);
    }
}

/// A smooth line through these points.
pub(super) fn curve(points: &[Pos], width: f32, color: impl Into<Background>) -> Option<Shape> {
    let (first, rest) = points.split_first()?;
    let mut line = PathBuilder::stroke(px(width));
    line.move_to(*first);
    for pair in rest.windows(2) {
        line.curve_to((pair[0] + pair[1]) * 0.5, pair[0]);
    }
    line.line_to(*points.last()?);
    Some((line.build().ok()?, color.into()))
}

/// Where the values of a cycle, from -1 to 1, stand in a small picture. Both sides of it are 1.
pub(super) fn cycle_places(cycle: &[f32]) -> impl Iterator<Item = (f32, f32)> {
    let last = cycle.len().saturating_sub(1).max(1) as f32;
    (cycle.iter().enumerate()).map(move |(n, y)| (n as f32 / last, 0.5 - 0.42 * y))
}

/// A cycle of a sound, small in a card or a menu.
pub(super) fn sketch(cycle: &[f32], color: Hsla) -> gpui::Canvas<()> {
    let places: Vec<_> = cycle_places(cycle).collect();
    canvas(
        |_, _, _| (),
        move |b: Rect, (), w, _| {
            let place =
                |(x, y): &(f32, f32)| b.origin + point(b.size.width * *x, b.size.height * *y);
            let points: Vec<_> = places.iter().map(place).collect();
            if let Some((path, color)) = curve(&points, 1.2, color) {
                w.paint_path(path, color);
            }
        },
    )
}

/// A line that keeps its corners.
pub(super) fn straight(points: &[Pos], width: f32, color: impl Into<Background>) -> Option<Shape> {
    let (first, rest) = points.split_first()?;
    let mut line = PathBuilder::stroke(px(width));
    line.move_to(*first);
    rest.iter().for_each(|point| line.line_to(*point));
    Some((line.build().ok()?, color.into()))
}

/// The surface between a line and the ground.
pub(super) fn below(points: &[Pos], ground: Pixels, color: impl Into<Background>) -> Option<Shape> {
    let (first, last) = (points.first()?, points.last()?);
    let ends = [first, last].map(|end| point(end.x, ground));
    filled(&[&ends[..1], points, &ends[1..]].concat(), color)
}

/// The same in two colors, that at the top of `b` and that at its ground. However high the line
/// goes, each height of `b` keeps its color, so pictures beside each other have no seam.
pub(super) fn shaded_below(points: &[Pos], b: Rect, colors: [Hsla; 2]) -> Option<Shape> {
    let (first, last) = (points.first()?, points.last()?);
    let ends = [first, last].map(|end| point(end.x, b.bottom()));
    shaded(&[&ends[..1], points, &ends[1..]].concat(), b, colors)
}

/// The surface inside of these points in the same colors.
pub(super) fn shaded(points: &[Pos], b: Rect, [top, ground]: [Hsla; 2]) -> Option<Shape> {
    let (first, rest) = points.split_first()?;
    let mut path = PathBuilder::fill();
    // GPUI spreads the colors over the bounds of the path. This line has no surface.
    path.move_to(b.origin);
    path.line_to(b.bottom_left());
    path.close();
    path.move_to(*first);
    rest.iter().for_each(|point| path.line_to(*point));
    path.close();
    let colors = gpui::linear_gradient(
        180.,
        gpui::linear_color_stop(top, 0.),
        gpui::linear_color_stop(ground, 1.),
    );
    Some((path.build().ok()?, colors))
}

/// The surface inside of these points.
pub(super) fn filled(points: &[Pos], color: impl Into<Background>) -> Option<Shape> {
    let (first, rest) = points.split_first()?;
    let mut line = PathBuilder::fill();
    line.move_to(*first);
    rest.iter().for_each(|point| line.line_to(*point));
    line.close();
    Some((line.build().ok()?, color.into()))
}

/// A place on a line, with a dark ring around it.
pub(super) fn dot(w: &mut Window, at: Pos, radius: f32, color: Hsla) {
    for (radius, color) in [(radius + 1.5, theme::lcd()), (radius, color)] {
        let b = Rect::centered_at(at, size(px(2. * radius), px(2. * radius)));
        w.paint_quad(gpui::fill(b, color).corner_radii(px(radius)));
    }
}

/// A filled dot that can be kept with the rest of the picture.
pub(super) fn spot(at: Pos, radius: f32, color: impl Into<Background>) -> Option<Shape> {
    let mut path = PathBuilder::fill();
    circle_contour(&mut path, at, px(radius));
    Some((path.build().ok()?, color.into()))
}

/// A surface with round corners that can be kept with the rest of the picture.
pub(super) fn rounded(b: Rect, radius: Pixels, color: impl Into<Background>) -> Option<Shape> {
    let mut path = PathBuilder::fill();
    rounded_contour(&mut path, b, radius);
    Some((path.build().ok()?, color.into()))
}

/// The line around one, inside of its bounds.
pub(super) fn rounded_line(
    b: Rect,
    radius: f32,
    width: f32,
    color: impl Into<Background>,
) -> Option<Shape> {
    let mut path = PathBuilder::stroke(px(width));
    let half = width * 0.5;
    rounded_contour(&mut path, b.inset(px(half)), px(radius - half));
    Some((path.build().ok()?, color.into()))
}

fn rounded_contour(path: &mut PathBuilder, b: Rect, radius: Pixels) {
    let radii = point(radius, radius);
    let (left, right, top, bottom) = (b.left(), b.right(), b.top(), b.bottom());
    path.move_to(point(left + radius, top));
    for (straight, round) in [
        (point(right - radius, top), point(right, top + radius)),
        (point(right, bottom - radius), point(right - radius, bottom)),
        (point(left + radius, bottom), point(left, bottom - radius)),
        (point(left, top + radius), point(left + radius, top)),
    ] {
        path.line_to(straight);
        path.arc_to(radii, px(0.), false, true, round);
    }
    path.close();
}

pub(super) fn circle_contour(path: &mut PathBuilder, at: Pos, radius: Pixels) {
    let delta = point(radius, px(0.));
    let radii = point(radius, radius);
    path.move_to(at - delta);
    path.arc_to(radii, px(0.), false, true, at + delta);
    path.arc_to(radii, px(0.), false, true, at - delta);
    path.close();
}

/// A line from one end of a knob's travel to the other.
pub(super) fn orbit(w: &mut Window, b: Rect, radius: f32, width: f32, color: Hsla) {
    path(
        w,
        (0..=48).map(|i| around(b, i as f32 / 48., radius)),
        width,
        color,
    );
}

/// How a source looks, whatever its shape.
pub(super) fn surface_and_line(line: &[Pos], b: Rect, color: Hsla) -> Vec<Shape> {
    let is_small = b.size.height < px(60.);
    let ground = b.bottom() - px(if is_small { 5. } else { 16. });
    let line_width = if is_small { 1.5 } else { 2.2 };
    let surface = below(line, ground, color.opacity(0.16));
    surface
        .into_iter()
        .chain(straight(line, line_width, color))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::wave::envelope_for_test;
    use crate::widgets::envelope::Handle;

    /// Where the pieces of a shape begin. GPUI shows them only as a text.
    fn places(shape: &Shape) -> Vec<Pos> {
        let text = format!("{:?}", shape.0);
        let pieces = text.split("p0: Point { x: ").skip(1);
        let place = |piece: &str| {
            let (x, rest) = piece.split_once(", y: ")?;
            let (y, _) = rest.split_once(' ')?;
            Some(point(px(x.parse().ok()?), px(y.parse().ok()?)))
        };
        pieces.filter_map(place).collect()
    }

    #[test]
    fn the_colors_below_a_low_line_go_as_far_as_those_below_a_high_one() {
        let b = Rect::new(point(px(10.), px(20.)), size(px(100.), px(50.)));
        for y in [20., 60.] {
            let line = [10., 110.].map(|x| point(px(x), px(y)));
            let colors = [gpui::white(), gpui::black()];
            let shape = shaded_below(&line, b, colors).unwrap();
            // GPUI spreads the colors over all that is in the path.
            let ends = places(&shape).into_iter().map(|at| at.y);
            let (top, foot) = (ends.clone().min(), ends.max());
            assert_eq!((top, foot), (Some(b.top()), Some(b.bottom())));
        }
    }

    #[test]
    fn the_line_goes_through_every_dot() {
        let b = Rect::new(Pos::default(), size(px(424.), px(178.)));
        let shape = envelope_for_test(b.size);
        let shapes = surface_and_line(&shape.curve(), b, theme::text());
        let line = places(&shapes[1]);
        let handles = [
            Handle::Attack,
            Handle::Hold,
            Handle::Decay,
            Handle::Sustain,
            Handle::Release,
        ];
        for handle in handles {
            let dot = shape.position(handle);
            let far = line.iter().map(|at| (*at - dot).magnitude());
            let nearest = far.fold(f64::MAX, f64::min);
            assert!(nearest < 2.5, "{handle:?} is {nearest} away");
        }
    }
}
