//! Arrangement edits read one snapshot. No intermediate cut, move or change of
//! tempo is visible to the next part of the edit.

use std::collections::{BTreeMap, BTreeSet};

use super::{keys_between, title};
use crate::project::arrangement::length_of;
use crate::project::value::Birth;
use crate::{
    Automated, ChangeKind, Clip, ClipId, CompId, Curve, EditError, Editor, Field, Loop, MAX_TIME,
    MarkerId, Motion, ObjectId, Placement, Point, SongSectionId, SourceId, Ticks, TrackKind, Value,
};

const MISSING_MARKER: EditError =
    EditError::Impossible("This marker is gone. Select another marker.");
const MISSING_SECTION: EditError =
    EditError::Impossible("This section is gone. Select another section.");
const TOO_LONG: EditError = EditError::OutOfRange(
    "The song would be too long. Shorten the arrangement or move the last events earlier.",
);

fn within_song(tick: Ticks) -> Result<Ticks, EditError> {
    if tick > MAX_TIME {
        Err(TOO_LONG)
    } else {
        Ok(tick)
    }
}

fn marker_tick(tick: Ticks) -> Result<Ticks, EditError> {
    if (0..=MAX_TIME).contains(&tick) {
        Ok(tick)
    } else {
        Err(EditError::OutOfRange(
            "Place the marker within the project, at tick zero or later.",
        ))
    }
}

fn check_length(length: Ticks) -> Result<(), EditError> {
    if length < 1 {
        return Err(EditError::OutOfRange(
            "Give each section at least one tick.",
        ));
    }
    within_song(length)?;
    Ok(())
}

impl Editor {
    pub fn add_marker(&mut self, tick: Ticks, name: &str) -> Result<MarkerId, EditError> {
        self.edit(ChangeKind::Edit, "New Marker", |e| {
            Ok(e.new_marker(marker_tick(tick)?, name))
        })
    }

    fn new_marker(&mut self, tick: Ticks, name: &str) -> MarkerId {
        let id = MarkerId(self.new_id());
        self.put(
            id,
            Field::BIRTH,
            Birth::Marker {
                tick,
                author: self.me,
            },
        );
        if !name.trim().is_empty() {
            self.put(id, Field::NAME, name.trim());
        }
        id
    }

    fn marker_time(&self, id: MarkerId) -> Result<Ticks, EditError> {
        self.project
            .markers()
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.tick)
            .ok_or(MISSING_MARKER)
    }

    pub fn rename_marker(&mut self, id: MarkerId, name: &str) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Rename Marker", |e| {
            e.marker_time(id)?;
            e.put(
                id,
                Field::NAME,
                (!name.trim().is_empty()).then_some(name.trim()),
            );
            Ok(())
        })
    }

    pub fn colour_markers(
        &mut self,
        ids: &[MarkerId],
        colour: Option<u32>,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Marker Color", |e| {
            for &id in ids {
                e.marker_time(id)?;
                e.put(id, Field::COLOUR, colour.map(i64::from));
            }
            Ok(())
        })
    }

    pub fn move_markers(&mut self, ids: &[MarkerId], by: Ticks) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, &title("Move", ids.len(), "Marker"), |e| {
            for &id in ids {
                let tick = marker_tick(e.marker_time(id)?.saturating_add(by))?;
                if by != 0 {
                    e.put(id, Field::START, tick);
                }
            }
            Ok(())
        })
    }

    pub fn delete_markers(&mut self, ids: &[MarkerId]) -> Result<(), EditError> {
        self.edit(
            ChangeKind::Edit,
            &title("Delete", ids.len(), "Marker"),
            |e| {
                for &id in ids {
                    e.marker_time(id)?;
                    e.put(id, Field::DELETED, true);
                }
                Ok(())
            },
        )
    }

    fn section_index(&self, id: SongSectionId) -> Result<usize, EditError> {
        self.project
            .song_sections()
            .iter()
            .position(|s| s.id == id)
            .ok_or(MISSING_SECTION)
    }

    fn new_section(&mut self, name: &str, length: Ticks) -> SongSectionId {
        let id = SongSectionId(self.new_id());
        self.put(id, Field::BIRTH, Birth::SongSection { length });
        if !name.trim().is_empty() {
            self.put(id, Field::NAME, name.trim());
        }
        id
    }

    /// Assign keys only to the inserted sections unless the gap is exhausted.
    fn order_sections(&mut self, order: &[SongSectionId], at: usize, count: usize) {
        let key = |id: SongSectionId| {
            self.document
                .record(id.0)
                .and_then(|r| r.integer(Field::ORDER))
                .unwrap_or_default()
        };
        let left = at.checked_sub(1).map(|i| key(order[i]));
        let right = order.get(at + count).copied().map(key);
        let (ids, keys) = match keys_between(left, right, count) {
            Some(keys) => (&order[at..at + count], keys),
            None => (
                order,
                keys_between(None, None, order.len()).unwrap_or_default(),
            ),
        };
        for (&id, key) in ids.iter().zip(keys) {
            self.put(id, Field::ORDER, key);
        }
    }

    fn insert_section(&mut self, at: usize, name: &str, length: Ticks) -> SongSectionId {
        let id = self.new_section(name, length);
        let mut order: Vec<_> = self.project.song_sections().iter().map(|s| s.id).collect();
        order.insert(at, id);
        self.order_sections(&order, at, 1);
        id
    }

    /// Append after the last section, regardless of the playhead.
    pub fn add_song_section(
        &mut self,
        name: &str,
        length: Ticks,
    ) -> Result<SongSectionId, EditError> {
        self.edit(ChangeKind::Edit, "New Section", |e| {
            check_length(length)?;
            let sections = e.project.song_sections();
            within_song(sections.last().map_or(0, |s| s.start + s.length) + length)?;
            Ok(e.insert_section(sections.len(), name, length))
        })
    }

    pub fn rename_song_section(&mut self, id: SongSectionId, name: &str) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Rename Section", |e| {
            e.section_index(id)?;
            e.put(
                id,
                Field::NAME,
                (!name.trim().is_empty()).then_some(name.trim()),
            );
            Ok(())
        })
    }

    pub fn colour_song_sections(
        &mut self,
        ids: &[SongSectionId],
        colour: Option<u32>,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Section Color", |e| {
            for &id in ids {
                e.section_index(id)?;
                e.put(id, Field::COLOUR, colour.map(i64::from));
            }
            Ok(())
        })
    }

    /// Move the shared border without moving the music.
    pub fn resize_song_section(
        &mut self,
        id: SongSectionId,
        length: Ticks,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Resize Section", |e| {
            check_length(length)?;
            let i = e.section_index(id)?;
            let sections = e.project.song_sections();
            let old = &sections[i];
            if old.length == length {
                return Ok(());
            }
            within_song(old.start + length)?;
            if let Some(next) = sections.get(i + 1) {
                let (next, rest) = (next.id, next.length + old.length - length);
                check_length(rest)?;
                e.drag_border(next, Field::LEFT, rest);
            }
            e.drag_border(id, Field::RIGHT, length);
            Ok(())
        })
    }

    /// Gives a section this length by moving one of its borders.
    fn drag_border(&mut self, id: SongSectionId, side: Field, length: Ticks) {
        let Some(record) = self.document.record(id.0) else {
            return;
        };
        let Some(Birth::SongSection { length: first }) = record.birth() else {
            return;
        };
        let more = length.saturating_sub(length_of(record, *first));
        let way = record.integer(side).unwrap_or_default();
        let way = match side == Field::LEFT {
            true => way.saturating_sub(more),
            false => way.saturating_add(more),
        };
        self.put(id, side, way);
    }

    /// Empty if it is only called by its number.
    fn written_name(&self, id: ObjectId) -> String {
        let record = self.document.record(id);
        record.map_or_else(String::new, |r| r.text(Field::NAME).to_owned())
    }

    /// Split only the frame, at an absolute time on the timeline.
    pub fn split_song_section(
        &mut self,
        id: SongSectionId,
        at: Ticks,
    ) -> Result<SongSectionId, EditError> {
        self.edit(ChangeKind::Edit, "Split Section", |e| {
            let i = e.section_index(id)?;
            let s = &e.project.song_sections()[i];
            if at <= s.start || at >= s.start + s.length {
                return Err(EditError::OutOfRange(
                    "Place the split inside the selected section, away from either edge.",
                ));
            }
            let left = at - s.start;
            let (name, length) = (e.written_name(id.0), s.length - left);
            let colour = s.colour;
            let right = e.insert_section(i + 1, &name, length);
            e.put(right, Field::COLOUR, colour.map(i64::from));
            e.drag_border(id, Field::RIGHT, left);
            Ok(right)
        })
    }

    /// Insert in song order before the given section, or at the end.
    pub fn move_song_sections(
        &mut self,
        ids: &[SongSectionId],
        before: Option<SongSectionId>,
    ) -> Result<(), EditError> {
        self.rearrange(ids, Action::Move(before)).map(drop)
    }

    pub fn copy_song_sections(
        &mut self,
        ids: &[SongSectionId],
        before: Option<SongSectionId>,
    ) -> Result<Vec<SongSectionId>, EditError> {
        self.rearrange(ids, Action::Copy(before))
    }

    /// The first Delete empties the regions, leaving all global lanes intact.
    pub fn clear_song_sections(&mut self, ids: &[SongSectionId]) -> Result<(), EditError> {
        self.rearrange(ids, Action::Clear).map(drop)
    }

    pub fn remove_song_sections(&mut self, ids: &[SongSectionId]) -> Result<(), EditError> {
        self.rearrange(ids, Action::Remove).map(drop)
    }
}

#[derive(Clone, Copy)]
enum Action {
    Move(Option<SongSectionId>),
    Copy(Option<SongSectionId>),
    Clear,
    Remove,
}

/// A half-open stretch of the old song, translated by `by`. The last one
/// includes the rest of the timeline, even when there are no more regions.
#[derive(Clone, Copy, Debug)]
struct Block {
    from: Ticks,
    to: Ticks,
    by: Ticks,
    copy: bool,
}

impl Block {
    fn push(blocks: &mut Vec<Self>, from: Ticks, to: Ticks, at: Ticks, copy: bool) {
        let by = at - from;
        if let Some(last) = blocks.last_mut()
            && last.to == from
            && last.by == by
            && last.copy == copy
        {
            last.to = to;
        } else {
            blocks.push(Self { from, to, by, copy });
        }
    }

    fn points<'a>(&self, list: &'a [Point]) -> &'a [Point] {
        let index = |tick| list.partition_point(|p| p.tick < tick);
        &list[index(self.from)..index(self.to)]
    }
}

impl Editor {
    fn rearrange(
        &mut self,
        ids: &[SongSectionId],
        action: Action,
    ) -> Result<Vec<SongSectionId>, EditError> {
        let (verb, before) = match action {
            Action::Move(before) => ("Move", before),
            Action::Copy(before) => ("Copy", before),
            Action::Clear => ("Clear", None),
            Action::Remove => ("Remove", None),
        };
        let selected: BTreeSet<_> = ids.iter().copied().collect();
        self.edit(
            ChangeKind::Edit,
            &title(verb, selected.len(), "Section"),
            |e| {
                let sections = e.project.song_sections().to_vec();
                let place = before
                    .map(|id| e.section_index(id))
                    .transpose()?
                    .unwrap_or(sections.len());
                let picked: Vec<_> = sections
                    .iter()
                    .filter(|s| selected.contains(&s.id))
                    .collect();
                if picked.len() != selected.len() {
                    return Err(MISSING_SECTION);
                }
                if picked.is_empty() {
                    return Ok(Vec::new());
                }
                let copying = matches!(action, Action::Copy(_));
                let clearing = matches!(action, Action::Clear);
                let mut copies = Vec::new();
                let mut order = Vec::new();
                let mut blocks = Vec::new();
                let mut removed = Vec::new();
                let mut at = 0;
                let mut insertion = 0;
                for i in 0..=sections.len() {
                    if i == place && matches!(action, Action::Move(_) | Action::Copy(_)) {
                        insertion = order.len();
                        for s in &picked {
                            let id = if copying {
                                let id = e.new_section(&e.written_name(s.id.0), s.length);
                                e.put(id, Field::COLOUR, s.colour.map(i64::from));
                                copies.push(id);
                                id
                            } else {
                                s.id
                            };
                            order.push(id);
                            Block::push(&mut blocks, s.start, s.start + s.length, at, copying);
                            at += s.length;
                        }
                    }
                    let Some(s) = sections.get(i) else { break };
                    if selected.contains(&s.id) && !copying {
                        if clearing {
                            at += s.length;
                        }
                        if matches!(action, Action::Remove) {
                            e.put(s.id, Field::DELETED, true);
                            Block::push(&mut removed, s.start, s.start + s.length, s.start, false);
                        }
                        continue;
                    }
                    order.push(s.id);
                    Block::push(&mut blocks, s.start, s.start + s.length, at, false);
                    at += s.length;
                }
                within_song(at)?;
                if matches!(action, Action::Move(_) | Action::Copy(_)) {
                    if order.iter().copied().eq(sections.iter().map(|s| s.id)) {
                        return Ok(copies);
                    }
                    e.order_sections(&order, insertion, picked.len());
                }
                let end = sections.last().map_or(0, |s| s.start + s.length);
                Block::push(&mut blocks, end, MAX_TIME + 1, at, false);
                if !clearing {
                    e.arrange_markers(&blocks, &removed)?;
                    e.arrange_signatures(
                        &blocks,
                        e.project.bars().signatures().collect(),
                        Self::put_signature,
                    )?;
                    e.arrange_signatures(
                        &blocks,
                        e.project.keys().chosen().collect(),
                        Self::put_key,
                    )?;
                    e.arrange_chords(&blocks)?;
                    e.arrange_curves(&blocks, &removed)?;
                }
                e.arrange_regions(&blocks)?;
                Ok(copies)
            },
        )
    }

    fn arrange_markers(&mut self, blocks: &[Block], removed: &[Block]) -> Result<(), EditError> {
        for m in self.project.markers().to_vec() {
            if removed.iter().any(|b| (b.from..b.to).contains(&m.tick)) {
                self.put(m.id, Field::DELETED, true);
            }
            for b in blocks.iter().filter(|b| (b.from..b.to).contains(&m.tick)) {
                let tick = within_song(m.tick + b.by)?;
                if b.copy {
                    let id = self.new_marker(tick, &self.written_name(m.id.0));
                    self.put(id, Field::COLOUR, m.colour.map(i64::from));
                } else if b.by != 0 {
                    self.put(m.id, Field::START, tick);
                }
            }
        }
        Ok(())
    }

    fn arrange_signatures<S: Copy + Eq>(
        &mut self,
        blocks: &[Block],
        old: Vec<(Ticks, S)>,
        put: fn(&mut Self, Ticks, Option<S>) -> Result<(), EditError>,
    ) -> Result<(), EditError> {
        let mut next = BTreeMap::new();
        for b in blocks {
            let first = old.partition_point(|&(t, _)| t <= b.from) - 1;
            let signature = old[first].1;
            if next.last_key_value().map(|(_, v)| *v) != Some(signature) {
                next.insert(b.from + b.by, signature);
            }
            for &(tick, signature) in old[first..].iter().take_while(|(t, _)| *t < b.to) {
                // Tick zero always has a signature, even when nobody set one.
                if tick >= b.from && tick > 0 {
                    next.insert(within_song(tick + b.by)?, signature);
                }
            }
        }
        for (tick, _) in old {
            if !next.contains_key(&tick) {
                put(self, tick, None)?;
            }
        }
        for (tick, signature) in next {
            put(self, tick, Some(signature))?;
        }
        Ok(())
    }

    fn arrange_chords(&mut self, blocks: &[Block]) -> Result<(), EditError> {
        for c in self.project.chords().to_vec() {
            let pieces = blocks.iter().filter_map(|b| {
                let from = c.start.max(b.from);
                let to = c.end().min(b.to);
                (from < to).then_some((b, from, to))
            });
            // As with regions, keep the id on the first surviving source part.
            let original = pieces
                .clone()
                .filter(|(b, _, _)| !b.copy)
                .map(|(_, from, _)| from)
                .min();
            for (b, from, to) in pieces {
                within_song(to + b.by)?;
                if !b.copy && Some(from) == original {
                    if b.by != 0 || from != c.start || to == b.to {
                        self.place_chord(c, from..to, b.by);
                    }
                } else {
                    self.new_chord(from + b.by, to - from, c.chord);
                }
            }
            if original.is_none() {
                self.remove_hidden_chords(c.start);
                self.put(c.id, Field::DELETED, true);
            }
        }
        Ok(())
    }
}

impl Editor {
    fn arrange_curves(&mut self, blocks: &[Block], removed: &[Block]) -> Result<(), EditError> {
        // Only document points live on the timeline. The other lanes are
        // controllers in MIDI sources, already travelling with their regions.
        let lanes = self.project.points.clone();
        self.arrange_tempo(blocks)?;
        for (of, lane) in lanes {
            for b in removed {
                for p in b.points(&lane.list) {
                    self.put(p.id, Field::DELETED, true);
                }
            }
            if of == Automated::Tempo {
                continue;
            }
            let mut edges = Vec::new();
            for b in blocks {
                let inside = b.points(&lane.list);
                border_points(&mut edges, *b, inside, &lane.curve);
                for p in inside {
                    self.translate_point(of, p, *b)?;
                }
            }
            for edge in needed_edges(edges, of.motion()) {
                self.put_point(of, edge.tick, edge.value)?;
            }
        }
        Ok(())
    }

    fn translate_point(
        &mut self,
        of: Automated,
        point: &Point,
        b: Block,
    ) -> Result<crate::PointId, EditError> {
        let tick = within_song(point.tick + b.by)?;
        if b.copy {
            return self.put_point(of, tick, point.value);
        }
        if b.by != 0 {
            self.put(point.id, Field::START, tick);
        }
        Ok(point.id)
    }

    fn arrange_tempo(&mut self, blocks: &[Block]) -> Result<(), EditError> {
        let of = Automated::Tempo;
        let tempo = self.project.tempo().clone();
        let points: Vec<_> = self.project.tempo_points().collect();
        let index = |tick| points.partition_point(|p| p.tick < tick);
        let mut last = self.project.bpm();
        for b in blocks {
            let at = b.from + b.by;
            let bpm = tempo.bpm_at(b.from as f64);
            let inside = &points[index(b.from)..index(b.to)];
            if inside.first().is_none_or(|p| p.tick != b.from) {
                if at == 0 {
                    self.start_tempo(bpm, None);
                } else if bpm != last {
                    self.put_point(of, at, bpm.get())?;
                }
            }

            // Whole ramps stay editable. One that is cut gets the exact steps
            // heard before.
            let mut flat_from = b.from;
            for (i, p) in inside.iter().enumerate() {
                self.tempo_steps(&tempo, flat_from, p.tick, b.by)?;
                let end = inside.get(i + 1).map(|next| next.tick);
                // After the last of all points there is nothing to cut.
                let bend = p.bend.filter(|_| end.is_some() || b.to > MAX_TIME);
                flat_from = match end {
                    Some(end) if bend.is_some() => end,
                    _ => p.tick,
                };
                let tick = within_song(p.tick + b.by)?;
                let own = p.id.filter(|_| !b.copy);
                if end == Some(p.tick) {
                    // Two people have put one in the same place. The other is heard.
                    match own {
                        Some(id) if tick == 0 => self.put(id, Field::DELETED, true),
                        Some(id) if b.by != 0 => self.put(id, Field::START, tick),
                        _ => {}
                    }
                    continue;
                }
                if tick == 0 {
                    self.start_tempo(p.bpm, bend);
                    if let Some(id) = own {
                        self.put(id, Field::DELETED, true);
                    }
                    continue;
                }
                let id = match own {
                    Some(id) => {
                        // Somebody else may be moving it just now.
                        if b.by != 0 {
                            self.put(id, Field::START, tick);
                        }
                        id
                    }
                    // The start of the song is no point, and needs none here if
                    // it changes nothing.
                    None if p.id.is_none() && p.bpm == last && bend.is_none() => continue,
                    None => self.put_point(of, tick, p.bpm.get())?,
                };
                self.put(id, Field::BEND, bend);
            }
            self.tempo_steps(&tempo, flat_from, b.to, b.by)?;
            last = tempo.bpm_at((b.to - 1) as f64);
        }
        Ok(())
    }

    fn start_tempo(&mut self, bpm: crate::Bpm, bend: Option<f64>) {
        if self.project.bpm() != bpm {
            self.put(ObjectId::PROJECT, Field::BPM, bpm.get());
        }
        self.put(ObjectId::PROJECT, Field::BEND, bend);
    }

    /// The changes between two times as points, `by` later.
    pub(super) fn tempo_steps(
        &mut self,
        tempo: &crate::TempoMap,
        mut from: Ticks,
        to: Ticks,
        by: Ticks,
    ) -> Result<(), EditError> {
        while let Some(tick) = tempo.next_change(from as f64).filter(|&t| t < to) {
            self.put_point(
                Automated::Tempo,
                within_song(tick + by)?,
                tempo.bpm_at(tick as f64).get(),
            )?;
            from = tick;
        }
        Ok(())
    }
}

/// Only the first and last real points of each block can be neighbours of
/// a new point. Keep those as anchors when simplifying the joins.
#[derive(Clone, Copy)]
struct Edge {
    tick: Ticks,
    value: f64,
    added: bool,
}

fn border_points(edges: &mut Vec<Edge>, b: Block, points: &[Point], curve: &Curve) {
    let mut push = |tick, value, added| {
        edges.push(Edge {
            tick: tick + b.by,
            value,
            added,
        })
    };
    if points.first().is_none_or(|p| p.tick != b.from) {
        push(b.from, curve.at(b.from as f64), true);
    }
    if let Some(p) = points.first() {
        push(p.tick, p.value, false);
    }
    if points.len() > 1
        && let Some(p) = points.last()
    {
        push(p.tick, p.value, false);
    }
    if curve.motion() != Motion::Step
        && b.to <= MAX_TIME
        && b.to - 1 > b.from
        && points.last().is_none_or(|p| p.tick != b.to - 1)
    {
        push(b.to - 1, curve.at((b.to - 1) as f64), true);
    }
}

fn needed_edges(edges: Vec<Edge>, motion: Motion) -> impl Iterator<Item = Edge> {
    let mut kept: Vec<Edge> = Vec::new();
    for next in edges {
        while let Some(mid) = kept.last().filter(|m| m.added) {
            let expected = if kept.len() == 1 {
                next.value
            } else {
                let prev = kept[kept.len() - 2];
                let share = (mid.tick - prev.tick) as f64 / (next.tick - prev.tick) as f64;
                motion.between(prev.value, next.value, share)
            };
            if (mid.value - expected).abs() > 1e-9 {
                break;
            }
            kept.pop();
        }
        kept.push(next);
    }
    if let [.., prev, last] = kept.as_slice()
        && last.added
        && prev.value == last.value
    {
        kept.pop();
    }
    kept.into_iter().filter(|p| p.added)
}

#[derive(Default)]
struct Copies {
    sources: BTreeMap<SourceId, SourceId>,
    comps: BTreeMap<CompId, CompId>,
}

#[derive(Clone, Copy)]
struct Piece {
    block: Block,
    pass: Ticks,
    from: Ticks,
    until: Ticks,
}

impl Block {
    /// A partial first pass cannot be the pattern repeated by the rest.
    /// After it, keep any number of repeats as a single loop.
    fn pieces(self, clip: &Clip, out: &mut Vec<Piece>) {
        let from = self.from.max(clip.start);
        let until = self.to.min(clip.repeats_until);
        if from >= until {
            return;
        }
        let pass = from - (from - clip.start) % clip.length;
        let mut push = |pass, from, until| {
            out.push(Piece {
                block: self,
                pass,
                from,
                until,
            })
        };
        if pass == from {
            push(pass, from, until);
            return;
        }
        let next = pass + clip.length;
        // A cut in the silence after a short repeat leaves that gap intact.
        if from < clip.time.edge(pass, clip.source_start, clip.source_end) {
            push(pass, from, next.min(until));
        }
        if next < until {
            push(next, next, until);
        }
    }
}

impl Editor {
    /// Remove a covered interval with the same cuts as an arrangement edit.
    pub(super) fn uncover(
        &mut self,
        c: &Clip,
        from: Ticks,
        to: Ticks,
        crossed: bool,
    ) -> Result<(), EditError> {
        let mut pieces = Vec::new();
        for (from, to) in [(c.start, from), (to, c.repeats_until)] {
            Block {
                from,
                to,
                copy: false,
                by: 0,
            }
            .pieces(c, &mut pieces);
        }
        if pieces.is_empty() {
            return self.delete_clips(&[c.id]);
        }
        for (i, piece) in pieces.into_iter().enumerate().rev() {
            let id = if i == 0 {
                c.id
            } else {
                self.copy_piece(c, false, &mut Copies::default())?
            };
            self.place_piece(c, id, piece, crossed)?;
            if c.looped == Loop::UntilNext && piece.until > piece.pass + c.length {
                self.put(id, Field::LOOP, Value::Loop(Loop::Until(piece.until)));
            }
            self.settle();
            if c.chosen.is_some() {
                self.put_fallback(id)?;
            }
        }
        Ok(())
    }

    /// Copy only the music in a range. Use the arrangement cuts so fades,
    /// split notes and partial passes keep the same boundaries.
    pub fn duplicate_part(
        &mut self,
        tracks: &[crate::TrackId],
        from: Ticks,
        to: Ticks,
        at: Ticks,
    ) -> Result<Vec<ClipId>, EditError> {
        if !(0..to).contains(&from) || to > MAX_TIME || !(0..=MAX_TIME).contains(&at) {
            return Err(EditError::OutOfRange(
                "Choose a range and destination inside the song.",
            ));
        }
        self.edit(ChangeKind::Edit, "Duplicate Part", |editor| {
            let block = Block {
                from,
                to,
                by: at - from,
                copy: true,
            };
            let mut copies = Copies::default();
            let mut ids = Vec::new();
            let clips: Vec<_> = editor
                .project
                .clips()
                .filter(|c| tracks.contains(&c.track) && c.start < to && c.repeats_until > from)
                .cloned()
                .collect();
            let crossings = (editor.project).crossing_lengths(tracks.iter().copied(), |_| true);
            let mut pieces = Vec::new();
            for c in clips {
                block.pieces(&c, &mut pieces);
                for piece in pieces.drain(..) {
                    let id = editor.copy_piece(&c, true, &mut copies)?;
                    let length = crossings.get(&c.id);
                    editor.place_piece(&c, id, piece, length.is_some())?;
                    if let Some(&ms) = length
                        && piece.until == c.repeats_until
                        && piece.until < to
                    {
                        let tempo = editor.project.tempo();
                        let room = tempo
                            .frames_between(from, piece.until)
                            .min(tempo.frames_between(piece.until, to));
                        if room < ms * crate::SAMPLE_RATE / 2000. {
                            editor.put(id, Field::CROSS_LENGTH, ms);
                        }
                    }
                    if c.looped == Loop::UntilNext {
                        let until = piece.until + block.by;
                        let looped = (piece.until > piece.pass + c.length)
                            .then_some(Value::Loop(Loop::Until(until)));
                        editor.put(id, Field::LOOP, looped);
                    }
                    if c.chosen.is_some() {
                        editor.settle();
                        editor.put_fallback(id)?;
                    }
                    ids.push(id);
                }
            }
            Ok(ids)
        })
    }

    fn arrange_regions(&mut self, blocks: &[Block]) -> Result<(), EditError> {
        let mut copies = Copies::default();
        let mut folders = Vec::new();
        let mut removed_folders = Vec::new();
        let mut loops = Vec::new();
        let mut pieces = Vec::new();
        let clips: Vec<_> = self.project.clips().cloned().collect();
        let crossings = (self.project).crossing_lengths(clips.iter().map(|c| c.track), |_| true);
        for clip in clips {
            pieces.clear();
            for b in blocks {
                b.pieces(&clip, &mut pieces);
            }
            // Keep the original id on the earliest surviving part in source
            // order. Write that part last so all copies see the uncut record.
            let original = pieces
                .iter()
                .filter(|p| !p.block.copy)
                .map(|p| p.from)
                .min();
            pieces.sort_unstable_by_key(|p| !p.block.copy && Some(p.from) == original);
            for &piece in &pieces {
                let own = !piece.block.copy && Some(piece.from) == original;
                let id = if own {
                    clip.id
                } else {
                    self.copy_piece(&clip, piece.block.copy, &mut copies)?
                };
                self.place_piece(&clip, id, piece, crossings.contains_key(&clip.id))?;
                if clip.chosen.is_some() && (piece.from != clip.start || piece.until < clip.end()) {
                    folders.push(id);
                }
                if clip.looped == Loop::UntilNext
                    && piece.from == piece.pass
                    && piece.until >= piece.pass + clip.length
                {
                    loops.push((id, piece.until + piece.block.by));
                }
            }
            if original.is_none() {
                self.put(clip.id, Field::DELETED, true);
                if clip.chosen.is_some() {
                    removed_folders.push(clip);
                }
            }
        }
        self.drop_copied_comps(&removed_folders);
        if !loops.is_empty() || !folders.is_empty() {
            self.settle();
            for id in folders {
                self.put_fallback(id)?;
            }
            // A different neighbour or end of song can shorten or extend
            // Until Next. Pin its end only when it would change the sound.
            for (id, until) in loops {
                let clip = self.find_clip(id)?;
                if clip.repeats_until != until {
                    let value = if until <= clip.end() {
                        Value::Unset
                    } else {
                        Value::Loop(Loop::Until(until))
                    };
                    self.keep_loop_edge(&clip, id, clip.looped);
                    self.put(id, Field::LOOP, value);
                }
            }
        }
        Ok(())
    }

    fn copy_piece(
        &mut self,
        clip: &Clip,
        independent: bool,
        copies: &mut Copies,
    ) -> Result<ClipId, EditError> {
        let id = ClipId(self.new_id());
        self.put(id, Field::BIRTH, Birth::Clip);
        if independent && clip.kind == TrackKind::Instrument {
            let source = self.copy_of_source(clip.source, &mut copies.sources)?;
            self.put(id, Field::SOURCE, Value::Object(source.0));
            self.copy_values(
                clip.id.0,
                id.0,
                &[Field::BIRTH, Field::PLACEMENT, Field::SOURCE],
            );
        } else {
            self.copy_values(clip.id.0, id.0, &[Field::BIRTH, Field::PLACEMENT]);
            if independent {
                self.own_comp(clip, id, &mut copies.comps);
            }
        }
        Ok(id)
    }

    fn place_piece(
        &mut self,
        c: &Clip,
        id: ClipId,
        piece: Piece,
        crossed: bool,
    ) -> Result<(), EditError> {
        let Piece {
            block,
            pass,
            from,
            until,
        } = piece;
        within_song(until + block.by)?;
        if id == c.id && block.by == 0 && from == c.start && until == c.repeats_until {
            return Ok(());
        }
        let is_cut = c.kind == TrackKind::Audio && c.start < block.from;
        let one_pass = pass + c.length;
        let sound_end = c.time.edge(pass, c.source_start, c.source_end);
        let end = one_pass.min(until);
        let partial = from != pass || end < one_pass;
        // Repeats begin at the spacing of the first pass. A later pass in
        // a different tempo may not fill its slot, or may be cut short.
        if !partial && sound_end != one_pass && pass != c.start {
            self.put(
                id,
                Field::PASS_LENGTH,
                Value::PassLength {
                    left: c.source_start,
                    right: c.source_end,
                    ticks: c.length,
                },
            );
        } else if partial && c.fixed_pass {
            self.put(id, Field::PASS_LENGTH, Value::Unset);
        }
        self.keep_loop_edge(c, id, c.looped);
        let anchor = self.cut_piece(c, id, piece, sound_end, crossed);
        let layer = match is_cut {
            true => self.layer_behind(c, block.from),
            false => c.layer,
        };
        let stays = id == c.id && block.by == 0 && pass == c.start && layer == c.layer;
        if !stays || (from != pass && !c.reversed) {
            let placement = Placement {
                at: from + block.by,
                source_tick: anchor,
                layer,
                ..c.placement()
            };
            self.put(id, Field::PLACEMENT, placement);
        }
        if partial {
            self.put(id, Field::LOOP, Value::Unset);
        } else if matches!(c.looped, Loop::Until(_)) {
            let looped = (until > end).then_some(Value::Loop(Loop::Until(until + block.by)));
            self.put(id, Field::LOOP, looped);
        }
        if is_cut {
            // The repeats behind a partial pass must not come out of the stack.
            let offset = (from > block.from).then(|| Value::from(from - block.from));
            self.put(id, Field::LAYER_OFFSET, offset);
        }
        Ok(())
    }

    /// Both source edges are measured against the old, uncut pass.
    fn cut_piece(
        &mut self,
        c: &Clip,
        id: ClipId,
        piece: Piece,
        sound_end: Ticks,
        crossed: bool,
    ) -> Ticks {
        let Piece {
            pass, from, until, ..
        } = piece;
        let one_pass = pass + c.length;
        let end = one_pass.min(until);
        let cut_left = from != pass;
        let cut_right = (cut_left || end < one_pass) && end < sound_end;
        let cut = |tick| c.source_at(pass, tick as f64).round() as Ticks;
        let (low_cut, high_cut, low_at, high_at) = if c.reversed {
            (cut_right, cut_left, end, from)
        } else {
            (cut_left, cut_right, from, end)
        };
        let left = if low_cut {
            cut(low_at).clamp(c.source_start, c.source_end - 1)
        } else {
            c.source_start
        };
        let right = if high_cut {
            cut(high_at).clamp(left + 1, c.source_end)
        } else {
            c.source_end
        };
        if c.kind == TrackKind::Audio && !c.follow_tempo {
            let fraction = |at, edge| {
                let elapsed = c.time.song.frames_between(pass, at) / c.stretch;
                let (origin, elapsed) = if c.reversed {
                    (c.source_end, -elapsed)
                } else {
                    (c.source_start, elapsed)
                };
                let frames =
                    c.time.fraction(origin) + elapsed - c.time.source.frames_between(origin, edge);
                (frames.abs() > 1e-8).then_some(Value::Cut(edge, frames))
            };
            if low_cut {
                self.put(id, Field::LEFT_FRACTION, fraction(low_at, left));
            }
            if high_cut {
                self.put(id, Field::RIGHT_FRACTION, fraction(high_at, right));
            }
        }
        if low_cut || self.written_left(c, id) != left {
            self.put(id, Field::LEFT, left);
        }
        if high_cut {
            self.put(id, Field::RIGHT, right);
        }
        let ms = |a, b| self.project.tempo().frames_between(a, b) * 1000. / crate::SAMPLE_RATE;
        let before = c.fade_in_before_ms + ms(pass, from);
        let after = c.fade_out_after_ms + ms(end, one_pass.min(sound_end));
        if cut_left {
            self.cut_fade(
                id,
                Field::FADE_IN,
                Field::FADE_IN_BEFORE,
                c.fade_in_ms,
                before,
            );
        }
        // Playback suppresses the fade when the loop ends before this pass does.
        let shortened = c.repeats_until < one_pass.min(sound_end);
        if shortened || (cut_right && crossed && one_pass == c.repeats_until) {
            // A centred fade loses its partner at the cut. Turning it into
            // a normal fade would attenuate sound before the old crossing.
            for field in [
                Field::FADE_OUT,
                Field::FADE_OUT_AFTER,
                Field::FADE_TYPE,
                Field::FADE_OUT_CURVE,
            ] {
                self.put(id, field, Value::Unset);
            }
        } else if cut_right {
            self.cut_fade(
                id,
                Field::FADE_OUT,
                Field::FADE_OUT_AFTER,
                c.fade_out_ms,
                after,
            );
        }
        if c.reversed { right } else { left }
    }

    fn cut_fade(&mut self, id: ClipId, fade: Field, offset: Field, length: f64, beyond: f64) {
        if beyond < length {
            self.put(id, offset, beyond);
        } else {
            self.put(id, fade, Value::Unset);
            self.put(id, offset, Value::Unset);
        }
    }
}
