use std::collections::VecDeque;
use std::io::{self, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::transfers::{Job, Transfers};
use crate::wire::{self, Hello, Reply, Request, SILENCE, invalid, now};
use crate::{Change, Hash, Id, MAX_CHANGE, MAX_NAME, MAX_STATUS, Person, Room};

#[derive(Clone)]
pub struct ClientConfig {
    pub address: SocketAddr,
    pub project: Id,
    pub secret: [u8; 32],
    pub person: Id,
    pub name: String,
    pub colour: u32,
    /// Highest consecutive change already committed locally. Zero for a new copy.
    pub seen: u64,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Connected,
    Disconnected {
        reason: String,
    },
    Refused {
        reason: String,
    },
    Changes(Vec<(u64, Change)>),
    /// Changes through this number were already seen or queued before this event.
    Acknowledged {
        id: Id,
        number: u64,
    },
    FileProgress {
        hash: Hash,
        done: u64,
        total: u64,
        uploading: bool,
    },
    FileReady {
        hash: Hash,
        path: PathBuf,
    },
    FileMissing {
        hash: Hash,
    },
    FileError {
        hash: Hash,
        reason: String,
    },
    Uploaded {
        hash: Hash,
    },
    Room(Room),
    /// One entry per person, using the last connection to join or update status.
    People(Vec<Person>),
}

enum Command {
    Send(Change),
    Room(u64, Room),
    Status,
    File(Job),
}

type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Shared {
    waker: Mutex<Option<Waker>>,
    stop: Arc<AtomicBool>,
    socket: Mutex<Option<TcpStream>>,
    status: Mutex<Option<Vec<u8>>>,
    offset: AtomicI64,
    // Odd while connected. Room commands expire with the connection.
    generation: AtomicU64,
}

pub struct Client {
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Event>,
    shared: Arc<Shared>,
    worker: thread::JoinHandle<()>,
}

impl Client {
    pub fn connect(config: ClientConfig) -> Self {
        let (commands, input) = mpsc::channel();
        let (output, events) = mpsc::sync_channel(128);
        let shared = Arc::new(Shared::default());
        let mut state = Worker {
            config,
            input,
            output,
            shared: shared.clone(),
            pending: VecDeque::new(),
            status: Vec::new(),
            transfers: Transfers::new(shared.stop.clone()),
        };
        let worker = thread::spawn(move || state.run());
        Self {
            commands,
            events,
            shared,
            worker,
        }
    }

    /// Schedule a poll and return promptly. Events wake on a worker thread.
    /// Wake once on registration too, in case an event already arrived.
    pub fn set_waker(&self, waker: impl Fn() + Send + Sync + 'static) {
        let waker: Waker = Arc::new(waker);
        *self.shared.waker.lock().expect("waker") = Some(waker.clone());
        waker();
    }

    pub fn poll(&self) -> Vec<Event> {
        let mut events = Vec::new();
        for event in self.events.try_iter().take(128) {
            match (events.last_mut(), event) {
                (Some(Event::Changes(previous)), Event::Changes(changes)) => {
                    previous.extend(changes)
                }
                (_, event) => events.push(event),
            }
        }
        events
    }

    fn queue(&self, command: Command) -> io::Result<()> {
        self.commands
            .send(command)
            .map_err(|_| io::Error::other("Connection closed. Check the invite and reconnect."))?;
        self.worker.thread().unpark();
        Ok(())
    }

    /// Queue until acknowledged. Keep a durable copy across app restarts.
    pub fn send(&self, change: Change) -> io::Result<()> {
        if change.bytes.len() > MAX_CHANGE {
            return Err(invalid("Split this change into groups of at most 4 MiB."));
        }
        self.queue(Command::Send(change))
    }

    pub fn upload(&self, hash: Hash, path: impl Into<PathBuf>) {
        let _ = self.queue(Command::File(Job {
            hash,
            path: path.into(),
            upload: true,
        }));
    }

    /// Wait for a missing file. FileReady gives the verified, hex-named path.
    pub fn download(&self, hash: Hash, into_folder: impl Into<PathBuf>) {
        let _ = self.queue(Command::File(Job {
            hash,
            path: into_folder.into(),
            upload: false,
        }));
    }

    /// Schedule with server_time_us(). The server fills controller and number.
    /// Fails while offline. A reconnect discards stale transport commands.
    pub fn set_room(&self, room: Room) -> io::Result<()> {
        if !room.valid() {
            return Err(invalid("Check the beat, tempo and cycle range."));
        }
        let generation = self.shared.generation.load(Ordering::Acquire);
        if generation.is_multiple_of(2) {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "Wait for Moss to reconnect before controlling the room.",
            ));
        }
        self.queue(Command::Room(generation, room))
    }

    /// Replaces the last snapshot. Intermediate updates may be skipped.
    pub fn set_status(&self, status: Vec<u8>) -> io::Result<()> {
        if status.len() > MAX_STATUS {
            return Err(invalid("Shorten the status to 4 KiB."));
        }
        // Presence is a snapshot. Keep at most one pending update even
        // during a long outage, when the worker cannot read commands.
        let mut pending = self.shared.status.lock().expect("status");
        if pending.is_none() {
            self.queue(Command::Status)?;
        }
        *pending = Some(status);
        Ok(())
    }

    /// Microseconds, using the local estimate until the first ping returns.
    pub fn server_time_us(&self) -> i64 {
        now().saturating_add(self.shared.offset.load(Ordering::Relaxed))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Do not join a pending connect or disk operation on the UI thread.
        self.shared.stop.store(true, Ordering::Release);
        if let Some(socket) = self.shared.socket.lock().expect("connection").take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        self.worker.thread().unpark();
    }
}

#[derive(Default)]
struct Clock {
    samples: VecDeque<(i64, i64)>,
}

impl Clock {
    fn sample(&mut self, t0: i64, server: i64, t1: i64) -> i64 {
        let rtt = t1 - t0;
        if self.samples.len() == 16 {
            self.samples.pop_front();
        }
        self.samples
            .push_back((rtt, server.saturating_sub(t0 + rtt / 2)));
        self.samples
            .iter()
            .min_by_key(|(delay, _)| delay)
            .map_or(0, |(_, offset)| *offset)
    }
}

struct Worker {
    config: ClientConfig,
    input: mpsc::Receiver<Command>,
    output: mpsc::SyncSender<Event>,
    shared: Arc<Shared>,
    pending: VecDeque<Change>,
    status: Vec<u8>,
    transfers: Transfers,
}

const BACKOFF: Duration = Duration::from_millis(200);
const PING: Duration = Duration::from_secs(1);

impl Worker {
    fn stopped(&self) -> bool {
        self.shared.stop.load(Ordering::Acquire)
    }

    fn emit(&self, event: Event) {
        if self.output.send(event).is_ok() {
            let wake = self.shared.waker.lock().expect("waker").clone();
            if let Some(wake) = wake {
                wake();
            }
        }
    }

    fn run(&mut self) {
        if self.config.name.len() > MAX_NAME {
            self.emit(Event::Refused {
                reason: "Shorten the name to 128 bytes.".into(),
            });
            return;
        }
        let mut delay = BACKOFF;
        while !self.stopped() {
            match self.connect(&mut delay) {
                Ok(()) => break,
                Err(e) if !self.stopped() => self.emit(Event::Disconnected {
                    reason: e.to_string(),
                }),
                Err(_) => break,
            }
            let until = Instant::now() + delay;
            while Instant::now() < until && !self.stopped() {
                thread::park_timeout(until.saturating_duration_since(Instant::now()));
            }
            delay = (delay * 2).min(Duration::from_secs(5));
        }
    }

    fn connect(&mut self, delay: &mut Duration) -> io::Result<()> {
        let config = &self.config;
        let mut socket = TcpStream::connect_timeout(&config.address, Duration::from_secs(2))?;
        socket.set_nodelay(true)?;
        socket.set_write_timeout(Some(SILENCE))?;
        if let Some(status) = self.shared.status.lock().expect("status").take() {
            self.status = status;
        }
        socket.write_all(wire::PREFACE)?;
        wire::write(
            &socket,
            &Hello {
                project: config.project,
                secret: config.secret,
                seen: config.seen,
                person: Person {
                    id: config.person,
                    name: config.name.clone(),
                    colour: config.colour,
                    status: self.status.clone(),
                },
            },
        )?;
        let interrupt = socket.try_clone()?;
        thread::scope(|scope| {
            let (tx, rx) = mpsc::sync_channel(4);
            let worker = thread::current();
            let reader = &socket;
            thread::Builder::new().spawn_scoped(scope, move || {
                loop {
                    let message = wire::read(reader, wire::FRAME_LIMIT, Instant::now() + SILENCE);
                    let failed = message.is_err();
                    let sent = tx.send(message);
                    worker.unpark();
                    if failed || sent.is_err() {
                        break;
                    }
                }
            })?;
            *self.shared.socket.lock().expect("connection") = Some(interrupt);
            let result = self.pump(&socket, rx, delay);
            self.shared.socket.lock().expect("connection").take();
            self.shared
                .generation
                .update(Ordering::Release, Ordering::Relaxed, |n| {
                    n.next_multiple_of(2)
                });
            let _ = socket.shutdown(Shutdown::Both);
            result
        })
    }

    fn receive(&mut self, reply: Reply, sent: &mut VecDeque<(Id, Option<u64>)>) -> io::Result<()> {
        match reply {
            Reply::Ack(id, number) if number > 0 => {
                let Some((expected, ack)) = sent.iter_mut().find(|(_, ack)| ack.is_none()) else {
                    return Err(invalid("Unexpected acknowledgement."));
                };
                if *expected != id {
                    return Err(invalid("Acknowledgement out of order."));
                }
                *ack = Some(number);
            }
            Reply::Change(number, change)
                if self.config.seen.checked_add(1) == Some(number)
                    && change.bytes.len() <= MAX_CHANGE =>
            {
                if sent
                    .iter()
                    .any(|(id, n)| *n == Some(number) && *id != change.id)
                {
                    return Err(invalid("Acknowledgement disagrees with project history."));
                }
                self.config.seen = number;
                self.emit(Event::Changes(vec![(number, change)]));
            }
            Reply::Room(room) if room.valid() => self.emit(Event::Room(room)),
            Reply::People(people)
                if people.len() <= wire::MAX_CLIENTS
                    && people
                        .iter()
                        .all(|p| p.name.len() <= MAX_NAME && p.status.len() <= MAX_STATUS) =>
            {
                self.emit(Event::People(people))
            }
            reply @ (Reply::Available(_)
            | Reply::Missing(_)
            | Reply::Uploaded(_)
            | Reply::BadHash(_)
            | Reply::Chunk { .. }
            | Reply::Resume(..)) => {
                if let Some(event) = self.transfers.receive(reply)? {
                    self.emit(event);
                }
            }
            _ => return Err(invalid("Unexpected message or gap in the project history.")),
        }

        // An ack can overtake replay. Keep the change eligible for retry
        // until its place in history has reached the application queue.
        while let Some(&(id, Some(number))) = sent.front()
            && number <= self.config.seen
        {
            sent.pop_front();
            self.pending.pop_front();
            self.emit(Event::Acknowledged { id, number });
        }
        Ok(())
    }

    fn pump(
        &mut self,
        socket: &TcpStream,
        rx: mpsc::Receiver<io::Result<Reply>>,
        delay: &mut Duration,
    ) -> io::Result<()> {
        loop {
            if self.stopped() {
                return Ok(());
            }
            match rx.try_recv() {
                Ok(Ok(Reply::Welcome)) => break,
                Ok(Ok(Reply::Refused(reason))) => {
                    self.emit(Event::Refused { reason });
                    return Ok(());
                }
                Ok(Err(e)) => return Err(e),
                Ok(_) => return Err(invalid("Expected a Moss welcome.")),
                Err(mpsc::TryRecvError::Empty) => thread::park(),
                Err(_) => return Err(io::ErrorKind::UnexpectedEof.into()),
            }
        }
        *delay = BACKOFF;
        self.transfers.reconnect();
        let generation = self.shared.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.emit(Event::Connected);
        let mut sent = VecDeque::new();
        let mut ping = Instant::now();
        let mut clock = Clock::default();
        let mut outstanding = VecDeque::new();
        while !self.stopped() {
            let mut idle = true;
            if let Ok(message) = rx.try_recv() {
                idle = false;
                match message? {
                    Reply::Pong { t0, time } if outstanding.pop_front() == Some(t0) => {
                        let offset = clock.sample(t0, time, now());
                        self.shared.offset.store(offset, Ordering::Relaxed);
                    }
                    reply => self.receive(reply, &mut sent)?,
                }
            }
            if Instant::now() >= ping {
                if outstanding.len() >= 10 {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                let t0 = now();
                wire::write(socket, &Request::Ping { t0 })?;
                outstanding.push_back(t0);
                ping = Instant::now() + PING;
            }
            if let Ok(command) = self.input.try_recv() {
                idle = false;
                match command {
                    Command::Send(change) => self.pending.push_back(change),
                    Command::File(job) => self.transfers.push(job),
                    Command::Status => {
                        let status = self.shared.status.lock().expect("status").take();
                        if let Some(status) = status {
                            self.status = status;
                            wire::write(socket, &Request::Status(self.status.clone()))?;
                        }
                    }
                    Command::Room(when, room) => {
                        if when == generation {
                            wire::write(socket, &Request::Room(room))?;
                        }
                    }
                }
            }
            if sent.len() < 8
                && let Some(change) = self.pending.get(sent.len())
            {
                idle = false;
                wire::write(socket, &Request::Send(change.clone()))?;
                sent.push_back((change.id, None));
            }
            if let Some(request) = self.transfers.request() {
                idle = false;
                match request {
                    Ok(request) => wire::write(socket, &request)?,
                    Err(event) => self.emit(event),
                }
            }
            if idle {
                thread::park_timeout(ping.saturating_duration_since(Instant::now()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_forgets_the_old_minimum_after_sixteen_new_samples() {
        let mut clock = Clock::default();
        assert_eq!(clock.sample(100, 201, 102), 100);
        for _ in 0..15 {
            assert_eq!(clock.sample(100, 201, 140), 100);
        }
        assert_eq!(clock.sample(100, 201, 140), 81);
    }
}
