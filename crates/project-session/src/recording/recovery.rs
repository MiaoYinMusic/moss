//! Recordings that a crash has cut off.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use moss_project_model::{Bpm, Editor, Landed, project_file};

use super::audio_take::note_of;
use super::controls::InterruptedRecording;
use super::notes;
use super::take_placement::Facts;
use crate::state::UNFINISHED;

/// Where files go that nobody wants.
const DISCARDED: &str = "discarded";

/// The extensions of unfinished recordings.
pub(super) const AUDIO: &str = "caf";
pub(super) const NOTES: &str = "notes";

/// What [`moss_media_files::Recorder`] writes before the samples.
const HEADER: u64 = 68;

/// An unfinished file with what is known about it.
pub(super) struct Unfinished {
    pub facts: Facts,
    pub frames: u64,
}

impl Unfinished {
    /// `bpm` is the tempo of the project, for a file without a note.
    pub fn read(path: &Path, bpm: Bpm) -> io::Result<Self> {
        let mut header = [0; HEADER as usize];
        let mut file = project_file::open(path)?;
        file.read_exact(&mut header)?;
        // The length is written last, so it is not there after a crash.
        let bytes = file.metadata()?.len() - HEADER;
        let field = |at: usize| header[at..].first_chunk::<4>().copied().unwrap_or_default();
        let rate = u64::from(u32::from_be_bytes(field(20))) << 32;
        let rate = f64::from_bits(rate | u64::from(u32::from_be_bytes(field(24))));
        let channels = u32::from_be_bytes(field(44));
        if &header[..4] != b"caff" || !(1.0..1e7).contains(&rate) || !(1..=2).contains(&channels) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let note = project_file::read(&note_of(path))
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok());
        let facts = note.as_deref().and_then(Facts::parse);
        let facts = facts.unwrap_or_else(|| Facts::of_lost_file(rate, bpm));
        let frames = bytes / (4 * u64::from(channels));
        // A crash may have prevented the session from placing a file recorded
        // while the output was stalled. Offer it just as on a normal stop.
        let facts = facts.without_place(frames).unwrap_or(facts);
        Ok(Self { facts, frames })
    }

    /// How long the music is, without the count-in.
    fn seconds(&self) -> f64 {
        let stretches = self.facts.stretches(self.frames);
        stretches
            .iter()
            .map(|s| self.facts.tempo.frames_between(s.start, s.end))
            .sum::<f64>()
            / crate::SAMPLE_RATE
    }
}

/// Whether notes are in it, and no sound.
pub(super) fn has_notes(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == NOTES)
}

/// `None` if it cannot be read or has no music.
pub(super) fn look_at(path: &Path, editor: &Editor) -> Option<InterruptedRecording> {
    let project = editor.project();
    let bpm = project.bpm();
    let (seconds, track) = match has_notes(path) {
        true => {
            let take = notes::read(path, editor).ok()?;
            if take.is_empty() && take.rides.is_none() {
                return None;
            }
            (take.seconds(project.tempo()), take.track_name)
        }
        false => {
            let unfinished = Unfinished::read(path, bpm).ok()?;
            (unfinished.seconds(), unfinished.facts.track_name)
        }
    };
    let modified = fs::metadata(path).and_then(|data| data.modified());
    (seconds > 0.0).then(|| InterruptedRecording {
        path: path.to_owned(),
        when: modified.unwrap_or(SystemTime::UNIX_EPOCH),
        seconds,
        track,
    })
}

fn is_recording(path: &Path) -> bool {
    has_notes(path) || path.extension().is_some_and(|it| it == AUDIO)
}

/// Whether a crash has left one in this project, which nobody has to open. `None` if the disk
/// does not say.
pub(crate) fn is_left_in(project: &Path) -> Option<bool> {
    let files = match fs::read_dir(project.join(UNFINISHED)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(false),
        files => files.ok()?,
    };
    let files: Result<Vec<_>, _> = files.collect();
    Some(files.ok()?.iter().any(|file| is_recording(&file.path())))
}

/// Looks for files that were never completed. Those without any music are put away. A power cut
/// can also have left the copies of takes that are in the project, and these come second.
pub(super) fn find(
    folder: &Path,
    editor: &Editor,
) -> (Vec<InterruptedRecording>, Vec<(PathBuf, Landed)>) {
    // Usually there is no such folder, because nothing was recorded yet.
    if project_file::check_directory(folder).is_err() {
        return Default::default();
    }
    let mut landed = Vec::new();
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let files = entries
        .filter(|entry| entry.file_type().is_ok_and(|ty| ty.is_file()))
        .map(|entry| entry.path());
    let mut found: Vec<_> = files
        .filter(|path| is_recording(path))
        .filter_map(|path| {
            if let Some(take) = editor.landed(&path) {
                landed.push((path, take));
                return None;
            }
            let recording = look_at(&path, editor);
            if recording.is_none() {
                // If this fails, it is looked at again the next time.
                let _ = discard(&path);
            }
            recording
        })
        .collect();
    found.sort_by_key(|recording| recording.when);
    (found, landed)
}

/// Moves a file with its note to where it is not found any more.
pub(super) fn discard(path: &Path) -> io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new(".")).join(DISCARDED);
    project_file::directory(&folder)?;
    for path in [path, &note_of(path)] {
        let Some(name) = path.file_name() else {
            continue;
        };
        match fs::rename(path, folder.join(name)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// Copies a file with its note into the folder of another project. Returns where the
/// copy is.
pub(super) fn copy(path: &Path, folder: &Path) -> io::Result<PathBuf> {
    project_file::directory(folder)?;
    let copy = folder.join(path.file_name().unwrap_or_default());
    // The note first: a file without one has no place in the project.
    let note = note_of(path);
    if note.symlink_metadata().is_ok() {
        project_file::copy(&note, &note_of(&copy))?;
    }
    project_file::copy(path, &copy)?;
    Ok(copy)
}
