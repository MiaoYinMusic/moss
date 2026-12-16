//! A group and each of its memberships have independent lifetimes. Deleting
//! either end hides the link, so undo can reveal even a concurrent addition.

use std::collections::BTreeSet;

use crate::mixing::GroupGesture;
use crate::value::Birth;
use crate::{ChangeKind, EditError, Editor, Field, ObjectId, TrackId, Value};

impl Editor {
    /// The session owns the local switches and selection. Keep them available
    /// for the duration of a menu command, including nested edits.
    pub fn with_groups<R>(
        &mut self,
        active: bool,
        selection: &BTreeSet<TrackId>,
        gesture: impl FnOnce(&mut Editor) -> R,
    ) -> R {
        let old = self.gesture.replace(GroupGesture {
            active,
            selection: selection.clone(),
            done: Default::default(),
            hits: Default::default(),
            changed: Default::default(),
        });
        let result = gesture(self);
        self.gesture = old;
        result
    }

    pub fn add_group(
        &mut self,
        name: &str,
        colour: u32,
        tracks: &[TrackId],
    ) -> Result<ObjectId, EditError> {
        self.group("New Group", |editor| {
            let id = editor.new_id();
            editor.put(id, Field::BIRTH, Birth::Group);
            editor.put(id, Field::NAME, group_name(name)?);
            editor.put(id, Field::COLOUR, i64::from(colour));
            editor.settle();
            editor.set_group_membership(id, tracks, true)?;
            Ok(id)
        })
    }

    fn change_group(
        &mut self,
        id: ObjectId,
        label: &str,
        field: Field,
        value: impl Into<crate::Value>,
    ) -> Result<(), EditError> {
        self.group(label, |editor| {
            editor.check_group(id)?;
            editor.put(id, field, value);
            Ok(())
        })
    }

    fn check_group(&self, id: ObjectId) -> Result<(), EditError> {
        self.project.group(id).ok_or(EditError::Impossible(
            "this group was deleted. Choose another group",
        ))?;
        Ok(())
    }

    pub fn rename_group(&mut self, id: ObjectId, name: &str) -> Result<(), EditError> {
        self.change_group(id, "Rename Group", Field::NAME, group_name(name)?)
    }

    pub fn set_group_colour(&mut self, id: ObjectId, colour: u32) -> Result<(), EditError> {
        self.group("Change Group Colour", |e| {
            e.check_group(id)?;
            e.put(id, Field::COLOUR, i64::from(colour));
            if e.gesture.as_ref().is_none_or(|g| g.active)
                && e.project
                    .group(id)
                    .is_some_and(|g| g.links(Field::GROUP_COLOUR))
            {
                let members: Vec<_> = e.project.group_members(id).collect();
                for track in members {
                    e.set_track_colour(track, Some(colour))?;
                }
            }
            Ok(())
        })
    }

    pub fn set_group_setting(
        &mut self,
        id: ObjectId,
        setting: Field,
        on: bool,
    ) -> Result<(), EditError> {
        if !(Field::GROUP_VOLUME..=Field::GROUP_AUTOMATION_MODE).contains(&setting) {
            return Err(EditError::Impossible("choose a group setting"));
        }
        self.change_group(id, "Change Group Settings", setting, Value::Flag(on))
    }

    pub fn delete_group(&mut self, id: ObjectId) -> Result<(), EditError> {
        self.change_group(id, "Delete Group", Field::DELETED, true)
    }

    pub fn set_group_membership(
        &mut self,
        group: ObjectId,
        tracks: &[TrackId],
        on: bool,
    ) -> Result<(), EditError> {
        self.group("Change Group Members", |editor| {
            editor.check_group(group)?;
            for &track in tracks {
                editor.find_track(track)?;
                let id = ObjectId::membership(group, track);
                let birth = Value::Birth(Birth::Membership { group, track });
                match editor.document.value(id, Field::BIRTH) {
                    Value::Unset if on => editor.put(id, Field::BIRTH, birth),
                    Value::Unset => continue,
                    existing if existing != &birth => {
                        return Err(EditError::Impossible(
                            "choose a different group for this track",
                        ));
                    }
                    _ => {}
                }
                if editor.document.record(id).is_some_and(|r| r.is_deleted()) == on {
                    editor.put(id, Field::DELETED, !on);
                }
            }
            Ok(())
        })
    }

    /// Keep all fixed faders in one history entry that Cmd-Z skips.
    pub fn group_for_mixer<R>(
        &mut self,
        label: &str,
        edits: impl FnOnce(&mut Self) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        self.edit(ChangeKind::Mixer, label, edits)
    }
}

fn group_name(name: &str) -> Result<&str, EditError> {
    match name.trim() {
        "" => Err(EditError::Impossible("enter a name for the group")),
        name => Ok(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Automated, Clock, Person, PersonId, Project, TrackKind, UndoScope};

    fn open(id: u64) -> Editor {
        let person = Person {
            id: PersonId::from_raw(id.into()),
            name: id.to_string(),
            colour: None,
        };
        Editor::with_session(person, id, Clock::fixed(1000))
    }

    fn exchange(a: &mut Editor, b: &mut Editor) {
        let changes: Vec<_> = a
            .take_outgoing()
            .into_iter()
            .chain(b.take_outgoing())
            .collect();
        let from = a.seen() + 1;
        for editor in [&mut *a, &mut *b] {
            let received = changes
                .iter()
                .map(|c| crate::Change::from_bytes(&c.to_bytes()).unwrap());
            editor.receive((from..).zip(received)).unwrap();
            assert_eq!(editor.project(), &Project::of(editor.document()));
        }
        assert_eq!(a.document(), b.document());
        assert_eq!(a.project(), b.project());
    }

    #[test]
    fn groups_merge_members_switches_and_moves_independently() {
        let (mut a, mut b) = (open(1), open(2));
        let [x, y, z] = ["Kick", "Snare", "Room"]
            .map(|name| a.add_track(TrackKind::Audio, name, None).unwrap());
        let id = a.add_group("Kit", 123, &[]).unwrap();
        exchange(&mut a, &mut b);
        let g = a.project().group(id).unwrap();
        assert!(
            g.links(Field::GROUP_VOLUME)
                && g.links(Field::GROUP_MUTE)
                && g.links(Field::GROUP_REGION_SELECTION)
        );
        assert!(!g.links(Field::GROUP_PAN));
        a.set_group_membership(id, &[x, z], true).unwrap();
        b.set_group_membership(id, &[y, z], true).unwrap();
        a.set_group_setting(id, Field::GROUP_PAN, true).unwrap();
        b.set_group_setting(id, Field::GROUP_MUTE, false).unwrap();
        a.rename_group(id, "Drum kit").unwrap();
        b.rename_group(id, "Drums").unwrap();
        exchange(&mut a, &mut b);
        let g = b.project().group(id).unwrap();
        assert!(g.links(Field::GROUP_PAN) && !g.links(Field::GROUP_MUTE));
        assert!(matches!(g.name.as_str(), "Drums" | "Drum kit"));
        assert_eq!(a.project().group_members(id).collect::<Vec<_>>(), [x, y, z]);
        let rows = a
            .document()
            .objects()
            .filter(|(o, _)| {
                matches!(
                    a.document().value(*o, Field::BIRTH),
                    Value::Birth(Birth::Membership { .. })
                )
            })
            .count();
        assert_eq!(rows, 3);
        a.delete_group(id).unwrap();
        let tracks = b.project().linked_tracks(x, Field::GROUP_VOLUME);
        b.group_for_mixer("Change Volume", |editor| {
            for t in tracks {
                editor.set_volume(t, -3.)?;
            }
            Ok(())
        })
        .unwrap();
        exchange(&mut a, &mut b);
        assert_eq!(b.project().groups_of(z).count(), 0);
        assert!(b.rename_group(id, "Deleted").is_err());
        for t in [x, y, z] {
            assert_eq!(b.project().fixed_value(Automated::Volume(t)), Some(-3.));
        }
        a.undo(UndoScope::Edits).unwrap();
        exchange(&mut a, &mut b);
        assert_eq!(b.project().group_members(id).count(), 3);
    }

    #[test]
    fn groups_follow_the_rules_of_undo_and_go_back() {
        let (mut a, mut b) = (open(1), open(2));
        let [x, y] =
            ["Kick", "Snare"].map(|name| a.add_track(TrackKind::Audio, name, None).unwrap());
        let before = a.history().last().unwrap().id;
        let id = a.add_group("Kit", 123, &[x]).unwrap();
        exchange(&mut a, &mut b);
        let with_group = a.history().last().unwrap().id;
        b.set_group_membership(id, &[y], true).unwrap();
        exchange(&mut a, &mut b);
        // Undoing the group would take away what the other one has added to it.
        assert!(matches!(
            a.undo(UndoScope::Edits),
            Err(EditError::UndoBlocked { .. })
        ));
        b.undo(UndoScope::Edits).unwrap();
        exchange(&mut a, &mut b);
        assert_eq!(a.project().group_members(id).collect::<Vec<_>>(), [x]);
        a.set_group_membership(id, &[x], false).unwrap();
        b.rename_group(id, "Drums").unwrap();
        exchange(&mut a, &mut b);
        a.go_back_to(with_group).unwrap();
        exchange(&mut a, &mut b);
        assert_eq!(b.project().group(id).unwrap().name, "Kit");
        assert_eq!(b.project().group_members(id).collect::<Vec<_>>(), [x]);
        b.go_back_to(before).unwrap();
        exchange(&mut a, &mut b);
        assert_eq!(a.project().groups().count(), 0);
    }

    #[test]
    fn groups_handle_removal_rejoin_and_failure_atomically() {
        let mut a = open(1);
        let x = a.add_track(TrackKind::Audio, "", None).unwrap();
        let g = a.add_group("Kit", 1, &[x]).unwrap();
        let h = a.add_group("Rhythm", 2, &[x]).unwrap();
        assert_eq!(a.project().groups_of(x).count(), 2);
        a.set_group_membership(g, &[x], false).unwrap();
        let before = a.document().clone();
        assert!(
            a.set_group_membership(g, &[x, TrackId::from_raw(42)], true)
                .is_err()
        );
        assert!(a.set_group_setting(h, Field::DELETED, true).is_err());
        assert_eq!(&before, a.document());
        a.set_group_membership(g, &[x], true).unwrap();
        a.delete_tracks(&[x]).unwrap();
        assert_eq!(a.project().group_members(g).count(), 0);
        a.undo(UndoScope::Edits).unwrap();
        assert_eq!(a.project().groups_of(x).count(), 2);
    }
}
