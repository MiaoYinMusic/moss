//! A row of buttons for the pages of a window, or of a part of it. The light behind the one that
//! is open slides to the next.

use super::{Frame, look, placed};
use crate::effect_panel::{Panel, instrument::named};
use crate::widgets::{glide_to, parameters::centered, words::Text};
use gpui::{
    App, Context, Div, MouseButton, Role, SharedString, Stateful, Window, div, prelude::*, px, rgb,
    rgba,
};
use std::rc::Rc;

/// The names of the pages, and which of them is open.
pub(in crate::effect_panel) struct Pages<'a> {
    /// What one chooses here, such as a lane. It is also the key of the stop for Tab.
    pub name: Text,
    pub names: Vec<SharedString>,
    pub chosen: usize,
    /// Those with a dot behind their name, because something is on them.
    pub dots: &'a [usize],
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
    let view = cx.weak_entity();
    let choose = Rc::new(move |page, cx: &mut App| {
        view.update(cx, |panel, cx| choose(panel, page, cx)).ok();
    });
    let key = row.name.0;
    let pages = row.names.into_iter().enumerate().map(|(n, name)| {
        let is_open = n == chosen;
        let dot = div().flex_none().size(px(4.)).rounded_full();
        let dot = dot.bg(look::signal(on, look::GREEN));
        let ink = if is_open {
            look::signal(on, look::LIT)
        } else {
            rgb(look::INK).into()
        };
        let face = centered()
            .rounded(px(5.))
            .gap(px(5.))
            .cursor_pointer()
            .text_color(ink)
            .child(div().min_w_0().truncate().child(name.clone()))
            .children(row.dots.contains(&n).then_some(dot));
        let open = choose.clone();
        let page = named(face, format!("{key}-{n}"), name)
            .role(Role::Tab)
            .aria_selected(is_open)
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                open(n, cx);
            });
        let page = if is_open {
            let go = choose.clone();
            params.stop(page, key, cx).on_key_down(move |e, _, cx| {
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
        placed((n as f32 * width, 0., width, frame.3)).child(page)
    });
    let light = Light {
        page: chosen,
        size: (width, frame.3),
        color: if on { look::LIT_FIELD } else { 0x494e50 },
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

#[derive(IntoElement)]
struct Light {
    page: usize,
    size: (f32, f32),
    color: u32,
}

impl RenderOnce for Light {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let (width, height) = self.size;
        let page = glide_to("light", self.page as f32, 0.1 / width, false, w, cx);
        placed((page * width, 0., width, height))
            .debug_selector(|| "page-light".into())
            .rounded(px(5.))
            .bg(rgb(self.color))
    }
}
