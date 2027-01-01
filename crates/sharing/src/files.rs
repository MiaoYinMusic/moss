//! Verify and store transferred file chunks.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError, Weak};
use std::thread;
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::storage_limits::{Purpose, StorageLimits};
use crate::wire::{Reply, invalid};
use crate::{CHUNK_SIZE, Hash, file_sync, hex};

pub const MAX_FILE: u64 = 64 * 1024 * 1024 * 1024;

// At 2 Mbit/s a normal chunk blocks the stream for over a second.
// A short chunk leaves room for control frames after about 130 ms.
pub const SHORT_CHUNK: usize = 32 * 1024;

pub fn chunk_len(offset: u64, total: u64) -> io::Result<usize> {
    if total > MAX_FILE || offset > total {
        return Err(invalid(
            "Check the transfer offset and file size (64 GiB maximum).",
        ));
    }
    Ok((total - offset).min(CHUNK_SIZE as u64) as usize)
}

pub fn read_chunk(file: &mut File, offset: u64, total: u64, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; chunk_len(offset, total)?.min(limit)];
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

pub fn verify(path: &Path, hash: Hash, stop: &AtomicBool) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    Ok(<Hash>::from(digest.finalize()) == hash)
}

/// Until nobody else works on the file. An error if the connection has ended before: a check for
/// somebody else can take minutes.
fn wait<'a>(lock: &'a Mutex<()>, closed: &AtomicBool) -> io::Result<MutexGuard<'a, ()>> {
    loop {
        match lock.try_lock() {
            Err(TryLockError::WouldBlock) => {}
            result => return Ok(result.expect("upload")),
        }
        if closed.load(Ordering::Acquire) {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

type Stamp = (u64, SystemTime);

pub struct Store {
    folder: PathBuf,
    stop: Arc<AtomicBool>,
    // Uploads of the same hash share the partial file. Downloads only
    // open published names and never take this lock.
    uploads: Mutex<HashMap<Hash, Weak<Mutex<()>>>>,
    // Every client offers all its files again after each connection, so none
    // may be forgotten. Only files in the folder get in.
    verified: Mutex<HashMap<Hash, Stamp>>,
    space: StorageLimits,
}

impl Store {
    #[cfg(test)]
    pub fn new(folder: PathBuf, stop: Arc<AtomicBool>) -> Self {
        Self::open(folder, stop, StorageLimits::default())
    }

    pub fn open(folder: PathBuf, stop: Arc<AtomicBool>, space: StorageLimits) -> Self {
        Self {
            space,
            verified: Mutex::default(),
            folder,
            stop,
            uploads: Mutex::default(),
        }
    }

    // Dropping the last reference releases the lock. Random offers
    // must not leave a growing table of idle locks.
    pub(crate) fn upload(&self, hash: Hash) -> Arc<Mutex<()>> {
        let mut uploads = self.uploads.lock().expect("uploads");
        if let Some(lock) = uploads.get(&hash).and_then(Weak::upgrade) {
            return lock;
        }
        uploads.retain(|_, lock| lock.strong_count() > 0);
        let lock = Arc::new(Mutex::new(()));
        uploads.insert(hash, Arc::downgrade(&lock));
        lock
    }

    fn stamp(path: &Path) -> io::Result<Stamp> {
        let meta = fs::metadata(path)?;
        Ok((meta.len(), meta.modified()?))
    }

    fn remember(&self, hash: Hash, stamp: Stamp) {
        self.verified.lock().expect("verified").insert(hash, stamp);
    }

    /// Every check waits until the result is dropped.
    #[cfg(test)]
    pub fn stop_checks(&self) -> MutexGuard<'_, impl Sized> {
        self.verified.lock().expect("verified")
    }

    /// Until the result is dropped, nobody finds the lock of a file who does not have it yet.
    #[cfg(test)]
    pub fn stop_uploads(&self) -> MutexGuard<'_, impl Sized> {
        self.uploads.lock().expect("uploads")
    }

    pub fn exists(&self, hash: Hash) -> io::Result<bool> {
        self.folder.join(hex(&hash)).try_exists()
    }

    /// Waits as long as somebody else works on this file, unless the connection is `closed`.
    pub fn offer(&self, hash: Hash, total: u64, closed: &AtomicBool) -> io::Result<Reply> {
        chunk_len(0, total)?;
        let lock = self.upload(hash);
        let _upload = wait(&lock, closed)?;
        let path = self.folder.join(hex(&hash));
        if path.try_exists()? {
            let stamp = Self::stamp(&path)?;
            if self.verified.lock().expect("verified").get(&hash) == Some(&stamp) {
                return Ok(Reply::Uploaded(hash));
            }
            if verify(&path, hash, &self.stop)? {
                self.remember(hash, stamp);
                return Ok(Reply::Uploaded(hash));
            }
            self.space.remove(&path)?;
        }
        let part = path.with_extension("part");
        let offset = match fs::metadata(&part) {
            Ok(metadata) if metadata.len() <= total => metadata.len(),
            Ok(_) => {
                self.space.remove(&part)?;
                0
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };
        let purpose = match offset == 0 && !part.try_exists()? {
            true => Purpose::NewFile,
            false => Purpose::File,
        };
        self.space.check(total - offset, purpose)?;
        Ok(Reply::Resume(hash, offset))
    }

    /// Waits as [`Self::offer`] does.
    pub fn put(
        &self,
        hash: Hash,
        total: u64,
        offset: u64,
        bytes: Vec<u8>,
        closed: &AtomicBool,
    ) -> io::Result<Reply> {
        let expected = chunk_len(offset, total)?;
        if bytes.len() != expected && bytes.len() != expected.min(SHORT_CHUNK) {
            return Err(invalid("Wrong upload chunk size."));
        }
        let lock = self.upload(hash);
        let _upload = wait(&lock, closed)?;
        let path = self.folder.join(hex(&hash));
        let end = offset + bytes.len() as u64;
        // Another uploader might be ahead. Acknowledge only the range this
        // sender sent, since the next chunks may already be in the socket.
        if path.try_exists()? {
            return Ok(if end < total {
                Reply::Resume(hash, end)
            } else {
                Reply::Uploaded(hash)
            });
        }
        let part = path.with_extension("part");
        let previous = match fs::metadata(&part) {
            Ok(meta) => meta.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };
        if previous < offset || previous > total {
            return Err(invalid("The partial upload changed. Reconnect to resume."));
        }
        if previous <= end {
            // A shorter chunk from another sender may end inside this one.
            // A zero-length upload still needs an empty file to verify.
            let missing = &bytes[(previous - offset) as usize..];
            self.space.grow(missing.len() as u64, Some(&part), || {
                OpenOptions::new()
                    .create(previous == 0)
                    .append(true)
                    .open(&part)?
                    .write_all(missing)
            })?;
        }
        if end < total {
            return Ok(Reply::Resume(hash, end));
        }
        // Windows does this only with a file that is open for writing.
        file_sync::sync(&File::options().write(true).open(&part)?)?;
        if !verify(&part, hash, &self.stop)? {
            self.space.remove(&part)?;
            return Ok(Reply::BadHash(hash));
        }
        let stamp = Self::stamp(&part)?;
        self.space.publish(&part, &path)?;
        self.remember(hash, stamp);
        Ok(Reply::Uploaded(hash))
    }

    pub fn get(&self, hash: Hash, offset: u64, limit: usize) -> io::Result<Reply> {
        let mut file = match File::open(self.folder.join(hex(&hash))) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Reply::Missing(hash)),
            Err(e) => return Err(e),
        };
        let total = file.metadata()?.len();
        // A restored or damaged file can be shorter than the prefix
        // the client already has. Reconnecting would retry the same offset.
        let bytes = match read_chunk(&mut file, offset, total, limit) {
            Ok(bytes) => bytes,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                ) =>
            {
                return Ok(Reply::BadHash(hash));
            }
            Err(e) => return Err(e),
        };
        Ok(Reply::Chunk {
            hash,
            total,
            offset,
            bytes,
        })
    }
}
