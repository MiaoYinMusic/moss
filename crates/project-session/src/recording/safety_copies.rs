//! The safety copy of a take goes when the disk has confirmed that the take is in the song. So
//! a power cut never takes both.
//!
//! A thread waits for that, and about once a second also for the copies of a recording that runs.
//! What is written to that disk meanwhile waits, too, for the rest of it, also an edit or Stop:
//! some milliseconds on an SSD, but a slow disk can hold the window up. If the power goes before
//! a copy is gone, the next start finds both, and
//! [`Editor::landed`](moss_project_model::Editor::landed) tells that they are the same.

use std::io;
use std::path::{Path, PathBuf};

use moss_audio_engine::host_time_from_nanos;
use moss_media_files::{MediaError, Store};
use moss_project_model::{ChangeId, EditError, FileHash, Flush, ProjectFolder, project_file};

use super::audio_take;
use crate::SessionError;
use crate::sounds::Task;
use crate::state::{Core, file_hash, media_hash};

/// How often a running recording is written down and the disk asked for it.
const PAUSE_NANOS: u64 = 1_000_000_000;

/// After the first refusal. Each try writes the end of the log once more, so the next pause is
/// twice as long.
const AGAIN_NANOS: u64 = 10_000_000_000;

/// How long a new take may stay from the others in a shared song.
const LONGEST_NANOS: u64 = 2_000_000_000;

/// A take that is in the log.
struct Landed {
    /// Its safety copy. There is none of what was played without R, or if the file could not be
    /// made.
    copy: Option<PathBuf>,
    /// What the take plays, if it is audio.
    file: Option<FileHash>,
    /// In host time.
    since: u64,
    /// With which it goes to the others.
    change: Option<ChangeId>,
}

#[derive(Default)]
pub(super) struct SafetyCopies {
    /// The disk has not been asked for these yet, or has refused.
    landed: Vec<Landed>,
    flushing: Option<Flushing>,
    /// In host time, after an error.
    again_at: Option<u64>,
    /// How often the disk has refused since it last did what it was told.
    refusals: u32,
    /// The person knows that only Save As helps.
    has_told_loss: bool,
    /// The files of the recording that runs are new, so their names may not be on the disk.
    are_new: bool,
    /// Asks the disk for these files. Returns whether it has the names that it was asked for.
    syncing: Option<Task<bool>>,
    /// When to do that again, in host time.
    sync_at: u64,
    #[cfg(test)]
    pub disk: Option<std::sync::Arc<super::power_cut_tests::SlowDisk>>,
}

struct Flushing {
    takes: Vec<Landed>,
    /// Returns the files that were missing in the project.
    task: Task<Vec<FileHash>>,
}

impl SafetyCopies {
    /// Whether to write down what was recorded, and then to [`sync`](Self::sync) it. While the
    /// disk is busy with these files, writing to them would wait.
    pub fn is_due(&mut self, core: &Core) -> bool {
        let result = self.syncing.as_ref().and_then(Task::poll);
        if let Some(result) = result {
            self.synced(result);
        }
        self.syncing.is_none() && core.engine.host_time() >= self.sync_at
    }

    /// A recording begins, and its files are there.
    pub fn begin(&mut self) {
        self.are_new = true;
    }

    /// The recording has ended, so the next [`sync`](Self::sync) does not wait for its second.
    pub fn hurry(&mut self) {
        self.sync_at = 0;
    }

    /// The system can keep in memory for many seconds what was written, even all of a recording,
    /// and a power cut takes that. The next round asks for it again anyway, so what the disk says
    /// does not matter: these are only copies.
    pub fn sync(&mut self, core: &Core, copies: Vec<PathBuf>) {
        self.sync_at = core.engine.host_time() + host_time_from_nanos(PAUSE_NANOS);
        // A name is in the folder around it, and the first recording has made that folder.
        let unfinished = core.unfinished_folder().filter(|_| self.are_new);
        self.are_new = false;
        #[cfg(test)]
        let disk = self.disk.clone();
        let task = Task::start(move |_| {
            for copy in &copies {
                #[cfg(test)]
                let length = std::fs::metadata(copy).map_or(0, |it| it.len());
                let synced = project_file::sync(copy);
                #[cfg(test)]
                if let (Some(disk), Ok(())) = (&disk, &synced) {
                    disk.has(copy, length);
                }
                drop(synced);
            }
            let mut has_names = true;
            for folder in unfinished.iter().flat_map(|it| it.ancestors().take(2)) {
                #[cfg(test)]
                let answer = disk.as_ref().map_or(Ok(()), |it| it.has_names_in(folder));
                let synced = project_file::if_possible(project_file::sync_folder(folder));
                #[cfg(test)]
                let synced = synced.and(answer);
                has_names &= synced.is_ok();
            }
            Ok(has_names)
        });
        if self.answers_at_once(core) {
            self.synced(task.wait());
        } else {
            self.syncing = Some(task);
        }
    }

    /// Nobody finds a file without its name, so the next round asks again for one that the disk
    /// has refused. A round can end when the next recording has begun, so it never says that the
    /// names of that one are there.
    fn synced(&mut self, has_names: Result<bool, SessionError>) {
        self.syncing = None;
        self.are_new |= !has_names.unwrap_or(false);
    }

    /// The last edit has put the take of this copy into the song, or there was nothing in it.
    pub fn landed(&mut self, core: &Core, copy: Option<&Path>, file: Option<FileHash>) {
        if core.editor.folder().is_none() {
            // Nobody has saved this song, so there is nothing to find after a power cut.
            return copy.into_iter().for_each(audio_take::remove);
        }
        self.landed.push(Landed {
            copy: copy.map(Path::to_owned),
            file,
            since: core.engine.host_time(),
            change: core.editor.outgoing().last().map(|change| change.id),
        });
        self.again_at = None;
    }

    /// Goes on with it. Returns the files that were missing in the project until now. Call it
    /// when all edits of a tick are written, because the next ones wait for the flush.
    pub fn look(&mut self, core: &mut Core) -> Vec<FileHash> {
        let result = self.flushing.as_ref().and_then(|it| it.task.poll());
        let found = result.map(|result| self.ended(core, result));
        let now = core.engine.host_time();
        if self.flushing.is_none() && self.again_at.is_none_or(|at| at <= now) {
            self.start(core);
        }
        let mut found = found.unwrap_or_default();
        if self.answers_at_once(core) {
            found.extend(self.wait(core));
        }
        found
    }

    /// Without a sound device, the time stands still until the next tick.
    pub fn answers_at_once(&self, core: &Core) -> bool {
        #[cfg(test)]
        if self.disk.is_some() {
            return false;
        }
        core.is_offline
    }

    /// Before the song closes or goes to another folder. Asks once for what is left. Returns
    /// the same as [`look`](Self::look), because Save As can fail and the song goes on.
    pub fn finish(&mut self, core: &mut Core) -> Vec<FileHash> {
        let mut found = self.wait(core);
        self.start(core);
        found.extend(self.wait(core));
        found
    }

    /// What the disk has not confirmed stays in the folder that the song has left. The next
    /// start there finds it.
    pub fn song_moved(&mut self) {
        self.landed.clear();
        self.again_at = None;
        self.refusals = 0;
        self.has_told_loss = false;
    }

    /// What the others should not get yet, nor anything after it: if the power goes now, the take
    /// may be offered here, and then they would have it twice.
    pub fn held_back(&self, core: &Core) -> Option<ChangeId> {
        let now = core.engine.host_time();
        let is_new = |it: &&Landed| {
            it.copy.is_some() && now < it.since + host_time_from_nanos(LONGEST_NANOS)
        };
        let flushing = self.flushing.iter().flat_map(|it| &it.takes);
        let mut new = flushing.chain(&self.landed).filter(is_new);
        new.find_map(|it| it.change)
    }

    #[cfg(test)]
    pub fn is_flushing(&self) -> bool {
        self.flushing.is_some()
    }

    #[cfg(test)]
    pub fn is_syncing(&self) -> bool {
        self.syncing.is_some()
    }

    fn wait(&mut self, core: &mut Core) -> Vec<FileHash> {
        let result = self.flushing.as_ref().map(|it| it.task.wait());
        let found = result.map(|result| self.ended(core, result));
        found.unwrap_or_default()
    }

    /// One flush for all that have landed until now. Those that come meanwhile are for the next
    /// one.
    fn start(&mut self, core: &Core) {
        let Some(folder) = core.editor.folder().filter(|_| !self.landed.is_empty()) else {
            return;
        };
        let takes = std::mem::take(&mut self.landed);
        let audio = takes.iter();
        let audio = audio.filter_map(|take| Some((take.copy.clone()?, take.file?)));
        let audio: Vec<_> = audio.collect();
        let (store, files, flush) = (core.store.clone(), folder.files(), folder.flush_later());
        #[cfg(test)]
        let disk = self
            .disk
            .clone()
            .inspect(|disk| disk.is_asked(folder.path()));
        let task = Task::start(move |_| {
            #[cfg(test)]
            if let Some(disk) = disk {
                disk.wait().map_err(MediaError::from)?;
            }
            Ok(flush_all(&store, &files, &audio, flush)?)
        });
        self.flushing = Some(Flushing { takes, task });
    }

    fn ended(
        &mut self,
        core: &mut Core,
        result: Result<Vec<FileHash>, SessionError>,
    ) -> Vec<FileHash> {
        let takes = self.flushing.take().map_or(Vec::new(), |it| it.takes);
        match result {
            Ok(found) => {
                // What cannot be removed is looked at again after the next start.
                let copies = takes.iter().filter_map(|it| it.copy.as_deref());
                copies.for_each(audio_take::remove);
                self.refusals = 0;
                found
            }
            Err(_) => {
                self.landed.splice(0..0, takes);
                // The longest one is eleven hours.
                let pause = AGAIN_NANOS << self.refusals.min(12);
                self.again_at = Some(core.engine.host_time() + host_time_from_nanos(pause));
                let has_lost = core.editor.folder().is_some_and(ProjectFolder::has_lost);
                if has_lost && !std::mem::replace(&mut self.has_told_loss, true) {
                    let lost = EditError::Unreadable(io::ErrorKind::InvalidData.into());
                    core.notice(SessionError::from(lost).to_string());
                } else if self.refusals == 0 {
                    core.notice(
                        "The disk did not confirm the last recording. Moss tries again. Check \
                         the disk.",
                    );
                }
                self.refusals += 1;
                Vec::new()
            }
        }
    }
}

/// The log names the audio files, so these have to be there before it.
fn flush_all(
    store: &Store,
    files: &Path,
    audio: &[(PathBuf, FileHash)],
    flush: Flush,
) -> Result<Vec<FileHash>, MediaError> {
    let mut found = Vec::new();
    for (copy, file) in audio {
        // A power cut can take back the name of a file whose contents are on the disk.
        if !store.contains(&media_hash(*file)) {
            if file_hash(store.put_file(copy)?) != *file {
                return Err(io::Error::from(io::ErrorKind::InvalidData).into());
            }
            found.push(*file);
        }
    }
    if !audio.is_empty() {
        project_file::if_possible(project_file::sync_folder(files))?;
    }
    flush.run()?;
    Ok(found)
}
