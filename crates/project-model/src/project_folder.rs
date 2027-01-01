//! Load and save a project folder and keep its local settings separate.
//!
//! ```text
//! Song.moss/
//!   changes.log   every change ever made, only ever appended to
//!   files/        recordings, renders and plug-in settings, named by content
//!   local         what concerns only this copy: who works here, the window
//!   local-extra   input channels and window options added after 0.2.1
//!   freeze/       the sound of frozen tracks, also only for this copy, with a folder for each
//!                 alternative besides Main
//!   lock          held while the project is open
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::alternatives::Alternatives;
use crate::project_file;
use crate::{Change, ChangeError, ChangeId, Document, EditError, PersonId, Project, TrackId};

pub(crate) const LOG: &str = "changes.log";
const FILES: &str = "files";
const LOCAL: &str = "local";
const EXTRA: &str = "local-extra";
const LOCK: &str = "lock";

const LOG_HEADER: &[u8; 8] = b"MOSSLOG\x01";
const EXTRA_HEADER: &[u8; 8] = b"MOSSEXT\x01";
const LOCAL_HEADER: &[u8; 8] = b"MOSSLOC\x01";

/// Length and checksum.
const RECORD_HEADER: usize = 8;
/// So many changes that arrive at once belong together. One damaged place costs the whole group.
const CHANGES_IN_A_GROUP: usize = 64;

/// An open project folder. Nobody else can open it until this is dropped.
pub struct ProjectFolder {
    path: PathBuf,
    created: Option<project_file::FileId>,
    log: File,
    log_file_id: project_file::FileId,
    log_length: u64,
    /// Records that belong together, until all of them are there. See [`Self::hold`].
    held: Option<Vec<Vec<u8>>>,
    /// What the song shows already, but the disk has refused. It goes in front of the next
    /// record.
    waiting: Vec<Vec<u8>>,
    disk: Arc<Mutex<Disk>>,
    session: Option<u64>,
    local: Local,
    lock: Arc<FolderLock>,
}

/// Nobody else can lock the file before this is dropped. The system releases it even if Moss
/// crashes.
pub struct FolderLock(pub File);

impl Drop for FolderLock {
    fn drop(&mut self) {
        // To close the file is not enough: a program that is just being started has copies of
        // all open files, and with them the lock, until it runs. For a project on Windows, this
        // does nothing.
        let _ = self.0.unlock();
    }
}

/// Asks the disk for the log, also beside the thread that writes it.
struct Disk {
    /// A handle of its own. It stays with the file when the folder gets another name, and
    /// Linux tells each handle of an error only once.
    log: File,
    /// How much of the log the disk has confirmed.
    confirmed: u64,
    /// How much it was asked for. If that is more, a flush may have failed. Then the system can
    /// have thrown away what it had not written, and the next flush says nothing about that.
    asked: u64,
    /// What it has not confirmed cannot be read either, so nobody can write it again. Or another
    /// file has the name of the log now, so nobody finds this one again.
    has_lost: bool,
    /// Where the log was when the folder was opened.
    path: PathBuf,
    /// Of a new project: the folder and, except on macOS, the one around it, until their names
    /// are on the disk.
    folders: Vec<File>,
}

impl Disk {
    fn open(path: &Path, log: &File) -> io::Result<(Arc<Mutex<Self>>, project_file::FileId)> {
        let path = path.join(LOG);
        let own = project_file::existing(&path, project_file::options().read(true).write(true))?;
        let id = project_file::id_of(log)?;
        if project_file::id_of(&own)? != id {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        let disk = Arc::new(Mutex::new(Self {
            log: own,
            confirmed: 0,
            asked: 0,
            has_lost: false,
            path,
            folders: Vec::new(),
        }));
        Ok((disk, id))
    }

    /// Waits until the log is on the disk up to here, or as far as a failed flush has tried.
    fn flush(&mut self, until: u64) -> io::Result<()> {
        let until = until.max(self.asked);
        if self.asked > self.confirmed {
            self.write_again(until)?;
        }
        self.asked = until;
        for folder in &self.folders {
            project_file::if_possible(project_file::sync_names(folder))?;
        }
        project_file::sync_log(&self.log)?;
        self.folders.clear();
        self.confirmed = until;
        Ok(())
    }

    /// Writes what the disk has not confirmed once more, at the same place.
    fn write_again(&mut self, until: u64) -> io::Result<()> {
        self.has_lost = true;
        let mut end = vec![0; until.saturating_sub(self.confirmed) as usize];
        self.log.seek(SeekFrom::Start(self.confirmed))?;
        self.log.read_exact(&mut end)?;
        let mut rest = end.strip_prefix(LOG_HEADER).unwrap_or(&end);
        while let Some(record) = read_record(rest) {
            rest = &rest[RECORD_HEADER + record.len()..];
        }
        if !rest.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.has_lost = false;
        self.log.seek(SeekFrom::Start(self.confirmed))?;
        self.log.write_all(&end)
    }
}

/// Waits for the disk on any thread. See [`ProjectFolder::flush_later`].
pub struct Flush {
    disk: Arc<Mutex<Disk>>,
    until: u64,
}

impl Flush {
    pub fn run(self) -> io::Result<()> {
        let mut disk = lock_disk(&self.disk);
        disk.has_lost = is_replaced(&disk.log, &disk.path);
        if disk.has_lost {
            return Err(io::ErrorKind::InvalidData.into());
        }
        disk.flush(self.until)
    }
}

/// The log at one moment. It is still the same as long as nothing was written.
pub(crate) struct LogState {
    /// Whose log it is: Save As goes on in another one, which can be as long. This keeps no file
    /// open.
    disk: Weak<Mutex<Disk>>,
    length: u64,
}

impl PartialEq for LogState {
    fn eq(&self, other: &Self) -> bool {
        self.disk.ptr_eq(&other.disk) && self.length == other.length
    }
}

/// Reads the log on any thread. See [`ProjectFolder::read_later`].
pub(crate) struct ReadLater {
    disk: Arc<Mutex<Disk>>,
    written: u64,
    waiting: Vec<u8>,
}

impl ReadLater {
    pub fn read(self) -> io::Result<Vec<Logged>> {
        let mut bytes = vec![0; self.written as usize];
        {
            let mut disk = lock_disk(&self.disk);
            disk.log.seek(SeekFrom::Start(0))?;
            disk.log.read_exact(&mut bytes)?;
        }
        // The project can have been closed meanwhile, and Windows moves no folder with an open file.
        drop(self.disk);
        bytes.extend(&self.waiting);
        read_whole_log(&bytes)
    }
}

/// One channel of the input device, or two that lie next to each other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputChannels {
    /// Counts from 0.
    pub first: u16,
    pub stereo: bool,
}

impl InputChannels {
    /// 1 or 2.
    pub fn count(self) -> u16 {
        1 + u16::from(self.stereo)
    }

    /// How many tracks a device with so many channels can serve side by side, from this
    /// input on.
    pub fn room(self, channels: u16) -> u16 {
        channels.saturating_sub(self.first) / self.count()
    }

    /// Everything that a device with so many channels offers: first each channel by
    /// itself, then the pairs.
    pub fn choices(channels: u16) -> (Vec<Self>, Vec<Self>) {
        let choice = |stereo| move |first| Self { first, stereo };
        let pairs = (0..channels / 2).map(|pair| 2 * pair).map(choice(true));
        ((0..channels).map(choice(false)).collect(), pairs.collect())
    }
}

impl fmt::Display for InputChannels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let number = u32::from(self.first) + 1;
        match self.stereo {
            false => write!(f, "Input {number}"),
            true => write!(f, "Input {number}–{}", number + 1),
        }
    }
}

/// What is not shared with others.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Local {
    /// Who works in this copy of the project.
    pub person: PersonId,
    /// How often it has been opened.
    pub sessions: u64,
    /// Window settings, in a format of the app.
    pub window: Vec<u8>,
    /// Options that 0.2.1 would drop when it saves a window.
    #[serde(skip)]
    pub window_extra: Vec<u8>,
    /// How to reach the shared project, if it is one.
    pub invite: Option<String>,
    /// What the audio tracks record from. The others have other devices.
    #[serde(skip)]
    pub inputs: BTreeMap<TrackId, InputChannels>,
}

/// The part of [`Local`] that a copy of the project gets, too.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Settings {
    window: Vec<u8>,
    window_extra: Vec<u8>,
    pub inputs: BTreeMap<TrackId, InputChannels>,
}

impl Local {
    fn new(person: PersonId) -> Self {
        Self {
            person,
            sessions: 0,
            window: Vec::new(),
            window_extra: Vec::new(),
            invite: None,
            inputs: BTreeMap::new(),
        }
    }

    pub(crate) fn settings(&self) -> Settings {
        Settings {
            window: self.window.clone(),
            window_extra: self.window_extra.clone(),
            inputs: self.inputs.clone(),
        }
    }

    pub(crate) fn set_settings(&mut self, settings: Settings) {
        self.window = settings.window;
        self.window_extra = settings.window_extra;
        self.inputs = settings.inputs;
    }
}

#[derive(Debug)]
pub enum FolderError {
    AlreadyExists(PathBuf),
    NotAProject(PathBuf),
    /// Only of a folder that is read without repairing it.
    Damaged(PathBuf),
    /// By another copy of Moss, or by another window.
    InUse(PathBuf),
    TooNew,
    Cancelled,
    Io(PathBuf, io::Error),
}

impl fmt::Display for FolderError {
    /// Only an error of the system names the whole path. For the others, whoever reads it knows
    /// which folder it is.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = |path: &Path| {
            let name = path.file_name().unwrap_or(path.as_os_str());
            let name = name.to_string_lossy();
            name.strip_suffix(".moss").unwrap_or(&name).to_owned()
        };
        match self {
            Self::AlreadyExists(path) => {
                write!(f, "“{}” exists already; choose another name", name(path))
            }
            Self::NotAProject(path) => write!(f, "“{}” is not a Moss project", name(path)),
            Self::Damaged(path) => write!(f, "“{}” is damaged", name(path)),
            Self::InUse(path) => write!(
                f,
                "“{}” is open in another copy of Moss; close it there first",
                name(path)
            ),
            Self::TooNew => ChangeError::TooNew.fmt(f),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Io(path, error) => write!(f, "cannot use {}: {error}", path.display()),
        }
    }
}

impl std::error::Error for FolderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(_, error) => Some(error),
            _ => None,
        }
    }
}

impl FolderError {
    pub(crate) fn from_edit(error: EditError) -> Self {
        match error {
            EditError::Disk(error) => Self::Io(PathBuf::from(LOG), error),
            other => Self::Io(PathBuf::from(LOG), io::Error::other(other)),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Records of this kind cannot be written, as if the disk had room only for a shorter one.
    pub(crate) static REFUSED: std::cell::Cell<Option<u8>> = const { std::cell::Cell::new(None) };
    /// A backup puts a different log in place at the same time as the write fails.
    #[cfg(unix)]
    pub(crate) static REPLACE_LOG_ON_REFUSAL: std::cell::Cell<Option<(PathBuf, PathBuf)>> =
        const { std::cell::Cell::new(None) };
    pub(crate) static REFUSED_LOCAL_READ: std::cell::Cell<Option<io::ErrorKind>> =
        const { std::cell::Cell::new(None) };
}

/// One record of the log.
#[derive(Debug, PartialEq)]
pub(crate) enum Logged {
    Change(Change),
    /// The server has given a change this number.
    Number(ChangeId, u64),
    /// Local bookkeeping. Older versions skip these records.
    Here(u64),
    /// In this alternative, everything through this change has been looked at.
    Told(ChangeId, ChangeId),
    /// In this alternative, the first of each two is expected to be taken back by its author,
    /// because of the second one. If it stays, it still has to be looked at.
    Going(ChangeId, Vec<(ChangeId, ChangeId)>),
    /// The project has left its server. The numbers so far mean nothing any more.
    Left,
    /// This alternative was open from here on. Versions up to 0.2.11 skip this, too, and work
    /// on in Main.
    Open(ChangeId),
    Undo(UndoRecord),
}

/// Local Undo records. Older versions skip them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum UndoRecord {
    Skip(ChangeId, ChangeId),
    /// A fork made here keeps the Undo state of its parent at that point.
    Fork(ChangeId),
}

impl UndoRecord {
    fn bytes(self) -> io::Result<Vec<u8>> {
        match self {
            Self::Skip(alternative, step) => {
                record(9, &[alternative.to_bytes(), step.to_bytes()].concat())
            }
            Self::Fork(alternative) => record(9, &alternative.to_bytes()),
        }
    }
}

/// A project as it is in its folder, which nobody has to open.
pub struct Glance {
    pub project: Project,
    /// Not there if it cannot be read.
    pub local: Option<Local>,
    /// The end cannot be read. The project is what comes before it, as when it is opened.
    pub is_damaged: bool,
}

impl Glance {
    fn of(contents: Contents) -> Self {
        Self {
            project: Project::of(&contents.document()),
            local: contents.local,
            is_damaged: contents.is_damaged,
        }
    }
}

/// The alternative that was open last.
pub(crate) fn last_open(log: &[Logged]) -> ChangeId {
    let mut log = log.iter().rev();
    let last = log.find_map(|logged| match logged {
        Logged::Open(id) => Some(*id),
        _ => None,
    });
    last.unwrap_or(ChangeId::MAIN)
}

/// What can be read in a project folder.
pub(crate) struct Contents {
    /// Of all alternatives.
    pub changes: Vec<Change>,
    open: ChangeId,
    pub local: Option<Local>,
    pub is_damaged: bool,
}

impl Contents {
    /// The song as it opens: the alternative that was open last, or Main if that is not possible.
    pub fn document(&self) -> Document {
        let song = |id| Alternatives::song(id, self.changes.iter());
        let song = song(self.open).or_else(|_| song(ChangeId::MAIN));
        song.expect("Main is always there")
    }
}

pub(crate) struct Opened {
    pub log: Vec<Logged>,
    /// What was wrong and what was done about it.
    pub repaired: Option<String>,
}

impl ProjectFolder {
    pub(crate) fn create(path: &Path, person: PersonId) -> Result<Self, FolderError> {
        fs::create_dir(path).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => FolderError::AlreadyExists(path.to_owned()),
            _ => FolderError::Io(path.to_owned(), error),
        })?;
        let created = project_file::id_at(path).ok();
        let initialized = Self::initialize(path, person, created);
        if initialized.is_err()
            && created.is_some_and(|id| project_file::id_at(path).is_ok_and(|now| now == id))
        {
            fs::remove_dir_all(path).ok();
        }
        initialized
    }

    fn initialize(
        path: &Path,
        person: PersonId,
        created: Option<project_file::FileId>,
    ) -> Result<Self, FolderError> {
        let error = |error| FolderError::Io(path.to_owned(), error);
        let lock = lock(path)?;
        fs::create_dir(path.join(FILES)).map_err(error)?;
        let log = project_file::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path.join(LOG))
            .map_err(error)?;
        let (disk, log_file_id) = Disk::open(path, &log).map_err(error)?;
        // Not on Windows, see `project_file::sync_folder`.
        if cfg!(unix) {
            // macOS could ask the person whether Moss may look into Documents, only for that.
            let around = (!cfg!(target_os = "macos")).then(|| path.join(".."));
            // Without the right to read that, nobody can sync it.
            let folders = [Some(path.to_owned()), around].into_iter().flatten();
            lock_disk(&disk).folders = folders.filter_map(|it| File::open(it).ok()).collect();
        }
        let mut folder = Self {
            path: path.to_owned(),
            created,
            log,
            log_file_id,
            disk,
            session: None,
            log_length: LOG_HEADER.len() as u64,
            held: None,
            waiting: Vec::new(),
            local: Local::new(person),
            lock: Arc::new(lock),
        };
        folder
            .update_local(|local| local.sessions = 1)
            .map_err(error)?;
        // Publish a readable log only after the rest of setup has succeeded.
        folder.log.write_all(LOG_HEADER).map_err(error)?;
        Ok(folder)
    }

    /// `person` is used if the folder does not say who works here.
    pub(crate) fn open(path: &Path, person: PersonId) -> Result<(Self, Opened), FolderError> {
        let error = |error: io::Error| FolderError::Io(path.to_owned(), error);
        let log_path = path.join(LOG);
        if !log_path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(FolderError::NotAProject(path.to_owned()));
        }
        let lock = lock(path)?;
        let mut options = project_file::options();
        options.read(true).write(true);
        let mut log = project_file::existing(&log_path, &options).map_err(error)?;
        let mut bytes = Vec::new();
        log.read_to_end(&mut bytes).map_err(error)?;
        if !bytes.starts_with(LOG_HEADER) {
            return Err(FolderError::NotAProject(path.to_owned()));
        }

        let ReadLog {
            records,
            length,
            is_damaged,
        } = read_log(&bytes)?;
        let local_path = path.join(LOCAL);
        let mut local = read_local(&local_path)
            .map_err(|error| FolderError::Io(local_path, error))?
            .unwrap_or_else(|| Local::new(person));
        let mut repaired = None;
        if is_damaged {
            // The end is worth keeping: after a damaged block there may be more.
            let kept = unused_name(path);
            project_file::write(&kept, &bytes[length..]).map_err(error)?;
            // Before the log loses it. A kind of disk that cannot confirm this must not keep the
            // song shut. But a full or broken one does, because only the log is sure to have it.
            let synced = project_file::existing(&kept, &options)
                .and_then(|kept| project_file::sync_log(&kept))
                .and_then(|()| project_file::if_possible(project_file::sync_folder(path)));
            if let Err(refused) = synced {
                fs::remove_file(&kept).ok();
                return Err(error(refused));
            }
            repaired = Some(format!(
                "The end of the project was damaged, {} bytes. The latest changes may be missing, \
                 so check the song. Moss opened what comes before the damage and put the rest into \
                 {}",
                bytes.len() - length,
                kept.display()
            ));
        }
        if length < bytes.len() {
            log.set_len(length as u64).map_err(error)?;
        }
        log.seek(SeekFrom::Start(length as u64)).map_err(error)?;
        project_file::directory(&path.join(FILES)).map_err(error)?;

        if !read_extra(path, &mut local) && !local.inputs.is_empty() {
            // Earlier builds appended these to local. Move them before rewriting it.
            local.write_extra(path).map_err(error)?;
        }
        let (disk, log_file_id) = Disk::open(path, &log).map_err(error)?;
        let mut folder = Self {
            path: path.to_owned(),
            created: None,
            disk,
            log,
            log_file_id,
            session: None,
            log_length: length as u64,
            held: None,
            waiting: Vec::new(),
            local,
            lock: Arc::new(lock),
        };
        folder
            .update_local(|local| local.sessions += 1)
            .map_err(error)?;
        let opened = Opened {
            log: records,
            repaired,
        };
        Ok((folder, opened))
    }

    /// Everything in the log that can be read, and whether that is all of it.
    fn records(path: &Path) -> Result<(Vec<Logged>, bool), FolderError> {
        let log_path = path.join(LOG);
        if !log_path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(FolderError::NotAProject(path.to_owned()));
        }
        let bytes = project_file::read(&log_path);
        let bytes = bytes.map_err(|error| FolderError::Io(path.to_owned(), error))?;
        if !bytes.starts_with(LOG_HEADER) {
            return Err(FolderError::NotAProject(path.to_owned()));
        }
        let log = read_log(&bytes)?;
        Ok((log.records, !log.is_damaged))
    }

    pub(crate) fn read(path: &Path) -> Result<Contents, FolderError> {
        let (records, is_whole) = Self::records(path)?;
        let mut local = read_local(&path.join(LOCAL)).ok().flatten();
        if let Some(local) = &mut local {
            read_extra(path, local);
        }
        let open = last_open(&records);
        let changes = records.into_iter().filter_map(|record| match record {
            Logged::Change(change) => Some(change),
            _ => None,
        });
        Ok(Contents {
            changes: changes.collect(),
            open,
            local,
            is_damaged: !is_whole,
        })
    }

    /// Whether a server has confirmed every change, without opening the project. `None` if it
    /// was never on one. Fails if the part of the log that would say so cannot be read.
    pub fn is_confirmed(path: &Path) -> Result<Option<bool>, FolderError> {
        let (records, is_whole) = Self::records(path)?;
        let (mut changes, mut confirmed) = (BTreeSet::new(), BTreeSet::new());
        let mut was_shared = false;
        for record in records {
            match record {
                Logged::Change(change) => drop(changes.insert(change.id)),
                Logged::Number(id, _) => {
                    was_shared = true;
                    confirmed.insert(id);
                }
                // The next server has none of them yet.
                Logged::Left => confirmed.clear(),
                _ => {}
            }
        }
        if was_shared && !changes.is_subset(&confirmed) {
            return Ok(Some(false));
        }
        match is_whole {
            true => Ok(was_shared.then_some(true)),
            false => Err(FolderError::Damaged(path.to_owned())),
        }
    }

    /// Fails if this folder is no project, or only a link to one. Writes nothing.
    pub fn check(path: &Path) -> Result<(), FolderError> {
        let error = |error| FolderError::Io(path.to_owned(), error);
        let log = path.join(LOG);
        let is_real = |it: &Path, is: fn(&fs::Metadata) -> bool| {
            it.symlink_metadata().is_ok_and(|meta| is(&meta))
        };
        if !is_real(path, fs::Metadata::is_dir) || !is_real(&log, fs::Metadata::is_file) {
            return Err(FolderError::NotAProject(path.to_owned()));
        }
        let mut header = Vec::new();
        let log = project_file::open(&log).map_err(error)?;
        let length = LOG_HEADER.len() as u64;
        log.take(length).read_to_end(&mut header).map_err(error)?;
        match header == LOG_HEADER {
            true => Ok(()),
            false => Err(FolderError::NotAProject(path.to_owned())),
        }
    }

    /// The project in this folder, even while somebody has it open. Nothing is written there,
    /// not even to repair it.
    pub fn glance(path: &Path) -> Result<Glance, FolderError> {
        Self::read(path).map(Glance::of)
    }

    /// The same for Main, whatever was open last. The others can only have joined that one.
    pub fn glance_at_main(path: &Path) -> Result<Glance, FolderError> {
        let mut contents = Self::read(path)?;
        contents.open = ChangeId::MAIN;
        Ok(Glance::of(contents))
    }

    /// Nobody can open the project before this is dropped. Fails if somebody has it open.
    pub fn keep_closed(path: &Path) -> Result<FolderLock, FolderError> {
        lock(path)
    }

    /// Deletes a project that nobody has open.
    pub(crate) fn remove(path: &Path) {
        if let Ok(_lock) = lock(path) {
            remove_folder(path);
        }
    }

    pub(crate) fn rollback_creation(&self) -> impl FnOnce() + use<> {
        let path = self.path.clone();
        let created = self.created;
        let log = self.log_file_id;
        let lock = self.lock.clone();
        move || {
            let same_folder = || {
                created.is_some_and(|id| project_file::id_at(&path).is_ok_and(|now| now == id))
            };
            let lock_path = path.join(LOCK);
            if !same_folder()
                || !project_file::id_of(&lock.0)
                    .is_ok_and(|id| project_file::id_at(&lock_path).is_ok_and(|now| now == id))
            {
                return;
            }
            let log_path = path.join(LOG);
            let removed = match Self::log_file_id_at(&path) {
                Ok(id) if id == log => fs::remove_file(&log_path),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                _ => return,
            };
            if removed.is_err_and(|error| error.kind() != io::ErrorKind::NotFound) {
                return;
            }
            // The log is gone, so no other Moss can open this project. Windows needs the lock
            // closed before removing the folder.
            drop(lock);
            if same_folder()
                && log_path
                    .symlink_metadata()
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
            {
                fs::remove_dir_all(&path).ok();
            }
        }
    }

    /// A new folder with the same files, these changes, and no invitation. Confirm the copy before
    /// opening its resources. For a first save, the caller confirms the log with the temporary media.
    pub(crate) fn copy_from<'a, T, E: From<FolderError>>(
        source: Option<(&Path, &Local)>,
        path: &Path,
        person: PersonId,
        (changes, undo_log): (impl Iterator<Item = &'a Change>, &[(usize, UndoRecord)]),
        open: ChangeId,
        has_extra: bool,
        prepare: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<(Self, T, project_file::FileId), E> {
        let error = |error| FolderError::Io(path.to_owned(), error);
        let mut copy = Self::create(path, source.map_or(person, |(_, local)| local.person))?;
        let rollback = copy.rollback_creation();
        let files = copy.files();
        let copied = (|| {
            let files_id = project_file::id_at(&files).map_err(error)?;
            if let Some((from, original)) = source {
                copy_files(from, &files).map_err(error)?;
                copy.update_local(|local| local.set_settings(original.settings()))
                    .map_err(error)?;
            }
            let mut copy = copy.with_changes(changes, open, undo_log)?;
            if source.is_some() || (has_extra && open != ChangeId::MAIN) {
                copy.flush().map_err(error)?;
            }
            let extra = prepare(&mut copy)?;
            if has_extra {
                // The log must already name the alternative for which these files are kept.
                project_file::if_possible(project_file::sync_folder(path)).map_err(error)?;
                if source.is_none() && open == ChangeId::MAIN {
                    copy.flush().map_err(error)?;
                }
            }
            Ok((copy, extra, files_id))
        })();
        if copied.is_err() {
            rollback();
        }
        copied
    }

    pub(crate) fn check_copy(&self) -> io::Result<()> {
        if Self::log_file_id_at(&self.path)? != self.log_file_id {
            return Err(io::Error::other(
                "The project changed while Moss was copying it. Choose Save As again.",
            ));
        }
        Ok(())
    }

    pub(crate) fn check_copy_files(&self, id: project_file::FileId) -> io::Result<()> {
        if project_file::id_at(&self.files())? != id {
            return Err(io::Error::other(
                "The project changed while Moss was copying it. Choose Save As again.",
            ));
        }
        Ok(())
    }

    fn with_changes<'a>(
        mut self,
        mut changes: impl Iterator<Item = &'a Change>,
        open: ChangeId,
        undo_log: &[(usize, UndoRecord)],
    ) -> Result<Self, FolderError> {
        let mut at = 0;
        let written = undo_log
            .iter()
            .try_for_each(|&(after, undo)| {
                let mut before = changes.by_ref().take(after - at);
                before.try_for_each(|change| self.append(change, false))?;
                at = after;
                self.append_undo(undo)
            })
            .and_then(|()| changes.try_for_each(|change| self.append(change, false)))
            .and_then(|()| match open {
                ChangeId::MAIN => Ok(()),
                _ => self.append_open(open),
            });
        match written {
            Ok(()) => Ok(self),
            Err(error) => Err(FolderError::Io(self.path.clone(), error)),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The file we opened, even if the path now leads somewhere else.
    pub fn log_file_id(&self) -> project_file::FileId {
        self.log_file_id
    }

    pub fn log_file_id_at(path: &Path) -> io::Result<project_file::FileId> {
        let log = path.join(LOG);
        project_file::check_file(&log)?;
        project_file::id_at(&log)
    }

    /// A worker can take over this lock if it needs the folder after the session closes.
    pub fn open_lock(&self) -> Weak<FolderLock> {
        Arc::downgrade(&self.lock)
    }

    /// Uses the current session's lock only if it belongs to this folder.
    pub fn reuse_lock(path: &Path, open: Weak<FolderLock>) -> Option<Arc<FolderLock>> {
        let at = path.join(LOCK);
        project_file::check_file(&at).ok()?;
        let id = project_file::id_at(&at).ok()?;
        let lock = open.upgrade()?;
        (project_file::id_of(&lock.0).ok()? == id).then_some(lock)
    }

    /// The opened log keeps its inode and birth time across a rename or
    /// remount. The device number can change when the disk comes back.
    pub fn local_id(&self) -> io::Result<String> {
        local_id(&self.log.metadata()?, project_file::id_of(&self.log)?)
    }

    /// The same of a project that nobody has to open, to tell it from another one that takes
    /// its place.
    pub fn local_id_at(path: &Path) -> io::Result<String> {
        let log = path.join(LOG);
        local_id(&log.symlink_metadata()?, project_file::id_at(&log)?)
    }

    /// Where recordings, renders and plug-in settings belong. `moss-media-files` looks
    /// after it.
    pub fn files(&self) -> PathBuf {
        self.path.join(FILES)
    }

    pub fn local(&self) -> &Local {
        &self.local
    }

    /// Changes what is not shared, and writes it.
    pub fn update_local(&mut self, change: impl FnOnce(&mut Local)) -> io::Result<()> {
        let mut local = self.local.clone();
        change(&mut local);
        // 0.2.1 rewrites local on every open, dropping everything after the invite.
        let extra =
            local.inputs != self.local.inputs || local.window_extra != self.local.window_extra;
        if extra {
            local.write_extra(&self.path)?;
        }
        if let Err(error) = write_local(&self.path, LOCAL, LOCAL_HEADER, &local) {
            // Reopening must not restore inputs from a failed change.
            if extra {
                self.local.write_extra(&self.path)?;
            }
            return Err(error);
        }
        self.local = local;
        Ok(())
    }

    /// Windows writes into a folder that is marked as read-only. It marks one that has an icon
    /// of its own.
    pub(crate) fn is_read_only(&self) -> bool {
        let is_marked =
            |meta: io::Result<fs::Metadata>| meta.is_ok_and(|m| m.permissions().readonly());
        is_marked(self.log.metadata()) || cfg!(unix) && is_marked(self.path.metadata())
    }

    pub(crate) fn append(&mut self, change: &Change, local: bool) -> io::Result<()> {
        if local {
            self.append_session(change)?;
        }
        self.append_record(0, &change.to_bytes())
    }

    /// The same for an edit of one's own. The next start takes it as a sign that all before it
    /// has been looked at. If that is not so, `told` says how far, as in [`Self::told`], and the
    /// disk takes both or none.
    pub(crate) fn append_with_note(
        &mut self,
        change: &Change,
        told: Option<(ChangeId, ChangeId)>,
    ) -> io::Result<()> {
        let Some((alternative, through)) = told else {
            return self.append(change, true);
        };
        self.append_session(change)?;
        let note = told_record(alternative, through)?;
        self.append_records(vec![record(0, &change.to_bytes())?, note])
    }

    /// Otherwise an immediate acknowledgement looks just like a change received from another
    /// computer of the same person.
    fn append_session(&mut self, change: &Change) -> io::Result<()> {
        let session = change.id.session;
        if self.session != Some(session) {
            self.append_record(2, &session.to_le_bytes())?;
            self.session = Some(session);
        }
        Ok(())
    }

    /// What has come from the server at once: the number of each change, and the change itself if
    /// it is new here. The log says only by the number right behind it that it was not made here.
    /// The disk takes all of them or none.
    pub(crate) fn append_received<'a>(
        &mut self,
        changes: impl Iterator<Item = (u64, &'a Change, bool)>,
    ) -> io::Result<()> {
        let mut records = Vec::new();
        let mut changes = changes.peekable();
        while changes.peek().is_some() {
            let mut group = Vec::new();
            for (number, change, is_new) in changes.by_ref().take(CHANGES_IN_A_GROUP) {
                if is_new {
                    group.push(record(0, &change.to_bytes())?);
                }
                group.push(record(1, &numbered(change.id, number))?);
            }
            records.extend(together(group)?);
        }
        self.write(&records)
    }

    /// Everything from here to [`Self::release`] belongs together.
    pub(crate) fn hold(&mut self) {
        self.held = Some(Vec::new());
    }

    /// Writes it. If the disk refuses that, it goes in front of the next record. If there is
    /// none, the next start works it out again.
    pub(crate) fn release(&mut self) -> io::Result<()> {
        let records = together(self.held.take().unwrap_or_default())?;
        let Err(error) = self.write(&records) else {
            return Ok(());
        };
        self.waiting.extend(records);
        match self.is_written() {
            true => Ok(()),
            false => Err(error),
        }
    }

    /// What a copy has settled, all of it or nothing. What the disk refuses does not wait here,
    /// because the song does not show it either.
    pub(crate) fn append_settled(&mut self, records: &[Logged]) -> io::Result<()> {
        let before = self.session;
        self.hold();
        let result = records.iter().try_for_each(|record| match record {
            // Also says whose session it is. What takes an edit back has one of its own.
            Logged::Change(change) => self.append(change, true),
            Logged::Told(alternative, through) => self.told(*alternative, *through),
            Logged::Going(alternative, going) => self.going(*alternative, going),
            other => unreachable!("settling does not write {other:?}"),
        });
        let held = self.held.take().unwrap_or_default();
        let written = result.and_then(|()| self.write(&together(held)?));
        if written.is_err() {
            self.session = before;
        }
        written
    }

    /// Tries once more, for whoever leaves the folder and writes no other record.
    pub(crate) fn write_waiting(&mut self) -> io::Result<()> {
        self.write(&[])
    }

    /// See [`Logged::Told`].
    pub(crate) fn told(&mut self, alternative: ChangeId, through: ChangeId) -> io::Result<()> {
        self.append_records(vec![told_record(alternative, through)?])
    }

    /// See [`Logged::Going`]. Versions up to 0.2.13 skip this. Never write more behind it: a
    /// record of the same length has to mean the same for ever.
    pub(crate) fn going(
        &mut self,
        alternative: ChangeId,
        going: &[(ChangeId, ChangeId)],
    ) -> io::Result<()> {
        let ids = going.iter().flat_map(|(id, reason)| [*id, *reason]);
        let ids = std::iter::once(alternative).chain(ids);
        let ids: Vec<_> = ids.flat_map(ChangeId::to_bytes).collect();
        self.append_record(7, &ids)
    }

    /// The numbers so far are those of a server that the project has left.
    pub(crate) fn append_left(&mut self) -> io::Result<()> {
        self.append_record(4, &[])
    }

    pub(crate) fn append_open(&mut self, alternative: ChangeId) -> io::Result<()> {
        self.append_record(5, &alternative.to_bytes())
    }

    pub(crate) fn append_undo(&mut self, undo: UndoRecord) -> io::Result<()> {
        self.append_records(vec![undo.bytes()?])
    }

    /// The fork and its local Undo state have to survive a crash together.
    pub(crate) fn append_undo_fork(&mut self, begin: &Change) -> io::Result<()> {
        self.append_session(begin)?;
        let fork = UndoRecord::Fork(begin.id).bytes()?;
        self.append_records(vec![fork, record(0, &begin.to_bytes())?])
    }

    /// Grows with everything that is written, or still has to be.
    pub(crate) fn log_length(&self) -> u64 {
        self.log_length + self.waiting.iter().map(Vec::len).sum::<usize>() as u64
    }

    pub(crate) fn log_state(&self) -> LogState {
        LogState {
            disk: Arc::downgrade(&self.disk),
            length: self.log_length(),
        }
    }

    /// Whether the disk has all changes that the song shows. Anything else that waits says only
    /// how far this computer has looked.
    pub(crate) fn is_written(&self) -> bool {
        !self.waiting.iter().any(|it| is_change(it))
    }

    /// The log again as it is now.
    pub(crate) fn read_again(&self) -> io::Result<Vec<Logged>> {
        let mut bytes = vec![0; self.log_length as usize];
        let mut log = &self.log;
        log.seek(SeekFrom::Start(0))?;
        let read = log.read_exact(&mut bytes);
        // The next record goes there.
        log.seek(SeekFrom::Start(self.log_length))?;
        read?;
        bytes.extend(self.waiting.concat());
        read_whole_log(&bytes)
    }

    /// The same on whatever thread runs it, with all that is written until now. That one has a
    /// handle of its own: the next record goes to where this one stands.
    pub(crate) fn read_later(&self) -> ReadLater {
        ReadLater {
            disk: self.disk.clone(),
            written: self.log_length,
            waiting: self.waiting.concat(),
        }
    }

    pub(crate) fn append_number(&mut self, id: ChangeId, number: u64) -> io::Result<()> {
        self.append_record(1, &numbered(id, number))
    }

    /// Whether there is room for some more edits. A crash in here leaves zeros at the end, and
    /// those are no record.
    pub(crate) fn check_log(&mut self) -> io::Result<()> {
        self.write(&[])?;
        let result = self.log.write_all(&[0; 16 * 1024]);
        // The next record begins at the same place, even if the zeros stay.
        self.log.seek(SeekFrom::Start(self.log_length))?;
        self.log.set_len(self.log_length)?;
        result
    }

    fn append_record(&mut self, kind: u8, payload: &[u8]) -> io::Result<()> {
        self.append_records(vec![record(kind, payload)?])
    }

    /// The disk takes all of these or none.
    fn append_records(&mut self, records: Vec<Vec<u8>>) -> io::Result<()> {
        match &mut self.held {
            Some(held) => {
                held.extend(records);
                Ok(())
            }
            None => self.write(&together(records)?),
        }
    }

    /// Writes these behind what still waits, all of them or none.
    fn write(&mut self, records: &[Vec<u8>]) -> io::Result<()> {
        #[cfg(test)]
        if (REFUSED.get()).is_some_and(|kind| records.iter().any(|it| it[RECORD_HEADER] == kind)) {
            #[cfg(unix)]
            if let Some((replacement, log)) = REPLACE_LOG_ON_REFUSAL.take() {
                fs::rename(replacement, log).unwrap();
            }
            return Err(io::ErrorKind::StorageFull.into());
        }
        let bytes = [self.waiting.concat(), records.concat()].concat();
        if let Err(error) = self.log.write_all(&bytes) {
            // Half a record would hide everything that is written after it. If
            // this fails, too, the next write starts at the same place.
            self.log.set_len(self.log_length).ok();
            self.log.seek(SeekFrom::Start(self.log_length)).ok();
            return Err(error);
        }
        self.log_length += bytes.len() as u64;
        self.waiting = Vec::new();
        Ok(())
    }

    /// A record that this Moss could not have written.
    #[cfg(test)]
    pub(crate) fn append_raw(&mut self, kind: u8, contents: &[u8]) {
        self.append_record(kind, contents).unwrap();
    }

    /// Makes all writes to the log fail, as on a full disk. For tests.
    #[doc(hidden)]
    pub fn break_log(&mut self) {
        self.log = File::open(self.path.join(LOG)).unwrap();
    }

    /// The disk has room again.
    #[doc(hidden)]
    pub fn mend_log(&mut self) {
        let mut options = File::options();
        let log = options.read(true).write(true).open(self.path.join(LOG));
        self.log = log.unwrap();
        self.log.seek(SeekFrom::Start(self.log_length)).unwrap();
    }

    /// The disk refuses the next flush, and does what it is told after that.
    #[cfg(test)]
    pub(crate) fn fail_next_flush(&mut self) {
        // This waits for nothing on any system, because there is no disk behind it.
        let nothing = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let mut disk = lock_disk(&self.disk);
        let log = std::mem::replace(&mut disk.log, File::open(nothing).unwrap());
        assert!(disk.flush(self.log_length).is_err());
        disk.log = log;
    }

    /// So much of the log is on the disk itself. For tests.
    #[doc(hidden)]
    pub fn confirmed(&self) -> u64 {
        lock_disk(&self.disk).confirmed
    }

    /// Waits until everything is on the disk itself, so that it would survive a
    /// power cut. Every change survives a crash of Moss without this.
    pub fn flush(&mut self) -> io::Result<()> {
        self.write(&[])?;
        self.flush_later().run()
    }

    /// The same for everything that is written until now, on whatever thread runs it. Plan the
    /// next one when this one has ended: an older one knows nothing of what a newer one may have
    /// lost.
    pub fn flush_later(&self) -> Flush {
        Flush {
            disk: self.disk.clone(),
            until: self.log_length,
        }
    }

    /// After a flush that has failed: whether the disk has lost what it refused, or another file
    /// is there instead of the log. Then no other flush can help, but the project that is open is
    /// still whole.
    pub fn has_lost(&self) -> bool {
        lock_disk(&self.disk).has_lost
    }

    /// Whether another file is there instead of the log. Then nobody finds what is written now.
    pub fn is_replaced(&self) -> bool {
        is_replaced(&self.log, &self.path.join(LOG))
    }

    /// Whoever had the project open before may have asked the disk and been refused. So the
    /// next flush writes the log again first.
    pub fn doubt_the_disk(&self) {
        lock_disk(&self.disk).asked = self.log_length;
    }
}

/// Whether a cloud drive or a backup has put another file there. If there is none, somebody has
/// renamed the folder, and the log is still in it.
fn is_replaced(log: &File, path: &Path) -> bool {
    let ids = project_file::id_at(path).and_then(|there| Ok((there, project_file::id_of(log)?)));
    ids.is_ok_and(|(there, own)| there != own)
}

fn lock_disk(disk: &Mutex<Disk>) -> MutexGuard<'_, Disk> {
    // What a panic has left is written again.
    disk.lock().unwrap_or_else(PoisonError::into_inner)
}

fn local_id(log: &fs::Metadata, (_, number): project_file::FileId) -> io::Result<String> {
    let birth = log
        .created()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    Ok(format!("{number}-{birth}"))
}

/// The large files go first, and the log after them: by that, others know what a crash has
/// left of this.
pub(crate) fn remove_folder(path: &Path) {
    let files = path.join(FILES);
    if fs::remove_dir_all(&files).is_ok() || !files.exists() {
        fs::remove_dir_all(path).ok();
    }
}

fn lock(path: &Path) -> Result<FolderLock, FolderError> {
    let error = |error| FolderError::Io(path.to_owned(), error);
    let lock = path.join(LOCK);
    // Somebody may only look at it, or put another folder in its place.
    let until = Instant::now() + Duration::from_millis(100);
    loop {
        match project_file::check_file(&lock) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(error(e)),
            _ => {}
        }
        let file = project_file::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)
            .map_err(error)?;
        let is_late = Instant::now() >= until;
        match project_file::try_lock(&file) {
            // A template can be replaced as a whole meanwhile. Then this is the lock of the
            // old one, and the next try takes that of the new one.
            Ok(()) if is_late || project_file::is_at(&file, &lock) => {
                return Ok(FolderLock(file));
            }
            Ok(()) | Err(TryLockError::WouldBlock) if !is_late => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(TryLockError::Error(io)) => return Err(error(io)),
            _ => return Err(FolderError::InUse(path.to_owned())),
        }
    }
}

/// The disk gets all of them with their names, and has them after the next flush of a log there.
fn copy_files(from: &Path, to: &Path) -> io::Result<()> {
    project_file::check_directory(from)?;
    let mut files = Vec::new();
    for file in fs::read_dir(from)? {
        let file = file?;
        let name = file.file_name();
        // Somebody is just writing it, or it is the lock of the media folder on Windows.
        if name.as_encoded_bytes().starts_with(b".moss-") {
            continue;
        }
        let to = to.join(name);
        if file.file_type()?.is_dir() {
            fs::create_dir(&to)?;
            copy_files(&file.path(), &to)?;
        } else {
            files.push((file.path(), to));
        }
    }
    project_file::copy_all(&files)?;
    project_file::if_possible(project_file::sync_folder(to))
}

fn unused_name(path: &Path) -> PathBuf {
    let mut names = (1..).map(|n| path.join(format!("changes.damaged-{n}")));
    names
        .find(|name| name.symlink_metadata().is_err())
        .expect("a folder has fewer files than there are numbers")
}

/// What can be read of a log.
pub(crate) struct ReadLog {
    pub records: Vec<Logged>,
    /// What is behind this does not count: it is damaged, or only a part of what belongs
    /// together.
    pub length: usize,
    /// Only a part of what belongs together is no damage. It comes again, or Moss works it out
    /// again.
    pub is_damaged: bool,
}

/// Everything up to the first damage, or up to records that belong together and are not all
/// there.
pub(crate) fn read_log(bytes: &[u8]) -> Result<ReadLog, FolderError> {
    let mut records = Vec::new();
    let mut at = LOG_HEADER.len();
    // The last record 8, how many there were before it, and the sums that still have to come.
    let mut unfinished: Option<(usize, usize, &[[u8; 4]])> = None;
    while let Some(record) = bytes.get(at..).and_then(read_record) {
        if let Some((start, count, [next, rest @ ..])) = unfinished {
            // Behind another sum, an older version has gone on after a crash.
            let goes_on = bytes[at + 4..].starts_with(next) && !rest.is_empty();
            unfinished = goes_on.then_some((start, count, rest));
        }
        match record {
            [8, sums @ ..] => {
                let (sums, more) = sums.as_chunks::<4>();
                if !sums.is_empty() && more.is_empty() {
                    unfinished = Some((at, records.len(), sums));
                }
            }
            [0, change @ ..] => match Change::from_bytes(change) {
                Ok(change) => records.push(Logged::Change(change)),
                Err(ChangeError::TooNew) => return Err(FolderError::TooNew),
                Err(ChangeError::Damaged) => break,
            },
            [1, number @ ..] => {
                let Some((id, number)) = number.split_first_chunk::<16>() else {
                    break;
                };
                let Ok(number) = number.try_into().map(u64::from_le_bytes) else {
                    break;
                };
                records.push(Logged::Number(ChangeId::from_bytes(*id), number));
            }
            [2, session @ ..] if session.len() == 8 => {
                if let Ok(bytes) = session.try_into() {
                    records.push(Logged::Here(u64::from_le_bytes(bytes)));
                }
            }
            [3, id @ ..] if id.len() == 16 => {
                if let Ok(bytes) = id.try_into() {
                    let through = ChangeId::from_bytes(bytes);
                    records.push(Logged::Told(ChangeId::MAIN, through));
                }
            }
            [4] => records.push(Logged::Left),
            [5, id @ ..] if id.len() == 16 => {
                if let Ok(bytes) = id.try_into() {
                    records.push(Logged::Open(ChangeId::from_bytes(bytes)));
                }
            }
            [6, ids @ ..] if ids.len() == 32 => {
                if let ([alternative, through], []) = ids.as_chunks::<16>() {
                    let [alternative, through] =
                        [alternative, through].map(|id| ChangeId::from_bytes(*id));
                    records.push(Logged::Told(alternative, through));
                }
            }
            [7, ids @ ..] if ids.len() % 32 == 16 => {
                let ids = ids.as_chunks::<16>().0.iter();
                let ids: Vec<_> = ids.map(|id| ChangeId::from_bytes(*id)).collect();
                if let ([alternative], going) = ids.as_rchunks::<2>() {
                    let going = going.iter().map(|[id, reason]| (*id, *reason)).collect();
                    records.push(Logged::Going(*alternative, going));
                }
            }
            [9, ids @ ..] => match ids.as_chunks::<16>() {
                ([alternative, step], []) => records.push(Logged::Undo(UndoRecord::Skip(
                    ChangeId::from_bytes(*alternative),
                    ChangeId::from_bytes(*step),
                ))),
                ([alternative], []) => {
                    let alternative = ChangeId::from_bytes(*alternative);
                    records.push(Logged::Undo(UndoRecord::Fork(alternative)));
                }
                _ => {}
            },
            // A kind of record that a newer version has added. It stays.
            _ => {}
        }
        at += RECORD_HEADER + record.len();
    }
    let is_damaged = at < bytes.len();
    if let Some((start, count, _)) = unfinished {
        records.truncate(count);
        at = start;
    }
    Ok(ReadLog {
        records,
        length: at,
        is_damaged,
    })
}

/// The log of a project that is open. So nothing in there can be damaged.
fn read_whole_log(bytes: &[u8]) -> io::Result<Vec<Logged>> {
    match read_log(bytes) {
        Ok(log) if log.length == bytes.len() && bytes.starts_with(LOG_HEADER) => Ok(log.records),
        _ => Err(io::Error::other(
            "the project has been damaged since it was opened",
        )),
    }
}

/// These records behind one that names their sums. If not all of them are there, none counts.
/// Versions up to 0.2.13 skip the first one and read the others. Without a change, nothing would
/// be missing, only looked at again.
fn together(mut records: Vec<Vec<u8>>) -> io::Result<Vec<Vec<u8>>> {
    if records.len() > 1 && records.iter().any(|it| is_change(it)) {
        let sums = records.iter().flat_map(|it| &it[4..RECORD_HEADER]);
        let sums: Vec<_> = sums.copied().collect();
        records.insert(0, record(8, &sums)?);
    }
    Ok(records)
}

/// Record 3 is about Main. Versions up to 0.2.11 believe it, so what was told elsewhere has a
/// record of its own.
fn told_record(alternative: ChangeId, through: ChangeId) -> io::Result<Vec<u8>> {
    let through = through.to_bytes();
    match alternative {
        ChangeId::MAIN => record(3, &through),
        _ => record(6, &[alternative.to_bytes(), through].concat()),
    }
}

fn is_change(record: &[u8]) -> bool {
    record[RECORD_HEADER] == 0
}

/// The contents of record 1.
fn numbered(id: ChangeId, number: u64) -> Vec<u8> {
    [&id.to_bytes()[..], &number.to_le_bytes()].concat()
}

/// A record as it is in the log.
fn record(kind: u8, contents: &[u8]) -> io::Result<Vec<u8>> {
    let length = u32::try_from(contents.len() + 1)
        .map_err(|_| io::Error::other("the change is larger than 4 GB"))?;
    let mut record = Vec::with_capacity(RECORD_HEADER + contents.len() + 1);
    record.extend(length.to_le_bytes());
    record.extend([0; 4]);
    record.push(kind);
    record.extend(contents);
    let sum = checksum(&record[RECORD_HEADER..]);
    record[4..RECORD_HEADER].copy_from_slice(&sum);
    Ok(record)
}

/// The contents of the record at the beginning, if they are intact.
fn read_record(bytes: &[u8]) -> Option<&[u8]> {
    let (length, rest) = bytes.split_first_chunk::<4>()?;
    let (sum, rest) = rest.split_first_chunk::<4>()?;
    let record = rest.get(..u32::from_le_bytes(*length) as usize)?;
    (!record.is_empty() && checksum(record) == *sum).then_some(record)
}

fn checksum(bytes: &[u8]) -> [u8; 4] {
    let hash = Sha256::digest(bytes);
    [hash[0], hash[1], hash[2], hash[3]]
}

impl Local {
    fn write_extra(&self, folder: &Path) -> io::Result<()> {
        write_local(
            folder,
            EXTRA,
            EXTRA_HEADER,
            &(&self.inputs, &self.window_extra),
        )
    }
}

fn write_local(folder: &Path, name: &str, header: &[u8], value: &impl Serialize) -> io::Result<()> {
    let bytes = postcard::to_extend(value, header.to_vec())
        .map_err(|error| io::Error::other(error.to_string()))?;
    project_file::write(&folder.join(name), bytes)
}

/// Missing or malformed settings can be recreated. A failed read leaves them intact.
fn read_local(path: &Path) -> io::Result<Option<Local>> {
    let mut file = match project_file::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    #[cfg(test)]
    if let Some(kind) = REFUSED_LOCAL_READ.take() {
        return Err(kind.into());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let local = bytes.strip_prefix(LOCAL_HEADER).and_then(|bytes| {
        let (mut local, rest) = postcard::take_from_bytes::<Local>(bytes).ok()?;
        local.inputs = postcard::from_bytes(rest).unwrap_or_default();
        Some(local)
    });
    Ok(local)
}

fn read_extra(folder: &Path, local: &mut Local) -> bool {
    let bytes = project_file::read(&folder.join(EXTRA)).unwrap_or_default();
    let data = bytes.strip_prefix(EXTRA_HEADER);
    let extra = data.and_then(|data| postcard::from_bytes(data).ok());
    let is_there = extra.is_some();
    if let Some(extra) = extra {
        (local.inputs, local.window_extra) = extra;
    }
    is_there
}

/// macOS would ask the person whether Moss may look into Documents, and the window would wait.
#[cfg(target_os = "macos")]
#[test]
fn a_new_project_does_not_open_the_folder_around_it() {
    let around = std::env::temp_dir().join(ulid::Ulid::generate().to_string());
    fs::create_dir(&around).unwrap();
    let path = around.join("Song.moss");
    let folder = ProjectFolder::create(&path, PersonId::generate()).unwrap();
    let disk = lock_disk(&folder.disk);
    let opened = disk.folders.iter().map(|it| project_file::id_of(it).ok());
    assert_eq!(
        opened.collect::<Vec<_>>(),
        [project_file::id_at(&path).ok()]
    );
    fs::remove_dir_all(around).unwrap();
}

/// A program that is just being started has copies of all open files, until it runs.
#[cfg(unix)]
#[test]
fn a_closed_project_can_be_opened_while_a_program_starts() {
    let path = std::env::temp_dir().join(ulid::Ulid::generate().to_string());
    let folder = ProjectFolder::create(&path, PersonId::generate()).unwrap();
    let _copy = folder.lock.0.try_clone().unwrap();
    drop(folder);
    let again = ProjectFolder::open(&path, PersonId::generate());
    let problem = again.map(drop).err().map(|error| error.to_string());
    fs::remove_dir_all(path).unwrap();
    assert_eq!(problem, None);
}
