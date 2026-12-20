//! File frames for each device pixel. A recording's beat zero can be before
//! or after its first frame, and the cache may be at a different sample rate.

use std::ops::Range;

use moss_media_files::Peaks;
use moss_project_model::{
    Clip, FileHash, FlexMap, Recording, TICKS_PER_QUARTER, TempoMap, Ticks, demo::SplitMix64,
};

#[derive(Clone, Copy)]
pub enum Waveform<'a> {
    Even {
        peaks: &'a Peaks,
        level: usize,
        ticks_per_column: f64,
        offset: f64,
        scale: f64,
    },
    Preview {
        peaks: &'a Peaks,
        tempo: &'a TempoMap,
        start: Ticks,
        offset: f64,
        rate: f64,
    },
    Flex {
        peaks: &'a Peaks,
        recording: &'a Recording,
        clip: &'a Clip,
        map: Option<&'a FlexMap>,
        pass: Ticks,
        rate: f64,
    },
}

impl<'a> Waveform<'a> {
    pub fn recording(
        peaks: &'a Peaks,
        r: &'a Recording,
        c: &'a Clip,
        flex: Option<&'a FlexMap>,
        ticks_per_column: f64,
    ) -> Self {
        let rate = peaks.frames() as f64 / r.frames.max(1) as f64;
        if flex.is_some_and(|map| !map.is_empty())
            || c.reversed
            || c.variable_time()
            || r.tempo.constant().is_none()
        {
            return Self::Flex {
                peaks,
                recording: r,
                clip: c,
                map: flex,
                pass: c.start,
                rate,
            };
        }
        let frames = r.tempo.frames_between(c.source_start, c.source_end);
        let offset = r.frame_of(c.source_start) * rate;
        let scale = frames * rate / c.length as f64;
        Self::new(peaks, offset, scale, ticks_per_column)
    }

    pub fn at_pass(mut self, start: Ticks) -> Self {
        if let Self::Flex { pass, .. } = &mut self {
            *pass = start;
        }
        self
    }

    /// The part of a growing file that lies under a region of this length.
    pub fn preview(
        peaks: &'a Peaks,
        frames: Range<u64>,
        time: Range<Ticks>,
        tempo: &'a TempoMap,
        ticks_per_column: f64,
    ) -> Self {
        let length = (time.end - time.start).max(1);
        let count = (frames.end - frames.start) as f64;
        if tempo.steady(time.start, time.end).is_none() {
            return Self::Preview {
                peaks,
                tempo,
                start: time.start,
                offset: frames.start as f64,
                rate: count / tempo.frames_between(time.start, time.end),
            };
        }
        let scale = count / length as f64;
        Self::new(peaks, frames.start as f64, scale, ticks_per_column)
    }

    fn new(peaks: &'a Peaks, offset: f64, scale: f64, ticks_per_column: f64) -> Self {
        let width = ticks_per_column * scale;
        Self::Even {
            peaks,
            level: peaks.level_for(width as usize),
            ticks_per_column,
            offset,
            scale,
        }
    }

    /// The column's edges in ticks from the start of this pass.
    pub fn column(self, ticks: Range<f64>) -> (f32, f32) {
        match self {
            Self::Even {
                peaks,
                level,
                ticks_per_column,
                offset,
                scale,
            } => {
                let from = offset + ticks.start * scale;
                let to = offset + ticks.end * scale;
                let level = if ticks.end < ticks.start + ticks_per_column {
                    peaks.level_for((to - from) as usize)
                } else {
                    level
                };
                peaks.range(level, from as usize..to.ceil() as usize)
            }
            Self::Preview {
                peaks,
                tempo,
                start,
                offset,
                rate,
            } => {
                let origin = tempo.frames_at(start as f64);
                let frame = |t| offset + (tempo.frames_at(start as f64 + t) - origin) * rate;
                let (from, to) = (frame(ticks.start), frame(ticks.end));
                peaks.range(
                    peaks.level_for((to - from) as usize),
                    from as usize..to.ceil() as usize,
                )
            }
            Self::Flex {
                peaks,
                recording,
                clip,
                map,
                pass,
                rate,
            } => {
                // A column can straddle a marker. Look up both edges in recording
                // frames before converting to the sample rate of the peak cache.
                let frame = |tick| {
                    let heard = clip.frame_in_pass(recording, pass, pass as f64 + tick);
                    let end = recording.frame_of(clip.source_end);
                    let heard = heard.min(end);
                    map.map_or(heard, |map| map.frame_at(heard)) * rate
                };
                let from = frame(ticks.start);
                let to = frame(ticks.end.min(clip.length as f64));
                let (from, to) = if clip.reversed {
                    (to, from)
                } else {
                    (from, to)
                };
                if to <= from {
                    return (0., 0.);
                }
                let level = peaks.level_for((to - from) as usize);
                peaks.range(level, from as usize..to.ceil() as usize)
            }
        }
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
    use moss_project_model::{Bpm, FlexPoint, NewRecording, TrackId, demo};

    #[test]
    fn a_full_column_keeps_its_level_at_a_fractional_offset() {
        let mut peaks = Peaks::new();
        peaks.append(&[1.; 512]).unwrap();
        peaks.append(&[0.; 3584]).unwrap();
        let wave = Waveform::new(&peaks, 256.1, 1., 1024.);
        assert_eq!(wave.column(0.0..1024.), peaks.range(1, 256..1281));
    }

    #[test]
    fn a_partial_column_stops_at_the_section_edge() {
        let mut peaks = Peaks::new();
        peaks.append(&[0.25; 512]).unwrap();
        peaks.append(&[1.; 512]).unwrap();
        for width in [512., 1024.] {
            let wave = Waveform::new(&peaks, 0., 1., width);
            assert_eq!(wave.column(128.0..256.), peaks.range(0, 128..256));
        }
    }

    #[test]
    fn a_recording_preview_uses_the_elapsed_time_of_each_beat() {
        let q = TICKS_PER_QUARTER;
        let tempo = TempoMap::new(Bpm::default(), [(2 * q, Bpm::new(60.).unwrap(), None)]);
        let mut peaks = Peaks::new();
        for n in 0..4 {
            peaks.append(&[n as f32 / 4.; 512]).unwrap();
        }
        // The first beat lasts one block, the next one lasts two.
        let wave = Waveform::preview(&peaks, 256..1024, q..3 * q, &tempo, 1.);
        assert_eq!(wave.column(0.0..q as f64), peaks.range(0, 256..512));
        assert_eq!(
            wave.column(q as f64..1.5 * q as f64),
            peaks.range(0, 512..768)
        );
    }

    #[test]
    fn flex_maps_both_column_edges_before_resampling() {
        let mut editor = demo::editor(0, 7);
        let recording = NewRecording {
            file: FileHash([1; 32]),
            frames: 16 * 512,
            beat_zero: 256,
            bpm: Bpm::new(187.5), // One frame per tick.
            follow_tempo: true,
        };
        // Start 256 ticks after beat zero, in block 1.
        let id = editor
            .add_recording(TrackId::from_raw(2), recording, 768, 1024, "Drums")
            .unwrap();
        // A block of 256 cached frames is 512 recording frames. Move the hit
        // in block 6 to block 4, with blocks 2 and 8 held in place.
        let point = |frame: i64, heard: i64| FlexPoint::new(frame * 512, heard * 512);
        let points = [point(2, 2), point(6, 4), point(8, 8)];
        editor.flex(id, &points, "Move Hit").unwrap();
        let project = editor.project();
        let clip = project.clip(id).unwrap();
        let map = project.flex(clip.source);
        let recording = project.recording(clip.source).unwrap();
        let mut peaks = Peaks::new();
        for i in 0..16 {
            peaks.append(&[i as f32 / 16.; 512]).unwrap();
        }
        let wave = |flex| Waveform::recording(&peaks, recording, clip, flex, 512.);
        let column = |i: f64| i * 512.0..(i + 1.) * 512.0;
        let blocks = |first: usize, end: usize| peaks.range(0, first * 256..end * 256);
        let flexed = wave(Some(&map));
        assert_eq!(flexed.column(column(0.)), blocks(1, 2));
        assert_eq!(flexed.column(column(1.)), blocks(2, 4));
        assert_eq!(flexed.column(column(2.)), blocks(4, 6));
        assert_eq!(flexed.column(column(2.5)), blocks(5, 7));
        assert_eq!(flexed.column(column(3.)), blocks(6, 7));
        assert_eq!(flexed.column(column(4.)), blocks(6, 7));
        assert_eq!(flexed.column(column(7.)), blocks(8, 9));

        // Here a four-block column shows only two. A coarser level would
        // include the peaks from blocks 4 and 5 as well.
        let wide = Waveform::recording(&peaks, recording, clip, Some(&map), 2048.);
        assert_eq!(wide.column(1536.0..3584.), blocks(6, 8));

        let empty = FlexMap::default();
        for plain in [wave(None), wave(Some(&empty))] {
            for i in 0..10 {
                assert_eq!(plain.column(column(i as f64)), blocks(i + 1, i + 2));
            }
        }
    }

    #[test]
    fn a_trim_reads_the_window_at_the_native_file_rate() {
        let project = moss_project_model::demo::project(2, 7);
        let mut c = project.clips().nth(1).unwrap().clone();
        let mut r = project.recording(c.source).unwrap().clone();
        let mut peaks = Peaks::new();
        for value in [0.0, 0.25, 0.5, 1.] {
            peaks.append(&[value; 512]).unwrap();
        }
        r.frames = 2048;
        r.beat_zero = 512;
        c.source_start = 328;
        c.source_end = 983;
        c.length = 1310;
        let wave = Waveform::recording(&peaks, &r, &c, None, 10.);
        assert!((wave.column(0.0..10.).1 - 0.5).abs() < 0.001);
        assert_eq!(wave.column(800.0..810.).1, 1.);
    }
}
