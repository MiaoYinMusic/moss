//! The audio files of the project in memory.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use moss_media::{MediaError, Peaks, Sound, Store};
use moss_model::{FileHash, Project, TrackKind};

use super::FileState;
use super::task::Task;
use crate::plan::Need;
use crate::state::{Core, file_hash, media_hash};
use crate::{Job, JobKind, SAMPLE_RATE, SessionError};

/// How many files are read at the same time.
const READERS: usize = 3;

/// How often to look whether a missing file has come, for example because
/// somebody has put it back by hand.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// Sounds that nothing plays any more stay this long, because an undo may bring
/// them back: 22 minutes in stereo.
const MOST_UNUSED_BYTES: usize = 500_000_000;

#[derive(Default)]
pub(super) struct Files {
    files: BTreeMap<FileHash, File>,
    /// What was in the store when the project was opened, and has arrived since. To
    /// ask the store about one file takes as long as reading its whole folder.
    here: BTreeSet<FileHash>,
    /// What the plan wants, the next to be heard first.
    wanted: Vec<FileHash>,
    /// Counts the changes of `wanted`.
    generation: u64,
    /// Looks for the missing ones.
    search: Option<Task<Vec<FileHash>>>,
    search_at: Option<Instant>,
}

struct File {
    content: Content,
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
    /// Remembers what the store has.
    pub fn look_into(&mut self, store: &Store) {
        let files = store.list().unwrap_or_default();
        self.here = files.into_iter().map(file_hash).collect();
    }

    /// Loads what is wanted. Returns what is there now.
    pub fn tick(
        &mut self,
        core: &mut Core,
        needs: impl Iterator<Item = Need>,
        arrived: &[FileHash],
    ) -> Vec<FileHash> {
        let mut seen = BTreeSet::new();
        let wanted: Vec<_> = (needs.map(|need| need.file))
            .filter(|file| seen.insert(*file))
            .collect();
        if wanted != self.wanted {
            self.wanted = wanted;
            self.generation += 1;
            self.forget_unwanted();
        }
        self.here.extend(arrived);
        self.look_for(arrived.iter().copied());
        self.search(&core.store);
        let come = self.collect(core);
        self.load(core);
        come
    }

    /// What is being read is in another folder now.
    pub fn store_changed(&mut self, store: &Store) {
        self.look_into(store);
        self.search = None;
        (self.files).retain(|_, file| !matches!(file.content, Content::Loading(..)));
    }

    fn forget_unwanted(&mut self) {
        let generation = self.generation;
        for file in &self.wanted {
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

    /// Reads these again if they were missing.
    fn look_for(&mut self, files: impl Iterator<Item = FileHash>) {
        for file in files {
            if let Some(found) = self.files.get(&file)
                && !matches!(found.content, Content::Ready(_) | Content::Loading(..))
            {
                self.files.remove(&file);
            }
        }
    }

    fn search(&mut self, store: &Store) {
        if let Some(search) = &self.search {
            if let Some(found) = search.poll() {
                self.search = None;
                self.look_for(found.unwrap_or_default().into_iter());
            }
            return;
        }
        let now = Instant::now();
        if self.missing().next().is_none() {
            self.search_at = None;
        } else if *self.search_at.get_or_insert(now + LOOK_AGAIN) <= now {
            self.search_at = None;
            let missing: BTreeSet<_> = self.missing().collect();
            let store = store.clone();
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
                    Content::Ready(sound)
                }
                Ok(None) => Content::Missing,
                Err(error) => {
                    let name = name_of(core.editor.project(), *hash);
                    core.notice(format!("“{name}” is silent. {error}"));
                    Content::Damaged
                }
            };
        }
        come
    }

    fn load(&mut self, core: &mut Core) {
        let is_loading = |file: &&File| matches!(file.content, Content::Loading(..));
        let busy = self.files.values().filter(is_loading).count();
        let next: Vec<_> = (self.wanted.iter())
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
                wanted_in: self.generation,
            };
            self.files.insert(hash, file);
        }
    }

    /// Puts a file there that is in memory already.
    pub fn insert(&mut self, hash: FileHash, sound: Sound) {
        let file = File {
            content: Content::Ready(sound),
            wanted_in: self.generation,
        };
        self.files.insert(hash, file);
    }

    /// Wanted, but not in the store. The most urgent first.
    pub fn missing(&self) -> impl Iterator<Item = FileHash> {
        let is_missing = |file: &&FileHash| {
            let found = self.files.get(file);
            found.is_some_and(|file| matches!(file.content, Content::Missing))
        };
        self.wanted.iter().filter(is_missing).copied()
    }

    /// Whether it is on this computer.
    pub fn is_here(&self, hash: FileHash) -> bool {
        self.here.contains(&hash)
    }

    /// Whether loading would not change anything about this file.
    pub fn is_settled(&self, hash: FileHash) -> bool {
        let found = self.files.get(&hash);
        found.is_some_and(|file| !matches!(file.content, Content::Loading(..)))
    }

    pub fn samples(&self, hash: FileHash) -> Option<Arc<[f32]>> {
        Some(self.sound(hash)?.samples.clone())
    }

    pub fn peaks(&self, hash: FileHash) -> Option<Arc<Peaks>> {
        Some(self.sound(hash)?.peaks.clone())
    }

    fn sound(&self, hash: FileHash) -> Option<&Sound> {
        match &self.files.get(&hash)?.content {
            Content::Ready(sound) => Some(sound),
            _ => None,
        }
    }

    pub fn state(&self, hash: FileHash) -> FileState {
        match self.files.get(&hash).map(|file| &file.content) {
            Some(Content::Loading(task, _)) => FileState::Loading(task.progress()),
            Some(Content::Ready(_)) => FileState::Ready,
            Some(Content::Damaged) => FileState::Damaged,
            Some(Content::Missing) => FileState::Missing,
            // It waits for its turn.
            None if self.wanted.contains(&hash) => FileState::Loading(0.0),
            None => FileState::Missing,
        }
    }

    pub fn jobs(&self) -> impl Iterator<Item = Job> {
        self.files.values().filter_map(|file| match &file.content {
            Content::Loading(task, name) => Some(Job {
                kind: JobKind::Loading,
                name: name.clone(),
                fraction: Some(task.progress()),
            }),
            _ => None,
        })
    }
}

/// What the user calls a file: the name of a region that plays it.
fn name_of(project: &Project, file: FileHash) -> String {
    let plays = |clip: &&moss_model::Clip| match clip.kind {
        TrackKind::Audio => {
            let recording = project.recording(clip.source);
            recording.is_some_and(|recording| recording.file == file)
        }
        TrackKind::Instrument => (project.versions_of(clip.source)).any(|v| v.file == file),
    };
    let clip = project.clips().find(plays);
    clip.map_or_else(|| "A region".to_owned(), |clip| clip.name.clone())
}
