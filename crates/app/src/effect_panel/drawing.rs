//! The lines and surfaces of the pictures in the windows of Moss's own devices, and the pictures
//! that are kept.

use super::{Pos, Rect};
use crate::widgets::editor_paint::path;
use crate::widgets::parameters::around;
use crate::widgets::theme;
use gpui::{Background, Hsla, Path, PathBuilder, Pixels, Window, canvas, point, px, size};
use std::cell::Cell;
use std::collections::HashMap;
use std::hash::Hash;

/// A line or a surface of a picture.
pub(super) type Shape = (Path, Background);

thread_local! {
    /// Pixels for a point where the picture is seen that is made just now. No argument, because what
    /// draws a picture gets only its bounds.
    static SCALE: Cell<f32> = const { Cell::new(2.) };
}

/// Makes shapes for a display with so many pixels for a point. Level and upright lines lie on whole
/// pixels there, see [`whole`].
pub(super) fn made_for<T>(scale: f32, make: impl FnOnce() -> T) -> T {
    let before = SCALE.replace(scale);
    let made = make();
    SCALE.set(before);
    made
}

/// A width in whole pixels, and at least one, where a display has fewer than two for a point. A
/// line between two pixels would be twice as wide there and half as bright as one that fits. With
/// Retina nobody sees that, and everything stays as it is.
pub(super) fn whole(width: Pixels) -> Pixels {
    match SCALE.get() {
        scale if scale < 2. => px((f32::from(width) * scale).round().max(1.) / scale),
        _ => width,
    }
}

/// The edge of a pixel that is nearest to this place, on the same displays. GPUI rounds the corner
/// of each element like this.
pub(super) fn on_edge(at: Pixels) -> Pixels {
    match SCALE.get() {
        scale if scale < 2. => px((f32::from(at) * scale - 0.5).ceil() / scale),
        _ => at,
    }
}

/// The same surface between the edges of pixels, as GPUI draws an element there.
pub(super) fn on_edges(b: Rect) -> Rect {
    let place = |at: Pos| point(on_edge(at.x), on_edge(at.y));
    Rect::from_corners(place(b.origin), place(b.bottom_right()))
}

/// The middle of a line that is so wide, which [`whole`] has rounded: that of a pixel if the line
/// has an odd number of them. Between two it is the one above or left, as in the grips that stand
/// on a line.
fn middle(at: Pixels, width: Pixels) -> Pixels {
    match SCALE.get() {
        scale if scale < 2. && (f32::from(width) * scale).round() % 2. == 1. => {
            px(((f32::from(at) * scale).ceil() - 0.5) / scale)
        }
        _ => on_edge(at),
    }
}

/// The shapes of a picture, until something in it changes.
#[derive(Default)]
struct Picture {
    /// Where it is, pixels for a point there, and its numbers.
    of: Option<(Rect, f32, Vec<f64>)>,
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
        self.0.get(&key)?.of.as_ref().map(|(b, ..)| *b)
    }

    /// The numbers that a picture was made of.
    #[cfg(test)]
    pub(super) fn made_of(&self, key: K) -> Vec<f64> {
        self.0[&key].of.clone().unwrap().2
    }

    #[cfg(test)]
    pub(super) fn times_made(&self, key: K) -> usize {
        self.0.get(&key).map_or(0, |picture| picture.times_made)
    }

    #[cfg(test)]
    pub(super) fn shapes(&self, key: K) -> &[Shape] {
        &self.0[&key].shapes
    }

    /// Paints what is kept of a picture, and makes it again only if its bounds, its numbers or the
    /// display change.
    pub(super) fn paint(
        &mut self,
        key: K,
        b: Rect,
        of: Vec<f64>,
        w: &mut Window,
        make: impl FnOnce() -> Vec<Shape>,
    ) {
        let mut kept = self.0.remove(&key).unwrap_or_default();
        let scale = w.scale_factor();
        let of = Some((b, scale, of));
        if kept.of != of {
            kept.shapes = made_for(scale, make);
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

/// A line that keeps its corners. If it is level or upright, its edges are those of pixels.
pub(super) fn straight(points: &[Pos], width: f32, color: impl Into<Background>) -> Option<Shape> {
    let (first, rest) = points.split_first()?;
    let is_level = rest.iter().all(|point| point.y == first.y);
    let is_upright = rest.iter().all(|point| point.x == first.x);
    let mut width = px(width);
    if is_level || is_upright {
        width = whole(width);
    }
    let place = |at: &Pos| match (is_level, is_upright) {
        (true, _) => point(at.x, middle(at.y, width)),
        (_, true) => point(middle(at.x, width), at.y),
        _ => *at,
    };
    let mut line = PathBuilder::stroke(width);
    line.move_to(place(first));
    rest.iter().for_each(|point| line.line_to(place(point)));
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

/// The same with a dark ring around it, so it stands out from the lines that it lies on.
pub(super) fn ringed_spot(
    at: Pos,
    radius: f32,
    ring: f32,
    color: impl Into<Background>,
) -> Vec<Shape> {
    let under = spot(at, radius + ring, gpui::rgb(0x101213));
    under.into_iter().chain(spot(at, radius, color)).collect()
}

/// A surface with round corners that can be kept with the rest of the picture.
pub(super) fn rounded(b: Rect, radius: Pixels, color: impl Into<Background>) -> Option<Shape> {
    let mut path = PathBuilder::fill();
    rounded_contour(&mut path, b, radius);
    Some((path.build().ok()?, color.into()))
}

/// The line around one, inside of its bounds. Its sides lie on whole pixels.
pub(super) fn rounded_line(
    b: Rect,
    radius: f32,
    width: f32,
    color: impl Into<Background>,
) -> Option<Shape> {
    let width = whole(px(width));
    let mut path = PathBuilder::stroke(width);
    let half = width * 0.5;
    rounded_contour(&mut path, on_edges(b).inset(half), px(radius) - half);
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

/// A level or upright line with an edge on both sides, each as wide as the line. So the line stays
/// in the middle of them on every display while it moves.
pub(super) fn edged(
    points: &[Pos],
    width: f32,
    edge: impl Into<Background>,
    color: impl Into<Background>,
) -> Vec<Shape> {
    let width = f32::from(whole(px(width)));
    let edge = straight(points, 3. * width, edge);
    let line = straight(points, width, color);
    edge.into_iter().chain(line).collect()
}

/// Where the pieces of a shape begin. GPUI shows them only as a text.
#[cfg(test)]
pub(super) fn places(shape: &Shape) -> Vec<Pos> {
    let text = format!("{:?}", shape.0);
    let pieces = text.split("p0: Point { x: ").skip(1);
    let place = |piece: &str| {
        let (x, rest) = piece.split_once(", y: ")?;
        let (y, _) = rest.split_once(' ')?;
        Some(point(px(x.parse().ok()?), px(y.parse().ok()?)))
    };
    pieces.filter_map(place).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::wave::envelope_for_test;
    use crate::widgets::envelope::Handle;
    use gpui::{Styled as _, VisualContext as _};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// What one sees of a line with these ends and this width on a display with this scale, in its
    /// pixels: its edges across its way.
    fn edges(ends: [(f32, f32); 2], width: f32, scale: f32) -> [f32; 2] {
        let points = ends.map(|(x, y)| point(px(x), px(y)));
        let shape = made_for(scale, || straight(&points, width, theme::text())).unwrap();
        edges_of(&shape, ends[0].1 == ends[1].1, scale)
    }

    fn edges_of(shape: &Shape, is_level: bool, scale: f32) -> [f32; 2] {
        let across = places(shape).into_iter();
        let across = across.map(|at| f32::from(if is_level { at.y } else { at.x }) * scale);
        [
            across.clone().fold(f32::MAX, f32::min),
            across.fold(0., f32::max),
        ]
    }

    #[test]
    fn a_level_or_upright_line_lies_on_whole_pixels_where_one_sees_it() {
        for scale in [1., 1.1, 1.25, 1.5, 1.75] {
            for step in 0..400_u16 {
                let at = 30. + 0.037 * f32::from(step);
                for width in [0.9, 1., 1.2, 1.35, 1.6, 2.5] {
                    for ends in [[(10., at), (90., at)], [(at, 10.), (at, 90.)]] {
                        let [from, to] = edges(ends, width, scale);
                        for edge in [from, to] {
                            let off = (edge - edge.round()).abs();
                            assert!(off < 0.01, "{width} at {at}, {scale}: {from} to {to}");
                        }
                        let wide = (width * scale).round();
                        assert!((to - from - wide).abs() < 0.01, "{width} at {at}, {scale}");
                        let off = (0.5 * (from + to) - at * scale).abs();
                        assert!(off < 0.51, "{width} at {at}, {scale}: {off} beside");
                    }
                }
            }
        }
    }

    #[test]
    fn the_straight_sides_of_a_rounded_line_lie_on_whole_pixels() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for step in 0..40 {
                let at = 10. + 0.037 * step as f32;
                let b = Rect::new(point(px(at), px(at + 0.3)), size(px(40.2), px(25.7)));
                for width in [0.9, 1., 1.25, 2.] {
                    let shape =
                        made_for(scale, || rounded_line(b, 4., width, theme::text())).unwrap();
                    let thick = width * scale;
                    let thick = if scale < 2. {
                        thick.round().max(1.)
                    } else {
                        thick
                    };
                    let place = |at: Pixels| {
                        let at = f32::from(at) * scale;
                        if scale < 2. { (at - 0.5).ceil() } else { at }
                    };
                    let corners = places(&shape);
                    for (level, edges) in [
                        (true, [b.top(), b.bottom()]),
                        (false, [b.left(), b.right()]),
                    ] {
                        let [from, to] = edges.map(place);
                        let outer = edges_of(&shape, level, scale);
                        assert!((outer[0] - from).abs() < 0.01, "{at}, {width}, {scale}");
                        assert!((outer[1] - to).abs() < 0.01, "{at}, {width}, {scale}");
                        for inner in [from + thick, to - thick] {
                            let has_edge = corners.iter().any(|p| {
                                let across = if level { p.y } else { p.x };
                                (f32::from(across) * scale - inner).abs() < 0.01
                            });
                            assert!(has_edge, "{inner} at {at}, {width}, {scale}");
                        }
                    }
                }
            }
        }
    }

    /// Somebody moves the window from a display with Retina to one without, and back.
    #[gpui::test]
    fn a_picture_is_made_again_for_another_display(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let window = cx.window_handle();
        let kept = Rc::new(RefCell::new(Kept::default()));
        for (scale, times) in [(2., 1), (2., 1), (1., 2), (1., 2), (2., 3)] {
            cx.simulate_window_scale_factor_change(window, scale);
            let room = size(px(40.), px(20.)).map(gpui::AvailableSpace::Definite);
            let kept_here = kept.clone();
            cx.draw(Pos::default(), room, |_, _| {
                let paint = move |b: Rect, (), w: &mut Window, _: &mut gpui::App| {
                    let line = || straight(&[b.origin, b.top_right()], 1., theme::text());
                    let make = || line().into_iter().collect();
                    kept_here.borrow_mut().paint(0, b, Vec::new(), w, make);
                };
                canvas(|_, _, _| (), paint).size_full()
            });
            assert_eq!(kept.borrow().times_made(0), times, "at {scale}");
        }
    }

    /// A grip is an element five points thick, and GPUI rounds its edges by itself.
    #[test]
    fn a_line_goes_through_the_middle_of_its_grip() {
        for step in 0..100_u16 {
            let at = px(30. + 0.05 * f32::from(step));
            let grip = made_for(1., || [-2.5, 2.5].map(|by| on_edge(at + px(by))));
            let line = edges([(at.into(), 10.), (at.into(), 90.)], 1.2, 1.);
            let middle = |[from, to]: [f32; 2]| 0.5 * (from + to);
            assert_eq!(middle(line), middle(grip.map(f32::from)), "at {at}");
        }
    }

    /// The playhead of the Drums. Else its dark edge goes from one side to the other on its way.
    #[test]
    fn a_line_stays_in_the_middle_of_its_edge_while_it_moves() {
        for scale in [1., 1.1, 1.25, 1.5, 1.75, 2.] {
            for step in 0..100_u16 {
                let x = px(30. + 0.07 * f32::from(step));
                let ends = [10., 90.].map(|y| point(x, px(y)));
                let line = || edged(&ends, 1.2, theme::text_dim(), theme::text());
                let both = made_for(scale, line);
                let [edge, line] = [0, 1].map(|n| edges_of(&both[n], false, scale));
                let [left, right] = [line[0] - edge[0], edge[1] - line[1]];
                assert!(
                    left > 0.9 && (left - right).abs() < 0.01,
                    "{left}, {right} at {x}, {scale}"
                );
            }
        }
    }

    #[test]
    fn with_retina_a_line_stays_where_it_is() {
        for scale in [2., 2.5, 3.] {
            let [from, to] = edges([(10., 30.3), (90., 30.3)], 1.2, scale);
            assert!((from / scale - 29.7).abs() < 1e-3 && (to / scale - 30.9).abs() < 1e-3);
        }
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
