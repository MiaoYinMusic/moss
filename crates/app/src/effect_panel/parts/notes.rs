//! Shared keyboard pictures, hit testing and the grips for a key range.

// The Wave Synth uses the places. The example will use the new controls.
#![allow(dead_code)]

use super::{Frame, look, placed};
use crate::effect_panel::drawing::Shape;
use crate::effect_panel::{Pos, Rect};
use crate::widgets::parameters::{Handle, Movement, Parameters};
use gpui::{
    Div, Hsla, PathBuilder, Pixels, linear_color_stop, linear_gradient, point, prelude::*, px, rgb,
    size,
};

const EDGE: u32 = 0xe8eaea;
const OUTLINE: u32 = 0x3a3f41;
const STRIP_HEIGHT: f32 = 24.;

#[derive(Clone, Copy)]
pub(in crate::effect_panel) struct Keys {
    pub from: u8,
    pub count: u8,
}

#[derive(Default)]
pub(in crate::effect_panel) struct Marks {
    /// Keys outside are only outlines.
    pub range: Option<(u8, u8)>,
    /// Keys in a color of their own, sounding or pressed.
    pub lit: Vec<(u8, u32)>,
    pub dots: Vec<u8>,
    /// Under the pointer.
    pub over: Option<u8>,
    /// Where the arrow keys are.
    pub cursor: Option<u8>,
}

fn sharp(key: u8) -> bool {
    matches!(key % 12, 1 | 3 | 6 | 8 | 10)
}

impl Keys {
    /// In note order. Paint the sharps after the naturals so they lie above them.
    pub(in crate::effect_panel) fn places(self, b: Rect) -> impl Iterator<Item = (u8, bool, Rect)> {
        let end = (u16::from(self.from) + u16::from(self.count)).min(128) as u8;
        let keys = self.from..end;
        let naturals = keys.clone().filter(|&key| !sharp(key)).count().max(1);
        let width = b.size.width / naturals as f32;
        let mut before = 0;
        keys.filter_map(move |key| {
            let sharp = sharp(key);
            let left = b.left() + width * before as f32;
            before += usize::from(!sharp);
            let (x, wide, high) = if sharp {
                (left - width * 0.3, width * 0.6, b.size.height * 0.58)
            } else {
                (left, width - px(1.), b.size.height)
            };
            let rect = Rect::new(point(x, b.top()), size(wide, high)).intersect(&b);
            (rect.size.width > px(0.) && rect.size.height > px(0.)).then_some((key, sharp, rect))
        })
    }

    pub fn draw(self, b: Rect, marks: &Marks) -> Vec<Shape> {
        let mut shapes = Vec::new();
        for (sharps, default) in [(false, [0x5d6365, 0x484d4f]), (true, [0x1b1d1e, 0x101213])] {
            let mut faces = Vec::new();
            let mut outlines = None;
            let mut dots = None;
            let mut edges = None;
            for (key, _, rect) in self.places(b).filter(|&(_, sharp, _)| sharp == sharps) {
                if marks
                    .range
                    .is_some_and(|(lo, hi)| !(lo..=hi).contains(&key))
                {
                    edge(
                        outlines.get_or_insert_with(PathBuilder::fill),
                        rect,
                        px(0.75),
                    );
                } else {
                    let colors = marks
                        .lit
                        .iter()
                        .find(|&&(note, _)| note == key)
                        .map_or(default, |&(_, color)| [color; 2]);
                    face(&mut faces, rect, colors);
                }
                if marks.dots.contains(&key) {
                    dot(dots.get_or_insert_with(PathBuilder::fill), rect);
                }
                if marks.cursor == Some(key) || marks.over == Some(key) {
                    let width = if marks.cursor == Some(key) { 2. } else { 1. };
                    edge(edges.get_or_insert_with(PathBuilder::fill), rect, px(width));
                }
            }
            shapes.extend(fills(faces, true));
            shapes.extend(
                [(outlines, OUTLINE), (dots, EDGE), (edges, EDGE)]
                    .into_iter()
                    .filter_map(|(path, color)| filled(path?, [color; 2], true)),
            );
        }
        shapes
    }

    pub fn at(self, b: Rect, at: Pos) -> Option<(u8, f32)> {
        let (key, _, rect) = self
            .places(b)
            .filter(|&(_, _, rect)| rect.contains(&at))
            .max_by_key(|&(_, sharp, _)| sharp)?;
        Some((key, (at.y - rect.top()) / rect.size.height))
    }

    pub fn place(self, b: Rect, key: u8) -> Option<Rect> {
        self.places(b)
            .find_map(|(note, _, rect)| (note == key).then_some(rect))
    }

    pub fn strip(self, b: Rect, (lo, hi): (u8, u8), lit: &[u8], on: bool) -> Vec<Shape> {
        let b = Rect::new(
            b.origin,
            size(b.size.width, b.size.height.min(px(STRIP_HEIGHT))),
        );
        let mut shapes = Vec::new();
        for (sharps, outside, inside) in [
            (false, [0x242627, 0x17191a], [0x4f7a3a, 0x3c5c30]),
            (true, [0x101213; 2], [0x28441f, 0x192f16]),
        ] {
            let mut faces = Vec::new();
            for (key, _, rect) in self.places(b).filter(|&(_, sharp, _)| sharp == sharps) {
                let colors = if lit.contains(&key) {
                    [0xc1f49a, 0x8cc860]
                } else if (lo..=hi).contains(&key) {
                    inside
                } else {
                    outside
                };
                face(&mut faces, rect, colors);
            }
            shapes.extend(fills(faces, on));
        }
        shapes
    }
}

fn rectangle(path: &mut PathBuilder, b: Rect) {
    path.move_to(b.origin);
    path.line_to(b.top_right());
    path.line_to(b.bottom_right());
    path.line_to(b.bottom_left());
    path.close();
}

fn edge(path: &mut PathBuilder, b: Rect, width: Pixels) {
    // The inner contour cuts a hole in the fill and keeps the edge inside the key.
    rectangle(path, b);
    if b.size.width > width * 2. && b.size.height > width * 2. {
        rectangle(path, b.inset(width));
    }
}

fn dot(path: &mut PathBuilder, b: Rect) {
    let radius = px(1.5).min(b.size.width * 0.4).min(b.size.height * 0.2);
    let middle = point(b.center().x, b.top() + b.size.height * 0.75);
    let delta = point(radius, px(0.));
    let radii = point(radius, radius);
    path.move_to(middle - delta);
    path.arc_to(radii, px(0.), false, true, middle + delta);
    path.arc_to(radii, px(0.), false, true, middle - delta);
    path.close();
}

fn face(faces: &mut Vec<([u32; 2], PathBuilder)>, rect: Rect, colors: [u32; 2]) {
    if let Some((_, path)) = faces.iter_mut().find(|(existing, _)| *existing == colors) {
        rectangle(path, rect);
    } else {
        let mut path = PathBuilder::fill();
        rectangle(&mut path, rect);
        faces.push((colors, path));
    }
}

fn fills(faces: Vec<([u32; 2], PathBuilder)>, on: bool) -> impl Iterator<Item = Shape> {
    faces
        .into_iter()
        .filter_map(move |(colors, path)| filled(path, colors, on))
}

fn filled(path: PathBuilder, colors: [u32; 2], on: bool) -> Option<Shape> {
    let path = path.build().ok()?;
    let [top, bottom] = colors.map(|rgb_color| {
        let mut color = look::signal(on, rgb_color);
        if !on {
            // Keep the light and dark keys visible with the shared bypass tint.
            color.l = Hsla::from(rgb(rgb_color)).l;
        }
        color
    });
    let fill = if top == bottom {
        top.into()
    } else {
        linear_gradient(
            180.,
            linear_color_stop(top, 0.),
            linear_color_stop(bottom, 1.),
        )
    };
    Some((path, fill))
}

pub(in crate::effect_panel) fn range_grips(
    params: &Parameters,
    at: Frame,
    keys: Keys,
    ids: [u16; 2],
) -> Div {
    let height = at.3.min(STRIP_HEIGHT);
    let b = Rect::new(Pos::default(), size(px(at.2), px(height)));
    let places = ids.map(|id| keys.place(b, params.value(id).round() as u8));
    let close = match places {
        [Some(lo), Some(hi)] => (lo.center().x - hi.center().x).abs() < px(24.),
        _ => false,
    };
    let grips = ids.into_iter().zip(places).zip([-8., 8.]);
    placed(at).children(grips.filter_map(|((id, rect), offset)| {
        let x = rect?.center().x;
        // The two pictures meet at the middle, with room to press the center of each.
        let y = height * 0.5 + if close { offset } else { 0. };
        let grip = RangeGrip {
            id: [id],
            keys,
            b,
            x,
        };
        let target = look::grip().occlude();
        let area = placed((f32::from(x) - 12., y - 12., 24., 24.));
        Some(area.child(params.handle(target, grip)))
    }))
}

struct RangeGrip {
    id: [u16; 1],
    keys: Keys,
    b: Rect,
    x: Pixels,
}

impl Handle for RangeGrip {
    fn key(&self) -> String {
        format!("range-grip-{}", self.id[0])
    }

    fn ids(&self) -> &[u16] {
        &self.id
    }

    fn drag(&self) -> Box<Movement> {
        let (keys, b, x, [id]) = (self.keys, self.b, self.x, self.id);
        Box::new(move |params, _, travel, _| {
            let x = x + travel.x;
            let nearest = keys
                .places(b)
                .min_by_key(|&(_, _, rect)| (rect.center().x - x).abs());
            let Some((key, _, _)) = nearest else {
                return Vec::new();
            };
            vec![(id, params.parameter(id).clamp(f64::from(key)))]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(width: f32) -> Rect {
        Rect::new(point(px(13.), px(9.)), size(px(width), px(24.)))
    }

    #[test]
    fn hit_testing_prefers_sharps_and_measures_height_in_the_key() {
        let keys = Keys { from: 60, count: 3 };
        let b = bounds(40.);
        let sharp = keys.place(b, 61).unwrap();
        let x = sharp.left() + px(1.);
        let at = point(x, sharp.top() + sharp.size.height * 0.25);
        assert_eq!(keys.at(b, at).map(|(key, _)| key), Some(61));
        assert!((keys.at(b, at).unwrap().1 - 0.25).abs() < 1e-6);
        let at = point(x, b.top() + b.size.height * 0.75);
        assert_eq!(keys.at(b, at), Some((60, 0.75)));
    }

    #[test]
    fn every_key_center_hits_its_key_inside_the_keyboard() {
        let all = Keys {
            from: 0,
            count: 128,
        };
        let cropped = Keys { from: 61, count: 6 };
        for (keys, width) in [(all, 750.), (cropped, 60.)] {
            let b = bounds(width);
            for key in keys.from..keys.from + keys.count {
                let rect = keys.place(b, key).unwrap();
                assert!(rect.left() >= b.left() && rect.right() <= b.right());
                assert!(rect.top() >= b.top() && rect.bottom() <= b.bottom());
                let (hit, depth) = keys.at(b, rect.center()).unwrap();
                assert_eq!(hit, key);
                assert!((depth - 0.5).abs() < 1e-6);
            }
            assert_eq!(keys.at(b, point(b.left() - px(0.5), b.center().y)), None);
            assert_eq!(keys.at(b, point(b.right(), b.center().y)), None);
        }
    }

    #[test]
    fn a_strip_groups_colors_and_a_reversed_range_has_no_inside_keys() {
        let keys = Keys {
            from: 60,
            count: 12,
        };
        let b = bounds(140.);
        let lit = [60, 61];
        assert_eq!(keys.strip(b, (60, 65), &lit, true).len(), 6);
        let outside = keys.strip(b, (0, 0), &lit, true);
        let reversed = keys.strip(b, (65, 60), &lit, true);
        assert_eq!(outside.len(), 4);
        for (outside, reversed) in outside.iter().zip(reversed.iter()) {
            assert_eq!(outside.1, reversed.1);
            assert_eq!(format!("{:?}", outside.0), format!("{:?}", reversed.0));
        }
        assert_eq!(reversed.len(), outside.len());
    }
}
