//! What is asked about tracks and regions. A rename keeps its original IDs
//! even if the selection changes before Return.

use crate::icons::{Icon, icon};
use crate::timeline::Timeline;
use crate::ui::Floating;
use crate::{theme, ui};
use gpui::{Context, Div, FontWeight, MouseButton, Window, div, prelude::*, px};
use moss_model::{TrackId, TrackKind};

pub enum Dialog {
    New,
    Delete(TrackId),
    Rename(&'static str, ui::Editor),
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
                ui::button(id, label)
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
        if self.dialog.is_some() || self.document.read(cx).project().track_count() > 0 {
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
        let cancel = ui::button("cancel-track", "Cancel")
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)));
        let content = match self.dialog.as_ref()? {
            Dialog::Rename(name, editor) => panel()
                .w(px(268.))
                .child(title(name))
                .child(editor.field.clone()),
            Dialog::New => panel()
                .child(title("New Track"))
                .child(self.choices(cx))
                .child(div().flex().justify_end().child(cancel)),
            Dialog::Delete(id) => {
                let id = *id;
                let track = self.document.read(cx).project().track(id)?;
                panel()
                    .w(px(292.))
                    .child(title("Delete track and its regions?"))
                    .child(
                        div()
                            .truncate()
                            .text_color(theme::text_dim())
                            .child(track.name.clone()),
                    )
                    .child(
                        div().flex().justify_end().gap_2().child(cancel).child(
                            ui::toggle_in(theme::alarm(), "confirm-delete", "Delete", true)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.delete_track(id, cx)),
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
                        this.cancel(cx);
                        this.focus.focus(window, cx);
                    }),
                )
                .child(content.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())),
        )
    }
}
