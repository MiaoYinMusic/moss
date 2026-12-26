//! Connect clients directly or through a relay.

use crate::{
    ALPN, Lookup, Offer, Stream, bridge, endpoint, http_handshake::decode, relays, runtime,
};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayConfig, RelayMap, RelayUrl, SecretKey,
    endpoint::Connection,
};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, OnceLock, mpsc},
    time::{Duration, Instant},
};
use tokio::{
    io::{self, AsyncReadExt},
    runtime::Runtime,
    sync::{Mutex, Semaphore},
    time::{timeout, timeout_at},
};

#[derive(Default, Clone)]
pub struct NetworkClientOptions {
    pub lookup: Lookup,
    pub extra_root_pem: Option<Vec<u8>>,
    /// Override the TCP destination for one name while keeping its TLS identity.
    pub resolve: Option<(String, SocketAddr)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Route {
    Direct,
    Entrance,
}

/// One end of a connection inside this process.
#[cfg(unix)]
pub type Socket = std::os::unix::net::UnixStream;
#[cfg(windows)]
pub type Socket = std::net::TcpStream;

#[cfg(unix)]
fn pair() -> io::Result<(Socket, Socket)> {
    Socket::pair()
}

/// Tokio knows only TCP here. Another program could connect first, so the address decides.
#[cfg(windows)]
fn pair() -> io::Result<(Socket, Socket)> {
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let one = Socket::connect(listener.local_addr()?)?;
    let other = loop {
        let (other, from) = listener.accept()?;
        if from == one.local_addr()? {
            break other;
        }
    };
    one.set_nodelay(true)?;
    other.set_nodelay(true)?;
    Ok((one, other))
}

/// One blocking, half-closeable connection to the sharing server.
pub struct Link {
    pub stream: Socket,
    conn: Connection,
    ep: Endpoint,
    runtime: Arc<Runtime>,
}
impl Link {
    /// Open another stream on the same connection before the deadline. It needs no new
    /// offer, takes the same path, and does not wait for what this one sends.
    pub fn open(&self, until: Instant) -> io::Result<Self> {
        let (conn, ep) = (self.conn.clone(), self.ep.clone());
        wait_for(&self.runtime, until, async move {
            attach(open(&conn).await?, conn, ep)
        })
    }

    /// The selected path can change while a transfer is in progress.
    pub fn route(&self) -> Route {
        if super::direct(&self.conn) {
            Route::Direct
        } else {
            Route::Entrance
        }
    }
}

#[derive(Clone)]
pub struct NetworkClient(Arc<Inner>);
struct Inner {
    options: NetworkClientOptions,
    runtime: OnceLock<io::Result<Arc<Runtime>>>,
    state: Arc<Mutex<Option<State>>>,
    ip: bool,
    pending: Arc<Semaphore>,
}
struct State {
    ep: Endpoint,
    map: RelayMap,
    peers: HashMap<EndpointId, Arc<Mutex<Option<Connection>>>>,
}

impl NetworkClient {
    pub fn new(options: NetworkClientOptions) -> Self {
        Self(Arc::new(Inner {
            options,
            runtime: OnceLock::new(),
            state: Default::default(),
            ip: true,
            pending: Arc::new(Semaphore::new(256)),
        }))
    }

    /// Open a stream before the deadline, sharing connections across clones.
    /// Use the same entrance host and port that provided the offer.
    pub fn connect(
        &self,
        host: &str,
        port: u16,
        offer: &Offer,
        until: Instant,
    ) -> io::Result<Link> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Check the entrance address and request a fresh offer.",
            )
        };
        if Instant::now() >= until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if port == 0
            || rustls_pki_types::DnsName::try_from(host).is_err()
            || decode::<32>(&offer.token).is_none()
        {
            return Err(invalid());
        }
        let id = EndpointId::from_bytes(&offer.endpoint).map_err(|_| invalid())?;
        let options = self.0.options.clone();
        let port = options
            .resolve
            .as_ref()
            .filter(|(name, _)| host.eq_ignore_ascii_case(name))
            .map_or(port, |(_, addr)| addr.port());
        let url: RelayUrl = format!("https://{host}:{port}")
            .parse()
            .map_err(|_| invalid())?;
        let relay = RelayConfig::new(url.clone(), None).with_auth_token(&offer.token);
        let target = EndpointAddr::new(id).with_relay_url(url);
        let rt = self
            .0
            .runtime
            .get_or_init(|| runtime().map(Arc::new))
            .as_ref()
            .map_err(|e| io::Error::other(e.to_string()))?;
        let slot = self.0.pending.clone().try_acquire_owned().map_err(|_| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "Too many pending connections. Try again shortly.",
            )
        })?;
        let state = self.0.state.clone();
        let ip = self.0.ip;
        wait_for(rt, until, async move {
            let _slot = slot;
            dial(state, options, ip, relay, target).await
        })
    }
}

type Attached = (Socket, Connection, Endpoint);

fn wait_for(
    runtime: &Arc<Runtime>,
    until: Instant,
    opening: impl Future<Output = io::Result<Attached>> + Send + 'static,
) -> io::Result<Link> {
    let (send, recv) = mpsc::sync_channel(1);
    runtime.spawn(async move {
        let result = timeout_at(until.into(), opening)
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
        let _ = send.send(result);
    });
    let (stream, conn, ep) = recv
        .recv_timeout(until.saturating_duration_since(Instant::now()))
        .map_err(|_| io::ErrorKind::TimedOut)??;
    Ok(Link {
        stream,
        conn,
        ep,
        runtime: runtime.clone(),
    })
}

async fn dial(
    cache: Arc<Mutex<Option<State>>>,
    options: NetworkClientOptions,
    ip: bool,
    relay: RelayConfig,
    target: EndpointAddr,
) -> io::Result<Attached> {
    let mut cache = cache.lock().await;
    // A running relay actor retains its original token, even if its map
    // entry changes. A new offer after a restart needs a fresh actor.
    if cache.as_ref().is_none_or(|s| {
        (s.peers.len() >= 64 && !s.peers.contains_key(&target.id))
            || (s.map.len() >= 64 && !s.map.contains(&relay.url))
            || s.map
                .get(&relay.url)
                .is_some_and(|r| r.auth_token != relay.auth_token)
    }) {
        let map = relays(options.lookup, relay.clone());
        let ep = endpoint(SecretKey::generate(), map.clone(), &options, ip, false).await?;
        *cache = Some(State {
            ep,
            map,
            peers: HashMap::new(),
        });
    }
    let state = cache.as_mut().ok_or(io::ErrorKind::NotConnected)?;
    if !state.map.contains(&relay.url) {
        state.ep.insert_relay(relay.url.clone(), relay.into()).await;
    }
    let ep = state.ep.clone();
    let peer = state.peers.entry(target.id).or_default().clone();
    drop(cache);
    let mut cached = peer.lock().await;
    if let Some(conn) = cached.as_ref()
        && let Ok(Ok(stream)) = timeout(Duration::from_secs(2), open(conn)).await
    {
        return attach(stream, conn.clone(), ep);
    }
    *cached = None;
    let conn = ep
        .connect(target, ALPN)
        .await
        .map_err(|_| io::Error::other("Cannot reach the door. Request a fresh offer."))?;
    let stream = open(&conn).await?;
    *cached = Some(conn.clone());
    attach(stream, conn, ep)
}

async fn open(conn: &Connection) -> io::Result<Option<Stream>> {
    let (mut tx, mut rx) = conn.open_bi().await?;
    tx.write_all(&[1]).await?;
    Ok((rx.read_u8().await? == 1).then_some((tx, rx)))
}

fn attach(stream: Option<Stream>, conn: Connection, ep: Endpoint) -> io::Result<Attached> {
    let stream = stream.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::ConnectionRefused,
            "Start the sharing server behind the door.",
        )
    })?;
    let (socket, other) = pair()?;
    other.set_nonblocking(true)?;
    #[cfg(unix)]
    let other = tokio::net::UnixStream::from_std(other)?;
    #[cfg(windows)]
    let other = tokio::net::TcpStream::from_std(other)?;
    let (session, endpoint) = (conn.clone(), ep.clone());
    tokio::spawn(async move {
        let _ep = endpoint;
        let _ = bridge(other, stream, session).await;
    });
    Ok((socket, conn, ep))
}

#[cfg(test)]
impl NetworkClient {
    pub(crate) fn relay_only(options: NetworkClientOptions) -> Self {
        let mut dialer = Self::new(options);
        Arc::get_mut(&mut dialer.0).unwrap().ip = false;
        dialer
    }
}
#[cfg(test)]
impl Link {
    pub(crate) fn close_session(&self) {
        self.conn.close(0u32.into(), b"idle");
    }

    pub(crate) fn session(&self) -> usize {
        self.conn.stable_id()
    }
}
