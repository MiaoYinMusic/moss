//! Finds a loop that is hard to hear. For the thread of a button and not for that of the sound.

use super::read::room_for_fade;
use std::ops::Range;

/// In frames of the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loop {
    pub start: u64,
    pub end: u64,
    pub fade: u64,
}

/// The loudness of 20 ms is one step of a curve.
const STEP: usize = 960;

/// The longest that fits into the steady part of a sample. If that has a pitch, `period` is one
/// cycle of it in frames. The samples are in interleaved stereo.
pub fn find_loop(samples: &[f32], steady: Range<usize>, period: Option<f64>) -> Option<Loop> {
    /// How many pairs of a start and an end it tries, and with how many it goes on. The steady
    /// part may already fall a little at its end, so it also looks 100 and 200 ms before that.
    const ENDS: usize = 4;
    const BACK: [usize; 3] = [0, 4800, 9600];
    const LENGTHS: usize = 50;
    const BEST: usize = 10;
    // A chord has no period, but it is alike more often than not.
    let (reach, shortest) = period.map_or((240., 24000.), |period| (period * 0.5, 3000.));
    let half = (2. * reach).max(240.) as usize;
    let (low, high) = (steady.start + half, steady.end.checked_sub(half)?);
    let most = high
        .checked_sub(low)
        .filter(|most| *most as f64 >= shortest)?;
    let score = |start: usize, end: usize, stride: usize| {
        let (alike, louder) = compare(samples, start, end, half, stride);
        let shorter = 1. - (end - start) as f64 / most as f64;
        (alike - 0.05 * louder - 0.1 * shorter, alike)
    };
    let mut found = Vec::new();
    let ends = BACK.into_iter().flat_map(|back| {
        (0..ENDS).filter_map(move |i| high.checked_sub(back + (i as f64 * reach / 2.) as usize))
    });
    for end in ends {
        let most = end.saturating_sub(low) as f64;
        if most < shortest {
            continue;
        }
        for j in 0..LENGTHS {
            let length = most - (most - shortest) * j as f64 / (LENGTHS - 1) as f64;
            let length = period.map_or(length, |it| (length / it).floor() * it);
            if length >= shortest {
                let start = end - length.round() as usize;
                found.push((score(start, end, 4).0, start, end));
            }
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.dedup();
    found.truncate(BEST);
    let near = |start: usize, reach: usize, step: usize| {
        let starts = (start.saturating_sub(reach)..=start + reach).step_by(step);
        starts.filter(move |start| *start >= low)
    };
    let refined = found.into_iter().filter_map(|(_, start, end)| {
        let best = |starts: &mut dyn Iterator<Item = usize>, stride| {
            let starts = starts.filter(|start| (start + 2000) < end);
            let scored = starts.map(|start| (score(start, end, stride), start));
            scored.max_by(|a, b| a.0.0.total_cmp(&b.0.0))
        };
        let (_, start) = best(&mut near(start, reach as usize, 4), 4)?;
        let ((score, alike), start) = best(&mut near(start, 4, 1), 1)?;
        Some((score, alike, start as u64, end as u64))
    });
    let (_, alike, start, end) = refined.max_by(|a, b| a.0.total_cmp(&b.0))?;
    let length = end - start;
    let fade = if alike < 0.95 {
        length / 2
    } else {
        (length / 4).min(2400)
    };
    let fade = fade.min(room_for_fade(samples.len() as u64 / 2, (start, end)));
    Some(Loop { start, end, fade })
}

/// From where it has become loud, the longest part that falls less than 12 dB and in a straight
/// way. None for a hit.
pub fn steady_part(samples: &[f32], part: Range<usize>) -> Option<Range<usize>> {
    let (steps, _) = samples[2 * part.start..2 * part.end].as_chunks::<{ 2 * STEP }>();
    let powers: Vec<_> = steps.iter().map(mean).collect();
    let mut best = longest_line(&powers)?;
    // 150 ms.
    if best.len() * STEP < 7200 {
        return None;
    }
    if best.len() * STEP < 48000 {
        best = beating_part(&powers).unwrap_or(best);
    }
    Some(part.start + best.start * STEP..part.start + best.end * STEP)
}

fn mean(step: &[f32; 2 * STEP]) -> f64 {
    let power = step.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>();
    power / step.len() as f64
}

/// Several voices beat against each other, so one step of them says little, and a second says
/// more. Two seconds or longer. None for beats and words, which have gaps.
fn beating_part(powers: &[f64]) -> Option<Range<usize>> {
    /// Half of a second.
    const BESIDE: usize = 25;
    /// 12 dB, and voices that beat stay above it.
    const GAP: f64 = 16.;
    let calm = powers.windows(2 * BESIDE + 1);
    let calm: Vec<_> = (calm.map(|it| it.iter().sum::<f64>() / it.len() as f64)).collect();
    let found = longest_line(&calm).filter(|found| found.len() >= 4 * BESIDE)?;
    // Each of these stands for the step in its middle.
    let steps = found.start + BESIDE..found.end + BESIDE;
    let mut both = calm[found].iter().zip(&powers[steps.clone()]);
    both.all(|(calm, power)| power * GAP > *calm)
        .then_some(steps)
}

/// From these powers, one for each step.
fn longest_line(powers: &[f64]) -> Option<Range<usize>> {
    /// 10 s are enough for a loop.
    const MOST: usize = 500;
    let levels = powers.iter().map(|power| 10. * (power + 1e-12).log10());
    let levels: Vec<f64> = levels.collect();
    let most = levels.iter().copied().max_by(f64::total_cmp)?;
    if most < -90. {
        return None;
    }
    // In a low tone each step has another part of a cycle, so the loudest one can be anywhere.
    let loud = levels.iter().position(|level| *level >= most - 3.)?;
    let mut best = 0..0;
    // The attack may take a while longer.
    for first in loud..(loud + 10).min(levels.len()) {
        let [mut n, mut x, mut y, mut xx, mut xy] = [0f64; 5];
        for (i, level) in levels[first..].iter().take(MOST).enumerate() {
            let at = i as f64;
            n += 1.;
            x += at;
            y += level;
            xx += at * at;
            xy += at * level;
            if i < 1 {
                continue;
            }
            let slope = (n * xy - x * y) / (n * xx - x * x);
            let base = (y - slope * x) / n;
            let is_near = |(i, level): (usize, &f64)| (level - base - slope * i as f64).abs() <= 3.;
            let is_steady = (slope * at).abs() < 12.
                && levels[first..=first + i].iter().enumerate().all(is_near);
            if is_steady && i + 1 > best.len() {
                best = first..first + i + 1;
            }
        }
    }
    Some(best)
}

/// How alike the sound is around two places, up to 1, and how many decibels lie between them.
fn compare(samples: &[f32], a: usize, b: usize, half: usize, stride: usize) -> (f64, f64) {
    let [mut both, mut one, mut other] = [0f64; 3];
    for i in (0..2 * half).step_by(stride) {
        for c in 0..2 {
            let [x, y] = [a, b].map(|at| f64::from(samples[2 * (at + i - half) + c]));
            both += x * y;
            one += x * x;
            other += y * y;
        }
    }
    if one * other <= 0. {
        return (0., 96.);
    }
    let louder = 10. * (one / other).log10().abs();
    (both / (one * other).sqrt(), louder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_project_model::SAMPLE_RATE;
    use std::f64::consts::TAU;

    fn sound(seconds: f64, f: impl Fn(f64) -> f64) -> Vec<f32> {
        let frames = (seconds * SAMPLE_RATE) as usize;
        (0..frames)
            .flat_map(|i| [f(i as f64 / SAMPLE_RATE) as f32; 2])
            .collect()
    }

    fn search(samples: &[f32], part: Range<usize>, hz: Option<f64>) -> Option<Loop> {
        find_loop(
            samples,
            steady_part(samples, part)?,
            hz.map(|hz| SAMPLE_RATE / hz),
        )
    }

    /// Notes of a bowed string, which come in 0.2 s and end with the bow.
    fn bowed(hz: f64, seconds: f64) -> Vec<f32> {
        sound(seconds, |t| {
            let edge = (t / 0.2).min(1.) * ((seconds - t) / 0.3).min(1.);
            let part = |n: f64| (TAU * hz * n * t).sin() / n;
            0.3 * edge * (1..=6).map(|n| part(f64::from(n))).sum::<f64>()
        })
    }

    #[test]
    fn a_steady_tone_has_a_loop_that_is_hard_to_hear() {
        for hz in [41.2, 110., 233.1, 523.3, 1318.5] {
            let samples = bowed(hz, 3.);
            let found = search(&samples, 0..144000, Some(hz)).unwrap();
            let periods = (found.end - found.start) as f64 * hz / SAMPLE_RATE;
            println!("{hz} Hz: {found:?}, {periods:.3} periods");
            assert!((periods - periods.round()).abs() < 0.03, "{hz}: {periods}");
            let around = [found.start, found.end].map(|at| at as usize);
            let (alike, louder) = compare(&samples, around[0], around[1], 480, 1);
            assert!(alike > 0.98 && louder < 0.5, "{hz}: {alike}, {louder}");
            assert!(found.end - found.start > 48000);
            assert!((1..=2400).contains(&found.fade));
        }
    }

    #[test]
    fn a_chord_and_wind_have_a_loop_with_a_long_fade() {
        let chord = sound(4., |t| {
            let notes = [196., 246.94, 293.66, 369.99];
            0.15 * notes.iter().map(|hz| (TAU * hz * t).sin()).sum::<f64>()
        });
        let mut x = 1u32;
        let wind = sound(4., |_| 0.);
        let wind: Vec<_> = (wind.iter())
            .map(|_| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                x as i32 as f32 / 4294967296.
            })
            .collect();
        for (name, samples) in [("chord", chord), ("wind", wind)] {
            let found = search(&samples, 0..192000, None).unwrap();
            println!("{name}: {found:?}");
            assert!(found.end - found.start >= 24000, "{name}");
            assert!(found.fade >= 1000, "{name}");
        }
    }

    /// Five players are never quite in tune, so the loudness of 20 ms goes up and down.
    fn ensemble() -> Vec<f32> {
        sound(8., |t| {
            let edge = (t / 0.4).min(1.) * ((8. - t) / 0.4).min(1.);
            let voice = |cents: f64| {
                let hz = 220. * (cents / 1200.).exp2();
                let part = |n: f64| (TAU * hz * n * t + cents * n).sin() / n;
                (1..=8).map(|n| part(f64::from(n))).sum::<f64>()
            };
            0.08 * edge * [-13., -6., 1., 5., 12.].map(voice).iter().sum::<f64>()
        })
    }

    #[test]
    fn an_ensemble_that_beats_has_a_long_loop() {
        let samples = ensemble();
        for hz in [None, Some(220.)] {
            let found = search(&samples, 0..384_000, hz).unwrap();
            let around = [found.start, found.end].map(|at| at as usize);
            let (alike, louder) = compare(&samples, around[0], around[1], 480, 1);
            println!("{hz:?}: {found:?}, {alike:.3}, {louder:.1} dB");
            assert!(found.end - found.start > 96000, "{hz:?}: {found:?}");
            assert!(alike > 0.8 && louder < 2., "{hz:?}: {alike}, {louder}");
        }
        // With pauses it is no longer one sound, so the loop stays between two of them.
        let mut words = samples;
        for (i, x) in words.iter_mut().enumerate() {
            let is_pause = i / 2 % 28800 >= 24000;
            *x *= if is_pause { 0.01 } else { 1. };
        }
        let steady = steady_part(&words, 0..384_000).unwrap();
        assert!(steady.len() <= 28800, "{steady:?}");
    }

    #[test]
    fn a_hit_has_no_loop() {
        let hit = sound(1., |t| (TAU * 200. * t).sin() * (-t * 30.).exp());
        assert_eq!(search(&hit, 0..48000, Some(200.)), None);
        assert_eq!(search(&sound(1., |_| 0.), 0..48000, None), None);
        assert_eq!(search(&bowed(220., 3.), 0..4000, Some(220.)), None);
    }
}
