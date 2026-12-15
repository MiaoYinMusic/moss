use super::TEN;
use serde::Deserialize;
use std::{fmt, io, net::SocketAddr, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::TcpStream,
    task::spawn_blocking,
    time::timeout,
};

pub enum Auth {
    Project { id: [u8; 16], secret: [u8; 32] },
    Key([u8; 32]),
}

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Project { .. } => "Project(..)",
            Self::Key(_) => "Key(..)",
        })
    }
}

#[derive(Clone)]
pub struct Offer {
    pub endpoint: [u8; 32],
    pub token: String,
}
impl fmt::Debug for Offer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Offer")
            .field("endpoint", &hex(&self.endpoint))
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum Welcome {
    Hello,
    Offer(Offer),
    Refused(String),
}

pub(super) fn hex(bytes: &[u8]) -> String {
    use fmt::Write;
    let mut out = String::with_capacity(2 * bytes.len());
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub(super) fn decode<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N || !s.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = [0; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// Send this request over the caller's authenticated TLS connection.
/// The returned bytes may contain a secret.
pub fn request(auth: Option<&Auth>, host: &str) -> Vec<u8> {
    let host = if host.bytes().all(|b| b.is_ascii_graphic()) {
        host
    } else {
        ""
    };
    let header = match auth {
        Some(Auth::Project { id, secret }) => format!(
            "Authorization: Moss project {} {}\r\n",
            hex(id),
            hex(secret)
        ),
        Some(Auth::Key(key)) => format!("Authorization: Moss key {}\r\n", hex(key)),
        None => String::new(),
    };
    format!("GET /.well-known/moss HTTP/1.1\r\nHost: {host}\r\n{header}Connection: close\r\n\r\n")
        .into_bytes()
}

fn field(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.split_once(':')?;
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        || value.bytes().any(|b| b.is_ascii_control() && b != b'\t')
    {
        return None;
    }
    Some((name, value.trim_matches([' ', '\t'])))
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Body {
    Hello {
        moss: u8,
    },
    Offer {
        moss: u8,
        endpoint: String,
        token: String,
    },
    Refused {
        moss: u8,
        refused: String,
    },
}

/// Parse one complete HTTP response of at most 8 KiB.
pub fn response(bytes: &[u8]) -> io::Result<Welcome> {
    parse_response(bytes).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid sharing response. Check the server address.",
        )
    })
}

fn parse_response(bytes: &[u8]) -> Option<Welcome> {
    if bytes.len() > 8192 {
        return None;
    }
    let (head, body) = std::str::from_utf8(bytes).ok()?.split_once("\r\n\r\n")?;
    let mut lines = head.split("\r\n");
    let mut status = lines.next()?.splitn(3, ' ');
    if !matches!(status.next()?, "HTTP/1.1" | "HTTP/1.0") {
        return None;
    }
    let code = status.next()?;
    if status.next()?.chars().any(char::is_control) {
        return None;
    }
    let (mut length, mut json, mut close) = (None, false, false);
    for line in lines {
        let (name, v) = field(line)?;
        match name.to_ascii_lowercase().as_str() {
            "content-length" if length.is_none() && v.bytes().all(|c| c.is_ascii_digit()) => {
                length = Some(v.parse::<usize>().ok()?)
            }
            "content-type"
                if !json
                    && v.split(';')
                        .next()?
                        .trim()
                        .eq_ignore_ascii_case("application/json") =>
            {
                json = true
            }
            "connection" if !close && v.eq_ignore_ascii_case("close") => close = true,
            "content-length" | "content-type" | "connection" | "transfer-encoding" => return None,
            _ => {}
        }
    }
    if length? != body.len() || !json || !close {
        return None;
    }
    match (code, serde_json::from_str(body).ok()?) {
        ("200", Body::Hello { moss: 1 }) => Some(Welcome::Hello),
        (
            "200",
            Body::Offer {
                moss: 1,
                endpoint,
                token,
            },
        ) => {
            decode::<32>(&token)?;
            Some(Welcome::Offer(Offer {
                endpoint: decode(&endpoint)?,
                token,
            }))
        }
        ("403", Body::Refused { moss: 1, refused }) => Some(Welcome::Refused(refused)),
        _ => None,
    }
}

fn authorization<'a>(lines: impl Iterator<Item = &'a str>) -> Option<Option<Auth>> {
    let mut auth = None;
    for line in lines {
        let (name, value) = field(line)?;
        if !name.eq_ignore_ascii_case("authorization") {
            continue;
        }
        if auth.is_some() {
            return None;
        }
        let mut parts = value.split_ascii_whitespace();
        if parts.next()? != "Moss" {
            return None;
        }
        auth = Some(match parts.next()? {
            "project" => Auth::Project {
                id: decode(parts.next()?)?,
                secret: decode(parts.next()?)?,
            },
            "key" => Auth::Key(decode(parts.next()?)?),
            _ => return None,
        });
        if parts.next().is_some() {
            return None;
        }
    }
    Some(auth)
}

pub(super) type Check = dyn Fn(&Auth) -> Result<(), String> + Send + Sync;

pub(super) struct Entrance {
    pub server: SocketAddr,
    pub relay: SocketAddr,
    pub check: Arc<Check>,
    pub offer: Offer,
}

async fn header(socket: &mut TcpStream, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let start = n.saturating_sub(3);
        let read = socket.read(&mut buf[n..]).await?;
        n += read;
        if read == 0
            || (n >= 4 && &buf[..4] != b"GET ")
            || buf[start..n].windows(4).any(|w| w == b"\r\n\r\n")
        {
            break;
        }
    }
    Ok(n)
}

impl Entrance {
    pub async fn handle(&self, mut socket: TcpStream) -> io::Result<()> {
        socket.set_nodelay(true)?;
        let mut buf = [0; 4096];
        let n = timeout(TEN, header(&mut socket, &mut buf)).await??;
        let bytes = &buf[..n];
        if bytes.starts_with(b"MOSS") {
            return forward(socket, bytes, self.server).await;
        }
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n")
            && let Ok(head) = std::str::from_utf8(&bytes[..end])
        {
            let mut lines = head.split("\r\n");
            let first = lines.next().unwrap_or_default();
            let mut words = first.split(' ');
            if let (Some("GET"), Some(path), Some("HTTP/1.1" | "HTTP/1.0"), None) =
                (words.next(), words.next(), words.next(), words.next())
            {
                match path {
                    "/.well-known/moss" => return self.welcome(socket, authorization(lines)).await,
                    "/relay" | "/ping" | "/generate_204" => {
                        return forward(socket, bytes, self.relay).await;
                    }
                    _ => {}
                }
            }
        }
        socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
    }

    async fn welcome(&self, mut socket: TcpStream, auth: Option<Option<Auth>>) -> io::Result<()> {
        let result = match auth {
            Some(None) => Ok(None),
            Some(Some(auth)) => {
                let check = self.check.clone();
                spawn_blocking(move || check(&auth))
                    .await
                    .map_err(|_| io::Error::other("Authorization failed."))?
                    .map(|_| Some(&self.offer))
            }
            None => Err("Invalid authorization.".into()),
        };
        let (status, body) = match result {
            Ok(None) => ("200 OK", r#"{"moss":1}"#.to_owned()),
            Ok(Some(offer)) => (
                "200 OK",
                format!(
                    r#"{{"moss":1,"endpoint":"{}","token":"{}"}}"#,
                    hex(&offer.endpoint),
                    offer.token
                ),
            ),
            Err(reason) => {
                let mut reason = serde_json::to_string(&reason)?;
                if reason.len() > 7800 {
                    reason = r#""Access refused.""#.into();
                }
                (
                    "403 Forbidden",
                    format!(r#"{{"moss":1,"refused":{reason}}}"#),
                )
            }
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await
    }
}

async fn forward(mut socket: TcpStream, prefix: &[u8], addr: SocketAddr) -> io::Result<()> {
    let mut dest = timeout(TEN, TcpStream::connect(addr)).await??;
    dest.set_nodelay(true)?;
    dest.write_all(prefix).await?;
    copy_bidirectional(&mut socket, &mut dest).await?;
    Ok(())
}
