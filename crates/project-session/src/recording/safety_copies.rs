//! The safety copy of a take goes when the disk has confirmed that the take is in the song. So
//! a power cut never takes both.
//!
//! Nobody waits for that but a thread. If the power goes in between, the next start finds both,
//! and [`Editor::landed`](moss_project_model::Editor::landed) tells that they are the same.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use moss_audio_engine::host_time_from_nanos;
use moss_media_files::{MediaError, Store};
use moss_project_model::{FileHash, Flush, project_file};

use super::audio_take;
use crate::SessionError;
use crate::sounds::Task;
use crate::state::{Core, file_hash, media_hash};

const AGAIN_NANOS: u64 = 10_000_000_000;

/// How long a new take may stay from the others in a shared song.
const LONGEST: Duration = Duration::from_secs(2);

/// A file whose take is in the log.
struct SafetyCopy {
    path: PathBuf,
    /// What the take plays, if it is audio.
    file: Option<FileHash>,
}

#[derive(Default)]
pub(super) struct SafetyCopies {
    /// The disk has not been asked for these yet, or has refused.
    landed: Vec<SafetyCopy>,
    flushing: Option<Flushing>,
    /// In host time, after an error.
    again_at: Option<u64>,
    is_told: bool,
    #[cfg(test)]
    pub disk: Option<std::sync::Arc<super::power_cut_tests::SlowDisk>>,
}

struct Flushing {
    copies: Vec<SafetyCopy>,
    since: Instant,
    /// Returns the files that were missing in the project.
    task: Task<Vec<FileHash>>,
}

impl SafetyCopies {
    /// The take of this copy is in the song now, or there was nothing in it.
    pub fn landed(&mut self, core: &Core, path: &Path, file: Option<FileHash>) {
        if core.editor.folder().is_none() {
            // Nobody has saved this song, so there is nothing to find after a power cut.
            return audio_take::remove(path);
        }
        let path = path.to_owned();
        self.landed.push(SafetyCopy { path, file });
        self.again_at = None;
    }

    /// Goes on with it. Returns the files that were missing in the project until now.
    pub fn look(&mut self, core: &mut Core) -> Vec<FileHash> {
        let result = self.flushing.as_ref().and_then(|it| it.task.poll());
        let found = result.map(|result| self.ended(core, result));
        let now = core.engine.host_time();
        if self.flushing.is_none() && self.again_at.is_none_or(|at| at <= now) {
            self.start(core);
        }
        // Without a sound device, the time stands still until the next tick.
        let is_slow = !core.is_offline;
        #[cfg(test)]
        let is_slow = is_slow || self.disk.is_some();
        let mut found = found.unwrap_or_default();
        if !is_slow {
            found.extend(self.wait(core));
        }
        found
    }

    /// Before the song closes or goes to another folder. Asks once for what is left.
    pub fn finish(&mut self, core: &mut Core) {
        self.wait(core);
        self.start(core);
        self.wait(core);
    }

    /// What the disk has not confirmed stays in the folder that the song has left. The next
    /// start there finds it.
    pub fn song_moved(&mut self) {
        self.landed.clear();
        self.again_at = None;
        self.is_told = false;
    }

    /// Whether the others should not get the last take yet: if the power goes now, it may be
    /// offered here, and then they would have it twice.
    pub fn holds_back(&self) -> bool {
        (self.flushing.as_ref()).is_some_and(|it| it.since.elapsed() < LONGEST)
    }

    #[cfg(test)]
    pub fn is_flushing(&self) -> bool {
        self.flushing.is_some()
    }

    fn wait(&mut self, core: &mut Core) -> Vec<FileHash> {
        let result = self.flushing.as_ref().map(|it| it.task.wait());
        let found = result.map(|result| self.ended(core, result));
        found.unwrap_or_default()
    }

    /// One flush for all that have landed until now. Those that come meanwhile wait for the
    /// next one.
    fn start(&mut self, core: &Core) {
        let Some(folder) = core.editor.folder().filter(|_| !self.landed.is_empty()) else {
            return;
        };
        let copies = std::mem::take(&mut self.landed);
        let audio = copies.iter();
        let audio = audio.filter_map(|copy| Some((copy.path.clone(), copy.file?)));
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
        self.flushing = Some(Flushing {
            copies,
            since: Instant::now(),
            task,
        });
    }

    fn ended(
        &mut self,
        core: &mut Core,
        result: Result<Vec<FileHash>, SessionError>,
    ) -> Vec<FileHash> {
        let copies = self.flushing.take().map_or(Vec::new(), |it| it.copies);
        match result {
            Ok(found) => {
                // What cannot be removed is looked at again after the next start.
                copies.iter().for_each(|it| audio_take::remove(&it.path));
                self.is_told = false;
                found
            }
            Err(_) => {
                self.landed.splice(0..0, copies);
                let now = core.engine.host_time();
                self.again_at = Some(now + host_time_from_nanos(AGAIN_NANOS));
                if !std::mem::replace(&mut self.is_told, true) {
                    core.notice(
                        "The disk did not confirm the last recording. Moss keeps a safety copy \
                         and tries again. Check the disk.",
                    );
                }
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
