//! Join before the track's effects. Only the edit waits for every file to be ready.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use moss_audio_engine::{FRAME_EPSILON, PlanClip};
use moss_media_files::{Format, MediaError, Peaks, Sound, Store, write_wav};
use moss_project_model::{
    AudioSpan, Bpm, Clip, ClipId, EditError, Editor, FileHash, MAX_TIME, NewRecording, Project,
    SAMPLE_RATE, Ticks, TrackId, TrackKind,
};

use super::bounce_in_place::same_region;
use super::{BounceResult, JobId};
use crate::playback_plan::{Need, audio_clip, clip_of, need_of};
use crate::session::job_edit;
use crate::sharing::Sharing;
use crate::sounds::Sounds;
use crate::sounds::background_task::{Signals, Task};
use crate::sounds::temporary_file::TemporaryFile;
use crate::state::{Core, file_hash, media_hash};
use crate::{AgentEdit, FileState, Job, JobKind, Session, SessionError};

const CHANGED: &str = "The regions changed. Join them again.";
const CANCELLED: &str = "The join was cancelled.";

#[derive(Debug)]
pub enum Joined {
    Now(Vec<ClipId>),
    Later(JobId),
}

#[derive(Default)]
pub(in crate::sounds) struct Joins {
    queue: VecDeque<Request>,
}

struct Request {
    id: JobId,
    by: Option<AgentEdit>,
    label: &'static str,
    before: Project,
    groups: Vec<Group>,
    task: Option<Task<Vec<(NewRecording, Sound)>>>,
}

struct Group {
    track: TrackId,
    ids: Vec<ClipId>,
    name: String,
    start: Ticks,
    end: Ticks,
    how: How,
    /// What is heard of the regions, each part with the whole sound that it is cut from,
    /// and the frames that the file needs before their start and behind their end.
    parts: Vec<(AudioSpan, AudioSpan)>,
    room: [i64; 2],
    needs: Vec<Need>,
    /// Where playback will play the new region. Its level there is not in the file.
    played: Vec<AudioSpan>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    Join,
    Flatten,
    Record,
}

impl Session {
    /// Checks whether a new recording can replace these regions without changing other sound.
    pub fn check_join_recording(editor: &mut Editor, ids: &[ClipId]) -> Result<(), EditError> {
        let p = editor.project();
        let clips = ids
            .iter()
            .map(|&id| p.clip(id).ok_or(EditError::NoSuchClip(id)));
        let clips = clips.collect::<Result<Vec<_>, _>>()?;
        let first = clips
            .first()
            .ok_or(EditError::Impossible("Select audio regions to join."))?;
        let mut group = Group::new(&clips, &first.name, How::Record);
        (_, group.room) = group.sound(p);
        let recording = group.recording(p)?;
        editor
            .preview(|e| {
                e.replace_with_recording(ids, recording, group.end, &group.name)
                    .map(drop)
            })
            .map(drop)
    }

    pub fn join_regions(
        &mut self,
        ids: &[ClipId],
        by: Option<AgentEdit>,
    ) -> Result<Joined, SessionError> {
        let p = self.core.editor.project();
        let mut tracks = BTreeMap::<_, Vec<_>>::new();
        for &id in ids {
            let c = p.clip(id).ok_or(EditError::NoSuchClip(id))?;
            tracks.entry(c.track).or_default().push(c);
        }
        if tracks.is_empty() {
            return Err(SessionError::say("Select the regions to join."));
        }
        let mut groups = Vec::new();
        for track in p.track_order() {
            if let Some(clips) = tracks.remove(&track.id) {
                let name = match clips[..] {
                    [one] => &one.name,
                    _ => &track.name,
                };
                groups.push(Group::new(&clips, name, How::Join));
            }
        }
        for group in &mut groups {
            if !self.core.editor.joins_at_once(&group.ids)? {
                group.how = How::Record;
            }
        }
        self.start_join(groups, "Join Regions", by)
    }

    pub fn flatten_and_merge(
        &mut self,
        ids: &[ClipId],
        by: Option<AgentEdit>,
    ) -> Result<Joined, SessionError> {
        let mut groups = Vec::new();
        let mut seen = BTreeSet::new();
        for &id in ids {
            let c = (self.project().clip(id)).ok_or(EditError::NoSuchClip(id))?;
            if c.chosen.is_none() || !seen.insert(id) {
                continue;
            }
            let mut group = Group::new(&[c], &c.name, How::Flatten);
            match self.core.editor.preview(|e| e.merge_takes(id).map(drop)) {
                Ok(_) => {}
                Err(EditError::NeedsRecording) => group.how = How::Record,
                Err(error) => return Err(error.into()),
            }
            groups.push(group);
        }
        if groups.is_empty() {
            return Err(SessionError::say("Select a take folder."));
        }
        self.start_join(groups, "Flatten and Merge", by)
    }

    fn start_join(
        &mut self,
        mut groups: Vec<Group>,
        label: &'static str,
        by: Option<AgentEdit>,
    ) -> Result<Joined, SessionError> {
        let tracks = groups.iter().map(|group| group.track);
        self.core.editor.check_not_frozen(tracks)?;
        let queued = self.sounds.joins.queue.iter().flat_map(|r| &r.groups);
        let busy: BTreeSet<_> = queued.flat_map(|g| g.ids.iter().copied()).collect();
        if groups
            .iter()
            .flat_map(|g| &g.ids)
            .any(|id| busy.contains(id))
        {
            return Err(SessionError::say("These regions are being joined already."));
        }
        if groups.iter().all(|g| g.how != How::Record) {
            let edit = |e: &mut Editor| place(e, &groups, std::iter::empty());
            let done = if by.is_some() {
                job_edit(&mut self.core.editor, by.as_ref(), label, edit)?
            } else {
                // Many notes can go out in several changes.
                self.edit(|e| e.group(label, edit))?
            };
            return Ok(Joined::Now(done.regions));
        }
        if groups.iter().any(|g| {
            g.how == How::Join
                && self
                    .project()
                    .track(g.track)
                    .is_some_and(|t| t.kind != TrackKind::Audio)
        }) {
            return Err(SessionError::say(
                "This makes a new recording. Join the MIDI regions separately.",
            ));
        }
        for g in groups.iter_mut().filter(|g| g.how == How::Record) {
            let p = self.core.editor.project();
            (g.parts, g.room) = g.sound(p);
            g.check_files(&self.core, &self.sounds, &self.sharing)?;
            g.needs = needs(p, &g.parts);
        }
        let mut placed = Vec::new();
        let (after, _) = self.core.editor.preview(|e| {
            let p = e.project();
            let files = groups.iter().filter(|g| g.how == How::Record);
            let files = files
                .map(|g| g.recording(p))
                .collect::<Result<Vec<_>, _>>()?;
            placed = place(e, &groups, files.into_iter())?.regions;
            Ok(())
        })?;
        let recorded = groups.iter_mut().zip(placed);
        for (g, id) in recorded.filter(|(g, _)| g.how == How::Record) {
            g.played = after.audio_spans(g.track);
            g.played.retain(|s| s.clip == id);
        }
        self.sounds.next_job += 1;
        let id = JobId(self.sounds.next_job);
        let before = self.project().clone();
        self.sounds.joins.queue.push_back(Request {
            id,
            by,
            label,
            before,
            groups,
            task: None,
        });
        Ok(Joined::Later(id))
    }

    pub fn join_progress(&self, id: JobId) -> Option<f32> {
        let request = self.sounds.joins.queue.iter().find(|r| r.id == id)?;
        Some(request.task.as_ref().map_or(0., Task::progress))
    }
}

fn place(
    editor: &mut Editor,
    groups: &[Group],
    mut files: impl Iterator<Item = NewRecording>,
) -> Result<BounceResult, EditError> {
    let mut result = BounceResult::default();
    for g in groups {
        result.tracks.push(g.track);
        let id = match g.how {
            How::Join => editor.join_clips(&g.ids)?,
            How::Flatten => editor.merge_takes(g.ids[0])?,
            How::Record => {
                let new = files.next().ok_or(EditError::Impossible(CHANGED))?;
                result.recordings.push(new.file);
                editor.replace_with_recording(&g.ids, new, g.end, &g.name)?
            }
        };
        result.regions.push(id);
        result.joined_from.extend(g.ids.iter().map(|&old| (old, id)));
    }
    Ok(result)
}

impl Group {
    fn new(clips: &[&Clip], name: &str, how: How) -> Self {
        let mut ids: Vec<_> = clips.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        Self {
            track: clips[0].track,
            ids,
            name: name.to_owned(),
            start: clips.iter().map(|c| c.start).min().unwrap_or_default(),
            end: clips
                .iter()
                .map(|c| c.repeats_until)
                .max()
                .unwrap_or_default(),
            how,
            parts: Vec::new(),
            room: [0; 2],
            needs: Vec::new(),
            played: Vec::new(),
        }
    }

    fn sound(&self, p: &Project) -> (Vec<(AudioSpan, AudioSpan)>, [i64; 2]) {
        let selected = |c: &Clip| self.ids.binary_search(&c.id).is_ok();
        p.sound_to_join(self.track, (self.start, self.end), selected)
    }

    /// On which frame of the file something lies, in a song played from its beginning.
    fn frame(&self, p: &Project, tick: Ticks) -> i64 {
        let frame = |tick| (p.tempo().frames_between(0, tick) + FRAME_EPSILON).floor() as i64;
        self.room[0] + frame(tick) - frame(self.start)
    }

    /// Without its file.
    fn recording(&self, p: &Project) -> Result<NewRecording, EditError> {
        let [head, tail] = self.room;
        let length = p.tempo().frames_between(self.start, self.end).ceil() as i64;
        let end = self.frame(p, self.end) + tail;
        let mut frames = end.max(head + length) as u64;
        // Counted back in ticks, the last frame can end a hair before the region does.
        let clock = p.tempo().from(self.start, MAX_TIME);
        if clock.recording_end(frames, head) < (self.end - self.start) as f64 {
            frames += 1;
        }
        // Two channels of four bytes, and a header.
        if frames > u64::from(u32::MAX) / 8 - 16 {
            return Err(EditError::Impossible(
                "The file would be too large. Join fewer regions.",
            ));
        }
        Ok(NewRecording {
            file: FileHash([0; 32]),
            frames,
            beat_zero: head,
            bpm: None,
            follow_tempo: false,
        })
    }

    fn check_files(
        &self,
        core: &Core,
        sounds: &Sounds,
        sharing: &Sharing,
    ) -> Result<(), SessionError> {
        let mut checked = BTreeSet::new();
        for (s, _) in &self.parts {
            if !checked.insert(s.file) {
                continue;
            }
            let state = sounds.files.state(s.file);
            if matches!(state, FileState::Damaged | FileState::Unsupported(_))
                || (!sounds.files.is_here(s.file) && !core.store.contains(&media_hash(s.file)))
            {
                let c = core
                    .editor
                    .project()
                    .clip(s.clip)
                    .ok_or_else(|| SessionError::say(CHANGED))?;
                let missing = sounds.describe(sharing, &core.editor, c, s.file, None);
                return Err(SessionError::say(missing.message()));
            }
        }
        Ok(())
    }
}

impl Joins {
    pub(in crate::sounds) fn needs(&self) -> impl Iterator<Item = &Need> {
        self.queue
            .front()
            .into_iter()
            .flat_map(|r| &r.groups)
            .flat_map(|g| &g.needs)
    }

    pub(in crate::sounds) fn jobs(&self) -> impl Iterator<Item = Job> + '_ {
        self.queue.iter().map(|r| Job {
            kind: JobKind::Rendering,
            name: "Joined Regions".into(),
            fraction: r.task.as_ref().map(Task::progress),
        })
    }

    pub(in crate::sounds) fn store_changed(&mut self) {
        for r in &mut self.queue {
            r.task = None;
        }
    }
}

impl Sounds {
    pub(in crate::sounds) fn cancel_join(&mut self, core: &mut Core, id: JobId) -> bool {
        let Some(i) = self.joins.queue.iter().position(|r| r.id == id) else {
            return false;
        };
        self.joins.queue.remove(i);
        core.changed.jobs = true;
        core.notice(CANCELLED);
        self.finished.push((id, Err(CANCELLED.into())));
        true
    }

    pub(in crate::sounds) fn tick_joins(
        &mut self,
        core: &mut Core,
        sharing: &Sharing,
        files: &mut Vec<FileHash>,
    ) {
        let Some(mut request) = self.joins.queue.pop_front() else {
            return;
        };
        let result = match request.tick(core, self, sharing) {
            Ok(None) => {
                self.joins.queue.push_front(request);
                return;
            }
            Ok(Some(done)) => {
                files.extend_from_slice(&done.recordings);
                Ok(done)
            }
            Err(error) => {
                let text = format!("The regions were not joined. {error}");
                core.notice(&text);
                Err(text)
            }
        };
        core.changed.jobs = true;
        self.finished.push((request.id, result));
    }
}

fn needs(p: &Project, parts: &[(AudioSpan, AudioSpan)]) -> Vec<Need> {
    parts.iter().map(|(_, whole)| need_of(p, whole)).collect()
}

/// What is heard of a fade is in the part. The whole sound can have others outside of it.
fn sound_the_same(old: &[(AudioSpan, AudioSpan)], new: &[(AudioSpan, AudioSpan)]) -> bool {
    let place = |s: &AudioSpan| (s.clip, s.start, s.end, s.first_frame, s.frames);
    let mut pairs = old.iter().zip(new);
    old.len() == new.len() && pairs.all(|(a, b)| a.0 == b.0 && place(&a.1) == place(&b.1))
}

impl Request {
    fn check(&self, core: &Core, sounds: &Sounds, sharing: &Sharing) -> Result<(), SessionError> {
        let now = core.editor.project();
        if self.before.tempo() != now.tempo() {
            return Err(SessionError::say(CHANGED));
        }
        for g in &self.groups {
            let is_same = g.how != How::Record || {
                let (parts, _) = g.sound(now);
                // A crossing outside of the part can still ask for another stretch of it.
                sound_the_same(&g.parts, &parts) && g.needs == needs(now, &parts)
            };
            if !is_same || !g.ids.iter().all(|&id| same_region(&self.before, now, id)) {
                return Err(SessionError::say(CHANGED));
            }
            g.check_files(core, sounds, sharing)?;
        }
        Ok(())
    }

    fn tick(
        &mut self,
        core: &mut Core,
        sounds: &mut Sounds,
        sharing: &Sharing,
    ) -> Result<Option<BounceResult>, SessionError> {
        if let Some(task) = &self.task {
            let Some(written) = task.poll().transpose()? else {
                return Ok(None);
            };
            self.check(core, sounds, sharing)?;
            let done = job_edit(&mut core.editor, self.by.as_ref(), self.label, |e| {
                place(e, &self.groups, written.iter().map(|(r, _)| r.clone()))
            })?;
            for (r, sound) in written {
                sounds.files.add_to_store(r.file);
                sounds.files.insert(r.file, sound);
            }
            return Ok(Some(done));
        }
        self.check(core, sounds, sharing)?;
        for g in &self.groups {
            if !sounds.files.is_settled(&g.needs)? {
                return Ok(None);
            }
        }
        let mut parts = Vec::new();
        for g in self.groups.iter().filter(|g| g.how == How::Record) {
            parts.push(g.prepare(core, sounds, sharing)?);
        }
        let store = core.store.clone();
        self.task = Some(Task::start(move |signals| render(&parts, &store, signals)));
        Ok(None)
    }
}

struct Part {
    clips: Vec<PlanClip>,
    /// The new region, still without samples.
    played: Vec<PlanClip>,
    new: NewRecording,
}

impl Group {
    fn prepare(
        &self,
        core: &Core,
        sounds: &Sounds,
        sharing: &Sharing,
    ) -> Result<Part, SessionError> {
        let p = core.editor.project();
        let at_its_frame = |mut clip: PlanClip| {
            (clip.start, clip.end) = (self.frame(p, clip.start), self.frame(p, clip.end));
            clip
        };
        let mut clips = Vec::new();
        for ((span, whole), need) in self.parts.iter().zip(&self.needs) {
            let Some(clip) = audio_clip(p, sounds, whole, need) else {
                let c = p
                    .clip(span.clip)
                    .ok_or_else(|| SessionError::say(CHANGED))?;
                let missing = sounds.describe(sharing, &core.editor, c, span.file, None);
                return Err(SessionError::say(missing.message()));
            };
            // As many frames into it as in the song, also where it is stretched.
            let over = (self.frame(p, span.start) - self.frame(p, whole.start)) as u64;
            let first_frame = match span.reversed {
                true => clip.first_frame.saturating_sub(over),
                false => clip.first_frame + over,
            };
            clips.push(at_its_frame(clip_of(span, clip.samples, first_frame)));
        }
        let played = self.played.iter();
        let played = played.map(|s| at_its_frame(clip_of(s, [].into(), s.start_frame())));
        Ok(Part {
            clips,
            played: played.collect(),
            new: self.recording(p)?,
        })
    }
}

fn render(
    parts: &[Part],
    store: &Store,
    signals: &Signals,
) -> Result<Vec<(NewRecording, Sound)>, SessionError> {
    let failed = |error: MediaError| {
        let error = SessionError::from(error);
        SessionError::say(format!(
            "{error} Check the free space on the disk, then join again."
        ))
    };
    let mut written = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let progress = |f| signals.report((i as f32 + f) / parts.len() as f32);
        if !progress(0.) {
            return Err(SessionError::say(CANCELLED));
        }
        let mut samples = part.samples(progress)?;
        if !progress(1.) {
            return Err(SessionError::say(CANCELLED));
        }
        let pairs = samples.as_chunks::<2>().0;
        let frames = pairs.len();
        let mono = pairs.iter().all(|[a, b]| a.to_bits() == b.to_bits());
        let (wav, channels) = if mono {
            for frame in 0..frames {
                samples[frame] = samples[2 * frame];
            }
            (&samples[..frames], 1)
        } else {
            (samples.as_slice(), 2)
        };
        if !progress(1.) {
            return Err(SessionError::say(CANCELLED));
        }
        let file = TemporaryFile::new("wav");
        write_wav(file.path(), wav, SAMPLE_RATE, channels, Format::Float32).map_err(failed)?;
        if !progress(1.) {
            return Err(SessionError::say(CANCELLED));
        }
        if mono {
            // Expand backward to keep the mono samples that are still needed.
            for frame in (0..frames).rev() {
                let sample = samples[frame];
                samples[2 * frame..2 * frame + 2].fill(sample);
            }
        }
        let mut peaks = Peaks::new();
        peaks.append(&samples)?;
        let sound = Sound {
            samples: samples.into(),
            sample_rate: SAMPLE_RATE,
            peaks: peaks.into(),
        };
        written.push((file, part.new.clone(), sound));
    }
    let mut done = Vec::new();
    for (file, mut new, sound) in written {
        if !signals.report(1.) {
            return Err(SessionError::say(CANCELLED));
        }
        new.file = file_hash(store.put_file(file.path()).map_err(failed)?);
        done.push((new, sound));
    }
    Ok(done)
}

impl Part {
    /// What is heard of the old regions, divided by the level at which the new one will
    /// be played. So it sounds like them, whatever fades and crossings playback gives it.
    fn samples(&self, progress: impl Fn(f32) -> bool) -> Result<Vec<f32>, SessionError> {
        let length = self.new.frames as usize * 2;
        let mut samples = Vec::new();
        samples
            .try_reserve_exact(length)
            .map_err(|_| SessionError::say("There is not enough memory. Join fewer regions."))?;
        // One tick per frame, including across tempo changes in the song.
        let tempo = Bpm::new(187.5).expect("constant tempo").into();
        let whole = 0..self.new.frames as Ticks;
        let mixed = PlanClip::visit_region(&self.clips, &tempo, whole.clone(), |l, r| {
            samples.extend(l.iter().zip(r).flat_map(|(&a, &b)| [a, b]));
            progress(0.5 * samples.len() as f32 / length as f32)
        });
        if !mixed || samples.len() != length {
            return Err(SessionError::say(CANCELLED));
        }
        let mut rest = samples.as_chunks_mut::<2>().0.iter_mut();
        let adjusted = PlanClip::visit_region_levels(
            &self.played,
            &tempo,
            whole,
            self.new.frames,
            |levels| {
                for (&level, pair) in levels.iter().zip(rest.by_ref()) {
                    *pair = pair.map(|s| {
                        let sample = if level > 0. { s / level } else { 0. };
                        if sample.is_finite() { sample } else { 0. }
                    });
                }
                progress(1. - rest.len() as f32 / length as f32)
            },
        );
        if !adjusted {
            return Err(SessionError::say(CANCELLED));
        }
        Ok(samples)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_join_stops_when_cancelled_in_either_pass() {
        let part = Part {
            clips: Vec::new(),
            played: Vec::new(),
            new: NewRecording {
                file: FileHash([0; 32]),
                frames: 2049,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            },
        };
        for stop in [1, 3, 4, 6] {
            let blocks = std::cell::Cell::new(0);
            let result = part.samples(|_| {
                blocks.set(blocks.get() + 1);
                blocks.get() < stop
            });
            assert_eq!(result.unwrap_err().to_string(), CANCELLED);
            assert_eq!(blocks.get(), stop);
        }
    }
}
