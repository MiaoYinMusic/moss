//! What an agent, a script or the command search can do in an open project.
//!
//! Every [`Action`] is a piece of data with a name, a description and parameters in
//! the words of musicians. [`Desk::perform`] carries out several of them as one
//! gesture, shared and undone as one edit. Renders are sent alone and polled
//! with [`Desk::job`]. Live parameter requests also go alone. No window is needed. See `ACTIONS.md`.
//!
//! An action names its targets. What somebody has selected reaches it only as
//! [`Pointing`], and only if the request says "selected".

mod actions;
mod desk;
mod jobs;
mod look;
mod names;
mod numbers;
mod others;
mod stage;
mod words;

use std::fmt;

pub use actions::{Action, all, check_tool_arguments, find};
pub use desk::{Desk, Outcome, Request, SharedDesks, Undo};
pub use look::StepNumber;
pub use others::with_sharing;
pub use stage::Pointing;
pub use words::Position;

/// Largest serialized reply that the local MCP helper can receive.
pub const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

/// Why nothing was done, and what to do instead. For the one who sent the request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub text: String,
    /// Kept separate from advice because this is project text.
    pub owner: Option<String>,
    /// Only something that takes time is missing. Ask again after some ticks.
    pub is_early: bool,
}

impl Problem {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            owner: None,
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

impl From<moss_model::EditError> for Problem {
    fn from(error: moss_model::EditError) -> Self {
        let owner = match &error {
            moss_model::EditError::Locked { owner_name, .. } => Some(owner_name.clone()),
            _ => None,
        };
        let mut text = error.to_string();
        if owner.is_some() {
            text = text.replace("choose Take Over", "use take_over");
        }
        Self {
            owner,
            ..Self::new(text)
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
                *value = Value::from(words::tidy(v));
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
