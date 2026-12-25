//! What is asked about tracks and regions. A rename keeps its original IDs
//! even if the selection changes before Return.

use crate::mixer::channel_strip::StripEvent;
use crate::project_window::new_track::{Created, NewTrack, Parts, upper_light};
use crate::settings::MoveAutomation;
use crate::timeline::global_tracks::Selected;
use crate::timeline::region_automation::Placement;
use crate::timeline::{HEADER_WIDTH, RULER_HEIGHT, Timeline};
use crate::widgets::Floating;
use crate::widgets::icons::{Icon, icon};
use crate::{widgets, widgets::theme};
use gpui::{
    BoxShadow, Context, Div, Entity, FontWeight, KeyDownEvent, MouseButton, Pixels, Size, Stateful,
    Window, container_query, div, prelude::*, px, rgb, rgba,
};
use moss_project_model::{StackKind, TrackId};

/// Of the cards, with their margins.
const NEW_TRACK_WIDTH: f32 = 684.0;
/// With cards of 185, for the name of an instrument track and its key.
const NEW_TRACK_LEAST_WIDTH: f32 = 616.0;
/// Enough to scroll through them.
const LEAST_ROOM: f32 = 100.0;

pub enum Dialog {
    New(Entity<NewTrack>),
    Stack,
    Delete(Vec<TrackId>),
    Automation(Placement, bool),
    Rename(&'static str, widgets::Editor),
}

fn title(text: &'static str) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text)
}

fn new_track_title() -> Div {
    let title = div()
        .text_size(px(17.0))
        .font_weight(FontWeight(650.0))
        .child("New Track");
    (div().h(px(52.0)).px(px(20.0)).pt(px(1.0)))
        .flex()
        .items_center()
        .child(title)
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

    // ---- new tracks --------------------------------------------------------

    pub fn new_tracks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // What somebody has chosen for an empty song goes on here.
        let used = self.first.take_if(|form| form.read(cx).is_in_use(cx));
        let used = used.or_else(|| self.waiting.take());
        let form = used.unwrap_or_else(|| self.new_form(cx));
        form.update(cx, |form, cx| form.take_focus(&self.focus, window, cx));
        self.dialog = Some(Dialog::New(form));
        cx.notify();
    }

    fn new_form(&self, cx: &mut Context<Self>) -> Entity<NewTrack> {
        let (document, catalog) = (self.document.clone(), self.catalog.clone());
        let form = cx.new(|cx| NewTrack::new(document, catalog, cx));
        cx.observe(&form, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&form, |this, _, Created(tracks), cx| {
            this.dialog = None;
            this.first = None;
            this.waiting = None;
            // Or Backspace would take that away, and not the new tracks.
            this.globals.selected = Selected::Nothing;
            if let Some(&first) = tracks.first() {
                (this.document).update(cx, |w, cx| {
                    let mut stacks: Vec<_> = w.project().ancestors(first).collect();
                    stacks.retain(|&stack| w.session().closed(stack, false));
                    for stack in stacks {
                        w.toggle_stack(stack, false, false, cx);
                    }
                    w.select_tracks(first, tracks, false, cx);
                });
                this.reveal(first, cx);
            }
            // As after choosing it in the mixer.
            if let [track] = tracks[..]
                && let Some(slot) = this.document.read(cx).project().instrument(track)
            {
                cx.emit(StripEvent::OpenPlugin {
                    slot: slot.id.raw(),
                });
            }
            cx.notify();
        })
        .detach();
        form
    }

    /// The cards that are on the screen.
    pub fn new_track_form(&self) -> Option<&Entity<NewTrack>> {
        match &self.dialog {
            Some(Dialog::New(form)) => Some(form),
            Some(_) => None,
            None => self.first.as_ref(),
        }
    }

    /// An empty song shows the cards in its lanes, unless they are in the dialog.
    pub fn offer_first_track(&mut self, cx: &mut Context<Self>) {
        let session = self.document.read(cx).session();
        if session.visible_tracks(false).is_empty() {
            if self.first.is_none() && !matches!(self.dialog, Some(Dialog::New(_))) {
                let waiting = self.waiting.take();
                self.first = Some(waiting.unwrap_or_else(|| self.new_form(cx)));
            }
            return;
        }
        let Some(form) = self.first.take() else {
            return;
        };
        let editor = session.editor();
        let is_own_track = (editor.changes_since(0).next_back())
            .is_some_and(|change| editor.is_from_here(change) && change.author.agent.is_none());
        // Somebody else was faster. The window knows whether anybody is choosing something.
        if !is_own_track && self.dialog.is_none() {
            self.waiting = Some(form);
        } else {
            // It may still have to say which tracks it has made.
            cx.defer(move |_| drop(form));
        }
    }

    pub fn render_first_track(&self, cx: &mut Context<Self>) -> Option<Div> {
        // Where a file lands is more important as long as somebody holds one.
        let is_free = self.dialog.is_none() && self.files.is_none();
        let form = self.first.clone().filter(|_| is_free)?;
        let timeline = cx.entity();
        let globals = px(self.globals.height());
        let below_the_ruler = center().top(px(RULER_HEIGHT));
        Some(
            below_the_ruler.child(container_query(move |mut room, window, cx| {
                // In a low window the global tracks can leave nothing. The cards cover them.
                let covers = globals > px(0.0) && room.height - globals < px(LEAST_ROOM);
                if !covers {
                    room.height -= globals;
                }
                let cards = timeline.update(cx, |_, cx| Self::first_track(&form, room, window, cx));
                let place = div().absolute().inset_0().child(cards);
                match covers {
                    true => place.occlude().bg(theme::window()),
                    false => place.top(globals),
                }
            })),
        )
    }

    fn first_track(
        form: &Entity<NewTrack>,
        room: Size<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Parts {
            cards,
            disclosure,
            details,
            message,
            create,
        } = form.update(cx, |form, cx| form.parts(room.height, window, cx));
        let guarded = |part: Div| {
            // Without `occlude`, or no file could be dropped here.
            part.on_any_mouse_down(cx.listener(|this, _, window, cx| {
                this.focus.focus(window, cx);
                cx.stop_propagation();
            }))
        };
        let content = guarded(div())
            .w(px(NEW_TRACK_WIDTH))
            .max_w_full()
            .flex_none()
            .flex()
            .flex_col()
            .child(new_track_title().justify_center())
            .child(cards)
            .child(
                div()
                    .h(px(37.0))
                    .pr(px(18.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(disclosure)
                    .child(message.unwrap_or(div().flex_1()))
                    .child(create),
            );
        let keys = form.clone();
        let details = details.map(|details| {
            guarded(details)
                .w(px(NEW_TRACK_WIDTH))
                .max_w_full()
                .my(px(10.0))
                .p(px(14.0))
                .rounded(px(8.0))
                .border_t_1()
                .border_color(rgba(0xffffff19))
                .bg(theme::panel())
                .capture_key_down(cx.listener(move |this, event, window, cx| {
                    if keys.read(cx).ends_typing(event, window, cx) {
                        cx.stop_propagation();
                        let is_used = keys.update(cx, |form, cx| form.key(event, true, window, cx));
                        if !is_used {
                            this.focus.focus(window, cx);
                        }
                    }
                }))
        });
        // The cards stay in the middle when the details unfold, as long as there is room.
        let half = || {
            div()
                .flex_grow(1.0)
                .flex_basis(px(0.0))
                .w_full()
                .flex()
                .justify_center()
                .items_start()
        };
        let headers = px(HEADER_WIDTH);
        let has_wide_lanes = room.width - headers >= px(NEW_TRACK_LEAST_WIDTH);
        div()
            .id("first-track")
            .debug_selector(|| "first-track".into())
            .size_full()
            .overflow_y_scroll()
            .when(has_wide_lanes, |place| place.pl(headers))
            .child(
                div()
                    .min_h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(half())
                    .child(content)
                    .child(half().children(details)),
            )
    }

    fn render_new_track(
        &self,
        form: &Entity<NewTrack>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Parts {
            cards,
            disclosure,
            details,
            message,
            create,
        } = form.update(cx, |form, cx| {
            form.parts(window.viewport_size().height, window, cx)
        });
        // It was in the lanes a moment ago.
        if !form.read(cx).has_taken_focus() {
            let (form, tracks) = (form.clone(), self.focus.clone());
            window.defer(cx, move |window, cx| {
                form.update(cx, |form, cx| form.take_focus(&tracks, window, cx));
            });
        }
        let cancel = widgets::button("cancel-track", "Cancel")
            .h(px(29.0))
            .w(px(84.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(rgba(0xffffff0e))
            .bg(rgb(0x393d3f))
            .font_weight(FontWeight::MEDIUM)
            .on_click(cx.listener(|this, _, window, cx| this.close_new_track(window, cx)));
        let details = details.map(|details| {
            details
                .px(px(18.0))
                .pt(px(16.0))
                .pb(px(18.0))
                .border_t_1()
                .border_color(rgba(0xffffff19))
        });
        let typed = form.clone();
        let focus = form.read(cx).focus.clone();
        // Where it stays when it gets higher.
        let top = (window.viewport_size().height / 2.0 - px(231.0)).max(px(6.0));
        div()
            .debug_selector(|| "new-track".into())
            .self_start()
            .mt(top)
            .w(px(NEW_TRACK_WIDTH))
            .flex()
            .flex_col()
            .occlude()
            .rounded(px(16.0))
            .border_1()
            .border_color(rgba(0xffffff2e))
            .bg(theme::raised())
            .shadow(vec![
                BoxShadow::new(px(0.0), px(0.0), rgba(0x00000099).into()).spread_radius(px(1.0)),
                BoxShadow::new(px(0.0), px(18.0), rgba(0x00000099).into()).blur_radius(px(48.0)),
                BoxShadow::new(px(0.0), px(5.0), rgba(0x00000044).into()).blur_radius(px(12.0)),
                upper_light(),
            ])
            .track_focus(&focus)
            .key_context("TextField")
            .capture_key_down(cx.listener(move |this, event, window, cx| {
                if typed.read(cx).ends_typing(event, window, cx) {
                    this.new_track_key(event, window, cx);
                }
            }))
            .on_key_down(cx.listener(Self::new_track_key))
            .child(
                div()
                    .flex()
                    .flex_col()
                    // A press beside a text field takes the keys from it.
                    .on_any_mouse_down(move |_, window, cx| focus.focus(window, cx))
                    .child(new_track_title())
                    .child(cards)
                    .child(div().flex().child(disclosure))
                    .children(details)
                    .child(
                        div()
                            .h(px(56.0))
                            .px(px(18.0))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(9.0))
                            .rounded_b(px(15.0))
                            .border_t_1()
                            .border_color(rgba(0xffffff19))
                            .bg(theme::panel())
                            .children(message)
                            .child(cancel)
                            .child(create),
                    ),
            )
    }

    /// Every key ends in the dialog.
    fn new_track_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(Dialog::New(form)) = &self.dialog else {
            return;
        };
        let is_used = (form.clone()).update(cx, |form, cx| form.key(event, true, window, cx));
        if !is_used && event.keystroke.key == "escape" && !event.is_held {
            self.close_new_track(window, cx);
        }
    }

    /// As if it had never been there.
    pub fn close_new_track(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dialog::New(form)) = self.dialog.take() {
            form.update(cx, |form, cx| {
                form.call_off();
                form.give_back_focus(window, cx);
            });
            let tracks = self.document.read(cx).session().visible_tracks(false);
            if self.first.is_none() && tracks.is_empty() {
                self.first = Some(form);
            }
        }
        cx.notify();
    }

    /// Goes over the whole window, as the tracks may not have enough room for it.
    pub fn render_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let cancel = widgets::button("cancel-track", "Cancel")
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)));
        let content = match self.dialog.as_ref()? {
            Dialog::New(form) => self.render_new_track(form, window, cx),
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
                        if let Some(Dialog::New(_)) = this.dialog {
                            return this.close_new_track(window, cx);
                        }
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
