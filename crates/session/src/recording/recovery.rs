//! Recordings that a crash has cut off.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::time::SystemTime;

use moss_model::Bpm;

use super::api::InterruptedRecording;
use super::place::{Facts, seconds};
use super::take::note_of;

/// Where files go that nobody wants.
const DISCARDED: &str = "discarded";

/// What [`moss_media::Recorder`] writes before the samples.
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
        let mut file = File::open(path)?;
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
        let note = fs::read_to_string(note_of(path)).ok();
        let facts = note.as_deref().and_then(Facts::parse);
        Ok(Self {
            facts: facts.unwrap_or_else(|| Facts::of_lost_file(rate, bpm)),
            frames: bytes / (4 * u64::from(channels)),
        })
    }

    /// How long the music is, without the count-in.
    fn seconds(&self) -> f64 {
        let stretches = self.facts.stretches(self.frames);
        let ticks: i64 = stretches.iter().map(|s| s.end - s.start).sum();
        seconds(ticks as f64, self.facts.bpm)
    }
}

/// `None` if it cannot be read or has no music.
pub(super) fn look_at(path: &Path, bpm: Bpm) -> Option<InterruptedRecording> {
    let unfinished = Unfinished::read(path, bpm).ok()?;
    let seconds = unfinished.seconds();
    let modified = fs::metadata(path).and_then(|data| data.modified());
    (seconds > 0.0).then(|| InterruptedRecording {
        path: path.to_owned(),
        when: modified.unwrap_or(SystemTime::UNIX_EPOCH),
        seconds,
        track: unfinished.facts.track_name,
    })
}

/// Looks for files that were never completed. Those without any music are put away.
pub(super) fn find(folder: &Path, bpm: Bpm) -> Vec<InterruptedRecording> {
    // Usually there is no such folder, because nothing was recorded yet.
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let files = entries.map(|entry| entry.path());
    let mut found: Vec<_> = files
        .filter(|path| path.extension().is_some_and(|extension| extension == "caf"))
        .filter_map(|path| {
            let recording = look_at(&path, bpm);
            if recording.is_none() {
                // If this fails, it is looked at again the next time.
                let _ = discard(&path);
            }
            recording
        })
        .collect();
    found.sort_by_key(|recording| recording.when);
    found
}

/// Moves a file with its note to where it is not found any more.
pub(super) fn discard(path: &Path) -> io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new(".")).join(DISCARDED);
    fs::create_dir_all(&folder)?;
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
