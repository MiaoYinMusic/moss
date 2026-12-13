//! Each record is a big-endian length, the postcard change and its SHA-256.
//! Sequence numbers are implicit. Readers only see the committed prefix.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::{Change, Id, MAX_CHANGE, wire};
use wire::invalid;

pub struct Log {
    file: File,
    numbers: HashMap<Id, u64>,
    // End of record n, including the empty prefix at index 0.
    ends: Vec<u64>,
}

impl Log {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(path)?;
        let size = file.metadata()?.len();
        let mut log = Self {
            file,
            numbers: HashMap::new(),
            ends: vec![0],
        };
        while log.end() < size {
            match read(&mut log.file) {
                Ok(change) => {
                    if log
                        .numbers
                        .insert(change.id, log.ends.len() as u64)
                        .is_some()
                    {
                        return Err(invalid(
                            "Duplicate change in the project log. Restore the server backup.",
                        ));
                    }
                    log.ends.push(log.file.stream_position()?);
                }
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    log.file.set_len(log.end())?;
                    log.file.sync_all()?;
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(log)
    }

    fn end(&self) -> u64 {
        self.ends[self.ends.len() - 1]
    }

    pub fn count(&self) -> u64 {
        self.numbers.len() as u64
    }

    pub fn offset(&self, seen: u64) -> Option<u64> {
        self.ends.get(usize::try_from(seen).ok()?).copied()
    }

    pub fn append(&mut self, change: Change) -> io::Result<u64> {
        let size = self.file.metadata()?.len();
        if size < self.end() {
            return Err(invalid(
                "Missing project history. Stop the server and restore the backup.",
            ));
        }
        if let Some(number) = self.numbers.get(&change.id) {
            return Ok(*number);
        }
        let bytes = wire::encode(&change)?;
        let end = self.end() + 4 + bytes.len() as u64 + 32;
        // An earlier write or sync may have failed, e.g. on a full volume.
        if size > self.end() {
            self.file.set_len(self.end())?;
        }
        self.file.write_all(&(bytes.len() as u32).to_be_bytes())?;
        self.file.write_all(&bytes)?;
        self.file.write_all(&Sha256::digest(&bytes))?;
        self.file.sync_all()?;
        let number = self.count() + 1;
        self.numbers.insert(change.id, number);
        self.ends.push(end);
        Ok(number)
    }
}

pub fn read(file: &mut File) -> io::Result<Change> {
    let mut length = [0; 4];
    file.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > MAX_CHANGE + 64 {
        return Err(invalid("Invalid record size. Restore the server backup."));
    }
    let mut bytes = vec![0; length];
    file.read_exact(&mut bytes)?;
    let mut checksum = [0; 32];
    file.read_exact(&mut checksum)?;
    if checksum != <[u8; 32]>::from(Sha256::digest(&bytes)) {
        return Err(invalid("Damaged project log. Restore the server backup."));
    }
    wire::decode(&bytes)
}
