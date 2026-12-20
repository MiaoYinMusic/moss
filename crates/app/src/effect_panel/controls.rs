//! Handle parameter drags and typed values.

use super::*;
use crate::widgets::icons::{Icon, icon};
use gpui::{
    FocusHandle, Focusable, FontWeight, MouseMoveEvent, MouseUpEvent, ScrollEvent, Stateful,
};

pub(super) struct Editing {
    pub(super) id: u16,
    pub(super) editor: widgets::Editor,
    pub(super) previous: Option<FocusHandle>,
}

pub(super) struct Drag {
    pub(super) target: Target,
    last: Pos,
    unit: f64,
    distance: Pos,
    turns: Vec<(u16, f64)>,
}

#[derive(Clone, Copy)]
pub(super) enum Target {
    Knob(u16),
    Band(u16),
    Envelope(envelope::Grip),
    Tab(u16, usize),
}

impl Target {
    fn id(self) -> u16 {
        match self {
            Self::Knob(id) | Self::Tab(id, _) => id,
            Self::Envelope(g) => g.knobs()[0],
            Self::Band(base) => base + 1,
        }
    }
}

impl Panel {
    pub(super) fn held(&self, id: u16) -> bool {
        self.edit.as_ref().is_some_and(|e| e.id == id)
            || self.drag.as_ref().is_some_and(|d| match d.target {
                Target::Knob(k) | Target::Tab(k, _) => id == k,
                Target::Envelope(_) => d.turns.iter().any(|k| k.0 == id),
                Target::Band(base) => {
                    id == base
                        || id == base + 1
                        || id == base + if matches!(base, 100 | 800) { 3 } else { 2 }
                }
            })
    }

    fn turn(&mut self, knobs: Vec<(u16, f64)>, finished: bool, cx: &mut Context<Self>) {
        let mut changed = false;
        for &(id, v) in &knobs {
            changed |= self.put(id, v);
        }
        if changed {
            self.changed(cx);
        }
        cx.emit(PanelEvent::Turn {
            slot: self.data.slot,
            knobs,
            finished,
        });
    }

    fn edit(&mut self, p: Parameter, w: &mut Window, cx: &mut Context<Self>) {
        let previous = w.focused(cx);
        let editor = widgets::Editor::open(
            p.text(self.value(p.id)),
            w,
            cx,
            move |this: &mut Self, text, cx| {
                let Some(value) = p.parse(text) else {
                    return false;
                };
                this.turn(vec![(p.id, value)], true, cx);
                true
            },
            |this| this.edit = None,
        );
        self.edit = Some(Editing {
            id: p.id,
            editor,
            previous,
        });
    }

    fn cancel_edit(&mut self, w: &mut Window, cx: &mut App) {
        if let Some(e) = self.edit.take()
            && e.editor.field.focus_handle(cx).is_focused(w)
        {
            if let Some(previous) = e.previous {
                previous.focus(w, cx);
            } else {
                w.blur(cx);
            }
        }
    }

    pub(super) fn dismiss(&mut self) -> Option<PanelEvent> {
        self.drag
            .take()
            .filter(|d| !d.turns.is_empty())
            .map(|d| PanelEvent::Turn {
                slot: self.data.slot,
                knobs: d.turns,
                finished: true,
            })
    }

    fn press(
        &mut self,
        target: Target,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = target.id();
        let slot = self.data.slot;
        let Some(&p) = self.data.effect.parameter(id) else {
            return;
        };
        if widgets::wants_menu(e) {
            cx.emit(PanelEvent::OpenMenu {
                slot,
                knob: id,
                at: e.position,
            });
            return;
        }
        if e.button != MouseButton::Left {
            return;
        }
        self.release(cx);
        let value = self.value(id);
        if e.modifiers.alt {
            let knobs = match target {
                Target::Knob(_) | Target::Tab(..) => vec![id],
                Target::Envelope(g) => g.knobs().to_vec(),
                Target::Band(base) => vec![base + 1, base + 2, base + 3],
            };
            for &k in &knobs {
                if let Some(param) = self.data.effect.parameter(k) {
                    self.put(k, param.default);
                }
            }
            self.changed(cx);
            cx.emit(PanelEvent::Reset { slot, knobs });
        } else if let Target::Tab(_, index) = target {
            self.turn(vec![(id, index as f64)], true, cx);
        } else if let Target::Band(base) = target
            && e.click_count == 2
        {
            self.turn(vec![(base, 0.)], true, cx);
        } else if p.kind == Kind::Switch {
            self.turn(vec![(id, 1. - value)], true, cx);
        } else if e.click_count == 2 {
            self.edit(p, w, cx);
        } else if matches!(p.kind, Kind::Choice(_)) && self.data.effect != Face::Fx(Effect::Eq) {
            self.choices = Some(id);
            cx.notify();
        } else {
            self.drag = Some(Drag {
                target,
                last: e.position,
                unit: p.to_unit(value),
                distance: Pos::default(),
                turns: vec![],
            });
            cx.notify();
        }
    }

    fn moved(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if e.pressed_button != Some(MouseButton::Left) {
            return self.release(cx);
        }
        let Some(d) = &mut self.drag else {
            return;
        };
        let scale = if e.modifiers.shift { 0.1 } else { 1. };
        let delta = (e.position - d.last) * scale;
        d.last = e.position;
        if delta == Pos::default() {
            return;
        }
        let turns = match d.target {
            Target::Tab(..) => return,
            Target::Envelope(ref mut g) => {
                d.distance += delta;
                g.moved(d.distance, &self.data, &d.turns)
            }
            Target::Knob(id) => {
                let Some(p) = self.data.effect.parameter(id) else {
                    return;
                };
                let travel = if matches!(p.kind, Kind::Choice(_)) {
                    48.
                } else {
                    160.
                };
                d.unit = (d.unit - f64::from(delta.y / px(travel))).clamp(0., 1.);
                vec![(id, p.from_unit(d.unit))]
            }
            Target::Band(base) => {
                let enabling = d.turns.iter().any(|k| k.0 == base) || self.value(base) == 0.;
                self.move_band(base, delta, enabling)
            }
        };
        if turns.iter().all(|&(id, v)| self.value(id) == v) {
            return;
        }
        if let Some(d) = &mut self.drag {
            d.turns.clone_from(&turns);
        }
        self.turn(turns, false, cx);
    }

    pub(super) fn finish_release(&mut self, cx: &mut Context<Self>) {
        if self
            .drag
            .as_ref()
            .is_some_and(|d| matches!(d.target.id(), 2009 | 2013))
        {
            self.release(cx);
        }
        if self
            .edit
            .as_ref()
            .is_some_and(|e| matches!(e.id, 2009 | 2013))
        {
            let e = self.edit.take().unwrap();
            let text = e.editor.field.read(cx).text().trim();
            if let Some(value) = self.data.effect.parameter(e.id).and_then(|p| p.parse(text)) {
                self.turn(vec![(e.id, value)], true, cx);
            }
        }
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.drag.take() else {
            return;
        };
        if !d.turns.is_empty() {
            self.turn(d.turns, true, cx);
        } else if let Target::Knob(id) = d.target
            && self
                .data
                .effect
                .parameter(id)
                .is_some_and(|p| matches!(p.kind, Kind::Choice(_)))
        {
            self.choices = Some(id);
        }
        cx.notify();
    }

    fn wheel(&mut self, id: u16, e: &ScrollEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.held(id) {
            return;
        }
        let Some(p) = self.data.effect.parameter(id) else {
            return;
        };
        let dy = e.delta.pixel_delta(px(12.)).y;
        if dy == px(0.) || p.kind == Kind::Switch {
            return;
        }
        let step = match p.kind {
            Kind::Choice(_) => f64::from(dy / px(1.)).signum(),
            _ => f64::from(dy / px(if e.modifiers.shift { 6000. } else { 600. })),
        };
        let value = self.value(id);
        let next = if matches!(p.kind, Kind::Choice(_)) {
            p.clamp(value + step)
        } else {
            p.from_unit(p.to_unit(value) + step)
        };
        if next != value {
            self.turn(vec![(id, next)], true, cx);
        }
    }

    fn tracker(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                let target = view.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ = target.update(cx, |p, cx| p.moved(e, cx));
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && e.button == MouseButton::Left {
                        let _ = view.update(cx, Self::release);
                    }
                });
            },
        )
        .absolute()
    }

    pub(super) fn target(&self, element: Div, target: Target, cx: &Context<Self>) -> Stateful<Div> {
        let id = target.id();
        let (key, wheel) = match target {
            Target::Tab(_, i) => (format!("tab-{id}-{i}"), id),
            Target::Envelope(g) => (g.key(), id),
            Target::Knob(_) => (format!("knob-{id}"), id),
            Target::Band(base) => (format!("point-{base}"), base + 3),
        };
        let parameter = self.data.effect.parameter(id);
        let label = match (target, parameter.map(|p| p.kind)) {
            (Target::Tab(_, i), Some(Kind::Choice(items))) => items[i],
            _ => parameter.map_or("", |p| p.name),
        };
        let button = element
            .id(key.clone())
            .debug_selector(|| key.clone())
            .accessibility_id(key.clone())
            .aria_label(label)
            .when_some(parameter, |button, p| {
                let value = self.value(id);
                if let Target::Tab(_, i) = target {
                    return button
                        .role(gpui::Role::Tab)
                        .aria_selected(value == i as f64);
                }
                let mut text = p.text(value);
                if let Target::Envelope(g) = target
                    && let Some(&second) = g.knobs().get(1)
                {
                    let other = self.data.effect.parameter(second).unwrap();
                    text = format!("{text}, {} {}", other.name, other.text(self.value(second)));
                }
                let button = button.aria_value(text);
                match p.kind {
                    Kind::Switch => button
                        .role(gpui::Role::Switch)
                        .aria_toggled(if value == 0. {
                            gpui::Toggled::False
                        } else {
                            gpui::Toggled::True
                        }),
                    Kind::Choice(_) => button.role(gpui::Role::Button),
                    Kind::Range { min, max, .. } => button
                        .role(gpui::Role::Slider)
                        .aria_numeric_value(value)
                        .aria_min_numeric_value(min)
                        .aria_max_numeric_value(max),
                }
            })
            .on_any_mouse_down(cx.listener(move |p, e, w, cx| p.press(target, e, w, cx)))
            .on_scroll(cx.listener(move |p, e, _, cx| p.wheel(wheel, e, cx)));
        if let Target::Tab(_, i) = target
            && self.value(id) == i as f64
        {
            return widgets::findable(button, key, format!("{label} selected"));
        }
        widgets::findable(button, key, label)
    }

    pub(super) fn editor(&self, id: u16, cx: &Context<Self>) -> Option<Div> {
        let e = self.edit.as_ref().filter(|e| e.id == id)?;
        Some(
            div()
                .w_full()
                .h(px(26.))
                .text_color(theme::text())
                .on_mouse_down_out(cx.listener(move |_, _, w, cx| {
                    // Let a mode tab finish the value before the outside click cancels it.
                    cx.defer_in(w, move |p, w, cx| {
                        if p.edit.as_ref().is_some_and(|e| e.id == id) {
                            p.cancel_edit(w, cx);
                            cx.notify();
                        }
                    });
                }))
                .child(e.editor.field.clone()),
        )
    }

    /// Says that the project has a curve for it.
    fn dot(&self, id: u16) -> Option<Div> {
        let dot = div().size(px(5.)).rounded_full().bg(theme::cycle());
        self.data.automated.contains(&id).then_some(dot)
    }

    pub(super) fn mark(&self, id: u16) -> Option<Div> {
        let dot = self.dot(id)?;
        Some(dot.absolute().top(px(4.)).left(px(5.)))
    }

    pub(super) fn control(&self, id: u16, compact: bool, cx: &Context<Self>) -> Div {
        let Some(p) = self.data.effect.parameter(id) else {
            return div();
        };
        let value = self.value(id);
        let root = centered().relative().size_full().flex_col();
        if let Some(editor) = self.editor(id, cx) {
            return root.child(editor);
        }
        let label = |name: &'static str| {
            centered()
                .gap(px(4.))
                .children(self.dot(id))
                .text_size(px(11.))
                .text_color(theme::text_dim())
                .line_height(px(16.))
                .child(name)
        };
        let has_label = !compact && !matches!(p.kind, Kind::Switch);
        let corner = (!has_label).then(|| self.mark(id)).flatten();
        let face = centered().relative().size_full().rounded(px(5.));
        let element = match p.kind {
            Kind::Switch => {
                let on = value != 0.;
                face.cursor_pointer()
                    .gap(px(6.))
                    .bg(if on {
                        theme::accent_soft()
                    } else {
                        theme::control()
                    })
                    .child(
                        div()
                            .w(px(21.))
                            .h(px(12.))
                            .rounded_full()
                            .bg(if on {
                                theme::accent()
                            } else {
                                theme::text_dim()
                            })
                            .child(
                                area(if on { 10. } else { 1. }, 1., 10., 10.)
                                    .rounded_full()
                                    .bg(theme::on(if on {
                                        theme::accent()
                                    } else {
                                        theme::text_dim()
                                    })),
                            ),
                    )
                    .child(p.name)
            }
            Kind::Choice(_) => face
                .flex_col()
                .cursor_pointer()
                .bg(theme::control())
                .when(!compact, |d| d.child(label(p.name)))
                .child(centered().gap(px(3.)).child(p.text(value)).child(icon(
                    Icon::TriangleDown,
                    12.,
                    theme::text_dim(),
                ))),
            Kind::Range { .. } if compact => face
                .cursor(CursorStyle::ResizeUpDown)
                .bg(theme::control())
                .child(p.text(value)),
            Kind::Range { .. } => {
                let unit = p.to_unit(value) as f32;
                face.flex_col()
                    .cursor(CursorStyle::ResizeUpDown)
                    .gap(px(2.))
                    .child(label(p.name))
                    .child(
                        canvas(|_, _, _| (), move |b, _, w, _| paint::ring(b, unit, w))
                            .size(px(42.)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .child(p.text(value)),
                    )
            }
        };
        root.child(
            self.target(element.children(corner), Target::Knob(id), cx)
                .hover(move |s| s.bg(theme::control_hover())),
        )
    }

    fn menu(&self, id: u16, cx: &Context<Self>) -> Option<Div> {
        let p = self.data.effect.parameter(id)?;
        let Kind::Choice(items) = p.kind else {
            return None;
        };
        let extent = dimensions(self.data.effect);
        let cols = if items.len() > 7 { 3 } else { 1 };
        let rows = items.len().div_ceil(cols);
        let width = cols as f32 * 106. + 12.;
        let height = rows as f32 * 29. + 12.;
        // Keep the slope field under the pointer for a second click to type.
        let (x, y) = if self.data.effect == Face::Fx(Effect::Eq) {
            (435., if id == 102 { 252. } else { 458. - height })
        } else {
            (
                (f32::from(extent.width) - width) * 0.5,
                (f32::from(extent.height) - height) * 0.5,
            )
        };
        let mut menu = area(x, y, width, height)
            .occlude()
            .bg(theme::panel())
            .border_1()
            .border_color(theme::outline())
            .shadow_lg()
            .rounded(px(8.))
            .on_mouse_down_out(cx.listener(|p, _, _, cx| {
                p.choices = None;
                cx.notify();
            }));
        for (i, &name) in items.iter().enumerate() {
            let selected = self.value(id) == i as f64;
            let item = area(
                6. + (i % cols) as f32 * 106.,
                6. + (i / cols) as f32 * 29.,
                104.,
                27.,
            )
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(4.))
            .id(("option", i))
            .debug_selector(move || format!("option-{i}"))
            .when(selected, |d| d.bg(theme::accent_soft()))
            .hover(move |s| s.bg(theme::control_hover()))
            .child(name)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, _, _, cx| {
                    p.choices = None;
                    p.turn(vec![(id, i as f64)], true, cx);
                    cx.notify();
                }),
            );
            menu = menu.child(widgets::findable(item, format!("option-{i}"), name));
        }
        Some(menu)
    }

    fn title(&self, cx: &Context<Self>) -> Div {
        let slot = self.data.slot;
        let on = !self.data.bypassed;
        let button = |id: &'static str, shape, color| {
            centered()
                .size(px(26.))
                .flex_none()
                .id(id)
                .debug_selector(|| id.into())
                .cursor_pointer()
                .rounded_full()
                .hover(move |s| s.bg(theme::control_hover()))
                .child(icon(shape, 18., color))
        };
        let power = button(
            "effect-power",
            Icon::Power,
            if on {
                theme::accent()
            } else {
                theme::text_dim()
            },
        )
        .when(on, |d| d.bg(theme::accent_soft()))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |p, _, _, cx| {
                p.data.bypassed = on;
                cx.emit(PanelEvent::Bypass { slot, bypassed: on });
                cx.notify();
            }),
        );
        let close = button("effect-close", Icon::Close, theme::text()).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Close { slot })),
        );
        div()
            .w_full()
            .h(px(TITLE))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(8.))
            .border_b_1()
            .border_color(theme::outline())
            .child(widgets::findable(power, "effect-power", "Bypass"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .cursor(CursorStyle::OpenHand)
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
                            .text_color(theme::text_dim())
                            .child(self.data.track.clone()),
                    ),
            )
            .children(self.preset_button(cx))
            .when(
                matches!(
                    self.data.effect,
                    Face::Fx(Effect::Compressor | Effect::Gate)
                ),
                |header| {
                    let name = self.data.side_chain.as_deref().unwrap_or("None");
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
                        .child(format!("Side Chain   {name}  ▾"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_, event: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                cx.emit(PanelEvent::SideChain {
                                    slot,
                                    at: event.position,
                                });
                            }),
                        );
                    header.child(widgets::findable(menu, "side-chain", "Side Chain"))
                },
            )
            .child(widgets::findable(close, "effect-close", "Close"))
    }
}

impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.watching {
            self.watching = true;
            cx.observe_window_activation(w, |p, w, cx| {
                if !w.is_window_active() {
                    p.release(cx);
                }
            })
            .detach();
            cx.on_release_in(w, |p, w, cx| p.cancel_edit(w, cx))
                .detach();
        }
        let mut body = if self.data.effect == Face::Fx(Effect::Eq) {
            self.eq(cx)
        } else {
            self.groups(cx)
        }
        .children(self.choices.and_then(|id| self.menu(id, cx)))
        .children(
            self.preview
                .as_ref()
                .map(|v| v.wave(self.data.zones.is_empty())),
        );
        let height = dimensions(self.data.effect).height;
        if height > w.viewport_size().height {
            let content = div().relative().w_full().h(height - px(TITLE)).child(
                div()
                    .absolute()
                    .top(-px(TITLE))
                    .w_full()
                    .h(height)
                    .child(self.displays())
                    .child(body),
            );
            body = div().absolute().inset_0().top(px(TITLE)).child(
                div()
                    .id("panel-body")
                    .size_full()
                    .overflow_y_scroll()
                    .child(content),
            );
        }
        div()
            .size_full()
            .relative()
            .text_size(px(12.))
            .text_color(theme::text())
            .line_height(px(16.))
            .child(self.title(cx))
            .child(body)
            .children(self.preset_menu(cx))
            .children(self.sample_tracker(cx))
            .when(self.drag.is_some(), |d| d.child(self.tracker(cx)))
    }
}
