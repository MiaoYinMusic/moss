use std::collections::BTreeSet;

use super::title;
use crate::value::Birth;
use crate::{
    ChangeKind, ControlId, ControlKind, EditError, Editor, Field, MAX_TIME, Note, NoteId, SourceId,
    Ticks,
};

/// A note to be added. Times are in time of the source; only
/// [`Editor::record_midi`] takes them in time of the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewNote {
    pub start: Ticks,
    pub length: Ticks,
    /// 0..=127
    pub key: u8,
    /// 1..=127
    pub velocity: u8,
}

/// A controller event to be added, with its time as in [`NewNote`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewControl {
    pub tick: Ticks,
    pub kind: ControlKind,
    /// See [`ControlKind`] for its range.
    pub amount: f32,
}

impl NewNote {
    pub(super) fn check(&self) -> Result<(), EditError> {
        let end = self.start.checked_add(self.length);
        if self.start < 0 || self.length <= 0 || end.is_none_or(|end| end > MAX_TIME) {
            return Err(EditError::OutOfRange(
                "a note must begin inside of its region and have a length",
            ));
        }
        if self.key > 127 || !(1..=127).contains(&self.velocity) {
            return Err(EditError::OutOfRange(
                "a note has a key from 0 to 127 and a velocity from 1 to 127",
            ));
        }
        Ok(())
    }
}

impl Editor {
    pub fn add_notes(
        &mut self,
        source: SourceId,
        notes: &[NewNote],
    ) -> Result<Vec<NoteId>, EditError> {
        let label = title("Add", notes.len(), "Note");
        self.edit(ChangeKind::Edit, &label, |editor| {
            editor.find_notes(source)?;
            let notes = notes.iter();
            notes.map(|note| editor.put_note(source, note)).collect()
        })
    }

    /// The notes of a source that I may change.
    fn find_notes(&self, source: SourceId) -> Result<(), EditError> {
        self.find_source(source)?;
        if self.project.recording(source).is_some() {
            return Err(EditError::WrongKind("a recording has no notes"));
        }
        self.check_notes(source)
    }

    /// Gives notes the values that they have in `notes`. This is the general
    /// edit; the functions below are for single gestures.
    pub fn change_notes(
        &mut self,
        source: SourceId,
        notes: &[Note],
        label: &str,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, label, |editor| {
            editor.find_notes(source)?;
            let old = editor.project.notes(source);
            let mut known: Vec<_> = old.iter().map(|note| note.id).collect();
            known.sort_unstable();
            for note in notes {
                if known.binary_search(&note.id).is_err() {
                    // Somebody else has just deleted it.
                    continue;
                }
                NewNote {
                    start: note.start,
                    length: note.length,
                    key: note.key,
                    velocity: note.velocity,
                }
                .check()?;
                editor.put_number(note.id, Field::START, note.start);
                editor.put_number(note.id, Field::LENGTH, note.length);
                editor.put_number(note.id, Field::KEY, note.key.into());
                editor.put_number(note.id, Field::VELOCITY, note.velocity.into());
            }
            Ok(())
        })
    }

    /// Writes a value of a note, unless it was born with it and nobody has
    /// changed it.
    fn put_number(&mut self, note: NoteId, field: Field, value: Ticks) {
        let Some(Birth::Note {
            start,
            length,
            key,
            velocity,
            ..
        }) = self.birth(note.0)
        else {
            return;
        };
        let born = match field {
            Field::START => *start,
            Field::LENGTH => *length,
            Field::KEY => (*key).into(),
            _ => (*velocity).into(),
        };
        let record = self.document.record(note.0);
        let now = record.and_then(|record| record.integer(field));
        if now.unwrap_or(born) != value {
            self.put(note, field, value);
        }
    }

    /// Those of the source's notes that are in `ids`, changed by `change`.
    fn changed(
        &self,
        source: SourceId,
        ids: &[NoteId],
        change: impl Fn(&Note) -> Note,
    ) -> Vec<Note> {
        let ids: BTreeSet<_> = ids.iter().collect();
        let notes = self.project.notes(source);
        let chosen = notes.iter().filter(|note| ids.contains(&note.id));
        chosen.map(change).collect()
    }

    /// Moves notes by a time and by a number of semitones. All of them move by
    /// the same amount, so a group stops when its first note reaches a limit.
    pub fn move_notes(
        &mut self,
        source: SourceId,
        ids: &[NoteId],
        ticks: Ticks,
        semitones: i32,
    ) -> Result<(), EditError> {
        let notes = self.changed(source, ids, |note| *note);
        let label = match (ticks, semitones) {
            (0, _) => title("Transpose", notes.len(), "Note"),
            _ => title("Move", notes.len(), "Note"),
        };
        let first = notes.iter().map(|note| note.start).min().unwrap_or(0);
        let last = notes.iter().map(Note::end).max().unwrap_or(0);
        let ticks = ticks.clamp(-first, MAX_TIME - last);
        let keys = notes.iter().map(|note| i32::from(note.key));
        let (low, high) = (keys.clone().min().unwrap_or(0), keys.max().unwrap_or(127));
        let semitones = semitones.clamp(-low, 127 - high);
        let moved: Vec<_> = (notes.iter())
            .map(|note| Note {
                start: note.start + ticks,
                key: (i32::from(note.key) + semitones) as u8,
                ..*note
            })
            .collect();
        self.change_notes(source, &moved, &label)
    }

    /// Makes notes longer or shorter by the same time.
    pub fn resize_notes(
        &mut self,
        source: SourceId,
        ids: &[NoteId],
        by: Ticks,
    ) -> Result<(), EditError> {
        let resized = self.changed(source, ids, |note| {
            let longest = MAX_TIME - note.start;
            let shortest = longest.min(crate::TICKS_PER_SHOWN_TICK);
            Note {
                length: note.length.saturating_add(by).clamp(shortest, longest),
                ..*note
            }
        });
        let label = title("Resize", resized.len(), "Note");
        self.change_notes(source, &resized, &label)
    }

    /// Makes notes louder or softer by the same amount.
    pub fn change_velocity(
        &mut self,
        source: SourceId,
        ids: &[NoteId],
        by: i32,
    ) -> Result<(), EditError> {
        let louder = self.changed(source, ids, |note| Note {
            velocity: i32::from(note.velocity).saturating_add(by).clamp(1, 127) as u8,
            ..*note
        });
        self.change_notes(source, &louder, "Change Velocity")
    }

    pub fn set_velocity(
        &mut self,
        source: SourceId,
        ids: &[NoteId],
        velocity: u8,
    ) -> Result<(), EditError> {
        let velocity = velocity.clamp(1, 127);
        let changed = self.changed(source, ids, |note| Note { velocity, ..*note });
        self.change_notes(source, &changed, "Change Velocity")
    }

    /// Moves the starts of notes towards the nearest multiple of `grid`, counted
    /// from a bar line. A `strength` of 1 moves them all the way.
    pub fn quantize_notes(
        &mut self,
        source: SourceId,
        ids: &[NoteId],
        grid: Ticks,
        strength: f64,
    ) -> Result<(), EditError> {
        if !(1..=MAX_TIME).contains(&grid) || !(0.0..=1.0).contains(&strength) {
            return Err(EditError::OutOfRange("there is no such grid"));
        }
        let quantized = self.changed(source, ids, |note| {
            let nearest = (note.start + grid / 2) / grid * grid;
            let by = ((nearest - note.start) as f64 * strength).round() as Ticks;
            Note {
                start: (note.start + by).min(MAX_TIME - note.length),
                ..*note
            }
        });
        let label = title("Quantize", quantized.len(), "Note");
        self.change_notes(source, &quantized, &label)
    }

    pub fn delete_notes(&mut self, source: SourceId, ids: &[NoteId]) -> Result<(), EditError> {
        let notes = self.changed(source, ids, |note| *note);
        let label = title("Delete", notes.len(), "Note");
        self.edit(ChangeKind::Edit, &label, |editor| {
            editor.find_notes(source)?;
            for note in &notes {
                editor.put(note.id, Field::DELETED, true);
            }
            Ok(())
        })
    }

    pub fn add_controls(
        &mut self,
        source: SourceId,
        controls: &[NewControl],
    ) -> Result<Vec<ControlId>, EditError> {
        self.edit(ChangeKind::Edit, "Add Controller Events", |editor| {
            editor.find_notes(source)?;
            let controls = controls.iter();
            controls
                .map(|control| editor.put_control(source, control))
                .collect()
        })
    }

    pub(super) fn put_control(
        &mut self,
        source: SourceId,
        control: &NewControl,
    ) -> Result<ControlId, EditError> {
        if !(0..=MAX_TIME).contains(&control.tick) || !control.amount.is_finite() {
            return Err(EditError::OutOfRange(
                "a controller event must lie inside of its region",
            ));
        }
        let id = ControlId(self.new_id());
        let birth = Birth::Control {
            source,
            tick: control.tick,
            kind: control.kind,
            amount: control.kind.limit(control.amount),
        };
        self.put(id, Field::BIRTH, birth);
        Ok(id)
    }

    pub fn delete_controls(
        &mut self,
        source: SourceId,
        ids: &[ControlId],
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Delete Controller Events", |editor| {
            editor.find_notes(source)?;
            let controls = editor.project.controls(source);
            for control in controls.iter().filter(|c| ids.contains(&c.id)) {
                editor.put(control.id, Field::DELETED, true);
            }
            Ok(())
        })
    }
}
