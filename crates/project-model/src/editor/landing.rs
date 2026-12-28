//! What a recording creates says which safety copy it came from.

use std::path::Path;

use super::Editor;
use crate::project::id::RecordingId;
use crate::project::value::Birth;
use crate::{Change, ChangeKind, EditError, FileHash, ObjectId, Value};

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
        let is_used = |session| {
            self.any_change(|it| {
                it.writes
                    .iter()
                    .any(|write| write.object.session == session)
            })
        };
        let sessions = safety_copy.and_then(|path| RecordingId::of(path).sessions(before, is_used));
        let Some([own, after]) = sessions else {
            return edits(self);
        };
        self.objects = own;
        let result = edits(self);
        self.objects = if result.is_ok() { after } else { before };
        result
    }

    /// Whether the recording with this safety copy is in one of the alternatives, or was there
    /// until somebody deleted or changed it. Not if it is undone.
    pub fn landed(&self, safety_copy: &Path) -> Option<Landed> {
        let recording = RecordingId::of(safety_copy);
        let landed = self.landed_here(recording);
        let is_of_it = |change: &Change| objects_of(recording, change).next().is_some();
        if landed.is_some() || !self.any_change(is_of_it) {
            return landed;
        }
        // Only the history of another one says whether it was undone there, and that takes long
        // to read.
        let open = self.alternatives.open;
        let mut others = self.alternatives.ids().filter(|id| *id != open);
        // One that cannot be read says nothing. The copy is offered then.
        others.find_map(|id| self.look_into(id).ok()?.landed_here(recording))
    }

    /// Whether a change like this is in one of the alternatives, also one that is undone.
    fn any_change(&self, is_like_this: impl Fn(&Change) -> bool) -> bool {
        let mut here = self.history.steps.iter().map(|step| &step.change);
        here.any(&is_like_this) || self.alternatives.any_closed(&is_like_this)
    }

    fn landed_here(&self, recording: RecordingId) -> Option<Landed> {
        let undone = self.history.undone();
        let changes = self.history.steps.iter().map(|step| &step.change);
        // Go Back can bring back what was undone.
        let is_there = |change: &Change| {
            let mut objects = objects_of(recording, change);
            objects.any(|(object, _)| !self.is_deleted(object))
        };
        // The notes of a large one go ahead by themselves, but only the last step shows them.
        let mut edits = changes
            .filter(|it| it.kind == ChangeKind::Edit && (!undone.is_whole(it.id) || is_there(it)));
        edits.find_map(|change| {
            let mut objects = objects_of(recording, change).peekable();
            objects.peek()?;
            let file = objects.find_map(|(_, birth)| match birth {
                Birth::Recording(birth) => Some(birth.file),
                _ => None,
            });
            Some(Landed { file })
        })
    }
}

/// What this change has created of a recording.
fn objects_of(recording: RecordingId, change: &Change) -> impl Iterator<Item = (ObjectId, &Birth)> {
    change
        .writes
        .iter()
        .filter_map(move |write| match &write.value {
            Value::Birth(birth) if recording.has_created(write.object) => {
                Some((write.object, birth))
            }
            _ => None,
        })
}
