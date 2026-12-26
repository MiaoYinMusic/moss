//! File > Project Alternatives: going to another one, a new one, and the list of all.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    App, Canvas, Context, DismissEvent, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent,
    MouseUpEvent, ScrollHandle, SharedString, Stateful, Subscription, Window, canvas, div,
    prelude::*, px,
};
use moss_project_model::{Alternative, ChangeId, Editor};
use moss_project_session::{Session, SessionError};

use super::history_panel::file_time;
use super::{ProjectWindow, Timeline, offer_recordings};
use crate::commands::{EditAlternatives, NewAlternative, OpenAlternative};
use crate::project_window::workspace::Workspace;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::widgets::{dialog, over_window};
use crate::{widgets, widgets::theme};

impl ProjectWindow {
    pub(super) fn has_dialog(&self, cx: &Context<Self>) -> bool {
        self.bounce_dialog.is_some()
            || self.share_dialog.is_some()
            || self.timeline.read(cx).dialog.is_some()
    }

    pub(super) fn alternative_actions(&self, root: Div, cx: &Context<Self>) -> Div {
        if self.has_dialog(cx) || self.entry.is_some() {
            return root;
        }
        let can_have_some = self.document.read(cx).session().can_have_alternatives();
        root.on_action(cx.listener(|this, action: &OpenAlternative, window, cx| {
            this.open_alternative(action.id, window, cx);
        }))
        .on_action(cx.listener(|this, _: &EditAlternatives, window, cx| {
            this.close_fields(window, cx);
            let previous = window.focused(cx).unwrap_or_else(|| this.focus.clone());
            let document = this.document.clone();
            let dialog = cx.new(|cx| AlternativeList::new(document, window, cx));
            this.show_bounce(dialog, previous, window, cx);
        }))
        // In a shared song the menu shows it in grey.
        .when(can_have_some, |root| {
            root.on_action(cx.listener(|this, _: &NewAlternative, window, cx| {
                this.close_fields(window, cx);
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

    /// Also what is typed somewhere in the window. Return would put it into the other song.
    pub(super) fn close_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menus(window, cx);
        let mut around = window.context_stack().into_iter();
        if around.any(|it| it.contains("TextField")) {
            self.focus.focus(window, cx);
        }
    }

    fn open_alternative(&mut self, id: ChangeId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_fields(window, cx);
        if self.document.read(cx).session().editor().alternative() == id
            || !self.may_leave_song(window, cx)
        {
            return;
        }
        (self.document).update(cx, |w, cx| w.change(cx, |s| s.open_alternative(id)));
        self.timeline.update(cx, Timeline::song_changed);
    }

    /// Notes whether something is held. It comes first in the window, so that nobody stops the
    /// events before.
    pub(super) fn watch_button(&self) -> Canvas<()> {
        const LEFT: MouseButton = MouseButton::Left;
        let is_down = self.is_button_down.clone();
        let watch = move |_, (), window: &mut Window, _: &mut App| {
            let [pressed, released, moved, gone] = [(); 4].map(|()| is_down.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, _| {
                if phase.capture() && event.button == LEFT {
                    pressed.set(true);
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, _| {
                if phase.capture() && event.button == LEFT {
                    released.set(false);
                }
            });
            // macOS keeps the release for itself when it has moved the window.
            window.on_mouse_event(move |event: &MouseMoveEvent, _, _, _| {
                moved.set(moved.get() && event.pressed_button == Some(LEFT));
            });
            window.on_mouse_event(move |event: &MouseExitEvent, _, _, _| {
                gone.set(gone.get() && event.pressed_button == Some(LEFT));
            });
        };
        canvas(|_, _, _| (), watch).absolute()
    }

    /// Says what is in the way. A recording that was interrupted is one more question.
    fn may_leave_song(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        // It has begun in this song, and the release would end it in the other one. A step of
        // an agent can come at any time.
        if self.is_button_down.get() || cx.has_active_drag() {
            self.complain("Let go of what you are dragging first.", cx);
            return false;
        }
        let session = self.document.read(cx).session();
        let Err(problem) = session.check_leaving() else {
            return true;
        };
        self.complain(problem.to_string(), cx);
        offer_recordings(&self.document, window, cx);
        false
    }
}

pub(super) fn small(text: impl Into<SharedString>) -> Div {
    let color = theme::text_dim();
    div().text_xs().text_color(color).child(text.into())
}

fn problem(text: SharedString) -> Div {
    small(text)
        .debug_selector(|| "alternative-problem".into())
        .text_color(theme::alarm())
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
        let warning = "A song with alternatives cannot be shared yet, even after you delete them. \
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
                Some(text) => problem(text.clone()),
                None => small(hint),
            })
            // Afterwards it is too late to say so.
            .when(all.len() == 1, |d| {
                d.child(small(warning).debug_selector(|| "alternative-warning".into()))
            })
            .child(buttons);
        over_window(dialog)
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
    scroll: ScrollHandle,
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
        let this = Self {
            focus,
            rows: rows(editor),
            open,
            selected: open,
            shows_deleted: false,
            renaming: None,
            problem: None,
            scroll: ScrollHandle::new(),
            document,
        };
        this.show_selected();
        this
    }

    fn shown(&self) -> impl Iterator<Item = &(Alternative, SharedString)> {
        self.rows.iter().filter(|(it, _)| !it.is_gone)
    }

    fn select(&mut self, id: ChangeId, cx: &mut Context<Self>) {
        self.selected = id;
        self.problem = None;
        cx.notify();
    }

    /// Its place in the list.
    fn place(&self) -> usize {
        let mut shown = self.shown();
        shown
            .position(|(it, _)| it.id == self.selected)
            .unwrap_or(0)
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.shown().map(|(it, _)| it.id).collect();
        let there = self.place().saturating_add_signed(by).min(ids.len() - 1);
        self.select(ids[there], cx);
        self.show_selected();
    }

    fn show_selected(&self) {
        self.scroll.scroll_to_item(self.place());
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
        let Some((it, _)) = row.filter(|_| id != ChangeId::MAIN && self.renaming.is_none()) else {
            return;
        };
        let accept = move |this: &mut Self, name: &str, cx: &mut Context<Self>| {
            this.edit(cx, |session| session.rename_alternative(id, name))
        };
        let close = |this: &mut Self| {
            this.renaming = None;
            this.problem = None;
        };
        let field = widgets::Editor::open(it.name.clone(), window, cx, accept, close);
        self.renaming = Some(field);
        cx.notify();
    }

    fn can_delete(&self) -> bool {
        self.selected != self.open && self.selected != ChangeId::MAIN
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.selected;
        if self.can_delete() && self.edit(cx, |session| session.delete_alternative(id)) {
            // It is under Deleted Alternatives now, with the name that it had.
            self.renaming = None;
            self.focus.focus(window, cx);
            self.selected = self.open;
            self.show_selected();
        }
    }

    /// Keeps a name that is still typed, as Return does.
    fn done(&mut self, cx: &mut Context<Self>) {
        if let Some(renaming) = &self.renaming {
            let (id, name) = (self.selected, renaming.field.read(cx).text().to_owned());
            if !self.edit(cx, |session| session.rename_alternative(id, &name)) {
                return;
            }
        }
        cx.emit(DismissEvent);
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.is_some() || event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" => self.step(-1, cx),
            "down" => self.step(1, cx),
            "enter" | "escape" => cx.emit(DismissEvent),
            "backspace" | "delete" => self.delete(window, cx),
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
        let note = match it {
            _ if is_open => "Open",
            it if it.needs_update => "Needs a newer Moss",
            _ => "",
        };
        let name = match &self.renaming {
            Some(renaming) if is_selected => div()
                .debug_selector(|| "alternative-name".into())
                .text_color(theme::text())
                // Or the row would take the keys away from it.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(renaming.field.clone()),
            _ => div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::text())
                        .when(is_open, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(it.name.clone()),
                )
                .child(div().flex_none().child(note)),
        };
        let row = div()
            .debug_selector(move || format!("alternative-{index}"))
            .relative()
            .h(px(ROW))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .text_color(theme::text_dim())
            // The dim text cannot be read on the green.
            .when(is_selected, |d| {
                d.bg(theme::accent_soft())
                    .text_color(theme::text().opacity(0.75))
            })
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
            .child(name.flex_1().min_w_0())
            .child(right);
        widgets::findable(row, format!("alternative-{index}"), it.name.clone())
    }

    /// Rows with lines between them.
    fn list(&self, id: &'static str, most: f32, rows: Vec<Div>) -> Stateful<Div> {
        let last = rows.len() - 1;
        let rows = rows.into_iter().enumerate().map(|(place, row)| {
            let line = div()
                .absolute()
                .bottom_0()
                .left(px(30.0))
                .right_2()
                .h(px(1.0))
                .bg(theme::divider());
            row.when(place == 0, |d| d.rounded_t_md())
                .when(place == last, |d| d.rounded_b_md())
                .when(place != last, |d| d.child(line))
        });
        div()
            .id(id)
            .debug_selector(|| id.into())
            .max_h(px(most * ROW))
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
        let sign = match self.shows_deleted {
            true => Icon::Chevron,
            false => Icon::ChevronRight,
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
            .child(icon(sign, 14.0, theme::text_dim()))
            .child("Deleted Alternatives")
            .on_click(cx.listener(|this, _, _, cx| {
                this.shows_deleted = !this.shows_deleted;
                cx.notify();
            }));
        let rows = deleted.into_iter().map(|(index, (it, _))| {
            let id = it.id;
            let restore = widgets::button(format!("alternative-restore-{index}"), "Restore")
                .text_color(theme::text())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit(cx, |session| session.restore_alternative(id));
                }));
            self.row(index, it, restore, cx)
        });
        let rows = (self.shows_deleted).then(|| self.list("deleted-rows", 4.0, rows.collect()));
        let title = widgets::findable(title, "alternatives-deleted", "Deleted Alternatives");
        Some(div().flex().flex_col().gap_2().child(title).children(rows))
    }
}

const ROW: f32 = 32.0;

impl Render for AlternativeList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let there = self.rows.iter().enumerate();
        let there = there.filter(|(_, (it, _))| !it.is_gone);
        let rows: Vec<_> = there
            .map(|(index, (it, time))| {
                let time = div().flex_none().child(time.clone());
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
                .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
        };
        let buttons = div()
            .flex()
            .gap_2()
            .child(rename)
            .child(delete)
            .child(div().flex_1())
            .child(
                widgets::primary("alternatives-done", "Done")
                    .on_click(cx.listener(|this, _, _, cx| this.done(cx))),
            );
        let dialog = dialog("edit-alternatives", "Edit Alternatives")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(
                self.list("alternative-rows", 8.0, rows)
                    .track_scroll(&self.scroll),
            )
            .children(self.deleted(cx))
            .children((self.problem.clone()).map(problem))
            // From edge to edge.
            .child(div().mx(px(-16.0)).h(px(1.0)).bg(theme::divider()))
            .child(buttons);
        over_window(dialog)
    }
}
