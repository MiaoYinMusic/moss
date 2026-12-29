//! Measure the echoes: their times, levels and tones, clicks, repeated bits and the picture.

use super::*;
use crate::tests::{RATE, TRANSPORT, noise};
use crate::{Controls, Effect, create};
use moss_audio_engine::{AudioProcessor, Transport};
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
        let sound = song.play(&click(3 * RATE as usize));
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
            for x in sound {
                quiet = if x.abs() > 0.001 { 0 } else { quiet + 1 };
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
