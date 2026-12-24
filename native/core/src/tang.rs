//! A company key server as a way to unlock: a standard [Tang](https://github.com/latchset/tang) server (the one
//! Clevis uses to unlock disks). The lock opens by itself while this PC can reach the server, and the server never
//! learns the key: it only multiplies a point it is sent by its own secret.
//!
//! The McCallum-Relyea exchange on P-521 (Tang's default keys):
//! - adding: the server's advert (GET /adv) is a JWS signed by its signing keys, whose thumbprint the user checks;
//!   an exchange key S is picked, a random c makes C = c·G (kept) and K = c·S (the key; c is dropped)
//! - opening: a random e makes X = C + e·G, the server answers Y = s·X (POST /rec/{kid}), and K = Y − e·S
//!
//! The slot keeps the server's address, the trusted thumbprint, S and C; none of them opens anything alone.

use p521::elliptic_curve::group::Group;
use p521::elliptic_curve::sec1::ToSec1Point;
use p521::{FieldBytes, NonZeroScalar, ProjectivePoint, PublicKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
use zeroize::Zeroizing;

const CRV: &str = "P-521";
/// a P-521 coordinate's bytes
const COORD: usize = 66;
/// how long the server is waited for
const TIMEOUT: Duration = Duration::from_secs(4);
/// the largest answer read
const LIMIT: u64 = 64 * 1024;

/// a P-521 public key as a JWK (base64url coordinates)
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Jwk {
    pub kty: String,
    pub crv: String,
    pub x: String,
    pub y: String,
}

/// what a slot keeps to ask the server again
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Binding {
    /// the server's address (http://host:port, no trailing slash)
    pub url: String,
    /// the signing key's thumbprint the user trusted when it was added
    pub thp: String,
    /// the exchange key's thumbprint (the server finds its secret by it)
    pub kid: String,
    /// the exchange key S
    pub server: Jwk,
    /// C = c·G
    pub client: Jwk,
}

#[derive(Debug, PartialEq)]
pub enum TangError {
    /// the server did not answer (or not over HTTP)
    Unreachable(String),
    /// the answer is not a valid Tang advert or reply
    Bad(String),
    /// none of the advert's signing keys has the thumbprint given; these are the ones it has
    Untrusted(Vec<String>),
}

impl TangError {
    pub fn code(&self) -> &'static str {
        match self {
            TangError::Unreachable(_) => "tang_unreachable",
            TangError::Bad(_) => "tang_bad",
            TangError::Untrusted(_) => "tang_untrusted",
        }
    }
}

fn b64u(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn unb64u(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok()
}

fn bad(what: &str) -> TangError {
    TangError::Bad(what.to_string())
}

impl Jwk {
    fn of(v: &Value) -> Option<Jwk> {
        (v["kty"] == "EC" && v["crv"] == CRV).then(|| Jwk {
            kty: "EC".into(),
            crv: CRV.into(),
            x: v["x"].as_str().unwrap_or("").into(),
            y: v["y"].as_str().unwrap_or("").into(),
        })
    }

    fn sec1(&self) -> Option<Vec<u8>> {
        let (x, y) = (unb64u(&self.x)?, unb64u(&self.y)?);
        if x.len() != COORD || y.len() != COORD {
            return None;
        }
        let mut b = vec![4u8];
        b.extend_from_slice(&x);
        b.extend_from_slice(&y);
        Some(b)
    }

    fn point(&self) -> Option<ProjectivePoint> {
        Some(PublicKey::from_sec1_bytes(&self.sec1()?).ok()?.to_projective())
    }

    fn from_point(p: &ProjectivePoint) -> Option<Jwk> {
        if bool::from(p.is_identity()) {
            return None;
        }
        let enc = p.to_affine().to_sec1_point(false);
        let b = enc.as_bytes();
        Some(Jwk { kty: "EC".into(), crv: CRV.into(), x: b64u(&b[1..1 + COORD]), y: b64u(&b[1 + COORD..]) })
    }

    /// the RFC 7638 thumbprint (SHA-256, base64url), as `jose jwk thp` and Tang's /rec/{kid} use
    pub fn thumbprint(&self) -> String {
        let canonical = format!(r#"{{"crv":"{}","kty":"EC","x":"{}","y":"{}"}}"#, self.crv, self.x, self.y);
        b64u(ring::digest::digest(&ring::digest::SHA256, canonical.as_bytes()).as_ref())
    }
}

/// a random nonzero P-521 scalar
fn random_scalar() -> NonZeroScalar {
    let rng = ring::rand::SystemRandom::new();
    loop {
        let mut b = [0u8; COORD];
        ring::rand::SecureRandom::fill(&rng, &mut b).expect("random");
        // (521 bits: the top byte holds one)
        b[0] &= 0x01;
        if let Some(s) = NonZeroScalar::from_repr(FieldBytes::from(b)).into_option() {
            return s;
        }
    }
}

/// the key a point gives (its x coordinate)
fn key_of(p: &ProjectivePoint) -> Option<Zeroizing<Vec<u8>>> {
    if bool::from(p.is_identity()) {
        return None;
    }
    let enc = p.to_affine().to_sec1_point(false);
    Some(Zeroizing::new(enc.as_bytes()[1..1 + COORD].to_vec()))
}

/// "http://host:port" from what the user typed (http:// added when missing, trailing slashes dropped)
pub fn clean_url(text: &str) -> Option<String> {
    let t = text.trim();
    let (scheme, rest) = match t.split_once("://") {
        Some((s, r)) if s == "http" || s == "https" => (s, r),
        Some(_) => return None,
        None => ("http", t),
    };
    let rest = rest.trim_end_matches('/');
    (!rest.is_empty() && !rest.contains(char::is_whitespace)).then(|| format!("{scheme}://{rest}"))
}

fn agent() -> ureq::Agent {
    // (straight to the server: not through a proxy, RouteDock's own included)
    ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .user_agent("RouteDock")
        .proxy(None)
        .http_status_as_error(false)
        .build()
        .into()
}

fn read(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, TangError> {
    let mut r = r.map_err(|e| TangError::Unreachable(e.to_string()))?;
    let status = r.status().as_u16();
    let body =
        r.body_mut().with_config().limit(LIMIT).read_to_string().map_err(|e| TangError::Unreachable(e.to_string()))?;
    if status != 200 {
        return Err(TangError::Bad(format!("HTTP {status}")));
    }
    serde_json::from_str(&body).map_err(|_| bad("not JSON"))
}

/// What a server advertises, its signatures checked: the signing keys' thumbprints and the exchange keys.
pub struct Advert {
    pub signers: Vec<String>,
    pub exchange: Vec<Jwk>,
}

/// Check a Tang advert (a JWS over the key set, signed by every signing key in it with ES512).
pub fn check_advert(jws: &Value) -> Result<Advert, TangError> {
    use p521::ecdsa::signature::Verifier;
    let payload = jws["payload"].as_str().ok_or_else(|| bad("no payload"))?;
    let keys: Value =
        serde_json::from_slice(&unb64u(payload).ok_or_else(|| bad("payload"))?).map_err(|_| bad("payload"))?;
    // (the general form, or the flattened one)
    let sigs: Vec<&Value> = match jws["signatures"].as_array() {
        Some(a) => a.iter().collect(),
        None => vec![jws],
    };
    let ops = |k: &Value, op: &str| k["key_ops"].as_array().is_some_and(|a| a.iter().any(|o| o == op));
    let mut signers = Vec::new();
    let mut exchange = Vec::new();
    for k in keys["keys"].as_array().into_iter().flatten() {
        let Some(jwk) = Jwk::of(k) else { continue };
        if ops(k, "verify") && k["alg"] == "ES512" {
            let key = jwk.sec1().and_then(|b| p521::ecdsa::VerifyingKey::from_sec1_bytes(&b).ok());
            let key = key.ok_or_else(|| bad("signing key"))?;
            let signed = sigs.iter().any(|s| {
                let (Some(protected), Some(sig)) = (s["protected"].as_str(), s["signature"].as_str()) else {
                    return false;
                };
                let header: Value = unb64u(protected).and_then(|h| serde_json::from_slice(&h).ok()).unwrap_or_default();
                let sig = unb64u(sig).and_then(|b| p521::ecdsa::Signature::from_slice(&b).ok());
                header["alg"] == "ES512"
                    && sig.is_some_and(|sig| key.verify(format!("{protected}.{payload}").as_bytes(), &sig).is_ok())
            });
            if !signed {
                return Err(bad("a signing key did not sign the advert"));
            }
            signers.push(jwk.thumbprint());
        } else if ops(k, "deriveKey") && k["alg"] == "ECMR" && jwk.point().is_some() {
            exchange.push(jwk);
        }
    }
    if signers.is_empty() || exchange.is_empty() {
        return Err(bad("no P-521 signing or exchange key"));
    }
    Ok(Advert { signers, exchange })
}

/// The server's advert, checked. Blocks (up to a few seconds).
pub fn advertise(url: &str) -> Result<Advert, TangError> {
    check_advert(&read(agent().get(&format!("{url}/adv")).call())?)
}

/// Bind to the server at `url` whose signing key has the thumbprint `thp`: what the slot keeps, and the key.
/// Blocks (up to a few seconds).
pub fn provision(url: &str, thp: &str) -> Result<(Binding, Zeroizing<Vec<u8>>), TangError> {
    let adv = advertise(url)?;
    if !adv.signers.iter().any(|s| s == thp.trim()) {
        return Err(TangError::Untrusted(adv.signers));
    }
    let server = adv.exchange[0].clone();
    let s = server.point().ok_or_else(|| bad("exchange key"))?;
    let c = random_scalar();
    let client = Jwk::from_point(&(ProjectivePoint::generator() * *c)).ok_or_else(|| bad("point"))?;
    let k = key_of(&(s * *c)).ok_or_else(|| bad("point"))?;
    let binding =
        Binding { url: url.to_string(), thp: thp.trim().to_string(), kid: server.thumbprint(), server, client };
    Ok((binding, k))
}

/// The key again, from the server. Blocks (up to a few seconds).
pub fn recover(b: &Binding) -> Result<Zeroizing<Vec<u8>>, TangError> {
    let (s, c) = (b.server.point().ok_or_else(|| bad("server key"))?, b.client.point().ok_or_else(|| bad("key"))?);
    let e = random_scalar();
    let x = Jwk::from_point(&(c + ProjectivePoint::generator() * *e)).ok_or_else(|| bad("point"))?;
    let body = json!({"kty": "EC", "crv": CRV, "x": x.x, "y": x.y, "alg": "ECMR", "key_ops": ["deriveKey"]});
    let r = agent()
        .post(&format!("{}/rec/{}", b.url, b.kid))
        .header("Content-Type", "application/jwk+json")
        .send(body.to_string());
    let y = Jwk::of(&read(r)?).and_then(|j| j.point()).ok_or_else(|| bad("reply"))?;
    key_of(&(y - s * *e)).ok_or_else(|| bad("point"))
}

/// The text the window sends for a new "tang" way: the binding and the key (base64) as JSON.
pub fn text(binding: &Binding, key: &[u8]) -> Zeroizing<String> {
    use base64::Engine;
    let k = base64::engine::general_purpose::STANDARD.encode(key);
    Zeroizing::new(json!({"binding": binding, "key": k}).to_string())
}

/// A small Tang server (the same exchange), for tests: answers /adv and /rec/{kid} on 127.0.0.1.
#[doc(hidden)]
#[cfg(any(test, debug_assertions))]
pub mod testserver {
    use super::*;
    use p521::ecdsa::signature::Signer;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    pub struct Server {
        pub url: String,
        /// its signing key's thumbprint
        pub thp: String,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            // (wake the accept)
            let _ = std::net::TcpStream::connect(self.url.trim_start_matches("http://"));
        }
    }

    /// what the server holds: its signing key, its exchange secret, and whether it signs its advert honestly
    pub struct Keys {
        sign: p521::ecdsa::SigningKey,
        exchange: NonZeroScalar,
        pub forge: bool,
    }

    impl Keys {
        pub fn new() -> Keys {
            Keys { sign: p521::ecdsa::SigningKey::from(random_scalar()), exchange: random_scalar(), forge: false }
        }

        /// the two secrets, to serve the same keys again
        pub fn to_bytes(&self) -> Vec<u8> {
            let mut b = self.sign.to_bytes().to_vec();
            b.extend_from_slice(&p521::elliptic_curve::ff::PrimeField::to_repr(&*self.exchange));
            b
        }

        pub fn from_bytes(b: &[u8]) -> Option<Keys> {
            if b.len() != 2 * COORD {
                return None;
            }
            let sign = p521::ecdsa::SigningKey::from_slice(&b[..COORD]).ok()?;
            let exchange = NonZeroScalar::from_repr(FieldBytes::try_from(&b[COORD..]).ok()?).into_option()?;
            Some(Keys { sign, exchange, forge: false })
        }

        fn sign_jwk(&self) -> Jwk {
            Jwk::from_point(&self.sign.verifying_key().as_affine().into()).unwrap()
        }

        fn exchange_jwk(&self) -> Jwk {
            Jwk::from_point(&(ProjectivePoint::generator() * *self.exchange)).unwrap()
        }

        fn advert(&self) -> Value {
            let (s, x) = (self.sign_jwk(), self.exchange_jwk());
            let keys = json!({"keys": [
                {"kty": "EC", "crv": CRV, "x": s.x, "y": s.y, "alg": "ES512", "key_ops": ["verify"]},
                {"kty": "EC", "crv": CRV, "x": x.x, "y": x.y, "alg": "ECMR", "key_ops": ["deriveKey"]},
            ]});
            let payload = b64u(keys.to_string().as_bytes());
            let protected = b64u(br#"{"alg":"ES512","cty":"jwk-set+json"}"#);
            let signer = if self.forge { p521::ecdsa::SigningKey::from(random_scalar()) } else { self.sign.clone() };
            let sig: p521::ecdsa::Signature = signer.sign(format!("{protected}.{payload}").as_bytes());
            json!({"payload": payload, "signatures": [{"protected": protected, "signature": b64u(&sig.to_bytes())}]})
        }

        fn recover(&self, kid: &str, body: &[u8]) -> Option<Value> {
            if kid != self.exchange_jwk().thumbprint() {
                return None;
            }
            let x = Jwk::of(&serde_json::from_slice(body).ok()?)?.point()?;
            let y = Jwk::from_point(&(x * *self.exchange))?;
            Some(json!({"kty": "EC", "crv": CRV, "x": y.x, "y": y.y, "alg": "ECMR"}))
        }
    }

    impl Default for Keys {
        fn default() -> Self {
            Keys::new()
        }
    }

    /// serve `keys` until dropped
    pub fn start(keys: Keys) -> Server {
        start_on(keys, 0)
    }

    /// [`start`] on a given port (0 = any)
    pub fn start_on(keys: Keys, port: u16) -> Server {
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let thp = keys.sign_jwk().thumbprint();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stopped.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                let Ok(mut conn) = conn else { continue };
                let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
                // the request: its line, headers and body (Content-Length)
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let (head_end, len) = loop {
                    let Ok(n) = conn.read(&mut chunk) else { break (0, 0) };
                    if n == 0 {
                        break (0, 0);
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..at]).to_ascii_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                            .unwrap_or(0usize);
                        break (at + 4, len);
                    }
                };
                if head_end == 0 {
                    continue;
                }
                while buf.len() < head_end + len {
                    match conn.read(&mut chunk) {
                        Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                        _ => break,
                    }
                }
                let line = String::from_utf8_lossy(&buf[..head_end]).lines().next().unwrap_or("").to_string();
                let body = &buf[head_end..(head_end + len).min(buf.len())];
                let mut parts = line.split(' ');
                let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let answer = match (method, path) {
                    ("GET", "/adv") | ("GET", "/adv/") => Some(keys.advert()),
                    ("POST", p) if p.starts_with("/rec/") => keys.recover(&p[5..], body),
                    _ => None,
                };
                let resp = match answer {
                    Some(v) => {
                        let b = v.to_string();
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                            b.len()
                        )
                    }
                    None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                };
                let _ = conn.write_all(resp.as_bytes());
            }
        });
        Server { url, thp, stop }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_and_recover() {
        let server = testserver::start(testserver::Keys::new());
        let adv = advertise(&server.url).unwrap();
        assert_eq!(adv.signers, vec![server.thp.clone()]);
        let (binding, key) = provision(&server.url, &server.thp).unwrap();
        assert_eq!(key.len(), COORD);
        // the same key every time (with a new blinding each time)
        assert_eq!(recover(&binding).unwrap(), key);
        assert_eq!(recover(&binding).unwrap(), key);
        // another server, or a changed C: not the key
        let other = testserver::start(testserver::Keys::new());
        let mut moved = binding.clone();
        moved.url = other.url.clone();
        assert!(recover(&moved).is_err(), "its kid is unknown there");
        let mut changed = binding.clone();
        changed.client = changed.server.clone();
        assert_ne!(recover(&changed).ok(), Some(key.clone()));
        // the server gone
        let url = server.url.clone();
        drop(server);
        drop(other);
        std::thread::sleep(Duration::from_millis(100));
        let mut gone = binding.clone();
        gone.url = url;
        assert!(matches!(recover(&gone), Err(TangError::Unreachable(_))));
    }

    #[test]
    fn keys_round_trip() {
        let keys = testserver::Keys::new();
        let again = testserver::Keys::from_bytes(&keys.to_bytes()).unwrap();
        assert_eq!(again.to_bytes(), keys.to_bytes());
        assert!(testserver::Keys::from_bytes(&[1, 2, 3]).is_none());
    }

    #[test]
    fn adverts_are_checked() {
        let server = testserver::start(testserver::Keys::new());
        // a thumbprint that is not the server's
        let err = provision(&server.url, "not-it").err().unwrap();
        assert_eq!(err, TangError::Untrusted(vec![server.thp.clone()]));
        // an advert whose signature does not match its signing key
        let mut keys = testserver::Keys::new();
        keys.forge = true;
        let forged = testserver::start(keys);
        assert_eq!(advertise(&forged.url).err().map(|e| e.code()), Some("tang_bad"));
    }

    /// a server to try the window with: `cargo test -p routedock-core --lib tang::tests::serve -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn serve() {
        // (the same keys and port each time: a way added with it opens again after a restart)
        let file = std::env::temp_dir().join("routedock-tang-test.keys");
        let keys = std::fs::read(&file).ok().and_then(|b| testserver::Keys::from_bytes(&b)).unwrap_or_else(|| {
            let k = testserver::Keys::new();
            std::fs::write(&file, k.to_bytes()).unwrap();
            k
        });
        let server = testserver::start_on(keys, 47500);
        println!("TANG {} {}", server.url, server.thp);
        std::thread::sleep(Duration::from_secs(600));
    }

    #[test]
    fn urls_and_thumbprints() {
        assert_eq!(clean_url(" tang.corp:7500/ ").as_deref(), Some("http://tang.corp:7500"));
        assert_eq!(clean_url("https://k.example").as_deref(), Some("https://k.example"));
        assert_eq!(clean_url("ftp://x"), None);
        assert_eq!(clean_url("http://"), None);
        // RFC 7638's example is RSA; this checks the member order and encoding for EC
        let j = Jwk { kty: "EC".into(), crv: CRV.into(), x: "AA".into(), y: "AQ".into() };
        let expect = b64u(
            ring::digest::digest(&ring::digest::SHA256, br#"{"crv":"P-521","kty":"EC","x":"AA","y":"AQ"}"#).as_ref(),
        );
        assert_eq!(j.thumbprint(), expect);
    }
}
