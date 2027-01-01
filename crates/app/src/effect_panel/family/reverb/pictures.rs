//! What is drawn of a Reverb: the landscape on the stage and the small pictures on two cards.

use super::super::space::{FLOOR, floor, hertz, shapes};
use super::room::{
    DRY_X, EDGE, End, HELD_END, LEAN, RIDGES, Ridge, Room, decibels, early_x, lift, mark, risen,
};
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
const CRESTS: [u32; 2] = [0x72cf89, 0xb6ed90]; // From a weak one to a strong one.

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
    let lean = |depth: f64| (start + LEAN * depth) as f32;
    let across = [100., 1000., 10_000.].map(|hz| {
        let depth = space::depth(hz);
        let y = floor(depth);
        line(b, &[(lean(depth), y), (EDGE as f32, y)], 1., grid)
    });
    let front = line(b, &[(DRY_X as f32, FLOOR), (EDGE as f32, FLOOR)], 1., grid);
    let marks = ruler(start, speed).flat_map(|(x, _)| {
        let behind = (x + LEAN as f32, floor(1.));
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
/// What Freeze holds does not fall.
pub(super) fn tail(b: Rect, room: &Room, with: &With) -> Vec<Shape> {
    let &With { speed, on, .. } = with;
    let head = |n: usize| -> (f32, f32) {
        let ridge = &room.ridges[n];
        match &with.held {
            Some(levels) => {
                let depth = ridge.end.depth;
                let x = room.x(depth, 0., speed) as f32;
                (x, floor(depth) - lift(levels[n]))
            }
            None => room.on(ridge, 0., speed),
        }
    };
    let mut all = Vec::new();
    for (n, ridge) in room.ridges.iter().enumerate().rev() {
        let End { depth, seconds } = ridge.end;
        let ground = floor(depth);
        let at = |time| room.on(ridge, time, speed);
        let places = match (&with.held, room.rises(ridge.end)) {
            (Some(_), _) => vec![head(n), (HELD_END as f32, head(n).1)],
            (_, None) => vec![at(0.), at(seconds)],
            (_, Some(rise)) => (0..=20)
                .map(|n| at(rise * f64::from(n) / 20.))
                .chain([at(seconds)])
                .collect(),
        };
        let tall = match &with.held {
            Some(levels) => lift(levels[n]),
            None => lift(ridge.db),
        };
        let bright = match with.held {
            Some(_) => 1.,
            None => 0.18 + 0.82 * (tall / 15.).min(1.),
        };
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
    let has_front = match &with.held {
        Some(levels) => levels.iter().any(|db| lift(*db) > 0.),
        None => room.has_front(),
    };
    if has_front {
        let heads: Vec<_> = (0..RIDGES).map(head).collect();
        let foot = |n: usize| {
            let depth = room.ridges[n].end.depth;
            (room.x(depth, 0., speed) as f32, floor(depth))
        };
        let feet = (0..RIDGES).rev().map(foot);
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

/// A crest on its ridge, and how strong it still is, from 0 to 1.
struct Swell<'a> {
    ridge: &'a Ridge,
    age: f64,
    strength: f32,
    bright: f32,
}

/// So many shapes of [`CREST_POINTS`] leave room for the strip of Ducking and the line in Tone in
/// 3300 points.
const MOST_CRESTS: usize = 116;
pub(super) const CREST_POINTS: usize = 26;

/// What comes into a frequency runs along its ridge, and fades until the tail is over. Each is one
/// thin shape that grows out of the ridge. With Reduce Motion it fades where it has come in.
pub(super) fn crests(b: Rect, room: &Room, with: &With) -> Vec<Shape> {
    let swell = |crest: &Crest| {
        let ridge = &room.ridges[crest.ridge];
        let End { depth, seconds } = ridge.end;
        let left = 1. - (crest.age / seconds) as f32;
        let loud = ((crest.db + room.wet_db as f32 + 65.) / 38.).clamp(0., 1.);
        let strength = loud * left.max(0.).sqrt() * (5. * left).clamp(0., 1.);
        let bright = strength * (0.65 + 1.4 * depth * (1. - depth)) as f32;
        (strength >= 0.025).then_some(Swell {
            ridge,
            age: crest.age,
            strength,
            bright,
        })
    };
    let mut all: Vec<_> = with.crests.iter().filter_map(swell).collect();
    if all.len() > MOST_CRESTS {
        all.sort_by(|a, b| b.bright.total_cmp(&a.bright));
        all.truncate(MOST_CRESTS);
        all.sort_by(|a, b| a.ridge.end.depth.total_cmp(&b.ridge.end.depth));
    }
    let shape = |swell: &Swell| {
        let Swell { ridge, bright, .. } = *swell;
        let seconds = ridge.end.seconds;
        let wide = (0.18 * seconds).min(0.166);
        let (at, strength) = match with.is_still {
            true => (wide, 0.6),
            false => (swell.age.max(0.017), swell.strength),
        };
        let edge = |n: usize| {
            let way = (n as f64 - 6.) / 6.;
            let reach = if way < 0. { at } else { seconds - at }.min(wide);
            let (x, y) = room.on(ridge, at + way * reach, with.speed);
            let up = (way * std::f64::consts::FRAC_PI_2).cos().powi(2) as f32;
            // Never over the preset above the landscape.
            ((x, (y - 13.5 * strength * up).max(TOP)), 0.825 * up)
        };
        let half = 0..CREST_POINTS / 2;
        let above = half.clone().map(|n| {
            let ((x, y), thick) = edge(n);
            (x, y - thick)
        });
        let below = half.rev().map(|n| {
            let ((x, y), thick) = edge(n);
            (x, y + thick)
        });
        let points: Vec<_> = above.chain(below).map(place(b)).collect();
        let [weak, strong] = CRESTS;
        let color = signal(with.on, between(weak, strong, f64::from(bright)));
        filled(&points, color.opacity(0.9 * bright.min(1.).sqrt()))
    };
    // From behind to the front, as the ridges.
    shapes(all.iter().rev().map(shape))
}

/// Below the row of the preset.
const TOP: f32 = 39.;

/// Where each frequency has lost 60 dB. `With::other` is another end of the tail that one compares
/// it with: that of the press, or the one that is set while a curve lets one hear this one.
pub(super) fn rim(b: Rect, room: &Room, with: &With) -> Vec<Shape> {
    let &With { speed, on, .. } = with;
    if with.held.is_some() {
        return Vec::new();
    }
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

/// How loud each frequency of the space is now, over the picture of Tone: 60 dB high.
pub(super) fn tone_now(b: Rect, _: &Room, with: &With) -> Vec<Shape> {
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let unit = |db: &f32| (1. + db / 60.).clamp(0., 1.);
    if with.spectrum.iter().all(|db| unit(db) == 0.) {
        return Vec::new();
    }
    let place = |(n, db): (usize, &f32)| {
        let x = w * n as f32 / (RIDGES - 1) as f32;
        (x, h - 3. - (h - 7.) * unit(db))
    };
    let places: Vec<_> = with.spectrum.iter().enumerate().map(place).collect();
    shapes([line(b, &places, 1.12, signal(with.on, PALE).opacity(0.86))])
}

/// What comes back in the first 200 ms behind the Pre-Delay: what is too dense for single lines, in
/// pieces of 10 ms, each as the gain of one reflection that brings as much, and the time and gain of
/// each single reflection in both ears.
pub(super) fn first_200_ms(room: &Room) -> ([f64; 20], [Vec<(f64, f64)>; 2]) {
    let Echoes {
        first,
        early_db,
        late_db,
        tail_from_ms,
        pre_ms,
        ..
    } = &room.echoes;
    let near = 10_f64.powf(early_db / 20.);
    let single = first.map(|ear| {
        let ear = ear
            .into_iter()
            .map(|(ms, gain)| (ms - pre_ms, near * gain.abs()));
        ear.filter(|(ms, gain)| *gain > 0. && *ms < 200.)
            .collect::<Vec<_>>()
    });
    let wash = reverb_wash(&room.numbers.value());
    // Where there are no single reflections, the whole of the first sound is in here.
    let whole = match single.iter().all(Vec::is_empty) {
        false => 1.,
        true => wash.iter().map(|gain| gain * gain).sum::<f64>().max(1e-30),
    };
    let [_, middle, _] = room.corners;
    let since = |ms: f64| (ms + pre_ms - tail_from_ms).max(0.) / 1000.;
    let left = |ms: f64| 10_f64.powf(-6. * since(ms) / middle.seconds);
    let rises = room.rises(middle);
    let dense = std::array::from_fn(|n| {
        let from = 10. * n as f64;
        // Bloom is still on its way to its full level.
        let below = rises.map_or(0., |rise| risen(since(from + 5.) / rise));
        let tail = 10_f64.powf((late_db + below) / 10.) * (left(from) - left(from + 10.));
        (near * near * wash[n] * wash[n] / whole + tail).sqrt()
    });
    (dense, single)
}

/// The small picture of Texture: the first 200 ms behind the Pre-Delay, the left ear up and the
/// right one down. The loudest is as high as the picture.
pub(super) fn texture(b: Rect, room: &Room, &With { on, .. }: &With) -> Vec<Shape> {
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let middle = h / 2.;
    let x = |ms: f64| 1. + (w - 2.) * (ms / 200.) as f32;
    let (dense, single) = first_200_ms(room);
    let all = single.iter().flatten().map(|(_, gain)| gain).chain(&dense);
    let peak = all.copied().fold(1e-9, f64::max);
    let tall = |gain: f64| (middle - 2.) * (gain / peak) as f32;
    let zero = gpui::white().opacity(0.16);
    let zero = line(b, &[(0., middle), (w, middle)], 1., zero);
    let dense = dense.into_iter().enumerate().map(|(n, gain)| {
        let ms = 10. * n as f64 + 5.;
        let (x, tall) = (x(ms), tall(gain));
        let color = signal(on, between(PALE, TEAL, ms / 200.));
        line(b, &[(x, middle - tall), (x, middle + tall)], 1.35, color).filter(|_| tall > 0.1)
    });
    let pale = signal(on, PALE);
    let single = single.iter().zip([-1., 1.]).flat_map(|(ear, side)| {
        let ear = ear
            .iter()
            .map(move |&(ms, gain)| (x(ms), side * tall(gain)));
        ear.map(move |(x, tall)| line(b, &[(x, middle), (x, middle + tall)], 1., pale))
    });
    shapes(
        [look::ground(b), zero]
            .into_iter()
            .chain(dense)
            .chain(single),
    )
}

/// How far the space has stepped back in the last seconds, from the top down.
pub(super) fn strip(b: Rect, _: &Room, with: &With) -> Vec<Shape> {
    let ground = with.is_ducking.then(|| look::ground(b)).flatten();
    let points: Vec<_> = with.ducked.iter().copied().map(place(b)).collect();
    let line = parts::reduction::strip(&points, b.top(), with.on, true);
    ground.into_iter().chain(line).collect()
}
