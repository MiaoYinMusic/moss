//! From 48 kHz to 44.1 kHz for a file. The converter of the sound output has to answer within a
//! callback and dampens the highest tones. This one has time, and loses nothing up to 20 kHz.

use std::f64::consts::{PI, TAU};

use crate::MediaError;

/// 44.1 kHz is 147/160 of 48 kHz, so there are only this many places between two frames.
const UP: usize = 147;
const DOWN: usize = 160;
/// How many frames on each side of a new one count.
const HALF: usize = 128;
/// In the middle of 20 kHz, up to where everything stays, and of what the old rate can hold
/// above 22.05 kHz, which would come back as a wrong tone.
const CUTOFF: f64 = 21_250.0;

/// Interleaved stereo at 48 kHz. `go_on` hears how far it is, and returns false to cancel.
pub fn to_44100(samples: &[f32], go_on: impl Fn(f32) -> bool) -> Result<Vec<f32>, MediaError> {
    let input = samples.as_chunks::<2>().0;
    let filters: Vec<[f64; 2 * HALF]> = (0..UP).map(filter).collect();
    let frames = (input.len() * UP).div_ceil(DOWN);
    let mut output = Vec::new();
    output.try_reserve_exact(2 * frames).map_err(|_| {
        MediaError::Invalid("Not enough memory for this rate. Choose 48 kHz or a shorter range.")
    })?;
    for frame in 0..frames {
        if frame.is_multiple_of(16_384) && !go_on(frame as f32 / frames as f32) {
            return Err(MediaError::Cancelled);
        }
        let place = frame * DOWN;
        // The filter begins this many frames before the first one of the sound, or behind it.
        let (first, filter) = (
            (place / UP + 1) as isize - HALF as isize,
            &filters[place % UP],
        );
        let near = match usize::try_from(first) {
            Ok(first) => input.get(first..first + 2 * HALF),
            Err(_) => None,
        };
        output.extend(match near.and_then(|near| near.as_array()) {
            Some(near) => apply(filter, near),
            // There is silence around the sound.
            None => apply(
                filter,
                &std::array::from_fn(|i| {
                    let at = first + i as isize;
                    *input.get(at as usize).unwrap_or(&[0.0; 2])
                }),
            ),
        });
    }
    Ok(output)
}

/// For a new frame that lies this many parts of 147 behind an old one.
fn filter(part: usize) -> [f64; 2 * HALF] {
    std::array::from_fn(|i| {
        let distance = i as f64 - (HALF - 1) as f64 - part as f64 / UP as f64;
        let width = 2.0 * CUTOFF / 48_000.0;
        let turn = PI * width * distance;
        let sinc = if turn == 0.0 { 1.0 } else { turn.sin() / turn };
        // Blackman-Harris: what is left behind the cutoff is 90 dB lower at once, and falls.
        let at = TAU * (distance + HALF as f64) / (2 * HALF) as f64;
        let window =
            0.35875 - 0.48829 * at.cos() + 0.14128 * (2.0 * at).cos() - 0.01168 * (3.0 * at).cos();
        width * sinc * window
    })
}

fn apply(filter: &[f64; 2 * HALF], near: &[[f32; 2]; 2 * HALF]) -> [f32; 2] {
    // Four sums side by side, which the processor can do at the same time.
    let mut sums = [[0.0; 2]; 4];
    for (filter, near) in filter
        .as_chunks::<4>()
        .0
        .iter()
        .zip(near.as_chunks::<4>().0)
    {
        for ((sum, factor), [left, right]) in sums.iter_mut().zip(filter).zip(near) {
            sum[0] += factor * f64::from(*left);
            sum[1] += factor * f64::from(*right);
        }
    }
    let [a, b, c, d] = sums;
    [0, 1].map(|side| (a[side] + b[side] + c[side] + d[side]) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: f64, frames: usize) -> Vec<f32> {
        let at = |i: usize| (0.5 * (TAU * hz * i as f64 / rate).sin()) as f32;
        (0..frames).flat_map(|i| [at(i), -0.5 * at(i)]).collect()
    }

    /// The loudest sample, without the first and last ones, where the sound begins with a click.
    fn loudest(samples: impl Iterator<Item = f32>, frames: usize) -> f64 {
        let within = samples.skip(2 * HALF).take(2 * (frames - 2 * HALF));
        20.0 * f64::from(within.fold(0.0, |top: f32, x| top.max(x.abs()))).log10()
    }

    #[test]
    fn a_44100_file_keeps_level_pitch_and_time() {
        for hz in [100.0, 997.0, 10_000.0, 18_000.0, 20_000.0] {
            let new = to_44100(&tone(hz, 48_000.0, 48_000), |_| true).unwrap();
            assert_eq!(new.len(), 2 * 44_100);
            let wanted = tone(hz, 44_100.0, 44_100);
            let error = loudest(new.iter().zip(&wanted).map(|(a, b)| a - b), 44_100);
            assert!(error < -110.0, "{hz} Hz: an error of {error:.1} dB");
        }
        // A click after one second is there after one second.
        let mut click = vec![0.0; 2 * 48_300];
        click[2 * 48_000] = 1.0;
        let new = to_44100(&click, |_| true).unwrap();
        let top = |a: &(usize, &f32), b: &(usize, &f32)| a.1.total_cmp(b.1);
        let (place, _) = new.iter().enumerate().max_by(top).unwrap();
        assert_eq!(place, 2 * 44_100);
        assert_eq!(new.len(), 2 * 44_376);
    }

    #[test]
    fn nothing_folds_back_into_a_44100_file() {
        for hz in [22_100.0, 23_000.0, 23_900.0] {
            let new = to_44100(&tone(hz, 48_000.0, 48_000), |_| true).unwrap();
            let left = loudest(new.into_iter(), 44_100);
            assert!(left < -100.0, "{hz} Hz: {left:.1} dB are left");
        }
    }

    #[test]
    fn a_conversion_can_be_cancelled_and_needs_no_sound() {
        let cancelled = to_44100(&[0.5; 2 * 48_000], |done| done < 0.5);
        assert!(matches!(cancelled, Err(MediaError::Cancelled)));
        assert_eq!(to_44100(&[], |_| true).unwrap(), []);
        assert_eq!(to_44100(&[0.0; 2], |_| true).unwrap(), [0.0; 2]);
    }

    #[test]
    #[ignore = "five-minute release benchmark"]
    fn five_minutes_to_44100() {
        let song = tone(997.0, 48_000.0, 48_000).repeat(300);
        let start = std::time::Instant::now();
        let new = to_44100(&song, |_| true).unwrap();
        eprintln!(
            "to 44.1 kHz: {:?}, {} frames",
            start.elapsed(),
            new.len() / 2
        );
    }
}
