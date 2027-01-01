//! Starts this same program again.

use std::process::Command;
use std::sync::OnceLock;
use std::time::SystemTime;
use std::{env, fs, io};

/// Tells versions of the program file apart. Its inode does not: cargo copies the
/// file again in every build, even if nothing has changed.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Version {
    modified: SystemTime,
    length: u64,
}

impl Version {
    fn current() -> io::Result<Self> {
        let file = fs::metadata(env::current_exe()?)?;
        Ok(Self {
            modified: file.modified()?,
            length: file.len(),
        })
    }
}

/// The file that this process was started from.
static STARTED_FROM: OnceLock<Option<Version>> = OnceLock::new();

/// Call this before the file can be replaced.
pub fn remember_version() {
    STARTED_FROM.get_or_init(|| Version::current().ok());
}

/// A command that starts this program. Fails if the file has changed meanwhile,
/// because another version may not understand what this one says.
pub fn command() -> io::Result<Command> {
    remember_version();
    let version = Version::current()?;
    if STARTED_FROM.get() != Some(&Some(version)) {
        return Err(io::Error::other(
            "Moss was updated while it was running. Quit it and open it again",
        ));
    }
    in_english()
}

/// This program for plug-ins. Those of Apple call their parameters what they are called in the
/// language that macOS has for the process, and these names go into the shared song and to agents.
pub fn in_english() -> io::Result<Command> {
    let mut command = Command::new(env::current_exe()?);
    if cfg!(target_os = "macos") {
        command.args(["-AppleLanguages", "(en)"]);
        // Otherwise the Qt in some plugins gives this process a Dock icon as soon as their
        // code is loaded, until the main thread is free again.
        command.env("QT_MAC_DISABLE_FOREGROUND_APPLICATION_TRANSFORM", "1");
    }
    Ok(command)
}
