//! A take from the microphone: the thread that writes its file, and how it becomes
//! regions.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use moss_engine::{Segment, Take, TakeHandle, TakeStatus};
use moss_media::{MediaError, Peaks, Recorder, Store};
use moss_model::{
    ClipId, EditError, Editor, FileHash, Loop, NewRecording, TICKS_PER_SHOWN_TICK, TICKS_PER_WHOLE,
    TrackId, TrackKind,
};

use super::place::{Facts, Stretch};
use crate::SessionError;
use crate::state::file_hash;

/// How often the writer looks for new samples.
const PAUSE: Duration = Duration::from_millis(15);
/// How often the waveform grows.
const PREVIEW: Duration = Duration::from_millis(50);

/// What the thread that writes or stores a file says.
pub(super) enum Report {
    /// The waveform so far, and where the music has jumped.
    Growing(Arc<Peaks>, Vec<Segment>),
    /// The last one.
    Done(Result<Written, MediaError>),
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
    pub reports: mpsc::Receiver<Report>,
    /// `None` for a file that was complete before.
    handle: Option<TakeHandle>,
    is_unwanted: Arc<AtomicBool>,
}

impl AudioTake {
    /// Makes the file and the thread that writes it. Start the transport afterwards.
    pub fn start(
        folder: &Path,
        facts: Facts,
        store: Store,
        start_take: impl FnOnce() -> Take,
    ) -> Result<Self, SessionError> {
        let failed = |error| SessionError::Io("The recording could not be written", error);
        fs::create_dir_all(folder).map_err(failed)?;
        let path = folder.join(new_name());
        // The note first: a file without one has no place in the project.
        write_note(&path, &facts).map_err(failed)?;
        let take = start_take();
        let recorder = Recorder::create(&path, take.sample_rate(), take.channels().into())
            .inspect_err(|_| remove(&path))?;
        let handle = take.handle();
        let (reports_in, reports) = mpsc::channel();
        let is_unwanted = Arc::<AtomicBool>::default();
        let writer = Writer {
            take,
            recorder,
            path: path.clone(),
            facts: facts.clone(),
            store,
            reports: reports_in,
            is_unwanted: is_unwanted.clone(),
        };
        std::thread::Builder::new()
            .name("moss recording".into())
            .spawn(move || writer.run())
            .inspect_err(|_| remove(&path))
            .map_err(failed)?;
        Ok(Self {
            path,
            facts,
            peaks: None,
            reports,
            handle: Some(handle),
            is_unwanted,
        })
    }

    /// Puts a file into the store that is complete already.
    pub fn of_file(
        path: &Path,
        facts: Facts,
        frames: u64,
        store: Store,
    ) -> Result<Self, SessionError> {
        let (reports_in, reports) = mpsc::channel();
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
            let _ = reports_in.send(Report::Done(written));
        };
        let started = std::thread::Builder::new().spawn(work);
        started.map_err(|e| SessionError::Io("The recording could not be recovered", e))?;
        Ok(Self {
            path: path.to_owned(),
            facts,
            peaks: None,
            reports,
            handle: None,
            is_unwanted: Arc::default(),
        })
    }

    /// Takes what the writer has said. Returns the file when it is complete.
    pub fn look(&mut self) -> Option<Result<Written, MediaError>> {
        while let Ok(report) = self.reports.try_recv() {
            if let Some(done) = self.hear(report) {
                return Some(done);
            }
        }
        None
    }

    /// Waits for the file, at most for `time`.
    pub fn wait(&mut self, time: Duration) -> Option<Result<Written, MediaError>> {
        let deadline = Instant::now() + time;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let report = self.reports.recv_timeout(left).ok()?;
            if let Some(done) = self.hear(report) {
                return Some(done);
            }
        }
    }

    fn hear(&mut self, report: Report) -> Option<Result<Written, MediaError>> {
        match report {
            Report::Growing(peaks, segments) => {
                self.peaks = Some(peaks);
                self.facts.segments = segments;
                None
            }
            Report::Done(written) => Some(written.map(|mut written| {
                // Only this side knows when it was stopped.
                written.facts.until = self.facts.until;
                written
            })),
        }
    }

    /// With what is at the microphone now. `until` is what is heard now, and in
    /// which pass.
    pub fn stop(&mut self, until: Option<(f64, u32)>) {
        self.facts.until = until;
        if let Some(handle) = &self.handle {
            handle.stop();
        }
    }

    /// The writer may still write to the file, but nobody finds it any more.
    pub fn throw_away(self) {
        self.is_unwanted.store(true, Relaxed);
        if let Some(handle) = &self.handle {
            handle.stop();
        }
        remove(&self.path);
    }
}

/// On a thread of its own, because disks can be slow.
struct Writer {
    take: Take,
    recorder: Recorder,
    path: PathBuf,
    facts: Facts,
    store: Store,
    reports: mpsc::Sender<Report>,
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
            reports,
            is_unwanted,
            ..
        } = self;
        if is_unwanted.load(Relaxed) {
            drop(recorder);
            // There can be a new note.
            return remove(&path);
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
        let _ = reports.send(Report::Done(written));
    }

    /// Copies the samples to the file until the take is over. Returns its length.
    fn copy(&mut self) -> Result<u64, MediaError> {
        let channels = usize::from(self.take.channels());
        let handle = self.take.handle();
        // Room for a second.
        let mut samples = vec![0.0; self.take.sample_rate() as usize * channels];
        let mut frames = 0;
        let mut shown = Instant::now();
        loop {
            let is_over = handle.status() != TakeStatus::Recording;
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
            } else if is_over || self.is_unwanted.load(Relaxed) {
                return Ok(frames);
            } else {
                std::thread::sleep(PAUSE);
            }
            if shown.elapsed() >= PREVIEW {
                shown = Instant::now();
                let peaks = Arc::new(self.recorder.peaks().clone());
                let segments = self.facts.segments.clone();
                // The project may be closing.
                let _ = self.reports.send(Report::Growing(peaks, segments));
            }
        }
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

/// A name that no other take has, also from an earlier run of Moss.
fn new_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Relaxed);
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let millis = since.unwrap_or_default().as_millis();
    format!("{millis}-{}-{number}.caf", std::process::id())
}

/// Where the note about a file is.
pub(super) fn note_of(path: &Path) -> PathBuf {
    path.with_extension("txt")
}

fn write_note(path: &Path, facts: &Facts) -> io::Result<()> {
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
