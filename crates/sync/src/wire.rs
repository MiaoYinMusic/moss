use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{Change, Hash, Id, MAX_CHANGE, Person, Room};

pub const PREFACE: &[u8; 6] = b"MOSS\x00\x01";
pub const MAX_CLIENTS: usize = 32;
pub const FRAME_LIMIT: usize = MAX_CHANGE + 128;
pub const SILENCE: Duration = Duration::from_secs(10);

#[derive(Serialize, Deserialize)]
pub struct Hello {
    pub project: Id,
    pub secret: [u8; 32],
    pub person: Person,
    pub seen: u64,
}

#[derive(Serialize, Deserialize)]
pub enum Request {
    Send(Change),
    Room(Room),
    Status(Vec<u8>),
    Ping {
        t0: i64,
    },
    Offer {
        hash: Hash,
        total: u64,
    },
    Put {
        hash: Hash,
        total: u64,
        offset: u64,
        bytes: Vec<u8>,
    },
    Get {
        hash: Hash,
        offset: u64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Reply {
    Welcome,
    Refused(String),
    Change(u64, Change),
    Ack(Id, u64),
    Room(Room),
    People(Vec<Person>),
    Pong {
        t0: i64,
        time: i64,
    },
    Resume(Hash, u64),
    Uploaded(Hash),
    BadHash(Hash),
    Chunk {
        hash: Hash,
        total: u64,
        offset: u64,
        bytes: Vec<u8>,
    },
    Missing(Hash),
    Available(Hash),
}

pub fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

pub fn encode(value: &impl Serialize) -> io::Result<Vec<u8>> {
    postcard::to_stdvec(value).map_err(invalid)
}

pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> io::Result<T> {
    let (value, rest) = postcard::take_from_bytes(bytes).map_err(invalid)?;
    if !rest.is_empty() {
        return Err(invalid("Unexpected data after message."));
    }
    Ok(value)
}

pub fn write(mut socket: &TcpStream, value: &impl Serialize) -> io::Result<()> {
    let bytes = encode(value)?;
    if bytes.len() > FRAME_LIMIT {
        return Err(invalid("Message too large."));
    }
    socket.write_all(&(bytes.len() as u32).to_be_bytes())?;
    socket.write_all(&bytes)
}

// A peer sending one byte at a time must not extend the deadline.
pub fn read_exact(mut socket: &TcpStream, mut bytes: &mut [u8], until: Instant) -> io::Result<()> {
    while !bytes.is_empty() {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        socket.set_read_timeout(Some(remaining))?;
        let n = socket.read(bytes)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        bytes = &mut bytes[n..];
    }
    Ok(())
}

pub fn read<T: DeserializeOwned>(
    socket: &TcpStream,
    limit: usize,
    until: Instant,
) -> io::Result<T> {
    let mut length = [0; 4];
    read_exact(socket, &mut length, until)?;
    let size = u32::from_be_bytes(length) as usize;
    if size == 0 || size > limit {
        return Err(invalid("Invalid message size."));
    }
    let mut bytes = vec![0; size];
    read_exact(socket, &mut bytes, until)?;
    decode(&bytes)
}

/// Reads the messages of a connection. What arrives together with a message stays
/// here, so that it is known without waiting whether there is another one.
pub struct Reader<'a> {
    socket: &'a TcpStream,
    bytes: Vec<u8>,
    // What lies before this has been read.
    start: usize,
}

impl<'a> Reader<'a> {
    pub fn new(socket: &'a TcpStream) -> Self {
        Self {
            socket,
            bytes: Vec::new(),
            start: 0,
        }
    }

    pub fn read<T: DeserializeOwned>(&mut self, limit: usize, until: Instant) -> io::Result<T> {
        loop {
            if let Some(message) = self.next(limit)? {
                return Ok(message);
            }
            self.fill(until)?;
        }
    }

    /// The next message, if all of it is here.
    pub fn next<T: DeserializeOwned>(&mut self, limit: usize) -> io::Result<Option<T>> {
        let bytes = &self.bytes[self.start..];
        let Some((length, rest)) = bytes.split_first_chunk::<4>() else {
            return Ok(None);
        };
        let size = u32::from_be_bytes(*length) as usize;
        if size == 0 || size > limit {
            return Err(invalid("Invalid message size."));
        }
        let Some(message) = rest.get(..size) else {
            return Ok(None);
        };
        let message = decode(message)?;
        self.start += 4 + size;
        Ok(Some(message))
    }

    fn fill(&mut self, until: Instant) -> io::Result<()> {
        const PART: usize = 64 * 1024;
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.socket.set_read_timeout(Some(remaining))?;
        self.bytes.drain(..self.start);
        self.start = 0;
        let end = self.bytes.len();
        self.bytes.resize(end + PART, 0);
        let count = self.socket.read(&mut self.bytes[end..])?;
        self.bytes.truncate(end + count);
        match count {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            _ => Ok(()),
        }
    }
}

pub fn now() -> i64 {
    // Calendar time gives timestamps a useful origin. Use elapsed time after
    // that so a change to the computer's clock cannot move the playhead.
    static START: OnceLock<(Instant, i64)> = OnceLock::new();
    let (start, base) = START.get_or_init(|| {
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        (Instant::now(), wall.as_micros() as i64)
    });
    base + start.elapsed().as_micros() as i64
}
