//! The folder is locked by one server. Account for all projects together,
//! including partial uploads and the framing and checksums of history.
use std::collections::HashMap;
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
    project: Id,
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
    projects: HashMap<Id, Totals>,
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
        let (used, projects) = scan(root)?;
        Ok(Self {
            #[cfg(test)]
            fail_sync: None,
            usage: Some(Arc::new(Mutex::new(Usage {
                root: root.to_owned(),
                max,
                reserve,
                project_max,
                projects,
                used,
                available: 0,
                measured: None,
            }))),
            project: [0; 16],
            max_changes: crate::Server::DEFAULT_PROJECT_CHANGES,
            max_files: 20_000,
        })
    }

    pub fn project(&self, project: Id) -> Self {
        Self {
            project,
            ..self.clone()
        }
    }

    pub fn limited(&self) -> bool {
        self.usage.is_some()
    }

    pub fn refresh(&self) -> io::Result<()> {
        if let Some(usage) = &self.usage {
            let mut usage = usage.lock().expect("server space");
            (usage.used, usage.projects) = scan(&usage.root)?;
            usage.measured = None;
        }
        Ok(())
    }

    pub fn check(&self, bytes: u64, new_file: bool) -> io::Result<()> {
        if let Some(usage) = &self.usage {
            usage
                .lock()
                .expect("server space")
                .check(self, bytes, new_file)?;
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
        let new_file = match part {
            Some(path) => !path.try_exists()?,
            None => false,
        };
        usage.check(self, bytes, new_file)?;
        let totals = usage.projects.entry(self.project).or_default();
        totals.bytes += bytes;
        totals.files += u64::from(new_file);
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
            if let Some(totals) = usage.projects.get_mut(&self.project) {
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
            if let Some(totals) = usage.projects.get_mut(&self.project) {
                totals.bytes = totals.bytes.saturating_sub(old);
            }
        }
        Ok(())
    }
}

impl Usage {
    fn check(&mut self, space: &StorageLimits, bytes: u64, new_file: bool) -> io::Result<()> {
        let totals = self
            .projects
            .get(&space.project)
            .copied()
            .unwrap_or_default();
        if (new_file && totals.files >= space.max_files)
            || totals
                .bytes
                .checked_add(bytes)
                .is_none_or(|n| n > self.project_max)
        {
            return Err(project_full());
        }
        let full = || io::Error::new(io::ErrorKind::StorageFull, FULL);
        if self
            .used
            .checked_add(bytes)
            .is_none_or(|size| size > self.max)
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
                .is_none_or(|left| left < self.reserve)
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
    fs::File::open(folder)?.sync_all()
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

fn scan(root: &Path) -> io::Result<(u64, HashMap<Id, Totals>)> {
    let mut projects = HashMap::new();
    let totals = scan_folder(root, SystemTime::now(), Some(&mut projects))?;
    Ok((totals.bytes, projects))
}

// Only directories immediately under the root identify projects. All
// files still count towards the folder limit, even outside projects.
fn scan_folder(
    folder: &Path,
    now: SystemTime,
    mut projects: Option<&mut HashMap<Id, Totals>>,
) -> io::Result<Totals> {
    let mut totals = Totals::default();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_dir() {
            let nested = scan_folder(&entry.path(), now, None)?;
            if let Some(projects) = &mut projects
                && let Some(id) = entry
                    .file_name()
                    .to_str()
                    .and_then(|s| crate::decode(s).ok())
            {
                projects.insert(id, nested);
            }
            totals.bytes = totals.bytes.saturating_add(nested.bytes);
            totals.files += nested.files;
        } else if meta.is_file() {
            let path = entry.path();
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
                continue;
            }
            totals.bytes = totals.bytes.saturating_add(meta.len());
            totals.files += u64::from(media);
        }
    }
    Ok(totals)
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
}
