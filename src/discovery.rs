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

#[derive(Clone, Default, Serialize, PartialEq)]
pub(crate) struct Links {
    pub ip: Option<String>,
    pub application: Option<String>,
    pub machine: Option<String>,
    pub proxy: Option<String>,
}

#[derive(Clone, Serialize, PartialEq)]
pub(crate) struct Service {
    name: String,
    pub(crate) host: String,
    kind: String,
    pub(crate) addresses: Vec<IpAddr>,
    pub(crate) port: u16,
    txt: Vec<String>,
    pub(crate) links: Links,
    pub(crate) url: Option<String>,
    #[serde(skip)]
    pub(crate) explicit_http: bool,
    pub(crate) proxy: Option<&'static str>,
}

fn web_scheme(kind: &str, scheme: Option<&str>, has_path: bool) -> Option<&'static str> {
    match kind {
        "_https._tcp" => Some("https"),
        "_http._tcp" => Some("http"),
        _ => match scheme {
            Some(value) if value.eq_ignore_ascii_case("https") => Some("https"),
            Some(value) if value.eq_ignore_ascii_case("http") => Some("http"),
            None if has_path => Some("http"),
            _ => None,
        },
    }
}

fn link(kind: &str, info: &ResolvedService, addresses: &[IpAddr]) -> Option<String> {
    let path = info.get_property_val_str("path").filter(|p| {
        p.starts_with('/')
            && !p.starts_with("//")
            && !p.contains('\\')
            && !p.chars().any(char::is_control)
    });
    let scheme = web_scheme(kind, info.get_property_val_str("scheme"), path.is_some())?;
    let ip = addresses
        .first()
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())?;
    if info.port == 0 {
        return None;
    }
    let mut url = Url::parse(&format!("{scheme}://localhost/")).ok()?;
    // HTTP can use IPv4 without a .local resolver. HTTPS needs the advertised certificate name.
    if scheme == "http" && ip.is_ipv4() {
        url.set_ip_host(*ip).ok()?;
    } else {
        url.set_host(Some(info.host.trim_end_matches('.'))).ok()?;
    }
    url.set_port(Some(info.port)).ok()?;
    if let Some(path) = path {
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
        let name = mdns_sd::instance_name_unescaped(&info.fullname);
        let unique: BTreeSet<_> = info.addresses.iter().map(|a| a.to_ip_addr()).collect();
        let mut addresses: Vec<_> = unique.into_iter().collect();
        addresses.sort_by_key(|ip| (ip.is_loopback() || ip.is_unspecified(), ip.is_ipv6()));
        let host = info.host.trim_end_matches('.').to_string();
        let url = link(&kind, &info, &addresses);
        let explicit_http = kind.ends_with("._tcp")
            && web_scheme(&kind, info.get_property_val_str("scheme"), false) == Some("http");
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
            links: Links::default(),
            url,
            explicit_http,
            proxy: None,
        }
    }
}

#[derive(Clone, Serialize, Default)]
pub(crate) struct Snapshot {
    pub(crate) services: BTreeMap<String, Service>,
    pub(crate) error: bool,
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

fn publish(tx: &watch::Sender<Snapshot>, snapshot: &Snapshot) {
    tx.send_replace(snapshot.clone());
}

async fn browse(daemon: &ServiceDaemon, tx: &watch::Sender<Snapshot>) -> Result<()> {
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

pub fn start() -> watch::Receiver<Snapshot> {
    let (tx, rx) = watch::channel(Snapshot::default());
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

#[cfg(test)]
fn advertised_url(kind: &str, txt: &[(&str, &str)]) -> Option<String> {
    let info = mdns_sd::ServiceInfo::new(
        &format!("{kind}.local."),
        "Example",
        "box.local.",
        "192.168.1.20",
        8090,
        txt,
    )
    .unwrap();
    Service::from(info.as_resolved_service()).url
}

#[test]
fn web_navigation_uses_type_then_scheme_then_path() {
    let custom = "_example._tcp";
    let http = Some("http://192.168.1.20:8090/");
    let https = Some("https://box.local:8090/");
    assert_eq!(
        advertised_url("_http._tcp", &[("scheme", "https")]).as_deref(),
        http
    );
    assert_eq!(
        advertised_url("_https._tcp", &[("scheme", "http")]).as_deref(),
        https
    );
    assert_eq!(
        advertised_url("_ethercatmaster._tcp", &[("scheme", "http"), ("path", "/")]).as_deref(),
        http
    );
    assert_eq!(
        advertised_url(custom, &[("scheme", "HTTPS")]).as_deref(),
        https
    );
    assert_eq!(
        advertised_url(custom, &[("path", "/ui?q=1")]).as_deref(),
        Some("http://192.168.1.20:8090/ui?q=1")
    );
    assert!(advertised_url(custom, &[("scheme", "ftp"), ("path", "/")]).is_none());
    assert!(advertised_url("_vault._tcp", &[]).is_none());
    assert!(advertised_url("_ssh._tcp", &[]).is_none());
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
            advertised_url("_example._tcp", &[("scheme", "https"), ("path", path)]).as_deref(),
            Some("https://box.local:8090/")
        );
        assert!(advertised_url("_example._tcp", &[("path", path)]).is_none());
    }
}

#[test]
fn live_catalog_handles_local_addresses_and_withdrawal() {
    let resolve = |kind: &str, port, ips: &str| {
        let info = mdns_sd::ServiceInfo::new(
            kind,
            r"Example.1\office",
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
    let id = r"example\.1\\office._http._tcp.local.";
    let ips = "127.0.0.1,192.168.1.20,::1,192.168.1.20";
    assert!(state.update(resolve(http, 8080, ips)));
    assert!(!state.update(resolve(http, 8080, ips)));
    let row = &state.services[id];
    assert_eq!(row.name, r"Example.1\office");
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
