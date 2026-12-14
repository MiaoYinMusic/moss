//! What the window does with the audio regions that are selected, and with what the
//! audio editor asks for.

use gpui::{App, Context, Focusable, Window};
use moss_model::{ClipId, TrackId};
use moss_session::{Session, SessionError};

use crate::audio_editor::AudioEvent;
use crate::bridge::audio::{self, Cuts};
use crate::bridge::mixing;
use crate::layout::Lower;
use crate::shell::Shell;
use crate::workspace::Selection;

impl Shell {
    /// Whether the editor below the tracks is the one for audio.
    pub fn edits_audio(&self, cx: &App) -> bool {
        audio::track_of(self.document.read(cx)).is_some()
    }

    pub fn audio_event(&mut self, event: &AudioEvent, window: &mut Window, cx: &mut Context<Self>) {
        match *event {
            AudioEvent::Close => {
                self.layout.lower = None;
                self.focus_tracks(window, cx);
            }
            AudioEvent::GoTo(tick) => self.document.update(cx, |w, cx| {
                w.with_session(cx, |session| session.seek(tick));
            }),
            AudioEvent::Select { clip, extend } => self.document.update(cx, |w, cx| {
                let mut regions = w.selection().regions.clone();
                let is_selected = w.is_selected(clip);
                match extend {
                    true if is_selected => regions.retain(|id| *id != clip),
                    true => regions.push(clip),
                    false => regions = vec![clip],
                }
                let track = w.project().clip(clip).map(|clip| clip.track);
                w.select(track, regions, cx);
            }),
            AudioEvent::SelectAll => self.document.update(cx, |w, cx| {
                if let Some(track) = audio::track_of(w) {
                    let all = w.project().clips_on(track).map(|clip| clip.id).collect();
                    w.select(Some(track), all, cx);
                }
            }),
            AudioEvent::Quantize(grid) => self.document.update(cx, |w, cx| {
                let regions = w.selection().regions.clone();
                w.bridge(cx, |session, _| mixing::quantize(session, &regions, grid));
            }),
            _ => self.edit_audio(cx, |session, track, selected| {
                audio::edit(session, track, selected, event)
            }),
        }
        self.show_audio(cx);
    }

    /// For the audio track that is meant, with the selected regions.
    fn edit_audio(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Session, TrackId, &[ClipId]) -> Result<(), SessionError>,
    ) {
        self.document.update(cx, |w, cx| {
            let Some(track) = audio::track_of(w) else {
                return;
            };
            let selected = w.selection().regions.clone();
            w.change(cx, |session| edit(session, track, &selected));
        });
    }

    /// At once, so that no frame shows how it was before.
    pub fn show_audio(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            self.sounds.refresh(w, &self.audio, cx);
            self.sounds.frame(w.session(), &self.audio, cx);
        });
    }

    pub fn toggle_flex(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            if let Some(track) = audio::flex_track(w) {
                let selected = w.selection().regions.clone();
                w.change(cx, |session| {
                    audio::edit(session, track, &selected, &AudioEvent::ToggleFlex)
                });
            }
        });
        self.show_audio(cx);
    }

    pub fn reset_flex(&mut self, cx: &mut Context<Self>) {
        self.edit_audio(cx, |session, _, selected| {
            let is_flexed = |id: &ClipId| audio::is_flexed(session.project(), *id);
            let regions: Vec<_> = selected.iter().copied().filter(is_flexed).collect();
            Ok(session.edit(|e| e.reset_flex(&regions))?)
        });
        self.show_audio(cx);
    }

    /// All pieces are selected then, as after a split.
    pub fn slice(&mut self, cuts: Cuts, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            let Selection { track, regions } = w.selection().clone();
            let pieces = w.change(cx, |session| audio::slice(session, &regions, cuts));
            if let Some(pieces) = pieces {
                let others = regions.into_iter().filter(|id| !pieces.contains(id));
                w.select(track, others.chain(pieces.clone()).collect(), cx);
            }
        });
        self.show_audio(cx);
    }

    pub fn split_audio_at(&mut self, clip: ClipId, frame: i64, cx: &mut Context<Self>) {
        self.edit_audio(cx, |session, _, _| audio::split_at(session, clip, frame));
        self.show_audio(cx);
    }

    /// The keys go to the other editor when the selection asks for it.
    pub fn keep_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.layout.lower != Some(Lower::Editor) {
            return;
        }
        let editors = [self.roll.focus_handle(cx), self.audio.focus_handle(cx)];
        let [hidden, shown] = match self.edits_audio(cx) {
            true => editors,
            false => {
                let [roll, audio] = editors;
                [audio, roll]
            }
        };
        if hidden.is_focused(window) {
            shown.focus(window, cx);
        }
    }
}
