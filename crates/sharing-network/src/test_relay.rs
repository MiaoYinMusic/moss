//! Loopback stand-in for a TLS terminator. One disposable key per test process.

use std::fs;
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::thread;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
};

use rustls::{ServerConfig, ServerConnection};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};

pub const NAME: &str = "relay.moss.test";
struct Credentials {
    cert: Vec<u8>,
    key: Vec<u8>,
}

static CREDENTIALS: OnceLock<Option<Credentials>> = OnceLock::new();

fn credentials() -> &'static Credentials {
    CREDENTIALS
        .get_or_init(generate)
        .as_ref()
        .expect("Install openssl to run the TLS relay tests.")
}

fn generate() -> Option<Credentials> {
    let folder = std::env::temp_dir().join(format!("moss-door-tls-{}", std::process::id()));
    // An earlier process with the same number may have left one behind.
    let _ = fs::remove_dir_all(&folder);
    #[cfg_attr(windows, expect(unused_mut))]
    let mut new = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut new, 0o700);
    new.create(&folder).unwrap();
    // A config file also works with the LibreSSL shipped with macOS.
    fs::write(
        folder.join("openssl.cnf"),
        "[req]
prompt = no
distinguished_name = name
x509_extensions = extensions
[name]
CN = relay.moss.test
[extensions]
subjectAltName = DNS:relay.moss.test
basicConstraints = critical,CA:FALSE
extendedKeyUsage = serverAuth
",
    )
    .unwrap();
    let result = Command::new("openssl")
        .current_dir(&folder)
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "1",
            "-config",
            "openssl.cnf",
            "-keyout",
            "key.pem",
        ])
        .output();
    let key = fs::read(folder.join("key.pem"));
    fs::remove_dir_all(folder).unwrap();
    let output = match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        other => other.unwrap(),
    };
    assert!(
        output.status.success(),
        "openssl failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Some(Credentials {
        cert: output.stdout,
        key: key.unwrap(),
    })
}

pub fn certificate() -> &'static [u8] {
    &credentials().cert
}

pub(crate) fn server_config() -> Arc<ServerConfig> {
    with_cert(CertificateDer::from_pem_slice(certificate()).unwrap())
}

fn with_cert(cert: CertificateDer<'static>) -> Arc<ServerConfig> {
    let config = ServerConfig::builder_with_provider(iroh_relay::tls::default_provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert],
            PrivateKeyDer::from_pem_slice(&credentials().key).unwrap(),
        )
        .unwrap();
    Arc::new(config)
}

pub struct Entrance {
    pub addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Entrance {
    pub fn start(backend: SocketAddr) -> Self {
        assert!(backend.ip().is_loopback());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let (stop, mut quit) = oneshot::channel();
        let config = server_config();
        let worker = thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let listener = TcpListener::from_std(listener).unwrap();
                loop {
                    let (socket, _) = tokio::select! {
                        _ = &mut quit => return,
                        accepted = listener.accept() => accepted.unwrap(),
                    };
                    let tls = ServerConnection::new(config.clone()).unwrap();
                    tokio::spawn(forward(socket, tls, backend));
                }
            })
        });
        Self {
            addr,
            stop: Some(stop),
            worker: Some(worker),
        }
    }
}

impl Drop for Entrance {
    fn drop(&mut self) {
        let _ = self.stop.take().unwrap().send(());
        self.worker.take().unwrap().join().unwrap();
    }
}

async fn forward(
    mut socket: TcpStream,
    mut tls: ServerConnection,
    backend: SocketAddr,
) -> io::Result<()> {
    socket.set_nodelay(true)?;
    let mut plain = TcpStream::connect(backend).await?;
    plain.set_nodelay(true)?;
    let mut up = vec![0; 16384];
    let mut down = vec![0; 16384];
    let mut output = Vec::new();
    let mut done = false;
    loop {
        tokio::select! {
            read = socket.read(&mut up) => {
                let n = read?;
                if n == 0 { return Ok(()); }
                let mut input = &up[..n];
                while !input.is_empty() {
                    tls.read_tls(&mut input)?;
                    tls.process_new_packets().map_err(io::Error::other)?;
                    while let Ok(n) = tls.reader().read(&mut down) {
                        if n == 0 { return Ok(()); }
                        plain.write_all(&down[..n]).await?;
                    }
                }
            }
            read = plain.read(&mut down), if !tls.is_handshaking() => {
                let n = read?;
                if n == 0 {
                    tls.send_close_notify();
                    done = true;
                } else {
                    tls.writer().write_all(&down[..n])?;
                }
            }
        }
        while tls.wants_write() {
            tls.write_tls(&mut output)?;
        }
        socket.write_all(&output).await?;
        output.clear();
        if done {
            return Ok(());
        }
    }
}
