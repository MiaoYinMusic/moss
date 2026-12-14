//! Copy captures the sound and window at the time of the command. The
//! original region may no longer exist when the user pastes.

use crate::workspace::Workspace;
use moss_model::{
    Clip, ClipId, ClipTarget, Control, EditError, Editor, Loop, NewControl, NewNote, NewRecording,
    Note, Project, Recording, Ticks, TrackId,
};
use std::sync::Arc;

#[derive(Default)]
pub struct Clipboard(Vec<Saved>);

struct Saved {
    clip: Clip,
    row: usize,
    recording: Option<Recording>,
    notes: Arc<Vec<Note>>,
    controls: Arc<Vec<Control>>,
    length: Ticks,
}

impl Clipboard {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn copy(workspace: &Workspace) -> Self {
        let project = workspace.project();
        let tracks = project.tracks_in_order();
        let saved = workspace
            .selected_regions()
            .filter_map(|clip| {
                Some(Saved {
                    clip: clip.clone(),
                    row: tracks.iter().position(|t| t.id == clip.track)?,
                    recording: project.recording(clip.source).copied(),
                    notes: project.notes(clip.source),
                    controls: project.controls(clip.source),
                    length: project.source(clip.source)?.end,
                })
            })
            .collect();
        Self(saved)
    }

    pub fn paste(
        &self,
        editor: &mut Editor,
        track: TrackId,
        at: Ticks,
    ) -> Result<Vec<ClipId>, EditError> {
        let Some(first) = self.0.iter().map(|s| s.clip.start).min() else {
            return Ok(vec![]);
        };
        let top = self.0.iter().map(|s| s.row).min().unwrap_or_default();
        let tracks = editor.project().tracks_in_order();
        let row = tracks
            .iter()
            .position(|t| t.id == track)
            .ok_or(EditError::NoSuchTrack(track))?;
        let mut targets = Vec::new();
        for saved in &self.0 {
            let destination = tracks
                .get(row + saved.row - top)
                .ok_or(EditError::Impossible(
                    "Select a track with enough tracks below it to paste these regions.",
                ))?;
            targets.push(ClipTarget {
                clip: saved.clip.id,
                track: destination.id,
                start: at + saved.clip.start - first,
            });
        }
        // The model preserves shared sources and borrowed instruments.
        if self.0.iter().all(|saved| saved.unchanged(editor.project())) {
            return editor.copy_clips(&targets, false);
        }
        editor.group("Paste Regions", |editor| {
            self.0
                .iter()
                .zip(targets)
                .map(|(saved, target)| saved.restore(editor, target))
                .collect()
        })
    }
}

impl Saved {
    fn unchanged(&self, project: &Project) -> bool {
        project.clip(self.clip.id) == Some(&self.clip)
            && project.notes(self.clip.source) == self.notes
            && project.controls(self.clip.source) == self.controls
    }

    fn restore(&self, editor: &mut Editor, target: ClipTarget) -> Result<ClipId, EditError> {
        let c = &self.clip;
        let track = target.track;
        let id = if let Some(r) = self.recording {
            let recording = NewRecording {
                file: r.file,
                frames: r.frames,
                beat_zero: r.beat_zero,
                bpm: Some(r.bpm),
                follow_tempo: c.follow_tempo,
            };
            editor.add_recording(track, recording, c.to_timeline(0), c.start, &c.name)?
        } else {
            let id = editor.add_midi_clip(track, 0, self.length, &c.name)?;
            let source = editor
                .project()
                .clip(id)
                .ok_or(EditError::NoSuchClip(id))?
                .source;
            let notes: Vec<_> = self
                .notes
                .iter()
                .map(|n| NewNote {
                    start: n.start,
                    length: n.length,
                    key: n.key,
                    velocity: n.velocity,
                })
                .collect();
            editor.add_notes(source, &notes)?;
            let controls: Vec<_> = self
                .controls
                .iter()
                .map(|n| NewControl {
                    tick: n.tick,
                    kind: n.kind,
                    amount: n.amount,
                })
                .collect();
            editor.add_controls(source, &controls)?;
            // Make room on the left before restoring an extended MIDI window.
            let offset = (-c.source_start).max(0);
            if offset > 0 {
                editor.move_clips(&[ClipTarget {
                    clip: id,
                    track,
                    start: offset,
                }])?;
            }
            if c.source_end > self.length {
                editor.trim_right(&[(id, offset + c.source_end)])?;
            }
            editor.trim_left(&[(id, offset + c.source_start)])?;
            id
        };
        editor.move_clips(&[ClipTarget { clip: id, ..target }])?;
        if !c.is_open_ended {
            editor.trim_right(&[(id, target.start + c.length)])?;
        }
        if c.pinned.is_some() {
            editor.pin_version(id, c.pinned)?;
        }
        if c.muted {
            editor.mute_clips(&[id], true)?;
        }
        if c.colour.is_some() {
            editor.set_clip_colour(&[id], c.colour)?;
        }
        if c.gain_db != 0. {
            editor.set_clip_gain(&[id], c.gain_db)?;
        }
        if c.fade_in_ms + c.fade_out_ms > 0. {
            editor.set_clip_fades(&[id], c.fade_in_ms, c.fade_out_ms)?;
        }
        match c.looped {
            Loop::Off => {}
            Loop::Until(t) => editor.loop_clips(&[id], Loop::Until(t + target.start - c.start))?,
            Loop::UntilNext => editor.loop_clips(&[id], Loop::UntilNext)?,
        }
        Ok(id)
    }
}
