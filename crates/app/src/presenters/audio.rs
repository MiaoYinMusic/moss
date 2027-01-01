//! One audio editor per window, and what else moves the hits of recordings.

use std::sync::Arc;

use gpui::{App, Entity};
use moss_project_model::{
    Clip, ClipId, EditError, Editor, FlexMode, Project, Take, Ticks, TrackId, TrackKind,
};
use moss_project_session::{Analysis, Changed, FileState, Session, SessionError};
use moss_ui_kit::words::Text;

use crate::audio_editor::{AudioContent, AudioEditor, AudioEvent, AudioRegion};
use crate::project_window::workspace::Workspace;
use crate::timeline::paint::colors;
use crate::timeline::takes::piece;

const STILL_LISTENING: Text =
    n!("Moss is still looking for the hits in this recording. Try again in a moment.");
const DAMAGED_FILE: Text = n!("The audio file is damaged. Restore a complete copy.");
/// Where Moss reads no audio files, the file may well be here.
const NO_HITS: Text = match moss_media_files::CANNOT_READ {
    Some(reason) => Text(reason),
    None => n!(concat!(
        "The sound file of this recording is not on this ",
        computer!(),
        " yet, so Moss cannot look for the hits in it."
    )),
};

/// Where a region can be cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cuts {
    Transients,
    FlexMarkers,
}

/// What the audio editor shows was last made from this.
#[derive(Default)]
pub struct Audio {
    track: Option<TrackId>,
    selected: Vec<ClipId>,
    is_silent: bool,
}

/// The audio track that the editor shows. It is the selected one, unless regions
/// are selected only on others.
pub fn track_of(w: &Workspace) -> Option<TrackId> {
    let selected = w.selection().track;
    let is_on_it = |clip: &Clip| Some(clip.track) == selected;
    let track = match w.selected_regions().next() {
        Some(first) if !w.selected_regions().any(is_on_it) => Some(first.track),
        _ => selected,
    };
    audio_track(w, track?)
}

/// The track whose Flex the key switches.
pub fn flex_track(w: &Workspace) -> Option<TrackId> {
    let session = w.session();
    let selected = session.audio_tracks(&session.selected_tracks());
    let focused = w.selection().track.filter(|track| selected.contains(track));
    let first = selected.first().copied();
    focused.or(first).or_else(|| track_of(w))
}

fn is_silent(w: &Workspace, track: Option<TrackId>) -> bool {
    track.is_some_and(|track| w.session().silence(track).is_some())
}

fn audio_track(w: &Workspace, track: TrackId) -> Option<TrackId> {
    let track = w.project().track(track)?;
    (track.kind == TrackKind::Audio).then_some(track.id)
}

impl Audio {
    /// Also call when the selection has changed, even if nothing else has.
    pub fn changed(
        &mut self,
        w: &Workspace,
        changed: &Changed,
        editor: &Entity<AudioEditor>,
        cx: &mut App,
    ) {
        let track = track_of(w);
        let selected = &w.selection().regions;
        let is_same = self.track == track
            && self.selected == *selected
            && self.is_silent == is_silent(w, track);
        // Of nothing, nothing can change.
        let is_quiet =
            changed.project.is_empty() && changed.files.is_empty() && !changed.region_gains;
        if !is_same || (track.is_some() && !is_quiet) {
            self.refresh(w, editor, cx);
        }
        // While it plays, every frame of the window asks for this.
        if !w.session().transport().playing {
            self.frame(w.session(), editor, cx);
        }
    }

    pub fn refresh(&mut self, w: &Workspace, editor: &Entity<AudioEditor>, cx: &mut App) {
        self.track = track_of(w);
        self.is_silent = is_silent(w, self.track);
        self.selected = w.selection().regions.clone();
        let content = self.track.and_then(|track| content(w, track));
        let selected = self.selected.clone();
        editor.update(cx, |editor, cx| editor.set_content(content, selected, cx));
    }

    pub fn frame(&self, session: &Session, editor: &Entity<AudioEditor>, cx: &mut App) {
        editor.update(cx, |editor, cx| {
            if editor.set_playhead(session.playhead()) {
                cx.notify();
            }
        });
    }
}

fn content(w: &Workspace, track: TrackId) -> Option<AudioContent> {
    let (project, session) = (w.project(), w.session());
    let is_silent = is_silent(w, Some(track));
    let track = project.track(track)?;
    let region = |mut clip: Clip, take: Option<&Take>, period| {
        clip.gain_db = session.region_gain(&clip);
        let recording = project.recording(clip.source)?.clone();
        let mut name = match clip.name.is_empty() {
            true => track.name.clone(),
            false => clip.name.clone(),
        };
        if let Some(take) = take {
            name = format!("{name}: {}", take.name);
        }
        let colour = clip.colour.or(track.colour);
        Some(AudioRegion {
            period,
            flex: project.flex(clip.source),
            edges: project.flex_edges(&clip)?,
            pitches: if track.flex == Some(FlexMode::Pitch) {
                session.pitches_for(clip.source).map(Arc::new)
            } else {
                None
            },
            analysis: session.analysis(recording.file),
            peaks: w.peaks(recording.file),
            frames: session.frames(recording.file),
            name,
            colors: colors(track.created, colour, clip.muted || is_silent),
            clip,
            recording,
        })
    };
    // Layering is decided by the folder's start, even for later sections.
    let mut clips: Vec<_> = project.clips_on(track.id).collect();
    clips.sort_by_key(|clip| clip.height());
    let mut regions = Vec::new();
    for clip in clips {
        let Some(folder) = project.takes_of(clip) else {
            regions.extend(region(clip.clone(), None, clip.length));
            continue;
        };
        // A comp shows what it is made of. The model says why it cannot be flexed.
        for section in project.sections(clip) {
            let take = section.take.and_then(|id| folder.take(id));
            let mut piece = piece(clip, &section);
            if clip.repeats_until > clip.end() {
                piece.repeats_until = clip.repeats_until;
            }
            regions.extend(region(piece, take, clip.length));
        }
    }
    Some(AudioContent {
        track: track.id,
        name: track.name.clone(),
        mode: track.flex,
        regions,
        bars: project.bars().clone(),
        tempo: project.tempo().clone(),
    })
}

// ---- edits -------------------------------------------------------------------

/// What the editor asks for, if it is an edit.
pub fn edit(
    session: &mut Session,
    track: TrackId,
    selected: &[ClipId],
    event: &AudioEvent,
) -> Result<(), SessionError> {
    match event {
        AudioEvent::Pitch {
            clip,
            notes,
            action,
        } => session.edit(|e| action.apply(e, *clip, notes)),
        AudioEvent::Flex {
            clip,
            points,
            label,
        } => session.edit(|e| e.flex(*clip, points, label)),
        AudioEvent::DeleteMarker { clip, frame } => {
            session.edit(|e| e.delete_flex_markers(*clip, &[*frame]))
        }
        AudioEvent::ToggleFlex => {
            let is_on = |id| {
                session
                    .project()
                    .track(id)
                    .is_some_and(|t| t.flex.is_some())
            };
            let modes = match is_on(track) {
                true => flex_tracks(session, track).map(|id| (id, None)).collect(),
                false => turned_on(session, track, selected)?,
            };
            session.set_flex_modes(&modes)
        }
        AudioEvent::SetMode(mode) => {
            let modes: Vec<_> = flex_tracks(session, track)
                .map(|id| (id, Some(*mode)))
                .collect();
            session.set_flex_modes(&modes)
        }
        AudioEvent::Select { .. }
        | AudioEvent::SelectAll
        | AudioEvent::Quantize(_)
        | AudioEvent::GoTo(_)
        | AudioEvent::Close => return Ok(()),
    }
    .map_err(Into::into)
}

fn analysis(session: &Session, clip: &Clip) -> Option<Arc<Analysis>> {
    let recording = session.project().recording(clip.source)?;
    session.analysis(recording.file)
}

/// Whether Moss will know the hits of this region in a moment.
fn is_listening(session: &Session, clip: &Clip) -> bool {
    let recording = session.project().recording(clip.source);
    let state = recording.map(|recording| session.file_state(recording.file));
    matches!(
        state,
        Some(FileState::Ready | FileState::OnDisk | FileState::Loading(_))
    ) && analysis(session, clip).is_none()
}

/// This track, with the others that are selected together with it.
fn flex_tracks(session: &Session, track: TrackId) -> impl Iterator<Item = TrackId> {
    let tracks = session.audio_tracks(&session.selected_strips(track));
    tracks.into_iter()
}

/// The modes with which Flex comes on. Leaves out the tracks where nobody can tell
/// yet, unless there are no others.
fn turned_on(
    session: &Session,
    track: TrackId,
    selected: &[ClipId],
) -> Result<Vec<(TrackId, Option<FlexMode>)>, SessionError> {
    let mut modes = Vec::new();
    let mut problem = None;
    for id in flex_tracks(session, track) {
        let before = session
            .project()
            .track(id)
            .and_then(|t| t.flex.or(t.flex_before));
        match before.map_or_else(|| suggested(session, id, selected), Ok) {
            Ok(mode) => modes.push((id, Some(mode))),
            Err(error) if problem != Some(DAMAGED_FILE) => problem = Some(error),
            Err(_) => (),
        }
    }
    match problem {
        Some(error) if modes.is_empty() => Err(SessionError::Say(error.0.into())),
        _ => Ok(modes),
    }
}

/// Drums are cut into slices. Everything else is stretched.
fn suggested(session: &Session, track: TrackId, first: &[ClipId]) -> Result<FlexMode, Text> {
    let project = session.project();
    let mut clips: Vec<_> = project.clips_on(track).collect();
    clips.sort_by_key(|clip| (!first.contains(&clip.id), clip.start));
    if let Some(analysis) = clips.iter().find_map(|clip| analysis(session, clip)) {
        return Ok(analysis.mode);
    }
    // The others would hear a guess, too.
    match clips.iter().any(|clip| is_listening(session, clip)) {
        _ if clips.is_empty() => Ok(FlexMode::Polyphonic),
        true => Err(STILL_LISTENING),
        false => Err(no_hits(session, &clips)),
    }
}

fn hits(project: &Project, clip: &Clip, analysis: &Analysis) -> Vec<i64> {
    let hits = analysis.hits_for(project, clip);
    hits.map(|(frame, _)| frame).collect()
}

/// The audio regions among these, with the places where something is struck. Leaves
/// out those whose file is not here.
fn struck(session: &Session, clips: &[ClipId]) -> Result<Vec<(Clip, Arc<Analysis>)>, SessionError> {
    let project = session.project();
    let clips = clips.iter().filter_map(|id| project.clip(*id));
    let audio: Vec<_> = (clips.filter(|clip| clip.kind == TrackKind::Audio)).collect();
    if audio.iter().any(|clip| is_listening(session, clip)) {
        return Err(SessionError::Say(STILL_LISTENING.0.into()));
    }
    let known = audio.iter();
    let known: Vec<_> = known
        .filter_map(|clip| Some(((*clip).clone(), analysis(session, clip)?)))
        .collect();
    match known.is_empty() && !audio.is_empty() {
        true => Err(SessionError::Edit(EditError::Impossible(
            no_hits(session, &audio).0,
        ))),
        false => Ok(known),
    }
}

fn no_hits(session: &Session, clips: &[&Clip]) -> Text {
    let damaged = clips
        .iter()
        .filter_map(|clip| session.project().recording(clip.source))
        .any(|recording| session.file_state(recording.file) == FileState::Damaged);
    if damaged { DAMAGED_FILE } else { NO_HITS }
}

/// What quantizing the audio regions among these will do. It says now if that is
/// not possible yet.
pub fn quantizing(
    session: &Session,
    clips: &[ClipId],
    grid: Ticks,
    options: moss_project_model::QuantizeOptions,
) -> Result<impl Fn(&mut Editor) -> Result<(), EditError> + use<>, SessionError> {
    let struck = struck(session, clips)?;
    Ok(move |e: &mut Editor| {
        at_least_one(&struck, |(clip, analysis)| {
            let hits = hits(e.project(), clip, analysis);
            e.quantize_recording_with(clip.id, &hits, grid, analysis.mode, options)
                .map(drop)
        })
    })
}

/// Cuts the audio regions among these into pieces, and returns all pieces.
pub fn slice(
    session: &mut Session,
    clips: &[ClipId],
    cuts: Cuts,
) -> Result<Vec<ClipId>, SessionError> {
    let struck = match cuts {
        Cuts::Transients => (struck(session, clips)?.into_iter())
            .map(|(clip, analysis)| (clip.id, hits(session.project(), &clip, &analysis)))
            .collect(),
        Cuts::FlexMarkers => flexed(session.project(), clips),
    };
    let mut pieces = Vec::new();
    session.edit(|e| {
        e.group(n!("Slice Regions").0, |e| {
            at_least_one(&struck, |(clip, frames)| {
                pieces.extend(e.slice_clip(*clip, frames)?);
                Ok(())
            })
        })
    })?;
    Ok(pieces)
}

/// Cuts one region in two.
pub fn split_at(session: &mut Session, clip: ClipId, frame: i64) -> Result<(), SessionError> {
    session.edit(|e| e.slice_clip(clip, &[frame]).map(drop))?;
    Ok(())
}

/// Those of these regions that have flex markers inside of them.
pub fn flexed(project: &Project, clips: &[ClipId]) -> Vec<(ClipId, Vec<i64>)> {
    let markers = |id: &ClipId| {
        let markers = markers(project, *id)?;
        (!markers.is_empty()).then_some((*id, markers))
    };
    clips.iter().filter_map(markers).collect()
}

/// Whether a region differs from how it was recorded. A piece that was cut out
/// between two markers has none, and is still squeezed or stretched.
pub fn is_flexed(project: &Project, clip: ClipId) -> bool {
    let edges = project.clip(clip).and_then(|clip| project.flex_edges(clip));
    edges.is_some_and(|(first, last)| {
        first.frame != first.heard_at || last.frame != last.heard_at || has_markers(project, clip)
    })
}

pub fn has_markers(project: &Project, clip: ClipId) -> bool {
    markers(project, clip).is_some_and(|markers| !markers.is_empty())
}

fn markers(project: &Project, clip: ClipId) -> Option<Vec<i64>> {
    let clip = project.clip(clip)?;
    let (first, last) = project.flex_edges(clip)?;
    let map = project.flex(clip.source);
    let all = map.points();
    let start = all.partition_point(|point| point.frame <= first.frame);
    let end = all.partition_point(|point| point.frame < last.frame);
    Some(all[start.min(end)..end].iter().map(|p| p.frame).collect())
}

/// Of several regions, some may have nothing to do. That is only a problem if it
/// is so for all of them.
fn at_least_one<T>(
    all: &[T],
    mut change: impl FnMut(&T) -> Result<(), EditError>,
) -> Result<(), EditError> {
    let mut problem = None;
    let mut is_done = all.is_empty();
    for one in all {
        match change(one) {
            Ok(()) => is_done = true,
            Err(EditError::Impossible(why)) => problem = Some(EditError::Impossible(why)),
            Err(other) => return Err(other),
        }
    }
    match problem {
        Some(problem) if !is_done => Err(problem),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use moss_media_files::Store;
    #[cfg(not(target_os = "macos"))]
    use moss_media_files::{Format, write_wav};
    use moss_project_model::{FileHash, NewRecording};
    #[cfg(not(target_os = "macos"))]
    use moss_project_session::SAMPLE_RATE;

    use super::*;
    use crate::presenters::support::Rig;

    fn recording(rig: &mut Rig, file: FileHash) -> (TrackId, ClipId) {
        let recording = NewRecording {
            file,
            frames: 96_000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        };
        let track = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
        let track = track.unwrap();
        let clip = rig.edit(|e| e.add_recording(track, recording, 0, 0, "Take"));
        (track, clip.unwrap())
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_recording_that_is_here_is_not_called_absent() {
        let mut rig = Rig::new("Anna");
        let path = rig.folder().join("Take.wav");
        write_wav(&path, &[0.25; 96_000], SAMPLE_RATE, 1, Format::Float32).unwrap();
        let store = Store::open(rig.song().join("files")).unwrap();
        let file = FileHash(store.put_file(&path).unwrap().0);
        let (track, clip) = recording(&mut rig, file);
        rig.until("Moss has tried to read it", |s| {
            matches!(s.file_state(file), FileState::Unsupported(_))
        });
        let quantize = quantizing(&rig, &[clip], 960, Default::default());
        let flex = edit(&mut rig, track, &[], &AudioEvent::ToggleFlex);
        for why in [quantize.err().unwrap(), flex.unwrap_err()] {
            assert!(why.to_string().contains("can't be read"), "{why}");
        }
    }

    #[cfg(target_os = "macos")]
    fn damaged_recording() -> (Rig, TrackId, ClipId) {
        let mut rig = Rig::new("Anna");
        let store = Store::open(rig.song().join("files")).unwrap();
        let file = FileHash(store.put_bytes(b"RIFF", "wav").unwrap().0);
        let (track, clip) = recording(&mut rig, file);
        rig.until("the failed read", |s| {
            s.file_state(file) == FileState::Damaged
        });
        (rig, track, clip)
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn flex_says_when_the_recording_is_damaged() {
        let (mut rig, track, clip) = damaged_recording();
        let why = edit(&mut rig, track, &[clip], &AudioEvent::ToggleFlex).unwrap_err();
        assert!(why.to_string().contains("is damaged"), "{why}");

        let missing_file = FileHash([42; 32]);
        let (other, missing) = recording(&mut rig, missing_file);
        rig.until("the missing file", |s| {
            s.file_state(missing_file) == FileState::Missing
        });
        rig.select_tracks(Some(track), &[track, other]);
        let why = edit(&mut rig, track, &[clip, missing], &AudioEvent::ToggleFlex).unwrap_err();
        assert!(why.to_string().contains("is damaged"), "{why}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn quantize_says_when_a_recording_is_damaged() {
        let (mut rig, _, damaged) = damaged_recording();
        let missing_file = FileHash([42; 32]);
        let (_, missing) = recording(&mut rig, missing_file);
        rig.until("the missing file", |s| {
            s.file_state(missing_file) == FileState::Missing
        });
        for clips in [&[damaged][..], &[missing, damaged][..]] {
            let why = crate::presenters::mixing::quantize(&mut rig, clips, 960).unwrap_err();
            assert!(why.to_string().contains("is damaged"), "{why}");
        }
    }

    #[test]
    fn flex_and_quantize_say_why_a_missing_recording_cannot_be_used() {
        let mut rig = Rig::new("Anna");
        let (track, clip) = recording(&mut rig, FileHash([42; 32]));
        let quantize = crate::presenters::mixing::quantize(&mut rig, &[clip], 960);
        let flex = edit(&mut rig, track, &[clip], &AudioEvent::ToggleFlex);
        let expected = moss_media_files::CANNOT_READ.unwrap_or("is not on this Mac yet");
        for why in [quantize.unwrap_err(), flex.unwrap_err()] {
            assert!(why.to_string().contains(expected), "{why}");
        }
    }
}
