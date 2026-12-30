//! Typing a position, a tempo or a time signature, in the LCD or in a dialog.

use gpui::{Context, Entity, Focusable, MouseButton, Subscription, Window, div, prelude::*, px};
use moss_project_model::{ChordId, PointId, Ticks};
use moss_ui_kit::words::Text;

mod key_and_chord;
use key_and_chord::Music;

use crate::musical_time::{
    Position, bpm_text, parse_position, parse_signature, parse_tempo, time_text,
};
use crate::project_window::ProjectWindow;
use crate::project_window::workspace::Command;
use crate::widgets::Floating;
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::{widgets, widgets::theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject {
    /// The playhead, in bars and beats.
    Position,
    /// The playhead, in minutes and seconds.
    Time,
    /// This change of the tempo, or the tempo at the start of the song.
    Tempo {
        point: Option<PointId>,
    },
    /// The time signature that starts here, or will.
    Signature {
        start: Ticks,
    },
    Key {
        start: Ticks,
    },
    Chord {
        id: ChordId,
    },
    /// A proposal after the last chord.
    After {
        id: ChordId,
    },
}

pub struct ControlBarInput {
    pub subject: Subject,
    /// Otherwise it is in the LCD.
    pub in_dialog: bool,
    pub field: Entity<TextField>,
    /// The text that was in the field at first.
    proposed: String,
    music: Music,
    /// Says so while what this is about is no longer in the song. An undo may
    /// bring it back.
    gone: Option<Text>,
    previous: gpui::FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl ProjectWindow {
    pub fn open_entry(
        &mut self,
        subject: Subject,
        in_dialog: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let playhead = self.document.read(cx).playhead();
        let project = self.document.read(cx).project();
        let mut music = Music::None;
        let value = match subject {
            Subject::Position => {
                let division = self.timeline.read(cx).grid.division_length();
                Position::of(playhead as Ticks, project.bars(), division).to_string()
            }
            Subject::Time => time_text(playhead, project.tempo()),
            Subject::Tempo { point } => match project.tempo_point(point) {
                Some(point) => bpm_text(point.bpm),
                None => return,
            },
            Subject::Signature { start } => {
                music = Music::Time {
                    start,
                    existing: project.bars().signature_at(start).is_some(),
                };
                project.bars().at(start).signature.to_string()
            }
            Subject::Key { start } => {
                music = Music::key(start, project);
                project.keys().at(start).to_string()
            }
            Subject::Chord { id } | Subject::After { id } => {
                let Some(span) = project.chords().iter().find(|c| c.id == id).copied() else {
                    return;
                };
                let after = matches!(subject, Subject::After { .. });
                music = Music::chord(span, after, self.timeline.read(cx), project);
                span.chord.symbol()
            }
        };
        let previous = window.focused(cx).unwrap_or_else(|| self.focus.clone());
        let field = cx.new(|cx| TextField::with_value(value.clone(), cx));
        let focus = field.focus_handle(cx);
        focus.focus(window, cx);
        let events = cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
            TextFieldEvent::Changed => this.update_music(cx),
            TextFieldEvent::Confirmed => this.confirm_entry(window, cx),
            TextFieldEvent::Cancelled => this.close_entry(window, cx),
        });
        let blur = cx.on_blur(&focus.clone(), window, move |this, window, cx| {
            // The window is not in front any more.
            if focus.is_focused(window) {
                return this.close_entry(window, cx);
            }
            // Something else has the focus now and keeps it.
            this.entry = None;
            cx.notify();
        });
        self.entry = Some(ControlBarInput {
            subject,
            in_dialog,
            field,
            proposed: value,
            music,
            gone: None,
            previous,
            _subscriptions: [events, blur],
        });
        cx.notify();
    }

    pub fn close_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.entry.take() {
            entry.previous.focus(window, cx);
        }
        cx.notify();
    }

    fn confirm_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.check_entry(cx);
        let Some(entry) = &self.entry else { return };
        if let Some(gone) = entry.gone {
            self.document.update(cx, |w, cx| w.complain(gone.0, cx));
            return self.close_entry(window, cx);
        }
        let field = entry.field.clone();
        let (subject, text) = (entry.subject, field.read(cx).text().to_owned());
        if matches!(subject, Subject::Chord { .. } | Subject::After { .. }) {
            return self.confirm_chord(None, window, cx);
        }
        // Return alone changes nothing, not even what somebody else has changed since.
        // Only the C of a song without a key has to be chosen.
        let keys = self.document.read(cx).project().keys();
        let is_same = text.trim() == entry.proposed
            && match subject {
                Subject::Tempo { .. } | Subject::Signature { .. } => true,
                Subject::Key { start } => keys.chosen_at(start).is_some(),
                _ => false,
            };
        if is_same || self.enter(subject, &text, cx) {
            self.close_entry(window, cx);
        } else {
            field.update(cx, |field, cx| {
                field.is_wrong = true;
                cx.notify();
            });
        }
    }

    /// Returns `false` if `text` makes no sense.
    fn enter(&mut self, subject: Subject, text: &str, cx: &mut Context<Self>) -> bool {
        let project = self.document.read(cx).project();
        let command = match subject {
            Subject::Position | Subject::Time => {
                let division = self.timeline.read(cx).grid.division_length();
                let to = parse_position(text, project.bars(), division, project.tempo());
                if let Some(tick) = to {
                    self.timeline
                        .update(cx, |timeline, cx| timeline.go_to(tick, cx));
                }
                return to.is_some();
            }
            Subject::Key { .. } => return self.confirm_key(text, cx),
            Subject::Chord { .. } | Subject::After { .. } => return false,
            Subject::Tempo { point } => {
                parse_tempo(text).map(|bpm| Command::SetTempo { point, bpm })
            }
            Subject::Signature { start } => parse_signature(text).map(|signature| {
                let signature = Some(signature);
                Command::SetSignature { start, signature }
            }),
        };
        let Some(command) = command else { return false };
        self.perform(command, cx);
        true
    }

    /// The dialog, if one is open, in front of everything else.
    pub fn render_dialog(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let entry = self.entry.as_ref().filter(|entry| entry.in_dialog)?;
        let (title, hint) = match entry.subject {
            Subject::Signature { start } => {
                let bar = self.document.read(cx).project().bars().at(start).index + 1;
                (
                    t!("Time Signature at Bar {bar}", bar),
                    t!("Beats per bar, and the note value of a beat: 7/8"),
                )
            }
            Subject::Key { start } => {
                let bar = self.document.read(cx).project().bars().at(start).index + 1;
                (t!("Key Signature at Bar {bar}", bar), "")
            }
            Subject::Chord { .. } | Subject::After { .. } => {
                let start = entry.music.chord_start()?;
                let bars = self.document.read(cx).project().bars();
                let division = self.timeline.read(cx).grid.division_length();
                let position = Position::of(start, bars, division);
                (
                    t!("Chord at {position}", position),
                    t!("Tab for the next chord, Shift-Tab for the previous one."),
                )
            }
            Subject::Tempo { point } => {
                let project = self.document.read(cx).project();
                let division = self.timeline.read(cx).grid.division_length();
                let title = match project.tempo_point(point) {
                    Some(it) => {
                        let position = Position::of(it.tick, project.bars(), division);
                        t!("Tempo from {position}", position)
                    }
                    None => t!("Tempo").to_owned(),
                };
                (title, t!("Beats per minute, from 20 to 400"))
            }
            _ => (
                t!("Go to Position").to_owned(),
                t!("Bar, beat, division and tick, or minutes:seconds"),
            ),
        };
        let (title, hint) = match entry.gone {
            Some(gone) => (
                gone.look_up().to_owned(),
                t!("OK closes this and changes nothing."),
            ),
            None => (title, hint),
        };
        let dialog =
            div()
                .debug_selector(|| "dialog".to_owned())
                .occlude()
                .w(px(entry.music.width()))
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .floating()
                // Pressing a button must not take the focus from the field, which
                // would close the dialog before the click.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .child(title)
                .child(entry.field.clone())
                .children(self.music_buttons(entry.music, cx))
                .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "tab"
                        && this
                            .entry
                            .as_ref()
                            .is_some_and(|e| e.music.chord_start().is_some())
                    {
                        cx.stop_propagation();
                        window.prevent_default();
                        if !widgets::is_held(event, cx) {
                            this.confirm_chord(Some(!event.keystroke.modifiers.shift), window, cx);
                        }
                    }
                }))
                .children((!hint.is_empty()).then(|| {
                    div()
                        .text_xs()
                        .text_color(theme::text_dim())
                        .child(hint.to_owned())
                }))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(widgets::button("dialog-cancel", t!("Cancel")).on_click(
                            cx.listener(|this, _, window, cx| this.close_entry(window, cx)),
                        ))
                        .child(widgets::toggle("dialog-ok", t!("OK"), true).on_click(
                            cx.listener(|this, _, window, cx| this.confirm_entry(window, cx)),
                        )),
                );
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(theme::shade())
                .flex()
                .justify_center()
                .pt(px(if entry.music.width() > 340.0 {
                    76.0
                } else {
                    140.0
                }))
                .items_start()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_entry(window, cx)),
                )
                .child(dialog),
        )
    }
}
