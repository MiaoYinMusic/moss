//! File > Project Alternatives: going to another one, a new one, and the list of all.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    Context, DismissEvent, Div, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, MouseButton, SharedString, Subscription, Window, div, prelude::*, px,
};
use moss_project_model::{Alternative, ChangeId, Editor};
use moss_project_session::{Session, SessionError};

use super::history_panel::file_time;
use super::{ProjectWindow, offer_recordings};
use crate::commands::{EditAlternatives, NewAlternative, OpenAlternative};
use crate::project_window::workspace::Workspace;
use crate::widgets::Floating;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::{widgets, widgets::theme};

impl ProjectWindow {
    pub(super) fn alternative_actions(&self, root: Div, cx: &Context<Self>) -> Div {
        if self.bounce_dialog.is_some()
            || self.share_dialog.is_some()
            || self.entry.is_some()
            || self.timeline.read(cx).dialog.is_some()
        {
            return root;
        }
        let can_have_some = self.document.read(cx).session().can_have_alternatives();
        root.on_action(cx.listener(|this, action: &OpenAlternative, window, cx| {
            this.open_alternative(action.id, window, cx);
        }))
        .on_action(cx.listener(|this, _: &EditAlternatives, window, cx| {
            this.close_menus(window, cx);
            let previous = window.focused(cx).unwrap_or_else(|| this.focus.clone());
            let document = this.document.clone();
            let dialog = cx.new(|cx| AlternativeList::new(document, window, cx));
            this.show_bounce(dialog, previous, window, cx);
        }))
        // In a shared song the menu shows it in grey.
        .when(can_have_some, |root| {
            root.on_action(cx.listener(|this, _: &NewAlternative, window, cx| {
                this.close_menus(window, cx);
                if !this.may_leave_song(window, cx) {
                    return;
                }
                let previous = window.focused(cx).unwrap_or_else(|| this.focus.clone());
                let document = this.document.clone();
                let dialog = cx.new(|cx| NewDialog::new(document, window, cx));
                this.show_bounce(dialog, previous, window, cx);
            }))
        })
    }

    fn open_alternative(&mut self, id: ChangeId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menus(window, cx);
        if self.document.read(cx).session().editor().alternative() == id
            || !self.may_leave_song(window, cx)
        {
            return;
        }
        (self.document).update(cx, |w, cx| w.change(cx, |s| s.open_alternative(id)));
    }

    /// Says what is in the way. A recording that was interrupted is one more question.
    fn may_leave_song(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let session = self.document.read(cx).session();
        let Err(problem) = session.check_leaving() else {
            return true;
        };
        self.complain(problem.to_string(), cx);
        offer_recordings(&self.document, window, cx);
        false
    }
}

fn dialog(selector: &'static str, title: &'static str) -> Div {
    div()
        .debug_selector(move || selector.into())
        .occlude()
        .w(px(400.0))
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .floating()
        .key_context("TextField")
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
}

/// Over the whole window, with the dialog in the middle.
fn centered(dialog: impl IntoElement) -> Div {
    div()
        .absolute()
        .inset_0()
        .occlude()
        .bg(theme::shade())
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.0))
        .text_color(theme::text())
        .child(dialog)
}

fn small(text: impl Into<SharedString>, is_problem: bool) -> Div {
    let color = match is_problem {
        true => theme::alarm(),
        false => theme::text_dim(),
    };
    div().text_xs().text_color(color).child(text.into())
}

// ---- a new one ----------------------------------------------------------------

struct NewDialog {
    document: Entity<Workspace>,
    name: Entity<TextField>,
    problem: Option<SharedString>,
    _field: Subscription,
}

impl EventEmitter<DismissEvent> for NewDialog {}

/// One that nobody has taken yet, also none that was deleted.
fn free_name(all: &[Alternative]) -> String {
    let names = (1..).map(|n| format!("Alternative {n}"));
    let mut free = names.filter(|name| all.iter().all(|it| it.name != *name));
    free.next().unwrap_or_default()
}

impl NewDialog {
    fn new(document: Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = free_name(&document.read(cx).session().editor().alternatives());
        let name = cx.new(|cx| TextField::with_value(name, cx));
        name.focus_handle(cx).focus(window, cx);
        let field = cx.subscribe_in(&name, window, |this, _, event, _, cx| match event {
            TextFieldEvent::Changed => {
                this.problem = None;
                cx.notify();
            }
            TextFieldEvent::Confirmed => this.confirm(cx),
            TextFieldEvent::Cancelled => cx.emit(DismissEvent),
        });
        Self {
            document,
            name,
            problem: None,
            _field: field,
        }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().to_owned();
        let made = (self.document).update(cx, |w, cx| {
            w.attempt(cx, |session| session.new_alternative(&name))
        });
        match made {
            Ok(_) => cx.emit(DismissEvent),
            Err(problem) => {
                self.problem = Some(problem.to_string().into());
                cx.notify();
            }
        }
    }
}

impl Render for NewDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = self.document.read(cx).session().editor().alternatives();
        let hint = "It begins with the song as it is now. What you change in it stays out of the \
            other alternatives.";
        let warning = "A song with alternatives cannot be shared yet, also after you delete them. \
            A later version of Moss will share them.";
        let name = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().text_color(theme::text_dim()).child("Name"))
            .child(div().flex_1().min_w_0().child(self.name.clone()));
        let buttons = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                widgets::button("alternative-cancel", "Cancel")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
            )
            .child(
                widgets::primary("alternative-create", "Create")
                    .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
            );
        let dialog = dialog("new-alternative", "New Alternative")
            .child(name)
            .child(match &self.problem {
                Some(problem) => small(problem.clone(), true),
                None => small(hint, false),
            })
            // Afterwards it is too late to say so.
            .when(all.len() == 1, |d| {
                d.child(small(warning, false).debug_selector(|| "alternative-warning".into()))
            })
            .child(buttons);
        centered(dialog)
    }
}

// ---- the list -----------------------------------------------------------------

struct AlternativeList {
    document: Entity<Workspace>,
    focus: FocusHandle,
    /// With when they were changed last.
    rows: Vec<(Alternative, SharedString)>,
    open: ChangeId,
    selected: ChangeId,
    shows_deleted: bool,
    renaming: Option<widgets::Editor>,
    problem: Option<SharedString>,
}

impl EventEmitter<DismissEvent> for AlternativeList {}

fn rows(editor: &Editor) -> Vec<(Alternative, SharedString)> {
    let now = Some(SystemTime::now());
    let changed = |id| Duration::from_millis(editor.last_change(id).unix_ms());
    let all = editor.alternatives().into_iter();
    all.map(|it| {
        let time = file_time(UNIX_EPOCH + changed(it.id), now);
        (it, time.into())
    })
    .collect()
}

impl AlternativeList {
    fn new(document: Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let editor = document.read(cx).session().editor();
        let open = editor.alternative();
        Self {
            focus,
            rows: rows(editor),
            open,
            selected: open,
            shows_deleted: false,
            renaming: None,
            problem: None,
            document,
        }
    }

    fn shown(&self) -> impl Iterator<Item = &(Alternative, SharedString)> {
        self.rows.iter().filter(|(it, _)| !it.is_gone)
    }

    fn select(&mut self, id: ChangeId, cx: &mut Context<Self>) {
        self.selected = id;
        self.problem = None;
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.shown().map(|(it, _)| it.id).collect();
        let here = ids.iter().position(|id| *id == self.selected).unwrap_or(0);
        self.select(ids[here.saturating_add_signed(by).min(ids.len() - 1)], cx);
    }

    /// Returns whether it was done.
    fn edit(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Session) -> Result<(), SessionError>,
    ) -> bool {
        let result = self.document.update(cx, |w, cx| w.attempt(cx, edit));
        self.problem = result.err().map(|problem| problem.to_string().into());
        self.rows = rows(self.document.read(cx).session().editor());
        cx.notify();
        self.problem.is_none()
    }

    fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.selected;
        let row = self.rows.iter().find(|(it, _)| it.id == id);
        let Some((it, _)) = row.filter(|_| id != ChangeId::MAIN) else {
            return;
        };
        let accept = move |this: &mut Self, name: &str, cx: &mut Context<Self>| {
            this.edit(cx, |session| session.rename_alternative(id, name))
        };
        let close = |this: &mut Self| this.renaming = None;
        let field = widgets::Editor::open(it.name.clone(), window, cx, accept, close);
        self.renaming = Some(field);
        cx.notify();
    }

    fn can_delete(&self) -> bool {
        self.selected != self.open && self.selected != ChangeId::MAIN
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let id = self.selected;
        if self.can_delete() && self.edit(cx, |session| session.delete_alternative(id)) {
            // It is under Deleted Alternatives now.
            self.selected = self.open;
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.is_some() || event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" => self.step(-1, cx),
            "down" => self.step(1, cx),
            "enter" | "escape" => cx.emit(DismissEvent),
            "backspace" | "delete" => self.delete(cx),
            // Musical Typing would play it.
            _ => {}
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    /// A name, what there is to say about it, and what is at the right edge.
    fn row(
        &self,
        index: usize,
        it: &Alternative,
        right: impl IntoElement,
        cx: &Context<Self>,
    ) -> Div {
        let (id, is_open) = (it.id, it.id == self.open);
        let is_selected = self.selected == id;
        let name = match &self.renaming {
            Some(renaming) if is_selected => div().flex_1().min_w_0().child(renaming.field.clone()),
            _ => div().min_w_0().truncate().child(it.name.clone()),
        };
        let note = match it {
            _ if is_open => "Open",
            it if it.needs_update => "Needs a newer Moss",
            _ => "",
        };
        let row = div()
            .debug_selector(move || format!("alternative-{index}"))
            .relative()
            .h(px(32.0))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .when(is_selected, |d| d.bg(theme::accent_soft()))
            .when(!it.is_gone, |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        // Also ends a rename.
                        this.focus.focus(window, cx);
                        this.select(id, cx);
                    }),
                )
            })
            .child(div().w(px(14.0)).flex_none().when(is_open, |d| {
                d.child(icon(Icon::Check, 13.0, theme::accent()))
            }))
            .child(name)
            .child(div().flex_none().text_color(theme::text_dim()).child(note))
            .child(div().flex_1())
            .child(right);
        widgets::findable(row, format!("alternative-{index}"), it.name.clone())
    }

    fn list(&self, id: &'static str, rows: impl IntoIterator<Item = Div>) -> impl IntoElement {
        div()
            .id(id)
            .max_h(px(MOST_ROWS * 32.0))
            .overflow_y_scroll()
            .rounded_md()
            .bg(theme::lcd())
            .children(rows)
    }

    fn deleted(&self, cx: &Context<Self>) -> Option<Div> {
        let deleted: Vec<_> = (self.rows.iter().enumerate())
            .filter(|(_, (it, _))| it.is_gone)
            .collect();
        if deleted.is_empty() {
            return None;
        }
        let triangle = match self.shows_deleted {
            true => Icon::TriangleDown,
            false => Icon::TriangleRight,
        };
        let title = div()
            .id("alternatives-deleted")
            .debug_selector(|| "alternatives-deleted".into())
            .relative()
            .flex()
            .items_center()
            .gap_2()
            .text_color(theme::text_dim())
            .cursor_pointer()
            .child(icon(triangle, 12.0, theme::text_dim()))
            .child("Deleted Alternatives")
            .on_click(cx.listener(|this, _, _, cx| {
                this.shows_deleted = !this.shows_deleted;
                cx.notify();
            }));
        let rows = deleted.into_iter().map(|(index, (it, _))| {
            let id = it.id;
            let restore = widgets::button(format!("alternative-restore-{index}"), "Restore")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit(cx, |session| session.restore_alternative(id));
                }));
            self.row(index, it, restore, cx)
        });
        let rows = self.shows_deleted.then(|| self.list("deleted-rows", rows));
        let title = widgets::findable(title, "alternatives-deleted", "Deleted Alternatives");
        Some(div().flex().flex_col().gap_2().child(title).children(rows))
    }
}

/// Before the list scrolls.
const MOST_ROWS: f32 = 8.0;

impl Render for AlternativeList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let there = self.rows.iter().enumerate();
        let there = there.filter(|(_, (it, _))| !it.is_gone);
        let rows: Vec<_> = there
            .map(|(index, (it, time))| {
                let time = div()
                    .flex_none()
                    .text_color(theme::text_dim())
                    .child(time.clone());
                self.row(index, it, time, cx)
            })
            .collect();
        let rename = match self.selected {
            ChangeId::MAIN => widgets::placeholder("alternative-rename", "Rename"),
            _ => widgets::button("alternative-rename", "Rename")
                .on_click(cx.listener(|this, _, window, cx| this.rename(window, cx))),
        };
        let delete = match self.can_delete() {
            false => widgets::placeholder("alternative-delete", "Delete"),
            true => widgets::button("alternative-delete", "Delete")
                .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
        };
        let buttons = div()
            .flex()
            .gap_2()
            .child(rename)
            .child(delete)
            .child(div().flex_1())
            .child(
                widgets::primary("alternatives-done", "Done")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
            );
        let dialog = dialog("edit-alternatives", "Edit Alternatives")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(self.list("alternative-rows", rows))
            .children(self.deleted(cx))
            .children((self.problem.clone()).map(|problem| small(problem, true)))
            .child(buttons);
        centered(dialog)
    }
}
