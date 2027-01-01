//! A row of buttons for the pages of a window, or of a part of it. The light behind the one that
//! is open slides to the next.

use super::{Frame, look, placed};
use crate::effect_panel::family::live::bounds;
use crate::effect_panel::hands::Row;
use crate::effect_panel::{Panel, Rect, instrument::named};
use crate::widgets::icons::{Icon, icon};
use crate::widgets::{glide, light_at, parameters::centered, words::Text};
use gpui::{
    App, Context, Div, Hsla, MouseButton, Role, SharedString, Stateful, Window, div, prelude::*,
    px, rgb, rgba,
};
use std::rc::Rc;

/// The names of the pages, and which of them is open.
pub(in crate::effect_panel) struct Pages<'a> {
    /// What one chooses here, such as a lane. It is also the key of the stop for Tab.
    pub name: Text,
    pub names: Vec<SharedString>,
    /// Before the names, one for each, or none at all.
    pub signs: &'a [Icon],
    pub chosen: usize,
    /// Those with a dot behind their name, because something is on them.
    pub dots: &'a [usize],
    /// Those where somebody else has a number in the hand, if `Open::page` is not what is chosen
    /// here. Of its own pages the panel knows it.
    pub hands: &'a [usize],
}

/// All pages are one stop for Tab, where Left and Right go to the next one. `choose` gets its
/// place in `names`.
pub(in crate::effect_panel) fn pages(
    panel: &Panel,
    frame: Frame,
    row: Pages,
    choose: impl Fn(&mut Panel, usize, &mut Context<Panel>) + 'static,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let chosen = row.chosen;
    let count = row.names.len();
    let width = frame.2 / count as f32;
    let place = |n: usize| (n as f32 * width, 0., width, frame.3);
    let view = cx.weak_entity();
    let choose = Rc::new(move |page, cx: &mut App| {
        view.update(cx, |panel, cx| choose(panel, page, cx)).ok();
    });
    let key = row.name.0;
    let buttons = Row { key, chosen, count };
    let pages = row.names.into_iter().enumerate().map(|(n, name)| {
        let is_open = n == chosen;
        let dot = div().flex_none().size(px(4.)).rounded_full();
        let has_hand = panel.has_hand_on_page(buttons, n, cx) || row.hands.contains(&n);
        let dot = dot.bg(look::signal(on, look::GREEN));
        let face = centered()
            .rounded(px(5.))
            .gap(px(5.))
            .cursor_pointer()
            .text_color(name_color(is_open, on))
            .children((row.signs.get(n)).map(|&sign| icon(sign, 14., name_color(is_open, on))))
            .child(div().min_w_0().truncate().child(name.clone()))
            .children(row.dots.contains(&n).then_some(dot))
            .children(has_hand.then(look::hand_dot));
        let open = choose.clone();
        let page = look::say_hand(named(face, format!("{key}-{n}"), name), has_hand)
            .role(Role::Tab)
            .aria_selected(is_open)
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                open(n, cx);
            });
        let page = if is_open {
            let go = choose.clone();
            params
                .stop(page, key, cx)
                .key_context("PanelKeys PanelArrows")
                .on_key_down(move |e, _, cx| {
                    let next = match e.keystroke.key.as_str() {
                        "left" => n + count - 1,
                        "right" => n + 1,
                        _ => return,
                    };
                    if !e.keystroke.modifiers.modified() {
                        cx.stop_propagation();
                        go(next % count, cx);
                    }
                })
        } else {
            page.hover(|s| s.bg(rgba(0xffffff06)))
        };
        placed(place(n)).child(page)
    });
    let light = OpenLight {
        id: "page-light",
        places: (0..count).map(place).collect(),
        open: chosen,
        on,
    };
    placed(frame)
        .id(key)
        .role(Role::TabList)
        .aria_label(row.name.look_up())
        .rounded(px(5.))
        .bg(rgba(0xffffff0c))
        .text_size(px(11.))
        .child(light)
        .children(pages)
}

/// The name of a page or a part, on its light or without it.
pub(in crate::effect_panel) fn name_color(is_open: bool, on: bool) -> Hsla {
    match is_open {
        true => look::signal(on, 0xc3f69c),
        false => rgb(look::INK).into(),
    }
}

/// The light behind the name that is open. It slides to the next one. With Reduce Motion it comes
/// and goes where it is.
#[derive(IntoElement)]
pub(super) struct OpenLight {
    pub id: &'static str,
    /// Of all names.
    pub places: Vec<Frame>,
    pub open: usize,
    pub on: bool,
}

impl RenderOnce for OpenLight {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let places: Vec<_> = self.places.into_iter().map(bounds).collect();
        let parts = (0..places.len()).map(|n| glide((id, n), n == self.open, w, cx));
        let parts: Vec<_> = parts.collect();
        let lights: Vec<_> = if cx.reduce_motion() {
            let lights = places.into_iter().zip(parts);
            lights.filter(|(_, part)| *part > 0.).collect()
        } else {
            light_at(&places, &parts).into_iter().collect()
        };
        let color = look::lit_field(self.on);
        let light = |(at, part): (Rect, f32)| {
            let at = placed((
                at.left().into(),
                at.top().into(),
                at.size.width.into(),
                at.size.height.into(),
            ));
            at.debug_selector(|| id.into())
                .rounded(px(5.))
                .bg(rgb(color))
                .opacity(part)
        };
        div()
            .absolute()
            .inset_0()
            .children(lights.into_iter().map(light))
    }
}
