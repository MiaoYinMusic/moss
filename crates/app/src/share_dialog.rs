//! File > Share and the control bar button. Leaving a relay affects only this copy.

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
    pub route: Option<moss_sync::Route>,
    pub unsent: usize,
    pub uploads: Option<usize>,
    pub upload_errors: Vec<String>,
    pub invite: Option<String>,
    pub people: Vec<PersonData>,
    pub is_host: bool,
    pub listed: Option<bool>,
    pub listing_error: Option<String>,
}

impl ShareData {
    fn through_server(&self) -> bool {
        self.invite.is_some() && !self.is_host
    }

    fn can_disconnect(&self) -> bool {
        self.is_host || self.through_server()
    }

    fn can_retry(&self) -> bool {
        self.invite.is_some()
            && match self.state {
                ShareState::Offline { .. } | ShareState::Refused { .. } => true,
                ShareState::Connected => !self.upload_errors.is_empty(),
                _ => false,
            }
    }

    pub fn connection(&self) -> String {
        let status = match &self.state {
            ShareState::NotShared => return "Not shared".into(),
            ShareState::Connecting => "Connecting…".to_owned(),
            ShareState::Connected => "Connected".to_owned(),
            ShareState::Offline { reason } => format!("Offline. {reason}"),
            ShareState::Refused { reason } => format!("Not connected. {reason}"),
        };
        match self.unsent {
            0 if self.state == ShareState::Connected && self.through_server() => match self.uploads
            {
                None => format!("{status} · Checking files…"),
                Some(0) if !self.upload_errors.is_empty() => {
                    format!("{status} · Some files weren’t shared")
                }
                Some(0) => format!("{status} · All changes sent"),
                Some(1) => format!("{status} · 1 file left to check or upload"),
                Some(count) => format!("{status} · {count} files left to check or upload"),
            },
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
    SetListed(bool),
    Retry,
    Join,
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
    /// All edits and all files that can be sent have reached the server.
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
        // A reconnect can arrive in the same tick as the disconnect.
        if data.through_server() && (data.state != ShareState::Connected || data.uploads != Some(0))
        {
            self.is_complete = false;
            self.copied = false;
        }
        self.is_complete |= data.state == ShareState::Connected
            && data.unsent == 0
            && (!data.through_server() || data.uploads == Some(0));
        self.confirming &= data.can_disconnect();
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
            .children(
                self.data
                    .route
                    .filter(|_| self.data.state == ShareState::Connected)
                    .map(|route| {
                        div()
                            .text_xs()
                            .text_color(theme::text_dim())
                            .child(match route {
                                moss_sync::Route::Direct => "Direct connection to the server.",
                                moss_sync::Route::Entrance => {
                                    "Through the server’s entrance. Large files can take longer."
                                }
                            })
                    }),
            )
            .when(!self.data.upload_errors.is_empty(), |shared| {
                shared.child(
                    div()
                        .id("upload-errors")
                        .debug_selector(|| "upload-errors".to_owned())
                        .max_h(px(96.))
                        .min_h_0()
                        .overflow_y_scroll()
                        .text_color(theme::cycle())
                        .children(
                            self.data
                                .upload_errors
                                .iter()
                                .map(|error| div().child(error.clone())),
                        ),
                )
            })
            .when(self.data.can_retry(), |shared| {
                shared.child(
                    ui::button("retry-share", "Try Again")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ShareEvent::Retry))),
                )
            })
            .when(
                !self.is_complete && !matches!(self.data.state, ShareState::Refused { .. }),
                |shared| {
                    let wait = "The invitation appears here when sending finishes.";
                    shared.child(div().text_color(theme::text_dim()).child(wait))
                },
            )
            .children(
                self.data
                    .invite
                    .as_ref()
                    .filter(|_| self.is_complete)
                    .map(|invite| {
                        #[cfg(feature = "drive")]
                        let invite = if cx.has_global::<crate::drive::Hidden>() {
                            "Invitation hidden"
                        } else {
                            invite.as_str()
                        };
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
                                    .child(invite.to_owned()),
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

    fn listing(&self, listed: bool, cx: &Context<Self>) -> Div {
        let hint = if listed {
            "Everyone who has joined the server can open this project."
        } else {
            "Only people with the invitation can join."
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                ui::checkbox("show-session", listed)
                    .child("Show in the server's session list")
                    .on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(ShareEvent::SetListed(!listed))),
                    ),
            )
            .child(
                ui::text("listing-hint", hint)
                    .text_xs()
                    .text_color(theme::text_dim()),
            )
            .children(
                self.data
                    .listing_error
                    .clone()
                    .map(|reason| div().text_xs().text_color(theme::alarm()).child(reason)),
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
                ui::button(
                    "confirm-stop",
                    if self.data.is_host {
                        "Stop Sharing"
                    } else {
                        "Leave"
                    },
                )
                .text_color(theme::alarm())
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.confirming && this.data.can_disconnect() {
                        this.confirming = false;
                        cx.emit(ShareEvent::StopSharing);
                        cx.notify();
                    }
                })),
            );
        }
        let row = row
            .child(
                ui::button("share-join", "Join…")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ShareEvent::Join))),
            )
            .child(div().flex_1());
        if self.data.state == ShareState::NotShared
            || (matches!(self.data.state, ShareState::Refused { .. }) && self.data.invite.is_none())
        {
            return row.child(cancel("Cancel")).child(
                ui::primary("share", "Share")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ShareEvent::Share))),
            );
        }
        row.when(self.data.can_disconnect(), |row| {
            let (id, label) = if self.data.is_host {
                ("stop-sharing", "Stop Sharing…")
            } else {
                ("leave-project", "Leave…")
            };
            row.child(
                ui::button(id, label).on_click(cx.listener(|this, _, _, cx| {
                    this.confirming = true;
                    cx.notify();
                })),
            )
        })
        .child(cancel("Done"))
    }
}

impl Render for ShareDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match (self.confirming, self.data.is_host) {
            (true, true) => "Stop Sharing?",
            (true, false) => "Leave Shared Project?",
            _ => "Share Project",
        };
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
                .child(title))
            .child(if self.confirming {
                div().child(if self.data.is_host {
                    "Other windows will disconnect. They’ll keep their local copies."
                } else {
                    "This copy will stop syncing. Others can keep working on the server. Choose Share to reconnect."
                })
            } else if self.data.state == ShareState::NotShared {
                div().child("Others can arrange and record. They hear your plug-ins as audio and cannot change their settings.")
            } else {
                self.shared(cx)
            })
            .when(!self.confirming && self.data.invite.as_deref().is_some_and(|link| link.starts_with("moss://")), |dialog| dialog.child(div().text_xs().text_color(theme::text_dim())
                .child("This invite works on this Mac only.")))
            .children(self.data.listed.filter(|_| !self.confirming).map(|listed| self.listing(listed, cx)))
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
    fn a_failed_rescan_suspends_copy_until_the_check_finishes(cx: &mut TestAppContext) {
        let (dialog, cx) = cx.add_window_view(ShareDialog::new);
        let mut data = ShareData {
            state: ShareState::Connected,
            invite: Some("moss+tls://relay.test:8443/invite".into()),
            ..Default::default()
        };
        for complete in [true, false, true] {
            data.uploads = complete.then_some(0);
            data.upload_errors = if complete {
                vec![]
            } else {
                vec!["Check the media folder.".into()]
            };
            dialog.update(cx, |dialog, cx| dialog.set_data(data.clone(), cx));
            cx.run_until_parked();
            assert_eq!(cx.debug_bounds("copy-invite").is_some(), complete);
            assert_eq!(cx.debug_bounds("upload-errors").is_some(), !complete);
        }
    }

    #[gpui::test]
    fn copy_uses_the_full_invite_and_only_the_local_host_can_stop_the_server(
        cx: &mut TestAppContext,
    ) {
        let (dialog, cx) = cx.add_window_view(ShareDialog::new);
        let mut events = cx.events(&dialog);
        cx.simulate_resize(size(px(360.), px(450.)));
        click(cx, "share-join");
        assert_eq!(events.try_recv().unwrap(), ShareEvent::Join);
        click(cx, "share");
        assert_eq!(events.try_recv().unwrap(), ShareEvent::Share);
        let link = format!(
            "moss+tls://relay.moss.test:8443/{}/{}",
            "a".repeat(32),
            "b".repeat(64)
        );
        let set = |cx: &mut VisualTestContext, host, link: &str| {
            dialog.update(cx, |dialog, cx| {
                dialog.set_data(
                    ShareData {
                        state: ShareState::Connected,
                        unsent: 0,
                        uploads: Some(0),
                        upload_errors: vec![],
                        is_host: host,
                        invite: Some(link.into()),
                        people: vec![],
                        ..Default::default()
                    },
                    cx,
                )
            });
            cx.run_until_parked();
        };
        let mut data = ShareData {
            state: ShareState::Connected,
            unsent: 3,
            uploads: Some(0),
            invite: Some(link.clone()),
            ..ShareData::default()
        };
        for (unsent, is_shown) in [(3, false), (0, true), (1, true)] {
            data.unsent = unsent;
            dialog.update(cx, |dialog, cx| dialog.set_data(data.clone(), cx));
            cx.run_until_parked();
            assert_eq!(cx.debug_bounds("copy-invite").is_some(), is_shown);
        }
        for state in [
            ShareState::Offline {
                reason: "Disconnected".into(),
            },
            ShareState::Refused {
                reason: "Cannot join".into(),
            },
        ] {
            data.state = state;
            dialog.update(cx, |dialog, cx| dialog.set_data(data.clone(), cx));
            cx.run_until_parked();
            click(cx, "retry-share");
            assert_eq!(events.try_recv().unwrap(), ShareEvent::Retry);
        }
        set(cx, false, &link);
        assert!(cx.debug_bounds("retry-share").is_none());
        assert!(cx.debug_bounds("stop-sharing").is_none());
        click(cx, "leave-project");
        assert!(cx.debug_bounds("confirm-stop").is_some());
        cx.simulate_keystrokes("escape");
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

    #[gpui::test]
    fn leave_is_available_for_a_loopback_session_even_when_unlisted(cx: &mut TestAppContext) {
        let (dialog, cx) = cx.add_window_view(ShareDialog::new);
        let mut events = cx.events(&dialog);
        for listed in [None, Some(true), Some(false)] {
            let data = ShareData {
                state: ShareState::Connected,
                invite: Some("moss://127.0.0.1:1234/example".into()),
                listed,
                uploads: Some(1),
                ..Default::default()
            };
            assert!(data.connection().contains("1 file left"));
            dialog.update(cx, |d, cx| d.set_data(data, cx));
            cx.run_until_parked();
            assert!(cx.debug_bounds("leave-project").is_some());
            assert!(cx.debug_bounds("copy-invite").is_none());
            assert_eq!(cx.debug_bounds("show-session").is_some(), listed.is_some());
            assert!(cx.debug_bounds("stop-sharing").is_none());
        }
        click(cx, "leave-project");
        click(cx, "confirm-stop");
        assert_eq!(events.try_recv().unwrap(), ShareEvent::StopSharing);
    }

    #[gpui::test]
    fn the_listing_switch_uses_the_sessions_choice(cx: &mut TestAppContext) {
        let (dialog, cx) = cx.add_window_view(ShareDialog::new);
        let mut events = cx.events(&dialog);
        assert!(cx.debug_bounds("show-session").is_none());
        for (state, listed) in [
            (ShareState::NotShared, true),
            (ShareState::Connected, false),
        ] {
            dialog.update(cx, |d, cx| {
                d.set_data(
                    ShareData {
                        state,
                        listed: Some(listed),
                        ..Default::default()
                    },
                    cx,
                )
            });
            cx.run_until_parked();
            click(cx, "show-session");
            assert_eq!(events.try_recv().unwrap(), ShareEvent::SetListed(!listed));
        }
    }
}
