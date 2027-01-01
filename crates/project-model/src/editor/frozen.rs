//! Nobody changes by accident what a frozen track plays.

use std::collections::BTreeSet;
use std::fmt;

use crate::change::Write;
use crate::project::value::Birth;
use crate::{
    Automated, ChangeKind, EditError, Editor, Field, HistoryObject, SlotId, TrackId, Value,
};

/// The tracks that have a file. Which these are belongs to one copy of the project, so the
/// session says it.
#[derive(Default)]
pub(super) struct Frozen {
    /// They play it, and it fits them.
    now: BTreeSet<TrackId>,
    /// It does not fit them any more.
    before: BTreeSet<TrackId>,
    /// Those of them that somebody here has edited since.
    edited: BTreeSet<TrackId>,
}

impl Editor {
    /// The tracks that play a file which fits them. From now on an edit that would make such
    /// a file old is refused with [`EditError::Frozen`].
    pub fn set_frozen(&mut self, tracks: BTreeSet<TrackId>) {
        self.frozen.now = tracks;
    }

    pub fn is_frozen(&self, track: TrackId) -> bool {
        self.frozen.now.contains(&track)
    }

    /// For what is more than an edit: refused with the same words before anything has begun.
    pub fn check_not_frozen(
        &self,
        tracks: impl IntoIterator<Item = TrackId>,
    ) -> Result<(), EditError> {
        let tracks: BTreeSet<_> = tracks
            .into_iter()
            .filter(|id| self.is_frozen(*id))
            .collect();
        let named = tracks.into_iter().filter_map(|id| {
            let track = self.project.track(id)?;
            Some((id, track.name.clone()))
        });
        let named: Vec<_> = named.collect();
        match named.is_empty() {
            true => Ok(()),
            false => Err(EditError::Frozen(named)),
        }
    }

    /// The tracks with a file that does not fit them any more. See [`Self::take_edited`].
    pub fn set_changed_since_freeze(&mut self, tracks: BTreeSet<TrackId>) {
        self.frozen.before = tracks;
    }

    /// Those of them on which an own edit has changed what they play since the last call.
    pub fn take_edited(&mut self) -> BTreeSet<TrackId> {
        std::mem::take(&mut self.frozen.edited)
    }

    /// A [`group`](Self::group) for what has been played already. It must not get lost, so it
    /// also lands on a frozen track.
    pub fn land<R>(
        &mut self,
        edits: impl FnOnce(&mut Self) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        let (frozen, objects) = (std::mem::take(&mut self.frozen.now), self.objects);
        let result = self.group("Record", edits);
        self.frozen.now = frozen;
        if result.is_err() {
            // A full disk can refuse the same recording for hours.
            self.objects = objects;
        }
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
        let Frozen { now, before, .. } = &self.frozen;
        let has_none = now.is_empty() && before.is_empty();
        if has_none || draft.stale.is_empty() || !is_by_hand {
            return;
        }
        let shown = draft.change.writes.len() - draft.stale.len();
        let mut touched = self.strips_of(&draft.change.writes[shown..]);
        touched.retain(|id| self.is_to_note(*id));
        let keys = touched.into_iter();
        let keys: Vec<_> = keys
            .map(|id| (id, self.project.freeze_key_of(id)))
            .collect();
        if let Some(draft) = &mut self.draft {
            draft.frozen.extend(keys);
        }
    }

    /// Whether this track has a file, and the edit has not written to it yet.
    pub(crate) fn is_to_note(&self, track: TrackId) -> bool {
        let Frozen { now, before, .. } = &self.frozen;
        let has_file = now.contains(&track) || before.contains(&track);
        let draft = self.draft.as_ref();
        has_file && !draft.is_some_and(|draft| draft.frozen.contains_key(&track))
    }

    /// Whether the edit that ends here leaves the frozen tracks as they were. One that is
    /// gone does not need its file any more. Returns those that it has changed.
    pub(super) fn check_frozen(&self) -> Result<BTreeSet<TrackId>, EditError> {
        let Some(draft) = &self.draft else {
            return Ok(BTreeSet::new());
        };
        let changed = draft.frozen.iter().filter_map(|(&id, before)| {
            self.project.track(id)?;
            (self.project.freeze_key_of(id) != *before).then_some(id)
        });
        let changed: BTreeSet<_> = changed.collect();
        self.check_not_frozen(changed.iter().copied())?;
        Ok(changed)
    }

    pub(super) fn note_edited(&mut self, tracks: BTreeSet<TrackId>) {
        self.frozen.edited.extend(tracks);
    }

    /// Whether one of the instruments inside this main track [is to note](Self::is_to_note).
    pub(crate) fn has_player_to_note(&self, main: TrackId) -> bool {
        let Frozen { now, before, .. } = &self.frozen;
        let has_any = !now.is_empty() || !before.is_empty();
        has_any && self.project.players(main).any(|id| self.is_to_note(id))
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
        let mut strips: BTreeSet<_> = things.chain(new).chain(old).collect();

        let is_on_main = |write: &Write| match &write.value {
            Value::Placement(placement) => self.is_main_track(placement.track),
            _ => false,
        };
        if self.has_main_regions() || writes.iter().any(is_on_main) {
            let players: Vec<_> = { strips.iter() }
                .flat_map(|&id| self.project.players(id))
                .collect();
            strips.extend(players);
            // What is inside a track goes along when it moves, and then hears other main tracks.
            let moved = { writes.iter() }
                .filter(|write| matches!(write.field, Field::STACK | Field::DELETED))
                .map(|write| TrackId(write.object))
                .filter(|&id| self.project.track(id).is_some());
            strips.extend(moved.flat_map(|id| {
                let inside = self.project.descendants(id);
                std::iter::once(id).chain(inside)
            }));
        }
        strips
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
