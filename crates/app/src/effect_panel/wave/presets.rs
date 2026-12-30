//! The Wave Synth's preset frames, sound card and wavetable preparation.

use super::super::presets::{FormPlaces, Places, Shelves, Sizes, category_name};
use super::*;
use crate::widgets::words::Text;
use moss_project_session::wave_synth::{is_prepared, prepare, table_sketch};

pub(in crate::effect_panel) const PLACES: Places = Places {
    whole: (12., 164., 1040., 496.),
    shelves: Shelves::Wave {
        first: (12., 12., 189., 32.),
        first_step: 35.,
        categories: (12., 129., 189., 32.),
        category_step: 35.5,
        dividers: [(16., 122., 181., 1.), (213., 0., 1., 496.)],
    },
    search: (230., 12., 794., 30.),
    list: (230., 54., 794., 420.),
    columns: 2,
    column_gap: 16.,
    row: 30.,
    row_gap: 0.,
    background: None,
    buttons: None,
    sizes: Sizes::WAVE,
};
pub(super) const NAME: Frame = (26., 56., 480., 32.);
const MACRO: f32 = 90.;

/// The categories of Wave Synth presets.
const CATEGORIES: [Text; 10] = [
    n!("Bass" as category),
    n!("Lead" as category),
    n!("Pad" as category),
    n!("Keys" as category),
    n!("Pluck" as category),
    n!("Strings" as category),
    n!("Brass" as category),
    n!("Bell" as category),
    n!("FX" as category),
    n!("Other" as category),
];

pub(in crate::effect_panel) fn preset_category(index: usize) -> &'static str {
    category_name(CATEGORIES[index].0)
}

pub(in crate::effect_panel) fn preset_sketch(values: &BTreeMap<u16, f64>) -> Vec<f32> {
    let [a, b] = [0, 1].map(oscillator_id);
    let id = if values[&a] == 0. && values[&b] != 0. {
        b
    } else {
        a
    };
    table_sketch(values[&(id + 1)] as usize, values[&(id + 2)], 64)
}

impl Panel {
    pub(in crate::effect_panel) fn open_wave_presets(&mut self, cx: &mut Context<Self>) {
        self.go(self.wave.at(Page::Presets), cx);
    }

    pub(in crate::effect_panel) fn close_wave_presets(&mut self, cx: &mut Context<Self>) {
        self.go(self.wave.at(Page::Sound), cx);
    }

    pub(in crate::effect_panel) fn prepare_wave_preset(
        &mut self,
        preset: &InstrumentPreset,
        event: PanelEvent,
        cx: &mut Context<Self>,
    ) {
        let Ok(sound) = preset.sound() else { return };
        let knobs = sound.values.iter().map(|(&id, &value)| (id, value));
        let missing: Vec<_> = knobs
            .filter(|&(id, value)| !is_prepared(id, value))
            .collect();
        let tables = if missing.is_empty() {
            cx.emit(event);
            None
        } else {
            // The old sound plays while the tables are made for the new one.
            let tables = cx.background_spawn(async move {
                for (id, value) in missing {
                    prepare(id, value);
                }
            });
            Some(cx.spawn(async move |panel, cx| {
                tables.await;
                panel
                    .update(cx, |p, cx| {
                        if let Some((_, tables)) = &mut p.loading {
                            *tables = None;
                        }
                        cx.emit(event);
                    })
                    .ok();
            }))
        };
        self.loading = Some((preset.name.clone(), tables));
    }

    /// On the Stage. The large one has the name, its star and the arrows, a small one the way back.
    pub(super) fn stage_title(&self, cx: &Context<Self>) -> Div {
        let all = self.preset_list(cx);
        let (name, is_edited) = self.sound_name(&all);
        let edited = is_edited.then(|| {
            let edited = div().flex_none().text_color(theme::text_dim());
            edited.text_size(px(12.)).child(t!("(Edited)"))
        });
        let line = div().size_full().flex().items_center();
        let face = div().h_full().flex().items_center().rounded(px(6.));
        let face = face.cursor_pointer().hover(lit_softly);
        let bold = |text: String, size| {
            let text = div().min_w_0().truncate().child(text);
            text.text_size(px(size)).font_weight(FontWeight::SEMIBOLD)
        };
        if self.wave.page != Page::Sound {
            let text = match self.wave.page {
                Page::Presets => t!("Sound" as synth).into(),
                _ => name,
            };
            let edited = edited.filter(|_| self.wave.page != Page::Presets);
            let face = face.px(px(6.)).gap(px(6.));
            let face = face.child(icon(Icon::Back, 13., theme::text()));
            let face = face.child(bold(text, 13.)).children(edited);
            let open = self.wave.at(Page::Sound);
            let back = self.opens(face, "stage", t!("Back"), open, cx).w_auto();
            return area(20., 49., 316., 24.).child(line.child(back.max_w_full()));
        }
        let open = face.px(px(8.)).gap(px(8.)).max_w(px(330.));
        let open = open.child(bold(name, 22.).line_height(px(28.)));
        let open = open.children(edited);
        let open = open.child(icon(Icon::Chevron, 16., theme::text()));
        let open = named(open, "preset-name".into(), self.sound_said(&all)).w_auto();
        let open = open.on_mouse_down(
            MouseButton::Left,
            cx.listener(|p, _, w, cx| p.browse(w, cx)),
        );
        let star = self.loaded(&all).map(|n| {
            let star = self.star_of(&all[n].preset, 18., cx);
            div().ml(px(8.)).child(star)
        });
        let arrow = |id: &'static str, text: &'static str, sign, back| {
            let face = button("", false).child(icon(sign, 14., theme::text()));
            let arrow = named(face, id.into(), text).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, _, w, cx| p.step(back, w, cx)),
            );
            let arrow = arrow.hover(|s| s.bg(theme::control_hover()));
            div().flex_none().size(px(28.)).child(arrow)
        };
        let arrows = div().ml(px(14.)).flex().gap(px(2.));
        let arrows = arrows
            .child(arrow(
                "preset-previous",
                t!("Previous Preset"),
                Icon::Back,
                true,
            ))
            .child(arrow(
                "preset-next",
                t!("Next Preset"),
                Icon::ChevronRight,
                false,
            ));
        let line = line.child(open).children(star).child(arrows);
        placed(NAME).child(line)
    }

    /// The name of the sound, its macros, and the buttons that save it, or the form for that.
    pub(super) fn sound_card(&self, body: Div, cx: &Context<Self>) -> Div {
        if let Some(form) = self.preset_form(SMALL_MACROS, FormPlaces::WAVE, cx) {
            return body.child(form);
        }
        let all = self.preset_list(cx);
        let (name, is_edited) = self.sound_name(&all);
        let loaded = self.loaded(&all).map(|n| &all[n].preset);
        let title = div().min_w_0().truncate().text_size(px(18.));
        let title = title.line_height(px(24.)).font_weight(FontWeight::SEMIBOLD);
        let line = area(16., 32., 214., 26.).flex().items_center().gap(px(6.));
        let title = title
            .id("preset-sound")
            .role(gpui::Role::Note)
            .aria_label(self.sound_said(&all));
        let line = line.child(title.child(name));
        let line = line.children(loaded.map(|it| self.star_of(it, 16., cx)));
        let from = loaded.map(|it| {
            let from = if it.is_own() {
                t!("My Presets")
            } else {
                "Moss"
            };
            let divider = div().w(px(1.)).h(px(12.)).bg(theme::divider());
            let edited = is_edited.then(|| t!("(Edited)"));
            area(16., 62., 214., 16.)
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(theme::text_dim())
                .child(category_name(it.category()))
                .child(divider)
                .child(from)
                .children(edited)
        });
        let macros = (0..4).map(|n| {
            let cell = area(230. + MACRO * n as f32, 0., MACRO, SMALL_MACROS.3);
            cell.child(self.one_macro(n, MACRO, cx))
        });
        let press =
            |id: &'static str, text, y, does: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                let button = named(button(text, false), id.into(), text);
                let button = button
                    .hover(|s| s.bg(theme::control_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, w, cx| does(p, w, cx)),
                    );
                area(596., y, 90., 24.).child(button)
            };
        let save = press("preset-save", t!("Save"), 29., Self::save);
        let save_as = press("preset-save-as", t!("Save As…"), 59., |p, w, cx| {
            p.open_form(None, w, cx);
        });
        let sound = card(SMALL_MACROS, t!("Sound" as synth));
        let sound = sound.child(line).children(from).children(macros);
        body.child(sound.child(save).child(save_as))
    }
}
