//! Who gets in at the entrance while strangers keep it busy.

use super::*;
use tokio::io::AsyncWriteExt;

const LIMIT: Duration = Duration::from_secs(60);
const TOKEN: [u8; 32] = [2; 32];

/// An entrance with so many places for relayed connections. What it forwards arrives at the
/// second listener.
async fn entrance(relayed: usize) -> (SocketAddr, TcpListener) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let entrance = Entrance {
        legacy: Some(Onward::new(relay.local_addr().unwrap(), 1)),
        relay: Onward::new(relay.local_addr().unwrap(), relayed),
        check: Arc::new(|_| Ok(())),
        offer: Offer {
            endpoint: [1; 32],
            token: hex(&TOKEN),
        },
    };
    // Each test has a runtime of its own, which ends with it.
    tokio::spawn(accept_tcp(listener, Arc::new(entrance)));
    (address, relay)
}

async fn connect(address: SocketAddr) -> TcpStream {
    let socket = timeout(LIMIT, TcpStream::connect(address)).await;
    socket.unwrap().unwrap()
}

async fn ask(address: SocketAddr, request: &str) -> String {
    let mut socket = connect(address).await;
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut reply = String::new();
    let read = timeout(LIMIT, socket.read_to_string(&mut reply)).await;
    read.unwrap().unwrap();
    reply
}

const PING: &str = "GET /ping HTTP/1.1\r\n\r\n";

fn relay_request() -> String {
    let token = hex(&TOKEN);
    format!("GET /relay HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\r\n")
}

/// A connection through the relay, and its other end.
async fn relayed(address: SocketAddr, relay: &TcpListener, first: &[u8]) -> (TcpStream, TcpStream) {
    let mut socket = connect(address).await;
    socket.write_all(first).await.unwrap();
    let mut behind = timeout(LIMIT, relay.accept()).await.unwrap().unwrap().0;
    behind.read_exact(&mut vec![0; first.len()]).await.unwrap();
    (socket, behind)
}

/// Both of them still hear each other.
async fn check([a, b]: [&mut TcpStream; 2]) {
    a.write_all(b"one").await.unwrap();
    b.write_all(b"two").await.unwrap();
    let mut heard = [[0; 3]; 2];
    timeout(LIMIT, a.read_exact(&mut heard[0]))
        .await
        .unwrap()
        .unwrap();
    timeout(LIMIT, b.read_exact(&mut heard[1]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(heard, [*b"two", *b"one"]);
}

#[tokio::test]
async fn silent_strangers_do_not_shut_the_entrance() {
    let (address, relay) = entrance(1).await;
    let (mut anna, mut there) = relayed(address, &relay, relay_request().as_bytes()).await;
    let (mut old, mut behind) = relayed(address, &relay, b"MOSS").await;
    let start = Instant::now();
    let mut silent = Vec::new();
    for n in 0..256 {
        let mut stranger = connect(address).await;
        // Half of them begin to say something.
        if n % 2 == 0 {
            stranger.write_all(b"GE").await.unwrap();
        }
        silent.push(stranger);
    }
    assert!(ask(address, PING).await.starts_with("HTTP/1.1 200 OK"));
    // After that time the first stranger is sent away in any case.
    assert!(start.elapsed() < TEN, "waited {:?}", start.elapsed());
    // Whoever is connected already stays so.
    check([&mut anna, &mut there]).await;
    check([&mut old, &mut behind]).await;
}

#[tokio::test]
async fn relayed_connections_take_no_place_from_who_has_just_come() {
    let (address, relay) = entrance(Greetings::MOST + 1).await;
    let mut connections = Vec::new();
    for _ in 0..=Greetings::MOST {
        connections.push(relayed(address, &relay, relay_request().as_bytes()).await);
    }
    assert!(ask(address, PING).await.starts_with("HTTP/1.1 200 OK"));
    // Only the next relayed one gets no place, until another one ends.
    let refused = ask(address, &relay_request()).await;
    assert!(refused.starts_with("HTTP/1.1 503"), "{refused}");
    for (here, there) in &mut connections {
        check([here, there]).await;
    }
    connections.pop();
    let start = Instant::now();
    loop {
        let mut again = connect(address).await;
        again.write_all(relay_request().as_bytes()).await.unwrap();
        let accepted = timeout(Duration::from_millis(100), relay.accept()).await;
        if let Ok(there) = accepted {
            check([&mut again, &mut after_request(there.unwrap().0).await]).await;
            break;
        }
        assert!(start.elapsed() < LIMIT, "its place is still taken");
    }
}

async fn after_request(mut socket: TcpStream) -> TcpStream {
    let request = &mut vec![0; relay_request().len()];
    socket.read_exact(request).await.unwrap();
    socket
}

/// Somebody who has asked can wait for the disk of the server. That is no silence.
#[test]
fn whoever_has_asked_goes_after_all_who_are_silent() {
    let greetings = Greetings::default();
    let mut people: Vec<_> = (0..Greetings::MOST).map(|_| greetings.enter()).collect();
    people[0].has_asked();
    people[2].has_asked();
    let is_away = |greeting: &greetings::Greeting| {
        use std::{future::Future, pin::pin, task::Context};
        let mut context = Context::from_waker(std::task::Waker::noop());
        pin!(greeting.sent_away.notified())
            .poll(&mut context)
            .is_ready()
    };
    let mut later = vec![greetings.enter()];
    assert_eq!(people.iter().position(is_away), Some(1));
    // One ends, and nobody has to go for the next.
    people.pop();
    later.push(greetings.enter());
    assert!(!people.iter().chain(&later).any(is_away));
    people
        .iter()
        .chain(&later)
        .for_each(greetings::Greeting::has_asked);
    let _last = greetings.enter();
    assert!(is_away(&people[0]));
}
