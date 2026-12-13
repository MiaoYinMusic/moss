//! The panels on the right: what Logic does not have. People and history are views
//! of their own; the messages are drawn here.

use gpui::{Context, Div, StyleRefinement, div, prelude::*, px};

use crate::history_panel::local_time;
use crate::layout::{SIDE_WIDTH, Side};
use crate::shell::Shell;
use crate::{theme, ui};

impl Shell {
    pub fn render_side(&mut self, side: Side, cx: &mut Context<Self>) -> Div {
        // What is on the screen counts as read.
        let unread = self.document.update(cx, |w, _| {
            if side == Side::Messages {
                w.notices.read();
            }
            w.notices.unread()
        });
        let tabs = Side::ALL.map(|tab| {
            let label = match (tab, unread) {
                (Side::Messages, 1..) => format!("{} · {unread}", tab.label()),
                _ => tab.label().to_owned(),
            };
            ui::toggle(tab.label(), label, side == tab)
                .flex_1()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.layout.show_side(tab);
                    cx.notify();
                }))
        });
        let full = StyleRefinement::default().size_full();
        let panel = match side {
            Side::People => div().child(self.people_panel.clone().cached(full)),
            Side::History => div().child(self.history.clone().cached(full)),
            Side::Messages => self.render_messages(cx),
        };
        div()
            .debug_selector(|| "side".into())
            .flex_none()
            .w(px(SIDE_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::panel())
            .border_l_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex_none()
                    .h(px(32.0))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .border_b_1()
                    .border_color(theme::border())
                    .children(tabs),
            )
            .child(panel.flex_1().min_h_0())
    }

    fn render_messages(&self, cx: &Context<Self>) -> Div {
        let notices = &self.document.read(cx).notices;
        let dim = || div().text_xs().text_color(theme::text_dim());
        let is_empty = notices.newest_first().next().is_none();
        let rows = notices.newest_first().map(|notice| {
            let (_, time) = local_time(notice.at);
            div()
                .py_2()
                .border_b_1()
                .border_color(theme::border())
                .child(dim().child(time))
                .child(
                    div()
                        .when(notice.is_problem, |text| text.text_color(theme::playhead()))
                        .child(notice.text.clone()),
                )
        });
        div().child(
            div()
                .id("messages")
                .debug_selector(|| "messages".into())
                .size_full()
                .overflow_y_scroll()
                .px_2()
                .when(is_empty, |list| {
                    list.child(dim().py_2().child("Moss has had nothing to say so far."))
                })
                .children(rows),
        )
    }
}
