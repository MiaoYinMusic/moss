//! Edit instruments and samples, and choose presets.

use super::*;
use crate::piano_roll::key_name;
#[path = "waveform.rs"]
mod waveform;
use moss_project_model::{Zone, ZoneId};
use moss_project_session::{FileState, PADS, SAMPLE_RATE, sampler::stage_level};
use waveform::Trim;
use widgets::parameters::{EnvelopeKnobs, button, envelope_level};
use widgets::{MenuLine, Menus};

#[derive(Default)]
pub(super) struct Selection {
    pad: usize,
    pub(super) input: Option<u8>,
    zone: Option<ZoneId>,
    learn: Option<ZoneId>,
    menu: bool,
    menu_keys: widgets::MenuKeys,
    trim: Option<Trim>,
    held: Option<ZoneId>,
    wave: waveform::Wave,
}

/// A control that a script, a test and a screen reader find by its name.
pub(super) fn named(
    control: Div,
    name: String,
    text: impl Into<gpui::SharedString>,
) -> gpui::Stateful<Div> {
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

/// Two chords have the names of scales.
fn preset_name(name: &'static str) -> &'static str {
    widgets::words::text("preset", name)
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

impl Menus for Panel {
    fn menu_lines(&self, _: &App) -> Vec<MenuLine<Self>> {
        let presets = self.selection.menu.then(|| self.data.effect.presets());
        let presets = presets.into_iter().flatten().enumerate();
        presets
            .map(|(index, preset)| {
                MenuLine::new(
                    &preset.name,
                    preset_name(&preset.name),
                    false,
                    move |p: &mut Self, _, cx| {
                        p.choose_preset(index, cx);
                    },
                )
            })
            .collect()
    }

    fn menu_keys(&self) -> &widgets::MenuKeys {
        &self.selection.menu_keys
    }

    fn close_menu(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.selection.menu = false;
        self.selection.menu_keys.reset();
        cx.notify();
    }
}

impl Panel {
    fn choose_preset(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selection.menu = false;
        self.selection.menu_keys.reset();
        cx.emit(PanelEvent::Preset(self.data.slot, index));
        cx.notify();
    }

    /// The name on the button of the presets, and whether somebody has changed the sound since.
    pub(super) fn preset_chosen(&self) -> (String, bool) {
        let (all, now) = (self.data.effect.presets(), &self.data.sound);
        match preset_there(all, now) {
            Some((at, is_edited)) => (preset_name(&all[at].name).to_owned(), is_edited),
            None if now.name.is_empty() => (t!("Presets").to_owned(), false),
            None => (now.name.clone(), false),
        }
    }

    pub(super) fn preset_button(&self, cx: &Context<Self>) -> Option<gpui::Stateful<Div>> {
        if self.is_wave() {
            return None;
        }

        let (name, edited) = self.preset_chosen();
        let edited = edited.then(|| t!("(Edited)"));
        let label = edited.map_or_else(|| name.clone(), |edited| format!("{name} {edited}"));
        let text = centered()
            .min_w_0()
            .gap(px(5.))
            .child(div().min_w_0().truncate().child(name))
            .children(edited.map(|text| div().flex_none().child(text)))
            .child(div().flex_none().child("▾"));
        Some(
            widgets::findable(
                button("", self.selection.menu).relative().child(text),
                "instrument-presets",
                label.clone(),
            )
            .w(px(181.))
            .h(px(24.))
            .px(px(8.))
            .flex_none()
            .debug_selector(|| "instrument-presets".into())
            .id("instrument-presets")
            .accessibility_id("instrument-presets")
            .role(gpui::Role::Button)
            .aria_label(label)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|p, _, _, cx| {
                    p.selection.menu = !p.selection.menu;
                    cx.notify();
                }),
            ),
        )
    }
    pub(super) fn preset_menu(&self, cx: &Context<Self>) -> Option<gpui::Stateful<Div>> {
        if !self.selection.menu {
            return None;
        }

        let presets = self.data.effect.presets();
        let panel = dimensions(self.data.effect);
        let room = f32::from(panel.height) - 38.;
        Some(
            area(
                f32::from(panel.width) - 229.,
                32.,
                194.,
                (10. + 26. * presets.len() as f32).min(room),
            )
            .id("preset-list")
            .debug_selector(|| "preset-list".into())
            .overflow_y_scroll()
            .track_scroll(&self.selection.menu_keys.scroll)
            .bg(theme::panel())
            .rounded(px(6.))
            .border_1()
            .border_color(theme::outline())
            .shadow_lg()
            .p(px(4.))
            .occlude()
            .on_mouse_down_out(cx.listener(|p, _, window, cx| p.close_menu(window, cx)))
            .children(presets.iter().enumerate().map(|(i, preset)| {
                let name = preset_name(&preset.name);
                let good_for = Some(preset.good_for()).filter(|text| !text.is_empty());
                let good_for = good_for.map(|text| widgets::words::text("", text));
                let row = widgets::findable(div().relative(), format!("preset-{i}"), name)
                    .w_full()
                    .h(px(26.))
                    .pl(px(10.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .id(("preset", i))
                    .when_some(good_for, |row, text| row.tooltip(widgets::tip(text)))
                    .debug_selector(move || format!("preset-{i}"))
                    .accessibility_id(format!("preset-{i}"))
                    .rounded(px(4.))
                    .hover(|s| s.bg(theme::control_hover()))
                    .child(name)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, _, cx| p.choose_preset(i, cx)),
                    );
                self.selection.menu_keys.line(i, row)
            })),
        )
    }
    pub(super) fn instrument(&self, kind: Instrument, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let body = div().absolute().inset_0();
        match kind {
            Instrument::Synth => {
                let rows = [
                    (
                        43.,
                        t!("Oscillators"),
                        [2016, 2017, 2018, 2019, 2020, 2021, 2022, 2023],
                    ),
                    (
                        154.,
                        t!("Filter"),
                        [2000, 2001, 2002, 2003, 2004, 2031, 2005, 2014],
                    ),
                    (
                        405.,
                        t!("Modulation"),
                        [2024, 2025, 2026, 2027, 2028, 2015, 2029, 2030],
                    ),
                ];
                self.envelope_cards(body, 265., false, cx).children(
                    rows.into_iter()
                        .map(|(y, name, ids)| params.card(area(10., y, 878., 106.), name, &ids)),
                )
            }
            Instrument::Drums => {
                let mut body = body;
                for (i, (key, name)) in PADS.into_iter().enumerate() {
                    let name = widgets::words::text("", name);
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
                            if p.selection.pad != i
                                && let Some(edit) = p.parameters.update(cx, |p, _| p.finish())
                            {
                                cx.emit(PanelEvent::edit(p.data.slot, edit));
                            }
                            p.selection.pad = i;
                            p.play(key, true, cx);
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
                body.child(params.card(
                    area(12., 316., 584., 111.),
                    PADS[self.selection.pad].1,
                    &ids,
                ))
            }
            Instrument::Sampler => self.sampler(body, cx),
            Instrument::WaveSynth => self.wave_page(cx),
        }
    }
    pub(super) fn learn_key(&mut self, key: u8, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.selection.learn.take() else {
            return false;
        };
        cx.notify();
        if !self.slicing(id, cx) || !self.data.zones.iter().any(|s| s.id == id) {
            return false;
        }
        cx.emit(PanelEvent::Slice(
            id,
            moss_project_model::SliceEdit::Key(key),
        ));
        true
    }
    fn select_zone(&mut self, zone: ZoneId, cx: &App) {
        self.selection.learn = None;
        self.selection.zone = Some(zone);
        self.cancel_hidden_cut(cx);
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

    /// Whether the Sampler listens when a key goes up.
    pub(super) fn has_release(&self, cx: &App) -> bool {
        self.value(2040, cx) == 0. || self.value(2046, cx) != 0.
    }

    fn envelope_cards(&self, mut body: Div, y: f32, sampler: bool, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let release = !sampler || self.has_release(cx);
        let level = if sampler { stage_level } else { envelope_level };
        for (x, title, ids, knobs) in [
            (
                10.,
                if sampler {
                    t!("Filter")
                } else {
                    t!("Filter Envelope")
                },
                [2010, 2011, 2012, 2013],
                &[2001, 2002, 2003, 2004][..],
            ),
            (
                453.,
                if sampler {
                    t!("Amp")
                } else {
                    t!("Amp Envelope")
                },
                [2006, 2007, 2008, 2009],
                &[2014, 2005, 2015][..],
            ),
        ] {
            let filter = ids[0] == 2010;
            let dim = filter && self.value(2000, cx) == 3.;
            let top = if sampler { 114. } else { 28. };
            let mut card = area(x, y, 435., top + 106.);
            if sampler {
                if filter {
                    card = card.child(area(309., 4., 118., 24.).child(params.control(2000, true)));
                }
                card = card.child(params.row(
                    area(8., 29., 419., 81.).when(dim, |d| d.opacity(0.5)),
                    knobs,
                ));
            }
            let knobs = EnvelopeKnobs {
                ids,
                release,
                level,
            };
            body = body.child(params.envelope_card(card, title, knobs, dim, top));
        }
        body
    }

    fn sampler(&self, body: Div, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let mut body = self
            .envelope_cards(body.font_features(widgets::even_digits()), 433., true, cx)
            .child(params.tabs(area(10., 42., 258., 26.), 2040));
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
                    .child(t!("Drop an audio file or region here to load a sample")),
            );
        };
        let id = view.id;
        let z = self
            .selection
            .trim
            .filter(|t| t.id == id)
            .map_or(view.zone, |t| t.preview);
        let slicing = self.slicing(id, cx);
        body = body
            .child(
                area(282., 42., 530., 26.)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().min_w_0().truncate().child(view.name.clone()))
                    .child(div().flex_none().text_color(theme::text_dim()).child(t!(
                        "{current} of {all}",
                        current = current + 1,
                        all = zones.len()
                    ))),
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
            let (low, high) = (key_name(s.zone.keys.0), key_name(s.zone.keys.1));
            let tip = format!("{} · {low} – {high}", s.name);
            let tip = if shared {
                t!("{keys} · Shared keys", keys = tip)
            } else {
                tip
            };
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
                            .child(s.label()),
                    )
                    .debug_selector(move || format!("zone-{i}"))
                    .id(("zone", i))
                    .tooltip(widgets::tip(tip))
                    .accessibility_id(format!("zone-{i}"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, _, cx| {
                            p.select_zone(zone, cx);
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
                        p.select_zone(zone, cx);
                        cx.notify();
                    }),
                ),
            ));
        }
        let mut strip = area(10., 371., 878., 54.).rounded(px(6.)).bg(theme::card());
        for (x, width, group) in [
            (6., 138., t!("Keys")),
            (156., 92., t!("Velocity")),
            (260., 234., t!("Sound")),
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
            (6., 46., t!("Root"), key_name(z.root)),
            (52., 46., t!("Low"), key_name(z.keys.0)),
            (98., 46., t!("High"), key_name(z.keys.1)),
            (156., 46., t!("Low"), z.velocities.0.to_string()),
            (202., 46., t!("High"), z.velocities.1.to_string()),
            (
                260.,
                70.,
                t!("Gain"),
                t!("{db} dB", db = format_args!("{:.1}", z.gain_db)),
            ),
            (330., 52., t!("Pan"), format!("{:.2}", z.pan)),
            (
                382.,
                64.,
                t!("Fine"),
                t!("{cents} ct", cents = format_args!("{:.0}", z.cents)),
            ),
            (446., 48., t!("Choke"), z.choke.to_string()),
        ];
        for (i, (x, width, title, value)) in fields.into_iter().enumerate() {
            let said = match i {
                1 => t!("Key Low"),
                2 => t!("Key High"),
                3 => t!("Velocity Low"),
                4 => t!("Velocity High"),
                _ => title,
            };
            let label = format!("{said} {value}");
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
        for (is_loop, x, width, name, on) in [
            (true, 509., 51., n!("Loop"), z.sustain.is_some()),
            (false, 564., 64., n!("Reverse"), z.reverse),
        ] {
            let label = name.look_up();
            strip = strip.child(area(x, 14., width, 26.).child(
                named(button(label, on), format!("sampler-{}", name.0), label).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_, _, _, cx| {
                        let mut next = z;
                        if is_loop {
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
        // From the right, as wide as in English or as their words need.
        let tool = |width, button| div().flex_basis(px(width)).h_full().child(button);
        let mut tools = area(638., 15., 236., 24.).flex().justify_end().gap(px(4.));
        if slicing {
            let armed = self.selection.learn == Some(id);
            let learn = if armed {
                t!("Play a key…")
            } else {
                t!("Learn Key")
            };
            let learn = named(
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
            );
            tools = tools.child(tool(78., learn));
        }
        let (map, remove) = (n!("Map from C1"), n!("Remove"));
        let map = named(
            button(map.look_up(), false).text_size(px(11.)),
            format!("sampler-{}", map.0),
            map.look_up(),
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
                .child(remove.look_up()),
            format!("sampler-{}", remove.0),
            remove.look_up(),
        )
        .hover(|s| s.text_color(theme::alarm()))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Remove(id))),
        );
        body.child(strip.child(tools.child(tool(88., map)).child(tool(62., remove))))
    }

    pub(super) fn sample_tracker(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.selection.held.is_none()
            && self.sounding.is_none()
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
                    if let Some(key) = p.sounding {
                        p.play(key, false, cx);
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
