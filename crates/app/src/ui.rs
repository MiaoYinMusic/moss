//! Small widgets shared by the parts of the window.

use gpui::{
    AnyView, App, Bounds, Canvas, CursorStyle, Div, Focusable, FontFeatures, FontWeight,
    HitboxBehavior, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    SharedString, Stateful, Svg, Window, canvas, div, fill, point, prelude::*, px, size,
};

use crate::icons::{Icon, icon};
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
const KNOB_WIDTH: f32 = 14.0;

/// Everything in the control bar is this high.
pub const BAR_ITEM: f32 = 40.0;
/// How wide a button there is.
pub const BAR_BUTTON: f32 = 36.0;

pub fn button(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    toggle(id, label, false)
}

/// The button that goes on with what a dialog is for.
pub fn primary(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    toggle_in(theme::accent(), id, label, true).font_weight(FontWeight::MEDIUM)
}

/// A button that stays lit while `on`.
pub fn toggle(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on: bool,
) -> Stateful<Div> {
    toggle_in(theme::accent_soft(), id, label, on)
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
        .when(on, |button| button.text_color(theme::on(lit)))
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
}

/// How menus, dialogs and everything else that floats looks.
pub trait Floating: Styled {
    fn floating(self) -> Self {
        self.rounded_lg()
            .bg(theme::raised())
            .border_1()
            .border_color(theme::outline())
            .shadow_lg()
    }
}

impl<E: Styled> Floating for E {}

/// A small round button that closes something.
pub fn close(id: &'static str) -> Stateful<Div> {
    icon_button(id, "Close", Icon::Close, false)
        .w(px(22.0))
        .rounded_full()
}

/// Says what a control does. Those with an icon need it.
pub fn tip(text: impl Into<String>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

/// Holds what belongs together in the control bar.
pub fn capsule() -> Div {
    div()
        .flex_none()
        .h(px(BAR_ITEM))
        .px(px(3.0))
        .gap(px(1.0))
        .flex()
        .items_center()
        .rounded_full()
        .bg(theme::capsule())
        .border_1()
        .border_color(theme::divider())
}

/// A button in a capsule. `lit` is its colour if it is on.
pub fn bar_button(id: &'static str, label: &'static str, lit: Option<Hsla>) -> Stateful<Div> {
    let root = div();
    #[cfg(feature = "drive")]
    let root = root.child(mark(id.into(), label.into()));
    let _ = label;
    root.id(id)
        .debug_selector(|| id.to_owned())
        .flex_none()
        .w(px(BAR_BUTTON))
        .h(px(BAR_ITEM - 8.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .map(|button| match lit {
            Some(color) => button.bg(color).text_color(theme::on(color)),
            None => button.hover(|style| style.bg(theme::control_hover())),
        })
}

/// A button with words in a capsule.
pub fn bar_text(
    id: &'static str,
    label: impl Into<SharedString>,
    lit: Option<Hsla>,
) -> Stateful<Div> {
    let label = label.into();
    let root = div();
    #[cfg(feature = "drive")]
    let root = root.child(mark(id.into(), label.clone()));
    root.id(id)
        .debug_selector(|| id.to_owned())
        .flex_none()
        .h(px(BAR_ITEM - 8.0))
        .px(px(12.0))
        .gap(px(6.0))
        .flex()
        .items_center()
        .rounded_full()
        .whitespace_nowrap()
        .cursor_pointer()
        .map(|button| match lit {
            Some(color) => button.bg(color).text_color(theme::on(color)),
            None => button.hover(|style| style.bg(theme::control_hover())),
        })
        .child(label)
}

/// The same with an icon, which is `color` while it is off.
pub fn bar_icon(
    id: &'static str,
    label: &'static str,
    shape: Icon,
    color: Hsla,
    lit: Option<Hsla>,
) -> Stateful<Div> {
    let color = lit.map_or(color, theme::on);
    bar_button(id, label, lit).child(icon(shape, 18.0, color))
}

/// A small button with an icon in a toolbar.
pub fn icon_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    shape: Icon,
    on: bool,
) -> Stateful<Div> {
    let (_label, lit) = (label.into(), theme::accent_soft());
    let id: SharedString = id.into();
    let root = div();
    #[cfg(feature = "drive")]
    let root = root.child(mark(id.clone(), _label));
    let color = if on { theme::accent() } else { theme::text() };
    root.id(id.clone())
        .debug_selector(|| id.to_string())
        .flex_none()
        .w(px(28.0))
        .h(px(22.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .cursor_pointer()
        .when(on, |button| button.bg(lit))
        .when(!on, |button| {
            button.hover(|style| style.bg(theme::control_hover()))
        })
        .child(icon(shape, 16.0, color))
}

/// The row of tools above a part of the window.
pub fn toolbar() -> Div {
    div()
        .flex_none()
        .h(px(36.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .bg(theme::panel())
        .border_b_1()
        .border_color(theme::border())
}

/// The first row of a panel on the right.
pub fn panel_title(title: &'static str) -> Div {
    div()
        .flex_none()
        .h(px(36.0))
        .px_3()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
}

/// Holds what belongs together in a toolbar.
pub fn group() -> Div {
    div()
        .flex_none()
        .h(px(24.0))
        .p(px(1.0))
        .gap(px(1.0))
        .flex()
        .items_center()
        .rounded_md()
        .bg(theme::control())
}

/// A button in a group that opens a menu.
pub fn menu_button(
    id: &'static str,
    label: impl Into<SharedString>,
    is_open: bool,
) -> Stateful<Div> {
    let label = label.into();
    let button = div()
        .id(id)
        .debug_selector(|| id.to_owned())
        .relative()
        .h(px(22.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .rounded(px(5.0))
        .whitespace_nowrap()
        .cursor_pointer()
        .when(is_open, |button| button.bg(theme::control_hover()))
        .hover(|style| style.bg(theme::control_hover()))
        .child(label.clone())
        .child(chevron());
    findable(button, id, label)
}

/// One of the values in a menu of a toolbar.
pub fn menu_row(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    checked: bool,
) -> Stateful<Div> {
    let (id, label): (SharedString, SharedString) = (id.into(), label.into());
    let row = div()
        .id(id.clone())
        .debug_selector(|| id.to_string())
        .relative()
        .flex()
        .items_center()
        .gap_2()
        .h(px(24.0))
        .px_2()
        .rounded(px(5.0))
        .whitespace_nowrap()
        .hover(|s| s.bg(theme::accent_soft()))
        .cursor_pointer()
        .child(check(checked))
        .child(label.clone());
    findable(row, id, label)
}

/// The open list of a [`menu_button`], whose parent must be `relative`.
pub fn menu_below(
    rows: impl IntoIterator<Item = Stateful<Div>>,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    use gpui::{Anchor, anchored, deferred};
    let backdrop = anchored().position(point(px(0.0), px(0.0))).child(
        div()
            .occlude()
            .size(px(10_000.0))
            .on_any_mouse_down(dismiss),
    );
    let list = div()
        .min_w(px(128.0))
        .p_1()
        .floating()
        .occlude()
        .children(rows);
    let list = anchored().anchor(Anchor::TopRight).child(list);
    div()
        .absolute()
        .top(px(28.0))
        .right_0()
        .child(deferred(backdrop).priority(1))
        .child(deferred(list).priority(2))
}

/// The sign of a button that opens a menu.
pub fn chevron() -> Svg {
    icon(Icon::Chevron, 10.0, theme::text_dim())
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
        .px(px(10.0))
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
    slider_with(id, value, None, window, cx, on_change)
}

/// A volume has a wide groove, which shows its `levels`.
pub fn slider_with(
    id: &'static str,
    value: f32,
    levels: Option<[f32; 2]>,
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
            let usable = bounds.size.width - px(KNOB_WIDTH);
            let travel = usable * value.clamp(0.0, 1.0);
            let at = point(bounds.left() + px(KNOB_WIDTH / 2.0) + travel, middle);
            if let Some(levels) = levels {
                let height = px(KNOB_WIDTH + 2.0);
                let groove = Bounds::new(
                    point(bounds.left(), middle - height / 2.0),
                    size(bounds.size.width, height),
                );
                paint_level_groove(groove, levels, at, window);
            } else {
                for (width, color) in [
                    (bounds.size.width, theme::lcd()),
                    (at.x - bounds.left(), theme::text_dim()),
                ] {
                    let left = point(bounds.left(), middle - px(1.5));
                    let groove = fill(Bounds::new(left, size(width, px(3.0))), color);
                    window.paint_quad(groove.corner_radii(px(1.5)));
                }
                paint_knob(at, KNOB_WIDTH - 2.0, window);
            }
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

/// The groove of a volume that lies on its side, with the levels in it and its
/// handle at `knob`.
pub fn paint_level_groove(
    groove: Bounds<Pixels>,
    levels: [f32; 2],
    knob: Point<Pixels>,
    window: &mut Window,
) {
    let height = groove.size.height;
    window.paint_quad(fill(groove, theme::lcd()).corner_radii(height / 2.0));
    let inset = px(5.0);
    for (level, up) in levels.into_iter().zip([-1.0, 1.0]) {
        // From -60 to 0 dBFS.
        let filled = (1.0 + 20.0 * level.max(1e-6).log10() / 60.0).clamp(0.0, 1.0);
        let width = (groove.size.width - inset * 2.0) * filled;
        if width <= px(0.5) {
            continue;
        }
        let at = point(
            groove.left() + inset,
            groove.center().y + px(up * 1.5) - px(1.0),
        );
        let color = if level >= 1.0 {
            theme::alarm()
        } else {
            theme::accent()
        };
        window.paint_quad(fill(Bounds::new(at, size(width, px(2.0))), color));
    }
    paint_knob(knob, f32::from(height) - 2.0, window);
}

/// How far something is, from 0 to 1.
pub fn progress(done: f32) -> Div {
    let bar = || div().h(px(3.0)).rounded_full();
    bar()
        .bg(theme::control())
        .child(bar().w(gpui::relative(done)).bg(theme::accent()))
}

/// Digits that are all as wide, for numbers that change.
pub fn even_digits() -> FontFeatures {
    FontFeatures(std::sync::Arc::new(vec![("tnum".to_owned(), 1)]))
}

/// The round handle of a slider.
pub fn paint_knob(at: Point<Pixels>, width: f32, window: &mut Window) {
    let around = |width: f32| Bounds::centered_at(at, size(px(width), px(width)));
    let shade = fill(around(width + 2.0), theme::lcd().opacity(0.6));
    window.paint_quad(shade.corner_radii(px(width / 2.0 + 1.0)));
    let knob = fill(around(width), gpui::rgb(0xc9cdcf));
    window.paint_quad(knob.corner_radii(px(width / 2.0)));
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
                .when(checked, |mark| {
                    let color = theme::on(theme::accent());
                    mark.child(icon(Icon::Check, 12.0, color))
                }),
        )
}

/// The place of a tick in front of a line in a menu.
pub fn check(checked: bool) -> Div {
    div()
        .flex_none()
        .size(px(14.0))
        .flex()
        .items_center()
        .justify_center()
        .when(checked, |mark| {
            mark.child(icon(Icon::Check, 13.0, theme::accent()))
        })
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
        .child(chevron())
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
        .floating()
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
                        .hover(|s| s.bg(theme::accent_soft()))
                        .child(check(checked))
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
    _owner: gpui::Entity<()>,
    _subscriptions: [gpui::Subscription; 2],
}

impl Editor {
    pub fn keep_on_release<T: 'static>(
        field: &gpui::Entity<crate::text_field::TextField>,
        previous: &Option<gpui::FocusHandle>,
        missing: &'static str,
        window: &mut Window,
        cx: &mut gpui::Context<T>,
    ) {
        let field = field.clone();
        let previous = previous.clone();
        cx.on_release_in(window, move |_, window, cx| {
            if field.focus_handle(cx).is_focused(window)
                && let Some(Some(shell)) = window.root::<crate::shell::Shell>()
            {
                shell.update(cx, |shell, cx| {
                    shell.keep_field(field, previous, missing, window, cx)
                });
            }
        })
        .detach();
    }

    pub fn open<T: 'static>(
        missing: &'static str,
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
        // A strip, panel or inspector row can disappear with no blur event.
        // Only a field that still owns the keyboard needs a new home.
        let owner = cx.new(|cx| {
            Self::keep_on_release(&field, &previous, missing, window, cx);
        });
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
            _owner: owner,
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
        // GPUI puts a tip right at the pointer, where it covers the next button.
        div().pt(px(20.0)).child(
            div()
                .px_2()
                .py_1()
                .max_w(px(340.))
                .text_xs()
                .text_color(theme::text())
                .floating()
                .rounded_md()
                .child(self.0.clone()),
        )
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
                .text_size(px(13.0))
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
