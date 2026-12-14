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
mod stage;
mod words;

use std::fmt;

pub use actions::{Action, all, find};
pub use desk::{Desk, Outcome, Request};
pub use stage::Pointing;
pub use words::Position;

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
        Self::new(error.to_string())
    }
}
