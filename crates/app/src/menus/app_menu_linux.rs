//! The menus of the menu bar, as a strip in the window draws them on Linux.
//!
//! They are read back from what was given to `set_menus`, so that they are the
//! menus that a Mac shows at the top of the screen.
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "the strip that draws the menus is not built yet")
)]

use gpui::{Action, OwnedMenu, OwnedMenuItem, SharedString};

use crate::commands::{COMMANDS, Command};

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
