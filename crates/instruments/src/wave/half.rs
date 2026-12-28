//! From twice the rate of the song to the rate of the song.

/// One channel of the filter that takes away what lies above the song: two chains of all-pass
/// filters, which agree on the lower half of the spectrum and cancel each other in the upper.
/// At 48 kHz it is flat up to 20 kHz, and from 28 kHz on 100 dB are gone.
#[derive(Default, PartialEq)]
pub struct Half {
    first: [[f32; 2]; 4],
    second: [[f32; 2]; 4],
}

const FIRST: [f32; 4] = [0.147_382_41, 0.454_002_22, 0.732_671_8, 0.948_280_9];
const SECOND: [f32; 4] = [0.039_713_51, 0.295_352_83, 0.602_654_8, 0.845_266_9];

impl Half {
    /// Two samples in, one out.
    #[inline(always)]
    pub fn down(&mut self, first: f32, second: f32) -> f32 {
        0.5 * (chain(&mut self.first, &FIRST, first) + chain(&mut self.second, &SECOND, second))
    }

    /// The way back: one sample in, and two at twice the rate out.
    #[inline(always)]
    pub fn up(&mut self, x: f32) -> [f32; 2] {
        [
            chain(&mut self.second, &SECOND, x),
            chain(&mut self.first, &FIRST, x),
        ]
    }

    /// Ends what nobody hears any more, before the numbers get so small that a processor
    /// takes long for them. Between two steps, so it is at the same place in each block size.
    pub fn settle(&mut self) {
        for x in (self.first.iter_mut().chain(&mut self.second)).flatten() {
            if x.abs() < 1e-20 {
                *x = 0.;
            }
        }
    }
}

#[inline(always)]
fn chain(states: &mut [[f32; 2]; 4], coefficients: &[f32; 4], mut x: f32) -> f32 {
    for (state, coefficient) in states.iter_mut().zip(coefficients) {
        let y = state[0] + coefficient * (x - state[1]);
        *state = [x, y];
        x = y;
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wave::step::STEP;
    use moss_sound_kit::sine;

    /// In decibels, for a tone with so many Hertz in a song at 48 kHz.
    fn level(hz: f64) -> f64 {
        let mut half = Half::default();
        let tone = |i: usize| sine(i as f64 * hz / 96000.) as f32;
        let song = (0..52000).map(|i| half.down(tone(2 * i), tone(2 * i + 1)));
        // A second of it, after it has settled.
        let power: f64 = song.skip(4000).map(|x| f64::from(x).powi(2)).sum();
        10. * (power / 24000.).log10()
    }

    #[test]
    fn it_keeps_the_song_and_takes_what_would_fold_into_it() {
        for hz in [50., 1000., 5000., 10010., 15010., 19990.] {
            assert!(level(hz).abs() < 0.01, "{hz} Hz: {:.3} dB", level(hz));
        }
        for hz in [28000., 29010., 33330., 40010., 47000.] {
            assert!(level(hz) < -99., "{hz} Hz: {:.1} dB", level(hz));
        }
    }

    #[test]
    fn it_ends() {
        let mut half = Half::default();
        half.down(1., 1.);
        for _ in 0..100 {
            for _ in 0..STEP / 2 {
                half.down(0., 0.);
            }
            half.settle();
        }
        assert_eq!(half.first.concat(), [0.; 8]);
        assert_eq!(half.second.concat(), [0.; 8]);
    }
}
