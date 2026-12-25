//! Whether the file of a frozen track still sounds like the track.

use crate::{Project, TrackId};

/// What a track plays in front of its fader, as two hashes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreezeKey {
    /// What lies on the track: its regions as they are heard, its instrument and its inserts.
    pub(crate) own: [u8; 32],
    /// What it follows: the tempo and the time signatures.
    pub(crate) around: [u8; 32],
}

impl Project {
    /// `None` if this track cannot be frozen.
    pub fn freeze_key(&self, _track: TrackId) -> Option<FreezeKey> {
        None
    }
}
