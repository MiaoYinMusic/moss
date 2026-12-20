//! The keys on Linux, derived from the Mac keys in [`COMMANDS`](super::COMMANDS).
//!
//! Command becomes Ctrl and Control becomes Ctrl+Alt, so that the keys keep
//! their places relative to each other. Where that lands on a key that another
//! command already has, or that the desktop keeps for itself, [`EXCEPTIONS`]
//! names the key to use instead.

use std::borrow::Cow;

use gpui::{Keystroke, Modifiers, OperatingSystem};

use super::Command;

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
];

/// The key to bind for the Mac key `mac`, as GPUI writes it.
pub(crate) fn bound(mac: &str) -> Cow<'_, str> {
    if mac.is_empty() {
        return Cow::Borrowed(mac);
    }
    if let Some((_, linux)) = EXCEPTIONS.iter().find(|(key, _)| *key == mac) {
        return Cow::Borrowed(linux);
    }
    let Keystroke { modifiers, key, .. } = Keystroke::parse_with_os(mac, OperatingSystem::Mac)
        .expect("the keys in the list are valid");
    let mut linux = String::new();
    for (is_down, name) in [
        (modifiers.platform || modifiers.control, "ctrl-"),
        (modifiers.control || modifiers.alt, "alt-"),
        (modifiers.shift, "shift-"),
    ] {
        if is_down {
            linux.push_str(name);
        }
    }
    linux.push_str(&key);
    Cow::Owned(linux)
}

/// The modifiers as a Mac would have them, for views that read Command keys
/// themselves. Ctrl alone, or with Shift, is Command; Ctrl with Alt stays as
/// it is, since that is how the Control keys of Logic are pressed here.
pub(crate) fn as_mac(m: Modifiers) -> Modifiers {
    if m.control && !m.alt && !m.platform {
        Modifiers {
            control: false,
            platform: true,
            ..m
        }
    } else {
        m
    }
}

fn linux_keystroke(key: &str) -> Keystroke {
    Keystroke::parse_with_os(key, OperatingSystem::Linux).expect("the keys in the list are valid")
}

impl Command {
    /// The key as menus write it, such as Ctrl+Shift+Z.
    pub fn key_hint(&self) -> String {
        let mut hint = String::new();
        if self.key.is_empty() {
            return hint;
        }
        let Keystroke { modifiers, key, .. } = linux_keystroke(&bound(self.key));
        for (is_down, name) in [
            (modifiers.control, "Ctrl+"),
            (modifiers.alt, "Alt+"),
            (modifiers.shift, "Shift+"),
        ] {
            if is_down {
                hint.push_str(name);
            }
        }
        match key.as_str() {
            "space" => hint.push_str("Space"),
            "enter" => hint.push_str("Enter"),
            "backspace" => hint.push_str("Backspace"),
            "delete" => hint.push_str("Delete"),
            "left" => hint.push_str("Left"),
            "right" => hint.push_str("Right"),
            "up" => hint.push_str("Up"),
            "down" => hint.push_str("Down"),
            other => hint.push_str(&other.to_uppercase()),
        }
        hint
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

    #[gpui::test]
    fn no_key_is_one_the_desktop_keeps(cx: &mut TestAppContext) {
        let bindings = bound_keys(cx);
        assert!(bindings.len() > COMMANDS.len() / 2);
        let reserved = [
            "ctrl-alt-l",
            "ctrl-alt-backspace",
            "ctrl-alt-t",
            "ctrl-alt-delete",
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
        let rows: [(&str, Box<dyn Action>, &str); 21] = [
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
            ("ctrl with super stays", "ctrl-cmd-a", "ctrl-cmd-a"),
            ("alt alone stays", "alt-left", "alt-left"),
            ("super alone stays", "cmd-a", "cmd-a"),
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
    }
}
