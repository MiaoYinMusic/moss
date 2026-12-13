use gpui::Context;
use moss_model::{
    Bpm, ClipId, ClipTarget, EditError, Editor, Project, Ticks, TimeSignature, TrackId, UndoScope,
};

/// The open project and its edit history.
pub struct Document {
    editor: Editor,
}

/// The edits that the UI can make so far.
#[derive(Clone, Debug)]
pub enum Command {
    SetTempo(Bpm),
    SetSignature {
        start: Ticks,
        signature: Option<TimeSignature>,
    },
    MoveSignature {
        from: Ticks,
        to: Ticks,
    },
    MoveClip {
        clip: ClipId,
        track: TrackId,
        start: Ticks,
    },
    RemoveClip(ClipId),
}

impl Document {
    pub fn new(editor: Editor) -> Self {
        Self { editor }
    }

    pub fn project(&self) -> &Project {
        self.editor.project()
    }

    /// The only way the UI edits the project. Observers are notified.
    pub fn perform(&mut self, command: Command, cx: &mut Context<Self>) {
        self.edit(cx, |editor| match command {
            Command::SetTempo(bpm) => editor.set_bpm(bpm),
            Command::SetSignature { start, signature } => editor.set_signature(start, signature),
            Command::MoveSignature { from, to } => editor.move_signature(from, to),
            Command::MoveClip { clip, track, start } => {
                editor.move_clips(&[ClipTarget { clip, track, start }])
            }
            Command::RemoveClip(clip) => editor.delete_clips(&[clip]),
        });
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.edit(cx, |editor| editor.undo(UndoScope::Edits).map(drop));
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        self.edit(cx, |editor| editor.redo(UndoScope::Edits).map(drop));
    }

    pub fn edit(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Editor) -> Result<(), EditError>,
    ) {
        match edit(&mut self.editor) {
            Ok(()) if self.editor.take_dirty().is_empty() => {}
            Ok(()) => cx.notify(),
            Err(EditError::NothingToUndo | EditError::NothingToRedo) => {}
            Err(error) => eprintln!("edit rejected: {error}"),
        }
    }
}
