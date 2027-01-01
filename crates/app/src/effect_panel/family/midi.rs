//! What the windows of the MIDI effects stand on: the paper of their pictures, their greens, and
//! the word with the keys that are played.

use super::*;
use drawing::{Shape, on_edges, rounded, straight, whole};
use gpui::{Background, FontWeight, rgb};
use look::INK;
use parts::strikes::State;

#[cfg(any(test, feature = "capture"))]
pub(super) mod bench;
#[cfg(all(feature = "offscreen", feature = "capture"))]
pub(super) mod cost;
#[cfg(test)]
pub(super) mod desk;

pub(super) const TEAL: u32 = 0x49ab79;
pub(super) const PALE: u32 = 0xc1f49a;
/// A line of a scale, and each that counts more.
pub(super) const GRID: u32 = 0xffffff13;
pub(super) const STRONG: u32 = 0xffffff29;

/// From soft to loud, or from the first step to the last.
pub(super) fn between_greens(part: f32, on: bool) -> Hsla {
    let mixed = crate::widgets::mix(rgb(TEAL), rgb(PALE), part.clamp(0., 1.));
    look::signal(on, u32::from(mixed) >> 8)
}

/// The points of the window in a picture at `at`, up to the right edge of what it may cover.
#[derive(Clone, Copy)]
pub(super) struct Sheet {
    origin: Pos,
    right: f32,
}

impl Sheet {
    pub fn new(b: Rect, at: Frame, right: f32) -> Self {
        let origin = b.origin - point(px(at.0), px(at.1));
        Self { origin, right }
    }

    pub fn at(self, x: f32, y: f32) -> Pos {
        self.origin + point(px(x), px(y))
    }

    pub fn rect(self, (x, y, w, h): Frame) -> Rect {
        Rect::new(self.at(x, y), size(px(w), px(h)))
    }

    /// Only what of a block lies in front of the right edge, and never less than one pixel of a
    /// display that has one for a point.
    pub fn in_sight(self, (x, y, w, h): Frame) -> Option<Frame> {
        let w = w.min(self.right - x);
        (w > 0. && h > 0.).then(|| (x.min(self.right - 1.), y, w.max(1.), h.max(1.)))
    }

    pub fn block(self, frame: Frame, radius: f32, color: impl Into<Background>) -> Option<Shape> {
        let b = on_edges(self.rect(self.in_sight(frame)?));
        let radius = px(radius).min(b.size.width * 0.5).min(b.size.height * 0.5);
        rounded(b, radius, color)
    }

    /// A block that has to be as thick as others at another height, such as a note.
    pub fn bar(self, frame: Frame, radius: f32, color: impl Into<Background>) -> Option<Shape> {
        let frame = self.in_sight(frame)?;
        let mut b = on_edges(self.rect(frame));
        b.size.height = whole(px(frame.3));
        rounded(b, px(radius).min(b.size.height * 0.5), color)
    }

    /// From one height to another, in the middle of a pixel also where a point has only one.
    pub fn upright(
        self,
        x: f32,
        [top, bottom]: [f32; 2],
        color: impl Into<Background>,
    ) -> Option<Shape> {
        let x = x.round() + 0.5;
        self.line(&[(x, top), (x, bottom)], 1., color)
    }

    pub fn line(
        self,
        points: &[(f32, f32)],
        width: f32,
        color: impl Into<Background>,
    ) -> Option<Shape> {
        if points.iter().any(|(x, _)| *x > self.right + 1.) {
            return None;
        }
        let points: Vec<_> = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        straight(&points, width, color)
    }
}

/// "Playing C3 E3 G3 +2": what the keys are, and as many of them as `width` and `most` let.
pub(super) fn says_keys(state: State, keys: &[u8], width: f32, most: usize) -> Div {
    // A letter of 11 points, and the gap behind a name.
    const LETTER: f32 = 7.5;
    const GAP: f32 = 5.;
    let word = state.word();
    let of_word = |letter: char| if letter.is_ascii() { 6.2 } else { 11.5 };
    let mut room = width - word.chars().map(of_word).sum::<f32>() - 8.;
    let names: Vec<_> = (keys.iter())
        .map(|key| parts::notes::key_name(*key))
        .collect();
    let wide = |name: &String| name.chars().count() as f32 * LETTER + GAP;
    let all: f32 = names.iter().map(wide).sum();
    if all > room || names.len() > most {
        room -= 3. * LETTER;
    }
    let fits = names.iter().take(most).take_while(|name| {
        room -= wide(name);
        room >= -GAP
    });
    let mut said: Vec<_> = fits.cloned().collect();
    if said.len() < names.len() {
        said.push(format!("+{}", names.len() - said.len()));
    }
    let keys = said.into_iter().map(|name| div().flex_none().child(name));
    let keys = div()
        .flex()
        .gap(px(GAP))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(INK))
        .debug_selector(|| "keys-in".into())
        .children(keys);
    div()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.))
        .whitespace_nowrap()
        .text_size(px(11.))
        .child(look::word(word).flex_none())
        .child(keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use drawing::{made_for, places};

    /// From where to where it goes across, and from where to where down, in pixels.
    fn edges(shape: &Shape, scale: f32) -> [[f32; 2]; 2] {
        let corners = places(shape);
        let ends = |axis: fn(&Pos) -> Pixels| {
            let all = corners.iter().map(|at| f32::from(axis(at)) * scale);
            [
                all.clone().fold(f32::MAX, f32::min),
                all.fold(f32::MIN, f32::max),
            ]
        };
        [ends(|at| at.x), ends(|at| at.y)]
    }

    #[test]
    fn blocks_still_meet_on_whole_pixels_and_bars_are_equally_thick() {
        for scale in [1., 1.25, 1.5, 1.75] {
            for n in 0..200_u16 {
                // Places that a number holds without rounding.
                let n = f32::from(n) / 64.;
                let b = Rect::new(point(px(n * 7.), px(n * 13.)), size(px(90.), px(60.)));
                let sheet = Sheet::new(b, (0., 0., 90., 60.), 90.);
                let (x, y, w) = (5.25 + n * 11., 6.25 + n * 6., 1. + n * 8.);
                for h in [0.25, 1., 1.25, 3.5] {
                    let white = rgb(0xffffff);
                    let seen = |make: &dyn Fn() -> Option<Shape>| {
                        edges(&made_for(scale, make).unwrap(), scale)
                    };
                    let this = seen(&|| sheet.block((x, y, w, h), 0., white));
                    let beside = seen(&|| sheet.block((x + w, y, 1., h), 0., white));
                    let below = seen(&|| sheet.block((x, y + h.max(1.), w, 9.), 0., white));
                    let bar = seen(&|| sheet.bar((x, y, w, h), 0., white));
                    for [from, to] in [this, beside, below, bar].as_flattened() {
                        let off = (from - from.round()).abs().max((to - to.round()).abs());
                        assert!(off < 0.01 && to - from > 0.99, "{from} to {to} at {scale}");
                    }
                    assert!(
                        (this[0][1] - beside[0][0]).abs() < 0.01,
                        "{this:?}, {beside:?}"
                    );
                    assert!(
                        (this[1][1] - below[1][0]).abs() < 0.01,
                        "{this:?}, {below:?}"
                    );
                    let thick = (h.max(1.) * scale).round();
                    assert!((bar[1][1] - bar[1][0] - thick).abs() < 0.01, "{bar:?}");
                }
            }
        }
    }
}
