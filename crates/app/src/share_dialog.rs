//! File > Share and the control bar button. Only the host can stop sharing.

use crate::icons::{Icon, icon};
use crate::people_panel::PersonData;
use crate::ui::Floating;
use crate::{theme, ui};
use gpui::{
    ClipboardItem, Context, Div, EventEmitter, FocusHandle, MouseButton, Stateful, Window, div,
    prelude::*, px,
};

#[derive(Default, Clone, PartialEq, Eq)]
pub enum ShareState {
    #[default]
    NotShared,
    Connecting,
    Connected,
    Offline {
        reason: String,
    },
    Refused {
        reason: String,
    },
}

#[derive(Default, Clone, PartialEq)]
pub struct ShareData {
    pub state: ShareState,
    pub unsent: usize,
    pub invite: Option<String>,
    pub people: Vec<PersonData>,
    pub is_host: bool,
}

impl ShareData {
    pub fn connection(&self) -> String {
        let status = match &self.state {
            ShareState::NotShared => return "Not shared".into(),
            ShareState::Connecting => "Connecting…".to_owned(),
            ShareState::Connected => "Connected".to_owned(),
            ShareState::Offline { reason } => format!("Offline. {reason}"),
            ShareState::Refused { reason } => format!("Not connected. {reason}"),
        };
        match self.unsent {
            0 if self.state == ShareState::Connected => format!("{status} · All changes sent"),
            0 => status,
            1 => format!("{status} · 1 change waiting to send"),
            count => format!("{status} · {count} changes waiting to send"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareEvent {
    Share,
    StopSharing,
    Close,
}

/// Attach the same click handler as File > Share. The faces or the icon are enough
/// where there is no room for the word.
pub fn share_button(people: &[PersonData], has_word: bool) -> Stateful<Div> {
    let online = people.iter().filter(|person| person.online);
    let count = online.clone().count();
    ui::bar_text("show-share", if has_word { "Share" } else { "" }, None)
        .when(!has_word, |button| button.gap_0().px(px(8.0)))
        // Nobody can be here yet, so this is what to do about it.
        .when(count == 0, |button| {
            button
                .text_color(theme::accent())
                .child(icon(Icon::Invite, 17.0, theme::accent()))
                .flex_row_reverse()
        })
        .when(count > 0, |button| button.pr(px(4.0)))
        .child(
            div()
                .flex()
                .children(online.take(3).enumerate().map(|(index, person)| {
                    // Like cards in a hand.
                    let badge = person.badge().border_2().border_color(theme::capsule());
                    badge.size(px(26.0)).when(index > 0, |b| b.ml(px(-6.0)))
                })),
        )
        .when(count > 3, |button| button.child(format!("+{}", count - 3)))
}

pub struct ShareDialog {
    data: ShareData,
    focus: FocusHandle,
    /// The whole project was sent. Whoever joined earlier would see it fill up.
    is_complete: bool,
    copied: bool,
    confirming: bool,
}

impl EventEmitter<ShareEvent> for ShareDialog {}

impl ShareDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            data: ShareData::default(),
            focus,
            is_complete: false,
            copied: false,
            confirming: false,
        }
    }

    pub fn set_data(&mut self, data: ShareData, cx: &mut Context<Self>) {
        if self.data == data {
            return;
        }
        if self.data.invite != data.invite || data.state == ShareState::NotShared {
            self.copied = false;
            self.confirming = false;
            self.is_complete = false;
        }
        // Edits that come later do not take the invitation away again.
        self.is_complete |= data.state == ShareState::Connected && data.unsent == 0;
        self.confirming &= data.is_host;
        self.data = data;
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.confirming {
            self.confirming = false;
            cx.notify();
        } else {
            cx.emit(ShareEvent::Close);
        }
    }

    fn shared(&self, cx: &Context<Self>) -> Div {
        let colour = match self.data.state {
            ShareState::Connected => theme::accent(),
            ShareState::Connecting => theme::text(),
            ShareState::Offline { .. } => theme::cycle(),
            ShareState::Refused { .. } => theme::alarm(),
            ShareState::NotShared => return div(),
        };
        let message = self.data.connection();
        let people = &self.data.people;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_h_0()
            .child(div().text_color(colour).child(message))
            .when(!self.is_complete, |shared| {
                let wait = "The invitation appears here when the whole project is sent.";
                shared.child(div().text_color(theme::text_dim()).child(wait))
            })
            .children(
                self.data
                    .invite
                    .as_ref()
                    .filter(|_| self.is_complete)
                    .map(|invite| {
                        div()
                            .flex_none()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .rounded_md()
                                    .bg(theme::lcd())
                                    .px_2()
                                    .py_1()
                                    .text_xs()
                                    .truncate()
                                    .child(invite.clone()),
                            )
                            .child(
                                ui::button(
                                    "copy-invite",
                                    if self.copied { "Copied" } else { "Copy" },
                                )
                                .w(px(68.))
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        if let Some(link) = &this.data.invite {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                link.clone(),
                                            ));
                                            this.copied = true;
                                            cx.notify();
                                        }
                                    },
                                )),
                            )
                    }),
            )
            .child(
                div()
                    .id("shared-people")
                    .min_h_0()
                    .max_h(px(156.))
                    .overflow_y_scroll()
                    .when(people.is_empty(), |list| {
                        list.child(
                            div()
                                .text_color(theme::text_dim())
                                .child("No one is here yet."),
                        )
                    })
                    .children(people.iter().map(PersonData::row)),
            )
    }

    fn actions(&self, cx: &Context<Self>) -> Div {
        let row = div()
            .flex_none()
            .flex()
            .gap_2()
            .items_center()
            .justify_end();
        let cancel = |label| {
            ui::button("share-close", label).on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
        };
        if self.confirming {
            return row.child(cancel("Cancel")).child(
                ui::button("confirm-stop", "Stop Sharing")
                    .text_color(theme::alarm())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.confirming && this.data.is_host {
                            this.confirming = false;
                            cx.emit(ShareEvent::StopSharing);
                            cx.notify();
                        }
                    })),
            );
        }
        if self.data.state == ShareState::NotShared {
            return row.child(cancel("Cancel")).child(
                ui::primary("share", "Share")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ShareEvent::Share))),
            );
        }
        row.when(self.data.is_host, |row| {
            row.child(
                ui::button("stop-sharing", "Stop Sharing…").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.confirming = true;
                        cx.notify();
                    },
                )),
            )
        })
        .child(div().flex_1())
        .child(cancel("Done"))
    }
}

impl Render for ShareDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = div().occlude().w(px(420.)).max_w_full().max_h_full()
            .flex().flex_col().gap_3().p_4().floating()
            .track_focus(&self.focus).key_context("TextField")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !event.is_held {
                    this.cancel(cx);
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD)
                .child(if self.confirming { "Stop Sharing?" } else { "Share Project" }))
            .child(if self.confirming {
                div().child("Other windows will disconnect. They’ll keep their local copies.")
            } else if self.data.state == ShareState::NotShared {
                div().child("Others can arrange and record. They hear your plug-ins as audio and cannot change their settings.")
            } else {
                self.shared(cx)
            })
            .when(!self.confirming, |dialog| dialog.child(div().text_xs().text_color(theme::text_dim())
                .child("For now only Moss windows on this Mac can join.")))
            .child(self.actions(cx));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::shade())
            .flex()
            .items_center()
            .justify_center()
            .p_2()
            .text_size(px(13.0))
            .text_color(theme::text())
            .child(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, size};

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let p = cx.debug_bounds(id).unwrap().center();
        cx.simulate_click(p, Default::default());
    }

    #[gpui::test]
    fn copy_uses_the_full_current_invite_and_only_host_can_confirm(cx: &mut TestAppContext) {
        let (dialog, cx) = cx.add_window_view(ShareDialog::new);
        let mut events = cx.events(&dialog);
        cx.simulate_resize(size(px(360.), px(450.)));
        click(cx, "share");
        assert_eq!(events.try_recv().unwrap(), ShareEvent::Share);
        let link = format!("moss://{}", "a".repeat(140));
        let set = |cx: &mut VisualTestContext, host, link: &str| {
            dialog.update(cx, |dialog, cx| {
                dialog.set_data(
                    ShareData {
                        state: ShareState::Connected,
                        unsent: 0,
                        is_host: host,
                        invite: Some(link.into()),
                        people: vec![],
                    },
                    cx,
                )
            });
            cx.run_until_parked();
        };
        let mut data = ShareData {
            state: ShareState::Connected,
            unsent: 3,
            invite: Some(link.clone()),
            ..ShareData::default()
        };
        for (unsent, is_shown) in [(3, false), (0, true), (1, true)] {
            data.unsent = unsent;
            dialog.update(cx, |dialog, cx| dialog.set_data(data.clone(), cx));
            cx.run_until_parked();
            assert_eq!(cx.debug_bounds("copy-invite").is_some(), is_shown);
        }
        set(cx, false, &link);
        assert!(cx.debug_bounds("stop-sharing").is_none());
        click(cx, "copy-invite");
        assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), link);
        assert!(cx.read(|cx| dialog.read(cx).copied));
        set(cx, true, "moss://replacement");
        assert!(!cx.read(|cx| dialog.read(cx).copied));
        click(cx, "stop-sharing");
        cx.simulate_keystrokes("escape");
        assert!(cx.debug_bounds("confirm-stop").is_none());
        click(cx, "stop-sharing");
        assert!(events.try_recv().is_err());
        click(cx, "confirm-stop");
        cx.simulate_keystrokes("escape");
        assert_eq!(events.try_recv().unwrap(), ShareEvent::StopSharing);
        assert_eq!(events.try_recv().unwrap(), ShareEvent::Close);
        assert!(events.try_recv().is_err());
    }
}
