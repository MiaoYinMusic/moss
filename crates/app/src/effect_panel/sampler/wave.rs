//! The wave of the sample that is open: its front with the softer notes behind it, the part that
//! loops, what lies outside of Start and End, and the axis.

use super::cuts::Slices;
use super::heard::Heard;
use super::*;
use crate::widgets::mix;
use drawing::{Shape, filled, shaded, straight};
use family::live::Picture;
use gpui::{FontWeight, Hsla, rgba};
use instrument::waveform::slices::Piece;
use instrument::waveform::{View, WIDTH, column};
use moss_project_session::SAMPLE_RATE as FRAMES;
use moss_project_session::sampler::{loop_gains, velocity_gain};
use parts::look::{GREEN, SILVER, signal};
use parts::notes::key_name;
use std::cell::RefCell;
use std::rc::Rc;

pub(super) const PALE: u32 = 0xc1f49a;
const FRONT: [u32; 2] = [0x35512f, 0x1b2c1c];
const LOOP: [u32; 2] = [0x4a7040, 0x2a4426];
/// Of any surface while the Sampler is off.
const STILL: [u32; 2] = [0x3b3f41, 0x1e2122];
const STILL_LOOP: [u32; 2] = [0x53585a, 0x2c3032];
const LOOP_EDGE: u32 = 0xd0fbaf;
const LOOP_BAR: u32 = 0x92cd79;
/// The softer notes, from the first behind the front to the last.
const SOFTER: [u32; 2] = [0xade47d, 0x48ab91];
const FADED: u32 = 0x53d6bd;
const NEW: u32 = 0x75e2c6;
const OFFSET: u32 = 0x86d9b7;
const AXIS: u32 = 0x626b69;
/// Of the slices that are not open.
const BORDERS: u32 = 0xabb7b5;
const COVER: u32 = 0x101213a6;

/// The left end of the wave, in the points of the window, and how wide it is.
pub(super) const LEFT: f32 = 31.;
pub(super) const WIDE: f32 = WIDTH as f32;
const COLUMNS: usize = WIDTH as usize;
const SOFTER_NOTES: usize = 11;
/// With fewer samples on a point, one sees each of them on a line.
const ON_A_LINE: f64 = 3.;

/// Where the wave begins and ends and where its axis is, from the top of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rows {
    pub top: f32,
    pub foot: f32,
    pub axis: f32,
}

impl Rows {
    pub fn of(layout: Layout) -> Self {
        let (top, foot, axis) = match is_low(layout) {
            true => (98., 210., 231.),
            false => (110., 348., 369.),
        };
        Self { top, foot, axis }
    }

    pub fn high(self) -> f32 {
        self.foot - self.top
    }

    pub fn frame(self) -> Frame {
        (LEFT, self.top, WIDE, self.high())
    }
}

/// Whether there is something to draw of it.
pub(super) fn is_here(view: &ZoneView) -> bool {
    view.samples.is_some() || view.peaks.is_some()
}

/// The line that a wave has at the top and at the foot, for each point of its width. All heights
/// are from the top of its picture.
#[derive(Debug, PartialEq)]
pub(super) struct Outline {
    pub front: Vec<f32>,
    /// None where each sample is on a line.
    pub back: Option<Vec<f32>>,
    softer: Vec<Vec<Spot>>,
    /// Where the sound is silent.
    pub mid: f32,
    /// How high the loudest sample stands above it, and how loud that one is.
    radius: f32,
    most: f32,
    is_calm: bool,
}

type Spot = (f32, f32);

impl Outline {
    /// `is_calm` takes the small teeth from a long sound. They come from where its swings fall
    /// between the points.
    pub fn of(view: &ZoneView, part: View, high: f32, velocity: f64, is_calm: bool) -> Self {
        let depth = high * 0.265 * (velocity * 0.01) as f32;
        let gain = |way: f32| velocity_gain(1. - f64::from(way) * 0.68, velocity) as f32;
        let ways = (1..=SOFTER_NOTES).map(|n| n as f32 / SOFTER_NOTES as f32);
        let ways = ways.filter(|_| depth > 0.);
        let some = |line: &dyn Fn(usize) -> f32| -> Vec<Spot> {
            let places = (0..=COLUMNS).step_by(3).chain([COLUMNS]);
            places.map(|n| (n as f32, line(n))).collect()
        };
        if let Some(samples) = &view.samples
            && part.span / WIDTH < ON_A_LINE
        {
            let heard = |n: usize| between_samples(samples, part.frame_at(n as f32));
            let values: Vec<_> = (0..=COLUMNS).map(heard).collect();
            let most = values.iter().fold(0.001_f32, |most, x| most.max(x.abs()));
            let mid = (high + depth) * 0.5;
            let radius = high - mid;
            let front = values.iter().map(|x| mid - radius * x / most);
            let front: Vec<_> = front.collect();
            let softer = ways.map(|way| {
                let line = |n: usize| mid - way * depth + (front[n] - mid) * gain(way);
                some(&line)
            });
            return Self {
                softer: softer.collect(),
                back: None,
                front,
                mid,
                radius,
                most,
                is_calm,
            };
        }
        let most_of = |side: &[f32]| side.iter().copied().fold(0., f32::max);
        let swings = swings(view, part, is_calm, 0..=COLUMNS as i32);
        let most = swings.iter().map(|side| most_of(side)).fold(1e-8, f32::max);
        let [highs, lows] = swings.map(|side| -> Vec<f32> {
            // So that one sees soft sounds too.
            side.iter().map(|x| (x / most).sqrt()).collect()
        });
        let (up, down) = (most_of(&highs), most_of(&lows));
        let (radius, mid) = match up + down {
            0. => (0., high * 0.5),
            both => {
                let radius = (high - depth) / both;
                (radius, high - radius * down)
            }
        };
        let softer = ways.map(|way| {
            let gain = gain(way).sqrt();
            let far = way * depth + radius * up * (1. - gain);
            let line = |n: usize| {
                let x = highs[n];
                mid - radius * x * gain - far * (x * 2.6).min(1.)
            };
            some(&line)
        });
        Self {
            softer: softer.collect(),
            front: highs.iter().map(|x| mid - radius * x).collect(),
            back: Some(lows.iter().map(|x| mid + radius * x).collect()),
            mid,
            radius,
            most,
            is_calm,
        }
    }

    /// The front between two places of its width, both of them with it.
    fn front(&self, from: f32, to: f32) -> Vec<Spot> {
        section(&self.front, from, to)
    }

    /// The surface between front and back there, in turn around it.
    fn around(&self, from: f32, to: f32) -> Option<Vec<Spot>> {
        let back = section(self.back.as_ref()?, from, to);
        let mut around = self.front(from, to);
        around.extend(back.into_iter().rev());
        Some(around)
    }
}

/// How far the sound swings up and down at these points of the width.
fn swings(
    view: &ZoneView,
    part: View,
    is_calm: bool,
    points: std::ops::RangeInclusive<i32>,
) -> [Vec<f32>; 2] {
    let step = part.span / WIDTH;
    let radius = match () {
        () if step < 20. => 0,
        () if is_calm => 4,
        () => 1,
    };
    let swing = |n: i32| {
        let middle = part.first + f64::from(n) * step;
        let (from, to) = (middle - step * 0.5, middle + step * 0.5);
        let is_inside = to > 0. && from < part.frames as f64;
        is_inside.then(|| column(view, from.max(0.), to))
    };
    let all: Vec<_> = (points.start() - radius..=points.end() + radius)
        .map(swing)
        .collect();
    let calm = |beside: &[Option<(f32, f32)>]| {
        let (mut sum, mut weight) = ([0.; 2], 0.);
        for (n, swing) in beside.iter().enumerate() {
            let Some((low, high)) = swing else { continue };
            let near = (radius + 1 - (n as i32 - radius).abs()) as f32;
            sum[0] += high * near;
            sum[1] -= low * near;
            weight += near;
        }
        sum.map(|sum| if weight > 0. { sum / weight } else { 0. })
    };
    let calm: Vec<_> = all.windows(2 * radius as usize + 1).map(calm).collect();
    [0, 1].map(|side| calm.iter().map(|swing| swing[side]).collect())
}

/// Both sides together, between two frames as on a straight line.
fn between_samples(samples: &[f32], frame: f64) -> f32 {
    let last = (samples.len() / 2).saturating_sub(1);
    let at = (frame.max(0.) as usize).min(last);
    let both = |n: usize| {
        let n = 2 * n.min(last);
        samples
            .get(n..n + 2)
            .map_or(0., |two| (two[0] + two[1]) / 2.)
    };
    let part = (frame - at as f64).clamp(0., 1.) as f32;
    both(at) + (both(at + 1) - both(at)) * part
}

/// How high an edge is between two of its points.
fn height(edge: &[f32], x: f32) -> f32 {
    let last = edge.len() - 1;
    let at = (x.max(0.) as usize).min(last);
    let next = edge[(at + 1).min(last)];
    edge[at] + (next - edge[at]) * (x - at as f32).clamp(0., 1.)
}

fn section(edge: &[f32], from: f32, to: f32) -> Vec<Spot> {
    let inside = from.floor() as usize + 1..to.ceil() as usize;
    let inside = inside.map(|n| (n as f32, edge[n]));
    let ends = [from, to].map(|x| (x, height(edge, x)));
    let all = ends[..1].iter().copied().chain(inside);
    all.chain(ends[1..].iter().copied()).collect()
}

/// What one sees of a stretch of the file, in points from the left end of the wave.
pub(super) fn seen(part: View, from: u64, to: u64) -> Option<(f32, f32)> {
    let ends = [from, to].map(|frame| part.along(frame as f64).clamp(0., WIDE));
    (ends[0] < ends[1]).then_some((ends[0], ends[1]))
}

/// Where a frame is, if one sees it.
pub(super) fn place_of(part: View, frame: f64) -> Option<f32> {
    let x = part.along(frame);
    (-0.01..=WIDE + 0.01).contains(&x).then_some(x)
}

/// The outline that was made last, and all that it was made of.
#[derive(Default)]
pub(super) struct Outlines(RefCell<Option<(Vec<f64>, Rc<Outline>)>>);

impl Outlines {
    pub fn of(&self, scene: &Scene) -> (Vec<f64>, Rc<Outline>) {
        let Scene { view, part, .. } = *scene;
        let is_calm = scene.mode == CLASSIC;
        let halves = [0, 6].map(|n| {
            let bytes = view.zone.file.0[n..n + 6].iter();
            bytes.fold(0., |sum, byte| sum * 256. + f64::from(*byte))
        });
        let of = vec![
            halves[0],
            halves[1],
            part.first,
            part.span,
            part.frames as f64,
            view.samples.as_ref().map_or(0., |all| all.len() as f64),
            view.peaks.as_ref().map_or(0., |all| all.frames() as f64),
            scene.velocity,
            f64::from(scene.rows.high()),
            f64::from(u8::from(is_calm)),
        ];
        let mut kept = self.0.borrow_mut();
        if let Some((known, outline)) = &*kept
            && *known == of
        {
            return (of, outline.clone());
        }
        let high = scene.rows.high();
        let outline = Rc::new(Outline::of(view, part, high, scene.velocity, is_calm));
        *kept = Some((of.clone(), outline.clone()));
        (of, outline)
    }
}

/// The sample as the hand has it now, and how one looks at it.
pub(super) struct Scene<'a> {
    /// In the mode Slice, the slice that is open.
    pub view: &'a ZoneView,
    /// What one hears of the file.
    pub ends: (u64, u64),
    /// Only in the mode Slice.
    pub slices: Option<&'a Slices>,
    pub part: View,
    pub rows: Rows,
    pub mode: f64,
    pub velocity: f64,
    /// In percent.
    pub offset: f64,
    pub is_on: bool,
}

impl Scene<'_> {
    /// The wave, its loop and what lies around it.
    pub fn pictures(&self, outlines: &Outlines, heard: &Heard) -> Vec<Picture> {
        let (of, outline) = outlines.of(self);
        let mut all = vec![
            self.wave(of.clone(), outline.clone()),
            self.looped(of.clone(), outline.clone()),
            heard.slices(self, of, outline),
            self.around(),
            heard.lines(self),
        ];
        all.extend(self.slices.map(|slices| self.sliced(slices)));
        all
    }

    /// The zone whose loop one hears.
    pub fn lap(&self) -> Option<(u64, u64)> {
        self.view.zone.sustain.filter(|_| self.mode == CLASSIC)
    }

    /// Where a note begins. Backwards it comes from the right.
    pub fn first(&self) -> f64 {
        let zone = &self.view.zone;
        let late = (zone.end - zone.start) as f64 * self.offset * 0.01;
        match zone.reverse {
            true => zone.end as f64 - late,
            false => zone.start as f64 + late,
        }
    }

    fn wave(&self, of: Vec<f64>, outline: Rc<Outline>) -> Picture {
        let on = self.is_on;
        let draw = move |b: Rect| {
            let mut all = Vec::new();
            for (n, line) in outline.softer.iter().enumerate().rev() {
                let way = (n + 1) as f32 / SOFTER_NOTES as f32;
                let [near, far] = SOFTER.map(|color| signal(on, color));
                let color = Hsla::from(mix(near, far, way)).opacity(0.96 - 0.34 * way);
                all.push(straight(&on_picture(b, line), 1.05, color));
            }
            match outline.around(0., WIDE) {
                Some(around) => {
                    let around = on_picture(b, &around);
                    all.push(shaded(&around, b, colors(on, FRONT)));
                    all.push(straight(&around, 1.65, signal(on, PALE)));
                }
                None => {
                    let front = on_picture(b, &outline.front(0., WIDE));
                    all.push(straight(&front, 1.65, signal(on, PALE)));
                }
            }
            all.into_iter().flatten().collect()
        };
        Picture {
            at: self.rows.frame(),
            of,
            draw: Box::new(draw),
        }
    }

    /// The part that loops, and the fade at its seam. In the mode Slice, the slice that is open.
    fn looped(&self, mut of: Vec<f64>, outline: Rc<Outline>) -> Picture {
        let on = self.is_on;
        let axis = self.rows.axis - self.rows.top;
        let lap = self.lap();
        let zone = self.view.zone;
        of.extend([lap.map_or(-1., |lap| lap.0 as f64), zone.crossfade as f64]);
        of.extend([lap.map_or(-1., |lap| lap.1 as f64), axis.into()]);
        let open = self.slices.map(|_| (zone.start, zone.end));
        of.extend([
            open.map_or(-1., |it| it.0 as f64),
            open.map_or(-1., |it| it.1 as f64),
        ]);
        let ways = [zone.reverse, self.view.bounce, self.view.has_old_loop()];
        of.extend(ways.map(|is| f64::from(u8::from(is))));
        let fade = Fade::of(self.view).filter(|_| lap.is_some());
        let (part, view) = (self.part, self.view.clone());
        let draw = move |b: Rect| {
            let place = lap.or(open).and_then(|(start, end)| seen(part, start, end));
            let Some((from, to)) = place else {
                return Vec::new();
            };
            let color = [LOOP, [LOOP_EDGE, PALE]];
            let mut all = bright(&outline, (from, to), color, b, on);
            let Some((start, end)) = lap else {
                return all;
            };
            let level = |x: f32, y: f32| b.origin + point(px(x), px(y));
            let bar = [level(from, -2.), level(to, -2.)];
            all.extend(straight(&bar, 1.3, signal(on, LOOP_BAR)));
            for frame in [start, end] {
                if let Some(x) = place_of(part, frame as f64) {
                    let line = [level(x, -7.), level(x, axis)];
                    all.extend(straight(&line, 1., signal(on, PALE)));
                }
            }
            if let Some(fade) = fade {
                all.extend(fade.draw(&view, part, &outline, b, on));
            }
            all
        };
        Picture {
            at: self.rows.frame(),
            of,
            draw: Box::new(draw),
        }
    }

    /// The covers, the axis, and where a note begins.
    fn around(&self) -> Picture {
        let on = self.is_on;
        let (part, (start, end)) = (self.part, self.ends);
        let (high, axis) = (self.rows.high(), self.rows.axis - self.rows.top);
        let first = self.first();
        let ticks = ticks(part);
        let of = vec![
            part.first,
            part.span,
            part.frames as f64,
            start as f64,
            end as f64,
            first,
            high.into(),
        ];
        let draw = move |b: Rect| {
            let level = |x: f32, y: f32| b.origin + point(px(x), px(y));
            let mut all = Vec::new();
            for (from, to) in [(0, start), (end, part.frames)] {
                if let Some((from, to)) = seen(part, from, to) {
                    let corners = [(from, 0.), (to, 0.), (to, high), (from, high)];
                    all.push(filled(&on_picture(b, &corners), rgba(COVER)));
                }
            }
            if let Some(x) = place_of(part, first) {
                let line = [level(x, -3.), level(x, high)];
                all.push(straight(&line, 1., signal(on, OFFSET)));
            }
            let whole = [level(0., axis), level(WIDE, axis)];
            all.push(straight(&whole, 1., Hsla::from(rgb(AXIS))));
            if let Some((from, to)) = seen(part, start, end) {
                let heard = [level(from, axis), level(to, axis)];
                all.push(straight(&heard, 1.6, signal(on, GREEN)));
            }
            for (x, _) in &ticks {
                let tick = [level(*x, axis), level(*x, axis + 4.)];
                all.push(straight(&tick, 1., Hsla::from(rgb(SILVER))));
            }
            let ends = [start, end].into_iter();
            for x in ends.filter_map(|frame| place_of(part, frame as f64)) {
                let line = [level(x, 0.), level(x, axis)];
                all.push(straight(&line, 1., rgba(0xc3cdcba0)));
            }
            all.into_iter().flatten().collect()
        };
        Picture {
            at: self.rows.frame(),
            of,
            draw: Box::new(draw),
        }
    }

    /// Where the open set is sliced, and where the other sets begin and end.
    fn sliced(&self, slices: &Slices) -> Picture {
        let (on, part, high) = (self.is_on, self.part, self.rows.high());
        let starts: Vec<_> = slices.all.iter().map(|piece| piece.1.start).collect();
        let outside = slices.outside.clone();
        let (chosen, goes) = (slices.chosen, slices.goes);
        let mut of = vec![
            part.first,
            part.span,
            high.into(),
            chosen as f64,
            f64::from(u8::from(goes)),
            starts.len() as f64,
        ];
        of.extend(starts.iter().chain(&outside).map(|frame| *frame as f64));
        let draw = move |b: Rect| {
            let border = |frame: u64, wide, color| {
                let x = place_of(part, frame as f64)?;
                let line = [(x, -5.), (x, high)];
                straight(&on_picture(b, &line), wide, color)
            };
            let dim = signal(on, BORDERS).opacity(0.38);
            let others = outside.iter().filter_map(|&frame| border(frame, 1., dim));
            let line = |(n, start): (usize, &u64)| {
                let (wide, color) = match n == chosen {
                    true if goes => (2., signal(on, PALE).opacity(0.35)),
                    true => (2., signal(on, PALE)),
                    false => (1., signal(on, BORDERS)),
                };
                border(*start, wide, color)
            };
            others
                .chain(starts.iter().enumerate().filter_map(line))
                .collect()
        };
        Picture {
            at: self.rows.frame(),
            of,
            draw: Box::new(draw),
        }
    }

    /// Which key plays each slice, if there is room between its border and the next one.
    pub fn keys(&self, slices: &Slices) -> Vec<(Frame, Div)> {
        let key = |(n, (_, zone)): (usize, &Piece)| {
            let x = place_of(self.part, zone.start as f64)?;
            let end = self.part.along(zone.end as f64);
            if end - x < 31. || x + 29. >= WIDE {
                return None;
            }
            let ink = match n == slices.chosen {
                true => signal(self.is_on, PALE),
                false => rgb(look::INK).into(),
            };
            let word = div().text_size(px(11.)).line_height(px(14.));
            let word = word.font_weight(FontWeight::SEMIBOLD).text_color(ink);
            let word = word.whitespace_nowrap().child(key_name(zone.root));
            Some(((LEFT + x + 9., self.rows.top - 14., 26., 14.), word))
        };
        slices.all.iter().enumerate().filter_map(key).collect()
    }

    /// The times on the axis.
    pub fn words(&self) -> Vec<(Frame, Div)> {
        const HALF: f32 = 32.;
        let top = self.rows.axis + 6.;
        let word = |(x, says): (f32, String)| {
            let word = div().text_size(px(11.)).text_color(rgb(look::DIM));
            let word = word.whitespace_nowrap().child(says);
            let (left, word) = match x {
                x if x < 29. => (0., word),
                x if x > WIDE - 29. => (WIDE - 2. * HALF, word.text_right()),
                x => (x - HALF, word.text_center()),
            };
            ((LEFT + left, top, 2. * HALF, 14.), word)
        };
        ticks(self.part).into_iter().map(word).collect()
    }
}

fn on_picture(b: Rect, line: &[Spot]) -> Vec<Pos> {
    let place = |(x, y): &Spot| b.origin + point(px(*x), px(*y));
    line.iter().map(place).collect()
}

fn colors(on: bool, colors: [u32; 2]) -> [Hsla; 2] {
    let colors = if on { colors } else { STILL };
    colors.map(|color| rgb(color).into())
}

/// A stretch that is brighter than the rest: its surface, and the edges of its front and its back.
pub(super) fn bright(
    outline: &Outline,
    (from, to): (f32, f32),
    [surface, [front, back]]: [[u32; 2]; 2],
    b: Rect,
    on: bool,
) -> Vec<Shape> {
    let around = outline.around(from, to).and_then(|around| {
        let surface = if on { surface } else { STILL_LOOP };
        let surface = surface.map(|color| rgb(color).into());
        let surface = shaded(&on_picture(b, &around), b, surface);
        let edge = section(outline.back.as_ref()?, from, to);
        Some([
            surface,
            straight(&on_picture(b, &edge), 1.65, signal(on, back)),
        ])
    });
    let edge = on_picture(b, &outline.front(from, to));
    let edge = straight(&edge, 1.65, signal(on, front));
    let around = around.into_iter().flatten().flatten();
    around.chain(edge).collect()
}

/// Where the seam of a loop is faded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fade {
    /// From the frame where it begins to the seam. Backwards the seam lies before it in the file.
    pub from: f64,
    pub seam: f64,
    /// What lies here comes in where the fade begins.
    pub enters: f64,
}

impl Fade {
    /// None for a loop back and forth, which has no seam.
    pub fn of(view: &ZoneView) -> Option<Self> {
        let (start, end) = view.zone.sustain.filter(|_| !view.bounce)?;
        let [start, end, fade] = [start, end, view.zone.crossfade].map(|n| n as f64);
        let (way, near, far) = match view.zone.reverse {
            true => (-1., start, end),
            false => (1., end, start),
        };
        // The fade of an old loop lies inside of it. A new one needs what the file has before the
        // loop, and if that is too little, the loop is heard later.
        let (before, late) = match (view.has_old_loop(), view.zone.reverse) {
            (true, _) => (0., 0.),
            (false, true) => (fade, fade - (view.frames() as f64 - far)),
            (false, false) => (fade, fade - far),
        };
        let late = way * late.max(0.);
        Some(Self {
            from: near + late - way * fade,
            seam: near + late,
            enters: far + late - way * before,
        })
    }

    fn draw(self, view: &ZoneView, part: View, outline: &Outline, b: Rect, on: bool) -> Vec<Shape> {
        let [from, seam] = [self.from, self.seam].map(|frame| part.along(frame));
        let [left, right] = [from.min(seam), from.max(seam)].map(|x| x.clamp(0., WIDE));
        if right - left < 0.5 {
            return Vec::new();
        }
        let count = (right - left).ceil() as usize;
        let places = (0..=count).map(|n| left + (right - left) * n as f32 / count as f32);
        let way = |x: f32| f64::from(((x - from) / (seam - from)).clamp(0., 1.));
        let gains = |x: f32| loop_gains(way(x), 0.6).map(|gain| gain as f32);
        // What comes in, as if it lay below the fade. It can come from where one does not see.
        let mut there = part;
        there.first += self.enters - self.from;
        let (mid, high) = (outline.mid, f32::from(b.size.height));
        let Some(back) = &outline.back else {
            let scale = outline.radius / outline.most;
            let samples = view.samples.as_ref().expect("the samples on the line");
            let line = places.map(|x| {
                let sample = between_samples(samples, there.frame_at(x));
                (x, (mid - scale * gains(x)[1] * sample).clamp(0., high))
            });
            let line = on_picture(b, &line.collect::<Vec<_>>());
            let color = signal(on, NEW).opacity(0.7);
            return straight(&line, 1.3, color).into_iter().collect();
        };
        let first = left.floor();
        let points = first as i32..=right.ceil() as i32;
        let comes = swings(view, there, outline.is_calm, points);
        let comes = comes.map(|side| -> Vec<f32> {
            let high = |x: &f32| outline.radius * (x / outline.most).sqrt();
            side.iter().map(high).collect()
        });
        let [mut old, mut new, mut upper, mut lower] = [const { Vec::new() }; 4];
        for x in places {
            let [out, mix] = gains(x);
            let (top, foot) = (height(&outline.front, x), height(back, x));
            old.push((x, mid + (top - mid) * out));
            new.push((x, mid + (top - mid) * mix));
            let [up, down] = [0, 1].map(|side| height(&comes[side], x - first) * mix);
            upper.push((x, (mid - up).max(top)));
            lower.push((x, (mid + down).min(foot)));
        }
        upper.extend(lower.into_iter().rev());
        let surface = filled(&on_picture(b, &upper), signal(on, FADED).opacity(0.32));
        let old = straight(&on_picture(b, &old), 1.3, rgba(0xe8eaeac9));
        let new = straight(&on_picture(b, &new), 1.3, signal(on, NEW));
        [surface, old, new].into_iter().flatten().collect()
    }
}

/// Whether the times are so near to each other that one reads them in milliseconds.
pub(super) fn is_close(part: View) -> bool {
    part.span < 0.1 * FRAMES
}

/// The places of the times on the axis, and what stands there.
fn ticks(part: View) -> Vec<(f32, String)> {
    let seconds = part.span / FRAMES;
    let step = 10_f64.powf((seconds / 6.).log10().floor());
    let step = [1., 2., 5., 10.].map(|n| n * step);
    let fits = step.into_iter().find(|step| seconds / step <= 10.);
    let step = fits.unwrap_or(step[3]);
    let first = (part.first / FRAMES / step).ceil() as i64;
    let last = ((part.first + part.span) / FRAMES / step + 1e-6).floor() as i64;
    let says = |time: f64| {
        if is_close(part) {
            let places = -(step * 1000.).log10().floor().min(0.) as usize;
            let length = format!("{:.*}", places.max(1), time * 1000.);
            return t!("{length} ms", length);
        }
        t!("{length} s", length = (time * 10_000.).round() / 10_000.)
    };
    let tick = |n: i64| {
        let time = n as f64 * step;
        (part.along(time * FRAMES), says(time))
    };
    (first..=last).map(tick).collect()
}
