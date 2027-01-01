//! One line of text. Offsets inside the field are UTF-8 grapheme boundaries.
//! Only the input method sees UTF-16.

mod dead_keys;

use std::{ops::Range, time::Duration};

use gpui::{
    App, Bounds, BoxShadow, ClipboardItem, ContentMask, Context, CursorStyle, ElementInputHandler,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Global, KeyBinding, KeyDownEvent,
    Modifiers, MouseButton, MouseDownEvent, Pixels, Point, Render, ShapedLine, SharedString, Task,
    TextAlign, TextStyle, UTF16Selection, Window, actions, canvas, div, fill, point, prelude::*,
    px,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::{interface_size, theme};

actions!(
    daw,
    [Copy, Cut, Paste, SelectAll, DeleteSelection, Undo, Redo]
);
actions!(
    text_field,
    [
        ConsumeKey,
        /// Ends a composition by committing the marked text as it is.
        EndComposition
    ]
);

struct FieldCommands;
impl Global for FieldCommands {}

fn install_commands(cx: &mut App) {
    if cx.has_global::<FieldCommands>() {
        return;
    }
    cx.set_global(FieldCommands);
    // Dialogs also use TextField to suppress project commands. Bind only in the
    // actual editor. Bindings run before even a dialog's capture_key_down.
    let field = Some("EditingText");
    let composing = Some("Composing");
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-x", Cut, field),
        KeyBinding::new("cmd-c", Copy, field),
        KeyBinding::new("cmd-v", Paste, field),
        KeyBinding::new("cmd-a", SelectAll, field),
        KeyBinding::new("cmd-z", Undo, field),
        KeyBinding::new("cmd-shift-z", Redo, field),
    ]);
    // A test in the app checks that these keys match the command table.
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("ctrl-x", Cut, field),
        KeyBinding::new("ctrl-c", Copy, field),
        KeyBinding::new("ctrl-v", Paste, field),
        KeyBinding::new("ctrl-a", SelectAll, field),
        KeyBinding::new("ctrl-z", Undo, field),
        KeyBinding::new("ctrl-shift-z", Redo, field),
        KeyBinding::new("ctrl-y", Redo, field),
    ]);
    cx.bind_keys([
        KeyBinding::new("escape", ConsumeKey, composing),
        KeyBinding::new("enter", ConsumeKey, composing),
        // Only Windows leaves the accents to the field. Their tests run everywhere.
        #[cfg(any(test, windows))]
        KeyBinding::new("enter", EndComposition, Some("DeadKey")),
        #[cfg(any(test, windows))]
        KeyBinding::new("escape", EndComposition, Some("DeadKey")),
        KeyBinding::new("up", ConsumeKey, composing),
        KeyBinding::new("down", ConsumeKey, composing),
    ]);
}

#[derive(Clone, Default)]
struct Value {
    text: String,
    anchor: usize,
    caret: usize,
}

impl Value {
    fn new(text: String, selected: bool) -> Self {
        let text = one_line(&text);
        let caret = text.len();
        Self {
            text,
            anchor: if selected { 0 } else { caret },
            caret,
        }
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn utf16(&self, range: Range<usize>) -> Range<usize> {
        let start = self.text[..range.start].encode_utf16().count();
        start..start + self.text[range].encode_utf16().count()
    }

    fn step(&self, forward: bool, modifiers: Modifiers) -> usize {
        if goes_to_the_end(modifiers) {
            return if forward { self.text.len() } else { 0 };
        }
        if goes_by_words(modifiers) {
            let mut words = self.text.unicode_word_indices();
            return if forward {
                words
                    .find_map(|(i, word)| (i + word.len() > self.caret).then_some(i + word.len()))
                    .unwrap_or(self.text.len())
            } else {
                words.rfind(|(i, _)| *i < self.caret).map_or(0, |(i, _)| i)
            };
        }
        if forward {
            self.text[self.caret..]
                .graphemes(true)
                .next()
                .map_or(self.caret, |g| self.caret + g.len())
        } else {
            self.text[..self.caret]
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i)
        }
    }
}

/// With an arrow or a deleting key. A PC has only Home and End for it: Super belongs to the
/// desktop there.
fn goes_to_the_end(m: Modifiers) -> bool {
    m.platform && cfg!(target_os = "macos")
}

/// With an arrow or a deleting key. A PC has Ctrl for it, too.
fn goes_by_words(m: Modifiers) -> bool {
    m.alt || (m.control && !cfg!(target_os = "macos"))
}

fn typed_text(event: &KeyDownEvent, windows: bool) -> Option<&str> {
    let stroke = &event.keystroke;
    let m = stroke.modifiers;
    let types = if windows {
        m.control == m.alt // Both modifiers together carry AltGr text on Windows.
    } else {
        !m.control && (cfg!(target_os = "macos") || !m.alt)
    };
    stroke
        .key_char
        .as_deref()
        .filter(|_| !m.platform && types)
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

fn one_line(text: &str) -> String {
    text.replace("\r\n", " ").replace(
        [
            '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
        ],
        " ",
    )
}

// Expand partial ranges to whole graphemes. A caret inside a grapheme goes
// after it, so inserting text can never accidentally erase a character.
fn byte_range(text: &str, range: Range<usize>) -> Range<usize> {
    let mut units = 0;
    let mut start = 0;
    for (i, grapheme) in text.grapheme_indices(true) {
        if units <= range.start {
            start = i;
        }
        if units >= range.end {
            return if range.is_empty() { i..i } else { start..i };
        }
        units += grapheme.encode_utf16().count();
    }
    let end = text.len();
    if range.is_empty() || range.start >= units {
        end..end
    } else {
        start..end
    }
}

pub struct TextField {
    focus: FocusHandle,
    placeholder: SharedString,
    value: Value,
    marked: Option<Range<usize>>,
    dead_key: bool,
    undo: Vec<Value>,
    redo: Vec<Value>,
    dragging: bool,
    has_typed_key: bool,
    layout: Option<Layout>,
    blink: Option<Task<()>>,
    caret_visible: bool,
    /// The text was refused.
    pub is_wrong: bool,
    masked: bool,
    /// Whoever shows it draws the box around it, and chooses the size and colour of the text.
    is_bare: bool,
    is_centered: bool,
    /// Keep readable text, such as an invitation, out of diagnostic dumps.
    sensitive: bool,
    tall: Option<f32>,
}

#[derive(Clone)]
pub enum TextFieldEvent {
    Changed,
    /// Return was pressed.
    Confirmed,
    /// Escape was pressed.
    Cancelled,
}

impl EventEmitter<TextFieldEvent> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextField {
    pub fn new(placeholder: &'static str, cx: &mut Context<Self>) -> Self {
        install_commands(cx);
        Self {
            focus: cx.focus_handle(),
            placeholder: placeholder.into(),
            value: Value::default(),
            marked: None,
            dead_key: false,
            undo: Vec::new(),
            redo: Vec::new(),
            dragging: false,
            has_typed_key: false,
            layout: None,
            blink: None,
            caret_visible: true,
            is_wrong: false,
            masked: false,
            is_bare: false,
            is_centered: false,
            sensitive: false,
            tall: None,
        }
    }

    /// A field with a value that typing replaces.
    pub fn with_value(value: String, cx: &mut Context<Self>) -> Self {
        Self {
            value: Value::new(value, true),
            ..Self::new("", cx)
        }
    }

    /// Tab can come to it.
    pub fn tab_stop(mut self) -> Self {
        self.focus = self.focus.tab_stop(true);
        self
    }

    /// Without a box of its own. It is as high as what it is in.
    pub fn bare(mut self) -> Self {
        self.is_bare = true;
        self
    }

    /// The text is in the middle as long as there is room.
    pub fn centered(mut self) -> Self {
        self.is_centered = true;
        self
    }

    pub fn set_placeholder(&mut self, text: impl Into<SharedString>) {
        self.placeholder = text.into();
    }

    pub fn set_masked(&mut self, masked: bool) {
        self.masked = masked;
    }

    pub fn set_sensitive(&mut self, sensitive: bool) {
        self.sensitive = sensitive;
    }

    /// For a field that a window is about, and not one among many settings.
    pub fn set_tall(&mut self, height: f32) {
        self.tall = Some(height);
    }

    pub fn is_sensitive(&self) -> bool {
        self.masked || self.sensitive
    }

    /// The input method is still at work, and the keys are for it.
    pub fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    pub fn text(&self) -> &str {
        &self.value.text
    }

    pub fn set_value(&mut self, text: String, selected: bool, cx: &mut Context<Self>) {
        self.value = Value::new(text, selected);
        self.marked = None;
        self.dead_key = false;
        self.undo.clear();
        self.redo.clear();
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.is_wrong = false;
        self.reset_blink();
        cx.emit(TextFieldEvent::Changed);
        cx.notify();
    }

    fn select(&mut self, anchor: usize, caret: usize, window: &Window, cx: &mut Context<Self>) {
        self.value.anchor = anchor;
        self.value.caret = caret;
        self.reset_blink();
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn replace(
        &mut self,
        range: Range<usize>,
        text: &str,
        composing: bool,
        selection: Option<Range<usize>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let text = one_line(text);
        if range.is_empty() && text.is_empty() && self.marked.is_none() {
            return;
        }
        // All intermediate spellings and the final commit are one undo step.
        if !self.masked && self.marked.is_none() {
            if self.undo.len() == 100 {
                self.undo.remove(0);
            }
            self.undo.push(self.value.clone());
            self.redo.clear();
        }
        let start = self.value.text[..range.start].encode_utf16().count();
        self.value.text.replace_range(range, &text);
        let end = start + text.encode_utf16().count();
        // A combining mark or joiner can change boundaries on either side.
        self.dead_key = false;
        self.marked = (composing && !text.is_empty()).then(|| byte_range(self.text(), start..end));
        let selected = selection.map_or(end..end, |relative| {
            start + relative.start.min(end - start)..start + relative.end.min(end - start)
        });
        let selected = byte_range(self.text(), selected);
        self.value.anchor = selected.start;
        self.value.caret = selected.end;
        window.notify_text_input_changed(&self.focus);
        self.changed(cx);
    }

    fn replacement(&self, range: Option<Range<usize>>) -> Range<usize> {
        range
            .map(|r| byte_range(self.text(), r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.value.selection())
    }

    fn history(&mut self, redo: bool, window: &Window, cx: &mut Context<Self>) {
        if self.masked {
            return;
        }
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(value) = from.pop() {
            to.push(std::mem::replace(&mut self.value, value));
            self.marked = None;
            self.dead_key = false;
            window.notify_text_input_changed(&self.focus);
            self.changed(cx);
        }
    }

    fn copy_selection(&mut self, cut: bool, window: &Window, cx: &mut Context<Self>) {
        let range = self.value.selection();
        if !self.masked && !range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text()[range.clone()].into()));
            if cut {
                self.replace(range, "", false, None, window, cx);
            }
        }
    }

    fn delete(
        &mut self,
        forward: bool,
        modifiers: Modifiers,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let mut range = self.value.selection();
        if range.is_empty() {
            let to = self.value.step(forward, modifiers);
            range = range.start.min(to)..range.end.max(to);
        }
        if !range.is_empty() {
            self.replace(range, "", false, None, window, cx);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let stroke = &event.keystroke;
        let key = stroke.key.as_str();
        let m = stroke.modifiers;
        #[cfg(test)]
        let windows = cfg!(windows) || cx.has_global::<tests::WindowsKeys>();
        #[cfg(not(test))]
        let windows = cfg!(windows);
        let is_held = crate::is_held(event, cx);
        let typed = typed_text(event, windows);
        // The shortcut that opened the field may still be down.
        self.has_typed_key |= typed.is_some() && !is_held;
        if typed.is_some() && !self.has_typed_key {
            return;
        }
        let altgr = (windows || !cfg!(target_os = "macos")) && m.control && m.alt;
        if altgr && typed.is_none() {
            return;
        }
        if windows && self.windows_dead_key(event, typed, window, cx) {
            return;
        }
        if altgr && let Some(text) = typed {
            self.replace_text_in_range(None, text, window, cx);
            return;
        }
        // AppKit has already offered composing keys to the input context.
        // A fallback doCommandBySelector must not also confirm the dialog.
        if self.marked.is_some() {
            // Linux without an input method: this is the letter of the marked dead key.
            if let Some(text) = typed.filter(|_| cfg!(target_os = "linux")) {
                self.replace_text_in_range(None, text, window, cx);
            }
            return;
        }
        let end = self.text().len();
        let to = match key {
            "enter" if !is_held => return cx.emit(TextFieldEvent::Confirmed),
            "escape" if !is_held => return cx.emit(TextFieldEvent::Cancelled),
            "backspace" | "delete" => return self.delete(key == "delete", m, window, cx),
            "home" | "up" => 0,
            "end" | "down" => end,
            "a" if cfg!(target_os = "macos") && m.control => 0,
            "e" if cfg!(target_os = "macos") && m.control => end,
            "left" | "right" => {
                let selection = self.value.selection();
                if !m.shift && !goes_by_words(m) && !goes_to_the_end(m) && !selection.is_empty() {
                    if key == "left" {
                        selection.start
                    } else {
                        selection.end
                    }
                } else {
                    self.value.step(key == "right", m)
                }
            }
            _ => {
                // Stopping propagation also stops GPUI's default insertion.
                // Plain keys that reached us still use the same edit path.
                if let Some(text) = typed {
                    self.replace_text_in_range(None, text, window, cx);
                }
                return;
            }
        };
        self.select(if m.shift { self.value.anchor } else { to }, to, window, cx);
    }

    /// GPUI leaves Windows dead keys for the field to compose.
    fn windows_dead_key(
        &mut self,
        event: &KeyDownEvent,
        typed: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let stroke = &event.keystroke;
        let m = stroke.modifiers;
        let starts = event.prefer_character_input && !m.control && !m.alt;
        if self.dead_key {
            match stroke.key.as_str() {
                "backspace" => self.replace_text_in_range(None, "", window, cx),
                "enter" => self.unmark_text(window, cx),
                _ => {
                    let Some(text) = typed else {
                        // An arrow and the like: the sign stays, and the key does what it does.
                        self.unmark_text(window, cx);
                        return false;
                    };
                    let sign = &self.text()[self.marked.clone().expect("a marked dead key")];
                    if text == " " {
                        self.unmark_text(window, cx);
                    } else if starts && text != sign {
                        self.unmark_text(window, cx);
                        self.replace_and_mark_text_in_range(None, text, None, window, cx);
                        self.dead_key = true;
                    } else {
                        let composed = dead_keys::compose(sign, text)
                            .unwrap_or_else(|| format!("{sign}{text}"));
                        self.replace_text_in_range(None, &composed, window, cx);
                    }
                }
            }
            return true;
        }
        if starts && let Some(text) = typed {
            self.replace_and_mark_text_in_range(None, text, None, window, cx);
            self.dead_key = true;
            return true;
        }
        false
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        window.prevent_default();
        self.unmark_text(window, cx);
        let Some(layout) = &self.layout else { return };
        let index = layout.index(event.position.x, self.text());
        self.dragging = true;
        if event.click_count >= 3 {
            self.select(0, self.text().len(), window, cx);
        } else if event.click_count == 2 {
            let hit = layout
                .line
                .index_for_x(event.position.x - layout.left())
                .unwrap_or(index);
            let (i, word) = self
                .text()
                .split_word_bound_indices()
                .find(|(i, word)| hit < i + word.len())
                .unwrap_or((index, ""));
            self.select(i, i + word.len(), window, cx);
        } else {
            let anchor = if event.modifiers.shift {
                self.value.anchor
            } else {
                index
            };
            self.select(anchor, index, window, cx);
        }
    }

    fn drag(&mut self, position: Option<Point<Pixels>>, window: &Window, cx: &mut Context<Self>) {
        if let (Some(position), Some(layout)) = (position, &self.layout) {
            self.select(
                self.value.anchor,
                layout.index(position.x, self.text()),
                window,
                cx,
            );
        } else {
            self.dragging = false;
            cx.notify();
        }
    }

    fn reset_blink(&mut self) {
        self.blink = None;
        self.caret_visible = true;
    }

    fn blink(&mut self, cx: &mut Context<Self>) {
        if self.blink.is_none() {
            // Only a subsequent render schedules another tick. A hidden
            // browser can keep the field alive without needing a timer.
            self.blink = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.blink = None;
                    this.caret_visible = !this.caret_visible;
                    cx.notify();
                });
            }));
        }
    }
}

/// The system asks here itself, not through the window. So the two methods with a place count in
/// the points of the system, see [`crate::interface_size`].
impl EntityInputHandler for TextField {
    fn accepts_text_input(&self, window: &mut Window, _: &mut Context<Self>) -> bool {
        self.focus.is_focused(window)
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        if self.masked {
            return None;
        }
        let bytes = byte_range(self.text(), range);
        *actual = Some(self.value.utf16(bytes.clone()));
        Some(self.text()[bytes].to_owned())
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text().encode_utf16().count())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.value.utf16(self.value.selection()),
            reversed: self.value.caret < self.value.anchor,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = byte_range(self.text(), range);
        self.select(range.start, range.end, window, cx);
    }

    fn marked_text_range(
        &self,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        // The old handler can still be queried before the next frame.
        let marked = self.marked.clone()?;
        self.focus
            .is_focused(window)
            .then(|| self.value.utf16(marked))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dead_key = false;
        if self.marked.take().is_some() {
            window.notify_text_input_changed(&self.focus);
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(self.replacement(range), text, false, None, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(self.replacement(range), text, true, selection, window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // AppKit can ask for the first rect immediately after setMarkedText,
        // before the next paint. Use the field's font even outside render.
        let layout = self.current_layout(bounds, window);
        let mut rect = layout.rect(byte_range(self.text(), range));
        let right = rect.right().clamp(bounds.left(), bounds.right());
        rect.origin.x = rect.left().clamp(bounds.left(), bounds.right());
        rect.size.width = (right - rect.left()).max(px(0.));
        let size = interface_size::of(cx);
        Some(rect.map(|v| size.to_system(v)))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let size = interface_size::of(cx);
        let point = point.map(|v| size.to_moss(v));
        let bounds = self.layout.as_ref()?.bounds;
        bounds.localize(&point)?;
        let i = self
            .current_layout(bounds, window)
            .index(point.x, self.text());
        Some(self.text()[..i].encode_utf16().count())
    }
}

struct Layout {
    bounds: Bounds<Pixels>,
    style: TextStyle,
    line: ShapedLine,
    scroll: Pixels,
}

impl Layout {
    fn left(&self) -> Pixels {
        self.bounds.left() - self.scroll
    }

    fn rect(&self, range: Range<usize>) -> Bounds<Pixels> {
        let x = |i| self.left() + self.line.x_for_index(i);
        Bounds::from_corners(
            point(x(range.start), self.bounds.top()),
            point(x(range.end), self.bounds.bottom()),
        )
    }

    fn index(&self, x: Pixels, text: &str) -> usize {
        let x = x - self.left();
        let Some(hit) = self.line.index_for_x(x) else {
            return text.len();
        };
        let Some((i, grapheme)) = text.grapheme_indices(true).rfind(|(i, _)| *i <= hit) else {
            return 0;
        };
        let next = i + grapheme.len();
        let middle = (self.line.x_for_index(i) + self.line.x_for_index(next)) / 2.;
        if x < middle { i } else { next }
    }
}

impl TextField {
    fn layout(&self, bounds: Bounds<Pixels>, mut style: TextStyle, window: &Window) -> Layout {
        let focused = self.focus.is_focused(window);
        if !self.is_bare {
            style.color = theme::text();
        }
        let text = if self.text().is_empty() {
            style.color = match self.is_bare {
                true => gpui::rgb(0xafb3b5).into(),
                false => theme::text_dim(),
            };
            self.placeholder.clone()
        } else if self.masked {
            // Keep byte offsets identical for selection and scrolling.
            "*".repeat(self.text().len()).into()
        } else {
            self.text().to_owned().into()
        };
        let size = style.font_size.to_pixels(window.rem_size());
        let shape = |text: SharedString| {
            let run = style.to_run(text.len());
            window.text_system().shape_line(text, size, &[run], None)
        };
        let mut line = shape(text);
        if (!focused || self.text().is_empty()) && line.width > bounds.size.width {
            let available = bounds.size.width - shape("…".into()).width;
            let hit = line.index_for_x(available).unwrap_or(0);
            let cut = line
                .text
                .grapheme_indices(true)
                .rfind(|(i, _)| *i <= hit)
                .map_or(0, |(i, _)| i);
            line = shape(format!("{}…", line.text[..cut].trim_end()).into());
        }
        let mut scroll = px(0.);
        if focused {
            let width = (bounds.size.width - px(1.)).max(px(0.));
            let caret = line.x_for_index(self.value.caret);
            let old = self.layout.as_ref().map_or(px(0.), |layout| layout.scroll);
            scroll = old
                .min(caret)
                .min(line.width - width)
                .max(caret - width)
                .max(px(0.));
        }
        // One point is for the caret.
        let room = bounds.size.width - px(1.) - line.width;
        if self.is_centered && room > px(0.) {
            scroll = -(room / 2.);
        }
        Layout {
            bounds,
            style,
            line,
            scroll,
        }
    }

    fn current_layout(&self, bounds: Bounds<Pixels>, window: &Window) -> Layout {
        let style = self
            .layout
            .as_ref()
            .map_or_else(|| window.text_style(), |layout| layout.style.clone());
        self.layout(bounds, style, window)
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus.is_focused(window);
        if focused {
            window.handle_input(
                &self.focus,
                ElementInputHandler::new(bounds, cx.entity()),
                cx,
            );
        }
        let layout = self.layout(bounds, window.text_style(), window);
        let selection = self.value.selection();
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if focused && !selection.is_empty() {
                window.paint_quad(fill(
                    layout.rect(selection.clone()),
                    theme::accent().opacity(0.4),
                ));
            }
            let _ = layout.line.paint(
                point(layout.left(), bounds.top()),
                bounds.size.height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
            if focused && let Some(mark) = &self.marked {
                let mut underline = layout.rect(mark.clone());
                underline.origin.y = bounds.bottom() - px(1.);
                underline.size.height = px(1.);
                window.paint_quad(fill(underline, theme::text()));
            }
            if focused && selection.is_empty() && self.caret_visible {
                let mut caret = layout.rect(selection);
                caret.size.width = px(1.);
                window.paint_quad(fill(caret, theme::text()));
            }
        });
        self.layout = Some(layout);
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        if !focused {
            self.marked = None;
            self.dead_key = false;
            self.dragging = false;
            self.has_typed_key = false;
        }
        if focused && self.value.selection().is_empty() && self.marked.is_none() {
            self.blink(cx);
        } else {
            self.reset_blink();
        }
        let border = match (self.is_wrong, focused) {
            (true, _) => theme::alarm(),
            (_, true) => theme::accent(),
            _ => theme::border(),
        };
        let context = if self.dead_key {
            "TextField EditingText Composing DeadKey"
        } else if self.marked.is_some() {
            "TextField EditingText Composing"
        } else {
            "TextField EditingText"
        };
        let field = cx.entity();
        let drag = cx.weak_entity();
        div()
            .id("text-field")
            .debug_selector(|| "text-field".to_owned())
            .key_context(context)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .w_full()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .overflow_hidden()
            .when(!self.is_bare, |field| {
                field
                    .h(px(26.))
                    .px_2()
                    .rounded_md()
                    .bg(theme::window())
                    .border_1()
                    .border_color(border)
            })
            .when_some(self.tall, |div, height| {
                let glow = BoxShadow::new(px(0.), px(0.), border.opacity(0.15));
                div.h(px(height))
                    .px(px(10.))
                    .rounded(px(7.))
                    .bg(theme::lcd())
                    .when(focused, |div| div.shadow(vec![glow.spread_radius(px(2.))]))
            })
            .on_action(|_: &ConsumeKey, _, _| {})
            .on_action(
                cx.listener(|this, _: &EndComposition, window, cx| this.unmark_text(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Undo, window, cx| this.history(false, window, cx)))
            .on_action(cx.listener(|this, _: &Redo, window, cx| this.history(true, window, cx)))
            .on_action(cx.listener(|this, _: &DeleteSelection, window, cx| {
                this.delete(false, Modifiers::default(), window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &Cut, window, cx| this.copy_selection(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &Copy, window, cx| this.copy_selection(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &Paste, window, cx| {
                if let Some(item) = cx.read_from_clipboard() {
                    this.paste(item, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectAll, window, cx| {
                this.select(0, this.text().len(), window, cx)
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !crate::is_window_system_key(&event.keystroke) {
                    this.key_down(event, window, cx);
                }
            }))
            .on_key_up(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .when(self.dragging, |div| {
                div.child(crate::pointer_tracker(move |position, window, cx| {
                    let _ = drag.update(cx, |this, cx| this.drag(position, window, cx));
                }))
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        field.update(cx, |this, cx| this.paint(bounds, window, cx));
                    },
                )
                .w_full()
                .h(px(18.)),
            )
    }
}

#[cfg(test)]
mod tests;
