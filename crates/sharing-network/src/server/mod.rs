//! Lets copies of Moss reach the sharing server from the internet, directly or through a relay.

use super::{
    ALPN, Lookup, NetworkClientOptions, Offer, Stream, TEN, bridge, endpoint,
    http_handshake::{Check, Checks, Entrance, Onward, hex},
    relays, runtime,
};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayConfig, SecretKey, endpoint::Connection};
use iroh_relay::server::{
    Access, AccessControl, ClientRateLimit, ClientRequest, ConnectionId, RelayConfig as HttpRelay,
    Server, ServerConfig,
};
use std::{
    collections::HashSet,
    fmt,
    net::{self, Ipv4Addr, SocketAddr},
    num::NonZeroU32,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::{
    io::{self, AsyncReadExt},
    net::{TcpListener, TcpStream},
    sync::{Semaphore, oneshot},
    time::{sleep, timeout, timeout_at},
};

pub(super) mod greetings;

use greetings::Greetings;

pub struct NetworkServerOptions {
    pub listener: net::TcpListener,
    pub server: SocketAddr,
    pub key: [u8; 32],
    pub lookup: Lookup,
    /// Runs on a blocking worker. Only CheckError::Refused text goes to the requester.
    pub check: Box<Check>,
}

/// Owns the listener, relay and endpoints. Drop to stop serving.
pub struct NetworkServer {
    stop: Option<oneshot::Sender<()>>,
    worker: Option<thread::JoinHandle<io::Result<()>>>,
}

impl NetworkServer {
    /// Wait up to 15 seconds for a round trip through the local relay.
    pub fn start(options: NetworkServerOptions) -> io::Result<Self> {
        Self::start_with_relay(options, net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?)
    }

    /// Both sockets can be bound before giving up TCP bind rights.
    pub fn start_with_relay(
        options: NetworkServerOptions,
        relay: net::TcpListener,
    ) -> io::Result<Self> {
        Self::launch(options, relay, true)
    }

    /// Disable both direct IP paths and legacy TCP forwarding in relay tests.
    #[cfg(feature = "test-relay")]
    pub fn relay_only(options: NetworkServerOptions) -> io::Result<Self> {
        Self::launch(
            options,
            net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?,
            false,
        )
    }

    fn launch(
        options: NetworkServerOptions,
        relay: net::TcpListener,
        ip: bool,
    ) -> io::Result<Self> {
        let deadline = Instant::now() + Duration::from_secs(15);
        if !relay.local_addr()?.ip().is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Bind the relay to loopback.",
            ));
        }
        if !options.listener.local_addr()?.ip().is_loopback() || !options.server.ip().is_loopback()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Bind the door and sharing server to loopback addresses.",
            ));
        }
        options.listener.set_nonblocking(true)?;
        let (ready, started) = mpsc::sync_channel(1);
        let (open, opening) = oneshot::channel();
        let (stop, shutdown) = oneshot::channel();
        let worker = thread::Builder::new()
            .name("moss-door".into())
            .spawn(move || {
                let rt = runtime()?;
                let result = rt.block_on(async {
                    tokio::select! {
                        result = serve(options, relay, ip, ready, opening) => result,
                        _ = shutdown => Ok(()),
                    }
                });
                // A caller's blocking authorization check may still be returning.
                rt.shutdown_background();
                result
            })?;
        let mut door = Self {
            stop: Some(stop),
            worker: Some(worker),
        };
        match started.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(()) => match open.send(()) {
                Ok(()) => Ok(door),
                Err(()) => Err(door.wait()),
            },
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(door.wait()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Drop signals cancellation, but never wait beyond the startup deadline.
                door.worker.take();
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Check the local relay and restart the door.",
                ))
            }
        }
    }

    /// Wait until the server can no longer serve connections.
    pub fn wait(mut self) -> io::Error {
        self.worker
            .take()
            .and_then(|worker| worker.join().ok()?.err())
            .unwrap_or_else(|| io::Error::other("The sharing door stopped. Restart it."))
    }
}
impl Drop for NetworkServer {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct AccessList {
    own: [EndpointId; 2],
    token: String,
    admitted: Mutex<HashSet<(EndpointId, ConnectionId)>>,
}
impl AccessList {
    fn contains(&self, peer: EndpointId) -> bool {
        self.admitted
            .lock()
            .expect("relay clients")
            .iter()
            .any(|(id, _)| *id == peer)
    }
}
impl fmt::Debug for AccessList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessList(..)")
    }
}
impl AccessControl for AccessList {
    async fn on_connect(&self, request: &ClientRequest) -> Access {
        if self.own.contains(&request.endpoint_id())
            || request
                .auth_token()
                .is_some_and(|t| bool::from(t.as_bytes().ct_eq(self.token.as_bytes())))
        {
            self.admitted
                .lock()
                .expect("relay clients")
                .insert((request.endpoint_id(), request.connection_id()));
            Access::Allow
        } else {
            Access::Deny { reason: None }
        }
    }

    fn on_disconnect(&self, id: EndpointId, connection: ConnectionId) {
        self.admitted
            .lock()
            .expect("relay clients")
            .remove(&(id, connection));
    }
}

async fn serve(
    options: NetworkServerOptions,
    relay: net::TcpListener,
    ip: bool,
    ready: mpsc::SyncSender<()>,
    opening: oneshot::Receiver<()>,
) -> io::Result<()> {
    let listener = TcpListener::from_std(options.listener)?;
    let key = SecretKey::from_bytes(&options.key);
    let probe_key = SecretKey::generate();
    let token = hex(&SecretKey::generate().to_bytes());
    let mut http = HttpRelay::from_http_listener(relay)?;
    let access = Arc::new(AccessList {
        own: [key.public(), probe_key.public()],
        token: token.clone(),
        admitted: Mutex::default(),
    });
    http.access = access.clone();
    // Leave some burst capacity across the relay's 100 ms refill boundary.
    http.limits.client_rx = NonZeroU32::new(16 << 20).map(|rate| {
        let mut limit = ClientRateLimit::new(rate);
        limit.max_burst_bytes = NonZeroU32::new(2 << 20);
        limit
    });
    let mut config = ServerConfig::default();
    config.relay = Some(http);
    let mut relay = Server::spawn(config)
        .await
        .map_err(|_| io::Error::other("Cannot start the relay. Check loopback access."))?;
    let addr = relay
        .http_addr()
        .ok_or_else(|| io::Error::other("Missing relay listener."))?;
    let url = format!("http://{addr}").parse().map_err(io::Error::other)?;
    let own = RelayConfig::new(url, None).with_auth_token(&token);
    let local = NetworkClientOptions {
        lookup: Lookup::None,
        ..Default::default()
    };
    let ep = endpoint(
        key,
        relays(options.lookup, own.clone()),
        &NetworkClientOptions {
            lookup: options.lookup,
            ..Default::default()
        },
        ip,
        true,
    )
    .await?;
    let probe = endpoint(probe_key, own.clone().into(), &local, false, true).await?;
    let entrance = Arc::new(Entrance {
        legacy: ip.then(|| Onward::new(options.server, 128)),
        relay: Onward::new(addr, 96),
        checks: Checks::new(options.check.into()),
        offer: Offer {
            endpoint: *ep.id().as_bytes(),
            token,
        },
    });
    let target = EndpointAddr::new(probe.id()).with_relay_url(own.url);
    tokio::select! {
        _ = relay.join() => Err(io::Error::other("The relay stopped. Restart the door.")),
        result = health(&ep, &probe, target, ready) => result,
        result = async {
            // Leave early connections queued until launch accepts the first ping.
            opening.await.map_err(io::Error::other)?;
            tokio::select! {
                result = accept_quic(&ep, options.server, access) => result,
                result = accept_tcp(listener, entrance) => result,
            }
        } => result,
    }
}

async fn accept_tcp(listener: TcpListener, entrance: Arc<Entrance>) -> io::Result<()> {
    let greetings = Greetings::default();
    loop {
        let Ok((socket, _)) = listener.accept().await else {
            sleep(Duration::from_millis(100)).await;
            continue;
        };
        let (entrance, greeting) = (entrance.clone(), greetings.enter());
        let sent_away = greeting.sent_away.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = entrance.handle(socket, greeting) => {}
                () = sent_away.notified() => {}
            }
        });
    }
}

async fn accept_quic(ep: &Endpoint, server: SocketAddr, access: Arc<AccessList>) -> io::Result<()> {
    let slots = Arc::new(Semaphore::new(64));
    while let Some(incoming) = ep.accept().await {
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let access = access.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let Ok(Ok(conn)) = timeout(TEN, async { incoming.await }).await else {
                return;
            };
            // An IP-only stranger could keep opening rejected streams.
            // Check once, so a direct session survives losing its relay.
            if !access.contains(conn.remote_id()) {
                conn.close(0u32.into(), b"not admitted");
                return;
            }
            serve_streams(conn, server).await;
        });
    }
    Err(io::Error::other("The endpoint stopped. Restart the door."))
}

async fn serve_streams(conn: Connection, server: SocketAddr) {
    let mut streams = tokio::task::JoinSet::new();
    let mut idle = TEN;
    loop {
        tokio::select! {
            stream = conn.accept_bi(), if streams.len() < 16 => {
                let Ok(stream) = stream else { return };
                streams.spawn(forward(stream, server, conn.clone()));
                idle = Duration::from_secs(60);
            }
            _ = streams.join_next(), if !streams.is_empty() => {}
            _ = sleep(idle), if streams.is_empty() => {
                conn.close(0u32.into(), b"idle");
                return;
            }
        }
    }
}

async fn forward((mut tx, mut rx): Stream, server: SocketAddr, conn: Connection) -> io::Result<()> {
    // Only this byte can be retried on a stale connection. The reply
    // confirms both that the peer is alive and that the server accepted.
    if timeout(TEN, rx.read_u8()).await?? != 1 {
        return Ok(());
    }
    let Ok(Ok(tcp)) = timeout(TEN, TcpStream::connect(server)).await else {
        timeout(TEN, tx.write_all(&[0])).await??;
        return Ok(());
    };
    tcp.set_nodelay(true)?;
    timeout(TEN, tx.write_all(&[1])).await??;
    bridge(tcp, (tx, rx), conn).await
}

async fn echo_probe(probe: &Endpoint, peer: EndpointId) -> io::Result<()> {
    let slots = Arc::new(Semaphore::new(2));
    while let Some(incoming) = probe.accept().await {
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        tokio::spawn(async move {
            let _permit = permit;
            let Ok(Ok(conn)) = timeout(TEN, async { incoming.await }).await else {
                return;
            };
            if conn.remote_id() != peer {
                conn.close(0u32.into(), b"");
                return;
            }
            if let Ok(Ok((mut tx, mut rx))) = timeout(TEN, conn.accept_bi()).await {
                let _ = io::copy(&mut rx, &mut tx).await;
            }
        });
    }
    Err(io::Error::other(
        "The relay probe stopped. Restart the door.",
    ))
}

async fn ping(ep: &Endpoint, target: &EndpointAddr, stream: &mut Option<Stream>) -> io::Result<()> {
    if stream.is_none() {
        let conn = ep
            .connect(target.clone(), ALPN)
            .await
            .map_err(io::Error::other)?;
        *stream = Some(conn.open_bi().await?);
    }
    if let Some((tx, rx)) = stream {
        tx.write_all(&[1]).await?;
        if rx.read_u8().await? == 1 {
            return Ok(());
        }
    }
    Err(io::ErrorKind::BrokenPipe.into())
}

async fn health(
    ep: &Endpoint,
    probe: &Endpoint,
    target: EndpointAddr,
    ready: mpsc::SyncSender<()>,
) -> io::Result<()> {
    let check = async {
        probe.online().await;
        let mut stream = None;
        let mut ready = Some(ready);
        let mut deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            // Only outgoing datagrams reset iroh's 60 s non-home relay timer.
            // Dial from the server so even the first ping opens that relay.
            let retry = async {
                while !matches!(
                    timeout(TEN, ping(ep, &target, &mut stream)).await,
                    Ok(Ok(()))
                ) {
                    stream = None;
                    sleep(Duration::from_millis(250)).await;
                }
            };
            timeout_at(deadline, retry).await.map_err(|_| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "The local relay failed for a minute. Restart the door.",
                )
            })?;
            if let Some(started) = ready.take() {
                let _ = started.send(());
            }
            deadline = tokio::time::Instant::now() + Duration::from_secs(60);
            sleep(TEN).await;
        }
    };
    tokio::select! {
        result = echo_probe(probe, ep.id()) => result,
        result = check => result,
    }
}

#[cfg(test)]
#[tokio::test]
async fn early_connections_wait_for_the_first_health_check() {
    use tokio::io::AsyncWriteExt;

    let bind = || net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let listener = bind();
    listener.set_nonblocking(true).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    client
        .write_all(b"GET /ping HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let options = NetworkServerOptions {
        listener,
        server: bind().local_addr().unwrap(),
        key: [1; 32],
        lookup: Lookup::None,
        check: Box::new(|_| Ok(())),
    };
    let (ready, started) = mpsc::sync_channel(1);
    let (open, opening) = oneshot::channel();
    let worker = tokio::spawn(serve(options, bind(), false, ready, opening));
    tokio::task::spawn_blocking(move || started.recv_timeout(Duration::from_secs(60)))
        .await
        .unwrap()
        .expect("the first health check failed");
    assert!(matches!(client.try_read(&mut [0]), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
    open.send(()).unwrap();
    let mut reply = String::new();
    timeout(Duration::from_secs(60), client.read_to_string(&mut reply))
        .await
        .unwrap()
        .unwrap();
    assert!(reply.starts_with("HTTP/1.1 200 OK"));
    worker.abort();
}

#[cfg(test)]
mod entrance_tests;

#[cfg(test)]
mod discovery_tests;
