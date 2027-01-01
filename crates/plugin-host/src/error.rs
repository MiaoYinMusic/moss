//! Describe plugin failures.

use std::fmt;

use vst3::Steinberg::{kResultOk, tresult};

/// Why a plugin could not be loaded, shown, saved or restored.
#[derive(Debug)]
pub enum HostError {
    /// A main-thread function was called on another thread.
    NotMainThread,
    /// The bundle could not be loaded. Contains the reason macOS gave.
    Load(String),
    /// The plugin returned an error code from a call that must succeed.
    Call {
        function: &'static str,
        result: tresult,
    },
    /// The plugin lacks something this host needs.
    Unsupported(&'static str),
    /// The plugin has no editor for macOS.
    NoEditor,
    /// Saved state is damaged or belongs to another plugin.
    InvalidState(&'static str),
    /// Queued parameter changes still need the processor.
    PendingParameterEdits,
}

impl HostError {
    /// Turns the result of a plugin call that must succeed into a `Result`.
    pub(crate) fn check(function: &'static str, result: tresult) -> Result<(), HostError> {
        if result == kResultOk {
            Ok(())
        } else {
            Err(HostError::Call { function, result })
        }
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostError::NotMainThread => f.write_str("plugins must be used from the main thread"),
            HostError::Load(reason) => write!(f, "the plugin could not be loaded: {reason}"),
            HostError::Call { function, result } => {
                write!(f, "the plugin failed in {function} (code {result})")
            }
            HostError::Unsupported(what) => write!(f, "the plugin has no {what}"),
            HostError::NoEditor => f.write_str("the plugin has no editor"),
            HostError::InvalidState(why) => write!(f, "the saved plugin state is invalid: {why}"),
            HostError::PendingParameterEdits => {
                f.write_str("the plug-in still has pending parameter changes")
            }
        }
    }
}

impl std::error::Error for HostError {}
