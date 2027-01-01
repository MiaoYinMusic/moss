//! The safety copy of a take goes when the disk has confirmed that the take is in the song. On a
//! disk that only supports ordinary sync, a power cut can still take what is in the disk's cache.
//! In a shared song, all other edits also wait for the disk before the others get them. They wait
//! up to two seconds. A shared start can send edits through the tempo edit a listener needs.
//!
//! A thread waits for that, and about once a second also for the copies of a recording that runs.
//! What is written to that disk meanwhile waits, too, for the rest of it, also an edit or Stop:
//! some milliseconds on an SSD, but a slow disk can hold the window up. If the power goes before
//! a copy is gone, the next start finds both, and
//! [`Editor::landed`](moss_project_model::Editor::landed) tells that they are the same.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};

use moss_audio_engine::host_time_from_nanos;
use moss_media_files::{MediaError, Store};
use moss_project_model::{
    Change, ChangeId, EditError, FileHash, Flush, ProjectFolder, project_file,
};

use super::audio_take;
use crate::SessionError;
use crate::sounds::Task;
use crate::state::{Core, file_hash, media_hash};

/// How often a running recording is written down and the disk asked for it.
const PAUSE_NANOS: u64 = 1_000_000_000;

/// After the first refusal. Each try writes the end of the log once more, so the next pause is
/// twice as long.
const AGAIN_NANOS: u64 = 10_000_000_000;

/// But no pause is longer than this, unless the disk needs long to refuse. Until it is asked
/// again, the others get each edit late, and a power cut can take from here what they have.
const AGAIN_AT_LATEST_NANOS: u64 = 40_000_000_000;

/// How long the others in a shared song wait for the disk here.
const LONGEST_NANOS: u64 = 2_000_000_000;

/// How often the disk is asked for edits that are no takes. A knob makes a lot of them, and each
/// one waits while the disk is asked.
const EDITS_NANOS: u64 = 250_000_000;

/// A disk that needs longer is asked less often than that, so that it is free nine tenths of the
/// time. But not less often than while a recording runs.
const PART_OF_THE_TIME: u64 = 10;

/// A take that is in the log.
struct Landed {
    /// Its safety copy. There is none of what was played without R, or if the file could not be
    /// made.
    copy: Option<PathBuf>,
    /// What the take plays, if it is audio.
    file: Option<FileHash>,
}

#[derive(Default)]
pub(super) struct SafetyCopies {
    /// The disk has not been asked for these yet, or has refused.
    landed: Vec<Landed>,
    /// What the disk has not confirmed: the first edit of each tick, and until when the others
    /// wait for that, in host time.
    waiting: VecDeque<(ChangeId, u64)>,
    /// The prefix of `waiting` that Save has confirmed in the log. Takes may still need files.
    saved_edits: usize,
    /// The last edit that was looked at for this.
    newest: Option<ChangeId>,
    /// When to ask the disk again if there is no take, in host time.
    edits_at: u64,
    flushing: Option<Flushing>,
    /// In host time, after an error.
    again_at: Option<u64>,
    /// How often the disk has refused since it last did what it was told.
    refusals: u32,
    /// When to retry a refused append, in host time, and how often it has failed.
    write_retry: Option<(u64, u32)>,
    /// The person knows that one of these was about a take.
    has_told_refusal: bool,
    /// The person knows that only Save As helps.
    has_told_loss: bool,
    /// The files of the recording that runs are new, so their names may not be on the disk, nor
    /// the song as it was before.
    are_new: bool,
    /// Asks the disk for these files. Returns whether it has the song and the names
    /// that it was asked for.
    syncing: Option<Task<bool>>,
    /// When to do that again, in host time.
    sync_at: u64,
    #[cfg(test)]
    pub disk: Option<std::sync::Arc<super::power_cut_tests::SlowDisk>>,
}

struct Flushing {
    takes: Vec<Landed>,
    /// It is about so many of those that wait.
    edits: usize,
    /// In host time.
    began: u64,
    /// The disk has done something else since. If it refuses this one, that can have been before.
    is_older: bool,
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
        // The copies name their tracks, but not the alternative. So the disk gets the song first,
        // as it was when the recording began.
        let folder = core.editor.folder().filter(|_| self.are_new);
        let song = folder.map(ProjectFolder::flush_later);
        self.are_new = false;
        #[cfg(test)]
        let disk = self.disk.clone();
        let task = Task::start(move |_| {
            let mut is_there = song.is_none_or(|song| song.run().is_ok());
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
            for folder in unfinished.iter().flat_map(|it| it.ancestors().take(2)) {
                #[cfg(test)]
                let answer = disk.as_ref().map_or(Ok(()), |it| it.has_names_in(folder));
                let synced = project_file::if_possible(project_file::sync_folder(folder));
                #[cfg(test)]
                let synced = synced.and(answer);
                is_there &= synced.is_ok();
            }
            Ok(is_there)
        });
        if self.answers_at_once(core) {
            self.synced(task.wait());
        } else {
            self.syncing = Some(task);
        }
    }

    /// Nobody finds a file without its name, so the next round asks again for one that the disk
    /// has refused, and for the song. A round can end when the next recording has begun, so it
    /// never says that the names of that one are there.
    fn synced(&mut self, is_there: Result<bool, SessionError>) {
        self.syncing = None;
        self.are_new |= !is_there.unwrap_or(false);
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
        });
        self.again_at = None;
    }

    /// Goes on with it. Returns the files that were missing in the project until now. Call it
    /// when all edits of a tick are written, because the next ones wait for the flush.
    pub fn look(&mut self, core: &mut Core, is_shared: bool) -> Vec<FileHash> {
        let mut found = self.poll_flush(core);
        self.retry_write(core);
        self.look_for_edits(core);
        if !is_shared && self.landed.is_empty() && self.flushing.is_none() {
            // Nobody waits for them. Once there is a take, somebody can share the song before the
            // disk has it.
            self.waiting.clear();
        }
        let now = core.engine.host_time();
        if self.flushing.is_none() && self.again_at.is_none_or(|at| at <= now) {
            let is_time = self.edits_at <= now || self.answers_at_once(core);
            self.start(core, is_shared && is_time);
        }
        if self.answers_at_once(core) {
            found.extend(self.wait(core));
        }
        found
    }

    fn retry_write(&mut self, core: &mut Core) {
        if core.editor.is_written() {
            self.write_retry = None;
            return;
        }
        let now = core.engine.host_time();
        match self.write_retry {
            None => self.write_retry = Some((retry_at(now, 0, 0), 1)),
            Some((at, refusals)) if at <= now && self.flushing.is_none() => {
                if core.editor.folder().is_some_and(ProjectFolder::is_replaced) {
                    self.tell_loss(core);
                } else {
                    core.editor.write_waiting();
                }
                let ended = core.engine.host_time();
                let rest = ended.saturating_sub(now) * PART_OF_THE_TIME;
                self.write_retry = (!core.editor.is_written())
                    .then(|| (retry_at(ended, refusals, rest), refusals + 1));
            }
            Some(_) => {}
        }
    }

    /// Without a sound device, the time stands still until the next tick.
    pub fn answers_at_once(&self, core: &Core) -> bool {
        #[cfg(test)]
        if self.disk.is_some() {
            return false;
        }
        core.is_offline
    }

    /// Before the song closes, goes to another folder or leaves the others. Asks once for the
    /// takes that are left, or for all edits, also those that a full disk has refused if there is
    /// room again. Returns the same as [`look`](Self::look), because Save As can fail and the song
    /// goes on.
    pub fn finish(&mut self, core: &mut Core, for_edits: bool) -> Vec<FileHash> {
        let mut found = self.wait(core);
        core.editor.write_waiting();
        self.look_for_edits(core);
        self.start(core, for_edits);
        found.extend(self.wait(core));
        found
    }

    /// Remembers how long the new edits wait. Says it if nobody will find them.
    fn look_for_edits(&mut self, core: &mut Core) {
        let edits = core.editor.outgoing();
        let seen = |edit: &Change| Some(edit.id) == self.newest;
        let new = edits.iter().rposition(seen).map_or(0, |place| place + 1);
        let new = edits.get(new);
        if let Some(new) = new {
            let until = core.engine.host_time() + host_time_from_nanos(LONGEST_NANOS);
            self.waiting.push_back((new.id, until));
        }
        let has_new = new.is_some();
        self.newest = edits.last().map(|edit| edit.id);
        if has_new && core.editor.folder().is_some_and(ProjectFolder::is_replaced) {
            self.tell_loss(core);
        }
    }

    fn tell_loss(&mut self, core: &mut Core) {
        if !std::mem::replace(&mut self.has_told_loss, true) {
            let lost = EditError::Unreadable(io::ErrorKind::InvalidData.into());
            core.notice(SessionError::from(lost).to_string());
        }
    }

    /// Save confirmed the log, including its new history entry.
    pub fn disk_is_well(&mut self, core: &mut Core) {
        self.again_at = None;
        self.refusals = 0;
        self.write_retry = None;
        self.look_for_edits(core);
        self.saved_edits = self.waiting.len();
        if let Some(flushing) = &mut self.flushing {
            flushing.is_older = true;
        }
        self.release_saved_edits();
    }

    /// A take still needs its own flush before it and the edits after it can leave the queue.
    fn release_saved_edits(&mut self) {
        if self.landed.is_empty() && self.flushing.as_ref().is_none_or(|it| it.takes.is_empty()) {
            let saved = std::mem::take(&mut self.saved_edits);
            self.waiting.drain(..saved);
            if let Some(flushing) = &mut self.flushing {
                flushing.edits = flushing.edits.saturating_sub(saved);
            }
        }
    }

    /// What the disk has not confirmed stays in the folder that the song has left. The next
    /// start there finds it.
    pub fn song_moved(&mut self) {
        self.landed.clear();
        self.waiting.clear();
        self.saved_edits = 0;
        self.again_at = None;
        self.refusals = 0;
        self.write_retry = None;
        self.has_told_refusal = false;
        self.has_told_loss = false;
    }

    /// What the others should not get yet, nor anything after it: if the power goes now, it is
    /// gone here. The next start would offer a take that they have already, and take edits that
    /// come back from them for those of somebody else, so that it settles nothing between them.
    pub fn held_back(&self, core: &Core) -> Option<ChangeId> {
        let now = core.engine.host_time();
        let mut waiting = self.waiting.iter();
        waiting.find(|(_, until)| now < *until).map(|it| it.0)
    }

    /// After the normal send, make the tempo available without releasing the rest of its batch.
    pub fn release_through(&mut self, core: &mut Core, tempo: ChangeId) -> Vec<Change> {
        let sent = core.editor.take_outgoing_through(tempo);
        let next = core.editor.outgoing().first().map(|edit| edit.id);
        let now = core.engine.host_time();
        // A flush counts batches, so keep their entries until it answers.
        let mut waiting = self.waiting.iter_mut().filter(|it| now < it.1).peekable();
        let mut batch: Option<&mut (ChangeId, u64)> = None;
        for edit in &sent {
            if waiting.peek().is_some_and(|it| it.0 == edit.id) {
                if let Some((_, until)) = batch.take() {
                    *until = 0;
                }
                batch = waiting.next();
            }
        }
        if let Some((first, until)) = batch {
            if let Some(next) = next.filter(|next| waiting.peek().is_none_or(|it| it.0 != *next)) {
                *first = next;
            } else {
                *until = 0;
            }
        }
        sent
    }

    pub fn is_flushing(&self) -> bool {
        self.flushing.is_some()
    }

    pub fn unconfirmed_audio(&self) -> impl Iterator<Item = FileHash> + '_ {
        self.landed
            .iter()
            .filter_map(|take| take.copy.as_ref().and(take.file))
    }

    pub fn poll_flush(&mut self, core: &mut Core) -> Vec<FileHash> {
        let result = self.flushing.as_ref().and_then(|it| it.task.poll());
        result.map_or_else(Vec::new, |result| self.ended(core, result))
    }

    /// Whether the last flush that has begun is about all of them.
    #[cfg(test)]
    pub fn has_asked_for_takes(&self) -> bool {
        self.landed.is_empty()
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

    /// One flush for all that is there until now. What comes meanwhile is for the next one.
    fn start(&mut self, core: &Core, for_edits: bool) {
        // What a full disk has not taken yet is not in the log.
        let is_written = core.editor.is_written();
        let edits = if is_written { self.waiting.len() } else { 0 };
        if self.landed.is_empty() && !(for_edits && edits > 0) {
            return;
        }
        let Some(folder) = core.editor.folder() else {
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
        self.flushing = Some(Flushing {
            takes,
            edits,
            began: core.engine.host_time(),
            is_older: false,
            task,
        });
    }

    fn ended(
        &mut self,
        core: &mut Core,
        result: Result<Vec<FileHash>, SessionError>,
    ) -> Vec<FileHash> {
        let Some(ended) = self.flushing.take() else {
            return Vec::new();
        };
        let (takes, began) = (ended.takes, ended.began);
        let now = core.engine.host_time();
        let rest = now.saturating_sub(began) * PART_OF_THE_TIME;
        let [least, most] = [EDITS_NANOS, PAUSE_NANOS].map(host_time_from_nanos);
        self.edits_at = began + rest.clamp(least, most);
        match result {
            Ok(found) => {
                self.waiting.drain(..ended.edits);
                self.saved_edits = self.saved_edits.saturating_sub(ended.edits);
                self.release_saved_edits();
                // What cannot be removed is looked at again after the next start.
                let copies = takes.iter().filter_map(|it| it.copy.as_deref());
                let copies = copies.filter(|copy| super::is_here(core, copy));
                copies.for_each(audio_take::remove);
                self.refusals = 0;
                self.has_told_refusal = false;
                found
            }
            Err(_) if ended.is_older => {
                self.landed.splice(0..0, takes);
                Vec::new()
            }
            Err(_) => {
                let is_about_a_take = !takes.is_empty();
                self.landed.splice(0..0, takes);
                self.again_at = Some(retry_at(now, self.refusals, rest));
                let has_lost = core.editor.folder().is_some_and(ProjectFolder::has_lost);
                if has_lost {
                    self.tell_loss(core);
                } else if is_about_a_take && !std::mem::replace(&mut self.has_told_refusal, true) {
                    core.notice(
                        "The disk did not confirm the last recording. Moss tries again. Check \
                         the disk.",
                    );
                } else if !is_about_a_take && self.refusals == 1 {
                    core.notice(
                        "The disk did not confirm the latest edits. Check the disk, then save \
                         the project again.",
                    );
                }
                self.refusals += 1;
                Vec::new()
            }
        }
    }
}

fn retry_at(now: u64, refusals: u32, rest: u64) -> u64 {
    let pause = host_time_from_nanos(AGAIN_NANOS << refusals.min(12));
    let most = host_time_from_nanos(AGAIN_AT_LATEST_NANOS).max(rest);
    now + pause.min(most)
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
        // A power cut can take back the name of a file whose contents are on the disk. And a disk
        // or a backup can leave half a file under the right name. The copy goes after this, so a
        // look at the name is not enough.
        if !store.verify(&media_hash(*file))? {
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
