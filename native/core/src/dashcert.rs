//! The web dashboard's certificate: where it comes from (`web_ui_tls`: off, self-signed, files the user picked, or
//! Let's Encrypt), what it says (for the settings' "Read certificate"), and the TLS settings the server uses with it.

use rustls::ServerConfig;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// how long a self-signed certificate lasts by default (days; browsers accept longer ones only when the user trusts them)
pub const SELF_DAYS: u32 = 825;

/// what a certificate says
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CertInfo {
    pub subject: String,
    pub issuer: String,
    /// DNS names and IP addresses it is for
    pub names: Vec<String>,
    /// "YYYY-MM-DD HH:MM" (UTC)
    pub not_before: String,
    pub not_after: String,
    pub not_after_unix: i64,
    /// hex
    pub sha256: String,
    /// issued by itself: browsers warn unless the user trusts it, and do not use HTTP/3 with it
    pub self_signed: bool,
}

impl CertInfo {
    /// days until it runs out (negative: it has)
    pub fn days_left(&self) -> i64 {
        (self.not_after_unix - time::OffsetDateTime::now_utc().unix_timestamp()).div_euclid(86400)
    }

    pub fn to_json(&self) -> Value {
        serde_json::json!({"subject": self.subject, "issuer": self.issuer, "names": self.names,
            "not_before": self.not_before, "not_after": self.not_after, "days_left": self.days_left(),
            "sha256": self.sha256, "self_signed": self.self_signed})
    }
}

fn when(t: &x509_parser::time::ASN1Time) -> String {
    let d = t.to_datetime();
    format!("{:04}-{:02}-{:02} {:02}:{:02}", d.year(), d.month() as u8, d.day(), d.hour(), d.minute())
}

/// What the first certificate of a PEM file says
pub fn info_pem(pem: &str) -> Result<CertInfo, String> {
    let der = CertificateDer::pem_slice_iter(pem.as_bytes())
        .next()
        .ok_or_else(|| crate::i18n::tr("No certificate in the file"))?
        .map_err(|e| e.to_string())?;
    info_der(&der)
}

pub fn info_der(der: &[u8]) -> Result<CertInfo, String> {
    use sha2::Digest;
    use x509_parser::prelude::*;
    let (_, cert) = X509Certificate::from_der(der).map_err(|e| e.to_string())?;
    let mut names = vec![];
    if let Ok(Some(san)) = cert.subject_alternative_name() {
        for g in &san.value.general_names {
            match g {
                GeneralName::DNSName(n) => names.push(n.to_string()),
                GeneralName::IPAddress(b) => match b.len() {
                    4 => names.push(std::net::Ipv4Addr::from(<[u8; 4]>::try_from(*b).unwrap_or_default()).to_string()),
                    16 => {
                        names.push(std::net::Ipv6Addr::from(<[u8; 16]>::try_from(*b).unwrap_or_default()).to_string())
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }
    let cn = |n: &X509Name| n.iter_common_name().find_map(|a| a.as_str().ok().map(String::from)).unwrap_or_default();
    let subject = cn(cert.subject());
    if names.is_empty() && !subject.is_empty() {
        names.push(subject.clone());
    }
    let v = cert.validity();
    Ok(CertInfo {
        subject,
        issuer: crate::certinfo::issuer_of(der).unwrap_or_else(|| cn(cert.issuer())),
        names,
        not_before: when(&v.not_before),
        not_after: when(&v.not_after),
        not_after_unix: v.not_after.timestamp(),
        sha256: crate::util::hex(&sha2::Sha256::digest(der)),
        self_signed: cert.subject() == cert.issuer(),
    })
}

/// The names a self-signed certificate gets when the user gave none: localhost, this PC's addresses and its name
pub fn default_names() -> Vec<String> {
    let mut n = vec!["localhost".to_string(), "127.0.0.1".into()];
    let lan = crate::wg::local_lan_ip();
    if !lan.is_empty() && !n.contains(&lan) {
        n.push(lan);
    }
    if let Some(h) = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok().filter(|h| !h.is_empty())
    {
        n.push(h.to_lowercase());
    }
    n
}

/// the names from the setting (commas or spaces between them), or [`default_names`]
pub fn names_setting(text: &str) -> Vec<String> {
    let n: Vec<String> =
        text.split([',', ' ', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    if n.is_empty() { default_names() } else { n }
}

/// the same names in any order and case (a name taken out of the setting makes the certificate again too)
fn same_names(a: &[String], b: &[String]) -> bool {
    let set = |v: &[String]| v.iter().map(|n| n.to_ascii_lowercase()).collect::<std::collections::BTreeSet<_>>();
    set(a) == set(b)
}

/// A self-signed certificate for `names` (IP addresses become IP names), valid from yesterday for `days`
pub fn make_self_signed(names: &[String], days: u32) -> Result<(String, String), String> {
    use rcgen::{CertificateParams, DnType, IsCa, KeyPair, PKCS_ECDSA_P256_SHA256};
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(|e| e.to_string())?;
    let mut params = CertificateParams::new(names.to_vec()).map_err(|e| e.to_string())?;
    params.distinguished_name.push(
        DnType::CommonName,
        names.first().cloned().unwrap_or_else(|| format!("{} dashboard", crate::paths::APP_ID)),
    );
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(days.max(1) as i64);
    params.is_ca = IsCa::ExplicitNoCa;
    let cert = params.self_signed(&key).map_err(|e| e.to_string())?;
    Ok((cert.pem(), key.serialize_pem()))
}

/// where the dashboard keeps a certificate of its own (`self` or `acme`)
pub fn own_paths(dir: &Path, kind: &str) -> (PathBuf, PathBuf) {
    (dir.join(format!("dashboard-{kind}.crt")), dir.join(format!("dashboard-{kind}.key")))
}

/// A certificate and its key, as PEM text
#[derive(Clone, Debug, PartialEq)]
pub struct Pem {
    pub cert: String,
    pub key: String,
}

fn read_pair(cert: &Path, key: &Path) -> Result<Pem, String> {
    let r = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    // (the key: sealed by the app lock when it is ProxyDock's own)
    let k = crate::tls::read_key(key).map_err(|e| format!("{}: {e}", key.display()))?;
    Ok(Pem { cert: r(cert)?, key: k })
}

/// The certificate the settings ask for: None when HTTPS is off. A self-signed one is made (again) when it is
/// missing, runs out within 30 days, or no longer has the names asked for.
pub fn load(glob: &Map<String, Value>, dir: &Path) -> Result<Option<Pem>, String> {
    let s = |k: &str| glob.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    match s("web_ui_tls").as_str() {
        "self" => {
            let names = names_setting(&s("web_ui_cert_names"));
            let days = glob.get("web_ui_cert_days").and_then(Value::as_u64).unwrap_or(SELF_DAYS as u64) as u32;
            let (c, k) = own_paths(dir, "self");
            if let Ok(p) = read_pair(&c, &k)
                && let Ok(i) = info_pem(&p.cert)
                && i.days_left() > 30
                && same_names(&names, &i.names)
            {
                return Ok(Some(p));
            }
            let (cert, key) = make_self_signed(&names, days)?;
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            crate::tls::write_key(&k, &key).map_err(|e| e.to_string())?;
            std::fs::write(&c, &cert).map_err(|e| e.to_string())?;
            Ok(Some(Pem { cert, key }))
        }
        "files" => {
            let (c, k) = (s("web_ui_cert_file"), s("web_ui_key_file"));
            if c.is_empty() || k.is_empty() {
                return Err(crate::i18n::tr("Choose the certificate file and its key file"));
            }
            read_pair(Path::new(&c), Path::new(&k)).map(Some)
        }
        "acme" => {
            let (c, k) = own_paths(dir, "acme");
            if !c.exists() {
                return Err(crate::i18n::tr("No Let's Encrypt certificate yet: get one first"));
            }
            read_pair(&c, &k).map(Some)
        }
        _ => Ok(None),
    }
}

/// The TLS settings for a certificate: over TCP TLS 1.3 first and 1.2 for older clients (ECDHE and AEAD only,
/// ring's suites) with `alpn`; for QUIC (`quic`) TLS 1.3 alone, as QUIC needs.
pub fn server_config(pem: &Pem, alpn: &[&[u8]], quic: bool) -> Result<Arc<ServerConfig>, String> {
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(pem.cert.as_bytes())
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e}", crate::i18n::tr("Certificate")))?;
    if chain.is_empty() {
        return Err(crate::i18n::tr("No certificate in the file"));
    }
    let key = PrivateKeyDer::from_pem_slice(pem.key.as_bytes())
        .map_err(|e| format!("{}: {e}", crate::i18n::tr("Private key")))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let versions: &[&rustls::SupportedProtocolVersion] =
        if quic { &[&rustls::version::TLS13] } else { &[&rustls::version::TLS13, &rustls::version::TLS12] };
    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|e| e.to_string())?;
    cfg.alpn_protocols = alpn.iter().map(|a| a.to_vec()).collect();
    if quic {
        cfg.max_early_data_size = 0;
    }
    Ok(Arc::new(cfg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn self_signed_info_and_config() {
        let names = vec!["pd.example".to_string(), "192.168.0.5".into()];
        let (cert, key) = make_self_signed(&names, 30).unwrap();
        let i = info_pem(&cert).unwrap();
        assert_eq!(i.names, names);
        assert!(i.self_signed && (28..=30).contains(&i.days_left()), "{i:?}");
        assert_eq!(i.sha256.len(), 64);
        let pem = Pem { cert, key };
        assert_eq!(server_config(&pem, &[b"h2"], false).unwrap().alpn_protocols, [b"h2".to_vec()]);
        assert!(server_config(&pem, &[b"h3"], true).is_ok());
        assert!(server_config(&Pem { cert: "x".into(), key: pem.key.clone() }, &[], false).is_err());
    }

    #[test]
    fn load_makes_and_keeps_a_self_signed_pair() {
        let dir = std::env::temp_dir().join(format!("proxydock-dashcert-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let g = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(load(&g(json!({"web_ui_tls": "off"})), &dir).unwrap(), None);
        let on = g(json!({"web_ui_tls": "self", "web_ui_cert_names": "a.lan, 10.0.0.2"}));
        let first = load(&on, &dir).unwrap().unwrap();
        assert_eq!(load(&on, &dir).unwrap().unwrap(), first, "kept while it fits");
        let other = g(json!({"web_ui_tls": "self", "web_ui_cert_names": "b.lan"}));
        let second = load(&other, &dir).unwrap().unwrap();
        assert_ne!(second, first, "new names: made again");
        assert_eq!(info_pem(&second.cert).unwrap().names, ["b.lan"]);
        let fewer = g(json!({"web_ui_tls": "self", "web_ui_cert_names": "a.lan"}));
        load(&on, &dir).unwrap();
        assert_eq!(info_pem(&load(&fewer, &dir).unwrap().unwrap().cert).unwrap().names, ["a.lan"], "a name taken out");
        let same = g(json!({"web_ui_tls": "self", "web_ui_cert_names": "A.LAN"}));
        let kept = load(&fewer, &dir).unwrap().unwrap();
        assert_eq!(load(&same, &dir).unwrap().unwrap(), kept, "case does not count");
        assert!(load(&g(json!({"web_ui_tls": "acme"})), &dir).is_err());
        assert!(load(&g(json!({"web_ui_tls": "files"})), &dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
