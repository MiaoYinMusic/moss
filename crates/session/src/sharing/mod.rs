//! Part C: several people in one project.
//!
//! * `api.rs`: what the window calls. The signatures are settled.
//! * The rest is up to this part: one file each for the server inside Moss, the
//!   connection with changes and files, and the room for listening together.

// Until part C is there. Remove it then.
#![allow(dead_code)]

mod api;

use std::collections::BTreeSet;
use std::path::Path;

use moss_model::{Change, FileHash, PersonId, Ticks};

pub use api::{FollowState, PersonState, SharingState, SharingStatus};

use crate::state::Core;
use crate::{FileState, Job, SessionError, Setup};

#[derive(Default)]
pub(crate) struct Sharing {
    state: SharingState,
}

impl Sharing {
    /// Once, when the project is there. If it is shared, starts the server again
    /// if it ran here, and connects.
    pub fn open(&mut self, _core: &mut Core) {}

    /// Makes a folder at `path` and gets ready to fill it with the project of the
    /// invitation. `Session::join` opens it afterwards.
    pub fn prepare_join(_invite: &str, _path: &Path, _setup: &Setup) -> Result<(), SessionError> {
        Err(SessionError::say("Joining is not possible yet."))
    }

    /// First in each tick: changes of others go into `core.editor`, files that have
    /// arrived into `core.store`. Both can be in there when this returns. In the
    /// room, the transport follows.
    pub fn receive(&mut self, _core: &mut Core) {}

    /// Files that have come into the store since the last call.
    pub fn take_arrived(&mut self) -> Vec<FileHash> {
        Vec::new()
    }

    /// Last in each tick: the changes of this computer since the last call, files
    /// that are needed here, and what others can see of me. Without a connection,
    /// the changes wait in the editor.
    pub fn send(&mut self, _core: &mut Core, _changes: Vec<Change>, _missing: &[FileHash]) {}

    pub fn share(&mut self, _core: &mut Core) -> Result<(), SessionError> {
        Err(SessionError::say("Sharing is not possible yet."))
    }

    pub fn stop_sharing(&mut self, _core: &mut Core) -> Result<(), SessionError> {
        Ok(())
    }

    pub fn state(&self) -> &SharingState {
        &self.state
    }

    pub fn is_shared(&self) -> bool {
        self.state.status != SharingStatus::NotShared
    }

    /// Those who are there now, without me.
    pub fn online(&self) -> BTreeSet<PersonId> {
        BTreeSet::new()
    }

    /// A file that is on its way.
    pub fn progress(&self, _file: FileHash) -> Option<FileState> {
        None
    }

    /// Sending and receiving.
    pub fn jobs(&self) -> Vec<Job> {
        Vec::new()
    }

    // ---- the room ---------------------------------------------------------

    pub fn follow(&mut self, _core: &mut Core, _on: bool) {}

    /// I have pressed play. Returns `true` if the room takes care of it, and starts
    /// it for everybody a moment later. With `false`, only this computer plays.
    pub fn play(&mut self, _core: &mut Core, _from: Ticks) -> bool {
        false
    }

    pub fn stop(&mut self, _core: &mut Core) -> bool {
        false
    }

    pub fn seek(&mut self, _core: &mut Core, _tick: Ticks) -> bool {
        false
    }

    /// The tempo or the cycle are different, so that the position in the room is
    /// computed differently from now on.
    pub fn song_changed(&mut self, _core: &mut Core) {}

    /// A recording begins. What the others do does not matter from now on.
    pub fn leave_room(&mut self, _core: &mut Core) {}

    /// The project closes, or is copied with Save As and the copy is not shared.
    pub fn close(&mut self, _core: &mut Core) {}
}
