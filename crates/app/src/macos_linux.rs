//! The macOS extras on Linux: the callers stay unchanged, and each extra either
//! does nothing or refuses.

use gpui::{App, CursorStyle, Hsla, Task, Window};

/// Never deletes: removing a plug-in fails until Linux has a trash to move it to.
pub(crate) fn trash(_path: &std::path::Path) -> Result<(), String> {
    Err("Moving to the Trash is not available on Linux yet.".into())
}

pub fn colour_title_bar(_window: &Window, _color: Hsla) {}

pub const LOOP_POINTER: CursorStyle = CursorStyle::IBeamCursorForVerticalLayout;

pub fn draw_loop_pointer() {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicrophoneAccess {
    Unknown,
    Granted,
    Denied,
}

pub const MICROPHONE_DENIED: &str = "Moss may not use the microphone.";

/// Linux has no permission to ask for; opening the input decides.
pub fn microphone() -> MicrophoneAccess {
    MicrophoneAccess::Granted
}

pub fn must_ask_for_microphone() -> bool {
    false
}

pub fn ask_for_microphone(_cx: &App) -> Task<MicrophoneAccess> {
    Task::ready(MicrophoneAccess::Granted)
}

pub struct Awake;

impl Awake {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::TempFolder;

    #[test]
    fn trash_refuses_and_keeps_the_folder() {
        let dir = TempFolder::new("linux-trash");
        let folder = dir.path().join("Gain.clap");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("binary"), b"kept").unwrap();

        let result = trash(&folder);

        assert!(result.is_err());
        assert_eq!(std::fs::read(folder.join("binary")).unwrap(), b"kept");
    }

    #[test]
    fn the_microphone_is_granted_without_asking() {
        assert_eq!(microphone(), MicrophoneAccess::Granted);
        assert!(!must_ask_for_microphone());
    }

    #[gpui::test]
    fn asking_for_the_microphone_answers_granted(cx: &mut gpui::TestAppContext) {
        let answer = cx.update(|cx| ask_for_microphone(cx));
        assert_eq!(
            cx.foreground_executor().block_test(answer),
            MicrophoneAccess::Granted
        );
    }
}
