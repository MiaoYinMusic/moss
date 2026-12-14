//! Request one chunk at a time. Missing files yield their turn until
//! Available or a new connection. A reconnect repeats the upload offer.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::wire::{Reply, Request, invalid};
use crate::{Event, Hash, files, hex};

#[derive(Default)]
pub struct Transfers {
    stop: Arc<AtomicBool>,
    queue: VecDeque<Job>,
    missing: Vec<Job>,
    busy: bool,
    upload_offset: Option<u64>,
    offered: Option<u64>,
    resumed: bool,
    retried: bool,
    download: Option<Partial>,
}

#[derive(PartialEq, Eq)]
pub struct Job {
    pub hash: Hash,
    pub path: PathBuf,
    pub upload: bool,
}

struct Partial {
    path: PathBuf,
    file: File,
    total: u64,
    offset: u64,
}

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Partial {
    fn new(path: &Path, total: u64) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = path.with_extension(format!("{}.{}.part", std::process::id(), n));
            match File::create_new(&path) {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file,
                        offset: 0,
                        total,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Job {
    fn error(&self, e: io::Error) -> Event {
        Event::FileError {
            hash: self.hash,
            reason: format!("Check {} and try again. {e}", self.path.display()),
        }
    }

    fn request(&self, active: &Transfers) -> io::Result<Request> {
        let hash = self.hash;
        if !self.upload {
            let offset = active.download.as_ref().map_or(0, |p| p.offset);
            return Ok(Request::Get { hash, offset });
        }
        let mut file = File::open(&self.path)?;
        let total = file.metadata()?.len();
        files::chunk_len(0, total)?;
        match active.upload_offset {
            None => Ok(Request::Offer { hash, total }),
            Some(_) if active.offered != Some(total) => Err(invalid(
                "The file changed during upload. Retry with a finished file.",
            )),
            Some(offset) => Ok(Request::Put {
                hash,
                total,
                offset,
                bytes: files::read_chunk(&mut file, offset, total)?,
            }),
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
        self.busy = false;
        self.upload_offset = None;
        self.queue.extend(self.missing.drain(..));
    }

    pub fn request(&mut self) -> Option<Result<Request, Event>> {
        if self.busy {
            return None;
        }
        let job = self.queue.front()?;
        match job.request(self) {
            Ok(request) => {
                if let Request::Offer { total, .. } = &request {
                    self.offered = Some(*total);
                }
                self.busy = true;
                Some(Ok(request))
            }
            Err(e) => {
                let event = job.error(e);
                self.queue.pop_front();
                self.reset();
                Some(Err(event))
            }
        }
    }

    fn reset(&mut self) {
        self.upload_offset = None;
        self.offered = None;
        self.resumed = false;
        self.retried = false;
        self.download = None;
    }

    pub fn receive(&mut self, reply: Reply) -> io::Result<Option<Event>> {
        if let Reply::Available(hash) = reply {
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
        if !self.busy {
            return Err(invalid("Unexpected file reply."));
        }
        self.busy = false;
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
            self.retried = true;
            self.upload_offset = None;
            self.queue.push_front(job);
            return Ok(None);
        }
        let event = self.handle(&job, reply).unwrap_or_else(|e| job.error(e));
        if matches!(event, Event::FileProgress { .. }) {
            self.queue.push_front(job);
        } else {
            self.reset();
            if matches!(event, Event::FileMissing { .. }) {
                self.missing.push(job);
            }
        }
        Ok(Some(event))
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
                    if offset <= previous {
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
            Reply::Uploaded(h) if job.upload && h == hash => Ok(Event::Uploaded { hash }),
            Reply::BadHash(h) if job.upload && h == hash => Err(invalid(
                "Upload checksum failed. Check the source and upload again.",
            )),
            Reply::BadHash(h) if !job.upload && h == hash => Err(invalid(
                "The server file is damaged. Ask a collaborator to upload it again.",
            )),
            Reply::Missing(h) if !job.upload && h == hash => Ok(Event::FileMissing { hash }),
            Reply::Chunk {
                hash: h,
                offset,
                total,
                bytes,
            } if !job.upload && h == hash => {
                let path = job.path.join(hex(&hash));
                if self.download.is_none() {
                    fs::create_dir_all(&job.path)?;
                    self.download = Some(Partial::new(&path, total)?);
                }
                let part = self
                    .download
                    .as_mut()
                    .ok_or_else(|| invalid("Missing partial download."))?;
                if total != part.total
                    || offset != part.offset
                    || bytes.len() != files::chunk_len(offset, total)?
                {
                    return Err(invalid("Invalid download offset or size."));
                }
                part.file.write_all(&bytes)?;
                part.offset += bytes.len() as u64;
                if part.offset < total {
                    return Ok(Event::FileProgress {
                        hash,
                        done: part.offset,
                        total,
                        uploading: false,
                    });
                }
                part.file.sync_all()?;
                if !files::verify(&part.path, hash, &self.stop)? {
                    return Err(invalid(
                        "Download checksum failed. Check the server copy and retry.",
                    ));
                }
                fs::rename(&part.path, &path)?;
                Ok(Event::FileReady { hash, path })
            }
            _ => Err(invalid("Unexpected file reply. Retry the transfer.")),
        }
    }
}
