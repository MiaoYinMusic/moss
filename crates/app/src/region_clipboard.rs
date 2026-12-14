//! Copy captures the sound and window at the time of the command. The
//! original region may no longer exist when the user pastes.

use crate::workspace::Workspace;
use moss_model::{
    Clip, ClipId, ClipTarget, CompPart, Control, EditError, Editor, FlexMap, Loop, NewControl,
    NewNote, NewRecording, Note, Project, Recording, Ticks, TrackId,
};
use std::sync::Arc;

#[derive(Default)]
pub struct Clipboard(Vec<Saved>);

struct Saved {
    clip: Clip,
    row: usize,
    recording: Option<Recording>,
    flex: FlexMap,
    notes: Arc<Vec<Note>>,
    controls: Arc<Vec<Control>>,
    length: Ticks,
    /// What it played if it had takes.
    takes: Vec<CompPart>,
}

fn played(project: &Project, clip: &Clip) -> Vec<CompPart> {
    let folder = project.takes_of(clip).zip(clip.chosen);
    folder.map_or(Vec::new(), |(folder, chosen)| folder.parts(chosen.choice))
}

impl Clipboard {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn copy(workspace: &Workspace) -> Self {
        Self::regions(workspace.project(), workspace.selected_regions())
    }

    fn regions<'a>(project: &Project, clips: impl Iterator<Item = &'a Clip>) -> Self {
        let tracks = project.tracks_in_order();
        let saved = clips
            .filter_map(|clip| {
                Some(Saved {
                    clip: clip.clone(),
                    row: tracks.iter().position(|t| t.id == clip.track)?,
                    recording: project.recording(clip.source).cloned(),
                    flex: project.flex(clip.source),
                    notes: project.notes(clip.source),
                    controls: project.controls(clip.source),
                    length: project.source(clip.source)?.end,
                    takes: played(project, clip),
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
            && project.flex(self.clip.source) == self.flex
            && project.notes(self.clip.source) == self.notes
            && project.controls(self.clip.source) == self.controls
            && played(project, &self.clip) == self.takes
    }

    fn restore(&self, editor: &mut Editor, target: ClipTarget) -> Result<ClipId, EditError> {
        let c = &self.clip;
        let track = target.track;
        let id = if c.chosen.is_some() {
            editor.paste_takes(c, &self.takes, track, target.start)?
        } else if let Some(r) = &self.recording {
            let recording = NewRecording {
                file: r.file,
                frames: r.frames,
                beat_zero: r.beat_zero,
                bpm: Some(r.bpm),
                follow_tempo: true,
            };
            // With Follow Tempo on, each source tick is one timeline tick. Restore
            // the exact window before changing speed, even at a different tempo.
            let id = editor.add_recording_with_tempo(
                track,
                recording,
                -c.source_start,
                0,
                &c.name,
                &r.tempo,
            )?;
            if !c.is_open_ended {
                editor.trim_right(&[(id, c.source_end - c.source_start)])?;
            }
            if !self.flex.is_empty() {
                editor.restore_flex(id, &self.flex)?;
            }
            // The first marker can switch Follow Tempo on.
            if !c.follow_tempo {
                editor.set_follow_tempo(&[id], false)?;
            }
            id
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
        if self.recording.is_none() && !c.is_open_ended {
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
        if self.recording.is_some() {
            editor.restore_audio_settings(id, c)?;
        } else if c.fade_in_ms + c.fade_out_ms > 0. {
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

#[cfg(test)]
mod tests {
    use super::*;
    use moss_model::{Bpm, FlexMode, FlexPoint, UndoScope, demo};

    const DRUMS: ClipId = ClipId::from_raw(0x1001);
    const BASS: TrackId = TrackId::from_raw(3);

    fn recording() -> Editor {
        let mut e = demo::editor(2, 7);
        e.set_track_flex(TrackId::from_raw(2), Some(FlexMode::Slicing))
            .unwrap();
        e.flex(DRUMS, &[FlexPoint::new(12_000, 16_000)], "Move Hit")
            .unwrap();
        e.trim_left(&[(DRUMS, 1_001)]).unwrap();
        e.trim_right(&[(DRUMS, 20_000)]).unwrap();
        e
    }

    fn copy(project: &Project) -> Clipboard {
        Clipboard::regions(project, project.clip(DRUMS).into_iter())
    }

    #[test]
    fn paste_uses_the_copied_markers_even_if_only_a_marker_changed() {
        let mut e = recording();
        e.set_follow_tempo(&[DRUMS], false).unwrap();
        let clip = e.project().clip(DRUMS).unwrap().clone();
        let map = e.project().flex(clip.source);
        let clipboard = copy(e.project());
        e.flex(DRUMS, &[FlexPoint::new(12_000, 14_000)], "Move Hit")
            .unwrap();
        let changed = e.project().flex(clip.source);
        assert_ne!(changed, map);
        assert_eq!(e.project().clip(DRUMS), Some(&clip));

        let id = clipboard.paste(&mut e, BASS, 800).unwrap()[0];
        let pasted = e.project().clip(id).unwrap();
        assert_eq!(e.project().flex(pasted.source), map);
        assert!(!pasted.follow_tempo);
        assert_eq!((pasted.start, pasted.length), (800, clip.length));
        assert_eq!((pasted.source_start, pasted.source_end), (1_001, 20_000));
        assert_eq!(e.project().track(BASS).unwrap().flex, None);
        assert_eq!(e.project().audio_spans(BASS)[0].flex, None);
        assert_eq!(e.project().flex(clip.source), changed);

        e.undo(UndoScope::Edits).unwrap();
        assert!(e.project().clip(id).is_none());
        assert_eq!(e.project().flex(clip.source), changed);
    }

    #[test]
    fn paste_after_deletion_uses_the_destination_mode_and_undo_keeps_the_cut() {
        let mut e = recording();
        let mode = FlexMode::Polyphonic;
        e.set_track_flex(BASS, Some(mode)).unwrap();
        let clip = e.project().clip(DRUMS).unwrap().clone();
        let map = e.project().flex(clip.source);
        let clipboard = copy(e.project());
        e.delete_clips(&[DRUMS]).unwrap();
        let id = clipboard.paste(&mut e, BASS, 0).unwrap()[0];
        let pasted = e.project().clip(id).unwrap();
        assert!(pasted.follow_tempo);
        assert_eq!((pasted.start, pasted.length), (0, clip.length));
        assert_eq!(
            e.project().audio_spans(BASS)[0].flex,
            Some((mode, map.clone()))
        );

        e.undo(UndoScope::Edits).unwrap();
        assert!(e.project().clip(id).is_none());
        assert!(e.project().clip(DRUMS).is_none());
        assert_eq!(e.project().track(BASS).unwrap().flex, Some(mode));
        e.undo(UndoScope::Edits).unwrap();
        assert_eq!(e.project().clip(DRUMS), Some(&clip));
        assert_eq!(e.project().flex(clip.source), map);
    }

    #[test]
    fn trimmed_stretched_audio_pastes_at_zero_after_a_cut() {
        for percent in [50., 200.] {
            let mut e = recording();
            e.set_region_stretch(&[DRUMS], percent).unwrap();
            let original = e.project().clip(DRUMS).unwrap().clone();
            let clipboard = copy(e.project());
            e.delete_clips(&[DRUMS]).unwrap();
            let id = clipboard.paste(&mut e, BASS, 0).unwrap()[0];
            let c = e.project().clip(id).unwrap();
            assert_eq!(
                (c.start, c.source_start, c.length),
                (0, original.source_start, original.length)
            );
        }
    }

    #[test]
    fn paste_keeps_the_audio_window_direction_speed_and_curves_after_deletion() {
        let mut e = recording();
        e.set_track_flex(TrackId::from_raw(2), None).unwrap();
        e.set_region_reverse(&[DRUMS], true).unwrap();
        e.set_region_stretch(&[DRUMS], 125.).unwrap();
        e.set_clip_fades(&[DRUMS], 8., 40.).unwrap();
        e.set_fade_type(&[DRUMS], moss_model::FadeType::XS).unwrap();
        e.set_fade_curve(&[DRUMS], true, -35).unwrap();
        e.set_fade_curve(&[DRUMS], false, 17).unwrap();
        let clipboard = copy(e.project());
        let original = e.project().clip(DRUMS).unwrap().clone();
        e.delete_clips(&[DRUMS]).unwrap();
        let id = clipboard.paste(&mut e, BASS, 50000).unwrap()[0];
        let pasted = e.project().clip(id).unwrap();
        assert_eq!(pasted.length, original.length);
        assert_eq!((pasted.source_start, pasted.source_end), (1001, 20000));
        assert!(pasted.reversed);
        assert_eq!(pasted.stretch, 1.25);
        assert_eq!(
            (
                pasted.fade_in_curve,
                pasted.fade_out_curve,
                pasted.fade_type
            ),
            (-35, 17, moss_model::FadeType::XS)
        );
    }

    #[test]
    fn paste_preserves_odd_source_ticks_at_half_tempo_and_rejects_a_midi_track() {
        let mut e = recording();
        e.set_follow_tempo(&[DRUMS], false).unwrap();
        e.set_bpm(Bpm::new(60.).unwrap()).unwrap();
        let clip = e.project().clip(DRUMS).unwrap().clone();
        let clipboard = copy(e.project());
        e.delete_clips(&[DRUMS]).unwrap();
        let before = e.project().clips().len();
        assert!(clipboard.paste(&mut e, TrackId::from_raw(1), 0).is_err());
        assert_eq!(e.project().clips().len(), before);

        let id = clipboard.paste(&mut e, BASS, 50_000).unwrap()[0];
        let pasted = e.project().clip(id).unwrap();
        assert!(!pasted.follow_tempo);
        assert_eq!((pasted.start, pasted.length), (50_000, clip.length));
        assert_eq!((pasted.source_start, pasted.source_end), (1_001, 20_000));
        assert_eq!(
            e.project().flex(pasted.source),
            e.project().flex(clip.source)
        );
    }
}
