//! What New Track and Create Track Stack are made of: the dialog, a card with its drawing,
//! and the fields below.

use gpui::{
    App, Bounds, BoxShadow, Canvas, Context, Div, Entity, FocusHandle, Focusable, FontWeight, Hsla,
    KeyDownEvent, PathBuilder, Pixels, SharedString, Stateful, Window, canvas, div, fill,
    linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba, size,
};
use moss_ui_kit::words::Text;

use crate::widgets::icons::{Icon, icon};
use crate::widgets::text_field::TextField;
use crate::widgets::{self, theme};

const LABEL: u32 = 0xc4c8c9;
const COLOURS: [Text; theme::TRACK_COLOURS] = [
    n!("Blue"),
    n!("Mint"),
    n!("Apricot"),
    n!("Purple"),
    n!("Cyan"),
    n!("Pink"),
    n!("Lime"),
    n!("Coral"),
];

// ---- the dialog ------------------------------------------------------------

/// Around a dialog, which has the keys as long as none of its fields has them.
pub fn dialog(focus: FocusHandle, content: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .occlude()
        .rounded(px(16.0))
        .border_1()
        .border_color(rgba(0xffffff2e))
        .bg(theme::raised())
        .shadow(vec![
            BoxShadow::new(px(0.0), px(0.0), rgba(0x00000099).into()).spread_radius(px(1.0)),
            BoxShadow::new(px(0.0), px(18.0), rgba(0x00000099).into()).blur_radius(px(48.0)),
            BoxShadow::new(px(0.0), px(5.0), rgba(0x00000044).into()).blur_radius(px(12.0)),
            upper_light(),
        ])
        .track_focus(&focus)
        .key_context("TextField")
        .child(
            content
                .flex()
                .flex_col()
                // A press beside a text field takes the keys from it.
                .on_any_mouse_down(move |_, window, cx| focus.focus(window, cx)),
        )
}

pub fn title(text: &'static str) -> Div {
    let title = div()
        .text_size(px(17.0))
        .font_weight(FontWeight(650.0))
        .child(text);
    (div().h(px(52.0)).px(px(20.0)).pt(px(1.0)))
        .flex()
        .items_center()
        .child(title)
}

/// For what the dialog has to say, and its buttons.
pub fn footer() -> Div {
    div()
        .h(px(56.0))
        .px(px(18.0))
        .flex()
        .items_center()
        .justify_end()
        .gap(px(9.0))
        .rounded_b(px(15.0))
        .border_t_1()
        .border_color(rgba(0xffffff19))
        .bg(theme::panel())
}

pub fn cancel_button() -> Stateful<Div> {
    widgets::button("cancel-track", t!("Cancel"))
        .h(px(29.0))
        .w(px(84.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(rgba(0xffffff0e))
        .bg(rgb(0x393d3f))
        .font_weight(FontWeight::MEDIUM)
}

pub fn create_button(id: &'static str) -> Stateful<Div> {
    let green = [rgb(0x9cd973), rgb(0x8cc860)];
    widgets::primary(id, t!("Create"))
        .h(px(29.0))
        .px(px(15.0))
        .gap(px(8.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(rgba(0xffffff0e))
        .bg(downwards(green))
        .font_weight(FontWeight::SEMIBOLD)
        .child(icon(Icon::Return, 14.0, theme::on(theme::accent())))
}

// ---- cards -----------------------------------------------------------------

/// The one that is chosen has a green edge.
pub fn card(id: &'static str, is_chosen: bool) -> Stateful<Div> {
    let surface = match is_chosen {
        true => [rgb(0x3e4143), rgb(0x36393b)],
        false => [rgb(0x35383a), rgb(0x2d3031)],
    };
    let edge = is_chosen.then(|| {
        div()
            .debug_selector(|| "chosen-card".into())
            .absolute()
            .inset(px(-2.0))
            .rounded(px(12.0))
            .border_2()
            .border_color(theme::accent())
    });
    div()
        .id(id)
        .debug_selector(|| id.into())
        .relative()
        .flex_1()
        .min_w_0()
        .p(px(11.0))
        .rounded(px(11.0))
        .border_1()
        // GPUI would draw it over the green edge.
        .border_color(rgba(if is_chosen { 0 } else { 0xffffff1f }))
        .bg(downwards(surface))
        .when(!is_chosen, |card| card.hover(|s| s.bg(rgb(0x3d4042))))
        .shadow(vec![
            BoxShadow::new(px(0.0), px(2.0), rgba(0x00000022).into()).blur_radius(px(3.0)),
            upper_light(),
        ])
        .cursor_pointer()
        .children(edge)
}

/// The name of a card, with the key that creates at once.
pub fn card_name(name: &'static str, key: &'static str, is_chosen: bool) -> Div {
    div()
        .mt(px(12.0))
        .h(px(19.0))
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .child(key_sign(key, is_chosen))
}

fn key_sign(key: &'static str, is_chosen: bool) -> Div {
    let (text, edge): (Hsla, Hsla) = match is_chosen {
        true => (rgb(0xafe182).into(), theme::accent().opacity(0.44)),
        false => (rgb(0xd4d8d9).into(), rgba(0xffffff26).into()),
    };
    div()
        .debug_selector(|| format!("key-{key}"))
        .flex_none()
        .w(px(20.0))
        .h(px(19.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .border_1()
        .border_color(edge)
        .bg(rgba(0xffffff08))
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(text)
        .child(key)
}

// ---- drawings --------------------------------------------------------------

/// A region of such a track. What is in it is drawn on a grid of this size.
pub fn region(
    colours: theme::TrackColors,
    grid: [f32; 2],
    paint: impl FnOnce(&mut Drawing, Hsla) + 'static,
) -> Div {
    const TITLE: f32 = 12.0;
    let [width, height] = grid;
    let line = Hsla::from(rgba(0xffffff1c));
    let picture = drawing(width, move |drawing| {
        drawing.paint_bars(height);
        paint(drawing, colours.wave);
    });
    div()
        .h(px(TITLE + height))
        .rounded(px(6.0))
        .bg(colours.body)
        .shadow(vec![
            BoxShadow::new(px(0.0), px(1.0), rgba(0x00000033).into()).blur_radius(px(2.0)),
        ])
        .child(
            div()
                .h(px(TITLE))
                .rounded_t(px(6.0))
                .bg(colours.title)
                .border_b_1()
                .border_color(line),
        )
        .child(picture.w_full().h(px(height)))
}

/// It gets as wide as its place, and is drawn as if that were `width`.
pub fn drawing(width: f32, paint: impl FnOnce(&mut Drawing) + 'static) -> Canvas<()> {
    let paint = move |bounds, (), window: &mut Window, _: &mut App| {
        paint(&mut Drawing {
            bounds,
            width,
            window,
        });
    };
    canvas(|_, _, _| (), paint)
}

pub struct Drawing<'a> {
    bounds: Bounds<Pixels>,
    width: f32,
    window: &'a mut Window,
}

impl Drawing<'_> {
    pub fn at(&self, x: f32, y: f32) -> gpui::Point<Pixels> {
        self.bounds.origin + point(self.bounds.size.width * (x / self.width), px(y))
    }

    pub fn block(&mut self, [x, y, width, height]: [f32; 4], radius: f32, colour: Hsla) {
        let bounds = Bounds::from_corners(self.at(x, y), self.at(x + width, y + height));
        self.window
            .paint_quad(fill(bounds, colour).corner_radii(px(radius)));
    }

    pub fn path(&mut self, path: PathBuilder, ink: Hsla) {
        // Fails only for a path without any length.
        if let Ok(path) = path.build() {
            self.window.paint_path(path, ink);
        }
    }

    fn paint_bars(&mut self, height: f32) {
        for bar in 1..4 {
            let at = self.at(self.width / 4.0 * bar as f32, 0.0);
            let line = Bounds::new(at, size(px(1.0), px(height)));
            let colour = rgba(0xffffff19);
            (self.window).paint_quad(fill(line - point(px(0.5), px(0.0)), colour));
        }
    }

    /// 38 by 48. `cap` is the middle of its cap below the upper edge, and `ticks` are
    /// where the marks on both sides begin and how wide they are.
    pub fn fader(
        &mut self,
        [x, y]: [f32; 2],
        cap: f32,
        ticks: [[f32; 2]; 2],
        [housing, slit]: [Hsla; 2],
        ink: Hsla,
    ) {
        self.block([x, y, 38.0, 48.0], 5.0, housing);
        self.block([x + 18.0, y + 5.0, 2.0, 38.0], 0.0, ink);
        for tick in 0..5 {
            for [left, width] in ticks {
                let y = y + 7.5 + 8.0 * tick as f32;
                self.block([x + left, y, width, 1.0], 0.0, ink.opacity(0.65));
            }
        }
        self.block([x + 8.0, y + cap - 5.5, 22.0, 11.0], 3.0, ink);
        self.block([x + 11.0, y + cap - 1.0, 16.0, 2.0], 0.0, slit);
    }
}

// ---- fields ----------------------------------------------------------------

/// The label in front of a field is as wide as this.
pub fn labelled(width: f32, label: &'static str, content: impl IntoElement) -> Div {
    let label = div()
        .flex_none()
        .w(px(width))
        .truncate()
        .text_size(px(12.0))
        .text_color(rgb(LABEL))
        .child(label);
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(label)
        .child(content)
}

/// Around a text field, which it gives the keys wherever it is pressed.
pub fn well(
    id: &'static str,
    field: &Entity<TextField>,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    let focus = field.focus_handle(cx);
    let edge = match focus.is_focused(window) {
        true => theme::accent(),
        false => gpui::transparent_black(),
    };
    let well = div()
        .id(id)
        .debug_selector(|| id.into())
        .relative()
        .flex_none()
        .min_w_0()
        .border_1()
        .border_color(edge)
        .bg(rgb(0x151718))
        .shadow(vec![
            BoxShadow::new(px(0.0), px(1.0), rgba(0x00000044).into())
                .blur_radius(px(2.0))
                .inset(),
            under_light(),
        ])
        .on_any_mouse_down(move |_, window, cx| {
            focus.focus(window, cx);
            cx.stop_propagation();
        })
        .child(field.clone());
    widgets::findable(well, id, field.read(cx).text().to_owned())
}

/// What somebody types there next replaces what is in it.
pub fn enter_field(field: &Entity<TextField>, window: &mut Window, cx: &mut App) {
    field.focus_handle(cx).focus(window, cx);
    field.update(cx, |field, cx| {
        let text = field.text().to_owned();
        field.set_value(text, true, cx);
    });
}

/// These keys are for the dialog, also while somebody types in this field.
pub fn ends_typing(event: &KeyDownEvent, field: &Entity<TextField>, cx: &App) -> bool {
    matches!(event.keystroke.key.as_str(), "enter" | "escape" | "tab")
        && !field.read(cx).is_composing()
}

/// For the color of a new track. With the first one Moss chooses it.
pub fn colour_dots<T: 'static>(
    chosen: Option<u32>,
    choose: fn(&mut T, Option<u32>, &mut Context<T>),
    cx: &Context<T>,
) -> Vec<Stateful<Div>> {
    let colours = (0..theme::TRACK_COLOURS).map(|index| Some(theme::person(index)));
    let all = [None].into_iter().chain(colours).enumerate();
    all.map(|(index, colour)| {
        colour_dot(index, colour, colour == chosen)
            .on_click(cx.listener(move |this, _, _, cx| choose(this, colour, cx)))
    })
    .collect()
}

fn colour_dot(index: usize, colour: Option<u32>, is_chosen: bool) -> Stateful<Div> {
    let id = SharedString::from(format!("new-color-{index}"));
    let name = match index.checked_sub(1) {
        None => t!("Automatic"),
        Some(index) => COLOURS[index].look_up(),
    };
    let sign = match colour {
        None => Some(icon(Icon::Reset, 14.0, theme::text())),
        Some(_) => is_chosen.then(|| icon(Icon::Check, 15.0, rgb(0x101212).into())),
    };
    let ring = div()
        .absolute()
        .inset(px(-3.5))
        .rounded_full()
        .border(px(1.5))
        .border_color(gpui::white())
        .when(!is_chosen, |ring| {
            ring.opacity(0.0)
                .group_hover(id.clone(), |ring| ring.opacity(1.0))
        });
    let button = div()
        .id(id.clone())
        .debug_selector(|| id.to_string())
        .group(id.clone())
        .relative()
        .flex_none()
        .size(px(18.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(rgba(0xffffff22))
        .bg(colour.map_or(theme::panel(), |colour| rgb(colour).into()))
        .shadow(vec![
            BoxShadow::new(px(0.0), px(0.0), rgba(0x00000066).into()).spread_radius(px(1.0)),
        ])
        .cursor_pointer()
        .tooltip(widgets::tip(name))
        .children(sign)
        .child(ring);
    widgets::findable(button, id, name)
}

// ---- light -----------------------------------------------------------------

/// A line along the lower edge of a field.
pub fn under_light() -> BoxShadow {
    BoxShadow::new(px(0.0), px(1.0), rgba(0xffffff12).into())
}

/// A line along the upper edge, below the border of 1.
fn upper_light() -> BoxShadow {
    BoxShadow::new(px(0.0), px(2.0), rgba(0xffffff08).into()).inset()
}

fn downwards(colours: [gpui::Rgba; 2]) -> gpui::Background {
    let [from, to] = colours;
    linear_gradient(
        180.0,
        linear_color_stop(from, 0.0),
        linear_color_stop(to, 1.0),
    )
}
