//! Only the writer drains outgoing records. A read can generate a TLS reply
//! (for example a key update), which goes with the next write or heartbeat.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rustls::{ClientConnection, RootCertStore};
use rustls_pki_types::{CertificateDer, DnsName, ServerName, pem::PemObject};

use crate::wire::{self, invalid};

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

pub(crate) struct Connection {
    socket: TcpStream,
    closed: AtomicBool,
    tls: Option<Mutex<ClientConnection>>,
    // Arrived from the socket, but not yet taken by TLS. Only the reader uses it.
    received: Mutex<VecDeque<u8>>,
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
    #[cfg(test)]
    lookup: Option<Arc<dyn Fn() -> Vec<SocketAddr> + Send + Sync>>,
}

impl Default for Resolver {
    fn default() -> Self {
        static SHARED: LazyLock<Arc<Pool>> = LazyLock::new(Arc::default);
        Self {
            pool: SHARED.clone(),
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
}

impl Connection {
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.socket.shutdown(Shutdown::Both);
    }

    pub fn connect(
        address: &Address,
        options: &TlsOptions,
        resolver: &Resolver,
        until: Instant,
    ) -> io::Result<Self> {
        address.validate().map_err(invalid)?;
        let (socket, tls) = match address {
            Address::Local(addr) => (
                TcpStream::connect_timeout(addr, remaining(until)?.min(Duration::from_secs(2)))?,
                None,
            ),
            Address::Tls { host, port } => {
                let failed = || io::Error::other(address.unreachable());
                let addresses = match &options.resolve {
                    Some((name, addr)) if host.eq_ignore_ascii_case(name) => vec![*addr],
                    _ => resolver.resolve(host, *port, until).map_err(|_| failed())?,
                };
                let mut connected = None;
                for addr in addresses {
                    if let Ok(stream) =
                        TcpStream::connect_timeout(&addr, remaining(until).map_err(|_| failed())?)
                    {
                        connected = Some(stream);
                        break;
                    }
                }
                let socket = connected.ok_or_else(failed)?;
                socket.set_nodelay(true)?;
                let tls = handshake(&socket, host, options, until).map_err(|error| {
                    if error.kind() == io::ErrorKind::InvalidData {
                        error
                    } else {
                        failed()
                    }
                })?;
                (socket, Some(Mutex::new(tls)))
            }
        };
        socket.set_nodelay(true)?;
        socket.set_write_timeout(Some(wire::WRITE_WAIT))?;
        Ok(Self {
            socket,
            tls,
            received: Default::default(),
            closed: Default::default(),
        })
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
                    format!("The certificate of {host} is not valid for that name."),
                rustls::Error::InvalidCertificate(_) =>
                    format!("Moss could not verify the certificate of {host}."),
                _ => return invalid(format!("Could not establish TLS with {host}. The local network may be blocking the connection. Check the network and server address.")),
            };
            io::Error::new(io::ErrorKind::InvalidData, CertificateError(format!(
                "{reason} The local network may be interfering. Check the network or ask the owner to check the server certificate."
            )))
        })?;
    }
}

impl wire::Input for Connection {
    fn read_until(&self, bytes: &mut [u8], deadline: Instant) -> io::Result<usize> {
        let Some(tls) = &self.tls else {
            return self.socket.read_until(bytes, deadline);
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
            let n = self.socket.read_until(&mut encrypted, deadline)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            received.extend(&encrypted[..n]);
        }
    }
}

impl wire::TimedWrite for &Connection {
    fn write_until(&mut self, bytes: &[u8], until: Instant) -> io::Result<usize> {
        let Some(tls) = &self.tls else {
            return wire::Output(&self.socket, &self.closed).write_until(bytes, until);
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
        wire::Output(&self.socket, &self.closed).write_all_until(&encrypted, until)?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn separate_checks_share_four_lookup_slots_and_one_per_name() {
        let calls = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(AtomicBool::new(false));
        for name in ["a.test", "A.test", "b.test", "c.test", "d.test", "e.test"] {
            let count = calls.clone();
            let done = release.clone();
            let resolver = Resolver {
                lookup: Some(Arc::new(move || {
                    count.fetch_add(1, Ordering::SeqCst);
                    let until = Instant::now() + Duration::from_secs(2);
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
            if name == "A.test" {
                assert_eq!(calls.load(Ordering::SeqCst), 1);
            }
        }
        release.store(true, Ordering::Release);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn one_slow_lookup_times_out_and_its_result_expires() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let resolver = Resolver::with_lookup(move || {
            let n = count.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                std::thread::sleep(Duration::from_millis(350));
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
        assert!(start.elapsed() < Duration::from_millis(300));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        std::thread::sleep(Duration::from_millis(380));
        let fresh = resolver
            .resolve(
                "relay.moss.test",
                443,
                Instant::now() + Duration::from_secs(1),
            )
            .unwrap();
        assert_eq!(fresh[0].port(), 101);
    }
}
