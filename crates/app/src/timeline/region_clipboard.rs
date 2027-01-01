//! Copy captures the sound and window at the time of the command. The
//! original region may no longer exist when the user pastes.

use moss_project_model::{
    Clip, ClipId, ClipTarget, CompPart, Control, EditError, Editor, FlexMap, Loop, MAX_TIME,
    NewControl, NewNote, NewRecording, Note, NoteCopies, PitchNote, Project, Recording,
    RegionAutomation, SavedMidiTake, TakeId, Ticks, TrackId,
};
use std::ops::Range;
use std::sync::Arc;

#[derive(Default)]
pub struct Clipboard {
    saved: Vec<Saved>,
    pub automation: RegionAutomation,
    /// Cut has already settled the question for every paste.
    pub cut: bool,
}

struct Saved {
    clip: Clip,
    row: usize,
    recording: Option<Recording>,
    flex: FlexMap,
    pitches: Vec<PitchNote>,
    notes: Arc<Vec<Note>>,
    controls: Arc<Vec<Control>>,
    length: Ticks,
    /// What it played if it had takes.
    takes: Vec<CompPart>,
    take_edits: Vec<TakeEdits>,
    /// All its takes if they are of notes.
    midi_takes: Vec<SavedMidiTake>,
}

#[derive(PartialEq)]
struct TakeEdits {
    id: TakeId,
    recording: Option<Recording>,
    flex: FlexMap,
    pitches: Vec<PitchNote>,
}

fn take_edits(project: &Project, clip: &Clip) -> Vec<TakeEdits> {
    project
        .takes_of(clip)
        .into_iter()
        .flat_map(|f| &f.takes)
        .map(|t| TakeEdits {
            id: t.id,
            recording: project.recording(t.source).cloned(),
            flex: project.flex(t.source),
            pitches: project.pitch_notes(t.source, &[]),
        })
        .collect()
}

fn played(project: &Project, clip: &Clip) -> Vec<CompPart> {
    let folder = project.takes_of(clip).zip(clip.chosen);
    folder.map_or(Vec::new(), |(folder, chosen)| folder.parts(chosen.choice))
}

impl Clipboard {
    pub fn is_empty(&self) -> bool {
        self.saved.is_empty()
    }

    pub fn regions<'a>(project: &Project, clips: impl Iterator<Item = &'a Clip>) -> Self {
        // Folding a stack changes its row, never the distance between sources.
        let tracks = project.tracks_in_order();
        // What is pasted later lies on top of what starts together with it.
        let mut clips: Vec<_> = clips.collect();
        clips.sort_by_key(|clip| clip.height());
        let ids: Vec<_> = clips.iter().map(|c| c.id).collect();
        let saved = clips
            .into_iter()
            .filter_map(|clip| {
                Some(Saved {
                    clip: clip.clone(),
                    row: tracks.iter().position(|t| t.id == clip.track)?,
                    recording: project.recording(clip.source).cloned(),
                    flex: project.flex(clip.source),
                    pitches: project.pitch_notes(clip.source, &[]),
                    notes: project.notes(clip.source),
                    controls: project.controls(clip.source),
                    length: project.source(clip.source)?.end,
                    takes: played(project, clip),
                    take_edits: take_edits(project, clip),
                    midi_takes: project.saved_midi_takes(clip),
                })
            })
            .collect();
        Self {
            saved,
            automation: project.region_automation(&ids),
            cut: false,
        }
    }

    pub fn targets(
        &self,
        project: &Project,
        track: TrackId,
        at: Ticks,
    ) -> Result<Vec<ClipTarget>, EditError> {
        let Some(first) = self.saved.iter().map(|s| s.clip.start).min() else {
            return Ok(vec![]);
        };
        let rows: Vec<_> = self.saved.iter().map(|s| (s.clip.track, s.row)).collect();
        let destinations = moss_project_session::Session::paste_tracks(project, track, &rows)?;
        let mut targets = Vec::new();
        for (saved, destination) in self.saved.iter().zip(destinations) {
            let destination = destination.ok_or(EditError::Impossible(
                n!("Select a track with enough tracks below it to paste these regions.").0,
            ))?;
            targets.push(ClipTarget {
                clip: saved.clip.id,
                track: destination,
                start: at + saved.clip.start - first,
            });
        }
        Ok(targets)
    }

    pub(super) fn spans<'a>(
        &'a self,
        project: &'a Project,
        targets: &'a [ClipTarget],
        shift: Ticks,
        copy_existing: bool,
    ) -> impl Iterator<Item = (TrackId, Range<Ticks>)> + 'a {
        self.saved.iter().zip(targets).map(move |(saved, target)| {
            let clip = &saved.clip;
            let start = target.start + shift;
            let end = start + clip.length_at_tempo(start, project.tempo(), copy_existing);
            let end = match clip.looped {
                Loop::Until(tick) => end.max(tick.saturating_add(start - clip.start).min(MAX_TIME)),
                // The next region can stop an open loop after its first pass.
                Loop::Off | Loop::UntilNext => end,
            };
            (target.track, start..end)
        })
    }

    #[cfg(test)]
    fn paste(
        &self,
        editor: &mut Editor,
        track: TrackId,
        at: Ticks,
    ) -> Result<Vec<ClipId>, EditError> {
        let targets = self.targets(editor.project(), track, at)?;
        let copy_existing = self.can_copy_existing(editor.project());
        self.paste_at(editor, &targets, copy_existing)
    }

    pub(super) fn can_copy_existing(&self, project: &Project) -> bool {
        self.saved.iter().all(|saved| saved.unchanged(project))
    }

    pub fn paste_at(
        &self,
        editor: &mut Editor,
        targets: &[ClipTarget],
        copy_existing: bool,
    ) -> Result<Vec<ClipId>, EditError> {
        for saved in &self.saved {
            // A pasted folder of audio shares its takes. Rewriting one here would
            // also undo edits in every other region using that folder.
            if saved.recording.is_some()
                && saved.clip.chosen.is_some()
                && take_edits(editor.project(), &saved.clip) != saved.take_edits
            {
                return Err(EditError::Impossible(
                    n!("the takes changed or are missing here. Copy the folder again or flatten it before copying").0,
                ));
            }
        }
        // The model preserves shared sources and borrowed instruments.
        if copy_existing {
            return editor.copy_clips(targets, false);
        }
        editor.group(n!("Paste Regions").0, |editor| {
            let mut copies = NoteCopies::default();
            self.saved
                .iter()
                .zip(targets)
                .map(|(saved, &target)| saved.restore(editor, target, &mut copies))
                .collect()
        })
    }
}

impl Saved {
    fn unchanged(&self, project: &Project) -> bool {
        project.clip(self.clip.id) == Some(&self.clip)
            && project.recording(self.clip.source) == self.recording.as_ref()
            && project.flex(self.clip.source) == self.flex
            && project.pitch_notes(self.clip.source, &[]) == self.pitches
            && project.notes(self.clip.source) == self.notes
            && project.controls(self.clip.source) == self.controls
            && played(project, &self.clip) == self.takes
            && project.saved_midi_takes(&self.clip) == self.midi_takes
    }

    fn restore(
        &self,
        editor: &mut Editor,
        target: ClipTarget,
        copies: &mut NoteCopies,
    ) -> Result<ClipId, EditError> {
        let c = &self.clip;
        let track = target.track;
        let id = if !self.midi_takes.is_empty() {
            editor.paste_midi_takes(c, &self.midi_takes, copies, track, target.start)?
        } else if c.chosen.is_some() {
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
            if !self.pitches.is_empty() {
                editor.restore_pitch(id, &self.pitches)?;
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
            let notes: Vec<_> = self.notes.iter().map(NewNote::from).collect();
            editor.add_notes(source, &notes)?;
            let controls: Vec<_> = self.controls.iter().map(NewControl::from).collect();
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
    use moss_project_model::{Bpm, FlexMode, FlexPoint, UndoScope, demo};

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
        e.set_fade_type(&[DRUMS], moss_project_model::FadeType::XS)
            .unwrap();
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
            (-35, 17, moss_project_model::FadeType::XS)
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

    #[test]
    fn paste_recalls_pitch_at_copy_even_with_flex_off() {
        for cut in [true, false] {
            let mut e = recording();
            let track = e.project().clip(DRUMS).unwrap().track;
            e.set_track_flex(track, Some(FlexMode::Pitch)).unwrap();
            let n = moss_project_model::PitchNote::new(12000, 24000, 6000);
            e.shift_pitch(DRUMS, &[n], 200).unwrap();
            e.set_region_transpose(&[DRUMS], 3).unwrap();
            e.set_region_fine_tune(&[DRUMS], -20).unwrap();
            let clipboard = copy(e.project());
            if cut {
                e.delete_clips(&[DRUMS]).unwrap();
            } else {
                e.shift_pitch(DRUMS, &[n], -700).unwrap();
            }
            let mut other = demo::editor(2, 8);
            for dest in [&mut e, &mut other] {
                let id = clipboard.paste(dest, BASS, 0).unwrap()[0];
                let clip = dest.project().clip(id).unwrap();
                assert_eq!((clip.transpose, clip.fine_tune), (3, -20));
                assert_eq!(
                    dest.project().pitch_notes(clip.source, &[]),
                    [moss_project_model::PitchNote { shift: 200, ..n }]
                );
                assert_eq!(dest.project().track(BASS).unwrap().flex, None);
            }
        }
    }

    #[test]
    fn paste_warns_when_a_shared_take_was_retuned() {
        let mut e = recording();
        let track = e.project().clip(DRUMS).unwrap().track;
        e.set_track_flex(track, Some(FlexMode::Pitch)).unwrap();
        let other = e
            .copy_clips(
                &[ClipTarget {
                    clip: DRUMS,
                    track,
                    start: 1001,
                }],
                false,
            )
            .unwrap()[0];
        let id = e.pack_takes(&[DRUMS, other]).unwrap();
        let note = moss_project_model::PitchNote::new(12000, 24000, 6100);
        e.shift_pitch(id, &[note], 70).unwrap();
        let saved = Clipboard::regions(e.project(), e.project().clip(id).into_iter());
        e.delete_clips(&[id]).unwrap();
        let pasted = saved.paste(&mut e, track, 0).unwrap()[0];
        let source = e.project().clip(pasted).unwrap().source;
        assert_eq!(e.project().pitch_notes(source, &[])[0].shift, 70);
        e.shift_pitch(pasted, &[note], 100).unwrap();
        assert!(
            matches!(saved.paste(&mut e, BASS, 0), Err(EditError::Impossible(message)) if message.contains("take"))
        );
    }

    #[test]
    fn pasted_halves_of_a_midi_folder_can_be_joined_after_a_cut() {
        use moss_project_model::{NewMidiTake, TICKS_PER_WHOLE as BAR, TrackKind};
        for cut in [false, true] {
            let mut e = demo::editor(2, 7);
            let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
            let takes = [60, 62].map(|key| NewMidiTake {
                start: 0,
                end: 2 * BAR,
                notes: [0, BAR]
                    .map(|start| NewNote {
                        hold: Default::default(),
                        start,
                        length: BAR / 4,
                        key,
                        velocity: 90,
                    })
                    .to_vec(),
                controls: Vec::new(),
                ..Default::default()
            });
            let left = e.record_midi_takes(track, None, &takes, Some(1)).unwrap();
            let right = e.split_clips(&[left], BAR).unwrap()[0];
            let alias = e
                .copy_clips(
                    &[ClipTarget {
                        clip: left,
                        track,
                        start: 2 * BAR,
                    }],
                    true,
                )
                .unwrap()[0];
            let clipboard = Clipboard::regions(e.project(), e.project().clips_on(track));
            if cut {
                e.delete_clips(&[left, right, alias]).unwrap();
            }
            let mut last = None;
            for at in [3 * BAR, 6 * BAR] {
                let ids = clipboard.paste(&mut e, track, at).unwrap();
                assert_eq!(ids.len(), 3);
                let choice = |id| e.project().clip(id).unwrap().chosen.unwrap();
                assert_eq!(choice(ids[0]), choice(ids[1]));
                assert_eq!(choice(ids[0]), choice(ids[2]));
                assert_ne!(last, Some(choice(ids[0]).folder));
                last = Some(choice(ids[0]).folder);
                assert_eq!(e.join_clips(&ids[..2]).unwrap(), ids[0]);
            }
        }
    }

    #[test]
    fn cutting_and_pasting_flattened_takes_keeps_one_key_and_pedal() {
        use moss_project_model::{ControlKind, NewMidiTake, TICKS_PER_QUARTER as Q, TrackKind};
        let mut e = demo::editor(2, 7);
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let edge = e.new_id();
        let hold = |start| moss_project_model::Hold {
            from: (start > 0).then_some(edge),
            to: (start == 0).then_some(edge),
        };
        let clips = [0, 4 * Q].map(|start| {
            let clip = e.add_midi_clip(track, start, 4 * Q, "").unwrap();
            let at = start.max(Q);
            let down = NewControl {
                tick: at,
                kind: ControlKind::Controller(64),
                amount: 1.,
                hold: hold(start),
                bend: Default::default(),
            };
            let mut take = NewMidiTake {
                start,
                end: start + 4 * Q,
                notes: vec![NewNote {
                    start: at,
                    length: 5 * Q - at,
                    key: 60,
                    velocity: 127,
                    hold: hold(start),
                }],
                controls: vec![down],
                ..Default::default()
            };
            if start > 0 {
                take.controls.push(NewControl {
                    tick: 6 * Q,
                    amount: 0.,
                    hold: Default::default(),
                    ..down
                });
            }
            e.record_midi_takes(track, Some(clip), &[take], Some(0))
                .unwrap()
        });
        e.flatten_takes(&clips).unwrap();
        let clipboard = Clipboard::regions(e.project(), e.project().clips_on(track));
        e.delete_clips(&clips).unwrap();
        clipboard.paste(&mut e, track, 12 * Q).unwrap();
        let music = e.project().performance(track);
        assert_eq!(music.notes.len(), 1);
        let n = music.notes[0];
        assert_eq!(
            (n.start, n.end, n.key, n.hold),
            (13 * Q, 17 * Q, 60, Default::default())
        );
        let pedal: Vec<_> = music
            .controls
            .iter()
            .map(|c| (c.tick, c.amount, c.hold))
            .collect();
        assert_eq!(
            pedal,
            [
                (13 * Q, 1., hold(0)),
                (16 * Q, 1., hold(4 * Q)),
                (18 * Q, 0., Default::default())
            ]
        );
    }
}
