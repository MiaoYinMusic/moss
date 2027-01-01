//! Keep up to eight chunks in flight. Missing files yield their turn until
//! Available or a new connection. A reconnect repeats the upload offer.
//!
//! One file is on its way at a time, because replies come in the order of the
//! requests. Once replies are in, a smaller file can pass, or a file going the
//! other way can take its turn. A paused download keeps its disk worker.

use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::wire::{Reply, Request, invalid};
use crate::{CHUNK_SIZE, Event, Hash, file_sync, files, hex};

const WINDOW: u64 = 8;

/// A file goes on for so long while another waits to go the other way.
const TURN: Duration = Duration::from_secs(2);

#[cfg(test)]
type BeforeWrite = Box<dyn FnMut(u64) -> io::Result<()> + Send>;

#[derive(Default)]
pub struct Transfers {
    #[cfg(test)]
    pub(crate) before_write: Option<BeforeWrite>,
    #[cfg(test)]
    before_sync: Option<Box<dyn FnOnce() + Send>>,
    stop: Arc<AtomicBool>,
    queue: VecDeque<Queued>,
    missing: Vec<Job>,
    in_flight: u64,
    realtime: bool,
    // The stride of pending chunks, even if their pace has been reset.
    short: bool,
    relay: Option<Relay>,
    /// The other direction has no requests in flight.
    other_relay: Option<Relay>,
    // A local disk failure can leave replies queued for the previous job.
    draining: bool,
    /// The one upload whose offset the server knows on this connection.
    offered_upload: Option<Hash>,
    /// Where to put a download back if its first reply shows it is too large to pass.
    probe: Option<usize>,
    /// When the file in front has to make way for one that goes the other way.
    turn_ends: Option<Instant>,
}

// Entering the room cannot recall bytes already in the relay. Send the first
// short chunk on its own, then keep about one round trip of data in flight.
// Grow gradually so the first burst cannot bury a Play command. Every chunk is
// timed: one that was held up somewhere must not slow down the whole file.
struct Relay {
    upload: bool,
    rtt_us: u64,
    sent: VecDeque<Sent>,
    /// File bytes that were answered.
    answered: u64,
    /// What the line needed for a short chunk, for the latest chunks.
    recent: VecDeque<u64>,
    window: u64,
    short: bool,
}

struct Sent {
    at: Instant,
    /// File bytes in the request itself.
    bytes: usize,
    answered: u64,
}

impl Relay {
    /// Enough to see past the answers that Wi-Fi holds up.
    const RECENT: usize = 8;
    /// In the room, three slow full chunks can already hold up a Play command for
    /// several seconds on a slower connection.
    const RECENT_IN_ROOM: usize = 3;
    /// Keeps the line busy while some answers are late.
    const MARGIN_US: u64 = 50_000;

    fn new(rtt_us: u64, upload: bool) -> Self {
        Self {
            upload,
            rtt_us,
            sent: VecDeque::new(),
            answered: 0,
            recent: VecDeque::new(),
            window: 1,
            short: true,
        }
    }

    fn sent(&mut self, at: Instant, bytes: usize) {
        self.sent.push_back(Sent {
            at,
            bytes,
            answered: self.answered,
        });
    }

    /// With the file bytes in the reply. Replies come in the order of the requests.
    fn answered(&mut self, at: Instant, bytes: usize) {
        let Some(sent) = self.sent.pop_front() else {
            return;
        };
        let bytes = (sent.bytes + bytes) as u64;
        self.answered += bytes;
        let short = files::SHORT_CHUNK as u64;
        if bytes >= short {
            let took = at.duration_since(sent.at).as_micros() as u64;
            // Both are at least what the line needs. The first is exact while the
            // line has pauses, the second once chunks wait for each other.
            let alone = took.saturating_sub(self.rtt_us) * short / bytes;
            let in_turn = took * short / (self.answered - sent.answered);
            if self.recent.len() == Self::RECENT {
                self.recent.pop_front();
            }
            self.recent.push_back(alone.min(in_turn).max(1));
        }
        if let Some(us) = self.short_chunk_us(Self::RECENT) {
            let full = self.rtt_us + Self::MARGIN_US;
            let target = 1 + full.div_ceil((us * bytes.max(short) / short).max(1));
            self.window = (self.window + 1).min(target).min(WINDOW);
        }
    }

    fn short_chunk_us(&self, recent: usize) -> Option<u64> {
        self.recent.iter().rev().take(recent).min().copied()
    }
}

#[derive(PartialEq, Eq)]
pub struct Job {
    pub hash: Hash,
    pub path: PathBuf,
    pub upload: bool,
}

struct Queued {
    job: Job,
    candidate: Candidate,
    upload: Option<Upload>,
    download: Option<Download>,
}

enum Candidate {
    InOrder,
    Probe,
    Upload { size: Option<u64>, deferred: bool },
}

struct Upload {
    total: u64,
    offset: Option<u64>,
    resumed: bool,
    retried: bool,
}

impl Queued {
    fn position(&self) -> Option<(u64, u64)> {
        if let Some(upload) = &self.upload {
            Some((upload.offset?, upload.total))
        } else {
            let download = self.download.as_ref()?;
            (download.written > 0).then_some((download.written, download.total))
        }
    }
}

// Replies waiting for the disk share the network window. Keep them across
// reconnects, since the server need only resend the requests still in flight.
struct Download {
    chunks: mpsc::SyncSender<(Reply, usize)>,
    events: mpsc::Receiver<io::Result<Event>>,
    pending: u64,
    retry_missing: bool,
    written: u64,
    total: u64,
}

struct Partial {
    path: PathBuf,
    file: File,
    digest: Sha256,
}

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Partial {
    fn new(path: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = path.with_extension(format!("{}.{}.part", std::process::id(), n));
            match File::create_new(&path) {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file,
                        digest: Sha256::new(),
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

/// How many names a file has.
fn links(file: &File) -> io::Result<u64> {
    #[cfg(unix)]
    return Ok(std::os::unix::fs::MetadataExt::nlink(&file.metadata()?));
    #[cfg(windows)]
    return Ok(winapi_util::file::information(file)?.number_of_links());
}

#[cfg(windows)]
use crate::windows::open_upload;

// Both the media folder and its entry can change after the session scans them.
// Pin the folder while opening the entry, including on every resumed chunk.
#[cfg(unix)]
fn open_upload(path: &Path) -> io::Result<File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    let name = path
        .file_name()
        .ok_or_else(|| invalid("Choose a file to upload."))?;
    let name = CString::new(name.as_bytes())?;
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let folder = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(folder)?;
    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
    // SAFETY: The folder stays open, the name is NUL-terminated and no mode is required.
    let fd = unsafe { libc::openat(folder.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ELOOP) {
            return Err(invalid(
                "Replace the symbolic link with a regular file to share it.",
            ));
        }
        return Err(error);
    }
    // SAFETY: openat returned a new descriptor owned only by this File.
    Ok(unsafe { File::from_raw_fd(fd) })
}

impl Job {
    fn error(&self, e: io::Error) -> Event {
        Event::FileError {
            hash: self.hash,
            uploading: self.upload,
            reason: format!("Check {} and try again. {e}", self.path.display()),
        }
    }
}

impl Queued {
    fn request(&self, active: &Transfers) -> Result<Request, Event> {
        let hash = self.job.hash;
        if !self.job.upload {
            let offset = self.download.as_ref().map_or(0, |p| active.next(p.written));
            return Ok(if active.short {
                Request::GetShort { hash, offset }
            } else {
                Request::Get { hash, offset }
            });
        }
        let error = |e| self.job.error(e);
        let mut file = open_upload(&self.job.path).map_err(error)?;
        let metadata = file.metadata().map_err(error)?;
        if !metadata.is_file() {
            return Err(error(invalid("Choose a regular file to upload.")));
        }
        if links(&file).map_err(error)? > 1 {
            let name = self
                .job
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            return Err(Event::FileError {
                hash,
                uploading: true,
                reason: format!("{name} is linked to another file and was not shared."),
            });
        }
        let total = metadata.len();
        files::chunk_len(0, total).map_err(error)?;
        let expected = self
            .upload
            .as_ref()
            .map(|upload| upload.total)
            .or(match self.candidate {
                Candidate::Upload { size, .. } => size,
                _ => None,
            });
        if expected.is_some_and(|size| size != total) {
            return Err(error(invalid(
                "The file changed during upload. Retry with a finished file.",
            )));
        }
        let offset = self.upload.as_ref().and_then(|upload| upload.offset);
        let Some(offset) = offset.filter(|_| active.offered_upload == Some(hash)) else {
            return Ok(Request::Offer { hash, total });
        };
        let offset = active.next(offset);
        Ok(Request::Put {
            hash,
            total,
            offset,
            bytes: files::read_chunk(&mut file, offset, total, active.chunk_size())
                .map_err(error)?,
        })
    }
}

impl Transfers {
    pub fn new(stop: Arc<AtomicBool>) -> Self {
        Self {
            stop,
            ..Self::default()
        }
    }

    pub fn push(&mut self, job: Job) {
        if self.queue.iter().any(|queued| queued.job == job) || self.missing.contains(&job) {
            return;
        }
        let has_request = self.in_flight > 0
            && !self.draining
            && self
                .queue
                .front()
                .is_some_and(|queued| queued.job.upload == job.upload);
        let can_pass = has_request
            || self.queue.iter().any(|queued| {
                queued.job.upload == job.upload
                    && (queued.upload.is_some() || queued.download.is_some())
            });
        let candidate = match (can_pass, job.upload) {
            (true, true) => Candidate::Upload {
                size: job.path.symlink_metadata().ok().map(|m| m.len()),
                deferred: false,
            },
            (true, false) => Candidate::Probe,
            (false, _) => Candidate::InOrder,
        };
        self.queue.push_back(Queued {
            job,
            candidate,
            upload: None,
            download: None,
        });
    }

    pub fn reconnect(&mut self) {
        self.in_flight = 0;
        self.relay = None;
        self.other_relay = None;
        self.draining = false;
        self.offered_upload = None;
        for queued in &mut self.queue {
            if let Some(upload) = &mut queued.upload {
                upload.offset = None;
            }
            if let Some(download) = &mut queued.download {
                download.retry_missing = true;
            }
        }
        for job in std::mem::take(&mut self.missing) {
            self.push(job);
        }
    }

    pub fn enable_short_chunks(&mut self, rtt_us: u64) {
        self.relay = Some(Relay::new(rtt_us, false));
    }

    /// The first heartbeat can have been held up too.
    pub fn set_round_trip(&mut self, rtt_us: u64) {
        if let Some(relay) = &mut self.relay {
            relay.rtt_us = rtt_us;
        }
    }

    /// Leave room on the line for shared playback and speech.
    pub fn set_realtime(&mut self, realtime: bool) {
        if realtime && !self.realtime {
            self.reset_relay();
            self.other_relay = None;
        }
        self.realtime = realtime;
    }

    fn window(&mut self) -> u64 {
        // Switch back to full chunks only if one takes less than about
        // 64 ms. Drain the previous stride before changing offsets, and do
        // not change it again for a small difference.
        let recent = match self.realtime {
            true => Relay::RECENT_IN_ROOM,
            false => Relay::RECENT,
        };
        let short = self.relay.as_ref().is_some_and(|relay| {
            let limit = if relay.short { 8_000 } else { 12_000 };
            relay.short_chunk_us(recent).is_none_or(|us| us >= limit)
        });
        if self.short != short {
            if self.outstanding() > 0 {
                return 1;
            }
            self.short = short;
        }
        if let Some(relay) = &mut self.relay {
            relay.short = short;
        }
        if self.realtime {
            1
        } else {
            self.relay.as_ref().map_or(WINDOW, |relay| relay.window)
        }
    }

    fn chunk_size(&self) -> usize {
        if self.short {
            files::SHORT_CHUNK
        } else {
            CHUNK_SIZE
        }
    }

    pub fn outstanding(&self) -> u64 {
        self.in_flight
            + self
                .queue
                .front()
                .and_then(|queued| queued.download.as_ref())
                .map_or(0, |download| download.pending)
    }

    fn next(&self, confirmed: u64) -> u64 {
        confirmed + self.outstanding() * self.chunk_size() as u64
    }

    /// The file that the one in front has to make way for now.
    fn next_turn(&mut self) -> Option<usize> {
        if self.probe.is_some() {
            return None;
        }
        let current = self.queue.front()?;
        let upload = current.job.upload;
        let now = Instant::now();
        if now >= *self.turn_ends.get_or_insert(now + TURN)
            && let Some(index) = self
                .queue
                .iter()
                .position(|queued| queued.job.upload != upload)
        {
            return Some(index);
        }
        let (done, total) = current.position()?;
        let remaining = total - done;
        let mut waiting = self.queue.iter().enumerate().skip(1);
        if upload {
            waiting
                .filter_map(|(index, queued)| match queued.candidate {
                    Candidate::Upload {
                        size: Some(size), ..
                    } if size < remaining => Some((size, index)),
                    _ => None,
                })
                .min()
                .map(|(_, index)| index)
        } else if remaining > 0 && !waiting.clone().any(|(_, queued)| queued.download.is_some()) {
            waiting.find_map(|(index, queued)| {
                matches!(queued.candidate, Candidate::Probe).then_some(index)
            })
        } else {
            None
        }
    }

    pub fn request(&mut self) -> Option<Result<Request, Event>> {
        if self.draining {
            return None;
        }
        let upload_position = self
            .queue
            .front()
            .filter(|queued| queued.job.upload)
            .and_then(Queued::position);
        if let Some((done, total)) = upload_position
            && let Some(hash) = self.queue.iter_mut().skip(1).find_map(|queued| {
                let Candidate::Upload { size, deferred } = &mut queued.candidate else {
                    return None;
                };
                if *deferred || size.is_some_and(|size| size < total - done) {
                    return None;
                }
                *deferred = true;
                Some(queued.job.hash)
            })
        {
            // The upload may have advanced since the session offered a second file.
            return Some(Err(Event::UploadDeferred { hash }));
        }
        // Before `window`, which can choose another stride for the file in front.
        if let Some(index) = self.next_turn() {
            if self.outstanding() > 0 {
                return None;
            }
            let next = self.queue.remove(index)?;
            if next.job.upload != self.queue.front()?.job.upload {
                self.turn_ends = None;
            } else if !next.job.upload {
                self.probe = Some(index);
            }
            self.queue.push_front(next);
        }
        let upload = self.queue.front()?.job.upload;
        if let Some(relay) = &mut self.relay
            && relay.upload != upload
        {
            let mut next = self
                .other_relay
                .take()
                .unwrap_or_else(|| Relay::new(relay.rtt_us, upload));
            next.rtt_us = relay.rtt_us;
            self.other_relay = Some(std::mem::replace(relay, next));
        }
        let window = self.window();
        let outstanding = self.outstanding();
        if outstanding >= window {
            return None;
        }
        let queued = self.queue.front()?;
        // Wait for the offer or first download to tell us the length. An
        // empty file (or a fully written part) still needs one request.
        if outstanding > 0 {
            if queued.job.upload && self.offered_upload != Some(queued.job.hash) {
                return None;
            }
            let (offset, total) = queued.position()?;
            if self.next(offset) >= total {
                return None;
            }
        }
        match queued.request(self) {
            Ok(request) => {
                let queued = self.queue.front_mut()?;
                // A file that starts in order has used its chance to pass.
                queued.candidate = Candidate::InOrder;
                if let Request::Offer { total, .. } = &request {
                    self.offered_upload = None;
                    queued.upload.get_or_insert(Upload {
                        total: *total,
                        offset: None,
                        resumed: false,
                        retried: false,
                    });
                }
                if let Some(relay) = &mut self.relay {
                    let bytes = match &request {
                        Request::Put { bytes, .. } => bytes.len(),
                        _ => 0,
                    };
                    relay.sent(Instant::now(), bytes);
                }
                self.in_flight += 1;
                Some(Ok(request))
            }
            Err(event) => {
                let queued = self.queue.pop_front()?;
                self.advance(queued, &event);
                Some(Err(event))
            }
        }
    }

    fn reset_relay(&mut self) {
        if let Some(relay) = &mut self.relay {
            *relay = Relay::new(relay.rtt_us, relay.upload);
        }
    }

    pub fn receive(&mut self, reply: Reply) -> io::Result<Option<Event>> {
        if let Reply::Available(hash) = reply {
            // A Missing reply can still be queued behind a disk write.
            if let Some(queued) = self.queue.front_mut()
                && queued.job.hash == hash
                && let Some(download) = &mut queued.download
            {
                download.retry_missing = true;
            }
            let mut i = 0;
            while i < self.missing.len() {
                if self.missing[i].hash == hash {
                    let job = self.missing.swap_remove(i);
                    self.push(job);
                } else {
                    i += 1;
                }
            }
            return Ok(None);
        }
        if self.in_flight == 0 {
            return Err(invalid("Unexpected file reply."));
        }
        self.in_flight -= 1;
        if let Some(relay) = &mut self.relay {
            let bytes = match &reply {
                Reply::Chunk { bytes, .. } => bytes.len(),
                _ => 0,
            };
            relay.answered(Instant::now(), bytes);
        }
        if self.draining {
            self.draining = self.in_flight > 0;
            return Ok(None);
        }
        let mut queued = self
            .queue
            .pop_front()
            .ok_or_else(|| invalid("Missing file request."))?;
        let hash = queued.job.hash;
        if let Some(index) = self.probe.take()
            && let Reply::Chunk {
                hash: h,
                offset: 0,
                total,
                bytes,
            } = &reply
            && *h == hash
            && files::chunk_len(0, *total)
                .is_ok_and(|len| bytes.len() == len.min(self.chunk_size()))
            && let Some((done, length)) = self.queue.front().and_then(Queued::position)
            && *total >= length - done
        {
            self.queue.insert(index, queued);
            return Ok(Some(Event::DownloadDeferred { hash }));
        }
        // Another uploader may have left the wrong prefix. The server
        // discarded it after checking the hash. Retry once from scratch.
        if matches!(reply, Reply::BadHash(h) if h == hash)
            && let Some(upload) = &mut queued.upload
            && upload.resumed
            && !upload.retried
        {
            self.draining = self.in_flight > 0;
            upload.retried = true;
            upload.offset = None;
            self.offered_upload = None;
            self.queue.push_front(queued);
            return Ok(None);
        }
        if !queued.job.upload && queued.download.is_none() && matches!(reply, Reply::Chunk { .. }) {
            match self.start_download(&queued.job) {
                Ok(download) => queued.download = Some(download),
                Err(e) => {
                    let event = queued.job.error(e);
                    self.advance(queued, &event);
                    return Ok(Some(event));
                }
            }
        }
        if let Some(download) = &mut queued.download {
            let size = self.chunk_size();
            // A disconnected worker has already queued the disk error.
            if let Err(mpsc::TrySendError::Full(_)) = download.chunks.try_send((reply, size)) {
                return Err(invalid("Too many outstanding download chunks."));
            }
            download.pending += 1;
            self.queue.push_front(queued);
            return Ok(None);
        }
        let event = self
            .handle(&mut queued, reply)
            .unwrap_or_else(|e| queued.job.error(e));
        self.advance(queued, &event);
        Ok(Some(event))
    }

    fn advance(&mut self, queued: Queued, event: &Event) {
        if matches!(event, Event::FileProgress { .. }) {
            self.queue.push_front(queued);
            return;
        }
        if queued.job.upload && self.offered_upload == Some(queued.job.hash) {
            self.offered_upload = None;
        }
        self.reset_relay();
        self.draining = self.in_flight > 0;
        // A string of small files must not keep renewing a paused file's turn.
        if !self.queue.front().is_some_and(|next| {
            next.job.upload == queued.job.upload
                && (next.upload.is_some() || next.download.is_some())
        }) {
            self.turn_ends = None;
        }
        if matches!(event, Event::FileMissing { .. }) {
            if queued.download.is_some_and(|d| d.retry_missing) {
                self.push(queued.job);
            } else {
                self.missing.push(queued.job);
            }
        }
    }

    pub fn finished(&mut self) -> Option<Event> {
        let download = self.queue.front_mut()?.download.as_mut()?;
        let result = match download.events.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(invalid("Download interrupted. Try again."))
            }
        };
        if let Ok(Event::FileProgress { done, total, .. }) = &result {
            download.written = *done;
            download.total = *total;
            download.pending -= 1;
        }
        let queued = self.queue.pop_front()?;
        let event = result.unwrap_or_else(|e| queued.job.error(e));
        self.advance(queued, &event);
        Some(event)
    }

    fn handle(&mut self, queued: &mut Queued, reply: Reply) -> io::Result<Event> {
        let hash = queued.job.hash;
        if !queued.job.upload {
            return download_error(hash, reply);
        }
        match reply {
            Reply::Resume(h, offset) if h == hash => {
                let upload = queued
                    .upload
                    .as_mut()
                    .ok_or_else(|| invalid("Missing upload offer."))?;
                let total = upload.total;
                files::chunk_len(offset, total)?;
                if self.offered_upload == Some(hash) {
                    if upload
                        .offset
                        .map(|previous| previous + self.chunk_size() as u64)
                        != Some(offset)
                        || offset >= total
                    {
                        return Err(invalid("Upload stalled. Check the server copy and retry."));
                    }
                } else {
                    // Reoffering bytes this job already sent does not make their prefix suspect.
                    upload.resumed =
                        offset > 0 && (upload.resumed || upload.offset != Some(offset));
                    self.offered_upload = Some(hash);
                }
                upload.offset = Some(offset);
                Ok(Event::FileProgress {
                    hash,
                    done: offset,
                    total,
                    uploading: true,
                })
            }
            Reply::ProjectFull(h) if h == hash => Ok(Event::FileError {
                hash,
                uploading: true,
                reason: crate::storage_limits::PROJECT_FULL.into(),
            }),
            Reply::UploadFull(h) if h == hash => Ok(Event::FileError {
                hash,
                uploading: true,
                reason: crate::storage_limits::FULL.into(),
            }),
            Reply::Uploaded(h) if h == hash => Ok(Event::Uploaded { hash }),
            Reply::BadHash(h) if h == hash => Err(invalid(
                "Upload checksum failed. Check the source and upload again.",
            )),
            _ => Err(invalid("Unexpected file reply. Retry the transfer.")),
        }
    }

    fn start_download(&mut self, job: &Job) -> io::Result<Download> {
        let (chunks, replies) = mpsc::sync_channel(WINDOW as usize);
        let (tx, events) = mpsc::sync_channel(WINDOW as usize);
        let worker = thread::current();
        let stop = self.stop.clone();
        let hash = job.hash;
        let folder = job.path.clone();
        #[cfg(test)]
        let before_write = self.before_write.take();
        #[cfg(test)]
        let before_sync = self.before_sync.take();
        thread::Builder::new()
            .name("Moss download".into())
            .spawn(move || {
                let result = write_download(
                    &folder,
                    hash,
                    &stop,
                    replies,
                    |progress| {
                        tx.send(Ok(progress))
                            .map_err(|_| io::ErrorKind::Interrupted)?;
                        worker.unpark();
                        Ok(())
                    },
                    #[cfg(test)]
                    before_write,
                    #[cfg(test)]
                    before_sync,
                );
                let _ = tx.send(result);
                worker.unpark();
            })?;
        Ok(Download {
            chunks,
            events,
            pending: 0,
            retry_missing: false,
            written: 0,
            total: 0,
        })
    }
}

fn write_download(
    folder: &Path,
    hash: Hash,
    stop: &AtomicBool,
    replies: mpsc::Receiver<(Reply, usize)>,
    progress: impl Fn(Event) -> io::Result<()>,
    #[cfg(test)] mut before_write: Option<BeforeWrite>,
    #[cfg(test)] before_sync: Option<Box<dyn FnOnce() + Send>>,
) -> io::Result<Event> {
    fs::create_dir_all(folder)?;
    let path = folder.join(hex(&hash));
    let mut part = Partial::new(&path)?;
    let mut done = 0;
    let mut size = None;
    for (reply, limit) in replies {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let Reply::Chunk {
            hash: h,
            total,
            offset,
            bytes,
        } = reply
        else {
            return download_error(hash, reply);
        };
        if h != hash
            || offset != done
            || total != *size.get_or_insert(total)
            || bytes.len() != files::chunk_len(offset, total)?.min(limit)
        {
            return Err(invalid("Invalid download offset or size."));
        }
        #[cfg(test)]
        if let Some(hook) = &mut before_write {
            hook(offset)?;
        }
        part.file.write_all(&bytes)?;
        part.digest.update(&bytes);
        done += bytes.len() as u64;
        if done < total {
            progress(Event::FileProgress {
                hash,
                done,
                total,
                uploading: false,
            })?;
            continue;
        }
        if Hash::from(part.digest.finalize_reset()) != hash {
            return Err(invalid(
                "Download checksum failed. Check the server copy and retry.",
            ));
        }
        #[cfg(test)]
        if let Some(hook) = before_sync {
            hook();
        }
        file_sync::sync(&part.file)?;
        if stop.load(Ordering::Acquire) {
            break;
        }
        fs::rename(&part.path, &path)?;
        return Ok(Event::FileReady { hash, path });
    }
    Err(io::ErrorKind::Interrupted.into())
}

fn download_error(hash: Hash, reply: Reply) -> io::Result<Event> {
    match reply {
        Reply::BadHash(h) if h == hash => Err(invalid(
            "The server file is damaged. Ask a collaborator to upload it again.",
        )),
        Reply::Missing(h) if h == hash => Ok(Event::FileMissing { hash }),
        _ => Err(invalid("Unexpected file reply. Retry the transfer.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{sync::mpsc, thread, time::Duration};

    #[test]
    fn a_fast_link_keeps_full_chunks_during_playback() {
        let mut t = Transfers::default();
        t.enable_short_chunks(100_000);
        t.set_realtime(true);
        t.relay.as_mut().unwrap().recent.push_back(7_999);
        t.set_realtime(true);
        assert_eq!(t.window(), 1);
        assert_eq!(t.chunk_size(), CHUNK_SIZE);
    }

    /// Sends a file over a line with this round trip and speed. `held` says how much
    /// later the answer of a chunk comes. Answers how long it took, and the most bytes
    /// that were on their way in the second half.
    fn over_a_line(
        rtt_us: u64,
        bytes_per_ms: u64,
        file: u64,
        held: impl Fn(usize) -> u64,
    ) -> (Duration, u64) {
        let mut t = Transfers::default();
        t.enable_short_chunks(rtt_us);
        let start = Instant::now();
        let mut now = start;
        let mut line_is_free = start;
        let (mut sent, mut most, mut count) = (0, 0, 0);
        let mut on_their_way = VecDeque::new();
        while sent < file || !on_their_way.is_empty() {
            let window = t.window();
            while t.in_flight < window && sent < file {
                let bytes = t.chunk_size();
                t.relay.as_mut().unwrap().sent(now, bytes);
                t.in_flight += 1;
                sent += bytes as u64;
                line_is_free = line_is_free.max(now)
                    + Duration::from_micros(bytes as u64 * 1_000 / bytes_per_ms);
                let back = line_is_free + Duration::from_micros(rtt_us + held(count));
                on_their_way.push_back((back, bytes as u64));
                count += 1;
            }
            let waiting: u64 = on_their_way.iter().map(|(_, bytes)| bytes).sum();
            if sent > file / 2 {
                most = most.max(waiting);
            }
            let (back, _) = on_their_way.pop_front().unwrap();
            now = now.max(back);
            t.in_flight -= 1;
            t.relay.as_mut().unwrap().answered(now, 0);
        }
        (now - start, most)
    }

    #[test]
    fn a_chunk_that_is_held_up_does_not_slow_down_the_whole_file() {
        for (rtt_us, bytes_per_ms) in [
            (24_000, 8_000),
            (193_000, 8_000),
            (193_000, 43),
            (1_000, 50_000),
        ] {
            let file = bytes_per_ms * 20_000;
            let (smooth, _) = over_a_line(rtt_us, bytes_per_ms, file, |_| 0);
            let line = format!("{rtt_us} µs, {bytes_per_ms} bytes per ms: {smooth:?}");
            assert!(smooth < Duration::from_secs(24), "{line}");
            for late in [0, 1, 2, 9] {
                let held = |n| if n == late { 60_000 } else { 0 };
                let (time, _) = over_a_line(rtt_us, bytes_per_ms, file, held);
                assert!(
                    time < smooth + Duration::from_secs(2),
                    "{line}, {late}: {time:?}"
                );
            }
        }
    }

    #[test]
    fn answers_that_come_unevenly_do_not_leave_the_line_idle() {
        for (rtt_us, bytes_per_ms) in [(24_000, 8_000), (193_000, 8_000), (60_000, 3_000)] {
            let held = |n: usize| (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) % 40_000;
            let (time, _) = over_a_line(rtt_us, bytes_per_ms, bytes_per_ms * 20_000, held);
            assert!(
                time < Duration::from_secs(24),
                "{rtt_us} µs, {bytes_per_ms}: {time:?}"
            );
        }
    }

    #[test]
    fn only_about_a_round_trip_of_data_is_on_its_way() {
        for (rtt_us, bytes_per_ms) in [
            (24_000, 8_000),
            (193_000, 8_000),
            (193_000, 43),
            (193_000, 1_000),
        ] {
            let (_, most) = over_a_line(rtt_us, bytes_per_ms, bytes_per_ms * 20_000, |_| 0);
            // A chunk is being sent and another one waits, beside what the line holds.
            let chunk = if bytes_per_ms > 4_000 {
                CHUNK_SIZE
            } else {
                files::SHORT_CHUNK
            };
            let limit = (rtt_us + Relay::MARGIN_US) * bytes_per_ms / 1_000 + 2 * chunk as u64;
            assert!(
                most <= limit,
                "{rtt_us} µs, {bytes_per_ms}: {most} > {limit}"
            );
        }
    }

    #[test]
    fn playback_uses_short_chunks_again_when_the_line_slows_down() {
        for upload in [true, false] {
            let mut t = Transfers::default();
            t.enable_short_chunks(100_000);
            t.set_realtime(true);
            let mut now = Instant::now();
            for us in [4_000, 4_000, 160_000, 160_000, 160_000] {
                assert_eq!(t.window(), 1);
                let bytes = t.chunk_size();
                let relay = t.relay.as_mut().unwrap();
                relay.sent(now, if upload { bytes } else { 0 });
                now += Duration::from_micros(100_000 + us * (bytes / files::SHORT_CHUNK) as u64);
                relay.answered(now, if upload { 0 } else { bytes });
            }
            assert_eq!(t.window(), 1);
            assert_eq!(t.chunk_size(), files::SHORT_CHUNK);
        }
    }

    #[test]
    fn room_allows_only_one_upload_and_switches_stride_after_the_ack() {
        let temp = crate::tests::Temp::new();
        let path = temp.0.join("take");
        let hash = [3; 32];
        fs::write(&path, vec![7; 4 * CHUNK_SIZE]).unwrap();
        let mut t = Transfers::default();
        t.enable_short_chunks(300_000);
        t.set_realtime(true);
        t.push(Job {
            hash,
            path,
            upload: true,
        });
        assert!(matches!(t.request(), Some(Ok(Request::Offer { .. }))));
        t.receive(Reply::Resume(hash, 0)).unwrap();
        let size = files::SHORT_CHUNK as u64;
        for n in 0..2 {
            assert!(
                matches!(t.request(), Some(Ok(Request::Put { offset, bytes, .. }))
                if offset == n * size && bytes.len() == files::SHORT_CHUNK)
            );
            assert!(t.request().is_none());
            if n == 0 {
                // A slow link keeps the short stride.
                t.relay.as_mut().unwrap().sent[0].at -= Duration::from_millis(350);
            } else {
                // Even a faster estimate must wait for the pending reply.
                t.relay.as_mut().unwrap().recent.push_back(1_000);
                t.set_realtime(false);
                assert!(t.request().is_none());
            }
            t.receive(Reply::Resume(hash, (n + 1) * size)).unwrap();
        }
        for n in 0..2 {
            assert!(
                matches!(t.request(), Some(Ok(Request::Put { offset, bytes, .. }))
                if offset == 2 * size + n * CHUNK_SIZE as u64 && bytes.len() == CHUNK_SIZE)
            );
        }
    }

    #[test]
    fn a_lost_upload_retries_a_bad_prefix_before_the_next_small_file() {
        let temp = crate::tests::Temp::new();
        let mut t = Transfers::default();
        t.enable_short_chunks(0);
        let hash = [1; 32];
        let short = files::SHORT_CHUNK;
        for (n, len) in [(1, short + 7), (2, 1), (3, 0), (4, 5)] {
            let path = temp.0.join(n.to_string());
            fs::write(&path, vec![n; len]).unwrap();
            t.push(Job {
                hash: [n; 32],
                path,
                upload: true,
            });
        }
        let offer = |t: &mut Transfers, hash, offset| {
            assert!(matches!(t.request(), Some(Ok(Request::Offer {hash: h, ..})) if h == hash));
            t.receive(Reply::Resume(hash, offset)).unwrap();
        };
        let put = |t: &mut Transfers, at, len| {
            assert!(
                matches!(t.request(), Some(Ok(Request::Put {offset, bytes, ..}))
                if offset == at && bytes.len() == len)
            );
        };
        offer(&mut t, hash, 0);
        put(&mut t, 0, short);
        t.reconnect();
        t.enable_short_chunks(0);
        offer(&mut t, hash, short as u64);
        put(&mut t, short as u64, 7);
        assert!(t.receive(Reply::Available([2; 32])).unwrap().is_none());
        assert!(t.receive(Reply::BadHash(hash)).unwrap().is_none());
        offer(&mut t, hash, 0);
        put(&mut t, 0, short);
        t.receive(Reply::Resume(hash, short as u64)).unwrap();
        put(&mut t, short as u64, 7);
        t.receive(Reply::Uploaded(hash)).unwrap();
        for (n, len) in [(2, 1), (3, 0), (4, 5)] {
            let hash = [n; 32];
            offer(&mut t, hash, 0);
            put(&mut t, 0, len);
            assert!(
                matches!(t.receive(Reply::Uploaded(hash)).unwrap(), Some(Event::Uploaded { hash: h }) if h == hash)
            );
        }
        assert_eq!(t.outstanding(), 0);
        assert!(t.request().is_none());
    }

    #[test]
    fn hard_links_are_refused_before_the_offer_and_on_resume() {
        let temp = crate::tests::Temp::new();
        let original = temp.0.join("original");
        fs::write(&original, b"private").unwrap();
        for resume in [false, true] {
            let path = temp.0.join("take.wav");
            let hash = [5; 32];
            let mut t = Transfers::default();
            t.push(Job {
                hash,
                path: path.clone(),
                upload: true,
            });
            if resume {
                fs::write(&path, b"private").unwrap();
                assert!(matches!(t.request(), Some(Ok(Request::Offer { .. }))));
                t.receive(Reply::Resume(hash, 0)).unwrap();
                fs::remove_file(&path).unwrap();
            }
            fs::hard_link(&original, &path).unwrap();
            assert!(
                matches!(t.request(), Some(Err(Event::FileError { hash: h, reason, uploading: true }))
                if h == hash && reason == "take.wav is linked to another file and was not shared.")
            );
            assert!(t.request().is_none());
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn failed_chunk_does_not_advance_progress_or_lose_the_next_job() {
        use crate::tests::disk_event;
        let temp = crate::tests::Temp::new();
        let mut t = Transfers {
            before_write: Some(Box::new(|offset| {
                if offset > 0 {
                    return Err(io::ErrorKind::StorageFull.into());
                }
                Ok(())
            })),
            ..Transfers::default()
        };
        let hash = [1; 32];
        let next = [2; 32];
        for hash in [hash, next] {
            t.push(Job {
                hash,
                path: temp.0.clone(),
                upload: false,
            });
        }
        let chunk = |n| Reply::Chunk {
            hash,
            total: 12 * CHUNK_SIZE as u64,
            offset: n * CHUNK_SIZE as u64,
            bytes: vec![0; CHUNK_SIZE],
        };
        t.request().unwrap().unwrap();
        t.receive(chunk(0)).unwrap();
        assert!(
            matches!(disk_event(&mut t), Event::FileProgress { done, .. } if done == CHUNK_SIZE as u64)
        );
        for _ in 0..WINDOW {
            t.request().unwrap().unwrap();
        }
        t.receive(chunk(1)).unwrap();
        assert!(t.request().is_none(), "writes count towards the window");
        assert!(matches!(disk_event(&mut t), Event::FileError { hash: h, .. } if h == hash));
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
        for n in 2..=WINDOW {
            assert!(t.request().is_none());
            assert!(t.receive(chunk(n)).unwrap().is_none());
        }
        assert!(matches!(t.request(), Some(Ok(Request::Get { hash: h, offset: 0 })) if h == next));
    }

    #[test]
    fn final_disk_sync_leaves_the_heartbeat_worker_free() {
        let temp = crate::tests::Temp::new();
        let hash = Sha256::digest(b"x").into();
        let (started, thread_id) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let timeout = crate::tests::LIMIT;
        let mut t = Transfers {
            before_sync: Some(Box::new(move || {
                started.send(thread::current().id()).unwrap();
                let _ = wait.recv_timeout(timeout);
            })),
            ..Transfers::default()
        };
        t.push(Job {
            hash,
            path: temp.0.clone(),
            upload: false,
        });
        t.request().unwrap().unwrap();
        let event = t
            .receive(Reply::Chunk {
                hash,
                total: 1,
                offset: 0,
                bytes: vec![b'x'],
            })
            .unwrap();
        assert_ne!(
            thread_id.recv_timeout(timeout).unwrap(),
            thread::current().id()
        );
        assert!(event.is_none());
        assert!(t.request().is_none());
        assert!(!temp.0.join(hex(&hash)).exists());
        t.reconnect();
        assert!(t.request().is_none());
        release.send(()).unwrap();
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(event) = t.finished() {
                assert!(matches!(event, Event::FileReady { .. }));
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::park_timeout(Duration::from_millis(10));
        }
    }

    fn queue_upload(t: &mut Transfers, folder: &Path, hash: Hash, size: usize) {
        let path = folder.join(hex(&hash));
        fs::write(&path, vec![7; size]).unwrap();
        t.push(Job {
            hash,
            path,
            upload: true,
        });
    }

    #[test]
    fn a_smaller_upload_passes_after_pending_chunks_and_the_take_resumes() {
        let temp = crate::tests::Temp::new();
        let (take, small, equal) = ([1; 32], [2; 32], [3; 32]);
        let chunk = CHUNK_SIZE as u64;
        let mut t = Transfers::default();
        let offer = |t: &mut Transfers, file, offset| {
            assert!(matches!(t.request(), Some(Ok(Request::Offer { hash, .. })) if hash == file));
            t.receive(Reply::Resume(file, offset)).unwrap();
        };
        let put = |t: &mut Transfers, file, at| {
            assert!(
                matches!(t.request(), Some(Ok(Request::Put { hash, offset, .. }))
                if hash == file && offset == at)
            );
        };
        queue_upload(&mut t, &temp.0, take, 4 * CHUNK_SIZE);
        offer(&mut t, take, 0);
        put(&mut t, take, 0);
        queue_upload(&mut t, &temp.0, equal, 3 * CHUNK_SIZE);
        assert!(t.request().is_none());
        t.receive(Reply::Resume(take, chunk)).unwrap();
        assert!(matches!(t.request(), Some(Err(Event::UploadDeferred { hash })) if hash == equal));
        put(&mut t, take, chunk);
        queue_upload(&mut t, &temp.0, small, 10);
        assert!(t.request().is_none());
        t.receive(Reply::Resume(take, 2 * chunk)).unwrap();

        offer(&mut t, small, 0);
        put(&mut t, small, 0);
        let other_way = [4; 32];
        t.push(Job {
            hash: other_way,
            path: temp.0.clone(),
            upload: false,
        });
        t.turn_ends = Some(Instant::now());
        assert_eq!(
            t.receive(Reply::Uploaded(small)).unwrap(),
            Some(Event::Uploaded { hash: small })
        );
        assert!(
            matches!(t.request(), Some(Ok(Request::Get { hash, offset: 0 })) if hash == other_way)
        );
        t.receive(Reply::Missing(other_way)).unwrap();
        offer(&mut t, take, 2 * chunk);
        put(&mut t, take, 2 * chunk);
        t.receive(Reply::Resume(take, 3 * chunk)).unwrap();
        put(&mut t, take, 3 * chunk);
        assert_eq!(
            t.receive(Reply::Uploaded(take)).unwrap(),
            Some(Event::Uploaded { hash: take })
        );
        offer(&mut t, equal, 0);
    }

    #[test]
    fn an_upload_that_grew_while_queued_cannot_pass_the_recording() {
        let temp = crate::tests::Temp::new();
        let (take, changed) = ([1; 32], [2; 32]);
        let mut t = Transfers::default();
        queue_upload(&mut t, &temp.0, take, 2 * CHUNK_SIZE);
        assert!(matches!(t.request(), Some(Ok(Request::Offer { .. }))));
        t.receive(Reply::Resume(take, 0)).unwrap();
        queue_upload(&mut t, &temp.0, changed, 1);
        fs::write(temp.0.join(hex(&changed)), vec![7; 3 * CHUNK_SIZE]).unwrap();
        assert!(matches!(
            t.request(),
            Some(Err(Event::FileError { hash, uploading: true, reason }))
                if hash == changed && reason.contains("The file changed during upload.")
        ));
        assert!(
            matches!(t.request(), Some(Ok(Request::Put { hash, offset: 0, .. })) if hash == take)
        );
    }

    #[test]
    fn a_deferred_upload_can_pass_when_the_server_lost_the_recordings_prefix() {
        let temp = crate::tests::Temp::new();
        let (take, waiting) = ([1; 32], [2; 32]);
        let mut t = Transfers::default();
        queue_upload(&mut t, &temp.0, take, 2 * CHUNK_SIZE);
        assert!(matches!(t.request(), Some(Ok(Request::Offer { hash, .. })) if hash == take));
        t.receive(Reply::Resume(take, CHUNK_SIZE as u64)).unwrap();
        queue_upload(&mut t, &temp.0, waiting, CHUNK_SIZE);
        assert!(
            matches!(t.request(), Some(Err(Event::UploadDeferred { hash })) if hash == waiting)
        );
        t.reconnect();
        assert!(matches!(t.request(), Some(Ok(Request::Offer { hash, .. })) if hash == take));
        t.receive(Reply::Resume(take, 0)).unwrap();
        assert!(matches!(t.request(), Some(Ok(Request::Offer { hash, .. })) if hash == waiting));
    }

    #[test]
    fn a_smaller_download_passes_and_both_parts_survive_reconnect() {
        let temp = crate::tests::Temp::new();
        let take = vec![7; CHUNK_SIZE * 5];
        let small = vec![8; CHUNK_SIZE + 10];
        let equal = vec![9; CHUNK_SIZE * 3];
        let mut t = Transfers::default();
        let download = |t: &mut Transfers, data: &[u8]| {
            let hash = Hash::from(Sha256::digest(data));
            t.push(Job {
                hash,
                path: temp.0.clone(),
                upload: false,
            });
        };
        let get = |t: &mut Transfers, data: &[u8], at: usize| {
            let file = Hash::from(Sha256::digest(data));
            assert!(
                matches!(t.request(), Some(Ok(Request::Get { hash, offset }))
                if hash == file && offset == at as u64)
            );
        };
        let reply = |t: &mut Transfers, data: &[u8], at: usize| {
            let end = (at + CHUNK_SIZE).min(data.len());
            t.receive(Reply::Chunk {
                hash: Sha256::digest(data).into(),
                total: data.len() as u64,
                offset: at as u64,
                bytes: data[at..end].to_vec(),
            })
            .unwrap()
        };
        let chunk = |t: &mut Transfers, data: &[u8], at| {
            assert!(reply(t, data, at).is_none());
            crate::tests::disk_event(t)
        };
        download(&mut t, &take);
        get(&mut t, &take, 0);
        chunk(&mut t, &take, 0);
        get(&mut t, &take, CHUNK_SIZE);
        download(&mut t, &equal);
        assert!(t.request().is_none());
        assert!(reply(&mut t, &take, CHUNK_SIZE).is_none());
        assert!(t.request().is_none());
        crate::tests::disk_event(&mut t);
        get(&mut t, &equal, 0);
        assert_eq!(
            reply(&mut t, &equal, 0),
            Some(Event::DownloadDeferred {
                hash: Sha256::digest(&equal).into(),
            })
        );
        download(&mut t, &small);
        get(&mut t, &small, 0);
        chunk(&mut t, &small, 0);
        get(&mut t, &small, CHUNK_SIZE);
        t.reconnect();
        get(&mut t, &small, CHUNK_SIZE);
        let assert_ready = |event, expected: &[u8]| {
            let Event::FileReady { path, .. } = event else {
                panic!("{event:?}");
            };
            assert_eq!(fs::read(path).unwrap().as_slice(), expected);
        };
        assert_ready(chunk(&mut t, &small, CHUNK_SIZE), &small);
        for (data, offsets) in [(&take, 2..5), (&equal, 0..3)] {
            for n in offsets {
                let at = n * CHUNK_SIZE;
                get(&mut t, data, at);
                let event = chunk(&mut t, data, at);
                if at + CHUNK_SIZE == data.len() {
                    assert_ready(event, data);
                } else {
                    assert!(matches!(event, Event::FileProgress { .. }));
                }
            }
        }
        assert!(t.request().is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_download_is_published_when_the_disk_needs_an_ordinary_flush() {
        use crate::file_sync::with_full_sync_error;

        let temp = crate::tests::Temp::new();
        let hash = Hash::from(Sha256::digest(b"x"));
        let path = temp.0.join(hex(&hash));
        let download = |error| {
            let (chunks, replies) = mpsc::channel();
            chunks
                .send((
                    Reply::Chunk {
                        hash,
                        total: 1,
                        offset: 0,
                        bytes: vec![b'x'],
                    },
                    1,
                ))
                .unwrap();
            drop(chunks);
            with_full_sync_error(error, || {
                write_download(
                    &temp.0,
                    hash,
                    &AtomicBool::new(false),
                    replies,
                    |_| Ok(()),
                    None,
                    None,
                )
            })
        };

        assert!(matches!(
            download(io::ErrorKind::StorageFull),
            Err(error) if error.kind() == io::ErrorKind::StorageFull
        ));
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
        assert!(matches!(
            download(io::ErrorKind::Unsupported).unwrap(),
            Event::FileReady { hash: saved, path: published } if saved == hash && published == path
        ));
        assert_eq!(fs::read(path).unwrap(), b"x");
    }

    #[test]
    fn a_download_does_not_wait_for_a_long_upload() {
        const CHUNK: u64 = CHUNK_SIZE as u64;
        const CHUNKS: u64 = 40;
        let temp = crate::tests::Temp::new();
        let path = temp.0.join("take");
        fs::write(&path, vec![7; CHUNKS as usize * CHUNK_SIZE]).unwrap();
        let take = [1; 32];
        let first = Hash::from(Sha256::digest([7; 100]));
        let second = [8; 32];
        let mut t = Transfers::default();
        t.push(Job {
            hash: take,
            path,
            upload: true,
        });
        let offer = |t: &mut Transfers, at| {
            assert!(matches!(t.request(), Some(Ok(Request::Offer { hash, .. })) if hash == take));
            t.receive(Reply::Resume(take, at * CHUNK)).unwrap();
        };
        let put = |t: &mut Transfers, n| {
            assert!(
                matches!(t.request(), Some(Ok(Request::Put { offset, .. })) if offset == n * CHUNK),
                "{n}"
            );
        };
        let get = |t: &mut Transfers, file| {
            assert!(
                matches!(t.request(), Some(Ok(Request::Get { hash, offset: 0 })) if hash == file)
            );
        };
        let is_over = Some(Instant::now());
        offer(&mut t, 0);
        for n in 0..8 {
            put(&mut t, n);
        }
        for hash in [first, second] {
            t.push(Job {
                hash,
                path: temp.0.clone(),
                upload: false,
            });
        }
        t.receive(Reply::Resume(take, CHUNK)).unwrap();
        // Its turn goes on.
        put(&mut t, 8);
        t.turn_ends = is_over;
        for n in 2..10 {
            // Replies come in the order of the requests, so all of them have to be in.
            assert!(t.request().is_none());
            t.receive(Reply::Resume(take, n * CHUNK)).unwrap();
        }
        get(&mut t, first);
        // A turn ends with its file, so the upload does not get only what is left of it.
        t.turn_ends = is_over;
        assert!(t.request().is_none());
        t.receive(Reply::Chunk {
            hash: first,
            total: 100,
            offset: 0,
            bytes: vec![7; 100],
        })
        .unwrap();
        let event = crate::tests::disk_event(&mut t);
        assert!(matches!(event, Event::FileReady { .. }), "{event:?}");
        // The upload goes on where it was.
        for n in 9..17 {
            put(&mut t, n);
        }
        for n in 10..18 {
            t.receive(Reply::Resume(take, n * CHUNK)).unwrap();
        }
        t.turn_ends = is_over;
        get(&mut t, second);
        // A new connection knows nothing of the upload.
        t.reconnect();
        get(&mut t, second);
        t.receive(Reply::Missing(second)).unwrap();
        offer(&mut t, 17);
        for n in 17..CHUNKS {
            put(&mut t, n);
            t.receive(match n + 1 {
                CHUNKS => Reply::Uploaded(take),
                next => Reply::Resume(take, next * CHUNK),
            })
            .unwrap();
        }
        assert!(t.request().is_none());
        assert_eq!(t.outstanding(), 0);
    }

    #[test]
    fn a_download_that_made_way_goes_on_where_it_was() {
        const CHUNK: u64 = CHUNK_SIZE as u64;
        let temp = crate::tests::Temp::new();
        let bytes = vec![7; 4 * CHUNK_SIZE];
        let long = Hash::from(Sha256::digest(&bytes));
        let settings = [[1; 32], [2; 32]];
        let mut t = Transfers::default();
        t.push(Job {
            hash: long,
            path: temp.0.join("in"),
            upload: false,
        });
        for hash in settings {
            let path = temp.0.join(hex(&hash));
            fs::write(&path, [3; 5]).unwrap();
            t.push(Job {
                hash,
                path,
                upload: true,
            });
        }
        let get = |t: &mut Transfers, n| {
            assert!(
                matches!(t.request(), Some(Ok(Request::Get { hash, offset }))
                if hash == long && offset == n * CHUNK),
                "{n}"
            );
        };
        let chunk = |t: &mut Transfers, n| {
            let reply = Reply::Chunk {
                hash: long,
                total: 4 * CHUNK,
                offset: n * CHUNK,
                bytes: vec![7; CHUNK_SIZE],
            };
            assert!(t.receive(reply).unwrap().is_none());
            crate::tests::disk_event(t)
        };
        let send = |t: &mut Transfers, file| {
            assert!(matches!(t.request(), Some(Ok(Request::Offer { hash, .. })) if hash == file));
            t.receive(Reply::Resume(file, 0)).unwrap();
            assert!(matches!(t.request(), Some(Ok(Request::Put { hash, .. })) if hash == file));
            t.receive(Reply::Uploaded(file)).unwrap();
        };
        get(&mut t, 0);
        chunk(&mut t, 0);
        get(&mut t, 1);
        get(&mut t, 2);
        t.turn_ends = Some(Instant::now());
        for n in 1..3 {
            // Replies come in the order of the requests, so all of them have to be in.
            assert!(t.request().is_none());
            chunk(&mut t, n);
        }
        send(&mut t, settings[0]);
        // Its turn has only begun, so the other one waits.
        get(&mut t, 3);
        // A new connection asks again for what was on its way.
        t.reconnect();
        t.turn_ends = Some(Instant::now());
        send(&mut t, settings[1]);
        get(&mut t, 3);
        let event = chunk(&mut t, 3);
        let Event::FileReady { path, .. } = event else {
            panic!("{event:?}");
        };
        assert!(fs::read(path).unwrap() == bytes);
        assert!(t.request().is_none());
        assert_eq!(t.outstanding(), 0);
    }

    #[test]
    fn the_pace_of_one_direction_does_not_count_for_the_other() {
        let temp = crate::tests::Temp::new();
        let path = temp.0.join("take");
        fs::write(&path, vec![7; 4 * CHUNK_SIZE]).unwrap();
        let mut t = Transfers::default();
        t.enable_short_chunks(100_000);
        for (n, upload) in [(1, false), (2, true)] {
            t.push(Job {
                hash: [n; 32],
                path: path.clone(),
                upload,
            });
        }
        let relay = t.relay.as_mut().unwrap();
        relay.recent.push_back(1_000);
        relay.window = WINDOW;
        assert_eq!((t.window(), t.chunk_size()), (WINDOW, CHUNK_SIZE));
        t.turn_ends = Some(Instant::now());
        assert!(matches!(t.request(), Some(Ok(Request::Offer { .. }))));
        assert_eq!((t.window(), t.chunk_size()), (1, files::SHORT_CHUNK));
    }

    fn files_taking_turns(folder: &Path, download_us: u64) -> Transfers {
        let mut t = Transfers::default();
        t.enable_short_chunks(150_000);
        t.push(Job {
            hash: [1; 32],
            path: folder.join("in"),
            upload: false,
        });
        queue_upload(&mut t, folder, [2; 32], 4 * CHUNK_SIZE);
        assert!(matches!(
            t.request(),
            Some(Ok(Request::GetShort { offset: 0, .. }))
        ));
        answer_download(&mut t, 0, files::SHORT_CHUNK);
        assert!(matches!(
            crate::tests::disk_event(&mut t),
            Event::FileProgress { .. }
        ));
        let relay = t.relay.as_mut().unwrap();
        relay.recent.clear();
        relay.recent.push_back(download_us);
        relay.window = 4;

        t.turn_ends = Some(Instant::now());
        assert!(matches!(t.request(), Some(Ok(Request::Offer { .. }))));
        t.receive(Reply::Resume([2; 32], 0)).unwrap();
        let relay = t.relay.as_mut().unwrap();
        relay.recent.push_back(1_000);
        relay.window = WINDOW;
        t.turn_ends = Some(Instant::now() + crate::tests::LIMIT);
        t
    }

    fn answer_download(t: &mut Transfers, offset: u64, bytes: usize) {
        assert!(
            t.receive(Reply::Chunk {
                hash: [1; 32],
                total: 8 * CHUNK_SIZE as u64,
                offset,
                bytes: vec![7; bytes],
            })
            .unwrap()
            .is_none()
        );
    }

    fn miss_download(t: &mut Transfers) {
        assert!(t.receive(Reply::Missing([1; 32])).unwrap().is_none());
        assert!(matches!(
            crate::tests::disk_event(t),
            Event::FileMissing { .. }
        ));
    }

    #[test]
    fn two_files_resume_at_their_own_pace() {
        let temp = crate::tests::Temp::new();
        let mut t = files_taking_turns(&temp.0, 40_000);
        t.set_round_trip(120_000);
        t.turn_ends = Some(Instant::now());
        let short = files::SHORT_CHUNK as u64;
        for n in 1..=4 {
            assert!(matches!(
                t.request(), Some(Ok(Request::GetShort { offset, .. })) if offset == n * short
            ));
            t.turn_ends = Some(Instant::now() + crate::tests::LIMIT);
        }
        assert!(t.request().is_none());
        assert_eq!(t.relay.as_ref().unwrap().rtt_us, 120_000);

        t.turn_ends = Some(Instant::now());
        for n in 1..=4 {
            assert!(t.request().is_none());
            answer_download(&mut t, n * short, files::SHORT_CHUNK);
        }
        assert!(t.request().is_none());
        for _ in 0..4 {
            assert!(matches!(
                crate::tests::disk_event(&mut t),
                Event::FileProgress { .. }
            ));
        }
        for n in 0..2 {
            assert!(matches!(
                t.request(), Some(Ok(Request::Put { offset, bytes, .. }))
                if offset == n * CHUNK_SIZE as u64 && bytes.len() == CHUNK_SIZE
            ));
            t.turn_ends = Some(Instant::now() + crate::tests::LIMIT);
        }
        for n in 1..=2 {
            t.receive(Reply::Resume([2; 32], n * CHUNK_SIZE as u64))
                .unwrap();
        }
        t.turn_ends = Some(Instant::now());
        assert!(matches!(
            t.request(),
            Some(Ok(Request::Get { .. } | Request::GetShort { .. }))
        ));
        miss_download(&mut t);
        assert!(matches!(
            t.request(), Some(Ok(Request::Put { offset, bytes, .. }))
            if offset == 2 * CHUNK_SIZE as u64 && bytes.len() == CHUNK_SIZE
        ));
    }

    #[test]
    fn a_short_download_stays_short_after_a_full_upload_turn() {
        let temp = crate::tests::Temp::new();
        let mut t = files_taking_turns(&temp.0, 10_000);
        assert!(matches!(
            t.request(), Some(Ok(Request::Put { bytes, .. })) if bytes.len() == CHUNK_SIZE
        ));
        t.receive(Reply::Resume([2; 32], CHUNK_SIZE as u64))
            .unwrap();

        t.turn_ends = Some(Instant::now());
        assert!(matches!(
            t.request(), Some(Ok(Request::GetShort { offset, .. }))
            if offset == files::SHORT_CHUNK as u64
        ));
        miss_download(&mut t);
    }

    #[test]
    fn a_full_download_stays_full_after_a_short_upload_turn() {
        let temp = crate::tests::Temp::new();
        let mut t = files_taking_turns(&temp.0, 1_000);
        t.relay.as_mut().unwrap().recent[0] = 40_000;
        t.turn_ends = Some(Instant::now());
        let offset = files::SHORT_CHUNK as u64;
        assert!(matches!(
            t.request(), Some(Ok(Request::Get { offset: at, .. })) if at == offset
        ));
        answer_download(&mut t, offset, CHUNK_SIZE);
        assert!(matches!(
            crate::tests::disk_event(&mut t),
            Event::FileProgress { .. }
        ));
        let relay = t.relay.as_mut().unwrap();
        relay.recent.clear();
        relay.recent.push_back(10_000);

        t.turn_ends = Some(Instant::now());
        assert!(matches!(
            t.request(), Some(Ok(Request::Put { bytes, .. })) if bytes.len() == files::SHORT_CHUNK
        ));
        t.receive(Reply::Resume([2; 32], offset)).unwrap();

        t.turn_ends = Some(Instant::now());
        assert!(matches!(
            t.request(), Some(Ok(Request::Get { offset: at, .. })) if at == offset + CHUNK_SIZE as u64
        ));
        miss_download(&mut t);
    }

    #[test]
    fn realtime_transfers_start_with_short_chunks_in_both_directions() {
        let temp = crate::tests::Temp::new();
        let mut t = files_taking_turns(&temp.0, 1_000);
        assert!(matches!(
            t.request(), Some(Ok(Request::Put { bytes, .. })) if bytes.len() == CHUNK_SIZE
        ));
        t.set_realtime(true);
        assert!(t.relay.as_ref().unwrap().sent.is_empty());
        assert!(t.request().is_none());
        t.receive(Reply::Resume([2; 32], CHUNK_SIZE as u64))
            .unwrap();
        assert!(matches!(
            t.request(), Some(Ok(Request::Put { offset, bytes, .. }))
            if offset == CHUNK_SIZE as u64 && bytes.len() == files::SHORT_CHUNK
        ));
        assert!(t.request().is_none());
        let offset = (CHUNK_SIZE + files::SHORT_CHUNK) as u64;
        t.receive(Reply::Resume([2; 32], offset)).unwrap();

        t.turn_ends = Some(Instant::now());
        assert!(matches!(
            t.request(), Some(Ok(Request::GetShort { offset, .. }))
            if offset == files::SHORT_CHUNK as u64
        ));
        assert_eq!(t.window(), 1);
        miss_download(&mut t);
    }

    #[test]
    fn a_new_connection_measures_both_directions_again() {
        let temp = crate::tests::Temp::new();
        let mut t = files_taking_turns(&temp.0, 1_000);
        t.reconnect();
        t.enable_short_chunks(100_000);
        assert!(matches!(t.request(), Some(Ok(Request::Offer { .. }))));
        t.receive(Reply::Resume([2; 32], 0)).unwrap();
        assert_eq!((t.window(), t.chunk_size()), (1, files::SHORT_CHUNK));

        t.turn_ends = Some(Instant::now());
        assert!(matches!(
            t.request(), Some(Ok(Request::GetShort { offset, .. }))
            if offset == files::SHORT_CHUNK as u64
        ));
        assert_eq!(t.window(), 1);
        miss_download(&mut t);
    }

    #[test]
    fn slow_replies_replace_the_pace_from_a_previous_turn() {
        let temp = crate::tests::Temp::new();
        let mut t = files_taking_turns(&temp.0, 1_000);
        t.turn_ends = Some(Instant::now());
        let offset = files::SHORT_CHUNK as u64;
        assert!(matches!(
            t.request(), Some(Ok(Request::Get { offset: at, .. })) if at == offset
        ));
        answer_download(&mut t, offset, CHUNK_SIZE);
        assert!(matches!(
            crate::tests::disk_event(&mut t),
            Event::FileProgress { .. }
        ));

        let relay = t.relay.as_mut().unwrap();
        let mut now = Instant::now();
        for _ in 0..Relay::RECENT {
            relay.sent(now, 0);
            now += Duration::from_secs(1);
            relay.answered(now, CHUNK_SIZE);
        }
        assert!(t.window() < 4);
        assert_eq!(t.chunk_size(), files::SHORT_CHUNK);
        t.turn_ends = Some(Instant::now() + crate::tests::LIMIT);
        assert!(matches!(t.request(), Some(Ok(Request::GetShort { .. }))));
        miss_download(&mut t);
    }

    #[test]
    fn an_upload_that_made_way_is_sent_again_only_once() {
        let temp = crate::tests::Temp::new();
        let path = temp.0.join("take");
        fs::write(&path, vec![7; 2 * CHUNK_SIZE]).unwrap();
        let (take, other) = ([1; 32], [2; 32]);
        for is_resumed in [false, true] {
            let mut t = Transfers::default();
            t.push(Job {
                hash: take,
                path: path.clone(),
                upload: true,
            });
            // Makes way before each of its requests but the first.
            let make_way = |t: &mut Transfers| {
                t.push(Job {
                    hash: other,
                    path: temp.0.clone(),
                    upload: false,
                });
                t.turn_ends = Some(Instant::now());
                assert!(matches!(t.request(), Some(Ok(Request::Get { .. }))));
                t.receive(Reply::Missing(other)).unwrap();
                t.missing.clear();
            };
            let mut offers = 0;
            let error = loop {
                let reply = match t.request().unwrap().unwrap() {
                    Request::Offer { .. } => {
                        offers += 1;
                        let is_part_there = is_resumed && offers == 1;
                        Reply::Resume(take, if is_part_there { CHUNK_SIZE as u64 } else { 0 })
                    }
                    Request::Put { offset: 0, .. } => Reply::Resume(take, CHUNK_SIZE as u64),
                    Request::Put { .. } => Reply::BadHash(take),
                    _ => unreachable!(),
                };
                match t.receive(reply).unwrap() {
                    Some(Event::FileProgress { .. }) | None => make_way(&mut t),
                    Some(event) => break event,
                }
            };
            assert!(matches!(error, Event::FileError { hash, .. } if hash == take));
            assert_eq!(offers, 1 + usize::from(is_resumed));
            assert!(t.request().is_none());
        }
    }
}
