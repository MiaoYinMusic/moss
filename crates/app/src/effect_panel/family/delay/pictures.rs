//! What is drawn of a Delay: the walls of its echoes on the stage, and the small picture of its
//! Character.

use super::super::space::{OLD, PALE, TEAL, line, place, shapes};
use super::walls::{EDGE, Outline, Own, START, View, Walls, decibels, ruler};
use super::*;
use drawing::{Shape, filled, straight};
use gpui::{Background, linear_color_stop, linear_gradient};
use look::{SILVER, signal};

type Point = (f32, f32);

/// A line or a surface on the stage, in points from its corner.
pub(super) struct Stroke {
    pub points: Vec<Point>,
    /// Of a line.
    pub width: Option<f32>,
    ink: Ink,
}

#[derive(Clone, Copy)]
enum Ink {
    One(Hsla),
    /// The first color at one place and the second one at another, and the same on each line
    /// across the way between them.
    Between([Point; 2], [Hsla; 2]),
}

fn stroke(points: Vec<Point>, width: f32, ink: Ink) -> Stroke {
    Stroke {
        points,
        width: Some(width),
        ink,
    }
}

fn surface(points: Vec<Point>, ink: Ink) -> Stroke {
    Stroke {
        points,
        width: None,
        ink,
    }
}

impl Stroke {
    /// What the stage shows of it. `b` begins at the corner of the stage.
    fn shape(&self, b: Rect) -> Option<Shape> {
        let points = before_the_edge(&self.points, self.width.is_none());
        let color = self.ink.over(&points, self.width.unwrap_or(0.));
        let points: Vec<_> = points.into_iter().map(place(b)).collect();
        match self.width {
            Some(width) => straight(&points, width, color),
            None => filled(&points, color),
        }
    }
}

pub(super) fn drawn(b: Rect, strokes: &[Stroke]) -> Vec<Shape> {
    shapes(strokes.iter().map(|stroke| stroke.shape(b)))
}

/// The part of a line, or of the surface inside of it, that is left of the edge.
fn before_the_edge(points: &[Point], is_closed: bool) -> Vec<Point> {
    let edge = EDGE as f32;
    let is_in = |point: &Point| point.0 <= edge;
    if points.iter().all(is_in) {
        return points.to_vec();
    }
    let mut left = Vec::new();
    for (n, point) in points.iter().enumerate() {
        let before = match n {
            0 if is_closed => points.last(),
            0 => None,
            n => points.get(n - 1),
        };
        if let Some(before) = before.filter(|before| is_in(before) != is_in(point)) {
            let way = (edge - before.0) / (point.0 - before.0);
            left.push((edge, before.1 + (point.1 - before.1) * way));
        }
        if is_in(point) {
            left.push(*point);
        }
    }
    left
}

impl Ink {
    /// GPUI spreads two colors over the bounds of a path, and turns their way with its sides.
    fn over(self, points: &[Point], width: f32) -> Background {
        let ([from, to], colors) = match self {
            Self::One(color) => return color.into(),
            Self::Between(ends, colors) => (ends, colors),
        };
        let bounds = |of: fn(&Point) -> f32| {
            let all = points.iter().map(of);
            let (least, most) = (
                all.clone().fold(f32::MAX, f32::min),
                all.fold(f32::MIN, f32::max),
            );
            ((least + most) / 2., (most - least + width).max(0.01))
        };
        let (x, wide) = bounds(|point| point.0);
        let (y, high) = bounds(|point| point.1);
        let way = (to.0 - from.0, to.1 - from.1);
        let long = way.0.hypot(way.1).max(0.01);
        let way = (way.0 / long, way.1 / long);
        // The longer side counts, and along it the way keeps its length.
        let turned = match wide > high {
            true => (way.0, way.1 * wide / high),
            false => (way.0 * high / wide, way.1),
        };
        let angle = turned.1.atan2(turned.0).to_degrees() + 90.;
        let extent = if way.0.abs() > way.1.abs() {
            wide
        } else {
            high
        };
        let part = |at: Point| ((at.0 - x) * way.0 + (at.1 - y) * way.1) / extent + 0.5;
        linear_gradient(
            angle,
            linear_color_stop(colors[0], part(from)),
            linear_color_stop(colors[1], part(to)),
        )
    }
}

/// In the middle of a pixel, so that a thin line stays sharp on each display.
fn sharp(at: f64) -> f32 {
    at.floor() as f32 + 0.5
}

/// The floor of each lane and the ruler. `bar` is the length of a bar in quarters.
pub(super) fn ground(walls: &Walls, view: View, bar: f64) -> Vec<Stroke> {
    let (lean, back) = (view.lean(walls), view.back());
    let white = |strength| Ink::One(gpui::white().opacity(strength));
    let grid = white(0.075);
    let (start, edge) = (START as f32, EDGE as f32);
    let marks = ruler(walls, view, bar);
    let mut all = Vec::new();
    for mark in &marks {
        let x = sharp(view.x(mark.ms));
        if mark.ms > 0. {
            let ink = if mark.is_main { white(0.125) } else { grid };
            all.push(stroke(vec![(x, 56.), (x, 181.)], 1., ink));
        }
        all.push(stroke(vec![(x, 183.), (x, 187.)], 1., white(0.26)));
    }
    for &side in view.floors() {
        let floor = view.floor(side);
        let (front, behind) = (sharp(floor), sharp(floor - back));
        all.push(stroke(vec![(start, front), (edge, front)], 1., white(0.22)));
        let from = (START + lean) as f32;
        all.push(stroke(vec![(from, behind), (edge, behind)], 1., grid));
        for mark in &marks {
            let x = view.x(mark.ms);
            let ends = [(x, floor), (x + lean, floor - back)];
            all.push(stroke(
                ends.map(|(x, y)| (x as f32, y as f32)).into(),
                1.,
                grid,
            ));
        }
    }
    all
}

/// How high the bar of the dry sound is.
pub(super) fn dry_height(dry: f64, view: View) -> f64 {
    view.height() * (1. + decibels(dry / 100.) / 60.).clamp(0., 1.)
}

/// The dry sound, at 0 on the ruler in each lane. As loud as a full one, in silver, or as it is
/// now, in white.
pub(super) fn dry(high: f64, view: View, color: impl Into<Hsla>) -> Vec<Stroke> {
    let color = color.into();
    let bar = |&side: &usize| {
        let floor = view.floor(side);
        let ends = [floor, floor - high].map(|y| (START as f32, y as f32));
        stroke(ends.into(), 2.5, Ink::One(color))
    };
    view.floors()
        .iter()
        .filter(|_| high > 0.)
        .map(bar)
        .collect()
}

/// The wall of one echo.
pub(super) struct Wall {
    /// Its place in [`Walls::echoes`].
    pub echo: usize,
    /// From 20 Hz in front to 20 kHz behind.
    pub edge: Vec<Point>,
    /// Where it stands on the floor: the ends of its edge.
    pub feet: [Point; 2],
    /// The lines on it, from below: how high they lie, from 0 to 1.
    pub inner: Vec<(f32, Vec<Point>)>,
    /// What Diffusion makes of it later, from the last one: how long after it in points, how high
    /// of 1, and its edge.
    after: Vec<(f32, f32, Vec<Point>)>,
    /// So few points are left that these have no surface.
    is_thin: bool,
    /// The points from the ground to its highest edge.
    pub peak: f32,
    /// From 0 to 1, darker with each round.
    pub bright: f32,
}

/// So many points have all strokes on the stage together at most.
pub(super) const MOST_POINTS: usize = 5000;
/// And so many of them can move while it sounds.
const MOST_MOVING: usize = 4500;
/// For the other pictures of the window, and for the bars, the dot and the strip that move.
const OTHERS: usize = 260;

/// The walls of all echoes that one sees. What comes across from the other side stands first,
/// behind the own ones. `taken` points are in the other pictures of the stage.
pub(super) fn walls(walls: &Walls, view: View, taken: usize) -> Vec<Wall> {
    let lean = view.lean(walls);
    let share = walls.share();
    let echoes = walls.echoes.iter().enumerate();
    let mut seen: Vec<_> = echoes
        .filter(|(_, echo)| view.sides(walls).contains(&echo.side) && view.x(echo.ms) <= EDGE)
        .map(|(n, echo)| (n, echo, walls.is_own(echo)))
        .collect();
    seen.sort_by_key(|(_, echo, is_own)| (echo.side, *is_own));
    let each = |most: usize| most / seen.len().max(1);
    let budget = each(MOST_POINTS.saturating_sub(taken + OTHERS));
    let moving = each(MOST_MOVING - OTHERS);

    let wall = |&(n, echo, is_own): &(usize, &moss_effects::Echo, bool)| {
        let outline = view.outline(lean, [echo.low_hz, echo.high_hz]);
        let (x, floor) = (view.x(echo.ms), view.floor(echo.side));
        let points: Vec<_> = outline.of(echo.gain_db).collect();
        let at = |height: f64, after: f64| {
            let point = |&(depth, ground, wall): &(f64, f64, f64)| {
                let x = x + after + lean * depth;
                (x as f32, (floor - ground - height * wall) as f32)
            };
            points.iter().map(point).collect::<Vec<_>>()
        };
        let peak = points.iter().map(|(.., wall)| *wall).fold(0., f64::max);
        if peak < 1. {
            return None;
        }
        let spread = echo.blur_ms * view.speed;
        let count = points.len();
        let wanted = match lean < 14. {
            true => 0,
            false => 12.min((peak / 4.) as usize).min((lean / 2.7) as usize),
        };
        let wash = match spread > 0. {
            true => ((spread / 10.) as usize + 3).clamp(3, 5),
            false => 0,
        };
        // Its edge, its surface, its light on the floor and the line behind are always there.
        let spare = budget.saturating_sub(2 * count + 8);
        let lines = spare / count;
        let copies = wash.min(if wanted > 0 { lines.div_ceil(2) } else { lines });
        let moving = (moving.saturating_sub(count + 6) / count).saturating_sub(1);
        let inner = wanted.min(lines - copies).min(moving);
        let after = (1..=copies).rev().filter_map(|n| {
            let way = n as f64 / copies as f64;
            let (after, level) = (spread * way, 1. - 0.78 * way);
            let is_seen = peak * level >= 1. && x + after <= EDGE;
            is_seen.then(|| (after as f32, level as f32, at(level, after)))
        });
        let before = walls.own[echo.side].iter();
        let before = before.filter(|own| own.ms < echo.ms - 1e-6).count();
        let darker = match walls.is_held {
            true => 1.,
            false => 0.42 + 0.58 * (-0.15 * before as f64).exp(),
        };
        let across = if is_own {
            1.
        } else {
            0.35 + 0.65 * (1. - share) / share
        };
        let (_, ground, _) = points[count - 1];
        Some(Wall {
            echo: n,
            edge: at(1., 0.),
            feet: [(x, floor), (x + lean, floor - ground)].map(|(x, y)| (x as f32, y as f32)),
            inner: (1..=inner)
                .map(|n| n as f64 / (inner + 1) as f64)
                .map(|height| (height as f32, at(height, 0.)))
                .collect(),
            after: after.collect(),
            is_thin: spare < inner * count + copies * (2 * count + 2),
            peak: peak as f32,
            bright: (across * darker) as f32,
        })
    };
    seen.iter().filter_map(wall).collect()
}

impl Wall {
    /// The surface below an edge that stands so many points after the wall.
    fn surface(&self, edge: &[Point], after: f32) -> Vec<Point> {
        let [front, back] = self.feet.map(|(x, y)| (x + after, y));
        edge.iter().copied().chain([back, front]).collect()
    }

    /// From the line that is so high above the floor down to it.
    fn fade(&self, after: f32, high: f32, colors: [Hsla; 2]) -> Ink {
        let [(x, floor), (end, behind)] = self.feet;
        let (lean, lift) = (end - x, floor - behind);
        let way = high * lean / (lean * lean + lift * lift);
        let foot = (x + after, floor);
        Ink::Between([(foot.0 - way * lift, floor - way * lean), foot], colors)
    }

    /// Two colors from 20 Hz to 20 kHz.
    fn along(&self, after: f32, colors: [Hsla; 2]) -> Ink {
        let ends = self.feet.map(|(x, _)| (x + after, 0.));
        Ink::Between(ends, colors)
    }

    /// As it stands there while nothing sounds. `between` are the points from one echo to the
    /// next.
    pub fn at_rest(&self, between: f32, on: bool) -> Vec<Stroke> {
        let color = |color, strength: f32| signal(on, color).opacity(strength);
        let [(x, floor), (end, behind)] = self.feet;
        let (lean, bright) = (end - x, self.bright);
        let mut all = Vec::new();
        for (after, level, edge) in &self.after {
            let strength = bright * (0.67 - 0.45 * (1. - level) / 0.78);
            if !self.is_thin {
                let light = [0.45, 0.].map(|light| color(0x55bf8c, light * strength));
                let ink = self.fade(*after, self.peak * level, light);
                all.push(surface(self.surface(edge, *after), ink));
            }
            let ink = [0xb0e888, 0x44aa88].map(|ink| color(ink, strength));
            all.push(stroke(edge.clone(), 1., self.along(*after, ink)));
        }
        let reach = (0.28 * between).min(12.);
        let light = [(0x96df86, 0.38), (0x42af81, 0.)];
        let light = light.map(|(ink, strength)| color(ink, strength * bright));
        let light = self.fade(reach, reach * (floor - behind) / lean, light);
        let floor = vec![
            (x, floor),
            (end, behind),
            (end + reach, behind),
            (x + reach, floor),
        ];
        all.push(surface(floor, light));
        let light = match lean < 14. {
            true => [0.45, 0.06],
            false => [0.35, 0.03],
        };
        let light = [
            color(0x65ca80, light[0] * bright),
            color(0x74cf72, light[1] * bright),
        ];
        all.push(surface(
            self.surface(&self.edge, 0.),
            self.fade(0., self.peak, light),
        ));
        let ink = |strength: f32| {
            let colors = [PALE, TEAL].map(|ink| color(ink, strength * bright));
            self.along(0., colors)
        };
        for (height, line) in &self.inner {
            all.push(stroke(line.clone(), 1.1, ink(0.16 + 0.78 * height)));
        }
        all.push(stroke(self.edge.clone(), 1.6, ink(1.)));
        let behind = self.edge.last().into_iter().chain([&self.feet[1]]);
        all.push(stroke(
            behind.copied().collect(),
            1.,
            Ink::One(color(TEAL, 0.5)),
        ));
        all
    }
}

impl Wall {
    /// What is added to that while its echo sounds, with a light from 0 to 1.
    fn lit(&self, between: f32, light: f32) -> Vec<Stroke> {
        let [(x, floor), (end, behind)] = self.feet;
        let lean = end - x;
        let color = |color: u32, strength: f32| Hsla::from(gpui::rgb(color)).opacity(strength);
        let reach = 1.6 * (0.28 * between).min(12.);
        let shine = [color(0xb8f78d, 0.46 * light), color(0x42af81, 0.)];
        let shine = self.fade(reach, reach * (floor - behind) / lean, shine);
        let ground = vec![
            (x, floor),
            (end, behind),
            (end + reach, behind),
            (x + reach, floor),
        ];
        // With a full light, the foot of the wall is at 55 %.
        let rest = if lean < 14. { 0.45 } else { 0.35 } * self.bright;
        let full = (0.55 - rest) / (1. - rest);
        let face = [color(0xa5f17a, full * light), color(0x51d498, 0.)];
        let face = self.fade(0., self.peak, face);
        let ink = |strength: f32| {
            let ends = [0xd7ffae, 0xa2efb4].map(|ink| color(ink, strength * light));
            self.along(0., ends)
        };
        let lines = self.inner.iter().map(|(height, line)| {
            let strength = 0.86 * (0.16 + 0.78 * height);
            stroke(line.clone(), 1.15, ink(strength))
        });
        let surfaces = [
            surface(ground, shine),
            surface(self.surface(&self.edge, 0.), face),
        ];
        let edge = stroke(self.edge.clone(), 2., ink(1.));
        surfaces.into_iter().chain(lines).chain([edge]).collect()
    }
}

/// From one echo to the next, in points.
fn between(walls: &Walls, view: View) -> f32 {
    let between = [0, 1].map(|side| walls.round(side).0);
    (between[0].min(between[1]) * view.speed) as f32
}

/// The light on the walls. `lights` has one from 0 to 1 for each of [`Walls::echoes`].
pub(super) fn light(walls: &Walls, view: View, all: &[Wall], lights: &[f32]) -> Vec<Stroke> {
    let between = between(walls, view);
    let lit = all.iter().map(|wall| (wall, lights[wall.echo]));
    let lit = lit.filter(|(_, light)| *light > 0.);
    lit.flat_map(|(wall, light)| wall.lit(between, light))
        .collect()
}

/// All walls while nothing sounds.
pub(super) fn at_rest(walls: &Walls, view: View, all: &[Wall], on: bool) -> Vec<Stroke> {
    let between = between(walls, view);
    all.iter()
        .flat_map(|wall| wall.at_rest(between, on))
        .collect()
}

/// The highest point of the wall of an echo, and its outline.
pub(super) fn crest(own: &Own, side: usize, walls: &Walls, view: View) -> (Point, Outline) {
    let lean = view.lean(walls);
    let outline = view.outline(lean, [own.low_hz, own.high_hz]);
    let (depth, high) = outline.top(own.gain_db);
    let at = (view.x(own.ms) + lean * depth, view.floor(side) - high);
    ((at.0 as f32, at.1 as f32), outline)
}

/// The tops of the echoes that a side has of its own, up to the first one behind the edge.
pub(super) fn tops(side: usize, walls: &Walls, view: View) -> Vec<Point> {
    let own = &walls.own[side];
    let seen = own.iter().filter(|own| view.x(own.ms) <= EDGE).count();
    let own = own.iter().take(seen + 1);
    own.map(|own| crest(own, side, walls, view).0).collect()
}

/// How the echoes fall: one line for each side over the tops of its own ones, paler at its end.
/// `other` are those of the press, or the ones that are set while a curve lets one hear these.
pub(super) fn falling(walls: &Walls, other: Option<&Walls>, view: View, on: bool) -> Vec<Stroke> {
    let mut all = Vec::new();
    for &side in view.sides(walls) {
        let line = tops(side, walls, view);
        let old = other.map_or(Vec::new(), |other| tops(side, other, view));
        if old.len() > 1 && old != line {
            all.push(stroke(old, 1.25, Ink::One(signal(on, OLD).opacity(0.72))));
        }
        let line = before_the_edge(&line, false);
        let (Some(first), Some(last)) = (line.first(), line.last()) else {
            continue;
        };
        let pale = signal(on, PALE);
        if walls.is_held {
            all.push(stroke(line, 2.2, Ink::One(pale)));
            continue;
        }
        let from = last.0 - (last.0 - first.0) / 3.;
        let Some(next) = line.iter().skip(1).position(|point| point.0 >= from) else {
            continue;
        };
        let (a, b) = (line[next], line[next + 1]);
        let way = (from - a.0) / (b.0 - a.0);
        let middle = (from, a.1 + (b.1 - a.1) * way);
        let bright = line[..=next].iter().copied().chain([middle]);
        all.push(stroke(bright.collect(), 2.2, Ink::One(pale)));
        let fades = [middle].into_iter().chain(line[next + 1..].iter().copied());
        let ink = Ink::Between([middle, (last.0, middle.1)], [pale, pale.opacity(0.5)]);
        all.push(stroke(fades.collect(), 2.2, ink));
    }
    all
}

/// The small picture of Character. At the left how the machine bends a sound, against a straight
/// line, and at the right one sway of Modulation. It is a sign and no measurement.
pub(super) fn character(b: Rect, [machine, drive, sway]: [f64; 3], on: bool) -> Vec<Shape> {
    let h = f32::from(b.size.height);
    let middle = h / 2.;
    let bias = if machine == ANALOG { 0.12 } else { 0. };
    let bent = |x: f64| x / (1. + x * x).sqrt();
    let curve = |x: f64| match machine {
        TAPE | ANALOG => bent(x * 10_f64.powf(drive / 20.) + bias) - bent(bias),
        _ => x,
    };
    let most = curve(1.).max(-curve(-1.));
    let bend = (0..=44).map(|n| {
        let way = f64::from(n) / 44.;
        let up = (curve(2. * way - 1.) / most) as f32;
        (4. + 40. * way as f32, middle - (middle - 3.) * up)
    });
    let sway = (0..=80).map(|n| on_the_sway(b, sway, n as f32 / 80.));
    let (bend, sway): (Vec<_>, Vec<_>) = (bend.collect(), sway.collect());
    let straight = signal(on, SILVER).opacity(0.6);
    shapes([
        look::ground(b),
        line(b, &[(4., h - 4.), (44., 4.)], 1., straight),
        line(b, &bend, 1.55, signal(on, PALE)),
        line(
            b,
            &[(49.5, 4.), (49.5, h - 4.)],
            1.,
            gpui::white().opacity(0.15),
        ),
        line(b, &sway, 1.45, signal(on, TEAL)),
    ])
}

/// How far the one turn of Modulation in that picture has come, from 0 to 1.
fn on_the_sway(b: Rect, sway: f64, way: f32) -> Point {
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let up = (sway / 100.) as f32 * (std::f32::consts::TAU * way).sin();
    (54. + (w - 58.) * way, h / 2. - (h / 2. - 3.) * up)
}

/// Where Modulation is now.
pub(super) fn sways(b: Rect, sway: f64, way: f32) -> Vec<Shape> {
    let at = place(b)(on_the_sway(b, sway, way));
    shapes([drawing::spot(at, 2.5, gpui::rgb(PALE))])
}

pub(super) fn count(strokes: &[Stroke]) -> usize {
    strokes.iter().map(|stroke| stroke.points.len()).sum()
}

/// So many points the stage needs besides the walls. The line of the press can be as long as the
/// one of now.
pub(super) fn beside(walls: &Walls, view: View, bar: f64) -> usize {
    count(&ground(walls, view, bar)) + 2 * count(&falling(walls, None, view, true))
}
