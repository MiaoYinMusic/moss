//! What later music depends on even when none of its own fields change.

use super::*;
use crate::{Clip, Note, SongSection, Ticks};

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
    pub(super) fn check_destinations(
        &self,
        before: &Project,
        later: &LaterWrites,
    ) -> Result<(), EditError> {
        let after = &self.project;
        let (old, new) = (before.song_sections(), after.song_sections());
        let arranged = old != new;
        let moved = |tick| arranged && place(old, tick) != place(new, tick);
        let conflict = |who, object| {
            self.blocked(
                Some(who),
                format!(
                    "has placed {} in that part of the arrangement",
                    self.describe(object)
                ),
            )
        };

        if arranged {
            for (&object, &who) in &later.objects {
                let tick = match self.birth(object) {
                    Some(Birth::Marker { tick, .. } | Birth::Point { tick, .. }) => {
                        let Some(record) = self.document.record(object).filter(|r| !r.is_deleted())
                        else {
                            continue;
                        };
                        Some(record.integer(Field::START).unwrap_or(*tick))
                    }
                    Some(Birth::SongSection { .. }) => {
                        old.iter().find(|s| s.id.0 == object).map(|s| s.start)
                    }
                    _ => object.as_signature(),
                };
                if tick.is_some_and(moved) {
                    return Err(conflict(who, object));
                }
            }
        }
        for clip in before.clips() {
            let placed = later.objects.get(&clip.id.0).copied();
            if let Some(who) = placed
                && arranged
                && (moved(clip.start)
                    || old.iter().chain(new).any(|s| {
                        s.start > clip.start && s.start < clip.repeats_until && moved(s.start)
                    }))
            {
                return Err(conflict(who, clip.id.0));
            }
            if clip.kind != TrackKind::Instrument {
                continue;
            }
            let instrument = before.instrument(clip.track).map(|slot| slot.id);
            let lost = instrument.is_some()
                && instrument != after.instrument(clip.track).map(|slot| slot.id);
            let zones = instrument
                .into_iter()
                .flat_map(|id| before.zones(id))
                .filter(|(id, zone)| after.zone(*id).is_none_or(|(_, z)| z != *zone))
                .collect::<Vec<_>>();
            if !arranged && !lost && zones.is_empty() {
                continue;
            }
            for note in before.notes(clip.source).iter() {
                let Some(who) = later
                    .objects
                    .get(&note.id.0)
                    .copied()
                    .or_else(|| placed.filter(|_| later.placed.contains(&clip.id)))
                else {
                    continue;
                };
                if arranged && note_passes(clip, note).any(|(from, _)| moved(from)) {
                    return Err(conflict(who, clip.id.0));
                }
                if !lost
                    && !zones.iter().any(|(id, z)| {
                        plays(z, note) && after.zone(*id).is_none_or(|(_, z)| !plays(z, note))
                    })
                {
                    continue;
                }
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

    /// An open MIDI edge follows the last note, even if undo restored a shorter source length.
    pub fn kept_edges(&self, ids: &[ChangeId]) -> BTreeSet<ClipId> {
        let writes = ids
            .iter()
            .filter_map(|id| self.history.step(*id))
            .flat_map(|s| &s.change.writes);
        writes
            .filter(|w| w.field == Field::RIGHT)
            .filter_map(|w| self.project.clip(ClipId(w.object)))
            .filter(|c: &&Clip| {
                c.kind == TrackKind::Instrument && c.is_open_ended && c.pinned.is_none()
            })
            .filter(|c| {
                self.document
                    .record(c.source.0)
                    .and_then(|r| r.integer(Field::LENGTH))
                    .is_some_and(|length| length < c.source_end)
            })
            .map(|c| c.id)
            .collect()
    }
}
