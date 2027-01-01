//! Small widgets shared by the parts of the window.

pub mod editor_paint;
pub mod envelope;
mod held_keys;
pub mod icons;
pub mod interface_size;
mod menu_keys;
pub mod parameters;
pub mod text_field;
pub mod theme;
pub mod words;

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::OnceLock;

use gpui::{
    AnyView, App, Bounds, Canvas, CursorStyle, Div, Focusable, Font, FontFallbacks, FontFeatures,
    FontWeight, HitboxBehavior, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, ScrollHandle, SharedString, Stateful, Svg, Window, canvas, div, fill, point,
    prelude::*, px, rgb, rgba, size,
};

pub use crate::held_keys::{Repeats, is_held};
use crate::icons::{Icon, icon};
pub use crate::menu_keys::{MenuKey, MenuKeys};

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

/// Windows handles these keys when the window lets them through.
pub fn is_window_system_key(key: &gpui::Keystroke) -> bool {
    cfg!(windows)
        && key.modifiers == gpui::Modifiers::alt()
        && matches!(key.key.as_str(), "f4" | "space")
}

/// This key ends here, unless Windows itself does something with it.
pub fn keep_key(key: &gpui::Keystroke, cx: &mut gpui::App) {
    if !is_window_system_key(key) {
        cx.stop_propagation();
    }
}

/// A small round button that closes something.
pub fn close(id: &'static str) -> Stateful<Div> {
    icon_button(id, crate::t!("Close"), Icon::Close, false)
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
    menu_button_with_label(id, label.clone(), label, is_open)
}

/// A menu button whose label has its own text styling.
pub fn menu_button_with_label(
    id: &'static str,
    label: SharedString,
    text: impl IntoElement,
    is_open: bool,
) -> Stateful<Div> {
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
        .child(text)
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
        .child(div().min_w_0().truncate().child(label.clone()));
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

pub fn frame(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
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
    id: impl Into<SharedString>,
    value: f32,
    window: &mut Window,
    cx: &mut App,
    on_change: impl Fn(f32, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    slider_with(id, value, None, window, cx, on_change)
}

/// A volume has a wide groove, which shows its `levels`.
pub fn slider_with(
    id: impl Into<SharedString>,
    value: f32,
    levels: Option<[f32; 2]>,
    window: &mut Window,
    cx: &mut App,
    on_change: impl Fn(f32, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let id: SharedString = id.into();
    let is_dragged = window.use_keyed_state(id.clone(), cx, |_, _| false);
    #[cfg(feature = "drive")]
    let mark = id.clone();
    let value_at = |x: Pixels, bounds: Bounds<Pixels>| {
        let usable = bounds.size.width - px(KNOB_WIDTH);
        ((x - bounds.left() - px(KNOB_WIDTH / 2.0)) / usable).clamp(0.0, 1.0)
    };
    let drawing = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _cx| {
            #[cfg(feature = "drive")]
            note(mark.clone(), "".into(), bounds, window, _cx);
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
                paint_level_groove(groove, levels, at, theme::handle(), window);
            } else {
                for (width, color) in [
                    (bounds.size.width, theme::lcd()),
                    (at.x - bounds.left(), theme::text_dim()),
                ] {
                    let left = point(bounds.left(), middle - px(1.5));
                    let groove = fill(Bounds::new(left, size(width, px(3.0))), color);
                    window.paint_quad(groove.corner_radii(px(1.5)));
                }
                paint_knob(at, KNOB_WIDTH - 2.0, theme::handle(), window);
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
        .debug_selector(|| id.to_string())
        .flex_none()
        .w(px(SLIDER_WIDTH))
        .h(px(20.0))
        .child(drawing)
}

/// The groove of a volume that lies on its side, with the levels in it and its
/// handle at `knob` in this `color`.
pub fn paint_level_groove(
    groove: Bounds<Pixels>,
    levels: [f32; 2],
    knob: Point<Pixels>,
    color: Hsla,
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
    paint_knob(knob, f32::from(height) - 2.0, color, window);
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
fn paint_knob(at: Point<Pixels>, width: f32, color: Hsla, window: &mut Window) {
    let around = |width: f32| Bounds::centered_at(at, size(px(width), px(width)));
    let shade = fill(around(width + 2.0), theme::lcd().opacity(0.6));
    window.paint_quad(shade.corner_radii(px(width / 2.0 + 1.0)));
    let knob = fill(around(width), color);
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

/// Shows beside something that scrolls how much there is and where one is, and can be dragged.
/// macOS can hide its own, so this one stays.
#[derive(Clone, Default)]
pub struct Rail {
    /// Where the pointer holds the thumb.
    grip: Rc<Cell<Option<Pixels>>>,
}

impl Rail {
    /// At the right edge of a parent that is `relative` and as high as what scrolls. Must come
    /// behind that, which only knows its size once it is laid out.
    pub fn draw(&self, scroll: &ScrollHandle) -> Div {
        let shown = scroll.clone();
        let drawing = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let Some(thumb) = thumb(&shown) else { return };
                let mut place = bounds;
                (place.origin.y, place.size.height) = (thumb.start, thumb.end - thumb.start);
                window.paint_quad(fill(bounds, rgba(0x10111299)).corner_radii(px(2.5)));
                window.paint_quad(fill(place, rgb(0x787c7e)).corner_radii(px(4.0)));
            },
        );
        let press = (self.clone(), scroll.clone());
        let held = press.clone();
        let track = pointer_tracker(move |position, window, _| {
            let (rail, scroll) = &held;
            if rail.grip.get().is_none() {
                return;
            }
            match position {
                Some(position) => rail.drag(position.y, scroll),
                None => rail.grip.set(None),
            }
            window.refresh();
        });
        div()
            .debug_selector(|| "rail".into())
            .absolute()
            .top_0()
            .right_0()
            .w(px(5.0))
            .h_full()
            .on_mouse_down(MouseButton::Left, move |event, window, _| {
                let (rail, scroll) = &press;
                rail.drag(event.position.y, scroll);
                window.refresh();
            })
            .child(drawing.size_full())
            .child(track)
    }

    fn drag(&self, y: Pixels, scroll: &ScrollHandle) {
        let Some(thumb) = thumb(scroll) else { return };
        let height = thumb.end - thumb.start;
        // A press beside the thumb brings its middle there.
        let grip = self.grip.get().unwrap_or(match thumb.contains(&y) {
            true => y - thumb.start,
            false => height / 2.0,
        });
        self.grip.set(Some(grip));
        let area = scroll.bounds();
        let done = (y - grip - area.top()) / (area.size.height - height);
        let y = -scroll.max_offset().y * done.clamp(0.0, 1.0);
        scroll.set_offset(point(scroll.offset().x, y));
    }
}

/// From where to where the thumb of a [`Rail`] goes. `None` if everything is in view.
pub fn thumb(scroll: &ScrollHandle) -> Option<Range<Pixels>> {
    let area = scroll.bounds();
    let (hidden, offset) = (scroll.max_offset().y, scroll.offset().y);
    let place = place_of_thumb(area.size.height, hidden, -offset)?;
    Some(area.top() + place.start..area.top() + place.end)
}

/// Out of `hidden`, `above` has gone out of view at the upper edge.
fn place_of_thumb(room: Pixels, hidden: Pixels, above: Pixels) -> Option<Range<Pixels>> {
    /// Shorter, it would be hard to take hold of.
    const LEAST: Pixels = px(24.0);
    // Less than a point is not worth a thumb, and in so little room it could not move.
    if hidden < px(1.0) || room <= LEAST {
        return None;
    }
    let height = (room * (room / (room + hidden))).max(LEAST);
    let top = (room - height) * (above / hidden).clamp(0.0, 1.0);
    Some(top..top + height)
}

/// Listens until the next frame.
fn follow_pointer(
    window: &mut Window,
    on_change: impl Fn(Option<Point<Pixels>>, &mut Window, &mut App) + 'static,
) {
    follow_drag(window, move |event, w, cx| {
        on_change(event.map(|e| e.position), w, cx)
    });
}

/// The same with the whole event, such as its modifiers. Call it while something is painted.
pub fn follow_drag(
    window: &mut Window,
    on_change: impl Fn(Option<&MouseMoveEvent>, &mut Window, &mut App) + 'static,
) {
    let on_change = std::rc::Rc::new(on_change);
    let on_release = on_change.clone();
    let moved = move |event: Option<&_>, w: &mut Window, cx: &mut App| on_change(event, w, cx);
    follow_hand(window, moved, move |_, w, cx| on_release(None, w, cx));
}

/// The same for somebody who also wants to know where the release was. `on_move` gets `None` if
/// nobody has seen it.
pub fn follow_hand(
    window: &mut Window,
    on_move: impl Fn(Option<&MouseMoveEvent>, &mut Window, &mut App) + 'static,
    on_release: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static,
) {
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase.capture() {
            // Without a button, the release happened where nobody saw it.
            let is_down = event.pressed_button == Some(MouseButton::Left);
            on_move(is_down.then_some(event), window, cx);
        }
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase.capture() && event.button == MouseButton::Left {
            on_release(event, window, cx);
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
            toggle(label, words::text("", label), value == selected)
                .min_w(px(92.0))
                .on_click(move |_, window, cx| choose(&value, window, cx))
        }))
}

/// None toggles the list. A selection returns its value, even for duplicate labels.
/// With `keys` the list also shows what the arrow keys have marked.
pub fn popup<T: PartialEq + 'static>(
    id: &'static str,
    choices: Vec<(T, String)>,
    selected: &T,
    open: bool,
    keys: Option<&MenuKeys>,
    choose: impl Fn(&Option<T>, &mut Window, &mut App) + 'static,
) -> Div {
    let choose = std::rc::Rc::new(choose);
    let toggle_list = choose.clone();
    let label = choices.iter().find(|(v, _)| v == selected).map_or_else(
        || crate::t!("Unavailable").to_owned(),
        |(_, label)| label.clone(),
    );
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
    root.children(popup_list(id, px(332.0), choices, selected, keys, choose))
}

/// The open list of a [`popup`], and what notices a press beside it.
pub fn popup_list<T: PartialEq + 'static>(
    id: &'static str,
    width: Pixels,
    choices: Vec<(T, String)>,
    selected: &T,
    keys: Option<&MenuKeys>,
    choose: std::rc::Rc<impl Fn(&Option<T>, &mut Window, &mut App) + 'static>,
) -> [gpui::Deferred; 2] {
    const ROW: f32 = 26.0;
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
        .debug_selector(|| format!("{id}-choices"))
        .occlude()
        .py_1()
        .w(width)
        // The border, the space above and seven rows and a half, so that one sees where
        // there are more.
        .max_h(px(2.0 + 4.0 + 7.5 * ROW))
        .overflow_y_scroll()
        .when_some(keys, |list, keys| list.track_scroll(&keys.scroll))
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
                    let row = row
                        .id((id, index))
                        .debug_selector(|| format!("{id}-{index}"))
                        .flex_none()
                        .h(px(ROW))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::accent_soft()))
                        .child(check(checked))
                        .child(div().flex_1().truncate().child(label))
                        .on_click(move |_, window, cx| choose(&choice, window, cx));
                    match keys {
                        Some(keys) => keys.line(index, row),
                        None => row,
                    }
                }),
        );
    [
        gpui::deferred(backdrop).priority(1),
        gpui::deferred(gpui::anchored().snap_to_window().child(list)).priority(2),
    ]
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
        let give_back = move |window: &mut Window, cx: &mut App| match &previous {
            Some(previous) => previous.focus(window, cx),
            None => window.blur(cx),
        };
        let field = cx.new(|cx| TextField::with_value(value, cx));
        let focus = field.focus_handle(cx);
        focus.focus(window, cx);
        let when_left = give_back.clone();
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
            give_back(window, cx);
            cx.notify();
        });
        let blur = cx.on_blur(&focus.clone(), window, move |this, window, cx| {
            close(this);
            // The window is not in front any more, and nothing else has the focus.
            if focus.is_focused(window) {
                when_left(window, cx);
            }
            cx.notify();
        });
        cx.notify();
        Self {
            field,
            _subscriptions: [events, blur],
        }
    }
}

/// Whether a press asks for the menu. On a Mac, Control-click does too.
pub fn wants_menu(event: &MouseDownEvent) -> bool {
    match event.button {
        MouseButton::Right => true,
        MouseButton::Left => {
            cfg!(target_os = "macos") && event.modifiers == gpui::Modifiers::control()
        }
        _ => false,
    }
}

/// A click or an area can add to a selection with Shift, or with Ctrl off the Mac.
pub fn adds_to_selection(m: gpui::Modifiers) -> bool {
    m.shift || cfg!(not(target_os = "macos")) && m.control
}

/// Ctrl that went down before the mouse button. Off the Mac it selects or draws, so it means finer
/// steps for the drag only after it has come up and gone down again.
#[derive(Clone, Copy, Debug, Default)]
pub struct CtrlOfPress {
    was_down: bool,
    is_still_down: bool,
}

impl CtrlOfPress {
    pub fn new(press: gpui::Modifiers) -> Self {
        let is_down = cfg!(not(target_os = "macos")) && press.control;
        Self {
            was_down: is_down,
            is_still_down: is_down,
        }
    }

    /// What the keys that are down now mean for the drag. This also has to hear of the keys that
    /// change while the pointer stands still.
    pub fn leave_out(&mut self, mut now: gpui::Modifiers) -> gpui::Modifiers {
        self.is_still_down &= now.control;
        now.control &= !self.is_still_down;
        now
    }

    /// See [`adds_to_selection`]. `m` is what the drag was told, without this Ctrl.
    pub fn adds_to_selection(self, m: gpui::Modifiers) -> bool {
        self.was_down || adds_to_selection(m)
    }
}

/// For the place of a press, whose Ctrl does not ask for finer steps. See [`CtrlOfPress`].
pub fn without_ctrl_of_press(m: gpui::Modifiers) -> gpui::Modifiers {
    CtrlOfPress::new(m).leave_out(m)
}

/// A Control-click can have opened a menu already on the Mac.
pub fn is_primary_click(m: gpui::Modifiers) -> bool {
    cfg!(not(target_os = "macos")) || !m.control
}

/// Whether a press is the second of a double-click that deletes what is under it. With Ctrl off the
/// Mac, each click only selects it or takes it out again, however fast.
pub fn deletes_with_double_click(event: &MouseDownEvent) -> bool {
    event.click_count == 2 && (cfg!(target_os = "macos") || !event.modifiers.control)
}

/// The wheel zooms with Ctrl on a PC and with Control and Option on the Mac.
pub fn wheel_zooms(m: gpui::Modifiers) -> bool {
    m.control && (cfg!(not(target_os = "macos")) || m.alt)
}

/// GPUI puts a Shift-wheel delta on the horizontal axis on Windows and Linux.
pub fn vertical_wheel(delta: Point<Pixels>, m: gpui::Modifiers) -> Pixels {
    if cfg!(not(target_os = "macos")) && m.shift && delta.y == px(0.) {
        delta.x
    } else {
        delta.y
    }
}

/// How far this turn of the wheel zooms. One notch of a mouse is three lines on a PC. With lines as
/// high as for scrolling, each would nearly double the size.
pub fn wheel_zoom(e: &gpui::ScrollEvent) -> f32 {
    let line = if cfg!(target_os = "macos") { 20. } else { 7. };
    let way = vertical_wheel(e.delta.pixel_delta(px(line)), e.modifiers).into();
    if cfg!(target_os = "macos") {
        return way;
    }
    // Windows can be set to a whole page for each notch, which arrives as four billion lines.
    way.clamp(-70., 70.)
}

/// The rectangle that a drag from `a` to `b` draws.
pub fn area_between(a: Point<Pixels>, b: Point<Pixels>) -> Bounds<Pixels> {
    Bounds::from_corners(a.min(&b), a.max(&b))
}

/// Such a rectangle as one sees it, also if it is flat. The edge can be seen over bright notes
/// and waveforms.
pub fn drawn_area(mut area: Bounds<Pixels>) -> gpui::PaintQuad {
    area.size = area.size.max(&size(px(1.0), px(1.0)));
    gpui::fill(area, theme::text().opacity(0.16))
        .border_widths(px(1.0))
        .border_color(theme::text().opacity(0.5))
}

/// The Zoom tool is there while ⌃⌥ are held, as in Logic.
pub fn has_zoom_tool(modifiers: gpui::Modifiers) -> bool {
    let keys = gpui::Modifiers {
        control: true,
        alt: true,
        ..Default::default()
    };
    modifiers == keys
}

/// Whether a press is one of the Zoom tool. Ask before [`wants_menu`].
pub fn wants_zoom(event: &MouseDownEvent) -> bool {
    match event.button {
        MouseButton::Left => has_zoom_tool(event.modifiers),
        // On the Mac GPUI makes a press with ⌃ one of the right button, without the ⌃. So
        // the right button itself has this tool with ⌥, too.
        MouseButton::Right => event.modifiers == gpui::Modifiers::alt(),
        _ => false,
    }
}

/// With the Zoom tool, an area with a side shorter than this does not zoom in that
/// direction. If both sides are, it was a click.
pub const MIN_ZOOM_AREA: Pixels = px(10.0);

/// A menu above scrolling content. An outside press just dismisses it.
pub fn popup_at(
    at: Point<Pixels>,
    menu: impl IntoElement,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    popup_in(gpui::anchored().position(at), menu, dismiss)
}

/// The same where the element is laid out, which can move while the menu is open.
pub fn popup_here(
    menu: impl IntoElement,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    popup_in(gpui::anchored(), menu, dismiss)
}

fn popup_in(
    place: gpui::Anchored,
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
        .child(deferred(place.snap_to_window().child(menu)).priority(2))
}

/// The font of every window, and of whatever GPUI draws outside of its window's outermost element,
/// such as a tip. With Japanese in the list of a Mac, macOS takes some letters of a Chinese word
/// from a Japanese font, so a language names its own.
pub fn font() -> Font {
    static FONT: OnceLock<Font> = OnceLock::new();
    let with_fallbacks = || {
        let names = words::fonts().iter().map(|name| (*name).to_owned());
        let is_needed = cfg!(target_os = "macos") && names.len() > 0;
        Font {
            fallbacks: is_needed.then(|| FontFallbacks::from_fonts(names.collect())),
            ..Font::default()
        }
    };
    FONT.get_or_init(with_fallbacks).clone()
}

pub struct Tip(pub String);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        // GPUI puts a tip right at the pointer, where it covers the next button.
        div().font(font()).pt(px(20.0)).child(
            div()
                .debug_selector(|| self.0.clone())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn only_the_right_button_asks_for_a_context_menu() {
        let mut event = MouseDownEvent {
            button: MouseButton::Left,
            modifiers: gpui::Modifiers::control(),
            ..Default::default()
        };
        assert!(!wants_menu(&event));
        assert!(is_primary_click(event.modifiers));
        for modifiers in [gpui::Modifiers::none(), event.modifiers] {
            event.button = MouseButton::Right;
            event.modifiers = modifiers;
            assert!(wants_menu(&event));
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_notch_of_the_wheel_zooms_by_about_a_quarter() {
        let notch = gpui::ScrollEvent {
            delta: gpui::ScrollDelta::Lines(point(0., 3.)),
            modifiers: gpui::Modifiers::control(),
            ..Default::default()
        };
        assert!(wheel_zooms(notch.modifiers));
        assert_eq!(wheel_zoom(&notch), 21.);
        assert!((1.2..1.3).contains(&(wheel_zoom(&notch) * 0.01).exp()));
        let page = gpui::ScrollEvent {
            delta: gpui::ScrollDelta::Lines(point(0., -(u32::MAX as f32))),
            ..notch
        };
        assert!((0.4..0.6).contains(&(wheel_zoom(&page) * 0.01).exp()));
    }

    #[test]
    fn control_and_option_mean_the_zoom_tool_also_as_gpui_sends_them_on_the_mac() {
        use gpui::Modifiers;
        let press = |button, keys: &'static str| MouseDownEvent {
            button,
            modifiers: gpui::Keystroke::parse(keys).unwrap().modifiers,
            ..Default::default()
        };
        for (button, keys, zooms) in [
            (MouseButton::Left, "ctrl-alt-x", true),
            (MouseButton::Right, "alt-x", true),
            // These bend a line, open a menu, copy or switch Autopunch.
            (MouseButton::Right, "alt-shift-x", false),
            (MouseButton::Right, "shift-x", false),
            (MouseButton::Right, "x", false),
            (MouseButton::Left, "ctrl-x", false),
            (MouseButton::Left, "alt-x", false),
            (MouseButton::Left, "alt-cmd-x", false),
            (MouseButton::Middle, "ctrl-alt-x", false),
        ] {
            assert_eq!(wants_zoom(&press(button, keys)), zooms, "{button:?} {keys}");
        }
        assert!(!has_zoom_tool(Modifiers::alt()));
    }

    #[test]
    fn the_thumb_is_as_long_as_what_is_in_view() {
        let place = |all: f32, above: f32| place_of_thumb(px(250.0), px(all - 250.0), px(above));
        assert_eq!(place(1000.0, 0.0), Some(px(0.0)..px(62.5)));
        assert_eq!(place(1000.0, 375.0), Some(px(93.75)..px(156.25)));
        assert_eq!(place(1000.0, 750.0), Some(px(187.5)..px(250.0)));
        // Long enough to take hold of, and it still ends at the lower edge.
        assert_eq!(place(100_000.0, 99_750.0), Some(px(226.0)..px(250.0)));
        assert_eq!(place(250.0, 0.0), None);
        assert_eq!(place(250.4, 0.0), None);
        assert_eq!(place_of_thumb(px(20.0), px(300.0), px(0.0)), None);
    }

    struct Menu;

    impl Render for Menu {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let row = menu_row("row", "A line that is much wider than its button", false);
            let button = div().relative().size(px(22.0));
            div()
                .pl(px(600.0))
                .child(button.child(menu_below([row], |_, _, _| {})))
        }
    }

    #[gpui::test]
    fn a_menu_is_as_wide_as_its_lines(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Menu);
        cx.simulate_resize(size(px(800.0), px(200.0)));
        let row = cx.debug_bounds("row").unwrap();
        assert!(row.size.width > px(250.0), "{row:?}");
    }
}
