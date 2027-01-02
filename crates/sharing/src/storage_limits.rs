//! The folder is locked by one server. Account for all projects together,
//! including partial uploads and the framing and checksums of history.
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::Id;

pub const FULL: &str = "The sharing server is full. Ask its owner to make room.";
pub const PROJECT_FULL: &str =
    "This project has reached its space on the sharing server. Ask the server's owner.";

pub const CHANGE_LIMIT: &str = "This project has reached its change limit on the sharing server. Ask the server’s owner to raise it.";

#[derive(Debug)]
pub struct ChangeLimit;

impl std::fmt::Display for ChangeLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(CHANGE_LIMIT)
    }
}

impl std::error::Error for ChangeLimit {}

fn project_full() -> io::Error {
    io::Error::new(io::ErrorKind::QuotaExceeded, PROJECT_FULL)
}

pub fn reason(error: &io::Error) -> &'static str {
    if error.get_ref().is_some_and(|e| e.is::<ChangeLimit>()) {
        CHANGE_LIMIT
    } else if error.kind() == io::ErrorKind::QuotaExceeded && error.raw_os_error().is_none() {
        PROJECT_FULL
    } else {
        FULL
    }
}

/// What wants to have the space.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Edits, and whatever else is small. It may use everything.
    Edits,
    /// More of a file that has a place.
    File,
    NewFile,
}

/// The last part of a limit, which only edits get. Nothing takes a file away again, so if files
/// could use everything, nobody could go on with a song before its server has more space.
fn kept_for_edits(limit: u64, most: u64) -> u64 {
    (limit / 20).min(most)
}

const MB: u64 = 1_000_000;

const DAY: Duration = Duration::from_secs(24 * 3600);

pub fn full(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}

#[derive(Default, Clone)]
pub struct StorageLimits {
    #[cfg(test)]
    pub fail_sync: Option<std::path::PathBuf>,
    usage: Option<Arc<Mutex<Usage>>>,
    /// The name of the project's folder in the root.
    folder: OsString,
    pub max_changes: u64,
    pub max_files: u64,
}

#[derive(Default, Clone, Copy)]
struct Totals {
    bytes: u64,
    files: u64,
}

struct Usage {
    project_max: u64,
    /// Everything in the root by its name. Each project has a folder of its own there.
    entries: HashMap<OsString, Totals>,
    /// Those that cannot be read, or not all of them.
    unreadable: HashSet<OsString>,
    notices: Vec<String>,
    root: std::path::PathBuf,
    max: u64,
    reserve: u64,
    used: u64,
    available: u64,
    measured: Option<Instant>,
}

impl StorageLimits {
    pub fn open(root: &Path, max: u64, reserve: u64, project_max: u64) -> io::Result<Self> {
        if max == u64::MAX && reserve == 0 && project_max == u64::MAX {
            return Ok(Self::default());
        }
        let mut usage = Usage {
            root: root.to_owned(),
            max,
            reserve,
            project_max,
            entries: HashMap::new(),
            unreadable: HashSet::new(),
            notices: Vec::new(),
            used: 0,
            available: 0,
            measured: None,
        };
        usage.count()?;
        Ok(Self {
            #[cfg(test)]
            fail_sync: None,
            usage: Some(Arc::new(Mutex::new(usage))),
            folder: OsString::new(),
            max_changes: crate::Server::DEFAULT_PROJECT_CHANGES,
            max_files: 20_000,
        })
    }

    pub fn project(&self, project: Id) -> Self {
        Self {
            folder: crate::hex(&project).into(),
            ..self.clone()
        }
    }

    pub fn limited(&self) -> bool {
        self.usage.is_some()
    }

    pub fn refresh(&self) -> io::Result<()> {
        if let Some(usage) = &self.usage {
            usage.lock().expect("server space").count()?;
        }
        Ok(())
    }

    /// What the owner of the server should read about the counts since the last call.
    pub fn notices(&self) -> Vec<String> {
        self.usage.as_ref().map_or_else(Vec::new, |usage| {
            std::mem::take(&mut usage.lock().expect("server space").notices)
        })
    }

    pub fn check(&self, bytes: u64, purpose: Purpose) -> io::Result<()> {
        if let Some(usage) = &self.usage {
            usage
                .lock()
                .expect("server space")
                .check(self, bytes, purpose)?;
        }
        Ok(())
    }

    // Check and charge both budgets together. A failed write counts in
    // full until the next scan. Never hold the lock for sync or hashing.
    pub fn grow(
        &self,
        bytes: u64,
        part: Option<&Path>,
        write: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        let Some(usage) = &self.usage else {
            return write();
        };
        let mut usage = usage.lock().expect("server space");
        let purpose = match part {
            Some(path) if path.try_exists()? => Purpose::File,
            Some(_) => Purpose::NewFile,
            None => Purpose::Edits,
        };
        usage.check(self, bytes, purpose)?;
        let totals = usage.entries.entry(self.folder.clone()).or_default();
        totals.bytes += bytes;
        totals.files += u64::from(purpose == Purpose::NewFile);
        usage.used += bytes;
        usage.available = usage.available.saturating_sub(bytes);
        write()
    }

    pub fn sync_folder(&self, folder: &Path) -> io::Result<()> {
        #[cfg(test)]
        if self.fail_sync.as_deref() == Some(folder) {
            return Err(io::Error::other("Directory sync failed"));
        }
        sync_folder(folder)
    }

    pub fn publish(&self, temporary: &Path, path: &Path) -> io::Result<()> {
        let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        // Keep names stable during a recount, but release the lock before sync.
        let rename = |from: &Path, to: &Path| {
            let _usage = self.usage.as_ref().map(|s| s.lock().expect("server space"));
            fs::rename(from, to)
        };
        rename(temporary, path)?;
        self.sync_folder(folder).inspect_err(|_| {
            // A retry must not mistake an unsynced upload for a finished one.
            let _ = rename(path, temporary);
        })
    }

    pub fn remove(&self, path: &Path) -> io::Result<()> {
        let mut usage = self.usage.as_ref().map(|s| s.lock().expect("server space"));
        let len = fs::metadata(path)?.len();
        fs::remove_file(path)?;
        if let Some(usage) = &mut usage {
            usage.used = usage.used.saturating_sub(len);
            if let Some(totals) = usage.entries.get_mut(&self.folder) {
                totals.bytes = totals.bytes.saturating_sub(len);
                totals.files = totals.files.saturating_sub(1);
            }
        }
        Ok(())
    }

    // A listing uses bytes but no media slot. The temporary file is
    // already charged by grow. Release the old bytes only after success.
    pub fn replace_listing(&self, path: &Path, temporary: Option<&Path>) -> io::Result<()> {
        let mut usage = self.usage.as_ref().map(|s| s.lock().expect("server space"));
        let old = match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => meta.len(),
            Ok(_) => 0,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if temporary.is_none() {
                    return Ok(());
                }
                0
            }
            Err(e) => return Err(e),
        };
        match temporary {
            Some(temp) => fs::rename(temp, path)?,
            None => fs::remove_file(path)?,
        }
        if let Some(usage) = &mut usage {
            usage.used = usage.used.saturating_sub(old);
            if let Some(totals) = usage.entries.get_mut(&self.folder) {
                totals.bytes = totals.bytes.saturating_sub(old);
            }
        }
        Ok(())
    }
}

impl Usage {
    // All files count towards the folder limit, even outside projects.
    fn count(&mut self) -> io::Result<()> {
        let now = SystemTime::now();
        let (mut used, mut entries) = (0_u64, HashMap::new());
        let (mut unreadable, mut notices) = (HashSet::new(), Vec::new());
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let mut failed = None;
            let mut totals = count_entry(&entry, now, &mut failed);
            let name = entry.file_name();
            if let Some(error) = failed {
                // Whoever has the project open still writes into it, so what was known
                // of it counts. Otherwise its limit would begin again with every count.
                if let Some(known) = self.entries.get(&name) {
                    totals.bytes = totals.bytes.max(known.bytes);
                    totals.files = totals.files.max(known.files);
                }
                if !self.unreadable.contains(&name) {
                    let start: String = name.to_string_lossy().chars().take(8).collect();
                    notices.push(format!(
                        "{start} cannot be read, so its space cannot be counted: {error}"
                    ));
                }
                unreadable.insert(name.clone());
            }
            used = used.saturating_add(totals.bytes);
            entries.insert(name, totals);
        }
        (self.used, self.entries, self.unreadable) = (used, entries, unreadable);
        self.notices.append(&mut notices);
        self.measured = None;
        Ok(())
    }

    fn check(&mut self, space: &StorageLimits, bytes: u64, purpose: Purpose) -> io::Result<()> {
        let (project_kept, kept) = match purpose {
            Purpose::Edits => (0, 0),
            Purpose::File | Purpose::NewFile => (
                kept_for_edits(self.project_max, 200 * MB),
                kept_for_edits(self.max, 1000 * MB),
            ),
        };
        let totals = self.entries.get(&space.folder).copied().unwrap_or_default();
        if (purpose == Purpose::NewFile && totals.files >= space.max_files)
            || totals
                .bytes
                .checked_add(bytes)
                .is_none_or(|n| n > self.project_max - project_kept)
        {
            return Err(project_full());
        }
        let full = || io::Error::new(io::ErrorKind::StorageFull, FULL);
        if self
            .used
            .checked_add(bytes)
            .is_none_or(|size| size > self.max - kept)
        {
            return Err(full());
        }
        if self.reserve > 0 {
            // Bound filesystem queries even when a client sends tiny changes.
            // Debit our own writes between samples.
            if self
                .measured
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
            {
                self.available = available(&self.root).unwrap_or(0);
                self.measured = Some(Instant::now());
            }
            if self
                .available
                .checked_sub(bytes)
                .is_none_or(|left| left < self.reserve.saturating_add(kept))
            {
                return Err(full());
            }
        }
        Ok(())
    }
}

/// Write the names in a folder to the disk. Not on Windows yet: there a power failure can take
/// back a new name of the last seconds.
pub fn sync_folder(folder: &Path) -> io::Result<()> {
    if cfg!(windows) {
        return Ok(());
    }
    crate::file_sync::sync(&fs::File::open(folder)?)
}

#[cfg(windows)]
use crate::windows::available;

#[cfg(unix)]
fn available(root: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::mem::MaybeUninit;
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(root.as_os_str().as_bytes()).ok()?;
    let mut stats = MaybeUninit::uninit();
    // SAFETY: The path is NUL-terminated and the output has room for one statvfs.
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: statvfs initialized the structure on success.
    let stats = unsafe { stats.assume_init() };
    // Only count blocks available to unprivileged users, in fragment units.
    let bytes = u128::from(stats.f_bavail) * u128::from(stats.f_frsize);
    Some(u64::try_from(bytes).unwrap_or(u64::MAX))
}

/// What can be read of a file, or of a folder and everything in it. If that is not all,
/// `failed` says why.
fn count_entry(entry: &fs::DirEntry, now: SystemTime, failed: &mut Option<io::Error>) -> Totals {
    let mut totals = Totals::default();
    let mut count = || -> io::Result<()> {
        let meta = entry.metadata()?;
        let path = entry.path();
        if meta.is_dir() {
            for entry in fs::read_dir(path)? {
                let nested = count_entry(&entry?, now, failed);
                totals.bytes = totals.bytes.saturating_add(nested.bytes);
                totals.files += nested.files;
            }
        } else if meta.is_file() {
            let media = path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
            if media
                && path.extension().is_some_and(|ext| ext == "part")
                && now
                    .duration_since(meta.modified()?)
                    .is_ok_and(|age| age >= DAY)
                && fs::remove_file(&path).is_ok()
            {
                return Ok(());
            }
            totals.bytes = meta.len();
            totals.files = u64::from(media);
        }
        Ok(())
    };
    match count() {
        // Somebody took it away since its folder was listed, so it takes no space any more.
        Err(error) if error.kind() != io::ErrorKind::NotFound => *failed = Some(error),
        _ => (),
    }
    totals
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_is_measured_on_the_server_filesystem() {
        let temp = crate::tests::Temp::new();
        let folder = temp.0.join("server files");
        assert_eq!(available(&folder), None);
        fs::create_dir(&folder).unwrap();
        assert!(available(&folder).is_some_and(|bytes| bytes > 0));
        // Windows once took no more than 260 characters.
        let long = folder.join("a".repeat(200)).join("b".repeat(200));
        fs::create_dir_all(&long).unwrap();
        assert!(available(&long).is_some_and(|bytes| bytes > 0));
    }

    #[test]
    fn a_file_leaves_the_last_part_of_every_limit_for_edits() {
        const SONG: Id = [1; 16];
        let temp = crate::tests::Temp::new();
        let song = temp.0.join(crate::hex(&SONG));
        fs::create_dir(&song).unwrap();
        // What ends first is the project, all projects together, or the disk with its reserve.
        for (project, max, available, left, kept) in [
            (300, 2000, 900, 200, 15),
            (600, 315, 900, 215, 15),
            (600, 2000, 385, 285, 100),
        ] {
            fs::write(song.join("ab".repeat(32)), [0; 100]).unwrap();
            let all = StorageLimits::open(&temp.0, max, 100, project).unwrap();
            let space = all.project(SONG);
            let check = |bytes, purpose| {
                let mut usage = all.usage.as_ref().unwrap().lock().unwrap();
                usage.available = available;
                usage.measured = Some(Instant::now());
                usage.check(&space, bytes, purpose)
            };
            for purpose in [Purpose::File, Purpose::NewFile] {
                check(left - kept, purpose).unwrap();
                assert!(full(&check(left - kept + 1, purpose).unwrap_err()));
            }
            check(left, Purpose::Edits).unwrap();
            assert!(full(&check(left + 1, Purpose::Edits).unwrap_err()));
        }
        // An older server has let files in up to the end.
        fs::write(song.join("ab".repeat(32)), [0; 295]).unwrap();
        let space = StorageLimits::open(&temp.0, 2000, 0, 300).unwrap();
        let space = space.project(SONG);
        space.check(5, Purpose::Edits).unwrap();
        let refused = space.check(1, Purpose::File).unwrap_err();
        assert_eq!(reason(&refused), PROJECT_FULL);
    }

    #[test]
    fn what_goes_away_during_the_count_is_not_called_unreadable() {
        let temp = crate::tests::Temp::new();
        let (file, folder) = (temp.0.join("file"), temp.0.join("folder"));
        fs::write(&file, []).unwrap();
        fs::create_dir(&folder).unwrap();
        let entries: Vec<_> = fs::read_dir(&temp.0).unwrap().collect();
        assert_eq!(entries.len(), 2);
        fs::remove_file(file).unwrap();
        fs::remove_dir(folder).unwrap();
        for entry in entries {
            let mut failed = None;
            let totals = count_entry(&entry.unwrap(), SystemTime::now(), &mut failed);
            assert!(failed.is_none(), "{failed:?}");
            assert_eq!((totals.bytes, totals.files), (0, 0));
        }
    }

    #[cfg(unix)]
    mod rights {
        use super::*;
        use crate::tests::{Temp, closed_folder::Closed};

        const SONG: Id = [1; 16];
        const OTHER: Id = [2; 16];
        const LINE: &str = "01010101 cannot be read, so its space cannot be counted: \
                            Permission denied (os error 13)";

        /// A data folder in which the song has one recording of 100 bytes.
        fn data() -> (Temp, std::path::PathBuf) {
            let temp = Temp::new();
            let song = temp.0.join(crate::hex(&SONG));
            fs::create_dir(&song).unwrap();
            fs::write(song.join("ab".repeat(32)), [0; 100]).unwrap();
            (temp, song)
        }

        /// The bytes of the whole folder, and those of the song.
        fn counts(space: &StorageLimits) -> (u64, u64) {
            let usage = space.usage.as_ref().unwrap().lock().unwrap();
            let song = usage.entries.get(&space.project(SONG).folder);
            (usage.used, song.map_or(0, |song| song.bytes))
        }

        #[test]
        fn a_song_that_cannot_be_read_any_more_keeps_its_count() {
            // Without the right to its names, and without the right to what they stand for.
            for mode in [0o000, 0o400] {
                keeps_its_count(mode);
            }
        }

        fn keeps_its_count(mode: u32) {
            let (temp, song) = data();
            let space = StorageLimits::open(&temp.0, 1000, 0, 300).unwrap();
            let mut song_space = space.project(SONG);
            song_space.max_files = 1;
            let Some(closed) = Closed::with(song, mode) else {
                return;
            };
            space.refresh().unwrap();
            assert_eq!(space.notices(), [LINE]);
            assert_eq!(counts(&space), (100, 100));
            // Whoever is connected goes on writing into the open history.
            song_space.grow(150, None, || Ok(())).unwrap();
            space.refresh().unwrap();
            assert_eq!(space.notices(), [""; 0], "it was told already");
            assert_eq!(counts(&space), (250, 250));
            assert_eq!(
                reason(&song_space.check(51, Purpose::Edits).unwrap_err()),
                PROJECT_FULL
            );
            assert_eq!(
                reason(&song_space.check(1, Purpose::NewFile).unwrap_err()),
                PROJECT_FULL
            );
            // The others go on, and what is new in the folder counts.
            fs::write(temp.0.join("extra"), [0; 700]).unwrap();
            space.refresh().unwrap();
            assert_eq!(counts(&space), (950, 250));
            let others = space.project(OTHER);
            others.check(50, Purpose::Edits).unwrap();
            assert_eq!(reason(&others.check(51, Purpose::Edits).unwrap_err()), FULL);
            // Nothing was written in this test, so 100 is right again.
            drop(closed);
            space.refresh().unwrap();
            assert_eq!(counts(&space), (800, 100));
            assert_eq!(space.notices(), [""; 0]);
        }

        #[test]
        fn a_song_that_could_not_be_read_at_the_start_counts_as_soon_as_it_can() {
            let (temp, song) = data();
            let Some(closed) = Closed::new(song.clone()) else {
                return;
            };
            let space = StorageLimits::open(&temp.0, 120, 0, 120).unwrap();
            assert_eq!(space.notices(), [LINE]);
            assert_eq!(counts(&space), (0, 0));
            drop(closed);
            space.refresh().unwrap();
            assert_eq!(counts(&space), (100, 100));
            let others = space.project(OTHER);
            assert_eq!(reason(&others.check(21, Purpose::Edits).unwrap_err()), FULL);
            // The next time is told again.
            let Some(_closed) = Closed::new(song) else {
                return;
            };
            space.refresh().unwrap();
            assert_eq!(space.notices(), [LINE]);
        }

        #[test]
        fn a_folder_that_is_no_song_keeps_its_count_too() {
            let (temp, _) = data();
            let backup = temp.0.join("backup of May");
            fs::create_dir(&backup).unwrap();
            fs::write(backup.join("song"), [0; 50]).unwrap();
            let space = StorageLimits::open(&temp.0, 1000, 0, 1000).unwrap();
            let Some(_closed) = Closed::new(backup) else {
                return;
            };
            space.refresh().unwrap();
            assert_eq!(counts(&space), (150, 100));
            assert_eq!(space.notices(), [LINE.replace("01010101", "backup o")]);
        }

        #[test]
        fn what_can_be_read_of_a_song_counts() {
            let (temp, song) = data();
            for name in ["old", "older"] {
                fs::create_dir(song.join(name)).unwrap();
                fs::write(song.join(name).join("copy"), [0; 10]).unwrap();
            }
            let Some(_closed) = Closed::new(song.join("old")) else {
                return;
            };
            let space = StorageLimits::open(&temp.0, 1000, 0, 1000).unwrap();
            assert_eq!(counts(&space), (110, 110));
            assert_eq!(space.notices(), [LINE]);
            // So does what comes later, although the rest is still closed.
            fs::write(song.join("new"), [0; 10]).unwrap();
            space.refresh().unwrap();
            assert_eq!(counts(&space), (120, 120));
        }

        #[test]
        fn a_data_folder_that_cannot_be_read_does_not_count_as_empty() {
            let (temp, _) = data();
            let open = || StorageLimits::open(&temp.0, 1000, 0, 1000);
            let space = open().unwrap();
            let Some(_closed) = Closed::new(temp.0.clone()) else {
                return;
            };
            assert!(open().is_err());
            assert!(space.refresh().is_err());
            assert_eq!(counts(&space), (100, 100));
        }
    }
}
