//! The project document: tracks, clips and tempo.
//!
//! Two rules keep this ready for a CRDT, undo history and agent editing:
//!
//! * Every entity has a stable [`TrackId`] / [`ClipId`]. Nothing outside this
//!   crate refers to an entity by position.
//! * [`Project::apply`] is the only way to change a project. Each [`Command`]
//!   returns its inverse, which is what undo stores.
//!
//! Musical time is an integer tick count, so replicas can never disagree
//! because of floating-point rounding.

mod command;
pub mod demo;
mod project;
mod time;

pub use command::{Command, ModelError};
pub use project::{Clip, ClipContent, ClipId, Note, Project, Track, TrackId, TrackKind};
pub use time::{BEATS_PER_BAR, Bpm, TICKS_PER_BAR, TICKS_PER_BEAT, Ticks};
