//! How much quieter the clip of Drive makes a zone, so that Drive can give it back. It is measured
//! once and for the whole zone: a level that followed the sound would pump.

use moss_sound_kit::{log2, octaves};

/// The clips that are tried: this one, and each further one twice as hard. The last one is as
/// hard as Drive at 24 dB for a zone at 24 dB.
const FIRST: f64 = 0.5;
const CLIPS: usize = 10;

/// In octaves of the level, for each of these clips.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Losses([f32; CLIPS]);

/// x / √(1 + k²x²), as a power. `squared` is k².
fn clipped(power: f64, squared: f64) -> f64 {
    power / (1. + squared * power)
}

impl Losses {
    /// `data` is what a zone plays of its file, left and right in turn.
    pub fn new(data: &[f32]) -> Self {
        /// Of more frames, so many are measured.
        const MOST: usize = 1 << 15;
        /// The fraction of the golden ratio spreads them. In equal steps, a tone could always be
        /// at the same place.
        const APART: f64 = 0.618_033_988_749_894_9;
        let (frames, _) = data.as_chunks::<2>();
        let count = frames.len().min(MOST);
        let step = frames.len() as f64 / count.max(1) as f64;
        let squares: [f64; CLIPS] = std::array::from_fn(|i| {
            let hardness = FIRST * (1u64 << i) as f64;
            hardness * hardness
        });
        let (mut before, mut after) = (0., [0.; CLIPS]);
        for n in 0..count {
            let place = if frames.len() > MOST {
                (n as f64 + (n as f64 * APART).fract()) * step
            } else {
                n as f64
            };
            for x in frames[(place as usize).min(frames.len() - 1)] {
                let power = f64::from(x) * f64::from(x);
                before += power;
                for (sum, squared) in after.iter_mut().zip(squares) {
                    *sum += clipped(power, squared);
                }
            }
        }
        if !(before > 0. && before.is_finite()) {
            return Self::default();
        }
        Self(after.map(|after| (0.5 * log2(before / after)) as f32))
    }

    /// The gain that gives back what a clip of this hardness takes.
    pub fn makeup(&self, hardness: f64) -> f64 {
        let hardness = hardness / FIRST;
        let first = f64::from(self.0[0]);
        if hardness <= 1. {
            // The loss of a soft clip goes with its square.
            return octaves(first * hardness * hardness);
        }
        let way = log2(hardness).min((CLIPS - 1) as f64);
        let place = (way as usize).min(CLIPS - 2);
        // A curve through the two clips around it that also looks at the next ones.
        let at = |i: usize| f64::from(self.0[i]);
        let [from, to] = [at(place), at(place + 1)];
        let before = if place > 0 { at(place - 1) } else { first / 4. };
        let behind = if place + 2 < CLIPS {
            at(place + 2)
        } else {
            2. * to - from
        };
        let t = way - place as f64;
        let bend = 2. * before - 5. * from + 4. * to - behind;
        let turn = 3. * (from - to) + behind - before;
        octaves(from + 0.5 * t * (to - before + t * (bend + t * turn)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    fn tone(level: f64, hertz: f64, frames: usize) -> Vec<f32> {
        let frames = (0..frames).map(|i| level * (TAU * hertz * i as f64 / 48000.).sin());
        frames.flat_map(|x| [x as f32; 2]).collect()
    }

    /// Of a sine, the mean of the squares behind the clip is known.
    #[test]
    fn a_tone_gets_back_what_the_clip_takes() {
        for (level, hertz, frames) in [
            (0.9, 100., 48000),
            (0.1, 1000., 48000),
            // In equal steps of 88 frames, it would always be at the same place.
            (0.5, 48000. / 88., 88 << 15),
        ] {
            let losses = Losses::new(&tone(level, hertz, frames));
            for hardness in [0.1, 0.4, 0.5, 0.7, 1., 3., 10., 100., 256.] {
                let bent = (hardness * level) * (hardness * level);
                let after = (1. - 1. / f64::sqrt(1. + bent)) / (hardness * hardness);
                let wanted = 10. * (level * level / 2. / after).log10();
                let found = 20. * losses.makeup(hardness).log10();
                assert!(
                    (found - wanted).abs() < 0.1,
                    "{level}, {hertz} Hz, {hardness}: {found:.2}, {wanted:.2}"
                );
            }
        }
    }

    #[test]
    fn silence_needs_no_makeup() {
        for data in [vec![], vec![0.; 2000], vec![1e-30; 2000]] {
            let losses = Losses::new(&data);
            assert!((losses.makeup(16.) - 1.).abs() < 1e-6);
        }
    }
}
