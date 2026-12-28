//! Build waveform peak summaries.

use std::ops::Range;
use std::sync::Arc;

use crate::MediaError;

const BLOCK: usize = 256;
const SCALE: f32 = i16::MAX as f32;
const INVALID: MediaError =
    MediaError::Invalid("Invalid waveform data. Rebuild it from the audio file.");

#[derive(Clone, Copy, Debug, PartialEq)]
struct Peak(i16, i16);

impl Peak {
    fn merge(self, other: Self) -> Self {
        Self(self.0.min(other.0), self.1.max(other.1))
    }

    fn measure(samples: &[f32], channels: usize) -> Self {
        let mut low = f32::INFINITY;
        let mut high = f32::NEG_INFINITY;
        let mut include = |&sample: &f32| {
            low = low.min(sample);
            high = high.max(sample);
        };
        if channels <= 2 {
            samples.iter().for_each(include);
        } else {
            // Match the stereo pair used when loading this recording.
            for frame in samples.chunks_exact(channels) {
                include(&frame[0]);
                include(&frame[1]);
            }
        }
        let quantize = |v: f32| (v.clamp(-1.0, 1.0) * SCALE).round() as i16;
        Self(quantize(low), quantize(high))
    }
}

/// Combined channel extrema at 256, 1024, 4096, ... frames per block.
/// Drawing values are quantized to signed 16-bit and limited to full scale.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Peaks {
    frames: usize,
    /// Fine levels that are left out.
    skipped: usize,
    levels: Vec<Vec<Peak>>,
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

    /// At most 4,096 blocks at the finest level, only to be drawn. A list of files keeps
    /// one for each, whatever its length.
    pub fn thinned(self: Arc<Self>) -> Arc<Self> {
        let skip = self.levels.partition_point(|row| row.len() > 4096);
        if skip == 0 {
            return self;
        }
        Arc::new(Self {
            frames: self.frames,
            skipped: self.skipped + skip,
            levels: self.levels[skip..].to_vec(),
        })
    }

    /// Largest blocks no wider than a pixel, or the finest level when zoomed in.
    pub fn level_for(&self, frames_per_pixel: usize) -> usize {
        let blocks = frames_per_pixel / BLOCK;
        (blocks.max(1).ilog(4) as usize)
            .saturating_sub(self.skipped)
            .min(self.levels.len().saturating_sub(1))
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
        while !samples.is_empty() {
            let count = samples.len().min((BLOCK - self.frames % BLOCK) * channels);
            let peak = Peak::measure(&samples[..count], channels);
            self.add(peak, count / channels);
            samples = &samples[count..];
        }
        Ok(())
    }

    fn add(&mut self, mut peak: Peak, count: usize) {
        let mut index = self.frames / BLOCK;
        self.frames += count;
        let mut level = 0;
        loop {
            if level == self.levels.len() {
                // A new root must include the previous root's first block.
                let mut root = Vec::new();
                if level > 0 {
                    root.push(self.levels[level - 1][0]);
                }
                self.levels.push(root);
            }
            let row = &mut self.levels[level];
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

    /// Union of blocks touching the half-open frame range. Returns silence for
    /// empty ranges, missing levels and columns outside the recording.
    pub fn range(&self, level: usize, frames: Range<usize>) -> (f32, f32) {
        let Some(row) = self.levels.get(level) else {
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

    /// Save only the finest level. All coarser levels can be derived exactly.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(12 + self.frames.div_ceil(BLOCK) * 4);
        bytes.extend_from_slice(b"MPK1");
        bytes.extend_from_slice(&(self.frames as u64).to_le_bytes());
        if let Some(base) = self.levels.first() {
            for peak in base {
                bytes.extend_from_slice(&peak.0.to_le_bytes());
                bytes.extend_from_slice(&peak.1.to_le_bytes());
            }
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MediaError> {
        let data = bytes.strip_prefix(b"MPK1").ok_or(INVALID)?;
        let (length, data) = data.split_first_chunk::<8>().ok_or(INVALID)?;
        let frames = usize::try_from(u64::from_le_bytes(*length)).map_err(|_| INVALID)?;
        if data.len() != frames.div_ceil(BLOCK) * 4 {
            return Err(INVALID);
        }
        let mut peaks = Self::new();
        for &[a, b, c, d] in data.as_chunks::<4>().0 {
            let peak = Peak(i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d]));
            if peak.0 > peak.1 || peak.0 == i16::MIN {
                return Err(INVALID);
            }
            peaks.add(peak, (frames - peaks.frames).min(BLOCK));
        }
        Ok(peaks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_and_restored_levels_cover_the_same_blocks() {
        let mut samples = vec![0.0; 2 * (256 * 65 + 7)];
        for (i, frame) in samples.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let x = ((i / 256) % 13 + 1) as f32 / 16.0;
            frame[0] = x;
            frame[1] = -0.5 * x;
        }
        samples[511] = -1.5;
        samples[512] = 1.25;
        let mut peaks = Peaks::new();
        assert_eq!(Peaks::from_bytes(&peaks.to_bytes()).unwrap(), peaks);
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
        let bytes = peaks.to_bytes();
        assert_eq!(bytes.len(), 12 + 66 * 4);
        let mut restored = Peaks::from_bytes(&bytes).unwrap();
        assert_eq!(restored, peaks);
        restored.append(&[-0.7, 0.8]).unwrap();
        samples.extend_from_slice(&[-0.7, 0.8]);
        let mut whole = Peaks::new();
        whole.append(&samples).unwrap();
        assert_eq!(restored, whole);
    }

    #[test]
    fn thinning_keeps_the_extremes_and_the_last_partial_block() {
        let mut full = Peaks::new();
        for i in 0..16_385 {
            let x = (i % 31) as f32 / 32.;
            full.add(Peak::measure(&[-x, x], 2), BLOCK);
        }
        full.append(&[-1., 1.]).unwrap();
        let full = Arc::new(full);
        let thin = full.clone().thinned();
        assert_eq!(thin.frames(), full.frames());
        assert!(thin.levels[0].len() <= 4096);
        assert_eq!(thin.levels() + 2, full.levels());
        assert_eq!(thin.level_for(1), 0);
        for level in 0..thin.levels() {
            let width = BLOCK << (2 * (level + 2));
            assert_eq!(thin.level_for(width), level);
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
    fn rejects_bad_lengths_magic_and_extrema() {
        let mut peaks = Peaks::new();
        peaks.append(&[-1., 1.]).unwrap();
        let bytes = peaks.to_bytes();
        for n in 0..bytes.len() {
            assert!(Peaks::from_bytes(&bytes[..n]).is_err());
        }
        let mut invalid = bytes.clone();
        invalid[0] = 0;
        assert!(Peaks::from_bytes(&invalid).is_err());
        invalid = bytes.clone();
        invalid[4..12].fill(255);
        assert!(Peaks::from_bytes(&invalid).is_err());
        invalid = bytes;
        invalid[12..].copy_from_slice(&[1, 0, 0, 0]);
        assert!(Peaks::from_bytes(&invalid).is_err());
        invalid.push(0);
        assert!(Peaks::from_bytes(&invalid).is_err());
    }
}
