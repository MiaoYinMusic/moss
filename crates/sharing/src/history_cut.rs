//! Cut the history of a project on a server that does not run.
//!
//! Everybody stops at a change that their Moss cannot read. Leaving it out would make another
//! song of it. So only the owner of the server can end the history before it.

use std::fs;
use std::io;
use std::path::Path;

use crate::change_log::Log;
use crate::server::{FolderLock, lock_folder};
use crate::storage_limits::StorageLimits;

/// The history of one project. No server can use the folder until this is dropped.
pub struct History {
    log: Log,
    path: std::path::PathBuf,
    _lock: FolderLock,
}

impl History {
    /// `project` is how the name of its folder begins. The log of the server says it.
    pub fn open(root: &Path, project: &str) -> io::Result<Self> {
        let mut found = Vec::new();
        for entry in fs::read_dir(root)? {
            let name = entry?.file_name();
            let path = root.join(&name).join("changes");
            if name.to_str().is_some_and(|it| it.starts_with(project)) && path.is_file() {
                found.push(path);
            }
        }
        let path = match found.len() {
            1 if !project.is_empty() => found.remove(0),
            0 => {
                return Err(io::Error::other(
                    "No project in this folder begins like that.",
                ));
            }
            _ => {
                return Err(io::Error::other(
                    "Several projects begin like that. Add more of the name.",
                ));
            }
        };
        let _lock = lock_folder(root)?;
        let log = Log::open_in(&path, StorageLimits::default())?;
        Ok(Self { log, path, _lock })
    }

    /// How many changes it has.
    pub fn count(&self) -> u64 {
        self.log.count()
    }

    /// The number of the first change that this version of Moss cannot read.
    pub fn first_unreadable(&mut self) -> io::Result<Option<u64>> {
        self.log.first_unreadable()
    }

    /// Keeps only what comes before this number. Returns the name of the file beside the
    /// history that has the rest.
    pub fn cut_before(self, number: u64) -> io::Result<String> {
        if !(1..=self.count()).contains(&number) {
            let error = format!("Choose a number from 1 to {}.", self.count());
            return Err(io::Error::other(error));
        }
        self.log.cut_before(number, &self.path)
    }
}
