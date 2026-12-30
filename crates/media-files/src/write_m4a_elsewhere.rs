//! There is no AAC encoder outside macOS.

use std::path::Path;

use crate::MediaError;

pub fn write_m4a(_: &Path, _: &[f32], _: f64, _: impl Fn(f32) -> bool) -> Result<(), MediaError> {
    Err(MediaError::Invalid(
        "M4A files can only be written on a Mac.",
    ))
}
