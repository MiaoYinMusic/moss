//! Keep up to eight chunks in flight. Missing files yield their turn until
//! Available or a new connection. A reconnect repeats the upload offer.
//!
//! One file is on its way at a time, because replies come in the order of the
//! requests. If another waits to go the other way, the one in front makes way after its
//! [`TURN`], once all replies are in. Both keep their place, so it goes on with the next chunk.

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
use crate::{CHUNK_SIZE, Event, Hash, files, hex};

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
    queue: VecDeque<Job>,
    missing: Vec<Job>,
    in_flight: u64,
    in_room: bool,
    in_call: bool,
    short: bool,
    relay: Option<Relay>,
    // A local disk failure can leave replies queued for the previous job.
    draining: bool,
    upload_offset: Option<u64>,
    offered: Option<u64>,
    resumed: bool,
    retried: bool,
    /// When the file in front has to make way for one that goes the other way.
    turn_ends: Option<Instant>,
    download: Option<Download>,
}

// Entering the room cannot recall bytes already in the relay. Send the first
// short chunk on its own, then keep about one round trip of data in flight.
// Grow gradually so the first burst cannot bury a Play command. Every chunk is
// timed: one that was held up somewhere must not slow down the whole file.
struct Relay {
    rtt_us: u64,
    sent: VecDeque<Sent>,
    /// File bytes that were answered.
    answered: u64,
    /// What the line needed for a short chunk, for the latest chunks.
    recent: VecDeque<u64>,
    window: u64,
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

    fn new(rtt_us: u64) -> Self {
        Self {
            rtt_us,
            sent: VecDeque::new(),
            answered: 0,
            recent: VecDeque::new(),
            window: 1,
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
            reason: format!("Check {} and try again. {e}", self.path.display()),
        }
    }

    fn request(&self, active: &Transfers) -> Result<Request, Event> {
        let hash = self.hash;
        if !self.upload {
            let offset = active
                .download
                .as_ref()
                .map_or(0, |p| active.next(p.written));
            return Ok(if active.short {
                Request::GetShort { hash, offset }
            } else {
                Request::Get { hash, offset }
            });
        }
        let error = |e| self.error(e);
        let mut file = open_upload(&self.path).map_err(error)?;
        let metadata = file.metadata().map_err(error)?;
        if !metadata.is_file() {
            return Err(error(invalid("Choose a regular file to upload.")));
        }
        if links(&file).map_err(error)? > 1 {
            let name = self.path.file_name().unwrap_or_default().to_string_lossy();
            return Err(Event::FileError {
                hash,
                reason: format!("{name} is linked to another file and was not shared."),
            });
        }
        let total = metadata.len();
        files::chunk_len(0, total).map_err(error)?;
        match active.upload_offset {
            None => Ok(Request::Offer { hash, total }),
            Some(_) if active.offered != Some(total) => Err(error(invalid(
                "The file changed during upload. Retry with a finished file.",
            ))),
            Some(offset) => {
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
        if !self.queue.contains(&job) && !self.missing.contains(&job) {
            self.queue.push_back(job);
        }
    }

    pub fn reconnect(&mut self) {
        self.in_flight = 0;
        self.relay = None;
        self.draining = false;
        self.upload_offset = None;
        self.queue.extend(self.missing.drain(..));
        if let Some(download) = &mut self.download {
            download.retry_missing = true;
        }
    }

    pub fn enable_short_chunks(&mut self, rtt_us: u64) {
        self.relay = Some(Relay::new(rtt_us));
    }

    /// The first heartbeat can have been held up too.
    pub fn set_round_trip(&mut self, rtt_us: u64) {
        if let Some(relay) = &mut self.relay {
            relay.rtt_us = rtt_us;
        }
    }

    pub fn set_room(&mut self, in_room: bool) {
        self.in_room = in_room;
    }

    /// Somebody is talking. What waits in a router makes every voice late.
    pub fn set_call(&mut self, in_call: bool) {
        self.in_call = in_call;
    }

    fn window(&mut self) -> u64 {
        let gives_way = self.in_room || self.in_call;
        // Switch back to full chunks only if one takes less than about
        // 64 ms. Drain the previous stride before changing offsets, and do
        // not change it again for a small difference.
        let limit = if self.short { 8_000 } else { 12_000 };
        let recent = match gives_way {
            true => Relay::RECENT_IN_ROOM,
            false => Relay::RECENT,
        };
        let short = self
            .relay
            .as_ref()
            .is_some_and(|relay| relay.short_chunk_us(recent).is_none_or(|us| us >= limit));
        if self.short != short {
            if self.outstanding() > 0 {
                return 1;
            }
            self.short = short;
        }
        if gives_way {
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
        self.in_flight + self.download.as_ref().map_or(0, |d| d.pending)
    }

    fn next(&self, confirmed: u64) -> u64 {
        confirmed + self.outstanding() * self.chunk_size() as u64
    }

    /// The file that the one in front has to make way for now.
    fn next_turn(&mut self) -> Option<usize> {
        let upload = self.queue.front()?.upload;
        let now = Instant::now();
        if now < *self.turn_ends.get_or_insert(now + TURN) {
            return None;
        }
        self.queue.iter().position(|job| job.upload != upload)
    }

    pub fn request(&mut self) -> Option<Result<Request, Event>> {
        // Before `window`, which can choose another stride for the file in front.
        if let Some(index) = self.next_turn() {
            if self.outstanding() > 0 {
                return None;
            }
            let next = self.queue.remove(index)?;
            self.queue.push_front(next);
            self.turn_ends = None;
            self.measure_again();
        }
        let window = self.window();
        if self.draining || self.outstanding() >= window {
            return None;
        }
        // Wait for the offer or first download to tell us the length. An
        // empty file (or a fully written part) still needs one request.
        if self.outstanding() > 0 {
            let (offset, total) = if self.queue.front()?.upload {
                (self.upload_offset?, self.offered?)
            } else {
                let part = self.download.as_ref()?;
                (part.written, part.total)
            };
            if self.next(offset) >= total {
                return None;
            }
        }
        let job = self.queue.front()?;
        match job.request(self) {
            Ok(request) => {
                if let Request::Offer { total, .. } = &request {
                    self.offered = Some(*total);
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
                let job = self.queue.pop_front()?;
                self.reset(job.upload);
                Some(Err(event))
            }
        }
    }

    /// The next file can go the other way, where the line has another speed.
    fn measure_again(&mut self) {
        if let Some(relay) = &mut self.relay {
            *relay = Relay::new(relay.rtt_us);
        }
    }

    /// The file in front has ended. Behind it, one that goes the other way can wait to go on.
    fn reset(&mut self, upload: bool) {
        self.measure_again();
        self.draining = self.in_flight > 0;
        self.turn_ends = None;
        if upload {
            self.upload_offset = None;
            self.offered = None;
            self.resumed = false;
            self.retried = false;
        } else {
            self.download = None;
        }
    }

    pub fn receive(&mut self, reply: Reply) -> io::Result<Option<Event>> {
        if let Reply::Available(hash) = reply {
            // A Missing reply can still be queued behind a disk write.
            if let Some(download) = &mut self.download
                && self.queue.front().is_some_and(|job| job.hash == hash)
            {
                download.retry_missing = true;
            }
            let mut i = 0;
            while i < self.missing.len() {
                if self.missing[i].hash == hash {
                    self.queue.push_back(self.missing.swap_remove(i));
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
        let job = self
            .queue
            .pop_front()
            .ok_or_else(|| invalid("Missing file request."))?;
        // Another uploader may have left the wrong prefix. The server
        // discarded it after checking the hash. Retry once from scratch.
        if matches!(reply, Reply::BadHash(h) if job.upload && job.hash == h)
            && self.resumed
            && !self.retried
        {
            self.draining = self.in_flight > 0;
            self.retried = true;
            self.upload_offset = None;
            self.queue.push_front(job);
            return Ok(None);
        }
        if !job.upload && (self.download.is_some() || matches!(reply, Reply::Chunk { .. })) {
            if self.download.is_none()
                && let Err(e) = self.start_download(&job)
            {
                self.reset(false);
                return Ok(Some(job.error(e)));
            }
            let size = self.chunk_size();
            let download = self
                .download
                .as_mut()
                .ok_or_else(|| invalid("Missing download."))?;
            // A disconnected worker has already queued the disk error.
            if let Err(mpsc::TrySendError::Full(_)) = download.chunks.try_send((reply, size)) {
                return Err(invalid("Too many outstanding download chunks."));
            }
            download.pending += 1;
            self.queue.push_front(job);
            return Ok(None);
        }
        let event = self.handle(&job, reply).unwrap_or_else(|e| job.error(e));
        self.advance(job, &event);
        Ok(Some(event))
    }

    fn advance(&mut self, job: Job, event: &Event) {
        let upload = job.upload;
        if matches!(event, Event::FileProgress { .. }) {
            self.queue.push_front(job);
        } else {
            if matches!(event, Event::FileMissing { .. }) {
                if self.download.as_ref().is_some_and(|d| d.retry_missing) {
                    self.queue.push_back(job);
                } else {
                    self.missing.push(job);
                }
            }
            self.reset(upload);
        }
    }

    pub fn finished(&mut self) -> Option<Event> {
        let download = self.download.as_mut()?;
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
        let job = self.queue.pop_front()?;
        let event = result.unwrap_or_else(|e| job.error(e));
        self.advance(job, &event);
        Some(event)
    }

    fn handle(&mut self, job: &Job, reply: Reply) -> io::Result<Event> {
        let hash = job.hash;
        match reply {
            Reply::Resume(h, offset) if job.upload && h == hash => {
                let total = self
                    .offered
                    .ok_or_else(|| invalid("Missing upload offer."))?;
                files::chunk_len(offset, total)?;
                if let Some(previous) = self.upload_offset {
                    if offset != previous + self.chunk_size() as u64 || offset >= total {
                        return Err(invalid("Upload stalled. Check the server copy and retry."));
                    }
                } else {
                    self.resumed = offset > 0;
                }
                self.upload_offset = Some(offset);
                Ok(Event::FileProgress {
                    hash,
                    done: offset,
                    total,
                    uploading: true,
                })
            }
            Reply::ProjectFull(h) if job.upload && h == hash => Ok(Event::FileError {
                hash,
                reason: crate::storage_limits::PROJECT_FULL.into(),
            }),
            Reply::UploadFull(h) if job.upload && h == hash => Ok(Event::FileError {
                hash,
                reason: crate::storage_limits::FULL.into(),
            }),
            Reply::Uploaded(h) if job.upload && h == hash => Ok(Event::Uploaded { hash }),
            Reply::BadHash(h) if job.upload && h == hash => Err(invalid(
                "Upload checksum failed. Check the source and upload again.",
            )),
            _ if !job.upload => download_error(hash, reply),
            _ => Err(invalid("Unexpected file reply. Retry the transfer.")),
        }
    }

    fn start_download(&mut self, job: &Job) -> io::Result<()> {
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
        self.download = Some(Download {
            chunks,
            events,
            pending: 0,
            retry_missing: false,
            written: 0,
            total: 0,
        });
        Ok(())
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
        part.file.sync_all()?;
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
        t.relay.as_mut().unwrap().recent.push_back(7_999);
        t.set_room(true);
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
            t.set_room(true);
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
        t.set_room(true);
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
                t.set_room(false);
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
                matches!(t.request(), Some(Err(Event::FileError { hash: h, reason }))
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
