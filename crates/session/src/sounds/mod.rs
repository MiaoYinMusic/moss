//! Part A: where sound comes from. Files in memory, the plugins in the slots,
//! renders for the others, the bounce and the import.
//!
//! * `api.rs`: what the window calls. The signatures are settled.
//! * `plugins.rs`: the interface to plugins, and the real ones.
//! * The rest is up to this part: one file each for the files, the slots, the
//!   renders and the bounce.

// Until part A is there. Remove it then.
#![allow(dead_code)]

mod api;
mod plugins;

use std::collections::BTreeSet;
use std::sync::Arc;

use moss_media::Peaks;
use moss_model::{Dirty, FileHash, PersonId, SlotId, TrackId};

pub use api::{BounceRange, FileState, SlotState, SlotStatus};
pub use plugins::{LoadedPlugin, PluginHost, Reply, SystemPlugins};

use crate::plan::{Material, Need, Samples};
use crate::state::Core;
use crate::{Job, SessionError};

/// What a [`Sounds::tick`] has to know from elsewhere.
pub(crate) struct Surroundings<'a> {
    /// What edits have changed since the last tick.
    pub dirty: &'a Dirty,
    /// The files that the plan uses, those that are heard next first.
    pub needs: &'a [Need],
    /// Files that have just arrived from the others and are in the store.
    pub arrived: &'a [FileHash],
    /// Render for the others only if there are others.
    pub is_shared: bool,
    /// Who is there now, without me.
    pub online: &'a BTreeSet<PersonId>,
}

/// What the plan has to take into account now.
#[derive(Debug, Default)]
pub(crate) struct News {
    /// Files that are in memory now.
    pub files: Vec<FileHash>,
    /// Tracks whose instrument has begun or ceased to play live.
    pub tracks: Vec<TrackId>,
}

#[derive(Default)]
pub(crate) struct Sounds {}

impl Sounds {
    /// Makes plugins and files fit the project, and collects what threads have
    /// done. The engine is told about processors here; `Session::tick` sends the
    /// plan afterwards.
    pub fn tick(&mut self, _core: &mut Core, _around: &Surroundings) -> News {
        News::default()
    }

    /// Files that the project needs and the store does not have, the most urgent
    /// first. The other part downloads them.
    pub fn missing(&self) -> Vec<FileHash> {
        Vec::new()
    }

    pub fn peaks(&self, _file: FileHash) -> Option<Arc<Peaks>> {
        None
    }

    pub fn slot_state(&self, _core: &Core, _slot: SlotId) -> SlotState {
        SlotState::default()
    }

    /// Opens the window of a plugin or brings it to the front.
    pub fn open_window(&mut self, _core: &mut Core, _slot: SlotId) -> Result<(), SessionError> {
        Ok(())
    }

    pub fn close_window(&mut self, _slot: SlotId) {}

    /// Starts a plugin again that has crashed, with its newest known settings.
    pub fn restart(&mut self, _core: &mut Core, _slot: SlotId) -> Result<(), SessionError> {
        Ok(())
    }

    /// Renders the regions of a track now, also in a project that is not shared.
    pub fn render(&mut self, _core: &mut Core, _track: TrackId) -> Result<(), SessionError> {
        Ok(())
    }

    /// Puts a file into the project and a region on `track` at `at`.
    pub fn import(&mut self, _core: &mut Core, _import: api::Import) -> Result<(), SessionError> {
        Ok(())
    }

    pub fn bounce(&mut self, _core: &mut Core, _bounce: api::Bounce) -> Result<(), SessionError> {
        Ok(())
    }

    pub fn cancel_bounce(&mut self) {}

    /// Loading, importing, rendering and bouncing.
    pub fn jobs(&self) -> Vec<Job> {
        Vec::new()
    }

    /// The project closes. Fetches settings that a plugin has not told yet, for a
    /// second or two at most, and writes them into the project.
    pub fn close(&mut self, _core: &mut Core) {}
}

impl Material for Sounds {
    fn samples(&self, _file: FileHash, _speed: f64) -> Option<Samples> {
        None
    }

    fn plays_live(&self, _track: TrackId) -> bool {
        false
    }

    fn file_state(&self, _file: FileHash) -> FileState {
        FileState::Missing
    }
}
