//! Self-signed server certificates for HTTPS and Hysteria2 inbounds (Python: `tls.ensure_self_signed` and
//! `ProxyInstance.server_cert_paths`).

use serde_json::{Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Create `<directory>/<name>.crt` and `.key` if one of them is missing: ECDSA P-256, valid from yesterday for ten
/// years, for localhost / 127.0.0.1 / ::1, not a CA. Returns (certificate, key) paths.
pub fn ensure_self_signed(directory: &Path, name: &str) -> std::io::Result<(PathBuf, PathBuf)> {
    let cert_path = directory.join(format!("{name}.crt"));
    let key_path = directory.join(format!("{name}.key"));
    if cert_path.exists() && key_path.exists() {
        return Ok((cert_path, key_path));
    }
    std::fs::create_dir_all(directory)?;
    let (cert_pem, key_pem) = generate(name).map_err(std::io::Error::other)?;
    write_key(&key_path, &key_pem)?;
    std::fs::write(&cert_path, cert_pem)?;
    Ok((cert_path, key_path))
}

fn generate(name: &str) -> Result<(String, String), rcgen::Error> {
    use rcgen::{CertificateParams, DnType, IsCa, KeyPair, PKCS_ECDSA_P256_SHA256};
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    // IP strings become IP address names, the rest DNS names
    let mut params = CertificateParams::new(vec!["localhost".to_string(), "127.0.0.1".into(), "::1".into()])?;
    params.distinguished_name.push(DnType::CommonName, format!("{} {name}", crate::paths::APP_ID));
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(3650);
    params.is_ca = IsCa::ExplicitNoCa;
    // no serial set: rcgen derives one from the public key hash, unique per generated key
    let cert = params.self_signed(&key)?;
    Ok((cert.pem(), key.serialize_pem()))
}

/// a file only this user can read (Unix 0600; on Windows the profile folder already is private)
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)?.write_all(data)
}

/// how the app lock binds a private key file (`write_key`)
pub const KEY_WHAT: &str = "key";

fn is_key_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.ends_with(".key") || (name.starts_with("dashboard-acme-account-") && name.ends_with(".json"))
}

/// A private key (or ACME account) file of ProxyDock's own: sealed with the app lock's data key while the lock is
/// open, else plain (only this user can read it either way).
pub fn write_key(path: &Path, text: &str) -> std::io::Result<()> {
    write_key_with(path, text, crate::lock::open_keys().as_ref())
}

fn write_key_with(path: &Path, text: &str, keys: Option<&crate::lock::Keys>) -> std::io::Result<()> {
    match keys {
        Some(k) => write_private(path, crate::lock::seal_text(k, KEY_WHAT, text).as_bytes()),
        None => write_private(path, text.as_bytes()),
    }
}

/// The text of a key file `write_key` made (or a plain one); a sealed one needs the lock open.
pub fn read_key(path: &Path) -> std::io::Result<String> {
    read_key_with(path, crate::lock::open_keys().as_ref())
}

fn read_key_with(path: &Path, keys: Option<&crate::lock::Keys>) -> std::io::Result<String> {
    let text = std::fs::read_to_string(path)?;
    if !crate::lock::is_sealed(&text) {
        return Ok(text);
    }
    let keys = keys.ok_or_else(|| std::io::Error::other(crate::i18n::tr("ProxyDock is locked")))?;
    crate::lock::open_text(keys, KEY_WHAT, &text)
        .map(|t| t.to_string())
        .ok_or_else(|| std::io::Error::other(format!("{}: cannot be decrypted", path.display())))
}

/// The app lock turned on or off: every key file in `dir` sealed again with `to` (None: plain). Returns how many
/// could not be.
pub fn rewrite_keys(dir: &Path, from: Option<&crate::lock::Keys>, to: Option<&crate::lock::Keys>) -> usize {
    let mut failed = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        if !is_key_file(&path) {
            continue;
        }
        match read_key_with(&path, from) {
            Ok(text) => {
                if write_key_with(&path, &text, to).is_err() {
                    failed += 1;
                }
            }
            Err(_) => failed += 1,
        }
    }
    failed
}

/// The certificate a card's HTTPS / Hysteria2 inbound serves: the configured tls_cert / tls_key, else a
/// self-signed pair `proxy-<card id>` in the certificate folder (made on first use). A key the app lock sealed
/// comes back as its PEM text in place of the path (the engine gets it inline, never as a plain file).
pub fn server_cert_paths(proxy: &Value, cert_dir: &Path) -> std::io::Result<(String, String)> {
    let empty = Map::new();
    let ib = proxy["inbound"].as_object().unwrap_or(&empty);
    let s = |k: &str| ib.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let (cert, key) = (s("tls_cert"), s("tls_key"));
    if !cert.is_empty() && !key.is_empty() {
        return Ok((cert, key));
    }
    let id = proxy["id"].as_str().unwrap_or("");
    let (c, k) = ensure_self_signed(cert_dir, &format!("proxy-{id}"))?;
    let sealed = std::fs::read_to_string(&k).is_ok_and(|t| crate::lock::is_sealed(&t));
    let key = if sealed { read_key(&k)? } else { k.display().to_string() };
    Ok((c.display().to_string(), key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_once_and_keeps() {
        let dir = std::env::temp_dir().join(format!("proxydock-tls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (c, k) = ensure_self_signed(&dir, "proxy-x").unwrap();
        let pem = std::fs::read_to_string(&c).unwrap();
        assert!(pem.starts_with("-----BEGIN CERTIFICATE-----"));
        assert!(std::fs::read_to_string(&k).unwrap().starts_with("-----BEGIN PRIVATE KEY-----"));
        ensure_self_signed(&dir, "proxy-x").unwrap();
        assert_eq!(std::fs::read_to_string(&c).unwrap(), pem, "an existing pair is kept");
        let p = serde_json::json!({"id": "abc", "inbound": {"tls_cert": "", "tls_key": ""}});
        assert!(server_cert_paths(&p, &dir).unwrap().0.ends_with("proxy-abc.crt"));
        let p = serde_json::json!({"id": "abc", "inbound": {"tls_cert": "a.crt", "tls_key": "a.key"}});
        assert_eq!(server_cert_paths(&p, &dir).unwrap(), ("a.crt".into(), "a.key".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_lock_seals_and_restores_keys() {
        let dir = std::env::temp_dir().join(format!("proxydock-tls-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pw = crate::lock::Secret::Password(zeroize::Zeroizing::new("password1".into()));
        let (_, keys, _) = crate::lock::Vault::create(&pw, 12, Default::default()).unwrap();
        let key = dir.join("proxy-a.key");
        let account = dir.join("dashboard-acme-account-production.json");
        write_key_with(&key, "-----BEGIN PRIVATE KEY-----\nabc", None).unwrap();
        write_key_with(&account, "{\"id\":\"x\"}", None).unwrap();
        std::fs::write(dir.join("proxy-a.crt"), "cert").unwrap();
        assert_eq!(rewrite_keys(&dir, None, Some(&keys)), 0);
        let text = std::fs::read_to_string(&key).unwrap();
        assert!(crate::lock::is_sealed(&text) && !text.contains("abc"));
        assert!(crate::lock::is_sealed(&std::fs::read_to_string(&account).unwrap()));
        assert_eq!(std::fs::read_to_string(dir.join("proxy-a.crt")).unwrap(), "cert", "certificates stay");
        assert!(read_key_with(&key, None).is_err(), "locked: no key");
        assert_eq!(read_key_with(&key, Some(&keys)).unwrap(), "-----BEGIN PRIVATE KEY-----\nabc");
        assert_eq!(rewrite_keys(&dir, Some(&keys), None), 0);
        assert_eq!(std::fs::read_to_string(&key).unwrap(), "-----BEGIN PRIVATE KEY-----\nabc");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
