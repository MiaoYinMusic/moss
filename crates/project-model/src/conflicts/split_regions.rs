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

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;

use super::{Frames, Met, Outcome, source_in};
use crate::change::Write;
use crate::change_table::Entry;
use crate::edit::{half_of, kept_takes};
use crate::history::Step;
use crate::project::takes::folder_of;
use crate::project::value::Birth;
use crate::{
    Author, Change, ChangeId, ChangeKind, Clip, ClipId, EditError, Editor, Field, Loop, Note,
    ObjectId, Placement, Section, SourceId, TakeFolderId, TakeId, Ticks, TrackKind, Value,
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

/// A note or a take of a recording, and where it is in its source or take folder.
struct Played {
    id: ObjectId,
    span: Range<Ticks>,
    source: SourceId,
}

impl Played {
    /// Whether one of these regions shows a part of it.
    fn is_in(&self, clips: &[&Clip]) -> bool {
        let shows = |c: &&Clip| c.source_start < self.span.end && self.span.start < c.source_end;
        clips.iter().any(shows)
    }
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
        let is_gone = |region| {
            let entry = self.document.entry(region, Field::DELETED);
            let entry = entry.filter(|entry| entry.value == Value::Flag(true));
            let step = entry.and_then(|entry| self.history.step(entry.stamp));
            // What I have deleted myself can live on in a part that somebody has cut off.
            entry.is_some_and(|entry| !self.is_going(entry))
                && !step.is_some_and(|step| self.is_by_me(step))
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
                // What was only put back is still the same edit.
                let origin = write.origin.filter(|_| step.change.is_renewal());
                let origin = origin.and_then(|id| self.history.step(id));
                let edit = origin.map_or(&step.change, |step| &step.change);
                // If a region that I have moved has gone into another one, I am told so.
                if shape.frames == Frames::Same && is_gone(region)
                    || write.field == Field::PLACEMENT && self.only_ties(edit, write)
                {
                    continue;
                }
                let before = before.as_ref().map(|entry| entry.value.clone());
                let entry = wanted.entry((region, write.field));
                let entry = entry.or_insert_with(|| Wanted {
                    new: Value::Unset,
                    old: before.unwrap_or(Value::Unset),
                    by: edit.id,
                });
                (entry.new, entry.by) = (write.value.clone(), edit.id);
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

    /// Whether my computer has made this step for me, see [`Self::do_to_parts`]: it only moves
    /// regions, but is called like an edit of the sections.
    fn is_moved_along(&self, id: ChangeId) -> bool {
        let Some(step) = self.history.step(id).filter(|step| self.is_by_me(step)) else {
            return false;
        };
        let label = &step.change.label;
        let is_of_sections = || {
            let mut mine = self.history.steps.iter().filter(|step| self.is_by_me(step));
            mine.any(|step| {
                step.change.label == *label && self.shape_of(step).frames != Frames::Same
            })
        };
        self.shape_of(step).frames == Frames::Same && (label == SEVERAL || is_of_sections())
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
            let author = self.original(*id).map(|step| &step.change.author);
            if let Some(author) = author.filter(|author| !authors.contains(*author)) {
                authors.push(author.clone());
            }
        }
        for author in authors {
            let is_theirs = |id: &&ChangeId| {
                let step = self.original(**id);
                step.is_some_and(|step| step.change.author == author)
            };
            let crossed = crossed.iter().map(|crossed| Crossed {
                by: crossed.by,
                mine: crossed.mine.iter().filter(is_theirs).copied().collect(),
            });
            let crossed = crossed.skip_while(|crossed| crossed.mine.is_empty());
            let crossed: Vec<_> = crossed.collect();
            let mut labels = crossed.iter().flat_map(|crossed| &crossed.mine);
            let label_of = |id| self.original(id).map_or("", |step| &step.change.label);
            let label = labels.next().map_or("", |id| label_of(*id));
            let label = match labels.all(|id| label_of(*id) == label) {
                true => label.to_owned(),
                false => SEVERAL.to_owned(),
            };
            let agent = std::mem::replace(&mut self.agent, author.agent);
            let result = self.group(&label, |editor| {
                let mut todo = Todo::default();
                let mut mine: &[ChangeId] = &[];
                for crossed in &crossed {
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

    /// The edit of mine that this step puts back, see [`Self::renew_written_over`], or the
    /// step itself.
    fn original(&self, id: ChangeId) -> Option<&Step> {
        let step = self.history.step(id)?;
        let mut origins = step.change.writes.iter().filter_map(|w| w.origin);
        let origin = origins.next().filter(|_| step.change.is_renewal());
        origin.and_then(|id| self.history.step(id)).or(Some(step))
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
            let (mut is_placed, mut gone) = (false, Vec::new());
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
                        // The section in which the music of these parts was is gone, or is
                        // somewhere else with a region of its own.
                        let by = self.history.step(wanted.by);
                        if by.is_some_and(|by| self.shape_of(by).frames != Frames::Same) {
                            let outside = all.iter().filter(|(_, from, to)| match is_left {
                                true => *to <= edge,
                                false => edge <= *from,
                            });
                            gone.extend(outside.map(|(object, ..)| *object));
                        }
                    }
                    Goes::Outer { is_end } => {
                        let side = if is_end != is_reversed { last } else { first };
                        gets.extend(all.iter().map(|(_, from, _)| Some(*from) == side));
                    }
                    Goes::All => gets.resize(all.len(), true),
                    Goes::Place => is_placed = true,
                    Goes::Nowhere => {}
                }
                if matches!(*field, Field::TAKE | Field::SOURCE) {
                    for (part, gets) in parts.iter().zip(gets.iter_mut().skip(1)) {
                        *gets &= !self.is_for_other_half(wanted.by, part);
                    }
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
            for object in gone {
                self.put(object, Field::DELETED, true);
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

    /// Whether this change has given a region takes of notes of its own when that part was cut
    /// off already, as stretching one half does. Two people can have made the same cut. The
    /// part goes on with the takes that were there.
    fn is_for_other_half(&self, by: ChangeId, part: &Part) -> bool {
        let Some(step) = self.history.step(by).filter(|_| part.cut.is_some()) else {
            return false;
        };
        let has_takes = step.change.writes.iter().any(|w| w.field == Field::NOTES);
        let makers = self.past().makers([&part.region]);
        has_takes && makers.into_iter().any(|at| self.knew(&step.change, at))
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
    /// own, if it is one of `silent`. Returns these, each with the change that has recorded it.
    pub(super) fn show_recordings(
        &mut self,
        mine: &[ChangeId],
        silent: &HashSet<ObjectId>,
    ) -> Vec<(ChangeId, ClipId)> {
        let mut shown = Vec::new();
        for id in mine {
            for (clip, section) in self.hidden_in(*id, silent) {
                shown.push((*id, self.show_take(&clip, &section)));
            }
            self.settle();
        }
        shown
    }

    /// An older Moss does not know that a region has takes of notes. It can give the region
    /// other notes, or join it with others, so that no region has the takes any more. Whoever
    /// has played one of them brings them back in a region of their own. It is muted, because
    /// what was heard is still there.
    ///
    /// Whether they were lost, and where, is seen in what the server had then. That is the
    /// same for everybody. And the change is dated right behind the edit that has done it, so
    /// whatever somebody does to the new region wins, whenever it arrives.
    pub(super) fn keep_lost_takes(
        &mut self,
        news: impl Iterator<Item = usize>,
        met: &mut Vec<Met>,
    ) -> Result<(), EditError> {
        for at in news {
            let step = &self.history.steps[at];
            let Some(number) = step.number.filter(|_| step.has_arrived) else {
                continue;
            };
            if number > self.seen() {
                // Something older is still on its way.
                self.looked.waiting.insert(at);
                continue;
            }
            if !self.stays(at, step) || !step.change.is_work() {
                continue;
            }
            let by = step.change.id;
            let regions = self.replaced_regions(step);
            if regions.is_empty() {
                continue;
            }
            let before = self.as_of(number - 1, |editor| {
                let clips = regions.iter().filter_map(|id| editor.project.clip(*id));
                let clips = clips.filter(|clip| clip.kind == TrackKind::Instrument);
                let clips = clips.filter_map(|clip| Some((clip.clone(), clip.chosen?.folder)));
                clips.collect::<Vec<_>>()
            });
            let mut kept = Vec::new();
            for (clip, folder) in before {
                let region = kept_takes(folder, clip.id, by);
                let is_there = self.document.record(region.0).is_some();
                let Some(mine) = self.take_of_mine(folder).filter(|_| !is_there) else {
                    continue;
                };
                if self.shows_folder(folder) {
                    // If only an edit of mine shows it, that can still lose against another.
                    if self.history.steps.iter().any(|step| step.number.is_none()) {
                        self.looked.waiting.insert(at);
                    }
                } else if let Some((take, source)) = self.lost_at(folder, number) {
                    kept.push((region, clip, take, source, mine));
                }
            }
            let Some((first, ..)) = kept.first() else {
                continue;
            };
            let Some(id) = by.behind_for(first.0, self.session()) else {
                continue;
            };
            let author = Author {
                person: self.me,
                agent: None,
            };
            let mut change = Change::new(id, author, ChangeKind::Automatic, "Keep Recording");
            for (region, clip, take, source, _) in &kept {
                // Nothing is said about whether it is deleted.
                let values = [
                    (Field::BIRTH, Birth::Clip.into()),
                    (Field::PLACEMENT, clip.placement().into()),
                    (Field::NAME, clip.name.as_str().into()),
                    (Field::LEFT, clip.source_start.into()),
                    (Field::RIGHT, clip.source_end.into()),
                    (Field::TAKE, Value::Object(take.0)),
                    (Field::SOURCE, Value::Object(source.0)),
                    (Field::MUTED, true.into()),
                ];
                change.writes.extend(values.map(|(field, value)| Write {
                    object: region.0,
                    field,
                    value,
                    origin: None,
                }));
            }
            change.finish(self.knows_until(), &self.document);
            self.insert(vec![change])?;
            for (region, .., mine) in kept {
                let what = self.describe(region.0);
                self.meet(met, mine, by, Outcome::Recovered, what);
            }
        }
        Ok(())
    }

    /// What `look` sees in the song as the server had it with this number of changes.
    fn as_of<R>(&mut self, number: u64, look: impl FnOnce(&Self) -> R) -> R {
        let is_there = |_, step: &Step| step.number.is_some_and(|it| it <= number);
        self.as_if(true, is_there, look)
    }

    fn shows_folder(&self, folder: TakeFolderId) -> bool {
        let mut chosen = self.project.clips().filter_map(|clip| clip.chosen);
        chosen.any(|chosen| chosen.folder == folder)
    }

    /// The recording of a take of mine that is in this folder.
    fn take_of_mine(&self, folder: TakeFolderId) -> Option<ChangeId> {
        let takes = &self.project.take_folder(folder)?.takes;
        let mine = takes.iter().find(|take| take.author == self.me)?;
        Some(self.document.record(mine.id.0)?.created())
    }

    /// The newest take that is still there of a folder that no region shows since the change
    /// with this number. None if a region has shown it again: whoever has made that go wanted
    /// it.
    fn lost_at(&mut self, folder: TakeFolderId, number: u64) -> Option<(TakeId, SourceId)> {
        let then = self.as_of(number, |editor| {
            let takes = &editor.project.take_folder(folder)?.takes;
            let takes = takes.iter().map(|take| (take.id, take.source));
            (!editor.shows_folder(folder)).then(|| takes.collect::<Vec<_>>())
        });
        let now = self.project.take_folder(folder)?;
        let newest = then?.into_iter().rfind(|(id, _)| now.take(*id).is_some())?;

        let is_of_it = |entry: &Entry| match entry.value {
            Value::Object(take) => folder_of(take, &self.document) == Some(folder),
            _ => false,
        };
        let past = self.past();
        let taken = past.values.iter().filter(|(key, _)| key.1 == Field::TAKE);
        let taken = taken.filter(|(_, written)| written.iter().any(|(_, entry)| is_of_it(entry)));
        let regions: HashSet<_> = taken.map(|((region, _), _)| *region).collect();
        drop(past);
        let can_show = |w: &Write| {
            matches!(w.field, Field::TAKE | Field::SOURCE | Field::DELETED)
                && regions.contains(&w.object)
                && !w.deletes()
        };
        let steps = self.history.steps.iter();
        let later = steps.filter(|step| step.change.writes.iter().any(can_show));
        let later = later.filter_map(|step| step.number.filter(|later| *later > number));
        let later: BTreeSet<_> = later.collect();
        let is_back = |later| self.as_of(later, |editor| editor.shows_folder(folder));
        (!later.into_iter().any(is_back)).then_some(newest)
    }

    /// The regions whose notes a change has replaced as only an older Moss does it: with a
    /// source that is no take, but without a word about the takes, or by joining them. The new
    /// region must still be there. Whoever only deletes a region can want its takes to go, too.
    fn replaced_regions(&self, step: &Step) -> Vec<ClipId> {
        let writes = &step.change.writes;
        let past = self.past();
        let has_takes = |region: ObjectId| {
            let taken = past
                .values
                .get(&(region, Field::TAKE))
                .into_iter()
                .flatten();
            let mut taken = taken.filter_map(|(_, entry)| match entry.value {
                Value::Object(take) => self.document.record(take),
                _ => None,
            });
            taken.any(|take| take.object(Field::NOTES).is_some())
        };
        let is_there = |region| self.project.clip(ClipId(region)).is_some();
        let is_about = |w: &Write, region, field| w.object == region && w.field == field;

        let gone = writes.iter().filter(|w| w.deletes()).map(|w| w.object);
        let gone: Vec<_> = gone.filter(|object| self.is_clip(*object)).collect();
        let is_joined = |w: &Write| {
            let is_of_notes = |source: SourceId| {
                let mut births = writes.iter().filter(|w| w.object == source.0);
                births.any(|w| matches!(w.value, Value::Birth(Birth::Midi { .. })))
            };
            w.value == Value::Birth(Birth::Clip)
                && w.object.is_of_same_edit()
                && is_there(w.object)
                && source_in(&step.change, w.object).is_some_and(is_of_notes)
        };
        if gone.iter().copied().any(has_takes) && writes.iter().any(is_joined) {
            return gone.into_iter().map(ClipId).collect();
        }
        let given = writes.iter().filter(|w| w.field == Field::SOURCE);
        let given = given.map(|w| w.object).filter(|region| {
            let others = [Field::TAKE, Field::BIRTH];
            let is_new = |w| others.iter().any(|field| is_about(w, *region, *field));
            is_there(*region) && has_takes(*region) && !writes.iter().any(is_new)
        });
        given.map(ClipId).collect()
    }

    /// Of a take of notes, the new region has all the takes of its folder. Those of the same
    /// recording are nowhere else.
    fn show_take(&mut self, clip: &Clip, section: &Section) -> ClipId {
        let region = self.show_section(clip, section);
        if let Some(take) = section.take {
            self.put(region, Field::TAKE, Value::Object(take.0));
        }
        region
    }

    /// The notes and takes of a recording that no region shows. None if it has no such
    /// things, but a region of its own or only a pedal.
    pub(super) fn silent_in(&self, recording: ChangeId) -> Option<Vec<ObjectId>> {
        let [heard, silent] = self.heard_and_silent(recording);
        (!heard.is_empty() || !silent.is_empty()).then_some(silent)
    }

    /// The notes and takes of a recording that a region shows.
    pub(super) fn heard_in(&self, recording: ChangeId) -> Vec<ObjectId> {
        let [heard, _] = self.heard_and_silent(recording);
        heard
    }

    fn heard_and_silent(&self, recording: ChangeId) -> [Vec<ObjectId>; 2] {
        let mut all = [Vec::new(), Vec::new()];
        let step = self.history.step(recording).into_iter();
        for (from, played) in step.flat_map(|step| self.played_in(&step.change)) {
            let (clips, source) = (self.showing(from), SourceId(from));
            let copies = OnceCell::new();
            for it in played {
                let is_heard = it.is_in(&clips) || self.take_in_copy(&it) || {
                    let copies = copies.get_or_init(|| self.past().copies(source));
                    self.is_heard_in_copy(it.id, source, copies)
                };
                all[usize::from(!is_heard)].push(it.id);
            }
        }
        all
    }

    /// Making the region independent leaves the recording in its new folder.
    /// Only losing that copy can hide the take.
    fn take_in_copy(&self, played: &Played) -> bool {
        if !matches!(self.birth(played.id), Some(Birth::Take { .. }))
            || self.project.recording(played.source).is_some()
        {
            return false;
        }
        self.project.clips().any(|c| {
            let mut takes = self.project.takes_of(c).into_iter().flat_map(|f| &f.takes);
            played.is_in(&[c]) && takes.any(|t| {
                matches!(self.birth(t.source.0), Some(Birth::Midi { copied_from: Some(of), .. }) if *of == played.source)
            })
        })
    }

    /// Whether this note was put into another source too, see [`Self::make_again`], and is
    /// heard there: several have joined the same regions, and only the source of one of them
    /// is shown. These are the `copies` of the source.
    fn is_heard_in_copy(
        &self,
        note: ObjectId,
        source: SourceId,
        copies: &HashSet<SourceId>,
    ) -> bool {
        if copies.is_empty() {
            return false;
        }
        let notes = self.project.notes(source);
        let Some(note) = notes.iter().find(|it| it.id.0 == note) else {
            return false;
        };
        let is_same = |it: &Note| {
            (it.start, it.length, it.key, it.velocity)
                == (note.start, note.length, note.key, note.velocity)
        };
        self.project.clips().any(|clip| {
            copies.contains(&clip.source)
                && clip.source_start < note.end()
                && note.start < clip.source_end
                && self.project.notes(clip.source).iter().any(is_same)
        })
    }

    /// The notes and takes that a change has recorded and nobody has deleted, by the source
    /// or the take folder that they are in.
    fn played_in(&self, change: &Change) -> BTreeMap<ObjectId, Vec<Played>> {
        let mut played = BTreeMap::<_, Vec<_>>::new();
        let mut notes = HashSet::new();
        // Notes of a new take count as that take. Most of them are not heard, and that is
        // meant.
        let takes = change.writes.iter().filter(|w| w.field == Field::NOTES);
        let takes: HashSet<_> = takes
            .filter(|w| !w.object.is_original_take())
            .filter_map(|w| match w.value {
                Value::Object(source) => Some(source),
                _ => None,
            })
            .collect();
        for write in &change.writes {
            match write.value {
                Value::Birth(Birth::Take { folder }) if !write.object.is_original_take() => {
                    let take = self.project.take_folder(folder);
                    let take = take.and_then(|folder| folder.take(TakeId(write.object)));
                    played
                        .entry(folder.0)
                        .or_default()
                        .extend(take.map(|take| Played {
                            id: take.id.0,
                            span: match self.project.source(take.source) {
                                Some(it) if takes.contains(&it.id.0) => 0..it.end,
                                _ => take.start..take.end,
                            },
                            source: take.source,
                        }));
                }
                Value::Birth(Birth::Note { source, .. }) if !takes.contains(&source.0) => {
                    played.entry(source.0).or_default();
                    notes.insert(write.object);
                }
                _ => {}
            }
        }
        if !notes.is_empty() {
            for (source, played) in &mut played {
                let all = self.project.notes(SourceId(*source));
                let mine = all.iter().filter(|note| notes.contains(&note.id.0));
                played.extend(mine.map(|note| Played {
                    id: note.id.0,
                    span: note.start..note.end(),
                    source: SourceId(*source),
                }));
            }
        }
        played
    }

    /// The regions that show a part of this source or take folder.
    fn showing(&self, from: ObjectId) -> Vec<&Clip> {
        let clips = self.project.clips();
        clips
            .filter(|clip| self.contents(clip.id.0).contains(&from))
            .collect()
    }

    /// The `silent` parts of a recording, each with a region that shows another part of the
    /// same source or take folder, or has shown it when it was recorded.
    fn hidden_in(
        &mut self,
        recording: ChangeId,
        silent: &HashSet<ObjectId>,
    ) -> Vec<(Clip, Section)> {
        let (Some(start), Some(step)) =
            (self.history.place(recording), self.history.step(recording))
        else {
            return Vec::new();
        };
        let mut hidden = Vec::new();
        let all = self.played_in(&step.change);
        for (from, mut played) in all {
            let clips = self.showing(from);
            played.retain(|it| silent.contains(&it.id) && !it.is_in(&clips));
            // All takes of a cycle lie at the same place. The last one is heard.
            let Some(last) = played.last() else {
                continue;
            };
            let first = |clips: Vec<&Clip>| clips.into_iter().min_by_key(|clip| clip.id).cloned();
            let clip = first(clips);
            let then = |editor: &Self| first(editor.showing(from));
            let clip = clip.or_else(|| self.as_if(true, |at, _| at <= start, then));
            let Some(clip) = clip else {
                continue;
            };
            let start = played.iter().map(|it| it.span.start).min();
            let end = played.iter().map(|it| it.span.end).max();
            let mut section = Section {
                start: start.unwrap_or(last.span.start),
                end: end.unwrap_or(last.span.end),
                source: last.source,
                take: None,
            };
            if clip.kind == TrackKind::Instrument
                && matches!(self.birth(from), Some(Birth::TakeFolder { .. }))
            {
                let (first, end) = (clip.source_start.max(0), clip.source_end.min(section.end));
                if first < end {
                    (section.start, section.end) = (first, end);
                }
                section.take = Some(TakeId(last.id));
            }
            hidden.push((clip, section));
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
        let is_free = |entry: &Entry| {
            entry.stamp == by
                || entry.origin == by
                || is_mine(entry)
                || is_part && self.is_moved_along(entry.stamp)
        };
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
        let place = place.filter(|entry| !self.is_going(entry))?;
        let clip = clip?;
        let is_elastic =
            clip.kind == TrackKind::Audio && (!clip.follow_tempo || clip.stretch != 1.);
        Some(match is_elastic || clip.reversed {
            true => Placement {
                source_tick: cut,
                at: clip.edge_at(cut),
                ..clip.placement()
            },
            // If the rest lies before the start of the song, the region is shown elsewhere.
            false => match place.value {
                Value::Placement(place) => place,
                _ => clip.placement(),
            },
        })
    }
}
