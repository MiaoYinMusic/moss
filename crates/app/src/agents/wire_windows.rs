//! Sockets with a name exist on Windows too, but no owner or mode to ask for. Only this user
//! can open anything in the folder of the socket, so nobody else gets as far as a connection.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use std::time::Duration;

pub use uds_windows::{UnixListener, UnixStream};
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetTokenInformation, OWNER_SECURITY_INFORMATION,
    SECURITY_ATTRIBUTES, SetFileSecurityW, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::{FolderLock, SOCKET};

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

fn done(result: i32) -> io::Result<()> {
    match result {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// The number that Windows has for this user, such as "S-1-5-21-1-2-3-1001".
fn user() -> io::Result<String> {
    let mut token = null_mut();
    // SAFETY: the handle of this process needs no closing, and `token` has room for the other.
    done(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    // A TOKEN_USER, and behind it the number, which has at most 68 bytes. Aligned for both.
    let mut buffer = [0_u64; 16];
    let mut length = 0;
    // SAFETY: the token is open, and the buffer is as long as the call is told.
    let result = done(unsafe {
        let size = size_of_val(&buffer) as u32;
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size,
            &mut length,
        )
    });
    // SAFETY: opened above, and not used after this.
    unsafe { CloseHandle(token) };
    result?;
    let mut text = null_mut();
    // SAFETY: the call above has filled the buffer with a TOKEN_USER that points into it. The
    // text ends with a zero and is freed once, after it has been copied.
    unsafe {
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        done(ConvertSidToStringSidW(user.User.Sid, &mut text))?;
        let length = (0..).take_while(|&i| *text.add(i) != 0).count();
        let copy = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        Ok(copy)
    }
}

/// Makes a folder that only this user can open, and the same goes for all that comes into it.
/// One that is there already becomes like that: it can be a copy, or somebody else's.
pub fn create_private(dir: &Path) -> io::Result<()> {
    // Protected from the rules of the folder around it. Allow full access, also to what is
    // inside, for one user, who owns it.
    let user = user()?;
    let rule = wide(format!("O:{user}D:P(A;OICI;FA;;;{user})").as_ref());
    let name = wide(dir.as_os_str());
    let mut descriptor = null_mut();
    // SAFETY: both texts end with a zero. The descriptor has an owner and a list of rules, and is
    // freed once, after its last use.
    unsafe {
        done(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rule.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ))?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let mut result = done(CreateDirectoryW(name.as_ptr(), &attributes));
        if matches!(&result, Err(e) if e.kind() == io::ErrorKind::AlreadyExists) {
            let parts = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
            result = check(dir, false)
                .and_then(|()| done(SetFileSecurityW(name.as_ptr(), parts, descriptor)));
        }
        LocalFree(descriptor);
        result
    }
}

/// A folder cannot be locked here.
pub fn lock(dir: &Path) -> io::Result<FolderLock> {
    let path = dir.join("lock");
    let lock = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    lock.try_lock()?;
    Ok(FolderLock(lock))
}

pub fn peer(socket: &UnixStream) -> io::Result<()> {
    socket.set_write_timeout(Some(Duration::from_secs(3)))
}

pub fn check(path: &Path, socket: bool) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_symlink() || meta.is_dir() == socket {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub fn inside<T>(folder: &Path, f: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    f(&folder.join(SOCKET))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::TempFolder;

    /// Fails if anybody else may open one of these.
    fn is_only_for_this_user(paths: [&Path; 2], scratch: &Path) {
        for path in paths {
            let rules = icacls(path, &["/save".as_ref(), scratch.as_os_str()]);
            assert!(rules.status.success(), "{rules:?}");
            // In UTF-16, one line with the name and one with the rules.
            let saved = fs::read(scratch).unwrap();
            let units: Vec<_> = (saved.chunks_exact(2))
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            let saved = String::from_utf16_lossy(&units);
            assert_eq!(saved.matches("(A;").count(), 1, "{saved}");
            // The administrator that Windows brings along has a short name there.
            let user = user().unwrap();
            let is_mine = saved.contains(&user) || user.ends_with("-500") && saved.contains(";LA)");
            assert!(is_mine, "{saved}");
        }
    }

    fn icacls(path: &Path, more: &[&OsStr]) -> std::process::Output {
        let mut command = std::process::Command::new("icacls");
        command.arg(path).args(more).output().unwrap()
    }

    #[test]
    fn the_folder_is_only_for_this_user() {
        let folder = TempFolder::new("private");
        let dir = folder.path().join("Agents");
        create_private(&dir).unwrap();
        create_private(&dir).unwrap();
        fs::write(dir.join("mine"), "still for me").unwrap();
        assert_eq!(fs::read(dir.join("mine")).unwrap(), b"still for me");
        is_only_for_this_user([&dir, &dir.join("mine")], &folder.path().join("rules"));
    }

    #[test]
    fn a_folder_that_was_open_to_others_is_private_again() {
        let folder = TempFolder::new("shared");
        let dir = folder.path().join("Agents");
        fs::create_dir(&dir).unwrap();
        // Everyone may do everything there, and with what comes into it.
        let all = icacls(&dir, &["/grant".as_ref(), "*S-1-1-0:(OI)(CI)F".as_ref()]);
        assert!(all.status.success(), "{all:?}");
        let _server = super::super::Server::open(folder.path()).unwrap();
        is_only_for_this_user([&dir, &dir.join("lock")], &folder.path().join("rules"));
    }
}
