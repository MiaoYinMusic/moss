//! File frames for each device pixel. A recording's beat zero can be before
//! or after its first frame, and the cache may be at a different sample rate.

use std::ops::Range;

use moss_media::Peaks;
use moss_model::{
    Clip, FileHash, Recording, SAMPLE_RATE, TICKS_PER_QUARTER, Ticks, demo::SplitMix64,
};

#[derive(Clone, Copy)]
pub struct Waveform<'a> {
    peaks: &'a Peaks,
    level: usize,
    offset: f64,
    scale: f64,
    width: f64,
}

impl<'a> Waveform<'a> {
    pub fn recording(peaks: &'a Peaks, r: &Recording, c: &Clip, ticks_per_column: f64) -> Self {
        let rate = peaks.frames() as f64 / r.frames.max(1) as f64;
        let step = r.bpm.samples_per_tick(SAMPLE_RATE);
        let offset = (r.beat_zero as f64 + c.source_start as f64 * step) * rate;
        let scale = (c.source_end - c.source_start) as f64 * step * rate / c.length as f64;
        Self::new(peaks, offset, scale, ticks_per_column)
    }

    /// The part of a growing file that lies under a region of this length.
    pub fn preview(
        peaks: &'a Peaks,
        frames: Range<u64>,
        length: Ticks,
        ticks_per_column: f64,
    ) -> Self {
        let scale = (frames.end - frames.start) as f64 / length.max(1) as f64;
        Self::new(peaks, frames.start as f64, scale, ticks_per_column)
    }

    fn new(peaks: &'a Peaks, offset: f64, scale: f64, ticks_per_column: f64) -> Self {
        let width = ticks_per_column * scale;
        Self {
            peaks,
            level: peaks.level_for(width as usize),
            offset,
            scale,
            width,
        }
    }

    pub fn column(&self, tick: f64) -> (f32, f32) {
        let from = self.offset + tick * self.scale;
        self.peaks.range(
            self.level,
            from as usize..(from + self.width).ceil() as usize,
        )
    }
}

/// A short, low-rate recording for demo projects only.
pub fn synthetic(file: FileHash, length: Ticks) -> Peaks {
    let mut rng = SplitMix64(u64::from_le_bytes(
        file.0.first_chunk().copied().unwrap_or_default(),
    ));
    let mut unit = || rng.next() as f32 / u64::MAX as f32;
    let hit_every = [0.5, 1., 2.][(unit() * 2.99) as usize];
    let decay = 2. + unit() * 6.;
    let body = 0.1 + unit() * 0.35;
    let wobble = 1. + unit() * 3.;
    let mut peaks = Peaks::new();
    let mut samples = [0.; 512];
    for i in 0..(length * 64 / TICKS_PER_QUARTER).max(1) {
        let beat = i as f32 / 64.;
        let hit = (-decay * (beat % hit_every) / hit_every).exp();
        let level = (body + (1. - body) * hit) * (0.75 + 0.25 * (beat * wobble).sin());
        samples[0] = -level * (0.5 + 0.5 * unit());
        samples[1] = level * (0.5 + 0.5 * unit());
        peaks
            .append(&samples)
            .expect("a block of finite stereo samples");
    }
    peaks
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_trim_reads_the_window_at_the_native_file_rate() {
        let project = moss_model::demo::project(2, 7);
        let mut c = project.clips().nth(1).unwrap().clone();
        let mut r = *project.recording(c.source).unwrap();
        let mut peaks = Peaks::new();
        for value in [0.0, 0.25, 0.5, 1.] {
            peaks.append(&[value; 512]).unwrap();
        }
        r.frames = 2048;
        r.beat_zero = 512;
        c.source_start = 328;
        c.source_end = 983;
        c.length = 1310;
        let wave = Waveform::recording(&peaks, &r, &c, 10.);
        assert!((wave.column(0.).1 - 0.5).abs() < 0.001);
        assert_eq!(wave.column(800.).1, 1.);
    }
}
