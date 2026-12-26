//! Test relay discovery, access and idle connections.

use super::*;
use crate::connection_tests::after_advance;
use iroh::{RelayMap, Watcher};
use tokio::time::{advance, pause, resume};

const LIMIT: Duration = Duration::from_secs(60);

async fn relay() -> (Server, RelayConfig) {
    let mut config = ServerConfig::default();
    config.relay = Some(HttpRelay::new((Ipv4Addr::LOCALHOST, 0)));
    let server = Server::spawn(config).await.unwrap();
    let url = format!("http://{}", server.http_addr().unwrap())
        .parse()
        .unwrap();
    (server, RelayConfig::new(url, None))
}

// Advance iroh's actual timers. Other tests may fill the loopback network meanwhile,
// so each simulated second lasts for a number of real round trips. After a fixed time
// iroh's deadlines could pass before its packets had arrived.
async fn advance_seconds(seconds: usize) {
    use tokio::io::AsyncWriteExt;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut near = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let mut far = listener.accept().await.unwrap().0;
    for _ in 0..seconds {
        pause();
        advance(Duration::from_secs(1)).await;
        resume();
        sleep(Duration::from_millis(5)).await;
        for _ in 0..20 {
            near.write_u8(1).await.unwrap();
            far.read_u8().await.unwrap();
            far.write_u8(1).await.unwrap();
            near.read_u8().await.unwrap();
            // Data that is there already is read without a pause. The other tasks need their turn too.
            tokio::task::yield_now().await;
        }
    }
}

#[tokio::test]
async fn still_reachable_with_home_elsewhere() {
    let (_home, elsewhere) = relay().await;
    let (local, own) = relay().await;
    let options = NetworkClientOptions {
        lookup: Lookup::None,
        ..Default::default()
    };
    let map = RelayMap::from(elsewhere.clone());
    let door = endpoint(SecretKey::generate(), map, &options, true, true)
        .await
        .unwrap();
    timeout(LIMIT, door.online()).await.unwrap();
    // Only the other relay is eligible for home. The health check dials the local relay explicitly.
    let check_home = || {
        let homes = door.home_relay_status().get();
        assert!(
            homes
                .iter()
                .any(|h| h.is_connected() && h.url() == &elsewhere.url),
            "{homes:?}"
        );
        assert!(!homes.iter().any(|h| h.url() == &own.url));
    };
    check_home();
    let probe = endpoint(
        SecretKey::generate(),
        own.clone().into(),
        &options,
        false,
        true,
    )
    .await
    .unwrap();
    let target = EndpointAddr::new(probe.id()).with_relay_url(own.url.clone());
    let (ready, started) = mpsc::sync_channel(1);
    let ep = door.clone();
    let task = tokio::spawn(async move { health(&ep, &probe, target, ready).await });
    tokio::task::spawn_blocking(move || started.recv_timeout(Duration::from_secs(60)))
        .await
        .unwrap()
        .expect("the first health check failed");
    let stats = local.metrics().server.clone();
    let before = stats.send_packets_recv.get();
    advance_seconds(75).await;
    check_home();
    assert!(!task.is_finished());
    assert!(stats.send_packets_recv.get() >= before + 12);
    assert_eq!(stats.disconnects.get(), 0);

    let accepts = stats.accepts.get();
    assert!(
        local
            .relay_service()
            .unwrap()
            .clients()
            .disconnect(door.id(), None)
    );
    advance_seconds(25).await;
    assert!(stats.accepts.get() > accepts);
    check_home();

    let client = endpoint(
        SecretKey::generate(),
        own.clone().into(),
        &options,
        false,
        false,
    )
    .await
    .unwrap();
    let addr = EndpointAddr::new(door.id()).with_relay_url(own.url);
    let (conn, peer) = timeout(LIMIT, async {
        tokio::join!(client.connect(addr, ALPN), async {
            door.accept().await.unwrap().await.unwrap()
        })
    })
    .await
    .unwrap();
    let conn = conn.unwrap();
    assert_eq!(peer.remote_id(), client.id());
    assert!(!crate::direct(&conn));
    local.relay_service().unwrap().shutdown().await;
    local.shutdown().await.unwrap();
    advance_seconds(65).await;
    assert_eq!(
        after_advance(task).await.unwrap().unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
}

#[tokio::test]
async fn discovery_survives_a_new_report_without_a_public_websocket() {
    use crate::test_relay::{NAME, certificate, server_config};
    use iroh_relay::{
        RelayQuicConfig,
        client::{ClientBuilder, ConnectError},
        server::QuicConfig,
    };
    let mut config = ServerConfig::default();
    let mut quic = QuicConfig::new((Ipv4Addr::LOCALHOST, 0));
    quic.server_config = Some((*server_config()).clone());
    config.quic = Some(quic);
    let public = Server::spawn(config).await.unwrap();
    let addr = public.quic_addr().unwrap();
    let relay = RelayConfig::new(
        format!("https://{NAME}").parse().unwrap(),
        Some(RelayQuicConfig::new(addr.port())),
    );
    let map = crate::discovery_only(relay.into());
    let url = map.urls::<Vec<_>>().pop().unwrap();
    // Multiple saved servers must not push discovery out of the first five.
    for port in 1..=5 {
        let private = RelayConfig::new(format!("https://{NAME}:{port}").parse().unwrap(), None);
        map.insert(private.url.clone(), private.into());
    }
    assert_eq!(map.urls::<Vec<_>>()[0], url);
    let opts = NetworkClientOptions {
        lookup: Lookup::Iroh,
        resolve: Some((NAME.into(), addr)),
        extra_root_pem: Some(certificate().to_vec()),
    };
    let ep = endpoint(SecretKey::generate(), map, &opts, true, true)
        .await
        .unwrap();
    let client = ClientBuilder::new(
        url.clone(),
        SecretKey::generate(),
        ep.dns_resolver().unwrap().clone(),
    )
    .tls_client_config(ep.tls_config().clone());
    assert!(matches!(
        client.connect().await,
        Err(ConnectError::InvalidWebsocketUrl { .. })
    ));
    timeout(LIMIT, async {
        while !ep
            .home_relay_status()
            .get()
            .iter()
            .any(|h| h.url() == &url && h.last_error().is_some())
        {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let stats = public.metrics().server.clone();
    // The client can know its address before the server has counted it.
    timeout(LIMIT, async {
        while stats.qad_connections.get() == 0 {
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    let before = stats.qad_connections.get();
    ep.network_change().await;
    // A full report discards the old address connections and probes again.
    advance_seconds(345).await;
    assert!(stats.qad_connections.get() > before);
    assert!(
        ep.home_relay_status()
            .get()
            .iter()
            .all(|h| !h.is_connected())
    );
}

async fn local_pair() -> (Endpoint, Endpoint, EndpointAddr, TcpListener) {
    let opts = NetworkClientOptions {
        lookup: Lookup::None,
        ..Default::default()
    };
    let door = endpoint(SecretKey::generate(), RelayMap::empty(), &opts, true, true)
        .await
        .unwrap();
    let peer = endpoint(SecretKey::generate(), RelayMap::empty(), &opts, true, false)
        .await
        .unwrap();
    let addr = EndpointAddr::new(door.id()).with_ip_addr(door.bound_sockets()[0]);
    let backend = TcpListener::bind("127.0.0.1:0").await.unwrap();
    (door, peer, addr, backend)
}

#[tokio::test]
async fn idle_quic_after_a_refusal_and_a_half_closed_stream() {
    let (door, peer, addr, backend) = local_pair().await;
    let server = backend.local_addr().unwrap();
    let (conn, incoming) = timeout(LIMIT, async {
        tokio::join!(peer.connect(addr, ALPN), async {
            door.accept().await.unwrap().await.unwrap()
        })
    })
    .await
    .unwrap();
    let conn = conn.unwrap();
    let accept = tokio::spawn(serve_streams(incoming, server));
    let (mut tx, mut rx) = conn.open_bi().await.unwrap();
    tx.write_all(&[1]).await.unwrap();
    let mut tcp = timeout(LIMIT, backend.accept()).await.unwrap().unwrap().0;
    assert_eq!(rx.read_u8().await.unwrap(), 1);
    use tokio::io::AsyncWriteExt;
    tcp.shutdown().await.unwrap();
    assert_eq!(rx.read(&mut [0]).await.unwrap(), None);
    advance_seconds(12).await;
    assert_eq!(after_advance(tcp.read(&mut [0])).await.unwrap(), 0);
    drop(backend);
    let (mut tx, mut rx) = conn.open_bi().await.unwrap();
    tx.write_all(&[1]).await.unwrap();
    assert_eq!(rx.read_u8().await.unwrap(), 0);
    advance_seconds(45).await;
    assert!(conn.close_reason().is_none());
    advance_seconds(18).await;
    after_advance(accept).await.unwrap();
    after_advance(conn.closed()).await;
}

#[tokio::test]
async fn knowing_the_udp_address_does_not_admit_a_peer() {
    let (door, peer, addr, backend) = local_pair().await;
    let server = backend.local_addr().unwrap();
    let access = Arc::new(AccessList {
        own: [door.id(); 2],
        token: "secret".into(),
        admitted: Mutex::default(),
    });
    let accept = tokio::spawn(async move { accept_quic(&door, server, access).await });
    timeout(LIMIT, async {
        if let Ok(conn) = peer.connect(addr, ALPN).await {
            conn.closed().await;
        }
    })
    .await
    .unwrap();
    accept.abort();
}
