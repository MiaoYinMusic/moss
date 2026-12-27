//! A directory swap publishes the record and executable together.
use super::{Home, Record};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[cfg(target_os = "macos")]
fn path_string(path: &Path) -> io::Result<std::ffi::CString> {
    std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).map_err(io::Error::other)
}

#[cfg(not(target_os = "macos"))]
fn unavailable() -> io::Error {
    io::Error::other(match cfg!(windows) {
        true => "Plug-ins are not available on Windows yet.",
        false => "Plug-ins are not available on Linux yet.",
    })
}

#[cfg(not(target_os = "macos"))]
fn attributes(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(unavailable())
}

#[cfg(unix)]
use std::os::unix::fs::symlink;

#[cfg(windows)]
fn symlink(_from: PathBuf, _to: &Path) -> io::Result<()> {
    Err(unavailable())
}

#[cfg(target_os = "macos")]
fn attributes(from: &Path, to: &Path) -> io::Result<()> {
    let (a, b) = (path_string(from)?, path_string(to)?);
    // SAFETY: both paths are terminated, null requests temporary copy state.
    if unsafe {
        libc::copyfile(
            a.as_ptr(),
            b.as_ptr(),
            std::ptr::null_mut(),
            libc::COPYFILE_XATTR | libc::COPYFILE_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // copyfile keeps the flags but can discard the timestamp and agent.
    let key = c"com.apple.quarantine";
    let mut bytes = [0u8; 65536];
    // SAFETY: both strings are terminated and the buffer has the given length.
    let n = unsafe {
        libc::getxattr(
            a.as_ptr(),
            key.as_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    if n < 0 {
        let e = io::Error::last_os_error();
        return match e.raw_os_error() {
            Some(libc::ENOATTR | libc::ENOTSUP) => Ok(()),
            _ => Err(e),
        };
    }
    // SAFETY: getxattr wrote n bytes above. Neither operation follows links.
    if unsafe {
        libc::setxattr(
            b.as_ptr(),
            key.as_ptr(),
            bytes.as_ptr().cast(),
            n as usize,
            0,
            libc::XATTR_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn source(path: &Path, home: &Path) -> io::Result<PathBuf> {
    let bad = || {
        io::Error::other(
            "Give an absolute path to a .clap, .vst3 or .component folder outside the Moss profile.",
        )
    };
    if !path.is_absolute()
        || path
            .to_string_lossy()
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        || !path.symlink_metadata()?.is_dir()
    {
        return Err(bad());
    }
    let path = path.canonicalize()?;
    let profile = home.parent().ok_or_else(bad)?.canonicalize()?;
    if path.starts_with(&profile)
        || profile.starts_with(&path)
        || !matches!(
            path.extension()
                .and_then(|s| s.to_str())
                .map(str::to_lowercase)
                .as_deref(),
            Some("clap" | "vst3" | "component")
        )
    {
        return Err(bad());
    }
    Ok(path)
}

const SIZE: u64 = 500_000_000;
const COUNT: usize = 20_000;

// Hash sorted relative names with lengths and entry types, including empty folders.
pub(super) fn bundle(
    root: &Path,
    copy: Option<&Path>,
    cancelled: &AtomicBool,
) -> io::Result<[u8; 32]> {
    let running = || {
        if cancelled.load(Ordering::Relaxed) {
            Err(io::Error::other("Cancelled"))
        } else {
            Ok(())
        }
    };
    let mut todo = vec![PathBuf::new()];
    let mut count = 0;
    let mut left = SIZE;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 65536];
    let large = || io::Error::other(n!("Keep the bundle below 500 MB and 20,000 entries.").0);
    let escape = || io::Error::other(n!("Keep every link and file inside the bundle.").0);
    while let Some(rel) = todo.pop() {
        running()?;
        let from = root.join(&rel);
        let to = copy.map(|dir| dir.join(&rel));
        let meta = from.symlink_metadata()?;
        let name = rel.as_os_str().as_encoded_bytes();
        hash.update(name.len().to_le_bytes());
        hash.update(name);
        if meta.is_symlink() {
            if rel.as_os_str().is_empty() {
                return Err(escape());
            }
            let target = from.canonicalize()?;
            let inside = target.strip_prefix(root).map_err(|_| escape())?;
            let link = fs::read_link(&from)?;
            let link = if link.is_absolute() {
                let mut path = PathBuf::new();
                for _ in rel.parent().unwrap().components() {
                    path.push("..")
                }
                path.join(inside)
            } else {
                link
            };
            let bytes = link.as_os_str().as_encoded_bytes();
            hash.update(b"link");
            hash.update(bytes.len().to_le_bytes());
            hash.update(bytes);
            if let Some(to) = &to {
                symlink(link, to)?
            }
        } else if meta.is_dir() {
            if from.canonicalize()? != from {
                return Err(escape());
            }
            if let Some(to) = &to {
                fs::create_dir(to)?
            }
            hash.update(b"dir");
            let first = todo.len();
            for item in fs::read_dir(&from)? {
                count += 1;
                if count > COUNT {
                    return Err(large());
                }
                todo.push(rel.join(item?.file_name()));
            }
            todo[first..].sort();
        } else if meta.is_file() {
            if from.canonicalize()? != from {
                return Err(escape());
            }
            left = left.checked_sub(meta.len()).ok_or_else(large)?;
            hash.update(b"file");
            hash.update(meta.len().to_le_bytes());
            let mut options = fs::File::options();
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::custom_flags(
                &mut options,
                libc::O_NOFOLLOW | libc::O_NONBLOCK,
            );
            let mut input = options.read(true).open(&from)?;
            let mut output = to.as_ref().map(fs::File::create_new).transpose()?;
            let mut remaining = meta.len();
            while remaining != 0 {
                running()?;
                let n = (remaining as usize).min(buf.len());
                input.read_exact(&mut buf[..n])?;
                if let Some(out) = &mut output {
                    out.write_all(&buf[..n])?
                }
                hash.update(&buf[..n]);
                remaining -= n as u64;
            }
            if input.read(&mut buf[..1])? != 0 {
                return Err(large());
            }
            if let (Some(out), Some(to)) = (output, &to) {
                out.set_permissions(meta.permissions())?;
                attributes(&from, to)?;
                #[cfg(windows)]
                out.sync_all()?;
                #[cfg(unix)]
                // SAFETY: the output file owns this descriptor until after fsync.
                if unsafe { libc::fsync(std::os::fd::AsRawFd::as_raw_fd(&out)) } != 0 {
                    return Err(io::Error::last_os_error());
                }
                continue;
            }
        } else {
            return Err(escape());
        }
        if let Some(to) = &to {
            attributes(&from, to)?
        }
    }
    Ok(hash.finalize().into())
}

pub(super) struct Stage(pub PathBuf);
impl Stage {
    pub fn new(home: &Path) -> io::Result<Self> {
        let path = home.join(format!(".stage-{}-{}", std::process::id(), super::now()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
    #[cfg(not(target_os = "macos"))]
    pub fn publish(&self, _dest: &Path) -> io::Result<()> {
        Err(unavailable())
    }
    #[cfg(target_os = "macos")]
    pub fn publish(&self, dest: &Path) -> io::Result<()> {
        let (a, b) = (path_string(&self.0)?, path_string(dest)?);
        let flags = if dest.try_exists()? {
            libc::RENAME_SWAP
        } else {
            libc::RENAME_EXCL
        };
        // SAFETY: both names are terminated paths on the same volume.
        if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), flags) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Home {
    pub fn open(root: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&root)?;
        if !root.symlink_metadata()?.is_dir() {
            // The Settings show it.
            return Err(io::Error::other(n!("Use a real Plug-ins folder.").0));
        }
        let root = root.canonicalize()?;
        let mut records = vec![];
        let mut skipped = vec![];
        for entry in fs::read_dir(&root)? {
            let Ok(entry) = entry else {
                skipped.push(root.clone());
                continue;
            };
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            match entry.file_type() {
                Ok(kind) if !kind.is_dir() => continue,
                Err(_) => skipped.push(path),
                Ok(_) if name.starts_with(".stage-") => {
                    if fs::remove_dir_all(&path).is_err() {
                        skipped.push(path);
                    }
                }
                Ok(_) if name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    match read_record(&root, &path) {
                        Ok(record) => records.push(record),
                        Err(_) => skipped.push(path),
                    }
                }
                _ => {}
            }
        }
        let mut home = Self {
            root,
            records,
            skipped,
            grants: Default::default(),
            system: Default::default(),
            trust: Default::default(),
            shown: Default::default(),
            checks: vec![],
        };
        home.check_all();
        Ok(home)
    }
}

/// Replaces the record of an installed build. The bundle stays as it is.
pub(super) fn rewrite(root: &Path, record: &Record) -> io::Result<()> {
    let folder = record.folder(root);
    let next = folder.join(".record.json");
    let file = fs::File::create(&next)?;
    serde_json::to_writer(&file, record)?;
    file.sync_all()?;
    fs::rename(next, folder.join("record.json"))
}

fn read_record(root: &Path, path: &Path) -> io::Result<Record> {
    let data = fs::read(path.join("record.json"))?;
    let r: Record = serde_json::from_slice(&data)?;
    if r.sha256.len() != 64
        || !r.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        || r.origin.file_name().is_none()
        || r.folder(root) != path
        || !(1..=16).contains(&r.classes.len())
        || r.classes
            .iter()
            .any(|c| c.id.parse::<moss_plugin_host::PluginId>().is_err())
        || !path
            .join(r.origin.file_name().unwrap())
            .symlink_metadata()?
            .is_dir()
    {
        return Err(io::Error::other("Invalid plug-in record."));
    }
    Ok(r)
}
