//! Sharing one project over TCP. Use on a trusted network only. The invite
//! is a bearer credential and this version of the protocol is unencrypted.
//!
//! The caller persists outgoing changes until acknowledged, and advances
//! `seen` only as it commits consecutive changes (including its own).
//! None of this API is for use from the audio callback.

mod client;
mod files;
mod log;
mod server;
mod transfers;
mod wire;

use std::fmt::{self, Write};
use std::io::{self, Read};
use std::net::SocketAddr;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

pub use client::{Client, ClientConfig, Event};
pub use server::Server;

pub type Id = [u8; 16];
pub type Hash = [u8; 32];
pub const CHUNK_SIZE: usize = 256 * 1024;
pub const MAX_CHANGE: usize = 4 * 1024 * 1024;
pub const MAX_STATUS: usize = 4096;
pub const MAX_NAME: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub id: Id,
    pub author: Id,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Room {
    pub controller: Id,
    pub playing: bool,
    pub beat: f64,
    pub server_time_us: i64,
    pub bpm: f64,
    pub cycle: Option<(f64, f64)>,
    pub number: u64,
}

impl Room {
    fn valid(&self) -> bool {
        self.beat.is_finite()
            && self.bpm.is_finite()
            && self.bpm > 0.0
            && self
                .cycle
                .is_none_or(|(a, b)| a.is_finite() && b.is_finite() && a < b)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub id: Id,
    pub name: String,
    pub colour: u32,
    pub status: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Invite {
    pub address: SocketAddr,
    pub project: Id,
    pub secret: [u8; 32],
}

impl Invite {
    /// Generate a fresh project and secret with the system random source.
    pub fn new(address: SocketAddr) -> io::Result<Self> {
        let mut random = std::fs::File::open("/dev/urandom")?;
        let mut invite = Self {
            address,
            project: [0; 16],
            secret: [0; 32],
        };
        random.read_exact(&mut invite.project)?;
        random.read_exact(&mut invite.secret)?;
        Ok(invite)
    }
}

impl fmt::Debug for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invite")
            .field("address", &self.address)
            .field("project", &hex(&self.project))
            .finish_non_exhaustive()
    }
}

impl fmt::Display for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "moss://{}/{}/{}",
            self.address,
            hex(&self.project),
            hex(&self.secret)
        )
    }
}

impl FromStr for Invite {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        const INVALID: &str = "Paste the complete moss:// invite.";
        fn decode<const N: usize>(s: &str) -> Result<[u8; N], &'static str> {
            if !s.bytes().all(|b| b.is_ascii_hexdigit()) || s.len() != N * 2 {
                return Err(INVALID);
            }
            let mut bytes = [0; N];
            for (i, byte) in bytes.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| INVALID)?;
            }
            Ok(bytes)
        }
        let (address, rest) = s
            .strip_prefix("moss://")
            .and_then(|s| s.split_once('/'))
            .ok_or(INVALID)?;
        let (project, secret) = rest.split_once('/').ok_or(INVALID)?;
        Ok(Self {
            address: address.parse().map_err(|_| INVALID)?,
            project: decode(project)?,
            secret: decode(secret)?,
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        // Writing to a String cannot fail.
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests;
