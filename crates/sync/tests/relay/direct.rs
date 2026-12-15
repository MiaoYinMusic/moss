use super::*;
use moss_direct::{
    Auth, Door, DoorOptions, Lookup,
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
    let entrance = Entrance::start(listener.local_addr().unwrap());
    let checks = Arc::new(AtomicUsize::new(0));
    let count = checks.clone();
    let options = DoorOptions {
        server: addr,
        listener,
        key: [6; 32],
        lookup: Lookup::None,
        check: Box::new(move |auth| {
            count.fetch_add(1, Ordering::SeqCst);
            match auth {
                Auth::Key(key) => check_key(&addr.into(), key, &TlsOptions::default()),
                Auth::Project { id, secret } => Invite {
                    address: addr.into(),
                    project: *id,
                    secret: *secret,
                }
                .check(&TlsOptions::default()),
            }
            .map_err(|e| e.to_string())
        }),
    };
    let _door = match route {
        Route::Direct => Door::start(options),
        Route::Entrance => Door::relay_only(options),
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
    // Frozen 0.2.2 bytes, with no HTTP exchange.
    {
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
    let _server = start(addr);
    let mut owner = connected(owner, route);
    let mut member = connected(member, route);
    assert!(checks.load(Ordering::SeqCst) >= 9);
    if route == Route::Direct {
        drop(entrance);
    }
    owner.client.send(change(7)).unwrap();
    member.history(1);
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
fn failed_dial_falls_back_once_without_caching_a_missing_door() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let entrance = Entrance::start(listener.local_addr().unwrap());
    let config = connect_to(&entrance, 1);
    let mut guest = Guest::new(config);
    let answer = |status: &str, body: &str| {
        let (mut socket, _) = listener.accept().unwrap();
        let request = moss_direct::request(
            Some(&Auth::Project {
                id: [1; 16],
                secret: [2; 32],
            }),
            &format!("{NAME}:{}", entrance.addr.port()),
        );
        let mut received = vec![0; request.len()];
        wire::read_exact(&socket, &mut received, Instant::now() + LIMIT).unwrap();
        assert!(received == request);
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
    let _guest = Guest::new(connect_to(&entrance, 1));
    let request = || {
        let (socket, _) = listener.accept().unwrap();
        let mut start = [0; 6];
        wire::read_exact(&socket, &mut start, Instant::now() + LIMIT).unwrap();
        start
    };
    // The entrance accepts, but nothing answers behind it yet.
    assert_eq!(&request(), b"GET /.");
    assert_eq!(&request(), wire::PREFACE);
    assert_eq!(&request(), b"GET /.");
}

#[test]
fn link_timeouts_and_close_wake_both_workers() {
    use wire::{Input, TimedWrite};
    let backend = TcpListener::bind("127.0.0.1:0").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let entrance = Entrance::start(listener.local_addr().unwrap());
    let _door = Door::start(DoorOptions {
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
    let (_stalled, _) = backend.accept().unwrap();
    let until = Instant::now() + Duration::from_millis(70);
    let err = socket.read_until(&mut [0], until).unwrap_err();
    assert!(matches!(
        err.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ));
    assert!(until.elapsed() < Duration::from_millis(500));
    let until = Instant::now() + wire::SILENCE;
    thread::scope(|scope| {
        let reader = scope.spawn(|| socket.read_until(&mut [0], until));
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
}
