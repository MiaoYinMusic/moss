//! The highest level between the samples, as ITU-R BS.1770 annex 2 measures it.
//! A converter or an encoder draws a curve through the samples. Its tops may lie
//! up to 3 dB and more above the highest sample.

const TAPS: usize = 12;
/// The interpolating filter of annex 2, for four times the rate. The standard
/// gives it for 48 kHz, the rate of every project. Each phase is there with its
/// mirror image, so the direction of the samples does not matter.
const PHASES: [[f64; TAPS]; 4] = {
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

const fn reversed(of: [f64; TAPS]) -> [f64; TAPS] {
    let mut to = [0.; TAPS];
    let mut i = 0;
    while i < TAPS {
        to[i] = of[TAPS - 1 - i];
        i += 1;
    }
    to
}

/// The filter makes at most this much of its loudest sample: the largest sum of
/// the absolute values of one phase.
const GAIN: f64 = 2.03;

#[derive(Default)]
pub(super) struct TruePeak {
    last: [[f64; TAPS]; 2],
    /// For how many frames a sample stays in the filter that can raise the peak.
    near: usize,
    peak: f64,
}

impl TruePeak {
    pub fn add(&mut self, frame: [f64; 2]) {
        for (last, x) in self.last.iter_mut().zip(frame) {
            last.copy_within(1.., 0);
            last[TAPS - 1] = x;
            self.peak = self.peak.max(x.abs());
        }
        // Most samples lie so far below the peak that nothing between them can
        // exceed it. Leaving them out makes the meter several times faster.
        if frame.iter().any(|x| x.abs() * GAIN > self.peak) {
            self.near = TAPS;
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
