//! Edit notes and controllers, and quantize notes.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use super::automation::{AutomationWrite, check_bend, left_out, passed_points};
use super::{Made, title};
use crate::project::value::Birth;
use crate::{
    Bend, ChangeKind, ClipId, Control, ControlId, ControlKind, EditError, Editor, Field, Hold,
    MAX_TIME, Motion, Note, NoteId, ObjectId, Point, PointId, SourceId, Ticks, Value,
};

/// A note to be added. Times are in time of the source; only
/// [`Editor::record_midi`] takes them in time of the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NewNote {
    pub start: Ticks,
    pub length: Ticks,
    /// 0..=127
    pub key: u8,
    /// 1..=127, or 0 if it only lengthens another one, see [`Hold`].
    pub velocity: u8,
    pub hold: Hold,
}

/// A controller event to be added, with its time as in [`NewNote`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewControl {
    pub tick: Ticks,
    pub kind: ControlKind,
    /// See [`ControlKind`] for its range.
    pub amount: f32,
    pub hold: Hold,
    /// See [`Control`].
    pub bend: Bend,
}

impl From<&Note> for NewNote {
    fn from(n: &Note) -> Self {
        Self {
            start: n.start,
            length: n.length,
            key: n.key,
            velocity: n.velocity,
            hold: n.hold,
        }
    }
}

impl NewControl {
    /// One that goes on from no other, with a straight line to the next one.
    pub fn new(tick: Ticks, kind: ControlKind, amount: f32) -> Self {
        Self {
            tick,
            kind,
            amount,
            hold: Default::default(),
            bend: Bend::STRAIGHT,
        }
    }
}

impl From<&Control> for NewControl {
    fn from(c: &Control) -> Self {
        Self {
            tick: c.tick,
            kind: c.kind,
            amount: c.amount,
            hold: c.hold,
            bend: c.bend,
        }
    }
}

impl NewNote {
    pub(super) fn birth(&self, source: SourceId) -> Birth {
        Birth::Note {
            source,
            start: self.start,
            length: self.length,
            key: self.key,
            velocity: self.velocity,
        }
    }

    pub(super) fn check(&self) -> Result<(), EditError> {
        let end = self.start.checked_add(self.length);
        if self.start < 0 || self.length <= 0 || end.is_none_or(|end| end > MAX_TIME) {
            return Err(EditError::OutOfRange(
                "a note must begin inside of its region and have a length",
            ));
        }
        if self.key > 127 || self.velocity > 127 || self.velocity == 0 && self.hold.from.is_none() {
            return Err(EditError::OutOfRange(
                "a note has a key from 0 to 127 and a velocity from 1 to 127",
            ));
        }
        Ok(())
    }
}

/// Swing and strength are fractions. A positive range includes only notes
/// within that many ticks. A negative range leaves those notes alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuantizeOptions {
    pub swing: f64,
    pub strength: f64,
    pub range: Ticks,
}
impl Default for QuantizeOptions {
    fn default() -> Self {
        Self {
            swing: 0.5,
            strength: 1.,
            range: 0,
        }
    }
}

impl QuantizeOptions {
    pub fn grid(self, step: Ticks) -> Result<crate::SwingGrid, EditError> {
        if !(0.0..=1.0).contains(&self.strength) || !(-MAX_TIME..=MAX_TIME).contains(&self.range) {
            return Err(EditError::OutOfRange(
                "choose strength from 0 to 100% and a range within the song",
            ));
        }
        crate::SwingGrid::for_quantize(step, self.swing).ok_or(EditError::OutOfRange(
            "choose a positive grid and 1–99% swing",
        ))
    }

    pub fn place(self, grid: crate::SwingGrid, bars: &crate::Bars, at: f64) -> f64 {
        let by = grid.nearest(bars, at) - at;
        let range = self.range as f64;
        if range > 0. && by.abs() > range || range < 0. && by.abs() <= -range {
            at
        } else {
            at + by * self.strength
        }
    }
}

impl Note {
    /// In start order. Legato reaches the next chord. Removing overlaps
    /// only shortens notes of the same pitch. Simultaneous starts stay together.
    pub fn connect(notes: &mut [Note], legato: bool, mut next: Option<Ticks>) {
        let mut pitches = [None; 128];
        for chord in notes.chunk_by_mut(|a, b| a.start == b.start).rev() {
            for n in chord.iter_mut().filter(|n| n.velocity > 0) {
                let stop = if legato {
                    next
                } else {
                    pitches[usize::from(n.key)]
                };
                if let Some(stop) = stop
                    && (legato || n.end() > stop)
                {
                    n.length = stop - n.start;
                }
            }
            for n in chord.iter().filter(|n| n.velocity > 0) {
                next = Some(n.start);
                pitches[usize::from(n.key)] = next;
            }
        }
    }
}

/// Whether notes stay within keys 0 to 127 if they move by a number of semitones.
fn have_room(notes: &[Note], semitones: i32) -> bool {
    let mut keys = notes.iter().map(|note| i32::from(note.key) + semitones);
    keys.all(|key| (0..=127).contains(&key))
}

impl Editor {
    pub(super) fn put_hold(&mut self, id: ObjectId, hold: Hold) {
        if let Some(from) = hold.from {
            self.put(id, Field::HOLD_FROM, Value::Object(from));
        }
        if let Some(to) = hold.to {
            self.put(id, Field::HOLD_TO, Value::Object(to));
        }
    }

    /// Cut at source positions or divide each note evenly. Keep each
    /// original id on its first piece and return the new ids.
    pub fn split_notes(
        &mut self,
        source: SourceId,
        ids: &[NoteId],
        at: &[Ticks],
        parts: Option<u16>,
    ) -> Result<Vec<NoteId>, EditError> {
        if parts.is_some() != at.is_empty() || parts.is_some_and(|n| n < 2) {
            return Err(EditError::Impossible(
                "Give split positions or at least two parts.",
            ));
        }
        let mut at = at.to_vec();
        at.sort_unstable();
        at.dedup();
        let mut left = self.changed(source, ids, |n| *n);
        let mut right = Vec::new();
        for n in &mut left {
            let (start, end) = (n.start, n.end());
            let mut last = end;
            // Work from the end so rounding never changes the total duration.
            let mut cut = |tick| {
                let part = NewNote {
                    start: tick,
                    length: last - tick,
                    velocity: n.velocity.max(1),
                    hold: Hold {
                        from: None,
                        to: n.hold.to,
                    },
                    ..NewNote::from(&*n)
                };
                right.push((n.id, part));
                last = tick;
            };
            if let Some(count) = parts.map(Ticks::from) {
                if n.length < count {
                    return Err(EditError::OutOfRange("Choose fewer parts for short notes."));
                }
                for i in (1..count).rev() {
                    cut(start + n.length * i / count);
                }
            } else {
                let first = at.partition_point(|&v| v <= start);
                let stop = at.partition_point(|&v| v < end);
                for &tick in at[first..stop].iter().rev() {
                    cut(tick);
                }
            }
            n.length = last - start;
        }
        self.group("Split Notes", |e| {
            e.change_notes(source, &left, "Split Notes")?;
            let parts = right.iter().map(|(note, part)| {
                part.check()?;
                let (place, birth) = (part.start as u64, part.birth(source));
                let id = e.bear_once(Made::PartOfNote, &[note.0], place, birth);
                e.put_hold(id, part.hold);
                Ok(NoteId(id))
            });
            parts.collect()
        })
    }

    /// Keep the first note of each key, through the furthest selected end.
    pub fn join_notes(
        &mut self,
        source: SourceId,
        ids: &[NoteId],
    ) -> Result<Vec<NoteId>, EditError> {
        let mut first = BTreeMap::<u8, Note>::new();
        let mut remove = Vec::new();
        for n in self.changed(source, ids, |n| *n) {
            let head = first.entry(n.key).or_insert(n);
            if head.id != n.id {
                if n.end() > head.end() {
                    head.length = n.end() - head.start;
                    head.hold.to = n.hold.to;
                }
                if head.velocity == 0 {
                    head.velocity = n.velocity;
                }
                remove.push(n.id);
            }
        }
        if remove.is_empty() {
            return Ok(ids.to_vec());
        }
        let kept: Vec<_> = first.into_values().collect();
        self.group("Join Notes", |e| {
            e.change_notes(source, &kept, "Join Notes")?;
            for n in &kept {
                e.put(
                    n.id,
                    Field::HOLD_TO,
                    n.hold.to.map_or(Value::Unset, Value::Object),
                );
            }
            e.delete_notes(source, &remove)?;
            Ok(kept.iter().map(|n| n.id).collect())
        })
    }

    /// Check a nudge against every placement, including linked regions.
    pub fn can_move_notes(&self, clip: &crate::Clip, notes: &[Note], by: Ticks) -> bool {
        let windows: Vec<_> = self
            .project
            .clips()
            .filter(|c| c.source == clip.source)
            .collect();
        notes.iter().all(|n| {
            n.start
                .checked_add(by)
                .is_some_and(|to| clip.stays_visible(&windows, n.start, to))
        })
    }

    pub fn add_notes(
        &mut self,
        source: SourceId,
        notes: &[NewNote],
    ) -> Result<Vec<NoteId>, EditError> {
        let label = title(notes.len(), "Add Note", "Add {n} Notes");
        self.edit(ChangeKind::Edit, &label, |editor| {
            editor.find_notes(source)?;
            let notes = notes.iter();
            notes.map(|note| editor.put_note(source, note)).collect()
        })
    }

    /// The notes of a source that I may change.
    pub(crate) fn find_notes(&self, source: SourceId) -> Result<(), EditError> {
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
                NewNote::from(note).check()?;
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
            (0, _) => title(notes.len(), "Transpose Note", "Transpose {n} Notes"),
            _ => title(notes.len(), "Move Note", "Move {n} Notes"),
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

    /// Transposes notes by a number of semitones, all of them or none: it fails
    /// if one would leave keys 0 to 127. [`Self::move_notes`] would take C8 an
    /// octave up only to G8, which is no octave.
    pub fn transpose_notes(
        &mut self,
        source: SourceId,
        ids: &[NoteId],
        semitones: i32,
    ) -> Result<(), EditError> {
        self.find_notes(source)?;
        if !have_room(&self.changed(source, ids, |note| *note), semitones) {
            return Err(EditError::OutOfRange(
                "nothing moved, because a note would leave C−2 to G8. Transpose by less or \
                 leave that note out",
            ));
        }
        self.move_notes(source, ids, 0, semitones)
    }

    /// Transposes the notes that MIDI regions show, in one step. Regions that
    /// show the same notes, such as aliases, move together. If a note of theirs
    /// would leave keys 0 to 127, they stay, and the others move without them.
    /// Returns the regions that stay.
    pub fn transpose_regions(
        &mut self,
        clips: &[ClipId],
        semitones: i32,
    ) -> Result<Vec<ClipId>, EditError> {
        let mut sources = BTreeMap::<_, Vec<_>>::new();
        for clip in self.find_clips(clips)? {
            let notes = self.project.notes(clip.source);
            let first = |tick| notes.partition_point(|note| note.start < tick);
            let shown = first(clip.source_start)..first(clip.source_end);
            sources
                .entry(clip.source)
                .or_default()
                .push((shown, clip.id));
        }
        self.group("Transpose Notes", |editor| {
            let mut stay = Vec::new();
            for (source, mut regions) in sources {
                regions.retain(|(shown, _)| !shown.is_empty());
                regions.sort_by_key(|(shown, _)| shown.start);
                // The halves of a split share a source, but no note.
                let mut groups = Vec::<(Range<usize>, Vec<ClipId>)>::new();
                for (shown, clip) in regions {
                    match groups.last_mut() {
                        Some((all, clips)) if shown.start < all.end => {
                            all.end = all.end.max(shown.end);
                            clips.push(clip);
                        }
                        _ => groups.push((shown, vec![clip])),
                    }
                }
                let notes = editor.project.notes(source);
                let mut ids = Vec::new();
                for (shown, clips) in groups {
                    let notes = &notes[shown];
                    match have_room(notes, semitones) {
                        true => ids.extend(notes.iter().map(|note| note.id)),
                        false => stay.extend(clips),
                    }
                }
                editor.move_notes(source, &ids, 0, semitones)?;
            }
            Ok(stay)
        })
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
        let label = title(resized.len(), "Resize Note", "Resize {n} Notes");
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
            velocity: match note.velocity {
                0 => 0,
                velocity => i32::from(velocity).saturating_add(by).clamp(1, 127) as u8,
            },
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
        self.quantize_notes_with(
            source,
            ids,
            grid,
            QuantizeOptions {
                strength,
                ..Default::default()
            },
        )
    }

    pub fn quantize_notes_with(
        &mut self,
        source: SourceId,
        ids: &[NoteId],
        grid: Ticks,
        options: QuantizeOptions,
    ) -> Result<(), EditError> {
        self.quantize_placed_notes(source, None, ids, grid, options)
    }

    /// Use the bar lines where this region plays, even when an earlier alias
    /// also shows the selected notes.
    pub fn quantize_notes_in(
        &mut self,
        region: crate::ClipId,
        ids: &[NoteId],
        grid: Ticks,
        options: QuantizeOptions,
    ) -> Result<(), EditError> {
        let clip = self.find_clip(region)?;
        self.quantize_placed_notes(clip.source, Some(region), ids, grid, options)
    }

    fn quantize_placed_notes(
        &mut self,
        source: SourceId,
        region: Option<crate::ClipId>,
        ids: &[NoteId],
        grid: Ticks,
        options: QuantizeOptions,
    ) -> Result<(), EditError> {
        let lines = options.grid(grid)?;
        let mut windows = self
            .project
            .clips()
            .filter(|c| c.source == source)
            .collect::<Vec<_>>();
        windows.sort_by_key(|c| (c.midi_origin(), c.track, c.id));
        let quantized = self.changed(source, ids, |note| {
            let clip = windows.iter().find(|c| {
                region.is_none_or(|id| id == c.id)
                    && (c.source_start..c.source_end).contains(&note.start)
            });
            if region.is_some() && clip.is_none() || clip.is_some_and(|c| c.continues(note)) {
                return *note;
            }
            let at = clip.map_or(note.start, |c| c.to_timeline(note.start));
            let tick = options.place(lines, self.project.bars(), at as f64).round() as Ticks;
            let start = clip.map_or(tick, |c| c.to_source(tick));
            if let Some(clip) = clip
                && (!clip.stays_visible(&windows, note.start, start)
                    || start > MAX_TIME - note.length)
            {
                return *note;
            }
            let new = Note {
                start: start.clamp(0, MAX_TIME - note.length),
                ..*note
            };
            clip.map_or(new, |c| c.keep_hold(note, new))
        });
        let label = title(quantized.len(), "Quantize Note", "Quantize {n} Notes");
        self.change_notes(source, &quantized, &label)
    }

    pub fn delete_notes(&mut self, source: SourceId, ids: &[NoteId]) -> Result<(), EditError> {
        let notes = self.changed(source, ids, |note| *note);
        let label = title(notes.len(), "Delete Note", "Delete {n} Notes");
        self.edit(ChangeKind::Edit, &label, |editor| {
            editor.find_notes(source)?;
            for note in &notes {
                editor.put(note.id, Field::DELETED, true);
            }
            Ok(())
        })
    }

    /// Adds events as they are. Those of a plug-in parameter that has a course already go in
    /// with [`Self::add_points`], which also cuts bent lines.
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

    pub(crate) fn put_control(
        &mut self,
        source: SourceId,
        control: &NewControl,
    ) -> Result<ControlId, EditError> {
        if !(0..=MAX_TIME).contains(&control.tick) || !control.amount.is_finite() {
            return Err(EditError::OutOfRange(
                "a controller event must lie inside of its region",
            ));
        }
        // MIDI input has always been clipped to its physical limits.
        if matches!(
            control.kind,
            ControlKind::Parameter { .. } | ControlKind::Controller(128..)
        ) {
            check_amount(control.kind, f64::from(control.amount))?;
        }
        check_bend(control.kind.motion(), control.bend)?;
        let id = ControlId(self.new_id());
        let birth = Birth::Control {
            source,
            tick: control.tick,
            kind: control.kind,
            amount: control.kind.limit(control.amount),
        };
        self.put(id, Field::BIRTH, birth);
        self.put(id, Field::LINE_BEND, control.bend);
        self.put_hold(id.0, control.hold);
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
            let ids: BTreeSet<_> = ids.iter().copied().collect();
            for control in controls.iter().filter(|c| ids.contains(&c.id)) {
                editor.put(control.id, Field::DELETED, true);
            }
            Ok(())
        })
    }

    /// Set explicit source times and amounts without changing event identities.
    pub fn change_controls(
        &mut self,
        source: SourceId,
        controls: &[Control],
        label: &str,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, label, |editor| {
            editor.find_notes(source)?;
            let old = editor.project.controls(source);
            let known: BTreeMap<_, _> = old.iter().map(|c| (c.id, c)).collect();
            let mut seen = BTreeSet::new();
            for c in controls {
                let Some(before) = known.get(&c.id) else {
                    return Err(EditError::Impossible(
                        "this controller event is missing from the source. Refresh the selection",
                    ));
                };
                if !seen.insert(c.id) || before.kind != c.kind {
                    return Err(EditError::WrongKind(
                        "give each event once, with its original controller kind",
                    ));
                }
                if !(0..=MAX_TIME).contains(&c.tick) {
                    return Err(EditError::OutOfRange(
                        "choose a controller time within the source time limits",
                    ));
                }
                check_amount(c.kind, f64::from(c.amount))?;
                check_bend(c.kind.motion(), c.bend)?;
                if before.tick != c.tick {
                    editor.put(c.id, Field::START, c.tick);
                }
                if before.amount != c.amount {
                    editor.put(c.id, Field::AMOUNT, f64::from(c.amount));
                }
                if before.bend != c.bend {
                    editor.put(c.id, Field::LINE_BEND, c.bend);
                }
            }
            Ok(())
        })
    }

    /// Move a selection together until the first event reaches a limit.
    pub fn move_controls(
        &mut self,
        source: SourceId,
        ids: &[ControlId],
        ticks: Ticks,
        amount: f32,
    ) -> Result<(), EditError> {
        self.find_notes(source)?;
        if !amount.is_finite() {
            return Err(EditError::OutOfRange(
                "choose a finite controller adjustment",
            ));
        }
        let ids: BTreeSet<_> = ids.iter().copied().collect();
        let list = self.project.controls(source);
        let mut moving: Vec<_> = list
            .iter()
            .filter(|c| ids.contains(&c.id))
            .copied()
            .collect();
        if ids.len() != moving.len() {
            return Err(EditError::Impossible(
                "a selected controller event is missing from the source. Refresh the selection",
            ));
        }
        let (mut by, mut delta) = (ticks, amount);
        for c in &moving {
            by = by.clamp(-c.tick, MAX_TIME - c.tick);
            delta = delta.clamp(c.kind.limit(-1.0) - c.amount, 1.0 - c.amount);
        }
        for c in &mut moving {
            c.tick += by;
            c.amount = c.kind.limit(c.amount + delta);
        }
        self.change_controls(
            source,
            &moving,
            &title(
                moving.len(),
                "Move Controller Event",
                "Move {n} Controller Events",
            ),
        )
    }

    /// Gives events the times and amounts that they have in `controls`, as people
    /// drag them. Others of the same kind that the group passes on its way are
    /// deleted; see [`passed_controls`].
    pub fn place_controls(
        &mut self,
        source: SourceId,
        controls: &[Control],
        label: &str,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, label, |editor| {
            // First, because it checks everything.
            let passed = passed_controls(&editor.project.controls(source), controls);
            editor.change_controls(source, controls, label)?;
            for id in passed {
                editor.put(id, Field::DELETED, true);
            }
            Ok(())
        })
    }

    /// Replaces the course of a MIDI controller over a half-open range in source
    /// time. Each of the `steps` holds until the next one, and after the range the
    /// old course goes on. Holding a pedal down for a while is a single step. A step can be a
    /// copy, with its [`Hold`].
    ///
    /// Steps that change nothing are not written, so a course that comes from a
    /// hand or from a computer has as few events as it can.
    pub fn draw_controls(
        &mut self,
        source: SourceId,
        kind: ControlKind,
        range: Range<Ticks>,
        steps: &[(Ticks, f64, Hold)],
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Draw Controller Events", |editor| {
            editor.find_notes(source)?;
            if kind.motion() != Motion::Step {
                return Err(EditError::WrongKind(
                    "plug-in parameters move in lines, not in steps. Draw their automation",
                ));
            }
            if range.is_empty() || range.start < 0 || range.end > MAX_TIME {
                return Err(EditError::OutOfRange(
                    "choose an increasing range within the source time limits",
                ));
            }
            let mut new = BTreeMap::new();
            for &(tick, value, hold) in steps {
                if !range.contains(&tick) {
                    return Err(EditError::OutOfRange(
                        "put every controller event inside the range that is drawn",
                    ));
                }
                check_amount(kind, value)?;
                new.insert(tick, (value as f32, hold));
            }
            let list = editor.project.controls(source);
            let lane: Vec<_> = list.iter().filter(|c| c.kind == kind).collect();
            // What is heard just before `tick`, if anybody can know that.
            let before = |tick| {
                let last = lane.iter().rfind(|c| c.tick < tick);
                let last = last.map(|c| (c.amount, c.hold));
                last.or(kind.is_held().then_some((0.0, Hold::default())))
            };
            // A manually extended region can play beyond the source end.
            let goes_on = editor
                .project
                .source(source)
                .is_some_and(|s| range.end < s.end)
                || editor
                    .project
                    .clips()
                    .any(|c| c.source == source && range.end < c.source_end);
            if goes_on && !lane.iter().any(|c| c.tick == range.end) {
                new.extend(before(range.end).map(|was| (range.end, was)));
            }
            let mut now = before(range.start);
            for control in lane.iter().filter(|c| range.contains(&c.tick)) {
                editor.put(control.id, Field::DELETED, true);
            }
            for (tick, (amount, hold)) in new {
                let changes = now
                    .is_none_or(|now| now.0 != amount || hold.to.is_some() && now.1.to != hold.to);
                if changes {
                    now = Some((amount, hold));
                    let control = NewControl::new(tick, kind, amount);
                    editor.put_control(source, &NewControl { hold, ..control })?;
                }
            }
            Ok(())
        })
    }

    /// Replace one lane over a half-open range in source time. For a MIDI
    /// controller, fixed is also the value before the first event.
    pub fn write_controls(
        &mut self,
        source: SourceId,
        kind: ControlKind,
        range: Range<Ticks>,
        points: &[(Ticks, f64)],
        fixed: f64,
    ) -> Result<(), EditError> {
        let points = points.iter().map(|&(t, value)| (t, value, Bend::STRAIGHT));
        let points: Vec<_> = points.collect();
        let write = self.begin_automation().writing(self, None);
        self.write_controls_since(&write, source, kind, range, &points, fixed)
    }

    pub(super) fn write_controls_since(
        &mut self,
        write: &AutomationWrite,
        source: SourceId,
        kind: ControlKind,
        range: Range<Ticks>,
        points: &[(Ticks, f64, Bend)],
        fixed: f64,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Write Automation", |editor| {
            editor.find_notes(source)?;
            check_amount(kind, fixed)?;
            if range.is_empty() || range.start < 0 || range.end > MAX_TIME {
                return Err(EditError::OutOfRange(
                    "choose an increasing range within the source time limits",
                ));
            }
            for &(tick, value, _) in points {
                if !range.contains(&tick) {
                    return Err(EditError::OutOfRange(
                        "put every controller event inside the write range",
                    ));
                }
                check_amount(kind, value)?;
            }
            let events = lane_of(&editor.project.controls(source), kind);
            let (lane, old) =
                write.before_write(editor, &range, &events, kind.motion(), |id, doc| {
                    let Birth::Control { source: from, .. } = doc.record(id.0)?.birth()? else {
                        return None;
                    };
                    if *from != source {
                        return None;
                    }
                    let control = crate::project::build_project::control(ControlId(id.0), doc)?;
                    (control.kind == kind).then_some(control_point(&control))
                });
            if old.is_none() && points.is_empty() {
                return Ok(());
            }
            let step = kind.motion() == Motion::Step;
            let was = |tick: Ticks| {
                old.as_ref()
                    .filter(|curve| !step || tick >= curve.points()[0].0)
                    .map_or(fixed, |curve| curve.at(tick as f64))
            };
            let bend = |from, to| (old.as_ref()).map_or(Bend::STRAIGHT, |c| c.bend_at(from, to));
            let (left, right) = (range.start - 1, range.end);
            let new = points
                .iter()
                .map(|&(tick, value, bend)| (tick, (value, bend)));
            let mut new: BTreeMap<_, _> = new.collect();
            // Guard both slopes, even when the new point has the same height
            // as the cut. Steps have no incoming slope.
            if !step && left >= 0 && !lane.iter().any(|c| c.tick == left) {
                new.insert(left, (was(left), Bend::STRAIGHT));
            }
            editor.bend_before_write(&events, &lane, left, old.as_ref());
            if !lane.iter().any(|c| c.tick == right) {
                // The line that is cut goes on behind the range.
                new.insert(right, (was(right), bend(right, MAX_TIME)));
            }
            for point in lane.iter().filter(|p| range.contains(&p.tick)) {
                editor.put(point.id, Field::DELETED, true);
            }
            for (tick, (value, bend)) in new {
                let control = NewControl::new(tick, kind, value as f32);
                editor.put_control(source, &NewControl { bend, ..control })?;
            }
            Ok(())
        })
    }

    pub fn delete_control_kind(
        &mut self,
        source: SourceId,
        kind: ControlKind,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Delete Controller Events", |editor| {
            editor.find_notes(source)?;
            check_amount(kind, 0.0)?;
            for c in editor
                .project
                .controls(source)
                .iter()
                .filter(|c| c.kind == kind)
            {
                editor.put(c.id, Field::DELETED, true);
            }
            Ok(())
        })
    }

    /// Tolerance is a fraction of the full travel. Returns the number removed.
    pub fn thin_controls(
        &mut self,
        source: SourceId,
        kind: ControlKind,
        tolerance: f64,
    ) -> Result<usize, EditError> {
        self.thin_controls_in(source, kind, 0..MAX_TIME + 1, tolerance)
    }

    /// Like [`Self::thin_controls`], for a part of the source.
    pub fn thin_controls_in(
        &mut self,
        source: SourceId,
        kind: ControlKind,
        range: Range<Ticks>,
        tolerance: f64,
    ) -> Result<usize, EditError> {
        self.edit(ChangeKind::Edit, "Thin Out Controller Events", |editor| {
            editor.find_notes(source)?;
            check_amount(kind, 0.0)?;
            if !(0.0..=1.0).contains(&tolerance) {
                return Err(EditError::OutOfRange(
                    "choose a thinning tolerance from 0 to 1",
                ));
            }
            let mut lane = lane_of(&editor.project.controls(source), kind);
            lane.retain(|c| range.contains(&c.tick));
            let mut count = 0;
            // A bent line keeps both of its ends.
            for lane in lane.chunk_by(|a, _| a.bend.is_straight()) {
                let points: Vec<_> = lane.iter().map(|c| (c.tick, c.value)).collect();
                let kept = match kind.motion() {
                    Motion::Step => thinned_steps(kind, &points, tolerance),
                    motion => crate::thinned(&points, motion, |v| v, tolerance),
                };
                for id in left_out(lane, kept) {
                    editor.put(id, Field::DELETED, true);
                    count += 1;
                }
            }
            Ok(count)
        })
    }
}

/// Compares with the last step that stayed. Comparing neighbours could erase a
/// slow sweep altogether.
fn thinned_steps(kind: ControlKind, points: &[(Ticks, f64)], tolerance: f64) -> Vec<(Ticks, f64)> {
    let travel = match kind {
        ControlKind::PitchBend => 2.0,
        _ => 1.0,
    };
    let is_pedal = matches!(kind, ControlKind::Controller(64..=69));
    let is_down = |value: f64| value as f32 >= ControlKind::PEDAL_DOWN;
    let mut kept: Vec<(Ticks, f64)> = Vec::new();
    for (index, &(tick, value)) in points.iter().enumerate() {
        let stays = kept.last().is_none_or(|&(_, last)| {
            // Where a controller comes to rest is heard for long, so a wheel that
            // is let go must get all the way back.
            let rests = matches!(value, -1.0 | 0.0 | 1.0) || index + 1 == points.len();
            (value - last).abs() > tolerance * travel
                || rests && value != last
                || is_pedal && is_down(value) != is_down(last)
        });
        if stays {
            kept.push((tick, value));
        }
    }
    kept
}

/// The events of one kind as points of a curve.
pub(super) fn lane_of(controls: &[Control], kind: ControlKind) -> Vec<Point> {
    controls
        .iter()
        .filter(|c| c.kind == kind)
        .map(control_point)
        .collect()
}

fn control_point(c: &Control) -> Point {
    Point {
        id: PointId(c.id.0),
        tick: c.tick,
        value: f64::from(c.amount),
        bend: c.bend,
    }
}

/// The events that [`Editor::place_controls`] deletes: those of the same kind
/// between where the moved ones were and where they get to, and those that one of
/// them comes to lie on. Only one of two at the same time is ever heard.
pub fn passed_controls(list: &[Control], moved: &[Control]) -> BTreeSet<ControlId> {
    let kinds: BTreeSet<_> = moved.iter().map(|c| c.kind).collect();
    let passed = kinds
        .into_iter()
        .flat_map(|kind| passed_points(&lane_of(list, kind), &lane_of(moved, kind)));
    let taken: BTreeSet<_> = moved.iter().map(|c| (c.kind, c.tick)).collect();
    let moving: BTreeSet<_> = moved.iter().map(|c| c.id).collect();
    let covered = (list.iter())
        .filter(|c| taken.contains(&(c.kind, c.tick)) && !moving.contains(&c.id))
        .map(|c| c.id);
    passed.map(|id| ControlId(id.0)).chain(covered).collect()
}

fn check_amount(kind: ControlKind, amount: f64) -> Result<(), EditError> {
    if matches!(kind, ControlKind::Controller(128..)) {
        return Err(EditError::OutOfRange(
            "choose a MIDI controller from 0 to 127",
        ));
    }
    let low = f64::from(kind.limit(-1.0));
    if !(low..=1.0).contains(&amount) {
        return Err(EditError::OutOfRange(if low < 0.0 {
            "set pitch bend between -1 and 1"
        } else {
            "set the controller value between 0 and 1"
        }));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ClipTarget, Clock, Loop, Person, PersonId, TICKS_PER_QUARTER as BEAT, TimeSignature,
        TrackKind,
    };

    fn editor() -> Editor {
        let person = Person {
            id: PersonId::from_raw(1),
            name: "Anna".into(),
            colour: None,
        };
        Editor::with_session(person, 1, Clock::fixed(1000))
    }

    #[test]
    fn splitting_and_joining_keep_odd_lengths_and_velocity() {
        let mut e = editor();
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let clip = e.add_midi_clip(track, 0, 4 * BEAT, "Keys").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        let mut ids = e
            .add_notes(
                source,
                &[NewNote {
                    hold: Default::default(),
                    start: BEAT,
                    length: 11,
                    key: 61,
                    velocity: 77,
                }],
            )
            .unwrap();
        assert!(e.split_notes(source, &ids, &[], Some(12)).is_err());
        ids.extend(e.split_notes(source, &ids, &[], Some(3)).unwrap());
        let notes = e.project().notes(source);
        assert_eq!(
            notes.iter().map(|n| n.length).collect::<Vec<_>>(),
            [3, 4, 4]
        );
        assert!(notes.iter().all(|n| n.velocity == 77));
        assert_eq!(e.join_notes(source, &ids).unwrap(), [ids[0]]);
        assert_eq!(e.project().notes(source)[0].length, 11);
    }

    #[test]
    fn piano_roll_quantize_cannot_move_into_a_muted_split() {
        let mut e = editor();
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let clip = e.add_midi_clip(track, 0, 4 * BEAT, "Keys").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        let ids = e
            .add_notes(
                source,
                &[NewNote {
                    hold: Default::default(),
                    start: BEAT,
                    length: BEAT / 2,
                    key: 60,
                    velocity: 80,
                }],
            )
            .unwrap();
        let right = e.split_clips(&[clip], 2 * BEAT).unwrap();
        e.mute_clips(&right, true).unwrap();
        e.quantize_notes_in(clip, &ids, 2 * BEAT, Default::default())
            .unwrap();
        assert_eq!(e.project().notes(source)[0].start, BEAT);
        e.mute_clips(&right, false).unwrap();
        e.quantize_notes_in(clip, &ids, 2 * BEAT, Default::default())
            .unwrap();
        assert_eq!(e.project().notes(source)[0].start, 2 * BEAT);
    }

    #[test]
    fn a_distant_alias_does_not_let_a_note_disappear_behind_a_trim() {
        let mut e = editor();
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let clip = e.add_midi_clip(track, 0, 4 * BEAT, "").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        let note = NewNote {
            hold: Default::default(),
            start: 200,
            length: 80,
            key: 60,
            velocity: 90,
        };
        let ids = e.add_notes(source, &[note]).unwrap();
        e.copy_clips(
            &[ClipTarget {
                clip,
                track,
                start: 8 * BEAT,
            }],
            true,
        )
        .unwrap();
        e.trim_left(&[(clip, 100)]).unwrap();
        e.quantize_notes(source, &ids, BEAT, 1.).unwrap();
        assert_eq!(e.project().notes(source)[0].start, 200);
        let region = crate::Retiming {
            clip,
            transients: vec![],
            mode: None,
        };
        let done = e
            .retime(&[region], crate::Moves::Beginnings, "Quantize", &|onset| {
                crate::Onset { at: 0., ..onset }
            })
            .unwrap();
        assert_eq!((done.notes, done.stayed), (0, 1));
    }

    #[test]
    fn the_open_alias_chooses_the_bar_lines() {
        let mut e = editor();
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let clip = e.add_midi_clip(track, 0, 4 * BEAT, "").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        let ids = e
            .add_notes(
                source,
                &[NewNote {
                    hold: Default::default(),
                    start: BEAT,
                    length: 80,
                    key: 60,
                    velocity: 90,
                }],
            )
            .unwrap();
        let alias = e
            .copy_clips(
                &[ClipTarget {
                    clip,
                    track,
                    start: 8 * BEAT + BEAT / 4,
                }],
                true,
            )
            .unwrap()[0];
        e.quantize_notes_in(alias, &ids, BEAT, Default::default())
            .unwrap();
        assert_eq!(e.project().notes(source)[0].start, 3 * BEAT / 4);
    }

    #[test]
    fn looped_notes_use_the_first_pass_and_restart_swing_at_each_bar() {
        let mut e = editor();
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        e.set_signature(4 * BEAT, TimeSignature::new(3, 4)).unwrap();
        let c = e.add_midi_clip(track, 0, 10 * BEAT, "").unwrap();
        let source = e.project().clip(c).unwrap().source;
        let notes = [1, 5, 8].map(|i| NewNote {
            hold: Default::default(),
            start: i * BEAT,
            length: 80,
            key: 60,
            velocity: 90,
        });
        let ids = e.add_notes(source, &notes).unwrap();
        e.trim_left(&[(c, BEAT / 2)]).unwrap();
        e.loop_clips(&[c], Loop::Until(30 * BEAT)).unwrap();
        let options = QuantizeOptions {
            swing: 0.625,
            ..Default::default()
        };
        e.quantize_notes_with(source, &ids, BEAT, options).unwrap();
        let starts: Vec<_> = e.project().notes(source).iter().map(|n| n.start).collect();
        assert_eq!(starts, [1, 5, 8].map(|i| i * BEAT + BEAT / 4));
    }
}
