//! File > Share and the control bar button. Leaving a relay affects only this copy.

use crate::presenters::together;
use crate::project_window::people_panel::PersonData;
use crate::widgets::Floating;
use crate::widgets::icons::{Icon, icon};
use crate::{widgets, widgets::theme};
use gpui::{
    ClipboardItem, Context, Div, EventEmitter, FocusHandle, Hsla, MouseButton, Stateful, Window,
    div, prelude::*, px,
};
use moss_project_session::ShareTarget;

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
    pub route: Option<moss_sharing::Route>,
    pub unsent: usize,
    pub uploads: Option<usize>,
    pub upload_errors: Vec<String>,
    pub downloads_to_retry: bool,
    pub invite: Option<String>,
    pub people: Vec<PersonData>,
    pub is_host: bool,
    pub listed: Option<bool>,
    /// The last choice for a project that goes to a server was that the list there does not
    /// show it.
    pub by_invitation: bool,
    pub listing_error: Option<String>,
    /// Where Share takes the project, or could take it from this Mac.
    pub target: ShareTarget,
    /// It is shared from this Mac, or was the last time.
    pub from_here: bool,
    /// It is on its way from this Mac to the server.
    pub moving: bool,
    /// That it has not got there, and why.
    pub not_moved: Option<String>,
    /// Files that it needs, and that the others have not sent yet. `None` until Moss has looked
    /// into the other alternatives.
    pub missing: Option<usize>,
}

impl ShareData {
    /// Share makes an invitation, or takes the one from before.
    fn can_share(&self) -> bool {
        match self.state {
            ShareState::NotShared => true,
            ShareState::Refused { .. } => self.invite.is_none(),
            _ => false,
        }
    }

    /// The server in the settings to which a project can go that is shared on this Mac.
    fn can_move_to(&self) -> Option<(&str, bool)> {
        match &self.target {
            ShareTarget::Server { address, has_list } if self.is_host && self.can_advise() => {
                Some((address, *has_list))
            }
            _ => None,
        }
    }

    /// While it connects, nothing has gone wrong, and this would come and go. And if even
    /// this Mac does not let it in, a server does not help.
    fn can_advise(&self) -> bool {
        !self.moving
            && matches!(
                self.state,
                ShareState::Connected | ShareState::Offline { .. }
            )
    }

    /// Only copies of Moss on this Mac can open such a link.
    fn is_for_this_mac(&self) -> bool {
        (self.invite.as_deref()).is_some_and(|link| link.starts_with("moss://"))
    }

    fn through_server(&self) -> bool {
        self.invite.is_some() && !self.is_host
    }

    fn can_disconnect(&self) -> bool {
        self.is_host || self.through_server()
    }

    fn can_retry(&self) -> bool {
        self.invite.is_some()
            && !self.moving
            && match self.state {
                ShareState::Offline { .. } | ShareState::Refused { .. } => true,
                ShareState::Connected => self.downloads_to_retry || !self.upload_errors.is_empty(),
                _ => false,
            }
    }

    pub fn connection(&self) -> String {
        let status = match &self.state {
            _ if self.moving => return t!("Moving to the server…").into(),
            ShareState::NotShared => return t!("Not shared").into(),
            ShareState::Connecting => t!("Connecting…").to_owned(),
            ShareState::Connected => t!("Connected").to_owned(),
            ShareState::Offline { reason } => t!("Offline. {reason}", reason),
            ShareState::Refused { reason } => t!("Not connected. {reason}", reason),
        };
        let progress = match self.unsent {
            0 if self.state != ShareState::Connected => return status,
            0 if self.through_server() => match self.uploads {
                None => t!("Checking files…").into(),
                Some(0) if !self.upload_errors.is_empty() => t!("Some files weren’t shared").into(),
                Some(0) => t!("All changes sent").into(),
                Some(count) => t!(
                    count,
                    "{n} file left to check or upload" | "{n} files left to check or upload"
                ),
            },
            0 => t!("All changes sent").into(),
            count => t!(
                count,
                "{n} change waiting to send" | "{n} changes waiting to send"
            ),
        };
        format!("{status} · {progress}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareEvent {
    Share,
    SetListed(bool),
    Retry,
    Join,
    StopSharing,
    /// From this Mac to the server in the settings. `listed` is for everybody who has
    /// joined that server.
    MoveToServer {
        listed: bool,
        /// So many files may be missing there.
        without: usize,
    },
    /// In the settings.
    ChooseServer,
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Question {
    Stop,
    Move,
}

/// Attach the same click handler as File > Share. The icon of an invitation or the faces are
/// enough where there is no room for the word.
pub fn share_button(has_word: bool, invite: Option<Hsla>, online: &[PersonData]) -> Stateful<Div> {
    widgets::bar_text("show-share", if has_word { t!("Share") } else { "" }, None)
        .flex_row_reverse()
        .when(!has_word, |button| button.gap_0().px(px(8.0)))
        .when_some(invite, |button, color| {
            button
                .text_color(color)
                .child(icon(Icon::Invite, 17.0, color))
        })
        .when(!online.is_empty(), |button| {
            button.child(together::faces(online, together::FACE, theme::capsule()))
        })
}

pub struct ShareDialog {
    data: ShareData,
    focus: FocusHandle,
    /// All edits and all files that can be sent have reached the server.
    is_complete: bool,
    copied: bool,
    question: Option<Question>,
    /// For a project that goes to a server: whether it will be in the list there.
    will_list: bool,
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
            question: None,
            will_list: true,
        }
    }

    pub fn set_data(&mut self, data: ShareData, cx: &mut Context<Self>) {
        if self.data == data {
            return;
        }
        if self.data.invite != data.invite || data.state == ShareState::NotShared {
            self.copied = false;
            self.question = None;
            self.is_complete = false;
        }
        // A reconnect can arrive in the same tick as the disconnect.
        if data.through_server() && (data.state != ShareState::Connected || data.uploads != Some(0))
        {
            self.is_complete = false;
            self.copied = false;
        }
        // It gets another invitation, or the same one appears again.
        if data.moving {
            self.is_complete = false;
            self.copied = false;
        }
        // The choice survives a move that has failed. A click in the question stays, too.
        if self.data.by_invitation != data.by_invitation {
            self.will_list = !data.by_invitation;
        }
        self.is_complete |= data.state == ShareState::Connected
            && !data.moving
            && data.unsent == 0
            && (!data.through_server() || data.uploads == Some(0));
        self.question = self.question.filter(|question| match question {
            Question::Stop => data.can_disconnect(),
            Question::Move => data.can_move_to().is_some(),
        });
        self.data = data;
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.question.take().is_some() {
            cx.notify();
        } else {
            cx.emit(ShareEvent::Close);
        }
    }

    fn ask(&mut self, question: Question, cx: &mut Context<Self>) {
        self.question = Some(question);
        cx.notify();
    }

    #[cfg(feature = "capture")]
    pub fn ask_to_move(&mut self, cx: &mut Context<Self>) {
        self.ask(Question::Move, cx);
    }

    fn choose_server(
        &self,
        button: fn(&'static str, &'static str) -> Stateful<Div>,
        label: &'static str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        button("choose-server", label)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ShareEvent::ChooseServer)))
    }

    /// Before the project is shared: where it goes, and who can join it there.
    fn destination(&self, cx: &Context<Self>) -> Div {
        let what = t!(
            "Others can arrange and record. They hear your plug-ins as audio and cannot change \
             their settings."
        );
        let body = div().flex().flex_col().gap_2();
        let server = |name: String| {
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(div().text_color(theme::text_dim()).child(t!("Server")))
                .child(
                    widgets::text("share-server", name)
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .child(self.choose_server(widgets::button, t!("Change…"), cx))
        };
        match &self.data.target {
            ShareTarget::NoServer => body
                .child(t!(
                    "To work with people on other computers, set up a sharing server first, or \
                     add the one that somebody has sent you."
                ))
                .child(small(t!(
                    "Without a server, only copies of Moss on this {computer} can join.",
                    computer = computer!()
                ))),
            ShareTarget::ThisMac => body
                .child(what)
                .child(server(t!("This {computer} only", computer = computer!(Title))))
                .child(small(t!(
                    "Only copies of Moss on this {computer} can join.",
                    computer = computer!()
                ))),
            ShareTarget::Server { address, .. } => {
                let body = body.child(what).child(server(address.clone()));
                body.when(self.data.from_here, |body| {
                    body.child(small(t!(
                        "This project was shared on this {computer} before. On the server it gets a new \
                         invitation. Send it to everybody who had the old one.",
                        computer = computer!()
                    )))
                })
            }
            ShareTarget::Again { address } => body.child(what).child(small(t!(
                "This project was shared through {address} before. It goes back there, with the \
                 same people and the same invitation.",
                address
            ))),
            ShareTarget::AgainHere => body
                .child(t!(
                    "Another copy of Moss on this {computer} shared this project. It goes back there, \
                     with the same people and the same invitation.",
                    computer = computer!()
                ))
                .child(small(t!(
                    "To share it with people on other computers, choose File > Save As, and share \
                     the new copy."
                ))),
            ShareTarget::Unsaved => body.child(t!(
                "Moss could not save the sharing settings. Choose again where to share your \
                 projects."
            )),
        }
    }

    /// Who can do something with an invitation for this Mac, and what helps the others.
    fn only_here(&self, cx: &Context<Self>) -> Div {
        if !self.data.is_host {
            return small(t!(
                "The invitation works on this {computer} only.",
                computer = computer!()
            ));
        }
        let note = div()
            .flex_none()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(theme::outline());
        let (help, button) = match &self.data.target {
            ShareTarget::Server { address, .. } => (
                t!(
                    "The invitation works on this {computer} only. To invite people on other \
                     computers, share the project through {address}.",
                    address,
                    computer = computer!()
                ),
                widgets::primary("move-to-server", t!("Share Through Server…"))
                    .on_click(cx.listener(|this, _, _, cx| this.ask(Question::Move, cx))),
            ),
            ShareTarget::ThisMac | ShareTarget::Unsaved => (
                t!(
                    "The invitation works on this {computer} only. To invite people on other \
                     computers, choose a sharing server.",
                    computer = computer!()
                ),
                self.choose_server(widgets::primary, t!("Choose Server…"), cx),
            ),
            _ => (
                t!(
                    "The invitation works on this {computer} only. To invite people on other \
                     computers, set up a sharing server.",
                    computer = computer!()
                ),
                self.choose_server(widgets::primary, t!("Set Up Server…"), cx),
            ),
        };
        note.children(
            self.data.not_moved.as_ref().map(|reason| {
                widgets::text("not-moved", reason.clone()).text_color(theme::alarm())
            }),
        )
        .child(widgets::text("only-here", help))
        .child(button)
    }

    /// What happens if the answer is yes.
    fn explain(&self, question: Question, cx: &Context<Self>) -> Div {
        let body = div().flex().flex_col().gap_2();
        let Some((address, has_list)) = self
            .data
            .can_move_to()
            .filter(|_| question == Question::Move)
        else {
            let uploads = match (self.data.uploads, self.data.upload_errors.is_empty()) {
                (None, true) => Some(t!("Checking files…").to_owned()),
                (Some(0), true) => None,
                (None | Some(0), false) => {
                    Some(t!("Moss couldn’t check or upload some files.").to_owned())
                }
                (Some(count), _) => Some(t!(
                    count,
                    "Moss still needs to check or upload {n} file."
                        | "Moss still needs to check or upload {n} files."
                )),
            };
            return body
                .child(if self.data.is_host {
                    t!("Other windows will disconnect. They’ll keep their local copies.")
                } else {
                    t!(
                        "This copy will stop syncing. Others can keep working on the server. \
                         Choose Share to reconnect."
                    )
                })
                .children(uploads.map(|text| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .text_color(theme::cycle())
                        .child(widgets::text("uploads-left", text))
                        .child(widgets::text(
                            "unsent-regions",
                            t!(
                                "If you disconnect now, others won’t hear regions that still need \
                                 files from this copy."
                            ),
                        ))
                }));
        };
        let others = self.data.people.iter().any(|person| !person.you);
        let missing = match self.data.missing {
            // The move itself waits until Moss knows it.
            None => Some(t!("Checking files…").to_owned()),
            Some(0) => None,
            Some(count) => Some(t!(
                count,
                "One file has not arrived from the others yet. Wait a moment, or go on without \
                 it. What uses it will be silent."
                    | "{n} files have not arrived from the others yet. Wait a moment, or go on \
                       without them. What uses them will be silent."
            )),
        };
        body.child(t!(
            "Moss sends this project to {address} and makes a new invitation, which also works \
             on other computers. The old one stops working.",
            address
        ))
        .when(others, |body| {
            body.child(t!(
                "Those who have joined on this {computer} need the new one, too. What they have \
                 not sent yet stays only in their own copies.",
                computer = computer!()
            ))
        })
        .children(
            missing.map(|text| widgets::text("files-missing", text).text_color(theme::cycle())),
        )
        .when(has_list, |body| {
            let listed = self.will_list;
            body.child(listing(listed).on_click(cx.listener(move |this, _, _, cx| {
                this.will_list = !listed;
                cx.notify();
            })))
            .child(listing_hint(listed))
        })
    }

    fn shared(&self, cx: &Context<Self>) -> Div {
        let colour = match self.data.state {
            _ if self.data.moving => theme::text(),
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
                                moss_sharing::Route::Direct => {
                                    t!("Direct connection to the server.")
                                }
                                moss_sharing::Route::Entrance => t!(
                                    "Through the server’s entrance. Large files can take longer."
                                ),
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
                    widgets::button("retry-share", t!("Try Again"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ShareEvent::Retry))),
                )
            })
            .when(
                !self.is_complete && !matches!(self.data.state, ShareState::Refused { .. }),
                |shared| {
                    let wait = t!("The invitation appears here when sending finishes.");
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
                                widgets::button(
                                    "copy-invite",
                                    if self.copied {
                                        t!("Copied")
                                    } else {
                                        t!("Copy")
                                    },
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
            .when(
                self.data.is_for_this_mac() && self.data.can_advise(),
                |shared| shared.child(self.only_here(cx)),
            )
            .when(self.data.invite.is_some(), |shared| {
                shared.child(
                    div()
                        .id("shared-people")
                        .min_h_0()
                        .max_h(px(156.))
                        .overflow_y_scroll()
                        .when(people.is_empty(), |list| {
                            list.child(
                                div()
                                    .text_color(theme::text_dim())
                                    .child(t!("No one is here yet.")),
                            )
                        })
                        .children(people.iter().map(|person| person.row(None))),
                )
            })
    }

    fn listing(&self, listed: bool, cx: &Context<Self>) -> Div {
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                listing(listed).on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(ShareEvent::SetListed(!listed))),
                ),
            )
            .child(listing_hint(listed))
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
            .flex_wrap()
            .gap_2()
            .items_center()
            .justify_end();
        let cancel = |label| {
            widgets::button("share-close", label)
                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
        };
        match self.question {
            Some(Question::Stop) => {
                let label = match self.data.is_host {
                    true => t!("Stop Sharing"),
                    false => t!("Leave" as project),
                };
                return row.child(cancel(t!("Cancel"))).child(
                    widgets::button("confirm-stop", label)
                        .text_color(theme::alarm())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.question.take() == Some(Question::Stop) {
                                cx.emit(ShareEvent::StopSharing);
                                cx.notify();
                            }
                        })),
                );
            }
            Some(Question::Move) => {
                return row.child(cancel(t!("Cancel"))).child(
                    widgets::primary("confirm-move", t!("Share Through Server")).on_click(
                        cx.listener(|this, _, _, cx| {
                            if this.question.take() == Some(Question::Move) {
                                cx.emit(ShareEvent::MoveToServer {
                                    listed: this.will_list,
                                    without: this.data.missing.unwrap_or(0),
                                });
                                cx.notify();
                            }
                        }),
                    ),
                );
            }
            None => {}
        }
        let row = row
            .child(
                widgets::button("share-join", t!("Join…"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ShareEvent::Join))),
            )
            .child(div().flex_1());
        if self.data.can_share() {
            let share = cx.listener(|_, _: &gpui::ClickEvent, _, cx| cx.emit(ShareEvent::Share));
            let row = row.child(cancel(t!("Cancel")));
            return match self.data.target {
                ShareTarget::NoServer => row
                    .child(
                        widgets::button(
                            "share",
                            t!("Share on This {computer}", computer = computer!(Title)),
                        )
                        .on_click(share),
                    )
                    .child(self.choose_server(widgets::primary, t!("Set Up Server…"), cx)),
                ShareTarget::Unsaved => {
                    row.child(self.choose_server(widgets::primary, t!("Choose Server…"), cx))
                }
                _ => row.child(widgets::primary("share", t!("Share")).on_click(share)),
            };
        }
        row.when(self.data.can_disconnect(), |row| {
            let (id, label) = if self.data.is_host {
                ("stop-sharing", t!("Stop Sharing…"))
            } else {
                ("leave-project", t!("Leave…" as project))
            };
            row.child(
                widgets::button(id, label)
                    .on_click(cx.listener(|this, _, _, cx| this.ask(Question::Stop, cx))),
            )
        })
        .child(cancel(t!("Done")))
    }
}

/// In English, for [`say`](moss_ui_kit::words::say).
pub fn not_moved(reason: &str) -> String {
    let still = n!(
        "The project is still shared on this {computer}.",
        computer = computer!()
    );
    format!("{still} {reason}")
}

fn small(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .text_xs()
        .text_color(theme::text_dim())
        .child(text.into())
}

fn listing(listed: bool) -> Stateful<Div> {
    widgets::checkbox("show-session", listed).child(t!("Show in the server's session list"))
}

fn listing_hint(listed: bool) -> Div {
    let hint = match listed {
        true => t!("Everyone who has joined the server can open this project."),
        false => t!("Only people with the invitation can join."),
    };
    widgets::text("listing-hint", hint)
        .text_xs()
        .text_color(theme::text_dim())
}

impl Render for ShareDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match (self.question, self.data.is_host) {
            (Some(Question::Move), _) => t!("Share Through Server?"),
            (Some(Question::Stop), true) => t!("Stop Sharing?"),
            (Some(Question::Stop), false) => t!("Leave Shared Project?"),
            (None, _) => t!("Share Project"),
        };
        let data = &self.data;
        let dialog = div()
            .occlude()
            .w(px(440.))
            .max_w_full()
            .max_h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .floating()
            .track_focus(&self.focus)
            .key_context("TextField")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !widgets::is_held(event, cx) {
                    this.cancel(cx);
                }
                widgets::keep_key(&event.keystroke, cx);
            }))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
            .map(|dialog| match self.question {
                Some(question) => dialog.child(self.explain(question, cx)),
                None => dialog
                    .when(data.state != ShareState::NotShared, |dialog| {
                        dialog.child(self.shared(cx))
                    })
                    .when(data.can_share(), |dialog| {
                        dialog.child(self.destination(cx))
                    })
                    .children(data.listed.map(|listed| self.listing(listed, cx))),
            })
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

    fn show(dialog: &gpui::Entity<ShareDialog>, data: &ShareData, cx: &mut VisualTestContext) {
        dialog.update(cx, |dialog, cx| dialog.set_data(data.clone(), cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn try_again_is_available_when_only_a_download_failed(cx: &mut TestAppContext) {
        let (dialog, cx) = cx.add_window_view(ShareDialog::new);
        let mut events = cx.events(&dialog);
        let mut data = ShareData {
            state: ShareState::Connected,
            invite: Some("moss+tls://relay.test:8443/invite".into()),
            uploads: Some(0),
            ..Default::default()
        };
        show(&dialog, &data, cx);
        assert!(cx.debug_bounds("retry-share").is_none());
        data.downloads_to_retry = true;
        show(&dialog, &data, cx);
        click(cx, "retry-share");
        assert_eq!(events.try_recv().unwrap(), ShareEvent::Retry);
        data.downloads_to_retry = false;
        show(&dialog, &data, cx);
        assert!(cx.debug_bounds("retry-share").is_none());
    }

    #[cfg(feature = "drive")]
    #[gpui::test]
    fn disconnect_questions_update_the_warning_as_files_go_out(cx: &mut TestAppContext) {
        let (dialog, cx) = cx.add_window_view(ShareDialog::new);
        cx.simulate_resize(size(px(360.), px(450.)));
        for (is_host, invite, button) in [
            (true, "moss://127.0.0.1:1234/example", "stop-sharing"),
            (false, "moss+tls://relay.test:8443/invite", "leave-project"),
        ] {
            let mut data = ShareData {
                state: ShareState::Connected,
                is_host,
                invite: Some(invite.into()),
                ..Default::default()
            };
            show(&dialog, &data, cx);
            click(cx, button);
            for (uploads, error, expected) in [
                (None, None, Some("Checking files…")),
                (
                    Some(3),
                    None,
                    Some("Moss still needs to check or upload 3 files."),
                ),
                (
                    Some(1),
                    None,
                    Some("Moss still needs to check or upload 1 file."),
                ),
                (Some(0), None, None),
                (
                    None,
                    Some("Check the media folder."),
                    Some("Moss couldn’t check or upload some files."),
                ),
                (
                    Some(0),
                    Some("The server refused the file."),
                    Some("Moss couldn’t check or upload some files."),
                ),
                (Some(0), None, None),
            ] {
                data.uploads = uploads;
                data.upload_errors = error.into_iter().map(str::to_owned).collect();
                show(&dialog, &data, cx);
                let controls = cx.update(|window, cx| {
                    cx.set_global(widgets::Registry::default());
                    window.refresh();
                    window.draw(cx).clear(cx);
                    cx.remove_global::<widgets::Registry>().0
                });
                let text = |id: &str| {
                    controls
                        .iter()
                        .find(|control| control.id.as_ref() == id)
                        .map(|control| -> &str { control.text.as_ref() })
                };
                assert_eq!(
                    text("uploads-left"),
                    expected,
                    "{button}: {uploads:?}, {error:?}"
                );
                assert_eq!(
                    text("unsent-regions"),
                    expected.map(|_| {
                        "If you disconnect now, others won’t hear regions that still need files \
                         from this copy."
                    }),
                    "{button}: {uploads:?}, {error:?}"
                );
                assert!(cx.debug_bounds("confirm-stop").is_some());
            }
        }
    }

    fn server(has_list: bool) -> ShareTarget {
        ShareTarget::Server {
            address: "relay.moss.test:8443".into(),
            has_list,
        }
    }

    #[gpui::test]
    fn share_says_where_the_project_goes_and_leads_to_the_settings(cx: &mut TestAppContext) {
        let (dialog, cx) = cx.add_window_view(ShareDialog::new);
        let mut events = cx.events(&dialog);
        let again = ShareTarget::Again {
            address: "relay.moss.test:8443".into(),
        };
        for (target, can_choose, names_place, can_share) in [
            (ShareTarget::NoServer, true, false, true),
            (ShareTarget::Unsaved, true, false, false),
            (ShareTarget::ThisMac, true, true, true),
            (server(false), true, true, true),
            (again, false, false, true),
            (ShareTarget::AgainHere, false, false, true),
        ] {
            let data = ShareData {
                target,
                ..Default::default()
            };
            show(&dialog, &data, cx);
            assert_eq!(cx.debug_bounds("share-server").is_some(), names_place);
            assert_eq!(cx.debug_bounds("choose-server").is_some(), can_choose);
            if can_choose {
                click(cx, "choose-server");
                assert_eq!(events.try_recv().unwrap(), ShareEvent::ChooseServer);
            }
            assert_eq!(cx.debug_bounds("share").is_some(), can_share);
            if can_share {
                click(cx, "share");
                assert_eq!(events.try_recv().unwrap(), ShareEvent::Share);
            }
            assert!(events.try_recv().is_err());
        }
    }

    #[gpui::test]
    fn a_local_invitation_says_that_it_works_only_here(cx: &mut TestAppContext) {
        let (dialog, cx) = cx.add_window_view(ShareDialog::new);
        let mut events = cx.events(&dialog);
        let mut data = ShareData {
            state: ShareState::Connected,
            is_host: true,
            invite: Some("moss://127.0.0.1:1234/example".into()),
            ..Default::default()
        };
        for target in [ShareTarget::NoServer, ShareTarget::ThisMac] {
            data.target = target;
            show(&dialog, &data, cx);
            assert!(cx.debug_bounds("only-here").is_some());
            assert!(cx.debug_bounds("move-to-server").is_none());
            click(cx, "choose-server");
            assert_eq!(events.try_recv().unwrap(), ShareEvent::ChooseServer);
        }
        // A server has been added in the settings since.
        data.target = server(false);
        show(&dialog, &data, cx);
        assert!(cx.debug_bounds("choose-server").is_none());
        click(cx, "move-to-server");
        assert!(cx.debug_bounds("show-session").is_none());
        cx.simulate_keystrokes("escape");
        assert!(cx.debug_bounds("confirm-move").is_none());
        assert!(events.try_recv().is_err());
        click(cx, "move-to-server");
        // It is gone again, so the question makes no sense any more.
        data.target = ShareTarget::ThisMac;
        show(&dialog, &data, cx);
        assert!(cx.debug_bounds("confirm-move").is_none());

        data.target = server(true);
        data.not_moved = Some("The server is full.".into());
        show(&dialog, &data, cx);
        assert!(cx.debug_bounds("not-moved").is_some());
        for (listed, missing) in [(true, Some(0)), (false, Some(2)), (false, None)] {
            data.missing = missing;
            let without = missing.unwrap_or(0);
            show(&dialog, &data, cx);
            click(cx, "move-to-server");
            if without > 0 {
                // With the second failure, the choice is still there.
                click(cx, "show-session");
            }
            cx.run_until_parked();
            assert_eq!(
                cx.debug_bounds("files-missing").is_some(),
                missing != Some(0)
            );
            click(cx, "confirm-move");
            assert_eq!(
                events.try_recv().unwrap(),
                ShareEvent::MoveToServer { listed, without }
            );
        }
        // If even this Mac refuses the project, the server does not get it either.
        click(cx, "move-to-server");
        assert!(cx.debug_bounds("confirm-move").is_some());
        data.state = ShareState::Refused {
            reason: "This invitation is not valid, or not any more.".into(),
        };
        show(&dialog, &data, cx);
        for id in ["confirm-move", "move-to-server", "only-here", "not-moved"] {
            assert!(cx.debug_bounds(id).is_none(), "{id}");
        }
        assert!(cx.debug_bounds("retry-share").is_some());
        data.state = ShareState::Connected;
        show(&dialog, &data, cx);

        // While it is on its way, nobody needs the old invitation.
        assert!(cx.debug_bounds("copy-invite").is_some());
        data.not_moved = None;
        for moving in [true, false] {
            data.moving = moving;
            show(&dialog, &data, cx);
            assert_eq!(data.connection().contains("Moving"), moving);
            for id in ["copy-invite", "only-here", "move-to-server"] {
                assert_eq!(cx.debug_bounds(id).is_some(), !moving, "{id}");
            }
        }

        // Before it was shared, she had switched the list off.
        for by_invitation in [true, false] {
            data.by_invitation = by_invitation;
            show(&dialog, &data, cx);
            click(cx, "move-to-server");
            click(cx, "confirm-move");
            let listed = !by_invitation;
            let without = 0;
            assert_eq!(
                events.try_recv().unwrap(),
                ShareEvent::MoveToServer { listed, without }
            );
        }

        // Everybody can use an invitation of a server. Who has joined on this Mac cannot
        // move the project, because it is not theirs.
        data.is_host = false;
        show(&dialog, &data, cx);
        assert!(cx.debug_bounds("move-to-server").is_none());
        data.uploads = Some(0);
        data.invite = Some("moss+tls://relay.moss.test:8443/example".into());
        show(&dialog, &data, cx);
        assert!(cx.debug_bounds("copy-invite").is_some());
        assert!(cx.debug_bounds("only-here").is_none());
    }
}
