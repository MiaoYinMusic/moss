//! What somebody who works at the same time has to know about a change.

use super::*;

impl Editor {
    /// The same change order as history_writes, even for work received out of order.
    /// Only reconstruct projects on an explicit request for historical contents.
    /// What others did between several of these changes is in both.
    pub fn projects_around(&self, ids: &[ChangeId]) -> Option<(Project, Project)> {
        let last = ids.iter().max()?;
        let until = self.history.steps.iter().map(|step| &step.change);
        let (own, others): (Vec<_>, Vec<_>) =
            (until.filter(|c| c.id <= *last)).partition(|c| ids.contains(&c.id));
        let mut at = Document::default();
        others.into_iter().for_each(|change| at.merge(change));
        let before = Project::of(&at);
        own.into_iter().for_each(|change| at.merge(change));
        Some((before, Project::of(&at)))
    }

    /// How many changes have arrived here. Those of others count from when they came, and
    /// not from when they were made.
    pub fn history_len(&self) -> usize {
        self.history.steps.len()
    }

    /// What was changed after the first `start` changes had arrived, without what nobody
    /// did by hand.
    pub fn changes_since(&self, start: usize) -> impl DoubleEndedIterator<Item = &Change> {
        let steps = self.history.steps.get(start..).unwrap_or_default();
        (steps.iter().map(|step| &step.change))
            .filter(|change| change.kind != ChangeKind::Automatic && !change.is_empty())
    }

    /// Which of these steps do not count now, because they are undone or Go Back has left them
    /// behind. An undo or a redo that it has left behind counts as little. Reads the whole history:
    /// ask after a change, not in every frame.
    pub fn not_in_the_song(&self, mut steps: BTreeSet<ChangeId>) -> BTreeSet<ChangeId> {
        let mut left = HashSet::new();
        let undone = loop {
            let undone = self.history.undone_without(&left);
            // The undo of a Go Back can be left behind, too, and then that one counts again. Only
            // later steps decide about a Go Back, so each turn settles one more from the end.
            let now = self.history.left_by_go_back(&undone);
            if now == left {
                break undone;
            }
            left = now;
        };
        steps.retain(|id| undone.is_whole(*id) || left.contains(id));
        steps
    }

    /// The step that has put a knob where the song has it. `None` if nobody has ever set it.
    pub fn knob_set_by(&self, slot: SlotId, knob: u16) -> Option<ChangeId> {
        let entry = self.document.entry(slot.0, Field::parameter(knob)?)?;
        Some(entry.origin)
    }

    /// The original edits that an undo or redo affects.
    pub fn edits_of(&self, change: &Change) -> &[ChangeId] {
        self.history.edits_of(change)
    }

    /// Not by somebody else, and not by the same person on another computer.
    pub fn is_from_here(&self, change: &Change) -> bool {
        change.writing_session() == self.session
    }

    /// Nobody, if it is still there.
    pub fn deleted_by(&self, object: ObjectId) -> Option<&Author> {
        let entry = self.document.entry(object, Field::DELETED)?;
        let step = self.history.step(entry.stamp)?;
        (entry.value == Value::Flag(true)).then_some(&step.change.author)
    }

    /// The tracks, regions and other things that a change wrote to, as they are placed
    /// now. [`Self::history_writes`] says it as it was then, and goes through the whole
    /// history for that.
    pub fn touched_by(&self, change: &Change) -> BTreeSet<HistoryObject> {
        self.things(
            change
                .writes
                .iter()
                .map(|write| (write.object, write.field)),
        )
    }

    /// Objects by the track or the region that they are in, or else by themselves.
    pub(crate) fn things(
        &self,
        written: impl IntoIterator<Item = (ObjectId, Field)>,
    ) -> BTreeSet<HistoryObject> {
        use HistoryObject as H;
        let strip = |slot: ObjectId| match self.document.value(slot, Field::STRIP) {
            Value::Strip(track, _) => Some(H::Track(*track)),
            _ => None,
        };
        let sender = |send: ObjectId| match self.birth(send) {
            Some(Birth::Send { track, .. }) => Some(H::Track(*track)),
            _ => None,
        };
        let mut things = BTreeSet::new();
        // What a region plays.
        let mut played = HashSet::new();
        for (id, field) in written {
            let Some(birth) = self.birth(id) else {
                things.extend(match id.as_signature() {
                    Some(tick) if field == Field::KEY_SIGNATURE => Some(H::Key(tick)),
                    Some(tick) => Some(H::Signature(tick)),
                    None if id == ObjectId::PROJECT => Some(H::Project),
                    None if id == TrackId::OUTPUT.0 => Some(H::Track(TrackId::OUTPUT)),
                    None => None,
                });
                continue;
            };
            things.extend(match birth {
                Birth::Track(_) => Some(H::Track(TrackId(id))),
                Birth::Clip => Some(H::Region(ClipId(id))),
                Birth::Slot(_) => strip(id),
                Birth::Zone(slot) => strip(slot.0),
                Birth::Send { .. } => sender(id),
                Birth::Membership { track, .. } => Some(H::Track(*track)),
                Birth::Group => Some(H::Group(id)),
                Birth::Marker { .. } => Some(H::Marker(crate::MarkerId(id))),
                Birth::SongSection { .. } => Some(H::Section(crate::SongSectionId(id))),
                Birth::Chord { .. } => Some(H::Chord(crate::ChordId(id))),
                Birth::Point { of, .. } => match *of {
                    Automated::Tempo => Some(H::Tempo(None)),
                    Automated::Volume(track) | Automated::Pan(track) | Automated::Mute(track) => {
                        Some(H::Track(track))
                    }
                    Automated::Level(send) => sender(send.0),
                    Automated::Knob(slot, _) | Automated::Parameter(slot, _) => strip(slot.0),
                },
                _ => None,
            });
            played.extend(self.music_of(id));
        }
        if !played.is_empty() {
            let folder = |clip: &crate::Clip| clip.chosen.map(|chosen| chosen.folder.0);
            // Each part of a comp has a recording of its own.
            let takes = |clip: &crate::Clip| {
                let folder = self.project.takes_of(clip);
                folder.is_some_and(|it| it.takes.iter().any(|t| played.contains(&t.source.0)))
            };
            let plays = |clip: &&crate::Clip| {
                played.contains(&clip.source.0)
                    || folder(clip).is_some_and(|folder| played.contains(&folder))
                    || takes(clip)
            };
            things.extend(self.project.clips().filter(plays).map(|c| H::Region(c.id)));
        }
        things
    }

    /// The source or the take folder to which a note, a take and the like belong.
    pub(super) fn music_of(&self, id: ObjectId) -> Option<ObjectId> {
        match self.birth(id)? {
            Birth::Note { source, .. }
            | Birth::Control { source, .. }
            | Birth::PitchNote { source, .. }
            | Birth::FlexMarker { source, .. } => Some(source.0),
            Birth::Take { folder } | Birth::Comp { folder } => Some(folder.0),
            Birth::CompPart { comp, .. } => folder_of(comp.0, &self.document).map(|f| f.0),
            Birth::Midi { .. } | Birth::Recording(_) | Birth::TakeFolder { .. } => Some(id),
            _ => None,
        }
    }
}
