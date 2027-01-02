//! Put the rendered audio on new tracks, and leave, mute or delete what it was made from.
//!
//! The only edit in the operation, after every recording is safely in the store.

use std::collections::{BTreeMap, BTreeSet};

use moss_project_model::{
    Automated, Clip, ClipId, EditError, Editor, Loop, MAX_TIME, Project, TrackId, TrackKind,
};

use super::bounce::Written;
use super::bounce_plan::Snapshot;
use super::{BounceResult, Destination, Piece, Placement, RenderOptions, SourceAction};
use crate::SessionError;
use crate::state::Core;

pub(in crate::sounds) fn place(
    core: &mut Core,
    snapshot: &Snapshot,
    pieces: &[Piece],
    written: &mut [Written],
    placement: &Placement,
    result: &mut BounceResult,
) -> Result<(), SessionError> {
    let options = &placement.options;
    let by = placement.by.as_ref();
    let before = &snapshot.project;
    let replace = options.destination == Destination::Replace;
    let action = if replace {
        SourceAction::Delete
    } else {
        options.source
    };
    let current = core.editor.project();
    if action != SourceAction::Leave && pieces.iter().any(|p| p.outside_route(current).is_some()) {
        return Err(SessionError::say(
            "A subtrack now feeds a destination outside the stack. Check the routing and bounce again.",
        ));
    }
    if by.is_some()
        && action != SourceAction::Leave
        && !pieces.iter().all(|p| {
            snapshot.same_inputs(current, p, options.render)
                && (!placement.replaces_tracks()
                    || p.tracks.iter().all(|&t| same_strip(before, current, t)))
        })
    {
        return Err(SessionError::say(
            "The sources or mix changed. Check the tracks and bounce again.",
        ));
    }
    let (delete_tracks, clips, to_mute) = sources_to_change(
        snapshot, current, pieces, written, placement, action, result,
    );
    crate::session::job_edit(&mut core.editor, by, "Bounce in Place", |editor| {
        let loops: Vec<_> = editor
            .project()
            .clips()
            .filter(|c| c.looped == Loop::UntilNext)
            .map(|c| (c.id, c.repeats_until))
            .collect();
        let mut below = BTreeMap::new();
        for (piece, file) in pieces.iter().zip(written) {
            // The regions as well, because somebody else can bounce one of them, or the
            // stack around this track, at the same moment.
            let members = before.with_subtracks(&piece.tracks);
            let clips = piece.clips.iter().filter(|&&id| {
                let clip = before.clip(id);
                clip.is_some_and(|clip| members.contains(&clip.track))
            });
            for &id in clips {
                editor.note_bounce_source(id);
            }
            if placement.tracks {
                for &id in &piece.tracks {
                    editor.note_bounce_source(id);
                }
            }
            let recording = file
                .recording
                .take()
                .expect("every in-place file is a recording");
            let source = piece.anchor(before);
            let after = below
                .get(&source)
                .copied()
                .or_else(|| current_track(editor, source));
            let track = editor.add_track(TrackKind::Audio, &piece.name, after)?;
            below.insert(source, track);
            copy_mix(
                editor,
                before,
                piece,
                track,
                options.render.include_volume_pan,
            )?;
            if piece.combined() {
                result
                    .remarks
                    .push("The combined audio uses the first track’s output and sends.".into());
            }
            let (start, end) = piece.range;
            result.recordings.push(recording.file);
            // Somebody may have changed the tempo since the sound was rendered.
            let tempo = before.tempo().from(start, MAX_TIME);
            let clip = editor.add_recording_with_tempo(
                track,
                recording,
                start,
                start,
                &piece.name,
                &tempo,
            )?;
            if !options.tail_in_region && editor.project().clip(clip).is_some_and(|c| c.end() > end)
            {
                editor.trim_right(&[(clip, end)])?;
            }
            if let Some(name) = piece
                .outside_route(before)
                .or_else(|| piece.outside_route(editor.project()))
            {
                let name = name.to_owned();
                // Leave Sources. Mute the region, since a copied mute curve
                // could open the new strip again.
                editor.mute_clips(&[clip], true)?;
                result.remarks.push(format!(
                    "Muted the print. The sources still feed “{name}” outside the stack."
                ));
            }
            result.tracks.push(track);
            result.regions.push(clip);
        }
        if !delete_tracks.is_empty() {
            editor.delete_tracks(&delete_tracks)?;
        }
        if !clips.is_empty() {
            match action {
                SourceAction::Leave => {}
                SourceAction::Mute => editor.mute_clips(&clips, true)?,
                SourceAction::Delete => editor.delete_clips(&clips)?,
            }
        }
        if !to_mute.is_empty() {
            editor.mute_clips(&to_mute, true)?;
        }
        // A longer tail or a missing neighbour can expose another repeat.
        for (id, end) in loops {
            if editor
                .project()
                .clip(id)
                .is_some_and(|c| c.repeats_until > end)
            {
                editor.loop_clips(&[id], Loop::Until(end))?;
            }
        }
        Ok(())
    })?;
    Ok(())
}

/// The tracks to delete, the regions for `action`, and those that are only muted
/// although they should be deleted.
fn sources_to_change(
    snapshot: &Snapshot,
    current: &Project,
    pieces: &[Piece],
    written: &[Written],
    placement: &Placement,
    action: SourceAction,
    result: &mut BounceResult,
) -> (Vec<TrackId>, Vec<ClipId>, Vec<ClipId>) {
    let before = &snapshot.project;
    let mut delete_tracks = BTreeSet::new();
    let (mut clips, mut to_mute) = (Vec::new(), Vec::new());
    let mut keep_tracks = BTreeSet::new();
    if action != SourceAction::Leave {
        let mut changed = false;
        for (piece, file) in pieces.iter().zip(written.iter()) {
            if file.peak == 0.0 {
                keep_tracks.extend(piece.tracks.iter().copied());
                continue;
            }
            if !snapshot.same_mix(current, piece, placement.options.render) {
                keep_tracks.extend(piece.tracks.iter().copied());
                changed |= piece.tracks.iter().any(|&id| current.track(id).is_some());
                continue;
            }
            // Somebody will want to print it again when the last sound is there.
            let is_older =
                action == SourceAction::Delete && !piece.clips.is_disjoint(&snapshot.older);
            let clips = match is_older {
                true => &mut to_mute,
                false => &mut clips,
            };
            if let [id] = piece.tracks.as_slice()
                && before.track(*id).is_some_and(|t| t.kind == TrackKind::Bus)
            {
                if !piece.clips.is_disjoint(&snapshot.missing) {
                    continue;
                }
                if action == SourceAction::Delete && !is_older {
                    delete_tracks.insert(*id);
                } else {
                    // Side-chain sources outside the stack only drove effects.
                    let members = before.with_subtracks(&[*id]);
                    clips.extend(
                        piece.clips.iter().copied().filter(|&id| {
                            before.clip(id).is_some_and(|c| members.contains(&c.track))
                        }),
                    );
                }
                continue;
            }
            if is_older {
                keep_tracks.extend(piece.tracks.iter().copied());
            } else if placement.replaces_tracks() {
                for &id in &piece.tracks {
                    if same_strip(before, current, id) {
                        delete_tracks.insert(id);
                    } else {
                        changed |= current.track(id).is_some();
                    }
                }
            }
            for &id in &piece.clips {
                if snapshot.missing.contains(&id) {
                    if let Some(clip) = before.clip(id) {
                        keep_tracks.insert(clip.track);
                    }
                } else if same_region(before, current, id) {
                    clips.push(id);
                } else {
                    changed |= current.clip(id).is_some();
                }
            }
        }
        // One file per region can leave a silent and an audible piece on the
        // same track. Keep the track and replace just the audible regions.
        delete_tracks.retain(|id| !keep_tracks.contains(id));
        for clips in [&mut clips, &mut to_mute] {
            clips.retain(|&id| {
                current
                    .clip(id)
                    .is_some_and(|c| !delete_tracks.contains(&c.track))
            });
        }
        if changed {
            result
                .remarks
                .push("Sources edited during the bounce were left in place.".into());
        }
        if !to_mute.is_empty() {
            result.remarks.push(
                "Muted the sources instead of deleting them, because their last sound is not in the print."
                    .into(),
            );
        }
        warn_if_uncovered(current, &[clips.as_slice(), &to_mute].concat(), result);
    }
    (delete_tracks.into_iter().collect(), clips, to_mute)
}

fn warn_if_uncovered(project: &Project, clips: &[ClipId], result: &mut BounceResult) {
    let removed: BTreeSet<_> = clips.iter().copied().collect();
    let tracks: BTreeSet<_> = clips
        .iter()
        .filter_map(|&id| project.clip(id))
        .filter(|c| c.kind == TrackKind::Audio)
        .map(|c| c.track)
        .collect();
    let mut names = Vec::new();
    for track in tracks {
        let was = project.heard_spans(track, |c| removed.contains(&c.id));
        for span in project.audio_spans_of(track, |c| !removed.contains(&c.id)) {
            let index = was.partition_point(|s| s.end <= span.start);
            if was.get(index).is_some_and(|s| s.start < span.end)
                && let Some(clip) = project.clip(span.clip)
            {
                names.push(if clip.name.trim().is_empty() {
                    project.track(track).map_or("Untitled", |t| t.name.as_str())
                } else {
                    &clip.name
                });
            }
        }
    }
    if !names.is_empty() {
        result.remarks.push(format!(
            "You can now hear {} underneath.",
            super::bounce_plan::list(names)
        ));
    }
}

fn current_track(editor: &Editor, track: TrackId) -> Option<TrackId> {
    editor.project().track(track).map(|t| t.id)
}

fn same_clip(before: &Project, now: &Project, clip: &Clip) -> bool {
    let source = clip.source;
    let Some(mut old) = before.clip(clip.id).cloned() else {
        return false;
    };
    // An earlier bounce may have fixed an automatic loop at its old end.
    if old.repeats_until == clip.repeats_until {
        old.looped = clip.looped;
    }
    let same_edits = |id| {
        before.flex(id) == now.flex(id) && before.pitch_notes(id, &[]) == now.pitch_notes(id, &[])
    };
    // Only window bounces can follow a new tempo. A recording of fixed
    // duration then spans a different number of ticks.
    let same_window = if before.tempo() != now.tempo() {
        old.repeats_until = clip.repeats_until;
        old.is_same_but_for_tempo(clip)
    } else {
        old == *clip
    };
    same_window
        && before.track(clip.track).map(|t| t.flex) == now.track(clip.track).map(|t| t.flex)
        && before.source(source) == now.source(source)
        && before.notes(source) == now.notes(source)
        && before.controls(source) == now.controls(source)
        && same_edits(source)
        && before.takes_of(clip) == now.takes_of(clip)
        && before
            .takes_of(clip)
            .into_iter()
            .flat_map(|f| &f.takes)
            .all(|t| t.source == source || same_edits(t.source))
}

pub(super) fn same_region(before: &Project, now: &Project, id: ClipId) -> bool {
    now.clip(id).is_some_and(|c| {
        same_clip(before, now, c)
            && (c.kind != TrackKind::Instrument
                || before.controllers_before(c) == now.controllers_before(c))
    })
}

/// Whether a whole track can go without losing an edit. [`Snapshot::same_mix`]
/// looks at its effects.
fn same_strip(before: &Project, now: &Project, id: TrackId) -> bool {
    before.track(id) == now.track(id)
        && before.clips_on(id).count() == now.clips_on(id).count()
        && now.clips_on(id).all(|c| same_clip(before, now, c))
        && before.sends(id) == now.sends(id)
        && before.automated(id) == now.automated(id)
        && before
            .automated(id)
            .into_iter()
            .all(|of| before.points(of) == now.points(of))
}

impl Snapshot {
    /// Whether a new render would give the same file for the same place.
    pub fn same_inputs(&self, now: &Project, piece: &Piece, options: RenderOptions) -> bool {
        self.project.tempo() == now.tempo()
            && self.project.bars() == now.bars()
            && self.same_mix(now, piece, options)
            && piece
                .clips
                .iter()
                .chain(&piece.lead.clips)
                .all(|&id| same_region(&self.project, now, id))
    }

    /// The same for everything but the chosen regions and the tempo, which the
    /// recording follows. The Arpeggiator's Catch can then differ by less than 1/120 s.
    /// A strip that is not printed carries its current fader to the new track.
    /// Whatever feeds a bus or a side chain was rendered with its regions,
    /// and with its mix if that was heard.
    fn same_mix(&self, now: &Project, piece: &Piece, options: RenderOptions) -> bool {
        let before = &self.project;
        let roots = &piece.tracks;
        // A chosen strip can also steer an effect on another one.
        let keys = before.upstream(
            roots
                .iter()
                .flat_map(|&id| before.slots(id))
                .filter(|slot| !slot.bypassed)
                .filter_map(|slot| before.heard_side_chain(slot)),
        );
        // Folders around the new track stay live, see Snapshot::plan.
        let inputs = |p: &Project| {
            let anchor = piece.anchor(p);
            let mut all = p.upstream(roots.iter().copied());
            for id in all.clone() {
                all.extend(p.remote_faders(id).filter(|&folder| {
                    !roots.contains(&id) || !p.remote_faders(anchor).any(|f| f == folder)
                }));
                all.extend(p.borrowed_instruments(id));
            }
            all
        };
        let tracks = inputs(before);
        if tracks != inputs(now) {
            return false;
        }
        // Side chains tap a strip in front of its fader.
        let feeds = |p: &Project, id| {
            let sends = p.sends(id).iter().filter(|s| !s.bypassed).map(|s| s.to);
            let output = p.track(id).and_then(|t| t.output);
            sends.chain(output).any(|to| tracks.contains(&to))
        };
        tracks.iter().all(|&id| {
            let (Some(old), Some(new)) = (before.track(id), now.track(id)) else {
                return false;
            };
            let is_root = roots.contains(&id);
            let full = !is_root || keys.contains(&id);
            let mix = match is_root {
                true => piece.combined() || options.include_volume_pan,
                false => old.kind == TrackKind::Folder || feeds(before, id) || feeds(now, id),
            };
            let lanes = |p: &Project| {
                p.automated(id)
                    .into_iter()
                    .filter(|of| match of {
                        Automated::Knob(..) | Automated::Parameter(..) => true,
                        Automated::Mute(_) => mix || full,
                        _ => mix,
                    })
                    .filter_map(|of| p.heard_curve(of).map(|curve| (of, curve.clone())))
                    .collect::<Vec<_>>()
            };
            self.same_slots(now, id)
                && (before.keys() == now.keys() || !now.can_hear_key(id))
                && (before.bars() == now.bars() || !now.can_hear_bars(id))
                && old.input == new.input
                && (!mix
                    || (old.volume_db, old.pan, old.output) == (new.volume_db, new.pan, new.output)
                        && before.sends(id) == now.sends(id))
                && (!full && !mix || old.muted == new.muted)
                && (old.kind != TrackKind::Bus
                    || before.with_subtracks(&[id]) == now.with_subtracks(&[id]))
                && (!full
                    || before.clips_on(id).count() == now.clips_on(id).count()
                        && now.clips_on(id).all(|c| same_clip(before, now, c)))
                && lanes(before) == lanes(now)
        })
    }
}

fn copy_mix(
    editor: &mut Editor,
    before: &Project,
    piece: &Piece,
    track: TrackId,
    include_volume_pan: bool,
) -> Result<(), EditError> {
    let source = piece.tracks[0];
    let baked = include_volume_pan || piece.combined();
    // Keep the latest mix when the file does not contain it. The original
    // track may have disappeared while the job was queued.
    let saved = (baked || editor.project().track(source).is_none()).then_some(before);
    let mix = saved.unwrap_or_else(|| editor.project());
    let Some(old) = mix.track(source).cloned() else {
        return Ok(());
    };
    let sends = mix.sends(source).to_vec();
    let muted = if piece.combined() {
        piece.all_muted(before)
    } else {
        old.muted && (!baked || mix.heard_curve(Automated::Mute(source)).is_none())
    };
    if old.output.is_none() {
        editor.set_output(&[track], None)?;
    } else if let Some(to) = old.output.and_then(|to| current_track(editor, to)) {
        editor.set_output(&[track], to)?;
    }
    if muted {
        editor.mute_tracks(&[track], true)?;
    }
    if old.ignores_automation {
        editor.ignore_automation(&[track], true)?;
    }
    if !baked {
        editor.set_volume(track, old.volume_db)?;
        editor.set_pan(track, old.pan)?;
        for lane in [Automated::Volume, Automated::Pan, Automated::Mute] {
            copy_curve(editor, saved, lane(source), lane(track))?;
        }
    }
    for send in sends {
        if editor.project().track(send.to).is_none() {
            continue;
        }
        let new = editor.add_send(track, send.to)?;
        editor.set_send_level(new, send.level_db)?;
        editor.set_send_tap(new, send.tap)?;
        editor.bypass_send(new, send.bypassed)?;
        copy_curve(
            editor,
            saved,
            Automated::Level(send.id),
            Automated::Level(new),
        )?;
    }
    Ok(())
}

fn copy_curve(
    editor: &mut Editor,
    saved: Option<&Project>,
    from: Automated,
    to: Automated,
) -> Result<(), EditError> {
    let points = saved.unwrap_or_else(|| editor.project()).points(from);
    if !points.is_empty() {
        let points: Vec<_> = points.iter().map(|p| (p.tick, p.value, p.bend)).collect();
        editor.add_course(to, &points)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_project_model::{Bpm, Choice, FileHash, FlexMode, NewTake, NewTakes, PitchNote, demo};

    #[test]
    fn a_change_to_another_take_protects_the_folder() {
        let mut e = demo::editor(0, 7);
        let track = TrackId::from_raw(2);
        e.set_track_flex(track, Some(FlexMode::Pitch)).unwrap();
        let takes = NewTakes {
            file: FileHash([3; 32]),
            frames: 192000,
            bpm: Bpm::default(),
            takes: [0., 96000.]
                .map(|frame| NewTake {
                    start: 0,
                    end: 4 * moss_project_model::TICKS_PER_QUARTER,
                    frame,
                })
                .to_vec(),
        };
        let id = e.record_takes(track, &takes, "Take").unwrap()[0];
        let clip = e.project().clip(id).unwrap().clone();
        let first = e.project().takes_of(&clip).unwrap().takes[0].id;
        let before = e.project().clone();
        e.choose_take(id, Choice::Take(first)).unwrap();
        e.shift_pitch(id, &[PitchNote::new(12000, 24000, 6000)], 30)
            .unwrap();
        e.choose_take(id, clip.chosen.unwrap().choice).unwrap();
        let now = e.project();
        assert_eq!(now.clip(id), Some(&clip));
        assert_eq!(before.takes_of(&clip), now.takes_of(&clip));
        assert!(!same_clip(&before, now, &clip));
    }
}
