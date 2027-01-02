//! Between the open project and the views: turns what the session knows into
//! what a view shows, and what a view says into calls of the session.

pub mod audio;
pub mod controllers;
pub mod devices;
pub mod effects;
pub mod library;
pub mod mixer_history;
pub mod mixing;
pub mod notes;
pub mod people;
pub mod projects;
pub mod samples;
pub mod together;
pub mod wave_synth;

#[cfg(test)]
#[path = "../../../project-session/tests/support.rs"]
pub(crate) mod support;
#[cfg(test)]
#[path = "../../../project-session/tests/support/server.rs"]
pub(crate) mod test_server;
