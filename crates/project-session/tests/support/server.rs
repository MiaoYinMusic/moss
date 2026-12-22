//! A sharing server for the tests, on 127.0.0.1. Apart from `support.rs`, which also the
//! crates without moss-sharing use. Say `mod support;` and `mod test_server;` side by side,
//! the second with `#[path = "support/server.rs"]`.
#![allow(dead_code)]

use std::cell::RefCell;
use std::rc::Rc;

use moss_project_session::SavedServer;

use super::support::{Rig, TempFolder};

/// A sharing server on 127.0.0.1, see [`Rig::use_server`].
pub struct TestServer {
    /// The way in from the internet. None after [`TestServer::stop`], and on loopback.
    relay: RefCell<Option<moss_sharing::test_relay::Relay>>,
    tls: Option<moss_sharing::TlsOptions>,
    /// What Settings → Sharing has.
    saved: SavedServer,
    server: moss_sharing::Server,
    // Last, so that it goes when nothing uses it any more.
    _folder: TempFolder,
}

impl TestServer {
    /// As on the internet: behind TLS, with a name.
    pub fn start() -> Rc<Self> {
        let folder = TempFolder::new("server");
        let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
        let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
        let saved = SavedServer::parse(&relay.address().to_string(), "").unwrap();
        Rc::new(Self {
            tls: Some(relay.options()),
            relay: RefCell::new(Some(relay)),
            saved,
            server,
            _folder: folder,
        })
    }

    /// Without TLS, as in the stories. The settings take it only as a link with its key.
    pub fn on_loopback() -> Rc<Self> {
        let folder = TempFolder::new("server");
        let key = [0x5e; 32];
        let server = moss_sharing::Server::start_with_key(folder.path(), 0, Some(key)).unwrap();
        let link = moss_sharing::ServerLink {
            address: server.address().into(),
            key,
        };
        Rc::new(Self {
            relay: RefCell::default(),
            tls: None,
            saved: link.into(),
            server,
            _folder: folder,
        })
    }

    /// Nobody reaches the server behind TLS any more, as when the internet is away.
    pub fn stop(&self) {
        assert!(self.relay.take().is_some(), "only one behind TLS can stop");
    }
}

impl Rig {
    /// Trusts the server, and adds it in the settings. If it is the first one there, Share
    /// takes projects to it. The person keeps it running.
    pub fn use_server(&mut self, server: &Rc<TestServer>) {
        if let Some(tls) = &server.tls {
            self.profile.set_tls_options(tls.clone());
        }
        self.profile.add_server(server.saved.clone()).unwrap();
        self.server = Some(server.clone());
    }
}
