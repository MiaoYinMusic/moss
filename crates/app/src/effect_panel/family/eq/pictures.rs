//! The axes, spectra and EQ responses drawn from the corner of the stage.

use super::plot::{self, BOTTOM, Curves, HEIGHT, LEFT, Line, Node, Plot, RIGHT, TOP, WIDTH, hz, x};
use super::sketch::{Ink, Sketch};
use super::{BANDS, color};
use super::{Frame, Pos, Rect, drawing, look, point, px, size};
use drawing::Shape;
use gpui::{Hsla, rgba};
use moss_effects::{EqChannels, EqCurve};
use std::collections::BTreeMap;

type Place = (f64, f64);

fn place(b: Rect, (x, y): Place) -> Pos {
    b.origin + point(px(x as f32), px(y as f32))
}

fn bounds(b: Rect) -> Rect {
    Rect::new(
        place(b, (LEFT, TOP)),
        size(px(WIDTH as f32), px(HEIGHT as f32)),
    )
}

fn frequencies() -> impl Iterator<Item = (u32, u32)> {
    [10, 100, 1000, 10_000]
        .into_iter()
        .flat_map(|decade| (1..=9).map(move |factor| (factor * decade, factor)))
        .filter(|&(hz, _)| (20..=20_000).contains(&hz))
}

fn levels(plot: Plot) -> impl Iterator<Item = f64> {
    [1., 0.5, 0., -0.5, -1.]
        .map(|part| part * plot.scale_db)
        .into_iter()
}

pub(super) fn grid(b: Rect, plot: Plot) -> Vec<Shape> {
    let horizontal = levels(plot).filter_map(|db| {
        let y = plot.y(db);
        let (width, ink) = if db == 0. {
            (1.2, 0xffffff4d)
        } else {
            (1., 0xffffff13)
        };
        axis(b, [(LEFT, y), (RIGHT, y)], width, rgba(ink).into())
    });
    let vertical = frequencies().filter_map(|(hz, factor)| {
        let x = x(f64::from(hz));
        let ink = if factor == 1 { 0xffffff28 } else { 0xffffff0c };
        axis(b, [(x, TOP), (x, BOTTOM)], 1., rgba(ink).into())
    });
    horizontal.chain(vertical).collect()
}

/// A word at one of the axes.
pub(super) struct Label {
    /// From the corner of the stage.
    pub at: Frame,
    pub says: String,
    pub is_main: bool,
    /// At the left, so it ends at the plot.
    pub is_level: bool,
}

pub(super) fn labels(plot: Plot) -> Vec<Label> {
    let vertical = levels(plot).map(|db| {
        // While the scale glides, a tenth is enough.
        let size = (db.abs() * 10.).round() / 10.;
        Label {
            at: (0., plot.y(db) as f32 - 8., 34., 16.),
            says: match db {
                0. => t!("{db} dB", db = 0),
                db if db < 0. => format!("−{size}"),
                _ => format!("+{size}"),
            },
            is_main: db == 0.,
            is_level: true,
        }
    });
    let horizontal = frequencies().filter(|(_, factor)| matches!(factor, 1 | 2 | 5));
    let horizontal = horizontal.map(|(hz, factor)| Label {
        at: (x(f64::from(hz)) as f32 - 24., 234., 48., 16.),
        says: match hz {
            1000.. => format!("{}k", hz / 1000),
            _ => hz.to_string(),
        },
        is_main: factor == 1,
        is_level: false,
    });
    vertical.chain(horizontal).collect()
}

fn axis(b: Rect, ends: [Place; 2], width: f32, ink: Hsla) -> Option<Shape> {
    drawing::straight(&ends.map(|at| place(b, at)), width, ink)
}

fn spectrum(db: &[f32]) -> impl Iterator<Item = Place> + '_ {
    let steps = db.len().saturating_sub(1).max(1) as f64;
    db.iter().enumerate().map(move |(i, &db)| {
        let y = TOP - HEIGHT * f64::from(db.clamp(-72., 0.)) / 72.;
        (LEFT + WIDTH * i as f64 / steps, y)
    })
}

fn brightness(is_live: bool) -> f32 {
    if is_live { 1. } else { 0.5 }
}

pub(super) fn before(b: Rect, db: &[f32], is_live: bool, on: bool) -> Vec<Shape> {
    // Where nothing is heard, there is no line along the foot of the plot.
    let below = |(x, y): Place| (x, if y < BOTTOM { y } else { BOTTOM + 1. });
    let points: Vec<_> = spectrum(db).map(below).collect();
    let mut shapes = Vec::new();
    let ink = look::signal(on, 0xc2cbcc).opacity(0.45 * brightness(is_live));
    stroke(&mut shapes, b, &points, 1., ink);
    shapes
}

pub(super) fn after(b: Rect, db: &[f32], is_live: bool, on: bool) -> Vec<Shape> {
    let points: Vec<_> = spectrum(db).map(|at| place(b, at)).collect();
    let opacity = brightness(is_live);
    let colors = [
        look::signal(on, 0x94df76).opacity(opacity * (85. / 255.)),
        look::signal(on, 0x49ab79).opacity(opacity * (18. / 255.)),
    ];
    drawing::shaded_below(&points, bounds(b), colors)
        .into_iter()
        .collect()
}

pub(super) fn bands(b: Rect, curves: &Curves, plot: Plot, chosen: usize, on: bool) -> Vec<Shape> {
    let mut shapes = Vec::new();
    let zero = plot.y(0.);
    for (i, band) in curves.bands.iter().enumerate() {
        let ink = color(i, on);
        let selected = chosen == i;
        if let Some(line) = curves.line(i) {
            let points: Vec<_> = line
                .iter()
                .map(|&(x, db)| place(b, (x, plot.y(db).clamp(TOP, BOTTOM))))
                .collect();
            let fill = if band.kind.is_cut() {
                let extents = points.iter().map(|at| f32::from(at.y - b.origin.y));
                let top = extents.clone().fold(zero as f32, f32::min);
                let foot = extents.fold(zero as f32, f32::max);
                let start = (zero as f32 - top) / (foot - top).max(1.);
                let fade = (BOTTOM as f32 - foot) / (BOTTOM - zero) as f32;
                let opacity = if selected { 0.17 } else { 0.09 };
                gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(ink.opacity(opacity), start),
                    gpui::linear_color_stop(ink.opacity(opacity * fade), 1.),
                )
            } else {
                ink.opacity(if selected { 0.31 } else { 0.16 }).into()
            };
            shapes.extend(drawing::below(&points, place(b, (LEFT, zero)).y, fill));
        }
        if let Some(travel) = &band.travel {
            outline(&mut shapes, b, travel, plot, 1.3, ink.opacity(0.62));
        }
        if let Some(line) = curves.line(i).filter(|_| selected) {
            outline(&mut shapes, b, line, plot, 1.4, ink.opacity(0.85));
        }
    }
    shapes
}

fn outline(shapes: &mut Vec<Shape>, b: Rect, line: &Line, plot: Plot, width: f32, ink: Hsla) {
    for run in line.split(|&(_, db)| db.abs() < 0.15) {
        response(shapes, b, run, plot, width, ink);
    }
}

pub(super) fn sums(b: Rect, curves: &Curves, plot: Plot, on: bool) -> Vec<Shape> {
    let mut shapes = Vec::new();
    for (channels, line) in &curves.sums {
        if *channels == EqChannels::Stereo {
            response(&mut shapes, b, line, plot, 4.4, rgba(0x101614c4).into());
            response(
                &mut shapes,
                b,
                line,
                plot,
                2.25,
                look::signal(on, look::HELD_TEXT),
            );
        } else {
            response(&mut shapes, b, line, plot, 1.5, look::signal(on, 0xe4eeeb));
        }
    }
    shapes
}

pub(super) fn different(set: &Curves, heard: &Curves, channel: Option<EqChannels>) -> Vec<bool> {
    set.sums
        .iter()
        .map(|sum| channel.is_none_or(|channel| channel == sum.0) && !heard.sums.contains(sum))
        .collect()
}

/// The sums of the knobs, where a curve makes others of them.
pub(super) fn setting(b: Rect, set: &Curves, different: &[bool], plot: Plot) -> Vec<Shape> {
    let mut shapes = Vec::new();
    for ((_, line), &is_different) in set.sums.iter().zip(different) {
        if is_different {
            response(&mut shapes, b, line, plot, 1.4, gpui::white().opacity(0.55));
        }
    }
    shapes
}

pub(super) fn letters(curves: &Curves, plot: Plot) -> Vec<(Place, EqChannels)> {
    let nodes: [_; 8] = std::array::from_fn(|i| plot::place(&curves.values, &curves.set, i, plot));
    let mut letters: Vec<(Place, EqChannels)> = Vec::new();
    let sides = curves
        .sums
        .iter()
        .filter(|(channel, _)| *channel != EqChannels::Stereo);
    for (i, (channel, line)) in sides.enumerate() {
        let Some(band) = curves.bands.iter().find(|band| {
            band.channels == *channel && (band.line.is_some() || band.travel.is_some())
        }) else {
            continue;
        };
        let shift = if band.centre > 680. { -74. } else { 74. };
        let x = (band.centre + shift).clamp(55., 758.);
        let right = line.partition_point(|&(at, _)| at < x);
        let [(a, low), (b, high)] = [line[right - 1], line[right]];
        let db = low + (high - low) * ((x - a) / (b - a));
        let y = plot.y(db).clamp(TOP, BOTTOM);
        let side = if i.is_multiple_of(2) { 1. } else { -1. };
        let mut tries = (0..11).flat_map(|i| {
            let d = (16. + 18. * f64::from(i)) * side;
            [y + d, y - d]
        });
        if let Some(y) = tries.find(|&y| {
            (60. ..=218.).contains(&y)
                && nodes
                    .iter()
                    .all(|&(a, b)| (a - x).abs() >= 22. || (b - y).abs() >= 22.)
                && letters
                    .iter()
                    .all(|&((a, b), _)| (a - x).abs() >= 19. || (b - y).abs() >= 19.)
        }) {
            letters.push(((x, y), *channel));
        }
    }
    letters
}

pub(super) fn letter_discs(b: Rect, letters: &[(Place, EqChannels)]) -> Vec<Shape> {
    letters
        .iter()
        .filter_map(|&(at, _)| drawing::spot(place(b, at), 8., gpui::rgb(0x252a28)))
        .collect()
}

/// A line that leads to a point, or from it.
pub(super) fn stem(b: Rect, ends: [Place; 2], width: f32, ink: Hsla) -> Option<Shape> {
    let ends = ends.map(|(x, y)| (x.clamp(LEFT, RIGHT), y.clamp(TOP, BOTTOM)));
    (ends[0] != ends[1]).then(|| axis(b, ends, width, ink))?
}

pub(super) fn movement(b: Rect, at: Place, ink: Hsla) -> Option<Shape> {
    drawing::spot(place(b, at), 3.4, ink)
}

fn response(shapes: &mut Vec<Shape>, b: Rect, line: &[Place], plot: Plot, width: f32, ink: Hsla) {
    let points: Vec<_> = line.iter().map(|&(x, db)| (x, plot.y(db))).collect();
    stroke(shapes, b, &points, width, ink);
}

/// Intersect each segment with the plot height. An excursion outside it ends a run.
fn stroke(shapes: &mut Vec<Shape>, b: Rect, points: &[Place], width: f32, ink: Hsla) {
    let within = |y| (TOP..=BOTTOM).contains(&y);
    let cut = |(x, y): Place, (other_x, other_y): Place| {
        if within(y) {
            (x, y)
        } else {
            let edge = y.clamp(TOP, BOTTOM);
            (x + (other_x - x) * ((edge - y) / (other_y - y)), edge)
        }
    };
    let mut run = Vec::new();
    for pair in points.windows(2) {
        let (a, next) = (pair[0], pair[1]);
        if a.1.min(next.1) <= BOTTOM && a.1.max(next.1) >= TOP {
            let start = cut(a, next);
            let end = cut(next, a);
            if start != end {
                if run.last() != Some(&start) {
                    run.push(start);
                }
                run.push(end);
            }
        }
        if !within(next.1) {
            shapes.extend(stroke_run(b, &run, width, ink));
            run.clear();
        }
    }
    shapes.extend(stroke_run(b, &run, width, ink));
}

fn stroke_run(b: Rect, run: &[Place], width: f32, ink: Hsla) -> Option<Shape> {
    let points: Vec<_> = run.iter().map(|&at| place(b, at)).collect();
    drawing::straight(&points, width, ink).filter(|_| points.len() > 1)
}

pub(super) fn sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    let set = plot::curve(values, 48_000.);
    let heard = |i| plot::state(values, &set, i) == Node::Heard;
    let channel_of = |i: usize| EqChannels::of(plot::value(values, BANDS[i].channels));
    // In a single thumbnail, show the channel that gives a preset like Mono Bass its shape.
    let channel = (0..8)
        .filter(|&i| heard(i))
        .map(channel_of)
        .find(|&channel| channel != EqChannels::Stereo)
        .unwrap_or(EqChannels::Stereo);
    let centres = (0..8)
        .filter(|&i| heard(i))
        .map(|i| x(plot::value(values, BANDS[i].frequency)));
    let mut places: Vec<_> = plot::spaced(78).chain(centres).collect();
    places.sort_unstable_by(f64::total_cmp);
    places.dedup();
    let middle = (height / 2.).ceil();
    let draw = |curve: &EqCurve| {
        places
            .iter()
            .map(|&x| {
                let db = curve.sum(channel, hz(x)) as f32;
                let y = (middle - db * (height - 2.) / 24.).clamp(1., height - 1.);
                let x = 1. + (width - 2.) * ((x - LEFT) / WIDTH) as f32;
                (x, y)
            })
            .collect()
    };
    let mut sketch = Sketch::default().line(
        vec![(1., middle), (width - 1., middle)],
        1.,
        Ink::Own(0xffffff44),
    );
    let ranges = std::array::from_fn(|i| if heard(i) { set.range(i) } else { 0. });
    if ranges.iter().any(|&range| range != 0.) {
        sketch = sketch.line(draw(&set.moved(ranges)), 1.4, Ink::Own(0xacb6b79a));
    }
    sketch.line(draw(&set), 1.4, Ink::Front)
}
