//! A folder that nobody may read, as it can be after its files came back with `sudo`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

/// The rights come back at the end, also if the test fails, so that the folder can be deleted.
pub struct Closed(PathBuf);

impl Closed {
    /// None for root, who may read everything.
    pub fn new(folder: PathBuf) -> Option<Self> {
        let closed = Self(folder);
        closed.allow(0o000);
        fs::read_dir(&closed.0).is_err().then_some(closed)
    }

    fn allow(&self, mode: u32) {
        fs::set_permissions(&self.0, fs::Permissions::from_mode(mode)).unwrap();
    }
}

impl Drop for Closed {
    fn drop(&mut self) {
        self.allow(0o700);
    }
}
