//! VST3, CLAP and Audio Unit hosting: scanning, lifecycle, state and editor windows.
//!
//! # Plugins are not trusted to behave
//!
//! Plugins crash, hang, and wait forever for a copy-protection service. So no
//! plugin code ever runs in the app:
//!
//! * [`scan_bundle`] lists the plugins in a bundle from a child process.
//! * [`PluginProcess`] is a loaded plugin in a child process. See the module
//!   `process` for how the app talks to it.
//!
//! Both start this same program again, so every program that uses them must begin
//! with [`run_child_if_requested`].
//!
//! # Inside a plugin process
//!
//! VST3 splits a plugin between two threads, and so does this crate. `Plugin` is
//! the main-thread half: parameters, state and the editor window. It is `!Send`,
//! so the compiler keeps it there. `Processor` travels to the audio thread and
//! comes back to the main thread to be dropped. The plugin is deactivated and
//! terminated when the last of the two is gone.

#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]

#[cfg(target_os = "macos")]
mod audio_units;
mod plugin_check;
pub use plugin_check::{Check, CheckedParameter, check, check_until_cancelled};
#[cfg(target_os = "macos")]
mod clap;
#[cfg(target_os = "macos")]
pub use audio_units::registry::audio_units;
#[cfg(not(target_os = "macos"))]
pub use library::registry::audio_units;
#[cfg(target_os = "macos")]
mod editor_window;
mod error;
#[cfg_attr(windows, path = "file_limit_windows.rs")]
mod file_limit;
pub use file_limit::{file_limit_message, raise_file_limit};
#[cfg(target_os = "macos")]
mod hosted;
mod library;
mod main_thread;
mod midi;
mod parameters;
mod plugin_info;
mod process;
mod sent_notes;
mod state;
mod vst3;

use error::HostError;

pub use library::scan::{
    ScanError, default_plugin_dir, find_bundles, scan_build, scan_build_until_cancelled,
    scan_bundle,
};
pub use library::{Bundle, BundleState, PluginLibrary, ScanProgress, default_plugin_dirs};
pub use parameters::gestures::{ParameterEdit, TimedEdit};
pub use parameters::{MAX_PARAMETERS, ParameterInfo};
pub use plugin_info::{AudioConfig, Format, PluginId, PluginInfo, PluginKind};
pub use process::{
    Health, KeyPress, MAX_STATE, PluginError, PluginProcess, RetiredPlugin, Timing, make_realtime,
    wait_for,
};

/// Loads a plug-in into this process, which it can take down. Moss never does that. The
/// tool behind `scripts/bench-tracks.sh` does, to see what processes of their own cost. The
/// plug-in stays until the end.
#[cfg(target_os = "macos")]
#[doc(hidden)]
pub fn load_unprotected(
    info: &PluginInfo,
    config: AudioConfig,
) -> Result<Box<dyn moss_audio_engine::AudioProcessor>, String> {
    let (plugin, processor) =
        hosted::load(info, config, false, false, 0).map_err(|error| error.to_string())?;
    std::mem::forget(plugin);
    Ok(processor)
}

/// Must be the first call in `main()` of every program that scans or loads
/// plugins.
///
/// If this process was started to do one of these, it does that and never returns.
/// Otherwise it returns immediately.
pub fn run_child_if_requested() {
    library::scan::run_child_if_requested();
    process::run_child_if_requested();
}
