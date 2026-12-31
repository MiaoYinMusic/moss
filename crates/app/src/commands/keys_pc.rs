//! The keys on Windows and Linux, derived from the Mac keys in [`COMMANDS`](super::COMMANDS).

use std::borrow::Cow;
use std::rc::Rc;

use gpui::{
    Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, Modifiers, OperatingSystem,
};

use super::{DeleteSelection, DeleteTrack, Redo, RenameTrack, sent};

/// Mac key, and the key to use where the rule would clash with another shortcut.
const EXCEPTIONS: &[(&str, &str)] = &[
    // Ctrl+Shift+B is Regions in Place.
    ("ctrl-cmd-b", "alt-shift-b"),
    // Feishu and DingTalk keep Ctrl+Shift+A.
    ("shift-cmd-a", "ctrl-shift-j"),
    // Alt+Shift+' is Create Marker for Region Selection.
    ("ctrl-alt-'", "ctrl-'"),
    // Alt+Space opens the window menu.
    ("alt-space", "alt-shift-space"),
    // AMD Software keeps Ctrl+Shift+L.
    ("ctrl-l", "ctrl-l"),
    // Feishu and DingTalk keep Ctrl+Shift+A. This command makes a copy.
    ("ctrl-a", "ctrl-shift-c"),
    // Alt+F opens File.
    ("alt-f", "shift-f"),
    // Ctrl+Shift+F is Flex On/Off.
    ("ctrl-cmd-f", "alt-shift-f"),
    // Ctrl+Shift+U is Flatten Track Stack.
    ("ctrl-cmd-u", "alt-shift-u"),
    // Ctrl+Shift+U and Alt+Shift+U already have commands.
    ("ctrl-shift-cmd-u", "shift-u"),
    // NVIDIA App keeps Alt+Shift+R. F2 is the usual Rename key.
    ("alt-shift-r", "f2"),
    // WeCom keeps Alt+Shift+A.
    ("alt-cmd-a", "shift-a"),
    // Ctrl+Shift+I is Import Audio File. Pro Tools uses Shift+I for monitoring.
    ("ctrl-i", "shift-i"),
    // Ctrl+Shift+Backspace deletes only visible automation.
    ("ctrl-shift-cmd-backspace", "alt-shift-backspace"),
];

/// The keys that work besides those of the table. They come before it, so that F2 is for the
/// regions while some are selected. Del is for the same places as Backspace.
pub(super) fn bind_second_keys(
    cx: &mut App,
    tracks: &Rc<KeyBindingContextPredicate>,
    outside_the_list: &Rc<KeyBindingContextPredicate>,
    in_window: &Rc<KeyBindingContextPredicate>,
) {
    let keys: [(&str, Box<dyn Action>, _); 4] = [
        ("ctrl-y", Box::new(Redo), in_window),
        ("f2", Box::new(RenameTrack), tracks),
        ("delete", Box::new(DeleteSelection), tracks),
        ("ctrl-delete", Box::new(DeleteTrack), outside_the_list),
    ];
    let bindings = keys.map(|(key, action, context)| {
        KeyBinding::load(key, action, Some(context.clone()), false, None, cx).expect("a valid key")
    });
    cx.bind_keys(bindings);
}

/// The key in place of the Mac key, before folding Shift into a sign.
pub(crate) fn on_keyboard(mut key: Keystroke) -> Keystroke {
    if let Some((_, pc)) = EXCEPTIONS.iter().find(|(mac, _)| {
        mac.rsplit('-').next() == Some(key.key.as_str())
            && mac_keystroke(mac).modifiers == key.modifiers
    }) {
        return Keystroke {
            key_char: key.key_char,
            ..pc_keystroke(pc)
        };
    }
    // The Synth uses Ctrl+Tab for its pages and the context-menu key for the preset menu.
    let m = key.modifiers;
    if m.control && !m.alt && !m.platform && !m.function {
        match key.key.as_str() {
            "tab" => return key,
            "enter" if !m.shift => return pc_keystroke("shift-f10"),
            _ => {}
        }
    }
    key.modifiers = in_place_of(m);
    key
}

/// The key to bind for the Mac key `mac`, as GPUI sends it.
pub(crate) fn bound(mac: &str) -> Cow<'_, str> {
    if mac.is_empty() {
        return Cow::Borrowed(mac);
    }
    Cow::Owned(sent(on_keyboard(mac_keystroke(mac))).unparse(OperatingSystem::Linux))
}

fn mac_keystroke(key: &str) -> Keystroke {
    Keystroke::parse_with_os(key, OperatingSystem::Mac).expect("the keys in the list are valid")
}

/// The modifiers as a Mac would have them, for views that read Command keys themselves.
///
/// Ctrl without Alt reads as Command. Leave Control set for AltGr and Super so views pass them on.
pub(crate) fn as_mac(m: Modifiers) -> Modifiers {
    let is_command = m.control && !m.alt && !m.platform;
    Modifiers {
        control: !is_command && (m.control || m.platform),
        platform: is_command,
        ..m
    }
}

fn pc_keystroke(key: &str) -> Keystroke {
    Keystroke::parse_with_os(key, OperatingSystem::Linux).expect("the keys in the list are valid")
}

/// The Mac key `mac` as menus and tips write the one in its place, such as Ctrl+Shift+Z.
pub fn written(mac: &str) -> String {
    let Keystroke { modifiers, key, .. } = on_keyboard(mac_keystroke(mac));
    let key = match key.as_str() {
        "space" => t!("Space" as key).to_owned(),
        "enter" => "Enter".to_owned(),
        "backspace" if !modifiers.modified() => "Del".to_owned(),
        "backspace" => "Backspace".to_owned(),
        "delete" => "Del".to_owned(),
        "left" => t!("Left" as key).to_owned(),
        "right" => t!("Right" as key).to_owned(),
        "up" => t!("Up" as key).to_owned(),
        "down" => t!("Down" as key).to_owned(),
        "-" => "−".to_owned(),
        other => other.to_uppercase(),
    };
    let mut names = names(modifiers);
    names.push(&key);
    names.join("+")
}

/// The modifiers in place of those of the Mac in a mouse gesture. It types nothing, so Ctrl and Alt
/// can be held together.
pub(crate) fn on_mouse(mac: Modifiers) -> Modifiers {
    Modifiers {
        control: mac.platform || mac.control,
        platform: false,
        ..mac
    }
}

/// Those modifiers as menus and tips write them.
pub fn held(mac: Modifiers) -> String {
    names(on_mouse(mac)).join("+")
}

fn names(pc: Modifiers) -> Vec<&'static str> {
    [(pc.control, "Ctrl"), (pc.alt, "Alt"), (pc.shift, "Shift")]
        .into_iter()
        .filter_map(|(is_down, name)| is_down.then_some(name))
        .collect()
}

/// Move Ctrl+Alt combinations to Alt+Shift so AltGr can type.
fn in_place_of(mac: Modifiers) -> Modifiers {
    let control = mac.platform || mac.control;
    Modifiers {
        control: control && !mac.alt,
        shift: mac.shift || mac.control || (control && mac.alt),
        platform: false,
        ..mac
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, KeyContext, TestAppContext};

    use super::super::{
        ArmTrack, BounceRegions, BounceTrack, COMMANDS, Command, Copy, CreateMarkerForRegions,
        CreateMarkerWithoutRounding, CycleMarker, DeleteTrackAutomation, DeleteVisibleAutomation,
        DiscardRecording, ExportMidi, GoToEndOfLastRegion, Independent, LoopRegions, MonitorTrack,
        NewAudio, PackTakes, PlayFromSelection, PlayProjectAudio, Record, RenameMarker,
        RenameRegions, SaveAs, SearchPresets, SearchProjectAudio, SetPunchIn, SetPunchOut,
        Settings, Share, ToggleArrangementTrack, ToggleAutopunch, ToggleTakes, Undo, UnpackTakes,
        UnpackTakesToTracks, ZoomIn, ZoomOut, ZoomVerticalIn, bind_keys, plain_command,
        pressed_keystroke,
    };
    use super::*;

    fn key_of(binding: &KeyBinding) -> &Keystroke {
        let [keystroke] = binding.keystrokes() else {
            panic!("one keystroke per binding");
        };
        keystroke.inner()
    }

    fn bindings(cx: &mut TestAppContext) -> Vec<KeyBinding> {
        cx.update(|cx| {
            bind_keys(cx);
            cx.key_bindings().borrow().bindings().cloned().collect()
        })
    }

    /// With those that the row of menus and the mixer bind themselves.
    fn all_bindings(cx: &mut TestAppContext) -> Vec<KeyBinding> {
        cx.update(|cx| {
            crate::mixer::install_groups(cx);
            crate::app_menu::pretend_x11(cx);
        });
        bindings(cx)
    }

    /// The list is the same on every system, so what is added for a Mac is not missing here. A key
    /// can be held by another program, and then the menus are the only way.
    #[gpui::test]
    fn every_command_is_in_the_menus_and_its_key_works(cx: &mut TestAppContext) {
        let bindings = bindings(cx);
        let menus = cx.update(|cx| {
            let menus = super::super::app_menus(&[], &[], &[], None, Default::default());
            cx.set_menus(menus);
            crate::app_menu::strip_menus(cx.get_menus().unwrap())
        });
        let rows: Vec<_> = (menus.iter().flat_map(|menu| &menu.sections).flatten()).collect();
        let mut missing = Vec::new();
        for command in COMMANDS {
            let action = (command.action)();
            let is_found = rows.iter().any(|row| row.action.partial_eq(&*action));
            let works = match command.key {
                "" => true,
                key if command.once() => plain_command(&pressed_keystroke(key))
                    .is_some_and(|it| (it.action)().partial_eq(&*action)),
                key => bindings.iter().any(|it| {
                    key_of(it) == &pressed_keystroke(key) && it.action().partial_eq(&*action)
                }),
            };
            if !is_found || !works {
                missing.push(command.label);
            }
        }
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn every_exception_is_the_key_of_a_command() {
        for (mac, _) in EXCEPTIONS {
            assert!(COMMANDS.iter().any(|command| command.key == *mac), "{mac}");
        }
    }

    #[gpui::test]
    fn no_binding_uses_altgr_or_a_key_held_elsewhere(cx: &mut TestAppContext) {
        let reserved = [
            ("ctrl-shift-a", "Feishu and DingTalk"),
            ("alt-a", "WeChat"),
            ("alt-z", "NVIDIA App"),
            ("alt-r", "NVIDIA App"),
            ("alt-i", "Intel Arc Control"),
            ("alt-o", "Intel Arc Control"),
            ("alt-shift-r", "NVIDIA App"),
            ("alt-shift-a", "WeCom"),
            ("alt-space", "the window menu"),
            ("alt-f4", "the window manager"),
            ("alt-f", "the File menu"),
            ("ctrl-space", "Chinese input methods"),
            ("ctrl-shift-0", "the Windows keyboard layout switch"),
            ("ctrl-shift-l", "AMD Software"),
            ("f10", "the menu bar"),
        ]
        .map(|(key, owner)| (pc_keystroke(key), owner));
        let bindings = bindings(cx);
        assert!(bindings.len() > COMMANDS.len() / 2);
        for binding in &bindings {
            let key = key_of(binding);
            let name = binding.action().name();
            assert!(
                !key.modifiers.platform,
                "Super belongs to the desktop: {name}"
            );
            assert!(
                !(key.modifiers.control && key.modifiers.alt),
                "AltGr: {name}"
            );
            for (held, owner) in &reserved {
                assert_ne!(key, held, "{owner} holds the key of {name}");
            }
        }
    }

    #[gpui::test]
    fn no_key_has_two_meanings(cx: &mut TestAppContext) {
        fn names_in<'a>(predicate: &'a KeyBindingContextPredicate, names: &mut Vec<&'a str>) {
            use KeyBindingContextPredicate::*;
            match predicate {
                Identifier(name) => names.push(name.as_ref()),
                Not(inner) => match inner.as_ref() {
                    Identifier(name) => names.push(name.as_ref()),
                    other => panic!("check how this negated context overlaps: {other:?}"),
                },
                And(a, b) | Or(a, b) => {
                    names_in(a, names);
                    names_in(b, names);
                }
                other => panic!("check how this key context overlaps: {other:?}"),
            }
        }

        // The second one has the key where it can do something, and the first one elsewhere.
        let meant = [
            (RenameTrack.name(), RenameRegions.name()),
            (SearchProjectAudio.name(), SearchPresets.name()),
        ];
        let bindings = all_bindings(cx);
        // Nothing has the context MenuHint, which only tells the menus what to write. The project
        // window hears these keys itself, after the bindings.
        let menu_hint = KeyBindingContextPredicate::parse("MenuHint").unwrap();
        let in_window = Rc::new(KeyBindingContextPredicate::parse("Daw && !TextField").unwrap());
        let place = |binding: &KeyBinding| match binding.predicate() {
            Some(it) if *it == menu_hint => Some(in_window.clone()),
            it => it,
        };
        for (index, first) in bindings.iter().enumerate() {
            for second in &bindings[index + 1..] {
                if key_of(first) != key_of(second) || first.action().partial_eq(second.action()) {
                    continue;
                }
                let names = (first.action().name(), second.action().name());
                if meant.contains(&names) {
                    continue;
                }
                let predicates = [place(first), place(second)];
                let mut identifiers = Vec::new();
                for predicate in predicates.iter().flatten() {
                    names_in(predicate, &mut identifiers);
                }
                identifiers.sort_unstable();
                identifiers.dedup();
                // These predicates only ask what identifiers are present. Putting them on one
                // node also covers matches on different nodes of the same focus path.
                for mask in 0..1 << identifiers.len() {
                    let mut context = KeyContext::default();
                    for (bit, &identifier) in identifiers.iter().enumerate() {
                        if mask & (1 << bit) != 0 {
                            context.add(identifier);
                        }
                    }
                    // An open menu takes the place of the project's own context.
                    if context.contains("AppMenu") && context.contains("Daw") {
                        continue;
                    }
                    let overlap = predicates.iter().all(|predicate| {
                        predicate
                            .as_deref()
                            .is_none_or(|it| it.eval(std::slice::from_ref(&context)))
                    });
                    assert!(!overlap, "{:?} is shared by {names:?}", key_of(first));
                }
            }
        }
    }

    #[gpui::test]
    fn the_pc_table_binds_the_rule_exceptions_and_second_keys(cx: &mut TestAppContext) {
        let bindings = bindings(cx);
        let rows: &[(&dyn Action, &str)] = &[
            (&Record, "r"),
            (&PlayFromSelection, "shift-space"),
            (&Copy, "ctrl-c"),
            (&GoToEndOfLastRegion, "alt-enter"),
            (&SaveAs, "ctrl-shift-s"),
            (&BounceRegions, "ctrl-shift-b"),
            (&ArmTrack, "ctrl-shift-r"),
            (&ExportMidi, "alt-shift-e"),
            (&CycleMarker, "alt-shift-c"),
            (&ToggleAutopunch, "alt-shift-p"),
            (&SetPunchIn, "alt-shift-i"),
            (&SetPunchOut, "alt-shift-o"),
            (&BounceTrack, "alt-shift-b"),
            (&ToggleArrangementTrack, "ctrl-shift-j"),
            (&CreateMarkerWithoutRounding, "ctrl-'"),
            (&PlayProjectAudio, "alt-shift-space"),
            (&LoopRegions, "ctrl-l"),
            (&Independent, "ctrl-shift-c"),
            (&ToggleTakes, "shift-f"),
            (&PackTakes, "alt-shift-f"),
            (&UnpackTakes, "alt-shift-u"),
            (&UnpackTakesToTracks, "shift-u"),
            (&RenameRegions, "f2"),
            (&NewAudio, "shift-a"),
            (&MonitorTrack, "shift-i"),
            (&DeleteVisibleAutomation, "ctrl-shift-backspace"),
            (&DeleteTrackAutomation, "alt-shift-backspace"),
            (&DeleteSelection, "backspace"),
            (&DeleteSelection, "delete"),
            (&DeleteTrack, "ctrl-delete"),
            (&RenameTrack, "shift-enter"),
            (&RenameTrack, "f2"),
            (&Undo, "ctrl-z"),
            (&Redo, "ctrl-shift-z"),
            (&Redo, "ctrl-y"),
            (&ZoomIn, "ctrl-="),
            (&ZoomIn, "ctrl-+"),
            (&ZoomOut, "ctrl--"),
            (&Settings, "ctrl-,"),
            (&Settings, "ctrl-，"),
            (&DiscardRecording, "ctrl-。"),
        ];
        for &(action, key) in rows {
            let wanted = pc_keystroke(key);
            assert!(
                bindings.iter().any(|binding| {
                    key_of(binding) == &wanted && binding.action().partial_eq(action)
                }),
                "{}: {key}",
                action.name()
            );
        }
    }

    #[gpui::test]
    fn the_new_shift_letters_only_bind_in_menu_hints(cx: &mut TestAppContext) {
        let bindings = bindings(cx);
        let menu_hint = KeyBindingContextPredicate::parse("MenuHint").unwrap();
        for mac in ["alt-cmd-a", "ctrl-i", "alt-f", "ctrl-shift-cmd-u"] {
            let key = pressed_keystroke(mac);
            let command = plain_command(&key).expect("a plain command");
            assert_eq!(command.key, mac);
            let binding = bindings.iter().find(|it| key_of(it) == &key).unwrap();
            assert_eq!(binding.predicate().as_deref(), Some(&menu_hint));
        }
    }

    /// The text field lives in a crate that cannot read the command table.
    #[gpui::test]
    fn text_field_edit_keys_are_the_bound_keys(cx: &mut TestAppContext) {
        use moss_ui_kit::text_field::{ConsumeKey, TextField};

        let commands = bindings(cx);
        cx.new(|cx| TextField::new("", cx));
        let field = KeyBindingContextPredicate::parse("EditingText").unwrap();
        cx.update(|cx| {
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let fields = keymap
                .bindings()
                .filter(|it| it.predicate().as_deref() == Some(&field));
            let edits = fields.filter(|it| !it.action().partial_eq(&ConsumeKey));
            let mut count = 0;
            for edit in edits {
                count += 1;
                assert!(
                    commands.iter().any(|binding| {
                        key_of(binding) == key_of(edit)
                            && binding.action().partial_eq(edit.action())
                    }),
                    "{}",
                    edit.action().name()
                );
            }
            assert_eq!(count, 7);
        });
    }

    #[test]
    fn only_ctrl_without_alt_reads_as_command() {
        for (pressed, mac) in [
            ("ctrl-a", "cmd-a"),
            ("ctrl-shift-z", "cmd-shift-z"),
            ("ctrl-alt-m", "ctrl-alt-m"),
            ("ctrl-alt-shift-b", "ctrl-alt-shift-b"),
            ("super-a", "ctrl-a"),
            ("ctrl-super-a", "ctrl-a"),
            ("alt-super-left", "ctrl-alt-left"),
            ("alt-left", "alt-left"),
            ("shift-up", "shift-up"),
            ("a", "a"),
        ] {
            assert_eq!(
                as_mac(pc_keystroke(pressed).modifiers),
                pc_keystroke(mac).modifiers,
                "{pressed}"
            );
        }
    }

    #[test]
    fn hints_name_the_pc_keys() {
        assert_eq!(Command::of::<Redo>().key_hint(), "Ctrl+Shift+Z");
        assert_eq!(Command::of::<GoToEndOfLastRegion>().key_hint(), "Alt+Enter");
        assert_eq!(Command::of::<ZoomVerticalIn>().key_hint(), "Ctrl+Down");
        assert_eq!(Command::of::<PlayFromSelection>().key_hint(), "Shift+Space");
        assert_eq!(Command::of::<BounceTrack>().key_hint(), "Alt+Shift+B");
        assert_eq!(Command::of::<RenameMarker>().key_hint(), "Shift+'");
        assert_eq!(
            Command::of::<CreateMarkerForRegions>().key_hint(),
            "Alt+Shift+'"
        );
        assert_eq!(Command::of::<Share>().key_hint(), "");
        assert_eq!(Command::of::<DeleteSelection>().key_hint(), "Del");
        assert_eq!(Command::of::<RenameRegions>().key_hint(), "F2");
        assert_eq!(written("cmd-delete"), "Ctrl+Del");
        assert_eq!(written("cmd-enter"), "Ctrl+Enter");
        assert_eq!(written("shift-g"), "Shift+G");
        assert_eq!(written("f11"), "F11");
        assert_eq!(held(Modifiers::alt()), "Alt");
        assert_eq!(held(Modifiers::command()), "Ctrl");
        assert_eq!(held(Modifiers::control()), "Ctrl");
        let zoom = Modifiers {
            control: true,
            alt: true,
            ..Default::default()
        };
        assert_eq!(held(zoom), "Ctrl+Alt");
    }
}
