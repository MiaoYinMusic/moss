//! What Windows does with other functions than macOS and Linux.

use std::fs::{self, File};
use std::io;
use std::net::TcpStream;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawSocket, AsSocket};
use std::path::Path;
use std::time::Duration;

use windows_sys::Win32::Networking::WinSock::{POLLWRNORM, SOCKET_ERROR, WSAPOLLFD, WSAPoll};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::IO::CancelIoEx;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::wire::invalid;

/// Milliseconds since the computer was started. This counts sleep.
pub fn since_start_ms() -> i64 {
    // SAFETY: the call has no conditions.
    unsafe { GetTickCount64() }.cast_signed()
}

/// The bytes that this user may still write to the disk of a folder.
pub fn available(folder: &Path) -> Option<u64> {
    // This is also how Windows takes a name of more than 260 characters.
    let folder = folder.canonicalize().ok()?;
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

/// Whether a socket takes bytes, or has failed, within this time. A write that passes the time
/// limit of its socket does not answer that: its bytes are on the way all the same.
pub fn has_room(socket: &impl AsSocket, wait: Duration) -> io::Result<bool> {
    let mut poll = WSAPOLLFD {
        fd: socket.as_socket().as_raw_socket() as _,
        events: POLLWRNORM,
        revents: 0,
    };
    // SAFETY: `poll` is one entry, and its socket is borrowed until the call returns.
    match unsafe { WSAPoll(&mut poll, 1, wait.as_millis() as i32) } {
        SOCKET_ERROR => Err(io::Error::last_os_error()),
        count => Ok(count != 0),
    }
}

/// Ends the calls that wait on a socket. Here `shutdown` only refuses the next ones.
pub fn wake(socket: &TcpStream) {
    // SAFETY: the socket is borrowed, and without an address this means all of its calls.
    unsafe { CancelIoEx(socket.as_raw_socket() as _, std::ptr::null()) };
}

/// A file to upload, but not through a link. On macOS and Linux nobody can exchange the folder
/// in between. Here somebody can, so this looks at the end whether the open file is the one
/// with this name.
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
    // FILE_FLAG_BACKUP_SEMANTICS and FILE_FLAG_OPEN_REPARSE_POINT, to look at the name itself.
    let mut look = File::options();
    look.access_mode(0).custom_flags(0x0200_0000 | 0x0020_0000);
    let id = |file: &File| -> io::Result<_> {
        let info = winapi_util::file::information(file)?;
        Ok((info.volume_serial_number(), info.file_index()))
    };
    if id(&file)? != id(&look.open(path)?)? {
        return Err(invalid("The file has just been replaced."));
    }
    Ok(file)
}
