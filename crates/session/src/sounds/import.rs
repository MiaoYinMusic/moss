//! Copies audio files into the project.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use moss_media::{Format, Sound, Store, write_wav};
use moss_model::{FileHash, NewRecording, TrackId, TrackKind};

use super::task::{Signals, Task};
use super::temporary::TemporaryFile;
use super::{SampleTarget, api::Import};
use crate::state::{Core, extension_of, file_hash};
use crate::{Job, JobKind, SAMPLE_RATE, SessionError};

/// One after the other, so that several files that are dropped together come in
/// their order.
#[derive(Default)]
pub(super) struct Imports {
    current: Option<(Import, Task<Imported>)>,
    waiting: VecDeque<Import>,
}

struct Imported {
    file: FileHash,
    sound: Sound,
}

impl Imports {
    /// Goes on with what was not finished when the project was closed.
    pub fn open(&mut self, core: &mut Core) {
        let Some(list) = list_of(core) else { return };
        let Ok(text) = fs::read_to_string(&list) else {
            return;
        };
        // What does not work now will not work the next time, either.
        let _ = fs::remove_file(list);
        for import in text.lines().filter_map(parse) {
            let name = file_name(&import.path);
            if let Err(error) = self.add(core, import) {
                core.notice(format!("“{name}” was not imported. {error}"));
            }
        }
    }

    /// The project closes. Writes down what is not finished, so that it goes on the
    /// next time. Returns the names of what would be lost.
    pub fn close(self, core: &Core) -> Vec<String> {
        let current = self.current.map(|(import, _)| import);
        let imports: Vec<_> = current.into_iter().chain(self.waiting).collect();
        // A project that is not on disk is gone with all that is in it.
        let Some(list) = list_of(core).filter(|_| !imports.is_empty()) else {
            return Vec::new();
        };
        let text: String = imports.iter().filter_map(encode).collect();
        let write = || {
            let folder = list.parent().unwrap_or(Path::new("."));
            fs::create_dir_all(folder)?;
            fs::write(&list, text)
        };
        let is_written = write().is_ok();
        let lost = imports
            .iter()
            .filter(|it| !is_written || encode(it).is_none());
        lost.map(|import| format!("the file “{}”", file_name(&import.path)))
            .collect()
    }

    pub fn add(&mut self, core: &Core, import: Import) -> Result<(), SessionError> {
        let problem = |error| SessionError::Io("This file cannot be read", error);
        if !import.path.metadata().map_err(problem)?.is_file() {
            return Err(SessionError::say(
                "This is a folder. Choose the audio files in it.",
            ));
        }
        if let Some(track) = import.track
            && core.track_kind(track) == Some(TrackKind::Instrument)
        {
            return Err(SessionError::say(
                "Audio cannot lie on a software instrument track. Drop it on an audio track, or \
                 below all tracks to get a new one.",
            ));
        }
        self.waiting.push_back(import);
        self.start_next(core);
        Ok(())
    }

    fn start_next(&mut self, core: &Core) {
        if self.current.is_none()
            && let Some(import) = self.waiting.pop_front()
        {
            let (path, store) = (import.path.clone(), core.store.clone());
            let task = Task::start(move |signals| fetch(&path, &store, signals));
            self.current = Some((import, task));
        }
    }

    /// The file has to go into another store than the one it was meant for.
    pub fn store_changed(&mut self, core: &Core) {
        if let Some((import, _)) = self.current.take() {
            self.waiting.push_front(import);
            self.start_next(core);
        }
    }

    /// Returns a file that is in the store and in the project now.
    pub fn tick(&mut self, core: &mut Core) -> Option<(FileHash, Sound)> {
        let (_, task) = self.current.as_ref()?;
        let result = task.poll()?;
        let (import, _) = self.current.take()?;
        self.start_next(core);
        let result = result.and_then(|imported| {
            place(core, &import, &imported)?;
            Ok((imported.file, imported.sound))
        });
        let failed = |error: SessionError| {
            let name = file_name(&import.path);
            core.notice(format!("“{name}” was not imported. {error}"));
        };
        result.map_err(failed).ok()
    }

    pub fn is_empty(&self) -> bool {
        self.current.is_none()
    }

    pub fn jobs(&self) -> impl Iterator<Item = Job> {
        let current = (self.current.iter()).map(|(import, task)| (import, Some(task.progress())));
        let waiting = self.waiting.iter().map(|import| (import, None));
        current.chain(waiting).map(|(import, fraction)| Job {
            kind: JobKind::Importing,
            name: file_name(&import.path),
            fraction,
        })
    }
}

/// Where a project remembers its imports while it is closed.
fn list_of(core: &Core) -> Option<PathBuf> {
    Some(core.unfinished_folder()?.join("imports.txt"))
}

/// `None` for a name that does not fit into a line of text.
fn encode(import: &Import) -> Option<String> {
    let path = import.path.to_str().filter(|path| !path.contains('\n'))?;
    if let Some(target) = import.sample {
        let key = match target {
            SampleTarget::New => "new".to_owned(),
            SampleTarget::Slot(slot) => format!("s{:032x}", slot.raw()),
            SampleTarget::Track(track) => format!("t{:032x}", track.raw()),
        };
        return Some(format!("sample {key} {path}\n"));
    }
    let track = import.track.map_or(0, TrackId::raw);
    Some(format!("{track:032x} {} {path}\n", import.at))
}

fn parse(line: &str) -> Option<Import> {
    let mut parts = line.splitn(3, ' ');
    let first = parts.next()?;
    if first == "sample" {
        let key = parts.next()?;
        let number = || u128::from_str_radix(key.get(1..)?, 16).ok();
        let target = match key {
            "new" => SampleTarget::New,
            _ if key.starts_with('s') => {
                SampleTarget::Slot(moss_model::SlotId::from_raw(number()?))
            }
            _ if key.starts_with('t') => SampleTarget::Track(TrackId::from_raw(number()?)),
            _ => return None,
        };
        return Some(Import {
            path: parts.next()?.into(),
            track: None,
            at: 0,
            sample: Some(target),
        });
    }
    let track = u128::from_str_radix(first, 16).ok()?;
    Some(Import {
        sample: None,
        track: (track != 0).then(|| TrackId::from_raw(track)),
        at: parts.next()?.parse().ok()?,
        path: parts.next()?.into(),
    })
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Makes a region of it, and a track if it has none.
fn place(core: &mut Core, import: &Import, imported: &Imported) -> Result<(), SessionError> {
    let name = import
        .path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let recording = NewRecording {
        file: imported.file,
        frames: imported.sound.samples.len() as u64 / 2,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    if let Some(target) = import.sample {
        let z = moss_model::Zone::new(imported.file, recording.frames);
        super::sampler::put(core, target, &name, z)?;
        return Ok(());
    }
    // Somebody may have deleted the track meanwhile.
    let is_there = |track: &_| core.track_kind(*track) == Some(TrackKind::Audio);
    let track = import.track.filter(is_there);
    core.editor.group("Import Audio", |editor| {
        let track = match track {
            Some(track) => track,
            None => editor.add_track(TrackKind::Audio, &name, None)?,
        };
        editor.add_recording(track, recording, import.at, import.at, &name)
    })?;
    Ok(())
}

/// Reads a file, and puts it into the store as it is.
fn fetch(path: &Path, store: &Store, signals: &Signals) -> Result<Imported, SessionError> {
    let sound = Sound::load(path, SAMPLE_RATE, |done| signals.report(0.9 * done as f32))?;
    if sound.samples.is_empty() {
        return Err(SessionError::say("There is no sound in it."));
    }
    let mut start = Vec::new();
    let problem = |error| SessionError::Io("It cannot be read", error);
    let file = File::open(path).map_err(problem)?;
    file.take(12).read_to_end(&mut start).map_err(problem)?;
    let extension = extension_of(&start);
    let has_this = |found: &std::ffi::OsStr| found.eq_ignore_ascii_case(extension);
    let hash = if extension == "state" {
        // Others would not know that it is audio: an MP3 without a title, for
        // example.
        let copy = TemporaryFile::new("wav");
        write_wav(copy.path(), &sound.samples, SAMPLE_RATE, 2, Format::Float32)?;
        store.put_file(copy.path())?
    } else if path.extension().is_some_and(has_this) {
        store.put_file(path)?
    } else {
        // The store takes the extension from the name.
        let copy = TemporaryFile::new(extension);
        std::fs::copy(path, copy.path()).map_err(problem)?;
        store.put_file(copy.path())?
    };
    Ok(Imported {
        file: file_hash(hash),
        sound,
    })
}
