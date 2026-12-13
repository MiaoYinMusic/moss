//! VST3 plugin hosting: scanning, lifecycle, state and editor windows.
//!
//! # Threads
//!
//! VST3 splits a plugin between two threads, and so does this crate:
//!
//! * [`Plugin`] is the main-thread half. It is `!Send`, so the compiler keeps
//!   it there. Parameters, state and the editor window belong to it.
//! * The [`AudioProcessor`](loindaw_engine::AudioProcessor) returned next to it
//!   travels to the audio thread and comes back to the main thread to be
//!   dropped.
//!
//! The two halves may be dropped in either order. The plugin is deactivated and
//! terminated when the last one is gone.
//!
//! # Plugins are not trusted to behave
//!
//! Loading a plugin runs its static initialisers, which can crash or wait
//! forever for a copy-protection service. [`scan_bundle`] therefore loads every
//! bundle in a child process first. A plugin that passed the scan is loaded
//! into this process by [`Plugin::load`].

mod com;
mod editor;
mod edits;
mod error;
mod factory;
mod info;
mod instance;
mod main_thread;
mod module;
mod plugin;
mod processor;
mod scan;
mod state;
mod strings;
#[cfg(test)]
mod test_plugin;
mod window;

// Shared with the `plugin-probe` binary. Not part of the API.
#[doc(hidden)]
pub mod child;

pub use error::HostError;
pub use info::{PluginInfo, PluginKind};
pub use module::shutdown;
pub use plugin::{AudioConfig, Plugin};
pub use scan::{
    ScanError, default_plugin_dir, find_bundles, run_scan_child_if_requested, scan_bundle,
};
