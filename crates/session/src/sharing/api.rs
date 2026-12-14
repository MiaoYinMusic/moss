//! What the window can ask about sharing.

use std::path::Path;

use moss_model::{PersonId, TrackId};

use crate::{Session, SessionError, Setup};

use super::Sharing;

/// The connection, for the Share dialog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SharingState {
    pub status: SharingStatus,
    /// What the others paste into Join. `None` while the project is not shared.
    pub invite: Option<String>,
    /// The server runs in this copy of Moss. While it is closed, the others work
    /// on their own.
    pub is_host: bool,
    /// Changes that the server does not have yet.
    pub unsent: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum SharingStatus {
    #[default]
    NotShared,
    Connecting,
    Connected,
    /// Tries again by itself. Everybody can go on working.
    Offline(String),
    /// It will not work like this. Says why and what to do.
    Refused(String),
}

/// Somebody who works on this project.
#[derive(Clone, Debug, PartialEq)]
pub struct PersonState {
    pub id: PersonId,
    pub name: String,
    /// 0xRRGGBB
    pub colour: Option<u32>,
    pub is_me: bool,
    pub is_online: bool,
    /// The rest is only known of people who are online.
    pub selected_track: Option<TrackId>,
    /// The track they are recording on. The instrument, if there is one.
    pub recording: Option<TrackId>,
    /// An audio track that they are recording at the same time.
    pub also_recording: Option<TrackId>,
    pub is_playing: bool,
    /// Plays together with the others who do.
    pub is_following: bool,
    /// In ticks, some times a second.
    pub playhead: Option<f64>,
}

/// Listening together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FollowState {
    /// This computer plays what the room plays.
    pub is_following: bool,
    /// Who has started or stopped it last.
    pub leader: Option<PersonId>,
}

impl Session {
    /// Starts a server inside of Moss and puts the project there. The invitation
    /// is in [`Session::sharing`] when this returns; files follow.
    ///
    /// A project that was shared before goes on with the same people and the same
    /// invitation. Save As makes one that can be shared with others.
    pub fn share(&mut self) -> Result<(), SessionError> {
        self.sharing.share(&mut self.core)
    }

    /// Ends the connection. Everybody keeps a copy of the project.
    pub fn stop_sharing(&mut self) -> Result<(), SessionError> {
        self.sharing.stop_sharing(&mut self.core)
    }

    /// Makes a copy of a shared project at `path` and opens it. It is empty at
    /// first, and fills up in the next ticks.
    ///
    /// With a new invitation to the same project, `path` can also be the copy that
    /// is there already and not open. A wrong invitation leaves nothing behind.
    /// Waits for the server: some milliseconds, and 3 seconds if it hangs.
    pub fn join(invite: &str, path: &Path, setup: Setup) -> Result<Self, SessionError> {
        Sharing::prepare_join(invite, path, &setup)?;
        let (session, _) = Self::open(path, setup)?;
        Ok(session)
    }

    pub fn sharing(&self) -> &SharingState {
        self.sharing.state()
    }

    /// Everybody who has ever worked on the project, me first, then those who are
    /// online.
    pub fn people(&self) -> Vec<PersonState> {
        self.sharing.people(&self.core)
    }

    /// Plays what the others play, and lets them hear what I play. Whoever presses
    /// play leads.
    ///
    /// Switching it on brings the others in, except for those who play or record
    /// something alone at the moment. Each of them can leave again. A recording is
    /// for oneself, and after it, this goes on.
    pub fn follow(&mut self, on: bool) {
        self.sharing.follow(&mut self.core, on);
    }

    pub fn follow_state(&self) -> FollowState {
        self.sharing.follow_state()
    }
}
