//! Exercise direct sharing connections.

use super::*;
use moss_sharing_network::{
    Auth, Lookup, NetworkServer, NetworkServerOptions,
    test_relay::{Entrance, NAME, certificate},
};

fn connect_to(entrance: &Entrance, person: u8) -> ClientConfig {
    ClientConfig {
        address: format!("{NAME}:{}", entrance.addr.port()).parse().unwrap(),
        tls: TlsOptions {
            resolve: Some((NAME.into(), entrance.addr)),
            extra_root_pem: Some(certificate().to_vec()),
        },
        ..config(entrance.addr, person)
    }
}

fn connected(mut guest: Guest, path: Route) -> Guest {
    guest.wait(|e| matches!(e, Event::Connected));
    guest.until(|g| g.client.route() == Some(path));
    guest
}

fn transfer(guest: &mut Guest, done: impl Fn(&Event) -> bool) {
    let until = Instant::now() + Duration::from_secs(40);
    loop {
        guest.collect();
        for event in &guest.events {
            assert!(
                !matches!(
                    event,
                    Event::FileError { .. } | Event::Disconnected { .. } | Event::Refused { .. }
                ),
                "{event:?}"
            );
            if done(event) {
                return;
            }
        }
        assert!(Instant::now() < until, "transfer stalled");
        thread::sleep(Duration::from_millis(5));
    }
}

fn sharing(route: Route) {
    let temp = Temp::new();
    let folder = temp.0.join("songs");
    let start =
        |addr| Server::start_with_limits(&folder, addr, Some(SERVER_KEY), u64::MAX, 0).unwrap();
    let server = start("127.0.0.1:0".parse::<SocketAddr>().unwrap());
    let addr = server.address();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let listener_addr = listener.local_addr().unwrap();
    let entrance = Entrance::start(listener_addr);
    let checks = Arc::new(AtomicUsize::new(0));
    let count = checks.clone();
    let options = NetworkServerOptions {
        server: addr,
        listener,
        key: [6; 32],
        lookup: Lookup::None,
        check: Box::new(move |auth| {
            count.fetch_add(1, Ordering::SeqCst);
            Server::check_access(addr, auth)
        }),
    };
    let _door = match route {
        Route::Direct => NetworkServer::start(options),
        Route::Entrance => NetworkServer::relay_only(options),
    }
    .unwrap();
    let mut creator = connect_to(&entrance, 1);
    creator.key = Some(SERVER_KEY);
    let tls = creator.tls.clone();
    let link = ServerLink {
        address: creator.address.clone(),
        key: SERVER_KEY,
    };
    check_server(&link.address, &tls).unwrap();
    assert_eq!(checks.load(Ordering::SeqCst), 0);
    let wrong = check_key(&link.address, &[1; 32], &tls).unwrap_err();
    assert!(wrong.to_string().contains("server key"));
    check_key(&link.address, &SERVER_KEY, &tls).unwrap();
    let mut owner = connected(Guest::with(Client::create(creator)), route);
    owner.client.set_listed(Some("Track".into())).unwrap();
    owner.wait(|e| matches!(e,Event::Listed(Some(n)) if n == "Track"));
    let list = list_sessions(&link, &tls).unwrap();
    assert_eq!(list[0].name, "Track");
    let mut invite = Invite {
        address: link.address.clone(),
        project: list[0].project,
        secret: list[0].secret,
    };
    invite.check(&tls).unwrap();
    invite.secret = [0; 32];
    assert_eq!(
        invite.check(&tls).unwrap_err().to_string(),
        wire::BAD_INVITE
    );
    // Relay-only must reject the old way, even though both have the same
    // route label. Otherwise a failed QUIC dial could pass this whole test.
    if route == Route::Entrance {
        let mut socket = TcpStream::connect(listener_addr).unwrap();
        socket.write_all(wire::PREFACE).unwrap();
        let mut reply = [0; 4];
        wire::read_exact(&socket, &mut reply, Instant::now() + LIMIT).unwrap();
        assert_eq!(&reply, b"HTTP");
    } else {
        // Frozen 0.2.2 bytes, with no HTTP exchange.
        use wire::TimedWrite;
        let until = Instant::now() + LIMIT;
        let socket = connection::Connection::tls(
            TcpStream::connect(entrance.addr).unwrap(),
            NAME,
            &tls,
            until,
        )
        .unwrap();
        let mut socket = socket.as_ref();
        socket.write_all_until(b"MOSS\0\x02", until).unwrap();
        assert_eq!(wire::read::<u8>(socket, 64, until).unwrap(), 15);
        let hello: OldHello = (
            [1; 16],
            [2; 32],
            ([8; 16], "Old".into(), 2, vec![]),
            0,
            false,
            None,
        );
        wire::write(socket, &hello).unwrap();
        assert_eq!(wire::read::<u8>(socket, 64, until).unwrap(), 0);
    }
    let config = connect_to(&entrance, 2);
    let now = Instant::now();
    let mut member = Guest::new(config);
    member.wait(|e| matches!(e, Event::Connected));
    eprintln!("{route:?} join {:?}", now.elapsed());
    member.until(|g| g.client.route() == Some(route));
    assert_eq!(checks.load(Ordering::SeqCst), 7);
    drop(server);
    for guest in [&mut owner, &mut member] {
        guest.wait(|e| matches!(e, Event::Disconnected { .. }));
        assert_eq!(guest.client.route(), None);
    }
    owner.client.send(change(6)).unwrap();
    let _server = start(addr);
    let mut owner = connected(owner, route);
    let mut member = connected(member, route);
    assert!(checks.load(Ordering::SeqCst) >= 9);
    if route == Route::Direct {
        drop(entrance);
    }
    member.history(1);
    assert_eq!(member.changes, [(1, change(6))]);
    owner.client.send(change(7)).unwrap();
    member.history(2);
    let source = temp.0.join("recording");
    let data: Vec<_> = (0..50_000_000u32).map(|i| (i / 13) as u8).collect();
    fs::write(&source, &data).unwrap();
    let hash: Hash = Sha256::digest(&data).into();
    owner.client.upload(hash, &source);
    transfer(&mut owner, |e| *e == Event::Uploaded { hash });
    member.client.download(hash, temp.0.join("download"));
    transfer(
        &mut member,
        |e| matches!(e, Event::FileReady { path, .. } if fs::read(path).unwrap() == data),
    );
    assert_eq!(owner.client.route(), Some(route));
    assert_eq!(member.client.route(), Some(route));
}

#[test]
fn direct_without_the_entrance() {
    sharing(Route::Direct);
}

#[test]
fn relay_only() {
    sharing(Route::Entrance);
}

/// Two people talk while one of them uploads a recording.
fn call_beside_an_upload(route: Route) {
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let entrance = Entrance::start(listener.local_addr().unwrap());
    let checks = Arc::new(AtomicUsize::new(0));
    let count = checks.clone();
    let options = NetworkServerOptions {
        server: address,
        listener,
        key: [6; 32],
        lookup: Lookup::None,
        check: Box::new(move |auth| {
            count.fetch_add(1, Ordering::SeqCst);
            Server::check_access(address, auth)
        }),
    };
    let _door = match route {
        Route::Direct => NetworkServer::start(options),
        Route::Entrance => NetworkServer::relay_only(options),
    }
    .unwrap();
    let ann = Client::create(connect_to(&entrance, 1));
    let mut ann = connected(Guest::with(ann), route);
    let ben = connected(Guest::new(connect_to(&entrance, 2)), route);
    let before = checks.load(Ordering::SeqCst);
    let voices = [&ann, &ben].map(|guest| guest.client.join_voice());
    for voice in &voices {
        voice.set_microphone(true);
    }
    let until = Instant::now() + LIMIT;
    while !voices
        .iter()
        .all(|voice| voice.others().iter().any(|t| t.microphone))
    {
        assert!(Instant::now() < until, "no call");
        thread::sleep(Duration::from_millis(2));
    }
    // Both calls are on the connections that are there already. Those need no entrance.
    assert_eq!(checks.load(Ordering::SeqCst), before);

    let source = temp.0.join("recording");
    let data: Vec<_> = (0..60_000_000u32).map(|i| (i / 13) as u8).collect();
    fs::write(&source, &data).unwrap();
    let hash: Hash = Sha256::digest(&data).into();
    ann.client.upload(hash, &source);
    let start = Instant::now();
    let mut said = Vec::new();
    let mut late = [vec![], vec![]];
    let listen = |said: &[Instant], late: &mut [Vec<Duration>; 2]| {
        voices[0].wait(Duration::from_millis(1));
        for (voice, late) in voices.iter().zip(late) {
            while let Some(spoken) = voice.hear() {
                late.push(spoken.arrived - said[spoken.number as usize]);
            }
        }
    };
    let mut uploaded = None;
    while uploaded.is_none() || said.len() < 100 {
        assert!(start.elapsed() < Duration::from_secs(40), "upload stalled");
        let now = Instant::now();
        for voice in &voices {
            voice.say(said.len() as u32, vec![1; 90]);
        }
        said.push(now);
        while now.elapsed() < Duration::from_millis(20) {
            listen(&said, &mut late);
        }
        ann.collect();
        let done = ann.events.contains(&Event::Uploaded { hash });
        uploaded = uploaded.or(done.then(|| start.elapsed()));
    }
    // The last ones can still be on their way.
    let until = Instant::now() + Duration::from_secs(1);
    while late.iter().any(|late| late.len() < said.len()) && Instant::now() < until {
        listen(&said, &mut late);
    }
    for late in &mut late {
        let heard = late.len();
        late.sort();
        let worst = late.last().copied();
        // A computer that stands still for longer than `QUEUE` drops what was said meanwhile.
        // Those count as the latest.
        late.resize(said.len(), LIMIT);
        let median = late[late.len() / 2];
        eprintln!(
            "{route:?} call beside 60 MB in {uploaded:?}: median {median:?}, worst {worst:?}, {heard} of {}",
            said.len()
        );
        // A busy machine can delay or drop some of them. Waiting behind the file would do it to all.
        assert!(median < Duration::from_millis(30), "{median:?}");
        // One that stands still for 700 ms drops 30, and the shortest call has 100.
        assert!(heard * 10 >= said.len() * 7, "{heard} of {}", said.len());
    }
    for guest in [&ann, &ben] {
        assert_eq!(guest.client.route(), Some(route));
    }
}

#[test]
fn a_direct_call_does_not_wait_for_an_upload() {
    call_beside_an_upload(Route::Direct);
}

#[test]
fn a_call_through_the_relay_does_not_wait_for_an_upload() {
    call_beside_an_upload(Route::Entrance);
}

#[test]
fn legacy_join_time_and_route() {
    let temp = Temp::new();
    let server = temp.server();
    let local = Guest::create(server.address(), 1);
    assert_eq!(local.client.route(), None);
    let entrance = Entrance::start(server.address());
    let config = connect_to(&entrance, 2);
    check_server(&config.address, &config.tls).unwrap();
    let now = Instant::now();
    let _member = connected(Guest::new(config), Route::Entrance);
    eprintln!("Legacy join {:?}", now.elapsed());
}

#[test]
fn an_upgraded_server_is_asked_again_as_soon_as_the_connection_ends() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let entrance = Entrance::start(listener.local_addr().unwrap());
    let mut guest = Guest::new(connect_to(&entrance, 1));
    // 0.2.2 answers a question with a refusal of its own.
    let mut socket = question(&listener, &entrance);
    socket.write_all(b"\0\0\0\x01\x0f").unwrap();
    drop(socket);
    let (socket, _) = accept_hello(&listener);
    wire::write(&socket, &Reply::Welcome).unwrap();
    guest.wait(|e| matches!(e, Event::Connected));
    drop(socket);
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    listener.set_nonblocking(false).unwrap();
    question(&listener, &entrance);
}

fn question(listener: &TcpListener, entrance: &Entrance) -> TcpStream {
    let socket = accept(listener);
    let request = moss_sharing_network::request(
        Some(&Auth::Project {
            id: [1; 16],
            secret: [2; 32],
        }),
        &format!("{NAME}:{}", entrance.addr.port()),
    );
    let mut received = vec![0; request.len()];
    wire::read_exact(&socket, &mut received, Instant::now() + LIMIT).unwrap();
    assert!(received == request);
    socket
}

#[test]
fn failed_dial_falls_back_once_without_caching_a_missing_door() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let entrance = Entrance::start(listener.local_addr().unwrap());
    let config = connect_to(&entrance, 1);
    let mut guest = Guest::new(config);
    let answer = |status: &str, body: &str| {
        let mut socket = question(&listener, &entrance);
        write!(socket, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    };
    // y=2 is not a point on the Ed25519 curve. The HTTP offer is well-formed.
    answer(
        "200 OK",
        &format!(
            r#"{{"moss":1,"endpoint":"02{}","token":"{}"}}"#,
            "00".repeat(31),
            "bb".repeat(32)
        ),
    );
    let (socket, _) = old_server(&listener);
    wire::write(&socket, &0u8).unwrap();
    guest.wait(|e| matches!(e, Event::Connected));
    assert_eq!(guest.client.route(), Some(Route::Entrance));
    drop(socket);
    answer(
        "403 Forbidden",
        r#"{"moss":1,"refused":"No longer shared."}"#,
    );
    guest.wait(|e| matches!(e, Event::Refused { reason } if reason == "No longer shared."));
    assert_eq!(guest.client.route(), None);
}

#[test]
fn a_server_that_restarts_is_not_taken_for_an_old_one() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let entrance = Entrance::start(listener.local_addr().unwrap());
    let mut guest = Guest::new(connect_to(&entrance, 1));
    // The entrance accepts, but nothing answers behind it yet.
    drop(question(&listener, &entrance));
    let socket = accept(&listener);
    let mut start = [0; 6];
    wire::read_exact(&socket, &mut start, Instant::now() + LIMIT).unwrap();
    assert_eq!(&start, wire::PREFACE);
    drop(socket);
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    guest.client.send(change(3)).unwrap();
    let mut socket = question(&listener, &entrance);
    socket
        .write_all(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
    drop(socket);
    let (socket, hello) = accept_hello(&listener);
    assert!(!hello.create);
    wire::write(&socket, &Reply::Welcome).unwrap();
    guest.wait(|e| matches!(e, Event::Connected));
    let until = Instant::now() + LIMIT;
    let received = loop {
        match wire::read::<Request>(&socket, 1024, until).unwrap() {
            Request::Ping { .. } => continue,
            Request::Send(c) => break c,
            _ => panic!("expected the queued change"),
        }
    };
    assert_eq!(received, change(3));
    wire::write(&socket, &Reply::Ack(received.id, 1)).unwrap();
    wire::write(&socket, &Reply::Change(1, received)).unwrap();
    guest.wait(|e| matches!(e, Event::Acknowledged { number: 1, .. }));
    guest.history(1);
}

#[test]
fn failed_backend_checks_are_private_and_retryable() {
    let backend = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = backend.local_addr().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let _door = NetworkServer::start(NetworkServerOptions {
        listener,
        server,
        key: [7; 32],
        lookup: Lookup::None,
        check: Box::new(move |auth| Server::check_access(server, auth)),
    })
    .unwrap();
    let ask = move || {
        let mut socket = TcpStream::connect(addr).unwrap();
        socket.set_read_timeout(Some(2 * LIMIT)).unwrap();
        socket
            .write_all(&moss_sharing_network::request(
                Some(&Auth::Key(SERVER_KEY)),
                NAME,
            ))
            .unwrap();
        let mut bytes = String::new();
        socket.read_to_string(&mut bytes).unwrap();
        bytes
    };
    let unavailable =
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let check = thread::spawn(ask);
    let (socket, _) = accept_hello(&backend);
    wire::write(&socket, &Reply::Refused("Wrong key.".into())).unwrap();
    let reply = check.join().unwrap();
    assert!(
        matches!(moss_sharing_network::response(reply.as_bytes()),Ok(moss_sharing_network::Welcome::Refused(r)) if r=="Wrong key.")
    );
    let check = thread::spawn(ask);
    let (socket, _) = accept_hello(&backend);
    wire::write(&socket, &Reply::Welcome).unwrap();
    assert_eq!(check.join().unwrap(), unavailable);
    let check = thread::spawn(ask);
    let (_stalled, _) = accept_hello(&backend);
    assert_eq!(check.join().unwrap(), unavailable);
    drop(backend);
    assert_eq!(ask(), unavailable);
}

#[test]
fn a_silent_question_leaves_time_for_creation_over_tls() {
    timing::check(create_after_silence);
}

fn create_after_silence() -> bool {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let entrance = Entrance::start(listener.local_addr().unwrap());
    let config = connect_to(&entrance, 1);
    let start = Instant::now();
    let until = start + Duration::from_millis(1500);
    let mut guest = Guest::with(Client::create_until(config, until));
    let question = accept(&listener);
    let mut prefix = [0; 6];
    wire::read_exact(&question, &mut prefix, until).unwrap();
    assert_eq!(&prefix, b"GET /.");
    let (socket, hello) = accept_hello(&listener);
    assert!(hello.create);
    if start.elapsed() >= Duration::from_secs(1) {
        return false;
    }
    wire::write(&socket, &Reply::Welcome).unwrap();
    guest.wait(|e| matches!(e, Event::Connected));

    Instant::now() < until
}

#[test]
fn link_timeouts_and_close_wake_both_workers() {
    timing::check(close_blocked_link);
}

fn close_blocked_link() -> bool {
    use wire::{Input, TimedWrite};
    let backend = TcpListener::bind("127.0.0.1:0").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let entrance = Entrance::start(listener.local_addr().unwrap());
    let _door = NetworkServer::start(NetworkServerOptions {
        server: backend.local_addr().unwrap(),
        listener,
        key: [8; 32],
        lookup: Lookup::None,
        check: Box::new(|_| Ok(())),
    })
    .unwrap();
    let config = connect_to(&entrance, 1);
    let connection::Opening::Connected(socket) = connection::Connection::connect(
        &config.address,
        &config.tls,
        &Default::default(),
        Some(&Auth::Key(SERVER_KEY)),
        Instant::now() + LIMIT,
    )
    .unwrap() else {
        panic!("missing link")
    };
    let _stalled = accept(&backend);
    let until = Instant::now() + Duration::from_millis(70);
    let err = socket
        .read_until(&mut [0], until, wire::SILENCE)
        .unwrap_err();
    assert!(matches!(
        err.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ));
    if until.elapsed() >= Duration::from_millis(500) {
        return false;
    }
    let until = Instant::now() + wire::SILENCE;
    thread::scope(|scope| {
        let reader = scope.spawn(|| socket.read_until(&mut [0], until, wire::SILENCE));
        let writer = scope.spawn(|| {
            let mut out = socket.as_ref();
            let bytes = vec![5; 65536];
            for _ in 0..1024 {
                out.write_all_until(&bytes, until)?;
            }
            Ok::<_, io::Error>(())
        });
        thread::sleep(Duration::from_millis(150));
        assert!(!reader.is_finished() && !writer.is_finished());
        let now = Instant::now();
        socket.close();
        assert!(writer.join().unwrap().is_err());
        assert!(!matches!(reader.join().unwrap(), Ok(n) if n>0));
        assert!(now.elapsed() < Duration::from_secs(1));
    });
    true
}
