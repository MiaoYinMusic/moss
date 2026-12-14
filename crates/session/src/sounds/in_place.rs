//! The only edit in the operation, after every recording is safely in the store.

use std::collections::{BTreeMap, BTreeSet};

use moss_model::{
    Automated, Clip, ClipId, EditError, Editor, Loop, MAX_TIME, Project, TrackId, TrackKind,
};

use super::bounce::Written;
use super::bounce_plan::Snapshot;
use super::export::{BounceResult, Destination, Piece, Placement, SourceAction};
use crate::SessionError;
use crate::state::Core;

pub(super) fn place(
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
    let (delete_tracks, clips) = sources_to_change(
        snapshot,
        core.editor.project(),
        pieces,
        written,
        replace && placement.tracks,
        action,
        result,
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

fn sources_to_change(
    snapshot: &Snapshot,
    current: &Project,
    pieces: &[Piece],
    written: &[Written],
    replace_tracks: bool,
    action: SourceAction,
    result: &mut BounceResult,
) -> (Vec<TrackId>, Vec<ClipId>) {
    let before = &snapshot.project;
    let mut delete_tracks = BTreeSet::new();
    let mut clips = Vec::new();
    let mut keep_tracks = BTreeSet::new();
    // Report the missing returns even for a silent render or Leave Sources.
    for piece in pieces {
        if let [bus] = piece.tracks.as_slice()
            && before.stack_kind(*bus) == Some(moss_model::StackKind::Summing)
        {
            let outside: BTreeSet<_> = before
                .descendants(*bus)
                .flat_map(|id| before.sends(id))
                .filter(|s| {
                    !s.bypassed && s.to != *bus && !before.ancestors(s.to).any(|p| p == *bus)
                })
                .filter_map(|s| before.track(s.to))
                .map(|t| t.name.as_str())
                .collect();
            for name in outside {
                keep_tracks.insert(*bus);
                result.remarks.push(format!(
                    "Kept the sources because the bounce does not include the send to “{name}”."
                ));
            }
        }
    }
    if action != SourceAction::Leave {
        let mut changed = false;
        let mut checked = BTreeMap::new();
        for (piece, file) in pieces.iter().zip(written.iter()) {
            if file.peak == 0.0 {
                keep_tracks.extend(piece.tracks.iter().copied());
                continue;
            }
            if let [id] = piece.tracks.as_slice()
                && before.track(*id).is_some_and(|t| t.kind == TrackKind::Bus)
            {
                if keep_tracks.contains(id) {
                    continue;
                }
                // Never remove unrelated inputs of a bus or newly arrived descendants.
                let members = before.with_subtracks(&[*id]);
                let inputs = before.upstream([*id]);
                if members == current.with_subtracks(&[*id])
                    && inputs == current.upstream([*id])
                    && inputs.iter().all(|t| members.contains(t))
                    && piece.clips.is_disjoint(&snapshot.missing)
                    && members
                        .iter()
                        .all(|&t| before.clips_on(t).all(|c| piece.clips.contains(&c.id)))
                    && members
                        .iter()
                        .all(|&t| snapshot.same_slots(current, t) && same_strip(before, current, t))
                {
                    if action == SourceAction::Delete {
                        delete_tracks.insert(*id);
                    } else {
                        clips.extend(piece.clips.iter().copied().filter(|&id| {
                            before.clip(id).is_some_and(|c| members.contains(&c.track))
                        }));
                    }
                } else {
                    changed = true;
                }
                continue;
            }
            for &track in &piece.tracks {
                if current.track(track).is_none() {
                    continue;
                }
                let unchanged = *checked.entry(track).or_insert_with(|| {
                    snapshot.same_slots(current, track)
                        && (!replace_tracks || same_strip(before, current, track))
                });
                if replace_tracks && unchanged {
                    delete_tracks.insert(track);
                }
            }
            for &id in &piece.clips {
                if snapshot.missing.contains(&id) {
                    if let Some(clip) = before.clip(id) {
                        keep_tracks.insert(clip.track);
                    }
                    continue;
                }
                if let Some(clip) = current.clip(id) {
                    if checked.get(&clip.track) == Some(&true) && same_clip(before, current, clip) {
                        clips.push(id);
                    } else {
                        changed = true;
                    }
                }
            }
        }
        // One file per region can leave a silent and an audible piece on the
        // same track. Keep the track and replace just the audible regions.
        delete_tracks.retain(|id| !keep_tracks.contains(id));
        clips.retain(|&id| {
            current
                .clip(id)
                .is_some_and(|c| !delete_tracks.contains(&c.track))
        });
        if changed || checked.values().any(|same| !same) {
            result
                .remarks
                .push("Sources edited during the bounce were left in place.".into());
        }
        warn_if_uncovered(current, &clips, result);
    }
    (delete_tracks.into_iter().collect(), clips)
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

pub(super) fn same_clip(before: &Project, now: &Project, clip: &Clip) -> bool {
    let source = clip.source;
    let Some(mut old) = before.clip(clip.id).cloned() else {
        return false;
    };
    // An earlier bounce may have fixed an automatic loop at its old end.
    if old.repeats_until == clip.repeats_until {
        old.looped = clip.looped;
    }
    old.repeats_until = clip.repeats_until;
    let same_edits = |id| {
        before.flex(id) == now.flex(id) && before.pitch_notes(id, &[]) == now.pitch_notes(id, &[])
    };
    old.is_same_but_for_tempo(clip)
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

/// Check before inserting anything. A track replacement would otherwise hide
/// new regions, automation or a new plug-in that arrived during the render.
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
        let points: Vec<_> = points.iter().map(|p| (p.tick, p.value)).collect();
        editor.add_points(to, &points)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_model::{Bpm, Choice, FileHash, FlexMode, NewTake, NewTakes, PitchNote, demo};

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
                    end: 4 * moss_model::TICKS_PER_QUARTER,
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
