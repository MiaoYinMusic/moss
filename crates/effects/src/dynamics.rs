//! Process compression, gating and limiting.

use crate::{Dsp, Effect, Frame, Ramp, Settings, db, flush, pole};
use std::f64::consts::PI;

fn reduction(level: f64, threshold: f64, slope: f64, knee: f64) -> f64 {
    let over = level - threshold;
    let half = knee * 0.5;
    if over <= -half {
        0.
    } else if over >= half {
        slope * over
    } else {
        slope * (over + half).powi(2) / (2. * knee)
    }
}

fn makeup(v: &[f64]) -> f64 {
    v[6] + v[7] * reduction(0., v[0], 1. - 1. / v[1], v[2]) * 0.5
}

/// Steady-state transfer in dB for a constant detector level, including makeup and mix.
pub fn compressor_curve(values: &dyn Fn(u16) -> f64, input: f64) -> f64 {
    let params = Effect::Compressor.parameters();
    let v: [f64; 9] = std::array::from_fn(|i| params[i].clamp(values(params[i].id)));
    let opto = params[12].clamp(values(params[12].id));
    let gain = makeup(&v) - reduction(input, v[0], 1. - 1. / v[1], v[2].max(10. * opto));
    input + 20. * (1. + v[8] * 0.01 * (db(gain) - 1.)).log10()
}

fn speed(ms: f64, rate: f64) -> f64 {
    -(-1000. / (ms * rate)).exp_m1()
}

#[derive(Default)]
struct Detector {
    bass: f64,
    power: f64,
    envelope: f64,
    memory: f64,
}

impl Detector {
    fn sense(&mut self, x: f64, hp: f64, filter_mix: f64, rms: f64, integration: f64) -> f64 {
        self.bass = if filter_mix == 0. {
            0.
        } else {
            flush(self.bass + hp * (x - self.bass))
        };
        let signal = x - filter_mix * self.bass;
        let square = signal * signal;
        self.power = flush(self.power + integration * (square - self.power));
        square + rms * (self.power - square)
    }

    fn follow(&mut self, target: f64, attack: f64, release: f64, auto: f64, slow: f64) -> f64 {
        // A sustained note charges the slow cell. Brief peaks recover faster.
        self.memory = flush(self.memory + slow * (target - self.memory));
        let rate = if target > self.envelope {
            attack
        } else {
            release / (1. + auto * (self.memory * 0.3 - 0.5).clamp(-0.5, 4.))
        };
        self.envelope = flush(self.envelope + rate * (target - self.envelope));
        self.envelope
    }
}

#[derive(Default)]
pub(super) struct Compressor {
    detector: [Detector; 2],
    filter: Filter,
    params: Ramp<14>,
    reduction: f32,
}

impl Compressor {
    fn compress(&mut self, signal: Frame, side_chain: Frame) -> Frame {
        let &[
            threshold,
            slope,
            knee,
            attack,
            release,
            auto,
            gain,
            mix,
            rms,
            link,
            hp,
            filter_mix,
            integration,
            slow,
        ] = self.params.next();
        let power: [f64; 2] = std::array::from_fn(|i| {
            self.detector[i].sense(side_chain[i], hp, filter_mix, rms, integration)
        });
        let peak = power[0].max(power[1]);
        // Fully linked channels share the detector level and, once their
        // envelopes agree, the same gain computer.
        if link == 1.
            && self.detector[0].envelope == self.detector[1].envelope
            && self.detector[0].memory == self.detector[1].memory
        {
            let target = if peak <= 1e-12 {
                0.
            } else {
                reduction(10. * peak.log10(), threshold, slope, knee)
            };
            let amount = self.detector[0].follow(target, attack, release, auto, slow);
            self.detector[1].envelope = amount;
            self.detector[1].memory = self.detector[0].memory;
            self.reduction = amount as f32;
            let scale = 1. + mix * (db(gain - amount) - 1.);
            return signal.map(|v| v * scale);
        }
        self.reduction = 0.;
        std::array::from_fn(|i| {
            let linked = power[i] + link * (peak - power[i]);
            let target = if linked <= 1e-12 {
                0.
            } else {
                reduction(10. * linked.log10(), threshold, slope, knee)
            };
            let amount = self.detector[i].follow(target, attack, release, auto, slow);
            self.reduction = self.reduction.max(amount as f32);
            signal[i] * (1. + mix * (db(gain - amount) - 1.))
        })
    }
}

impl Dsp for Compressor {
    fn at_rest(&self) -> bool {
        self.detector
            .iter()
            .all(|d| d.envelope == 0. && d.memory == 0. && d.bass == 0. && d.power == 0.)
    }
    fn reset(&mut self) {
        *self = Self::default();
    }
    fn configure(&mut self, v: &[f64], s: Settings) {
        self.filter.configure(&v[13..], s);
        let opto = v[12];
        let hp = pole(v[11], s.rate);
        self.params.set(
            [
                v[0],
                1. - 1. / v[1],
                v[2].max(10. * opto),
                speed(v[3] + 4. * opto, s.rate),
                speed(v[4] + 50. * opto, s.rate),
                v[5].max(opto),
                makeup(v),
                v[8] * 0.01,
                v[9].max(0.65 * opto),
                v[10] * 0.01,
                hp,
                if hp == 0. { 0. } else { 1. },
                speed(10., s.rate),
                speed(250., s.rate),
            ],
            s.glide,
        );
    }
    fn tick(&mut self, x: Frame) -> Frame {
        self.keyed(x, x)
    }
    fn keyed(&mut self, x: Frame, key: Frame) -> Frame {
        let key = self.filter.apply(key);
        let wet = self.compress(x, key);
        if self.filter.listen { key } else { wet }
    }
    fn reduction(&self) -> f32 {
        self.reduction
    }
}

#[derive(Default)]
struct Filter {
    low: Frame,
    coefficient: f64,
    mode: u8,
    listen: bool,
}

impl Filter {
    fn configure(&mut self, v: &[f64], s: Settings) {
        self.mode = v[0] as u8;
        self.coefficient = pole(v[1], s.rate);
        self.listen = v[2] > 0.5;
    }

    fn apply(&mut self, x: Frame) -> Frame {
        if self.mode == 0 {
            return x;
        }
        std::array::from_fn(|c| {
            self.low[c] = flush(self.low[c] + self.coefficient * (x[c] - self.low[c]));
            if self.mode == 1 {
                x[c] - self.low[c]
            } else {
                self.low[c]
            }
        })
    }
}

#[derive(Default)]
pub(super) struct Gate {
    filter: Filter,
    params: Ramp<6>,
    open: bool,
    left: usize,
    amount: f64,
    reduction: f32,
}

impl Dsp for Gate {
    fn reset(&mut self) {
        *self = Self::default();
    }
    fn configure(&mut self, v: &[f64], s: Settings) {
        self.filter.configure(&v[6..], s);
        self.params.set(
            [
                db(v[0]),
                db(v[0] - v[1]),
                speed(v[2], s.rate),
                v[3] * s.rate / 1000.,
                speed(v[4], s.rate),
                db(-v[5]),
            ],
            s.glide,
        );
    }
    fn at_rest(&self) -> bool {
        false
    }
    fn tick(&mut self, x: Frame) -> Frame {
        self.keyed(x, x)
    }
    fn keyed(&mut self, x: Frame, key: Frame) -> Frame {
        let key = self.filter.apply(key);
        let &[high, low, attack, hold, release, floor] = self.params.next();
        let peak = key[0].abs().max(key[1].abs());
        if peak >= if self.open { low } else { high } {
            self.open = true;
            self.left = hold.round() as usize;
        } else if self.left > 0 {
            self.left -= 1;
        } else {
            self.open = false;
        }
        let (target, rate) = if self.open {
            (1., attack)
        } else {
            (0., release)
        };
        self.amount = flush(self.amount + rate * (target - self.amount));
        let gain = floor + self.amount * (1. - floor);
        self.reduction = (-20. * gain.log10()) as f32;
        if self.filter.listen {
            key
        } else {
            x.map(|v| v * gain)
        }
    }
    fn reduction(&self) -> f32 {
        self.reduction
    }
}

/// The interpolating filter of annex 2, for four times the rate. The standard
/// gives it for 48 kHz, the rate of every project. Each phase is there with its
/// mirror image, so the direction of the samples does not matter.
pub const TRUE_PEAK_PHASES: [[f64; 12]; 4] = {
    let outer = [
        0.0017089843750,
        0.0109863281250,
        -0.0196533203125,
        0.0332031250000,
        -0.0594482421875,
        0.1373291015625,
        0.9721679687500,
        -0.1022949218750,
        0.0476074218750,
        -0.0266113281250,
        0.0148925781250,
        -0.0083007812500,
    ];
    let inner = [
        -0.0291748046875,
        0.0292968750000,
        -0.0517578125000,
        0.0891113281250,
        -0.1665039062500,
        0.4650878906250,
        0.7797851562500,
        -0.2003173828125,
        0.1015625000000,
        -0.0582275390625,
        0.0330810546875,
        -0.0189208984375,
    ];
    [outer, inner, reversed(inner), reversed(outer)]
};

const fn reversed(of: [f64; 12]) -> [f64; 12] {
    let mut to = [0.; 12];
    let mut i = 0;
    while i < 12 {
        to[i] = of[12 - 1 - i];
        i += 1;
    }
    to
}

// Three stages of 2x interpolation. The first needs a steep transition
// close to Nyquist. At 2x the top octave is empty, so the second is short.
// Only calculate the missing half-samples, folding the symmetric FIR.
const FIRST: usize = 45;
const SECOND: usize = 6;
const DETECTION_DELAY: usize = FIRST + SECOND / 2 + SECOND.div_ceil(4);
// A Nyquist crest can be pi/16 from the nearest 8x observation.
// cos(pi/16) rounded down to leave room for the finite filters.
const PEAK_MARGIN: f64 = 0.98; // 0.175 dB

struct Interpolator<const N: usize> {
    taps: [f64; N],
    samples: Box<[Frame]>,
    cursor: usize,
}

impl<const N: usize> Interpolator<N> {
    fn new() -> Self {
        let mut taps = std::array::from_fn(|i| {
            let t = PI * (i as f64 - N as f64 + 0.5);
            t.sin() / t * 0.5 * (1. + (t / N as f64).cos())
        });
        let sum = taps.iter().sum::<f64>() * 2.;
        for c in &mut taps {
            *c /= sum;
        }
        Self {
            taps,
            samples: vec![[0.; 2]; N * 4].into_boxed_slice(),
            cursor: 0,
        }
    }
    fn push(&mut self, x: Frame) -> [Frame; 2] {
        self.samples[self.cursor] = x;
        self.samples[self.cursor + N * 2] = x;
        self.cursor = (self.cursor + 1) % (2 * N);
        let samples = &self.samples[self.cursor..self.cursor + N * 2];
        let mut sum = [[0.; 2]; 3];
        // Separate accumulators break the dependency between adjacent
        // multiply-adds. Both kernel lengths are multiples of three.
        for (i, taps) in self.taps.as_chunks::<3>().0.iter().enumerate() {
            for j in 0..3 {
                let a = samples[i * 3 + j];
                let b = samples[2 * N - 1 - i * 3 - j];
                sum[j][0] = (a[0] + b[0]).mul_add(taps[j], sum[j][0]);
                sum[j][1] = (a[1] + b[1]).mul_add(taps[j], sum[j][1]);
            }
        }
        [
            samples[N - 1],
            std::array::from_fn(|i| sum[0][i] + sum[1][i] + sum[2][i]),
        ]
    }
}

struct TruePeak {
    first: Interpolator<FIRST>,
    second: Interpolator<SECOND>,
    third: Interpolator<SECOND>,
}

impl TruePeak {
    fn new() -> Self {
        Self {
            first: Interpolator::new(),
            second: Interpolator::new(),
            third: Interpolator::new(),
        }
    }
    fn detect(&mut self, x: Frame) -> f64 {
        let mut peak = x[0].abs().max(x[1].abs());
        for sample in self.first.push(x) {
            for quarter in self.second.push(sample) {
                for y in self.third.push(quarter) {
                    peak = peak.max(y[0].abs()).max(y[1].abs());
                }
            }
        }
        // The shorter BS.1770 meter filter has some passband ripple.
        // Protect its peaks as well, using the same input history.
        let end = self.first.cursor + FIRST * 2;
        for phase in TRUE_PEAK_PHASES {
            let mut y: Frame = [0.; 2];
            for (sample, tap) in self.first.samples[end - 12..end].iter().zip(phase) {
                for i in 0..2 {
                    y[i] += sample[i] * tap;
                }
            }
            peak = peak.max(y[0].abs()).max(y[1].abs());
        }
        peak
    }
}

pub(super) struct Limiter {
    detector: TruePeak,
    audio: Box<[Frame]>,
    cursor: usize,
    gains: Box<[f64]>,
    index: usize,
    sum: f64,
    gain: f64,
    peaks: Frame,
    controls: Ramp<4>,
    reduction: f32,
}

impl Limiter {
    pub fn new(rate: f64) -> Self {
        // A peak is known half a FIR later. Reserve the rest of the
        // lookahead for a moving average, completed before that peak exits.
        let latency = ((rate * 0.002).round() as usize).max(DETECTION_DELAY + 2);
        Self {
            detector: TruePeak::new(),
            audio: vec![[0.; 2]; latency].into_boxed_slice(),
            cursor: 0,
            gains: vec![1.; latency - DETECTION_DELAY].into_boxed_slice(),
            index: 0,
            sum: 0.,
            gain: 1.,
            peaks: [0.; 2],
            controls: Default::default(),
            reduction: 0.,
        }
    }
}

impl Dsp for Limiter {
    fn at_rest(&self) -> bool {
        self.gain == 1. && self.gains.iter().all(|g| *g == 1.)
    }
    fn reset(&mut self) {
        self.detector.first.samples.fill([0.; 2]);
        self.detector.second.samples.fill([0.; 2]);
        self.detector.third.samples.fill([0.; 2]);
        self.audio.fill([0.; 2]);
        self.gains.fill(1.);
        self.sum = 0.;
        self.gain = 1.;
        self.peaks = [0.; 2];
        self.cursor = 0;
        self.reduction = 0.;
    }
    fn latency(&self) -> u32 {
        self.audio.len() as u32
    }
    fn reduction(&self) -> f32 {
        self.reduction
    }
    fn configure(&mut self, v: &[f64], s: Settings) {
        self.controls
            .set([db(v[0]), db(v[1]), speed(v[2], s.rate), v[3]], s.glide);
    }
    fn tick(&mut self, x: Frame) -> Frame {
        let &[drive, ceiling, release, auto] = self.controls.next();
        let input = x.map(|v| v * drive);
        let delayed = self.audio[self.cursor];
        self.audio[self.cursor] = input;
        self.cursor = (self.cursor + 1) % self.audio.len();

        // Two adjacent windows retain every detected peak for at least
        // one lookahead, including peaks just below a previous maximum.
        if self.cursor == 0 {
            self.peaks = [0., self.peaks[0]];
        }
        self.peaks[0] = self.peaks[0].max(self.detector.detect(input));
        let peak = self.peaks[0].max(self.peaks[1]);
        // Leave room for the maximum of a sinusoid halfway between two
        // 8x observations. Keep a full lookahead of attenuation on repeats.
        // The moving average still contains older, higher ceilings. Aim
        // ahead on a downward glide so it settles before the ceiling does.
        let ahead = self.controls.left.min(self.gains.len() - 1);
        let safe = (ceiling + self.controls.step[1].min(0.) * ahead as f64) * PEAK_MARGIN;
        let required = if peak > safe { safe / peak } else { 1. };
        if required <= self.gain {
            self.gain = required;
        } else {
            let speed = release / (1. + auto * (1.5 - 2. * self.gain));
            self.gain = (self.gain + speed * (1. - self.gain)).min(required);
            if self.gain > 1. - 1e-12 {
                self.gain = 1.;
            }
        }

        self.sum += self.gain - self.gains[self.index];
        self.gains[self.index] = self.gain;
        self.index = (self.index + 1) % self.gains.len();
        let gain = (1. + self.sum / self.gains.len() as f64).clamp(1e-30, 1.);
        self.reduction = if gain < 1. {
            (-20. * gain.log10()) as f32
        } else {
            0.
        };
        // Round inward at the f32 boundary, also during ceiling automation.
        let mut limit = ceiling as f32;
        if f64::from(limit) > ceiling {
            limit = limit.next_down();
        }
        delayed.map(|v| (v * gain).clamp(-f64::from(limit), f64::from(limit)))
    }
}
