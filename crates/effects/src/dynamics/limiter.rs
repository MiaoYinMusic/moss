//! The Limiter: no true peak of music passes the ceiling, and the gain does not follow the wave of a bass.

use super::loudness::{Board, Meter};
use super::speed;
use crate::{Dsp, Frame, Ramp, Seen, Settings, db, millis};
use moss_sound_kit::level::SlidingMax;
use std::f64::consts::PI;
use std::sync::Arc;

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
        // additions. Both kernel lengths are multiples of three. `mul_add` would
        // be a call where the build does not know of a fused one.
        for (i, taps) in self.taps.as_chunks::<3>().0.iter().enumerate() {
            for j in 0..3 {
                let a = samples[i * 3 + j];
                let b = samples[2 * N - 1 - i * 3 - j];
                sum[j][0] += (a[0] + b[0]) * taps[j];
                sum[j][1] += (a[1] + b[1]) * taps[j];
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

/// The choice Lookahead in milliseconds. It is all of the latency.
const LOOKAHEAD_MS: [f64; 2] = [2., 6.];

/// A peak is known half a FIR later. The rest is for a moving average, which has arrived before
/// that peak leaves.
fn average(choice: usize, rate: f64) -> usize {
    millis(LOOKAHEAD_MS[choice], rate).max(DETECTION_DELAY + 2) - DETECTION_DELAY
}

pub(super) fn latency(choice: f64, rate: f64) -> usize {
    average(choice as usize, rate) + DETECTION_DELAY
}

/// How long a peak counts: half a period of 42 Hz and room for partials. A shorter time would
/// let go between two crests and distort the bass.
const HOLD_MS: f64 = 17.;

/// With Auto Release: how much of the reduction lasts, in what time it comes, and how Release
/// is divided. A short peak is forgotten at once, a loud part is not.
const LASTING: f64 = 0.7;
const CHARGE_MS: f64 = 300.;
const QUICK: f64 = 0.6;
const SLOW: f64 = 3.;

/// Everything below is no reduction.
const NOTHING: f64 = 1e-9;

/// The mean of the newest values of the ring of depths.
#[derive(Clone, Copy)]
struct Mean {
    frames: usize,
    sum: f64,
}

pub struct Limiter {
    detector: TruePeak,
    held: SlidingMax,
    /// 1 minus the gain: at once deep enough, and slowly back.
    depth: f64,
    memory: f64,
    /// Depths and sound, both for the longer lookahead.
    depths: Box<[f64]>,
    at: usize,
    audio: Box<[Frame]>,
    cursor: usize,
    /// How many frames nothing has been taken away.
    still: usize,
    now: Mean,
    before: Mean,
    wanted: usize,
    left: usize,
    fade: usize,
    /// Input Gain, Ceiling, Release for the short and the lasting part, Auto Release, Delta.
    params: Ramp<6>,
    charge: f64,
    lowest: f64,
    gain: f64,
    loudest: f64,
    meter: Meter,
}

impl Limiter {
    pub fn new(rate: f64, board: Arc<Board>) -> Self {
        let [short, long] = [0, 1].map(|choice| average(choice, rate));
        Self {
            detector: TruePeak::new(),
            held: SlidingMax::new(millis(HOLD_MS, rate).max(long)),
            depth: 0.,
            memory: 0.,
            depths: vec![0.; long].into(),
            at: 0,
            audio: vec![[0.; 2]; long + DETECTION_DELAY + 1].into(),
            cursor: 0,
            still: 0,
            now: Mean {
                frames: short,
                sum: 0.,
            },
            before: Mean {
                frames: short,
                sum: 0.,
            },
            wanted: short,
            left: 0,
            fade: 1,
            params: Ramp::default(),
            charge: speed(CHARGE_MS, rate),
            lowest: 1.,
            gain: 1.,
            loudest: 0.,
            meter: Meter::new(rate, board),
        }
    }

    /// Both lookaheads run until one has faded into the other.
    fn change_lookahead(&mut self) {
        let n = self.depths.len();
        let frames = self.wanted;
        // The one moment that costs: at most 1102 additions.
        let sum = (1..=frames)
            .map(|i| self.depths[(self.at + n - i) % n])
            .sum();
        self.before = std::mem::replace(&mut self.now, Mean { frames, sum });
        self.left = self.fade;
    }

    /// Takes the newest depth into a mean, and gives the gain with the sound that it is for.
    #[inline]
    fn read(&self, mean: Mean, depth: f64) -> (f64, f64, Frame) {
        let n = self.depths.len();
        let i = self.at + n - mean.frames;
        let sum = mean.sum + depth - self.depths[if i >= n { i - n } else { i }];
        let n = self.audio.len();
        let i = self.cursor + n - mean.frames - DETECTION_DELAY;
        let x = self.audio[if i >= n { i - n } else { i }];
        let gain = (1. - sum / mean.frames as f64).clamp(1e-30, 1.);
        (sum, gain, x)
    }
}

impl Dsp for Limiter {
    fn begin(&mut self, song: Option<i64>) {
        self.meter.begin(song.is_some());
    }

    fn configure(&mut self, v: &[f64], s: Settings) {
        let &[drive, ceiling, release, auto, lookahead, delta] = v else {
            unreachable!("the table of the Limiter has six numbers");
        };
        let quick = 1. + auto * (QUICK - 1.);
        self.params.set(
            [
                db(drive),
                db(ceiling),
                speed(quick * release, s.rate),
                speed((SLOW * release).min(5000.), s.rate),
                auto * LASTING,
                delta,
            ],
            s.glide,
        );
        self.wanted = average(lookahead as usize, s.rate);
        if s.glide == 0 {
            self.now.frames = self.wanted;
        } else {
            self.fade = s.glide;
        }
    }

    fn tick(&mut self, x: Frame) -> Frame {
        let falls = self.params.step[1].min(0.);
        let ahead = self.params.left.min(self.depths.len() - 1);
        let &[drive, ceiling, quick, slow, lasting, delta] = self.params.next();
        let input = x.map(|v| v * drive);
        let found = self.detector.detect(input);
        self.loudest = self.loudest.max(found);
        let peak = self.held.push(found);
        // Leave room for the maximum of a sinusoid halfway between two
        // 8x observations. Keep a full lookahead of attenuation on repeats.
        // The moving average still contains older, higher ceilings. Aim
        // ahead on a downward glide so it settles before the ceiling does.
        let safe = (ceiling + falls * ahead as f64) * PEAK_MARGIN;
        let needed = if peak > safe { 1. - safe / peak } else { 0. };
        self.depth = needed.max(self.depth - quick * self.depth);
        if self.depth < NOTHING {
            self.depth = 0.;
        }
        let mut depth = self.depth;
        if lasting > 0. {
            let step = if depth > self.memory {
                self.charge
            } else {
                slow
            };
            self.memory += step * (depth - self.memory);
            if self.memory < NOTHING {
                self.memory = 0.;
            }
            depth = depth.max(lasting * self.memory);
        } else {
            self.memory = 0.;
        }

        if self.left == 0 && self.now.frames != self.wanted {
            self.change_lookahead();
        }
        if depth > 0. {
            self.still = 0;
        } else {
            self.still += 1;
            if self.still >= self.depths.len() {
                // What rounding has left.
                (self.now.sum, self.before.sum) = (0., 0.);
            }
        }
        self.audio[self.cursor] = input;
        let (sum, gain, mut late) = self.read(self.now, depth);
        self.now.sum = sum;
        self.gain = gain;
        let mut out = late.map(|v| v * gain);
        if self.left > 0 {
            let (sum, gain, x) = self.read(self.before, depth);
            self.before.sum = sum;
            self.gain = self.gain.min(gain);
            self.left -= 1;
            let old = self.left as f64 / self.fade as f64;
            for i in 0..2 {
                out[i] += old * (x[i] * gain - out[i]);
                late[i] += old * (x[i] - late[i]);
            }
        }
        self.depths[self.at] = depth;
        self.at = if self.at + 1 == self.depths.len() {
            0
        } else {
            self.at + 1
        };
        self.cursor = if self.cursor + 1 == self.audio.len() {
            0
        } else {
            self.cursor + 1
        };
        self.lowest = self.lowest.min(self.gain);
        if delta > 0. {
            for i in 0..2 {
                // From 6 dB of reduction on more is taken away than left. That would pass the
                // ceiling, and cut off there it would be a distortion that the Limiter has not.
                let taken = late[i] - out[i];
                let taken = if taken.abs() > out[i].abs() {
                    out[i]
                } else {
                    taken
                };
                out[i] += delta * (taken - out[i]);
            }
        }
        // Round inward at the f32 boundary, also during ceiling automation.
        let mut limit = ceiling as f32;
        if f64::from(limit) > ceiling {
            limit = limit.next_down();
        }
        let limit = f64::from(limit);
        let out = out.map(|v| v.clamp(-limit, limit));
        let peak = if delta > 0. {
            out[0].abs().max(out[1].abs())
        } else {
            // The true peak of music lies between what the detector finds and the ceiling.
            found.min(ceiling)
        };
        self.meter.add(out, peak, self.gain);
        out
    }

    fn reset(&mut self) {
        self.detector.first.samples.fill([0.; 2]);
        self.detector.second.samples.fill([0.; 2]);
        self.detector.third.samples.fill([0.; 2]);
        self.held.clear();
        self.audio.fill([0.; 2]);
        self.depths.fill(0.);
        (self.depth, self.memory, self.still) = (0., 0., 0);
        (self.at, self.cursor, self.left) = (0, 0, 0);
        self.now = Mean {
            frames: self.wanted,
            sum: 0.,
        };
        (self.lowest, self.gain, self.loudest) = (1., 1., 0.);
        self.meter.clear();
    }

    fn at_rest(&self) -> bool {
        self.still >= self.depths.len()
            && self.memory == 0.
            && self.held.largest() == 0.
            && self.meter.is_silent()
    }

    fn seen(&mut self) -> Seen {
        let lowest = std::mem::replace(&mut self.lowest, self.gain);
        Seen {
            level: std::mem::take(&mut self.loudest) as f32,
            reduction: if lowest < 1. {
                (-20. * lowest.log10()) as f32
            } else {
                0.
            },
        }
    }
}
