//! Connect to a sharing server over local TCP, TLS, or a direct or relayed link, then read and
//! write on that connection.
//!
//! Only the writer drains outgoing records. A read can generate a TLS reply
//! (for example a key update), which goes with the next write or heartbeat.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use moss_sharing_network::{Auth, Link, NetworkClient, NetworkClientOptions, Route, Welcome};
use rustls::{ClientConnection, RootCertStore};
use rustls_pki_types::{CertificateDer, DnsName, ServerName, pem::PemObject};

use crate::wire::{self, Input, TimedWrite, invalid};

pub const UNENCRYPTED: &str = "This invite is for a Moss on another computer without encryption. Ask the owner to share through a server (Settings → Sharing).";
const ADDRESS: &str = "Enter the server’s DNS name and port, such as relay.moss.test:8443.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    Local(SocketAddr),
    Tls { host: String, port: u16 },
}

impl From<SocketAddr> for Address {
    fn from(value: SocketAddr) -> Self {
        Self::Local(value)
    }
}

/// Settings always describe a TLS server. Plain addresses come only from
/// local hosts and the moss:// scheme.
impl FromStr for Address {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (name, port) = text.rsplit_once(':').ok_or(ADDRESS)?;
        if !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ADDRESS);
        }
        let address = Self::Tls {
            host: name.into(),
            port: port.parse().map_err(|_| ADDRESS)?,
        };
        address.validate()?;
        Ok(address)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local(addr) => addr.fmt(f),
            Self::Tls { host, port } => write!(f, "{host}:{port}"),
        }
    }
}

impl Address {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Local(addr) if !addr.ip().is_loopback() => Err(UNENCRYPTED),
            Self::Local(addr) if addr.port() == 0 => Err(ADDRESS),
            Self::Tls { host, port }
                if *port == 0
                    || host.contains('_')
                    || DnsName::try_from(host.as_str()).is_err() =>
            {
                Err(ADDRESS)
            }
            _ => Ok(()),
        }
    }

    pub fn unreachable(&self) -> String {
        format!(
            "Could not reach the sharing server {self}. Check the internet connection, or ask the owner whether the server is running."
        )
    }
}

#[derive(Default, Clone)]
pub struct TlsOptions {
    /// Additional trust anchor. The public roots and name checks still apply.
    pub extra_root_pem: Option<Vec<u8>>,
    /// Substitute only the TCP destination for this name. SNI and certificate
    /// validation continue to use the original DNS name.
    pub resolve: Option<(String, SocketAddr)>,
}

pub(crate) enum Opening {
    Connected(Arc<Connection>),
    Checked,
    Refused(String),
}

enum Socket {
    Tcp(TcpStream),
    Link(Link),
}

pub(crate) struct Connection {
    socket: Socket,
    closed: AtomicBool,
    tls: Option<Mutex<ClientConnection>>,
    // Arrived from the socket, but not yet taken by TLS. Only the reader uses it.
    received: Mutex<VecDeque<u8>>,
    // They end with this one.
    others: Mutex<Vec<Weak<Connection>>>,
}

fn remaining(until: Instant) -> io::Result<Duration> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(left)
}

#[derive(Default)]
struct Lookup {
    result: Mutex<Option<io::Result<Vec<SocketAddr>>>>,
    ready: Condvar,
}

#[derive(Default)]
struct Pool {
    running: Mutex<HashMap<String, Arc<Lookup>>>,
    available: Condvar,
}

pub(crate) struct Resolver {
    pool: Arc<Pool>,
    private: OnceLock<NetworkClient>,
    #[cfg(test)]
    lookup: Option<Arc<dyn Fn() -> Vec<SocketAddr> + Send + Sync>>,
}

impl Default for Resolver {
    fn default() -> Self {
        static SHARED: LazyLock<Arc<Pool>> = LazyLock::new(Arc::default);
        Self {
            pool: SHARED.clone(),
            private: OnceLock::new(),
            #[cfg(test)]
            lookup: None,
        }
    }
}

impl Resolver {
    #[cfg(test)]
    pub fn with_lookup(lookup: impl Fn() -> Vec<SocketAddr> + Send + Sync + 'static) -> Self {
        // Isolate simulated DNS changes from concurrent tests.
        Self {
            pool: Arc::default(),
            private: OnceLock::new(),
            lookup: Some(Arc::new(lookup)),
        }
    }

    fn resolve(&self, host: &str, port: u16, until: Instant) -> io::Result<Vec<SocketAddr>> {
        let name = host.to_ascii_lowercase();
        let mut running = self.pool.running.lock().expect("DNS pool");
        let lookup = loop {
            let left = remaining(until)?;
            if let Some(lookup) = running.get(&name) {
                break lookup.clone();
            }
            if running.len() < 4 {
                let lookup = Arc::<Lookup>::default();
                self.start_lookup(name.clone(), lookup.clone())?;
                running.insert(name, lookup.clone());
                break lookup;
            }
            (running, _) = self
                .pool
                .available
                .wait_timeout(running, left)
                .expect("DNS slot");
        };
        drop(running);
        let mut result = lookup.result.lock().expect("DNS result");
        while result.is_none() {
            (result, _) = lookup
                .ready
                .wait_timeout(result, remaining(until)?)
                .expect("DNS result");
        }
        remaining(until)?;
        let mut addresses = result
            .as_ref()
            .expect("completed lookup")
            .as_ref()
            .map_err(|error| io::Error::from(error.kind()))?
            .clone();
        for address in &mut addresses {
            // Test lookups can substitute a loopback port as well as an IP.
            if address.port() == 0 {
                address.set_port(port);
            }
        }
        Ok(addresses)
    }

    // System DNS cannot be cancelled. A timeout leaves its slot occupied
    // until the call returns. Only overlapping callers share its result.
    fn start_lookup(&self, name: String, lookup: Arc<Lookup>) -> io::Result<()> {
        let pool = self.pool.clone();
        #[cfg(test)]
        let mock = self.lookup.clone();
        thread::Builder::new()
            .name("Moss DNS".into())
            .spawn(move || {
                let resolve = || {
                    #[cfg(test)]
                    if let Some(mock) = mock {
                        return Ok(mock());
                    }
                    (name.as_str(), 0).to_socket_addrs().map(Iterator::collect)
                };
                let result = resolve();
                pool.running.lock().expect("DNS pool").remove(&name);
                pool.available.notify_all();
                *lookup.result.lock().expect("DNS result") = Some(result);
                lookup.ready.notify_all();
            })?;
        Ok(())
    }

    fn dialer(&self, options: &TlsOptions) -> &NetworkClient {
        if cfg!(any(test, feature = "test-relay"))
            || options.extra_root_pem.is_some()
            || options.resolve.is_some()
        {
            self.private.get_or_init(|| {
                NetworkClient::new(NetworkClientOptions {
                    lookup: moss_sharing_network::Lookup::None,
                    extra_root_pem: options.extra_root_pem.clone(),
                    resolve: options.resolve.clone(),
                })
            })
        } else {
            // Process lifetime. Closing the last window never waits for Tokio.
            static SHARED: LazyLock<NetworkClient> =
                LazyLock::new(|| NetworkClient::new(NetworkClientOptions::default()));
            &SHARED
        }
    }
}

// Servers without a network process, and until when Moss does not ask them again.
static OLD: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Default::default);

/// A connection to this server ended. It may be back with a newer version.
pub fn ask_again(address: &Address) {
    let name = address.to_string().to_ascii_lowercase();
    OLD.lock().expect("door cache").remove(&name);
}

fn dial_deadline(now: Instant, until: Instant) -> Instant {
    now + (until.saturating_duration_since(now) / 2).min(Duration::from_secs(6))
}

impl Connection {
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        match &self.socket {
            Socket::Tcp(socket) => wire::hang_up(socket),
            #[cfg(windows)]
            Socket::Link(link) => wire::hang_up(&link.stream),
            #[cfg(unix)]
            Socket::Link(link) => {
                let _ = link.stream.shutdown(std::net::Shutdown::Both);
            }
        }
        for other in self.others.lock().expect("connections").drain(..) {
            if let Some(other) = other.upgrade() {
                other.close();
            }
        }
    }

    /// Another connection to the same server, on the same path. It does not ask for a
    /// direct connection again: that takes a place in the project for a moment, which a
    /// full project does not have. It closes with this one.
    pub fn second(
        &self,
        address: &Address,
        options: &TlsOptions,
        until: Instant,
    ) -> io::Result<Arc<Self>> {
        let second = match (&self.socket, address) {
            (Socket::Link(link), _) => Self::link(link.open(until)?)?,
            (Socket::Tcp(socket), address) => {
                let server = socket.peer_addr()?;
                let socket = TcpStream::connect_timeout(&server, remaining(until)?)?;
                match address {
                    Address::Local(_) => Self::plain(socket)?,
                    Address::Tls { host, .. } => Self::tls(socket, host, options, until)?,
                }
            }
        };
        let mut others = self.others.lock().expect("connections");
        others.retain(|other| other.strong_count() > 0);
        others.push(Arc::downgrade(&second));
        drop(others);
        // Closed while we were connecting.
        if self.closed.load(Ordering::Acquire) {
            second.close();
            return Err(io::ErrorKind::NotConnected.into());
        }
        Ok(second)
    }

    fn plain(socket: TcpStream) -> io::Result<Arc<Self>> {
        socket.set_nodelay(true)?;
        socket.set_write_timeout(Some(wire::WRITE_WAIT))?;
        Ok(Self::new(Socket::Tcp(socket), None))
    }

    fn link(link: Link) -> io::Result<Arc<Self>> {
        link.stream.set_write_timeout(Some(wire::WRITE_WAIT))?;
        Ok(Self::new(Socket::Link(link), None))
    }

    pub fn route(&self) -> Route {
        match &self.socket {
            Socket::Link(link) => link.route(),
            Socket::Tcp(_) => Route::Entrance,
        }
    }

    fn new(socket: Socket, tls: Option<ClientConnection>) -> Arc<Self> {
        Arc::new(Self {
            socket,
            tls: tls.map(Mutex::new),
            received: Default::default(),
            closed: Default::default(),
            others: Default::default(),
        })
    }

    pub fn connect(
        address: &Address,
        options: &TlsOptions,
        resolver: &Resolver,
        auth: Option<&Auth>,
        until: Instant,
    ) -> io::Result<Opening> {
        address.validate().map_err(invalid)?;
        let (host, port) = match address {
            Address::Local(addr) => {
                let socket = TcpStream::connect_timeout(
                    addr,
                    remaining(until)?.min(Duration::from_secs(2)),
                )?;
                return Self::plain(socket).map(Opening::Connected);
            }
            Address::Tls { host, port } => (host, *port),
        };
        let failed = || io::Error::other(address.unreachable());
        let addresses = match &options.resolve {
            Some((name, addr)) if host.eq_ignore_ascii_case(name) => vec![*addr],
            _ => resolver.resolve(host, port, until).map_err(|_| failed())?,
        };
        let entrance = |until| {
            let socket = addresses
                .iter()
                .find_map(|addr| TcpStream::connect_timeout(addr, remaining(until).ok()?).ok())
                .ok_or_else(failed)?;
            Self::tls(socket, host, options, until).map_err(|error| {
                if error.kind() == io::ErrorKind::InvalidData {
                    error
                } else {
                    failed()
                }
            })
        };
        // Cache only the absence of a network process. A failed dial says nothing
        // about whether a fresh offer will work on the next connection.
        let name = address.to_string().to_ascii_lowercase();
        let old = {
            let now = Instant::now();
            let mut old = OLD.lock().expect("door cache");
            old.retain(|_, expiry| *expiry > now);
            old.contains_key(&name)
        };
        if !old {
            // Include the first TCP and TLS handshakes in discovery. Leave
            // enough time for the old greeting even if both attempts stall.
            let now = Instant::now();
            let ask_until = now + until.saturating_duration_since(now) / 3;
            let answer = match entrance(ask_until) {
                Ok(socket) => socket.ask(auth, &name, ask_until),
                Err(e) if e.kind() == io::ErrorKind::InvalidData => return Err(e),
                Err(e) => Err(e),
            };
            match answer {
                Ok(Welcome::Hello) if auth.is_none() => return Ok(Opening::Checked),
                Ok(Welcome::Refused(reason)) => return Ok(Opening::Refused(reason)),
                Ok(Welcome::Offer(offer)) if auth.is_some() => {
                    let deadline = dial_deadline(Instant::now(), until);
                    if let Ok(link) = resolver
                        .dialer(options)
                        .connect(host, port, &offer, deadline)
                    {
                        return Self::link(link).map(Opening::Connected);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                    OLD.lock()
                        .expect("door cache")
                        .insert(name, Instant::now() + Duration::from_secs(600));
                }
                // A network that is just coming back says nothing about the server.
                _ => {}
            }
        }
        entrance(until).map(Opening::Connected)
    }

    pub(super) fn tls(
        socket: TcpStream,
        host: &str,
        options: &TlsOptions,
        until: Instant,
    ) -> io::Result<Arc<Self>> {
        socket.set_nodelay(true)?;
        let tls = handshake(&socket, host, options, until)?;
        socket.set_write_timeout(Some(wire::WRITE_WAIT))?;
        Ok(Self::new(Socket::Tcp(socket), Some(tls)))
    }

    fn ask(&self, auth: Option<&Auth>, host: &str, until: Instant) -> io::Result<Welcome> {
        let mut socket = self;
        socket.write_all_until(&moss_sharing_network::request(auth, host), until)?;
        let mut bytes = [0; 8192];
        let mut used = 0;
        while used < bytes.len() {
            let n = self.read_until(&mut bytes[used..], until, wire::SILENCE)?;
            if n == 0 {
                break;
            }
            used += n;
            if !bytes[..used].starts_with(&b"HTTP/"[..used.min(5)]) {
                // 0.2.2 answers with its own refusal.
                return Err(io::ErrorKind::Unsupported.into());
            }
            // A TLS terminator may close without sending close_notify.
            remaining(until)?;
            if let Ok(answer) = moss_sharing_network::response(&bytes[..used]) {
                return Ok(answer);
            }
        }
        Err(invalid("Expected a sharing response."))
    }
}

// The workspace selects ring, the only provider built into this app.
#[allow(deprecated)]
pub(crate) fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

#[derive(Debug)]
struct CertificateError(String);

impl fmt::Display for CertificateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CertificateError {}

pub(crate) fn certificate_error(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<CertificateError>())
}

fn handshake(
    mut socket: &TcpStream,
    host: &str,
    options: &TlsOptions,
    until: Instant,
) -> io::Result<ClientConnection> {
    let mut roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(pem) = &options.extra_root_pem {
        let bad_root = || invalid("Supply a trusted root certificate in PEM format.");
        let cert = CertificateDer::from_pem_slice(pem).map_err(|_| bad_root())?;
        roots.add(cert).map_err(|_| bad_root())?;
    }
    let config = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(invalid)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name =
        ServerName::DnsName(DnsName::try_from(host.to_owned()).map_err(|_| invalid(ADDRESS))?);
    let mut tls = ClientConnection::new(Arc::new(config), name).map_err(invalid)?;
    loop {
        while tls.wants_write() {
            socket.set_write_timeout(Some(remaining(until)?))?;
            tls.write_tls(&mut socket)?;
        }
        if !tls.is_handshaking() {
            return Ok(tls);
        }
        socket.set_read_timeout(Some(remaining(until)?))?;
        if tls.read_tls(&mut socket)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        tls.process_new_packets().map_err(|error| {
            use rustls::CertificateError::{NotValidForName, NotValidForNameContext};
            let reason = match error {
                rustls::Error::InvalidCertificate(NotValidForName | NotValidForNameContext { .. }) =>
                    format!("The certificate of {host} is not valid for that name. The local network may be interfering. Check the network or ask the owner to check the server certificate."),
                rustls::Error::InvalidCertificate(_) =>
                    format!("Moss could not verify the certificate of {host}. The local network may be interfering. Check the network or ask the owner to check the server certificate."),
                _ => return invalid(format!("Could not establish TLS with {host}. The local network may be blocking the connection. Check the network and server address.")),
            };
            io::Error::new(io::ErrorKind::InvalidData, CertificateError(reason))
        })?;
    }
}

impl wire::Input for Connection {
    fn read_until(
        &self,
        bytes: &mut [u8],
        deadline: Instant,
        silence: Duration,
    ) -> io::Result<usize> {
        let socket = match &self.socket {
            Socket::Tcp(socket) => socket,
            Socket::Link(link) => return link.stream.read_until(bytes, deadline, silence),
        };
        let Some(tls) = &self.tls else {
            return socket.read_until(bytes, deadline, silence);
        };
        let mut received = self.received.lock().expect("received");
        loop {
            {
                let mut tls = tls.lock().expect("TLS");
                loop {
                    match tls.reader().read(bytes) {
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                        result => return result,
                    }
                    if received.is_empty() {
                        break;
                    }
                    // TLS refuses more input while it holds a whole record
                    // of plaintext, so hand it over in turns with the reader.
                    if tls.read_tls(&mut *received)? == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    tls.process_new_packets().map_err(invalid)?;
                }
            }
            // Read outside the TLS lock so the writer can always send a ping.
            let mut encrypted = [0; 8192];
            let n = socket.read_until(&mut encrypted, deadline, silence)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            received.extend(&encrypted[..n]);
        }
    }
}

impl wire::TimedWrite for &Connection {
    fn write_until(&mut self, bytes: &[u8], until: Instant) -> io::Result<usize> {
        let socket = match &self.socket {
            Socket::Tcp(socket) => socket,
            Socket::Link(link) => {
                return wire::Output(&link.stream, &self.closed).write_until(bytes, until);
            }
        };
        let Some(tls) = &self.tls else {
            return wire::Output(socket, &self.closed).write_until(bytes, until);
        };
        let mut encrypted = Vec::new();
        let count = {
            let mut tls = tls.lock().expect("TLS");
            let count = tls.writer().write(bytes)?;
            while tls.wants_write() {
                tls.write_tls(&mut encrypted)?;
            }
            count
        };
        wire::Output(socket, &self.closed).write_all_until(&encrypted, until)?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn dial_leaves_half_the_remaining_time_and_never_takes_more_than_six_seconds() {
        let now = Instant::now();
        for (left, budget) in [(0, 0), (3, 1500), (10, 5000), (30, 6000)] {
            assert_eq!(
                dial_deadline(now, now + Duration::from_secs(left)),
                now + Duration::from_millis(budget)
            );
        }
    }

    #[test]
    fn separate_checks_share_four_lookup_slots_and_one_per_name() {
        let limit = crate::tests::LIMIT;
        let calls = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(AtomicBool::new(false));
        let pool = Resolver::default().pool;
        for (name, expected) in [
            ("a.test", 1),
            ("A.test", 1),
            ("b.test", 2),
            ("c.test", 3),
            ("d.test", 4),
            ("e.test", 4),
        ] {
            let count = calls.clone();
            let done = release.clone();
            let resolver = Resolver {
                lookup: Some(Arc::new(move || {
                    count.fetch_add(1, Ordering::SeqCst);
                    let until = Instant::now() + limit;
                    while !done.load(Ordering::Acquire) && Instant::now() < until {
                        thread::sleep(Duration::from_millis(1));
                    }
                    vec![]
                })),
                ..Resolver::default()
            };
            assert!(
                resolver
                    .resolve(name, 443, Instant::now() + Duration::from_millis(30))
                    .is_err()
            );
            let end = Instant::now() + limit;
            while calls.load(Ordering::SeqCst) < expected {
                assert!(Instant::now() < end);
                thread::yield_now();
            }
            assert_eq!(pool.running.lock().unwrap().len(), expected);
        }
        release.store(true, Ordering::Release);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn one_slow_lookup_times_out_and_its_result_expires() {
        crate::tests::timing::check(slow_lookup);
    }

    fn slow_lookup() -> bool {
        let limit = crate::tests::LIMIT;
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let (release, wait) = std::sync::mpsc::channel();
        let wait = Mutex::new(wait);
        let resolver = Resolver::with_lookup(move || {
            let n = count.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                // Even on timeout, return an answer so the caller wakes up.
                let _ = wait.lock().unwrap().recv_timeout(limit);
            }
            vec![SocketAddr::from(([127, 0, 0, 1], 100 + n as u16))]
        });
        let start = Instant::now();
        for _ in 0..2 {
            let result = resolver.resolve(
                "relay.moss.test",
                443,
                Instant::now() + Duration::from_millis(50),
            );
            assert!(result.is_err());
        }
        let elapsed = start.elapsed();
        assert!(elapsed < limit);
        // Neither call waited for the answer. Let it finish before asking again.
        release.send(()).unwrap();
        let pool = &resolver.pool;
        let (running, _) = pool
            .available
            .wait_timeout_while(pool.running.lock().unwrap(), limit, |jobs| !jobs.is_empty())
            .unwrap();
        assert!(running.is_empty());
        drop(running);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let fresh = resolver
            .resolve("relay.moss.test", 443, Instant::now() + limit)
            .unwrap();
        assert_eq!(fresh[0].port(), 101);
        elapsed < Duration::from_millis(300)
    }
}
