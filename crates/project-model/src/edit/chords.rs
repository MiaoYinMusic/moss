//! Insert, move and trim chords.

use std::collections::BTreeSet;
use std::ops::Range;

use super::title;
use crate::project::value::Birth;
use crate::{
    ChangeKind, Chord, ChordId, ChordSpan, EditError, Editor, Field, MAX_TIME, Ticks, Value,
};

const MISSING: EditError = EditError::Impossible("This chord is gone. Select another chord.");
const OUTSIDE: EditError =
    EditError::OutOfRange("Place the chord inside the song and give it at least one tick.");

fn check_span(start: Ticks, length: Ticks) -> Result<(), EditError> {
    if !(0..MAX_TIME).contains(&start) || !(1..=MAX_TIME - start).contains(&length) {
        return Err(OUTSIDE);
    }
    Ok(())
}

impl Editor {
    fn find_chord(&self, id: ChordId) -> Result<ChordSpan, EditError> {
        self.project
            .chords()
            .iter()
            .find(|c| c.id == id)
            .copied()
            .ok_or(MISSING)
    }

    pub(super) fn new_chord(&mut self, start: Ticks, length: Ticks, chord: Chord) -> ChordId {
        let id = ChordId(self.new_id());
        self.put(
            id,
            Field::BIRTH,
            Birth::Chord {
                start,
                length,
                chord,
                author: self.me,
            },
        );
        id
    }

    pub(super) fn remove_hidden_chords(&mut self, start: Ticks) {
        if let Some(ids) = self.project.hidden_chords.get(&start).cloned() {
            for id in ids {
                self.put(id, Field::DELETED, true);
            }
        }
    }

    pub(super) fn change_chord(&mut self, span: ChordSpan, chord: Chord) {
        let chord = chord.with_unknown_bits_from(span.chord);
        if span.chord != chord {
            self.put(span.id, Field::CHORD, Value::Chord(chord));
        }
    }

    pub fn set_chord(&mut self, id: ChordId, chord: Chord) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Chord", |e| {
            e.change_chord(e.find_chord(id)?, chord);
            Ok(())
        })
    }

    pub fn add_chord(
        &mut self,
        start: Ticks,
        length: Option<Ticks>,
        chord: Chord,
    ) -> Result<ChordId, EditError> {
        check_span(start, 1)?;
        let length = match length {
            Some(length) => length,
            None => {
                let list = self.project.chords();
                let next = list.get(list.partition_point(|c| c.start < start));
                if let Some(&span) = next
                    && span.start == start
                {
                    self.set_chord(span.id, chord)?;
                    return Ok(span.id);
                }
                let bar = self.project.bars().at(start);
                (bar.end - bar.start).min(next.map_or(MAX_TIME, |c| c.start) - start)
            }
        };
        check_span(start, length)?;
        self.edit(ChangeKind::Edit, "New Chord", |e| {
            let range = start..start + length;
            e.cover_chords(&[range], &[]);
            Ok(e.new_chord(start, length, chord))
        })
    }

    pub fn move_chords(&mut self, ids: &[ChordId], by: Ticks) -> Result<(), EditError> {
        self.shift_chords(ids, by, false).map(drop)
    }

    pub fn copy_chords(&mut self, ids: &[ChordId], by: Ticks) -> Result<Vec<ChordId>, EditError> {
        self.shift_chords(ids, by, true)
    }

    fn shift_chords(
        &mut self,
        ids: &[ChordId],
        by: Ticks,
        copy: bool,
    ) -> Result<Vec<ChordId>, EditError> {
        let label = match copy {
            true => title(ids.len(), "Copy Chord", "Copy {n} Chords"),
            false => title(ids.len(), "Move Chord", "Move {n} Chords"),
        };
        self.edit(ChangeKind::Edit, &label, |e| {
            let mut spans = Vec::new();
            let mut ranges = Vec::new();
            let mut seen = BTreeSet::new();
            for &id in ids {
                if seen.insert(id) {
                    let span = e.find_chord(id)?;
                    let start = span.start.saturating_add(by);
                    check_span(start, span.length)?;
                    spans.push(span);
                    ranges.push(start..start + span.length);
                }
            }
            if by == 0 {
                return Ok(spans.iter().map(|c| c.id).collect());
            }
            ranges.sort_unstable_by_key(|r| r.start);
            e.cover_chords(&ranges, if copy { &[] } else { ids });
            let mut copies = Vec::new();
            for c in spans {
                let start = c.start + by;
                if copy {
                    copies.push(e.new_chord(start, c.length, c.chord));
                } else {
                    e.place_chord(c, c.start..c.end(), by);
                }
            }
            Ok(copies)
        })
    }

    pub fn resize_chord(&mut self, id: ChordId, start: Ticks, end: Ticks) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Resize Chord", |e| {
            let span = e.find_chord(id)?;
            check_span(start, end.saturating_sub(start))?;
            e.replace_span(span, start..end, 0);
            Ok(())
        })
    }

    /// Move and set the length without covering anything on the way.
    pub fn move_and_resize_chord(
        &mut self,
        id: ChordId,
        start: Ticks,
        length: Ticks,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Move Chord", |e| {
            let span = e.find_chord(id)?;
            check_span(start, length)?;
            e.replace_span(span, span.start..span.start + length, start - span.start);
            Ok(())
        })
    }

    fn replace_span(&mut self, span: ChordSpan, part: Range<Ticks>, by: Ticks) {
        if by != 0 || part != (span.start..span.end()) {
            let range = part.start + by..part.end + by;
            self.cover_chords(&[range], &[span.id]);
            self.place_chord(span, part, by);
        }
    }

    pub fn delete_chords(&mut self, ids: &[ChordId]) -> Result<(), EditError> {
        self.edit(
            ChangeKind::Edit,
            &title(ids.len(), "Delete Chord", "Delete {n} Chords"),
            |e| {
                let mut ranges = Vec::new();
                for &id in ids {
                    let span = e.find_chord(id)?;
                    ranges.push(span.start..span.end());
                }
                ranges.sort_unstable_by_key(|r| r.start);
                let mut last = None;
                for range in &ranges {
                    if last != Some(range.start) {
                        e.leave_gap(range.start);
                    }
                    last = Some(range.end);
                }
                e.cover_chords(&ranges, &[]);
                Ok(())
            },
        )
    }

    /// Replace the range with (start, length, chord) in time order.
    pub fn write_chords(
        &mut self,
        range: Range<Ticks>,
        chords: &[(Ticks, Ticks, Chord)],
    ) -> Result<Vec<ChordId>, EditError> {
        self.edit(ChangeKind::Edit, "Write Chords", |e| {
            check_span(range.start, range.end.saturating_sub(range.start))?;
            let mut ids = Vec::with_capacity(chords.len());
            let mut from = range.start;
            for &(start, length, chord) in chords {
                check_span(start, length)?;
                if start < from || start + length > range.end {
                    return Err(EditError::OutOfRange(
                        "Place chords in order inside the selection, without overlap.",
                    ));
                }
                if from < start {
                    e.leave_gap(from);
                }
                from = start + length;
                if let Some(c) = e.project.chord_at(start)
                    && c.start == start
                    && c.length == length
                    && c.chord == chord.with_unknown_bits_from(c.chord)
                {
                    ids.push(c.id);
                } else {
                    ids.push(e.new_chord(start, length, chord));
                }
            }
            if from < range.end {
                e.leave_gap(from);
            }
            e.cover_chords(&[range], &ids);
            Ok(ids)
        })
    }

    /// Trim in the old position, then move the origin.
    pub(super) fn place_chord(&mut self, c: ChordSpan, part: Range<Ticks>, by: Ticks) {
        let Some(r) = self.document.record(c.id.0) else {
            return;
        };
        let Some(&Birth::Chord { start, length, .. }) = r.birth() else {
            return;
        };
        let origin = r.integer(Field::START).unwrap_or(start);
        let right = r.integer(Field::RIGHT).unwrap_or(length);
        if by != 0 {
            self.put(c.id, Field::START, origin.saturating_add(by));
        }
        if part.start != c.start {
            self.put(c.id, Field::LEFT, part.start.saturating_sub(origin));
        }
        // A neighbour may have cut the visible chord short.
        let end = part.end.saturating_sub(origin);
        let clipped = right > end && (by != 0 || part.start == c.start);
        if part.end != c.end() || clipped {
            self.put(c.id, Field::RIGHT, end);
        }
        if by != 0 || part.start != c.start {
            self.remove_hidden_chords(c.start);
        }
    }

    // A concurrent overlap must not grow back into a gap we leave.
    fn leave_gap(&mut self, at: Ticks) {
        if let Some(&c) = self.project.chord_at(at - 1)
            && c.end() == at
        {
            self.place_chord(c, c.start..at, 0);
        }
    }

    /// Cut all destinations from one snapshot. Two drops can both land
    /// inside the same long chord, leaving a piece between them.
    fn cover_chords(&mut self, ranges: &[Range<Ticks>], excluded: &[ChordId]) {
        let excluded: BTreeSet<_> = excluded.iter().copied().collect();
        let mut cuts = ranges;
        for i in 0..self.project.chords().len() {
            let span = self.project.chords()[i];
            cuts = &cuts[cuts.partition_point(|r| r.end <= span.start)..];
            if excluded.contains(&span.id) {
                if cuts.first().is_none_or(|r| r.start > span.start) {
                    self.leave_gap(span.start);
                }
                continue;
            }
            if cuts.first().is_none_or(|r| r.start >= span.end()) {
                continue;
            }
            let mut kept = false;
            let mut keep = |start, end| {
                if start < end {
                    if kept {
                        self.new_chord(start, end - start, span.chord);
                    } else {
                        self.place_chord(span, start..end, 0);
                        kept = true;
                    }
                }
            };
            let mut from = span.start;
            for cut in cuts.iter().take_while(|r| r.start < span.end()) {
                keep(from, cut.start);
                from = cut.end;
            }
            keep(from, span.end());
            if !kept {
                self.remove_hidden_chords(span.start);
                self.put(span.id, Field::DELETED, true);
            }
        }
    }
}
