//! Several versions of a song beside each other, like the branches of git.
//!
//! All of them are in one log and one sequence of numbers. An editor has one of them open.
//! Main is what every Moss up to 0.2.11 sees, and is stored as it always was.
//!
//! **Which change belongs to which alternative.** This decides what people hear, and every
//! computer has to come to the same answer, so it can never change again.
//!
//! 1. Every change was made in one alternative. What was made outside Main is stored and sent
//!    packed, see [`Change::pack`], and that says where. Everything else was made in Main,
//!    also the changes of the list, [`ListEdit`].
//! 2. An alternative begins with a change that gives it a name, a parent and a note of what
//!    its maker had of the parent at that moment, [`Known`]. The id of that change is the id
//!    of the alternative. The parent is older, or the change does not count.
//! 3. A change belongs to the alternative in which it was made, and to every one whose maker
//!    had it: `Known` covers it, and it belongs to the parent. See [`Alternatives::belongs`].
//! 4. `Known` covers a change if it names it by itself, or if it names one of the same writing
//!    session that is not older. A session sends its changes in the order of their dates, so
//!    who has one of them has all before it. That is so on every way: each change goes out
//!    behind the one before, the server takes none that follows one it has refused and keeps
//!    them all in one sequence, and everybody reads that from its beginning, without a gap.
//!    After a break, or on another server, it begins again with the first one that is missing.
//!    It is wrong for two kinds, and `Known` names each of these by itself. What takes
//!    something back borrows an older date and a session number that nobody writes with, see
//!    [`ChangeId::behind`]. And what is larger than [`LARGEST`] as it is stored is never sent,
//!    but later ones of its session are.
//!
//! So whatever somebody does later belongs to no other alternative, and neither does what
//! was done before but had not reached the maker. Nothing here looks at the contents of a
//! change, only at its id and its size, so one that is too new for this Moss has its place,
//! too.

use std::cell::{Ref, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::change::{MixEdit, newest_format};
use crate::edit::slots::FIRST_STATE;
use crate::editor::NOT_SAVED;
use crate::history::Step;
use crate::project_folder::{FolderError, ProjectFolder};
use crate::{
    AudioFile, Author, Change, ChangeError, ChangeId, ChangeKind, Document, EditError, Editor,
    Field, FileHash, PersonId, Project, Value,
};

impl ChangeId {
    /// The alternative that every project has.
    pub const MAIN: Self = Self::NOBODY;
}

/// How the note behind a packed change and behind one of the list begins: nobody looks after
/// the change, and the number of the [`MixEdit`].
const PACKED: [u8; 2] = [0, 5];
const LIST: [u8; 2] = [0, 6];

/// More than packing adds to a change.
const PACKED_BYTES: usize = 100;

/// No server takes a change with more bytes. This is a part of the rule: if a later version
/// can send more, it still has to name each of these by itself.
const LARGEST: usize = 4 * 1024 * 1024;

#[cfg(not(test))]
fn largest() -> usize {
    LARGEST
}

#[cfg(test)]
pub(crate) use small_server::{largest, with_largest};

/// So that random songs can have many changes that are too large.
#[cfg(test)]
mod small_server {
    use std::cell::Cell;

    thread_local!(static HERE: Cell<usize> = const { Cell::new(super::LARGEST) });

    pub fn largest() -> usize {
        HERE.get()
    }

    pub fn with_largest<R>(bytes: usize, run: impl FnOnce() -> R) -> R {
        struct Reset(usize);
        impl Drop for Reset {
            fn drop(&mut self) {
                HERE.set(self.0);
            }
        }
        let _reset = Reset(HERE.replace(bytes));
        run()
    }
}

/// In bytes, as the server allows it for other names.
const LONGEST_NAME: usize = 128;

/// Who has made what is stored for an older Moss to skip. The author is behind it. An older
/// Moss would take a step of mine as a sign that I have looked at all that came before, and
/// that is not so if I was in another alternative.
const NOT_SAID: PersonId = PersonId::from_raw(0);

/// What the author of such a change had seen, as it is stored: everything. It says nothing about
/// Main. If it named less, Moss would compare old edits of Main again because of it, and sometimes
/// take one back. What the author of a packed change had really seen is in there.
const SEEN: u64 = u64::MAX;

/// A change to the list of alternatives. It writes nothing, and older versions show its label.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum ListEdit {
    /// Its name and its parent.
    Begin(String, ChangeId, Known),
    /// The latest one counts, as with the next.
    Name(ChangeId, String),
    /// Whether it is hidden. Nothing is ever deleted.
    Gone(ChangeId, bool),
}

/// What the maker of an alternative had of its parent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Known {
    /// The last change of each writing session. All before it are there, see rule 4 above.
    last: Vec<ChangeId>,
    /// Those of which these say nothing: all that take something back or are too large.
    single: Vec<ChangeId>,
}

impl Known {
    pub fn of<'a>(steps: impl Iterator<Item = &'a Step>) -> Self {
        let (mut last, mut single) = (HashMap::new(), Vec::new());
        for step in steps {
            let id = step.change.id;
            if step.change.takes_back().is_some() || step.stored().is_too_large() {
                single.push(id);
            } else {
                let newest = last.entry(id.session).or_insert(id);
                *newest = id.max(*newest);
            }
        }
        let last = last.into_values().collect();
        Self { last, single }.sorted()
    }

    /// As [`Self::covers`] needs it.
    fn sorted(mut self) -> Self {
        self.last.sort_unstable_by_key(|id| (id.session, id.time));
        self.single.sort_unstable();
        self
    }

    /// The change as it is stored.
    fn covers(&self, change: &Change) -> bool {
        let id = change.id;
        let older = |it: &ChangeId| (it.session, it.time) < (id.session, id.time);
        let next = self.last.get(self.last.partition_point(older));
        next.is_some_and(|it| it.session == id.session) && !change.is_too_large()
            || self.single.binary_search(&id).is_ok()
    }
}

impl Change {
    /// As a change that was made in this alternative is stored and sent: whole, behind
    /// a harmless one that versions up to 0.2.11 keep and pass on without showing it. For them it
    /// is one of those that [`Editor::set_first_state`] makes, but it writes nothing.
    pub(crate) fn pack(&self, made_in: ChangeId) -> Self {
        let author = Author {
            person: NOT_SAID,
            agent: None,
        };
        let mut packed = Self::new(self.id, author, ChangeKind::Automatic, FIRST_STATE);
        packed.seen = SEEN;
        packed.note(&MixEdit::Packed(made_in, self.to_bytes()));
        packed
    }

    /// Where it was made, and the change itself, if this is a packed one.
    fn packed(&self) -> Option<(ChangeId, &[u8])> {
        let rest = self.rest.strip_prefix(&PACKED)?;
        let (packed, _) = postcard::take_from_bytes::<(ChangeId, &[u8])>(rest).ok()?;
        // For whoever has not updated, all this is a change of Main. So it is one for everybody
        // if it does something there, and also if it says that it is about Main.
        (packed.0 != ChangeId::MAIN && self.does_nothing()).then_some(packed)
    }

    /// What the history calls it in the alternative where it was made. As it is stored, one from
    /// another alternative than Main has the label that hides it in older versions.
    pub fn step_label(&self) -> String {
        let made = self.packed().and_then(|(_, bytes)| self.unpack(bytes).ok());
        made.map_or_else(|| self.label.clone(), |made| made.label)
    }

    /// Of a change as it is stored.
    pub(crate) fn made_in(&self) -> ChangeId {
        self.packed().map_or(ChangeId::MAIN, |(made_in, _)| made_in)
    }

    /// Whether it is larger than any server takes, as it is stored. Then nobody else gets it.
    pub(crate) fn is_too_large(&self) -> bool {
        // Nearly all are so small that nobody has to write them down to see that.
        self.size_at_most() > largest() && self.to_bytes().len() > largest()
    }

    /// Neither a packed change nor one of the list of alternatives.
    pub(crate) fn is_plain(&self) -> bool {
        !self.rest.starts_with(&PACKED) && !self.is_of_list()
    }

    fn unpack(&self, bytes: &[u8]) -> Result<Self, ChangeError> {
        let change = Self::from_bytes(bytes)?;
        match change.id == self.id {
            true => Ok(change),
            false => Err(ChangeError::Damaged),
        }
    }

    /// Whether it is about the list of alternatives and not about the song. As with a packed one,
    /// it is not if it does something in Main.
    pub(crate) fn is_of_list(&self) -> bool {
        self.rest.starts_with(&LIST) && self.does_nothing()
    }

    /// A change of the list with its author, as the history shows it.
    fn with_author(&self) -> Option<Self> {
        let rest = self.rest.strip_prefix(&LIST);
        let rest = rest.filter(|_| self.is_of_list())?;
        let (person, _) = postcard::take_from_bytes(rest).ok()?;
        let mut change = self.clone();
        change.author.person = person;
        Some(change)
    }
}

/// A version of the song, see [`Editor::alternatives`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alternative {
    pub id: ChangeId,
    pub name: String,
    /// Somebody has deleted it. It is only hidden, and can come back.
    pub is_gone: bool,
    /// Somebody has worked on it with a newer Moss, so this one cannot open it.
    pub needs_update: bool,
}

/// All alternatives of a project, for whoever only looks at them. It can be read on any thread,
/// also while somebody has the project open.
pub struct AllSongs {
    changes: Vec<Change>,
    last: BTreeMap<ChangeId, ChangeId>,
}

impl AllSongs {
    /// Reads the log once and writes nothing.
    pub fn read(path: &Path) -> Result<Self, FolderError> {
        let changes = ProjectFolder::read(path)?.changes;
        let mut all = Alternatives::default();
        changes.iter().for_each(|change| all.read_list(change));
        let last = last_changes(&all, changes.iter());
        Ok(Self { changes, last })
    }

    /// Main first, each with what [`Editor::last_change`] says.
    pub fn last_changes(&self) -> impl Iterator<Item = (ChangeId, ChangeId)> {
        self.last.iter().map(|(id, last)| (*id, *last))
    }

    /// How many changes were made in one of them. Whoever was offline sends some that are older
    /// than the last one.
    pub fn changes_in(&self, id: ChangeId) -> usize {
        let made_here = |change: &&Change| !change.is_of_list() && change.made_in() == id;
        self.changes.iter().filter(made_here).count()
    }

    /// The song of one of them. A large one needs a lot of memory, so let it go before the next.
    /// `None` if this Moss cannot read it.
    pub fn song(&self, id: ChangeId) -> Option<Project> {
        let song = Alternatives::song(id, self.changes.iter()).ok()?;
        Some(Project::of(&song))
    }
}

/// See [`Editor::last_change`].
fn last_changes<'a>(
    all: &Alternatives,
    changes: impl Iterator<Item = &'a Change>,
) -> BTreeMap<ChangeId, ChangeId> {
    let mut last: BTreeMap<_, _> = all.ids().map(|id| (id, id)).collect();
    for change in changes.filter(|change| !change.is_of_list()) {
        if let Some(last) = last.get_mut(&change.made_in()) {
            *last = change.id.max(*last);
        }
    }
    last
}

struct Begin {
    parent: ChangeId,
    known: Known,
    author: PersonId,
}

/// The alternatives of a project, and everything that is not in the open one.
#[derive(Default)]
pub(crate) struct Alternatives {
    pub open: ChangeId,
    begins: BTreeMap<ChangeId, Begin>,
    /// With the changes that have said it last.
    names: HashMap<ChangeId, (ChangeId, String)>,
    gone: HashMap<ChangeId, (ChangeId, bool)>,
    /// What does not belong to the open one, in the order of the log.
    closed: Vec<Closed>,
    places: HashMap<ChangeId, usize>,
    /// Changes that this Moss cannot read.
    too_new: Vec<ChangeId>,
    /// Something in the open one cannot be read.
    locked: Option<ChangeError>,
    /// The files of the closed ones, and what was open and how many changes were closed and
    /// alternatives there when they were looked up. See [`Editor::files_of_closed`].
    pub files: RefCell<Option<FilesOfClosed>>,
}

/// `None` for one that a newer Moss has edited: nobody can say what it needs.
type FilesOfClosed = (
    (ChangeId, usize, usize),
    Vec<(ChangeId, Option<BTreeSet<FileHash>>)>,
);

/// A change that does not belong to the open alternative, as it is stored and sent. The
/// numbers are those of [`Step`].
pub(crate) struct Closed {
    change: Change,
    number: Option<u64>,
    pub former_number: Option<u64>,
    has_arrived: bool,
    /// How many steps of the open alternative come before it in the log.
    after: usize,
}

/// A change of any alternative, as it is stored and sent.
#[derive(Clone)]
pub(crate) struct Stored<'a> {
    pub change: &'a Change,
    pub number: Option<u64>,
    pub former_number: Option<u64>,
}

impl Alternatives {
    /// To read this log, with this alternative open. The changes then come one by one, see
    /// [`Self::sort_in`].
    pub fn new<'a>(
        open: ChangeId,
        log: impl Iterator<Item = &'a Change>,
    ) -> Result<Self, EditError> {
        let mut all = Self {
            open,
            ..Self::default()
        };
        if open != ChangeId::MAIN {
            // Much of what belongs to it comes before its beginning, which says so.
            log.for_each(|change| all.read_list(change));
        }
        match all.is_there(open) {
            true => Ok(all),
            false => Err(NOT_THERE),
        }
    }

    /// Whether a change belongs to an alternative: the rule at the top of this file. The change
    /// is as it is stored.
    pub fn belongs(&self, change: &Change, made_in: ChangeId, mut to: ChangeId) -> bool {
        // This ends, because every parent is older.
        while to != made_in {
            match self.begins.get(&to) {
                Some(begin) if begin.known.covers(change) => to = begin.parent,
                _ => return false,
            }
        }
        true
    }

    /// Whether everything is here that says what belongs to this alternative.
    pub fn is_there(&self, mut id: ChangeId) -> bool {
        while let Some(begin) = self.begins.get(&id) {
            id = begin.parent;
        }
        id == ChangeId::MAIN
    }

    /// The open one with its parents, and whether each has the same song: an empty one so far.
    pub fn line(&self) -> Vec<(ChangeId, bool)> {
        let parent = |id: &ChangeId| Some(self.begins.get(id)?.parent);
        let line = std::iter::successors(Some(self.open), parent);
        line.map(|id| (id, true)).collect()
    }

    pub fn undo_line(&self, me: PersonId) -> Vec<ChangeId> {
        std::iter::successors(Some(self.open), |id| {
            let begin = self.begins.get(id)?;
            (begin.author == me).then_some(begin.parent)
        })
        .collect()
    }

    /// Notes in [`Self::line`] who has another song than the open one after this change. What is
    /// too large for the others does not count: all that I did and was told before an alternative
    /// of theirs began is about that one, too, also if this is missing there.
    pub fn compare(&self, line: &mut [(ChangeId, bool)], change: &Change) {
        if line.len() == 1 || change.is_of_list() || change.is_too_large() {
            return;
        }
        let made_in = change.made_in();
        let is_here = self.belongs(change, made_in, self.open);
        let mut is_there = false;
        // From Main on, because each has it if its parent has it and its maker knew it.
        for (id, is_alike) in line.iter_mut().rev() {
            is_there = *id == made_in || is_there && self.begins[id].known.covers(change);
            *is_alike &= is_there == is_here;
        }
    }

    pub fn read_list(&mut self, change: &Change) {
        if !change.is_of_list() {
            return;
        }
        let by = change.id;
        let Some(MixEdit::List(author, edit)) = change.mix_edits().next() else {
            // A newer version has made it.
            return;
        };
        match edit {
            ListEdit::Begin(name, parent, known) if parent < by => {
                let known = known.sorted();
                self.begins.insert(
                    by,
                    Begin {
                        parent,
                        known,
                        author,
                    },
                );
                set_later(&mut self.names, by, by, name);
            }
            ListEdit::Name(of, name) => set_later(&mut self.names, of, by, name),
            // Main is always there.
            ListEdit::Gone(of, gone) if of != ChangeId::MAIN => {
                set_later(&mut self.gone, of, by, gone);
            }
            _ => {}
        }
    }

    /// Takes a change as it is stored and sent. If it belongs to the open alternative, returns
    /// it as it was made, and also as it came if that was packed. Keeps it otherwise.
    /// `after` is the number of steps in the open one.
    pub fn sort_in(
        &mut self,
        change: Change,
        after: usize,
    ) -> Option<(Change, Option<Box<Change>>)> {
        self.read_list(&change);
        let packed = change.packed();
        let made_in = packed.map_or(ChangeId::MAIN, |(made_in, _)| made_in);
        if packed.is_some_and(|(_, bytes)| bytes.first() > Some(&newest_format())) {
            self.too_new.push(change.id);
        }
        if self.belongs(&change, made_in, self.open) {
            let made = match packed {
                Some((_, bytes)) => change.unpack(bytes).map(Some),
                None => Ok(change.with_author()),
            };
            match made {
                Ok(None) => return Some((change, None)),
                Ok(Some(made)) => return Some((made, Some(Box::new(change)))),
                // Without it, this is another song.
                Err(error) => self.locked = Some(error),
            }
        }
        self.places.insert(change.id, self.closed.len());
        self.closed.push(Closed {
            change,
            number: None,
            former_number: None,
            has_arrived: false,
            after,
        });
        None
    }

    pub fn count(&self) -> usize {
        self.closed.len()
    }

    /// Whether a change that does not belong to the open one is like this, as it was made. One
    /// that nobody can read is not.
    pub fn any_closed(&self, is_like_this: impl Fn(&Change) -> bool) -> bool {
        self.closed.iter().any(|it| match it.change.packed() {
            Some((_, bytes)) => (it.change.unpack(bytes)).is_ok_and(|made| is_like_this(&made)),
            None => is_like_this(&it.change),
        })
    }

    /// What somebody was called last in Main, where everybody begins, while another one is open.
    pub fn name_in_main(&self, person: PersonId) -> Option<&str> {
        let changes = self.closed.iter().rev().map(|it| &it.change);
        let mut writes = changes.flat_map(|it| &it.writes);
        let last = writes.find(|it| it.object == person.into() && it.field == Field::NAME);
        match &last?.value {
            Value::Text(name) => Some(name),
            _ => None,
        }
    }

    /// Whether nobody has ever made one.
    pub fn is_empty(&self) -> bool {
        self.begins.is_empty()
    }

    pub fn closed(&self, id: ChangeId) -> Option<&Closed> {
        self.places.get(&id).map(|place| &self.closed[*place])
    }

    /// The place in the whole log before this step of the open one: how many steps of that and
    /// how many other changes come before it.
    pub fn before(&self, step: usize) -> (usize, usize) {
        (step, self.closed.partition_point(|it| it.after <= step))
    }

    pub fn behind(&self, step: usize) -> (usize, usize) {
        (step + 1, self.before(step).1)
    }

    /// The place behind one that is not in the open one.
    pub fn behind_closed(&self, id: ChangeId) -> Option<(usize, usize)> {
        let place = *self.places.get(&id)?;
        Some((self.closed[place].after, place + 1))
    }

    /// The change before a place, if that is not in the open one.
    pub fn last_before(&self, (step, closed): (usize, usize)) -> Option<ChangeId> {
        let last = self.closed.get(closed.checked_sub(1)?)?;
        (last.after == step).then_some(last.change.id)
    }

    /// The server has just sent this one, if it is one of these.
    pub fn arrived(&mut self, id: ChangeId) {
        if let Some(closed) = self.closed.last_mut().filter(|it| it.change.id == id) {
            closed.has_arrived = true;
        }
    }

    /// Whether the server has sent one of these after the first ones.
    pub fn has_arrived_since(&self, count: usize) -> bool {
        self.closed.iter().skip(count).any(|it| it.has_arrived)
    }

    pub fn set_number(&mut self, id: ChangeId, number: u64) {
        if let Some(place) = self.places.get(&id) {
            self.closed[*place].number = Some(number);
        }
    }

    /// They were from a server that the project has left.
    pub fn forget_numbers(&mut self) {
        for closed in &mut self.closed {
            closed.former_number = closed.number.take().or(closed.former_number);
            closed.has_arrived = false;
        }
    }

    /// Every change of every alternative as it is stored and sent, in the order of the log.
    /// `steps` are those of the open one.
    pub fn with<'a>(&'a self, steps: &'a [Step]) -> impl Iterator<Item = Stored<'a>> + Clone {
        let last = std::iter::once(None);
        let mut place = 0;
        self.closed
            .iter()
            .map(Some)
            .chain(last)
            .flat_map(move |closed| {
                let end = closed.map_or(steps.len(), |it| it.after);
                let before = steps[place..end].iter().map(|step| Stored {
                    change: step.stored(),
                    number: step.number,
                    former_number: step.former_number,
                });
                place = end;
                before.chain(closed.map(|it| Stored {
                    change: &it.change,
                    number: it.number,
                    former_number: it.former_number,
                }))
            })
    }

    /// How a change that was made in the open alternative is stored and sent. None if that is
    /// just as it is.
    pub fn pack(&self, change: &Change) -> Option<Box<Change>> {
        (self.open != ChangeId::MAIN).then(|| Box::new(change.pack(self.open)))
    }

    /// At most by how much that is larger.
    pub fn packing(&self) -> usize {
        match self.open {
            ChangeId::MAIN => 0,
            _ => PACKED_BYTES,
        }
    }

    /// Fails if nobody can go on in the open alternative.
    pub fn check(&self) -> Result<(), EditError> {
        self.locked.as_ref().map_or(Ok(()), |why| Err(locked(why)))
    }

    /// The song of one alternative, from all changes as they are stored. An editor that opens
    /// it has the same.
    pub fn song<'a>(
        id: ChangeId,
        changes: impl Iterator<Item = &'a Change> + Clone,
    ) -> Result<Document, EditError> {
        let all = Self::new(id, changes.clone())?;
        let mut document = Document::default();
        for change in changes {
            let packed = change.packed();
            let made_in = packed.map_or(ChangeId::MAIN, |(made_in, _)| made_in);
            if !all.belongs(change, made_in, id) {
                continue;
            }
            match packed {
                Some((_, bytes)) => {
                    document.merge(&change.unpack(bytes).map_err(|why| locked(&why))?);
                }
                None => document.merge(change),
            }
        }
        Ok(document)
    }

    /// Main and then the others, the oldest first.
    pub fn ids(&self) -> impl Iterator<Item = ChangeId> {
        // Each parent comes before its children.
        let mut there = HashSet::from([ChangeId::MAIN]);
        let begins = self.begins.iter();
        let others =
            begins.filter(move |(id, it)| there.contains(&it.parent) && there.insert(**id));
        std::iter::once(ChangeId::MAIN).chain(others.map(|(id, _)| *id))
    }

    /// As it is shown, whatever somebody has sent.
    pub fn name(&self, id: ChangeId) -> String {
        if id == ChangeId::MAIN {
            return "Main".to_owned();
        }
        let name = self.names.get(&id).map(|(_, name)| one_line(name));
        name.filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Untitled".to_owned())
    }

    fn is_gone(&self, id: ChangeId) -> bool {
        self.gone.get(&id).is_some_and(|(_, gone)| *gone)
    }

    fn needs_update(&self, id: ChangeId) -> bool {
        let mut too_new = self
            .too_new
            .iter()
            .filter_map(|change| self.closed(*change));
        too_new.any(|it| self.belongs(&it.change, it.change.made_in(), id))
    }
}

fn locked(why: &ChangeError) -> EditError {
    EditError::Impossible(match why {
        ChangeError::TooNew => {
            "this alternative was edited with a newer version of Moss; update Moss to work on it"
        }
        ChangeError::Damaged => "a change of this alternative is damaged; work in another one",
    })
}

/// As much of a name as fits into one line of a menu.
fn one_line(name: &str) -> String {
    // These break the line, or turn the text around them.
    let is_plain = |c: &char| {
        !c.is_control() && !matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    let mut name: String = name.trim().chars().filter(is_plain).collect();
    name.truncate(name.floor_char_boundary(LONGEST_NAME));
    name.trim().to_owned()
}

fn set_later<T>(
    values: &mut HashMap<ChangeId, (ChangeId, T)>,
    of: ChangeId,
    by: ChangeId,
    value: T,
) {
    if values.get(&of).is_none_or(|(last, _)| *last <= by) {
        values.insert(of, (by, value));
    }
}

pub(crate) const NOT_THERE: EditError =
    EditError::Impossible("this alternative is not in the project");

impl Editor {
    /// Main, and then the others, the oldest first, also those that somebody has deleted.
    pub fn alternatives(&self) -> Vec<Alternative> {
        let all = &self.alternatives;
        let alternative = |id| Alternative {
            id,
            name: all.name(id),
            is_gone: all.is_gone(id),
            needs_update: all.needs_update(id),
        };
        all.ids().map(alternative).collect()
    }

    /// Who has deleted it. None if it is there.
    pub fn alternative_deleted_by(&self, id: ChangeId) -> Option<PersonId> {
        let (change, _) = self.alternatives.gone.get(&id).filter(|(_, gone)| *gone)?;
        // The list belongs to Main, so it is in the history while that is open.
        let step = self.history.step(*change);
        let author = step.map(|step| step.change.author.person);
        author.or_else(|| {
            let change = self.alternatives.closed(*change)?.change.with_author()?;
            Some(change.author.person)
        })
    }

    /// The one that is open. The project, the history and all edits are about this one.
    pub fn alternative(&self) -> ChangeId {
        self.alternatives.open
    }

    pub fn alternative_name(&self) -> String {
        self.alternatives.name(self.alternatives.open)
    }

    /// Makes an alternative that begins with what is here now, and opens it.
    ///
    /// Like all that follows, this is no edit of the song. So it fails within a gesture, also
    /// one that only [`Self::with_groups`] has begun.
    pub fn new_alternative(&mut self, name: &str) -> Result<ChangeId, EditError> {
        let name = self.check_new_alternative(name)?;
        let label = format!("New Alternative “{name}”");
        let known = Known::of(self.history.steps.iter());
        let begin =
            self.new_list_edit(&label, ListEdit::Begin(name, self.alternatives.open, known))?;
        if begin.is_too_large() {
            // The others would get what is done in there, but could not show it.
            return Err(EditError::Impossible(
                "the history of this project is too long for another alternative",
            ));
        }
        let id = begin.id;
        self.store_in_main(&begin)?;
        // From here on, everybody gets it.
        self.go_on_in(id);
        self.add(begin, &mut Vec::new());
        Ok(id)
    }

    /// Whether steps that are too large to be sent make another song of this.
    fn has_more_than_others(&self) -> bool {
        let steps = &self.history.steps;
        if !steps.iter().any(Step::is_only_here) {
            return false;
        }
        let mut others = Document::default();
        let sent = steps.iter().filter(|step| !step.is_only_here());
        sent.for_each(|step| others.merge(&step.change));
        Project::of(&others) != self.project
    }

    /// Reads another one and goes there, see [`Self::go_to`].
    pub fn open_alternative(&mut self, id: ChangeId) -> Result<(), EditError> {
        if id == self.alternatives.open {
            return self.between_gestures();
        }
        let there = self.read_alternative(id)?;
        self.go_to(there)
    }

    /// Whether [`Self::new_alternative`] can work: what a person can do something about.
    /// Returns the name as it will be.
    pub fn check_new_alternative(&self, name: &str) -> Result<String, EditError> {
        self.between_gestures()?;
        self.alternatives.check()?;
        if self.folder().is_none() {
            return Err(NOT_SAVED);
        }
        // Each one is later than the one in which it begins, or it is not in the list.
        if !self.is_followed(self.alternatives.open) {
            return Err(EditError::Impossible(
                "this alternative has a time that no clock shows. Open another alternative first",
            ));
        }
        if self.is_shared() {
            if self.has_more_than_others() {
                return Err(EditError::Impossible(
                    "the others do not have all of this song, because one step is too large to be \
                     shared. Undo that step first",
                ));
            }
            if self.history.can_redo_alone() {
                return Err(EditError::Impossible(
                    "the step that you have undone is too large to be shared, and Redo would \
                     bring it back for you alone. Make another edit first",
                ));
            }
        }
        a_name(name)
    }

    /// When something was changed last in an alternative, or when it was made.
    pub fn last_change(&self, id: ChangeId) -> ChangeId {
        self.last_changes().get(&id).copied().unwrap_or(id)
    }

    /// Of all, which needs as much time as for one.
    pub fn last_changes(&self) -> BTreeMap<ChangeId, ChangeId> {
        let changes = self.alternatives.with(&self.history.steps);
        last_changes(&self.alternatives, changes.map(|it| it.change))
    }

    /// The songs of the others than the open one, also of deleted ones, which can come back. `None`
    /// for one that a newer Moss has edited.
    ///
    /// Each reads the whole history, and a large one needs a lot of memory, so let it go before the
    /// next.
    pub fn closed_songs(&self) -> impl Iterator<Item = (ChangeId, Option<Project>)> + '_ {
        let all = &self.alternatives;
        let closed = all.ids().filter(|id| *id != all.open);
        closed.map(|id| {
            let changes = all.with(&self.history.steps).map(|it| it.change);
            let song = Alternatives::song(id, changes).ok();
            (id, song.map(|song| Project::of(&song)))
        })
    }

    /// The alternatives that have this change: the one in which it was made, and those that began
    /// with it.
    pub fn alternatives_with(&self, change: &Change) -> Vec<Alternative> {
        let mut all = self.alternatives();
        all.retain(|it| self.alternatives.belongs(change, change.made_in(), it.id));
        all
    }

    /// Whether somebody can go on in the open one. A newer Moss can have edited it meanwhile.
    pub fn check_alternative(&self) -> Result<(), EditError> {
        self.alternatives.check()
    }

    /// Another number says that a closed one has changed, also by what Moss settles there.
    pub fn closed_changes(&self) -> usize {
        self.alternatives.count()
    }

    fn files_of_closed(&self) -> Ref<'_, [(ChangeId, Option<BTreeSet<FileHash>>)]> {
        let all = &self.alternatives;
        let key = (all.open, all.count(), all.begins.len());
        let is_old = |it: &Option<FilesOfClosed>| it.as_ref().is_none_or(|(of, _)| *of != key);
        // Whatever changes another one while this one is open is a change more, also what Moss
        // settles there.
        if is_old(&all.files.borrow()) {
            let closed = self.closed_songs();
            let files = closed.map(|(id, song)| (id, song.map(|song| song.files_needed())));
            let files = files.collect();
            *all.files.borrow_mut() = Some((key, files));
        }
        Ref::map(all.files.borrow(), |found| {
            found.as_ref().map_or(&[][..], |(_, closed)| closed)
        })
    }

    /// Those that other alternatives play, or may play.
    pub(crate) fn add_uses_elsewhere(&self, files: &mut [AudioFile]) {
        let closed = self.files_of_closed();
        for row in files.iter_mut().filter(|row| row.uses() == 0) {
            for (id, needed) in closed.iter() {
                if (needed.as_ref()).is_none_or(|needed| needed.contains(&row.file)) {
                    row.alternatives.push(*id);
                }
            }
        }
    }

    pub fn rename_alternative(&mut self, id: ChangeId, name: &str) -> Result<(), EditError> {
        let old = self.name_to_edit(id)?;
        let name = a_name(name)?;
        if name == old {
            return Ok(());
        }
        let label = format!("Rename Alternative “{old}” to “{name}”");
        self.edit_list(&label, ListEdit::Name(id, name))
    }

    /// Hides it from everybody. Whoever has it open stays there.
    pub fn delete_alternative(&mut self, id: ChangeId) -> Result<(), EditError> {
        let label = format!("Delete Alternative “{}”", self.name_to_edit(id)?);
        match self.alternatives.is_gone(id) {
            true => Ok(()),
            false => self.edit_list(&label, ListEdit::Gone(id, true)),
        }
    }

    pub fn restore_alternative(&mut self, id: ChangeId) -> Result<(), EditError> {
        let label = format!("Restore Alternative “{}”", self.name_to_edit(id)?);
        match self.alternatives.is_gone(id) {
            true => self.edit_list(&label, ListEdit::Gone(id, false)),
            false => Ok(()),
        }
    }

    fn name_to_edit(&self, id: ChangeId) -> Result<String, EditError> {
        if id == ChangeId::MAIN {
            return Err(EditError::Impossible("Main cannot be renamed or deleted"));
        }
        match self.alternatives.is_there(id) {
            true => Ok(self.alternatives.name(id)),
            false => Err(NOT_THERE),
        }
    }

    fn edit_list(&mut self, label: &str, edit: ListEdit) -> Result<(), EditError> {
        self.between_gestures()?;
        let change = self.new_list_edit(label, edit)?;
        self.store_in_main(&change)?;
        self.add(change, &mut Vec::new());
        Ok(())
    }

    fn new_list_edit(&mut self, label: &str, edit: ListEdit) -> Result<Change, EditError> {
        let mut change = self.new_change(ChangeKind::Automatic, label)?;
        change.author.person = NOT_SAID;
        change.seen = SEEN;
        change.note(&MixEdit::List(self.me, edit));
        Ok(change)
    }
}

fn a_name(name: &str) -> Result<String, EditError> {
    match name.trim() {
        "" => Err(EditError::Impossible("an alternative needs a name")),
        name if name != one_line(name) => Err(EditError::Impossible(
            "this name is too long for an alternative, or has a line break or hidden characters",
        )),
        name => Ok(name.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;
    use crate::project::value::Birth;

    fn id(time: u64, session: u64) -> ChangeId {
        ChangeId { time, session }
    }

    fn change(id: ChangeId) -> Change {
        let author = Author {
            person: PersonId::from_raw(4),
            agent: None,
        };
        let mut change = Change::new(id, author, ChangeKind::Edit, "A");
        change.seen = 2;
        change
    }

    fn list(id: ChangeId, edit: ListEdit) -> Change {
        let mut change = change(id);
        change.kind = ChangeKind::Automatic;
        change.author.person = NOT_SAID;
        change.seen = SEEN;
        change.note(&MixEdit::List(PersonId::from_raw(4), edit));
        change
    }

    /// Takes back `of`, as the session 7 does it for the `nth` time.
    fn take_back(of: ChangeId, nth: u64) -> Change {
        let mut change = change(of.behind(nth, 7).unwrap());
        change.kind = ChangeKind::Undo(vec![of]);
        change
    }

    fn known(changes: &[Change]) -> Known {
        let steps = changes.iter().map(|it| Step::new(it.clone(), Vec::new()));
        Known::of(steps.collect::<Vec<_>>().iter())
    }

    /// The greatest number.
    const ALL_SEEN: [u8; 10] = [255, 255, 255, 255, 255, 255, 255, 255, 255, 1];

    #[test]
    fn the_bytes_of_a_packed_change_never_change() {
        let packed = change(id(3, 9)).pack(id(2, 9));
        let inner = [1, 3, 9, 0, 4, 0, 0, 0, 1, b'A', 2, 0];
        // Without its author, or an older Moss would think that this one knows Main.
        let mut bytes = vec![1, 3, 9, 0, 0, 0, 7, 0, 16];
        bytes.extend(b"Plug-in Settings");
        bytes.extend(ALL_SEEN);
        bytes.push(0);
        bytes.extend([0, 5, 2, 9, 12]);
        bytes.extend(inner);
        assert_eq!(packed.to_bytes(), bytes);

        // What a newer version puts behind it stays there.
        bytes.extend([9, 9]);
        let read = Change::from_bytes(&bytes).unwrap();
        assert_eq!(read.packed(), Some((id(2, 9), &inner[..])));
        assert_eq!(read.unpack(&inner), Ok(change(id(3, 9))));
        assert_eq!(read.to_bytes(), bytes);
    }

    #[test]
    fn the_bytes_of_the_list_never_change() {
        let (first, main) = (id(3, 9), ChangeId::MAIN);
        let known = known(&[change(first), take_back(first, 0)]);
        let begin = list(id(4, 9), ListEdit::Begin("Slow".into(), main, known));
        let rest = [
            0, 6, 0, 4, 0, 4, b'S', b'l', b'o', b'w', 0, 0, 1, 3, 9, 1, 3,
        ];
        // The take-back: 9 + (1 << 20) + 7.
        assert_eq!(begin.rest, [&rest[..], &[0x90, 0x80, 0x40]].concat());
        let mut bytes = vec![1, 4, 9, 0, 0, 0, 7, 0, 1, b'A'];
        bytes.extend(ALL_SEEN);
        bytes.push(0);
        bytes.extend(&begin.rest);
        assert_eq!(begin.to_bytes(), bytes);
        let shown = begin.with_author().unwrap();
        assert_eq!(shown.author.person, PersonId::from_raw(4));
        let name = list(id(5, 9), ListEdit::Name(id(4, 9), "Fast".into()));
        assert_eq!(name.rest, [0, 6, 0, 4, 1, 4, 9, 4, b'F', b'a', b's', b't']);
        let gone = list(id(6, 9), ListEdit::Gone(id(4, 9), true));
        assert_eq!(gone.rest, [0, 6, 0, 4, 2, 4, 9, 1]);
    }

    #[test]
    fn packing_never_adds_more_than_it_says() {
        let most = id(crate::change::LATEST, u64::MAX);
        let mut change = change(most);
        change.author.person = PersonId::from_raw(u128::MAX);
        change.seen = u64::MAX;
        change.label = "a".repeat(5_000_000);
        let size = change.to_bytes().len();
        let packed = change.pack(most).to_bytes().len();
        assert!(packed > size && packed <= size + PACKED_BYTES);
    }

    #[test]
    fn what_cannot_be_unpacked_is_a_harmless_change_of_main() {
        for damaged in [
            &[0, 5][..],
            &[0, 5, 2, 9],
            &[0, 5, 2, 9, 200, 1],
            &[0, 5, 0, 0, 1, 1],
            &[1, 5, 2, 9, 1, 1],
        ] {
            let mut change = change(id(3, 9)).pack(id(2, 9));
            change.rest = damaged.to_vec();
            assert_eq!(change.packed(), None, "{damaged:?}");
        }
    }

    /// Versions up to 0.2.11 would do in Main what these say outside.
    #[test]
    fn only_a_harmless_change_can_be_about_alternatives() {
        let packed = change(id(3, 9)).pack(id(2, 9));
        assert!(packed.packed().is_some());
        let writes = |change: &mut Change| {
            change.writes.push(crate::change::Write {
                object: crate::ObjectId::PROJECT,
                field: crate::Field::NAME,
                value: "Song".into(),
                origin: None,
            });
        };
        let saves = |change: &mut Change| change.kind = ChangeKind::Save;
        let is_newer = |change: &mut Change| change.prepare_takes();
        for spoil in [&writes as &dyn Fn(&mut Change), &saves, &is_newer] {
            let mut change = packed.clone();
            spoil(&mut change);
            let read = Change::from_bytes(&change.to_bytes()).unwrap();
            assert_eq!(read.packed(), None);
            assert_eq!(read.made_in(), ChangeId::MAIN);

            let mut change = list(id(4, 9), ListEdit::Gone(id(3, 9), true));
            assert!(change.is_of_list());
            spoil(&mut change);
            let read = Change::from_bytes(&change.to_bytes()).unwrap();
            assert!(read.is_plain() && read.with_author().is_none());
        }
    }

    #[test]
    fn known_covers_what_a_session_did_until_then_and_each_take_back_by_itself() {
        let [a, b] = [id(10, 1), id(20, 1)];
        let known = known(&[
            change(b),
            change(a),
            change(id(15, 3)),
            take_back(a, 0),
            take_back(a, 2),
        ]);
        for (it, is_known) in [
            (a, true),
            (id(1, 1), true),
            (b, true),
            (id(21, 1), false),
            (id(15, 3), true),
            (id(16, 3), false),
            (id(1, 2), false),
            (id(1, 4), false),
            (take_back(a, 0).id, true),
            // Its date is not later than the last one, and that says nothing.
            (take_back(a, 1).id, false),
            (take_back(a, 2).id, true),
            (take_back(b, 0).id, false),
        ] {
            assert_eq!(known.covers(&change(it)), is_known, "{it:?}");
        }
    }

    /// No server takes it, but it takes what the same session does later.
    #[test]
    fn what_is_too_large_is_known_only_by_itself() {
        let large = |id, bytes: usize| {
            let mut change = change(id);
            change.rest = vec![0; bytes - change.to_bytes().len()];
            assert_eq!(change.to_bytes().len(), bytes);
            change
        };
        let most = large(id(1, 1), 4 * 1024 * 1024);
        let too_large = large(id(2, 1), 4 * 1024 * 1024 + 1);
        assert!(!most.is_too_large() && too_large.is_too_large());
        let later = change(id(3, 1));
        // As a computer has it that did not get it, and the one of its author.
        let theirs = known(&[most.clone(), later.clone()]);
        assert!(theirs.covers(&most) && !theirs.covers(&too_large));
        let of_author = known(&[most.clone(), too_large.clone(), later]);
        assert!(of_author.covers(&most) && of_author.covers(&too_large));
        // It says nothing about those before it.
        assert!(!known(&[too_large]).covers(&most));
    }

    #[test]
    fn the_size_is_never_more_than_thought() {
        let write = |value| crate::change::Write {
            object: crate::ObjectId::from_raw(u128::MAX),
            field: crate::Field(u16::MAX),
            value,
            origin: Some(id(crate::change::LATEST, u64::MAX)),
        };
        let mut change = change(id(crate::change::LATEST, u64::MAX));
        change.author.person = PersonId::from_raw(u128::MAX);
        change.author.agent = Some(crate::Agent {
            task: u64::MAX,
            name: "Band".repeat(100),
        });
        change.seen = u64::MAX;
        let object = crate::ObjectId::from_raw(u128::MAX);
        let raw = u128::MAX;
        let (track, slot) = (crate::TrackId::from_raw(raw), crate::SlotId::from_raw(raw));
        let source = crate::SourceId::from_raw(raw);
        let (least, most) = (i64::MIN, i64::MAX);
        let parameter = crate::Automated::Parameter(slot, u32::MAX);
        for value in [
            Value::Unset,
            Value::Flag(true),
            least.into(),
            1.5.into(),
            "A".repeat(1000).as_str().into(),
            Value::Object(object),
            Value::Strip(track, least),
            Value::Placement(crate::project::value::Placement {
                track,
                sound_from: track,
                source_tick: least,
                at: least,
                layer: least,
            }),
            Value::Loop(crate::project::value::Loop::Until(least)),
            Value::Tempo(vec![(least, 1.5); 1000]),
            Value::Raw(vec![1; 1000].into()),
            Value::Birth(Birth::Clip),
            Value::Birth(Birth::Note {
                source,
                start: least,
                length: least,
                key: 255,
                velocity: 255,
            }),
            Value::Birth(Birth::Point {
                of: parameter,
                tick: least,
                value: 1.5,
            }),
            Value::Birth(Birth::FlexMarker {
                source,
                frame: least,
                heard_at: most,
            }),
        ] {
            change.writes.push(write(value));
            assert!(change.size_at_most() >= change.to_bytes().len());
        }
        change.kind = ChangeKind::Undo(vec![change.id; 1000]);
        change.label = "A".repeat(1000);
        change.rest = vec![1; 1000];
        assert!(change.size_at_most() >= change.to_bytes().len());
    }

    #[test]
    fn a_change_belongs_where_it_was_made_and_where_it_was_known() {
        let main = ChangeId::MAIN;
        let before = change(id(1, 1));
        let slow = list(id(10, 1), {
            ListEdit::Begin("Slow".into(), main, known(std::slice::from_ref(&before)))
        });
        let in_slow = change(id(11, 1));
        let slower = list(id(20, 2), {
            let known = known(&[before.clone(), in_slow.clone()]);
            ListEdit::Begin("Slower".into(), slow.id, known)
        });
        let later = change(id(30, 1));
        let all = Alternatives::new(slower.id, [&slower, &slow].into_iter()).unwrap();
        let (slow, slower) = (slow.id, slower.id);
        let of = |change: &Change, made_in| {
            [main, slow, slower].map(|to| all.belongs(change, made_in, to))
        };
        assert_eq!(of(&before, main), [true, true, true]);
        assert_eq!(of(&in_slow, slow), [false, true, true]);
        // The session was known until a later time, but not what it did in Main since then.
        assert_eq!(of(&change(id(10, 1)), main), [true, false, false]);
        assert_eq!(of(&later, main), [true, false, false]);
        assert_eq!(of(&later, slow), [false, true, false]);
        assert_eq!(of(&later, slower), [false, false, true]);
        assert_eq!(of(&later, id(9, 9)), [false, false, false]);
    }

    #[test]
    fn the_list_is_the_same_in_any_order() {
        let begin = |by, parent| {
            let begin = ListEdit::Begin("Slow".into(), parent, Known::default());
            list(by, begin)
        };
        let (slow, main) = (id(10, 1), ChangeId::MAIN);
        let changes = [
            begin(slow, main),
            list(id(12, 2), ListEdit::Name(slow, "Slower".into())),
            list(id(11, 3), ListEdit::Name(slow, "Fast".into())),
            list(id(13, 1), ListEdit::Gone(slow, true)),
            list(id(14, 1), ListEdit::Gone(slow, false)),
            // Its parent is not here.
            begin(id(15, 1), id(9, 9)),
            // Main stays as it is.
            list(id(12, 1), ListEdit::Name(main, "First".into())),
            list(id(12, 3), ListEdit::Gone(main, true)),
            // These would never end.
            begin(id(16, 1), id(16, 1)),
            begin(id(17, 1), id(18, 1)),
            begin(id(18, 1), id(17, 1)),
        ];
        for start in 0..changes.len() {
            let order = || changes.iter().cycle().skip(start).take(changes.len());
            for reversed in [false, true] {
                let mut order: Vec<_> = order().collect();
                if reversed {
                    order.reverse();
                }
                let all = Alternatives::new(slow, order.into_iter()).unwrap();
                assert!(all.ids().eq([main, slow]));
                assert_eq!([main, slow].map(|id| all.name(id)), ["Main", "Slower"]);
                assert!(!all.is_gone(slow) && !all.is_gone(main));
            }
        }
        assert!(Alternatives::new(id(15, 1), changes.iter()).is_err());
    }

    #[test]
    fn a_newer_version_can_add_to_the_list() {
        let slow = id(10, 1);
        let begin = ListEdit::Begin("Slow".into(), ChangeId::MAIN, Known::default());
        let mut begin = list(slow, begin);
        begin.rest.extend([7, 7]);
        let mut unknown = list(id(11, 1), ListEdit::Gone(slow, true));
        unknown.rest = vec![0, 6, 0, 4, 3, 10, 1, 1];
        let all = Alternatives::new(slow, [&begin, &unknown].into_iter()).unwrap();
        assert!(all.ids().eq([ChangeId::MAIN, slow]));
        assert_eq!(all.name(slow), "Slow");
        assert_eq!(
            unknown.with_author().unwrap().author.person,
            PersonId::from_raw(4)
        );
    }

    #[test]
    fn a_name_fits_into_one_line_whoever_has_sent_it() {
        let slow = id(10, 1);
        let shown = |name: &str| {
            let begin = ListEdit::Begin(name.into(), ChangeId::MAIN, Known::default());
            let all = Alternatives::new(slow, [&list(slow, begin)].into_iter());
            all.unwrap().name(slow)
        };
        assert_eq!(shown(" Slow\nand\u{202e} low\0 "), "Slowand low");
        assert_eq!(shown("\n"), "Untitled");
        assert_eq!(shown(&"慢".repeat(1000)), "慢".repeat(42));
        for good in ["Slow", "慢", "👩‍🎤 Live", "שיר"] {
            assert_eq!(shown(good), good);
            assert_eq!(a_name(&format!(" {good} ")).unwrap(), good);
        }
        for bad in ["", " ", "\n", "a\nb", "a\u{202e}b", &"a".repeat(129)] {
            assert!(a_name(bad).is_err(), "{bad:?}");
        }
        assert!(a_name(&"a".repeat(128)).is_ok());
    }
}
