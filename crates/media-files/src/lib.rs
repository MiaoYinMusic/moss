//! Audio files and waveform overviews. Decode, record and export on worker
//! threads. The audio callback can read the shared samples in a loaded Sound.

#[cfg_attr(not(target_os = "macos"), path = "decode_audio_linux.rs")]
mod decode_audio;
mod file_store;
#[path = "../../file_sync.rs"]
mod file_sync;
pub mod midi_file;
mod peaks;
mod record_and_export;
mod resample;
#[cfg_attr(not(target_os = "macos"), path = "write_m4a_elsewhere.rs")]
mod write_m4a;

pub use decode_audio::{
    CANNOT_READ, Sound, file_facts, preview_frames, preview_peaks, read_chunks,
};
pub use file_store::{Hash, Store};
pub use peaks::{Channel, Peaks};
pub use record_and_export::{
    Format, LoopInfo, Recorder, write_wav, write_wav_with, write_wav_with_progress,
};
pub use resample::to_44100;
pub use write_m4a::write_m4a;

/// Whether [`write_m4a`] works here. The encoder belongs to macOS.
pub const WRITES_M4A: bool = cfg!(target_os = "macos");
pub const M4A_NOT_WRITTEN: &str = "Cannot write the M4A file. Check the free space, or choose WAV.";

use std::fmt;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The file before conversion to the project's sample rate and channels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FileFacts {
    pub kind: &'static str,
    pub sample_rate: f64,
    pub bits: Option<u32>,
    pub channels: u32,
    pub bytes: u64,
}

#[derive(Debug)]
pub enum MediaError {
    Cancelled,
    Io(io::Error),
    Invalid(&'static str),
    Decode { reason: &'static str, status: i32 },
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Audio import cancelled."),
            Self::Io(error) => write!(f, "Media file error: {error}"),
            Self::Invalid(reason) => f.write_str(reason),
            // A sentence of its own, so that the window finds the translation of each.
            Self::Decode { reason, status } => {
                write!(
                    f,
                    "{reason} {}",
                    format_args!("AudioToolbox reported error {status}")
                )
            }
        }
    }
}

impl std::error::Error for MediaError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for MediaError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn check_rate(rate: f64) -> Result<(), MediaError> {
    if !rate.is_finite() || rate < 1.0 {
        return Err(MediaError::Invalid("Choose a positive sample rate in Hz."));
    }
    Ok(())
}

// Write beside the destination so publication never crosses a filesystem.
// A crashed writer can leave a hidden file. Never reuse or unlink its name.
struct Pending {
    path: PathBuf,
    file: File,
}

impl Pending {
    fn new(dir: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!(".moss-{}-{id}.tmp", std::process::id()));
            match File::create_new(&path) {
                Ok(file) => return Ok(Self { path, file }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn publish(mut self, path: &Path) -> io::Result<()> {
        // Windows refuses it while a virus scanner looks at one of the two. Give that a second.
        // These are ERROR_ACCESS_DENIED and ERROR_SHARING_VIOLATION.
        let is_open = |error: &io::Error| matches!(error.raw_os_error(), Some(5 | 32));
        let until = Instant::now() + Duration::from_secs(1);
        while let Err(error) = fs::rename(&self.path, path) {
            if !cfg!(windows) || !is_open(&error) || Instant::now() >= until {
                return Err(error);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.path.clear();
        Ok(())
    }

    fn check_absent(path: &Path) -> io::Result<()> {
        match path.symlink_metadata() {
            Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn publish_new(self, path: &Path) -> io::Result<()> {
        match fs::hard_link(&self.path, path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(error),
            Err(_) => {
                // Some removable volumes have no hard links. As with audio export,
                // check again just before renaming the complete file.
                static RENAMING: std::sync::Mutex<()> = std::sync::Mutex::new(());
                let _renaming = RENAMING.lock().unwrap();
                Self::check_absent(path)?;
                self.publish(path)
            }
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests;
