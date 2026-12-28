//! The noise of a voice.

/// Three filters that together fall by 3 dB in each octave from 20 Hz to 20 kHz, within half a
/// decibel: how much each keeps, and how much it takes in. The last number goes past them.
const PINK: [[f32; 2]; 3] = [
    [0.997_92, 0.030_46],
    [0.970_22, 0.085_54],
    [0.662_47, 0.294_58],
];
const PINK_PLAIN: f32 = 0.144_44;
/// Falls by 6 dB in each octave above 20 Hz.
const BROWN: [f32; 2] = [0.998_69, 0.042];

/// White, pink or brown. What one hears of them is equally strong.
pub struct Noise {
    seed: u32,
    pink: [f32; 3],
    brown: f32,
}

impl Noise {
    pub fn new(seed: u32) -> Self {
        Self {
            seed,
            pink: [0.; 3],
            brown: 0.,
        }
    }

    /// The next sample at twice the rate of the song. `color` is the place in the menu.
    #[inline(always)]
    pub fn sample(&mut self, color: usize) -> f32 {
        self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let white = self.seed as i32 as f32 * (1. / 2147483648.);
        match color {
            0 => white * 0.86,
            1 => {
                let mut sum = white * PINK_PLAIN;
                for (state, [keeps, takes]) in self.pink.iter_mut().zip(PINK) {
                    *state = *state * keeps + white * takes;
                    sum += *state;
                }
                sum * 0.63
            }
            _ => {
                self.brown = self.brown * BROWN[0] + white * BROWN[1];
                self.brown
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wave::transform::transform;

    #[test]
    fn each_noise_has_its_color() {
        const N: usize = 1 << 19;
        for (color, falls) in [(0, 0.), (1, 3.), (2, 6.)] {
            let mut noise = Noise::new(5);
            let mut wave: Vec<_> = (0..N)
                .map(|_| [f64::from(noise.sample(color)), 0.])
                .collect();
            transform(&mut wave, -1.);
            // The power of an octave that begins at so many Hertz, at a rate of 96 kHz.
            let power = |hz: usize| -> f64 {
                let place = |hz: usize| hz * N / 96000;
                let all = wave[place(hz)..place(2 * hz)].iter();
                all.map(|[a, b]| a * a + b * b).sum::<f64>() * 2. / (N as f64).powi(2)
            };
            for hz in [80, 160, 320, 640, 1280, 2560, 5120] {
                // An octave has twice the width of the one before.
                let slope = 10. * (power(hz) / power(2 * hz)).log10() + 10. * 2f64.log10();
                assert!((slope - falls).abs() < 1., "{color} at {hz} Hz: {slope:.2}");
            }
            let heard: f64 = (0..10).map(|octave| power(20 << octave)).sum();
            assert!((heard.sqrt() - 0.35).abs() < 0.05, "{color}: {heard:.3}");
        }
    }
}
