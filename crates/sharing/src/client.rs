//! Connect, synchronize and reconnect shared projects.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::clock_correction::ClockCorrection;
use crate::connection::{Connection, Opening, Resolver};
use crate::storage_limits;
use crate::transfers::{Job, Transfers};
use crate::voice_chat::VoiceConnection;
use crate::wire::{self, Hello, Reply, Request, SILENCE, invalid, now};
use crate::{Address, ListedSession, ServerLink, TlsOptions, valid_listing};
use crate::{Change, Hash, Id, MAX_CHANGE, MAX_NAME, MAX_STATUS, Person, PlaybackCommand};
use moss_sharing_network::{Auth, CheckError, Route};

#[derive(Clone)]
pub struct ClientConfig {
    pub address: Address,
    pub tls: TlsOptions,
    /// Used only for the initial creation request. Never included in an invitation.
    pub key: Option<[u8; 32]>,
    pub project: Id,
    pub secret: [u8; 32],
    pub person: Id,
    pub name: String,
    pub colour: u32,
    /// Highest consecutive change already committed locally. Zero for a new copy.
    pub seen: u64,
}

// A version 1 server can still send its original refusal.
fn version_message(reason: String) -> String {
    if reason.starts_with("Incompatible Moss protocol version") {
        wire::VERSION_ERROR.into()
    } else {
        reason
    }
}

/// Verify TLS and the protocol without creating a project or sending a key.
/// Runs on the calling thread.
pub fn check_server(address: &Address, tls: &TlsOptions) -> io::Result<()> {
    if !matches!(address, Address::Tls { .. }) {
        return Err(invalid(
            "Enter the DNS name and port of the sharing server.",
        ));
    }
    probe(address, tls, probe_hello(None)).map(|_| ())
}

/// Check creation authority without creating or opening a project.
pub fn check_key(address: &Address, key: &[u8; 32], tls: &TlsOptions) -> io::Result<()> {
    let hello = Hello {
        seen: wire::CHECK_KEY,
        key: Some(*key),
        ..probe_hello(None)
    };
    probe(address, tls, hello).map(|_| ())
}

/// Fetch the newest listed sessions. Blocks for up to ten seconds, including DNS.
pub fn list_sessions(link: &ServerLink, tls: &TlsOptions) -> io::Result<Vec<ListedSession>> {
    let hello = Hello {
        seen: wire::LIST_SESSIONS,
        key: Some(link.key),
        ..probe_hello(None)
    };
    if let Reply::Sessions(sessions) = probe(&link.address, tls, hello)?
        && sessions.len() <= wire::MAX_SESSIONS
        && sessions.iter().all(|s| {
            valid_listing(&s.name)
                && s.people.len() <= wire::MAX_CLIENTS
                && s.people
                    .iter()
                    .all(|p| p.name.len() <= MAX_NAME && p.status.is_empty())
        })
    {
        return Ok(sessions);
    }
    Err(invalid(
        "Invalid list of sessions. Ask the server owner to check the server.",
    ))
}

impl crate::Invite {
    /// Check the project and secret without joining, creating, or announcing a person.
    pub fn check(&self, tls: &TlsOptions) -> io::Result<()> {
        probe(&self.address, tls, probe_hello(Some(self))).map(|_| ())
    }
}

impl crate::Server {
    /// Check one request from the network process. Only the songs process can refuse it.
    pub fn check_access(server: std::net::SocketAddr, auth: &Auth) -> Result<(), CheckError> {
        let hello = match auth {
            Auth::Key(key) => Hello {
                seen: wire::CHECK_KEY,
                key: Some(*key),
                ..probe_hello(None)
            },
            Auth::Project { id, secret } => Hello {
                seen: wire::CHECK_INVITE,
                project: *id,
                secret: *secret,
                ..probe_hello(None)
            },
        };
        let until = Instant::now() + Duration::from_secs(3);
        let Ok(Opening::Connected(socket)) = Connection::connect(
            &Address::Local(server),
            &TlsOptions::default(),
            &Resolver::default(),
            None,
            until,
        ) else {
            return Err(CheckError::Unavailable);
        };
        match wire::greet(socket.as_ref(), &hello, until) {
            Ok(Reply::Checked) => Ok(()),
            Ok(Reply::Refused(reason)) => Err(CheckError::Refused(reason)),
            _ => Err(CheckError::Unavailable),
        }
    }
}

/// Check the plain TCP listener before publishing it through the TLS relay.
pub fn check_listener(address: std::net::SocketAddr) -> io::Result<()> {
    // Leave room in the command's five seconds for startup and socket timer rounding.
    let timeout = Duration::from_millis(4750);
    let until = Instant::now() + timeout;
    let socket = std::net::TcpStream::connect_timeout(&address, timeout)?;
    socket.set_write_timeout(Some(wire::WRITE_WAIT))?;
    socket.set_nodelay(true)?;
    if matches!(
        wire::greet(&socket, &probe_hello(None), until)?,
        Reply::Checked
    ) {
        Ok(())
    } else {
        Err(invalid(
            "Expected a Moss sharing server. Check the address and port.",
        ))
    }
}

fn probe_hello(invite: Option<&crate::Invite>) -> Hello {
    Hello {
        project: invite.map_or([0; 16], |i| i.project),
        secret: invite.map_or([0; 32], |i| i.secret),
        key: None,
        create: false,
        seen: if invite.is_some() {
            wire::CHECK_INVITE
        } else {
            wire::CHECK_SERVER
        },
        person: Person {
            id: [0; 16],
            name: String::new(),
            colour: 0,
            status: Vec::new(),
        },
    }
}

fn probe(address: &Address, tls: &TlsOptions, hello: Hello) -> io::Result<Reply> {
    let patience = match address {
        Address::Local(_) if hello.seen != wire::LIST_SESSIONS => Duration::from_secs(3),
        _ => SILENCE,
    };
    // The system resolver can block. Bound the entire check, including DNS.
    let until = Instant::now() + patience;
    match probe_reply(address, tls, &hello, until, BACKOFF) {
        Ok(reply) => Ok(reply),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Err(e),
        _ => Err(io::Error::other(address.unreachable())),
    }
}

fn probe_reply(
    address: &Address,
    tls: &TlsOptions,
    hello: &Hello,
    until: Instant,
    mut delay: Duration,
) -> io::Result<Reply> {
    let resolver = Resolver::default();
    let auth = match hello.seen {
        wire::CHECK_SERVER => None,
        wire::CHECK_INVITE => Some(Auth::Project {
            id: hello.project,
            secret: hello.secret,
        }),
        _ => hello.key.map(Auth::Key),
    };
    loop {
        let reply = match Connection::connect(address, tls, &resolver, auth.as_ref(), until)? {
            Opening::Connected(socket) => wire::greet(socket.as_ref(), hello, until),
            Opening::Checked => Ok(Reply::Checked),
            Opening::Refused(reason) => Ok(Reply::Refused(reason)),
        };
        match reply {
            Ok(Reply::Checked) if hello.seen != wire::LIST_SESSIONS => return Ok(Reply::Checked),
            Ok(reply @ Reply::Sessions(_)) if hello.seen == wire::LIST_SESSIONS => {
                return Ok(reply);
            }
            Ok(Reply::Refused(reason))
                if matches!(hello.seen, wire::LIST_SESSIONS | wire::CHECK_KEY)
                    && reason == wire::BAD_INVITE =>
            {
                return Err(invalid(
                    "This server runs an older version of Moss, without a list of sessions. Ask the owner to update the sharing server.",
                ));
            }
            Ok(Reply::Refused(reason))
                if hello.seen == wire::CHECK_INVITE && reason == wire::TOO_MANY_CONNECTIONS =>
            {
                if Instant::now() + delay >= until {
                    return Err(invalid(reason));
                }
                thread::sleep(delay);
                delay = next_delay(delay);
            }
            Ok(Reply::Refused(reason)) => return Err(invalid(version_message(reason))),
            Err(e) if e.kind() != io::ErrorKind::InvalidData => return Err(e),
            _ => {
                return Err(invalid(
                    "Expected a Moss sharing server. Check the address and port.",
                ));
            }
        }
    }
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
    /// Pending changes stay queued. Replay and file transfers continue.
    ChangesPaused {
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
    /// The download remains queued without taking a transfer slot in the session.
    DownloadDeferred {
        hash: Hash,
    },
    /// The upload remains queued without taking a transfer slot in the session.
    UploadDeferred {
        hash: Hash,
    },
    FileError {
        hash: Hash,
        uploading: bool,
        reason: String,
    },
    Uploaded {
        hash: Hash,
    },
    Room(PlaybackCommand),
    /// This connection can restore the last Play if the room is still empty.
    RoomEmpty {
        generation: u64,
    },
    /// One entry per person, using the last connection to join or update status.
    People(Vec<Person>),
    /// Current server state, including the initial snapshot on each connection.
    Listed(Option<String>),
    /// The server could not save the requested listing. Editing can continue.
    ListingFailed {
        reason: String,
    },
}

enum Command {
    Send(Change),
    Status,
    File(Job),
}

enum RoomRequest {
    Set(PlaybackCommand),
    Probe,
    Restore(PlaybackCommand),
}

type Waker = Arc<dyn Fn() + Send + Sync>;

const LISTING_LOST: &str = "The connection was lost before the server confirmed this. Check the session list and try again.";

struct ListingWish {
    name: Option<String>,
    sent: bool,
    // A removal on a capable server survives even a failed greeting on retry.
    retry: bool,
}

#[derive(Default)]
pub(crate) struct Shared {
    waker: Mutex<Option<Waker>>,
    stop: Arc<AtomicBool>,
    socket: Mutex<Option<Arc<Connection>>>,
    // The generation has changed, or somebody who waits for it has stopped.
    changed: Condvar,
    status: Mutex<Option<Vec<u8>>>,
    can_list: AtomicBool,
    listing: Mutex<Option<ListingWish>>,
    offset: AtomicI64,
    correction: Mutex<Option<ClockCorrection>>,
    // On this connection.
    has_told_time: AtomicBool,
    rtt: AtomicI64,
    // Of the last connection, see Client::answer_time_us.
    greeting: AtomicI64,
    in_room: AtomicBool,
    // The last voice frame in either direction, in the time of wire::now().
    spoke: AtomicI64,
    // Odd while connected. Playback commands expire with the connection.
    generation: AtomicU64,
}

impl Shared {
    /// The connection of the project with its generation, after the welcome.
    fn connection(&self) -> Option<(u64, Arc<Connection>)> {
        let socket = self.socket.lock().expect("connection");
        self.welcomed(&socket)
    }

    fn welcomed(&self, socket: &Option<Arc<Connection>>) -> Option<(u64, Arc<Connection>)> {
        let generation = self.generation.load(Ordering::Acquire);
        if generation.is_multiple_of(2) {
            return None;
        }
        Some((generation, socket.clone()?))
    }

    /// None when the client or the caller has stopped.
    pub fn wait_for_connection(
        &self,
        stopped: impl Fn() -> bool,
    ) -> Option<(u64, Arc<Connection>)> {
        let mut socket = self.socket.lock().expect("connection");
        while !stopped() && !self.stop.load(Ordering::Acquire) {
            if let Some(connection) = self.welcomed(&socket) {
                return Some(connection);
            }
            socket = self.changed.wait(socket).expect("connection");
        }
        None
    }

    /// Waits while this connection is there, `at_most` so long. True when it is lost, or
    /// when the client or the caller has stopped.
    pub fn is_lost_within(
        &self,
        generation: u64,
        at_most: Option<Duration>,
        stopped: impl Fn() -> bool,
    ) -> bool {
        let is_there = || {
            !stopped()
                && !self.stop.load(Ordering::Acquire)
                && self.generation.load(Ordering::Acquire) == generation
        };
        let until = at_most.map(|time| Instant::now() + time);
        let mut socket = self.socket.lock().expect("connection");
        while is_there() {
            let left = until.map_or(SILENCE, |at| at.saturating_duration_since(Instant::now()));
            if left.is_zero() {
                return false;
            }
            (socket, _) = (self.changed.wait_timeout(socket, left)).expect("connection");
        }
        true
    }

    /// Those who wait look again. Taking the lock first means that none of them is just
    /// about to wait.
    pub fn wake(&self) {
        drop(self.socket.lock().expect("connection"));
        self.changed.notify_all();
    }

    /// A voice frame was sent or received.
    pub fn spoke(&self) {
        self.spoke.store(now(), Ordering::Relaxed);
    }

    fn is_talking(&self) -> bool {
        now() - self.spoke.load(Ordering::Relaxed) < AFTER_TALKING
    }
}

/// Microseconds. Transfers wait through the pauses between sentences.
const AFTER_TALKING: i64 = 2_000_000;

pub struct Client {
    remote: bool,
    config: ClientConfig,
    rooms: mpsc::Sender<(u64, RoomRequest)>,
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Event>,
    shared: Arc<Shared>,
    worker: thread::JoinHandle<()>,
}

impl Client {
    /// Request creation once. Even if the welcome is lost, reconnect as a guest.
    pub fn create(config: ClientConfig) -> Self {
        Self::create_until(config, Instant::now() + SILENCE)
    }

    /// Include connection setup and the greeting in the caller's creation budget.
    pub fn create_until(config: ClientConfig, until: Instant) -> Self {
        Self::start(config, Some(until), Resolver::default())
    }

    /// Join only. Never sends a server key or creates a project.
    pub fn join(config: ClientConfig) -> Self {
        Self::start(config, None, Resolver::default())
    }

    pub(crate) fn start(
        mut config: ClientConfig,
        create_until: Option<Instant>,
        resolver: Resolver,
    ) -> Self {
        let create_until = create_until.filter(|_| config.seen == 0);
        if create_until.is_none() {
            config.key = None;
        }
        let remote = matches!(config.address, Address::Tls { .. });
        let (rooms, room_input) = mpsc::channel();
        let (commands, input) = mpsc::channel();
        let (output, events) = mpsc::sync_channel(128);
        let shared = Arc::new(Shared::default());
        let without_key = ClientConfig {
            key: None,
            ..config.clone()
        };
        let mut state = Worker {
            resolver,
            create_until,
            config,
            input,
            room_input,
            output,
            shared: shared.clone(),
            pending: VecDeque::new(),
            pending_ids: HashSet::new(),
            pause_reason: None,
            status: Vec::new(),
            transfers: Transfers::new(shared.stop.clone()),
        };
        let worker = thread::spawn(move || state.run());
        Self {
            remote,
            config: without_key,
            rooms,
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

    /// Queue until acknowledged. Repeated pending IDs share one acknowledgement.
    /// Keep a durable copy across app restarts.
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
    pub fn set_room(&self, room: PlaybackCommand) -> io::Result<()> {
        if !room.valid() {
            return Err(invalid("Check the beat, tempo and cycle range."));
        }
        let generation = self.shared.generation.load(Ordering::Acquire);
        self.send_room(generation, RoomRequest::Set(room))
    }

    /// Ask whether this server can restore a Play into its empty room.
    pub fn probe_room(&self) {
        let generation = self.shared.generation.load(Ordering::Acquire);
        let _ = self.send_room(generation, RoomRequest::Probe);
    }

    /// Offer the Play still in effect when [`Event::RoomEmpty`] is handled.
    pub fn restore_room(&self, generation: u64, room: PlaybackCommand) {
        let _ = self.send_room(generation, RoomRequest::Restore(room));
    }

    fn send_room(&self, generation: u64, request: RoomRequest) -> io::Result<()> {
        if generation.is_multiple_of(2) {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "Wait for Moss to reconnect before controlling the room.",
            ));
        }
        self.rooms
            .send((generation, request))
            .map_err(|_| io::Error::other("Connection closed. Check the invite and reconnect."))?;
        self.worker.thread().unpark();
        Ok(())
    }

    /// Limit transfers during shared playback or while waiting for a room command.
    pub fn set_in_room(&self, on: bool) {
        if self.shared.in_room.swap(on, Ordering::Relaxed) != on {
            self.worker.thread().unpark();
        }
    }

    pub fn is_remote(&self) -> bool {
        self.remote
    }

    /// The path in use now. A live connection can move between paths.
    pub fn route(&self) -> Option<Route> {
        if !self.remote {
            return None;
        }
        let (_, socket) = self.shared.connection()?;
        Some(socket.route())
    }

    /// Takes part in the call of the project until the result is dropped. The microphone
    /// is off at first. Without voice on the server, the project goes on as always.
    pub fn join_voice(&self) -> VoiceConnection {
        VoiceConnection::join(self.shared.clone(), self.config.clone())
    }

    /// True after the first Listed event on this connection.
    pub fn can_list(&self) -> bool {
        self.shared.can_list.load(Ordering::Acquire)
    }

    /// Publishing expires with this connection. Retrying could undo another
    /// member's decision to take the song off the list. Invitation only (None)
    /// is safer to repeat, once per connection until the server confirms it.
    /// Servers without a list receive nothing and cause no listing events.
    pub fn set_listed(&self, name: Option<String>) -> io::Result<()> {
        self.queue_listing(name, self.shared.generation.load(Ordering::Acquire))
    }

    /// A delayed welcome must never publish a project on a later connection.
    pub fn set_initial_listing(&self, name: String) -> io::Result<()> {
        self.queue_listing(Some(name), 1)
    }

    /// A matching snapshot or broadcast is not confirmation of our request.
    pub fn unlisting_pending(&self) -> bool {
        self.shared
            .listing
            .lock()
            .expect("listing")
            .as_ref()
            .is_some_and(|w| w.name.is_none())
    }

    fn queue_listing(&self, name: Option<String>, generation: u64) -> io::Result<()> {
        if name.as_deref().is_some_and(|n| !valid_listing(n)) {
            return Err(invalid(crate::INVALID_LISTING));
        }
        let mut wish = self.shared.listing.lock().expect("listing");
        // A caller can queue a name before the first welcome.
        let current = self.shared.generation.load(Ordering::Acquire);
        if (generation != current && !(generation == 0 && current == 1))
            || (current != 0 && current.is_multiple_of(2))
        {
            return Err(io::Error::other(LISTING_LOST));
        }
        let retry = name.is_none() && wish.as_ref().is_some_and(|w| w.retry);
        *wish = Some(ListingWish {
            name,
            sent: false,
            retry,
        });
        self.worker.thread().unpark();
        Ok(())
    }

    /// Best round trip of the last sixteen clean samples on this connection.
    pub fn rtt_us(&self) -> Option<i64> {
        let rtt = self.shared.rtt.load(Ordering::Relaxed);
        (rtt > 0).then_some(rtt)
    }

    /// How long the server may take to answer. Until a ping has come back alone, that is what
    /// it took while greeting. Its own work is in there, so this is rather too long.
    pub fn answer_time_us(&self) -> i64 {
        let greeting = || self.shared.greeting.load(Ordering::Relaxed);
        self.rtt_us().unwrap_or_else(greeting)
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

    /// Microseconds, using the local estimate until an answer is usable.
    pub fn server_time_us(&self) -> i64 {
        #[cfg(feature = "test-relay")]
        if let Some(now) = crate::test_relay::CLOCK.get() {
            return now;
        }
        let offset = self.shared.offset.load(Ordering::Relaxed);
        #[cfg(feature = "test-relay")]
        crate::test_relay::OFFSET.set(self.clock_correction().map(|_| offset));
        #[cfg(feature = "test-relay")]
        let now = || (crate::test_relay::NOW.get()).map_or_else(now, |it| it / 1_000);
        now().saturating_add(offset)
    }

    /// The last measurement, adjusted if somebody has set the clock since, even offline.
    /// None until the first usable answer.
    pub fn clock_correction(&self) -> Option<ClockCorrection> {
        let measured = *self.shared.correction.lock().expect("clock");
        measured.map(ClockCorrection::adjusted)
    }

    /// Whether the server has said what time it is since the last [`Event::Connected`]. The time
    /// from before is wrong if this computer has slept meanwhile.
    pub fn knows_time(&self) -> bool {
        self.shared.has_told_time.load(Ordering::Acquire)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Do not join a pending connect or disk operation on the UI thread.
        self.shared.stop.store(true, Ordering::Release);
        if let Some(socket) = self.shared.socket.lock().expect("connection").take() {
            socket.close();
        }
        self.shared.wake();
        self.worker.thread().unpark();
    }
}

#[derive(Default)]
struct Clock {
    remote: bool,
    // When they went out, and how far the clock of this computer was ahead of that.
    outstanding: VecDeque<(i64, i64)>,
    probe: Option<i64>,
    short_supported: bool,
    hold_until: Option<Instant>,
    busy_through: i64,
    samples: VecDeque<(i64, i64)>,
    // The clock can use a busy answer even when transfers still need a clean measurement.
    provisional_rtt: Option<i64>,
    starting: Option<ClockStart>,
}

struct ClockStart {
    round_trip: Duration,
    retry: Option<(Instant, ClockAnswer)>,
}

impl ClockStart {
    fn new(round_trip: Duration) -> Self {
        Self {
            round_trip,
            retry: None,
        }
    }
}

#[derive(Clone, Copy)]
struct ClockAnswer {
    sent: i64,
    server: i64,
    received: i64,
    was_ahead: i64,
}

impl ClockAnswer {
    fn round_trip(self) -> Duration {
        Duration::from_micros(self.received.saturating_sub(self.sent).max(0) as u64)
    }

    fn matches_clock(self, ahead: i64) -> bool {
        (ahead - self.was_ahead).abs() < 1_000 * ClockCorrection::TOLERANCE_MS
    }
}

impl Clock {
    const SAMPLES: usize = 16;

    fn ping(&mut self, probe: bool, busy: bool) -> io::Result<Request> {
        let t0 = now();
        track_ping(&mut self.outstanding, (t0, wire::ahead()))?;
        if busy {
            self.busy_through = t0;
        }
        if probe {
            self.probe = Some(t0);
        }
        Ok(Request::Ping {
            t0: if probe { wire::LIST_PING } else { t0 },
        })
    }

    fn pong(
        &mut self,
        mut t0: i64,
        time: i64,
        received: i64,
        transfers: &mut Transfers,
        shared: &Shared,
    ) -> bool {
        // The first Ping carries a capability marker instead of a timestamp.
        // Restore the actual send time even on v2 servers that echo its sign.
        if t0.saturating_abs() == -wire::LIST_PING
            && let Some(sent) = self.probe.take()
        {
            self.short_supported = self.remote && t0 > 0;
            t0 = sent;
        }
        // A long history frame can delay or coalesce pongs.
        let Some(index) = self.outstanding.iter().position(|&(t, _)| t == t0) else {
            return false;
        };
        let (_, was_ahead) = self.outstanding[index];
        self.outstanding.drain(..=index);

        let answer = ClockAnswer {
            sent: t0,
            server: time,
            received,
            was_ahead,
        };
        let ahead = wire::ahead();
        if !answer.matches_clock(ahead) {
            // A ping from before a sleep did not measure the time since then.
            return true;
        }
        if let Some(start) = &mut self.starting
            && answer.round_trip() > start.round_trip + Duration::from_millis(25)
        {
            // An older reply can hold up every answer behind it. Give a fresh ping one
            // round trip to come back, then use the best answer that made it through.
            let wait = (start.round_trip + Duration::from_millis(100)).min(2 * PING);
            let (_, best) = start.retry.get_or_insert((Instant::now() + wait, answer));
            if answer.round_trip() < best.round_trip() || !best.matches_clock(ahead) {
                *best = answer;
            }
            return true;
        }
        self.starting = None;
        self.apply_answer(answer, ahead, transfers, shared);
        true
    }

    fn retry_at(&self) -> Option<Instant> {
        self.starting.as_ref()?.retry.map(|(until, _)| until)
    }

    fn finish_starting(&mut self, at: Instant, transfers: &mut Transfers, shared: &Shared) {
        if let Some(start) = &mut self.starting
            && let Some((until, best)) = start.retry
            && at >= until
        {
            start.retry = None;
            let ahead = wire::ahead();
            if best.matches_clock(ahead) {
                self.starting = None;
                self.apply_answer(best, ahead, transfers, shared);
            }
        }
    }

    fn apply_answer(
        &mut self,
        answer: ClockAnswer,
        ahead: i64,
        transfers: &mut Transfers,
        shared: &Shared,
    ) {
        let ClockAnswer {
            sent: t0,
            server: time,
            received,
            ..
        } = answer;
        // The server read the ping somewhere between send and receipt.
        // Sleep can invalidate even the fastest previous sample. That one is known to half of
        // its own round trip.
        let doubt = self
            .provisional_rtt
            .unwrap_or_else(|| shared.rtt.load(Ordering::Relaxed))
            / 2;
        let earliest = time.saturating_sub(received).saturating_sub(doubt);
        let latest = time.saturating_sub(t0).saturating_add(doubt);
        if !(earliest..=latest).contains(&shared.offset.load(Ordering::Relaxed)) {
            self.samples.clear();
            self.provisional_rtt = None;
        }
        if t0 > self.busy_through && transfers.outstanding() == 0 {
            self.hold_until = None;
            let (rtt, offset) = self.sample(t0, time, received);
            if self.provisional_rtt.is_none_or(|best| rtt <= best)
                || self.samples.len() == Self::SAMPLES
            {
                self.provisional_rtt = None;
                shared.offset.store(offset, Ordering::Relaxed);
            }
            shared.rtt.store(rtt, Ordering::Relaxed);
            if self.short_supported {
                transfers.enable_short_chunks(rtt as u64);
                self.short_supported = false;
            } else {
                transfers.set_round_trip(rtt as u64);
            }
        } else if self.samples.is_empty() {
            // Keep the best provisional clock without using queued replies to measure bandwidth.
            let rtt = received - t0;
            if self.provisional_rtt.is_none_or(|best| rtt < best) {
                self.provisional_rtt = Some(rtt);
                let offset = time.saturating_sub(t0 + rtt / 2);
                shared.offset.store(offset, Ordering::Relaxed);
                shared.rtt.store(0, Ordering::Relaxed);
            }
            // A continuous stream of edits must still let files through
            // between attempts to get a clean sample.
            let at = Instant::now();
            if self.hold_until.is_none_or(|until| at >= until + 2 * PING) {
                self.hold_until = Some(at + 2 * PING);
            }
        }
        let offset = shared.offset.load(Ordering::Relaxed);
        let correction = ClockCorrection::new(offset.saturating_sub(ahead) / 1_000);
        *shared.correction.lock().expect("clock") = Some(correction);
        shared.has_told_time.store(true, Ordering::Release);
    }

    fn sample(&mut self, t0: i64, server: i64, t1: i64) -> (i64, i64) {
        let rtt = t1 - t0;
        if self.samples.len() == Self::SAMPLES {
            self.samples.pop_front();
        }
        self.samples
            .push_back((rtt, server.saturating_sub(t0 + rtt / 2)));
        self.samples
            .iter()
            .min_by_key(|(delay, _)| delay)
            .copied()
            .unwrap_or_default()
    }
}

struct Worker {
    create_until: Option<Instant>,
    resolver: Resolver,
    config: ClientConfig,
    input: mpsc::Receiver<Command>,
    room_input: mpsc::Receiver<(u64, RoomRequest)>,
    output: mpsc::SyncSender<Event>,
    shared: Arc<Shared>,
    pending: VecDeque<Change>,
    pending_ids: HashSet<Id>,
    pause_reason: Option<String>,
    status: Vec<u8>,
    transfers: Transfers,
}

// The first entries in pending have an ack but may still be waiting for
// replay. Only the next unacknowledged entries occupy the sending window.
#[derive(Default)]
struct Window {
    acknowledged: VecDeque<(Id, u64)>,
    expected: HashMap<u64, Id>,
    unacknowledged: usize,
}

const CHANGE_WINDOW: usize = 64;

pub(crate) fn next_delay(delay: Duration) -> Duration {
    (delay * 2).min(Duration::from_secs(5))
}

pub(crate) const BACKOFF: Duration = Duration::from_millis(200);
const PING: Duration = Duration::from_secs(1);

fn track_ping<T>(outstanding: &mut VecDeque<T>, ping: T) -> io::Result<()> {
    // At one ping per second this allows a maximum change in both
    // directions at 256 kbit/s. Only a matching pong retires a ping.
    if outstanding.len() >= 300 {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "The sharing server stopped answering. Check the connection.",
        ));
    }
    outstanding.push_back(ping);
    Ok(())
}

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
            let result = self.connect(&mut delay);
            if self.end_listing() {
                self.emit(Event::ListingFailed {
                    reason: LISTING_LOST.into(),
                });
            }
            match result {
                Ok(()) => break,
                Err(e) if !self.stopped() => self.emit(Event::Disconnected {
                    reason: match e.kind() {
                        // The socket's own words name a resource and a number.
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                            "It stopped answering.".into()
                        }
                        _ => e.to_string(),
                    },
                }),
                Err(_) => break,
            }
            let until = Instant::now() + delay;
            while Instant::now() < until && !self.stopped() {
                thread::park_timeout(until.saturating_duration_since(Instant::now()));
            }
            delay = next_delay(delay);
        }
    }

    // Return whether a caller needs to know about an abandoned publication.
    fn end_listing(&self) -> bool {
        let mut wish = self.shared.listing.lock().expect("listing");
        let supported = self.shared.can_list.swap(false, Ordering::AcqRel);
        let Some(w) = wish.as_mut() else { return false };
        if w.name.is_none() && (supported || w.retry) {
            w.retry = true;
            w.sent = false;
            return false;
        }
        *wish = None;
        supported
    }

    fn connect(&mut self, delay: &mut Duration) -> io::Result<()> {
        // Only the first attempt may create, even if its welcome never arrives.
        let create_until = self.create_until.take();
        let key = self.config.key.take();
        let config = &self.config;
        let until = create_until.unwrap_or_else(|| Instant::now() + SILENCE);
        let auth = if create_until.is_some() {
            // An unkeyed server also accepts CHECK_KEY. The actual Hello
            // still distinguishes a missing key from an all-zero key.
            Auth::Key(key.unwrap_or_default())
        } else {
            Auth::Project {
                id: config.project,
                secret: config.secret,
            }
        };
        let socket = match Connection::connect(
            &config.address,
            &config.tls,
            &self.resolver,
            Some(&auth),
            until,
        ) {
            Ok(Opening::Connected(socket)) => socket,
            Ok(Opening::Refused(reason)) => return self.refused(reason),
            Ok(Opening::Checked) => return Err(invalid("Expected a Moss welcome.")),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                // A new network can intercept TLS after a successful welcome.
                // Never bypass verification or discard the queued edits.
                if self.shared.generation.load(Ordering::Acquire) != 0 {
                    if crate::connection::certificate_error(&e) {
                        *delay = (*delay).max(Duration::from_secs(2));
                    }
                    return Err(e);
                }
                self.emit(Event::Refused {
                    reason: e.to_string(),
                });
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        *self.shared.socket.lock().expect("connection") = Some(socket.clone());
        let result = self.session(&socket, delay, until, create_until.is_some(), key);
        self.shared.socket.lock().expect("connection").take();
        crate::connection::ask_again(&self.config.address);
        result
    }

    fn refused(&self, reason: String) -> io::Result<()> {
        if reason == wire::TOO_MANY_CONNECTIONS {
            return Err(io::Error::other(reason));
        }
        self.emit(Event::Refused {
            reason: version_message(reason),
        });
        Ok(())
    }

    fn session(
        &mut self,
        socket: &Connection,
        delay: &mut Duration,
        until: Instant,
        create: bool,
        key: Option<[u8; 32]>,
    ) -> io::Result<()> {
        if self.stopped() {
            return Ok(());
        }
        if let Some(status) = self.shared.status.lock().expect("status").take() {
            self.status = status;
        }
        let config = &self.config;
        let start = now();
        let (welcome, round_trip) = wire::greet_timed(
            socket,
            &Hello {
                project: config.project,
                secret: config.secret,
                key,
                create,
                seen: config.seen,
                person: Person {
                    id: config.person,
                    name: config.name.clone(),
                    colour: config.colour,
                    status: self.status.clone(),
                },
            },
            until,
        )?;
        match welcome {
            Reply::Welcome => (),
            Reply::Refused(reason) => return self.refused(reason),
            _ => return Err(invalid("Expected a Moss welcome.")),
        }
        // Two questions with an answer each.
        let greeting = (now() - start) / 2;
        self.shared.greeting.store(greeting, Ordering::Relaxed);
        thread::scope(|scope| {
            let (tx, rx) = mpsc::sync_channel(4);
            let worker = thread::current();
            let reader = socket;
            thread::Builder::new().spawn_scoped(scope, move || {
                loop {
                    let message = wire::read(
                        reader,
                        wire::FRAME_LIMIT,
                        wire::Deadline::Frame(Instant::now()),
                    );
                    if matches!(message, Ok(Reply::Alive)) {
                        continue;
                    }
                    let failed = message.is_err();
                    if failed {
                        // Do this before sending to the bounded channel. Its
                        // consumer might be blocked in a TLS or TCP write.
                        reader.close();
                    }
                    // The worker may still be writing a large change when a Pong arrives.
                    let sent = tx.send((message, now()));
                    worker.unpark();
                    if failed || sent.is_err() {
                        break;
                    }
                }
            })?;
            let result = self.pump(socket, rx, delay, round_trip);
            self.shared
                .generation
                .update(Ordering::Release, Ordering::Relaxed, |n| {
                    n.next_multiple_of(2)
                });
            self.shared.wake();
            socket.close();
            result
        })
    }

    fn receive(&mut self, reply: Reply, sent: &mut Window) -> io::Result<()> {
        match reply {
            Reply::Ack(id, number) if number > 0 => {
                if sent.unacknowledged == 0 {
                    return Err(invalid("Unexpected acknowledgement."));
                }
                if self.pending[sent.acknowledged.len()].id != id {
                    return Err(invalid("Acknowledgement out of order."));
                }
                sent.unacknowledged -= 1;
                sent.acknowledged.push_back((id, number));
                if number > self.config.seen && sent.expected.insert(number, id).is_some() {
                    return Err(invalid("Duplicate acknowledgement number."));
                }
            }
            Reply::Change(number, change)
                if self.config.seen.checked_add(1) == Some(number)
                    && change.bytes.len() <= MAX_CHANGE =>
            {
                if sent
                    .expected
                    .remove(&number)
                    .is_some_and(|id| id != change.id)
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
            | Reply::ProjectFull(_)
            | Reply::UploadFull(_)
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
        while let Some(&(id, number)) = sent.acknowledged.front()
            && number <= self.config.seen
        {
            sent.acknowledged.pop_front();
            self.pending_ids.remove(&id);
            self.pending.pop_front();
            self.emit(Event::Acknowledged { id, number });
        }
        Ok(())
    }

    fn command(&mut self, socket: &Connection, command: Command) -> io::Result<()> {
        match command {
            Command::Send(change) => {
                // A second copy could look like a retry to a server
                // still draining a batch refused for lack of space.
                if self.pending_ids.insert(change.id) {
                    self.pending.push_back(change);
                }
            }
            Command::File(job) => self.transfers.push(job),
            Command::Status => {
                let status = self.shared.status.lock().expect("status").take();
                if let Some(status) = status {
                    self.status = status;
                    wire::write(socket, &Request::Status(self.status.clone()))?;
                }
            }
        }
        Ok(())
    }

    fn pump(
        &mut self,
        socket: &Connection,
        rx: mpsc::Receiver<(io::Result<Reply>, i64)>,
        delay: &mut Duration,
        round_trip: Duration,
    ) -> io::Result<()> {
        let connected = Instant::now();
        self.transfers.reconnect();
        self.shared.rtt.store(0, Ordering::Relaxed);
        self.shared.has_told_time.store(false, Ordering::Release);
        let remote = matches!(self.config.address, Address::Tls { .. });
        let mut awaiting_room = None;
        let mut room_number = 0;
        let mut can_restore = false;
        let generation = self.shared.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.shared.wake();
        self.emit(Event::Connected);
        let mut sent = Window::default();
        let mut retry_at = None;
        let mut retry_delay = PING;
        let mut ping = connected;
        let mut awaiting_listing = false;
        let mut clock = Clock {
            remote,
            hold_until: remote.then_some(connected + 2 * PING),
            starting: remote.then(|| ClockStart::new(round_trip)),
            ..Clock::default()
        };
        while !self.stopped() {
            let mut idle = true;
            if let Ok((message, received)) = rx.try_recv() {
                idle = false;
                match message? {
                    Reply::Listed { name, confirmed }
                        if name.as_deref().is_none_or(valid_listing) =>
                    {
                        if confirmed {
                            awaiting_listing = false;
                            let mut wish = self.shared.listing.lock().expect("listing");
                            if wish.as_ref().is_some_and(|w| w.sent && w.name == name) {
                                *wish = None;
                            }
                        }
                        self.shared.can_list.store(true, Ordering::Release);
                        self.emit(Event::Listed(name));
                    }
                    Reply::ListingFailed(reason) if awaiting_listing => {
                        awaiting_listing = false;
                        // Leave a refused removal marked sent until reconnect.
                        let mut wish = self.shared.listing.lock().expect("listing");
                        if wish.as_ref().is_some_and(|w| w.sent && w.name.is_some()) {
                            *wish = None;
                        }
                        drop(wish);
                        self.emit(Event::ListingFailed { reason });
                    }
                    Reply::Refused(reason)
                        if matches!(
                            reason.as_str(),
                            storage_limits::FULL
                                | storage_limits::PROJECT_FULL
                                | storage_limits::CHANGE_LIMIT
                        ) =>
                    {
                        // The server skipped the unacknowledged tail. An earlier
                        // ack can still be waiting for its place in replay.
                        sent.unacknowledged = 0;
                        retry_at = Some(Instant::now() + retry_delay);
                        retry_delay = (retry_delay * 2).min(Duration::from_secs(60));
                        if self.pause_reason.as_ref() != Some(&reason) {
                            self.pause_reason = Some(reason.clone());
                            self.emit(Event::ChangesPaused { reason });
                        }
                    }
                    Reply::Refused(reason) => {
                        self.emit(Event::Refused { reason });
                        return Ok(());
                    }
                    Reply::Pong { t0, .. } if t0.saturating_abs() == wire::RESTORE_ROOM_PING => {
                        if t0 < 0 && room_number == 0 && awaiting_room.is_none() {
                            can_restore = true;
                            self.emit(Event::RoomEmpty { generation });
                        }
                    }
                    Reply::Pong { t0, time } => {
                        let retrying = clock.retry_at().is_some();
                        // A relay that repeatedly welcomes and then drops us
                        // must not trigger a tight reconnect loop.
                        if clock.pong(t0, time, received, &mut self.transfers, &self.shared)
                            && connected.elapsed() >= 5 * PING
                        {
                            *delay = BACKOFF;
                        }
                        if !retrying && clock.retry_at().is_some() {
                            ping = Instant::now();
                        }
                    }
                    reply => {
                        if matches!(reply, Reply::Ack(..)) {
                            retry_at = None;
                        }
                        if let Reply::Room(room) = &reply
                            && room.number > room_number
                        {
                            room_number = room.number;
                            awaiting_room = None;
                        }
                        // Older servers can start replay before the initial probe.
                        if matches!(reply, Reply::Change(..)) {
                            clock.busy_through = now();
                        }
                        self.receive(reply, &mut sent)?;
                        if self.pending.is_empty() {
                            self.pause_reason = None;
                            retry_delay = PING;
                        }
                    }
                }
            }
            let at = Instant::now();
            clock.finish_starting(at, &mut self.transfers, &self.shared);
            if at >= ping {
                let request = clock.ping(ping == connected, self.transfers.outstanding() > 0)?;
                wire::write(socket, &request)?;
                ping = Instant::now() + PING;
            }
            if !awaiting_listing && self.shared.can_list.load(Ordering::Acquire) {
                let request = {
                    let mut wish = self.shared.listing.lock().expect("listing");
                    wish.as_mut().filter(|w| !w.sent).map(|w| {
                        w.sent = true;
                        Request::SetListed(w.name.clone())
                    })
                };
                if let Some(request) = request {
                    awaiting_listing = true;
                    wire::write(socket, &request)?;
                }
            }
            // A transport command can pass the whole backlog of edits and files.
            if let Ok((when, request)) = self.room_input.try_recv() {
                if when != generation {
                    continue;
                }
                match request {
                    RoomRequest::Set(mut room) => {
                        can_restore = false;
                        awaiting_room = Some(Instant::now() + Duration::from_secs(2));
                        room.number = 0;
                        wire::write(socket, &Request::Room(room))?;
                    }
                    RoomRequest::Probe if room_number == 0 && awaiting_room.is_none() => {
                        wire::write(
                            socket,
                            &Request::Ping {
                                t0: wire::RESTORE_ROOM_PING,
                            },
                        )?;
                    }
                    RoomRequest::Restore(mut room)
                        if can_restore
                            && room_number == 0
                            && (1..wire::RESTORE_ROOM).contains(&room.number) =>
                    {
                        can_restore = false;
                        room.number |= wire::RESTORE_ROOM;
                        wire::write(socket, &Request::Room(room))?;
                    }
                    _ => {}
                }
                continue;
            }
            if let Ok(command) = self.input.try_recv() {
                idle = false;
                self.command(socket, command)?;
            }
            // While paused, retry only the first refused change. Its ack
            // opens the window for later edits again.
            if sent.unacknowledged < CHANGE_WINDOW
                && retry_at.is_none_or(|at| sent.unacknowledged == 0 && Instant::now() >= at)
                && let Some(change) = self
                    .pending
                    .get(sent.acknowledged.len() + sent.unacknowledged)
            {
                idle = false;
                wire::write(socket, &Request::Send(change.clone()))?;
                sent.unacknowledged += 1;
            }
            if let Some(event) = self.transfers.finished() {
                idle = false;
                self.emit(event);
            }
            // A newer command can replace our echo in the server's outbox.
            if awaiting_room.is_some_and(|until| Instant::now() >= until) {
                awaiting_room = None;
            }
            let in_room = awaiting_room.is_some() || self.shared.in_room.load(Ordering::Relaxed);
            self.transfers
                .set_realtime(in_room || self.shared.is_talking());
            if (!remote || clock.hold_until.is_none_or(|until| Instant::now() >= until))
                && let Some(request) = self.transfers.request()
            {
                idle = false;
                match request {
                    Ok(request) => {
                        // A pong just after the last chunk still includes its delay.
                        clock.busy_through = now();
                        wire::write(socket, &request)?;
                    }
                    Err(event) => self.emit(event),
                }
            }
            if idle {
                let wake = clock.retry_at().map_or(ping, |until| ping.min(until));
                thread::park_timeout(wake.saturating_duration_since(Instant::now()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_follows_a_clock_set_between_answers() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = Client::join(crate::tests::config(listener.local_addr().unwrap(), 1));
        let start = ClockCorrection::new(0).started_ms;
        for set_by in [600_000, -600_000, 300, -300] {
            let measured = ClockCorrection {
                milliseconds: 42,
                started_ms: start - set_by,
            };
            *client.shared.correction.lock().unwrap() = Some(measured);
            let moved = client.clock_correction().unwrap();
            let shift = moved.started_ms - measured.started_ms;
            assert!(
                (shift - set_by).abs() < 100,
                "expected {set_by} ms, got {shift} ms"
            );
            assert_eq!(moved.now(), 42 - shift);
        }
    }

    #[test]
    fn heartbeat_continues_during_an_ordinary_chunk_write() {
        use crate::{CHUNK_SIZE, tests};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let temp = tests::Temp::new();
        let config = tests::config(listener.local_addr().unwrap(), 1);
        let remote = matches!(config.address, Address::Tls { .. });
        let (rooms, room_input) = mpsc::channel();
        let (commands, input) = mpsc::channel();
        let (output, events) = mpsc::sync_channel(128);
        let shared = Arc::new(Shared::default());
        let same = config.clone();
        let mut transfers = Transfers::new(shared.stop.clone());
        let (started, writing) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        transfers.before_write = Some(Box::new(move |_| {
            started.send(()).unwrap();
            let _ = wait.recv_timeout(tests::LIMIT);
            Ok(())
        }));
        let mut worker = Worker {
            create_until: None,
            config,
            resolver: Resolver::default(),
            shared: shared.clone(),
            input,
            room_input,
            output,
            pending: VecDeque::new(),
            pending_ids: HashSet::new(),
            pause_reason: None,
            status: Vec::new(),
            transfers,
        };
        let client = Client {
            remote,
            config: same,
            rooms,
            commands,
            events,
            shared,
            worker: thread::spawn(move || worker.run()),
        };
        let (socket, _) = tests::accept_hello(&listener);
        wire::write(&socket, &Reply::Welcome).unwrap();
        let next = || wire::read::<Request>(&socket, 1024, Instant::now() + tests::LIMIT).unwrap();
        assert!(matches!(next(), Request::Ping { .. }));
        let hash = [1; 32];
        client.download(hash, &temp.0);
        assert!(matches!(next(), Request::Get { offset: 0, .. }));
        wire::write(
            &socket,
            &Reply::Chunk {
                hash,
                offset: 0,
                total: CHUNK_SIZE as u64 + 1,
                bytes: vec![1; CHUNK_SIZE],
            },
        )
        .unwrap();
        writing.recv_timeout(tests::LIMIT).unwrap();
        let Request::Ping { t0 } = next() else {
            panic!("expected a heartbeat during the write")
        };
        wire::write(&socket, &Reply::Pong { t0, time: now() }).unwrap();
        assert_eq!(client.poll(), [Event::Connected]);
        release.send(()).unwrap();
        assert!(matches!(next(), Request::Get { offset, .. } if offset == CHUNK_SIZE as u64));
        assert!(
            matches!(client.poll().as_slice(), [Event::FileProgress { done, .. }] if *done == CHUNK_SIZE as u64)
        );
    }

    /// Each answer leaves room for an error of half of its round trip. A slow one can just miss
    /// the time that a fast one gave, and still knows less.
    #[test]
    fn a_slow_answer_does_not_replace_the_time_of_a_fast_one() {
        let mut clock = Clock::default();
        let (mut transfers, shared) = (Transfers::default(), Shared::default());
        // The clocks are the same.
        for (there, back) in [(300, 100), (50, 120_000)] {
            let Request::Ping { t0 } = clock.ping(false, false).unwrap() else {
                panic!()
            };
            let time = t0 + there;
            assert!(clock.pong(t0, time, time + back, &mut transfers, &shared));
            let error = shared.offset.load(Ordering::Relaxed);
            assert!(error.abs() <= 200, "{error} us wrong");
        }
    }

    #[test]
    fn a_late_first_answer_waits_for_a_faster_one() {
        let mut clock = Clock {
            starting: Some(ClockStart::new(Duration::from_millis(40))),
            ..Clock::default()
        };
        let (mut transfers, shared) = (Transfers::default(), Shared::default());
        let Request::Ping { t0 } = clock.ping(false, false).unwrap() else {
            panic!()
        };
        assert!(clock.pong(t0, t0 + 20_000, t0 + 140_000, &mut transfers, &shared));
        assert!(!shared.has_told_time.load(Ordering::Acquire));
        let Request::Ping { t0 } = clock.ping(false, true).unwrap() else {
            panic!()
        };
        assert!(clock.pong(t0, t0 + 20_000, t0 + 40_000, &mut transfers, &shared));
        assert!(shared.has_told_time.load(Ordering::Acquire));
        assert_eq!(shared.offset.load(Ordering::Relaxed), 0);
        assert_eq!(shared.rtt.load(Ordering::Relaxed), 0, "busy connection");

        let Request::Ping { t0 } = clock.ping(false, true).unwrap() else {
            panic!()
        };
        assert!(clock.pong(t0, t0 + 20_000, t0 + 180_000, &mut transfers, &shared));
        assert_eq!(shared.offset.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_slow_clean_answer_does_not_displace_a_faster_startup_clock() {
        let mut clock = Clock {
            starting: Some(ClockStart::new(Duration::from_millis(40))),
            ..Clock::default()
        };
        let (mut transfers, shared) = (Transfers::default(), Shared::default());
        let Request::Ping { t0 } = clock.ping(false, true).unwrap() else {
            panic!()
        };
        assert!(clock.pong(t0, t0 + 20_000, t0 + 40_000, &mut transfers, &shared));
        assert_eq!(shared.offset.load(Ordering::Relaxed), 0);
        assert_eq!(shared.rtt.load(Ordering::Relaxed), 0);

        let sent = t0 + 1_000_000;
        clock.outstanding.push_back((sent, wire::ahead()));
        assert!(clock.pong(sent, sent + 20_000, sent + 180_000, &mut transfers, &shared));
        assert_eq!(shared.offset.load(Ordering::Relaxed), 0);
        assert_eq!(shared.rtt.load(Ordering::Relaxed), 180_000);

        let sent = sent + 1_000_000;
        clock.outstanding.push_back((sent, wire::ahead()));
        assert!(clock.pong(sent, sent + 18_000, sent + 38_000, &mut transfers, &shared));
        assert_eq!(shared.offset.load(Ordering::Relaxed), -1_000);
        assert_eq!(shared.rtt.load(Ordering::Relaxed), 38_000);
    }

    #[test]
    fn a_busy_startup_answer_ages_out_after_sixteen_clean_answers() {
        let mut clock = Clock::default();
        let (mut transfers, shared) = (Transfers::default(), Shared::default());
        let Request::Ping { t0 } = clock.ping(false, true).unwrap() else {
            panic!()
        };
        assert!(clock.pong(t0, t0 + 20_000, t0 + 40_000, &mut transfers, &shared));
        for n in 1..=16 {
            let sent = t0 + n * 1_000_000;
            clock.outstanding.push_back((sent, wire::ahead()));
            assert!(clock.pong(sent, sent + 20_000, sent + 180_000, &mut transfers, &shared));
            let expected = if n < 16 { 0 } else { -70_000 };
            assert_eq!(shared.offset.load(Ordering::Relaxed), expected);
        }
    }

    #[test]
    fn the_best_answer_counts_when_the_clock_retry_ends() {
        let mut clock = Clock {
            starting: Some(ClockStart::new(Duration::from_millis(40))),
            ..Clock::default()
        };
        let (mut transfers, shared) = (Transfers::default(), Shared::default());
        let mut until = None;
        for (there, back) in [(20_000, 280_000), (90_000, 110_000), (20_000, 380_000)] {
            let Request::Ping { t0 } = clock.ping(false, false).unwrap() else {
                panic!()
            };
            assert!(clock.pong(t0, t0 + there, t0 + there + back, &mut transfers, &shared));
            let next = clock.retry_at().unwrap();
            let first = until.get_or_insert(next);
            assert_eq!(*first, next);
        }
        let until = until.unwrap();
        clock.finish_starting(until - Duration::from_micros(1), &mut transfers, &shared);
        assert!(!shared.has_told_time.load(Ordering::Acquire));
        clock.finish_starting(until, &mut transfers, &shared);
        assert!(shared.has_told_time.load(Ordering::Acquire));
        assert_eq!(shared.offset.load(Ordering::Relaxed), -10_000);
        assert_eq!(shared.rtt.load(Ordering::Relaxed), 200_000);
    }

    #[test]
    fn a_held_answer_from_before_sleep_cannot_finish_startup() {
        let mut clock = Clock {
            starting: Some(ClockStart::new(Duration::from_millis(40))),
            ..Clock::default()
        };
        let (mut transfers, shared) = (Transfers::default(), Shared::default());
        let Request::Ping { t0 } = clock.ping(false, false).unwrap() else {
            panic!()
        };
        assert!(clock.pong(t0, t0 + 20_000, t0 + 140_000, &mut transfers, &shared));
        let (until, answer) = clock.starting.as_mut().unwrap().retry.as_mut().unwrap();
        answer.was_ahead -= 8 * 3600 * 1_000_000;
        let expired = *until;
        clock.finish_starting(expired, &mut transfers, &shared);
        assert!(!shared.has_told_time.load(Ordering::Acquire));
        let Request::Ping { t0 } = clock.ping(false, false).unwrap() else {
            panic!()
        };
        assert!(clock.pong(t0, t0 + 20_000, t0 + 140_000, &mut transfers, &shared));
        assert!(!shared.has_told_time.load(Ordering::Acquire));
        assert!(clock.retry_at().is_some());
    }

    #[test]
    fn an_answer_as_fast_as_the_greeting_puts_the_clock_in_step_at_once() {
        let mut clock = Clock {
            starting: Some(ClockStart::new(Duration::from_millis(400))),
            ..Clock::default()
        };
        let (mut transfers, shared) = (Transfers::default(), Shared::default());
        let Request::Ping { t0 } = clock.ping(false, false).unwrap() else {
            panic!()
        };
        assert!(clock.pong(t0, t0 + 200_000, t0 + 400_000, &mut transfers, &shared));
        assert!(shared.has_told_time.load(Ordering::Acquire));
        assert!(clock.retry_at().is_none());
    }

    #[test]
    fn old_server_echo_keeps_original_v2_requests() {
        let mut clock = Clock {
            remote: true,
            ..Clock::default()
        };
        let mut transfers = Transfers::default();
        let shared = Shared::default();
        let Request::Ping { t0 } = clock.ping(true, false).unwrap() else {
            panic!()
        };
        assert!(t0 < 0);
        let time = now();
        assert!(clock.pong(t0, time, time, &mut transfers, &shared));
        assert!(clock.outstanding.is_empty());
        assert!(clock.probe.is_none());
        transfers.set_realtime(true);
        transfers.push(Job {
            hash: [0; 32],
            path: PathBuf::new(),
            upload: false,
        });
        assert!(matches!(transfers.request(), Some(Ok(Request::Get { .. }))));
    }

    #[test]
    fn busy_probe_cannot_extend_the_deadline() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let invite = crate::Invite::new(addr).unwrap();
        let backoff = Duration::from_secs(60);
        let until = Instant::now() + backoff / 2;
        let worker = thread::spawn(move || {
            probe_reply(
                &addr.into(),
                &TlsOptions::default(),
                &probe_hello(Some(&invite)),
                until,
                backoff,
            )
        });
        let (socket, _) = crate::tests::accept_hello(&listener);
        wire::write(&socket, &Reply::Refused(wire::TOO_MANY_CONNECTIONS.into())).unwrap();
        assert_eq!(
            worker.join().unwrap().unwrap_err().to_string(),
            wire::TOO_MANY_CONNECTIONS
        );
    }

    #[test]
    fn unanswered_pings_end_a_one_way_connection() {
        let mut pending = VecDeque::new();
        // A 4 MiB frame at 256 kbit/s can queue over two minutes of pongs.
        for t in 0..150 {
            track_ping(&mut pending, t).unwrap();
        }
        assert!((150..=300).any(|t| track_ping(&mut pending, t).is_err()));
    }

    #[test]
    fn a_busy_connection_accepts_its_first_clock_sample() {
        let mut clock = Clock::default();
        let shared = Shared::default();
        let Request::Ping { t0 } = clock.ping(false, true).unwrap() else {
            panic!()
        };
        let hours = 8 * 3600 * 1_000_000_i64;
        let time = t0 + 50_000 + hours;
        assert!(clock.pong(t0, time, t0 + 100_000, &mut Transfers::default(), &shared));
        assert_eq!(shared.offset.load(Ordering::Relaxed), hours);
    }

    #[test]
    fn repeated_busy_pongs_leave_time_for_transfers() {
        let mut clock = Clock::default();
        let shared = Shared::default();
        for _ in 0..2 {
            let Request::Ping { t0 } = clock.ping(false, true).unwrap() else {
                panic!()
            };
            assert!(clock.pong(t0, t0 + 1, t0 + 2, &mut Transfers::default(), &shared));
            if clock
                .hold_until
                .is_some_and(|until| until <= Instant::now())
            {
                return;
            }
            clock.hold_until = Some(Instant::now() - PING);
        }
        panic!("each busy pong extended the pause");
    }

    #[test]
    fn a_sleep_invalidates_even_a_faster_clock_sample() {
        let mut clock = Clock::default();
        let shared = Shared::default();
        clock.sample(100, 101, 102);
        let t0 = 200;
        clock.outstanding.push_back((t0, wire::ahead()));
        clock.busy_through = t0;
        let hours = 8 * 3600 * 1_000_000_i64;
        let time = t0 + 50_000 + hours;
        assert!(clock.pong(t0, time, t0 + 100_000, &mut Transfers::default(), &shared));
        assert_eq!(shared.offset.load(Ordering::Relaxed), hours);
    }

    #[test]
    fn an_answer_from_before_a_sleep_does_not_correct_the_clock() {
        let mut clock = Clock::default();
        let shared = Shared::default();
        let correction = || *shared.correction.lock().unwrap();
        let mut answer = |was_ahead: i64, late: i64| {
            let t0 = now();
            clock.outstanding.push_back((t0, was_ahead));
            assert!(clock.pong(t0, t0 - late, t0, &mut Transfers::default(), &shared));
        };
        assert_eq!(correction(), None);
        let minutes = 5 * 60 * 1_000_000;
        answer(wire::ahead(), minutes);
        let measured = correction().unwrap();
        assert!((measured.now() + 300_000).abs() < 100, "{measured:?}");
        // It was asked eight hours ago, and `now` has stood still since.
        answer(wire::ahead() - 8 * 3600 * 1_000_000, 2 * minutes);
        assert_eq!(correction(), Some(measured));
        answer(wire::ahead(), 2 * minutes);
        assert!((correction().unwrap().now() + 600_000).abs() < 100);
    }

    #[test]
    fn clock_forgets_the_old_minimum_after_sixteen_new_samples() {
        let mut clock = Clock::default();
        assert_eq!(clock.sample(100, 201, 102), (2, 100));
        for _ in 0..15 {
            assert_eq!(clock.sample(100, 201, 140), (2, 100));
        }
        assert_eq!(clock.sample(100, 201, 140), (40, 81));
    }
}
