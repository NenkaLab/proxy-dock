//! "Check connection" in the editor (Python: `probe.check_outbound`, `probe_site`, `checker_for`, the editor's
//! `_check_inbound` / `_probe_hint` / `_on_probe_done`, and `platform_utils.check_port`).
//!
//! A temporary SOCKS5 card on a free loopback port gets the edited block's outbound (and the card's local
//! settings); a connection to an HTTPS site through it shows whether the outbound works.

use crate::i18n::tr;
use crate::manager::{Remote, State};
use serde_json::{Map, Value, json};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PROBE_TIMEOUT: Duration = Duration::from_secs(8);
pub const CHECK_SITES: [&str; 3] = ["www.google.com", "www.cloudflare.com", "www.microsoft.com"];

// --- errors as the Python app words them ---

fn winerror(e: &std::io::Error) -> Option<i32> {
    if cfg!(windows) { e.raw_os_error() } else { None }
}

/// Python's exception class for an OS error
fn py_class(e: &std::io::Error) -> &'static str {
    use std::io::ErrorKind::*;
    match e.kind() {
        ConnectionRefused => "ConnectionRefusedError",
        ConnectionReset => "ConnectionResetError",
        ConnectionAborted => "ConnectionAbortedError",
        BrokenPipe => "BrokenPipeError",
        TimedOut | WouldBlock => "TimeoutError",
        PermissionDenied => "PermissionError",
        _ => "OSError",
    }
}

/// `str(e)` of a Python OS error: "[WinError 10054] text"
fn py_text(e: &std::io::Error) -> String {
    let full = e.to_string();
    match winerror(e) {
        Some(code) => {
            let text = full.strip_suffix(&format!(" (os error {code})")).unwrap_or(&full);
            format!("[WinError {code}] {text}")
        }
        None => full,
    }
}

/// `common.describe_error`
pub fn describe_error(e: &std::io::Error) -> String {
    let code = winerror(e);
    if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) || code == Some(10060) {
        return tr("Connection timed out");
    }
    if e.kind() == std::io::ErrorKind::ConnectionRefused {
        return tr("Connection refused");
    }
    let suffix = code.map(|c| format!(" (WinError {c})")).unwrap_or_default();
    if matches!(code, Some(10051 | 10050))
        || e.kind() == std::io::ErrorKind::NetworkUnreachable
        || e.kind() == std::io::ErrorKind::NetworkDown
    {
        return tr("Network unreachable") + &suffix;
    }
    if code == Some(10065) || e.kind() == std::io::ErrorKind::HostUnreachable {
        return tr("Host unreachable") + &suffix;
    }
    format!("{}{suffix}: {}", py_class(e), py_text(e))
}

/// `platform_utils.check_port`: (available, description). The port is bound exclusively, so a port another
/// program shares does not look free.
pub fn check_port(host: &str, port: u16, udp: bool) -> (bool, String) {
    let bind_host = if host == "localhost" { "127.0.0.1" } else { host };
    let addr = match (crate::net::strip_scope(bind_host), port).to_socket_addrs().map(|mut a| a.next()) {
        Ok(Some(a)) => a,
        Ok(None) => {
            return (false, tr("This PC does not have the address {bind_host}.").replace("{bind_host}", bind_host));
        }
        Err(e) => return (false, e.to_string()),
    };
    let domain = if addr.is_ipv6() { socket2::Domain::IPV6 } else { socket2::Domain::IPV4 };
    let ty = if udp { socket2::Type::DGRAM } else { socket2::Type::STREAM };
    let s = match socket2::Socket::new(domain, ty, None) {
        Ok(s) => s,
        Err(e) => return (false, e.to_string()),
    };
    #[cfg(windows)]
    unsafe {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{SO_EXCLUSIVEADDRUSE, SOCKET, SOL_SOCKET, setsockopt};
        let one: i32 = 1;
        setsockopt(s.as_raw_socket() as SOCKET, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, &one as *const i32 as *const u8, 4);
    }
    match s.bind(&addr.into()) {
        Ok(()) => (
            true,
            tr("{bind_host}:{port} is available.")
                .replace("{bind_host}", bind_host)
                .replace("{port}", &port.to_string()),
        ),
        Err(e) => {
            let code = e.raw_os_error();
            let msg = if code == Some(10048) || e.kind() == std::io::ErrorKind::AddrInUse {
                tr("Another program (or another running proxy) is already using this port.")
            } else if code == Some(10013) {
                tr("The port is in a range reserved by Windows, or access was denied (Hyper-V/WSL reservations etc.).")
            } else if e.kind() == std::io::ErrorKind::PermissionDenied {
                tr("Permission denied (ports below 1024 need administrator rights).")
            } else if code == Some(10049) || e.kind() == std::io::ErrorKind::AddrNotAvailable {
                tr("This PC does not have the address {bind_host}.").replace("{bind_host}", bind_host)
            } else {
                py_text(&e)
            };
            (false, msg)
        }
    }
}

// --- one site through the SOCKS5 card ---

fn rep_name(rep: u8) -> String {
    match rep {
        1 => tr("Proxy error"),
        2 => tr("Blocked (allow list / private network)"),
        3 => tr("Network unreachable"),
        4 => tr("Host unreachable (DNS / route / upstream proxy)"),
        5 => tr("Connection refused"),
        6 => tr("TTL expired"),
        7 => tr("Command not supported"),
        8 => tr("Address type not supported"),
        n => tr("SOCKS error {rep}").replace("{rep}", &n.to_string()),
    }
}

enum Fail {
    Socks(String),
    Io(std::io::Error),
}

fn recvn(s: &mut TcpStream, n: usize) -> Result<Vec<u8>, Fail> {
    let mut buf = vec![0u8; n];
    let mut got = 0;
    while got < n {
        match s.read(&mut buf[got..]) {
            Ok(0) => return Err(Fail::Io(std::io::Error::other(CLOSED))),
            Ok(k) => got += k,
            Err(e) => return Err(Fail::Io(e)),
        }
    }
    Ok(buf)
}

/// marks "the proxy closed the connection" (Python raises a plain ConnectionError for it)
const CLOSED: &str = "\u{0}closed";

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

/// the error of a rustls stream, if it is one
fn tls_error(e: &std::io::Error) -> Option<&rustls::Error> {
    e.get_ref().and_then(|i| i.downcast_ref::<rustls::Error>())
}

fn roots() -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Arc::new(
        rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("ring supports the default versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

/// `probe_site`: HTTPS to host:443 through the SOCKS5 proxy on 127.0.0.1:port. Keys: ok, status, connect_ms,
/// total_ms, error, kind ("" / "socks" / "tls" / "timeout" / "closed" / "net"), note; and for the waterfall the
/// end of each phase in ms from the start (null when not reached): tcp_ms (the local proxy), connect_ms (the
/// tunnel to the site), tls_ms (TLS handshake), first_byte_ms (the response's first byte).
pub fn probe_site(host: &str, port: u16) -> Map<String, Value> {
    probe_once(host, port, "HEAD")
}

/// The connection test's request: "auto" (HEAD, and GET once more when the site refuses HEAD with 405 / 501),
/// one method ("HEAD", "GET", "OPTIONS": only ones that read, nothing a site would act on), or "all" (each in
/// turn: the first one's times stand for the row, "methods" holds every answer as [method, status, ok, error]).
pub const TEST_METHODS: [&str; 5] = ["auto", "HEAD", "GET", "OPTIONS", "all"];

pub fn probe_site_with(host: &str, port: u16, mode: &str) -> Map<String, Value> {
    match mode {
        "HEAD" | "GET" | "OPTIONS" => {
            let mut r = probe_once(host, port, mode);
            r.insert("method".into(), json!(mode));
            r
        }
        "all" => {
            let mut first: Option<Map<String, Value>> = None;
            let mut methods = vec![];
            for m in ["HEAD", "GET", "OPTIONS"] {
                let r = probe_once(host, port, m);
                let g = |k: &str| r.get(k).cloned().unwrap_or(json!(""));
                methods.push(json!([m, g("status"), r.get("ok") == Some(&json!(true)), g("error")]));
                // (the connection itself failed: the other methods would only wait as long again)
                let reached = r.get("connect_ms").is_some_and(|v| !v.is_null());
                let stop = first.is_none() && !reached;
                first.get_or_insert(r);
                if stop {
                    break;
                }
            }
            let mut r = first.unwrap_or_default();
            if methods.iter().any(|m| m[2] == json!(true)) {
                r.insert("ok".into(), json!(true));
            }
            r.insert("methods".into(), json!(methods));
            r
        }
        _ => {
            let mut r = probe_once(host, port, "HEAD");
            let refused = r.get("ok") == Some(&json!(true))
                && matches!(r.get("status").and_then(Value::as_str), Some("405") | Some("501"));
            if refused {
                let again = probe_once(host, port, "GET");
                if again.get("ok") == Some(&json!(true)) {
                    // the row keeps HEAD's times; GET's answer (and what the site showed with it) stands
                    r.insert("head_status".into(), r["status"].clone());
                    for k in ["status", "server"] {
                        match again.get(k) {
                            Some(v) => r.insert(k.into(), v.clone()),
                            None => r.remove(k),
                        };
                    }
                    r.insert("method".into(), json!("GET"));
                }
            }
            r
        }
    }
}

fn probe_once(host: &str, port: u16, method: &str) -> Map<String, Value> {
    let mut res = json!({"ok": false, "status": "", "connect_ms": null, "total_ms": null, "error": "", "kind": "",
        "tcp_ms": null, "tls_ms": null, "first_byte_ms": null})
    .as_object()
    .unwrap()
    .clone();
    let t0 = Instant::now();
    let local: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut s = match TcpStream::connect_timeout(&local, PROBE_TIMEOUT) {
        Ok(s) => s,
        Err(e) => {
            res.insert(
                "error".into(),
                json!(tr("Test connection failed: {describe_error}").replace("{describe_error}", &describe_error(&e))),
            );
            return res;
        }
    };
    res.insert("tcp_ms".into(), json!(ms(t0)));
    let _ = s.set_read_timeout(Some(PROBE_TIMEOUT));
    let _ = s.set_write_timeout(Some(PROBE_TIMEOUT));
    let r = (|| -> Result<(), Fail> {
        s.write_all(b"\x05\x01\x00").map_err(Fail::Io)?;
        recvn(&mut s, 2)?;
        let hb = host.as_bytes();
        let mut req = vec![5, 1, 0, 3, hb.len() as u8];
        req.extend_from_slice(hb);
        req.extend_from_slice(&443u16.to_be_bytes());
        s.write_all(&req).map_err(Fail::Io)?;
        let rep = recvn(&mut s, 4)?;
        if rep[1] != 0 {
            return Err(Fail::Socks(rep_name(rep[1])));
        }
        recvn(&mut s, if rep[3] == 4 { 18 } else { 6 })?;
        res.insert("connect_ms".into(), json!(ms(t0)));
        let name = rustls::pki_types::ServerName::try_from(host.to_string())
            .map_err(|e| Fail::Io(std::io::Error::other(e.to_string())))?;
        let conn = rustls::ClientConnection::new(roots(), name).map_err(|e| Fail::Io(std::io::Error::other(e)))?;
        let mut tls = rustls::StreamOwned::new(conn, s.try_clone().map_err(Fail::Io)?);
        // the handshake on its own (its time is a phase of the waterfall)
        while tls.conn.is_handshaking() {
            tls.conn.complete_io(&mut tls.sock).map_err(Fail::Io)?;
        }
        res.insert("tls_ms".into(), json!(ms(t0)));
        // for the row's tooltip: the TLS version and who issued the site's certificate
        if let Some(v) = tls.conn.protocol_version() {
            let v = match v {
                rustls::ProtocolVersion::TLSv1_3 => "TLS 1.3".to_string(),
                rustls::ProtocolVersion::TLSv1_2 => "TLS 1.2".to_string(),
                other => format!("{other:?}"),
            };
            res.insert("tls".into(), json!(v));
        }
        if let Some(issuer) =
            tls.conn.peer_certificates().and_then(|c| c.first()).and_then(|c| crate::certinfo::issuer_of(c.as_ref()))
        {
            res.insert("issuer".into(), json!(issuer));
        }
        let head = format!(
            "{method} / HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64)\r\nConnection: close\r\n\r\n"
        );
        tls.write_all(head.as_bytes()).map_err(Fail::Io)?;
        let mut buf = [0u8; 512];
        let n = match tls.read(&mut buf) {
            Ok(n) => {
                res.insert("first_byte_ms".into(), json!(ms(t0)));
                n
            }
            // a server that closes without close_notify: what arrived before counts
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof && !tls.conn.is_handshaking() => 0,
            Err(e) => return Err(Fail::Io(e)),
        };
        let text: String = buf[..n].iter().map(|&b| b as char).collect();
        let line = text.split("\r\n").next().unwrap_or("");
        let parts: Vec<&str> = line.split_whitespace().collect();
        let status =
            if parts.len() > 1 && line.starts_with("HTTP/") { parts[1].to_string() } else { tr("No response") };
        let ok = !status.is_empty() && status.chars().all(|c| c.is_ascii_digit());
        res.insert("status".into(), json!(status));
        res.insert("ok".into(), json!(ok));
        // the site's "Server" header, when it came whole in what was read (e.g. "cloudflare", "AmazonS3")
        // (only whole lines: the read may have cut the last one short)
        let whole = &text[..text.rfind("\r\n").unwrap_or(0)];
        if let Some(server) = whole.split("\r\n").skip(1).take_while(|l| !l.is_empty()).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("server").then(|| crate::py::head(v.trim(), 60).to_string())
        }) && !server.is_empty()
        {
            res.insert("server".into(), json!(server));
        }
        if !ok {
            res.insert("error".into(), json!(tr("Not an HTTP response")));
        }
        Ok(())
    })();
    match r {
        Ok(()) => {}
        Err(Fail::Socks(m)) => {
            res.insert("error".into(), json!(m));
            res.insert("kind".into(), json!("socks"));
        }
        Err(Fail::Io(e)) => {
            if let Some(te) = tls_error(&e) {
                if matches!(te, rustls::Error::InvalidCertificate(_)) {
                    // the route and the TLS server were reached; only this PC's root certificates are in question
                    res.insert("ok".into(), json!(true));
                    res.insert("note".into(), json!(tr("Certificate not verified (no local root certificate)")));
                } else {
                    res.insert("error".into(), json!(tr("TLS error ({value})").replace("{value}", &te.to_string())));
                    res.insert("kind".into(), json!("tls"));
                }
            } else if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) {
                res.insert("error".into(), json!(tr("Timed out")));
                res.insert("kind".into(), json!("timeout"));
            } else if e.kind() == std::io::ErrorKind::UnexpectedEof {
                res.insert(
                    "error".into(),
                    json!(tr("TLS error ({value})").replace("{value}", "EOF occurred in violation of protocol")),
                );
                res.insert("kind".into(), json!("tls"));
            } else if e.to_string() == CLOSED {
                res.insert("error".into(), json!(tr("The proxy closed the connection")));
                res.insert("kind".into(), json!("closed"));
            } else {
                use std::io::ErrorKind::*;
                let closed = matches!(e.kind(), ConnectionRefused | ConnectionReset | ConnectionAborted | BrokenPipe);
                res.insert("error".into(), json!(describe_error(&e)));
                res.insert("kind".into(), json!(if closed { "closed" } else { "net" }));
            }
        }
    }
    let _ = s.shutdown(std::net::Shutdown::Both);
    res.insert("total_ms".into(), json!(ms(t0)));
    res
}

// --- the temporary card ---

/// `checker_for`: a SOCKS5 card on 127.0.0.1:`port` with the proxy's outbound (its whole chain: Python's lost the
/// "via" chain and group members here) and the proxy's local settings, every destination allowed, not logged
pub fn checker_for(proxy: &Value, glob: &Map<String, Value>, id: &str, port: u16) -> Value {
    let mut p = crate::config::validate_proxy(&json!({
        "id": id, "name": tr("Check connection"),
        "inbound": {"type": "socks5", "host": "127.0.0.1", "port": 1}, "outbound": proxy["outbound"].clone(),
    }));
    for k in ["via", "members"] {
        if let Some(v) = proxy["outbound"].get(k) {
            p["outbound"][k] = v.clone();
        }
    }
    p["inbound"]["port"] = json!(port);
    let mut ov = crate::config::resolve(proxy, glob);
    ov.insert("allowed_domains".into(), json!(["*"]));
    ov.insert("log_connections".into(), json!(false));
    ov.insert("log_close".into(), json!(false));
    p.insert("overrides".into(), Value::Object(ov));
    Value::Object(p)
}

fn free_port() -> u16 {
    crate::util::free_port().unwrap_or(0)
}

/// `check_outbound`: one of CHECK_SITES over HTTPS through the outbound. The result of probe_site plus site,
/// detail (the failure the card logged) and reason (its kind: auth / denied / net).
pub fn check_outbound(mgr: &Remote, proxy: &Value, glob: &Map<String, Value>, check_id: &str) -> Map<String, Value> {
    let mut res = json!({"ok": false, "site": "", "error": "", "detail": ""}).as_object().unwrap().clone();
    let port = free_port();
    let checker = checker_for(proxy, glob, check_id, port);
    let started = mgr.start(&checker, glob).recv_timeout(Duration::from_secs(20)).unwrap_or(false);
    if !started {
        let msg = match mgr.state(check_id) {
            State::Error(m) if !m.is_empty() => m,
            _ => tr("Could not create the check connection"),
        };
        res.insert("error".into(), json!(msg));
        let _ = mgr.stop(check_id).recv_timeout(Duration::from_secs(5));
        return res;
    }
    for site in CHECK_SITES {
        mgr.clear_last(check_id);
        let mut r = probe_site(site, port);
        if r["ok"] != json!(true) {
            // the card's log line about the failure may come a moment later
            let until = Instant::now() + Duration::from_millis(400);
            while mgr.last_error(check_id).is_empty() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        r.insert("site".into(), json!(site));
        r.insert("detail".into(), json!(mgr.last_error(check_id)));
        r.insert("reason".into(), json!(mgr.last_reason(check_id)));
        let stop = r["ok"] == json!(true) || r["kind"] == json!("timeout"); // a timeout is a route problem: the others would time out too
        res = r;
        if stop {
            break;
        }
    }
    let _ = mgr.stop(check_id).recv_timeout(Duration::from_secs(5));
    res
}

// --- speed test ---

/// where an exit's download speed is measured unless the settings name another (`speed_test_url`)
pub const SPEED_URL: &str = "https://speed.cloudflare.com/__down?bytes=99999999";
/// where its upload speed is measured (POST) unless the settings name another (`speed_test_upload_url`)
pub const SPEED_UP_URL: &str = "https://speed.cloudflare.com/__up";
/// what the response time is measured with when the download address is Cloudflare's (an empty answer)
const PING_URL: &str = "https://speed.cloudflare.com/__down?bytes=0";
/// a download or upload stops after this long or this much, whichever comes first
pub const SPEED_SECS: f64 = 10.0;
pub const SPEED_BYTES: u64 = 99_999_999;
pub const SPEED_UP_BYTES: u64 = 25_000_000;
/// how many times the response time is measured
const PINGS: usize = 5;

/// one download or upload: what went, how long it took, the average and the best half second (Mbit/s)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transfer {
    pub bytes: u64,
    pub secs: f64,
    pub mbps: f64,
    /// the fastest half second (0: too short to tell, or not measured as for an upload)
    pub peak_mbps: f64,
}

/// a speed test's result: the server, each response time (ms), the download and the upload (or why not)
#[derive(Clone, Debug, PartialEq)]
pub struct Speed {
    pub server: String,
    pub pings: Vec<f64>,
    pub down: Transfer,
    pub up: Result<Transfer, String>,
}

impl Speed {
    /// (lowest, average, jitter: the average change from one response time to the next), ms
    pub fn ping_stats(&self) -> Option<(f64, f64, f64)> {
        let p = &self.pings;
        if p.is_empty() {
            return None;
        }
        let min = p.iter().copied().fold(f64::MAX, f64::min);
        let avg = p.iter().sum::<f64>() / p.len() as f64;
        let jitter = if p.len() > 1 {
            p.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / (p.len() - 1) as f64
        } else {
            0.0
        };
        Some((min, avg, jitter))
    }
}

/// GET `url` (http or https) through the SOCKS5 proxy on 127.0.0.1:`port` and read the body for at most `secs`
/// seconds or `limit` bytes: (body bytes read, seconds from the first body byte to the last)
pub fn download_via_socks(port: u16, url: &str, secs: f64, limit: u64) -> Result<(u64, f64), String> {
    http_via_socks(port, url, 0, secs, limit, None).map(|g| (g.bytes, g.secs))
}

/// GET `url` through the SOCKS5 proxy on 127.0.0.1:`port`: its body (at most `limit` bytes)
pub fn fetch_via_socks(port: u16, url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let mut body = vec![];
    http_via_socks(port, url, 0, PROBE_TIMEOUT.as_secs_f64(), limit, Some(&mut body))?;
    Ok(body)
}

/// what one request through the proxy saw
#[derive(Clone, Copy, Debug, Default)]
pub struct Got {
    /// body bytes read and the seconds from the first body byte to the last
    pub bytes: u64,
    pub secs: f64,
    /// the fastest half second of the body, Mbit/s (0 when it took less than that)
    pub peak_mbps: f64,
    /// ms from the request (after the connection and TLS were set up) to the first byte of the answer
    pub ttfb_ms: f64,
    /// an upload: bytes sent and the seconds from the first to the answer (or to the last byte when time ran out)
    pub sent: u64,
    pub sent_secs: f64,
}

trait Duplex: Read + Write {}
impl<T: Read + Write> Duplex for T {}

/// One request through the SOCKS5 proxy on 127.0.0.1:`port`: a GET, or a POST of `upload` zero bytes (sent for
/// at most `secs` seconds); then the answer's body read for at most `secs` seconds or `limit` bytes, kept in
/// `keep` when given. Not 2xx is an error.
pub fn http_via_socks(
    port: u16,
    url: &str,
    upload: u64,
    secs: f64,
    limit: u64,
    mut keep: Option<&mut Vec<u8>>,
) -> Result<Got, String> {
    let u = crate::py::urlsplit(url)?;
    let https = match u.scheme.as_str() {
        "https" => true,
        "http" => false,
        _ => return Err(tr("The test address must start with http:// or https://")),
    };
    let (host, dest_port) = match u.netloc.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
            (h.trim_matches(['[', ']']).to_string(), p.parse::<u16>().map_err(|e| e.to_string())?)
        }
        _ => (u.netloc.trim_matches(['[', ']']).to_string(), if https { 443 } else { 80 }),
    };
    let path = if u.path.is_empty() { "/".to_string() } else { u.path.clone() };
    let target = if u.query.is_empty() { path } else { format!("{path}?{}", u.query) };
    let fail = |e: Fail| match e {
        Fail::Socks(m) => m,
        Fail::Io(e) => describe_error(&e),
    };
    let local: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut s = TcpStream::connect_timeout(&local, PROBE_TIMEOUT).map_err(|e| describe_error(&e))?;
    let _ = s.set_read_timeout(Some(PROBE_TIMEOUT));
    let _ = s.set_write_timeout(Some(PROBE_TIMEOUT));
    socks_request(&mut s, &host, dest_port).map_err(fail)?;
    let head = if upload > 0 {
        format!(
            "POST {target} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: ProxyDock\r\nContent-Type: application/octet-stream\r\nContent-Length: {upload}\r\nConnection: close\r\n\r\n"
        )
    } else {
        format!(
            "GET {target} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: ProxyDock\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n"
        )
    };
    let mut stream: Box<dyn Duplex> = if https {
        let name = rustls::pki_types::ServerName::try_from(host.clone()).map_err(|e| e.to_string())?;
        let conn = rustls::ClientConnection::new(roots(), name).map_err(|e| e.to_string())?;
        let mut tls = rustls::StreamOwned::new(conn, s);
        // (the handshake first, so the time to the first byte is the request's own)
        while tls.conn.is_handshaking() {
            tls.conn.complete_io(&mut tls.sock).map_err(|e| describe_error(&e))?;
        }
        Box::new(tls)
    } else {
        Box::new(s)
    };
    let asked = Instant::now();
    stream.write_all(head.as_bytes()).map_err(|e| describe_error(&e))?;
    // an upload: zeros until all went or the time is up
    let (mut sent, mut sent_last) = (0u64, asked);
    if upload > 0 {
        let zeros = vec![0u8; 64 * 1024];
        while sent < upload && asked.elapsed().as_secs_f64() < secs {
            let n = (upload - sent).min(zeros.len() as u64) as usize;
            stream.write_all(&zeros[..n]).map_err(|e| describe_error(&e))?;
            sent += n as u64;
            sent_last = Instant::now();
        }
        stream.flush().map_err(|e| describe_error(&e))?;
        if sent < upload {
            // (out of time: what went in that time is the measure; the server would wait for the rest)
            return Ok(Got { sent, sent_secs: sent_last.duration_since(asked).as_secs_f64(), ..Got::default() });
        }
    }
    // the status line and headers, then the body as it comes
    let mut buf = vec![0u8; 64 * 1024];
    let mut header = vec![];
    let mut got = Got { sent, ..Got::default() };
    let mut first: Option<Instant> = None;
    let mut last = Instant::now();
    let (mut window, mut window_bytes) = (Instant::now(), 0u64);
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e)
                if got.bytes > 0
                    && matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) =>
            {
                break;
            }
            Err(e) => return Err(describe_error(&e)),
        };
        let mut chunk = &buf[..n];
        if first.is_none() {
            if header.is_empty() {
                got.ttfb_ms = asked.elapsed().as_secs_f64() * 1000.0;
                if upload > 0 {
                    got.sent_secs = asked.elapsed().as_secs_f64();
                }
            }
            header.extend_from_slice(chunk);
            let Some(end) = header.windows(4).position(|w| w == b"\r\n\r\n") else {
                if header.len() > 64 * 1024 {
                    return Err(tr("No response"));
                }
                continue;
            };
            let line_end = header.iter().position(|b| *b == b'\r').unwrap_or(0);
            let line = String::from_utf8_lossy(&header[..line_end]).to_string();
            let status = line.split_whitespace().nth(1).unwrap_or("").to_string();
            if !status.starts_with('2') {
                return Err(format!("HTTP {}", if status.is_empty() { tr("No response") } else { status }));
            }
            let rest = header.len() - (end + 4);
            first = Some(Instant::now());
            window = Instant::now();
            chunk = &buf[n - rest..n];
        }
        got.bytes += chunk.len() as u64;
        window_bytes += chunk.len() as u64;
        if let Some(k) = keep.as_mut() {
            k.extend_from_slice(chunk);
        }
        last = Instant::now();
        let w = window.elapsed().as_secs_f64();
        if w >= 0.5 {
            got.peak_mbps = got.peak_mbps.max(mbps(window_bytes, w));
            (window, window_bytes) = (Instant::now(), 0);
        }
        if got.bytes >= limit || first.is_some_and(|f| f.elapsed().as_secs_f64() >= secs) {
            break;
        }
    }
    let Some(f) = first else { return Err(tr("No response")) };
    got.secs = last.duration_since(f).as_secs_f64();
    Ok(got)
}

/// SOCKS5 without authentication: the greeting and CONNECT to host:port (its reply read)
fn socks_request(s: &mut TcpStream, host: &str, port: u16) -> Result<(), Fail> {
    s.write_all(b"\x05\x01\x00").map_err(Fail::Io)?;
    recvn(s, 2)?;
    let mut req = vec![5, 1, 0, 3, host.len() as u8];
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req).map_err(Fail::Io)?;
    let rep = recvn(s, 4)?;
    if rep[1] != 0 {
        return Err(Fail::Socks(rep_name(rep[1])));
    }
    recvn(s, if rep[3] == 4 { 18 } else { 6 })?;
    Ok(())
}

// --- the exit's address and DNS servers (bash.ws) ---

pub const LEAK_SITE: &str = "bash.ws";

/// One address the check saw: (address, country, network)
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub ip: String,
    pub country: String,
    pub asn: String,
}

/// What `exit_check` found: the address sites see, and the DNS servers that looked the test names up
#[derive(Debug, Clone, PartialEq)]
pub struct ExitInfo {
    pub ip: Option<Seen>,
    pub dns: Vec<Seen>,
}

/// bash.ws's answer (a list of {type: ip | dns | conclusion, ip, country_name, asn})
pub fn parse_leak(body: &str) -> Result<ExitInfo, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| tr("No response"))?;
    let seen = |x: &Value| Seen {
        ip: x["ip"].as_str().unwrap_or("").into(),
        country: x["country_name"].as_str().unwrap_or("").into(),
        asn: x["asn"].as_str().unwrap_or("").into(),
    };
    let list = v.as_array().ok_or_else(|| tr("No response"))?;
    Ok(ExitInfo {
        ip: list.iter().find(|x| x["type"] == "ip").map(seen),
        dns: list.iter().filter(|x| x["type"] == "dns").map(seen).collect(),
    })
}

/// The address and DNS servers of an exit (a temporary card like `check_outbound`): names under a fresh bash.ws
/// id are reached through it, so whoever looks them up (the exit's server, or this PC's DNS for Direct) is seen
pub fn exit_check(mgr: &Remote, proxy: &Value, glob: &Map<String, Value>, check_id: &str) -> Result<ExitInfo, String> {
    let port = free_port();
    let checker = checker_for(proxy, glob, check_id, port);
    if !mgr.start(&checker, glob).recv_timeout(Duration::from_secs(20)).unwrap_or(false) {
        let msg = match mgr.state(check_id) {
            State::Error(m) if !m.is_empty() => m,
            _ => tr("Could not create the check connection"),
        };
        let _ = mgr.stop(check_id).recv_timeout(Duration::from_secs(5));
        return Err(msg);
    }
    let r = (|| {
        let id = String::from_utf8_lossy(&fetch_via_socks(port, &format!("https://{LEAK_SITE}/id"), 256)?)
            .trim()
            .to_string();
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(tr("No response"));
        }
        // (connecting is enough: the name is looked up on the way; in parallel, as each may wait)
        let names: Vec<_> = (1..=4)
            .map(|n| {
                let host = format!("{n}.{id}.{LEAK_SITE}");
                std::thread::spawn(move || {
                    let local: SocketAddr = ([127, 0, 0, 1], port).into();
                    if let Ok(mut s) = TcpStream::connect_timeout(&local, PROBE_TIMEOUT) {
                        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = socks_request(&mut s, &host, 80);
                    }
                })
            })
            .collect();
        for t in names {
            let _ = t.join();
        }
        let body = fetch_via_socks(port, &format!("https://{LEAK_SITE}/dnsleak/test/{id}?json"), 64 * 1024)?;
        parse_leak(&String::from_utf8_lossy(&body))
    })();
    let detail = mgr.last_error(check_id);
    let _ = mgr.stop(check_id).recv_timeout(Duration::from_secs(5));
    r.map_err(|e| if detail.is_empty() { e } else { detail })
}

/// A speed test through an exit (a temporary card like `check_outbound`): the response time (several short
/// requests), the download and the upload (`speed_parts`), or why the exit could not be used
pub fn speed_test(mgr: &Remote, proxy: &Value, glob: &Map<String, Value>, check_id: &str) -> Result<Speed, String> {
    let port = free_port();
    let checker = checker_for(proxy, glob, check_id, port);
    if !mgr.start(&checker, glob).recv_timeout(Duration::from_secs(20)).unwrap_or(false) {
        let msg = match mgr.state(check_id) {
            State::Error(m) if !m.is_empty() => m,
            _ => tr("Could not create the check connection"),
        };
        let _ = mgr.stop(check_id).recv_timeout(Duration::from_secs(5));
        return Err(msg);
    }
    let r = speed_parts(port, glob);
    let detail = mgr.last_error(check_id);
    let _ = mgr.stop(check_id).recv_timeout(Duration::from_secs(5));
    r.map_err(|e| if detail.is_empty() { e } else { detail })
}

/// The speed test through the SOCKS5 proxy on 127.0.0.1:`port`, with the addresses the settings name (empty:
/// Cloudflare's). The upload is sized to take a few seconds: a 1 MB one first, then as much as that rate moves
/// in 6 seconds (1 to 25 MB). A failed upload is reported in the result; the rest fails the test.
pub fn speed_parts(port: u16, glob: &Map<String, Value>) -> Result<Speed, String> {
    let set = |k: &str, d: &'static str| {
        glob.get(k).and_then(Value::as_str).filter(|u| !u.is_empty()).map(str::to_string).unwrap_or(d.into())
    };
    let (down_url, up_url) = (set("speed_test_url", SPEED_URL), set("speed_test_upload_url", SPEED_UP_URL));
    let ping_url = if down_url == SPEED_URL { PING_URL.to_string() } else { down_url.clone() };
    let mut pings = vec![];
    let mut last_err = String::new();
    for _ in 0..PINGS {
        match http_via_socks(port, &ping_url, 0, PROBE_TIMEOUT.as_secs_f64(), 0, None) {
            Ok(g) => pings.push(g.ttfb_ms),
            Err(e) => last_err = e,
        }
    }
    if pings.is_empty() {
        return Err(last_err);
    }
    let g = http_via_socks(port, &down_url, 0, SPEED_SECS, SPEED_BYTES, None)?;
    if g.bytes == 0 {
        return Err(tr("No response"));
    }
    let down = Transfer { bytes: g.bytes, secs: g.secs, mbps: mbps(g.bytes, g.secs), peak_mbps: g.peak_mbps };
    let upload = |size: u64| {
        http_via_socks(port, &up_url, size, SPEED_SECS, 64 * 1024, None)
            .and_then(|g| if g.sent == 0 { Err(tr("No response")) } else { Ok(g) })
    };
    let up = upload(1_000_000).and_then(|warm| {
        let rate = warm.sent as f64 / warm.sent_secs.max(0.001);
        let size = ((rate * 6.0) as u64).clamp(1_000_000, SPEED_UP_BYTES);
        let g = if size <= warm.sent { warm } else { upload(size)? };
        Ok(Transfer { bytes: g.sent, secs: g.sent_secs, mbps: mbps(g.sent, g.sent_secs), peak_mbps: 0.0 })
    });
    let server = crate::py::urlsplit(&down_url).map(|u| u.netloc).unwrap_or_default();
    Ok(Speed { server, pings, down, up })
}

/// bytes in `secs` seconds as Mbit/s (a body that came at once counts as taking 1 ms)
pub fn mbps(bytes: u64, secs: f64) -> f64 {
    bytes as f64 * 8.0 / secs.max(0.001) / 1_000_000.0
}

/// `_check_inbound`: (ok, description) of the edited card's inbound
pub fn check_inbound(p: &Value, running: bool) -> (bool, String) {
    let ib = &p["inbound"];
    let host = ib["host"].as_str().unwrap_or("");
    let port = ib["port"].as_i64().unwrap_or(0);
    let it = ib["type"].as_str().unwrap_or("");
    if it == "tun" {
        return (true, tr("TUN: checked when it starts (needs administrator permission)"));
    }
    if running {
        return (true, tr("Running on {host_port}").replace("{host_port}", &crate::net::host_port(host, port)));
    }
    let (ok, msg) = check_port(host, port.clamp(0, 65535) as u16, matches!(it, "hysteria2" | "tuic"));
    if !ok {
        return (false, tr("Port {port}: {msg}").replace("{port}", &port.to_string()).replace("{msg}", &msg));
    }
    let cert = ib["tls_cert"].as_str().unwrap_or("");
    if crate::config::inbound_uses_cert(ib)
        && !cert.is_empty()
        && let Err(e) = load_cert_key(cert, ib["tls_key"].as_str().unwrap_or(""))
    {
        return (false, tr("Could not read the certificate/key: {e}").replace("{e}", &e));
    }
    (
        true,
        tr("Port {port} available").replace("{port}", &port.to_string())
            + &if cert.is_empty() { String::new() } else { tr(" · certificate OK") },
    )
}

/// whether a PEM certificate and key load and belong together (Python `tls.server_context`)
fn load_cert_key(cert: &str, key: &str) -> Result<(), String> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let certs: Vec<CertificateDer> = CertificateDer::pem_file_iter(cert)
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    if certs.is_empty() {
        return Err(tr("No certificate"));
    }
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| e.to_string())?;
    rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// `_probe_hint`: a hint from the failure kind and the reason the card logged
pub fn probe_hint(ot: &str, out: &Map<String, Value>) -> String {
    let g = |k: &str| out.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let (kind, reason, detail) = (g("kind"), g("reason"), g("detail").to_lowercase());
    if ot == "shadowsocks" && matches!(kind.as_str(), "timeout" | "tls" | "closed") {
        return tr(
            "Check that the cipher and password match the server (the server does not answer if they are wrong)",
        );
    }
    if ot == "hysteria2" && reason == "auth" {
        return tr("Check the Hysteria2 password");
    }
    if matches!(ot, "http" | "https" | "socks5") && reason == "auth" {
        return tr("Check the upstream proxy username/password");
    }
    if matches!(ot, "https" | "hysteria2") && detail.contains("certificate") {
        return tr(
            "If the server uses a self-signed certificate, turn off 'Verify server certificate' or pin its fingerprint",
        );
    }
    String::new()
}

/// `_on_probe_done`: (all well, the text under the button)
pub fn result_text(ot: &str, out: &Map<String, Value>, inbound: Option<(bool, String)>) -> (bool, String) {
    let g = |k: &str| out.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let ms = |k: &str| out.get(k).and_then(Value::as_f64).map_or("-".to_string(), |v| format!("{v:.0} ms"));
    let out_ok = out.get("ok") == Some(&json!(true));
    let mut line = if out_ok {
        let status = g("status");
        let mut l = tr("Outbound OK · {site} replied {value} · connect {ms} · total {ms2}")
            .replace("{site}", &g("site"))
            .replace("{value}", if status.is_empty() { "-" } else { &status })
            .replace("{ms2}", &ms("total_ms"))
            .replace("{ms}", &ms("connect_ms"));
        if !g("note").is_empty() {
            l += &format!(" ({})", g("note"));
        }
        l
    } else {
        let err = g("error");
        let mut l =
            tr("Outbound failed · {value}").replace("{value}", &if err.is_empty() { tr("unknown error") } else { err });
        if !g("detail").is_empty() {
            l += &format!("\n  \u{21b3} {}", g("detail"));
        }
        let hint = probe_hint(ot, out);
        if !hint.is_empty() {
            l += &format!("\n  \u{21b3} {hint}");
        }
        l
    };
    let mut in_ok = true;
    if let Some((ok, msg)) = inbound {
        in_ok = ok;
        line += &tr("\nInbound {value} · {in_msg}")
            .replace("{value}", &if ok { tr("OK") } else { tr("problem") })
            .replace("{in_msg}", &msg);
    }
    (out_ok && in_ok, line)
}

/// Outbound blocks a latency test can measure (every one but Block; Python `latency_targets`)
pub fn latency_targets(g: &crate::graph::Obj) -> Vec<String> {
    g.get("outbounds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|n| n["outbound"]["type"] != "block")
        .filter_map(|n| n["id"].as_str().map(String::from))
        .collect()
}

/// The exit blocks the compiled cards `cards` send to (their default and each rule's), that a latency test can
/// measure, in the graph's order
pub fn exits_in_use(g: &crate::graph::Obj, cards: &[&Value]) -> Vec<String> {
    let mut used = std::collections::HashSet::new();
    for p in cards {
        if let Some(e) = p["exit"].as_str() {
            used.insert(e.to_string());
        }
        for r in p["routes"].as_array().into_iter().flatten() {
            if let Some(b) = r["block"].as_str() {
                used.insert(b.to_string());
            }
        }
    }
    latency_targets(g).into_iter().filter(|t| used.contains(t)).collect()
}

/// A proxy that leaves through outbound block `oid`, for `check_outbound` (Python `probe.outbound_proxy`)
pub fn outbound_proxy(g: &crate::graph::Obj, oid: &str) -> Value {
    let name = crate::graph::find(g, oid).map_or(Value::String(oid.into()), |(_, n)| n["name"].clone());
    let ob = crate::graph::resolve_outbound(g, oid);
    let mut p = Value::Object(crate::config::validate_proxy(&serde_json::json!({
        "id": "__latency__", "name": name,
        "inbound": {"type": "socks5", "host": "127.0.0.1", "port": 1}, "outbound": ob,
    })));
    p["outbound"]["via"] = ob.get("via").cloned().unwrap_or(Value::Null);
    if let Some(m) = ob.get("members") {
        p["outbound"]["members"] = m.clone();
    }
    p
}

/// What a latency result depends on (the block and its chain): a result is shown only while this is unchanged
/// (Python `latency_key`)
pub fn latency_key(g: &crate::graph::Obj, oid: &str) -> Value {
    crate::graph::resolve_outbound(g, oid)
}

// --- the connection test page (Python `ui/conntest.py`) ---

/// sites tried at the same time, seconds before the test can run again, the temporary bridge card's id
pub const PROBE_WORKERS: usize = 6;
pub const PROBE_COOLDOWN: u64 = 15;
pub const BRIDGE_ID: &str = "__probe__";

/// the built-in test sites: (region, name, host); the region is translated with tr (Python `TEST_SITES`)
pub const TEST_SITES: [(&str, &str, &str); 21] = [
    ("Global", "Google", "www.google.com"),
    ("Global", "YouTube", "www.youtube.com"),
    ("Global", "Microsoft", "www.microsoft.com"),
    ("Global", "Apple", "www.apple.com"),
    ("Global", "Amazon", "www.amazon.com"),
    ("Global", "Cloudflare", "www.cloudflare.com"),
    ("Global", "GitHub", "github.com"),
    ("Global", "Wikipedia", "www.wikipedia.org"),
    ("Global", "Netflix", "www.netflix.com"),
    ("Korea", "NAVER", "www.naver.com"),
    ("Japan", "Yahoo! JAPAN", "www.yahoo.co.jp"),
    ("China", "Baidu", "www.baidu.com"),
    ("USA", "CNN", "www.cnn.com"),
    ("UK", "BBC", "www.bbc.co.uk"),
    ("Germany", "DER SPIEGEL", "www.spiegel.de"),
    ("France", "Le Monde", "www.lemonde.fr"),
    ("Brazil", "Globo", "www.globo.com"),
    ("India", "Flipkart", "www.flipkart.com"),
    ("Australia", "ABC", "www.abc.net.au"),
    ("Canada", "CBC", "www.cbc.ca"),
    ("Russia", "Yandex", "ya.ru"),
];

/// Every site of the test: (region, name, host, added by the user) (Python `ConnTestInterface.sites`)
pub fn test_sites(glob: &Map<String, Value>) -> Vec<(String, String, String, bool)> {
    let mut out: Vec<_> = TEST_SITES.iter().map(|(g, n, h)| (tr(g), n.to_string(), h.to_string(), false)).collect();
    for h in glob.get("test_sites").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        out.push((tr("Added"), h.to_string(), h.to_string(), true));
    }
    out
}

/// The temporary SOCKS5 card on 127.0.0.1:`port` that leads to the card under test (Python `bridge_for`)
pub fn bridge_for(proxy: &Value, port: u16) -> Value {
    let ob = crate::graph::chain_outbound(&proxy["inbound"]);
    let mut p = crate::config::validate_proxy(&json!({
        "id": BRIDGE_ID, "name": tr("Connection test"),
        "inbound": {"type": "socks5", "host": "127.0.0.1", "port": 1}, "outbound": ob,
    }));
    p["inbound"]["port"] = json!(port);
    if let Some(ov) = p.get_mut("overrides").and_then(Value::as_object_mut) {
        ov.insert("allowed_domains".into(), json!(["*"]));
        ov.insert("block_private".into(), json!(false));
        ov.insert("log_connections".into(), json!(false));
        ov.insert("log_close".into(), json!(false));
    }
    Value::Object(p)
}

/// A free loopback port (for a temporary card)
pub fn free_local_port() -> u16 {
    free_port()
}

/// One row's result columns: (result, connect, total, ok) (Python `ConnTestInterface._on_result`). Every method
/// (test "all"): "HEAD 405 · GET 200 · OPTIONS 204"; another method than HEAD: "OK · HTTP 200 · GET".
pub fn site_result(res: &Map<String, Value>) -> (String, String, String, bool) {
    let ms = |k: &str| res.get(k).and_then(Value::as_f64).map_or("-".to_string(), |v| format!("{v:.0} ms"));
    let g = |k: &str| res.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let ok = res.get("ok") == Some(&json!(true));
    let methods = res.get("methods").and_then(Value::as_array);
    let text = if let Some(all) = methods.filter(|_| ok) {
        all.iter()
            .map(|m| {
                let status = m[1].as_str().filter(|s| !s.is_empty() && m[2] == json!(true)).unwrap_or("-");
                format!("{} {status}", m[0].as_str().unwrap_or(""))
            })
            .collect::<Vec<_>>()
            .join(" · ")
    } else if ok {
        let text = if !g("note").is_empty() {
            tr("Connected · {note}").replace("{note}", &g("note"))
        } else {
            tr("OK · HTTP {status}").replace("{status}", &g("status"))
        };
        match g("method").as_str() {
            "" | "HEAD" => text,
            m => format!("{text} · {m}"),
        }
    } else {
        tr("Failed · {error}").replace("{error}", &g("error"))
    };
    (text, ms("connect_ms"), ms("total_ms"), ok)
}

/// what an answer's HTTP status means, in a sentence (any answer is a working connection: the code is the site's
/// reply to the test's request, which the proxy cannot see inside HTTPS)
fn status_meaning(status: &str, method: &str) -> String {
    match status.parse::<u16>().unwrap_or(0) {
        0 => tr("The route and the site's TLS server were reached, so the connection works."),
        200..=399 => tr("The site answered through the proxy (HTTP {status}), so the connection works."),
        405 | 501 => tr(
            "The site answered through the proxy, so the connection works. HTTP {status} only means the site does \
             not take the test's {method} request: not a block.",
        ),
        403 | 451 => tr(
            "The site answered through the proxy, so the connection works. HTTP {status}: the site refused the \
             request, which can mean it does not serve this exit's address or country.",
        ),
        400..=499 => tr(
            "The site answered through the proxy, so the connection works. HTTP {status} is the site's own reply to \
             the test's {method} request, not a proxy error.",
        ),
        _ => tr("The site answered through the proxy, so the connection works. HTTP {status} is a problem on the site's side."),
    }
    .replace("{status}", status)
    .replace("{method}", method)
}

/// the same in a few words, for one line per method
fn status_note(status: &str) -> String {
    match status.parse::<u16>().unwrap_or(0) {
        0 => tr("TLS server reached"),
        200..=399 => tr("answered"),
        405 | 501 => tr("the site does not take this method"),
        403 | 451 => tr("refused (maybe this exit's address or country)"),
        400..=499 => tr("the site's own reply"),
        _ => tr("a problem on the site's side"),
    }
}

/// A result row's tooltip (Python had none): for an answer, what its HTTP status means and what the site showed
/// (TLS version, certificate issuer, its Server header); with every method, one line each; when HEAD was refused
/// and GET asked instead, that; for a failure, the whole message (the column cuts it short)
pub fn site_tip(res: &Map<String, Value>) -> String {
    let g = |k: &str| res.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    if res.get("ok") != Some(&json!(true)) {
        return tr("Failed · {error}").replace("{error}", &g("error"));
    }
    let method = match g("method") {
        m if m.is_empty() => "HEAD".to_string(),
        m => m,
    };
    let mut lines = vec![];
    if let Some(all) = res.get("methods").and_then(Value::as_array) {
        lines.push(tr("Each method's answer is the site's own: the proxy cannot see the request method inside HTTPS."));
        for m in all {
            let (name, status) = (m[0].as_str().unwrap_or(""), m[1].as_str().unwrap_or(""));
            lines.push(if m[2] == json!(true) {
                let code = if status.is_empty() { String::new() } else { format!("HTTP {status} · ") };
                format!("{name}: {code}{}", status_note(status))
            } else {
                format!("{name}: {}", m[3].as_str().unwrap_or(""))
            });
        }
    } else {
        if !g("head_status").is_empty() {
            lines.push(
                tr("The site refused HEAD (HTTP {status}), so the test asked again with GET.")
                    .replace("{status}", &g("head_status")),
            );
        }
        lines.push(status_meaning(&g("status"), &method));
    }
    if !g("note").is_empty() {
        lines.push(g("note"));
    }
    let mut facts = vec![];
    if !g("tls").is_empty() {
        facts.push(g("tls"));
    }
    if !g("issuer").is_empty() {
        facts.push(tr("Certificate: {issuer}").replace("{issuer}", &g("issuer")));
    }
    if !g("server").is_empty() {
        facts.push(tr("Server: {server}").replace("{server}", &g("server")));
    }
    if !facts.is_empty() {
        lines.push(facts.join(" · "));
    }
    lines.join("\n")
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leak_answer() {
        let body = r#"[{"ip":"1.2.3.4","country_name":"Japan","asn":"AS1 X","type":"ip"},
            {"ip":"5.6.7.8","country_name":"Hong Kong","asn":"AS2 Y","type":"dns"},{"type":"conclusion"}]"#;
        let info = parse_leak(body).unwrap();
        assert_eq!(info.ip.unwrap().country, "Japan");
        assert_eq!(info.dns.len(), 1);
        assert_eq!(info.dns[0].ip, "5.6.7.8");
        assert!(parse_leak("<html>").is_err());
    }

    #[test]
    fn a_rows_tooltip_says_what_its_answer_means() {
        let res = |v: Value| v.as_object().unwrap().clone();
        let tip = site_tip(&res(json!({"ok": true, "status": "405", "tls": "TLS 1.3",
            "issuer": "Amazon", "server": "Server"})));
        assert!(tip.starts_with("The site answered through the proxy") && tip.contains("405 only means"), "{tip}");
        assert!(tip.ends_with("\nTLS 1.3 · Certificate: Amazon · Server: Server"), "{tip}");
        assert!(site_tip(&res(json!({"ok": true, "status": "200"}))).contains("(HTTP 200)"));
        assert!(site_tip(&res(json!({"ok": true, "status": "403"}))).contains("this exit's address"));
        assert!(site_tip(&res(json!({"ok": true, "status": "404"}))).contains("not a proxy error"));
        assert!(site_tip(&res(json!({"ok": true, "status": "503"}))).contains("on the site's side"));
        // a certificate this PC cannot check: no status, the note
        let tip = site_tip(&res(json!({"ok": true, "status": "", "note": "Certificate not verified"})));
        assert!(tip.contains("TLS server were reached") && tip.ends_with("\nCertificate not verified"), "{tip}");
        assert_eq!(site_tip(&res(json!({"ok": false, "error": "Timed out"}))), "Failed · Timed out");
        // a method the user chose is named
        let get = res(json!({"ok": true, "status": "405", "method": "GET"}));
        assert!(site_tip(&get).contains("the test's GET request"));
        assert_eq!(site_result(&get).0, "OK · HTTP 405 · GET");
        // auto: HEAD refused, GET answered
        let auto = res(json!({"ok": true, "status": "200", "head_status": "405", "method": "GET"}));
        assert_eq!(site_result(&auto).0, "OK · HTTP 200 · GET");
        let tip = site_tip(&auto);
        assert!(tip.starts_with("The site refused HEAD (HTTP 405), so the test asked again with GET.\n"), "{tip}");
        assert!(tip.contains("(HTTP 200)"), "{tip}");
        // every method: one line each, a failed one with its error
        let all = res(json!({"ok": true, "status": "405", "methods": [
            ["HEAD", "405", true, ""], ["GET", "200", true, ""], ["OPTIONS", "", false, "Timed out"]]}));
        assert_eq!(site_result(&all).0, "HEAD 405 · GET 200 · OPTIONS -");
        let tip = site_tip(&all);
        assert!(
            tip.contains("\nHEAD: HTTP 405 · the site does not take this method\nGET: HTTP 200 · answered\n"),
            "{tip}"
        );
        assert!(tip.contains("\nOPTIONS: Timed out"), "{tip}");
    }

    #[test]
    fn port_check() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let (ok, msg) = check_port("127.0.0.1", port, false);
        assert!(!ok, "{msg}");
        drop(l);
        assert!(check_port("localhost", port, false).0);
        assert!(!check_port("192.0.2.77", port, false).0, "an address this PC does not have");
    }

    #[test]
    fn nothing_listening() {
        let r = probe_site("www.example.com", free_port());
        assert_eq!(r["ok"], false);
        assert!(r["error"].as_str().unwrap().contains("refused"), "{r:?}");
        let (ok, text) = result_text("shadowsocks", &r, Some((true, "x".into())));
        assert!(!ok && text.contains('\n'));
    }

    #[test]
    fn socks_refusal() {
        // a SOCKS5 server that refuses every destination (rep 2: blocked)
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut b = [0u8; 300];
                let _ = s.read(&mut b);
                let _ = s.write_all(b"\x05\x00");
                let _ = s.read(&mut b);
                let _ = s.write_all(b"\x05\x02\x00\x01\x00\x00\x00\x00\x00\x00");
            }
        });
        let r = probe_site("www.example.com", port);
        assert_eq!(
            (r["kind"].as_str(), r["error"].as_str()),
            (Some("socks"), Some("Blocked (allow list / private network)"))
        );
    }
}
