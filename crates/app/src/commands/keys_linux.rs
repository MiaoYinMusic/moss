//! The keys on Linux, derived from the Mac keys in [`COMMANDS`](super::COMMANDS).
//!
//! Command becomes Ctrl and Control becomes Ctrl+Alt, so that the keys keep
//! their places relative to each other. Where that lands on a key that another
//! command already has, or that the desktop keeps for itself, [`EXCEPTIONS`]
//! names the key to use instead.

use std::borrow::Cow;

use gpui::{Keystroke, Modifiers, OperatingSystem};

/// Mac key, and the key it is on Linux instead of the derived one.
pub(crate) const EXCEPTIONS: &[(&str, &str)] = &[
    // Ctrl+Alt+B is Regions in Place.
    ("ctrl-cmd-b", "ctrl-alt-shift-b"),
    // Ctrl+Alt+A is Convert Alias to a Region Copy.
    ("alt-cmd-a", "ctrl-alt-shift-a"),
    // Ctrl+Alt+F is Flex On/Off.
    ("ctrl-cmd-f", "ctrl-alt-shift-f"),
    // Ctrl+Alt+L locks the screen.
    ("ctrl-l", "ctrl-alt-shift-l"),
    // Ctrl+Alt+Backspace stops the X server, and Ctrl+Alt+Shift+Backspace is
    // Delete All Automation on Selected Track.
    ("ctrl-cmd-backspace", "ctrl-shift-backspace"),
    // Ctrl+Alt+I is Input Monitoring. Punch Out stays beside Punch In.
    ("ctrl-alt-cmd-i", "ctrl-alt-shift-i"),
    ("ctrl-alt-cmd-o", "ctrl-alt-shift-o"),
    // Alt+Space opens the menu of the window or a search of the desktop.
    ("alt-space", "ctrl-alt-space"),
];

/// The key in place of the Mac key `mac`, as it is on the keyboard.
fn on_keyboard(mac: &str) -> Keystroke {
    if let Some((_, linux)) = EXCEPTIONS.iter().find(|(key, _)| *key == mac) {
        return linux_keystroke(linux);
    }
    let mut key = Keystroke::parse_with_os(mac, OperatingSystem::Mac)
        .expect("the keys in the list are valid");
    key.modifiers = in_place_of(key.modifiers);
    key
}

/// The key to bind for the Mac key `mac`, as GPUI writes it. A sign that needs Shift arrives as
/// that sign, without Shift, so Shift+' is `"`.
pub(crate) fn bound(mac: &str) -> Cow<'_, str> {
    if mac.is_empty() {
        return Cow::Borrowed(mac);
    }
    let mut key = on_keyboard(mac);
    if key.modifiers.shift
        && let Some(sign) = with_shift(&key.key)
    {
        key.modifiers.shift = false;
        key.key = sign.into();
    }
    Cow::Owned(key.unparse(OperatingSystem::Linux))
}

/// The sign that a US keyboard types with Shift and this key, unless the key has a letter or a name.
/// On another keyboard, the sign counts and not the place of its key.
fn with_shift(key: &str) -> Option<char> {
    const ALONE: &str = r"`1234567890-=[]\;',./";
    const SHIFTED: &str = r#"~!@#$%^&*()_+{}|:"<>?"#;
    (ALONE.chars().zip(SHIFTED.chars()))
        .find(|(alone, _)| key.chars().eq([*alone]))
        .map(|(_, sign)| sign)
}

/// The modifiers as a Mac would have them, for views that read Command keys themselves.
///
/// Ctrl alone, or with Shift, is Command. Ctrl with Alt is a Control key, since that is how the
/// Control keys of Logic are pressed here. So is a key with Super, which belongs to the desktop:
/// hardly any view has a Control key of its own.
pub(crate) fn as_mac(m: Modifiers) -> Modifiers {
    let is_command = m.control && !m.alt && !m.platform;
    Modifiers {
        control: !is_command && (m.control || m.platform),
        platform: is_command,
        ..m
    }
}

fn linux_keystroke(key: &str) -> Keystroke {
    Keystroke::parse_with_os(key, OperatingSystem::Linux).expect("the keys in the list are valid")
}

/// The Mac key `mac` as menus and tips write the one in its place, such as Ctrl+Shift+Z.
pub fn written(mac: &str) -> String {
    let Keystroke { modifiers, key, .. } = on_keyboard(mac);
    let key = match key.as_str() {
        "space" => t!("Space" as key).to_owned(),
        "enter" => "Enter".to_owned(),
        "backspace" => "Backspace".to_owned(),
        "delete" => "Delete".to_owned(),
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

/// Modifier keys of a Mac as tips write those in their place, such as Ctrl+Alt.
pub fn held(mac: Modifiers) -> String {
    names(in_place_of(mac)).join("+")
}

fn names(linux: Modifiers) -> Vec<&'static str> {
    [
        (linux.control, "Ctrl"),
        (linux.alt, "Alt"),
        (linux.shift, "Shift"),
    ]
    .into_iter()
    .filter_map(|(is_down, name)| is_down.then_some(name))
    .collect()
}

/// Command becomes Ctrl, and Control becomes Ctrl+Alt.
fn in_place_of(mac: Modifiers) -> Modifiers {
    Modifiers {
        control: mac.platform || mac.control,
        alt: mac.control || mac.alt,
        platform: false,
        ..mac
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Action, AppContext, TestAppContext};

    use super::super::*;
    use super::*;

    /// The keys that some action is bound to, aliases included.
    fn bound_keys(cx: &mut TestAppContext) -> Vec<(Keystroke, Box<dyn Action>)> {
        cx.update(|cx| {
            bind_keys(cx);
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            keymap
                .bindings()
                .map(|binding| {
                    let [keystroke] = binding.keystrokes() else {
                        panic!("one keystroke per binding");
                    };
                    (keystroke.inner().clone(), binding.action().boxed_clone())
                })
                .collect()
        })
    }

    fn same_key(a: &Keystroke, b: &Keystroke) -> bool {
        a.modifiers == b.modifiers && a.key == b.key
    }

    #[test]
    fn every_exception_is_the_key_of_a_command() {
        for (mac, _) in EXCEPTIONS {
            assert!(COMMANDS.iter().any(|command| command.key == *mac), "{mac}");
        }
    }

    /// GPUI passes on a sign that needs Shift as that sign, without Shift.
    #[gpui::test]
    fn no_sign_is_bound_with_shift(cx: &mut TestAppContext) {
        let never_sent = |keystroke: &Keystroke| {
            let key = &keystroke.key;
            keystroke.modifiers.shift
                && key.chars().count() == 1
                && key.to_lowercase() == key.to_uppercase()
        };
        let bindings = bound_keys(cx);
        let bound = bindings.iter().map(|(keystroke, _)| keystroke.clone());
        let listed = COMMANDS.iter().filter(|command| !command.key.is_empty());
        let listed = listed.map(|command| linux_keystroke(&bound_to(command)));
        let dead: Vec<_> = bound.chain(listed).filter(never_sent).collect();
        assert!(dead.is_empty(), "{dead:?}");
        for (mac, sent) in [("shift-'", "\""), ("alt-shift-'", "alt-\"")] {
            assert_eq!(super::bound(mac), sent);
        }
        // The menus show the key as it is on the keyboard.
        assert_eq!(Command::of::<RenameMarker>().key_hint(), "Shift+'");
        let regions = Command::of::<CreateMarkerForRegions>();
        assert_eq!(regions.key_hint(), "Alt+Shift+'");
    }

    fn bound_to(command: &Command) -> String {
        super::bound(command.key).into_owned()
    }

    #[gpui::test]
    fn no_key_is_one_the_desktop_keeps(cx: &mut TestAppContext) {
        let bindings = bound_keys(cx);
        assert!(bindings.len() > COMMANDS.len() / 2);
        let reserved = [
            "ctrl-alt-l",
            "ctrl-alt-backspace",
            "ctrl-alt-t",
            "ctrl-alt-delete",
            "alt-space",
        ]
        .map(linux_keystroke);
        let taken: Vec<_> = bindings
            .iter()
            .filter(|(keystroke, _)| reserved.iter().any(|key| same_key(key, keystroke)))
            .map(|(keystroke, action)| {
                format!(
                    "{} {}",
                    keystroke.unparse(OperatingSystem::Linux),
                    action.name()
                )
            })
            .collect();
        assert!(taken.is_empty(), "{taken:?}");
    }

    #[gpui::test]
    fn keys_are_bound_where_a_linux_user_finds_them(cx: &mut TestAppContext) {
        let bindings = bound_keys(cx);
        let rows: [(&str, Box<dyn Action>, &str); 27] = [
            ("ctrl-only Independent", Box::new(Independent), "ctrl-alt-a"),
            (
                "ctrl-only BounceRegions",
                Box::new(BounceRegions),
                "ctrl-alt-b",
            ),
            ("ctrl-only ToggleFlex", Box::new(ToggleFlex), "ctrl-alt-f"),
            (
                "ctrl-only MonitorTrack",
                Box::new(MonitorTrack),
                "ctrl-alt-i",
            ),
            ("ctrl-only MuteRegions", Box::new(MuteRegions), "ctrl-alt-m"),
            ("ctrl-only ArmTrack", Box::new(ArmTrack), "ctrl-alt-r"),
            (
                "exception BounceTrack",
                Box::new(BounceTrack),
                "ctrl-alt-shift-b",
            ),
            ("exception NewAudio", Box::new(NewAudio), "ctrl-alt-shift-a"),
            (
                "exception PackTakes",
                Box::new(PackTakes),
                "ctrl-alt-shift-f",
            ),
            (
                "exception LoopRegions",
                Box::new(LoopRegions),
                "ctrl-alt-shift-l",
            ),
            (
                "exception DeleteVisibleAutomation",
                Box::new(DeleteVisibleAutomation),
                "ctrl-shift-backspace",
            ),
            (
                "exception SetPunchIn",
                Box::new(SetPunchIn),
                "ctrl-alt-shift-i",
            ),
            (
                "exception SetPunchOut",
                Box::new(SetPunchOut),
                "ctrl-alt-shift-o",
            ),
            (
                "exception PlayProjectAudio",
                Box::new(PlayProjectAudio),
                "ctrl-alt-space",
            ),
            (
                "derived ToggleAutopunch",
                Box::new(ToggleAutopunch),
                "ctrl-alt-p",
            ),
            ("alias ZoomIn", Box::new(ZoomIn), "ctrl-="),
            ("alias ZoomOut", Box::new(ZoomOut), "ctrl--"),
            ("derived Settings", Box::new(Settings), "ctrl-,"),
            ("alias Settings", Box::new(Settings), "ctrl-，"),
            (
                "alias DiscardRecording",
                Box::new(DiscardRecording),
                "ctrl-。",
            ),
            ("alias DeleteTrack", Box::new(DeleteTrack), "ctrl-delete"),
            ("plain PlayOrStop", Box::new(PlayOrStop), "space"),
            ("plain Record", Box::new(Record), "r"),
            ("plain ToggleMetronome", Box::new(ToggleMetronome), "k"),
            ("plain ToggleCycle", Box::new(ToggleCycle), "c"),
            ("derived Undo", Box::new(Undo), "ctrl-z"),
            ("derived Redo", Box::new(Redo), "ctrl-shift-z"),
        ];
        for (row, action, key) in rows {
            let wanted = linux_keystroke(key);
            assert!(
                bindings.iter().any(|(keystroke, bound)| {
                    same_key(keystroke, &wanted) && bound.partial_eq(action.as_ref())
                }),
                "{row}: {key}"
            );
        }
    }

    /// The text field lives in a crate that cannot read [`COMMANDS`], so it
    /// writes its Linux keys out. They must be the keys bound for its commands.
    #[gpui::test]
    fn text_field_edit_keys_are_the_bound_keys(cx: &mut TestAppContext) {
        use moss_ui_kit::text_field::{ConsumeKey, TextField};

        cx.new(|cx| TextField::new("", cx));
        let fields: Vec<_> = cx.update(|cx| {
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            keymap
                .bindings()
                .filter(|binding| !binding.action().partial_eq(&ConsumeKey))
                .map(|binding| {
                    let [keystroke] = binding.keystrokes() else {
                        panic!("one keystroke per binding");
                    };
                    (keystroke.inner().clone(), binding.action().boxed_clone())
                })
                .collect()
        });
        let edits: [&dyn Action; 6] = [&Cut, &Copy, &Paste, &SelectAll, &Undo, &Redo];
        assert_eq!(fields.len(), edits.len());
        for edit in edits {
            let command = COMMANDS
                .iter()
                .find(|command| (command.action)().partial_eq(edit))
                .expect("every edit is a command");
            let wanted = linux_keystroke(&bound(command.key));
            assert!(
                fields.iter().any(|(keystroke, action)| {
                    same_key(keystroke, &wanted) && action.partial_eq(edit)
                }),
                "{}: {}",
                edit.name(),
                bound(command.key)
            );
        }
    }

    #[test]
    fn only_ctrl_without_alt_reads_as_command() {
        let rows = [
            ("ctrl is command", "ctrl-a", "cmd-a"),
            ("shift is kept", "ctrl-shift-z", "cmd-shift-z"),
            ("ctrl-alt is a control key", "ctrl-alt-m", "ctrl-alt-m"),
            (
                "ctrl-alt-shift stays",
                "ctrl-alt-shift-b",
                "ctrl-alt-shift-b",
            ),
            ("super is not command", "cmd-a", "ctrl-a"),
            ("super with ctrl is not either", "ctrl-cmd-a", "ctrl-a"),
            ("super with alt is not alt", "alt-cmd-left", "ctrl-alt-left"),
            ("alt alone stays", "alt-left", "alt-left"),
            ("shift alone stays", "shift-up", "shift-up"),
            ("no modifier stays", "a", "a"),
        ];
        for (row, pressed, mac) in rows {
            let pressed = linux_keystroke(pressed).modifiers;
            let mac = linux_keystroke(mac).modifiers;
            assert_eq!(as_mac(pressed), mac, "{row}");
        }
    }

    #[test]
    fn hints_name_the_linux_keys() {
        assert_eq!(Command::of::<Redo>().key_hint(), "Ctrl+Shift+Z");
        assert_eq!(Command::of::<GoToEndOfLastRegion>().key_hint(), "Alt+Enter");
        assert_eq!(Command::of::<ZoomVerticalIn>().key_hint(), "Ctrl+Down");
        assert_eq!(Command::of::<PlayFromSelection>().key_hint(), "Shift+Space");
        assert_eq!(Command::of::<BounceTrack>().key_hint(), "Ctrl+Alt+Shift+B");
        assert_eq!(Command::of::<Share>().key_hint(), "");
        assert_eq!(written("cmd-enter"), "Ctrl+Enter");
        assert_eq!(written("shift-g"), "Shift+G");
        assert_eq!(held(Modifiers::alt()), "Alt");
        assert_eq!(held(Modifiers::command()), "Ctrl");
    }
}
