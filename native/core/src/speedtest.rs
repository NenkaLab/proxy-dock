//! The response-time measures every test shares and the speed test (download, upload), all through a SOCKS5
//! proxy on 127.0.0.1:port (a running card, or a temporary card for an exit).
//!
//! - ping: a request on a connection already open, to the first byte of its answer (ICMP does not cross SOCKS, so
//!   the round trip of a small HTTP request stands for it: the proxy, the exit and the site, without the cost of
//!   opening a connection)
//! - latency: a new connection to the first byte of its answer (proxy, tunnel, TLS and the wait together)
//! - jitter: the average change from one ping to the next; loss: pings that got no answer in time

use crate::i18n::tr;
use crate::probe::{describe_error, roots, socks_connect};
use crate::sync::Locked;
use serde_json::{Map, Value, json};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, Instant};

/// one ping waits this long for its answer before it counts as lost
pub const PING_TIMEOUT: Duration = Duration::from_secs(3);
/// opening a connection for a transfer
const OPEN_TIMEOUT: Duration = Duration::from_secs(8);
/// a download or upload stops after this long even when not all the bytes went (a slow route)
pub const SPEED_MAX_SECS: f64 = 15.0;
/// how much each of the download and the upload moves (bytes; the settings' `speed_bytes`)
pub const MIN_BYTES: i64 = 1024;
pub const MAX_BYTES: i64 = 1024 * 1024 * 1024;
pub const DEFAULT_BYTES: i64 = 20 * 1024 * 1024;
/// the most one request moves: Cloudflare answers a download of 100,000,000 bytes and more with 403 and takes
/// no bigger upload, so a connection that is to move more sends another request for the rest (on the same
/// connection while the server keeps it open)
#[cfg(not(test))]
const PIECE_MOST: u64 = 99_999_999;
/// Cloudflare's downloads: asked for as they are up to 10 MiB, else as 99,999,999 bytes and read in part
const CF_EXACT: u64 = 10 * 1024 * 1024;
const CF_PIECE: u64 = 99_999_999;
#[cfg(test)]
const PIECE_MOST: u64 = 999_999;
/// the connections a transfer uses at the same time (`speed_streams`)
pub const STREAMS: [i64; 3] = [1, 4, 8];
/// pings per site in the connection test (`test_pings`; 0: none)
pub const TEST_PINGS: [i64; 4] = [0, 3, 5, 10];
/// pings before the transfers, new connections for the latency, a ping under load every so often
const IDLE_PINGS: usize = 10;
const LATENCY_TRIES: usize = 3;
const LOADED_EVERY: Duration = Duration::from_millis(200);
/// a transfer's jitter as it goes counts this many pings back (two seconds of them)
const JITTER_OF: usize = 10;
/// a transfer's progress and its curve: one point every so often
const TICK: f64 = 0.5;
/// the speed after the start (TCP's slow start) is what "steady" counts
const RAMP_SECS: f64 = 1.0;
/// how many custom servers the settings keep
pub const MAX_SERVERS: usize = 20;

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

// --- statistics ---

/// The answered pings (ms, in order) and how many got none
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LatencyStats {
    pub samples: Vec<f64>,
    pub lost: usize,
}

impl LatencyStats {
    pub fn sent(&self) -> usize {
        self.samples.len() + self.lost
    }
    pub fn min(&self) -> Option<f64> {
        self.samples.iter().copied().reduce(f64::min)
    }
    pub fn avg(&self) -> Option<f64> {
        (!self.samples.is_empty()).then(|| self.samples.iter().sum::<f64>() / self.samples.len() as f64)
    }
    pub fn median(&self) -> Option<f64> {
        let mut s = self.samples.clone();
        if s.is_empty() {
            return None;
        }
        s.sort_by(f64::total_cmp);
        let n = s.len();
        Some(if n % 2 == 1 { s[n / 2] } else { (s[n / 2 - 1] + s[n / 2]) / 2.0 })
    }
    /// the average change from one answer to the next (0 with one answer)
    pub fn jitter(&self) -> Option<f64> {
        let s = &self.samples;
        match s.len() {
            0 => None,
            1 => Some(0.0),
            n => Some(s.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / (n - 1) as f64),
        }
    }
    /// lost pings in percent of those sent
    pub fn loss_pct(&self) -> f64 {
        if self.sent() == 0 { 0.0 } else { self.lost as f64 * 100.0 / self.sent() as f64 }
    }
    pub fn to_json(&self) -> Value {
        json!({"samples": self.samples, "lost": self.lost, "sent": self.sent(), "min": self.min(),
               "median": self.median(), "avg": self.avg(), "jitter": self.jitter()})
    }
}

/// When each phase of a new connection ended, ms from its start: the local proxy (TCP and the SOCKS greeting),
/// the tunnel (CONNECT through the exit), TLS (= the tunnel's end for http), the request sent, its first byte
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Phases {
    pub proxy: f64,
    pub connect: f64,
    pub tls: f64,
    pub sent: f64,
    pub first_byte: f64,
}

impl Phases {
    pub fn to_json(&self) -> Value {
        json!({"proxy": self.proxy, "connect": self.connect, "tls": self.tls, "sent": self.sent,
               "first_byte": self.first_byte})
    }
}

// --- one connection through the proxy ---

trait Io: Read + Write + Send {}
impl<T: Read + Write + Send> Io for T {}

/// where a request goes
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub https: bool,
    pub host: String,
    pub port: u16,
    /// path and query
    pub path: String,
}

pub fn target(url: &str) -> Result<Target, String> {
    let u = crate::py::urlsplit(url)?;
    let https = match u.scheme.as_str() {
        "https" => true,
        "http" => false,
        _ => return Err(tr("The test address must start with http:// or https://")),
    };
    let (host, port) = match u.netloc.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) && !h.ends_with(':') => {
            (h.trim_matches(['[', ']']).to_string(), p.parse::<u16>().map_err(|e| e.to_string())?)
        }
        _ => (u.netloc.trim_matches(['[', ']']).to_string(), if https { 443 } else { 80 }),
    };
    if host.is_empty() {
        return Err(tr("The test address must start with http:// or https://"));
    }
    let path = if u.path.is_empty() { "/".to_string() } else { u.path.clone() };
    let path = if u.query.is_empty() { path } else { format!("{path}?{}", u.query) };
    Ok(Target { https, host, port, path })
}

struct Conn {
    /// the socket under the stream (its timeouts)
    sock: TcpStream,
    stream: Box<dyn Io>,
    /// false once the server said it closes, or an answer's end could not be told
    reusable: bool,
}

/// what came back for a request: the status, the head, and the body bytes read with it
struct Answer {
    status: u16,
    length: Option<u64>,
    chunked: bool,
    close: bool,
    /// when its first byte came
    first: Instant,
    rest: Vec<u8>,
}

impl Conn {
    /// A connection to `t` through the proxy on 127.0.0.1:`port`; each phase's end goes into `ph` (ms from `t0`)
    fn open(port: u16, t: &Target, timeout: Duration, t0: Instant, ph: &mut Phases) -> Result<Conn, String> {
        let local: SocketAddr = ([127, 0, 0, 1], port).into();
        let mut s = TcpStream::connect_timeout(&local, timeout).map_err(|e| describe_error(&e))?;
        let _ = s.set_nodelay(true);
        let _ = s.set_read_timeout(Some(timeout));
        let _ = s.set_write_timeout(Some(timeout));
        socks_connect(&mut s, &t.host, t.port, &mut || ph.proxy = ms(t0))?;
        ph.connect = ms(t0);
        let sock = crate::net::clone_stream(&s).map_err(|e| describe_error(&e))?;
        let stream: Box<dyn Io> = if t.https {
            let name = rustls::pki_types::ServerName::try_from(t.host.clone()).map_err(|e| e.to_string())?;
            let conn = rustls::ClientConnection::new(roots(), name).map_err(|e| e.to_string())?;
            let mut tls = rustls::StreamOwned::new(conn, s);
            while tls.conn.is_handshaking() {
                tls.conn.complete_io(&mut tls.sock).map_err(|e| tls_text(&e))?;
            }
            Box::new(tls)
        } else {
            Box::new(s)
        };
        ph.tls = ms(t0);
        Ok(Conn { sock, stream, reusable: true })
    }

    fn timeout(&self, d: Duration) {
        let _ = self.sock.set_read_timeout(Some(d));
        let _ = self.sock.set_write_timeout(Some(d));
    }

    /// Send a request (its body, if any, is sent by the caller) and read the answer's head
    fn send_head(&mut self, method: &str, t: &Target, body: Option<u64>, keep: bool) -> Result<(), String> {
        let mut head = format!(
            "{method} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: ProxyDock\r\nAccept-Encoding: identity\r\nConnection: {}\r\n",
            t.path,
            t.host,
            if keep { "keep-alive" } else { "close" }
        );
        if let Some(n) = body {
            head += &format!("Content-Type: application/octet-stream\r\nContent-Length: {n}\r\n");
        }
        head += "\r\n";
        self.stream.write_all(head.as_bytes()).map_err(|e| io_text(&e))?;
        self.stream.flush().map_err(|e| io_text(&e))
    }

    fn read_head(&mut self) -> Result<Answer, String> {
        let mut buf = vec![0u8; 16 * 1024];
        let mut head: Vec<u8> = vec![];
        let mut first = None;
        let end = loop {
            let n = match self.stream.read(&mut buf) {
                Ok(0) => return Err(tr("The proxy closed the connection")),
                Ok(n) => n,
                Err(e) => return Err(io_text(&e)),
            };
            first.get_or_insert_with(Instant::now);
            head.extend_from_slice(&buf[..n]);
            if let Some(p) = head.windows(4).position(|w| w == b"\r\n\r\n") {
                break p;
            }
            if head.len() > 64 * 1024 {
                return Err(tr("Not an HTTP response"));
            }
        };
        let text = String::from_utf8_lossy(&head[..end]).to_string();
        let mut lines = text.split("\r\n");
        let line = lines.next().unwrap_or("");
        let status = line
            .strip_prefix("HTTP/")
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| tr("Not an HTTP response"))?;
        let (mut length, mut chunked, mut close) = (None, false, line.starts_with("HTTP/1.0"));
        for l in lines {
            let Some((k, v)) = l.split_once(':') else { continue };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
            match k.as_str() {
                "content-length" => length = v.parse().ok(),
                "transfer-encoding" => chunked = v.contains("chunked"),
                "connection" => close = v.contains("close"),
                _ => {}
            }
        }
        Ok(Answer {
            status,
            length,
            chunked,
            close,
            first: first.unwrap_or_else(Instant::now),
            rest: head[end + 4..].to_vec(),
        })
    }

    /// Read a small answer's body to its end, so the connection can carry the next request (or mark it spent)
    fn finish(&mut self, a: &Answer, head_only: bool) {
        if a.close {
            self.reusable = false;
            return;
        }
        if head_only || matches!(a.status, 204 | 304) {
            return;
        }
        let Some(len) = a.length.filter(|n| *n <= 1024 * 1024 && !a.chunked) else {
            self.reusable = false;
            return;
        };
        let mut left = len.saturating_sub(a.rest.len() as u64);
        let mut buf = [0u8; 16 * 1024];
        while left > 0 {
            match self.stream.read(&mut buf[..left.min(16 * 1024) as usize]) {
                Ok(0) | Err(_) => {
                    self.reusable = false;
                    return;
                }
                Ok(n) => left -= n as u64,
            }
        }
    }
}

fn io_text(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::UnexpectedEof => tr("The proxy closed the connection"),
        _ => tls_text(e),
    }
}

fn tls_text(e: &std::io::Error) -> String {
    match e.get_ref().and_then(|i| i.downcast_ref::<rustls::Error>()) {
        Some(te) => tr("TLS error ({value})").replace("{value}", &te.to_string()),
        None => describe_error(e),
    }
}

// --- ping and latency ---

/// `n` pings of `method` `url` (any HTTP answer counts), on one connection kept open; a new one when the server
/// closes it or a ping is lost. With `every`, the pings are that far apart; `stop` ends them early (pings under
/// load run until the transfer is over). Each answer goes to `each` as it comes.
pub fn ping(
    port: u16,
    url: &str,
    method: &str,
    n: usize,
    every: Duration,
    stop: Option<&AtomicBool>,
    each: &dyn Fn(f64),
) -> LatencyStats {
    let mut st = LatencyStats::default();
    let Ok(t) = target(url) else {
        st.lost = n.min(IDLE_PINGS);
        return st;
    };
    let mut conn: Option<Conn> = None;
    let stopped = || stop.is_some_and(|s| s.load(Ordering::Relaxed));
    for i in 0..n {
        // (a few lost in a row with none answered: the rest would only wait as long; not under load)
        if stopped() || (stop.is_none() && st.samples.is_empty() && st.lost >= 3) {
            break;
        }
        let began = Instant::now();
        if conn.is_none() {
            match Conn::open(port, &t, PING_TIMEOUT, began, &mut Phases::default()) {
                Ok(c) => conn = Some(c),
                Err(_) => {
                    st.lost += 1;
                    pause(began, every.max(Duration::from_millis(200)), stop);
                    continue;
                }
            }
        }
        let c = conn.as_mut().unwrap();
        c.timeout(PING_TIMEOUT);
        let asked = Instant::now();
        let got = c.send_head(method, &t, None, true).and_then(|_| c.read_head());
        match got {
            Ok(a) => {
                let rtt = a.first.duration_since(asked).as_secs_f64() * 1000.0;
                st.samples.push(rtt);
                each(rtt);
                c.finish(&a, method == "HEAD");
                if !c.reusable {
                    conn = None;
                }
            }
            Err(_) => {
                st.lost += 1;
                conn = None;
            }
        }
        if i + 1 < n {
            pause(began, every, stop);
        }
    }
    st
}

/// wait until `every` after `began` (early when stopped)
fn pause(began: Instant, every: Duration, stop: Option<&AtomicBool>) {
    while began.elapsed() < every {
        if stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20).min(every.saturating_sub(began.elapsed())));
    }
}

/// A new connection and one request on it: when each phase ended
pub fn latency_once(port: u16, url: &str, method: &str, timeout: Duration) -> Result<Phases, String> {
    let t = target(url)?;
    let t0 = Instant::now();
    let mut ph = Phases::default();
    let mut c = Conn::open(port, &t, timeout, t0, &mut ph)?;
    c.send_head(method, &t, None, false)?;
    ph.sent = ms(t0);
    let a = c.read_head()?;
    ph.first_byte = a.first.duration_since(t0).as_secs_f64() * 1000.0;
    Ok(ph)
}

// --- the servers ---

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// speed.cloudflare.com: __down?bytes=N, __up
    Cloudflare,
    /// a LibreSpeed backend: garbage.php?ckSize=MB, empty.php (the url is the folder they are in)
    LibreSpeed,
    /// a large file: the first N bytes of it; no upload
    File,
    /// the user's: a download address ({bytes} in it becomes the size) and maybe an upload address
    Custom,
}

/// A speed test server
#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub id: String,
    /// untranslated: Global, Asia, Europe, North America, South America, Oceania, Africa, Middle East, Your servers
    pub region: String,
    /// untranslated country ("" for Cloudflare's nearest)
    pub country: String,
    pub city: String,
    pub provider: String,
    pub kind: Kind,
    pub url: String,
    /// Custom only: where uploads go ("" = none)
    pub upload: String,
}

impl Server {
    /// "Seoul, Korea · Vultr" (the country translated); the user's own: its name
    pub fn name(&self) -> String {
        if self.kind == Kind::Custom {
            return self.provider.clone();
        }
        if self.kind == Kind::Cloudflare {
            return format!("Cloudflare · {}", tr("nearest location"));
        }
        format!("{}, {} · {}", self.city, tr(&self.country), self.provider)
    }

    pub fn down_url(&self, bytes: u64) -> String {
        match self.kind {
            // (it answers some sizes with 403, 11 to 20 MB and over 100 MB among them: past CF_EXACT it is asked
            // for PIECE_MOST, which it takes, and the transfer reads only what it wants of it)
            Kind::Cloudflare => {
                format!("{}/__down?bytes={}", self.url, if bytes <= CF_EXACT { bytes } else { CF_PIECE })
            }
            Kind::LibreSpeed => {
                format!("{}garbage.php?ckSize={}", self.url, bytes.div_ceil(1024 * 1024).clamp(1, 1024))
            }
            Kind::File => self.url.clone(),
            Kind::Custom => self.url.replace("{bytes}", &bytes.to_string()),
        }
    }

    pub fn up_url(&self) -> Option<String> {
        match self.kind {
            Kind::Cloudflare => Some(format!("{}/__up", self.url)),
            Kind::LibreSpeed => Some(format!("{}empty.php", self.url)),
            Kind::File => None,
            Kind::Custom => (!self.upload.is_empty()).then(|| self.upload.clone()),
        }
    }

    /// what a ping asks: a small answer that can be repeated on one connection
    pub fn ping_url(&self) -> (String, &'static str) {
        match self.kind {
            Kind::Cloudflare => (format!("{}/__down?bytes=0", self.url), "GET"),
            Kind::LibreSpeed => (format!("{}empty.php", self.url), "GET"),
            Kind::File => (self.url.clone(), "HEAD"),
            Kind::Custom => (self.url.replace("{bytes}", "0"), "HEAD"),
        }
    }

    pub fn host(&self) -> String {
        target(&self.url.replace("{bytes}", "0")).map(|t| t.host).unwrap_or_default()
    }
}

const VULTR: &str = "Vultr";
const HETZNER: &str = "Hetzner";

/// the built-in servers: (id, region, country, city, provider, kind, url); the regions and countries are
/// translated with tr. Each was checked to answer (and, for Cloudflare and LibreSpeed, to take uploads).
#[rustfmt::skip]
const SERVERS: &[(&str, &str, &str, &str, &str, Kind, &str)] = &[
    ("cloudflare", "Global", "", "", "Cloudflare", Kind::Cloudflare, "https://speed.cloudflare.com"),
    // Asia
    ("vultr-sel", "Asia", "Korea", "Seoul", VULTR, Kind::File, "https://sel-kor-ping.vultr.com/vultr.com.100MB.bin"),
    ("vultr-hnd", "Asia", "Japan", "Tokyo", VULTR, Kind::File, "https://hnd-jp-ping.vultr.com/vultr.com.100MB.bin"),
    ("ls-a573", "Asia", "Japan", "Tokyo", "A573", Kind::LibreSpeed, "https://librespeed.a573.net/backend/"),
    ("vultr-osk", "Asia", "Japan", "Osaka", VULTR, Kind::File, "https://osk-jp-ping.vultr.com/vultr.com.100MB.bin"),
    ("vultr-sgp", "Asia", "Singapore", "Singapore", VULTR, Kind::File, "https://sgp-ping.vultr.com/vultr.com.100MB.bin"),
    ("hetzner-sin", "Asia", "Singapore", "Singapore", HETZNER, Kind::File, "https://sin-speed.hetzner.com/100MB.bin"),
    ("vultr-bom", "Asia", "India", "Mumbai", VULTR, Kind::File, "https://bom-in-ping.vultr.com/vultr.com.100MB.bin"),
    ("vultr-del", "Asia", "India", "Delhi", VULTR, Kind::File, "https://del-in-ping.vultr.com/vultr.com.100MB.bin"),
    ("vultr-blr", "Asia", "India", "Bangalore", VULTR, Kind::File, "https://blr-in-ping.vultr.com/vultr.com.100MB.bin"),
    // Middle East
    ("vultr-tlv", "Middle East", "Israel", "Tel Aviv", VULTR, Kind::File, "https://tlv-il-ping.vultr.com/vultr.com.100MB.bin"),
    // Europe
    ("vultr-fra", "Europe", "Germany", "Frankfurt", VULTR, Kind::File, "https://fra-de-ping.vultr.com/vultr.com.100MB.bin"),
    ("ls-clouvider-fra", "Europe", "Germany", "Frankfurt", "Clouvider", Kind::LibreSpeed, "https://fra.speedtest.clouvider.net/backend/"),
    ("hetzner-fsn", "Europe", "Germany", "Falkenstein", HETZNER, Kind::File, "https://fsn1-speed.hetzner.com/100MB.bin"),
    ("hetzner-nbg", "Europe", "Germany", "Nuremberg", HETZNER, Kind::File, "https://nbg1-speed.hetzner.com/100MB.bin"),
    ("vultr-par", "Europe", "France", "Paris", VULTR, Kind::File, "https://par-fr-ping.vultr.com/vultr.com.100MB.bin"),
    ("ovh-rbx", "Europe", "France", "Roubaix", "OVHcloud", Kind::File, "https://proof.ovh.net/files/100Mb.dat"),
    ("vultr-ams", "Europe", "Netherlands", "Amsterdam", VULTR, Kind::File, "https://ams-nl-ping.vultr.com/vultr.com.100MB.bin"),
    ("ls-clouvider-ams", "Europe", "Netherlands", "Amsterdam", "Clouvider", Kind::LibreSpeed, "https://ams.speedtest.clouvider.net/backend/"),
    ("vultr-lon", "Europe", "UK", "London", VULTR, Kind::File, "https://lon-gb-ping.vultr.com/vultr.com.100MB.bin"),
    ("ls-clouvider-lon", "Europe", "UK", "London", "Clouvider", Kind::LibreSpeed, "https://lon.speedtest.clouvider.net/backend/"),
    ("vultr-man", "Europe", "UK", "Manchester", VULTR, Kind::File, "https://man-uk-ping.vultr.com/vultr.com.100MB.bin"),
    ("vultr-waw", "Europe", "Poland", "Warsaw", VULTR, Kind::File, "https://waw-pl-ping.vultr.com/vultr.com.100MB.bin"),
    ("ls-inea", "Europe", "Poland", "Poznań", "INEA", Kind::LibreSpeed, "https://speedtest.kamilszczepanski.com/"),
    ("vultr-mad", "Europe", "Spain", "Madrid", VULTR, Kind::File, "https://mad-es-ping.vultr.com/vultr.com.100MB.bin"),
    ("vultr-sto", "Europe", "Sweden", "Stockholm", VULTR, Kind::File, "https://sto-se-ping.vultr.com/vultr.com.100MB.bin"),
    ("hetzner-hel", "Europe", "Finland", "Helsinki", HETZNER, Kind::File, "https://hel1-speed.hetzner.com/100MB.bin"),
    ("ls-cesnet", "Europe", "Czechia", "Prague", "CESNET", Kind::LibreSpeed, "https://speedtest.cesnet.cz/backend/"),
    ("ls-garr", "Europe", "Italy", "Rome", "GARR", Kind::LibreSpeed, "https://st-be-rm2.infra.garr.it/"),
    ("ls-sox", "Europe", "Serbia", "Belgrade", "SOX", Kind::LibreSpeed, "https://speedtest1.sox.rs/librespeed/backend/"),
    // North America
    ("vultr-nj", "North America", "USA", "New Jersey", VULTR, Kind::File, "https://nj-us-ping.vultr.com/vultr.com.100MB.bin"),
    ("ls-clouvider-nyc", "North America", "USA", "New York", "Clouvider", Kind::LibreSpeed, "https://nyc.speedtest.clouvider.net/backend/"),
    ("hetzner-ash", "North America", "USA", "Ashburn", HETZNER, Kind::File, "https://ash-speed.hetzner.com/100MB.bin"),
    ("vultr-ga", "North America", "USA", "Atlanta", VULTR, Kind::File, "https://ga-us-ping.vultr.com/vultr.com.100MB.bin"),
    ("ls-clouvider-atl", "North America", "USA", "Atlanta", "Clouvider", Kind::LibreSpeed, "https://atl.speedtest.clouvider.net/backend/"),
    ("vultr-fl", "North America", "USA", "Miami", VULTR, Kind::File, "https://fl-us-ping.vultr.com/vultr.com.100MB.bin"),
    ("vultr-il", "North America", "USA", "Chicago", VULTR, Kind::File, "https://il-us-ping.vultr.com/vultr.com.100MB.bin"),
    ("ls-sharktech-chi", "North America", "USA", "Chicago", "Sharktech", Kind::LibreSpeed, "https://chispeed.sharktech.net/backend/"),
    ("vultr-tx", "North America", "USA", "Dallas", VULTR, Kind::File, "https://tx-us-ping.vultr.com/vultr.com.100MB.bin"),
    ("ls-sharktech-den", "North America", "USA", "Denver", "Sharktech", Kind::LibreSpeed, "https://denspeed.sharktech.net/backend/"),
    ("ls-sharktech-las", "North America", "USA", "Las Vegas", "Sharktech", Kind::LibreSpeed, "https://lasspeed.sharktech.net/backend/"),
    ("vultr-lax", "North America", "USA", "Los Angeles", VULTR, Kind::File, "https://lax-ca-us-ping.vultr.com/vultr.com.100MB.bin"),
    ("ls-clouvider-la", "North America", "USA", "Los Angeles", "Clouvider", Kind::LibreSpeed, "https://la.speedtest.clouvider.net/backend/"),
    ("vultr-sjo", "North America", "USA", "Silicon Valley", VULTR, Kind::File, "https://sjo-ca-us-ping.vultr.com/vultr.com.100MB.bin"),
    ("vultr-wa", "North America", "USA", "Seattle", VULTR, Kind::File, "https://wa-us-ping.vultr.com/vultr.com.100MB.bin"),
    ("hetzner-hil", "North America", "USA", "Hillsboro", HETZNER, Kind::File, "https://hil-speed.hetzner.com/100MB.bin"),
    ("vultr-tor", "North America", "Canada", "Toronto", VULTR, Kind::File, "https://tor-ca-ping.vultr.com/vultr.com.100MB.bin"),
    ("ovh-bhs", "North America", "Canada", "Beauharnois", "OVHcloud", Kind::File, "https://proof.ovh.ca/files/100Mb.dat"),
    ("vultr-mex", "North America", "Mexico", "Mexico City", VULTR, Kind::File, "https://mex-mx-ping.vultr.com/vultr.com.100MB.bin"),
    // South America
    ("vultr-sao", "South America", "Brazil", "São Paulo", VULTR, Kind::File, "https://sao-br-ping.vultr.com/vultr.com.100MB.bin"),
    ("vultr-scl", "South America", "Chile", "Santiago", VULTR, Kind::File, "https://scl-cl-ping.vultr.com/vultr.com.100MB.bin"),
    // Oceania
    ("vultr-syd", "Oceania", "Australia", "Sydney", VULTR, Kind::File, "https://syd-au-ping.vultr.com/vultr.com.100MB.bin"),
    ("vultr-mel", "Oceania", "Australia", "Melbourne", VULTR, Kind::File, "https://mel-au-ping.vultr.com/vultr.com.100MB.bin"),
    // Africa
    ("vultr-jnb", "Africa", "South Africa", "Johannesburg", VULTR, Kind::File, "https://jnb-za-ping.vultr.com/vultr.com.100MB.bin"),
];

/// the built-in servers, then the user's (`speed_servers`)
pub fn servers(glob: &Map<String, Value>) -> Vec<Server> {
    let mut out: Vec<Server> = SERVERS
        .iter()
        .map(|(id, region, country, city, provider, kind, url)| Server {
            id: id.to_string(),
            region: region.to_string(),
            country: country.to_string(),
            city: city.to_string(),
            provider: provider.to_string(),
            kind: *kind,
            url: url.to_string(),
            upload: String::new(),
        })
        .collect();
    for s in glob.get("speed_servers").and_then(Value::as_array).into_iter().flatten() {
        let g = |k: &str| s[k].as_str().unwrap_or("").to_string();
        out.push(Server {
            id: g("id"),
            region: "Your servers".into(),
            country: String::new(),
            city: String::new(),
            provider: g("name"),
            kind: Kind::Custom,
            url: g("download"),
            upload: g("upload"),
        });
    }
    out
}

/// a user's server as the settings keep it, or why not (the addresses: http or https)
pub fn custom_server(id: &str, name: &str, download: &str, upload: &str) -> Result<Value, String> {
    let (download, upload) = (download.trim(), upload.trim());
    target(&download.replace("{bytes}", "0"))?;
    if !upload.is_empty() {
        target(upload)?;
    }
    let name = match name.trim() {
        "" => target(&download.replace("{bytes}", "0"))?.host,
        n => crate::py::head(n, 60).to_string(),
    };
    Ok(json!({"id": id, "name": name, "download": download, "upload": upload}))
}

/// The nearest server of `list` through the proxy, all asked at once a few at a time; None when none answered.
/// Measured by a TLS handshake after the proxy's greeting: the server itself must answer it, while a CONNECT
/// alone does not reach the server through every exit (Shadowsocks, VMess, Trojan, VLESS answer it with the
/// exit's own connection, the same for every server).
pub fn nearest(port: u16, list: &[Server]) -> Option<(Server, f64)> {
    let queue = Arc::new(Mutex::new(list.to_vec()));
    let best: Arc<Mutex<Option<(Server, f64)>>> = Arc::new(Mutex::new(None));
    let workers: Vec<_> = (0..16.min(list.len()))
        .map(|_| {
            let (queue, best) = (queue.clone(), best.clone());
            std::thread::spawn(move || {
                loop {
                    let Some(s) = queue.locked().pop() else { break };
                    let Ok(t) = target(&s.ping_url().0) else { continue };
                    let t0 = Instant::now();
                    let mut ph = Phases::default();
                    if Conn::open(port, &t, PING_TIMEOUT, t0, &mut ph).is_ok() {
                        // (an http server has no handshake: its CONNECT is what there is)
                        let d = if t.https { ph.tls - ph.proxy } else { ph.connect - ph.proxy };
                        let mut b = best.locked();
                        if b.as_ref().is_none_or(|(_, x)| d < *x) {
                            *b = Some((s, d));
                        }
                    }
                }
            })
        })
        .collect();
    for w in workers {
        let _ = w.join();
    }
    best.locked().take()
}

// --- the transfers ---

/// one download or upload
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transfer {
    pub bytes: u64,
    /// from the requests to the last byte (an upload: to the server's answer)
    pub secs: f64,
    pub mbps: f64,
    /// after the first second (TCP's slow start), when it ran longer than two (an upload: = mbps)
    pub steady_mbps: f64,
    /// the fastest half second (0: shorter than that, or an upload)
    pub peak_mbps: f64,
    pub streams: usize,
    /// how the first connection opened (its latency); for an upload, a new connection to the upload server
    /// apart (the answer only comes after the body), all zero when that failed
    pub phases: Phases,
    /// pings while it ran
    pub loaded: LatencyStats,
    /// Mbps every half second
    pub curve: Vec<f64>,
}

impl Transfer {
    pub fn to_json(&self) -> Value {
        json!({"bytes": self.bytes, "secs": self.secs, "mbps": self.mbps, "steady_mbps": self.steady_mbps,
               "peak_mbps": self.peak_mbps, "streams": self.streams, "phases": self.phases.to_json(),
               "loaded": self.loaded.to_json(), "curve": self.curve})
    }
}

/// what a running test reports every half second
#[derive(Clone, Debug, Default)]
pub struct Progress {
    /// "server" (finding the nearest), "idle", "down", "up"
    pub stage: &'static str,
    pub mbps: f64,
    pub secs: f64,
    pub bytes: u64,
    /// the latest ping (ms), and how much the last few differ from one to the next
    pub ping: Option<f64>,
    pub jitter: Option<f64>,
    pub server: String,
}

/// bytes in `secs` seconds as Mbit/s (a body that came at once counts as taking 1 ms)
pub fn mbps(bytes: u64, secs: f64) -> f64 {
    bytes as f64 * 8.0 / secs.max(0.001) / 1_000_000.0
}

/// how many connections carry `total` bytes: at most `streams`, at least 64 KB each
pub fn streams_for(total: u64, streams: usize) -> usize {
    streams.clamp(1, 8).min(total.div_ceil(64 * 1024) as usize).max(1)
}

/// `total` bytes as `n` shares, the remainder on the first ones
pub fn shares(total: u64, n: usize) -> Vec<u64> {
    let n = n.max(1) as u64;
    (0..n).map(|i| total / n + u64::from(i < total % n)).collect()
}

struct StreamEnd {
    end: Option<Instant>,
    phases: Phases,
    err: Option<String>,
}

/// One direction with `streams` connections at once, `total` bytes in all (`down_url(share)` or POSTs to `up`),
/// pings to `ping` while it runs; `report` every half second
#[allow(clippy::too_many_arguments)]
pub fn transfer(
    port: u16,
    down_url: &(dyn Fn(u64) -> String + Sync),
    up: Option<&str>,
    total: u64,
    streams: usize,
    ping_at: (&str, &str),
    stage: &'static str,
    report: &(dyn Fn(Progress) + Sync),
) -> Result<Transfer, String> {
    let n = streams_for(total, streams);
    let counter = AtomicU64::new(0);
    let stop = AtomicBool::new(false);
    let pings_stop = AtomicBool::new(false);
    let last_pings: Mutex<LatencyStats> = Mutex::default();
    let gate = Barrier::new(n + 1);
    let parts = shares(total, n);
    let (mut ends, loaded, curve, samples, t_start) = std::thread::scope(|sc| {
        let handles: Vec<_> = parts
            .iter()
            .map(|&share| {
                let (counter, stop, gate) = (&counter, &stop, &gate);
                sc.spawn(move || {
                    let first = share.min(PIECE_MOST);
                    let url = match up {
                        Some(u) => u.to_string(),
                        None => down_url(first),
                    };
                    let opened = Instant::now();
                    let mut ph = Phases::default();
                    let conn =
                        target(&url).and_then(|t| Conn::open(port, &t, OPEN_TIMEOUT, opened, &mut ph).map(|c| (t, c)));
                    gate.wait();
                    let (t, c) = match conn {
                        Ok(x) => x,
                        Err(e) => return StreamEnd { end: None, phases: ph, err: Some(e) },
                    };
                    let r = pieces(port, down_url, up, share, (t, c, opened), &mut ph, counter, stop);
                    match r {
                        Ok(end) => StreamEnd { end: Some(end), phases: ph, err: None },
                        Err(e) => StreamEnd { end: None, phases: ph, err: Some(e) },
                    }
                })
            })
            .collect();
        // pings under load, on their own connection
        let pinger = {
            let (pings_stop, last_pings) = (&pings_stop, &last_pings);
            sc.spawn(move || {
                ping(port, ping_at.0, ping_at.1, usize::MAX, LOADED_EVERY, Some(pings_stop), &|v| {
                    let mut last = last_pings.locked();
                    if last.samples.len() == JITTER_OF {
                        last.samples.remove(0);
                    }
                    last.samples.push(v);
                })
            })
        };
        // every connection open (or failed): the clock starts
        gate.wait();
        let started = Instant::now();
        let mut samples: Vec<(f64, u64)> = vec![(0.0, 0)];
        let mut curve = vec![];
        let mut next_tick = TICK;
        while handles.iter().any(|h| !h.is_finished()) {
            std::thread::sleep(Duration::from_millis(50));
            let secs = started.elapsed().as_secs_f64();
            let bytes = counter.load(Ordering::Relaxed);
            samples.push((secs, bytes));
            // (every byte gone, an upload waits for the server's answer: no more points, they would say 0)
            if secs >= next_tick && bytes >= total {
                next_tick += TICK;
            } else if secs >= next_tick {
                let before = samples.iter().rev().find(|(s, _)| *s <= secs - TICK).copied().unwrap_or((0.0, 0));
                let rate = mbps(bytes - before.1, secs - before.0);
                curve.push(rate);
                let (ping, jitter) = {
                    let last = last_pings.locked();
                    // (one ping alone has nothing to differ from)
                    (last.samples.last().copied(), last.jitter().filter(|_| last.samples.len() > 1))
                };
                report(Progress { stage, mbps: rate, secs, bytes, ping, jitter, server: String::new() });
                next_tick += TICK;
            }
            if secs > SPEED_MAX_SECS {
                stop.store(true, Ordering::Relaxed);
            }
        }
        let ends: Vec<StreamEnd> = handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or(StreamEnd { end: None, phases: Phases::default(), err: Some(tr("No response")) })
            })
            .collect();
        pings_stop.store(true, Ordering::Relaxed);
        let loaded = pinger.join().unwrap_or_default();
        (ends, loaded, curve, samples, started)
    });
    let bytes = counter.load(Ordering::Relaxed);
    let end = ends.iter().filter_map(|e| e.end).max();
    let Some(end) = end.filter(|_| bytes > 0) else {
        return Err(ends.iter_mut().find_map(|e| e.err.take()).unwrap_or_else(|| tr("No response")));
    };
    let secs = end.saturating_duration_since(t_start).as_secs_f64();
    let rate = mbps(bytes, secs);
    // An upload's bytes count when written, and buffers on the way take a lot at once: only the whole (to the
    // server's answer) says how fast the route is, so it has neither a steady part nor a peak.
    let (steady, peak) = if up.is_some() {
        (rate, 0.0)
    } else {
        // after the first second, when there is more than one more
        let steady = match samples.iter().find(|(s, _)| *s >= RAMP_SECS) {
            Some(&(s, b)) if secs > RAMP_SECS + 1.0 && bytes > b => mbps(bytes - b, secs - s),
            _ => rate,
        };
        // the best half second: a window sliding over the samples
        let mut samples = samples;
        samples.push((secs, bytes));
        let peak = samples
            .iter()
            .filter(|(t, _)| *t >= TICK)
            .filter_map(|&(t, b)| {
                let &(t0, b0) = samples.iter().rev().find(|(s, _)| *s <= t - TICK)?;
                Some(mbps(b.saturating_sub(b0), t - t0))
            })
            .fold(0.0, f64::max);
        (steady, peak)
    };
    Ok(Transfer {
        bytes,
        secs,
        mbps: rate,
        steady_mbps: steady,
        peak_mbps: peak,
        streams: n,
        phases: ends.first().map(|e| e.phases).unwrap_or_default(),
        loaded,
        curve,
    })
}

/// One connection's `share` in requests of at most PIECE_MOST: downloads ask `down_url(piece)`, uploads POST to
/// `up`. The first goes on `first` (opened at its instant; its phases into `ph`), each next one on the same
/// connection while the server keeps it open (once more on a new one when a kept one fails), else on a new one.
/// Until the share went, a download sends less than asked or time is up; when the last came.
#[allow(clippy::too_many_arguments)]
fn pieces(
    port: u16,
    down_url: &(dyn Fn(u64) -> String + Sync),
    up: Option<&str>,
    share: u64,
    first: (Target, Conn, Instant),
    ph: &mut Phases,
    counter: &AtomicU64,
    stop: &AtomicBool,
) -> Result<Instant, String> {
    let (t, c, opened) = first;
    let mut conn = Some((t, c, opened));
    let (mut done, mut end, mut retried) = (0u64, None, false);
    let mut n = 0usize;
    while done < share && !(n > 0 && stop.load(Ordering::Relaxed)) {
        let piece = (share - done).min(PIECE_MOST);
        let keep = done + piece < share;
        let (t, mut c, t0, reused) = match conn.take() {
            Some((t, c, t0)) => (t, c, t0, n > 0),
            None => {
                let t = target(&match up {
                    Some(u) => u.to_string(),
                    None => down_url(piece),
                })?;
                let t0 = Instant::now();
                let c = Conn::open(port, &t, OPEN_TIMEOUT, t0, &mut Phases::default())?;
                (t, c, t0, false)
            }
        };
        // (a kept connection asks with the new size: the same host and port)
        let t = if reused && up.is_none() { target(&down_url(piece))? } else { t };
        let mut scratch = Phases::default();
        let p = if n == 0 { &mut *ph } else { &mut scratch };
        let r = if up.is_some() {
            send_body(&mut c, &t, piece, keep, counter, stop, t0, p)
        } else {
            read_body(&mut c, &t, piece, keep, counter, stop, t0, p)
        };
        let (e, k) = match r {
            Ok(x) => x,
            // the server closed a kept connection while it waited: once more on a new one
            Err(_) if reused && !retried => {
                retried = true;
                let _ = c.sock.shutdown(std::net::Shutdown::Both);
                continue;
            }
            Err(e) => {
                let _ = c.sock.shutdown(std::net::Shutdown::Both);
                return Err(e);
            }
        };
        (end, done, retried, n) = (Some(e), done + k, false, n + 1);
        if k < piece || !c.reusable {
            let _ = c.sock.shutdown(std::net::Shutdown::Both);
            if k < piece {
                break;
            }
        } else {
            conn = Some((t, c, Instant::now()));
        }
    }
    if let Some((_, c, _)) = conn {
        let _ = c.sock.shutdown(std::net::Shutdown::Both);
    }
    end.ok_or_else(|| tr("No response"))
}

/// GET and read `share` bytes of the body (or to its end): when the last came, and how many. `keep` asks the
/// server to keep the connection for another request; it stays reusable when the whole body came.
#[allow(clippy::too_many_arguments)]
fn read_body(
    c: &mut Conn,
    t: &Target,
    share: u64,
    keep: bool,
    counter: &AtomicU64,
    stop: &AtomicBool,
    opened: Instant,
    ph: &mut Phases,
) -> Result<(Instant, u64), String> {
    c.send_head("GET", t, None, keep)?;
    ph.sent = ms(opened);
    let a = c.read_head()?;
    ph.first_byte = a.first.duration_since(opened).as_secs_f64() * 1000.0;
    if !(200..300).contains(&a.status) {
        return Err(format!("HTTP {}", a.status));
    }
    let want = a.length.map_or(share, |l| l.min(share));
    let mut got = (a.rest.len() as u64).min(want);
    counter.fetch_add(got, Ordering::Relaxed);
    let mut last = Instant::now();
    let mut buf = vec![0u8; 64 * 1024];
    while got < want && !stop.load(Ordering::Relaxed) {
        let room = (want - got).min(buf.len() as u64) as usize;
        match c.stream.read(&mut buf[..room]) {
            Ok(0) => break,
            Ok(k) => {
                got += k as u64;
                counter.fetch_add(k as u64, Ordering::Relaxed);
                last = Instant::now();
            }
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) if got > 0 && matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                break;
            }
            Err(e) => return Err(io_text(&e)),
        }
    }
    c.reusable = keep && !a.close && !a.chunked && a.length == Some(got);
    Ok((last, got))
}

/// POST `share` zero bytes: when the server answered (or, out of time, when the last went), and how many went.
/// `keep` asks the server to keep the connection for another request.
#[allow(clippy::too_many_arguments)]
fn send_body(
    c: &mut Conn,
    t: &Target,
    share: u64,
    keep: bool,
    counter: &AtomicU64,
    stop: &AtomicBool,
    opened: Instant,
    ph: &mut Phases,
) -> Result<(Instant, u64), String> {
    c.send_head("POST", t, Some(share), keep)?;
    ph.sent = ms(opened);
    let zeros = vec![0u8; 64 * 1024];
    let mut sent = 0u64;
    let mut last = Instant::now();
    while sent < share {
        if stop.load(Ordering::Relaxed) {
            c.reusable = false;
            return Ok((last, sent));
        }
        let k = (share - sent).min(zeros.len() as u64) as usize;
        c.stream.write_all(&zeros[..k]).map_err(|e| io_text(&e))?;
        sent += k as u64;
        counter.fetch_add(k as u64, Ordering::Relaxed);
        last = Instant::now();
    }
    c.stream.flush().map_err(|e| io_text(&e))?;
    let a = c.read_head()?;
    ph.first_byte = a.first.duration_since(opened).as_secs_f64() * 1000.0;
    if !(200..300).contains(&a.status) {
        return Err(format!("HTTP {}", a.status));
    }
    if keep {
        c.finish(&a, false);
    } else {
        c.reusable = false;
    }
    Ok((a.first, sent))
}

// --- the whole test ---

/// The speed test through a temporary card (`card`: a SOCKS5 inbound on loopback, as probe::checker_for or
/// probe::bridge_as make one): started, measured, stopped
pub fn speed_through(
    mgr: &crate::manager::Remote,
    card: &Value,
    glob: &Map<String, Value>,
    report: &(dyn Fn(Progress) + Sync),
) -> Result<Speed, String> {
    let id = card["id"].as_str().unwrap_or("").to_string();
    let port = card["inbound"]["port"].as_u64().unwrap_or(0) as u16;
    if !mgr.start(card, glob).recv_timeout(Duration::from_secs(20)).unwrap_or(false) {
        let msg = match mgr.state(&id) {
            crate::manager::State::Error(m) if !m.is_empty() => m,
            _ => tr("Could not create the check connection"),
        };
        let _ = mgr.stop(&id).recv_timeout(Duration::from_secs(5));
        return Err(msg);
    }
    let r = speed_parts(port, glob, report);
    let detail = mgr.last_error(&id);
    let _ = mgr.stop(&id).recv_timeout(Duration::from_secs(5));
    r.map_err(|e| if detail.is_empty() { e } else { detail })
}

/// a speed test's result
#[derive(Clone, Debug, PartialEq)]
pub struct Speed {
    /// where it downloaded from, and uploaded to when that is another server
    pub server: Server,
    pub up_server: Option<Server>,
    /// pings before the transfers, and new connections' latency (the middle one of a few)
    pub idle: LatencyStats,
    pub latency: Option<Phases>,
    pub down: Transfer,
    pub up: Result<Transfer, String>,
    /// the size asked for each direction
    pub bytes: u64,
}

impl Speed {
    pub fn to_json(&self) -> Value {
        json!({
            "server": self.server.name(), "host": self.server.host(),
            "up_server": self.up_server.as_ref().map(Server::name),
            "idle": self.idle.to_json(), "latency": self.latency.map(|p| p.to_json()),
            "down": self.down.to_json(),
            "up": match &self.up { Ok(t) => t.to_json(), Err(e) => json!({"error": e}) },
            "bytes": self.bytes,
        })
    }
}

/// the settings' choices: (server id or "auto", bytes each way, connections)
pub fn settings(glob: &Map<String, Value>) -> (String, u64, usize) {
    let id = glob.get("speed_server").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("auto");
    let bytes = glob.get("speed_bytes").and_then(Value::as_i64).unwrap_or(DEFAULT_BYTES).clamp(MIN_BYTES, MAX_BYTES);
    let streams = glob.get("speed_streams").and_then(Value::as_i64).filter(|n| STREAMS.contains(n)).unwrap_or(4);
    (id.to_string(), bytes as u64, streams as usize)
}

/// the middle one of a few new connections' latency
fn median_latency(port: u16, url: &str, method: &str) -> Option<Phases> {
    let mut tries: Vec<Phases> =
        (0..LATENCY_TRIES).filter_map(|_| latency_once(port, url, method, PING_TIMEOUT).ok()).collect();
    tries.sort_by(|a, b| a.first_byte.total_cmp(&b.first_byte));
    tries.get(tries.len() / 2).copied()
}

/// The speed test through the SOCKS5 proxy on 127.0.0.1:`port`, with the server and sizes the settings name:
/// the idle pings and latency, the download, then the upload (to Cloudflare when the server takes none). A
/// failed upload is reported in the result; the rest fails the test.
pub fn speed_parts(port: u16, glob: &Map<String, Value>, report: &(dyn Fn(Progress) + Sync)) -> Result<Speed, String> {
    let (id, bytes, streams) = settings(glob);
    let list = servers(glob);
    let cloudflare = list[0].clone();
    let (server, up_server) = if id == "auto" {
        report(Progress { stage: "server", ..Progress::default() });
        let builtin: Vec<Server> = list.iter().filter(|s| s.kind != Kind::Custom).cloned().collect();
        let (best, _) = nearest(port, &builtin).ok_or_else(|| tr("No speed test server answered"))?;
        let up = if best.up_url().is_some() {
            None
        } else {
            let takes: Vec<Server> = builtin.iter().filter(|s| s.up_url().is_some()).cloned().collect();
            Some(nearest(port, &takes).map(|(s, _)| s).unwrap_or(cloudflare.clone()))
        };
        (best, up)
    } else {
        let s = list.iter().find(|s| s.id == id).cloned().unwrap_or(cloudflare.clone());
        let up = (s.kind == Kind::File).then(|| cloudflare.clone());
        (s, up)
    };
    let name = server.name();
    let at = |stage| Progress { stage, server: name.clone(), ..Progress::default() };
    report(at("idle"));
    let (ping_url, method) = server.ping_url();
    let idle = ping(port, &ping_url, method, IDLE_PINGS, Duration::ZERO, None, &|v| {
        report(Progress { ping: Some(v), ..at("idle") })
    });
    if idle.samples.is_empty() {
        // why: one more try that keeps its error
        return Err(latency_once(port, &ping_url, method, PING_TIMEOUT).err().unwrap_or_else(|| tr("No response")));
    }
    let latency = median_latency(port, &ping_url, method);
    report(at("down"));
    let down =
        transfer(port, &|share| server.down_url(share), None, bytes, streams, (&ping_url, method), "down", &|p| {
            report(Progress { server: name.clone(), ..p })
        })?;
    let up_to = up_server.as_ref().unwrap_or(&server);
    let up = match up_to.up_url() {
        None => Err(tr("This server takes no uploads")),
        Some(url) => {
            report(at("up"));
            let (up_ping, up_method) = up_to.ping_url();
            // (an upload's answer comes after the whole body: its latency is the upload server's, measured
            // apart, the idle one when it is the same server)
            let up_latency = match &up_server {
                Some(_) => median_latency(port, &up_ping, up_method),
                None => latency,
            };
            transfer(port, &|_| String::new(), Some(&url), bytes, streams, (&up_ping, up_method), "up", &|p| {
                report(Progress { server: name.clone(), ..p })
            })
            .map(|mut t| {
                t.phases = up_latency.unwrap_or_default();
                t
            })
        }
    };
    Ok(Speed { server, up_server, idle, latency, down, up, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statistics() {
        let s = LatencyStats { samples: vec![40.0, 44.0, 42.0, 50.0], lost: 1 };
        assert_eq!(s.min(), Some(40.0));
        assert_eq!(s.median(), Some(43.0));
        assert_eq!(s.avg(), Some(44.0));
        // |44-40| + |42-44| + |50-42| = 14 over 3
        assert!((s.jitter().unwrap() - 14.0 / 3.0).abs() < 1e-9);
        assert_eq!(s.sent(), 5);
        assert!((s.loss_pct() - 20.0).abs() < 1e-9);
        let none = LatencyStats::default();
        assert_eq!((none.min(), none.median(), none.jitter(), none.loss_pct()), (None, None, None, 0.0));
        assert_eq!(LatencyStats { samples: vec![7.0], lost: 0 }.jitter(), Some(0.0));
    }

    #[test]
    fn server_addresses() {
        let list = servers(&Map::new());
        let cf = &list[0];
        assert_eq!(cf.down_url(1000), "https://speed.cloudflare.com/__down?bytes=1000");
        assert_eq!(cf.down_url(15_000_000), "https://speed.cloudflare.com/__down?bytes=99999999");
        assert_eq!(cf.up_url().unwrap(), "https://speed.cloudflare.com/__up");
        assert_eq!(cf.ping_url(), ("https://speed.cloudflare.com/__down?bytes=0".into(), "GET"));
        let ls = list.iter().find(|s| s.id == "ls-a573").unwrap();
        assert_eq!(ls.down_url(20 * 1024 * 1024), "https://librespeed.a573.net/backend/garbage.php?ckSize=20");
        assert_eq!(ls.down_url(1024), "https://librespeed.a573.net/backend/garbage.php?ckSize=1");
        assert_eq!(ls.up_url().unwrap(), "https://librespeed.a573.net/backend/empty.php");
        let file = list.iter().find(|s| s.id == "vultr-sel").unwrap();
        assert_eq!(file.up_url(), None);
        assert_eq!(file.ping_url().1, "HEAD");
        assert_eq!(file.host(), "sel-kor-ping.vultr.com");
        // ids are unique, every address parses
        let mut ids: Vec<&str> = list.iter().map(|s| s.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), list.len());
        assert!(list.iter().all(|s| target(&s.down_url(1)).is_ok()));
        // the user's
        let v = custom_server("c1", "", "http://10.0.0.1:8080/dl?n={bytes}", "").unwrap();
        assert_eq!(v["name"], "10.0.0.1");
        let mut g = Map::new();
        g.insert("speed_servers".into(), json!([v]));
        let mine = servers(&g).pop().unwrap();
        assert_eq!((mine.kind, mine.down_url(5)), (Kind::Custom, "http://10.0.0.1:8080/dl?n=5".to_string()));
        assert_eq!(mine.up_url(), None);
        assert!(custom_server("c2", "x", "ftp://a/b", "").is_err());
        assert!(custom_server("c2", "x", "https://a/b", "nope").is_err());
    }

    #[test]
    fn sizes_and_shares() {
        assert_eq!(streams_for(1024, 4), 1);
        assert_eq!(streams_for(200 * 1024, 4), 4);
        assert_eq!(streams_for(20 << 20, 8), 8);
        assert_eq!(shares(10, 3), vec![4, 3, 3]);
        assert_eq!(shares(20 << 20, 4).iter().sum::<u64>(), 20 << 20);
        let (id, bytes, streams) = settings(&Map::new());
        assert_eq!((id.as_str(), bytes, streams), ("auto", DEFAULT_BYTES as u64, 4));
    }

    /// a SOCKS5 proxy (no auth) on loopback that connects where it is asked
    fn socks_proxy() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut c = c;
                    let mut b = [0u8; 512];
                    let _ = c.read(&mut b);
                    let _ = c.write_all(b"\x05\x00");
                    let n = c.read(&mut b).unwrap_or(0);
                    if n < 7 {
                        return;
                    }
                    let len = b[4] as usize;
                    let host = String::from_utf8_lossy(&b[5..5 + len]).to_string();
                    let p = u16::from_be_bytes([b[5 + len], b[6 + len]]);
                    let Ok(up) = TcpStream::connect((host.as_str(), p)) else {
                        let _ = c.write_all(b"\x05\x05\x00\x01\x00\x00\x00\x00\x00\x00");
                        return;
                    };
                    let _ = c.write_all(b"\x05\x00\x00\x01\x00\x00\x00\x00\x00\x00");
                    let (mut a, mut b2) =
                        (crate::net::clone_stream(&c).unwrap(), crate::net::clone_stream(&up).unwrap());
                    let (mut c2, mut up2) = (c, up);
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut a, &mut up2);
                        let _ = up2.shutdown(std::net::Shutdown::Write);
                    });
                    let _ = std::io::copy(&mut b2, &mut c2);
                    let _ = c2.shutdown(std::net::Shutdown::Write);
                });
            }
        });
        port
    }

    /// what a test web server saw: the connections, and each big GET's and POST's size
    #[derive(Default)]
    struct Seen {
        conns: usize,
        sizes: Vec<usize>,
    }

    /// a web server: keep-alive answers to small requests ("/close" closes after each), GET /big?n=N sends N
    /// bytes, POST reads its body and answers "ok" (both keep the connection when asked to)
    fn web() -> u16 {
        web_seen().0
    }

    fn web_seen() -> (u16, Arc<Mutex<Seen>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                seen2.locked().conns += 1;
                let seen = seen2.clone();
                std::thread::spawn(move || {
                    let mut s = s;
                    let mut buf = vec![0u8; 64 * 1024];
                    loop {
                        let mut head = vec![];
                        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                            match s.read(&mut buf) {
                                Ok(0) | Err(_) => return,
                                Ok(n) => head.extend_from_slice(&buf[..n]),
                            }
                        }
                        let text = String::from_utf8_lossy(&head).to_string();
                        let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
                        let keep = text.to_ascii_lowercase().contains("connection: keep-alive")
                            && !path.starts_with("/close-big");
                        let path = path.replacen("/close-big", "/big", 1);
                        let conn = if keep { "keep-alive" } else { "close" };
                        if text.starts_with("POST") {
                            let len: usize = text
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().to_string())
                                })
                                .and_then(|v| v.parse().ok())
                                .unwrap_or(0);
                            let end = head.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                            let mut got = head.len() - end;
                            while got < len {
                                match s.read(&mut buf[..(len - got).min(64 * 1024)]) {
                                    Ok(0) | Err(_) => return,
                                    Ok(n) => got += n,
                                }
                            }
                            seen.locked().sizes.push(len);
                            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: {conn}\r\n\r\nok");
                            if keep {
                                continue;
                            }
                            return;
                        }
                        if let Some(n) = path.strip_prefix("/big?n=").and_then(|n| n.parse::<usize>().ok()) {
                            seen.locked().sizes.push(n);
                            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {n}\r\nConnection: {conn}\r\n\r\n");
                            let chunk = vec![b'x'; 64 * 1024];
                            let mut left = n;
                            while left > 0 {
                                let k = left.min(chunk.len());
                                if s.write_all(&chunk[..k]).is_err() {
                                    return;
                                }
                                left -= k;
                            }
                            if keep {
                                continue;
                            }
                            return;
                        }
                        let close = path == "/close";
                        let body = if text.starts_with("HEAD") { "" } else { "hi" };
                        let _ = write!(
                            s,
                            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: {}\r\n\r\n{body}",
                            if close { "close" } else { "keep-alive" }
                        );
                        if close {
                            return;
                        }
                    }
                });
            }
        });
        (port, seen)
    }

    #[test]
    fn pings_on_one_connection_and_after_a_close() {
        let (proxy, w) = (socks_proxy(), web());
        let s = ping(proxy, &format!("http://127.0.0.1:{w}/"), "GET", 5, Duration::ZERO, None, &|_| {});
        assert_eq!((s.samples.len(), s.lost), (5, 0), "{s:?}");
        let s = ping(proxy, &format!("http://127.0.0.1:{w}/"), "HEAD", 3, Duration::ZERO, None, &|_| {});
        assert_eq!((s.samples.len(), s.lost), (3, 0), "{s:?}");
        let s = ping(proxy, &format!("http://127.0.0.1:{w}/close"), "GET", 4, Duration::ZERO, None, &|_| {});
        assert_eq!((s.samples.len(), s.lost), (4, 0), "{s:?}");
        // nothing there: every ping lost
        let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let s = ping(proxy, &format!("http://127.0.0.1:{dead}/"), "GET", 2, Duration::ZERO, None, &|_| {});
        assert_eq!((s.samples.len(), s.lost), (0, 2));
        // the phases of a new connection come in order
        let ph = latency_once(proxy, &format!("http://127.0.0.1:{w}/"), "GET", PING_TIMEOUT).unwrap();
        assert!(0.0 < ph.proxy && ph.proxy <= ph.connect && ph.connect <= ph.tls, "{ph:?}");
        assert!(ph.tls <= ph.sent && ph.sent <= ph.first_byte, "{ph:?}");
    }

    #[test]
    fn transfers_in_parallel() {
        let (proxy, w) = (socks_proxy(), web());
        let url = |n: u64| format!("http://127.0.0.1:{w}/big?n={n}");
        let ping_url = format!("http://127.0.0.1:{w}/");
        let ticks = Mutex::new(0);
        let d =
            transfer(proxy, &url, None, 4_000_000, 4, (&ping_url, "GET"), "down", &|_| *ticks.locked() += 1).unwrap();
        assert_eq!((d.bytes, d.streams), (4_000_000, 4), "{d:?}");
        assert!(d.mbps > 1.0 && d.secs > 0.0, "{d:?}");
        assert!(d.phases.first_byte >= d.phases.sent && d.phases.sent > 0.0, "{d:?}");
        let up = format!("http://127.0.0.1:{w}/up");
        let u = transfer(proxy, &url, Some(&up), 2_000_000, 2, (&ping_url, "GET"), "up", &|_| {}).unwrap();
        assert_eq!((u.bytes, u.streams), (2_000_000, 2), "{u:?}");
        // a server that is not there
        let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let bad = |_: u64| format!("http://127.0.0.1:{dead}/big?n=10");
        assert!(transfer(proxy, &bad, None, 1000, 1, (&ping_url, "GET"), "down", &|_| {}).is_err());
    }

    /// more than one request takes (as Cloudflare does): the rest in parts on the same connection, both ways
    #[test]
    fn big_transfers_in_parts_on_one_connection() {
        let (proxy, w) = (socks_proxy(), web());
        let ping_url = format!("http://127.0.0.1:{w}/");
        let (big, seen) = web_seen();
        let url = |n: u64| format!("http://127.0.0.1:{big}/big?n={n}");
        let total = PIECE_MOST * 2 + 5;
        let parts = vec![PIECE_MOST as usize, PIECE_MOST as usize, 5];
        let d = transfer(proxy, &url, None, total, 1, (&ping_url, "GET"), "down", &|_| {}).unwrap();
        assert_eq!(d.bytes, total, "{d:?}");
        let got = std::mem::take(&mut *seen.locked());
        assert_eq!((got.conns, got.sizes), (1, parts.clone()));
        let up = format!("http://127.0.0.1:{big}/up");
        let u = transfer(proxy, &url, Some(&up), total, 1, (&ping_url, "GET"), "up", &|_| {}).unwrap();
        assert_eq!(u.bytes, total, "{u:?}");
        let got = std::mem::take(&mut *seen.locked());
        assert_eq!((got.conns, got.sizes), (1, parts));
        // a server that closes after each answer: a new connection for each part
        let (close, seen) = web_seen();
        let url = |n: u64| format!("http://127.0.0.1:{close}/close-big?n={n}");
        let d = transfer(proxy, &url, None, total, 1, (&ping_url, "GET"), "down", &|_| {}).unwrap();
        let conns = seen.locked().conns;
        assert_eq!((d.bytes, conns), (total, 3), "{d:?}");
    }

    #[test]
    fn the_whole_test_with_a_custom_server() {
        let (proxy, w) = (socks_proxy(), web());
        let mut g = Map::new();
        let s = custom_server(
            "c1",
            "Here",
            &format!("http://127.0.0.1:{w}/big?n={{bytes}}"),
            &format!("http://127.0.0.1:{w}/up"),
        )
        .unwrap();
        g.insert("speed_servers".into(), json!([s]));
        g.insert("speed_server".into(), json!("c1"));
        g.insert("speed_bytes".into(), json!(3_000_000));
        g.insert("speed_streams".into(), json!(4));
        let stages = Mutex::new(vec![]);
        let r = speed_parts(proxy, &g, &|p| stages.locked().push(p.stage)).unwrap();
        assert_eq!(r.server.name(), "Here");
        assert_eq!(r.idle.samples.len(), IDLE_PINGS, "{r:?}");
        assert!(r.latency.is_some());
        assert_eq!(r.down.bytes, 3_000_000);
        assert_eq!(r.up.as_ref().unwrap().bytes, 3_000_000);
        let st = stages.locked().clone();
        assert!(st.contains(&"idle") && st.contains(&"down") && st.contains(&"up"), "{st:?}");
        // no upload address: the upload says so, the rest stands
        let s = custom_server("c1", "Here", &format!("http://127.0.0.1:{w}/big?n={{bytes}}"), "").unwrap();
        g.insert("speed_servers".into(), json!([s]));
        let r = speed_parts(proxy, &g, &|_| {}).unwrap();
        assert!(r.down.bytes > 0 && r.up.is_err());
    }
}
