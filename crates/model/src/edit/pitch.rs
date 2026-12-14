//! One row per edited note. The detector and its curve live outside the document.
use crate::table::Record;
use crate::value::Birth;
use crate::{
    Clip, ClipId, Device, EditError, Editor, Field, FlexMode, FlexPoint, NewNote, ObjectId,
    Project, SourceId, Ticks, TrackId, TrackKind, Value,
};
use std::collections::{BTreeMap, BTreeSet};

/// Part of both the local cache key and the shared recipe.
pub const PITCH_VERSION: u8 = 2;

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
    fn birth(self, source: SourceId) -> Birth {
        Birth::PitchNote {
            source,
            from: self.from,
            to: self.to,
            heard: self.heard,
        }
    }
}

impl Project {
    /// Merge the saved rows with local analysis. At each boundary the latest
    /// starting row wins, then the previous one can resume under its tail.
    pub fn pitch_notes(&self, source: SourceId, analysis: &[PitchNote]) -> Vec<PitchNote> {
        let Some(rec) = self.recording(source) else {
            return Vec::new();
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
        let mut result: Vec<PitchNote> = Vec::new();
        let mut previous = None;
        let mut last = 0;
        for (at, start, saved, n) in events {
            if at > last {
                let current = active.last().copied();
                if let Some((_, note)) = current {
                    if previous == current
                        && let Some(tail) = result.last_mut()
                    {
                        tail.to = at
                    } else {
                        result.push(PitchNote {
                            from: last,
                            to: at,
                            ..note
                        });
                    }
                }
                previous = current;
                last = at;
            }
            if start {
                active.insert((saved, n));
            } else {
                active.remove(&(saved, n));
            }
        }
        result
    }
}
impl Editor {
    fn pitch_targets(&self, id: ClipId, notes: &[PitchNote]) -> Result<Clip, EditError> {
        let clip = self.find_clip(id)?;
        if self.find_track(clip.track)?.flex != Some(FlexMode::Pitch) {
            return Err(EditError::Impossible(
                "choose Flex Pitch on the audio track first",
            ));
        }
        self.flexing(id)?;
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

    fn pitch_source(&mut self, clip: &Clip) -> Result<SourceId, EditError> {
        let source = self.unique_recording(clip)?;
        if source != clip.source {
            for p in self.project.flex(clip.source).points() {
                self.put_marker(source, p);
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
                let source = e.pitch_source(&clip)?;
                for &note in notes {
                    e.put_pitch(source, note, true);
                }
            }
            Ok(())
        })
    }

    pub fn tune_notes(
        &mut self,
        clip: ClipId,
        notes: &[PitchNote],
        edit: PitchEdit,
    ) -> Result<(), EditError> {
        self.adjust_pitch(clip, notes, "Tune Notes", |_| Ok(edit))
    }

    pub fn shift_pitch(
        &mut self,
        clip: ClipId,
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
        clip: ClipId,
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
                let current = row.unwrap_or(n);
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
                        source = Some(e.pitch_source(&clip)?);
                    }
                    if let Some(source) = source {
                        let id = *id.get_or_insert_with(|| e.put_pitch(source, n, tail));
                        e.put(id, field, i64::from(value));
                    }
                }
            }
            Ok(())
        })
    }

    pub fn correct_pitch(
        &mut self,
        clip: ClipId,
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
        clip: ClipId,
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
            let source = e.pitch_source(&clip)?;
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

    pub fn join_pitch_notes(&mut self, clip: ClipId, notes: &[PitchNote]) -> Result<(), EditError> {
        self.group("Join Pitch Notes", |e| {
            let clip = e.pitch_targets(clip, notes)?;
            if notes.len() < 2 {
                return Err(EditError::Impossible(
                    "select two or more adjacent pitch notes",
                ));
            }
            let mut notes = notes.to_vec();
            notes.sort_unstable();
            let mut joined = notes[0];
            joined.to = notes[notes.len() - 1].to;
            let source = e.pitch_source(&clip)?;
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

    pub fn reset_pitch(&mut self, clip: ClipId, notes: &[PitchNote]) -> Result<(), EditError> {
        self.group("Reset Pitch", |e| {
            let clip = e.pitch_targets(clip, notes)?;
            let Some(rows) = e.project.events.get(&clip.source) else {
                return Ok(());
            };
            let selected: BTreeMap<_, _> = notes.iter().map(|n| (n.from, n)).collect();
            let mut earlier = rows.pitches.values().peekable();
            let mut covered_until = 0;
            let mut changes = Vec::new();
            for &n in selected.values() {
                while let Some(row) = earlier.next_if(|row| row.from < n.from) {
                    if !selected.contains_key(&row.from) {
                        covered_until = covered_until.max(row.to);
                    }
                }
                // Deleting a tail would uncover the joined note again. Cover it
                // with neutral controls unless we are removing that row too.
                let covered = covered_until > n.from;
                if covered || rows.pitches.contains_key(&n.from) {
                    changes.push((*n, covered));
                }
            }
            if !changes.is_empty() {
                let source = e.pitch_source(&clip)?;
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
        clip: ClipId,
        notes: &[PitchNote],
        all: &[PitchNote],
        left: i64,
        right: i64,
    ) -> Result<(), EditError> {
        let c = self.pitch_targets(clip, notes)?;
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
        self.flex(clip, &points, "Move Pitch Notes")
    }

    pub fn notes_from_audio(
        &mut self,
        clip: ClipId,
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
                    start: a.min(b),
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
