//! Between the open project and the views: turns what the session knows into
//! what a view shows, and what a view says into calls of the session.

pub(crate) mod agents;
pub mod audio;
pub mod controllers;
pub mod devices;
pub mod effects;
pub mod library;
pub mod mixing;
pub mod notes;
pub mod people;
pub(crate) mod plugins;
pub mod projects;

#[cfg(test)]
#[path = "../../../session/tests/support.rs"]
pub(crate) mod support;
