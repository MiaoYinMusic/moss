//! Handle parameter drags and typed values.

use super::*;
use crate::widgets::icons::{Icon, icon};
use gpui::FontWeight;
impl Panel {
    pub(super) fn side_chain(&self, cx: &Context<Self>) -> Div {
        let slot = self.data.slot;
        let name = self.data.side_chain.as_deref().unwrap_or(t!("None"));
        let menu = div()
            .id("side-chain")
            .truncate()
            .max_w(px(210.))
            .rounded(px(4.))
            .px(px(7.))
            .py(px(3.))
            .cursor_pointer()
            .bg(theme::card())
            .hover(|s| s.bg(theme::control_hover()))
            .child(format!("{}   {name}  ▾", t!("Side Chain")))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    cx.emit(PanelEvent::SideChain {
                        slot,
                        at: event.position,
                    });
                }),
            );
        div().child(widgets::findable(menu, "side-chain", t!("Side Chain")))
    }

    pub(super) fn holds_title(&self, at: Pos) -> bool {
        if self.family.is_none() {
            return holds_panel(self.data.effect, at.x);
        }
        at.x > px(42.)
            && at.x < self.title_width - px(38.)
            && !self.title_frames.iter().any(|frame| frame.contains(&at))
    }

    fn title(&self, cx: &Context<Self>) -> Div {
        let slot = self.data.slot;
        let on = !self.data.bypassed;
        let family = self.family.is_some();
        let button = |id: &'static str, name: &'static str, shape, color| {
            centered()
                .size(px(26.))
                .flex_none()
                .id(id)
                .debug_selector(|| id.into())
                .accessibility_id(id)
                .role(gpui::Role::Button)
                .aria_label(name)
                .cursor_pointer()
                .rounded_full()
                .hover(move |s| s.bg(theme::control_hover()))
                .child(icon(shape, 18., color))
        };
        let (color, behind) = if family {
            let (color, behind) = look::power(on);
            (color, Some(behind))
        } else if on {
            (theme::accent(), Some(theme::accent_soft()))
        } else {
            (theme::text_dim(), None)
        };
        let power = button("effect-power", t!("Bypass"), Icon::Power, color)
            .role(gpui::Role::Switch)
            .aria_toggled(match on {
                true => gpui::Toggled::False,
                false => gpui::Toggled::True,
            })
            .when_some(behind, |d, behind| d.bg(behind))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, _, _, cx| {
                    p.data.bypassed = on;
                    p.follow_family(cx);
                    cx.emit(PanelEvent::Bypass { slot, bypassed: on });
                    cx.notify();
                }),
            );
        let close = button("effect-close", t!("Close"), Icon::Close, theme::text()).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Close { slot })),
        );
        let (power, close) = if family {
            let params = self.parameters.read(cx);
            (
                params.stop(power, "effect-power", cx),
                params.stop(close, "effect-close", cx),
            )
        } else {
            (power, close)
        };
        div()
            .w_full()
            .h(px(TITLE))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(8.))
            .border_b_1()
            .border_color(if family {
                look::title_edge()
            } else {
                theme::outline()
            })
            .child(widgets::findable(power, "effect-power", t!("Bypass")))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .cursor(CursorStyle::OpenHand)
                    .when(self.is_wave(), |d| d.pr(px(wave::BEHIND_NAMES)))
                    .debug_selector(move || format!("title-{slot}"))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(14.))
                            .child(self.data.effect.name()),
                    )
                    .child(
                        div()
                            .truncate()
                            .debug_selector(|| "title-track".into())
                            .text_color(theme::text_dim())
                            .child(self.data.track.clone()),
                    ),
            )
            .when(!family, |header| header.children(self.preset_button(cx)))
            .children(self.wave_header(cx).into_iter().flatten())
            .when(
                !family
                    && matches!(
                        self.data.effect,
                        Face::Fx(Effect::Compressor | Effect::Gate)
                    ),
                |header| header.child(self.side_chain(cx)),
            )
            .child(widgets::findable(close, "effect-close", t!("Close")))
    }
}

impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(rings) = &self.rings {
            rings.read(cx).forget();
            self.move_on(w, cx);
        }
        if let Some(dots) = &self.dots {
            dots.read(cx).forget();
        }
        if let Some((_, live)) = &self.family {
            live.read(cx).move_scales(w, cx);
        }
        let layout = self.layout(w);
        let extent = self.extent(layout);
        let family_title = self
            .family
            .as_ref()
            .zip(layout)
            .map_or_else(Vec::new, |((family, _), layout)| {
                (family.title)(self, layout, cx)
            });
        self.title_width = extent.width;
        self.title_frames.clear();
        self.title_frames
            .extend(family_title.iter().map(|(at, _)| family::live::bounds(*at)));
        let body = if let Some(((family, _), layout)) = self.family.as_ref().zip(layout) {
            self.browser.look(w, cx);
            let browsing = self.is_browsing();
            let at = layout.browser;
            let places = layout.preset_places();
            let stage = (family.stage)(self, layout, cx);
            let visible = match (browsing, at) {
                (true, family::BrowserAt::Below) => Some((0., 0., layout.width, places.whole.1)),
                (true, family::BrowserAt::Right) => Some((0., 0., places.whole.0, layout.height)),
                _ => None,
            };
            let stage = parts::within(visible, stage, (layout.width, layout.height));
            let cards = (!browsing || at == family::BrowserAt::Right)
                .then(|| (family.cards)(self, layout, cx));
            let body = div()
                .absolute()
                .inset_0()
                .child(stage)
                .children(cards)
                .child(self.family_preset_row(layout, cx));
            if browsing {
                self.preset_page(body, places, (layout.width, layout.height), cx)
            } else {
                body
            }
        } else if self.data.effect == Face::Fx(Effect::Eq) {
            self.eq(cx)
        } else {
            self.groups(cx)
        };
        let height = extent.height;
        let preview = self.preview.as_ref();
        let mut body = self
            .parameters
            .read(cx)
            .panel(body, extent)
            .children(preview.map(|v| v.wave(self.data.zones.is_empty())));
        if let Some(amounts) = &self.amounts {
            body = amounts.read(cx).panel(body, extent);
        }
        if height > room(w) {
            let content = div().relative().w_full().h(height - px(TITLE)).child(
                div()
                    .absolute()
                    .top(-px(TITLE))
                    .w_full()
                    .h(height)
                    .child(self.displays())
                    .child(body)
                    .children(self.above()),
            );
            body = div().absolute().inset_0().top(px(TITLE)).child(
                div()
                    .id("panel-body")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.reveal.scroll)
                    .child(content),
            );
        }
        div()
            .size_full()
            .relative()
            .text_size(px(12.))
            .text_color(theme::text())
            .line_height(px(16.))
            .when(self.amounts.is_some(), |d| {
                d.capture_any_mouse_down(cx.listener(|p, e, w, cx| {
                    if p.press_arc(e, w, cx) {
                        cx.stop_propagation();
                    }
                }))
            })
            .child(self.title(cx))
            .child(body)
            .children(
                family_title
                    .into_iter()
                    .map(|(at, element)| parts::placed(at).child(element)),
            )
            .when(layout.is_none(), |panel| {
                panel.children(self.preset_menu(cx))
            })
            .children(self.sample_tracker(cx))
    }
}
