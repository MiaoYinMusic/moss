//! A take from the microphone: the thread that writes its file, and how it becomes
//! regions.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{
    AtomicBool, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use moss_engine::{EngineError, Segment, Take, TakeHandle, TakeStatus, host_time_from_nanos};
use moss_media::{MediaError, Peaks, Recorder, Store};
use moss_model::{
    ClipId, EditError, Editor, FileHash, Loop, NewRecording, TICKS_PER_SHOWN_TICK, TICKS_PER_WHOLE,
    TrackId, TrackKind,
};

use super::place::{Facts, Stretch};
use super::recovery;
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
    is_unwanted: Arc<AtomicBool>,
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
        fs::create_dir_all(folder).map_err(not_written)?;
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
        let is_unwanted = Arc::<AtomicBool>::default();
        let preview = Arc::<Preview>::default();
        let writer = Writer {
            take,
            recorder,
            path: path.to_owned(),
            facts: facts.clone(),
            store,
            preview: preview.clone(),
            done: done_in,
            is_unwanted: is_unwanted.clone(),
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
            is_unwanted,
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
            is_unwanted: Arc::default(),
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
                    "The recording writer stopped unexpectedly. Check the unfinished recordings.",
                ))),
            };
        }
        self.result.is_some()
    }

    /// The file, or why there is none, once the writer is done.
    pub fn take_result(&mut self) -> Option<Result<Written, MediaError>> {
        let mut result = self.result.take()?;
        if let Ok(written) = &mut result {
            // Only this side knows when it was stopped.
            written.facts.until = self.facts.until;
        }
        Some(result)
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
        self.is_unwanted.store(true, Release);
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
    SessionError::Io("The recording could not be written", error)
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
    is_unwanted: Arc<AtomicBool>,
}

impl Writer {
    fn run(mut self) {
        let copied = self.copy();
        let handle = self.take.handle();
        let Self {
            recorder,
            path,
            facts,
            store,
            done,
            is_unwanted,
            ..
        } = self;
        if is_unwanted.load(Relaxed) {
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
        let mut frames = 0;
        let mut shown = (0, Instant::now());
        loop {
            // Before reading: what comes after that is not read any more.
            let is_over =
                self.is_unwanted.load(Acquire) || handle.status() != TakeStatus::Recording;
            let count = self.take.read(&mut samples);
            self.follow_transport()?;
            if count > 0 {
                let samples = &mut samples[..count];
                for sample in samples.iter_mut().filter(|sample| !sample.is_finite()) {
                    // A broken driver. The file would end here otherwise.
                    *sample = 0.0;
                }
                self.recorder.append(samples)?;
                frames += (count / channels) as u64;
            } else if is_over {
                return Ok(frames);
            } else {
                std::thread::sleep(PAUSE);
            }
            let (shown_frames, at) = shown;
            if frames > shown_frames && at.elapsed() >= PREVIEW && self.show() {
                shown = (frames, Instant::now());
            }
        }
    }

    /// Makes a new preview if somebody has taken the last one.
    fn show(&self) -> bool {
        if lock(&self.preview).is_some() {
            return false;
        }
        // Copied without the lock, so that the main thread does not wait for it.
        let new = (
            Arc::new(self.recorder.peaks().clone()),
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

/// A name that no other recording has, also from an earlier run of Moss.
pub(super) fn new_name(extension: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Relaxed);
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let millis = since.unwrap_or_default().as_millis();
    format!("{millis}-{}-{number}.{extension}", std::process::id())
}

/// Where the note about a file is.
pub(super) fn note_of(path: &Path) -> PathBuf {
    path.with_extension("txt")
}

pub(super) fn write_note(path: &Path, facts: &Facts) -> io::Result<()> {
    // In two steps, so that a crash leaves the old one or the new one.
    let new = path.with_extension("new");
    fs::write(&new, facts.encode())?;
    fs::rename(&new, note_of(path))
}

/// Removes an unfinished file with its note.
pub(super) fn remove(path: &Path) {
    // What cannot be removed is offered again after the next start.
    let _ = fs::remove_file(path);
    let _ = fs::remove_file(note_of(path));
}

/// Makes regions of a complete file, as one step. `false` if it has no music.
pub(super) fn land(editor: &mut Editor, written: &Written) -> Result<bool, EditError> {
    let Written {
        file,
        frames,
        facts,
        ..
    } = written;
    let stretches = facts.stretches(*frames);
    let stretches = facts.without_remains(stretches, editor.project().bars());
    let (Some(first), Some(last)) = (stretches.first(), stretches.last()) else {
        return Ok(false);
    };
    let (first_pass, last_pass) = (first.pass, last.pass);
    editor.group("Record", |editor| {
        let track = usable_track(editor, facts)?;
        let name = (editor.project().track(track)).map_or(String::new(), |t| t.name.clone());
        let start = (stretches.iter().find(|s| s.pass == last_pass)).map_or(0, |s| s.start);
        let end = last.end;
        // If the last pass was stopped on the way, the one before is heard in the
        // rest of the cycle.
        let fills = |s: &Stretch| s.pass + 1 == last_pass && s.end > end;
        let rest = stretches.iter().filter(|s| fills(s)).map(|s| s.end).max();
        make_room(editor, track, start, rest.unwrap_or(end))?;
        for stretch in &stretches {
            let name = match first_pass == last_pass {
                true => name.clone(),
                false => format!("{name} #{}", stretch.pass + 1),
            };
            let clip = add(editor, track, stretch, (*file, *frames), facts, &name)?;
            if stretch.pass == last_pass {
                continue;
            }
            if !fills(stretch) {
                editor.mute_clips(&[clip], true)?;
            } else if stretch.start > start {
                // A region that starts later would be on top.
                editor.trim_left(&[(clip, end)])?;
            }
        }
        Ok(())
    })?;
    Ok(true)
}

/// The track may have been deleted by somebody meanwhile.
fn usable_track(editor: &mut Editor, facts: &Facts) -> Result<TrackId, EditError> {
    match editor.project().track(facts.track) {
        Some(track) if track.kind == TrackKind::Audio => Ok(track.id),
        _ => editor.add_track(TrackKind::Audio, &facts.track_name, None),
    }
}

fn add(
    editor: &mut Editor,
    track: TrackId,
    stretch: &Stretch,
    (file, frames): (FileHash, u64),
    facts: &Facts,
    name: &str,
) -> Result<ClipId, EditError> {
    let project = editor.project();
    let has_old_tempo = project.bpm() == facts.bpm;
    let (at, end) = match has_old_tempo {
        true => (project.bars().at(stretch.start).start, stretch.end),
        // Somebody has changed the tempo. It still begins where it was sung, and
        // lasts as long, which is another number of beats now.
        false => {
            let ratio = project.bpm().get() / facts.bpm.get();
            let length = (stretch.end - stretch.start) as f64 * ratio;
            (stretch.start, stretch.start + length.round() as i64)
        }
    };
    let recording = NewRecording {
        file,
        frames: facts.model_frames(frames),
        beat_zero: facts.beat_zero(stretch, at),
        bpm: Some(facts.bpm),
        follow_tempo: false,
    };
    let clip = editor.add_recording(track, recording, at, stretch.start, name)?;
    editor.trim_right(&[(clip, end)])?;
    Ok(clip)
}

/// Regions that begin inside of the new one would be heard instead of it. What lies
/// under it is muted, and what comes after it stays.
fn make_room(editor: &mut Editor, track: TrackId, start: i64, end: i64) -> Result<(), EditError> {
    let covered: Vec<_> = (editor.project().clips_on(track))
        .filter(|clip| start < clip.start && clip.start < end && !clip.muted)
        .cloned()
        .collect();
    for clip in covered {
        if clip.repeats_until - end > TICKS_PER_SHOWN_TICK {
            // Somebody who stops shortly after the next region has begun does not
            // want to lose its beginning.
            if end - clip.start < TICKS_PER_WHOLE {
                continue;
            }
            // There is no half of a loop that would go on as before.
            if clip.looped == Loop::Off {
                editor.split_clips(&[clip.id], end)?;
            }
        }
        editor.mute_clips(&[clip.id], true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
