//! Draw the Synth and its preset menu, and follow the Sampler selection.

use super::*;
#[path = "waveform.rs"]
pub(super) mod waveform;
use moss_project_model::ZoneId;
use widgets::parameters::button;
use widgets::{MenuLine, Menus};

#[derive(Default)]
pub(super) struct Selection {
    /// The next key is for this slice.
    pub(super) learn: Option<ZoneId>,
    menu: bool,
    menu_keys: widgets::MenuKeys,
    pub(super) held: Option<ZoneId>,
}

/// Which sample is open after the song has changed: one that is new, or what is left of the one
/// that was open. `None` is the first. What somebody else adds does not take the sample out of the
/// hand.
fn next_zone(
    chosen: Option<ZoneId>,
    [old, new]: [&[&ZoneView]; 2],
    is_held: bool,
) -> Option<ZoneId> {
    let is_in = |all: &[&ZoneView], id| all.iter().any(|view| view.id == id);
    let added = new.iter().filter(|view| !is_in(old, view.id));
    let find = |id| old.iter().find(|view| view.id == id);
    if let Some(added) = added.min_by_key(|view| view.zone.start)
        && !is_held
    {
        let shown = chosen.and_then(find).or(old.first());
        let is_kept = old.iter().all(|view| is_in(new, view.id));
        if is_kept || shown.is_none_or(|view| !is_in(new, view.id)) {
            return Some(added.id);
        }
    } else if let Some(id) = chosen
        && !is_in(new, id)
        && let Some(old) = find(id)
    {
        let has_its_start = |view: &&&ZoneView| {
            let (old, zone) = (old.zone, view.zone);
            zone.file == old.file && zone.start <= old.start && zone.end > old.start
        };
        return new.iter().find(has_its_start).map(|view| view.id);
    }
    chosen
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
pub(super) fn preset_name(name: &'static str) -> &'static str {
    widgets::words::text("preset", name)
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
    pub(super) fn preset_chosen(&self, cx: &App) -> (String, bool) {
        let (all, now) = (self.preset_list(cx), &self.data.sound);
        // Until the files are read, only ours are known.
        let ours = self.data.effect.presets().iter();
        let ours = ours.filter(|_| all.is_empty());
        let all: Vec<_> = all.iter().map(|it| &it.preset).chain(ours).collect();
        match preset_there(&all, now) {
            Some((at, is_edited)) => (presets::name_and_use(all[at]).0.to_owned(), is_edited),
            None if now.name.is_empty() => (t!("Presets").to_owned(), false),
            None => (now.name.clone(), false),
        }
    }

    pub(super) fn preset_button(&self, cx: &Context<Self>) -> Option<gpui::Stateful<Div>> {
        if self.is_wave() {
            return None;
        }

        let (name, edited) = self.preset_chosen(cx);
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
                self.envelope_cards(body, 265., cx).children(
                    rows.into_iter()
                        .map(|(y, name, ids)| params.card(area(10., y, 878., 106.), name, &ids)),
                )
            }
            Instrument::WaveSynth => self.wave_page(cx),
            Instrument::Drums | Instrument::Sampler => unreachable!("its family draws it"),
        }
    }
    pub(super) fn learn_key(&mut self, key: u8, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.selection.learn.take() else {
            let learns = |live: &family::live::Live| live.learns(key);
            let open = self
                .family
                .as_ref()
                .and_then(|(_, live)| learns(live.read(cx)));
            let open = open.filter(|open| *open != self.open);
            if let Some(open) = open {
                self.show(open, cx);
            }
            return open.is_some();
        };
        cx.notify();
        if !self.data.zones.iter().any(|s| s.id == id) {
            return false;
        }
        cx.emit(PanelEvent::Slice(
            id,
            moss_project_model::SliceEdit::Key(key),
        ));
        true
    }
    /// The next key and the hits that come belong to this song alone.
    pub(super) fn stop_waiting(&mut self, cx: &mut Context<Self>) {
        self.selection.learn = None;
        self.forget_cut(cx);
        cx.notify();
    }

    /// Before the window gets this data.
    pub(super) fn sync_zones(&mut self, data: &PanelData, cx: &mut Context<Self>) {
        if self.data.effect != Face::Instrument(Instrument::Sampler) {
            return;
        }
        let open = sampler::sample(&self.data, self.open);
        let now = open.map(|view| view.id);
        let numbers = self.numbers.as_ref();
        let is_held = self.gesture.is_some()
            || numbers.is_some_and(|set| set.read(cx).in_use().iter().any(Option::is_some));
        let old = self.data.samples().collect::<Vec<_>>();
        let new = data.samples().collect::<Vec<_>>();
        let mut next = next_zone(now, [&old, &new], is_held);
        let find = |id| new.iter().copied().find(|view| view.id == id);
        let changed = |before: &ZoneView| {
            let saved = |view: &ZoneView| (view.zone, view.bounce, view.release, view.turn_of);
            find(before.id)
                .is_none_or(|after| saved(before) != saved(after) || before.name != after.name)
        };
        // Each number of the page Sample goes into the zone of now when the hand lets go. But a
        // place counts from where it was, and it would undo what somebody else has done.
        let slices = |data: &PanelData| {
            let all = data.zones.iter().map(|view| (view.id, view.zone));
            let set = open.map(|view| moss_project_model::slice_set(view.id, all));
            set.into_iter()
                .flatten()
                .map(|(id, zone)| (id, zone.start, zone.end))
                .collect::<Vec<_>>()
        };
        // The fade lies on the other side of the loop in a sample that plays backwards.
        let pulls_fade =
            numbers.is_some_and(|set| set.read(cx).holds(sampler::controls::CROSSFADE));
        let places = |view: &ZoneView| {
            let zone = &view.zone;
            let ends = (zone.start, zone.end);
            let way = pulls_fade.then_some(zone.reverse);
            (zone.file, ends, zone.sustain, zone.crossfade, way)
        };
        let is_moved = open.is_some_and(|open| find(open.id).map(places) != Some(places(open)));
        // On the map each slice is a zone for itself.
        let is_slicing =
            self.open.page == sampler::SAMPLE && sampler::mode_now(self, cx) == sampler::SLICE;
        let is_cut = is_slicing && slices(&self.data) != slices(data);
        let mut changed_in_hand = is_held && (is_moved || is_cut);
        if now.and_then(find).is_none()
            && let Some(first) = open.and_then(|view| view.turn_of).and_then(find)
        {
            next = Some(first.id);
        }
        if self.open.page == sampler::MAPPING
            && let Some(before) = sampler::mapping::selected(&self.data, self.open)
        {
            match find(before.id) {
                None => next = sampler::mapping::after_removal(&self.data, data, before.id),
                Some(after) => {
                    changed_in_hand |= is_held && (changed(before) || open.is_some_and(changed));
                    next = next.or(Some(after.id));
                }
            }
        }
        if next != now || changed_in_hand {
            // What is in the hand is no number of the sample that comes.
            self.give_up_numbers(cx);
            self.let_go(false, cx);
        }
        self.open.chosen = next.map(ZoneId::raw);
    }

    fn envelope_cards(&self, mut body: Div, y: f32, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        for (x, title, ids) in [
            (10., t!("Filter Envelope"), [2010, 2011, 2012, 2013]),
            (453., t!("Amp Envelope"), [2006, 2007, 2008, 2009]),
        ] {
            let dim = ids[0] == 2010 && self.value(2000, cx) == 3.;
            let card = area(x, y, 435., 134.);
            body = body.child(params.envelope_card(card, title, ids, dim));
        }
        body
    }
}
