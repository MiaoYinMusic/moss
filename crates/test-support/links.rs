//! Links for tests that no file is read or changed through one.

use std::path::Path;

/// Makes `link` a link to this file or folder. `false` where people may not make links:
/// Windows wants administrator rights for that, or its developer mode.
#[cfg(unix)]
pub fn symlink(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).unwrap();
    true
}

#[cfg(windows)]
pub fn symlink(target: &Path, link: &Path) -> bool {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    /// `ERROR_PRIVILEGE_NOT_HELD`
    const NOT_ALLOWED: i32 = 1314;
    // Rust makes long names fit for Windows, but not that of a target.
    let long = std::path::PathBuf::from(format!(r"\\?\{}", target.display()));
    let is_long = target.as_os_str().len() >= 260;
    let target = if is_long { &long } else { target };
    let made = match target.is_dir() {
        true => symlink_dir(target, link),
        false => symlink_file(target, link),
    };
    match made {
        Err(error) if error.raw_os_error() == Some(NOT_ALLOWED) => false,
        made => made.map(|()| true).unwrap(),
    }
}
