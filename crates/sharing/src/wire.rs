//! Frame and validate sharing protocol messages.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
#[cfg(unix)]
use std::os::fd::AsFd as Handle;
#[cfg(windows)]
use std::os::windows::io::AsSocket as Handle;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

#[cfg(unix)]
use crate::clock_correction::clock_us;
use crate::{Change, Hash, Id, ListedSession, MAX_CHANGE, Person, PlaybackCommand};

pub const PREFACE: &[u8; 6] = b"MOSS\x00\x02";
pub const TOO_MANY_CONNECTIONS: &str =
    "This project has too many open connections on the sharing server.";
pub const VERSION_ERROR: &str =
    "The server runs a different version of Moss. Update Moss on both sides.";
// Asks for a voice connection (voice_chat.rs) beside that of the project. Older servers have no
// such history position, and say that they are missing changes.
pub const VOICE: u64 = u64::MAX - 4;
// Unreachable history positions reserve read-only probes in Hello.
pub const LIST_SESSIONS: u64 = u64::MAX - 3;
pub const CHECK_KEY: u64 = u64::MAX - 2;
pub const CHECK_SERVER: u64 = u64::MAX - 1;
pub const CHECK_INVITE: u64 = u64::MAX;
pub const MAX_SESSIONS: usize = 500;
// Also ask for short chunks. 0.2.2 only sends a Pong with the magnitude.
pub const LIST_PING: i64 = -i64::MAX;
// A server that can restore playback answers with the negative value while its room is empty.
pub const RESTORE_ROOM_PING: i64 = i64::MAX - 1;
// Set only in a Room request. The reply keeps the original number.
pub const RESTORE_ROOM: u64 = 1 << 63;
// The text also tells a new client that the server does not know VOICE. Never change it.
pub const MISSING_CHANGES: &str =
    "The server is missing changes. Check the project and server backup.";
pub const NOT_IN_PROJECT: &str = "Open the project before joining its call.";
pub const BAD_INVITE: &str = "Cannot join. Check the invite and try again.";
pub const MAX_CLIENTS: usize = 32;
pub const FRAME_LIMIT: usize = MAX_CHANGE + 128;
pub const SILENCE: Duration = Duration::from_secs(10);

#[derive(Serialize, Deserialize)]
pub struct Hello {
    pub project: Id,
    pub secret: [u8; 32],
    pub person: Person,
    pub seen: u64,
    pub create: bool,
    pub key: Option<[u8; 32]>,
}

#[derive(Serialize, Deserialize)]
pub enum Request {
    Send(Change),
    Room(PlaybackCommand),
    Status(Vec<u8>),
    Ping {
        t0: i64,
    },
    Offer {
        hash: Hash,
        total: u64,
    },
    Put {
        hash: Hash,
        total: u64,
        offset: u64,
        bytes: Vec<u8>,
    },
    Get {
        hash: Hash,
        offset: u64,
    },
    // Optional v2 extension. A negative first Ping asks about short chunks.
    // Old servers echo it unchanged, supporting servers echo its magnitude.
    GetShort {
        hash: Hash,
        offset: u64,
    },
    SetListed(Option<String>),
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Reply {
    Welcome,
    Refused(String),
    Change(u64, Change),
    Ack(Id, u64),
    Room(PlaybackCommand),
    People(Vec<Person>),
    Pong {
        t0: i64,
        time: i64,
    },
    Resume(Hash, u64),
    Uploaded(Hash),
    BadHash(Hash),
    Chunk {
        hash: Hash,
        total: u64,
        offset: u64,
        bytes: Vec<u8>,
    },
    Missing(Hash),
    Available(Hash),
    Checked,
    // The server is receiving a long request. Pings queued behind it
    // cannot reach the server until the last byte arrives.
    Alive,
    Ready,
    UploadFull(Hash),
    ProjectFull(Hash),
    Sessions(Vec<ListedSession>),
    Listed {
        name: Option<String>,
        // Another member's update must never retire our own pending request.
        confirmed: bool,
    },
    ListingFailed(String),
}

pub fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

pub fn encode(value: &impl Serialize) -> io::Result<Vec<u8>> {
    postcard::to_stdvec(value).map_err(invalid)
}

pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> io::Result<T> {
    let (value, rest) = postcard::take_from_bytes(bytes).map_err(invalid)?;
    if !rest.is_empty() {
        return Err(invalid("Unexpected data after message."));
    }
    Ok(value)
}

// Do not send Hello until the server accepts our version. Closing a
// socket with unread bytes can reset TCP and discard the v1 refusal.
pub fn greet<T: Input>(
    socket: impl TimedWrite + Copy + std::ops::Deref<Target = T>,
    hello: &Hello,
    until: Instant,
) -> io::Result<Reply> {
    greet_timed(socket, hello, until).map(|(reply, _)| reply)
}

pub(crate) fn greet_timed<T: Input>(
    mut socket: impl TimedWrite + Copy + std::ops::Deref<Target = T>,
    hello: &Hello,
    until: Instant,
) -> io::Result<(Reply, Duration)> {
    let start = Instant::now();
    socket.write_all_until(PREFACE, until)?;
    let reply = read(&*socket, 1024, until)?;
    // Welcome can include opening a project on disk.
    let round_trip = start.elapsed();
    match reply {
        Reply::Ready => {
            write_until(socket, &encode(hello)?, until)?;
            let limit = if hello.seen == LIST_SESSIONS {
                FRAME_LIMIT
            } else {
                1024
            };
            read(&*socket, limit, until).map(|reply| (reply, round_trip))
        }
        Reply::Refused(reason) => Ok((Reply::Refused(reason), round_trip)),
        _ => Err(invalid(
            "Expected a Moss sharing server. Check the address and port.",
        )),
    }
}

// On macOS shutdown can leave a send asleep until its socket timeout.
// Keep each wait short, and renew the budget only after a positive write.
pub const WRITE_WAIT: Duration = Duration::from_millis(200);
pub trait TimedWrite {
    fn write_until(&mut self, bytes: &[u8], until: Instant) -> io::Result<usize>;

    fn write_all_until(&mut self, mut bytes: &[u8], until: Instant) -> io::Result<()> {
        while !bytes.is_empty() {
            remaining(until)?;
            let n = self.write_until(bytes, until)?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            bytes = &bytes[n..];
        }
        remaining(until)?;
        Ok(())
    }
}

impl<W: Write> TimedWrite for W {
    fn write_until(&mut self, bytes: &[u8], _: Instant) -> io::Result<usize> {
        self.write(bytes)
    }
}

#[derive(Clone, Copy)]
pub struct Output<'a, S = &'a TcpStream>(pub S, pub &'a AtomicBool);
impl<S: Write + Handle> TimedWrite for Output<'_, S> {
    fn write_until(&mut self, bytes: &[u8], until: Instant) -> io::Result<usize> {
        let until = until.min(Instant::now() + SILENCE);
        loop {
            if self.1.load(Ordering::Acquire) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            #[cfg(windows)]
            if !crate::windows::has_room(&self.0, WRITE_WAIT)? {
                if Instant::now() >= until {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                continue;
            }
            match self.0.write(&bytes[..bytes.len().min(64 * 1024)]) {
                // Windows sends them all the same, so there no write may be repeated.
                Err(e)
                    if cfg!(unix)
                        && matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock
                                | io::ErrorKind::TimedOut
                                | io::ErrorKind::Interrupted
                        ) =>
                {
                    if Instant::now() >= until {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
                result => return result,
            }
        }
    }
}

/// Ends a connection and wakes who reads from it. Who writes looks at the sign of its
/// [`Output`], which the reader sets when it is done.
pub fn hang_up(socket: &TcpStream) {
    let _ = socket.shutdown(Shutdown::Both);
    #[cfg(windows)]
    crate::windows::wake(socket);
}

// Allow twice the transfer time at 256 kbit/s, plus the idle budget.
// A slow but positive read or write never resets the start of a frame.
fn frame_end(start: Instant, size: usize) -> Instant {
    start + SILENCE + Duration::from_secs(size.div_ceil(16_000) as u64)
}

pub fn write(socket: impl TimedWrite, value: &impl Serialize) -> io::Result<()> {
    write_from(socket, value, Instant::now())
}

fn write_from(socket: impl TimedWrite, value: &impl Serialize, start: Instant) -> io::Result<()> {
    let bytes = encode(value)?;
    write_until(socket, &bytes, frame_end(start, bytes.len()))
}

fn write_until(mut socket: impl TimedWrite, bytes: &[u8], until: Instant) -> io::Result<()> {
    if bytes.len() > FRAME_LIMIT {
        return Err(invalid("Message too large."));
    }
    socket.write_all_until(&(bytes.len() as u32).to_be_bytes(), until)?;
    socket.write_all_until(bytes, until)
}

#[derive(Clone, Copy)]
pub enum Deadline {
    Greeting(Instant),
    Frame(Instant),
}

impl Deadline {
    fn until(self, size: usize) -> Instant {
        match self {
            Self::Frame(start) => frame_end(start, size),
            Self::Greeting(until) => until,
        }
    }
}

fn remaining(until: Instant) -> io::Result<Duration> {
    until
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or(io::ErrorKind::TimedOut.into())
}

impl From<Instant> for Deadline {
    fn from(until: Instant) -> Self {
        Self::Greeting(until)
    }
}

pub trait Input {
    /// Fails if nothing comes for `silence`. Then the connection has to end: Windows does not
    /// promise that a socket can still be used after that.
    fn read_until(
        &self,
        bytes: &mut [u8],
        deadline: Instant,
        silence: Duration,
    ) -> io::Result<usize>;
}

#[cfg(unix)]
impl Input for std::os::unix::net::UnixStream {
    fn read_until(
        &self,
        bytes: &mut [u8],
        deadline: Instant,
        silence: Duration,
    ) -> io::Result<usize> {
        self.set_read_timeout(Some(remaining(deadline)?.min(silence)))?;
        let mut socket = self;
        socket.read(bytes)
    }
}

impl Input for TcpStream {
    fn read_until(
        &self,
        bytes: &mut [u8],
        deadline: Instant,
        silence: Duration,
    ) -> io::Result<usize> {
        self.set_read_timeout(Some(remaining(deadline)?.min(silence)))?;
        let mut socket = self;
        socket.read(bytes)
    }
}

pub fn read_exact(socket: &impl Input, bytes: &mut [u8], deadline: Instant) -> io::Result<()> {
    read_after(socket, bytes, deadline, SILENCE)
}

/// Like [`read_exact`], but the first of the bytes may take `silence`.
fn read_after(
    socket: &impl Input,
    mut bytes: &mut [u8],
    deadline: Instant,
    mut silence: Duration,
) -> io::Result<()> {
    while !bytes.is_empty() {
        let n = socket.read_until(bytes, deadline, std::mem::replace(&mut silence, SILENCE))?;
        remaining(deadline)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        bytes = &mut bytes[n..];
    }
    Ok(())
}

pub fn read<T: DeserializeOwned>(
    socket: &impl Input,
    limit: usize,
    deadline: impl Into<Deadline>,
) -> io::Result<T> {
    let deadline = deadline.into();
    let mut length = [0; 4];
    // A server may need longer than `SILENCE` for a new project.
    read_after(socket, &mut length, deadline.until(0), Duration::MAX)?;
    let size = u32::from_be_bytes(length) as usize;
    if size == 0 || size > limit {
        return Err(invalid("Invalid message size."));
    }
    let mut bytes = vec![0; size];
    read_exact(socket, &mut bytes, deadline.until(size))?;
    decode(&bytes)
}

/// Reads the messages of a connection. What arrives together with a message stays
/// here, so that it is known without waiting whether there is another one.
pub struct Reader<'a> {
    socket: &'a TcpStream,
    bytes: Vec<u8>,
    // What lies before this has been read.
    start: usize,
}

impl<'a> Reader<'a> {
    pub fn new(socket: &'a TcpStream) -> Self {
        Self {
            socket,
            bytes: Vec::new(),
            start: 0,
        }
    }

    pub fn read<T: DeserializeOwned>(
        &mut self,
        limit: usize,
        mut alive: impl FnMut() -> io::Result<()>,
    ) -> io::Result<T> {
        let started = Instant::now();
        let mut last = started;
        loop {
            if let Some(message) = self.next(limit)? {
                return Ok(message);
            }
            self.fill(started)?;
            if last.elapsed() >= Duration::from_secs(1) {
                alive()?;
                last = Instant::now();
            }
        }
    }

    /// The next message, if all of it is here.
    pub fn next<T: DeserializeOwned>(&mut self, limit: usize) -> io::Result<Option<T>> {
        let bytes = &self.bytes[self.start..];
        let Some((length, rest)) = bytes.split_first_chunk::<4>() else {
            return Ok(None);
        };
        let size = u32::from_be_bytes(*length) as usize;
        if size == 0 || size > limit {
            return Err(invalid("Invalid message size."));
        }
        let Some(message) = rest.get(..size) else {
            return Ok(None);
        };
        let message = decode(message)?;
        self.start += 4 + size;
        Ok(Some(message))
    }

    fn fill(&mut self, start: Instant) -> io::Result<()> {
        const PART: usize = 64 * 1024;
        self.bytes.drain(..self.start);
        self.start = 0;
        let size = self
            .bytes
            .first_chunk()
            .map_or(0, |n| u32::from_be_bytes(*n) as usize);
        let until = frame_end(start, size);
        let end = self.bytes.len();
        self.bytes.resize(end + PART, 0);
        let count = self
            .socket
            .read_until(&mut self.bytes[end..], until, SILENCE)?;
        remaining(until)?;
        self.bytes.truncate(end + count);
        match count {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            _ => Ok(()),
        }
    }
}

// Calendar time gives timestamps a useful origin. Use elapsed time after
// that so a change to the computer's clock cannot move the playhead.
struct Start {
    calendar: i64,
    awake: Instant,
    #[cfg(unix)]
    with_sleep: i64,
}

fn start() -> &'static Start {
    static START: OnceLock<Start> = OnceLock::new();
    START.get_or_init(|| Start {
        calendar: calendar(),
        awake: Instant::now(),
        #[cfg(unix)]
        with_sleep: clock_us(COUNTS_SLEEP),
    })
}

/// Stands still while a Mac or a Linux computer sleeps. A client needs that: it measures round
/// trips, and [`ahead`] finds a ping from before the sleep.
pub fn now() -> i64 {
    let start = start();
    start.calendar + start.awake.elapsed().as_micros() as i64
}

/// What a server tells. This goes on while its computer sleeps, because the edits of the others
/// are dated by it.
pub fn server_time() -> i64 {
    let start = start();
    #[cfg(unix)]
    let elapsed = clock_us(COUNTS_SLEEP) - start.with_sleep;
    // Here `Instant` counts sleep.
    #[cfg(windows)]
    let elapsed = start.awake.elapsed().as_micros() as i64;
    #[cfg(test)]
    let elapsed = elapsed + SLEPT.get();
    start.calendar + elapsed
}

// Not CLOCK_MONOTONIC: on a Mac the system steers it with the calendar, on Linux it stops.
// No test notices another clock here, because none can put a computer to sleep.
#[cfg(target_os = "macos")]
const COUNTS_SLEEP: libc::clockid_t = libc::CLOCK_MONOTONIC_RAW;
#[cfg(all(unix, not(target_os = "macos")))]
const COUNTS_SLEEP: libc::clockid_t = libc::CLOCK_BOOTTIME;

#[cfg(test)]
thread_local! {
    /// How long the computer has slept, in microseconds.
    pub static SLEPT: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

/// The clock of this computer, in microseconds since 1970.
pub fn calendar() -> i64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.unwrap_or_default().as_micros() as i64
}

/// How far that clock is ahead of [`now`]. This changes when somebody sets the clock, and when
/// the computer sleeps.
pub fn ahead() -> i64 {
    calendar() - now()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn even_full_rooms_fit_in_one_listing_frame() {
        let person = Person {
            id: [255; 16],
            name: "x".repeat(crate::MAX_NAME),
            colour: u32::MAX,
            status: vec![],
        };
        let song = ListedSession {
            project: [255; 16],
            secret: [255; 32],
            name: person.name.clone(),
            changed: u64::MAX,
            people: vec![person; MAX_CLIENTS],
        };
        let reply = Reply::Sessions(vec![song; MAX_SESSIONS]);
        assert!(encode(&reply).unwrap().len() <= FRAME_LIMIT);
    }

    #[test]
    fn frame_budget_allows_a_slow_maximum_change() {
        let start = Instant::now();
        assert!(frame_end(start, MAX_CHANGE) > start + Duration::from_secs(135));
        assert!(frame_end(start, 128) < start + Duration::from_secs(15));
    }

    #[test]
    fn positive_reads_cannot_extend_a_frame_forever() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        let old = Instant::now() - Duration::from_secs(20);
        write(&socket, &Reply::Welcome).unwrap();
        let result = read::<Reply>(&peer, FRAME_LIMIT, Deadline::Frame(old));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        let mut buffered = Reader::new(&peer);
        buffered.bytes.extend(8u32.to_be_bytes());
        buffered.bytes.push(1);
        socket.write_all(&[2]).unwrap();
        assert_eq!(
            buffered.fill(old).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn single_byte_writes_share_the_header_deadline_with_the_body() {
        #[derive(Default)]
        struct Trickle(Vec<Instant>);
        impl TimedWrite for &mut Trickle {
            fn write_until(&mut self, _: &[u8], until: Instant) -> io::Result<usize> {
                self.0.push(until);
                Ok(1)
            }
        }
        let mut output = Trickle::default();
        let start = Instant::now();
        let message = Reply::Refused("Try again.".into());
        write_from(&mut output, &message, start).unwrap();
        let size = encode(&message).unwrap().len();
        assert_eq!(output.0, vec![frame_end(start, size); size + 4]);
    }

    /// A server needs that long for a new project if its disk is busy.
    #[test]
    fn an_answer_may_take_longer_than_the_silence_within_it() {
        /// With the time that each read could wait.
        struct Watched(TcpStream, std::cell::RefCell<Vec<Duration>>);
        impl Input for Watched {
            fn read_until(
                &self,
                bytes: &mut [u8],
                deadline: Instant,
                silence: Duration,
            ) -> io::Result<usize> {
                let result = self.0.read_until(&mut bytes[..1], deadline, silence);
                self.1.borrow_mut().extend(self.0.read_timeout()?);
                result
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        write(&mut peer, &Reply::Welcome).unwrap();
        let socket = Watched(socket, Default::default());
        let answer = read::<Reply>(&socket, 1024, Instant::now() + 3 * SILENCE);
        assert!(matches!(answer, Ok(Reply::Welcome)), "{:?}", answer.err());
        let waits = socket.1.take();
        let is_long =
            |wait: &Duration| (SILENCE + Duration::from_secs(1)..=3 * SILENCE).contains(wait);
        assert!(is_long(&waits[0]), "{waits:?}");
        assert!(
            waits.len() > 4 && waits[1..].iter().all(|wait| *wait <= SILENCE),
            "{waits:?}"
        );
    }

    #[test]
    fn a_positive_write_cannot_renew_an_expired_frame() {
        let old = Instant::now() - Duration::from_secs(20);
        let result = write_from(&mut Vec::new(), &Reply::Welcome, old);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn a_slow_reader_gets_each_byte_once() {
        use std::thread;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let pause = Duration::from_millis(20);
        socket.set_write_timeout(Some(pause)).unwrap();
        peer.set_read_timeout(Some(SILENCE)).unwrap();
        // No power of two divides its period, so a part that is lost or doubled shows.
        let bytes: Vec<u8> = (0..6_000_000).map(|i| (i % 251) as u8).collect();
        let got = thread::scope(|scope| {
            let reader = scope.spawn(move || {
                let (mut got, mut buffer) = (Vec::<u8>::new(), vec![0; 1 << 20]);
                loop {
                    thread::sleep(3 * pause);
                    match peer.read(&mut buffer).unwrap() {
                        0 => return got,
                        n => got.extend(&buffer[..n]),
                    }
                }
            });
            let closed = AtomicBool::new(false);
            Output(&socket, &closed)
                .write_all_until(&bytes, Instant::now() + SILENCE)
                .unwrap();
            socket.shutdown(Shutdown::Write).unwrap();
            reader.join().unwrap()
        });
        let wrong = got.iter().zip(&bytes).position(|(a, b)| a != b);
        assert_eq!((got.len(), wrong), (bytes.len(), None));
    }

    #[test]
    fn a_stuck_partner_holds_nobody_after_hanging_up() {
        use std::{sync::mpsc, thread};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let _peer = listener.accept().unwrap();
        socket.set_write_timeout(Some(WRITE_WAIT)).unwrap();
        let closed = AtomicBool::new(false);
        thread::scope(|scope| {
            let (tx, written) = mpsc::channel();
            let (socket, closed) = (&socket, &closed);
            let until = Instant::now() + SILENCE;
            // As the server and a call do it.
            let reader = scope.spawn(move || {
                let result = socket.read_until(&mut [0], until, SILENCE);
                assert!(!matches!(result, Ok(1..)));
                closed.store(true, Ordering::Release);
                Instant::now()
            });
            let writer = scope.spawn(move || {
                let mut output = Output(socket, closed);
                while output.write_until(&[0; 64 * 1024], until).is_ok() {
                    tx.send(()).unwrap();
                }
                Instant::now()
            });
            // It has written nothing for a while, so it waits, and it has not ended.
            let stuck = loop {
                if let Err(error) = written.recv_timeout(3 * WRITE_WAIT) {
                    break error;
                }
            };
            assert_eq!(stuck, mpsc::RecvTimeoutError::Timeout);
            let start = Instant::now();
            hang_up(socket);
            let waited = [reader, writer].map(|it| it.join().unwrap() - start);
            assert!(waited[0] < WRITE_WAIT, "the reader: {waited:?}");
            assert!(waited[1] < 2 * WRITE_WAIT, "the writer: {waited:?}");
        });
    }

    #[test]
    fn both_clocks_go_on_alike_while_the_computer_is_awake() {
        let ahead = || loop {
            let before = now();
            let time = server_time();
            // Unless something else ran in between.
            if now() - before < 500 {
                break time - before;
            }
        };
        let first = ahead();
        std::thread::sleep(Duration::from_millis(50));
        let change = ahead() - first;
        assert!(change.abs() < 2_000, "{change} us in 50 ms");
    }
}
