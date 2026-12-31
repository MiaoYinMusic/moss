//! The small picture of a preset in its list.

use super::drawing::{Shape, curve, cycle_places, filled, straight};
use super::{Pos, Rect};
use gpui::{Canvas, Hsla, canvas, point, px, rgba};

/// The three colors of a small picture. The first is brighter for the preset that is loaded.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
pub(super) enum Ink {
    Front,
    Behind,
    /// One of the window's own, as 0xrrggbbaa.
    #[cfg_attr(all(not(test), feature = "capture"), expect(dead_code))]
    Own(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Line(f32),
    /// The same, with round corners.
    Wave(f32),
    Surface,
}

type Place = (f32, f32);

/// Made behind the window, so it has no shapes of the window yet. Places are in points from the
/// left and the top of the picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Sketch(Vec<(Form, Ink, Vec<Place>)>);

impl Sketch {
    /// A line that keeps its corners.
    #[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
    pub(super) fn line(self, places: Vec<Place>, width: f32, ink: Ink) -> Self {
        self.with(Form::Line(width), ink, places)
    }

    /// The surface inside of these places.
    #[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
    pub(super) fn surface(self, places: Vec<Place>, ink: Ink) -> Self {
        self.with(Form::Surface, ink, places)
    }

    /// One round of a sound across the whole picture, from -1 to 1.
    pub(super) fn wave(values: &[f32], (width, height): (f32, f32)) -> Self {
        let places = cycle_places(values).map(|(x, y)| (width * x, height * y));
        Self::default().with(Form::Wave(1.2), Ink::Front, places.collect())
    }

    fn with(mut self, form: Form, ink: Ink, places: Vec<Place>) -> Self {
        self.0.push((form, ink, places));
        self
    }

    fn shapes(&self, b: Rect, front: Hsla) -> Vec<Shape> {
        let shape = |(form, ink, places): &(Form, Ink, Vec<Place>)| {
            let points: Vec<Pos> = (places.iter())
                .map(|&(x, y)| b.origin + point(px(x), px(y)))
                .collect();
            let color = match *ink {
                Ink::Front => front,
                Ink::Behind => rgba(0xffffff46).into(),
                Ink::Own(color) => rgba(color).into(),
            };
            match *form {
                Form::Line(width) => straight(&points, width, color),
                Form::Wave(width) => curve(&points, width, color),
                Form::Surface => filled(&points, color),
            }
        };
        self.0.iter().filter_map(shape).collect()
    }

    pub(super) fn picture(&self, front: Hsla) -> Canvas<()> {
        let sketch = self.clone();
        canvas(
            |_, _, _| (),
            move |b: Rect, (), w, _| {
                for (path, color) in sketch.shapes(b, front) {
                    w.paint_path(path, color);
                }
            },
        )
    }

    #[cfg(test)]
    pub(super) fn places(&self) -> impl Iterator<Item = Place> {
        self.0.iter().flat_map(|(.., places)| places).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wave_fills_the_width_and_most_of_the_height() {
        let wave = Sketch::wave(&[0., 1., -1.], (40., 14.));
        let places: Vec<_> = wave.places().collect();
        let expected = [(0., 7.), (20., 1.12), (40., 12.88)];
        for (place, expected) in places.iter().zip(expected) {
            assert!((place.0 - expected.0).abs() < 0.001, "{places:?}");
            assert!((place.1 - expected.1).abs() < 0.001, "{places:?}");
        }
        assert_eq!(places.len(), 3);
    }

    #[test]
    fn only_the_front_of_a_small_picture_changes_when_its_preset_is_loaded() {
        let across = || vec![(0., 10.), (40., 10.)];
        let sketch = Sketch::default()
            .line(across(), 1., Ink::Behind)
            .surface(vec![(0., 0.), (9., 0.), (9., 9.)], Ink::Own(0xacb6b79a))
            .line(across(), 1.4, Ink::Front);
        let colors = |front: Hsla| {
            let shapes = sketch.shapes(Rect::default(), front);
            shapes
                .into_iter()
                .map(|(_, color)| color)
                .collect::<Vec<_>>()
        };
        let own = [0xffffff46, 0xacb6b79a].map(|color| Hsla::from(rgba(color)).into());
        for front in [gpui::white(), gpui::black()] {
            assert_eq!(colors(front), [own[0], own[1], front.into()]);
        }
    }
}
