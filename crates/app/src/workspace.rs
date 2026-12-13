//! Project edits and local state shared by the views of one window.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{Context, EventEmitter};
use moss_media::Peaks;
use moss_model::{
    Bpm, Clip, ClipId, EditError, Editor, FileHash, Note, PersonId, Project, SourceId, Ticks,
    TimeSignature, TrackId, TrackKind, UndoScope,
};

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub track: Option<TrackId>,
    pub regions: Vec<ClipId>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct TrackState {
    pub soloed: bool,
    pub armed: bool,
    pub silenced: bool,
}

pub struct RecordingPreview {
    pub track: TrackId,
    pub start: Ticks,
    pub end: Ticks,
    /// Times are on the timeline, like Editor::record_midi.
    pub notes: Vec<Note>,
    pub peaks: Option<Arc<Peaks>>,
}

/// A change to playback data. Selection, downloads and meter updates should
/// never cause the shell to rebuild the plan.
pub struct ProjectChanged;

impl EventEmitter<ProjectChanged> for Workspace {}

pub struct Workspace {
    editor: Editor,
    selection: Selection,
    selected: HashSet<ClipId>,
    solo: HashSet<TrackId>,
    armed: HashSet<TrackId>,
    peaks: HashMap<FileHash, Arc<Peaks>>,
    recording: Option<RecordingPreview>,
    error: Option<String>,
    lanes: HashMap<TrackId, Vec<Entry>>,
    locked: HashMap<SourceId, PersonId>,
    aliases: HashSet<ClipId>,
    // Resolve recipes on edits only. A recipe can hash thousands of notes.
    versions: HashMap<ClipId, Option<(FileHash, moss_model::Fit)>>,
}

/// Sorted by start. The running end also finds regions that began off screen.
struct Entry {
    id: ClipId,
    start: Ticks,
    end: Ticks,
    through: Ticks,
}

/// Commands shared with the LCD and the signature lane.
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
}

impl Workspace {
    pub fn new(mut editor: Editor) -> Self {
        editor.take_dirty();
        let mut this = Self {
            editor,
            selection: Selection::default(),
            selected: HashSet::new(),
            solo: HashSet::new(),
            armed: HashSet::new(),
            peaks: HashMap::new(),
            recording: None,
            error: None,
            lanes: HashMap::new(),
            locked: HashMap::new(),
            aliases: HashSet::new(),
            versions: HashMap::new(),
        };
        this.refresh();
        this
    }

    pub fn demo(editor: Editor) -> Self {
        let mut this = Self::new(editor);
        for clip in this.editor.project().clips() {
            if let Some(recording) = this.editor.project().recording(clip.source) {
                let file = recording.file;
                this.peaks
                    .entry(file)
                    .or_insert_with(|| Arc::new(crate::peaks::synthetic(file, clip.length)));
            }
        }
        this
    }

    pub fn project(&self) -> &Project {
        self.editor.project()
    }

    pub fn me(&self) -> PersonId {
        self.editor.me()
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn is_selected(&self, id: ClipId) -> bool {
        self.selected.contains(&id)
    }

    pub fn select(
        &mut self,
        track: Option<TrackId>,
        mut regions: Vec<ClipId>,
        cx: &mut Context<Self>,
    ) {
        let project = self.editor.project();
        let track = track.filter(|id| project.track(*id).is_some());
        self.selected.clear();
        regions.retain(|id| project.clip(*id).is_some() && self.selected.insert(*id));
        let next = Selection { track, regions };
        if self.selection != next {
            self.selection = next;
            cx.notify();
        }
    }

    pub fn select_track(&mut self, id: TrackId, cx: &mut Context<Self>) {
        let ids = self.project().clips_on(id).map(|c| c.id).collect();
        self.select(Some(id), ids, cx);
    }

    pub fn selected_regions(&self) -> impl Iterator<Item = &Clip> {
        self.selection
            .regions
            .iter()
            .filter_map(|id| self.project().clip(*id))
    }

    pub fn peaks(&self, file: FileHash) -> Option<Arc<Peaks>> {
        self.peaks.get(&file).cloned()
    }

    pub fn set_peaks(&mut self, file: FileHash, peaks: Arc<Peaks>, cx: &mut Context<Self>) {
        self.peaks.insert(file, peaks);
        cx.notify();
    }

    pub fn recording(&self) -> Option<&RecordingPreview> {
        self.recording.as_ref()
    }

    pub fn set_recording(&mut self, preview: Option<RecordingPreview>, cx: &mut Context<Self>) {
        self.recording = preview;
        cx.notify();
    }

    pub fn track_state(&self, track: TrackId) -> TrackState {
        let soloed = self.solo.contains(&track);
        TrackState {
            soloed,
            silenced: !soloed && !self.solo.is_empty(),
            armed: self.armed.contains(&track),
        }
    }

    pub fn toggle_solo(&mut self, track: TrackId, clear_all: bool, cx: &mut Context<Self>) {
        if self.project().track(track).is_none() {
            return;
        }
        if clear_all {
            self.solo.clear();
        } else if !self.solo.remove(&track) {
            self.solo.insert(track);
        }
        cx.notify();
    }

    pub fn toggle_arm(&mut self, track: TrackId, cx: &mut Context<Self>) {
        if self.armed.remove(&track) {
            cx.notify();
            return;
        }
        let project = self.editor.project();
        let Some(target) = project.track(track) else {
            return;
        };
        if let Some(slot) = project.instrument(track)
            && self.editor.slot_locked_by(slot.id).is_some()
        {
            self.error = Some("Choose an instrument of your own to record MIDI.".into());
        } else {
            if target.kind == TrackKind::Audio {
                self.armed.retain(|id| {
                    project
                        .track(*id)
                        .is_some_and(|t| t.kind != TrackKind::Audio)
                });
            }
            self.armed.insert(track);
        }
        cx.notify();
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn dismiss_error(&mut self, cx: &mut Context<Self>) {
        if self.error.take().is_some() {
            cx.notify();
        }
    }

    pub fn perform(&mut self, command: Command, cx: &mut Context<Self>) {
        self.edit(cx, |editor| match command {
            Command::SetTempo(bpm) => editor.set_bpm(bpm),
            Command::SetSignature { start, signature } => editor.set_signature(start, signature),
            Command::MoveSignature { from, to } => editor.move_signature(from, to),
        });
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.edit(cx, |editor| editor.undo(UndoScope::Edits));
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        self.edit(cx, |editor| editor.redo(UndoScope::Edits));
    }

    pub fn edit<R>(
        &mut self,
        cx: &mut Context<Self>,
        gesture: impl FnOnce(&mut Editor) -> Result<R, EditError>,
    ) -> Option<R> {
        self.dismiss_error(cx);
        let result = gesture(&mut self.editor);
        if !self.editor.take_dirty().is_empty() {
            self.refresh();
            cx.emit(ProjectChanged);
            cx.notify();
        }
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
                None
            }
        }
    }

    fn refresh(&mut self) {
        let project = self.editor.project();
        let exists = |id: &TrackId| project.track(*id).is_some();
        self.solo.retain(exists);
        self.armed.retain(|id| {
            exists(id)
                && project
                    .instrument(*id)
                    .is_none_or(|slot| self.editor.slot_locked_by(slot.id).is_none())
        });
        self.selection.track = self
            .selection
            .track
            .filter(exists)
            .or_else(|| project.tracks_in_order().first().map(|t| t.id));
        self.selection
            .regions
            .retain(|id| project.clip(*id).is_some());
        self.selected.retain(|id| project.clip(*id).is_some());
        self.lanes.clear();
        self.locked.clear();
        self.versions.clear();
        self.aliases.clear();
        let mut sources = HashMap::new();
        for c in project.clips() {
            self.lanes.entry(c.track).or_default().push(Entry {
                id: c.id,
                start: c.start,
                end: c.repeats_until,
                through: 0,
            });
            if let Some(owner) = project
                .instrument(c.sound_from)
                .and_then(|slot| self.editor.slot_locked_by(slot.id))
            {
                self.locked.insert(c.source, owner);
                self.versions
                    .insert(c.id, project.version_for(c).map(|(v, fit)| (v.file, fit)));
            }
            // Split halves share a source too, but show disjoint windows.
            let windows = sources.entry(c.source).or_insert_with(Vec::new);
            if windows
                .iter()
                .any(|&(a, b)| a < c.source_end && b > c.source_start)
            {
                self.aliases.insert(c.id);
            }
            windows.push((c.source_start, c.source_end));
        }
        for lane in self.lanes.values_mut() {
            lane.sort_by_key(|entry| entry.start);
            let mut through = 0;
            for entry in lane {
                through = through.max(entry.end);
                entry.through = through;
            }
        }
    }

    pub fn sound_status(&self, c: &Clip) -> &'static str {
        let project = self.project();
        if let Some(r) = project.recording(c.source) {
            return if self.peaks.contains_key(&r.file) {
                ""
            } else {
                "Waiting for sound · "
            };
        }
        match self.versions.get(&c.id) {
            None => "",
            Some(Some((file, fit)))
                if self.peaks.contains_key(file) && *fit != moss_model::Fit::Outdated =>
            {
                ""
            }
            Some(_)
                if project
                    .versions_of(c.source)
                    .any(|v| self.peaks.contains_key(&v.file)) =>
            {
                "New version · "
            }
            _ => "Waiting for sound · ",
        }
    }

    pub fn notes_locked_by(&self, source: SourceId) -> Option<PersonId> {
        self.locked.get(&source).copied()
    }

    pub fn is_alias(&self, id: ClipId) -> bool {
        self.aliases.contains(&id)
    }

    pub fn between(
        &self,
        track: TrackId,
        from: Ticks,
        to: Ticks,
    ) -> impl DoubleEndedIterator<Item = &Clip> {
        let lane = self.lanes.get(&track).map_or(&[][..], Vec::as_slice);
        let first = lane.partition_point(|e| e.through <= from);
        let last = lane.partition_point(|e| e.start < to);
        lane[first.min(last)..last]
            .iter()
            .filter(move |e| e.end > from)
            .filter_map(|e| self.project().clip(e.id))
    }
}
