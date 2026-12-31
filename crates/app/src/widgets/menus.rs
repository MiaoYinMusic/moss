//! The menus that open inside a view and belong to it.

use std::rc::Rc;

use gpui::{
    AnyView, App, Context, Div, KeyDownEvent, SharedString, Stateful, Window, div, prelude::*, px,
};
use moss_ui_kit::{MenuKey, MenuKeys, menu_row, theme};

use crate::project_window::ProjectWindow;
use crate::start_window::StartWindow;

pub fn tip(text: impl Into<String>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    hide_tip_while_menu_is_open(moss_ui_kit::tip(text))
}

pub fn hide_tip_while_menu_is_open(
    build: impl Fn(&mut Window, &mut App) -> AnyView,
) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| {
        let content = build(window, cx);
        cx.new(|_| Tooltip(content)).into()
    }
}

struct Tooltip(AnyView);

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI can already have queued the tip when a menu opens.
        if menu_is_open(window, cx) {
            gpui::Empty.into_any_element()
        } else {
            self.0.clone().into_any_element()
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) use crate::app_menu_linux::is_open as menu_strip_is_open;

#[cfg(not(target_os = "linux"))]
pub(crate) fn menu_strip_is_open(_: &Window, _: &App) -> bool {
    false
}

fn menu_is_open(window: &mut Window, cx: &App) -> bool {
    if menu_strip_is_open(window, cx) {
        return true;
    }
    if let Some(Some(start)) = window.root::<StartWindow>() {
        start.read(cx).shows_menu()
    } else if let Some(Some(project)) = window.root::<ProjectWindow>() {
        project.read(cx).shows_menu(cx)
    } else {
        false
    }
}

type Run<V> = Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>)>;

pub struct MenuLine<V> {
    id: SharedString,
    label: SharedString,
    checked: bool,
    pub enabled: bool,
    /// Below a line of its own.
    pub is_apart: bool,
    /// What stands at the right.
    pub end: Option<Div>,
    run: Run<V>,
}

impl<V> MenuLine<V> {
    /// `run` also closes the menu, unless the line leads further.
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        checked: bool,
        run: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            checked,
            enabled: true,
            is_apart: false,
            end: None,
            run: Rc::new(run),
        }
    }
}

/// A view with menus of its own, of which one can be open. That one takes all
/// keys, so that no command reaches the song behind it.
pub trait Menus: Sized + 'static {
    /// The lines of the open menu, and none if no menu can be seen.
    fn menu_lines(&self, cx: &App) -> Vec<MenuLine<Self>>;

    fn menu_keys(&self) -> &MenuKeys;

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>);

    fn has_menu(&self, cx: &App) -> bool {
        !self.menu_lines(cx).is_empty()
    }

    /// Returns false if no menu is open. Otherwise nobody else may get the key.
    fn menu_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let lines = self.menu_lines(cx);
        if lines.is_empty() {
            return false;
        }
        let enabled: Vec<_> = lines.iter().map(|line| line.enabled).collect();
        match self.menu_keys().press(event, &enabled, cx) {
            Some(MenuKey::Choose(line)) => self.choose_line(&lines[line].run, window, cx),
            Some(MenuKey::Close) => {
                self.menu_keys().reset();
                self.close_menu(window, cx);
            }
            None => {}
        }
        cx.notify();
        true
    }

    fn choose_line(&mut self, run: &Run<Self>, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_keys().reset();
        run(self, window, cx);
        cx.notify();
    }

    fn menu_rows(&self, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let lines = self.menu_lines(cx).into_iter().enumerate();
        lines
            .map(|(index, line)| {
                let above = div().absolute().left_0().right_0().top(px(-5.)).h(px(1.));
                let row = menu_row(line.id, line.label, line.checked)
                    .children(line.end.map(|end| end.ml_auto()))
                    .when(line.is_apart, |row| {
                        row.mt(px(9.)).child(above.bg(theme::divider()))
                    });
                if !line.enabled {
                    return row.opacity(0.45);
                }
                let run = line.run;
                let choose = cx.listener(move |view, _, window, cx| {
                    view.choose_line(&run, window, cx);
                });
                self.menu_keys().line(index, row.on_click(choose))
            })
            .collect()
    }
}
