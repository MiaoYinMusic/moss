//! Edit instruments and samples, and choose presets.

use super::*;
use crate::piano_roll::key_name;
#[path = "waveform.rs"]
mod waveform;
use moss_project_model::{Zone, ZoneId};
use moss_project_session::{FileState, PADS, SAMPLE_RATE};
use waveform::Trim;

#[derive(Default)]
pub(super) struct Selection {
    pad: usize,
    pub(super) input: Option<u8>,
    zone: Option<ZoneId>,
    learn: Option<ZoneId>,
    playing: Option<u8>,
    preset: Option<usize>,
    menu: bool,
    trim: Option<Trim>,
    held: Option<ZoneId>,
    wave: waveform::Wave,
}

/// A control that a script, a test and a screen reader find by its name.
fn named(control: Div, name: String, text: impl Into<gpui::SharedString>) -> gpui::Stateful<Div> {
    let name = gpui::SharedString::from(name);
    let selector = name.to_string();
    let text = text.into();
    widgets::findable(control.relative(), name.clone(), text.clone())
        .size_full()
        .debug_selector(move || selector)
        .id(name.clone())
        .accessibility_id(name)
        .role(gpui::Role::Button)
        .aria_label(text)
}

fn button(text: impl Into<gpui::SharedString>, lit: bool) -> Div {
    centered()
        .rounded(px(5.))
        .bg(if lit {
            theme::accent_soft()
        } else {
            theme::control()
        })
        .text_color(if lit { theme::accent() } else { theme::text() })
        .cursor_pointer()
        .child(text.into())
}

fn captioned(title: &'static str, value: String) -> Div {
    centered()
        .flex_col()
        .rounded(px(4.))
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::text_dim())
                .child(title),
        )
        .child(value)
}

impl Panel {
    pub(super) fn preset_button(&self, cx: &Context<Self>) -> Option<gpui::Stateful<Div>> {
        let names = match self.data.effect {
            Face::Instrument(i) => i.presets(),
            Face::Midi(fx) => fx.presets(),
            _ => return None,
        };
        if names.is_empty() {
            return None;
        }

        let name = self
            .selection
            .preset
            .and_then(|i| names.get(i))
            .copied()
            .unwrap_or("Presets");
        Some(
            widgets::findable(
                button(format!("{name}   ▾"), self.selection.menu).relative(),
                "instrument-presets",
                name,
            )
            .w(px(181.))
            .h(px(24.))
            .debug_selector(|| "instrument-presets".into())
            .id("instrument-presets")
            .accessibility_id("instrument-presets")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|p, _, _, cx| {
                    p.selection.menu = !p.selection.menu;
                    cx.notify();
                }),
            ),
        )
    }
    pub(super) fn preset_menu(&self, cx: &Context<Self>) -> Option<Div> {
        let names = match self.data.effect {
            Face::Instrument(i) => i.presets(),
            Face::Midi(fx) => fx.presets(),
            _ => return None,
        };
        if names.is_empty() {
            return None;
        }
        if !self.selection.menu {
            return None;
        }

        Some(
            area(
                f32::from(dimensions(self.data.effect).width) - 229.,
                32.,
                194.,
                10. + 26. * names.len() as f32,
            )
            .bg(theme::panel())
            .rounded(px(6.))
            .border_1()
            .border_color(theme::outline())
            .shadow_lg()
            .p(px(4.))
            .occlude()
            .on_mouse_down_out(cx.listener(|p, _, _, cx| {
                p.selection.menu = false;
                cx.notify();
            }))
            .children(names.into_iter().enumerate().map(|(i, name)| {
                widgets::findable(div().relative(), format!("preset-{i}"), name)
                    .w_full()
                    .h(px(26.))
                    .pl(px(10.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .id(("preset", i))
                    .debug_selector(move || format!("preset-{i}"))
                    .accessibility_id(format!("preset-{i}"))
                    .rounded(px(4.))
                    .hover(|s| s.bg(theme::control_hover()))
                    .child(name)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, _, cx| {
                            p.selection.menu = false;
                            p.selection.preset = Some(i);
                            cx.emit(PanelEvent::Preset(p.data.slot, i));
                            cx.notify();
                        }),
                    )
            })),
        )
    }
    pub(super) fn instrument(&self, kind: Instrument, cx: &Context<Self>) -> Div {
        let body = div().absolute().inset_0();
        match kind {
            Instrument::Synth => {
                let rows = [
                    (
                        43.,
                        "Oscillators",
                        [2016, 2017, 2018, 2019, 2020, 2021, 2022, 2023],
                    ),
                    (
                        154.,
                        "Filter",
                        [2000, 2001, 2002, 2003, 2004, 2031, 2005, 2014],
                    ),
                    (
                        405.,
                        "Modulation",
                        [2024, 2025, 2026, 2027, 2028, 2015, 2029, 2030],
                    ),
                ];
                self.envelope_cards(body, 265., false, cx).children(
                    rows.into_iter()
                        .map(|(y, name, ids)| self.group(area(10., y, 878., 106.), name, &ids, cx)),
                )
            }
            Instrument::Drums => {
                let mut body = body;
                for (i, (key, name)) in PADS.into_iter().enumerate() {
                    let pad = widgets::findable(
                        button(name, self.selection.pad == i).relative(),
                        format!("pad-{key}"),
                        name,
                    )
                    .flex_col()
                    .gap(px(4.))
                    .size_full()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text_dim())
                            .child(key_name(key)),
                    )
                    .id(("pad", i))
                    .debug_selector(move || format!("pad-{key}"))
                    .accessibility_id(format!("pad-{key}"))
                    .hover(|s| s.bg(theme::control_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, _, cx| {
                            p.selection.pad = i;
                            p.play(key, cx);
                        }),
                    );
                    body = body.child(
                        area(
                            12. + 148. * (i % 4) as f32,
                            45. + 67. * (3 - i / 4) as f32,
                            140.,
                            60.,
                        )
                        .child(pad),
                    );
                }
                let ids: [u16; 5] =
                    std::array::from_fn(|j| 2100 + (self.selection.pad * 5 + j) as u16);
                body.child(self.group(
                    area(12., 316., 584., 111.),
                    PADS[self.selection.pad].1,
                    &ids,
                    cx,
                ))
            }
            Instrument::Sampler => self.sampler(body, cx),
        }
    }
    fn play(&mut self, key: u8, cx: &mut Context<Self>) {
        self.selection.playing = Some(key);
        cx.emit(PanelEvent::Play(self.data.slot, key, true));
        cx.notify();
    }
    pub(super) fn learn_key(&mut self, key: u8, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.selection.learn.take() else {
            return false;
        };
        cx.notify();
        if !self.slicing(id) || !self.data.zones.iter().any(|s| s.id == id) {
            return false;
        }
        cx.emit(PanelEvent::Slice(
            id,
            moss_project_model::SliceEdit::Key(key),
        ));
        true
    }
    fn select_zone(&mut self, zone: ZoneId) {
        self.selection.learn = None;
        self.selection.zone = Some(zone);
        self.cancel_hidden_cut();
    }

    pub(super) fn sync_zones(&mut self, zones: &[ZoneView]) {
        let old = &self.data.zones;
        let added = zones.iter().filter(|z| !old.iter().any(|s| s.id == z.id));
        // What somebody else adds does not take the sample out of the hand.
        let is_held = self.selection.trim.is_some() || self.slice_dragging();
        if let Some(new) = added.min_by_key(|z| z.zone.start)
            && !is_held
        {
            let selected = self
                .selection
                .zone
                .and_then(|id| old.iter().find(|s| s.id == id))
                .or_else(|| old.first());
            if old.iter().all(|s| zones.iter().any(|z| z.id == s.id))
                || selected.is_none_or(|s| !zones.iter().any(|z| z.id == s.id))
            {
                self.selection.zone = Some(new.id);
            }
        } else if let Some(id) = self.selection.zone
            && !zones.iter().any(|s| s.id == id)
            && let Some(old) = old.iter().find(|s| s.id == id)
        {
            self.selection.zone = zones
                .iter()
                .find(|s| {
                    s.zone.file == old.zone.file
                        && s.zone.start <= old.zone.start
                        && s.zone.end > old.zone.start
                })
                .map(|s| s.id);
        }
        let selected = self.selection.zone.or_else(|| zones.first().map(|z| z.id));
        if self.selection.learn != selected {
            self.selection.learn = None;
        }
    }

    fn envelope_cards(&self, mut body: Div, y: f32, sampler: bool, cx: &Context<Self>) -> Div {
        let release = !sampler || self.value(2040) == 0.;
        for (x, title, ids, knobs) in [
            (
                10.,
                if sampler { "Filter" } else { "Filter Envelope" },
                [2010, 2011, 2012, 2013],
                &[2001, 2002, 2003, 2004][..],
            ),
            (
                453.,
                if sampler { "Amp" } else { "Amp Envelope" },
                [2006, 2007, 2008, 2009],
                &[2014, 2005, 2015][..],
            ),
        ] {
            let filter = ids[0] == 2010;
            let dim = filter && self.value(2000) == 3.;
            let top = if sampler { 114. } else { 28. };
            let mut card = area(x, y, 435., top + 106.)
                .rounded(px(7.))
                .bg(theme::card())
                .child(
                    area(10., 6., 140., 18.)
                        .text_color(theme::text_dim())
                        .text_size(px(11.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                );
            if sampler {
                if filter {
                    card =
                        card.child(area(309., 4., 118., 24.).child(self.control(2000, true, cx)));
                }
                card = card.child(self.row(
                    area(8., 29., 419., 81.).when(dim, |d| d.opacity(0.5)),
                    knobs,
                    cx,
                ));
            }
            let frame = area(8., top, 419., 102.);
            body = body.child(card.child(self.envelope(frame, title, ids, release, dim, cx)));
        }
        body
    }

    fn mode_tabs(&self, cx: &Context<Self>) -> Div {
        let Kind::Choice(items) = self.data.effect.parameter(2040).unwrap().kind else {
            unreachable!()
        };
        area(10., 42., 258., 26.)
            .flex()
            .gap(px(3.))
            .children(items.iter().enumerate().map(|(i, &label)| {
                let on = self.value(2040) == i as f64;
                let tab = button(label, on)
                    .relative()
                    .flex_1()
                    .h_full()
                    .when(on, |d| d.children(self.mark(2040)));
                self.target(tab, controls::Target::Tab(2040, i), cx)
                    .when(!on, |d| d.hover(|s| s.bg(theme::control_hover())))
            }))
    }

    fn sampler(&self, body: Div, cx: &Context<Self>) -> Div {
        let mut body = self
            .envelope_cards(body.font_features(widgets::even_digits()), 433., true, cx)
            .child(self.mode_tabs(cx));
        let zones = &self.data.zones;
        let current = zones
            .iter()
            .position(|z| Some(z.id) == self.selection.zone)
            .unwrap_or(0);
        let Some(view) = zones.get(current) else {
            return body.child(
                area(10., 76., 878., 349.)
                    .bg(theme::lcd())
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.))
                    .child("Drop an audio file or region here to load a sample"),
            );
        };
        let id = view.id;
        let z = self
            .selection
            .trim
            .filter(|t| t.id == id)
            .map_or(view.zone, |t| t.preview);
        let slicing = self.slicing(id);
        body = body
            .child(
                area(282., 42., 530., 26.)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().min_w_0().truncate().child(view.name.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme::text_dim())
                            .child(format!("{} of {}", current + 1, zones.len())),
                    ),
            )
            .child(self.waveform(view, z, cx));
        let first = current / 10 * 10;
        for (i, s) in zones.iter().enumerate().skip(first).take(10) {
            let key = s.zone.root;
            let shared = zones.iter().any(|other| {
                other.id != s.id
                    && other.zone.keys.0 <= s.zone.keys.1
                    && s.zone.keys.0 <= other.zone.keys.1
            });
            let name = format!("{}{}", key_name(key), if shared { "  +" } else { "" });
            let tip = format!(
                "{} · {} – {}{}",
                s.name,
                key_name(s.zone.keys.0),
                key_name(s.zone.keys.1),
                if shared { " · Shared keys" } else { "" }
            );
            let zone = s.id;
            body = body.child(
                area(45. + (i - first) as f32 * 81., 327., 76., 36.).child(
                    widgets::findable(
                        button(name, i == current)
                            .when(i != current, |d| d.bg(theme::card()))
                            .relative(),
                        format!("zone-{i}"),
                        tip.clone(),
                    )
                    .flex_col()
                    .size_full()
                    .child(
                        div()
                            .text_color(theme::text_dim())
                            .text_size(px(11.))
                            .max_w(px(70.))
                            .truncate()
                            .child(if s.state == FileState::Ready {
                                s.name.clone()
                            } else {
                                "Waiting".into()
                            }),
                    )
                    .debug_selector(move || format!("zone-{i}"))
                    .id(("zone", i))
                    .tooltip(widgets::tip(tip))
                    .accessibility_id(format!("zone-{i}"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, _, cx| {
                            p.select_zone(zone);
                            p.selection.held = Some(zone);
                            cx.emit(PanelEvent::Preview(zone, true));
                            cx.notify();
                        }),
                    ),
                ),
            );
        }
        for (x, text, index) in [
            (10., "‹", current.saturating_sub(1)),
            (858., "›", (current + 1).min(zones.len() - 1)),
        ] {
            let zone = zones[index].id;
            body = body.child(area(x, 327., 30., 36.).child(
                button(text, false).size_full().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |p, _, _, cx| {
                        p.select_zone(zone);
                        cx.notify();
                    }),
                ),
            ));
        }
        let mut strip = area(10., 371., 878., 54.).rounded(px(6.)).bg(theme::card());
        for (x, width, group) in [
            (6., 138., "Keys"),
            (156., 92., "Velocity"),
            (260., 234., "Sound"),
        ] {
            strip = strip.child(
                area(x, 2., width, 15.)
                    .text_center()
                    .text_size(px(11.))
                    .text_color(theme::text_dim())
                    .child(group),
            );
        }
        for x in [150., 254., 500.] {
            strip = strip.child(area(x, 6., 1., 42.).bg(theme::divider()));
        }
        let fields = [
            (6., 46., "Root", key_name(z.root)),
            (52., 46., "Low", key_name(z.keys.0)),
            (98., 46., "High", key_name(z.keys.1)),
            (156., 46., "Low", z.velocities.0.to_string()),
            (202., 46., "High", z.velocities.1.to_string()),
            (260., 70., "Gain", format!("{:.1} dB", z.gain_db)),
            (330., 52., "Pan", format!("{:.2}", z.pan)),
            (382., 64., "Fine", format!("{:.0} ct", z.cents)),
            (446., 48., "Choke", z.choke.to_string()),
        ];
        for (i, (x, width, title, value)) in fields.into_iter().enumerate() {
            let group = match i {
                1 | 2 => "Key ",
                3 | 4 => "Velocity ",
                _ => "",
            };
            let label = format!("{group}{title} {value}");
            let field = named(captioned(title, value), format!("zone-field-{i}"), label)
                .role(gpui::Role::Slider)
                .cursor(CursorStyle::ResizeUpDown)
                .hover(|s| s.bg(theme::control_hover()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |p, e: &MouseDownEvent, w, cx| {
                        p.begin_trim(Trim::new(id, z, waveform::Handle::Field(i), e), w, cx);
                    }),
                );
            strip = strip.child(area(x, 17., width, 35.).child(field));
        }
        for (x, width, label, on) in [
            (509., 51., "Loop", z.sustain.is_some()),
            (564., 64., "Reverse", z.reverse),
        ] {
            strip = strip.child(area(x, 14., width, 26.).child(
                named(button(label, on), format!("sampler-{label}"), label).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_, _, _, cx| {
                        let mut next = z;
                        if label == "Loop" {
                            next.sustain = z.sustain.is_none().then_some((z.start, z.end));
                            next.crossfade = 0;
                        } else {
                            next.reverse = !z.reverse;
                        }
                        cx.emit(PanelEvent::Zone(id, next));
                    }),
                ),
            ));
        }
        if slicing {
            let armed = self.selection.learn == Some(id);
            let learn = if armed { "Play a key…" } else { "Learn Key" };
            strip = strip.child(
                area(638., 15., 78., 24.).child(
                    named(
                        button(learn, armed).text_size(px(11.)),
                        "slice-learn".into(),
                        learn,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, _, cx| {
                            p.selection.learn = (!armed).then_some(id);
                            cx.notify();
                        }),
                    ),
                ),
            );
        }
        let map = named(
            button("Map from C1", false).text_size(px(11.)),
            "sampler-Map from C1".into(),
            "Map from C1",
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|p, _, _, cx| cx.emit(PanelEvent::Map(p.data.slot))),
        );
        let remove = named(
            centered()
                .text_size(px(11.))
                .text_color(theme::text_dim())
                .cursor_pointer()
                .child("Remove"),
            "sampler-Remove".into(),
            "Remove",
        )
        .hover(|s| s.text_color(theme::alarm()))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Remove(id))),
        );
        body.child(
            strip
                .child(area(720., 15., 88., 24.).child(map))
                .child(area(812., 15., 62., 24.).child(remove)),
        )
    }

    pub(super) fn sample_tracker(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.selection.held.is_none()
            && self.selection.playing.is_none()
            && self.selection.trim.is_none()
            && !self.slice_dragging()
        {
            return None;
        }
        let view = cx.weak_entity();
        Some(widgets::pointer_tracker(move |pos, w, cx| {
            let _ = view.update(cx, |p, cx| {
                if let Some(pos) = pos {
                    if p.slice_dragging() {
                        p.drag_slice(pos);
                        cx.notify();
                    } else if p.selection.trim.is_some() {
                        p.move_trim(pos, w, cx);
                        cx.notify();
                    }
                } else {
                    p.release_slice(cx);
                    if let Some(id) = p.selection.held.take() {
                        cx.emit(PanelEvent::Preview(id, false));
                    }
                    if let Some(key) = p.selection.playing.take() {
                        cx.emit(PanelEvent::Play(p.data.slot, key, false));
                    }
                    if let Some(t) = p.selection.trim.take()
                        && t.preview != t.initial
                    {
                        p.finish_trim(t, cx);
                    }
                    cx.notify();
                }
            });
        }))
    }
}

#[test]
fn named_sampler_controls_have_a_role_in_the_accessibility_tree() {
    let control = named(div(), "sampler-Loop".into(), "Loop");
    assert!(gpui::Element::a11y_role(&control).is_some());
}
