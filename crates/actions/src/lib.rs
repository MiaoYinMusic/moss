//! What an agent, a script or the command search can do in an open project.
//!
//! Every [`Action`] is a piece of data with a name, a description and parameters in
//! the words of musicians. [`ActionRunner::perform`] carries out several of them as one
//! gesture, shared and undone as one edit. Renders are sent alone and polled
//! with [`ActionRunner::job`]. Live parameter requests also go alone. No window is needed.
//! See “Action layer” in `docs/en/development/architecture.md` and `docs/en/agents/actions.md`.
//!
//! An action names its targets. What somebody has selected reaches it only as
//! [`Pointing`], and only if the request says "selected".

mod action_context;
mod action_runner;
mod actions;
mod collaborator_changes;
mod jobs;
mod list_numbers;
mod musical_input;
mod queries;
mod short_ids;

use std::fmt;

use moss_project_model::{Device, EditError, TrackId};
use moss_project_session::{Session, SessionError};

pub use action_context::Pointing;
pub use action_runner::{ActionRunner, Outcome, Request, SharedRunnerState, Undo, Waiting};
pub use actions::{Action, all, check_tool_arguments, find};
pub use collaborator_changes::with_sharing;
pub use musical_input::{Position, position};
pub use queries::{StepNumber, plugin_groups};

/// Largest serialized reply that the local MCP helper can receive.
pub const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

/// One that comes with Moss or is installed, by its name in `read plugins`.
pub fn plugin_named(session: &Session, name: &str) -> Result<Device, Problem> {
    actions::effects::Catalog::named(&session.installed_plugins(), name)
}

/// Why nothing was done, and what to do instead. For the one who sent the request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub text: String,
    /// Kept separate from advice because this is project text.
    pub owner: Option<String>,
    /// The frozen tracks that refuse the edit. See `unfreeze_track`.
    pub frozen: Vec<TrackId>,
    /// Only something that takes time is missing. Ask again after some ticks.
    pub is_early: bool,
}

impl Problem {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            owner: None,
            frozen: Vec::new(),
            is_early: false,
        }
    }

    pub(crate) fn early(text: impl Into<String>) -> Self {
        Self {
            is_early: true,
            ..Self::new(text)
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Problem {}

impl From<EditError> for Problem {
    fn from(error: EditError) -> Self {
        let owner = match &error {
            EditError::Locked { owner_name, .. } => Some(owner_name.clone()),
            _ => None,
        };
        let frozen = match &error {
            EditError::Frozen(tracks) => tracks.iter().map(|(id, _)| *id).collect(),
            _ => Vec::new(),
        };
        let mut text = error.to_string();
        if owner.is_some() {
            text = text.replace("choose Take Over", "use take_over");
        }
        Self {
            owner,
            frozen,
            ..Self::new(text)
        }
    }
}

impl From<SessionError> for Problem {
    fn from(error: SessionError) -> Self {
        match error {
            SessionError::Edit(error) => error.into(),
            error => Self::new(error.to_string()),
        }
    }
}

// A long name can occur hundreds of times in the same answer. Keep the
// full name in the song and use the id to distinguish identical prefixes.
fn tidy_reply(value: &mut serde_json::Value) {
    use serde_json::Value;
    match value {
        Value::Number(n) if n.is_f64() => {
            if let Some(v) = n.as_f64() {
                *value = Value::from(musical_input::tidy(v));
            }
        }
        Value::Array(rows) => rows.iter_mut().for_each(tidy_reply),
        Value::Object(fields) => {
            for (key, v) in fields {
                if key == "exact" {
                    continue;
                }
                if let Value::String(s) = v
                    && matches!(
                        key.as_str(),
                        "name"
                            | "owner"
                            | "belongs_to"
                            | "person"
                            | "author"
                            | "agent"
                            | "vendor"
                            | "file"
                            | "instrument"
                            | "plays"
                    )
                    && let Some((end, _)) = s.char_indices().nth(200)
                {
                    s.truncate(end);
                    s.pop();
                    s.push('…');
                } else {
                    tidy_reply(v);
                }
            }
        }
        _ => {}
    }
}
