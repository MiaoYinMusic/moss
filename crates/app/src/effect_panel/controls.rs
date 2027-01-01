//! Draw the panel frame and its title controls.

use super::parts::Frame;
use super::pull::Pull;
use super::*;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::parameters::button;
use crate::widgets::words::Text;
use gpui::{FontWeight, Stateful};

impl Panel {
    pub(super) fn side_chain(&self, cx: &Context<Self>) -> Div {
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
            .child(format!("{}   {name}  ▾", t!("Side Chain")));
        let menu = self.side_chain_menu(menu, cx);
        div().child(widgets::findable(menu, "side-chain", t!("Side Chain")))
    }

    pub(super) fn title_side_chain(&self, layout: Layout, cx: &Context<Self>) -> (Frame, Div) {
        let label = t!("Side Chain");
        let source = self.data.side_chain.as_deref().unwrap_or(t!("None"));
        let face = button("", false)
            .min_w_0()
            .px(px(10.))
            .gap(px(6.))
            .child(div().min_w_0().truncate().child(source.to_owned()))
            .child(
                div()
                    .flex_none()
                    .child(icon(Icon::TriangleDown, 10., theme::text())),
            );
        let menu = instrument::named(face, "side-chain".into(), label)
            .w_auto()
            .aria_value(source.to_owned())
            .tooltip(widgets::tip(source.to_owned()))
            .hover(|s| s.bg(theme::control_hover()));
        let menu = self.side_chain_menu(menu, cx);
        let row = div()
            .size_full()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(div().flex_none().text_color(theme::text_dim()).child(label))
            .child(menu);
        ((layout.width - 259., 5., 200., 24.), row)
    }

    fn side_chain_menu(&self, menu: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        let slot = self.data.slot;
        self.pressed(menu, "side-chain", cx, move |_, at, _, cx| {
            cx.stop_propagation();
            cx.emit(PanelEvent::SideChain { slot, at });
        })
    }

    /// A button in the title or beside the name of the preset. In a family window Tab reaches it
    /// and Return presses it.
    pub(super) fn pressed(
        &self,
        button: Stateful<Div>,
        key: &str,
        cx: &Context<Self>,
        press: impl Fn(&mut Self, Pos, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let press = cx.listener(move |p, at: &Pos, w, cx| press(p, *at, w, cx));
        if self.family.is_none() {
            let left = MouseButton::Left;
            return button.on_mouse_down(left, move |e, w, cx| press(&e.position, w, cx));
        }
        let params = self.parameters.read(cx);
        params.stop_button(button, key, cx, move |at, w, cx| press(&at, w, cx))
    }

    /// The only control of this number in the window. A knob below would be the same stop for Tab.
    pub(super) fn title_level(
        &self,
        id: u16,
        name: Text,
        width: f32,
        (x, track): (f32, f32),
        cx: &Context<Self>,
    ) -> Div {
        let params = self.parameters.read(cx);
        let knob = params.parameter(id);
        let name = name.look_up();
        let unit = knob.to_unit(params.value(id)) as f32;
        let quiet = look::is_quiet(params, id);
        // The Wave Synth keeps its colors.
        let is_look = self.family.is_some();
        let is_held = is_look && params.holds(id);
        let on = !is_look || !self.data.bypassed;
        let others = look::hand_tag(params, id).filter(|_| is_look);
        let slider = area(x - 5., 1., track + 10., 22.).cursor_pointer().child(
            area(5., 9., track, 4.)
                .rounded_full()
                .bg(theme::lcd())
                .child(
                    area(0., 0., track * unit, 4.)
                        .rounded_full()
                        .bg(look::signal(on, look::GREEN)),
                ),
        );
        let thumb = area(track * unit - 1., 5., 12., 12.)
            .rounded_full()
            .bg(theme::text())
            .when(is_held, |thumb| thumb.bg(look::signal(on, look::HELD)))
            .when(others.is_some(), |thumb| thumb.bg(look::VIOLET));
        let slider = slider.when(quiet, |slider| slider.opacity(0.45));
        let slider = slider.child(area(5., 9., track, 6.).children(params.place(id)));
        let pull = Pull::new(format!("knob-{id}"), Some((id, track)), None).with_stop();
        let slider = params.handle(slider.child(thumb), pull).aria_label(name);
        let value = params.editor(id).unwrap_or_else(|| {
            div()
                .text_right()
                .whitespace_nowrap()
                .when(is_held, |value| {
                    value.text_color(look::signal(on, look::HELD_TEXT))
                })
                .child(params.says(id))
        });
        div()
            .relative()
            .size_full()
            .child(area(0., 4., x - 7., 16.).text_color(theme::text_dim()).map(
                |label| match others {
                    Some(who) => label.flex().child(who),
                    None => label.child(name),
                },
            ))
            .child(slider)
            .children(params.mark(id).map(|mark| mark.top(-px(1.))))
            .child(
                area(width - 60., -1., 52., 26.)
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(value),
            )
    }

    pub(super) fn holds_title(&self, at: Pos) -> bool {
        if self.family.is_none() {
            return holds_panel(self.data.effect, at.x);
        }
        at.x > px(42.)
            && at.x < self.title_width - px(38.)
            && !self.title_frames.iter().any(|frame| frame.contains(&at))
    }

    /// `more` is what a family has in its title, each with its place.
    fn title(&self, more: family::Placed, cx: &Context<Self>) -> Div {
        let slot = self.data.slot;
        let on = !self.data.bypassed;
        let aside = self
            .family
            .as_ref()
            .and_then(|(family, _)| (family.aside)(self));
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
            .when_some(behind, |d, behind| d.bg(behind));
        let power = self.pressed(power, "effect-power", cx, move |p, _, _, cx| {
            p.data.bypassed = on;
            p.follow_family(cx);
            cx.emit(PanelEvent::Bypass { slot, bypassed: on });
            cx.notify();
        });
        let close = button("effect-close", t!("Close"), Icon::Close, theme::text());
        let close = self.pressed(close, "effect-close", cx, move |_, _, _, cx| {
            cx.emit(PanelEvent::Close { slot });
        });
        let name_inset = if self.is_wave() {
            px(wave::BEHIND_NAMES)
        } else {
            let right = self.title_width - px(44.);
            self.title_frames.iter().fold(px(0.), |inset, frame| {
                inset.max(right - frame.left() + px(8.))
            })
        };
        div()
            .relative()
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
                    .pr(name_inset)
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
                    )
                    .children(aside.map(|words| {
                        // The name of the strip has what it needs first.
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .gap(px(13.))
                            .debug_selector(|| "title-aside".into())
                            .child(div().flex_none().w(px(1.)).h(px(16.)).bg(theme::outline()))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(theme::text_dim())
                                    .child(words),
                            )
                    })),
            )
            .when(!family, |header| header.children(self.preset_button(cx)))
            .children(self.wave_header(cx).into_iter().flatten())
            .when(
                !family && matches!(self.data.effect, Face::Fx(Effect::Gate | Effect::Eq)),
                |header| header.child(self.side_chain(cx)),
            )
            // Before Close, because Tab goes from left to right.
            .when(!more.is_empty(), |header| {
                header.child(
                    area(self.title_width.as_f32() - 47., 9., 1., 16.)
                        .bg(theme::outline())
                        .debug_selector(|| "title-rule".into()),
                )
            })
            .children(
                more.into_iter()
                    .map(|(at, part)| parts::placed(at).child(part)),
            )
            .child(widgets::findable(close, "effect-close", t!("Close")))
    }
}

impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.watch(w, cx);
        if let Some(rings) = &self.rings {
            rings.read(cx).forget();
            self.move_on(w, cx);
        }
        self.open_asked_card(w, cx);
        self.layers.begin(w, cx);
        if let Some(dots) = &self.dots {
            dots.read(cx).forget();
        }
        if let Some((_, live)) = &self.family {
            live.read(cx).move_scales(w, cx);
        }
        let layout = self.layout(w);
        self.find_hands(layout, cx);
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
            // The preset lies over the stage, but Tab comes to it first.
            let last = |part: Div| {
                let part = div().absolute().inset_0().child(part);
                part.tab_index(1).tab_stop(false).tab_group()
            };
            let body = div()
                .absolute()
                .inset_0()
                .child(last(stage))
                .children(cards.map(last))
                .child(self.family_preset_row(layout, w, cx));
            if browsing {
                self.preset_page(body, places, (layout.width, layout.height), cx)
            } else {
                body.children(self.card(layout, cx))
            }
        } else if self.data.effect == Face::Fx(Effect::Eq) {
            self.eq(cx)
        } else {
            self.groups(cx)
        };
        let height = extent.height;
        // The window of the Sampler shows it in its stage.
        let preview = self.preview.as_ref();
        let preview = preview.filter(|_| self.sampler_family(cx).is_none());
        let mut body = self
            .parameters
            .read(cx)
            .panel(body, extent)
            .child(self.hand_tracker(cx))
            .children(preview.map(|v| v.wave(self.data.zones.is_empty())));
        for more in self.amounts.iter().chain(&self.numbers) {
            body = more.read(cx).panel(body, extent);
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
            .when(
                self.amounts.is_some() || self.sampler_family(cx).is_some(),
                |d| {
                    d.capture_any_mouse_down(cx.listener(|p, e, w, cx| {
                        if p.press_arc(e, w, cx) || sampler::press_arc(p, e, w, cx) {
                            cx.stop_propagation();
                        }
                    }))
                },
            )
            .child(self.title(family_title, cx))
            .child(body)
            .when(layout.is_none(), |panel| {
                panel.children(self.preset_menu(cx))
            })
            .children(self.sample_tracker(cx))
            .children(self.menu_guard())
    }
}
