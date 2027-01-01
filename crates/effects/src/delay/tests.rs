//! Measure the echoes: their times, levels and tones, clicks, repeated bits and the picture.

mod presets;

use super::*;
use crate::tests::{RATE, TRANSPORT, noise};
use crate::{Controls, Effect, Parameter, create};
use moss_audio_engine::{AudioProcessor, NoteEvent, Plan, PlanClip, PlanTrack, Transport};
use std::{
    f64::consts::{PI, TAU},
    time::Instant,
};

/// Only the echoes, and no filter.
const OPEN: [(u16, f64); 4] = [(6, 20.), (7, 20000.), (10, 0.), (11, 100.)];

/// A Delay in a song that goes on from one piece to the next.
struct Song {
    processor: Box<dyn AudioProcessor>,
    controls: Controls,
    transport: Transport,
    block: usize,
}

impl Song {
    fn new(knobs: &[(u16, f64)]) -> Self {
        Self::at(RATE, knobs)
    }

    fn at(rate: f64, knobs: &[(u16, f64)]) -> Self {
        let knobs: Vec<_> = OPEN.iter().chain(knobs).copied().collect();
        let (processor, controls) = create(Effect::Delay, rate, &knobs);
        Self {
            processor,
            controls,
            transport: TRANSPORT,
            block: 512,
        }
    }

    fn stereo(&mut self, l: &[f32], r: &[f32]) -> [Vec<f32>; 2] {
        let mut sound = [l.to_vec(), r.to_vec()];
        let [l, r] = &mut sound;
        for (l, r) in l.chunks_mut(self.block).zip(r.chunks_mut(self.block)) {
            self.processor
                .process(&self.transport, &[], Instant::now(), l, r);
            if self.transport.playing {
                self.transport.position_samples += l.len() as i64;
            }
        }
        sound
    }

    fn play(&mut self, sound: &[f32]) -> [Vec<f32>; 2] {
        self.stereo(sound, sound)
    }
}

fn click(frames: usize) -> Vec<f32> {
    let mut sound = vec![0.; frames];
    sound[0] = 1.;
    sound
}

fn decibels(x: f64) -> f64 {
    20. * x.max(1e-15).log10()
}

/// The response at a frequency of what is in a short piece of sound.
fn response(sound: &[f32], hz: f64) -> f64 {
    let (mut re, mut im) = (0., 0.);
    for (i, x) in sound.iter().enumerate() {
        let (s, c) = (TAU * hz * i as f64 / RATE).sin_cos();
        re += f64::from(*x) * c;
        im += f64::from(*x) * s;
    }
    decibels(re.hypot(im))
}

#[test]
fn the_picture_says_when_echoes_come() {
    let cases: [(f64, &[(u16, f64)]); 5] = [
        (120., &[]),
        (97., &[(1, 11.), (5, 25.), (3, 60.)]),
        (97., &[(1, 11.), (5, -30.), (3, 60.), (4, 1.)]),
        (120., &[(0, 0.), (2, 121.3), (3, 80.), (4, 1.), (11, 40.)]),
        (120., &[(0, 0.), (2, 121.3), (3, 80.), (5, 10.)]),
    ];
    for (bpm, knobs) in cases {
        let mut song = Song::new(knobs);
        song.transport.bpm = bpm;
        // So quiet that nothing has to be held.
        let quiet = |x: &f32| 0.25 * x;
        let sound: Vec<_> = click(3 * RATE as usize).iter().map(quiet).collect();
        let loud = |heard: Vec<f32>| heard.iter().map(|x| 4. * x).collect::<Vec<_>>();
        let sound = song.play(&sound).map(loud);
        let echoes = delay_echoes(&|id| song.controls.get(id), bpm);
        assert!(echoes.len() > 3);
        let mut heard = 0;
        for echo in echoes.iter().filter(|echo| echo.ms < 2990.) {
            let at = (echo.ms * 0.001 * RATE).round() as usize;
            let near = &sound[echo.side][at - 200..at + 200];
            let peak = near.iter().map(|x| x.abs()).fold(0., f32::max);
            let place = near.iter().position(|x| x.abs() == peak).unwrap();
            let level = response(near, 1000.);
            heard += 1;
            // Each time is rounded to a whole frame.
            let late = place.abs_diff(200);
            assert!(late <= 1 + heard / 2, "{knobs:?} {echo:?} {late}");
            // The filters in the loop take a little each time.
            let most = 0.12 * heard as f64;
            assert!((level - echo.gain_db).abs() < most, "{echo:?} {level}");
        }
        // Nothing else sounds.
        let loud = |sound: &Vec<f32>| {
            let mut count = 0;
            let mut quiet = 0;
            // A click gets a little wider each time, but no weaker.
            for near in sound.windows(32) {
                let power = near.iter().map(|x| x * x).sum::<f32>();
                quiet = if power > 1e-6 { 0 } else { quiet + 1 };
                count += usize::from(quiet == 300);
            }
            count
        };
        let silence_before = 2;
        assert_eq!(
            loud(&sound[0]) + loud(&sound[1]) - silence_before,
            heard,
            "{knobs:?}"
        );
    }
}

#[test]
fn the_picture_says_how_wide_echoes_are() {
    for width in [0., 50., 100.] {
        for ping_pong in [0., 1.] {
            let knobs = [
                (0, 0.),
                (2, 100.),
                (3, 50.),
                (4, ping_pong),
                (16, 1.),
                (18, 200.),
                (20, width),
            ];
            let mut song = Song::new(&knobs);
            let echoes = delay_echoes(&|id| song.controls.get(id), 120.);
            let sound: Vec<_> = click(SECOND).iter().map(|x| x * 0.25).collect();
            let heard = song.play(&sound);
            for ms in [100., if ping_pong == 0. { 200. } else { 300. }] {
                let at = (ms * 48.) as usize;
                for (side, sound) in heard.iter().enumerate() {
                    let level = decibels(4. * f64::from(sound[at].abs()));
                    let mut drawn = echoes
                        .iter()
                        .filter(|echo| echo.ms == ms && echo.side == side);
                    if level > -60. {
                        let echo = drawn.next().expect("an echo on this side");
                        assert!(
                            (level - echo.gain_db).abs() < 0.1,
                            "{knobs:?} {echo:?} {level}"
                        );
                    }
                    assert!(drawn.next().is_none(), "{knobs:?} {ms} ms, side {side}");
                }
            }
        }
    }
}

#[test]
fn what_is_too_quiet_or_too_much_is_not_in_the_picture() {
    let echoes = |knobs: &[(u16, f64)]| {
        let (_, controls) = create(Effect::Delay, RATE, knobs);
        delay_echoes(&|id| controls.get(id), 120.)
    };
    assert_eq!(echoes(&[(11, 0.)]), []);
    assert_eq!(echoes(&[(3, 0.)]).len(), 2);
    assert_eq!(echoes(&[(3, 110.)]).len(), 64);
    assert_eq!(echoes(&[(3, 110.), (4, 1.)]).len(), 64);
    let quietest = echoes(&[(3, 50.)]).last().unwrap().gain_db;
    assert!((-60.0..-54.0).contains(&quietest));
}

/// Rising without end, so that each sample says when it was played.
struct Clock(usize);

impl Clock {
    const STEP: f64 = 1e-5;

    /// How long both sides wait at each frame of the next piece, in milliseconds.
    fn waits(&mut self, song: &mut Song, frames: usize) -> [Vec<f64>; 2] {
        let from = self.0;
        self.0 += frames;
        let ramp: Vec<_> = (from..self.0)
            .map(|i| (i as f64 * Self::STEP) as f32)
            .collect();
        let heard = song.play(&ramp);
        heard.map(|heard| {
            let ages = heard.iter().enumerate();
            ages.map(|(i, y)| ((from + i) as f64 - f64::from(*y) / Self::STEP) * 1000. / RATE)
                .collect()
        })
    }
}

fn tone(hz: f64, level: f64, frames: usize) -> Vec<f32> {
    let level = 10_f64.powf(level / 20.);
    (0..frames)
        .map(|i| (level * (TAU * hz * i as f64 / RATE).sin()) as f32)
        .collect()
}

fn rms(sound: &[f32]) -> f64 {
    let power: f64 = sound.iter().map(|x| f64::from(*x).powi(2)).sum();
    (power / sound.len() as f64).sqrt()
}

/// What two sounds have not in common, in decibels below the first.
fn difference(a: &[f32], b: &[f32]) -> f64 {
    let apart: Vec<_> = a.iter().zip(b).map(|(a, b)| a - b).collect();
    decibels(rms(&apart) / rms(a))
}

const SECOND: usize = RATE as usize;

#[test]
fn the_first_echo_is_the_sound_itself() {
    for ms in [100., 333.3] {
        let mut song = Song::new(&[(0, 0.), (2, ms), (3, 0.)]);
        let mut sound = noise(6000);
        sound.resize(SECOND, 0.);
        let heard = song.play(&sound);
        let wait = (ms * 48_f64).round() as usize;
        for heard in heard {
            assert!(heard[..wait].iter().all(|x| *x == 0.));
            assert!(heard[wait..wait + 6000] == sound[..6000]);
        }
    }
}

#[test]
fn the_highs_last_at_every_tempo() {
    for bpm in (60..=200).step_by(7).map(f64::from) {
        let mut song = Song::new(&[(3, 100.)]);
        song.transport.bpm = bpm;
        let wait = (30. / bpm * RATE).round() as usize;
        let mut sound = tone(10_000., -20., wait / 2);
        for (i, x) in sound.iter_mut().enumerate() {
            *x *= (TAU * i as f64 / wait as f64).sin().powi(2) as f32;
        }
        sound.resize(9 * wait, 0.);
        let [heard, _] = song.play(&sound);
        let echo = |n: usize| rms(&heard[n * wait..n * wait + wait / 2]);
        let lost = decibels(echo(8) / echo(1));
        assert!(lost.abs() < 0.1, "{bpm} BPM: {lost:.3} dB");
    }
}

/// Also through the curve that Drive needs, and at each rate of a song about the same.
#[test]
fn drive_takes_no_highs() {
    for rate in [44100., 48000., 96000.] {
        let mut song = Song::at(rate, &[(0, 0.), (2, 250.), (3, 100.), (13, 6.)]);
        let wait = (0.25 * rate) as usize;
        let turn = |i: usize| TAU * i as f64 / rate;
        let mut sound: Vec<_> = (0..wait / 2)
            .map(|i| (1e-3 * (10_000. * turn(i)).sin() * (2. * turn(i)).sin().powi(2)) as f32)
            .collect();
        sound.resize(9 * wait, 0.);
        let [heard, _] = song.play(&sound);
        let echo = |n: usize| rms(&heard[n * wait..n * wait + wait / 2]);
        let lost = decibels(echo(8) / echo(1));
        assert!(lost.abs() < 0.5, "{rate} Hz: {lost:.2} dB");
    }
}

#[test]
fn a_full_loop_neither_grows_nor_overflows() {
    for ms in [1., 3.3, 10., 40., 250.] {
        // The default cuts, too, and only one of them.
        for cuts in [[20., 20000.], [80., 12000.], [20., 12000.], [21., 20000.]] {
            let knobs = [(0, 0.), (2, ms), (3, 100.), (6, cuts[0]), (7, cuts[1])];
            let mut song = Song::new(&knobs);
            let burst: Vec<_> = noise(9600).iter().map(|x| x * 0.01).collect();
            song.play(&burst);
            let mut seconds = (0..20).map(|_| rms(&song.play(&vec![0.; SECOND])[0]));
            let first = seconds.next().unwrap();
            let last = seconds.last().unwrap();
            assert!(first > 1e-4);
            assert!(last <= first * 1.0001, "{ms} ms {cuts:?}: {first} {last}");
        }
    }
}

#[test]
fn a_glide_bends_the_pitch_by_an_octave_at_most_and_arrives() {
    for (from, to, seconds) in [(500., 250., 1.), (250., 2000., 5.)] {
        let mut song = Song::new(&[(0, 0.), (2, from), (3, 0.), (9, 0.)]);
        let mut clock = Clock(0);
        clock.waits(&mut song, SECOND);
        song.controls.set(2, to);
        let [waits, _] = clock.waits(&mut song, 6 * SECOND);
        for pair in waits.windows(100).skip(30) {
            let speed = (pair[99] - pair[0]) / 99. * 48.;
            assert!((-1.02..0.52).contains(&speed), "{speed}");
        }
        let there = waits.iter().position(|wait| (wait - to).abs() < 1.);
        let there = there.unwrap() as f64 / RATE;
        assert!(there < seconds, "{from} to {to} ms: {there} s");
        assert!((waits.last().unwrap() - to).abs() < 0.01);
    }
}

/// A ramp of the tempo comes as `TempoMap` makes it: one step for each sixteenth.
#[test]
fn the_heads_follow_a_ramp_of_the_tempo_without_a_crossfade() {
    for (from, to, beats, late) in [
        (120., 125., 16., 1.),
        (120., 140., 16., 3.),
        (90., 84., 8., 4.),
    ] {
        // A quarter.
        let mut song = Song::new(&[(1, 13.), (3, 0.)]);
        song.transport.bpm = from;
        let mut clock = Clock(0);
        clock.waits(&mut song, 2 * SECOND);
        let steps = (beats * 4.) as usize;
        for step in 0..=steps {
            let bpm = from + (to - from) * step as f64 / steps as f64;
            song.transport.bpm = bpm;
            let [waits, _] = clock.waits(&mut song, (15. / bpm * RATE) as usize);
            for wait in &waits {
                assert!((wait - 60_000. / bpm).abs() < late, "{bpm} BPM: {wait}");
            }
            // A crossfade would be over in 20 ms.
            let fastest = waits.windows(480).map(|w| (w[479] - w[0]).abs());
            let fastest = fastest.fold(0., f64::max);
            assert!(fastest < 0.45, "{bpm} BPM: {fastest} ms in 10 ms");
        }
    }
}

#[test]
fn another_note_and_another_time_are_one_crossfade() {
    let mut song = Song::new(&[(3, 0.)]);
    let mut clock = Clock(0);
    clock.waits(&mut song, SECOND);
    for (id, value, ms) in [
        (1, 11., 375.),
        (1, 12., 1000. / 3.),
        (0, 0., 250.),
        (2, 280., 280.),
    ] {
        song.controls.set(id, value);
        let [waits, _] = clock.waits(&mut song, SECOND / 3);
        let ms = (ms * 48_f64).round() / 48.;
        assert!((waits[48 * 23] - ms).abs() < 0.01, "{}", waits[48 * 23]);
        assert!((waits[48 * 5] - ms).abs() > 1.);
        assert!((waits.last().unwrap() - ms).abs() < 0.01);
    }
}

/// Otherwise a bounce, which begins there, would sound different for seconds.
#[test]
fn a_time_that_changes_with_a_jump_of_the_song_does_not_glide() {
    let mut song = Song::new(&[(0, 0.), (2, 250.), (3, 0.), (9, 0.)]);
    let mut clock = Clock(0);
    clock.waits(&mut song, SECOND);
    song.transport.position_samples = 10_000_037;
    song.controls.set(2, 200.);
    let [waits, _] = clock.waits(&mut song, SECOND);
    assert!((waits[48 * 23] - 200.).abs() < 0.01);

    // The same after a start.
    song.transport.playing = false;
    clock.waits(&mut song, SECOND);
    song.transport.playing = true;
    song.controls.set(2, 1000.);
    let [waits, _] = clock.waits(&mut song, SECOND);
    assert!((waits[48 * 23] - 1000.).abs() < 0.01);
}

/// A preset is another sound and no hand on Time.
#[test]
fn a_loaded_preset_does_not_glide() {
    let load = |knobs: &[(u16, f64)]| {
        let mut song = Song::new(&[(0, 0.), (2, 250.), (3, 0.), (9, 0.)]);
        let mut clock = Clock(0);
        clock.waits(&mut song, SECOND);
        for (id, value) in knobs {
            song.controls.set(*id, *value);
        }
        clock.waits(&mut song, SECOND)[0].clone()
    };
    // None of the others changes what is heard here.
    let waits = load(&[(2, 500.), (14, 1.), (18, 300.), (24, 500.)]);
    assert!((waits[48 * 23] - 500.).abs() < 0.01, "{}", waits[48 * 23]);
    // Two hands can turn three knobs.
    let waits = load(&[(2, 500.), (14, 1.), (24, 500.)]);
    assert!(waits[48 * 100] < 350., "{}", waits[48 * 100]);
}

/// The place where a wave, in an endless tone, does not go on as it did.
fn click_beside(sound: &[f32], hz: f64, above: bool) -> f64 {
    const N: usize = 1 << 17;
    let edge = 4800;
    let mut wave: Vec<[f64; 2]> = (0..N)
        .map(|i| {
            let fade = (i.min(N - 1 - i) as f64 / edge as f64).min(1.);
            [f64::from(sound[i]) * fade, 0.]
        })
        .collect();
    fourier(&mut wave, 1.);
    let bin = hz / RATE * N as f64;
    for (i, x) in wave.iter_mut().enumerate() {
        let i = i.min(N - i) as f64;
        if (i > bin) != above {
            *x = [0.; 2];
        }
    }
    fourier(&mut wave, -1.);
    let rest: Vec<_> = wave[2 * edge..N - 2 * edge]
        .iter()
        .map(|x| (x[0] / N as f64) as f32)
        .collect();
    rest.chunks(240).map(rms).fold(0., f64::max)
}

fn fourier(x: &mut [[f64; 2]], sign: f64) {
    let n = x.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            x.swap(i, j);
        }
    }
    let mut half = 1;
    while half < n {
        let turn: Vec<_> = (0..half)
            .map(|k| (sign * -PI * k as f64 / half as f64).sin_cos())
            .collect();
        for pair in x.chunks_exact_mut(2 * half) {
            let (a, b) = pair.split_at_mut(half);
            for ((a, b), (s, c)) in a.iter_mut().zip(b).zip(&turn) {
                let y = [b[0] * c - b[1] * s, b[0] * s + b[1] * c];
                *b = [a[0] - y[0], a[1] - y[1]];
                *a = [a[0] + y[0], a[1] + y[1]];
            }
        }
        half *= 2;
    }
}

/// A knob jumps while a steady tone sounds. The worst 5 ms beside the tone, in decibels below
/// it. The third tone is left out where the harmonics of the tone itself would be measured.
fn assert_no_click(name: &str, before: &[(u16, f64)], after: &[(u16, f64)], skipped: &[f64]) {
    for (hz, edge, above) in [
        (55., 1000., true),
        (220., 3000., true),
        (1000., 6000., true),
        (5000., 1000., false),
    ] {
        if skipped.contains(&hz) {
            continue;
        }
        let start = [(0, 0.), (2, 300.), (3, 40.), (6, 80.), (7, 12000.)];
        let mut song = Song::new(&[&start, before].concat());
        let sound = tone(hz, -12., 4 * SECOND);
        song.play(&sound[..SECOND]);
        let [mut l, mut r] = song.play(&sound[SECOND..2 * SECOND]);
        for (id, value) in after {
            song.controls.set(*id, *value);
        }
        let [a, b] = song.play(&sound[2 * SECOND..]);
        l.extend(a);
        r.extend(b);
        for sound in [l, r] {
            let click = decibels(click_beside(&sound, edge, above)) + 15.;
            assert!(click < -48., "{name}, {hz} Hz: {click:.0} dB");
        }
    }
}

#[test]
fn no_knob_of_the_line_clicks() {
    let none: &[(u16, f64)] = &[];
    for (name, before, after) in [
        ("Time, crossfade", none, &[(2, 410.)][..]),
        ("Time, glide", &[(9, 0.)], &[(2, 410.)]),
        ("L/R Offset", none, &[(5, 40.)]),
        ("Ping-Pong", none, &[(4, 1.)]),
        ("Low Cut", none, &[(6, 2000.)]),
        ("Low Cut off", none, &[(6, 20.)]),
        ("High Cut", none, &[(7, 1000.)]),
        ("High Cut off", &[(7, 1000.)], &[(7, 20000.)]),
        ("Modulation", none, &[(8, 100.)]),
        ("Modulation off", &[(8, 100.)], &[(8, 0.)]),
        ("Wet", none, &[(11, 0.)]),
    ] {
        assert_no_click(name, before, after, &[]);
    }
    assert_no_click("Feedback", none, &[(3, 90.)], &[1000.]);
}

/// A cycle ends anywhere in a cell, also while a curve moves a knob.
#[test]
fn a_jump_lets_a_knob_go_on_from_where_it_is() {
    let mut song = Song::new(&[(0, 0.), (2, 300.), (3, 0.)]);
    let sound = tone(20., -12., 2 * SECOND);
    song.play(&sound[..SECOND]);
    song.controls.set(11, 0.);
    let [mut heard, _] = song.play(&sound[SECOND..SECOND + 300]);
    song.transport.position_samples = 777_777;
    heard.extend(&song.play(&sound[SECOND + 300..])[0]);
    // The tone, and the 20 ms in which it goes away.
    let most = 0.252 * (TAU * 20. / RATE + 1. / 960.);
    for pair in heard.windows(2) {
        assert!(f64::from(pair[1] - pair[0]).abs() < most);
    }
}

#[test]
fn the_cuts_have_their_corners_and_never_raise_a_tone() {
    for rate in [44100., 48000., 96000., 192000.] {
        for hz in [20.1, 80., 400., 2000., 1000., 6000., 12000., 19999.] {
            for keeps in [cuts::Keeps::Lows, cuts::Keeps::Highs] {
                let k = cuts::matched(keeps, hz, 0.5_f64.sqrt(), rate);
                let level = |hz: f64| {
                    let (s, c) = (TAU * hz / rate).sin_cos();
                    let (s2, c2) = (2. * TAU * hz / rate).sin_cos();
                    let up = (k[0] + k[1] * c + k[2] * c2).hypot(k[1] * s + k[2] * s2);
                    let down = (1. + k[3] * c + k[4] * c2).hypot(k[3] * s + k[4] * s2);
                    decibels(up / down)
                };
                if hz < 0.45 * rate {
                    assert!(
                        (level(hz) + 3.0103).abs() < 0.01,
                        "{rate} {hz} {}",
                        level(hz)
                    );
                }
                for i in 0..400 {
                    let hz = 10. * (rate / 20.).powf(i as f64 / 399.);
                    assert!(level(hz) < 1e-7, "{rate} {hz}: {}", level(hz));
                }
            }
        }
    }
}

#[test]
fn an_open_cut_changes_nothing_and_a_closed_one_shapes_the_first_echo() {
    let level = |cuts: &[(u16, f64)], hz: f64| {
        let mut song = Song::new(&[&[(3, 0.)], cuts].concat());
        response(&song.play(&click(SECOND))[0], hz)
    };
    for hz in [30., 1000., 15000.] {
        assert!(level(&[], hz).abs() < 1e-5);
    }
    let cuts = [(6, 200.), (7, 5000.)];
    for (hz, wanted) in [
        (100., -12.3),
        (200., -3.),
        (1000., 0.),
        (5000., -3.),
        (10000., -12.3),
    ] {
        let level = level(&cuts, hz);
        assert!((level - wanted).abs() < 0.3, "{hz} Hz: {level}");
    }
}

#[test]
fn the_wobble_belongs_to_the_song() {
    let sound: Vec<_> = noise(12 * SECOND).iter().map(|x| x * 0.1).collect();
    let knobs = [(1, 10.), (3, 50.), (8, 100.)];
    let [live, _] = Song::new(&knobs).play(&sound);
    // Not at a border of a cell.
    let start = 4 * SECOND + 37;
    let mut song = Song::new(&knobs);
    song.transport.position_samples = start as i64;
    let [bounced, _] = song.play(&sound[start..]);
    // The echoes from before the start have died away.
    let from = 5 * SECOND;
    let apart = difference(&live[start + from..], &bounced[from..]);
    assert!(apart < -100., "{apart} dB");
}

/// An effect with latency, which changes nothing else.
struct Late(std::collections::VecDeque<[f32; 2]>);

impl AudioProcessor for Late {
    fn latency(&self) -> u32 {
        self.0.len() as u32
    }

    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        l: &mut [f32],
        r: &mut [f32],
    ) {
        for (l, r) in l.iter_mut().zip(r) {
            self.0.push_back([*l, *r]);
            [*l, *r] = self.0.pop_front().unwrap();
        }
    }
}

/// A friend hears a file in place of an effect that is missing there, and a file has no latency.
#[test]
fn a_file_in_place_of_an_effect_with_latency_changes_nothing() {
    // Bursts, so that Ducking has something to do.
    let loud = |i: usize| {
        if (i / SECOND).is_multiple_of(3) {
            0.4
        } else {
            0.02
        }
    };
    let hiss = noise(12 * SECOND);
    let sound: Vec<_> = hiss.iter().enumerate().map(|(i, x)| x * loud(i)).collect();
    let render = |knobs: &[(u16, f64)], late: usize| {
        // 6 seconds at 120 BPM.
        let end = 12 * 15_360;
        let clip = PlanClip {
            reversed: false,
            start: 0,
            end,
            samples: sound.clone().into(),
            first_frame: 0,
            gain: 1.,
            fade_in: Default::default(),
            fade_out: Default::default(),
        };
        let track = PlanTrack {
            key: 1,
            clips: [clip].into(),
            ..Default::default()
        };
        let plan = Plan {
            tracks: vec![track],
            ..Default::default()
        };
        let before: Box<dyn AudioProcessor> = Box::new(Late(vec![[0.; 2]; late].into()));
        let delay = create(Effect::Delay, RATE, knobs).0;
        let slots = vec![(1, 1, before), (1, 2, delay)];
        moss_audio_engine::render_offline(&plan, slots, 0..end, RATE, |_| true).samples
    };
    for knobs in [
        &[(8, 20.)][..],
        &[TAPE, (8, 100.), (15, 60.)],
        &[ANALOG, (8, 50.), (23, 12.)],
    ] {
        let file = render(knobs, 0);
        assert!(rms(&file) > 0.01);
        for late in [5, 64, 1023] {
            let live = render(knobs, late);
            let first = live.iter().zip(&file).position(|(a, b)| a != b);
            assert_eq!(first, None, "{knobs:?}, {late} frames late");
        }
    }
}

#[test]
fn no_bit_depends_on_the_callback() {
    let run = |block: usize| {
        let mut song = Song::new(&[(8, 60.), (5, 20.), (6, 80.), (0, 0.), (2, 90.)]);
        song.block = block;
        song.transport.position_samples = 1003;
        let mut all = vec![];
        let mut sound = noise(20_000);
        all.extend(song.play(&sound));
        song.controls.set(2, 140.);
        all.extend(song.play(&sound));
        song.transport.position_samples = 77;
        all.extend(song.play(&sound));
        // Until it sleeps. Then it wakes up in the middle of a cell.
        sound.splice(..0, vec![0.; 21 * SECOND + 13]);
        all.extend(song.play(&sound));
        song.transport.playing = false;
        all.extend(song.play(&sound[21 * SECOND..]));
        all
    };
    let wanted = run(512);
    for block in [1, 31, 64, 213, 511] {
        assert!(run(block) == wanted, "{block}");
    }
}

/// The frames in which a click comes back.
fn clicks(sound: &[f32]) -> Vec<usize> {
    let loud = |(i, x): (usize, &f32)| (x.abs() > 0.05).then_some(i);
    sound.iter().enumerate().filter_map(loud).collect()
}

#[test]
fn dual_and_ping_pong_keep_both_times() {
    let dual = [(0, 0.), (2, 100.), (16, 1.), (18, 150.), (3, 50.)];
    let mut song = Song::new(&dual);
    let [l, r] = song.play(&click(24000));
    assert_eq!(clicks(&l), [4800, 9600, 14400, 19200]);
    assert_eq!(clicks(&r), [7200, 14400, 21600]);
    let mut song = Song::new(&[&dual[..], &[(4, 1.)]].concat());
    let [l, r] = song.play(&click(24000));
    assert_eq!(clicks(&l), [4800, 16800]);
    assert_eq!(clicks(&r), [12000]);
    // As notes: 1/16 and, without another choice, 1/8 D.
    let mut song = Song::new(&[(1, 7.), (16, 1.), (3, 0.)]);
    let [l, r] = song.play(&click(24000));
    assert_eq!([clicks(&l), clicks(&r)], [[6000], [18000]]);
}

#[test]
fn input_zero_lets_echoes_ring() {
    let ring = |later: f32| {
        let mut song = Song::new(&[(0, 0.), (2, 200.), (3, 80.)]);
        let sound: Vec<_> = noise(SECOND / 2).iter().map(|x| x * 0.1).collect();
        song.play(&sound);
        song.controls.set(21, 0.);
        song.play(&[0.; 1024]);
        let sound: Vec<_> = sound.iter().map(|x| x * later).collect();
        song.play(&sound)
    };
    let alone = ring(0.);
    assert!(rms(&alone[0]) > 0.01);
    assert!(ring(3.) == alone);
}

#[test]
fn width_zero_is_mono() {
    let play = |width: f64| {
        let mut song = Song::new(&[(5, 30.), (20, width)]);
        song.play(&noise(SECOND))
    };
    let [wide, middle] = [play(100.), play(0.)];
    assert!(wide[0] != wide[1]);
    for i in 0..SECOND {
        let mean = 0.5 * (wide[0][i] + wide[1][i]);
        assert!((middle[0][i] - mean).abs() < 1e-6 && (middle[1][i] - mean).abs() < 1e-6);
    }
}

/// The power that lies further than 300 Hz beside a tone, in decibels below all of it.
fn beside(sound: &[f32], hz: f64) -> f64 {
    const N: usize = 1 << 16;
    let turn = |i: usize| TAU * i as f64 / N as f64;
    let mut wave: Vec<_> = (0..N)
        .map(|i| {
            let window = 0.42 - 0.5 * turn(i).cos() + 0.08 * (2. * turn(i)).cos();
            [f64::from(sound[i]) * window, 0.]
        })
        .collect();
    fourier(&mut wave, 1.);
    let power = |is_there: &dyn Fn(f64) -> bool| -> f64 {
        let bins = wave[..N / 2].iter().enumerate();
        bins.filter(|(i, _)| is_there(*i as f64 * RATE / N as f64))
            .map(|(_, x)| x[0] * x[0] + x[1] * x[1])
            .sum()
    };
    10. * (power(&|f| (f - hz).abs() > 300.) / power(&|_| true)).log10()
}

/// With a phase of Rate times the place in the song, a curve on Rate would make a noise that
/// grows with that place.
#[test]
fn a_curve_on_the_rate_is_as_clean_late_in_the_song() {
    for place in [2, 1800] {
        let mut song = Song::new(&[(0, 0.), (2, 300.), (3, 0.), (8, 30.)]);
        song.block = 64;
        song.transport.position_samples = ((place - 2) * SECOND) as i64;
        let sound = tone(3000., -12., 6 * SECOND);
        song.play(&sound[..2 * SECOND]);
        let mut heard = vec![];
        for (i, piece) in sound[2 * SECOND..4 * SECOND].chunks(64).enumerate() {
            let share = (i * 64) as f64 / (2 * SECOND) as f64;
            song.controls.set(14, 0.37 * (4_f64 / 0.37).powf(share));
            heard.extend(song.play(piece)[0].iter());
        }
        let noise = beside(&heard[SECOND / 2..], 3000.);
        assert!(noise < -80., "{place} s: {noise:.0} dB");
    }
}

#[test]
fn no_knob_of_time_and_space_clicks() {
    let none: &[(u16, f64)] = &[];
    for (name, before, after) in [
        ("Modulation Rate", &[(8, 60.)][..], &[(14, 4.)][..]),
        ("Input", none, &[(21, 0.)]),
        ("Width", &[(16, 1.), (18, 400.)], &[(20, 0.)]),
        ("Dual", &[(18, 400.)], &[(16, 1.)]),
    ] {
        assert_no_click(name, before, after, &[]);
    }
}

const DIGITAL: (u16, f64) = (12, 0.);
const TAPE: (u16, f64) = (12, 1.);
const ANALOG: (u16, f64) = (12, 2.);

/// The amplitude of a tone in a steady sound.
fn amplitude(sound: &[f32], hz: f64) -> f64 {
    let n = sound.len() as f64;
    let (mut re, mut im) = (0., 0.);
    for (i, x) in sound.iter().enumerate() {
        let window = 1. - (TAU * i as f64 / n).cos();
        let (s, c) = (TAU * hz * i as f64 / RATE).sin_cos();
        re += window * c * f64::from(*x);
        im += window * s * f64::from(*x);
    }
    2. * re.hypot(im) / n
}

#[test]
fn a_quiet_echo_loses_what_feedback_says_whatever_the_drive() {
    for character in [DIGITAL, TAPE, ANALOG] {
        for (drive, levels) in [(0., &[-60., -40., -26.][..]), (24., &[-60.])] {
            for level in levels {
                let knobs = [(0, 0.), (2, 250.), (3, 50.), (13, drive), character];
                let mut sound = tone(1000., *level, 9600);
                sound.resize(60_000, 0.);
                let [heard, _] = Song::new(&knobs).play(&sound);
                let echo = |n: usize| rms(&heard[n * 12000 + 4000..n * 12000 + 9000]);
                let lost = decibels(echo(4) / echo(1));
                // Between two echoes, Analog comes to rest: it never has more.
                let least = if character == ANALOG { -0.6 } else { -0.1 };
                assert!(
                    (least..0.1).contains(&(lost + 18.06)),
                    "{character:?} {drive} {level}: {lost}"
                );
            }
        }
    }
}

#[test]
fn the_picture_says_how_dark_an_echo_is() {
    for character in [DIGITAL, TAPE, ANALOG] {
        for cuts in [[80., 12000.], [200., 5000.], [20., 20000.]] {
            let knobs = [(3, 60.), (6, cuts[0]), (7, cuts[1]), character];
            let mut song = Song::new(&knobs);
            let echoes = delay_echoes(&|id| song.controls.get(id), 120.);
            // So quiet that nothing bends.
            let sound: Vec<_> = click(2 * SECOND).iter().map(|x| x * 0.001).collect();
            let [heard, _] = song.play(&sound);
            for echo in echoes.iter().filter(|echo| echo.side == 0).take(5) {
                let at = (echo.ms * 48.) as usize;
                let near = &heard[at - 100..at + 5000];
                let middle = (cuts[0] * cuts[1]).sqrt();
                let level = |hz: f64| response(near, hz) - response(near, middle);
                for hz in [echo.low_hz, echo.high_hz] {
                    if hz > 20. && hz < 20000. {
                        let level = level(hz);
                        assert!((level + 3.).abs() < 1.2, "{knobs:?} {hz:.0} Hz: {level:.2}");
                    }
                }
            }
        }
    }
}

/// Also with what keeps the numbers in its filters from getting too small.
#[test]
fn every_machine_comes_to_rest() {
    for character in [DIGITAL, TAPE, ANALOG] {
        let knobs = [character, (13, 6.), (0, 0.), (2, 20.)];
        let value = |p: &Parameter| {
            let turned = knobs.iter().find(|(id, _)| *id == p.id);
            turned.map_or(p.default, |(_, value)| *value)
        };
        let values: Vec<_> = Effect::Delay.parameters().iter().map(value).collect();
        let settings = Settings {
            rate: RATE,
            bpm: 120.,
            glide: 0,
            playing: false,
            is_other: false,
        };
        let mut delay = Delay::new(RATE);
        delay.configure(&values, settings);
        let play = |delay: &mut Delay, clock: usize, sound: &mut [f32]| {
            for (i, cell) in sound.chunks_mut(CELL).enumerate() {
                delay.run((clock + i * CELL) as i64, &mut cell.to_vec(), cell);
            }
        };
        play(&mut delay, 0, &mut noise(SECOND / 10));
        assert!(!delay.at_rest(), "{character:?}");
        // The line forgets after its whole length.
        let mut silence = vec![0.; 21 * SECOND];
        play(&mut delay, 4800, &mut silence);
        assert!(delay.at_rest(), "{character:?}");
        assert!(silence[20 * SECOND..].iter().all(|x| *x == 0.));
    }
}

/// A Delay that never rests costs for ever, and a bounce would wait for it.
#[test]
fn every_machine_ends_at_much_feedback() {
    for character in [DIGITAL, TAPE, ANALOG] {
        let knobs = [character, (3, 90.), (0, 0.), (2, 100.)];
        let mut song = Song::new(&knobs);
        song.play(&noise(SECOND / 10));
        for second in 0.. {
            song.play(&vec![0.; SECOND]);
            if !song.processor.has_pending_echo() {
                break;
            }
            assert!(second < 60, "{character:?}");
        }
    }
}

#[test]
fn drive_colors_from_nothing_on() {
    let third = |drive: f64| {
        let mut song = Song::new(&[(0, 0.), (2, 20.), (3, 0.), (13, drive)]);
        let heard = &song.play(&tone(1000., -6., 2 * SECOND))[0][SECOND..];
        decibels(amplitude(heard, 3000.) / amplitude(heard, 1000.))
    };
    assert!(third(0.) < -140., "{}", third(0.));
    assert!(third(1.) < -60., "{}", third(1.));
    assert!((third(6.) + 31.).abs() < 2., "{}", third(6.));
}

/// The loudest line that is no harmonic of a tone, in decibels below that tone. The tone turns
/// an odd number of times in the piece, so each line has a place of its own.
fn folded(sound: &[f32], turns: usize) -> f64 {
    let mut wave: Vec<_> = sound.iter().map(|x| [f64::from(*x), 0.]).collect();
    fourier(&mut wave, 1.);
    let highest = 20_000 * wave.len() / SECOND;
    let level = |i: usize| wave[i][0].hypot(wave[i][1]);
    let others = (1..highest).filter(|i| i % turns != 0);
    decibels(others.map(level).fold(0., f64::max) / level(turns))
}

#[test]
fn hardly_anything_folds_back() {
    const N: usize = 1 << 15;
    // 5002 Hz.
    let turns = 3415;
    for (drive, most) in [(12., -110.), (24., -50.)] {
        let mut song = Song::new(&[(0, 0.), (2, 20.), (3, 0.), (13, drive)]);
        let sound = tone(turns as f64 * RATE / N as f64, -6., SECOND);
        let folded = folded(&song.play(&sound)[0][SECOND - N..], turns);
        assert!(folded < most, "Drive {drive}: {folded:.0} dB");
    }
}

/// A tone in step with the loop adds up in it until something holds it.
#[test]
fn a_full_loop_hardly_folds() {
    const N: usize = 1 << 15;
    // 1000, 5002 and 7001 Hz, which go through the loop a whole number of times.
    for (turns, most) in [(683, -70.), (3415, -55.), (4779, -50.)] {
        for feedback in [80., 95., 100.] {
            let time = N as f64 / 48.;
            let mut song = Song::new(&[(0, 0.), (2, time), (3, feedback)]);
            let sound = tone(turns as f64 * RATE / N as f64, -12., 30 * N);
            let folded = folded(&song.play(&sound)[0][29 * N..], turns);
            assert!(
                folded < most,
                "{turns} turns at {feedback} %: {folded:.0} dB"
            );
        }
    }
}

/// Syllables of a voice at so many decibels.
fn voice(level: f64, frames: usize) -> Vec<f32> {
    let hiss = noise(frames);
    let mut phase = 0.;
    let mut sung = vec![];
    let sound: Vec<_> = (0..frames)
        .map(|i| {
            let t = i as f64 / RATE;
            phase += 150. * (0.25 * (TAU * 0.7 * t).sin()).exp2() / RATE;
            let harmonics =
                (1..30).map(|k| (TAU * f64::from(k) * phase).sin() / f64::from(k).powf(1.2));
            let is_sung = t % 0.35 < 0.25;
            let loud = if is_sung {
                0.55 + 0.45 * (PI * t).sin()
            } else {
                0.
            };
            let x = loud * (harmonics.sum::<f64>() + 0.09 * f64::from(hiss[i]));
            if is_sung {
                sung.push(x as f32);
            }
            x
        })
        .collect();
    let gain = 10_f64.powf(level / 20.) / rms(&sung);
    sound.iter().map(|x| (x * gain) as f32).collect()
}

#[test]
fn an_echo_of_a_voice_keeps_its_level_at_every_drive() {
    let voice = voice(-20., 4 * SECOND);
    for character in [DIGITAL, TAPE, ANALOG] {
        for drive in [0., 6., 12., 18., 24.] {
            let mut song = Song::new(&[(0, 0.), (2, 20.), (3, 0.), (13, drive), character]);
            let heard = &song.play(&voice)[0][960..];
            let louder = decibels(rms(heard) / rms(&voice[..voice.len() - 960]));
            assert!(louder.abs() < 1.5, "{character:?} {drive}: {louder:.1} dB");
        }
    }
}

#[test]
fn a_loop_ends_below_one_hundred_and_stays_below_full_scale_above() {
    let voice = voice(-20., 2 * SECOND);
    for character in [DIGITAL, TAPE, ANALOG] {
        let mut song = Song::new(&[(3, 95.), character]);
        song.play(&voice);
        song.play(&vec![0.; 58 * SECOND]);
        let rest = decibels(rms(&song.play(&vec![0.; SECOND])[0]));
        assert!(rest < -110., "{character:?}: {rest:.0} dB");
        for (feedback, drive) in [(101., 0.), (105., 0.), (110., 0.), (110., 24.)] {
            let knobs = [
                (6, 80.),
                (7, 12000.),
                (0, 0.),
                (2, 500.),
                (3, feedback),
                (13, drive),
            ];
            let mut song = Song::new(&[&knobs[..], &[character]].concat());
            let mut sound = voice.clone();
            sound.resize(120 * SECOND, 0.);
            let [heard, _] = song.play(&sound);
            let peak = heard.iter().fold(0_f32, |most, x| most.max(x.abs()));
            assert!(peak < 1., "{character:?} {feedback} {drive}: {peak}");
            // A window, because no tone ends with the second.
            let end = heard[119 * SECOND..].iter().enumerate();
            let end = end.map(|(i, x)| f64::from(*x) * (PI * i as f64 / RATE).sin().powi(2));
            let constant = 2. * end.sum::<f64>() / RATE;
            assert!(
                decibels(constant.abs()) < -80.,
                "{character:?} {feedback} {drive}: {constant}"
            );
        }
    }
}

/// Whoever turns Feedback up hears more of it at each step, and no echo comes over full scale.
#[test]
fn more_feedback_is_louder_until_the_end_of_the_knob() {
    let voice = voice(-20., 2 * SECOND);
    for character in [DIGITAL, TAPE, ANALOG] {
        let levels: Vec<_> = [
            60., 69., 71., 80., 90., 95., 98., 100., 101., 102., 105., 110.,
        ]
        .iter()
        .map(|feedback| {
            let knobs = [(0, 0.), (2, 375.), (3, *feedback), character];
            let mut song = Song::new(&knobs);
            let mut heard = vec![];
            for _ in 0..12 {
                heard = song.play(&voice).concat();
            }
            let peak = heard.iter().fold(0_f32, |most, x| most.max(x.abs()));
            println!(
                "{character:?} {feedback} %: peak {:.1} dBFS",
                decibels(peak.into())
            );
            assert!(peak < 1., "{character:?} {feedback}: {peak}");
            (*feedback, decibels(rms(&heard)))
        })
        .collect();
        println!("{levels:.1?}");
        for pair in levels.windows(2) {
            let more = pair[1].1 - pair[0].1;
            assert!((0.1..6.).contains(&more), "{character:?}: {pair:?}");
        }
    }
}

#[test]
fn every_character_is_on_the_beat() {
    for rate in [44100., 48000., 88200., 96000., 192000.] {
        for (character, drive) in [(DIGITAL, 6.), (TAPE, 0.), (ANALOG, 0.)] {
            let frames = (rate * 0.05) as usize;
            let mut sound: Vec<_> = (0..frames)
                .map(|i| {
                    let loud = (PI * i as f64 / frames as f64).sin().powi(2);
                    (0.1 * loud * (TAU * 1000. * i as f64 / rate).sin()) as f32
                })
                .collect();
            let burst = sound.clone();
            sound.resize((rate * 0.5) as usize, 0.);
            let knobs = [(0, 0.), (2, 300.), (3, 50.), (13, drive), character];
            // Even a new machine sways by 0.1 ms, but not in the mean of these places.
            let places = (0..9).map(|i| f64::from(i) * 0.2);
            let waits = places.map(|place| {
                let mut song = Song::at(rate, &knobs);
                song.transport.position_samples = (place * rate) as i64;
                let [heard, _] = song.play(&sound);
                // Where it is most like the burst.
                let near = (rate * 0.299) as usize;
                let like = |at: usize| -> f64 {
                    let both = burst.iter().zip(&heard[at..]);
                    both.map(|(a, b)| f64::from(a * b)).sum()
                };
                let like: Vec<_> = (near..near + (rate * 0.002) as usize).map(like).collect();
                let best = (1..like.len() - 1).max_by(|a, b| like[*a].total_cmp(&like[*b]));
                let best = best.unwrap();
                let [a, b, c] = [like[best - 1], like[best], like[best + 1]];
                ((near + best) as f64 + 0.5 * (a - c) / (a - 2. * b + c)) * 1000. / rate
            });
            let ms = waits.sum::<f64>() / 9.;
            assert!(
                (ms - 300.).abs() < 0.1,
                "{rate} Hz, {character:?}: {ms:.3} ms"
            );
        }
    }
}

#[test]
fn characters_change_without_a_click() {
    let none: &[(u16, f64)] = &[];
    for (name, before, after, skipped) in [
        ("to Tape", none, &[TAPE][..], &[][..]),
        ("to Digital", &[TAPE], &[DIGITAL], &[]),
        ("Time in Tape", &[TAPE], &[(2, 200.)], &[]),
        ("Drive on", none, &[(13, 12.)], &[1000.]),
        ("Drive off", &[(13, 12.)], &[(13, 0.)], &[1000.]),
        ("Drive in Tape", &[TAPE], &[(13, 12.)], &[1000.]),
        ("to Analog", none, &[ANALOG], &[]),
        ("Tape to Analog", &[TAPE], &[ANALOG], &[]),
        ("Analog to Digital", &[ANALOG], &[DIGITAL], &[]),
        ("Time in Analog", &[ANALOG], &[(2, 120.)], &[1000., 5000.]),
        // What holds the loop has overtones of a tone, too.
        ("Feedback to 110", none, &[(3, 110.)], &[220., 1000.]),
        (
            "Drive off in Analog",
            &[ANALOG, (13, 24.), (10, 0.), (11, 100.)],
            &[(13, 0.)],
            &[220., 1000., 5000.],
        ),
        (
            "Drive off in Tape",
            &[TAPE, (13, 24.), (10, 0.), (11, 100.)],
            &[(13, 0.)],
            &[220., 1000., 5000.],
        ),
    ] {
        assert_no_click(name, before, after, skipped);
    }
}

#[test]
fn an_unknown_character_plays_as_digital() {
    let play = |character: f64| Song::new(&[(12, character)]).play(&noise(SECOND));
    assert!(play(5.) == play(0.));
    assert!(play(1.) != play(0.));
}

/// Whatever goes around, no tone may grow, and none may fade. The parts of the spectrum are
/// compared 8 s later.
#[test]
fn a_washed_loop_keeps_every_tone() {
    let mut song = Song::new(&[(3, 100.), (15, 100.)]);
    let sound: Vec<_> = noise(SECOND / 5).iter().map(|x| x * 0.05).collect();
    song.play(&sound);
    let heard = song.play(&vec![0.; 12 * SECOND]);
    let spectrum = |from: usize| {
        let part = &heard[0][from..][..1 << 17];
        let mut wave: Vec<_> = part.iter().map(|x| [f64::from(*x), 0.]).collect();
        fourier(&mut wave, 1.);
        wave
    };
    let [before, after] = [spectrum(SECOND), spectrum(9 * SECOND)];
    for (low, high) in [
        (200., 2000.),
        (4000., 7000.),
        (9000., 11000.),
        (15000., 19000.),
    ] {
        let power = |wave: &[[f64; 2]]| {
            let bin = |hz: f64| (hz / RATE * wave.len() as f64) as usize;
            let bins = &wave[bin(low)..bin(high)];
            bins.iter().map(|x| x[0] * x[0] + x[1] * x[1]).sum::<f64>()
        };
        let lost = 10. * (power(&after) / power(&before)).log10();
        assert!(lost.abs() < 0.1, "{low} to {high} Hz: {lost:.2} dB");
    }
}

#[test]
fn a_wash_is_dense_and_keeps_the_level_of_each_tone() {
    let knobs = [(0, 0.), (2, 300.), (3, 0.), (15, 100.)];
    for i in 0..40 {
        let hz = 110. * 16_f64.powf(f64::from(i) / 39.);
        let mut song = Song::new(&knobs);
        // A whole number of turns.
        let turns = (hz * 0.5).round();
        let heard = &song.play(&tone(turns / 0.5, -12., 2 * SECOND))[0][3 * SECOND / 2..];
        let louder = decibels(rms(heard)) + 15.0103;
        assert!(louder.abs() < 0.1, "{hz:.0} Hz: {louder:.2} dB");
    }
    // So many of the samples lie beyond the deviation around them as in a noise.
    let [heard, _] = Song::new(&knobs).play(&click(SECOND));
    let power = |(i, x): (usize, &f32)| (i as f64, f64::from(x * x));
    let powers: Vec<_> = heard.iter().enumerate().map(power).collect();
    let all: f64 = powers.iter().map(|(_, x)| x).sum();
    let middle = (powers.iter().map(|(i, x)| i * x).sum::<f64>() / all) as usize;
    let window = |i: usize| 0.5 - 0.5 * (TAU * i as f64 / 2400.).cos();
    let near = &heard[middle - 1200..middle + 1200];
    let weighted = |of: &dyn Fn(f64) -> f64| -> f64 {
        let sum = near.iter().enumerate();
        sum.map(|(i, x)| window(i) * of(f64::from(*x))).sum::<f64>() / 1200.
    };
    let deviation = weighted(&|x| x * x).sqrt();
    let density = weighted(&|x| f64::from(u8::from(x.abs() > deviation))) / 0.3173;
    assert!(density > 0.6, "{density:.2}");
}

/// The first 10 ms that are nearly as loud as the loudest ones are the beat of an echo.
#[test]
fn the_front_of_a_wash_is_on_the_beat() {
    let mut snare = noise(9600);
    for (i, x) in snare.iter_mut().enumerate() {
        *x *= 0.5 * (-(i as f32) / 1920.).exp();
    }
    for ms in [125, 250, 500] {
        for amount in [15., 30., 60., 100.] {
            let knobs = [(0, 0.), (2, f64::from(ms)), (3, 0.), (15, amount)];
            let beat = 48 * ms as usize;
            let mut sound = snare.clone();
            sound.resize(2 * beat, 0.);
            let [l, r] = Song::new(&knobs).play(&sound);
            let loud = |i: usize| rms(&l[i..i + 480]).hypot(rms(&r[i..i + 480]));
            let levels: Vec<_> = (beat / 2..2 * beat - 480).step_by(48).map(loud).collect();
            let most = levels.iter().fold(0., |a: f64, b| a.max(*b));
            let front = levels.iter().position(|x| *x > 0.708 * most).unwrap();
            let late = front as f64 - f64::from(ms) / 2.;
            assert!(
                (-10.0..=5.).contains(&late),
                "{ms} ms, {amount} %: {late} ms"
            );
        }
    }
}

#[test]
fn diffusion_and_time_move_together() {
    let none: &[(u16, f64)] = &[];
    for (name, before, after) in [
        ("Diffusion on", none, &[(15, 100.)][..]),
        ("Diffusion", &[(15, 30.)], &[(15, 100.)]),
        ("Diffusion off", &[(15, 100.)], &[(15, 0.)]),
        ("Diffusion in Tape", &[TAPE, (8, 30.)], &[(15, 100.)]),
        ("Time in a wash", &[(15, 80.)], &[(2, 90.)]),
        (
            "Longer in a wash",
            &[(15, 80.), (2, 90.), (10, 0.), (11, 100.)],
            &[(2, 300.)],
        ),
        (
            "Offset in a wash",
            &[(15, 80.), (5, 50.), (10, 0.), (11, 100.)],
            &[(5, -50.)],
        ),
    ] {
        assert_no_click(name, before, after, &[]);
    }
    // After all of it, the same as if it had never been otherwise.
    let knobs = [(0, 0.), (3, 0.), (15, 100.)];
    let sound = noise(3 * SECOND);
    let mut song = Song::new(&[&knobs[..], &[(2, 300.)]].concat());
    song.play(&sound[..SECOND]);
    song.controls.set(2, 90.);
    let [turned, _] = song.play(&sound[SECOND..]);
    let mut song = Song::new(&[&knobs[..], &[(2, 90.)]].concat());
    song.play(&sound[..SECOND]);
    let [wanted, _] = song.play(&sound[SECOND..]);
    let apart = difference(&wanted[SECOND..], &turned[SECOND..]);
    assert!(apart < -90., "{apart:.0} dB");
}

#[test]
fn a_short_new_time_does_not_let_a_click_through_the_wash() {
    let play = |block: usize, turn_again: bool| {
        let mut song = Song::new(&[(0, 0.), (2, 500.), (3, 0.), (15, 100.)]);
        song.block = block;
        song.play(&click(512));
        song.controls.set(2, 1.);
        song.play(&[0.; 256]);
        if turn_again {
            song.controls.set(2, 500.);
        }
        let mut sound = [0.; 512];
        sound[222] = 1.;
        song.play(&sound)
    };
    for turn_again in [false, true] {
        let wanted = play(512, turn_again);
        for heard in &wanted {
            // The clear echo takes 48 frames.
            let early = heard[..270].iter().map(|x| x.abs()).fold(0., f32::max);
            assert!(early < 1e-6, "{turn_again}: {early}");
            assert!(heard[270] > 0.25, "{turn_again}: {}", heard[270]);
        }
        for block in [1, 63, 64] {
            assert_eq!(play(block, turn_again), wanted, "{block}, {turn_again}");
        }
    }
}

/// It would turn into bare clicks under a hand on Time, or while the tempo gets faster.
#[test]
fn a_wash_goes_on_while_the_time_moves() {
    let gap = SECOND / 4;
    for (name, knobs) in [
        ("crossfade", &[][..]),
        ("glide", &[(9, 0.)]),
        ("Tape", &[TAPE]),
        ("Analog", &[ANALOG]),
    ] {
        for (from, to) in [(130., 100.), (100., 130.), (230., 60.)] {
            let start = [(0, 0.), (2, from), (3, 0.), (15, 100.)];
            let mut song = Song::new(&[&start, knobs].concat());
            song.block = 64;
            let mut sound = vec![0.; 24 * gap];
            sound.iter_mut().step_by(gap).for_each(|x| *x = 1.);
            let mut heard = vec![];
            for (i, piece) in sound.chunks(64).enumerate() {
                // From the second second to the fifth.
                let share = (i as f64 * 64. / RATE - 1.) / 4.;
                (song.controls).set(2, from + (to - from) * share.clamp(0., 1.));
                heard.extend(&song.play(piece)[0]);
            }
            // The time in which the middle 80 % of the power of each echo come.
            let long: Vec<_> = heard[SECOND..5 * SECOND]
                .chunks(gap)
                .map(|echo| {
                    let all = rms(echo).powi(2) * echo.len() as f64;
                    let mut sum = 0.;
                    let mut inside = 0;
                    for x in echo {
                        sum += f64::from(x * x) / all;
                        inside += usize::from((0.1..0.9).contains(&sum));
                    }
                    inside as f64 / 48.
                })
                .collect();
            let bare = long.iter().filter(|ms| **ms < 25.).count();
            println!("{name}, {from} to {to} ms: {long:.0?}");
            assert!(bare <= 1, "{name}, {from} to {to} ms: {long:.0?}");
        }
    }
}

#[test]
fn a_new_wash_joins_a_fast_head_without_a_click() {
    let mut worst = f64::MIN;
    for knobs in [(9, 0.), TAPE] {
        for (from, to) in [(500., 100.), (900., 150.), (100., 500.)] {
            let start = [(0, 0.), (2, from), (3, 0.), (10, 0.), (11, 100.), (15, 60.)];
            let mut song = Song::new(&[&start[..], &[knobs]].concat());
            song.block = 64;
            let mut heard = vec![];
            for (i, piece) in tone(440., -12., 4 * SECOND).chunks(64).enumerate() {
                let share = (i as f64 * 64. / RATE - 1.5) / 0.25;
                (song.controls).set(2, from + (to - from) * share.clamp(0., 1.));
                heard.extend(&song.play(piece)[0]);
            }
            let click = decibels(4. * click_beside(&heard[SECOND..], 3000., true));
            println!("{knobs:?}, {from} to {to} ms: {click:.1} dB");
            worst = worst.max(click);
        }
    }
    assert!(worst < -60., "{worst:.1} dB");
}

#[test]
fn a_wash_that_was_turned_off_leaves_nothing() {
    let mut song = Song::new(&[(0, 0.), (2, 300.), (3, 0.), (15, 100.)]);
    song.play(&noise(SECOND));
    song.controls.set(15, 0.);
    song.play(&noise(SECOND));
    // It sleeps then.
    song.play(&vec![0.; 21 * SECOND]);
    song.controls.set(15, 100.);
    let [heard, _] = song.play(&click(SECOND));
    assert!(heard[..SECOND / 10].iter().all(|x| *x == 0.));
    assert!(rms(&heard) > 0.);
}

#[test]
fn the_picture_says_how_long_a_wash_is() {
    for (ms, amount) in [
        (100., 100.),
        (200., 100.),
        (500., 100.),
        (500., 60.),
        (500., 10.),
    ] {
        let mut song = Song::new(&[(0, 0.), (2, ms), (3, 40.), (15, amount)]);
        let echo = delay_echoes(&|id| song.controls.get(id), 120.)[0];
        song.controls.set(3, 0.);
        let [heard, _] = song.play(&click(2 * SECOND));
        let mean = |of: &dyn Fn(f64) -> f64| {
            let sum = heard.iter().enumerate();
            sum.map(|(i, x)| of(i as f64 / 48.) * f64::from(x * x))
                .sum::<f64>()
        };
        let all = mean(&|_| 1.);
        let middle = mean(&|ms| ms) / all;
        let long = 2. * (mean(&|ms| (ms - middle).powi(2)) / all).sqrt();
        let share = echo.blur_ms / long;
        assert!(
            (0.93..1.07).contains(&share),
            "{ms} {amount}: {long} {echo:?}"
        );
    }
}

/// Syllables for 4 s, and the reduction in decibels so many seconds after them.
fn ducked(voice: f64, hiss: f64, after: &[f64]) -> (f64, Vec<f64>) {
    let mut song = Song::new(&[(23, 12.)]);
    let [loud, quiet] = [voice, hiss].map(|level| 10_f64.powf(level / 20.) as f32);
    let sound: Vec<_> = noise(10 * SECOND)
        .iter()
        .enumerate()
        .map(|(i, hiss)| {
            let t = i as f64 / RATE;
            let is_sung = t < 4. && t % 0.35 < 0.25;
            let sung = (TAU * 200. * t).sin() * (0.6 + 0.4 * (TAU * 3. * t).sin());
            // The noise has the same power as its level says.
            hiss * 3_f32.sqrt() * quiet + if is_sung { loud * sung as f32 } else { 0. }
        })
        .collect();
    let mut reductions = vec![];
    for piece in sound.chunks(480) {
        song.play(piece);
        reductions.push(f64::from(song.controls.meters().reduction));
    }
    let least = reductions[100..380].iter().fold(f64::MAX, |a, b| a.min(*b));
    let at = |seconds: &f64| reductions[400 + (seconds * 100.) as usize];
    (least, after.iter().map(at).collect())
}

#[test]
fn echoes_step_back_under_a_voice_and_come_up_in_a_gap() {
    let (least, after) = ducked(-10., -60., &[0.5]);
    assert!(least > 6., "{least}");
    assert!(after[0] < 1., "{after:?}");
    // The level of the voice does not matter.
    let (quiet, _) = ducked(-30., -80., &[]);
    assert!((quiet - least).abs() < 0.5, "{quiet}");
}

#[test]
fn noise_does_not_hold_the_echoes_down() {
    let (_, after) = ducked(-10., -50., &[0.5, 1., 2., 5.]);
    assert!(after.iter().all(|reduction| *reduction < 3.), "{after:?}");
}

#[test]
fn silence_shows_no_reduction() {
    let mut song = Song::new(&[(23, 24.)]);
    song.play(&vec![0.; SECOND]);
    assert_eq!(song.controls.meters().reduction, 0.);
    song.play(&noise(SECOND));
    assert!(song.controls.meters().reduction > 20.);
    song.play(&vec![0.; 3 * SECOND]);
    assert_eq!(song.controls.meters().reduction, 0.);
}

#[test]
fn ducking_forgets_a_loud_voice_while_the_delay_sleeps() {
    let play = |block: usize| {
        let mut song = Song::new(&[(0, 0.), (2, 100.), (3, 0.), (23, 12.)]);
        song.play(&vec![1.; SECOND / 10]);
        let silence = vec![0.; SECOND];
        for _ in 0..89 {
            song.play(&silence);
        }
        song.transport.playing = false;
        song.play(&silence);
        song.transport.playing = true;
        song.transport.position_samples = 13;
        song.block = block;
        let mut phrase = vec![0.; 77];
        phrase.extend(tone(1000., -40., SECOND / 4));
        song.play(&phrase)
    };
    let wanted = play(512);
    let end = wanted[0].len();
    let level = decibels(rms(&wanted[0][end - 4800..]) * 100. * 2_f64.sqrt());
    assert!((-12.1..-11.9).contains(&level), "{level:.2} dB");
    for block in [1, 63, 64] {
        assert!(play(block) == wanted, "{block}");
    }
}

#[test]
fn ducking_lowers_the_echoes_and_not_the_loop() {
    let play = |ducking: f64| {
        let mut song = Song::new(&[(0, 0.), (2, 100.), (3, 70.), (23, ducking)]);
        song.play(&noise(SECOND));
        song.play(&vec![0.; 2 * SECOND])
    };
    let [open, ducked] = [play(0.), play(24.)];
    assert!(decibels(rms(&ducked[0][..480]) / rms(&open[0][..480])) < -15.);
    // Release is 300 ms.
    let [open, ducked] = [&open[0][SECOND..], &ducked[0][SECOND..]];
    assert!(difference(open, ducked) < -40.);
    assert_no_click("Ducking", &[], &[(23, 12.)], &[]);
}

const FREEZE: u16 = 22;

fn quiet_noise(frames: usize) -> Vec<f32> {
    noise(frames).iter().map(|x| x * 0.3).collect()
}

#[test]
fn a_hold_needs_sound_in_one_of_its_own_loops() {
    let knobs = [(0, 0.), (2, 100.), (3, 0.), (16, 1.), (18, 500.)];
    let mut song = Song::new(&knobs);
    song.stereo(&click(9600), &vec![0.; 9600]);
    song.controls.set(FREEZE, 1.);
    song.play(&[0.; 1920]);
    let [left, _] = song.stereo(&click(9600), &vec![0.; 9600]);
    assert_eq!(left[4800], 1.);
    assert!(!song.controls.meters().held);
}

#[test]
fn a_hold_keeps_the_same_bits_for_ever() {
    for character in [DIGITAL, TAPE, ANALOG] {
        for ping_pong in [0., 1.] {
            let knobs = [
                (0, 0.),
                (2, 200.),
                (3, 60.),
                (4, ping_pong),
                (13, 6.),
                character,
            ];
            let mut song = Song::new(&knobs);
            song.play(&quiet_noise(SECOND));
            assert!(!song.controls.meters().held);
            song.controls.set(FREEZE, 1.);
            // Both sides go around, so the sound is back after two rounds.
            let rounds = |song: &mut Song, count: usize| song.play(&quiet_noise(count * 9600));
            rounds(&mut song, 4);
            assert!(song.controls.meters().held);
            // Behind the line the machine sways with the song, so ask without it.
            song.controls.set(12, 0.);
            rounds(&mut song, 30);
            let first = rounds(&mut song, 2);
            rounds(&mut song, 96);
            assert!(rms(&first[0]) > 0.01);
            assert!(rounds(&mut song, 2) == first, "{character:?} {ping_pong}");
        }
    }
}

/// The window shows them as without effect meanwhile. The times are none of them: they do not make
/// the loop longer, but they move the place where the heads read it.
#[test]
fn what_is_quiet_while_held_changes_nothing() {
    let own = [(0, 0.), (2, 200.), (3, 60.), (10, 0.), (16, 1.), (18, 350.)];
    for (ping_pong, character) in [(0., DIGITAL), (1., DIGITAL), (0., TAPE), (1., ANALOG)] {
        let held = |turned: &[(u16, f64)]| {
            let knobs = [&own[..], &[(4, ping_pong), character]].concat();
            let mut song = Song::new(&knobs);
            song.play(&quiet_noise(SECOND));
            song.controls.set(FREEZE, 1.);
            song.play(&quiet_noise(SECOND / 2));
            assert!(song.controls.meters().held);
            for &(id, unit) in turned {
                let p = Effect::Delay.parameter(id).unwrap();
                song.controls.set(id, p.from_unit(unit));
            }
            song.play(&quiet_noise(SECOND * 3 / 2))
        };
        let before = held(&[]);
        for unit in [0.1, 0.9] {
            assert!(
                held(&[(21, unit)]) == before,
                "Input at {unit}, {character:?}"
            );
            // With Digital, the first of Drive and much Feedback switch the stage on. The heads
            // make up for the time that it needs: in the course of 0.8 s they move by four
            // samples. Nobody hears that, so what comes after it is compared.
            for id in [3, 13] {
                let after = held(&[(id, unit)]);
                let rest = |by: usize| {
                    let energy = |x: f32| f64::from(x).powi(2);
                    let sides = before.iter().zip(&after).map(|(before, after)| {
                        let before = &before[SECOND + by..];
                        let pairs = before.iter().zip(&after[SECOND..]);
                        let rest: f64 = pairs.map(|(a, b)| energy(b - a)).sum();
                        rest / before.iter().copied().map(energy).sum::<f64>()
                    });
                    sides.fold(0., f64::max)
                };
                let least = (0..=4).map(rest).fold(f64::INFINITY, f64::min);
                assert!(least < 0.001, "{id} at {unit}, {character:?}: {least}");
            }
        }
        for id in [0, 2, 4, 5, 6, 7, 8, 11, 15, 16, 18, 20] {
            let works = [0.1, 0.9].iter().any(|unit| held(&[(id, *unit)]) != before);
            assert!(works, "parameter {id}, {character:?}");
        }
        let sway = (8, 0.3);
        assert!(held(&[sway, (14, 0.9)]) != held(&[sway]), "Rate works");
        // And this one says how a time gets to its new place.
        if character == DIGITAL {
            let time = (2, 0.9);
            assert!(held(&[time, (9, 0.)]) != held(&[time]), "Time Change works");
        }
    }
}

/// A curve sends its value also while the song stands.
#[test]
fn a_song_that_starts_frozen_still_has_echoes() {
    let sound = quiet_noise(2 * SECOND);
    let fresh = Song::new(&[]).play(&sound);
    assert!(Song::new(&[(FREEZE, 1.)]).play(&sound) == fresh);
}

#[test]
fn a_freeze_curve_under_a_standing_song_holds_no_silence() {
    let sound = quiet_noise(2 * SECOND);
    let mut song = Song::new(&[]);
    song.transport.playing = false;
    song.play(&vec![0.; SECOND]);
    song.controls.set(FREEZE, 1.);
    song.play(&vec![0.; SECOND]);
    song.transport.playing = true;
    song.transport.position_samples = 50 * SECOND as i64;
    assert!(rms(&song.play(&sound)[0]) > 0.05);
    // The same if both come at once.
    let mut song = Song::new(&[]);
    song.play(&sound);
    song.transport.position_samples = 50 * SECOND as i64;
    song.controls.set(FREEZE, 1.);
    song.play(&sound);
    assert!(!song.controls.meters().held);
}

#[test]
fn a_hold_ends_when_the_song_stops() {
    let mut song = Song::new(&[(3, 0.)]);
    song.play(&quiet_noise(SECOND));
    song.controls.set(FREEZE, 1.);
    let silence = vec![0.; SECOND];
    song.play(&silence);
    assert!(rms(&song.play(&silence)[0]) > 0.05);
    song.transport.playing = false;
    song.play(&silence);
    assert!(!song.controls.meters().held);
    assert_eq!(rms(&song.play(&silence)[0]), 0.);
    // By hand it also works while the song stands.
    song.play(&quiet_noise(SECOND));
    song.controls.set(FREEZE, 0.);
    song.play(&quiet_noise(SECOND));
    song.controls.set(FREEZE, 1.);
    song.play(&silence);
    assert!(rms(&song.play(&silence)[0]) > 0.05);
    song.transport.playing = true;
    song.play(&silence);
    assert_eq!(rms(&song.play(&silence)[0]), 0.);
}

#[test]
fn a_time_curve_leaves_a_hold_alone() {
    let mut song = Song::new(&[(0, 0.), (2, 200.), (3, 0.)]);
    song.play(&quiet_noise(SECOND));
    song.controls.set(FREEZE, 1.);
    song.play(&vec![0.; 9600]);
    let held = song.play(&vec![0.; 9600]);
    for ms in 1..=100 {
        song.controls.set(2, 200. + f64::from(ms));
        song.play(&vec![0.; 480]);
    }
    song.controls.set(2, 200.);
    // Until the head is back, and to the same place of the loop.
    song.play(&vec![0.; 9600 * 5]);
    assert!(song.play(&vec![0.; 9600]) == held);
}

#[test]
fn freezing_does_not_click() {
    assert_no_click("Freeze", &[], &[(FREEZE, 1.)], &[]);
}

/// Whoever turns whatever, the sound stays finite and below full scale.
#[test]
fn random_knobs_and_jumps_stay_below_full_scale() {
    let mut seed = 1_u32;
    let mut random = move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed >> 8) / f64::from(1 << 24)
    };
    let knobs: Vec<_> = Effect::Delay
        .parameters()
        .iter()
        .filter(|knob| ![10, 11].contains(&knob.id))
        .collect();
    for rate in [44100., 48000., 96000., 192000.] {
        for _ in 0..6 {
            let mut song = Song::at(rate, &[(0, 0.)]);
            for step in 0..60 {
                for knob in &knobs {
                    if random() < 0.4 {
                        song.controls.set(knob.id, knob.from_unit(random()));
                    }
                }
                if random() < 0.1 {
                    song.transport.position_samples = (900. * rate * random()) as i64;
                }
                if random() < 0.1 {
                    song.transport.playing = !song.transport.playing;
                }
                song.block = 1 + (511. * random()) as usize;
                let loud = if step < 40 { 0.17 } else { 0. };
                let sound: Vec<_> = (0..4800)
                    .map(|_| (loud * (2. * random() - 1.)) as f32)
                    .collect();
                for x in song.play(&sound).concat() {
                    assert!(x.abs() <= 1., "{rate} Hz: {x}");
                }
            }
        }
    }
}

#[test]
fn analog_is_never_louder_than_its_loop() {
    for hz in [100., 1000., 2500.] {
        for level in [-60., -40., -30., -20., -12., -6.] {
            let mut sound = tone(hz, level, 9600);
            sound.resize(60_000, 0.);
            let knobs = [(0, 0.), (2, 250.), (3, 90.), ANALOG];
            let [heard, _] = Song::new(&knobs).play(&sound);
            let echo = |n: usize| rms(&heard[n * 12000 + 2000..n * 12000 + 11000]);
            for n in 2..5 {
                let lost = decibels(echo(n) / echo(n - 1));
                assert!(lost < -0.9, "{hz} Hz at {level}, echo {n}: {lost:.2}");
            }
        }
    }
}

#[test]
fn longer_is_darker() {
    let mut before = f64::MAX;
    for ms in [100., 250., 400., 600.] {
        let mut song = Song::new(&[(0, 0.), (2, ms), (3, 0.), ANALOG]);
        let sound: Vec<_> = click(SECOND).iter().map(|x| x * 0.001).collect();
        let heard = &song.play(&sound)[0];
        let level = response(heard, 5000.) - response(heard, 500.);
        assert!(level < before - 1., "{ms} ms: {level:.1} dB");
        before = level;
    }
}

/// The two sides of the echoes, and what is heard of them without the sound that goes in.
fn echoes_alone(knobs: &[(u16, f64)]) -> [Vec<f32>; 4] {
    let mut song = Song::new(knobs);
    song.block = 100;
    song.controls.recent(&mut []);
    // Only on the left, so that the sides differ.
    let sound: Vec<_> = noise(19_200).iter().map(|x| 0.5 * x).collect();
    let [l, r] = song.stereo(&sound, &vec![0.; sound.len()]);
    let (mut left, mut right) = (vec![0.; 4096], vec![0.; 4096]);
    assert_eq!(song.controls.recent_pair(&mut left, &mut right), 4096);
    let dry = song.controls.get(10) as f32 * 0.01;
    let from = sound.len() - 4096;
    let l = l.iter().zip(&sound).map(|(y, x)| y - dry * x);
    [left, right, l.skip(from).collect(), r[from..].to_vec()]
}

#[test]
fn a_window_sees_the_echoes_alone() {
    let loudest = |sound: &[f32]| sound.iter().fold(0f32, |most, x| most.max(x.abs()));
    let echo = [(0, 0.), (2, 50.), (10, 100.)];
    let ducked = [(4, 1.), (11, 60.), (23, 12.)];
    let [left, right, l, r] = echoes_alone(&[&echo[..], &ducked].concat());
    for (seen, heard) in [(&left, &l), (&right, &r)] {
        assert!(loudest(seen) > 0.01, "{}", loudest(seen));
        let apart: Vec<_> = seen.iter().zip(heard).map(|(a, b)| a - b).collect();
        assert!(loudest(&apart) < 1e-6, "{}", loudest(&apart));
    }
    assert!(loudest(&left) != loudest(&right));
    // The sound that goes in is loud, and no echo of it is heard.
    let [left, right, ..] = echoes_alone(&[&echo[..], &[(11, 0.)]].concat());
    assert_eq!((loudest(&left), loudest(&right)), (0., 0.));
}
