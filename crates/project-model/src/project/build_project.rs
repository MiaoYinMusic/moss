//! How a [`Project`] follows from a [`Document`].
//!
//! Merging can give a document that makes no sense, such as a clip on a deleted
//! track. Only this file repairs that, by fixed rules, and the repair is never
//! written back: two computers that corrected the document would overwrite each
//! other.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::change_table::Record;
use crate::playback::Halves;
use crate::project::flex::FlexMarker;
use crate::project::mixing::{Group, MainOutput, send};
use crate::project::takes::{folder_of, source_of_take};
use crate::project::value::{Birth, Placement, VersionBirth};
use crate::project::{Events, MAX_CLIP_GAIN_DB, MAX_FADE_MS, MAX_VOLUME_DB, MIN_VOLUME_DB, Placed};
use crate::{
    Automated, Bend, Bpm, Choice, ChordId, ChordSpan, Clip, ClipId, CompId, Control, ControlId,
    ControlKind, Device, Dirty, Document, Field, FlexId, FlexMap, FlexMode, Hold, Loop, MAX_TIME,
    Motion, Note, NoteId, ObjectId, Person, PersonId, PointId, PrintId, Project, Recording,
    RenderFingerprint, SendId, Slot, SlotId, Source, SourceId, SourceKind, TICKS_PER_QUARTER,
    TakeFolderId, TakeId, Ticks, TimeSignature, Track, TrackId, TrackKind, Value, Version,
    VersionId,
};

/// What a clip shows if two people have trimmed it to nothing.
const SMALLEST_REPAIR: Ticks = TICKS_PER_QUARTER / 4;

impl Project {
    /// Everything in `document`, from nothing.
    pub fn of(document: &Document) -> Self {
        let mut project = Self::default();
        project.refresh(document, document.objects().map(|(id, _)| id));
        project
    }

    /// Computes again what depends on the objects in `touched`, and tells what
    /// that was. Any number of small steps must give the same as [`Self::of`].
    pub(crate) fn refresh(
        &mut self,
        document: &Document,
        touched: impl IntoIterator<Item = ObjectId>,
    ) -> Dirty {
        let mut dirty = Dirty::default();
        let mut strips = BTreeSet::new();
        let mut sounds = BTreeSet::new();
        let mut clips = BTreeSet::new();
        let mut sources = BTreeSet::new();
        let mut notes: BTreeMap<SourceId, Vec<NoteId>> = BTreeMap::new();
        let mut controls: BTreeMap<SourceId, Vec<ControlId>> = BTreeMap::new();
        let mut markers: BTreeMap<SourceId, Vec<FlexId>> = BTreeMap::new();
        let mut points: BTreeMap<Automated, Vec<PointId>> = BTreeMap::new();
        let mut take_folders = BTreeSet::new();
        // Something may go somewhere else now.
        let mut rerouted = false;
        let mut new_key = false;
        // A clip can arrive before the take or comp it refers to.
        let mut new_member = false;
        // Whether a clip that is hidden may have got what it was missing.
        let mut arrived = false;
        let mut new_print = false;
        let old_start = (self.bpm, self.start_bend);
        let mut arrangement = BTreeSet::new();
        let mut chords = BTreeSet::new();

        for id in touched {
            let Some(record) = document.record(id) else {
                continue;
            };
            if id == ObjectId::PROJECT {
                self.name = record.text(Field::NAME).to_owned();
                let bpm = record.number(Field::BPM).and_then(Bpm::new);
                self.bpm = bpm.unwrap_or_default();
                let bend = record.number(Field::BEND);
                self.start_bend = bend.map(|bend| bend.clamp(-1., 1.));
                dirty.other = true;
                continue;
            }
            if id == TrackId::OUTPUT.0 {
                self.main_output = MainOutput(main_output(Some(record)));
                dirty.tracks.insert(TrackId::OUTPUT);
                continue;
            }
            if let Some(tick) = id.as_signature() {
                if (0..=MAX_TIME).contains(&tick) {
                    new_key |= self.refresh_signatures(tick, record, &mut dirty);
                }
                continue;
            }
            match record.birth() {
                // There is only one, and nobody creates it.
                Some(Birth::Track(TrackKind::Output)) => {}
                Some(Birth::Track(kind)) => {
                    let id = TrackId(id);
                    rerouted = true;
                    if let Some(birth) = record.entry(Field::BIRTH) {
                        let order = record.integer(Field::ORDER).unwrap_or(0);
                        self.births.0.insert(id, (birth.origin, order));
                    }
                    if *kind == TrackKind::Instrument
                        && self.track(id).map(|t| t.ignores_automation)
                            != (!record.is_deleted())
                                .then(|| record.flag(Field::IGNORES_AUTOMATION))
                    {
                        sounds.insert(id);
                    }
                    if *kind == TrackKind::Audio
                        && self.track(id).map(|t| t.flex)
                            != Some(FlexMode::from_number(
                                record.integer(Field::FLEX).unwrap_or(0),
                            ))
                    {
                        clips.extend(self.clips_on(id).filter(|c| c.reverse).map(|c| c.id));
                    }
                    if let Some((from, _)) = self.track(id).and_then(|t| t.input) {
                        dirty.tracks.insert(from);
                        sounds.insert(from);
                    }
                    let old = if record.is_deleted() {
                        self.tracks.remove(&id)
                    } else {
                        self.tracks.insert(id, track(id, *kind, record))
                    };
                    let kind = (!record.is_deleted()).then_some(*kind);
                    if old.map(|t| t.kind) != kind {
                        // It came or went, and its clips with it.
                        arrived = true;
                        clips.extend(self.clips_on(id).map(|clip| clip.id));
                    }
                    dirty.tracks.insert(id);
                }
                Some(Birth::Zone(slot)) => {
                    let id = crate::ZoneId(id);
                    let (zone, turn_of) = match (record.raw(Field::ZONE), record.raw(Field::TURN)) {
                        (Value::Zone(zone), _) => (Some(zone), None),
                        (_, Value::Zone(zone)) => match record.raw(Field::TURN_OF) {
                            Value::Object(of) => (Some(zone), Some(crate::ZoneId(*of))),
                            _ => (None, None),
                        },
                        _ => (None, None),
                    };
                    if let Some(zone) = zone
                        && !record.is_deleted()
                        && zone.valid()
                    {
                        let release = match record.raw(Field::LOOP_RELEASE) {
                            Value::Flag(on) => Some(*on),
                            _ => None,
                        };
                        let sound = crate::Sound {
                            id,
                            zone: **zone,
                            bounce: record.flag(Field::LOOP_BOUNCE),
                            release,
                            turn_of,
                        };
                        self.zones.insert(id, (*slot, sound));
                    } else {
                        self.zones.remove(&id);
                    }
                    dirty.tracks.extend(self.slot(*slot).map(|s| s.track));
                }
                Some(Birth::Slot(_)) | None => {
                    let id = SlotId(id);
                    match record.raw(Field::STRIP) {
                        Value::Strip(track, _) if record.is_deleted() => {
                            self.removed.0.insert(id, *track);
                        }
                        _ => drop(self.removed.0.remove(&id)),
                    }
                    let old = match slot(id, record) {
                        Some(slot) => {
                            strips.insert(slot.track);
                            self.slots.insert(id, slot)
                        }
                        None => self.slots.remove(&id),
                    };
                    strips.extend(old.map(|slot| slot.track));
                }
                Some(Birth::Midi { .. } | Birth::Recording(_)) => {
                    sources.insert(SourceId(id));
                }
                Some(Birth::Clip) => {
                    clips.insert(ClipId(id));
                }
                Some(Birth::Note { source, .. }) => {
                    notes.entry(*source).or_default().push(NoteId(id));
                }
                Some(Birth::Control { source, .. }) => {
                    controls.entry(*source).or_default().push(ControlId(id));
                }
                Some(Birth::Send { track, to }) => {
                    let id = SendId(id);
                    match send(id, *track, *to, record) {
                        Some(send) => drop(self.sends.insert(id, send)),
                        None => drop(self.sends.remove(&id)),
                    }
                    rerouted = true;
                }
                Some(Birth::Point { of, .. }) => {
                    points.entry(*of).or_default().push(PointId(id));
                }
                Some(Birth::PitchNote {
                    source,
                    from,
                    to,
                    heard,
                }) => {
                    if ObjectId::pitch(*source, *from) == id {
                        let rows = &mut self.events.entry(*source).or_default().pitches;
                        rows.remove(from);
                        if let Some(note) = crate::PitchNote::read(*from, *to, *heard, record) {
                            rows.insert(*from, note);
                        }
                        sources.insert(*source);
                    }
                }
                Some(Birth::FlexMarker { source, .. }) => {
                    markers.entry(*source).or_default().push(FlexId(id));
                }
                Some(Birth::TakeFolder { .. }) => {
                    take_folders.insert(TakeFolderId(id));
                }
                Some(Birth::Take { folder }) => {
                    let members = self.members.entry(*folder).or_default();
                    new_member |= members.takes.insert(TakeId(id));
                    take_folders.insert(*folder);
                }
                Some(Birth::Comp { folder }) => {
                    let members = self.members.entry(*folder).or_default();
                    new_member |= members.comps.insert(CompId(id));
                    take_folders.insert(*folder);
                }
                Some(Birth::CompPart { comp, .. }) => {
                    self.comp_parts.entry(*comp).or_default().insert(id);
                    // If the comp is not here yet, it brings this with it.
                    take_folders.extend(folder_of(comp.0, document));
                }
                Some(Birth::Version(birth)) => {
                    let version = version(VersionId(id), birth, record);
                    for clip in self.clips.values() {
                        // Copies and other sources with the same notes use it, too.
                        if clip.kind == TrackKind::Instrument {
                            dirty.tracks.insert(clip.track);
                        }
                        // It ends where the version ends.
                        if clip.pinned == Some(version.id) {
                            clips.insert(clip.id);
                        }
                    }
                    dirty.tracks.extend(self.layers.keys());
                    self.versions.insert(record.created(), version);
                    dirty.other = true;
                }
                Some(Birth::Print(birth)) => {
                    self.prints.insert(
                        PrintId(id),
                        record.created(),
                        birth,
                        record.tempo(birth.bpm),
                    );
                    new_print = true;
                    dirty.other = true;
                }
                Some(Birth::Chord { .. }) => {
                    chords.insert(id);
                    dirty.other = true;
                }
                Some(Birth::Marker { .. } | Birth::SongSection { .. }) => {
                    arrangement.insert(id);
                    dirty.other = true;
                }
                Some(Birth::Person) => {
                    let person = Person {
                        id: PersonId(id),
                        name: record.text(Field::NAME).to_owned(),
                        colour: record.colour(),
                    };
                    self.people.insert(person.id, person);
                    dirty.other = true;
                }
                Some(Birth::Group) => {
                    let groups = &mut self.groups.groups;
                    match record.is_deleted() {
                        true => groups.remove(&id),
                        false => groups.insert(id, Group::read(id, record)),
                    };
                    dirty.other = true;
                }
                Some(&Birth::Membership { group, track }) => {
                    let members = &mut self.groups.memberships;
                    if id == ObjectId::membership(group, track) {
                        match record.is_deleted() {
                            true => members.remove(&(group, track)),
                            false => members.insert((group, track)),
                        };
                    }
                    dirty.other = true;
                }
            }
        }

        if !chords.is_empty() {
            self.refresh_chords(document, chords);
        }
        if !arrangement.is_empty() {
            self.refresh_arrangement(document, arrangement);
        }
        for track in &strips {
            let was_rendered = self.has_rendered_instrument(*track);
            self.refresh_strip(*track);
            if self.has_rendered_instrument(*track) != was_rendered {
                // See `sound_from`.
                clips.extend(self.clips.keys().filter(|id| {
                    let record = document.record(id.0);
                    let placement = record.map(|record| record.raw(Field::PLACEMENT));
                    matches!(placement, Some(Value::Placement(it)) if it.sound_from == *track)
                }));
            }
        }
        let routes_changed = rerouted || !strips.is_empty();
        let mut regrouped = false;
        if routes_changed {
            let children = self.children.clone();
            self.refresh_stacks(document, &mut dirty.tracks);
            // Another fader or plug-in changes nothing about who plays what.
            regrouped = self.children != children;
            let changed = self.refresh_routes();
            for id in &changed {
                if let Some((from, _)) = self.track(*id).and_then(|t| t.input) {
                    sounds.insert(from);
                    dirty.tracks.insert(from);
                }
            }
            dirty.tracks.extend(changed);
        }
        let tempo_changed =
            (self.bpm, self.start_bend) != old_start || points.contains_key(&Automated::Tempo);
        for (of, ids) in points {
            self.refresh_points(of, ids, document);
            dirty.tracks.extend(self.track_of(of));
            if matches!(of, Automated::Knob(..)) {
                sounds.extend(self.track_of(of));
            }
        }
        for (source, mut ids) in notes {
            ids.sort_unstable();
            ids.dedup();
            let list = Arc::make_mut(&mut self.events.entry(source).or_default().notes);
            list.retain(|note| ids.binary_search(&note.id).is_err());
            list.extend(ids.iter().filter_map(|id| note(*id, document)));
            list.sort_by_key(|note| (note.start, note.key, note.id));
            sources.insert(source);
        }
        for (source, mut ids) in controls {
            ids.sort_unstable();
            ids.dedup();
            let list = Arc::make_mut(&mut self.events.entry(source).or_default().controls);
            list.retain(|control| ids.binary_search(&control.id).is_err());
            list.extend(ids.iter().filter_map(|id| control(*id, document)));
            // Data Entry must follow the RPN selection, even at the same tick.
            list.sort_by_key(|control| (control.tick, control.id));
            sources.insert(source);
        }
        for (source, mut ids) in markers {
            ids.sort_unstable();
            ids.dedup();
            let list = &mut self.events.entry(source).or_default().flex;
            list.retain(|marker| ids.binary_search(&marker.id).is_err());
            list.extend(ids.iter().filter_map(|id| flex_marker(*id, document)));
            list.sort_by_key(|marker| (marker.frame, marker.id));
            sources.insert(source);
        }
        for id in &sources {
            let events = self.events.get(id);
            if events.is_some_and(|events| *events == Events::default()) {
                self.events.remove(id);
            }
            if let Some(source) = self.describe_source(*id, document) {
                arrived |= self.sources.insert(*id, source).is_none();
            }
            let flex = self.recording(*id).and_then(|recording| {
                let markers = &self.events.get(id)?.flex;
                (!markers.is_empty()).then(|| FlexMap::new(recording.frames, markers))
            });
            match flex {
                Some(flex) => drop(self.flexes.insert(*id, flex)),
                None => drop(self.flexes.remove(id)),
            }
        }

        if !sources.is_empty() {
            let is_affected = |take: &TakeId| {
                let source = document.record(take.0).and_then(source_of_take);
                source.is_some_and(|source| sources.contains(&source))
            };
            let members = self.members.iter();
            let affected = members.filter(|(_, members)| members.takes.iter().any(is_affected));
            take_folders.extend(affected.map(|(folder, _)| *folder));
        }
        take_folders.retain(|folder| {
            if self.refresh_take_folder(*folder, document) && sources.is_empty() && !new_member {
                dirty.other = true;
                return false;
            }
            true
        });
        if !take_folders.is_empty() {
            let plays_one = |clip: &ClipId| {
                let record = document.record(clip.0);
                let take = record.and_then(|record| record.object(Field::TAKE));
                let folder = take.and_then(|take| folder_of(take, document));
                folder.is_some_and(|folder| take_folders.contains(&folder))
            };
            let all = self.clips.keys().chain(&self.hidden);
            clips.extend(all.copied().filter(plays_one));
        }

        if tempo_changed {
            let points = self.points(Automated::Tempo);
            self.bends.clear();
            for p in points.iter() {
                if let Some(bend) = document.record(p.id.0).and_then(|r| r.number(Field::BEND)) {
                    self.bends.insert(p.id, bend.clamp(-1., 1.));
                }
            }
            let values = points
                .iter()
                .filter_map(|p| Some((p.tick, Bpm::new(p.value)?, self.bend(p.id))));
            self.tempo = crate::TempoMap::with_ramp(self.bpm, self.start_bend, values);
            if let Some(lane) = self.points.get_mut(&Automated::Tempo) {
                let steps = std::iter::once((0, self.bpm.get()))
                    .chain(self.tempo.changes().map(|(t, b)| (t, b.get())));
                if let Some(curve) = crate::Curve::new(crate::Motion::Step, steps) {
                    lane.curve = curve;
                }
            }
            dirty.time = true;
            clips.extend(self.clips.keys());
        } else if !sources.is_empty() {
            let affected = self.clips.values().filter(|c| sources.contains(&c.source));
            clips.extend(affected.map(|clip| clip.id));
        }
        if arrived {
            clips.extend(&self.hidden);
        }
        if !clips.is_empty() {
            self.refresh_clips(&clips, document, &mut dirty);
        }
        let bus_changed = !clips.is_empty()
            && dirty.tracks.iter().any(|id| {
                self.tracks
                    .get(id)
                    .is_some_and(|t| t.kind == TrackKind::Bus)
            });
        if routes_changed || bus_changed {
            self.refresh_rows(document, &mut dirty.tracks);
        }
        let layered = (regrouped || bus_changed) && self.refresh_layers(&clips, &mut dirty.tracks);
        if !clips.is_empty() || layered {
            self.refresh_joined(&dirty.tracks);
            // Moving a region can change the values inherited by a clip
            // that borrows the instrument on another track.
            sounds.extend(&dirty.tracks);
        }
        if new_key {
            let tracks = self.midi_strips.keys().copied();
            let tracks: Vec<_> = tracks.filter(|track| self.can_hear_key(*track)).collect();
            dirty.tracks.extend(&tracks);
            sounds.extend(&tracks);
        }
        // A built-in effect with automation can change where the rendered
        // segment ends, also for clips that borrow this instrument.
        dirty.tracks.extend(&strips);
        sounds.extend(&strips);
        if !sounds.is_empty() {
            let borrowers = self
                .clips
                .values()
                .filter(|clip| sounds.contains(&clip.sound_from));
            dirty.tracks.extend(borrowers.map(|clip| clip.track));
        }
        if !clips.is_empty() || !strips.is_empty() || layered {
            for &track in &dirty.tracks {
                self.refresh_region_points(track);
            }
        }
        // A remote changes the sound and any detector fed by its strips.
        for folder in dirty.tracks.clone() {
            if self
                .track(folder)
                .is_some_and(|t| t.kind == TrackKind::Folder)
            {
                dirty.tracks.extend(self.controlled_strips(folder));
            }
        }
        if new_print {
            // A recipe can match on other strips even after its original slots are gone.
            let readers = self.strips.keys().copied().filter(|&track| {
                !self.placed_on(track).is_empty() && !self.segments(track).is_empty()
            });
            dirty.tracks.extend(readers);
        }
        // A changed source can invalidate a print on another strip.
        self.add_listeners(&mut dirty.tracks);
        dirty
    }

    /// Adds the strips that hear one of these, also through a side chain.
    pub fn add_listeners(&self, tracks: &mut BTreeSet<TrackId>) {
        if self.slots.values().any(|s| s.side_chain.is_some())
            || self.tracks.values().any(|t| t.input.is_some())
        {
            let mut pending = tracks.clone();
            while let Some(from) = pending.pop_first() {
                let next = self
                    .slots
                    .values()
                    .filter(|s| s.side_chain == Some(from))
                    .map(|s| s.track)
                    .chain(self.output_buses(from).map(|(_, id)| id))
                    .chain(self.track(from).and_then(|t| t.output))
                    .chain(self.sends(from).iter().map(|s| s.to));
                for id in next {
                    if tracks.insert(id) {
                        pending.insert(id);
                    }
                }
            }
        }
    }

    /// Whether the key is another one there.
    fn refresh_signatures(&mut self, tick: Ticks, record: &Record, dirty: &mut Dirty) -> bool {
        let signature = match record.raw(Field::SIGNATURE) {
            Value::Signature(beats, unit) => TimeSignature::new(*beats, *unit),
            _ => None,
        };
        let signature = signature.or_else(|| (tick == 0).then(TimeSignature::default));
        if signature != self.bars.signature_at(tick) {
            self.bars.set(tick, signature);
            dirty.time = true;
        }
        let key = match record.raw(Field::KEY_SIGNATURE) {
            Value::Key(k) => crate::KeySignature::new(k.fifths(), k.is_minor()).map(Some),
            Value::Flag(false) => Some(None),
            _ => None,
        };
        let old = self.keys.change_at(tick);
        self.keys.set(tick, key);
        let is_new = self.keys.change_at(tick) != old;
        dirty.other |= is_new;
        is_new
    }

    fn refresh_strip(&mut self, track: TrackId) {
        let mut strip: Vec<_> = (self.slots.values())
            .filter(|slot| slot.track == track)
            .cloned()
            .collect();
        // Two people may have chosen an instrument at the same time.
        let instruments = strip.iter().filter(|slot| slot.device.is_instrument());
        let instrument = instruments.max_by_key(|s| (s.created, s.id)).map(|s| s.id);
        strip.retain(|slot| !slot.device.is_instrument() || Some(slot.id) == instrument);
        strip.sort_by_key(|slot| (!slot.device.is_instrument(), slot.position, slot.id));
        let (mut midi, strip): (Vec<_>, Vec<_>) = strip
            .into_iter()
            .partition(|s| s.device.midi_effect().is_some());
        // Two people may both have filled the last place.
        midi.truncate(crate::MAX_MIDI_FX);
        if midi.is_empty() {
            self.midi_strips.remove(&track);
        } else {
            self.midi_strips.insert(track, midi);
        }
        if strip.is_empty() {
            self.strips.remove(&track);
        } else {
            self.strips.insert(track, strip);
        }
    }

    fn describe_source(&self, id: SourceId, document: &Document) -> Option<Source> {
        let record = document.record(id.0)?;
        let (kind, start, end) = match record.birth()? {
            Birth::Midi {
                copied_from,
                signature: (beats, unit),
            } => {
                let signature = TimeSignature::new(*beats, *unit).unwrap_or_default();
                // A source always holds its notes. If it were a value that the
                // writer of a note sets, the shorter of two could win.
                let notes = self.events.get(&id).map(|events| &events.notes);
                let last = notes.and_then(|notes| notes.iter().map(Note::end).max());
                let length = record.integer(Field::LENGTH).unwrap_or(0);
                let bar = signature.bar_length();
                let end = match last {
                    Some(last) if last > length => (last + bar - 1) / bar * bar,
                    _ => length,
                };
                let kind = SourceKind::Midi {
                    copied_from: *copied_from,
                    signature,
                };
                (kind, 0, end)
            }
            Birth::Recording(birth) => {
                let recording = Recording {
                    file: birth.file,
                    frames: birth.frames,
                    beat_zero: birth.beat_zero,
                    bpm: Bpm::new(birth.bpm).unwrap_or_default(),
                    tempo: record.tempo(birth.bpm),
                    author: birth.author,
                };
                let start = recording.tick_of(0.);
                let end = (recording.tempo).recording_end(recording.frames, recording.beat_zero);
                let kind = SourceKind::Recording(recording);
                (kind, start.ceil() as Ticks, end.floor() as Ticks)
            }
            _ => return None,
        };
        let start = start.clamp(-MAX_TIME, MAX_TIME - 1);
        Some(Source {
            id,
            kind,
            start,
            end: end.clamp(start + 1, MAX_TIME),
        })
    }

    fn refresh_clips(&mut self, ids: &BTreeSet<ClipId>, document: &Document, dirty: &mut Dirty) {
        for id in ids {
            let Some(record) = document.record(id.0) else {
                continue;
            };
            let clip = self.describe_clip(*id, record, document);
            self.with_deleted.remove(id);
            if let Some(folder) = clip
                .as_ref()
                .and_then(|c| self.including_deleted(c, document))
            {
                self.with_deleted.insert(*id, folder);
            }
            if clip.is_some() || record.is_deleted() {
                self.hidden.remove(id);
            } else {
                self.hidden.insert(*id);
            }
            dirty.tracks.extend(clip.as_ref().map(|clip| clip.track));
            let old = match clip {
                Some(clip) => self.clips.insert(*id, clip),
                None => self.clips.remove(id),
            };
            dirty.tracks.extend(old.map(|clip| clip.track));
        }
        self.refresh_loops(dirty);
    }

    /// The track whose instrument plays a region. It can be another one than its own
    /// where that plug-in has an owner, who makes files of the notes. Everybody has
    /// Moss's own instruments, so nobody does that for them, and older versions could
    /// leave such a region without any sound. On a main track it is that track itself.
    fn sound_from(&self, placement: &Placement) -> TrackId {
        let is_main = self
            .track(placement.track)
            .is_some_and(|track| track.kind == TrackKind::Bus);
        match !is_main && self.has_rendered_instrument(placement.sound_from) {
            true => placement.sound_from,
            false => placement.track,
        }
    }

    /// `None` if it is deleted or has nowhere to be.
    fn describe_clip(&self, id: ClipId, record: &Record, document: &Document) -> Option<Clip> {
        if record.is_deleted() {
            return None;
        }
        let Value::Placement(placement) = record.raw(Field::PLACEMENT) else {
            return None;
        };
        let on_main = match self.track(placement.track)?.kind {
            TrackKind::Bus => true,
            kind if kind.has_clips() => false,
            _ => return None,
        };
        let chosen = self.chosen(record, document);
        let takes = chosen
            .and_then(|it| Some((it, self.take_folder(it.folder)?)))
            .filter(|(_, folder)| folder.kind == TrackKind::Audio);
        let source = match takes {
            Some((chosen, folder)) => {
                let first = match chosen.choice {
                    Choice::Take(take) => Some(take),
                    Choice::Comp(id) => folder.comp(id)?.parts.first().map(|part| part.take),
                };
                let take = first.and_then(|take| folder.take(take));
                take.or(folder.takes.last())?.source
            }
            None => SourceId(record.object(Field::SOURCE)?),
        };
        let source = self.source(source)?;
        if on_main && !matches!(source.kind, SourceKind::Midi { .. }) {
            return None;
        }
        let follow_tempo = record.flag(Field::FOLLOW_TEMPO);
        let (kind, mut time) = match &source.kind {
            SourceKind::Midi { .. } => (
                TrackKind::Instrument,
                crate::time::tempo::ClipTime::default(),
            ),
            SourceKind::Recording(_) if follow_tempo => {
                (TrackKind::Audio, crate::time::tempo::ClipTime::default())
            }
            // It keeps its length in seconds, so it covers more beats if the
            // project is faster now.
            SourceKind::Recording(recording) => {
                let source = takes.map_or(&recording.tempo, |(_, folder)| &folder.tempo);
                (
                    TrackKind::Audio,
                    crate::time::tempo::ClipTime {
                        song: self.tempo.clone(),
                        source: source.clone(),
                        cuts: [None, None],
                        scale: None,
                    },
                )
            }
        };
        let stretch = if kind == TrackKind::Audio {
            Clip::limit_stretch(record.number(Field::STRETCH).unwrap_or(1.))
        } else {
            1.
        };
        time.scale = (stretch != 1.).then_some(stretch);
        let reverse = kind == TrackKind::Audio && record.flag(Field::REVERSE);
        let reversed = reverse
            && takes.is_none()
            && FlexMode::allows_reverse(self.track(placement.track)?.flex);
        let (whole_start, whole_end) = match takes {
            Some((_, folder)) => (folder.start, folder.end),
            _ => (source.start, source.end),
        };

        // A version is what one instrument has made of the notes.
        let pinned = record
            .object(Field::VERSION)
            .filter(|_| !on_main)
            .map(VersionId);
        let open_end = match pinned.and_then(|id| self.version(id)) {
            Some(version) => version.length.clamp(1, MAX_TIME),
            None => whole_end,
        };
        // Notes may be followed by silence, a recording ends where it ends.
        let (first, last) = match kind {
            TrackKind::Instrument => (-MAX_TIME, MAX_TIME),
            _ => (whole_start, whole_end),
        };
        let left = record.integer(Field::LEFT).unwrap_or(whole_start);
        let right = record.integer(Field::RIGHT);
        let mut from = left.clamp(first, last);
        let mut to = right.unwrap_or(open_end).clamp(first, last);
        if to <= from {
            // Two people have cut from both sides, and met.
            to = (from + SMALLEST_REPAIR).min(last);
            from = from.min(to - 1);
        }

        let source_tick = placement.source_tick.clamp(-MAX_TIME, MAX_TIME);
        let at = placement.at.clamp(-MAX_TIME, MAX_TIME);
        // The placement anchors the source boundary heard at that time.
        // Moving changes the anchor. A trim can change either edge independently.
        let mut start = if reversed {
            time.edge(at, to, source_tick)
        } else {
            match time.ratio() {
                Some(ratio) => at + ((from - source_tick) as f64 * ratio).round() as Ticks,
                None => time.edge(at, source_tick, from),
            }
        };
        if kind == TrackKind::Audio && !follow_tempo {
            let cut = |field, edge| match record.raw(field) {
                Value::Cut(tick, frames) if *tick == edge && frames.abs() <= 10. => {
                    Some((*tick, *frames))
                }
                _ => None,
            };
            time.cuts = [
                cut(Field::LEFT_FRACTION, from),
                cut(Field::RIGHT_FRACTION, to),
            ];
        }
        // Adjacent slices must round their common edge the same way.
        let pass = match record.raw(Field::PASS_LENGTH) {
            Value::PassLength { left, right, ticks }
                if kind == TrackKind::Audio && !follow_tempo && (*left, *right) == (from, to) =>
            {
                Some((*ticks).clamp(1, MAX_TIME))
            }
            _ => None,
        };
        let mut end = pass.map_or_else(|| time.edge(start, from, to).max(start + 1), |n| start + n);
        if start < 0 {
            // Somebody moved it to the start while somebody else pulled out its
            // left edge. What lies before the start of the project is not heard.
            if end <= 0 {
                end -= start;
            } else if reversed {
                let frames = time.song.frames_between(start, 0) / stretch;
                to = (time
                    .source
                    .tick_at(time.source.frames_at(to as f64) - frames)
                    .round() as Ticks)
                    .max(from + 1);
            } else {
                from = match time.ratio() {
                    Some(ratio) => from - (start as f64 / ratio).round() as Ticks,
                    None => time.source(start, from, 0.).round() as Ticks,
                }
                .min(to - 1);
            }
            start = 0;
        }
        let length = (end - start).clamp(1, MAX_TIME);
        let start = start.min(MAX_TIME - length);

        let fade = |field| {
            let ms = record.number(field).unwrap_or(0.0);
            ms.clamp(0.0, MAX_FADE_MS)
        };
        let gain = record.number(Field::GAIN).unwrap_or(0.0);
        let fade_out_ms = fade(Field::FADE_OUT);
        let fade_type = match record.integer(Field::FADE_TYPE) {
            Some(1) => crate::FadeType::X,
            Some(2) => crate::FadeType::EqP,
            Some(3) => crate::FadeType::XS,
            _ => crate::FadeType::Out,
        };
        Some(Clip {
            id,
            track: placement.track,
            start,
            length,
            kind,
            source: source.id,
            chosen,
            source_start: from,
            source_end: to,
            is_open_ended: right.is_none(),
            sound_from: self.sound_from(placement),
            above: None,
            looped: match record.raw(Field::LOOP) {
                Value::Loop(looped) => *looped,
                _ => Loop::Off,
            },
            repeats_until: start + length,
            name: record.text(Field::NAME).to_owned(),
            colour: record.colour(),
            muted: record.flag(Field::MUTED),
            gain_db: gain.clamp(-MAX_CLIP_GAIN_DB, MAX_CLIP_GAIN_DB),
            transpose: record.integer(Field::TRANSPOSE).unwrap_or(0).clamp(-24, 24) as i8,
            fine_tune: record
                .integer(Field::FINE_TUNE)
                .unwrap_or(0)
                .clamp(-100, 100) as i8,
            reverse,
            reversed,
            stretch,
            fade_in_curve: record
                .integer(Field::FADE_IN_CURVE)
                .unwrap_or(0)
                .clamp(-99, 99) as i8,
            fade_out_curve: record
                .integer(Field::FADE_OUT_CURVE)
                .unwrap_or(0)
                .clamp(-99, 99) as i8,
            fade_type,
            fade_in_ms: fade(Field::FADE_IN),
            fade_out_ms,
            follow_tempo,
            pinned,
            layer: placement.layer,
            fixed_pass: pass.is_some(),
            layer_offset: record
                .integer(Field::LAYER_OFFSET)
                .unwrap_or_default()
                .clamp(0, MAX_TIME),
            fade_in_before_ms: fade(Field::FADE_IN_BEFORE),
            fade_out_after_ms: fade(Field::FADE_OUT_AFTER),
            // An older Moss only knows the fade, and can have changed it since.
            comp_seam: record.flag(Field::COMP_SEAM)
                && (fade_type, fade_out_ms) == (crate::FadeType::X, crate::project::takes::SEAM_MS),
            cross_length: fade(Field::CROSS_LENGTH).min(fade_out_ms),
            time,
        })
    }

    /// Finds out where loops end, which depends on other clips.
    fn refresh_loops(&mut self, dirty: &mut Dirty) {
        #[cfg(any(test, feature = "clip-visits"))]
        super::LOOP_REFRESHES.set(super::LOOP_REFRESHES.get() + 1);
        self.end = self
            .clips
            .values()
            .map(Clip::end_with_fixed_loop)
            .max()
            .unwrap_or(0);

        let mut starts: BTreeMap<TrackId, Vec<Ticks>> = BTreeMap::new();
        self.open_loops.clear();
        for clip in self.clips.values() {
            if clip.looped != Loop::Off && clip.kind == TrackKind::Instrument && clip.is_open_ended
            {
                self.open_loops.push((clip.id, clip.source_end));
            }
            if clip.looped == Loop::UntilNext {
                starts.entry(clip.track).or_default();
            }
        }
        if !starts.is_empty() {
            for clip in self.clips.values() {
                if let Some(starts) = starts.get_mut(&clip.track) {
                    starts.push(clip.start);
                }
            }
            starts
                .values_mut()
                .for_each(|starts| starts.sort_unstable());
        }
        for clip in self.clips.values_mut() {
            let until = match clip.looped {
                Loop::UntilNext => {
                    let starts = &starts[&clip.track];
                    let next = starts.partition_point(|start| *start <= clip.start);
                    let next = starts.get(next).copied().unwrap_or(self.end);
                    next.max(clip.end())
                }
                _ => clip.end_with_fixed_loop(),
            };
            if until != clip.repeats_until {
                clip.repeats_until = until;
                dirty.tracks.insert(clip.track);
            }
        }

        let mut by_track: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for clip in self.clips.values() {
            if dirty.tracks.contains(&clip.track) {
                by_track.entry(clip.track).or_default().push(clip);
            }
        }
        self.placed.retain(|track, _| !dirty.tracks.contains(track));
        for (track, clips) in by_track {
            self.placed
                .insert(track, Placed::in_time(clips.iter().copied()));
        }
    }

    /// Lets each instrument inside a Summing Stack play what lies on the main track. `clips` are
    /// those that may have changed. Whether any track plays other regions than before.
    fn refresh_layers(&mut self, clips: &BTreeSet<ClipId>, dirty: &mut BTreeSet<TrackId>) -> bool {
        let mut mains = self
            .placed
            .iter()
            .filter(|&(&id, _)| self.tracks[&id].kind == TrackKind::Bus)
            .peekable();
        if mains.peek().is_none() && self.layers.is_empty() {
            return false;
        }
        let mut layers = BTreeMap::<_, Vec<_>>::new();
        for (&main, placed) in mains {
            for track in self.players(main) {
                let list = layers.entry(track).or_default();
                for place in placed {
                    let clip = &self.clips[&place.id];
                    if clips.contains(&clip.id) {
                        dirty.insert(track);
                    }
                    list.push(Clip {
                        above: Some(main),
                        track,
                        sound_from: track,
                        ..clip.clone()
                    });
                }
            }
        }
        for list in layers.values_mut() {
            list.sort_unstable_by_key(|clip| clip.id);
        }
        let mut old = std::mem::replace(&mut self.layers, layers);
        let mut any = false;
        for (&track, list) in &self.layers {
            if old.remove(&track).as_ref() != Some(list) {
                dirty.insert(track);
                any = true;
            }
        }
        dirty.extend(old.keys());
        any || !old.is_empty()
    }

    fn refresh_joined(&mut self, dirty: &BTreeSet<TrackId>) {
        self.joined
            .retain(|(track, _, _), _| !dirty.contains(track));
        for &track in dirty {
            if !self.track(track).is_some_and(|t| t.kind.has_clips()) {
                continue;
            }
            let own = self
                .placed
                .get(&track)
                .into_iter()
                .flatten()
                .map(|p| &self.clips[&p.id]);
            let layers = self.layers.get(&track).into_iter().flatten();
            let mut clips: Vec<_> = own
                .chain(layers)
                .filter(|c| c.kind == TrackKind::Instrument)
                .collect();
            let key = |c: &Clip| (c.sound_from, c.source);
            clips.sort_by_key(|c| key(c));
            for group in clips.chunk_by(|a, b| key(a) == key(b)) {
                // One alone goes on nowhere.
                if group.len() > 1 {
                    let (sound_from, source) = key(group[0]);
                    let halves = Halves::of(group.iter().copied());
                    self.joined.insert((track, sound_from, source), halves);
                }
            }
        }
    }
}

fn track(id: TrackId, kind: TrackKind, record: &Record) -> Track {
    let volume = record.number(Field::VOLUME).unwrap_or(0.0);
    let flex = match kind {
        TrackKind::Audio => record.integer(Field::FLEX).unwrap_or(0),
        _ => 0,
    };
    let output = record.entry(Field::OUTPUT);
    let wanted_output = output.and_then(|entry| match entry.value {
        Value::Object(to) => Some((entry.origin, TrackId(to))),
        _ => None,
    });
    Track {
        id,
        name: record.text(Field::NAME).to_owned(),
        kind,
        colour: record.colour(),
        order: record.integer(Field::ORDER).unwrap_or(0),
        created: 0,
        volume_db: volume.clamp(MIN_VOLUME_DB, MAX_VOLUME_DB),
        pan: record.number(Field::PAN).unwrap_or(0.0).clamp(-1.0, 1.0),
        muted: record.flag(Field::MUTED),
        flex: FlexMode::from_number(flex),
        flex_before: FlexMode::from_number(flex.saturating_neg()),
        // The routes are worked out when all tracks are there.
        output: None,
        input: None,
        wanted_input: record.entry(Field::INPUT).and_then(|entry| {
            let Value::Strip(from, pair) = entry.value else {
                return None;
            };
            let slot = SlotId(record.object(Field::INPUT_SLOT)?);
            (kind == TrackKind::Bus && (1..16).contains(&pair)).then_some((
                entry.origin,
                from,
                slot,
                pair as u8,
            ))
        }),
        no_output: record.flag(Field::OUTPUT),
        stack: None,
        is_shown: kind.has_clips() || record.flag(Field::SHOWN),
        ignores_automation: record.flag(Field::IGNORES_AUTOMATION),
        wanted_output,
    }
}

/// The main output with what people have set. It is the last strip, and below all
/// tracks if it is shown there.
pub(crate) fn main_output(record: Option<&Record>) -> Track {
    let empty = Record::default();
    let record = record.unwrap_or(&empty);
    let name = match record.text(Field::NAME) {
        "" => "Stereo Out",
        name => name,
    };
    Track {
        name: name.to_owned(),
        order: record.integer(Field::ORDER).unwrap_or(i64::MAX),
        created: 0,
        wanted_output: None,
        ..track(TrackId::OUTPUT, TrackKind::Output, record)
    }
}

fn slot(id: SlotId, record: &Record) -> Option<Slot> {
    if record.is_deleted() {
        return None;
    }
    slot_settings(id, record)
}

pub(crate) fn slot_settings(id: SlotId, record: &Record) -> Option<Slot> {
    let Value::Strip(track, position) = record.raw(Field::STRIP) else {
        return None;
    };
    let device = match record.raw(Field::BIRTH) {
        Value::Birth(Birth::Slot(device)) => device.as_ref(),
        Value::Raw(_) => &Device::Unknown,
        _ => return None,
    };
    Some(Slot {
        id,
        track: *track,
        device: device.clone(),
        bypassed: record.flag(Field::BYPASSED),
        side_chain: None,
        plugin_build: match record.raw(Field::PLUGIN_BUILD) {
            Value::PluginBuild(bytes) => Some(*bytes),
            _ => None,
        },
        output_names: record
            .text(Field::OUTPUT_NAMES)
            .lines()
            .take(16)
            .map(str::to_owned)
            .collect(),
        wanted_side_chain: record.entry(Field::SIDE_CHAIN).and_then(|entry| {
            let Value::Object(id) = entry.value else {
                return None;
            };
            let moved = record.entry(Field::STRIP)?.origin;
            Some((entry.origin.max(moved), TrackId(id)))
        }),
        state: record.file(Field::STATE),
        owner: match device {
            Device::Plugin(_) | Device::Unknown => record.object(Field::OWNER).map(PersonId),
            Device::BuiltIn(_) | Device::MidiFx(_) | Device::Instrument { .. } => None,
        },
        knobs: match device {
            Device::Plugin(_) | Device::Unknown => BTreeMap::new(),
            Device::BuiltIn(_) | Device::MidiFx(_) | Device::Instrument { .. } => record.knobs(),
        },
        macro_names: Field::MACRO_NAMES.map(|name| record.text(name).to_owned()),
        preset: record.text(Field::PRESET).to_owned(),
        position: *position,
        created: record.created(),
    })
}

fn hold(record: &Record) -> Hold {
    Hold {
        from: record.object(Field::HOLD_FROM),
        to: record.object(Field::HOLD_TO),
    }
}

fn note(id: NoteId, document: &Document) -> Option<Note> {
    let record = document.record(id.0)?;
    let Some(Birth::Note {
        start,
        length,
        key,
        velocity,
        ..
    }) = record.birth()
    else {
        return None;
    };
    if record.is_deleted() {
        return None;
    }
    let small = |field, born: u8| record.integer(field).unwrap_or(born.into());
    let start = record.integer(Field::START).unwrap_or(*start);
    let start = start.clamp(0, MAX_TIME - 1);
    let length = record.integer(Field::LENGTH).unwrap_or(*length);
    let hold = hold(record);
    let least = i64::from(hold.from.is_none());
    Some(Note {
        id,
        hold,
        start,
        length: length.clamp(1, MAX_TIME - start),
        key: small(Field::KEY, *key).clamp(0, 127) as u8,
        velocity: small(Field::VELOCITY, *velocity).clamp(least, 127) as u8,
    })
}

pub(crate) fn control(id: ControlId, document: &Document) -> Option<Control> {
    let record = document.record(id.0)?;
    let Some(Birth::Control {
        tick, kind, amount, ..
    }) = record.birth()
    else {
        return None;
    };
    let tick = record.integer(Field::START).unwrap_or(*tick);
    let amount = record.number(Field::AMOUNT).map_or(*amount, |n| n as f32);
    (!record.is_deleted()).then(|| Control {
        id,
        hold: hold(record),
        tick: tick.clamp(0, MAX_TIME),
        kind: *kind,
        amount: kind.limit(amount),
        bend: match kind.motion() {
            Motion::Step => Bend::STRAIGHT,
            _ => record.bend(),
        },
    })
}

fn flex_marker(id: FlexId, document: &Document) -> Option<FlexMarker> {
    let record = document.record(id.0)?;
    let Some(Birth::FlexMarker {
        frame, heard_at, ..
    }) = record.birth()
    else {
        return None;
    };
    (!record.is_deleted()).then(|| FlexMarker {
        id,
        frame: *frame,
        heard_at: record.integer(Field::START).unwrap_or(*heard_at),
        pitch_end: record.flag(Field::PITCH_END),
    })
}

impl ControlKind {
    /// The nearest amount that this kind can have.
    pub(crate) fn limit(self, amount: f32) -> f32 {
        let low = if self == Self::PitchBend { -1.0 } else { 0.0 };
        if amount.is_nan() {
            0.0
        } else {
            amount.clamp(low, 1.0)
        }
    }
}

fn version(id: VersionId, birth: &VersionBirth, record: &Record) -> Version {
    Version {
        id,
        source: birth.source,
        slots: birth.slots.clone(),
        recipe: RenderFingerprint {
            full: birth.recipe,
            without_tempo: birth.music,
        },
        file: birth.file,
        outputs: (1..16)
            .filter_map(|i| Some((i, record.file(Field::output_file(i))?)))
            .collect(),
        gain: match birth.gain {
            gain if gain.is_finite() => gain.clamp(0.0, 1_000.0),
            _ => 1.0,
        },
        bpm: Bpm::new(birth.bpm).unwrap_or_default(),
        tempo: record.tempo(birth.bpm),
        beat_zero: birth.beat_zero,
        frames: birth.frames,
        length: birth.length,
        name: record.text(Field::NAME).to_owned(),
    }
}

impl Project {
    fn refresh_chords(&mut self, doc: &Document, mut ids: BTreeSet<ObjectId>) {
        // A neighbour may have moved away. Read the uncut lengths again.
        ids.extend(self.chords.drain(..).map(|c| c.id.0));
        ids.extend(self.hidden_chords.values().flatten().map(|id| id.0));
        self.hidden_chords.clear();
        let mut spans = Vec::new();
        for id in ids {
            let Some(r) = doc.record(id).filter(|r| !r.is_deleted()) else {
                continue;
            };
            let Some(&Birth::Chord {
                start,
                length,
                chord,
                author,
            }) = r.birth()
            else {
                continue;
            };
            let origin = r.integer(Field::START).unwrap_or(start);
            let start = origin
                .saturating_add(r.integer(Field::LEFT).unwrap_or(0))
                .max(0);
            let end = origin
                .saturating_add(r.integer(Field::RIGHT).unwrap_or(length))
                .min(MAX_TIME);
            if end <= start {
                continue;
            }
            let chord = match r.raw(Field::CHORD) {
                Value::Chord(value) => *value,
                _ => chord,
            };
            spans.push((
                r.created(),
                ChordSpan {
                    id: ChordId(id),
                    start,
                    length: end - start,
                    chord: chord.repaired(),
                    author,
                },
            ));
        }
        spans.sort_unstable_by_key(|(created, c)| (c.start, *created, c.id));
        for (_, span) in spans {
            if let Some(last) = self.chords.last_mut() {
                if last.start == span.start {
                    self.hidden_chords
                        .entry(span.start)
                        .or_default()
                        .push(last.id);
                    *last = span;
                    continue;
                }
                last.length = last.length.min(span.start - last.start);
            }
            self.chords.push(span);
        }
    }
}
