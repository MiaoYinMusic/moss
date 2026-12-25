//! Join before the track's effects. Only the edit waits for every file to be ready.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use moss_audio_engine::{FRAME_EPSILON, Fade, PlanClip};
use moss_media_files::{Format, MediaError, Peaks, Sound, Store, write_wav};
use moss_project_model::{
    AudioSpan, Bpm, Clip, ClipId, EditError, Editor, FadeType, FileHash, NewRecording, Project,
    SAMPLE_RATE, TempoMap, Ticks, TrackId, TrackKind,
};

use super::bounce_in_place::same_region;
use super::{BounceResult, JobId};
use crate::playback_plan::{Need, audio_clip, need_of};
use crate::session::job_edit;
use crate::sharing::Sharing;
use crate::sounds::Sounds;
use crate::sounds::background_task::{Signals, Task};
use crate::sounds::shared_renders::silence_nonsense;
use crate::sounds::temporary_file::TemporaryFile;
use crate::state::{Core, file_hash, media_hash};
use crate::{AgentEdit, FileState, Job, JobKind, Session, SessionError};

const CHANGED: &str = "The regions changed. Join them again.";
const CANCELLED: &str = "The join was cancelled.";
const SELECT: &str = "Select at least two regions on each track.";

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
    spans: Vec<AudioSpan>,
    needs: Vec<Need>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    Join,
    Flatten,
    Record,
}

impl Session {
    pub fn join_regions(
        &mut self,
        ids: &[ClipId],
        by: Option<AgentEdit>,
    ) -> Result<Joined, SessionError> {
        let p = self.project();
        let mut tracks = BTreeMap::<_, Vec<_>>::new();
        for &id in ids {
            let c = p.clip(id).ok_or(EditError::NoSuchClip(id))?;
            tracks.entry(c.track).or_default().push(c);
        }
        if tracks.is_empty() {
            return Err(SessionError::say(SELECT));
        }
        let mut groups = Vec::new();
        for track in p.track_order() {
            let Some(clips) = tracks.remove(&track.id) else {
                continue;
            };
            let mut group = Group::new(&clips, &track.name, How::Join);
            if group.ids.len() < 2 {
                return Err(SessionError::say(SELECT));
            }
            if !self.editor().joins_at_once(&group.ids)? {
                group.how = How::Record;
            }
            groups.push(group);
        }
        self.start_join(groups, "Join Regions", by)
    }

    pub fn flatten_and_merge(
        &mut self,
        ids: &[ClipId],
        by: Option<AgentEdit>,
    ) -> Result<Joined, SessionError> {
        let p = self.project();
        let mut groups = Vec::new();
        let mut seen = BTreeSet::new();
        for &id in ids {
            let c = p.clip(id).ok_or(EditError::NoSuchClip(id))?;
            if c.chosen.is_none() || !seen.insert(id) {
                continue;
            }
            let whole = matches!(p.sections(c).as_slice(), [s]
                if s.start == c.source_start && s.end == c.source_end);
            let how = if c.kind == TrackKind::Instrument || whole {
                How::Flatten
            } else if c.muted {
                return Err(SessionError::say(
                    "Unmute the muted regions or leave them out before joining.",
                ));
            } else {
                How::Record
            };
            groups.push(Group::new(&[c], &c.name, how));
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
        let is_midi =
            |g: &Group| (self.project().track(g.track)).is_some_and(|t| t.kind != TrackKind::Audio);
        if groups.iter().any(is_midi) {
            return Err(SessionError::say(
                "This makes a new recording. Join the MIDI regions separately.",
            ));
        }
        for g in &mut groups {
            g.spans = g.render_spans(self.project());
            g.check_files(&self.core, &self.sounds, &self.sharing)?;
            if g.how == How::Record {
                g.needs = g.spans.iter().map(|s| need_of(self.project(), s)).collect();
            }
        }
        self.core.editor.preview(|e| {
            let tempo = e.project().tempo().clone();
            let files = groups
                .iter()
                .filter(|g| g.how == How::Record)
                .map(|g| recording(g.minimum(&tempo), 0));
            place(e, &groups, files).map(drop)
        })?;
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
        match g.how {
            How::Join => result.regions.push(editor.join_clips(&g.ids)?),
            How::Flatten => {
                let parts = editor.flatten_takes(&g.ids)?;
                editor.rename_clips(&parts, &g.name)?;
                result.regions.extend(parts);
            }
            How::Record => {
                let new = files.next().ok_or(EditError::Impossible(CHANGED))?;
                result.recordings.push(new.file);
                let id = editor.replace_with_recording(&g.ids, new, g.end, &g.name)?;
                result.regions.push(id);
            }
        }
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
            spans: Vec::new(),
            needs: Vec::new(),
        }
    }

    fn render_spans(&self, p: &Project) -> Vec<AudioSpan> {
        p.spans_to_join(self.track, |c| self.ids.binary_search(&c.id).is_ok(), false)
    }

    fn minimum(&self, tempo: &TempoMap) -> i64 {
        tempo.frames_between(self.start, self.end).ceil() as i64 + 1
    }

    fn check_files(
        &self,
        core: &Core,
        sounds: &Sounds,
        sharing: &Sharing,
    ) -> Result<(), SessionError> {
        if self.how != How::Record {
            return Ok(());
        }
        let mut checked = BTreeSet::new();
        for s in &self.spans {
            if !checked.insert(s.file) {
                continue;
            }
            let state = sounds.files.state(s.file);
            if state == FileState::Damaged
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

impl Request {
    fn check(&self, core: &Core, sounds: &Sounds, sharing: &Sharing) -> Result<(), SessionError> {
        let now = core.editor.project();
        if self.before.tempo() != now.tempo() {
            return Err(SessionError::say(CHANGED));
        }
        for g in &self.groups {
            if !g.ids.iter().all(|&id| same_region(&self.before, now, id))
                || g.spans != g.render_spans(now)
            {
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
    head: i64,
    end: i64,
    frames: i64,
}

impl Group {
    fn prepare(
        &self,
        core: &Core,
        sounds: &Sounds,
        sharing: &Sharing,
    ) -> Result<Part, SessionError> {
        let p = core.editor.project();
        let tempo = p.tempo();
        let frame = |tick| (tempo.frames_between(0, tick) + FRAME_EPSILON).floor() as i64;
        let origin = frame(self.start);
        let body = frame(self.end) - origin;
        let mut spans = self.spans.clone();
        let (before, after) = take_edges(&mut spans, self.start, self.end);
        let mut clips = Vec::new();
        for (span, need) in spans.iter().zip(&self.needs) {
            let Some(mut clip) = audio_clip(p, sounds, span, need) else {
                let c = p
                    .clip(span.clip)
                    .ok_or_else(|| SessionError::say(CHANGED))?;
                let missing = sounds.describe(sharing, &core.editor, c, span.file, None);
                return Err(SessionError::say(missing.message()));
            };
            clip.start = frame(clip.start) - origin;
            clip.end = frame(clip.end) - origin;
            clips.push(clip);
        }
        let (head, tail) = extend(&mut clips, body, before, after);
        Ok(Part {
            clips,
            head,
            end: head + body + tail,
            frames: head + (body + tail).max(self.minimum(tempo)),
        })
    }
}

// A crossing can run through several takes. Keep their seams inside the file.
fn take_edges(spans: &mut [AudioSpan], start: Ticks, end: Ticks) -> (i64, i64) {
    let (mut before, mut after) = (0, 0);
    if let Some(first) = spans.first()
        && first.start == start
        && first.cross_in != FadeType::Out
    {
        before = i64::from(first.fade_in_frames() / 2);
        for s in spans.iter_mut() {
            if s.cross_in == FadeType::Out || (s.start != start && s.fade_in_before_ms == 0.) {
                break;
            }
            s.cross_in = FadeType::Out;
            s.fade_in_ms = 0.;
            s.fade_in_before_ms = 0.;
        }
    }
    if let Some(last) = spans.last()
        && last.end == end
        && last.cross_out != FadeType::Out
    {
        after = i64::from(last.fade_out_frames().div_ceil(2));
        for s in spans.iter_mut().rev() {
            if s.cross_out == FadeType::Out || (s.end != end && s.fade_out_after_ms == 0.) {
                break;
            }
            s.cross_out = FadeType::Out;
            s.fade_out_ms = 0.;
            s.fade_out_after_ms = 0.;
        }
    }
    (before, after)
}

fn extend(clips: &mut [PlanClip], body: i64, before: i64, after: i64) -> (i64, i64) {
    // Leave room for a ten ms seam and a frame of rounding. A fade that was cut
    // in the middle goes on there.
    let (mut head, mut tail) = (0, 0);
    let room = |fade: Fade| match fade.frames {
        0 => i64::MAX,
        _ => i64::from(fade.beyond),
    };
    if let Some(c) = clips.first_mut()
        && c.start == 0
    {
        let length = (c.samples.len() / 2) as u64;
        let first = c.first_frame.min(length);
        let available = if c.reversed { length - first } else { first };
        head = (before + 481).min(available as i64).min(room(c.fade_in));
        c.first_frame = if c.reversed {
            first + head as u64
        } else {
            first - head as u64
        };
        c.start -= head;
        c.fade_in.beyond = c.fade_in.beyond.saturating_sub(head as u32);
    }
    if let Some(c) = clips.last_mut()
        && c.end == body
    {
        let length = (c.samples.len() / 2) as u64;
        let first = c.first_frame.min(length);
        let available = if c.reversed { first } else { length - first };
        let available = (available as i64 - (c.end - c.start)).max(0);
        tail = (after + 481).min(available).min(room(c.fade_out));
        c.end += tail;
        c.fade_out.beyond = c.fade_out.beyond.saturating_sub(tail as u32);
    }
    for c in clips {
        c.start += head;
        c.end += head;
    }
    (head, tail)
}

fn recording(frames: i64, head: i64) -> NewRecording {
    NewRecording {
        file: FileHash([0; 32]),
        frames: frames as u64,
        beat_zero: head,
        bpm: None,
        follow_tempo: false,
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
        let samples = part.samples(progress)?;
        let file = TemporaryFile::new("wav");
        let pairs = samples.as_chunks::<2>().0;
        if pairs.iter().all(|[a, b]| a.to_bits() == b.to_bits()) {
            let mono: Vec<_> = pairs.iter().map(|pair| pair[0]).collect();
            write_wav(file.path(), &mono, SAMPLE_RATE, 1, Format::Float32).map_err(failed)?;
        } else {
            write_wav(file.path(), &samples, SAMPLE_RATE, 2, Format::Float32).map_err(failed)?;
        }
        let mut peaks = Peaks::new();
        peaks.append(&samples)?;
        let sound = Sound {
            samples: samples.into(),
            sample_rate: SAMPLE_RATE,
            peaks: peaks.into(),
        };
        written.push((file, recording(part.frames, part.head), sound));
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
    fn samples(&self, progress: impl Fn(f32) -> bool) -> Result<Vec<f32>, SessionError> {
        // Two channels of four bytes, and a header.
        if self.frames > i64::from(u32::MAX) / 8 - 16 {
            return Err(SessionError::say(
                "The file would be too large. Join fewer regions.",
            ));
        }
        let length = self.frames as usize * 2;
        let mut samples = Vec::new();
        samples
            .try_reserve_exact(length)
            .map_err(|_| SessionError::say("There is not enough memory. Join fewer regions."))?;
        // One tick per frame, including across tempo changes in the song.
        let tempo = Bpm::new(187.5).expect("constant tempo").into();
        PlanClip::visit_region(&self.clips, &tempo, 0..self.end, |l, r| {
            samples.extend(l.iter().zip(r).flat_map(|(&a, &b)| [a, b]));
            progress(samples.len() as f32 / length as f32)
        });
        if samples.len() != self.end as usize * 2 {
            return Err(SessionError::say(CANCELLED));
        }
        samples.resize(length, 0.);
        silence_nonsense(&mut samples);
        Ok(samples)
    }
}
