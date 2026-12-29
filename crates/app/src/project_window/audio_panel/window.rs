//! The panel asks the window to change the song or play a file.

use super::*;
use crate::project_window::{ProjectWindow, Side};
use crate::timeline::files::{MovingFile, Placement};
use moss_project_model::{FilePlace, Ticks};
use moss_project_session::FileState;

pub(super) fn available(w: &Workspace, file: FileHash) -> Result<u64, Text> {
    let session = w.session();
    if session.transport().recording {
        return Err(n!("Stop recording first"));
    }
    match w.file_state(file) {
        FileState::Damaged => Err(n!("The file is damaged")),
        FileState::Missing if !w.is_with_others(file) => Err(n!("The file is missing")),
        FileState::Missing | FileState::Downloading(_) => Err(n!("Wait for the file to arrive")),
        _ => session
            .file_frames(file)
            .ok_or(n!("Wait for the file to load")),
    }
}

fn at_playhead(session: &Session, file: FileHash, frames: u64) -> FilePlace {
    let start = session.playhead().max(0.) as Ticks;
    session
        .editor()
        .free_place(file, frames, session.selected_track(), start)
}

pub(super) fn destination(w: &Workspace, file: FileHash) -> String {
    let session = w.session();
    let frames = match available(w, file) {
        Ok(frames) => frames,
        Err(problem) => return problem.look_up().into(),
    };
    let place = at_playhead(session, file, frames);
    let project = session.project();
    let bar = project.bars().at(place.start).index + 1;
    if let Some(track) = place.track.and_then(|id| project.track(id)) {
        t!("Bar {bar}, on {track}", bar, track = track.name)
    } else if let Some(track) = place.below.and_then(|id| project.track(id)) {
        t!(
            "Bar {bar}, on a new track below {track}",
            bar,
            track = track.name
        )
    } else {
        t!("Bar {bar}, on a new track", bar)
    }
}

impl ProjectWindow {
    /// The panel takes the focus, and gives it back if it still has it.
    pub(in crate::project_window) fn focus_audio(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = self.audio_panel.read(cx);
        if self.layout.side == Some(Side::Audio) {
            panel.focus.clone().focus(window, cx);
        } else if panel.has_focus(window, cx) {
            let back = panel.back.as_ref().unwrap_or(&self.focus);
            back.clone().focus(window, cx);
        }
    }

    pub(crate) fn search_audio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The presets of a Wave Synth have a search of their own.
        let panels = self.effects.panels.clone();
        if panels.update(cx, |panels, cx| panels.search(window, cx)) {
            return;
        }
        if self.layout.side != Some(Side::Audio) {
            self.toggle_side(Side::Audio, window, cx);
        }
        self.audio_panel
            .update(cx, |panel, cx| panel.search(window, cx));
    }

    pub(crate) fn play_audio(&mut self, cx: &mut Context<Self>) {
        // A search can hide the file that plays.
        let heard = self.document.read(cx).session().listening();
        let file = self.audio_panel.read(cx).selected;
        if let Some(file) = file.or(heard.map(|p| p.file)) {
            self.audio_request(&Request::Play(file, None), cx);
        }
    }

    pub(in crate::project_window) fn audio_request(
        &mut self,
        request: &Request,
        cx: &mut Context<Self>,
    ) {
        if self.layout.side != Some(Side::Audio) {
            return;
        }
        match *request {
            Request::Import => self.choose_audio(cx),
            Request::Fetch(file) => self.document.update(cx, |w, _| {
                w.session_mut().fetch_file(file);
            }),
            Request::Play(file, from) => self.document.update(cx, |w, cx| {
                if from.is_none() && w.session().listening().is_some_and(|p| p.file == file) {
                    w.session_mut().stop_file();
                } else {
                    w.change(cx, |s| s.play_file(file, from.unwrap_or(0)));
                }
            }),
            Request::Add(file) => self.add_file(file, None, cx),
            Request::Reveal(track, clip) => {
                self.reveal_file(track, clip, cx);
                self.timeline.update(cx, |t, cx| t.leave_playhead(cx));
            }
        }
    }

    fn reveal_file(&self, track: TrackId, clip: Option<ClipId>, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            while w.session().visible_parent(track, false) != track {
                let parent = w.session().visible_parent(track, false);
                w.toggle_stack(parent, false, false, cx);
            }
        });
        self.timeline.update(cx, |t, cx| {
            t.select(Some(track), clip.into_iter().collect(), cx);
            t.layout_lanes(cx);
            t.reveal(track, cx);
            if let Some(region) = clip.and_then(|id| self.document.read(cx).project().clip(id)) {
                let extent = t.extent(cx);
                t.viewport.follow(region.start as f64, extent);
            }
            cx.notify();
        });
    }

    fn add_file(&self, file: FileHash, drop: Option<Placement>, cx: &mut Context<Self>) {
        let added = self.document.update(cx, |w, cx| {
            let frames = match available(w, file) {
                Ok(frames) => frames,
                Err(problem) => {
                    w.complain(problem.0, cx);
                    return None;
                }
            };
            let place = match drop {
                // Also over what is there.
                Some(Placement { track, audio, .. }) => FilePlace {
                    track,
                    ..w.session().editor().free_place(file, frames, None, audio)
                },
                None => at_playhead(w.session(), file, frames),
            };
            let id = w.edit(cx, |e| e.add_audio_file(file, frames, place))?;
            Some((w.project().clip(id)?.track, id))
        });
        if let Some((track, id)) = added {
            self.reveal_file(track, Some(id), cx);
        }
    }

    pub(in crate::project_window) fn drop_audio(
        &mut self,
        file: &MovingFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = window.mouse_position();
        let (target, place) = self.timeline.update(cx, |t, cx| {
            t.clear_files(cx);
            let place = t
                .accepts_file(position, cx)
                .then(|| t.placement(position, window.modifiers(), cx));
            (t.sample_target(position, cx), place)
        });
        if let Some(target) = target {
            self.document
                .update(cx, |w, cx| match available(w, file.file) {
                    Ok(frames) => {
                        w.change(cx, |s| s.add_zone_from_project(target, file.file, frames));
                    }
                    Err(problem) => w.complain(problem.0, cx),
                });
        } else if place.is_some() {
            self.add_file(file.file, place, cx);
        }
    }
}
