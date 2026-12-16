//! A cut, or an edit of notes, that would be gone because somebody else has cut or joined
//! the same regions at the same moment, is made again on what is there now.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::{Met, Outcome, Shape};
use crate::change::Write;
use crate::history::Step;
use crate::table::Entry;
use crate::value::Birth;
use crate::{
    Change, ChangeId, ChangeKind, Clip, ClipId, Control, EditError, Editor, Field, NewControl,
    NewNote, Note, ObjectId, SourceId, Ticks, TrackId, Value,
};

/// The label of a change that cuts regions in two and does nothing else.
pub(crate) const SPLIT: &str = "Split Region";

/// Where somebody has cut a region in two.
pub(super) struct Cut {
    track: TrackId,
    source: SourceId,
    at: Ticks,
}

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
    /// What has made the copies. It is another change if `by` is an undo or a redo.
    join: ChangeId,
    /// A join goes if somebody has recorded into what it deletes. An undo that only shows the
    /// copies of another join stays, so what was played goes along with the other notes.
    has_recordings: bool,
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
        let is_from = |w: &Write| editor.part_of(w.object).any(|id| self.from.contains(&id));
        let touches = |w: &Write| self.regions.contains(&w.object);
        (self.has_recordings || !change.is_recording())
            && notes.any(is_from)
            && (self.is_made_by(change) || !change.writes.iter().any(touches))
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

    /// `other` is about the same copies.
    pub(super) fn extend(&mut self, editor: &Editor, other: Self) {
        for id in other.missing.into_iter().flatten() {
            if !self.missing.iter().flatten().any(|known| *known == id) {
                self.add(editor, id);
            }
        }
    }

    pub(super) fn is_of_same(&self, other: &Self) -> bool {
        self.join == other.join
    }

    /// Whether another change has made one of the same regions.
    fn is_made_by(&self, change: &Change) -> bool {
        change
            .made_like_others()
            .any(|region| self.into.contains(&region))
    }
}

impl Editor {
    /// Where somebody has cut regions in two, if this is all that the change did and nobody
    /// has moved the parts since.
    pub(super) fn cuts_of(&self, id: ChangeId) -> Vec<Cut> {
        let step = self.history.step(id).map(|step| &step.change);
        // An agent has got the ids of the parts, so it has to hear that they are others.
        let is_cut = |change: &&Change| change.label == SPLIT && change.author.agent.is_none();
        let Some(change) = step.filter(is_cut) else {
            return Vec::new();
        };
        let cuts = change.made_like_others().map(|part| {
            let placement = self.document.entry(part, Field::PLACEMENT)?;
            let part = self.project.clip(ClipId(part))?;
            (placement.stamp == id).then_some(Cut {
                track: part.track,
                source: part.source,
                at: part.start,
            })
        });
        cuts.collect::<Option<_>>().unwrap_or_default()
    }

    /// Two people can cut the same region at different places. The later one's cut is made
    /// again in what the other one's has left. Returns whether that was possible.
    pub(super) fn cut_again(&mut self, cuts: &[Cut]) -> bool {
        let result = self.group(SPLIT, |editor| {
            for &Cut { track, source, at } in cuts {
                let is_it = |clip: &&Clip| clip.source == source && clip.can_split_at(at);
                let clip = editor
                    .project
                    .clips_on(track)
                    .find(is_it)
                    .map(|clip| clip.id);
                let clip = clip.ok_or(EditError::Impossible("it is not there any more"))?;
                editor.split_clips(&[clip], at)?;
            }
            Ok(())
        });
        result.is_ok()
    }

    /// Somebody else can have made the same cut or join as this change, and can have gone on
    /// with it. If this one is the later one, it has written over that what was there at
    /// first. Returns what has to be there.
    pub(super) fn written_over_by(&self, place: usize) -> Vec<((ObjectId, Field), Entry)> {
        let steps = &self.history.steps;
        let change = &steps[place].change;
        let made: HashSet<_> = change.made_like_others().collect();
        if made.is_empty() || !self.is_in_force(change) {
            return Vec::new();
        }
        let is_same = |step: &Step| {
            let mut objects = step.change.made_like_others();
            objects.any(|object| made.contains(&object))
        };
        let (same, mut others): (Vec<_>, Vec<_>) = steps
            .iter()
            .enumerate()
            .partition(|(_, step)| is_same(step));
        if same.len() < 2 {
            return Vec::new();
        }
        // Without what is undone, or will be, nothing that undoes it counts either.
        let undone = self.history.undone();
        others.retain(|(at, step)| {
            let is_undo = matches!(step.change.kind, ChangeKind::Undo(_) | ChangeKind::Redo(_));
            self.is_in_force(&step.change) && !is_undo && !self.looked.going.contains_key(at)
        });
        let mut work = BTreeMap::<_, (&Value, Option<Entry>)>::new();
        for write in &change.writes {
            let entry = self.document.entry(write.object, write.field);
            if entry.is_some_and(|entry| entry.is_of(change)) {
                work.insert((write.object, write.field), (&write.value, None));
            }
        }
        for (_, step) in &others {
            for write in &step.change.writes {
                let key = (write.object, write.field);
                if undone.includes(step.change.id, key) {
                    continue;
                }
                if let Some((_, old)) = work.get_mut(&key) {
                    let entry = write.entry(step.change.id);
                    if old.as_ref().is_none_or(|old| old.stamp < entry.stamp) {
                        *old = Some(entry);
                    }
                }
            }
        }
        let has_gone_on = |entry: &Entry| {
            let (at, by) = (
                self.history.place(entry.origin),
                self.history.place(entry.stamp),
            );
            let (Some(at), Some(by)) = (at, by) else {
                return false;
            };
            let step = &steps[at];
            let mut same = same.iter().filter(|(one, _)| *one != place);
            !is_same(step)
                && same.any(|(one, older)| step.change.is_made_after(at, *one, older))
                && !change.is_made_after(place, by, &steps[by])
        };
        // Unless somebody knew both, and has cut or moved the region as it was then.
        let is_accepted = |object: ObjectId, entry: &Entry| {
            let Some(by) = self.history.place(entry.stamp) else {
                return false;
            };
            others.iter().any(|(at, step)| {
                let knew = |other: usize| step.change.is_made_after(*at, other, &steps[other]);
                let is_place =
                    |field| matches!(field, Field::LEFT | Field::RIGHT | Field::PLACEMENT);
                let mut writes = step.change.writes.iter();
                knew(place) && knew(by) && writes.any(|w| w.object == object && is_place(w.field))
            })
        };
        let work = work.into_iter().filter_map(|(key, (value, entry))| {
            let entry = entry.filter(|entry| entry.value != *value && has_gone_on(entry))?;
            (!is_accepted(key.0, &entry)).then_some((key, entry))
        });
        work.collect()
    }

    /// Puts back what I have done if one of the steps up to `count` has written over it, see
    /// [`Self::written_over_by`]. It is still the same edit of mine. Nobody else does that,
    /// because I could undo the edit at that moment.
    pub(super) fn renew_written_over(&mut self, count: usize) -> Result<(), EditError> {
        let steps = &self.history.steps;
        let is_mine = |step: &Step| self.is_by_me(step);
        let news = steps[self.looked.told.min(count)..count].iter();
        let news = news.filter(|step| step.has_arrived);
        // An undo can have put back what the other one had written.
        let writers = news.flat_map(|step| {
            let origins = step.change.writes.iter().filter_map(|write| write.origin);
            origins.chain([step.change.id])
        });
        let writers: BTreeSet<_> = writers.collect();
        let mut lost = Vec::new();
        for place in writers.into_iter().filter_map(|id| self.history.place(id)) {
            let change = &steps[place].change;
            let start = self.history.first_unseen(change.seen).min(place);
            if steps[place].has_arrived
                && change.made_like_others().next().is_some()
                && steps[start..place].iter().any(is_mine)
            {
                let work = self.written_over_by(place).into_iter();
                lost.extend(work.filter(|(_, entry)| {
                    let step = self.history.step(entry.stamp);
                    step.is_some_and(is_mine)
                }));
            }
        }
        if lost.is_empty() {
            return Ok(());
        }
        self.edit(ChangeKind::Automatic, "Keep Edit", |editor| {
            for ((object, field), entry) in lost {
                editor.put_from(object, field, entry.value, Some(entry.origin));
            }
            Ok(())
        })
    }

    /// Makes edits of notes again in the copies that others have made of these notes. The old
    /// notes stay as they are: if a join is undone, the edits are there.
    pub(super) fn make_again(&mut self, mut copied: Vec<Copied>, met: &mut Vec<Met>) {
        for i in 0..copied.len() {
            let Copied { by, join, .. } = copied[i];
            for mine in std::mem::take(&mut copied[i].missing) {
                let outcome = match self.edit_copies(&mine, join) {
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
        let is_one = steps.clone().all(|step| step.change.label == first.label)
            && first.takes_back().is_none();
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

    /// `mine` are my steps that its author had not seen. An undo or a redo can show a region
    /// again that was joined before. This is as if it had been joined now.
    pub(super) fn copied_by(&self, change: &Change, shape: &Shape, mine: &[&Step]) -> Vec<Copied> {
        use ChangeKind::{GoBack, Redo, Undo};
        if !matches!(change.kind, Undo(_) | Redo(_) | GoBack(_)) {
            let join = shape.melts.then_some(change);
            let copied = join.and_then(|join| self.copied_from(change, join, shape, mine));
            return copied.into_iter().collect();
        }
        let shows =
            |w: &&Write| w.field == Field::SOURCE || w.field == Field::DELETED && !w.deletes();
        let regions = change.writes.iter().filter(shows).map(|w| w.object);
        let regions: BTreeSet<_> = regions.filter(|id| id.is_of_same_edit()).collect();
        let joins = regions.into_iter().filter_map(|region| {
            // Its author can have joined it again since, so it need not be there any more.
            let source = self.document.record(region)?.object(Field::SOURCE)?;
            let join = self.history.step(self.document.record(source)?.created())?;
            (source_in(&join.change, region) == Some(SourceId(source))).then_some(join.change.id)
        });
        let joins: BTreeSet<_> = joins.collect();
        let joins = joins.into_iter().filter_map(|id| self.history.step(id));
        let copied = joins.filter_map(|join| {
            let mut copied = self.copied_from(change, &join.change, &self.shape_of(join), mine)?;
            copied.has_recordings = !shape.melts;
            Some(copied)
        });
        copied.collect()
    }

    fn copied_from(
        &self,
        by: &Change,
        join: &Change,
        shape: &Shape,
        mine: &[&Step],
    ) -> Option<Copied> {
        // If others have joined the same, it can be their source that is shown. But a part
        // that was cut off before can still show this one.
        let is_seen = |region| {
            source_in(join, region).is_none_or(|source| {
                *self.document.value(region, Field::SOURCE) == Value::Object(source.0)
                    || self.project.clips().any(|clip| clip.source == source)
            })
        };
        if !join.made_like_others().all(is_seen) {
            return None;
        }
        let mut copied = Copied {
            by: by.id,
            join: join.id,
            has_recordings: false,
            missing: Vec::new(),
            regions: HashSet::new(),
            from: HashSet::new(),
            same: HashSet::new(),
            into: join.made_like_others().collect(),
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
        // Undo and redo name a source again. And what is edited in this one is there.
        let mut known = HashSet::from([copies.source]);
        others.filter(|(_, source)| known.insert(*source)).collect()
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
        let mut count = gone.len() + new.len() + gone_controls.len() + new_controls.len();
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
        // It can have got there before, if several have joined the same.
        let key = |start, length, key, velocity| (start, length, key, velocity);
        let known = there.iter();
        let known = known.map(|n| key(n.start, n.length, n.key, n.velocity));
        let mut known: HashSet<_> = known.collect();
        for note in &new {
            match known.insert(key(note.start, note.length, note.key, note.velocity)) {
                true => drop(self.put_note(source, note)?),
                false => count -= 1,
            }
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
fn source_in(change: &Change, region: ObjectId) -> Option<SourceId> {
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
