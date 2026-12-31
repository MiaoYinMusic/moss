//! Recordings that a crash has cut off.

use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use moss_project_model::{Bpm, Editor, Landed, project_file};

use super::audio_take::note_of;
use super::controls::InterruptedRecording;
use super::notes;
use super::take_placement::{Facts, Stretch, passes};
use crate::state::UNFINISHED;

/// Where files go that nobody wants.
const DISCARDED: &str = "discarded";

/// The extensions of unfinished recordings.
pub(super) const AUDIO: &str = "caf";
pub(super) const NOTES: &str = "notes";

/// What [`moss_media_files::Recorder`] writes before the samples.
pub(super) const HEADER: usize = 68;

pub(super) fn read_header(file: &mut fs::File) -> io::Result<([u8; HEADER], f64, u32)> {
    let mut header = [0; HEADER];
    file.read_exact(&mut header)?;
    let field = |at: usize| header[at..].first_chunk::<4>().copied().unwrap_or_default();
    let rate = u64::from(u32::from_be_bytes(field(20))) << 32;
    let rate = f64::from_bits(rate | u64::from(u32::from_be_bytes(field(24))));
    let channels = u32::from_be_bytes(field(44));
    if &header[..4] != b"caff" || !(1.0..1e7).contains(&rate) || !(1..=2).contains(&channels) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok((header, rate, channels))
}

/// An unfinished file with what is known about it.
pub(super) struct Unfinished {
    pub facts: Facts,
    pub frames: u64,
}

impl Unfinished {
    /// The audio alone, as if there was no note beside it. `bpm` is the tempo of the project.
    pub fn without_note(path: &Path, bpm: Bpm) -> io::Result<Self> {
        let mut file = project_file::open(path)?;
        let (_, rate, channels) = read_header(&mut file)?;
        // The length is written last, so it is not there after a crash.
        let bytes = file
            .metadata()?
            .len()
            .checked_sub(HEADER as u64)
            .ok_or(ErrorKind::UnexpectedEof)?;
        let frames = bytes / (4 * u64::from(channels));
        let mut lost = Self {
            facts: Facts::of_lost_file(rate, bpm),
            frames,
        };
        lost.place();
        Ok(lost)
    }

    /// `bpm` is the tempo of the project, for a file without a note.
    pub fn read(path: &Path, bpm: Bpm) -> io::Result<Self> {
        let mut unfinished = Self::without_note(path, bpm)?;
        let facts = match project_file::read(&note_of(path)) {
            Ok(bytes) => std::str::from_utf8(&bytes).ok().and_then(Facts::parse),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            // A read error in the note does not make the audio torn.
            Err(error) if is_torn(&error) => return Err(io::Error::other(error)),
            Err(error) => return Err(error),
        };
        if let Some(facts) = facts {
            unfinished.facts = facts;
            unfinished.place();
        }
        Ok(unfinished)
    }

    /// A crash may have prevented the session from placing a file recorded
    /// while the output was stalled. Offer it just as on a normal stop.
    fn place(&mut self) {
        if let Some(facts) = self.facts.without_place(self.frames) {
            self.facts = facts;
        }
    }

    /// How long the music is, without the count-in.
    fn seconds(&self) -> f64 {
        let stretches = self.facts.stretches(self.frames);
        passes(&stretches)
            .filter(Stretch::has_music)
            .map(|s| self.facts.tempo.frames_between(s.start, s.end))
            .sum::<f64>()
            / crate::SAMPLE_RATE
    }
}

/// Whether notes are in it, and no sound.
pub(super) fn has_notes(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == NOTES)
}

/// `Ok(None)` if it has no music. `read` is for audio.
pub(super) fn look_at(
    path: &Path,
    editor: &Editor,
    read: fn(&Path, Bpm) -> io::Result<Unfinished>,
) -> io::Result<Option<InterruptedRecording>> {
    let project = editor.project();
    let bpm = project.bpm();
    let (seconds, track) = match has_notes(path) {
        true => {
            let take = notes::read(path, editor)?;
            if take.is_empty() && take.rides.is_none() {
                return Ok(None);
            }
            (take.seconds(project.tempo()), take.track_name)
        }
        false => {
            let unfinished = read(path, bpm)?;
            (unfinished.seconds(), unfinished.facts.track_name)
        }
    };
    let modified = fs::metadata(path).and_then(|data| data.modified());
    Ok((seconds > 0.0).then(|| InterruptedRecording {
        path: path.to_owned(),
        when: modified.unwrap_or(SystemTime::UNIX_EPOCH),
        seconds,
        track,
    }))
}

fn is_recording(path: &Path) -> bool {
    has_notes(path) || path.extension().is_some_and(|it| it == AUDIO)
}

fn is_torn(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::InvalidData | ErrorKind::UnexpectedEof
    )
}

/// Whether a crash has left one in this project, which nobody has to open. `None` if the disk
/// does not say.
pub(crate) fn is_left_in(project: &Path) -> Option<bool> {
    let files = match fs::read_dir(project.join(UNFINISHED)) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Some(false),
        files => files.ok()?,
    };
    let files: Result<Vec<_>, _> = files.collect();
    Some(files.ok()?.iter().any(|file| is_recording(&file.path())))
}

#[derive(Default)]
pub(super) struct Scan {
    pub recordings: Vec<InterruptedRecording>,
    pub landed: Vec<(PathBuf, Landed)>,
    pub unreadable: bool,
}

/// Looks for interrupted recordings and safety copies of takes already in the project.
pub(super) fn find(folder: &Path, editor: &Editor) -> Scan {
    let mut scan = Scan::default();
    let entries = match project_file::check_directory(folder).and_then(|()| fs::read_dir(folder)) {
        Ok(entries) => entries,
        Err(error) => {
            // Usually there is no such folder, because nothing was recorded yet.
            scan.unreadable = error.kind() != ErrorKind::NotFound;
            return scan;
        }
    };
    for entry in entries {
        let Ok(entry) = entry else {
            scan.unreadable = true;
            continue;
        };
        let path = entry.path();
        if !is_recording(&path) {
            continue;
        }
        match entry.file_type() {
            Ok(ty) if ty.is_file() => {}
            Ok(_) => continue,
            Err(_) => {
                scan.unreadable = true;
                continue;
            }
        }
        if let Some(take) = editor.landed(&path) {
            scan.landed.push((path, take));
            continue;
        }
        match look_at(&path, editor, Unfinished::read) {
            Ok(Some(recording)) => scan.recordings.push(recording),
            Err(error) if !is_torn(&error) => scan.unreadable = true,
            Ok(None) | Err(_) => {
                let _ = discard(&path);
            }
        }
    }
    scan.recordings.sort_by_key(|recording| recording.when);
    scan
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
