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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::family::stand::open_window;
    use crate::effect_panel::family::tests::{key, page_key};
    use crate::effect_panel::tests::{click, name_in_focus};
    use crate::effect_panel::{Face, Panels, drums::DRUMS, sampler::SAMPLER};
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use moss_project_session::Instrument;
    use std::time::Duration;

    fn open(cx: &mut TestAppContext) -> (Entity<Panels>, &mut VisualTestContext) {
        let (panels, cx) = open_window(cx, Face::Instrument(Instrument::Drums), &DRUMS);
        cx.update(|w, cx| {
            cx.set_reduce_motion(false);
            w.activate_window();
        });
        cx.run_until_parked();
        (panels, cx)
    }

    /// Where the light is after this many milliseconds, and whether it needs another frame.
    fn later(cx: &mut VisualTestContext, millis: u64) -> (Rect, usize) {
        cx.executor().advance_clock(Duration::from_millis(millis));
        let wanted = cx.update(|w, cx| w.simulate_next_frame(cx));
        cx.run_until_parked();
        (cx.debug_bounds("page-light").unwrap(), wanted)
    }

    #[gpui::test]
    fn the_light_behind_a_page_slides_once_and_then_rests(cx: &mut TestAppContext) {
        let (_, cx) = open(cx);
        let [first, last] = ["View-0", "View-1"].map(|id| cx.debug_bounds(id).unwrap());
        assert_eq!(
            later(cx, 100),
            (first, 0),
            "it does not move when it appears"
        );
        click(cx, "View-1");
        let mut places = vec![first.left()];
        while let (light, 1..) = later(cx, 16) {
            places.push(light.left());
        }
        assert!(places.is_sorted() && (15..30).contains(&places.len()));
        assert!(places[5] > first.left() && places[5] < last.left());
        assert_eq!(later(cx, 1000), (last, 0));
    }

    #[gpui::test]
    fn with_reduce_motion_the_light_comes_and_goes_where_it_is(cx: &mut TestAppContext) {
        let (_, cx) = open(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        let pages = ["View-0", "View-1"].map(|id| cx.debug_bounds(id).unwrap());
        let mut way_to = |page: &'static str| {
            click(cx, page);
            let mut places = Vec::new();
            loop {
                let (light, wanted) = later(cx, 16);
                places.push(pages.iter().position(|page| *page == light).unwrap());
                if wanted == 0 {
                    return places;
                }
            }
        };
        // Of two, the one of the last page is drawn above the other.
        assert!(way_to("View-1").iter().all(|&page| page == 1));
        let back = way_to("View-0");
        assert!(back.starts_with(&[1]) && back.ends_with(&[0]), "{back:?}");
    }

    #[gpui::test]
    fn left_and_right_go_round_the_pages_from_one_stop(cx: &mut TestAppContext) {
        // Three pages, because with two both keys go to the same one.
        let sampler = Face::Instrument(Instrument::Sampler);
        let (panels, cx) = open_window(cx, sampler, &SAMPLER);
        cx.update(|w, _| w.activate_window());
        cx.run_until_parked();
        for _ in 0..20 {
            assert!(page_key(cx, &panels, &key("tab")));
            if name_in_focus(cx) == "Sample" {
                break;
            }
        }
        assert_eq!(name_in_focus(cx), "Sample");
        for (press, page) in [
            ("right", "Mapping"),
            ("left", "Sample"),
            ("left", "Modulation"),
            ("right", "Sample"),
        ] {
            cx.simulate_keystrokes(press);
            assert_eq!(name_in_focus(cx), page, "{press}");
        }
        for press in ["alt-right", "shift-right"] {
            cx.simulate_keystrokes(press);
            assert_eq!(name_in_focus(cx), "Sample", "{press}");
        }
        assert!(page_key(cx, &panels, &key("tab")));
        let next = name_in_focus(cx);
        assert!(!["Sample", "Mapping", "Modulation"].contains(&next.as_str()));
    }
}
