//! The filters that read a sample between its frames, one for each quarter of an octave that a
//! note can be above the pitch of the file, and one more for the first eighth, where songs at
//! 44.1 kHz are. The higher it is, the more of the file they take away, because it would fold
//! back.

use moss_sound_kit::{log2, octaves, sine};
use std::{f64::consts::PI, sync::LazyLock};

const COUNT: usize = 22;
/// The most frames that a bank reads.
pub const LONGEST: usize = 256;

/// Rows of factors for the frames around a place, for places from one frame to the next. Each
/// row adds up to 1. The factors between two rows lie on a line.
pub struct Bank {
    /// How many frames it reads, a multiple of 8.
    pub points: usize,
    phases: usize,
    rows: Box<[f32]>,
}

/// All samplers share them: 2.3 MB.
static BANKS: LazyLock<[Bank; COUNT]> = LazyLock::new(|| std::array::from_fn(Bank::new));

/// Before the audio thread needs them.
pub fn build() {
    LazyLock::force(&BANKS);
}

/// So many octaves a bank takes away.
fn octaves_of(number: usize) -> f64 {
    match number {
        0 => 0.,
        1 => 0.125,
        _ => (number - 1) as f64 / 4.,
    }
}

/// The one for a sample that is read with this speed, in frames of the file. The borders lie
/// between two keys, so a vibrato does not go back and forth over one.
pub fn bank(speed: f64) -> &'static Bank {
    let up = log2(speed.max(1.)) - 0.05;
    let number = match up {
        ..=0. => 0,
        ..=0.125 => 1,
        _ => 1 + (4. * up).ceil() as usize,
    };
    &BANKS[number.min(COUNT - 1)]
}

impl Bank {
    fn new(number: usize) -> Self {
        /// How soon the window falls. More would let less through that is wrong, but take away
        /// more of what is right.
        const BETA: f64 = 8.;
        let away = octaves_of(number);
        let cut = octaves(-away);
        let points = (8 * (48. / cut / 8. - 1e-9).ceil() as usize).min(LONGEST);
        let phases = (512 >> away as usize).max(64);
        let half = (points / 2) as f64;
        let mut rows = vec![0.; (phases + 1) * points];
        let mut row = vec![0.; points];
        // The other half is the same backwards.
        for phase in 0..=phases / 2 {
            let place = phase as f64 / phases as f64;
            for (i, h) in row.iter_mut().enumerate() {
                let far = i as f64 - (half - 1.) - place;
                let window = 1. - (far / half) * (far / half);
                let x = far * cut;
                *h = if window < 0. {
                    0.
                } else if x == 0. {
                    bessel(BETA)
                } else {
                    sine(x * 0.5) / (PI * x) * bessel(BETA * window.sqrt())
                };
            }
            let sum: f64 = row.iter().sum();
            for (i, h) in row.iter().enumerate() {
                let h = (h / sum) as f32;
                rows[phase * points + i] = h;
                rows[(phases - phase) * points + points - 1 - i] = h;
            }
        }
        Self {
            points,
            phases,
            rows: rows.into(),
        }
    }

    /// The sound at `place`, from 0 to 1 on the way between the two frames in the middle of
    /// `frames`, which are as many as [`points`](Self::points) in stereo.
    #[inline(always)]
    pub fn read(&self, place: f64, frames: &[f32]) -> [f32; 2] {
        let place = place * self.phases as f64;
        // A place just before the next frame can be rounded to it.
        let row = (place as usize).min(self.phases - 1);
        let between = (place - row as f64) as f32;
        let rows = &self.rows[row * self.points..][..2 * self.points];
        let (near, far) = rows.split_at(self.points);
        // Eight sums, which are added in one order, so that each processor gets the same bits.
        let [mut left, mut right] = [[0f32; 8]; 2];
        let rows = near.as_chunks::<8>().0.iter().zip(far.as_chunks::<8>().0);
        for ((near, far), x) in rows.zip(frames.as_chunks::<16>().0) {
            for i in 0..8 {
                let h = near[i] + between * (far[i] - near[i]);
                left[i] += h * x[2 * i];
                right[i] += h * x[2 * i + 1];
            }
        }
        [left, right].map(|x| ((x[0] + x[4]) + (x[1] + x[5])) + ((x[2] + x[6]) + (x[3] + x[7])))
    }
}

/// The modified Bessel function of the first kind and order 0, of which Kaiser made his window.
fn bessel(x: f64) -> f64 {
    let quarter = x * x * 0.25;
    let (mut sum, mut term, mut k) = (1., 1., 1.);
    while term > sum * 1e-17 {
        term *= quarter / (k * k);
        sum += term;
        k += 1.;
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_on_a_frame_is_that_frame() {
        let bank = bank(1.);
        assert_eq!((bank.points, bank.phases), (48, 512));
        let mut frames = [0.; 96];
        for (i, x) in frames.iter_mut().enumerate() {
            *x = (i * 79 % 257) as f32 / 257. - 0.5;
        }
        let [left, right] = bank.read(0., &frames);
        assert!((left - frames[46]).abs() < 1e-7 && (right - frames[47]).abs() < 1e-7);
    }

    #[test]
    fn a_constant_stays_and_the_banks_fit_their_speeds() {
        for (number, bank) in BANKS.iter().enumerate() {
            let ones = vec![1.; 2 * bank.points];
            for i in 0..100 {
                let [left, _] = bank.read(f64::from(i) / 100., &ones);
                assert!((left - 1.).abs() < 2e-6, "{number}: {left}");
            }
            assert!(bank.points % 8 == 0 && bank.points <= LONGEST);
        }
        for semitones in 0..=72 {
            let speed = octaves(f64::from(semitones) / 12.);
            let number = BANKS.iter().position(|b| std::ptr::eq(b, bank(speed)));
            let cut = octaves(-octaves_of(number.unwrap()));
            // What is left ends less than 4 % above half of the rate, or folds from up there.
            assert!(
                cut * speed < 1.04 || number == Some(COUNT - 1),
                "{semitones}"
            );
        }
    }
}
