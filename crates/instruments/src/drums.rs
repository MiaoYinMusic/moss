//! Synthesize drum pad sounds.

use super::{Frame, PADS, Voice, balance, db, octaves, sine};

impl super::Instrument {
    /// Index in PADS, including the alternate MIDI keys accepted by Drums.
    pub fn drum_pad(key: u8) -> Option<usize> {
        let key = match key {
            35 => 36,
            43 => 41,
            47 => 45,
            48 => 50,
            57 => 49,
            53 | 59 => 51,
            70 => 82,
            _ => key,
        };
        PADS.iter().position(|p| p.0 == key)
    }
}

// Fundamental, seconds to -60 dB, body, noise, stick.
const KIT: [[f64; 5]; 16] = [
    [52., 0.62, 1., 0.06, 0.33],
    [185., 0.38, 0.53, 0.85, 0.37],
    [480., 0.14, 0.48, 0.22, 0.65],
    [970., 0.28, 0.10, 0.90, 0.30],
    [3800., 0.115, 0.16, 0.49, 0.18],
    [3200., 0.18, 0.12, 0.42, 0.15],
    [3500., 0.72, 0.17, 0.48, 0.25],
    [245., 0.24, 0.49, 0.87, 0.42],
    [92., 0.66, 0.78, 0.12, 0.39],
    [134., 0.55, 0.76, 0.14, 0.38],
    [178., 0.46, 0.72, 0.17, 0.36],
    [555., 0.41, 0.49, 0.10, 0.28],
    [2100., 2.85, 0.18, 0.58, 0.32],
    [1550., 2.3, 0.25, 0.34, 0.48],
    [4100., 0.32, 0.20, 0.52, 0.32],
    [5200., 0.17, 0.04, 0.53, 0.06],
];

impl Voice {
    pub(super) fn drum(&mut self, p: &[f64], rate: f64) -> Frame {
        let i = self.index;
        let p = &p[5 * i..];
        let [hz, seconds, body, noise, stick] = KIT[i];
        let t = self.age as f64 / rate;
        let time = t / (p[1] * 0.01);
        let decay = octaves(-10. * time / seconds);
        self.done = time > seconds * 1.5;
        let bright = 0.006 * p[2] + 0.4 * self.velocity;
        let pitch = hz * octaves(p[0] / 12.);
        let sweep = match i {
            0 => 3.8,
            8..=10 => 0.48,
            1 | 7 => 0.64,
            _ => 0.03,
        };
        let f = pitch * (1. + sweep * (0.6 + bright) * octaves(-112. * t));
        let metal = matches!(i,4..=6|12..=15);
        let mut tone = 0.;
        let ratios = match i {
            2 => [1., 1.63, 2.43, 3.71, 4.29, 5.12],
            11 => [1., 1.484, 3., 4.452, 5., 7.42],
            _ if metal => [1., 1.342, 1.813, 2.423, 2.796, 3.721],
            _ => [1., 1.59, 2.04, 2.53, 3.17, 4.09],
        };
        let ring = octaves(-18. * time / seconds);
        for (j, ratio) in ratios.into_iter().enumerate() {
            let hz = f * ratio;
            if hz >= rate * 0.48 {
                continue;
            }
            self.phase[j] = (self.phase[j] + hz / rate).fract();
            let strength = match j {
                0 => 1.,
                1 if i == 11 => 0.95,
                _ if metal => 0.56 * bright,
                _ => ring * bright * if i == 0 { 0.08 } else { 0.67 } / j as f64,
            };
            tone += sine(self.phase[j]) * strength;
        }
        let white = self.noise();
        let [lo, hi] = &mut self.drum_state;
        *lo += (white - *lo) * (pitch * if metal { 5. } else { 2. } / rate).clamp(0.01, 0.8);
        *hi += (white - *hi) * ((0.27 + bright * 0.72) * 48000. / rate).min(1.);
        let fizz = if metal { white - *lo } else { *hi - *lo };
        let burst = match i {
            3 if t < 0.033 => octaves(-460. * (t % 0.011)),
            0 => octaves(-90. * time),
            15 => (t * 95.).min(1.) * decay,
            1 | 7 => decay.sqrt() * ring.sqrt(),
            _ => decay,
        };
        let onset = (t * 9000.).min(1.);
        let transient = (white + 0.45 * sine(t * 1800.)) * stick * bright * octaves(-320. * t);
        let x = onset * (tone * body * decay + fizz * noise * burst * (0.55 + bright) + transient);
        let drive = 1. + self.velocity * 1.2;
        let y = x * drive / (1. + (x * drive).abs());
        balance([y * self.velocity * db(p[3]) * 0.73; 2], p[4] * 0.01)
    }
}
