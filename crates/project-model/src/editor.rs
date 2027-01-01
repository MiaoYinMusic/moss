//! Turn gestures into changes that can be saved, shared and undone.
//!
//! The only way to change a project.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::alternatives::{Alternatives, NOT_THERE};
use crate::change::Write;
use crate::change_table::Entry;
use crate::conflicts::Looked;
use crate::history::{History, Step};
use crate::project::id::random_session;
use crate::project::value::Birth;
use crate::project_file::FileId;
use crate::project_folder::{
    FolderError, Local, LogState, Logged, ProjectFolder, UndoRecord, last_open,
};
mod frozen;
mod landing;
mod others;
mod settling;

pub use landing::Landed;
pub use settling::{Kept, Look, Settled, ToSettle};

use crate::{
    Agent, Author, Automated, Change, ChangeId, ChangeKind, ClipId, Dirty, Document, Field,
    ObjectId, Person, PersonId, Project, SendId, Slot, SlotId, SourceId, TrackId, Value,
};

/// Another alternative, ready to be opened. See [`Editor::read_alternative`].
pub struct ReadAlternative {
    id: ChangeId,
    editor: Box<Editor>,
    /// Whatever was written after this is missing here.
    read: LogState,
}

/// The inputs to Save As that a worker can own.
pub struct ProjectCopy {
    path: PathBuf,
    source: Option<(PathBuf, Local)>,
    stamp: CopyStamp,
    changes: Vec<Change>,
    undo_log: Vec<(usize, UndoRecord)>,
    titles: Vec<Change>,
}

#[derive(PartialEq, Eq)]
struct CopyStamp {
    folder: Option<FileId>,
    person: PersonId,
    session: u64,
    open: ChangeId,
    changes: usize,
    undo_records: usize,
}

/// Keeps the destination locked until the editor accepts it. Dropping an unaccepted copy
/// removes the folder if it still belongs to this attempt.
pub struct WrittenProject<T> {
    written: Option<(ProjectFolder, T)>,
    files: FileId,
    stamp: CopyStamp,
    titles: Vec<Change>,
}

impl<T> WrittenProject<T> {
    pub fn parts_mut(&mut self) -> (&mut ProjectFolder, &mut T) {
        let (folder, extra) = self
            .written
            .as_mut()
            .expect("the copy has not been kept yet");
        (folder, extra)
    }
}

impl ProjectCopy {
    pub fn write<T, E: From<FolderError>>(
        self,
        has_extra: bool,
        prepare: impl FnOnce(&mut ProjectFolder) -> Result<T, E>,
    ) -> Result<WrittenProject<T>, E> {
        let source = self
            .source
            .as_ref()
            .map(|(files, local)| (files.as_path(), local));
        let changes = self.changes.iter().chain(&self.titles);
        let (folder, extra, files) = ProjectFolder::copy_from(
            source,
            &self.path,
            self.stamp.person,
            (changes, &self.undo_log),
            self.stamp.open,
            has_extra,
            prepare,
        )?;
        Ok(WrittenProject {
            written: Some((folder, extra)),
            files,
            stamp: self.stamp,
            titles: self.titles,
        })
    }
}

impl<T> Drop for WrittenProject<T> {
    fn drop(&mut self) {
        if let Some((folder, extra)) = self.written.take()
            && folder.check_copy_files(self.files).is_ok()
        {
            let rollback = folder.rollback_creation();
            drop((folder, extra));
            rollback();
        }
    }
}

/// An open project: what it contains, its history, and all the edits.
///
/// Every edit is one gesture, and one [`Change`]. When the function returns, the
/// change is on disk, if the project has a folder, and [`Editor::project`] shows
/// it. If it fails, nothing has changed. An edit that sets what is there already
/// leaves no trace. Only the notes of a very large one go ahead in steps of their own.
pub struct Editor {
    pub(crate) me: PersonId,
    pub(crate) agent: Option<Agent>,
    pub(crate) session: u64,
    /// That of new objects. It grows with each recording, see [`Self::land_as`].
    pub(crate) objects: u64,
    next_number: u64,
    clock: Clock,
    pub(crate) document: Document,
    pub(crate) project: Project,
    pub(crate) history: History,
    /// The document, the project and the history are those of the open one.
    pub(crate) alternatives: Alternatives,
    combined_undo_limit: Option<usize>,
    /// Each record with the number of changes before it, so Save As can replay the same order.
    undo_log: Vec<(usize, UndoRecord)>,
    knob_end: fn(&Slot, u16) -> f64,
    folder: Option<ProjectFolder>,
    /// The change that is being made.
    draft: Option<Draft>,
    pub(crate) gesture: Option<crate::project::mixing::GroupGesture>,
    dirty: Dirty,
    outgoing: Vec<Change>,
    seen: u64,
    /// The same on the server before. The new one gives the changes the same numbers again,
    /// see [`Self::unsent`], but that takes a while.
    former_seen: u64,
    /// The project itself has gone to another server, and is not a copy that Save As has made.
    has_left_server: bool,
    /// Numbers that came before a smaller one was there.
    ahead: BTreeSet<u64>,
    pub(crate) looked: Looked,
    /// Copies of plug-ins whose settings were not known yet, with their originals.
    pub(crate) unset_copies: Vec<(crate::SlotId, crate::SlotId)>,
    /// See [`Self::set_frozen`].
    frozen: frozen::Frozen,
    /// What a copy would have written if it had a folder, see [`ToSettle::settle`].
    pub(crate) records: Option<Vec<Logged>>,
}

struct Draft {
    change: Change,
    /// What each write replaced.
    before: Vec<Option<Entry>>,
    /// Objects that the project does not show yet as they are.
    stale: Vec<ObjectId>,
    /// Most edits, even large rearrangements, write each field just once.
    needs_compaction: bool,
    too_large: Option<&'static str>,
    /// See [`Editor::note_repeated`].
    repeats: BTreeMap<(ObjectId, Field), ChangeId>,
    dirty: Dirty,
    /// The project before the first write, see [`Editor::keep_project`].
    original: Option<Arc<Project>>,
    /// Where the writes of each action begin, see [`Editor::begin_action`].
    actions: Vec<(String, usize)>,
    /// If it takes back only some actions of a step, see [`Change::undone_actions`].
    undone_actions: Vec<(ChangeId, Vec<usize>)>,
    /// How many bytes more are stored and sent, see [`Alternatives::packing`].
    packing: usize,
    /// The frozen tracks that it has written to, with their key before that.
    frozen: BTreeMap<TrackId, Option<[u8; 32]>>,
}

type Written = Vec<(Write, Option<Entry>)>;

/// One write per value of this change, with what was there before all of them. Those that
/// changed nothing in the end come second.
fn compacted(
    of: ChangeId,
    writes: impl IntoIterator<Item = (Write, Option<Entry>)>,
) -> (Written, Written) {
    let mut places: HashMap<(ObjectId, Field), usize> = HashMap::new();
    let mut last = Written::new();
    for (write, before) in writes {
        match places.get(&(write.object, write.field)) {
            Some(&place) => last[place].0 = write,
            None => {
                places.insert((write.object, write.field), last.len());
                last.push((write, before));
            }
        }
    }
    last.into_iter().partition(|(write, before)| match before {
        Some(before) => {
            let origin = write.origin.unwrap_or(before.origin);
            (&before.value, before.origin) != (&write.value, origin)
        }
        // See [`Editor::put_again`].
        None => write.value != Value::Unset || write.origin == Some(of),
    })
}

/// The server takes changes of up to 4 MiB.
const LIMIT: usize = 4 * 1024 * 1024;

/// For takes of notes, this leaves some room.
const LARGE: usize = 3584 * 1024;

/// The label of the steps before that of a large recording, see [`Editor::finish_in_parts`].
const PREPARE_TAKES: &str = "Prepare MIDI Takes";

/// About 2.5 MiB if each of them moves a knob of a plug-in.
const WRITES_IN_A_PART: usize = 24_000;

pub(crate) const NOT_SAVED: EditError =
    EditError::Impossible("save the project first; it has nowhere to keep alternatives");

impl Draft {
    /// The new sources of a recording of takes, or of a copy. That can come from a region
    /// without takes any more. Then what was held over an edge still says so.
    fn sources_to_prepare(&self) -> BTreeSet<ObjectId> {
        let writes = &self.change.writes;
        if !writes
            .iter()
            .any(|w| matches!(w.field, Field::NOTES | Field::HOLD_FROM | Field::HOLD_TO))
        {
            return BTreeSet::new();
        }
        let born = writes
            .iter()
            .filter(|w| matches!(w.value, Value::Birth(Birth::Midi { .. })));
        born.map(|w| w.object).collect()
    }

    /// A redo has an origin even for values written for the first time.
    fn size_of_redo(&self) -> usize {
        let of = self.change.id;
        let latest = ChangeId {
            time: crate::change::LATEST,
            ..of
        };
        let mut redo = self.change.clone();
        redo.id = latest;
        redo.seen = u64::MAX;
        redo.kind = ChangeKind::Redo(latest);
        redo.label = format!("Redo {}", redo.label);
        for write in &mut redo.writes {
            write.origin.get_or_insert(of);
        }
        redo.to_bytes().len() + self.packing
    }

    /// Whether the others could not get it, or its undo. What fits stays one step, so that the
    /// edits that somebody else makes at the same time find it whole.
    fn is_large(&self) -> bool {
        let takes = self.change.writes.iter().any(|w| w.field == Field::NOTES);
        self.exceeds(if takes { LARGE } else { LIMIT })
    }

    fn exceeds(&self, limit: usize) -> bool {
        self.size() > limit || self.size_of_undo() > limit
    }

    fn size(&self) -> usize {
        // `finish` can add a byte.
        self.change.to_bytes().len() + 1 + self.packing
    }

    /// The name of each action and what it has written, as if it had been a change of its own.
    fn writes_of_actions(&mut self) -> Vec<(String, Vec<Write>)> {
        let mut end = self.before.len();
        let actions = std::mem::take(&mut self.actions).into_iter().rev();
        let actions = actions.map(|(name, start)| {
            let own = start..std::mem::replace(&mut end, start);
            let writes = self.change.writes[own.clone()].iter().cloned();
            let writes = writes.zip(self.before[own].iter().cloned());
            let (writes, _) = compacted(self.change.id, writes);
            (name, writes.into_iter().map(|(write, _)| write).collect())
        });
        let mut actions: Vec<_> = actions.collect();
        actions.reverse();
        actions
    }

    /// At most how many bytes [`Change::note_actions`] adds, besides the values that are
    /// written more than once.
    fn size_of_notes(&self) -> usize {
        if self.actions.is_empty() {
            return 0;
        }
        let names = self.actions.iter().map(|(name, _)| name.len());
        let writes = &self.change.writes;
        let values: HashSet<_> = writes.iter().map(|w| (w.object, w.field)).collect();
        names.sum::<usize>()
            + self.actions.len() * crate::change::ACTION_BYTES
            + (writes.len() - values.len()) * crate::change::REPLACED_BYTES
    }

    /// An undo writes one deletion per new object, each with the change that it
    /// came from. For many short notes that can be more than the edit itself.
    fn size_of_undo(&self) -> usize {
        let of = self.change.id;
        let latest = ChangeId {
            time: crate::change::LATEST,
            ..of
        };
        let label = format!("Undo {}", self.change.label);
        let kind = ChangeKind::Undo(vec![of]);
        let mut undo = Change::new(latest, self.change.author.clone(), kind, &label);
        undo.seen = u64::MAX;
        let writes = self.change.writes.iter().zip(&self.before);
        undo.writes.extend(writes.map(|(write, before)| {
            let (field, value, origin) = match (write.field, before) {
                (Field::BIRTH, Some(entry))
                    if matches!(write.value, Value::Birth(Birth::PitchNote { .. })) =>
                {
                    (Field::BIRTH, entry.value.clone(), entry.origin)
                }
                (Field::BIRTH, _) => (Field::DELETED, Value::Flag(true), of),
                (field, Some(entry)) => (field, entry.value.clone(), entry.origin),
                (field, None) => (field, Value::Unset, ChangeId::NOBODY),
            };
            Write {
                object: write.object,
                field,
                value,
                origin: Some(origin),
            }
        }));
        undo.to_bytes().len() + self.packing
    }
}

/// Gives times for changes that are never smaller than one that was seen.
///
/// So a change always wins over what its author knew, even if the clock of
/// somebody else is wrong.
#[derive(Clone, Debug)]
pub struct Clock {
    last: u64,
    /// Times that it has seen and does not follow, see [`Self::see`].
    too_far: BTreeSet<u64>,
    /// Server time minus the time of this computer.
    correction_ms: i64,
    /// For tests and synthetic projects.
    fixed_ms: Option<u64>,
}

impl Clock {
    /// The latest time that a clock shows, in the year 3084. Behind it, changes are only counted.
    pub(crate) const END: u64 = 1 << 61;
    /// More changes than anybody makes before the others have them.
    pub(crate) const MOST_AHEAD: u64 = 1 << 32;

    pub fn system() -> Self {
        Self {
            last: 0,
            too_far: BTreeSet::new(),
            correction_ms: 0,
            fixed_ms: None,
        }
    }

    /// A clock that stands still, for tests. Changes still get different times.
    pub fn fixed(unix_ms: u64) -> Self {
        Self {
            fixed_ms: Some(unix_ms),
            ..Self::system()
        }
    }

    pub(crate) fn next(&mut self) -> u64 {
        let since_1970 = || SystemTime::now().duration_since(UNIX_EPOCH);
        let now = self.fixed_ms.unwrap_or_else(|| {
            // A computer whose clock is before 1970 counts from what it has seen.
            since_1970().map_or(0, |time| time.as_millis() as u64)
        });
        let now = now.saturating_add_signed(self.correction_ms);
        // The lower 16 bits count changes within a millisecond. They may overflow
        // into the milliseconds, which does no harm.
        let next = (now.min(Self::END >> 16) << 16).max(self.last + 1);
        self.see(next);
        next
    }

    /// Follows the time of a change that is here. But no clock shows a time far behind
    /// [`Self::END`], and nobody can have counted to there. After that there would be no later
    /// time for anything that somebody still does in the song. The clock follows such a change
    /// only once it has come close by itself, so the order in which changes come does not matter.
    fn see(&mut self, time: u64) {
        if time > self.reach() {
            self.too_far.insert(time);
            return;
        }
        self.last = self.last.max(time);
        while let Some(&time) = self.too_far.first()
            && time <= self.reach()
        {
            self.too_far.pop_first();
            self.last = time;
        }
    }

    fn reach(&self) -> u64 {
        self.last.max(Self::END) + Self::MOST_AHEAD
    }
}

#[derive(Debug)]
pub enum EditError {
    NoSuchTrack(TrackId),
    NoSuchClip(ClipId),
    NoSuchSlot(SlotId),
    NoSuchSend(SendId),
    NoSuchSource(SourceId),
    /// These tracks are frozen, and what they play would have become another.
    Frozen(Vec<(TrackId, String)>),
    /// Only its owner may change it.
    Locked {
        owner: PersonId,
        owner_name: String,
        /// What belongs to them.
        what: String,
        /// What one can do instead.
        advice: &'static str,
    },
    /// Notes on an audio track, an instrument on it, or audio on an instrument
    /// track.
    WrongKind(&'static str),
    /// A position or length that a project cannot have.
    OutOfRange(&'static str),
    /// It cannot be done, with the reason and what to do instead.
    Impossible(&'static str),
    /// Regions that cannot become one without a new recording of what they sound like.
    NeedsRecording,
    PitchRoom(i64, i64),
    SliceLimit(usize),
    LowerFader(String),
    /// The track also plays regions from a main track, and its MIDI effects must stay on.
    MidiFromAbove {
        track: String,
        stack: String,
    },
    /// Nobody could take the regions from this main track.
    NoStackPlayer(String),
    /// Recordings of one performance that could not stay together.
    NotTogether {
        clips: [ClipId; 2],
        /// Such as the names of their tracks.
        names: [String; 2],
        why: crate::Apart,
    },
    NothingToUndo,
    NothingToRedo,
    /// Somebody else has built on what would be undone or done again.
    UndoBlocked {
        /// Such as "Undo Move Region".
        label: String,
        who: String,
        what: String,
        /// The edit in the way, independent of the wording above.
        blocking: Option<ChangeId>,
    },
    /// The change could not be saved, and was not made.
    Disk(io::Error),
    /// The project on the disk is not what was written there.
    Unreadable(io::Error),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchTrack(_) => f.write_str("this track has been deleted"),
            Self::NoSuchClip(_) => f.write_str("this region has been deleted"),
            Self::NoSuchSlot(_) => f.write_str("this plug-in has been removed"),
            Self::NoSuchSend(_) => f.write_str("this send has been removed"),
            Self::NoSuchSource(_) => f.write_str("the contents of this region are missing"),
            Self::Frozen(tracks) => frozen::say(tracks, f),
            Self::Locked {
                owner_name,
                what,
                advice,
                ..
            } => write!(f, "{what} belongs to {owner_name}; {advice}"),
            Self::WrongKind(text) | Self::OutOfRange(text) | Self::Impossible(text) => {
                f.write_str(text)
            }
            Self::NeedsRecording => f.write_str("Joining these regions needs a new recording."),
            Self::PitchRoom(lo, hi) => write!(
                f,
                "Move the notes by {lo} to {hi} recording frames ({:.2} to {:.2} ms) so adjacent markers stay in order.",
                *lo as f64 * 1000. / crate::SAMPLE_RATE,
                *hi as f64 * 1000. / crate::SAMPLE_RATE
            ),
            Self::SliceLimit(1) => {
                f.write_str("Only 1 slice fits through G8. Choose a lower first key or Chromatic.")
            }
            Self::SliceLimit(n) => write!(
                f,
                "Only {n} slices fit through G8. Choose a lower first key, Chromatic, or fewer slices."
            ),
            Self::LowerFader(name) => write!(
                f,
                "lower the volume of ‘{name}’ before flattening to stay below +6 dB"
            ),
            Self::MidiFromAbove { track, stack } => write!(
                f,
                "“{track}” also plays regions of “{stack}”, and this would switch its MIDI \
                 effects off for them. Drag them down first."
            ),
            Self::NoStackPlayer(name) => write!(
                f,
                "No instrument in “{name}” plays its regions. Delete them, or add an instrument first."
            ),
            Self::NotTogether {
                names: [a, b], why, ..
            } => f.write_str(&why.say([a, b])),
            Self::NothingToUndo => f.write_str("there is nothing to undo"),
            Self::NothingToRedo => f.write_str("there is nothing to redo"),
            Self::UndoBlocked {
                label, who, what, ..
            } => {
                let why = format!("{who} {what}");
                write!(f, "“{label}” is not possible: {why}")
            }
            Self::Disk(error) => write!(
                f,
                "the change could not be saved and was not made: {error}. \
                 Check that the disk is connected and has free space"
            ),
            Self::Unreadable(error) => write!(
                f,
                "the project on the disk is damaged, or the disk cannot be read: {error}. \
                 What is open here is still complete. Use Save As to keep it, before you close \
                 the project"
            ),
        }
    }
}

impl std::error::Error for EditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Disk(error) | Self::Unreadable(error) => Some(error),
            _ => None,
        }
    }
}

impl Editor {
    /// A new project that is not saved anywhere. `me` is who edits.
    pub fn in_memory(me: Person) -> Self {
        Self::with_session(me, random_session(), Clock::system())
    }

    /// Like [`Self::in_memory`], but the same calls give the same ids and times.
    /// For tests and synthetic projects. Two editors of one project must have
    /// different sessions.
    pub fn with_session(me: Person, session: u64, clock: Clock) -> Self {
        let mut editor = Self::empty(me.id, session, clock);
        editor
            .introduce(&me)
            .expect("only a folder can make an edit of a name fail");
        editor
    }

    pub(crate) fn empty(me: PersonId, session: u64, clock: Clock) -> Self {
        Self {
            me,
            agent: None,
            session,
            objects: session,
            next_number: 0,
            clock,
            document: Document::default(),
            project: Project::default(),
            history: History::default(),
            alternatives: Alternatives::default(),
            combined_undo_limit: None,
            undo_log: Vec::new(),
            knob_end: |_, _| 1.0,
            folder: None,
            draft: None,
            gesture: None,
            dirty: Dirty::default(),
            outgoing: Vec::new(),
            seen: 0,
            former_seen: 0,
            has_left_server: false,
            ahead: BTreeSet::new(),
            looked: Looked::default(),
            unset_copies: Vec::new(),
            frozen: frozen::Frozen::default(),
            records: None,
        }
    }

    /// A new project in a new folder; `path` should end in `.moss`.
    pub fn create(path: &Path, me: Person) -> Result<Self, FolderError> {
        Self::create_with(path, me, random_session(), Clock::system())
    }

    pub(crate) fn create_with(
        path: &Path,
        me: Person,
        session: u64,
        clock: Clock,
    ) -> Result<Self, FolderError> {
        let folder = ProjectFolder::create(path, me.id)?;
        let mut editor = Self::empty(me.id, session, clock);
        editor.folder = Some(folder);
        editor.finish_creation(|mut editor| {
            editor.introduce(&me).map_err(FolderError::from_edit)?;
            Ok(editor)
        })
    }

    /// Finishes setting up an editor made by [`Self::create`]. On error, tries to remove the
    /// folder this attempt created. The callback must release the editor and its files on error.
    pub fn finish_creation<T, E>(self, finish: impl FnOnce(Self) -> Result<T, E>) -> Result<T, E> {
        let folder = self.folder().expect("newly created project folder");
        let rollback = folder.rollback_creation();
        let result = finish(self);
        if result.is_err() {
            rollback();
        }
        result
    }

    /// Opens a project with the alternative that was open last, and locks it until the editor
    /// is dropped. If that one cannot be opened, it opens Main.
    ///
    /// `me` is used if the folder does not say who works here, as when it came
    /// from another computer. Ask [`Self::me`] afterwards. The second value says
    /// what had to be repaired.
    pub fn open(path: &Path, me: Person) -> Result<(Self, Option<String>), FolderError> {
        Self::open_with(path, me, random_session(), Clock::system())
    }

    pub(crate) fn open_with(
        path: &Path,
        me: Person,
        session: u64,
        clock: Clock,
    ) -> Result<(Self, Option<String>), FolderError> {
        let (mut folder, opened) = ProjectFolder::open(path, me.id)?;
        let mut repaired = opened.repaired;
        let person = folder.local().person;
        let read = |log, open| Self::read(person, session, clock.clone(), log, open);
        let open = last_open(&opened.log);
        let mut editor = match read(opened.log, open) {
            Ok(editor) => editor,
            Err(error) => {
                let log = folder.read_again();
                let log = log.map_err(|error| FolderError::Io(path.to_owned(), error))?;
                folder.append_open(ChangeId::MAIN).ok();
                let main = read(log, ChangeId::MAIN).map_err(FolderError::from_edit)?;
                let name = main.alternatives.name(open);
                let instead = format!("Moss opened Main instead of “{name}”: {error}");
                repaired = Some(match repaired {
                    Some(text) => format!("{text}\n{instead}"),
                    None => instead,
                });
                main
            }
        };
        editor.folder = Some(folder);
        if editor.project.person(person).is_none() {
            let me = Person { id: person, ..me };
            editor.introduce(&me).map_err(FolderError::from_edit)?;
        }
        Ok((editor, repaired))
    }

    /// The project with this alternative open, as the log has it.
    pub(crate) fn read(
        me: PersonId,
        session: u64,
        clock: Clock,
        log: Vec<Logged>,
        open: ChangeId,
    ) -> Result<Self, EditError> {
        let mut editor = Self::empty(me, session, clock);
        let mut local_forks = HashSet::new();
        let changes = log.iter().filter_map(|logged| match logged {
            Logged::Change(change) => Some(change),
            Logged::Undo(UndoRecord::Fork(id)) => {
                local_forks.insert(*id);
                None
            }
            _ => None,
        });
        editor.alternatives = Alternatives::new(open, changes)?;
        let mut newest = None;
        let mut here = None;
        let mut told_at = 0;
        // As long as a parent had the same song, what I was told there I was told here, too. Not
        // after that: what was taken back or made again there can be missing here.
        let mut line = editor.alternatives.line();
        let mut undo_line = Vec::new();
        for &(id, _) in &line {
            undo_line.push(id);
            if !local_forks.contains(&id) {
                break;
            }
        }
        for logged in log {
            match logged {
                Logged::Here(session) => here = Some(session),
                Logged::Told(alternative, id) if line.contains(&(alternative, true)) => {
                    let all = &editor.alternatives;
                    let here = editor.history.place(id).map(|place| all.behind(place));
                    if let Some(told) = here.or_else(|| all.behind_closed(id)) {
                        editor.told_until(told);
                        told_at = editor.history.steps.len();
                    }
                }
                Logged::Going(alternative, going) if line.contains(&(alternative, true)) => {
                    editor.read_going(&going);
                }
                Logged::Undo(undo) => {
                    editor.remember_undo(undo);
                    if let UndoRecord::Skip(alternative, step) = undo
                        && undo_line.contains(&alternative)
                    {
                        editor.history.skip_undo(step);
                    }
                }
                Logged::Change(change) => {
                    newest = Some(change.id);
                    editor.alternatives.compare(&mut line, &change);
                    // A new alternative starts with its parent's Undo, then goes its own way.
                    if undo_line.len() > 1
                        && change.is_of_list()
                        && let Some(at) = undo_line.iter().position(|id| *id == change.id)
                    {
                        undo_line.truncate(at + 1);
                    }
                    editor.load(change);
                }
                Logged::Number(id, number) => {
                    // What comes from the server is written down together with its number.
                    // Not so in a copy of a project, whose numbers are from another server.
                    if newest.take() == Some(id) && Some(id.session) != here {
                        editor.arrived(id);
                    }
                    editor.number(id, number);
                }
                Logged::Left => {
                    newest = None;
                    editor.forget_numbers();
                    editor.has_left_server = true;
                }
                Logged::Told(..) | Logged::Going(..) | Logged::Open(_) => {}
            }
        }
        editor.alternatives.check()?;
        editor.look_again(told_at);
        editor.project = Project::of(&editor.document);
        Ok(editor)
    }

    /// Adds a change from the log. The project does not show it yet.
    fn load(&mut self, change: Change) {
        if !self.has(change.id) {
            self.add(change, &mut Vec::new());
        }
    }

    pub(crate) fn store_undo_skip(&mut self, step: ChangeId) -> Result<(), EditError> {
        if self.draft.is_some() {
            return Err(EditError::Impossible("finish what you are doing first"));
        }
        let undo = UndoRecord::Skip(self.alternatives.open, step);
        if let Some(folder) = &mut self.folder {
            folder.append_undo(undo).map_err(EditError::Disk)?;
        }
        self.remember_undo(undo);
        self.history.skip_undo(step);
        Ok(())
    }

    fn remember_undo(&mut self, undo: UndoRecord) {
        let after = self.history.steps.len() + self.alternatives.count();
        self.undo_log.push((after, undo));
    }

    /// Another alternative as it is now, without going there.
    pub(crate) fn look_into(&self, id: ChangeId) -> Result<Self, EditError> {
        let folder = self.folder.as_ref().ok_or(NOT_SAVED)?;
        let log = folder.read_again().map_err(EditError::Unreadable)?;
        Self::read(self.me, self.session, self.clock.clone(), log, id)
    }

    /// Reads another alternative without going there. This is what takes time, and what fails
    /// if something is wrong with it.
    pub fn read_alternative(&self, id: ChangeId) -> Result<ReadAlternative, EditError> {
        self.between_gestures()?;
        if !self.alternatives.is_there(id) {
            return Err(NOT_THERE);
        }
        let read = self.folder.as_ref().ok_or(NOT_SAVED)?.log_state();
        let editor = Box::new(self.look_into(id)?);
        Ok(ReadAlternative { id, editor, read })
    }

    /// Opens an alternative that was read, as if the project had been closed in between, with
    /// all that was done here until now. Anything in [`Self::take_dirty`] may be different
    /// after this. If it fails, nothing has changed.
    pub fn go_to(&mut self, there: ReadAlternative) -> Result<(), EditError> {
        self.between_gestures()?;
        let ReadAlternative { id, editor, read } = there;
        let is_current = self.saved()?.log_state() == read;
        let mut other = match is_current {
            true => *editor,
            false => self.look_into(id)?,
        };
        self.saved()?.append_open(id).map_err(EditError::Disk)?;

        let me = self.project.person(self.me).cloned();
        (other.objects, other.next_number) = (self.objects, self.next_number);
        other.combined_undo_limit = self.combined_undo_limit;
        other.knob_end = self.knob_end;
        other.frozen = std::mem::take(&mut self.frozen);
        let agent = self.agent.take();
        other.folder = self.folder.take();
        other.outgoing = std::mem::take(&mut self.outgoing);
        other.dirty = std::mem::take(&mut self.dirty);
        other.dirty.tracks.extend(self.project.tracks.keys());
        *self = other;
        self.everything_is_dirty();
        if let Some(me) = me.filter(|me| self.project.person(me.id).is_none()) {
            // Without it, the others do not see my name here. The next opening tries it again.
            self.introduce(&me).ok();
        }
        self.agent = agent;
        Ok(())
    }

    /// Whether the disk takes edits now. Leaves nothing there.
    pub fn check_disk(&mut self) -> Result<(), EditError> {
        self.saved()?.check_log().map_err(EditError::Disk)
    }

    /// Alternatives are not a part of a gesture.
    pub(crate) fn between_gestures(&self) -> Result<(), EditError> {
        match self.draft.is_none() && self.gesture.is_none() {
            true => Ok(()),
            false => Err(EditError::Impossible("finish what you are doing first")),
        }
    }

    fn saved(&mut self) -> Result<&mut ProjectFolder, EditError> {
        self.folder.as_mut().ok_or(NOT_SAVED)
    }

    /// Goes on in this alternative, which has just begun with what is here. So all that I have
    /// been told here is told there, too.
    pub(crate) fn go_on_in(&mut self, id: ChangeId) {
        if let Some(folder) = &mut self.folder {
            // If the disk refuses this, the former one is open after the next start.
            folder.append_open(id).ok();
        }
        self.alternatives.open = id;
        self.write_told();
    }

    /// Stores a change to the list of alternatives. It is made in Main, whatever is open.
    pub(crate) fn store_in_main(
        &mut self,
        change: &Change,
        begins_alternative: bool,
    ) -> Result<(), EditError> {
        if begins_alternative && !self.undo_log.is_empty() {
            self.saved()?
                .append_undo_fork(change)
                .map_err(EditError::Disk)?;
            self.remember_undo(UndoRecord::Fork(change.id));
        } else {
            self.saved()?
                .append(change, true)
                .map_err(EditError::Disk)?;
        }
        self.outgoing.push(change.clone());
        Ok(())
    }

    /// The project as it is now. Take it again after an edit; the reference does
    /// not live that long.
    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn me(&self) -> PersonId {
        self.me
    }

    pub fn folder(&self) -> Option<&ProjectFolder> {
        self.folder.as_ref()
    }

    pub fn folder_mut(&mut self) -> Option<&mut ProjectFolder> {
        self.folder.as_mut()
    }

    /// What may have changed since the last call, by any edit, undo or
    /// [`Self::receive`].
    pub fn take_dirty(&mut self) -> Dirty {
        std::mem::take(&mut self.dirty)
    }

    /// Server time minus the time of this computer. Changes are dated with it.
    pub fn set_clock_correction(&mut self, milliseconds: i64) {
        self.clock.correction_ms = milliseconds;
    }

    /// Makes the following edits on behalf of `agent`, until it is called with
    /// `None`. Cmd-Z of the person leaves them alone.
    pub fn set_agent(&mut self, agent: Option<Agent>) {
        self.agent = agent;
    }

    /// Tells the others the name and the colour of somebody who works here.
    pub fn introduce(&mut self, person: &Person) -> Result<(), EditError> {
        self.edit(ChangeKind::Automatic, "Introduce", |editor| {
            editor.put(person.id, Field::BIRTH, Birth::Person);
            editor.put(person.id, Field::NAME, person.name.as_str());
            editor.put(person.id, Field::COLOUR, person.colour.map(i64::from));
            Ok(())
        })
    }

    /// Keep the pass shown by each old MIDI loop, including pinned versions.
    /// Call between gestures so undoing an edit cannot undo these edges.
    pub fn save_loop_edges(&mut self) -> Result<(), EditError> {
        if self.project.open_loops.is_empty() || !self.can_edit_by_itself() {
            return Ok(());
        }
        self.edit(ChangeKind::Automatic, "MIDI Loop Lengths", |editor| {
            for (id, end) in editor.project.open_loops.clone() {
                editor.put(id, Field::RIGHT, end);
            }
            Ok(())
        })
    }

    /// Whether Moss can edit the open alternative by itself.
    pub(crate) fn can_edit_by_itself(&self) -> bool {
        self.alternatives.check().is_ok() && self.can_settle_elsewhere()
    }

    /// Whether automatic edits can be written to the project for a closed alternative.
    pub fn can_settle_elsewhere(&self) -> bool {
        self.between_gestures().is_ok()
            && self.agent.is_none()
            && !self.folder().is_some_and(ProjectFolder::is_read_only)
    }

    /// The project after these edits and what they would change. Nothing is saved or shared.
    pub fn preview(
        &mut self,
        edit: impl FnOnce(&mut Self) -> Result<(), EditError>,
    ) -> Result<(Project, Dirty), EditError> {
        self.settle();
        let marked = self.draft.as_ref().map(|draft| draft.dirty.clone());
        let before = (self.clock.clone(), self.objects, self.next_number);
        let mut after = None;
        let result = self.group("", |editor| {
            editor.keep_project();
            edit(editor)?;
            editor.settle();
            let dirty = editor.draft.as_ref().map(|draft| draft.dirty.clone());
            after = Some((editor.project.clone(), dirty.unwrap_or_default()));
            // This takes all of it back, as if it had failed.
            Err::<(), _>(EditError::Impossible("this was only tried"))
        });
        (self.clock, self.objects, self.next_number) = before;
        // An edit around this says only what it has changed itself.
        if let (Some(draft), Some(marked)) = (&mut self.draft, marked) {
            draft.dirty = marked;
        }
        match (after, result) {
            (Some(preview), _) => Ok(preview),
            (None, Err(error)) => Err(error),
            (None, Ok(())) => unreachable!("it always fails"),
        }
    }

    /// Several edits as one gesture: one step in the history, all or nothing.
    /// Inside, every edit sees the ones before it. Undo, redo, going back and
    /// saving are steps of their own and fail inside.
    pub fn group<R>(
        &mut self,
        label: &str,
        edits: impl FnOnce(&mut Self) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        self.edit(ChangeKind::Edit, label, edits)
    }

    /// The same for changes of plug-ins, which Cmd-Z leaves alone.
    pub fn group_for_plugins<R>(
        &mut self,
        label: &str,
        edits: impl FnOnce(&mut Self) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        self.edit(ChangeKind::Plugin, label, edits)
    }

    /// Limit an undo combining several steps to what the server can accept.
    /// A single old edit cannot be split up and must remain undoable.
    pub fn set_combined_undo_limit(&mut self, bytes: usize) {
        self.combined_undo_limit = Some(bytes);
    }

    /// Where the travel of a knob ends, from 0 to 1. Only its device knows that: a list can
    /// have room for more items than this version has.
    pub fn set_knob_end(&mut self, end: fn(&Slot, u16) -> f64) {
        self.knob_end = end;
    }

    /// How high its curve can go here, from 0 to 1.
    pub fn end_of(&self, of: Automated) -> f64 {
        match of {
            Automated::Knob(slot, id) => {
                let slot = self.project.slot(slot);
                slot.map_or(1.0, |slot| (self.knob_end)(slot, id))
            }
            _ => 1.0,
        }
    }

    /// The nearest value that somebody can choose for it here. A song can also have values
    /// that only a newer Moss knows. They stay as they are.
    pub fn limit(&self, of: Automated, value: f64) -> f64 {
        match of {
            Automated::Knob(..) => of.limit(value).min(self.end_of(of)),
            _ => of.limit(value),
        }
    }

    /// A [`group`](Self::group) that is refused if somebody else could not get it,
    /// or its undo, because it has more than `limit` bytes. That also holds while
    /// nobody shares the project, because it can be shared later.
    pub fn group_within<R>(
        &mut self,
        limit: usize,
        label: &str,
        edits: impl FnOnce(&mut Self) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        self.edit(ChangeKind::Edit, label, |editor| {
            let result = edits(editor)?;
            if let Some(draft) = &editor.draft {
                // `finish` can add the actions.
                if draft.size().max(draft.size_of_undo()) + draft.size_of_notes() > limit {
                    return Err(EditError::Impossible(
                        "this is too large to share as one change. Do it in several parts",
                    ));
                }
            }
            Ok(result)
        })
    }

    /// Within a [`group`](Self::group): what follows is the next action of an agent's
    /// request. The change remembers it for [`Self::undo_agent_actions`].
    pub fn begin_action(&mut self, name: &str) {
        if let Some(draft) = &mut self.draft {
            draft.actions.push((name.to_owned(), draft.before.len()));
        }
    }

    /// Within an undo that was done in a copy of the history, see `single_actions`: it takes
    /// back only these actions of the steps. All that it has written stays, also a value that
    /// is the same as before but comes from another action now.
    pub(crate) fn note_undone_actions(&mut self, actions: Vec<(ChangeId, Vec<usize>)>) {
        if let Some(draft) = &mut self.draft {
            draft.undone_actions = actions;
            draft.needs_compaction = false;
        }
    }

    /// Marks the state in the history, as Cmd-S does. Everything is on disk
    /// already; this also waits until the disk has really written it.
    pub fn save(&mut self) -> Result<(), EditError> {
        self.edit(ChangeKind::Save, "Save", |_| Ok(()))?;
        match &mut self.folder {
            Some(folder) => folder.flush().map_err(|error| match folder.has_lost() {
                true => EditError::Unreadable(error),
                false => EditError::Disk(error),
            }),
            None => Ok(()),
        }
    }

    /// Goes on in a new folder, with the whole history and all files. The old
    /// one stays as it is. The copy takes the new name in every alternative and is not shared.
    pub fn save_as(&mut self, path: &Path) -> Result<(), FolderError> {
        self.save_as_with(path, |_| Ok(()))
    }

    /// Opens resources for the copy before switching to it. An error leaves the editor here.
    pub fn save_as_with<T, E: From<FolderError>>(
        &mut self,
        path: &Path,
        prepare: impl FnOnce(&ProjectFolder) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut copy = self
            .prepare_copy(path)?
            .write(false, |folder| prepare(folder))?;
        self.keep_copy(&mut copy).map_err(Into::into)
    }

    pub fn prepare_copy(&mut self, path: &Path) -> Result<ProjectCopy, FolderError> {
        let failed = |error| FolderError::Io(path.to_owned(), io::Error::other(error));
        self.between_gestures().map_err(failed)?;
        let titles = match path.file_stem().and_then(|s| s.to_str()) {
            Some(name) => self.titles(name).map_err(failed)?,
            None => Vec::new(),
        };
        let all = self.alternatives.with(&self.history.steps);
        Ok(ProjectCopy {
            path: path.to_owned(),
            source: self
                .folder
                .as_ref()
                .map(|from| (from.files(), from.local().clone())),
            stamp: self.copy_stamp(),
            changes: all.map(|it| it.change.clone()).collect(),
            undo_log: self.undo_log.clone(),
            titles,
        })
    }

    fn copy_stamp(&self) -> CopyStamp {
        CopyStamp {
            folder: self.folder.as_ref().map(ProjectFolder::log_file_id),
            person: self.me,
            session: self.session,
            open: self.alternative(),
            changes: self.history.steps.len() + self.alternatives.count(),
            undo_records: self.undo_log.len(),
        }
    }

    pub fn copy_is_current<T>(&self, copy: &WrittenProject<T>) -> bool {
        self.between_gestures().is_ok() && self.copy_stamp() == copy.stamp
    }

    pub fn keep_copy<T>(&mut self, copy: &mut WrittenProject<T>) -> Result<T, FolderError> {
        let (folder, _) = copy.written.as_ref().expect("the copy is only kept once");
        let error = |why| FolderError::Io(folder.path().to_owned(), why);
        if !self.copy_is_current(copy) {
            return Err(error(io::Error::other(
                "The project changed while Moss was copying it. Choose Save As again.",
            )));
        }
        folder.check_copy().map_err(error)?;
        folder.check_copy_files(copy.files).map_err(error)?;
        if let Some(source) = &self.folder {
            let settings = source.local().settings();
            let (folder, _) = copy.parts_mut();
            if settings != folder.local().settings() {
                let path = folder.path().to_owned();
                folder
                    .update_local(|local| local.set_settings(settings))
                    .map_err(|why| FolderError::Io(path, why))?;
            }
        }
        let (folder, extra) = copy.written.take().unwrap();
        self.folder = Some(folder);
        let mut touched = Vec::new();
        for change in std::mem::take(&mut copy.titles) {
            self.add(change, &mut touched);
        }
        self.show(touched, false);
        self.forget_numbers();
        self.has_left_server = false;
        Ok(extra)
    }

    /// What gives a copy its name in each alternative. These are no edits, because they have to be
    /// in the copy before the disk is asked for it, and Cmd-Z should still undo the last edit.
    fn titles(&mut self, name: &str) -> Result<Vec<Change>, EditError> {
        // Nobody can read the name of one that is locked.
        let has_it = self.alternatives.check().is_ok() && self.project.name() == name;
        let all = self.alternatives.ids();
        let all = all.filter(|id| !has_it || *id != self.alternatives.open);
        let all: Vec<_> = all.collect();
        let changes = all.into_iter().map(|made_in| {
            let mut change = self.new_change(ChangeKind::Save, "Save As")?;
            change.writes.push(Write {
                object: ObjectId::PROJECT,
                field: Field::NAME,
                value: name.into(),
                origin: None,
            });
            change.finish(self.knows_until(), &self.document);
            Ok(match made_in {
                ChangeId::MAIN => change,
                _ => change.pack(made_in),
            })
        });
        changes.collect()
    }

    /// The project goes to another server, which numbers the whole history again. The
    /// folder stays the same. All changes are [`Self::unsent`] after this.
    ///
    /// If Moss stops before the new server has them, the project can go back to the old
    /// one: that knows the changes, and says their numbers again.
    pub fn leave_server(&mut self) -> Result<(), EditError> {
        assert!(self.draft.is_none(), "left the server within an edit");
        if let Some(folder) = &mut self.folder {
            // With the old numbers, Moss would think that the new server has everything.
            // So this has to be on the disk before the new invitation is.
            let written = folder.append_left().and_then(|()| folder.flush());
            written.map_err(EditError::Disk)?;
        }
        self.forget_numbers();
        self.has_left_server = true;
        Ok(())
    }

    fn forget_numbers(&mut self) {
        self.outgoing.clear();
        self.history.forget_numbers();
        self.alternatives.forget_numbers();
        self.former_seen = self.knows_until();
        self.seen = 0;
        self.ahead.clear();
    }

    // ---- sharing ---------------------------------------------------------

    /// Changes that were made here since the last call, to be sent. They are as others get
    /// them: what was made outside Main is packed, and says nothing of what it is. For that,
    /// ask the history.
    ///
    /// None as long as the disk has not got all of them. If the others had more than the log
    /// here, the next start could decide something else than they have got.
    pub fn take_outgoing(&mut self) -> Vec<Change> {
        match self.is_written() {
            true => std::mem::take(&mut self.outgoing),
            false => Vec::new(),
        }
    }

    /// The same, but they stay. Whoever sends these sends more than the disk has.
    pub fn outgoing(&self) -> &[Change] {
        &self.outgoing
    }

    /// Tries once more to write what the disk has refused, for whoever makes no other change
    /// here. If it refuses again, [`Self::is_written`] says so.
    pub fn write_waiting(&mut self) {
        if let Some(folder) = &mut self.folder {
            folder.write_waiting().ok();
        }
    }

    /// What [`Self::take_outgoing`] gives, for whoever leaves this folder for good, as
    /// [`Self::save_as`] does. First it does the same as [`Self::write_waiting`]. They stay,
    /// because Save As can fail.
    pub fn last_outgoing(&mut self) -> Vec<Change> {
        self.write_waiting();
        match self.is_written() {
            true => self.outgoing.clone(),
            false => Vec::new(),
        }
    }

    /// The same up to this one. It stays with all that came after it, so that the others get
    /// them in the same order. If it is gone already, all the rest came after it.
    pub fn take_outgoing_before(&mut self, change: ChangeId) -> Vec<Change> {
        let place = self.outgoing.iter().position(|it| it.id == change);
        // A take of nothing holds back what was there before it, also what the disk has refused.
        let place = place.filter(|_| self.is_written());
        self.outgoing.drain(..place.unwrap_or(0)).collect()
    }

    /// The last edit in there that sets the tempo of Main, the only alternative where people play
    /// together.
    pub fn outgoing_tempo(&self) -> Option<ChangeId> {
        let is_point = |value: &Value| {
            let of = Automated::Tempo;
            matches!(value, Value::Birth(Birth::Point { of: it, .. }) if *it == of)
        };
        let is_tempo = |(write, before): (&Write, &Option<Entry>)| match write.object {
            ObjectId::PROJECT => matches!(write.field, Field::BPM | Field::BEND),
            // Undo can have taken the point away.
            point => {
                is_point(self.document.value(point, Field::BIRTH))
                    || write.field == Field::BIRTH
                        && before.as_ref().is_some_and(|it| is_point(&it.value))
            }
        };
        let sets_tempo = |step: &Step| step.change.writes.iter().zip(&step.before).any(is_tempo);
        let mut edits = self.outgoing.iter().rev().map(|edit| edit.id);
        edits
            .find(|id| self.history.step(*id).is_some_and(sets_tempo))
            .filter(|_| self.alternative() == ChangeId::MAIN)
    }

    /// The same including this edit, for a start that needs the held tempo.
    pub fn take_outgoing_through(&mut self, change: ChangeId) -> Vec<Change> {
        let place = self.outgoing.iter().position(|it| it.id == change);
        let count = place.filter(|_| self.is_written()).map_or(0, |it| it + 1);
        self.outgoing.drain(..count).collect()
    }

    /// Whether all changes are in the log. If the disk has refused some, they are only here.
    pub fn is_written(&self) -> bool {
        self.folder.as_ref().is_none_or(ProjectFolder::is_written)
    }

    /// Changes without a number from the server, in the order in which they were
    /// made. Send these when a connection is there for the first time; they
    /// include those of [`Self::take_outgoing`], and are packed like these.
    ///
    /// Those that had a number on a server before come first, in the order of that server.
    /// Then each one gets the same number again, and what a change says about those that
    /// its author had seen is still right.
    pub fn unsent(&self) -> impl Iterator<Item = &Change> {
        let all = self.alternatives.with(&self.history.steps);
        let mut unsent: Vec<_> = all.filter(|it| it.number.is_none()).collect();
        unsent.sort_by_key(|it| it.former_number.unwrap_or(u64::MAX));
        unsent.into_iter().map(|it| it.change)
    }

    /// All changes up to this number of the server are here. Not simply the
    /// greatest number: the server may acknowledge a change of mine before it
    /// sends those that others made earlier, and these must still be asked for
    /// if the connection breaks in between.
    pub fn seen(&self) -> u64 {
        self.seen
    }

    /// Whether this copy has the whole song as it was on the server when somebody joined with it.
    /// The server numbers its introduction after all the changes that were there before it.
    pub fn has_joined(&self) -> bool {
        let first = self.alternatives.with(&self.history.steps).next();
        first.is_some_and(|it| {
            it.number.is_some_and(|number| number <= self.seen)
                || it
                    .former_number
                    .is_some_and(|number| number <= self.former_seen)
        })
    }

    /// What somebody who edits now has seen: what was here on the server before, too, even if
    /// the new one has not numbered it yet.
    pub(crate) fn knows_until(&self) -> u64 {
        self.seen.max(self.former_seen)
    }

    /// Whether others have this project, or will get it from the next server.
    pub(crate) fn is_shared(&self) -> bool {
        self.seen > 0 || self.has_left_server
    }

    /// The new server has not given back all the numbers from the one before. If somebody
    /// else gets one of them now, the rest of the history does not say any more who knew what.
    pub fn awaits_numbers(&self) -> bool {
        self.seen < self.former_seen
    }

    /// Adds changes of others, with the numbers that the server gave them. Those
    /// that are known already, such as one's own, only get their number.
    ///
    /// After an error, none of them has been added. Connect again with [`Self::seen`] to get
    /// them once more.
    pub fn receive(
        &mut self,
        changes: impl IntoIterator<Item = (u64, Change)>,
    ) -> Result<(), EditError> {
        assert!(self.draft.is_none(), "received a change within an edit");
        let changes: Vec<_> = changes.into_iter().collect();
        let mut new = HashSet::new();
        let is_new = |(_, change): &(u64, Change)| !self.has(change.id) && new.insert(change.id);
        let are_new: Vec<_> = changes.iter().map(is_new).collect();
        if let Some(folder) = &mut self.folder {
            let all = changes.iter().zip(&are_new);
            let all = all.map(|((number, change), is_new)| (*number, change, *is_new));
            folder.append_received(all).map_err(EditError::Disk)?;
        }
        let mut touched = Vec::new();
        let mut rebuild = false;
        for ((number, change), is_new) in changes.into_iter().zip(are_new) {
            let id = change.id;
            if is_new {
                rebuild |= self.add(change, &mut touched);
                self.arrived(id);
            }
            self.number(id, number);
        }
        self.show(touched, rebuild);
        Ok(())
    }

    /// Adds changes of mine that are older than the newest one.
    pub(crate) fn insert(&mut self, changes: Vec<Change>) -> Result<(), EditError> {
        let mut touched = Vec::new();
        let mut rebuild = false;
        let mut result = Ok(());
        for change in changes {
            let change = self.alternatives.pack(&change).map_or(change, |it| *it);
            if let Some(folder) = &mut self.folder
                && let Err(error) = folder.append(&change, true)
            {
                result = Err(EditError::Disk(error));
                break;
            }
            if let Some(records) = &mut self.records {
                records.push(Logged::Change(change.clone()));
            }
            self.outgoing.push(change.clone());
            rebuild |= self.add(change, &mut touched);
        }
        self.show(touched, rebuild);
        result
    }

    /// Lets the project show what has been merged.
    fn show(&mut self, touched: Vec<ObjectId>, rebuild: bool) {
        if rebuild {
            // A reused id can change its kind or parent. The winning birth
            // alone cannot tell refresh which old indexes to clear.
            self.dirty.tracks.extend(self.project.tracks.keys());
            self.project = Project::of(&self.document);
            self.everything_is_dirty();
        } else if !touched.is_empty() {
            let dirty = self.project.refresh(&self.document, touched);
            self.dirty.add(dirty);
        }
    }

    fn everything_is_dirty(&mut self) {
        self.dirty.tracks.extend(self.project.tracks.keys());
        self.dirty.tracks.insert(TrackId::OUTPUT);
        self.dirty.other = true;
        self.dirty.time = true;
    }

    /// The server has stored a change that was made here.
    pub fn acknowledged(&mut self, id: ChangeId, number: u64) -> Result<(), EditError> {
        if let Some(folder) = &mut self.folder {
            folder.append_number(id, number).map_err(EditError::Disk)?;
        }
        self.number(id, number);
        Ok(())
    }

    fn number(&mut self, id: ChangeId, number: u64) {
        let open = self.history.step(id).map(|it| it.former_number);
        let former = open.or_else(|| self.alternatives.closed(id).map(|it| it.former_number));
        if number <= self.former_seen && former.is_some_and(|it| it != Some(number)) {
            // Something else has got it, and nobody here has seen that before.
            self.former_seen = 0;
        }
        self.history.set_number(id, number);
        self.alternatives.set_number(id, number);
        self.looked.has_news = true;
        if number > self.seen {
            self.ahead.insert(number);
        }
        while self.ahead.remove(&(self.seen + 1)) {
            self.seen += 1;
        }
    }

    /// The change that was added last has come from the server.
    fn arrived(&mut self, id: ChangeId) {
        self.history.arrived(id);
        self.alternatives.arrived(id);
    }

    fn has(&self, id: ChangeId) -> bool {
        self.history.contains(id) || self.alternatives.closed(id).is_some()
    }

    /// Adds a change as it is stored and sent, to the open alternative if it belongs there.
    /// Otherwise like [`Self::merge`].
    pub(crate) fn add(&mut self, change: Change, touched: &mut Vec<ObjectId>) -> bool {
        if self.alternatives.open == ChangeId::MAIN && change.is_plain() {
            // Quicker, and all are like this in most songs.
            return self.merge(change, touched);
        }
        self.clock.see(change.id.time);
        let after = self.history.steps.len();
        let Some((change, packed)) = self.alternatives.sort_in(change, after) else {
            return false;
        };
        let rebuild = self.merge(change, touched);
        if let Some(step) = self.history.steps.last_mut() {
            step.packed = packed;
        }
        rebuild
    }

    /// Adds a change that exists already, without showing it yet.
    /// Returns whether a conflicting birth requires rebuilding the project.
    pub(crate) fn merge(&mut self, change: Change, touched: &mut Vec<ObjectId>) -> bool {
        let mut rebuild = false;
        self.clock.see(change.id.time);
        let is_mine = change.author.person == self.me;
        let mut before = Vec::new();
        for write in &change.writes {
            if is_mine {
                let entry = self.document.entry(write.object, write.field);
                before.push(entry.cloned());
            }
            rebuild |= self.document.merge_write(change.id, write, touched);
        }
        self.history.push(Step::new(change, before), self.me);
        rebuild
    }

    // ---- making a change -------------------------------------------------

    pub(crate) fn edit<R>(
        &mut self,
        kind: ChangeKind,
        label: &str,
        edit: impl FnOnce(&mut Self) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        let is_whole = self.draft.is_none();
        let is_own_step = matches!(
            kind,
            ChangeKind::Undo(_) | ChangeKind::Redo(_) | ChangeKind::GoBack(_) | ChangeKind::Save
        );
        if !is_whole && is_own_step {
            return Err(EditError::Impossible(
                "undo, going back and saving cannot be a part of another edit",
            ));
        }
        if is_whole {
            self.alternatives.check()?;
            self.draft = Some(Draft {
                change: self.new_change(kind, label)?,
                before: Vec::new(),
                stale: Vec::new(),
                needs_compaction: false,
                too_large: None,
                repeats: BTreeMap::new(),
                dirty: Dirty::default(),
                original: None,
                actions: Vec::new(),
                undone_actions: Vec::new(),
                packing: self.alternatives.packing(),
                frozen: BTreeMap::new(),
            });
        }
        let draft = self.draft.as_ref().expect("an edit has a draft");
        let (start, marked, actions) = (
            draft.before.len(),
            draft.change.rest.len(),
            draft.actions.len(),
        );
        let mut result = edit(self);
        let mut edited = BTreeSet::new();
        if is_whole && result.is_ok() {
            self.settle();
            match self.check_frozen() {
                Ok(tracks) => edited = tracks,
                Err(error) => result = Err(error),
            }
        }
        if result.is_err() {
            if let Some(draft) = &mut self.draft {
                draft.change.rest.truncate(marked);
                draft.actions.truncate(actions);
            }
            self.withdraw(start, is_whole);
            if is_whole {
                self.draft = None;
            }
            return result;
        }
        self.settle();
        if is_whole {
            self.finish()?;
            self.note_edited(edited);
        }
        result
    }

    pub(crate) fn new_change(
        &mut self,
        kind: ChangeKind,
        label: &str,
    ) -> Result<Change, EditError> {
        // A later time would make the log unreadable from this edit on.
        if self.clock.last >= crate::change::LATEST {
            return Err(EditError::Impossible(
                "the project clock has reached its limit. Restore a backup from before the invalid timestamp",
            ));
        }
        let id = ChangeId {
            time: self.clock.next(),
            session: self.session,
        };
        let author = Author {
            person: self.me,
            agent: self.agent.clone(),
        };
        let mut change = Change::new(id, author, kind, label);
        change.seen = self.knows_until();
        Ok(change)
    }

    pub(crate) fn note_mix(&mut self, edit: crate::change::MixEdit) {
        self.note_mixes(&[edit]);
    }

    pub(crate) fn note_mixes(&mut self, edits: &[crate::change::MixEdit]) {
        if let Some(draft) = &mut self.draft {
            draft.change.note_mix(edits);
        }
    }

    /// A musician can put a real point at the excluded end of a cut.
    /// Only an unedited guard of this ride may go with it.
    pub fn is_automation_guard(
        &self,
        point: &crate::Point,
        range: &std::ops::Range<crate::Ticks>,
    ) -> bool {
        if point.tick != range.start - 1 && point.tick != range.end {
            return false;
        }
        let Some(record) = self.document.record(point.id.0) else {
            return false;
        };
        let Some(Birth::Point { of, tick, value }) = record.birth() else {
            return false;
        };
        if *tick != point.tick || *value != point.value {
            return false;
        }
        let id = record.created();
        let change = self.history.step(id).map(|s| &s.change).or_else(|| {
            self.draft
                .as_ref()
                .map(|d| &d.change)
                .filter(|c| c.id == id)
        });
        // The line that a ride cuts goes on from its last guard with a bend.
        let bend = (point.id.0, Field::LINE_BEND);
        change.is_some_and(|c| {
            let made = c.writes.iter().rfind(|w| (w.object, w.field) == bend);
            let made = made.map_or(&Value::Unset, |w| &w.value);
            made == self.document.value(bend.0, bend.1)
                && c.mix_edits().any(|edit| {
                    matches!(edit, crate::change::MixEdit::Ride(target, span)
                if target == *of && span == *range)
                })
        })
    }

    /// Inside the placement group, distinguish a repeatable bounce from
    /// a live recording. Two prints of the same source would play twice.
    pub fn note_bounce_source(&mut self, source: impl Into<ObjectId>) {
        self.note_mix(crate::change::MixEdit::Print(source.into()));
    }

    /// Writes a value as part of the edit that is being made. A modulation is always written as
    /// a whole: of two people who change one at the same time, one has it their way.
    pub(crate) fn put(
        &mut self,
        object: impl Into<ObjectId>,
        field: Field,
        value: impl Into<Value>,
    ) {
        let (object, value) = (object.into(), value.into());
        if *self.document.value(object, field) != value {
            self.put_from(object, field, value, None);
            for field in field.rest_of_modulation() {
                let value = self.document.value(object, field).clone();
                self.put_again(object, field, value);
            }
        }
    }

    /// Writes a value even if it is there already, so that it wins over older ones that have
    /// not come yet.
    pub(crate) fn put_again(&mut self, object: ObjectId, field: Field, value: Value) {
        let now = self.draft.as_ref().map(|draft| draft.change.id);
        self.put_from(object, field, value, now);
    }

    /// Says that the computer has only repeated the value that it has just put here, and which
    /// edit has given it first. It does not count if the value was there already.
    pub(crate) fn note_repeated(&mut self, object: ObjectId, field: Field, first: ChangeId) {
        if let Some(draft) = &mut self.draft {
            draft.repeats.insert((object, field), first);
        }
    }

    /// Writes a value that `origin` wrote first.
    ///
    /// What a change has written that the clock does not follow stays for good. A write that loses
    /// against it here loses in every copy, so none is made. Otherwise Moss would write it down
    /// again in each moment, for example the ends of loops.
    pub(crate) fn put_from(
        &mut self,
        object: ObjectId,
        field: Field,
        value: Value,
        origin: Option<ChangeId>,
    ) {
        let draft = self.draft.as_mut().expect("only edits write");
        let before = self.document.entry(object, field).cloned();
        let entry = Entry {
            value: value.clone(),
            stamp: draft.change.id,
            origin: origin.unwrap_or(draft.change.id),
        };
        if !self.document.write(object, field, entry) {
            let is_late = before.is_some_and(|it| it.stamp.time > Clock::END);
            debug_assert!(is_late, "the clock is never behind what was seen");
            return;
        }
        // put skips equal values. Undo can also restore an origin, and
        // a second write to a field may cancel the first one.
        draft.needs_compaction |= origin.is_some()
            || before
                .as_ref()
                .is_some_and(|entry| entry.stamp == draft.change.id);
        draft.repeats.remove(&(object, field));
        draft.before.push(before);
        draft.stale.push(object);
        draft.change.writes.push(Write {
            object,
            field,
            value,
            origin,
        });
    }

    /// Whether the edit that is being made has written something of this object.
    pub(crate) fn has_just_written(&self, object: ObjectId) -> bool {
        let writes = self.draft.iter().flat_map(|draft| &draft.change.writes);
        writes.into_iter().any(|write| write.object == object)
    }

    pub(crate) fn label_of_draft(&self) -> &str {
        let draft = self.draft.as_ref();
        draft.map_or("", |draft| &draft.change.label)
    }

    pub(crate) fn is_undoing(&self, id: ChangeId) -> bool {
        let kind = self.draft.as_ref().map(|draft| &draft.change.kind);
        matches!(kind, Some(ChangeKind::Undo(ids)) if ids.contains(&id))
    }

    pub(crate) fn session(&self) -> u64 {
        self.session
    }

    /// Whether what is made next is later than this one, which is here.
    pub(crate) fn is_followed(&self, id: ChangeId) -> bool {
        id.time <= self.clock.last
    }

    /// A fresh ID in this editing session.
    pub fn new_id(&mut self) -> ObjectId {
        self.next_number += 1;
        ObjectId {
            session: self.objects,
            number: self.next_number,
        }
    }

    /// Lets the project show what has been written so far.
    pub(crate) fn settle(&mut self) {
        self.note_frozen();
        let Some(draft) = &mut self.draft else { return };
        if !draft.stale.is_empty() {
            let stale = std::mem::take(&mut draft.stale);
            draft.dirty.add(self.project.refresh(&self.document, stale));
        }
    }

    /// Takes back what was written after the first `start` writes.
    fn withdraw(&mut self, start: usize, is_whole: bool) {
        self.note_frozen();
        let Some(draft) = &mut self.draft else { return };
        if draft.before.len() == start {
            return;
        }
        let writes = draft.change.writes.drain(start..);
        let undone: Vec<_> = writes.zip(draft.before.drain(start..)).collect();
        for (write, before) in undone.into_iter().rev() {
            self.document.restore(write.object, write.field, before);
        }
        draft.stale.clear();
        // A nested edit leaves the snapshot for the group that owns it.
        let original = match start {
            0 if is_whole => draft.original.take(),
            0 => draft.original.clone(),
            _ => None,
        };
        self.project = original.map_or_else(|| Project::of(&self.document), Arc::unwrap_or_clone);
    }

    /// The project as it is now. Inside a group, call this before the first write to keep
    /// the same snapshot for rollback.
    pub fn keep_project(&mut self) -> Arc<Project> {
        let project = Arc::new(self.project.clone());
        if let Some(draft) = &mut self.draft
            && draft.before.is_empty()
        {
            draft.original = Some(project.clone());
        }
        project
    }

    fn compact(&mut self, draft: &mut Draft) {
        let writes = draft.change.writes.drain(..).zip(draft.before.drain(..));
        let (writes, same) = compacted(draft.change.id, writes);
        let mut restored = Vec::new();
        for (write, before) in same {
            self.document.restore(write.object, write.field, before);
            restored.push(write.object);
        }
        // The original writer can decide which route wins a circle.
        if !restored.is_empty() {
            draft
                .dirty
                .add(self.project.refresh(&self.document, restored));
        }
        (draft.change.writes, draft.before) = writes.into_iter().unzip();
    }

    /// `kind` is that of the change as it was made.
    fn store_change(&mut self, kind: &ChangeKind, change: &Change) -> Result<(), EditError> {
        if let Some(limit) = self.combined_undo_limit
            && let ChangeKind::Undo(ids) = kind
            && ids.len() > 1
            && change.to_bytes().len() > limit
        {
            return Err(EditError::Impossible(
                "This undo is too large to share. Undo fewer steps at a time.",
            ));
        }
        let news = self.news_to_keep();
        if let Some(folder) = &mut self.folder {
            let written = folder.append_with_note(change, news);
            written.map_err(EditError::Disk)?;
        }
        if let Some(records) = &mut self.records {
            records.push(Logged::Change(change.clone()));
            records.extend(news.map(|(open, last)| Logged::Told(open, last)));
        }
        Ok(())
    }

    /// Writes the notes of `sources` in steps of their own, and then the rest as the step that
    /// was meant. Until that is there, nothing shows them. So it can also fail in between.
    fn finish_in_parts(
        &mut self,
        mut draft: Draft,
        sources: &BTreeSet<ObjectId>,
    ) -> Result<(), EditError> {
        let events = draft.change.writes.iter().filter_map(|w| match w.value {
            Value::Birth(Birth::Note { source, .. } | Birth::Control { source, .. }) => {
                sources.contains(&source.0).then_some(w.object)
            }
            _ => None,
        });
        let music: HashSet<_> = events.chain(sources.iter().copied()).collect();
        let is_music = |write: &Write| music.contains(&write.object);
        // If the last step would still be too large, keep the gesture in one piece.
        let writes = std::mem::take(&mut draft.change.writes);
        let before = std::mem::take(&mut draft.before);
        for (write, old) in writes.iter().zip(&before).filter(|(w, _)| !is_music(w)) {
            draft.change.writes.push(write.clone());
            draft.before.push(old.clone());
        }
        if draft.is_large() {
            draft.change.writes = writes;
            draft.before = before;
            return self.finish_whole(draft, Vec::new());
        }
        for (write, before) in writes.iter().zip(before) {
            self.document.restore(write.object, write.field, before);
        }
        self.project = Project::of(&self.document);
        let change = draft.change;
        let mut writes: Vec<_> = writes.into_iter().filter(is_music).collect();
        let write = |editor: &mut Self, writes: &[Write]| {
            for w in writes {
                editor.put_from(w.object, w.field, w.value.clone(), w.origin);
            }
        };
        let prepare = |editor: &mut Self, part: &[Write]| {
            editor.edit(ChangeKind::Automatic, PREPARE_TAKES, |editor| {
                if let Some(draft) = &mut editor.draft {
                    draft.change.prepare_takes();
                }
                write(editor, part);
                Ok(())
            })
        };
        // Undo of one part must never separate a note from its hold.
        writes.sort_by_key(|w| w.object);
        let (mut start, mut end) = (0, 0);
        for object in writes.chunk_by(|a, b| a.object == b.object) {
            if end - start + object.len() > WRITES_IN_A_PART {
                prepare(self, &writes[start..end])?;
                start = end;
            }
            end += object.len();
        }
        prepare(self, &writes[start..])?;
        self.edit(change.kind, &change.label, |editor| {
            write(editor, &change.writes);
            if let Some(draft) = &mut editor.draft {
                draft.change.rest = change.rest;
            }
            Ok(())
        })
    }

    /// The whole gesture must fit, including its undo and redo.
    pub(crate) fn require_one_change(&mut self, message: &'static str) {
        if let Some(draft) = &mut self.draft {
            draft.too_large = Some(message);
        }
    }

    fn finish(&mut self) -> Result<(), EditError> {
        let Some(mut draft) = self.draft.take() else {
            return Ok(());
        };
        let actions = draft.writes_of_actions();
        if draft.needs_compaction {
            self.compact(&mut draft);
        }
        if let Some(message) = draft.too_large {
            if draft.exceeds(LIMIT) || draft.size_of_redo() > LIMIT {
                self.draft = Some(draft);
                self.withdraw(0, true);
                self.draft = None;
                return Err(EditError::Impossible(message));
            }
        } else if draft.change.kind == ChangeKind::Edit && self.agent.is_none() {
            // An agent's request is one step, or refused, see `group_within`.
            let sources = draft.sources_to_prepare();
            if !sources.is_empty() && draft.is_large() {
                return self.finish_in_parts(draft, &sources);
            }
        }
        self.finish_whole(draft, actions)
    }

    fn finish_whole(
        &mut self,
        draft: Draft,
        actions: Vec<(String, Vec<Write>)>,
    ) -> Result<(), EditError> {
        let Draft {
            mut change,
            repeats,
            before,
            dirty,
            undone_actions,
            ..
        } = draft;
        // Even a create-then-delete task needs a durable undo receipt.
        if change.is_empty()
            && !matches!(change.kind, ChangeKind::Save | ChangeKind::Kept(_))
            && !(change.author.agent.is_some()
                && matches!(change.kind, ChangeKind::Undo(_) | ChangeKind::Redo(_)))
        {
            return Ok(());
        }
        let mut repeated = BTreeMap::<_, Vec<_>>::new();
        for key in change.writes.iter().map(|w| (w.object, w.field)) {
            if let Some(first) = repeats.get(&key) {
                repeated.entry(*first).or_default().push(key);
            }
        }
        if !repeated.is_empty() {
            let repeated = repeated.into_iter().collect();
            change.note(&crate::change::MixEdit::Repeats(repeated));
        }
        change.finish(self.knows_until(), &self.document);
        if self.rebuilds(&change, &before) {
            change.look_after();
        }
        if !actions.is_empty() {
            change.note_actions(actions);
        }
        if !undone_actions.is_empty() {
            change.note_undone_actions(undone_actions);
        }

        let packed = self.alternatives.pack(&change);
        let stored = packed.as_deref().unwrap_or(&change).clone();
        if let Err(error) = self.store_change(&change.kind, &stored) {
            for (write, before) in change.writes.iter().zip(before) {
                self.document.restore(write.object, write.field, before);
            }
            self.project = Project::of(&self.document);
            return Err(error);
        }
        self.dirty.add(dirty);
        self.outgoing.push(stored);
        let step = Step {
            packed,
            ..Step::new(change, before)
        };
        self.history.push(step, self.me);
        Ok(())
    }
}
