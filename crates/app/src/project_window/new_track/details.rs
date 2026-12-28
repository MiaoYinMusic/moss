//! The settings that not every new track needs, below the cards.

use super::*;

/// The labels in front of the fields on the left, and of those on the right.
const LEFT: f32 = 42.0;
const RIGHT: f32 = 101.0;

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
            .child(t!("Details"));
        widgets::findable(button, ID, t!("Details"))
    }

    pub(super) fn render_details(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let automatic =
            (self.document.read(cx).session().editor()).automatic_name(self.draft.card.kind());
        (self.name).update(cx, |field, _| field.set_placeholder(automatic));
        let name = cards::well("new-track-name", &self.name, window, cx)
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
                cards::labelled(LEFT, t!("Name"), name),
                cards::labelled(RIGHT, t!("Color"), self.render_colours(cx)),
            ))
            .child(row(
                30.0,
                cards::labelled(LEFT, t!("Output"), self.render_output(cx)),
                cards::labelled(
                    RIGHT,
                    t!("Number of Tracks"),
                    self.render_number(window, cx),
                ),
            ))
            .child(self.render_checks(cx))
    }

    fn render_colours(&self, cx: &Context<Self>) -> Div {
        let choose = |this: &mut Self, colour, cx: &mut Context<Self>| {
            this.change(cx, |draft| draft.colour = colour);
        };
        let dots = cards::colour_dots(self.draft.colour, choose, cx);
        div().flex_1().flex().justify_between().children(dots)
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
        let number = cards::well("new-track-number", &self.number, window, cx)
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
            .child(step(
                "fewer-tracks",
                t!("Fewer Tracks"),
                Icon::Minus,
                count - 1,
            ))
            .child(number)
            .child(step(
                "more-tracks",
                t!("More Tracks"),
                Icon::Plus,
                count + 1,
            ))
    }

    /// Only what means something for this kind of track.
    fn render_checks(&self, cx: &Context<Self>) -> Div {
        let card = self.draft.card;
        let is_off = self.cannot_record();
        let is_on = self.draft.monitoring;
        let monitoring = check("new-monitoring", t!("Input Monitoring"), is_on, is_off).on_click(
            cx.listener(move |this, _, _, cx| {
                this.change(cx, |draft| draft.monitoring ^= !is_off);
            }),
        );
        let is_on = self.draft.armed;
        let armed = check("new-record-enable", t!("Record Enable"), is_on, is_off).on_click(
            cx.listener(move |this, _, _, cx| {
                this.change(cx, |draft| draft.armed ^= !is_off);
            }),
        );
        row(
            16.0,
            cards::labelled(
                LEFT,
                "",
                div().children((card == Card::Audio).then_some(monitoring)),
            ),
            cards::labelled(
                RIGHT,
                "",
                div().children((card != Card::Bus).then_some(armed)),
            ),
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

fn check(id: &'static str, label: &'static str, is_on: bool, is_off: bool) -> Stateful<Div> {
    widgets::checkbox(id, is_on && !is_off)
        .gap(px(5.0))
        .text_size(px(12.0))
        .when(is_off, |check| check.opacity(0.5).cursor_default())
        .child(label)
}
