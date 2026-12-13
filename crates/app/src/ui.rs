//! Small widgets shared by the parts of the window.

use gpui::{
    App, Bounds, Canvas, CursorStyle, Div, Focusable, HitboxBehavior, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Stateful, Window,
    canvas, div, fill, point, prelude::*, px, size,
};

use crate::theme;

const SLIDER_WIDTH: f32 = 72.0;
const KNOB_WIDTH: f32 = 8.0;

pub fn button(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    toggle(id, label, false)
}

/// A button that stays lit while `on`.
pub fn toggle(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on: bool,
) -> Stateful<Div> {
    toggle_in(theme::accent(), id, label, on)
}

/// A button that has this color while `on`.
pub fn toggle_in(
    lit: Hsla,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on: bool,
) -> Stateful<Div> {
    let (color, hover) = if on {
        (lit, lit)
    } else {
        (theme::control(), theme::control_hover())
    };
    frame(id, label)
        .bg(color)
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
}

/// Holds the place of something that does not exist yet.
pub fn placeholder(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    frame(id, label)
        .bg(theme::control().opacity(0.5))
        .text_color(theme::text_dim().opacity(0.5))
}

fn frame(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .debug_selector(|| id.to_string())
        .flex_none()
        .h(px(24.0))
        .px_2()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .child(label.into())
}

/// A horizontal slider for a value from 0 to 1. Call while rendering a view.
pub fn slider(
    id: &'static str,
    value: f32,
    window: &mut Window,
    cx: &mut App,
    on_change: impl Fn(f32, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let is_dragged = window.use_keyed_state(id, cx, |_, _| false);
    let value_at = |x: Pixels, bounds: Bounds<Pixels>| {
        let usable = bounds.size.width - px(KNOB_WIDTH);
        ((x - bounds.left() - px(KNOB_WIDTH / 2.0)) / usable).clamp(0.0, 1.0)
    };
    let drawing = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let middle = bounds.center().y;
            let groove = Bounds::new(
                point(bounds.left(), middle - px(1.5)),
                size(bounds.size.width, px(3.0)),
            );
            let knob = Bounds::new(
                point(
                    bounds.left() + (bounds.size.width - px(KNOB_WIDTH)) * value.clamp(0.0, 1.0),
                    middle - px(7.0),
                ),
                size(px(KNOB_WIDTH), px(14.0)),
            );
            window.paint_quad(fill(groove, theme::control()));
            window.paint_quad(fill(knob, theme::text_dim()).corner_radii(px(3.0)));
            window.set_cursor_style(CursorStyle::PointingHand, &hitbox);

            let (dragged, change) = (is_dragged.clone(), on_change.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                let is_press = phase.bubble() && event.button == MouseButton::Left;
                if is_press && hitbox.is_hovered(window) {
                    dragged.write(cx, true);
                    change(value_at(event.position.x, bounds), window, cx);
                }
            });
            follow_pointer(window, move |position, window, cx| {
                if let Some(position) = position {
                    if *is_dragged.read(cx) {
                        on_change(value_at(position.x, bounds), window, cx);
                    }
                } else if *is_dragged.read(cx) {
                    is_dragged.write(cx, false);
                }
            });
        },
    )
    .size_full();
    div()
        .debug_selector(|| id.to_owned())
        .flex_none()
        .w(px(SLIDER_WIDTH))
        .h(px(20.0))
        .child(drawing)
}

/// An invisible element that follows the pointer, also outside of the window.
/// Calls `on_change` with each new position, and with `None` once the button is
/// up.
pub fn pointer_tracker(
    on_change: impl Fn(Option<Point<Pixels>>, &mut Window, &mut App) + 'static,
) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |_, (), window, _| follow_pointer(window, on_change),
    )
    .absolute()
}

/// Listens until the next frame.
fn follow_pointer(
    window: &mut Window,
    on_change: impl Fn(Option<Point<Pixels>>, &mut Window, &mut App) + 'static,
) {
    let on_change = std::rc::Rc::new(on_change);
    let on_release = on_change.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase.capture() {
            // Without a button, the release happened where nobody saw it.
            let is_down = event.pressed_button == Some(MouseButton::Left);
            on_change(is_down.then_some(event.position), window, cx);
        }
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase.capture() && event.button == MouseButton::Left {
            on_release(None, window, cx);
        }
    });
}

/// Keeps a temporary text field alive until Return, Escape or loss of focus.
pub struct Editor {
    pub field: gpui::Entity<crate::text_field::TextField>,
    _subscriptions: [gpui::Subscription; 2],
}

impl Editor {
    pub fn open<T: 'static>(
        value: String,
        window: &mut Window,
        cx: &mut gpui::Context<T>,
        accept: impl Fn(&mut T, &str, &mut gpui::Context<T>) -> bool + 'static,
        close: fn(&mut T),
    ) -> Self {
        use crate::text_field::{TextField, TextFieldEvent};
        window.prevent_default();
        let previous = window.focused(cx);
        let field = cx.new(|cx| TextField::with_value(value, cx));
        let focus = field.focus_handle(cx);
        focus.focus(window, cx);
        let events = cx.subscribe_in(&field, window, move |this, field, event, window, cx| {
            match event {
                TextFieldEvent::Changed => return,
                TextFieldEvent::Confirmed => {
                    let value = field.read(cx).text().trim().to_owned();
                    if !accept(this, &value, cx) {
                        field.update(cx, |field, cx| {
                            field.is_wrong = true;
                            cx.notify();
                        });
                        return;
                    }
                }
                TextFieldEvent::Cancelled => {}
            }
            close(this);
            if let Some(previous) = &previous {
                previous.focus(window, cx);
            } else {
                window.blur(cx);
            }
            cx.notify();
        });
        let blur = cx.on_blur(&focus, window, move |this, _, cx| {
            close(this);
            cx.notify();
        });
        cx.notify();
        Self {
            field,
            _subscriptions: [events, blur],
        }
    }
}

/// A menu above scrolling content. An outside press just dismisses it.
pub fn popup(
    at: Point<Pixels>,
    menu: impl IntoElement,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    use gpui::{anchored, deferred};
    let backdrop = anchored().position(point(px(0.), px(0.))).child(
        div()
            .occlude()
            .size(px(10_000.))
            .on_mouse_down(MouseButton::Left, dismiss),
    );
    div()
        .absolute()
        .child(deferred(backdrop).priority(1))
        .child(deferred(anchored().position(at).snap_to_window().child(menu)).priority(2))
}

pub struct Tip(pub String);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .rounded_md()
            .p_2()
            .max_w(px(340.))
            .text_xs()
            .text_color(theme::text())
            .bg(theme::lcd())
            .border_1()
            .border_color(theme::border())
            .child(self.0.clone())
    }
}
