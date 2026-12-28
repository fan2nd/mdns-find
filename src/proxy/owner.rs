//! Verify the actual server side of a TCP connection, not just the advertised port.
use std::{net::SocketAddr, process::Command};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Listener {
    pub pid: u32,
    pub address: SocketAddr,
}

#[derive(Default)]
pub(super) struct Sockets {
    pub listeners: Vec<Listener>,
    connections: Vec<(u32, SocketAddr, SocketAddr)>,
}

impl Sockets {
    pub fn read(port: Option<u16>) -> Option<Self> {
        let filter = port.map_or_else(|| "-iTCP".to_owned(), |p| format!("-iTCP:{p}"));
        let mut cmd = Command::new("/usr/sbin/lsof");
        cmd.args(["-nP", &filter, "-FptnT"]);
        if port.is_none() {
            cmd.arg("-sTCP:LISTEN");
        }
        let output = cmd.output().ok()?;
        output
            .status
            .success()
            .then(|| Self::parse(&String::from_utf8_lossy(&output.stdout)))
    }

    fn parse(data: &str) -> Self {
        let mut result = Self::default();
        let mut pid = None;
        let mut name = "";
        let mut v6 = false;
        for line in data.lines() {
            if let Some(p) = line.strip_prefix('p') {
                pid = p.parse().ok();
            } else if line.starts_with('f') {
                name = "";
                v6 = false;
            } else if let Some(family) = line.strip_prefix('t') {
                v6 = family == "IPv6";
            } else if let Some(n) = line.strip_prefix('n') {
                name = n;
            } else if let Some(pid) = pid {
                if line == "TST=LISTEN" {
                    let address = if let Some(p) = name.strip_prefix("*:") {
                        let any = if v6 { "[::]" } else { "0.0.0.0" };
                        format!("{any}:{p}").parse()
                    } else {
                        name.parse()
                    };
                    if let Ok(address) = address {
                        result.listeners.push(Listener { pid, address });
                    }
                } else if line == "TST=ESTABLISHED"
                    && let Some((local, remote)) = name.split_once("->")
                    && let (Ok(local), Ok(remote)) = (local.parse(), remote.parse())
                {
                    result.connections.push((pid, local, remote));
                }
            }
        }
        result
    }

    pub fn owner(&self, target: SocketAddr) -> Option<u32> {
        let mut owner = None;
        for listener in &self.listeners {
            let addr = listener.address;
            if addr == target
                || (addr.ip().is_unspecified()
                    && addr.port() == target.port()
                    && addr.is_ipv4() == target.is_ipv4())
            {
                if owner.is_some_and(|p| p != listener.pid) || listener.pid == std::process::id() {
                    return None;
                }
                owner = Some(listener.pid);
            }
        }
        owner
    }

    pub fn accepted(&self, listener: Listener, client: SocketAddr) -> bool {
        self.owner(listener.address) == Some(listener.pid)
            && self
                .connections
                .contains(&(listener.pid, listener.address, client))
    }
}

#[test]
fn verify_both_listener_and_accepted_socket() {
    let sockets = Sockets::parse(
        "p23\nf4\ntIPv4\nn*:9000\nTST=LISTEN\nf5\ntIPv4\nn192.168.1.2:9000->192.168.1.2:50001\nTST=ESTABLISHED\np34\nf6\ntIPv4\nn127.0.0.1:9000\nTST=LISTEN",
    );
    let mut target = Listener {
        pid: 23,
        address: "192.168.1.2:9000".parse().unwrap(),
    };
    let client = "192.168.1.2:50001".parse().unwrap();
    assert!(sockets.accepted(target, client));
    assert!(!sockets.accepted(target, "192.168.1.2:50002".parse().unwrap()));
    target.pid = 34;
    assert!(!sockets.accepted(target, client));
    assert_eq!(sockets.owner("127.0.0.1:9000".parse().unwrap()), None);
}
