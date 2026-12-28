//! The Moss.app that this process was started from.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs, io, process};

/// Waits until Moss has quit, because two of them cannot use the same profile.
const OPEN_AFTER_EXIT: &str = r#"
pid=$1 app=$2
shift 2
while kill -0 "$pid" 2>/dev/null; do sleep 0.1; done
exec /usr/bin/open -n "$app" --args "$@"
"#;

#[derive(Clone)]
pub struct Bundle(pub PathBuf);

impl Bundle {
    /// `None` if the program is not inside of an app.
    pub fn current() -> Option<Self> {
        let program = env::current_exe().ok()?.canonicalize().ok()?;
        let app = program.ancestors().nth(3)?;
        (program == app.join(super::PROGRAM)).then(|| Self(app.to_owned()))
    }

    /// macOS runs what a browser has downloaded from a read-only copy, until the Finder has moved
    /// it. That copy can be gone when Moss has quit.
    pub fn is_translocated(&self) -> bool {
        let mut parts = self.0.components();
        parts.any(|part| part.as_os_str() == "AppTranslocation")
    }

    /// Why this app cannot be replaced, if so. In English, like all problems here. The window
    /// translates them.
    pub fn obstacle(&self) -> Option<String> {
        if self.is_translocated() {
            return Some(
                n!(
                    "Quit Moss, move it to the Applications folder in the Finder and open it \
                     there. Where it is now, it cannot be updated."
                )
                .0
                .into(),
            );
        }
        let folder = self.0.parent()?;
        // To take the place of a folder, one has to be allowed to write into it.
        [folder, &self.0]
            .into_iter()
            .any(|path| !is_writable(path))
            .then(|| {
                n!(
                    "Moss cannot be updated, because you may not change {folder}. Move Moss to a \
                     folder that belongs to you.",
                    folder = folder.display()
                )
            })
    }

    /// Puts the app `new` in the place of this one, and this one where `new` was.
    /// There is no moment without either.
    pub fn swap_with(&self, new: &Path) -> io::Result<()> {
        match swap(new, &self.0) {
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {}
            result => return result,
        }
        // Only apps on the same disk can change places.
        let near = self.0.with_file_name(".Moss update.app");
        if near.exists() {
            fs::remove_dir_all(&near)?;
        }
        let copied = Command::new("/usr/bin/ditto").args([new, &near]).status()?;
        let result = match copied.success() {
            true => swap(&near, &self.0),
            false => Err(io::Error::other(
                n!("The new version could not be copied").0,
            )),
        };
        let _ = fs::remove_dir_all(near);
        result
    }

    /// Opens this app again once this process has ended.
    pub fn open_after_exit(&self, args: &[OsString]) -> io::Result<()> {
        Command::new("/bin/sh")
            .args(["-c", OPEN_AFTER_EXIT, "moss-restart"])
            .arg(process::id().to_string())
            .arg(&self.0)
            .args(args)
            .current_dir("/")
            .stdin(Stdio::null())
            .spawn()
            .map(drop)
    }
}

/// Only an app of macOS is a [`Bundle`].
#[cfg(windows)]
fn is_writable(_: &Path) -> bool {
    false
}

#[cfg(unix)]
fn is_writable(path: &Path) -> bool {
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: `path` ends in a zero and lives until the call returns.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(target_os = "macos"))]
fn swap(_a: &Path, _b: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(target_os = "macos")]
fn swap(a: &Path, b: &Path) -> io::Result<()> {
    let a = std::ffi::CString::new(a.as_os_str().as_encoded_bytes())?;
    let b = std::ffi::CString::new(b.as_os_str().as_encoded_bytes())?;
    // SAFETY: both end in a zero and live until the call returns.
    let result = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    match result {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}
