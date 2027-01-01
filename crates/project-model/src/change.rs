//! One gesture of one person, as it is stored and sent.

#[cfg(test)]
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt;
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::alternatives::ListEdit;
use crate::change_table::Entry;
use crate::{ChangeId, Field, ObjectId, PersonId, Value};

/// A gesture: everything that it wrote, and who made it. It is the unit of undo,
/// of the history and of sharing, and never changes once it is made.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// Also the time stamp of everything that it wrote.
    pub id: ChangeId,
    pub author: Author,
    pub kind: ChangeKind,
    /// For the history, in plain words.
    pub label: String,
    /// The last change of the shared project, as the server counts them, that
    /// the author had seen. So it is known what was done at the same time.
    pub seen: u64,
    pub(crate) writes: Vec<Write>,
    format: u8,
    /// What was appended after 0.2.3, which keeps it and passes it on. The first byte is
    /// [`LOOKED_AFTER`] or [`NOT_LOOKED_AFTER`], see [`Change::is_looked_after`].
    pub(crate) rest: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Author {
    pub person: PersonId,
    /// Set if an agent did it on behalf of the person.
    pub agent: Option<Agent>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agent {
    /// Several changes for one request have the same number.
    pub task: u64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// An edit that Cmd-Z undoes.
    Edit,
    /// Volume, pan and mute of a track. Cmd-Z leaves these and the next alone
    /// unless asked.
    Mixer,
    Plugin,
    /// With the changes that it took back.
    Undo(Vec<ChangeId>),
    /// With the undo that it took back.
    Redo(ChangeId),
    /// The project became again what it was after that change.
    GoBack(ChangeId),
    /// Nothing changed; "Revert to" lists these.
    Save,
    /// Written by the computer, not by a person: a finished render.
    Automatic,
    /// Nothing changed. The first of these changes and the others were made at the same
    /// time and do not fit together, but all of them stay.
    Kept(Vec<ChangeId>),
    /// From a newer version.
    Other(u8, Vec<ChangeId>),
}

/// One value of one object.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Write {
    pub object: ObjectId,
    pub field: Field,
    pub value: Value,
    /// The change that first wrote this value, if it was another one. Undo puts
    /// an older value back, and it must still count as that older change's.
    pub origin: Option<ChangeId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeError {
    /// The format has changed so much that this version cannot read it.
    TooNew,
    Damaged,
}

impl fmt::Display for ChangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooNew => {
                "this project was edited with a newer version of Moss; update Moss to open it"
            }
            Self::Damaged => "a change of the project is damaged",
        })
    }
}

impl std::error::Error for ChangeError {}

const LOOKED_AFTER: u8 = 1;
/// Only there if something follows.
const NOT_LOOKED_AFTER: u8 = 0;

/// Values of a step, by the edit that has given them first.
pub(crate) type Repeats = Vec<(ChangeId, Vec<(ObjectId, Field)>)>;

// The guards of a ride lie outside what was written. A print can have any
// name and looks just like a recording. Keep the intent after the wire
// record, where 0.2.3 preserves it without having to interpret it.
#[derive(Serialize, Deserialize)]
pub(crate) enum MixEdit {
    Ride(crate::Automated, std::ops::Range<crate::Ticks>),
    Print(ObjectId),
    /// Not about the mix: the actions of an agent's request. Always the last one, see
    /// [`Change::note`].
    Actions(ActionNotes),
    /// Which actions of these steps an undo has taken back, from 0.
    UndoneActions(Vec<(ChangeId, Vec<usize>)>),
    /// Not about the mix: what a computer has only done again because of others, of the values
    /// that can hide a recording. See `Change::repeats`.
    Repeats(Repeats),
    /// Not about the mix: the alternative in which a change was made, and that change as
    /// bytes. See [`Change::pack`].
    Packed(ChangeId, Vec<u8>),
    /// Not about the mix, either: who has changed the list of alternatives, and how.
    List(PersonId, ListEdit),
}

/// The actions of a request, by what they have written.
#[derive(Serialize, Deserialize)]
pub(crate) struct ActionNotes {
    /// The name of each, such as "add_region", and what later ones have written over or put
    /// back. The change itself has only the last value of each field.
    actions: Vec<(String, Vec<Replaced>)>,
    /// Which action has made the next so many writes of the change, one after the other.
    owners: Vec<(usize, usize)>,
}

/// As [`WireWrite`].
#[derive(Serialize, Deserialize)]
pub(crate) struct Replaced {
    object: ObjectId,
    field: Field,
    value: Vec<u8>,
    origin: Option<ChangeId>,
}

/// One action of a request, see [`Change::actions`].
#[derive(Debug, PartialEq)]
pub(crate) struct Action {
    pub name: String,
    /// The places of its writes in the change.
    places: Vec<usize>,
    replaced: Vec<Write>,
}

impl Action {
    /// What it has written, as if it had been a change of its own. That is the change it
    /// belongs to.
    pub fn writes<'a>(&'a self, change: &'a Change) -> impl Iterator<Item = &'a Write> {
        let own = self.places.iter().map(|place| &change.writes[*place]);
        own.chain(&self.replaced)
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty() && self.replaced.is_empty()
    }
}

/// More than an action can add to a change, besides its name and what was written over.
pub(crate) const ACTION_BYTES: usize = 32;
/// And more than each value adds that was written over, besides itself.
pub(crate) const REPLACED_BYTES: usize = 16;

impl Change {
    pub(crate) fn note_mix(&mut self, edits: &[MixEdit]) {
        if !edits.is_empty() {
            self.look_after();
            self.notes(edits);
        }
    }

    /// This does not say that the change is looked after. A reader stops at the first entry
    /// that it does not know, so what 0.2.8 knows comes first, and the actions last.
    pub(crate) fn note(&mut self, edit: &MixEdit) {
        self.notes(std::slice::from_ref(edit));
    }

    /// The edits have one kind.
    pub(crate) fn notes(&mut self, edits: &[MixEdit]) {
        if edits.is_empty() {
            return;
        }
        if self.rest.is_empty() {
            self.rest.push(NOT_LOOKED_AFTER);
        }
        let rank = |edit: &MixEdit| match edit {
            MixEdit::Ride(..) | MixEdit::Print(_) => 0,
            // Nothing else is in the same change.
            MixEdit::Packed(..) | MixEdit::List(..) => 0,
            MixEdit::Repeats(_) => 1,
            MixEdit::UndoneActions(_) => 2,
            MixEdit::Actions(_) => 3,
        };
        let inserting = rank(&edits[0]);
        let mut rest = &self.rest[1..];
        while let Ok((other, tail)) = postcard::take_from_bytes(rest) {
            if rank(&other) > inserting {
                break;
            }
            rest = tail;
        }
        let at = self.rest.len() - rest.len();
        let bytes = edits.iter().flat_map(|edit| {
            postcard::to_allocvec(edit).expect("MixEdit contains only names, numbers and bytes")
        });
        self.rest.splice(at..at, bytes);
    }

    pub(crate) fn mix_edits(&self) -> impl Iterator<Item = MixEdit> + '_ {
        let mut rest = match self.rest.split_first() {
            Some((&(LOOKED_AFTER | NOT_LOOKED_AFTER), rest)) => rest,
            _ => &[],
        };
        std::iter::from_fn(move || {
            let (edit, tail) = postcard::take_from_bytes(rest).ok()?;
            rest = tail;
            Some(edit)
        })
    }

    /// The name of each action of a request, and all that it has written.
    pub(crate) fn note_actions(&mut self, actions: Vec<(String, Vec<Write>)>) {
        let key = |write: &Write| (write.object, write.field);
        let all = actions.iter().enumerate();
        // The last one that has written a value.
        let last: HashMap<_, _> = all
            .flat_map(|(i, (_, writes))| writes.iter().map(move |write| (key(write), i)))
            .collect();
        let mut owners: Vec<(usize, usize)> = Vec::new();
        for write in &self.writes {
            let of = last.get(&key(write)).copied();
            let of = of.unwrap_or(actions.len().saturating_sub(1));
            match owners.last_mut() {
                Some((owner, count)) if *owner == of => *count += 1,
                _ => owners.push((of, 1)),
            }
        }
        let there: HashSet<_> = self.writes.iter().map(key).collect();
        let actions = actions.into_iter().enumerate().map(|(i, (name, writes))| {
            let is_replaced = |w: &Write| last.get(&key(w)) != Some(&i) || !there.contains(&key(w));
            let replaced = writes.into_iter().filter(is_replaced).map(|w| Replaced {
                object: w.object,
                field: w.field,
                value: w.value.append_to(Vec::new()),
                origin: w.origin,
            });
            (name, replaced.collect())
        });
        let actions = actions.collect();
        self.note(&MixEdit::Actions(ActionNotes { actions, owners }));
    }

    /// The actions of an agent's request in their order. Empty for all other changes and
    /// those of older versions.
    pub(crate) fn actions(&self) -> Vec<Action> {
        let notes = self.mix_edits().find_map(|edit| match edit {
            MixEdit::Actions(notes) => Some(notes),
            _ => None,
        });
        let Some(ActionNotes { actions, owners }) = notes else {
            return Vec::new();
        };
        let mut origins = actions.iter().flat_map(|(_, r)| r).filter_map(|r| r.origin);
        if origins.any(|id| id.time > LATEST) {
            return Vec::new();
        }
        let actions = actions.into_iter().map(|(name, replaced)| {
            let replaced = replaced.into_iter().map(|w| Write {
                object: w.object,
                field: w.field,
                value: Value::from_bytes(&w.value),
                origin: w.origin,
            });
            Action {
                name,
                places: Vec::new(),
                replaced: replaced.collect(),
            }
        });
        let mut actions: Vec<_> = actions.collect();
        let Some(last) = actions.len().checked_sub(1) else {
            return actions;
        };
        let owners = owners
            .into_iter()
            .flat_map(|(of, count)| std::iter::repeat_n(of, count));
        // Each write belongs to one of them, also if the numbers are damaged.
        let owners = owners.chain(std::iter::repeat(last));
        for (place, of) in (0..self.writes.len()).zip(owners) {
            actions[of.min(last)].places.push(place);
        }
        actions
    }

    pub(crate) fn note_undone_actions(&mut self, actions: Vec<(ChangeId, Vec<usize>)>) {
        self.note(&MixEdit::UndoneActions(actions));
    }

    /// The steps of which an undo has taken back only some actions, or the last ones that
    /// were left, and which. All others it has taken back as a whole.
    pub(crate) fn undone_actions(&self) -> Vec<(ChangeId, Vec<usize>)> {
        let undone = self.mix_edits().find_map(|edit| match edit {
            MixEdit::UndoneActions(undone) => Some(undone),
            _ => None,
        });
        undone.unwrap_or_default()
    }
}

const ORIGINAL: u8 = 1;
const EXTENDED: u8 = 2;
const PLUGINS: u8 = 3;
const MIDI_TAKES: u8 = 4;
/// A region on the main track of a Summing Stack, which an older Moss would hide.
const STACK_REGIONS: u8 = 5;
/// An older Moss stops at a change with a greater number. See [`newest_format`].
pub const NEWEST_FORMAT: u8 = MIDI_TAKES;

#[cfg(not(test))]
static OFFERS_STACK_REGIONS: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
thread_local! {
    static OFFERS_STACK_REGIONS: Cell<bool> = const { Cell::new(false) };
}

/// Offers regions on the main track of a Summing Stack. They are hidden until every part of
/// Moss can play, show and record them. Without this, Moss stops at them as an older one does.
pub fn offer_stack_regions() {
    #[cfg(not(test))]
    OFFERS_STACK_REGIONS.store(true, Ordering::Relaxed);
    #[cfg(test)]
    OFFERS_STACK_REGIONS.set(true);
}

pub(crate) fn offers_stack_regions() -> bool {
    #[cfg(not(test))]
    let offered = OFFERS_STACK_REGIONS.load(Ordering::Relaxed);
    #[cfg(test)]
    let offered = OFFERS_STACK_REGIONS.get();
    offered
}

/// The newest format of a change that this Moss reads.
pub fn newest_format() -> u8 {
    match offers_stack_regions() {
        true => STACK_REGIONS,
        false => NEWEST_FORMAT,
    }
}

impl Value {
    pub(crate) fn needs_format_three(&self) -> bool {
        use crate::{ControlKind, PluginKey, project::value::Birth};
        match self {
            Self::Birth(Birth::Slot(device)) => {
                matches!(device.plugin_key(), Some(PluginKey::Other(_)))
            }
            Self::Birth(Birth::Control {
                kind:
                    ControlKind::Parameter {
                        plugin: PluginKey::Other(_),
                        ..
                    },
                ..
            }) => true,
            _ => false,
        }
    }
}

impl Write {
    /// What the table has if this write of a change wins.
    pub fn entry(&self, change: ChangeId) -> Entry {
        Entry {
            value: self.value.clone(),
            stamp: change,
            origin: self.origin.unwrap_or(change),
        }
    }

    pub(crate) fn deletes(&self) -> bool {
        self.field == Field::DELETED && self.value == Value::Flag(true)
    }

    // 0.2.1 keeps unknown bytes but can edit a comp as one recording, or
    // replace an instrument it cannot see. Stop it at the first such gesture,
    // on disk and in a live session. Ordinary edits still travel both ways.
    fn fits_original(&self) -> bool {
        use crate::project::value::Birth;
        use crate::{ControlKind, TrackId, TrackKind};

        // A held note or pedal needs no new format. An older player can still play each part.
        if self.object == TrackId::OUTPUT.into()
            || !matches!(self.field.0, 0..=3 | 10..=11 | 20..=24 | 30..=33 | 40..=49 | 56..=57 | 60..=64)
        {
            return false;
        }
        match &self.value {
            Value::Birth(Birth::Slot(device)) => {
                matches!(device.plugin_key(), Some(crate::PluginKey::Vst3(_)))
            }
            Value::Birth(birth) => matches!(
                birth,
                Birth::Track(TrackKind::Instrument | TrackKind::Audio)
                    | Birth::Midi { .. }
                    | Birth::Recording(_)
                    | Birth::Clip
                    | Birth::Note { .. }
                    | Birth::Control {
                        kind: ControlKind::Controller(_)
                            | ControlKind::PitchBend
                            | ControlKind::Pressure,
                        ..
                    }
                    | Birth::Version(_)
                    | Birth::Person
                    | Birth::FlexMarker { .. }
            ),
            Value::Strip(track, _) => *track != TrackId::OUTPUT,
            Value::Integer(mode) if self.field == Field::FLEX => (-2..=2).contains(mode),
            Value::Unset
            | Value::Flag(_)
            | Value::Integer(_)
            | Value::Number(_)
            | Value::Text(_)
            | Value::Object(_)
            | Value::File(_)
            | Value::Signature(..)
            | Value::Placement(_)
            | Value::Loop(_) => true,
            _ => false,
        }
    }
}

/// Later times are refused: the clock must be able to go on counting from them.
pub(crate) const LATEST: u64 = 1 << 62;

#[derive(Serialize, Deserialize)]
struct Wire<'a> {
    id: ChangeId,
    person: PersonId,
    agent: Option<Agent>,
    kind: u8,
    about: Vec<ChangeId>,
    label: &'a str,
    seen: u64,
    #[serde(borrow)]
    writes: Vec<WireWrite<'a>>,
}

#[derive(Serialize, Deserialize)]
struct WireWrite<'a> {
    object: ObjectId,
    field: Field,
    /// With its length, so that an unknown one can be skipped and kept.
    value: &'a [u8],
    origin: Option<ChangeId>,
}

impl ChangeKind {
    fn to_wire(&self) -> (u8, Vec<ChangeId>) {
        match self {
            Self::Edit => (0, Vec::new()),
            Self::Mixer => (1, Vec::new()),
            Self::Plugin => (2, Vec::new()),
            Self::Undo(changes) => (3, changes.clone()),
            Self::Redo(change) => (4, vec![*change]),
            Self::GoBack(change) => (5, vec![*change]),
            Self::Save => (6, Vec::new()),
            Self::Automatic => (7, Vec::new()),
            Self::Kept(changes) => (8, changes.clone()),
            Self::Other(kind, about) => (*kind, about.clone()),
        }
    }

    fn from_wire(kind: u8, about: Vec<ChangeId>) -> Self {
        match (kind, about.as_slice()) {
            (0, []) => Self::Edit,
            (1, []) => Self::Mixer,
            (2, []) => Self::Plugin,
            (3, _) => Self::Undo(about),
            (4, [change]) => Self::Redo(*change),
            (5, [change]) => Self::GoBack(*change),
            (6, []) => Self::Save,
            (7, []) => Self::Automatic,
            (8, _) => Self::Kept(about),
            _ => Self::Other(kind, about),
        }
    }
}

impl Change {
    pub(crate) fn new(id: ChangeId, author: Author, kind: ChangeKind, label: &str) -> Self {
        Self {
            id,
            author,
            kind,
            label: label.to_owned(),
            seen: 0,
            writes: Vec::new(),
            format: ORIGINAL,
            rest: Vec::new(),
        }
    }

    /// An older reader must stop at the first part of a large edit. With only a part of
    /// it, going back would delete that for everybody. No other automatic step may ever get
    /// this format, because [`Self::prepares_takes`] knows them by it.
    pub(crate) fn prepare_takes(&mut self) {
        self.format = MIDI_TAKES;
    }

    /// Whether it only holds notes that a later step shows. An automatic step with this
    /// format and without a take is nothing else.
    pub(crate) fn prepares_takes(&self) -> bool {
        self.kind == ChangeKind::Automatic
            && self.format == MIDI_TAKES
            && self.writes.iter().all(|w| w.field != Field::NOTES)
    }

    // Decide once when the author finishes the gesture. Forwarding a change
    // must never raise or lower the version chosen by another writer. `prepare_takes` can have
    // chosen a higher one already.
    pub(crate) fn finish(&mut self, seen: u64, document: &crate::Document) {
        use crate::{TrackKind, project::value::Birth};

        self.seen = seen;
        // A take of notes cannot be restored without an earlier write of NOTES.
        // Older readers must stop there, before they can edit away the other takes.
        if self.writes.iter().any(|w| w.field == Field::NOTES) {
            self.format = MIDI_TAKES;
        } else if self.writes.iter().any(|w| {
            // Undo and history restore a birth by clearing its deletion flag.
            w.field == Field::PLUGIN_BUILD
                || w.value.needs_format_three()
                || w.field == Field::DELETED
                    && !w.deletes()
                    && document.value(w.object, Field::BIRTH).needs_format_three()
        }) {
            self.format = self.format.max(PLUGINS);
        } else if !self.writes.iter().all(Write::fits_original) {
            self.format = self.format.max(EXTENDED);
        }
        let is_on_a_bus = |write: &Write| {
            let Value::Placement(place) = &write.value else {
                return false;
            };
            let birth = document.value(place.track.0, Field::BIRTH);
            matches!(birth, Value::Birth(Birth::Track(TrackKind::Bus)))
        };
        if self.writes.iter().any(is_on_a_bus) {
            self.format = STACK_REGIONS;
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        // A section move may update tens of thousands of points. Store
        // their encoded values together instead of allocating per point.
        let mut values = Vec::new();
        let mut ranges = Vec::with_capacity(self.writes.len());
        for write in &self.writes {
            let start = values.len();
            values = write.value.append_to(values);
            ranges.push(start..values.len());
        }
        let (kind, about) = self.kind.to_wire();
        let wire = Wire {
            id: self.id,
            person: self.author.person,
            agent: self.author.agent.clone(),
            kind,
            about,
            label: &self.label,
            seen: self.seen,
            writes: self
                .writes
                .iter()
                .zip(ranges)
                .map(|(write, range)| WireWrite {
                    object: write.object,
                    field: write.field,
                    value: &values[range],
                    origin: write.origin,
                })
                .collect(),
        };
        let mut bytes = postcard::to_extend(&wire, vec![self.format])
            .expect("changes have no types that postcard lacks");
        bytes.extend_from_slice(&self.rest);
        bytes
    }

    /// No less than the length of [`Self::to_bytes`], but quick to know.
    pub(crate) fn size_at_most(&self) -> usize {
        // An id, or the length of something, has up to 20 bytes.
        let (_, about) = self.kind.to_wire();
        let agent = self.author.agent.as_ref();
        let name = agent.map_or(0, |agent| agent.name.len());
        let writes = self.writes.iter().map(|w| 60 + w.value.size_at_most());
        200 + name + self.label.len() + 20 * about.len() + writes.sum::<usize>() + self.rest.len()
    }

    /// Whether it writes nothing, and is something of which every Moss makes nothing.
    pub(crate) fn does_nothing(&self) -> bool {
        self.writes.is_empty() && self.kind == ChangeKind::Automatic && self.format == ORIGINAL
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ChangeError> {
        let (&format, bytes) = bytes.split_first().ok_or(ChangeError::Damaged)?;
        if !(ORIGINAL..=newest_format()).contains(&format) {
            return Err(ChangeError::TooNew);
        }
        let (wire, rest) =
            postcard::take_from_bytes::<Wire>(bytes).map_err(|_| ChangeError::Damaged)?;
        let mut ids = [wire.id]
            .into_iter()
            .chain(wire.writes.iter().filter_map(|write| write.origin));
        if ids.any(|id| id.time > LATEST) {
            return Err(ChangeError::Damaged);
        }
        Ok(Self {
            id: wire.id,
            format,
            author: Author {
                person: wire.person,
                agent: wire.agent,
            },
            kind: ChangeKind::from_wire(wire.kind, wire.about),
            label: wire.label.to_owned(),
            seen: wire.seen,
            writes: (wire.writes.into_iter())
                .map(|write| Write {
                    object: write.object,
                    field: write.field,
                    value: Value::from_bytes(write.value),
                    origin: write.origin,
                })
                .collect(),
            rest: rest.into(),
        })
    }

    pub(crate) fn look_after(&mut self) {
        match self.rest.first_mut() {
            Some(first) => *first = LOOKED_AFTER,
            None => self.rest.push(LOOKED_AFTER),
        }
    }

    /// As if an older Moss had made it.
    #[cfg(test)]
    pub(crate) fn forget_looking_after(&mut self) {
        self.rest.clear();
    }

    /// Whether its author's Moss takes it back if it does not fit together with what
    /// somebody else did at the same time. Versions up to 0.2.3 do not.
    pub(crate) fn is_looked_after(&self) -> bool {
        self.rest.first() == Some(&LOOKED_AFTER)
    }

    /// How many values it wrote.
    pub fn len(&self) -> usize {
        self.writes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.writes.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change() -> Change {
        let id = |time: u64| ChangeId {
            time: time << 16,
            session: 9,
        };
        let author = Author {
            person: PersonId::from_raw(4),
            agent: Some(Agent {
                task: 3,
                name: "Claude".into(),
            }),
        };
        let kind = ChangeKind::Undo(vec![id(1), id(2)]);
        Change {
            seen: 12,
            writes: vec![
                Write {
                    object: ObjectId::from_raw(77 << 64 | 1),
                    field: Field::NAME,
                    value: "副歌".into(),
                    origin: Some(id(1)),
                },
                Write {
                    object: ObjectId::PROJECT,
                    field: Field::BPM,
                    value: 93.5.into(),
                    origin: None,
                },
            ],
            ..Change::new(id(3), author, kind, "Undo Rename Region")
        }
    }

    #[derive(Debug, Deserialize, PartialEq)]
    enum Old {
        Ride(crate::Automated, std::ops::Range<crate::Ticks>),
        Print(ObjectId),
    }

    fn read_in_0_2_8(change: &Change) -> Vec<Old> {
        let mut rest = change.rest.strip_prefix(&[1]).unwrap_or_default();
        let mut edits = Vec::new();
        while let Ok((edit, tail)) = postcard::take_from_bytes(rest) {
            edits.push(edit);
            rest = tail;
        }
        edits
    }

    #[test]
    fn repeating_a_value_does_not_change_who_looks_after_it() {
        let mut c = change();
        let id = ChangeId {
            time: 5,
            session: 6,
        };
        let part = ObjectId::from_raw(7 << 64 | 8);
        let repeats = vec![(id, vec![(part, Field::RIGHT)])];
        let before = c.to_bytes();
        c.note(&MixEdit::Repeats(repeats.clone()));
        assert_eq!(&c.to_bytes()[before.len()..], [0, 4, 1, 5, 6, 1, 7, 8, 42]);
        assert!(!c.is_looked_after());
        assert!(read_in_0_2_8(&c).is_empty());
        for first in [0, 1] {
            if first == 1 {
                c.look_after();
            }
            let read = Change::from_bytes(&c.to_bytes()).unwrap();
            assert_eq!(read, c);
            assert_eq!(read.rest[0], first);
            assert_eq!(read.is_looked_after(), first == 1);
            assert!(matches!(read.mix_edits().next(), Some(MixEdit::Repeats(r)) if r == repeats));
        }
    }

    #[test]
    fn an_older_moss_reads_the_mix_up_to_the_first_unknown_entry() {
        let mut c = change();
        let tempo = crate::Automated::Tempo;
        c.note_mix(&[MixEdit::Ride(tempo, 2..4)]);
        for tag in [5, 6] {
            let mut bytes = c.to_bytes();
            bytes.extend([tag, 0, 0]);
            let read = Change::from_bytes(&bytes).unwrap();
            assert_eq!(read.to_bytes(), bytes);
            let mut edits = read.mix_edits();
            assert!(matches!(edits.next(), Some(MixEdit::Ride(t, r)) if t == tempo && r == (2..4)));
            assert!(edits.next().is_none());
            assert_eq!(read_in_0_2_8(&read), [Old::Ride(tempo, 2..4)]);
            let mut more = read.clone();
            more.note(&MixEdit::Repeats(Vec::new()));
            assert!(more.rest.ends_with(&[4, 0, tag, 0, 0]));
        }
        let source = ObjectId::from_raw(7);
        c.note_mix(&[MixEdit::Print(source)]);
        let key = (source, Field::SOURCE);
        c.note(&MixEdit::Repeats(vec![(c.id, vec![key])]));
        assert!(c.is_looked_after());
        assert_eq!(
            read_in_0_2_8(&c),
            [Old::Ride(tempo, 2..4), Old::Print(source)]
        );
    }

    #[test]
    fn the_bytes_of_actions_and_of_their_undo_stay_the_same() {
        let mut c = change();
        c.note_actions(vec![("a".into(), c.writes.clone())]);
        assert_eq!(c.rest, [0, 2, 1, 1, b'a', 0, 1, 0, 2]);
        let mut c = change();
        c.note_undone_actions(vec![(
            ChangeId {
                time: 5,
                session: 6,
            },
            vec![0, 2],
        )]);
        assert_eq!(c.rest, [0, 3, 1, 5, 6, 2, 0, 2]);
    }

    #[test]
    fn noting_rides_together_preserves_the_bytes() {
        let mut c = change();
        c.note_mix(&[MixEdit::Print(ObjectId::from_raw(7))]);
        c.note_actions(vec![("move_regions".into(), c.writes.clone())]);
        let mut separate = c.clone();
        let rides = [30..40, 10..20].map(|span| MixEdit::Ride(crate::Automated::Tempo, span));
        for ride in &rides {
            separate.note(ride);
        }
        c.note_mix(&rides);
        assert_eq!(c.to_bytes(), separate.to_bytes());
    }

    #[test]
    fn the_mix_comes_first_and_the_actions_last_in_any_order() {
        let tempo = crate::Automated::Tempo;
        let source = ObjectId::from_raw(7);
        let id = change().id;
        let marks = vec![(id, vec![(source, Field::RIGHT)])];
        let undone = vec![(id, vec![1])];
        let entries = [
            MixEdit::Ride(tempo, 2..4),
            MixEdit::Print(source),
            MixEdit::Repeats(marks.clone()),
            MixEdit::UndoneActions(undone.clone()),
            MixEdit::Actions(ActionNotes {
                actions: vec![("a".into(), vec![])],
                owners: vec![(0, 2)],
            }),
        ];
        let bytes = entries
            .each_ref()
            .map(|e| postcard::to_allocvec(e).unwrap());
        let check = |c: Change, order: &[usize], looked: bool| {
            let sent = c.to_bytes();
            let read = Change::from_bytes(&sent).unwrap();
            assert_eq!(read, c);
            assert_eq!(read.to_bytes(), sent);
            assert_eq!(read.is_looked_after(), looked);
            let got = read.mix_edits().map(|e| postcard::to_allocvec(&e).unwrap());
            assert!(got.eq(order.iter().map(|i| bytes[*i].clone())));
            let old = order.iter().take_while(|&&i| looked && i < 2);
            let old = old.map(|i| match i {
                0 => Old::Ride(tempo, 2..4),
                _ => Old::Print(source),
            });
            assert!(read_in_0_2_8(&read).into_iter().eq(old));
            assert_eq!(read.undone_actions(), undone);
            let actions = read.actions();
            assert_eq!(actions.len(), 1);
            assert_eq!(actions[0].name, "a");
            assert!(actions[0].writes(&read).eq(&read.writes));
        };
        for mut n in 0..120 {
            let mut order = [0, 1, 2, 3, 4];
            for i in (1..order.len()).rev() {
                order.swap(i, n % (i + 1));
                n /= i + 1;
            }
            // Another writer may have put them in any order.
            for looked in [false, true] {
                let mut c = change();
                c.rest.push(u8::from(looked));
                for i in order {
                    c.rest.extend(&bytes[i]);
                }
                check(c, &order, looked);
            }
            let mut expected = order;
            expected.sort_by_key(|i| (*i).max(1));
            for at in 0..=6 {
                let mut c = change();
                for (place, i) in order.into_iter().enumerate() {
                    if at == place {
                        c.look_after();
                    }
                    c.note(&entries[i]);
                }
                if at == 5 {
                    c.look_after();
                }
                check(c, &expected, at <= 5);
            }
        }
    }

    #[test]
    fn an_edit_can_have_both_marks_and_actions() {
        let first = change().id;
        let mut e = crate::Editor::empty(change().author.person, 9, crate::Clock::fixed(1_000_000));
        e.group("Tempo", |e| {
            e.begin_action("tempo");
            e.put(ObjectId::PROJECT, Field::BPM, 95.0);
            e.note_repeated(ObjectId::PROJECT, Field::BPM, first);
            Ok(())
        })
        .unwrap();
        let c = e.unsent().last().unwrap();
        assert_eq!(c.actions()[0].name, "tempo");
        let mut edits = c.mix_edits();
        assert!(
            matches!(edits.next(), Some(MixEdit::Repeats(r)) if r == [(first, vec![(ObjectId::PROJECT, Field::BPM)])])
        );
        assert!(matches!(edits.next(), Some(MixEdit::Actions(_))));
        assert!(edits.next().is_none());
    }

    #[test]
    fn a_change_survives_a_round_trip() {
        let change = change();
        assert_eq!(Change::from_bytes(&change.to_bytes()), Ok(change));
    }

    /// The bytes of a change that this version wrote on the day the format was
    /// made. If this fails, projects of users can no longer be read.
    #[test]
    fn a_change_from_the_first_day_can_be_read() {
        let bytes: Vec<u8> = (0..FIRST_DAY.len() / 2)
            .map(|i| u8::from_str_radix(&FIRST_DAY[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        assert_eq!(Change::from_bytes(&bytes), Ok(change()));
        assert_eq!(change().to_bytes(), bytes, "the format has changed");
    }

    const FIRST_DAY: &str = "\
        0180800c090004010306436c617564650302808004098080080912556e646f2052656e61\
        6d6520526567696f6e0c024d0102080406e589afe6ad8c018080040900000a0903000000\
        000060574000\
        ";

    /// An action can write again what an earlier one wrote. Moss 0.2.8 reads the ride before
    /// the actions and does not look after a change because of them.
    #[test]
    fn a_change_remembers_what_each_action_wrote() {
        let mut change = change();
        let [name, bpm] = [0, 1].map(|i| change.writes[i].clone());
        let with = |write: &Write, value: Value| Write {
            value,
            ..write.clone()
        };
        let pan = Write {
            field: Field::PAN,
            ..bpm.clone()
        };
        // The pan is in the end what it was before, so the change does not have it.
        let slow = with(&bpm, 60.0.into());
        let expected = [
            ("rename", vec![name.clone(), pan.clone()]),
            ("nothing", vec![]),
            ("tempo", vec![slow]),
            ("all", vec![with(&pan, Value::Unset), bpm.clone()]),
        ];
        let named = expected
            .iter()
            .map(|(n, writes)| ((*n).to_owned(), writes.clone()));
        change.note_actions(named.collect());
        assert!(!change.is_looked_after());
        let read = Change::from_bytes(&change.to_bytes()).unwrap();
        assert_eq!(read, change);
        for (action, (name, wrote)) in read.actions().iter().zip(&expected) {
            assert_eq!(action.name, *name);
            let writes: Vec<_> = action.writes(&read).cloned().collect();
            assert_eq!(writes.len(), wrote.len());
            assert!(
                wrote.iter().all(|w| writes.contains(w)),
                "{name}: {writes:?}"
            );
        }
        assert_eq!(read.actions().len(), expected.len());

        let mut ride = self::change();
        ride.note_mix(&[MixEdit::Ride(crate::Automated::Tempo, 0..9)]);
        ride.note_actions(vec![
            ("ride".to_owned(), vec![name]),
            ("tempo".to_owned(), vec![bpm]),
        ]);
        assert!(ride.is_looked_after());
        assert!(matches!(ride.mix_edits().next(), Some(MixEdit::Ride(..))));
        let count = |change: &Change| -> Vec<_> {
            let actions = change.actions();
            actions.iter().map(|a| a.writes(change).count()).collect()
        };
        assert_eq!(count(&ride), [1, 1]);
        // What a damaged one says about writes that are not there does no harm.
        ride.writes.truncate(1);
        assert_eq!(count(&ride), [1, 0]);
        assert!(self::change().actions().is_empty());

        let mut undo = self::change();
        let undone = vec![(undo.id, vec![0, 2])];
        undo.note_undone_actions(undone.clone());
        undo.look_after();
        let read = Change::from_bytes(&undo.to_bytes()).unwrap();
        assert!(read.is_looked_after() && read.actions().is_empty());
        assert_eq!(read.undone_actions(), undone);
        assert!(self::change().undone_actions().is_empty());
    }

    #[test]
    fn what_a_newer_version_added_is_passed_on() {
        let mut newer = change();
        newer.kind = ChangeKind::Other(99, vec![newer.id]);
        newer.writes[0].field = Field(40_000);
        newer.writes[1].value = Value::Raw(vec![250, 1, 2].into());
        let mut bytes = newer.to_bytes();
        bytes.extend([7, 7, 7]);

        for format in [ORIGINAL, EXTENDED, PLUGINS, MIDI_TAKES] {
            bytes[0] = format;
            let read = Change::from_bytes(&bytes).unwrap();
            assert_eq!(read.kind, newer.kind);
            assert_eq!(read.writes, newer.writes);
            assert_eq!(read.to_bytes(), bytes);
        }
    }

    #[test]
    fn a_reader_before_keys_and_chords_can_forward_them_unchanged() {
        use crate::project::value::Birth;

        let mut change = change();
        change.writes.clear();
        let chord = crate::Chord::parse("F#m7b5/C").unwrap();
        let birth = Birth::Chord {
            start: 0,
            length: 100,
            chord,
            author: change.author.person,
        };
        let id = ObjectId::from_raw(9);
        for (object, field, value, tag) in [
            (
                ObjectId::signature_at(0),
                Field::KEY_SIGNATURE,
                Value::Key(crate::KeySignature::default()),
                16,
            ),
            (id, Field::BIRTH, Value::Birth(birth), 11),
            (id, Field::CHORD, Value::Chord(chord), 17),
        ] {
            let bytes = value.to_bytes();
            assert_eq!(bytes[0], tag);
            if tag == 11 {
                assert_eq!(bytes[1], 23);
            }
            change.writes.push(Write {
                object,
                field,
                value,
                origin: None,
            });
        }
        change.finish(1, &crate::Document::default());
        let bytes = change.to_bytes();
        assert_eq!(bytes[0], EXTENDED);
        let mut old = change.clone();
        for write in &mut old.writes {
            write.value = Value::Raw(write.value.to_bytes().into());
        }
        assert_eq!(old.to_bytes(), bytes);
        assert_eq!(Change::from_bytes(&old.to_bytes()).unwrap(), change);
    }

    /// Two branches have added to the format at the same time. Their numbers must stay
    /// apart, or one would read what the other one means something else with.
    #[test]
    fn the_numbers_in_files_stay_as_they_are() {
        assert_eq!(ChangeKind::Kept(Vec::new()).to_wire().0, 8);
        let fields = [
            (Field::SIGNATURE, 11),
            (Field::KEY_SIGNATURE, 12),
            (Field::CHORD, 13),
            (Field::TAKE, 53),
            (Field::MADE_FOR, 54),
            (Field::NOTES, 55),
            (Field::HOLD_FROM, 56),
            (Field::HOLD_TO, 57),
        ];
        for (field, number) in fields {
            assert_eq!(field.0, number);
        }
        // "From here on nobody has chosen a key" is a value that 0.2.3 can read.
        assert_eq!(Value::Flag(false).to_bytes(), [1, 0]);
    }

    #[test]
    fn damaged_bytes_are_an_error() {
        let good = change().to_bytes();
        for length in 0..good.len() {
            assert!(Change::from_bytes(&good[..length]).is_err(), "{length}");
        }
        let mut newer = good.clone();
        newer[0] = NEWEST_FORMAT + 1;
        assert_eq!(Change::from_bytes(&newer), Err(ChangeError::TooNew));

        // A clock at the end of time would stop all others.
        let mut late = change();
        late.id.time = u64::MAX;
        assert_eq!(
            Change::from_bytes(&late.to_bytes()),
            Err(ChangeError::Damaged)
        );
    }

    #[test]
    fn change_bytes_stay_compatible() {
        let expected = [
            "0180800c090004010306436c617564650302808004098080080912556e646f2052656e616d6520526567696f6e0c014d01001a0b010001010101010101010101010101010101015001560131000180800409",
            "0280800c090004010306436c617564650302808004098080080912556e646f2052656e616d6520526567696f6e0c014d01001a0b010301010101010101010101010101010101015001560131000180800409",
            "0280800c090004010306436c617564650302808004098080080912556e646f2052656e616d6520526567696f6e0c014d0100070b0101010245510180800409",
        ];

        use crate::{BuiltIn, Device, Plugin, project::value::Birth};
        let p = Plugin {
            format: crate::PluginFormat::Vst3,
            id: String::new(),
            class_id: [1; 16],
            name: "P".into(),
            vendor: "V".into(),
            version: "1".into(),
            is_instrument: false,
        };
        for (device, expected) in [
            Device::Plugin(p.clone()),
            Device::Plugin(crate::Plugin {
                format: crate::PluginFormat::AudioUnit,
                ..p
            }),
            Device::BuiltIn(BuiltIn {
                effect: 1,
                name: "EQ".into(),
            }),
        ]
        .into_iter()
        .zip(expected)
        {
            let mut c = change();
            c.writes.truncate(1);
            c.writes[0].field = Field::BIRTH;
            c.writes[0].value = Value::Birth(Birth::Slot(Box::new(device)));
            c.finish(12, &crate::Document::default());
            let bytes: Vec<_> = (0..expected.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&expected[i..i + 2], 16).unwrap())
                .collect();
            assert_eq!(c.to_bytes(), bytes);
            assert_eq!(Change::from_bytes(&bytes).unwrap(), c);
        }
    }
}
