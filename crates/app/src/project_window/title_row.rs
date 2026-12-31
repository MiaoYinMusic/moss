//! The row at the top of the window: the name of the song, and its alternatives as tabs. On a
//! Mac it is the title bar, the others have one of their own above it.

use std::rc::Rc;

use gpui::{
    ClickEvent, Context, Div, FontWeight, IntoElement, MouseButton, MouseDownEvent, SharedString,
    Stateful, Subscription, Window, div, prelude::*, px, relative,
};
use moss_project_model::{Alternative, ChangeId};

use super::alternative_card::Card;
use super::layout::{MENUS_HEIGHT, TITLE_ROW_HEIGHT};
use super::{ProjectWindow, shown_name};
use crate::commands::{NewAlternative, OpenAlternative};
use crate::menus::{OpenMenu, Popup};
use crate::widgets::icons::{Icon, icon};
use crate::{application, widgets, widgets::theme};

/// macOS has its three buttons at the left end. As much is free at the right, so that the
/// middle of the row is the middle of the window.
const SIDE: f32 = 150.0;
const TAB_HEIGHT: f32 = 22.0;
const GAP: f32 = 4.0;
/// Beside the name in a tab.
const PADDING: f32 = 12.0;
/// In the open tab, with the space before it.
const ARROW: f32 = 16.0;
const ADD: f32 = 24.0;
/// The line after the name of the song, with the space around it.
const LINE: f32 = 25.0;
/// Around the text of the button that opens the menu with the rest.
const MORE: f32 = 30.0;
/// Of a name in a tab. Where there is no room, the longest ones become shorter.
const LONGEST: f32 = 94.0;
const SHORTEST: f32 = 36.0;
/// A tab in which a name is typed.
const FIELD: f32 = 150.0;

#[derive(Default)]
pub struct TitleRow {
    /// The tab that was pressed, until its song is open, and what waits for a key meanwhile.
    opening: Option<(ChangeId, Subscription)>,
    renaming: Option<(ChangeId, widgets::Editor)>,
    /// Those without a tab, because the window is too narrow.
    pub rest: Vec<Alternative>,
    /// Of the tab under the pointer.
    pub card: Option<(ChangeId, Card)>,
}

/// How wide a tab is: its name, which can become shorter, and what is around it.
#[derive(Clone, Copy)]
struct Width {
    name: f32,
    around: f32,
    /// It always has a tab.
    is_kept: bool,
}

/// Which tabs have a place in `room`, and how long their names can be. If some have none, a
/// button as wide as `more` needs a place as well.
fn fit(tabs: &[Width], room: f32, more: f32) -> (Vec<usize>, f32) {
    let needed = |shown: &[usize], longest: f32| {
        let each = |it: &usize| tabs[*it].name.min(longest) + tabs[*it].around + GAP;
        shown.iter().map(each).sum::<f32>()
    };
    let mut shown: Vec<usize> = (0..tabs.len()).collect();
    let room = match needed(&shown, SHORTEST) > room {
        true => room - more - GAP,
        false => room,
    };
    while needed(&shown, SHORTEST) > room
        && let Some(last) = shown.iter().rposition(|it| !tabs[*it].is_kept)
    {
        shown.remove(last);
    }
    let mut longest = LONGEST;
    while longest > SHORTEST && needed(&shown, longest) > room {
        longest -= 1.0;
    }
    (shown, longest)
}

fn width_of(text: &str, weight: FontWeight, window: &Window) -> f32 {
    let mut style = window.text_style();
    style.font_weight = weight;
    let runs = [style.to_run(text.len())];
    let text = SharedString::from(text.to_owned());
    let line = (window.text_system()).shape_line(text, px(13.0), &runs, None);
    f32::from(line.width).ceil()
}

/// The press is not for the window, which would move with it.
fn keeps_the_press(element: Stateful<Div>) -> Stateful<Div> {
    element.on_mouse_down(MouseButton::Left, |_, window, cx| {
        window.prevent_default();
        cx.stop_propagation();
    })
}

fn weight(is_open: bool) -> FontWeight {
    match is_open {
        true => FontWeight::SEMIBOLD,
        false => FontWeight::NORMAL,
    }
}

impl ProjectWindow {
    pub(super) fn render_title_row(
        &mut self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let w = self.document.read(cx);
        let song = application::song_name(w, cx);
        let session = w.session();
        let opening = self.title_row.opening.as_ref().map(|(id, _)| *id);
        let open = opening.unwrap_or(session.editor().alternative());
        let mut all = session.alternatives();
        (self.title_row.renaming)
            .take_if(|(id, _)| !all.iter().any(|it| it.id == *id && !it.is_gone));
        all.retain(|it| !it.is_gone || it.id == open);
        let has_tabs = all.len() > 1;
        if !has_tabs {
            self.title_row.card = None;
        }
        let room = f32::from(window.viewport_size().width) - 2.0 * SIDE;
        let longest = if has_tabs { room / 3.0 } else { room };
        let name = widgets::text("song-name", song.clone())
            .font_weight(FontWeight::SEMIBOLD)
            .max_w(px(longest))
            .truncate();
        let row = div()
            .id("title-row")
            .debug_selector(|| "title-row".into())
            .flex_none()
            .h(px(TITLE_ROW_HEIGHT))
            .px(px(SIDE))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(GAP))
            .bg(theme::bar())
            .child(name)
            .when(has_tabs, |row| {
                let song = width_of(&song, FontWeight::SEMIBOLD, window).min(longest);
                let room = room - song - LINE - ADD - 3.0 * GAP;
                self.render_tabs(row, &all, open, room, window, cx)
            });
        // With more room, the button of this menu is gone.
        if self.title_row.rest.is_empty() && self.open_popup == Some(Popup::MoreAlternatives) {
            self.open_popup = None;
            self.popup_keys.reset();
        }
        self.moves_window(row)
    }

    /// The shade of a dialog covers the row. The window can be moved all the same, as with a
    /// title bar of macOS.
    pub(super) fn render_handle(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let handle = div()
            .id("title-row-handle")
            .occlude()
            .absolute()
            .top(px(MENUS_HEIGHT))
            .left_0()
            .right_0()
            .h(px(TITLE_ROW_HEIGHT));
        self.has_dialog(cx).then(|| self.moves_window(handle))
    }

    /// macOS can keep the release of this press for itself, and nothing in the song hangs on it.
    fn moves_window(&self, bar: Stateful<Div>) -> Stateful<Div> {
        let down = self.buttons_down.clone();
        widgets::moves_window(bar).on_mouse_down(MouseButton::Left, move |_, _, _| down.set(0))
    }

    fn render_tabs(
        &mut self,
        row: Stateful<Div>,
        all: &[Alternative],
        open: ChangeId,
        room: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let renamed = self.title_row.renaming.as_ref().map(|(id, _)| *id);
        let widths = all.iter().map(|it| match it.id == open {
            _ if renamed == Some(it.id) => Width {
                name: 0.0,
                around: FIELD,
                is_kept: true,
            },
            is_open => Width {
                name: width_of(&shown_name(it), weight(is_open), window),
                around: 2.0 * PADDING + if is_open { ARROW } else { 0.0 },
                is_kept: is_open,
            },
        });
        let widths: Vec<_> = widths.collect();
        let more = |count: usize| t!("{count} More", count);
        let more_width = width_of(&more(all.len()), FontWeight::NORMAL, window);
        let (shown, longest) = fit(&widths, room, more_width + MORE);
        self.title_row.card.take_if(|(id, _)| {
            renamed == Some(*id) || !shown.iter().any(|&place| all[place].id == *id)
        });
        let rest = all.iter().enumerate();
        let rest = rest.filter(|(place, _)| !shown.contains(place));
        self.title_row.rest = rest.map(|(_, it)| it.clone()).collect();

        let session = self.document.read(cx).session();
        // Whoever presses all the same hears the reason.
        let may_leave = session.check_leaving().is_ok();
        let tabs = shown.into_iter().map(|place| {
            let (it, width) = (&all[place], widths[place]);
            let width = width.name.min(longest) + width.around;
            let tab = self.render_tab(place, it, it.id == open, window, cx);
            tab.w(px(width))
                .when(it.id != open && (!may_leave || it.needs_update), |tab| {
                    tab.opacity(0.45)
                })
        });
        let line = div()
            .ml(px(16.0 - GAP))
            .mr(px(8.0))
            .w(px(1.0))
            .h(px(14.0))
            .bg(theme::text().opacity(0.14));
        let count = self.title_row.rest.len();
        let more = (count > 0).then(|| {
            let popup = Popup::MoreAlternatives;
            let button =
                widgets::menu_button(popup.id(), more(count), self.open_popup == Some(popup));
            self.popup_on(popup, keeps_the_press(button), window, cx)
        });
        let add = div()
            .id("add-alternative")
            .debug_selector(|| "add-alternative".into())
            .relative()
            .flex_none()
            .w(px(ADD))
            .h(px(TAB_HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .cursor_pointer()
            .hover(|style| style.bg(theme::capsule()))
            .when(!may_leave, |add| add.opacity(0.45))
            .tooltip(widgets::tip(t!("New Alternative…")))
            .child(icon(Icon::Plus, 16.0, theme::text().opacity(0.8)))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(NewAlternative), cx));
        let add = widgets::findable(add, "add-alternative", t!("New Alternative…"));
        row.child(line)
            .children(tabs)
            .children(more)
            .child(keeps_the_press(add))
    }

    fn render_tab(
        &self,
        place: usize,
        it: &Alternative,
        is_open: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = it.id;
        let tab = div()
            .id(("alternative-tab", place))
            .debug_selector(move || format!("alternative-tab-{place}"))
            .relative()
            .flex_none()
            .h(px(TAB_HEIGHT))
            .flex()
            .items_center()
            .rounded(px(5.0));
        let tab = widgets::findable(tab, format!("alternative-tab-{place}"), shown_name(it));
        if let Some((_, editor)) = (self.title_row.renaming.as_ref()).filter(|it| it.0 == id) {
            let field = div()
                .id("alternative-tab-name")
                .debug_selector(|| "alternative-tab-name".into())
                .flex_1()
                .min_w_0()
                .child(editor.field.clone());
            return tab
                .child(field)
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                });
        }
        let name = (div().flex_1().min_w_0().truncate())
            .font_weight(weight(is_open))
            .child(shown_name(it))
            .when(it.is_gone, |name| {
                name.relative().child(
                    div()
                        .debug_selector(|| "alternative-tab-strike".into())
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(relative(0.5))
                        .h(px(1.0))
                        .bg(theme::text()),
                )
            });
        let popup = Popup::OpenAlternative;
        let menu = (is_open && self.open_popup == Some(popup)).then(|| {
            let menu = self.render_popup(popup, window, cx);
            div().absolute().left_0().top_full().child(menu)
        });
        let press = cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            this.close_fields(window, cx);
            if widgets::wants_menu(event) {
                let (popup, at) = (Popup::Alternative(id), event.position);
                this.open_menu(&OpenMenu { popup, at }, window, cx);
            }
        });
        let press = Rc::new(press);
        let other = press.clone();
        tab.child(self.watch_tab(id, cx))
            .children(self.render_card(it, window, cx))
            .px(px(PADDING))
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                press(event, window, cx);
            })
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                other(event, window, cx);
            })
            .map(|tab| match is_open {
                true => tab
                    .bg(theme::accent_soft())
                    .pr(px(ARROW + PADDING))
                    // Or GPUI does not notice that the pointer leaves it, and the name stays
                    // bright when another one is open.
                    .hover(|style| style)
                    .child(name)
                    .child(self.render_arrow(cx))
                    .children(menu),
                false => tab
                    .text_color(theme::text().opacity(0.8))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::capsule()).text_color(theme::text()))
                    .child(name)
                    .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                        if widgets::is_primary_click(click.modifiers()) {
                            this.open_tab(id, window, cx);
                        }
                    })),
            })
    }

    /// In the open tab, for its menu.
    fn render_arrow(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let arrow = div()
            .id("alternative-menu")
            .debug_selector(|| "alternative-menu".into())
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(ARROW + PADDING))
            .pl(px(ARROW - 10.0))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(icon(Icon::Chevron, 10.0, theme::text().opacity(0.8)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_popup = Some(Popup::OpenAlternative);
                cx.notify();
            }));
        keeps_the_press(widgets::findable(
            arrow,
            "alternative-menu",
            t!("Alternative Menu"),
        ))
    }

    /// A switch can wait for the settings of a plug-in, so the tab is drawn as open before.
    pub(crate) fn open_tab(&mut self, id: ChangeId, window: &mut Window, cx: &mut Context<Self>) {
        // A key that comes sooner is for the song whose tab is drawn as open.
        let (this, here) = (cx.weak_entity(), window.window_handle());
        let key = cx.intercept_keystrokes(move |_, window, cx| {
            let _ = this.update(cx, |this, cx| {
                if window.window_handle() == here && this.title_row.opening.take().is_some() {
                    this.open_alternative(id, window, cx);
                }
            });
        });
        self.title_row.opening = Some((id, key));
        cx.notify();
        Self::after_the_next_frame(window, cx, |this, window, cx| {
            if let Some((id, _)) = this.title_row.opening.take() {
                window.dispatch_action(Box::new(OpenAlternative { id }), cx);
                cx.notify();
            }
        });
    }

    pub(crate) fn rename_tab(&mut self, id: ChangeId, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.document.read(cx).session().editor().alternatives();
        let Some(it) = all.into_iter().find(|it| it.id == id && !it.is_gone) else {
            return;
        };
        let original = it.name.clone();
        let accept = move |this: &mut Self, name: &str, cx: &mut Context<Self>| {
            // Somebody else can have given it another name meanwhile.
            if name == original.as_str() {
                return true;
            }
            this.document.update(cx, |w, cx| {
                w.session().editor().alternative_deleted_by(id).is_some()
                    || w.change(cx, |session| session.rename_alternative(id, name))
                        .is_some()
            })
        };
        let close = |this: &mut Self| this.title_row.renaming = None;
        let editor = widgets::Editor::open(it.name, window, cx, accept, close);
        (editor.field).update(cx, |field, _| field.set_tall(TAB_HEIGHT));
        self.title_row.renaming = Some((id, editor));
        cx.notify();
    }
}
