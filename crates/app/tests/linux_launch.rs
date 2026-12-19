//! The program itself, started the way a terminal on a Linux desktop starts it.
#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::process::{Command, Output};

const DISPLAY_VARIABLES: [&str; 2] = ["WAYLAND_DISPLAY", "DISPLAY"];

fn moss_without_a_display(args: &[&std::ffi::OsStr]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_moss"));
    for name in DISPLAY_VARIABLES {
        command.env_remove(name);
    }
    // GPUI picks no display from an inherited socket alone.
    command.env("WAYLAND_SOCKET", "3");
    command.args(args).output().expect("moss starts")
}

/// A folder that is gone again when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("moss-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn without_a_display_moss_says_so_and_creates_no_profile() {
    let scratch = Scratch::new("no-display");
    let profile = scratch.0.join("profile");

    let output = moss_without_a_display(&["--profile".as_ref(), profile.as_os_str()]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{:?}", output.status);
    assert!(
        stderr.contains("needs a Wayland or X11 desktop"),
        "{stderr}"
    );
    for name in DISPLAY_VARIABLES {
        assert!(stderr.contains(name), "{stderr}");
    }
    assert!(!profile.exists());
}

#[test]
fn the_version_needs_no_display_and_names_the_build_and_the_system() {
    let output = moss_without_a_display(&["--version".as_ref()]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<_> = stdout.lines().collect();
    assert!(output.status.success(), "{:?}", output.status);
    assert_eq!(lines.len(), 2, "{stdout}");
    let commit = option_env!("MOSS_COMMIT").unwrap_or("unknown");
    assert_eq!(
        lines[0],
        format!("Moss {} ({commit})", env!("CARGO_PKG_VERSION"))
    );
    assert!(!lines[1].trim().is_empty(), "{stdout}");
}
