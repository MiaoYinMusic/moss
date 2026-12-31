//! What is drawn of a Reverb: the landscape on the stage and the small pictures on two cards.

use super::super::space::{FLOOR, floor, hertz, shapes};
use super::room::{DRY_X, EDGE, End, RIDGES, Room, decibels, early_x, lift, mark};
use super::*;
use drawing::{Shape, below, filled, straight};
use gpui::{Background, linear_color_stop, linear_gradient};
use look::{GREEN, SILVER, signal};
use moss_effects::reverb_wash;

const PALE: u32 = 0xc1f49a; // The front ridge and the rim.
const TEAL: u32 = 0x49ab79; // The left ear.
const FRONT: u32 = 0xade875; // From the ridges in front to those behind.
const BEHIND: u32 = 0x39ad83;
const UNDER_RIM: u32 = 0x112119;
const OLD_RIM: u32 = 0xd6dcde;

/// A color on the way from one to the other.
fn between(from: u32, to: u32, way: f64) -> u32 {
    [16, 8, 0].into_iter().fold(0, |color, shift| {
        let [from, to] = [from, to].map(|color| f64::from(color >> shift & 0xff));
        color << 8 | (from + (to - from) * way).round() as u32
    })
}

fn fading(top: Hsla, foot: Hsla) -> Background {
    linear_gradient(
        180.,
        linear_color_stop(top, 0.),
        linear_color_stop(foot, 1.),
    )
}

/// `b` begins at the corner of the stage.
fn place(b: Rect) -> impl Fn((f32, f32)) -> Pos {
    move |(x, y)| b.origin + point(px(x), px(y))
}

fn line(b: Rect, places: &[(f32, f32)], width: f32, color: impl Into<Background>) -> Option<Shape> {
    let points: Vec<_> = places.iter().copied().map(place(b)).collect();
    straight(&points, width, color)
}

/// Where the marks of the ruler are, and what they say.
pub(super) fn ruler(start: f64, speed: f64) -> impl Iterator<Item = (f32, String)> {
    let mark = mark(start, speed);
    let marks = (0..).map(move |n| f64::from(n) * mark);
    let marks = marks.map(move |seconds| (start + speed * seconds, seconds));
    // The last one keeps room for its name.
    let marks = marks.take_while(|(x, _)| *x < 752.);
    marks.map(|(x, seconds)| {
        let says = match seconds {
            0. => t!("{length} s", length = 0),
            _ => crate::widgets::parameters::ms(1000. * seconds),
        };
        (x as f32, says)
    })
}

/// The floor: a line for 100 Hz, 1 kHz and 10 kHz, and one into the depth for each mark.
pub(super) fn ground(b: Rect, room: &Room, with: &With) -> Vec<Shape> {
    let (start, speed) = (room.start, with.speed);
    let grid = gpui::white().opacity(0.075);
    let lean = |depth: f64| (start + 31. * depth) as f32;
    let across = [100., 1000., 10_000.].map(|hz| {
        let depth = space::depth(hz);
        let y = floor(depth);
        line(b, &[(lean(depth), y), (EDGE as f32, y)], 1., grid)
    });
    let front = line(b, &[(DRY_X as f32, FLOOR), (EDGE as f32, FLOOR)], 1., grid);
    let marks = ruler(start, speed).flat_map(|(x, _)| {
        let behind = (x + 31., floor(1.));
        let tick = gpui::white().opacity(0.26);
        [
            line(b, &[(x, FLOOR), behind], 1., grid),
            line(b, &[(x, FLOOR + 1.), (x, FLOOR + 8.)], 1., tick),
        ]
    });
    shapes(across.into_iter().chain([front]).chain(marks))
}

/// The dry sound, the time before the space answers, and the single reflections of both ears.
pub(super) fn first(b: Rect, room: &Room, &With { dry, on, .. }: &With) -> Vec<Shape> {
    let silver = signal(on, SILVER);
    let bar = DRY_X as f32;
    let tall = lift(decibels(dry / 100.));
    let begins = early_x(room.echoes.pre_ms) as f32;
    let before = line(b, &[(bar, FLOOR), (begins, FLOOR)], 1.2, silver);
    let dry = (tall > 0.).then(|| line(b, &[(bar, FLOOR + 0.6), (bar, FLOOR - tall)], 2.5, silver));
    let value = room.numbers.value();
    let far = value(DISTANCE) / 100.;
    let wet = decibels(value(WET) / 100.) + room.echoes.early_db;
    let ears = [TEAL, PALE].map(|color| signal(on, color).opacity(0.34 + 0.6 * (1. - far) as f32));
    let reflections = room.echoes.first.iter().zip(ears).flat_map(|(ear, color)| {
        ear.iter().map(move |&(ms, gain)| {
            let tall = lift(decibels(gain.abs()) + wet);
            let x = early_x(ms) as f32;
            line(b, &[(x, FLOOR), (x, FLOOR - tall)], 0.9, color).filter(|_| tall > 0.)
        })
    });
    let reflections: Vec<_> = reflections.collect();
    shapes([before, dry.flatten()].into_iter().chain(reflections))
}

/// How each frequency falls, from behind to the front, and the surface where all of them begin.
pub(super) fn tail(b: Rect, room: &Room, &With { speed, on, .. }: &With) -> Vec<Shape> {
    let mut all = Vec::new();
    for (n, ridge) in room.ridges.iter().enumerate().rev() {
        let End { depth, seconds } = ridge.end;
        let ground = floor(depth);
        let tall = lift(ridge.db);
        let at = |time: f64, up: f64| {
            let left = 1. - time / seconds;
            let x = room.x(depth, time, speed) as f32;
            (x, ground - tall * (up * left) as f32)
        };
        let places = match room.rises(ridge) {
            None => vec![at(0., 1.), at(seconds, 1.)],
            Some(rise) => (0..=20)
                .map(|n| f64::from(n) / 20.)
                .map(|way| {
                    at(
                        rise * way,
                        (way * std::f64::consts::FRAC_PI_2).sin().powi(2),
                    )
                })
                .chain([at(seconds, 1.)])
                .collect(),
        };
        let bright = 0.18 + 0.82 * (tall / 15.).min(1.);
        if n == 0 {
            let points: Vec<_> = places.iter().copied().map(place(b)).collect();
            // 43 points above the floor it is brightest.
            let top = 0.36 * (tall / 43.).min(1.);
            let light = fading(
                signal(on, 0x99df70).opacity(top.max(0.04)),
                signal(on, 0x52b679).opacity(0.04),
            );
            all.extend(below(&points, b.top() + px(ground), light));
            all.extend(line(b, &places, 2.2, signal(on, PALE).opacity(bright)));
        } else {
            let color = signal(on, between(FRONT, BEHIND, depth));
            let color = color.opacity((0.9 - 0.25 * depth as f32) * bright);
            all.extend(line(b, &places, 1.18, color));
        }
    }
    if room.has_front() {
        let head = |up: f32| {
            move |n: usize| {
                let ridge = &room.ridges[n];
                let depth = ridge.end.depth;
                let x = room.x(depth, 0., speed) as f32;
                (x, floor(depth) - up * lift(ridge.db))
            }
        };
        let heads: Vec<_> = (0..RIDGES).map(head(1.)).collect();
        let feet = (0..RIDGES).rev().map(head(0.));
        let surface: Vec<_> = heads.iter().copied().chain(feet).map(place(b)).collect();
        let tint = |color, strength| signal(on, color).opacity(strength);
        all.extend(filled(
            &surface,
            fading(tint(0x4ab286, 0.32), tint(0x98da71, 0.13)),
        ));
        let light = fading(tint(0x43a67b, 0.67), tint(PALE, 0.87));
        all.extend(line(b, &heads, 1.35, light));
    }
    all
}

/// Where each frequency has lost 60 dB. `With::other` is another end of the tail that one compares
/// it with: that of the press, or the one that is set while a curve lets one hear this one.
pub(super) fn rim(b: Rect, room: &Room, with: &With) -> Vec<Shape> {
    let &With { speed, on, .. } = with;
    let places = |room: &Room| -> Vec<_> {
        let place = |end: &End| {
            let (x, y) = room.end(*end, speed);
            // The other one can be longer than the picture.
            (x.min(EDGE as f32 + 2.), y)
        };
        room.rim.iter().map(place).collect()
    };
    let old = with.other.as_ref().map(|room| {
        let color = signal(on, OLD_RIM).opacity(0.88);
        line(b, &places(room), 1.35, color)
    });
    let rim = places(room);
    shapes([
        old.flatten(),
        line(b, &rim, 4.4, gpui::rgb(UNDER_RIM)),
        line(b, &rim, 2.2, signal(on, PALE)),
    ])
}

/// The small picture of Tone: the length of the tail in silver, longest at the top, and what the
/// cuts leave, down to −36 dB, both from 50 Hz to 16 kHz.
pub(super) fn tone(b: Rect, room: &Room, &With { on, .. }: &With) -> Vec<Shape> {
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let y = |unit: f64| h - 3. - (h - 7.) * unit as f32;
    let longest = room.rim.iter().map(|end| end.seconds).fold(0., f64::max);
    let decay = |end: &End| (w * end.depth as f32, y(end.seconds / longest));
    let decay: Vec<_> = room.rim.iter().map(decay).collect();
    let cuts = (0..=60).map(|n| {
        let depth = f64::from(n) / 60.;
        let left = 1. + room.numbers.cuts(hertz(depth)) / 36.;
        (w * depth as f32, y(left.clamp(0., 1.)))
    });
    let cuts: Vec<_> = cuts.collect();
    let points: Vec<_> = cuts.iter().copied().map(place(b)).collect();
    let green = signal(on, GREEN);
    let light = fading(green.opacity(0.34), green.opacity(0.02));
    shapes([
        look::ground(b),
        below(&points, b.bottom() - px(2.), light),
        line(b, &decay, 1.25, signal(on, SILVER)),
        line(b, &cuts, 1.5, green),
    ])
}

/// How much of a sound comes back in each of the first 20 pieces of 10 ms behind the Pre-Delay, as
/// the gain of one reflection that would bring as much: what is too dense for single lines, and the
/// tail.
pub(super) fn dense(room: &Room) -> [f64; 20] {
    let Echoes {
        first,
        early_db,
        late_db,
        tail_from_ms,
        pre_ms,
        ..
    } = &room.echoes;
    let wash = reverb_wash(&room.numbers.value());
    let energy = |db: &f64| 10_f64.powf(db / 10.);
    // Where there are no single reflections, the whole of the first sound is in here.
    let has_reflections = first.iter().flatten().any(|(_, gain)| *gain != 0.);
    let whole = match has_reflections {
        true => 1.,
        false => wash.iter().map(|gain| gain * gain).sum::<f64>().max(1e-30),
    };
    let [_, middle, _] = room.corners;
    let begins = tail_from_ms - pre_ms;
    let left = |ms: f64| {
        let seconds = (ms - begins).max(0.) / 1000.;
        10_f64.powf(-6. * seconds / middle.seconds)
    };
    std::array::from_fn(|n| {
        let from = 10. * n as f64;
        let tail = energy(late_db) * (left(from) - left(from + 10.));
        (energy(early_db) * wash[n] * wash[n] / whole + tail).sqrt()
    })
}

/// The small picture of Texture: the first 200 ms behind the Pre-Delay, the left ear up and the
/// right one down. The loudest is as high as the picture.
pub(super) fn texture(b: Rect, room: &Room, &With { on, .. }: &With) -> Vec<Shape> {
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let middle = h / 2.;
    let x = |ms: f64| 1. + (w - 2.) * (ms / 200.) as f32;
    let near = 10_f64.powf(room.echoes.early_db / 20.);
    let dense = dense(room);
    let single = room
        .echoes
        .first
        .iter()
        .zip([-1., 1.])
        .flat_map(|(ear, side)| {
            ear.iter()
                .map(move |&(ms, gain)| (ms - room.echoes.pre_ms, near * gain.abs(), side))
                .filter(|(ms, gain, _)| *gain > 0. && *ms < 200.)
        });
    let single: Vec<_> = single.collect();
    let all = dense.iter().chain(single.iter().map(|(_, gain, _)| gain));
    let peak = all.copied().fold(1e-9, f64::max);
    let tall = |gain: f64| (middle - 2.) * (gain / peak) as f32;
    let zero = line(
        b,
        &[(0., middle), (w, middle)],
        1.,
        gpui::white().opacity(0.16),
    );
    let wash = dense.into_iter().enumerate().map(|(n, gain)| {
        let ms = 10. * n as f64 + 5.;
        let (x, tall) = (x(ms), tall(gain));
        let color = signal(on, between(PALE, TEAL, ms / 200.));
        line(b, &[(x, middle - tall), (x, middle + tall)], 1.35, color).filter(|_| tall > 0.1)
    });
    let single = single.iter().map(|&(ms, gain, side)| {
        let x = x(ms);
        line(
            b,
            &[(x, middle), (x, middle + side * tall(gain))],
            1.,
            signal(on, PALE),
        )
    });
    shapes(
        [look::ground(b), zero]
            .into_iter()
            .chain(wash)
            .chain(single),
    )
}

/// Where the reduction of the last seconds runs, while it can be there.
pub(super) fn strip(b: Rect, _: &Room, with: &With) -> Vec<Shape> {
    shapes([with.is_ducking.then(|| look::ground(b)).flatten()])
}
