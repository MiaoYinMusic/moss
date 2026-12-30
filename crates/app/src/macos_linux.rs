//! The macOS extras on Linux: the callers stay unchanged, and each extra either
//! does nothing or refuses.

use std::ffi::OsString;

use gpui::{App, CursorStyle, GpuSpecs, Hsla, Task, Window};

/// GPUI starts without a window when the environment names no display server.
const DISPLAY_VARIABLES: [&str; 2] = ["WAYLAND_DISPLAY", "DISPLAY"];

/// Why Moss cannot show a window here, if it cannot.
pub fn display_problem() -> Option<String> {
    display_problem_in(|name| std::env::var_os(name))
}

fn display_problem_in(variable: impl Fn(&str) -> Option<OsString>) -> Option<String> {
    let names_one = DISPLAY_VARIABLES
        .iter()
        .any(|name| variable(name).is_some_and(|value| !value.is_empty()));
    (!names_one).then(|| {
        format!(
            "Moss needs a Wayland or X11 desktop, and none of {} is set.",
            DISPLAY_VARIABLES.join(", ")
        )
    })
}

/// Ends Moss if the first window has no Vulkan GPU to draw with: GPUI would
/// otherwise show nothing, or draw slowly on the CPU.
#[cfg(not(test))]
pub fn require_vulkan_gpu(window: &Window) {
    static CHECKED: std::sync::Once = std::sync::Once::new();
    CHECKED.call_once(|| {
        if let Some(problem) = gpu_problem(window.gpu_specs()) {
            eprintln!("{problem}");
            std::process::exit(1);
        }
    });
}

fn gpu_problem(specs: Option<GpuSpecs>) -> Option<String> {
    const ADVICE: &str = "Install the Vulkan driver for your graphics card.";
    match specs {
        None => Some(format!("Moss found no Vulkan GPU to draw with. {ADVICE}")),
        Some(specs) if specs.is_software_emulated => Some(format!(
            "Moss found no Vulkan GPU, only {} drawing on the CPU. {ADVICE}",
            specs.device_name
        )),
        Some(_) => None,
    }
}

/// Never deletes: removing a plug-in fails until Linux has a trash to move it to. An agent reads
/// the error, too, so it is in English.
pub(crate) fn trash(_path: &std::path::Path) -> Result<(), String> {
    Err(n!("Moving to the Trash is not available on Linux yet.")
        .0
        .into())
}

pub fn hear_keys_that_come_up_under_command() {}

pub fn list_windows_in(_title: &str) {}

pub fn colour_title_bar(_window: &Window, _color: Hsla) {}

/// The desktops of Linux say it over D-Bus, which Moss does not speak yet.
pub fn reduces_motion() -> bool {
    false
}

pub const LOOP_POINTER: CursorStyle = CursorStyle::IBeamCursorForVerticalLayout;

pub fn draw_loop_pointer() {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicrophoneAccess {
    Unknown,
    Granted,
    Denied,
}

/// See the one of the Mac.
pub const MICROPHONE_DENIED: &str = n!("Moss may not use the microphone.").0;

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
    fn a_window_needs_a_vulkan_gpu_that_is_not_emulated() {
        let gpu = |is_software_emulated| GpuSpecs {
            is_software_emulated,
            device_name: "llvmpipe (LLVM 19.1.1, 256 bits)".into(),
            ..GpuSpecs::default()
        };

        let missing = gpu_problem(None).unwrap();
        let emulated = gpu_problem(Some(gpu(true))).unwrap();

        assert!(missing.contains("no Vulkan GPU"), "{missing}");
        assert!(emulated.contains("no Vulkan GPU") && emulated.contains("llvmpipe"));
        assert_eq!(gpu_problem(Some(gpu(false))), None);
    }

    #[test]
    fn any_one_display_variable_is_enough() {
        for name in DISPLAY_VARIABLES {
            let problem = display_problem_in(|asked| (asked == name).then(|| ":0".into()));
            assert_eq!(problem, None, "{name}");
        }
    }

    #[test]
    fn an_inherited_wayland_socket_alone_is_a_problem() {
        let problem = display_problem_in(|asked| (asked == "WAYLAND_SOCKET").then(|| "3".into()));

        assert!(problem.is_some_and(|text| !text.contains("WAYLAND_SOCKET")));
    }

    #[test]
    fn no_display_or_only_empty_ones_is_a_problem_that_names_them() {
        let unset = display_problem_in(|_| None).unwrap();
        let empty = display_problem_in(|_| Some(OsString::new()));

        for name in DISPLAY_VARIABLES {
            assert!(unset.contains(name), "{unset}");
        }
        assert_eq!(empty, Some(unset));
    }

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
