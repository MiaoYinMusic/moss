//! Nobody changes by accident what a frozen track plays.

use std::collections::BTreeSet;
use std::fmt;

use crate::change::Write;
use crate::project::value::Birth;
use crate::{
    Automated, ChangeKind, EditError, Editor, Field, HistoryObject, SlotId, TrackId, Value,
};

impl Editor {
    /// The tracks that play a file which fits them. From now on an edit that would make such
    /// a file old is refused with [`EditError::Frozen`].
    pub fn set_frozen(&mut self, tracks: BTreeSet<TrackId>) {
        self.frozen = tracks;
    }

    /// A [`group`](Self::group) for what has been played already. It must not get lost, so it
    /// also lands on a frozen track.
    pub fn land<R>(
        &mut self,
        edits: impl FnOnce(&mut Self) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        let frozen = std::mem::take(&mut self.frozen);
        let result = self.group("Record", edits);
        self.frozen = frozen;
        result
    }

    /// Before the project shows what was written last: remembers what the frozen tracks play
    /// that it was written to. That costs nothing as long as nobody touches them.
    pub(super) fn note_frozen(&mut self) {
        let Some(draft) = &self.draft else { return };
        let is_by_hand = matches!(
            draft.change.kind,
            ChangeKind::Edit | ChangeKind::Mixer | ChangeKind::Plugin
        );
        if self.frozen.is_empty() || draft.stale.is_empty() || !is_by_hand {
            return;
        }
        let shown = draft.change.writes.len() - draft.stale.len();
        let mut touched = self.strips_of(&draft.change.writes[shown..]);
        touched.retain(|id| self.frozen.contains(id) && !draft.frozen.contains_key(id));
        let keys = touched.into_iter();
        let keys: Vec<_> = keys
            .map(|id| (id, self.project.freeze_key_of(id)))
            .collect();
        if let Some(draft) = &mut self.draft {
            draft.frozen.extend(keys);
        }
    }

    /// Whether the edit that ends here leaves the frozen tracks as they were. One that is
    /// gone does not need its file any more.
    pub(super) fn check_frozen(&self) -> Result<(), EditError> {
        let Some(draft) = &self.draft else {
            return Ok(());
        };
        let changed = draft.frozen.iter().filter_map(|(&id, before)| {
            let track = self.project.track(id)?;
            (self.project.freeze_key_of(id) != *before).then(|| (id, track.name.clone()))
        });
        let changed: Vec<_> = changed.collect();
        match changed.is_empty() {
            true => Ok(()),
            false => Err(EditError::Frozen(changed)),
        }
    }

    /// The tracks on whose regions, instruments and inserts this was written, where these
    /// were and where they are now. Tempo and loops can change a track without that.
    fn strips_of(&self, writes: &[Write]) -> BTreeSet<TrackId> {
        let inside = writes.iter().filter(|write| !self.is_behind_inserts(write));
        let things = self.things(inside.map(|write| (write.object, write.field)));
        let things = things.into_iter().filter_map(|thing| match thing {
            HistoryObject::Track(id) => Some(id),
            HistoryObject::Region(id) => Some(self.project.clip(id)?.track),
            _ => None,
        });
        let new = writes.iter().filter_map(|write| match &write.value {
            Value::Placement(placement) => Some(placement.track),
            Value::Strip(track, _) => Some(*track),
            _ => None,
        });
        let old = writes.iter().filter_map(|write| {
            let slot = self.project.slot(SlotId(write.object))?;
            Some(slot.track)
        });
        things.chain(new).chain(old).collect()
    }

    /// The fader and everything after it stays live. So it does not matter if the same
    /// gesture also changes the tempo.
    fn is_behind_inserts(&self, write: &Write) -> bool {
        match self.birth(write.object) {
            Some(Birth::Track(_)) => {
                !matches!(write.field, Field::FLEX | Field::IGNORES_AUTOMATION)
            }
            Some(Birth::Point { of, .. }) => matches!(
                of,
                Automated::Volume(_) | Automated::Pan(_) | Automated::Mute(_) | Automated::Level(_)
            ),
            Some(Birth::Send { .. }) => true,
            _ => false,
        }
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
