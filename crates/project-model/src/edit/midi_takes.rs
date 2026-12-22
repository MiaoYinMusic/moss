//! Takes of notes. Each is a whole source: notes cannot be put together from parts of
//! takes, as recordings can. What takes of both kinds have in common is in `takes.rs`.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::check_kind;
use super::clips::{A_LITTLE, in_source_time};
use crate::project::takes::folder_of;
use crate::project::value::Birth;
use crate::{
    Bpm, ChangeId, ChangeKind, Choice, Clip, ClipId, Control, ControlKind, EditError, Editor,
    Field, NewControl, NewNote, Note, ObjectId, PersonId, Placement, Project, Source, SourceId,
    SourceKind, Take, TakeFolderId, TakeId, Ticks, TimeSignature, TrackId, TrackKind, Value,
};

/// What recorded notes do where a region is already, as in Logic's setting Overlapping Track
/// Recordings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverlappingMidi {
    /// They become a take of the region that they overlap, one for each pass of the cycle.
    TakeFolder,
    /// They go into that region, to the notes that are there.
    #[default]
    Merge,
}

impl OverlappingMidi {
    pub const ALL: [Self; 2] = [Self::TakeFolder, Self::Merge];

    /// In menus.
    pub fn label(self) -> &'static str {
        match self {
            Self::TakeFolder => "Take Folder",
            Self::Merge => "Merge",
        }
    }

    /// In files and for agents.
    pub fn name(self) -> &'static str {
        match self {
            Self::TakeFolder => "take_folder",
            Self::Merge => "merge",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|it| it.name() == name)
    }
}

/// Notes that were recorded in one go, as from one jump of the cycle to the next one. All
/// times are of the project.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewMidiTake {
    /// A pass of controllers alone when others have notes. Later takes skip it.
    pub alternative: bool,
    /// It takes the place of what a region has between these times.
    pub start: Ticks,
    pub end: Ticks,
    pub notes: Vec<NewNote>,
    pub controls: Vec<NewControl>,
    /// Indices of notes struck in an earlier region.
    pub continued: BTreeSet<usize>,
    /// Indices of controller values repeated at a region edge.
    pub held: BTreeSet<usize>,
}

/// A take of notes as it is when somebody copies its region.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedMidiTake {
    take: Take,
    source: Source,
    notes: Arc<Vec<Note>>,
    controls: Arc<Vec<Control>>,
}

impl Project {
    /// The takes of a region of notes, for [`Editor::paste_midi_takes`]. Empty if it has none.
    pub fn saved_midi_takes(&self, clip: &Clip) -> Vec<SavedMidiTake> {
        let folder = self.takes_of(clip);
        let folder = folder.filter(|folder| folder.kind == TrackKind::Instrument);
        let takes = folder.into_iter().flat_map(|folder| &folder.takes);
        let takes = takes.filter_map(|take| {
            Some(SavedMidiTake {
                take: take.clone(),
                source: self.source(take.source)?.clone(),
                notes: self.notes(take.source),
                controls: self.controls(take.source),
            })
        });
        takes.collect()
    }
}

/// The copies that one edit has made. What shared notes or takes goes on sharing them.
#[derive(Default)]
pub struct NoteCopies {
    pub(super) sources: BTreeMap<SourceId, SourceId>,
    folders: BTreeMap<TakeFolderId, TakeFolderId>,
    takes: BTreeMap<TakeId, TakeId>,
}

/// Whether something begins at `edge` or later. Who plays a note a little before a time
/// means that time.
pub fn begins_behind(start: Ticks, end: Ticks, edge: Ticks) -> bool {
    start >= edge || (end > edge && edge - start <= A_LITTLE)
}

/// What is left of a region whose part between two times was recorded again, in time of its
/// source.
#[derive(Default)]
struct Rest {
    notes: Vec<(NewNote, bool)>,
    /// Those before the new ones, and those behind them. The order counts at the same tick.
    before: Vec<(NewControl, bool)>,
    behind: Vec<(NewControl, bool)>,
}

impl Rest {
    fn around(before: &NewMidiTake, take: &NewMidiTake) -> Self {
        let (from, to) = (take.start, take.end);
        let goes_on = to < before.end;
        let controls = &before.controls;
        let new = &take.controls;
        let last = take.notes.iter().map(|note| note.start).max();
        let mut rest = Self::default();
        for (i, note) in before.notes.iter().enumerate() {
            // A late stop can leave the downbeat to the old take, unless it was played again.
            let stays = note.start >= to
                || goes_on
                    && begins_behind(note.start, note.start + note.length, to)
                    && last.is_none_or(|at| at < note.start.saturating_sub(A_LITTLE));
            let length = match begins_behind(note.start, note.start + note.length, from) {
                _ if stays => note.length,
                true => continue,
                false => (note.start + note.length).min(from) - note.start,
            };
            let crosses = |edge| note.start < edge && edge < note.start + length;
            let held =
                before.continued.contains(&i) || crosses(before.start) || crosses(before.end);
            rest.notes.push((NewNote { length, ..*note }, held));
        }
        // Plug-in automation is no part of what the hands have played. It is heard during a
        // recording, so every take has it.
        let is_automation = |c: &NewControl| matches!(c.kind, ControlKind::Parameter { .. });
        // Only the last value before each edge can be held over it.
        let mut held = before.held.clone();
        for edge in [before.start, before.end] {
            let mut last = BTreeMap::new();
            for (i, c) in controls
                .iter()
                .enumerate()
                .filter(|(_, c)| c.kind.is_held() && c.tick < edge)
            {
                last.insert(c.kind, i);
            }
            held.extend(last.into_values().filter(|&i| controls[i].amount != 0.));
        }
        let marked = controls
            .iter()
            .enumerate()
            .map(|(i, c)| (*c, held.contains(&i)));
        rest.before.extend(
            marked
                .clone()
                .filter(|(c, _)| c.tick < from || (is_automation(c) && c.tick < to)),
        );

        let (mut then, mut now) = (BTreeMap::new(), BTreeMap::new());
        for c in controls.iter().filter(|c| c.tick < to && !is_automation(c)) {
            then.insert(c.kind, c.amount);
            if c.tick < from {
                now.insert(c.kind, c.amount);
            }
        }
        for (kind, amount) in &mut now {
            let is_new = new.iter().any(|c| c.kind == *kind && c.tick <= from);
            if kind.is_held() && *amount != 0. && !is_new {
                *amount = 0.;
                rest.before.push((
                    NewControl {
                        tick: from,
                        kind: *kind,
                        amount: 0.,
                    },
                    false,
                ));
            }
        }
        now.extend(new.iter().map(|c| (c.kind, c.amount)));
        if goes_on {
            // It goes on as it did, whatever the new part has left behind.
            let changed = then.into_iter().filter(|(kind, amount)| {
                let now = now.get(kind).copied();
                now != Some(*amount) && (now.is_some() || *amount != 0.)
            });
            rest.behind.extend(changed.map(|(kind, amount)| {
                (
                    NewControl {
                        tick: to,
                        kind,
                        amount,
                    },
                    false,
                )
            }));
        }
        rest.behind.extend(marked.filter(|(c, _)| c.tick >= to));
        rest
    }
}

/// What a new folder is born as. Nobody uses its clock, but it must be the same for all who
/// make it.
fn folder_of_notes() -> Birth {
    let bpm = Bpm::default().get();
    Birth::TakeFolder { bpm }
}

fn signature_of(source: &Source) -> Result<TimeSignature, EditError> {
    match source.kind {
        SourceKind::Midi { signature, .. } => Ok(signature),
        SourceKind::Recording(_) => Err(EditError::WrongKind("a recording has no notes")),
    }
}

/// Keep each mark with its event, even when two attacks coincide.
fn sorted<T>(mut events: Vec<(T, bool)>, time: impl Fn(&T) -> Ticks) -> (Vec<T>, BTreeSet<usize>) {
    events.sort_by_key(|(event, _)| time(event));
    let marked = events
        .iter()
        .enumerate()
        .filter_map(|(i, (_, mark))| mark.then_some(i))
        .collect();
    (events.into_iter().map(|(event, _)| event).collect(), marked)
}

impl NewMidiTake {
    fn copy(notes: &[Note], controls: &[Control]) -> Self {
        Self {
            notes: notes
                .iter()
                .map(|n| NewNote {
                    start: n.start,
                    length: n.length,
                    key: n.key,
                    velocity: n.velocity,
                })
                .collect(),
            controls: controls
                .iter()
                .map(|c| NewControl {
                    tick: c.tick,
                    kind: c.kind,
                    amount: c.amount,
                })
                .collect(),
            continued: notes
                .iter()
                .enumerate()
                .filter_map(|(i, n)| n.goes_on.then_some(i))
                .collect(),
            held: controls
                .iter()
                .enumerate()
                .filter_map(|(i, c)| c.goes_on.then_some(i))
                .collect(),
            ..Self::default()
        }
    }

    fn in_source(&self, clip: &Clip) -> Self {
        let mut held = self.held.clone();
        let (notes, controls) = in_source_time(clip, &self.notes, &self.controls, 1, &mut held);
        Self {
            alternative: self.alternative,
            start: clip.to_source(self.start),
            end: clip.to_source(self.end),
            notes,
            controls,
            continued: self.continued.clone(),
            held,
        }
    }

    /// This one with what `before` has outside its part. That is what somebody would hear who
    /// had recorded one after the other.
    pub fn over(self, before: &Self) -> Self {
        let rest = Rest::around(before, &self);
        let mut notes = rest.notes;
        notes.extend(
            self.notes
                .into_iter()
                .enumerate()
                .map(|(i, n)| (n, self.continued.contains(&i))),
        );
        let (notes, continued) = sorted(notes, |n| n.start);
        let mut controls = rest.before;
        controls.extend(
            self.controls
                .into_iter()
                .enumerate()
                .map(|(i, c)| (c, self.held.contains(&i))),
        );
        controls.extend(rest.behind);
        let (controls, held) = sorted(controls, |c| c.tick);
        Self {
            alternative: self.alternative,
            start: before.start.min(self.start),
            end: before.end.max(self.end),
            continued,
            held,
            notes,
            controls,
        }
    }
}

impl Editor {
    /// Adds what was played as takes of the region `into`, which grows to fit unless it
    /// loops, and lets it play the one with the number `plays`. What it had is its first take.
    /// Without a region, the first of the new ones is that, so a single one makes an ordinary
    /// region. If `plays` is `None`, it goes on with what it played, and a new region is
    /// silent.
    ///
    /// Outside its own part, a take has what the one before it had there, and the first one
    /// what the region played.
    pub fn record_midi_takes(
        &mut self,
        track: TrackId,
        into: Option<ClipId>,
        takes: &[NewMidiTake],
        plays: Option<usize>,
    ) -> Result<ClipId, EditError> {
        self.edit(ChangeKind::Edit, "Record", |editor| {
            let start = takes.iter().map(|take| take.start).min();
            let end = takes.iter().map(|take| take.end).max();
            let (Some(start), Some(end)) =
                (start, end.filter(|_| plays.is_none_or(|i| i < takes.len())))
            else {
                return Err(EditError::OutOfRange("the recording is empty"));
            };
            let clip = match into {
                Some(clip) => clip,
                None => editor.new_bars((track, track), start, end)?,
            };
            let mut clip = editor.find_clip(clip)?;
            editor.check_notes(clip.source)?;
            let mut others = takes;
            if into.is_none()
                && plays.is_some()
                && let Some(first) = others.split_off_first()
            {
                // Even a single tick can finish a note cut at the edge.
                let fitted = editor.fit_edges(clip.id, first.first(), first.end)?;
                editor.put_events(fitted.source, &first.in_source(&fitted))?;
                editor.settle();
                if others.is_empty() {
                    return Ok(clip.id);
                }
                clip = editor.find_clip(clip.id)?;
            }

            // Give the region its own edges before fitting them, so aliases stay as they are.
            editor.keep_playing_take(&clip);
            editor.make_midi_folder(&clip)?;
            editor.settle();
            let first = others.iter().filter_map(NewMidiTake::first).min();
            let clip = editor.fit_edges(clip.id, first, end)?;
            let (folder, choice) = editor.find_takes(&clip)?;
            let source = editor.find_source(clip.source)?;
            let signature = signature_of(source)?;
            let length = source.end.max(clip.source_end);
            // A new region can have begun with a pass of controllers alone.
            let mut base = if into.is_none() && takes[0].alternative {
                NewMidiTake::default()
            } else {
                NewMidiTake::copy(
                    &editor.project.notes(clip.source),
                    &editor.project.controls(clip.source),
                )
            };
            base.start = clip.source_start;
            base.end = clip.source_end;
            let mut made = Vec::new();
            for take in others {
                let next = take.in_source(&clip).over(&base);
                let source = editor.new_notes(signature, length, &next)?;
                if !take.alternative {
                    base = next;
                }
                let id = TakeId(editor.new_id());
                editor.put_midi_take(id, folder.id, source, editor.me);
                made.push(id);
            }
            editor.settle();
            // If the first one has filled the region, it is the take that was there already.
            let made = plays
                .and_then(|i| i.checked_sub(takes.len() - made.len()))
                .map(|i| made[i]);
            let choice = made.map_or(choice, Choice::Take);
            editor.put_choice(clip.id, choice)?;
            Ok(clip.id)
        })
    }

    /// The same as [`Self::paste_takes`] for takes of notes. The new region gets `takes`, as
    /// they were when it was copied. Use one `copies` for the whole paste.
    pub fn paste_midi_takes(
        &mut self,
        copied: &Clip,
        takes: &[SavedMidiTake],
        copies: &mut NoteCopies,
        track: TrackId,
        start: Ticks,
    ) -> Result<ClipId, EditError> {
        self.edit(ChangeKind::Edit, "Paste Regions", |editor| {
            check_kind(editor.find_track(track)?, TrackKind::Instrument)?;
            const MISSING: EditError = EditError::Impossible("this take has been deleted");
            let chosen = copied.chosen.ok_or(MISSING)?;
            let folder = *copies.folders.entry(chosen.folder).or_insert_with(|| {
                let id = TakeFolderId(editor.new_id());
                editor.put(id, Field::BIRTH, folder_of_notes());
                id
            });
            let mut playing = None;
            for saved in takes {
                let source = match copies.sources.entry(saved.source.id) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let signature = signature_of(&saved.source)?;
                        let events = NewMidiTake::copy(&saved.notes, &saved.controls);
                        *entry.insert(editor.new_notes(signature, saved.source.end, &events)?)
                    }
                };
                let take = copies.takes.entry(saved.take.id);
                let take =
                    *take.or_insert_with(|| editor.copy_midi_take(&saved.take, folder, source));
                if chosen.choice == Choice::Take(saved.take.id) {
                    playing = Some((take, source));
                }
            }
            let (take, source) = playing.ok_or(MISSING)?;
            let placement = Placement {
                track,
                sound_from: track,
                source_tick: copied.source_start,
                at: start,
                layer: editor.layer_at(track, start, &[]),
            };
            let clip = editor.new_clip(source, placement, &copied.name);
            editor.put(clip, Field::TAKE, Value::Object(take.0));
            editor.put(clip, Field::LEFT, copied.source_start);
            editor.put(clip, Field::RIGHT, copied.source_end);
            Ok(clip)
        })
    }

    /// A source with these notes. It counts as no copy, so nobody may hear a version of
    /// another one instead.
    fn new_notes(
        &mut self,
        signature: TimeSignature,
        length: Ticks,
        events: &NewMidiTake,
    ) -> Result<SourceId, EditError> {
        let source = SourceId(self.new_id());
        let birth = Birth::Midi {
            copied_from: None,
            signature: (signature.beats(), signature.unit()),
        };
        self.put(source, Field::BIRTH, birth);
        self.put(source, Field::LENGTH, length);
        self.put_events(source, events)?;
        Ok(source)
    }

    pub(super) fn copy_events(
        &mut self,
        source: SourceId,
        notes: &[Note],
        controls: &[Control],
    ) -> Result<(), EditError> {
        self.put_events(source, &NewMidiTake::copy(notes, controls))
    }

    fn put_events(&mut self, source: SourceId, events: &NewMidiTake) -> Result<(), EditError> {
        for (i, note) in events.notes.iter().enumerate() {
            let id = self.put_note(source, note)?;
            if events.continued.contains(&i) {
                self.put(id, Field::GOES_ON, true);
            }
        }
        for (i, control) in events.controls.iter().enumerate() {
            let id = self.put_control(source, control)?;
            if events.held.contains(&i) {
                self.put(id, Field::GOES_ON, true);
            }
        }
        Ok(())
    }

    /// Somebody can have deleted the take that this region still plays. If the region plays
    /// another one from now on, it must be possible to go back.
    pub(super) fn keep_playing_take(&mut self, clip: &Clip) {
        if let Some(chosen) = clip.chosen
            && clip.kind == TrackKind::Instrument
            && self.is_deleted(chosen.choice.into())
        {
            self.put(chosen.choice, Field::DELETED, false);
        }
    }

    /// As for recordings: what the region has now becomes its first take.
    fn make_midi_folder(&mut self, clip: &Clip) -> Result<(), EditError> {
        if clip.chosen.is_some() {
            return Ok(());
        }
        let folder = self.folder_for(clip);
        self.put(folder, Field::BIRTH, folder_of_notes());
        let take = TakeId(ObjectId::original_notes(folder.0, clip.source.0));
        self.put_midi_take(take, folder, clip.source, self.player_of(clip.source));
        // Somebody can have made it, too, and undone it. See `bear_once`.
        self.put(take, Field::DELETED, Value::Flag(false));
        self.put(clip.id, Field::TAKE, Value::Object(take.0));
        self.put(clip.id, Field::LEFT, clip.source_start);
        self.put(clip.id, Field::RIGHT, clip.source_end);
        Ok(())
    }

    /// The id of the folder that a region gets. Somebody who records over it at the same time
    /// makes the same one.
    pub(super) fn folder_for(&self, clip: &Clip) -> TakeFolderId {
        let before = self.document.entry(clip.id.0, Field::TAKE);
        let since = before.map_or(ChangeId::NOBODY, |entry| entry.stamp);
        TakeFolderId(ObjectId::folder_of(clip.id.0, since))
    }

    /// Who has played what is in a source of notes. Somebody else can have made it when it was
    /// empty. If several people have, it is the one who made it.
    fn player_of(&self, source: SourceId) -> PersonId {
        let author = |id: ObjectId| {
            let step = self.history.step(self.document.record(id)?.created());
            Some(step.map_or(self.me, |step| step.change.author.person))
        };
        let maker = author(source.0).unwrap_or(self.me);
        let (notes, controls) = (self.project.notes(source), self.project.controls(source));
        let notes = notes.iter().map(|note| note.id.0);
        let mut players = notes
            .chain(controls.iter().map(|control| control.id.0))
            .filter_map(author)
            .peekable();
        let first = players.peek().copied().unwrap_or(maker);
        match players.any(|player| player == maker) {
            true => maker,
            false => first,
        }
    }

    pub(crate) fn put_midi_take(
        &mut self,
        take: TakeId,
        folder: TakeFolderId,
        source: SourceId,
        player: PersonId,
    ) {
        self.put(take, Field::BIRTH, Birth::Take { folder });
        self.put(take, Field::NOTES, Value::Object(source.0));
        self.put(take, Field::OWNER, Value::Object(player.0));
    }

    /// Whether the instrument of a region is mine or everybody's, so that I can say what it
    /// plays.
    pub(super) fn check_player(&self, clip: &Clip) -> Result<(), EditError> {
        if clip.kind == TrackKind::Instrument
            && let Some(slot) = self.project.instrument(clip.sound_from)
            && self.is_foreign(slot)
        {
            return Err(self.notes_locked(slot));
        }
        Ok(())
    }

    /// Gives `to`, which looks like the region of notes `clip`, notes of its own, and takes
    /// of its own if it has any.
    pub(super) fn own_notes(
        &mut self,
        clip: &Clip,
        to: ClipId,
        copies: &mut NoteCopies,
    ) -> Result<(), EditError> {
        let source = self.copy_of_source(clip.source, &mut copies.sources)?;
        self.put(to, Field::SOURCE, Value::Object(source.0));
        let Ok((folder, Choice::Take(plays))) = self.find_takes(clip) else {
            self.put(to, Field::TAKE, Value::Unset);
            return Ok(());
        };
        let copy = *copies.folders.entry(folder.id).or_insert_with(|| {
            let copy = TakeFolderId(self.new_id());
            self.copy_values(folder.id.0, copy.0, &[Field::DELETED]);
            copy
        });
        // This one can have a deleted take that the others do not have.
        for take in &folder.takes {
            if let Entry::Vacant(entry) = copies.takes.entry(take.id) {
                let source = self.copy_of_source(take.source, &mut copies.sources)?;
                entry.insert(self.copy_midi_take(take, copy, source));
            }
        }
        self.put(to, Field::TAKE, Value::Object(copies.takes[&plays].0));
        Ok(())
    }

    fn copy_midi_take(&mut self, take: &Take, folder: TakeFolderId, source: SourceId) -> TakeId {
        let id = TakeId(self.new_id());
        self.put_midi_take(id, folder, source, take.author);
        // It can have another place in the new folder, and so another number.
        self.put(id, Field::NAME, take.name.as_str());
        id
    }

    /// Undo of Delete Take must bring back notes that still fit.
    pub(super) fn sources_to_stretch(&self, clip: &Clip) -> BTreeSet<SourceId> {
        let mut sources = BTreeSet::from([clip.source]);
        if let Some(chosen) = clip.chosen {
            let takes = self.project.takes_of_notes(chosen.folder, &self.document);
            sources.extend(takes.map(|(_, source)| source));
        }
        sources
    }

    /// Whether another region can play the notes of this one, or its takes. Undo on another
    /// computer can bring back one that is gone.
    pub(super) fn shares_notes(&self, clip: &Clip, sources: &BTreeSet<SourceId>) -> bool {
        let folder = clip.chosen.map(|chosen| chosen.folder);
        let mut others = self.document.objects().filter(|(id, _)| *id != clip.id.0);
        others.any(|(id, record)| {
            let uses = |field| {
                record
                    .object(field)
                    .is_some_and(|s| sources.contains(&SourceId(s)))
            };
            let take = record.object(Field::TAKE).filter(|_| folder.is_some());
            uses(Field::SOURCE)
                || take.is_some_and(|take| folder_of(take, &self.document) == folder)
                || uses(Field::NOTES) && folder_of(id, &self.document) != folder
        })
    }
}

impl NewMidiTake {
    fn first(&self) -> Option<Ticks> {
        let notes = self.notes.iter().map(|note| note.start);
        notes.chain(self.controls.iter().map(|c| c.tick)).min()
    }
}
