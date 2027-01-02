//! The audio files of the project in memory.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use moss_media_files::{MediaError, Peaks, Sound, Store};
use moss_project_model::{
    ChangeId, Clip, FileHash, FlexMode, FlexPoint, PITCH_VERSION, PitchNote, Project, SourceId,
    TrackKind,
};
use moss_time_stretch::{Method, Point, Transient};

use super::FileState;
use super::background_task::Task;
use crate::playback_plan::{Need, Part, Samples, Shape, ShapeKey as Key};
use crate::state::{Core, file_hash, media_hash};
use crate::{Job, JobKind, SAMPLE_RATE, SessionError};

/// How many files are read at the same time.
const READERS: usize = 3;

/// How often to look whether a missing file has come, for example because
/// somebody has put it back by hand.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// What a file is that lies on the disk, and what one is that Moss has tried to read in vain.
/// Where it can read none, that is known before, and nobody can tell which of them are damaged.
const ON_DISK: FileState = or_unsupported(FileState::OnDisk);
const UNREADABLE: FileState = or_unsupported(FileState::Damaged);

const fn or_unsupported(state: FileState) -> FileState {
    match moss_media_files::CANNOT_READ {
        Some(reason) => FileState::Unsupported(reason),
        None => state,
    }
}

/// Sounds that nothing plays any more stay this long, because an undo may bring
/// them back: 22 minutes in stereo.
const MOST_UNUSED_BYTES: usize = 500_000_000;
const BYTES_PER_FRAME: u64 = size_of::<[f32; 2]>() as u64;

const REST: Duration = Duration::from_millis(300);
const KEEP: Duration = Duration::from_secs(5);
const STRETCHERS: usize = 2;

// Amortize thread startup and the wait for the next session tick over short cuts.
const BATCH: usize = 32;

#[cfg(target_os = "macos")]
fn physical_memory() -> Option<u64> {
    let mut bytes = 0_u64;
    let mut size = size_of::<u64>();
    // SAFETY: read one u64 into a buffer of that size without setting a new value.
    let result = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut bytes).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (result == 0 && size == size_of::<u64>() && bytes > 0).then_some(bytes)
}

#[cfg(not(target_os = "macos"))]
fn physical_memory() -> Option<u64> {
    None
}

/// `None` if the file plays as it is.
fn key(file: FileHash, shape: &Shape) -> Option<Key> {
    let is_bent = shape.pitch.active() || shape.flex.is_some() || !is_natural(shape.speed);
    is_bent.then(|| shape.key(file))
}

fn is_natural(speed: f64) -> bool {
    (1.0 - 1e-9..=1.0 + 1e-9).contains(&speed)
}

/// What the audio editor wants to know about a file.
#[derive(Debug)]
pub struct Analysis {
    pub transients: Vec<Transient>,
    /// The mode that suits this sound.
    pub mode: FlexMode,
}

impl Analysis {
    /// Where the attacks of the whole file begin for this region, and how strong they are.
    pub fn hits_for(
        &self,
        project: &Project,
        clip: &Clip,
    ) -> impl Iterator<Item = (i64, f64)> + use<'_> {
        // With Flex off, the markers stay, but the region plays from and to where they put its edges.
        let is_off = (project.track(clip.track)).is_some_and(|track| track.flex.is_none());
        let edges = project.flex_edges(clip).map(|(first, last)| {
            let played = |edge: FlexPoint| if is_off { edge.heard_at } else { edge.frame };
            [first.frame, last.frame, played(first), played(last)]
        });
        let edges = edges.unwrap_or_default();
        let hits = self.transients.iter();
        hits.map(move |hit| (hit.place_between(&edges), f64::from(hit.strength)))
    }
}

enum Stretch {
    Waiting(Instant),
    Working,
    Failed,
}

struct Ready {
    part: Part,
    data: Arc<[f32]>,
    last: Instant,
}

struct Batch {
    parts: Vec<(Key, Part)>,
    task: Task<Vec<Option<Arc<[f32]>>>>,
    cancelled: bool,
}

struct Work {
    detected: Option<Arc<Detected>>,
    key: Key,
    part: Part,
    input: Arc<[f32]>,
}

impl Batch {
    fn start(work: Vec<Work>) -> Self {
        let parts = work.iter().map(|w| (w.key.clone(), w.part)).collect();
        let task = Task::start(move |signals| {
            let count = work.len() as f32;
            let mut results = Vec::with_capacity(work.len());
            for (i, item) in work.into_iter().enumerate() {
                let report = |p| signals.report((i as f32 + p) / count);
                if !report(0.) {
                    break;
                }
                results.push(item.run(report));
            }
            Ok(results)
        });
        Self {
            parts,
            task,
            cancelled: false,
        }
    }
}

impl Work {
    fn run(mut self, mut progress: impl FnMut(f32) -> bool) -> Option<Arc<[f32]>> {
        let pitch = &self.key.pitch;
        let mut done = 0.;
        if !pitch.notes.is_empty() {
            self.input = self
                .detected
                .as_ref()?
                .tuned(&self.input, &pitch.notes, |p| progress(0.4 * p))?;
            done = 0.4;
        }
        let shift = f32::from(pitch.transpose) + f32::from(pitch.fine_tune) / 100.;
        if shift != 0. {
            self.input =
                moss_time_stretch::transpose(&self.input, shift, |p| progress(done + 0.3 * p))?;
            done += 0.3;
        }
        let report = |p| progress(done + (1. - done) * p);
        let speed = f64::from_bits(self.key.speed);
        if is_natural(speed) && self.key.flex.as_ref().is_none_or(|(_, m)| m.is_empty()) {
            let kept = self.part;
            if kept.start == 0 && kept.end == self.input.len() / 2 {
                return Some(self.input);
            }
            return Some(self.input.get(2 * kept.start..2 * kept.end)?.into());
        }
        let Some((mode, map)) = self.key.flex else {
            return moss_time_stretch::stretch(&self.input, speed, report);
        };
        let Part { start, end } = self.part.surroundings(self.input.len() / 2);
        let output = |frame: usize| map.output_frame(frame as f64).round() as usize;
        let origin = output(start);
        let points: Vec<_> = map
            .points()
            .iter()
            .map(|p| Point {
                frame: p.frame - start as i64,
                heard_at: p.heard_at - origin as i64,
            })
            .collect();
        let input = &self.input[2 * start..2 * end];
        if map.changes_tempo() {
            // warp_at keeps the input length. Give a slower performance room
            // to finish, then keep precisely the new duration.
            let frames = output(end) - origin;
            let size = frames.checked_mul(2)?;
            let mut padded = Vec::new();
            let input = if size > input.len() {
                padded.try_reserve_exact(size).ok()?;
                padded.extend_from_slice(input);
                padded.resize(size, 0.);
                &padded
            } else {
                input
            };
            let data =
                moss_time_stretch::warp_at(input, &points, start, speed, method(mode), report)?;
            let at = |frame| 2 * (output(frame) - origin);
            let kept = at(self.part.start)..at(self.part.end);
            return Some(if data.len() == kept.len() {
                data
            } else {
                data.get(kept)?.into()
            });
        }
        let all = moss_time_stretch::warp_at(input, &points, start, speed, method(mode), report)?;
        let place = |frame: usize| (frame as f64 / speed).round() as usize;
        let at = |frame| (2 * (place(frame) - place(start))).min(all.len());
        let kept = at(self.part.start)..at(self.part.end);
        Some(match kept.len() == all.len() {
            true => all,
            false => all[kept].into(),
        })
    }
}

#[derive(Default)]
pub(super) struct Files {
    files: BTreeMap<FileHash, File>,
    /// What was in the store when the project was opened, and has arrived since. To
    /// ask the store about one file takes as long as reading its whole folder.
    here: BTreeSet<FileHash>,
    /// Of those, the ones that an overview could not be made of.
    unreadable: BTreeSet<FileHash>,
    /// The rows in view and the selected file, in the order in which they are wanted.
    pub shown: Vec<FileHash>,
    /// What the plan wants, the next to be heard first.
    wanted: Vec<FileHash>,
    memory_limit: Option<u64>,
    memory_checked_in: Option<ChangeId>,
    warned_about_memory: BTreeSet<ChangeId>,
    /// What somebody listens to, if the song does not need it. Nothing waits for it.
    listened: Option<FileHash>,
    /// Counts the changes of these two.
    generation: u64,
    /// Looks for the missing ones.
    search: Option<Task<Vec<FileHash>>>,
    search_at: Option<Instant>,
    // A larger part can be in flight while the current one still plays.
    ready: BTreeMap<Key, Ready>,
    stretches: BTreeMap<Key, Stretch>,
    batches: Vec<Batch>,
    progress: Option<f32>,
    analyses: Vec<(FileHash, Task<Findings>)>,
    requests: BTreeSet<FileHash>,
}

struct File {
    content: Content,
    /// The song has not needed it since it was read.
    is_unanalysed: bool,
    /// Once it has been made.
    analysis: Option<Arc<Analysis>>,
    detected: Option<Arc<Detected>>,
    /// The last generation that wanted it.
    wanted_in: u64,
}

enum Content {
    /// `None` if the store does not have it.
    Loading(Task<Option<Sound>>, String),
    Ready(Sound),
    Missing,
    Damaged,
}

impl Files {
    pub fn open(store: &Store) -> Self {
        let mut files = Self {
            memory_limit: physical_memory(),
            ..Self::default()
        };
        files.look_into(store);
        files
    }

    /// Remembers what the store has.
    fn look_into(&mut self, store: &Store) {
        let files = store.list().unwrap_or_default();
        self.here = files.into_iter().map(file_hash).collect();
        self.unreadable.clear();
    }

    /// The song's waveforms need whole recordings, including muted and unused takes.
    pub fn check_recording_memory(&mut self, core: &mut Core, has_edits: bool) {
        let Some(limit) = self.memory_limit else {
            return;
        };
        let alternative = core.editor.alternative();
        let was_checked = self.memory_checked_in.replace(alternative) == Some(alternative);
        if (was_checked && !has_edits) || self.warned_about_memory.contains(&alternative) {
            return;
        }
        let project = core.editor.project();
        let mut files = BTreeSet::new();
        let remaining = project
            .clips()
            .filter(|clip| clip.kind == TrackKind::Audio)
            .flat_map(|clip| project.recordings_of(clip))
            .filter(|recording| files.insert(recording.file))
            .try_fold(limit, |bytes, recording| {
                bytes.checked_sub(recording.frames.checked_mul(BYTES_PER_FRAME)?)
            });
        if remaining.is_none() {
            self.warned_about_memory.insert(alternative);
            core.notice(
                "The recordings in this project need more memory than this computer has. \
                 Split the project into smaller projects.",
            );
        }
    }

    /// Loads what is wanted. Returns what is there now.
    pub fn tick(
        &mut self,
        core: &mut Core,
        needs: impl Iterator<Item = Need>,
        arrived: &[FileHash],
    ) -> Vec<FileHash> {
        let mut seen = BTreeSet::new();
        let mut wanted = Vec::new();
        let mut speeds = Vec::new();
        for need in needs {
            if seen.insert(need.file) {
                wanted.push(need.file);
            }
            if !need.shape.pitch.notes.is_empty() {
                self.request_pitch(need.file);
            }
            if let Some(key) = key(need.file, &need.shape) {
                speeds.push((key, need.shape.part));
            }
        }
        for &file in &self.requests {
            if seen.insert(file) {
                wanted.push(file);
            }
        }
        let listened = core.preview.file().filter(|file| !wanted.contains(file));
        if wanted != self.wanted || listened != self.listened {
            self.listened = listened;
            self.wanted = wanted;
            self.generation += 1;
            self.forget_unwanted();
        }
        self.look_for(arrived.iter().copied());
        self.search(core);
        let mut come = self.collect(core);
        self.analyse_wanted();
        self.collect_analyses(core);
        self.load(core);
        self.stretch(core, &speeds, Instant::now(), &mut come);
        come
    }

    /// What is being read is in another folder now.
    pub fn store_changed(&mut self, store: &Store) {
        self.look_into(store);
        self.search = None;
        let here = &self.here;
        (self.files).retain(|file, found| match found.content {
            Content::Loading(..) => false,
            Content::Missing => !here.contains(file),
            _ => true,
        });
    }

    fn forget_unwanted(&mut self) {
        let generation = self.generation;
        for file in self.wanted.iter().chain(&self.listened) {
            if let Some(file) = self.files.get_mut(file) {
                file.wanted_in = generation;
            }
        }
        // What is being loaded for nothing is in the way of what is needed.
        self.files.retain(|_, file| {
            file.wanted_in == generation || !matches!(file.content, Content::Loading(..))
        });
        let size = |file: &File| match &file.content {
            Content::Ready(sound) => size_of_val(&*sound.samples),
            _ => 0,
        };
        let mut unused: Vec<_> = (self.files.iter())
            .filter(|(_, file)| file.wanted_in != generation)
            .map(|(hash, file)| (file.wanted_in, *hash, size(file)))
            .collect();
        unused.sort_unstable();
        let mut bytes: usize = unused.iter().map(|(.., size)| size).sum();
        for (_, hash, size) in unused {
            if bytes <= MOST_UNUSED_BYTES {
                break;
            }
            self.files.remove(&hash);
            bytes -= size;
        }
    }

    /// Remember files found on disk even if nothing needs them by the next read.
    fn look_for(&mut self, files: impl Iterator<Item = FileHash>) {
        for file in files {
            self.here.insert(file);
            self.unreadable.remove(&file);
            // A pending read may have looked before the file was there.
            if let Some(found) = self.files.get(&file)
                && !matches!(found.content, Content::Ready(_))
            {
                self.files.remove(&file);
            }
        }
    }

    /// Finds what was put into the folder by hand: what the song misses and the rows in view.
    fn search(&mut self, core: &mut Core) {
        if let Some(search) = &self.search {
            if let Some(found) = search.poll() {
                self.search = None;
                let found = found.unwrap_or_default();
                core.changed.files.extend(&found);
                self.look_for(found.into_iter());
            }
            return;
        }
        let now = Instant::now();
        let rows = self.shown.iter().filter(|file| !self.here.contains(file));
        let missing: BTreeSet<_> = self.missing().chain(rows.copied()).collect();
        if missing.is_empty() {
            self.search_at = None;
        } else if *self.search_at.get_or_insert(now + LOOK_AGAIN) <= now {
            self.search_at = None;
            let store = core.store.clone();
            self.search = Some(Task::start(move |_| {
                let there = store.list()?.into_iter().map(file_hash);
                Ok(there.filter(|file| missing.contains(file)).collect())
            }));
        }
    }

    fn collect(&mut self, core: &mut Core) -> Vec<FileHash> {
        let mut come = Vec::new();
        for (hash, file) in &mut self.files {
            let Content::Loading(task, _) = &file.content else {
                continue;
            };
            let Some(result) = task.poll() else {
                continue;
            };
            core.changed.files.insert(*hash);
            file.content = match result {
                Ok(Some(sound)) => {
                    come.push(*hash);
                    self.here.insert(*hash);
                    file.is_unanalysed = true;
                    Content::Ready(sound)
                }
                Ok(None) => {
                    // Somebody has deleted it since the folder was read.
                    self.here.remove(hash);
                    Content::Missing
                }
                Err(error) => {
                    let name = name_of(core.editor.project(), *hash);
                    core.notice(format!("“{name}” is silent. {error}"));
                    Content::Damaged
                }
            };
        }
        come
    }

    /// An analysis holds the samples. Those of a file that somebody only listens to should
    /// go again, however long it takes.
    fn analyse_wanted(&mut self) {
        for hash in &self.wanted {
            if let Some(file) = self.files.get_mut(hash)
                && file.is_unanalysed
                && let Content::Ready(sound) = &file.content
            {
                file.is_unanalysed = false;
                self.analyses
                    .push((*hash, analyse(sound, None, self.requests.contains(hash))));
            }
        }
    }

    /// How many files are being read.
    pub fn readers(&self) -> usize {
        let is_loading = |file: &&File| matches!(file.content, Content::Loading(..));
        self.files.values().filter(is_loading).count()
    }

    fn load(&mut self, core: &mut Core) {
        let busy = self.readers();
        // Somebody waits for the one to listen to.
        let next: Vec<_> = (self.listened.iter().chain(&self.wanted))
            .filter(|file| !self.files.contains_key(file))
            .take(READERS.saturating_sub(busy))
            .copied()
            .collect();
        for hash in next {
            let store = core.store.clone();
            let task = Task::start(move |signals| {
                let Some(path) = store.path(&media_hash(hash)) else {
                    return Ok(None);
                };
                let sound = Sound::load(path, SAMPLE_RATE, |done| signals.report(done as f32));
                match sound {
                    Ok(sound) => Ok(Some(sound)),
                    // Taken away just now.
                    Err(MediaError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                        Ok(None)
                    }
                    Err(error) => Err(SessionError::from(error)),
                }
            });
            let name = name_of(core.editor.project(), hash);
            core.changed.files.insert(hash);
            let file = File {
                content: Content::Loading(task, name),
                is_unanalysed: false,
                analysis: None,
                detected: None,
                wanted_in: self.generation,
            };
            self.files.insert(hash, file);
        }
    }

    /// Puts a file there that is in memory already.
    pub fn insert(&mut self, hash: FileHash, sound: Sound) {
        self.here.insert(hash);
        self.analyses
            .push((hash, analyse(&sound, None, self.requests.contains(&hash))));
        let file = File {
            content: Content::Ready(sound),
            is_unanalysed: false,
            analysis: None,
            detected: None,
            wanted_in: self.generation,
        };
        self.files.insert(hash, file);
    }

    pub fn request_pitch(&mut self, hash: FileHash) {
        if self.files.get(&hash).is_none_or(|f| f.detected.is_none()) {
            self.requests.insert(hash);
        }
    }

    pub fn pitches(
        &self,
        project: &Project,
        hash: FileHash,
        source: Option<SourceId>,
    ) -> Option<Pitches> {
        let detected = self.files.get(&hash)?.detected.as_ref()?;
        let mut notes = source.map_or_else(
            || detected.notes.clone(),
            |s| project.pitch_notes(s, &detected.notes),
        );
        for n in &mut notes {
            n.level = detected.level(n.from, n.to);
        }
        Some(Pitches {
            source,
            notes,
            curve: detected.curve.clone(),
            version: PITCH_VERSION,
        })
    }

    fn collect_analyses(&mut self, core: &mut Core) {
        self.analyses.retain(|(hash, task)| {
            let Some(file) = self.files.get_mut(hash) else {
                return false;
            };
            let Some(result) = task.poll() else {
                return true;
            };
            match result {
                Ok((analysis, pitch)) => {
                    file.analysis = Some(analysis);
                    if let Some(pitch) = pitch {
                        file.detected = Some(Arc::new(pitch));
                        self.requests.remove(hash);
                    }
                }
                Err(error) => {
                    self.requests.remove(hash);
                    core.notice(error.to_string());
                }
            }
            core.changed.files.insert(*hash);
            false
        });
        for hash in &self.requests {
            if self.analyses.len() >= READERS {
                break;
            }
            if let Some(File {
                content: Content::Ready(sound),
                analysis: Some(analysis),
                detected: None,
                ..
            }) = self.files.get(hash)
                && !self.analyses.iter().any(|(f, _)| f == hash)
            {
                self.analyses
                    .push((*hash, analyse(sound, Some(analysis.clone()), true)));
            }
        }
    }

    /// Wanted, but not in the store. The most urgent first.
    pub fn missing(&self) -> impl Iterator<Item = FileHash> {
        let is_missing = |file: &&FileHash| {
            let found = self.files.get(file);
            found.is_some_and(|file| matches!(file.content, Content::Missing))
        };
        self.wanted.iter().filter(is_missing).copied()
    }

    fn stretch(
        &mut self,
        core: &mut Core,
        speeds: &[(Key, Part)],
        now: Instant,
        come: &mut Vec<FileHash>,
    ) {
        // The bounce may be reading a different plan than the one playing.
        // Combine their ranges without losing the bounce's place in line.
        let mut wanted = BTreeMap::new();
        let mut order = Vec::new();
        for (key, part) in speeds {
            let Some(sound) = self.sound(key.file) else {
                continue;
            };
            let part = part.padded(sound.samples.len() / 2);
            wanted
                .entry(key)
                .and_modify(|range: &mut Part| range.include(part))
                .or_insert_with(|| {
                    order.push(key);
                    part
                });
        }
        self.collect_stretches(core, &wanted, now, come);
        let mut work = Vec::new();
        let mut done = 0;
        for key in order {
            let part = wanted[key];
            if let Some(ready) = self.ready.get_mut(key) {
                ready.last = now;
                if ready.part.covers(part) {
                    done += 1;
                    continue;
                }
            }
            let immediate = self.keep_stand_in(key, part, now);
            let state = self
                .stretches
                .entry(key.clone())
                .or_insert(Stretch::Waiting(now));
            let Stretch::Waiting(since) = state else {
                done += usize::from(matches!(state, Stretch::Failed));
                continue;
            };
            if !immediate && now.duration_since(*since) < REST {
                continue;
            }
            // A long render should neither hold up the preceding cuts nor
            // keep a batch of other renders alive behind it.
            let short = key.flex.is_some() && part.end - part.start <= 4 * SAMPLE_RATE as usize;
            if !short && !work.is_empty() {
                self.batches.push(Batch::start(std::mem::take(&mut work)));
            }
            if self.batches.len() == STRETCHERS {
                continue;
            }
            if let Some(sound) = self.sound(key.file) {
                let detected = self.files.get(&key.file).and_then(|f| f.detected.clone());
                if !key.pitch.notes.is_empty() && detected.is_none() {
                    continue;
                }
                work.push(Work {
                    detected,
                    key: key.clone(),
                    part,
                    input: sound.samples.clone(),
                });
                self.stretches.insert(key.clone(), Stretch::Working);
            }
            if !short || work.len() == BATCH {
                self.batches.push(Batch::start(std::mem::take(&mut work)));
            }
        }
        if !work.is_empty() {
            self.batches.push(Batch::start(work));
        }
        let total = wanted.len();
        self.progress = (done < total).then(|| {
            let partial: f32 = self
                .batches
                .iter()
                .filter(|b| !b.cancelled)
                .map(|b| b.task.progress() * b.parts.len() as f32)
                .sum();
            ((done as f32 + partial) / total as f32).min(1.)
        });
        self.evict_stretches(now);
    }

    /// Tempo drags visit many speeds. Marker edits arrive on release, so
    /// at a known tempo the worker can start straight away.
    fn keep_stand_in(&mut self, key: &Key, part: Part, now: Instant) -> bool {
        let old = self.nearest(key, part).map(|(old, _)| old.clone());
        if let Some(ready) = old.as_ref().and_then(|old| self.ready.get_mut(old)) {
            ready.last = now;
        }
        key.pitch.active()
            || key.flex.is_some()
                && (is_natural(f64::from_bits(key.speed))
                    || self.ready.contains_key(key)
                    || old.is_some_and(|old| old.speed == key.speed))
    }

    fn evict_stretches(&mut self, now: Instant) {
        let mut unused = Vec::new();
        self.ready.retain(|key, ready| {
            if ready.last == now {
                return true;
            }
            if now.duration_since(ready.last) >= KEEP {
                return false;
            }
            unused.push((ready.last, key.clone(), size_of_val(&*ready.data)));
            true
        });
        unused.sort_unstable();
        let mut bytes = 0;
        for (_, key, size) in unused.into_iter().rev() {
            bytes += size;
            if bytes > MOST_UNUSED_BYTES {
                self.ready.remove(&key);
            }
        }
    }

    /// Whether it is on this computer.
    pub fn is_here(&self, hash: FileHash) -> bool {
        self.here.contains(&hash)
    }

    /// Whether it is worth the try to look at it.
    pub fn is_readable(&self, file: FileHash) -> bool {
        self.here.contains(&file) && !self.unreadable.contains(&file)
    }

    /// Looking at it has shown that it is not there any more, or that it is damaged.
    pub fn is_bad(&mut self, file: FileHash, is_there: bool) {
        match is_there {
            true => self.unreadable.insert(file),
            false => self.here.remove(&file),
        };
    }

    /// Something has been written into the store.
    pub fn add_to_store(&mut self, file: FileHash) {
        self.look_for([file].into_iter());
    }

    fn collect_stretches(
        &mut self,
        core: &mut Core,
        wanted: &BTreeMap<&Key, Part>,
        now: Instant,
        come: &mut Vec<FileHash>,
    ) {
        self.stretches
            .retain(|key, state| wanted.contains_key(key) || matches!(state, Stretch::Working));
        let mut reported = BTreeSet::new();
        self.batches.retain_mut(|batch| {
            // The user may have dragged farther or back again before the
            // worker finished. Never replace a good part with a stale one.
            let useful = |key: &Key, part: Part, ready: Option<&Ready>| {
                wanted.get(key).is_some_and(|&want| {
                    part.covers(want) && !ready.is_some_and(|old| old.part.covers(want))
                })
            };
            let needed = |(key, part): &(Key, Part)| useful(key, *part, self.ready.get(key));
            if !batch.parts.iter().any(needed) {
                batch.task.cancel();
                batch.cancelled = true;
            }
            // A cancelled worker counts until it has actually stopped.
            let Some(result) = batch.task.poll() else {
                return true;
            };
            let mut rendered = result.unwrap_or_default().into_iter();
            for (key, part) in batch.parts.drain(..) {
                let data = rendered.next().flatten();
                self.stretches.remove(&key);
                if batch.cancelled || !useful(&key, part, self.ready.get(&key)) {
                    continue;
                }
                if let Some(data) = data {
                    come.push(key.file);
                    self.ready.insert(
                        key,
                        Ready {
                            part,
                            data,
                            last: now,
                        },
                    );
                } else {
                    if reported.insert(key.file) {
                        let name = name_of(core.editor.project(), key.file);
                        let plays = match key.flex {
                            Some(_) => format!("“{name}” plays without its flex markers."),
                            None => format!("“{name}” plays at its original tempo."),
                        };
                        let advice = "Moss could not stretch this audio. Choose a tempo between \
                            a quarter and four times the original tempo, or try again.";
                        core.notice(format!("{plays} {advice}"));
                    }
                    self.stretches.insert(key, Stretch::Failed);
                }
            }
            false
        });
    }

    /// A missing file is reported by the bounce. A loaded file must be
    /// playing at the requested speed before it can go into the mix.
    pub fn is_settled(&self, needs: &[Need]) -> Result<bool, SessionError> {
        for need in needs {
            let sound = match self.files.get(&need.file).map(|file| &file.content) {
                None | Some(Content::Loading(..)) => return Ok(false),
                Some(Content::Missing | Content::Damaged) => continue,
                Some(Content::Ready(sound)) => sound,
            };
            let Some(key) = key(need.file, &need.shape) else {
                continue;
            };
            let part = need.shape.part.padded(sound.samples.len() / 2);
            if self.ready.get(&key).is_some_and(|r| r.part.covers(part)) {
                continue;
            }
            if matches!(self.stretches.get(&key), Some(Stretch::Failed)) {
                return Err(SessionError::say(
                    "Moss could not stretch the audio. Restore the original tempo or turn off \
                     Follow Tempo and try again.",
                ));
            }
            return Ok(false);
        }
        Ok(true)
    }

    pub fn samples(&self, hash: FileHash, shape: &Shape) -> Option<Samples> {
        let sound = self.sound(hash)?;
        if let Some(key) = key(hash, shape)
            && let Some((old, ready)) =
                self.nearest(&key, shape.part.padded(sound.samples.len() / 2))
        {
            return Some(Samples {
                data: ready.data.clone(),
                map: old.flex.as_ref().map(|(_, map)| map.clone()),
                start: ready.part.start,
                speed: f64::from_bits(old.speed),
            });
        }
        Some(Samples {
            data: sound.samples.clone(),
            map: None,
            start: 0,
            speed: 1.0,
        })
    }

    /// Try the same markers at another tempo first. For an edit, favour
    /// the most recent sound that has the most markers in common.
    fn nearest(&self, key: &Key, part: Part) -> Option<(&Key, &Ready)> {
        if let Some((key, ready)) = self.ready.get_key_value(key)
            && ready.part.covers(part)
        {
            return Some((key, ready));
        }
        if key.flex.is_none() && !key.pitch.active() {
            return None;
        }
        let wanted = key.flex.as_ref().map(|(_, map)| map);
        // Marker lists sort by file position. Bound the search on either
        // side so a thousand pending cuts don't each scan a thousand maps.
        let before = self.ready.range(..key).rev().take(8);
        let after = self.ready.range(key..).take(8);
        let plain = Key {
            pitch: Default::default(),
            file: key.file,
            flex: None,
            speed: key.speed,
        };
        let others = before.chain(after).chain(self.ready.get_key_value(&plain));
        let candidates = others.filter_map(|(other, ready)| {
            if other.file != key.file || !ready.part.covers(part) {
                return None;
            }
            let same_map = other.flex == key.flex;
            if !same_map && other.speed != key.speed {
                return None;
            }
            let common = other.flex.as_ref().map_or(0, |(_, map)| {
                let mut points = map.points().iter().peekable();
                wanted
                    .map_or(&[][..], |map| map.points())
                    .iter()
                    .filter(|p| {
                        while points.next_if(|other| other < p).is_some() {}
                        points.next_if_eq(p).is_some()
                    })
                    .count()
            });
            Some(((same_map, common, ready.last), other, ready))
        });
        candidates
            .max_by_key(|(rank, ..)| *rank)
            .map(|(.., key, ready)| (key, ready))
    }

    pub fn analysis(&self, hash: FileHash) -> Option<Arc<Analysis>> {
        self.files.get(&hash)?.analysis.clone()
    }

    pub fn peaks(&self, hash: FileHash) -> Option<Arc<Peaks>> {
        Some(self.sound(hash)?.peaks.clone())
    }

    pub fn all_peaks(&self) -> impl Iterator<Item = (FileHash, Arc<Peaks>)> {
        let hashes = self.files.keys();
        hashes.filter_map(|hash| Some((*hash, self.peaks(*hash)?)))
    }

    pub fn samples_for(
        &self,
        sounds: impl IntoIterator<Item = moss_project_model::Sound>,
    ) -> Vec<moss_instruments::Sample> {
        sounds
            .into_iter()
            .filter_map(|it| Some((it, self.sound(it.zone.file)?.samples.clone())))
            .collect()
    }

    pub fn sound(&self, hash: FileHash) -> Option<&Sound> {
        match &self.files.get(&hash)?.content {
            Content::Ready(sound) => Some(sound),
            _ => None,
        }
    }

    pub fn state(&self, hash: FileHash) -> FileState {
        match self.files.get(&hash).map(|file| &file.content) {
            Some(Content::Loading(task, _)) => FileState::Loading(task.progress()),
            Some(Content::Ready(_)) => FileState::Ready,
            Some(Content::Damaged) => UNREADABLE,
            Some(Content::Missing) => FileState::Missing,
            // It waits for its turn.
            None if self.wanted.contains(&hash) || self.listened == Some(hash) => {
                FileState::Loading(0.0)
            }
            None if self.unreadable.contains(&hash) => UNREADABLE,
            None if self.is_here(hash) => ON_DISK,
            None => FileState::Missing,
        }
    }

    pub fn jobs(&self) -> impl Iterator<Item = Job> {
        self.files
            .values()
            .filter_map(|file| match &file.content {
                Content::Loading(task, name) => Some(Job {
                    kind: JobKind::Loading,
                    name: name.clone(),
                    fraction: Some(task.progress()),
                }),
                _ => None,
            })
            .chain(self.progress.map(|fraction| Job {
                kind: JobKind::Rendering,
                name: "Stretched Audio".into(),
                fraction: Some(fraction),
            }))
    }
}

/// A recording-specific view of file analysis. Curve samples are cents at
/// 5 ms intervals, with NaN in unvoiced passages.
#[derive(Clone, Debug)]
pub struct Pitches {
    pub source: Option<SourceId>,
    pub notes: Vec<PitchNote>,
    pub curve: Arc<[f32]>,
    pub version: u8,
}

struct Phrase {
    notes: Vec<PitchNote>,
    audio: Arc<[f32]>,
}

struct Detected {
    // Shared only between render workers. One recent version per phrase.
    phrases: Mutex<BTreeMap<usize, Phrase>>,
    notes: Vec<PitchNote>,
    curve: Arc<[f32]>,
    energy: Vec<f64>,
}
impl Detected {
    /// Pulse detection uses the whole voiced run. Cut only in
    /// unvoiced gaps of at least 100 ms and never
    /// through a joined note. Boundaries are on the detector's clock.
    fn tuned(
        &self,
        input: &[f32],
        notes: &[PitchNote],
        mut progress: impl FnMut(f32) -> bool,
    ) -> Option<Arc<[f32]>> {
        let hop = moss_time_stretch::HOP;
        let frames = input.len() / 2;
        let mut out: Arc<[f32]> = input.into();
        let data = Arc::get_mut(&mut out)?;
        let mut start = 0;
        let mut gap = 0;
        let mut pending = notes;
        for i in 0..=self.curve.len() {
            let end = if i == self.curve.len() {
                frames
            } else if self.curve[i].is_nan() {
                gap += 1;
                continue;
            } else {
                let silence = std::mem::take(&mut gap);
                if silence < 20 {
                    continue;
                }
                (i - silence / 2) * hop
            };
            let count = pending.partition_point(|n| n.to <= end as u64);
            if pending.get(count).is_some_and(|n| n.from < end as u64) {
                continue;
            }
            let (part, rest) = pending.split_at(count);
            if !part.is_empty() {
                if !progress(start as f32 / frames as f32) {
                    return None;
                }
                let range = 2 * start..2 * end;
                let audio = self.tune_phrase(input, start, end, part, |p| {
                    progress((start as f32 + p * (end - start) as f32) / frames as f32)
                })?;
                data[range].copy_from_slice(&audio);
            }
            pending = rest;
            if pending.is_empty() {
                break;
            }
            start = end;
        }
        (pending.is_empty() && progress(1.)).then_some(out)
    }

    fn tune_phrase(
        &self,
        input: &[f32],
        start: usize,
        end: usize,
        notes: &[PitchNote],
        progress: impl FnMut(f32) -> bool,
    ) -> Option<Arc<[f32]>> {
        if let Some(phrase) = self.phrases.lock().ok()?.get(&start)
            && phrase.notes == notes
            && phrase.audio.len() == 2 * (end - start)
        {
            return Some(phrase.audio.clone());
        }
        // Do the signal processing outside the cache lock.
        let hop = moss_time_stretch::HOP;
        let tunes: Vec<_> = notes
            .iter()
            .map(|n| moss_time_stretch::Tune {
                from: n.from - start as u64,
                to: n.to - start as u64,
                shift: n.shift as f32,
                drift_in: n.drift_in as f32,
                drift_out: n.drift_out as f32,
                vibrato: n.vibrato as f32 / 100.,
                gain: n.gain as f32 / 10.,
                formant: n.formant as f32,
            })
            .collect();
        let sound = moss_time_stretch::tune(
            &input[2 * start..2 * end],
            &self.curve[start / hop..end / hop],
            &tunes,
            progress,
        )?;
        let mut phrases = self.phrases.lock().ok()?;
        phrases.retain(|&at, old| at >= end || at + old.audio.len() / 2 <= start);
        phrases.insert(
            start,
            Phrase {
                notes: notes.to_vec(),
                audio: sound.clone(),
            },
        );
        Some(sound)
    }

    fn level(&self, from: u64, to: u64) -> i32 {
        let hop = moss_time_stretch::HOP;
        let a = (from as usize / hop).min(self.energy.len() - 1);
        let b = (to as usize).div_ceil(hop).min(self.energy.len() - 1);
        let mean = (self.energy[b] - self.energy[a]) / ((b - a).max(1) * hop * 2) as f64;
        (100. * mean.max(1e-10).log10()).round() as i32
    }
}

type Findings = (Arc<Analysis>, Option<Detected>);
fn analyse(sound: &Sound, previous: Option<Arc<Analysis>>, pitch: bool) -> Task<Findings> {
    let samples = sound.samples.clone();
    Task::start(move |signals| {
        let analysis = previous.unwrap_or_else(|| {
            let transients = moss_time_stretch::transients(&samples, |progress| {
                signals.report(if pitch { progress * 0.1 } else { progress })
            });
            let transients = transients.unwrap_or_default();
            let mode = match moss_time_stretch::method_for(&samples, &transients) {
                Method::Slicing => FlexMode::Slicing,
                Method::Polyphonic => FlexMode::Polyphonic,
            };
            Arc::new(Analysis { transients, mode })
        });
        if !pitch {
            return Ok((analysis, None));
        }
        let found = moss_time_stretch::pitch(&samples, |p| signals.report(0.1 + p * 0.9))
            .ok_or_else(|| SessionError::say("Try analysing this recording again."))?;
        let notes = found
            .notes
            .iter()
            .map(|n| PitchNote::new(n.from, n.to, n.cents.round() as i32))
            .collect();
        let mut energy = vec![0.];
        let mut sum = 0.;
        for block in samples.chunks(2 * moss_time_stretch::HOP) {
            sum += block.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
            energy.push(sum);
        }
        Ok((
            analysis,
            Some(Detected {
                phrases: Mutex::default(),
                notes,
                curve: found.curve,
                energy,
            }),
        ))
    })
}

fn method(mode: FlexMode) -> Method {
    match mode {
        FlexMode::Slicing => Method::Slicing,
        FlexMode::Polyphonic | FlexMode::Pitch => Method::Polyphonic,
    }
}

/// What the user calls a file: the name of a region that plays it.
fn name_of(project: &Project, file: FileHash) -> String {
    let plays = |clip: &&moss_project_model::Clip| match clip.kind {
        TrackKind::Instrument => {
            (project.versions_played_by(clip)).any(|v| v.files().any(|f| f == file))
        }
        _ => project.files_of(clip).contains(&file),
    };
    let clip = project.clips().find(plays);
    clip.map_or_else(|| "A region".to_owned(), |clip| clip.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::Rig;
    use moss_project_model::{ClipId, FlexMap, NewRecording, Zone};

    #[test]
    fn two_takes_that_outgrow_memory_warn_once_even_if_the_folder_is_muted() {
        use moss_project_model::{Bpm, NewTake, NewTakes, TICKS_PER_QUARTER as Q, UndoScope};

        let mut rig = Rig::new("Anna");
        rig.sounds.files.memory_limit = Some(2 * 240_000 * 8 - 1);
        let take = |file| NewTakes {
            file: FileHash([file; 32]),
            frames: 240_000,
            bpm: Bpm::new(120.).unwrap(),
            takes: vec![NewTake {
                start: 0,
                end: 8 * Q,
                frame: 0.,
            }],
        };
        let (track, clip) = rig
            .edit(|e| {
                let track = e.add_track(TrackKind::Audio, "Voice", None)?;
                let clip = e.record_takes(track, &take(1), "Verse")?[0];
                Ok((track, clip))
            })
            .unwrap();
        assert!(rig.tick().notices.is_empty());

        rig.edit(|e| {
            e.record_takes(track, &take(2), "Verse")?;
            e.mute_clips(&[clip], true)
        })
        .unwrap();
        let project = rig.project();
        let folder = project.clip(clip).unwrap();
        assert!(folder.muted);
        assert_eq!(project.files_of(folder).len(), 2);
        let changed = rig.tick();
        assert_eq!(changed.notices.len(), 1);
        assert!(changed.notices[0].text.contains("need more memory"));
        assert!(rig.tick().notices.is_empty());

        rig.edit(|e| e.delete_tracks(&[track])).unwrap();
        rig.tick();
        assert!(rig.tick().notices.is_empty());
        rig.undo(UndoScope::Edits).unwrap();
        assert!(rig.tick().notices.is_empty());
        assert!(rig.tick().notices.is_empty());

        rig.open();
        rig.sounds.files.memory_limit = Some(2 * 240_000 * 8 - 1);
        assert_eq!(rig.tick().notices.len(), 1);
        assert!(rig.tick().notices.is_empty());
    }

    fn add_recording(rig: &mut Rig, file: FileHash, frames: u64) -> ClipId {
        rig.edit(|e| {
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            let recording = NewRecording {
                file,
                frames,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            e.add_recording(track, recording, 0, 0, "Verse")
        })
        .unwrap()
    }

    #[test]
    fn recordings_that_just_fit_count_each_needed_file_once() {
        let mut rig = Rig::new("Anna");
        rig.sounds.files.memory_limit = Some(2 * 48_000 * 8);
        let first = FileHash([1; 32]);
        add_recording(&mut rig, first, 48_000);
        add_recording(&mut rig, FileHash([2; 32]), 48_000);
        let unused = add_recording(&mut rig, FileHash([3; 32]), 48_000);
        rig.edit(|e| e.delete_clips(&[unused])).unwrap();
        add_recording(&mut rig, first, 48_000);
        assert!(rig.tick().notices.is_empty());
        assert!(rig.tick().notices.is_empty());
    }

    #[test]
    fn replacing_a_needed_file_with_a_longer_one_can_outgrow_memory() {
        let mut rig = Rig::new("Anna");
        rig.sounds.files.memory_limit = Some(48_000 * 8);
        let short = add_recording(&mut rig, FileHash([1; 32]), 48_000);
        assert!(rig.tick().notices.is_empty());
        assert!(rig.tick().notices.is_empty());
        rig.edit(|e| e.delete_clips(&[short])).unwrap();
        add_recording(&mut rig, FileHash([2; 32]), 96_000);
        rig.tick();
        rig.tick();
        assert_eq!(rig.notices().len(), 1);
    }

    #[test]
    fn adding_a_recording_checks_its_size_even_if_the_sampler_already_needs_the_file() {
        let mut rig = Rig::new("Anna");
        rig.sounds.files.memory_limit = Some(48_000 * 8 - 1);
        let file = FileHash([1; 32]);
        let track = rig
            .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
            .unwrap();
        let slot = rig
            .insert_instrument(track, crate::Instrument::Sampler)
            .unwrap();
        rig.edit(|e| e.add_zone(slot, Zone::new(file, 48_000)))
            .unwrap();
        rig.tick();
        assert!(rig.tick().notices.is_empty());
        assert_eq!(rig.sounds.files.wanted, [file]);

        add_recording(&mut rig, file, 48_000);
        rig.tick();
        rig.tick();
        assert_eq!(rig.sounds.files.wanted, [file]);
        assert_eq!(rig.notices().len(), 1);
    }

    #[test]
    fn each_oversized_alternative_warns_once_while_the_project_is_open() {
        let mut rig = Rig::new("Anna");
        rig.sounds.files.memory_limit = Some(48_000 * 8 - 1);
        add_recording(&mut rig, FileHash([1; 32]), 48_000);
        rig.tick();
        rig.tick();
        assert_eq!(rig.notices().len(), 1);

        let another = rig.new_alternative("Second").unwrap();
        rig.tick();
        assert_eq!(rig.notices().len(), 2);
        rig.open_alternative(ChangeId::MAIN).unwrap();
        assert!(rig.tick().notices.is_empty());
        rig.open_alternative(another).unwrap();
        assert!(rig.tick().notices.is_empty());
    }

    #[test]
    fn recordings_do_not_warn_when_the_computers_memory_is_unknown() {
        let mut rig = Rig::new("Anna");
        rig.sounds.files.memory_limit = None;
        add_recording(&mut rig, FileHash([1; 32]), 48_000);
        assert!(rig.tick().notices.is_empty());
        assert!(rig.tick().notices.is_empty());
    }

    #[test]
    fn tuning_another_breath_reuses_the_first_and_matches_a_cold_render() {
        let mut curve = vec![5700.; 400];
        curve[180..220].fill(f32::NAN);
        let detected = Detected {
            curve: curve.into(),
            notes: vec![],
            energy: vec![],
            phrases: Mutex::default(),
        };
        let data: Vec<_> = (0..96_000)
            .flat_map(|i| {
                let x = (i as f32 * std::f32::consts::TAU * 220. / 48000.).sin();
                [x, x]
            })
            .collect();
        let mut notes = [
            PitchNote::new(2400, 36000, 5700),
            PitchNote::new(54000, 90000, 5700),
        ];
        notes[0].shift = 100;
        notes[1].gain = -30;
        let first = detected.tuned(&data, &notes, |_| true).unwrap();
        let phrase = detected.phrases.lock().unwrap()[&0].audio.clone();
        notes[1].shift = -125;
        let warm = detected.tuned(&data, &notes, |_| true).unwrap();
        assert!(Arc::ptr_eq(
            &phrase,
            &detected.phrases.lock().unwrap()[&0].audio
        ));
        assert!(first[..96000] == warm[..96000] && first[96000..] != warm[96000..]);
        detected.phrases.lock().unwrap().clear();
        let cold = detected.tuned(&data, &notes, |_| true).unwrap();
        assert!(warm == cold);
    }

    fn ready(data: Arc<[f32]>, last: Instant) -> Ready {
        Ready {
            part: Part::WHOLE,
            data,
            last,
        }
    }

    fn load(files: &mut Files, file: FileHash) {
        files.insert(
            file,
            Sound {
                samples: vec![0.; 4000].into(),
                sample_rate: SAMPLE_RATE,
                peaks: Arc::default(),
            },
        );
    }

    #[test]
    fn dragging_the_tempo_does_not_queue_every_speed() {
        let mut rig = Rig::new("Anna");
        let mut files = Files::default();
        let file = FileHash([1; 32]);
        let sound = Sound {
            samples: vec![0.1; 48000].into(),
            sample_rate: SAMPLE_RATE,
            peaks: Arc::default(),
        };
        let original = sound.samples.clone();
        files.insert(file, sound);
        let now = Instant::now();
        let mut come = Vec::new();
        let shape = |speed: f64| Shape::faster(speed);
        let pair = |i: u32| key(file, &shape(0.5 + f64::from(i) / 100.)).unwrap();
        assert!(key(file, &shape(1. + 1e-9)).is_none());
        assert!(key(file, &shape(1. - 1e-9)).is_none());
        assert!(key(file, &shape(1. + 2e-9)).is_some());
        for i in 0..30 {
            let at = now + Duration::from_millis(10 * i as u64);
            files.stretch(&mut rig.core, &[(pair(i), Part::WHOLE)], at, &mut come);
            assert_eq!(files.stretches.len(), 1);
            assert!(matches!(files.stretches[&pair(i)], Stretch::Waiting(_)));
        }
        assert!(Arc::ptr_eq(
            &files.samples(file, &shape(0.79)).unwrap().data,
            &original
        ));
        let order = [pair(29), pair(7), pair(7), pair(1)].map(|key| (key, Part::WHOLE));
        let rest = now + REST;
        files.stretch(&mut rig.core, &order, rest, &mut come);
        files.stretch(&mut rig.core, &order, rest + REST, &mut come);
        for i in [29, 7] {
            assert!(matches!(files.stretches[&pair(i)], Stretch::Working));
        }
        assert!(matches!(files.stretches[&pair(1)], Stretch::Waiting(_)));
        files.stretch(&mut rig.core, &[], rest + REST, &mut come);
        assert!(come.is_empty());
        assert!(files.batches.iter().all(|batch| batch.cancelled));

        let done = now + Duration::from_secs(1);
        files.ready.insert(pair(1), ready(original, done));
        files.stretch(&mut rig.core, &[], done + REST, &mut come);
        assert_eq!(files.samples(file, &shape(0.51)).unwrap().speed, 0.51);
        files.stretch(&mut rig.core, &[], done + KEEP, &mut come);
        assert_eq!(files.samples(file, &shape(0.51)).unwrap().speed, 1.);
    }

    fn moved(file: FileHash, by: i64) -> Key {
        let held = |frame| FlexPoint::new(frame, frame);
        let point = FlexPoint::new(1000, 1000 + by);
        let map = FlexMap::default()
            .with((held(0), held(2000)), &[point])
            .unwrap();
        Key {
            pitch: Default::default(),
            file,
            speed: 0.75f64.to_bits(),
            flex: Some((FlexMode::Slicing, map)),
        }
    }

    #[test]
    fn a_track_without_flex_never_plays_another_tracks_markers() {
        let mut files = Files::default();
        let file = FileHash([1; 32]);
        files
            .ready
            .insert(moved(file, 100), ready(Arc::from([1., 1.]), Instant::now()));
        assert!(
            files
                .nearest(&key(file, &Shape::faster(0.75)).unwrap(), Part::WHOLE)
                .is_none()
        );
    }

    #[test]
    fn a_pending_edit_keeps_only_the_last_sound_past_the_cache_limit() {
        let mut rig = Rig::new("Anna");
        let mut files = Files::default();
        let file = FileHash([1; 32]);
        let now = Instant::now();
        for by in [300, 200, 100] {
            let last = now - Duration::from_millis(by as u64);
            files
                .ready
                .insert(moved(file, by), ready(Arc::from([by as f32; 2]), last));
        }
        load(&mut files, file);
        let wanted = [(moved(file, 400), Part::WHOLE)];
        files.stretch(&mut rig.core, &wanted, now + KEEP, &mut Vec::new());
        assert_eq!(
            files.nearest(&wanted[0].0, Part::WHOLE).unwrap().1.data[0],
            100.
        );
        assert_eq!(files.ready.len(), 1);
    }

    #[test]
    fn an_earlier_read_cannot_mark_a_downloaded_sound_missing() {
        use moss_media_files::{Format, write_wav};
        let mut rig = Rig::new("Ben");
        let mut files = Files::default();
        let path = rig.folder().join("Verse.wav");
        write_wav(&path, &[0.2; 480], SAMPLE_RATE, 1, Format::Float32).unwrap();
        let file = file_hash(rig.core.store.put_file(&path).unwrap());
        let need = Need {
            file,
            shape: Shape::faster(1.0),
            start: 0,
            end: 1,
        };
        // The reader looked before the download finished. Its answer is still pending.
        files.files.insert(
            file,
            File {
                content: Content::Loading(Task::start(|_| Ok(None)), "Verse".into()),
                is_unanalysed: false,
                analysis: None,
                detected: None,
                wanted_in: 0,
            },
        );
        let start = Instant::now();
        let mut arrived = &[file][..];
        loop {
            files.tick(&mut rig.core, std::iter::once(need.clone()), arrived);
            arrived = &[];
            assert!(files.is_here(file), "the download was forgotten");
            if files.state(file) == FileState::Ready {
                break;
            }
            assert!(
                start.elapsed() < crate::support::LIMIT,
                "Verse never loaded"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn an_earlier_read_cannot_mark_a_rendered_sound_missing() {
        use moss_media_files::{Format, write_wav};
        let mut rig = Rig::new("Anna");
        let mut files = Files::default();
        let path = rig.folder().join("Verse.wav");
        write_wav(&path, &[0.2; 480], SAMPLE_RATE, 1, Format::Float32).unwrap();
        let file = file_hash(rig.core.store.put_file(&path).unwrap());
        let need = Need {
            file,
            shape: Shape::faster(1.0),
            start: 0,
            end: 1,
        };
        // The reader has looked before the render was written, and says so afterwards.
        let (go_on, wait) = std::sync::mpsc::channel::<()>();
        let task = Task::start(move |_| {
            let _ = wait.recv();
            Ok(None)
        });
        files.files.insert(
            file,
            File {
                content: Content::Loading(task, "Verse".into()),
                is_unanalysed: false,
                analysis: None,
                detected: None,
                wanted_in: 0,
            },
        );
        files.tick(&mut rig.core, std::iter::once(need.clone()), &[]);
        assert!(matches!(files.state(file), FileState::Loading(_)));
        files.add_to_store(file);
        drop(go_on);
        let start = Instant::now();
        while files.state(file) != FileState::Ready {
            files.tick(&mut rig.core, std::iter::once(need.clone()), &[]);
            assert!(files.is_here(file), "the render was forgotten");
            assert_ne!(files.state(file), FileState::Missing);
            assert!(
                start.elapsed() < crate::support::LIMIT,
                "Verse never loaded"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn listening_to_a_mono_file_does_not_analyse_it_until_the_song_uses_it() {
        use moss_media_files::{Format, write_wav};
        use moss_project_model::{NewRecording, TrackKind};

        let mut rig = Rig::new("Test");
        let path = rig.folder().join("Hit.wav");
        let mut mono = vec![0.; 4410];
        mono[1470..].fill(0.5);
        write_wav(&path, &mono, 44_100., 1, Format::Float32).unwrap();
        let file = file_hash(rig.core.store.put_file(path).unwrap());
        rig.open();
        rig.tick();
        let before = rig.editor().document().clone();
        rig.changes.clear();
        rig.play_file(file, 1200).unwrap();
        assert!(rig.core.editor.take_outgoing().is_empty());
        rig.tick();
        assert_eq!(rig.listening().unwrap().frame, None);
        assert!(rig.sounds.files.wanted.is_empty());
        crate::support::wait_for_message([&mut rig], "the file", |[r]| {
            r.listening().unwrap().frame.is_some()
        });
        let heard = rig.advance(Duration::from_millis(100));
        let frames = heard.as_chunks::<2>().0;
        assert!(frames.iter().all(|[l, r]| l == r));
        assert!(frames[200][0].abs() < 0.001);
        assert!((frames[500][0] - 0.5).abs() < 0.001);
        assert!((frames[3450][0] - 0.5).abs() < 0.001);
        let end = rig.frames(file).unwrap().len() / 2 - 1200;
        assert!(frames[end..].iter().all(|frame| *frame == [0., 0.]));
        assert!(rig.listening().is_none());
        rig.tick();
        assert!(rig.sounds.files.listened.is_none());
        assert!(rig.sounds.files.analyses.is_empty() && rig.analysis(file).is_none());
        assert_eq!(*rig.editor().document(), before);
        assert!(rig.changes.iter().all(|c| !c.sharing && !c.transport));

        let recording = NewRecording {
            file,
            frames: 4800,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        };
        rig.edit(|e| {
            let track = e.add_track(TrackKind::Audio, "Hits", None)?;
            e.add_recording(track, recording, 0, 0, "Hit")
        })
        .unwrap();
        rig.until("the analysis", |s| s.analysis(file).is_some());
    }

    #[test]
    fn stop_while_loading_forgets_the_file_even_if_the_song_loads_it() {
        use moss_media_files::{Format, write_wav};

        let mut rig = Rig::new("Test");
        let path = rig.folder().join("Take.wav");
        write_wav(&path, &[0.25; 4800], SAMPLE_RATE, 1, Format::Float32).unwrap();
        rig.import_audio(&path, None, 0).unwrap();
        rig.until("the import", |s| s.project().clips().len() == 1);
        let clip = rig.project().clips().next().unwrap();
        let file = rig.project().recording(clip.source).unwrap().file;
        rig.open();
        rig.tick();
        rig.seek(960);
        rig.play_file(file, 0).unwrap();
        rig.tick();
        assert!(matches!(rig.file_state(file), FileState::Loading(_)));
        rig.stop();
        assert_eq!(rig.playhead(), 960.);
        rig.until("the song loads it", |s| {
            s.file_state(file) == FileState::Ready
        });
        assert_eq!(crate::support::peak(&rig.advance(crate::support::TICK)), 0.);
        assert!(rig.listening().is_none());
        rig.play_file(file, 0).unwrap();
        assert!(crate::support::peak(&rig.advance(crate::support::TICK)) > 0.2);
        rig.stop();
        assert_eq!(rig.playhead(), 960.);
        assert!(rig.listening().is_none());
        rig.stop();
        assert_eq!(rig.playhead(), 0.);
    }

    #[test]
    fn a_missing_mono_take_is_analysed_and_warped_when_it_arrives() {
        use moss_media_files::{Format, write_wav};
        let mut rig = Rig::new("Anna");
        let mut files = Files::default();
        let path = rig.folder().join("Hit.wav");
        let mut mono = vec![0.; 4410];
        mono[1470] = 1.;
        write_wav(&path, &mono, 44_100., 1, Format::Float32).unwrap();
        let hash = rig.core.store.put_file(&path).unwrap();
        let file = file_hash(hash);
        let stored = rig.core.store.path(&hash).unwrap();
        let hidden = rig.folder().join("Pending.wav");
        files.look_into(&rig.core.store);
        assert_eq!(files.state(file), FileState::OnDisk);
        assert_eq!(files.missing().next(), None);
        std::fs::rename(&stored, &hidden).unwrap();
        let point = FlexPoint::new;
        let map = FlexMap::default()
            .with((point(0, 0), point(4800, 4800)), &[point(1600, 2400)])
            .unwrap();
        let need = Need {
            file,
            shape: Shape {
                pitch: Default::default(),
                speed: 1.,
                part: Part::WHOLE,
                flex: Some((FlexMode::Slicing, map)),
            },
            start: 0,
            end: 1,
        };
        let needs = [need];
        let start = Instant::now();
        let mut tick = |files: &mut Files, arrived: &[FileHash]| {
            assert!(start.elapsed() < crate::support::LIMIT);
            files.tick(&mut rig.core, needs.iter().cloned(), arrived);
            std::thread::sleep(Duration::from_millis(1));
        };
        while files.missing().next().is_none() {
            tick(&mut files, &[]);
        }
        assert_eq!(files.state(file), FileState::Missing);
        assert!(!files.is_here(file));
        assert!(files.samples(file, &needs[0].shape).is_none());
        std::fs::rename(hidden, stored).unwrap();
        tick(&mut files, &[file]);
        while !files.is_settled(&needs).unwrap() || files.analysis(file).is_none() {
            tick(&mut files, &[]);
        }
        let samples = files.samples(file, &needs[0].shape).unwrap().data;
        let peak = samples
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .max_by(|a, b| a.1[0].abs().total_cmp(&b.1[0].abs()))
            .unwrap();
        assert_eq!(peak.0, 2400);
        assert_eq!(peak.1[0], peak.1[1]);
        assert!(!files.analysis(file).unwrap().transients.is_empty());
    }

    #[test]
    fn the_previous_flex_render_plays_at_its_own_speed_during_a_tempo_change() {
        let mut files = Files::default();
        let file = FileHash([1; 32]);
        load(&mut files, file);
        let old = moved(file, 100);
        let shape = Shape {
            pitch: Default::default(),
            speed: 1.25,
            flex: old.flex.clone(),
            part: Part::WHOLE,
        };
        files
            .ready
            .insert(old, ready(Arc::from([0.2, 0.2]), Instant::now()));
        let playing = files.samples(file, &shape).unwrap();
        assert_eq!(playing.speed, 0.75);
        assert_eq!(playing.data[0], 0.2);
    }

    #[test]
    fn many_cuts_have_one_progress_line_and_at_most_two_workers() {
        let mut rig = Rig::new("Anna");
        let mut files = Files::default();
        let file = FileHash([1; 32]);
        load(&mut files, file);
        let needs: Vec<_> = (-500..500)
            .map(|by| Need {
                file,
                shape: Shape {
                    pitch: Default::default(),
                    speed: 1.,
                    flex: moved(file, by).flex,
                    part: Part::WHOLE,
                },
                start: 0,
                end: 1,
            })
            .collect();
        let start = Instant::now();
        let mut ticks = 0;
        while !files.is_settled(&needs).unwrap() {
            assert!(start.elapsed() < crate::support::LIMIT);
            files.tick(&mut rig.core, needs.iter().cloned(), &[]);
            ticks += 1;
            assert!(files.batches.len() <= STRETCHERS);
            if ticks == 1 {
                assert_eq!(files.batches.len(), STRETCHERS);
                assert!(files.batches.iter().all(|b| b.parts.len() == BATCH));
            }
            let jobs: Vec<_> = files.jobs().collect();
            if !files.batches.is_empty() {
                assert_eq!(jobs.len(), 1);
                assert!((0.0..=1.0).contains(&jobs[0].fraction.unwrap()));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(files.ready.len(), needs.len());
        assert!(files.jobs().next().is_none());
    }

    #[test]
    fn a_larger_part_keeps_the_old_one_playing_until_it_arrives() {
        let mut rig = Rig::new("Anna");
        let mut files = Files::default();
        let file = FileHash([1; 32]);
        let second = SAMPLE_RATE as usize;
        let original: Arc<[f32]> = vec![0.1; 2 * 10 * second].into();
        files.insert(
            file,
            Sound {
                samples: original.clone(),
                sample_rate: SAMPLE_RATE,
                peaks: Arc::default(),
            },
        );
        let need = |start, end| Need {
            file,
            shape: Shape {
                pitch: Default::default(),
                flex: moved(file, 100).flex,
                speed: 1.,
                part: Part { start, end },
            },
            start: 0,
            end: 1,
        };
        let middle = need(4 * second, 5 * second - 3);
        let settle = |files: &mut Files, rig: &mut Rig, needs: &[Need]| {
            let start = Instant::now();
            while !files.is_settled(needs).unwrap() {
                assert!(start.elapsed() < crate::support::LIMIT);
                files.tick(&mut rig.core, needs.iter().cloned(), &[]);
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        settle(&mut files, &mut rig, std::slice::from_ref(&middle));
        let play = |files: &Files, need: &Need| files.samples(file, &need.shape).unwrap();
        let before = play(&files, &middle);
        assert_eq!(before.start, 15 * second / 4);
        assert_eq!(before.data.len(), 2 * 3 * second / 2);
        let pixel = need(4 * second, 5 * second - 1);
        assert!(files.is_settled(&[pixel]).unwrap());
        let left = need(0, second);
        let right = need(8 * second, usize::MAX);
        let both = [left.clone(), right.clone()];
        assert!(!files.is_settled(&both).unwrap());
        assert!(Arc::ptr_eq(&play(&files, &right).data, &original));
        let mut pending = right.clone();
        pending.shape.flex = moved(file, 200).flex;
        assert!(Arc::ptr_eq(&play(&files, &pending).data, &original));
        // A drag back to the old trim cancels even a completed worker
        // whose result has not been collected yet.
        files.tick(&mut rig.core, [left.clone()].into_iter(), &[]);
        files.tick(&mut rig.core, [middle.clone()].into_iter(), &[]);
        assert!(Arc::ptr_eq(&play(&files, &middle).data, &before.data));
        // The bounce wants the left end, the new plan the right.
        files.tick(&mut rig.core, both.iter().cloned(), &[]);
        assert_eq!(files.jobs().count(), 1);
        assert!(!files.is_settled(&both).unwrap());
        assert!(Arc::ptr_eq(&play(&files, &middle).data, &before.data));
        assert!(Arc::ptr_eq(&play(&files, &left).data, &original));
        settle(&mut files, &mut rig, &both);
        assert!(files.jobs().next().is_none());
        let after = play(&files, &left);
        assert_eq!(after.start, 0);
        assert_eq!(after.data.len(), original.len());
        assert!(!Arc::ptr_eq(&after.data, &original));
        assert!(Arc::ptr_eq(&after.data, &play(&files, &right).data));
        assert!(Arc::ptr_eq(&after.data, &play(&files, &middle).data));
        assert_eq!(files.ready.len(), 1);
    }

    #[test]
    fn a_partial_tempo_warp_keeps_the_right_frames() {
        use moss_project_model::{Bpm, TICKS_PER_QUARTER as Q, TempoMap};
        for (bpm, beat) in [(60., 48_000), (300., 9_600)] {
            let target = TempoMap::new(Bpm::new(bpm).unwrap(), [(5 * Q, Bpm::default(), None)]);
            let map = FlexMap::default().retimed(&TempoMap::default(), &target, 0, 240_000);
            let mut input = vec![0.; 2 * 240_000];
            input[2 * 144_000] = 1.;
            let part = Part {
                start: 96_000,
                end: 168_000,
            };
            let work = Work {
                detected: None,
                key: Key {
                    pitch: Default::default(),
                    file: FileHash([1; 32]),
                    flex: Some((FlexMode::Slicing, map)),
                    speed: 1f64.to_bits(),
                },
                part,
                input: input.into(),
            };
            let data = work.run(|_| true).unwrap();
            assert_eq!(data.len(), 2 * (beat + 48_000));
            assert_eq!(data[2 * (beat + 24_000)], 1.);
        }
    }

    #[test]
    fn a_partial_warp_uses_the_file_clock() {
        let mut input = vec![0.; 2 * 336_000];
        for at in (6_000..330_000).step_by(6000) {
            for j in 0..300 {
                input[2 * (at + j)] = 0.25 * (1. - j as f32 / 300.);
            }
        }
        input[2 * 168_000] = 1.;
        let input: Arc<[f32]> = input.into();
        let part = Part {
            start: 96_000,
            end: 240_000,
        };
        let point = FlexPoint::new;
        let map = FlexMap::default()
            .with(
                (point(144_000, 144_000), point(192_000, 192_000)),
                &[point(168_000, 170_123)],
            )
            .unwrap();
        let points: Vec<_> = map
            .points()
            .iter()
            .map(|p| Point {
                frame: p.frame,
                heard_at: p.heard_at,
            })
            .collect();
        for speed in [1_f64, 0.75, 137. / 120., 140. / 120.] {
            let output = |frame: usize| (frame as f64 / speed).round() as usize;
            for mode in [FlexMode::Slicing, FlexMode::Polyphonic] {
                let key = Key {
                    pitch: Default::default(),
                    file: FileHash([1; 32]),
                    flex: Some((mode, map.clone())),
                    speed: speed.to_bits(),
                };
                let work = Work {
                    detected: None,
                    key,
                    part,
                    input: input.clone(),
                };
                let short = work.run(|_| true).unwrap();
                let whole = moss_time_stretch::warp(&input, &points, speed, method(mode), |_| true)
                    .unwrap();
                let origin = output(part.start);
                assert_eq!(
                    short.len(),
                    2 * (output(part.end) - origin),
                    "{mode:?} {speed}"
                );
                let range = 2 * output(140_000)..2 * output(196_000);
                if speed == 1. || mode == FlexMode::Slicing {
                    let mismatch = range
                        .clone()
                        .find(|&i| short[i - 2 * origin].to_bits() != whole[i].to_bits());
                    assert_eq!(mismatch, None, "{mode:?} {speed}");
                } else {
                    let hit = |data: &[f32]| {
                        range
                            .clone()
                            .step_by(2)
                            .max_by(|&a, &b| data[a].total_cmp(&data[b]))
                            .unwrap()
                            / 2
                    };
                    let at = hit(&whole);
                    let loud = (at - 1..=at + 1).any(|i| short[2 * (i - origin)] > 0.8);
                    assert!(loud, "{mode:?} {speed} at {at}");
                }
            }
        }
    }
}
