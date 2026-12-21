//! Reachability probes: TCP connect time to a host, run in parallel off the UI thread.

use std::{
    net::{TcpStream, ToSocketAddrs},
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct Target {
    pub name: &'static str,
    pub host: &'static str,
    pub port: u16,
}

pub const TARGETS: &[Target] = &[
    Target { name: "Cloudflare DNS", host: "1.1.1.1", port: 443 },
    Target { name: "Google DNS", host: "8.8.8.8", port: 443 },
    Target { name: "Quad9", host: "9.9.9.9", port: 443 },
    Target { name: "GitHub", host: "github.com", port: 443 },
    Target { name: "Cloudflare (speed)", host: "speed.cloudflare.com", port: 443 },
    Target { name: "Unreachable (test)", host: "10.255.255.1", port: 9 },
];

#[derive(Clone, Debug, PartialEq)]
pub enum ProbeResult {
    Pending,
    Ok(Duration),
    Failed(String),
}

/// Blocking: resolves `target` and connects to its first address. Call from a background thread.
pub fn probe(target: &Target, timeout: Duration) -> ProbeResult {
    let addr = match (target.host, target.port).to_socket_addrs().map(|mut a| a.next()) {
        Ok(Some(a)) => a,
        Ok(None) => return ProbeResult::Failed("no address".into()),
        Err(e) => return ProbeResult::Failed(e.to_string()),
    };
    let start = Instant::now();
    match TcpStream::connect_timeout(&addr, timeout) {
        Ok(_) => ProbeResult::Ok(start.elapsed()),
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => ProbeResult::Failed("timed out".into()),
        Err(e) => ProbeResult::Failed(e.kind().to_string()),
    }
}
