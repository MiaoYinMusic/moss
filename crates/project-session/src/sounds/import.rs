//! Copies audio files into the project.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use moss_media_files::{Format, Sound, Store, write_wav};
use moss_project_model::{FileHash, NewRecording, TrackId, TrackKind, Zone, ZoneId, project_file};

use super::background_task::{Signals, Task};
use super::dropped_sample;
use super::temporary_file::TemporaryFile;
use crate::sounds::{SampleTarget, controls::Import};
use crate::state::{Core, extension_of, file_hash};
use crate::{Job, JobKind, SAMPLE_RATE, SessionError};

/// One after the other, so that several files that are dropped together come in
/// their order.
#[derive(Default)]
pub(super) struct Imports {
    current: Option<(Import, Task<Vec<Imported>>)>,
    waiting: VecDeque<Import>,
}

struct Imported {
    file: FileHash,
    sound: Sound,
    /// How a Sampler plays it.
    zone: Zone,
}

impl Imported {
    /// For a Sampler. What the file says itself, nobody has to set by hand.
    fn look(mut self, signals: &Signals) -> Self {
        let progress = |p| signals.report(0.9 + 0.1 * p);
        self.zone = dropped_sample::zone(self.file, &self.sound.samples, progress);
        self
    }
}

impl Imports {
    /// Goes on with what was not finished when the project was closed.
    pub fn open(&mut self, core: &mut Core) {
        let Some(project) = core.editor.folder() else {
            return;
        };
        let folder = core.profile.folder().join("imports");
        let list = project
            .local_id()
            .map(|id| folder.join(format!("{id}.txt")));
        if let Some(old) = core.unfinished_folder()
            && project_file::check_directory(&old).is_ok()
            && old.join("imports.txt").symlink_metadata().is_ok()
            && !list
                .as_ref()
                .is_ok_and(|list| already_notified(&folder, list))
        {
            core.notice(IGNORED);
        }
        let Ok(list) = list else { return };
        if project_file::check_directory(&folder).is_err() {
            return;
        }
        let list = if list.exists() {
            list
        } else if let Some(old) = previous_list(&folder, &list) {
            old
        } else {
            return;
        };
        let Ok(text) = project_file::open(&list).and_then(std::io::read_to_string) else {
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
        let Some(project) = core.editor.folder().filter(|_| !imports.is_empty()) else {
            return Vec::new();
        };
        let text: String = imports.iter().filter_map(encode).collect();
        let write = || {
            let folder = core.profile.folder().join("imports");
            project_file::directory(&folder)?;
            project_file::write(&folder.join(format!("{}.txt", project.local_id()?)), text)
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
            let rest = import.rest.clone();
            let is_sample = import.sample.is_some();
            let task = Task::start(move |signals| {
                std::iter::once(path)
                    .chain(rest)
                    .map(|path| {
                        let imported = fetch(&path, &store, signals, false)?;
                        Ok(match is_sample {
                            true => imported.look(signals),
                            false => imported,
                        })
                    })
                    .collect()
            });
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
    pub fn tick(&mut self, core: &mut Core) -> Option<Vec<(FileHash, Sound)>> {
        let (_, task) = self.current.as_ref()?;
        let result = task.poll()?;
        let (import, _) = self.current.take()?;
        self.start_next(core);
        let result = result.and_then(|imported| {
            match import.sample {
                Some(target) => {
                    core.editor.group("Load Samples", |e| {
                        let (_, slot) =
                            super::sampler::destination(e, target, &stem(&import.path))?;
                        for (path, item) in std::iter::once(&import.path)
                            .chain(&import.rest)
                            .zip(&imported)
                        {
                            e.add_chromatic_zone(slot, item.zone, &file_name(path))?;
                        }
                        Ok(())
                    })?;
                }
                None => {
                    let track = import
                        .track
                        .filter(|&id| core.track_kind(id) == Some(TrackKind::Audio));
                    crate::session::job_edit(&mut core.editor, None, "Import Audio", |e| {
                        place(e, &import.path, track, import.at, &imported[0])
                    })?;
                }
            }
            Ok(imported
                .into_iter()
                .map(|item| (item.file, item.sound))
                .collect())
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

/// An agent owns this task. Closing the connection drops it, so it cannot
/// be resumed as a manual import when the project opens again.
pub struct FileImport {
    task: Task<Content>,
    track: Option<TrackId>,
    at: i64,
    project: Option<PathBuf>,
    /// `None` if a person has chosen the files in a window.
    by: Option<crate::AgentEdit>,
    /// As long as this is there, nobody goes to another alternative.
    _is_under_way: Rc<()>,
}

/// What becomes of files for a Sampler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleUse {
    /// They take turns with this sample.
    Turns(ZoneId),
    /// The first one comes in the place of this file, if the sample still has it. Its keys and its
    /// sound stay, and its loop goes, because that was in the old file.
    Instead(ZoneId, FileHash),
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Audio,
    Midi,
    Sample,
}

enum Content {
    Audio(Vec<(PathBuf, Imported)>),
    Midi(PathBuf, moss_media_files::midi_file::Song),
}

impl FileImport {
    pub fn progress(&self) -> f32 {
        self.task.progress()
    }

    pub fn start(
        session: &crate::Session,
        path: PathBuf,
        track: Option<TrackId>,
        at: i64,
        midi: bool,
        by: crate::AgentEdit,
    ) -> Self {
        Self::start_many(session, vec![path], track, at, midi, by)
    }

    pub fn start_many(
        session: &crate::Session,
        paths: Vec<PathBuf>,
        track: Option<TrackId>,
        at: i64,
        midi: bool,
        by: crate::AgentEdit,
    ) -> Self {
        let what = if midi { What::Midi } else { What::Audio };
        Self::start_as(session, paths, track, at, what, Some(by))
    }

    /// For [`Self::poll_zone`].
    pub fn start_sample(session: &crate::Session, path: PathBuf, by: crate::AgentEdit) -> Self {
        Self::start_as(session, vec![path], None, 0, What::Sample, Some(by))
    }

    /// For [`Self::poll_samples`].
    pub fn start_samples(session: &crate::Session, paths: Vec<PathBuf>) -> Self {
        Self::start_as(session, paths, None, 0, What::Sample, None)
    }

    fn start_as(
        session: &crate::Session,
        paths: Vec<PathBuf>,
        track: Option<TrackId>,
        at: i64,
        what: What,
        by: Option<crate::AgentEdit>,
    ) -> Self {
        let midi = what == What::Midi;
        let store = session.core.store.clone();
        let project = session.path();
        let task = Task::start(move |signals| {
            if !(1..=64).contains(&paths.len()) || (paths.len() > 1 && (midi || track.is_some())) {
                return Err(SessionError::say(
                    "Choose one file, or up to 64 recordings on new tracks.",
                ));
            }
            let problem = |e| SessionError::Io("Check the file and try importing again", e);
            if midi {
                let path = &paths[0];
                let file = open_visible(path)?;
                let mut bytes = vec![];
                file.take(64 * 1024 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(problem)?;
                if bytes.len() > 64 * 1024 * 1024 {
                    return Err(SessionError::say(
                        "Import MIDI files larger than 64 MiB in parts.",
                    ));
                }
                return Ok(Content::Midi(
                    path.clone(),
                    moss_media_files::midi_file::parse(&bytes)?,
                ));
            }
            // The decoder and store open by name. Give them a private copy
            // so a replaced symlink can never change the bytes we share.
            let base = project
                .ok_or_else(|| SessionError::say("Save the project before importing audio."))?;
            let count = paths.len() as f32;
            let mut staged = Vec::new();
            for (i, path) in paths.into_iter().enumerate() {
                let load = || {
                    let mut file = open_visible(&path)?;
                    let mut head = Vec::new();
                    (&mut file)
                        .take(12)
                        .read_to_end(&mut head)
                        .map_err(problem)?;
                    file.rewind().map_err(problem)?;
                    let (copy, mut dest) =
                        TemporaryFile::create(&base.join("import"), extension_of(&head))
                            .map_err(problem)?;
                    std::io::copy(&mut file, &mut dest).map_err(problem)?;
                    drop(dest);
                    let sound = decode(copy.path(), |p| {
                        signals.report(0.9 * (i as f32 + p) / count)
                    })?;
                    Ok::<_, SessionError>((copy, sound))
                };
                let (copy, sound) =
                    load().map_err(|e| SessionError::say(format!("Check file {}. {e}", i + 1)))?;
                staged.push((path, copy, sound));
            }
            // No permanent media until even the last file has decoded.
            let mut audio = Vec::new();
            for (path, copy, sound) in staged {
                if !signals.report(0.9 + 0.1 * audio.len() as f32 / count) {
                    return Err(SessionError::say("Import cancelled."));
                }
                let mut imported = store_sound(copy.path(), &store, sound, true)?;
                if what == What::Sample {
                    imported = imported.look(signals);
                }
                audio.push((path, imported));
            }
            Ok(Content::Audio(audio))
        });
        Self {
            task,
            track,
            at,
            project: session.path(),
            by,
            _is_under_way: session.sounds.pending_file_jobs.clone(),
        }
    }

    /// Use the same visible-file check and private copy as an audio import.
    pub fn poll_zone(
        &self,
        session: &mut crate::Session,
        slot: moss_project_model::SlotId,
        turn_of: Option<moss_project_model::ZoneId>,
    ) -> Option<Result<moss_project_model::ZoneId, SessionError>> {
        let content = self.task.poll()?;
        Some(content.and_then(|content| {
            if session.path() != self.project {
                return Err(SessionError::say(
                    "The project changed. Import the sample again.",
                ));
            }
            let project = session.project();
            let track = project.slot(slot).map(|slot| slot.track);
            if track.is_none_or(|track| project.track(track).is_none()) {
                return Err(SessionError::say(
                    "Choose another Sampler and import the sample again. Somebody has deleted the track of this one.",
                ));
            }
            let Content::Audio(mut files) = content else {
                return Err(SessionError::say("Choose an audio file."));
            };
            let Some((path, audio)) = files.pop().filter(|_| files.is_empty()) else {
                return Err(SessionError::say("Choose one sample."));
            };
            let zone = audio.zone;
            let id = crate::session::job_edit(
                &mut session.core.editor,
                self.by.as_ref(),
                "Load Sample",
                |e| match turn_of {
                    Some(first) => {
                        let sound = e.project().sound(first);
                        let turn = sound.map_or(zone, |sound| sound.zone.taking_turns(zone));
                        e.add_round_robin(first, turn, &file_name(&path))
                    }
                    None => e.add_named_zone(slot, zone, &file_name(&path)),
                },
            )?;
            session.sounds.files.insert(audio.file, audio.sound);
            Ok(id)
        }))
    }

    /// All of them in one step, or none.
    pub fn poll_samples(
        &self,
        session: &mut crate::Session,
        purpose: SampleUse,
    ) -> Option<Result<(), SessionError>> {
        let content = self.task.poll()?;
        Some(content.and_then(|content| {
            let Content::Audio(files) = content else {
                return Err(SessionError::say("Choose an audio file."));
            };
            let (SampleUse::Turns(id) | SampleUse::Instead(id, _)) = purpose;
            // Somebody can have removed it meanwhile, and another song has other samples.
            let sound = session.project().sound(id);
            let old = sound.filter(|_| session.path() == self.project);
            let old = old.ok_or_else(|| {
                SessionError::say("Choose a sample that is still in the project.")
            })?;
            if matches!(purpose, SampleUse::Instead(_, file) if file != old.zone.file) {
                return Err(SessionError::say(
                    "Somebody has changed this sample meanwhile. Try again.",
                ));
            }
            let label = match purpose {
                SampleUse::Turns(_) => "Load Sample",
                SampleUse::Instead(..) => "Replace Sample",
            };
            let editor = &mut session.core.editor;
            crate::session::job_edit(editor, self.by.as_ref(), label, |e| match purpose {
                SampleUse::Turns(id) => files.iter().try_for_each(|(path, audio)| {
                    let turn = old.zone.taking_turns(audio.zone);
                    e.add_round_robin(id, turn, &file_name(path)).map(drop)
                }),
                SampleUse::Instead(id, _) => files.iter().take(1).try_for_each(|(path, audio)| {
                    let zone = Zone {
                        keys: old.zone.keys,
                        velocities: old.zone.velocities,
                        choke: old.zone.choke,
                        ..old.zone.taking_turns(audio.zone)
                    };
                    e.replace_sample(id, zone, &file_name(path))
                }),
            })?;
            for (_, audio) in files {
                session.sounds.files.insert(audio.file, audio.sound);
            }
            Ok(())
        }))
    }

    pub fn poll(
        &self,
        session: &mut crate::Session,
    ) -> Option<Result<Vec<moss_project_model::ClipId>, SessionError>> {
        self.poll_with_remarks(session, &mut Vec::new())
    }

    pub fn poll_with_remarks(
        &self,
        session: &mut crate::Session,
        remarks: &mut Vec<String>,
    ) -> Option<Result<Vec<moss_project_model::ClipId>, SessionError>> {
        let content = self.task.poll()?;
        Some(content.and_then(|content| {
            if session.path() != self.project {
                return Err(SessionError::say(
                    "The project changed. Import the file again.",
                ));
            }
            match content {
                Content::Midi(path, song) => {
                    session.place_midi(&path, self.at, song, self.by.as_ref(), remarks)
                }
                Content::Audio(files) => {
                    let track = self
                        .track
                        .filter(|&id| session.core.track_kind(id) == Some(TrackKind::Audio));
                    let ids = crate::session::job_edit(
                        &mut session.core.editor,
                        self.by.as_ref(),
                        "Import Audio",
                        |e| {
                            files
                                .iter()
                                .map(|(path, audio)| place(e, path, track, self.at, audio))
                                .collect()
                        },
                    )?;
                    for (_, audio) in files {
                        session.sounds.files.insert(audio.file, audio.sound);
                    }
                    Ok(ids)
                }
            }
        }))
    }
}

fn open_visible(path: &Path) -> Result<File, SessionError> {
    let refused =
        || SessionError::say("Give the absolute path of a regular file outside hidden folders.");
    let visible = |p: &Path| {
        p.is_absolute()
            && p.components()
                .all(|part| !part.as_os_str().as_encoded_bytes().starts_with(b"."))
    };
    if !visible(path) {
        return Err(refused());
    }
    let open_error = |error: io::Error| {
        if error.kind() == io::ErrorKind::NotFound {
            SessionError::say(format!(
                "File not found at {}. Give the full path of an existing file.",
                path.display()
            ))
        } else {
            SessionError::Io("Check the file and try importing again", error)
        }
    };
    let resolved = path.canonicalize().map_err(open_error)?;
    if !visible(&resolved) || !resolved.metadata().map_err(open_error)?.is_file() {
        return Err(refused());
    }
    let file = File::open(&resolved).map_err(open_error)?;
    let meta = file.metadata().map_err(open_error)?;
    let check = resolved.canonicalize().map_err(open_error)?;
    let found = project_file::id_at(&check).map_err(open_error)?;
    if check != resolved
        || !meta.is_file()
        || found != project_file::id_of(&file).map_err(open_error)?
    {
        return Err(refused());
    }
    Ok(file)
}

// The old list can name any file on this Mac. Never even read it.
fn already_notified(folder: &Path, list: &Path) -> bool {
    if project_file::directory(folder).is_err() {
        return false;
    }
    let marker = list.with_extension("ignored");
    if marker.symlink_metadata().is_ok() {
        return true;
    }
    let _ = project_file::write(&marker, []);
    false
}

/// Older builds prefixed the name with the device number at shutdown.
/// Look only in this profile, never inside a project supplied by somebody else.
fn previous_list(folder: &Path, list: &Path) -> Option<PathBuf> {
    let name = list.file_name()?.to_str()?;
    fs::read_dir(folder).ok()?.flatten().find_map(|entry| {
        let file = entry.file_name();
        let (device, rest) = file.to_str()?.split_once('-')?;
        (rest == name && device.parse::<u64>().is_ok()).then(|| entry.path())
    })
}

const IGNORED: &str = "Moss ignored the unfinished imports in this project folder. Import the files again if you need them.";

/// `None` for a name that does not fit into a line of text.
fn encode(import: &Import) -> Option<String> {
    let path = import.path.to_str().filter(|path| !path.contains('\n'))?;
    if let Some(target) = import.sample {
        let key = match target {
            SampleTarget::New => "new".to_owned(),
            SampleTarget::Slot(slot) => format!("s{:032x}", slot.raw()),
            SampleTarget::Track(track) => format!("t{:032x}", track.raw()),
        };
        if !import.rest.is_empty() {
            let paths: Vec<_> = std::iter::once(&import.path)
                .chain(&import.rest)
                .map(|p| p.to_str())
                .collect::<Option<_>>()?;
            if paths.iter().any(|s| s.contains(['\n', '\t'])) {
                return None;
            }
            let paths = paths.join("\t");
            return Some(format!("samples {key} {paths}\n"));
        }
        return Some(format!("sample {key} {path}\n"));
    }
    let track = import.track.map_or(0, TrackId::raw);
    Some(format!("{track:032x} {} {path}\n", import.at))
}

fn parse(line: &str) -> Option<Import> {
    let mut parts = line.splitn(3, ' ');
    let first = parts.next()?;
    if matches!(first, "sample" | "samples") {
        let key = parts.next()?;
        let number = || u128::from_str_radix(key.get(1..)?, 16).ok();
        let target = match key {
            "new" => SampleTarget::New,
            _ if key.starts_with('s') => {
                SampleTarget::Slot(moss_project_model::SlotId::from_raw(number()?))
            }
            _ if key.starts_with('t') => SampleTarget::Track(TrackId::from_raw(number()?)),
            _ => return None,
        };
        let path = parts.next()?;
        let mut paths: Vec<PathBuf> = if first == "samples" {
            path.split('\t').map(PathBuf::from).collect()
        } else {
            vec![path.into()]
        };

        return Some(Import {
            path: paths.remove(0),
            rest: paths,
            track: None,
            at: 0,
            sample: Some(target),
        });
    }
    let track = u128::from_str_radix(first, 16).ok()?;
    Some(Import {
        rest: vec![],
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

fn stem(path: &Path) -> String {
    let name = path.file_stem().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Makes a region of it, and a track if it has none.
fn place(
    editor: &mut moss_project_model::Editor,
    path: &Path,
    track: Option<TrackId>,
    at: i64,
    imported: &Imported,
) -> Result<moss_project_model::ClipId, moss_project_model::EditError> {
    let name = stem(path);
    let recording = NewRecording {
        file: imported.file,
        frames: imported.sound.samples.len() as u64 / 2,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    let track = match track {
        Some(track) => track,
        None => editor.add_track(TrackKind::Audio, &name, None)?,
    };
    let id = editor.add_recording(track, recording, at, at, &name)?;
    editor.name_recording_file(id, &file_name(path))?;
    Ok(id)
}

/// Reads a file, and puts it into the store as it is.
fn fetch(
    path: &Path,
    store: &Store,
    signals: &Signals,
    in_project: bool,
) -> Result<Imported, SessionError> {
    let sound = decode(path, |p| signals.report(0.9 * p))?;
    store_sound(path, store, sound, in_project)
}

fn decode(path: &Path, progress: impl Fn(f32) -> bool) -> Result<Sound, SessionError> {
    let sound = Sound::load(path, SAMPLE_RATE, |done| progress(done as f32))?;
    if sound.samples.is_empty() {
        return Err(SessionError::say("There is no sound in it."));
    }
    Ok(sound)
}

fn store_sound(
    path: &Path,
    store: &Store,
    sound: Sound,
    in_project: bool,
) -> Result<Imported, SessionError> {
    let mut start = Vec::new();
    let problem = |error| SessionError::Io("It cannot be read", error);
    let file = File::open(path).map_err(problem)?;
    file.take(12).read_to_end(&mut start).map_err(problem)?;
    let extension = extension_of(&start);
    let has_this = |found: &std::ffi::OsStr| found.eq_ignore_ascii_case(extension);
    let scratch = |extension| {
        if in_project {
            TemporaryFile::with_extension(path, extension).map_err(problem)
        } else {
            Ok(TemporaryFile::new(extension))
        }
    };
    let hash = if extension == "state" {
        // Others would not know that it is audio: an MP3 without a title, for
        // example.
        let copy = scratch("wav")?;
        write_wav(copy.path(), &sound.samples, SAMPLE_RATE, 2, Format::Float32)?;
        store.put_file(copy.path())?
    } else if path.extension().is_some_and(has_this) {
        store.put_file(path)?
    } else {
        // The store takes the extension from the name.
        let copy = scratch(extension)?;
        if in_project {
            project_file::copy(path, copy.path()).map_err(problem)?;
        } else {
            std::fs::copy(path, copy.path()).map_err(problem)?;
        }
        store.put_file(copy.path())?
    };
    let file = file_hash(hash);
    Ok(Imported {
        file,
        zone: Zone::new(file, sound.samples.len() as u64 / 2),
        sound,
    })
}
