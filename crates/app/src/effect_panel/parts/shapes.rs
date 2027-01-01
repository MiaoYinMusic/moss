//! The shapes of an LFO, as points that a hand can move and as a line in a picture.

use super::super::Pos;
use super::*;
use gpui::point;
use moss_project_session::wave_synth::LfoPoint;

/// The place in the menu of the shape that is new in each cycle.
pub(in crate::effect_panel) const RANDOM: usize = 5;
/// Where that one stands as long as no note has drawn a level, in percent.
pub(in crate::effect_panel) const UNKNOWN: f64 = 50.;
/// A line that is bent so far holds its level and then jumps.
const HOLDS: f64 = 100.;

/// New points at these times, with their levels and curves.
pub(in crate::effect_panel) fn new_points(
    points: impl IntoIterator<Item = (f64, f64, f64)>,
) -> Vec<LfoPoint> {
    let point = |(time, level, curve)| LfoPoint {
        number: None,
        time,
        level,
        curve,
    };
    points.into_iter().map(point).collect()
}

pub(in crate::effect_panel) fn steps(levels: impl ExactSizeIterator<Item = f64>) -> Vec<LfoPoint> {
    let step = 100. / levels.len() as f64;
    let points = levels.enumerate();
    new_points(points.map(|(n, level)| (n as f64 * step, level, HOLDS)))
}

/// A shape from the menu as points. Drawn has none here.
pub(in crate::effect_panel) fn from_menu(shape: usize) -> Vec<LfoPoint> {
    // This comes nearest to a quarter of a sine: within 3 % of the height.
    const ROUND: f64 = 43.;
    match shape {
        0 => new_points([
            (0., 50., ROUND),
            (25., 100., -ROUND),
            (50., 50., ROUND),
            (75., 0., -ROUND),
        ]),
        1 => new_points([(0., 0., 0.), (50., 100., 0.)]),
        2 => new_points([(0., 0., 0.), (100., 100., 0.)]),
        3 => new_points([(0., 100., 0.), (100., 0., 0.)]),
        4 => new_points([(0., 100., HOLDS), (50., 0., HOLDS)]),
        RANDOM => steps([UNKNOWN].into_iter()),
        _ => Vec::new(),
    }
}

/// Where a time and a level are in a picture, both in percent.
pub(in crate::effect_panel) fn place(field: Rect, time: f64, level: f64) -> Pos {
    let up = 1. - level as f32 * 0.01;
    let across = field.size.width * (time as f32 * 0.01);
    field.origin + point(across, field.size.height * up)
}

/// A shape from the left side of a picture to the right. `level` says how high it is at a time from
/// 0 to 1, in percent, and `jumps` are the times at which it may jump.
pub(in crate::effect_panel) fn line(
    field: Rect,
    jumps: impl IntoIterator<Item = f64>,
    level: impl Fn(f64) -> f64,
) -> Vec<Pos> {
    const STEPS: usize = 256;
    // On both sides of a jump there is a point, so that it stands upright.
    const SIDE: f64 = 1e-6;
    let jumps = jumps.into_iter().flat_map(|time| [time - SIDE, time]);
    let mut times: Vec<_> = (0..STEPS).map(|n| n as f64 / STEPS as f64).collect();
    // At its end a cycle would begin again.
    times.push(1. - SIDE);
    times.extend(jumps.filter(|time| (0. ..1.).contains(time)));
    times.sort_by(f64::total_cmp);
    let at = |time| place(field, 100. * time, level(time));
    times.into_iter().map(at).collect()
}
