//! The menus of the menu bar, as a strip in the window draws them on Linux.
//!
//! They are read back from what was given to `set_menus`, so that they are the
//! menus that a Mac shows at the top of the screen.

use gpui::{
    Action, AnyElement, App, Context, Div, Entity, FocusHandle, KeyDownEvent, MouseButton,
    OwnedMenu, OwnedMenuItem, SharedString, Stateful, Subscription, WeakEntity, Window, anchored,
    deferred, div, point, prelude::*, px,
};

use crate::commands::{COMMANDS, Command};
use crate::widgets::{self, Floating, theme};

/// The strip as the first row of the root of a window.
pub fn with_strip(root: Div, window: &mut Window, cx: &mut App) -> Div {
    let strip = strip(window, cx);
    escape_closes(root, strip.clone()).child(strip)
}

/// The strip above what fills a window.
pub fn above(content: impl IntoElement) -> Above {
    Above(content.into_any_element())
}

#[derive(IntoElement)]
pub struct Above(AnyElement);

impl RenderOnce for Above {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let strip = strip(window, cx);
        escape_closes(div(), strip.clone())
            .size_full()
            .flex()
            .flex_col()
            .child(strip)
            .child(div().flex_1().min_h_0().child(self.0))
    }
}

fn strip(window: &mut Window, cx: &mut App) -> Entity<AppMenu> {
    window.use_keyed_state("app-menu-strip", cx, AppMenu::new)
}

/// Escape closes the open menu before anything in the window sees it. The menu
/// never has the keys, so this listens on what holds all that may have them.
fn escape_closes(root: Div, strip: Entity<AppMenu>) -> Div {
    root.capture_key_down(move |event: &KeyDownEvent, window, cx| {
        if event.keystroke.key == "escape" && strip.read(cx).open.is_some() {
            strip.update(cx, |strip, cx| strip.close(window, cx));
            cx.stop_propagation();
        }
    })
}

/// The menus of the menu bar, in a row at the top of a window.
pub struct AppMenu {
    menus: Vec<StripMenu>,
    open: Option<usize>,
    /// What had the keys when the menu opened. Its items run there, so that Copy
    /// in a text field copies the text.
    back: Option<FocusHandle>,
    _activation: Subscription,
}

impl AppMenu {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.close(window, cx);
            }
        });
        Self {
            menus: read_menus(cx),
            open: None,
            back: None,
            _activation: activation,
        }
    }

    fn open(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.menus = read_menus(cx);
        if self.menus.get(index).is_none_or(|menu| menu.disabled) {
            return;
        }
        self.back = window.focused(cx);
        self.open = Some(index);
        cx.notify();
    }

    /// Closes the open menu and gives the keys back. Returns where they went.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<FocusHandle> {
        self.open.take()?;
        let back = self.back.take().filter(|back| back.is_rendered(window));
        if let Some(back) = &back {
            back.focus(window, cx);
        }
        cx.notify();
        back
    }

    /// The action of a row of the open menu, which closes.
    fn take(
        &mut self,
        section: usize,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Box<dyn Action>, Option<FocusHandle>)> {
        let menu = self.menus.get(self.open?)?;
        let action = menu.sections.get(section)?.get(row)?.action.boxed_clone();
        Some((action, self.close(window, cx)))
    }

    /// Runs a row. The strip is not borrowed meanwhile, as what runs may draw.
    fn choose(
        this: &WeakEntity<Self>,
        section: usize,
        row: usize,
        window: &mut Window,
        cx: &mut App,
    ) {
        let chosen = this.update(cx, |this, cx| this.take(section, row, window, cx));
        match chosen {
            Ok(Some((action, Some(back)))) => back.dispatch_action(&*action, window, cx),
            Ok(Some((action, None))) => window.dispatch_action(action, cx),
            _ => {}
        }
    }

    fn is_enabled(&self, item: &StripItem, window: &Window, cx: &App) -> bool {
        !item.disabled
            && match self.back.as_ref().filter(|back| back.is_rendered(window)) {
                Some(back) => window.is_action_available_in(&*item.action, back, cx),
                None => window.is_action_available(&*item.action, cx),
            }
    }

    fn button(&self, index: usize, menu: &StripMenu, cx: &Context<Self>) -> Stateful<Div> {
        let name = menu.name.clone();
        let button = widgets::menu_button("app-menu", name.clone(), self.open == Some(index))
            .debug_selector(|| format!("app-menu {name}"))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default());
        let button = match menu.disabled {
            true => button.opacity(0.45),
            false => button.on_click(cx.listener(move |this, _, window, cx| {
                this.open(index, window, cx);
            })),
        };
        div().id(("app-menu", index)).relative().child(button)
    }

    /// The open menu, below its button, and what closes it when pressed.
    fn dropdown(&self, menu: &StripMenu, window: &Window, cx: &Context<Self>) -> Div {
        let sections = menu.sections.iter().enumerate().map(|(section, items)| {
            let rows = items.iter().enumerate().map(|(row, item)| {
                let this = cx.weak_entity();
                let enabled = self.is_enabled(item, window, cx);
                strip_row(row, item, enabled, move |window, cx| {
                    Self::choose(&this, section, row, window, cx);
                })
            });
            div()
                .id(("app-menu-section", section))
                .flex()
                .flex_col()
                .when(section > 0, |section| {
                    section
                        .mt_1()
                        .pt_1()
                        .border_t_1()
                        .border_color(theme::divider())
                })
                .children(rows)
        });
        let list = div()
            .id("app-menu-list")
            .debug_selector(|| "app-menu-list".to_owned())
            .min_h_0()
            .overflow_y_scroll()
            .py_1()
            .flex()
            .flex_col()
            .text_size(px(13.0))
            .children(sections);
        let list = div()
            .occlude()
            .max_h(window.viewport_size().height - px(32.0))
            .flex()
            .flex_col()
            .floating()
            .child(list);
        // Covers the window, so that a press next to the menu only closes it.
        let backdrop = anchored().position(point(px(0.0), px(0.0))).child(
            div()
                .occlude()
                .size(px(10_000.0))
                .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                    window.prevent_default();
                    this.close(window, cx);
                })),
        );
        div()
            .absolute()
            .top(px(STRIP_HEIGHT))
            .left_0()
            .child(deferred(backdrop).priority(1))
            .child(deferred(anchored().snap_to_window().child(list)).priority(2))
    }
}

/// The row of the strip is this high.
const STRIP_HEIGHT: f32 = 24.0;

impl Render for AppMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.menus.is_empty() {
            self.menus = read_menus(cx);
        }
        let buttons = self.menus.iter().enumerate().map(|(index, menu)| {
            let button = self.button(index, menu, cx);
            match self.open == Some(index) {
                true => button.child(self.dropdown(menu, window, cx)),
                false => button,
            }
        });
        let buttons: Vec<_> = buttons.collect();
        div()
            .id("app-menu-strip")
            .flex_none()
            .h(px(STRIP_HEIGHT))
            .px_1()
            .flex()
            .items_center()
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .children(buttons)
    }
}

/// A row of a menu, which looks like those of the menus in the window.
fn strip_row(
    index: usize,
    item: &StripItem,
    enabled: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = item.label.clone();
    let row = div()
        .id(("app-menu-item", index))
        .debug_selector(|| label.to_string())
        .relative()
        .h(px(24.0))
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .whitespace_nowrap()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .when(!enabled, |row| row.opacity(0.45))
        .when(enabled, |row| {
            row.cursor_pointer()
                .hover(|style| style.bg(theme::accent_soft()))
                .on_click(move |_, window, cx| run(window, cx))
        });
    widgets::findable(row, "menu-item", label.clone())
        .child(widgets::check(item.checked))
        .child(div().flex_1().child(label))
        .child(
            div()
                .pl_4()
                .text_color(theme::text_dim())
                .child(item.hint.clone()),
        )
}

fn read_menus(cx: &App) -> Vec<StripMenu> {
    cx.get_menus().map(strip_menus).unwrap_or_default()
}

/// One menu of the strip, such as File.
pub struct StripMenu {
    pub name: SharedString,
    pub disabled: bool,
    /// Groups of items, with a divider between each two.
    pub sections: Vec<Vec<StripItem>>,
}

pub struct StripItem {
    /// The name in the menu, after the names of the submenus it is in, such as
    /// "Takes > Show/Hide Takes".
    pub label: SharedString,
    pub action: Box<dyn Action>,
    pub disabled: bool,
    pub checked: bool,
    /// The key of the command, such as Ctrl+Shift+Z. Empty if it has none.
    pub hint: String,
}

/// The menus of the strip. Each submenu becomes sections of its own.
pub fn strip_menus(menus: Vec<OwnedMenu>) -> Vec<StripMenu> {
    menus
        .into_iter()
        .map(|menu| {
            let mut sections = Sections::default();
            sections.add(menu.items, "", false);
            StripMenu {
                name: menu.name,
                disabled: menu.disabled,
                sections: sections.finish(),
            }
        })
        .collect()
}

#[derive(Default)]
struct Sections {
    done: Vec<Vec<StripItem>>,
    current: Vec<StripItem>,
}

impl Sections {
    fn add(&mut self, items: Vec<OwnedMenuItem>, prefix: &str, is_disabled: bool) {
        for item in items {
            match item {
                OwnedMenuItem::Separator | OwnedMenuItem::SystemMenu(_) => self.divide(),
                OwnedMenuItem::Submenu(submenu) => {
                    self.divide();
                    let prefix = format!("{prefix}{} > ", submenu.name);
                    self.add(submenu.items, &prefix, is_disabled || submenu.disabled);
                    self.divide();
                }
                OwnedMenuItem::Action {
                    name,
                    action,
                    checked,
                    disabled,
                    ..
                } => {
                    let hint = hint(action.as_ref());
                    self.current.push(StripItem {
                        label: format!("{prefix}{name}").into(),
                        action,
                        disabled: is_disabled || disabled,
                        checked,
                        hint,
                    });
                }
            }
        }
    }

    fn divide(&mut self) {
        if !self.current.is_empty() {
            self.done.push(std::mem::take(&mut self.current));
        }
    }

    fn finish(mut self) -> Vec<Vec<StripItem>> {
        self.divide();
        self.done
    }
}

fn hint(action: &dyn Action) -> String {
    COMMANDS
        .iter()
        .find(|command| (command.action)().partial_eq(action))
        .map(Command::key_hint)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui::{Menu, MenuItem, TestAppContext};

    use super::*;
    use crate::commands::*;
    use crate::updates::Version;

    fn recents() -> Vec<PathBuf> {
        [
            "/music/a/Song.moss",
            "/music/b/Song.moss",
            "/music/Other.moss",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect()
    }

    /// The menus that the menu bar was given, and the strip made from them.
    fn menus(cx: &mut TestAppContext) -> (Vec<OwnedMenu>, Vec<StripMenu>) {
        cx.update(|cx| {
            let update = Version::parse("9.8.7");
            cx.set_menus(app_menus(&recents(), update));
            let given = cx.get_menus().expect("the menus are set");
            (given.clone(), strip_menus(given))
        })
    }

    fn items(strip: &[StripMenu]) -> impl Iterator<Item = &StripItem> {
        strip.iter().flat_map(|menu| &menu.sections).flatten()
    }

    fn find<'a>(strip: &'a [StripMenu], label: &str) -> &'a StripItem {
        items(strip)
            .find(|item| item.label == label)
            .unwrap_or_else(|| panic!("missing {label}"))
    }

    /// The names and actions of all items, those in submenus too.
    fn actions(items: &[OwnedMenuItem], out: &mut Vec<(String, Box<dyn Action>)>) {
        for item in items {
            match item {
                OwnedMenuItem::Submenu(menu) => actions(&menu.items, out),
                OwnedMenuItem::Action { name, action, .. } => {
                    out.push((name.clone(), action.boxed_clone()));
                }
                OwnedMenuItem::Separator | OwnedMenuItem::SystemMenu(_) => {}
            }
        }
    }

    #[gpui::test]
    fn every_item_of_the_menu_bar_is_in_the_strip_once(cx: &mut TestAppContext) {
        let (given, strip) = menus(cx);

        let mut wanted = Vec::new();
        for menu in &given {
            actions(&menu.items, &mut wanted);
        }

        assert_eq!(items(&strip).count(), wanted.len());
        for (name, action) in &wanted {
            let found = items(&strip)
                .filter(|item| {
                    (item.label == name.as_str() || item.label.ends_with(&format!(" > {name}")))
                        && item.action.partial_eq(action.as_ref())
                })
                .count();
            assert_eq!(found, 1, "{name}");
        }
        let opened: Vec<PathBuf> = items(&strip)
            .filter_map(|item| item.action.as_any().downcast_ref::<OpenRecent>())
            .map(|open| open.path.clone())
            .collect();
        assert_eq!(opened, recents());
    }

    #[gpui::test]
    fn submenus_are_sections_named_after_them(cx: &mut TestAppContext) {
        let (_, strip) = menus(cx);

        for (menu, label) in [
            ("File", "Open Recent > Song".to_owned()),
            ("File", "Open Recent > Other".to_owned()),
            (
                "File",
                format!("Import > {}", Command::of::<ImportMidi>().label),
            ),
            (
                "File",
                format!("Export > {}", Command::of::<ExportTrack>().label),
            ),
            (
                "File",
                format!("Export > {}", Command::of::<ExportMidi>().label),
            ),
            (
                "File",
                format!("Bounce > {}", Command::of::<BounceTrack>().label),
            ),
            (
                "Functions",
                format!("Takes > {}", Command::of::<ToggleTakes>().label),
            ),
            (
                "Mix",
                format!(
                    "Delete Automation > {}",
                    Command::of::<DeleteAllAutomation>().label
                ),
            ),
        ] {
            let menu = strip.iter().find(|strip| strip.name == menu).unwrap();
            let section = menu
                .sections
                .iter()
                .find(|section| section.iter().any(|item| item.label == label))
                .unwrap_or_else(|| panic!("missing {label}"));
            let (submenu, _) = label.split_once(" > ").unwrap();
            for item in section {
                assert!(
                    item.label.starts_with(&format!("{submenu} > ")),
                    "{}",
                    item.label
                );
            }
        }
        let import_audio = find(&strip, "Import > Audio File\u{2026}");
        assert!(import_audio.action.partial_eq(&ImportAudio));
    }

    #[gpui::test]
    fn hints_are_the_linux_keys_of_the_commands(cx: &mut TestAppContext) {
        let (_, strip) = menus(cx);

        assert_eq!(find(&strip, "Redo").hint, "Ctrl+Shift+Z");
        assert_eq!(find(&strip, "Open Recent > Song").hint, "");
        assert_eq!(find(&strip, "Update to Moss 9.8.7\u{2026}").hint, "");
    }

    mod in_windows {
        use std::rc::Rc;

        use gpui::{
            ClipboardItem, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext,
            VisualTestContext, size,
        };
        use moss_project_model::{Automated, Project, TrackId, demo};
        use moss_project_session::Session;

        use super::*;
        use crate::presenters::devices::SessionDevices;
        use crate::presenters::library::Library;
        use crate::presenters::support;
        use crate::project_window::ProjectWindow;
        use crate::project_window::workspace::Workspace;
        use crate::settings_window::{self, SettingsWindow};
        use crate::start_window::{StartData, StartWindow};
        use crate::timeline::Tool;

        struct Rig<'a> {
            document: Entity<Workspace>,
            shell: Entity<ProjectWindow>,
            cx: &'a mut VisualTestContext,
            _parts: support::Rig,
        }

        /// A project with regions, in a window in front, with the menus of the
        /// menu bar.
        fn project(cx: &mut TestAppContext) -> Rig<'_> {
            let parts = support::Rig::without_project("strip");
            let session = Session::with_editor(demo::editor(40, 7), parts.setup()).unwrap();
            let document = cx.new(|_| Workspace::demo(session));
            let library = cx.update(|cx| {
                bind_keys(cx);
                listen(cx);
                cx.set_menus(app_menus(&[], None));
                let devices = SessionDevices::new(parts.profile.clone(), parts.keyboards.clone());
                devices.attach(&document);
                settings_window::install(parts.folder().into(), Rc::new(devices), cx);
                Library::new(Rc::default(), cx)
            });
            let (shell, cx) = cx.add_window_view(|window, cx| {
                ProjectWindow::new(document.clone(), &library, None, None, window, cx)
            });
            cx.simulate_resize(size(px(1440.0), px(860.0)));
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            Rig {
                document,
                shell,
                cx,
                _parts: parts,
            }
        }

        fn click(cx: &mut VisualTestContext, selector: &'static str) {
            let at = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"))
                .center();
            cx.simulate_click(at, Modifiers::default());
            cx.run_until_parked();
        }

        fn is_open(cx: &mut VisualTestContext) -> bool {
            cx.debug_bounds("app-menu-list").is_some()
        }

        /// Opens a menu of the strip and clicks one of its items.
        fn choose(cx: &mut VisualTestContext, menu: &'static str, item: &'static str) {
            click(cx, menu);
            assert!(is_open(cx), "{menu}");
            click(cx, item);
            assert!(!is_open(cx), "{item}");
        }

        impl Rig<'_> {
            fn project(&self) -> Project {
                self.cx.read(|cx| self.document.read(cx).project().clone())
            }

            fn regions(&self) -> Vec<moss_project_model::ClipId> {
                self.cx
                    .read(|cx| self.document.read(cx).selection().regions.clone())
            }

            fn has_copied_regions(&self) -> bool {
                self.cx
                    .read(|cx| !self.shell.read(cx).timeline.read(cx).clipboard.is_empty())
            }

            fn select_a_region(&mut self) {
                let project = self.project();
                let clip = project.clips().next().unwrap();
                let (track, id) = (clip.track, clip.id);
                self.document
                    .update(self.cx, |w, cx| w.select(Some(track), vec![id], cx));
                // The window tells its parts about the selection.
                let shell = self.shell.clone();
                self.cx
                    .update(|window, cx| shell.update(cx, |shell, cx| shell.tick(window, cx)));
                self.cx.run_until_parked();
                assert_eq!(self.regions(), [id]);
            }

            /// The name of the selected track in the inspector, being edited with
            /// all of it selected.
            fn rename_track(&mut self) -> FocusHandle {
                let at = self.cx.debug_bounds("track-name").unwrap().center();
                for count in [1, 2] {
                    self.cx.simulate_event(gpui::MouseDownEvent {
                        position: at,
                        button: MouseButton::Left,
                        modifiers: Modifiers::default(),
                        click_count: count,
                        first_mouse: false,
                    });
                    self.cx.simulate_event(gpui::MouseUpEvent {
                        position: at,
                        button: MouseButton::Left,
                        modifiers: Modifiers::default(),
                        click_count: count,
                    });
                }
                self.cx.run_until_parked();
                let field = self.cx.update(|window, cx| window.focused(cx)).unwrap();
                let project = self.shell.read_with(self.cx, |s, _| s.focus.clone());
                assert_ne!(field, project);
                field
            }
        }

        #[gpui::test]
        fn a_nested_command_without_a_key_runs_from_the_strip(cx: &mut TestAppContext) {
            let r = project(cx);
            let track = r.project().tracks_in_order()[0].id;
            let curves = [Automated::Volume(track), Automated::Pan(TrackId::OUTPUT)];
            r.document.update(r.cx, |w, cx| {
                for of in curves {
                    w.edit(cx, |e| e.add_points(of, &[(0, 0.25)])).unwrap();
                }
            });
            r.cx.run_until_parked();
            let label = Command::of::<DeleteAllAutomation>().label;
            assert_eq!(label, "Delete All Track Automation");
            assert_eq!(Command::of::<DeleteAllAutomation>().key_hint(), "");

            choose(
                r.cx,
                "app-menu Mix",
                "Delete Automation > Delete All Track Automation",
            );

            let project = r.project();
            for of in curves {
                assert!(project.points(of).is_empty(), "{of:?}");
            }
        }

        #[gpui::test]
        fn copy_in_a_text_field_copies_its_text_and_not_the_region(cx: &mut TestAppContext) {
            let mut r = project(cx);
            r.select_a_region();
            let selected = r.regions();
            let name = r.project().tracks_in_order()[0].name.clone();
            let field = r.rename_track();
            r.cx.write_to_clipboard(ClipboardItem::new_string("before".into()));

            choose(r.cx, "app-menu Edit", "Copy");

            let copied = r.cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some(name.as_str()));
            assert!(!r.has_copied_regions());
            assert_eq!(r.regions(), selected);
            let still = r.cx.update(|window, _| field.is_focused(window));
            assert!(still, "the field keeps the keys");
        }

        #[gpui::test]
        fn copy_with_the_tracks_focused_copies_the_region(cx: &mut TestAppContext) {
            let mut r = project(cx);
            r.select_a_region();
            r.shell
                .update_in(r.cx, |shell, window, cx| shell.focus_tracks(window, cx));
            r.cx.run_until_parked();
            assert!(!r.has_copied_regions());

            choose(r.cx, "app-menu Edit", "Copy");

            assert!(r.has_copied_regions());
        }

        #[gpui::test]
        fn closing_a_menu_runs_nothing(cx: &mut TestAppContext) {
            let mut r = project(cx);
            r.select_a_region();
            let before = r.project();
            let selected = r.regions();
            let focus = r.cx.update(|window, cx| window.focused(cx));
            // Escape in the tracks would also put the Pointer back.
            r.shell.update(r.cx, |shell, cx| {
                shell.timeline.update(cx, |t, _| t.tool = Tool::Pencil);
            });
            r.cx.write_to_clipboard(ClipboardItem::new_string("kept".into()));
            let away: Point<Pixels> = point(px(900.0), px(500.0));
            type Close = fn(&mut VisualTestContext, Point<Pixels>);
            let ways: [(&str, Close); 4] = [
                ("Escape", |cx, _| cx.simulate_keystrokes("escape")),
                ("a click next to it", |cx, at| {
                    cx.simulate_click(at, Modifiers::default());
                }),
                ("the right button next to it", |cx, at| {
                    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
                    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
                }),
                ("another window", |cx, _| cx.deactivate_window()),
            ];
            for menu in ["app-menu Edit", "app-menu Track", "app-menu Navigate"] {
                for (way, close) in ways {
                    r.cx.update(|window, _| window.activate_window());
                    click(r.cx, menu);
                    assert!(is_open(r.cx), "{menu}");
                    close(r.cx, away);
                    r.cx.run_until_parked();
                    assert!(!is_open(r.cx), "{menu}, then {way}");
                    assert_eq!(r.project(), before, "{menu}, then {way}");
                    assert_eq!(r.regions(), selected, "{menu}, then {way}");
                    assert!(!r.has_copied_regions(), "{menu}, then {way}");
                    let text = r.cx.read_from_clipboard().and_then(|item| item.text());
                    assert_eq!(text.as_deref(), Some("kept"), "{menu}, then {way}");
                    let tool = r.cx.read(|cx| r.shell.read(cx).timeline.read(cx).tool);
                    assert_eq!(tool, Tool::Pencil, "{menu}, then {way}");
                    let now = r.cx.update(|window, cx| window.focused(cx));
                    assert_eq!(now, focus, "{menu}, then {way}");
                    let transport =
                        r.cx.read(|cx| r.document.read(cx).session().transport().clone());
                    assert!(
                        !transport.playing && !transport.recording,
                        "{menu}, then {way}"
                    );
                }
            }
        }

        fn settings(cx: &mut VisualTestContext) -> Option<gpui::WindowHandle<SettingsWindow>> {
            cx.run_until_parked();
            cx.update(|_, cx| {
                (cx.windows().iter()).find_map(|window| window.downcast::<SettingsWindow>())
            })
        }

        fn start(cx: &mut TestAppContext) -> (support::Rig, &mut VisualTestContext) {
            let parts = support::Rig::without_project("strip-start");
            cx.update(|cx| {
                bind_keys(cx);
                listen(cx);
                cx.set_menus(app_menus(&[], None));
                let devices = SessionDevices::new(parts.profile.clone(), parts.keyboards.clone());
                settings_window::install(parts.folder().into(), Rc::new(devices), cx);
            });
            let data = StartData::without_recents(parts.folder().into());
            let (_, cx) =
                cx.add_window_view(|window, cx| StartWindow::new(data, false, window, cx));
            cx.simulate_resize(size(px(640.0), px(500.0)));
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            (parts, cx)
        }

        #[gpui::test]
        fn an_item_runs_where_the_keys_were_when_its_menu_opened(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            // The name of the new project, all selected, has the keys.
            let field = cx.update(|window, cx| window.focused(cx)).unwrap();
            cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
            click(cx, "app-menu Edit");
            // Something else takes the keys while the menu is open, as the keys
            // that move through the menu will.
            let elsewhere = cx.update(|window, cx| {
                let elsewhere = cx.focus_handle();
                elsewhere.focus(window, cx);
                elsewhere
            });
            assert!(cx.update(|window, _| elsewhere.is_focused(window)));
            assert!(is_open(cx));

            click(cx, "Copy");

            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some("Untitled"));
            assert!(cx.update(|window, _| field.is_focused(window)));
        }

        #[gpui::test]
        fn the_start_window_has_the_strip_and_it_opens_the_settings(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            for menu in ["Moss", "File", "Edit", "Window"] {
                let selector = match menu {
                    "Moss" => "app-menu Moss",
                    "File" => "app-menu File",
                    "Edit" => "app-menu Edit",
                    _ => "app-menu Window",
                };
                assert!(cx.debug_bounds(selector).is_some(), "{menu}");
            }
            let strip = cx.debug_bounds("app-menu Moss").unwrap();
            let tab = cx.debug_bounds("new-project").unwrap();
            assert!(strip.bottom() <= tab.top(), "{strip:?} {tab:?}");
            assert!(settings(cx).is_none());

            choose(cx, "app-menu Moss", "Settings\u{2026}");

            assert!(settings(cx).is_some());
        }
    }

    #[test]
    fn items_keep_checked_and_disabled_and_dividers_group_them() {
        let menus = vec![
            Menu::new("Menu")
                .items([
                    MenuItem::separator(),
                    MenuItem::action("On", Undo).checked(true),
                    MenuItem::action("Off", Redo).disabled(true),
                    MenuItem::separator(),
                    MenuItem::separator(),
                    MenuItem::action("Plain", Cut),
                    MenuItem::submenu(
                        Menu::new("Sub")
                            .items([
                                MenuItem::action("Inner", Copy),
                                MenuItem::submenu(
                                    Menu::new("Deeper").items([MenuItem::action("Deepest", Paste)]),
                                ),
                            ])
                            .disabled(true),
                    ),
                ])
                .owned(),
            Menu::new("Gone").disabled(true).owned(),
        ];

        let strip = strip_menus(menus);

        let sections: Vec<Vec<(&str, bool, bool)>> = strip[0]
            .sections
            .iter()
            .map(|section| {
                section
                    .iter()
                    .map(|item| (item.label.as_ref(), item.checked, item.disabled))
                    .collect()
            })
            .collect();
        assert_eq!(
            sections,
            [
                vec![("On", true, false), ("Off", false, true)],
                vec![("Plain", false, false)],
                vec![("Sub > Inner", false, true)],
                vec![("Sub > Deeper > Deepest", false, true)],
            ]
        );
        assert!(!strip[0].disabled);
        assert_eq!(strip[1].name, "Gone");
        assert!(strip[1].disabled);
        assert!(strip[1].sections.is_empty());
    }
}
