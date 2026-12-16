//! Somebody has cut or joined a region while I have moved it, drawn out its edge or recorded
//! into it. The table gives my edit only to the part that has kept the name of the region:
//! the music tears or plays twice, or a take lies behind an edge. So my computer does the
//! same to the other parts, as if the region had been cut only after my edit. The cut stays
//! as it is, and nobody has to do anything.
//!
//! Where a part belongs is always computed from where the region is now, and from where the
//! one who has cut it had seen it. So it does not matter how many have moved the region, or
//! in which order that arrives. If somebody else has gone on with a part, it is theirs. If
//! both have made the same part, whoever has gone on with it decides.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::Frames;
use crate::change::Write;
use crate::edit::half_of;
use crate::table::Entry;
use crate::value::Birth;
use crate::{
    Change, ChangeId, Clip, ClipId, EditError, Editor, Field, Loop, ObjectId, Placement, Section,
    TakeId, Ticks, TrackKind, Value,
};

/// The label of a step that does to parts what several edits have done to their regions.
const SEVERAL: &str = "Edit Regions";

/// A cut or a join of somebody else, and edits of mine whose author had not seen it.
pub(super) struct Crossed {
    pub by: ChangeId,
    pub mine: Vec<ChangeId>,
}

/// A region that shows a part of what another one had shown.
pub(super) struct Part {
    pub region: ObjectId,
    pub of: ObjectId,
    /// Where it was cut off, in time of the source, if nothing else was done to it.
    pub cut: Option<Ticks>,
}

/// What I have given to a region, and what was there before.
#[derive(Clone)]
struct Wanted {
    new: Value,
    old: Value,
    /// The last change of mine that has done so.
    by: ChangeId,
}

type AllWanted = BTreeMap<(ObjectId, Field), Wanted>;

#[derive(Default)]
struct Todo {
    wanted: AllWanted,
    /// What parts have got already. They can have been cut as well.
    given: AllWanted,
    /// What is in another part now.
    spent: HashSet<(ObjectId, Field)>,
}

/// Which parts of a region get a value that was meant for the whole.
enum Goes {
    /// Those that begin or end where the region did.
    Outer {
        is_end: bool,
    },
    /// The one that shows this time of the source.
    Edge {
        is_left: bool,
    },
    All,
    /// All, so that they lie as before.
    Place,
    /// It cannot be said of a part.
    Nowhere,
}

fn goes(field: Field) -> Goes {
    match field {
        Field::LEFT | Field::RIGHT => Goes::Edge {
            is_left: field == Field::LEFT,
        },
        Field::FADE_IN | Field::FADE_IN_CURVE | Field::FADE_IN_BEFORE => {
            Goes::Outer { is_end: false }
        }
        Field::FADE_OUT
        | Field::FADE_OUT_CURVE
        | Field::FADE_OUT_AFTER
        | Field::FADE_TYPE
        | Field::LOOP => Goes::Outer { is_end: true },
        Field::PLACEMENT => Goes::Place,
        // Whoever deletes a region or turns it round has the other parts before them.
        Field::BIRTH
        | Field::DELETED
        | Field::REVERSE
        | Field::LAYER_OFFSET
        | Field::LEFT_FRACTION
        | Field::RIGHT_FRACTION
        | Field::PASS_LENGTH => Goes::Nowhere,
        _ => Goes::All,
    }
}

impl Editor {
    /// The parts that a change has cut off from regions. `old` says what was there before.
    pub(super) fn cut_by<'a>(
        &'a self,
        change: &Change,
        old: impl Fn(ObjectId, Field) -> &'a Value,
    ) -> Vec<Part> {
        let is_clip = |w: &&Write| self.birth(w.object) == Some(&Birth::Clip);
        let is_edge = |w: &Write| matches!(w.field, Field::LEFT | Field::RIGHT | Field::LOOP);
        let edges = change.writes.iter().filter(|w| is_edge(w)).filter(is_clip);
        let halves = edges.filter_map(|w| match w.value {
            Value::Integer(cut) => Some((half_of(w.object, cut), (w.object, cut))),
            _ => None,
        });
        let halves: HashMap<_, _> = halves.collect();
        let births = change.writes.iter().filter(|w| w.field == Field::BIRTH);
        let born: HashSet<_> = births.map(|w| w.object).collect();
        // A copy of a take folder plays the same take, and a copy of a region the same source.
        let mut music = HashMap::new();
        for write in &change.writes {
            let is_take = write.field == Field::TAKE && write.value != Value::Unset;
            if is_take || write.field == Field::SOURCE && !music.contains_key(&write.object) {
                music.insert(write.object, &write.value);
            }
        }
        // An edit of sections writes the new parts of a region just before the region itself.
        let mut next = HashMap::new();
        let mut parts = Vec::new();
        for write in change.writes.iter().rev() {
            let region = write.object;
            if write.value == Value::Birth(Birth::Clip) {
                let half = halves.get(&region.first_of_same_edit());
                let whole = half.map(|(of, cut)| (*of, Some(*cut)));
                let other = || match music.get(&region) {
                    Some(Value::Object(music)) if !region.is_of_same_edit() => {
                        next.get(music).map(|of| (*of, None))
                    }
                    _ => None,
                };
                if let Some((of, cut)) = whole.or_else(other) {
                    parts.push(Part { region, of, cut });
                }
            } else if is_edge(write) && !born.contains(&region) && is_clip(&write) {
                let take = old(region, Field::TAKE);
                let music = match take {
                    Value::Unset => old(region, Field::SOURCE),
                    _ => take,
                };
                if let Value::Object(music) = music {
                    next.insert(*music, region);
                }
            }
        }
        parts.reverse();
        parts
    }

    /// What these edits have given to regions, except for what is a part of a cut or a join.
    fn wanted(&self, mine: &[ChangeId]) -> AllWanted {
        let is_deleted = |region| {
            let entry = self.document.entry(region, Field::DELETED);
            entry.is_some_and(|entry| entry.value == Value::Flag(true) && !self.is_going(entry))
        };
        let mut wanted = AllWanted::new();
        for step in mine.iter().filter_map(|id| self.history.step(*id)) {
            let shape = self.shape_of(step);
            let born = step.born();
            for (write, before) in step.change.writes.iter().zip(&step.before) {
                let region = write.object;
                let is_cut = || born.contains(&region) || shape.heirs.contains_key(&region);
                if self.birth(region) != Some(&Birth::Clip) || is_cut() {
                    continue;
                }
                // If a region that I have moved has gone into another one, I am told so.
                if shape.frames == Frames::Same && is_deleted(region)
                    || write.field == Field::PLACEMENT && self.only_ties(&step.change, write)
                {
                    continue;
                }
                let before = before.as_ref().map(|entry| entry.value.clone());
                let entry = wanted.entry((region, write.field));
                let entry = entry.or_insert_with(|| Wanted {
                    new: Value::Unset,
                    old: before.unwrap_or(Value::Unset),
                    by: step.change.id,
                });
                (entry.new, entry.by) = (write.value.clone(), step.change.id);
            }
        }
        wanted
    }

    /// What I have moved along only because of this edit of the sections, see
    /// [`Self::do_to_parts`]. It goes with it.
    pub(super) fn moved_along_with(&self, change: &Change) -> Vec<usize> {
        let Some(place) = self.history.place(change.id) else {
            return Vec::new();
        };
        let regions: HashSet<_> = { change.writes.iter() }
            .filter(|w| w.field == Field::PLACEMENT)
            .map(|w| w.object)
            .collect();
        let is_made_from_them = |object: ObjectId| {
            let record = self.document.record(object);
            let step = record.and_then(|record| self.history.step(record.created()));
            step.is_some_and(|step| {
                let by = &step.change;
                let parts = self.cut_by(by, |object, field| self.document.value(object, field));
                let part = parts.iter().find(|part| part.region == object);
                let mut gone = by.writes.iter().filter(|w| w.deletes());
                part.is_some_and(|part| regions.contains(&part.of))
                    || gone.any(|w| regions.contains(&w.object))
            })
        };
        let later = self.history.steps.iter().enumerate().skip(place + 1);
        let along = later.filter(|(_, step)| {
            let label = &step.change.label;
            let mut writes = step.change.writes.iter();
            self.is_by_me(step)
                && (label == SEVERAL || *label == change.label)
                && self.shape_of(step).frames == Frames::Same
                && writes.any(|w| w.field == Field::PLACEMENT && is_made_from_them(w.object))
        });
        along.map(|(place, _)| place).collect()
    }

    /// Cutting off the beginning of a recording ties it to the timeline there. That does not
    /// say that it should stay where it is.
    fn only_ties(&self, change: &Change, write: &Write) -> bool {
        let Value::Placement(new) = write.value else {
            return false;
        };
        let is_edge = |w: &Write| {
            (w.object, w.field) == (write.object, Field::LEFT)
                && w.value == Value::Integer(new.source_tick)
        };
        change.writes.iter().any(is_edge) && self.shape(change, &[]).frames == Frames::Same
    }

    /// If somebody else has moved a region while I have only cut off its beginning, it goes
    /// where they have put it. The same with the end of a loop.
    fn go_along(&mut self, change: &Change, todo: &mut Todo) {
        let placed = change.writes.iter().filter(|w| w.field == Field::PLACEMENT);
        let placed = placed.filter(|w| self.gives_other(change, w, &[Field::PLACEMENT]));
        for write in placed.collect::<Vec<_>>() {
            let region = write.object;
            let has = |field| todo.wanted.contains_key(&(region, field));
            if has(Field::LEFT) && !has(Field::PLACEMENT) {
                let entry = self.document.entry(region, Field::PLACEMENT);
                let tie = entry.and_then(|entry| {
                    let step = self.history.step(entry.stamp)?;
                    let mut writes = step.change.writes.iter();
                    let write = writes.find(|w| (w.object, w.field) == (region, write.field))?;
                    let is_tie = self.is_by_me(step) && self.only_ties(&step.change, write);
                    match entry.value {
                        Value::Placement(tie) if is_tie => Some(tie.source_tick),
                        _ => None,
                    }
                });
                if let Some(tie) = tie {
                    self.put(region, Field::PLACEMENT, write.value.clone());
                    self.settle();
                    if let Some(clip) = self.project.clip(ClipId(region)).cloned() {
                        self.pin(&clip, clip.id, tie);
                    }
                }
            }
            let key = (region, Field::LOOP);
            if let Some(looped) = todo.wanted.get(&key)
                && let Some(value) = self.loop_of(region, region, looped)
            {
                self.put(region, Field::LOOP, value);
                todo.wanted.remove(&key);
                todo.spent.insert(key);
            }
        }
    }

    /// Until when a part of a region repeats now, if I have said so for the whole region. The
    /// time is one of the timeline, and the part can be somewhere else now.
    fn loop_of(&self, part: ObjectId, region: ObjectId, looped: &Wanted) -> Option<Value> {
        let Value::Loop(Loop::Until(until)) = looped.new else {
            return None;
        };
        let place = self.history.place(looped.by)?;
        let by = self.zero_now(part)? - self.past().zero(region, |at| at <= place)?;
        Some(Value::Loop(Loop::Until(until + by)))
    }

    /// Does to all parts of a region what I have done to the region while somebody else has
    /// cut or joined it. One step for each author here.
    pub(super) fn do_to_parts(&mut self, crossed: &[Crossed]) -> Result<(), EditError> {
        let mut authors = Vec::new();
        for id in crossed.iter().flat_map(|crossed| &crossed.mine) {
            let author = self.history.step(*id).map(|step| &step.change.author);
            if let Some(author) = author.filter(|author| !authors.contains(*author)) {
                authors.push(author.clone());
            }
        }
        for author in authors {
            let is_theirs = |id: &&ChangeId| {
                let step = self.history.step(**id);
                step.is_some_and(|step| step.change.author == author)
            };
            let crossed = crossed.iter().map(|crossed| Crossed {
                by: crossed.by,
                mine: crossed.mine.iter().filter(is_theirs).copied().collect(),
            });
            let crossed = crossed.skip_while(|crossed| crossed.mine.is_empty());
            let crossed: Vec<_> = crossed.collect();
            let mut labels = crossed.iter().flat_map(|crossed| &crossed.mine);
            let label = labels.next().map_or("", |id| self.label_of(*id));
            let label = match labels.all(|id| self.label_of(*id) == label) {
                true => label.to_owned(),
                false => SEVERAL.to_owned(),
            };
            let agent = std::mem::replace(&mut self.agent, author.agent);
            let result = self.group(&label, |editor| {
                let mut todo = Todo::default();
                let mut mine: &[ChangeId] = &[];
                for crossed in &crossed {
                    editor.go_on_with_parts(crossed);
                    if mine != crossed.mine {
                        mine = &crossed.mine;
                        todo.wanted = editor.wanted(mine);
                        todo.wanted.retain(|key, _| !todo.spent.contains(key));
                        todo.wanted.extend(todo.given.clone());
                    }
                    editor.do_to_parts_of(crossed.by, &mut todo)?;
                }
                Ok(())
            });
            self.agent = agent;
            result?;
        }
        Ok(())
    }

    /// Somebody else has made the same part as I have, but later, so it begins there as it was
    /// cut off. What I have done to it since is done again. If it was deleted, I am told.
    fn go_on_with_parts(&mut self, crossed: &Crossed) {
        let same = self.history.step(crossed.by).into_iter();
        let same: HashSet<_> = same.flat_map(|by| by.change.made_like_others()).collect();
        if same.is_empty() {
            return;
        }
        let mut made = HashSet::new();
        let mut since = BTreeMap::new();
        for step in crossed.mine.iter().filter_map(|id| self.history.step(*id)) {
            let parts = step.change.made_like_others();
            let parts: HashSet<_> = parts.filter(|part| same.contains(part)).collect();
            for write in &step.change.writes {
                let is_later = made.contains(&write.object) && write.field != Field::DELETED;
                if is_later && !parts.contains(&write.object) {
                    since.insert((write.object, write.field), write.value.clone());
                }
            }
            made.extend(parts);
        }
        for ((part, field), value) in since {
            let entry = self.document.entry(part, field);
            if entry.is_some_and(|entry| entry.stamp == crossed.by) {
                self.put(part, field, value);
            }
        }
    }

    fn do_to_parts_of(&mut self, by: ChangeId, todo: &mut Todo) -> Result<(), EditError> {
        let Some(step) = self.history.step(by) else {
            return Ok(());
        };
        let change = step.change.clone();
        let values = change
            .writes
            .iter()
            .map(|w| ((w.object, w.field), &w.value));
        let values: HashMap<_, _> = values.collect();
        let mut regions = BTreeMap::<_, Vec<_>>::new();
        let parts = self.cut_by(&change, |object, field| {
            let wanted = todo.wanted.get(&(object, field));
            wanted.map_or_else(|| self.document.value(object, field), |wanted| &wanted.old)
        });
        for part in parts {
            regions.entry(part.of).or_default().push(part);
        }
        for (region, parts) in regions {
            let fields = (region, Field(0))..=(region, Field(u16::MAX));
            let fields = todo.wanted.range(fields);
            let fields: Vec<_> = fields
                .map(|((_, f), wanted)| (*f, wanted.clone()))
                .collect();
            if fields.is_empty() {
                continue;
            }
            // As the other one has left it.
            let left = |object, field| match values.get(&(object, field)) {
                Some(value) => (*value).clone(),
                None if object != region => Value::Unset,
                None => match todo.wanted.get(&(object, field)) {
                    Some(wanted) => wanted.old.clone(),
                    None => self.document.value(object, field).clone(),
                },
            };
            let tick = |value: Value, or| match value {
                Value::Integer(tick) => tick,
                _ => or,
            };
            let all = std::iter::once(region).chain(parts.iter().map(|part| part.region));
            let all = all.map(|object| {
                let from = tick(left(object, Field::LEFT), Ticks::MIN);
                (object, from, tick(left(object, Field::RIGHT), Ticks::MAX))
            });
            let all: Vec<_> = all.collect();
            let first = all.iter().map(|(_, from, _)| *from).min();
            let last = all.iter().map(|(_, from, _)| *from).max();
            let clip = self.project.clip(ClipId(region));
            let is_reversed = clip.is_some_and(|clip| clip.reversed);

            let (mut puts, mut spent, mut loops) = (Vec::new(), Vec::new(), Vec::new());
            let mut is_placed = false;
            for (field, wanted) in &fields {
                let new = &wanted.new;
                let mut gets = Vec::new();
                match goes(*field) {
                    Goes::Edge { is_left } => {
                        let edge = tick(new.clone(), if is_left { Ticks::MIN } else { Ticks::MAX });
                        gets.extend(all.iter().map(|(_, from, to)| match is_left {
                            true => edge < *to && (*from < edge || Some(*from) == first),
                            false => *from < edge && (edge < *to || Some(*from) == last),
                        }));
                    }
                    Goes::Outer { is_end } => {
                        let side = if is_end != is_reversed { last } else { first };
                        gets.extend(all.iter().map(|(_, from, _)| Some(*from) == side));
                    }
                    Goes::All => gets.resize(all.len(), true),
                    Goes::Place => is_placed = true,
                    Goes::Nowhere => {}
                }
                for ((object, ..), gets) in all.iter().zip(gets) {
                    let value = if gets {
                        new.clone()
                    } else {
                        left(*object, *field)
                    };
                    puts.push((*object, *field, value, left(*object, *field)));
                    if gets && matches!(new, Value::Loop(Loop::Until(_))) {
                        loops.push((*object, wanted.clone()));
                    }
                    if !gets && *object == region {
                        spent.push((region, *field));
                    }
                }
            }
            for (object, field, value, old) in puts {
                self.give(todo, by, object != region, (object, field), value, old);
            }
            for key in spent {
                todo.wanted.remove(&key);
                todo.spent.insert(key);
            }
            if fields.iter().any(|(field, _)| *field == Field::TAKE) {
                self.settle();
                for part in &parts {
                    if self.project.clip(ClipId(part.region)).is_some() {
                        self.put_fallback(ClipId(part.region))?;
                    }
                }
            }
            if is_placed {
                self.settle();
                let moved = self.shifted(region, by);
                let stays = !values.contains_key(&(region, Field::PLACEMENT));
                for part in &parts {
                    let old = values.get(&(part.region, Field::PLACEMENT));
                    let Some(&&Value::Placement(old)) = old else {
                        continue;
                    };
                    let half = part.cut.and_then(|cut| self.place_of_half(region, cut));
                    // Nobody sees the region now if somebody else has joined it.
                    let is_whole = part.cut.is_some() || stays;
                    let place = half.or_else(|| Some(old.later(moved.filter(|_| is_whole)?)));
                    if let Some(place) = place {
                        let key = (part.region, Field::PLACEMENT);
                        self.give(todo, by, true, key, place.into(), old.into());
                    }
                }
            }
            for (part, looped) in loops {
                if let Some(value) = self.loop_of(part, region, &looped) {
                    let key = (part, Field::LOOP);
                    self.give(todo, by, part != region, key, value, Value::Unset);
                }
            }
        }
        self.go_along(&change, todo);
        // What was joined goes along if all that is in it has gone the same way.
        let gone = change
            .writes
            .iter()
            .filter(|w| w.deletes() && self.is_clip(w.object));
        let is_moved = |w: &Write| todo.wanted.contains_key(&(w.object, Field::PLACEMENT));
        let is_mine = gone.clone().any(is_moved);
        let mut shifts = gone.map(|w| self.shifted(w.object, by));
        if let Some(Some(by_ticks)) = shifts.next().filter(|_| is_mine)
            && shifts.all(|other| other == Some(by_ticks))
        {
            for write in &change.writes {
                if let Value::Placement(old) = write.value
                    && values.contains_key(&(write.object, Field::BIRTH))
                {
                    let key = (write.object, Field::PLACEMENT);
                    let place = old.later(by_ticks);
                    self.give(todo, by, true, key, place.into(), old.into());
                }
            }
        }
        Ok(())
    }

    /// How far a region is now from where the author of this change had it, whoever has moved
    /// it. So everybody who has done it gives the same place to what was made from it.
    fn shifted(&self, region: ObjectId, by: ChangeId) -> Option<Ticks> {
        let change = &self.history.step(by)?.change;
        let then = self.past().zero(region, |at| self.knew(change, at))?;
        Some(self.zero_now(region)? - then)
    }

    /// Where the zero of the source of a region is, without what is taken back.
    pub(super) fn zero_now(&self, region: ObjectId) -> Option<Ticks> {
        let now = self.document.entry(region, Field::PLACEMENT)?;
        match &now.value {
            Value::Placement(place) if !self.is_going(now) => Some(place.zero()),
            _ => (self.past()).zero(region, |at| self.stays(at, &self.history.steps[at])),
        }
    }

    /// What a change of mine has made of regions that somebody else has moved without knowing
    /// it, and how far. The other computer moves it along, see [`Self::do_to_parts`].
    pub(super) fn following(&self, change: &Change) -> HashMap<ObjectId, Ticks> {
        let Some(place) = self.history.place(change.id) else {
            return HashMap::new();
        };
        let number = self.history.steps[place].number;
        let shift = |region: ObjectId| {
            let now = self.document.entry(region, Field::PLACEMENT)?;
            let by = self.history.step(now.stamp)?;
            let is_blind = number.is_none_or(|n| n > by.change.seen);
            let Value::Placement(now) = now.value else {
                return None;
            };
            let follows = by.has_arrived && by.change.is_looked_after() && is_blind;
            let then = self.past().zero(region, |at| at <= place)?;
            follows.then_some(now.zero() - then)
        };
        let parts = self.cut_by(change, |object, field| self.document.value(object, field));
        let halves = parts.iter().filter(|part| part.cut.is_some());
        let halves = halves.filter_map(|part| Some((part.region, shift(part.of)?)));
        let mut following: HashMap<_, _> = halves.collect();
        let gone = change
            .writes
            .iter()
            .filter(|w| w.deletes() && self.is_clip(w.object));
        let mut shifts = gone.map(|w| shift(w.object));
        if let Some(Some(by)) = shifts.next()
            && shifts.all(|other| other == Some(by))
        {
            let births = change.writes.iter().filter(|w| w.field == Field::BIRTH);
            following.extend(births.map(|w| (w.object, by)));
        }
        following
    }

    /// What I have recorded into regions, and no region shows any more, gets regions of its
    /// own. Returns these, each with the change that has recorded it.
    pub(super) fn show_recordings(
        &mut self,
        mine: impl Iterator<Item = ChangeId>,
    ) -> Vec<(ChangeId, ClipId)> {
        let mut shown = Vec::new();
        for id in mine {
            let Some(step) = self.history.step(id) else {
                continue;
            };
            for (clip, section) in self.hidden_in(&step.change) {
                shown.push((id, self.show_section(&clip, &section)));
            }
            self.settle();
        }
        shown
    }

    /// The parts of a recording that no region shows, each with one that shows another part of
    /// the same source or take folder.
    fn hidden_in(&self, change: &Change) -> Vec<(Clip, Section)> {
        // Notes one by one, and the takes of a folder.
        let mut made = BTreeMap::<_, Vec<_>>::new();
        for write in &change.writes {
            match write.value {
                Value::Birth(Birth::Take { folder }) if !write.object.is_original_take() => {
                    let take = self.project.take_folder(folder);
                    let take = take.and_then(|folder| folder.take(TakeId(write.object)));
                    let takes = made.entry(folder.0).or_default();
                    takes.extend(take.map(|take| (take.start, take.end, Some(take.source))));
                }
                Value::Birth(Birth::Note {
                    source,
                    start,
                    length,
                    ..
                }) => {
                    let notes = made.entry(source.0).or_default();
                    notes.push((start, start + length, None));
                }
                _ => {}
            }
        }
        let mut hidden = Vec::new();
        for (from, made) in made {
            let shows = |clip: &&Clip| self.contents(clip.id.0).contains(&from);
            let clips: Vec<_> = self.project.clips().filter(shows).collect();
            let Some(clip) = clips.iter().min_by_key(|clip| clip.id) else {
                continue;
            };
            let is_hidden = |(start, end, _): &&(Ticks, Ticks, _)| {
                let shows = |c: &&Clip| c.source_start < *end && *start < c.source_end;
                !clips.iter().any(shows)
            };
            let parts = made.iter().filter(is_hidden);
            // All takes of a cycle lie at the same place. The last one is heard.
            let source = parts
                .clone()
                .next_back()
                .map(|(.., source)| source.unwrap_or(clip.source));
            let start = parts.clone().map(|(start, ..)| *start).min();
            let end = parts.map(|(_, end, _)| *end).max();
            if let (Some(source), Some(start), Some(end)) = (source, start, end) {
                let section = Section {
                    start,
                    end,
                    source,
                    take: None,
                };
                hidden.push(((*clip).clone(), section));
            }
        }
        hidden
    }

    /// Writes a value, unless somebody has gone on with the part since it was cut.
    fn give(
        &mut self,
        todo: &mut Todo,
        by: ChangeId,
        is_part: bool,
        (object, field): (ObjectId, Field),
        new: Value,
        old: Value,
    ) {
        let is_mine = |entry: &Entry| match self.history.step(entry.stamp) {
            Some(step) => !is_part && self.is_by_me(step),
            // It was written just now.
            None => true,
        };
        let is_free = |entry: &Entry| entry.stamp == by || entry.origin == by || is_mine(entry);
        let entry = self.document.entry(object, field);
        let is_going = entry.is_some_and(|entry| self.is_going(entry));
        let past = self.past();
        let staying = match is_going {
            true => past.value(object, field, |at| self.stays(at, &self.history.steps[at])),
            false => entry,
        };
        let is_free = staying.is_none_or(is_free);
        drop(past);
        if is_free {
            match is_going {
                // Also if it is the same, or it would go with that step.
                true => self.put_from(object, field, new.clone(), None),
                false => self.put(object, field, new.clone()),
            }
            if is_part {
                let wanted = Wanted { new, old, by };
                todo.wanted.insert((object, field), wanted.clone());
                todo.given.insert((object, field), wanted);
            }
        }
    }

    /// What a value will be when everything is taken back that has to go. Only for what
    /// [`super::Past`] knows.
    pub(super) fn settled(&self, object: ObjectId, field: Field) -> Option<Value> {
        let past = self.past();
        let entry = past.value(object, field, |at| self.stays(at, &self.history.steps[at]));
        entry.map(|entry| entry.value.clone())
    }

    /// Whether this value will not stay, because what has written it is taken back. Until
    /// everybody has looked at all of it, a taking back can still hold such a value.
    pub(super) fn is_going(&self, entry: &Entry) -> bool {
        let place = self.history.place(entry.origin);
        place.is_some_and(|place| !self.stays(place, &self.history.steps[place]))
    }

    /// Where the right half of a region belongs that is cut at this time of its source.
    fn place_of_half(&self, region: ObjectId, cut: Ticks) -> Option<Placement> {
        let place = self.document.entry(region, Field::PLACEMENT);
        let clip = self.project.clip(ClipId(region));
        let clip = clip.filter(|_| place.is_some_and(|entry| !self.is_going(entry)))?;
        let is_elastic =
            clip.kind == TrackKind::Audio && (!clip.follow_tempo || clip.stretch != 1.);
        Some(match is_elastic || clip.reversed {
            true => Placement {
                source_tick: cut,
                at: clip.edge_at(cut),
                ..clip.placement()
            },
            false => clip.placement(),
        })
    }
}
