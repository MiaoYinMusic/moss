use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use crate::wire::{Reply, invalid};
use crate::{CHUNK_SIZE, Hash, hex};

pub const MAX_FILE: u64 = 64 * 1024 * 1024 * 1024;

pub fn chunk_len(offset: u64, total: u64) -> io::Result<usize> {
    if total > MAX_FILE || offset > total {
        return Err(invalid(
            "Check the transfer offset and file size (64 GiB maximum).",
        ));
    }
    Ok((total - offset).min(CHUNK_SIZE as u64) as usize)
}

pub fn read_chunk(file: &mut File, offset: u64, total: u64) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; chunk_len(offset, total)?];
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

pub struct Store {
    folder: PathBuf,
    stop: Arc<AtomicBool>,
    // Uploads of the same hash share the partial file. Downloads only
    // open published names and never take this lock.
    uploads: Mutex<()>,
}

impl Store {
    pub fn new(folder: PathBuf, stop: Arc<AtomicBool>) -> Self {
        Self {
            folder,
            stop,
            uploads: Mutex::new(()),
        }
    }

    pub fn exists(&self, hash: Hash) -> io::Result<bool> {
        self.folder.join(hex(&hash)).try_exists()
    }

    pub fn offer(&self, hash: Hash, total: u64) -> io::Result<Reply> {
        chunk_len(0, total)?;
        let _upload = self.uploads.lock().expect("uploads");
        let path = self.folder.join(hex(&hash));
        if path.try_exists()? {
            if verify(&path, hash, &self.stop)? {
                return Ok(Reply::Uploaded(hash));
            }
            fs::remove_file(&path)?;
        }
        let part = path.with_extension("part");
        let offset = match fs::metadata(&part) {
            Ok(metadata) if metadata.len() <= total => metadata.len(),
            Ok(_) => {
                fs::remove_file(part)?;
                0
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };
        Ok(Reply::Resume(hash, offset))
    }

    pub fn put(&self, hash: Hash, total: u64, offset: u64, bytes: Vec<u8>) -> io::Result<Reply> {
        if bytes.len() != chunk_len(offset, total)? {
            return Err(invalid("Wrong upload chunk size."));
        }
        let _upload = self.uploads.lock().expect("uploads");
        let path = self.folder.join(hex(&hash));
        if path.try_exists()? {
            return Ok(Reply::Uploaded(hash));
        }
        let part = path.with_extension("part");
        let mut file = OpenOptions::new().create(true).append(true).open(&part)?;
        let previous = file.metadata()?.len();
        if previous != offset {
            return Ok(Reply::Resume(hash, previous));
        }
        file.write_all(&bytes)?;
        let end = offset + bytes.len() as u64;
        if end < total {
            return Ok(Reply::Resume(hash, end));
        }
        file.sync_all()?;
        if !verify(&part, hash, &self.stop)? {
            fs::remove_file(part)?;
            return Ok(Reply::BadHash(hash));
        }
        fs::rename(part, path)?;
        Ok(Reply::Uploaded(hash))
    }

    pub fn get(&self, hash: Hash, offset: u64) -> io::Result<Reply> {
        let mut file = match File::open(self.folder.join(hex(&hash))) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Reply::Missing(hash)),
            Err(e) => return Err(e),
        };
        let total = file.metadata()?.len();
        // A restored or damaged file can be shorter than the prefix
        // the client already has. Reconnecting would retry the same offset.
        let bytes = match read_chunk(&mut file, offset, total) {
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
