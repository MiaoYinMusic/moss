//! Build waveform peak summaries.

use std::ops::Range;
use std::sync::Arc;

use crate::MediaError;

const BLOCK: usize = 256;
const SCALE: f32 = i16::MAX as f32;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Peak(i16, i16);

impl Peak {
    fn merge(self, other: Self) -> Self {
        Self(self.0.min(other.0), self.1.max(other.1))
    }

    /// Left and right of interleaved pairs. Every file goes through here, so it takes eight pairs
    /// at once, for which a processor has instructions.
    fn measure(samples: &[f32]) -> [Self; 2] {
        let mut low = [f32::INFINITY; 16];
        let mut high = [f32::NEG_INFINITY; 16];
        let (chunks, rest) = samples.as_chunks::<16>();
        for chunk in chunks {
            low = std::array::from_fn(|i| low[i].min(chunk[i]));
            high = std::array::from_fn(|i| high[i].max(chunk[i]));
        }
        for (i, &sample) in rest.iter().enumerate() {
            low[i] = low[i].min(sample);
            high[i] = high[i].max(sample);
        }
        let quantize = |v: f32| (v.clamp(-1.0, 1.0) * SCALE).round() as i16;
        [0, 1].map(|side| {
            let low = low.iter().skip(side).step_by(2);
            let high = high.iter().skip(side).step_by(2);
            Self(
                quantize(low.copied().fold(f32::INFINITY, f32::min)),
                quantize(high.copied().fold(f32::NEG_INFINITY, f32::max)),
            )
        })
    }
}

/// One side of a stereo pair. Of more channels, the first two are the pair that Moss loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Left,
    Right,
}

/// Rows of blocks, the finest first.
type Levels = Vec<Vec<Peak>>;

/// Combined channel extrema at 256, 1024, 4096, ... frames per block.
/// Drawing values are quantized to signed 16-bit and limited to full scale.
/// Each channel has its own as well, from the first frame in which the two differ.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Peaks {
    frames: usize,
    /// Fine levels that are left out.
    skipped: usize,
    levels: Levels,
    sides: Option<Box<[Levels; 2]>>,
}

impl Peaks {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn levels(&self) -> usize {
        self.levels.len()
    }

    /// Whether the two channels sound different anywhere. How many a file has does not tell: a
    /// bounce of one voice in the middle has two that are the same.
    pub fn is_stereo(&self) -> bool {
        self.sides.is_some()
    }

    /// Only both channels together, which is a third of the memory.
    pub fn without_channels(&self) -> Self {
        Self {
            frames: self.frames,
            skipped: self.skipped,
            levels: self.levels.clone(),
            sides: None,
        }
    }

    /// At most 4,096 blocks at the finest level and both channels together, only to be drawn.
    /// A list of files keeps one for each, whatever its length.
    pub fn thinned(self: Arc<Self>) -> Arc<Self> {
        let skip = self.levels.partition_point(|row| row.len() > 4096);
        if skip == 0 {
            return self;
        }
        Arc::new(Self {
            frames: self.frames,
            skipped: self.skipped + skip,
            levels: self.levels[skip..].to_vec(),
            sides: None,
        })
    }

    /// Largest blocks no wider than a pixel, or the finest level when zoomed in.
    pub fn level_for(&self, frames_per_pixel: usize) -> usize {
        let blocks = frames_per_pixel / BLOCK;
        (blocks.max(1).ilog(4) as usize)
            .saturating_sub(self.skipped)
            .min(self.levels.len().saturating_sub(1))
    }

    /// How many frames a block of this level has. `range` looks at whole blocks.
    pub fn block(&self, level: usize) -> usize {
        BLOCK << (2 * (self.skipped + level))
    }

    /// Append complete interleaved stereo frames. The last partial block is
    /// immediately visible, even before recording stops.
    pub fn append(&mut self, samples: &[f32]) -> Result<(), MediaError> {
        if samples.iter().any(|v| !v.is_finite()) {
            return Err(MediaError::Invalid(
                "The waveform contains invalid samples.",
            ));
        }
        self.append_channels(samples, 2)
    }

    pub(crate) fn append_channels(
        &mut self,
        mut samples: &[f32],
        channels: usize,
    ) -> Result<(), MediaError> {
        if !samples.len().is_multiple_of(channels)
            || self.frames.checked_add(samples.len() / channels).is_none()
        {
            return Err(MediaError::Invalid(
                "Supply a whole number of audio frames.",
            ));
        }
        let mut pairs = [[0.0; 2]; BLOCK];
        while !samples.is_empty() {
            let count = samples.len().min((BLOCK - self.frames % BLOCK) * channels);
            let (block, rest) = samples.split_at(count);
            let block = if channels == 2 {
                block
            } else {
                for (pair, frame) in pairs.iter_mut().zip(block.chunks_exact(channels)) {
                    *pair = [frame[0], frame[1.min(channels - 1)]];
                }
                pairs[..count / channels].as_flattened()
            };
            let [left, right] = Peak::measure(block);
            let index = self.frames / BLOCK;
            // The same peaks can come from different samples.
            let differs = || {
                let pairs = block.as_chunks().0.iter();
                pairs.fold(false, |found, [left, right]| found | (left != right))
            };
            if self.sides.is_none() && (left != right || differs()) {
                // Until here both were the same.
                self.sides = Some(Box::new([self.levels.clone(), self.levels.clone()]));
            }
            if let Some(sides) = &mut self.sides {
                for (levels, peak) in sides.iter_mut().zip([left, right]) {
                    add(levels, index, peak);
                }
            }
            add(&mut self.levels, index, left.merge(right));
            self.frames += count / channels;
            samples = rest;
        }
        Ok(())
    }

    /// Union of blocks touching the half-open frame range. Returns silence for
    /// empty ranges, missing levels and columns outside the recording.
    pub fn range(&self, level: usize, frames: Range<usize>) -> (f32, f32) {
        self.range_in(&self.levels, level, frames)
    }

    /// The same for one channel.
    pub fn range_of(&self, channel: Channel, level: usize, frames: Range<usize>) -> (f32, f32) {
        let sides = self.sides.as_deref();
        let levels = sides.map_or(&self.levels, |sides| &sides[channel as usize]);
        self.range_in(levels, level, frames)
    }

    fn range_in(&self, levels: &Levels, level: usize, frames: Range<usize>) -> (f32, f32) {
        let Some(row) = levels.get(level) else {
            return (0.0, 0.0);
        };
        let end = frames.end.min(self.frames);
        if frames.start >= end {
            return (0.0, 0.0);
        }
        let index = |frame: usize| (frame / BLOCK) >> (2 * (self.skipped + level));
        let start = index(frames.start);
        let mut peak = row[start];
        for &next in &row[start + 1..=index(end - 1)] {
            peak = peak.merge(next);
        }
        (peak.0 as f32 / SCALE, peak.1 as f32 / SCALE)
    }
}

/// Puts what is in a part of a block into this block and into the coarser ones around it.
fn add(levels: &mut Levels, mut index: usize, mut peak: Peak) {
    let mut level = 0;
    loop {
        if level == levels.len() {
            // A new root must include the previous root's first block.
            let mut root = Vec::new();
            if level > 0 {
                root.push(levels[level - 1][0]);
            }
            levels.push(root);
        }
        let row = &mut levels[level];
        if index == row.len() {
            row.push(peak);
        } else {
            peak = row[index].merge(peak);
            row[index] = peak;
        }
        if row.len() == 1 {
            break;
        }
        index /= 4;
        level += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_levels_cover_the_same_blocks() {
        let mut samples = vec![0.0; 2 * (256 * 65 + 7)];
        for (i, frame) in samples.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let x = ((i / 256) % 13 + 1) as f32 / 16.0;
            frame[0] = x;
            frame[1] = -0.5 * x;
        }
        samples[511] = -1.5;
        samples[512] = 1.25;
        let mut peaks = Peaks::new();
        assert_eq!(peaks.range(0, 0..1), (0., 0.));
        assert!(peaks.append(&[0.0]).is_err());
        for chunk in samples.chunks(222) {
            peaks.append(chunk).unwrap();
            assert_eq!(
                peaks.range(peaks.levels() - 1, 0..usize::MAX),
                peaks.range(0, 0..usize::MAX)
            );
        }
        assert_eq!(peaks.levels(), 5);
        assert_eq!(peaks.level_for(1023), 0);
        assert_eq!(peaks.level_for(1024), 1);
        assert_eq!(peaks.level_for(usize::MAX), 4);
        assert_eq!(peaks.range(0, 255..257), (-1., 1.));
        assert_eq!(peaks.range(1, 256..257), (-1., 1.));
        assert_eq!(peaks.range(0, peaks.frames()..usize::MAX), (0., 0.));
        assert_eq!(peaks.range(100, 0..1), (0., 0.));
        for level in 0..peaks.levels() {
            let width = 256 * 4_usize.pow(level as u32);
            for (i, block) in samples.chunks(width * 2).enumerate() {
                let (low, high) = peaks.range(level, i * width..i * width + 1);
                let min = block.iter().copied().fold(f32::INFINITY, f32::min).max(-1.);
                let max = block
                    .iter()
                    .copied()
                    .fold(f32::NEG_INFINITY, f32::max)
                    .min(1.);
                assert!((low - min).abs() < 0.00002 && (high - max).abs() < 0.00002);
            }
        }
        let mut whole = Peaks::new();
        whole.append(&samples).unwrap();
        assert_eq!(peaks, whole);
    }

    #[test]
    fn thinning_keeps_the_extremes_and_the_last_partial_block() {
        let mut full = Peaks::new();
        for i in 0..16_385 {
            let x = (i % 31) as f32 / 32.;
            full.append(&[-x, x].repeat(BLOCK)).unwrap();
        }
        full.append(&[-1., 1.]).unwrap();
        let full = Arc::new(full);
        let thin = full.clone().thinned();
        assert_eq!(thin.frames(), full.frames());
        assert!(thin.levels[0].len() <= 4096);
        assert!(full.is_stereo() && !thin.is_stereo());
        assert_eq!(thin.levels() + 2, full.levels());
        assert_eq!(thin.level_for(1), 0);
        for level in 0..thin.levels() {
            let width = BLOCK << (2 * (level + 2));
            assert_eq!(thin.level_for(width), level);
            assert_eq!(thin.block(level), width);
            for i in (0..full.frames()).step_by(width) {
                assert_eq!(thin.range(level, i..i + 1), full.range(level + 2, i..i + 1));
            }
        }
    }

    #[test]
    fn a_short_waveform_keeps_every_level() {
        let mut peaks = Peaks::new();
        peaks.append(&[0.25; 2048]).unwrap();
        let peaks = Arc::new(peaks);
        assert!(Arc::ptr_eq(&peaks.clone().thinned(), &peaks));
    }

    #[test]
    fn each_channel_has_its_own_peaks() {
        // A click only on the left, in the third block.
        let mut samples = vec![0.25; 2 * 256 * 9];
        samples[2 * 600] = 0.75;
        let mut peaks = Peaks::new();
        for (piece, chunk) in samples.chunks(222).enumerate() {
            peaks.append(chunk).unwrap();
            assert_eq!(peaks.is_stereo(), piece >= 600 / 111, "piece {piece}");
        }
        let near = |a: (f32, f32), b: (f32, f32)| {
            assert!(
                (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4,
                "{a:?}, {b:?}"
            );
        };
        let quiet = (0.25, 0.25);
        for level in 0..peaks.levels() {
            let width = 256 << (2 * level);
            for start in (0..peaks.frames()).step_by(width) {
                let frames = start..start + width;
                let high = if frames.contains(&600) { 0.75 } else { 0.25 };
                near(
                    peaks.range_of(Channel::Left, level, frames.clone()),
                    (0.25, high),
                );
                near(peaks.range_of(Channel::Right, level, frames.clone()), quiet);
                near(peaks.range(level, frames), (0.25, high));
            }
        }
        // All at once is the same, and of more channels the first two count.
        let mut whole = Peaks::new();
        whole.append(&samples).unwrap();
        assert_eq!(peaks, whole);
        let four = samples
            .as_chunks()
            .0
            .iter()
            .flat_map(|&[l, r]| [l, r, 0.9, -0.9]);
        let mut peaks = Peaks::new();
        peaks.append_channels(&four.collect::<Vec<_>>(), 4).unwrap();
        assert_eq!(peaks, whole);
    }

    #[test]
    fn the_same_sound_on_both_sides_is_one_waveform() {
        let wave = |i: usize| (i as f32 * 0.1).sin();
        let mut peaks = Peaks::new();
        let both: Vec<_> = (0..1_000).flat_map(|i| [wave(i); 2]).collect();
        peaks.append(&both).unwrap();
        assert!(!peaks.is_stereo());
        let one = peaks.range(0, 0..500);
        assert_eq!(peaks.range_of(Channel::Right, 0, 0..500), one);
        // A microphone.
        let mut mono = Peaks::new();
        let samples: Vec<_> = (0..1_000).map(wave).collect();
        mono.append_channels(&samples, 1).unwrap();
        assert_eq!(mono, peaks);
    }

    /// Its lowest and highest samples are the same on both sides.
    #[test]
    fn a_side_that_is_turned_over_counts_as_stereo() {
        let wave = |i: usize| (i as f32 * std::f32::consts::TAU / 64.0).sin();
        let mut peaks = Peaks::new();
        let samples: Vec<_> = (0..1_024).flat_map(|i| [wave(i), -wave(i)]).collect();
        peaks.append(&samples).unwrap();
        assert!(peaks.is_stereo());
    }

    #[test]
    #[ignore = "release benchmark"]
    fn peaks_of_five_minutes() {
        let noise =
            |i: usize| (i.wrapping_mul(2_654_435_761) as u32 as f32 / u32::MAX as f32) - 0.5;
        for (what, side) in [("the same", 0), ("different", 1)] {
            let song: Vec<_> = (0..300 * 48_000)
                .flat_map(|i| [noise(i), noise(i + side)])
                .collect();
            for _ in 0..3 {
                let start = std::time::Instant::now();
                let mut peaks = Peaks::new();
                for chunk in song.chunks(2 * 16_384) {
                    peaks.append(chunk).unwrap();
                }
                eprintln!("{what} on both sides: {:?}", start.elapsed());
            }
        }
    }
}
