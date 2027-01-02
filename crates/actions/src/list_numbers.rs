//! What “note 3” or “take 2” of a region means to one connection.
//!
//! Others work at the same time, so a place in a list says little a moment later. A
//! number means what the connection was told under it, or what it has used it for. A
//! number that it was never told is a place in the list as that was before the request,
//! and only if all that it was told is still where it was. Everything else has to be
//! read again. Nothing is ever guessed.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use moss_project_model::{Clip, ClipId, FileHash, Note, ObjectId, Project, SAME_HIT, TakeId};

use crate::Problem;
use crate::action_context::{ActionContext, transients};
use crate::actions::{flex_markers, pitch};
use crate::short_ids::Thing;

/// The numbers that one connection can have, about 3 MB. The lists that were not used for
/// the longest time lose theirs first.
const MOST: usize = 50_000;

/// The kinds of things in a region that are counted from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum List {
    Note,
    Take,
    Comp,
    Hit,
    Pitch(Option<moss_project_model::TakeId>),
}

/// What has a number. Hits and Flex Pitch notes are known by their first frame in a file,
/// because a region can get a copy of its source, and files never change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Row {
    Id(ObjectId),
    Frame(FileHash, i64),
}

pub(crate) type Key = (ClipId, List);

/// The visible ones, as `read region` counts them.
pub(crate) fn notes(p: &Project, c: &Clip) -> Vec<Row> {
    let notes = p.notes(c.source);
    let visible = |n: &&Note| (c.source_start..c.source_end).contains(&n.start);
    let visible = notes.iter().filter(visible);
    visible.map(|n| Row::Id(n.id.into())).collect()
}

pub(crate) fn takes(p: &Project, c: &Clip) -> Vec<Row> {
    let takes = p.takes_of(c).into_iter().flat_map(|folder| &folder.takes);
    takes.map(|take| Row::Id(take.id.into())).collect()
}

pub(crate) fn comps(p: &Project, c: &Clip) -> Vec<Row> {
    let comps = p.takes_of(c).into_iter().flat_map(|folder| &folder.comps);
    comps.map(|comp| Row::Id(comp.id.into())).collect()
}

pub(crate) fn frames(file: FileHash, frames: impl IntoIterator<Item = i64>) -> Vec<Row> {
    let frames = frames.into_iter();
    frames.map(|frame| Row::Frame(file, frame)).collect()
}

/// The place of the hit that stands for this one now. The marker of another microphone
/// holds it a few milliseconds away, or such a marker is gone and the attack is left.
fn holder(now: &[Row], row: Row, known: Option<&Known>, start: &[Row]) -> Option<usize> {
    let Row::Frame(file, frame) = row else {
        return None;
    };
    let apart = |other: &Row| match *other {
        Row::Frame(of, at) if of == file => Some((at - frame).abs()),
        _ => None,
    };
    let near = now
        .iter()
        .enumerate()
        .filter_map(|(i, r)| Some((apart(r)?, i)));
    let (_, place) = near.filter(|(apart, _)| *apart <= SAME_HIT).min()?;
    // It can be a hit of its own, with another number.
    let is_another = |r: &Row| *r == now[place];
    let is_known = known.is_some_and(|known| known.rows.values().any(is_another));
    // Between requests the replacement may already be in the starting list.
    let both_at_start = start.contains(&row) && start.iter().any(is_another);
    (!is_known && !both_at_start).then_some(place)
}

/// What an answer says about numbers, and what its request has used them for.
#[derive(Debug, Default)]
pub(crate) struct Told {
    /// In the order of the answer, and whether it is the whole list.
    shown: Vec<(Key, BTreeMap<usize, Row>, bool)>,
    read: BTreeSet<Key>,
    used: BTreeMap<Key, BTreeMap<usize, Row>>,
    /// Notes that stand for what was in a region before it got its own.
    copies: BTreeMap<(ClipId, Row), Row>,
}

impl Told {
    /// A page of a list. `shown` counts from 0.
    pub fn page(&mut self, clip: ClipId, list: List, all: &[Row], shown: Range<usize>) {
        self.read.insert((clip, list));
        let end = shown.end.min(all.len());
        let start = shown.start.min(end);
        let rows = (start + 1..).zip(all[start..end].iter().copied());
        let is_whole = end - start == all.len();
        self.shown.push(((clip, list), rows.collect(), is_whole));
    }

    pub fn some(&mut self, clip: ClipId, list: List, rows: impl IntoIterator<Item = (usize, Row)>) {
        let rows = rows.into_iter().collect();
        self.shown.push(((clip, list), rows, false));
    }

    fn now(&self, clip: ClipId, mut row: Row) -> Row {
        while let Some(&copy) = self.copies.get(&(clip, row)) {
            row = copy;
        }
        row
    }
}

#[derive(Clone, Debug, Default)]
struct Known {
    rows: BTreeMap<usize, Row>,
    /// It was told more than this, which no longer counts.
    has_gaps: bool,
    used: u64,
}

/// All numbers of one connection. Another one starts from nothing.
#[derive(Clone, Debug, Default)]
pub(crate) struct ListNumbers {
    lists: BTreeMap<Key, Known>,
    previous: BTreeSet<Key>,
    count: usize,
    clock: u64,
}

impl ListNumbers {
    fn row(&self, key: &Key, n: usize) -> Option<Row> {
        self.lists.get(key)?.rows.get(&n).copied()
    }

    /// A take heard here may have been started by somebody else.
    pub fn take_number(&mut self, clip: ClipId, take: TakeId, place: usize) -> usize {
        let row = Row::Id(take.into());
        let mut number = place + 1;
        if let Some(known) = self.lists.get(&(clip, List::Take)) {
            if let Some((&n, _)) = known.rows.iter().find(|&(_, r)| *r == row) {
                return n;
            }
            while known.rows.contains_key(&number) {
                number += 1;
            }
        }
        let mut told = Told::default();
        told.some(clip, List::Take, [(number, row)]);
        self.learn(told);
        number
    }

    /// Read a take by the same identity an edit would use, including after a deletion.
    pub fn take(&self, p: &Project, c: &Clip, n: usize) -> Result<usize, Problem> {
        let rows = takes(p, c);
        let key = (c.id, List::Take);
        let known = self.lists.get(&key);
        let place = if let Some(row) = known.and_then(|l| l.rows.get(&n)) {
            rows.iter().position(|r| r == row)
        } else if self.previous.contains(&key) {
            return Err(Problem::new(
                "These numbers belong to an earlier connection or another alternative. Please \
                 read takes again.",
            ));
        } else if known
            .is_some_and(|l| l.has_gaps || l.rows.iter().any(|(&i, r)| rows.get(i - 1) != Some(r)))
        {
            None
        } else {
            n.checked_sub(1).filter(|&i| i < rows.len())
        };
        place.ok_or_else(|| {
            Problem::new("Read takes again and choose a current take number from 1.")
        })
    }

    pub fn starting(previous: Option<&BTreeSet<Key>>) -> Self {
        Self {
            previous: previous.cloned().unwrap_or_default(),
            ..Self::default()
        }
    }

    /// Another alternative is open. What had a number has to be read again.
    pub fn forget(&mut self) {
        *self = Self::starting(Some(&self.keys().collect()));
    }

    /// Also those that have to be read again.
    pub fn keys(&self) -> impl Iterator<Item = Key> + '_ {
        self.lists.keys().chain(&self.previous).copied()
    }

    /// Only for what was really answered.
    pub fn learn(&mut self, mut told: Told) {
        for key in &told.read {
            self.previous.remove(key);
        }
        let copied: BTreeSet<_> = told.copies.keys().map(|(clip, _)| *clip).collect();
        for clip in copied {
            if let Some(known) = self.lists.get_mut(&(clip, List::Note)) {
                let rows = known.rows.values_mut();
                rows.for_each(|row| *row = told.now(clip, *row));
            }
        }
        for (key, rows) in std::mem::take(&mut told.used) {
            let now = |(n, row)| (n, told.now(key.0, row));
            self.add(key, rows.into_iter().map(now).collect(), false);
        }
        for (key, rows, is_whole) in told.shown {
            self.add(key, rows, is_whole);
        }
        while self.count > MOST {
            let full = self.lists.values_mut().filter(|k| !k.rows.is_empty());
            let Some(oldest) = full.min_by_key(|known| known.used) else {
                break;
            };
            self.count -= oldest.rows.len();
            oldest.rows = BTreeMap::new();
            oldest.has_gaps = true;
        }
    }

    fn add(&mut self, key: Key, rows: BTreeMap<usize, Row>, is_whole: bool) {
        self.clock += 1;
        let known = self.lists.entry(key).or_default();
        known.used = self.clock;
        self.count -= known.rows.len();
        // One thing with two numbers, or one number for two things: the list has changed
        // in between, and who uses an old number cannot know that.
        let old: BTreeMap<_, _> = known.rows.iter().map(|(n, row)| (row, n)).collect();
        let fits = |(n, row): (&usize, &Row)| {
            known.rows.get(n).is_none_or(|other| other == row)
                && old.get(row).is_none_or(|other| *other == n)
        };
        if is_whole || !rows.iter().all(fits) {
            known.rows.clear();
            known.has_gaps = !is_whole;
        }
        known.rows.extend(rows);
        self.count += known.rows.len();
    }
}

/// The numbers during one request.
#[derive(Default)]
pub(crate) struct Numbering {
    /// The project before the first action, if there is more than one.
    pub before: Option<Arc<Project>>,
    /// Lists as they were then, as soon as one is asked for.
    start: BTreeMap<Key, Vec<Row>>,
    pub told: Told,
}

impl ActionContext<'_> {
    fn rows(&self, p: &Project, c: &Clip, list: List) -> Result<Vec<Row>, Problem> {
        let take;
        let c = if let List::Pitch(Some(id)) = list {
            let Some(view) = p.take_clip(c, id) else {
                return Ok(Vec::new());
            };
            take = view;
            &take
        } else {
            c
        };
        let file = || p.recording(c.source).map(|recording| recording.file);
        Ok(match (list, file()) {
            (List::Note, _) => notes(p, c),
            (List::Take, _) => takes(p, c),
            (List::Comp, _) => comps(p, c),
            (List::Hit, Some(file)) => {
                let found = transients(p, self.hits, c)?;
                let found = found.into_iter().map(|(frame, _)| frame);
                frames(file, flex_markers::hits(p, c, found))
            }
            (List::Pitch(_), Some(file)) => {
                // Pitches that are still being looked for have no numbers yet.
                let found = (self.pitches)(p, c.source);
                let found = found.map(|found| pitch::visible(p, c, found)).transpose()?;
                frames(file, found.into_iter().flatten().map(|n| n.from as i64))
            }
            (List::Hit | List::Pitch(_), None) => Vec::new(),
        })
    }

    /// The places, from 0, of what a request calls by these numbers in the list as it is
    /// at this moment.
    pub fn numbered(
        &mut self,
        c: &Clip,
        list: List,
        numbers: impl IntoIterator<Item = usize>,
    ) -> Result<Vec<usize>, Problem> {
        let key = (c.id, list);
        let now = self.rows(self.project(), c, list)?;
        if !self.numbers.start.contains_key(&key) {
            let before = self.numbers.before.as_deref();
            let there = before.and_then(|p| Some((p, p.clip(c.id)?)));
            let start = there.map(|(p, c)| self.rows(p, c, list)).transpose()?;
            // An earlier action can have made the region or filled it.
            let start = start.filter(|rows| !rows.is_empty());
            let start = start.unwrap_or_else(|| now.clone());
            self.numbers.start.insert(key, start);
        }
        let id = self.name_of(Thing::Region(c.id));
        let (kind, again) = match list {
            List::Note => ("Note", format!("Read {id} again.")),
            List::Take => ("Take", format!("Read the takes of {id} again.")),
            List::Comp => ("Comp", format!("Read the takes of {id} again.")),
            List::Hit => ("Hit", format!("Read the flex of {id} again.")),
            List::Pitch(_) => ("Pitch note", format!("Read the pitches of {id} again.")),
        };
        let known = self.known.lists.get(&key);
        let start = &self.numbers.start[&key];
        let stands = known.is_none_or(|known| {
            let is_there = |(n, row): (&usize, &Row)| start.get(n - 1) == Some(row);
            !known.has_gaps && known.rows.iter().all(is_there)
        });
        let places: BTreeMap<_, _> = now.iter().zip(0..).collect();
        let mut used = BTreeMap::new();
        let mut found = Vec::new();
        for n in numbers {
            if (self.sent_with).is_some_and(|sent| sent.row(&key, n) != self.known.row(&key, n)) {
                return Err(Problem::new(format!(
                    "The numbers of {id} have changed while this request waited, so {} {n} is not certain. {again}",
                    kind.to_lowercase()
                )));
            }
            let row = match known.and_then(|known| known.rows.get(&n)) {
                Some(row) => *row,
                None if self.known.previous.contains(&key) => {
                    return Err(Problem::new(format!(
                        "These numbers belong to an earlier connection or another alternative. Please read the region again. {again}"
                    )));
                }
                None if !stands => {
                    return Err(Problem::new(format!(
                        "{id} has changed since you read it, so {} {n} is not certain. {again}",
                        kind.to_lowercase()
                    )));
                }
                None => *(n.checked_sub(1).and_then(|i| start.get(i))).ok_or_else(|| {
                    Problem::new(match start.len() {
                        0 => format!("{id} has no {}s to choose by number.", kind.to_lowercase()),
                        last => format!("{kind} {n} is not in {id}. Choose from 1 to {last}."),
                    })
                })?,
            };
            let place = places.get(&self.numbers.told.now(c.id, row)).copied();
            let is_hit = list == List::Hit;
            let held = || is_hit.then(|| holder(&now, row, known, start)).flatten();
            let Some(place) = place.or_else(held) else {
                let by = match row {
                    Row::Id(object) => self.editor.deleted_by(object),
                    Row::Frame(..) => None,
                };
                return Err(Problem::new(match by {
                    Some(author) => {
                        let who = self.editor.author_name(author);
                        format!("{kind} {n} of {id} was deleted by {who}. {again}")
                    }
                    None if self.numbers.before.is_some() && start.contains(&row) => {
                        format!(
                            "An earlier action of this request removed {} {n} of {id}.",
                            kind.to_lowercase()
                        )
                    }
                    None => format!("{kind} {n} is no longer in {id}. {again}"),
                }));
            };
            used.insert(n, row);
            found.push(place);
        }
        let all = &mut self.numbers.told.used;
        all.entry(key).or_default().extend(used);
        Ok(found)
    }

    /// The numbers for an answer of things at these places: those that the connection
    /// knows already, or else where they are now.
    pub fn tell(
        &mut self,
        clip: ClipId,
        list: List,
        places: &[usize],
    ) -> Result<Vec<usize>, Problem> {
        let Some(c) = self.project().clip(clip) else {
            return Ok(Vec::new());
        };
        let all = self.rows(self.project(), c, list)?;
        let key = (clip, list);
        let told = &self.numbers.told;
        let mut known = BTreeMap::new();
        let before = self.known.lists.get(&key).map(|known| &known.rows);
        for (n, row) in before.into_iter().chain(told.used.get(&key)).flatten() {
            known.insert(told.now(clip, *row), *n);
        }
        let rows = places.iter().filter_map(|&i| Some((i, *all.get(i)?)));
        let rows: Vec<_> = rows
            .map(|(i, row)| (known.get(&row).copied().unwrap_or(i + 1), row))
            .collect();
        let numbers = rows.iter().map(|(n, _)| *n).collect();
        self.numbers.told.some(clip, list, rows);
        Ok(numbers)
    }

    /// For an action that can give a region its own copy of the notes, as it was before.
    /// Their numbers still mean the same.
    pub fn keep_numbers(&mut self, before: &Clip) {
        let p = self.editor.project();
        let Some(now) = p.clip(before.id).filter(|c| c.source != before.source) else {
            return;
        };
        // They were copied in their order, which the new ones can have lost by stretching.
        let mut copies: Vec<ObjectId> = p.notes(now.source).iter().map(|n| n.id.into()).collect();
        copies.sort_unstable();
        let old = p.notes(before.source);
        if old.len() == copies.len() {
            let old = old.iter().map(|n| (before.id, Row::Id(n.id.into())));
            let copies = old.zip(copies.into_iter().map(Row::Id));
            self.numbers.told.copies.extend(copies);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(n: u64) -> ClipId {
        ClipId::from_raw((u128::from(n) << 64) | 1)
    }

    fn rows(from: i64, count: i64) -> Vec<Row> {
        frames(FileHash([1; 32]), from..from + count)
    }

    #[test]
    fn the_memory_is_bounded_and_forgets_whole_lists() {
        let mut numbers = ListNumbers::default();
        let mut read = |region: ClipId, all: &[Row]| {
            let mut told = Told::default();
            told.page(region, List::Hit, all, 0..500);
            numbers.learn(told);
            assert!(numbers.count <= MOST);
            let held = numbers.lists.values().map(|known| known.rows.len());
            assert_eq!(numbers.count, held.sum::<usize>());
        };
        let all = rows(0, 500);
        for n in 0..1000 {
            read(region(n), &all);
            // Read again and again, so it is never the oldest.
            read(region(0), &all);
        }
        // The same list a thousand times takes its place only once.
        let known = |n| &numbers.lists[&(region(n), List::Hit)];
        let held = (0..1000).filter(|&n| known(n).rows.len() == 500);
        assert_eq!(held.count(), MOST / 500);
        assert!(known(0).rows.len() == 500 && known(999).rows.len() == 500);
        assert!(known(1).rows.is_empty() && known(1).has_gaps);
    }

    #[test]
    fn numbers_that_contradict_each_other_are_not_kept_together() {
        let mut numbers = ListNumbers::default();
        let key = (region(1), List::Hit);
        let mut read = |all: &[Row], shown| {
            let mut told = Told::default();
            told.page(key.0, key.1, all, shown);
            numbers.learn(told);
            let known = &numbers.lists[&key];
            (
                known.rows.keys().copied().collect::<Vec<_>>(),
                known.has_gaps,
            )
        };
        let before = rows(0, 6);
        assert_eq!(read(&before, 0..3), (vec![1, 2, 3], false));
        assert_eq!(read(&before, 3..6), (vec![1, 2, 3, 4, 5, 6], false));
        // Without the first one, the fifth has the number of the fourth.
        assert_eq!(read(&before[1..], 3..5), (vec![4, 5], true));
        assert_eq!(read(&before[1..], 0..5), (vec![1, 2, 3, 4, 5], false));
    }
}
