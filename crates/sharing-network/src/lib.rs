//! Blocking connections to the sharing server. Only [`NetworkServer`] and [`NetworkClient`] own
//! runtimes.

mod client;
mod http_handshake;
mod server;

pub use client::{Link, NetworkClient, NetworkClientOptions, Route};
pub use http_handshake::{Auth, CheckError, Offer, Welcome, request, response};
pub use server::{NetworkServer, NetworkServerOptions};

use iroh::{
    Endpoint, NetReportConfig, RelayConfig, RelayMap, RelayMode, SecretKey,
    dns::{BoxIter, DnsError, DnsResolver, Resolver, TxtRecordData},
    endpoint::{
        Connection, PortmapperConfig, QuicTransportConfig, RecvStream, SendStream, presets,
    },
};
use iroh_relay::tls::CaTlsConfig;
use rustls_pki_types::{CertificateDer, pem::PemObject};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs},
    pin::Pin,
    time::Duration,
};
use tokio::{
    io::{self, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    runtime,
    sync::Notify,
    task::spawn_blocking,
    time::timeout,
};

#[derive(Clone, Copy, Default)]
pub enum Lookup {
    /// Use only the sharing server’s relay.
    None,
    /// Use iroh’s public servers for QUIC address discovery only.
    #[default]
    Iroh,
}

const ALPN: &[u8] = b"moss/1";
const TEN: Duration = Duration::from_secs(10);
type Stream = (SendStream, RecvStream);

fn runtime() -> io::Result<runtime::Runtime> {
    runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(16)
        .enable_all()
        .build()
}

#[derive(Clone, Debug)]
struct SystemDns(Option<(String, SocketAddr)>);

type Answer<T> = Pin<Box<dyn Future<Output = Result<BoxIter<T>, DnsError>> + Send>>;

impl SystemDns {
    fn lookup<T: Send + 'static>(
        &self,
        host: String,
        select: fn(IpAddr) -> Option<T>,
    ) -> Answer<T> {
        let fixed = self
            .0
            .as_ref()
            .filter(|(name, _)| name.eq_ignore_ascii_case(&host))
            .map(|(_, a)| a.ip());
        Box::pin(async move {
            let ips = if let Some(ip) = fixed {
                vec![ip]
            } else {
                // A cancelled DNS future cannot cancel an OS resolver call.
                static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(32);
                let Ok(slot) = SLOTS.try_acquire() else {
                    return Ok(Box::new(std::iter::empty()) as BoxIter<T>);
                };
                spawn_blocking(move || {
                    let _slot = slot;
                    (host.as_str(), 0)
                        .to_socket_addrs()
                        .into_iter()
                        .flatten()
                        .map(|a| a.ip())
                        .collect()
                })
                .await
                .unwrap_or_default()
            };
            Ok(Box::new(ips.into_iter().filter_map(select)) as BoxIter<T>)
        })
    }
}
impl Resolver for SystemDns {
    fn lookup_ipv4(&self, host: String) -> Answer<Ipv4Addr> {
        self.lookup(host, |ip| match ip {
            IpAddr::V4(a) => Some(a),
            _ => None,
        })
    }
    fn lookup_ipv6(&self, host: String) -> Answer<Ipv6Addr> {
        self.lookup(host, |ip| match ip {
            IpAddr::V6(a) => Some(a),
            _ => None,
        })
    }
    fn lookup_txt(&self, _: String) -> Answer<TxtRecordData> {
        Box::pin(async { Ok(Box::new(std::iter::empty()) as BoxIter<_>) })
    }
    fn clear_cache(&self) {}
    fn reset(&self) -> Box<dyn Resolver> {
        Box::new(self.clone())
    }
}

// In iroh 1.7 a successful address probe can also elect a home relay.
// QAD uses the host and separate UDP port. The native client cannot
// change a non-special scheme to wss, so it fails before dialing TCP.
// Sort these before https as iroh only probes the first five entries.
#[cfg(any(test, not(feature = "test-relay")))]
fn discovery_only(public: RelayMap) -> RelayMap {
    public
        .relays::<Vec<_>>()
        .into_iter()
        .filter_map(|relay| {
            let url = format!("discovery://{}/", relay.url.host_str()?)
                .parse()
                .ok()?;
            Some(RelayConfig::new(url, relay.quic.clone()))
        })
        .collect()
}

fn relays(lookup: Lookup, own: RelayConfig) -> RelayMap {
    let map = match lookup {
        Lookup::None => RelayMap::empty(),
        #[cfg(any(test, feature = "test-relay"))]
        Lookup::Iroh => panic!("Public lookup disabled in tests"),
        #[cfg(not(any(test, feature = "test-relay")))]
        Lookup::Iroh => discovery_only(RelayMode::Default.relay_map()),
    };
    map.insert(own.url.clone(), own.into());
    map
}

async fn endpoint(
    key: SecretKey,
    map: RelayMap,
    options: &NetworkClientOptions,
    ip: bool,
    listen: bool,
) -> io::Result<Endpoint> {
    let mut roots = CaTlsConfig::embedded();
    if let Some(pem) = &options.extra_root_pem {
        let bad = || {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Supply a trusted root certificate in PEM format.",
            )
        };
        let cert = CertificateDer::from_pem_slice(pem).map_err(|_| bad())?;
        rustls::RootCertStore::empty()
            .add(cert.clone())
            .map_err(|_| bad())?;
        roots = roots.with_extra_roots([cert]);
    }
    // The connection can fill a 20 ms gigabit pipe across several streams.
    const MIB: u32 = 1 << 20;
    let transport = QuicTransportConfig::builder()
        .max_concurrent_uni_streams(0u32.into())
        .max_concurrent_bidi_streams(if listen { 16u32 } else { 0 }.into())
        .stream_receive_window(MIB.into())
        .receive_window((4 * MIB).into())
        .send_window(4 * u64::from(MIB))
        .build();
    let mut report = NetReportConfig::minimal();
    // A relay-only listener needs HTTP latency to elect its home. With QAD
    // enabled we don't need to send HTTP probes to public relays.
    report.https_probes = matches!(options.lookup, Lookup::None);
    let mut builder = Endpoint::builder(presets::Minimal)
        .secret_key(key)
        .dns_resolver(DnsResolver::custom(SystemDns(options.resolve.clone())))
        .ca_tls_config(roots)
        .relay_mode(RelayMode::Custom(map))
        .portmapper_config(PortmapperConfig::Disabled)
        .net_report_config(report)
        .transport_config(transport);
    if listen {
        builder = builder.alpns(vec![ALPN.to_vec()]);
    }
    if !ip {
        builder = builder.clear_ip_transports();
    }
    #[cfg(any(test, feature = "test-relay"))]
    if ip {
        builder = builder
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::LOCALHOST, 0))
            .expect("loopback");
    }
    builder
        .bind()
        .await
        .map_err(|_| io::Error::other("Cannot open the sharing endpoint. Check network access."))
}

fn direct(conn: &Connection) -> bool {
    conn.paths().iter().any(|p| p.is_selected() && p.is_ip())
}

// The two copies share a single EOF notification. Before EOF an idle
// reader is fine. Afterwards, keep draining only while bytes are moving.
async fn next_chunk(
    reader: &mut (impl AsyncRead + Unpin),
    buf: &mut [u8],
    eof: &Notify,
    draining: &mut bool,
) -> io::Result<usize> {
    if !*draining {
        tokio::select! {
            biased;
            _ = eof.notified() => *draining = true,
            n = reader.read(buf) => {
                if matches!(n, Ok(0)) {
                    eof.notify_one();
                }
                return n;
            }
        }
    }
    timeout(TEN, reader.read(buf)).await?
}

// A stalled destination can hide EOF from the copy entirely. Renew
// the deadline on each partial write, even within a single large chunk.
async fn write_progress(
    writer: &mut (impl AsyncWrite + Unpin),
    mut bytes: &[u8],
) -> io::Result<()> {
    while !bytes.is_empty() {
        let n = timeout(TEN, writer.write(bytes)).await??;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[n..];
    }
    Ok(())
}

async fn copy_half(
    mut reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
    eof: &Notify,
) -> io::Result<()> {
    let mut buf = vec![0; 16384];
    let mut draining = false;
    loop {
        let n = next_chunk(&mut reader, &mut buf, eof, &mut draining).await?;
        if n == 0 {
            break;
        }
        write_progress(&mut writer, &buf[..n]).await?;
    }
    timeout(TEN, writer.shutdown()).await?
}

async fn bridge(
    socket: impl AsyncRead + AsyncWrite + Unpin,
    (mut tx, rx): Stream,
    conn: Connection,
) -> io::Result<()> {
    let (mut read, write) = io::split(socket);
    let eof = Notify::new();
    let upload = async {
        // iroh-relay refills its limiter only every 100 ms. Pace bulk
        // writes below that limit to leave room for ACKs and small streams.
        const RELAY_BYTES_PER_SECOND: usize = 12 << 20;
        let mut sent = 0;
        let mut start = tokio::time::Instant::now();
        let mut buf = vec![0; 64 * 1024];
        let mut draining = false;
        loop {
            let n = next_chunk(&mut read, &mut buf, &eof, &mut draining).await?;
            if n == 0 {
                break;
            }
            // Prefer writes that fit in a single packet over queued file data.
            tx.set_priority(i32::from(n <= 1024))?;
            write_progress(&mut tx, &buf[..n]).await?;
            sent += n;
            if sent >= buf.len() {
                if direct(&conn) {
                    tokio::task::yield_now().await;
                } else {
                    let interval =
                        Duration::from_secs_f64(sent as f64 / RELAY_BYTES_PER_SECOND as f64);
                    tokio::time::sleep_until(start + interval).await;
                }
                start = tokio::time::Instant::now();
                sent = 0;
            }
        }
        timeout(TEN, tx.shutdown()).await?
    };
    let download = copy_half(rx, write, &eof);
    tokio::select! {
        result = async { tokio::try_join!(upload, download) } => result.map(|_| ()),
        _ = conn.closed() => Ok(()),
    }
}

// Keep loopback-only binds and connection settings out of the public API.
#[cfg(test)]
mod connection_tests;

#[cfg(any(test, feature = "test-relay"))]
pub mod test_relay;
