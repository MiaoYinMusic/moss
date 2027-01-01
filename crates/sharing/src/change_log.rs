//! Save project changes in order and check each record when reading it back.
//!
//! Each record is a big-endian length, the postcard change and its SHA-256.
//! Sequence numbers are implicit. Readers only see the committed prefix.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::storage_limits::StorageLimits;
use crate::{Change, Id, MAX_CHANGE, change_check, file_sync, wire};
use wire::invalid;

/// For any damage. All versions of Moss know the first words, and show their own advice instead.
/// It must not be [`wire::MISSING_CHANGES`], which also says that a server knows no calls.
const DAMAGED: &str = "The server is missing part of the project history. Stop using the old \
    invitation. Compare everyone's edits and check for recordings that haven't arrived before \
    sharing a verified copy as a new project.";

pub struct Log {
    space: StorageLimits,
    file: File,
    numbers: HashMap<Id, u64>,
    // End of record n, including the empty prefix at index 0.
    ends: Vec<u64>,
    /// Of all changes, see [`change_check::check_time`].
    latest_time: u64,
    /// What the owner of the server should read about the opening.
    pub notice: Option<String>,
    /// How often it has waited for the disk.
    #[cfg(test)]
    pub syncs: usize,
}

impl Log {
    #[cfg(test)]
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::open_in(path, StorageLimits::default())
    }

    pub fn open_in(path: &Path, space: StorageLimits) -> io::Result<Self> {
        // Windows cannot shorten a file that is open for appending.
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        let size = file.metadata()?.len();
        let mut log = Self {
            space,
            file,
            numbers: HashMap::new(),
            ends: vec![0],
            latest_time: 0,
            notice: None,
            #[cfg(test)]
            syncs: 0,
        };
        while log.end() < size {
            match read(&mut log.file) {
                Ok(change) => {
                    if log
                        .numbers
                        .insert(change.id, log.ends.len() as u64)
                        .is_some()
                    {
                        return Err(invalid(DAMAGED));
                    }
                    log.ends.push(log.file.stream_position()?);
                    log.latest_time = log.latest_time.max(change_check::time(change.id));
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData
                    ) =>
                {
                    if !is_unfinished(&log.file, log.end(), size)? {
                        return Err(invalid(DAMAGED));
                    }
                    let (bytes, name) = log.put_aside(path, "damaged")?;
                    log.notice = Some(format!(
                        "put {bytes} bytes of an unfinished change into {name}"
                    ));
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        // Everybody is told of what is in here, also if a server was stopped before its sync.
        log.sync()?;
        Ok(log)
    }

    /// Takes the unfinished end out of the log. If the disk has damaged the end of a confirmed
    /// change, it looks the same. So it stays beside the log, as in the folder of a project.
    /// Returns how many bytes that are, and the name of their file.
    fn put_aside(&mut self, log: &Path, why: &str) -> io::Result<(u64, String)> {
        let end = self.end();
        self.file.seek(SeekFrom::Start(end))?;
        let mut names = (1..).map(|n| log.with_extension(format!("{why}-{n}")));
        let path = names
            .find(|name| name.symlink_metadata().is_err())
            .expect("a folder has fewer files than there are numbers");
        let mut copy = File::create_new(&path)?;
        let mut keep = || {
            let bytes = io::copy(&mut self.file, &mut copy)?;
            file_sync::sync(&copy)?;
            let folder = log.parent().ok_or(io::ErrorKind::InvalidInput)?;
            self.space.sync_folder(folder)?;
            Ok(bytes)
        };
        let bytes = keep().inspect_err(|_: &io::Error| {
            // Every new try would leave another one.
            let _ = std::fs::remove_file(&path);
        })?;
        self.file.set_len(end)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        Ok((bytes, name.into_owned()))
    }

    /// Ends the history before the change with this number, which must be there. Returns the name
    /// of the file with the rest.
    pub fn cut_before(mut self, number: u64, log: &Path) -> io::Result<String> {
        self.ends.truncate(number as usize);
        let (_, name) = self.put_aside(log, "cut")?;
        self.sync()?;
        Ok(name)
    }

    /// The number of the first change that this version of Moss cannot read.
    pub fn first_unreadable(&mut self) -> io::Result<Option<u64>> {
        self.file.seek(SeekFrom::Start(0))?;
        for number in 1..=self.count() {
            if !change_check::is_readable(&read_published(&mut self.file)?) {
                return Ok(Some(number));
            }
        }
        Ok(None)
    }

    fn sync(&mut self) -> io::Result<()> {
        #[cfg(test)]
        {
            self.syncs += 1;
        }
        file_sync::sync(&self.file)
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

    /// Whether these do no harm to a song that others share already: their times leave room for all
    /// later ones, and nobody has to stop in an alternative. Those that are here already do not
    /// matter: Moss sends some again after a reconnect.
    pub fn check_new(&self, changes: &[Change]) -> io::Result<()> {
        let mut latest = self.latest_time;
        for change in changes {
            if !self.numbers.contains_key(&change.id) {
                change_check::check_packed(change)?;
                change_check::check_time(change, latest)?;
                latest = latest.max(change_check::time(change.id));
            }
        }
        Ok(())
    }

    /// Returns their numbers once the log has been synced. That takes about 5 ms,
    /// for a hundred changes as for one.
    pub fn append(&mut self, changes: &[Change]) -> io::Result<Vec<u64>> {
        let size = self.file.metadata()?.len();
        if size < self.end() {
            return Err(invalid(DAMAGED));
        }
        let (mut records, mut ends) = (Vec::new(), Vec::new());
        let mut new = HashMap::new();
        let mut numbers = Vec::new();
        for change in changes {
            let known = self.numbers.get(&change.id).or_else(|| new.get(&change.id));
            if let Some(number) = known {
                numbers.push(*number);
                continue;
            }
            if self.space.limited() && self.count() + ends.len() as u64 >= self.space.max_changes {
                return Err(io::Error::new(
                    io::ErrorKind::QuotaExceeded,
                    crate::storage_limits::ChangeLimit,
                ));
            }
            change_check::check(change)?;
            let bytes = wire::encode(change)?;
            records.extend((bytes.len() as u32).to_be_bytes());
            records.extend(&bytes);
            records.extend(Sha256::digest(&bytes));
            ends.push(self.end() + records.len() as u64);
            let number = self.count() + ends.len() as u64;
            new.insert(change.id, number);
            numbers.push(number);
        }
        if ends.is_empty() {
            return Ok(numbers);
        }
        // An earlier write or sync may have failed, e.g. on a full volume.
        if size > self.end() {
            self.file.set_len(self.end())?;
        }
        self.file.seek(SeekFrom::Start(self.end()))?;
        self.space
            .grow(records.len() as u64, None, || self.file.write_all(&records))?;
        self.sync()?;
        let times = new.keys().map(|id| change_check::time(*id));
        self.latest_time = times.fold(self.latest_time, u64::max);
        self.numbers.extend(new);
        self.ends.extend(ends);
        Ok(numbers)
    }
}

/// Whether a crash can have left this: the beginning of a record, and behind it the end of the
/// file, or only zeros, if the file got longer before the rest was written. Nobody was told of
/// such a change. Everything else counts as damage. A crash can leave that, too: zeros behind a
/// part of the sum, or in front of something written. But a confirmed change can look the same.
fn is_unfinished(mut file: &File, start: u64, size: u64) -> io::Result<bool> {
    // A record says twice how long it is: in front, and behind both IDs.
    let mut head = [0; 4 + 2 * 16 + 5];
    if size - start < head.len() as u64 {
        return Ok(true);
    }
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut head)?;
    if only_zeros(file)? {
        return Ok(true);
    }
    let (outer, change) = head.split_first_chunk::<4>().expect("the length");
    let Ok(((_, _, bytes), rest)) = postcard::take_from_bytes::<(Id, Id, u32)>(change) else {
        return Ok(false);
    };
    let length = (change.len() - rest.len()) as u64 + u64::from(bytes);
    if length != u64::from(u32::from_be_bytes(*outer)) {
        return Ok(false);
    }
    let sum = start + 4 + length;
    file.seek(SeekFrom::Start(sum))?;
    Ok(size < sum + 32 || only_zeros(file)?)
}

/// From where the file stands to its end.
fn only_zeros(file: &File) -> io::Result<bool> {
    for byte in BufReader::new(file).bytes() {
        if byte? != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// All of it was on the disk once, so if the file ends too early, that is damage.
pub fn read_published(file: &mut File) -> io::Result<Change> {
    read(file).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => invalid(DAMAGED),
        _ => e,
    })
}

fn read(file: &mut File) -> io::Result<Change> {
    let mut length = [0; 4];
    file.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > MAX_CHANGE + 64 {
        return Err(invalid(DAMAGED));
    }
    let mut bytes = vec![0; length];
    file.read_exact(&mut bytes)?;
    let mut checksum = [0; 32];
    file.read_exact(&mut checksum)?;
    if checksum != <[u8; 32]>::from(Sha256::digest(&bytes)) {
        return Err(invalid(DAMAGED));
    }
    wire::decode(&bytes).map_err(|_| invalid(DAMAGED))
}
