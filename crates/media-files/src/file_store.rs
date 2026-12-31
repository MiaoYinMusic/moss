//! Store immutable files by content hash.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use sha2::{Digest, Sha256};

use crate::{MediaError, Pending};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Hash(pub [u8; 32]);

impl fmt::Display for Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for Hash {
    type Err = MediaError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let invalid = MediaError::Invalid("Expected a SHA-256 hash of 64 hexadecimal digits.");
        if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid);
        }
        let mut bytes = [0; 32];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16)
                .map_err(|_| MediaError::Invalid("Invalid hash."))?;
        }
        Ok(Self(bytes))
    }
}

/// Immutable files shared by project replicas. Only a complete file is
/// published. Interrupted writes are hidden and ignored on future opens.
#[derive(Debug, Clone)]
pub struct Store {
    folder: PathBuf,
}

fn valid_extension(ext: &str) -> bool {
    (1..=32).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl Store {
    pub fn open(folder: impl AsRef<Path>) -> Result<Self, MediaError> {
        fs::create_dir_all(&folder)?;
        Ok(Self {
            folder: std::path::absolute(folder)?,
        })
    }

    /// Makes nothing. `None` if there is no such folder.
    pub fn existing(folder: &Path) -> Option<Self> {
        folder.is_dir().then(|| Self {
            folder: folder.to_owned(),
        })
    }

    fn entries(&self) -> io::Result<impl Iterator<Item = io::Result<(Hash, PathBuf)>>> {
        Ok(fs::read_dir(&self.folder)?.filter_map(|entry| {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => return Some(Err(error)),
            };
            let name = entry.file_name();
            let (hex, ext) = name.to_str()?.split_once('.')?;
            if !valid_extension(ext) {
                return None;
            }
            let hash = hex.parse().ok()?;
            match entry.file_type() {
                Ok(kind) if kind.is_file() => Some(Ok((hash, entry.path()))),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            }
        }))
    }

    fn find(&self, hash: &Hash) -> io::Result<Option<PathBuf>> {
        for entry in self.entries()? {
            let (key, path) = entry?;
            if key == *hash {
                return Ok(Some(path));
            }
        }
        Ok(None)
    }

    pub fn path(&self, hash: &Hash) -> Option<PathBuf> {
        self.find(hash).ok().flatten()
    }

    pub fn contains(&self, hash: &Hash) -> bool {
        self.path(hash).is_some()
    }

    /// Sorted in byte order. Re-scan so other processes' additions are visible.
    pub fn list(&self) -> Result<Vec<Hash>, MediaError> {
        let mut hashes = Vec::new();
        for entry in self.entries()? {
            hashes.push(entry?.0);
        }
        hashes.sort_unstable();
        hashes.dedup();
        Ok(hashes)
    }

    /// Returns false for a missing file or a digest mismatch.
    pub fn verify(&self, hash: &Hash) -> Result<bool, MediaError> {
        let Some(path) = self.find(hash)? else {
            return Ok(false);
        };
        Ok(copy_hash(&mut File::open(path)?, io::sink())? == *hash)
    }

    pub fn put_bytes(&self, bytes: &[u8], extension: &str) -> Result<Hash, MediaError> {
        if !valid_extension(extension) {
            return Err(MediaError::Invalid(
                "Use a file extension of 1–32 letters or digits without a dot.",
            ));
        }
        let hash = Hash(Sha256::digest(bytes).into());
        if !self.verify(&hash)? {
            let mut temp = Pending::new(&self.folder)?;
            temp.file.write_all(bytes)?;
            self.publish(temp, hash, extension)?;
        }
        Ok(hash)
    }

    /// Publish a completed file, checking its digest when restoring a known file.
    pub fn put_with(
        &self,
        extension: &str,
        expected: Option<Hash>,
        write: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> Result<Hash, MediaError> {
        if !valid_extension(extension) {
            return Err(MediaError::Invalid(
                "Use a file extension of 1–32 letters or digits without a dot.",
            ));
        }
        let mut options = File::options();
        options.read(true);
        let mut temp = Pending::with_options(&self.folder, options)?;
        write(&mut temp.file)?;
        temp.file.rewind()?;
        let hash = copy_hash(&mut temp.file, io::sink())?;
        if expected.is_some_and(|expected| expected != hash) {
            return Err(io::Error::from(io::ErrorKind::InvalidData).into());
        }
        if !self.verify(&hash)? {
            self.publish(temp, hash, extension)?;
        }
        Ok(hash)
    }

    pub fn put_file(&self, path: impl AsRef<Path>) -> Result<Hash, MediaError> {
        let path = path.as_ref();
        let mut source = File::open(path)?;
        let meta = source.metadata()?;
        if !meta.is_file() {
            return Err(MediaError::Invalid(
                "Choose a regular file to add to the project.",
            ));
        }
        // Only pre-hash if a duplicate is possible. Otherwise read once.
        for entry in self.entries()? {
            if fs::metadata(entry?.1)?.len() == meta.len() {
                let hash = copy_hash(&mut source, io::sink())?;
                if self.verify(&hash)? {
                    return Ok(hash);
                }
                source.rewind()?;
                break;
            }
        }
        let temp = Pending::new(&self.folder)?;
        let hash = copy_hash(&mut source, &temp.file)?;
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| valid_extension(s))
            .unwrap_or("bin");
        self.publish(temp, hash, ext)?;
        Ok(hash)
    }

    fn publish(&self, temp: Pending, hash: Hash, ext: &str) -> Result<(), MediaError> {
        temp.file.sync_all()?;
        // Serialize just the final lookup and rename. Identical bytes may
        // arrive concurrently with different extensions. A crash releases
        // the advisory lock when the kernel closes this descriptor.
        let _lock = lock(&self.folder)?;
        // Keep the original extension when replacing damaged contents.
        let path = self.find(&hash)?.unwrap_or_else(|| {
            self.folder
                .join(format!("{hash}.{}", ext.to_ascii_lowercase()))
        });
        temp.publish(&path)?;
        Ok(())
    }
}

#[cfg(unix)]
fn lock(folder: &Path) -> io::Result<File> {
    let lock = File::open(folder)?;
    lock.lock()?;
    Ok(lock)
}

/// Windows cannot lock a folder. A file does it that only one can have open at a time, and
/// that is gone when it is closed. `entries` skips it.
#[cfg(windows)]
fn lock(folder: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};
    /// `FILE_FLAG_DELETE_ON_CLOSE`
    const DELETE_ON_CLOSE: u32 = 0x0400_0000;
    /// `FILE_FLAG_OPEN_REPARSE_POINT`. Without it, a link here would delete what it leads to.
    const NO_FOLLOW: u32 = 0x0020_0000;
    /// `ERROR_ACCESS_DENIED`, while it is just being deleted, and `ERROR_SHARING_VIOLATION`.
    const IN_USE: [i32; 2] = [5, 32];
    let mut options = File::options();
    options.write(true).create(true).share_mode(0);
    options.custom_flags(DELETE_ON_CLOSE | NO_FOLLOW);
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match options.open(folder.join(".moss-lock")) {
            Err(error)
                if error.raw_os_error().is_some_and(|it| IN_USE.contains(&it))
                    && Instant::now() < until =>
            {
                std::thread::sleep(Duration::from_millis(1));
            }
            result => return result,
        }
    }
}

fn copy_hash(source: &mut File, mut dest: impl Write) -> io::Result<Hash> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let n = source.read(&mut buffer)?;
        if n == 0 {
            return Ok(Hash(hash.finalize().into()));
        }
        hash.update(&buffer[..n]);
        dest.write_all(&buffer[..n])?;
    }
}
