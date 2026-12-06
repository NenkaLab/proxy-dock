//! Where a Block exit sends the TCP connections it answers in its own way (sing-box only resets or drops): one
//! listener on 127.0.0.1 per way, and sing-box's route rule sends the connection there (`override_address`).
//! - close with a FIN: closed at once, the polite way (its side shuts down first: the client sees a FIN, not a reset)
//! - tarpit: accepted and held open without a word, until the client gives up (at most HOLD_FOR)
//! - TLS alert: a TLS client hello gets that alert back; anything else is closed with a FIN
//! - certificate: TLS is answered with a certificate of ProxyDock's own for the name asked (the app shows a
//!   certificate error); plain HTTP gets "403 Forbidden"
//! - HTTP status / empty page: plain HTTP gets that answer; TLS gets the alert "access denied" (an HTTPS page
//!   cannot be answered without a certificate the app trusts)
use crate::sync::Locked;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// how the sink answers
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Mode {
    Fin,
    Tarpit,
    /// a TLS alert (its number)
    Alert(u8),
    Cert,
    /// an HTTP status (200: an empty page)
    Http(u16),
}

static PORTS: LazyLock<Mutex<HashMap<Mode, Option<u16>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// how long the sink waits for the client's first bytes (TLS hello, HTTP request)
const FIRST_WAIT: Duration = Duration::from_secs(5);
/// a tarpit holds a connection at most this long, and at most HELD_MAX connections at once (the rest are closed)
const HOLD_FOR: Duration = Duration::from_secs(15 * 60);
const HELD_MAX: usize = 512;
static HELD: AtomicUsize = AtomicUsize::new(0);
/// connections answered at once in the other ways (each waits up to FIRST_WAIT + 5 s); more are dropped at once
const ANSWER_MAX: usize = 256;
static ANSWERING: AtomicUsize = AtomicUsize::new(0);

/// TLS alert "access denied"
pub const ACCESS_DENIED: u8 = 49;

/// the sink's port for `mode`, started the first time it is asked for (None: it could not listen; the exit then
/// refuses)
pub fn port(mode: Mode) -> Option<u16> {
    *PORTS.locked().entry(mode).or_insert_with(|| {
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let port = listener.local_addr().ok()?.port();
        std::thread::Builder::new()
            .name("block-sink".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    // (a tarpit counts its own; past the limit the connection is just dropped)
                    let counted = mode != Mode::Tarpit;
                    if counted && ANSWERING.fetch_add(1, Ordering::SeqCst) >= ANSWER_MAX {
                        ANSWERING.fetch_sub(1, Ordering::SeqCst);
                        drop(stream);
                        continue;
                    }
                    let spawned = std::thread::Builder::new().name("block-answer".into()).spawn(move || {
                        answer(mode, stream);
                        if counted {
                            ANSWERING.fetch_sub(1, Ordering::SeqCst);
                        }
                    });
                    if spawned.is_err() && counted {
                        ANSWERING.fetch_sub(1, Ordering::SeqCst);
                    }
                }
            })
            .ok()?;
        Some(port)
    })
}

fn answer(mode: Mode, mut stream: TcpStream) {
    match mode {
        Mode::Fin => close(stream),
        Mode::Tarpit => {
            let room = HELD.fetch_add(1, Ordering::SeqCst) < HELD_MAX;
            if room {
                hold(&mut stream);
            }
            HELD.fetch_sub(1, Ordering::SeqCst);
            if !room {
                close(stream);
            }
        }
        Mode::Alert(code) => {
            if first_bytes(&mut stream).first() == Some(&0x16) {
                let _ = stream.write_all(&alert(code));
            }
            close(stream);
        }
        Mode::Cert => {
            let first = first_bytes(&mut stream);
            if first.first() == Some(&0x16) {
                fake_tls(stream, first);
            } else if is_http(&first) {
                let _ = http_answer(&mut stream, first, 403);
                close(stream);
            } else {
                close(stream);
            }
        }
        Mode::Http(code) => {
            let first = first_bytes(&mut stream);
            if first.first() == Some(&0x16) {
                let _ = stream.write_all(&alert(ACCESS_DENIED));
            } else if is_http(&first) {
                let _ = http_answer(&mut stream, first, code);
            }
            close(stream);
        }
    }
}

/// FIN first, then whatever the client still sends is read and dropped until it closes too (closing with unread
/// data would send a reset instead)
fn close(stream: TcpStream) {
    finish(&stream);
}

fn finish(mut stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 4096];
    while let Ok(n) = stream.read(&mut buf) {
        if n == 0 {
            break;
        }
    }
}

/// a tarpit: nothing is sent, what the client sends is read and dropped, until it closes or HOLD_FOR is over
fn hold(stream: &mut TcpStream) {
    let start = Instant::now();
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let mut buf = [0u8; 4096];
    while start.elapsed() < HOLD_FOR {
        match stream.read(&mut buf) {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
    }
}

/// what the client sends first (nothing when it says nothing within FIRST_WAIT)
fn first_bytes(stream: &mut TcpStream) -> Vec<u8> {
    let _ = stream.set_read_timeout(Some(FIRST_WAIT));
    let mut buf = vec![0u8; 16 * 1024];
    match stream.read(&mut buf) {
        Ok(n) => {
            buf.truncate(n);
            buf
        }
        Err(_) => vec![],
    }
}

/// a TLS record with a fatal alert
fn alert(code: u8) -> [u8; 7] {
    [0x15, 0x03, 0x03, 0x00, 0x02, 0x02, code]
}

/// the start of an HTTP/1 request ("GET / HTTP/1.1")
fn is_http(b: &[u8]) -> bool {
    let method = b.iter().take_while(|c| c.is_ascii_uppercase()).count();
    (3..=7).contains(&method) && b.get(method) == Some(&b' ')
}

/// The answer to an HTTP request whose first bytes are `got` (the rest of its head is read first): `code` with a
/// short text, or 200 with an empty body.
fn http_answer(stream: &mut (impl Read + Write), mut got: Vec<u8>, code: u16) -> std::io::Result<()> {
    let mut buf = [0u8; 4096];
    while !got.windows(4).any(|w| w == b"\r\n\r\n") && got.len() < 16 * 1024 {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => got.extend_from_slice(&buf[..n]),
        }
    }
    let head = got.starts_with(b"HEAD ");
    let reply = if code == 200 {
        "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n".to_string()
    } else {
        let reason = crate::config::BLOCK_STATUSES.iter().find(|(c, _)| *c == code).map_or("Forbidden", |(_, r)| *r);
        let body = format!("{code} {reason}\nBlocked by ProxyDock\n");
        format!(
            "HTTP/1.1 {code} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\
             Cache-Control: no-store\r\nConnection: close\r\n\r\n{}",
            body.len(),
            if head { "" } else { &body }
        )
    };
    stream.write_all(reply.as_bytes())?;
    stream.flush()
}

/// a socket whose first bytes were read already
struct Replay {
    first: std::io::Cursor<Vec<u8>>,
    stream: TcpStream,
}

impl Read for Replay {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if (self.first.position() as usize) < self.first.get_ref().len() {
            return self.first.read(buf);
        }
        self.stream.read(buf)
    }
}

impl Write for Replay {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

/// TLS with a certificate of ProxyDock's own for the name the client asked for (the client normally stops at
/// once: it does not trust it); a client that goes on anyway gets "403 Forbidden" to an HTTP request
fn fake_tls(stream: TcpStream, first: Vec<u8>) {
    let Some(cfg) = FAKE.clone() else {
        return close(stream);
    };
    let Ok(conn) = rustls::ServerConnection::new(cfg) else {
        return close(stream);
    };
    let mut tls = rustls::StreamOwned::new(conn, Replay { first: std::io::Cursor::new(first), stream });
    while tls.conn.is_handshaking() {
        if tls.conn.complete_io(&mut tls.sock).is_err() {
            return;
        }
    }
    let mut buf = [0u8; 4096];
    if let Ok(n) = tls.read(&mut buf)
        && is_http(&buf[..n])
    {
        let _ = http_answer(&mut tls, buf[..n].to_vec(), 403);
    }
    tls.conn.send_close_notify();
    let _ = tls.flush();
    finish(&tls.sock.stream);
}

/// the TLS server config of the "certificate" way (None: it could not be made)
static FAKE: LazyLock<Option<Arc<rustls::ServerConfig>>> = LazyLock::new(|| {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).ok()?;
    let der = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    let signing = rustls::crypto::ring::sign::any_supported_type(&der).ok()?;
    let resolver = FakeCerts { key, signing, made: Mutex::new(HashMap::new()) };
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .ok()?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(resolver));
    Some(Arc::new(cfg))
});

/// a certificate per name asked for, signed by itself (made once, kept while ProxyDock runs)
struct FakeCerts {
    key: rcgen::KeyPair,
    signing: Arc<dyn rustls::sign::SigningKey>,
    made: Mutex<HashMap<String, Arc<rustls::sign::CertifiedKey>>>,
}

impl std::fmt::Debug for FakeCerts {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("FakeCerts")
    }
}

/// the most names the certificate way keeps made
const MADE_MAX: usize = 1024;

impl rustls::server::ResolvesServerCert for FakeCerts {
    fn resolve(&self, hello: rustls::server::ClientHello<'_>) -> Option<Arc<rustls::sign::CertifiedKey>> {
        let name = hello.server_name().unwrap_or("blocked.invalid").to_ascii_lowercase();
        let mut made = self.made.locked();
        if let Some(c) = made.get(&name) {
            return Some(c.clone());
        }
        let mut params = rcgen::CertificateParams::new(vec![name.clone()]).ok()?;
        params.distinguished_name.push(rcgen::DnType::CommonName, format!("{name} (blocked by ProxyDock)"));
        let now = time::OffsetDateTime::now_utc();
        params.not_before = now - time::Duration::days(1);
        params.not_after = now + time::Duration::days(30);
        let cert = params.self_signed(&self.key).ok()?;
        let ck = Arc::new(rustls::sign::CertifiedKey::new(vec![cert.der().clone()], self.signing.clone()));
        if made.len() >= MADE_MAX {
            made.clear();
        }
        made.insert(name, ck.clone());
        Some(ck)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connect(mode: Mode) -> TcpStream {
        let port = port(mode).expect("the sink listens");
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s
    }

    fn read_all(s: &mut TcpStream) -> Vec<u8> {
        let mut out = vec![];
        let _ = s.read_to_end(&mut out);
        out
    }

    #[test]
    fn closes_with_fin() {
        let mut s = connect(Mode::Fin);
        let mut buf = [0u8; 8];
        // a clean end of stream (FIN), not a reset
        assert_eq!(s.read(&mut buf).unwrap(), 0);
    }

    #[test]
    fn tarpit_says_nothing_and_keeps_the_connection() {
        let mut s = connect(Mode::Tarpit);
        s.set_read_timeout(Some(Duration::from_millis(800))).unwrap();
        s.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        let mut buf = [0u8; 8];
        let e = s.read(&mut buf).unwrap_err();
        assert!(matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut));
    }

    #[test]
    fn tls_gets_an_alert_and_the_rest_a_fin() {
        let mut s = connect(Mode::Alert(112));
        s.write_all(&[0x16, 0x03, 0x01, 0x00, 0x05, 1, 0, 0, 1, 0]).unwrap();
        assert_eq!(read_all(&mut s), alert(112));
        let mut s = connect(Mode::Alert(112));
        s.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        assert!(read_all(&mut s).is_empty());
    }

    #[test]
    fn http_gets_a_status_or_an_empty_page_and_tls_an_alert() {
        let mut s = connect(Mode::Http(451));
        s.write_all(b"GET /x HTTP/1.1\r\nHost: a.com\r\n\r\n").unwrap();
        let got = String::from_utf8(read_all(&mut s)).unwrap();
        assert!(got.starts_with("HTTP/1.1 451 Unavailable For Legal Reasons\r\n"), "{got}");
        assert!(got.ends_with("Blocked by ProxyDock\n"));
        let mut s = connect(Mode::Http(200));
        s.write_all(b"GET /ad.js HTTP/1.1\r\nHost: a.com\r\n\r\n").unwrap();
        let got = String::from_utf8(read_all(&mut s)).unwrap();
        assert!(got.starts_with("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n") && got.ends_with("\r\n\r\n"), "{got}");
        let mut s = connect(Mode::Http(403));
        s.write_all(&[0x16, 0x03, 0x01, 0x00, 0x05, 1, 0, 0, 1, 0]).unwrap();
        assert_eq!(read_all(&mut s), alert(ACCESS_DENIED));
    }

    #[test]
    fn certificate_for_the_name_asked() {
        let port = port(Mode::Cert).unwrap();
        let der = crate::certinfo::tcp_certificate("127.0.0.1", port, Some("blocked.example.com")).unwrap();
        assert_eq!(crate::certinfo::names_of(&der).unwrap()[0], "blocked.example.com");
        let mut s = connect(Mode::Cert);
        s.write_all(b"GET / HTTP/1.1\r\nHost: a.com\r\n\r\n").unwrap();
        assert!(String::from_utf8(read_all(&mut s)).unwrap().starts_with("HTTP/1.1 403 Forbidden\r\n"));
    }

    #[test]
    fn what_looks_like_http() {
        assert!(is_http(b"GET / HTTP/1.1"));
        assert!(is_http(b"OPTIONS * HTTP/1.1"));
        assert!(!is_http(b"SSH-2.0-OpenSSH"));
        assert!(!is_http(b"\x16\x03\x01"));
    }
}
