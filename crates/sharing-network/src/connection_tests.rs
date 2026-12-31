//! Check direct and relayed connections, deadlines and stream closure.

use crate::test_relay as support;
use crate::{
    Auth, CheckError, Link, Lookup, NetworkClient, NetworkClientOptions, NetworkServer,
    NetworkServerOptions, Offer, Route, Welcome, request, response,
};
use std::{
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use support::{Entrance, NAME};

#[path = "../../test-support/timing.rs"]
mod timing;

const LIMIT: Duration = Duration::from_secs(60);
const KEY: Auth = Auth::Key([5; 32]);

// Let loopback I/O finish without giving the protocol timers any more time.
// A runnable task keeps Tokio from advancing its paused clock automatically.
pub(crate) async fn after_advance<F: Future>(work: F) -> F::Output {
    tokio::time::pause();
    let start = Instant::now();
    let watchdog = async {
        loop {
            assert!(
                start.elapsed() < LIMIT,
                "not finished at the simulated deadline"
            );
            tokio::task::yield_now().await;
        }
    };
    let result = tokio::select! {
        result = work => result,
        _ = watchdog => unreachable!(),
    };
    tokio::time::resume();
    result
}

fn listener() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").unwrap()
}

fn accept(server: &TcpListener) -> TcpStream {
    server.set_nonblocking(true).unwrap();
    let end = Instant::now() + LIMIT;
    loop {
        match server.accept() {
            Ok((socket, _)) => {
                socket.set_nonblocking(false).unwrap();
                return socket;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                assert!(Instant::now() < end, "no backend connection");
                thread::sleep(Duration::from_millis(2));
            }
            Err(e) => panic!("{e}"),
        }
    }
}

struct Echo {
    addr: SocketAddr,
    stop: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Echo {
    fn start() -> Self {
        let socket = listener();
        let addr = socket.local_addr().unwrap();
        let (stop, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            thread::scope(|scope| {
                for socket in socket.incoming() {
                    let mut socket = socket.unwrap();
                    if rx.try_recv().is_ok() {
                        break;
                    }
                    scope.spawn(move || {
                        socket.set_nodelay(true).unwrap();
                        socket.set_read_timeout(Some(LIMIT)).unwrap();
                        socket.set_write_timeout(Some(LIMIT)).unwrap();
                        let _ = io::copy(&mut socket.try_clone().unwrap(), &mut socket);
                        let _ = socket.shutdown(Shutdown::Write);
                    });
                }
            })
        });
        Self {
            addr,
            stop,
            worker: Some(worker),
        }
    }
}
impl Drop for Echo {
    fn drop(&mut self) {
        self.stop.send(()).unwrap();
        let _ = TcpStream::connect(self.addr);
        self.worker.take().unwrap().join().unwrap();
    }
}

fn options(listener: TcpListener, server: SocketAddr) -> NetworkServerOptions {
    NetworkServerOptions {
        listener,
        server,
        key: [7; 32],
        lookup: Lookup::None,
        check: Box::new(|auth| match auth {
            Auth::Key(k) if *k == [5; 32] => Ok(()),
            Auth::Project { id, secret } if *id == [2; 16] && *secret == [3; 32] => Ok(()),
            _ => Err(CheckError::Refused("Wrong \"key\".\nTry again.".into())),
        }),
    }
}

fn tcp(addr: SocketAddr) -> TcpStream {
    let stream = TcpStream::connect_timeout(&addr, LIMIT).unwrap();
    stream.set_read_timeout(Some(LIMIT)).unwrap();
    stream.set_write_timeout(Some(LIMIT)).unwrap();
    stream
}
fn exchange(addr: SocketAddr, bytes: &[u8]) -> Vec<u8> {
    let mut socket = tcp(addr);
    socket.write_all(bytes).unwrap();
    socket.shutdown(Shutdown::Write).unwrap();
    let mut reply = vec![];
    socket.read_to_end(&mut reply).unwrap();
    reply
}
fn welcome(addr: SocketAddr, auth: Option<&Auth>) -> Welcome {
    response(&exchange(addr, &request(auth, NAME))).unwrap()
}
fn offer(addr: SocketAddr) -> Offer {
    let Welcome::Offer(offer) = welcome(addr, Some(&KEY)) else {
        panic!()
    };
    offer
}

struct Setup {
    entrance: Entrance,
    addr: SocketAddr,
    door: NetworkServer,
    echo: Echo,
}
impl Setup {
    fn start() -> Self {
        let echo = Echo::start();
        let listener = listener();
        let addr = listener.local_addr().unwrap();
        let door = NetworkServer::start(options(listener, echo.addr)).unwrap();
        let entrance = Entrance::start(addr);
        Self {
            entrance,
            addr,
            door,
            echo,
        }
    }
    fn options(&self) -> NetworkClientOptions {
        NetworkClientOptions {
            lookup: Lookup::None,
            resolve: Some((NAME.into(), self.entrance.addr)),
            extra_root_pem: Some(support::certificate().to_owned()),
        }
    }
    fn connect(&self, dialer: &NetworkClient) -> Link {
        let link = dialer
            .connect(NAME, 8443, &offer(self.addr), Instant::now() + LIMIT)
            .unwrap();
        link.stream.set_read_timeout(Some(LIMIT)).unwrap();
        link.stream.set_write_timeout(Some(LIMIT)).unwrap();
        link
    }
}

fn direct(link: &Link) {
    let start = Instant::now();
    while link.route() != Route::Direct {
        assert!(start.elapsed() < LIMIT, "No direct path");
        thread::sleep(Duration::from_millis(5));
    }
}
fn ping(link: &mut Link) -> Duration {
    let start = Instant::now();
    link.stream.write_all(&[13; 64]).unwrap();
    let mut echo = [0; 64];
    link.stream.read_exact(&mut echo).unwrap();
    assert_eq!(echo, [13; 64]);
    start.elapsed()
}

#[test]
fn old_client_and_welcome() {
    let s = Setup::start();
    assert_eq!(
        exchange(s.addr, b"MOSS\0\r\nold client"),
        b"MOSS\0\r\nold client"
    );
    assert!(matches!(welcome(s.addr, None), Welcome::Hello));
    let o = offer(s.addr);
    assert_eq!(
        o.endpoint,
        *iroh::SecretKey::from_bytes(&[7; 32]).public().as_bytes()
    );
    let project = Auth::Project {
        id: [2; 16],
        secret: [3; 32],
    };
    assert!(matches!(welcome(s.addr,Some(&project)),Welcome::Offer(p) if p.token==o.token));
    assert!(
        matches!(welcome(s.addr,Some(&Auth::Key([6;32]))),Welcome::Refused(r) if r=="Wrong \"key\".\nTry again.")
    );
    assert!(!format!("{o:?}").contains(&o.token));
    assert!(!format!("{project:?}").contains("3, 3"));
    for bytes in [
        b"JUNK".as_slice(),
        b"GET /relay-more HTTP/1.1\r\n\r\n",
        &[b'A'; 4096],
    ] {
        assert!(exchange(s.addr, bytes).starts_with(b"HTTP/1.1 404"));
    }
    let malformed = exchange(
        s.addr,
        b"GET /.well-known/moss HTTP/1.1\r\nAuthorization: Moss key secret\r\n\r\n",
    );
    assert!(malformed.starts_with(b"HTTP/1.1 400"));
    assert!(!String::from_utf8_lossy(&malformed).contains("secret"));
}

#[test]
fn relay_only_and_restart() {
    let mut s = Setup::start();
    let dialer = NetworkClient::relay_only(s.options());
    let old = offer(s.addr);
    let mut link = s.connect(&dialer);
    assert_eq!(link.route(), Route::Entrance);
    ping(&mut link);
    drop(s.door);
    let listener = TcpListener::bind(s.addr).unwrap();
    s.door = NetworkServer::start(options(listener, s.echo.addr)).unwrap();
    assert_ne!(old.token, offer(s.addr).token);
    let mut fresh = s.connect(&dialer);
    ping(&mut fresh);
    assert_eq!(fresh.route(), Route::Entrance);
}

#[test]
fn cut_entrance_and_half_close() {
    let s = Setup::start();
    let dialer = NetworkClient::new(s.options());
    let mut link = s.connect(&dialer);
    direct(&link);
    drop(s.entrance);
    ping(&mut link);
    link.stream.write_all(b"tail").unwrap();
    link.stream.shutdown(Shutdown::Write).unwrap();
    let mut reply = vec![];
    link.stream.read_to_end(&mut reply).unwrap();
    assert_eq!(reply, b"tail");
    assert_eq!(link.route(), Route::Direct);
}

fn transfer(s: &Setup, dialer: NetworkClient, route: Route, mb: usize) -> bool {
    let bulk = s.connect(&dialer);
    if route == Route::Direct {
        direct(&bulk);
    }
    let mut small = s.connect(&dialer.clone());
    assert_eq!(small.session(), bulk.session());
    assert_eq!(small.route(), route);
    let mut idle: Vec<_> = (0..21).map(|_| ping(&mut small)).collect();
    idle.sort();
    let start = Instant::now();
    let mut latencies = vec![];
    thread::scope(|scope| {
        let mut tx = bulk.stream.try_clone().unwrap();
        let mut rx = bulk.stream.try_clone().unwrap();
        // Sample at fixed byte offsets so both paths get the same workload.
        let (progress, megabytes) = mpsc::sync_channel(1);
        let sender = scope.spawn(move || {
            let mut data = [0; 50_000];
            for i in 0..mb * 20 {
                data.fill(i as u8);
                tx.write_all(&data).unwrap();
                if i % 20 == 10 {
                    progress.send(()).unwrap();
                }
            }
            tx.shutdown(Shutdown::Write).unwrap();
        });
        let reader = scope.spawn(move || {
            let mut data = [0; 50_000];
            for i in 0..mb * 20 {
                rx.read_exact(&mut data).unwrap();
                assert!(data.iter().all(|b| *b == i as u8));
            }
            assert_eq!(rx.read(&mut data).unwrap(), 0);
        });
        for _ in 0..mb {
            megabytes.recv_timeout(LIMIT).unwrap();
            latencies.push(ping(&mut small));
        }
        sender.join().unwrap();
        reader.join().unwrap();
    });
    let rate = 8.0 * mb as f64 / start.elapsed().as_secs_f64();
    assert_eq!(latencies.len(), mb);
    latencies.sort();
    let (median, worst) = (latencies[latencies.len() / 2], latencies.last().unwrap());
    eprintln!(
        "{route:?} {mb} MB {rate:.1} Mbit/s each way. Idle {:?}, loaded median {:?}, worst {worst:?} over {} pings",
        idle[10],
        median,
        latencies.len()
    );
    assert_eq!(bulk.route(), route);
    // A busy machine can delay a single ping. Waiting behind the bulk data
    // would delay them all.
    median < Duration::from_millis(50)
}

fn another(link: &Link) -> Link {
    let other = link.open(Instant::now() + LIMIT).unwrap();
    other.stream.set_read_timeout(Some(LIMIT)).unwrap();
    other.stream.set_write_timeout(Some(LIMIT)).unwrap();
    other
}

#[test]
fn a_second_stream_needs_no_offer_and_outlives_the_first() {
    let s = Setup::start();
    for dialer in [
        NetworkClient::relay_only(s.options()),
        NetworkClient::new(s.options()),
    ] {
        let mut first = s.connect(&dialer);
        let mut second = another(&first);
        assert_eq!(second.session(), first.session());
        ping(&mut second);
        ping(&mut first);
        drop(first);
        ping(&mut second);
        let mut third = another(&second);
        drop(second);
        ping(&mut third);
    }
    let first = s.connect(&NetworkClient::new(s.options()));
    direct(&first);
    drop(s.entrance);
    let mut second = another(&first);
    ping(&mut second);
    assert_eq!(second.route(), Route::Direct);
}

#[test]
fn a_second_stream_never_dials_again() {
    timing::check(second_stream_deadlines);
}

fn second_stream_deadlines() -> bool {
    let s = Setup::start();
    let dialer = NetworkClient::new(s.options());
    let first = s.connect(&dialer);
    // The server takes 16 streams. The caller cannot wait longer than it wants to.
    let others: Vec<_> = (1..16).map(|_| another(&first)).collect();
    let start = Instant::now();
    let error = first
        .open(start + Duration::from_millis(300))
        .err()
        .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    if start.elapsed() >= Duration::from_secs(1) {
        return false;
    }
    drop(others);
    ping(&mut another(&first));

    first.close_session();
    let start = Instant::now();
    assert!(first.open(start + LIMIT).is_err());
    if start.elapsed() >= Duration::from_secs(1) {
        return false;
    }
    // Others still get a new connection.
    ping(&mut s.connect(&dialer));
    true
}

#[test]
fn small_messages_do_not_wait_for_the_first_stream() {
    timing::check(ping_during_transfer);
}

fn ping_during_transfer() -> bool {
    let s = Setup::start();
    let dialer = NetworkClient::new(s.options());
    let bulk = s.connect(&dialer);
    direct(&bulk);
    let mut small = another(&bulk);
    let mut waited = Vec::new();
    thread::scope(|scope| {
        let mut tx = bulk.stream.try_clone().unwrap();
        let mut rx = bulk.stream.try_clone().unwrap();
        let (progress, megabytes) = mpsc::sync_channel(1);
        let sender = scope.spawn(move || {
            for i in 0..1000 {
                tx.write_all(&[7; 50_000]).unwrap();
                if i % 20 == 10 {
                    progress.send(()).unwrap();
                }
            }
            tx.shutdown(Shutdown::Write).unwrap();
        });
        let reader = scope.spawn(move || io::copy(&mut rx, &mut io::sink()).unwrap());
        for _ in 0..50 {
            megabytes.recv_timeout(LIMIT).unwrap();
            waited.push(ping(&mut small));
        }
        sender.join().unwrap();
        assert_eq!(reader.join().unwrap(), 50_000_000);
    });
    waited.sort();
    waited[waited.len() / 2] < Duration::from_millis(50)
}

#[test]
fn throughput_and_latency() {
    // Measure the two paths separately on the same server.
    let s = Setup::start();
    timing::check(|| {
        transfer(
            &s,
            NetworkClient::relay_only(s.options()),
            Route::Entrance,
            100,
        )
    });
    timing::check(|| transfer(&s, NetworkClient::new(s.options()), Route::Direct, 100));
}

#[test]
fn concurrent_open_and_drop() {
    let s = Setup::start();
    let dialer = NetworkClient::new(s.options());
    let mut first = s.connect(&dialer);
    direct(&first);
    thread::scope(|scope| {
        for _ in 0..12 {
            scope.spawn(|| {
                let mut link = s.connect(&dialer);
                assert_eq!(link.session(), first.session());
                ping(&mut link);
            });
        }
    });
    ping(&mut first);
}

#[test]
fn wrong_token_and_deadline() {
    let s = Setup::start();
    let dialer = NetworkClient::relay_only(s.options());
    let mut bad = offer(s.addr);
    bad.token = "af".repeat(32);
    let start = Instant::now();
    let err = dialer
        .connect(NAME, 8443, &bad, start + Duration::from_secs(1))
        .err()
        .unwrap();
    assert!(!err.to_string().contains(&bad.token));
    assert!(start.elapsed() < Duration::from_secs(2));
    ping(&mut s.connect(&dialer));
}

#[test]
fn slow_and_oversized_headers_do_not_block_the_listener() {
    let s = Setup::start();
    let mut slow = tcp(s.addr);
    slow.set_read_timeout(Some(LIMIT)).unwrap();
    let started = Instant::now();
    slow.write_all(b"MOS").unwrap();
    let mut long = b"GET /.well-known/moss HTTP/1.1\r\nX: ".to_vec();
    long.resize(4096, b'a');
    assert!(exchange(s.addr, &long).starts_with(b"HTTP/1.1 404"));
    assert!(matches!(welcome(s.addr, None), Welcome::Hello));
    assert_eq!(slow.read(&mut [0]).unwrap(), 0);
    assert!(started.elapsed() >= Duration::from_secs(9));
}

#[test]
fn a_closed_cached_session_is_replaced_before_sending_data() {
    let s = Setup::start();
    let dialer = NetworkClient::new(s.options());
    let old = s.connect(&dialer);
    old.close_session();
    let mut fresh = s.connect(&dialer);
    assert_ne!(old.session(), fresh.session());
    ping(&mut fresh);
}

#[test]
fn blocked_stream_open_is_retried_on_a_fresh_connection() {
    let s = Setup::start();
    let dialer = NetworkClient::new(s.options());
    // Exhaust the peer's stream credit. This stalls open_bi just like
    // a suspended peer, without depending on TCP retransmit timing.
    let mut links: Vec<_> = (0..16).map(|_| s.connect(&dialer)).collect();
    let first = links[0].session();
    assert!(links.iter().all(|link| link.session() == first));
    let start = Instant::now();
    let mut next = s.connect(&dialer);
    assert_ne!(next.session(), first);
    assert!((Duration::from_millis(1900)..Duration::from_secs(4)).contains(&start.elapsed()));
    ping(&mut next);
    ping(&mut links[0]);
}

#[test]
fn server_failure_and_recovery() {
    let s = Setup::start();
    let dialer = NetworkClient::new(s.options());
    let addr = s.echo.addr;
    drop(s.echo);
    let error = dialer
        .connect(NAME, 8443, &offer(s.addr), Instant::now() + LIMIT)
        .err()
        .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
    let server = TcpListener::bind(addr).unwrap();
    let o = offer(s.addr);
    let link = dialer
        .connect(NAME, 8443, &o, Instant::now() + LIMIT)
        .unwrap();
    let mut socket = accept(&server);
    socket.set_read_timeout(Some(LIMIT)).unwrap();
    drop(link);
    assert_eq!(socket.read(&mut [0]).unwrap(), 0);
}

#[test]
fn refuses_non_loopback_server_and_untrusted_root() {
    let bad = options(listener(), "0.0.0.0:1".parse().unwrap());
    assert_eq!(
        NetworkServer::start(bad).err().unwrap().kind(),
        io::ErrorKind::InvalidInput
    );
    let s = Setup::start();
    let mut opts = s.options();
    opts.extra_root_pem = None;
    let dialer = NetworkClient::new(opts);
    assert!(
        dialer
            .connect(NAME, 8443, &offer(s.addr), Instant::now() + LIMIT)
            .is_err()
    );
}

#[test]
fn fetch_offer_over_tls() {
    use rustls_pki_types::{CertificateDer, pem::PemObject};
    let s = Setup::start();
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(support::certificate()).unwrap())
        .unwrap();
    let config = rustls::ClientConfig::builder_with_provider(iroh_relay::tls::default_provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let client = rustls::ClientConnection::new(config.into(), NAME.try_into().unwrap()).unwrap();
    let mut tls = rustls::StreamOwned::new(client, tcp(s.entrance.addr));
    tls.write_all(&request(Some(&KEY), NAME)).unwrap();
    let mut reply = vec![];
    tls.read_to_end(&mut reply).unwrap();
    let Welcome::Offer(remote) = response(&reply).unwrap() else {
        panic!()
    };
    let local = offer(s.addr);
    assert_eq!(remote.endpoint, local.endpoint);
    assert_eq!(remote.token, local.token);
}

#[test]
fn server_half_close_keeps_the_upload_open() {
    let server = listener();
    let listener = listener();
    let addr = listener.local_addr().unwrap();
    let _door = NetworkServer::start(options(listener, server.local_addr().unwrap())).unwrap();
    let entrance = Entrance::start(addr);
    let dialer = NetworkClient::new(NetworkClientOptions {
        lookup: Lookup::None,
        resolve: Some((NAME.into(), entrance.addr)),
        extra_root_pem: Some(support::certificate().to_vec()),
    });
    let mut link = dialer
        .connect(NAME, 8443, &offer(addr), Instant::now() + LIMIT)
        .unwrap();
    let mut backend = accept(&server);
    backend.set_read_timeout(Some(LIMIT)).unwrap();
    link.stream.set_read_timeout(Some(LIMIT)).unwrap();
    backend.shutdown(Shutdown::Write).unwrap();
    assert_eq!(link.stream.read(&mut [0]).unwrap(), 0);
    link.stream.write_all(b"after EOF").unwrap();
    link.stream.shutdown(Shutdown::Write).unwrap();
    let mut data = Vec::new();
    backend.read_to_end(&mut data).unwrap();
    assert_eq!(data, b"after EOF");
}

#[test]
fn probes_close_and_relay_needs_one_bearer_before_upgrade() {
    let setup = Setup::start();
    let token = offer(setup.addr).token;
    for (path, header, status) in [
        ("ping", "", "200"),
        ("generate_204", "X-Iroh-Challenge: ts_local\r\n", "204"),
        ("relay", "", "403"),
        ("relay", "Authorization: Bearer wrong\r\n", "403"),
        (
            "relay",
            &format!("Authorization: Bearer {token}\r\nAuthorization: Bearer {token}\r\n"),
            "403",
        ),
    ] {
        let mut socket = tcp(setup.addr);
        socket.set_read_timeout(Some(LIMIT)).unwrap();
        write!(
            socket,
            "GET /{path} HTTP/1.1\r\nHost: local\r\n{header}\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        socket.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with(&format!("HTTP/1.1 {status}")));
        if path == "generate_204" {
            assert!(answer.contains("X-Iroh-Response: response ts_local\r\n"));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn blocked_write_expires_even_before_eof_but_partial_writes_renew_it() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    let (mut from, reader) = duplex(16);
    let (writer, mut to) = duplex(1);
    from.write_all(b"abcd").await.unwrap();
    let copy =
        tokio::spawn(
            async move { crate::copy_half(reader, writer, &tokio::sync::Notify::new()).await },
        );
    for byte in b"ab" {
        tokio::time::sleep(Duration::from_secs(7)).await;
        assert_eq!(to.read_u8().await.unwrap(), *byte);
    }
    tokio::time::sleep(Duration::from_secs(11)).await;
    assert!(copy.is_finished());
    assert_eq!(
        copy.await.unwrap().unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
}

#[tokio::test]
async fn raw_half_close_drains_while_progress_continues_then_releases_the_handler() {
    tokio::time::timeout(LIMIT, drain_half_closed_stream())
        .await
        .unwrap();
}

async fn drain_half_closed_stream() {
    use crate::http_handshake::{Checks, Onward};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        time::{advance, pause, resume, timeout},
    };
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut peer = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let entrance = crate::http_handshake::Entrance {
        legacy: Some(Onward::new(server.local_addr().unwrap(), 1)),
        relay: Onward::new(server.local_addr().unwrap(), 0),
        checks: Checks::new(std::sync::Arc::new(|_| unreachable!())),
        offer: Offer {
            endpoint: [0; 32],
            token: String::new(),
        },
    };
    let socket = timeout(LIMIT, listener.accept()).await.unwrap().unwrap().0;
    let greeting = crate::server::greetings::Greetings::default().enter();
    let job = tokio::spawn(async move { entrance.handle(socket, greeting).await });
    peer.write_all(b"MOSS").await.unwrap();
    let mut backend = timeout(LIMIT, server.accept()).await.unwrap().unwrap().0;
    backend.read_exact(&mut [0; 4]).await.unwrap();
    backend.shutdown().await.unwrap();
    assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
    for _ in 0..2 {
        pause();
        advance(Duration::from_secs(7)).await;
        resume();
        peer.write_all(b"x").await.unwrap();
        assert_eq!(backend.read_u8().await.unwrap(), b'x');
    }
    pause();
    advance(Duration::from_secs(11)).await;
    resume();
    let error = after_advance(job).await.unwrap().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert_eq!(backend.read(&mut [0]).await.unwrap(), 0);
}
