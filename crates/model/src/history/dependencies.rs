//! What later music depends on even when none of its own fields change.

use super::*;
use crate::{Note, SongSection, Ticks};

fn place(sections: &[SongSection], tick: Ticks) -> (Option<crate::SongSectionId>, Ticks) {
    let i = sections.partition_point(|s| s.start + s.length <= tick);
    match sections.get(i) {
        Some(s) => (Some(s.id), tick - s.start),
        None => (
            None,
            tick - sections.last().map_or(0, |s| s.start + s.length),
        ),
    }
}

fn plays(zone: &crate::Zone, n: &Note) -> bool {
    (zone.keys.0..=zone.keys.1).contains(&n.key)
        && (zone.velocities.0..=zone.velocities.1).contains(&n.velocity)
}

impl Editor {
    /// Whether undoing this step moves music with the sections. One that was added at the
    /// end, split or resized is only another frame around the same music.
    fn moves_with_sections(
        &self,
        step: ChangeId,
        old: &[SongSection],
        new: &[SongSection],
    ) -> bool {
        let Some(step) = self.history.step(step) else {
            return false;
        };
        let born = step.born();
        let writes = step.change.writes.iter().filter(|w| {
            let is_section = matches!(self.birth(w.object), Some(Birth::SongSection { .. }));
            is_section && !born.contains(&w.object)
        });
        let fields: HashSet<_> = writes.map(|w| w.field).collect();
        if fields.contains(&Field::ORDER) || fields.contains(&Field::DELETED) {
            return true;
        }
        // A copy pushes away what comes after it.
        let is_pushed = |s: &SongSection| {
            let now = new.iter().find(|now| now.id == s.id);
            now.is_some_and(|now| now.start != s.start)
        };
        !fields.contains(&Field::LEFT)
            && !fields.contains(&Field::RIGHT)
            && old.iter().any(is_pushed)
    }

    /// Later music has to stay in its part of the arrangement, and needs the instrument
    /// and the sample zones that it was written for.
    pub(super) fn check_destinations(
        &self,
        before: &Project,
        later: &LaterWrites,
        step: ChangeId,
    ) -> Result<(), EditError> {
        let after = &self.project;
        let (old, new) = (before.song_sections(), after.song_sections());
        let is_elsewhere = |tick| place(old, tick) != place(new, tick);
        let moves = old != new && self.moves_with_sections(step, old, new);
        let conflict = |who, object| {
            let field = match later.keys.contains(&object) {
                true => Field::KEY_SIGNATURE,
                false => Field::SIGNATURE,
            };
            let what = self.describe_field(object, field);
            self.blocked(
                Some(who),
                format!("has placed {what} in that part of the arrangement"),
            )
        };

        if old != new {
            for (&object, &who) in &later.objects {
                let tick = match self.birth(object) {
                    Some(Birth::SongSection { .. }) => {
                        old.iter().find(|s| s.id.0 == object).map(|s| s.start)
                    }
                    _ if !moves => None,
                    Some(Birth::Marker { tick, .. } | Birth::Point { tick, .. }) => {
                        let record = self.document.record(object).filter(|r| !r.is_deleted());
                        record.map(|r| r.integer(Field::START).unwrap_or(*tick))
                    }
                    _ => object.as_signature(),
                };
                if tick.is_some_and(is_elsewhere) {
                    return Err(conflict(who, object));
                }
            }
        }
        // A border in the middle of something long can also go to another place.
        let is_torn = |from, to| {
            let mut borders = old.iter().chain(new).map(|s| s.start);
            is_elsewhere(from)
                || borders.any(|border| border > from && border < to && is_elsewhere(border))
        };
        for chord in before.chords().iter().filter(|_| moves) {
            if let Some(&who) = later.objects.get(&chord.id.0)
                && is_torn(chord.start, chord.end())
            {
                return Err(conflict(who, chord.id.0));
            }
        }
        for clip in before.clips() {
            let placed = later.objects.get(&clip.id.0).copied();
            if let Some(who) = placed
                && moves
                && is_torn(clip.start, clip.repeats_until)
            {
                return Err(conflict(who, clip.id.0));
            }
            // A region can be played by the instrument of another track.
            let instrument = |p: &Project| p.instrument(clip.sound_from).map(|slot| slot.id);
            let Some(played_by) = instrument(before).filter(|_| clip.kind == TrackKind::Instrument)
            else {
                continue;
            };
            let lost = instrument(after) != Some(played_by);
            let zones: Vec<_> = (before.zones(played_by))
                .filter(|(id, zone)| after.zone(*id).is_none_or(|(_, z)| z != *zone))
                .collect();
            if !lost && zones.is_empty() {
                continue;
            }
            let silences = |note: &Note| {
                lost || zones.iter().any(|(id, zone)| {
                    plays(zone, note) && after.zone(*id).is_none_or(|(_, z)| !plays(z, note))
                })
            };
            // All notes of a new region are new there.
            let placed = placed.filter(|_| later.placed.contains(&clip.id));
            let notes = before.notes(clip.source);
            let who = (notes.iter().filter(|note| silences(note)))
                .find_map(|note| later.objects.get(&note.id.0).copied().or(placed));
            if let Some(who) = who {
                let target = if lost { "instrument" } else { "sample zone" };
                return Err(self.blocked(
                    Some(who),
                    format!(
                        "has written notes in {} for that {target}",
                        self.describe(clip.id.0)
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Regions that stay as long as they are after the undo of these changes, because
    /// later notes reach that far.
    pub fn kept_edges(&self, ids: &[ChangeId]) -> BTreeSet<ClipId> {
        let Some(&first) = ids.iter().min() else {
            return BTreeSet::new();
        };
        let is_later = |object: ObjectId| {
            let record = self.document.record(object);
            record.is_some_and(|r| r.entries().any(|(_, entry)| entry.origin > first))
        };
        let writes = ids
            .iter()
            .filter_map(|id| self.history.step(*id))
            .flat_map(|s| &s.change.writes);
        writes
            .filter(|w| w.field == Field::RIGHT)
            .filter_map(|w| self.project.clip(ClipId(w.object)))
            .filter(|c| c.kind == TrackKind::Instrument && c.is_open_ended && c.pinned.is_none())
            .filter(|c| {
                let record = self.document.record(c.source.0);
                let length = record.and_then(|r| r.integer(Field::LENGTH));
                let notes = self.project.notes(c.source);
                length.is_some_and(|length| {
                    notes
                        .iter()
                        .any(|note| note.end() > length && is_later(note.id.0))
                })
            })
            .map(|c| c.id)
            .collect()
    }
}
