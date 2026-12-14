//! Files on their way: to the server whatever this computer has, and from there
//! what the project needs.
//!
//! The client of `moss-sync` sends and fetches them, one after the other. So it
//! only gets one of each kind at a time, and what is needed soon never waits behind
//! a long list. Another thread looks into the folder and puts there what has
//! arrived, because both can take a while.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use moss_media::Store;
use moss_model::{FileHash, Project};
use moss_sync::{Client, Event};

use crate::state::{Core, extension_of, file_hash, media_hash};
use crate::{FileState, Job, JobKind};

/// Edits come in bursts. The folder is read once for many of them.
const REST: Duration = Duration::from_millis(100);
/// After an error, such as a full disk.
const RETRY: Duration = Duration::from_secs(20);

#[derive(Default)]
pub(super) struct Files {
    worker: Option<Worker>,
    /// Something is new in the project, or perhaps in the folder.
    is_stale: bool,
    /// The thread is looking now.
    is_looking: bool,
    looked_at: Option<Instant>,
    /// In the store of this project.
    here: HashSet<FileHash>,
    /// On the server for certain.
    there: HashSet<FileHash>,
    /// The small ones first: they are settings and renders, and the others can play
    /// most of the project after a moment.
    to_send: VecDeque<(FileHash, PathBuf)>,
    sending: Option<Transfer>,
    /// What the project needs and is not here, the first one first.
    wanted: Vec<FileHash>,
    /// What the client has been told to fetch and the store does not have yet.
    asked: HashMap<FileHash, Asked>,
    receiving: Option<Transfer>,
    failed: HashMap<FileHash, Instant>,
    arrived: Vec<FileHash>,
}

struct Transfer {
    file: FileHash,
    name: String,
    fraction: f32,
}

#[derive(Clone, Copy)]
enum Asked {
    Coming,
    /// The server does not have it. The client fetches it as soon as it does.
    Absent,
    /// The thread puts it into the store.
    Arrived,
}

impl Files {
    /// After a change by anybody, which can name new files.
    pub fn look_again(&mut self) {
        self.is_stale = true;
    }

    /// A new client knows nothing of what the last one was told.
    pub fn start_again(&mut self) {
        *self = Self {
            // Perhaps it is still writing what has arrived.
            worker: self.worker.take(),
            is_looking: self.is_looking,
            here: std::mem::take(&mut self.here),
            arrived: std::mem::take(&mut self.arrived),
            is_stale: true,
            ..Self::default()
        };
    }

    /// Files that others have sent since the last call. The store has them.
    pub fn take_arrived(&mut self) -> Vec<FileHash> {
        std::mem::take(&mut self.arrived)
    }

    /// What has come from the thread. Works without a connection, too.
    pub fn collect(&mut self, core: &mut Core) {
        let results: Vec<_> = match &self.worker {
            Some(worker) => worker.results.try_iter().collect(),
            None => return,
        };
        for result in results {
            match result {
                Done::Looked(files) => {
                    self.is_looking = false;
                    self.here.extend(files.iter().map(|(file, _)| file));
                    self.wanted = files_of(core.editor.project());
                    let is_new = |file: &FileHash| !self.there.contains(file);
                    self.to_send = files.into_iter().filter(|(file, _)| is_new(file)).collect();
                }
                Done::Kept(file, Ok(())) => {
                    self.here.insert(file);
                    self.arrived.push(file);
                    core.changed.jobs = true;
                }
                Done::Kept(file, Err(error)) => {
                    let what = "A file from the others could not be saved";
                    self.has_failed(core, file, &format!("{what}: {error}."));
                }
            }
            let here = &self.here;
            self.wanted.retain(|file| !here.contains(file));
            self.asked.retain(|file, _| !here.contains(file));
        }
    }

    /// Gives the client something to do, while it is connected. `missing` is what
    /// is heard next.
    pub fn tick(&mut self, core: &mut Core, client: &Client, missing: &[FileHash]) {
        let Some(folder) = core.editor.folder() else {
            return;
        };
        let incoming = folder.path().join("incoming");
        let rests = self.looked_at.is_some_and(|at| at.elapsed() < REST);
        if self.is_stale && !self.is_looking && !rests {
            let folder = folder.files();
            self.worker(&core.store, &incoming).look(folder);
            (self.is_stale, self.is_looking) = (false, true);
            self.looked_at = Some(Instant::now());
        }
        let can_try = |file: &FileHash| {
            let failed = self.failed.get(file);
            failed.is_none_or(|at| at.elapsed() > RETRY)
        };
        if self.sending.is_none()
            && let Some(next) = self.to_send.iter().position(|(file, _)| can_try(file))
            && let Some((file, path)) = self.to_send.remove(next)
        {
            client.upload(file.0, path);
            self.sending = Some(Transfer::new(core.editor.project(), file));
            core.changed.jobs = true;
        }
        // Until the folder has been read, a new file of this computer looks like one
        // that is missing.
        if self.receiving.is_none() && !self.is_stale && !self.is_looking {
            let next = missing.iter().chain(&self.wanted).find(|file| {
                !self.here.contains(file) && !self.asked.contains_key(file) && can_try(file)
            });
            if let Some(&file) = next {
                client.download(file.0, incoming);
                self.asked.insert(file, Asked::Coming);
                self.receiving = Some(Transfer::new(core.editor.project(), file));
                core.changed.jobs = true;
                core.changed.files.insert(file);
            }
        }
    }

    /// What the client says about files.
    pub fn handle(&mut self, core: &mut Core, event: Event) {
        match event {
            Event::FileProgress {
                hash,
                done,
                total,
                uploading,
            } => {
                let transfer = match uploading {
                    true => &mut self.sending,
                    false => &mut self.receiving,
                };
                let file = FileHash(hash);
                if transfer.as_ref().is_none_or(|it| it.file != file) {
                    // One that had to wait for the server.
                    *transfer = Some(Transfer::new(core.editor.project(), file));
                }
                if let Some(transfer) = transfer {
                    transfer.fraction = done as f32 / total.max(1) as f32;
                }
                if !uploading {
                    core.changed.files.insert(file);
                }
            }
            Event::Uploaded { hash } => {
                self.there.insert(FileHash(hash));
                self.to_send.retain(|(file, _)| file.0 != hash);
                self.end_transfer(FileHash(hash));
            }
            Event::FileReady { hash, path } => {
                let file = FileHash(hash);
                self.there.insert(file);
                self.end_transfer(file);
                self.asked.insert(file, Asked::Arrived);
                if let Some(incoming) = path.parent().map(Path::to_owned) {
                    self.worker(&core.store, &incoming).keep(file, path);
                }
            }
            Event::FileMissing { hash } => {
                self.asked.insert(FileHash(hash), Asked::Absent);
                self.end_transfer(FileHash(hash));
                core.changed.files.insert(FileHash(hash));
            }
            Event::FileError { hash, reason } => {
                let what = match self.sending.as_ref().map(|it| it.file) {
                    Some(file) if file.0 == hash => "A file could not be sent to the others",
                    _ => "A file from the others did not arrive",
                };
                self.end_transfer(FileHash(hash));
                self.has_failed(core, FileHash(hash), &format!("{what}. {reason}"));
            }
            _ => return,
        }
        core.changed.jobs = true;
    }

    fn end_transfer(&mut self, file: FileHash) {
        for transfer in [&mut self.sending, &mut self.receiving] {
            transfer.take_if(|transfer| transfer.file == file);
        }
    }

    /// Tries again later, and says it only once.
    fn has_failed(&mut self, core: &mut Core, file: FileHash, text: &str) {
        self.asked.remove(&file);
        self.is_stale = true;
        if self.failed.insert(file, Instant::now()).is_none() {
            core.notice(text);
        }
    }

    /// `None` for a file that nobody can send now.
    pub fn progress(&self, file: FileHash, is_alone: bool) -> Option<FileState> {
        if let Some(transfer) = self.receiving.as_ref().filter(|it| it.file == file) {
            return Some(FileState::Downloading(transfer.fraction));
        }
        match self.asked.get(&file) {
            Some(Asked::Arrived) => Some(FileState::Downloading(1.0)),
            Some(Asked::Absent) if is_alone => None,
            Some(_) => Some(FileState::Downloading(0.0)),
            None => (self.wanted.contains(&file)).then_some(FileState::Downloading(0.0)),
        }
    }

    pub fn jobs(&self) -> Vec<Job> {
        let job = |transfer: &Option<Transfer>, kind| {
            let transfer = transfer.as_ref()?;
            Some(Job {
                kind,
                name: transfer.name.clone(),
                fraction: Some(transfer.fraction),
            })
        };
        let sending = job(&self.sending, JobKind::Sending);
        sending
            .into_iter()
            .chain(job(&self.receiving, JobKind::Receiving))
            .collect()
    }

    fn worker(&mut self, store: &Store, incoming: &Path) -> &Worker {
        let start = || Worker::start(store.clone(), incoming);
        self.worker.get_or_insert_with(start)
    }
}

impl Transfer {
    fn new(project: &Project, file: FileHash) -> Self {
        Self {
            file,
            name: name_of(project, file),
            fraction: 0.0,
        }
    }
}

/// What the project needs to be heard and edited here, in the order of the song.
/// Settings come first. They are small, and a plugin of mine on another computer
/// does not play without them.
pub(super) fn files_of(project: &Project) -> Vec<FileHash> {
    let mut files: Vec<_> = (project.strips_in_order().iter())
        .flat_map(|track| project.slots(track.id))
        .filter_map(|slot| slot.state)
        .collect();
    for track in project.strips_in_order() {
        if let Some(slot) = project.instrument(track.id) {
            files.extend(project.zones(slot.id).map(|(_, z)| z.file));
        }
    }
    let mut clips: Vec<_> = project.clips().collect();
    clips.sort_by_key(|clip| clip.start);
    files.extend(clips.into_iter().flat_map(|clip| {
        // Takes that nobody has chosen too: somebody may want to hear them.
        let recordings = project.files_of(clip);
        let renders = project
            .render_passes(clip)
            .filter_map(|pass| {
                project
                    .version_at(clip, pass)
                    .map(|(version, ..)| version.files())
            })
            .flatten();
        match recordings.is_empty() {
            true => renders.collect(),
            false => recordings,
        }
    }));
    let mut known = HashSet::new();
    files.retain(|file| known.insert(*file));
    files
}

/// For the display of what is on its way.
fn name_of(project: &Project, file: FileHash) -> String {
    let clip = project.clips().find(|clip| {
        project.files_of(clip).contains(&file)
            || (project.versions_of(clip.source)).any(|version| version.files().any(|f| f == file))
    });
    let slot = || {
        let tracks = project.strips_in_order().into_iter();
        let mut slots = tracks.flat_map(|track| project.slots(track.id));
        slots.find(|slot| slot.state == Some(file))
    };
    match clip {
        Some(clip) => clip.name.clone(),
        None => slot().map_or("A file".into(), |slot| slot.device.name().into()),
    }
}

// ---- the thread ---------------------------------------------------------------

/// Ends when it is dropped, after the file that it is writing.
struct Worker {
    tasks: mpsc::Sender<Task>,
    results: mpsc::Receiver<Done>,
}

enum Task {
    Look(PathBuf),
    Keep(FileHash, PathBuf),
}

enum Done {
    Looked(Vec<(FileHash, PathBuf)>),
    Kept(FileHash, Result<(), String>),
}

impl Worker {
    fn start(store: Store, incoming: &Path) -> Self {
        let (tasks, todo) = mpsc::channel();
        let (done, results) = mpsc::channel();
        // Left over from a crash. The server still has what is in there.
        let _ = fs::remove_dir_all(incoming);
        thread::spawn(move || {
            for task in todo {
                let result = match task {
                    Task::Look(folder) => Done::Looked(files_in(&folder)),
                    Task::Keep(file, path) => Done::Kept(file, keep(&store, file, &path)),
                };
                if done.send(result).is_err() {
                    break;
                }
            }
        });
        Self { tasks, results }
    }

    fn look(&self, folder: PathBuf) {
        // The thread only ends after `self`.
        let _ = self.tasks.send(Task::Look(folder));
    }

    fn keep(&self, file: FileHash, path: PathBuf) {
        let _ = self.tasks.send(Task::Keep(file, path));
    }
}

/// All files of a project with their places, the smallest first. `Store::path`
/// would read the whole folder for each of them.
///
/// What cannot be read does not go to the others now. The next look may find it.
fn files_in(folder: &Path) -> Vec<(FileHash, PathBuf)> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            // Those that are being written have other names.
            let file: FileHash = path.file_stem()?.to_str()?.parse().ok()?;
            path.extension()?;
            let size = fs::metadata(&path).ok()?.len();
            Some((size, file, path))
        })
        .collect();
    files.sort();
    let files = files.into_iter().map(|(_, file, path)| (file, path));
    files.collect()
}

/// Puts a file into the store that has arrived without an extension.
fn keep(store: &Store, file: FileHash, path: &Path) -> Result<(), String> {
    if store.contains(&media_hash(file)) {
        // Recorded or rendered here meanwhile.
        return fs::remove_file(path).map_err(|error| error.to_string());
    }
    let named = path.with_extension(extension_of(&start_of(path).map_err(|e| e.to_string())?));
    fs::rename(path, &named).map_err(|error| error.to_string())?;
    let kept = store.put_file(&named).map_err(|error| error.to_string());
    let _ = fs::remove_file(&named);
    match kept {
        Ok(hash) if file_hash(hash) == file => Ok(()),
        Ok(_) => Err("it was damaged on the way".into()),
        Err(error) => Err(error),
    }
}

/// The first 12 bytes, or all if there are fewer.
fn start_of(path: &Path) -> io::Result<Vec<u8>> {
    let mut start = Vec::new();
    File::open(path)?.take(12).read_to_end(&mut start)?;
    Ok(start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::TempFolder;

    #[test]
    fn a_file_without_a_name_gets_the_right_one() {
        let folder = TempFolder::new("keep");
        let store = Store::open(folder.path().join("files")).unwrap();
        for (bytes, name) in [(&b"RIFF1234WAVEmore"[..], "wav"), (b"\x01", "state")] {
            let file = file_hash(store.put_bytes(bytes, "x").unwrap());
            let other = Store::open(folder.path().join(name)).unwrap();
            let path = folder.path().join(file.to_string());
            fs::write(&path, bytes).unwrap();
            keep(&other, file, &path).unwrap();
            let kept = other.path(&media_hash(file)).unwrap();
            assert_eq!(kept.extension().unwrap(), name);
            assert_eq!(fs::read(kept).unwrap(), bytes);
            assert!(!path.exists());
            assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1 + 1);
            fs::remove_dir_all(folder.path().join(name)).unwrap();
        }
        let path = folder.path().join("wrong");
        fs::write(&path, b"something else").unwrap();
        assert!(keep(&store, FileHash([7; 32]), &path).is_err());
    }

    #[test]
    fn the_smallest_files_go_first() {
        let folder = TempFolder::new("order");
        let store = Store::open(folder.path()).unwrap();
        for length in [300, 20, 1_000] {
            store.put_bytes(&vec![1; length], "wav").unwrap();
        }
        fs::write(folder.path().join("notes.txt"), b"not ours").unwrap();
        fs::write(folder.path().join(".half.tmp"), b"not complete").unwrap();
        let lengths: Vec<_> = (files_in(folder.path()).iter())
            .map(|(_, path)| fs::metadata(path).unwrap().len())
            .collect();
        assert_eq!(lengths, [20, 300, 1_000]);
    }
}
