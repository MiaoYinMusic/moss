//! What Windows does with other functions than macOS and Linux.

use std::fs::{self, File};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::wire::invalid;

/// Milliseconds since the computer was started. This counts sleep.
pub fn since_start_ms() -> i64 {
    // SAFETY: the call has no conditions.
    unsafe { GetTickCount64() }.cast_signed()
}

/// The bytes that this user may still write to the disk of a folder.
pub fn available(folder: &Path) -> Option<u64> {
    let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut bytes = 0;
    // SAFETY: the name ends with a zero, `bytes` has room for the answer, and the other two
    // answers may be left out.
    let done = unsafe {
        GetDiskFreeSpaceExW(
            folder.as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (done != 0).then_some(bytes)
}

/// A file to upload, but not through a link. On macOS and Linux nobody can exchange the folder
/// in between. Here only people with special rights can make links.
pub fn open_upload(path: &Path) -> io::Result<File> {
    let file = File::open(path)?;
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
    for place in folder.into_iter().chain([path]) {
        if fs::symlink_metadata(place)?.is_symlink() {
            return Err(invalid(
                "Replace the symbolic link with a regular file to share it.",
            ));
        }
    }
    Ok(file)
}
