//! Interpolate samples for pitched playback.

use super::{Frame, Sample, Sound, Voice, balance, db, octaves, sine};
const HALF: usize = 24;
const STEPS: usize = 1024;

// Blackman-windowed sinc. Linear interpolation between phases avoids the
// characteristic pitched spur of rounding to the nearest phase.
pub(super) fn kernel() -> Box<[f64]> {
    (0..=HALF * STEPS + 1)
        .map(|i| {
            if i == 0 {
                return 1.;
            }
            let t = i as f64 / STEPS as f64;
            let a = t / HALF as f64;
            let window = 0.42 + 0.5 * sine(0.25 + a * 0.5) + 0.08 * sine(0.25 + a);
            sine(t * 0.5) / (std::f64::consts::PI * t) * window
        })
        .collect()
}

fn read(sample: &Sample, kernel: &[f64], pos: f64, step: f64) -> Frame {
    let (Sound { zone: z, .. }, data) = sample;
    let first = z.start as i64;
    let last = z.end as i64 - 1;
    let x = if z.reverse {
        last as f64 - pos
    } else {
        first as f64 + pos
    };
    let center = x.floor() as i64;
    if step == 1. && x == center as f64 {
        let i = 2 * center.clamp(first, last) as usize;
        return [data[i].into(), data[i + 1].into()];
    }
    let scale = 1. / step.max(1.);
    let radius = (HALF as f64 / scale).ceil().min(96.) as i64;
    let mut sum = [0.; 2];
    let mut norm = 0.;
    for j in center - radius + 1..=center + radius {
        let phase = (x - j as f64).abs() * scale * STEPS as f64;
        let k = phase as usize;
        if k >= HALF * STEPS {
            continue;
        }
        let h = kernel[k] + (phase - k as f64) * (kernel[k + 1] - kernel[k]);
        let i = 2 * j.clamp(first, last) as usize;
        sum[0] += h * f64::from(data[i]);
        sum[1] += h * f64::from(data[i + 1]);
        norm += h;
    }
    sum.map(|v| v / norm.max(1e-9))
}

impl Voice {
    pub(super) fn sample(
        &mut self,
        sample: &Sample,
        kernel: &[f64],
        p: &[f64],
        rate: f64,
        bend: f64,
    ) -> Frame {
        let z = sample.0.zone;
        let step = 48000. / rate
            * octaves((self.pitch - f64::from(z.root) + z.cents * 0.01 + 2. * bend) / 12.);
        let mut out = read(sample, kernel, self.position, step);
        if let Some((a, b)) = z.sustain.filter(|_| p[16] == 0. && !self.released) {
            let (a, b) = if z.reverse {
                (z.end - b, z.end - a)
            } else {
                (a - z.start, b - z.start)
            };
            let (a, b, fade) = (a as f64, b as f64, z.crossfade as f64);
            let into = self.position - (b - fade);
            if fade > 0. && into >= 0. {
                let next = read(sample, kernel, a + into, step);
                for i in 0..2 {
                    out[i] += (next[i] - out[i]) * into / fade;
                }
            }
            self.position += step;
            if self.position >= b {
                self.position = a + fade + (self.position - b) % (b - a - fade);
            }
        } else {
            self.position += step;
        }
        self.done = self.position >= (z.end - z.start) as f64;
        balance(out, z.pan).map(|x| x * db(z.gain_db))
    }
}
