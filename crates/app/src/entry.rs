//! Typing a position, a tempo or a time signature, in the LCD or in a dialog.

use gpui::{Context, Entity, Focusable, MouseButton, Subscription, Window, div, prelude::*, px};
use moss_model::{ChordId, PointId, Ticks};

mod music;
use music::Music;

use crate::musical_time::{
    Position, bpm_text, parse_position, parse_signature, parse_tempo, time_text,
};
use crate::shell::Shell;
use crate::text_field::{TextField, TextFieldEvent};
use crate::ui::Floating;
use crate::workspace::Command;
use crate::{theme, ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject {
    /// Keep the field and its focus until the musician dismisses it.
    Deleted(&'static str),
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

pub struct Entry {
    pub subject: Subject,
    /// Otherwise it is in the LCD.
    pub in_dialog: bool,
    pub field: Entity<TextField>,
    /// The text that was in the field at first.
    proposed: String,
    music: Music,
    previous: gpui::FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl Shell {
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
            Subject::Deleted(_) => return,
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
        let field = cx.new(|cx| TextField::with_value(value, cx));
        let mut entry = self.begin_entry(subject, field, previous, window, cx);
        entry.music = music;
        entry.in_dialog = in_dialog;
        self.entry = Some(entry);
    }

    fn begin_entry(
        &self,
        subject: Subject,
        field: Entity<TextField>,
        previous: gpui::FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entry {
        let focus = field.focus_handle(cx);
        focus.focus(window, cx);
        let events = cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
            TextFieldEvent::Changed => this.update_music(cx),
            TextFieldEvent::Confirmed => this.confirm_entry(window, cx),
            TextFieldEvent::Cancelled => this.close_entry(window, cx),
        });
        // Something else has the focus now and keeps it.
        let blur = cx.on_blur(&focus, window, |this, _, cx| {
            this.entry = None;
            cx.notify();
        });
        cx.notify();
        Entry {
            subject,
            in_dialog: true,
            proposed: field.read(cx).text().to_owned(),
            field,
            music: Music::None,
            previous,
            _subscriptions: [events, blur],
        }
    }

    /// An inline editor lost its row while it still had the keyboard. Keep
    /// the very same field, including the selection and any composing text.
    pub fn keep_field(
        &mut self,
        field: Entity<TextField>,
        previous: Option<gpui::FocusHandle>,
        message: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.document.read(cx).is_closed() {
            return;
        }
        let previous = previous.unwrap_or_else(|| self.focus.clone());
        self.entry = Some(self.begin_entry(Subject::Deleted(message), field, previous, window, cx));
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
        if matches!(entry.subject, Subject::Deleted(_)) {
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
            Subject::Deleted(_) | Subject::Chord { .. } | Subject::After { .. } => return false,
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
            Subject::Deleted(message) => (message.to_owned(), "OK closes without saving changes."),
            Subject::Signature { start } => {
                let bar = self.document.read(cx).project().bars().at(start).index + 1;
                (
                    format!("Time Signature at Bar {bar}"),
                    "Beats per bar, and the note value of a beat: 7/8",
                )
            }
            Subject::Key { start } => {
                let bar = self.document.read(cx).project().bars().at(start).index + 1;
                (format!("Key Signature at Bar {bar}"), "")
            }
            Subject::Chord { .. } | Subject::After { .. } => {
                let start = entry.music.chord_start()?;
                let bars = self.document.read(cx).project().bars();
                let division = self.timeline.read(cx).grid.division_length();
                (
                    format!("Chord at {}", Position::of(start, bars, division)),
                    "Tab for the next chord, Shift-Tab for the previous one.",
                )
            }
            Subject::Tempo { point } => {
                let project = self.document.read(cx).project();
                let division = self.timeline.read(cx).grid.division_length();
                let title = match project.tempo_point(point) {
                    Some(it) => {
                        let position = Position::of(it.tick, project.bars(), division);
                        format!("Tempo from {position}")
                    }
                    None => "Tempo".to_owned(),
                };
                (title, "Beats per minute, from 20 to 400")
            }
            _ => (
                "Go to Position".to_owned(),
                "Bar, beat, division and tick, or minutes:seconds",
            ),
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
                        if !event.is_held {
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
                        .child(ui::button("dialog-cancel", "Cancel").on_click(
                            cx.listener(|this, _, window, cx| this.close_entry(window, cx)),
                        ))
                        .child(ui::toggle("dialog-ok", "OK", true).on_click(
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
