//! The small pictures of the four parts, in their tiles and in the row of the one that is open.

use super::live::{Beat, PALE};
use super::shapes::{self, Outline, Strike};
use super::*;
use drawing::{Shape, below, filled, spot, straight};
use family::live::Picture;
use gpui::{Hsla, linear_color_stop, linear_gradient};
use moss_project_session::drums::{pad_filter, velocity_gain, velocity_tone};
use parts::look::{GREEN, signal};
use parts::reduction::strip;
use std::rc::Rc;

const LAYER: u32 = 0x65bea2; // One that is not in front.
const PITCH: u32 = 0xd5dcdb;
const TONE: u32 = 0x50bd99;
/// How many points a line has, one more than its parts.
const POINTS: usize = 57;

pub(super) fn picture(beat: &Beat, shown: &Shown, part: u8, at: Frame) -> Picture {
    let on = shown.is_on;
    let strike = beat.strike.clone();
    let (of, draw): (Vec<f64>, Draw) = match part {
        0 => layers(strike, shown),
        1 => shape(strike, shown),
        2 => {
            let touch = [Of::Velocity, Of::VelTone].map(|of| shown.values[&knob(shown.open, of)]);
            let last = beat.heard.velocities[chosen(shown.open)];
            let of = vec![touch[0], touch[1], last.into()];
            (of, Box::new(move |b| response(b, touch, last, on)))
        }
        _ => {
            let room = [ROOM_DECAY, ROOM_GATE].map(|id| shown.values[&id]);
            let taken = beat.heard.reduction;
            let of = vec![room[0], room[1], taken.into()];
            (of, Box::new(move |b| room_tail(b, room, taken, on)))
        }
    };
    let mut of = of;
    of.push(beat.strikes() as f64);
    Picture { at, of, draw }
}

type Draw = Box<dyn Fn(Rect) -> Vec<Shape>>;

/// The layers beside each other, each with the same time. The last one is the room.
fn layers(strike: Option<Rc<Strike>>, shown: &Shown) -> (Vec<f64>, Draw) {
    let Some(strike) = strike else {
        return (Vec::new(), Box::new(|_| Vec::new()));
    };
    let on = shown.is_on;
    let sound = sound_of(shown.values, strike.pad);
    let ids = knobs_of_pad(strike.pad);
    let gain = |of: Of| shapes::gain(shown.values[&ids[of as usize]]);
    let level = gain(Of::Level);
    let all = [Of::Strike, Of::Body, Of::Noise].into_iter();
    let mut all: Vec<_> = all
        .filter(|&of| is_used(sound, of))
        .map(|of| (of, level * gain(of)))
        .collect();
    all.push((Of::Room, level * live::room_gain(shown.values, strike.pad)));
    let room = [ROOM_DECAY, ROOM_GATE].map(|id| shown.values[&id]);
    let mut of: Vec<_> = all.iter().map(|(_, gain)| *gain).collect();
    of.extend(room);
    let draw = move |b: Rect| {
        let wide = b.size.width / all.len() as f32;
        let end = strike.end();
        let one = |(n, &(of, gain)): (usize, &(Of, f64))| {
            let heights = match of {
                Of::Room => (0..30)
                    .map(|n| shapes::tail(end * f64::from(n) / 29., room[0], room[1]).sqrt() as f32)
                    .collect(),
                _ => {
                    let Outline::Band(heights) = strike.layer(of)?.outline(end, 30, false) else {
                        return None;
                    };
                    heights
                }
            };
            // A quiet one is drawn twice as high as it is, so that one still sees it.
            let high = (2. * gain.sqrt()).min(1.) as f32 * (b.size.height * 0.5 - px(3.));
            let left = b.left() + px(3.) + wide * n as f32;
            let color = match of {
                Of::Room => GREEN,
                _ if of == strike.layers[0].of => PALE,
                _ => LAYER,
            };
            let step = (wide - px(5.)) / 29.;
            let place = |way: f32| {
                let place = move |(n, height): (usize, &f32)| {
                    let up = high * *height * way;
                    point(left + step * n as f32, b.center().y - up)
                };
                heights.iter().enumerate().map(place)
            };
            let last = heights.iter().rposition(|it| high * *it >= px(0.5))?.max(1) + 1;
            let mut around: Vec<_> = place(1.).take(last).collect();
            let foot: Vec<_> = place(-1.).take(last).collect();
            around.extend(foot.into_iter().rev());
            filled(&around, signal(on, color).opacity(0.92))
        };
        all.iter().enumerate().filter_map(one).collect()
    };
    (of, Box::new(draw))
}

/// How far to the right and how high, both from 0 to 1.
fn place(b: Rect, way: f64, high: f64) -> Pos {
    let inside = b.size - size(px(8.), px(7.));
    let high = high.clamp(0., 1.) as f32;
    let at = point(inside.width * way as f32, inside.height * (1. - high));
    b.origin + point(px(4.), px(3.5)) + at
}

/// A line over the whole width. `high` says how high it is, from 0 to 1.
fn line(b: Rect, high: impl Fn(f64) -> f64) -> Vec<Pos> {
    let ways = (0..POINTS).map(|n| n as f64 / (POINTS - 1) as f64);
    ways.map(|way| place(b, way, high(way))).collect()
}

/// With the light below it that the picture of a level has.
fn with_ground(b: Rect, points: &[Pos], color: Hsla) -> [Option<Shape>; 2] {
    let top = linear_color_stop(color.opacity(0.4), 0.);
    let foot = linear_color_stop(color.opacity(0.03), 1.);
    let ground = below(
        points,
        b.bottom() - px(3.5),
        linear_gradient(180., top, foot),
    );
    [ground, straight(points, 1.5, color)]
}

/// The level of the front layer, the pitch, and the filter from 20 Hz to 20 kHz.
fn shape(strike: Option<Rc<Strike>>, shown: &Shown) -> (Vec<f64>, Draw) {
    let on = shown.is_on;
    let way = shown.values[&knob(shown.open, Of::Filter)];
    let draw = move |b: Rect| {
        let mut all = Vec::new();
        if let Some(strike) = &strike
            && let Some(front) = strike.layers.first()
        {
            let end = strike.end();
            let heights = front.level(end, POINTS);
            let level = line(b, |way| {
                heights[(way * (POINTS - 1) as f64).round() as usize].into()
            });
            all.extend(with_ground(b, &level, signal(on, GREEN)));
            if let Some(body) = strike.layer(Of::Body)
                && let Some(first) = body.pitch(0.)
            {
                let rest = if first < 0. { 0.68 } else { 0.32 };
                let most = first.abs().max(12.);
                let high = |way| rest + 0.56 * body.pitch(way * end).unwrap_or(0.) / most;
                all.push(straight(&line(b, high), 1.5, signal(on, PITCH)));
            }
        }
        let high = |along: f64| {
            let hertz = 20. * 1000_f64.powf(along);
            0.16 + 0.66 * 10_f64.powf(pad_filter(way, hertz) / 20.)
        };
        all.push(straight(&line(b, high), 1.5, signal(on, TONE)));
        all.into_iter().flatten().collect()
    };
    (vec![way], Box::new(draw))
}

/// How loud a pad is over the velocity, 60 dB from the top to the foot, and how bright.
/// The dot is the last hit, with this velocity.
fn response(b: Rect, [range, tone]: [f64; 2], last: u8, on: bool) -> Vec<Shape> {
    let loud = |velocity| 1. + velocity_gain(velocity, range).max(1e-9).log10() / 3.;
    let level = line(b, loud);
    // The softest hit is two octaves darker with a Vel Tone of 100.
    let bright = line(b, |velocity| 1. + velocity_tone(velocity, tone) * 0.5);
    let mut all: Vec<_> = with_ground(b, &level, signal(on, PALE)).into();
    all.push(straight(&bright, 1.5, signal(on, TONE)));
    if last > 0 {
        let velocity = f64::from(last) / 127.;
        let at = place(b, velocity, loud(velocity));
        all.push(spot(at, 2.5, signal(on, PALE)));
    }
    all.into_iter().flatten().collect()
}

/// How the room dies away, and where its gate cuts it off. Above it stands how many decibels Glue
/// takes away just now.
fn room_tail(b: Rect, [decay, gate]: [f64; 2], taken: f32, on: bool) -> Vec<Shape> {
    let seen = shapes::axis(decay);
    let level = line(b, |way| shapes::tail(way * seen, decay, gate).sqrt());
    let mut all: Vec<_> = with_ground(b, &level, signal(on, PALE)).into();
    let cut = gate * 0.001 / seen;
    if gate > 0. && cut < 1. {
        let x = b.left() + px(4.) + (b.size.width - px(8.)) * cut as f32;
        let ends = [b.top() + px(5.), b.bottom() - px(4.)].map(|y| point(x, y));
        all.push(straight(&ends, 1.5, signal(on, TONE)));
    }
    let mut all: Vec<_> = all.into_iter().flatten().collect();
    if taken > 0. {
        let foot = b.top() + px((3. * taken).min(12.));
        let foot = [b.left(), b.right()].map(|x| point(x, foot));
        all.extend(strip(&foot, b.top(), on, true));
    }
    all
}
