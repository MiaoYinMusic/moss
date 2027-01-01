//! Project files may arrive with links already in place. Only replace a name
//! after the complete new contents have been written beside it.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::file_sync;

// O_NOFOLLOW from <fcntl.h>. The model has no libc dependency.
#[cfg(target_os = "macos")]
const NO_FOLLOW: i32 = 0x100;
#[cfg(target_os = "linux")]
const NO_FOLLOW: i32 = 0o400000;

#[cfg(unix)]
pub(crate) fn options() -> OpenOptions {
    let mut options = File::options();
    options.custom_flags(NO_FOLLOW).mode(0o600);
    options
}

/// A new file is as private as its folder, and [`existing`] keeps links out.
#[cfg(windows)]
pub(crate) fn options() -> OpenOptions {
    File::options()
}

#[cfg(unix)]
pub(crate) fn try_lock(file: &File) -> Result<(), TryLockError> {
    file.try_lock()
}

/// Where Windows locks a part of a file, nobody else can read that. `File::try_lock` takes all
/// of it, and then nobody could copy the folder of an open project. This is a byte far
/// behind the end.
#[cfg(windows)]
pub(crate) fn try_lock(file: &File) -> Result<(), TryLockError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{
        LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let mut place = OVERLAPPED::default();
    place.Anonymous.Anonymous.OffsetHigh = 1 << 30;
    let flags = LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY;
    // SAFETY: the file is open, and Windows is done with `place` when the call returns, because
    // nobody has opened the file for overlapped calls.
    if unsafe { LockFileEx(file.as_raw_handle(), flags, 0, 1, 0, &mut place) } != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    Err(match error.raw_os_error() {
        Some(code) if code == ERROR_LOCK_VIOLATION as i32 => TryLockError::WouldBlock,
        _ => TryLockError::Error(error),
    })
}

/// A disk and a number there. A file or folder keeps them when it gets another name.
pub type FileId = (u64, u64);

/// What has this name. Does not follow a link.
#[cfg(unix)]
pub fn id_at(path: &Path) -> io::Result<FileId> {
    path.symlink_metadata().map(|meta| (meta.dev(), meta.ino()))
}

#[cfg(unix)]
pub fn id_of(file: &File) -> io::Result<FileId> {
    file.metadata().map(|meta| (meta.dev(), meta.ino()))
}

/// How many names this file has on its disk.
#[cfg(unix)]
pub fn names_of(file: &File) -> io::Result<u64> {
    file.metadata().map(|meta| meta.nlink())
}

#[cfg(unix)]
pub fn names_at(path: &Path) -> io::Result<u64> {
    path.symlink_metadata().map(|meta| meta.nlink())
}

#[cfg(windows)]
pub fn id_at(path: &Path) -> io::Result<FileId> {
    id_of(&look_at(path)?)
}

#[cfg(windows)]
pub fn id_of(file: &File) -> io::Result<FileId> {
    let info = winapi_util::file::information(file)?;
    Ok((info.volume_serial_number(), info.file_index()))
}

#[cfg(windows)]
pub fn names_of(file: &File) -> io::Result<u64> {
    Ok(winapi_util::file::information(file)?.number_of_links())
}

#[cfg(windows)]
pub fn names_at(path: &Path) -> io::Result<u64> {
    names_of(&look_at(path)?)
}

/// A file, a folder or a link itself, whoever else has it open. It cannot be read.
#[cfg(windows)]
fn look_at(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_FLAG_BACKUP_SEMANTICS and FILE_FLAG_OPEN_REPARSE_POINT from <winbase.h>.
    const FOLDER_TOO: u32 = 0x0200_0000;
    const NO_FOLLOW: u32 = 0x0020_0000;
    let mut options = File::options();
    options.access_mode(0).custom_flags(FOLDER_TOO | NO_FOLLOW);
    options.open(path)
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
    if path.symlink_metadata()?.is_file() && names_at(path)? == 1 {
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
    id_of(file).ok() == id_at(path).ok()
}

/// Opens a file of the project that is there already.
pub(crate) fn existing(path: &Path, options: &OpenOptions) -> io::Result<File> {
    // Windows would follow a link that comes in between. Another save can also have replaced
    // the file, and then this opens the new one.
    for _ in 0..10 {
        check_file(path)?;
        let file = options.open(path)?;
        if !cfg!(windows) || is_at(&file, path) {
            return Ok(file);
        }
    }
    let error = format!("{} is being replaced again and again.", path.display());
    Err(io::Error::other(error))
}

pub fn open(path: &Path) -> io::Result<File> {
    existing(path, options().read(true))
}

pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open(path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
thread_local! {
    /// The disk refuses this thread when it is asked for something the first, second ... time.
    pub(crate) static REFUSED: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn ask() -> io::Result<()> {
    match REFUSED.take() {
        Some(1) => Err(io::Error::other("The disk is broken.")),
        nth => {
            REFUSED.set(nth.map(|nth| nth - 1));
            Ok(())
        }
    }
}

/// Gives the disk all of this file. On a Mac, the disk can still have it in its own cache.
/// A later [`sync_log`] on the same disk flushes that cache where supported.
pub(crate) fn hand_over(file: &File) -> io::Result<()> {
    #[cfg(test)]
    ask()?;
    file_sync::flush(file)
}

/// Sync the log and, on a Mac that supports it, empty the disk's cache after [`hand_over`].
pub(crate) fn sync_log(file: &File) -> io::Result<()> {
    #[cfg(test)]
    ask()?;
    if cfg!(target_os = "macos") {
        file_sync::sync(file)
    } else {
        file.sync_data()
    }
}

/// Sync this file using the strongest flush its disk supports. Windows needs a writing handle.
pub fn sync(path: &Path) -> io::Result<()> {
    file_sync::sync(&existing(path, options().write(true))?)
}

/// The same for the names in a folder. Not on Windows yet, where `File::open` opens no folders:
/// there a power failure can take back a new name of the last seconds.
pub fn sync_folder(path: &Path) -> io::Result<()> {
    if cfg!(windows) {
        return Ok(());
    }
    sync_names(&File::open(path)?)
}

/// The same for a folder that is open.
pub(crate) fn sync_names(folder: &File) -> io::Result<()> {
    #[cfg(test)]
    ask()?;
    file_sync::sync(folder)
}

/// Not every kind of disk can do this for a folder. That is no error of the disk.
pub fn if_possible(synced: io::Result<()>) -> io::Result<()> {
    synced.or_else(|error| match error.kind() {
        io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported => Ok(()),
        _ => Err(error),
    })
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
            let file = existing(path, options().append(true))?;
            if names_of(&file)? != 1 {
                return Err(io::Error::other(
                    "Replace the linked file with a private copy.",
                ));
            }
            Ok(file)
        }
    }
}

#[cfg(test)]
#[path = "../../test-support/links.rs"]
pub(crate) mod links;

#[test]
fn append_refuses_symbolic_and_hard_links() {
    let folder = std::env::temp_dir().join(ulid::Ulid::generate().to_string());
    fs::create_dir(&folder).unwrap();
    let log = folder.join("log");
    let link = folder.join("alias");
    append(&log).unwrap().write_all(b"one").unwrap();
    append(&log).unwrap().write_all(b"two").unwrap();
    if links::symlink(&log, &link) {
        assert!(append(&link).is_err());
        fs::remove_file(&link).unwrap();
    }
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
    copy_and(from, to, |_| Ok(()))
}

/// The same, but the copy gets its name only after the disk was [given](hand_over) its contents.
/// Later, a virus scanner on Windows could have the file open, and refuse that for a moment.
pub(crate) fn copy_to_disk(from: &Path, to: &Path) -> io::Result<()> {
    copy_and(from, to, hand_over)
}

fn copy_and(from: &Path, to: &Path, then: Then) -> io::Result<()> {
    if let Err(error) = check_file(to)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error);
    }
    copy_via(open(from)?, temporary(to), to, then)
}

/// How many files wait for the disk at the same time. The system writes them down together, which
/// is several times faster than one after the other. On a Mac, none has to wait.
const AT_ONCE: usize = if cfg!(target_os = "macos") { 1 } else { 16 };

/// The same for many files, each with its new place.
pub(crate) fn copy_all(files: &[(PathBuf, PathBuf)]) -> io::Result<()> {
    let threads = files.len().min(AT_ONCE);
    #[cfg(test)]
    let threads = if REFUSED.get().is_some() { 1 } else { threads };
    let next = AtomicUsize::new(0);
    let copy = || -> io::Result<()> {
        while let Some((from, to)) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
            // The others need not go on then.
            copy_to_disk(from, to).inspect_err(|_| next.store(files.len(), Ordering::Relaxed))?;
        }
        Ok(())
    };
    std::thread::scope(|scope| {
        // If the system has no more of them, those that are there copy all of it.
        let begin = |_| std::thread::Builder::new().spawn_scoped(scope, copy).ok();
        let others: Vec<_> = (1..threads).map_while(begin).collect();
        let copied = copy();
        let others = others.into_iter().map(|it| it.join().expect("no panic"));
        others.fold(copied, io::Result::and)
    })
}

/// What is done with a copy before it gets its name.
type Then = fn(&File) -> io::Result<()>;

/// Copies those of these files that are there. Their names begin with their hash. The disk gets
/// all of them, and has them after the next flush of a log there.
pub(crate) fn copy_named(
    from: &Path,
    to: &Path,
    wanted: &BTreeSet<crate::FileHash>,
) -> io::Result<()> {
    let files: Vec<_> = named_files(from, wanted)?
        .into_iter()
        .map(|file| (from.join(&file), to.join(&file)))
        .collect();
    copy_all(&files)?;
    if_possible(sync_folder(to))
}

pub(crate) fn named_files(
    from: &Path,
    wanted: &BTreeSet<crate::FileHash>,
) -> io::Result<Vec<OsString>> {
    check_directory(from)?;
    let mut files = Vec::new();
    for file in fs::read_dir(from)? {
        let file = file?;
        let name = file.file_name();
        let hash = name
            .to_str()
            .and_then(|name| name.split('.').next()?.parse().ok());
        if hash.is_some_and(|hash| wanted.contains(&hash)) {
            files.push(name);
        }
    }
    Ok(files)
}

/// Gives a folder another name. Windows refuses that while somebody has a file in it open.
pub fn rename_folder(from: &Path, to: &Path) -> io::Result<()> {
    // The same folder can get other upper and lower case.
    let is_free = || id_at(to).map_or(true, |id| id_at(from).is_ok_and(|from| from == id));
    rename(from, to, is_free)
}

/// Puts a finished file in the place of another, or where there is none. Windows refuses that
/// while somebody has one of the two open who does not allow it.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    rename(from, to, || true)
}

/// Windows gets a second to do it: a virus scanner looks at a file only for a moment, and so does
/// another save that looks for leftovers.
fn rename(from: &Path, to: &Path, can_work: impl Fn() -> bool) -> io::Result<()> {
    // ERROR_ACCESS_DENIED and ERROR_SHARING_VIOLATION
    let is_open = |error: &io::Error| cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32));
    let until = Instant::now() + Duration::from_secs(1);
    loop {
        match fs::rename(from, to) {
            Err(error) if is_open(&error) && can_work() && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
}

/// A project that [`exchange`] has put aside. A ULID follows, which has the time in it, then a
/// hyphen and the name.
pub(crate) const ASIDE: &str = ".moss-aside-";

/// Each of two folders gets the name of the other, so that there is never none of a name.
/// Where the disk cannot do that, there is none for a moment. If Moss ends in this moment,
/// `bring_back` in `template.rs` finds the old one.
pub(crate) fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if exchange_names(a, b).is_ok() {
        return Ok(());
    }
    let mut aside = OsString::from(format!("{ASIDE}{}-", ulid::Ulid::generate()));
    aside.push(b.file_name().unwrap_or_default());
    let aside = b.with_file_name(aside);
    rename_folder(b, &aside)?;
    if let Err(error) = rename_folder(a, b) {
        rename_folder(&aside, b)?;
        return Err(error);
    }
    // The new one is there, and that counts. `bring_back` deletes what is left.
    let _ = rename_folder(&aside, a);
    Ok(())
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

fn copy_via(mut source: File, temp: PathBuf, to: &Path, then: Then) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if clone_new(&source, &temp).is_ok() {
        use std::os::unix::fs::PermissionsExt;
        // A clone inherits the original permissions. Keep project copies private.
        let mode = fs::Permissions::from_mode(0o600);
        let result = open(&temp).and_then(|file| {
            file.set_permissions(mode)?;
            then(&file)
        });
        return finish(temp, to, result);
    }
    // Other volumes may not support cloning. Still never open an existing name.
    let mut file = create_new(&temp)?;
    let written = io::copy(&mut source, &mut file).and_then(|_| then(&file));
    finish(temp, to, written)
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
    let result = written.and_then(|()| replace(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[test]
fn a_folder_gets_its_name_although_somebody_looks_into_it() {
    let folder = std::env::temp_dir().join(ulid::Ulid::generate().to_string());
    let [old, new] = ["old", "new"].map(|name| folder.join(name));
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("log"), b"song").unwrap();
    let reader = File::open(old.join("log")).unwrap();
    if cfg!(windows) {
        assert!(fs::rename(&old, &new).is_err());
        let start = Instant::now();
        assert!(rename_folder(&old, &new).is_err());
        assert!(start.elapsed() < Duration::from_secs(5));
    }
    let reader = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        drop(reader);
    });
    rename_folder(&old, &new).unwrap();
    assert_eq!(fs::read(new.join("log")).unwrap(), b"song");
    reader.join().unwrap();
    // It never waits for a name that somebody else has.
    fs::create_dir(&old).unwrap();
    fs::write(old.join("log"), b"other").unwrap();
    assert!(rename_folder(&old, &new).is_err());
    assert_eq!(fs::read(new.join("log")).unwrap(), b"song");
    fs::remove_dir_all(folder).unwrap();
}

/// As some virus scanners and backups do it: others may read the file, and nobody may replace it.
#[cfg(windows)]
#[test]
fn a_file_is_replaced_although_somebody_holds_it_for_a_moment() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = std::env::temp_dir().join(ulid::Ulid::generate().to_string());
    fs::create_dir(&folder).unwrap();
    let path = folder.join("local");
    write(&path, "old").unwrap();
    let holder = File::options()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    let start = Instant::now();
    assert!(write(&path, "never").is_err());
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(read(&path).unwrap(), b"old");
    let holder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        drop(holder);
    });
    let written = write(&path, "new");
    holder.join().unwrap();
    written.unwrap();
    assert_eq!(read(&path).unwrap(), b"new");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    fs::remove_dir_all(folder).unwrap();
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
    if links::symlink(&target, &temp) {
        assert!(copy_via(open(&source).unwrap(), temp.clone(), &dest, |_| Ok(())).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"unchanged");
        // Windows may write the target of a link in another way.
        assert!(temp.is_symlink());
        let [link, target] = [&temp, &target].map(|path| path.canonicalize().unwrap());
        assert_eq!(link, target);
        assert!(!dest.exists());
    }
    fs::remove_dir_all(folder).unwrap();
}

#[cfg(unix)]
#[test]
fn a_disk_that_cannot_sync_folders_has_not_refused() {
    #[cfg(target_os = "linux")]
    {
        // The system makes these up, and at least one of them has nothing to sync.
        let synced = ["/dev", "/proc"].map(|folder| sync_folder(Path::new(folder)));
        let strange: Vec<_> = synced
            .into_iter()
            .filter(|it| {
                it.as_ref()
                    .is_err_and(|error| error.kind() != io::ErrorKind::NotFound)
            })
            .collect();
        assert!(!strange.is_empty());
        strange.into_iter().for_each(|it| if_possible(it).unwrap());
    }
    #[cfg(target_os = "macos")]
    {
        use io::ErrorKind::{InvalidInput, StorageFull};

        // Ordinary sync can now succeed on /dev. Simulate a directory that still refuses sync.
        let sync =
            |error| file_sync::with_full_sync_error(error, || sync_folder(Path::new("/dev")));
        let refused = sync(InvalidInput);
        assert_eq!(refused.as_ref().unwrap_err().kind(), InvalidInput);
        if_possible(refused).unwrap();
        assert_eq!(
            if_possible(sync(StorageFull)).unwrap_err().kind(),
            StorageFull
        );
    }
}

#[test]
fn many_files_are_copied_or_the_first_error_is_told() {
    let folder = std::env::temp_dir().join(format!("moss-many-files-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(folder.join("from")).unwrap();
    fs::create_dir(folder.join("to")).unwrap();
    let place = |nth: usize| ["from", "to"].map(|it| folder.join(it).join(nth.to_string()));
    let files = (0..100).map(|nth| {
        let [from, to] = place(nth);
        fs::write(&from, nth.to_string()).unwrap();
        (from, to)
    });
    let files: Vec<_> = files.collect();
    copy_all(&files).unwrap();
    copy_all(&[]).unwrap();
    for (nth, (_, to)) in files.iter().enumerate() {
        assert_eq!(fs::read_to_string(to).unwrap(), nth.to_string());
    }
    for missing in [0, 57, 99] {
        fs::rename(&files[missing].0, folder.join("away")).unwrap();
        let error = copy_all(&files).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound, "{missing}");
        fs::rename(folder.join("away"), &files[missing].0).unwrap();
    }
    fs::remove_dir_all(&folder).unwrap();
}

/// As with a folder of another computer. The system makes this one up, and nothing flushes it.
#[cfg(target_os = "macos")]
#[test]
fn a_disk_without_a_full_flush_is_asked_in_another_way() {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    let folder = File::open("/dev").unwrap();
    let error = folder.sync_all().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    sync_log(&folder).unwrap();
    sync_names(&folder).unwrap();
    let (socket, _peer) = UnixStream::pair().unwrap();
    let socket = File::from(OwnedFd::from(socket));
    let synced = file_sync::with_full_sync_error(io::ErrorKind::Unsupported, || sync_log(&socket));
    assert!(synced.unwrap_err().raw_os_error().is_some());
}
