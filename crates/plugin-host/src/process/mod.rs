//! Runs every plugin in a process of its own.
//!
//! ```text
//!  app                                     plugin process
//!  ───                                     ──────────────
//!  main thread     PluginProcess ─ socket ─► main thread   Plugin, editor window
//!  audio thread  RemoteProcessor ─ shared ─► audio thread  Processor
//!                                  memory
//! ```
//!
//! * Requests such as "save your state" go through a socket, and their replies
//!   are futures. So a plugin that hangs never blocks the app.
//! * Audio goes through shared memory. The app's audio thread wakes the plugin's
//!   and waits for it within the same callback, which adds no latency. It gives
//!   up at the callback's deadline and then plays silence for that block.
//!
//! The plugin process is this same program, started with [`VARIABLE`] set. It
//! ends when the app closes the socket, or is gone.

#[cfg(test)]
#[path = "../../../test-support/timing.rs"]
mod timing;

mod client;
mod executable;
mod keys;
mod protocol;
#[cfg_attr(target_os = "linux", path = "realtime_linux.rs")]
mod realtime;
mod remote;
#[cfg_attr(target_os = "linux", path = "server_linux.rs")]
mod server;
#[cfg(target_os = "macos")]
mod settling;
mod shared_memory;

use std::time::Duration;

pub use client::{Health, PluginError, PluginProcess, RetiredPlugin, wait_for};
pub use keys::KeyPress;
pub(crate) use keys::KeyQueue;
pub use realtime::make_realtime;
pub(crate) use remote::MissedNotes;
pub use remote::Timing;
#[cfg(target_os = "macos")]
pub(crate) use shared_memory::note_ports;

/// Set only for plugin processes.
const VARIABLE: &str = "MOSS_PLUGIN_PROCESS";

/// How long a plugin process may take to close its plugin before it ends itself.
const CLOSING_TIME: Duration = Duration::from_secs(5);

/// In `main()`: if this is a plugin process, serves the app and never returns.
pub fn run_child_if_requested() {
    if std::env::var_os(VARIABLE).is_some() {
        server::run();
    }
    executable::remember_version();
}
