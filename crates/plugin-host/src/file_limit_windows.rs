//! Windows has no small limit of open files that a program could raise.

use std::io;
use std::process::Command;

pub fn raise_file_limit() {}

/// Starting a plug-in and saving a project can run into the same limit.
pub fn file_limit_message(error: &io::Error) -> Option<&'static str> {
    /// `ERROR_TOO_MANY_OPEN_FILES`
    const TOO_MANY: i32 = 4;
    (error.raw_os_error() == Some(TOO_MANY))
        .then_some("Too many files are open. Close other apps and try again.")
}

pub(crate) fn prepare(_: &mut Command) {}

pub(crate) fn restore() {}
