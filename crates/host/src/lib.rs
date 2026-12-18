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

mod au;
mod check;
mod child;
pub use check::{Check, CheckedParameter, check, check_until_cancelled};
mod clap;
pub use au::registry::audio_units;
mod com;
mod editor;
mod edits;
mod error;
mod factory;
mod gestures;
mod hosted;
mod info;
mod instance;
mod library;
mod main_thread;
mod midi;
mod module;
mod parameters;
mod playback;
mod plugin;
mod process;
mod processor;
mod scan;
mod state;
mod strings;
#[cfg(test)]
mod test_plugin;
mod window;

use error::HostError;

pub use gestures::{ParameterEdit, TimedEdit};
pub use info::{AudioConfig, Format, PluginId, PluginInfo, PluginKind};
pub use library::{Bundle, BundleState, PluginLibrary, ScanProgress, default_plugin_dirs};
pub use parameters::{MAX_PARAMETERS, ParameterInfo};
pub use process::{
    Health, KeyPress, PluginError, PluginProcess, RetiredPlugin, Timing, make_realtime, wait_for,
};
pub use scan::{
    ScanError, default_plugin_dir, find_bundles, scan_build, scan_build_until_cancelled,
    scan_bundle,
};

/// Must be the first call in `main()` of every program that scans or loads
/// plugins.
///
/// If this process was started to do one of these, it does that and never returns.
/// Otherwise it returns immediately.
pub fn run_child_if_requested() {
    scan::run_child_if_requested();
    process::run_child_if_requested();
}
