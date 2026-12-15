use super::*;
use iroh::{RelayMap, Watcher};
use tokio::time::{advance, pause, resume};

async fn relay() -> (Server, RelayConfig) {
    let mut config = ServerConfig::default();
    config.relay = Some(HttpRelay::new((Ipv4Addr::LOCALHOST, 0)));
    let server = Server::spawn(config).await.unwrap();
    let url = format!("http://{}", server.http_addr().unwrap())
        .parse()
        .unwrap();
    (server, RelayConfig::new(url, None))
}

// Advance iroh's actual inactive timer, leaving time for real loopback I/O.
async fn advance_seconds(seconds: usize) {
    for _ in 0..seconds {
        pause();
        advance(Duration::from_secs(1)).await;
        resume();
        sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn still_reachable_with_home_elsewhere() {
    let (_home, elsewhere) = relay().await;
    let (local, own) = relay().await;
    let options = DialOptions {
        lookup: Lookup::None,
        ..Default::default()
    };
    let map = RelayMap::from(elsewhere.clone());
    let door = endpoint(SecretKey::generate(), map, &options, true, true)
        .await
        .unwrap();
    timeout(TEN, door.online()).await.unwrap();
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
    timeout(TEN, async {
        while started.try_recv().is_err() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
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
    let (conn, peer) = timeout(TEN, async {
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
        timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
}
