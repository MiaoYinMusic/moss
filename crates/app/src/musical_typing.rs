//! The play surface lives inside the project window. Call key on both edges
//! before handling plain key commands when the project itself has focus.

use crate::piano_roll::key_name;
use crate::widgets::Floating;
use crate::{widgets, widgets::theme};
use gpui::{
    App, Bounds, ClickEvent, Context, EventEmitter, FocusHandle, KeyDownEvent, KeyEvent,
    KeyUpEvent, MouseButton, MouseDownEvent, Pixels, Point, Window, div, prelude::*, px, relative,
};
use moss_project_session::{KEYBOARD_TRANSPOSE, transposed};
use std::any::Any;
use std::rc::Rc;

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

/// Such as "+2  C→D": what one plays, and what sounds.
pub fn transpose_text(semitones: i8) -> String {
    if semitones == 0 {
        return "0".into();
    }
    let sign = if semitones > 0 { '+' } else { '−' };
    let sounds = key_name(60_u8.saturating_add_signed(semitones));
    let name = sounds.trim_end_matches(|c: char| c == '-' || c.is_ascii_digit());
    format!("{sign}{}  C→{name}", semitones.unsigned_abs())
}

/// The keyboard transpose with a button on each side. `change` gets the new value.
pub fn transpose_control(
    semitones: i8,
    change: impl Fn(&i8, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    let change = Rc::new(change);
    let step = |id: &'static str, label: &'static str, by: i8| {
        let change = change.clone();
        let next = (semitones + by).clamp(*KEYBOARD_TRANSPOSE.start(), *KEYBOARD_TRANSPOSE.end());
        widgets::button(id, label).on_click(move |_, window, cx| change(&next, window, cx))
    };
    let (down, up) = (
        step("transpose-down", "−", -1),
        step("transpose-up", "+", 1),
    );
    let value = div()
        .id("transpose-value")
        .debug_selector(|| "transpose-value".into())
        .relative()
        .min_w(px(68.))
        .text_center()
        .whitespace_nowrap()
        .when(semitones != 0, |value| value.text_color(theme::cycle()))
        .child(transpose_text(semitones))
        .tooltip(widgets::tip(t!(
            "Keyboard Transpose, for MIDI keyboards and Musical Typing. Double-click to reset"
        )))
        .on_click(move |event: &ClickEvent, window, cx| {
            if event.click_count() == 2 {
                change(&0, window, cx);
            }
        });
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(down)
        .child(widgets::findable(
            value,
            "transpose-value",
            transpose_text(semitones),
        ))
        .child(up)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TypingEvent {
    NoteOn {
        key: u8,
        velocity: u8,
    },
    NoteOff {
        key: u8,
    },
    Sustain(bool),
    Bend(f32),
    /// Somebody wants this keyboard transpose.
    Transpose(i8),
}

struct Press {
    button: char,
    mouse: bool,
    code: Option<u16>,
    // What sounds. Changing octaves or the transpose while holding a chord must not
    // retune its releases.
    note: Option<u8>,
}

impl Press {
    fn matches_key(&self, button: Option<char>, code: Option<u16>) -> bool {
        !self.mouse
            && match (self.code, code) {
                (Some(held), Some(code)) => held == code,
                _ => Some(self.button) == button,
            }
    }
}

pub struct MusicalTyping {
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    visible: bool,
    /// Of the last frame.
    bounds: Bounds<Pixels>,
    /// Where somebody has put it. Until then it is at the bottom in the middle.
    origin: Option<Point<Pixels>>,
    /// Where the pointer and the panel were when the drag began.
    moving: Option<(Point<Pixels>, Point<Pixels>)>,
    base: u8,
    transpose: i8,
    velocity: u8,
    held: Vec<Press>,
}

impl EventEmitter<TypingEvent> for MusicalTyping {}

impl MusicalTyping {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        cx.on_blur(&focus, window, |this, window, cx| {
            // A click on a pad of the Drums takes the focus, and the keys still play notes.
            let around = window.context_stack();
            let has = |name| around.iter().any(|it| it.contains(name));
            if has("TextField") || !has("PanelKeys") {
                this.release_all(cx);
            }
        })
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
            bounds: Bounds::default(),
            origin: None,
            moving: None,
            base: 60,
            transpose: 0,
            velocity: 100,
            held: Vec::new(),
        };
        panel.set_visible(true, window, cx);
        panel
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// For keys that go down from now on.
    pub fn set_transpose(&mut self, semitones: i8, cx: &mut Context<Self>) {
        if self.transpose != semitones {
            self.transpose = semitones;
            cx.notify();
        }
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
            self.moving = None;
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

    /// True consumes the event, including repeats.
    pub fn key(&mut self, event: &impl KeyEvent, _window: &Window, cx: &mut Context<Self>) -> bool {
        if !self.visible {
            return false;
        }
        #[cfg(target_os = "macos")]
        let code =
            crate::macos::physical_key_code(_window, (event as &dyn Any).is::<KeyDownEvent>());
        #[cfg(not(target_os = "macos"))]
        let code = None;
        self.key_with_code(event, code, cx)
    }

    fn key_with_code(
        &mut self,
        event: &impl KeyEvent,
        code: Option<u16>,
        cx: &mut Context<Self>,
    ) -> bool {
        let event = event as &dyn Any;
        if let Some(down) = event.downcast_ref::<KeyDownEvent>() {
            if down.keystroke.modifiers != Default::default() {
                return false;
            }
            // Use key instead of key_char so an IME's text never drives the notes.
            let Some(button) = button(&down.keystroke.key) else {
                return false;
            };
            if !widgets::is_held(down, cx)
                && !self.held.iter().any(|p| p.matches_key(Some(button), code))
            {
                self.press(button, false, code, cx);
            }
        } else if let Some(up) = event.downcast_ref::<KeyUpEvent>() {
            let button = button(&up.keystroke.key);
            let Some(index) = self.held.iter().position(|p| p.matches_key(button, code)) else {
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

    fn press(&mut self, button: char, mouse: bool, code: Option<u16>, cx: &mut Context<Self>) {
        let before = self.bend();
        let note = NOTES
            .find(button)
            .and_then(|offset| transposed(self.base + offset as u8, self.transpose));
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
            code,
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

    fn follow_pointer(
        &mut self,
        position: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(position) = position else {
            self.release_mouse(cx);
            if self.moving.take().is_some() {
                cx.notify();
            }
            return;
        };
        if let Some((start, origin)) = self.moving {
            let next = widgets::inside(
                origin + (position - start),
                self.bounds.size,
                window.viewport_size(),
            );
            if next != self.origin.unwrap_or(origin) {
                self.origin = Some(next);
                cx.notify();
            }
        }
    }

    fn control(&self, key: char, label: String, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let id = format!("typing-{key}");
        let button = if NOTES.contains(key) {
            widgets::frame(id, label)
                .cursor_pointer()
                .bg(theme::accent())
                .text_color(theme::on(theme::accent()))
        } else {
            widgets::toggle(id, label, self.active(key))
        };
        button.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                window.prevent_default();
                this.focus.focus(window, cx);
                this.release_mouse(cx);
                this.press(key, true, None, cx);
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

    fn title(&self, cx: &Context<Self>) -> gpui::Div {
        // What has clicks of its own does not move the panel.
        let fixed = || {
            div().on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
        };
        let close = widgets::close("close-typing")
            .on_click(cx.listener(|this, _, window, cx| this.set_visible(false, window, cx)));
        let transpose = transpose_control(
            self.transpose,
            cx.listener(|_, semitones: &i8, _, cx| cx.emit(TypingEvent::Transpose(*semitones))),
        );
        div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(24.))
            .child(div().flex_1().flex().child(fixed().child(close)))
            .child(t!("Musical Typing"))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .child(t!("Transpose"))
                    .child(fixed().child(transpose)),
            )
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
                t!("Octave C{octave}", octave = self.base as i16 / 12 - 2),
            ))
            .child(pair(
                'c',
                'v',
                t!("Velocity {velocity}", velocity = self.velocity),
            ))
            .child(pair('1', '2', t!("Bend").into()))
            .child(self.control('\t', t!("Tab  Sustain").into(), cx))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible {
            return div().hidden();
        }
        let width = 1. / WHITE.len() as f32;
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
            .debug_selector(|| "musical-typing".into())
            .occlude()
            .track_focus(&self.focus)
            .flex_none()
            .w(px(620.))
            .max_w(window.viewport_size().width - px(16.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.key(event, window, cx);
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, window, cx| {
                this.key(event, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.moving = Some((e.position, this.bounds.origin));
                    cx.notify();
                }),
            )
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .floating()
            .text_color(theme::text())
            .text_size(px(13.0))
            .child(self.title(cx))
            .child(self.controls(cx))
            .child(keys)
            // Always listen because a tap can end before the next frame.
            .child(widgets::pointer_tracker(cx.processor(Self::follow_pointer)));
        // Only the empty space shrinks, so the panel stays inside the window.
        let layer = div().absolute().inset_0().flex().flex_col();
        let row = div()
            .flex()
            .flex_none()
            .on_children_prepainted(cx.processor(|this, children: Vec<Bounds<Pixels>>, _, _| {
                this.bounds = *children.last().unwrap();
            }));
        match self.origin {
            Some(at) => layer
                .child(div().h(at.y))
                .child(row.child(div().w(at.x)).child(panel)),
            None => layer
                .child(row.mt_auto().justify_center().child(panel))
                .child(div().h(px(32.))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_window::layout::BELOW_TITLE_ROW;
    use TypingEvent::*;
    use gpui::{InputEvent, Keystroke, TestAppContext, VisualTestContext, point, size};

    fn key_down(key: &str, held: bool) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke {
                key: key.into(),
                key_char: None,
                modifiers: Default::default(),
            },
            is_held: held,
            prefer_character_input: false,
        }
    }

    fn down(cx: &mut VisualTestContext, key: &str, held: bool) {
        cx.simulate_event(key_down(key, held));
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

    fn bounds(cx: &mut VisualTestContext) -> Bounds<Pixels> {
        cx.debug_bounds("musical-typing").unwrap()
    }

    fn tap(cx: &mut VisualTestContext, position: Point<Pixels>) {
        let down = MouseDownEvent {
            position,
            click_count: 1,
            ..Default::default()
        };
        let up = gpui::MouseUpEvent {
            position,
            click_count: 1,
            ..Default::default()
        };
        cx.update(|window, cx| {
            window.dispatch_event(down.to_platform_input(), cx);
            window.dispatch_event(up.to_platform_input(), cx);
        });
    }

    #[gpui::test]
    fn taps_between_frames_release_the_note_and_the_title(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&panel);
        cx.simulate_resize(size(px(1000.), px(600.)));

        let a = cx.debug_bounds("typing-a").unwrap().center();
        tap(cx, a);
        let key = 60;
        assert_eq!(events.try_recv().unwrap(), NoteOn { key, velocity: 100 });
        assert_eq!(events.try_recv().ok(), Some(NoteOff { key }));
        assert!(events.try_recv().is_err());

        let before = bounds(cx);
        let title = point(
            before.center().x,
            cx.debug_bounds("close-typing").unwrap().center().y,
        );
        tap(cx, title);
        assert_eq!(cx.read(|cx| panel.read(cx).moving), None);
        assert_eq!(bounds(cx), before);

        let none = Default::default();
        cx.simulate_mouse_down(point(px(40.), px(40.)), MouseButton::Left, none);
        let _idle = cx.update(|_, cx| cx.observe(&panel, |_, _| panic!("idle panel notified")));
        cx.simulate_mouse_move(point(px(80.), px(80.)), MouseButton::Left, none);
        assert_eq!(bounds(cx), before);
        cx.simulate_mouse_move(point(px(40.), px(40.)), None, none);
    }

    #[gpui::test]
    fn dragging_the_title_keeps_the_chord_and_allows_another_note(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&panel);
        cx.simulate_resize(size(px(1001.), px(600.)));
        let before = bounds(cx);
        let title = point(
            before.center().x,
            cx.debug_bounds("close-typing").unwrap().center().y,
        );
        let by = point(px(37.), px(-83.));
        let none = Default::default();
        down(cx, "a", false);
        cx.simulate_mouse_down(title, MouseButton::Left, none);
        cx.simulate_mouse_move(title + by, MouseButton::Left, none);
        assert_eq!(bounds(cx), before + by);
        assert!(cx.update(|window, cx| panel.read(cx).focus.is_focused(window)));
        down(cx, "s", false);
        for key in [60, 62] {
            assert_eq!(events.try_recv().unwrap(), NoteOn { key, velocity: 100 });
        }
        cx.simulate_mouse_move(title, MouseButton::Left, none);
        assert_eq!(bounds(cx), before);
        cx.simulate_mouse_up(point(px(-1.), px(-1.)), MouseButton::Left, none);
        cx.simulate_mouse_move(title + by, MouseButton::Left, none);
        assert_eq!(bounds(cx), before);
        assert!(events.try_recv().is_err());
        up(cx, "a");
        up(cx, "s");
        for key in [60, 62] {
            assert_eq!(events.try_recv().unwrap(), NoteOff { key });
        }
    }

    #[gpui::test]
    fn the_gaps_and_labels_move_the_panel_but_keys_and_buttons_do_not(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(MusicalTyping::new);
        cx.simulate_resize(size(px(1100.), px(600.)));
        let none = Default::default();
        let before = bounds(cx);
        let by = point(px(-48.), px(-54.));
        for id in [
            "typing-a",
            "typing-w",
            "typing-z",
            "typing-x",
            "typing-c",
            "typing-v",
            "typing-1",
            "typing-2",
            "typing-\t",
            "transpose-down",
            "transpose-up",
            "transpose-value",
            "close-typing",
        ] {
            let at = cx.debug_bounds(id).unwrap().center();
            cx.simulate_mouse_down(at, MouseButton::Left, none);
            cx.simulate_mouse_move(at + by, MouseButton::Left, none);
            cx.simulate_mouse_up(at + by, MouseButton::Left, none);
            assert_eq!(bounds(cx), before, "{id}");
        }
        for (left, right) in [("typing-x", "typing-c"), ("typing-c", "typing-v")] {
            let left = cx.debug_bounds(left).unwrap();
            let right = cx.debug_bounds(right).unwrap();
            let at = point((left.right() + right.left()) * 0.5, left.center().y);
            let start = bounds(cx);
            cx.simulate_mouse_down(at, MouseButton::Left, none);
            cx.simulate_mouse_move(at + by, MouseButton::Left, none);
            assert_eq!(bounds(cx), start + by);
            cx.simulate_mouse_move(at + by, None, none);
            cx.simulate_mouse_move(at, MouseButton::Left, none);
            assert_eq!(bounds(cx), start + by);
        }
    }

    #[gpui::test]
    fn the_panel_stays_inside_even_when_its_controls_wrap(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(MusicalTyping::new);
        let large = size(px(1000.), px(600.));
        cx.simulate_resize(large);
        let before = bounds(cx);
        let at = before.origin + point(px(100.), px(20.));
        let none = Default::default();
        let outside = point(px(1500.), px(900.));
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        cx.simulate_mouse_move(point(px(-1.), px(-1.)), MouseButton::Left, none);
        assert_eq!(bounds(cx).origin, point(px(0.), px(BELOW_TITLE_ROW)));
        cx.simulate_mouse_move(outside, MouseButton::Left, none);
        assert_eq!(bounds(cx).bottom_right(), point(large.width, large.height));
        cx.simulate_mouse_up(outside, MouseButton::Left, none);
        let corner = bounds(cx);
        cx.simulate_resize(size(px(1300.), px(800.)));
        assert_eq!(bounds(cx), corner);
        cx.simulate_resize(size(px(410.), px(380.)));
        let small = bounds(cx);
        assert!(small.size.height > before.size.height);
        assert_eq!(small.bottom_right(), point(px(410.), px(380.)));
        cx.simulate_resize(size(px(410.), px(120.)));
        assert_eq!(bounds(cx).top(), px(0.));
    }

    #[gpui::test]
    fn project_shortcuts_reach_the_owner_but_notes_do_not(cx: &mut TestAppContext) {
        use crate::commands::{self, ToggleMusicalTyping, ToggleUndoHistory};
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
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if !this
                            .panel
                            .update(cx, |panel, cx| panel.key(event, window, cx))
                        {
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
        cx.simulate_keystrokes(&crate::commands::pressed(
            "space enter r cmd-r ctrl-alt-cmd-z k cmd-k",
        ));
        assert!(!cx.read(|cx| panel.read(cx).is_visible()));
        assert_eq!(
            events.try_recv().unwrap(),
            NoteOn {
                key: 72,
                velocity: 100
            }
        );
        assert_eq!(events.try_recv().unwrap(), NoteOff { key: 72 });
        cx.simulate_keystrokes(&crate::commands::pressed("k cmd-k"));
        assert!(cx.read(|cx| panel.read(cx).is_visible()));
        assert_eq!(
            cx.read(|cx| owner.read(cx).commands.clone()),
            ["space", "enter", "r", "r", "history", "k"]
        );
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn a_release_under_command_ends_the_right_note_in_a_chord(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&panel);
        for (code, letter, key) in [(1, "o", 73), (41, "s", 62)] {
            assert!(panel.update(cx, |panel, cx| {
                panel.key_with_code(&key_down(letter, false), Some(code), cx)
            }));
            assert_eq!(events.try_recv().ok(), Some(NoteOn { key, velocity: 100 }));
        }
        let release = KeyUpEvent {
            keystroke: Keystroke::parse("cmd-s").unwrap(),
        };
        assert!(panel.update(cx, |panel, cx| panel.key_with_code(&release, Some(1), cx)));
        assert_eq!(events.try_recv().ok(), Some(NoteOff { key: 73 }));
        assert!(!panel.update(cx, |panel, cx| panel.key_with_code(&release, Some(1), cx)));
        assert!(events.try_recv().is_err());

        let release = KeyUpEvent {
            keystroke: Keystroke::parse("s").unwrap(),
        };
        assert!(panel.update(cx, |panel, cx| panel.key_with_code(&release, Some(41), cx)));
        assert_eq!(events.try_recv().ok(), Some(NoteOff { key: 62 }));
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn a_key_can_end_its_note_with_a_letter_that_plays_nothing(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&panel);
        assert!(panel.update(cx, |panel, cx| {
            panel.key_with_code(&key_down("p", false), Some(15), cx)
        }));
        assert_eq!(
            events.try_recv().ok(),
            Some(NoteOn {
                key: 75,
                velocity: 100
            })
        );

        let release = KeyUpEvent {
            keystroke: Keystroke::parse("cmd-r").unwrap(),
        };
        assert!(panel.update(cx, |panel, cx| panel.key_with_code(&release, Some(15), cx)));
        assert_eq!(events.try_recv().ok(), Some(NoteOff { key: 75 }));
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn a_release_without_a_code_ends_the_note_with_the_same_letter(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&panel);
        assert!(panel.update(cx, |panel, cx| {
            panel.key_with_code(&key_down("a", false), Some(0), cx)
        }));
        assert_eq!(
            events.try_recv().ok(),
            Some(NoteOn {
                key: 60,
                velocity: 100
            })
        );
        let release = KeyUpEvent {
            keystroke: Keystroke::parse("a").unwrap(),
        };
        assert!(panel.update(cx, |panel, cx| panel.key_with_code(&release, None, cx)));
        assert_eq!(events.try_recv().ok(), Some(NoteOff { key: 60 }));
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
    fn the_transpose_is_for_the_next_keys_and_drops_what_midi_lacks(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&panel);
        let set = |cx: &mut VisualTestContext, semitones| {
            panel.update(cx, |panel, cx| panel.set_transpose(semitones, cx));
        };
        let (on, off) = (|key| NoteOn { key, velocity: 100 }, |key| NoteOff { key });
        set(cx, 2);
        down(cx, "a", false);
        set(cx, 0);
        // D sounds already. It ends with the last finger.
        down(cx, "s", false);
        up(cx, "a");
        down(cx, "a", false);
        up(cx, "s");
        up(cx, "a");
        for expected in [on(62), on(60), off(62), off(60)] {
            assert_eq!(events.try_recv().ok(), Some(expected));
        }
        // There are no notes above G8.
        for _ in 0..3 {
            down(cx, "x", false);
            up(cx, "x");
        }
        set(cx, 24);
        for key in ["g", "y"] {
            down(cx, key, false);
        }
        set(cx, 0);
        for key in ["y", "g"] {
            up(cx, key);
        }
        for expected in [on(127), off(127)] {
            assert_eq!(events.try_recv().ok(), Some(expected));
        }
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn the_transpose_in_the_panel_goes_up_down_and_back_to_zero(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&panel);
        cx.simulate_resize(size(px(660.), px(310.)));
        let press = |cx: &mut VisualTestContext, id: &'static str, clicks| {
            let at = cx.debug_bounds(id).unwrap().center();
            for click_count in 1..=clicks {
                cx.simulate_event(gpui::MouseDownEvent {
                    button: MouseButton::Left,
                    position: at,
                    click_count,
                    ..Default::default()
                });
                cx.simulate_event(gpui::MouseUpEvent {
                    button: MouseButton::Left,
                    position: at,
                    click_count,
                    ..Default::default()
                });
            }
        };
        panel.update(cx, |panel, cx| panel.set_transpose(23, cx));
        cx.run_until_parked();
        press(cx, "transpose-up", 1);
        press(cx, "transpose-down", 1);
        press(cx, "transpose-value", 1);
        press(cx, "transpose-value", 2);
        panel.update(cx, |panel, cx| panel.set_transpose(24, cx));
        cx.run_until_parked();
        press(cx, "transpose-up", 1);
        for expected in [24, 22, 0, 24] {
            assert_eq!(events.try_recv().ok(), Some(Transpose(expected)));
        }
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn the_transpose_is_shown_with_what_c_becomes() {
        for (semitones, text) in [
            (0, "0"),
            (2, "+2  C→D"),
            (-2, "−2  C→A♯"),
            (12, "+12  C→C"),
            (-24, "−24  C→C"),
        ] {
            assert_eq!(transpose_text(semitones), text);
        }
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
                keystroke: crate::commands::pressed_keystroke(key),
                is_held: false,
                prefer_character_input: false,
            };
            assert!(!cx.update(|window, cx| {
                panel.update(cx, |panel, cx| panel.key(&event, window, cx))
            }));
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
