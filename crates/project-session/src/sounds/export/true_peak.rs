//! The highest level between the samples, as ITU-R BS.1770 annex 2 measures it.
//! A converter or an encoder draws a curve through the samples. Its tops may lie
//! up to 3 dB and more above the highest sample.

const TAPS: usize = 12;
use moss_effects::TRUE_PEAK_PHASES as PHASES;

/// The filter makes at most this much of its loudest sample: the largest sum of
/// the absolute values of one phase.
const GAIN: f64 = 2.03;

#[derive(Default)]
pub(in crate::sounds) struct TruePeak {
    last: [[f64; TAPS]; 2],
    /// For how many frames a sample stays in the filter that can raise the peak.
    near: usize,
    /// How many frames still come before the first top that counts.
    skip: usize,
    peak: f64,
}

impl TruePeak {
    /// Of a whole sound with two channels.
    pub fn of(samples: &[f32]) -> f64 {
        let mut meter = Self::default();
        for &[l, r] in samples.as_chunks().0 {
            meter.add([l.into(), r.into()]);
        }
        meter.finish()
    }

    /// Silence at a cut would add a click that nobody hears, so the filter gets the
    /// recording beyond it. `at` counts from the first frame of the region.
    pub fn start_region(&mut self, at: impl Fn(i64) -> [f64; 2]) {
        // With frame n in the filter, the tops lie between n−6 and n−5.
        self.skip = TAPS - usize::from(top(at(0)) > top(at(-1)));
        for i in -(TAPS as i64 / 2)..0 {
            self.filter(at(i));
        }
    }

    /// Here `at` counts from the first frame after the region. A top right on a cut
    /// belongs to its louder side: the next hit must not set the level before it.
    pub fn finish_region(mut self, at: impl Fn(i64) -> [f64; 2]) -> f64 {
        let on_cut = i64::from(top(at(-1)) >= top(at(0)));
        for i in 0..TAPS as i64 / 2 - 1 + on_cut {
            self.filter(at(i));
        }
        self.peak
    }

    pub fn add(&mut self, frame: [f64; 2]) {
        self.peak = self.peak.max(top(frame));
        self.filter(frame);
    }

    fn filter(&mut self, frame: [f64; 2]) {
        for (last, x) in self.last.iter_mut().zip(frame) {
            last.copy_within(1.., 0);
            last[TAPS - 1] = x;
        }
        // Most samples lie so far below the peak that nothing between them can
        // exceed it. Leaving them out makes the meter several times faster.
        if top(frame) * GAIN > self.peak {
            self.near = TAPS;
        }
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        if self.near == 0 {
            return;
        }
        self.near -= 1;
        for last in &self.last {
            for phase in &PHASES {
                let x: f64 = last.iter().zip(phase).map(|(x, c)| x * c).sum();
                self.peak = self.peak.max(x.abs());
            }
        }
    }

    /// The peak so far. The next interval goes on in the same sound, so the
    /// filter keeps its samples.
    pub fn finish_interval(&mut self) -> f64 {
        self.near = TAPS;
        std::mem::take(&mut self.peak)
    }

    /// The sound ends here, and the last samples leave the filter.
    pub fn finish(mut self) -> f64 {
        for _ in 0..TAPS {
            self.add([0.; 2]);
        }
        self.peak
    }
}

fn top([l, r]: [f64; 2]) -> f64 {
    l.abs().max(r.abs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{PI, TAU};

    fn db(x: f64) -> f64 {
        20. * x.log10()
    }

    /// A steady sine without its first and last samples, where the sound would
    /// begin and end with a click.
    fn sine(cycles: f64, phase: f64, gain: f64) -> f64 {
        let mut meter = TruePeak::default();
        let mut peak = 0.;
        for i in 0..4800 {
            if i == 100 {
                meter.finish_interval();
            }
            let x = gain * (TAU * cycles * i as f64 + phase).sin();
            meter.add([0., x]);
            peak = meter.peak;
        }
        db(peak)
    }

    #[test]
    fn tops_between_the_samples_count() {
        // The tests 15 to 19 of EBU Tech 3341, which allows +0.2 and −0.4 dB.
        for (cycles, degrees, gain, expected) in [
            (1. / 4., 0., 0.5, -6.),
            (1. / 4., 45., 0.5, -6.),
            (1. / 6., 60., 0.5, -6.),
            (1. / 8., 67.5, 0.5, -6.),
            (1. / 4., 45., 1.41, 3.),
        ] {
            let read = sine(cycles, degrees * PI / 180., gain);
            assert!((expected - 0.4..=expected + 0.2).contains(&read), "{read}");
        }
        assert!(sine(0.25, PI / 4., 1.) > -0.4);
    }

    #[test]
    fn leaving_out_low_samples_changes_nothing() {
        let sum = |phase: &[f64; TAPS]| phase.iter().map(|c| c.abs()).sum::<f64>();
        assert!(PHASES.iter().all(|phase| sum(phase) < GAIN));
        let mut seed = 1u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(seed) / f64::from(u32::MAX) * 2. - 1.
        };
        for level in [0.2, 0.5, 0.9] {
            let mut meter = TruePeak::default();
            let mut every = TruePeak::default();
            for i in 0..5000 {
                let x = noise() * if i % 700 < 20 { 1. } else { level };
                meter.add([x, -x]);
                every.near = TAPS;
                every.add([x, -x]);
            }
            assert_eq!(meter.peak, every.peak);
            assert_eq!(meter.finish(), every.finish());
        }
    }

    #[test]
    fn a_top_on_a_cut_belongs_to_its_louder_side() {
        let piece = |wave: &[f64], from: usize, to: usize| {
            let at = |i: i64| [0., wave.get(i as usize).copied().unwrap_or(0.)];
            let mut meter = TruePeak::default();
            meter.start_region(|i| at(from as i64 + i));
            (from..to).for_each(|i| meter.add(at(i as i64)));
            meter.finish_region(|i| at(to as i64 + i))
        };
        // The highest top lies between the frames 19 and 20.
        for (left, right) in [(0.5, 0.5), (0.5, 0.45), (0.45, 0.5)] {
            let mut wave = [0.; 40];
            (wave[19], wave[20]) = (left, right);
            let whole = piece(&wave, 0, 40);
            assert!(whole > 0.55);
            let sides = [piece(&wave, 0, 20), piece(&wave, 20, 40)];
            assert_eq!(sides[0].max(sides[1]), whole);
            assert_eq!(sides[0] == whole, left >= right, "{sides:?}");
        }
        // A hit begins or ends right at the cut.
        for hit in [19, 20] {
            let mut wave = [0.; 40];
            wave[hit] = 1.;
            let sides = [piece(&wave, 0, 20), piece(&wave, 20, 40)];
            assert_eq!(sides[hit - 19], 1.);
            assert!(sides[20 - hit] < 0.21, "{sides:?}");
        }
        // Where the recording itself begins, nothing changes.
        let wave = [0.8, -0.8, 0.8, 0.1];
        let mut meter = TruePeak::default();
        wave.iter().for_each(|&x| meter.add([0., x]));
        let whole = meter.finish();
        assert!(whole > 0.85, "{whole}");
        assert_eq!(piece(&wave, 0, 4), whole);
    }

    #[test]
    fn the_end_of_a_sound_leaves_the_filter() {
        // The last two samples lie on both sides of a top.
        let mut meter = TruePeak::default();
        for x in [0., 0.7, 0.7] {
            meter.add([x, 0.]);
        }
        assert!(meter.peak < 0.75);
        assert!(meter.finish() > 0.8);
    }
}
