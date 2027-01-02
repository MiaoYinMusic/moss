//! What a project is now, without how it became so. Templates are made of this.
//!
//! ```text
//!  Editor ── Snapshot ──► Rock.moss     a template: an ordinary project folder
//!                             │         in which nothing has happened yet
//!                         Snapshot ──►  Song.moss, a new project
//! ```
//!
//! A snapshot has everything that the project shows and plays, and nothing else: no
//! deleted music, no older recordings, no steps to undo, nobody who worked on it, and no
//! server. It is written as a few [`ChangeKind::Automatic`] changes with the same values that
//! every other change has, so each Moss that can read the song can read these.
//!
//! Objects keep their ids: they are random numbers, other objects and the names of renders
//! are made from them, and what tells two shared projects apart is their invitation. Changes
//! get new ones, so two projects from one template have none in common.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::Duration;

use crate::change::{Author, Change, ChangeKind, Write};
use crate::change_table::Record;
use crate::edit::slots::FIRST_STATE;
use crate::history::is_quiet;
use crate::project::id::random_session;
use crate::project::value::{Birth, Value};
use crate::project_file::ASIDE;
use crate::project_folder::{LOG, Settings, remove_folder};
use crate::{
    Automated, ChangeId, Clip, Clock, Document, EditError, Editor, Field, FileHash, FolderError,
    ObjectId, PersonId, Project, ProjectFolder, Slot, SlotId, SourceId, SourceKind, TrackId,
    project_file,
};

/// No change may be larger than what a server passes on, see `LIMIT` in `editor.rs`.
/// The sizes here are a little too large, and this leaves room for the rest.
const PART: usize = 2 * 1024 * 1024;
/// More than a write needs besides its value.
const WRITE_BYTES: usize = 56;

/// Everything that a project shows and plays.
pub struct Snapshot {
    writes: Vec<Write>,
    /// Who all of it belongs to.
    person: PersonId,
    files: BTreeSet<FileHash>,
    settings: Settings,
}

impl Editor {
    /// The project as it is now. All of it belongs to somebody whom nobody knows.
    pub fn snapshot(&self) -> Result<Snapshot, EditError> {
        let settings = self.folder().map(|folder| folder.local().settings());
        Snapshot::of(
            self.document(),
            self.project(),
            self.me(),
            PersonId::generate(),
            settings.unwrap_or_default(),
        )
    }
}

impl Snapshot {
    /// Of the project in this folder, which nobody has to have opened, for a project of
    /// `person`. Nothing is written there.
    pub fn read(path: &Path, person: PersonId) -> Result<Self, FolderError> {
        let contents = ProjectFolder::read(path)?;
        let document = contents.document();
        let local = contents.local.filter(|_| !contents.is_damaged);
        let local = local.ok_or_else(|| FolderError::Damaged(path.to_owned()))?;
        let project = Project::of(&document);
        // Only a newer Moss can have written what cannot be read.
        Self::of(&document, &project, local.person, person, local.settings())
            .map_err(|_| FolderError::TooNew)
    }

    fn of(
        document: &Document,
        project: &Project,
        me: PersonId,
        person: PersonId,
        settings: Settings,
    ) -> Result<Self, EditError> {
        let is_gone = |record: &Record| {
            record.is_deleted()
                || matches!(record.raw(Field::STRIP), Value::Strip(track, _)
                    if project.track(*track).is_none())
        };
        let is_unknown =
            |record: &Record| matches!(record.raw(Field::BIRTH), Value::Raw(_)) && !is_gone(record);
        if document.objects().any(|(_, record)| is_unknown(record)) {
            return Err(EditError::Impossible(
                "a newer Moss has added something to this project; update Moss and try again",
            ));
        }
        let mut gathering = Gathering {
            document,
            project,
            me,
            person,
            mine: BTreeSet::new(),
            kept: BTreeMap::new(),
        };
        gathering.gather();
        let mut settings = settings;
        settings
            .inputs
            .retain(|track, _| project.track(*track).is_some());
        let writes = gathering.writes();
        Ok(Self {
            files: writes.iter().filter_map(|w| file_of(&w.value)).collect(),
            writes,
            person,
            settings,
        })
    }

    #[cfg(test)]
    pub(crate) fn into_writes(self) -> Vec<Write> {
        self.writes
    }

    /// The recordings, renders and settings that it needs.
    pub fn files(&self) -> &BTreeSet<FileHash> {
        &self.files
    }

    /// Checks the files that would be copied. A missing file is left out, as in `write`.
    pub fn check_files(&self, files: &Path) -> Result<(), FolderError> {
        let error = |error| FolderError::Io(files.to_owned(), error);
        for name in project_file::named_files(files, &self.files).map_err(error)? {
            project_file::open(&files.join(name)).map_err(error)?;
        }
        Ok(())
    }

    /// Writes a new project. Nothing is at `path` before all of it is there. `files` is the
    /// folder that has its files, and `label` what the history says about it. If `replace` is
    /// set, what is there already goes away, unless somebody has it open. What comes there
    /// while this copies always stays, and then this fails.
    ///
    /// It leaves out files that are missing.
    pub fn write(
        self,
        path: &Path,
        name: &str,
        label: &str,
        files: &Path,
        replace: bool,
    ) -> Result<(), FolderError> {
        self.write_if(path, name, label, files, replace, || true)
    }

    /// Like [`Self::write`], but asks `publish` before moving a staged folder into place.
    /// If it refuses, the staged folder is discarded.
    pub fn write_if(
        mut self,
        path: &Path,
        name: &str,
        label: &str,
        files: &Path,
        replace: bool,
        publish: impl FnOnce() -> bool,
    ) -> Result<(), FolderError> {
        let folder = path.parent().unwrap_or(Path::new(""));
        bring_back(folder);
        remove_unfinished(folder);
        let taken = || FolderError::AlreadyExists(path.to_owned());
        let id = || project_file::id_at(path).ok();
        let old = id();
        if !replace && old.is_some() {
            return Err(taken());
        }
        // A window that shows the old one would go on writing into nothing.
        let _closed = match old {
            Some(_) => Some(ProjectFolder::keep_closed(path)?),
            None => None,
        };
        self.writes.push(Write {
            object: ObjectId::PROJECT,
            field: Field::NAME,
            value: name.into(),
            origin: None,
        });
        let unfinished = folder.join(format!("{UNFINISHED}{}", ulid::Ulid::generate()));
        let error = |error| FolderError::Io(path.to_owned(), error);
        // Nobody takes it for the rest of a crash while `_new` lives.
        let written = self.write_to(&unfinished, label, files);
        let written = written.map_err(|problem| match problem {
            // Nobody knows the unfinished folder.
            FolderError::Io(_, cause) => error(cause),
            other => other,
        });
        let written = written.and_then(|_new| {
            // Windows renames no folder while something in it is open. That goes for one that
            // somebody opens now, too.
            #[cfg(windows)]
            drop((_new, _closed));
            let now = id();
            if now.is_some() && now != old {
                return Err(taken());
            }
            if !publish() {
                return Err(FolderError::Cancelled);
            }
            match now {
                // Never onto a folder with something in it.
                None => project_file::rename_folder(&unfinished, path).map_err(error),
                Some(_) => project_file::exchange(&unfinished, path).map_err(error),
            }
        });
        remove_folder(&unfinished);
        written
    }

    fn write_to(
        self,
        path: &Path,
        label: &str,
        files: &Path,
    ) -> Result<ProjectFolder, FolderError> {
        let error = |error| FolderError::Io(path.to_owned(), error);
        let mut folder = ProjectFolder::create(path, self.person)?;
        folder
            .update_local(|local| local.set_settings(self.settings))
            .map_err(error)?;
        project_file::copy_named(files, &folder.files(), &self.files).map_err(error)?;
        for change in changes(self.writes, self.person, label) {
            folder.append(&change, true).map_err(error)?;
        }
        folder.flush().map_err(error)?;
        Ok(folder)
    }
}

/// What a crash has left of a project that was being written begins with this.
const UNFINISHED: &str = ".moss-unfinished-";

/// What is older than this, nobody is just moving to its place.
const MOVED: Duration = Duration::from_secs(60);

/// Whoever moves a project to its place on Windows cannot lock it meanwhile. Its log has just
/// been written then, and that of a crash is older.
#[cfg(windows)]
fn may_be_left(log: &Path) -> bool {
    let written = log.metadata().and_then(|meta| meta.modified());
    let age = written.ok().and_then(|time| time.elapsed().ok());
    age.is_some_and(|age| age > MOVED)
}

#[cfg(unix)]
fn may_be_left(log: &Path) -> bool {
    log.exists()
}

/// A project that somebody is writing is locked, as soon as it has a log.
fn remove_unfinished(folder: &Path) {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    for entry in entries {
        let name = entry.file_name();
        let is_unfinished = name.to_str().is_some_and(|it| it.starts_with(UNFINISHED));
        if is_unfinished && may_be_left(&entry.path().join(LOG)) {
            ProjectFolder::remove(&entry.path());
        }
    }
}

/// Where a disk cannot exchange two names, a crash can leave a template under a name that nobody
/// sees, see [`project_file::exchange`]. It gets its own back, or goes away if the new one is
/// there.
pub fn bring_back(folder: &Path) {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    for entry in entries {
        let name = entry.file_name();
        let aside = name.to_str().and_then(|name| name.strip_prefix(ASIDE));
        let Some((id, name)) = aside.and_then(|name| name.split_once('-')) else {
            continue;
        };
        let since = ulid::Ulid::from_string(id).map(|id| id.datetime().elapsed());
        if !matches!(since, Ok(Ok(age)) if age > MOVED) {
            continue;
        }
        let path = folder.join(name);
        match project_file::id_at(&path) {
            Ok(_) => ProjectFolder::remove(&entry.path()),
            Err(_) => drop(project_file::rename_folder(&entry.path(), &path)),
        }
    }
}

/// All values as steps that nobody can undo. The history shows only the last one: before that,
/// not everything is there.
fn changes(writes: Vec<Write>, person: PersonId, label: &str) -> Vec<Change> {
    let quiet = writes.iter().filter(|write| is_quiet(write));
    let quiet: HashSet<_> = quiet.map(|write| write.object).collect();
    let (first, last): (Vec<_>, Vec<_>) =
        { writes.into_iter() }.partition(|write| quiet.contains(&write.object));
    let mut parts = in_parts(first);
    parts.extend(in_parts(last));

    let session = random_session();
    let mut clock = Clock::system();
    let mut document = Document::default();
    let count = parts.len();
    let mut changes = Vec::with_capacity(count);
    for (index, writes) in parts.into_iter().enumerate() {
        let id = ChangeId {
            time: clock.next(),
            session,
        };
        let author = Author {
            person,
            agent: None,
        };
        let is_last = index + 1 == count;
        let label = if is_last { label } else { FIRST_STATE };
        let mut change = Change::new(id, author, ChangeKind::Automatic, label);
        change.writes = writes;
        document.merge(&change);
        changes.push(change);
    }
    // A region can come before the track that it lies on.
    for change in &mut changes {
        change.finish(0, &document);
    }
    changes
}

fn in_parts(writes: Vec<Write>) -> Vec<Vec<Write>> {
    let mut parts: Vec<Vec<Write>> = Vec::new();
    let mut room = 0;
    for write in writes {
        let size = WRITE_BYTES + write.value.append_to(Vec::new()).len();
        match parts.last_mut() {
            Some(part) if size <= room => part.push(write),
            _ => {
                parts.push(vec![write]);
                room = PART;
            }
        }
        room = room.saturating_sub(size);
    }
    parts
}

fn file_of(value: &Value) -> Option<FileHash> {
    match value {
        Value::File(file) => Some(*file),
        Value::Zone(zone) => Some(zone.file),
        Value::Birth(Birth::Recording(birth)) => Some(birth.file),
        Value::Birth(Birth::Version(birth)) => Some(birth.file),
        Value::Birth(Birth::Print(birth)) => Some(birth.file),
        _ => None,
    }
}

/// Finds what belongs to the project as it is, object by object.
struct Gathering<'a> {
    document: &'a Document,
    project: &'a Project,
    me: PersonId,
    person: PersonId,
    /// The plug-ins that `person` gets, see [`Self::claim`].
    mine: BTreeSet<ObjectId>,
    /// With the change that has given each value first.
    kept: BTreeMap<ObjectId, Vec<(Field, Value, ChangeId)>>,
}

impl Gathering<'_> {
    fn gather(&mut self) {
        let project = self.project;
        self.keep(ObjectId::PROJECT);
        self.keep(TrackId::OUTPUT);
        for (id, _) in self.document.objects() {
            if id.as_signature().is_some() {
                self.keep(id);
            }
        }
        project.markers.iter().for_each(|it| self.keep(it.id));
        project.song_sections.iter().for_each(|it| self.keep(it.id));
        project.chords.iter().for_each(|it| self.keep(it.id));
        self.mixer();
        for clip in project.clips.values() {
            self.keep(clip.id);
            self.region(clip);
        }
        // Only now, because one region can still play a take that is gone from the others.
        for folder in project.clips.values().filter_map(|it| project.takes_of(it)) {
            self.names(folder);
        }
        for clip in project.all_played() {
            for source in project.sources_of(clip) {
                if project.recording(source).is_none() {
                    self.versions(&Clip {
                        source,
                        ..clip.clone()
                    });
                }
            }
        }
        self.prints();
    }

    fn mixer(&mut self) {
        let project = self.project;
        // A new track gets the colour that comes after all that were ever there, and a track
        // whose folder is gone stands where that was.
        for track in project.births.0.keys() {
            match project.track(*track) {
                Some(_) => self.keep(*track),
                None => self.mark(*track, &[Field::ORDER, Field::STACK]),
            }
        }
        // A region can go on with the instrument of a track that has been deleted.
        let played: BTreeSet<_> = project.clips.values().map(|clip| clip.sound_from).collect();
        for (track, slots) in project.midi_strips.iter().chain(&project.strips) {
            if project.track(*track).is_some() || played.contains(track) {
                self.claim(slots);
                slots.iter().for_each(|slot| self.keep(slot.id));
            }
        }
        for (zone, (slot, _)) in &project.zones {
            if self.has(*slot) && project.zone(*zone).is_some() {
                self.keep(*zone);
            }
        }
        for send in project.sends.values() {
            if [send.track, send.to].map(|id| project.track(id).is_some()) == [true; 2] {
                self.keep(send.id);
            }
        }
        for group in project.groups.groups.keys() {
            self.keep(*group);
        }
        for (group, track) in &project.groups.memberships {
            if self.has(*group) && project.track(*track).is_some() {
                self.keep(ObjectId::membership(*group, *track));
            }
        }
        for (of, points) in &project.points {
            let is_there = match *of {
                Automated::Tempo => true,
                Automated::Volume(id) | Automated::Pan(id) | Automated::Mute(id) => {
                    project.track(id).is_some()
                }
                Automated::Level(id) => self.has(id),
                Automated::Knob(id, _) | Automated::Parameter(id, _) => self.has(id),
            };
            if is_there {
                points.list.iter().for_each(|point| self.keep(point.id));
            }
        }
    }

    /// Which plug-ins of a strip belong to the person of the new project: their own. All others
    /// belong to nobody, so everybody can use them who has them.
    ///
    /// But two that belonged to different people never get the same owner if they stand next to
    /// each other. They would need a new render together, and perhaps nobody can make it.
    fn claim(&mut self, slots: &[Slot]) {
        let mut last = None;
        for slot in slots.iter().filter(|slot| slot.device.plugin().is_some()) {
            let mut is_mine = slot.owner == Some(self.me);
            if !slot.bypassed {
                is_mine = last.map_or(is_mine, |(owner, was_mine)| {
                    was_mine == (owner == slot.owner)
                });
                last = Some((slot.owner, is_mine));
            }
            if is_mine {
                self.mine.insert(slot.id.0);
            }
        }
    }

    /// The music that a region holds, even with nobody to play it.
    fn region(&mut self, clip: &Clip) {
        let project = self.project;
        if let Some(folder) = project.takes_of(clip) {
            self.folder(folder);
        }
        for source in project.sources_of(clip) {
            self.source(source);
        }
    }

    fn folder(&mut self, folder: &crate::TakeFolder) {
        self.keep(folder.id);
        folder.takes.iter().for_each(|take| self.keep(take.id));
        for comp in &folder.comps {
            self.keep(comp.id);
            for part in self.project.comp_parts.get(&comp.id).into_iter().flatten() {
                self.keep(*part);
            }
        }
    }

    /// The names of the takes and comps count the deleted ones.
    fn names(&mut self, folder: &crate::TakeFolder) {
        if let Some(members) = self.project.members.get(&folder.id) {
            members.takes.iter().for_each(|take| self.mark(*take, &[]));
            members.comps.iter().for_each(|comp| self.mark(*comp, &[]));
        }
    }

    fn source(&mut self, source: SourceId) {
        self.keep(source);
        let Some(events) = self.project.events.get(&source) else {
            return;
        };
        events.notes.iter().for_each(|note| self.keep(note.id));
        events.controls.iter().for_each(|it| self.keep(it.id));
        events.flex.iter().for_each(|marker| self.keep(marker.id));
        for from in events.pitches.keys() {
            self.keep(ObjectId::pitch(source, *from));
        }
    }

    /// The renders that are heard instead of an instrument.
    fn versions(&mut self, clip: &Clip) {
        let project = self.project;
        for pass in project.render_passes(clip) {
            let versions = [
                project.version_at(clip, pass),
                project.whole_version(clip, pass),
            ];
            for (version, _) in versions.into_iter().flatten() {
                self.keep(version.id);
                // A replaced instrument can still stand in for this player.
                if clip.above.is_some()
                    && let Some(slot) = version.slots.first()
                    && project.removed.0.get(slot) == Some(&clip.track)
                {
                    self.mark(*slot, &[Field::STRIP]);
                }
                // Nothing leads to an older render without the sources that lie between.
                let mut source = clip.source;
                while source != version.source
                    && let Some(SourceKind::Midi {
                        copied_from: Some(original),
                        ..
                    }) = project.source(source).map(|s| &s.kind)
                {
                    source = *original;
                    self.keep(source);
                }
            }
        }
    }

    fn prints(&mut self) {
        let project = self.project;
        for track in project.tracks.keys() {
            let segments = project.segments(*track);
            if segments.is_empty() {
                continue;
            }
            for passage in project.passages(*track) {
                for segment in &segments {
                    if let Some(print) = project.exact_print(&passage, segment) {
                        self.keep(print.id);
                    }
                    // Also behind an exact one: the recipe of what this strip steers names the
                    // newest that differs only behind the end.
                    let older = project.older_print(&passage, segment, |_| false, |_| true);
                    for printed in older.into_iter().flatten() {
                        self.keep(printed.print);
                    }
                }
            }
        }
    }

    fn has(&self, id: impl Into<ObjectId>) -> bool {
        self.kept.contains_key(&id.into())
    }

    fn keep(&mut self, id: impl Into<ObjectId>) {
        let id = id.into();
        if self.has(id) {
            return;
        }
        if let Some(record) = self.document.record(id) {
            let values = record.entries().filter_map(|(field, entry)| {
                let value = self.value(id, field, &entry.value)?;
                Some((field, value, entry.origin))
            });
            let mut values: Vec<_> = values.collect();
            // One that belonged to nobody can become mine, too.
            if self.mine.contains(&id) && !values.iter().any(|(field, ..)| *field == Field::OWNER) {
                values.push((Field::OWNER, Value::Object(self.person.0), record.created()));
            }
            self.kept.insert(id, values);
        }
    }

    /// Only that something was there which is deleted, and nothing about it.
    fn mark(&mut self, id: impl Into<ObjectId>, more: &[Field]) {
        let id = id.into();
        if self.has(id) {
            return;
        }
        if let Some(record) = self.document.record(id) {
            let is_mark =
                |field| [Field::BIRTH, Field::DELETED].contains(&field) || more.contains(&field);
            let values = record.entries().filter(|(field, _)| is_mark(*field));
            let values = values.map(|(field, entry)| (field, entry.value.clone(), entry.origin));
            let values = values.collect();
            self.kept.insert(id, values);
        }
    }

    /// The value in the new project, where everything belongs to one person.
    fn value(&self, id: ObjectId, field: Field, value: &Value) -> Option<Value> {
        let mut value = value.clone();
        match &mut value {
            // A region that has had takes says so. New ones must not get the ids of the old.
            Value::Unset if field != Field::TAKE => return None,
            Value::Flag(false) if field == Field::DELETED => return None,
            Value::Object(owner) if field == Field::OWNER => {
                let is_slot = self.project.slot(SlotId(id)).is_some();
                if is_slot && !self.mine.contains(&id) {
                    return None;
                }
                *owner = self.person.0;
            }
            Value::Birth(Birth::Recording(birth)) => birth.author = self.person,
            Value::Birth(Birth::Marker { author, .. } | Birth::Chord { author, .. }) => {
                *author = self.person;
            }
            _ => {}
        }
        Some(value)
    }

    /// Of what is not there any more, no region says that it plays it.
    fn finish_regions(&mut self) {
        for clip in self.project.clips.values() {
            let folder = clip.chosen.map(|chosen| chosen.folder);
            let source = clip.source.0;
            let is_there = |id| self.kept.contains_key(&id);
            let changed = self.kept[&clip.id.0].iter().map(|(field, value, origin)| {
                let value = match (*field, value) {
                    (Field::TAKE, Value::Object(_)) if folder.is_none() => Value::Unset,
                    // An older Moss plays this one instead of the takes.
                    (Field::SOURCE, Value::Object(old)) if !is_there(*old) => Value::Object(source),
                    (_, value) => value.clone(),
                };
                (*field, value, *origin)
            });
            let changed = changed.collect();
            self.kept.insert(clip.id.0, changed);
        }
    }

    /// Sorted, so that nothing in the file depends on chance.
    fn writes(mut self) -> Vec<Write> {
        self.finish_regions();
        // Who came first still decides, but not when that was, and in whose session.
        let origins = self.kept.values().flatten().map(|(_, _, origin)| *origin);
        let origins: BTreeSet<_> = origins.filter(|it| *it != ChangeId::NOBODY).collect();
        let places: HashMap<_, _> = origins.into_iter().zip(1..).collect();
        let mut writes = Vec::new();
        for (object, mut values) in self.kept {
            values.sort_by_key(|(field, ..)| *field);
            for (field, value, origin) in values {
                if (object, field) == (ObjectId::PROJECT, Field::NAME) {
                    continue;
                }
                let place = places.get(&origin).copied();
                writes.push(Write {
                    object,
                    field,
                    value,
                    origin: Some(
                        place.map_or(ChangeId::NOBODY, |time| ChangeId { time, session: 0 }),
                    ),
                });
            }
        }
        writes
    }
}
