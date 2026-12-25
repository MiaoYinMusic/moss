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

impl NewMidiTake {
    fn copy(notes: &[Note], controls: &[Control]) -> Self {
        Self {
            notes: notes.iter().map(NewNote::from).collect(),
            controls: controls.iter().map(NewControl::from).collect(),
            ..Self::default()
        }
    }

    fn in_source(&self, clip: &Clip) -> Self {
        let (notes, controls) = in_source_time(clip, &self.notes, &self.controls, 1);
        Self {
            alternative: self.alternative,
            start: notes
                .iter()
                .map(|n| n.start)
                .fold(clip.to_source(self.start), Ticks::min),
            end: clip.to_source(self.end),
            notes,
            controls,
        }
    }

    /// This one with what `before` has outside its part. That is what somebody would hear who
    /// had recorded one after the other.
    pub fn over(self, before: &Self) -> Self {
        self.over_with_range(before, false).0
    }

    /// With the part that was played: none of the notes in it is from `before`.
    /// With exact edges an early attack stays on the side where it was played.
    pub fn over_with_range(self, before: &Self, exact: bool) -> (Self, (Ticks, Ticks)) {
        let (from, to) = (self.start, self.end);
        let mut right = to;
        let goes_on = to < before.end;
        let struck = self.notes.iter().filter(|note| note.velocity > 0);
        let last = struck.map(|note| note.start).max();
        let mut notes = Vec::new();
        for note in &before.notes {
            // A late stop can leave the downbeat to the old take, unless it was played again.
            let stays = note.start >= to
                || !exact
                    && goes_on
                    && begins_behind(note.start, note.start + note.length, to)
                    && last.is_none_or(|at| at < note.start.saturating_sub(A_LITTLE));
            let inside = note.start >= from
                || !exact && begins_behind(note.start, note.start + note.length, from);
            let length = match inside {
                _ if stays => {
                    if note.start >= from {
                        right = right.min(note.start);
                    }
                    note.length
                }
                true => continue,
                false => (note.start + note.length).min(from) - note.start,
            };
            notes.push(NewNote { length, ..*note });
        }
        notes.extend(self.notes);
        notes.sort_by_key(|note| note.start);

        // Plug-in automation is no part of what the hands have played. It is heard during a
        // recording, so every take has it.
        let is_automation = |c: &NewControl| matches!(c.kind, ControlKind::Parameter { .. });
        let old = before.controls.iter().copied();
        // Those before the new ones, and later those behind them. The order counts at the same
        // tick.
        let is_before = |c: &NewControl| c.tick < from || is_automation(c) && c.tick < to;
        let mut controls: Vec<_> = old.clone().filter(is_before).collect();
        let (mut then, mut now) = (BTreeMap::new(), BTreeMap::new());
        for c in old.clone().filter(|c| c.tick < to && !is_automation(c)) {
            then.insert(c.kind, c);
            if c.tick < from {
                now.insert(c.kind, c);
            }
        }
        for (&kind, c) in &mut now {
            let is_new = |new: &NewControl| new.kind == kind && new.tick <= from;
            if kind.is_held() && c.amount != 0. && !self.controls.iter().any(is_new) {
                *c = NewControl::new(from, kind, 0.);
                controls.push(*c);
            }
        }
        now.extend(self.controls.iter().map(|c| (c.kind, *c)));
        controls.extend(self.controls);
        if goes_on {
            // It goes on as it did, whatever the new part has left behind.
            let is_said = |kind| old.clone().any(|c| c.tick == to && c.kind == kind);
            let changed = then.into_values().filter(|c| match now.get(&c.kind) {
                _ if is_said(c.kind) => false,
                Some(now) => {
                    now.amount != c.amount || c.hold.to.is_some() && now.hold.to != c.hold.to
                }
                None => c.amount != 0. || !c.kind.is_held(),
            });
            controls.extend(changed.map(|c| NewControl { tick: to, ..c }));
        }
        controls.extend(old.filter(|c| c.tick >= to));
        controls.sort_by_key(|c| c.tick);
        let take = Self {
            alternative: self.alternative,
            start: before.start.min(from),
            end: before.end.max(to),
            notes,
            controls,
        };
        (take, (from, right))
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
        self.record_midi_takes_in(track, into, takes, plays, None)
    }

    /// With Autopunch the edges are deliberate, even for an attack just before one.
    /// A new region fills exactly the recorded range.
    pub fn record_midi_takes_in(
        &mut self,
        track: TrackId,
        into: Option<ClipId>,
        takes: &[NewMidiTake],
        plays: Option<usize>,
        punch: Option<(Ticks, Ticks)>,
    ) -> Result<ClipId, EditError> {
        self.edit(ChangeKind::Edit, "Record", |editor| {
            let start = takes.iter().map(|take| take.start).min();
            let end = takes.iter().map(|take| take.end).max();
            let (Some(start), Some(end)) =
                (start, end.filter(|_| plays.is_none_or(|i| i < takes.len())))
            else {
                return Err(EditError::OutOfRange("the recording is empty"));
            };
            let clip = match (into, punch) {
                (Some(clip), _) => clip,
                (_, Some((left, right))) => editor.add_midi_clip(track, left, right - left, "")?,
                _ => editor.new_bars((track, track), start, end)?,
            };
            let mut clip = editor.find_clip(clip)?;
            editor.check_notes(clip.source)?;
            let mut others = takes;
            let played = if into.is_none()
                && plays.is_some()
                && let Some(first) = others.split_off_first()
            {
                // Even a single tick can finish a note cut at the edge.
                editor.fit_edges(clip.id, first.first(), first.end)?;
                editor.settle();
                clip = editor.find_clip(clip.id)?;
                let first = first.in_source(&clip);
                editor.put_events(clip.source, &first)?;
                if others.is_empty() {
                    return Ok(clip.id);
                }
                Some((first.start, first.end))
            } else {
                None
            };

            // Give the region its own edges before fitting them, so aliases stay as they are.
            editor.keep_playing_take(&clip);
            editor.make_midi_folder(&clip, played);
            editor.settle();
            let first = others.iter().filter_map(NewMidiTake::first).min();
            editor.fit_edges(clip.id, first, end)?;
            editor.settle();
            let clip = editor.find_clip(clip.id)?;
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
                let (next, played) = take
                    .in_source(&clip)
                    .over_with_range(&base, punch.is_some());
                let source = editor.new_notes(signature, length, &next)?;
                if !next.alternative {
                    base = next;
                }
                let id = TakeId(editor.new_id());
                editor.put_midi_take(id, folder.id, source, editor.me, Some(played));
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
        for note in &events.notes {
            self.put_note(source, note)?;
        }
        for control in &events.controls {
            self.put_control(source, control)?;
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
    fn make_midi_folder(&mut self, clip: &Clip, played: Option<(Ticks, Ticks)>) {
        if clip.chosen.is_some() {
            return;
        }
        let folder = self.folder_for(clip);
        self.put(folder, Field::BIRTH, folder_of_notes());
        let take = TakeId(ObjectId::original_notes(folder.0, clip.source.0));
        self.put_midi_take(
            take,
            folder,
            clip.source,
            self.player_of(clip.source),
            played,
        );
        // Somebody can have made it, too, and undone it. See `bear_once`.
        self.put(take, Field::DELETED, Value::Flag(false));
        self.put(clip.id, Field::TAKE, Value::Object(take.0));
        self.put(clip.id, Field::LEFT, clip.source_start);
        self.put(clip.id, Field::RIGHT, clip.source_end);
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
            let birth = self.document.record(id)?.entry(Field::BIRTH)?;
            // Of what comes from a template, only who began the project is known.
            let step = self.history.step(birth.origin);
            let step = step.or_else(|| self.history.step(birth.stamp));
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

    fn put_midi_take(
        &mut self,
        take: TakeId,
        folder: TakeFolderId,
        source: SourceId,
        player: PersonId,
        played: Option<(Ticks, Ticks)>,
    ) {
        self.put(take, Field::BIRTH, Birth::Take { folder });
        self.put(take, Field::NOTES, Value::Object(source.0));
        self.put(take, Field::OWNER, Value::Object(player.0));
        if let Some((start, end)) = played {
            self.put(take, Field::LEFT, start);
            self.put(take, Field::RIGHT, end);
        }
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
        let take = copies
            .takes
            .get(&plays)
            .map_or(Value::Unset, |id| Value::Object(id.0));
        self.put(to, Field::TAKE, take);
        Ok(())
    }

    fn copy_midi_take(&mut self, take: &Take, folder: TakeFolderId, source: SourceId) -> TakeId {
        let id = TakeId(self.new_id());
        self.put_midi_take(id, folder, source, take.author, take.played);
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
