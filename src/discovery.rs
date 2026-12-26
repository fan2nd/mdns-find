use anyhow::{Context, Result};
use mdns_sd::{DaemonEvent, ResolvedService, ServiceDaemon, ServiceEvent};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    time::Duration,
};
use tokio::sync::watch;
use tokio_stream::{StreamExt, StreamMap};
use url::Url;

const META: &str = "_services._dns-sd._udp.local.";

#[derive(Serialize, PartialEq)]
struct Service {
    name: String,
    kind: String,
    host: String,
    addresses: Vec<IpAddr>,
    port: u16,
    txt: Vec<String>,
    url: Option<String>,
}

fn link(kind: &str, host: &str, port: u16, path: &str) -> Option<String> {
    let scheme = match kind {
        "_https._tcp" => "https",
        "_http._tcp" | "_vault._tcp" | "_labelprinter._tcp" => "http",
        _ => return None,
    };
    if port == 0 || host.is_empty() {
        return None;
    }
    let mut url = Url::parse(&format!("{scheme}://localhost/")).ok()?;
    url.set_host(Some(host)).ok()?;
    url.set_port(Some(port)).ok()?;
    if path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
    {
        let target = url.join(path).ok()?;
        if target.origin() == url.origin() {
            url = target;
        }
    }
    Some(url.into())
}

impl From<ResolvedService> for Service {
    fn from(info: ResolvedService) -> Self {
        let kind = info.ty_domain.to_ascii_lowercase();
        let kind = kind.trim_end_matches(".local.").to_string();
        let name = info
            .fullname
            .strip_suffix(&info.ty_domain)
            .unwrap_or(&info.fullname)
            .trim_end_matches('.')
            .to_string();
        let unique: BTreeSet<_> = info.addresses.iter().map(|a| a.to_ip_addr()).collect();
        let mut addresses: Vec<_> = unique.into_iter().collect();
        addresses.sort_by_key(|ip| (ip.is_loopback() || ip.is_unspecified(), ip.is_ipv6()));
        let host = info.host.trim_end_matches('.').to_string();
        let mut target = host.clone();
        // HTTP works even on clients without a .local resolver. Keep DNS for HTTPS certificate matching.
        if kind != "_https._tcp"
            && let Some(ip) = addresses
                .first()
                .filter(|ip| ip.is_ipv4() && !ip.is_loopback() && !ip.is_unspecified())
        {
            target = ip.to_string();
        }
        let url = addresses
            .iter()
            .any(|ip| !ip.is_loopback() && !ip.is_unspecified())
            .then(|| {
                link(
                    &kind,
                    &target,
                    info.port,
                    info.get_property_val_str("path").unwrap_or("/"),
                )
            })
            .flatten();
        let txt = info
            .txt_properties
            .iter()
            .map(ToString::to_string)
            .collect();
        Self {
            name,
            kind,
            host,
            addresses,
            port: info.port,
            txt,
            url,
        }
    }
}

#[derive(Serialize, Default)]
struct Snapshot {
    services: BTreeMap<String, Service>,
    error: bool,
}

impl Snapshot {
    fn update(&mut self, event: ServiceEvent) -> bool {
        match event {
            ServiceEvent::ServiceResolved(info) => {
                let id = info.fullname.to_ascii_lowercase();
                let service = Service::from(*info);
                if self.services.get(&id) == Some(&service) {
                    return false;
                }
                self.services.insert(id, service);
                true
            }
            ServiceEvent::ServiceRemoved(_, id) => {
                self.services.remove(&id.to_ascii_lowercase()).is_some()
            }
            _ => false,
        }
    }
}

fn publish(tx: &watch::Sender<String>, snapshot: &Snapshot) {
    tx.send_replace(serde_json::to_string(snapshot).unwrap());
}

async fn browse(daemon: &ServiceDaemon, tx: &watch::Sender<String>) -> Result<()> {
    let monitor = daemon.monitor()?;
    let mut streams = StreamMap::new();
    streams.insert(META.to_owned(), daemon.browse(META)?.into_stream());
    let mut snapshot = Snapshot::default();
    publish(tx, &snapshot);
    loop {
        tokio::select! {
            event=monitor.recv_async()=>match event? {
                DaemonEvent::Error(err)=>return Err(err.into()),
                DaemonEvent::IpAdd(_)|DaemonEvent::IpDel(_)=>return Ok(()),
                _=>{}
            },
            next=streams.next()=>{
                let (source,event)=next.context("mDNS 监听结束")?;
                if source==META {
                    if let ServiceEvent::ServiceFound(_,kind)=event {
                        let kind=kind.to_ascii_lowercase();
                        if !streams.contains_key(&kind) && (kind.ends_with("._tcp.local.")||kind.ends_with("._udp.local.")){
                            streams.insert(kind.clone(),daemon.browse(&kind)?.into_stream());
                        }
                    }
                } else if snapshot.update(event) {publish(tx,&snapshot);}
            }
        }
    }
}

pub fn start() -> watch::Receiver<String> {
    let (tx, rx) = watch::channel(serde_json::to_string(&Snapshot::default()).unwrap());
    tokio::spawn(async move {
        loop {
            let result = match ServiceDaemon::new() {
                Ok(daemon) => {
                    let result = browse(&daemon, &tx).await;
                    let _ = daemon.shutdown();
                    result
                }
                Err(err) => Err(err.into()),
            };
            if let Err(err) = result {
                eprintln!("mDNS: {err:#}");
                publish(
                    &tx,
                    &Snapshot {
                        error: true,
                        ..Default::default()
                    },
                );
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    });
    rx
}

#[test]
fn navigation_preserves_authority() {
    for path in [
        "//evil.test",
        "/\\evil.test",
        "/\t/evil.test",
        "javascript:alert(1)",
    ] {
        assert_eq!(
            link("_vault._tcp", "box.local", 8090, path).as_deref(),
            Some("http://box.local:8090/")
        );
    }
    assert_eq!(
        link("_https._tcp", "box.local", 443, "/ui?q=1").as_deref(),
        Some("https://box.local/ui?q=1")
    );
    assert!(link("_ssh._tcp", "box.local", 22, "/").is_none());
}

#[test]
fn live_catalog_handles_local_addresses_and_withdrawal() {
    let resolve = |kind: &str, port, ips: &str| {
        let info = mdns_sd::ServiceInfo::new(
            kind,
            "Example",
            "box.local.",
            ips,
            port,
            &[("path", "/home")][..],
        )
        .unwrap();
        ServiceEvent::ServiceResolved(Box::new(info.as_resolved_service()))
    };
    let mut state = Snapshot::default();
    let http = "_http._tcp.local.";
    let id = "example._http._tcp.local.";
    let ips = "127.0.0.1,192.168.1.20,::1,192.168.1.20";
    assert!(state.update(resolve(http, 8080, ips)));
    assert!(!state.update(resolve(http, 8080, ips)));
    let row = &state.services[id];
    assert_eq!(row.addresses.len(), 3);
    assert_eq!(row.addresses[0].to_string(), "192.168.1.20");
    assert_eq!(row.url.as_deref(), Some("http://192.168.1.20:8080/home"));
    assert!(state.update(resolve("_ssh._tcp.local.", 22, ips)));
    assert!(state.update(resolve(http, 8081, "127.0.0.1")));
    assert!(state.services[id].url.is_none());
    assert_eq!(state.services.len(), 2);
    assert!(state.update(ServiceEvent::ServiceRemoved(http.into(), id.to_uppercase())));
    assert_eq!(state.services.len(), 1);
    assert_eq!(state.services.values().next().unwrap().kind, "_ssh._tcp");
}
