//! Frozen tracks.

use moss_project_model::TrackId;

use crate::sounds::export::JobId;
use crate::{Session, SessionError};

impl Session {
    /// Renders a track in front of its fader into the folder of the project.
    pub fn freeze_track(&mut self, _: TrackId) -> Result<JobId, SessionError> {
        Err(SessionError::say("Moss cannot freeze tracks yet."))
    }
}
