//! Playing the audio clips of a track.
//!
//! What a clip sounds like at some frame depends only on the plan and on where
//! playback started. Nothing is remembered from block to block, so a new plan
//! changes nothing about the clips that are the same in it.

use moss_model::Ticks;

use crate::mixer::ramp;
use crate::plan::PlanClip;

/// Tolerance for comparing times, in frames. Positions are rounded numbers;
/// without this, something that is due exactly on a frame could come one early.
pub(crate) const FRAME_EPSILON: f64 = 1e-3;

/// How long the edge of a cut takes. Longer would soften an attack.
const CUT_SECONDS: f64 = 0.002;
/// How long the old sound fades when playback stops or jumps.
const JUMP_SECONDS: f64 = 0.005;

/// Playback without a jump: where it started, and how fast it runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stretch {
    /// The tick of the first frame. Can be a fraction of a frame early after a
    /// loop, see [`Renderer`](crate::renderer::Renderer).
    pub origin: f64,
    pub ticks_per_frame: f64,
}

impl Stretch {
    pub fn tick_at(&self, frame: u64) -> f64 {
        self.origin + frame as f64 * self.ticks_per_frame
    }

    /// The frame during which `tick` is due, counted from the start.
    pub fn frame_of(&self, tick: f64) -> i64 {
        ((tick - self.origin) / self.ticks_per_frame + FRAME_EPSILON).floor() as i64
    }
}

/// The lengths of the short fades, in frames.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fades {
    pub cut: i64,
    pub jump: i64,
}

impl Fades {
    pub fn new(sample_rate: f64) -> Self {
        Self {
            cut: (CUT_SECONDS * sample_rate) as i64,
            jump: (JUMP_SECONDS * sample_rate) as i64,
        }
    }
}

/// A clip on the frames of a stretch.
struct Placed<'a> {
    clip: &'a PlanClip,
    fades: Fades,
    start: i64,
    end: i64,
    /// Where the sound has faded out or run out: `end`, or a moment later if a
    /// longer sound is cut there.
    silent_from: i64,
}

impl<'a> Placed<'a> {
    fn new(clip: &'a PlanClip, stretch: &Stretch, fades: Fades) -> Self {
        let start = stretch.frame_of(clip.start as f64);
        let end = stretch.frame_of(clip.end as f64);
        let length = (clip.samples.len() / 2) as u64;
        let runs_out = start.saturating_add(length.saturating_sub(clip.first_frame) as i64);
        let silent_from = if end <= start {
            start
        } else if clip.fade_out == 0 {
            runs_out.min(end.saturating_add(fades.cut))
        } else {
            runs_out.min(end)
        };
        Self {
            clip,
            fades,
            start,
            end,
            silent_from,
        }
    }

    /// The first frame at which nothing fades in any more.
    fn faded_in(&self) -> i64 {
        let from = self.start + i64::from(self.clip.fade_in);
        if self.start < 0 {
            from.max(self.fades.jump)
        } else if self.is_cut_at_start() {
            from.max(self.start + self.fades.cut)
        } else {
            from
        }
    }

    /// The first frame of a fade at the end.
    fn fades_out_from(&self) -> i64 {
        self.end - i64::from(self.clip.fade_out)
    }

    fn is_cut_at_start(&self) -> bool {
        self.clip.first_frame > 0 && self.clip.fade_in == 0
    }

    fn fade_at(&self, frame: i64) -> f32 {
        let mut gain = 1.0;
        if self.start < 0 {
            // Playback started in the middle of the clip.
            gain *= ramp(frame, self.fades.jump);
        } else if self.is_cut_at_start() {
            gain *= ramp(frame - self.start, self.fades.cut);
        }
        if frame < self.start + i64::from(self.clip.fade_in) {
            gain *= (frame - self.start) as f32 / self.clip.fade_in as f32;
        }
        if frame >= self.end {
            gain *= 1.0 - ramp(frame - self.end, self.fades.cut);
        } else if frame > self.fades_out_from() {
            gain *= (self.end - frame) as f32 / self.clip.fade_out as f32;
        }
        gain
    }

    /// Adds the frames `from..until`, all of them within the clip, to two
    /// channels that begin with `from`.
    fn add(&self, from: i64, until: i64, left: &mut [f32], right: &mut [f32]) {
        let steady = self.faded_in().clamp(from, until);
        let fading = self.fades_out_from().clamp(steady, until);
        for (range, is_steady) in [
            (from..steady, false),
            (steady..fading, true),
            (fading..until, false),
        ] {
            let place = |frame: i64| (frame - from) as usize;
            let source = |frame: i64| {
                let frame = (frame - self.start) as usize + self.clip.first_frame as usize;
                frame * 2
            };
            let left = &mut left[place(range.start)..place(range.end)];
            let right = &mut right[place(range.start)..place(range.end)];
            let samples = &self.clip.samples[source(range.start)..source(range.end)];
            let frames = left.iter_mut().zip(right).zip(samples.as_chunks().0);
            if is_steady {
                for ((l, r), [sample_l, sample_r]) in frames {
                    *l += sample_l * self.clip.gain;
                    *r += sample_r * self.clip.gain;
                }
            } else {
                for (((l, r), [sample_l, sample_r]), frame) in frames.zip(range) {
                    let gain = self.clip.gain * self.fade_at(frame);
                    *l += sample_l * gain;
                    *r += sample_r * gain;
                }
            }
        }
    }
}

/// Leaves out the first clips, as long as they are over before frame `from`. None of
/// them is longer than `longest`.
pub(crate) fn skip_past<'a>(
    clips: &'a [PlanClip],
    longest: Ticks,
    stretch: &Stretch,
    from: u64,
    fades: Fades,
) -> &'a [PlanClip] {
    // With the fade after a cut, and a frame for rounding.
    let margin = (fades.cut + 1) as f64 * stretch.ticks_per_frame;
    let earliest = stretch.tick_at(from) - margin - longest as f64;
    let past = clips.partition_point(|clip| (clip.start as f64) < earliest);
    &clips[past..]
}

/// Adds what `clips` sound like from frame `from` of `stretch` on.
pub(crate) fn add_clips(
    clips: &[PlanClip],
    stretch: &Stretch,
    from: u64,
    fades: Fades,
    left: &mut [f32],
    right: &mut [f32],
) {
    add_started_clips(clips, stretch, i64::MAX, from, fades, left, right);
}

/// Like [`add_clips`], but without the clips that start at frame `before` or later.
pub(crate) fn add_started_clips(
    clips: &[PlanClip],
    stretch: &Stretch,
    before: i64,
    from: u64,
    fades: Fades,
    left: &mut [f32],
    right: &mut [f32],
) {
    let from = from as i64;
    let until = from + left.len() as i64;
    for clip in clips {
        let clip = Placed::new(clip, stretch, fades);
        if clip.start >= until.min(before) {
            break;
        }
        let (first, last) = (clip.start.max(from), clip.silent_from.min(until));
        if first < last {
            let channels = (first - from) as usize..(last - from) as usize;
            clip.add(
                first,
                last,
                &mut left[channels.clone()],
                &mut right[channels],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    const FADES: Fades = Fades { cut: 10, jump: 20 };
    /// One tick for each frame.
    const STRETCH: Stretch = Stretch {
        origin: 0.0,
        ticks_per_frame: 1.0,
    };

    /// `first_frame` sounds at `start`. The sound is 1.0 on the left and -1.0 on
    /// the right, and 1000 frames long.
    fn clip(start: i64, end: i64, first_frame: u64) -> PlanClip {
        let samples: Arc<[f32]> = [1.0, -1.0].repeat(1_000).into();
        PlanClip {
            start,
            end,
            samples,
            first_frame,
            gain: 1.0,
            fade_in: 0,
            fade_out: 0,
        }
    }

    fn play(clips: &[PlanClip], stretch: &Stretch, frames: usize, block: usize) -> Vec<f32> {
        let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
        for (i, (l, r)) in (left.chunks_mut(block).zip(right.chunks_mut(block))).enumerate() {
            add_clips(clips, stretch, (i * block) as u64, FADES, l, r);
        }
        assert!(left.iter().zip(&right).all(|(l, r)| *l == -r));
        left
    }

    #[test]
    fn a_whole_sound_plays_from_its_first_to_its_last_sample_without_fades() {
        for block in [1, 7, 512, 2_000] {
            let out = play(&[clip(100, 5_000, 0)], &STRETCH, 2_000, block);
            assert!(out[..100].iter().all(|s| *s == 0.0));
            assert!(out[100..1_100].iter().all(|s| *s == 1.0));
            assert!(out[1_100..].iter().all(|s| *s == 0.0));
        }
    }

    #[test]
    fn the_edges_of_a_cut_are_steep_but_not_a_step() {
        let out = play(&[clip(100, 300, 50)], &STRETCH, 400, 64);
        assert!(out[..400].windows(2).all(|w| (w[0] - w[1]).abs() < 0.1));
        assert_eq!(
            (out[99], out[110], out[299], out[310]),
            (0.0, 1.0, 1.0, 0.0)
        );
        // Beyond the end, not before it.
        assert!(out[305] > 0.4);
    }

    #[test]
    fn two_halves_of_a_split_clip_sound_like_the_whole() {
        let mut halves = [clip(100, 350, 0), clip(350, 1_100, 250)];
        let out = play(&halves, &STRETCH, 1_200, 100);
        assert!(out[100..1_100].iter().all(|s| (s - 1.0).abs() < 1e-6));
        // Unless one is missing.
        halves[1].start = 400;
        assert_eq!(play(&halves, &STRETCH, 1_200, 100)[380], 0.0);
    }

    #[test]
    fn fades_are_straight_lines_within_the_clip() {
        let mut clip = clip(100, 300, 50);
        (clip.fade_in, clip.fade_out, clip.gain) = (100, 50, 0.5);
        let out = play(&[clip], &STRETCH, 400, 37);
        let close = |frame: usize, value: f32| (out[frame] - value).abs() < 1e-6;
        assert!(
            close(100, 0.0) && close(150, 0.25) && close(200, 0.5),
            "{out:?}"
        );
        assert!(
            close(250, 0.5) && close(275, 0.25) && close(300, 0.0),
            "{out:?}"
        );
    }

    #[test]
    fn starting_in_the_middle_fades_in_and_keeps_the_place() {
        let stretch = Stretch {
            origin: 150.0,
            ticks_per_frame: 1.0,
        };
        let out = play(&[clip(100, 5_000, 0)], &stretch, 1_000, 64);
        assert!(out[0] < 0.1 && out[20..950].iter().all(|s| *s == 1.0));
        assert_eq!(out[950], 0.0);
        // But what starts exactly there keeps its attack.
        assert_eq!(play(&[clip(150, 5_000, 0)], &stretch, 10, 64)[0], 1.0);
    }

    #[test]
    fn strange_numbers_are_silent_or_cut() {
        let mut strange = clip(i64::MIN, i64::MAX, u64::MAX);
        assert_eq!(play(&[strange.clone()], &STRETCH, 10, 10), [0.0; 10]);
        (strange.start, strange.first_frame) = (5, 999);
        (strange.fade_in, strange.fade_out) = (u32::MAX, u32::MAX);
        play(&[strange.clone()], &STRETCH, 10, 10);
        (strange.start, strange.end) = (9, 3);
        assert_eq!(play(&[strange], &STRETCH, 20, 10), [0.0; 20]);
    }
}
