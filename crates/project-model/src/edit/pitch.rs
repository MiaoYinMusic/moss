//! One row per edited note. The detector and its curve live outside the document.
use crate::change_table::Record;
use crate::project::value::Birth;
use crate::{
    Clip, ClipId, Device, EditError, Editor, Field, FlexMode, FlexPoint, NewNote, ObjectId,
    Project, SourceId, Ticks, TrackId, TrackKind, Value,
};
use std::collections::{BTreeMap, BTreeSet};

/// Part of both the local cache key and the shared recipe.
pub const PITCH_VERSION: u8 = 3;

/// File frames, end exclusive. Pitch and formant are cents, vibrato is
/// percent and gain is tenths of a dB. Level is measured, never written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PitchNote {
    pub from: u64,
    pub to: u64,
    pub heard: i32,
    pub shift: i32,
    pub drift_in: i32,
    pub drift_out: i32,
    pub vibrato: i32,
    pub gain: i32,
    pub formant: i32,
    pub level: i32,
    /// From the full analysis only. Lets Join cross a breath without
    /// swallowing a sung note that has no row in the document.
    pub next_after_gap: Option<u64>,
}

/// Only the specified controls are written. Shift is absolute, from the
/// recorded pitch, so a drag never accumulates rounding errors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PitchEdit {
    pub shift: Option<i32>,
    pub drift_in: Option<i32>,
    pub drift_out: Option<i32>,
    pub vibrato: Option<i32>,
    pub gain: Option<i32>,
    pub formant: Option<i32>,
}

/// C is zero. Bits 0..11 are intervals above the root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PitchScale {
    pub root: u8,
    pub intervals: u16,
}
impl PitchScale {
    pub const CHROMATIC: Self = Self {
        root: 0,
        intervals: 0xfff,
    };
    pub const MAJOR: u16 = 0xab5;
    pub const MINOR: u16 = 0x5ad;
    pub fn nearest(self, cents: i32) -> Option<i32> {
        if self.root >= 12 || !(1..=0xfff).contains(&self.intervals) {
            return None;
        }
        let key = cents.div_euclid(100);
        (key - 12..=key + 12)
            .filter(|k| self.intervals & (1 << (k - i32::from(self.root)).rem_euclid(12)) != 0)
            .filter_map(|k| k.checked_mul(100))
            .min_by_key(|k| (k.abs_diff(cents), std::cmp::Reverse(*k)))
    }
}

const FIELDS: [Field; 6] = [
    Field::SHIFT,
    Field::DRIFT_IN,
    Field::DRIFT_OUT,
    Field::VIBRATO,
    Field::NOTE_GAIN,
    Field::FORMANT,
];
const LIMITS: [(i32, i32); 6] = [
    (-2400, 2400),
    (-1200, 1200),
    (-1200, 1200),
    (0, 400),
    (-600, 120),
    (-1200, 1200),
];

impl PitchNote {
    pub fn new(from: u64, to: u64, heard: i32) -> Self {
        Self {
            from,
            to,
            heard,
            shift: 0,
            drift_in: 0,
            drift_out: 0,
            vibrato: 100,
            gain: 0,
            formant: 0,
            level: 0,
            next_after_gap: None,
        }
    }
    pub fn cents(self) -> i32 {
        self.heard.saturating_add(self.shift)
    }
    pub(crate) fn values(self) -> [i32; 6] {
        [
            self.shift,
            self.drift_in,
            self.drift_out,
            self.vibrato,
            self.gain,
            self.formant,
        ]
    }
    fn valid(self) -> bool {
        self.from < self.to
            && self.to <= i64::MAX as u64
            && (0..=12700).contains(&self.heard)
            && self
                .values()
                .into_iter()
                .zip(LIMITS)
                .all(|(v, (a, b))| (a..=b).contains(&v))
    }
    pub(crate) fn read(from: u64, to: u64, heard: i32, record: &Record) -> Option<Self> {
        if record.is_deleted()
            || (!record.flag(Field::PITCH_PART)
                && !FIELDS.iter().any(|f| record.integer(*f).is_some()))
        {
            return None;
        }
        let mut n = Self::new(from, to, heard);
        let mut values = n.values();
        for (value, field) in values.iter_mut().zip(FIELDS) {
            if let Some(v) = record.integer(field) {
                *value = i32::try_from(v).ok()?;
            }
        }
        [
            n.shift,
            n.drift_in,
            n.drift_out,
            n.vibrato,
            n.gain,
            n.formant,
        ] = values;
        n.valid().then_some(n)
    }
    fn piece(self, from: u64, to: u64) -> Self {
        Self {
            from,
            to,
            drift_in: if from == self.from { self.drift_in } else { 0 },
            drift_out: if to == self.to { self.drift_out } else { 0 },
            next_after_gap: None,
            ..self
        }
    }
    fn birth(self, source: SourceId) -> Birth {
        Birth::PitchNote {
            source,
            from: self.from,
            to: self.to,
            heard: self.heard,
        }
    }
}

/// A pitch edit addresses the region's recording, or a particular take
/// independently of what the folder currently plays.
#[derive(Clone, Copy)]
pub struct PitchTarget(pub ClipId, pub Option<crate::TakeId>);

impl From<ClipId> for PitchTarget {
    fn from(id: ClipId) -> Self {
        Self(id, None)
    }
}

impl Project {
    /// A take has the folder's clock and a recording of its own. Restrict
    /// the handles to the part inside both the take and the region.
    pub fn take_clip(&self, clip: &Clip, id: crate::TakeId) -> Option<Clip> {
        let take = self.takes_of(clip)?.take(id)?;
        let mut c = clip.clone();
        c.chosen.as_mut()?.choice = crate::Choice::Take(id);
        c.source = take.source;
        c.source_start = c.source_start.max(take.start);
        c.source_end = c.source_end.min(take.end);
        c.start = clip.to_timeline(c.source_start);
        c.length = clip.to_timeline(c.source_end) - c.start;
        (c.length > 0 && c.source_start < c.source_end).then_some(c)
    }

    /// Merge the saved rows with local analysis. At each boundary the latest
    /// starting row wins, then the previous one can resume under its tail.
    pub fn pitch_notes(&self, source: SourceId, analysis: &[PitchNote]) -> Vec<PitchNote> {
        let mut notes: Vec<PitchNote> = Vec::new();
        self.pitch_pieces(source, analysis, |_, piece| {
            if !analysis.is_empty()
                && let Some(prev) = notes.last_mut()
                && prev.to < piece.from
            {
                prev.next_after_gap = Some(piece.from);
            }
            notes.push(piece);
        });
        notes
    }

    // Keep the owner's start as well as the visible range. Several
    // disjoint pieces can still read their controls from the same row.
    fn pitch_pieces(
        &self,
        source: SourceId,
        analysis: &[PitchNote],
        mut emit: impl FnMut(u64, PitchNote),
    ) {
        let Some(rec) = self.recording(source) else {
            return;
        };
        let rows = self
            .events
            .get(&source)
            .into_iter()
            .flat_map(|e| e.pitches.values());
        let mut events = Vec::new();
        for (saved, n) in analysis
            .iter()
            .map(|n| (false, n))
            .chain(rows.map(|n| (true, n)))
        {
            if n.to <= rec.frames && n.valid() {
                events.push((n.from, true, saved, *n));
                events.push((n.to, false, saved, *n));
            }
        }
        events.sort_unstable();
        let mut active = BTreeSet::new();
        let mut previous: Option<(bool, PitchNote)> = None;
        let mut from = 0;
        for boundary in events.chunk_by(|a, b| a.0 == b.0) {
            let at = boundary[0].0;
            for &(_, start, saved, n) in boundary {
                if start {
                    active.insert((saved, n));
                } else {
                    active.remove(&(saved, n));
                }
            }
            let current = active.last().copied();
            if current != previous {
                if let Some((_, row)) = previous {
                    emit(row.from, row.piece(from, at));
                }
                previous = current;
                from = at;
            }
        }
    }
}

fn pitch_room(
    map: &crate::FlexMap,
    edges: (FlexPoint, FlexPoint),
    points: &[FlexPoint],
    error: EditError,
) -> EditError {
    // Intersect the travel of every moving edge. Shared edges
    // between selected notes travel with them.
    let mut pins = BTreeMap::from([
        (edges.0.frame, edges.0.heard_at),
        (edges.1.frame, edges.1.heard_at),
    ]);
    pins.extend(map.points().iter().map(|p| (p.frame, p.heard_at)));
    let mut moving = Vec::new();
    for p in points {
        let at = map.heard_at(p.frame as f64).round() as i64;
        if p.heard_at != at {
            pins.remove(&p.frame);
            moving.push((p.frame, at));
        } else {
            pins.insert(p.frame, at);
        }
    }
    let (mut lo, mut hi) = (i64::MIN, i64::MAX);
    for (frame, at) in moving {
        let gap = crate::project::flex::CLOSEST;
        let low = pins
            .range(..frame)
            .next_back()
            .map_or(edges.0.heard_at, |(_, v)| v + gap);
        let high = pins
            .range(frame..)
            .next()
            .map_or(edges.1.heard_at, |(_, v)| v - gap);
        lo = lo.max(low - at);
        hi = hi.min(high - at);
    }
    if lo <= hi {
        EditError::PitchRoom(lo, hi)
    } else {
        error
    }
}

impl Editor {
    fn pitch_targets(
        &self,
        target: impl Into<PitchTarget>,
        notes: &[PitchNote],
    ) -> Result<Clip, EditError> {
        let PitchTarget(id, take) = target.into();
        let clip = self.find_clip(id)?;
        let clip = if let Some(take) = take {
            self.project
                .take_clip(&clip, take)
                .ok_or(EditError::Impossible("choose a visible take"))?
        } else {
            self.flexing(id)?;
            clip
        };
        if self.find_track(clip.track)?.flex != Some(FlexMode::Pitch) {
            return Err(EditError::Impossible(
                "choose Flex Pitch on the audio track first",
            ));
        }
        let Some(rec) = self.project.recording(clip.source) else {
            return Err(EditError::WrongKind("select an audio region"));
        };
        let Some((a, b)) = self.project.flex_edges(&clip) else {
            return Err(EditError::WrongKind("select an audio region"));
        };
        if notes.is_empty() {
            return Err(EditError::Impossible(
                "select one or more pitch notes first",
            ));
        }
        let mut ranges = Vec::new();
        for n in notes {
            if !n.valid() || n.to > rec.frames || n.to <= a.frame as u64 || n.from >= b.frame as u64
            {
                return Err(EditError::OutOfRange(
                    "choose notes inside this recording and region",
                ));
            }
            ranges.push((n.from, n.to));
        }
        ranges.sort_unstable();
        if ranges.windows(2).any(|p| p[0].1 > p[1].0) {
            return Err(EditError::Impossible(
                "select each note once, without overlaps",
            ));
        }
        Ok(clip)
    }

    pub(super) fn copy_pitches(&mut self, source: SourceId, copy: SourceId) {
        let rows: Vec<_> = self
            .project
            .events
            .get(&source)
            .into_iter()
            .flat_map(|e| e.pitches.values())
            .copied()
            .collect();
        for n in rows {
            let id = ObjectId::pitch(copy, n.from);
            self.put(id, Field::BIRTH, n.birth(copy));
            self.copy_values(ObjectId::pitch(source, n.from), id, &[Field::BIRTH]);
        }
    }

    fn pitch_source(&mut self, clip: &Clip, notes: &[PitchNote]) -> Result<SourceId, EditError> {
        let source = self.unique_recording(clip)?;
        if source != clip.source {
            self.copy_markers(source, &self.project.flex(clip.source));
        }
        // Before changing a clipped head, detach every place where it
        // resumes. Use the original recording even when this edit made a copy.
        if let Some(rows) = self.project.events.get(&clip.source) {
            let heads: BTreeSet<_> = notes
                .iter()
                .filter(|n| rows.pitches.get(&n.from).is_some_and(|row| row.to > n.to))
                .map(|n| n.from)
                .collect();
            if !heads.is_empty() {
                let mut tails = Vec::new();
                self.project.pitch_pieces(clip.source, &[], |owner, piece| {
                    if owner != piece.from && heads.contains(&owner) {
                        tails.push(piece);
                    }
                });
                for tail in tails {
                    self.put_pitch(source, tail, true);
                }
            }
        }
        Ok(source)
    }

    fn put_pitch(&mut self, source: SourceId, n: PitchNote, part: bool) -> ObjectId {
        let id = ObjectId::pitch(source, n.from);
        let deleted = self.document.record(id).is_some_and(Record::is_deleted);
        if deleted {
            self.put(id, Field::DELETED, false);
            for field in FIELDS {
                self.put(id, field, Value::Unset);
            }
            self.put(id, Field::PITCH_PART, false);
        }
        if part
            || deleted
            || self.birth(id).is_none()
            || self.document.record(id).is_some_and(|r| {
                !r.flag(Field::PITCH_PART) && FIELDS.iter().all(|f| r.integer(*f).is_none())
            })
        {
            self.put(id, Field::BIRTH, n.birth(source));
        }
        if part {
            self.put(id, Field::PITCH_PART, true);
            // A split reuses the left row. Clear its old Drift Out even when
            // the new value is the default.
            for ((field, v), default) in FIELDS
                .into_iter()
                .zip(n.values())
                .zip(PitchNote::new(0, 1, 0).values())
            {
                if v != default
                    || self
                        .document
                        .record(id)
                        .is_some_and(|r| r.integer(field).is_some())
                {
                    self.put(id, field, i64::from(v));
                }
            }
        }
        id
    }

    /// Restore saved boundaries and controls on a newly pasted recording.
    /// Include hidden notes outside the trim, even when Flex is off.
    pub fn restore_pitch(&mut self, id: ClipId, notes: &[PitchNote]) -> Result<(), EditError> {
        self.group("Paste Pitch Notes", |e| {
            let clip = e.find_clip(id)?;
            let rec = e
                .project
                .recording(clip.source)
                .ok_or(EditError::WrongKind("select an audio recording"))?;
            if clip.chosen.is_some() || !e.project.pitch_notes(clip.source, &[]).is_empty() {
                return Err(EditError::Impossible(
                    "paste pitch notes into a fresh audio region",
                ));
            }
            if notes.iter().any(|n| !n.valid() || n.to > rec.frames)
                || notes.windows(2).any(|w| w[0].to > w[1].from)
            {
                return Err(EditError::OutOfRange(
                    "choose ordered, non-overlapping notes from this recording",
                ));
            }
            if !notes.is_empty() {
                let source = e.pitch_source(&clip, notes)?;
                for &note in notes {
                    e.put_pitch(source, note, true);
                }
            }
            Ok(())
        })
    }

    pub fn tune_notes(
        &mut self,
        clip: impl Into<PitchTarget>,
        notes: &[PitchNote],
        edit: PitchEdit,
    ) -> Result<(), EditError> {
        self.adjust_pitch(clip, notes, "Tune Notes", |_| Ok(edit))
    }

    pub fn shift_pitch(
        &mut self,
        clip: impl Into<PitchTarget>,
        notes: &[PitchNote],
        cents: i32,
    ) -> Result<(), EditError> {
        self.adjust_pitch(clip, notes, "Move Pitch Notes", |n| {
            Ok(PitchEdit {
                shift: Some(n.shift.saturating_add(cents)),
                ..Default::default()
            })
        })
    }

    fn adjust_pitch(
        &mut self,
        clip: impl Into<PitchTarget>,
        notes: &[PitchNote],
        label: &str,
        change: impl Fn(PitchNote) -> Result<PitchEdit, EditError>,
    ) -> Result<(), EditError> {
        self.group(label, |e| {
            let clip = e.pitch_targets(clip, notes)?;
            let mut source = None;
            for &n in notes {
                let edit = change(n)?;
                let next = [
                    edit.shift,
                    edit.drift_in,
                    edit.drift_out,
                    edit.vibrato,
                    edit.gain,
                    edit.formant,
                ];
                // A joined note can resume behind another person's shorter row.
                // Give that tail its own controls on its first edit.
                let row = e
                    .project
                    .events
                    .get(&clip.source)
                    .and_then(|rows| rows.pitches.get(&n.from))
                    .copied();
                let tail =
                    row.is_none() && n.values() != PitchNote::new(n.from, n.to, n.heard).values();
                let clipped = row.is_some_and(|r| r.to > n.to);
                let current = row.map_or(n, |r| r.piece(n.from, n.to));
                let mut id = None;
                for (((field, value), before), (low, high)) in FIELDS
                    .into_iter()
                    .zip(next)
                    .zip(current.values())
                    .zip(LIMITS)
                {
                    let Some(value) = value else { continue };
                    if !(low..=high).contains(&value) {
                        let hint = match field {
                            Field::SHIFT => "keep the shift within ±2400 cents",
                            Field::VIBRATO => "set vibrato from 0 to 400%",
                            Field::NOTE_GAIN => "set gain from −60 to +12 dB",
                            _ => "keep drift and formant within ±1200 cents",
                        };
                        return Err(EditError::OutOfRange(hint));
                    }
                    if value == before {
                        continue;
                    }
                    if source.is_none() {
                        source = Some(e.pitch_source(&clip, notes)?);
                    }
                    if let Some(source) = source {
                        let id = *id
                            .get_or_insert_with(|| e.put_pitch(source, current, tail || clipped));
                        e.put(id, field, i64::from(value));
                    }
                }
            }
            Ok(())
        })
    }

    pub fn correct_pitch(
        &mut self,
        clip: impl Into<PitchTarget>,
        notes: &[PitchNote],
        scale: PitchScale,
        strength: f64,
    ) -> Result<(), EditError> {
        if !(0.0..=1.0).contains(&strength) {
            return Err(EditError::OutOfRange(
                "choose a correction strength from 0 to 1",
            ));
        }
        self.adjust_pitch(clip, notes, "Correct Pitch", |n| {
            let target = scale.nearest(n.cents()).ok_or(EditError::OutOfRange(
                "choose a root from C to B and a scale with at least one note",
            ))?;
            let shift = n.shift + (f64::from(target - n.cents()) * strength).round() as i32;
            Ok(PitchEdit {
                shift: Some(shift),
                ..Default::default()
            })
        })
    }

    pub fn split_pitch_note(
        &mut self,
        clip: impl Into<PitchTarget>,
        n: PitchNote,
        at: u64,
    ) -> Result<(), EditError> {
        self.group("Split Pitch Note", |e| {
            let clip = e.pitch_targets(clip, &[n])?;
            if at <= n.from || at >= n.to {
                return Err(EditError::OutOfRange(
                    "cut inside a note, away from its edges",
                ));
            }
            let source = e.pitch_source(&clip, &[n])?;
            e.put_pitch(
                source,
                PitchNote {
                    to: at,
                    drift_out: 0,
                    ..n
                },
                true,
            );
            e.put_pitch(
                source,
                PitchNote {
                    from: at,
                    drift_in: 0,
                    ..n
                },
                true,
            );
            Ok(())
        })
    }

    /// Join touching notes, or neighbours across a gap from the full
    /// list returned by [Project::pitch_notes] with analysis.
    pub fn join_pitch_notes(
        &mut self,
        clip: impl Into<PitchTarget>,
        notes: &[PitchNote],
    ) -> Result<(), EditError> {
        self.group("Join Pitch Notes", |e| {
            let clip = e.pitch_targets(clip, notes)?;
            let mut notes = notes.to_vec();
            notes.sort_unstable();
            let skipped = notes
                .windows(2)
                .any(|p| p[0].to != p[1].from && p[0].next_after_gap != Some(p[1].from));
            let mut joined = notes[0];
            joined.to = notes[notes.len() - 1].to;
            // Recheck the shared rows in case another editor cut a note
            // since the selection was made.
            let changed = e.project.pitch_notes(clip.source, &[]).iter().any(|row| {
                row.to > joined.from
                    && row.from < joined.to
                    && notes
                        .binary_search_by_key(&(row.from, row.to), |n| (n.from, n.to))
                        .is_err()
            });
            if notes.len() < 2 || skipped || changed {
                return Err(EditError::Impossible(
                    "select two or more adjacent pitch notes",
                ));
            }
            let source = e.pitch_source(&clip, &notes)?;
            for note in &notes[1..] {
                let id = ObjectId::pitch(source, note.from);
                if e.birth(id).is_some() {
                    e.put(id, Field::DELETED, true);
                }
            }
            e.put_pitch(source, joined, true);
            Ok(())
        })
    }

    /// A saved part on either side can keep the original note divided
    /// after the neighbouring part is reset. Ordinary tuning has no cut.
    pub fn pitch_split_remains(&self, source: SourceId, reset: &[PitchNote]) -> bool {
        let starts: BTreeSet<_> = reset.iter().map(|n| (n.from, n.heard)).collect();
        let ends: BTreeSet<_> = reset.iter().map(|n| (n.to, n.heard)).collect();
        self.project.pitch_notes(source, &[]).iter().any(|part| {
            (starts.contains(&(part.to, part.heard)) || ends.contains(&(part.from, part.heard)))
                && self
                    .document
                    .record(ObjectId::pitch(source, part.from))
                    .is_some_and(|r| r.flag(Field::PITCH_PART))
        })
    }

    pub fn reset_pitch(
        &mut self,
        clip: impl Into<PitchTarget>,
        notes: &[PitchNote],
    ) -> Result<(), EditError> {
        self.group("Reset Pitch", |e| {
            let clip = e.pitch_targets(clip, notes)?;
            let Some(rows) = e.project.events.get(&clip.source) else {
                return Ok(());
            };
            let selected: BTreeMap<_, _> = notes.iter().map(|n| (n.from, n)).collect();
            let mut earlier = rows.pitches.values().peekable();
            let mut covered_until = 0;
            let mut selected_until = 0;
            let mut changes = Vec::new();
            for &n in selected.values() {
                while let Some(row) = earlier.next_if(|row| row.from < n.from) {
                    if selected.contains_key(&row.from) {
                        selected_until = selected_until.max(row.to);
                    } else {
                        covered_until = covered_until.max(row.to);
                    }
                }
                // Deleting a tail would uncover the joined note again. Cover it
                // with neutral controls unless we are removing that row too.
                let covered = covered_until > n.from;
                // pitch_source will give a selected head's tail its own row.
                if covered || selected_until > n.from || rows.pitches.contains_key(&n.from) {
                    changes.push((*n, covered));
                }
            }
            if !changes.is_empty() {
                let source = e.pitch_source(&clip, notes)?;
                for (n, covered) in changes {
                    if covered {
                        e.put_pitch(source, PitchNote::new(n.from, n.to, n.heard), true);
                    } else {
                        e.put(ObjectId::pitch(source, n.from), Field::DELETED, true);
                    }
                }
            }
            Ok(())
        })
    }

    /// Deltas in heard file frames. Unselected neighbours hold their outer
    /// edges. Touching notes share a single marker.
    pub fn move_pitch_notes(
        &mut self,
        clip: impl Into<PitchTarget>,
        notes: &[PitchNote],
        all: &[PitchNote],
        left: i64,
        right: i64,
    ) -> Result<(), EditError> {
        let c = self.pitch_targets(clip, notes)?;
        if left == 0 && right == 0 {
            return Ok(());
        }
        let map = self.project.flex(c.source);
        let mut points = BTreeMap::new();
        let edges = self
            .project
            .flex_edges(&c)
            .ok_or(EditError::WrongKind("choose audio"))?;
        for n in notes {
            let prev = all.iter().filter(|p| p.to <= n.from).max_by_key(|p| p.to);
            let next = all.iter().filter(|p| p.from >= n.to).min_by_key(|p| p.from);
            for p in prev.into_iter().chain(next) {
                for f in [p.from as i64, p.to as i64] {
                    if (edges.0.frame..=edges.1.frame).contains(&f) {
                        points.entry(f).or_insert(0);
                    }
                }
            }
        }
        for n in notes {
            for (f, d) in [(n.from as i64, left), (n.to as i64, right)] {
                // A trim through a note holds the hidden end at the region boundary.
                if (edges.0.frame..=edges.1.frame).contains(&f)
                    && (d != 0 || !points.contains_key(&f))
                {
                    points.insert(f, d);
                }
            }
        }
        let points: Vec<_> = points
            .into_iter()
            .map(|(f, d)| {
                FlexPoint::new(f, (map.heard_at(f as f64).round() as i64).saturating_add(d))
            })
            .collect();
        let moved = map.moved(edges, &points).map_err(|error| {
            if left == 0 || right == 0 || left == right {
                pitch_room(&map, edges, &points, error)
            } else {
                error
            }
        })?;
        let starts: BTreeSet<_> = all.iter().map(|n| n.from as i64).collect();
        // An older Moss did not say which markers are the ends of notes.
        let ends: BTreeSet<_> = all.iter().map(|n| n.to as i64).collect();
        let moved = moved.marking(|f| match ends.contains(&f) || starts.contains(&f) {
            true => !starts.contains(&f),
            false => map.is_release(f),
        });
        if let Some(crate::Choice::Take(take)) = c.chosen.map(|v| v.choice) {
            self.flex_take(&c, take, &moved)
        } else {
            self.group("Move Pitch Notes", |e| e.edit_markers(c.id, &moved))
        }
    }

    pub fn notes_from_audio(
        &mut self,
        clip: impl Into<PitchTarget>,
        notes: &[PitchNote],
        track: Option<TrackId>,
    ) -> Result<ClipId, EditError> {
        self.group("Create MIDI from Flex Pitch", |e| {
            let clip = e.pitch_targets(clip, notes)?;
            let track = match track {
                Some(t) => t,
                None => {
                    let t = e.add_track(TrackKind::Instrument, "", Some(clip.track))?;
                    e.add_slot(
                        t,
                        Device::Instrument {
                            number: 0,
                            name: "Synth".into(),
                        },
                        None,
                        None,
                    )?;
                    t
                }
            };
            let midi = e.add_midi_clip(track, clip.start, clip.length, &clip.name)?;
            let region = e.find_clip(midi)?;
            let rec = e
                .project
                .recording(clip.source)
                .ok_or(EditError::NoSuchSource(clip.source))?;
            let map = e.project.flex(clip.source);
            let tick = |frame| {
                (clip.tick_of_frame(rec, map.heard_at(frame as f64)).round() as Ticks)
                    .clamp(clip.start, clip.end())
                    - clip.start
                    + region.source_start
            };
            let mut written = Vec::new();
            for n in notes {
                let (a, b) = (tick(n.from), tick(n.to));
                let cents = n.cents() + i32::from(clip.transpose) * 100 + i32::from(clip.fine_tune);
                let level = f64::from(n.level.saturating_add(n.gain)) / 10.;
                written.push(NewNote {
                    hold: Default::default(),
                    // The last frame can round to the first tick outside the region.
                    start: a.min(b).min(region.source_end - 1),
                    length: (a - b).abs().max(1),
                    key: (cents as f64 / 100.).round().clamp(0., 127.) as u8,
                    velocity: (127. + level * 2.).round().clamp(1., 127.) as u8,
                });
            }
            e.add_notes(region.source, &written)?;
            e.loop_clips(&[midi], clip.looped)?;
            Ok(midi)
        })
    }

    pub fn set_region_transpose(
        &mut self,
        clips: &[ClipId],
        semitones: i32,
    ) -> Result<(), EditError> {
        self.audio_pitch(clips, Field::TRANSPOSE, semitones, 24, "Transpose Audio")
    }
    pub fn set_region_fine_tune(&mut self, clips: &[ClipId], cents: i32) -> Result<(), EditError> {
        self.audio_pitch(clips, Field::FINE_TUNE, cents, 100, "Fine Tune Audio")
    }
    fn audio_pitch(
        &mut self,
        clips: &[ClipId],
        field: Field,
        value: i32,
        limit: i32,
        label: &str,
    ) -> Result<(), EditError> {
        if !(-limit..=limit).contains(&value) {
            return Err(EditError::OutOfRange(
                "choose −24 to +24 semitones or −100 to +100 cents",
            ));
        }
        self.group(label, |e| {
            for clip in e.find_clips(clips)? {
                if clip.kind != TrackKind::Audio {
                    return Err(EditError::WrongKind("select audio regions"));
                }
                e.put(clip.id, field, i64::from(value));
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clock, FileHash, NewRecording, Person, PersonId, UndoScope};

    fn sync(a: &mut Editor, b: &mut Editor) {
        let changes: Vec<_> = (a.seen() + 1..)
            .zip(a.take_outgoing().into_iter().chain(b.take_outgoing()))
            .collect();
        a.receive(changes.clone()).unwrap();
        b.receive(changes).unwrap();
        assert_eq!(a.project(), b.project());
    }

    fn voices() -> (Editor, Editor, ClipId, SourceId) {
        let editor = |id: u64| {
            Editor::with_session(
                Person {
                    id: PersonId::from_raw(id as u128),
                    name: id.to_string(),
                    colour: None,
                },
                id,
                Clock::fixed(1000),
            )
        };
        let (mut a, mut b) = (editor(1u64), editor(2));
        let track = a.add_track(TrackKind::Audio, "Voice", None).unwrap();
        a.set_track_flex(track, Some(FlexMode::Pitch)).unwrap();
        let clip = a
            .add_recording(
                track,
                NewRecording {
                    file: FileHash([7; 32]),
                    frames: 192000,
                    beat_zero: 0,
                    bpm: None,
                    follow_tempo: false,
                },
                0,
                0,
                "Voice",
            )
            .unwrap();
        sync(&mut a, &mut b);
        let source = a.project().clip(clip).unwrap().source;
        (a, b, clip, source)
    }

    #[test]
    fn last_frame_of_a_melody_cannot_add_a_bar_to_the_midi_region() {
        let (mut e, _, clip, _) = voices();
        e.set_bpm(crate::Bpm::new(60.).unwrap()).unwrap();
        let end = e.project().clip(clip).unwrap().end();
        let last = PitchNote::new(191999, 192000, 6000);
        let midi = e.notes_from_audio(clip, &[last], None).unwrap();
        let region = e.project().clip(midi).unwrap();
        assert_eq!(region.end(), end);
        assert!(e.project().notes(region.source)[0].start < region.source_end);
    }

    #[test]
    fn a_join_keeps_its_tail_when_the_head_changes() {
        let sung = [
            PitchNote::new(0, 48000, 6000),
            PitchNote::new(48000, 96000, 6200),
        ];
        for edit in 0..4 {
            let (mut a, mut b, c, s) = voices();
            a.split_pitch_note(c, sung[0], 24000).unwrap();
            b.rename_track(b.project().clip(c).unwrap().track, "Solo")
                .unwrap();
            b.join_pitch_notes(c, &sung).unwrap();
            let joined = b.project().pitch_notes(s, &[]);
            b.tune_notes(
                c,
                &joined,
                PitchEdit {
                    shift: Some(100),
                    gain: Some(-30),
                    drift_in: Some(-200),
                    drift_out: Some(80),
                    ..Default::default()
                },
            )
            .unwrap();
            sync(&mut a, &mut b);
            let shown = a.project().pitch_notes(s, &sung);
            let tail = PitchNote {
                shift: 100,
                gain: -30,
                drift_out: 80,
                ..PitchNote::new(48000, 96000, 6000)
            };
            assert_eq!(shown[2], tail);
            assert_eq!(shown[0].drift_out, 0);
            match edit {
                0 => a.split_pitch_note(c, shown[0], 12000).unwrap(),
                1 => a.join_pitch_notes(c, &shown[..2]).unwrap(),
                2 => a.reset_pitch(c, &shown[..1]).unwrap(),
                _ => a.shift_pitch(c, &shown[..1], 50).unwrap(),
            }
            sync(&mut a, &mut b);
            assert_eq!(
                b.project().pitch_notes(s, &sung).last(),
                Some(&tail),
                "{edit}"
            );
            a.undo(UndoScope::Edits).unwrap();
            sync(&mut a, &mut b);
            assert_eq!(b.project().pitch_notes(s, &sung), shown);
            a.reset_pitch(c, &shown).unwrap();
            sync(&mut a, &mut b);
            assert_eq!(b.project().pitch_notes(s, &sung), sung);
        }
    }

    #[test]
    fn concurrent_splits_keep_drift_only_at_the_two_outer_ends() {
        let (mut a, mut b, c, s) = voices();
        let n = PitchNote {
            drift_in: 150,
            drift_out: -300,
            ..PitchNote::new(0, 72000, 6000)
        };
        a.restore_pitch(c, &[n]).unwrap();
        sync(&mut a, &mut b);
        a.split_pitch_note(c, n, 24000).unwrap();
        b.split_pitch_note(c, n, 48000).unwrap();
        sync(&mut a, &mut b);
        let parts = b.project().pitch_notes(s, &[]);
        assert_eq!(
            parts
                .iter()
                .map(|p| (p.from, p.to, p.drift_in, p.drift_out))
                .collect::<Vec<_>>(),
            [
                (0, 24000, 150, 0),
                (24000, 48000, 0, 0),
                (48000, 72000, 0, -300)
            ]
        );
    }

    #[test]
    fn join_can_cross_a_breath_but_checks_for_new_edits_in_the_gap() {
        let (mut a, _, c, s) = voices();
        let sung = [
            PitchNote::new(0, 24000, 6000),
            PitchNote::new(48000, 72000, 6200),
        ];
        let shown = a.project().pitch_notes(s, &sung);
        a.join_pitch_notes(c, &shown).unwrap();
        assert_eq!(
            a.project().pitch_notes(s, &[]),
            [PitchNote::new(0, 72000, 6000)]
        );
        a.undo(UndoScope::Edits).unwrap();
        a.shift_pitch(c, &[PitchNote::new(24000, 48000, 6100)], 20)
            .unwrap();
        assert!(a.join_pitch_notes(c, &shown).is_err());
    }

    #[test]
    fn join_cannot_skip_a_sung_note_even_if_it_has_no_edits() {
        let (mut a, _, c, s) = voices();
        let sung = [
            PitchNote::new(0, 48000, 6000),
            PitchNote::new(48000, 96000, 6200),
            PitchNote::new(96000, 144000, 6400),
        ];
        a.shift_pitch(c, &sung[2..], 35).unwrap();
        for middle in [false, true] {
            if middle {
                a.shift_pitch(c, &sung[1..2], 20).unwrap();
            }
            let shown = a.project().pitch_notes(s, &sung);
            assert!(a.join_pitch_notes(c, &[shown[2], shown[0]]).is_err());
            assert_eq!(a.project().pitch_notes(s, &sung), shown);
        }
    }

    #[test]
    fn stationary_pitch_notes_leave_follow_tempo_off() {
        let (mut e, _, c, _) = voices();
        let notes = [PitchNote::new(12000, 48000, 6000)];
        let before = e.document().clone();
        e.move_pitch_notes(c, &notes, &notes, 0, 0).unwrap();
        assert_eq!(&before, e.document());
    }
}
