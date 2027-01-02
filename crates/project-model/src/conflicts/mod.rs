//! What becomes of an edit that has crossed one of somebody else, so that neither author
//! had seen the other's.
//!
//! The table always merges two changes, but two that are right alone can be wrong
//! together: both have moved the music behind a section, or have put the same region into
//! another one. Then one of them is taken back by the computer of its author, with a
//! change like any other. So the table is still all that everybody has to agree about, and
//! an older Moss need not know anything of this.
//!
//! * Of two that do not fit together, the one goes that the server got later. The first of
//!   any number therefore stays.
//! * What takes it back is dated right behind it, see [`ChangeId::behind`], and says what
//!   would be there without it. So it wins over that change and over nothing newer. It does
//!   not matter when it arrives, or if it is made twice.
//! * If somebody has built on the later one, or if it holds a recording, it stays, too, and
//!   both authors are told. [`ChangeKind::Kept`] writes that down for the others, and for
//!   the time after a restart.
//! * What can simply be made again on what is there now is made again by the computer of
//!   its author, see [`again`]: a cut that was taken back, and edits of notes that somebody
//!   else has put into another region. And what was done to a region that somebody else has
//!   cut or joined is done to all its parts, see [`parts`].
//! * Everything else that has crossed stays as it is. If the region or the track of such
//!   an edit is gone, or if the song has changed under it, its author is told. But a
//!   recording brings its region back or gets one of its own, unless somebody who knew it has
//!   hidden it. A step that a computer only repeats knows no more than the edit that it repeats,
//!   see [`Change::repeats`].
//! * If both have given the same thing another value, the table keeps the later one. The author
//!   of the other one is told, see [`overwritten`].

mod overwritten;
mod reapply_edits;
mod split_regions;
mod use_mine;

pub use use_mine::LostValue;

use std::cell::{OnceCell, Ref, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

pub(crate) use reapply_edits::SPLIT;
use reapply_edits::{COPIED, Copied, Cut, KEEP_EDIT, Origins, source_in};
use split_regions::Crossed;

use crate::change::{MixEdit, Write};
use crate::change_table::{Entry, Record};
use crate::history::Step;
use crate::project::arrangement::SongSection;
use crate::project::value::Birth;
use crate::project_folder::{Logged, ProjectFolder};
use crate::time::chord::chord_start;
use crate::{
    Author, Automated, Change, ChangeId, ChangeKind, Clip, ClipId, Document, EditError, Editor,
    Field, ObjectId, PersonId, Project, SongSectionId, SourceId, Ticks, Value,
};

/// Edits of mine that have crossed one of somebody else, and what has become of them.
#[derive(Clone, Debug, PartialEq)]
pub struct EditConflict {
    /// Mine, the oldest first. All of one person, or of one task of an agent.
    pub changes: Vec<ChangeId>,
    /// The other edit.
    pub theirs: ChangeId,
    pub author: Author,
    pub outcome: Outcome,
    /// What happened and what to do now, in plain words.
    pub text: String,
    /// The values that were replaced, for [`Editor::use_mine`]. Empty if it cannot bring back
    /// everything that the text counts.
    pub lost: Vec<LostValue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// They did not fit together with the other edit, and are undone.
    TakenBack,
    /// They do not fit together with the other edit, and both are in the song.
    Both,
    /// What they were done to is gone.
    Lost,
    /// It was gone, but there is a recording in it, so it was brought back.
    Recovered,
    /// The song has changed around them, and they stand in another part of it.
    Moved,
    /// The other edit has given the same things other values, and those count.
    Overwritten,
    /// The other edit has put copies of their notes into another region, and they were made
    /// again there. Only agents are told, because they know the ids of the notes.
    MadeAgain,
}

#[cfg(test)]
thread_local! {
    /// How often everything that was ever written has been looked through to take something back.
    pub(crate) static HISTORY_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How often a whole step has been read to see what it has done.
    pub(crate) static SHAPES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How far the history has been looked through.
#[derive(Default)]
pub(crate) struct Looked {
    /// Something has come, or the server has got something.
    pub has_news: bool,
    /// Something has come that is only looked at when the server has got what I did before.
    waits: bool,
    /// Those whose edits have crossed a step before this one have been told.
    pub told: usize,
    /// How many changes of other alternatives the log has before that place. Up to 0.2.11,
    /// these are steps of Main, too, and the log can name one of them.
    pub told_elsewhere: usize,
    /// My steps before this one have been compared with all that the server got earlier.
    pub judged: usize,
    /// Steps of others that their authors' computers are about to take back, and the one
    /// because of which. They must not hide anything.
    going: BTreeMap<usize, usize>,
    /// The same from before the start, but both are of one person, who has probably only started
    /// Moss again between them. Only a second computer would still take one back. So nobody waits
    /// for that, but what they hide is looked at only when that person has worked on.
    of_one: BTreeMap<usize, usize>,
    /// Steps before this one have been looked through for `going`. After the start this is what
    /// the log says, so it can be before `told` if 0.2.13 has looked at some.
    searched: usize,
    /// What the log says about `going`.
    written_going: BTreeMap<usize, usize>,
    /// Takings back before this step are compared with all that is older.
    renewed: usize,
    /// What a look has found whose result the disk has refused.
    untold: Vec<EditConflict>,
    /// Every change is compared with many others, so this is kept as long as that takes.
    shapes: RefCell<HashMap<ChangeId, Arc<Shape>>>,
    past: RefCell<Past>,
}

/// What a change has done to the sections of the song.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Frames {
    Same,
    Appended,
    Resized,
    Removed,
    Rebuilt,
}

#[derive(Default)]
struct TakeEdits {
    flattened: Vec<(ObjectId, Option<ObjectId>)>,
    chosen: Vec<ObjectId>,
    made: Vec<ObjectId>,
    painted: Vec<ObjectId>,
}

impl TakeEdits {
    // Flatten copies the choice into ordinary regions. The fallback source of
    // a concurrent choice must never replace the music in those regions.
    fn conflicts(&self, other: &Self) -> bool {
        self.flattened.iter().any(|(clip, comp)| {
            other.chosen.contains(clip) || comp.is_some_and(|id| other.painted.contains(&id))
        })
    }

    fn paints_on(&self, older: &Self) -> bool {
        self.painted.iter().any(|comp| older.made.contains(comp))
    }

    fn changed(&self) -> bool {
        !self.flattened.is_empty() || !self.chosen.is_empty() || !self.painted.is_empty()
    }
}

/// What another change may not fit together with.
struct Shape {
    mix: Mix,
    takes: TakeEdits,
    frames: Frames,
    /// Regions that went with their sections.
    moved: HashSet<ObjectId>,
    /// Of every region that it deleted or took a part of: the regions that have its music
    /// instead. The region itself if it has that of others now, or is there again.
    heirs: HashMap<ObjectId, HashSet<ObjectId>>,
    /// What it wrote to let a region have the music of others: an edge or a take.
    carriers: Vec<Write>,
    /// The notes of the deleted regions are in a new one, as copies.
    melts: bool,
}

impl Shape {
    /// Whether both can be in the song if neither author had seen the other's.
    fn fits(&self, other: &Self) -> bool {
        use Frames::*;
        let (low, high) = (self.frames.min(other.frames), self.frames.max(other.frames));
        let frames = matches!(
            (low, high),
            (Same, _) | (Appended, Appended | Resized | Removed) | (Resized, Resized)
        );
        // With two different heirs the same music would play twice. If both have done the
        // same, the heirs are the same, see [`ObjectId::same_edit`].
        let is_twice = || {
            let (few, many) = match self.heirs.len() < other.heirs.len() {
                true => (&self.heirs, &other.heirs),
                false => (&other.heirs, &self.heirs),
            };
            few.iter().any(|(region, heirs)| {
                let others = many.get(region);
                others.is_some_and(|others| !heirs.is_subset(others) && !others.is_subset(heirs))
            })
        };
        // Nor does it fit that one draws out a region from which the other cuts a part.
        let draws = |a: &Self, b: &Self| {
            a.carriers.iter().any(|carrier| {
                let heirs = b.heirs.get(&carrier.object).into_iter().flatten();
                heirs.into_iter().any(|heir| *heir != carrier.object)
            })
        };
        let is_cut = draws(self, other) || draws(other, self);
        // Nor that it draws out one that plays a single take now.
        let is_flat = |a: &Self, b: &Self| {
            let mut flat = b.takes.flattened.iter();
            flat.any(|(clip, _)| a.carriers.iter().any(|w| w.object == *clip))
        };
        let is_flat = is_flat(self, other) || is_flat(other, self);
        frames
            && !is_cut
            && !is_flat
            && !is_twice()
            && !self.takes.conflicts(&other.takes)
            && !other.takes.conflicts(&self.takes)
            && self.mix.fits(&other.mix)
    }

    /// Whether this would be wrong without the older one, which its author knew.
    fn stands_on(&self, older: &Self) -> bool {
        let has_moved_it = self
            .moved
            .iter()
            .any(|region| older.heirs.contains_key(region));
        let mut made = older.heirs.values().flatten().chain(&older.moved);
        let has_used_it = made.any(|region| self.heirs.contains_key(region));
        // A new section comes behind the last one, which can be another one then.
        let has_followed_it = self.frames != Frames::Same && older.frames == Frames::Removed;
        let has_painted_on_it = self.takes.paints_on(&older.takes);
        has_moved_it || has_used_it || has_followed_it || has_painted_on_it || !older.fits(self)
    }
}

// ---- mixing ---------------------------------------------------------------

#[derive(Default)]
struct Mix {
    rides: Vec<(Automated, Range<Ticks>)>,
    prints: HashSet<ObjectId>,
    routes: Vec<(crate::TrackId, crate::TrackId)>,
}

impl Mix {
    fn of(editor: &Editor, change: &Change) -> Self {
        use crate::TrackId;
        let mut mix = Self::default();
        for edit in change.mix_edits() {
            match edit {
                MixEdit::Ride(of, span) => mix.rides.push((of, span)),
                MixEdit::Print(source) => {
                    mix.prints.insert(source);
                }
                MixEdit::Actions(_)
                | MixEdit::UndoneActions(_)
                | MixEdit::Repeats(_)
                | MixEdit::Packed(..)
                | MixEdit::List(..) => {}
            }
        }
        for w in &change.writes {
            let route = match (w.field, &w.value) {
                (Field::OUTPUT, Value::Object(to)) => (TrackId(w.object), TrackId(*to)),
                (_, Value::Birth(Birth::Send { track, to })) => (*track, *to),
                (Field::SEND_TO, Value::Object(to)) => {
                    let Some(Birth::Send { track, .. }) = editor.birth(w.object) else {
                        continue;
                    };
                    (*track, TrackId(*to))
                }
                (Field::SIDE_CHAIN, Value::Object(from)) => {
                    let Some(slot) = editor.project.slot(crate::SlotId(w.object)) else {
                        continue;
                    };
                    (TrackId(*from), slot.track)
                }
                _ => continue,
            };
            mix.routes.push(route);
        }
        mix
    }

    fn fits(&self, other: &Self) -> bool {
        self.prints.is_disjoint(&other.prints) && self.same_curve(other).is_none()
    }

    /// A curve that both have written, and where. Each ride ends with a point beside it,
    /// so two that only touch would bend each other as well.
    fn same_curve(&self, other: &Self) -> Option<(Automated, Ticks)> {
        self.rides.iter().find_map(|(of, a)| {
            let mut theirs = other.rides.iter().filter(|(target, _)| target == of);
            let (_, b) = theirs.find(|(_, b)| a.start <= b.end && b.start <= a.end)?;
            Some((*of, a.start.max(b.start)))
        })
    }

    // The view has already broken the loop. Check both proposed edges
    // against the remaining paths, whichever edge the view dropped.
    fn feeds_back(&self, other: &Self, p: &Project) -> bool {
        self.routes.iter().any(|&(a, b)| {
            other
                .routes
                .iter()
                .any(|&(c, d)| p.would_cycle(c, b) && p.would_cycle(a, d))
        })
    }
}

impl Editor {
    /// Why a step was taken back if it was for the mix, or else nothing.
    fn mix_reason(&self, id: ChangeId, winner: ChangeId) -> String {
        let (Some(a), Some(b)) = (self.history.step(id), self.history.step(winner)) else {
            return String::new();
        };
        let mine = Mix::of(self, &a.change);
        let theirs = Mix::of(self, &b.change);
        if !mine.prints.is_disjoint(&theirs.prints) {
            "to avoid playing two bounces of the same source".into()
        } else if let Some((of, tick)) = mine.same_curve(&theirs) {
            let bar = self.project.bars().at(tick).index + 1;
            let curve = self.describe_curve(of);
            format!("because both wrote {curve} around bar {bar}")
        } else if mine.feeds_back(&theirs, &self.project) {
            "to avoid a feedback loop".into()
        } else {
            String::new()
        }
    }

    fn describe_curve(&self, of: Automated) -> String {
        let (what, whose) = match of {
            Automated::Volume(track) => ("the volume", track.0),
            Automated::Pan(track) => ("the pan", track.0),
            Automated::Mute(track) => ("the mute", track.0),
            Automated::Level(send) => ("the level", send.0),
            Automated::Knob(slot, _) => ("a knob", slot.0),
            Automated::Parameter(slot, _) => ("a parameter", slot.0),
            Automated::Tempo => return "the tempo".into(),
        };
        format!("{what} of {}", self.describe(whose))
    }
}

/// What some steps have done, by what they have written to.
#[derive(Default)]
struct Work {
    places: Vec<usize>,
    writes: HashMap<(ObjectId, Field), Vec<usize>>,
    /// Also everything that such an object is a part of.
    objects: HashMap<ObjectId, Vec<usize>>,
}

/// Where regions and chords have ever been and what they have shown, each with the step that
/// has written it. So nobody has to look through the whole history for every one of them.
#[derive(Default)]
struct Past {
    count: usize,
    values: HashMap<(ObjectId, Field), Vec<(usize, Entry)>>,
    /// What several can have made, see [`ObjectId::same_edit`], with the steps that have.
    same: HashMap<ObjectId, Vec<usize>>,
    /// If it is a region, the sources that they have given it, and the other way round.
    made: HashMap<ObjectId, Vec<SourceId>>,
    made_for: HashMap<SourceId, Vec<ObjectId>>,
}

impl Past {
    const FIELDS: [Field; 8] = [
        Field::PLACEMENT,
        Field::REVERSE,
        Field::FLEX,
        Field::START,
        Field::LEFT,
        Field::RIGHT,
        Field::SOURCE,
        Field::TAKE,
    ];

    fn knows(write: &Write) -> bool {
        Self::FIELDS.contains(&write.field)
            || matches!(write.value, Value::Birth(Birth::Chord { .. }))
    }

    fn add(&mut self, place: usize, change: &Change) {
        for write in change.writes.iter().filter(|w| Self::knows(w)) {
            let written = self.values.entry((write.object, write.field)).or_default();
            written.push((place, write.entry(change.id)));
        }
        let mut same = change.made_like_others().peekable();
        if same.peek().is_none() {
            return;
        }
        let mut sources = HashMap::new();
        for write in change.writes.iter().filter(|w| w.field == Field::SOURCE) {
            if let Value::Object(source) = write.value {
                sources.entry(write.object).or_insert(SourceId(source));
            }
        }
        for region in same {
            self.same.entry(region).or_default().push(place);
            if let Some(source) = sources.get(&region) {
                self.made.entry(region).or_default().push(*source);
                self.made_for.entry(*source).or_default().push(region);
            }
        }
    }

    /// The steps that have made one of these objects.
    fn makers<'a>(&self, objects: impl IntoIterator<Item = &'a ObjectId>) -> BTreeSet<usize> {
        let makers = objects.into_iter().filter_map(|it| self.same.get(it));
        makers.flatten().copied().collect()
    }

    /// The sources that others have given to the regions which somebody has made with this
    /// one.
    fn copies(&self, source: SourceId) -> HashSet<SourceId> {
        let regions = self.made_for.get(&source).into_iter().flatten();
        let others = regions.filter_map(|region| self.made.get(region)).flatten();
        others.copied().filter(|other| *other != source).collect()
    }

    /// What somebody sees who knows these steps.
    fn value(
        &self,
        object: ObjectId,
        field: Field,
        knows: impl Fn(usize) -> bool,
    ) -> Option<&Entry> {
        let written = self.values.get(&(object, field))?.iter();
        let written = written.filter(|(at, _)| knows(*at)).map(|(_, entry)| entry);
        written.max_by_key(|entry| entry.stamp)
    }

    /// Where the zero of the source of a region is for them.
    fn zero(&self, region: ObjectId, knows: impl Fn(usize) -> bool) -> Option<Ticks> {
        match self.value(region, Field::PLACEMENT, knows)?.value {
            Value::Placement(place) => Some(place.zero()),
            _ => None,
        }
    }
}

/// The sections that somebody saw after each of some steps.
type Sections = HashMap<usize, Vec<SongSection>>;

/// All that has been written to some values.
#[derive(Default)]
struct Written {
    values: HashMap<(ObjectId, Field), Vec<(ChangeId, Entry)>>,
    /// Who has made those of the objects that several can make, see
    /// [`ObjectId::same_edit`].
    made: HashMap<ObjectId, Vec<ChangeId>>,
}

impl Written {
    fn add(&mut self, change: &Change) {
        for write in &change.writes {
            if let Some(values) = self.values.get_mut(&(write.object, write.field)) {
                values.push((change.id, write.entry(change.id)));
                if write.field == Field::BIRTH && write.object.is_of_same_edit() {
                    self.made.entry(write.object).or_default().push(change.id);
                }
            }
        }
    }

    /// What makes the project as it would be without this change: every value that it
    /// wrote, as it is in what is older.
    fn without(&self, change: &Change) -> Vec<Write> {
        let id = change.id;
        let is_of_it = |other: ChangeId| other == id || other.is_behind(id);
        let newest = |key: (ObjectId, Field), of_it: bool| {
            let values = self.values.get(&key).into_iter().flatten();
            let values = values.filter(|(other, _)| match is_of_it(*other) {
                true => of_it,
                false => !of_it && *other < id,
            });
            values
                .max_by_key(|(other, _)| *other)
                .map(|(_, entry)| entry)
        };
        let born = change.writes.iter().filter(|w| w.field == Field::BIRTH);
        let deleted = born.map(|w| (w.object, Field::DELETED));
        let written = change.writes.iter().map(|w| (w.object, w.field));
        let mut known = HashSet::new();
        let keys = deleted.chain(written).filter(|key| known.insert(*key));

        let mut writes = Vec::new();
        for (object, field) in keys {
            let now = newest((object, field), true);
            let birth = (object, Field::BIRTH);
            let is_born = newest(birth, true).is_some() && newest(birth, false).is_none();
            // If somebody else has made it later, only what that one left out counts.
            let made = self.made.get(&object).into_iter().flatten();
            let is_hidden = field == Field::BIRTH || made.copied().all(is_of_it);
            let (value, origin) = match newest((object, field), false) {
                _ if is_born && field == Field::DELETED => (Value::Flag(true), id),
                _ if is_born && is_hidden => continue,
                Some(entry) => (entry.value.clone(), entry.origin),
                None => (Value::Unset, ChangeId::NOBODY),
            };
            let is_so = match now {
                Some(entry) => (&entry.value, entry.origin) == (&value, origin),
                None => value == Value::Unset,
            };
            if !is_so {
                writes.push(Write {
                    object,
                    field,
                    value,
                    origin: Some(origin),
                });
            }
        }
        writes
    }
}

/// Whether a value of this field can hide a recording.
fn can_hide(field: Field) -> bool {
    matches!(
        field,
        Field::DELETED | Field::LEFT | Field::RIGHT | Field::SOURCE | Field::TAKE
    )
}

/// The label of a step that shows a recording again.
const KEEP_RECORDING: &str = "Keep Recording";

/// Values of a step, each with the edit that has given it first.
type FirstEdits = HashMap<(ObjectId, Field), ChangeId>;

/// What is found when steps of others are compared with mine.
#[derive(Default)]
struct Found {
    met: Vec<Met>,
    /// Steps of mine around which the song has changed, and because of which step. One
    /// message for each, also if it has changed several times.
    around: BTreeMap<ChangeId, ChangeId>,
    /// Steps that have put notes into other regions, as copies.
    copied: Vec<Copied>,
    /// Steps that have cut or joined regions, and what I have done without knowing it.
    crossed: Vec<Crossed>,
    rescued: Vec<Rescued>,
    /// Recordings of mine, and the last step that can have hidden a part of them.
    recorded: BTreeMap<ChangeId, ChangeId>,
    shown: OnceCell<Shown>,
}

/// What must come back, because I have recorded something into it.
struct Rescued {
    recording: ChangeId,
    /// The step that has deleted it.
    by: ChangeId,
    objects: Vec<ObjectId>,
    what: String,
}

/// Sources and take folders, with the parts of them that regions show.
type Shown = HashMap<ObjectId, Vec<Range<Ticks>>>;

/// Edits of one author that have crossed the same change.
struct Met {
    changes: Vec<ChangeId>,
    theirs: ChangeId,
    outcome: Outcome,
    /// For the text. What it says depends on the outcome.
    what: String,
    lost: Vec<LostValue>,
}

impl Entry {
    /// Whether this change has written it: the value itself, or an undo that has put back
    /// what was there before.
    fn is_of(&self, change: &Change) -> bool {
        self.origin == change.id || self.stamp == change.id
    }
}

impl Change {
    /// The change that this one was dated behind to take it back.
    pub(crate) fn takes_back(&self) -> Option<ChangeId> {
        let last = match &self.kind {
            ChangeKind::Undo(ids) => *ids.last()?,
            ChangeKind::Redo(id) => *id,
            _ => return None,
        };
        // An ordinary undo is always later than what it undoes.
        self.id.is_behind(last).then_some(last)
    }

    /// Whether it holds something that cannot be played again. Of recorded notes only
    /// the label says so.
    pub(crate) fn is_recording(&self) -> bool {
        let is_audio = |w: &Write| matches!(w.value, Value::Birth(Birth::Recording(_)));
        (self.label == "Record" || self.writes.iter().any(is_audio))
            && !self.mix_edits().any(|e| matches!(e, MixEdit::Print(_)))
    }

    /// What it made and somebody else can have made as well, see [`ObjectId::same_edit`].
    fn made_like_others(&self) -> impl Iterator<Item = ObjectId> {
        let born = self.writes.iter().filter(|w| w.field == Field::BIRTH);
        born.map(|w| w.object)
            .filter(|object| object.is_of_same_edit())
    }

    /// Whether it only puts back what somebody else has written over, see
    /// [`Editor::renew_written_over`].
    fn is_renewal(&self) -> bool {
        self.kind == ChangeKind::Automatic && self.label == KEEP_EDIT
    }

    /// Whether it gives recordings regions of their own, see [`Editor::show_recordings`].
    fn gives_own_regions(&self) -> bool {
        self.kind == ChangeKind::Automatic
            && self.label == KEEP_RECORDING
            && self.writes.iter().any(|w| w.field == Field::BIRTH)
    }

    /// What a computer has only done again because of others, of the values that can hide a
    /// recording. 0.2.8 did not write that down.
    fn repeats(&self) -> FirstEdits {
        let marks = self.mix_edits().flat_map(|edit| match edit {
            MixEdit::Repeats(marks) => marks,
            _ => Vec::new(),
        });
        // Only an earlier step can be repeated.
        let marks = marks.filter(|(id, _)| *id < self.id);
        let values = marks.flat_map(|(id, keys)| keys.into_iter().map(move |key| (key, id)));
        values.collect()
    }

    /// Whether the author of this change, which is the step at `place` here, knew the one
    /// that is at `at`.
    pub(crate) fn is_made_after(&self, place: usize, at: usize, older: &Step) -> bool {
        let is_same = older.change.writing_session() == self.writing_session() && at < place;
        is_same || older.number.is_some_and(|number| number <= self.seen)
    }

    /// A take-back borrows the time of the original edit and a nearby
    /// session number. It still belongs to the original session.
    pub(crate) fn writing_session(&self) -> u64 {
        self.takes_back().unwrap_or(self.id).session
    }

    /// A take-back can hide work its author has already received. Look
    /// back to the edit that made the disappearing region. If it was an undo,
    /// what that had undone is there again.
    fn seen_before(&self, editor: &Editor) -> u64 {
        let step = |id| editor.history.step(id).map(|step| &step.change);
        let Some(gone) = self.takes_back().and_then(step) else {
            return self.seen;
        };
        let undone = match &gone.kind {
            ChangeKind::Undo(ids) => ids.as_slice(),
            _ => &[],
        };
        let seen = undone.iter().filter_map(|id| step(*id)).map(|it| it.seen);
        seen.fold(gone.seen, u64::min)
    }

    /// Whether somebody has done it, and may miss it.
    pub(crate) fn is_work(&self) -> bool {
        self.takes_back().is_none()
            && !matches!(
                self.kind,
                ChangeKind::Save | ChangeKind::Automatic | ChangeKind::Kept(_)
            )
    }
}

/// Whether a region shows more of its source now, or has become a take folder.
fn shows_more(write: &Write, before: Option<&Entry>) -> bool {
    let edge = |value: &Value| match value {
        Value::Integer(tick) => Some(*tick),
        _ => None,
    };
    // An edge that is not set is that of the source.
    let old = before.and_then(|entry| edge(&entry.value));
    let new = edge(&write.value);
    match write.field {
        Field::TAKE => write.value != Value::Unset,
        Field::LEFT => old.is_some_and(|old| new.is_none_or(|new| new < old)),
        Field::RIGHT => old.is_some_and(|old| new.is_none_or(|new| new > old)),
        _ => false,
    }
}

/// The section at this time, and how far behind its start.
fn section_at(sections: &[SongSection], tick: Ticks) -> Option<(&SongSection, Ticks)> {
    let section = sections.iter().rfind(|s| s.start <= tick)?;
    let into = tick - section.start;
    (into < section.length).then_some((section, into))
}

/// The first time in here that is in another part of the song in `b` than it was in `a`,
/// `by` ticks earlier.
fn first_difference(
    a: &[SongSection],
    b: &[SongSection],
    span: &Range<Ticks>,
    by: Ticks,
) -> Option<Ticks> {
    let place = |sections, tick| -> Option<(SongSectionId, Ticks)> {
        section_at(sections, tick).map(|(section, into)| (section.id, into))
    };
    let old = a.iter().map(|s| (s.start + by, s.length));
    let edges = old.chain(b.iter().map(|s| (s.start, s.length)));
    let edges = edges.flat_map(|(start, length)| [start, start + length]);
    let edges = edges.filter(|tick| span.contains(tick));
    let differs = |tick: &Ticks| place(a, *tick - by) != place(b, *tick);
    edges.chain([span.start]).filter(differs).min()
}

impl Editor {
    /// Whether [`Self::settle_crossings`] has seen everything that has come.
    pub fn is_settled(&self) -> bool {
        self.can_edit_by_itself() && !self.looked.has_news
    }

    /// Whose Moss probably still has to take something back that does not fit together with the
    /// edit of somebody else. Nobody can do it for them.
    pub fn awaited(&self) -> BTreeSet<PersonId> {
        self.awaited_steps().into_values().collect()
    }

    /// The steps that [`Self::awaited`] is about, and whose they are.
    pub fn awaited_steps(&self) -> BTreeMap<ChangeId, PersonId> {
        let going = self.looked.going.iter();
        let going = going.filter(|(place, reason)| self.are_of_two(**place, **reason));
        going
            .map(|(place, _)| (self.history.steps[*place].change.id, self.author_of(*place)))
            .collect()
    }

    /// What somebody has done before and after they started Moss again looks crossed when it
    /// comes at once. Their own copy knows better.
    fn are_of_two(&self, place: usize, reason: usize) -> bool {
        self.author_of(place) != self.author_of(reason)
    }

    fn author_of(&self, place: usize) -> PersonId {
        self.history.steps[place].change.author.person
    }

    /// Looks at what has come from the others, and at what the server has got from here,
    /// since the last call. Takes back what does not fit together with it, and returns
    /// what the authors of edits here should know. Call it between gestures.
    ///
    /// After [`EditError::Disk`], the song shows the result all the same, and the next call says
    /// what they should know. The disk gets it with the next edit, and the others after that.
    pub fn settle_crossings(&mut self) -> Result<Vec<EditConflict>, EditError> {
        if !self.can_edit_by_itself() {
            return Ok(Vec::new());
        }
        // If it fails, it is tried again with the next news, not all the time.
        if !std::mem::take(&mut self.looked.has_news) {
            return Ok(std::mem::take(&mut self.looked.untold));
        }
        // A crash must not leave what is taken back without what is made again for it.
        if let Some(folder) = self.folder_mut() {
            folder.hold();
        }
        let told = self.settle_news();
        // Also after an error, because the song shows what was done until then.
        let written = self.folder_mut().map_or(Ok(()), ProjectFolder::release);
        self.looked.untold.extend(told?);
        written.map_err(EditError::Disk)?;
        Ok(std::mem::take(&mut self.looked.untold))
    }

    fn settle_news(&mut self) -> Result<Vec<EditConflict>, EditError> {
        let mut met = Vec::new();
        self.looked.shapes.take();
        self.looked.past.take();
        let end = self.history.steps.len();
        let count_before = end;
        let staying = self.find_going();
        let cuts = self.take_back_losers(&mut met)?;
        self.renew_take_backs()?;
        if self.history.steps[self.looked.told.min(end)..end]
            .iter()
            .any(|s| {
                s.has_arrived && matches!(s.change.kind, ChangeKind::Undo(_) | ChangeKind::Redo(_))
            })
        {
            self.restore_shared_deletes()?;
        }
        // One of mine that may still have to go can hide what would be told.
        let count = self.first_open().unwrap_or(end);
        self.renew_written_over(count)?;
        let mut copied = self.gone_with_undo(&mut met);
        copied.extend(self.copied_without(count, &met));
        self.look_at_news(staying.clone(), count..end, copied, &mut met)?;
        self.tell_of_notes_gone_with_parts(end, &mut met);
        // Only now, or a part of a region in another section would belong to a cut that
        // knows the new order already, and its author would not be told.
        let mut origins = Origins::new();
        for (id, winner, cuts) in cuts {
            if !self.cut_again(&cuts, &mut origins) {
                self.meet(&mut met, id, winner, Outcome::TakenBack, String::new());
            }
        }
        self.tell_of_values(self.looked.told, count, &staying, &mut met);
        let end = self.first_open().unwrap_or(self.history.steps.len());
        self.told_until(self.alternatives.before(end));
        // The next start goes on from here. If it looked at the same steps again, it could decide
        // something else, because the song has changed since then. So the log has to say that they
        // have been looked at, but not more than that: this happens with each edit that comes.
        let steps = &self.history.steps;
        let looked_at = steps.iter().take(self.looked.told).skip(self.looked.judged);
        let has_looked = { looked_at }.any(|step| step.has_arrived);
        let searched = steps.iter().skip(self.looked.searched);
        let has_searched =
            { searched }.any(|step| step.has_arrived && step.change.is_looked_after());
        self.looked = Looked {
            has_news: false,
            waits: self.has_more(),
            told: self.looked.told,
            told_elsewhere: self.looked.told_elsewhere,
            judged: end,
            going: std::mem::take(&mut self.looked.going),
            of_one: std::mem::take(&mut self.looked.of_one),
            searched: self.history.steps.len(),
            written_going: std::mem::take(&mut self.looked.written_going),
            renewed: self.looked.renewed,
            untold: std::mem::take(&mut self.looked.untold),
            ..Looked::default()
        };
        let mut going = self.looked.going.clone();
        going.extend(&self.looked.of_one);
        if has_searched || going != self.looked.written_going {
            self.write_going(going);
        }
        // What this look has made again itself would say that nothing waits any more.
        let has_made = self.history.steps.len() > count_before;
        // A notice on its own leaves no edit to mark how far we got.
        let has_news = has_looked || !met.is_empty() || self.looked.waits && has_made;
        if has_news {
            self.write_told();
        }
        Ok(met.into_iter().map(|met| self.in_words(met)).collect())
    }

    /// The first step of mine of which it is not known yet whether it stays.
    fn first_open(&self) -> Option<usize> {
        let steps = &self.history.steps;
        let is_open = |place: &&usize| {
            let step = &steps[**place];
            let is_known = step.number.is_some_and(|n| n <= self.seen());
            !is_known && !self.history.is_settled(step.change.id)
        };
        let first = self.history.first_unseen(self.seen());
        let rebuilt = &self.history.rebuilt;
        let start = rebuilt.partition_point(|place| *place < first);
        rebuilt[start..].iter().find(is_open).copied()
    }

    /// After a project was opened: what came last, when it was closed or crashed, has
    /// perhaps not been looked at. What I have done since then shows that it has, but not
    /// what I had done when the log said it last, at `told_at`. That is enough for what is told,
    /// but not for what is taken back, see [`Self::losers`].
    pub(crate) fn look_again(&mut self, told_at: usize) {
        self.looked.judged = self.looked.told;
        let mine = self.history.steps[told_at..]
            .iter()
            // That can have been while another alternative was open.
            .rposition(|step| self.is_by_me(step) && !step.change.is_of_list());
        let all = &self.alternatives;
        let told = mine.map_or((0, 0), |place| all.behind(told_at + place));
        let open = self.first_open().map(|place| all.before(place));
        self.told_until(told.min(open.unwrap_or(told)));
    }

    /// Up to this place in the whole log, see [`Alternatives::before`].
    ///
    /// [`Alternatives::before`]: crate::alternatives::Alternatives::before
    pub(crate) fn told_until(&mut self, place: (usize, usize)) {
        let looked = &mut self.looked;
        (looked.told, looked.told_elsewhere) = place.max((looked.told, looked.told_elsewhere));
    }

    /// What the log says about [`Looked::going`], after the steps that are there now.
    pub(crate) fn read_going(&mut self, going: &[(ChangeId, ChangeId)]) {
        let place = |id| self.history.place(id);
        let going = going.iter();
        let going = going.filter_map(|(id, reason)| Some((place(*id)?, place(*reason)?)));
        let going: BTreeMap<_, _> = going.collect();
        self.looked.written_going = going.clone();
        (self.looked.going, self.looked.of_one) =
            { going.into_iter() }.partition(|(place, reason)| self.are_of_two(*place, *reason));
        self.looked.searched = self.history.steps.len();
    }

    /// What has come during a recording or another gesture is only looked at when that is
    /// over, and some of it only when the server has got what I did before. If the project is
    /// closed until then, the log has to say so, or what I do now would hide it. So this goes
    /// there with it.
    pub(crate) fn news_to_keep(&self) -> Option<(ChangeId, ChangeId)> {
        match self.looked.waits || self.looked.has_news && self.has_more() {
            true => self.told_so_far(),
            false => None,
        }
    }

    /// The open alternative, and the last change there that has been looked at.
    fn told_so_far(&self) -> Option<(ChangeId, ChangeId)> {
        let last = self.looked.told.checked_sub(1);
        let last = last.and_then(|place| self.history.steps.get(place));
        let last = last.map(|step| step.change.id);
        let told = (self.looked.told, self.looked.told_elsewhere);
        let last = self.alternatives.last_before(told).or(last)?;
        Some((self.alternatives.open, last))
    }

    /// Whether something has come that has not been looked at.
    fn has_more(&self) -> bool {
        let told = self.looked.told.min(self.history.steps.len());
        let elsewhere = self.looked.told_elsewhere;
        self.history.steps[told..].iter().any(|s| s.has_arrived)
            || self.alternatives.has_arrived_since(elsewhere)
    }

    pub(crate) fn write_told(&mut self) {
        let Some((open, last)) = self.told_so_far() else {
            return;
        };
        if let Some(records) = &mut self.records {
            records.push(Logged::Told(open, last));
        }
        if let Some(folder) = self.folder_mut() {
            // If the disk refuses it, something is told twice. That is better than not now.
            folder.told(open, last).ok();
        }
    }

    fn write_going(&mut self, going: BTreeMap<usize, usize>) {
        let id = |place: &usize| self.history.steps[*place].change.id;
        let ids = going.iter().map(|(at, reason)| (id(at), id(reason)));
        let ids: Vec<_> = ids.collect();
        let open = self.alternatives.open;
        if let Some(records) = &mut self.records {
            records.push(Logged::Going(open, ids.clone()));
        }
        if let Some(folder) = self.folder_mut() {
            // It is held until this look is over, so the disk cannot refuse it here.
            folder.going(open, &ids).ok();
        }
        self.looked.written_going = going;
    }

    /// `before` is what the writes of the change replaced, see [`Step::before`].
    fn shape(&self, change: &Change, before: &[Option<Entry>]) -> Shape {
        #[cfg(test)]
        SHAPES.set(SHAPES.get() + 1);
        let born = change.writes.iter().filter(|w| w.field == Field::BIRTH);
        let born: HashSet<_> = born.map(|w| w.object).collect();
        let mut frames = Frames::Same;
        let mut takes = TakeEdits::default();
        let (mut made, mut deleted, mut edges) = (HashSet::new(), HashSet::new(), Vec::new());
        let (mut moved, mut has_music, mut has_notes) = (HashSet::new(), false, false);
        for (i, write) in change.writes.iter().enumerate() {
            let (id, is_gone) = (write.object, write.deletes());
            let is_there = matches!(write.field, Field::BIRTH | Field::DELETED) && !is_gone;
            let is_old = !born.contains(&id);
            let birth = self.birth(id);
            has_music |= !matches!(birth, Some(Birth::SongSection { .. }));
            match (birth, write.field) {
                (Some(Birth::SongSection { .. }), field) => {
                    let new = match field {
                        Field::BIRTH => Frames::Appended,
                        Field::LEFT | Field::RIGHT if is_old => Frames::Resized,
                        Field::DELETED if is_old && is_gone => Frames::Removed,
                        Field::DELETED | Field::ORDER if is_old => Frames::Rebuilt,
                        _ => continue,
                    };
                    let is_one = frames == Frames::Same || frames == new;
                    frames = if is_one { new } else { Frames::Rebuilt };
                }
                (Some(Birth::Clip), _) if is_there => drop(made.insert(id)),
                (Some(Birth::Clip), _) if is_gone => drop(deleted.insert(id)),
                (Some(Birth::Clip), Field::LEFT | Field::RIGHT | Field::TAKE) if is_old => {
                    let old = before.get(i).and_then(Option::as_ref);
                    if write.field == Field::TAKE {
                        if write.value == Value::Unset {
                            let choice = old.and_then(|e| match e.value {
                                Value::Object(id) => Some(id),
                                _ => None,
                            });
                            takes.flattened.push((id, choice));
                        } else {
                            takes.chosen.push(id);
                        }
                    }
                    edges.push((write, old));
                }
                (Some(Birth::Comp { .. }), Field::BIRTH) => takes.made.push(id),
                (Some(Birth::CompPart { comp, .. }), _) => takes.painted.push(comp.0),
                (Some(Birth::Clip), Field::PLACEMENT) if is_old => drop(moved.insert(id)),
                (Some(Birth::Midi { .. }), _) => has_notes |= is_there,
                _ => {}
            }
        }
        if frames == Frames::Appended && has_music {
            // It may be a copy with its music.
            frames = Frames::Rebuilt;
        }
        edges.retain(|(write, _)| !deleted.contains(&write.object));
        // If nothing is deleted, somebody has only drawn out an edge.
        let (mut carriers, mut trimmed) = (Vec::new(), Vec::new());
        for (write, before) in edges {
            match !deleted.is_empty() && shows_more(write, before) {
                true => carriers.push(write.clone()),
                false => trimmed.push(write.object),
            }
        }

        let mut heirs = HashMap::<_, HashSet<_>>::new();
        let carrying = carriers.iter().map(|write| write.object);
        for region in &deleted {
            let new = made.iter().copied().chain(carrying.clone());
            heirs.insert(*region, new.collect());
        }
        // Regions that have come back have their own music. And another author can have made
        // the same region and gone on with it.
        let is_known = |region: &ObjectId| !born.contains(region) || region.is_of_same_edit();
        for region in carrying.chain(made.iter().copied().filter(is_known)) {
            heirs.entry(region).or_default().insert(region);
        }
        let source = |region: ObjectId| self.document.record(region)?.object(Field::SOURCE);
        for region in &trimmed {
            // If both have made the region, it can have the other one's source.
            let is_known = |part| trimmed.iter().any(|other| source(*other) == source(part));
            let parts = made.iter().filter(|part| {
                source(**part) == source(*region) || region.is_of_same_edit() && !is_known(**part)
            });
            heirs.entry(*region).or_default().extend(parts);
        }
        // What a removed section has taken away would still be in somebody else's half. But
        // after an undo the region from which it was cut has that again.
        if frames != Frames::Same {
            for (region, heirs) in &mut heirs {
                if carriers.is_empty() || !deleted.contains(region) {
                    heirs.insert(*region);
                }
            }
        }
        heirs.retain(|_, heirs| !heirs.is_empty());
        if frames == Frames::Same {
            moved.clear();
        }
        Shape {
            mix: Mix::of(self, change),
            takes,
            frames,
            moved,
            heirs,
            carriers,
            melts: has_notes && !made.is_empty() && !deleted.is_empty(),
        }
    }

    /// Old regions into which this change has put the music of those that it deleted.
    pub(crate) fn joined_into(
        &self,
        change: &Change,
        before: &[Option<Entry>],
    ) -> HashSet<ObjectId> {
        let carriers = self.shape(change, before).carriers;
        carriers.iter().map(|write| write.object).collect()
    }

    /// The same on every computer.
    fn shape_of(&self, step: &Step) -> Arc<Shape> {
        let id = step.change.id;
        if let Some(shape) = self.looked.shapes.borrow().get(&id) {
            return shape.clone();
        }
        let shape = Arc::new(self.find_shape(step));
        self.looked.shapes.borrow_mut().insert(id, shape.clone());
        shape
    }

    fn find_shape(&self, step: &Step) -> Shape {
        let change = &step.change;
        let is_flat = |w: &Write| w.field == Field::TAKE && w.value == Value::Unset;
        let is_edge = |w: &Write| matches!(w.field, Field::LEFT | Field::RIGHT) || is_flat(w);
        let is_fixed = |w: &Write| w.deletes() || is_flat(w);
        let has_before = self.is_by_me(step) || !change.writes.iter().any(is_fixed);
        if has_before || !change.writes.iter().any(is_edge) {
            return self.shape(change, &step.before);
        }
        // What its author has replaced may be something else than what it replaced here.
        let past = self.past();
        let knew = |at| self.knew(change, at);
        let before = change.writes.iter().map(|w| {
            let edge = Some(w).filter(|w| is_edge(w))?;
            past.value(edge.object, edge.field, knew).cloned()
        });
        self.shape(change, &before.collect::<Vec<_>>())
    }

    /// Whether the author of a change knew the step that is here at `at`.
    fn knew(&self, change: &Change, at: usize) -> bool {
        let place = self.history.place(change.id).unwrap_or_default();
        change.is_made_after(place, at, &self.history.steps[at])
    }

    fn past(&self) -> Ref<'_, Past> {
        let count = self.history.steps.len();
        // Somebody further up may be reading it.
        if self.looked.past.borrow().count < count {
            let mut past = self.looked.past.borrow_mut();
            let steps = self.history.steps.iter().enumerate().skip(past.count);
            for (place, step) in steps {
                past.add(place, &step.change);
            }
            past.count = count;
        }
        self.looked.past.borrow()
    }

    fn is_clip(&self, object: ObjectId) -> bool {
        self.birth(object) == Some(&Birth::Clip)
    }

    pub(crate) fn is_deleted(&self, object: ObjectId) -> bool {
        self.document.record(object).is_some_and(Record::is_deleted)
    }

    /// Whether a change of mine may not fit together with one of somebody else, so that
    /// this Moss has to look after it.
    pub(crate) fn rebuilds(&self, change: &Change, before: &[Option<Entry>]) -> bool {
        if !matches!(
            change.kind,
            ChangeKind::Edit | ChangeKind::Undo(_) | ChangeKind::Redo(_) | ChangeKind::GoBack(_)
        ) {
            return false;
        }
        let shape = self.shape(change, before);
        shape.frames != Frames::Same
            || !shape.heirs.is_empty()
            || !shape.mix.routes.is_empty()
            || shape.takes.changed()
    }

    /// Whether `step`, which has a number and this `shape`, has to go because of `other`,
    /// which its author had not seen.
    fn loses(&self, step: &Step, shape: &Shape, other: &Step) -> bool {
        if let Some(gone) = other.change.takes_back() {
            return self.history.step(gone).is_some_and(|gone| {
                let was_seen = gone.number.is_some_and(|n| n <= step.change.seen);
                was_seen && shape.stands_on(&self.shape_of(gone))
            });
        }
        let theirs = self.shape_of(other);
        if !theirs.fits(shape) || shape.mix.feeds_back(&theirs.mix, &self.project) {
            return other.number.is_some_and(|n| Some(n) < step.number);
        }
        // Any other edit stays, whatever the order. So regions that were joined come apart
        // again if the other has deleted or shortened the one that they went into, or they
        // would be gone with it. The same if there is a new recording in one of them.
        let breaks = |write: &Write| {
            shape.carriers.iter().any(|carrier| {
                let is_newer = other.change.id > step.change.id;
                let is_other = write.field == carrier.field && write.value != carrier.value;
                carrier.object == write.object
                    && (is_other && is_newer || write.deletes() && self.is_deleted(write.object))
            })
        };
        let is_recorded = || {
            let gone = self.gone_with(&step.change, &OnceCell::new());
            other.change.is_recording() && !self.hits(&other.change, &gone).is_empty()
        };
        let is_broken = !shape.carriers.is_empty() && other.change.writes.iter().any(breaks);
        is_broken || shape.melts && is_recorded()
    }

    // ---- taking back -------------------------------------------------------

    /// Changes of mine that have to go, each with the one that stays, the newest first.
    fn losers(&self) -> Vec<(ChangeId, ChangeId)> {
        let history = &self.history;
        let steps = &history.steps;
        // What the authors of these steps had seen at least.
        let seen = |steps: &[Step]| {
            let others = steps.iter().filter(|s| s.has_arrived);
            others
                .map(|s| s.change.seen_before(self))
                .min()
                .unwrap_or(u64::MAX)
        };
        // Not from `told` on: a crash can have come between two of my take-backs.
        let news = seen(&steps[self.looked.judged.min(steps.len())..]);
        let (mut least, mut end) = (u64::MAX, steps.len());
        let mut losers = Vec::new();
        for &place in history.rebuilt.iter().rev() {
            least = least.min(seen(&steps[place + 1..end]));
            end = place;
            let step = &steps[place];
            let Some(number) = step.number.filter(|n| *n <= self.seen()) else {
                continue;
            };
            if number <= news && place < self.looked.judged {
                break;
            }
            if number <= least || history.is_settled(step.change.id) {
                continue;
            }
            let has_crossed = |other: &&Step| other.has_arrived && other.change.seen < number;
            let mut later = steps[place + 1..].iter().filter(has_crossed).peekable();
            if later.peek().is_none() {
                continue;
            }
            let shape = self.shape_of(step);
            if let Some(other) = later.find(|other| self.loses(step, &shape, other)) {
                losers.push((place, other.change.id));
            }
        }
        let Some(&(oldest, _)) = losers.last() else {
            return Vec::new();
        };
        // What I have rearranged since then was made from it, and goes, too.
        let mut gone: Vec<(ChangeId, ChangeId, Arc<Shape>)> = Vec::new();
        let first = history.rebuilt.partition_point(|place| *place < oldest);
        for &place in &history.rebuilt[first..] {
            let change = &steps[place].change;
            let shape = self.shape_of(&steps[place]);
            if history.is_settled(change.id) {
                continue;
            }
            let of = losers.iter().find(|(loser, _)| *loser == place);
            let built = || gone.iter().find(|(.., older)| shape.stands_on(older));
            let winner = of.map(|(_, winner)| *winner);
            if let Some(winner) = winner.or_else(|| built().map(|(_, winner, _)| *winner)) {
                gone.push((change.id, winner, shape));
            }
        }
        let sections = gone
            .iter()
            .filter(|(.., shape)| shape.frames != Frames::Same);
        let along = sections.filter_map(|(id, winner, _)| {
            let along = self.moved_along_with(&history.step(*id)?.change);
            Some(
                along
                    .into_iter()
                    .map(|place| (steps[place].change.id, *winner)),
            )
        });
        let along: Vec<_> = along.flatten().collect();
        for (id, winner) in along {
            if !history.is_settled(id) && !gone.iter().any(|(other, ..)| *other == id) {
                let shape = history.step(id).map(|step| self.shape_of(step));
                gone.extend(shape.map(|shape| (id, winner, shape)));
            }
        }
        gone.sort_by_key(|(id, ..)| history.place(*id));
        let gone = gone.into_iter().rev();
        gone.map(|(id, winner, _)| (id, winner)).collect()
    }

    /// Returns cuts that can be made again, each with the change that made it, and the one
    /// that stays.
    fn take_back_losers(
        &mut self,
        met: &mut Vec<Met>,
    ) -> Result<Vec<(ChangeId, ChangeId, Vec<Cut>)>, EditError> {
        let losers = self.losers();
        let Some(oldest) = losers.last().and_then(|(id, _)| self.history.place(*id)) else {
            return Ok(Vec::new());
        };
        let later = self.work_since(oldest);
        // Try the newest first. Work on it can protect its ancestors,
        // but should not keep an unrelated loser in the song.
        let (mut gone, mut going, mut staying) = (Vec::new(), Vec::new(), Vec::new());
        for (id, winner) in losers {
            if self.id_behind(id).is_some() && !self.has_been_built_on(id, &gone, &later) {
                gone.extend(self.history.place(id));
                going.push((id, winner, self.cuts_of(id)));
            } else {
                staying.push((id, winner));
            }
        }
        // The values behind the oldest are a part of what the newer ones put back.
        going.reverse();
        self.take_back(&going.iter().map(|(id, ..)| *id).collect::<Vec<_>>())?;
        for (id, winner) in staying.into_iter().rev() {
            let label = format!("Keep {}", self.label_of(id));
            let kind = ChangeKind::Kept(vec![id, winner]);
            self.edit(kind, &label, |_| Ok(()))?;
            let what = "because of what has been done on top of yours since";
            self.meet(met, id, winner, Outcome::Both, what.to_owned());
        }
        for (id, winner, _) in going.iter().filter(|(.., cuts)| cuts.is_empty()) {
            let why = self.mix_reason(*id, *winner);
            self.meet(met, *id, *winner, Outcome::TakenBack, why);
        }
        going.retain(|(.., cuts)| !cuts.is_empty());
        Ok(going)
    }

    /// If several have joined the same regions, the new one shows the notes of one of them, but
    /// a part that I have cut off can show mine. Now my computer has taken back the cut, in the
    /// steps from `start` on. Notes that I have written there since can be gone with the part.
    fn tell_of_notes_gone_with_parts(&self, start: usize, met: &mut Vec<Met>) {
        let (before, now) = self.history.steps.split_at(start);
        let mut lost = BTreeMap::new();
        for id in now.iter().filter_map(|step| step.change.takes_back()) {
            let (Some(place), Some(cut)) = (self.history.place(id), self.history.step(id)) else {
                continue;
            };
            for write in &cut.change.writes {
                let Value::Object(source) = write.value else {
                    continue;
                };
                let Some(by) = self.shown_instead_of(source) else {
                    continue;
                };
                let is_in = |w: &Write| self.holder(w.object) == Some(source);
                let edits = before.iter().skip(place).filter(|step| {
                    let is_edit = self.is_by_me(step) && !step.change.is_recording();
                    is_edit && step.change.writes.iter().any(is_in)
                });
                let edits = edits.map(|step| step.change.id);
                let is_silent =
                    |id: &ChangeId| self.silent_in(*id).is_some_and(|it| !it.is_empty());
                lost.extend(edits.filter(is_silent).map(|edit| (edit, by)));
            }
        }
        for (edit, by) in lost {
            self.meet(met, edit, by, Outcome::Lost, COPIED.to_owned());
        }
    }

    /// The join of somebody else that shows its own source in the region for which this one
    /// was made.
    fn shown_instead_of(&self, source: ObjectId) -> Option<ChangeId> {
        let made = self.document.record(source)?.created();
        let join = &self.history.step(made)?.change;
        let mut regions = join.made_like_others();
        regions.find_map(|region| {
            let is_for = source_in(join, region) == Some(SourceId(source));
            let shown = self.document.entry(region, Field::SOURCE)?;
            (is_for && shown.value != Value::Object(source)).then_some(shown.origin)
        })
    }

    /// What has been done since this step, and is in the song.
    fn work_since(&self, start: usize) -> Work {
        let mut work = Work::default();
        let steps = self.history.steps.iter().enumerate().skip(start + 1);
        for (place, step) in steps.filter(|(_, step)| self.is_in_force(&step.change)) {
            work.places.push(place);
            let mut objects = BTreeSet::new();
            for write in &step.change.writes {
                let places = work.writes.entry((write.object, write.field));
                places.or_default().push(place);
                objects.insert(write.object);
            }
            let objects = objects.iter().flat_map(|object| self.part_of(*object));
            for object in objects.collect::<BTreeSet<_>>() {
                work.objects.entry(object).or_default().push(place);
            }
        }
        work
    }

    /// Whether a later step of somebody who knew this change would be lost or end up in
    /// another place without it. The steps that are `gone` do not count.
    fn has_been_built_on(&mut self, id: ChangeId, gone: &[usize], work: &Work) -> bool {
        let history = &self.history;
        let Some((start, step)) = history.place(id).zip(history.step(id)) else {
            return false;
        };
        if step.change.is_recording() {
            return true;
        }
        let gone_here: HashSet<_> = gone.iter().copied().collect();
        let is_later = |place: &usize| *place > start && !gone_here.contains(place);
        let is_mine = |place: &usize| is_later(place) && self.is_by_me(&history.steps[*place]);
        let shape = self.shape_of(step);
        let has_seen = |later: &Step| step.number.is_some_and(|n| n <= later.change.seen);
        // What I have recorded can be in a region that is only there because of this.
        let is_played = |object: &ObjectId| {
            let mut mine = work.objects.get(object).into_iter().flatten();
            mine.any(|place| is_mine(place) && history.steps[*place].change.is_recording())
        };
        let has_played = || {
            let is_there = |w: &&Write| matches!(w.field, Field::BIRTH | Field::DELETED);
            let mut regions = { step.change.writes.iter().filter(is_there) }
                .map(|w| w.object)
                .filter(|object| self.is_clip(*object));
            regions.any(|region| self.contents(region).iter().any(is_played))
        };
        let mut later = work.places.iter().filter(|place| is_later(place));
        if later.clone().any(|place| {
            let later = &history.steps[*place];
            !self.is_by_me(later) && has_seen(later)
        }) || has_played()
            || shape.frames != Frames::Same && later.any(is_mine)
        {
            return self.without(gone, |it| it.is_built_on(id, gone));
        }
        // Nobody else can have used it. What I have done since then is quickly compared.
        let has_mine = |places: Option<&Vec<usize>>| places.into_iter().flatten().any(is_mine);
        let mut writes = step.change.writes.iter();
        let mut rebuilt = history.rebuilt.iter().filter(|place| is_mine(place));
        writes.any(|w| has_mine(work.writes.get(&(w.object, w.field))))
            || (step.born().iter()).any(|object| has_mine(work.objects.get(object)))
            || rebuilt.any(|place| {
                let later = &history.steps[*place];
                self.is_in_force(&later.change) && self.shape_of(later).stands_on(&shape)
            })
    }

    /// The same, but looks at everything. `self` is as it is without those that are gone.
    fn is_built_on(&self, id: ChangeId, gone: &[usize]) -> bool {
        let history = &self.history;
        let Some(step) = history.step(id) else {
            return false;
        };
        let writes = &step.change.writes;
        let written: HashSet<_> = writes.iter().map(|w| (w.object, w.field)).collect();
        let born = step.born();
        // The notes of a region that only this change shows would be gone with it.
        let (mut hidden, mut kept) = (HashSet::new(), HashSet::new());
        for clip in self.project.clips() {
            let is_back = written.contains(&(clip.id.0, Field::DELETED));
            match born.contains(&clip.id.0) || is_back {
                true => hidden.extend(self.contents(clip.id.0)),
                false => kept.extend(self.contents(clip.id.0)),
            }
        }
        hidden.retain(|object| !kept.contains(object));
        let now = self.project.song_sections();
        let is_gone = |place: usize, step: &Step| {
            gone.contains(&place)
                || self.looked.going.contains_key(&place)
                || step.change.id == id
                || step.change.id.is_behind(id)
        };
        let steps = history.steps.iter().enumerate();
        let others = steps.filter(|(place, step)| !is_gone(*place, step));
        let shape = self.shape_of(step);
        let without = match shape.frames {
            Frames::Same => now.to_vec(),
            _ => self.sections_of(others.clone().map(|(_, step)| &step.change)),
        };
        let is_built = |later: &Step| {
            let change = &later.change;
            let knew = self.is_by_me(later) || step.number.is_some_and(|n| n <= change.seen);
            // My other edits in there are made again if they can be, see `gone_with_undo`.
            let stays = !self.is_by_me(later) || change.is_recording();
            let touches = |w: &Write| {
                let is_lost = |id| born.contains(&id) || stays && hidden.contains(&id);
                written.contains(&(w.object, w.field)) || self.part_of(w.object).any(is_lost)
            };
            let moves = |(.., span): &(_, _, _)| first_difference(now, &without, span, 0).is_some();
            knew && self.is_in_force(change)
                && (change.writes.iter().any(touches)
                    || self.placed(change).iter().any(moves)
                    || self.shape_of(later).stands_on(&shape))
        };
        let start = history.place(id);
        let mut later = others.filter(|(place, _)| Some(*place) > start);
        later.any(|(_, step)| is_built(step))
    }

    /// Takes back changes of mine, the oldest first: what replaces it is a part of what
    /// replaces the newer ones.
    fn take_back(&mut self, ids: &[ChangeId]) -> Result<(), EditError> {
        if ids.is_empty() {
            // Or every look at what has come would go through the whole history.
            return Ok(());
        }
        #[cfg(test)]
        HISTORY_WALKS.set(HISTORY_WALKS.get() + 1);
        // What I have renewed of them goes, too. See `renew_written_over`.
        let renewed = self.history.steps.iter().filter(|step| {
            let mut origins = step.change.writes.iter().filter_map(|write| write.origin);
            step.change.kind == ChangeKind::Automatic
                && self.is_by_me(step)
                && origins.any(|origin| ids.contains(&origin))
                && !self.history.taken_back.contains_key(&step.change.id)
        });
        let renewed = renewed.map(|step| step.change.id);
        let ids: BTreeSet<_> = ids.iter().copied().chain(renewed).collect();
        let mut written = self.written_by(&ids);
        let mut changes = Vec::new();
        for id in &ids {
            let history = &self.history;
            let is_again = history.taken_back.contains_key(id);
            let (Some(step), Some(behind)) = (history.step(*id), self.id_behind(*id)) else {
                continue;
            };
            let writes = written.without(&step.change);
            if is_again && writes.is_empty() {
                continue;
            }
            // As the history shows it, also in an older Moss: what was undone is done again.
            let kind = match &step.change.kind {
                ChangeKind::Undo(_) => ChangeKind::Redo(*id),
                ChangeKind::Redo(undo) => {
                    let mut ids = history.undone_by(*undo).to_vec();
                    ids.push(*id);
                    ChangeKind::Undo(ids)
                }
                _ => ChangeKind::Undo(vec![*id]),
            };
            let label = format!("Take Back {}", step.change.label);
            let mut change = Change::new(behind, step.change.author.clone(), kind, &label);
            change.writes = writes;
            change.finish(self.knows_until(), &self.document);
            written.add(&change);
            changes.push(change);
        }
        self.insert(changes)
    }

    /// The next id for what takes this one back here. Each is given once, whatever is open, or
    /// the server would drop the second change. None if there are no more.
    fn id_behind(&self, id: ChangeId) -> Option<ChangeId> {
        let nth = match self.history.taken_back.contains_key(&id) {
            // Up to 0.2.11, Moss takes the first one in Main without looking whether it is free.
            false if self.alternatives.open == ChangeId::MAIN => 0,
            _ => {
                let all = self.alternatives.with(&self.history.steps);
                let there = all.filter_map(|it| it.change.id.nth_behind(id));
                match self.alternatives.is_empty() {
                    // As up to 0.2.11. Two can have the same number, see [`ChangeId::behind`].
                    true => there.count() as u64,
                    // An older one than the last would not count. The first one is left to Main.
                    false => there.max().unwrap_or(0) + 1,
                }
            }
        };
        id.behind(nth, self.session())
    }

    /// Everything that was ever written to the values that these changes have written.
    fn written_by(&self, ids: &BTreeSet<ChangeId>) -> Written {
        let mut written = Written::default();
        for step in ids.iter().filter_map(|id| self.history.step(*id)) {
            for write in &step.change.writes {
                written
                    .values
                    .entry((write.object, write.field))
                    .or_default();
                if write.field == Field::BIRTH {
                    let deleted = (write.object, Field::DELETED);
                    written.values.entry(deleted).or_default();
                }
            }
        }
        if !ids.is_empty() {
            (self.history.steps.iter()).for_each(|step| written.add(&step.change));
        }
        written
    }

    /// Something older than a change that I have taken back can still come, such as what
    /// takes back another one. Then there are other values to put in its place.
    fn renew_take_backs(&mut self) -> Result<(), EditError> {
        let history = &self.history;
        let news = history.steps.iter().enumerate().skip(self.looked.renewed);
        let oldest = news.clone().map(|(_, step)| step.change.id).min();
        let is_like_others = |step: &Step| step.change.made_like_others().next().is_some();
        let made = news.rev().find(|(_, step)| is_like_others(step));
        let made = made.map(|(place, _)| place);
        let stale = history.taken_back.iter().filter(|(id, place)| {
            let is_late = oldest.is_some_and(|oldest| oldest < **id);
            (is_late || made > Some(**place))
                && history.step(**id).is_some_and(|step| self.is_by_me(step))
        });
        let mut stale: Vec<_> = stale.map(|(id, _)| *id).collect();
        stale.sort_unstable();
        self.take_back(&stale)?;
        self.looked.renewed = self.history.steps.len();
        Ok(())
    }

    /// If an undo of mine was taken back, the regions that it had brought back are gone, with
    /// what I have done in them since. If they are joined again, this can go along, see
    /// [`Self::make_again`].
    fn gone_with_undo(&self, met: &mut Vec<Met>) -> Vec<Copied> {
        let taken_back = met.iter().filter(|met| met.outcome == Outcome::TakenBack);
        let taken_back = taken_back.flat_map(|met| met.changes.iter().map(|id| (*id, met.theirs)));
        let taken_back: Vec<_> = taken_back.collect();
        let (history, shown, mut all) = (&self.history, OnceCell::new(), Vec::new());
        for (id, theirs) in taken_back {
            let back = history.taken_back.get(&id).map(|at| &history.steps[*at]);
            let (Some(back), Some(place)) = (back, history.place(id)) else {
                continue;
            };
            let later = history.steps[place + 1..].iter();
            let later = later.filter(|step| self.is_by_me(step) && self.is_in_force(&step.change));
            let later: Vec<_> = later.collect();
            if later.is_empty() {
                continue;
            }
            let gone = self.gone_with(&back.change, &shown);
            let mut copied = self.copied_by(&back.change, &self.shape_of(back), &later);
            for step in later {
                if self.hits(&step.change, &gone).is_empty() {
                    continue;
                }
                match (copied.iter_mut()).find(|it| it.has_edits_of(self, &step.change)) {
                    Some(copied) => copied.add(self, step.change.id),
                    None => {
                        self.meet(
                            met,
                            step.change.id,
                            theirs,
                            Outcome::TakenBack,
                            String::new(),
                        );
                    }
                }
            }
            for mut copied in copied {
                copied.by = theirs;
                all.push(copied);
            }
        }
        all
    }

    /// Who has joined regions after an undo of mine, and before it was taken back, has copied
    /// them without the notes that are there again. That can be one of the steps that have
    /// come, up to `count`, or be known when I take the undo back.
    fn copied_without(&self, count: usize, met: &[Met]) -> Vec<Copied> {
        let steps = &self.history.steps;
        let is_back = |w: &Write| {
            let birth = self.birth(w.object);
            let is_note = matches!(birth, Some(Birth::Note { .. } | Birth::Control { .. }));
            is_note && w.field == Field::DELETED && !w.deletes()
        };
        let mut all = Vec::new();
        for (undo, &at) in &self.history.taken_back {
            let (back, Some(place)) = (&steps[at], self.history.place(*undo)) else {
                continue;
            };
            if !self.is_by_me(back) || !back.change.writes.iter().any(is_back) {
                continue;
            }
            let news = match met.iter().any(|met| met.changes.contains(undo)) {
                true => place + 1..steps.len(),
                false => self.looked.told.min(count)..count,
            };
            for place_of_join in news {
                let join = &steps[place_of_join];
                let knows = |at: usize| join.change.is_made_after(place_of_join, at, &steps[at]);
                if !self.is_in_force(&join.change) || !knows(place) || knows(at) {
                    continue;
                }
                let copied = self.copied_by(&join.change, &self.shape_of(join), &[]);
                let copied = copied.into_iter();
                let copied = copied.filter(|copied| copied.has_edits_of(self, &back.change));
                all.extend(copied.map(|mut copied| {
                    copied.add(self, back.change.id);
                    copied
                }));
            }
        }
        all
    }

    // ---- telling -------------------------------------------------------------

    /// Looks at the steps that have come before those that are `open`, and at those that were
    /// expected to go. Behind the `open` ones are the steps that my computer has just made.
    /// `copied` are the first edits that have to be made again.
    fn look_at_news(
        &mut self,
        staying: Vec<usize>,
        open: Range<usize>,
        copied: Vec<Copied>,
        met: &mut Vec<Met>,
    ) -> Result<(), EditError> {
        let Range {
            start: count,
            end: last,
        } = open;
        let steps = &self.history.steps;
        let end = steps.len();
        // A gain, rename or mixer change cannot move or hide anything.
        // Older clients do not mark their arrangement edits.
        let news = (self.looked.told.min(count)..count).filter(|place| {
            let step = &steps[*place];
            let change = &step.change;
            step.has_arrived
                && (change.is_looked_after()
                    || matches!(change.kind, ChangeKind::Kept(_))
                    || change.writes.iter().any(|w| {
                        matches!(
                            w.field,
                            Field::DELETED | Field::LEFT | Field::RIGHT | Field::TAKE
                        ) || self.gives_other(change, w, &[Field::SOURCE, Field::PLACEMENT])
                            || matches!(self.birth(w.object), Some(Birth::SongSection { .. }))
                    }))
        });
        let Looked { going, of_one, .. } = &self.looked;
        let news = news.filter(|at| !going.contains_key(at) && !of_one.contains_key(at));
        let mut news: Vec<_> = news.chain(staying).collect();
        let revealed: Vec<_> = news
            .iter()
            .flat_map(|&at| self.revealed_joins(at))
            .collect();
        news.extend(revealed);
        news.sort_unstable();
        news.dedup();
        let again = self.placed_again();
        let seen = { news.iter().chain(&again) }
            .map(|place| steps[*place].change.seen_before(self))
            .min();
        let Some(seen) = seen else {
            self.make_again(copied, met);
            return Ok(());
        };
        // The server numbers mine in the order in which I have made them.
        let is_made_here = |place: &usize| self.is_by_me(&steps[*place]);
        // Those after `count` know these news. But what they stand in can just have gone, or
        // they were recorded meanwhile. The news are not looked at again then.
        let mine = (self.history.first_unseen(seen)..last)
            .rev()
            .filter(is_made_here);
        let mine = mine.take_while(|place| steps[*place].number.is_none_or(|n| n > seen));
        let mine = mine.filter(|place| self.is_in_force(&steps[*place].change));
        let mine: Vec<_> = mine.collect();
        // What I have put back is no edit of its own, but somebody can have cut it meanwhile.
        let renewed = (self.history.first_unseen(seen)..end).filter(|place| {
            let change = &steps[*place].change;
            let is_gone = || self.history.taken_back.contains_key(&change.id);
            change.is_renewal() && is_made_here(place) && !is_gone()
        });
        let renewed: Vec<_> = renewed.collect();
        let unknown = news.iter().map(|place| self.unknown_to_repeated(*place));
        let unknown: Vec<_> = unknown.collect();
        // On first sync there can be thousands of changes and nothing
        // here for them to have crossed. Keep decisions still need telling.
        if mine.is_empty()
            && renewed.is_empty()
            && unknown.iter().all(Vec::is_empty)
            && !news
                .iter()
                .any(|&place| matches!(steps[place].change.kind, ChangeKind::Kept(_)))
        {
            self.make_again(copied, met);
            return Ok(());
        }
        let mut found = Found {
            copied,
            ..Found::default()
        };
        self.without(&[], |editor| {
            for (place, unknown) in news.iter().zip(unknown) {
                editor.look_at(*place, &mine, &news, &mut found);
                let by = editor.history.steps[*place].change.id;
                let recorded = unknown.into_iter().map(|recording| (recording, by));
                found.recorded.extend(recorded);
            }
            let again = again.iter().filter(|place| !news.contains(place));
            for place in again {
                let blind = editor.blind_to(*place, &mine, |_| false);
                found.crossed.extend(editor.crossed_by(*place, &blind));
            }
            found
                .crossed
                .sort_by_key(|crossed| editor.history.place(crossed.by));
            for crossed in &mut found.crossed {
                let by = editor.history.place(crossed.by);
                let blind = by.map(|by| editor.blind_to(by, &renewed, |_| true));
                let blind = blind.into_iter().flatten();
                crossed.mine.extend(blind.map(|step| step.change.id));
            }
            // I can have gone on with a region of theirs before this.
            let first = news.first().copied().unwrap_or(count);
            let later = mine.iter().filter(|place| **place > first);
            let later = later.map(|place| &editor.history.steps[*place]);
            for step in later.filter(|step| step.change.writes.iter().any(Write::deletes)) {
                let shape = editor.shape_of(step);
                found
                    .copied
                    .extend(editor.copied_by(&step.change, &shape, &[]));
            }
            let mut all = std::mem::take(&mut found.copied);
            all.sort_by_key(|copied| editor.history.place(copied.by));
            for copied in all {
                match found.copied.iter_mut().find(|it| it.is_of_same(&copied)) {
                    Some(same) => same.extend(editor, copied),
                    None => found.copied.push(copied),
                }
            }
        });
        let Found {
            met: mut other,
            mut around,
            copied,
            crossed,
            mut rescued,
            recorded,
            ..
        } = found;
        // Who has been told that both stay will look at the song anyway.
        let both = met.iter().filter(|met| met.outcome == Outcome::Both);
        let both: HashSet<_> = { both }
            .flat_map(|met| met.changes.iter().map(|id| (*id, met.theirs)))
            .collect();
        other.retain(|lost| {
            let mut pairs = lost.changes.iter().map(|id| (*id, lost.theirs));
            lost.outcome != Outcome::Lost || !pairs.all(|pair| both.contains(&pair))
        });
        met.extend(other);
        self.make_again(copied, met);
        self.do_to_parts(&crossed)?;
        around.retain(|mine, _| {
            let both = met.iter().filter(|met| met.outcome == Outcome::Both);
            let is_told = both.flat_map(|met| &met.changes).any(|id| id == mine);
            // The others are about to put it where it belongs.
            let place = self.history.place(*mine);
            !is_told && place.is_none_or(|place| self.written_over_by(place).is_empty())
        });
        if !around.is_empty() {
            self.as_settled(|editor| {
                let then = editor.sections_at(around.keys().copied());
                for (mine, theirs) in around {
                    if let Some(what) = editor.moved(mine, &then) {
                        editor.meet(met, mine, theirs, Outcome::Moved, what);
                    }
                }
            });
        }
        // The region can still come back by itself, if what has hidden it has to go.
        let silent: Vec<_> = match recorded.is_empty() {
            true => Vec::new(),
            false => self.as_settled(|editor| {
                let all = recorded.keys().map(|id| (*id, editor.silent_in(*id)));
                all.collect()
            }),
        };
        let mut lost = HashSet::new();
        let hidden = self.hidden_on_purpose(&silent, end);
        for (id, mut silent) in silent {
            if let Some(silent) = &mut silent {
                silent.retain(|it| !hidden.contains(it));
            }
            rescued
                .retain(|it| it.recording != id || silent.as_ref().is_none_or(|it| !it.is_empty()));
            lost.extend(silent.into_iter().flatten());
        }
        // Several may have gone that show it. One of them is enough.
        let mut are_back = BTreeSet::new();
        for it in rescued {
            let id = it.recording;
            if are_back.contains(&id) && self.is_heard(id) {
                continue;
            }
            // If a region was only there because of something that was taken back, all else in
            // it is where it was before. It would play twice. So the recording gets a region of
            // its own.
            let has_notes = self.history.step(id).is_some_and(|step| {
                let is_played = |w: &Write| {
                    matches!(
                        w.value,
                        Value::Birth(Birth::Note { .. } | Birth::Take { .. })
                    )
                };
                step.change.writes.iter().any(is_played)
            });
            let mut objects = it.objects;
            objects.retain(|id| !has_notes || !self.is_clip(*id) || self.is_made(*id));
            self.edit(ChangeKind::Automatic, KEEP_RECORDING, |editor| {
                for object in objects {
                    editor.put(object, Field::DELETED, false);
                }
                Ok(())
            })?;
            if are_back.insert(id) {
                self.meet(met, id, it.by, Outcome::Recovered, it.what);
            }
        }
        if !are_back.is_empty() {
            let silent = are_back.iter().filter_map(|id| self.silent_in(*id));
            lost.extend(silent.flatten());
            let heard: HashSet<_> = self.as_settled(|editor| {
                let heard = recorded.keys().flat_map(|id| editor.heard_in(*id));
                heard.collect()
            });
            lost.retain(|it| !heard.contains(it));
        }
        let takes: Vec<_> = recorded.keys().copied().collect();
        let takes = self.edit(ChangeKind::Automatic, KEEP_RECORDING, |editor| {
            Ok(editor.show_recordings(&takes, &lost))
        })?;
        for (id, region) in takes {
            if !are_back.contains(&id) {
                let what = self.describe(region.0);
                self.meet(met, id, recorded[&id], Outcome::Recovered, what);
            }
        }
        Ok(())
    }

    /// Whether all of a recording is heard, now or as soon as everybody has taken back what
    /// has to go.
    fn is_heard(&mut self, recording: ChangeId) -> bool {
        let is_heard = |editor: &Self| editor.silent_in(recording).is_some_and(|it| it.is_empty());
        is_heard(self) || self.as_settled(is_heard)
    }

    /// Whether something was made by a step that is not taken back.
    fn is_made(&self, object: ObjectId) -> bool {
        let mut steps = self.history.steps.iter().enumerate();
        steps.any(|(place, step)| {
            let is_birth = |w: &Write| (w.object, w.field) == (object, Field::BIRTH);
            step.change.writes.iter().any(is_birth) && self.stays(place, step)
        })
    }

    /// What a step only repeats, see [`Change::repeats`], although whoever has done it first had
    /// not received this recording of mine.
    fn blind_values(&self, repeats: &FirstEdits, recording: &Step) -> Vec<(ObjectId, Field)> {
        let is_blind = |id| {
            let first = self.history.step(id);
            first.is_some_and(|first| recording.number > Some(first.change.seen))
        };
        let blind = repeats.iter().filter(|(_, id)| is_blind(**id));
        let blind: Vec<_> = blind.map(|(key, _)| *key).collect();
        match !blind.is_empty() && self.has_own_region(&recording.change) {
            true => Vec::new(),
            false => blind,
        }
    }

    /// My recordings that this step of somebody else can hide although it has received them,
    /// because it repeats an edit. That one can have come long before, when it hid nothing.
    fn unknown_to_repeated(&self, place: usize) -> Vec<ChangeId> {
        let history = &self.history;
        let change = &history.steps[place].change;
        let repeats = change.repeats();
        let first = repeats.values().filter_map(|id| history.step(*id));
        let Some(seen) = first.map(|step| step.change.seen).min() else {
            return Vec::new();
        };
        if history.taken_back.contains_key(&change.id) {
            return Vec::new();
        }
        let between = history.steps[..history.first_unseen(change.seen)].iter();
        let between = between.skip(history.first_unseen(seen));
        let mine = between.filter(|step| {
            self.is_by_me(step) && step.change.is_recording() && self.is_in_force(&step.change)
        });
        let blind = mine.map(|step| (&step.change, self.blind_values(&repeats, step)));
        let blind = blind.filter(|(_, values)| !values.is_empty());
        let unknown = blind.filter(|(recording, values)| {
            let showing = self.have_ever_shown(recording);
            values.iter().any(|(region, _)| showing.contains(region))
        });
        unknown.map(|(recording, _)| recording.id).collect()
    }

    /// What of these recordings, each with its `silent` parts, was hidden by somebody who knew
    /// it: by me, or by others who had heard it. They have deleted it, or it is a part of a
    /// join now. The steps from `end` on are what my computer has just done because of others.
    /// What others only repeat does not count if they had not known it at first. So a mark can
    /// bring back more than 0.2.8 does, but never hide more.
    fn hidden_on_purpose(
        &mut self,
        recordings: &[(ChangeId, Option<Vec<ObjectId>>)],
        end: usize,
    ) -> HashSet<ObjectId> {
        let mut hidden = HashSet::new();
        let silent = recordings.iter().filter_map(|(id, silent)| {
            let silent = silent.as_ref().filter(|silent| !silent.is_empty())?;
            Some((self.history.place(*id)?, *id, silent))
        });
        let silent: Vec<_> = silent.collect();
        let Some(first) = silent.iter().map(|(start, ..)| *start).min() else {
            return hidden;
        };
        let showing: Vec<_> = (silent.iter())
            .map(|(start, ..)| self.have_ever_shown(&self.history.steps[*start].change))
            .collect();
        let steps = self.history.steps.iter().enumerate();
        let stays: Vec<_> = steps.map(|(place, step)| self.stays(place, step)).collect();
        // The song grows step by step, to see which one hides them.
        let document = std::mem::take(&mut self.document);
        let project = std::mem::take(&mut self.project);
        let mut are_heard = HashSet::new();
        // The step that has hidden it on purpose, or has given it a region of its own, which
        // anybody can delete. From then on a repeated step counts like any other.
        let mut decided = HashMap::<_, usize>::new();
        let (mut touched, mut has_project) = (Vec::new(), false);
        for place in (0..stays.len()).filter(|place| stays[*place]) {
            let step = &self.history.steps[place];
            if place < first {
                self.document.merge(&step.change);
                continue;
            }
            let repeats = step.change.repeats();
            let old = repeats.keys();
            let old = old.map(|key| (*key, self.document.entry(key.0, key.1).cloned()));
            let old: HashMap<_, _> = old.collect();
            for write in &step.change.writes {
                let document = &mut self.document;
                has_project &= !document.merge_write(step.change.id, write, &mut touched);
            }
            for ((start, recording, silent), showing) in silent.iter().zip(&showing) {
                let hides = |w: &Write| {
                    let is_about_it = || showing.contains(&w.object) || !self.is_clip(w.object);
                    can_hide(w.field) && is_about_it()
                };
                if place < *start || place > *start && !step.change.writes.iter().any(hides) {
                    continue;
                }
                let number = self.history.steps[*start].number;
                let is_known = match self.is_by_me(step) {
                    true => place < end,
                    false => number.is_some_and(|number| number <= step.change.seen),
                };
                let touched = std::mem::take(&mut touched);
                match std::mem::replace(&mut has_project, true) {
                    true => drop(self.project.refresh(&self.document, touched)),
                    false => self.project = Project::of(&self.document),
                }
                let now = self.silent_in(*recording).unwrap_or_default();
                let now: HashSet<_> = now.into_iter().collect();
                let mut gone = Vec::new();
                for it in *silent {
                    if !now.contains(it) {
                        hidden.remove(it);
                        if !are_heard.insert(*it) {
                            continue;
                        }
                        // Whoever cuts a region without knowing that shows it only for a moment.
                        let steps = &self.history.steps;
                        let knew = |at: &usize| step.change.is_made_after(place, *at, &steps[*at]);
                        if step.change.gives_own_regions() {
                            decided.insert(*it, place);
                        } else if decided.get(it).is_some_and(knew) {
                            decided.remove(it);
                        }
                    } else if are_heard.remove(it) && is_known {
                        gone.push(*it);
                    }
                }
                if gone.is_empty() {
                    continue;
                }
                // What the server had numbered then says nothing about my own steps.
                let blind = match self.is_by_me(step) {
                    true => Vec::new(),
                    false => self.blind_values(&repeats, &self.history.steps[*start]),
                };
                if !blind.is_empty() {
                    // Would it be silent without them as well?
                    let document = self.document.clone();
                    for key in blind {
                        self.document.restore(key.0, key.1, old[&key].clone());
                    }
                    let without = Project::of(&self.document);
                    let project = std::mem::replace(&mut self.project, without);
                    let still = self.silent_in(*recording).unwrap_or_default();
                    gone.retain(|it| still.contains(it) || decided.contains_key(it));
                    (self.document, self.project) = (document, project);
                }
                decided.extend(gone.iter().map(|it| (*it, place)));
                hidden.extend(gone);
            }
        }
        (self.document, self.project) = (document, project);
        hidden
    }

    /// The regions that have ever shown something into which this was recorded, or a copy of
    /// it, see [`Self::is_heard_in_copy`].
    fn have_ever_shown(&self, recording: &Change) -> HashSet<ObjectId> {
        let past = self.past();
        let (mut music, mut sources) = (HashSet::new(), HashSet::new());
        for write in &recording.writes {
            match write.value {
                Value::Birth(Birth::Take { folder }) => drop(music.insert(folder.0)),
                Value::Birth(Birth::Note { source, .. }) => drop(sources.insert(source)),
                _ => {}
            }
        }
        for source in sources {
            music.insert(source.0);
            music.extend(past.copies(source).iter().map(|copy| copy.0));
        }
        let shows = |field, value: &Value| match (field, value) {
            (Field::SOURCE, Value::Object(source)) => music.contains(source),
            (Field::TAKE, Value::Object(take)) => self
                .holder(*take)
                .is_some_and(|folder| music.contains(&folder)),
            _ => false,
        };
        let showing = past.values.iter().filter(|((_, field), values)| {
            let mut values = values.iter();
            values.any(|(_, entry)| shows(*field, &entry.value))
        });
        showing.map(|((region, _), _)| *region).collect()
    }

    /// What `look` sees if these steps had not been made, and not those that will go.
    fn without<R>(&mut self, gone: &[usize], look: impl FnOnce(&Self) -> R) -> R {
        let mut gone: HashSet<_> = gone.iter().copied().collect();
        gone.extend(self.looked.going.keys());
        self.as_if(!gone.is_empty(), |place, _| !gone.contains(&place), look)
    }

    /// What `look` sees after everybody has taken back what has to go. Until then, what
    /// takes one change back can still hold values of another one.
    fn as_settled<R>(&mut self, look: impl FnOnce(&Self) -> R) -> R {
        let steps = self.history.steps.iter().enumerate();
        let stays: Vec<_> = steps.map(|(place, step)| self.stays(place, step)).collect();
        let has_changed = stays.contains(&false);
        self.as_if(has_changed, |place, _| stays[place], look)
    }

    /// Whether this step will be there then.
    fn stays(&self, place: usize, step: &Step) -> bool {
        let change = &step.change;
        !self.looked.going.contains_key(&place)
            && !self.history.taken_back.contains_key(&change.id)
            && change.takes_back().is_none()
    }

    /// What `look` sees if the project had only these steps.
    fn as_if<R>(
        &mut self,
        has_changed: bool,
        is_there: impl Fn(usize, &Step) -> bool,
        look: impl FnOnce(&Self) -> R,
    ) -> R {
        if !has_changed {
            return look(self);
        }
        let mut document = Document::default();
        for (place, step) in self.history.steps.iter().enumerate() {
            if is_there(place, step) {
                document.merge(&step.change);
            }
        }
        let project = Project::of(&document);
        let document = std::mem::replace(&mut self.document, document);
        let project = std::mem::replace(&mut self.project, project);
        let result = look(self);
        (self.document, self.project) = (document, project);
        result
    }

    /// Also if an agent did it.
    pub(crate) fn is_by_me(&self, step: &Step) -> bool {
        step.change.author.person == self.me && !step.has_arrived
    }

    fn is_in_force(&self, change: &Change) -> bool {
        change.is_work() && !self.history.taken_back.contains_key(&change.id)
    }

    /// The steps of mine whose author had not seen this one, the last one first.
    fn blind_to(&self, place: usize, mine: &[usize], also: impl Fn(&usize) -> bool) -> Vec<&Step> {
        let steps = &self.history.steps;
        let seen = steps[place].change.seen_before(self);
        let blind = mine.iter().filter(|at| **at < place || also(at));
        let blind = blind.map(|at| &steps[*at]);
        blind
            .filter(|step| step.number.is_none_or(|n| n > seen))
            .collect()
    }

    /// Whether something that I have done to a region may have to go to its parts too. Also
    /// if its author has seen all that I have done: it can have cut a part that gets it now.
    fn crossed_by(&self, place: usize, blind: &[&Step]) -> Option<Crossed> {
        let step = &self.history.steps[place];
        let change = &step.change;
        let moves = |w: &Write| self.gives_other(change, w, &[Field::PLACEMENT]);
        let is_about_regions =
            !self.shape_of(step).heirs.is_empty() || change.writes.iter().any(moves);
        // What was recorded while it came has gone into the parts that it has left.
        let is_before = |id| self.history.place(id) < Some(place);
        let mine = blind.iter().map(|step| &step.change);
        let mine = mine.filter(|mine| !mine.is_recording() || is_before(mine.id));
        // The oldest first, as they were made.
        let mine: Vec<_> = mine.rev().map(|mine| mine.id).collect();
        let by = change.id;
        is_about_regions.then_some(Crossed { by, mine })
    }

    /// The steps of others, looked at before, to which something matters that has come since.
    /// After a taking back, the places that they gave to regions are shown again. Or they have
    /// cut or joined regions that somebody has moved without knowing it. What was done to a
    /// whole region may be missing in its parts.
    fn placed_again(&self) -> Vec<usize> {
        let steps = &self.history.steps;
        let told = self.looked.told.min(steps.len());
        let mut again = BTreeSet::new();
        for step in &steps[told..] {
            let taken_back = step.change.takes_back();
            if taken_back.is_none() && !step.has_arrived {
                continue;
            }
            let places = { step.change.writes.iter() }.filter(|w| w.field == Field::PLACEMENT);
            let regions: BTreeSet<_> = places.map(|w| w.object).collect();
            if regions.is_empty() {
                continue;
            }
            let seen = match taken_back {
                Some(id) => {
                    again.extend(regions.iter().filter_map(|region| {
                        let entry = self.document.entry(*region, Field::PLACEMENT)?;
                        self.history.place(entry.origin)
                    }));
                    let taken_back = self.history.step(id);
                    taken_back.map_or(u64::MAX, |step| step.change.seen)
                }
                None => step.change.seen,
            };
            let start = self.history.first_unseen(seen).min(told);
            let later = steps[start..told].iter().enumerate();
            let cuts = later.filter(|(_, step)| {
                let heirs = &self.shape_of(step).heirs;
                regions.iter().any(|region| heirs.contains_key(region))
            });
            again.extend(cuts.map(|(at, _)| start + at));
        }
        again.retain(|place| {
            let step = &steps[*place];
            let is_gone = self.history.taken_back.contains_key(&step.change.id);
            *place < told && step.has_arrived && !is_gone
        });
        again.into_iter().collect()
    }

    /// Compares one step of somebody else, which is a part of the `news`, with those of
    /// `mine` that its author had not seen.
    fn look_at(&self, place: usize, mine: &[usize], news: &[usize], found: &mut Found) {
        let steps = &self.history.steps;
        let mut theirs = &steps[place];
        // Then nothing is made a second time.
        let mut is_seen = false;
        if let ChangeKind::Kept(about) = &theirs.change.kind
            && let [kept, others @ ..] = about.as_slice()
            && let Some(place) = self.history.place(*kept)
        {
            for other in others {
                if (self.history.step(*other)).is_some_and(|step| self.is_by_me(step)) {
                    let what = "because of what has been done on top of the other one since";
                    self.meet(
                        &mut found.met,
                        *other,
                        *kept,
                        Outcome::Both,
                        what.to_owned(),
                    );
                }
            }
            if news.contains(&place) {
                return;
            }
            // Until now it could still have gone.
            theirs = &steps[place];
            is_seen = true;
        } else if self.history.taken_back.contains_key(&theirs.change.id) {
            return;
        }
        let change = &theirs.change;
        let mut gone = self.gone_with(change, &found.shown);
        // Between this step and the answer of the server I can have gone on with a region
        // of mine that was taken back then.
        let is_gone = |at: &usize| {
            let is_small =
                |shape: Arc<Shape>| shape.frames == Frames::Same && shape.heirs.is_empty();
            !self.hits(&steps[*at].change, &gone).is_empty() && is_small(self.shape_of(&steps[*at]))
        };
        // And nothing of others is heard during a recording, so I have played to the song as
        // it was before.
        let is_played = |at: &usize| steps[*at].change.is_recording();
        let blind = self.blind_to(place, mine, |at| is_gone(at) || is_played(at));
        // If an undo is taken back, an older edit counts again, and its author knew less.
        let is_back = matches!(change.kind, ChangeKind::Redo(_)) && change.takes_back().is_some();
        let seen_around = if is_back {
            change.seen_before(self)
        } else {
            change.seen
        };
        let shape = self.shape_of(theirs);
        found.crossed.extend(self.crossed_by(place, &blind));
        // What I make again in the regions of one step can have been copied by the next one.
        let mut copied = self.copied_by(change, &shape, &blind);
        if blind.is_empty() {
            found.copied.extend(copied);
            return;
        }

        let met = &mut found.met;
        // Not what I have deleted as well, after putting its music somewhere else.
        let mine = blind.iter().flat_map(|step| &step.change.writes);
        let mine: HashSet<_> = mine.filter(|w| w.deletes()).map(|w| w.object).collect();
        gone.retain(|_, back| !back.iter().all(|object| mine.contains(object)));

        for step in blind {
            let id = step.change.id;
            if step.change.is_recording() {
                found.recorded.insert(id, change.id);
            }
            let is_later = step.number.is_some() && step.number < theirs.number;
            // Nobody takes back what an older Moss has done.
            if is_later
                && !change.is_looked_after()
                && change.takes_back().is_none()
                && !shape.fits(&self.shape_of(step))
            {
                let who = self.person_name(change.author.person);
                let what = format!("because {who} has an older version of Moss");
                self.meet(met, id, change.id, Outcome::Both, what);
                continue;
            }
            let mut copied = copied.iter_mut();
            if let Some(copied) = copied.find(|it| it.has_edits_of(self, &step.change)) {
                match is_seen {
                    true => self.meet(met, id, change.id, Outcome::Lost, COPIED.to_owned()),
                    false => copied.add(self, id),
                }
                continue;
            }
            // What I have rearranged is so, without the music that is gone.
            let own = self.shape_of(step);
            let hits = match own.frames {
                Frames::Same => self.hits(&step.change, &gone),
                _ => Vec::new(),
            };
            if let Some(heir) = self.still_played(&step.change, &own, &shape) {
                let what = format!("{} has the music now", self.describe(heir));
                self.meet(met, id, change.id, Outcome::Lost, what);
            } else if let Some(first) = hits.first() {
                let what = self.describe(*first);
                let (outcome, what) = match step.change.is_recording() {
                    _ if !self.is_deleted(*first) => {
                        let what = format!("{what} has a copy of the notes from before that");
                        (Outcome::Lost, what)
                    }
                    true => {
                        found.rescued.push(Rescued {
                            recording: id,
                            by: change.id,
                            objects: hits,
                            what,
                        });
                        continue;
                    }
                    false => (Outcome::Lost, format!("{what} was deleted")),
                };
                self.meet(met, id, change.id, outcome, what);
            } else if shape.frames != Frames::Same && step.number.is_none_or(|n| n > seen_around) {
                match self.replaced_signature(&step.change, change) {
                    Some(what) => self.meet(met, id, change.id, Outcome::Lost, what),
                    None => drop(found.around.insert(id, change.id)),
                }
            }
        }
        if !is_seen {
            found.copied.extend(copied);
        }
    }

    /// Returns those that have been expected to go, and stay.
    fn find_going(&mut self) -> Vec<usize> {
        let history = &self.history;
        let steps = &history.steps;
        let mut going = std::mem::take(&mut self.looked.going);
        let mut of_one = std::mem::take(&mut self.looked.of_one);
        let is_there = |place: &usize| !history.taken_back.contains_key(&steps[*place].change.id);
        going.retain(|place, _| is_there(place));
        of_one.retain(|place, _| is_there(place));
        let is_kept = |place: &usize| history.is_settled(steps[*place].change.id);
        let staying = going.extract_if(.., |place, reason| {
            is_kept(place) || self.has_gone_on(*place, *reason)
        });
        let of_one_staying = of_one.extract_if(.., |place, reason| {
            is_kept(place) || self.has_gone_on_anywhere(*place, *reason)
        });
        let staying: Vec<_> = { staying.chain(of_one_staying) }
            .map(|(place, _)| place)
            .collect();
        // After the start also those that 0.2.13 has looked at: it has not written down what it
        // expects.
        let told = self.looked.told;
        let first = told.min(self.looked.searched);
        for (place, step) in steps.iter().enumerate().skip(first) {
            if !step.has_arrived
                || !step.change.is_looked_after()
                || history.is_settled(step.change.id)
                || of_one.contains_key(&place)
            {
                continue;
            }
            let shape = self.shape_of(step);
            let has_gone = |(older, _): &(&usize, &usize)| {
                let older = &steps[**older];
                older.change.id.session == step.change.id.session
                    && shape.stands_on(&self.shape_of(older))
            };
            let older = going.range(..place).find(has_gone);
            let reason = older.map(|(_, reason)| *reason);
            // Behind each of the many old ones there is a whole song. They are looked at as if
            // each had come alone.
            let end = if place < told { place } else { steps.len() };
            let reason = reason.or_else(|| self.will_go(step, &shape, end));
            let reason = reason.filter(|reason| !self.has_gone_on(place, *reason));
            // As above, see [`Looked::of_one`]. But 0.2.13 can have looked at that one.
            let reason = reason.filter(|at| place >= told || self.are_of_two(place, *at));
            if let Some(reason) = reason {
                going.insert(place, reason);
            }
        }
        (self.looked.going, self.looked.of_one) = (going, of_one);
        staying
    }

    /// Because of which step before `end` the computer of its author is about to take this one
    /// back.
    fn will_go(&self, step: &Step, shape: &Shape, end: usize) -> Option<usize> {
        let start = self.history.first_unseen(step.change.seen);
        let mut candidates = self.history.steps[..end].iter().enumerate().skip(start);
        candidates
            .find(|(_, other)| {
                other.change.writing_session() != step.change.writing_session()
                    && other.number.is_none_or(|n| n > step.change.seen)
                    && step.number.is_none_or(|n| n > other.change.seen)
                    && self.loses(step, shape, other)
            })
            .map(|(place, _)| place)
    }

    /// Whether the author of a step has worked on after the server had told them its order
    /// and the other one's, and has not taken it back. Here it can look as if it had to go,
    /// because the other one was still there.
    fn has_gone_on(&self, place: usize, reason: usize) -> bool {
        let session = self.history.steps[place].change.id.session;
        self.is_decided(place, reason, |change| change.id.session == session)
    }

    /// The same, but after a new start or on another computer. For [`Looked::of_one`] that is
    /// enough: somebody can have started Moss again and again since then. But who still works on
    /// where the older of the two was made has two computers, and that one has nothing to take back.
    fn has_gone_on_anywhere(&self, place: usize, reason: usize) -> bool {
        let person = self.author_of(place);
        let other = self.history.steps[reason].change.id.session;
        self.is_decided(place, reason, |change| {
            change.author.person == person && (place < reason || change.id.session != other)
        })
    }

    fn is_decided(&self, place: usize, reason: usize, by: impl Fn(&Change) -> bool) -> bool {
        let steps = &self.history.steps;
        let has_seen = |step: &Step| {
            let mut both = [place, reason].into_iter().map(|place| steps[place].number);
            both.all(|number| number.is_some_and(|n| n <= step.change.seen))
        };
        // During a recording nothing is decided. It is after that.
        let has_decided = |step: &&Step| step.change.is_work() && !step.change.is_recording();
        let mut later = steps[place + 1..].iter().filter(has_decided);
        later.any(|step| by(&step.change) && has_seen(step))
    }

    /// What is no longer there because of this change, each with what would have to come
    /// back for it. With a region go its notes and its takes, if no other shows them.
    /// `shown` is found when it is needed first, for all changes that are looked at here.
    fn gone_with(
        &self,
        change: &Change,
        shown: &OnceCell<Shown>,
    ) -> HashMap<ObjectId, Vec<ObjectId>> {
        let mut gone = HashMap::<_, Vec<_>>::new();
        let deleted = change.writes.iter().filter(|w| w.deletes());
        let deleted = deleted.map(|w| w.object).filter(|id| self.is_deleted(*id));
        for id in deleted {
            gone.entry(id).or_default().push(id);
        }
        let mut hidden: Vec<_> = gone
            .keys()
            .filter(|id| self.is_clip(**id))
            .map(|id| (*id, *id))
            .collect();
        // Recording into an existing MIDI region can write only its notes.
        // They need the track back just as a new region would.
        if gone
            .keys()
            .any(|id| matches!(self.birth(*id), Some(Birth::Track(_))))
        {
            for clip in &self.project.hidden {
                if let Value::Placement(place) = self.document.value(clip.0, Field::PLACEMENT)
                    && gone.contains_key(&place.track.0)
                {
                    hidden.push((clip.0, place.track.0));
                }
            }
        }
        let mut left = self.left_by(change);
        // With a take of notes go its notes.
        let notes = |id: &ObjectId| self.document.record(*id)?.object(Field::NOTES);
        left.extend(gone.keys().filter_map(|id| Some((notes(id)?, *id))));
        if hidden.is_empty() && left.is_empty() {
            return gone;
        }
        let shown = shown.get_or_init(|| {
            let mut shown = Shown::new();
            let stays = |clip: &&Clip| {
                let is_one_going = !self.looked.going.is_empty();
                !is_one_going || self.settled(clip.id.0, Field::SOURCE).is_some()
            };
            for clip in self.project.clips().filter(stays) {
                for object in self.contents(clip.id.0) {
                    let spans = shown.entry(object).or_default();
                    spans.push(clip.source_start..clip.source_end);
                }
            }
            shown
        });
        for (source, region) in left {
            if !shown.contains_key(&source) {
                gone.entry(source).or_default().push(region);
            }
        }
        for (clip, back) in hidden {
            for object in self.contents(clip) {
                let Some(spans) = shown.get(&object) else {
                    gone.entry(object).or_default().push(back);
                    continue;
                };
                // The other half of a split shows the same source, but can
                // end before the first note that was added to this half.
                if !matches!(self.birth(object), Some(Birth::Midi { .. })) {
                    continue;
                }
                let Some(region) = self.document.record(clip) else {
                    continue;
                };
                let left = region.integer(Field::LEFT).unwrap_or(0);
                let right = region.integer(Field::RIGHT).unwrap_or(Ticks::MAX);
                for id in self.music_only_in(SourceId(object), &(left..right), spans) {
                    gone.entry(id).or_default().push(back);
                }
            }
        }
        gone
    }

    /// The notes and controller events in this part of a source, without those that one of
    /// the `others` shows as well.
    pub(crate) fn music_only_in(
        &self,
        source: SourceId,
        part: &Range<Ticks>,
        others: &[Range<Ticks>],
    ) -> Vec<ObjectId> {
        let notes = self.project.notes(source);
        let notes = notes.iter().map(|n| (n.id.0, n.start..n.end()));
        let controls = self.project.controls(source);
        let controls = controls.iter();
        let controls = controls.map(|c| (c.id.0, c.tick..c.tick.saturating_add(1)));
        let music = notes.chain(controls).filter(|(_, at)| {
            let shows = |span: &Range<Ticks>| at.start < span.end && span.start < at.end;
            shows(part) && !others.iter().any(shows)
        });
        music.map(|(id, _)| id).collect()
    }

    /// Whether a change has given another one of these to something that was there before.
    fn gives_other(&self, change: &Change, write: &Write, fields: &[Field]) -> bool {
        let birth = || self.document.entry(write.object, Field::BIRTH);
        fields.contains(&write.field) && birth().is_some_and(|birth| birth.stamp != change.id)
    }

    /// The sources that regions have shown before this change, each with its region.
    fn left_by(&self, change: &Change) -> Vec<(ObjectId, ObjectId)> {
        let given = change.writes.iter();
        // Such as a copy of its notes. One that is deleted has its source still, unless the
        // last join that has made it is undone.
        let mut given = given
            .filter(|w| match w.value {
                Value::Unset => w.field == Field::SOURCE,
                _ => self.gives_other(change, w, &[Field::SOURCE]) && !self.is_deleted(w.object),
            })
            .peekable();
        if given.peek().is_none() {
            return Vec::new();
        }
        let past = self.past();
        let is_older = |at: usize| self.history.steps[at].change.id < change.id;
        let left =
            given.filter_map(
                |w| match past.value(w.object, Field::SOURCE, is_older)?.value {
                    Value::Object(source) => Some((source, w.object)),
                    _ => None,
                },
            );
        left.collect()
    }

    /// The source of a region, and its take folder. If that has takes of notes, also their
    /// sources.
    fn contents(&self, clip: ObjectId) -> Vec<ObjectId> {
        let Some(record) = self.document.record(clip) else {
            return Vec::new();
        };
        let source = record.object(Field::SOURCE);
        let mut contents: Vec<_> = source.into_iter().collect();
        let is_midi = |id| matches!(self.birth(id), Some(Birth::Midi { .. }));
        if !source.is_some_and(is_midi) {
            let take = record.object(Field::TAKE);
            contents.extend(take.and_then(|take| self.holder(take)));
        } else if let Some(chosen) = self.project.chosen(record, &self.document) {
            contents.push(chosen.folder.0);
            let takes = self.project.takes_of_notes(chosen.folder, &self.document);
            let takes = takes.filter(|(take, _)| !self.is_deleted(take.0));
            contents.extend(takes.map(|(_, notes)| notes.0));
        }
        contents
    }

    /// What has to come back so that all the edits of a change are there.
    fn hits(&self, change: &Change, gone: &HashMap<ObjectId, Vec<ObjectId>>) -> Vec<ObjectId> {
        if gone.is_empty() {
            return Vec::new();
        }
        let writes = self.writes_meant(change).filter(|w| !w.deletes());
        let objects = writes.flat_map(|w| self.part_of(w.object));
        let objects = objects.chain(self.led_into(change));
        let hits = objects.filter_map(|object| gone.get(&object));
        let mut hits: Vec<_> = hits.flatten().copied().collect();
        hits.sort_unstable();
        hits.dedup();
        hits
    }

    /// The buses that a change has sent something into, and the tracks that it has made a
    /// side chain of. Not for what it has made itself: a copy is there without its sends.
    fn led_into(&self, change: &Change) -> Vec<ObjectId> {
        let ways = change
            .writes
            .iter()
            .filter_map(|w| match (w.field, &w.value) {
                (Field::OUTPUT | Field::SEND_TO | Field::SIDE_CHAIN, Value::Object(to)) => {
                    Some((w.object, *to))
                }
                (_, Value::Birth(Birth::Send { track, to })) => Some((track.0, to.0)),
                _ => None,
            });
        let ways: Vec<_> = ways.collect();
        if ways.is_empty() {
            return Vec::new();
        }
        let births = change.writes.iter().filter(|w| w.field == Field::BIRTH);
        let born: HashSet<_> = births.map(|w| w.object).collect();
        let is_new = |from| self.part_of(from).any(|object| born.contains(&object));
        let ways = ways.into_iter().filter(|(from, _)| !is_new(*from));
        ways.map(|(_, to)| to).collect()
    }

    /// All that a change has written, without the edges of chords on which it has put others.
    /// Those are cut, but it does not need them.
    fn writes_meant<'a>(&self, change: &'a Change) -> impl Iterator<Item = &'a Write> {
        let is_chord = |w: &Write| matches!(self.birth(w.object), Some(Birth::Chord { .. }));
        let is_edge = |w: &Write| matches!(w.field, Field::LEFT | Field::RIGHT);
        let mut writes = change.writes.iter();
        let puts_chords = writes.any(|w| !is_edge(w) && !w.deletes() && is_chord(w));
        let writes = change.writes.iter();
        writes.filter(move |w| !(puts_chords && is_edge(w) && is_chord(w)))
    }

    /// The region into which `other` has put the music of one that this change has deleted.
    fn still_played(&self, change: &Change, own: &Shape, other: &Shape) -> Option<ObjectId> {
        let deleted = change
            .writes
            .iter()
            .filter(|w| w.deletes())
            .map(|w| w.object);
        let deleted = deleted.filter(|region| !own.heirs.contains_key(region));
        let heirs = deleted
            .filter_map(|region| other.heirs.get(&region))
            .flatten();
        let heirs = heirs.filter(|heir| self.project.clip(ClipId(**heir)).is_some());
        // The same one every time.
        heirs.min().copied()
    }

    /// The object, and everything that it is a part of.
    pub(crate) fn part_of(&self, object: ObjectId) -> impl Iterator<Item = ObjectId> {
        // A damaged project could have a circle.
        std::iter::successors(Some(object), |object| self.holder(*object)).take(8)
    }

    fn holder(&self, object: ObjectId) -> Option<ObjectId> {
        let record = self.document.record(object)?;
        Some(match record.birth()? {
            Birth::Note { source, .. }
            | Birth::Control { source, .. }
            | Birth::FlexMarker { source, .. }
            | Birth::PitchNote { source, .. } => source.0,
            Birth::Take { folder } | Birth::Comp { folder } => folder.0,
            Birth::CompPart { comp, .. } => comp.0,
            Birth::Clip => match record.raw(Field::PLACEMENT) {
                Value::Placement(placement) => placement.track.0,
                _ => return None,
            },
            Birth::Slot(_) => match record.raw(Field::STRIP) {
                Value::Strip(track, _) => track.0,
                _ => return None,
            },
            Birth::Send { track, .. } | Birth::Membership { track, .. } => track.0,
            Birth::Zone(slot) => match record.raw(Field::TURN_OF) {
                Value::Object(first) => *first,
                _ => slot.0,
            },
            Birth::Point { of, .. } => match of {
                Automated::Volume(track) | Automated::Pan(track) | Automated::Mute(track) => {
                    track.0
                }
                Automated::Level(send) => send.0,
                Automated::Knob(slot, _) | Automated::Parameter(slot, _) => slot.0,
                Automated::Tempo => return None,
            },
            _ => return None,
        })
    }

    pub(crate) fn is_section(&self, id: ObjectId) -> bool {
        matches!(self.birth(id), Some(Birth::SongSection { .. }))
    }

    /// The sections of the song for somebody who has only these changes.
    pub(crate) fn sections_of<'a>(
        &self,
        changes: impl Iterator<Item = &'a Change>,
    ) -> Vec<SongSection> {
        let (mut document, mut ids) = (Document::default(), BTreeSet::new());
        for change in changes {
            for write in change.writes.iter().filter(|w| self.is_section(w.object)) {
                document.write(write.object, write.field, write.entry(change.id));
                ids.insert(write.object);
            }
        }
        let mut project = Project::default();
        project.refresh_arrangement(&document, ids);
        project.song_sections().to_vec()
    }

    /// What this change has put on the timeline, or back on it, and nobody has moved since,
    /// and where it is. The field is one that the change wrote.
    fn placed(&self, change: &Change) -> Vec<(ObjectId, Field, Range<Ticks>)> {
        let placed = change.writes.iter().filter_map(|write| {
            let record = self.document.record(write.object)?;
            let is_there = match write.field {
                Field::DELETED => {
                    let mut places = [Field::PLACEMENT, Field::START].into_iter();
                    let place = places.find_map(|field| record.entry(field));
                    let is_back = write.value != Value::Flag(true);
                    is_back && place.is_none_or(|entry| entry.origin <= change.id)
                }
                field => record.entry(field).is_some_and(|entry| entry.is_of(change)),
            };
            if record.is_deleted() || !is_there {
                return None;
            }
            let is_signature = matches!(write.field, Field::SIGNATURE | Field::KEY_SIGNATURE);
            if let Some(start) = write.object.as_signature().filter(|_| is_signature) {
                let is_set = write.value != Value::Unset;
                return is_set.then_some((write.object, write.field, start..start + 1));
            }
            let span = match (record.birth()?, write.field) {
                (Birth::Clip, Field::PLACEMENT | Field::DELETED) => {
                    let clip = self.project.clip(ClipId(write.object))?;
                    clip.start..clip.repeats_until.max(clip.end())
                }
                (Birth::Chord { .. }, Field::BIRTH | Field::START | Field::DELETED) => {
                    self.chord_span(write.object)?
                }
                (
                    Birth::Marker { tick, .. } | Birth::Point { tick, .. },
                    Field::BIRTH | Field::START | Field::DELETED,
                ) => {
                    let start = record.integer(Field::START).unwrap_or(*tick);
                    start..start + 1
                }
                _ => return None,
            };
            Some((write.object, write.field, span))
        });
        // A new region has both fields.
        let mut seen = HashSet::new();
        let what = |object, field| (object, field == Field::KEY_SIGNATURE);
        placed
            .filter(|(object, field, _)| seen.insert(what(*object, *field)))
            .collect()
    }

    /// Whether I had heard the step at `at` when I made the one at `place`. What comes during
    /// a recording is in the project before the recording is, but I have played to the song
    /// as it was.
    fn had_heard(&self, place: usize, at: usize) -> bool {
        let steps = &self.history.steps;
        let is_news = || at >= self.looked.told && steps[at].has_arrived;
        at <= place && !(steps[place].change.is_recording() && is_news())
    }

    /// The sections that the authors of these changes of mine saw.
    fn sections_at(&self, changes: impl Iterator<Item = ChangeId>) -> Sections {
        let places = changes.filter_map(|id| self.history.place(id));
        let is_played = |place: &usize| self.history.steps[*place].change.is_recording();
        let (played, edited): (BTreeSet<_>, BTreeSet<_>) = places.partition(is_played);
        let mut seen = Sections::new();
        for places in [played, edited] {
            let Some(&last) = places.last() else {
                continue;
            };
            let mut project = Project::default();
            let mut document = Document::default();
            for (place, step) in self.history.steps[..=last].iter().enumerate() {
                let writes = step.change.writes.iter();
                let writes = writes.filter(|w| self.is_section(w.object));
                let mut sections = BTreeSet::new();
                for write in writes.filter(|_| self.had_heard(last, place)) {
                    document.write(write.object, write.field, write.entry(step.change.id));
                    sections.insert(write.object);
                }
                if !sections.is_empty() {
                    project.refresh_arrangement(&document, sections);
                }
                if places.contains(&place) {
                    seen.insert(place, project.song_sections().to_vec());
                }
            }
        }
        seen
    }

    /// Where a chord is heard. Nothing if another one hides it.
    fn chord_span(&self, id: ObjectId) -> Option<Range<Ticks>> {
        let record = self.document.record(id)?;
        let start = chord_start(record)? + record.integer(Field::LEFT).unwrap_or(0);
        let chord = self.project.chord_at(start.max(0))?;
        (chord.id.0 == id).then(|| chord.start..chord.end())
    }

    /// The regions and chords that this change has put on the timeline, or back on it, or
    /// has drawn out, where they are now, and how far that is from where its author had
    /// them.
    fn lengths_of(&self, change: &Change, place: usize) -> Vec<(ObjectId, Range<Ticks>, Ticks)> {
        let start = |entry: &Entry| match &entry.value {
            Value::Placement(placement) => Some(placement.zero()),
            Value::Integer(start) => Some(*start),
            Value::Birth(Birth::Chord { start, .. }) => Some(*start),
            _ => None,
        };
        let is_chord = |object| matches!(self.birth(object), Some(Birth::Chord { .. }));
        // The first of them that is set says where it is.
        let places = |object| match is_chord(object) {
            true => [Field::START, Field::BIRTH],
            false => [Field::PLACEMENT; 2],
        };
        let is_place = |object, field| {
            let edges = matches!(field, Field::LEFT | Field::RIGHT);
            edges || field == Field::DELETED || places(object).contains(&field)
        };
        let touched = self.writes_meant(change).filter(|write| {
            let entry = self.document.entry(write.object, write.field);
            is_place(write.object, write.field) && entry.is_some_and(|entry| entry.is_of(change))
        });
        let mut touched: BTreeSet<_> = touched.map(|write| write.object).collect();
        // A track that comes back brings its regions without writing to them.
        let is_track = |id: &ObjectId| matches!(self.birth(*id), Some(Birth::Track(_)));
        let tracks: Vec<_> = touched.iter().copied().filter(is_track).collect();
        for track in tracks {
            touched.extend(
                self.project
                    .clips_on(crate::TrackId(track))
                    .map(|clip| clip.id.0),
            );
        }
        let past = self.past();
        let things = touched.into_iter().filter_map(|id| {
            let span = match is_chord(id) {
                true => {
                    // It is also in the wrong place if another one hides it there.
                    let record = self.document.record(id).filter(|it| !it.is_deleted())?;
                    let start = chord_start(record)?;
                    self.chord_span(id).unwrap_or(start..start + 1)
                }
                false => {
                    let clip = self.project.clip(ClipId(id))?;
                    clip.start..clip.repeats_until.max(clip.end())
                }
            };
            let mut then = places(id).into_iter();
            let then = then
                .find_map(|field| start(past.value(id, field, |at| self.had_heard(place, at))?))?;
            let mut now = places(id).into_iter();
            let now = now.find_map(|field| start(self.document.entry(id, field)?))?;
            Some((id, span, now - then))
        });
        things.collect()
    }

    /// A signature that `mine` has set or deleted, if `other` has put something else there,
    /// for example because it has moved the one that was there with its section.
    fn replaced_signature(&self, mine: &Change, other: &Change) -> Option<String> {
        let replaced = mine.writes.iter().find(|write| {
            let entry = self.document.entry(write.object, write.field);
            let is_replaced = |entry: &Entry| entry.is_of(other) && entry.value != write.value;
            write.object.as_signature().is_some() && entry.is_some_and(is_replaced)
        })?;
        let bar = self
            .project
            .bars()
            .at(replaced.object.as_signature()?)
            .index
            + 1;
        let what = self.describe_field(replaced.object, replaced.field);
        Some(format!("{what} at bar {bar} has changed with the sections"))
    }

    /// Where a recording has put notes or takes into regions that were there before.
    fn played_into(&self, change: &Change) -> Vec<(ObjectId, Range<Ticks>)> {
        let (mut music, mut new) = (HashMap::<_, Range<Ticks>>::new(), HashSet::new());
        for write in change.writes.iter().filter(|w| w.field == Field::BIRTH) {
            let (of, span) = match self.birth(write.object) {
                Some(Birth::Clip) => {
                    new.insert(write.object);
                    continue;
                }
                Some(Birth::Note {
                    source,
                    start,
                    length,
                    ..
                }) => (source.0, *start..start.saturating_add(*length)),
                Some(Birth::Take { folder }) => (folder.0, Ticks::MIN..Ticks::MAX),
                _ => continue,
            };
            let all = music.entry(of).or_insert(span.clone());
            *all = all.start.min(span.start)..all.end.max(span.end);
        }
        let old = self.project.clips().filter(|c| !new.contains(&c.id.0));
        let played = old.filter_map(|clip| {
            let contents = self.contents(clip.id.0);
            let span = contents.iter().find_map(|object| music.get(object))?;
            let at = |tick: Ticks| {
                let into = tick
                    .max(clip.source_start)
                    .saturating_sub(clip.source_start);
                clip.start.saturating_add(into).min(clip.end())
            };
            Some((clip.id.0, at(span.start)..at(span.end)))
        });
        played.collect()
    }

    /// Says where things are that stand in another part of the song now than when they were
    /// put there.
    fn moved(&self, id: ChangeId, known: &Sections) -> Option<String> {
        let now = self.project.song_sections();
        let place = self.history.place(id)?;
        let step = &self.history.steps[place];
        let is_played = step.change.is_recording();
        let then = known.get(&place)?;
        let placed = self.placed(&step.change).into_iter();
        let has_length = |id| matches!(self.birth(id), Some(Birth::Clip | Birth::Chord { .. }));
        let placed = placed.filter(|(object, ..)| !has_length(*object));
        let played = match is_played {
            true => self.played_into(&step.change),
            false => Vec::new(),
        };
        let played_into: HashSet<_> = played.iter().map(|(region, _)| *region).collect();
        let played = played.into_iter();
        let placed = placed.chain(played.map(|(region, span)| (region, Field::PLACEMENT, span)));
        let placed = placed.map(|(object, field, span)| (object, field, span, 0));
        let lengths = self.lengths_of(&step.change, place).into_iter();
        let lengths = lengths.map(|(object, span, by)| (object, Field::PLACEMENT, span, by));
        let following = self.following(&step.change);
        let mut moved = placed
            .chain(lengths)
            .filter_map(|(object, field, span, by)| {
                let rest = following.get(&object).map_or(0, |whole| whole - by);
                let (span, by) = (span.start + rest..span.end + rest, by + rest);
                Some((object, field, first_difference(then, now, &span, by)?, by))
            });
        let (object, field, tick, by) = moved.next()?;
        let name = |sections, tick| match section_at(sections, tick) {
            Some((section, _)) => format!("in “{}”", section.name),
            None => "outside of the arrangement".to_owned(),
        };
        let bar = self.project.bars().at(tick).index + 1;
        let what = match played_into.contains(&object) {
            true => format!("what was played into {}", self.describe(object)),
            false => self.describe_field(object, field),
        };
        let (then, now) = (name(then, tick - by), name(now, tick));
        let place = match then == now {
            true => format!("{what} is at bar {bar}, at another place {now} than before."),
            false => format!("{what} is at bar {bar}, which was {then} and is {now} now."),
        };
        let others = match moved.count() {
            0 => return Some(place),
            1 => "So it is for one other thing.".to_owned(),
            n => format!("So it is for {n} other things."),
        };
        Some(format!("{place} {others}"))
    }

    // ---- words ------------------------------------------------------------------

    fn has_agent(&self, id: ChangeId) -> bool {
        let step = self.history.step(id);
        step.is_some_and(|step| step.change.author.agent.is_some())
    }

    fn label_of(&self, id: ChangeId) -> &str {
        let step = self.history.step(id);
        step.map_or("", |step| &step.change.label)
    }

    /// One message is enough for edits of the same author that have crossed the same change.
    fn meet(
        &self,
        met: &mut Vec<Met>,
        mine: ChangeId,
        theirs: ChangeId,
        outcome: Outcome,
        what: String,
    ) {
        let author = |id| self.history.step(id).map(|step| &step.change.author);
        let same = met.iter_mut().find(|met| {
            (met.theirs, met.outcome) == (theirs, outcome) && author(met.changes[0]) == author(mine)
        });
        match same {
            Some(met) if met.changes.contains(&mine) => {}
            Some(met) => met.changes.push(mine),
            None => met.push(Met {
                changes: vec![mine],
                theirs,
                outcome,
                what,
                lost: Vec::new(),
            }),
        }
    }

    fn in_words(&self, mut met: Met) -> EditConflict {
        met.changes.sort_unstable();
        let label = self.label_of(met.changes[0]);
        let mine = match met.changes.len() - 1 {
            0 => format!("your “{label}”"),
            1 => format!("your “{label}” and another edit"),
            n => format!("your “{label}” and {n} other edits"),
        };
        let author = |id| self.history.step(id).map(|step| step.change.author.clone());
        let theirs = author(met.theirs);
        let (label, what) = (self.label_of(met.theirs), met.what);
        // Whoever reads this is the person here, or an agent that works for them.
        let is_me = theirs.as_ref().is_some_and(|it| it.person == self.me);
        let is_you = is_me && !self.has_agent(met.changes[0]);
        let who = match &theirs {
            Some(_) if is_you => "you".to_owned(),
            Some(theirs) => self.person_name(theirs.person),
            None => "somebody else".to_owned(),
        };
        let agent = theirs.and_then(|theirs| theirs.agent);
        let is_you = is_you && agent.is_none();
        let who = match agent {
            Some(agent) => format!("{}, for {who},", agent.name),
            None => who,
        };
        let at_first = if who == "you" { "You" } else { &who };
        // Each of these is a whole text, as the window can show it in another language.
        let crossed = match is_me {
            true => format!(
                "{at_first} did “{label}” on another computer at the same moment as {mine}."
            ),
            false => format!("{at_first} did “{label}” at the same moment as {mine}."),
        };
        let outcome = match met.outcome {
            Outcome::TakenBack if !what.is_empty() => {
                format!("All of yours was taken back {what}. Check the mix before trying again.")
            }
            Outcome::TakenBack => "They do not fit together, so yours was taken back. Look at the \
                 song as it is now, and repeat what is still missing."
                .to_owned(),
            Outcome::Both => format!(
                "They do not fit together, but both stay, {what}. Check that the music is where \
                 it belongs, and undo one of them if it is not."
            ),
            Outcome::Lost if is_you => format!(
                "Yours is not in the song now: {what}. It comes back if you undo that. Otherwise \
                 look at the song and repeat it."
            ),
            Outcome::Lost => format!(
                "Yours is not in the song now: {what}. It comes back if {who} undoes that. \
                 Otherwise look at the song and repeat it."
            ),
            Outcome::MadeAgain => "Yours was made again in what is there now, so its notes have \
                 other ids. Read the region before you go on with them."
                .to_owned(),
            Outcome::Recovered => {
                format!("Your recording is safe: {what} was brought back for it.")
            }
            Outcome::Overwritten => {
                format!("Yours was replaced: {what} Do it again if you want it back.")
            }
            Outcome::Moved => format!(
                "Yours was not changed, but the song around it was: {what} Move it if it belongs \
                 somewhere else."
            ),
        };
        let text = format!("{crossed} {outcome}");
        EditConflict {
            author: author(met.changes[0]).unwrap_or(Author {
                person: self.me,
                agent: None,
            }),
            changes: met.changes,
            theirs: met.theirs,
            outcome: met.outcome,
            text,
            lost: met.lost,
        }
    }
}
