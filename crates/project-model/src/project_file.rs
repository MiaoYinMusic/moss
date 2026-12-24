//! Project files may arrive with links already in place. Only replace a name
//! after the complete new contents have been written beside it.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

// O_NOFOLLOW from <fcntl.h>. The model has no libc dependency.
#[cfg(target_os = "macos")]
const NO_FOLLOW: i32 = 0x100;
#[cfg(target_os = "linux")]
const NO_FOLLOW: i32 = 0o400000;

pub(crate) fn options() -> OpenOptions {
    let mut options = File::options();
    options.custom_flags(NO_FOLLOW).mode(0o600);
    options
}

/// Create one child of a known directory, or verify that it is a directory.
pub fn directory(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => check_directory(path),
        result => result,
    }
}

pub fn check_directory(path: &Path) -> io::Result<()> {
    if path.symlink_metadata()?.is_dir() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Replace {} with a real folder before reopening the project.",
            path.display()
        )))
    }
}

/// In particular, never repair or append to a log with another name outside
/// the project. Reject special files before opening them, as a FIFO could block.
pub(crate) fn check_file(path: &Path) -> io::Result<()> {
    let meta = path.symlink_metadata()?;
    if meta.is_file() && meta.nlink() == 1 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Replace {} with a regular file before reopening the project.",
            path.display()
        )))
    }
}

/// Whether this open file is still the one with this name.
pub(crate) fn is_at(file: &File, path: &Path) -> bool {
    let id = |meta: io::Result<fs::Metadata>| meta.map(|it| (it.dev(), it.ino())).ok();
    id(file.metadata()) == id(path.symlink_metadata())
}

pub fn open(path: &Path) -> io::Result<File> {
    check_file(path)?;
    options().read(true).open(path)
}

pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open(path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// An exclusively owned scratch file or a new append-only journal.
pub fn create_new(path: &Path) -> io::Result<File> {
    options().write(true).create_new(true).open(path)
}

/// Append to a private journal without following a link or changing a shared inode.
pub fn append(path: &Path) -> io::Result<File> {
    match check_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => create_new(path),
        Err(error) => Err(error),
        Ok(()) => {
            let file = options().append(true).open(path)?;
            if file.metadata()?.nlink() != 1 {
                return Err(io::Error::other(
                    "Replace the linked file with a private copy.",
                ));
            }
            Ok(file)
        }
    }
}

#[test]
fn append_refuses_symbolic_and_hard_links() {
    let folder = std::env::temp_dir().join(ulid::Ulid::generate().to_string());
    fs::create_dir(&folder).unwrap();
    let log = folder.join("log");
    let link = folder.join("alias");
    append(&log).unwrap().write_all(b"one").unwrap();
    append(&log).unwrap().write_all(b"two").unwrap();
    std::os::unix::fs::symlink(&log, &link).unwrap();
    assert!(append(&link).is_err());
    fs::remove_file(&link).unwrap();
    fs::hard_link(&log, &link).unwrap();
    assert!(append(&log).is_err());
    assert_eq!(fs::read(&log).unwrap(), b"onetwo");
    fs::remove_dir_all(folder).unwrap();
}

pub fn write(path: &Path, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    let temp = temporary(path);
    let mut file = create_new(&temp)?;
    finish(temp, path, file.write_all(bytes.as_ref()))
}

/// A regular scratch file may already be reserved by the importer.
pub fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if let Err(error) = check_file(to)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error);
    }
    copy_via(open(from)?, temporary(to), to)
}

/// Copies those of these files that are there. Their names begin with their hash.
pub(crate) fn copy_named(
    from: &Path,
    to: &Path,
    wanted: &BTreeSet<crate::FileHash>,
) -> io::Result<()> {
    check_directory(from)?;
    for file in fs::read_dir(from)? {
        let file = file?;
        let name = file.file_name();
        let hash = name
            .to_str()
            .and_then(|name| name.split('.').next()?.parse().ok());
        if hash.is_some_and(|hash| wanted.contains(&hash)) {
            copy(&file.path(), &to.join(name))?;
        }
    }
    Ok(())
}

/// Each of two folders gets the name of the other, so that there is never none of a name.
/// Where the disk cannot do that, there is none for a moment.
pub(crate) fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if exchange_names(a, b).is_ok() {
        return Ok(());
    }
    let aside = temporary(b);
    fs::rename(b, &aside)?;
    if let Err(error) = fs::rename(a, b) {
        fs::rename(&aside, b)?;
        return Err(error);
    }
    fs::rename(aside, a)
}

#[cfg(target_os = "macos")]
fn exchange_names(a: &Path, b: &Path) -> io::Result<()> {
    use std::ffi::{CString, c_char};
    use std::os::unix::ffi::OsStrExt;

    const RENAME_SWAP: u32 = 2;
    unsafe extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: u32) -> i32;
    }
    let [a, b] = [a, b].map(|path| CString::new(path.as_os_str().as_bytes()));
    let (a, b) = (a?, b?);
    // SAFETY: Both NUL-terminated paths live through the call.
    match unsafe { renamex_np(a.as_ptr(), b.as_ptr(), RENAME_SWAP) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

fn copy_via(mut source: File, temp: PathBuf, to: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if clone_new(&source, &temp).is_ok() {
        use std::os::unix::fs::PermissionsExt;
        // A clone inherits the original permissions. Keep project copies private.
        let mode = fs::Permissions::from_mode(0o600);
        let result = open(&temp).and_then(|file| file.set_permissions(mode));
        return finish(temp, to, result);
    }
    // Other volumes may not support cloning. Still never open an existing name.
    let mut file = create_new(&temp)?;
    finish(temp, to, io::copy(&mut source, &mut file).map(|_| ()))
}

/// Clone the already opened source. Unlike fs::copy, this never falls back
/// to truncating an existing destination if the clone fails.
#[cfg(target_os = "macos")]
fn clone_new(source: &File, temp: &Path) -> io::Result<()> {
    use std::ffi::{CString, c_char};
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;

    const AT_FDCWD: i32 = -2;
    const CLONE_NOOWNERCOPY: u32 = 2;
    unsafe extern "C" {
        fn fclonefileat(src: i32, dir: i32, path: *const c_char, flags: u32) -> i32;
    }
    let name = CString::new(temp.as_os_str().as_bytes())?;
    // SAFETY: The open source and NUL-terminated path live through the call.
    let rc = unsafe {
        fclonefileat(
            source.as_raw_fd(),
            AT_FDCWD,
            name.as_ptr(),
            CLONE_NOOWNERCOPY,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn temporary(path: &Path) -> PathBuf {
    path.with_file_name(format!(".moss-{}.tmp", ulid::Ulid::generate()))
}

fn finish(temp: PathBuf, path: &Path, written: io::Result<()>) -> io::Result<()> {
    let result = written.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[test]
fn copying_never_writes_through_a_link_at_the_temporary_name() {
    let folder = std::env::temp_dir().join(ulid::Ulid::generate().to_string());
    fs::create_dir(&folder).unwrap();
    let source = folder.join("recording");
    let target = folder.join("private");
    let temp = folder.join("waiting");
    let dest = folder.join("copy");
    fs::write(&source, b"music").unwrap();
    fs::write(&target, b"unchanged").unwrap();
    std::os::unix::fs::symlink(&target, &temp).unwrap();
    assert!(copy_via(open(&source).unwrap(), temp.clone(), &dest).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"unchanged");
    assert_eq!(fs::read_link(&temp).unwrap(), target);
    assert!(!dest.exists());
    fs::remove_dir_all(folder).unwrap();
}
