use super::owner::{Listener, Sockets};
use crate::discovery::{Service, Snapshot};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::sync::watch;
use url::Url;

#[derive(Default, PartialEq)]
pub(crate) struct Directory {
    pub json: String,
    own: HashSet<String>,
    routes: HashMap<String, Option<Listener>>,
}

pub(crate) type Routes = watch::Receiver<Arc<Directory>>;

#[derive(Debug, PartialEq)]
pub(super) enum Destination {
    Home,
    Unknown,
    Offline,
    Proxy(Listener),
}

impl Directory {
    pub(super) fn destination(&self, host: &str) -> Destination {
        if self.own.contains(host) {
            return Destination::Home;
        }
        match self.routes.get(host) {
            None => Destination::Unknown,
            Some(None) => Destination::Offline,
            Some(Some(listener)) => Destination::Proxy(*listener),
        }
    }
}

pub(super) fn domain(name: &str) -> bool {
    name.len() <= 253
        && name.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

#[derive(Default)]
struct Machine {
    local_name: Option<String>,
    names: HashSet<String>,
    ips: HashSet<IpAddr>,
    sockets: Sockets,
}

impl Machine {
    fn read() -> Self {
        let mut names = HashSet::from(["localhost".into(), "127.0.0.1".into(), "::1".into()]);
        let mut local_name = None;
        if let Ok(host) = hostname::get() {
            let host = host
                .to_string_lossy()
                .trim_end_matches('.')
                .to_ascii_lowercase();
            let name = format!("{}.local", host.split('.').next().unwrap());
            names.insert(name.clone());
            local_name = Some(name);
            names.insert(host);
        }
        #[cfg(target_os = "macos")]
        if let Ok(output) = std::process::Command::new("/usr/sbin/scutil")
            .args(["--get", "LocalHostName"])
            .output()
            && output.status.success()
        {
            let name = format!(
                "{}.local",
                String::from_utf8_lossy(&output.stdout)
                    .trim()
                    .to_ascii_lowercase()
            );
            names.insert(name.clone());
            local_name = Some(name);
        }
        let mut ips = HashSet::new();
        if let Ok(interfaces) = if_addrs::get_if_addrs() {
            for iface in interfaces {
                names.insert(iface.ip().to_string());
                if iface.is_oper_up() && usable(iface.ip()) {
                    ips.insert(iface.ip());
                }
            }
        }
        Self {
            local_name: local_name.filter(|name| domain(name)),
            names,
            ips,
            sockets: Sockets::read(None).unwrap_or_default(),
        }
    }

    fn candidate(&self, s: &Service) -> Result<Listener, &'static str> {
        if matches!(s.port, 0 | 80 | 443) {
            return Err("端口不可代理");
        }
        let mut candidate: Option<Listener> = None;
        for ip in s.addresses.iter().copied().filter(|ip| usable(*ip)) {
            if !self.ips.contains(&ip) {
                return Err("含非本机地址");
            }
            let address = SocketAddr::new(ip, s.port);
            if let Some(pid) = self.sockets.owner(address) {
                if candidate.is_some_and(|l| l.pid != pid) {
                    return Err("监听进程冲突");
                }
                candidate.get_or_insert(Listener { address, pid });
            }
        }
        candidate.ok_or("未确认本机监听进程")
    }
}

// Build alternatives only after route validation. A rejected route must stay disabled.
fn navigation(s: &mut Service, local_name: Option<&str>) {
    let Some(mut url) = s.url.as_deref().and_then(|v| Url::parse(v).ok()) else {
        return;
    };
    if url.scheme() == "https" {
        // Keep the certificate hostname.
        s.links.application = s.url.clone();
        return;
    }
    if s.proxy.is_some() {
        s.links.proxy = s.url.clone();
    }
    if url.set_port(Some(s.port)).is_err() {
        return;
    }
    if let Some(ip) = s.addresses.iter().copied().find(|ip| usable(*ip))
        && url.set_ip_host(ip).is_ok()
    {
        s.links.ip = Some(url.to_string());
    }
    if domain(&s.host)
        && s.host.to_ascii_lowercase().ends_with(".local")
        && url.set_host(Some(&s.host)).is_ok()
    {
        s.links.application = Some(url.to_string());
    }
    if s.links.proxy.is_some()
        && let Some(name) = local_name
        && url.set_host(Some(name)).is_ok()
    {
        s.links.machine = Some(url.into());
    }
    if s.links.ip.is_none() && s.links.application.is_none() && s.links.proxy.is_none() {
        s.links.application = s.url.clone();
    }
}

fn usable(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => {
            !a.is_loopback()
                && !a.is_unspecified()
                && !a.is_link_local()
                && !a.is_multicast()
                && !a.is_broadcast()
        }
        IpAddr::V6(a) => {
            !a.is_loopback()
                && !a.is_unspecified()
                && !a.is_unicast_link_local()
                && !a.is_multicast()
        }
    }
}

#[derive(Default)]
struct Registry {
    // Keep a withdrawn hostname distinguishable from a domain we never served.
    known: HashSet<String>,
    pins: HashMap<String, Listener>,
}

impl Registry {
    fn build(&mut self, mut snapshot: Snapshot, machine: Machine) -> Directory {
        let mut counts = HashMap::new();
        for s in snapshot.services.values().filter(|s| s.explicit_http) {
            *counts.entry(s.host.to_ascii_lowercase()).or_insert(0usize) += 1;
        }
        let mut routes = HashMap::new();
        self.pins.retain(|id, _| snapshot.services.contains_key(id));
        for (id, s) in &mut snapshot.services {
            let host = s.host.to_ascii_lowercase();
            if !s.explicit_http
                || !host.ends_with(".local")
                || !domain(&host)
                || machine.names.contains(&host)
            {
                continue;
            }
            if !s.addresses.iter().any(|ip| machine.ips.contains(ip)) {
                continue;
            }
            let target = if counts[&host] > 1 {
                Err("域名冲突")
            } else {
                machine.candidate(s)
            };
            let result = target.and_then(|target| {
                if let Some(previous) = self.pins.get(id)
                    && previous.address == target.address
                    && previous.pid != target.pid
                {
                    return Err("端口归属变化，等待重新发现");
                }
                let mut url =
                    Url::parse(s.url.as_deref().ok_or("入口无效")?).map_err(|_| "入口无效")?;
                url.set_host(Some(&host)).map_err(|_| "域名无效")?;
                url.set_port(None).map_err(|_| "端口无效")?;
                self.pins.insert(id.clone(), target);
                self.known.insert(host.clone());
                routes.insert(host.clone(), Some(target));
                s.url = Some(url.into());
                Ok("HTTP 代理已绑定")
            });
            s.proxy = Some(match result {
                Ok(status) => status,
                Err(reason) => {
                    routes.insert(host, None);
                    s.url = None;
                    reason
                }
            });
        }
        for service in snapshot.services.values_mut() {
            navigation(service, machine.local_name.as_deref());
        }
        for host in &self.known {
            routes.entry(host.clone()).or_insert(None);
        }
        Directory {
            own: machine.names,
            routes,
            json: serde_json::to_string(&snapshot).unwrap(),
        }
    }
}

pub(crate) async fn start(mut discovery: watch::Receiver<Snapshot>) -> anyhow::Result<Routes> {
    let mut registry = Registry::default();
    let machine = tokio::task::spawn_blocking(Machine::read).await?;
    let initial = registry.build(discovery.borrow_and_update().clone(), machine);
    let (tx, rx) = watch::channel(Arc::new(initial));
    tokio::spawn(async move {
        loop {
            tokio::select! {
                result=discovery.changed()=>if result.is_err(){break},
                _=tokio::time::sleep(Duration::from_secs(5))=>{}
            }
            let snapshot = discovery.borrow_and_update().clone();
            let machine = tokio::task::spawn_blocking(Machine::read)
                .await
                .unwrap_or_default();
            if discovery.has_changed().unwrap_or(false) {
                continue;
            }
            let next = registry.build(snapshot, machine);
            if **tx.borrow() != next {
                tx.send_replace(Arc::new(next));
            }
        }
    });
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::Service;
    use mdns_sd::ServiceInfo;

    fn service(host: &str, ip: &str, port: u16, txt: &[(&str, &str)]) -> Service {
        Service::from(
            ServiceInfo::new("_demo._tcp.local.", "Demo", host, ip, port, txt)
                .unwrap()
                .as_resolved_service(),
        )
    }
    fn machine(pid: u32) -> Machine {
        let mut sockets = Sockets::default();
        for port in [3000, 4000, 80, 443] {
            sockets.listeners.push(Listener {
                pid,
                address: SocketAddr::from(([0, 0, 0, 0], port)),
            })
        }
        Machine {
            local_name: Some("test.local".into()),
            names: HashSet::from(["test.local".into()]),
            ips: HashSet::from(["192.168.1.1".parse().unwrap()]),
            sockets,
        }
    }
    #[test]
    fn lifecycle_conflict_reuse_and_recovery() {
        let mut registry = Registry::default();
        let mut data = Snapshot::default();
        let make = |port| {
            service(
                "Box.local.",
                "192.168.1.1",
                port,
                &[("scheme", "http"), ("path", "/ui?q=42")],
            )
        };
        let build = |registry: &mut Registry, data: &Snapshot, pid| {
            registry.build(data.clone(), machine(pid))
        };
        data.services.insert("a".into(), make(3000));
        let dir = build(&mut registry, &data, 3100);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&dir.json).unwrap()["services"]["a"]["url"],
            "http://box.local/ui?q=42"
        );
        let links = |dir: &Directory| {
            serde_json::from_str::<serde_json::Value>(&dir.json).unwrap()["services"]["a"]["links"]
                .clone()
        };
        assert_eq!(
            links(&dir),
            serde_json::json!({
                "ip": "http://192.168.1.1:3000/ui?q=42",
                "application": "http://box.local:3000/ui?q=42",
                "machine": "http://test.local:3000/ui?q=42",
                "proxy": "http://box.local/ui?q=42"
            })
        );
        assert_eq!(dir.destination("no.local"), Destination::Unknown);
        assert_eq!(dir.destination("test.local"), Destination::Home);
        assert_eq!(
            build(&mut registry, &data, 3101).destination("box.local"),
            Destination::Offline
        );
        data.services.insert("b".into(), make(4000));
        assert_eq!(
            build(&mut registry, &data, 3100).destination("box.local"),
            Destination::Offline
        );
        assert!(
            links(&build(&mut registry, &data, 3100))
                .as_object()
                .unwrap()
                .values()
                .all(|v| v.is_null())
        );
        data.services.remove("b");
        data.services.insert("a".into(), make(4000));
        let dir = build(&mut registry, &data, 3100);
        assert_eq!(links(&dir)["machine"], "http://test.local:4000/ui?q=42");
        assert!(
            matches!(dir.destination("box.local"),Destination::Proxy(t) if t.address.port()==4000)
        );
        assert_eq!(
            registry
                .build(Snapshot::default(), machine(3100))
                .destination("box.local"),
            Destination::Offline
        );
        assert!(
            matches!(build(&mut registry,&data,3101).destination("box.local"),Destination::Proxy(t) if t.pid==3101)
        );
    }
    #[test]
    fn remote_services_keep_direct_links_without_machine_aliases() {
        let mut data = Snapshot::default();
        for scheme in ["http", "https"] {
            data.services.insert(
                scheme.into(),
                service(
                    "remote.local.",
                    "192.168.1.42",
                    3000,
                    &[("scheme", scheme), ("path", "/ui/")],
                ),
            );
        }
        let dir = Registry::default().build(data, machine(3100));
        let json: serde_json::Value = serde_json::from_str(&dir.json).unwrap();
        let services = &json["services"];
        assert_eq!(
            services["http"]["links"],
            serde_json::json!({
                "ip": "http://192.168.1.42:3000/ui/",
                "application": "http://remote.local:3000/ui/",
                "machine": null, "proxy": null
            })
        );
        assert_eq!(
            services["https"]["links"],
            serde_json::json!({
                "ip": null, "application": "https://remote.local:3000/ui/",
                "machine": null, "proxy": null
            })
        );
    }

    #[test]
    fn reject_invalid_targets_and_keep_legacy_direct() {
        for (ip, port, scheme) in [
            ("127.0.0.1", 3000, "http"),
            ("192.168.1.42", 3000, "http"),
            ("192.168.1.1,192.168.1.2", 3000, "http"),
            ("192.168.1.1", 80, "http"),
            ("192.168.1.1", 443, "http"),
            ("192.168.1.1", 3000, "https"),
            ("192.168.1.1", 3000, ""),
        ] {
            let mut data = Snapshot::default();
            let mut txt = vec![("path", "/")];
            if !scheme.is_empty() {
                txt.push(("scheme", scheme))
            }
            data.services
                .insert("x".into(), service("app.local.", ip, port, &txt));
            let dir = Registry::default().build(data, machine(3100));
            assert!(!matches!(
                dir.destination("app.local"),
                Destination::Proxy(_)
            ));
            if scheme.is_empty() {
                assert!(dir.json.contains("http://192.168.1.1:3000/"))
            }
        }
    }
}
