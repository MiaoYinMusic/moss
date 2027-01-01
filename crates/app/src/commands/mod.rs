//! Every command that has a key, and where it is found in the menus.
//!
//! The keys are the default key commands of Logic Pro, see docs/en/guide/key-commands.md. A key that
//! means something there must not do anything else here.

pub(super) mod dispatch;
#[cfg(not(target_os = "macos"))]
pub(crate) mod keys_pc;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, Menu, MenuItem, Modifiers,
    actions,
};
use moss_project_model::{Alternative, ChangeId, OverlappingAudio, OverlappingMidi};
use moss_project_session::{KeyPress, Template};
pub use moss_ui_kit::text_field::{Copy, Cut, DeleteSelection, Paste, Redo, SelectAll, Undo};
use moss_ui_kit::words::{self, Text};

use crate::project_window::shown_name;
use crate::start_window::StartEvent;
use crate::updates::{self, Version};
use crate::{application, issue_report};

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
        ToggleAutopunch,
        SetPunchIn,
        SetPunchOut,
        ToggleMetronome,
        ToggleCountIn,
        Record,
        CaptureRecording,
        DiscardRecording,
        New,
        Open,
        JoinProject,
        CloseProject,
        Save,
        SaveAs,
        SaveAsTemplate,
        NewAlternative,
        EditAlternatives,
        NoTemplates,
        ShowTemplates,
        Share,
        ImportAudio,
        ImportMidi,
        ExportMidi,
        ExportTrack,
        ExportAllTracks,
        ExportRegions,
        BounceRegions,
        BounceTrack,
        Bounce,
        Minimize,
        ToggleSnap,
        ToggleCatch,
        ZoomToFit,
        ZoomIn,
        ZoomOut,
        ZoomVerticalIn,
        ZoomVerticalOut,
        ToggleGlobalTracks,
        ConfigureGlobalTracks,
        ToggleTempoTrack,
        ToggleSignatureTrack,
        ToggleChordTrack,
        CreateChord,
        ToggleArrangementTrack,
        ToggleMarkerTrack,
        CreateMarker,
        CreateMarkerWithoutRounding,
        CreateMarkerForRegions,
        DeleteMarker,
        RenameMarker,
        GoToPreviousMarker,
        GoToNextMarker,
        CycleMarker,
        CyclePreviousMarker,
        CycleNextMarker,
        ToggleInspector,
        ToggleMixer,
        ToggleProjectAudio,
        SearchProjectAudio,
        SearchPresets,
        PlayProjectAudio,
        TogglePeople,
        ToggleCallMicrophone,
        ToggleMessages,
        TogglePluginWindows,
        TogglePianoRoll,
        ToggleEditor,
        ToggleUndoHistory,
        ToggleMusicalTyping,
        Split,
        Join,
        Repeat,
        MuteRegions,
        LoopRegions,
        Independent,
        MoveToPlayhead,
        Quantize,
        ToggleFlex,
        SliceAtTransients,
        SliceAtFlexMarkers,
        ResetFlex,
        NormalizeGain,
        ToggleTakes,
        PreviousTake,
        NextTake,
        ToggleQuickSwipe,
        NewComp,
        RenameTake,
        DeleteTake,
        FlattenTakes,
        FlattenAndMerge,
        PackTakes,
        UnpackTakes,
        UnpackTakesToTracks,
        TransposeUp,
        TransposeDown,
        TransposeOctaveUp,
        TransposeOctaveDown,
        NudgeLeft,
        NudgeRight,
        PreviousRegion,
        NextRegion,
        RenameRegions,
        NewTracks,
        NewInstrument,
        NewAudio,
        DuplicateTrack,
        CreateTrackStack,
        CreateFolderStack,
        CreateSummingStack,
        ConvertFolderStack,
        FlattenTrackStack,
        FollowTrackStacks,
        DeleteTrack,
        RenameTrack,
        RenderTrack,
        FreezeTrack,
        UnfreezeTrack,
        FreezeChangedTracks,
        TakeOver,
        PreviousTrack,
        NextTrack,
        ExtendUp,
        ExtendDown,
        MuteTrack,
        SoloTrack,
        ArmTrack,
        MonitorTrack,
        ToggleAutoInputMonitoring,
        KeyboardTransposeUp,
        KeyboardTransposeDown,
        ResetKeyboardTranspose,
        ToggleAutomation,
        ToggleAutomationLanes,
        PointAtBorders,
        PointsAtBorders,
        DeleteVisibleAutomation,
        DeleteTrackAutomation,
        DeleteAllAutomation,
        ThinAutomation,
        Settings,
        CheckForUpdates,
        WhatsNew,
        ReportProblem,
        Quit
    ]
);

#[cfg(not(target_os = "macos"))]
actions!(daw, [ToggleFullScreen, OpenContextMenu]);

/// File > Open Recent.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = daw, no_json)]
pub struct OpenRecent {
    pub path: PathBuf,
}

/// File > New from Template.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = daw, no_json)]
pub struct NewFromTemplate {
    pub template: Template,
}

/// File > Project Alternatives.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = daw, no_json)]
pub struct OpenAlternative {
    pub id: ChangeId,
}

const SHOW_TEMPLATES: Text = if cfg!(target_os = "macos") {
    n!("Show Templates in Finder")
} else if cfg!(windows) {
    n!("Show Templates in File Explorer")
} else {
    n!("Show Templates in Files")
};

/// What the setting is called here and at the Record button.
pub const OVERLAPPING_AUDIO: Text = n!("Overlapping Audio Recordings");

/// Record > Overlapping Audio Recordings.
#[derive(Clone, Copy, Debug, PartialEq, Action)]
#[action(namespace = daw, no_json)]
pub struct SetOverlappingAudio {
    pub overlapping: OverlappingAudio,
}

pub const OVERLAPPING_MIDI: Text = n!("Overlapping MIDI Recordings");

/// Record > Overlapping MIDI Recordings.
#[derive(Clone, Copy, Debug, PartialEq, Action)]
#[action(namespace = daw, no_json)]
pub struct SetOverlappingMidi {
    pub overlapping: OverlappingMidi,
}

/// What is checked in the Record menu.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Overlapping {
    pub audio: OverlappingAudio,
    pub midi: OverlappingMidi,
}

impl Overlapping {
    pub fn of(settings: &crate::settings::Settings) -> Self {
        Self {
            audio: settings.overlapping_audio,
            midi: settings.overlapping_midi,
        }
    }
}

pub struct Command {
    /// Apple's name for it, so that it is found where a Logic user looks.
    label: &'static str,
    /// The key on a Mac as GPUI writes it. Empty if the command has none.
    key: &'static str,
    pub action: fn() -> Box<dyn Action>,
}

/// Marks the label, as `n!` does.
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
    command::<ToggleAutopunch>("Autopunch Mode", "ctrl-alt-cmd-p"),
    command::<SetPunchIn>("Set Punch In Locator by Playhead", "ctrl-alt-cmd-i"),
    command::<SetPunchOut>("Set Punch Out Locator by Playhead", "ctrl-alt-cmd-o"),
    command::<ToggleMetronome>("Metronome Click", "k"),
    command::<ToggleCountIn>("Count-in", "shift-k"),
    command::<Record>("Record", "r"),
    command::<CaptureRecording>("Capture as Recording", "shift-r"),
    command::<DiscardRecording>("Discard Recording", "cmd-."),
    command::<New>("New…", "cmd-n"),
    command::<Open>("Open…", "cmd-o"),
    command::<JoinProject>("Join Project…", ""),
    command::<CloseProject>("Close Project", "cmd-w"),
    command::<Save>("Save", "cmd-s"),
    command::<SaveAs>("Save As…", "cmd-shift-s"),
    command::<SaveAsTemplate>("Save as Template…", ""),
    command::<NewAlternative>("New Alternative…", ""),
    command::<EditAlternatives>("Edit Alternatives…", ""),
    command::<Share>("Share…", ""),
    command::<ImportAudio>("Import Audio File…", "cmd-shift-i"),
    command::<ImportMidi>("MIDI File…", "cmd-i"),
    command::<ExportMidi>("Selection as MIDI File…", "alt-cmd-e"),
    command::<ExportTrack>("Selected Tracks as Audio Files…", "cmd-e"),
    command::<ExportAllTracks>("All Tracks as Audio Files…", "cmd-shift-e"),
    command::<ExportRegions>("Regions as Audio Files…", ""),
    command::<Bounce>("Project or Section…", "cmd-b"),
    command::<BounceRegions>("Regions in Place…", "ctrl-b"),
    command::<BounceTrack>("Selected Tracks in Place…", "ctrl-cmd-b"),
    #[cfg(not(target_os = "macos"))]
    command::<ToggleFullScreen>("Full Screen", "f11"),
    command::<Minimize>("Minimize", "cmd-m"),
    command::<ToggleSnap>("Snap to Grid", "cmd-g"),
    command::<ToggleCatch>("Catch Playhead Position", "`"),
    command::<ZoomToFit>("Zoom to Fit Selection or All Contents", "z"),
    command::<ZoomIn>("Zoom Horizontal In", "cmd-right"),
    command::<ZoomOut>("Zoom Horizontal Out", "cmd-left"),
    command::<ZoomVerticalIn>("Zoom Vertical In", "cmd-down"),
    command::<ZoomVerticalOut>("Zoom Vertical Out", "cmd-up"),
    command::<ToggleGlobalTracks>("Global Tracks", "g"),
    command::<ConfigureGlobalTracks>("Configure Global Tracks…", "alt-g"),
    command::<ToggleArrangementTrack>("Show/Hide Arrangement Track", "shift-cmd-a"),
    command::<ToggleMarkerTrack>("Show/Hide Marker Track", "shift-cmd-k"),
    command::<ToggleTempoTrack>("Show/Hide Tempo Track", "shift-cmd-t"),
    command::<ToggleSignatureTrack>("Show/Hide Signature Track", ""),
    command::<ToggleChordTrack>("Show/Hide Chord Track", ""),
    command::<CreateChord>("Create Chord", ""),
    command::<CreateMarker>("Create Marker", "alt-'"),
    command::<CreateMarkerWithoutRounding>("Create Marker Without Rounding", "ctrl-alt-'"),
    command::<CreateMarkerForRegions>("Create Marker for Region Selection", "alt-shift-'"),
    command::<DeleteMarker>("Delete Marker", "alt-backspace"),
    command::<RenameMarker>("Rename Marker…", "shift-'"),
    command::<GoToPreviousMarker>("Go to Previous Marker and Set Locators", "alt-,"),
    command::<GoToNextMarker>("Go to Next Marker and Set Locators", "alt-."),
    command::<CycleMarker>("Set Locators by Marker and Enable Cycle", "ctrl-alt-c"),
    command::<CyclePreviousMarker>(
        "Set Locators by Previous Marker and Enable Cycle",
        "ctrl-alt-,",
    ),
    command::<CycleNextMarker>("Set Locators by Next Marker and Enable Cycle", "ctrl-alt-."),
    command::<TogglePianoRoll>("Show/Hide Piano Roll", "p"),
    command::<ToggleEditor>("Show/Hide Editor", "e"),
    command::<ToggleInspector>("Show/Hide Inspector", "i"),
    command::<ToggleMixer>("Show/Hide Mixer", "x"),
    command::<ToggleProjectAudio>("Show/Hide Project Audio", "f"),
    command::<SearchProjectAudio>("Search Project Audio", "cmd-f"),
    command::<PlayProjectAudio>("Play or Stop Selected Audio File", "alt-space"),
    command::<TogglePeople>("People", ""),
    command::<ToggleCallMicrophone>("Microphone On/Off in Call", ""),
    command::<ToggleMessages>("Messages", ""),
    command::<TogglePluginWindows>("Show/Hide All Plug-in Windows", "v"),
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
    command::<Quantize>("Quantize Selected Regions", "q"),
    command::<ToggleFlex>("Flex On/Off", "ctrl-f"),
    command::<SliceAtTransients>("Slice at Transient Markers", ""),
    command::<SliceAtFlexMarkers>("Slice at Flex Markers", ""),
    command::<NormalizeGain>("Normalize Region Gain…", "ctrl-alt-g"),
    command::<ResetFlex>("Reset All Flex Edits", ""),
    command::<ToggleTakes>("Show/Hide Takes", "alt-f"),
    command::<PreviousTake>("Select Previous Take or Comp", "cmd-shift-up"),
    command::<NextTake>("Select Next Take or Comp", "cmd-shift-down"),
    command::<ToggleQuickSwipe>("Quick Swipe Comping", "alt-q"),
    command::<NewComp>("New Comp", ""),
    command::<RenameTake>("Rename Take or Comp…", ""),
    command::<DeleteTake>("Delete Take or Comp", ""),
    command::<FlattenTakes>("Flatten Take Folder", ""),
    command::<FlattenAndMerge>("Flatten and Merge", ""),
    command::<PackTakes>("Pack Take Folder", "ctrl-cmd-f"),
    command::<UnpackTakes>("Unpack Take Folder", "ctrl-cmd-u"),
    command::<UnpackTakesToTracks>("Unpack Take Folder to New Tracks", "ctrl-shift-cmd-u"),
    command::<TransposeUp>("Transpose +1 Semitone", "alt-up"),
    command::<TransposeDown>("Transpose −1 Semitone", "alt-down"),
    command::<TransposeOctaveUp>("Transpose +1 Octave", "alt-shift-up"),
    command::<TransposeOctaveDown>("Transpose −1 Octave", "alt-shift-down"),
    command::<NudgeLeft>("Nudge Region Position Left", "alt-left"),
    command::<NudgeRight>("Nudge Region Position Right", "alt-right"),
    command::<PreviousRegion>("Select Previous Region", "left"),
    command::<NextRegion>("Select Next Region", "right"),
    command::<RenameRegions>("Rename Regions…", "alt-shift-r"),
    command::<NewTracks>("New Tracks…", "alt-cmd-n"),
    command::<NewInstrument>("New Software Instrument Track", "alt-cmd-s"),
    command::<NewAudio>("New Audio Track", "alt-cmd-a"),
    command::<CreateTrackStack>("Create Track Stack…", "shift-cmd-d"),
    command::<CreateFolderStack>("Create Folder Stack", "shift-cmd-h"),
    command::<CreateSummingStack>("Create Summing Stack", "shift-cmd-g"),
    command::<ConvertFolderStack>("Convert Folder Stack to Summing Stack", ""),
    command::<FlattenTrackStack>("Flatten Track Stack", "shift-cmd-u"),
    command::<FollowTrackStacks>("Follow Track Stacks", ""),
    command::<DuplicateTrack>("New Track with Duplicate Settings", "cmd-d"),
    command::<DeleteTrack>("Delete Track", "cmd-backspace"),
    command::<RenameTrack>("Rename Track…", "shift-enter"),
    command::<RenderTrack>("Render Track for Others", ""),
    command::<FreezeTrack>("Freeze Track", ""),
    command::<UnfreezeTrack>("Unfreeze Track", ""),
    command::<FreezeChangedTracks>("Freeze Changed Tracks", ""),
    command::<TakeOver>("Take Over Instrument", ""),
    command::<PreviousTrack>("Select Previous Track", "up"),
    command::<NextTrack>("Select Next Track", "down"),
    command::<ExtendUp>("Extend Track Selection Up", "shift-up"),
    command::<ExtendDown>("Extend Track Selection Down", "shift-down"),
    command::<MuteTrack>("Toggle Channel Strip Mute", "m"),
    command::<SoloTrack>("Toggle Channel Strip Solo", "s"),
    command::<MonitorTrack>("Input Monitoring", "ctrl-i"),
    command::<ToggleAutoInputMonitoring>("Auto Input Monitoring", ""),
    command::<KeyboardTransposeUp>("Keyboard Transpose +1 Semitone", ""),
    command::<KeyboardTransposeDown>("Keyboard Transpose −1 Semitone", ""),
    command::<ResetKeyboardTranspose>("Reset Keyboard Transpose", ""),
    command::<ArmTrack>("Toggle Track Record Enable", "ctrl-r"),
    command::<ToggleAutomation>("Show/Hide Automation", "a"),
    command::<ToggleAutomationLanes>("Show/Hide Automation Lanes", ""),
    command::<PointAtBorders>("Create 1 Automation Point at Every Region Border", ""),
    command::<PointsAtBorders>("Create 2 Automation Points at Every Region Border", ""),
    command::<DeleteVisibleAutomation>(
        "Delete Visible Automation on Selected Track",
        "ctrl-cmd-backspace",
    ),
    command::<DeleteTrackAutomation>(
        "Delete All Automation on Selected Track",
        "ctrl-shift-cmd-backspace",
    ),
    command::<DeleteAllAutomation>("Delete All Track Automation", ""),
    command::<ThinAutomation>("Delete Redundant Automation Points", ""),
    command::<DeleteSelection>("Delete", "backspace"),
    command::<Undo>("Undo", "cmd-z"),
    command::<Redo>("Redo", "cmd-shift-z"),
    command::<Settings>("Settings…", "cmd-,"),
    command::<CheckForUpdates>("Check for Updates…", ""),
    command::<WhatsNew>("What's New in Moss", ""),
    command::<ReportProblem>("Report a Problem…", ""),
    command::<Quit>("Quit Moss", "cmd-q"),
];

/// The key to bind for the Mac key `mac`.
#[cfg(target_os = "macos")]
pub(crate) fn bound(mac: &str) -> std::borrow::Cow<'_, str> {
    if !mac.is_empty() {
        let os = gpui::OperatingSystem::Mac;
        let key = Keystroke::parse_with_os(mac, os).expect("the keys in the list are valid");
        let sent = sent(key.clone());
        if sent != key {
            return sent.unparse(os).into();
        }
    }
    mac.into()
}
#[cfg(not(target_os = "macos"))]
pub(crate) use keys_pc::bound;

/// What GPUI sends for a key of a US keyboard. A sign that needs Shift arrives as that sign,
/// without Shift, so Shift+' is `"`. On another keyboard, the sign counts and not the place of
/// its key.
pub(crate) fn sent(mut key: Keystroke) -> Keystroke {
    const ALONE: &str = r"`1234567890-=[]\;',./";
    const SHIFTED: &str = r#"~!@#$%^&*()_+{}|:"<>?"#;
    let mut signs = ALONE.chars().zip(SHIFTED.chars());
    if key.modifiers.shift
        && let Some((_, sign)) = signs.find(|(alone, _)| key.key.chars().eq([*alone]))
    {
        key.modifiers.shift = false;
        key.key = sign.into();
    }
    key
}

/// What a test presses for the Mac keys `mac`, separated by spaces: what GPUI
/// sends for them on a Mac, and the keys bound in their place elsewhere.
#[cfg(test)]
pub(crate) fn pressed(mac: &str) -> String {
    mac.split(' ').map(bound).collect::<Vec<_>>().join(" ")
}

/// The keystroke a test presses for the Mac key `mac`, as [`pressed`] has it.
#[cfg(test)]
pub(crate) fn pressed_keystroke(mac: &str) -> Keystroke {
    let os = if cfg!(target_os = "macos") {
        gpui::OperatingSystem::Mac
    } else {
        gpui::OperatingSystem::Linux
    };
    Keystroke::parse_with_os(&bound(mac), os).expect("a valid key")
}

/// What a command is called, and its key.
pub fn hint<A: Action + Default>() -> String {
    let command = Command::of::<A>();
    format!("{}   {}", command.label(), command.key_hint())
        .trim_end()
        .to_owned()
}

impl Command {
    /// The command that `A` carries out. Panics if it is not in [`COMMANDS`].
    pub fn of<A: Action + Default>() -> &'static Self {
        let action = A::default();
        COMMANDS
            .iter()
            .find(|command| (command.action)().partial_eq(&action))
            .expect("every action is in the list")
    }

    /// In the language of the window.
    pub fn label(&self) -> &'static str {
        words::text("", self.label)
    }

    pub fn regions_only(&self) -> bool {
        matches!(
            self.key,
            ";" | "backspace"
                | "cmd-x"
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
                | "shift-up"
                | "shift-down"
                | "q"
                | "alt-up"
                | "alt-down"
                | "alt-shift-up"
                | "alt-shift-down"
                | "alt-left"
                | "alt-right"
        )
    }

    pub(crate) fn keystroke(&self) -> Option<Keystroke> {
        (!self.key.is_empty())
            .then(|| Keystroke::parse(self.key).expect("the keys in the list are valid"))
    }

    /// Whether the key types a character or is Return, so that it must not be a key binding.
    /// Those also fire when a held key repeats.
    fn is_plain(&self) -> bool {
        let Some(key) = self.keystroke() else {
            return false;
        };
        #[cfg(not(target_os = "macos"))]
        let key = keys_pc::on_keyboard(key);
        let Keystroke { modifiers, key, .. } = key;
        !(modifiers.platform || modifiers.control || modifiers.alt)
            && (matches!(key.as_str(), "space" | "enter") || key.chars().count() == 1)
    }

    /// Whether one press runs it once, however long the key is held. It is no key binding either:
    /// each repeat would put the new stack into another one, or a marker upon the new marker.
    fn once(&self) -> bool {
        self.is_plain()
            || matches!(
                self.key,
                "shift-cmd-h" | "shift-cmd-g" | "alt-'" | "ctrl-alt-'" | "alt-shift-'"
            )
    }

    /// The key as menus write it, such as ⇧⌘Z.
    pub fn key_hint(&self) -> String {
        match self.key {
            "" => String::new(),
            key => written(key),
        }
    }
}

/// The Mac key `mac` as menus and tips write it, such as ⇧⌘Z.
#[cfg(target_os = "macos")]
pub fn written(mac: &str) -> String {
    let Keystroke { modifiers, key, .. } =
        Keystroke::parse_with_os(mac, gpui::OperatingSystem::Mac).expect("a valid key");
    let mut text = held(modifiers);
    match key.as_str() {
        "space" => text.push_str(t!("Space" as key)),
        "enter" => text.push('↩'),
        "backspace" => text.push('⌫'),
        "left" => text.push('←'),
        "right" => text.push('→'),
        "up" => text.push('↑'),
        "down" => text.push('↓'),
        "-" => text.push('−'),
        other => text.push_str(&other.to_uppercase()),
    }
    text
}

/// Modifier keys of a Mac as tips write them, such as ⌃⌥.
#[cfg(target_os = "macos")]
pub fn held(mac: Modifiers) -> String {
    let signs = [
        (mac.control, '⌃'),
        (mac.alt, '⌥'),
        (mac.shift, '⇧'),
        (mac.platform, '⌘'),
    ];
    (signs.into_iter())
        .filter_map(|(is_down, sign)| is_down.then_some(sign))
        .collect()
}

/// What the modifiers of a pressed key are on a Mac, for views that read Command keys themselves.
#[cfg(target_os = "macos")]
pub(crate) fn as_mac(pressed: Modifiers) -> Modifiers {
    pressed
}

#[cfg(not(target_os = "macos"))]
pub(crate) use keys_pc::as_mac;
#[cfg(not(target_os = "macos"))]
pub use keys_pc::{held, written};

/// The command of a key that types a character or must not repeat.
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
        command.once()
            && Keystroke::parse_with_os(&bound(command.key), gpui::OperatingSystem::Mac)
                .is_ok_and(|wanted| wanted.key == key && wanted.modifiers == keystroke.modifiers)
    })
}

/// The command of a key that a plugin did not want. Only those that one needs
/// while turning knobs: a plugin may well pass on keys that it has used.
pub fn from_plugin_window(press: &KeyPress) -> Option<&'static Command> {
    const ALLOWED: [&str; 12] = [
        "space",
        "shift-space",
        "enter",
        ",",
        ".",
        "c",
        "k",
        "r",
        "shift-r",
        "v",
        "cmd-s",
        "cmd-.",
    ];
    // The bits of NSEvent.modifierFlags.
    let is_down = |bit: u32| press.modifiers & (1 << bit) != 0;
    let modifiers = Modifiers {
        shift: is_down(17),
        control: is_down(18),
        alt: is_down(19),
        platform: is_down(20),
        function: false,
    };
    let key = match press.characters.as_str() {
        " " => "space".to_owned(),
        "\r" | "\u{3}" => "enter".to_owned(),
        "，" => ",".to_owned(),
        "。" => ".".to_owned(),
        other => other.to_lowercase(),
    };
    COMMANDS.iter().find(|command| {
        ALLOWED.contains(&command.key)
            && (command.keystroke())
                .is_some_and(|wanted| wanted.key == key && wanted.modifiers == modifiers)
    })
}

/// The commands that also work without an open project.
pub fn listen(cx: &mut App) {
    cx.on_action(|_: &Settings, cx| crate::settings_window::open(cx));
    cx.on_action(|_: &Minimize, cx| {
        // GPUI's headless windows have no minimize operation.
        #[cfg(feature = "drive")]
        if cx.has_global::<crate::drive::Hidden>() {
            return;
        }
        if let Some(window) = cx.active_window() {
            cx.defer(move |cx| {
                // It may have been closed in this moment.
                let _ = window.update(cx, |_, window, _| window.minimize_window());
            });
        }
    });
    // A key comes through its window, which cannot be closed before it is done.
    cx.on_action(|_: &New, cx| cx.defer(|cx| application::show_start(None, cx)));
    cx.on_action(|_: &Open, cx| cx.defer(|cx| application::perform(StartEvent::OpenPanel, cx)));
    cx.on_action(|_: &JoinProject, cx| cx.defer(application::join_with_invite));
    cx.on_action(|action: &OpenRecent, cx| {
        let path = action.path.clone();
        cx.defer(|cx| application::perform(StartEvent::Open { path }, cx));
    });
    cx.on_action(|action: &NewFromTemplate, cx| {
        let template = action.template.clone();
        cx.defer(|cx| application::new_from_template(template, cx));
    });
    cx.on_action(|_: &ShowTemplates, cx| application::show_templates(cx));
    cx.on_action(|_: &CheckForUpdates, cx| cx.defer(updates::check));
    cx.on_action(|_: &WhatsNew, cx| cx.defer(updates::whats_new));
    cx.on_action(|_: &ReportProblem, cx| issue_report::open(cx));
    cx.on_action(|_: &Quit, cx| cx.defer(application::quit));
}

pub fn bind_keys(cx: &mut App) {
    let predicate = |text| Rc::new(KeyBindingContextPredicate::parse(text).expect("valid"));
    let in_window = predicate("Daw && !TextField");
    let tracks = predicate("Daw && !TextField && !PianoRoll && !AudioList && !PanelKeys");
    let outside_the_list = predicate("Daw && !TextField && !AudioList && !PanelKeys");
    // In an empty song these keys are for the cards of New Track.
    let neighbours =
        predicate("Daw && !TextField && !PianoRoll && !AudioList && !FirstTrack && !PanelKeys");
    // Only tells the menus which key to show: nothing has this context.
    let in_menus = predicate("MenuHint");
    // GPUI shows the first binding of a command in the menu bar, so these come before the real ones
    // that would look wrong there: `"` for ⇧', and Return, which GPUI 0.3 hands on as the word
    // "enter", of which macOS writes the E. The sign ↩ looks there as Return does, and no key types
    // it: what has the keys gets Return, not the menu.
    #[cfg(target_os = "macos")]
    for command in COMMANDS {
        let key = command.key.replace("enter", "↩");
        if key == bound(command.key) {
            continue;
        }
        let context = Some(in_menus.clone());
        let sign = KeyBinding::load(&key, (command.action)(), context, false, None, cx);
        cx.bind_keys([sign.expect("the keys in the list are valid")]);
    }
    #[cfg(not(target_os = "macos"))]
    keys_pc::bind_second_keys(cx, &tracks, &outside_the_list, &in_window);
    let bindings: Vec<_> = COMMANDS
        .iter()
        .filter(|command| !command.key.is_empty())
        .map(|command| {
            let context = match command.key {
                "cmd-q" | "cmd-," | "cmd-n" | "cmd-o" | "cmd-m" | "f11" => None,
                _ if command.once() => Some(in_menus.clone()),
                "left" | "right" | "down" => Some(neighbours.clone()),
                _ if command.regions_only() => Some(tracks.clone()),
                key if key.ends_with("backspace") => Some(outside_the_list.clone()),
                _ => Some(in_window.clone()),
            };
            KeyBinding::load(
                &bound(command.key),
                (command.action)(),
                context,
                false,
                None,
                cx,
            )
            .expect("the keys in the list are valid")
        })
        .collect();
    cx.bind_keys(bindings);
    let alias = |key: &'static str, action: Box<dyn Action>, context: &'static str| {
        KeyBinding::load(
            &bound(key),
            action,
            Some(predicate(context)),
            false,
            None,
            cx,
        )
        .expect("the keys in the list are valid")
    };
    cx.bind_keys([
        alias("cmd-f", Box::new(SearchProjectAudio), "AudioSearch"),
        // In the window of a Wave Synth. The command in the menu is still for the sounds.
        alias(
            "cmd-f",
            Box::new(SearchPresets),
            "PresetBrowser && !TextField",
        ),
        alias("cmd-。", Box::new(DiscardRecording), "Daw && !TextField"),
        alias("cmd-，", Box::new(Settings), "!TextField"),
        // As in most Mac apps. "+" often needs ⇧, and without it the key is "=".
        alias("cmd-=", Box::new(ZoomIn), "Daw && !TextField"),
        alias("cmd-+", Box::new(ZoomIn), "Daw && !TextField"),
        alias("cmd--", Box::new(ZoomOut), "Daw && !TextField"),
        #[cfg(target_os = "macos")]
        alias(
            "delete",
            Box::new(DeleteSelection),
            "Daw && !TextField && !PianoRoll && !PanelKeys",
        ),
        #[cfg(target_os = "macos")]
        alias(
            "cmd-delete",
            Box::new(DeleteTrack),
            "Daw && !TextField && !AudioList",
        ),
        #[cfg(not(target_os = "macos"))]
        alias("menu", Box::new(OpenContextMenu), HAS_SELECTION),
        #[cfg(not(target_os = "macos"))]
        alias("shift-f10", Box::new(OpenContextMenu), HAS_SELECTION),
    ]);
}

/// What can be selected in the project window and in the start window.
#[cfg(not(target_os = "macos"))]
const HAS_SELECTION: &str = "(Daw && !TextField) || StartSelection";

fn item<A: Action + Default>() -> MenuItem {
    MenuItem::action(Command::of::<A>().label(), A::default())
}

/// The menus of the application.
/// `recent` are the projects of File > Open Recent, and `templates` those of New from Template.
/// Of the alternatives of the open project, one is open.
/// `update` is the version that is ready to be installed.
pub fn app_menus(
    recent: &[PathBuf],
    templates: &[Template],
    alternatives: &[(bool, Alternative)],
    update: Option<Version>,
    overlapping: Overlapping,
) -> Vec<Menu> {
    let line = MenuItem::separator;
    let name = |path: &Path| {
        let name = path.file_stem().unwrap_or_default();
        name.to_string_lossy().into_owned()
    };
    let recent = recent.iter().map(|path| {
        let path = path.clone();
        MenuItem::action(name(&path), OpenRecent { path })
    });
    let mut from_template: Vec<_> = (templates.iter())
        .map(|template| {
            let template = template.clone();
            MenuItem::action(template.name.clone(), NewFromTemplate { template })
        })
        .collect();
    if templates.is_empty() {
        // Nothing listens to it, so macOS shows it in grey.
        from_template.push(MenuItem::action(t!("No Templates"), NoTemplates).disabled(true));
    }
    from_template.extend([
        line(),
        MenuItem::action(SHOW_TEMPLATES.look_up(), ShowTemplates),
    ]);
    let mut project_alternatives: Vec<_> = (alternatives.iter())
        .filter(|(_, it)| !it.is_gone)
        .map(|(is_open, it)| {
            MenuItem::action(shown_name(it), OpenAlternative { id: it.id })
                .checked(*is_open)
                .disabled(it.needs_update)
        })
        .collect();
    if !project_alternatives.is_empty() {
        project_alternatives.push(line());
    }
    project_alternatives.extend([item::<NewAlternative>(), item::<EditAlternatives>()]);
    let update = match update {
        Some(version) => {
            MenuItem::action(t!("Update to Moss {version}…", version), CheckForUpdates)
        }
        None => item::<CheckForUpdates>(),
    };
    vec![
        #[cfg(target_os = "macos")]
        Menu::new("Moss").items([
            update,
            item::<WhatsNew>(),
            item::<ReportProblem>(),
            line(),
            item::<Settings>(),
            line(),
            item::<Quit>(),
        ]),
        Menu::new(t!("File")).items([
            item::<New>(),
            MenuItem::submenu(Menu::new(t!("New from Template")).items(from_template)),
            item::<Open>(),
            item::<JoinProject>(),
            MenuItem::submenu(Menu::new(t!("Open Recent")).items(recent)),
            item::<CloseProject>(),
            line(),
            item::<Save>(),
            item::<SaveAs>(),
            item::<SaveAsTemplate>(),
            line(),
            MenuItem::submenu(Menu::new(t!("Project Alternatives")).items(project_alternatives)),
            line(),
            item::<Share>(),
            item::<ToggleCallMicrophone>(),
            line(),
            MenuItem::submenu(Menu::new(t!("Import")).items([
                MenuItem::action(t!("Audio File…"), ImportAudio),
                item::<ImportMidi>(),
            ])),
            MenuItem::submenu(Menu::new(t!("Export")).items([
                item::<ExportTrack>(),
                item::<ExportAllTracks>(),
                item::<ExportRegions>(),
                line(),
                item::<ExportMidi>(),
            ])),
            MenuItem::submenu(Menu::new(t!("Bounce")).items([
                item::<Bounce>(),
                item::<BounceRegions>(),
                item::<BounceTrack>(),
            ])),
            #[cfg(not(target_os = "macos"))]
            line(),
            #[cfg(windows)]
            MenuItem::action(t!("Exit"), Quit),
            #[cfg(not(any(target_os = "macos", windows)))]
            item::<Quit>(),
        ]),
        Menu::new(t!("Edit")).items([
            item::<Undo>(),
            item::<Redo>(),
            item::<ToggleUndoHistory>(),
            line(),
            item::<Cut>(),
            item::<Copy>(),
            item::<Paste>(),
            item::<DeleteSelection>(),
            item::<SelectAll>(),
            line(),
            item::<Split>(),
            item::<Join>(),
            item::<Repeat>(),
            item::<Independent>(),
            item::<RenameRegions>(),
            line(),
            item::<MoveToPlayhead>(),
            item::<NudgeLeft>(),
            item::<NudgeRight>(),
            item::<PreviousRegion>(),
            item::<NextRegion>(),
            #[cfg(not(target_os = "macos"))]
            line(),
            #[cfg(not(target_os = "macos"))]
            item::<Settings>(),
        ]),
        Menu::new(t!("Track")).items([
            item::<NewTracks>(),
            item::<NewInstrument>(),
            item::<NewAudio>(),
            item::<DuplicateTrack>(),
            line(),
            item::<CreateTrackStack>(),
            item::<CreateFolderStack>(),
            item::<CreateSummingStack>(),
            item::<ConvertFolderStack>(),
            item::<FlattenTrackStack>(),
            line(),
            item::<RenameTrack>(),
            item::<DeleteTrack>(),
            line(),
            item::<FreezeTrack>(),
            item::<UnfreezeTrack>(),
            item::<FreezeChangedTracks>(),
            line(),
            item::<RenderTrack>(),
            item::<TakeOver>(),
            line(),
            item::<PreviousTrack>(),
            item::<NextTrack>(),
            item::<ExtendUp>(),
            item::<ExtendDown>(),
        ]),
        Menu::new(t!("Navigate")).items([
            item::<PlayOrStop>(),
            item::<PlayFromSelection>(),
            line(),
            item::<GoToBeginning>(),
            item::<GoToEndOfLastRegion>(),
            item::<GoToPosition>(),
            item::<Rewind>(),
            item::<Forward>(),
            line(),
            item::<ToggleCycle>(),
            item::<SetRoundedLocators>(),
            item::<SetLocators>(),
            line(),
            item::<ToggleAutopunch>(),
            item::<SetPunchIn>(),
            item::<SetPunchOut>(),
            line(),
            item::<CreateChord>(),
            item::<CreateMarker>(),
            item::<CreateMarkerWithoutRounding>(),
            item::<CreateMarkerForRegions>(),
            item::<RenameMarker>(),
            item::<DeleteMarker>(),
            line(),
            item::<GoToPreviousMarker>(),
            item::<GoToNextMarker>(),
            item::<CycleMarker>(),
            item::<CyclePreviousMarker>(),
            item::<CycleNextMarker>(),
        ]),
        Menu::new(t!("Record")).items([
            item::<Record>(),
            item::<CaptureRecording>(),
            item::<DiscardRecording>(),
            line(),
            MenuItem::submenu(Menu::new(OVERLAPPING_AUDIO.look_up()).items(
                OverlappingAudio::ALL.map(|choice| {
                    let action = SetOverlappingAudio {
                        overlapping: choice,
                    };
                    MenuItem::action(words::text("", choice.label()), action)
                        .checked(choice == overlapping.audio)
                }),
            )),
            MenuItem::submenu(Menu::new(OVERLAPPING_MIDI.look_up()).items(
                OverlappingMidi::ALL.map(|choice| {
                    let action = SetOverlappingMidi {
                        overlapping: choice,
                    };
                    MenuItem::action(words::text("", choice.label()), action)
                        .checked(choice == overlapping.midi)
                }),
            )),
            line(),
            item::<ArmTrack>(),
            item::<MonitorTrack>(),
            item::<ToggleAutoInputMonitoring>(),
            line(),
            item::<KeyboardTransposeUp>(),
            item::<KeyboardTransposeDown>(),
            item::<ResetKeyboardTranspose>(),
            line(),
            item::<ToggleMetronome>(),
            item::<ToggleCountIn>(),
        ]),
        Menu::new(t!("Mix")).items([
            item::<MuteTrack>(),
            item::<SoloTrack>(),
            line(),
            item::<ToggleMixer>(),
            line(),
            item::<ToggleAutomation>(),
            item::<ToggleAutomationLanes>(),
            item::<PointAtBorders>(),
            item::<PointsAtBorders>(),
            MenuItem::submenu(Menu::new(t!("Delete Automation")).items([
                item::<DeleteVisibleAutomation>(),
                item::<DeleteTrackAutomation>(),
                item::<ThinAutomation>(),
                item::<DeleteAllAutomation>(),
            ])),
        ]),
        Menu::new(t!("Functions")).items([
            item::<Quantize>(),
            item::<TransposeUp>(),
            item::<TransposeDown>(),
            item::<TransposeOctaveUp>(),
            item::<TransposeOctaveDown>(),
            line(),
            item::<ToggleFlex>(),
            item::<SliceAtTransients>(),
            item::<SliceAtFlexMarkers>(),
            item::<NormalizeGain>(),
            item::<ResetFlex>(),
            line(),
            MenuItem::submenu(Menu::new(t!("Takes")).items([
                item::<ToggleTakes>(),
                item::<PreviousTake>(),
                item::<NextTake>(),
                item::<ToggleQuickSwipe>(),
                line(),
                item::<NewComp>(),
                item::<RenameTake>(),
                item::<DeleteTake>(),
                line(),
                item::<PackTakes>(),
                item::<FlattenTakes>(),
                item::<FlattenAndMerge>(),
                item::<UnpackTakes>(),
                item::<UnpackTakesToTracks>(),
            ])),
            line(),
            item::<MuteRegions>(),
            item::<LoopRegions>(),
        ]),
        Menu::new(t!("View")).items([
            item::<ToggleInspector>(),
            item::<TogglePianoRoll>(),
            item::<ToggleEditor>(),
            item::<ToggleProjectAudio>(),
            item::<SearchProjectAudio>(),
            item::<PlayProjectAudio>(),
            item::<TogglePeople>(),
            item::<ToggleMessages>(),
            line(),
            item::<ToggleGlobalTracks>(),
            item::<ToggleArrangementTrack>(),
            item::<ToggleMarkerTrack>(),
            item::<ToggleTempoTrack>(),
            item::<ToggleSignatureTrack>(),
            item::<ToggleChordTrack>(),
            item::<ConfigureGlobalTracks>(),
            item::<ToggleCatch>(),
            item::<FollowTrackStacks>(),
            item::<ToggleSnap>(),
            line(),
            item::<ZoomToFit>(),
            item::<ZoomIn>(),
            item::<ZoomOut>(),
            item::<ZoomVerticalIn>(),
            item::<ZoomVerticalOut>(),
        ]),
        Menu::new(t!("Window")).items([
            item::<ToggleMusicalTyping>(),
            item::<TogglePluginWindows>(),
            line(),
            #[cfg(not(target_os = "macos"))]
            item::<ToggleFullScreen>(),
            item::<Minimize>(),
        ]),
        #[cfg(not(target_os = "macos"))]
        Menu::new(t!("Help")).items([update, item::<WhatsNew>(), line(), item::<ReportProblem>()]),
    ]
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn whats_new_follows_the_update_command_even_when_a_release_is_ready() {
        for ready in [None, Some(Version::current())] {
            let menus = app_menus(&[], &[], &[], ready, Default::default());
            let name = if cfg!(target_os = "macos") {
                "Moss"
            } else {
                "Help"
            };
            let moss = menus.iter().find(|menu| menu.name == name).unwrap();
            assert!(
                matches!(&moss.items[0], MenuItem::Action { action, .. } if action.partial_eq(&CheckForUpdates))
            );
            assert!(
                matches!(&moss.items[1], MenuItem::Action { name, action, .. }
                if name.as_ref() == "What's New in Moss" && action.partial_eq(&WhatsNew))
            );
        }
    }

    #[test]
    fn the_menu_has_the_alternatives_in_their_order_and_none_that_is_deleted() {
        let one = |name: &str, is_gone, needs_update| {
            let id = match name {
                "Main" => ChangeId::MAIN,
                _ => ChangeId::from_bytes([1; 16]),
            };
            Alternative {
                id,
                name: name.to_owned(),
                is_gone,
                needs_update,
            }
        };
        let all = [
            (false, one("Main", false, false)),
            (true, one("Slow", false, false)),
            (false, one("No Drums", true, false)),
            (false, one("Bright", false, true)),
        ];
        let menus = app_menus(&[], &[], &all, None, Default::default());
        let file = menus.into_iter().find(|menu| menu.name == "File").unwrap();
        let menu = file.items.into_iter().find_map(|item| match item {
            MenuItem::Submenu(menu) if menu.name == "Project Alternatives" => Some(menu),
            _ => None,
        });
        let rows = menu.unwrap().items.into_iter().map(|item| match item {
            MenuItem::Action {
                name,
                checked,
                disabled,
                ..
            } => format!("{name} {checked} {disabled}"),
            _ => "line".into(),
        });
        let expected = [
            "Main false false",
            "Slow true false",
            // Only a newer Moss can open it.
            "Bright false true",
            "line",
            "New Alternative… false false",
            "Edit Alternatives… false false",
        ];
        assert_eq!(rows.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn midi_file_menus_and_shortcuts() {
        let file = app_menus(&[], &[], &[], None, Default::default())
            .into_iter()
            .find(|m| m.name == "File")
            .unwrap();
        let contains = |menu: &str, label: &str, command: &dyn Action| {
            file.items.iter().any(|item| {
                matches!(item, MenuItem::Submenu(m)
                if m.name == menu && m.items.iter().any(|item|
                    matches!(item, MenuItem::Action { name, action, .. }
                        if name.as_ref() == label && action.partial_eq(command))))
            })
        };
        assert!(contains("Import", "MIDI File…", &ImportMidi));
        assert!(contains("Export", "Selection as MIDI File…", &ExportMidi));
        assert!(contains(
            "Export",
            "Selected Tracks as Audio Files…",
            &ExportTrack
        ));
        assert!(contains(
            "Export",
            "All Tracks as Audio Files…",
            &ExportAllTracks
        ));
        assert!(contains(
            "Export",
            "Regions as Audio Files…",
            &ExportRegions
        ));
        assert!(contains("Bounce", "Regions in Place…", &BounceRegions));
        assert!(contains(
            "Bounce",
            "Selected Tracks in Place…",
            &BounceTrack
        ));
        #[cfg(target_os = "macos")]
        {
            assert_eq!(Command::of::<ExportTrack>().key_hint(), "⌘E");
            assert_eq!(Command::of::<ExportAllTracks>().key_hint(), "⇧⌘E");
            assert_eq!(Command::of::<BounceRegions>().key_hint(), "⌃B");
            assert_eq!(Command::of::<BounceTrack>().key_hint(), "⌃⌘B");
            assert_eq!(Command::of::<ExportMidi>().key_hint(), "⌥⌘E");
        }
    }

    /// GPUI hands macOS the name of a key that it does not know, and of a name macOS writes the
    /// first letter. So Return was E, the key of the editor.
    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn the_menu_bar_writes_the_same_keys_as_the_tips(cx: &mut gpui::TestAppContext) {
        fn actions_of(items: Vec<MenuItem>) -> Vec<Box<dyn Action>> {
            let actions = items.into_iter().flat_map(|item| match item {
                MenuItem::Action { action, .. } => vec![action],
                MenuItem::Submenu(menu) => actions_of(menu.items),
                _ => Vec::new(),
            });
            actions.collect()
        }
        let menus = app_menus(&[], &[], &[], None, Default::default());
        let in_menus = actions_of(menus.into_iter().flat_map(|menu| menu.items).collect());
        cx.update(bind_keys);
        let keymap = cx.update(|cx| cx.key_bindings());
        let keymap = keymap.borrow();
        // What GPUI's menu bar takes for the context of a window.
        let context = [gpui::KeyContext::new_with_defaults(
            gpui::OperatingSystem::Mac,
        )];
        let mut seen = 0;
        let mut wrong = Vec::new();
        for command in COMMANDS.iter().filter(|command| !command.key.is_empty()) {
            let action = (command.action)();
            if !in_menus.iter().any(|it| it.partial_eq(&*action)) {
                continue;
            }
            let shown = (keymap.bindings_for_action(&*action))
                .find(|it| it.predicate().is_none_or(|it| it.eval(&context)))
                .or_else(|| keymap.bindings_for_action(&*action).next())
                .expect("every key is bound");
            let [key] = shown.keystrokes() else {
                panic!("{} has a key that is pressed at once", command.label);
            };
            let sign = match key.key() {
                "space" => "Space".to_owned(),
                "backspace" => "⌫".to_owned(),
                "left" => "←".to_owned(),
                "right" => "→".to_owned(),
                "up" => "↑".to_owned(),
                "down" => "↓".to_owned(),
                other => other.chars().take(1).flat_map(char::to_uppercase).collect(),
            };
            let shown = held(*key.modifiers()) + &sign;
            if shown != command.key_hint() {
                let (label, hint) = (command.label, command.key_hint());
                wrong.push(format!("{label}: {shown} and not {hint}"));
            }
            seen += 1;
        }
        assert!(seen > 100, "{seen}");
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// GPUI sends a sign that needs Shift as that sign, without Shift.
    #[gpui::test]
    fn no_sign_is_bound_with_shift(cx: &mut gpui::TestAppContext) {
        cx.update(bind_keys);
        let keymap = cx.update(|cx| cx.key_bindings());
        let keymap = keymap.borrow();
        let only_shown = KeyBindingContextPredicate::parse("MenuHint").unwrap();
        let pressed = (keymap.bindings())
            .filter(|it| it.predicate().is_none_or(|it| *it != only_shown))
            .flat_map(|it| it.keystrokes().iter().map(|it| it.inner().clone()));
        let listed = COMMANDS.iter().filter(|command| !command.key.is_empty());
        let listed = listed.map(|command| pressed_keystroke(command.key));
        let never_sent = |keystroke: &Keystroke| {
            let key = &keystroke.key;
            keystroke.modifiers.shift
                && key.chars().count() == 1
                && key.to_lowercase() == key.to_uppercase()
        };
        let dead: Vec<_> = pressed.chain(listed).filter(never_sent).collect();
        assert!(dead.is_empty(), "{dead:?}");
        for (mac, sent) in [("shift-'", "\""), ("alt-shift-'", "alt-\"")] {
            assert_eq!(bound(mac), sent);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn no_key_has_two_meanings() {
        let mut keys = HashSet::new();
        let mut clashes = Vec::new();
        for command in COMMANDS.iter().filter(|command| !command.key.is_empty()) {
            let key = bound(command.key);
            let keystroke = Keystroke::parse_with_os(&key, gpui::OperatingSystem::Mac).unwrap();
            if !keys.insert(keystroke) {
                clashes.push(key);
            }
        }
        assert!(clashes.is_empty(), "{clashes:?}");
    }

    #[test]
    fn a_plugin_window_reaches_the_transport_but_not_the_tracks() {
        let label = |characters: &str, modifiers: u32| {
            let press = KeyPress {
                key_code: 0,
                characters: characters.into(),
                modifiers,
            };
            from_plugin_window(&press).map(|command| command.label)
        };
        let command = 1 << 20;
        assert_eq!(label(" ", 0), Some("Play or Stop"));
        assert_eq!(label(" ", 1 << 17), Some("Play from Selection"));
        assert_eq!(label("\r", 0), Some("Go to Beginning"));
        assert_eq!(label("V", 0), Some("Show/Hide All Plug-in Windows"));
        assert_eq!(label("r", 0), Some("Record"));
        assert_eq!(label("R", 1 << 17), Some("Capture as Recording"));
        assert_eq!(label("s", command), Some("Save"));
        // These would change the project behind the back of the user.
        assert_eq!(label("s", 0), None);
        assert_eq!(label("z", command), None);
        assert_eq!(label("\u{7f}", 0), None);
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
        assert_eq!(label("enter"), Some("Go to Beginning"));
        // This is a key binding.
        assert_eq!(label("backspace"), None);
    }

    #[test]
    fn octaves_follow_the_semitones_in_the_functions_menu() {
        let functions = app_menus(&[], &[], &[], None, Default::default())
            .into_iter()
            .find(|m| m.name == "Functions")
            .unwrap();
        let names: Vec<_> = (functions.items.iter())
            .filter_map(|item| match item {
                MenuItem::Action { name, .. } => Some(name.to_string()),
                _ => None,
            })
            .collect();
        let at = names.iter().position(|n| n == "Transpose +1 Semitone");
        assert_eq!(
            names[at.unwrap()..][..4],
            [
                "Transpose +1 Semitone",
                "Transpose −1 Semitone",
                "Transpose +1 Octave",
                "Transpose −1 Octave"
            ]
        );
        #[cfg(target_os = "macos")]
        {
            assert_eq!(Command::of::<TransposeOctaveUp>().key_hint(), "⌥⇧↑");
            assert_eq!(Command::of::<TransposeOctaveDown>().key_hint(), "⌥⇧↓");
        }
        // As with the semitones, the Piano Roll reads these keys itself.
        for command in [
            Command::of::<TransposeDown>(),
            Command::of::<TransposeOctaveUp>(),
            Command::of::<TransposeOctaveDown>(),
        ] {
            assert!(command.regions_only(), "{}", command.label);
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn hints_look_like_those_in_menus() {
        assert_eq!(hint::<ToggleAutopunch>(), "Autopunch Mode   ⌃⌥⌘P");
        assert_eq!(Command::of::<Redo>().key_hint(), "⇧⌘Z");
        assert_eq!(Command::of::<GoToEndOfLastRegion>().key_hint(), "⌥↩");
        assert_eq!(Command::of::<ZoomVerticalIn>().key_hint(), "⌘↓");
        assert_eq!(Command::of::<PlayFromSelection>().key_hint(), "⇧Space");
        assert_eq!(Command::of::<RenameMarker>().key_hint(), "⇧'");
        let regions = Command::of::<CreateMarkerForRegions>();
        assert_eq!(regions.key_hint(), "⌥⇧'");
    }
}
