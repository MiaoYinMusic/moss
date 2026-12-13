//! Small widgets shared by the parts of the window.

use gpui::{
    App, Bounds, Canvas, CursorStyle, Div, Focusable, HitboxBehavior, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Stateful, Window,
    canvas, div, fill, point, prelude::*, px, size,
};

use crate::theme;

// GPUI only exposes its selector table to VisualTestContext. Collect a
// fresh list during the requested draw so closed menus leave no targets.
#[cfg(feature = "drive")]
#[derive(Default)]
pub struct Registry(pub Vec<Control>);
#[cfg(feature = "drive")]
impl gpui::Global for Registry {}

#[cfg(feature = "drive")]
#[derive(PartialEq)]
pub struct Control {
    pub id: SharedString,
    pub text: SharedString,
    pub bounds: Bounds<Pixels>,
}

#[cfg(feature = "drive")]
pub fn note(
    id: SharedString,
    text: SharedString,
    bounds: Bounds<Pixels>,
    window: &Window,
    cx: &mut App,
) {
    if cx.has_global::<Registry>() {
        let bounds = bounds.intersect(&window.content_mask().bounds);
        if !bounds.is_empty() {
            cx.global_mut::<Registry>()
                .0
                .push(Control { id, text, bounds });
        }
    }
}

#[cfg(feature = "drive")]
fn mark(id: SharedString, text: SharedString) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            note(id, text, bounds, window, cx);
        },
    )
    .absolute()
    .inset_0()
}

/// Lets a script find and click an element that is not one of the widgets here.
/// It must be positioned, for example with `relative`.
pub fn findable<E: ParentElement>(
    element: E,
    _id: impl Into<SharedString>,
    _text: impl Into<SharedString>,
) -> E {
    #[cfg(feature = "drive")]
    let element = element.child(mark(_id.into(), _text.into()));
    element
}

/// Text that a script can find and wait for.
pub fn text(id: &'static str, text: impl Into<SharedString>) -> Div {
    let text = text.into();
    let root = div().debug_selector(|| id.to_owned());
    #[cfg(feature = "drive")]
    let root = root.relative().child(mark(id.into(), text.clone()));
    root.min_w_0().child(text)
}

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

pub(crate) fn frame(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    let id = id.into();
    let label = label.into();
    let root = div();
    #[cfg(feature = "drive")]
    let root = root.child(mark(id.clone(), label.clone()));
    root.id(id.clone())
        .debug_selector(|| id.to_string())
        .flex_none()
        .h(px(24.0))
        .px_2()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .child(label)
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
        move |bounds, hitbox, window, _cx| {
            #[cfg(feature = "drive")]
            note(id.into(), "".into(), bounds, window, _cx);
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

/// A check box. The caller can add a label or a whole row of controls.
pub fn checkbox(id: impl Into<SharedString>, checked: bool) -> Stateful<Div> {
    let id = id.into();
    let root = div();
    #[cfg(feature = "drive")]
    let root = root.child(mark(id.clone(), "".into()));
    root.id(id.clone())
        .debug_selector(|| id.to_string())
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .child(
            div()
                .flex_none()
                .size(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .bg(if checked {
                    theme::accent()
                } else {
                    theme::control()
                })
                .border_1()
                .border_color(if checked {
                    theme::accent()
                } else {
                    theme::text_dim()
                })
                .child(if checked { "✓" } else { "" }),
        )
}

pub fn tabs<T: Copy + Eq + 'static>(
    items: &[(T, &'static str)],
    selected: T,
    choose: impl Fn(&T, &mut Window, &mut App) + 'static,
) -> Div {
    let choose = std::rc::Rc::new(choose);
    div()
        .flex()
        .justify_center()
        .gap_1()
        .children(items.iter().map(|&(value, label)| {
            let choose = choose.clone();
            toggle(label, label, value == selected)
                .min_w(px(92.0))
                .on_click(move |_, window, cx| choose(&value, window, cx))
        }))
}

/// None toggles the list. A selection returns its value, even for duplicate labels.
pub fn popup<T: PartialEq + 'static>(
    id: &'static str,
    choices: Vec<(T, String)>,
    selected: &T,
    open: bool,
    choose: impl Fn(&Option<T>, &mut Window, &mut App) + 'static,
) -> Div {
    let choose = std::rc::Rc::new(choose);
    let toggle_list = choose.clone();
    let label = choices
        .iter()
        .find(|(v, _)| v == selected)
        .map_or_else(|| "Unavailable".to_owned(), |(_, label)| label.clone());
    let button = toggle(id, "", open);
    #[cfg(feature = "drive")]
    let button = button.child(mark(id.into(), label.clone().into()));
    let button = button
        .w_full()
        .text_size(px(13.0))
        .gap_1()
        .child(div().flex_1().truncate().child(label))
        .child("▾")
        .on_click(move |_, window, cx| toggle_list(&None, window, cx));
    let root = div().flex().flex_col().w_full().child(button);
    if !open {
        return root;
    }
    let close = choose.clone();
    let backdrop = gpui::anchored().position(point(px(0.0), px(0.0))).child(
        div()
            .occlude()
            .w(px(10_000.0))
            .h(px(10_000.0))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                close(&None, window, cx)
            }),
    );
    let list = div()
        .id(SharedString::from(format!("{id}-choices")))
        .occlude()
        .py_1()
        .w(px(332.0))
        .max_h(px(196.0))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .rounded_md()
        .bg(theme::panel())
        .border_1()
        .border_color(theme::border())
        .shadow_lg()
        .children(
            choices
                .into_iter()
                .enumerate()
                .map(|(index, (value, label))| {
                    let checked = &value == selected;
                    let choice = Some(value);
                    let choose = choose.clone();
                    let row = div();
                    #[cfg(feature = "drive")]
                    let row = row.child(mark(format!("{id}-{index}").into(), label.clone().into()));
                    row.id((id, index))
                        .debug_selector(|| format!("{id}-{index}"))
                        .flex_none()
                        .h(px(26.0))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::accent()))
                        .child(div().w(px(14.0)).child(if checked { "✓" } else { "" }))
                        .child(div().flex_1().truncate().child(label))
                        .on_click(move |_, window, cx| choose(&choice, window, cx))
                }),
        );
    root.child(gpui::deferred(backdrop).priority(1))
        .child(gpui::deferred(gpui::anchored().snap_to_window().child(list)).priority(2))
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

/// Whether a press asks for the menu of what is there: the right button, two
/// fingers on a trackpad, or a click with Control.
pub fn wants_menu(event: &MouseDownEvent) -> bool {
    match event.button {
        MouseButton::Right => true,
        MouseButton::Left => event.modifiers == gpui::Modifiers::control(),
        _ => false,
    }
}

/// A menu above scrolling content. An outside press just dismisses it.
pub fn popup_at(
    at: Point<Pixels>,
    menu: impl IntoElement,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    use gpui::{anchored, deferred};
    let backdrop = anchored()
        .position(point(px(0.), px(0.)))
        .child(div().occlude().size(px(10_000.)).on_any_mouse_down(dismiss));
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

/// A narrow panel for checking shared controls without opening an audio device.
#[cfg(feature = "capture")]
pub fn capture_controls(args: &crate::args::Args) -> std::process::ExitCode {
    use crate::text_field::TextField;
    use std::process::ExitCode;
    struct Panel(gpui::Entity<TextField>, gpui::Entity<TextField>);
    impl Render for Panel {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .text_sm()
                .bg(theme::panel())
                .text_color(theme::text())
                .child(self.0.clone())
                .child(self.1.clone())
                .child(popup(
                    "input",
                    vec![(1, "Studio Keyboard".into())],
                    &1,
                    false,
                    |_, _, _| {},
                ))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(toggle("play", "Play", true))
                        .child(button("stop", "Stop")),
                )
        }
    }
    let Some((path, _)) = args.capture.as_ref().filter(|_| args.mute) else {
        eprintln!("Use --mute --show controls --capture PATH 0.");
        return ExitCode::FAILURE;
    };
    let mut cx = gpui::HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        std::sync::Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let result = cx
        .open_window(size(px(224.), px(148.)), |_, cx| {
            let search = cx.new(|cx| TextField::new("Search", cx));
            let name =
                cx.new(|cx| TextField::with_value("Studio Piano — 青苔工作室 Take 12".into(), cx));
            cx.new(|_| Panel(search, name))
        })
        .and_then(|window| {
            cx.update_window(window.into(), |_, w, cx| {
                w.draw(cx).clear(cx);
                w.render_to_image()
            })?
        })
        .and_then(|image| Ok(image.save(path)?));
    if let Err(error) = result {
        eprintln!("Cannot save controls. {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
