//! Arcs around a knob for the sources that move it: how far each of them does, one arc outside the
//! other. A field of a number has lines below it instead.

use super::super::Pos;
use super::super::drawing::{Shape, curve, straight};
use super::*;
use gpui::{Hsla, point};

/// So many arcs have room around a knob.
const MOST: usize = 3;

/// Where a knob goes while a source goes from nothing to all, in its travel from 0 to 1. `amount`
/// is in percent of the travel, and `both` is for a source that moves around the knob.
pub(in crate::effect_panel) fn reach(unit: f32, amount: f64, both: bool) -> [f32; 2] {
    let amount = amount as f32 * 0.01;
    let from = if both { unit - 0.5 * amount } else { unit };
    [from, from + amount].map(|at| at.clamp(0., 1.))
}

/// Of all that move one knob, those that move it furthest, by their amount. They stand in the
/// order of their sources, so that an arc stays in its place while a hand turns its amount.
pub(in crate::effect_panel) fn furthest<T>(
    mut all: Vec<T>,
    amount: impl Fn(&T) -> f64,
    source: impl Fn(&T) -> usize,
) -> Vec<T> {
    all.sort_by(|a, b| amount(b).abs().total_cmp(&amount(a).abs()));
    all.truncate(MOST);
    all.sort_by_key(source);
    all
}

/// A field of a number is wider than it is high.
fn is_ring(b: Rect) -> bool {
    b.size.width == b.size.height
}

/// A place in the travel of the knob at `b`, on its arc with this number.
pub(in crate::effect_panel) fn place(b: Rect, unit: f32, n: usize) -> Pos {
    let away = 2. + 3. * n as f32;
    match is_ring(b) {
        true => around(b, unit, f32::from(b.size.width) * 0.5 + away),
        false => point(b.left() + b.size.width * unit, b.bottom() + px(away)),
    }
}

/// The points of an arc from one end to the other.
pub(in crate::effect_panel) fn line(b: Rect, [from, to]: [f32; 2], n: usize) -> Vec<Pos> {
    let steps = if is_ring(b) { 24 } else { 1 };
    let at = |i: usize| from + (to - from) * i as f32 / steps as f32;
    (0..=steps).map(|i| place(b, at(i), n)).collect()
}

pub(in crate::effect_panel) fn arc(
    b: Rect,
    reach: [f32; 2],
    n: usize,
    color: Hsla,
) -> Option<Shape> {
    let line = line(b, reach, n);
    match is_ring(b) {
        true => curve(&line, 2., color),
        false => straight(&line, 2., color),
    }
}

/// How far a place is from an arc.
pub(in crate::effect_panel) fn away(b: Rect, reach: [f32; 2], n: usize, at: Pos) -> f32 {
    let away = |on: &Pos| (*on - at).magnitude() as f32;
    let points = line(b, reach, n);
    points.iter().map(away).fold(f32::MAX, f32::min)
}
