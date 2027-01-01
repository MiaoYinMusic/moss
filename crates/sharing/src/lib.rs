//! Project sharing over loopback TCP or TLS. Anyone with an invite can join.
//! A server link gives access to the invitations of projects that opt in.
//!
//! The caller persists outgoing changes until acknowledged, and advances
//! `seen` only as it commits consecutive changes (including its own).
//! None of this API is for use from the audio callback.

mod change_check;
mod change_log;
mod client;
mod clock_correction;
mod connection;
#[path = "../../file_sync.rs"]
mod file_sync;
mod files;
mod history_cut;
#[cfg(test)]
#[path = "../../test-support/links.rs"]
mod links;
mod server;
mod storage_limits;
mod transfers;
mod voice_chat;
#[cfg(windows)]
mod windows;
mod wire;

use std::fmt::{self, Write};
use std::io;
use std::net::SocketAddr;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

pub use client::{
    Client, ClientConfig, Event, check_key, check_listener, check_server, list_sessions,
};
pub use clock_correction::ClockCorrection;
pub use connection::{Address, TlsOptions, UNENCRYPTED};
pub use history_cut::History;
pub use moss_sharing_network::Route;
pub use server::{ClosedProject, HostedProject, ProjectLimits, Server, retire_project};
pub use voice_chat::{MAX_PACKET, Spoken, Talker, VoiceConnection, VoiceState};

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
pub struct PlaybackCommand {
    pub controller: Id,
    pub playing: bool,
    pub beat: f64,
    pub server_time_us: i64,
    pub bpm: f64,
    pub cycle: Option<(f64, f64)>,
    pub number: u64,
}

impl PlaybackCommand {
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

/// A server key allows both listing sessions and creating projects.
#[derive(Clone, Eq)]
pub struct ServerLink {
    pub address: Address,
    pub key: [u8; 32],
}

impl PartialEq for ServerLink {
    fn eq(&self, other: &Self) -> bool {
        use subtle::ConstantTimeEq;
        self.address == other.address && bool::from(self.key.ct_eq(&other.key))
    }
}

impl fmt::Debug for ServerLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerLink")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for ServerLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "moss+server://{}/{}", self.address, hex(&self.key))
    }
}

impl FromStr for ServerLink {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        const INCOMPLETE: &str = "This server link is not complete. Copy the full moss+server:// link from the server owner.";
        let (address, key) = s
            .strip_prefix("moss+server://")
            .and_then(|s| s.split_once('/'))
            .ok_or(INCOMPLETE)?;
        let address = match address.parse::<SocketAddr>() {
            Ok(addr) => Address::Local(addr),
            Err(_) => address.parse()?,
        };
        address.validate()?;
        Ok(Self {
            address,
            key: decode(key).map_err(|_| INCOMPLETE)?,
        })
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedSession {
    pub project: Id,
    pub secret: [u8; 32],
    pub name: String,
    /// Online people, once each, with empty status.
    pub people: Vec<Person>,
    /// Unix seconds of the last edit to the project history.
    pub changed: u64,
}

impl fmt::Debug for ListedSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListedSession")
            .field("project", &hex(&self.project))
            .field("name", &self.name)
            .field("people", &self.people)
            .field("changed", &self.changed)
            .finish_non_exhaustive()
    }
}

const INVALID_LISTING: &str = "Enter a session name of 1 to 128 bytes without control characters.";

fn valid_listing(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && !name.chars().any(char::is_control)
}

#[derive(Clone, Eq)]
pub struct Invite {
    pub address: Address,
    pub project: Id,
    pub secret: [u8; 32],
}

impl PartialEq for Invite {
    fn eq(&self, other: &Self) -> bool {
        use subtle::ConstantTimeEq;
        self.address == other.address
            && self.project == other.project
            && bool::from(self.secret.ct_eq(&other.secret))
    }
}

/// Fill this from the random source of the system, for keys.
pub fn random(bytes: &mut [u8]) -> io::Result<()> {
    #[cfg(unix)]
    return io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, bytes);
    #[cfg(windows)]
    return getrandom::fill(bytes).map_err(Into::into);
}

impl Invite {
    /// Generate a fresh project and secret with the system random source.
    pub fn new(address: impl Into<Address>) -> io::Result<Self> {
        let address = address.into();
        address.validate().map_err(wire::invalid)?;
        let mut invite = Self {
            address,
            project: [0; 16],
            secret: [0; 32],
        };
        random(&mut invite.project)?;
        random(&mut invite.secret)?;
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
            "{}://{}/{}/{}",
            match self.address {
                Address::Local(_) => "moss",
                Address::Tls { .. } => "moss+tls",
            },
            self.address,
            hex(&self.project),
            hex(&self.secret)
        )
    }
}

const INVALID: &str = "This invitation is not complete. Copy the full moss:// or moss+tls:// link from Share Project.";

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
pub fn parse_key(text: &str) -> Result<[u8; 32], &'static str> {
    decode(text.trim()).map_err(|_| "Enter a server key with exactly 64 hexadecimal characters.")
}

impl FromStr for Invite {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (scheme, rest) = s.split_once("://").ok_or(INVALID)?;
        let (address, rest) = rest.split_once('/').ok_or(INVALID)?;
        let address = match scheme {
            "moss" => Address::Local(address.parse::<SocketAddr>().map_err(|_| UNENCRYPTED)?),
            "moss+tls" => address.parse()?,
            _ => return Err(INVALID),
        };
        address.validate()?;
        let (project, secret) = rest.split_once('/').ok_or(INVALID)?;
        Ok(Self {
            address,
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

#[cfg(any(test, feature = "test-relay"))]
pub mod test_relay;

/// For a test that compares it with what Moss reads.
#[cfg(feature = "test-relay")]
pub use change_check::check as check_change;
