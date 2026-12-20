//! Generate bandlimited synthesizer waveforms.

use super::{Frame, Voice, octaves, sine};

// Polynomial corrections to each step (and the integral for triangle corners).
fn step(t: f64, dt: f64) -> f64 {
    if t < dt {
        -(1. - t / dt).powi(2)
    } else if t > 1. - dt {
        ((t - 1.) / dt + 1.).powi(2)
    } else {
        0.
    }
}
fn corner(t: f64, dt: f64) -> f64 {
    let x = (1. - t.min(1. - t) / dt).max(0.);
    dt * x * x * x / 3.
}
fn osc(phase: &mut f64, dt: f64, wave: usize, width: f64) -> f64 {
    if dt >= 0.5 {
        return 0.;
    }
    let t = *phase;
    *phase = (t + dt).fract();
    match wave {
        0 => 2. * t - 1. - step(t, dt),
        1 => {
            let b = (t + 1. - width).fract();
            2. * (f64::from(t < width) - width) + step(t, dt) - step(b, dt)
        }
        2 => 1. - 4. * (t - 0.5).abs() + 4. * (corner(t, dt) - corner((t + 0.5).fract(), dt)),
        _ => sine(t),
    }
}

pub(super) struct Tuning {
    ratio: f64,
    unison: [(f64, f64); 4],
    count: usize,
}

pub(super) fn tuning(p: &[f64]) -> Tuning {
    let ratio = octaves(p[21] - 2. + p[20] / 12.);
    let count = 1 + p[27] as usize;
    let mut unison = [(0., 0.); 4];
    for (i, pair) in unison[..count].iter_mut().enumerate() {
        let spread = (2. * i as f64 + 1. - count as f64) * p[28] * 0.01 / (count - 1).max(1) as f64;
        *pair = (spread, octaves(spread * 0.018));
    }
    Tuning {
        ratio,
        unison,
        count,
    }
}

impl Voice {
    pub(super) fn synth(
        &mut self,
        p: &[f64],
        tuning: &Tuning,
        rate: f64,
        bend: f64,
        wheel: f64,
    ) -> (Frame, f64) {
        let glide = if p[15].round() == 1. { p[29] } else { 0. };
        self.pitch += (f64::from(self.key) - self.pitch) * (4000. / (glide * rate).max(1.)).min(1.);
        let lfo = sine(self.phase[9]) * (p[26] * 0.01 + wheel).min(1.);
        self.phase[9] = (self.phase[9] + p[25] / rate).fract();
        let pitch = self.pitch + bend * p[30] + if p[24] == 0. { lfo * 0.65 } else { 0. };
        let inc = 440. / rate * octaves((pitch - 69.) / 12.);
        let n = tuning.count;
        let mut out = [0.; 2];
        for (i, &(spread, detune)) in tuning.unison[..n].iter().enumerate() {
            let dt = inc * detune;
            let a = osc(&mut self.phase[2 * i], dt, p[16] as usize, p[19] * 0.01);
            let b = osc(
                &mut self.phase[2 * i + 1],
                dt * tuning.ratio,
                p[17] as usize,
                p[19] * 0.01,
            );
            let x = (a + (b - a) * p[18] * 0.01) / n as f64;
            out[0] += x * (1. - spread);
            out[1] += x * (1. + spread);
        }
        let sub = osc(&mut self.phase[8], inc * 0.5, 3, 0.5);
        let extra = 0.01 * (p[22] * sub + self.noise() * p[23]);
        let level = if p[24] == 2. {
            1. - 0.5 * (lfo.abs().max(p[26] * 0.01) - lfo)
        } else {
            1.
        };
        let modulation =
            (self.velocity - 0.75) * p[31] * 0.48 + if p[24] == 1. { lfo * 30. } else { 0. };
        (out.map(|x| (x + extra) * level), modulation)
    }
}
