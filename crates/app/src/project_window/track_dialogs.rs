//! What is asked about tracks and regions. A rename keeps its original IDs
//! even if the selection changes before Return.

use crate::settings::MoveAutomation;
use crate::timeline::Timeline;
use crate::timeline::region_automation::Placement;
use crate::widgets::Floating;
use crate::widgets::icons::{Icon, icon};
use crate::{widgets, widgets::theme};
use gpui::{Context, Div, FontWeight, MouseButton, Window, div, prelude::*, px};
use moss_project_model::{StackKind, TrackId, TrackKind};

pub enum Dialog {
    New,
    Stack,
    Delete(Vec<TrackId>),
    Automation(Placement, bool),
    Rename(&'static str, widgets::Editor),
}

fn title(text: &'static str) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text)
}

fn panel() -> Div {
    div().occlude().flex().flex_col().gap_3().p_3().floating()
}

/// All over what it is in, with its content in the middle.
fn center() -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.0))
        .text_color(theme::text())
}

impl Timeline {
    pub fn answer_automation(&mut self, choice: MoveAutomation, cx: &mut Context<Self>) {
        let Some(Dialog::Automation(placement, remember)) = self.dialog.take() else {
            return;
        };
        if self.place_with(placement, choice, cx).is_some() && remember {
            self.set_move_automation(choice, cx);
        }
        cx.notify();
    }

    pub fn stack_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::Stack);
        cx.notify();
    }

    pub fn create_stack(&mut self, kind: StackKind, cx: &mut Context<Self>) {
        self.dialog = None;
        self.document.update(cx, |w, cx| {
            let tracks = w.session().selected_tracks();
            if let Some(id) = w.change(cx, |s| s.create_track_stack(&tracks, kind, "")) {
                w.select_track(id, cx);
            }
        });
        cx.notify();
    }

    pub fn change_stack(&mut self, convert: bool, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            let Some(id) = w.stack_target() else {
                return;
            };
            if convert {
                if let Some(bus) = w.change(cx, |s| s.convert_folder_stack(id)) {
                    w.select_track(bus, cx);
                }
            } else if let Some(ids) = w.change(cx, |s| s.flatten_track_stack(id))
                && let Some(&first) = ids.first()
            {
                w.select_tracks(first, &ids, false, cx);
            }
        });
        cx.notify();
    }

    pub fn new_tracks(&mut self, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::New);
        cx.notify();
    }

    pub fn ask_delete(&mut self, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let mut ids = w.session().selected_tracks();
        ids.retain(|&id| id != TrackId::OUTPUT);
        if ids.is_empty() {
            return;
        }
        ids = w.project().with_subtracks(&ids);
        if ids.len() > 1 || w.project().clips_on(ids[0]).next().is_some() {
            self.dialog = Some(Dialog::Delete(ids));
            cx.notify();
        } else {
            self.delete_tracks(&ids, cx);
        }
    }

    fn delete_tracks(&mut self, ids: &[TrackId], cx: &mut Context<Self>) {
        self.dialog = None;
        self.document.update(cx, |w, cx| {
            let tracks = w.session().visible_tracks(false);
            let i = tracks.iter().position(|t| ids.contains(&t.id)).unwrap_or(0);
            let next = tracks[i..]
                .iter()
                .chain(tracks[..i].iter().rev())
                .find(|t| !ids.contains(&t.id))
                .map(|t| t.id);
            if w.edit(cx, |e| e.delete_tracks_exact(ids)).is_some() {
                w.select(next, vec![], cx);
            }
        });
        cx.notify();
    }

    pub fn rename_selected_track(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.document.read(cx).selection().track {
            self.reveal(id, cx);
            self.rename_track(id, window, cx);
        }
    }

    pub fn rename_track(&mut self, id: TrackId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.document.read(cx).project().track(id) else {
            return;
        };
        let ids = self.document.read(cx).session().selected_strips(id);
        let title = if ids.len() > 1 {
            "Rename Tracks"
        } else {
            "Rename Track"
        };
        let field = widgets::Editor::open(
            t.name.clone(),
            window,
            cx,
            move |this: &mut Self, name, cx| {
                if name.is_empty() {
                    return false;
                }
                this.document
                    .update(cx, |w, cx| w.change(cx, |s| s.rename_tracks(&ids, name)));
                true
            },
            |this| this.dialog = None,
        );
        self.dialog = Some(Dialog::Rename(title, field));
    }

    pub fn rename_regions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let Some(c) = w.selected_regions().next() else {
            return;
        };
        let ids = w.selection().regions.clone();
        let title = if ids.len() == 1 {
            "Rename Region"
        } else {
            "Rename Regions"
        };
        let field = widgets::Editor::open(
            c.name.clone(),
            window,
            cx,
            move |this: &mut Self, name, cx| {
                if name.is_empty() {
                    return false;
                }
                this.document
                    .update(cx, |w, cx| w.edit(cx, |e| e.rename_clips(&ids, name)));
                true
            },
            |this| this.dialog = None,
        );
        self.dialog = Some(Dialog::Rename(title, field));
    }

    /// One large button for each kind of track.
    fn choices(&self, cx: &Context<Self>) -> Div {
        let kinds = [
            (
                "new-instrument",
                "Software Instrument",
                Icon::Keys,
                TrackKind::Instrument,
            ),
            ("new-audio", "Audio", Icon::Wave, TrackKind::Audio),
        ];
        div()
            .flex()
            .gap_2()
            .children(kinds.map(|(id, label, shape, kind)| {
                widgets::button(id, label)
                    .w(px(148.))
                    .h(px(84.))
                    .flex_col_reverse()
                    .gap_2()
                    .child(icon(shape, 26.0, theme::accent()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.add_track(kind, cx);
                    }))
            }))
    }

    /// What a project without tracks shows in their place.
    pub fn first_track(&self, cx: &Context<Self>) -> Option<Div> {
        if self.dialog.is_some()
            || !self
                .document
                .read(cx)
                .session()
                .visible_tracks(false)
                .is_empty()
        {
            return None;
        }
        let choices = panel()
            .items_center()
            .child(title("New Track"))
            .child(self.choices(cx));
        Some(center().child(choices))
    }

    /// Goes over the whole window, as the tracks may not have enough room for it.
    pub fn render_dialog(&self, cx: &Context<Self>) -> Option<Div> {
        let cancel = widgets::button("cancel-track", "Cancel")
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)));
        let content = match self.dialog.as_ref()? {
            Dialog::Rename(name, editor) => panel()
                .w(px(268.))
                .child(title(name))
                .child(editor.field.clone()),
            Dialog::Stack => panel()
                .child(title("Create Track Stack"))
                .child(
                    div().flex().gap_2().children(
                        [
                            (
                                "folder-stack",
                                "Folder Stack",
                                Icon::Folder,
                                StackKind::Folder,
                            ),
                            (
                                "summing-stack",
                                "Summing Stack",
                                Icon::Mixer,
                                StackKind::Summing,
                            ),
                        ]
                        .map(|(id, label, shape, kind)| {
                            widgets::button(id, label)
                                .w(px(154.))
                                .h(px(84.))
                                .flex_col_reverse()
                                .gap_2()
                                .child(icon(shape, 26., theme::accent()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.create_stack(kind, cx);
                                }))
                        }),
                    ),
                )
                .child(div().flex().justify_end().child(cancel)),
            Dialog::New => panel()
                .child(title("New Track"))
                .child(self.choices(cx))
                .child(div().flex().justify_end().child(cancel)),
            Dialog::Automation(placement, remember) => {
                let (verb, leave, count) = match placement {
                    Placement::Cut(s) => ("Cut", "Leave Automation", s.regions.len()),
                    Placement::Regions {
                        copy: true,
                        targets,
                        ..
                    }
                    | Placement::Paste { targets, .. } => ("Copy", "Don’t Copy", targets.len()),
                    Placement::Regions { targets, .. } => ("Move", "Don’t Move", targets.len()),
                };
                let what = if count == 1 { "region" } else { "regions" };
                let question = format!("{verb} track automation with the {what}?");
                let check = widgets::checkbox("automation-remember", *remember)
                    .child("Don’t ask again")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(Dialog::Automation(_, remember)) = &mut this.dialog {
                            *remember = !*remember;
                            cx.notify();
                        }
                    }));
                let no = widgets::button("automation-no", leave).on_click(
                    cx.listener(|this, _, _, cx| this.answer_automation(MoveAutomation::Never, cx)),
                );
                let yes =
                    widgets::primary("automation-yes", verb).on_click(cx.listener(
                        |this, _, _, cx| this.answer_automation(MoveAutomation::Always, cx),
                    ));
                panel()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(question))
                    .child(check)
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(cancel)
                            .child(no)
                            .child(yes),
                    )
            }
            Dialog::Delete(ids) => {
                let ids = ids.clone();
                let project = self.document.read(cx).project();
                let count: usize = ids.iter().map(|&id| project.clips_on(id).count()).sum();
                let tracks = if ids.len() == 1 { "track" } else { "tracks" };
                let regions = if count == 1 { "region" } else { "regions" };
                let question = format!("Delete {} {tracks} and {count} {regions}?", ids.len());
                let names = ids
                    .iter()
                    .filter_map(|&id| project.track(id))
                    .map(|t| t.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                panel()
                    .w(px(320.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(question))
                    .child(div().truncate().text_color(theme::text_dim()).child(names))
                    .child(
                        div().flex().justify_end().gap_2().child(cancel).child(
                            widgets::toggle_in(theme::alarm(), "confirm-delete", "Delete", true)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.delete_tracks(&ids, cx)),
                                ),
                        ),
                    )
            }
        };
        Some(
            center()
                .occlude()
                .bg(theme::shade())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        // This question never had the focus.
                        let asks = matches!(this.dialog, Some(Dialog::Automation(..)));
                        this.cancel(cx);
                        if !asks {
                            this.focus.focus(window, cx);
                        }
                    }),
                )
                .child(content.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())),
        )
    }
}
