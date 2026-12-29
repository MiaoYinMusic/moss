//! File > Project Alternatives: going to another one, and a new one.

use gpui::{
    App, Canvas, Context, DismissEvent, Div, Entity, EventEmitter, Focusable, Global,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, SharedString, Subscription,
    Window, canvas, div, prelude::*,
};
use moss_project_model::{Alternative, ChangeId};
use moss_project_session::Session;
use moss_ui_kit::words;

use super::alternative_list::{AlternativeList, Kept};
use super::{ProjectWindow, Timeline, offer_recordings};
use crate::commands::{EditAlternatives, NewAlternative, OpenAlternative};
use crate::project_window::workspace::Workspace;
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::widgets::{dialog, over_window};
use crate::{widgets, widgets::theme};

/// Another choice than [`are_shown`] makes by itself.
pub(crate) struct Shown(pub bool);

impl Global for Shown {}

/// Whether people and agents meet alternatives. Moss 0.2.14 hides them, because it cannot share
/// them yet: whoever makes one would learn that too late. Tests and the stories have them.
pub(crate) fn are_shown(cx: &App) -> bool {
    let shown = cx.try_global::<Shown>();
    shown.map_or(cfg!(any(test, feature = "drive")), |it| it.0)
}

impl ProjectWindow {
    pub(crate) fn has_dialog(&self, cx: &Context<Self>) -> bool {
        self.bounce_dialog.is_some()
            || self.share_dialog.is_some()
            || self.timeline.read(cx).dialog.is_some()
            || self.entry.as_ref().is_some_and(|entry| entry.in_dialog)
    }

    pub(crate) fn alternative_actions(&self, root: Div, cx: &Context<Self>) -> Div {
        if !are_shown(cx) {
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
            let pictures = this.alternatives.clone();
            let dialog = cx.new(|cx| AlternativeList::new(document, pictures, window, cx));
            this.show_bounce(dialog.clone(), previous, window, cx);
            this.bounce_dialog = Some(cx.new(|_| Kept(dialog)).into());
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
                cx.subscribe(&dialog, |this, _, _: &Created, cx| this.song_changed(cx))
                    .detach();
                this.show_bounce(dialog, previous, window, cx);
            }))
        })
    }

    /// Also what is typed somewhere in the window. Return would put it into the other song.
    pub(super) fn close_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menus(window, cx);
        (self.mixing.inspector).update(cx, |inspector, cx| inspector.close_popups(cx));
        (self.mixing.mixer).update(cx, |mixer, cx| mixer.close_popups(cx));
        let mut around = window.context_stack().into_iter();
        if around.any(|it| it.contains("TextField")) {
            self.focus.focus(window, cx);
        }
    }

    pub(super) fn open_alternative(
        &mut self,
        id: ChangeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // One can have come after the click on a tab.
        if self.has_dialog(cx) {
            return;
        }
        self.close_fields(window, cx);
        if self.document.read(cx).session().editor().alternative() == id
            || !self.may_leave_song(window, cx)
        {
            return;
        }
        (self.document).update(cx, |w, cx| w.change(cx, |s| s.open_alternative(id)));
        // After a refusal, everything goes on here.
        if self.document.read(cx).session().editor().alternative() == id {
            self.song_changed(cx);
        }
    }

    /// Counts the buttons that are held. With Control, macOS makes the right one of the left
    /// one. This comes first in the window, so that nobody stops the events before.
    pub(super) fn watch_buttons(&self) -> Canvas<()> {
        let down = self.buttons_down.clone();
        let watch = move |_, (), window: &mut Window, _: &mut App| {
            let [pressed, released, moved, gone] = [(); 4].map(|()| down.clone());
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, _| {
                if phase.capture() {
                    pressed.set(pressed.get() + 1);
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
                if phase.capture() {
                    released.set(released.get().saturating_sub(1));
                }
            });
            // macOS keeps the release for itself when it has moved the window, and leaving the
            // window in the middle of a drag looks as if nothing was held. A file from outside
            // looks like a held button, but only GPUI hears when it is gone again.
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase.capture() {
                    moved.set(match event.pressed_button {
                        None => 0,
                        Some(_) if cx.has_active_drag() => moved.get(),
                        Some(_) => moved.get().max(1),
                    });
                }
            });
            window.on_mouse_event(move |event: &MouseExitEvent, _, _, _| {
                if event.pressed_button.is_none() {
                    gone.set(0);
                }
            });
        };
        canvas(|_, _, _| (), watch).absolute()
    }

    /// What waits for something, such as a device, would land in the other song.
    fn song_changed(&self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, _| w.notices.song_changed());
        self.timeline.update(cx, Timeline::song_changed);
        (self.effects.panels).update(cx, |panels, cx| panels.song_changed(cx));
    }

    /// Says so if somebody still drags something.
    pub(crate) fn is_free_of_drags(&self, cx: &mut Context<Self>) -> bool {
        // When the pointer leaves the window, macOS says that nothing is held.
        let is_dragging = cx.has_active_drag() || self.timeline.read(cx).gesture.is_some();
        let is_free = self.buttons_down.get() == 0 && !is_dragging;
        if !is_free {
            self.complain(n!("Let go of what you are dragging first.").0, cx);
        }
        is_free
    }

    /// Says what is in the way. A recording that was interrupted is one more question.
    fn may_leave_song(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        // It has begun in this song, and the release would end it in the other one. The menu bar
        // works with the keys as well.
        if !self.is_free_of_drags(cx) {
            return false;
        }
        let session = self.document.read(cx).session();
        let Err(problem) = session.check_leaving() else {
            return true;
        };
        self.complain(problem, cx);
        offer_recordings(&self.document, window, cx);
        false
    }
}

/// Main is the only name that nobody has given, so it has a word in every language.
pub(crate) fn shown_name(it: &Alternative) -> SharedString {
    match it.id {
        ChangeId::MAIN => t!("Main" as alternatives).into(),
        _ => it.name.clone().into(),
    }
}

pub(super) fn small(text: impl Into<SharedString>) -> Div {
    let color = theme::text_dim();
    div().text_xs().text_color(color).child(text.into())
}

/// Below the list of a song that others have, if it is only Main.
pub(super) fn why_only_main(session: &Session) -> Option<Div> {
    let hint = if session.alternatives().len() < session.editor().alternatives().len() {
        small(t!(
            "Others have this song, too, and this version of Moss shows only Main of it. To open \
             another alternative, choose Save As and work in the copy."
        ))
    } else {
        let why = (!session.can_have_alternatives()).then(|| session.check_leaving().err())??;
        small(words::say(&why.to_string()))
    };
    Some(hint.debug_selector(|| "alternatives-hint".into()))
}

/// Why nobody sees here what somebody else has made.
pub(super) fn shows_only_main() -> &'static str {
    t!("In a shared song, this version of Moss shows only Main.")
}

pub(super) fn problem(text: SharedString) -> Div {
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

struct Created;

impl EventEmitter<Created> for NewDialog {}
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
            Ok(_) => {
                cx.emit(Created);
                cx.emit(DismissEvent);
            }
            Err(problem) => {
                self.problem = Some(words::say(&problem.to_string()).into());
                cx.notify();
            }
        }
    }
}

impl Render for NewDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = self.document.read(cx).session().editor();
        // Also if another one than Main is open now.
        let can_share = !editor.has_own_alternatives();
        let hint = t!(
            "It begins with the song as it is now. What you change in it stays out of the other \
             alternatives."
        );
        let warning = t!(
            "A song with alternatives cannot be shared yet, even after you delete them. A later \
             version of Moss will share them."
        );
        let name = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().text_color(theme::text_dim()).child(t!("Name")))
            .child(div().flex_1().min_w_0().child(self.name.clone()));
        let buttons = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                widgets::button("alternative-cancel", t!("Cancel"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
            )
            .child(
                widgets::primary("alternative-create", t!("Create"))
                    .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
            );
        let dialog = dialog("new-alternative", t!("New Alternative"))
            .child(name)
            .child(match &self.problem {
                Some(text) => problem(text.clone()),
                None => small(hint),
            })
            // Afterwards it is too late to say so.
            .when(can_share, |d| {
                d.child(small(warning).debug_selector(|| "alternative-warning".into()))
            })
            .child(buttons);
        over_window(dialog)
    }
}
