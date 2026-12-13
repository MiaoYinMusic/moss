//! The play surface lives inside the project window. Call key on both edges
//! before handling plain key commands when the project itself has focus.

use crate::{theme, ui};
use gpui::{
    Context, EventEmitter, FocusHandle, KeyDownEvent, KeyEvent, KeyUpEvent, MouseButton, Window,
    div, prelude::*, px, relative,
};
use std::any::Any;

// Chromatic order, including the five black keys in each full octave.
const NOTES: &str = "awsedftgyhujkolp;'";
const WHITE: &str = "asdfghjkl;'";
const BLACK: [(char, usize); 7] = [
    ('w', 1),
    ('e', 2),
    ('t', 4),
    ('y', 5),
    ('u', 6),
    ('o', 8),
    ('p', 9),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TypingEvent {
    NoteOn { key: u8, velocity: u8 },
    NoteOff { key: u8 },
    Sustain(bool),
    Bend(f32),
}

struct Press {
    button: char,
    mouse: bool,
    // Changing octaves while holding a chord must not retune its releases.
    note: Option<u8>,
}

pub struct MusicalTyping {
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    visible: bool,
    base: u8,
    velocity: u8,
    held: Vec<Press>,
}

impl EventEmitter<TypingEvent> for MusicalTyping {}

impl MusicalTyping {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        cx.on_blur(&focus, window, |this, _, cx| this.release_all(cx))
            .detach();
        cx.on_focus_lost(window, |this, _, cx| this.release_all(cx))
            .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.release_all(cx);
            }
        })
        .detach();
        let mut panel = Self {
            focus,
            previous: None,
            visible: false,
            base: 60,
            velocity: 100,
            held: Vec::new(),
        };
        panel.set_visible(true, window, cx);
        panel
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Use this before taking the panel out of the window.
    pub fn set_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        if visible == self.visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.previous = window.focused(cx);
            self.focus.focus(window, cx);
        } else {
            self.release_all(cx);
            if self.focus.is_focused(window) {
                if let Some(focus) = self.previous.take() {
                    focus.focus(window, cx);
                } else {
                    window.blur(cx);
                }
            }
        }
        cx.notify();
    }

    /// True consumes the event, including repeats. On macOS keyUp carries the
    /// modifiers at release, and Shift may be folded into the punctuation.
    /// Use key instead of key_char so an IME's text never drives the notes.
    pub fn key(&mut self, event: &impl KeyEvent, cx: &mut Context<Self>) -> bool {
        if !self.visible {
            return false;
        }
        let event = event as &dyn Any;
        if let Some(down) = event.downcast_ref::<KeyDownEvent>() {
            if down.keystroke.modifiers != Default::default() {
                return false;
            }
            let Some(button) = button(&down.keystroke.key) else {
                return false;
            };
            if !down.is_held && !self.held.iter().any(|p| !p.mouse && p.button == button) {
                self.press(button, false, cx);
            }
        } else if let Some(up) = event.downcast_ref::<KeyUpEvent>() {
            let Some(button) = button(&up.keystroke.key) else {
                return false;
            };
            let Some(index) = self
                .held
                .iter()
                .position(|p| !p.mouse && p.button == button)
            else {
                return false;
            };
            self.release(index, cx);
        } else {
            return false;
        }
        cx.stop_propagation();
        true
    }

    fn bend(&self) -> f32 {
        // With both held, the more recent direction wins.
        self.held
            .iter()
            .rev()
            .find_map(|p| match p.button {
                '1' => Some(-1.),
                '2' => Some(1.),
                _ => None,
            })
            .unwrap_or(0.)
    }

    fn active(&self, button: char) -> bool {
        self.held.iter().any(|p| p.button == button)
    }

    fn press(&mut self, button: char, mouse: bool, cx: &mut Context<Self>) {
        let before = self.bend();
        let note = NOTES.find(button).map(|offset| self.base + offset as u8);
        match button {
            'z' => self.base = self.base.saturating_sub(12),
            'x' => self.base = (self.base + 12).min(108),
            'c' => self.velocity = self.velocity.saturating_sub(5).max(1),
            'v' => self.velocity = (self.velocity + 5).min(127),
            '\t' if !self.active(button) => cx.emit(TypingEvent::Sustain(true)),
            _ => {}
        }
        // Mouse and keyboard can be holding the very same pitch.
        if let Some(key) = note
            && !self.held.iter().any(|p| p.note == note)
        {
            cx.emit(TypingEvent::NoteOn {
                key,
                velocity: self.velocity,
            });
        }
        self.held.push(Press {
            button,
            mouse,
            note,
        });
        if self.bend() != before {
            cx.emit(TypingEvent::Bend(self.bend()));
        }
        cx.notify();
    }

    fn release(&mut self, index: usize, cx: &mut Context<Self>) {
        let before = self.bend();
        let press = self.held.remove(index);
        if let Some(key) = press.note
            && !self.held.iter().any(|p| p.note == press.note)
        {
            cx.emit(TypingEvent::NoteOff { key });
        }
        if press.button == '\t' && !self.active('\t') {
            cx.emit(TypingEvent::Sustain(false));
        }
        if self.bend() != before {
            cx.emit(TypingEvent::Bend(self.bend()));
        }
        cx.notify();
    }

    pub fn release_all(&mut self, cx: &mut Context<Self>) {
        // Release oldest first, so opposing bends return straight to centre.
        while !self.held.is_empty() {
            self.release(0, cx);
        }
    }

    fn release_mouse(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.held.iter().position(|p| p.mouse) {
            self.release(index, cx);
        }
    }

    fn control(&self, key: char, label: String, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let id = format!("typing-{key}");
        let button = if NOTES.contains(key) {
            ui::frame(id, label).cursor_pointer().bg(theme::accent())
        } else {
            ui::toggle(id, label, self.active(key))
        };
        button.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                window.prevent_default();
                this.focus.focus(window, cx);
                this.release_mouse(cx);
                this.press(key, true, cx);
                cx.stop_propagation();
            }),
        )
    }

    fn piano_key(&self, key: char, black: bool, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (bg, fg) = if black {
            (theme::lcd(), theme::text())
        } else {
            (theme::text(), theme::lcd())
        };
        self.control(key, key.to_ascii_uppercase().to_string(), cx)
            .occlude()
            .px_0()
            .pb_2()
            .items_end()
            .rounded_sm()
            .border_1()
            .border_color(theme::lcd())
            .when(!self.active(key), |button| {
                button.bg(bg).text_color(fg).hover(move |style| {
                    style.bg(if black {
                        theme::control_hover()
                    } else {
                        theme::track(0).wave
                    })
                })
            })
    }

    fn controls(&self, cx: &Context<Self>) -> gpui::Div {
        let pair = |left: char, right: char, label: String| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(self.control(left, format!("{} −", left.to_ascii_uppercase()), cx))
                .child(label)
                .child(self.control(right, format!("{} +", right.to_ascii_uppercase()), cx))
        };
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .justify_between()
            .text_xs()
            .child(pair(
                'z',
                'x',
                format!("Octave C{}", self.base as i16 / 12 - 2),
            ))
            .child(pair('c', 'v', format!("Velocity {}", self.velocity)))
            .child(pair('1', '2', "Bend".into()))
            .child(self.control('\t', "Tab  Sustain".into(), cx))
    }
}

fn button(key: &str) -> Option<char> {
    match key {
        "tab" => Some('\t'),
        ";" | "；" | ":" | "：" => Some(';'),
        "'" | "‘" | "’" | "\"" | "“" | "”" | "＇" => Some('\''),
        "!" | "！" => Some('1'),
        "@" | "＠" => Some('2'),
        _ => {
            let c = key.chars().next()?;
            (key.len() == 1 && (NOTES.contains(c) || "zxcv12".contains(c))).then_some(c)
        }
    }
}

impl Render for MusicalTyping {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible {
            return div().hidden();
        }
        let width = 1. / WHITE.len() as f32;
        let view = cx.weak_entity();
        let keys = div()
            .relative()
            .flex()
            .h(px(112.))
            .bg(theme::lcd())
            .children(
                WHITE
                    .chars()
                    .map(|key| self.piano_key(key, false, cx).w(relative(width)).h_full()),
            )
            .children(BLACK.map(|(key, boundary)| {
                self.piano_key(key, true, cx)
                    .absolute()
                    .left(relative(width * (boundary as f32 - 0.32)))
                    .w(relative(width * 0.64))
                    .h(px(68.))
            }));
        let panel = div()
            .occlude()
            .track_focus(&self.focus)
            .w(px(620.))
            .max_w_full()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.key(event, cx);
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                this.key(event, cx);
            }))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_lg()
            .shadow_lg()
            .border_1()
            .border_color(theme::border())
            .bg(theme::panel())
            .text_color(theme::text())
            .text_sm()
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(22.))
                    .child("Musical Typing")
                    .child(
                        ui::button("close-typing", "×")
                            .absolute()
                            .left_0()
                            .size(px(20.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_visible(false, window, cx)
                            })),
                    ),
            )
            .child(self.controls(cx))
            .child(keys)
            .when(self.held.iter().any(|p| p.mouse), |panel| {
                panel.child(ui::pointer_tracker(move |position, _, cx| {
                    if position.is_none() {
                        let _ = view.update(cx, |this, cx| this.release_mouse(cx));
                    }
                }))
            });
        div()
            .absolute()
            .bottom_4()
            .left_2()
            .right_2()
            .flex()
            .justify_center()
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TypingEvent::*;
    use gpui::{Keystroke, TestAppContext, VisualTestContext, point, size};

    fn down(cx: &mut VisualTestContext, key: &str, held: bool) {
        cx.simulate_event(KeyDownEvent {
            keystroke: Keystroke {
                key: key.into(),
                key_char: None,
                modifiers: Default::default(),
            },
            is_held: held,
            prefer_character_input: false,
        });
    }

    fn up(cx: &mut VisualTestContext, key: &str) {
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke {
                key: key.into(),
                key_char: None,
                modifiers: gpui::Modifiers::shift(),
            },
        });
    }

    #[gpui::test]
    fn project_shortcuts_reach_the_owner_but_notes_do_not(cx: &mut TestAppContext) {
        use crate::commands::{self, GoToBeginning, ToggleMusicalTyping, ToggleUndoHistory};
        struct Project {
            focus: FocusHandle,
            panel: gpui::Entity<MusicalTyping>,
            commands: Vec<String>,
        }
        impl Render for Project {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .key_context("Daw")
                    .track_focus(&self.focus)
                    .on_action(cx.listener(|this, _: &ToggleMusicalTyping, window, cx| {
                        this.panel.update(cx, |panel, cx| {
                            panel.set_visible(!panel.is_visible(), window, cx);
                        });
                    }))
                    .on_action(cx.listener(|this, _: &ToggleUndoHistory, _, _| {
                        this.commands.push("history".into());
                    }))
                    .on_action(cx.listener(|this, _: &GoToBeginning, _, _| {
                        this.commands.push("beginning".into());
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if !this.panel.update(cx, |panel, cx| panel.key(event, cx)) {
                            this.commands.push(event.keystroke.key.clone());
                        }
                    }))
                    .child(self.panel.clone())
            }
        }
        cx.update(commands::bind_keys);
        let (owner, cx) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            let panel = cx.new(|cx| MusicalTyping::new(window, cx));
            Project {
                focus,
                panel,
                commands: vec![],
            }
        });
        let panel = cx.read(|cx| owner.read(cx).panel.clone());
        let mut events = cx.events(&panel);
        cx.simulate_keystrokes("space enter r cmd-r ctrl-alt-cmd-z k cmd-k");
        assert!(!cx.read(|cx| panel.read(cx).is_visible()));
        assert_eq!(
            events.try_recv().unwrap(),
            NoteOn {
                key: 72,
                velocity: 100
            }
        );
        assert_eq!(events.try_recv().unwrap(), NoteOff { key: 72 });
        cx.simulate_keystrokes("k cmd-k");
        assert!(cx.read(|cx| panel.read(cx).is_visible()));
        assert_eq!(
            cx.read(|cx| owner.read(cx).commands.clone()),
            ["space", "beginning", "r", "r", "history", "k"]
        );
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn chords_keep_original_pitches_and_ignore_repeats(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&panel);
        down(cx, "a", false);
        down(cx, "a", true);
        down(cx, "；", false);
        down(cx, "x", false);
        down(cx, "x", true);
        down(cx, "c", false);
        down(cx, "’", false);
        up(cx, "a");
        up(cx, ":");
        up(cx, "'");
        for expected in [
            NoteOn {
                key: 60,
                velocity: 100,
            },
            NoteOn {
                key: 76,
                velocity: 100,
            },
            NoteOn {
                key: 89,
                velocity: 95,
            },
            NoteOff { key: 60 },
            NoteOff { key: 76 },
            NoteOff { key: 89 },
        ] {
            assert_eq!(events.try_recv().ok(), Some(expected));
        }
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn holds_both_directions_and_blur_releases_everything(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&panel);
        for key in ["tab", "1", "2", "w"] {
            down(cx, key, false);
        }
        up(cx, "@");
        cx.update(|window, cx| window.blur(cx));
        cx.run_until_parked();
        for expected in [
            Sustain(true),
            Bend(-1.),
            Bend(1.),
            NoteOn {
                key: 61,
                velocity: 100,
            },
            Bend(-1.),
            Sustain(false),
            Bend(0.),
            NoteOff { key: 61 },
        ] {
            assert_eq!(events.try_recv().ok(), Some(expected));
        }
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn leaving_the_window_resets_the_pedal_bend_and_chord_once(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&panel);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert!(cx.update(|window, _| window.is_window_active()));
        for key in ["tab", "2", "a", "s"] {
            down(cx, key, false);
        }
        cx.deactivate_window();
        for expected in [
            Sustain(true),
            Bend(1.),
            NoteOn {
                key: 60,
                velocity: 100,
            },
            NoteOn {
                key: 62,
                velocity: 100,
            },
            Sustain(false),
            Bend(0.),
            NoteOff { key: 60 },
            NoteOff { key: 62 },
        ] {
            assert_eq!(events.try_recv().ok(), Some(expected));
        }
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn mouse_release_outside_and_close_do_not_leave_notes_on(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&panel);
        cx.simulate_resize(size(px(660.), px(310.)));
        let w = cx.debug_bounds("typing-w").unwrap().center();
        cx.simulate_mouse_down(w, MouseButton::Left, Default::default());
        assert_eq!(
            events.try_recv().unwrap(),
            NoteOn {
                key: 61,
                velocity: 100
            }
        );
        down(cx, "w", false);
        cx.simulate_mouse_up(
            point(px(-1.), px(-1.)),
            MouseButton::Left,
            Default::default(),
        );
        assert!(events.try_recv().is_err());
        up(cx, "w");
        assert_eq!(events.try_recv().unwrap(), NoteOff { key: 61 });
        down(cx, "k", false);
        let close = cx.debug_bounds("close-typing").unwrap().center();
        cx.simulate_click(close, Default::default());
        assert_eq!(
            events.try_recv().unwrap(),
            NoteOn {
                key: 72,
                velocity: 100
            }
        );
        assert_eq!(events.try_recv().unwrap(), NoteOff { key: 72 });
        assert!(!cx.read(|cx| panel.read(cx).is_visible()));
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn passes_commands_and_plays_all_eighteen_semitones(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&panel);
        for key in [
            "space", "enter", "r", "cmd-r", "cmd-k", "cmd-z", "shift-k", "b",
        ] {
            let event = KeyDownEvent {
                keystroke: Keystroke::parse(key).unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            assert!(!panel.update(cx, |panel, cx| panel.key(&event, cx)));
        }
        for (letter, key) in "awsedftgyhujkolp;'".chars().zip(60..78) {
            down(cx, &letter.to_string(), false);
            up(cx, &letter.to_string());
            assert_eq!(events.try_recv().unwrap(), NoteOn { key, velocity: 100 });
            assert_eq!(events.try_recv().unwrap(), NoteOff { key });
        }
        assert!(events.try_recv().is_err());
    }
}
