//! Check that Drive adds no wrong tones, and that nothing tiny is left behind a sound.

use super::*;
use crate::wave::{
    parameters::{KNOBS, number},
    transform::transform,
};
use moss_sound_kit::Half;

const FRAMES: usize = 1 << 13;

/// The strongest wrong tone of a clipped wave under 20 kHz, against the strongest right one,
/// in decibels. The wave has so many periods in 8192 frames of the song.
fn wrong_tone(decibels: f64, periods: usize, wave: impl Fn(f64) -> f64) -> f64 {
    let mut drive = Drive::new(decibels, 48000.);
    let mut half = Half::default();
    let mut song = vec![];
    for step in 0..4 * FRAMES / STEP {
        let mut lane = [0.; STEP];
        for (s, sample) in lane.iter_mut().enumerate() {
            let at = (step * STEP + s) * periods;
            *sample = wave((at % (2 * FRAMES)) as f64 / (2 * FRAMES) as f64) as f32;
        }
        let mut lanes = [lane, lane];
        drive.next(decibels);
        drive.run(0, STEP, &mut lanes);
        song.extend(
            lanes[0]
                .chunks(2)
                .map(|x| [f64::from(half.down(x[0], x[1])), 0.]),
        );
    }
    let mut spectrum = song.split_off(FRAMES);
    transform(&mut spectrum, -1.);
    let [mut right, mut wrong] = [0_f64; 2];
    // The blocker leaves a little beside 0.
    for (k, [a, b]) in spectrum[..FRAMES * 20 / 48].iter().enumerate().skip(4) {
        let power = a * a + b * b;
        let strongest = if k % periods == 0 {
            &mut right
        } else {
            &mut wrong
        };
        *strongest = strongest.max(power);
    }
    10. * (wrong / right).log10()
}

#[test]
fn drive_has_few_wrong_tones() {
    // Up to where the wave table ends as well.
    let saw = |periods: usize| {
        let harmonics = (72000 * FRAMES / 48000 / periods).min(512);
        move |x: f64| -> f64 {
            let harmonic = |k: usize| sine(k as f64 * x) / k as f64;
            (1..=harmonics).map(harmonic).sum::<f64>() * 0.39
        }
    };
    for (periods, limit) in [(45, -69.), (179, -57.), (357, -51.), (715, -44.)] {
        let hz = periods * 48000 / FRAMES;
        for decibels in [6., 12., 24.] {
            let of_sine = wrong_tone(decibels, periods, |x| 0.7 * sine(x));
            let of_saw = wrong_tone(decibels, periods, saw(periods));
            assert!(
                of_sine.max(of_saw) < limit,
                "{hz} Hz, {decibels} dB: sine {of_sine:.1}, saw {of_saw:.1}"
            );
        }
    }
}

/// Some processors take a hundred times as long for the smallest numbers.
#[test]
fn nothing_tiny_stays_behind_a_sound() {
    let mut knobs = Values(KNOBS.each_ref().map(|knob| knob.default));
    let mut set = |id: u16, value| knobs.0[number(id)] = value;
    set(4200, 1.);
    set(4203, 90.);
    set(4204, 12.);
    let mut echoes = vec![[0.; 2]; ECHOES];
    for kind in 0..Type::ALL.len() {
        knobs.0[number(4201)] = kind as f64;
        let mut filter = Filter::new(&knobs, 0., 48000.);
        for step in 0..6000 {
            let saw = |s: usize| ((step * STEP + s) % 700) as f32 / 700.;
            let loud = if step < 100 { 0.5 } else { 0. };
            let lane = std::array::from_fn(|s| saw(s) * loud);
            let mut lanes = [lane, lane];
            filter.run(0, STEP, &mut lanes, &mut echoes);
            filter.next(&knobs, 0., 48000.);
            let (core, drive) = (&filter.now, &filter.drive);
            let mut left = [&core.state[..], &drive.state, &[drive.constant]]
                .concat()
                .concat();
            left.retain(|x| *x != 0.);
            let tiny = left.iter().find(|x| x.abs() < 1e-20);
            assert_eq!(tiny, None, "{kind} in step {step}");
            assert!(step < 5999 || left.is_empty(), "{kind}: {left:?}");
        }
    }
}
