//! Files on their way: to the server whatever this computer has, and from there
//! what the project needs and the file somebody asked for.
//!
//! The client can let a smaller file pass a long one. Keep the progress of both by
//! file hash. Another thread looks into the folder and puts there what has arrived,
//! because both can take a while.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use moss_media_files::Store;
use moss_project_model::{
    AllSongs, ChangeId, Editor, FileHash, FolderError, PersonId, Project, SlotId, project_file,
};
use moss_sharing::{Client, Event};

use super::pace::{Pace, Retry};
use super::upload_receipts::{History, Log, Upload};
use crate::state::{Core, extension_of, file_hash, media_hash};
use crate::{FileState, Job, JobKind};

/// Edits come in bursts. The folder is read once for many of them.
const REST: Duration = Duration::from_millis(100);
/// Only while more than this is left of a download is it worth asking for another one that may be
/// smaller: the size comes with the first chunk, and one that is larger costs a round trip.
const LONG: u64 = 16 << 20;

fn linked(name: &str) -> String {
    format!("{name} is linked to another file and was not shared.")
}

fn is_linked(reason: &str) -> bool {
    reason.ends_with(" is linked to another file and was not shared.")
}

#[derive(Default)]
pub(super) struct Files {
    worker: Option<Worker>,
    /// Something is new in the project, or perhaps in the folder.
    is_stale: bool,
    /// Remote edits may change what we need to fetch, but cannot add a local upload.
    needs_downloads: bool,
    /// The thread is looking now.
    is_looking: bool,
    scan_error: Option<String>,
    errors: BTreeMap<FileHash, String>,
    errors_changed: bool,
    warned_links: HashSet<FileHash>,
    looked_at: Option<Instant>,
    /// In the store of this project.
    here: HashSet<FileHash>,
    log: Option<Log>,
    history: History,
    /// Confirmed or waiting for a retry on this connection.
    checked: HashSet<FileHash>,
    retries: HashMap<FileHash, Retry>,
    /// A reconnect cannot fix a damaged or unsafe source file.
    blocked: HashSet<FileHash>,
    to_check: VecDeque<LocalFile>,
    /// The small ones first: they are settings and renders, and the others can play
    /// most of the project after a moment.
    to_send: VecDeque<LocalFile>,
    sending: Vec<Transfer>,
    /// What the project needs and is not here, the first one first.
    wanted: Vec<FileHash>,
    /// The same for the other alternatives, also deleted ones.
    elsewhere: Vec<FileHash>,
    /// With those that are here. Somebody can take one out of the folder.
    all_elsewhere: Vec<FileHash>,
    /// It reads the songs now.
    is_looking_elsewhere: bool,
    /// It has answered once. With Main alone, nobody asks.
    has_looked_elsewhere: bool,
    /// What the window has read itself because it could not wait for the thread.
    read_here: RefCell<ReadHere>,
    /// The alternative that was open in the last tick.
    open: ChangeId,
    /// How many changes the closed alternatives had in the last tick.
    closed_changes: usize,
    /// When to ask the thread what the other alternatives need.
    pub(super) pace: Pace,
    /// What was not here to hear the open one, in the last tick. Unlike [`Self::wanted`], it has
    /// what the effects of others make.
    unheard: Vec<FileHash>,
    /// What it does not need now, but should have before it leaves the server.
    wanted_too: BTreeSet<FileHash>,
    /// What the song does not need: first what an edit waits for, then what somebody
    /// wants to look at or hear.
    requested: [Option<FileHash>; 2],
    /// What copies of the song wait for, also if the song itself does not need it any more. It is
    /// theirs, so nobody fetches it for one that is gone.
    for_copies: Vec<Weak<BTreeSet<FileHash>>>,
    /// What the client has been told to fetch and the store does not have yet.
    asked: HashMap<FileHash, Asked>,
    receiving: Vec<Transfer>,
    download_retries: HashMap<FileHash, Retry>,
    arrived: Vec<FileHash>,
}

#[derive(Default)]
struct ReadHere {
    /// What was open then, and how many closed changes and alternatives there were.
    as_of: Option<(ChangeId, usize, usize)>,
    files: Vec<FileHash>,
}

struct Transfer {
    file: FileHash,
    name: String,
    bytes: Option<(u64, u64)>,
    deferred: bool,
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
    /// A local edit can publish new media before the server sees the change.
    pub fn look_again(&mut self) {
        self.is_stale = true;
    }

    pub fn project_changed(&mut self) {
        self.needs_downloads = true;
        self.pace.changed();
    }

    /// Asked in every frame, so the same one again changes nothing.
    pub fn request(&mut self, core: &mut Core, file: Option<FileHash>, for_edit: bool) {
        let requested = &mut self.requested[usize::from(!for_edit)];
        if *requested != file {
            core.changed.files.extend(*requested);
            core.changed.files.extend(file);
            *requested = file;
            // Somebody can have taken it out of the folder since the last look.
            self.is_stale |= file.is_some();
        }
    }

    /// Whether the server has said that it does not have it.
    pub fn is_absent(&self, file: FileHash) -> bool {
        matches!(self.asked.get(&file), Some(Asked::Absent))
    }

    pub fn received(&self) -> impl Iterator<Item = (FileHash, u64)> + '_ {
        self.receiving
            .iter()
            .filter_map(|transfer| transfer.bytes.map(|(done, _)| (transfer.file, done)))
    }

    /// Whether [`Self::all_elsewhere`] says what is needed now that this one is open.
    pub fn knows_elsewhere(&self, open: ChangeId) -> bool {
        let is_new = self.pace.is_done() && !self.is_looking_elsewhere;
        self.has_looked_elsewhere && is_new && self.open == open
    }

    /// What the other alternatives need, here or not, as the thread has said it the last time.
    pub fn all_elsewhere(&self) -> Option<&[FileHash]> {
        self.has_looked_elsewhere.then_some(&self.all_elsewhere)
    }

    /// The same as it is now, for somebody who cannot wait. In a large song, that stops the window
    /// for half a second after each change.
    pub fn read_elsewhere(&self, core: &Core) -> Vec<FileHash> {
        let editor = &core.editor;
        let open = editor.alternative();
        let closed_changes = editor.closed_changes();
        if self.knows_elsewhere(open) && self.closed_changes == closed_changes {
            return self.all_elsewhere.clone();
        }
        let now = Some((open, closed_changes, editor.alternatives().len()));
        let mut read = self.read_here.borrow_mut();
        if read.as_of != now {
            let songs = editor.closed_songs().filter_map(|(_, song)| song);
            let is_here = |file| core.store.contains(&media_hash(file));
            read.files = files_elsewhere(songs, editor.me(), is_here);
            read.as_of = now;
        }
        read.files.clone()
    }

    /// What the open one cannot play yet, because it was not here in the last tick.
    pub fn unheard(&self) -> &[FileHash] {
        &self.unheard
    }

    /// The server has them. They come after what the project needs.
    pub fn fetch_too(&mut self, files: BTreeSet<FileHash>) {
        self.wanted_too = files;
    }

    /// Those of them that have not arrived yet.
    pub fn still_wanted(&self) -> BTreeSet<FileHash> {
        self.wanted_too.clone()
    }

    /// They come whatever becomes of the song, as long as the copy keeps this list.
    pub fn fetch_for_copy(&mut self, files: &Arc<BTreeSet<FileHash>>) {
        self.for_copies.retain(|it| it.strong_count() > 0);
        self.for_copies.push(Arc::downgrade(files));
    }

    /// Whether they are on this list still.
    pub fn fetches_for_copy(&self, files: &Arc<BTreeSet<FileHash>>) -> bool {
        self.for_copies
            .iter()
            .any(|it| it.as_ptr() == Arc::as_ptr(files))
    }

    /// The client resumes its active transfers, but a restored server can
    /// have lost files it confirmed on the previous connection.
    pub fn connected(&mut self) {
        self.retry_downloads();
        if !self.checked.is_empty() {
            self.checked.clear();
            self.look_again();
        }
    }

    /// Try Again keeps the connection and files already confirmed on it.
    pub fn retry_uploads(&mut self) {
        self.blocked.clear();
        for file in self.retries.keys() {
            self.checked.remove(file);
        }
        self.retries.clear();
        self.looked_at = None;
        self.look_again();
    }

    pub fn retry_downloads(&mut self) {
        self.download_retries.clear();
    }

    fn retry_due(&mut self, now: Instant) {
        for (file, retry) in &self.retries {
            // Keep the delay until success, but only request one scan.
            if retry.at <= now && self.checked.remove(file) {
                self.is_stale = true;
            }
        }
    }

    /// A new client knows nothing of what the last one was told.
    pub fn start_again(&mut self, log: Option<Log>) {
        if self.worker.is_none() {
            self.log = log;
        }
        self.checked.clear();
        self.to_send.clear();
        self.to_check.clear();
        self.asked.clear();
        self.retry_downloads();
        self.sending.clear();
        self.receiving.clear();
        self.looked_at = None;
        self.look_again();
        self.project_changed();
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
                Done::Known(history) => self.history = history,
                Done::LogError(error) => core.notice(format!(
                    "Moss could not remember which files it has sent. Check your settings folder. {error}"
                )),
                Done::Looked(result) => self.scanned(core, result),
                Done::Elsewhere(result) => {
                    self.is_looking_elsewhere = false;
                    match result {
                        Ok(files) => {
                            self.elsewhere.clone_from(&files);
                            self.all_elsewhere = files;
                            self.has_looked_elsewhere = true;
                            // The window of Share waits for this.
                            core.changed.sharing = true;
                        }
                        // Perhaps it can be read in a moment.
                        Err(_) => self.project_changed(),
                    }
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
            self.elsewhere.retain(|file| !here.contains(file));
            self.wanted_too.retain(|file| !here.contains(file));
            self.asked.retain(|file, _| !here.contains(file));
            self.download_retries.retain(|file, _| !here.contains(file));
            // It can also have been put there by hand, which nobody else has noticed.
            for requested in &mut self.requested {
                self.arrived
                    .extend(requested.take_if(|file| here.contains(file)));
            }
        }
    }

    fn scanned(&mut self, core: &mut Core, result: io::Result<Scan>) {
        self.is_looking = false;
        let scan = match result {
            Ok(scan) => scan,
            Err(error) => {
                let text = format!(
                    "Moss could not check the media folder. Check its location and permissions. Moss will try again. {error}"
                );
                if self.scan_error.as_ref() != Some(&text) {
                    core.notice(&text);
                    self.errors_changed = true;
                    self.scan_error = Some(text);
                }
                self.look_again();
                return;
            }
        };
        self.scan_error = None;
        self.errors_changed = true;
        self.errors.clear();
        for (file, reason) in scan.skipped {
            self.warn_link(core, file, reason);
        }
        self.here.clear();

        self.wanted = files_of(core.editor.project());
        self.elsewhere.clone_from(&self.all_elsewhere);
        self.needs_downloads = false;
        self.to_send.clear();
        self.to_check.clear();
        for local in scan.files {
            let file = local.hash;
            if !self.here.insert(file) {
                continue;
            }
            if let Some(Upload::Failed(reason)) = self.history.get(&file) {
                self.errors.insert(file, reason.clone());
            }
            if self.checked.contains(&file)
                || self.blocked.contains(&file)
                || self.sending.iter().any(|t| t.file == file)
            {
                continue;
            }
            // A restored server may need an old file again. Check these last,
            // without making new recordings wait behind the entire project.
            if self.history.contains_key(&file) {
                self.to_check.push_back(local);
            } else {
                self.to_send.push_back(local);
            }
        }
        self.here.extend(scan.hard_links);
    }

    pub fn take_errors(&mut self) -> Option<Vec<String>> {
        std::mem::take(&mut self.errors_changed).then(|| {
            self.scan_error
                .iter()
                .chain(self.errors.values())
                .cloned()
                .collect()
        })
    }

    /// Scan locally in every connection state. Only transfers need the client.
    pub fn tick(&mut self, core: &mut Core, client: Option<&Client>, missing: Option<&[FileHash]>) {
        if client.is_some() {
            self.retry_due(Instant::now());
        }
        let Some(folder) = core.editor.folder() else {
            return;
        };
        let incoming = folder.path().join("incoming");
        let delay = if self.scan_error.is_some() {
            Duration::from_secs(1)
        } else {
            REST
        };
        let rests = self.looked_at.is_some_and(|at| at.elapsed() < delay);
        if self.is_stale && !self.is_looking && !rests {
            let folder = folder.files();
            self.worker(&core.store, &incoming).look(folder);
            (self.is_stale, self.is_looking) = (false, true);
            self.looked_at = Some(Instant::now());
        }
        if self.needs_downloads && !self.is_looking && !self.is_stale && !rests {
            self.wanted = files_of(core.editor.project());
            self.wanted.retain(|file| !self.here.contains(file));
            self.needs_downloads = false;
            self.looked_at = Some(Instant::now());
        }
        if let Some(missing) = missing {
            self.unheard = missing.to_vec();
            self.look_elsewhere(core);
        }
        let Some(client) = client else { return };
        if self.scan_error.is_some() {
            return;
        }
        if let Some(LocalFile {
            hash: file, path, ..
        }) = self.next_upload()
        {
            // A file can wait in the queue for a long time after the scan.
            let metadata = path
                .parent()
                .filter(|dir| dir.symlink_metadata().is_ok_and(|m| m.is_dir()))
                .and_then(|_| path.symlink_metadata().ok());
            if !metadata.is_some_and(|m| m.is_file()) {
                self.look_again();
                return;
            }
            if project_file::names_at(&path).is_ok_and(|names| names != 1) {
                self.linked(core, file, &path);
                return;
            }
            self.sending
                .push(Transfer::upload(&core.editor, file, &path));
            client.upload(file.0, path);
            core.changed.jobs = true;
        }
        // On shutdown only finish uploads.
        let Some(missing) = missing else { return };
        // Until the folder has been read, a new file of this computer looks like one
        // that is missing.
        let can_receive = match self.receiving.as_slice() {
            [] => true,
            [transfer] => transfer
                .remaining()
                .is_some_and(|remaining| remaining > LONG),
            _ => false,
        };
        if can_receive
            && !self.is_stale
            && !self.is_looking
            && let Some(file) = self.next_download(missing, Instant::now())
        {
            if let Err(error) = project_file::directory(&incoming) {
                self.has_failed(core, file, &format!("Cannot receive this file. {error}"));
                return;
            }
            client.download(file.0, incoming);
            self.asked.insert(file, Asked::Coming);
            self.receiving.push(Transfer::new(&core.editor, file));
            core.changed.jobs = true;
            core.changed.files.insert(file);
        }
    }

    /// Asks what the other alternatives need, if something has changed and it is time. If
    /// somebody goes to another one meanwhile, the answer still counts until the next one.
    fn look_elsewhere(&mut self, core: &Core) {
        let open = core.editor.alternative();
        let closed_changes = core.editor.closed_changes();
        if self.open != open || self.closed_changes != closed_changes {
            self.open = open;
            self.closed_changes = closed_changes;
            self.project_changed();
        }
        if self.is_looking_elsewhere || !self.pace.is_due() {
            return;
        }
        self.pace.done();
        let song = core.editor.folder().map(|folder| folder.path().to_owned());
        if let Some(song) = song.filter(|_| core.editor.alternatives().len() > 1) {
            self.is_looking_elsewhere = true;
            self.worker(&core.store, &song.join("incoming"))
                .look_elsewhere(song, open, core.editor.me());
        }
    }

    fn next_upload(&mut self) -> Option<LocalFile> {
        let mut active = self.sending.iter().filter(|transfer| !transfer.deferred);
        let remaining = match (active.next(), active.next()) {
            (None, _) => None,
            (Some(transfer), None) => Some(transfer.remaining()?),
            _ => return None,
        };
        let fits = |file: &LocalFile| remaining.is_none_or(|bytes| file.size < bytes);
        [&mut self.to_send, &mut self.to_check]
            .into_iter()
            .find(|queue| queue.front().is_some_and(fits))?
            .pop_front()
    }

    pub fn has_downloads_to_retry(&self, missing: &[FileHash]) -> bool {
        !self.download_retries.is_empty()
            && self
                .unasked_downloads(missing)
                .any(|file| self.download_retries.contains_key(&file))
    }

    fn next_download(&self, missing: &[FileHash], now: Instant) -> Option<FileHash> {
        self.unasked_downloads(missing).find(|file| {
            self.download_retries
                .get(file)
                .is_none_or(|retry| retry.at <= now)
        })
    }

    fn unasked_downloads<'a>(
        &'a self,
        missing: &'a [FileHash],
    ) -> impl Iterator<Item = FileHash> + 'a {
        let for_copies = self.for_copies.iter().filter_map(Weak::upgrade);
        missing
            .iter()
            .chain(&self.wanted)
            .copied()
            .chain(self.requested.into_iter().flatten())
            .chain(for_copies.flat_map(|files| BTreeSet::clone(&files)))
            .chain(self.elsewhere.iter().chain(&self.wanted_too).copied())
            .filter(|file| !self.here.contains(file) && !self.asked.contains_key(file))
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
                let file = FileHash(hash);
                if uploading {
                    // Even a zero-byte Resume supersedes the last refusal.
                    self.remember(file, None);
                    self.errors_changed |= self.errors.remove(&file).is_some();
                }
                let transfers = if uploading {
                    &mut self.sending
                } else {
                    &mut self.receiving
                };
                if let Some(transfer) = transfers.iter_mut().find(|it| it.file == file) {
                    transfer.bytes = Some((done, total));
                    transfer.deferred = false;
                } else {
                    let mut transfer = Transfer::new(&core.editor, file);
                    transfer.bytes = Some((done, total));
                    transfers.push(transfer);
                }
                if !uploading {
                    // The server may have found one it reported missing.
                    self.asked.insert(file, Asked::Coming);
                    core.changed.files.insert(file);
                }
            }
            Event::Uploaded { hash } => {
                let file = FileHash(hash);
                self.confirmed(file);
                self.sending.retain(|it| it.file != file);
            }
            Event::FileReady { hash, path } => {
                let file = FileHash(hash);
                self.confirmed(file);
                // The download may have raced a local import.
                if !self.sending.iter().any(|it| it.file == file) {
                    self.to_send.retain(|local| local.hash != file);
                    self.to_check.retain(|local| local.hash != file);
                }
                self.asked.insert(file, Asked::Arrived);
                self.receiving.retain(|it| it.file != file);
                if let Some(incoming) = path.parent().map(Path::to_owned) {
                    self.worker(&core.store, &incoming).keep(file, path);
                }
            }
            Event::FileMissing { hash } => {
                self.asked.insert(FileHash(hash), Asked::Absent);
                self.receiving.retain(|it| it.file.0 != hash);
                core.changed.files.insert(FileHash(hash));
            }
            Event::DownloadDeferred { hash } => {
                self.receiving.retain(|it| it.file.0 != hash);
                let file = FileHash(hash);
                self.asked.insert(file, Asked::Coming);
                core.changed.files.insert(file);
            }
            Event::UploadDeferred { hash } => {
                if let Some(transfer) = self.sending.iter_mut().find(|it| it.file.0 == hash) {
                    transfer.deferred = true;
                }
            }
            Event::FileError {
                hash,
                reason,
                uploading,
            } => {
                let file = FileHash(hash);
                if uploading {
                    self.rejected(core, file, reason);
                    self.sending.retain(|it| it.file != file);
                } else {
                    self.receiving.retain(|it| it.file != file);
                    self.has_failed(
                        core,
                        file,
                        &format!("A file from the others did not arrive. {reason}"),
                    );
                }
            }
            _ => return,
        }
        core.changed.jobs = true;
    }

    fn remember(&mut self, file: FileHash, outcome: Option<Upload>) {
        if self.history.get(&file) == outcome.as_ref() {
            return;
        }
        if let Some(worker) = &self.worker {
            let _ = worker.tasks.send(Task::Remember(file, outcome.clone()));
        }
        match outcome {
            Some(upload) => {
                self.history.insert(file, upload);
            }
            None => {
                self.history.remove(&file);
            }
        }
    }

    fn confirmed(&mut self, file: FileHash) {
        self.retries.remove(&file);
        self.blocked.remove(&file);
        self.checked.insert(file);
        self.remember(file, Some(Upload::Confirmed));
        self.errors_changed |= self.errors.remove(&file).is_some();
    }

    fn rejected(&mut self, core: &mut Core, file: FileHash, reason: String) {
        if is_linked(&reason) {
            self.warn_link(core, file, reason);
            self.look_again();
            return;
        }
        let name = self
            .sending
            .iter()
            .find(|it| it.file == file)
            .map(|t| t.name.clone())
            .unwrap_or_default();
        let message = format!("A file could not be sent to the others. “{name}” — {reason}");
        // moss-sharing includes the source path before these errors.
        let permanent = reason
            .ends_with("Upload checksum failed. Check the source and upload again.")
            || reason.ends_with("Check the transfer offset and file size (64 GiB maximum).");
        if self.errors.get(&file) != Some(&message)
            && (permanent || !self.retries.contains_key(&file))
        {
            core.notice(&message);
        }
        self.errors.insert(file, message.clone());
        self.errors_changed = true;
        if permanent {
            self.retries.remove(&file);
            self.blocked.insert(file);
        } else {
            let retry = Retry::after(self.retries.get(&file));
            self.retries.insert(file, retry);
            self.checked.insert(file);
        }
        self.remember(file, Some(Upload::Failed(message)));
    }

    fn linked(&mut self, core: &mut Core, file: FileHash, path: &Path) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.warn_link(core, file, linked(&name));
    }

    fn warn_link(&mut self, core: &mut Core, file: FileHash, reason: String) {
        if is_linked(&reason) {
            self.retries.remove(&file);
            self.blocked.insert(file);
            self.remember(file, Some(Upload::Failed(reason.clone())));
        }
        if self.warned_links.insert(file) {
            core.notice(&reason);
        }
        self.errors.insert(file, reason);
        self.errors_changed = true;
    }

    /// Tries again later, and says it only once.
    fn has_failed(&mut self, core: &mut Core, file: FileHash, text: &str) {
        self.asked.remove(&file);
        core.changed.files.insert(file);
        self.is_stale = true;
        let retry = Retry::after_with_limits(
            self.download_retries.get(&file),
            Duration::from_secs(20),
            Duration::from_secs(300),
        );
        if self.download_retries.insert(file, retry).is_none() {
            core.notice(text);
        }
    }

    /// `None` for a file that nobody can send now. `is_missed` if the song has just found out
    /// that it needs it.
    pub fn progress(&self, file: FileHash, is_missed: bool, is_alone: bool) -> Option<FileState> {
        if let Some(transfer) = self.receiving.iter().find(|it| it.file == file) {
            return Some(FileState::Downloading(transfer.fraction()));
        }
        let is_wanted = is_missed || self.wanted.contains(&file) || self.elsewhere.contains(&file);
        match self.asked.get(&file) {
            Some(Asked::Arrived) => Some(FileState::Downloading(1.0)),
            Some(Asked::Absent) if is_alone || !is_wanted => None,
            Some(_) => Some(FileState::Downloading(0.0)),
            None => (is_wanted || self.requested.contains(&Some(file)))
                .then_some(FileState::Downloading(0.0)),
        }
    }

    pub fn uploads(&self) -> Option<usize> {
        if self.scan_error.is_some() {
            return None;
        }
        let count = self.to_send.len() + self.to_check.len() + self.sending.len();
        // An empty queue means little until the latest scan has returned.
        (count > 0 || (!self.is_stale && !self.is_looking)).then_some(count)
    }

    pub fn jobs(&self) -> Vec<Job> {
        let downloading = self
            .receiving
            .iter()
            .any(|transfer| transfer.bytes.is_some());
        [
            (JobKind::Sending, &self.sending),
            (JobKind::Receiving, &self.receiving),
        ]
        .into_iter()
        .flat_map(|(kind, transfers)| {
            transfers
                .iter()
                // A probe can go back to waiting without starting another download.
                .filter(move |transfer| {
                    kind != JobKind::Receiving || !downloading || transfer.bytes.is_some()
                })
                .map(move |transfer| Job {
                    kind,
                    name: transfer.name.clone(),
                    fraction: (!transfer.deferred).then(|| transfer.fraction()),
                })
        })
        .collect()
    }

    fn worker(&mut self, store: &Store, incoming: &Path) -> &Worker {
        let start = || Worker::start(store.clone(), incoming, self.log.take());
        self.worker.get_or_insert_with(start)
    }
}

impl Transfer {
    fn upload(editor: &Editor, file: FileHash, path: &Path) -> Self {
        let name = name_of(editor, file).unwrap_or_else(|| {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
        Self {
            file,
            name,
            bytes: None,
            deferred: false,
        }
    }

    fn new(editor: &Editor, file: FileHash) -> Self {
        let name = name_of(editor, file).or_else(|| {
            editor
                .named_audio_files()
                .into_iter()
                .find(|row| row.file == file)
                .map(|row| row.name)
        });
        Self {
            file,
            name: name.unwrap_or_else(|| "A file".into()),
            bytes: None,
            deferred: false,
        }
    }

    fn fraction(&self) -> f32 {
        self.bytes
            .map_or(0.0, |(done, total)| done as f32 / total.max(1) as f32)
    }

    fn remaining(&self) -> Option<u64> {
        self.bytes.map(|(done, total)| total.saturating_sub(done))
    }
}

/// What the project needs to be heard and edited here, in the order of the song.
/// Settings come first. They are small, and a plugin of mine on another computer
/// does not play without them.
pub(super) fn files_of(project: &Project) -> Vec<FileHash> {
    let settings = project.slots_in_use().filter_map(|slot| slot.state);
    let mut files: Vec<_> = settings.collect();
    for track in project.strips_in_order() {
        if let Some(slot) = project.instrument(track.id) {
            files.extend(project.sounds(slot.id).map(|sound| sound.zone.file));
        }
    }
    let mut clips: Vec<_> = project.clips().collect();
    clips.sort_by_key(|clip| clip.start);
    // Nobody hears the rest of a region that is cut, until somebody drags its edge.
    let mut hidden = Vec::new();
    for clip in clips {
        // Takes that nobody has chosen too: somebody may want to hear them.
        let recordings = project.files_of(clip);
        if !recordings.is_empty() {
            files.extend(recordings);
            continue;
        }
        for pass in project.render_passes(clip) {
            let version = project.version_at(clip, pass);
            files.extend(version.iter().flat_map(|(version, _)| version.files()));
            let whole = project.whole_version(clip, pass);
            hidden.extend(whole.iter().flat_map(|(version, _)| version.files()));
        }
    }
    files.extend(hidden);
    each_once(files)
}

/// What the other alternatives need than the open one, Main first. Also the deleted ones, which
/// can come back. One that a newer Moss has edited cannot say it.
fn files_elsewhere(
    songs: impl Iterator<Item = Project>,
    me: PersonId,
    is_here: impl Fn(FileHash) -> bool,
) -> Vec<FileHash> {
    let files = songs.flat_map(|project| {
        let mut files = files_of(&project);
        files.extend(prints_of(&project, me, &is_here));
        files
    });
    each_once(files.collect())
}

/// For the thread, which has only the folder of the song.
fn read_files_elsewhere(
    song: &Path,
    open: ChangeId,
    me: PersonId,
    is_here: impl Fn(FileHash) -> bool,
) -> Result<Vec<FileHash>, FolderError> {
    let all = AllSongs::read(song)?;
    let closed = all.last_changes().filter(|(id, _)| *id != open);
    let songs = closed.filter_map(|(id, _)| all.song(id));
    Ok(files_elsewhere(songs, me, is_here))
}

/// What the effects of others make of the regions, which do not run here. For the open song, the
/// playback plan asks for it.
///
/// Behind those there can be effects of mine. Their files are usually here, where they were made.
/// If not, this is another computer of mine, where a plug-in can be missing. Then also one with
/// other settings is better than nothing.
fn prints_of(
    project: &Project,
    me: PersonId,
    is_here: &impl Fn(FileHash) -> bool,
) -> Vec<FileHash> {
    let is_mine = |owner: Option<PersonId>| owner.is_none_or(|owner| owner == me);
    let must_fit = |slot| (project.slot(slot)).is_some_and(|slot| is_mine(slot.owner));
    let mut files = Vec::new();
    for track in project.tracks_in_order() {
        let segments = project.segments(track.id);
        if segments.is_empty() {
            continue;
        }
        for passage in project.passages(track.id) {
            let mut prints = project.prints_for(&passage);
            for segment in segments.iter().rev() {
                let exact = prints.exact(segment);
                // An older one stands in until there is a new one, first of all one that is here.
                let mut older = |must_fit: &dyn Fn(SlotId) -> bool| {
                    let newest = prints.older(segment, must_fit, |_| true)?;
                    let here = prints.older(segment, must_fit, is_here);
                    Some(here.unwrap_or(newest))
                };
                let found = match exact {
                    Some(print) => vec![print.file],
                    None => {
                        let parts = older(&must_fit).or_else(|| older(&|_| false));
                        parts.iter().flatten().map(|part| part.file).collect()
                    }
                };
                let has_all = !found.is_empty() && !is_mine(segment.owner);
                files.extend(found);
                if has_all {
                    break;
                }
            }
        }
    }
    files
}

fn each_once(mut files: Vec<FileHash>) -> Vec<FileHash> {
    let mut known = HashSet::new();
    files.retain(|file| known.insert(*file));
    files
}

/// For the display of what is on its way.
fn name_of(editor: &Editor, file: FileHash) -> Option<String> {
    let project = editor.project();
    let clip = project.clips().find(|clip| {
        project.files_of(clip).contains(&file)
            || (project.versions_played_by(clip)).any(|it| it.files().any(|f| f == file))
    });
    let slot = || project.slots_in_use().find(|slot| slot.state == Some(file));
    match clip {
        Some(clip) => Some(
            editor
                .recording_file_name(clip.source)
                .unwrap_or(&clip.name)
                .to_owned(),
        ),
        None => slot().map(|slot| slot.device.name().into()),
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
    /// What the other alternatives of this song play than the open one, on a computer of this
    /// person.
    Elsewhere(PathBuf, ChangeId, PersonId),
    Remember(FileHash, Option<Upload>),
    Keep(FileHash, PathBuf),
}

enum Done {
    Known(History),
    LogError(io::Error),
    Looked(io::Result<Scan>),
    Elsewhere(Result<Vec<FileHash>, FolderError>),
    Kept(FileHash, Result<(), String>),
}

impl Worker {
    fn start(store: Store, incoming: &Path, log: Option<Log>) -> Self {
        let (tasks, todo) = mpsc::channel();
        let (done, results) = mpsc::channel();
        // Left over from a crash. The server still has what is in there.
        let _ = fs::remove_dir_all(incoming);
        thread::spawn(move || {
            let mut warned = false;
            if let Some(log) = &log {
                let result = match log.read() {
                    Ok(history) => Done::Known(history),
                    Err(error) => {
                        warned = true;
                        Done::LogError(error)
                    }
                };
                let _ = done.send(result);
            }
            for task in todo {
                let result = match task {
                    Task::Look(folder) => Done::Looked(files_in(&folder)),
                    Task::Elsewhere(song, open, me) => {
                        let here: HashSet<_> =
                            store.list().unwrap_or_default().into_iter().collect();
                        let is_here = |file| here.contains(&media_hash(file));
                        Done::Elsewhere(read_files_elsewhere(&song, open, me, is_here))
                    }
                    Task::Keep(file, path) => Done::Kept(file, keep(&store, file, &path)),
                    Task::Remember(file, outcome) => {
                        let Some(log) = &log else { continue };
                        match log.record(file, outcome) {
                            Err(error) if !warned => {
                                warned = true;
                                Done::LogError(error)
                            }
                            _ => continue,
                        }
                    }
                };
                // Finish queued receipts even if the project just closed.
                let _ = done.send(result);
            }
        });
        Self { tasks, results }
    }

    fn look(&self, folder: PathBuf) {
        // The thread only ends after `self`.
        let _ = self.tasks.send(Task::Look(folder));
    }

    fn look_elsewhere(&self, song: PathBuf, open: ChangeId, me: PersonId) {
        let _ = self.tasks.send(Task::Elsewhere(song, open, me));
    }

    fn keep(&self, file: FileHash, path: PathBuf) {
        let _ = self.tasks.send(Task::Keep(file, path));
    }
}

#[derive(Default)]
struct Scan {
    files: Vec<LocalFile>,
    skipped: Vec<(FileHash, String)>,
    hard_links: Vec<FileHash>,
}

struct LocalFile {
    hash: FileHash,
    path: PathBuf,
    size: u64,
}

/// Those that the server should have, also if they cannot be sent.
pub(super) fn all_in(folder: &Path) -> io::Result<Vec<FileHash>> {
    let scan = files_in(folder)?;
    let files = scan.files.into_iter().map(|it| it.hash);
    Ok(files
        .chain(scan.skipped.into_iter().map(|it| it.0))
        .collect())
}

/// Never mistake a partial listing for a complete one. DirEntry::metadata
/// inspects a link itself, even when its target is outside the project.
fn files_in(folder: &Path) -> io::Result<Scan> {
    project_file::check_directory(folder)?;
    let mut scan = Scan::default();
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        // Files still being written have other names.
        let Some(file) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse().ok())
        else {
            continue;
        };
        if path.extension().is_none() {
            continue;
        }
        let metadata = entry
            .metadata()
            .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !metadata.is_file() {
            let what = match metadata.is_symlink() {
                true => format!(
                    "Moss skipped {name}. It is a symbolic link. Replace it with a regular file \
                     to share it."
                ),
                false => format!(
                    "Moss skipped {name}. It is not a regular file. Replace it with a regular \
                     file to share it."
                ),
            };
            scan.skipped.push((file, what));
        } else if project_file::names_at(&path).is_ok_and(|names| names != 1) {
            scan.hard_links.push(file);
            scan.skipped.push((file, linked(&name)));
        } else {
            files.push((metadata.len(), file, path));
        }
    }
    files.sort();
    scan.files = files
        .into_iter()
        .map(|(size, hash, path)| LocalFile { hash, path, size })
        .collect();
    Ok(scan)
}

/// Puts a file into the store that has arrived without an extension.
fn keep(store: &Store, file: FileHash, path: &Path) -> Result<(), String> {
    if store.contains(&media_hash(file)) {
        // Recorded or rendered here meanwhile.
        return fs::remove_file(path).map_err(|error| error.to_string());
    }
    let named = path.with_extension(extension_of(&start_of(path).map_err(|e| e.to_string())?));
    project_file::replace(path, &named).map_err(|error| error.to_string())?;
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
    use crate::links::symlink;
    use crate::sharing::local_server;
    use crate::support::TempFolder;
    use moss_project_model::{Change, Device, NewPrint, NewRecording, Person, TrackId, TrackKind};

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

    /// A file that is only a number, at a place of its own.
    fn record(editor: &mut Editor, track: TrackId, file: u8) {
        let recording = NewRecording {
            file: FileHash([file; 32]),
            frames: 1_000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        };
        let start = i64::from(file) * 1_000;
        (editor.add_recording(track, recording, start, 0, "Take")).unwrap();
    }

    fn create(folder: &TempFolder, name: &str) -> Editor {
        let me = Person {
            id: PersonId::from_raw(name.len() as u128),
            name: name.into(),
            colour: None,
        };
        Editor::create(&folder.path().join(name), me).unwrap()
    }

    /// The files that her computer made of what goes through her effect.
    fn print(editor: &mut Editor, file: u8) {
        let (project, me) = (editor.project(), editor.me());
        let jobs = project.print_jobs(me, |_| true, |_| true, |_, _| false);
        let [job] = &jobs[..] else {
            panic!("{jobs:?}");
        };
        let new = NewPrint {
            job: job.clone(),
            file: FileHash([file; 32]),
            gain: 1.0,
            bpm: project.tempo().bpm_at(0.0),
            frames: 1_000,
        };
        editor.publish_print(&new).unwrap();
    }

    /// Ben records in “Slow”. It goes through his effect, and then through Anna’s.
    #[test]
    fn the_thread_says_which_prints_closed_alternatives_play() {
        let folder = TempFolder::new("prints");
        let (mut anna, mut ben) = (create(&folder, "Anna.moss"), create(&folder, "Ben.moss"));
        let mut seen = 0;
        let mut send = |from: &mut Editor, to: &mut Editor| {
            let changes = from.take_outgoing();
            seen += changes.len() as u64;
            let numbers = seen + 1 - changes.len() as u64..;
            to.receive(numbers.clone().zip(changes.clone())).unwrap();
            from.receive(numbers.zip(changes)).unwrap();
        };
        let track = ben.add_track(TrackKind::Audio, "Voice", None).unwrap();
        let effect = || Device::Plugin(crate::support::effect());
        ben.add_slot(track, effect(), None, None).unwrap();
        send(&mut ben, &mut anna);
        anna.add_slot(track, effect(), None, None).unwrap();
        send(&mut anna, &mut ben);
        let slow = ben.new_alternative("Slow").unwrap();
        record(&mut ben, track, 1);
        print(&mut ben, 11);
        send(&mut ben, &mut anna);
        anna.open_alternative(slow).unwrap();
        print(&mut anna, 12);
        send(&mut anna, &mut ben);

        // Hers can play in Main, too, but perhaps not on her other computer.
        let look = |editor: &Editor| {
            let song = editor.folder().unwrap().path();
            let files = read_files_elsewhere(song, ChangeId::MAIN, editor.me(), |_| false).unwrap();
            files.iter().map(|it| it.0[0]).collect::<Vec<_>>()
        };
        assert_eq!((look(&anna), look(&ben)), (vec![1, 12, 11], vec![1, 12]));

        // The old ones stand in, until there are new ones.
        let clip = ben.project().clips().next().unwrap();
        let edge = (clip.id, (clip.start + clip.repeats_until) / 2);
        ben.trim_right(&[edge]).unwrap();
        send(&mut ben, &mut anna);
        assert_eq!((look(&anna), look(&ben)), (vec![1, 12, 11], vec![1, 12]));
    }

    /// He has turned his effect twice since, and nobody has rendered the last one yet. It is the
    /// same on another computer of his, where the plug-in can be missing.
    #[test]
    fn an_older_print_that_is_here_is_enough() {
        let folder = TempFolder::new("older-prints");
        let mut ben = create(&folder, "Ben.moss");
        let track = ben.add_track(TrackKind::Audio, "Voice", None).unwrap();
        ben.new_alternative("Slow").unwrap();
        let effect = Device::Plugin(crate::support::effect());
        let slot = ben.add_slot(track, effect, None, None).unwrap();
        record(&mut ben, track, 1);
        for settings in [21, 22] {
            print(&mut ben, settings - 10);
            ben.set_slot_state(slot, FileHash([settings; 32])).unwrap();
        }
        ben.open_alternative(ChangeId::MAIN).unwrap();

        let song = ben.folder().unwrap().path();
        for me in [PersonId::from_raw(1), ben.me()] {
            let look = |here: &[u8]| {
                let is_here = |file: FileHash| here.contains(&file.0[0]);
                let files = read_files_elsewhere(song, ChangeId::MAIN, me, is_here).unwrap();
                files.iter().map(|it| it.0[0]).collect::<Vec<_>>()
            };
            assert_eq!(look(&[]), [22, 1, 12]);
            assert_eq!(look(&[11]), [22, 1, 11]);
            assert_eq!(look(&[11, 12]), [22, 1, 12]);
        }
    }

    /// Ben has made them. The last one he has edited with a newer Moss.
    #[test]
    fn the_thread_says_what_closed_alternatives_play() {
        let folder = TempFolder::new("elsewhere");
        let (mut anna, mut ben) = (create(&folder, "Anna.moss"), create(&folder, "Ben.moss"));
        let track = ben.add_track(TrackKind::Audio, "Voice", None).unwrap();
        record(&mut ben, track, 1);
        for (name, file) in [("Slow", 3), ("Gone", 2), ("Newer", 4)] {
            ben.new_alternative(name).unwrap();
            record(&mut ben, track, file);
            ben.open_alternative(ChangeId::MAIN).unwrap();
        }
        let all: Vec<_> = ben.alternatives().into_iter().map(|it| it.id).collect();
        ben.delete_alternative(all[2]).unwrap();
        record(&mut ben, track, 5);
        let mut changes = ben.take_outgoing();
        // The real change is packed into it, and begins with the same format and date.
        let newer = changes.iter_mut().rfind(|it| it.label.contains("Settings"));
        let newer = newer.unwrap();
        let mut bytes = newer.to_bytes();
        let inside = bytes.windows(8).rposition(|it| *it == bytes[..8]).unwrap();
        bytes[inside] = 99;
        *newer = Change::from_bytes(&bytes).unwrap();
        anna.receive((1..).zip(changes)).unwrap();
        assert!(anna.alternatives()[3].needs_update);

        let store = Store::open(folder.path().join("files")).unwrap();
        let worker = Worker::start(store, &folder.path().join("incoming"), None);
        let song = anna.folder().unwrap().path();
        for (open, expected) in [(0, &[1, 3, 2][..]), (1, &[1, 5, 2])] {
            worker.look_elsewhere(song.to_owned(), all[open], anna.me());
            let Ok(Done::Elsewhere(Ok(files))) = worker.results.recv() else {
                panic!("it did not look");
            };
            assert!(files.iter().map(|it| &it.0[0]).eq(expected), "{files:?}");
        }
    }

    /// Anna has shared a song, and everything in it plays files that nobody has: 1 in “Slow”, and
    /// 2 in Main.
    fn with_two_alternatives() -> (crate::support::Rig, ChangeId) {
        let mut rig = crate::support::Rig::new("Anna");
        rig.share().unwrap();
        rig.sharing.files.pace.quiet = Duration::from_millis(50);
        let editor = &mut rig.core.editor;
        let track = editor.add_track(TrackKind::Audio, "Voice", None).unwrap();
        let slow = editor.new_alternative("Slow").unwrap();
        record(editor, track, 1);
        editor.open_alternative(ChangeId::MAIN).unwrap();
        record(editor, track, 2);
        rig.until("both are known", |s| {
            let is_sent = s.sharing().unsent == 0 && s.sharing().uploads == Some(0);
            is_sent && s.sharing.files.knows_elsewhere(ChangeId::MAIN)
        });
        (rig, slow)
    }

    #[test]
    fn whoever_goes_to_another_alternative_gets_the_files_of_the_one_before() {
        let (mut rig, slow) = with_two_alternatives();
        let lists = |s: &crate::Session| {
            let files = &s.sharing.files;
            [&files.wanted, &files.elsewhere]
                .map(|list| list.iter().map(|it| it.0[0]).collect::<Vec<_>>())
        };
        assert_eq!(lists(&rig), [vec![2], vec![1]]);
        rig.core.editor.open_alternative(slow).unwrap();
        rig.until("the lists have changed", |s| lists(s) == [vec![1], vec![2]]);
    }

    /// It reads the whole history, which takes too long for the thread of the window.
    #[test]
    fn a_copy_reads_the_other_alternatives_only_if_the_thread_does_not_know_them() {
        let (mut rig, _) = with_two_alternatives();
        assert_eq!(rig.files_on_their_way(), 2);
        rig.sharing.files.all_elsewhere.clear();
        assert_eq!(rig.files_on_their_way(), 1);
        rig.sharing.files.project_changed();
        assert_eq!(rig.files_on_their_way(), 2);
    }

    #[test]
    fn a_song_with_main_alone_asks_for_nothing_else() {
        let mut rig = crate::support::Rig::new("Anna");
        rig.share().unwrap();
        rig.sharing.files.pace.quiet = Duration::ZERO;
        (rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))).unwrap();
        rig.until("it has arrived", |s| {
            assert!(!s.sharing.files.is_looking_elsewhere);
            s.sharing().unsent == 0 && s.sharing.files.pace.is_done()
        });
    }

    #[test]
    fn what_plays_comes_first_and_what_somebody_asks_for_second() {
        let file = |number| FileHash([number; 32]);
        let mut files = Files {
            wanted: vec![file(1)],
            requested: [Some(file(2)), Some(file(3))],
            elsewhere: vec![file(5), file(6)],
            wanted_too: BTreeSet::from([file(7)]),
            ..Files::default()
        };
        let copy = Arc::new(BTreeSet::from([file(4)]));
        files.fetch_for_copy(&copy);
        // Of one that nobody wants any more, such as after Cancel.
        files.fetch_for_copy(&Arc::new(BTreeSet::from([file(9)])));
        let now = Instant::now();
        for number in 0..=7 {
            assert_eq!(files.next_download(&[file(0)], now), Some(file(number)));
            files.here.insert(file(number));
        }
        assert_eq!(files.next_download(&[file(0)], now), None);
    }

    #[test]
    fn hard_links_are_never_queued_for_upload() {
        let folder = TempFolder::new("hard-links");
        let private = folder.path().join("unrelated");
        fs::write(&private, b"private").unwrap();
        let path = folder.path().join(format!("{}.wav", FileHash([4; 32])));
        fs::hard_link(&private, &path).unwrap();
        assert!(files_in(folder.path()).unwrap().files.is_empty());
        fs::remove_file(private).unwrap();
        assert_eq!(files_in(folder.path()).unwrap().files.len(), 1);
    }

    #[test]
    fn a_link_added_while_queued_is_reported_only_once_across_scans() {
        let mut rig = crate::support::Rig::new("Anna");
        let folder = rig.editor().folder().unwrap().files();
        let file = FileHash([5; 32]);
        let name = format!("{file}.wav");
        let path = folder.join(&name);
        fs::write(&path, b"recording").unwrap();
        rig.share().unwrap();
        rig.sharing.files.to_send = files_in(&folder).unwrap().files.into();
        fs::hard_link(&path, rig.folder().join("other")).unwrap();
        rig.tick();
        assert!(rig.sharing.files.sending.is_empty());
        let expected = format!("{name} is linked to another file and was not shared.");
        assert_eq!(rig.notices(), [expected.as_str()]);

        let second = format!("{}.wav", FileHash([6; 32]));
        fs::hard_link(&path, folder.join(&second)).unwrap();
        rig.sharing.files.look_again();
        rig.until("the second scan", |s| {
            !s.sharing.files.is_stale && !s.sharing.files.is_looking
        });
        assert_eq!(
            rig.notices(),
            [
                expected,
                format!("{second} is linked to another file and was not shared.")
            ]
        );
        assert!(rig.sharing.files.to_send.is_empty());
        assert!(rig.sharing.files.sending.is_empty());
        assert_eq!(rig.sharing().uploads, Some(0));
        assert_eq!(rig.sharing().upload_errors, rig.notices());
    }

    #[test]
    fn a_link_refused_during_upload_is_reported_once_per_file() {
        let mut rig = crate::support::Rig::new("Anna");
        rig.share().unwrap();
        // Outside the scanned folder so only the upload can report the link.
        let original = rig.folder().join("original");
        fs::write(&original, b"recording").unwrap();
        let mut expected = Vec::new();
        for hash in [[3; 32], [4; 32]] {
            let name = format!("{}.wav", FileHash(hash));
            let path = rig.folder().join(&name);
            fs::hard_link(&original, &path).unwrap();
            expected.push(format!(
                "{name} is linked to another file and was not shared."
            ));
            for _ in 0..2 {
                let transfer = Transfer::new(rig.editor(), FileHash(hash));
                rig.sharing.files.sending.push(transfer);
                rig.sharing.client.as_ref().unwrap().upload(hash, &path);
                rig.until("upload refusal", |s| s.sharing.files.sending.is_empty());
                assert_eq!(rig.notices(), expected);
                rig.sharing.files.start_again(None);
            }
        }
    }

    #[test]
    fn symbolic_links_are_never_queued_for_upload() {
        let folder = TempFolder::new("links");
        let outside = TempFolder::new("outside");
        let name = format!("{}.wav", FileHash([4; 32]));
        let private = outside.path().join(&name);
        fs::write(&private, b"unrelated").unwrap();
        if !symlink(&private, &folder.path().join(name)) {
            return;
        }
        symlink(outside.path(), &folder.path().join("files"));
        assert!(files_in(folder.path()).unwrap().files.is_empty());
        assert!(files_in(&folder.path().join("files")).is_err());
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
        let lengths: Vec<_> = (files_in(folder.path()).unwrap().files.iter())
            .map(|it| fs::metadata(&it.path).unwrap().len())
            .collect();
        assert_eq!(lengths, [20, 300, 1_000]);
    }

    #[test]
    fn a_failed_scan_is_incomplete_until_a_retry_succeeds() {
        let mut rig = crate::support::Rig::new("Anna");
        rig.share().unwrap();
        let folder = rig.editor().folder().unwrap().files();
        let moved = rig.folder().join("moved");
        fs::rename(&folder, &moved).unwrap();
        rig.tick();
        rig.until("scan returned", |s| !s.sharing.files.is_looking);
        assert_eq!(rig.sharing().uploads, None);
        assert!(rig.notices().iter().any(|n| n.contains("media folder")));
        assert_eq!(rig.sharing().upload_errors, rig.notices());
        fs::rename(&moved, &folder).unwrap();
        rig.sharing.files.looked_at = None;
        rig.until("checked again", |s| s.sharing().uploads == Some(0));
        assert!(rig.sharing().upload_errors.is_empty());
    }

    #[test]
    fn scans_count_local_files_without_a_connection() {
        use crate::SharingStatus::*;
        for status in [Connecting, Offline("away".into()), Refused("no".into())] {
            let mut rig = crate::support::Rig::new("Anna");
            rig.share().unwrap();
            rig.sharing.client = None;
            rig.sharing.state.status = status;
            rig.core.store.put_bytes(b"take", "wav").unwrap();
            rig.tick();
            assert!(rig.sharing.files.is_looking);
            rig.until("scan returned", |s| !s.sharing.files.is_looking);
            assert_eq!(rig.sharing().uploads, Some(1));
            assert!(rig.sharing.files.sending.is_empty());
        }
    }

    #[test]
    fn confirmed_uploads_and_downloads_need_checking_after_retry_and_reopen() {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let mut rig = crate::support::Rig::new("Anna");
        let server = moss_sharing::Server::start(rig.folder().join("relay"), 0).unwrap();
        let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
        rig.profile.set_tls_options(relay.options());
        rig.profile
            .set_server(&relay.address().to_string(), "")
            .unwrap();
        rig.core.store.put_bytes(b"mine", "wav").unwrap();
        rig.share().unwrap();
        rig.until("sent", |s| s.sharing().uploads == Some(0));
        let hash = rig.core.store.put_bytes(b"theirs", "wav").unwrap().0;
        let path = rig.folder().join("download");
        fs::write(&path, b"theirs").unwrap();
        let s: &mut crate::Session = &mut rig;
        s.sharing
            .handle(&mut s.core, Event::FileReady { hash, path });
        s.sharing.handle(
            &mut s.core,
            Event::Refused {
                reason: "retry".into(),
            },
        );
        s.begin_share().unwrap();
        for reopen in [false, true] {
            if reopen {
                rig.open();
            }
            rig.until("first count", |s| s.sharing().uploads.is_some());
            assert_eq!(rig.sharing().uploads, Some(2), "reopen={reopen}");
            rig.until("both confirmed again", |s| s.sharing().uploads == Some(0));
        }
    }

    #[test]
    fn reconnect_checks_old_files_without_restarting_active_transfers() {
        let mut rig = crate::support::Rig::new("Anna");
        let s: &mut crate::Session = &mut rig;
        let old = file_hash(s.core.store.put_bytes(b"sent", "wav").unwrap());
        let active = file_hash(s.core.store.put_bytes(b"sending", "wav").unwrap());
        let files = &mut s.sharing.files;
        files.confirmed(old);
        files.sending.push(Transfer::new(&s.core.editor, active));
        files
            .receiving
            .push(Transfer::new(&s.core.editor, FileHash([8; 32])));
        s.sharing.handle(&mut s.core, Event::Connected);
        let files = &mut s.sharing.files;
        assert_eq!(files.sending[0].file, active);
        assert!(!files.receiving.is_empty());
        assert!(files.is_stale);
        let folder = s.core.editor.folder().unwrap().files();
        files.scanned(&mut s.core, files_in(&folder));
        assert_eq!(files.uploads(), Some(2));
        assert_eq!(files.to_check[0].hash, old);
    }

    #[test]
    fn a_new_upload_is_offered_only_if_it_fits_before_the_current_file() {
        let mut rig = crate::support::Rig::new("Anna");
        rig.share().unwrap();
        let s: &mut crate::Session = &mut rig;
        let client = s.sharing.client.as_ref().unwrap();
        let folder = s.core.editor.folder().unwrap().files();
        let take = file_hash(s.core.store.put_bytes(b"recorded", "wav").unwrap());
        let mut files = Files::default();
        files.scanned(&mut s.core, files_in(&folder));
        files.tick(&mut s.core, Some(client), None);
        files.handle(
            &mut s.core,
            Event::FileProgress {
                hash: take.0,
                done: 3,
                total: 8,
                uploading: true,
            },
        );

        s.core.store.put_bytes(b"equal", "state").unwrap();
        files.scanned(&mut s.core, files_in(&folder));
        files.tick(&mut s.core, Some(client), None);
        assert_eq!(files.jobs().len(), 1);

        let small = file_hash(s.core.store.put_bytes(b"s", "state").unwrap());
        files.scanned(&mut s.core, files_in(&folder));
        files.tick(&mut s.core, Some(client), None);
        let jobs = files.jobs();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[1].name, format!("{small}.state"));
        files.handle(&mut s.core, Event::Uploaded { hash: small.0 });
        files.scanned(&mut s.core, files_in(&folder));
        assert_eq!(files.jobs()[0].fraction, Some(0.375));
        assert_eq!(files.uploads(), Some(2));
    }

    #[test]
    fn a_deferred_upload_still_counts_but_leaves_room_for_a_smaller_one() {
        let mut rig = crate::support::Rig::new("Anna");
        let [take, waiting, small] = [1, 2, 3].map(|n| FileHash([n; 32]));
        let mut files = Files::default();
        for file in [take, waiting] {
            files.sending.push(Transfer::new(&rig.core.editor, file));
        }
        files.handle(
            &mut rig.core,
            Event::FileProgress {
                hash: take.0,
                done: 5,
                total: 10,
                uploading: true,
            },
        );
        files.to_send.push_back(LocalFile {
            hash: small,
            path: PathBuf::new(),
            size: 1,
        });
        assert!(files.next_upload().is_none());
        files.handle(&mut rig.core, Event::UploadDeferred { hash: waiting.0 });
        assert_eq!(files.uploads(), Some(3));
        assert_eq!(files.next_upload().unwrap().hash, small);
    }

    #[test]
    fn a_deferred_download_makes_room_to_ask_for_another_file() {
        let mut rig = crate::support::Rig::new("Anna");
        rig.share().unwrap();
        let s: &mut crate::Session = &mut rig;
        let client = s.sharing.client.as_ref().unwrap();
        let [take, deferred, small] = [1, 2, 3].map(|n| FileHash([n; 32]));
        let mut files = Files {
            open: s.core.editor.alternative(),
            wanted: vec![take, deferred, small],
            ..Files::default()
        };
        let progress = |done, total| Event::FileProgress {
            hash: take.0,
            done,
            total,
            uploading: false,
        };
        files.tick(&mut s.core, Some(client), Some(&[]));
        files.handle(&mut s.core, progress(LONG, 2 * LONG));
        files.tick(&mut s.core, Some(client), Some(&[]));
        assert!(!files.asked.contains_key(&deferred), "soon at its end");
        files.handle(&mut s.core, progress(LONG, 4 * LONG));
        files.tick(&mut s.core, Some(client), Some(&[]));
        assert!(files.asked.contains_key(&deferred));
        assert!(!files.asked.contains_key(&small));
        assert_eq!(files.jobs().len(), 1);
        files.handle(&mut s.core, Event::FileMissing { hash: deferred.0 });
        assert!(files.is_absent(deferred));
        files.handle(&mut s.core, Event::DownloadDeferred { hash: deferred.0 });
        assert!(!files.is_absent(deferred));
        files.tick(&mut s.core, Some(client), Some(&[]));
        assert!(files.asked.contains_key(&small));
        assert_eq!(
            files.progress(take, true, false),
            Some(FileState::Downloading(0.25))
        );
    }

    #[test]
    fn progress_for_a_small_download_keeps_the_recordings_place() {
        let mut rig = crate::support::Rig::new("Anna");
        let mut files = Files::default();
        let take = FileHash([1; 32]);
        let small = FileHash([2; 32]);
        for file in [take, small] {
            files.handle(
                &mut rig.core,
                Event::FileProgress {
                    hash: file.0,
                    done: 25,
                    total: 100,
                    uploading: false,
                },
            );
        }
        assert_eq!(
            files.progress(take, true, false),
            Some(FileState::Downloading(0.25))
        );
        files.handle(
            &mut rig.core,
            Event::FileProgress {
                hash: small.0,
                done: 10,
                total: 100,
                uploading: true,
            },
        );
        files.handle(&mut rig.core, Event::FileMissing { hash: small.0 });
        assert_eq!(files.received().collect::<Vec<_>>(), [(take, 25)]);
        assert!(files.is_absent(small));
        assert_eq!(files.uploads(), Some(1));
    }

    #[test]
    fn a_failed_download_waits_longer_each_time_up_to_five_minutes() {
        let mut rig = crate::support::Rig::new("Ben");
        let [take, other] = [1, 2].map(|n| FileHash([n; 32]));
        let mut files = Files::default();
        for seconds in [20, 40, 80, 160, 300, 300] {
            files.handle(
                &mut rig.core,
                Event::FileProgress {
                    hash: take.0,
                    done: 90,
                    total: 100,
                    uploading: false,
                },
            );
            assert!(!files.has_downloads_to_retry(&[take]));
            let pause = Duration::from_secs(seconds);
            let before = Instant::now() + pause - Duration::from_millis(1);
            files.handle(
                &mut rig.core,
                Event::FileError {
                    hash: take.0,
                    uploading: false,
                    reason: "Input/output error".into(),
                },
            );
            let after = Instant::now() + pause;
            let retry = files.download_retries[&take];
            assert_eq!(retry.delay, pause);
            assert!(files.has_downloads_to_retry(&[take, other]));
            assert!(!files.has_downloads_to_retry(&[other]));
            assert_eq!(files.next_download(&[take, other], before), Some(other));
            assert_eq!(files.next_download(&[take, other], after), Some(take));
            assert_eq!(
                files.next_download(&[take, other], retry.at - Duration::from_millis(1)),
                Some(other)
            );
            assert_eq!(files.next_download(&[take, other], retry.at), Some(take));
        }
    }

    #[test]
    fn a_failed_download_can_start_over_after_try_again_or_a_new_connection() {
        let mut rig = crate::support::Rig::new("Ben");
        rig.share().unwrap();
        let s: &mut crate::Session = &mut rig;
        let take = FileHash([1; 32]);
        let fail = |s: &mut crate::Session| {
            s.sharing.handle(
                &mut s.core,
                Event::FileError {
                    hash: take.0,
                    uploading: false,
                    reason: "Input/output error".into(),
                },
            );
        };
        let resets: [fn(&mut crate::Session); 3] = [
            |s| s.begin_share().unwrap(),
            |s| s.sharing.handle(&mut s.core, Event::Connected),
            |s| s.sharing.files.start_again(None),
        ];
        fail(s);
        for reset in resets {
            fail(s);
            let before = s.sharing.files.download_retries[&take].at - Duration::from_millis(1);
            assert_eq!(s.sharing.files.next_download(&[take], before), None);
            reset(s);
            assert_eq!(s.sharing.files.next_download(&[take], before), Some(take));
            fail(s);
            assert_eq!(
                s.sharing.files.download_retries[&take].delay,
                Duration::from_secs(20)
            );
        }
    }

    #[test]
    fn a_download_that_cannot_be_saved_waits_longer_after_a_read_error() {
        let mut rig = crate::support::Rig::new("Ben");
        let (done, results) = mpsc::channel();
        let (tasks, _todo) = mpsc::channel();
        let mut files = Files {
            worker: Some(Worker { tasks, results }),
            ..Files::default()
        };
        let take = FileHash([1; 32]);
        let path = rig.folder().join("download");
        files.handle(
            &mut rig.core,
            Event::FileError {
                hash: take.0,
                uploading: false,
                reason: "Input/output error".into(),
            },
        );
        files.handle(&mut rig.core, Event::FileReady { hash: take.0, path });
        assert!(
            done.send(Done::Kept(take, Err("Disk is full".into())))
                .is_ok()
        );
        files.collect(&mut rig.core);
        let retry = files.download_retries[&take];
        assert_eq!(retry.delay, Duration::from_secs(40));
        assert_eq!(files.next_download(&[take], retry.at), Some(take));
    }

    #[test]
    fn a_file_that_can_be_read_again_arrives_without_try_again() {
        let mut anna = crate::support::Rig::new("Anna");
        let bytes: &[u8] = b"settings";
        let file = file_hash(anna.core.store.put_bytes(bytes, "state").unwrap());
        anna.share().unwrap();
        anna.until("uploaded", |s| s.sharing().uploads == Some(0));
        let project = anna.sharing.invite.as_ref().unwrap().project;
        let on_server =
            local_server::folder_of(anna.profile.folder(), &project).join(file.to_string());
        fs::remove_file(&on_server).unwrap();
        fs::create_dir(&on_server).unwrap();
        fs::write(on_server.join("obstacle"), b"").unwrap();

        let mut ben = crate::support::Rig::without_project("Ben");
        ben.join(anna.sharing().invite.as_deref().unwrap());
        ben.fetch_file(Some(file));
        ben.until("a download is waiting to retry", |s| {
            s.sharing().downloads_to_retry
        });
        fs::remove_dir_all(&on_server).unwrap();
        fs::write(&on_server, bytes).unwrap();
        ben.sharing
            .files
            .download_retries
            .get_mut(&file)
            .unwrap()
            .at = Instant::now();
        ben.until("download kept", |s| s.sharing.files.here.contains(&file));
        let path = ben.core.store.path(&media_hash(file)).unwrap();
        assert_eq!(fs::read(path).unwrap(), bytes);
        assert!(!ben.sharing.files.download_retries.contains_key(&file));
        assert!(!ben.sharing().downloads_to_retry);
    }

    #[test]
    fn resume_clears_either_receipt_and_the_old_error() {
        let mut rig = crate::support::Rig::new("Anna");
        let file = FileHash([3; 32]);
        for receipt in [Upload::Failed("full".into()), Upload::Confirmed] {
            let mut files = Files::default();
            files.history.insert(file, receipt);
            files.errors.insert(file, "full".into());
            files.handle(
                &mut rig.core,
                Event::FileProgress {
                    hash: file.0,
                    done: 0,
                    total: 100,
                    uploading: true,
                },
            );
            assert_eq!(files.uploads(), Some(1));
            assert!(!files.history.contains_key(&file));
            assert_eq!(files.take_errors(), Some(vec![]));
            assert_eq!(files.jobs()[0].kind, JobKind::Sending);
            assert_eq!(files.received().next(), None);
            let progress = Event::FileProgress {
                hash: [4; 32],
                done: 25,
                total: 100,
                uploading: false,
            };
            files.handle(&mut rig.core, progress);
            assert_eq!(files.received().next(), Some((FileHash([4; 32]), 25)));
        }
    }

    #[test]
    fn a_temporary_read_failure_retries_without_an_edit() {
        let mut rig = crate::support::Rig::new("Anna");
        let file = file_hash(rig.core.store.put_bytes(b"take", "wav").unwrap());
        rig.share().unwrap();
        let s: &mut crate::Session = &mut rig;
        let files = &mut s.sharing.files;
        files.sending.push(Transfer::new(&s.core.editor, file));
        files.handle(
            &mut s.core,
            Event::FileError {
                hash: file.0,
                uploading: true,
                reason: "Check take.wav and try again. Input/output error".into(),
            },
        );
        rig.until("refusal", |s| {
            !s.sharing().upload_errors.is_empty() && s.sharing().uploads == Some(0)
        });
        rig.sharing.files.retries.get_mut(&file).unwrap().at = Instant::now();
        rig.until("sent after retry", |s| {
            s.sharing().uploads == Some(0) && s.sharing().upload_errors.is_empty()
        });
        assert!(rig.sharing.files.retries.is_empty());
        assert!(matches!(
            rig.sharing.files.history[&file],
            Upload::Confirmed
        ));
    }

    #[test]
    fn a_full_server_retries_with_longer_pauses_until_try_again() {
        let mut rig = crate::support::Rig::new("Anna");
        let s: &mut crate::Session = &mut rig;
        let file = FileHash([5; 32]);
        let files = &mut s.sharing.files;
        let reason = "The sharing server is full. Ask its owner to make room.";
        for seconds in [2, 4, 8, 16, 32, 60, 60] {
            files.rejected(&mut s.core, file, reason.into());
            let retry = &files.retries[&file];
            assert_eq!(retry.delay, Duration::from_secs(seconds));
            let at = retry.at;
            files.retry_due(at - Duration::from_millis(1));
            assert!(!files.is_stale);
            files.retry_due(at);
            assert!(std::mem::take(&mut files.is_stale));
            files.retry_due(at);
            assert!(!files.is_stale);
        }
        files.rejected(&mut s.core, file, reason.into());
        files.retry_uploads();
        assert!(files.is_stale);
        assert!(!files.checked.contains(&file));
        assert!(files.retries.is_empty());
    }

    #[test]
    fn unsafe_damaged_or_oversize_files_wait_for_try_again_even_across_reconnects() {
        let mut rig = crate::support::Rig::new("Anna");
        let file = file_hash(rig.core.store.put_bytes(b"repaired", "wav").unwrap());
        let folder = rig.editor().folder().unwrap().files();
        for reason in [
            "take.wav is linked to another file and was not shared.",
            "Check take.wav and try again. Upload checksum failed. Check the source and upload again.",
            "Check take.wav and try again. Check the transfer offset and file size (64 GiB maximum).",
        ] {
            let mut files = Files::default();
            files.rejected(&mut rig.core, file, reason.into());
            files.retry_due(Instant::now() + Duration::from_secs(600));
            files.connected();
            files.scanned(&mut rig.core, files_in(&folder));
            assert!(files.to_send.is_empty() && files.to_check.is_empty());
            assert!(files.errors[&file].contains(reason));
            files.retry_uploads();
            files.scanned(&mut rig.core, files_in(&folder));
            assert_eq!(files.uploads(), Some(1));
        }
    }

    #[test]
    fn a_refused_upload_leaves_the_queue_even_after_a_rescan() {
        let mut rig = crate::support::Rig::new("Anna");
        let file = FileHash([42; 32]);
        let path = rig
            .editor()
            .folder()
            .unwrap()
            .files()
            .join(format!("{file}.wav"));
        fs::write(path, b"wrong digest").unwrap();
        rig.share().unwrap();
        rig.until("sending", |s| !s.sharing.files.sending.is_empty());
        rig.until("refused", |s| s.sharing.files.sending.is_empty());
        rig.sharing.files.look_again();
        rig.until("scan returned", |s| {
            !s.sharing.files.is_looking && !s.sharing.files.is_stale
        });
        assert_eq!(rig.sharing().uploads, Some(0));
        assert!(
            rig.notices()
                .iter()
                .any(|n| n.contains("checksum") && n.contains(&file.to_string()))
        );
    }
}
