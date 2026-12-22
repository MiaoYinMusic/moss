//! What people say to each other, on a connection of its own. In the stream of the project,
//! it would wait behind files and changes.
//!
//! The connection is there while the project is connected. Hello asks for it with
//! [`wire::VOICE`], and after `Checked` only the messages of this file follow. A frame that
//! cannot go out soon is dropped: late speech is worth nothing. The server passes frames on
//! and keeps none.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::client::{self, BACKOFF, ClientConfig, next_delay};
use crate::connection::Connection;
use crate::wire::{self, Hello, Reply, SILENCE, TimedWrite, invalid};
use crate::{Id, Person};

pub const VERSION: u8 = 1;
/// The longest packet that the server passes on. 20 ms of Opus have about 90 bytes.
pub const MAX_PACKET: usize = 400;

// Also enough for a list of everybody.
const LIMIT: usize = 1024;
/// How many frames of one speaker wait at most. That is 100 ms.
const QUEUE: usize = 5;
/// Frames of one speaker that may be on the way without an answer. The buffers below would
/// take seconds of speech.
const UNCONFIRMED: usize = 50;
/// Frames of all speakers that wait or are on the way. Only people who join again and
/// again, each time as a new speaker, reach it with a listener who never answers.
const ALL_FRAMES: usize = (UNCONFIRMED + 1 + QUEUE) * wire::MAX_CLIENTS;
/// How often each side says what has arrived. The other side also sees that it is there.
const HEARD: Duration = Duration::from_millis(250);
/// What [`VoiceConnection::hear`] has not fetched.
const UNHEARD: usize = 256;
/// Twenty milliseconds each, and some room for a clock that runs fast. Nobody switches a
/// microphone more often either.
const FRAMES_PER_SECOND: f64 = 60.0;
/// Frames that a bad line has held up arrive together.
const BURST: usize = 15;

/// The client sends `Microphone` before its first frame. `Heard` counts all frames that have
/// arrived on this connection.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum Up {
    Frame { number: u32, packet: Vec<u8> },
    Microphone(bool),
    Heard(u32),
}

/// `Welcome` is the first. A later version may only send more kinds of messages to a client
/// that has asked for them.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum Down {
    Welcome {
        version: u8,
        id: u32,
    },
    /// Everybody in the call, again after each change.
    Here(Vec<Talker>),
    Frame {
        from: u32,
        number: u32,
        packet: Vec<u8>,
    },
    Heard(u32),
}

/// One voice connection. A person can have several.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Talker {
    /// Not used again while the server runs.
    pub id: u32,
    pub person: Id,
    pub microphone: bool,
}

// Length and body go out in one write. With TCP_NODELAY, two can become two packets.
fn framed(message: &impl Serialize) -> io::Result<Arc<[u8]>> {
    let body = wire::encode(message)?;
    let length = (body.len() as u32).to_be_bytes();
    Ok([&length, &body[..]].concat().into())
}

fn send(mut socket: impl TimedWrite, message: &[u8]) -> io::Result<()> {
    socket.write_all_until(message, Instant::now() + SILENCE)
}

/// What one side of a connection still has to send. Nobody waits to put something in.
#[derive(Default)]
struct Outbox {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

#[derive(Default)]
struct Waiting {
    closed: bool,
    /// Who is there, or whether the microphone is on. Only the last one counts.
    news: Option<Arc<[u8]>>,
    frames: VecDeque<(u32, Arc<[u8]>)>,
    /// The speakers of the frames that are on the way, and how many each of them has.
    sent: VecDeque<u32>,
    on_the_way: HashMap<u32, usize>,
    confirmed: u32,
    arrived: u32,
}

impl Waiting {
    fn next_frame(&mut self) -> Option<Arc<[u8]>> {
        let may_go = |from| (self.on_the_way.get(from)).is_none_or(|count| *count <= UNCONFIRMED);
        let index = self.frames.iter().position(|(from, _)| may_go(from))?;
        let (from, frame) = self.frames.remove(index)?;
        self.sent.push_back(from);
        *self.on_the_way.entry(from).or_default() += 1;
        Some(frame)
    }
}

impl Outbox {
    fn change<T>(&self, change: impl FnOnce(&mut Waiting) -> T) -> T {
        let result = change(&mut self.waiting.lock().expect("voice outbox"));
        self.changed.notify_one();
        result
    }

    fn close(&self) {
        self.change(|waiting| waiting.closed = true);
    }

    fn tell(&self, news: Arc<[u8]>) {
        self.change(|waiting| waiting.news = Some(news));
    }

    fn say(&self, from: u32, frame: Arc<[u8]>) {
        self.change(|waiting| {
            let frames = &mut waiting.frames;
            if frames
                .iter()
                .filter(|(speaker, _)| *speaker == from)
                .count()
                >= QUEUE
                && let Some(oldest) = frames.iter().position(|(speaker, _)| *speaker == from)
            {
                frames.remove(oldest);
            }
            if frames.len() + waiting.sent.len() < ALL_FRAMES {
                frames.push_back((from, frame));
            }
        });
    }

    /// The other side has so many of our frames now.
    fn confirm(&self, heard: u32) -> io::Result<()> {
        self.change(|waiting| {
            let new = heard.wrapping_sub(waiting.confirmed) as usize;
            if new > waiting.sent.len() {
                return Err(invalid("Unexpected count of voice frames."));
            }
            waiting.confirmed = heard;
            for from in waiting.sent.drain(..new) {
                if let Some(count) = waiting.on_the_way.get_mut(&from) {
                    *count -= 1;
                    if *count == 0 {
                        waiting.on_the_way.remove(&from);
                    }
                }
            }
            Ok(())
        })
    }

    fn count_arrived(&self) {
        let mut waiting = self.waiting.lock().expect("voice outbox");
        waiting.arrived = waiting.arrived.wrapping_add(1);
    }

    /// Sends until it is closed or the connection ends.
    fn run<M: Serialize>(
        &self,
        socket: impl TimedWrite + Copy,
        heard: fn(u32) -> M,
    ) -> io::Result<()> {
        let mut heard_at = Instant::now() + HEARD;
        loop {
            let message = {
                let mut waiting = self.waiting.lock().expect("voice outbox");
                loop {
                    if waiting.closed {
                        return Ok(());
                    }
                    let left = heard_at.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        heard_at = Instant::now() + HEARD;
                        break framed(&heard(waiting.arrived))?;
                    }
                    if let Some(news) = waiting.news.take() {
                        break news;
                    }
                    if let Some(frame) = waiting.next_frame() {
                        break frame;
                    }
                    (waiting, _) = self
                        .changed
                        .wait_timeout(waiting, left)
                        .expect("voice outbox");
                }
            };
            send(socket, &message)?;
        }
    }
}

/// Who talks and listens in one project. Nothing of it is on the disk.
#[derive(Default)]
pub struct Hub {
    lines: Mutex<Vec<Line>>,
}

#[derive(Clone)]
pub struct Line {
    talker: Talker,
    socket: Arc<TcpStream>,
    outbox: Arc<Outbox>,
}

impl Hub {
    pub fn join(&self, person: Id, socket: Arc<TcpStream>, count: usize) -> io::Result<Line> {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let line = Line {
            talker: Talker {
                id: NEXT.fetch_add(1, Ordering::Relaxed),
                person,
                microphone: false,
            },
            socket,
            outbox: Arc::default(),
        };
        self.change(|lines| {
            lines.push(line.clone());
            Self::remove_oldest(lines, person, count);
            true
        })?;
        Ok(line)
    }

    pub fn trim(&self, person: Id, count: usize) {
        let _ = self.change(|lines| Self::remove_oldest(lines, person, count));
    }

    // A single join or departure can leave one extra call.
    fn remove_oldest(lines: &mut Vec<Line>, person: Id, count: usize) -> bool {
        let same = |line: &Line| line.talker.person == person;
        if lines.iter().filter(|l| same(l)).count() <= count {
            return false;
        }
        let oldest = lines.iter().position(same).expect("extra call");
        let old = lines.remove(oldest);
        old.outbox.close();
        let _ = old.socket.shutdown(Shutdown::Both);
        true
    }

    fn change(&self, change: impl FnOnce(&mut Vec<Line>) -> bool) -> io::Result<()> {
        let mut lines = self.lines.lock().expect("voice");
        if !change(&mut lines) {
            return Ok(());
        }
        let here = lines.iter().map(|line| line.talker.clone()).collect();
        let here = framed(&Down::Here(here))?;
        let speaking = |id| {
            lines
                .iter()
                .any(|l| l.talker.id == id && l.talker.microphone)
        };
        for line in lines.iter() {
            line.outbox.change(|waiting| {
                waiting.frames.retain(|(id, _)| speaking(*id));
                waiting.news = Some(here.clone());
            });
        }
        Ok(())
    }

    /// Passes on what this one says, and to it what the others say, until it is gone.
    pub fn serve(&self, line: &Line) -> io::Result<()> {
        let result = self.talk(line);
        let left = self.change(|lines| {
            let before = lines.len();
            lines.retain(|l| l.talker.id != line.talker.id);
            lines.len() != before
        });
        result.and(left)
    }

    fn talk(&self, line: &Line) -> io::Result<()> {
        let socket = line.socket.as_ref();
        wire::write(socket, &Reply::Checked)?;
        let welcome = Down::Welcome {
            version: VERSION,
            id: line.talker.id,
        };
        send(socket, &framed(&welcome)?)?;
        let closed = AtomicBool::new(false);
        thread::scope(|scope| {
            let writer = thread::Builder::new().spawn_scoped(scope, || {
                let output = wire::Output(socket, &closed);
                let _ = line.outbox.run(output, Down::Heard);
                let _ = socket.shutdown(Shutdown::Both);
            });
            let result = writer.and_then(|_| self.listen(line));
            closed.store(true, Ordering::Release);
            line.outbox.close();
            let _ = socket.shutdown(Shutdown::Both);
            result
        })
    }

    fn listen(&self, line: &Line) -> io::Result<()> {
        let mut reader = wire::Reader::new(&line.socket);
        let mut allowance = Allowance::new(Instant::now());
        let mut changes = Allowance::new(Instant::now());
        let mut requested = false;
        let mut open = false;
        loop {
            let mut next = Some(reader.read(LIMIT, || Ok(()))?);
            let mut frames = VecDeque::new();
            let mut muted = false;
            // What a bad line has held up arrives together. Of that, the end is the
            // part that is worth something.
            while let Some(message) = next {
                match message {
                    Up::Frame { number, packet } => {
                        line.outbox.count_arrived();
                        if requested && packet.len() <= MAX_PACKET {
                            if frames.len() == BURST {
                                frames.pop_front();
                            }
                            frames.push_back((number, packet));
                        }
                    }
                    Up::Microphone(on) => {
                        requested = on;
                        muted |= !on;
                    }
                    Up::Heard(count) => line.outbox.confirm(count)?,
                }
                next = reader.next(LIMIT)?;
            }
            // Never defer a mute, even when the speaker is flooding the room.
            if muted && open {
                self.set_microphone(line, false)?;
                open = false;
                changes.spend(Instant::now(), true);
            }
            if requested && !open && changes.take(Instant::now()) {
                self.set_microphone(line, true)?;
                open = true;
            }
            if muted || !open {
                continue;
            }
            for (number, packet) in frames {
                if allowance.take(Instant::now()) {
                    self.say(line, number, packet)?;
                }
            }
        }
    }

    fn set_microphone(&self, line: &Line, on: bool) -> io::Result<()> {
        self.change(|lines| {
            let Some(current) = lines.iter_mut().find(|l| l.talker.id == line.talker.id) else {
                return false;
            };
            current.talker.microphone = on;
            true
        })
    }

    /// Not to another Mac of the same person either: they would hear themselves.
    fn say(&self, line: &Line, number: u32, packet: Vec<u8>) -> io::Result<()> {
        let Talker { id, person, .. } = line.talker;
        let lines = self.lines.lock().expect("voice");
        if !lines
            .iter()
            .any(|l| l.talker.id == id && l.talker.microphone)
        {
            return Ok(());
        }
        let frame = framed(&Down::Frame {
            from: id,
            number,
            packet,
        })?;
        for listener in lines.iter() {
            if listener.talker.person != person {
                listener.outbox.say(id, frame.clone());
            }
        }
        Ok(())
    }
}

/// How many frames one speaker may still send now.
struct Allowance {
    frames: f64,
    at: Instant,
}

impl Allowance {
    fn new(at: Instant) -> Self {
        Self {
            frames: BURST as f64,
            at,
        }
    }

    fn take(&mut self, now: Instant) -> bool {
        self.spend(now, false)
    }

    fn spend(&mut self, now: Instant, immediate: bool) -> bool {
        let new = now.duration_since(self.at).as_secs_f64() * FRAMES_PER_SECOND;
        self.frames = (self.frames + new).min(BURST as f64);
        self.at = now;
        let is_allowed = immediate || self.frames >= 1.0;
        if is_allowed {
            self.frames -= 1.0;
        }
        is_allowed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceState {
    /// Also while the project is offline.
    Connecting,
    On,
    /// The project goes on. Moss asks again after the next connection to the server.
    ServerTooOld,
    /// Too many people are in the call. Moss keeps trying.
    Full,
}

/// One frame of somebody else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spoken {
    /// See [`Talker::id`].
    pub from: u32,
    pub number: u32,
    pub packet: Vec<u8>,
    pub arrived: Instant,
}

/// Takes part in the call of a project, from [`Client::join_voice`](crate::Client::join_voice)
/// until it is dropped. It follows the connection of the project and comes back with it.
/// Nothing here waits for the network.
pub struct VoiceConnection {
    client: Arc<client::Shared>,
    shared: Arc<Shared>,
}

struct Shared {
    config: ClientConfig,
    stop: AtomicBool,
    current: Mutex<Current>,
    news: Condvar,
}

struct Current {
    state: VoiceState,
    last_message: Instant,
    longest_gap: Duration,
    microphone: bool,
    socket: Option<Arc<Connection>>,
    /// Only while the state is `On`.
    outbox: Option<Arc<Outbox>>,
    others: Vec<Talker>,
    spoken: VecDeque<Spoken>,
    /// `wait` returns at once.
    woken: bool,
}

impl Current {
    fn received(&mut self, now: Instant) {
        self.longest_gap = self.longest_gap.max(now.duration_since(self.last_message));
        self.last_message = now;
    }
}

impl VoiceConnection {
    pub(crate) fn join(client: Arc<client::Shared>, config: ClientConfig) -> Self {
        let shared = Arc::new(Shared {
            config,
            stop: AtomicBool::new(false),
            current: Mutex::new(Current {
                state: VoiceState::Connecting,
                last_message: Instant::now(),
                longest_gap: Duration::ZERO,
                microphone: false,
                socket: None,
                outbox: None,
                others: Vec::new(),
                spoken: VecDeque::new(),
                woken: false,
            }),
            news: Condvar::new(),
        });
        let voice = Self { client, shared };
        let (client, shared) = (voice.client.clone(), voice.shared.clone());
        // Without a thread it stays at Connecting. The project does not need it.
        let _ = thread::Builder::new()
            .name("Moss voice".into())
            .spawn(move || shared.run(&client));
        voice
    }

    pub fn state(&self) -> VoiceState {
        self.shared.current().state
    }

    /// The longest silence since the microphone went on, including one that just ended.
    pub fn state_and_gap(&self) -> (VoiceState, Duration) {
        let current = self.shared.current();
        let gap = current.longest_gap.max(current.last_message.elapsed());
        (current.state, gap)
    }

    #[cfg(feature = "test-relay")]
    pub fn advance_silence(&self, time: Duration) {
        self.shared.current().last_message -= time;
    }

    #[cfg(feature = "test-relay")]
    pub fn last_message(&self) -> Instant {
        self.shared.current().last_message
    }

    /// Without the connections of this person. Empty while the state is not `On`.
    pub fn others(&self) -> Vec<Talker> {
        self.shared.current().others.clone()
    }

    /// Off at first. The server hears it again after each reconnect.
    pub fn set_microphone(&self, on: bool) {
        let mut current = self.shared.current();
        if current.microphone == on {
            return;
        }
        current.microphone = on;
        if on {
            current.last_message = Instant::now();
            current.longest_gap = Duration::ZERO;
        }
        if let Some(outbox) = &current.outbox {
            if !on {
                outbox.change(|waiting| waiting.frames.clear());
            }
            tell_microphone(outbox, on);
        }
    }

    /// Sends 20 ms of speech, if the microphone is on and there is a connection. `number`
    /// also counts the frames that were silent and not sent. When the line is too slow, the
    /// oldest are dropped.
    pub fn say(&self, number: u32, packet: Vec<u8>) {
        let current = self.shared.current();
        if current.microphone
            && packet.len() <= MAX_PACKET
            && let Some(outbox) = &current.outbox
            && let Ok(frame) = framed(&Up::Frame { number, packet })
        {
            outbox.say(0, frame);
            self.client.spoke();
        }
    }

    /// The next frame of the others, in the order in which they arrived.
    pub fn hear(&self) -> Option<Spoken> {
        self.shared.current().spoken.pop_front()
    }

    /// Returns when there is something to hear, when `state` or `others` has changed, or
    /// after [`VoiceConnection::wake`].
    pub fn wait(&self, at_most: Duration) {
        let current = self.shared.current();
        let (mut current, _) = self
            .shared
            .news
            .wait_timeout_while(current, at_most, |current| {
                !current.woken && current.spoken.is_empty()
            })
            .expect("voice");
        current.woken = false;
    }

    /// Ends the present or the next `wait`.
    pub fn wake(&self) {
        self.shared.change(|_| ());
    }
}

impl Drop for VoiceConnection {
    fn drop(&mut self) {
        // The thread can still be waiting for a connection. It leaves by itself.
        self.shared.stop.store(true, Ordering::Release);
        let current = self.shared.current();
        if let Some(socket) = &current.socket {
            socket.close();
        }
        if let Some(outbox) = &current.outbox {
            outbox.close();
        }
        drop(current);
        self.client.wake();
    }
}

fn tell_microphone(outbox: &Outbox, on: bool) {
    if let Ok(message) = framed(&Up::Microphone(on)) {
        outbox.tell(message);
    }
}

impl Shared {
    fn current(&self) -> std::sync::MutexGuard<'_, Current> {
        self.current.lock().expect("voice")
    }

    fn change(&self, change: impl FnOnce(&mut Current)) {
        let mut current = self.current();
        change(&mut current);
        current.woken = true;
        drop(current);
        self.news.notify_all();
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn run(&self, client: &client::Shared) {
        while let Some((number, main)) = client.wait_for_connection(|| self.stopped()) {
            let mut delay = BACKOFF;
            loop {
                let started = Instant::now();
                let state = self
                    .connect(client, &main)
                    .unwrap_or(VoiceState::Connecting);
                self.change(|current| current.state = state);
                if started.elapsed() > SILENCE {
                    delay = BACKOFF;
                }
                // An old server does not change while it runs.
                let pause = (state != VoiceState::ServerTooOld).then_some(delay);
                if client.is_lost_within(number, pause, || self.stopped()) {
                    break;
                }
                delay = next_delay(delay);
            }
            self.change(|current| current.state = VoiceState::Connecting);
        }
    }

    /// Returns when the connection ends, with what is to be shown until the next one.
    fn connect(&self, client: &client::Shared, main: &Connection) -> io::Result<VoiceState> {
        let until = Instant::now() + SILENCE;
        let socket = main.second(&self.config.address, &self.config.tls, until)?;
        {
            let mut current = self.current();
            if self.stopped() {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            current.socket = Some(socket.clone());
        }
        let result = self.talk(client, &socket, until);
        socket.close();
        self.change(|current| {
            current.socket = None;
            current.outbox = None;
            current.others.clear();
        });
        result
    }

    fn talk(
        &self,
        client: &client::Shared,
        socket: &Connection,
        until: Instant,
    ) -> io::Result<VoiceState> {
        let hello = Hello {
            project: self.config.project,
            secret: self.config.secret,
            // The others know the rest from the project.
            person: Person {
                id: self.config.person,
                name: String::new(),
                colour: 0,
                status: Vec::new(),
            },
            seen: wire::VOICE,
            create: false,
            key: None,
        };
        match wire::greet(socket, &hello, until)? {
            Reply::Checked => {}
            Reply::Refused(reason) if reason == wire::MISSING_CHANGES => {
                return Ok(VoiceState::ServerTooOld);
            }
            Reply::Refused(reason) if reason == wire::TOO_MANY_CONNECTIONS => {
                return Ok(VoiceState::Full);
            }
            // Among others NOT_IN_PROJECT, when we were faster than our own welcome.
            _ => return Err(invalid("The server did not open the call.")),
        }
        let Down::Welcome { .. } = wire::read(socket, LIMIT, until)? else {
            return Err(invalid("Expected a welcome to the call."));
        };
        let outbox = Arc::new(Outbox::default());
        {
            let mut current = self.current();
            if self.stopped() {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            current.received(Instant::now());
            tell_microphone(&outbox, current.microphone);
            current.state = VoiceState::On;
            current.outbox = Some(outbox.clone());
            // The numbers of the speakers can start again with another server.
            current.spoken.clear();
        }
        self.change(|_| ());
        thread::scope(|scope| {
            let reader = thread::Builder::new().spawn_scoped(scope, || {
                let _ = self.listen(client, socket, &outbox);
                outbox.close();
                socket.close();
            });
            let result = reader.and_then(|_| outbox.run(socket, Up::Heard));
            socket.close();
            result.map(|()| VoiceState::Connecting)
        })
    }

    fn listen(
        &self,
        client: &client::Shared,
        socket: &Connection,
        outbox: &Outbox,
    ) -> io::Result<()> {
        loop {
            let until = wire::Deadline::Frame(Instant::now());
            let message = wire::read(socket, LIMIT, until)?;
            let arrived = Instant::now();
            self.current().received(arrived);
            match message {
                Down::Frame {
                    from,
                    number,
                    packet,
                } => {
                    outbox.count_arrived();
                    client.spoke();
                    if packet.len() > MAX_PACKET {
                        continue;
                    }
                    let mut current = self.current();
                    if current.spoken.len() == UNHEARD {
                        current.spoken.pop_front();
                    }
                    current.spoken.push_back(Spoken {
                        from,
                        number,
                        packet,
                        arrived,
                    });
                    drop(current);
                    self.news.notify_all();
                }
                Down::Here(mut here) => {
                    here.retain(|talker| talker.person != self.config.person);
                    self.change(|current| current.others = here);
                }
                Down::Heard(count) => outbox.confirm(count)?,
                Down::Welcome { .. } => return Err(invalid("Unexpected welcome to the call.")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Client, tests};
    use std::net::TcpListener;

    #[test]
    fn the_bytes_of_the_messages_stay_the_same() {
        fn check(message: &impl Serialize, bytes: &[u8]) {
            let length = [0, 0, 0, bytes.len() as u8];
            assert_eq!(framed(message).unwrap()[..], [&length, bytes].concat());
        }
        let packet = vec![7, 8];
        let frame = Up::Frame {
            number: 300,
            packet: packet.clone(),
        };
        check(&frame, &[0, 172, 2, 2, 7, 8]);
        check(&Up::Microphone(true), &[1, 1]);
        check(&Up::Heard(5), &[2, 5]);
        check(&Down::Welcome { version: 1, id: 9 }, &[0, 1, 9]);
        let talker = |id| Talker {
            id,
            person: [3; 16],
            microphone: true,
        };
        let here = [&[1, 1, 9][..], &[3; 16], &[1]].concat();
        check(&Down::Here(vec![talker(9)]), &here);
        let frame = Down::Frame {
            from: 9,
            number: 300,
            packet,
        };
        check(&frame, &[2, 9, 172, 2, 2, 7, 8]);
        check(&Down::Heard(5), &[3, 5]);
        assert_eq!((VERSION, wire::VOICE), (1, 0xffff_ffff_ffff_fffb));

        let everybody = Down::Here(vec![talker(u32::MAX); wire::MAX_CLIENTS]);
        let longest = Down::Frame {
            from: u32::MAX,
            number: u32::MAX,
            packet: vec![0; MAX_PACKET],
        };
        for message in [everybody, longest] {
            assert!(wire::encode(&message).unwrap().len() <= LIMIT);
        }
    }

    #[test]
    fn muting_or_leaving_discards_only_that_speakers_waiting_frames() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let hub = Hub::default();
        let join = |person| {
            let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            hub.join([person; 16], Arc::new(socket), 1).unwrap()
        };
        let a = join(1);
        let b = join(2);
        let ear = join(3);
        hub.set_microphone(&b, true).unwrap();
        for mute in [true, false] {
            hub.set_microphone(&a, true).unwrap();
            hub.say(&a, 1, vec![1]).unwrap();
            hub.say(&b, 2, vec![2]).unwrap();
            if mute {
                hub.set_microphone(&a, false).unwrap();
            } else {
                hub.trim(a.talker.person, 0);
            }
            hub.say(&a, 3, vec![3]).unwrap();
            ear.outbox.change(|waiting| {
                assert_eq!(waiting.frames.len(), 1);
                assert_eq!(waiting.frames.pop_front().unwrap().0, b.talker.id);
            });
        }
    }

    fn frame(n: u8) -> Arc<[u8]> {
        [n].into()
    }

    #[test]
    fn a_full_queue_drops_the_oldest_frame_of_the_same_speaker() {
        let outbox = Outbox::default();
        outbox.say(1, frame(100));
        for n in 0..8 {
            outbox.say(2, frame(n));
        }
        let left: Vec<_> = outbox.change(|w| std::iter::from_fn(|| w.next_frame()).collect());
        assert_eq!(left, [100, 3, 4, 5, 6, 7].map(frame));
    }

    #[test]
    fn unconfirmed_frames_hold_back_only_their_speaker() {
        let outbox = Outbox::default();
        let sent = |from| {
            outbox.say(from, frame(0));
            outbox.change(|w| w.next_frame().is_some())
        };
        let on_the_way = (0..200).filter(|_| sent(1)).count();
        assert_eq!(on_the_way, UNCONFIRMED + 1);
        assert!(sent(2));
        outbox.confirm(1).unwrap();
        let more = outbox.change(|w| std::iter::from_fn(|| w.next_frame()).count());
        assert_eq!(more, 1);
        assert!(outbox.confirm(99).is_err(), "more than we have sent");
        assert!(outbox.confirm(0).is_err(), "fewer than before");
        outbox.confirm(UNCONFIRMED as u32 + 3).unwrap();
        outbox.change(|w| {
            assert!(w.sent.is_empty() && w.on_the_way.is_empty());
            // The count starts again at zero after weeks.
            w.confirmed = u32::MAX;
        });
        outbox.change(|w| assert_eq!(w.frames.len(), QUEUE - 1));
        assert!(sent(1) && sent(1));
        outbox.confirm(1).unwrap();
    }

    #[test]
    fn speakers_who_come_and_go_do_not_fill_the_memory() {
        let outbox = Outbox::default();
        let most = |outbox: &Outbox| outbox.change(|w| w.sent.len() + w.frames.len());
        // Everybody who can be there at the same time has all that one speaker can have.
        let all_at_once = wire::MAX_CLIENTS as u32;
        for from in 0..1000 {
            for n in 0..60 {
                outbox.say(from, frame(n));
                outbox.change(|w| w.next_frame());
            }
            if from + 1 == all_at_once {
                assert_eq!(most(&outbox), all_at_once as usize * 56);
            }
        }
        assert_eq!(most(&outbox), ALL_FRAMES);
        // An answer makes room again.
        outbox.confirm(51).unwrap();
        outbox.say(1001, frame(7));
        outbox.change(|w| assert_eq!(w.frames.back().unwrap().0, 1001));
    }

    #[test]
    fn each_message_is_one_write_and_news_pass_the_frames() {
        #[derive(Clone, Copy)]
        struct Output<'a>(&'a Mutex<Vec<Vec<u8>>>, &'a Outbox);
        impl TimedWrite for Output<'_> {
            fn write_until(&mut self, bytes: &[u8], _: Instant) -> io::Result<usize> {
                let mut written = self.0.lock().unwrap();
                written.push(bytes.to_vec());
                if written.len() == 4 {
                    self.1.close();
                }
                Ok(bytes.len())
            }
        }
        let outbox = Outbox::default();
        let written = Mutex::default();
        outbox.say(1, frame(1));
        outbox.say(1, frame(2));
        outbox.tell(frame(8));
        outbox.tell(frame(9));
        outbox.count_arrived();
        let start = Instant::now();
        outbox.run(Output(&written, &outbox), Up::Heard).unwrap();
        assert!(start.elapsed() >= HEARD);
        let heard = vec![0, 0, 0, 2, 2, 1];
        assert_eq!(
            *written.lock().unwrap(),
            [vec![9], vec![1], vec![2], heard],
            "only the last news, and the count in time"
        );
    }

    #[test]
    fn sixty_frames_a_second_and_fifteen_at_once() {
        let start = Instant::now();
        let mut allowance = Allowance::new(start);
        let mut count = |ms: u64, frames: usize| {
            let now = start + Duration::from_millis(ms);
            (0..frames).filter(|_| allowance.take(now)).count()
        };
        assert_eq!(count(0, 100), 15);
        assert_eq!(count(100, 100), 6);
        assert_eq!(count(60_000, 100), 15, "a pause saves up no more");
        // Somebody who just speaks loses nothing, also with a fast clock.
        let spoken: usize = (0..3000).map(|n| count(61_000 + n * 19, 1)).sum();
        assert_eq!(spoken, 3000);
        let flood: usize = (0..1000).map(|n| count(200_000 + n, 1)).sum();
        assert!((74..=76).contains(&flood), "{flood}");
    }

    /// Whether the thread of a call ends soon after it has been dropped.
    fn ends(shared: std::sync::Weak<Shared>) -> bool {
        let until = Instant::now() + tests::LIMIT;
        while shared.strong_count() > 0 && Instant::now() < until {
            thread::sleep(Duration::from_millis(2));
        }
        shared.strong_count() == 0
    }

    #[test]
    fn dropping_a_call_or_its_client_never_waits() {
        for step in 0..4 {
            for client_first in [false, true] {
                tests::timing::check(|| drop_during(step, client_first));
            }
        }
    }

    fn drop_during(step: usize, client_first: bool) -> bool {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = Client::join(tests::config(listener.local_addr().unwrap(), 1));
        let voice = client.join_voice();
        voice.set_microphone(true);
        let mut sockets = Vec::new();
        // Nobody has answered, the project is open, the server is silent to the
        // question for a call, and it takes no speech.
        if step > 0 {
            let (socket, _) = tests::accept_hello(&listener);
            wire::write(&socket, &Reply::Welcome).unwrap();
            sockets.push(socket);
        }
        if step > 1 {
            let (socket, hello) = tests::accept_hello(&listener);
            assert_eq!(hello.seen, wire::VOICE);
            sockets.push(socket);
        }
        if step > 2 {
            let welcome = Down::Welcome { version: 1, id: 1 };
            wire::write(&sockets[1], &Reply::Checked).unwrap();
            wire::write(&sockets[1], &welcome).unwrap();
            let until = Instant::now() + tests::LIMIT;
            while voice.state() != VoiceState::On {
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(2));
            }
            let start = Instant::now();
            for n in 0..10_000 {
                voice.say(n, vec![1; MAX_PACKET]);
            }
            assert!(start.elapsed() < Duration::from_secs(1));
        }
        let thread = Arc::downgrade(&voice.shared);
        let start = Instant::now();
        if client_first {
            drop(client);
            if start.elapsed() >= Duration::from_millis(50) {
                return false;
            }
            voice.say(1, vec![1]);
            voice.wait(Duration::ZERO);
            drop(voice);
        } else {
            drop(voice);
        }
        let elapsed = start.elapsed();
        assert!(ends(thread), "{step}: the thread goes on");
        elapsed < Duration::from_millis(50)
    }
}
