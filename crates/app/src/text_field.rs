//! A one-line text field: typing at the end, deleting, nothing more.

use gpui::{
    Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton, Render, SharedString,
    Window, div, prelude::*, px,
};

use crate::commands::{DeleteSelection, Redo, Undo};
use crate::theme;

pub struct TextField {
    focus: FocusHandle,
    placeholder: SharedString,
    text: String,
    /// The next key replaces the whole text.
    all_selected: bool,
    /// The text was refused.
    pub is_wrong: bool,
}

pub enum TextFieldEvent {
    Changed,
    /// Return was pressed.
    Confirmed,
    /// Escape was pressed.
    Cancelled,
}

impl EventEmitter<TextFieldEvent> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextField {
    pub fn new(placeholder: &'static str, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            placeholder: placeholder.into(),
            text: String::new(),
            all_selected: false,
            is_wrong: false,
        }
    }

    /// A field with a value that typing replaces.
    pub fn with_value(value: String, cx: &mut Context<Self>) -> Self {
        Self {
            text: value,
            all_selected: true,
            ..Self::new("", cx)
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_value(&mut self, text: String, selected: bool, cx: &mut Context<Self>) {
        self.text = text;
        self.all_selected = selected;
        self.is_wrong = false;
        cx.emit(TextFieldEvent::Changed);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.platform {
            return;
        }
        // Every other key stays here, or it would be a key command.
        cx.stop_propagation();
        match keystroke.key.as_str() {
            "enter" => return cx.emit(TextFieldEvent::Confirmed),
            "escape" => return cx.emit(TextFieldEvent::Cancelled),
            "backspace" if self.all_selected => self.text.clear(),
            "backspace" => drop(self.text.pop()),
            _ => match &keystroke.key_char {
                Some(typed) if !typed.chars().any(char::is_control) => {
                    if self.all_selected {
                        self.text.clear();
                    }
                    self.text.push_str(typed);
                }
                _ => return,
            },
        }
        self.all_selected = false;
        self.is_wrong = false;
        cx.emit(TextFieldEvent::Changed);
        cx.notify();
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let border = match (self.is_wrong, focused) {
            (true, _) => theme::playhead(),
            (_, true) => theme::accent(),
            _ => theme::border(),
        };
        let content = if self.text.is_empty() && !focused {
            div()
                .text_color(theme::text_dim())
                .child(self.placeholder.clone())
        } else {
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .when(self.all_selected && focused, |text| {
                            text.bg(theme::accent())
                        })
                        .child(self.text.clone()),
                )
                .when(focused, |line| {
                    line.child(div().w(px(1.0)).h(px(14.0)).bg(theme::text()))
                })
        };
        div()
            .id("text-field")
            .debug_selector(|| "text-field".to_owned())
            // The window's key commands do nothing in here.
            .key_context("TextField")
            .track_focus(&self.focus)
            .w_full()
            .h(px(26.0))
            .px_2()
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .rounded_md()
            .bg(theme::window())
            .border_1()
            .border_color(border)
            // The menu bar has these too, and its keys reach the project.
            .on_action(|_: &Undo, _, _| {})
            .on_action(|_: &Redo, _, _| {})
            .on_action(|_: &DeleteSelection, _, _| {})
            .on_key_down(cx.listener(|this, event, _, cx| this.key_down(event, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.all_selected = false;
                    cx.notify();
                }),
            )
            .child(content)
    }
}
