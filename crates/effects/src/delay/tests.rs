//! Measure the echoes: their times, levels and tones, clicks, repeated bits and the picture.

use super::*;
use crate::tests::{RATE, TRANSPORT};
use crate::{Controls, Effect, create};
use moss_audio_engine::{AudioProcessor, Transport};
use std::{f64::consts::TAU, time::Instant};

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
            // The filters in the loop take a little time and level in each round.
            let late = place.abs_diff(200);
            assert!(late <= 1 + heard / 10, "{knobs:?} {echo:?} {late}");
            let most = 0.12 * heard as f64;
            assert!((level - echo.gain_db).abs() < most, "{echo:?} {level}");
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
