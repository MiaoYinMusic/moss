//! The settings that not every new track needs, below the cards.

use super::*;

const LABEL: u32 = 0xc4c8c9;
/// In front of the fields on the left, and of those on the right.
const LABELS: [f32; 2] = [42.0, 101.0];
const COLOURS: [&str; theme::TRACK_COLOURS] = [
    "Blue", "Mint", "Apricot", "Purple", "Cyan", "Pink", "Lime", "Coral",
];

impl NewTrack {
    // ---- choosing ----------------------------------------------------------

    fn toggle_details(&mut self, cx: &mut Context<Self>) {
        let shown = !settings_window::shows_new_track_details(cx);
        let kept = settings_window::change_settings(cx, |s| s.new_track_details = shown);
        if let Err(problem) = kept {
            (self.document).update(cx, |w, cx| w.complain(problem, cx));
        }
        // What is folded away counts differently.
        self.change(cx, |_| ());
    }

    pub(super) fn number_changed(&mut self, cx: &mut Context<Self>) {
        let typed = self.number.read(cx).text().to_owned();
        let digits: String = typed.chars().filter(char::is_ascii_digit).take(3).collect();
        let count = digits.parse().unwrap_or(0).min(MOST_TRACKS);
        self.change(cx, |draft| draft.count = count.max(1));
        let text = match count {
            0 => String::new(),
            _ => count.to_string(),
        };
        if text != typed {
            (self.number).update(cx, |field, cx| field.set_value(text, false, cx));
        }
    }

    fn set_number(&mut self, count: u16, is_selected: bool, cx: &mut Context<Self>) {
        let text = count.clamp(1, MOST_TRACKS).to_string();
        (self.number).update(cx, |field, cx| field.set_value(text, is_selected, cx));
    }

    // ---- drawing -----------------------------------------------------------

    pub(super) fn render_disclosure(&self, cx: &Context<Self>) -> Stateful<Div> {
        const ID: &str = "new-track-details";
        let shape = match settings_window::shows_new_track_details(cx) {
            true => Icon::Chevron,
            false => Icon::ChevronRight,
        };
        let hover = rgb(0xb7e791);
        let button = div()
            .id(ID)
            .debug_selector(|| ID.into())
            .group(ID)
            .relative()
            .flex_none()
            .h(px(37.0))
            .ml(px(17.0))
            .px(px(2.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .cursor_pointer()
            .font_weight(FontWeight::MEDIUM)
            .hover(|button| button.text_color(hover))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_details(cx)))
            .child(
                icon(shape, 17.0, theme::text())
                    .mx(px(-2.0))
                    .group_hover(ID, |sign| sign.text_color(hover)),
            )
            .child("Details");
        widgets::findable(button, ID, "Details")
    }

    pub(super) fn render_details(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let automatic =
            (self.document.read(cx).session().editor()).automatic_name(self.draft.card.kind());
        (self.name).update(cx, |field, _| field.set_placeholder(automatic));
        let name = well("new-track-name", &self.name, window, cx)
            .flex_1()
            .h(px(30.0))
            .px(px(8.0))
            .rounded(px(6.0));
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(row(
                30.0,
                labelled(0, "Name", name),
                labelled(1, "Color", self.render_colours(cx)),
            ))
            .child(row(
                30.0,
                labelled(0, "Output", self.render_output(cx)),
                labelled(1, "Number of Tracks", self.render_number(window, cx)),
            ))
            .child(self.render_checks(cx))
    }

    fn render_colours(&self, cx: &Context<Self>) -> Div {
        let colours = (0..theme::TRACK_COLOURS).map(|index| Some(theme::person(index)));
        let all = [None].into_iter().chain(colours);
        div().flex_1().flex().justify_between().children(
            all.enumerate()
                .map(|(index, colour)| self.render_colour(index, colour, cx)),
        )
    }

    fn render_colour(
        &self,
        index: usize,
        colour: Option<u32>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = SharedString::from(format!("new-color-{index}"));
        let is_chosen = self.draft.colour == colour;
        let name = match index.checked_sub(1) {
            None => "Automatic",
            Some(index) => COLOURS[index],
        };
        let sign = match colour {
            None => Some(icon(Icon::Reset, 14.0, theme::text())),
            Some(_) => is_chosen.then(|| icon(Icon::Check, 15.0, rgb(0x101212).into())),
        };
        let ring = div()
            .absolute()
            .inset(px(-3.5))
            .rounded_full()
            .border(px(1.5))
            .border_color(gpui::white())
            .when(!is_chosen, |ring| {
                ring.opacity(0.0)
                    .group_hover(id.clone(), |ring| ring.opacity(1.0))
            });
        let button = div()
            .id(id.clone())
            .debug_selector(|| id.to_string())
            .group(id.clone())
            .relative()
            .flex_none()
            .size(px(18.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(rgba(0xffffff22))
            .bg(colour.map_or(theme::panel(), |colour| rgb(colour).into()))
            .shadow(vec![
                BoxShadow::new(px(0.0), px(0.0), rgba(0x00000066).into()).spread_radius(px(1.0)),
            ])
            .cursor_pointer()
            .tooltip(widgets::tip(name))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.change(cx, |draft| draft.colour = colour);
            }))
            .children(sign)
            .child(ring);
        widgets::findable(button, id, name)
    }

    fn render_output(&self, cx: &Context<Self>) -> Div {
        const HEIGHT: Pixels = px(30.0);
        let list = List::DetailsOutput;
        let is_open = self.open_list() == Some(list);
        let field = list_field(list.id(), self.list_text(list, cx), is_open)
            .h(HEIGHT)
            .bg(rgb(0x3c4042))
            .shadow(vec![
                BoxShadow::new(px(0.0), px(1.0), rgba(0x00000022).into()).blur_radius(px(2.0)),
                BoxShadow::new(px(0.0), px(1.0), rgba(0xffffff12).into()).inset(),
            ])
            .hover(|field| field.bg(rgb(0x464b4d)))
            .on_click(cx.listener(move |this, _, _, cx| this.show_list(list, cx)));
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(field)
            .when(is_open, |place| place.child(self.render_menu(HEIGHT, cx)))
    }

    fn render_number(&self, window: &Window, cx: &Context<Self>) -> Div {
        let count = self.draft.count;
        let step = |id: &'static str, name: &'static str, shape, next: u16| {
            let is_end = next == 0 || next > MOST_TRACKS;
            let colour = if is_end {
                theme::text_dim()
            } else {
                theme::text()
            };
            let button = div()
                .id(id)
                .debug_selector(|| id.into())
                .relative()
                .w(px(27.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .when(!is_end, |button| {
                    (button.cursor_pointer()).hover(|button| button.bg(rgb(0x494e50)))
                })
                .on_click(cx.listener(move |this, _, _, cx| this.set_number(next, false, cx)))
                .child(icon(shape, 16.0, colour));
            widgets::findable(button, id, name)
        };
        let digits = self.number.read(cx).text().len().max(1);
        let number = well("new-track-number", &self.number, window, cx)
            .w(px(34.0))
            .h_full()
            // A digit is 8 wide. The field begins at its left edge.
            .pl(px((32.0 - 8.0 * digits as f32) / 2.0))
            // A click is for another number.
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_number(this.draft.count, true, cx);
            }));
        div()
            .flex_none()
            .h(px(28.0))
            .flex()
            .rounded(px(6.0))
            .bg(rgb(0x3b3f41))
            .child(step("fewer-tracks", "Fewer Tracks", Icon::Minus, count - 1))
            .child(number)
            .child(step("more-tracks", "More Tracks", Icon::Plus, count + 1))
    }

    /// Only what means something for this kind of track.
    fn render_checks(&self, cx: &Context<Self>) -> Div {
        let card = self.draft.card;
        let is_off = self.cannot_record();
        let is_on = self.draft.monitoring;
        let monitoring = check("new-monitoring", "Input Monitoring", is_on, is_off).on_click(
            cx.listener(move |this, _, _, cx| {
                this.change(cx, |draft| draft.monitoring ^= !is_off);
            }),
        );
        let is_on = self.draft.armed;
        let armed = check("new-record-enable", "Record Enable", is_on, is_off).on_click(
            cx.listener(move |this, _, _, cx| {
                this.change(cx, |draft| draft.armed ^= !is_off);
            }),
        );
        row(
            16.0,
            labelled(
                0,
                "",
                div().children((card == Card::Audio).then_some(monitoring)),
            ),
            labelled(1, "", div().children((card != Card::Bus).then_some(armed))),
        )
    }
}

fn row(height: f32, left: Div, right: Div) -> Div {
    div()
        .flex_none()
        .h(px(height))
        .flex()
        .gap(px(24.0))
        .children([left, right].map(|part| part.flex_1().min_w_0()))
}

/// In the left column (0) or the right one (1).
fn labelled(column: usize, label: &'static str, content: impl IntoElement) -> Div {
    let label = div()
        .flex_none()
        .w(px(LABELS[column]))
        .text_size(px(12.0))
        .text_color(rgb(LABEL))
        .child(label);
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(label)
        .child(content)
}

/// Around a text field, which it gives the keys wherever it is pressed.
fn well(id: &'static str, field: &Entity<TextField>, window: &Window, cx: &App) -> Stateful<Div> {
    let focus = field.focus_handle(cx);
    let edge = match focus.is_focused(window) {
        true => theme::accent(),
        false => gpui::transparent_black(),
    };
    let well = div()
        .id(id)
        .debug_selector(|| id.into())
        .relative()
        .flex_none()
        .min_w_0()
        .border_1()
        .border_color(edge)
        .bg(rgb(0x151718))
        .shadow(vec![
            BoxShadow::new(px(0.0), px(1.0), rgba(0x00000044).into())
                .blur_radius(px(2.0))
                .inset(),
            under_light(),
        ])
        .on_any_mouse_down(move |_, window, cx| {
            focus.focus(window, cx);
            cx.stop_propagation();
        })
        .child(field.clone());
    widgets::findable(well, id, field.read(cx).text().to_owned())
}

fn check(id: &'static str, label: &'static str, is_on: bool, is_off: bool) -> Stateful<Div> {
    widgets::checkbox(id, is_on && !is_off)
        .gap(px(5.0))
        .text_size(px(12.0))
        .when(is_off, |check| check.opacity(0.5).cursor_default())
        .child(label)
}
