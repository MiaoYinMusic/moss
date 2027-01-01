//! Loopback stand-in for a TLS terminator. One disposable key per test process.

use std::collections::VecDeque;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use rustls::{ServerConfig, ServerConnection, StreamOwned};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};

use crate::wire::{self, Reply};
use crate::{Address, TlsOptions};

thread_local! {
    pub(crate) static CLOCK: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
    pub(crate) static OFFSET: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
    /// In nanoseconds. Many short steps in microseconds would add up to a clock that is late.
    pub(crate) static NOW: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

/// From now on, the clock of this computer only goes on with this for the clients on this thread.
/// They still have to find out how far the clock of the server is away from it.
pub fn pass(time: Duration) {
    let now = NOW.get().unwrap_or_else(|| 1_000 * wire::now());
    NOW.set(Some(now + time.as_nanos() as i64));
}

/// How wrong the last client was that has worked out the time of the server on this thread, or
/// `None` if it had no answer yet. Only for a server in this program, which has the same clock.
pub fn clock_error() -> Option<Duration> {
    OFFSET
        .get()
        .map(|it| Duration::from_micros(it.unsigned_abs()))
}

/// On this thread the clients and the offline engines can advance together.
pub struct Clock(i64);

impl Clock {
    pub fn start() -> Self {
        let now = crate::wire::now();
        CLOCK.set(Some(now));
        Self(now)
    }

    pub fn advance(&mut self, step: Duration) {
        self.0 += step.as_micros() as i64;
        CLOCK.set(Some(self.0));
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        CLOCK.set(None);
    }
}

const NAME: &str = "relay.moss.test";
struct Credentials {
    cert: Vec<u8>,
    key: Vec<u8>,
}

static CREDENTIALS: OnceLock<Option<Credentials>> = OnceLock::new();

/// Call before starting a relay test, so other tests can run without OpenSSL.
pub fn available() -> bool {
    if CREDENTIALS.get_or_init(generate).is_some() {
        return true;
    }
    let _ = writeln!(
        io::stderr(),
        "Skipping TLS relay test because openssl is missing from PATH."
    );
    false
}

fn credentials() -> &'static Credentials {
    CREDENTIALS
        .get_or_init(generate)
        .as_ref()
        .expect("Install openssl to run the TLS relay tests.")
}

fn generate() -> Option<Credentials> {
    let folder = std::env::temp_dir().join(format!("moss-relay-tls-{}", std::process::id()));
    // An earlier process with the same number may have left one behind.
    let _ = fs::remove_dir_all(&folder);
    #[cfg_attr(windows, expect(unused_mut))]
    let mut new = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut new, 0o700);
    new.create(&folder).unwrap();
    // A config file also works with the LibreSSL shipped with macOS.
    fs::write(
        folder.join("openssl.cnf"),
        "[req]
prompt = no
distinguished_name = name
x509_extensions = extensions
[name]
CN = relay.moss.test
[extensions]
subjectAltName = DNS:relay.moss.test
basicConstraints = critical,CA:FALSE
extendedKeyUsage = serverAuth
",
    )
    .unwrap();
    let result = Command::new("openssl")
        .current_dir(&folder)
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "1",
            "-config",
            "openssl.cnf",
            "-keyout",
            "key.pem",
        ])
        .output();
    let key = fs::read(folder.join("key.pem"));
    fs::remove_dir_all(folder).unwrap();
    let output = match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        other => other.unwrap(),
    };
    assert!(
        output.status.success(),
        "openssl failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Some(Credentials {
        cert: output.stdout,
        key: key.unwrap(),
    })
}

pub(crate) fn certificate() -> &'static [u8] {
    &credentials().cert
}

pub struct Relay {
    addr: SocketAddr,
    wish: Arc<Wish>,
    worker: Option<thread::JoinHandle<()>>,
}

/// What the test wants of its relay.
struct Wish {
    /// How many more bytes may go to the server.
    room: AtomicU64,
    held: Mutex<Option<Hold>>,
    /// The clock of the server is so late, in microseconds.
    late: AtomicI64,
    is_cut: AtomicBool,
    stop: AtomicBool,
}

/// What the server says first of this kind waits in the relay, and with it all that is behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Held {
    /// The last command of the room.
    Room,
    /// Who is there.
    People,
    /// The time of the server.
    Pong,
    /// The numbered changes of the song.
    History,
}

struct Hold {
    kind: Held,
    reached: bool,
}

impl Relay {
    pub fn start(backend: SocketAddr, slow: bool) -> Self {
        Self::with_handshake_delay(backend, slow, Duration::ZERO)
    }

    pub fn with_handshake_delay(backend: SocketAddr, slow: bool, delay: Duration) -> Self {
        let latency = if slow {
            Duration::from_millis(150)
        } else {
            Duration::ZERO
        };
        Self::launch(backend, latency, delay, 4000, 0)
    }

    /// The clock of the server is so late, or that of this computer so fast.
    pub fn with_late_clock(backend: SocketAddr, late: Duration) -> Self {
        let late = late.as_micros() as i64;
        Self::launch(backend, Duration::ZERO, Duration::ZERO, 4000, late)
    }

    /// The other way round.
    pub fn with_fast_clock(backend: SocketAddr, fast: Duration) -> Self {
        let late = -(fast.as_micros() as i64);
        Self::launch(backend, Duration::ZERO, Duration::ZERO, 4000, late)
    }

    /// One-way propagation time, with a 2 Mbit/s link in each direction.
    pub fn delayed(backend: SocketAddr, latency: Duration) -> Self {
        Self::launch(backend, latency, Duration::ZERO, 4000, 0)
    }

    /// 64 Mbit/s, with one round trip of data larger than a short chunk.
    pub fn broadband(backend: SocketAddr) -> Self {
        let latency = Duration::from_millis(12);
        Self::launch(backend, latency, Duration::ZERO, 125, 0)
    }

    fn launch(
        backend: SocketAddr,
        latency: Duration,
        delay: Duration,
        ns_per_byte: u64,
        late: i64,
    ) -> Self {
        assert_eq!(backend.ip(), std::net::Ipv4Addr::LOCALHOST);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let wish = Arc::new(Wish {
            room: AtomicU64::new(u64::MAX),
            held: Mutex::new(None),
            late: AtomicI64::new(late),
            is_cut: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let ours = wish.clone();
        let config = server_config();
        let worker = thread::spawn(move || {
            thread::scope(|scope| {
                while !ours.stop.load(Ordering::Acquire) {
                    let Ok((socket, _)) = listener.accept() else {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    };
                    if ours.is_cut.load(Ordering::Acquire) {
                        continue;
                    }
                    let tls = ServerConnection::new(config.clone()).unwrap();
                    let ours = &ours;
                    scope.spawn(move || {
                        thread::sleep(delay);
                        let late = ours.late.load(Ordering::Acquire);
                        let _ = forward(socket, tls, backend, latency, ns_per_byte, late, ours);
                    });
                }
            })
        });
        Self {
            addr,
            wish,
            worker: Some(worker),
        }
    }

    /// Only so many more bytes go to the server, until this says something else. So a test can
    /// look at what is on its way, however slow the computer is.
    pub fn let_up(&self, bytes: u64) {
        self.wish.room.store(bytes, Ordering::Release);
    }

    /// Holds this back from whoever connects after the first call, until this says something else.
    pub fn hold(&self, held: Option<Held>) {
        *self.wish.held.lock().unwrap() = held.map(|kind| Hold {
            kind,
            reached: false,
        });
    }

    pub fn has_reached_hold(&self) -> bool {
        self.wish
            .held
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|hold| hold.reached)
    }

    /// For whoever connects from now on, the clock of the server is so fast. It is the same if
    /// their computers have slept meanwhile, and their clocks with them.
    pub fn set_clock(&self, fast: Duration) {
        let late = -(fast.as_micros() as i64);
        self.wish.late.store(late, Ordering::Release);
    }

    /// Everybody loses the line, and nobody comes back before this says `false`.
    pub fn cut(&self, on: bool) {
        self.wish.is_cut.store(on, Ordering::Release);
    }

    pub fn address(&self) -> Address {
        format!("{NAME}:{}", self.addr.port()).parse().unwrap()
    }

    pub fn options(&self) -> TlsOptions {
        TlsOptions {
            extra_root_pem: Some(certificate().to_vec()),
            resolve: Some((NAME.into(), self.addr)),
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.wish.stop.store(true, Ordering::Release);
        self.worker.take().unwrap().join().unwrap();
    }
}

/// A connection of the relay. A read waits for 1 ms.
struct End(TcpStream);

impl Read for End {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if cfg!(unix) {
            return self.0.read(buffer);
        }
        // On Windows a time limit is over after 15 ms at the earliest.
        self.0.set_nonblocking(true)?;
        let result = self.0.read(buffer);
        self.0.set_nonblocking(false)?;
        if matches!(&result, Err(e) if e.kind() == io::ErrorKind::WouldBlock) {
            thread::sleep(Duration::from_millis(1));
        }
        result
    }
}

impl Write for End {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn forward(
    mut socket: TcpStream,
    mut tls: ServerConnection,
    backend: SocketAddr,
    latency: Duration,
    ns_per_byte: u64,
    late: i64,
    wish: &Wish,
) -> io::Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))?;
    while tls.is_handshaking() {
        tls.complete_io(&mut socket)?;
    }
    assert_eq!(tls.server_name(), Some(NAME));
    let plain = TcpStream::connect(backend)?;
    plain.set_nodelay(true)?;
    for end in [&socket, &plain] {
        end.set_read_timeout(Some(Duration::from_millis(1)))?;
        end.set_write_timeout(Some(Duration::from_secs(3)))?;
    }
    let mut secure = StreamOwned::new(tls, End(socket));
    let mut plain = End(plain);
    let mut up = Link::default();
    let mut down = Link::default();
    let mut replies = Replies {
        source: End(plain.0.try_clone()?),
        late,
        holds: wish.held.lock().unwrap().is_some(),
        wish,
        bytes: Vec::new(),
        ready: Vec::new(),
    };
    while !wish.stop.load(Ordering::Acquire) && !wish.is_cut.load(Ordering::Acquire) {
        let mut from = Gate(&mut secure, &wish.room);
        up.step(&mut from, &mut plain, latency, ns_per_byte)?;
        match (replies.late, replies.holds) {
            (0, false) => down.step(&mut plain, &mut secure, latency, ns_per_byte)?,
            _ => down.step(&mut replies, &mut secure, latency, ns_per_byte)?,
        }
    }
    plain.0.shutdown(Shutdown::Both)
}

/// Nothing comes through any more when there is no room.
struct Gate<'a, R>(&'a mut R, &'a AtomicU64);

impl<R: Read> Read for Gate<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let room = self.1.load(Ordering::Acquire).min(buffer.len() as u64) as usize;
        if room == 0 {
            thread::sleep(Duration::from_millis(1));
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let count = self.0.read(&mut buffer[..room])?;
        let less = |room: u64| room.saturating_sub(count as u64);
        self.1.update(Ordering::AcqRel, Ordering::Acquire, less);
        Ok(count)
    }
}

/// What the server says, as if its clock were late, and as late as the test wants it.
struct Replies<'a> {
    source: End,
    late: i64,
    /// The connection began when something was to be held, and only whole messages can be.
    holds: bool,
    wish: &'a Wish,
    /// The beginning of a message, or what is held.
    bytes: Vec<u8>,
    ready: Vec<u8>,
}

impl Replies<'_> {
    fn hit_hold(&self, reply: &Reply) -> bool {
        let kind = match reply {
            Reply::Room(_) => Held::Room,
            Reply::People(_) => Held::People,
            Reply::Pong { t0, .. } if t0.saturating_abs() != wire::RESTORE_ROOM_PING => {
                Held::Pong
            }
            Reply::Change(..) => Held::History,
            _ => return false,
        };
        let mut held = self.wish.held.lock().unwrap();
        let Some(hold) = held.as_mut().filter(|hold| hold.kind == kind) else {
            return false;
        };
        hold.reached |= self.ready.is_empty();
        true
    }
}

impl Read for Replies<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.ready.is_empty() {
            while let Some(&size) = self.bytes.first_chunk()
                && let end = 4 + u32::from_be_bytes(size) as usize
                && let Some(message) = self.bytes.get(4..end)
            {
                match wire::decode(message) {
                    Ok(reply) if self.hit_hold(&reply) => {
                        if !self.ready.is_empty() {
                            break;
                        }
                        thread::sleep(Duration::from_millis(1));
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                    Ok(Reply::Pong { t0, time }) => {
                        let time = time - self.late;
                        wire::write(&mut self.ready, &Reply::Pong { t0, time })?;
                    }
                    _ => self.ready.extend_from_slice(&self.bytes[..end]),
                }
                self.bytes.drain(..end);
            }
            if self.ready.is_empty() {
                let count = self.source.read(buffer)?;
                if count == 0 {
                    return Ok(0);
                }
                self.bytes.extend_from_slice(&buffer[..count]);
            }
        }
        let count = self.ready.len().min(buffer.len());
        buffer[..count].copy_from_slice(&self.ready[..count]);
        self.ready.drain(..count);
        Ok(count)
    }
}

#[derive(Default)]
struct Link {
    pending: VecDeque<(Instant, Vec<u8>)>,
}

#[test]
fn a_pong_in_the_same_read_as_history_arrives_before_the_bulk_data() {
    let mut link = Link::default();
    let mut burst = Vec::new();
    crate::wire::write(&mut burst, &crate::wire::Reply::Pong { t0: 1, time: 2 }).unwrap();
    let pong = burst.len();
    burst.resize(16384, 1);
    let mut source = &burst[..];
    link.step(&mut source, &mut io::sink(), Duration::from_secs(1), 4000)
        .unwrap();
    let first = link.pending.front().unwrap().1.len();
    assert!(
        first >= pong && first * 4000 <= 10_000_000,
        "{first} bytes delivered together"
    );
}

impl Link {
    fn step(
        &mut self,
        source: &mut impl Read,
        dest: &mut impl Write,
        latency: Duration,
        ns_per_byte: u64,
    ) -> io::Result<()> {
        let mut bytes = [0; 16384];
        // One TCP read can include both Pong and the start of replay. On a
        // 2 Mbit/s link, delivering 16 KiB together delays Pong by 65 ms.
        // Limit transmission time per packet while keeping the same byte window.
        let packet = if latency.is_zero() {
            bytes.len()
        } else {
            (8_000_000 / ns_per_byte).clamp(1, bytes.len() as u64) as usize
        };
        if self.pending.len() < 32 * bytes.len() / packet {
            match source.read(&mut bytes[..packet]) {
                Ok(0) => {
                    // A refusal may still be travelling when the server closes.
                    while let Some((at, bytes)) = self.pending.pop_front() {
                        thread::sleep(at.saturating_duration_since(Instant::now()));
                        dest.write_all(&bytes)?;
                    }
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                Ok(n) if !latency.is_zero() => {
                    // Propagation overlaps transmission in each direction.
                    let arrival = Instant::now() + latency;
                    let start = self
                        .pending
                        .back()
                        .map_or(arrival, |(last, _)| arrival.max(*last));
                    self.pending.push_back((
                        start + Duration::from_nanos(n as u64 * ns_per_byte),
                        bytes[..n].to_vec(),
                    ));
                }
                Ok(n) => dest.write_all(&bytes[..n])?,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) => {}
                Err(e) => return Err(e),
            }
        }
        while self
            .pending
            .front()
            .is_some_and(|(at, _)| *at <= Instant::now())
        {
            dest.write_all(&self.pending.pop_front().unwrap().1)?;
        }
        Ok(())
    }
}

pub(crate) fn server_config() -> Arc<ServerConfig> {
    with_cert(CertificateDer::from_pem_slice(certificate()).unwrap())
}

#[cfg(test)]
pub(crate) fn invalid_certificate() -> Arc<ServerConfig> {
    let mut cert = CertificateDer::from_pem_slice(certificate())
        .unwrap()
        .to_vec();
    // Keep the key and name but damage the signature.
    *cert.last_mut().unwrap() ^= 1;
    with_cert(cert.into())
}

fn with_cert(cert: CertificateDer<'static>) -> Arc<ServerConfig> {
    let config = ServerConfig::builder_with_provider(crate::connection::provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert],
            PrivateKeyDer::from_pem_slice(&credentials().key).unwrap(),
        )
        .unwrap();
    Arc::new(config)
}
