//! Stars and groups of plug-ins, which the slot menu and Settings share.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter, FocusHandle, Global,
    KeyDownEvent, SharedString, Stateful, Window, div, prelude::*, px,
};
use moss_project_session::{PluginFavorites, PluginGroup, Profile, SessionError};

use crate::widgets::icons::{Icon, icon};
use crate::widgets::{self, Floating, theme, words};
use crate::widgets::{MenuLine, Menus};

struct Shared {
    profile: Rc<Profile>,
    current: Entity<Rc<PluginFavorites>>,
}
impl Global for Shared {}

/// Before the first library and the first window.
pub fn install(profile: Rc<Profile>, cx: &mut App) {
    let current = profile.plugin_favorites().current();
    let current = cx.new(|_| current);
    cx.set_global(Shared { profile, current });
}

/// Observe this entity for changes in all windows and by agents.
pub fn shared(cx: &App) -> Option<Entity<Rc<PluginFavorites>>> {
    Some(cx.try_global::<Shared>()?.current.clone())
}

pub fn current(cx: &App) -> Rc<PluginFavorites> {
    shared(cx).map_or_else(Rc::default, |shared| shared.read(cx).clone())
}

/// Why there are none, if the file could not be read.
pub fn problem(cx: &App) -> Option<String> {
    let shared = cx.try_global::<Shared>()?;
    shared.profile.plugin_favorites().problem()
}

/// The windows follow after the current update. The error is English, also for agents.
pub fn change(
    cx: &mut App,
    change: impl FnOnce(&mut PluginFavorites) -> Result<(), SessionError>,
) -> Result<(), String> {
    let shared = cx.try_global::<Shared>();
    let profile = shared.ok_or(n!("Reopen Moss to change the favorites.").0)?;
    let result = profile.profile.plugin_favorites().change(change);
    refresh(cx);
    result.map_err(|error| error.to_string())
}

pub fn toggle_star(key: &str, cx: &mut App) -> Result<(), String> {
    change(cx, |favorites| {
        favorites.set_starred(key, !favorites.is_starred(key));
        Ok(())
    })
}

/// Call it as often as you like. An agent changes them without a window.
pub fn refresh(cx: &mut App) {
    let Some(shared) = cx.try_global::<Shared>() else {
        return;
    };
    let now = shared.profile.plugin_favorites().current();
    if !Rc::ptr_eq(&now, shared.current.read(cx)) {
        shared.current.clone().update(cx, |current, cx| {
            *current = now;
            cx.notify();
        });
    }
}

fn star_label(is_on: bool) -> &'static str {
    if is_on {
        t!("Remove from Favorites")
    } else {
        t!("Add to Favorites")
    }
}

/// The star at the right end of a line, which is the GPUI group `line`. An empty one
/// shows only under the pointer, or if the line `is_marked`. The line does not get the
/// click on it.
pub fn star(
    name: &str,
    is_on: bool,
    is_marked: bool,
    size: f32,
    line: SharedString,
    ink: Option<gpui::Hsla>,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let tip = star_label(is_on);
    let (shape, color) = if is_on {
        (Icon::StarFilled, theme::cycle())
    } else {
        (Icon::Star, theme::text_dim())
    };
    let star = div()
        .id("star")
        .debug_selector(|| format!("star-{name}"))
        .relative()
        .flex_none()
        .size(px(size + 6.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(!is_on && !is_marked, |star| {
            star.opacity(0.).group_hover(line, |star| star.opacity(1.))
        })
        .tooltip(widgets::tip(tip))
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            // With this key it is the click of the right button.
            if !event.modifiers().control {
                toggle(event, window, cx);
            }
        })
        .child(icon(shape, size, ink.unwrap_or(color)));
    widgets::findable(star, "plugin-star", t!("Star {plugin}", plugin = name))
}

#[derive(Clone, PartialEq)]
pub(crate) enum Subject {
    /// The key of a plug-in, for its star and its groups.
    Plugin(String),
    /// One of the groups that the menu of a slot shows, and all that it shows.
    Group(String, Vec<String>),
    /// All groups, and the one that Settings shows.
    Groups(Option<String>),
}

/// What the right button opens. Whoever opens it gives the focus back when it is
/// dismissed.
pub(crate) struct FavoritesMenu {
    subject: Subject,
    focus: FocusHandle,
    naming: Option<Naming>,
    error: Option<String>,
    menu_keys: widgets::MenuKeys,
}

struct Naming {
    title: &'static str,
    editor: widgets::Editor,
}

/// Has the name of a group that was made or renamed.
pub(crate) struct Named(pub String);

impl EventEmitter<DismissEvent> for FavoritesMenu {}
impl EventEmitter<Named> for FavoritesMenu {}

impl FavoritesMenu {
    pub fn new(subject: Subject, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // What is behind the pointer does not take the focus.
        window.prevent_default();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        if let Some(shared) = shared(cx) {
            cx.observe(&shared, |_, _, cx| cx.notify()).detach();
        }
        Self {
            subject,
            focus,
            naming: None,
            error: None,
            menu_keys: widgets::MenuKeys::default(),
        }
    }

    /// Stays open if something went wrong, and says what.
    fn change(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut PluginFavorites) -> Result<(), SessionError>,
    ) {
        if self.apply(cx, edit) {
            cx.emit(DismissEvent);
        }
    }

    fn apply(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut PluginFavorites) -> Result<(), SessionError>,
    ) -> bool {
        self.error = change(cx, edit).err().map(|error| words::say(&error));
        cx.notify();
        self.error.is_none()
    }

    /// Asks for the name of a new group, or for another one of `group`.
    fn ask_name(&mut self, group: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        let title = match group {
            None => t!("New Group"),
            Some(_) => t!("Rename Group"),
        };
        let accept = {
            let group = group.clone();
            move |this: &mut Self, name: &str, cx: &mut Context<Self>| {
                this.accept_name(group.as_deref(), name, cx)
            }
        };
        let editor = widgets::Editor::open(group.unwrap_or_default(), window, cx, accept, |this| {
            this.naming = None;
            this.error = None;
        });
        self.naming = Some(Naming { title, editor });
    }

    fn accept_name(&mut self, group: Option<&str>, name: &str, cx: &mut Context<Self>) -> bool {
        let subject = self.subject.clone();
        let accepted = self.apply(cx, |favorites| match (group, subject) {
            (Some(group), _) => favorites.rename_group(group, name),
            (None, Subject::Plugin(key)) => {
                favorites.add_group(name)?;
                favorites.set_in_group(name, &key, true)
            }
            (None, _) => favorites.add_group(name),
        });
        if accepted {
            // In this order, as nobody listens to a menu that is gone.
            cx.emit(Named(name.to_owned()));
            cx.emit(DismissEvent);
        }
        accepted
    }

    fn plugin_lines(&self, key: &str, cx: &App) -> Vec<MenuLine<Self>> {
        let favorites = current(cx);
        let is_on = favorites.is_starred(key);
        let label = star_label(is_on);
        let plugin = key.to_owned();
        let star = MenuLine::new("favorite", label, false, move |this: &mut Self, _, cx| {
            this.change(cx, |favorites| {
                favorites.set_starred(&plugin, !is_on);
                Ok(())
            });
        });
        let groups = favorites.groups().iter().enumerate().map(|(index, group)| {
            let (name, plugin) = (group.name().to_owned(), key.to_owned());
            let is_in = group.contains(key);
            let id = format!("in-group-{index}");
            MenuLine::new(id, name.clone(), is_in, move |this: &mut Self, _, cx| {
                this.change(cx, |favorites| {
                    favorites.set_in_group(&name, &plugin, !is_in)
                });
            })
        });
        std::iter::once(star)
            .chain(groups)
            .chain([new_group()])
            .collect()
    }

    /// The same four lines without a group, but nothing can be done with them. It moves
    /// among the `shown` groups, and among all without them.
    fn group_lines(
        &self,
        group: Option<&str>,
        shown: Option<&[String]>,
        cx: &App,
    ) -> Vec<MenuLine<Self>> {
        let favorites = current(cx);
        // Somebody may have changed only upper and lower case since the menu opened.
        let now = |name: &str| favorites.group(name).ok().map(PluginGroup::name);
        let group = group.and_then(now);
        let shown: Option<Vec<_>> =
            shown.map(|shown| shown.iter().filter_map(|name| now(name)).collect());
        let groups = favorites.groups().iter().map(PluginGroup::name).enumerate();
        let groups: Vec<_> = groups
            .filter(|(_, name)| shown.as_ref().is_none_or(|shown| shown.contains(name)))
            .collect();
        let place = groups.iter().position(|(_, name)| Some(*name) == group);
        let name = group.unwrap_or_default().to_owned();
        let old = name.clone();
        let rename = MenuLine::new(
            "rename-plugin-group",
            t!("Rename…"),
            false,
            move |this: &mut Self, window, cx| this.ask_name(Some(old.clone()), window, cx),
        );
        let to = |id: &'static str, label: &'static str, position: Option<usize>| {
            let name = name.clone();
            let mut line = MenuLine::new(id, label, false, move |this: &mut Self, _, cx| {
                if let Some(position) = position {
                    this.change(cx, |favorites| favorites.move_group(&name, position));
                }
            });
            line.enabled = position.is_some();
            line
        };
        let at = |place: usize| groups.get(place).map(|(position, _)| *position);
        let up = place.and_then(|place| at(place.checked_sub(1)?));
        let down = place.and_then(|place| at(place + 1));
        let gone = name.clone();
        let delete = MenuLine::new(
            "delete-plugin-group",
            t!("Delete Group"),
            false,
            move |this: &mut Self, _, cx| {
                this.change(cx, |favorites| favorites.delete_group(&gone));
            },
        );
        let mut lines = vec![
            rename,
            to("plugin-group-up", t!("Move Up"), up),
            to("plugin-group-down", t!("Move Down"), down),
            delete,
        ];
        for line in &mut lines {
            line.enabled &= place.is_some();
        }
        lines
    }

    fn list(&self, cx: &Context<Self>) -> Div {
        let mut rows = self.menu_rows(cx);
        let line = || div().my_1().h(px(1.)).bg(theme::divider());
        let list = div().p_1().flex().flex_col();
        match &self.subject {
            Subject::Plugin(_) => {
                let new = rows.pop();
                let mut rows = rows.into_iter();
                let star = div().flex_none().children(rows.next());
                let star = star.when(rows.len() > 0, |star| star.child(line()));
                list.child(
                    div()
                        .id("plugin-groups")
                        .max_h(px(264.))
                        .overflow_y_scroll()
                        .track_scroll(&self.menu_keys.scroll)
                        .child(star)
                        .children(rows),
                )
                .child(line())
                .children(new)
            }
            Subject::Group(..) => list.children(rows),
            Subject::Groups(_) => {
                let group = rows.split_off(1);
                list.children(rows).child(line()).children(group)
            }
        }
    }
}

fn new_group() -> MenuLine<FavoritesMenu> {
    MenuLine::new(
        "new-plugin-group",
        t!("New Group…"),
        false,
        |this: &mut FavoritesMenu, window, cx| this.ask_name(None, window, cx),
    )
}

impl Menus for FavoritesMenu {
    fn menu_lines(&self, cx: &App) -> Vec<MenuLine<Self>> {
        if self.naming.is_some() {
            return Vec::new();
        }
        match &self.subject {
            Subject::Plugin(key) => self.plugin_lines(key, cx),
            Subject::Group(name, shown) => self.group_lines(Some(name), Some(shown), cx),
            Subject::Groups(shown) => {
                let mut lines = vec![new_group()];
                lines.extend(self.group_lines(shown.as_deref(), None, cx));
                lines
            }
        }
    }

    fn menu_keys(&self) -> &widgets::MenuKeys {
        &self.menu_keys
    }

    fn close_menu(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }
}

impl Render for FavoritesMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.naming {
            None => self.list(cx),
            Some(naming) => div()
                .p_2()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_color(theme::text_dim()).child(naming.title))
                .child(naming.editor.field.clone()),
        };
        div()
            .floating()
            .occlude()
            .w(px(220.))
            .overflow_hidden()
            .text_size(px(13.))
            .text_color(theme::text())
            .track_focus(&self.focus)
            .key_context("TextField")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.menu_key(event, window, cx);
                cx.stop_propagation();
            }))
            .child(body)
            .when_some(self.error.clone(), |menu, error| {
                menu.child(
                    widgets::text("favorites-problem", error)
                        .px_2()
                        .pb_2()
                        .text_xs()
                        .text_color(theme::cycle()),
                )
            })
    }
}
