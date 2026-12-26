//! Check calls: who hears whom, which frames are dropped, and when a call ends or comes back.

use super::*;
use crate::voice_chat::{Down, MAX_PACKET, Up};

#[track_caller]
fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(2));
    }
}

#[track_caller]
fn is_on(voice: &VoiceConnection) {
    eventually("no call", || voice.state() == VoiceState::On);
}

#[track_caller]
fn is_off(voice: &VoiceConnection) {
    eventually("the call goes on", || {
        voice.state() == VoiceState::Connecting && voice.others().is_empty()
    });
}

/// With an open microphone, once everybody else knows it.
fn talk(guest: &Guest, person: u8, listeners: &[&VoiceConnection]) -> VoiceConnection {
    let voice = guest.client.join_voice();
    voice.set_microphone(true);
    is_on(&voice);
    for listener in listeners {
        eventually("not in the list", || {
            let others = listener.others();
            others
                .iter()
                .any(|t| t.person == [person; 16] && t.microphone)
        });
    }
    voice
}

#[track_caller]
fn hears(voice: &VoiceConnection, numbers: &[u32]) -> Vec<Spoken> {
    let mut heard = Vec::new();
    eventually("nothing to hear", || {
        heard.extend(std::iter::from_fn(|| voice.hear()));
        heard.len() >= numbers.len()
    });
    let got: Vec<_> = heard.iter().map(|s| s.number).collect();
    assert_eq!(got, numbers);
    heard
}

fn question(person: u8) -> Hello {
    Hello {
        project: [1; 16],
        secret: [2; 32],
        key: None,
        create: false,
        person: Person {
            id: [person; 16],
            name: String::new(),
            colour: 0,
            status: vec![],
        },
        seen: wire::VOICE,
    }
}

/// The answer to the question for a call, without a client of ours.
fn ask(address: SocketAddr, person: u8) -> (TcpStream, io::Result<Reply>) {
    let socket = TcpStream::connect(address).unwrap();
    socket.set_nodelay(true).unwrap();
    socket.set_write_timeout(Some(LIMIT)).unwrap();
    let reply = wire::greet(&socket, &question(person), Instant::now() + LIMIT);
    (socket, reply)
}

fn raw_voice(address: SocketAddr, person: u8) -> TcpStream {
    let (socket, reply) = ask(address, person);
    assert!(matches!(reply, Ok(Reply::Checked)), "{reply:?}");
    assert!(matches!(next(&socket), Down::Welcome { version: 1, .. }));
    socket
}

fn next(socket: &TcpStream) -> Down {
    wire::read(socket, 1024, Instant::now() + LIMIT).unwrap()
}

/// The server closes it within a second. What it has sent until then is still there.
fn ended(socket: &TcpStream) {
    let until = Instant::now() + Duration::from_secs(1);
    let error = loop {
        match wire::read::<Down>(socket, 1024, until) {
            Ok(_) => {}
            Err(error) => break error,
        }
    };
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
}

/// What the client says, without its counts.
fn said(socket: &TcpStream) -> Up {
    let end = Instant::now() + LIMIT;
    loop {
        assert!(Instant::now() < end);
        match wire::read(socket, 1024, Instant::now() + LIMIT).unwrap() {
            Up::Heard(_) => {}
            message => return message,
        }
    }
}

fn accept_voice(listener: &TcpListener) -> TcpStream {
    let (socket, hello) = accept_hello(listener);
    assert_eq!(hello.seen, wire::VOICE);
    assert!(!hello.create && hello.key.is_none());
    assert_eq!((hello.project, hello.secret), ([1; 16], [2; 32]));
    socket
}

fn welcome_voice(socket: &TcpStream) {
    wire::write(socket, &Reply::Checked).unwrap();
    wire::write(socket, &Down::Welcome { version: 1, id: 1 }).unwrap();
}

/// What the servers up to 0.2.6 say.
const TODAY: &str = "The server is missing changes. Check the project and server backup.";

#[test]
fn everybody_else_hears_it_but_not_the_same_person() {
    fn is_shared<T: Send + Sync>(_: &T) {}
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let ann = Guest::create(address, 1);
    let [ann_too, ben, cai] = [1, 2, 3].map(|n| Guest::join(address, n));
    let a = ann.client.join_voice();
    is_shared(&a);
    let a_too = ann_too.client.join_voice();
    let b = ben.client.join_voice();
    let c = cai.client.join_voice();
    let people = |voice: &VoiceConnection| {
        let mut people: Vec<_> = voice.others().iter().map(|t| t.person[0]).collect();
        people.sort();
        people
    };
    for (voice, others) in [
        (&a, &[2, 3][..]),
        (&a_too, &[2, 3]),
        (&b, &[1, 1, 3]),
        (&c, &[1, 1, 2]),
    ] {
        is_on(voice);
        eventually("the list", || people(voice) == others);
        assert!(voice.others().iter().all(|t| !t.microphone));
    }

    a.say(1, vec![1]);
    a.set_microphone(true);
    let open = |voice: &VoiceConnection| -> Vec<_> {
        let others = voice.others().into_iter();
        others.filter(|t| t.microphone).collect()
    };
    for voice in [&b, &c] {
        eventually("the microphone", || open(voice).len() == 1);
        assert_eq!(open(voice)[0].person, [1; 16]);
    }
    let start = Instant::now();
    a.say(7, vec![7; 90]);
    a.say(8, vec![8; MAX_PACKET]);
    a.say(9, vec![9; MAX_PACKET + 1]);
    a.say(10, vec![]);
    for voice in [&b, &c] {
        let heard = hears(voice, &[7, 8, 10]);
        assert_eq!(heard[0].packet, [7; 90]);
        assert_eq!(heard[1].packet, [8; MAX_PACKET]);
        assert!(heard.iter().all(|s| s.from == open(voice)[0].id));
        assert!(
            heard
                .iter()
                .all(|s| (start..=Instant::now()).contains(&s.arrived))
        );
    }
    // Two at the same time, with the same numbers.
    b.set_microphone(true);
    a.say(11, vec![1]);
    b.say(11, vec![2]);
    let heard = hears(&c, &[11, 11]);
    assert_ne!(heard[0].from, heard[1].from);
    hears(&b, &[11]);
    for voice in [&a, &a_too] {
        assert_eq!(hears(voice, &[11])[0].packet, [2]);
    }

    a.set_microphone(false);
    a.say(12, vec![1]);
    eventually("the microphone", || open(&c).len() == 1);
    b.say(12, vec![2]);
    assert_eq!(hears(&c, &[12])[0].packet, [2]);
    let gone = open(&c)[0].id;
    drop(b);
    eventually("still in the list", || people(&c) == [1, 1]);
    let b = ben.client.join_voice();
    eventually("the list", || people(&c) == [1, 1, 2]);
    assert!(c.others().iter().all(|t| t.id != gone), "used twice");
    drop(b);
}

#[test]
fn waiting_ends_with_a_frame_a_change_or_a_call() {
    let temp = Temp::new();
    let server = temp.server();
    let ann = Guest::create(server.address(), 1);
    let ben = Guest::join(server.address(), 2);
    let b = ben.client.join_voice();
    let a = talk(&ann, 1, &[&b]);
    // Whatever has changed until now ends one wait.
    b.wait(Duration::ZERO);
    let short = Duration::from_millis(30);
    let start = Instant::now();
    b.wait(short);
    assert!(start.elapsed() >= short);
    let waits = |act: &dyn Fn()| {
        thread::scope(|scope| {
            let waiter = scope.spawn(|| {
                b.wait(LIMIT);
                Instant::now()
            });
            thread::sleep(short);
            assert!(!waiter.is_finished());
            let start = Instant::now();
            act();
            waiter.join().unwrap().saturating_duration_since(start)
        })
    };
    assert!(waits(&|| b.wake()) < Duration::from_secs(1));
    assert!(waits(&|| a.say(1, vec![1])) < Duration::from_secs(1));
    b.wait(LIMIT);
    hears(&b, &[1]);
    assert!(waits(&|| a.set_microphone(false)) < Duration::from_secs(1));
    // Before the wait counts as well.
    b.wake();
    let start = Instant::now();
    b.wait(LIMIT);
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn a_listener_who_stops_reading_loses_frames_and_nothing_else() {
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let ann = Guest::create(address, 1);
    let ben = Guest::join(address, 2);
    let project = raw(address);
    let stalled = raw_voice(address, 9);
    let b = ben.client.join_voice();
    let a = talk(&ann, 1, &[&b]);
    let mut heard = Vec::new();
    const FRAMES: u32 = 120;
    for number in 0..FRAMES {
        a.say(number, vec![1; 90]);
        thread::sleep(Duration::from_millis(18));
        heard.extend(std::iter::from_fn(|| b.hear()));
        // The server closes what is silent for ten seconds. A slow machine needs longer.
        if number % 10 == 0 {
            wire::write(&project, &Request::Ping { t0: 1 }).unwrap();
            wire::write(&stalled, &Up::Heard(0)).unwrap();
        }
    }
    eventually("the last frame", || {
        heard.extend(std::iter::from_fn(|| b.hear()));
        heard.last().is_some_and(|s| s.number == FRAMES - 1)
    });
    // A busy machine can hold up the test for longer than a queue lasts.
    assert!(heard.len() > 100, "{}", heard.len());
    assert!(heard.is_sorted_by(|a, b| a.number < b.number));

    // The connection of the same person to the project goes on.
    wire::write(&project, &Request::Ping { t0: 5 }).unwrap();
    let end = Instant::now() + LIMIT;
    while !matches!(reply(&project), Reply::Pong { t0: 5, .. }) {
        assert!(Instant::now() < end);
    }

    // What waited in the buffers is about one second. After it comes what is new.
    let mut numbers = Vec::new();
    let deadline = Instant::now() + LIMIT;
    while numbers.last() != Some(&(FRAMES - 1)) {
        assert!(Instant::now() < deadline, "{numbers:?}");
        if let Down::Frame { number, .. } = next(&stalled) {
            numbers.push(number);
            if numbers.len() == 51 {
                assert!(number < 60, "{number}");
                wire::write(&stalled, &Up::Heard(51)).unwrap();
            }
        }
    }
    assert_eq!(numbers.len(), 56, "{numbers:?}");
    assert_eq!(numbers[51], FRAMES - 5);
}

#[test]
fn a_long_line_delays_a_call_but_loses_nothing() {
    if !test_relay::available() {
        return;
    }
    timing::check(call_latency);
}

fn call_latency() -> bool {
    let temp = Temp::new();
    let server = temp.server();
    // 300 ms for a round trip, so that many frames wait to be confirmed.
    let relay = test_relay::Relay::start(server.address(), true);
    let far = |n| ClientConfig {
        address: relay.address(),
        tls: relay.options(),
        ..config(server.address(), n)
    };
    let mut ann = Guest::with(Client::create(far(1)));
    ann.wait(|e| matches!(e, Event::Connected));
    let ben = Guest::new(far(2));
    let voices = [&ann, &ben].map(|guest| guest.client.join_voice());
    let until = Instant::now() + 4 * LIMIT;
    for voice in &voices {
        voice.set_microphone(true);
    }
    while !(voices.iter()).all(|voice| voice.others().iter().any(|t| t.microphone)) {
        assert!(Instant::now() < until, "no call");
        thread::sleep(Duration::from_millis(5));
    }
    let mut said = Vec::new();
    let mut heard = [vec![], vec![]];
    // More than may be on the way without an answer.
    while heard[0].len() < 60 || heard[1].len() < 60 {
        assert!(Instant::now() < until, "{heard:?}");
        if said.len() < 60 {
            for voice in &voices {
                voice.say(said.len() as u32, vec![1; 90]);
            }
            said.push(Instant::now());
        }
        thread::sleep(Duration::from_millis(20));
        for (voice, heard) in voices.iter().zip(&mut heard) {
            while let Some(spoken) = voice.hear() {
                assert!(spoken.number as usize >= heard.len(), "out of order");
                if spoken.number as usize != heard.len() {
                    // A call leaves out what is too old, so a stall costs frames.
                    return false;
                }
                heard.push(spoken.arrived - said[heard.len()]);
            }
        }
    }
    for mut late in heard {
        late.sort();
        assert!(late[0] >= Duration::from_millis(290), "{late:?}");
        if late[30] >= Duration::from_millis(400) {
            return false;
        }
    }
    true
}

#[test]
fn a_flood_is_cut_to_what_a_person_can_say() {
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let ben = Guest::create(address, 2);
    let _project = raw(address);
    let b = ben.client.join_voice();
    is_on(&b);
    let flood = raw_voice(address, 9);
    wire::write(&flood, &Up::Microphone(true)).unwrap();
    let frames = |numbers: std::ops::Range<u32>, size| {
        let mut bytes = Vec::new();
        for number in numbers {
            let packet = vec![1; size];
            wire::write(&mut bytes, &Up::Frame { number, packet }).unwrap();
        }
        bytes
    };
    let arrived = |count| {
        let end = Instant::now() + LIMIT;
        while !matches!(next(&flood), Down::Heard(n) if n == count) {
            assert!(Instant::now() < end);
        }
    };
    // A bad line has held these up. The last ones are worth the most.
    (&flood).write_all(&frames(0..40, 90)).unwrap();
    arrived(40);
    let first: Vec<_> = (25..40).collect();
    // The listener's own queue is shorter. How much of it gets through depends on the
    // writer, but the order and the end do not.
    let mut heard = Vec::new();
    eventually("the end", || {
        heard.extend(std::iter::from_fn(|| b.hear()).map(|s| s.number));
        heard.last() == Some(&39)
    });
    assert!(heard.iter().all(|n| first.contains(n)), "{heard:?}");

    let start = Instant::now();
    let mut sent = 40;
    while start.elapsed() < Duration::from_secs(1) || sent <= 1000 {
        assert!(start.elapsed() < LIMIT);
        (&flood).write_all(&frames(sent..sent + 50, 90)).unwrap();
        sent += 50;
        thread::sleep(Duration::from_millis(5));
    }
    arrived(sent);
    let most = 15.0 + 60.0 * start.elapsed().as_secs_f64();
    let count = std::iter::from_fn(|| b.hear()).count();
    assert!(sent > 1000 && count as f64 <= most, "{count} of {sent}");
    assert!(count > 20, "{count}");

    // Too long for speech, but not an error.
    thread::sleep(Duration::from_millis(50));
    (&flood)
        .write_all(&frames(sent..sent + 1, MAX_PACKET + 1))
        .unwrap();
    arrived(sent + 1);
    let late: Vec<_> = std::iter::from_fn(|| b.hear()).collect();
    assert!(late.iter().all(|s| s.number < sent));
    let count = count + late.len();
    assert!(count as f64 <= most, "{count} of {sent}");
    (&flood).write_all(&frames(5..6, 2000)).unwrap();
    ended(&flood);
    eventually("still in the list", || b.others().is_empty());
}

#[test]
fn a_microphone_that_flickers_does_not_flood_the_others() {
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let _ann = Guest::create(address, 1);
    let _project = raw(address);
    let listener = raw_voice(address, 1);
    let flood = raw_voice(address, 9);
    let start = Instant::now();
    let mut on = false;
    let mut changes = 0;
    while start.elapsed() < Duration::from_millis(500) || changes < 100 {
        assert!(start.elapsed() < LIMIT);
        changes += 1;
        on = !on;
        wire::write(&flood, &Up::Microphone(on)).unwrap();
        // Without a pause, macOS itself holds up loopback connections for seconds.
        thread::sleep(Duration::from_millis(1));
    }
    // Give the last change a chance to be announced even after a flood.
    wire::write(&flood, &Up::Microphone(true)).unwrap();
    let mut told = 0;
    let deadline = Instant::now() + LIMIT;
    loop {
        assert!(Instant::now() < deadline);
        match next(&listener) {
            Down::Here(_) => told += 1,
            Down::Heard(_) => {
                wire::write(&flood, &Up::Heard(0)).unwrap();
                wire::write(
                    &flood,
                    &Up::Frame {
                        number: 1,
                        packet: vec![1],
                    },
                )
                .unwrap();
            }
            Down::Frame { .. } => break,
            _ => unreachable!(),
        }
    }
    let most = 3.0 + 15.0 + 60.0 * start.elapsed().as_secs_f64();
    assert!(f64::from(told) <= most, "{told}");
}

#[test]
fn nothing_follows_after_the_microphone_is_off() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let voice = guest.client.join_voice();
    voice.set_microphone(true);
    let (project, _) = accept_hello(&listener);
    wire::write(&project, &Reply::Welcome).unwrap();
    let socket = accept_voice(&listener);
    welcome_voice(&socket);
    is_on(&voice);
    assert_eq!(said(&socket), Up::Microphone(true));
    // As many as may go without an answer. What is said then has to wait.
    for number in 0..51 {
        voice.say(number, vec![1]);
        assert!(matches!(said(&socket), Up::Frame { number: n, .. } if n == number));
    }
    voice.say(51, vec![1]);
    voice.set_microphone(false);
    assert_eq!(said(&socket), Up::Microphone(false));
    wire::write(&socket, &Down::Heard(51)).unwrap();
    voice.set_microphone(true);
    voice.say(60, vec![1]);
    assert_eq!(said(&socket), Up::Microphone(true));
    assert!(matches!(said(&socket), Up::Frame { number: 60, .. }));
}

#[test]
fn only_the_newest_frames_wait_for_somebody_who_does_not_listen() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let voice = guest.client.join_voice();
    let (project, _) = accept_hello(&listener);
    wire::write(&project, &Reply::Welcome).unwrap();
    let socket = accept_voice(&listener);
    welcome_voice(&socket);
    let mut frames = Vec::new();
    for number in 0..300 {
        let (from, packet) = (2, vec![1]);
        let frame = Down::Frame {
            from,
            number,
            packet,
        };
        wire::write(&mut frames, &frame).unwrap();
    }
    (&socket).write_all(&frames).unwrap();
    let end = Instant::now() + LIMIT;
    while !matches!(wire::read(&socket, 1024, end).unwrap(), Up::Heard(300)) {}
    hears(&voice, &(44..300).collect::<Vec<_>>());
}

#[test]
fn a_server_without_calls_is_asked_once_and_the_project_goes_on() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let voice = guest.client.join_voice();
    assert_eq!(voice.state(), VoiceState::Connecting);
    for number in 1..=2 {
        let (project, hello) = accept_hello(&listener);
        assert_eq!(hello.seen, number - 1);
        wire::write(&project, &Reply::Welcome).unwrap();
        guest.wait(|e| matches!(e, Event::Connected));
        let socket = accept_voice(&listener);
        wire::write(&socket, &Reply::Refused(TODAY.into())).unwrap();
        drop(socket);
        eventually("not told", || voice.state() == VoiceState::ServerTooOld);

        voice.set_microphone(true);
        voice.say(1, vec![1]);
        let bytes = Change {
            id: [number as u8; 16],
            ..change(1)
        };
        wire::write(&project, &Reply::Change(number, bytes)).unwrap();
        guest.history(number as usize);
        // It asks nothing more on this connection.
        thread::sleep(Duration::from_millis(700));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(voice.state(), VoiceState::ServerTooOld);
        assert!(guest.events.is_empty(), "{:?}", guest.events);
        drop(project);
        guest.wait(|e| matches!(e, Event::Disconnected { .. }));
        is_off(&voice);
    }
}

#[test]
fn a_full_project_has_room_for_the_call_of_everybody() {
    let temp = Temp::new();
    let server = Server::start_configured(&temp.0, 0, None, 5000, 0, 4000, 8).unwrap();
    let address = server.address();
    let first = Guest::create(address, 1);
    let guests: Vec<_> = (2..=8).map(|n| Guest::join(address, n)).collect();
    let guests = || [&first].into_iter().chain(&guests);
    let first_call = raw_voice(address, 1);
    let voices: Vec<_> = guests().skip(1).map(|g| g.client.join_voice()).collect();
    for voice in &voices {
        is_on(voice);
        eventually("the list", || voice.others().len() == 7);
    }
    let mut ninth = Guest::new(config(address, 9));
    ninth.wait(
        |e| matches!(e, Event::Disconnected { reason } if reason == wire::TOO_MANY_CONNECTIONS),
    );
    let _replacement = raw_voice(address, 1);
    ended(&first_call);
}

#[test]
fn only_the_oldest_call_ends_when_a_person_has_too_many() {
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let _first = raw(address);
    let second = raw(address);
    let a = raw_voice(address, 9);
    let b = raw_voice(address, 9);
    let c = raw_voice(address, 9);
    ended(&a);
    let end = Instant::now() + LIMIT;
    while !matches!(next(&b), Down::Heard(_)) {
        assert!(Instant::now() < end);
    }
    drop(second);
    ended(&b);
    let end = Instant::now() + LIMIT;
    while !matches!(next(&c), Down::Heard(_)) {
        assert!(Instant::now() < end);
    }
}

#[test]
fn losing_one_project_connection_ends_the_oldest_of_two_calls() {
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let _first = raw(address);
    let second = raw(address);
    let a = raw_voice(address, 9);
    let b = raw_voice(address, 9);
    drop(second);
    ended(&a);
    let end = Instant::now() + LIMIT;
    while !matches!(next(&b), Down::Heard(_)) {
        assert!(Instant::now() < end);
    }
}

#[test]
fn a_replaced_call_waits_longer_each_time() {
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let ann = Guest::create(address, 1);
    let voice = ann.client.join_voice();
    is_on(&voice);
    for ms in [200, 400, 800] {
        let start = Instant::now();
        let replacement = raw_voice(address, 1);
        is_off(&voice);
        is_on(&voice);
        assert!(start.elapsed() >= Duration::from_millis(ms));
        ended(&replacement);
    }
}

#[test]
fn a_muted_connection_cannot_speak_even_when_the_same_person_is_talking() {
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let ann = Guest::create(address, 1);
    let ben = Guest::join(address, 2);
    let b = ben.client.join_voice();
    let _a = talk(&ann, 1, &[&b]);
    let _second = Guest::join(address, 1);
    let muted = raw_voice(address, 1);
    let frame = |number| Up::Frame {
        number,
        packet: vec![1],
    };
    wire::write(&muted, &frame(1)).unwrap();
    let end = Instant::now() + LIMIT;
    while !matches!(next(&muted), Down::Heard(1)) {
        assert!(Instant::now() < end);
    }
    let mut bytes = Vec::new();
    for message in [frame(2), Up::Microphone(true), frame(3)] {
        wire::write(&mut bytes, &message).unwrap();
    }
    (&muted).write_all(&bytes).unwrap();
    hears(&b, &[3]);
}

#[test]
fn off_wins_over_frames_in_the_same_read() {
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let _ann = Guest::create(address, 1);
    let ben = Guest::join(address, 2);
    let b = ben.client.join_voice();
    let a = raw_voice(address, 1);
    wire::write(&a, &Up::Microphone(true)).unwrap();
    eventually("open", || b.others().iter().any(|t| t.microphone));
    let frame = |number| Up::Frame {
        number,
        packet: vec![1],
    };
    let mut bytes = Vec::new();
    for message in [frame(1), Up::Microphone(false), frame(2)] {
        wire::write(&mut bytes, &message).unwrap();
    }
    (&a).write_all(&bytes).unwrap();
    let end = Instant::now() + LIMIT;
    while !matches!(next(&a), Down::Heard(2)) {
        assert!(Instant::now() < end);
    }
    wire::write(&a, &Up::Microphone(true)).unwrap();
    wire::write(&a, &frame(3)).unwrap();
    hears(&b, &[3]);
}

#[test]
fn a_call_needs_the_project() {
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let ann = Guest::create(address, 1);
    let a = ann.client.join_voice();
    is_on(&a);
    for _ in 0..2 {
        let (socket, reply) = ask(address, 9);
        assert!(matches!(reply, Ok(Reply::Refused(why)) if why == wire::NOT_IN_PROJECT));
        closed(&socket, Duration::from_secs(1));
    }
    // With two connections to the project, the call ends with the last one.
    let mut projects = vec![raw(address), raw(address)];
    let socket = raw_voice(address, 9);
    eventually("the list", || a.others().len() == 1);
    for left in [1, 0] {
        drop(projects.pop());
        if left == 1 {
            thread::sleep(Duration::from_millis(50));
            assert_eq!(a.others().len(), 1);
        }
    }
    eventually("still in the list", || a.others().is_empty());
    ended(&socket);
}

#[test]
fn a_question_that_comes_too_early_is_asked_again() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let voice = guest.client.join_voice();
    let (project, _) = accept_hello(&listener);
    wire::write(&project, &Reply::Welcome).unwrap();
    for why in [wire::NOT_IN_PROJECT, "Something new."] {
        let socket = accept_voice(&listener);
        wire::write(&socket, &Reply::Refused(why.into())).unwrap();
        drop(socket);
    }
    let socket = accept_voice(&listener);
    welcome_voice(&socket);
    is_on(&voice);
}

#[test]
fn the_call_ends_and_comes_back_with_the_project() {
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let ann = Guest::create(address, 1);
    let ben = Guest::join(address, 2);
    let b = ben.client.join_voice();
    let a = talk(&ann, 1, &[&b]);
    let hears_again = |number| {
        // Nobody has switched the microphone on again.
        eventually("the microphone", || {
            let others = b.others();
            others.len() == 1 && others[0].microphone
        });
        a.say(number, vec![3]);
        let heard = hears(&b, &[number]);
        assert_eq!(heard[0].from, b.others()[0].id);
    };
    hears_again(1);

    let start = Instant::now();
    let closed = server.close_project([1; 16]).unwrap();
    assert!(start.elapsed() < Duration::from_secs(1));
    is_off(&a);
    is_off(&b);
    assert!(ask(address, 1).1.is_err(), "the project is closed");
    a.say(2, vec![3]);
    drop(closed);
    hears_again(3);

    let start = Instant::now();
    drop(server);
    assert!(start.elapsed() < Duration::from_secs(1));
    is_off(&a);
    is_off(&b);
    let server = Server::start(temp.0.join("server"), address).unwrap();
    hears_again(4);

    // Only this client.
    drop(ann);
    is_off(&a);
    eventually("still in the list", || b.others().is_empty());
    assert_eq!(b.state(), VoiceState::On);
    drop(server);
}

#[test]
fn losing_the_project_ends_the_call_at_once() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let voice = guest.client.join_voice();
    voice.set_microphone(true);
    for _ in 0..2 {
        let (project, _) = accept_hello(&listener);
        wire::write(&project, &Reply::Welcome).unwrap();
        let socket = accept_voice(&listener);
        welcome_voice(&socket);
        is_on(&voice);
        assert_eq!(said(&socket), Up::Microphone(true));
        voice.say(5, vec![1]);
        let packet = vec![1];
        assert_eq!(said(&socket), Up::Frame { number: 5, packet });
        // The connection of the call would still work.
        drop(project);
        guest.wait(|e| matches!(e, Event::Disconnected { .. }));
        is_off(&voice);
        closed(&socket, Duration::from_secs(1));
    }
}

#[test]
fn losing_only_the_call_leaves_the_project_alone() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let voice = guest.client.join_voice();
    let (project, _) = accept_hello(&listener);
    wire::write(&project, &Reply::Welcome).unwrap();
    guest.wait(|e| matches!(e, Event::Connected));
    for garbage in [&[0, 0, 0, 1, 99][..], &[255; 8], &[0, 0, 0, 2, 3, 200]] {
        let mut socket = accept_voice(&listener);
        welcome_voice(&socket);
        is_on(&voice);
        socket.write_all(garbage).unwrap();
        eventually("goes on", || voice.state() == VoiceState::Connecting);
    }
    guest.client.send(change(1)).unwrap();
    let end = Instant::now() + LIMIT;
    loop {
        assert!(Instant::now() < end);
        let request = wire::read(&project, 1024, end).unwrap();
        if let Request::Send(sent) = request {
            assert_eq!(sent, change(1));
            break;
        }
    }
    guest.collect();
    assert!(guest.events.is_empty(), "{:?}", guest.events);
}

#[test]
fn a_call_leaves_nothing_on_the_server() {
    fn contents(folder: &std::path::Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
        let mut files = Vec::new();
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            // Windows brings the times in the folder up to date later than those of the file.
            let changed = fs::metadata(entry.path()).unwrap().modified().unwrap();
            if entry.file_type().unwrap().is_dir() {
                files.push((entry.path(), vec![], changed));
                files.extend(contents(&entry.path()));
            } else if cfg!(windows) && entry.file_name() == "server.lock" {
                // Only the server can read what it has locked.
                files.push((entry.path(), vec![], changed));
            } else {
                files.push((entry.path(), fs::read(entry.path()).unwrap(), changed));
            }
        }
        files.sort();
        files
    }
    let temp = Temp::new();
    let server = temp.server();
    let mut ann = Guest::create(server.address(), 1);
    let ben = Guest::join(server.address(), 2);
    ann.client.send(change(1)).unwrap();
    ann.history(1);
    let before = contents(&temp.0.join("server"));
    assert!(before.len() >= 4, "{before:?}");
    let b = ben.client.join_voice();
    let a = talk(&ann, 1, &[&b]);
    for number in 0..20 {
        a.say(number, vec![0xA5; 90]);
        thread::sleep(Duration::from_millis(20));
    }
    eventually("nothing to hear", || b.hear().is_some());
    drop((a, b));
    thread::sleep(Duration::from_millis(50));
    let after = contents(&temp.0.join("server"));
    let new: Vec<_> = after.iter().filter(|it| !before.contains(it)).collect();
    assert!(after == before, "{new:?}");
}

#[test]
fn files_give_way_until_two_seconds_after_the_last_word() {
    for i_talk in [false, true] {
        let temp = Temp::new();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let guest = Guest::new(config(listener.local_addr().unwrap(), 1));
        let voice = guest.client.join_voice();
        voice.set_microphone(true);
        let (project, _) = accept_hello(&listener);
        wire::write(&project, &Reply::Welcome).unwrap();
        let socket = accept_voice(&listener);
        welcome_voice(&socket);
        is_on(&voice);
        let (number, packet) = (1, vec![1]);
        let last_word = if i_talk {
            voice.say(number, packet);
            Instant::now()
        } else {
            let frame = Down::Frame {
                from: 2,
                number,
                packet,
            };
            wire::write(&socket, &frame).unwrap();
            hears(&voice, &[number])[0].arrived
        };

        let hash = [1; 32];
        guest.client.download(hash, &temp.0);
        let end = Instant::now() + LIMIT;
        let request = || loop {
            assert!(Instant::now() < end);
            match wire::read(&project, 1024, Instant::now() + LIMIT).unwrap() {
                Request::Ping { .. } => {}
                Request::Get { offset, .. } => return offset / CHUNK_SIZE as u64,
                _ => panic!("unexpected request"),
            }
        };
        assert_eq!(request(), 0);
        let chunk = Reply::Chunk {
            hash,
            offset: 0,
            total: 9 * CHUNK_SIZE as u64,
            bytes: vec![1; CHUNK_SIZE],
        };
        wire::write(&project, &chunk).unwrap();
        assert_eq!(request(), 1);
        assert!(last_word.elapsed() < Duration::from_secs(1));
        // The next one comes without an answer to this one.
        for n in 2..=8 {
            assert_eq!(request(), n);
            let quiet = last_word.elapsed();
            assert!(quiet >= Duration::from_millis(1990), "{quiet:?}");
        }
    }
}

#[test]
fn a_call_through_the_entrance_asks_for_nothing_but_a_call() {
    if !test_relay::available() {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let relay = test_relay::Relay::start(listener.local_addr().unwrap(), false);
    let mut guest = Guest::new(ClientConfig {
        address: relay.address(),
        tls: relay.options(),
        ..config(listener.local_addr().unwrap(), 1)
    });
    let voice = guest.client.join_voice();
    voice.set_microphone(true);
    for number in 1..=2 {
        // Only the project asks for a direct connection.
        refuse_http(&listener);
        let (project, _) = accept_hello(&listener);
        wire::write(&project, &Reply::Welcome).unwrap();
        guest.wait(|e| matches!(e, Event::Connected));
        let socket = accept_voice(&listener);
        welcome_voice(&socket);
        is_on(&voice);
        assert_eq!(said(&socket), Up::Microphone(true));
        voice.say(number, vec![1; 90]);
        let packet = vec![1; 90];
        assert_eq!(said(&socket), Up::Frame { number, packet });
        let packet = vec![2; 90];
        let frame = Down::Frame {
            from: 1,
            number,
            packet,
        };
        wire::write(&socket, &frame).unwrap();
        hears(&voice, &[number]);
        drop((project, socket));
        guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    }
}
