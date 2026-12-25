//! Whether something answers, for the routines' conditions: the gateway, a host by ping, a TCP port, a TLS or web
//! server, a DNS server; also through one network adapter of this PC's. Asked now and then on threads of their own;
//! `Answers` keeps what came back.
//!
//! It says that something is there, not that it is the right one: any certificate will do, and any answer of a web
//! server but "the server failed" (5xx).

use crate::i18n::tr;
use crate::netwatch::NetState;
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// how long one step of a check (connecting, an answer) may take
const PATIENCE: Duration = Duration::from_secs(3);

/// A question to the network
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Ask {
    /// what `parse` reads; "" = the gateway
    pub target: String,
    /// the adapter it goes through, by its name ("" = as the system would send it)
    pub via: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Ping(String),
    Tcp(String, u16),
    Tls(String, u16),
    /// whether over TLS, host, port, path
    Web(bool, String, u16, String),
    Dns(String, u16),
}

/// the schemes that are a TCP connection to a port of their own
const PORTS: [(&str, u16); 21] = [
    ("ssh", 22),
    ("sftp", 22),
    ("ftp", 21),
    ("telnet", 23),
    ("smtp", 25),
    ("imap", 143),
    ("pop3", 110),
    ("smb", 445),
    ("rdp", 3389),
    ("vnc", 5900),
    ("ldap", 389),
    ("rtsp", 554),
    ("mqtt", 1883),
    ("mysql", 3306),
    ("postgres", 5432),
    ("postgresql", 5432),
    ("redis", 6379),
    ("mongodb", 27017),
    ("socks5", 1080),
    ("amqp", 5672),
    ("nfs", 2049),
];
/// and those that are a TLS one
const TLS_PORTS: [(&str, u16); 8] = [
    ("tls", 443),
    ("ssl", 443),
    ("dot", 853),
    ("ftps", 990),
    ("smtps", 465),
    ("imaps", 993),
    ("ldaps", 636),
    ("mqtts", 8883),
];

/// "10.0.0.1" or "ping://nas" (a ping), "nas:22" (a TCP port), "https://nas/login", "ssh://nas", "tls://nas:8443",
/// "dns://1.1.1.1"; or what is wrong with it
pub fn parse(text: &str) -> Result<Target, String> {
    let text = text.trim();
    let bad = || tr("'{v}' is not an address to check").replace("{v}", text);
    let (scheme, rest) = match text.split_once("://") {
        Some((s, r)) => (s.to_ascii_lowercase(), r),
        None => (String::new(), text),
    };
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (place, path) = rest.split_at(cut);
    // (a name and password before the host say nothing about whether it answers)
    let place = place.rsplit_once('@').map_or(place, |(_, p)| p);
    let (host, port) = host_port(place).ok_or_else(bad)?;
    if scheme.is_empty() && !path.is_empty() {
        return Err(bad());
    }
    let known = |list: &[(&str, u16)]| list.iter().find(|(s, _)| *s == scheme).map(|p| p.1);
    Ok(match scheme.as_str() {
        "" => match port {
            Some(p) => Target::Tcp(host, p),
            None => Target::Ping(host),
        },
        "ping" | "icmp" => Target::Ping(host),
        "tcp" => Target::Tcp(host, port.ok_or_else(|| tr("'{v}' needs a port").replace("{v}", text))?),
        "http" | "ws" | "https" | "wss" => {
            let tls = matches!(scheme.as_str(), "https" | "wss");
            let path = path.split('#').next().unwrap_or("");
            let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
            Target::Web(tls, host, port.unwrap_or(if tls { 443 } else { 80 }), path)
        }
        "dns" => Target::Dns(host, port.unwrap_or(53)),
        "udp" | "quic" => {
            return Err(tr("'{v}': UDP does not say whether it arrived, so it cannot be checked").replace("{v}", text));
        }
        _ => match (known(&PORTS), known(&TLS_PORTS)) {
            (Some(p), _) => Target::Tcp(host, port.unwrap_or(p)),
            (_, Some(p)) => Target::Tls(host, port.unwrap_or(p)),
            _ => return Err(tr("'{v}': this kind of address is not known").replace("{v}", text)),
        },
    })
}

/// "host", "host:22", "::1", "[::1]:22"
fn host_port(t: &str) -> Option<(String, Option<u16>)> {
    let port = |p: &str| p.parse::<u16>().ok().filter(|p| *p > 0);
    let (host, p) = if let Some(rest) = t.strip_prefix('[') {
        let (h, after) = rest.split_once(']')?;
        h.parse::<std::net::Ipv6Addr>().ok()?;
        match after.strip_prefix(':') {
            Some(p) => (h, Some(port(p)?)),
            None if after.is_empty() => (h, None),
            None => return None,
        }
    } else if t.parse::<std::net::Ipv6Addr>().is_ok() {
        (t, None)
    } else {
        match t.split_once(':') {
            Some((h, p)) => (h, Some(port(p)?)),
            None => (t, None),
        }
    };
    let named = |h: &str| h.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'));
    (!host.is_empty() && (host.contains(':') || named(host))).then(|| (host.to_string(), p))
}

/// Asks, and waits for the answer (seconds at most: off the main thread). What was found, or why there is nothing.
pub fn check(ask: &Ask, net: &NetState) -> Result<String, String> {
    let link = match ask.via.is_empty() {
        // (the gateway: over the network it is on, whatever takes the PC's traffic now)
        true if ask.target.is_empty() => net.links.iter().find(|l| !l.gateway.is_empty()),
        true => None,
        false => {
            let l = net.links.iter().find(|l| l.alias.eq_ignore_ascii_case(&ask.via));
            Some(l.ok_or_else(|| tr("The adapter '{name}' is not connected").replace("{name}", &ask.via))?)
        }
    };
    let from = link.and_then(|l| l.ip.parse::<IpAddr>().ok().map(|ip| (ip, l.alias.clone())));
    let from = from.as_ref();
    let t = Instant::now();
    let took = |what: String| format!("{what} · {} ms", t.elapsed().as_millis());
    if ask.target.is_empty() {
        let gw = link.map_or_else(|| net.gateway(), |l| l.gateway.clone());
        let ip: IpAddr = gw.parse().map_err(|_| tr("This network has no gateway"))?;
        return alive(ip, from).map(|()| took(gw)).ok_or_else(|| tr("The gateway does not answer"));
    }
    let answers = || tr("It answers");
    match parse(&ask.target)? {
        Target::Ping(host) => {
            let ips = resolve(&host, 0, from)?;
            let up = ips.iter().take(2).any(|a| ping(a.ip(), from));
            if up { Ok(took(answers())) } else { Err(tr("No answer to a ping")) }
        }
        Target::Tcp(host, port) => connect(&host, port, from).map(|_| took(answers())),
        Target::Tls(host, port) => {
            let mut s = tls(&host, connect(&host, port, from)?)?;
            handshake(&mut s)?;
            Ok(took(answers()))
        }
        Target::Web(secure, host, port, path) => {
            let s = connect(&host, port, from)?;
            let default = if secure { 443 } else { 80 };
            let name = if host.contains(':') { format!("[{host}]") } else { host.clone() };
            let name = if port == default { name } else { format!("{name}:{port}") };
            let status = if secure { web(&mut tls(&host, s)?, &name, &path) } else { web(&mut &s, &name, &path) }?;
            if status < 500 {
                Ok(took(format!("HTTP {status}")))
            } else {
                Err(tr("The web server failed (HTTP {status})").replace("{status}", &status.to_string()))
            }
        }
        Target::Dns(host, port) => dns(&host, port, from).map(|()| took(answers())),
    }
}

/// this PC's address on the adapter to go through, and the adapter's name
type From<'a> = Option<&'a (IpAddr, String)>;

fn resolve(host: &str, port: u16, from: From) -> Result<Vec<SocketAddr>, String> {
    // (the system's lookup has no time limit of its own)
    let (tx, rx) = std::sync::mpsc::channel();
    let name = host.to_string();
    std::thread::spawn(move || {
        let _ = tx.send((name.as_str(), port).to_socket_addrs().map(|a| a.collect::<Vec<_>>()));
    });
    let found = rx.recv_timeout(PATIENCE).ok().and_then(Result::ok).unwrap_or_default();
    let fits: Vec<SocketAddr> =
        found.into_iter().filter(|a| from.is_none_or(|(ip, _)| ip.is_ipv4() == a.is_ipv4())).collect();
    if fits.is_empty() { Err(tr("The address of '{host}' was not found").replace("{host}", host)) } else { Ok(fits) }
}

/// the socket goes out of the adapter `from` is on
fn bind(s: &socket2::Socket, from: From) -> std::io::Result<()> {
    let Some((ip, _alias)) = from else { return Ok(()) };
    // (Windows sends what has an adapter's address through that adapter; Linux and macOS have to be told)
    #[cfg(target_os = "linux")]
    let _ = s.bind_device(Some(_alias.as_bytes()));
    #[cfg(target_os = "macos")]
    if let Ok(name) = std::ffi::CString::new(_alias.as_str()) {
        let index = std::num::NonZeroU32::new(unsafe { libc::if_nametoindex(name.as_ptr()) });
        let _ = if ip.is_ipv4() { s.bind_device_by_index_v4(index) } else { s.bind_device_by_index_v6(index) };
    }
    s.bind(&SocketAddr::new(*ip, 0).into())
}

fn connect_to(to: SocketAddr, from: From, patience: Duration) -> std::io::Result<TcpStream> {
    let s = socket2::Socket::new(socket2::Domain::for_address(to), socket2::Type::STREAM, None)?;
    bind(&s, from)?;
    s.connect_timeout(&to.into(), patience)?;
    let s = TcpStream::from(s);
    s.set_read_timeout(Some(PATIENCE))?;
    s.set_write_timeout(Some(PATIENCE))?;
    Ok(s)
}

fn connect(host: &str, port: u16, from: From) -> Result<TcpStream, String> {
    let mut why = String::new();
    for to in resolve(host, port, from)?.into_iter().take(3) {
        match connect_to(to, from, PATIENCE) {
            Ok(s) => return Ok(s),
            Err(e) => {
                why = match e.kind() {
                    ErrorKind::ConnectionRefused => {
                        tr("The host is there, but nothing listens on port {port}").replace("{port}", &port.to_string())
                    }
                    ErrorKind::TimedOut | ErrorKind::WouldBlock => tr("No answer"),
                    _ => e.to_string(),
                }
            }
        }
    }
    Err(why)
}

fn tls(host: &str, s: TcpStream) -> Result<rustls::StreamOwned<rustls::ClientConnection, TcpStream>, String> {
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| e.to_string())?;
    let c = rustls::ClientConnection::new(crate::certinfo::any_certificate(), name).map_err(|e| e.to_string())?;
    Ok(rustls::StreamOwned::new(c, s))
}

fn handshake(s: &mut rustls::StreamOwned<rustls::ClientConnection, TcpStream>) -> Result<(), String> {
    while s.conn.is_handshaking() {
        s.conn.complete_io(&mut s.sock).map_err(|e| said(&e))?;
    }
    Ok(())
}

fn said(e: &std::io::Error) -> String {
    match e.kind() {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => tr("No answer"),
        _ => e.to_string(),
    }
}

/// asks a web server for `path`: the status it answers with
fn web(s: &mut (impl Read + Write), host: &str, path: &str) -> Result<u16, String> {
    let ask = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: RouteDock\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    s.write_all(ask.as_bytes()).and_then(|()| s.flush()).map_err(|e| said(&e))?;
    let (mut head, mut buf) = (vec![], [0u8; 256]);
    // ("HTTP/1.1 200")
    while head.len() < 12 {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => head.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(said(&e)),
        }
    }
    let text = String::from_utf8_lossy(&head);
    let status = text.strip_prefix("HTTP/").and_then(|t| t.split_whitespace().nth(1)).and_then(|c| c.parse().ok());
    status.ok_or_else(|| tr("It answers, but not as a web server"))
}

/// asks a DNS server for the root's name servers: any answer to that question will do
fn dns(host: &str, port: u16, from: From) -> Result<(), String> {
    let to = resolve(host, port, from)?[0];
    let any: IpAddr = if to.is_ipv4() { [0, 0, 0, 0].into() } else { [0u16; 8].into() };
    let s = socket2::Socket::new(socket2::Domain::for_address(to), socket2::Type::DGRAM, None)
        .and_then(|s| {
            match from {
                Some(_) => bind(&s, from)?,
                None => s.bind(&SocketAddr::new(any, 0).into())?,
            }
            Ok(UdpSocket::from(s))
        })
        .map_err(|e| e.to_string())?;
    let id = crate::util::random_hex(2);
    let id = u16::from_str_radix(&id, 16).unwrap_or(7).to_be_bytes();
    // (recursion wanted, one question: ".", NS, IN)
    let ask = [id[0], id[1], 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 1];
    let mut buf = [0u8; 1500];
    // (a packet may get lost: twice)
    for _ in 0..2 {
        let half = PATIENCE / 2;
        s.set_read_timeout(Some(half)).and_then(|()| s.send_to(&ask, to)).map_err(|e| e.to_string())?;
        let t = Instant::now();
        while t.elapsed() < half {
            match s.recv_from(&mut buf) {
                Ok((n, who)) if who.ip() == to.ip() && n >= 12 && buf[..2] == id && buf[2] & 0x80 != 0 => return Ok(()),
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    Err(tr("No answer"))
}

/// Whether a host on this network is there: it answers a ping, or its address is known on the network (Windows), or
/// it takes or refuses a connection. (Many routers do not answer pings.)
fn alive(ip: IpAddr, from: From) -> Option<()> {
    if ping(ip, from) || neighbour(ip, from) {
        return Some(());
    }
    [80, 443, 53]
        .into_iter()
        .any(|port| match connect_to(SocketAddr::new(ip, port), from, Duration::from_secs(1)) {
            Ok(_) => true,
            Err(e) => e.kind() == ErrorKind::ConnectionRefused,
        })
        .then_some(())
}

/// Whether `ip` answers a ping (twice asked)
#[cfg(windows)]
fn ping(ip: IpAddr, from: From) -> bool {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        ICMP_ECHO_REPLY, Icmp6CreateFile, Icmp6SendEcho2, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho2Ex,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET6, SOCKADDR_IN6};
    let data = *b"RouteDock";
    let len = data.len() as u16;
    // (u64s: the replies are to be aligned)
    let mut reply = [0u64; 64];
    let size = std::mem::size_of_val(&reply) as u32;
    let wait = PATIENCE.as_millis() as u32 / 2;
    unsafe {
        let h = if ip.is_ipv4() { IcmpCreateFile() } else { Icmp6CreateFile() };
        if h == INVALID_HANDLE_VALUE {
            return false;
        }
        let up = (0..2).any(|_| match ip {
            IpAddr::V4(to) => {
                let own = match from {
                    Some((IpAddr::V4(ip), _)) => u32::from_ne_bytes(ip.octets()),
                    _ => 0,
                };
                let n = IcmpSendEcho2Ex(
                    h,
                    std::ptr::null_mut(),
                    None,
                    std::ptr::null(),
                    own,
                    u32::from_ne_bytes(to.octets()),
                    data.as_ptr().cast(),
                    len,
                    std::ptr::null(),
                    reply.as_mut_ptr().cast(),
                    size,
                    wait,
                );
                // (a router's "unreachable" is a reply too)
                n > 0 && (*reply.as_ptr().cast::<ICMP_ECHO_REPLY>()).Status == 0
            }
            IpAddr::V6(to) => {
                let addr = |ip: std::net::Ipv6Addr| {
                    let mut a: SOCKADDR_IN6 = std::mem::zeroed();
                    a.sin6_family = AF_INET6;
                    a.sin6_addr.u.Byte = ip.octets();
                    a
                };
                let own = match from {
                    Some((IpAddr::V6(ip), _)) => addr(*ip),
                    _ => addr(std::net::Ipv6Addr::UNSPECIFIED),
                };
                let n = Icmp6SendEcho2(
                    h,
                    std::ptr::null_mut(),
                    None,
                    std::ptr::null(),
                    &own,
                    &addr(to),
                    data.as_ptr().cast(),
                    len,
                    std::ptr::null(),
                    reply.as_mut_ptr().cast(),
                    size,
                    wait,
                );
                // (ICMPV6_ECHO_REPLY: an address of 26 bytes, packed, then the status)
                n > 0 && reply.as_ptr().cast::<u8>().add(28).cast::<u32>().read_unaligned() == 0
            }
        });
        IcmpCloseHandle(h);
        up
    }
}

/// (a raw socket takes rights an app does not have: the system's own ping)
#[cfg(not(windows))]
fn ping(ip: IpAddr, from: From) -> bool {
    let mac = cfg!(target_os = "macos");
    let mut cmd = std::process::Command::new(if mac && ip.is_ipv6() { "ping6" } else { "ping" });
    cmd.args(["-n", "-c", "2", "-i", "0.5"]);
    if !(mac && ip.is_ipv6()) {
        // (Linux: seconds, macOS: milliseconds)
        cmd.args(["-W", if mac { "1500" } else { "2" }]);
    }
    if let Some((own, alias)) = from {
        match mac {
            true => cmd.args(["-S", &own.to_string()]),
            false => cmd.args(["-I", alias]),
        };
    }
    cmd.arg(ip.to_string()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    cmd.status().is_ok_and(|s| s.success())
}

/// Whether something on this network answers to the address (ARP)
#[cfg(windows)]
fn neighbour(ip: IpAddr, from: From) -> bool {
    use windows_sys::Win32::NetworkManagement::IpHelper::SendARP;
    let IpAddr::V4(to) = ip else { return false };
    let own = match from {
        Some((IpAddr::V4(ip), _)) => u32::from_ne_bytes(ip.octets()),
        _ => 0,
    };
    let (mut mac, mut len) = ([0u32; 2], 8u32);
    unsafe { SendARP(u32::from_ne_bytes(to.octets()), own, mac.as_mut_ptr().cast(), &mut len) == 0 && len > 0 }
}

#[cfg(not(windows))]
fn neighbour(_: IpAddr, _: From) -> bool {
    false
}

/// how long an answer is good for, and how soon a first "no" is asked again
const EVERY: u64 = 30_000;
const AGAIN: u64 = 3_000;

#[derive(Default)]
struct Answer {
    /// what holds: a "yes" at once, a "no" once it has come twice in a row
    up: Option<bool>,
    /// the last answer, and when it was asked for
    last: Option<(bool, u64)>,
    /// asked at this time and not answered yet
    asked: Option<u64>,
    /// to be asked again, however new the last answer is
    soon: bool,
}

/// What came back (times are milliseconds of the caller's clock)
#[derive(Default)]
pub struct Answers(HashMap<Ask, Answer>);

impl Answers {
    /// Those of `wanted` to ask now, noted as asked at `at`. What is no longer wanted is forgotten.
    pub fn due(&mut self, wanted: Vec<Ask>, at: u64) -> Vec<Ask> {
        self.0.retain(|a, _| wanted.contains(a));
        let mut out = vec![];
        for ask in wanted {
            let a = self.0.entry(ask.clone()).or_default();
            // (a first "no")
            let wait = if a.last.is_some_and(|l| !l.0) && a.up != Some(false) { AGAIN } else { EVERY };
            if a.asked.is_none() && (a.soon || a.last.is_none_or(|l| at >= l.1 + wait)) {
                (a.asked, a.soon) = (Some(at), false);
                out.push(ask);
            }
        }
        out
    }

    /// The answer to `ask` as asked at `at` came.
    pub fn take(&mut self, ask: &Ask, at: u64, up: bool) {
        // (asked again since, on another network: that answer counts)
        let Some(a) = self.0.get_mut(ask).filter(|a| a.asked == Some(at)) else { return };
        if up || a.last.is_some_and(|l| !l.0) {
            a.up = Some(up);
        }
        (a.asked, a.last) = (None, Some((up, at)));
    }

    /// The network changed: everything is asked again.
    pub fn stale(&mut self) {
        for a in self.0.values_mut() {
            (a.asked, a.soon) = (None, true);
        }
    }

    pub fn up(&self, ask: &Ask) -> Option<bool> {
        self.0.get(ask)?.up
    }

    /// The last answer, if it was asked for at `since` or later (`renew` has it asked for).
    pub fn since(&self, ask: &Ask, since: u64) -> Option<bool> {
        self.0.get(ask)?.last.filter(|l| l.1 >= since).map(|l| l.0)
    }

    /// Answers older than `since` are asked for again.
    pub fn renew(&mut self, asks: &[Ask], since: u64) {
        for a in asks {
            if let Some(a) = self.0.get_mut(a) {
                a.soon |= a.last.is_some_and(|l| l.1 < since);
            }
        }
    }
}

/// `check` on a thread of its own; `done` gets what came of it there.
pub fn spawn(ask: Ask, net: Arc<NetState>, done: impl FnOnce(Ask, Result<String, String>) + Send + 'static) {
    std::thread::spawn(move || {
        let r = check(&ask, &net);
        done(ask, r);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netwatch::{Link, LinkKind};
    use std::net::TcpListener;

    #[test]
    fn addresses_are_read() {
        let h = |t: &str| t.to_string();
        for (text, target) in [
            ("10.0.0.1", Target::Ping(h("10.0.0.1"))),
            (" nas.local ", Target::Ping(h("nas.local"))),
            ("fe80::1", Target::Ping(h("fe80::1"))),
            ("ping://[2001:db8::1]", Target::Ping(h("2001:db8::1"))),
            ("nas:22", Target::Tcp(h("nas"), 22)),
            ("[::1]:80", Target::Tcp(h("::1"), 80)),
            ("tcp://10.0.0.1:9000/", Target::Tcp(h("10.0.0.1"), 9000)),
            ("ssh://me@nas", Target::Tcp(h("nas"), 22)),
            ("RDP://pc:3390", Target::Tcp(h("pc"), 3390)),
            ("tls://a.example", Target::Tls(h("a.example"), 443)),
            ("https://a.example", Target::Web(true, h("a.example"), 443, h("/"))),
            ("http://u:p@a.example:8080/x?y=1#z", Target::Web(false, h("a.example"), 8080, h("/x?y=1"))),
            ("wss://a.example?k", Target::Web(true, h("a.example"), 443, h("/?k"))),
            ("dns://1.1.1.1", Target::Dns(h("1.1.1.1"), 53)),
        ] {
            assert_eq!(parse(text), Ok(target), "{text}");
        }
        for text in [
            "",
            "tcp://nas",
            "a b",
            "nas/x",
            "nas:0",
            "nas:99999",
            "udp://a:1",
            "gopher://a",
            "[::1",
            "https://",
            "a\r\nb",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    /// a listener that gives each connection `answer` once it has asked something
    fn server(answer: &'static str) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(answer.as_bytes());
            }
        });
        port
    }

    fn this_pc() -> NetState {
        let lo = Link {
            kind: LinkKind::Other,
            alias: "lo".into(),
            ssid: "".into(),
            name: "".into(),
            ip: "127.0.0.1".into(),
            gateway: "127.0.0.1".into(),
        };
        NetState { links: vec![lo] }
    }

    fn ask(target: &str, via: &str) -> Ask {
        Ask { target: target.into(), via: via.into() }
    }

    #[test]
    fn what_answers_and_what_does_not() {
        let is = |target: &str| check(&ask(target, ""), &this_pc());
        let ok = server("HTTP/1.1 404 Not Found\r\n\r\n");
        assert!(is(&format!("127.0.0.1:{ok}")).is_ok());
        assert!(is(&format!("http://127.0.0.1:{ok}/x")).unwrap().starts_with("HTTP 404"));
        let bad = server("HTTP/1.1 503 Busy\r\n\r\n");
        assert!(is(&format!("http://127.0.0.1:{bad}")).unwrap_err().contains("503"));
        let other = server("SSH-2.0-x hello\r\n");
        assert!(is(&format!("http://127.0.0.1:{other}")).is_err());
        assert!(is(&format!("tls://127.0.0.1:{other}")).is_err());
        let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert!(is(&format!("127.0.0.1:{gone}")).is_err());
        // through an adapter: one that is there, one that is not
        assert!(check(&ask(&format!("127.0.0.1:{ok}"), "LO"), &this_pc()).is_ok());
        assert!(check(&ask(&format!("127.0.0.1:{ok}"), "eth9"), &this_pc()).unwrap_err().contains("eth9"));
        assert!(check(&ask("", ""), &NetState::default()).is_err(), "no gateway");
    }

    #[test]
    fn a_ping_and_the_gateway() {
        assert!(check(&ask("127.0.0.1", ""), &this_pc()).is_ok());
        assert!(check(&ask("", ""), &this_pc()).unwrap().starts_with("127.0.0.1"));
        #[cfg(windows)]
        assert!(check(&ask("::1", ""), &this_pc()).is_ok());
        // (TEST-NET-1: nobody has it)
        assert!(check(&ask("192.0.2.1", ""), &this_pc()).is_err());
    }

    #[test]
    fn a_name_server() {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = s.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            while let Ok((n, who)) = s.recv_from(&mut buf) {
                buf[2] |= 0x80;
                let _ = s.send_to(&buf[..n], who);
            }
        });
        assert!(check(&ask(&format!("dns://127.0.0.1:{port}"), ""), &this_pc()).is_ok());
    }

    #[test]
    fn a_no_counts_when_it_comes_twice() {
        let a = ask("x", "");
        let mut all = Answers::default();
        let due = |all: &mut Answers, at| !all.due(vec![ask("x", "")], at).is_empty();
        assert!(due(&mut all, 10) && !due(&mut all, 20), "asked once until it is answered");
        all.take(&a, 10, true);
        assert_eq!(all.up(&a), Some(true));
        assert!(!due(&mut all, 10 + EVERY - 1) && due(&mut all, 10 + EVERY));
        all.take(&a, 10 + EVERY, false);
        assert_eq!(all.up(&a), Some(true));
        let at = 10 + EVERY + AGAIN;
        assert!(!due(&mut all, at - 1) && due(&mut all, at));
        all.take(&a, at, false);
        assert_eq!(all.up(&a), Some(false));
        // another network: asked at once; what was on its way does not count
        assert!(due(&mut all, at + EVERY));
        all.stale();
        assert!(due(&mut all, at + EVERY + 1));
        all.take(&a, at + EVERY, true);
        assert_eq!(all.up(&a), Some(false));
        all.take(&a, at + EVERY + 1, true);
        assert_eq!(all.up(&a), Some(true));
        // a step wants a new one
        let now = at + EVERY + 5;
        assert_eq!(all.since(&a, now), None);
        all.renew(std::slice::from_ref(&a), now);
        assert!(due(&mut all, now));
        all.take(&a, now, false);
        assert_eq!((all.since(&a, now), all.up(&a)), (Some(false), Some(true)));
        // no longer wanted: forgotten
        all.due(vec![], now);
        assert_eq!(all.up(&a), None);
    }
}
