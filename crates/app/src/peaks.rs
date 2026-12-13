//! Precomputed waveform overviews ("peak mipmaps").
//!
//! Level 0 stores one min/max pair per [`TICKS_PER_PEAK`] ticks and each level
//! above halves the resolution. Drawing picks the coarsest level that still
//! has a value for every pixel, or the finest one when zoomed in further. So a
//! column reads at most a few values, and the cost of drawing a waveform depends
//! on its width on the screen, not on clip length or zoom.

use moss_model::{TICKS_PER_QUARTER, Ticks, demo::SplitMix64};

const TICKS_PER_PEAK: f64 = 32.0;

/// Lowest and highest sample of a span, scaled to ±127.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peak {
    pub min: i8,
    pub max: i8,
}

impl Peak {
    fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }
}

pub struct PeakPyramid {
    /// Never empty, and no level is empty.
    levels: Vec<Box<[Peak]>>,
}

impl PeakPyramid {
    fn new(base: Vec<Peak>) -> Self {
        assert!(!base.is_empty());
        let mut levels = vec![base.into_boxed_slice()];
        while let Some(finest) = levels.last().filter(|l| l.len() > 1) {
            let coarser = finest
                .chunks(2)
                .map(|pair| pair.iter().copied().reduce(Peak::union).unwrap_or(pair[0]))
                .collect();
            levels.push(coarser);
        }
        Self { levels }
    }

    /// A made-up but plausible waveform: decaying hits over a noisy body.
    pub fn synthetic(seed: u64, length: Ticks) -> Self {
        let mut rng = SplitMix64(seed);
        let mut unit = move || rng.next() as f32 / u64::MAX as f32;
        let beat = TICKS_PER_QUARTER as f32;
        let hit_every = beat * [0.5, 1.0, 2.0][(unit() * 2.99) as usize];
        let decay = 2.0 + unit() * 6.0;
        let body = 0.1 + unit() * 0.35;
        let wobble = 1.0 + unit() * 3.0;

        let count = ((length as f64 / TICKS_PER_PEAK).ceil() as usize).max(1);
        let base = (0..count)
            .map(|i| {
                let tick = i as f32 * TICKS_PER_PEAK as f32;
                let since_hit = (tick % hit_every) / hit_every;
                let hit = (-decay * since_hit).exp();
                let swell = 0.75 + 0.25 * (tick / beat * wobble).sin();
                let level = (body + (1.0 - body) * hit) * swell * 120.0;
                Peak {
                    min: -(level * (0.4 + 0.6 * unit())) as i8,
                    max: (level * (0.4 + 0.6 * unit())) as i8,
                }
            })
            .collect();
        Self::new(base)
    }

    /// Picks the level to draw at a zoom where one column spans
    /// `ticks_per_column` ticks.
    pub fn at_zoom(&self, ticks_per_column: f64) -> PeakLevel<'_> {
        let wanted = (ticks_per_column / TICKS_PER_PEAK).max(1.0).log2() as usize;
        let level = wanted.min(self.levels.len() - 1);
        PeakLevel {
            peaks: &self.levels[level],
            ticks_per_peak: TICKS_PER_PEAK * (1u64 << level) as f64,
        }
    }
}

pub struct PeakLevel<'a> {
    peaks: &'a [Peak],
    ticks_per_peak: f64,
}

impl PeakLevel<'_> {
    /// The extremes between two times, relative to the clip start.
    pub fn over(&self, from: f64, to: f64) -> Peak {
        let last = self.peaks.len() - 1;
        let first = ((from / self.ticks_per_peak).max(0.0) as usize).min(last);
        let end = ((to / self.ticks_per_peak).ceil().max(0.0) as usize).clamp(first + 1, last + 1);
        self.peaks[first..end]
            .iter()
            .copied()
            .reduce(Peak::union)
            .unwrap_or(self.peaks[first])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_level_covers_the_level_below() {
        let pyramid = PeakPyramid::synthetic(1, 16 * 15_361);
        for pair in pyramid.levels.windows(2) {
            assert_eq!(pair[1].len(), pair[0].len().div_ceil(2));
            for (i, peak) in pair[0].iter().enumerate() {
                let parent = pair[1][i / 2];
                assert!(parent.min <= peak.min && parent.max >= peak.max);
            }
        }
        assert_eq!(pyramid.levels.last().unwrap().len(), 1);
    }

    #[test]
    fn a_column_never_reads_more_than_a_few_peaks() {
        let pyramid = PeakPyramid::synthetic(1, 16_000_000);
        for ticks_per_column in [8.0, 16.0, 32.0, 48.0, 126.4, 1_024.0, 14_400.0] {
            let level = pyramid.at_zoom(ticks_per_column);
            assert!(ticks_per_column / level.ticks_per_peak < 2.0);
        }
    }

    #[test]
    fn lookups_outside_the_clip_are_clamped() {
        let pyramid = PeakPyramid::synthetic(1, 48);
        let level = pyramid.at_zoom(16.0);
        assert_eq!(level.over(-800.0, -640.0), level.peaks[0]);
        assert_eq!(level.over(1e9, 2e9), *level.peaks.last().unwrap());
    }
}
