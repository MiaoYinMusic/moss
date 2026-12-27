//! What a frozen track plays, and when that changes over.
//!
//! It plays the file of `freeze.rs`, and none of its plug-ins runs. That lasts as long as the
//! file sounds like the track and nobody has unfrozen it. Then its plug-ins start again, and
//! until they play or have failed, the file goes on. So nothing is silent in between, except
//! after a change of the tempo, where the file would run out of step.
//!
//! During a recording nobody hears anything else than before, so nothing changes over.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::sync::Arc;

use moss_media_files::Sound;
use moss_project_model::{Dirty, FreezeKey, Project, TrackId};

use super::background_task::Task;
use super::freeze::{files_in, name_of, why_in_use};
use super::{FreezeState, Sounds, Surroundings};
use crate::playback_plan::{Need, needs_of};
use crate::state::Core;
use crate::{Job, JobKind, Notice, Offer, SAMPLE_RATE, Session, SessionError};

/// How many files are read at the same time.
const READERS: usize = 4;

/// The tracks with a file of their own.
#[derive(Default)]
pub(super) struct FrozenTracks {
    tracks: BTreeMap<TrackId, Frozen>,
}

struct Frozen {
    key: FreezeKey,
    /// Interleaved stereo at [`SAMPLE_RATE`]. Only while it can be played.
    sound: Option<Arc<[f32]>>,
    reading: Option<Task<Arc<[f32]>>>,
    plays: Plays,
    /// Whether it sounds like the track.
    fits: bool,
    /// What steered the track at the last look. An edit can take that away from it.
    steering: BTreeSet<TrackId>,
    is_in_time: bool,
    /// Somebody has unfrozen it, or it could not be read.
    is_deleted: bool,
}

enum Plays {
    Live,
    /// Silence as long as it is not in memory.
    File,
    /// The file as well, until the plug-ins play and all that they need is there. `None` until
    /// they play.
    FileUntil(Option<Vec<Need>>),
}

impl Frozen {
    fn new(key: FreezeKey, sound: Option<Arc<[f32]>>) -> Self {
        Self {
            key,
            sound,
            reading: None,
            plays: Plays::File,
            fits: true,
            steering: BTreeSet::new(),
            is_in_time: true,
            is_deleted: false,
        }
    }

    /// Whether it should play its file.
    fn is_wanted(&self) -> bool {
        self.fits && !self.is_deleted
    }

    /// Whether it still has to be read.
    fn is_missing(&self) -> bool {
        self.is_wanted() && self.sound.is_none()
    }

    fn is_frozen(&self) -> bool {
        self.is_wanted() && matches!(self.plays, Plays::File)
    }

    fn look_at(&mut self, project: &Project, track: TrackId) {
        self.is_in_time = self.key.is_in_time(project);
        self.fits = self.is_in_time && project.freeze_key(track) == Some(self.key);
        self.steering = project.steering(track);
    }

    fn has_to_look(&self, track: TrackId, dirty: &Dirty) -> bool {
        dirty.time
            || dirty.other
            || dirty.tracks.contains(&track)
            || !self.steering.is_disjoint(&dirty.tracks)
    }

    /// What is different for the plan after a step.
    fn heard(&self) -> (u8, bool) {
        let plays = match self.plays {
            Plays::Live => 0,
            Plays::File => 1,
            Plays::FileUntil(_) => 2,
        };
        (plays, self.sound.is_some())
    }
}

impl FrozenTracks {
    /// Once, when the project is there, and when another alternative is open.
    pub fn open(&mut self, core: &mut Core) {
        let mut before = std::mem::take(&mut self.tracks);
        let files = core.freeze_folder().map(|folder| files_in(&folder));
        let project = core.editor.project();
        for (track, key, _) in files.and_then(Result::ok).unwrap_or_default() {
            // What both play goes on.
            let sound = before.remove(&track).filter(|it| it.key == key);
            let mut frozen = Frozen::new(key, sound.and_then(|it| it.sound));
            frozen.look_at(project, track);
            if !frozen.fits || why_in_use(core, track).is_some() {
                frozen.plays = Plays::Live;
            }
            self.tracks.insert(track, frozen);
        }
        self.tell(core);
    }

    /// The song goes on in another project or alternative, with copies of the files.
    pub fn store_changed(&mut self, core: &mut Core) {
        let files = core.freeze_folder().map(|folder| files_in(&folder));
        let files = files.and_then(Result::ok).unwrap_or_default();
        for (id, frozen) in &mut self.tracks {
            frozen.reading = None;
            let mut files = files.iter();
            frozen.is_deleted |= !files.any(|(track, key, _)| (track, key) == (id, &frozen.key));
        }
        self.tell(core);
    }

    /// A step towards what the project says. Returns the tracks of which something else is
    /// heard now.
    pub fn tick(
        &mut self,
        core: &mut Core,
        sounds: &Sounds,
        around: &Surroundings,
    ) -> Vec<TrackId> {
        self.give_up_edited(core);
        let before: Vec<_> = self
            .tracks
            .iter()
            .map(|(id, it)| (*id, it.heard()))
            .collect();
        self.follow(core.editor.project(), around.dirty);
        self.read(core);
        if !around.is_recording {
            self.change_over(core, sounds);
        }
        self.tell(core);
        let now = |id| self.tracks.get(&id).map(Frozen::heard);
        let moved = before
            .into_iter()
            .filter(|(id, old)| now(*id) != Some(*old));
        moved.map(|(id, _)| id).collect()
    }

    /// Looks whether the files still sound like their tracks.
    fn follow(&mut self, project: &Project, dirty: &Dirty) {
        for (&id, frozen) in &mut self.tracks {
            // One that is gone keeps its file for the undo.
            if project.track(id).is_none() {
                frozen.sound = None;
                frozen.reading = None;
            } else if frozen.has_to_look(id, dirty) {
                frozen.look_at(project, id);
            }
        }
    }

    /// Brings the files into memory that will be played.
    fn read(&mut self, core: &mut Core) {
        let mut failed = Vec::new();
        for (&id, frozen) in &mut self.tracks {
            match frozen.reading.as_ref().and_then(Task::poll) {
                Some(Ok(sound)) => frozen.sound = Some(sound),
                Some(Err(error)) => failed.push((id, error)),
                None => continue,
            }
            frozen.reading = None;
        }
        for (id, error) in failed {
            if let Some(track) = core.editor.project().track(id) {
                let text = format!("“{}” is not frozen any more. {error}", track.name);
                core.notice(text);
            }
            self.give_up(core, id);
        }
        let Some(folder) = core.freeze_folder() else {
            return;
        };
        let reading = self.tracks.values().filter(|it| it.reading.is_some());
        let free = READERS.saturating_sub(reading.count());
        let project = core.editor.project();
        let waiting = self.tracks.iter_mut().filter(|(id, it)| {
            it.is_missing() && it.reading.is_none() && project.track(**id).is_some()
        });
        for (&id, frozen) in waiting.take(free) {
            let path = folder.join(name_of(id, frozen.key));
            frozen.reading = Some(Task::start(move |signals| {
                let go_on = |progress| signals.report(progress as f32);
                Ok(Sound::load(path, SAMPLE_RATE, go_on)?.samples)
            }));
        }
    }

    fn change_over(&mut self, core: &mut Core, sounds: &Sounds) {
        let mut changed = Vec::new();
        let project = core.editor.project();
        for (&id, frozen) in &mut self.tracks {
            let Some(track) = project.track(id) else {
                continue;
            };
            let is_wanted = frozen.is_wanted();
            match &mut frozen.plays {
                Plays::File if !is_wanted => {
                    if !frozen.is_deleted {
                        changed.push(track.name.clone());
                    }
                    frozen.plays = Plays::FileUntil(None);
                }
                // A knob that has been turned must not get lost.
                Plays::Live | Plays::FileUntil(_)
                    if is_wanted
                        && frozen.sound.is_some()
                        && sounds.slots.unknown_on(id).is_none()
                        && !sounds.slots.is_unsaved(id)
                        && why_in_use(core, id).is_none() =>
                {
                    frozen.plays = Plays::File;
                }
                Plays::FileUntil(needs) if !is_wanted => {
                    if is_ready(project, sounds, id, needs) {
                        frozen.plays = Plays::Live;
                    }
                }
                _ => {}
            }
            if matches!(frozen.plays, Plays::Live) && !is_wanted {
                frozen.sound = None;
                frozen.reading = None;
            }
        }
        self.tracks
            .retain(|_, it| !(it.is_deleted && matches!(it.plays, Plays::Live)));
        let text = match changed.as_slice() {
            [] => return,
            [name] => {
                format!("“{name}” sounds different now, so it plays live again.")
            }
            names => format!(
                "{} frozen tracks sound different now, so they play live again.",
                names.len()
            ),
        };
        core.notice(Notice::offering(text, Offer::FreezeAgain));
    }

    /// Tells the editor and the others which tracks are frozen.
    fn tell(&self, core: &mut Core) {
        let those = |is: fn(&Frozen) -> bool| -> BTreeSet<TrackId> {
            let tracks = self.tracks.iter().filter(|(_, it)| is(it));
            tracks.map(|(id, _)| *id).collect()
        };
        core.editor.set_frozen(those(Frozen::is_frozen));
        let has_changed = |it: &Frozen| !it.is_frozen() && !it.is_deleted;
        core.editor.set_changed_since_freeze(those(has_changed));
        core.thawing = those(|it| !it.is_frozen() && !matches!(it.plays, Plays::Live));
    }

    /// Its file is there, and its plug-ins have nothing left to say.
    pub fn insert(&mut self, core: &mut Core, track: TrackId, key: FreezeKey, sound: Arc<[f32]>) {
        let mut frozen = Frozen::new(key, Some(sound));
        frozen.look_at(core.editor.project(), track);
        self.tracks.insert(track, frozen);
        self.tell(core);
    }

    fn delete(&mut self, core: &Core, track: TrackId) -> Result<(), SessionError> {
        let Some(frozen) = self.tracks.get_mut(&track) else {
            return Ok(());
        };
        if let Some(folder) = core.freeze_folder()
            && let Err(error) = fs::remove_file(folder.join(name_of(track, frozen.key)))
            && error.kind() != ErrorKind::NotFound
        {
            return Err(SessionError::Io("The file could not be deleted", error));
        }
        frozen.is_deleted = true;
        Ok(())
    }

    /// Otherwise an undo much later could freeze them by surprise.
    pub fn give_up_edited(&mut self, core: &mut Core) {
        for track in core.editor.take_edited() {
            self.give_up(core, track);
        }
    }

    /// Never plays this file again, even if it cannot be deleted.
    fn give_up(&mut self, core: &Core, track: TrackId) {
        let _ = self.delete(core, track);
        if let Some(frozen) = self.tracks.get_mut(&track) {
            frozen.is_deleted = true;
        }
    }

    /// `None` if it plays live. Nothing as long as its file is not in memory, or runs in
    /// another tempo.
    pub fn sound(&self, track: TrackId) -> Option<Arc<[f32]>> {
        let frozen = self.tracks.get(&track)?;
        if let Plays::Live = frozen.plays {
            return None;
        }
        let sound = frozen.sound.as_ref().filter(|_| frozen.is_in_time);
        Some(sound.cloned().unwrap_or_default())
    }

    /// The files that sound like their tracks in this version of the project, also of those
    /// that are being unfrozen.
    pub fn files_for(&self, project: &Project) -> BTreeMap<TrackId, Arc<[f32]>> {
        let files = self.tracks.iter().filter_map(|(&id, frozen)| {
            let sound = frozen.sound.clone()?;
            (project.freeze_key(id) == Some(frozen.key)).then_some((id, sound))
        });
        files.collect()
    }

    /// Whether files that will be played are still on their way from the disk.
    pub fn is_reading(&self, project: &Project) -> bool {
        let mut tracks = self.tracks.iter();
        tracks.any(|(id, frozen)| frozen.is_missing() && project.track(*id).is_some())
    }

    /// The tracks whose plug-ins do not run.
    pub fn without_plugins(&self) -> BTreeSet<TrackId> {
        let tracks = self.tracks.iter();
        let tracks = tracks.filter(|(_, it)| matches!(it.plays, Plays::File));
        tracks.map(|(id, _)| *id).collect()
    }

    pub fn state(&self, track: TrackId) -> FreezeState {
        match self.tracks.get(&track).filter(|it| !it.is_deleted) {
            None => FreezeState::Live,
            Some(it) if it.is_frozen() => FreezeState::Frozen,
            Some(_) => FreezeState::Changed,
        }
    }

    /// What tracks will play that are being unfrozen.
    pub fn needs(&self) -> impl Iterator<Item = &Need> {
        let needs = self.tracks.values().filter_map(|it| match &it.plays {
            Plays::FileUntil(needs) => needs.as_ref(),
            _ => None,
        });
        needs.flatten()
    }

    pub fn jobs(&self, project: &Project) -> Vec<Job> {
        let jobs = self.tracks.iter().filter_map(|(id, frozen)| {
            Some(Job {
                kind: JobKind::Loading,
                name: project.track(*id)?.name.clone(),
                fraction: Some(frozen.reading.as_ref()?.progress()),
            })
        });
        jobs.collect()
    }
}

/// Whether a track can play live now: its plug-ins do or have failed, and its files are there.
fn is_ready(
    project: &Project,
    sounds: &Sounds,
    track: TrackId,
    needs: &mut Option<Vec<Need>>,
) -> bool {
    // Without its plug-ins, it can need other files.
    if !sounds.slots.has_started_on(track) {
        return false;
    }
    let needs = needs.get_or_insert_with(|| needs_of(project, sounds, track));
    // A file that cannot be stretched does not get better with time.
    sounds.files.is_settled(needs).unwrap_or(true)
}

impl Session {
    pub fn freeze_state(&self, track: TrackId) -> FreezeState {
        self.sounds.frozen.state(track)
    }

    /// Deletes the file of a track, so that its plug-ins come back. Until they play, the
    /// file is still heard.
    pub fn unfreeze_track(&mut self, track: TrackId) -> Result<(), SessionError> {
        let Some(name) = self.project().track(track).map(|it| it.name.clone()) else {
            return Err(SessionError::say("The track has been deleted."));
        };
        if self.freeze_state(track) == FreezeState::Live {
            return Err(SessionError::Say(format!("“{name}” is not frozen.")));
        }
        let frozen = &mut self.sounds.frozen;
        let result = frozen.delete(&self.core, track);
        frozen.tell(&mut self.core);
        self.core.changed.tracks = true;
        result
    }

    /// Unfreezes these tracks and those in their stacks.
    pub fn unfreeze_tracks(&mut self, tracks: &[TrackId]) -> Result<(), SessionError> {
        let tracks = self.can_unfreeze(tracks);
        let results: Vec<_> = tracks.iter().map(|id| self.unfreeze_track(*id)).collect();
        results.into_iter().collect()
    }
}
