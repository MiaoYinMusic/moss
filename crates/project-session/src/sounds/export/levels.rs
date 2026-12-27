//! Region metering shares the planner's loaded files and finished stretches.
//! A worker reads those immutable buffers while playback and edits continue.

use crate::sharing::Sharing;
use crate::sounds::{JobId, Sounds, background_task::Task, export::true_peak::TruePeak};
use crate::{
    Job, JobKind, Session, SessionError,
    playback_plan::{Need, audio_clip, need_of},
    state::Core,
};
use moss_audio_engine::{FRAME_EPSILON, PlanClip};
use moss_project_model::{
    AudioSpan, Clip, ClipId, EditError, MAX_CLIP_GAIN_DB, TempoMap, Ticks, TrackKind,
};
use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainProcess {
    AllEqually,
    PerTrackEqually,
    Individually,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainMethod {
    /// True peak in dBTP.
    Peak,
    /// Integrated, in LUFS.
    Loudness,
}

#[derive(Clone, Copy, Debug)]
pub struct GainTarget {
    pub process: GainProcess,
    pub method: GainMethod,
    pub level: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct RegionLevels {
    /// Silence is negative infinity. Loudness also needs a complete gated block.
    pub peak_dbfs: f64,
    /// Between the samples too, see [`true_peak`](super::true_peak).
    pub true_peak_dbtp: f64,
    pub loudness_lufs: f64,
    /// Linear, over both channels.
    pub rms: f64,
}

#[derive(Debug, Default)]
pub struct LevelResult {
    pub regions: BTreeMap<ClipId, RegionLevels>,
    pub gain_db: BTreeMap<ClipId, f64>,
    pub limited: Vec<ClipId>,
    pub skipped: Vec<ClipId>,
}

type Completion = (JobId, Result<LevelResult, String>);

#[derive(Default)]
pub(in crate::sounds) struct Measurements {
    queue: VecDeque<Request>,
    done: Vec<Completion>,
}

struct Request {
    id: JobId,
    by: Option<crate::AgentEdit>,
    clips: Vec<Clip>,
    range: Option<Range<Ticks>>,
    tempo: TempoMap,
    spans: Vec<AudioSpan>,
    needs: Vec<Need>,
    target: Option<GainTarget>,
    task: Option<Task<LevelResult>>,
}

impl Session {
    pub fn levels(&mut self, clip: ClipId) -> Result<JobId, SessionError> {
        self.measure(&[clip], None, None, None)
    }

    /// Measure the intersection with a song range, before the region gain and strip.
    pub fn levels_in(&mut self, clip: ClipId, range: Range<Ticks>) -> Result<JobId, SessionError> {
        let c = self
            .project()
            .clip(clip)
            .ok_or(EditError::NoSuchClip(clip))?;
        let range = range.start.max(c.start)..range.end.min(c.repeats_until);
        if range.is_empty() {
            return Err(SessionError::say("Choose a range inside the recording."));
        }
        self.measure(&[clip], None, None, Some(range))
    }

    pub fn normalize_regions(
        &mut self,
        clips: &[ClipId],
        target: GainTarget,
    ) -> Result<JobId, SessionError> {
        self.normalize_regions_for(clips, target, None)
    }

    pub fn normalize_regions_for(
        &mut self,
        clips: &[ClipId],
        target: GainTarget,
        by: Option<crate::AgentEdit>,
    ) -> Result<JobId, SessionError> {
        if !target.level.is_finite() {
            return Err(SessionError::say("Enter a finite target level."));
        }
        self.measure(clips, Some(target), by, None)
    }

    /// Read after tick reports changed jobs. Includes failed and cancelled requests.
    pub fn take_levels(&mut self) -> Vec<Completion> {
        std::mem::take(&mut self.sounds.measurements.done)
    }

    pub fn take_level_job(&mut self, id: JobId) -> Option<Result<LevelResult, String>> {
        let done = &mut self.sounds.measurements.done;
        let i = done.iter().position(|v| v.0 == id)?;
        Some(done.remove(i).1)
    }

    pub fn level_progress(&self, id: JobId) -> Option<f32> {
        self.sounds
            .measurements
            .queue
            .iter()
            .find(|r| r.id == id)?
            .task
            .as_ref()
            .map(Task::progress)
    }

    fn measure(
        &mut self,
        ids: &[ClipId],
        target: Option<GainTarget>,
        by: Option<crate::AgentEdit>,
        range: Option<Range<Ticks>>,
    ) -> Result<JobId, SessionError> {
        let p = self.project();
        let mut clips: Vec<_> = ids
            .iter()
            .map(|&id| p.clip(id).cloned().ok_or(EditError::NoSuchClip(id)))
            .collect::<Result<_, _>>()?;
        clips.sort_by_key(|c| c.id);
        clips.dedup_by_key(|c| c.id);
        if clips.is_empty() || clips.iter().any(|c| c.kind != TrackKind::Audio) {
            return Err(SessionError::say("Select audio regions to measure."));
        }
        if target.is_some() {
            let tracks = clips.iter().map(|clip| clip.track);
            self.core.editor.check_not_frozen(tracks)?;
        }
        let spans: Vec<_> = clips
            .iter()
            .flat_map(|c| spans_in(p, c, range.as_ref()))
            .collect();
        let tempo = p.tempo().clone();
        let needs = spans.iter().map(|s| need_of(p, s)).collect();
        self.sounds.next_job += 1;
        let id = JobId(self.sounds.next_job);
        self.sounds.measurements.queue.push_back(Request {
            id,
            by,
            clips,
            range,
            tempo,
            spans,
            needs,
            target,
            task: None,
        });
        Ok(id)
    }
}

fn spans_in<'a>(
    p: &moss_project_model::Project,
    clip: &Clip,
    range: Option<&'a Range<Ticks>>,
) -> impl Iterator<Item = AudioSpan> + use<'a> {
    p.region_spans(clip)
        .into_iter()
        .filter(move |s| range.is_none_or(|r| s.start < r.end && s.end > r.start))
}

impl Measurements {
    pub(in crate::sounds) fn needs(&self) -> impl Iterator<Item = &Need> {
        self.queue.front().into_iter().flat_map(|r| &r.needs)
    }
    pub(in crate::sounds) fn jobs(&self) -> impl Iterator<Item = Job> + '_ {
        self.queue.iter().map(|r| Job {
            kind: JobKind::Rendering,
            name: "Measure Region Levels".into(),
            fraction: r.task.as_ref().map(Task::progress),
        })
    }
    pub(in crate::sounds) fn cancel(&mut self, id: JobId) -> bool {
        let Some(i) = self.queue.iter().position(|r| r.id == id) else {
            return false;
        };
        self.queue.remove(i);
        self.done.push((id, Err("Measurement cancelled.".into())));
        true
    }
}

impl Sounds {
    pub(in crate::sounds) fn tick_levels(&mut self, core: &mut Core, sharing: &Sharing) {
        let Some(mut r) = self.measurements.queue.pop_front() else {
            return;
        };
        let result = match r.tick(core, self, sharing) {
            Ok(None) => {
                self.measurements.queue.push_front(r);
                return;
            }
            Ok(Some(result)) => Ok(result),
            Err(error) => Err(error.to_string()),
        };
        if r.target.is_some() {
            match &result {
                Err(text) => core.notice(text),
                Ok(levels) if !levels.limited.is_empty() => core.notice(format!(
                    "{} region(s) could not reach the target. Gain is limited to ±30 dB.",
                    levels.limited.len()
                )),
                Ok(levels) if !levels.skipped.is_empty() => core.notice(format!(
                    "{} region(s) were silent, too short or below the loudness gate. Their gain is unchanged.",
                    levels.skipped.len()
                )),
                Ok(_) => core.notice("Normalized Region Gain."),
            }
        }
        core.changed.jobs = true;
        self.measurements.done.push((r.id, result));
    }
}

impl Request {
    fn tick(
        &mut self,
        core: &mut Core,
        sounds: &Sounds,
        sharing: &Sharing,
    ) -> Result<Option<LevelResult>, SessionError> {
        if let Some(task) = &self.task {
            let Some(result) = task.poll() else {
                return Ok(None);
            };
            let mut result = result?;
            if let Some(target) = self.target {
                self.check_windows(core)?;
                apply(core, &self.clips, target, &mut result, self.by.as_ref())?;
            }
            return Ok(Some(result));
        }
        if !sounds.files.is_settled(&self.needs)? {
            return Ok(None);
        }
        self.check_windows(core)?;
        let p = core.editor.project();
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for (span, need) in self.spans.iter().zip(&self.needs) {
            let clip = audio_clip(p, sounds, span, need).ok_or_else(|| {
                let Some(c) = p.clip(span.clip) else {
                    return SessionError::say("The region has changed. Measure it again.");
                };
                SessionError::Say(
                    sounds
                        .describe(sharing, &core.editor, c, span.file, None)
                        .message(),
                )
            })?;
            groups.entry(span.clip).or_default().push(clip);
        }
        let tempo = self.tempo.clone();
        let range = self.range.clone();
        let clips = self.clips.clone();
        self.task = Some(Task::start(move |signals| {
            let mut result = LevelResult::default();
            for (i, c) in clips.iter().enumerate() {
                let mut meter = Meter::default();
                let parts = groups.get(&c.id).map_or(&[][..], Vec::as_slice);
                let range = range.clone().unwrap_or(c.start..c.repeats_until);
                let frame =
                    |tick| (tempo.frames_between(range.start, tick) + FRAME_EPSILON).floor() as i64;
                if let Some(first) = parts.first().filter(|p| p.start == range.start) {
                    meter.true_peak.start_region(|i| sample(first, i));
                }
                PlanClip::visit_region(parts, &tempo, range.clone(), |l, r| {
                    for (&a, &b) in l.iter().zip(r) {
                        meter.add(a.into(), b.into());
                    }
                    signals.report(i as f32 / clips.len() as f32)
                });
                let levels = if let Some(last) = parts.last().filter(|p| p.end >= range.end) {
                    let end = frame(range.end) - frame(last.start);
                    let peak = std::mem::take(&mut meter.true_peak)
                        .finish_region(|i| sample(last, end + i));
                    meter.levels(peak)
                } else {
                    meter.finish()
                };
                result.regions.insert(c.id, levels);
            }
            Ok(result)
        }));
        Ok(None)
    }

    fn check_windows(&self, core: &Core) -> Result<(), SessionError> {
        let p = core.editor.project();
        if p.tempo() != &self.tempo {
            return Err(SessionError::say(
                "The tempo changed. Measure the recording again.",
            ));
        }
        let mut spans = self.spans.iter();
        for old in &self.clips {
            let c = p.clip(old.id).ok_or(EditError::NoSuchClip(old.id))?;
            // A concurrent fade or rename has no bearing on this measurement.
            if c.track != old.track
                || c.gain_db != old.gain_db
                || c.repeats_until != old.repeats_until
                || spans_in(p, c, self.range.as_ref()).any(|s| spans.next() != Some(&s))
            {
                return Err(SessionError::say("The region changed. Measure it again."));
            }
        }
        if spans.next().is_some() {
            return Err(SessionError::say(
                "The recording changed. Measure it again.",
            ));
        }
        Ok(())
    }
}

/// The frame of the recording so far from the start of the clip. It can lie outside.
fn sample(clip: &PlanClip, offset: i64) -> [f64; 2] {
    let frames = clip.samples.as_chunks::<2>().0;
    let first = clip.first_frame.min(frames.len() as u64) as i64;
    let i = if clip.reversed {
        first - 1 - offset
    } else {
        first + offset
    };
    frames
        .get(i as usize)
        .map_or([0.; 2], |frame| frame.map(f64::from))
}

fn apply(
    core: &mut Core,
    clips: &[Clip],
    target: GainTarget,
    result: &mut LevelResult,
    by: Option<&crate::AgentEdit>,
) -> Result<(), SessionError> {
    let group = |c: &Clip| match target.process {
        GainProcess::Individually => (None, Some(c.id)),
        GainProcess::PerTrackEqually => (Some(c.track), None),
        GainProcess::AllEqually => (None, None),
    };
    let level = |c: &Clip| {
        let l = result.regions[&c.id];
        match target.method {
            GainMethod::Peak => l.true_peak_dbtp,
            GainMethod::Loudness => l.loudness_lufs,
        }
    };
    let mut highest = BTreeMap::new();
    for c in clips {
        let max = highest.entry(group(c)).or_insert(f64::NEG_INFINITY);
        *max = max.max(level(c));
    }
    crate::session::job_edit(&mut core.editor, by, "Normalize Region Gain", |e| {
        for c in clips {
            // A short hit has a peak but no 400 ms loudness block.
            // Keep its balance whenever the group has a reference.
            if !result.regions[&c.id].peak_dbfs.is_finite() || !highest[&group(c)].is_finite() {
                result.skipped.push(c.id);
                result.gain_db.insert(c.id, c.gain_db);
                continue;
            }
            let db = target.level - highest[&group(c)];
            if db.abs() > MAX_CLIP_GAIN_DB {
                result.limited.push(c.id);
            }
            e.set_clip_gain(&[c.id], db)?;
            result
                .gain_db
                .insert(c.id, db.clamp(-MAX_CLIP_GAIN_DB, MAX_CLIP_GAIN_DB));
        }
        Ok(())
    })?;
    Ok(())
}

// BS.1770-4, tables 1 and 2 at the project rate (48 kHz).
#[derive(Default, Clone, Copy)]
struct Biquad(f64, f64);
impl Biquad {
    fn run(&mut self, x: f64, b: [f64; 3], a: [f64; 2]) -> f64 {
        let y = b[0] * x + self.0;
        self.0 = b[1] * x - a[0] * y + self.1;
        self.1 = b[2] * x - a[1] * y;
        y
    }
}

#[derive(Default)]
pub struct Meter {
    filters: [[Biquad; 2]; 2],
    true_peak: TruePeak,
    peak: f64,
    energy: f64,
    frames: usize,
    quarters: [f64; 4],
    blocks: Vec<f64>,
}

const STEP: usize = 4800;
impl Meter {
    pub fn add(&mut self, l: f64, r: f64) {
        let slot = self.frames / STEP % 4;
        if self.frames.is_multiple_of(STEP) {
            self.quarters[slot] = 0.;
        }
        for (x, [shelf, high]) in [l, r].into_iter().zip(&mut self.filters) {
            self.peak = self.peak.max(x.abs());
            self.energy += x * x;
            let x = shelf.run(
                x,
                [1.53512485958697, -2.69169618940638, 1.19839281085285],
                [-1.69065929318241, 0.73248077421585],
            );
            let y = high.run(x, [1., -2., 1.], [-1.99004745483398, 0.99007225036621]);
            self.quarters[slot] += y * y;
        }
        self.true_peak.add([l, r]);
        self.frames += 1;
        if self.frames >= 4 * STEP && self.frames.is_multiple_of(STEP) {
            let energy = self.quarters.iter().sum::<f64>() / (4 * STEP) as f64;
            if lufs(energy) > -70. {
                self.blocks.push(energy);
            }
        }
    }

    /// Start another interval without a new transient in the filters.
    pub fn finish_interval(&mut self) -> RegionLevels {
        let true_peak = self.true_peak.finish_interval();
        let levels = self.levels(true_peak);
        *self = Self {
            filters: self.filters,
            true_peak: std::mem::take(&mut self.true_peak),
            ..Self::default()
        };
        levels
    }

    pub fn finish(mut self) -> RegionLevels {
        let true_peak = std::mem::take(&mut self.true_peak).finish();
        self.levels(true_peak)
    }

    fn levels(&self, true_peak: f64) -> RegionLevels {
        let mean = |threshold| {
            let mut n = 0usize;
            let mut sum = 0.;
            for &energy in &self.blocks {
                if energy > threshold {
                    sum += energy;
                    n += 1;
                }
            }
            sum / n.max(1) as f64
        };
        RegionLevels {
            peak_dbfs: 20. * self.peak.log10(),
            true_peak_dbtp: 20. * true_peak.log10(),
            loudness_lufs: lufs(mean(mean(0.) / 10.)),
            rms: (self.energy / (2 * self.frames.max(1)) as f64).sqrt(),
        }
    }
}

fn lufs(energy: f64) -> f64 {
    -0.691 + 10. * energy.log10()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(parts: &[(f64, usize)]) -> RegionLevels {
        let mut meter = Meter::default();
        let wave: [f64; 48] =
            std::array::from_fn(|i| (std::f64::consts::TAU * i as f64 / 48.).sin());
        for &(db, seconds) in parts {
            let gain = 10f64.powf(db / 20.);
            for i in 0..seconds * 48000 {
                let sample = wave[i % 48] * gain;
                meter.add(sample, sample);
            }
        }
        meter.finish()
    }

    #[test]
    fn a_constant_level_has_only_one_filter_transient() {
        let mut meter = Meter::default();
        for interval in 0..2 {
            for _ in 0..4 * STEP {
                meter.add(0.5, 0.5);
            }
            let row = meter.finish_interval();
            assert_eq!(row.rms, 0.5);
            assert_eq!(row.loudness_lufs.is_finite(), interval == 0);
        }
    }

    #[test]
    fn a_top_on_the_border_of_two_intervals_counts() {
        let mut meter = Meter::default();
        meter.add(0.7, 0.7);
        meter.finish_interval();
        meter.add(0.7, 0.7);
        for _ in 0..12 {
            meter.add(0., 0.);
        }
        let levels = meter.finish_interval();
        assert!(levels.true_peak_dbtp > levels.peak_dbfs + 1., "{levels:?}");
    }

    #[test]
    fn stereo_reference_and_gates() {
        // EBU Tech 3341 tests 1–5, then two unequal levels without a gate.
        // A 1 kHz tone at the same peak level in both channels reads that
        // level in LUFS to within 0.1 LU.
        let parts: &[(&[(f64, usize)], f64)] = &[
            (&[(-23., 20)], -23.),
            (&[(-33., 20)], -33.),
            (&[(-36., 10), (-23., 60), (-36., 10)], -23.),
            (
                &[(-75., 10), (-36., 10), (-23., 60), (-36., 10), (-75., 10)],
                -23.,
            ),
            (&[(-26., 20), (-20., 20), (-26., 20)], -23.),
            (&[(-26., 20), (-20., 20)], -22.04),
        ];
        for &(parts, expected) in parts {
            let l = tone(parts);
            assert!((l.loudness_lufs - expected).abs() < 0.1, "{l:?}");
        }
        let l = tone(&[(-6., 1)]);
        assert!((l.peak_dbfs + 6.).abs() < 1e-9);
        assert!((l.rms - 0.35439).abs() < 1e-4);
        assert_eq!(tone(&[(-75., 1)]).loudness_lufs, f64::NEG_INFINITY);
    }
}
