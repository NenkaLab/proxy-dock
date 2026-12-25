//! The web dashboard: a page for a phone's browser (or this PC's) that shows the cards, IF switches, hand-picked
//! groups, results and the log, and changes them. It lives under a secret path like the subscription for other
//! devices (`http(s)://<address>:<port>/<secret>/`); with sign-in on, the address alone is not enough.
//!
//! The page reads `<secret>/state` (JSON the app refreshes every second) and posts `<secret>/do` with
//! `{"args": [...]}`, the words `routedock-ctl` takes; only the commands in `ALLOWED` are passed on.
//!
//! The server runs on its own small tokio runtime: over TCP HTTP/1.1 and HTTP/2 (ALPN), plain or TLS (1.3 first,
//! 1.2 for older clients) on the same port; with a certificate browsers trust, HTTP/3 over QUIC on that port too,
//! announced with Alt-Svc. With TLS on, a browser that can do HTTPS (it sends `Upgrade-Insecure-Requests`) is
//! sent there; only clients that cannot get plain HTTP.

use crate::dashcert::{self, Pem};
use bytes::{Buf, Bytes};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// the ctl commands the page may send
pub const ALLOWED: [&str; 15] = [
    "start",
    "stop",
    "restart",
    "switch",
    "group",
    "on",
    "off",
    "profile",
    "profile-save",
    "test",
    "speed",
    "exit-ip",
    "routine",
    "close-connections",
    "set",
];
/// …and this one, which edits a card
const CARD: &str = "card";

/// what the page asked for: `routedock-ctl` words
pub type Act = Box<dyn Fn(Vec<String>) + Send + Sync>;

/// the largest request body taken
const BODY_MAX: usize = 64 * 1024;
/// the times the page's statistics cover: `<secret>/stats/<one of these>`
pub const STATS: [&str; 4] = ["live", "hour", "day", "month"];
/// the open connections: `<secret>/conns`
pub const CONNS: &str = "conns";
/// both are made for as long as a page has asked for them within this (it asks every 10 s at the least)
const WATCHED: Duration = Duration::from_secs(25);
/// a session not remembered ends after this long unused
const IDLE: u64 = 12 * 3600;
/// the password hash's PBKDF2 rounds
const ROUNDS: u32 = 120_000;

/// Who may use the dashboard
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Auth {
    /// sign in before anything but the sign-in form
    pub required: bool,
    /// [`hash_password`] ("" for none)
    pub pass_hash: String,
    /// [`key_hash`] of the key file ("" for none)
    pub key_hash: String,
    /// how long "Remember this device" lasts
    pub remember_days: u32,
}

struct Session {
    /// unix seconds
    expires: u64,
    remembered: bool,
}

#[derive(Default)]
pub struct Shared {
    pub secret: String,
    /// the state the page shows (JSON)
    pub state: String,
    /// the page's language: its texts, by key
    pub texts: Value,
    pub auth: Auth,
    /// by the SHA-256 of the token
    sessions: HashMap<String, Session>,
    /// remembered sessions came or went: the app saves [`Shared::remembered`]
    pub remembered_dirty: bool,
    /// failed sign-ins by address: (how many, not before)
    fails: HashMap<IpAddr, (u32, Instant)>,
    /// the languages pages showed in lately, and when
    langs: Vec<(String, Instant)>,
    /// the statistics and the connections pages asked for lately, when, and what they get (JSON; "{}": not made yet)
    made: HashMap<&'static str, (Instant, String)>,
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::Digest;
    crate::util::hex(&sha2::Sha256::digest(b))
}

impl Shared {
    /// the languages of the pages open lately (the app makes the results in each)
    pub fn page_langs(&mut self) -> Vec<String> {
        self.langs.retain(|(_, t)| t.elapsed() < Duration::from_secs(60));
        self.langs.iter().map(|(c, _)| c.clone()).collect()
    }

    fn page_lang(&mut self, code: &str) {
        if crate::i18n::LANGUAGES.iter().any(|(c, _)| *c == code) {
            self.langs.retain(|(c, _)| c != code);
            self.langs.push((code.to_string(), Instant::now()));
        }
    }

    /// what a page shows now: times of [`STATS`], [`CONNS`]
    pub fn watched(&mut self) -> Vec<&'static str> {
        self.made.retain(|_, (at, _)| at.elapsed() < WATCHED);
        self.made.keys().copied().collect()
    }

    pub fn set_made(&mut self, what: &str, json: String) {
        if let Some(s) = self.made.get_mut(what) {
            s.1 = json;
        }
    }

    /// `what` as it is; the app makes it each second from now on
    fn page_made(&mut self, what: &'static str) -> String {
        let new = || (Instant::now(), "{}".to_string());
        let s = self.made.entry(what).or_insert_with(new);
        // (nobody asked for a while: what is there is old)
        if s.0.elapsed() >= WATCHED {
            *s = new();
        }
        s.0 = Instant::now();
        s.1.clone()
    }

    /// the remembered sessions to keep across restarts: (token hash, expires in unix seconds)
    pub fn remembered(&self) -> Vec<(String, u64)> {
        let now = now_unix();
        let mut v: Vec<(String, u64)> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.remembered && s.expires > now)
            .map(|(h, s)| (h.clone(), s.expires))
            .collect();
        v.sort();
        v
    }

    /// the remembered sessions saved last time
    pub fn restore_remembered(&mut self, list: &[(String, u64)]) {
        let now = now_unix();
        for (h, exp) in list.iter().filter(|(_, e)| *e > now) {
            self.sessions.insert(h.clone(), Session { expires: *exp, remembered: true });
        }
    }

    /// every device signed out (a new address, a new password, "Sign out everywhere")
    pub fn sign_out_all(&mut self) {
        if self.sessions.values().any(|s| s.remembered) {
            self.remembered_dirty = true;
        }
        self.sessions.clear();
    }

    /// the session a token belongs to, kept alive
    fn session(&mut self, token: &str) -> bool {
        let now = now_unix();
        let h = sha256_hex(token.as_bytes());
        match self.sessions.get_mut(&h) {
            Some(s) if s.expires > now => {
                if !s.remembered {
                    s.expires = now + IDLE;
                }
                true
            }
            Some(_) => {
                self.sessions.remove(&h);
                false
            }
            None => false,
        }
    }
}

/// A password as it is kept: PBKDF2-HMAC-SHA256 with a random salt ("" stays "")
pub fn hash_password(password: &str) -> String {
    use base64::Engine;
    if password.is_empty() {
        return String::new();
    }
    let salt = crate::util::random_bytes(16);
    let mut out = [0u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        std::num::NonZeroU32::new(ROUNDS).unwrap_or(std::num::NonZeroU32::MIN),
        &salt,
        password.as_bytes(),
        &mut out,
    );
    let b = base64::engine::general_purpose::STANDARD_NO_PAD;
    format!("pbkdf2-sha256${ROUNDS}${}${}", b.encode(salt), b.encode(out))
}

fn password_ok(stored: &str, password: &str) -> bool {
    use base64::Engine;
    let b = base64::engine::general_purpose::STANDARD_NO_PAD;
    let p: Vec<&str> = stored.split('$').collect();
    let [kind, rounds, salt, hash] = p.as_slice() else { return false };
    let (Ok(rounds), Ok(salt), Ok(hash)) = (rounds.parse::<u32>(), b.decode(salt), b.decode(hash)) else {
        return false;
    };
    let Some(rounds) = std::num::NonZeroU32::new(rounds) else { return false };
    *kind == "pbkdf2-sha256"
        && !password.is_empty()
        && ring::pbkdf2::verify(ring::pbkdf2::PBKDF2_HMAC_SHA256, rounds, &salt, password.as_bytes(), &hash).is_ok()
}

/// A new key file: (its text, the hash the app keeps)
pub fn make_key() -> (String, String) {
    use base64::Engine;
    let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(crate::util::random_bytes(32));
    let text = format!("RouteDock dashboard key\n{key}\n");
    let h = key_hash(&text);
    (text, h)
}

/// The hash of a key file's key (its last line that is not empty)
pub fn key_hash(text: &str) -> String {
    let key = text.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("");
    if key.len() < 16 { String::new() } else { sha256_hex(key.as_bytes()) }
}

/// The certificate state the connections read
#[derive(Default)]
struct Tls {
    tcp: Option<Arc<rustls::ServerConfig>>,
    /// the certificate is one browsers trust: Alt-Svc for HTTP/3 and HSTS (never with a self-signed one,
    /// where HSTS would take away the browser's "continue anyway")
    public: bool,
}

struct Ctx {
    shared: Arc<Mutex<Shared>>,
    act: Act,
    tls: RwLock<Tls>,
    /// HTTP/3 is up on this port
    h3_port: Mutex<Option<u16>>,
}

/// A running dashboard; stops when dropped
pub struct Server {
    /// the address it listens on (0.0.0.0: every network)
    pub ip: IpAddr,
    pub port: u16,
    pub shared: Arc<Mutex<Shared>>,
    ctx: Arc<Ctx>,
    quic: Option<quinn::Endpoint>,
    /// why HTTP/3 is not on (when TLS is)
    pub h3_error: Option<String>,
    rt: Option<tokio::runtime::Runtime>,
}

fn io_err(e: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(e.to_string())
}

impl Server {
    /// Listen on `ip`:`port`; with `pem`, TLS (and HTTP/3 when the certificate is a public one)
    pub fn start(ip: IpAddr, port: u16, pem: Option<&Pem>, act: Act) -> std::io::Result<Server> {
        let tcp_cfg =
            pem.map(|p| dashcert::server_config(p, &[b"h2", b"http/1.1"], false)).transpose().map_err(io_err)?;
        let public = pem.is_some_and(|p| dashcert::info_pem(&p.cert).is_ok_and(|i| !i.self_signed));
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(8)
            .thread_name("dashboard")
            .enable_all()
            .build()?;
        // with TLS, the same port over UDP for HTTP/3. A port the system picks comes from the UDP side first (it
        // skips the ranges Windows keeps for UDP alone), then TCP takes the same one; a port set by hand stays,
        // without HTTP/3 if its UDP side is taken
        let mut quic = Err(String::new());
        let listener = match pem {
            Some(p) if port == 0 => {
                let _g = rt.enter();
                let mut found = None;
                for _ in 0..100 {
                    let u = std::net::UdpSocket::bind(SocketAddr::new(ip, 0))?;
                    if let Ok(l) = std::net::TcpListener::bind(u.local_addr()?) {
                        quic = quic_endpoint(p, u);
                        found = Some(l);
                        break;
                    }
                }
                match found {
                    Some(l) => l,
                    None => {
                        quic = Err("no port free for both TCP and UDP".to_string());
                        std::net::TcpListener::bind(SocketAddr::new(ip, 0))?
                    }
                }
            }
            _ => {
                let l = std::net::TcpListener::bind(SocketAddr::new(ip, port))?;
                if let Some(p) = pem {
                    let _g = rt.enter();
                    quic = std::net::UdpSocket::bind(l.local_addr()?)
                        .map_err(|e| e.to_string())
                        .and_then(|u| quic_endpoint(p, u));
                }
                l
            }
        };
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let ctx = Arc::new(Ctx {
            shared: shared.clone(),
            act,
            tls: RwLock::new(Tls { tcp: tcp_cfg, public }),
            h3_port: Mutex::new(None),
        });
        let (quic, h3_error) = match (pem, quic) {
            (None, _) => (None, None),
            (Some(_), Ok(ep)) if ep.local_addr().is_ok_and(|a| a.port() == port) => {
                *ctx.h3_port.lock().unwrap_or_else(|e| e.into_inner()) = Some(port);
                rt.spawn(h3_accept(ep.clone(), ctx.clone()));
                (Some(ep), None)
            }
            (Some(_), Ok(_)) => (None, Some("no free UDP port".to_string())),
            (Some(_), Err(e)) => (None, Some(e)),
        };
        let c = ctx.clone();
        rt.spawn(async move {
            let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
            loop {
                match listener.accept().await {
                    Ok((s, peer)) => {
                        tokio::spawn(tcp_conn(s, peer.ip(), c.clone()));
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                }
            }
        });
        Ok(Server { ip, port, shared, ctx, quic, h3_error, rt: Some(rt) })
    }

    pub fn tls_on(&self) -> bool {
        self.ctx.tls.read().unwrap_or_else(|e| e.into_inner()).tcp.is_some()
    }

    /// HTTP/3 is up (and announced when the certificate is a public one)
    pub fn h3_on(&self) -> bool {
        self.quic.is_some()
    }

    /// A renewed certificate: new connections get it (HTTPS must already be on)
    pub fn set_cert(&self, pem: &Pem) -> Result<(), String> {
        let tcp = dashcert::server_config(pem, &[b"h2", b"http/1.1"], false)?;
        if let Some(ep) = &self.quic {
            ep.set_server_config(Some(quic_config(pem)?));
        }
        let mut t = self.ctx.tls.write().unwrap_or_else(|e| e.into_inner());
        t.tcp = Some(tcp);
        t.public = dashcert::info_pem(&pem.cert).is_ok_and(|i| !i.self_signed);
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(ep) = &self.quic {
            ep.close(0u32.into(), b"");
        }
        if let Some(rt) = self.rt.take() {
            rt.shutdown_timeout(Duration::from_secs(1));
        }
    }
}

fn quic_config(pem: &Pem) -> Result<quinn::ServerConfig, String> {
    let tls = dashcert::server_config(pem, &[b"h3"], true)?;
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls).map_err(|e| e.to_string())?;
    let mut cfg = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    let mut tr = quinn::TransportConfig::default();
    tr.max_idle_timeout(Some(
        Duration::from_secs(30).try_into().map_err(|e: quinn::VarIntBoundsExceeded| e.to_string())?,
    ));
    cfg.transport_config(Arc::new(tr));
    Ok(cfg)
}

fn quic_endpoint(pem: &Pem, socket: std::net::UdpSocket) -> Result<quinn::Endpoint, String> {
    let runtime = quinn::default_runtime().ok_or("no async runtime")?;
    quinn::Endpoint::new(quinn::EndpointConfig::default(), Some(quic_config(pem)?), socket, runtime)
        .map_err(|e| e.to_string())
}

/// A request, whichever HTTP it came over
pub struct Req {
    pub method: String,
    /// without the query
    pub path: String,
    /// names in lower case
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub peer: IpAddr,
    /// came over TLS (TCP or QUIC)
    pub secure: bool,
}

impl Req {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn cookie(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k == "cookie")
            .flat_map(|(_, v)| v.split(';'))
            .find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('='))
    }
}

pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

fn resp(status: u16, ty: &str, body: impl Into<Vec<u8>>) -> Resp {
    Resp { status, headers: vec![("content-type".into(), ty.into())], body: body.into() }
}

fn json_resp(status: u16, v: Value) -> Resp {
    resp(status, "application/json; charset=utf-8", v.to_string())
}

async fn tcp_conn(s: tokio::net::TcpStream, peer: IpAddr, ctx: Arc<Ctx>) {
    let mut first = [0u8; 1];
    if !matches!(tokio::time::timeout(Duration::from_secs(10), s.peek(&mut first)).await, Ok(Ok(1))) {
        return;
    }
    let tls = ctx.tls.read().unwrap_or_else(|e| e.into_inner()).tcp.clone();
    // a TLS handshake starts with a handshake record (0x16)
    if first[0] == 0x16 {
        let Some(cfg) = tls else { return };
        let acceptor = tokio_rustls::TlsAcceptor::from(cfg);
        if let Ok(Ok(t)) = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(s)).await {
            serve(t, peer, true, ctx).await;
        }
    } else {
        serve(s, peer, false, ctx).await;
    }
}

async fn serve<I>(io: I, peer: IpAddr, secure: bool, ctx: Arc<Ctx>)
where
    I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    use http_body_util::BodyExt;
    let svc = hyper::service::service_fn(move |req: http::Request<hyper::body::Incoming>| {
        let ctx = ctx.clone();
        async move {
            let (parts, body) = req.into_parts();
            let body = match http_body_util::Limited::new(body, BODY_MAX).collect().await {
                Ok(b) => b.to_bytes().to_vec(),
                Err(_) => return Ok::<_, std::convert::Infallible>(to_hyper(resp(413, "text/plain", ""), None)),
            };
            let host = parts.headers.get(http::header::HOST).and_then(|h| h.to_str().ok()).map(String::from);
            let r = make_req(&parts.method, &parts.uri, &parts.headers, host, body, peer, secure);
            let out = run(&ctx, r).await;
            Ok(to_hyper(out, alt_svc(&ctx, secure)))
        }
    });
    let mut b = hyper_util::server::conn::auto::Builder::new(hyper_util::rt::TokioExecutor::new());
    // (a connection kept open waits at most this long for its next request)
    b.http1().timer(hyper_util::rt::TokioTimer::new()).header_read_timeout(Duration::from_secs(30));
    b.http2().timer(hyper_util::rt::TokioTimer::new()).keep_alive_interval(Duration::from_secs(30));
    let _ = b.serve_connection(hyper_util::rt::TokioIo::new(io), svc).await;
}

fn make_req(
    method: &http::Method,
    uri: &http::Uri,
    headers: &http::HeaderMap,
    host: Option<String>,
    body: Vec<u8>,
    peer: IpAddr,
    secure: bool,
) -> Req {
    let mut hs: Vec<(String, String)> = headers
        .iter()
        .filter_map(|(k, v)| Some((k.as_str().to_ascii_lowercase(), v.to_str().ok()?.to_string())))
        .collect();
    // (HTTP/2 and 3 carry the host as the authority)
    if !hs.iter().any(|(k, _)| k == "host")
        && let Some(h) = host.or_else(|| uri.authority().map(|a| a.to_string()))
    {
        hs.push(("host".into(), h));
    }
    Req { method: method.as_str().to_string(), path: uri.path().to_string(), headers: hs, body, peer, secure }
}

/// the handler may hash a password: off the async threads
async fn run(ctx: &Arc<Ctx>, r: Req) -> Resp {
    let c = ctx.clone();
    tokio::task::spawn_blocking(move || handle(&c, r)).await.unwrap_or_else(|_| resp(500, "text/plain", ""))
}

fn alt_svc(ctx: &Ctx, secure: bool) -> Option<String> {
    let public = ctx.tls.read().unwrap_or_else(|e| e.into_inner()).public;
    let port = *ctx.h3_port.lock().unwrap_or_else(|e| e.into_inner());
    (secure && public).then_some(port).flatten().map(|p| format!("h3=\":{p}\"; ma=86400"))
}

fn to_hyper(r: Resp, alt: Option<String>) -> http::Response<http_body_util::Full<Bytes>> {
    let mut b = http::Response::builder().status(r.status);
    for (k, v) in r.headers.iter().chain(alt.map(|a| ("alt-svc".to_string(), a)).iter()) {
        b = b.header(k, v);
    }
    b.body(http_body_util::Full::new(Bytes::from(r.body)))
        .unwrap_or_else(|_| http::Response::new(http_body_util::Full::new(Bytes::new())))
}

async fn h3_accept(ep: quinn::Endpoint, ctx: Arc<Ctx>) {
    while let Some(incoming) = ep.accept().await {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let Ok(conn) = incoming.await else { return };
            let peer = conn.remote_address().ip();
            let Ok(mut h) = h3::server::Connection::<_, Bytes>::new(h3_quinn::Connection::new(conn)).await else {
                return;
            };
            while let Ok(Some(resolver)) = h.accept().await {
                let ctx = ctx.clone();
                tokio::spawn(async move {
                    let Ok((req, mut stream)) = resolver.resolve_request().await else { return };
                    let mut body = vec![];
                    while let Ok(Some(mut chunk)) = stream.recv_data().await {
                        while chunk.has_remaining() {
                            let c = chunk.chunk();
                            body.extend_from_slice(c);
                            let n = c.len();
                            chunk.advance(n);
                        }
                        if body.len() > BODY_MAX {
                            return;
                        }
                    }
                    let r = make_req(req.method(), req.uri(), req.headers(), None, body, peer, true);
                    let out = run(&ctx, r).await;
                    let mut b = http::Response::builder().status(out.status);
                    for (k, v) in &out.headers {
                        b = b.header(k, v);
                    }
                    let Ok(head) = b.body(()) else { return };
                    if stream.send_response(head).await.is_ok() {
                        let _ = stream.send_data(Bytes::from(out.body)).await;
                        let _ = stream.finish().await;
                    }
                });
            }
        });
    }
}

/// what every answer carries
fn harden(r: &mut Resp, secure: bool, public: bool) {
    let h = &mut r.headers;
    h.push(("cache-control".into(), "no-store".into()));
    h.push(("referrer-policy".into(), "no-referrer".into()));
    h.push(("x-content-type-options".into(), "nosniff".into()));
    h.push(("x-frame-options".into(), "DENY".into()));
    h.push((
        "content-security-policy".into(),
        "default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; frame-ancestors 'none'; form-action 'none'; base-uri 'none'".into(),
    ));
    if secure && public {
        h.push(("strict-transport-security".into(), "max-age=31536000".into()));
    }
}

/// the sign-in cookie: one name over HTTPS, another over plain HTTP (a Secure cookie is not sent there)
fn cookie_name(secure: bool) -> &'static str {
    if secure { "pd_s" } else { "pd_sh" }
}

fn handle(ctx: &Ctx, r: Req) -> Resp {
    let (tls_on, public) = {
        let t = ctx.tls.read().unwrap_or_else(|e| e.into_inner());
        (t.tcp.is_some(), t.public)
    };
    let mut out = route(ctx, &r, tls_on);
    harden(&mut out, r.secure, public);
    out
}

fn route(ctx: &Ctx, r: &Req, tls_on: bool) -> Resp {
    // HTTPS is on and this browser can use it: there
    if tls_on && !r.secure && r.header("upgrade-insecure-requests") == Some("1") {
        let host = r.header("host").unwrap_or("");
        let mut out = resp(307, "text/plain", "");
        out.headers.push(("location".into(), format!("https://{host}{}", r.path)));
        out.headers.push(("vary".into(), "Upgrade-Insecure-Requests".into()));
        return out;
    }
    let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
    let secret = sh.secret.clone();
    if secret.len() < 8 {
        return resp(404, "text/plain", "");
    }
    let base = format!("/{secret}");
    let Some(rest) = r.path.strip_prefix(&base) else { return resp(404, "text/plain", "") };
    let get = r.method == "GET" || r.method == "HEAD";
    let post = r.method == "POST";
    // a page elsewhere cannot send this header without asking first (CORS): no forged posts
    let ours = r.header("x-routedock") == Some("1");
    let token = r
        .header("authorization")
        .and_then(|a| a.strip_prefix("Bearer "))
        .or_else(|| r.cookie(cookie_name(r.secure)))
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let signed_in = |sh: &mut Shared| !sh.auth.required || (!token.is_empty() && sh.session(&token));
    let ask = |sh: &Shared| {
        json_resp(
            401,
            json!({"login": true, "password": !sh.auth.pass_hash.is_empty(), "key": !sh.auth.key_hash.is_empty(),
                "insecure": !r.secure, "days": sh.auth.remember_days}),
        )
    };
    match rest {
        "" if get => {
            // (relative links need the trailing slash)
            let mut out = resp(302, "text/plain", "");
            out.headers.push(("location".into(), format!("{base}/")));
            out
        }
        "/" if get => {
            let page = PAGE
                .replace("/*UPLOT*/", include_str!("../web/uplot.css"))
                .replace("/*TEXTS*/{}", &sh.texts.to_string())
                .replace("/*ICONS*/{}", &icons().to_string());
            resp(200, "text/html; charset=utf-8", page)
        }
        // (the Statistics tab's scripts, loaded when they are needed)
        "/uplot.js" if get => resp(200, "text/javascript; charset=utf-8", include_str!("../web/uplot.js")),
        "/stats.js" if get => resp(200, "text/javascript; charset=utf-8", include_str!("../web/stats.js")),
        "/conns.js" if get => resp(200, "text/javascript; charset=utf-8", include_str!("../web/conns.js")),
        "/licenses" if get => json_resp(200, licenses()),
        "/state" if get => {
            if !signed_in(&mut sh) {
                return ask(&sh);
            }
            if let Some(l) = r.header("x-routedock-lang") {
                sh.page_lang(l);
            }
            let s = if sh.state.is_empty() { "{}".to_string() } else { sh.state.clone() };
            resp(200, "application/json; charset=utf-8", s)
        }
        p if get && p.starts_with("/stats/") => {
            let Some(range) = STATS.into_iter().find(|s| *s == &p[7..]) else { return resp(404, "text/plain", "") };
            if !signed_in(&mut sh) {
                return ask(&sh);
            }
            resp(200, "application/json; charset=utf-8", sh.page_made(range))
        }
        "/conns" if get => {
            if !signed_in(&mut sh) {
                return ask(&sh);
            }
            // (which sites are open is not for anyone who has the address)
            if !sh.auth.required {
                return json_resp(403, json!({}));
            }
            resp(200, "application/json; charset=utf-8", sh.page_made(CONNS))
        }
        "/do" if post && ours => {
            if !signed_in(&mut sh) {
                return ask(&sh);
            }
            drop(sh);
            let args: Vec<String> = serde_json::from_slice::<Value>(&r.body)
                .ok()
                .and_then(|v| v["args"].as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|a| a.as_str().map(String::from))
                .collect();
            let first = args.first().map(String::as_str).unwrap_or("");
            if (ALLOWED.contains(&first) && args.len() <= 3) || (first == CARD && args.len() == 4) {
                (ctx.act)(args);
                json_resp(202, json!({}))
            } else {
                json_resp(400, json!({}))
            }
        }
        "/login" if post && ours => login(&mut sh, r, &base),
        "/logout" if post && ours => {
            let h = sha256_hex(token.as_bytes());
            if sh.sessions.remove(&h).is_some_and(|s| s.remembered) {
                sh.remembered_dirty = true;
            }
            let mut out = json_resp(200, json!({}));
            out.headers.push((
                "set-cookie".into(),
                format!("{}=; Path={base}/; Max-Age=0; HttpOnly; SameSite=Strict", cookie_name(r.secure)),
            ));
            out
        }
        _ => resp(404, "text/plain", ""),
    }
}

fn login(sh: &mut Shared, r: &Req, base: &str) -> Resp {
    let now = Instant::now();
    if let Some((_, until)) = sh.fails.get(&r.peer)
        && *until > now
    {
        return json_resp(429, json!({"wait": (*until - now).as_secs() + 1}));
    }
    let v: Value = serde_json::from_slice(&r.body).unwrap_or_default();
    // (an empty password is never checked)
    let password = v["password"].as_str().filter(|p| !p.is_empty());
    let key = v["key"].as_str().unwrap_or("");
    let ok = (!sh.auth.pass_hash.is_empty() && password.is_some_and(|p| password_ok(&sh.auth.pass_hash, p)))
        || (!sh.auth.key_hash.is_empty() && !key.is_empty() && key_hash(key) == sh.auth.key_hash);
    if !ok {
        let fails = sh.fails.get(&r.peer).map_or(0, |f| f.0) + 1;
        let wait = (1u64 << (fails - 1).min(6)).min(60);
        sh.fails.insert(r.peer, (fails, now + Duration::from_secs(wait)));
        // (old entries go: the table does not grow without end)
        sh.fails.retain(|_, (_, until)| now.duration_since(*until) < Duration::from_secs(3600));
        return json_resp(401, json!({"wrong": true, "wait": wait}));
    }
    sh.fails.remove(&r.peer);
    let token = crate::util::random_hex(32);
    let remember = v["remember"] == json!(true) && sh.auth.remember_days > 0;
    let secs = sh.auth.remember_days as u64 * 86400;
    let expires = now_unix() + if remember { secs } else { IDLE };
    sh.sessions.insert(sha256_hex(token.as_bytes()), Session { expires, remembered: remember });
    let mut out = json_resp(200, json!({"token": token, "remembered": remember}));
    if remember {
        sh.remembered_dirty = true;
        out.headers.push((
            "set-cookie".into(),
            format!(
                "{}={token}; Path={base}/; Max-Age={secs}; HttpOnly; SameSite=Strict{}",
                cookie_name(r.secure),
                if r.secure { "; Secure" } else { "" }
            ),
        ));
    }
    out
}

/// What the page itself is made of, with the licences' texts (the app's own list is longer: Settings > About)
fn licenses() -> Value {
    json!([
        {"name": "RouteDock", "license": "GPL v3", "url": "https://github.com/NenkaLab/route-dock",
            "text": include_str!("../../../LICENSE")},
        {"name": "uPlot", "license": "MIT", "url": "https://github.com/leeoniya/uPlot",
            "text": include_str!("../../../licenses/uPlot-MIT.txt")},
        {"name": "Material Symbols", "license": "Apache 2.0", "url": "https://github.com/google/material-design-icons",
            "text": include_str!("../../../licenses/MaterialSymbols-Apache-2.0.txt")},
    ])
}

/// the page's icons: Material Symbols paths, by name
fn icons() -> Value {
    let svg = [
        ("home", include_str!("../../ui/icons/home.svg")),
        ("bolt", include_str!("../../ui/icons/bolt.svg")),
        ("stats", include_str!("../../ui/icons/monitoring.svg")),
        ("log", include_str!("../../ui/icons/receipt_long.svg")),
        ("settings", include_str!("../../ui/icons/settings.svg")),
        ("logout", include_str!("../../ui/icons/logout.svg")),
        ("edit", include_str!("../../ui/icons/edit.svg")),
        ("close", include_str!("../../ui/icons/close.svg")),
        ("speed", include_str!("../../ui/icons/speed.svg")),
        ("check", include_str!("../../ui/icons/network_check.svg")),
        ("login", include_str!("../../ui/icons/login.svg")),
    ];
    let mut m = serde_json::Map::new();
    for (name, s) in svg {
        let d = s.split(" d=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or("");
        m.insert(name.into(), json!(d));
    }
    Value::Object(m)
}

/// The dashboard's texts in every language the app has ({"app": the app's language, "names": [[code, name]],
/// "langs": {code: {key: text}}}): the page picks the one of the device it is opened on, or the one chosen on it
pub fn texts() -> Value {
    use crate::i18n;
    let prof = i18n::technical_terms();
    let mut langs = serde_json::Map::new();
    for (code, _) in i18n::LANGUAGES {
        let table = i18n::load_table_terms(code, prof);
        langs.insert(code.into(), texts_in(&|s: &str| table.get(s).cloned().unwrap_or_else(|| s.to_string())));
    }
    json!({"app": i18n::current(), "names": i18n::LANGUAGES, "langs": langs})
}

/// the dashboard's texts, by key, with `tr` for one language
fn texts_in(tr: &dyn Fn(&str) -> String) -> Value {
    json!({
        "title": "RouteDock",
        "on": tr("RouteDock on"), "off": tr("RouteDock off"),
        "cards": tr("Cards"), "switches": tr("Switches"), "groups": tr("Groups"), "profiles": tr("Profiles"),
        "start": tr("Start"), "stop": tr("Stop"), "restart": tr("Restart"),
        "running": tr("Running"), "stopped": tr("Stopped"), "starting": tr("Starting"), "failed": tr("Failed"),
        "offline": tr("RouteDock does not answer"),
        "home": tr("Home"), "actions": tr("Actions"), "log": tr("Log"), "settings": tr("Settings"),
        "test": tr("Connection test"), "speed": tr("Speed test"), "exit_ip": tr("Exit IP"),
        "close_conns": tr("Close all connections"), "start_all": tr("Start all"), "stop_all": tr("Stop all"),
        "routines": tr("Routines"), "run_now": tr("Run now"), "results": tr("Results"), "no_results": tr("Nothing run yet"),
        "exits": tr("Exits"),
        "watch_exits": tr("Watch exits"), "sub_serve": tr("Subscription for other devices"),
        "save_profile": tr("Save as profile"), "profile_name": tr("Profile name"),
        "edit": tr("Edit"), "name": tr("Name"), "port": tr("Port"), "autostart": tr("Start with RouteDock"),
        "save": tr("Save"), "cancel": tr("Cancel"), "conns": tr("Connections"),
        "login": tr("Sign in"), "password": tr("Password"), "key_file": tr("Key file"),
        "or_key": tr("Or choose the key file RouteDock made"),
        "remember": tr("Remember this device"),
        "cookie_note": tr("Keeps one cookie on this device to stay signed in; nothing else is stored or tracked. Without it, signing in lasts until this tab is closed."),
        "sign_out": tr("Sign out"), "wrong": tr("Wrong password or key"),
        "wait": tr("Too many tries: wait {n} s"),
        "insecure": tr("This connection is not encrypted: the password can be read on the way"),
        "off_note": tr("Every connection is refused (a kill switch). Each card keeps its own on / off"),
        "choose_file": tr("Choose file"), "no_file": tr("No file chosen"),
        "language": tr("Language"), "device_lang": tr("This device's language"),
        "lang_note": tr("Kept in this browser (not a cookie)"),
        "licenses": tr("Open source licenses"), "source_code": tr("Source code"), "close": tr("Close"),
        "stats": tr("Statistics"), "kind": tr("Kind"), "time": tr("Time"), "source": tr("Source"),
        "ranges": [tr("Live"), tr("Hour"), tr("Day"), tr("Month")],
        "modes": [tr("Combined"), tr("Per card"), tr("Per exit")],
        "stat_titles": [
            tr("Throughput (last 60 s)"),
            tr("Average throughput (last hour, a minute each)"),
            tr("Average throughput (last 24 hours, an hour each)"),
            tr("Average throughput (last 30 days, a day each)"),
        ],
        "ago": [tr("{n} s ago"), tr("{n} min ago"), tr("{n} h ago"), tr("{n} days ago")], "now": tr("now"),
        "peak": tr("max {fmt_rate}"), "total": tr("Total"), "other": tr("Other"),
        "down": tr("Download"), "up": tr("Upload"), "today": tr("Today"), "this_month": tr("This month"),
        "limit": tr("Monthly limit"), "as_table": tr("Show as a table"),
        "no_card": tr("No card is running"), "quiet_minute": tr("No traffic in the last minute"),
        "quiet": tr("No traffic in this time"),
        "conn_filter": tr("Filter (site, program, card, exit…)"), "close_shown": tr("Close shown"),
        "close_conn": tr("Close the connection"), "no_conns": tr("No open connections"),
        "no_match": tr("Nothing matches the filter"), "more": tr("{n} more"),
        "conn_sum": tr("{n} of {total} open · ↓ {down}/s ↑ {up}/s"),
        "conns_off": tr("Which sites and programs are in use is shown only while sign-in is on. Turn it on in RouteDock: Settings > Remote access"),
    })
}

const PAGE: &str = r##"<!DOCTYPE html>
<html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="robots" content="noindex"><title>RouteDock</title>
<link rel="icon" type="image/svg+xml" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 163 163'%3E%3Cpath fill='%230078D4' d='M0 0h163v163H0z'/%3E%3Cg fill='%23D9D9D9'%3E%3Crect width='116' height='20' x='24' y='106' rx='6'/%3E%3Crect width='20' height='35' x='104' y='65' rx='6'/%3E%3Crect width='20' height='51' x='72' y='49' rx='6'/%3E%3Crect width='20' height='63' x='40' y='37' rx='6'/%3E%3C/g%3E%3C/svg%3E">
<style>
:root{color-scheme:light dark;--bg:#f8f9ff;--card:#ffffff;--fg:#191c20;--dim:#43474e;--line:#c3c7cf;--pri:#0061a4;--on-pri:#fff;--ok:#1b7f3b;--bad:#ba1a1a;--sec:#d1e4ff;--s1:#257de0;--s2:#f47230;--s3:#00b894;--s4:#f2a600;--s5:#ee7fac;--s6:#008a17;--s7:#6a4ce2;--s8:#ec4647}
@media (prefers-color-scheme:dark){:root{--bg:#111418;--card:#1d2024;--fg:#e1e2e8;--dim:#c3c7cf;--line:#43474e;--pri:#9ecaff;--on-pri:#003258;--ok:#7dd89a;--bad:#ffb4ab;--sec:#284777;--s1:#338ced;--s2:#e76624;--s3:#00a888;--s4:#d28e05;--s5:#e24d8b;--s6:#0aac23;--s7:#9887ef;--s8:#eb6263}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.4 system-ui,-apple-system,"Segoe UI",sans-serif;padding-bottom:84px}
main{max-width:560px;margin:0 auto;padding:16px}
h1{font-size:22px;margin:4px 0 16px;display:flex;align-items:center;gap:12px}
h2{font-size:13px;color:var(--pri);margin:20px 4px 8px;font-weight:600}
.list{background:var(--card);border-radius:20px;overflow:hidden}
.row{display:flex;align-items:center;gap:12px;padding:12px 16px;border-top:1px solid var(--line)}
.row:first-child{border-top:0}.grow{flex:1;min-width:0}.name{font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.sub{font-size:12px;color:var(--dim)}.run{color:var(--ok)}.fail{color:var(--bad)}
button{font:inherit;font-weight:600;border:0;border-radius:20px;padding:8px 16px;background:var(--pri);color:var(--on-pri);min-height:40px;cursor:pointer}
button.tonal{background:transparent;color:var(--pri);border:1px solid var(--line)}
input[type=file]{font:inherit;color:var(--dim)}
input[type=file]::file-selector-button{font:inherit;font-weight:600;border-radius:20px;padding:8px 16px;margin-right:12px;min-height:40px;cursor:pointer;background:transparent;color:var(--pri);border:1px solid var(--line)}
button.icon{background:transparent;color:var(--dim);padding:8px;min-width:40px;display:inline-flex;align-items:center;justify-content:center}
select,input[type=text],input[type=password],input[type=number]{font:inherit;padding:8px 12px;border-radius:12px;border:1px solid var(--line);background:var(--card);color:var(--fg);min-height:40px}
select{max-width:55%}.field{display:flex;flex-direction:column;gap:6px;padding:12px 16px}.field input:not([type=checkbox]){width:100%}
.sw{appearance:none;width:52px;height:32px;border-radius:16px;background:var(--line);position:relative;margin:0;flex:none;cursor:pointer}
.sw:after{content:"";position:absolute;top:4px;left:4px;width:24px;height:24px;border-radius:12px;background:var(--card);transition:left .15s}
.sw:checked{background:var(--pri)}.sw:checked:after{left:24px}
svg{width:24px;height:24px;fill:currentColor;flex:none}
#err,.warn{display:none;color:var(--bad);margin:8px 4px}.warn{display:block;font-size:13px}
[hidden]{display:none!important}
.pick{display:flex;align-items:center;gap:12px;min-width:0}.pick .sub{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.field.langrow{flex-direction:row;align-items:center;justify-content:flex-end;gap:12px;font-size:13px;color:var(--dim)}.langrow label{margin:0}
button:disabled{opacity:.5;cursor:default}
#toast{position:fixed;left:50%;bottom:88px;transform:translateX(-50%);max-width:min(90vw,520px);background:var(--fg);color:var(--bg);padding:12px 16px;border-radius:8px;box-shadow:0 2px 8px #0005;z-index:5}
#toast.fail{background:var(--bad);color:var(--bg)}
nav{position:fixed;left:0;right:0;bottom:0;background:var(--card);border-top:1px solid var(--line);display:flex;justify-content:center}
nav button{flex:1;max-width:140px;background:transparent;color:var(--dim);border-radius:0;display:flex;flex-direction:column;align-items:center;gap:2px;font-size:12px;padding:8px 4px 10px}
nav button[aria-current=page]{color:var(--pri)}nav button[aria-current=page] svg{background:var(--sec);border-radius:16px;width:56px;padding:0 16px}
.log{font:12px/1.5 ui-monospace,Consolas,monospace;white-space:pre-wrap;word-break:break-word;padding:12px 16px}
.lv-WARN,.lv-ERROR{color:var(--bad)}
.res+.res{margin-top:10px}.res .body{padding-left:9ch}.res .body div{padding-left:2ch;text-indent:-2ch}
dialog{border:0;border-radius:28px;background:var(--card);color:var(--fg);padding:0;width:min(92vw,420px)}dialog::backdrop{background:#0008}
.acts{display:flex;gap:8px;justify-content:flex-end;padding:12px 16px;flex-wrap:wrap}
label.chk{display:flex;gap:8px;align-items:center}.note{font-size:12px;color:var(--dim)}
dialog.wide{width:min(94vw,680px)}.lic{max-height:60vh;overflow:auto;border-top:1px solid var(--line)}.lic details{border-bottom:1px solid var(--line);padding:0 24px}
.lic summary{padding:14px 0;cursor:pointer;font-weight:600}.lic a,.link{color:var(--pri)}.lic pre{font:12px/1.5 ui-monospace,Consolas,monospace;white-space:pre-wrap;word-break:break-word}
/*UPLOT*/
.uplot{font-family:inherit}.u-hz .u-cursor-x{border-right:1px solid var(--dim)}
.views{display:flex;border-bottom:1px solid var(--line);margin-bottom:12px}.views button{flex:1;min-height:48px;border-radius:0;background:none;color:var(--dim);border-bottom:3px solid transparent}
.views button[aria-pressed=true]{color:var(--pri);border-bottom-color:var(--pri)}
#cn-find{width:100%}.cn-head{display:flex;gap:12px;align-items:center;padding:8px 4px}.cn-kind{flex:none;width:40px;height:40px;border-radius:20px;display:flex;align-items:center;justify-content:center;font-size:11px;font-weight:600;background:var(--sec);color:var(--fg)}
.cn-kind.udp{background:none;border:1px solid var(--line)}.cn-name{font-weight:600;overflow-wrap:anywhere}#cn-list .sub{overflow-wrap:anywhere;font-variant-numeric:tabular-nums}#cn-list .over{opacity:.38}.cn-off,.cn-note{padding:16px}.cn-note:empty{display:none}
#st-pick{display:flex;flex-direction:column;gap:8px}.st-seg{display:flex;gap:2px}
.st-seg button{flex:1;min-width:0;padding:8px 6px;font-size:13px;border-radius:8px;background:var(--card);color:var(--fg)}
.st-seg button:first-child{border-radius:20px 8px 8px 20px}.st-seg button:last-child{border-radius:8px 20px 20px 8px}.st-seg button[aria-pressed=true]{background:var(--pri);color:var(--on-pri);border-radius:20px}
#st-source-row{padding:12px 4px 0}.st-tiles{display:grid;grid-template-columns:1fr 1fr;gap:8px;margin:12px 0 8px}.st-tile{padding:12px 16px;font-variant-numeric:tabular-nums}
.st-card{padding:16px;overflow:visible}#st-chart{position:relative;min-height:220px;margin:8px 0;transition:opacity .15s}#st-chart.old{opacity:.4}
#st-empty{position:absolute;inset:0;display:flex;align-items:center;justify-content:center;pointer-events:none}
#st-tip{position:absolute;top:4px;z-index:3;pointer-events:none;background:var(--bg);border:1px solid var(--line);border-radius:12px;padding:8px 12px;font-size:13px;max-width:70%}
.st-row{display:flex;align-items:center;gap:6px;font-variant-numeric:tabular-nums}.st-row b{font-weight:600;white-space:nowrap}.st-row span:not(.st-key){min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.st-key{flex:none;width:14px;height:3px;border-radius:2px}
#st-legend{display:flex;flex-wrap:wrap;gap:4px 16px;font-size:13px}#st-legend .st-row{max-width:100%}
#st-table{margin-top:12px;font-size:13px}#st-table summary{cursor:pointer;color:var(--pri);padding:6px 0}#st-table .scroll{max-height:260px;overflow:auto}
#st-table table{border-collapse:collapse;width:100%;font-variant-numeric:tabular-nums}#st-table th{position:sticky;top:0;background:var(--card);font-weight:600}#st-table :is(th,td){padding:6px 8px;text-align:right;border-bottom:1px solid var(--line);white-space:nowrap}#st-table :is(th,td):first-child{text-align:left}
.st-line{display:flex;gap:12px}.st-num{font-variant-numeric:tabular-nums;white-space:nowrap}.st-bar{height:8px;border-radius:4px;background:var(--sec);margin:8px 0 4px;overflow:hidden}.st-bar div{height:100%;border-radius:4px;background:var(--pri)}.st-bar.full div{background:var(--bad)}
</style></head><body><main>
<h1><span class="grow" id="title">RouteDock</span><span id="power"></span></h1>
<div id="err"></div><div id="offnote" class="warn" hidden></div><div id="body"></div><div id="toast" role="status" aria-live="polite" hidden></div>
</main><nav id="nav" hidden></nav>
<dialog id="dlg"></dialog>
<script>
const TT=/*TEXTS*/{};const I=/*ICONS*/{};
// the language: the one chosen on this page, else this device's (the browser's), else the app's
function pickLang(){const c=localStorage.getItem("pd_lang");if(c&&TT.langs[c])return c;
  for(const l of navigator.languages||[navigator.language||""]){const lo=l.toLowerCase();
    if(lo.startsWith("zh"))return /tw|hk|mo|hant/.test(lo)?"zh_TW":"zh_CN";const p=lo.split("-")[0];if(TT.langs[p])return p}
  return TT.app}
const LANG=pickLang(),T=TT.langs[LANG];document.documentElement.lang=LANG.replace("_","-");
const $=s=>document.querySelector(s);
const esc=s=>String(s??"").replace(/[&<>"']/g,c=>({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"}[c]));
const icon=n=>`<svg viewBox="0 -960 960 960" aria-hidden="true"><path d="${I[n]||""}"/></svg>`;
let tab=sessionStorage.getItem("pd_tab")||"home",S=null,busy=false,last="",need=null;
const hdr=()=>{const h={"X-RouteDock":"1","X-RouteDock-Lang":LANG,"Content-Type":"application/json; charset=utf-8"};const t=sessionStorage.getItem("pd_token");if(t)h.Authorization="Bearer "+t;return h};
async function post(p,body){return fetch(p,{method:"POST",headers:hdr(),body:JSON.stringify(body),credentials:"same-origin"})}
async function act(args){busy=true;try{const r=await post("do",{args});if(r.status==401){busy=false;return load()}}catch(e){}busy=false;setTimeout(load,400)}
function section(title,rows){return rows.length?`<h2>${esc(title)}</h2><div class="list">${rows.join("")}</div>`:""}
function sw(on,label,a){return `<input type="checkbox" class="sw" ${on?"checked":""} aria-label="${esc(label)}" data-a='${esc(JSON.stringify(a))}'>`}
function cardRow(c){const st=c.state||"stopped";const cls=st=="running"?"run":st=="failed"?"fail":"";const sub=[T[st]||st,c.type&&c.port?c.type+" :"+c.port:"",c.rate,c.conns?T.conns+" "+c.conns:"",c.exit_ip].filter(Boolean).join(" · ");
  return `<div class="row"><div class="grow"><div class="name">${esc(c.name)}</div><div class="sub ${cls}">${esc(sub)}</div></div>`+
  `<button class="icon" aria-label="${esc(T.edit+" "+c.name)}" data-edit="${esc(c.id)}">${icon("edit")}</button>`+
  `<button class="${st=="running"?"tonal":""}" data-a='${esc(JSON.stringify([st=="running"?"stop":"start",c.id]))}'>${esc(st=="running"?T.stop:T.start)}</button></div>`}
function home(s){
  const sws=(s.switches||[]).map(w=>`<div class="row"><div class="grow name">${esc(w.name)}</div>${sw(w.on,w.name,["switch",w.id,w.on?"off":"on"])}</div>`);
  const gs=(s.groups||[]).map(g=>`<div class="row"><div class="grow name">${esc(g.name)}</div><select aria-label="${esc(g.name)}" data-g="${esc(g.id)}">`+
    g.members.map(m=>`<option value="${esc(m.id)}" ${m.id==g.selected?"selected":""}>${esc(m.name)}</option>`).join("")+`</select></div>`);
  const ps=(s.profiles&&s.profiles.list||[]).length?[`<div class="row"><div class="grow name">${esc(T.profiles)}</div><select aria-label="${esc(T.profiles)}" data-p="1">`+
    s.profiles.list.map(p=>`<option ${p==s.profiles.current?"selected":""}>${esc(p)}</option>`).join("")+`</select></div>`]:[];
  return section(T.cards,(s.cards||[]).map(cardRow))+section(T.switches,sws)+section(T.groups,gs)+section(T.profiles,ps)}
function actions(s){
  const btn=(label,a,cls="tonal")=>`<button class="${cls}" data-a='${esc(JSON.stringify(a))}'>${esc(label)}</button>`;
  const all=[`<div class="acts" style="justify-content:flex-start">${btn(T.start_all,["start","all"],"")}${btn(T.stop_all,["stop","all"])}${btn(T.close_conns,["close-connections"])}</div>`];
  const ib=(n,label,a)=>`<button class="icon" aria-label="${esc(label)}" title="${esc(label)}" data-a='${esc(JSON.stringify(a))}'>${icon(n)}</button>`;
  const cards=(s.cards||[]).filter(c=>c.state=="running").map(c=>`<div class="row"><div class="grow name">${esc(c.name)}</div>`+
    ib("check",T.test+" "+c.name,["test",c.id])+ib("speed",T.speed+" "+c.name,["speed",c.id])+`</div>`);
  const exits=(s.exits||[]).map(x=>`<div class="row"><div class="grow name">${esc(x.name)}</div>`+
    ib("speed",T.speed+" "+x.name,["speed",x.id])+`<button class="tonal" data-a='${esc(JSON.stringify(["exit-ip",x.id]))}'>${esc(T.exit_ip)}</button></div>`);
  // (what runs now, above what has finished)
  const now=(s.busy||[]).map(b=>`<div class="row"><div class="grow"><div class="name">${esc(T[b]||b)}</div><div class="sub run">${esc(T.running)}…</div></div></div>`);
  // (like the log: the time and what ran, then its lines under it)
  const res=(s.results||[]).slice().reverse().map(r=>{const [head,...body]=inLang(r.text).split("\n");
    return `<div class="res"><div class="${r.ok===false?"lv-WARN":""}"><span class="sub">${esc(r.time)}</span> ${esc(head)}</div><div class="body">`+
      body.filter(l=>l.trim()).map(l=>`<div>${esc(l)}</div>`).join("")+`</div></div>`});
  const out=now.length?`<div class="list">${now.join("")}</div>`:"";
  return section(T.actions,all)+section(T.cards,cards)+section(T.exits,exits)+`<h2>${esc(T.results)}</h2>`+out+
    `<div class="list">${res.length?`<div class="log">${res.join("")}</div>`:`<div class="row sub">${esc(T.no_results)}</div>`}</div>`}
// a text the app made in the languages pages showed in: this page's (until the app has it: its own)
let appLang="";const inLang=t=>typeof t=="string"?t:(t[LANG]||t[appLang]||Object.values(t)[0]||"");
function logs(s){return `<h2>${esc(T.log)}</h2><div class="list"><div class="log">`+(s.log||[]).slice().reverse().map(l=>`<span class="lv-${esc(l.level)}">${esc(l.time)} ${esc(inLang(l.text))}</span>`).join("\n")+`</div></div>`}
function settings(s){const g=s.settings||{};
  const row=(k,label)=>`<div class="row"><div class="grow name">${esc(label)}</div>${sw(g[k],label,["set",k,g[k]?"off":"on"])}</div>`;
  const rs=(s.routines||[]).map(r=>`<div class="row"><div class="grow"><div class="name">${esc(r.name)}</div>${r.active?`<div class="sub run">${esc(T.running)}</div>`:""}</div>${btn(T.run_now,["routine",r.id,"run"])}${sw(r.on,r.name,["routine",r.id,r.on?"off":"on"])}</div>`);
  const lang=`<div class="row"><div class="grow"><label class="name" for="lang">${esc(T.language)}</label><div class="sub">${esc(T.lang_note)}</div></div>${langSelect()}</div>`;
  return section(T.settings,[row("watch-exits",T.watch_exits),row("sub-serve",T.sub_serve),lang])+section(T.routines,rs)+
  section(T.profiles,[`<div class="field"><label for="pname">${esc(T.profile_name)}</label><input type="text" id="pname" value="${esc(s.profiles&&s.profiles.current||"")}"></div><div class="acts"><button data-psave="1">${esc(T.save_profile)}</button></div>`])+
  `<div class="acts"><button class="tonal" data-lic="1">${esc(T.licenses)}</button>`+(need?"":`<button class="tonal" data-logout="1">${icon("logout")} ${esc(T.sign_out)}</button>`)+`</div>`}
function navBar(){const tabs=[["home",T.home],["actions",T.actions],["stats",T.stats],["log",T.log],["settings",T.settings]];
  $("#nav").innerHTML=tabs.map(([k,l])=>`<button data-tab="${k}" ${k==tab?'aria-current="page"':""}>${icon(k=="actions"?"bolt":k)}<span>${esc(l)}</span></button>`).join("");$("#nav").hidden=false}
function render(s){S=s;
  $("#power").innerHTML=sw(s.app_on,"RouteDock",[s.app_on?"off":"on"]);$("#title").textContent=s.app_on?T.on:T.off;
  // (off: the cards run on but refuse every connection)
  $("#offnote").textContent=T.off_note;$("#offnote").hidden=!!s.app_on;navBar();
  if(tab=="stats"){if(!$("#stats"))stats();return}
  $("#body").innerHTML=(tab=="actions"?actions:tab=="log"?logs:tab=="settings"?settings:home)(s)}
// the Statistics tab: its scripts come when it is first opened, and it then keeps itself up to date (stats.js)
const script=src=>new Promise((ok,no)=>{const s=document.createElement("script");s.src=src;s.onload=ok;s.onerror=()=>{s.remove();no()};document.head.append(s)});
// beside the statistics: the open connections (conns.js)
async function stats(){const el=document.createElement("div"),box=document.createElement("div");el.id="stats";
  const conns=sessionStorage.getItem("pd_view")=="conns";
  el.innerHTML=`<div class="views" role="group" aria-label="${esc(T.stats)}">`+[["stats",T.stats],["conns",T.conns]].map(([k,l])=>
    `<button type="button" data-view="${k}" aria-pressed="${conns==(k=="conns")}">${esc(l)}</button>`).join("")+`</div>`;
  el.append(box);$("#body").replaceChildren(el);
  try{if(conns){if(!window.openConns)await script("conns.js")}else{if(!window.uPlot)await script("uplot.js");if(!window.openStats)await script("stats.js")}}
  catch(e){el.remove();last="";return}
  if(el.isConnected)(conns?openConns:openStats)(box)}
// what this page is made of, and its licences
async function showLicenses(){let l;try{const r=await fetch("licenses");if(!r.ok)throw 0;l=await r.json()}catch(e){return}
  const d=$("#dlg");d.className="wide";d.innerHTML=`<h2 style="margin:20px 24px 12px">${esc(T.licenses)}</h2><div class="lic">`+l.map(x=>`<details><summary>${esc(x.name)} · ${esc(x.license)}</summary>`+
    `<a href="${esc(x.url)}" target="_blank" rel="noopener noreferrer">${esc(T.source_code)}</a><pre>${esc(x.text)}</pre></details>`).join("")+`</div><div class="acts"><button id="lc">${esc(T.close)}</button></div>`;
  $("#lc").onclick=()=>d.close();d.showModal()}
// the page's language: this device's, or one chosen here
function langSelect(){const cur=localStorage.getItem("pd_lang")||"";
  return `<select id="lang">`+[["",T.device_lang],...TT.names].map(([c,n])=>`<option value="${esc(c)}" ${c==cur?"selected":""}>${esc(n)}</option>`).join("")+`</select>`}
function loginForm(info){need=info;$("#nav").hidden=true;$("#power").innerHTML="";$("#title").textContent=T.login;
  $("#body").innerHTML=(info.insecure?`<p class="warn">${esc(T.insecure)}</p>`:"")+`<div class="list">`+
  (info.password?`<div class="field"><label for="pw">${esc(T.password)}</label><input type="password" id="pw" autocomplete="current-password"></div>`:"")+
  // (the page's own button: the browser's says its words in the browser's language)
  (info.key?`<div class="field"><label for="kfb">${esc(info.password?T.or_key:T.key_file)}</label><div class="pick"><button type="button" class="tonal" id="kfb">${esc(T.choose_file)}</button><span class="sub" id="kfn">${esc(T.no_file)}</span><input type="file" id="kf" hidden></div></div>`:"")+
  (info.days>0?`<div class="field"><label class="chk"><input type="checkbox" id="rem"> ${esc(T.remember)}</label><span class="note">${esc(T.cookie_note)}</span></div>`:"")+
  `<div class="acts"><button id="go">${icon("login")} ${esc(T.login)}</button></div></div><p class="warn" id="lerr" style="display:none"></p>`+
  `<div class="field langrow"><label for="lang">${esc(T.language)}</label>${langSelect()}</div><div class="acts"><button class="tonal" data-lic="1">${esc(T.licenses)}</button></div>`;
  if($("#kf")){$("#kfb").onclick=()=>$("#kf").click();$("#kf").onchange=()=>{const f=$("#kf").files[0];$("#kfn").textContent=f?f.name:T.no_file}}
  const go=async()=>{const f=$("#kf")&&$("#kf").files[0];const key=f?await f.text():"";
    const r=await post("login",{password:$("#pw")?$("#pw").value:"",key,remember:!!($("#rem")&&$("#rem").checked)});const j=await r.json().catch(()=>({}));
    if(r.ok&&j.token){sessionStorage.setItem("pd_token",j.token);need=null;last="";document.activeElement.blur();load()}
    else{const e=$("#lerr"),b=$("#go"),wrong=r.status!=429;let n=j.wait||0;
      // (wrong, and how long until the next try, counted down; the button waits as long)
      const show=()=>{e.textContent=[wrong?T.wrong:"",n>0?T.wait.replace("{n}",n):""].filter(Boolean).join(" · ");b.disabled=n>0};
      clearInterval(waitT);e.style.display="block";show();if(n>0)waitT=setInterval(()=>{n--;show();if(n<=0)clearInterval(waitT)},1000)}};
  $("#go").onclick=go;const pw=$("#pw");if(pw){pw.onkeydown=e=>{if(e.key=="Enter"&&!$("#go").disabled)go()};pw.focus()}}
let waitT=0;
function editCard(id){const c=(S.cards||[]).find(c=>c.id==id);if(!c)return;const d=$("#dlg");d.className="";
  d.innerHTML=`<h2 style="margin:20px 24px 4px">${esc(T.edit)}</h2><div class="field"><label for="en">${esc(T.name)}</label><input type="text" id="en" value="${esc(c.name)}"></div>`+
  (c.port?`<div class="field"><label for="ep">${esc(T.port)}</label><input type="number" id="ep" min="1" max="65535" value="${esc(c.port)}"></div>`:"")+
  `<div class="field"><label class="chk"><input type="checkbox" id="ea" ${c.autostart?"checked":""}> ${esc(T.autostart)}</label></div>`+
  `<div class="acts"><button class="tonal" id="ec">${esc(T.cancel)}</button><button id="es">${esc(T.save)}</button></div>`;
  $("#ec").onclick=()=>d.close();
  $("#es").onclick=async()=>{const n=$("#en").value.trim(),p=$("#ep")&&$("#ep").value,a=$("#ea").checked;d.close();
    if(n&&n!=c.name)await act(["card",c.id,"name",n]);if(p&&p!=String(c.port))await act(["card",c.id,"port",p]);if(a!=!!c.autostart)await act(["card",c.id,"autostart",a?"on":"off"])};
  d.showModal()}
// a command that failed, or a profile saved, shows for a few seconds (not the one there when the page opened)
let seen=null,toastT=0;
function note(r){const q=r&&r.seq||0;if(seen!==null&&q>seen){const el=$("#toast");el.textContent=inLang(r.text);el.className=r.ok?"":"fail";
  el.hidden=false;clearTimeout(toastT);toastT=setTimeout(()=>el.hidden=true,4000)}seen=q}
async function load(){if(busy)return;try{const r=await fetch("state",{cache:"no-store",headers:hdr(),credentials:"same-origin"});
  if(r.status==401){const info=await r.json();sessionStorage.removeItem("pd_token");if(!need)loginForm(info);$("#err").style.display="none";return}
  if(!r.ok)throw 0;const t=await r.text();$("#err").style.display="none";const st=JSON.parse(t);appLang=st.app||"";note(st.reply);
  // (drawn again only when something changed, and not while a list, a field or the editor is open)
  const a=document.activeElement;if(t==last||$("#dlg").open||(a&&(a.tagName=="SELECT"||a.tagName=="INPUT"&&a.type!="checkbox")))return;last=t;need=null;render(JSON.parse(t))}
  catch(e){$("#err").textContent=T.offline;$("#err").style.display="block"}}
document.addEventListener("click",async e=>{const t=e.target;
  const a=t.closest("[data-a]");if(a){e.preventDefault();return act(JSON.parse(a.dataset.a))}
  const b=t.closest("[data-tab]");if(b){tab=b.dataset.tab;sessionStorage.setItem("pd_tab",tab);if(S)render(S);return}
  const vw=t.closest("[data-view]");if(vw){sessionStorage.setItem("pd_view",vw.dataset.view);stats();$(`[data-view=${vw.dataset.view}]`).focus();return}
  const ed=t.closest("[data-edit]");if(ed)return editCard(ed.dataset.edit);
  if(t.closest("[data-psave]")){const n=$("#pname").value.trim();if(n)act(["profile-save",n]);return}
  if(t.closest("[data-lic]"))return showLicenses();
  if(t.closest("[data-logout]")){await post("logout",{});sessionStorage.removeItem("pd_token");last="";load()}});
document.addEventListener("change",e=>{const t=e.target;if(t.dataset.g)act(["group",t.dataset.g,t.value]);if(t.dataset.p)act(["profile",t.value]);
  // (the language chosen here is kept in this browser; "this device's" keeps nothing)
  if(t.id=="lang"){if(t.value)localStorage.setItem("pd_lang",t.value);else localStorage.removeItem("pd_lang");location.reload()}});
$("#title").textContent=T.title;load();setInterval(load,2000);
</script></body></html>"##;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::sync::mpsc;

    fn http(port: u16, req: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    fn get(port: u16, p: &str, extra: &str) -> String {
        http(port, &format!("GET {p} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{extra}\r\n"))
    }

    fn post(port: u16, p: &str, body: &str, extra: &str) -> String {
        http(
            port,
            &format!(
                "POST {p} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nX-RouteDock: 1\r\nContent-Length: {}\r\n{extra}\r\n{body}",
                body.len()
            ),
        )
    }

    fn body(r: &str) -> &str {
        r.split("\r\n\r\n").nth(1).unwrap_or("")
    }

    fn server(pem: Option<&Pem>) -> (Server, mpsc::Receiver<Vec<String>>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let srv = Server::start([127, 0, 0, 1].into(), 0, pem, Box::new(move |a| tx.lock().unwrap().send(a).unwrap()))
            .unwrap();
        {
            let mut sh = srv.shared.lock().unwrap();
            sh.secret = "abcdef123456".into();
            sh.state = json!({"app_on": true}).to_string();
            sh.texts = texts();
        }
        (srv, rx)
    }

    #[test]
    fn page_state_and_actions() {
        let (srv, rx) = server(None);
        let port = srv.port;
        assert!(get(port, "/", "").starts_with("HTTP/1.1 404"));
        assert!(get(port, "/abcdef123456", "").to_lowercase().contains("location: /abcdef123456/"));
        let page = get(port, "/abcdef123456/", "");
        assert!(
            page.starts_with("HTTP/1.1 200")
                && page.contains("const TT={\"app\"")
                && page.contains("rel=\"icon\" type=\"image/svg+xml\"")
                && page.contains("\"device_lang\"")
                && !page.contains("/*TEXTS*/")
                && !page.contains("/*ICONS*/")
                && page.contains("\"home\":\"M"),
            "{}",
            &page[..300.min(page.len())]
        );
        assert!(get(port, "/abcdef123456/state", "").ends_with("{\"app_on\":true}"));
        assert!(post(port, "/abcdef123456/do", r#"{"args":["switch","Kill","on"]}"#, "").starts_with("HTTP/1.1 202"));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), ["switch", "Kill", "on"]);
        assert!(
            post(port, "/abcdef123456/do", r#"{"args":["card","a","port","8080"]}"#, "").starts_with("HTTP/1.1 202")
        );
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), ["card", "a", "port", "8080"]);
        assert!(
            post(port, "/abcdef123456/do", r#"{"args":["import","x","y"]}"#, "").starts_with("HTTP/1.1 400"),
            "not a dashboard command"
        );
        let forged = http(
            port,
            "POST /abcdef123456/do HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: 19\r\n\r\n{\"args\":[\"stop\"]}  ",
        );
        assert!(forged.starts_with("HTTP/1.1 404"), "a post without the header: {forged}");
        assert!(rx.try_recv().is_err());
        assert!(post(port, "/wrong/do", "{}", "").starts_with("HTTP/1.1 404"), "the secret");
    }

    /// The Statistics tab: its scripts and the licences are there; a time's numbers are made once a page asked
    #[test]
    fn statistics_and_licences() {
        let (srv, _rx) = server(None);
        let port = srv.port;
        assert!(get(port, "/abcdef123456/", "").contains(".u-over"), "uPlot's styles are in the page");
        for (path, has) in [("uplot.js", "uPlot (v"), ("stats.js", "openStats"), ("conns.js", "openConns")] {
            let r = get(port, &format!("/abcdef123456/{path}"), "");
            assert!(r.starts_with("HTTP/1.1 200") && r.contains("text/javascript") && r.contains(has), "{path}");
        }
        let list: Value = serde_json::from_str(body(&get(port, "/abcdef123456/licenses", ""))).unwrap();
        let uplot = list.as_array().unwrap().iter().find(|l| l["name"] == "uPlot").expect("uPlot's licence");
        assert!(uplot["text"].as_str().unwrap().contains("Copyright (c) 2022 Leon Sorokin"));
        // nobody asked: nothing to make
        assert!(srv.shared.lock().unwrap().watched().is_empty());
        assert!(get(port, "/abcdef123456/stats/hour", "").ends_with("\r\n\r\n{}"));
        {
            let mut sh = srv.shared.lock().unwrap();
            assert_eq!(sh.watched(), ["hour"]);
            sh.set_made("hour", "{\"range\":\"hour\"}".into());
            sh.set_made("day", "{\"range\":\"day\"}".into());
            assert_eq!(sh.watched(), ["hour"], "only what was asked for is kept");
        }
        assert!(get(port, "/abcdef123456/stats/hour", "").ends_with("{\"range\":\"hour\"}"));
        assert!(get(port, "/abcdef123456/stats/year", "").starts_with("HTTP/1.1 404"));
        // no connections without sign-in, and nothing made for them
        assert!(get(port, "/abcdef123456/conns", "").starts_with("HTTP/1.1 403"));
        assert_eq!(srv.shared.lock().unwrap().watched(), ["hour"]);
        // the numbers are for those signed in
        srv.shared.lock().unwrap().auth =
            Auth { required: true, pass_hash: hash_password("hunter22"), key_hash: String::new(), remember_days: 0 };
        for path in ["stats/hour", "conns"] {
            assert!(get(port, &format!("/abcdef123456/{path}"), "").starts_with("HTTP/1.1 401"), "{path}");
        }
        let ok = post(port, "/abcdef123456/login", r#"{"password":"hunter22"}"#, "");
        let token = serde_json::from_str::<Value>(body(&ok)).unwrap()["token"].as_str().unwrap().to_string();
        let r = get(port, "/abcdef123456/conns", &format!("Authorization: Bearer {token}\r\n"));
        assert!(r.starts_with("HTTP/1.1 200") && r.ends_with("{}"), "{r}");
        assert!(srv.shared.lock().unwrap().watched().contains(&CONNS));
    }

    #[test]
    fn sign_in_sessions_and_cookies() {
        let (srv, rx) = server(None);
        let port = srv.port;
        let (key_text, kh) = make_key();
        {
            let mut sh = srv.shared.lock().unwrap();
            sh.auth = Auth { required: true, pass_hash: hash_password("hunter22"), key_hash: kh, remember_days: 30 };
        }
        let st = get(port, "/abcdef123456/state", "");
        assert!(st.starts_with("HTTP/1.1 401") && body(&st).contains("\"password\":true"), "{st}");
        assert!(post(port, "/abcdef123456/do", r#"{"args":["stop","all"]}"#, "").starts_with("HTTP/1.1 401"));
        assert!(rx.try_recv().is_err());
        // a wrong password: a pause before the next try
        let w = post(port, "/abcdef123456/login", r#"{"password":"nope"}"#, "");
        assert!(w.starts_with("HTTP/1.1 401") && body(&w).contains("\"wait\":1"), "{w}");
        let early = post(port, "/abcdef123456/login", r#"{"password":"hunter22"}"#, "");
        assert!(early.starts_with("HTTP/1.1 429"), "{early}");
        srv.shared.lock().unwrap().fails.clear();
        // the password, for this tab only: a token, no cookie
        let ok = post(port, "/abcdef123456/login", r#"{"password":"hunter22"}"#, "");
        assert!(ok.starts_with("HTTP/1.1 200") && !ok.to_lowercase().contains("set-cookie"), "{ok}");
        let token = serde_json::from_str::<Value>(body(&ok)).unwrap()["token"].as_str().unwrap().to_string();
        let bearer = format!("Authorization: Bearer {token}\r\n");
        assert!(get(port, "/abcdef123456/state", &bearer).starts_with("HTTP/1.1 200"));
        assert!(srv.shared.lock().unwrap().remembered().is_empty());
        // the key file, remembered: a cookie, kept for the app to save
        let body_key = json!({"key": key_text, "remember": true}).to_string();
        let ok = post(port, "/abcdef123456/login", &body_key, "");
        let cookie = ok.lines().find(|l| l.to_lowercase().starts_with("set-cookie:")).unwrap().to_string();
        assert!(
            cookie.contains("pd_sh=")
                && cookie.contains("HttpOnly")
                && cookie.contains("SameSite=Strict")
                && cookie.contains("Max-Age=2592000")
                && !cookie.contains("Secure"),
            "{cookie}"
        );
        let value = cookie.split_once("pd_sh=").unwrap().1.split(';').next().unwrap().to_string();
        let jar = format!("Cookie: other=1; pd_sh={value}\r\n");
        assert!(get(port, "/abcdef123456/state", &jar).starts_with("HTTP/1.1 200"));
        let saved = {
            let mut sh = srv.shared.lock().unwrap();
            assert!(std::mem::take(&mut sh.remembered_dirty));
            sh.remembered()
        };
        assert_eq!(saved.len(), 1);
        // after a restart the remembered one still works
        {
            let mut sh = srv.shared.lock().unwrap();
            sh.sessions.clear();
            sh.restore_remembered(&saved);
        }
        assert!(get(port, "/abcdef123456/state", &jar).starts_with("HTTP/1.1 200"));
        assert!(get(port, "/abcdef123456/state", &bearer).starts_with("HTTP/1.1 401"), "not remembered: gone");
        // signing out ends it
        let out = post(port, "/abcdef123456/logout", "{}", &jar);
        assert!(out.contains("Max-Age=0"), "{out}");
        assert!(get(port, "/abcdef123456/state", &jar).starts_with("HTTP/1.1 401"));
        assert!(!password_ok(&hash_password("a"), "b") && password_ok(&hash_password("a"), "a"));
        assert_eq!(key_hash("short"), "");
    }

    /// accepts any certificate, offers `alpn`, and can be held to TLS 1.2
    fn client(alpn: &[&[u8]], tls12_only: bool) -> Arc<rustls::ClientConfig> {
        use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
        use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
        #[derive(Debug)]
        struct Any(Vec<rustls::SignatureScheme>);
        impl ServerCertVerifier for Any {
            fn verify_server_cert(
                &self,
                _: &CertificateDer<'_>,
                _: &[CertificateDer<'_>],
                _: &ServerName<'_>,
                _: &[u8],
                _: UnixTime,
            ) -> Result<ServerCertVerified, rustls::Error> {
                Ok(ServerCertVerified::assertion())
            }
            fn verify_tls12_signature(
                &self,
                _: &[u8],
                _: &CertificateDer<'_>,
                _: &rustls::DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, rustls::Error> {
                Ok(HandshakeSignatureValid::assertion())
            }
            fn verify_tls13_signature(
                &self,
                _: &[u8],
                _: &CertificateDer<'_>,
                _: &rustls::DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, rustls::Error> {
                Ok(HandshakeSignatureValid::assertion())
            }
            fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
                self.0.clone()
            }
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let schemes = provider.signature_verification_algorithms.supported_schemes();
        let versions: &[&rustls::SupportedProtocolVersion] =
            if tls12_only { &[&rustls::version::TLS12] } else { &[&rustls::version::TLS13, &rustls::version::TLS12] };
        let mut c = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(versions)
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Any(schemes)))
            .with_no_client_auth();
        c.alpn_protocols = alpn.iter().map(|a| a.to_vec()).collect();
        Arc::new(c)
    }

    fn tls_get(
        port: u16,
        cfg: Arc<rustls::ClientConfig>,
        path: &str,
    ) -> (rustls::ProtocolVersion, Option<Vec<u8>>, String) {
        let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let conn = rustls::ClientConnection::new(cfg, name).unwrap();
        let mut s = rustls::StreamOwned::new(conn, TcpStream::connect(("127.0.0.1", port)).unwrap());
        write!(s, "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        (s.conn.protocol_version().unwrap(), s.conn.alpn_protocol().map(<[u8]>::to_vec), out)
    }

    fn pem(names: &[&str]) -> Pem {
        let names: Vec<String> = names.iter().map(|s| s.to_string()).collect();
        let (cert, key) = dashcert::make_self_signed(&names, 30).unwrap();
        Pem { cert, key }
    }

    #[test]
    fn tls_versions_alpn_and_plain_http() {
        let (srv, _rx) = server(Some(&pem(&["localhost", "127.0.0.1"])));
        let port = srv.port;
        assert!(srv.tls_on());
        let (v, alpn, out) = tls_get(port, client(&[b"http/1.1"], false), "/abcdef123456/state");
        assert_eq!(v, rustls::ProtocolVersion::TLSv1_3);
        assert_eq!(alpn.as_deref(), Some(&b"http/1.1"[..]));
        assert!(out.starts_with("HTTP/1.1 200") && out.ends_with("{\"app_on\":true}"), "{out}");
        assert!(
            !out.to_lowercase().contains("alt-svc") && !out.to_lowercase().contains("strict-transport"),
            "self-signed: no HTTP/3 offer, no HSTS"
        );
        let (v, _, out) = tls_get(port, client(&[b"http/1.1"], true), "/abcdef123456/state");
        assert_eq!(v, rustls::ProtocolVersion::TLSv1_2, "older clients still get in");
        assert!(out.starts_with("HTTP/1.1 200"));
        let (_, alpn, _) = tls_get(port, client(&[b"h2", b"http/1.1"], false), "/");
        assert_eq!(alpn.as_deref(), Some(&b"h2"[..]), "HTTP/2 when the client offers it");
        // plain HTTP on the same port: browsers that can do HTTPS go there, the rest are answered
        let up = get(port, "/abcdef123456/state", "Upgrade-Insecure-Requests: 1\r\n");
        assert!(
            up.starts_with("HTTP/1.1 307") && up.to_lowercase().contains("location: https://x/abcdef123456/state"),
            "{up}"
        );
        assert!(get(port, "/abcdef123456/state", "").starts_with("HTTP/1.1 200"));
        // a renewed certificate is used by the next connection
        let next = pem(&["renewed.example"]);
        srv.set_cert(&next).unwrap();
        let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let mut conn = rustls::ClientConnection::new(client(&[], false), name).unwrap();
        let mut tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        while conn.is_handshaking() {
            conn.complete_io(&mut tcp).unwrap();
        }
        let der = conn.peer_certificates().unwrap()[0].to_vec();
        assert_eq!(dashcert::info_der(&der).unwrap().names, ["renewed.example"]);
    }

    #[test]
    fn http3_answers() {
        let (srv, _rx) = server(Some(&pem(&["localhost"])));
        assert!(srv.h3_on(), "{:?}", srv.h3_error);
        let port = srv.port;
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let text = rt.block_on(async move {
            let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(client(&[b"h3"], false)).unwrap();
            let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
            ep.set_default_client_config(quinn::ClientConfig::new(Arc::new(crypto)));
            let conn = ep.connect(([127, 0, 0, 1], port).into(), "localhost").unwrap().await.unwrap();
            let (mut driver, mut send) = h3::client::new(h3_quinn::Connection::new(conn)).await.unwrap();
            tokio::spawn(async move {
                let _ = std::future::poll_fn(|cx| driver.poll_close(cx)).await;
            });
            let req = http::Request::get(format!("https://localhost:{port}/abcdef123456/state")).body(()).unwrap();
            let mut stream = send.send_request(req).await.unwrap();
            stream.finish().await.unwrap();
            let resp = stream.recv_response().await.unwrap();
            assert_eq!(resp.status(), 200);
            let mut out = vec![];
            while let Some(mut c) = stream.recv_data().await.unwrap() {
                while c.has_remaining() {
                    let n = c.chunk().len();
                    out.extend_from_slice(c.chunk());
                    c.advance(n);
                }
            }
            String::from_utf8(out).unwrap()
        });
        assert_eq!(text, "{\"app_on\":true}");
    }
}
