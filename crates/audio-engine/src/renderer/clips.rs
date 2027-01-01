//! Playing the audio clips of a track.
//!
//! What a clip sounds like at some frame depends only on the plan and on where
//! playback started. Nothing is remembered from block to block, so a new plan
//! changes nothing about the clips that are the same in it.

use moss_project_model::{SAMPLE_RATE, TempoMap, Ticks};

use crate::engine::playback_plan::{Fade, PlanClip, cross_margin};
use crate::renderer::mixer::ramp;

/// Tolerance for comparing times, in frames. Positions are rounded numbers;
/// without this, something that is due exactly on a frame could come one early.
pub const FRAME_EPSILON: f64 = 1e-3;

/// How long the edge of a cut takes. Longer would soften an attack.
const CUT_SECONDS: f64 = 0.002;
/// How long one take becomes the next. They are different sounds at the same pitch,
/// where a cut would be heard.
const SEAM_SECONDS: f64 = 0.01;
/// How long the old sound fades when playback stops or jumps.
const JUMP_SECONDS: f64 = 0.005;

/// Playback without a jump: where it started, and how fast it runs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stretch {
    /// The tick of the first frame. Can be a fraction of a frame early after a
    /// loop, see [`Renderer`](crate::renderer::Renderer).
    pub origin: f64,
    pub tempo: TempoMap,
    pub rate: f64,
}

impl Stretch {
    pub fn tick_at(&self, frame: u64) -> f64 {
        self.at(frame as f64)
    }

    pub fn at(&self, frame: f64) -> f64 {
        match self.tempo.constant() {
            Some(bpm) => self.origin + frame * bpm.samples_per_tick(self.rate).recip(),
            None => self
                .tempo
                .tick_at(self.tempo.frames_at(self.origin) + frame * SAMPLE_RATE / self.rate),
        }
    }

    pub fn per_frame(&self, tick: f64) -> f64 {
        self.tempo.bpm_at(tick).samples_per_tick(self.rate).recip()
    }

    pub fn frames(&self, tick: f64) -> f64 {
        match self.tempo.constant() {
            Some(bpm) => (tick - self.origin) / bpm.samples_per_tick(self.rate).recip(),
            None => {
                (self.tempo.frames_at(tick) - self.tempo.frames_at(self.origin)) * self.rate
                    / SAMPLE_RATE
            }
        }
    }

    /// The frame during which `tick` is due, counted from the start.
    pub fn frame_of(&self, tick: f64) -> i64 {
        (self.frames(tick) + FRAME_EPSILON).floor() as i64
    }
}

/// The lengths of the short fades, in frames.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fades {
    pub cut: i64,
    pub seam: i64,
    pub jump: i64,
    pub margin: i64,
    /// A cut on the first frame keeps its full level.
    pub open_start: bool,
}

impl Fades {
    pub fn new(sample_rate: f64) -> Self {
        Self {
            cut: (CUT_SECONDS * sample_rate) as i64,
            seam: (SEAM_SECONDS * sample_rate) as i64,
            margin: 0,
            jump: (JUMP_SECONDS * sample_rate) as i64,
            open_start: false,
        }
    }

    /// For an edge that is no silence.
    fn at(self, edge: Fade) -> i64 {
        if edge.is_seam { self.seam } else { self.cut }
    }
}

fn crossing(into: i64, frames: i64, fade: Fade, incoming: bool) -> f32 {
    let x = if frames == 0 {
        1.
    } else {
        into as f32 / frames as f32
    };
    fade.cross.gain(x, fade.curve, incoming)
}

/// A clip on the frames of a stretch.
struct Placed<'a> {
    clip: &'a PlanClip,
    length: u64,
    fades: Fades,
    mix_in: i64,
    mix_out: i64,
    start: i64,
    end: i64,
    /// Where the sound has faded out or run out: `end`, or a moment later if a
    /// longer sound is cut there.
    silent_from: i64,
    audible_from: i64,
}

impl<'a> Placed<'a> {
    fn new(clip: &'a PlanClip, length: u64, stretch: &Stretch, fades: Fades) -> Self {
        let start = stretch.frame_of(clip.start as f64);
        let end = stretch.frame_of(clip.end as f64);
        let first = clip.first_frame.min(length);
        let (head, tail) = if clip.reversed {
            (length - first, first)
        } else {
            (first, length - first)
        };
        let pre = if clip.fade_in.crosses_here() {
            i64::from((clip.fade_in.frames / 2).saturating_sub(clip.fade_in.hidden))
        } else {
            0
        };
        let audible_from = start.saturating_sub(pre.min(head as i64));
        let runs_out = start.saturating_add(tail as i64);
        let silent_from = if end <= start {
            start
        } else if clip.fade_out.crosses_here() {
            let half = i64::from(clip.fade_out.frames.div_ceil(2));
            let heard = half - i64::from(clip.fade_out.hidden) + fades.cut;
            runs_out.min(end.saturating_add(heard.clamp(0, half)))
        } else if clip.fade_out.is_cut() {
            runs_out.min(end.saturating_add(fades.at(clip.fade_out)))
        } else {
            runs_out.min(end)
        };
        Self {
            clip,
            length,
            fades,
            mix_in: if fades.open_start && start == 0 && !clip.fade_in.is_seam {
                0
            } else {
                fades.at(clip.fade_in)
            },
            mix_out: fades.at(clip.fade_out),
            start,
            end,
            silent_from,
            audible_from,
        }
    }

    /// The first frame at which nothing fades in any more.
    fn faded_in(&self) -> i64 {
        let mut from = self.fades_in_until();
        if let Some(begins) = self.crossing_begins() {
            from = from.max(begins + self.fades.cut);
        }
        if self.audible_from < 0 {
            from.max(self.fades.jump)
        } else if self.is_cut_at_start() {
            from.max(self.start + self.mix_in)
        } else {
            from
        }
    }

    /// The last frame of the line at the start.
    fn fades_in_until(&self) -> i64 {
        let fade = self.clip.fade_in;
        self.start
            .saturating_add(i64::from(fade.frames))
            .saturating_sub(i64::from(fade.beyond))
    }

    /// The first frame of the line at the end.
    fn fades_out_from(&self) -> i64 {
        self.silence()
            .saturating_sub(i64::from(self.clip.fade_out.frames))
    }

    /// Where the line at the end comes down to nothing.
    fn silence(&self) -> i64 {
        self.end
            .saturating_add(i64::from(self.clip.fade_out.beyond))
    }

    /// Where a crossing is cut off that would begin earlier.
    fn crossing_begins(&self) -> Option<i64> {
        let fade = self.clip.fade_in;
        let heard = i64::from(fade.frames / 2) - i64::from(fade.hidden);
        (fade.hidden > 0).then(|| self.start - heard)
    }

    fn is_cut_at_start(&self) -> bool {
        let cut = if self.clip.reversed {
            self.clip.first_frame < self.length
        } else {
            self.clip.first_frame > 0
        };
        self.clip.fade_in.is_seam
            || (cut && self.clip.fade_in.is_cut() && !self.clip.fade_in.crosses_here())
    }

    fn fade_at(&self, frame: i64) -> f32 {
        let mut gain = 1.0;
        let (fade_in, fade_out) = (self.clip.fade_in, self.clip.fade_out);
        if self.audible_from < 0 {
            // Playback started in the middle of the clip.
            gain *= ramp(frame, self.fades.jump);
        } else if self.is_cut_at_start() {
            gain *= crossing(
                frame - self.start + 1,
                self.mix_in + 1,
                Fade::default(),
                true,
            );
        }
        if let Some(begins) = self.crossing_begins() {
            let into = frame - begins + 1;
            gain *= crossing(into, self.fades.cut + 1, Fade::default(), true);
        }
        if fade_out.hidden > 0 {
            let half = i64::from(fade_out.frames.div_ceil(2));
            let over = frame - (self.end + half - i64::from(fade_out.hidden)) + 1;
            gain *= crossing(over.max(0), self.fades.cut + 1, Fade::default(), false);
        }
        if frame < self.fades_in_until() && fade_in.frames > 0 {
            let into = frame - self.start + i64::from(fade_in.beyond);
            gain *= crossing(into, i64::from(fade_in.frames), fade_in, true);
        }
        if frame >= self.end && !fade_out.crosses_here() {
            gain *= crossing(
                frame - self.end + 1,
                self.mix_out + 1,
                Fade::default(),
                false,
            );
        }
        if frame > self.fades_out_from() && fade_out.frames > 0 {
            let left = (self.silence() - frame).max(0);
            gain *= if fade_out.crossing() {
                crossing(
                    i64::from(fade_out.frames) - left,
                    i64::from(fade_out.frames),
                    fade_out,
                    false,
                )
            } else {
                crossing(left, i64::from(fade_out.frames), fade_out, true)
            };
        }
        gain
    }

    fn gain_ranges(&self, from: i64, until: i64) -> [(std::ops::Range<i64>, bool); 3] {
        let steady = self.faded_in().clamp(from, until);
        let fading = self.fades_out_from().min(self.end).clamp(steady, until);
        [
            (from..steady, false),
            (steady..fading, true),
            (fading..until, false),
        ]
    }

    /// Adds the frames `from..until`, all of them within the clip, to two
    /// channels that begin with `from`.
    fn add(&self, from: i64, until: i64, left: &mut [f32], right: &mut [f32]) {
        for (range, is_steady) in self.gain_ranges(from, until) {
            let place = |frame: i64| (frame - from) as usize;
            let source = |frame: i64| {
                let delta = frame - self.start;
                let first = self.clip.first_frame.min(self.length) as i64;
                (if self.clip.reversed {
                    first - delta
                } else {
                    first + delta
                }) as usize
                    * 2
            };
            let left = &mut left[place(range.start)..place(range.end)];
            let right = &mut right[place(range.start)..place(range.end)];
            if self.clip.reversed {
                let samples = &self.clip.samples[source(range.end)..source(range.start)];
                let frames = left
                    .iter_mut()
                    .zip(right)
                    .zip(samples.as_chunks().0.iter().rev());
                for (((l, r), [sl, sr]), frame) in frames.zip(range) {
                    let gain = if is_steady {
                        self.clip.gain
                    } else {
                        self.clip.gain * self.fade_at(frame)
                    };
                    *l += sl * gain;
                    *r += sr * gain;
                }
                continue;
            }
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

    fn add_levels(&self, from: i64, until: i64, levels: &mut [f32]) {
        for (range, is_steady) in self.gain_ranges(from, until) {
            let output = &mut levels[(range.start - from) as usize..(range.end - from) as usize];
            if is_steady {
                for level in output {
                    *level += self.clip.gain;
                }
            } else {
                for (level, frame) in output.iter_mut().zip(range) {
                    *level += self.clip.gain * self.fade_at(frame);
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
    let margin = (fades.cut.max(fades.seam).max(fades.margin) + 1) as f64;
    let earliest = stretch.at(from as f64 - margin) - longest as f64;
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

/// A jump takes the sound that was playing with it. Don't open the gate
/// again in that tail if the cycle ended at the right locator.
pub(crate) fn punch_out(
    (start, end): (Ticks, Ticks),
    stretch: &Stretch,
    from: u64,
    cut: i64,
    jump: Option<u64>,
    left: &mut [f32],
    right: &mut [f32],
) {
    let start = stretch.frame_of(start as f64);
    let end = stretch.frame_of(end as f64);
    let first = jump.map_or(from as i64, |at| at as i64 - 1);
    if end <= 0
        || end <= start
        || first >= end.saturating_add(cut)
        || start >= first + left.len() as i64
    {
        return;
    }
    for (i, (l, r)) in left.iter_mut().zip(right).enumerate() {
        let frame = first + if jump.is_some() { 0 } else { i as i64 };
        // Starting inside the range, there is nothing to fade out.
        let down = if start <= 0 {
            1.
        } else {
            ramp(frame - start, cut).max(0.)
        };
        let up = ramp(frame - end, cut).max(0.);
        let gain = 1. - down + up;
        *l *= gain;
        *r *= gain;
    }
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
    add_started_clips_with::<false>(clips, stretch, before, from, fades, (left, right), 0);
}

fn add_started_clips_with<const LEVELS: bool>(
    clips: &[PlanClip],
    stretch: &Stretch,
    before: i64,
    from: u64,
    fades: Fades,
    (left, right): (&mut [f32], &mut [f32]),
    level_frames: u64,
) {
    let from = from as i64;
    let until = from + left.len() as i64;
    let mut seam = None;
    for (i, current) in clips.iter().enumerate() {
        let length = if LEVELS {
            level_frames
        } else {
            (current.samples.len() / 2) as u64
        };
        let mut clip = Placed::new(current, length, stretch, fades);
        let limit = until.min(before);
        if clip.audible_from >= limit {
            if clip.start >= limit.saturating_add(fades.margin) {
                break;
            }
            continue;
        }
        if let Some(length) = seam.take() {
            clip.mix_in = length;
        }
        // Both ramps need the same number of frames. The old file can
        // run out, or the next stroke can end before the ten ms are up.
        if current.fade_out.is_seam
            && let Some(next) = clips.get(i + 1)
            && next.fade_in.is_seam
            && current.end == next.start
        {
            let until = stretch.frame_of(next.end as f64);
            clip.silent_from = clip.silent_from.min(until);
            clip.mix_out = clip.silent_from.saturating_sub(clip.end).max(0);
            seam = Some(clip.mix_out);
        }
        let (first, last) = (clip.audible_from.max(from), clip.silent_from.min(until));
        if first < last {
            let channels = (first - from) as usize..(last - from) as usize;
            if LEVELS {
                clip.add_levels(first, last, &mut left[channels]);
            } else {
                clip.add(
                    first,
                    last,
                    &mut left[channels.clone()],
                    &mut right[channels],
                );
            }
        }
    }
}

impl PlanClip {
    /// Visit one region on a worker, before its gain and fades. Comp seams and the
    /// cuts between the passes of a loop are part of the sound. The two ends of the
    /// region keep their full level, because another piece may continue it there.
    /// Returns whether every block was accepted.
    pub fn visit_region(
        clips: &[Self],
        tempo: &TempoMap,
        range: std::ops::Range<Ticks>,
        visit: impl FnMut(&[f32], &[f32]) -> bool,
    ) -> bool {
        Self::visit::<false>(clips, tempo, range, 0, visit)
    }

    /// Visit the levels that would play a recording of ones, including fades.
    /// Its frame count stands in for each clip's samples. Returns whether every
    /// block was accepted.
    pub fn visit_region_levels(
        clips: &[Self],
        tempo: &TempoMap,
        range: std::ops::Range<Ticks>,
        frames: u64,
        mut visit: impl FnMut(&[f32]) -> bool,
    ) -> bool {
        Self::visit::<true>(clips, tempo, range, frames, |levels, _| visit(levels))
    }

    fn visit<const LEVELS: bool>(
        clips: &[Self],
        tempo: &TempoMap,
        range: std::ops::Range<Ticks>,
        level_frames: u64,
        mut visit: impl FnMut(&[f32], &[f32]) -> bool,
    ) -> bool {
        let stretch = Stretch {
            origin: range.start as f64,
            tempo: tempo.clone(),
            rate: SAMPLE_RATE,
        };
        let mut fades = Fades::new(SAMPLE_RATE);
        fades.open_start = true;
        fades.margin = cross_margin(clips);
        let margin = fades.seam.max(fades.margin);
        let length = stretch.frame_of(range.end as f64).max(0) as u64;
        let mut first = 0;
        for from in (0..length).step_by(1024) {
            while first < clips.len()
                && stretch.frame_of(clips[first].end as f64) < from as i64 - margin
            {
                first += 1;
            }
            let n = (length - from).min(1024) as usize;
            let (mut l, mut r) = ([0.; 1024], [0.; 1024]);
            add_started_clips_with::<LEVELS>(
                &clips[first..],
                &stretch,
                i64::MAX,
                from,
                fades,
                (&mut l[..n], &mut r[..n]),
                level_frames,
            );
            if !visit(&l[..n], &r[..n]) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    const FADES: Fades = Fades {
        cut: 10,
        seam: 40,
        margin: 0,
        jump: 20,
        open_start: false,
    };
    /// One tick for each frame.
    static STRETCH: std::sync::LazyLock<Stretch> = std::sync::LazyLock::new(|| Stretch {
        origin: 0.0,
        tempo: TempoMap::default(),
        rate: 30_720.,
    });

    /// `first_frame` sounds at `start`. The sound is 1.0 on the left and -1.0 on
    /// the right, and 1000 frames long.
    fn clip(start: i64, end: i64, first_frame: u64) -> PlanClip {
        let samples: Arc<[f32]> = [1.0, -1.0].repeat(1_000).into();
        PlanClip {
            reversed: false,
            start,
            end,
            samples,
            first_frame,
            gain: 1.0,
            fade_in: Fade::default(),
            fade_out: Fade::default(),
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
    fn visiting_a_region_keeps_both_sides_of_a_long_crossing() {
        let stretch = Stretch {
            origin: 0.,
            tempo: moss_project_model::Bpm::new(187.5).unwrap().into(),
            rate: SAMPLE_RATE,
        };
        let mut pair = [clip(0, 5000, 0), clip(5000, 10000, 2400)];
        pair[0].samples = [1., 0.].repeat(7400).into();
        pair[1].samples = [0., 1.].repeat(7400).into();
        let fade = Fade {
            cross: moss_project_model::FadeType::X,
            beyond: 2400,
            ..Fade::over(4800)
        };
        pair[0].fade_out = fade;
        pair[1].fade_in = fade;
        let mut fades = Fades::new(SAMPLE_RATE);
        fades.margin = 2400;
        fades.open_start = true;
        let (mut left, mut right) = (vec![0.; 10000], vec![0.; 10000]);
        add_clips(&pair, &stretch, 0, fades, &mut left, &mut right);
        let mut at = 0;
        PlanClip::visit_region(&pair, &stretch.tempo, 0..10000, |l, r| {
            assert_eq!(l, &left[at..at + l.len()]);
            assert_eq!(r, &right[at..at + r.len()]);
            at += l.len();
            true
        });
        assert_eq!(at, left.len());
        assert!(left[6000] > 0. && right[6000] > 0.);
    }

    #[test]
    fn visiting_levels_matches_playing_a_file_of_ones() {
        let tempo = moss_project_model::Bpm::new(187.5).unwrap().into();
        let length = 4096;
        let mut clips = [clip(100, 1700, 500), clip(1700, 3900, 1200)];
        let seam = Fade {
            is_seam: true,
            ..Fade::default()
        };
        clips[0].fade_out = seam;
        clips[1].fade_in = seam;
        clips[1].reversed = true;
        clips[1].first_frame = 3000;
        for clip in &mut clips {
            clip.samples = vec![1.; length * 2].into();
        }
        let mut expected = Vec::new();
        PlanClip::visit_region(&clips, &tempo, 0..length as Ticks, |left, _| {
            expected.extend_from_slice(left);
            true
        });
        for clip in &mut clips {
            clip.samples = [].into();
        }
        let mut at = 0;
        assert!(PlanClip::visit_region_levels(
            &clips,
            &tempo,
            0..length as Ticks,
            length as u64,
            |levels| {
                for (level, sample) in levels.iter().zip(&expected[at..at + levels.len()]) {
                    assert_eq!(level.to_bits(), sample.to_bits());
                }
                at += levels.len();
                true
            },
        ));
        assert_eq!(at, length);
    }

    /// Half of a split region has only the rest of a crossing that began in the other half.
    #[test]
    fn a_crossing_behind_another_cut_does_not_reach_over_it() {
        let rest = Fade {
            cross: moss_project_model::FadeType::X,
            beyond: 180,
            ..Fade::over(200)
        };
        let mut half = clip(100, 500, 200);
        (half.fade_in, half.fade_out) = (rest, rest);
        let out = play(&[half], &STRETCH, 600, 512);
        assert!(out[..100].iter().all(|s| *s == 0.));
        assert!((out[100] - 0.9 / 11.).abs() < 1e-6);
        assert!((out[110] - 0.95).abs() < 1e-6);
        assert!((out[500] - 0.9 * 10. / 11.).abs() < 1e-6);
        assert!(out[510..].iter().all(|s| *s == 0.));
    }

    #[test]
    fn a_cut_shortly_before_a_fade_dies_away_at_once() {
        let mut half = clip(100, 500, 200);
        half.fade_out = Fade {
            beyond: 205,
            ..Fade::over(200)
        };
        let out = play(&[half], &STRETCH, 600, 512);
        assert!((out[499] - 1.).abs() < 1e-6);
        assert!((out[502] - 8. / 11.).abs() < 1e-6, "{}", out[502]);
        assert!(out[510..].iter().all(|s| *s == 0.));
    }

    #[test]
    fn crossing_uses_the_hidden_audio_on_either_side_without_allocating() {
        use crate::engine::realtime::{AudioThreadGuard, violations_on_this_thread};
        use moss_project_model::FadeType;
        let mut pair = [clip(100, 400, 50), clip(400, 700, 100)];
        let fades = Fades {
            margin: 50,
            ..FADES
        };
        let render = |clips: &[PlanClip]| {
            let mut l = [0.; 101];
            let mut r = [0.; 101];
            let before = violations_on_this_thread();
            let stretch = &*STRETCH;
            {
                let _guard = AudioThreadGuard::enter();
                for (i, (l, r)) in l.chunks_mut(7).zip(r.chunks_mut(7)).enumerate() {
                    add_clips(clips, stretch, 350 + 7 * i as u64, fades, l, r);
                }
            }
            assert_eq!(violations_on_this_thread(), before);
            assert!(l.iter().zip(r).all(|(a, b)| *a == -b));
            l
        };
        for cross in [FadeType::X, FadeType::XS, FadeType::EqP] {
            for curve in [0, -99, 99] {
                let fade = Fade {
                    cross,
                    curve,
                    beyond: 50,
                    ..Fade::over(100)
                };
                pair[0].fade_out = fade;
                pair[1].fade_in = fade;
                let a = render(&pair[..1]);
                let b = render(&pair[1..]);
                assert_eq!((a[0], b[0], a[100], b[100]), (1., 0., 0., 1.));
                for (a, b) in a.into_iter().zip(b) {
                    let total = if cross == FadeType::EqP {
                        a * a + b * b
                    } else {
                        a + b
                    };
                    assert!((total - 1.).abs() < 1e-6);
                }
                if curve == 0 {
                    let quarter: f32 = match cross {
                        FadeType::EqP => 0.5,
                        FadeType::XS => 0.15625,
                        _ => 0.25,
                    };
                    assert!((b[25] - quarter).abs() < 1e-6);
                } else {
                    assert_eq!(b[50] > a[50], curve > 0);
                }
            }
        }
        pair[1].first_frame = 0;
        let only = render(&pair[1..]);
        assert_eq!(only[49], 0.);
        assert!(only[50] > 0.);
    }

    #[test]
    fn reverse_reads_whole_stereo_frames_including_the_file_edges() {
        let mut c = clip(0, 1000, 1000);
        c.reversed = true;
        c.samples = (0..1000).flat_map(|i| [i as f32, -(i as f32)]).collect();
        let out = play(&[c], &STRETCH, 1010, 31);
        for (i, x) in out.into_iter().enumerate() {
            assert_eq!(x, 999usize.saturating_sub(i) as f32);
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
        (clip.fade_in, clip.fade_out, clip.gain) = (Fade::over(100), Fade::over(50), 0.5);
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
    fn a_crossing_continues_across_a_take_seam_without_extra_handles() {
        let fade = Fade {
            cross: moss_project_model::FadeType::EqP,
            beyond: 100,
            ..Fade::over(200)
        };
        for incoming in [true, false] {
            let mut whole = clip(200, 500, 200);
            let cut = if incoming { 250 } else { 450 };
            let mut a = clip(200, cut, 200);
            let mut b = clip(cut, 500, cut as u64);
            a.fade_out.is_seam = true;
            b.fade_in.is_seam = true;
            let inside = Fade {
                beyond: 150,
                is_seam: true,
                ..fade
            };
            if incoming {
                whole.fade_in = fade;
                a.fade_in = fade;
                b.fade_in = inside;
            } else {
                whole.fade_out = fade;
                a.fade_out = inside;
                b.fade_out = fade;
            }
            let expected = play(&[whole], &STRETCH, 700, 37);
            let actual = play(&[a, b], &STRETCH, 700, 37);
            for (i, (x, y)) in actual.iter().zip(expected).enumerate() {
                assert!((x - y).abs() < 1e-6, "frame {i}: {x} vs {y}");
            }
        }
    }

    #[test]
    fn a_fade_goes_on_through_a_seam() {
        let mut whole = clip(100, 900, 50);
        (whole.fade_in, whole.fade_out) = (Fade::over(300), Fade::over(400));
        // The seams are in the middle of both fades.
        let seams = [100, 250, 700, 900];
        let parts: Vec<_> = (seams.windows(2))
            .map(|edges| {
                let (start, end) = (edges[0], edges[1]);
                let fade = |beyond: i64, frames: u32| match beyond < i64::from(frames) {
                    true => Fade {
                        frames,
                        beyond: beyond as u32,
                        is_seam: beyond > 0,
                        ..Fade::default()
                    },
                    false => Fade {
                        is_seam: true,
                        ..Fade::default()
                    },
                };
                PlanClip {
                    fade_in: fade(start - 100, 300),
                    fade_out: fade(900 - end, 400),
                    ..clip(start, end, (start - 50) as u64)
                }
            })
            .collect();
        let whole = play(&[whole], &STRETCH, 1_000, 64);
        let parts = play(&parts, &STRETCH, 1_000, 37);
        for (frame, (a, b)) in whole.iter().zip(&parts).enumerate() {
            assert!((a - b).abs() < 1e-3, "{frame}: {a}, {b}");
        }
    }

    #[test]
    fn a_punch_beginning_at_frame_zero_does_not_double_the_level() {
        let mut before = clip(100, 300, 0);
        let mut after = clip(300, 500, 0);
        before.fade_out.is_seam = true;
        after.fade_in.is_seam = true;
        let clips = [before, after];
        let mut left = [0.0; 480];
        let mut right = [0.0; 480];
        let violations = crate::engine::realtime::violations_on_this_thread();
        {
            let _guard = crate::engine::realtime::AudioThreadGuard::enter();
            add_clips(&clips, &STRETCH, 0, FADES, &mut left, &mut right);
        }
        assert_eq!(
            crate::engine::realtime::violations_on_this_thread(),
            violations
        );
        assert!(left[100..].iter().all(|s| (s - 1.0).abs() < 1e-6));
    }

    #[test]
    fn a_short_tail_or_a_short_stroke_does_not_change_the_level() {
        for (first_frame, length) in [(800, 100), (790, 100), (0, 10)] {
            let mut clips = [
                clip(100, 300, first_frame),
                clip(300, 300 + length, 50),
                clip(300 + length, 600, 50),
            ];
            clips[0].fade_out.is_seam = true;
            clips[1].fade_in.is_seam = true;
            clips[1].fade_out.is_seam = true;
            clips[2].fade_in.is_seam = true;
            let out = play(&clips, &STRETCH, 600, 7);
            assert!(
                out[250..550].iter().all(|s| (s - 1.0).abs() < 1e-6),
                "{first_frame}, {length}"
            );
        }
    }

    #[test]
    fn takes_are_mixed_for_a_moment_where_they_meet() {
        let seam = Fade {
            is_seam: true,
            ..Fade::default()
        };
        let mut before = clip(100, 300, 50);
        before.fade_out = seam;
        let mut after = clip(300, 500, 500);
        (after.fade_in, after.gain) = (seam, 0.0);
        let out = play(&[before.clone(), after.clone()], &STRETCH, 600, 64);
        assert!(out[299] == 1.0 && (out[320] - 0.5).abs() < 0.05 && out[341] == 0.0);
        after.gain = 1.0;
        let out = play(&[before, after], &STRETCH, 600, 64);
        assert!(out[150..480].iter().all(|s| (s - 1.0).abs() < 1e-6));
    }

    #[test]
    fn starting_in_the_middle_fades_in_and_keeps_the_place() {
        let stretch = Stretch {
            origin: 150.0,
            ..STRETCH.clone()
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
        (strange.fade_in, strange.fade_out) = (Fade::over(u32::MAX), Fade::over(u32::MAX));
        play(&[strange.clone()], &STRETCH, 10, 10);
        (strange.start, strange.end) = (9, 3);
        assert_eq!(play(&[strange], &STRETCH, 20, 10), [0.0; 20]);
    }
}
