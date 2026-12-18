//! Files on their way into the store.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A name that nobody else uses. What is there is deleted with it.
pub(super) struct TemporaryFile(PathBuf);

impl TemporaryFile {
    pub fn new(extension: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("moss-{}-{number}.{extension}", std::process::id());
        Self(std::env::temp_dir().join(name))
    }

    /// Keep an export on its destination volume so it can be published atomically.
    pub fn beside(path: &Path) -> std::io::Result<Self> {
        Self::with_extension(path, "part")
    }

    pub fn with_extension(path: &Path, extension: &str) -> std::io::Result<Self> {
        Self::create(path, extension).map(|(temp, _)| temp)
    }

    pub fn create(path: &Path, extension: &str) -> std::io::Result<(Self, std::fs::File)> {
        loop {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!(".moss-{}-{number}.{extension}", std::process::id());
            let path = path.with_file_name(name);
            match moss_project_model::project_file::create_new(&path) {
                Ok(file) => return Ok((Self(path), file)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        // It may never have been written.
        let _ = std::fs::remove_file(&self.0);
    }
}
