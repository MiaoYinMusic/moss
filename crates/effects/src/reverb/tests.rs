//! Measure the Reverb. The limits are what a listener would begin to notice.

mod presets;

use super::{Reverb, SPACES, reverb_cuts, reverb_decay, reverb_echoes, reverb_wash};
use crate::tests::{RATE, TRANSPORT, event, noise};
use crate::{Controls, Dsp, Effect, create};
use moss_audio_engine::{AudioProcessor, Transport};
use std::f64::consts::{PI, TAU};
use std::time::Instant;

const NAMES: [&str; 6] = ["Room", "Hall", "Plate", "Chamber", "Bloom", "Foil"];
const ROOM: usize = 0;
const HALL: usize = 1;
const PLATE: usize = 2;
const CHAMBER: usize = 3;
const BLOOM: usize = 4;
const FOIL: usize = 5;
const ALL: [usize; 6] = [ROOM, HALL, PLATE, CHAMBER, BLOOM, FOIL];
/// The decay for which each space was made.
const OWN: [f64; 6] = [0.6, 2.4, 1.8, 1.2, 6., 1.4];

const TYPE: u16 = 0;
const SIZE: u16 = 1;
const DECAY: u16 = 2;
const DAMPING: u16 = 4;
const MODULATION: u16 = 7;
const DISTANCE: u16 = 12;
const FREEZE: u16 = 20;
const SHIMMER: u16 = 21;

type Sound = [Vec<f32>; 2];

/// Only the wet sound, with open cuts and without a delay before it.
fn wet(space: usize, knobs: &[(u16, f64)], rate: f64) -> (Box<dyn AudioProcessor>, Controls) {
    let mut all = vec![
        (TYPE, space as f64),
        (3, 0.),
        (5, 20.),
        (6, 20000.),
        (10, 0.),
        (11, 100.),
    ];
    all.extend(knobs);
    create(Effect::Reverb, rate, &all)
}

fn play(p: &mut dyn AudioProcessor, mut sound: Sound) -> Sound {
    let now = Instant::now();
    let [l, r] = &mut sound;
    for (l, r) in l.chunks_mut(512).zip(r.chunks_mut(512)) {
        p.process(&TRANSPORT, &[], now, l, r);
    }
    sound
}

fn impulse(space: usize, knobs: &[(u16, f64)], sides: [f32; 2], seconds: f64) -> [Vec<f64>; 2] {
    impulse_at(RATE, space, knobs, sides, seconds)
}

fn impulse_at(
    rate: f64,
    space: usize,
    knobs: &[(u16, f64)],
    sides: [f32; 2],
    seconds: f64,
) -> [Vec<f64>; 2] {
    let sound = sides.map(|x| {
        let mut sound = vec![0.; (seconds * rate) as usize];
        sound[0] = x;
        sound
    });
    let sound = play(&mut *wet(space, knobs, rate).0, sound);
    sound.map(|it| it.into_iter().map(f64::from).collect())
}

fn decibels(power: f64) -> f64 {
    10. * power.max(1e-30).log10()
}

fn energy(x: &[f64]) -> f64 {
    x.iter().map(|x| x * x).sum()
}

/// In place. Without scaling, and always forwards.
fn transform(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    assert!(n.is_power_of_two());
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let angles = (0..n / 2).map(|k| (-TAU * k as f64 / n as f64).sin_cos());
    let table: Vec<_> = angles.collect();
    let mut half = 1;
    while half < n {
        let step = n / (2 * half);
        for start in (0..n).step_by(2 * half) {
            for k in 0..half {
                let (s, c) = table[k * step];
                let (a, b) = (start + k, start + k + half);
                let (x, y) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - x, im[a] - y);
                re[a] += x;
                im[a] += y;
            }
        }
        half *= 2;
    }
}

/// The power in each step of `rate / 2 / len`.
fn spectrum(x: &[f64], len: usize) -> Vec<f64> {
    let mut re = x[..x.len().min(len)].to_vec();
    re.resize(len, 0.);
    let mut im = vec![0.; len];
    transform(&mut re, &mut im);
    let power = re.iter().zip(&im).map(|(a, b)| a * a + b * b);
    power.take(len / 2).collect()
}

/// The mean power between two frequencies.
fn band(power: &[f64], rate: f64, low: f64, high: f64) -> f64 {
    let step = rate / (2 * power.len()) as f64;
    let bins = &power[(low / step) as usize..=(high / step) as usize];
    bins.iter().sum::<f64>() / bins.len() as f64
}

/// What is left of a sound where `gain` lets it through.
fn filtered(x: &[f64], rate: f64, gain: impl Fn(f64) -> f64) -> Vec<f64> {
    let n = 2 * x.len().next_power_of_two();
    let mut re = x.to_vec();
    re.resize(n, 0.);
    let mut im = vec![0.; n];
    transform(&mut re, &mut im);
    for k in 0..n {
        let gain = gain(k.min(n - k) as f64 * rate / n as f64) / n as f64;
        // Forwards again with the conjugate is backwards.
        (re[k], im[k]) = (gain * re[k], -gain * im[k]);
    }
    transform(&mut re, &mut im);
    re.truncate(x.len());
    re
}

/// A band around `hz` that is this many octaves wide.
fn around(hz: f64, width: f64) -> impl Fn(f64) -> f64 {
    move |f| (-0.5 * ((f.max(1e-3) / hz).log2() / (width / 2.)).powi(2)).exp()
}

/// The time for 60 dB, from the way between −5 and −35 dB of the energy that is still to come.
fn decay(x: &[f64], rate: f64) -> f64 {
    let mut rest = energy(x);
    let (all, mut from, mut to) = (rest, 0, 0);
    for (i, x) in x.iter().enumerate() {
        rest -= x * x;
        let level = decibels(rest / all);
        from += usize::from(level > -5.);
        if level < -35. {
            to = i;
            break;
        }
    }
    2. * (to - from) as f64 / rate
}

/// How many samples around `ms` stand out, against noise (1).
fn density(x: &[f64], ms: f64) -> f64 {
    let (at, half) = ((ms * 48.) as usize, 480);
    let part = &x[at.saturating_sub(half)..at + half];
    let usual = (energy(part) / part.len() as f64).sqrt();
    let count = part.iter().filter(|x| x.abs() > usual).count();
    count as f64 / part.len() as f64 / 0.317_31
}

/// How much single frequencies stand out of the tail. Noise has 2.
fn ringing(x: &[f64]) -> f64 {
    let power = spectrum(&x[7200..], x.len().next_power_of_two());
    let (mut sum, mut hz) = (0., 200.);
    for _ in 0..16 {
        let step = RATE / 2. / power.len() as f64;
        let bins = &power[(hz / step) as usize..(hz * 1.26 / step) as usize];
        let mean = bins.iter().sum::<f64>() / bins.len() as f64;
        sum += energy(bins) / bins.len() as f64 / (mean * mean);
        hz *= 1.26;
    }
    sum / 16.
}

fn correlation([l, r]: &[Vec<f64>; 2], range: std::ops::Range<usize>) -> f64 {
    let (l, r) = (&l[range.clone()], &r[range]);
    let both: f64 = l.iter().zip(r).map(|(a, b)| a * b).sum();
    both / (energy(l) * energy(r)).sqrt()
}

/// The level between two frequencies against the middle ones.
fn colour(sound: &[Vec<f64>; 2], low: f64, high: f64) -> f64 {
    let [l, r] = sound.each_ref().map(|x| spectrum(x, 1 << 18));
    let of = |low, high| band(&l, RATE, low, high) + band(&r, RATE, low, high);
    decibels(of(low, high) / of(500., 2000.))
}

/// The level that music would have: every octave counts the same.
fn level(sound: &[Vec<f64>; 2]) -> f64 {
    let [l, r] = sound.each_ref().map(|x| spectrum(x, 1 << 18));
    let bands = (0..60).map(|i| 20. * 2f64.powf(f64::from(i) / 6.));
    let bands = bands.map(|hz| band(&l, RATE, hz, hz * 1.12) + band(&r, RATE, hz, hz * 1.12));
    decibels(bands.sum::<f64>() / 60.)
}

/// The greatest level above 2 kHz around a change, against the tone of 220 Hz that sounds. Both
/// ears count together, because the tone can be very soft in one of them.
fn click(from: &[(u16, f64)], to: &[(u16, f64)]) -> f64 {
    let (mut p, controls) = wet(HALL, from, RATE);
    let tone = |frames: std::ops::Range<usize>| -> Vec<f32> {
        let phase = frames.map(|i| TAU * 220. * i as f64 / RATE);
        phase.map(|x| 0.3 * x.sin() as f32).collect()
    };
    let half = 48000 * 3 / 2;
    let before = play(&mut *p, [tone(0..half), tone(0..half)]);
    for (id, value) in to {
        controls.set(*id, *value);
    }
    let after = play(&mut *p, [tone(half..2 * half), tone(half..2 * half)]);
    let sound: [Vec<f64>; 2] = std::array::from_fn(|c| {
        let all = before[c].iter().chain(&after[c]);
        all.map(|x| f64::from(*x)).collect()
    });
    let of = |sound: &[Vec<f64>; 2], range: std::ops::Range<usize>| {
        let sum: f64 = sound.iter().map(|x| energy(&x[range.clone()])).sum();
        sum / range.len() as f64
    };
    // A low cut can hide the tone before the change or after it.
    let usual = of(&sound, half - 24000..half).max(of(&sound, 2 * half - 24000..2 * half));
    let high = sound
        .each_ref()
        .map(|x| filtered(x, RATE, |hz| 1. / (1. + (2000. / hz.max(1.)).powi(16))));
    // Neither the beginning nor the end, where the tone itself is cut.
    let parts = (half - 480..half + 60000).step_by(240);
    let loudest = parts.map(|at| of(&high, at..at + 240)).fold(0., f64::max);
    decibels(loudest / usual)
}

fn check(what: &str, space: usize, value: f64, good: std::ops::RangeInclusive<f64>) {
    eprintln!("{what:40} {:8} {value:8.2}  {good:?}", NAMES[space]);
    assert!(good.contains(&value), "{what}, {}: {value}", NAMES[space]);
}

#[test]
fn every_space_rings_as_long_as_the_knob_says() {
    for space in ALL {
        for seconds in [0.4, 0.8, 2.4, 10.] {
            if space == BLOOM && seconds < 0.8 {
                continue; // It takes 0.3 s until it is there.
            }
            let knobs = [(DECAY, seconds), (DISTANCE, 100.)];
            let [x, _] = impulse(space, &knobs, [1.; 2], (seconds * 1.3f64).max(1.2));
            let time = decay(&filtered(&x, RATE, around(1000., 1.)), RATE);
            let error = 100. * (time / seconds - 1.);
            check(&format!("decay {seconds} s, %"), space, error, -8. ..=8.);
        }
    }
}

#[test]
fn it_is_dense_soon_and_has_no_hole() {
    for (space, soon) in [
        (ROOM, 30.),
        (CHAMBER, 30.),
        (HALL, 80.),
        (PLATE, 15.),
        (FOIL, 15.),
    ] {
        let own = OWN[space];
        let sound = impulse(space, &[(DECAY, own)], [1.; 2], 2f64.max(1.2 * own));
        let x = &sound[0];
        let first = x.iter().position(|x| x.abs() > 1e-5).unwrap() as f64 / 48.;
        let is_dense = |ms: i32| density(x, f64::from(ms)) >= 0.8;
        let last = (10..160).rev().find(|ms| !is_dense(*ms)).unwrap_or(10);
        check(
            "dense after ms",
            space,
            f64::from(last) + 1. - first,
            -10. ..=soon,
        );

        // The level in steps of 5 ms against the straight line of the tail.
        let steps: Vec<f64> = (0..150)
            .map(|i| i * 240..i * 240 + 240)
            .map(|i| decibels(energy(&sound[0][i.clone()]) + energy(&sound[1][i])))
            .collect();
        let tail = &steps[24..];
        let n = tail.len() as f64;
        let mean = tail.iter().sum::<f64>() / n;
        let centre = |i: usize| i as f64 - (n - 1.) / 2.;
        let (mut over, mut under) = (0., 0.);
        for (i, y) in tail.iter().enumerate() {
            over += centre(i) * (y - mean);
            under += centre(i).powi(2);
        }
        let line = |i: usize| mean + over / under * (i as f64 - 24. - (n - 1.) / 2.);
        let hole = (2..12).map(|i| steps[i] - line(i)).fold(f64::MAX, f64::min);
        check("deepest hole, dB", space, hole, -7. ..=20.);
    }
}

#[test]
fn no_space_rings_at_single_pitches() {
    for (space, own) in OWN.into_iter().enumerate() {
        let ringing = |knobs: &[(u16, f64)], seconds: f64| {
            let [l, r] = impulse(space, knobs, [1.; 2], 1.5 * seconds + 0.6);
            (ringing(&l) + ringing(&r)) / 2.
        };
        check("ringing", space, ringing(&[(DECAY, own)], own), 1. ..=2.8);
        let still = ringing(&[(DECAY, own), (MODULATION, 0.)], own);
        check("ringing without movement", space, still, 1. ..=3.1);
        let small = ringing(&[(SIZE, 25.)], 2.4);
        check("ringing at Size 25 %", space, small, 1. ..=4.8);
    }
}

#[test]
fn the_bass_is_even_and_the_ears_hear_different_sounds() {
    for space in ALL {
        // Low Decay would hide what the layout does.
        let sound = impulse(space, &[], [1.; 2], 3.);
        let late = 3840..96000;
        check("ears, later", space, correlation(&sound, late), -0.1..=0.1);
        if space != BLOOM {
            check(
                "ears, first 80 ms",
                space,
                correlation(&sound, 0..3840),
                -0.1..=0.1,
            );
        }
        let low = decibels(SPACES[space].low) * 0.5;
        for sides in [[1., 1.], [1., -1.]] {
            let bass = colour(&impulse(space, &[], sides, 3.), 28., 71.) - low;
            check("bass, dB", space, bass, -1.5..=1.5);
        }
    }
}

#[test]
fn a_source_on_the_left_is_heard_there() {
    for space in ALL {
        let sound = impulse(space, &[], [1., 0.], 0.5);
        let side = decibels(energy(&sound[0][..2400]) / energy(&sound[1][..2400]));
        let has_reflections = SPACES[space].shape(1., 0, RATE).has_reflections;
        let good = if has_reflections {
            3. ..=9.
        } else {
            -1.5..=1.5
        };
        check("left against right, 50 ms, dB", space, side, good);
        if has_reflections {
            let first = sound
                .each_ref()
                .map(|x| x.iter().position(|x| x.abs() > 1e-4));
            assert!(first[0] < first[1], "{}", NAMES[space]);
        }
    }
}

#[test]
fn type_size_and_distance_keep_the_level() {
    let of =
        |space, knobs: &[(u16, f64)], seconds| level(&impulse(space, knobs, [1., -0.3], seconds));
    let hall = of(HALL, &[], 3.);
    for space in ALL {
        let default = of(space, &[], 3.);
        check("level against Hall, dB", space, default - hall, -1. ..=1.);
        for size in [25., 175.] {
            let size = of(space, &[(SIZE, size)], 3.) - default;
            check("level by Size, dB", space, size, -1. ..=1.);
        }
        for distance in [0., 30., 100.] {
            let distance = of(space, &[(DISTANCE, distance)], 3.) - default;
            check("level by Distance, dB", space, distance, -1.3..=1.3);
        }
        let decays = of(space, &[(DECAY, 20.)], 12.) - of(space, &[(DECAY, 0.3)], 1.);
        check("level by Decay, dB", space, decays, 0. ..=5.5);
    }
}

#[test]
fn damping_works_near_and_far_and_foil_is_warm() {
    for (space, own) in OWN.into_iter().enumerate() {
        for distance in [15., 35., 60.] {
            let [open, dull] = [0., 100.].map(|damping| {
                let knobs = [(DECAY, own), (DISTANCE, distance), (DAMPING, damping)];
                colour(
                    &impulse(space, &knobs, [1.; 2], 1.5 * own.min(2.)),
                    4000.,
                    12000.,
                )
            });
            check("way of Damping, dB", space, open - dull, 1. ..=20.);
        }
    }
    let [plate, foil] = [PLATE, FOIL].map(|space| {
        let [x, _] = impulse(space, &[(DISTANCE, 100.)], [1.; 2], 3.);
        decay(&filtered(&x, RATE, around(4000., 1.)), RATE)
    });
    check(
        "Foil against Plate at 4 kHz, %",
        FOIL,
        100. * foil / plate,
        50. ..=80.,
    );
}

#[test]
fn every_change_of_the_space_is_free_of_clicks() {
    for a in ALL {
        for b in (0..6).filter(|b| *b != a) {
            let click = click(&[(TYPE, a as f64)], &[(TYPE, b as f64)]);
            check(&format!("{} to, dB", NAMES[a]), b, click, -200. ..=-60.);
        }
    }
}

#[test]
fn a_knob_that_jumps_does_not_click() {
    for space in [ROOM, HALL, PLATE] {
        for p in Effect::Reverb.parameters().iter().skip(1) {
            if [FREEZE, SHIMMER].contains(&p.id) {
                continue; // These add other tones to the one that is played.
            }
            for end in [0., 1.] {
                let start = p.from_unit(1. - end);
                // Its own way to the other end is no click.
                let old = [(TYPE, space as f64), (p.id, start)];
                let click = click(&old, &[(p.id, p.from_unit(end))]);
                check(
                    &format!("{} to {end}, dB", p.name),
                    space,
                    click,
                    -200. ..=-60.,
                );
            }
        }
    }
}

/// A tone while a knob moves from one end to the other: how much sounds beside it, more than
/// 30 Hz away.
fn beside_a_tone(space: usize, id: u16) -> f64 {
    const MOVES: usize = 4 * RATE as usize;
    let (mut p, _) = wet(space, &[], RATE);
    // It rings steadily before the knob moves.
    let settles = 2 * RATE as usize;
    let mut sound = vec![];
    for from in (0..settles + MOVES).step_by(128) {
        let at = from.saturating_sub(settles) as f32 / MOVES as f32;
        let tone = |i: usize| 0.3 * (TAU * 440. * i as f64 / RATE).sin() as f32;
        let mut l: Vec<_> = (from..from + 128).map(tone).collect();
        let mut r = l.clone();
        let moved = [event(0, id.into(), at)];
        p.process(&TRANSPORT, &moved, Instant::now(), &mut l, &mut r);
        sound.extend(l.into_iter().map(f64::from));
    }
    let moving = sound[settles..].iter().enumerate();
    let shaped: Vec<_> = moving
        .map(|(i, x)| x * (PI * i as f64 / MOVES as f64).sin().powi(2))
        .collect();
    let power = spectrum(&shaped, 1 << 19);
    let bin = |hz: f64| (hz / (RATE / 2.) * power.len() as f64) as usize;
    let tone: f64 = power[bin(410.)..=bin(470.)].iter().sum();
    decibels((power.iter().sum::<f64>() - tone) / tone)
}

/// Each change of the space fades to the next one. Short fades one behind the other rattle.
#[test]
fn a_knob_of_the_space_that_moves_does_not_rattle() {
    for space in ALL {
        for id in [SIZE, 3] {
            let beside = beside_a_tone(space, id);
            check("beside a tone, dB", space, beside, -99. ..=-28.);
        }
    }
}

#[test]
fn other_sample_rates_ring_as_long() {
    for space in [ROOM, HALL, PLATE] {
        let times = |rate: f64| {
            let [x, _] = impulse_at(rate, space, &[], [1.; 2], 3.);
            [125., 1000., 4000.].map(|hz| decay(&filtered(&x, rate, around(hz, 1.)), rate))
        };
        let usual = times(48000.);
        for rate in [44100., 96000., 192000.] {
            for (a, b) in times(rate).into_iter().zip(usual) {
                check(
                    &format!("decay at {rate} Hz, %"),
                    space,
                    100. * a / b,
                    94. ..=106.,
                );
            }
        }
    }
}

#[test]
fn it_sleeps_when_nothing_rings_and_wakes_like_a_new_one() {
    let sound = noise(24000);
    for space in ALL {
        let (mut p, controls) = wet(space, &[(DECAY, 0.5), (MODULATION, 0.)], RATE);
        let first = play(&mut *p, [sound.clone(), sound.clone()]);
        let [tail, _] = play(&mut *p, [vec![0.; 192_000], vec![0.; 192_000]]);
        let end = tail.iter().rposition(|x| *x != 0.).unwrap();
        assert!(end < 180_000, "{}: {end}", NAMES[space]);
        assert!(tail[end - 63..].iter().all(|x| x.abs() < 3e-6));
        // The picture falls to silence, too, and does not keep the last thing it saw.
        controls.recent(&mut []);
        play(&mut *p, [vec![0.; 512], vec![0.; 512]]);
        let mut seen = [1.; 512];
        assert_eq!(controls.recent(&mut seen), 512);
        assert_eq!(seen, [0.; 512]);
        // It begins inside of a cell this time.
        play(&mut *p, [vec![0.; 17], vec![0.; 17]]);
        assert!(play(&mut *p, [sound.clone(), sound.clone()]) == first);
    }
}

/// The highs lose so much in each round that hardly anything of them comes back.
#[test]
fn a_short_dull_tail_leaves_nothing_behind() {
    for (space, size, decay, damping) in [
        (ROOM, 100., 0.2, 100.),
        (BLOOM, 100., 0.3, 100.),
        (BLOOM, 175., 0.4, 85.),
        (FOIL, 100., 0.2, 100.),
        (FOIL, 175., 0.3, 85.),
    ] {
        let set = [(SIZE, size), (DECAY, decay), (DAMPING, damping)];
        let after = |freeze: f64| {
            let (mut p, controls) = wet(space, &set, RATE);
            play(&mut *p, [noise(480_000), noise(480_000)]);
            let left = rest(&mut *p, 5.);
            controls.set(FREEZE, freeze);
            rest(&mut *p, 0.5);
            play(&mut *p, [noise(24_000), noise(24_000)]);
            (left, rest(&mut *p, 1.))
        };
        let (left, tail) = after(0.);
        let last = left[0].iter().rposition(|x| *x != 0.).unwrap_or_default();
        check("asleep after s", space, last as f64 / RATE, 0. ..=3.);
        // What is left would be held, and the next sound would have no tail.
        let (_, other) = after(1.);
        let less = decibels(energy(&other[0]) / energy(&tail[0]));
        check("tail after a hold of nothing", space, less, -0.5..=0.5);
    }
}

/// The tail in the panel is that of the space, wherever Dry and Wet stand.
#[test]
fn the_picture_shows_the_space_and_not_the_mix() {
    let sound = noise(24000);
    let watched = |knobs: &[(u16, f64)]| {
        let (mut p, controls) = wet(HALL, knobs, RATE);
        controls.recent(&mut []);
        let played = play(&mut *p, [sound.clone(), vec![0.; 24000]]);
        let mut seen = [0.; 512];
        assert_eq!(controls.recent(&mut seen), 512);
        (played, seen)
    };
    let ([l, r], seen) = watched(&[]);
    assert!(seen.iter().any(|x| x.abs() > 1e-3));
    let end = 24000 - 512;
    for (i, seen) in seen.iter().enumerate() {
        let middle = 0.5 * (l[end + i] + r[end + i]);
        assert!((seen - middle).abs() < 1e-6, "{i}: {seen} {middle}");
    }
    let ([dry, _], in_a_mix) = watched(&[(10, 100.), (11, 0.)]);
    assert!(dry == sound);
    assert!(in_a_mix == seen);
}

/// So a window can say how loud the space is on both sides, whatever Width does.
#[test]
fn a_window_sees_both_sides_of_the_space() {
    let sound = noise(24000);
    for width in [0., 60., 100.] {
        let (mut p, controls) = wet(HALL, &[(9, width)], RATE);
        controls.recent(&mut []);
        let [l, r] = play(&mut *p, [sound.clone(), vec![0.; 24000]]);
        let (mut left, mut right) = ([0.; 512], [0.; 512]);
        assert_eq!(controls.recent_pair(&mut left, &mut right), 512);
        for (heard, seen) in [(l, left), (r, right)] {
            let far = heard[24000 - 512..].iter().zip(seen);
            let far = far.map(|(heard, seen)| (heard - seen).abs());
            assert!(far.fold(0., f32::max) < 1e-6, "Width {width}");
        }
    }
}

#[test]
fn a_grown_type_is_reached_by_a_curve() {
    let (mut p, controls) = wet(HALL, &[], RATE);
    let position = Effect::Reverb.parameters()[0].to_unit(FOIL as f64);
    let (mut l, mut r) = ([0.; 512], [0.; 512]);
    let events = [event(100, TYPE.into(), position as f32)];
    p.process(&TRANSPORT, &events, Instant::now(), &mut l, &mut r);
    assert_eq!(controls.heard(TYPE), FOIL as f64);
}

/// The value of a knob, of these or the one at the factory.
fn knobs(set: &[(u16, f64)]) -> impl Fn(u16) -> f64 {
    move |id| match set.iter().find(|it| it.0 == id) {
        Some((_, value)) => *value,
        None => Effect::Reverb.parameter(id).unwrap().default,
    }
}

#[test]
fn the_curve_says_how_long_each_band_rings() {
    for (space, own) in OWN.into_iter().enumerate() {
        for set in [
            vec![(DECAY, own.max(0.8))],
            vec![(DECAY, 2.4), (DAMPING, 90.), (13, 160.), (14, 400.)],
            vec![(DECAY, 5.), (DAMPING, 20.), (13, 50.), (15, 3000.)],
        ] {
            let mut all = vec![(TYPE, space as f64), (DISTANCE, 100.)];
            all.extend(&set);
            let [x, _] = impulse(space, &all, [1.; 2], 1.3 * set[0].1.max(1.) * 1.6);
            for hz in [1000., 4000., 8000.] {
                let says = reverb_decay(&knobs(&all), hz);
                if says < 0.5 {
                    continue; // The filter that measures rings about as long.
                }
                let time = decay(&filtered(&x, RATE, around(hz, 1. / 6.)), RATE);
                let error = 100. * (time / says - 1.);
                check(
                    &format!("{hz} Hz against {says:.2} s, %"),
                    space,
                    error,
                    -10. ..=10.,
                );
            }
        }
    }
}

#[test]
fn low_decay_moves_only_the_lows() {
    let time = |low: f64, hz: f64| {
        let [x, _] = impulse(CHAMBER, &[(DECAY, 2.), (13, low)], [1.; 2], 6.);
        decay(&filtered(&x, RATE, around(hz, 1. / 3.)), RATE)
    };
    let [short, long] = [50., 200.].map(|low| time(low, 70.));
    check(
        "Low Decay 200 against 50 at 70 Hz",
        CHAMBER,
        long / short,
        2.5..=4.5,
    );
    let [short, long] = [50., 200.].map(|low| time(low, 3000.));
    check("the same at 3 kHz", CHAMBER, long / short, 0.93..=1.07);
}

#[test]
fn the_cuts_fall_as_their_curve_says() {
    let open = impulse(HALL, &[(MODULATION, 0.)], [1.; 2], 2.);
    let set = [(MODULATION, 0.), (5, 200.), (6, 4000.)];
    let cut = impulse(HALL, &set, [1.; 2], 2.);
    let [open, cut] = [open, cut].map(|it| spectrum(&it[0], 1 << 17));
    for hz in [50., 100., 200., 400., 1000., 4000., 8000., 14000.] {
        let [open, cut] = [&open, &cut].map(|it| band(it, RATE, hz * 0.97, hz * 1.03));
        let says = reverb_cuts(&knobs(&set), RATE, hz);
        check(
            &format!("{hz} Hz, dB"),
            HALL,
            decibels(cut / open) - says,
            -0.5..=0.5,
        );
    }
    // 3 dB at the knob, 12 dB for each octave.
    for (hz, good) in [(200., -3.01), (50., -24.1), (4000., -3.01)] {
        assert!((reverb_cuts(&knobs(&set), RATE, hz) - good).abs() < 0.1);
    }
}

/// The first frame after the dry sound that is not silent.
fn arrival(set: &[(u16, f64)], bpm: f64) -> usize {
    let mut all = vec![(TYPE, 0.), (SIZE, 25.), (10, 0.), (11, 100.)];
    all.extend(set);
    let (mut p, _) = create(Effect::Reverb, RATE, &all);
    let transport = Transport { bpm, ..TRANSPORT };
    let mut at = None;
    for block in 0..200 {
        let (mut l, mut r) = ([0.; 512], [0.; 512]);
        if block == 0 {
            (l[0], r[0]) = (1., 1.);
        }
        p.process(&transport, &[], Instant::now(), &mut l, &mut r);
        let here = l.iter().position(|x| x.abs() > 1e-4);
        at = at.or(here.map(|i| 512 * block + i));
    }
    at.unwrap()
}

#[test]
fn a_synced_pre_delay_follows_the_tempo() {
    let first = arrival(&[(3, 0.)], 120.);
    assert_eq!(arrival(&[(3, 100.)], 120.) - first, 4800);
    // An eighth is half of a beat.
    let eighth = [(3, 100.), (16, 1.), (17, 10.)];
    for (bpm, frames) in [(120., 12_000), (90., 16_000), (60., 24_000)] {
        assert_eq!(arrival(&eighth, bpm) - first, frames, "{bpm}");
        let says = reverb_echoes(&knobs(&eighth), bpm).pre_ms;
        assert!((says * 48. - frames as f64).abs() < 1.);
    }
}

/// It stays on the beat, and the memory for the delay is always enough.
#[test]
fn a_note_that_is_too_long_is_halved() {
    let first = arrival(&[(3, 0.)], 120.);
    let quarter = [(16, 1.), (17, 13.)];
    // 3 s and 1.5 s do not fit into 1 s.
    for (bpm, frames) in [(20., 36_000), (40., 36_000), (60., 48_000)] {
        assert_eq!(arrival(&quarter, bpm) - first, frames, "{bpm}");
    }
}

#[test]
fn only_recent_input_leaves_a_pending_reverb_echo() {
    let (mut p, _) = wet(ROOM, &[(3, 250.)], RATE);
    rest(&mut *p, 0.1);
    assert!(!p.has_pending_echo());

    let mut input = [0.; 64];
    input[63] = 0.5;
    play(&mut *p, [input.to_vec(), input.to_vec()]);
    assert!(p.has_pending_echo());
    rest(&mut *p, 0.5);
    assert!(!p.has_pending_echo());

    play(&mut *p, [input.to_vec(), input.to_vec()]);
    assert!(p.has_pending_echo());
    p.silence();
    assert!(!p.has_pending_echo());
}

#[test]
fn the_picture_shows_the_first_reflections_where_they_are_heard() {
    for size in [100., 175.] {
        let set = [(3, 30.), (8, 0.), (DISTANCE, 0.), (SIZE, size)];
        let echoes = reverb_echoes(&knobs(&[&set[..], &[(TYPE, ROOM as f64)]].concat()), 120.);
        let sound = impulse(ROOM, &set, [1.; 2], 0.2);
        for (ear, first) in sound.iter().zip(echoes.first) {
            let start = first.iter().map(|it| it.0).fold(f64::MAX, f64::min);
            let heard = ear.iter().position(|x| x.abs() > 1e-3).unwrap() as f64 / 48.;
            // The two allpasses in front of the reflections only delay them at Diffusion 0.
            check("first reflection, ms late", ROOM, heard - start, 4.0..=4.3);
        }
    }
    assert!(
        reverb_echoes(&knobs(&[(TYPE, PLATE as f64)]), 120.)
            .first
            .iter()
            .flatten()
            .all(|it| it.1 == 0.)
    );
}

/// The spaces without single reflections and without a chirp, which moves the lows a little.
#[test]
fn the_picture_shows_the_first_wash_as_it_is_heard() {
    for (space, size, diffusion) in [
        (BLOOM, 100., 100.),
        (BLOOM, 60., 40.),
        (BLOOM, 130., 0.),
        (FOIL, 175., 80.),
        (FOIL, 150., 0.),
    ] {
        let set = [(3, 40.), (8, diffusion), (DISTANCE, 0.), (SIZE, size)];
        let wash = reverb_wash(&knobs(&[&set[..], &[(TYPE, space as f64)]].concat()));
        let sound = impulse(space, &set, [1.; 2], 0.24);
        let all: f64 = sound.iter().map(|ear| 0.5 * energy(ear)).sum();
        let shown: f64 = wash.iter().map(|gain| gain * gain).sum();
        for (i, gain) in wash.iter().enumerate() {
            let from = 1920 + 480 * i;
            let heard: f64 = sound
                .iter()
                .map(|x| 0.5 * energy(&x[from..from + 480]))
                .sum();
            let (heard, shown) = (heard / all, gain * gain / shown);
            let note = format!("{}, {size} %, {diffusion}, {i}", NAMES[space]);
            assert!(
                (heard - shown).abs() < 0.04,
                "{note}: {heard:.3}, {shown:.3}"
            );
        }
    }
    // Beside the reflections it has the right size: the energy of both together is 1.
    for (space, wash, both) in [(ROOM, 0., 1.), (HALL, 0.25, 1.), (PLATE, 0.36, 0.36)] {
        let set = [(TYPE, space as f64)];
        let values = knobs(&set);
        let shown: f64 = reverb_wash(&values).iter().map(|gain| gain * gain).sum();
        check("the wash", space, shown, wash - 1e-6..=wash + 1e-6);
        let first = reverb_echoes(&values, 120.).first;
        let first: f64 = first.iter().flatten().map(|it| 0.5 * it.1 * it.1).sum();
        check(
            "all first sound",
            space,
            first + shown,
            both - 0.01..=both + 0.01,
        );
    }
}

#[test]
fn the_first_sound_arrives_later_in_a_larger_space() {
    let at = |space: usize, size: f64| {
        let set = [(TYPE, space as f64), (SIZE, size), (3, 20.)];
        reverb_echoes(&knobs(&set), 120.).arrives_ms
    };
    assert_eq!([at(BLOOM, 100.), at(BLOOM, 50.)], [160., 90.]);
    assert!(at(ROOM, 100.) < at(PLATE, 100.) && at(PLATE, 100.) < at(HALL, 100.));
}

/// Bloom showed it 51 ms late, 191 ms after the sound.
#[test]
fn the_picture_shows_the_tail_where_its_first_sound_is_heard() {
    let mut wrong = vec![];
    for space in ALL {
        for diffusion in [0., 5., 20., 50., 100.] {
            for (size, pre) in [(100., 0.), (40., 0.), (175., 30.)] {
                // At this Distance only the tail is heard.
                let set = [(DISTANCE, 100.), (SIZE, size), (3, pre), (8, diffusion)];
                let all = [&set[..], &[(TYPE, space as f64)]].concat();
                let shown = reverb_echoes(&knobs(&all), 120.).tail_from_ms;
                let [l, r] = impulse(space, &set, [1.; 2], 1.);
                let both: Vec<_> = l
                    .iter()
                    .zip(&r)
                    .map(|(l, r)| l.abs().max(r.abs()))
                    .collect();
                let most = both.iter().copied().fold(0., f64::max);
                let first = both.iter().position(|x| *x > 0.01 * most).unwrap();
                let heard = first as f64 / 48.;
                println!(
                    "{}, Size {size}, Diffusion {diffusion}: shown at {shown:.1} ms, heard at {heard:.1}",
                    NAMES[space]
                );
                if (shown - heard).abs() > 5. {
                    wrong.push((NAMES[space], size, diffusion, shown, heard));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:.1?}");
}

/// Four seconds of a voice, then the gap after it with the noise of the track.
fn sung(ducking: f64, gain: f32, gap: f32) -> (Vec<f64>, f32) {
    let set = [(DECAY, 4.), (DISTANCE, 100.), (18, ducking)];
    let (mut p, controls) = wet(HALL, &set, RATE);
    let voice: Vec<f32> = noise(192_000).iter().map(|x| x * gain).collect();
    let rest: Vec<f32> = noise(192_000).iter().map(|x| x * gain * gap).collect();
    let [mut l, _] = play(&mut *p, [voice.clone(), voice]);
    let reduction = controls.meters().reduction;
    l.extend(
        play(&mut *p, [rest.clone(), rest])
            .into_iter()
            .next()
            .unwrap(),
    );
    (l.into_iter().map(f64::from).collect(), reduction)
}

fn difference(a: &[f64], b: &[f64], seconds: std::ops::Range<f64>) -> f64 {
    let range = (seconds.start * RATE) as usize..(seconds.end * RATE) as usize;
    decibels(energy(&a[range.clone()]) / energy(&b[range]))
}

#[test]
fn the_tail_steps_back_under_a_voice_at_every_level_and_returns() {
    for gain in [1., 0.01] {
        let (ducked, reduction) = sung(12., gain, 0.003);
        let (usual, none) = sung(0., gain, 0.003);
        let under = difference(&ducked, &usual, 2. ..4.);
        check("under the voice, dB", HALL, under, -12.5..=-11.5);
        assert!((reduction - 12.).abs() < 0.5 && none == 0.);
        let back = difference(&ducked, &usual, 4.5..4.6);
        check("half a second after it", HALL, back, -1. ..=0.1);
        // The hiss of a track is no voice.
        let later = difference(&ducked, &usual, 5. ..7.);
        check("noise 50 dB below", HALL, later, -2. ..=0.1);
    }
}

#[test]
fn silence_shows_no_reduction() {
    let (mut p, controls) = wet(HALL, &[(18, 24.)], RATE);
    play(&mut *p, [noise(48_000), noise(48_000)]);
    assert!(controls.meters().reduction > 20.);
    play(&mut *p, [vec![0.; 192_000], vec![0.; 192_000]]);
    play(&mut *p, [vec![0.; 512], vec![0.; 512]]);
    assert_eq!(controls.meters().reduction, 0.);
}

#[test]
fn sync_listens_to_the_tempo_and_freeze_to_the_transport() {
    let reverb = Reverb::new(RATE);
    let listens = |set: &[(u16, f64)]| {
        let value = knobs(set);
        let values: Vec<_> = Effect::Reverb
            .parameters()
            .iter()
            .map(|p| value(p.id))
            .collect();
        (
            reverb.listens_to_tempo(&values),
            reverb.listens_to_transport(&values),
        )
    };
    assert_eq!(listens(&[]), (false, false));
    assert_eq!(listens(&[(16, 1.)]), (true, false));
    assert_eq!(listens(&[(FREEZE, 1.)]), (false, true));
}

/// Plays `seconds` of silence.
fn rest(p: &mut dyn AudioProcessor, seconds: f64) -> [Vec<f64>; 2] {
    let n = (seconds * RATE) as usize;
    play(p, [vec![0.; n], vec![0.; n]]).map(|x| x.into_iter().map(f64::from).collect())
}

#[test]
fn freeze_holds_a_sparse_tail_between_echoes() {
    let power = |freeze: bool| {
        let set = [
            (SIZE, 100.),
            (DECAY, 0.4),
            (DISTANCE, 100.),
            (DAMPING, 0.),
            (MODULATION, 0.),
            (8, 0.),
            (SHIMMER, 0.),
        ];
        let (mut p, controls) = wet(ROOM, &set, RATE);
        let mut sound = vec![0.; 1280];
        sound[0] = 0.25;
        play(&mut *p, [sound.clone(), sound]);
        // The cell before 1280 is empty, but some copies have yet to reach the ends of the lines.
        if freeze {
            controls.set(FREEZE, 1.);
        }
        let [l, r] = rest(&mut *p, 2.);
        [0..48_000, 48_000..96_000].map(|second| energy(&l[second.clone()]) + energy(&r[second]))
    };
    let [first, later] = power(false);
    assert!(first > 0. && later < first * 1e-6);
    let [first, later] = power(true);
    let change = decibels(later / first);
    assert!((-1. ..=1.).contains(&change), "{change} dB");
}

#[test]
fn a_held_tail_keeps_its_level_and_its_highs() {
    for space in ALL {
        let set = [(DECAY, 3.), (DISTANCE, 100.), (SHIMMER, 100.)];
        let (mut p, controls) = wet(space, &set, RATE);
        play(&mut *p, [noise(48_000), noise(48_000)]);
        controls.set(FREEZE, 1.);
        rest(&mut *p, 1.);
        let start = rest(&mut *p, 4.);
        rest(&mut *p, 30.);
        controls.set(SIZE, 40.);
        controls.set(TYPE, ((space + 1) % 6) as f64);
        rest(&mut *p, 22.);
        let end = rest(&mut *p, 4.);
        let of = |x: &[Vec<f64>; 2]| energy(&x[0]) + energy(&x[1]);
        let change = decibels(of(&end) / of(&start));
        check("held for a minute, dB", space, change, -0.5..=0.5);
        let high = |x: &[Vec<f64>; 2]| {
            let [l, r] = x
                .each_ref()
                .map(|x| energy(&filtered(x, RATE, around(8000., 1.))));
            l + r
        };
        let change = decibels(high(&end) / high(&start));
        check("the same at 8 kHz, dB", space, change, -1. ..=1.);
        // Without a change it would ring at the same few pitches for ever.
        let [a, b] = [&start, &end].map(|x| {
            let power = spectrum(&x[0], 1 << 18);
            let step = RATE / 2. / power.len() as f64;
            let bins = &power[(500. / step) as usize..(1000. / step) as usize];
            let mean = bins.iter().sum::<f64>() / bins.len() as f64;
            bins.iter().map(|x| x - mean).collect::<Vec<_>>()
        });
        let len = a.len();
        let same = correlation(&[a, b], 0..len);
        check("pitches as a minute before", space, same, -1. ..=0.5);
        // It rings on like any other tail when it is let go.
        controls.set(FREEZE, 0.);
        rest(&mut *p, 4.);
        let after = rest(&mut *p, 4.);
        assert!(of(&after) < 1e-3 * of(&start));
    }
}

#[test]
fn only_what_rings_can_be_held() {
    let usual = level(&impulse(HALL, &[], [1.; 2], 3.));
    let tail = |p: &mut dyn AudioProcessor| {
        let mut sound = [vec![0.; 144_000], vec![0.; 144_000]];
        (sound[0][0], sound[1][0]) = (1., 1.);
        level(&play(p, sound).map(|x| x.into_iter().map(f64::from).collect()))
    };
    let check = |what: &str, p: &mut dyn AudioProcessor| {
        check(what, HALL, tail(p) - usual, -0.5..=0.5);
    };
    check(
        "a song that starts frozen, dB",
        &mut *wet(HALL, &[(FREEZE, 1.)], RATE).0,
    );

    let (mut p, controls) = wet(HALL, &[], RATE);
    rest(&mut *p, 0.1);
    controls.set(FREEZE, 1.);
    rest(&mut *p, 0.1);
    check("switched on in silence, dB", &mut *p);

    let (mut p, controls) = wet(HALL, &[], RATE);
    let faint: Vec<_> = noise(512).iter().map(|x| x * 1e-8).collect();
    play(&mut *p, [faint.clone(), faint]);
    controls.set(FREEZE, 1.);
    rest(&mut *p, 3.);
    check("too soft to be heard, dB", &mut *p);

    // A jump empties the tank.
    let (mut p, controls) = wet(HALL, &[], RATE);
    play(&mut *p, [noise(24_000), noise(24_000)]);
    controls.set(FREEZE, 1.);
    rest(&mut *p, 1.);
    p.silence();
    check("after a jump, dB", &mut *p);
}

#[test]
fn a_window_knows_whether_a_tail_is_held() {
    let is_held = |controls: &Controls| controls.meters().held;
    let sound = || [noise(4800), noise(4800)];
    // Freeze that is on from the start holds nothing.
    let (mut p, controls) = wet(HALL, &[(FREEZE, 1.)], RATE);
    play(&mut *p, sound());
    assert!(!is_held(&controls));

    let (mut p, controls) = wet(HALL, &[], RATE);
    play(&mut *p, sound());
    assert!(!is_held(&controls));
    controls.set(FREEZE, 1.);
    rest(&mut *p, 0.1);
    assert!(is_held(&controls));
    controls.set(FREEZE, 0.);
    rest(&mut *p, 0.1);
    assert!(!is_held(&controls));

    // Stop ends it, and the switch stays on.
    play(&mut *p, sound());
    controls.set(FREEZE, 1.);
    rest(&mut *p, 0.1);
    assert!(is_held(&controls));
    let stopped = Transport {
        playing: false,
        ..TRANSPORT
    };
    p.process(
        &stopped,
        &[],
        Instant::now(),
        &mut [0.; 256],
        &mut [0.; 256],
    );
    assert!(!is_held(&controls));
    assert_eq!(controls.get(FREEZE), 1.);
}

/// The window shows them as without effect meanwhile.
#[test]
fn what_is_quiet_while_held_changes_nothing() {
    let held = |turned: Option<u16>| {
        let (mut p, controls) = wet(HALL, &[(SHIMMER, 20.)], RATE);
        play(&mut *p, [noise(24_000), noise(24_000)]);
        controls.set(FREEZE, 1.);
        rest(&mut *p, 0.5);
        assert!(controls.meters().held);
        if let Some(id) = turned {
            let p = &Effect::Reverb.parameters()[usize::from(id)];
            let unit = p.to_unit(controls.get(id));
            controls.set(id, p.from_unit(if unit < 0.5 { 0.9 } else { 0.1 }));
        }
        rest(&mut *p, 1.)
    };
    let before = held(None);
    for id in [TYPE, SIZE, DECAY, DAMPING, MODULATION, 13, 14, 15, SHIMMER] {
        assert!(held(Some(id)) == before, "parameter {id}");
    }
    assert!(held(Some(DISTANCE)) != before, "this one goes on working");
}

#[test]
fn letting_go_of_a_quiet_hold_leaves_the_reverb_ready_for_new_sound() {
    let set = [
        (SIZE, 100.),
        (DECAY, 0.2),
        (DISTANCE, 100.),
        (DAMPING, 0.),
        (MODULATION, 0.),
        (8, 0.),
        (SHIMMER, 0.),
    ];
    let usual = impulse(ROOM, &set, [0.25; 2], 0.12);
    let usual = energy(&usual[0]) + energy(&usual[1]);
    // At −107 dB the line fed at frame 816 gets about 1.1e-6, but after the echoes
    // spread out the sum on either side peaks below 0.4e-6.
    for db in -114..=-99 {
        let (mut p, controls) = wet(ROOM, &set, RATE);
        let mut faint = vec![0.; 832];
        faint[0] = 10f64.powf(f64::from(db) / 20.) as f32;
        play(&mut *p, [faint.clone(), faint]);
        controls.set(FREEZE, 1.);
        rest(&mut *p, 0.32);
        controls.set(FREEZE, 0.);
        rest(&mut *p, 0.24);
        let mut sound = vec![0.; 5760];
        sound[0] = 0.25;
        let power: f64 = play(&mut *p, [sound.clone(), sound])
            .iter()
            .flatten()
            .map(|&x| f64::from(x).powi(2))
            .sum();
        let change = decibels(power / usual);
        assert!(
            (-1. ..=1.).contains(&change),
            "{db} dB before Freeze, {change} dB after"
        );
    }
}

#[test]
fn a_hold_ends_when_the_song_stops() {
    let (mut p, controls) = wet(HALL, &[(DECAY, 0.5)], RATE);
    play(&mut *p, [noise(24_000), noise(24_000)]);
    controls.set(FREEZE, 1.);
    let held = rest(&mut *p, 2.);
    assert!(energy(&held[0][48_000..]) > 1.);
    let stopped = Transport {
        playing: false,
        ..TRANSPORT
    };
    let mut last = [1f32; 512];
    let mut other = [0.; 512];
    for _ in 0..400 {
        (last, other) = ([0.; 512], [0.; 512]);
        p.process(&stopped, &[], Instant::now(), &mut last, &mut other);
    }
    assert_eq!((last, other), ([0.; 512], [0.; 512]));
    // Also while the song stands still, the switch holds what rings.
    controls.set(FREEZE, 0.);
    let (mut l, mut r) = ([0.5; 512], [0.5; 512]);
    p.process(&stopped, &[], Instant::now(), &mut l, &mut r);
    controls.set(FREEZE, 1.);
    let mut sum = 0.;
    for _ in 0..400 {
        let (mut l, mut r) = ([0.; 512], [0.; 512]);
        p.process(&stopped, &[], Instant::now(), &mut l, &mut r);
        sum = l.iter().map(|x| x * x).sum::<f32>();
    }
    assert!(sum > 1e-4, "{sum}");
}

#[test]
fn every_knob_does_something_in_every_space() {
    let voice = |knobs: &[(u16, f64)], space: usize| {
        // Only turning it on begins a hold.
        let (now, first): (Vec<_>, Vec<_>) = knobs.iter().partition(|it| it.0 == FREEZE);
        let (mut p, controls) = wet(space, &first, RATE);
        let mut sound = noise(24_000);
        sound.resize(36_000, 0.);
        let [mut l, _] = play(&mut *p, [sound.clone(), sound.clone()]);
        for (id, value) in now {
            controls.set(id, value);
        }
        let mut again = noise(12_000);
        again.resize(48_000, 0.);
        l.extend(&play(&mut *p, [again.clone(), again])[0]);
        l.into_iter().map(f64::from).collect::<Vec<_>>()
    };
    for space in ALL {
        for p in Effect::Reverb.parameters().iter().skip(1) {
            let with = match p.id {
                17 => vec![(16, 1.)],
                19 => vec![(18, 12.)],
                16 => vec![(17, 10.)],
                14 => vec![(13, 50.)],
                _ => vec![],
            };
            let usual = voice(&with, space);
            let change = [0., 1.].map(|end| {
                let mut with = with.clone();
                with.push((p.id, p.from_unit(end)));
                let other = voice(&with, space);
                let change: Vec<_> = usual.iter().zip(&other).map(|(a, b)| a - b).collect();
                decibels(energy(&change) / energy(&usual))
            });
            let change = change[0].max(change[1]);
            check(
                &format!("{} changes, dB", p.name),
                space,
                change,
                -40. ..=60.,
            );
        }
    }
}

/// How much a held note moves in level (dB) and in pitch (cents).
fn wander(space: usize, hz: f64) -> [f64; 2] {
    let tone: Vec<f32> = (0..7 * 48_000 + 24_000)
        .map(|i| (0.3 * (TAU * hz * f64::from(i) / RATE).sin()) as f32)
        .collect();
    let [x, _] = play(&mut *wet(space, &[], RATE).0, [tone.clone(), tone.clone()]);
    // Against the tone itself, in the mean over whole windows of 1/12 s.
    let at = |i: usize| {
        let (mut re, mut im) = (0., 0.);
        for (t, x) in x[i..i + 4000].iter().enumerate() {
            let window = (PI * t as f64 / 4000.).sin().powi(2);
            let (sin, cos) = (TAU * hz * (i + t) as f64 / RATE).sin_cos();
            re += window * f64::from(*x) * cos;
            im -= window * f64::from(*x) * sin;
        }
        (decibels(re * re + im * im), im.atan2(re))
    };
    // Before that, one still hears that the note began.
    let steps: Vec<_> = (4 * 48_000..tone.len() - 4000)
        .step_by(480)
        .map(at)
        .collect();
    let cents = steps.windows(2).map(|it| {
        let turned = (it[1].1 - it[0].1) / TAU;
        (turned - turned.round()) * 100. / hz * 1731.
    });
    let spread = |x: Vec<f64>| {
        let mean = x.iter().sum::<f64>() / x.len() as f64;
        (x.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    };
    [
        spread(steps.iter().map(|it| it.0).collect()),
        spread(cents.collect()),
    ]
}

#[test]
fn a_held_note_stays_steady() {
    for space in ALL {
        let notes: Vec<_> = (0..12)
            .map(|i| wander(space, 110. * 2f64.powf(f64::from(i) / 3.)))
            .collect();
        let median = |k: usize| {
            let mut all: Vec<_> = notes.iter().map(|it| it[k]).collect();
            all.sort_by(f64::total_cmp);
            (all[5] + all[6]) / 2.
        };
        check("a held note, dB", space, median(0), 0. ..=3.);
        check("a held note, cents", space, median(1), 0. ..=1.);
    }
}

/// A jump in the song happens on the audio thread, where 3 MB would take too long to clear.
#[test]
fn forgetting_costs_no_more_than_a_block() {
    let (mut p, _) = wet(HALL, &[], RATE);
    let mut best = f64::MAX;
    for _ in 0..20 {
        play(&mut *p, [noise(512), noise(512)]);
        let start = Instant::now();
        p.silence();
        best = best.min(start.elapsed().as_nanos() as f64);
    }
    assert!(best < 5000., "{best} ns");
}

#[test]
fn shimmer_climbs_by_octaves_and_always_dies_away() {
    // The octave of a note that is played for a second, a second after it.
    let octave = |shimmer: f64| {
        let set = [(DECAY, 4.), (DISTANCE, 100.), (SHIMMER, shimmer)];
        let (mut p, _) = wet(HALL, &set, RATE);
        let tone = (0..48_000).map(|i| (0.3 * (TAU * 500. * f64::from(i) / RATE).sin()) as f32);
        let tone: Vec<f32> = tone.collect();
        play(&mut *p, [tone.clone(), tone]);
        let power = spectrum(&rest(&mut *p, 2.)[0], 1 << 17);
        decibels(band(&power, RATE, 980., 1020.) / band(&power, RATE, 480., 520.))
    };
    check(
        "octave against the note, off",
        HALL,
        octave(0.),
        -200. ..=-40.,
    );
    check("the same with Shimmer 60", HALL, octave(60.), -15. ..=5.);
    // Grains that do not fade into each other rustle between the octaves of a note.
    let (mut p, _) = wet(HALL, &[(DISTANCE, 100.), (SHIMMER, 100.)], RATE);
    let tone = (0..4 * 48_000).map(|i| (0.3 * (TAU * 500. * f64::from(i) / RATE).sin()) as f32);
    let tone: Vec<f32> = tone.collect();
    let [x, _] = play(&mut *p, [tone.clone(), tone]);
    let x = &x[2 * 48_000..];
    let faded = x.iter().enumerate();
    let faded = faded.map(|(i, x)| f64::from(*x) * (PI * i as f64 / 96_000.).sin().powi(2));
    let power = spectrum(&faded.collect::<Vec<_>>(), 1 << 17);
    let rustle = band(&power, RATE, 2500., 3500.) / band(&power, RATE, 480., 4020.);
    check(
        "between the octaves, dB",
        HALL,
        decibels(rustle),
        -200. ..=-60.,
    );
    for space in ALL {
        let (mut p, _) = wet(
            space,
            &[(DECAY, 20.), (SHIMMER, 100.), (DISTANCE, 100.)],
            RATE,
        );
        play(&mut *p, [noise(48_000), noise(48_000)]);
        let [start, later] = [0; 2].map(|_| energy(&rest(&mut *p, 8.)[0]));
        check(
            "Shimmer 100, dB in 8 s",
            space,
            decibels(later / start),
            -200. ..=-15.,
        );
    }
}

fn nanoseconds(space: usize, knobs: &[(u16, f64)], copies: usize, block: usize) -> f64 {
    let mut all: Vec<_> = (0..copies)
        .map(|_| {
            create(Effect::Reverb, RATE, &{
                let mut all = vec![(TYPE, space as f64)];
                all.extend(knobs);
                all
            })
        })
        .collect();
    let input = noise(48000);
    let mut times = Vec::new();
    for round in 0..12 {
        let start = Instant::now();
        let mut frames = 0;
        for l in input
            .chunks_exact(block)
            .take(48000 / copies.min(8) / block)
        {
            for (p, _) in &mut all {
                let (mut a, mut b) = ([0.; 512], [0.; 512]);
                a[..block].copy_from_slice(l);
                b[..block].copy_from_slice(l);
                p.process(&TRANSPORT, &[], start, &mut a[..block], &mut b[..block]);
                std::hint::black_box((&a, &b));
                frames += block;
            }
        }
        if round > 1 {
            times.push(start.elapsed().as_nanos() as f64 / frames as f64);
        }
    }
    least(times)
}

/// Other programs run beside a measurement, and only ever make it longer.
fn least(times: impl IntoIterator<Item = f64>) -> f64 {
    times.into_iter().fold(f64::MAX, f64::min)
}

/// A curve gives another Size in each cell, so there is always a fade.
fn moving_size(space: usize) -> f64 {
    let (mut p, _) = wet(space, &[], RATE);
    let input = noise(48_000);
    least((0..12).map(|_| {
        let start = Instant::now();
        for (i, x) in input.as_chunks::<64>().0.iter().enumerate() {
            let (mut l, mut r) = ([0.; 64], [0.; 64]);
            l.copy_from_slice(x);
            r.copy_from_slice(x);
            let position = 0.2 + 0.6 * i as f32 / 750.;
            let events = [event(0, SIZE.into(), position)];
            p.process(&TRANSPORT, &events, start, &mut l, &mut r);
            std::hint::black_box((&l, &r));
        }
        start.elapsed().as_nanos() as f64 / 48_000.
    }))
}

#[test]
#[ignore = "run with --release -- --ignored --nocapture"]
fn cost_of_every_space() {
    for copies in [1, 40] {
        for space in ALL {
            let cost = nanoseconds(space, &[], copies, 256);
            eprintln!("COST {copies:2} {:8} {cost:6.1} ns a frame", NAMES[space]);
        }
    }
    for (name, set) in [
        ("Ducking", vec![(18, 12.)]),
        ("Shimmer", vec![(SHIMMER, 50.)]),
        ("Modulation", vec![(MODULATION, 100.)]),
        ("no Modulation", vec![(MODULATION, 0.)]),
    ] {
        let cost = nanoseconds(HALL, &set, 1, 256);
        eprintln!("COST  1 Hall with {name:14} {cost:6.1}");
    }
    for space in ALL {
        let cost = moving_size(space);
        eprintln!("COST  1 {:8} while Size moves {cost:6.1}", NAMES[space]);
    }
    for space in [HALL, PLATE] {
        for block in [32, 64, 128, 512] {
            let cost = nanoseconds(space, &[], 40, block);
            eprintln!("COST 40 {:8} block {block:3} {cost:6.1}", NAMES[space]);
        }
    }
}

/// On a computer that does not round tiny numbers to zero, they cost a hundred times as much.
#[test]
#[ignore = "run with --release -- --ignored --nocapture"]
fn a_tail_that_dies_away_costs_no_more() {
    for space in ALL {
        let (mut p, _) = wet(space, &[], RATE);
        let mut time = |sound: Sound| {
            let start = Instant::now();
            play(&mut *p, sound);
            start.elapsed().as_nanos() as f64 / 4800.
        };
        let quiet = || [vec![0.; 4800], vec![0.; 4800]];
        let loud = least((0..10).map(|_| time([noise(4800), noise(4800)])));
        let quiet: Vec<_> = (0..20)
            .map(|_| least((0..5).map(|_| time(quiet()))))
            .collect();
        let worst = quiet.iter().copied().fold(0., f64::max);
        eprintln!(
            "COST {:8} noise {loud:.1}, then at most {worst:.1} in half a second",
            NAMES[space]
        );
        assert!(worst < 1.5 * loud);
    }
}
