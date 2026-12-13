//! Every command that has a key, and where it is found in the menus.
//!
//! The keys are the default key commands of Logic Pro, see LOGIC.md. A key that
//! means something there must not do anything else here.

use std::rc::Rc;

use gpui::{
    Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, Menu, MenuItem, actions,
};

actions!(
    daw,
    [
        PlayOrStop,
        PlayFromSelection,
        GoToBeginning,
        GoToEndOfLastRegion,
        GoToPosition,
        Rewind,
        Forward,
        ToggleCycle,
        SetRoundedLocators,
        SetLocators,
        ToggleMetronome,
        ToggleSnap,
        ToggleCatch,
        ZoomToFit,
        ZoomIn,
        ZoomOut,
        ZoomVerticalIn,
        ZoomVerticalOut,
        ToggleGlobalTracks,
        ToggleBrowser,
        TogglePianoRoll,
        ToggleEditor,
        ToggleUndoHistory,
        ToggleMusicalTyping,
        Cut,
        Copy,
        Paste,
        SelectAll,
        Split,
        Join,
        Repeat,
        MuteRegions,
        LoopRegions,
        Independent,
        MoveToPlayhead,
        NudgeLeft,
        NudgeRight,
        PreviousRegion,
        NextRegion,
        RenameRegions,
        NewTracks,
        NewInstrument,
        NewAudio,
        DuplicateTrack,
        DeleteTrack,
        PreviousTrack,
        NextTrack,
        MuteTrack,
        SoloTrack,
        ArmTrack,
        DeleteSelection,
        Undo,
        Redo,
        Settings,
        Quit
    ]
);

pub struct Command {
    /// Apple's name for it, so that it is found where a Logic user looks.
    pub label: &'static str,
    /// As GPUI writes it.
    key: &'static str,
    pub action: fn() -> Box<dyn Action>,
}

const fn command<A: Action + Default>(label: &'static str, key: &'static str) -> Command {
    Command {
        label,
        key,
        action: || Box::new(A::default()),
    }
}

pub const COMMANDS: &[Command] = &[
    command::<PlayOrStop>("Play or Stop", "space"),
    command::<PlayFromSelection>("Play from Selection", "shift-space"),
    command::<GoToBeginning>("Go to Beginning", "enter"),
    command::<GoToEndOfLastRegion>("Go to End of Last Region", "alt-enter"),
    command::<GoToPosition>("Go to Position…", "/"),
    command::<Rewind>("Rewind", ","),
    command::<Forward>("Forward", "."),
    command::<ToggleCycle>("Cycle Mode", "c"),
    command::<SetRoundedLocators>("Set Rounded Locators by Selection and Enable Cycle", "u"),
    command::<SetLocators>("Set Locators by Selection and Enable Cycle", "cmd-u"),
    command::<ToggleMetronome>("Metronome Click", "k"),
    command::<ToggleSnap>("Snap to Grid", "cmd-g"),
    command::<ToggleCatch>("Catch Playhead Position", "`"),
    command::<ZoomToFit>("Zoom to Fit Selection or All Contents", "z"),
    command::<ZoomIn>("Zoom Horizontal In", "cmd-right"),
    command::<ZoomOut>("Zoom Horizontal Out", "cmd-left"),
    command::<ZoomVerticalIn>("Zoom Vertical In", "cmd-down"),
    command::<ZoomVerticalOut>("Zoom Vertical Out", "cmd-up"),
    command::<ToggleGlobalTracks>("Global Tracks", "g"),
    command::<TogglePianoRoll>("Show/Hide Piano Roll", "p"),
    command::<ToggleEditor>("Show/Hide Editor", "e"),
    command::<ToggleBrowser>("Browser", "b"),
    command::<ToggleUndoHistory>("Undo History", "ctrl-alt-cmd-z"),
    command::<ToggleMusicalTyping>("Show/Hide Play Surface", "cmd-k"),
    command::<Cut>("Cut", "cmd-x"),
    command::<Copy>("Copy", "cmd-c"),
    command::<Paste>("Paste", "cmd-v"),
    command::<SelectAll>("Select All", "cmd-a"),
    command::<Split>("Split Regions at Playhead Position", "cmd-t"),
    command::<Join>("Join Regions", "cmd-j"),
    command::<Repeat>("Repeat Regions", "cmd-r"),
    command::<MuteRegions>("Mute Regions", "ctrl-m"),
    command::<LoopRegions>("Loop Regions", "ctrl-l"),
    command::<Independent>("Convert Alias to a Region Copy", "ctrl-a"),
    command::<MoveToPlayhead>("Move Region to Playhead Position", ";"),
    command::<NudgeLeft>("Nudge Region Position Left", "alt-left"),
    command::<NudgeRight>("Nudge Region Position Right", "alt-right"),
    command::<PreviousRegion>("Select Previous Region", "left"),
    command::<NextRegion>("Select Next Region", "right"),
    command::<RenameRegions>("Rename Regions…", "alt-shift-r"),
    command::<NewTracks>("New Tracks…", "alt-cmd-n"),
    command::<NewInstrument>("New Software Instrument Track", "alt-cmd-s"),
    command::<NewAudio>("New Audio Track", "alt-cmd-a"),
    command::<DuplicateTrack>("New Track with Duplicate Settings", "cmd-d"),
    command::<DeleteTrack>("Delete Track", "cmd-backspace"),
    command::<PreviousTrack>("Select Previous Track", "up"),
    command::<NextTrack>("Select Next Track", "down"),
    command::<MuteTrack>("Toggle Channel Strip Mute", "m"),
    command::<SoloTrack>("Toggle Channel Strip Solo", "s"),
    command::<ArmTrack>("Toggle Track Record Enable", "ctrl-r"),
    command::<DeleteSelection>("Delete", "backspace"),
    command::<Undo>("Undo", "cmd-z"),
    command::<Redo>("Redo", "cmd-shift-z"),
    command::<Settings>("Settings…", "cmd-,"),
    command::<Quit>("Quit Moss", "cmd-q"),
];

impl Command {
    /// The command that `A` carries out. Panics if it is not in [`COMMANDS`].
    pub fn of<A: Action + Default>() -> &'static Self {
        let action = A::default();
        COMMANDS
            .iter()
            .find(|command| (command.action)().partial_eq(&action))
            .expect("every action is in the list")
    }

    pub fn regions_only(&self) -> bool {
        matches!(
            self.key,
            ";" | "cmd-x"
                | "cmd-c"
                | "cmd-v"
                | "cmd-a"
                | "cmd-j"
                | "cmd-t"
                | "cmd-r"
                | "ctrl-m"
                | "ctrl-l"
                | "ctrl-a"
                | "alt-shift-r"
                | "left"
                | "right"
                | "up"
                | "down"
                | "alt-left"
                | "alt-right"
        )
    }

    fn keystroke(&self) -> Keystroke {
        Keystroke::parse(self.key).expect("the keys in the list are valid")
    }

    /// Whether the key types a character, so that it must not be a key binding.
    /// Those also fire when a held key repeats.
    fn is_plain(&self) -> bool {
        let Keystroke { modifiers, key, .. } = self.keystroke();
        !(modifiers.platform || modifiers.control || modifiers.alt)
            && (key == "space" || key.chars().count() == 1)
    }

    /// The key as menus write it, such as ⇧⌘Z.
    pub fn key_hint(&self) -> String {
        let Keystroke { modifiers, key, .. } = self.keystroke();
        let mut hint = String::new();
        for (is_down, symbol) in [
            (modifiers.control, '⌃'),
            (modifiers.alt, '⌥'),
            (modifiers.shift, '⇧'),
            (modifiers.platform, '⌘'),
        ] {
            if is_down {
                hint.push(symbol);
            }
        }
        match key.as_str() {
            "space" => hint.push_str("Space"),
            "enter" => hint.push('↩'),
            "backspace" => hint.push('⌫'),
            "left" => hint.push('←'),
            "right" => hint.push('→'),
            "up" => hint.push('↑'),
            "down" => hint.push('↓'),
            other => hint.push_str(&other.to_uppercase()),
        }
        hint
    }
}

/// The command of a key that types a character.
pub fn plain_command(keystroke: &Keystroke) -> Option<&'static Command> {
    // What Chinese keyboards type instead.
    let key = match keystroke.key.as_str() {
        "；" => ";",
        "，" => ",",
        "。" => ".",
        "·" => "`",
        "／" => "/",
        key => key,
    };
    COMMANDS.iter().find(|command| {
        let wanted = command.keystroke();
        command.is_plain() && wanted.key == key && wanted.modifiers == keystroke.modifiers
    })
}

pub fn bind_keys(cx: &mut App) {
    let predicate = |text| Rc::new(KeyBindingContextPredicate::parse(text).expect("valid"));
    let in_window = predicate("Daw && !TextField");
    let tracks = predicate("Daw && !TextField && !PianoRoll");
    // Only tells the menus which key to show: nothing has this context.
    let in_menus = predicate("MenuHint");
    let bindings: Vec<_> = COMMANDS
        .iter()
        .map(|command| {
            let context = match command.key {
                "cmd-q" | "cmd-," => None,
                _ if command.is_plain() => Some(in_menus.clone()),
                _ if command.regions_only() => Some(tracks.clone()),
                _ => Some(in_window.clone()),
            };
            KeyBinding::load(command.key, (command.action)(), context, false, None, cx)
                .expect("the keys in the list are valid")
        })
        .collect();
    cx.bind_keys(bindings);
    cx.bind_keys([
        KeyBinding::new("delete", DeleteSelection, Some("Daw && !TextField")),
        KeyBinding::new("cmd-delete", DeleteTrack, Some("Daw && !TextField")),
    ]);
}

fn item<A: Action + Default>() -> MenuItem {
    MenuItem::action(Command::of::<A>().label, A::default())
}

/// The menu bar at the top of the screen.
pub fn app_menus() -> Vec<Menu> {
    vec![
        Menu::new("Moss").items([item::<Settings>(), MenuItem::separator(), item::<Quit>()]),
        Menu::new("Edit").items([
            item::<Undo>(),
            item::<Redo>(),
            MenuItem::separator(),
            item::<Cut>(),
            item::<Copy>(),
            item::<Paste>(),
            item::<DeleteSelection>(),
            item::<SelectAll>(),
            MenuItem::separator(),
            item::<Split>(),
            item::<Join>(),
            item::<Repeat>(),
            item::<MuteRegions>(),
            item::<LoopRegions>(),
            item::<Independent>(),
            item::<MoveToPlayhead>(),
            item::<NudgeLeft>(),
            item::<NudgeRight>(),
            item::<PreviousRegion>(),
            item::<NextRegion>(),
            item::<RenameRegions>(),
        ]),
        Menu::new("Track").items([
            item::<NewTracks>(),
            item::<NewInstrument>(),
            item::<NewAudio>(),
            item::<DuplicateTrack>(),
            item::<DeleteTrack>(),
            item::<PreviousTrack>(),
            item::<NextTrack>(),
            item::<MuteTrack>(),
            item::<SoloTrack>(),
            item::<ArmTrack>(),
        ]),
        Menu::new("Navigate").items([
            item::<PlayOrStop>(),
            item::<PlayFromSelection>(),
            MenuItem::separator(),
            item::<GoToBeginning>(),
            item::<GoToEndOfLastRegion>(),
            item::<GoToPosition>(),
            item::<Rewind>(),
            item::<Forward>(),
            MenuItem::separator(),
            item::<ToggleCycle>(),
            item::<SetRoundedLocators>(),
            item::<SetLocators>(),
            MenuItem::separator(),
            item::<ToggleMetronome>(),
        ]),
        Menu::new("View").items([
            item::<ToggleBrowser>(),
            item::<TogglePianoRoll>(),
            item::<ToggleEditor>(),
            item::<ToggleGlobalTracks>(),
            MenuItem::separator(),
            item::<ToggleCatch>(),
            item::<ToggleSnap>(),
            MenuItem::separator(),
            item::<ZoomToFit>(),
            item::<ZoomIn>(),
            item::<ZoomOut>(),
            item::<ZoomVerticalIn>(),
            item::<ZoomVerticalOut>(),
        ]),
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn no_key_has_two_meanings() {
        let mut keys = HashSet::new();
        for command in COMMANDS {
            assert!(keys.insert(command.keystroke()), "{}", command.key);
        }
    }

    #[test]
    fn plain_keys_have_chinese_spellings_and_heed_modifiers() {
        let label = |key: &str| {
            let keystroke = Keystroke {
                key: key.trim_start_matches("shift-").to_owned(),
                ..Keystroke::parse(if key.starts_with("shift-") {
                    "shift-a"
                } else {
                    "a"
                })
                .unwrap()
            };
            plain_command(&keystroke).map(|command| command.label)
        };
        for (chinese, latin) in [
            ("；", ";"),
            ("，", ","),
            ("。", "."),
            ("·", "`"),
            ("／", "/"),
        ] {
            assert!(label(latin).is_some());
            assert_eq!(label(chinese), label(latin));
        }
        assert_eq!(label("space"), Some("Play or Stop"));
        assert_eq!(label("shift-space"), Some("Play from Selection"));
        assert_eq!(label("shift-c"), None);
        // These are key bindings.
        assert_eq!(label("enter"), None);
        assert_eq!(label("backspace"), None);
    }

    #[test]
    fn hints_look_like_those_in_menus() {
        assert_eq!(Command::of::<Redo>().key_hint(), "⇧⌘Z");
        assert_eq!(Command::of::<GoToEndOfLastRegion>().key_hint(), "⌥↩");
        assert_eq!(Command::of::<ZoomVerticalIn>().key_hint(), "⌘↓");
        assert_eq!(Command::of::<PlayFromSelection>().key_hint(), "⇧Space");
    }
}
