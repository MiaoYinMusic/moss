//! A cut, or an edit of notes, that would be gone because somebody else has cut or joined
//! the same regions at the same moment, is made again on what is there now.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::{Met, Outcome, Shape};
use crate::change::Write;
use crate::history::Step;
use crate::value::Birth;
use crate::{
    Change, ChangeId, Clip, ClipId, Control, EditError, Editor, Field, NewControl, NewNote, Note,
    ObjectId, SourceId, Ticks, Value,
};

/// The label of a change that cuts regions in two and does nothing else.
pub(crate) const SPLIT: &str = "Split Region";

/// Where somebody has cut a region in two, in time of its source: the same place of the
/// music, wherever the region is now.
pub(super) struct Cut {
    region: ObjectId,
    at: Ticks,
}

/// Of what each change has cut off from regions: the region that it was a part of.
pub(super) type Origins = HashMap<ChangeId, HashMap<ObjectId, ObjectId>>;

type Music = (Vec<NewNote>, Vec<NewControl>);

/// Somebody has put copies of notes into a region.
struct Copies {
    region: ObjectId,
    source: SourceId,
    /// What has been copied.
    copied: Music,
    /// What would be copied without my edits, and with them.
    old: Music,
    new: Music,
}

/// What is missing in `new`, and what it has got.
fn difference<T: Ord + Clone>(
    old: impl Iterator<Item = T>,
    new: impl Iterator<Item = T>,
) -> (Vec<T>, Vec<T>) {
    let mut counts = BTreeMap::<T, isize>::new();
    old.for_each(|item| *counts.entry(item).or_default() -= 1);
    new.for_each(|item| *counts.entry(item).or_default() += 1);
    let times = |sign: isize| {
        let counts = counts.iter();
        let items =
            counts.flat_map(move |(item, n)| std::iter::repeat_n(item, (n * sign).max(0) as usize));
        items.cloned().collect()
    };
    (times(-1), times(1))
}

/// For the author of edits that are lost, see [`Outcome::Lost`].
pub(super) const COPIED: &str = "the notes are in another region";

/// Where a change of somebody else has got the notes from that it has put into new sources.
pub(super) struct Copied {
    pub by: ChangeId,
    /// Edits of mine that are missing in the copies, those of each author together.
    missing: Vec<Vec<ChangeId>>,
    regions: HashSet<ObjectId>,
    /// Their sources, and those in `same`.
    from: HashSet<ObjectId>,
    /// The new sources of everybody who has joined the same. They differ only in what
    /// somebody has edited.
    same: HashSet<ObjectId>,
    /// What it has made.
    into: HashSet<ObjectId>,
}

impl Copied {
    /// Whether `change` has edited these notes, and not the regions themselves.
    pub(super) fn has_edits_of(&self, editor: &Editor, change: &Change) -> bool {
        let is_note = |w: &&Write| {
            let birth = editor.birth(w.object);
            matches!(birth, Some(Birth::Note { .. } | Birth::Control { .. }))
        };
        let mut notes = change.writes.iter().filter(is_note);
        // For what was played into one of the old regions, the join is taken back.
        let from = match change.is_recording() {
            true => &self.same,
            false => &self.from,
        };
        let is_from = |w: &Write| editor.part_of(w.object).any(|id| from.contains(&id));
        let touches = |w: &Write| self.regions.contains(&w.object);
        notes.any(is_from) && (self.is_made_by(change) || !change.writes.iter().any(touches))
    }

    pub(super) fn add(&mut self, editor: &Editor, id: ChangeId) {
        let author = |id| editor.history.step(id).map(|step| &step.change.author);
        let same = self
            .missing
            .iter_mut()
            .find(|ids| author(ids[0]) == author(id));
        match same {
            Some(ids) => ids.push(id),
            None => self.missing.push(vec![id]),
        }
    }

    /// Whether another change has made one of the same regions.
    fn is_made_by(&self, change: &Change) -> bool {
        change
            .made_like_others()
            .any(|region| self.into.contains(&region))
    }
}

impl Editor {
    /// Where somebody has cut regions in two, if this is all that the change did.
    pub(super) fn cuts_of(&self, id: ChangeId) -> Vec<Cut> {
        let step = self.history.step(id).map(|step| &step.change);
        // An agent has got the ids of the parts, so it has to hear that they are others.
        let is_cut = |change: &&Change| change.label == SPLIT && change.author.agent.is_none();
        let Some(change) = step.filter(is_cut) else {
            return Vec::new();
        };
        let parts = self.cut_by(change, |object, field| self.document.value(object, field));
        let cuts = parts.into_iter().map(|part| {
            // It may have been undone.
            self.project.clip(ClipId(part.region))?;
            Some(Cut {
                region: part.of,
                at: part.cut?,
            })
        });
        cuts.collect::<Option<_>>().unwrap_or_default()
    }

    /// The region that this one was a part of, before anybody has cut it.
    fn uncut(&self, region: ObjectId, known: &mut Origins) -> ObjectId {
        let cut_off_from = |region: &ObjectId| {
            let made = self.document.record(*region)?.created();
            let parts = known.entry(made).or_insert_with(|| {
                let value = |object, field| self.document.value(object, field);
                let step = self.history.step(made).into_iter();
                let parts = step.flat_map(|step| self.cut_by(&step.change, value));
                parts.map(|part| (part.region, part.of)).collect()
            });
            parts.get(region).copied()
        };
        // A damaged project could have a circle.
        let from = std::iter::successors(Some(region), cut_off_from);
        from.take(1000).last().unwrap_or(region)
    }

    /// Two people can cut the same region at different places. The later one's cut is made
    /// again in what the other one's has left. Returns whether that was possible.
    pub(super) fn cut_again(&mut self, cuts: &[Cut], known: &mut Origins) -> bool {
        let result = self.group(SPLIT, |editor| {
            for cut in cuts {
                let whole = editor.uncut(cut.region, known);
                let is_there =
                    |clip: &&Clip| (clip.source_start..=clip.source_end).contains(&cut.at);
                let is_part = |clip: &&Clip| editor.uncut(clip.id.0, known) == whole;
                // Somebody else's take-back can still hold on to what is gone with mine.
                let stays = |clip: &&Clip| {
                    let birth = editor.document.entry(clip.id.0, Field::BIRTH);
                    birth.is_some_and(|entry| !editor.is_going(entry))
                };
                let clips = editor.project.clips().filter(is_there).filter(stays);
                let parts: Vec<_> = clips.filter(is_part).collect();
                // Somebody else has cut it there, too, and gone on with a part.
                if parts.iter().any(|clip| clip.source_start == cut.at)
                    && parts.iter().any(|clip| clip.source_end == cut.at)
                {
                    continue;
                }
                let can_be_cut = |clip: &&&Clip| clip.can_split_at(clip.edge_at(cut.at));
                // A loop that was cut shows the same place several times.
                let clip = { parts.iter().filter(can_be_cut) }
                    .min_by_key(|clip| (clip.id.0 != cut.region, clip.start));
                let clip = clip.ok_or(EditError::Impossible("it is not there any more"))?;
                // The region itself may still have to go back to what it was. What is cut off
                // now would not.
                let late = |field| {
                    let entry = editor.document.entry(clip.id.0, field)?;
                    editor.is_going(entry).then_some(())?;
                    let settled = editor.settled(clip.id.0, field);
                    Some((field, entry.value.clone(), settled.unwrap_or(Value::Unset)))
                };
                let late = [Field::LEFT, Field::RIGHT].into_iter().filter_map(late);
                let late: Vec<_> = late.collect();
                let by = editor
                    .zero_now(clip.id.0)
                    .map(|now| now - clip.placement().zero());
                let halves = editor.split_in_source(vec![((*clip).clone(), cut.at)])?;
                for half in halves {
                    for (field, old, settled) in &late {
                        if editor.document.value(half.0, *field) == old {
                            editor.put(half, *field, settled.clone());
                        }
                    }
                    let placed = editor.document.value(half.0, Field::PLACEMENT);
                    if let (Value::Placement(placed), Some(by)) = (placed, by) {
                        let placed = placed.later(by);
                        editor.put(half, Field::PLACEMENT, placed);
                    }
                }
            }
            Ok(())
        });
        result.is_ok()
    }

    /// Makes edits of notes again in the copies that others have made of these notes. The old
    /// notes stay as they are: if a join is undone, the edits are there.
    pub(super) fn make_again(&mut self, mut copied: Vec<Copied>, met: &mut Vec<Met>) {
        for i in 0..copied.len() {
            let by = copied[i].by;
            for mine in std::mem::take(&mut copied[i].missing) {
                let outcome = match self.edit_copies(&mine, by) {
                    Some(Ok(id)) => {
                        // The same person can have gone on with the region.
                        let mut is_there = self.is_shown(id, &copied[i].same);
                        for later in &mut copied[i + 1..] {
                            let step = self.history.step(id);
                            if step.is_some_and(|step| later.has_edits_of(self, &step.change)) {
                                later.add(self, id);
                                is_there = true;
                            }
                        }
                        match is_there {
                            true => Outcome::MadeAgain,
                            false => Outcome::Lost,
                        }
                    }
                    Some(Err(_)) => Outcome::Lost,
                    None => continue,
                };
                if outcome == Outcome::Lost || self.has_agent(mine[0]) {
                    for id in mine {
                        self.meet(met, id, by, outcome, COPIED.to_owned());
                    }
                }
            }
        }
    }

    /// Whether the notes and controller events that a change of mine has written are in a
    /// region, also if it shows another one of the sources that are the `same`.
    fn is_shown(&self, id: ChangeId, same: &HashSet<ObjectId>) -> bool {
        let step = self.history.step(id);
        let mut objects = step
            .iter()
            .flat_map(|step| &step.change.writes)
            .map(|w| w.object);
        objects.all(|object| {
            let (source, tick) = match self.birth(object) {
                Some(Birth::Note { source, start, .. }) => (source, start),
                Some(Birth::Control { source, tick, .. }) => (source, tick),
                _ => return true,
            };
            self.project.clips().any(|clip| {
                (clip.source == *source || same.contains(&clip.source.0))
                    && (clip.source_start..=clip.source_end).contains(tick)
            })
        })
    }

    /// `join` has put copies of notes into a new region while I have edited the notes. Makes
    /// the edits again there, in one step. `mine` are all the edits of one author that this
    /// is about. Returns nothing if they do not change what is heard.
    fn edit_copies(
        &mut self,
        mine: &[ChangeId],
        join: ChangeId,
    ) -> Option<Result<ChangeId, EditError>> {
        let history = &self.history;
        let join = history.step(join)?.change.clone();
        let steps = mine.iter().filter_map(|id| history.step(*id));
        let first = &steps.clone().next()?.change;
        let is_one = steps.clone().all(|step| step.change.label == first.label);
        let label = if is_one { &first.label } else { "Edit Notes" }.to_owned();
        let agent = first.author.agent.clone();
        let writes = steps.flat_map(|step| &step.change.writes);
        let edited: HashSet<_> = writes.map(|write| write.object).collect();

        // Of those that have joined the same regions, only what they have made counts.
        let gone = join.writes.iter().filter(|w| w.deletes()).map(|w| w.object);
        let gone: HashSet<_> = gone.collect();
        let steps = mine.iter().filter_map(|id| history.step(*id));
        let has_joined = |step: &&Step| {
            let mut writes = step.change.writes.iter();
            writes.any(|w| w.deletes() && gone.contains(&w.object))
        };
        let edits = steps.filter(|step| !has_joined(step));
        let edits: Vec<_> = edits.map(|step| step.change.id).collect();

        let known = self.known_to(&join);
        let mut all = self.as_if_made(&known, &[], |it| it.copies(&join));
        let mut unknown = edited;
        let new = self.as_if_made(&known, &edits, |it| {
            unknown.retain(|id| it.birth(*id).is_none());
            it.copies(&join)
        });
        for (copies, new) in all.iter_mut().zip(new) {
            copies.new = new.copied;
        }
        for copies in &mut all {
            for (other, source) in self.others_like(copies, &join) {
                let is_mine = mine.contains(&other.id);
                let known = self.known_to(&other);
                let old = match is_mine {
                    // It can be a part of a greater edit that has gone on with the region.
                    true => self.as_if_made(&known, &[], |it| {
                        let same = it.copies(&other).into_iter();
                        let mut same = same.filter(|same| same.region == copies.region);
                        same.next().map(|same| same.copied).unwrap_or_default()
                    }),
                    false => self.as_if_made(&known, &[other.id], |it| it.music_in(source)),
                };
                let mut with = mine.to_vec();
                with.push(other.id);
                let new = self.as_if_made(&known, &with, |it| {
                    unknown.retain(|id| it.birth(*id).is_none());
                    it.music_in(source)
                });
                copies.old.0.extend(old.0);
                copies.old.1.extend(old.1);
                copies.new.0.extend(new.0);
                copies.new.1.extend(new.1);
            }
        }
        // Not if I have edited what somebody else has made at the same moment.
        let is_whole = unknown.is_empty();
        let before = std::mem::replace(&mut self.agent, agent);
        let result = self.group(&label, |editor| {
            let mut count = 0;
            for copies in &all {
                count += editor.change_copies(&join, copies)?;
            }
            if !is_whole {
                return Err(EditError::Impossible("the notes are not there"));
            }
            Ok(count)
        });
        self.agent = before;
        match result {
            Ok(0) => None,
            Ok(_) => Some(Ok(self.history.steps.last()?.change.id)),
            Err(error) => Some(Err(error)),
        }
    }

    /// A simultaneous join can hide this source until a later cut shows
    /// part of it. Only the first such cut needs the missing note edits.
    pub(super) fn revealed_joins(&self, place: usize) -> Vec<usize> {
        let steps = &self.history.steps;
        let mut revealed = Vec::new();
        for write in &steps[place].change.writes {
            let Value::Object(source) = write.value else {
                continue;
            };
            if write.field != Field::SOURCE
                || !matches!(self.birth(source), Some(Birth::Midi { .. }))
            {
                continue;
            }
            let Some(record) = self.document.record(source) else {
                continue;
            };
            let Some(at) = self.history.place(record.created()) else {
                continue;
            };
            if at >= self.looked.told || at >= place || !steps[at].has_arrived {
                continue;
            }
            let join = &steps[at].change;
            let hidden = join.made_like_others().any(|region| {
                source_in(join, region) == Some(SourceId(source))
                    && self.document.value(region, Field::SOURCE) != &write.value
            });
            if hidden
                && !steps[at + 1..place].iter().any(|step| {
                    step.change
                        .writes
                        .iter()
                        .any(|w| w.field == Field::SOURCE && w.value == write.value)
                })
            {
                revealed.push(at);
            }
        }
        revealed
    }

    /// `mine` are my steps that its author had not seen.
    pub(super) fn copied_by(
        &self,
        change: &Change,
        shape: &Shape,
        mine: &[&Step],
    ) -> Option<Copied> {
        // If others have joined the same, it can be their source that is shown. But a part
        // that was cut off before can still show this one, or has gone into another region.
        let is_taken_back = |region: ObjectId| {
            let entry = self.document.entry(region, Field::DELETED);
            let entry = entry.filter(|entry| entry.value == Value::Flag(true));
            let step = entry.and_then(|entry| self.history.step(entry.stamp));
            step.is_some_and(|step| step.change.takes_back().is_some())
        };
        let is_seen = |region| {
            source_in(change, region).is_none_or(|source| {
                let source = Value::Object(source.0);
                let start = self.history.place(change.id).unwrap_or_default();
                let writes =
                    { self.history.steps[start..].iter() }.flat_map(|it| &it.change.writes);
                let mut parts = writes.filter(|w| w.field == Field::SOURCE && w.value == source);
                *self.document.value(region, Field::SOURCE) == source
                    || parts.any(|w| w.object != region && !is_taken_back(w.object))
            })
        };
        if !shape.melts || !change.made_like_others().all(is_seen) {
            return None;
        }
        let mut copied = Copied {
            by: change.id,
            missing: Vec::new(),
            regions: HashSet::new(),
            from: HashSet::new(),
            same: HashSet::new(),
            into: change.made_like_others().collect(),
        };
        // What I have deleted as well is meant to be gone.
        let mine = mine.iter().map(|step| &step.change);
        let mine = mine.filter(|change| !copied.is_made_by(change));
        let mine = mine
            .flat_map(|change| &change.writes)
            .filter(|w| w.deletes());
        let mine: HashSet<_> = mine.map(|w| w.object).collect();
        let regions = shape.heirs.keys().copied();
        let regions = regions.filter(|id| self.is_deleted(*id) && !mine.contains(id));
        copied.regions = regions.collect();
        let from = copied
            .regions
            .iter()
            .flat_map(|region| self.contents(*region));
        let steps = self.history.steps.iter().map(|step| &step.change);
        let same = steps.flat_map(|other| {
            let sources = copied
                .into
                .iter()
                .filter_map(|region| source_in(other, *region));
            sources.map(|source| source.0)
        });
        copied.same = same.collect();
        copied.from = from.chain(copied.same.iter().copied()).collect();
        Some(copied)
    }

    /// The steps that the author of a change knew.
    fn known_to(&self, change: &Change) -> HashSet<ChangeId> {
        let place = self.history.place(change.id).unwrap_or_default();
        let steps = self.history.steps.iter().enumerate();
        let known = steps.filter(|(at, step)| change.is_made_after(place, *at, step));
        known.map(|(_, step)| step.change.id).collect()
    }

    /// What `look` sees in a project that has only these steps.
    fn as_if_made<R>(
        &mut self,
        known: &HashSet<ChangeId>,
        more: &[ChangeId],
        look: impl FnOnce(&Self) -> R,
    ) -> R {
        let is_there =
            |_, step: &Step| known.contains(&step.change.id) || more.contains(&step.change.id);
        self.as_if(true, is_there, look)
    }

    /// What a join would copy here, for every region that it has made.
    fn copies(&self, join: &Change) -> Vec<Copies> {
        let gone = join.writes.iter().filter(|w| w.deletes());
        let gone = gone.filter_map(|w| self.project.clip(ClipId(w.object)));
        let mut gone: Vec<_> = gone.cloned().collect();
        gone.sort_by_key(|clip| (clip.start, clip.id));
        let copies = join.writes.iter().filter_map(|write| {
            let region = write.object;
            let source = source_in(join, region).filter(|_| write.field == Field::SOURCE)?;
            let to = join.writes.iter().find_map(|w| match &w.value {
                Value::Placement(to) if w.object == region => Some(to),
                _ => None,
            })?;
            let clips: Vec<_> = gone
                .iter()
                .filter(|c| c.track == to.track)
                .cloned()
                .collect();
            let copied = self.copies_of(&clips, to.at - to.source_tick);
            Some(Copies {
                region,
                source,
                old: copied.clone(),
                new: Music::default(),
                copied,
            })
        });
        copies.collect()
    }

    /// Others can have joined the same regions, and can have gone on with it. These are not
    /// seen now, because a region has only one source.
    fn others_like(&self, copies: &Copies, join: &Change) -> Vec<(Change, SourceId)> {
        let steps = self.history.steps.iter().map(|step| &step.change);
        let others = steps.filter(|other| other.id != join.id && other.takes_back().is_none());
        let others = others.filter_map(|other| {
            let source = source_in(other, copies.region)?;
            let is_born = |w: &Write| w.object == copies.region && w.field == Field::BIRTH;
            other
                .writes
                .iter()
                .any(is_born)
                .then(|| (other.clone(), source))
        });
        others.collect()
    }

    fn music_in(&self, source: SourceId) -> Music {
        let notes = self.project.notes(source);
        let notes = notes.iter().map(|note| NewNote {
            start: note.start,
            length: note.length,
            key: note.key,
            velocity: note.velocity,
        });
        let controls = self.project.controls(source);
        let controls = controls.iter().map(|control| NewControl {
            tick: control.tick,
            kind: control.kind,
            amount: control.amount,
        });
        (notes.collect(), controls.collect())
    }

    /// Replaces those copies that would be others. Returns how many it has written.
    fn change_copies(&mut self, join: &Change, copies: &Copies) -> Result<usize, EditError> {
        let source = copies.source;
        let notes = |music: &Music| music.0.clone().into_iter();
        let (gone, new) = difference(notes(&copies.old), notes(&copies.new));
        let key = |c: &NewControl| (c.tick, c.kind, c.amount.to_bits());
        let controls = |music: &Music| music.1.iter().map(key).collect::<Vec<_>>().into_iter();
        let (gone_controls, new_controls) =
            difference(controls(&copies.old), controls(&copies.new));
        let count = gone.len() + new.len() + gone_controls.len() + new_controls.len();
        if count == 0 {
            return Ok(0);
        }
        // It can also have been another edit than a join. But an agent can have gone on with
        // the region in the same edit.

        let made = copied_in(join, source);
        let is_copied = difference(notes(&made), notes(&copies.copied)).1.is_empty()
            && difference(controls(&made), controls(&copies.copied))
                .1
                .is_empty();
        if !is_copied {
            return Err(EditError::Impossible("the notes are somewhere else"));
        }
        self.find_notes(source)?;

        const CHANGED: EditError =
            EditError::Impossible("somebody has changed the note there as well");
        let mut there = self.project.notes(source).to_vec();
        for old in gone {
            let is_it = |note: &Note| {
                (note.start, note.length, note.key, note.velocity)
                    == (old.start, old.length, old.key, old.velocity)
            };
            let at = there.iter().position(is_it).ok_or(CHANGED)?;
            self.put(there.swap_remove(at).id, Field::DELETED, true);
        }
        for note in &new {
            self.put_note(source, note)?;
        }
        let mut there = self.project.controls(source).to_vec();
        for old in gone_controls {
            let is_it = |c: &Control| (c.tick, c.kind, c.amount.to_bits()) == old;
            let at = there.iter().position(is_it).ok_or(CHANGED)?;
            self.put(there.swap_remove(at).id, Field::DELETED, true);
        }
        for (tick, kind, amount) in new_controls {
            let amount = f32::from_bits(amount);
            self.put_control(source, &NewControl { tick, kind, amount })?;
        }
        Ok(count)
    }
}

/// The source that a change has given to a region.
pub(super) fn source_in(change: &Change, region: ObjectId) -> Option<SourceId> {
    change.writes.iter().find_map(|write| match write.value {
        Value::Object(id) if (write.object, write.field) == (region, Field::SOURCE) => {
            Some(SourceId(id))
        }
        _ => None,
    })
}

/// The notes and controller events that a change has made in a source.
fn copied_in(change: &Change, source: SourceId) -> Music {
    let mut music = Music::default();
    for write in &change.writes {
        match write.value {
            Value::Birth(Birth::Note {
                source: of,
                start,
                length,
                key,
                velocity,
            }) if of == source => {
                music.0.push(NewNote {
                    start,
                    length,
                    key,
                    velocity,
                });
            }
            Value::Birth(Birth::Control {
                source: of,
                tick,
                kind,
                amount,
            }) if of == source => {
                music.1.push(NewControl { tick, kind, amount });
            }
            _ => {}
        }
    }
    music
}
