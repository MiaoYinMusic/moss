//! The panels on the right. Only messages are drawn here.

use gpui::{Context, Div, StyleRefinement, div, prelude::*, px};

use crate::file_dialogs::Wanted;
use crate::project_window::history_panel::local_time;
use crate::project_window::layout::Side;
use crate::project_window::{ImportFrom, ProjectWindow};
use crate::{widgets, widgets::theme};

impl ProjectWindow {
    pub fn render_side(&mut self, side: Side, cx: &mut Context<Self>) -> Div {
        // What is on the screen counts as read.
        if side == Side::Messages {
            self.document.update(cx, |w, _| w.notices.read());
        }
        let full = StyleRefinement::default().size_full();
        let panel = match side {
            Side::Audio => div()
                .on_drop(cx.listener(|this, files: &gpui::ExternalPaths, _, cx| {
                    this.import(files.paths(), ImportFrom::Panel(Wanted::Audio), cx);
                }))
                .child(self.audio_panel.clone().cached(full)),
            Side::People => div().child(self.people_panel.clone().cached(full)),
            Side::History => div().child(self.history.clone().cached(full)),
            Side::Messages => self.render_messages(cx),
        };
        div()
            .debug_selector(|| "side".into())
            .flex_none()
            .w(px(side.width()))
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::panel())
            .border_l_1()
            .border_color(theme::border())
            .child(panel.flex_1().min_h_0())
    }

    fn render_messages(&self, cx: &Context<Self>) -> Div {
        let notices = &self.document.read(cx).notices;
        let dim = || div().text_xs().text_color(theme::text_dim());
        let is_empty = notices.newest_first().next().is_none();
        // The banner expires. Keep its action on the most recent warning.
        let mut blocked = self.document.read(cx).session().monitoring_blocked();
        let rows = notices.newest_first().map(|notice| {
            let offer = blocked && notice.text.as_ref() == moss_project_session::MONITORING_NOTICE;
            blocked &= !offer;
            let (_, time) = local_time(notice.at);
            div()
                .py_2()
                .border_b_1()
                .border_color(theme::divider())
                .child(dim().child(time))
                .child(
                    div()
                        .when(notice.is_problem, |text| text.text_color(theme::alarm()))
                        .child(notice.text.clone()),
                )
                .when(offer, |row| {
                    row.child(Self::monitor_anyway_button("message-monitor-anyway", cx))
                })
        });
        let header = widgets::panel_title("Messages");
        div().flex().flex_col().child(header).child(
            div()
                .id("messages")
                .debug_selector(|| "messages".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px_3()
                .when(is_empty, |list| {
                    list.child(dim().py_2().child("Moss has had nothing to say so far."))
                })
                .children(rows),
        )
    }
}
