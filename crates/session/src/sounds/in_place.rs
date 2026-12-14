//! The only edit in the operation, after every recording is safely in the store.

use std::collections::{BTreeMap, BTreeSet};

use moss_model::{Automated, Clip, EditError, Editor, NewRecording, Project, TrackId, TrackKind};

use super::export::{BounceResult, Destination, InPlaceOptions, Piece, SourceAction};
use crate::SessionError;
use crate::state::Core;

pub(super) fn place(
    core: &mut Core,
    before: &Project,
    pieces: &[Piece],
    recordings: impl Iterator<Item = NewRecording>,
    options: &InPlaceOptions,
    tracks: bool,
    result: &mut BounceResult,
) -> Result<(), SessionError> {
    let current = core.editor.project();
    let replace = options.destination == Destination::Replace;
    let sources: BTreeSet<_> = pieces
        .iter()
        .flat_map(|p| p.tracks.iter().copied())
        .collect();
    let unchanged: Vec<_> = sources
        .into_iter()
        .filter(|&id| {
            same_strip(before, current, id)
                && (!replace
                    || !tracks
                    || (before.clips_on(id).count() == current.clips_on(id).count()
                        && current.clips_on(id).all(|c| same_clip(before, current, c))))
        })
        .collect();
    let mut clips = Vec::new();
    let mut changed = false;
    for id in pieces.iter().flat_map(|p| &p.clips) {
        if let Some(clip) = current.clip(*id) {
            if unchanged.contains(&clip.track) && same_clip(before, current, clip) {
                clips.push(*id);
            } else {
                changed = true;
            }
        }
    }
    if changed && (replace || options.source != SourceAction::Leave) {
        result
            .remarks
            .push("Sources edited during the bounce were left in place.".into());
    }
    core.editor
        .group_within(moss_sync::MAX_CHANGE, "Bounce in Place", |editor| {
            let mut below = BTreeMap::new();
            for (piece, recording) in pieces.iter().zip(recordings) {
                let source = piece.tracks[0];
                let after = below
                    .get(&source)
                    .copied()
                    .or_else(|| current_track(editor, source));
                let track = editor.add_track(TrackKind::Audio, &piece.name, after)?;
                below.insert(source, track);
                copy_mix(
                    editor,
                    before,
                    source,
                    track,
                    options.render.include_volume_pan,
                )?;
                if piece.tracks.len() > 1 {
                    result.remarks.push(
                        "The combined audio uses the first track’s routing and mixer settings."
                            .into(),
                    );
                }
                let (start, end) = piece.range;
                result.recordings.push(recording.file);
                let clip = editor.add_recording(track, recording, start, start, &piece.name)?;
                if !options.tail_in_region
                    && editor.project().clip(clip).is_some_and(|c| c.end() > end)
                {
                    editor.trim_right(&[(clip, end)])?;
                }
                result.tracks.push(track);
                result.regions.push(clip);
            }
            if replace && tracks {
                if !unchanged.is_empty() {
                    editor.delete_tracks(&unchanged)?;
                }
            } else if !clips.is_empty() {
                match if replace {
                    SourceAction::Delete
                } else {
                    options.source
                } {
                    SourceAction::Leave => {}
                    SourceAction::Mute => editor.mute_clips(&clips, true)?,
                    SourceAction::Delete => editor.delete_clips(&clips)?,
                }
            }
            Ok(())
        })?;
    Ok(())
}

fn current_track(editor: &Editor, track: TrackId) -> Option<TrackId> {
    editor.project().track(track).map(|t| t.id)
}

fn same_clip(before: &Project, now: &Project, clip: &Clip) -> bool {
    let source = clip.source;
    before.clip(clip.id) == Some(clip)
        && before.source(source) == now.source(source)
        && before.notes(source) == now.notes(source)
        && before.controls(source) == now.controls(source)
        && before.flex(source) == now.flex(source)
        && before.takes_of(clip) == now.takes_of(clip)
}

/// Check before inserting anything. A track replacement would otherwise hide
/// new regions, automation or a new plug-in that arrived during the render.
fn same_strip(before: &Project, now: &Project, id: TrackId) -> bool {
    before.track(id) == now.track(id)
        && before.slots(id) == now.slots(id)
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
    source: TrackId,
    track: TrackId,
    baked: bool,
) -> Result<(), EditError> {
    let Some(old) = before.track(source) else {
        return Ok(());
    };
    if let Some(to) = old.output.and_then(|to| current_track(editor, to)) {
        editor.set_output(&[track], to)?;
    }
    if old.muted && (!baked || before.heard_curve(Automated::Mute(source)).is_none()) {
        editor.mute_tracks(&[track], true)?;
    }
    if old.ignores_automation {
        editor.ignore_automation(&[track], true)?;
    }
    if !baked {
        editor.set_volume(track, old.volume_db)?;
        editor.set_pan(track, old.pan)?;
        for lane in [Automated::Volume, Automated::Pan, Automated::Mute] {
            copy_curve(editor, before, lane(source), lane(track))?;
        }
    }
    for send in before.sends(source) {
        if editor.project().track(send.to).is_none() {
            continue;
        }
        let new = editor.add_send(track, send.to)?;
        editor.set_send_level(new, send.level_db)?;
        editor.set_send_tap(new, send.tap)?;
        editor.bypass_send(new, send.bypassed)?;
        copy_curve(
            editor,
            before,
            Automated::Level(send.id),
            Automated::Level(new),
        )?;
    }
    Ok(())
}

fn copy_curve(
    editor: &mut Editor,
    before: &Project,
    from: Automated,
    to: Automated,
) -> Result<(), EditError> {
    let points = before.points(from);
    if !points.is_empty() {
        let points: Vec<_> = points.iter().map(|p| (p.tick, p.value)).collect();
        editor.add_points(to, &points)?;
    }
    Ok(())
}
