//! The choices shown over the tracks area. A rename keeps its original IDs
//! even if the selection changes before Return.

use crate::timeline::Timeline;
use crate::{theme, ui};
use gpui::{Context, Div, MouseButton, Window, div, prelude::*, px};
use moss_model::{TrackId, TrackKind};

pub enum Dialog {
    New,
    Delete(TrackId),
    Rename(&'static str, ui::Editor),
}

impl Timeline {
    pub fn new_tracks(&mut self, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::New);
        cx.notify();
    }

    pub fn ask_delete(&mut self, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let Some(id) = w.selection().track else {
            return;
        };
        if w.project().clips_on(id).next().is_some() {
            self.dialog = Some(Dialog::Delete(id));
            cx.notify();
        } else {
            self.delete_track(id, cx);
        }
    }

    fn delete_track(&mut self, id: TrackId, cx: &mut Context<Self>) {
        self.dialog = None;
        self.document.update(cx, |w, cx| {
            let tracks = w.project().tracks_in_order();
            let next = tracks
                .iter()
                .position(|t| t.id == id)
                .and_then(|i| {
                    tracks
                        .get(i + 1)
                        .or_else(|| i.checked_sub(1).and_then(|i| tracks.get(i)))
                })
                .map(|t| t.id);
            if w.edit(cx, |e| e.delete_tracks(&[id])).is_some() {
                w.select(next, vec![], cx);
            }
        });
        cx.notify();
    }

    pub fn rename_track(&mut self, id: TrackId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.document.read(cx).project().track(id) else {
            return;
        };
        let field = ui::Editor::open(
            t.name.clone(),
            window,
            cx,
            move |this: &mut Self, name, cx| {
                if name.is_empty() {
                    return false;
                }
                this.document
                    .update(cx, |w, cx| w.edit(cx, |e| e.rename_track(id, name)));
                true
            },
            |this| this.dialog = None,
        );
        self.dialog = Some(Dialog::Rename("Rename Track", field));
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
        let field = ui::Editor::open(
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

    fn choices(&self, cx: &Context<Self>) -> Div {
        let mut row = div().flex().gap_2().items_center().justify_center();
        for (id, label, kind) in [
            (
                "new-instrument",
                "Software Instrument",
                TrackKind::Instrument,
            ),
            ("new-audio", "Audio", TrackKind::Audio),
        ] {
            row = row.child(
                ui::button(id, label)
                    .h(px(32.))
                    .px_3()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.add_track(kind, cx);
                    })),
            );
        }
        row
    }

    pub fn overlay(&self, cx: &Context<Self>) -> Option<Div> {
        let w = self.document.read(cx);
        let center = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(theme::text());
        let panel = div()
            .occlude()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(theme::control_hover())
            .bg(theme::panel())
            .shadow_lg();
        let cancel = ui::button("cancel-track", "Cancel")
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)));
        let content = match &self.dialog {
            Some(Dialog::Rename(title, editor)) => {
                panel.w(px(268.)).child(*title).child(editor.field.clone())
            }
            Some(Dialog::New) => panel
                .child("New Track")
                .child(self.choices(cx))
                .child(cancel),
            Some(Dialog::Delete(id)) => {
                let id = *id;
                let track = w.project().track(id)?;
                panel
                    .w(px(292.))
                    .child("Delete track and its regions?")
                    .child(
                        div()
                            .truncate()
                            .text_color(theme::text_dim())
                            .child(track.name.clone()),
                    )
                    .child(
                        div().flex().justify_end().gap_2().child(cancel).child(
                            ui::toggle_in(theme::playhead(), "confirm-delete", "Delete", true)
                                .text_color(theme::window())
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.delete_track(id, cx)),
                                ),
                        ),
                    )
            }
            None if w.error().is_some() => {
                return Some(
                    center.items_start().pt_2().child(
                        panel
                            .max_w(px(420.))
                            .debug_selector(|| "edit-error".into())
                            .child(w.error()?.to_owned())
                            .child(
                                ui::button("dismiss-error", "OK")
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                            ),
                    ),
                );
            }
            None if w.project().track_count() == 0 => {
                return Some(
                    center.child(
                        panel
                            .items_center()
                            .child("New Track")
                            .child(self.choices(cx)),
                    ),
                );
            }
            None => return None,
        };
        Some(
            center
                .occlude()
                .bg(theme::lcd().opacity(0.45))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.cancel(cx);
                        this.focus.focus(window, cx);
                    }),
                )
                .child(content.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())),
        )
    }
}
