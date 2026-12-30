//! Audio files can't be decoded on Linux and Windows yet. Callers see an invalid file, and
//! [`CANNOT_READ`] tells that from a damaged one.

use std::path::Path;
use std::sync::Arc;

use crate::{FileFacts, MediaError, Peaks};

const REASON: &str = match cfg!(windows) {
    true => "Audio files can't be read on Windows yet.",
    false => "Audio files can't be read on Linux yet.",
};
/// Why no audio file can be read on this system, if that is so.
pub const CANNOT_READ: Option<&str> = Some(REASON);
const UNAVAILABLE: MediaError = MediaError::Invalid(REASON);

#[derive(Clone, Debug)]
pub struct Sound {
    /// Interleaved left, right at the requested sample rate.
    pub samples: Arc<[f32]>,
    pub sample_rate: f64,
    pub peaks: Arc<Peaks>,
}

impl Sound {
    pub fn load(
        _path: impl AsRef<Path>,
        _sample_rate: f64,
        _progress: impl FnMut(f64) -> bool,
    ) -> Result<Self, MediaError> {
        Err(UNAVAILABLE)
    }
}

pub fn read_chunks(
    _path: impl AsRef<Path>,
    _sample_rate: f64,
    _consume: impl FnMut(&[f32], f64) -> bool,
) -> Result<(), MediaError> {
    Err(UNAVAILABLE)
}

pub fn file_facts(_: &Path) -> Result<FileFacts, MediaError> {
    Err(UNAVAILABLE)
}

pub fn preview_frames(_: &Path, _: f64) -> Result<Option<usize>, MediaError> {
    Err(UNAVAILABLE)
}
pub fn preview_peaks(_: &Path, _: f64, _: impl Fn() -> bool) -> Result<Peaks, MediaError> {
    Err(UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_refuses_every_file() {
        let result = Sound::load("song.wav", 48_000., |_| true);
        assert!(matches!(result, Err(MediaError::Invalid(REASON))));
    }

    #[test]
    fn read_chunks_refuses_every_file() {
        let mut chunks = 0;
        let result = read_chunks("song.wav", 48_000., |_, _| {
            chunks += 1;
            true
        });
        assert!(matches!(result, Err(MediaError::Invalid(REASON))));
        assert_eq!(chunks, 0);
    }
}
