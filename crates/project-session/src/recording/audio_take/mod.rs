//! A take from the microphone: the thread that writes its file, and how it becomes
//! regions.

use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use moss_audio_engine::{EngineError, Segment, Take, TakeHandle, TakeStatus, host_time_from_nanos};
use moss_media_files::{MediaError, Peaks, Recorder, Store};
use moss_project_model::{
    ClipId, EditError, Editor, FileHash, NewTake, NewTakes, SAMPLE_RATE, TICKS_PER_SHOWN_TICK,
    Ticks, TrackId, TrackKind,
};

use super::take_placement::Facts;
use super::{Punch, recovery};
use crate::SessionError;
use crate::state::file_hash;

/// How often the writer looks for new samples.
const PAUSE: Duration = Duration::from_millis(15);
/// How often the waveform grows.
const PREVIEW: Duration = Duration::from_millis(50);

/// An input that delivers nothing for so long is not only slow to start.
const SILENCE_NANOS: u64 = 1_000_000_000;

/// The waveform so far, and where the music has jumped. The writer makes a new one
/// when the last one has been taken: nobody takes any while the screen is locked,
/// and the waveform of an hour is large.
type Preview = Mutex<Option<(Arc<Peaks>, Vec<Segment>)>>;

/// It is locked only for a moment.
fn lock(preview: &Preview) -> MutexGuard<'_, Option<(Arc<Peaks>, Vec<Segment>)>> {
    preview.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A complete file that is in the store.
pub(super) struct Written {
    pub file: FileHash,
    /// At the rate of the file.
    pub frames: u64,
    pub facts: Facts,
    /// Frames that the computer was too slow for.
    pub lost: u64,
    pub was_unplugged: bool,
}

/// A file that will soon be in the project.
pub(super) struct AudioTake {
    /// In the folder for unfinished recordings, with its note.
    pub path: PathBuf,
    pub facts: Facts,
    pub peaks: Option<Arc<Peaks>>,
    preview: Arc<Preview>,
    /// Says once that the file is in the store, or why not.
    done: mpsc::Receiver<Result<Written, MediaError>>,
    /// What it has said, until [`Self::take_result`].
    result: Option<Result<Written, MediaError>>,
    /// `None` for a file that was complete before.
    handle: Option<TakeHandle>,
    /// Set when nobody wants it, with [`Facts::until`].
    unwanted: Arc<OnceLock<Option<(f64, u32)>>>,
    /// The length of the take when it has last become longer, and when that was.
    heard: Option<(u64, u64)>,
    /// The user knows that the input says nothing.
    pub is_known_to_be_silent: bool,
}

impl AudioTake {
    /// Makes a file for each of these, and the threads that write them. `start_takes`
    /// starts as many takes, which begin at the same time. Start the transport
    /// afterwards.
    pub fn start(
        folder: &Path,
        facts: Vec<Facts>,
        store: &Store,
        start_takes: impl FnOnce() -> Result<Vec<Take>, EngineError>,
    ) -> Result<Vec<Self>, SessionError> {
        moss_project_model::project_file::directory(folder).map_err(not_written)?;
        let files: Vec<_> = (facts.into_iter())
            .map(|facts| (folder.join(new_name("caf")), facts))
            .collect();
        let mut started = Vec::with_capacity(files.len());
        let start_all = || {
            // The notes first: a file without one has no place in the project.
            for (path, facts) in &files {
                write_note(path, facts).map_err(not_written)?;
            }
            for ((path, facts), take) in files.iter().zip(start_takes()?) {
                started.push(Self::write(path, facts, store.clone(), take)?);
            }
            Ok(())
        };
        let result: Result<(), SessionError> = start_all();
        if let Err(error) = result {
            // A part of them is of no use.
            started.iter().for_each(Self::throw_away);
            for (path, _) in &files[started.len()..] {
                // create_new may have refused a file that was already there.
                let _ = fs::remove_file(note_of(path));
            }
            return Err(error);
        }
        Ok(started)
    }

    fn write(path: &Path, facts: &Facts, store: Store, take: Take) -> Result<Self, SessionError> {
        let recorder = Recorder::create(path, take.sample_rate(), take.channels().into())?;
        let handle = take.handle();
        let (done_in, done) = mpsc::channel();
        let unwanted = Arc::new(OnceLock::new());
        let preview = Arc::<Preview>::default();
        let writer = Writer {
            take,
            recorder,
            path: path.to_owned(),
            facts: facts.clone(),
            store,
            preview: preview.clone(),
            done: done_in,
            unwanted: unwanted.clone(),
        };
        std::thread::Builder::new()
            .name("moss recording".into())
            .spawn(move || writer.run())
            .inspect_err(|_| remove(path))
            .map_err(not_written)?;
        Ok(Self {
            path: path.to_owned(),
            facts: facts.clone(),
            peaks: None,
            preview,
            done,
            result: None,
            handle: Some(handle),
            unwanted,
            heard: None,
            is_known_to_be_silent: false,
        })
    }

    /// Puts a file into the store that is complete already.
    pub fn of_file(
        path: &Path,
        facts: Facts,
        frames: u64,
        store: Store,
    ) -> Result<Self, SessionError> {
        let (done_in, done) = mpsc::channel();
        let (file, known) = (path.to_owned(), facts.clone());
        let work = move || {
            let written = store.put_file(&file).map(|hash| Written {
                file: file_hash(hash),
                frames,
                facts: known,
                lost: 0,
                was_unplugged: false,
            });
            // The project may be closed.
            let _ = done_in.send(written);
        };
        let started = std::thread::Builder::new().spawn(work);
        started.map_err(|e| SessionError::Io("The recording could not be recovered", e))?;
        Ok(Self {
            path: path.to_owned(),
            facts,
            peaks: None,
            preview: Arc::default(),
            done,
            result: None,
            handle: None,
            unwanted: Arc::default(),
            heard: None,
            is_known_to_be_silent: false,
        })
    }

    /// Takes what the writer has said. Returns whether it is done.
    pub fn look(&mut self) -> bool {
        let preview = lock(&self.preview).take();
        if let Some((peaks, segments)) = preview {
            self.peaks = Some(peaks);
            self.facts.segments = segments;
        }
        self.receive(Duration::ZERO)
    }

    /// Waits for the file, at most until `end`. Returns whether the writer is done.
    pub fn wait(&mut self, end: Instant) -> bool {
        self.receive(end.saturating_duration_since(Instant::now()))
    }

    fn receive(&mut self, time: Duration) -> bool {
        if self.result.is_none() {
            self.result = match self.done.recv_timeout(time) {
                Ok(result) => Some(result),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => Some(Err(MediaError::Invalid(
                    "The recording writer stopped unexpectedly. Open the project again and check the \
                     unfinished recordings.",
                ))),
            };
        }
        self.result.is_some()
    }

    /// Keep the writer's answer until the log accepts the entire recording.
    /// Report writer errors separately, after placing the other tracks. Returns the
    /// regions that play it.
    pub fn place(&mut self, editor: &mut Editor) -> Result<Vec<ClipId>, EditError> {
        let Some(Ok(written)) = &mut self.result else {
            return Ok(Vec::new());
        };
        // Only this side knows when it was stopped.
        written.facts.until = self.facts.until;
        land(editor, written)
    }

    /// The file, or why there is none, once the writer is done.
    pub fn take_result(&mut self) -> Option<Result<Written, MediaError>> {
        self.result.take()
    }

    /// Whether the file is complete and has nothing in it.
    pub fn is_empty(&self) -> bool {
        matches!(&self.result, Some(Ok(written)) if written.frames == 0)
    }

    /// Whether the device is gone or has failed.
    pub fn is_unplugged(&self) -> bool {
        let status = self.handle.as_ref().map(TakeHandle::status);
        status == Some(TakeStatus::Disconnected)
    }

    /// How much the input has delivered, in frames.
    pub fn frames(&self) -> u64 {
        self.handle.as_ref().map_or(0, TakeHandle::frames)
    }

    /// Whether the input has delivered nothing for a while. Ask in every tick, with
    /// the time of the engine.
    pub fn is_silent(&mut self, host_time: u64) -> bool {
        let frames = self.frames();
        let since = match self.heard {
            Some((heard, since)) if heard == frames => since,
            _ => host_time,
        };
        self.heard = Some((frames, since));
        host_time.saturating_sub(since) > host_time_from_nanos(SILENCE_NANOS)
    }

    /// With what is at the microphone now. `until` is what is heard now, and in
    /// which pass.
    pub fn stop(&mut self, until: Option<(f64, u32)>) {
        self.facts.until = until;
        if let Some(handle) = &self.handle {
            handle.stop_pass();
        }
    }

    /// Nobody wants it, or so it seems: the file goes to where
    /// [`recovery::discard`] puts it. Keep this until it
    /// [is there](Self::is_put_away).
    pub fn throw_away(&self) {
        let _ = self.unwanted.set(self.facts.until);
        if let Some(handle) = &self.handle {
            handle.stop();
        }
    }

    pub fn is_put_away(&mut self) -> bool {
        match self.done.try_recv() {
            Err(mpsc::TryRecvError::Empty) if self.result.is_none() => return false,
            // The writer has done it.
            Err(mpsc::TryRecvError::Disconnected) if self.result.is_none() => return true,
            // The writer was just completing it, or had done so already.
            _ => {}
        }
        // If this fails, it is offered after the next start.
        let _ = recovery::discard(&self.path);
        true
    }
}

fn not_written(error: io::Error) -> SessionError {
    SessionError::Io(
        "The recording could not be written, so check the disk",
        error,
    )
}

/// On a thread of its own, because disks can be slow.
struct Writer {
    take: Take,
    recorder: Recorder,
    path: PathBuf,
    facts: Facts,
    store: Store,
    preview: Arc<Preview>,
    done: mpsc::Sender<Result<Written, MediaError>>,
    unwanted: Arc<OnceLock<Option<(f64, u32)>>>,
}

/// The raw frames to append, and where each new part begins in the file.
/// A read can start in the middle of a part and end before the last known segment.
fn parts(
    segments: &[Segment],
    raw: Range<u64>,
    mut file: u64,
    punch: Punch,
    facts: &Facts,
) -> Vec<(Range<u64>, Option<Segment>)> {
    // Twice the seam between takes.
    let padding = 0.020 * facts.rate;
    let mut parts = Vec::new();
    let first = segments.partition_point(|s| s.frame <= raw.start);
    for (i, segment) in segments.iter().enumerate().skip(first.saturating_sub(1)) {
        if segment.frame >= raw.end {
            break;
        }
        if segment.pass < facts.first_pass {
            continue;
        }
        let left = if segment.pass == facts.first_pass {
            facts.from
        } else {
            punch.left
        };
        let (Some(left), Some(right)) = (
            segment.frame_at(left as f64),
            segment.frame_at(punch.right as f64),
        ) else {
            continue;
        };
        let next = segments
            .get(i + 1)
            .map_or(raw.end, |s| s.frame)
            .min(raw.end);
        let mut keep = |piece: Range<u64>, beginning: Segment| {
            let kept = piece.start.max(raw.start)..piece.end.min(next);
            if !kept.is_empty() {
                let beginning = Segment {
                    frame: file,
                    ..beginning
                };
                file += kept.end - kept.start;
                parts.push((kept, (piece.start >= raw.start).then_some(beginning)));
            }
        };
        let mut start = segment.frame.max((left - padding).ceil() as u64);
        // The last pass fades out with what was played behind the jump.
        let tail = segment.frame..segment.frame + padding.ceil() as u64;
        let has_jumped = i == 0 || segments[i - 1].pass < segment.pass;
        if segment.pass > facts.first_pass && has_jumped {
            if start <= tail.end {
                start = tail.start;
            } else {
                // It stands still, so that it makes no region. At zero, 0.2.10 would
                // stop reading.
                let still = Segment {
                    ticks_per_frame: 1e-9,
                    ..*segment
                };
                keep(tail, still);
            }
        }
        let beginning = Segment {
            tick: segment.tick_at(start),
            ..*segment
        };
        keep(start..(right + padding).ceil() as u64, beginning);
    }
    parts
}

impl Writer {
    fn run(mut self) {
        let copied = self.copy();
        let handle = self.take.handle();
        let Self {
            recorder,
            path,
            mut facts,
            store,
            done,
            unwanted,
            ..
        } = self;
        if let Some(&until) = unwanted.get() {
            // The end of the file can already be where the playhead went.
            facts.until = until;
            return put_away(recorder, &path, &facts, copied);
        }
        // After an error, what is in the file can be recovered later.
        let written = copied.and_then(|frames| {
            recorder.finish()?;
            Ok(Written {
                file: file_hash(store.put_file(&path)?),
                frames,
                facts,
                lost: handle.lost_frames(),
                was_unplugged: handle.status() == TakeStatus::Disconnected,
            })
        });
        // If the project has been closed meanwhile, it finds the file when it is
        // opened again.
        let _ = done.send(written);
    }

    /// Copies the samples to the file until the take is over. Returns its length.
    fn copy(&mut self) -> Result<u64, MediaError> {
        let channels = usize::from(self.take.channels());
        let handle = self.take.handle();
        // Room for a second.
        let mut samples = vec![0.0; self.take.sample_rate() as usize * channels];
        let mut raw = 0;
        let mut shown = (0, Instant::now());
        loop {
            // Before reading: what comes after that is not read any more.
            let is_over = self.unwanted.get().is_some() || handle.status() != TakeStatus::Recording;
            let count = self.take.read(&mut samples);
            if self.facts.punch.is_none() {
                self.follow_transport()?;
            }
            if count > 0 {
                let samples = &mut samples[..count];
                for sample in samples.iter_mut().filter(|sample| !sample.is_finite()) {
                    // A broken driver. The file would end here otherwise.
                    *sample = 0.0;
                }
                let end = raw + (count / channels) as u64;
                match self.facts.punch {
                    Some(punch) => self.append_punch(punch, raw..end, samples)?,
                    None => self.recorder.append(samples)?,
                }
                raw = end;
            } else if is_over {
                return Ok(self.recorder.peaks().frames() as u64);
            } else {
                std::thread::sleep(PAUSE);
            }
            let frames = self.recorder.peaks().frames();
            let (shown_frames, at) = shown;
            if frames > shown_frames && at.elapsed() >= PREVIEW && self.show() {
                shown = (frames, Instant::now());
            }
        }
    }

    fn append_punch(
        &mut self,
        punch: Punch,
        raw: Range<u64>,
        samples: &[f32],
    ) -> Result<(), MediaError> {
        let channels = usize::from(self.take.channels());
        let offset = raw.start;
        let at = |frame: u64| (frame - offset) as usize * channels;
        let frames = self.recorder.peaks().frames() as u64;
        let segments = self.take.segments();
        for (kept, beginning) in parts(segments, raw, frames, punch, &self.facts) {
            if let Some(segment) = beginning {
                self.facts.segments.push(segment);
                write_note(&self.path, &self.facts)?;
            }
            self.recorder
                .append(&samples[at(kept.start)..at(kept.end)])?;
        }
        Ok(())
    }

    /// Makes a new preview if somebody has taken the last one.
    fn show(&self) -> bool {
        if lock(&self.preview).is_some() {
            return false;
        }
        // Copied without the lock, so that the main thread does not wait for it. The Tracks area
        // draws both channels together.
        let new = (
            Arc::new(self.recorder.peaks().without_channels()),
            self.facts.segments.clone(),
        );
        *lock(&self.preview) = Some(new);
        true
    }

    /// Writes down where the music has jumped.
    fn follow_transport(&mut self) -> Result<(), MediaError> {
        let segments = self.take.segments();
        if segments != self.facts.segments {
            self.facts.segments = segments.to_vec();
            write_note(&self.path, &self.facts)?;
        }
        Ok(())
    }
}

/// Puts a file away that nobody wants, or removes it if there is nothing in it.
fn put_away(recorder: Recorder, path: &Path, facts: &Facts, copied: Result<u64, MediaError>) {
    // With its length, for somebody who wants it back after all. Without one, it can
    // be read all the same.
    let _ = recorder.finish();
    match copied.is_ok_and(|frames| facts.stretches(frames).is_empty()) {
        true => remove(path),
        // If this fails, it is offered after the next start.
        false => drop(recovery::discard(path)),
    }
}

/// A name that no other recording has, also from an earlier run of Moss or another computer.
/// What it creates in a project is known by it, see [`moss_project_model::Editor::land_as`].
pub(super) fn new_name(extension: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Relaxed);
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let millis = since.unwrap_or_default().as_millis();
    let random = RandomState::new().hash_one(number);
    format!(
        "{millis}-{}-{number}-{random:016x}.{extension}",
        std::process::id()
    )
}

/// Where the note about a file is.
pub(super) fn note_of(path: &Path) -> PathBuf {
    path.with_extension("txt")
}

pub(super) fn write_note(path: &Path, facts: &Facts) -> io::Result<()> {
    moss_project_model::project_file::write(&note_of(path), facts.encode())
}

/// Removes an unfinished file with its note.
pub(super) fn remove(path: &Path) {
    // What cannot be removed is offered again after the next start.
    let _ = fs::remove_file(path);
    let _ = fs::remove_file(note_of(path));
}

/// Puts a complete file into the project, as one step. Each pass of the cycle is a
/// take, and so is what was recorded over something, unless it was to be a new region.
/// Returns the regions that play it, none if it has no music.
pub(super) fn land(editor: &mut Editor, written: &Written) -> Result<Vec<ClipId>, EditError> {
    let facts = &written.facts;
    let stretches = facts.stretches(written.frames);
    let stretches = facts.without_remains(stretches, editor.project().bars());
    if stretches.is_empty() {
        return Ok(Vec::new());
    }
    // If somebody has changed the tempo, it still begins where it was sung, and lasts
    // as long, which is another number of beats now. A punch still ends at its right edge.
    let tempo = editor.project().tempo();
    let takes = stretches.iter().enumerate().map(|(i, stretch)| {
        // After a dropout, the same pass goes on.
        let next = stretches.get(i + 1).filter(|s| s.pass == stretch.pass);
        let end = next.map_or(stretch.end, |next| next.start.min(stretch.end));
        let length = match (tempo.constant(), facts.tempo.constant()) {
            (Some(now), Some(old)) => (end - stretch.start) as f64 * (now.get() / old.get()),
            _ => tempo.after_frames(
                stretch.start,
                facts.tempo.frames_between(stretch.start, end),
            ),
        };
        let end = stretch.start + length.round() as Ticks;
        NewTake {
            start: stretch.start,
            end: facts.punch.map_or(end, |punch| end.min(punch.right)),
            frame: stretch.frame * SAMPLE_RATE / facts.rate,
        }
    });
    let takes: Vec<_> = takes.collect();
    let sung_until = stretches.iter().map(|it| it.end).max().unwrap_or(0);
    // The pass that goes on furthest can be stopped although an earlier one is complete.
    let passes = stretches.iter().zip(&takes);
    let complete = passes.filter(|(s, _)| facts.punch.is_some() && facts.is_complete(s));
    // Without one, nothing is complete behind the left edge, and it is a punch all the same.
    let complete_until =
        (complete.map(|(_, take)| take.end).max()).or(facts.punch.map(|punch| punch.left));
    let takes = (takes.into_iter()).filter(|take| take.end - take.start >= TICKS_PER_SHOWN_TICK);
    let new = NewTakes {
        file: written.file,
        frames: facts.model_frames(written.frames),
        bpm: facts.tempo.bpm_at(0.),
        takes: takes.collect(),
    };
    if new.takes.is_empty() {
        return Ok(Vec::new());
    }
    editor.group("Record", |editor| {
        let track = usable_track(editor, facts)?;
        let name = (editor.project().track(track)).map_or(String::new(), |t| t.name.clone());
        editor.place_recording(
            track,
            &new,
            &name,
            &facts.tempo,
            facts.overlapping,
            sung_until,
            complete_until,
        )
    })
}

/// The track may have been deleted by somebody meanwhile.
fn usable_track(editor: &mut Editor, facts: &Facts) -> Result<TrackId, EditError> {
    match editor.project().track(facts.track) {
        Some(track) if track.kind == TrackKind::Audio => Ok(track.id),
        _ => editor.add_track(TrackKind::Audio, &facts.track_name, None),
    }
}

#[cfg(test)]
mod tests;
