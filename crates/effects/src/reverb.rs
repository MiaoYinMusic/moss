//! Stereo input diffusers feeding an eight-line feedback delay network.
//! The normalized Hadamard transform conserves energy. Each return loses
//! 60 dB per decay time, in proportion to the distance that line travelled.

use crate::delay::old::{Heads, Line, Tone};
use crate::{Dsp, Frame, Ramp, Settings, flush, pole};
use std::f64::consts::{FRAC_1_SQRT_2, TAU};

const N: usize = 8;
const LENGTHS: [f64; N] = [
    0.0297, 0.0329, 0.0371, 0.0411, 0.0437, 0.0483, 0.0531, 0.0593,
];
const NORM: f64 = FRAC_1_SQRT_2 * 0.5;

struct Diffuser {
    line: Line,
    length: usize,
}
impl Diffuser {
    fn tick(&mut self, x: f64, g: f64) -> f64 {
        let previous = self.line.at(self.length);
        let y = previous - g * x;
        self.line.push(x + g * y);
        y
    }
}

struct Return {
    line: Line,
    low: Frame,
    oscillator: Frame,
    rotation: Frame,
}

impl Return {
    fn read(&mut self, time: f64, other: f64, mix: f64, depth: f64) -> f64 {
        let [sin, cos] = self.oscillator;
        let [a, b] = self.rotation;
        self.oscillator = [a * sin + b * cos, a * cos - b * sin];
        let offset = depth * sin;
        let y = self.line.cubic(time + offset);
        if mix == 0. {
            y
        } else {
            y + mix * (self.line.cubic(other + offset) - y)
        }
    }
}

pub(super) struct Reverb {
    pre: [Line; 2],
    diffusers: [[Diffuser; 4]; 2],
    returns: [Return; N],
    tone: [Tone; 2],
    times: Heads<2>,
    gain: Ramp<N>,
    controls: Ramp<10>,
}

fn initial(i: usize) -> Frame {
    let (sin, cos) = (i as f64 * 2.4).sin_cos();
    [sin, cos]
}

impl Reverb {
    pub fn new(rate: f64) -> Self {
        let times = [
            [0.0047, 0.0031, 0.0083, 0.0127],
            [0.0053, 0.0037, 0.0073, 0.0113],
        ];
        let diffusers = times.map(|channel| {
            channel.map(|time| {
                let length = (time * rate).round();
                Diffuser {
                    line: Line::new(length),
                    length: length as usize,
                }
            })
        });
        let returns = std::array::from_fn(|i| {
            let (sin, cos) = (TAU * (0.29 + 0.081 * i as f64) / rate).sin_cos();
            Return {
                line: Line::new(rate * 0.11),
                low: [0.; 2],
                oscillator: initial(i),
                rotation: [cos, sin],
            }
        });
        Self {
            pre: std::array::from_fn(|_| Line::new(rate * 0.25)),
            diffusers,
            returns,
            tone: Default::default(),
            times: Default::default(),
            gain: Default::default(),
            controls: Default::default(),
        }
    }
}

fn scatter(x: &mut [f64; N]) {
    for stride in [1, 2, 4] {
        for group in x.chunks_exact_mut(stride * 2) {
            for i in 0..stride {
                let a = group[i];
                let b = group[i + stride];
                group[i] = a + b;
                group[i + stride] = a - b;
            }
        }
    }
}

impl Dsp for Reverb {
    fn at_rest(&self) -> bool {
        self.returns
            .iter()
            .all(|r| r.line.empty() && r.low == [0.; 2])
            && self.diffusers.iter().flatten().all(|d| d.line.empty())
            && self.pre.iter().all(Line::empty)
            && self.tone.iter().all(Tone::empty)
    }
    fn reset(&mut self) {
        for line in &mut self.pre {
            line.reset();
        }
        for d in self.diffusers.iter_mut().flatten() {
            d.line.reset();
        }
        for (i, r) in self.returns.iter_mut().enumerate() {
            r.line.reset();
            r.low = [0.; 2];
            r.oscillator = initial(i);
        }
        self.tone = Default::default();
    }
    fn configure(&mut self, v: &[f64], s: Settings) {
        let kind = v[0] as usize;
        let size = v[1] * 0.01 * [0.48, 1., 0.68][kind];
        let decay = v[2];
        self.times
            .set([s.rate * size, s.rate * v[3] * 0.001 + 1.], s.glide, false);
        self.gain.set(
            LENGTHS.map(|sec| 0.001_f64.powf(sec * size / decay)),
            s.glide,
        );
        // Scale damping with line length so small rooms don't lose their
        // high frequencies many times faster than large ones.
        let damping = v[4] * 0.01 * [1.15, 1., 0.72][kind];
        let cutoff = (17000. - 13000. * damping).max(3000.) / size.sqrt().sqrt();
        // A two-pole Butterworth return stays flat in the midrange even
        // after hundreds of round trips through a small, live room.
        let g = (std::f64::consts::PI * (cutoff / s.rate).min(0.48)).tan();
        let a = 1. / (1. + g * (std::f64::consts::SQRT_2 + g));
        // The longest input allpass (12.7 ms) must not outlive a short plate.
        let diffusion = [0.58_f64, 0.74, 0.86][kind].min(0.001_f64.powf(0.013 / decay));
        self.controls.set(
            [
                a,
                a * g,
                a * g * g,
                pole(v[5], s.rate),
                pole(v[6], s.rate),
                v[7] * 0.000012 * s.rate,
                v[8] * 0.01 * diffusion,
                v[9] * 0.01,
                v[10] * 0.01,
                v[11] * 0.01,
            ],
            s.glide,
        );
    }

    fn tick(&mut self, x: Frame) -> Frame {
        let &[k1, k2, k3, hp, lp, depth, diffusion, width, dry, wet] = self.controls.next();
        let (a, b, mix) = self.times.advance();
        let mut input = x;
        for i in 0..2 {
            let pre = &mut self.pre[i];
            pre.push(x[i]);
            let mut y = pre.read(a[1]);
            if mix != 0. {
                y += mix * (pre.read(b[1]) - y);
            }
            for d in &mut self.diffusers[i] {
                y = d.tick(y, diffusion);
            }
            input[i] = y;
        }

        let mut taps: [f64; N] = std::array::from_fn(|i| {
            self.returns[i].read(LENGTHS[i] * a[0], LENGTHS[i] * b[0], mix, depth)
        });
        scatter(&mut taps);
        let mut out = [0.; 2];
        for (i, channel) in out.iter_mut().enumerate() {
            *channel = self.tone[i].filter(taps[3 + 2 * i] * NORM, hp, lp);
        }
        let gains = self.gain.next();
        for (i, r) in self.returns.iter_mut().enumerate() {
            let feedback = taps[i] * NORM;
            let delta = feedback - r.low[1];
            let band = k1 * r.low[0] + k2 * delta;
            let low = r.low[1] + k2 * r.low[0] + k3 * delta;
            r.low = [flush(2. * band - r.low[0]), flush(2. * low - r.low[1])];
            let drive = if i < 4 { input[i % 2] } else { -input[i % 2] };
            r.line.push(0.5 * drive + gains[i] * low);
        }
        let mid = (out[0] + out[1]) * 0.5;
        let side = (out[0] - out[1]) * 0.5 * width;
        [
            dry * x[0] + wet * (mid + side),
            dry * x[1] + wet * (mid - side),
        ]
    }
}
