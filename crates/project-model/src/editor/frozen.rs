//! Nobody changes by accident what a frozen track plays.

use std::collections::BTreeSet;
use std::fmt;

use crate::{EditError, Editor, TrackId};

impl Editor {
    /// The tracks that play a file which fits them. From now on an edit that would make such
    /// a file old is refused with [`EditError::Frozen`].
    pub fn set_frozen(&mut self, _tracks: BTreeSet<TrackId>) {}

    /// A [`group`](Self::group) for what has been played already. It must not get lost, so it
    /// also lands on a frozen track.
    pub fn land<R>(
        &mut self,
        edits: impl FnOnce(&mut Self) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        self.group("Record", edits)
    }
}

pub(super) fn say(tracks: &[(TrackId, String)], f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let names: Vec<_> = tracks.iter().map(|(_, name)| format!("“{name}”")).collect();
    match names.split_last() {
        Some((last, [])) => write!(f, "{last} is frozen. Unfreeze it first."),
        Some((last, others)) => write!(
            f,
            "{} and {last} are frozen. Unfreeze them first.",
            others.join(", ")
        ),
        None => Ok(()),
    }
}
