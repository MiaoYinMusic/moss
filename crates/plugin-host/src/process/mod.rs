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
pub(crate) mod executable;
mod keys;
mod protocol;
#[cfg_attr(not(target_os = "macos"), path = "realtime_linux.rs")]
mod realtime;
mod remote;
#[cfg_attr(not(target_os = "macos"), path = "server_linux.rs")]
mod server;
#[cfg(target_os = "macos")]
mod settling;
mod shared_memory;
#[cfg(target_os = "macos")]
#[cfg_attr(not(test), expect(dead_code, reason = "the audio thread joins next"))]
mod workgroup;

use std::io;
use std::process::{Child, Command, Stdio};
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

// On macOS UnixStream::pair sets close-on-exec after socketpair returns.
// Don't let a concurrent scan or load inherit either end in between.
#[cfg(target_os = "macos")]
static SPAWNING: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(unix)]
pub(crate) use std::os::unix::net::UnixStream as Socket;

/// Only its methods are used. There is never such a connection, see [`socket_pair`].
#[cfg(windows)]
pub(crate) use std::net::TcpStream as Socket;

/// Every scan and every plug-in process needs this first, so here all of them end.
#[cfg(windows)]
pub(crate) fn socket_pair() -> io::Result<(Socket, Socket)> {
    Err(io::Error::other(
        "plug-ins are not available on Windows yet",
    ))
}

#[cfg(windows)]
pub(crate) fn as_stdio(_: Socket) -> Stdio {
    Stdio::null()
}

#[cfg(unix)]
pub(crate) fn as_stdio(socket: Socket) -> Stdio {
    std::os::fd::OwnedFd::from(socket).into()
}

#[cfg(unix)]
pub(crate) fn socket_pair() -> io::Result<(Socket, Socket)> {
    #[cfg(target_os = "macos")]
    let _guard = SPAWNING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Socket::pair()
}

pub(crate) fn spawn(mut command: Command) -> io::Result<Child> {
    crate::file_limit::prepare(&mut command);
    #[cfg(target_os = "macos")]
    let _guard = SPAWNING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    command.spawn()
}

/// In `main()`: if this is a plugin process, serves the app and never returns.
pub fn run_child_if_requested() {
    if std::env::var_os(VARIABLE).is_some() {
        crate::file_limit::restore();
        server::run();
    }
    executable::remember_version();
}
