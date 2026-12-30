//! The macOS extras on Windows: the callers stay unchanged, and each extra either
//! does nothing or refuses.

use gpui::{App, CursorStyle, Hsla, Task, Window};

/// Never deletes: the Recycle Bin can refuse a folder, and then Windows would delete it.
pub(crate) fn trash(_path: &std::path::Path) -> Result<(), String> {
    Err(t!("Moving to the Recycle Bin is not available on Windows yet.").into())
}

pub fn hear_keys_that_come_up_under_command() {}

/// Whether [`trash`] can move it there.
pub(crate) fn can_trash(_path: &std::path::Path) -> bool {
    false
}

pub fn list_windows_in(_title: &str) {}

pub fn colour_title_bar(_window: &Window, _color: Hsla) {}

/// Settings > Accessibility > Visual effects > Animation effects, which is on at first.
pub fn reduces_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut animates = 1_i32;
    // SAFETY: this action writes one BOOL to where the pointer shows, and nothing after a failure.
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut animates).cast(), 0) };
    animates == 0
}

pub const LOOP_POINTER: CursorStyle = CursorStyle::IBeamCursorForVerticalLayout;

pub fn draw_loop_pointer() {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicrophoneAccess {
    Unknown,
    Granted,
    Denied,
}

pub const MICROPHONE_DENIED: &str = "Moss may not use the microphone.";

/// Windows does not ask for each program; opening the input decides.
pub fn microphone() -> MicrophoneAccess {
    MicrophoneAccess::Granted
}

pub fn must_ask_for_microphone() -> bool {
    false
}

pub fn ask_for_microphone(_cx: &App) -> Task<MicrophoneAccess> {
    Task::ready(MicrophoneAccess::Granted)
}

/// Windows does not slow a program down because its window is covered.
pub struct Awake;

impl Awake {
    pub fn new() -> Self {
        Self
    }
}
