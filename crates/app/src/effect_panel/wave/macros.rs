//! The four macros: large knobs that a person gives names to. Sources move other knobs, and these
//! move many at once.

use super::*;
use widgets::parameters::{around, ring};

/// The text field for the name of a macro has an id behind these, which no knob has.
const NAMES: u16 = 1;

impl Panel {
    /// Below the Stage, or small beside it.
    pub(super) fn macros(&self, body: Div, cx: &Context<Self>) -> Div {
        let is_large = !self.wave.has_small_stage();
        let frame = if is_large { MACROS } else { SMALL_MACROS };
        let width = frame.2 / 4.;
        let lines = (1..4).map(|n| {
            let line = area(width * n as f32, frame.3 * 0.2, 1., frame.3 * 0.6);
            line.bg(theme::divider())
        });
        let macros = (0..4).map(|n| {
            let cell = area(width * n as f32, 0., width, frame.3);
            cell.child(self.one_macro(n, width, cx))
        });
        body.child(card(frame, t!("Macros")).children(lines).children(macros))
    }

    /// In a cell so wide.
    pub(super) fn one_macro(&self, n: usize, width: f32, cx: &Context<Self>) -> Div {
        let is_large = width > 200.;
        let params = self.parameters.read(cx);
        let id = 4010 + n as u16;
        let name = self.macro_name(n);
        let field = NAMES + n as u16;
        let title = match params.editor(field) {
            Some(editor) => div().w(px(150_f32.min(width - 6.))).child(editor),
            None => {
                let shown = name.clone();
                let title = div()
                    .px(px(8.))
                    .max_w(px(170_f32.min(width - 10.)))
                    .rounded(px(4.))
                    .cursor_text();
                let title = title.child(div().truncate().child(name.clone()));
                let label = t!("Rename {name}", name);
                let title =
                    widgets::findable(title.relative(), format!("macro-name-{n}"), label.clone())
                        .debug_selector(move || format!("macro-name-{n}"))
                        .id(("macro-name", n))
                        .accessibility_id(format!("macro-name-{n}"))
                        .role(gpui::Role::Button)
                        .aria_label(label)
                        .hover(|s| s.bg(theme::control_hover()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |p, _, w, cx| {
                                let old = shown.clone();
                                p.open_field(field, shown.clone(), w, cx, move |p, name, cx| {
                                    // Meanwhile somebody else can have loaded another sound.
                                    if name != old {
                                        let (slot, name) = (p.data.slot, name.to_owned());
                                        cx.emit(PanelEvent::NameMacro { slot, n, name });
                                    }
                                    true
                                });
                                cx.notify();
                            }),
                        );
                // Beside the name, which stays in the middle.
                let grip = area(-8., 4., 7., 12.).child(self.own_grip(7 + n, cx));
                let title = div().relative().child(title).child(grip);
                div().flex().justify_center().child(title)
            }
        };
        let moves = self.moves(n);
        let unit = parameter(id).to_unit(params.value(id)) as f32;
        let (size, line) = if is_large { (90., 4.5) } else { (52., 3.5) };
        let picture = canvas(
            |_, _, _| (),
            move |b, (), w, _| match is_large {
                true => large_ring(b, unit, line, w),
                false => ring(b, unit, line, w),
            },
        );
        let value = div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD);
        let value = match params.editor(id) {
            Some(editor) => div().w(px(80.)).child(editor),
            None => value.child(said(params, id)),
        };
        let knob = centered().relative().flex_col().px(px(16.)).rounded(px(5.));
        let knob = knob
            .cursor(CursorStyle::ResizeUpDown)
            .child(picture.size(px(size)))
            .children(params.mark(id));
        let knob = params
            .knob(knob, id)
            .aria_label(name)
            .aria_description(moves.clone());
        let text = if is_large { 13. } else { 12. };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(if is_large { 5. } else { 7. }))
            .child(
                div()
                    .h(px(20.))
                    .text_size(px(text))
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .child(knob.hover(lit_softly))
            .child(div().h(px(18.)).child(value))
            .when(is_large, |d| {
                let line = div().max_w(px(240.)).truncate().text_size(px(11.));
                d.child(line.text_color(theme::text_dim()).child(moves))
            })
    }

    fn macro_name(&self, n: usize) -> String {
        let given = &self.data.wave.sound.macros[n];
        match given.is_empty() {
            true => name_of(parameter(4010 + n as u16)).into(),
            false => given.clone(),
        }
    }

    pub(super) fn source_name(&self, source: usize) -> String {
        let Some(&own) = SOURCES.get(source) else {
            // Only a newer Moss can name it.
            return t!("Unknown").into();
        };
        let is_it = |n: &usize| own == parameter(4010 + *n as u16).name;
        let of_macro = (0..4).find(is_it).map(|n| self.macro_name(n));
        of_macro.unwrap_or_else(|| words::text("", own).into())
    }

    /// What lies above the controls follows them.
    pub(in crate::effect_panel) fn follow_rings(&self, cx: &mut Context<Self>) {
        let Some(rings) = &self.rings else { return };
        let names = (0..SOURCES.len()).map(|source| self.source_name(source));
        let names = names.collect();
        let amounts = self.amounts.as_ref();
        let turned = amounts.and_then(|amounts| amounts.read(cx).in_hand());
        // The Matrix shows each amount.
        let turned = turned.filter(|_| self.wave.page != Page::Matrix);
        rings.update(cx, |rings, cx| {
            (rings.names, rings.turned) = (names, turned);
            cx.notify();
        });
    }

    /// What a macro moves, such as “Filter Cutoff and 2 more”.
    fn moves(&self, n: usize) -> String {
        let own = parameter(4010 + n as u16).name;
        let is_this = |source: usize| SOURCES.get(source) == Some(&own);
        let moves = self.data.wave.modulations.iter();
        let moves = moves.filter(|m| is_this(m.source) || m.via.is_some_and(is_this));
        let mut moves: Vec<_> = moves.collect();
        // The first is the one that it moves most.
        moves.sort_by(|a, b| b.amount.abs().total_cmp(&a.amount.abs()));
        let first = moves.first().and_then(|m| {
            let target = knob_title(TARGETS[m.target])?;
            // As Via it turns up how much another source moves the knob.
            Some(match is_this(m.source) {
                true => target,
                false => t!(
                    "{source} to {target}",
                    source = self.source_name(m.source),
                    target
                ),
            })
        });
        match (first, moves.len()) {
            (None, _) => t!("Moves nothing yet").into(),
            (Some(first), 1) => first,
            (Some(first), all) => format!("{first} {}", t!("and {more} more", more = all - 1)),
        }
    }
}

/// A knob with marks around it.
fn large_ring(b: Rect, unit: f32, line: f32, w: &mut Window) {
    const MARKS: usize = 30;
    let inside = Rect::centered_at(b.center(), size(px(76.), px(76.)));
    ring(inside, unit, line, w);
    for n in 0..=MARKS {
        let at = n as f32 / MARKS as f32;
        let (end, color) = match n % 5 {
            0 => (44.5, theme::text_dim()),
            _ => (42.5, theme::text_dim().opacity(0.45)),
        };
        let mark = [around(b, at, 40.5), around(b, at, end)];
        paint::path(w, mark, 1.2, color);
    }
}
