//! Tells somebody that a value of theirs is not there, because somebody else has given the same
//! thing another one at the same moment. The table decides which of the two counts, and nothing
//! here changes that. Only what one can say with both values is told, such as a place or a volume.

use super::use_mine::LostValue;
use super::*;
use crate::{Bpm, FlexMode, MIN_VOLUME_DB, Placement, TICKS_PER_SHOWN_TICK, TrackId};

/// A value of mine in whose place another one stands.
struct Loss {
    mine: ChangeId,
    /// How well the text says what has become of it, the best first.
    rank: Rank,
    text: String,
    value: LostValue,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Position,
    Value,
}

/// A choice of mine for a value. An undo of mine can be one, too.
#[derive(Clone, Copy)]
struct Choice<'a> {
    by: &'a Step,
    /// The place of the step that has written it last. That can be a later one, which has only
    /// written the place of a region once more.
    said: usize,
    value: &'a Value,
}

/// My choices for each value, the last one at the end, as far as nobody had replaced them
/// knowingly.
type Mine<'a> = HashMap<(ObjectId, Field), Vec<Choice<'a>>>;

/// What a step does to regions, as far as that says which of its values its author has chosen.
#[derive(Default)]
struct Regions {
    places: HashMap<ObjectId, Placement>,
    left: HashMap<ObjectId, Ticks>,
    /// They are turned round or have another speed.
    turned: HashSet<ObjectId>,
    /// Tracks on which Flex is switched. With Flex, nothing plays backwards.
    flexed: HashSet<ObjectId>,
    fades: bool,
    /// Take folders that are single takes now, and have the names of those.
    flattened: HashSet<ObjectId>,
    /// Regions that several can make, such as the half of one, and what they were made from.
    /// They have its values.
    made_from: HashMap<ObjectId, Vec<ObjectId>>,
    /// It moves sections, or what was there before makes room for a new one. Regions, signatures
    /// and the tempo go along then.
    rearranges: bool,
}

impl Regions {
    /// Whether the step cuts off the beginning of the region and ties it to the timeline there.
    fn cuts(&self, region: ObjectId) -> bool {
        let place = self.places.get(&region);
        place.is_some_and(|place| self.left.get(&region) == Some(&place.source_tick))
    }
}

/// What it means that a step writes the place of a region.
enum Says {
    Another,
    /// The same one. Only the height is another one, or cutting off the beginning has tied a
    /// recording to the timeline there. If somebody has moved it, Moss makes up for that.
    TheSame,
    /// The same one, for a region that is turned round or has another speed now, or because a cut
    /// was undone. If somebody has moved it, that is lost.
    Anew,
}

/// Steps are often asked for more than once, and can write to every region of a long song.
#[derive(Default)]
struct Read(RefCell<HashMap<usize, Arc<Regions>>>);

impl Editor {
    /// Compares what the steps of others from `start` to `end` and `staying` have written with
    /// what I had written last, without either of us knowing of the other. This looks at the
    /// song as it is now, so it comes after all that is taken back and made again. Whoever has
    /// been told something else of the same two steps in `met` hears nothing here.
    pub(super) fn tell_of_values(
        &self,
        start: usize,
        end: usize,
        staying: &[usize],
        met: &mut Vec<Met>,
    ) {
        let steps = &self.history.steps;
        let Looked { going, of_one, .. } = &self.looked;
        let news = (start.min(end)..end).chain(staying.iter().copied().filter(|at| *at < start));
        let news = news.filter(|at| {
            let step = &steps[*at];
            step.has_arrived
                && step.change.author.person != self.me
                && self.is_in_force(&step.change)
                && !going.contains_key(at)
                && !of_one.contains_key(at)
        });
        let news: Vec<_> = news.collect();
        let Some(seen) = news.iter().map(|at| steps[*at].change.seen).min() else {
            return;
        };
        // Only for those does it matter who has moved them.
        let placed = { news.iter() }.flat_map(|at| &steps[*at].change.writes);
        let placed = placed.filter(|w| w.field == Field::PLACEMENT);
        let placed: HashSet<_> = placed.map(|w| w.object).collect();
        let read = Read::default();
        let mut mine = Mine::new();
        // What others had replaced knowingly. They can undo that.
        let mut ended = Mine::new();
        let unseen = self.history.first_unseen(seen);
        for (at, step) in steps.iter().enumerate().skip(unseen) {
            if !self.is_in_force(&step.change) {
                continue;
            }
            let is_undo = matches!(step.change.kind, ChangeKind::Undo(_));
            for write in &step.change.writes {
                let key = (write.object, write.field);
                let is_place = write.field == Field::PLACEMENT;
                if !is_told(write.field) || is_place && !placed.contains(&write.object) {
                    continue;
                }
                let says = || match is_place {
                    true => self.says(write.object, at, true, &read),
                    false => Some(Says::Another),
                };
                let is_same = |it: &Choice| *it.value == write.value;
                if !self.is_by_me(step) {
                    if is_undo
                        && ended
                            .get(&key)
                            .is_some_and(|all| all.last().is_some_and(is_same))
                    {
                        mine.extend(ended.remove_entry(&key));
                    }
                    // An undo can also leave something of mine there.
                    let all = mine.get_mut(&key).filter(|all| !all.iter().any(is_same));
                    let Some(all) = all else {
                        continue;
                    };
                    let known = all.partition_point(|it| is_known(it.by, &step.change));
                    if known > 0 && matches!(says(), Some(Says::Another)) {
                        ended.insert(key, all.clone());
                        all.drain(..known);
                    }
                    continue;
                }
                let choice = Choice {
                    by: step,
                    said: at,
                    value: &write.value,
                };
                let all = mine.entry(key).or_default();
                if matches!(says(), Some(Says::Another)) {
                    let is_name = write.field == Field::NAME;
                    if is_name && self.regions_of(at, &read).flattened.contains(&key.0) {
                        // It has the name of the take now.
                        all.clear();
                    } else {
                        all.push(choice);
                    }
                    ended.remove(&key);
                    continue;
                }
                // If somebody else has put it there, mine still lies under that.
                let before = self.placed_before(write.object, at, &read);
                if before.is_some_and(|before| self.is_by_me(&steps[before]))
                    && let Some(last) = all.last_mut()
                {
                    *last = Choice {
                        by: last.by,
                        ..choice
                    };
                }
            }
        }
        mine.retain(|_, all| !all.is_empty());
        if mine.is_empty() {
            return;
        }
        let mut made = HashMap::<ChangeId, bool>::new();
        for place in news {
            let theirs = &steps[place].change;
            // In the order in which their author has written them.
            let mut losses = Vec::<Loss>::new();
            for write in &theirs.writes {
                let key = (write.object, write.field);
                let Some(all) = mine.get(&key) else {
                    continue;
                };
                let (Some(step), Some(last)) = (self.choice(all, key, theirs), all.last()) else {
                    continue;
                };
                let (said, value) = (&last.said, last.value);
                let id = step.change.id;
                let by = self.history.place(id).unwrap_or(*said);
                let is_replaced = match (key.1, self.document.entry(key.0, key.1)) {
                    (Field::PLACEMENT, Some(now)) => {
                        let at = self.history.place(now.stamp);
                        at.and_then(|at| self.moved_by(key.0, at, *said, &read)) == Some(place)
                    }
                    // If they have undone it and done it again, only the last step counts.
                    (_, Some(now)) => now.stamp == theirs.id && now.value != *value,
                    (_, None) => false,
                };
                let is_told = |met: &Met| met.theirs == theirs.id && met.changes.contains(&id);
                // My computer has moved it there, so that it stays with what I have done.
                let mut is_made = || *made.entry(id).or_insert_with(|| self.is_made_for_me(step));
                if !is_replaced
                    || is_known(step, theirs)
                    || met.iter().any(is_told)
                    || self.part_of(key.0).any(|object| self.is_deleted(object))
                    || goes_along(key.1) && self.regions_of(by, &read).rearranges
                    || key.1 == Field::PLACEMENT && is_made()
                    || self.is_copied(key, value, *said, &mine, theirs, &read)
                {
                    continue;
                }
                let sides = self.sides(key.0, value, *said);
                let Some((rank, text)) = self.replaced(key.0, key.1, value, sides[0]) else {
                    continue;
                };
                let now = self.document.value(key.0, key.1);
                losses.push(Loss {
                    mine: id,
                    rank,
                    text,
                    value: LostValue::new(key, value, now, sides),
                });
            }
            self.meet_losses(theirs.id, losses, met);
        }
    }

    fn regions_of(&self, at: usize, read: &Read) -> Arc<Regions> {
        if let Some(regions) = read.0.borrow().get(&at) {
            return regions.clone();
        }
        let step = &self.history.steps[at];
        let mut regions = Regions::default();
        for write in &step.change.writes {
            let object = write.object;
            match (write.field, &write.value) {
                (Field::PLACEMENT, Value::Placement(place)) => {
                    regions.places.insert(object, *place);
                }
                (Field::LEFT, Value::Integer(edge)) => drop(regions.left.insert(object, *edge)),
                (Field::REVERSE | Field::STRETCH | Field::FOLLOW_TEMPO, _) => {
                    regions.turned.insert(object);
                }
                (Field::FLEX, _) => drop(regions.flexed.insert(object)),
                (Field::FADE_IN | Field::FADE_OUT, _) => regions.fades = true,
                (Field::TAKE, Value::Unset) => drop(regions.flattened.insert(object)),
                (Field::BIRTH, _) if object.is_of_same_edit() => {
                    regions.made_from.insert(object, Vec::new());
                }
                _ => {}
            }
        }
        let born = step
            .change
            .writes
            .iter()
            .filter(|w| w.field == Field::BIRTH);
        let born: HashSet<_> = born.map(|w| w.object).collect();
        let is_section = |id| matches!(self.birth(id), Some(Birth::SongSection { .. }));
        let mut old = { step.change.writes.iter() }.filter(|w| !born.contains(&w.object));
        let shape = self.shape_of(step);
        regions.rearranges = shape.frames != Frames::Same
            && old.any(|w| w.field == Field::PLACEMENT || is_section(w.object));
        for (region, heirs) in &shape.heirs {
            for heir in heirs.iter().filter(|heir| *heir != region) {
                if let Some(from) = regions.made_from.get_mut(heir) {
                    from.push(*region);
                }
            }
        }
        let regions = Arc::new(regions);
        read.0.borrow_mut().insert(at, regions.clone());
        regions
    }

    /// The step whose place of a region the author of the one at `at` saw. If that one only makes
    /// up for a cut of its author, it is the last one that had come: see [`Self::go_along`].
    fn placed_before(&self, region: ObjectId, at: usize, read: &Read) -> Option<usize> {
        let step = &self.history.steps[at];
        let past = self.past();
        let places = past.values.get(&(region, Field::PLACEMENT))?.iter();
        let seen = places.filter(|(older, _)| *older < at && self.had_seen(step, *older));
        let seen: Vec<_> = seen.map(|(older, entry)| (*older, entry.stamp)).collect();
        let (last, _) = *seen.iter().max_by_key(|(older, _)| *older)?;
        let (_, kept) = *seen.iter().max_by_key(|(_, stamp)| *stamp)?;
        let kept = self.history.place(kept)?;
        let place = |at| self.regions_of(at, read).places.get(&region).copied();
        let is_own_cut = || {
            let person = self.history.steps[kept].change.author.person;
            person == step.change.author.person && self.regions_of(kept, read).cuts(region)
        };
        match (place(last), place(at)) {
            (Some(old), Some(new)) if is_own_cut() && self.is_same_place(region, &old, &new) => {
                Some(last)
            }
            _ => Some(kept),
        }
    }

    /// Whether the author of a step that is here knew one that stands before it. Their own they did,
    /// also if they have opened the song again since.
    fn had_seen(&self, step: &Step, older: usize) -> bool {
        let person = self.history.steps[older].change.author.person;
        person == step.change.author.person || self.knew(&step.change, older)
    }

    /// A drag with X-Fade writes the beginning of the region, too. Whoever has done that has
    /// chosen the place, which `is_choice` asks for. But Moss takes it for a trim and makes up for
    /// what it has replaced.
    fn says(&self, region: ObjectId, at: usize, is_choice: bool, read: &Read) -> Option<Says> {
        let regions = self.regions_of(at, read);
        let new = regions.places.get(&region)?;
        let Some(before) = self.placed_before(region, at, read) else {
            return Some(Says::Another);
        };
        let before = self.regions_of(before, read);
        let old = before.places.get(&region)?;
        if new.track != old.track {
            return Some(Says::Another);
        }
        if regions.turned.contains(&region) || regions.flexed.contains(&new.track.0) {
            return Some(Says::Anew);
        }
        let is_cut =
            regions.cuts(region) && self.shape_of(&self.history.steps[at]).frames == Frames::Same;
        let is_tied = is_cut && !(is_choice && regions.fades);
        // If an older cut is left after an undo, Moss makes up as for that one.
        let is_undo = matches!(self.history.steps[at].change.kind, ChangeKind::Undo(_))
            && !regions.cuts(region);
        Some(match is_tied || self.is_same_place(region, old, new) {
            // It puts back what was there before the cut, and for that nothing makes up.
            true if is_undo => Says::Anew,
            true => Says::TheSame,
            false => Says::Another,
        })
    }

    /// Whether the music lies where it did, whichever point of it both name.
    fn is_same_place(&self, region: ObjectId, old: &Placement, new: &Placement) -> bool {
        let Some(clip) = self.project.clip(ClipId(region)) else {
            return false;
        };
        let (from, to) = match clip.reversed {
            true => (new.source_tick, old.source_tick),
            false => (old.source_tick, new.source_tick),
        };
        let by = clip.time.edge(old.at, from, to) - new.at;
        // Edges are rounded.
        by.abs() < TICKS_PER_SHOWN_TICK
    }

    /// The step because of which a region lies where the one at `at` has written it, and not where
    /// mine at `mine` has put it.
    fn moved_by(&self, region: ObjectId, mut at: usize, mine: usize, read: &Read) -> Option<usize> {
        loop {
            match self.says(region, at, false, read)? {
                Says::Another => return Some(at),
                Says::TheSame => at = self.placed_before(region, at, read)?,
                Says::Anew => {
                    // If that one had replaced mine already, this changes nothing.
                    let before = self.placed_before(region, at, read)?;
                    let by = self.moved_by(region, before, mine, read);
                    let id = |at: usize| self.history.steps[at].change.id;
                    let is_later = |by: &usize| id(*by) > id(mine);
                    return Some(by.filter(is_later).unwrap_or(at));
                }
            }
        }
    }

    /// The step with which I have chosen the value that I had last, as the author of `theirs` sees
    /// it. The undo of something that they had seen is a choice of its own. With any other undo,
    /// that counts which was there before the edit that it has undone. But that can be something
    /// of somebody else, and then I have not chosen it.
    fn choice<'a>(
        &self,
        all: &[Choice<'a>],
        key: (ObjectId, Field),
        theirs: &Change,
    ) -> Option<&'a Step> {
        let value = all.last()?.value;
        let mut all = all;
        loop {
            let (last, older) = all.split_last()?;
            let ChangeKind::Undo(undone) = &last.by.change.kind else {
                return (last.value == value).then_some(last.by);
            };
            let undone = undone.iter().filter_map(|id| self.history.step(*id));
            let writes = |step: &&Step| {
                let mut writes = step.change.writes.iter();
                writes.any(|w| (w.object, w.field) == key)
            };
            let first = undone.filter(writes).min_by_key(|step| step.change.id)?;
            if is_known(first, theirs) {
                return (last.value == value).then_some(last.by);
            }
            let is_first = |it: &Choice| it.by.change.id == first.change.id;
            all = &older[..older.iter().position(is_first)?];
        }
    }

    /// Whether my computer has made this step, see [`Self::is_moved_along`]. That goes by the
    /// title, and agents choose theirs. But what is made for an agent is of the same task.
    fn is_made_for_me(&self, step: &Step) -> bool {
        let author = &step.change.author;
        let is_of_sections =
            |it: &Step| it.change.author == *author && self.shape_of(it).frames != Frames::Same;
        self.is_moved_along(step.change.id)
            && (author.agent.is_none() || self.history.steps.iter().any(is_of_sections))
    }

    /// Whether a region that I have made only has this value because the one that it was made
    /// from had it. It counts if I have chosen it there, and the other one did not know that.
    fn is_copied(
        &self,
        (object, field): (ObjectId, Field),
        value: &Value,
        said: usize,
        mine: &Mine,
        theirs: &Change,
        read: &Read,
    ) -> bool {
        let regions = self.regions_of(said, read);
        let Some(from) = regions.made_from.get(&object) else {
            return false;
        };
        let is_chosen_there = |region: &ObjectId| {
            let there = mine.get(&(*region, field)).and_then(|all| all.last());
            there.is_some_and(|it| it.value == value && !is_known(it.by, theirs))
        };
        // Only an agent makes a region and gives it something else in one step. For others, nobody
        // has to look through the history.
        let has_agent = self.history.steps[said].change.author.agent.is_some();
        let had_it = |region: &ObjectId| {
            let older = self.history.steps[..said].iter().rev();
            let mut writes = older.flat_map(|step| &step.change.writes);
            let there = writes.find(|w| (w.object, w.field) == (*region, field));
            there.is_some_and(|there| there.value == *value)
        };
        !from.iter().any(is_chosen_there) && (!has_agent || from.iter().any(had_it))
    }

    /// Whether the region played backwards where my step at `said` has put it, and whether it does
    /// now.
    fn sides(&self, region: ObjectId, mine: &Value, said: usize) -> [bool; 2] {
        let now = self.project.clip(ClipId(region));
        let now = now.is_some_and(|clip| clip.reversed);
        let Value::Placement(place) = mine else {
            return [now; 2];
        };
        let past = self.past();
        let then = |object, field| {
            let entry = past.value(object, field, |at| at <= said);
            entry.map(|entry| &entry.value)
        };
        let mode = match then(place.track.0, Field::FLEX) {
            Some(Value::Integer(number)) => FlexMode::from_number(*number),
            _ => None,
        };
        let is_reversed = then(region, Field::REVERSE) == Some(&Value::Flag(true));
        [is_reversed && FlexMode::allows_reverse(mode), now]
    }

    /// One message for each author here, with the loss that can be said best.
    fn meet_losses(&self, theirs: ChangeId, mut losses: Vec<Loss>, met: &mut Vec<Met>) {
        while let Some(first) = losses.first() {
            let whose = self.author_of_loss(first);
            let is_own = |loss: &Loss| self.author_of_loss(loss) == whose;
            let (own, rest): (Vec<_>, Vec<_>) = losses.into_iter().partition(is_own);
            losses = rest;
            let Some(best) = own.iter().min_by_key(|loss| loss.rank) else {
                return;
            };
            let others = match own.len() - 1 {
                0 => None,
                1 => Some("So it is for one other value.".to_owned()),
                n => Some(format!("So it is for {n} other values.")),
            };
            let what = match others {
                Some(others) => format!("{} {others}", best.text),
                None => best.text.clone(),
            };
            let mut changes: Vec<_> = own.iter().map(|loss| loss.mine).collect();
            changes.sort_unstable();
            changes.dedup();
            let values = own.into_iter().map(|loss| loss.value);
            met.push(Met {
                changes,
                theirs,
                outcome: Outcome::Overwritten,
                what,
                lost: self.all_that_come_back(values.collect()),
            });
        }
    }

    fn author_of_loss(&self, loss: &Loss) -> Option<&Author> {
        self.history.step(loss.mine).map(|step| &step.change.author)
    }

    /// What stands there instead of `mine`, in a sentence. Nothing if nobody could tell the
    /// difference.
    fn replaced(
        &self,
        object: ObjectId,
        field: Field,
        mine: &Value,
        was_reversed: bool,
    ) -> Option<(Rank, String)> {
        let thing = self.describe_field(object, field);
        let now = self.document.value(object, field);
        let is_heard = matches!(self.birth(object), Some(Birth::Track(_) | Birth::Clip))
            || object == TrackId::OUTPUT.0;
        let text = match field {
            Field::PLACEMENT => {
                return Some((
                    Rank::Position,
                    self.other_place(ClipId(object), mine, was_reversed)?,
                ));
            }
            Field::VOLUME | Field::GAIN | Field::LEVEL => {
                let (now, yours) = (decibels(now), decibels(mine));
                if now == yours {
                    return None;
                }
                format!("{thing} is at {now} now, and yours was {yours}.")
            }
            Field::PAN => {
                let (now, yours) = (pan(now), pan(mine));
                if now == yours {
                    return None;
                }
                format!("the pan of {thing} is {now} now, and yours was {yours}.")
            }
            Field::MUTED if is_heard => {
                let is_on = |value: &Value| *value == Value::Flag(true);
                match (is_on(now), is_on(mine)) {
                    (true, false) => format!("{thing} is muted now, and you had unmuted it."),
                    (false, true) => format!("{thing} is not muted now, and you had muted it."),
                    _ => return None,
                }
            }
            Field::NAME
                if let (Value::Text(now), Value::Text(yours)) = (now, mine)
                    && object == ObjectId::PROJECT =>
            {
                format!("the project is called “{now}” now, and you had called it “{yours}”.")
            }
            Field::BPM => {
                // As in the control bar. Nothing is written as long as it is the first one.
                let yours = match mine {
                    Value::Number(yours) => *yours,
                    _ => Bpm::default().get(),
                };
                let now = self.project.bpm().get();
                let (now, yours) = (format!("{now:.2}"), format!("{yours:.2}"));
                if now == yours {
                    return None;
                }
                format!("the tempo is {now} BPM now, and yours was {yours} BPM.")
            }
            // The new name is that of the thing.
            Field::NAME
                if let (Value::Text(now), Value::Text(yours)) = (now, mine)
                    && !now.is_empty()
                    && !yours.is_empty() =>
            {
                format!("{thing} is called that now, and you had called it “{yours}”.")
            }
            Field::KEY_SIGNATURE | Field::SIGNATURE
                if let (Some(tick), Some(yours)) = (object.as_signature(), signature(mine)) =>
            {
                // If nothing is written there, the one before goes on.
                let bar = self.project.bars().at(tick);
                let now = match field {
                    Field::KEY_SIGNATURE => self.project.keys().at(tick).to_string(),
                    _ => bar.signature.to_string(),
                };
                if now == yours {
                    return None;
                }
                let bar = bar.index + 1;
                format!("{thing} at bar {bar} is {now} now, and yours was {yours}.")
            }
            _ => return None,
        };
        Some((Rank::Value, text))
    }

    /// Where the region is now, and where `mine` had put it. It counts where it begins, so what
    /// has been trimmed since makes no difference.
    fn other_place(&self, clip: ClipId, mine: &Value, was_reversed: bool) -> Option<String> {
        let Value::Placement(mine) = mine else {
            return None;
        };
        let clip = self.project.clip(clip)?;
        let bars = self.project.bars();
        let (now, yours) = (
            bars.position(clip.start),
            bars.position(start_at(clip, mine, was_reversed)),
        );
        let thing = self.describe(clip.id.0);
        let name = |id: TrackId| Some(&self.project.track(id)?.name);
        Some(match (name(clip.track), name(mine.track)) {
            (Some(track), Some(other)) if clip.track != mine.track => format!(
                "{thing} is on “{track}” at {now} now, and you had put it on “{other}” at {yours}."
            ),
            _ if now == yours => return None,
            _ => format!("{thing} is at {now} now, and you had put it at {yours}."),
        })
    }
}

/// Where a region would begin in this place, as it is trimmed now. The place names the edge that
/// was at the left when it was written, so it matters whether the region played
/// backwards then.
pub(super) fn start_at(clip: &Clip, place: &Placement, reversed: bool) -> Ticks {
    let start = match reversed {
        true => (clip.time).edge(place.at, clip.source_end, place.source_tick),
        false => (clip.time).edge(place.at, place.source_tick, clip.source_start),
    };
    start.max(0)
}

/// Whether the other one had seen it.
fn is_known(mine: &Step, theirs: &Change) -> bool {
    mine.number.is_some_and(|number| number <= theirs.seen)
}

/// Whether one can say what was there and what is there now.
fn is_told(field: Field) -> bool {
    matches!(
        field,
        Field::PLACEMENT
            | Field::VOLUME
            | Field::GAIN
            | Field::LEVEL
            | Field::PAN
            | Field::MUTED
            | Field::NAME
            | Field::KEY_SIGNATURE
            | Field::SIGNATURE
            | Field::BPM
    )
}

/// What moves with the sections.
fn goes_along(field: Field) -> bool {
    matches!(
        field,
        Field::PLACEMENT | Field::KEY_SIGNATURE | Field::SIGNATURE | Field::BPM
    )
}

/// As the window writes it. Not set: as it was at first.
fn decibels(value: &Value) -> String {
    let value = match value {
        Value::Number(value) => *value,
        _ => 0.0,
    };
    match value {
        value if value <= MIN_VOLUME_DB => "−∞ dB".into(),
        value if value >= 0.05 => format!("+{value:.1} dB"),
        value if value > -0.05 => "0.0 dB".into(),
        value => format!("−{:.1} dB", -value),
    }
}

fn pan(value: &Value) -> String {
    let value = match value {
        Value::Number(value) => *value,
        _ => 0.0,
    };
    match (value * if value < 0.0 { 64.0 } else { 63.0 }).round() {
        0.0 => "0".into(),
        pan if pan > 0.0 => format!("+{pan}"),
        pan => format!("−{}", -pan),
    }
}

/// Nothing if somebody has removed it.
fn signature(value: &Value) -> Option<String> {
    match value {
        Value::Key(key) => Some(key.to_string()),
        Value::Signature(beats, unit) => Some(format!("{beats}/{unit}")),
        _ => None,
    }
}
