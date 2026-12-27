//! What a recording creates says which safety copy it came from.

use std::path::Path;

use super::Editor;
use crate::project::id::RecordingId;
use crate::project::value::Birth;
use crate::{ChangeKind, EditError, FileHash, Value};

/// A recording that is in the project already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Landed {
    /// What it plays, if it is audio.
    pub file: Option<FileHash>,
}

impl Editor {
    /// Edits that put a recording into the project of which this is the safety copy. If there
    /// is none, they are like any other.
    pub fn land_as<R>(
        &mut self,
        safety_copy: Option<&Path>,
        edits: impl FnOnce(&mut Self) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        let before = self.objects;
        let sessions = safety_copy.and_then(|path| RecordingId::of(path).sessions(before));
        let Some([own, after]) = sessions else {
            return edits(self);
        };
        self.objects = own;
        let result = edits(self);
        // A full disk can refuse the same recording for hours.
        self.objects = if result.is_ok() { after } else { before };
        result
    }

    /// Whether the recording with this safety copy is in one of the alternatives, or was there
    /// until somebody deleted or changed it. Not if it was undone.
    pub fn landed(&self, safety_copy: &Path) -> Option<Landed> {
        let recording = RecordingId::of(safety_copy);
        let open = self.alternatives.open;
        let mut others = self.alternatives.ids().filter(|id| *id != open);
        self.landed_here(recording).or_else(|| {
            // One that cannot be read says nothing. The copy is offered then.
            others.find_map(|id| self.look_into(id).ok()?.landed_here(recording))
        })
    }

    fn landed_here(&self, recording: RecordingId) -> Option<Landed> {
        let undone = self.history.undone();
        let changes = self.history.steps.iter().map(|step| &step.change);
        // The notes of a large one go ahead by themselves, but only the last step shows them.
        let mut edits = changes.filter(|it| it.kind == ChangeKind::Edit && !undone.is_whole(it.id));
        edits.find_map(|change| {
            let born = change.writes.iter().filter_map(|write| match &write.value {
                Value::Birth(birth) if recording.has_created(write.object) => Some(birth),
                _ => None,
            });
            let mut born = born.peekable();
            born.peek()?;
            let file = born.find_map(|birth| match birth {
                Birth::Recording(birth) => Some(birth.file),
                _ => None,
            });
            Some(Landed { file })
        })
    }
}
