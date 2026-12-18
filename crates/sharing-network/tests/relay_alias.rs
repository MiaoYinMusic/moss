//! Check relay aliases with local DNS answers.

#[path = "../src/test_relay.rs"]
mod support;
use iroh::{
    Endpoint, EndpointAddr, NetReportConfig, RelayConfig, RelayMode,
    dns::{BoxIter, DnsError, DnsResolver, Resolver, TxtRecordData},
    endpoint::{PortmapperConfig, presets},
};
use iroh_relay::{server, tls::CaTlsConfig};
use rustls_pki_types::{CertificateDer, pem::PemObject};
use std::{
    net::{Ipv4Addr, Ipv6Addr},
    pin::Pin,
    time::Duration,
};

#[derive(Debug, Clone)]
struct Local;
type Answer<T> = Pin<Box<dyn Future<Output = Result<BoxIter<T>, DnsError>> + Send>>;
impl Resolver for Local {
    fn lookup_ipv4(&self, host: String) -> Answer<Ipv4Addr> {
        assert_eq!(host.trim_end_matches('.'), support::NAME);
        Box::pin(async { Ok(Box::new(std::iter::once(Ipv4Addr::LOCALHOST)) as BoxIter<_>) })
    }
    fn lookup_ipv6(&self, _: String) -> Answer<Ipv6Addr> {
        Box::pin(async { Ok(Box::new(std::iter::empty()) as BoxIter<_>) })
    }
    fn lookup_txt(&self, _: String) -> Answer<TxtRecordData> {
        Box::pin(async { Ok(Box::new(std::iter::empty()) as BoxIter<_>) })
    }
    fn clear_cache(&self) {}
    fn reset(&self) -> Box<dyn Resolver> {
        Box::new(self.clone())
    }
}

#[tokio::test]
async fn aliases() {
    let mut config = server::ServerConfig::default();
    config.relay = Some(server::RelayConfig::new((Ipv4Addr::LOCALHOST, 0)));
    let relay = server::Server::spawn(config).await.unwrap();
    let entrance = support::Entrance::start(relay.http_addr().unwrap());
    let url = format!("https://{}:{}", support::NAME, entrance.addr.port())
        .parse::<iroh::RelayUrl>()
        .unwrap();
    let bind = |url| {
        let mut report = NetReportConfig::minimal();
        report.https_probes = true;
        Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .alpns(vec![b"moss/1".to_vec()])
            .ca_tls_config(CaTlsConfig::embedded().with_extra_roots([
                CertificateDer::from_pem_slice(support::certificate()).unwrap(),
            ]))
            .dns_resolver(DnsResolver::custom(Local))
            .portmapper_config(PortmapperConfig::Disabled)
            .net_report_config(report)
            .relay_mode(RelayMode::Custom(RelayConfig::new(url, None).into()))
            .bind()
    };
    let door = bind(
        format!("http://{}", relay.http_addr().unwrap())
            .parse()
            .unwrap(),
    )
    .await
    .unwrap();
    let client = bind(url.clone()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        door.online().await;
        tokio::join!(
            async {
                let c = door.accept().await.unwrap().await.unwrap();
                let (mut tx, mut rx) = c.accept_bi().await.unwrap();
                tokio::io::copy(&mut rx, &mut tx).await.unwrap();
                tx.finish().unwrap();
                let _ = tx.stopped().await;
            },
            async {
                let c = client
                    .connect(EndpointAddr::new(door.id()).with_relay_url(url), b"moss/1")
                    .await
                    .unwrap();
                let (mut tx, mut rx) = c.open_bi().await.unwrap();
                tx.write_all(b"hi").await.unwrap();
                tx.finish().unwrap();
                assert_eq!(rx.read_to_end(10).await.unwrap(), b"hi");
            }
        );
    })
    .await
    .unwrap();
}
