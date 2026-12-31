//! The edits: one function per gesture. Here is what they share.
//!
//! Who may change what is checked here and nowhere else. Merging never looks at
//! it, because all computers must merge in the same way.

mod arrangement;
mod audio_files;
mod automation;
mod chords;
mod clips;
mod flex;
mod midi_effects;
mod midi_takes;
mod multitrack_takes;
mod notes;
mod pitch;
pub use pitch::{PITCH_VERSION, PitchEdit, PitchNote, PitchScale, PitchTarget};
mod routing;
pub(crate) mod slots;
mod song;
mod takes;
mod tempo;
mod timing;
mod tracks;

pub use audio_files::FilePlace;
pub use automation::{AutomationPass, RegionAutomation, Standing};
pub use clips::{ClipTarget, NewRecording};
pub use flex::NO_CUT;
pub use midi_takes::{NewMidiTake, NoteCopies, OverlappingMidi, SavedMidiTake, begins_behind};
pub use multitrack_takes::{Apart, OutOfStep, Step};
pub use notes::{NewControl, NewNote, QuantizeOptions, passed_controls};
pub use routing::MAX_SENDS;
pub use song::NewVersion;
pub use takes::{NewTake, NewTakes, OverlappingAudio, Stroke};
pub use timing::{Moves, Retimed, Retiming};

use crate::project::value::Birth;
use crate::{
    Clip, ClipId, EditError, Editor, Field, MAX_TIME, ObjectId, PersonId, Slot, SlotId, Source,
    SourceId, Ticks, Track, TrackId, TrackKind, Value,
};

impl Editor {
    fn audio_path(&self, id: TrackId) -> Result<&Track, EditError> {
        let track = self.find_track(id)?;
        if track.kind == TrackKind::Folder {
            return Err(EditError::WrongKind(
                "choose a subtrack or convert the folder to a summing stack",
            ));
        }
        Ok(track)
    }

    /// Who alone may change the notes of this source: the owner of an instrument
    /// that plays them, if that is not me. Only they can make the new sound.
    pub fn notes_locked_by(&self, source: SourceId) -> Option<PersonId> {
        self.notes_locks(source).next()?.owner
    }

    /// The instruments of others that play these notes. To change them, take over
    /// all of these.
    pub fn instruments_locking(&self, source: SourceId) -> Vec<SlotId> {
        let mut slots: Vec<_> = self.notes_locks(source).map(|slot| slot.id).collect();
        slots.sort_unstable();
        slots.dedup();
        slots
    }

    /// Who alone may change the settings of this plug-in, if that is not me.
    pub fn slot_locked_by(&self, slot: SlotId) -> Option<PersonId> {
        let found = self.project().slot(slot)?;
        let owner = if found.device.midi_effect().is_some() {
            self.project.instrument(found.track)?.owner
        } else {
            found.owner
        };
        owner.filter(|owner| *owner != self.me())
    }

    /// Whether regions here are played by the instruments inside it. Any bus can get some.
    pub(crate) fn is_main_track(&self, track: TrackId) -> bool {
        let track = self.project.track(track);
        track.is_some_and(|track| track.kind == TrackKind::Bus)
    }

    pub(crate) fn has_main_regions(&self) -> bool {
        let mut tracks = self.project.tracks_with_clips();
        tracks.any(|id| self.is_main_track(id))
    }

    /// What keeps me from changing the notes of a source. Once for each region. The notes on a
    /// main track are everybody's, whoever plays an alias of them elsewhere.
    fn notes_locks(&self, source: SourceId) -> impl Iterator<Item = &Slot> {
        let mut locks = Vec::new();
        for clip in self.project.clips().filter(|c| c.source == source) {
            if self.is_main_track(clip.track) {
                locks.clear();
                break;
            }
            let instrument = self.project.instrument(clip.sound_from);
            locks.extend(instrument.filter(|slot| self.is_foreign(slot)));
        }
        locks.into_iter()
    }

    fn is_foreign(&self, slot: &Slot) -> bool {
        slot.owner.is_some_and(|owner| owner != self.me)
    }

    fn locked(&self, slot: &Slot, what: String, advice: &'static str) -> EditError {
        let owner = slot.owner.unwrap_or(self.me);
        EditError::Locked {
            owner,
            owner_name: self.person_name(owner),
            what,
            advice,
        }
    }

    fn check_notes(&self, source: SourceId) -> Result<(), EditError> {
        match self.notes_locks(source).next() {
            Some(slot) => Err(self.notes_locked(slot)),
            None => Ok(()),
        }
    }

    fn notes_locked(&self, slot: &Slot) -> EditError {
        self.locked(
            slot,
            format!("“{}”, which plays these notes,", slot.device.name()),
            "copy the region to an instrument track of your own, or choose Take Over if you \
             have the plug-in",
        )
    }

    /// Fails if the settings of the plug-in are somebody else's.
    fn check_slot(&self, slot: &Slot) -> Result<(), EditError> {
        slot.device.check_supported()?;
        if slot.device.midi_effect().is_some() {
            return self.check_midi_track(slot.track);
        }
        match self.is_foreign(slot) {
            true => Err(self.locked(
                slot,
                format!("“{}”", slot.device.name()),
                "choose Take Over first if you have the plug-in",
            )),
            false => Ok(()),
        }
    }

    /// Everybody may remove a known effect. Only the owner knows what
    /// would be lost by removing an unreadable slot.
    fn check_slot_removal(&self, slot: &Slot) -> Result<(), EditError> {
        if slot.device.needs_update() {
            if self.is_foreign(slot) {
                return Err(self.locked(
                    slot,
                    slot.device.name().into(),
                    "only the owner can remove this slot",
                ));
            }
            return Ok(());
        }
        match slot.device.is_instrument() || slot.device.midi_effect().is_some() {
            true => self.check_slot(slot),
            false => Ok(()),
        }
    }

    // ---- finding things --------------------------------------------------

    fn find_track(&self, id: TrackId) -> Result<&Track, EditError> {
        self.project.track(id).ok_or(EditError::NoSuchTrack(id))
    }

    /// Whether regions with notes can lie there: on an instrument track, or on the main track
    /// of a Summing Stack. What lies there already can move also after the last subtrack has left.
    pub fn check_notes_track(&self, track: &Track) -> Result<(), EditError> {
        let is_main = || {
            track.kind == TrackKind::Bus
                && (!self.project.subtracks(track.id).is_empty()
                    || !self.project.placed_on(track.id).is_empty())
        };
        match crate::change::offers_stack_regions() && is_main() {
            true => Ok(()),
            false => check_kind(track, TrackKind::Instrument),
        }
    }

    fn find_clip(&self, id: ClipId) -> Result<Clip, EditError> {
        let clip = self.project.clip(id);
        clip.cloned().ok_or(EditError::NoSuchClip(id))
    }

    fn find_clips(&self, ids: &[ClipId]) -> Result<Vec<Clip>, EditError> {
        ids.iter().map(|id| self.find_clip(*id)).collect()
    }

    fn find_slot(&self, id: SlotId) -> Result<Slot, EditError> {
        let slot = self.project.slot(id);
        slot.cloned().ok_or(EditError::NoSuchSlot(id))
    }

    fn find_source(&self, id: SourceId) -> Result<&Source, EditError> {
        self.project.source(id).ok_or(EditError::NoSuchSource(id))
    }

    /// How far the edges of a region of audio can go.
    fn find_limits(&self, clip: &Clip) -> Result<(Ticks, Ticks), EditError> {
        let limits = self.project.limits(clip);
        limits.ok_or(EditError::NoSuchSource(clip.source))
    }

    /// Creates what an edit makes of `parents`. Somebody else who does the same at the
    /// same time, with the same `place`, creates the same object. So it is there once.
    fn bear_once(
        &mut self,
        made: Made,
        parents: &[ObjectId],
        place: u64,
        birth: Birth,
    ) -> ObjectId {
        // It was there already if the edit has been undone, which must stay so.
        let id = (0..)
            .map(|again| ObjectId::same_edit(parents, &[made as u64, place], again))
            .find(|id| self.document.record(*id).is_none())
            .expect("there are more numbers than objects");
        self.put(id, Field::BIRTH, birth);
        // Somebody may have made it, too, and undone it. Then either all that they wrote
        // wins or all of this.
        self.put(id, Field::DELETED, Value::Flag(false));
        id
    }

    /// Copies the values of an object, also those that only a newer Moss knows,
    /// except for `skipped`.
    fn copy_values(&mut self, from: ObjectId, to: ObjectId, skipped: &[Field]) {
        let record = self.document.record(from);
        let values: Vec<_> = (record.into_iter())
            .flat_map(|record| record.entries())
            .filter(|(field, entry)| !skipped.contains(field) && entry.value != Value::Unset)
            .map(|(field, entry)| (field, entry.value.clone()))
            .collect();
        for (field, value) in values {
            self.put(to, field, value);
        }
    }
}

/// Which edit made an object, for [`Editor::bear_once`]. Never change the numbers.
#[derive(Clone, Copy)]
enum Made {
    HalfOfRegion = 1,
    PartOfNote = 2,
    Joined = 3,
    Flattened = 4,
    Unpacked = 5,
}

/// What a region that is cut in two at this time of its source has on its right, see
/// [`ObjectId::first_of_same_edit`].
pub(crate) fn half_of(region: ObjectId, cut: Ticks) -> ObjectId {
    let what = [Made::HalfOfRegion as u64, cut as u64];
    ObjectId::same_edit(&[region], &what, 0)
}

fn check_kind(track: &Track, kind: TrackKind) -> Result<(), EditError> {
    match (track.kind, kind) {
        (TrackKind::Audio, TrackKind::Instrument) => Err(EditError::WrongKind(
            "notes need a software instrument track; this is an audio track",
        )),
        (TrackKind::Instrument, TrackKind::Audio) => Err(EditError::WrongKind(
            "audio needs an audio track; this is a software instrument track",
        )),
        (TrackKind::Folder, _) => Err(EditError::WrongKind("choose a subtrack for the region")),
        (TrackKind::Bus | TrackKind::Output, _) => Err(EditError::WrongKind(
            "a bus has no regions; it plays what other tracks send into it",
        )),
        _ => Ok(()),
    }
}

fn check_range(start: Ticks, length: Ticks) -> Result<(), EditError> {
    if length <= 0 {
        return Err(EditError::OutOfRange("a region cannot be empty"));
    }
    if start < 0 {
        return Err(EditError::OutOfRange(
            "a region cannot begin before the start of the project",
        ));
    }
    if start.checked_add(length).is_none_or(|end| end > MAX_TIME) {
        return Err(EditError::OutOfRange(
            "this is beyond the longest time that a project can have",
        ));
    }
    Ok(())
}

fn finite(value: f64) -> Result<f64, EditError> {
    match value.is_finite() {
        true => Ok(value),
        false => Err(EditError::OutOfRange("this is not a number")),
    }
}

/// A name of one line that is not too long.
fn clean_name(name: &str) -> String {
    let letters = name.trim().chars().filter(|c| !c.is_control());
    letters.take(128).collect()
}

/// "Move Region", "Move 3 Regions". Both stand in the code, as the window translates the label.
fn title(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => one.to_owned(),
        _ => many.replace("{n}", &count.to_string()),
    }
}

/// Sort keys for `count` things between two others, with gaps for the next ones.
/// `None` if there is no room left.
fn keys_between(before: Option<i64>, after: Option<i64>, count: usize) -> Option<Vec<i64>> {
    const GAP: i64 = 1 << 32;
    let count = count as i64;
    let (first, gap) = match (before, after) {
        (None, None) => (0, GAP),
        (Some(before), None) => (before.checked_add(GAP)?, GAP),
        (None, Some(after)) => (after.checked_sub(GAP.checked_mul(count)?)?, GAP),
        (Some(before), Some(after)) => {
            let gap = after.checked_sub(before)? / (count + 1);
            (before + gap, gap)
        }
    };
    first.checked_add(gap.checked_mul(count)?)?;
    (gap > 0).then(|| (0..count).map(|i| first + i * gap).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_says_how_many() {
        let label = |count| title(count, "Move Region", "Move {n} Regions");
        assert_eq!(
            [0, 1, 12].map(label),
            ["Move 0 Regions", "Move Region", "Move 12 Regions"]
        );
    }

    #[test]
    fn sort_keys_lie_between_their_neighbours() {
        assert_eq!(keys_between(None, None, 2), Some(vec![0, 1 << 32]));
        assert_eq!(keys_between(Some(0), Some(30), 2), Some(vec![10, 20]));
        assert_eq!(keys_between(Some(7), Some(8), 1), None);
        assert_eq!(keys_between(Some(8), Some(7), 1), None);
        assert_eq!(keys_between(Some(i64::MAX), None, 1), None);
        let first = keys_between(None, Some(5), 2).unwrap();
        assert!(first[0] < first[1] && first[1] < 5);
    }
}
