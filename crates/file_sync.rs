//! Sync open files without assuming that their disk supports a full flush.

#[cfg(all(test, target_os = "macos"))]
use std::cell::Cell;
use std::fs::File;
use std::io;

/// Use the strongest flush the disk supports. Other writeback errors still fail the sync.
pub(crate) fn sync(file: &File) -> io::Result<()> {
    match full_sync(file) {
        Err(error) if cfg!(target_os = "macos") && error.kind() == io::ErrorKind::Unsupported => {
            flush(file)
        }
        synced => synced,
    }
}

fn full_sync(file: &File) -> io::Result<()> {
    #[cfg(all(test, target_os = "macos"))]
    if let Some(error) = FULL_SYNC_ERROR.take() {
        return Err(error.into());
    }
    file.sync_all()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn flush(file: &File) -> io::Result<()> {
    file.sync_all()
}

/// `File::sync_all` asks for F_FULLFSYNC on macOS. This hands the file to the disk.
#[cfg(target_os = "macos")]
pub(crate) fn flush(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn fsync(file: i32) -> i32;
    }
    loop {
        // SAFETY: The file stays open during the call.
        if unsafe { fsync(file.as_raw_fd()) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
std::thread_local! {
    static FULL_SYNC_ERROR: Cell<Option<io::ErrorKind>> = const { Cell::new(None) };
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn with_full_sync_error<T>(error: io::ErrorKind, write: impl FnOnce() -> T) -> T {
    FULL_SYNC_ERROR.set(Some(error));
    let result = write();
    assert_eq!(FULL_SYNC_ERROR.take(), None);
    result
}
