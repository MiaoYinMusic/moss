//! Plug-in bundles are not loaded on Linux and Windows yet.

use std::path::Path;

pub fn is_for_another_architecture(_path: &Path) -> bool {
    false
}

pub fn shutdown() {}
