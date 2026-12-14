//! Project chooser. No file is opened or created here. The owner shows the
//! system panel on OpenPanel and supplies fresh recents after Forget.

use gpui::{
    ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, ScrollHandle, SharedString, Window, div, prelude::*, px,
};
use std::path::{Path, PathBuf};

use crate::text_field::{TextField, TextFieldEvent};
use crate::{theme, ui};

pub struct Recent {
    pub path: PathBuf,
    pub name: String,
    pub when: String,
    pub shared_with: Vec<String>,
    pub missing: bool,
}

pub struct StartData {
    pub recents: Vec<Recent>,
    pub reopen_last: bool,
    pub default_folder: PathBuf,
    pub suggested_name: String,
}

impl StartData {
    /// When even the list of recent projects cannot be read.
    pub fn without_recents(default_folder: PathBuf) -> Self {
        Self {
            recents: Vec::new(),
            reopen_last: false,
            default_folder,
            suggested_name: "Untitled".into(),
        }
    }

    pub fn in_folder(recents: Vec<Recent>, default_folder: PathBuf) -> std::io::Result<Self> {
        let mut number = 1;
        let suggested_name = loop {
            let name = format!("Untitled {number}");
            if !default_folder.join(format!("{name}.moss")).try_exists()? {
                break name;
            }
            number += 1;
        };
        Ok(Self {
            recents,
            reopen_last: false,
            default_folder,
            suggested_name,
        })
    }
}

// An invite contains a secret. Don't include it in debug output.
#[derive(Clone, PartialEq, Eq)]
pub enum StartEvent {
    New {
        folder: PathBuf,
        name: String,
    },
    Open {
        path: PathBuf,
    },
    OpenPanel,
    ChooseFolder,
    ReopenLast(bool),
    Join {
        invite: String,
        folder: PathBuf,
        name: String,
    },
    Forget {
        path: PathBuf,
    },
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StartPage {
    New,
    Open,
    Join,
}

pub struct StartWindow {
    data: StartData,
    project_open: bool,
    focus: FocusHandle,
    page: StartPage,
    selected: Option<usize>,
    scroll: ScrollHandle,
    name: Entity<TextField>,
    invite: Entity<TextField>,
    naming_copy: bool,
    error: Option<SharedString>,
}

impl EventEmitter<StartEvent> for StartWindow {}

impl StartWindow {
    pub fn new(
        data: StartData,
        project_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| TextField::with_value(data.suggested_name.clone(), cx));
        let invite = cx.new(|cx| TextField::new("Paste a moss:// invite", cx));
        for field in [&name, &invite] {
            cx.subscribe_in(field, window, |this, _, event, window, cx| match event {
                TextFieldEvent::Confirmed => this.confirm(window, cx),
                TextFieldEvent::Cancelled if this.project_open => cx.emit(StartEvent::Close),
                TextFieldEvent::Changed if this.error.take().is_some() => cx.notify(),
                _ => {}
            })
            .detach();
        }
        name.focus_handle(cx).focus(window, cx);
        Self {
            data,
            project_open,
            focus: cx.focus_handle(),
            page: StartPage::New,
            selected: None,
            scroll: ScrollHandle::new(),
            name,
            invite,
            naming_copy: false,
            error: None,
        }
    }

    pub fn folder(&self) -> &std::path::Path {
        &self.data.default_folder
    }

    /// Why the last wish could not be fulfilled, and what to do.
    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn set_error(&mut self, error: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.notify();
    }

    pub fn set_reopen_last(&mut self, on: bool, cx: &mut Context<Self>) {
        self.data.reopen_last = on;
        cx.notify();
    }

    pub fn set_data(&mut self, data: StartData, window: &mut Window, cx: &mut Context<Self>) {
        if self.name.read(cx).text() == self.data.suggested_name {
            self.name.update(cx, |field, cx| {
                field.set_value(data.suggested_name.clone(), true, cx)
            });
        }
        self.selected = self.selected.and_then(|i| {
            data.recents
                .iter()
                .position(|r| r.path == self.data.recents[i].path)
        });
        self.data = data;
        self.focus_selection(window, cx);
    }

    pub fn select(&mut self, page: StartPage, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        self.selected = None;
        self.naming_copy = false;
        self.focus_selection(window, cx);
    }

    fn field(&self) -> Option<&Entity<TextField>> {
        match self.page {
            StartPage::Open => None,
            StartPage::Join if !self.naming_copy => Some(&self.invite),
            _ => Some(&self.name),
        }
    }

    fn focus_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        if let Some(i) = self.selected {
            self.scroll.scroll_to_item(i);
            self.focus.focus(window, cx);
        } else if let Some(field) = self.field() {
            field.focus_handle(cx).focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.selected {
            let recent = &self.data.recents[i];
            if !recent.missing {
                cx.emit(StartEvent::Open {
                    path: recent.path.clone(),
                });
            }
            return;
        }
        if self.page == StartPage::Open {
            return cx.emit(StartEvent::OpenPanel);
        }
        if self.page == StartPage::Join && !self.naming_copy {
            match check_invite(self.invite.read(cx).text().trim()) {
                Ok(()) => {
                    self.naming_copy = true;
                    self.focus_selection(window, cx);
                }
                Err(reason) => {
                    // The next paste replaces the rejected invite.
                    self.invite.focus_handle(cx).dispatch_action(
                        &crate::text_field::SelectAll,
                        window,
                        cx,
                    );
                    self.error = Some(reason.into());
                    cx.notify();
                }
            }
            return;
        }
        let name = self.name.read(cx).text().trim().to_owned();
        if matches!(name.as_str(), "" | "." | "..")
            || name.contains(['/', ':'])
            || name.chars().any(char::is_control)
        {
            self.error = Some("Enter a folder name without a slash or colon.".into());
            cx.notify();
            return;
        }
        let folder = self.data.default_folder.clone();
        if self.page == StartPage::Join {
            let invite = self.invite.read(cx).text().trim().to_owned();
            cx.emit(StartEvent::Join {
                invite,
                folder,
                name,
            });
        } else {
            cx.emit(StartEvent::New { folder, name });
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        // Plain up/down browse recents. Editing and confirmation belong
        // to the focused field, including the input method's candidate list.
        if modifiers == gpui::Modifiers::command() && key == "w" {
            cx.emit(StartEvent::Close);
            return cx.stop_propagation();
        }
        if modifiers.platform
            || (self
                .field()
                .is_some_and(|field| field.focus_handle(cx).is_focused(window))
                && (modifiers != Default::default() || !matches!(key, "down" | "up")))
        {
            return;
        }
        match key {
            "escape" if self.project_open && !event.is_held => cx.emit(StartEvent::Close),
            "enter" if !event.is_held => self.confirm(window, cx),
            "escape" | "enter" => {}
            "down" | "up" => {
                let len = self.data.recents.len();
                self.selected = match (key, self.selected) {
                    ("down", None) => (len > 0).then_some(0),
                    ("down", Some(i)) => Some((i + 1).min(len - 1)),
                    (_, Some(i)) => i.checked_sub(1),
                    _ => None,
                };
                self.focus_selection(window, cx);
            }
            "left" | "right" => {
                let page = match (self.page, key) {
                    (StartPage::Open, "left") | (StartPage::New, "left") => StartPage::New,
                    (StartPage::Open, _) | (StartPage::Join, "right") => StartPage::Join,
                    _ => StartPage::Open,
                };
                self.select(page, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn recent(&self, i: usize, recent: &Recent, cx: &Context<Self>) -> impl IntoElement + use<> {
        let selected = self.selected == Some(i);
        let path = recent.path.clone();
        let folder = path.parent().map(shown).unwrap_or_default();
        let shared = if recent.shared_with.is_empty() {
            String::new()
        } else {
            format!("Shared with {}", recent.shared_with.join(", "))
        };
        let row = div()
            .id((gpui::SharedString::from(path.display().to_string()), i))
            .debug_selector(move || format!("recent-{i}"))
            .relative();
        ui::findable(row, "recent", recent.name.clone())
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(54.))
            .rounded_md()
            .when(selected, |row| row.bg(theme::accent_soft()))
            .when(recent.missing, |row| row.text_color(theme::text_dim()))
            .when(!recent.missing, |row| {
                row.cursor_pointer()
                    .when(!selected, |row| row.hover(|s| s.bg(theme::control())))
                    .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                        this.selected = Some(i);
                        this.focus_selection(window, cx);
                        if click.click_count() == 2 {
                            this.confirm(window, cx);
                        }
                    }))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(recent.name.clone()))
                    .child(dim(folder)),
            )
            .child(
                div()
                    .min_w_0()
                    .max_w(px(170.))
                    .flex()
                    .flex_col()
                    .items_end()
                    .when(!recent.missing, |col| col.child(dim(recent.when.clone())))
                    .when(!shared.is_empty() && !recent.missing, |col| {
                        col.child(dim(shared).max_w_full())
                    }),
            )
            .when(recent.missing, |row| {
                row.child(
                    ui::button(format!("forget-{i}"), "Remove from List")
                        .text_xs()
                        .text_color(theme::text())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(StartEvent::Forget { path: path.clone() })
                        })),
                )
            })
    }

    fn form(&self, cx: &Context<Self>) -> Div {
        let asking = self.page == StartPage::Join && !self.naming_copy;
        let title = if asking {
            "Invite"
        } else if self.naming_copy {
            "Folder Name"
        } else {
            "Name"
        };
        let hint = if asking {
            "For now only Moss windows on this Mac can join.".into()
        } else {
            format!("Location  {}", shown(&self.data.default_folder))
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .children(self.field().map(|field| {
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_none().child(title))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.selected = None;
                                    cx.notify();
                                }),
                            )
                            .child(field.clone()),
                    )
            }))
            .when(self.page != StartPage::Open, |form| {
                form.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(dim(hint).min_w_0().flex_1())
                        .when(!asking, |row| {
                            row.child(ui::button("project-folder", "Choose…").text_xs().on_click(
                                cx.listener(|_, _, _, cx| cx.emit(StartEvent::ChooseFolder)),
                            ))
                        }),
                )
            })
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_xs().text_color(theme::alarm()).child(error)),
            )
    }
}

fn dim(text: String) -> Div {
    div()
        .text_xs()
        .text_color(theme::text_dim())
        .truncate()
        .child(text)
}

/// As one says it: without the way to the home folder.
fn shown(folder: &Path) -> String {
    let home = std::env::home_dir().unwrap_or_default();
    match folder.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => folder.display().to_string(),
    }
}

pub(crate) fn check_invite(text: &str) -> Result<(), &'static str> {
    if !text.starts_with("moss://") {
        return Err("Paste an invite that starts with moss://.");
    }
    let invite = text.parse::<moss_sync::Invite>().map_err(
        |_| "The address or invite code is incomplete. Copy the full link from Share Project.",
    )?;
    if !invite.address.ip().is_loopback() {
        return Err("This invite points to another computer. Ask for an invite from this Mac.");
    }
    if invite.address.port() == 0 {
        return Err("The invite has no usable port. Ask the host to share again.");
    }
    Ok(())
}

impl Render for StartWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = |page, id: &'static str, label: &'static str| {
            ui::toggle(id, label, self.page == page && self.selected.is_none()).on_click(
                cx.listener(move |this, _, window, cx| {
                    this.select(page, window, cx);
                    if page == StartPage::Open {
                        cx.emit(StartEvent::OpenPanel);
                    }
                }),
            )
        };
        let label = match (self.selected, self.page) {
            (Some(_), _) => "Open",
            (_, StartPage::New) => "Create",
            (_, StartPage::Open) => "Open…",
            (_, StartPage::Join) if self.naming_copy => "Join",
            _ => "Continue",
        };
        let missing = self.selected.is_some_and(|i| self.data.recents[i].missing);
        let update = crate::updates::ready(cx).map(|version| {
            ui::button("update", format!("Update to Moss {version}…")).on_click(|_, window, cx| {
                window.dispatch_action(Box::new(crate::commands::CheckForUpdates), cx);
            })
        });
        let chooser = div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(theme::panel())
            .key_context("TextField")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key))
            .on_key_down(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .flex_wrap()
                    .child(tab(StartPage::New, "new-project", "New Project"))
                    .child(tab(StartPage::Open, "open-panel", "Open…"))
                    .child(tab(StartPage::Join, "join-invite", "Join with Invite")),
            )
            .child(self.form(cx))
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme::border())
                    .text_xs()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child("Recent Projects")
                    .child(
                        ui::toggle("reopen-last", "Reopen Last Project", self.data.reopen_last)
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.emit(StartEvent::ReopenLast(!this.data.reopen_last))
                            })),
                    ),
            )
            .child(
                div()
                    .id("recents")
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(self.data.recents.is_empty(), |list| {
                        list.child(dim("No recent projects.".into()))
                    })
                    .children(
                        self.data
                            .recents
                            .iter()
                            .enumerate()
                            .map(|(i, r)| self.recent(i, r, cx)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap_2()
                    .items_center()
                    .when(self.naming_copy, |row| {
                        row.child(ui::button("back-to-invite", "Back").on_click(cx.listener(
                            |this, _, window, cx| this.select(StartPage::Join, window, cx),
                        )))
                    })
                    .children(update)
                    .child(div().flex_1())
                    .when(self.project_open, |row| {
                        row.child(
                            ui::button("cancel-start", "Cancel")
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(StartEvent::Close))),
                        )
                    })
                    .when(missing, |row| {
                        row.child(ui::placeholder("missing-project", "Missing"))
                    })
                    .when(!missing, |row| {
                        row.child(
                            ui::primary("choose-project", label)
                                .min_w(px(80.))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.confirm(window, cx)),
                                ),
                        )
                    }),
            );
        div()
            .size_full()
            .text_size(px(13.0))
            .text_color(theme::text())
            .child(chooser)
    }
}

/// --mute --show people --capture /path/to/people.png 0. Never opens a native
/// window. The fixtures don't need a document, audio device or plugin catalog.
#[cfg(feature = "capture")]
pub(crate) mod preview {
    use super::*;
    use crate::args::Args;
    use crate::history_panel::{HistoryLine, HistoryPanel};
    use crate::musical_typing::MusicalTyping;
    use crate::people_panel::{PeopleData, PeoplePanel, PersonData, Transfer, TransferKind};
    use crate::share_dialog::{ShareData, ShareDialog, ShareState, share_button};
    use gpui::{AnyView, App, HeadlessAppContext, size};
    use std::{
        process::ExitCode,
        sync::Arc,
        time::{Duration, UNIX_EPOCH},
    };

    struct Preview {
        view: AnyView,
        bar: Option<Vec<PersonData>>,
    }

    impl Render for Preview {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .size_full()
                .bg(theme::window())
                .text_color(theme::text())
                .text_size(px(13.0))
                .children(self.bar.as_ref().map(|people| {
                    div()
                        .flex()
                        .justify_end()
                        .p_2()
                        .child(share_button(people, true))
                }))
                .child(self.view.clone())
        }
    }

    pub fn capture(name: &str, args: &Args) -> ExitCode {
        let Some((path, _)) = args.capture.as_ref().filter(|_| args.mute) else {
            eprintln!("Use --mute --show NAME --capture PATH 0.");
            return ExitCode::FAILURE;
        };
        let (width, height) = match name {
            "field" | "field-selection" => (352., 196.),
            "field-narrow" => (184., 196.),
            "start" | "join" => (640., 500.),
            "start-empty" | "start-narrow" | "join-error" => (380., 420.),
            "people" | "history" | "history-hover" => (280., 540.),
            "people-empty" | "history-empty" | "people-narrow" | "history-narrow" => (202., 400.),
            "share" | "share-new" | "offline" | "refused" => (466., 480.),
            "roll" => (920., 340.),
            "roll-empty" | "roll-narrow" => (470., 300.),
            "typing" => (670., 248.),
            "typing-narrow" => (390., 300.),
            _ => {
                eprintln!(
                    "Choose start, join, share, share-new, offline, refused, people, history or typing."
                );
                return ExitCode::FAILURE;
            }
        };
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let result = cx
            .open_window(size(px(width), px(height)), |window, cx| {
                let preview = build(name, window, cx);
                cx.new(|_| preview)
            })
            .and_then(|handle| {
                cx.run_until_parked();
                cx.update_window(handle.into(), |_, window, cx| {
                    if name == "history-hover" {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: gpui::point(px(55.), px(270.)),
                                pressed_button: None,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                    }
                    if name == "join-error" {
                        window.dispatch_keystroke(
                            gpui::Keystroke::parse("enter").expect("valid Return key"),
                            cx,
                        );
                    }
                    window.draw(cx).clear(cx);
                })?;
                Ok(cx.capture_screenshot(handle.into())?.save(path)?)
            });
        match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Couldn't save the preview: {error}");
                ExitCode::FAILURE
            }
        }
    }

    fn build(name: &str, window: &mut Window, cx: &mut App) -> Preview {
        let people: Vec<_> = [
            ("Sam Lee", "Editing Bass"),
            ("Jamie Rivera", "Recording on Vocals"),
            (
                "Maximilian Reyes de la Cruz",
                "Arranging a very long passage",
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (name, status))| PersonData {
            id: [i as u8; 16],
            name: name.into(),
            colour: theme::track(i).wave,
            you: i == 0,
            online: i != 2,
            together: false,
            status: status.into(),
        })
        .collect();
        let mut bar = None;
        let view: AnyView = match name {
            "field" | "field-selection" | "field-narrow" => {
                crate::text_field::preview(name, window, cx)
            }
            "start" | "start-empty" | "start-narrow" | "join" | "join-error" => {
                let mut recents: Vec<_> = [
                    "Pacific Avenue",
                    "Summer Demo with a rather long project title and an alternate ending",
                    "Ferry Song",
                ]
                .into_iter()
                .enumerate()
                .map(|(i, title)| Recent {
                    path: PathBuf::from("~/Music/Moss").join(title),
                    name: title.into(),
                    when: ["Today, 9:47 AM", "Yesterday", "Dec 4, 2026 · 20:43"][i].into(),
                    shared_with: if i == 0 {
                        vec!["Jamie".into(), "Max".into()]
                    } else {
                        vec![]
                    },
                    missing: i == 2,
                })
                .collect();
                if name == "start-empty" {
                    recents.clear();
                }
                let data = StartData {
                    recents,
                    reopen_last: false,
                    suggested_name: "Untitled 3".into(),
                    default_folder: "~/Music/Moss".into(),
                };
                cx.new(|cx| {
                    let mut view = StartWindow::new(data, name.starts_with("join"), window, cx);
                    if name.starts_with("join") {
                        view.select(StartPage::Join, window, cx);
                        view.invite.update(cx, |field, cx| {
                            field.set_value("moss://127.0.0.1".into(), false, cx)
                        });
                    }
                    view
                })
                .into()
            }
            "people" | "people-empty" | "people-narrow" => cx
                .new(|cx| {
                    let mut view = PeoplePanel::default();
                    if name != "people-empty" {
                        view.set_data(
                            PeopleData {
                                people,
                                together: true,
                                started_by: Some("Jamie Rivera".into()),
                                connection: "Connected · All changes sent".into(),
                                transfers: vec![
                                    Transfer {
                                        name: "Piano.wav".into(),
                                        kind: TransferKind::Sending,
                                        fraction: Some(0.43),
                                    },
                                    Transfer {
                                        name: "Lead".into(),
                                        kind: TransferKind::Rendering {
                                            current: 2,
                                            total: 3,
                                        },
                                        fraction: None,
                                    },
                                ],
                            },
                            cx,
                        );
                    }
                    view
                })
                .into(),
            "history" | "history-empty" | "history-narrow" | "history-hover" => cx
                .new(|cx| {
                    let mut view = HistoryPanel::default();
                    if name != "history-empty" {
                        let lines = (0..16)
                            .map(|i| HistoryLine {
                                id: [i as u8; 16],
                                person: people[i % 3].clone(),
                                label: [
                                    "Saved Project",
                                    "Recorded Vocals",
                                    "Changed tempo to 104 BPM",
                                    "Split a region",
                                ][i % 4]
                                    .into(),
                                time: UNIX_EPOCH
                                    + Duration::from_secs(1797159600 - i as u64 * 18000),
                                undone: i == 1,
                                saved: i % 4 == 0,
                                conflict: i == 2,
                                can_undo: i % 4 != 0 && i % 3 == 0,
                            })
                            .collect();
                        view.set_data(lines, cx);
                    }
                    view
                })
                .into(),
            "roll" | "roll-empty" | "roll-narrow" => cx
                .new(|cx| {
                    use crate::piano_roll::{PianoRoll, RollContent, RollNote};
                    use moss_model::TICKS_PER_QUARTER as Q;
                    let mut roll = PianoRoll::new(cx);
                    if name != "roll-empty" {
                        roll.set_content(
                            Some(RollContent {
                                id: 1,
                                name: "Electric Piano · Last chorus with a long region name".into(),
                                color: theme::track(1).wave,
                                region: (5 * Q, 12 * Q),
                                offset: 4 * Q,
                                notes: (0..16)
                                    .map(|i| RollNote {
                                        id: i as u128 + 1,
                                        start: i * Q / 2,
                                        length: Q / 2,
                                        key: [60, 64, 67, 71, 62, 65, 69, 72][i as usize % 8],
                                        velocity: 48 + i as u8 * 5,
                                    })
                                    .collect(),
                                controls: Default::default(),
                                before: Default::default(),
                                bars: Default::default(),
                                locked_by: (name == "roll-narrow")
                                    .then(|| "Maximilian Reyes de la Cruz".into()),
                            }),
                            cx,
                        );
                        roll.set_playhead(7.5 * Q as f64, true);
                    }
                    roll
                })
                .into(),
            "typing" | "typing-narrow" => cx.new(|cx| MusicalTyping::new(window, cx)).into(),
            _ => {
                let state = match name {
                    "share-new" => ShareState::NotShared,
                    "offline" => ShareState::Offline {
                        reason: "The host disconnected.".into(),
                    },
                    "refused" => ShareState::Refused {
                        reason: "The invite has expired.".into(),
                    },
                    _ => ShareState::Connected,
                };
                let is_host = name != "refused";
                let invite = is_host.then(|| {
                    format!(
                        "moss://127.0.0.1:4050/{}/{}",
                        "a".repeat(32),
                        "0".repeat(64)
                    )
                });
                bar = Some(if name == "share-new" {
                    vec![]
                } else {
                    people.clone()
                });
                cx.new(|cx| {
                    let mut dialog = ShareDialog::new(window, cx);
                    dialog.set_data(
                        ShareData {
                            state,
                            unsent: if name == "offline" { 4 } else { 0 },
                            invite,
                            people,
                            is_host,
                        },
                        cx,
                    );
                    dialog
                })
                .into()
            }
        };
        Preview { view, bar }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ClipboardItem, TestAppContext, VisualTestContext, size};
    use std::path::Path;

    fn data() -> StartData {
        let recents = ["Verse", "Chorus", "Bridge"]
            .into_iter()
            .map(|title| Recent {
                name: title.into(),
                path: Path::new("Music").join(title),
                missing: title == "Chorus",
                when: "Today".into(),
                shared_with: vec![],
            })
            .collect();
        StartData {
            recents,
            reopen_last: false,
            default_folder: "Music".into(),
            suggested_name: "Untitled 3".into(),
        }
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let p = cx.debug_bounds(id).unwrap().center();
        cx.simulate_click(p, Default::default());
    }

    #[test]
    fn suggests_the_first_gap_without_creating_a_project() {
        let folder = std::env::temp_dir().join(format!("moss-start-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        for n in [1, 2, 4] {
            std::fs::create_dir(folder.join(format!("Untitled {n}.moss"))).unwrap();
        }
        let data = StartData::in_folder(vec![], folder.clone()).unwrap();
        assert_eq!(data.suggested_name, "Untitled 3");
        assert!(!folder.join("Untitled 3.moss").exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn choose_forget_or_open_panel(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_resize(size(px(425.), px(420.)));
        cx.simulate_keystrokes("down down enter");
        assert!(events.try_recv().is_err());
        click(cx, "forget-1");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Forget { path }) if path == Path::new("Music/Chorus"))
        );
        cx.simulate_keystrokes("down enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Open { path }) if path == Path::new("Music/Bridge"))
        );
        click(cx, "recent-0");
        click(cx, "choose-project");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Open { path }) if path == Path::new("Music/Verse"))
        );
        click(cx, "open-panel");
        assert!(matches!(events.try_recv(), Ok(StartEvent::OpenPanel)));
        cx.simulate_keystrokes("escape");
        assert!(matches!(events.try_recv(), Ok(StartEvent::Close)));
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn default_name_and_no_escape_without_a_project(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), false, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_keystrokes("escape enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::New { name, folder })
                if name == "Untitled 3" && folder == Path::new("Music"))
        );
        cx.simulate_input("test");
        cx.simulate_keystrokes("enter");
        assert!(matches!(events.try_recv(), Ok(StartEvent::New { name, .. }) if name == "test"));
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn paste_checks_the_invite_then_asks_for_a_safe_folder_name(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let mut events = cx.events(&view);
        click(cx, "join-invite");
        let invite = format!(
            "moss://127.0.0.1:4050/{}/{}",
            "ab".repeat(16),
            "cd".repeat(32)
        );
        for bad in [
            "http://example.org".into(),
            "moss://127.0.0.1:4050/half".into(),
            invite.replace("127.0.0.1", "192.0.2.1"),
            invite.replace("4050", "0"),
        ] {
            cx.write_to_clipboard(ClipboardItem::new_string(bad));
            cx.simulate_keystrokes("cmd-v enter");
            assert!(cx.read(|cx| view.read(cx).error.is_some()));
            assert!(events.try_recv().is_err());
        }
        cx.write_to_clipboard(ClipboardItem::new_string(format!(" {invite}\n")));
        cx.simulate_keystrokes("cmd-v enter");
        assert!(cx.read(|cx| view.read(cx).naming_copy));
        assert!(events.try_recv().is_err());
        cx.simulate_input("../test");
        cx.simulate_keystrokes("enter");
        assert!(cx.read(|cx| view.read(cx).error.is_some()));
        assert!(events.try_recv().is_err());
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("duet");
        click(cx, "choose-project");
        assert!(
            events.try_recv().unwrap()
                == StartEvent::Join {
                    invite,
                    folder: "Music".into(),
                    name: "duet".into()
                }
        );
        assert!(events.try_recv().is_err());
    }
}
