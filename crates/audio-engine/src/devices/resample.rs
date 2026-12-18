//! Plays at the sample rate of the project on a device that has another one.
//!
//! Logic Pro switches the device instead. That would disturb every other app, and
//! some headsets cannot do it while their microphone is open.

use std::f64::consts::{PI, TAU};

/// Positions between two frames for which the filter is worked out. In between, it
/// is interpolated.
const PHASES: usize = 256;
/// Frames on each side of a position that the filter looks at, at least.
const HALF: usize = 16;
/// The part of the band that is kept. Above it, the filter falls off.
const PASSBAND: f64 = 0.94;
/// Longer callbacks are filled in pieces.
const MAX_FRAMES: usize = 1024;

pub(crate) struct Converter {
    from_rate: f64,
    /// Source frames for each frame of the device.
    ratio: f64,
    half: usize,
    /// One filter of `2 * half` taps for each phase, and one more at the end.
    filters: Box<[f32]>,
    /// Interleaved stereo. The capacity is enough for every callback.
    source: Box<[f32]>,
    /// Frames in `source`.
    filled: usize,
    /// Where in `source` the next frame of the device lies.
    position: f64,
}

impl Converter {
    pub fn new(from_rate: f64, to_rate: f64) -> Self {
        let ratio = from_rate / to_rate;
        // A slower device cannot have the highest frequencies, so they go first.
        let cutoff = PASSBAND * ratio.recip().min(1.0);
        let half = (HALF as f64 * ratio.max(1.0)).ceil() as usize;
        let mut filters = Vec::with_capacity((PHASES + 1) * 2 * half);
        for phase in 0..=PHASES {
            let fraction = phase as f64 / PHASES as f64;
            let taps: Vec<_> = (0..2 * half)
                .map(|tap| {
                    let x = tap as f64 - (half - 1) as f64 - fraction;
                    sinc(x * cutoff) * window(x / half as f64)
                })
                .collect();
            let sum: f64 = taps.iter().sum();
            filters.extend(taps.iter().map(|tap| (tap / sum) as f32));
        }
        let longest = (MAX_FRAMES as f64 * ratio).ceil() as usize + 2 * half + 2;
        Self {
            from_rate,
            ratio,
            half,
            filters: filters.into(),
            source: vec![0.0; 2 * longest].into(),
            // Silence before the first frame.
            filled: half,
            position: (half - 1) as f64,
        }
    }

    /// How many frames [`fill`](Self::fill) can give with only `frames` more from the
    /// source.
    pub fn frames_from(&self, frames: usize) -> usize {
        // The filter also looks at what follows.
        let end = (self.filled + frames) as f64 - self.half as f64;
        ((end - self.position) / self.ratio).max(0.0) as usize
    }

    /// Fills `output` with `channels` samples per frame.
    ///
    /// Calls `render(source, nanos)` for the stereo frames that it needs. The first
    /// of them is heard `nanos` after the first one of `output`.
    pub fn fill(
        &mut self,
        output: &mut [f32],
        channels: usize,
        mut render: impl FnMut(&mut [f32], i64),
    ) {
        let nanos_per_frame = 1e9 / self.from_rate;
        let mut done = 0;
        for output in output.chunks_mut(MAX_FRAMES * channels) {
            let frames = output.len() / channels;
            let last = self.position + (frames.max(1) - 1) as f64 * self.ratio;
            let until = (last as usize + self.half + 1).min(self.source.len() / 2);
            if until > self.filled {
                let later = done as f64 * self.ratio + self.filled as f64 - self.position;
                let source = &mut self.source[2 * self.filled..2 * until];
                render(source, (later * nanos_per_frame) as i64);
                self.filled = until;
            }
            for frame in output.chunks_exact_mut(channels) {
                let [l, r] = self.next();
                match frame {
                    [mono] => *mono = (l + r) * 0.5,
                    [first, second, others @ ..] => {
                        (*first, *second) = (l, r);
                        others.fill(0.0);
                    }
                    [] => {}
                }
            }
            // Keep what the next frame looks back at.
            let used = (self.position as usize + 1).saturating_sub(self.half);
            self.source.copy_within(2 * used..2 * self.filled, 0);
            self.filled -= used;
            self.position -= used as f64;
            done += frames;
        }
    }

    fn next(&mut self) -> [f32; 2] {
        let whole = self.position as usize;
        let phase = (self.position - whole as f64) * PHASES as f64;
        let mix = phase.fract() as f32;
        let taps = 2 * self.half;
        let filters = &self.filters[phase as usize * taps..][..2 * taps];
        let (near, far) = filters.split_at(taps);
        let source = &self.source[2 * (whole + 1 - self.half)..][..2 * taps];
        let mut sum = [0.0; 2];
        for ((near, far), frame) in near.iter().zip(far).zip(source.as_chunks::<2>().0) {
            let tap = near + (far - near) * mix;
            sum[0] += frame[0] * tap;
            sum[1] += frame[1] * tap;
        }
        self.position += self.ratio;
        sum
    }
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

/// Blackman-Harris, from -1 to 1.
fn window(x: f64) -> f64 {
    if x.abs() >= 1.0 {
        return 0.0;
    }
    let phase = (x + 1.0) / 2.0 * TAU;
    0.35875 - 0.48829 * phase.cos() + 0.14128 * (2.0 * phase).cos() - 0.01168 * (3.0 * phase).cos()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Converts a sine and compares it with the same sine at the device's rate.
    /// Returns the largest error.
    fn error(from: f64, to: f64, hz: f64, callback: usize) -> f64 {
        let mut converter = Converter::new(from, to);
        let mut rendered = 0u64;
        let mut worst: f64 = 0.0;
        for n in 0..200 {
            let mut output = vec![9.0; callback * 2];
            converter.fill(&mut output, 2, |source, nanos| {
                // The time that the converter names is the time of the frame.
                let heard = (n * callback) as f64 / to + nanos as f64 * 1e-9;
                let expected = rendered as f64 / from + 1.0 / from;
                assert!((heard - expected).abs() < 1e-8, "{heard} {expected}");
                for frame in source.as_chunks_mut::<2>().0 {
                    let sample = (TAU * hz * (rendered + 1) as f64 / from).sin() as f32;
                    *frame = [sample, -sample];
                    rendered += 1;
                }
            });
            for (i, [l, r]) in output.as_chunks::<2>().0.iter().enumerate() {
                assert_eq!(*l, -r);
                let time = (n * callback + i) as f64 / to;
                if time > 0.01 {
                    worst = worst.max((f64::from(*l) - (TAU * hz * time).sin()).abs());
                }
            }
        }
        worst
    }

    #[test]
    fn a_sine_keeps_its_pitch_level_and_time() {
        for (to, hz) in [
            (44_100.0, 1_000.0),
            (44_100.0, 12_000.0),
            (96_000.0, 5_000.0),
        ] {
            for callback in [64, 256, 1_500] {
                let error = error(48_000.0, to, hz, callback);
                assert!(error < 2e-3, "{hz} Hz at {to}, {callback}: {error}");
            }
        }
        assert!(error(48_000.0, 16_000.0, 1_000.0, 160) < 2e-3);
        assert!(error(44_100.0, 48_000.0, 440.0, 1) < 2e-3);
    }

    #[test]
    fn what_a_slow_device_cannot_play_does_not_come_back_as_another_tone() {
        let mut converter = Converter::new(48_000.0, 16_000.0);
        let mut rendered = 0;
        let mut output = [0.0; 4_096];
        for _ in 0..4 {
            converter.fill(&mut output, 2, |source, _| {
                for frame in source.as_chunks_mut::<2>().0 {
                    *frame = [(TAU * 11_000.0 * f64::from(rendered) / 48_000.0).sin() as f32; 2];
                    rendered += 1;
                }
            });
        }
        assert!(output.iter().all(|sample| sample.abs() < 1e-3));
    }
}
