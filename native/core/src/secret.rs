//! Password storage (Python: `config._dpapi`, `_seal`, `_unseal`). On Windows the secret fields are saved as
//! `<field>_dpapi` = base64 of a DPAPI blob for the current user. Elsewhere they are saved as `<field>_sealed` =
//! base64 of ChaCha20-Poly1305 with a key the system keeps for the user ([`key`]: the macOS Keychain, the Linux
//! Secret Service), or a key file only the user can read where there is none.

use serde_json::{Map, Value};

// (built everywhere, so its tests run on every system; used outside Windows)
#[cfg_attr(windows, allow(dead_code))]
mod key;

/// the system store's secrets for the app lock's fingerprint / Touch ID way (hello.rs)
#[cfg(not(windows))]
pub use key::{forget_named, named as named_secret};

/// Fields saved encrypted (subscription URLs carry tokens, the server list has passwords).
pub const SECRET_FIELDS: [&str; 18] = [
    "password",
    // (VLESS, VMess and TUIC sign in with it: a password by another name)
    "uuid",
    // (the same of a VLESS, VMess, Trojan, TUIC or AnyTLS server card, and REALITY's key)
    "srv_uuid",
    "srv_password",
    "reality_private_key",
    "ss_password",
    // (ShadowTLS has its password in there)
    "ss_plugin_opts",
    "hy2_password",
    "hy2_obfs_password",
    "wg_private_key",
    "wg_preshared_key",
    "wg_peers",
    "ovpn_pki",
    "ovpn_peers",
    "sub_url",
    "sub_servers",
    "ssh_private_key",
    "ssh_key_passphrase",
];

/// The global settings saved encrypted: the secret paths of the dashboard's and the subscription's addresses (who
/// knows the address gets in)
pub const GLOBAL_SECRET_FIELDS: [&str; 2] = ["web_ui_secret", "sub_serve_secret"];

/// What the field's encrypted copy is called in the file
#[cfg(windows)]
const SUFFIX: &str = "_dpapi";
#[cfg(not(windows))]
const SUFFIX: &str = "_sealed";

/// Encrypting failed (Windows: the DPAPI error code; elsewhere: why there is no key)
#[derive(Debug)]
pub struct DpapiError(pub String);

#[cfg(windows)]
fn dpapi(data: &[u8], protect: bool) -> Result<Vec<u8>, DpapiError> {
    use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    use std::ptr::{null, null_mut};
    let ok = unsafe {
        if protect {
            CryptProtectData(&input, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(&input, null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        }
    };
    if ok == 0 {
        return Err(DpapiError(format!("DPAPI error {}", unsafe { GetLastError() })));
    }
    let out = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe { LocalFree(output.pbData as _) };
    Ok(out)
}

#[cfg(windows)]
pub fn protect(plain: &str) -> Result<String, DpapiError> {
    use base64::Engine;
    Ok(base64::engine::general_purpose::STANDARD.encode(dpapi(plain.as_bytes(), true)?))
}

#[cfg(windows)]
pub fn unprotect(encoded: &str) -> Option<String> {
    use base64::Engine;
    let blob = base64::engine::general_purpose::STANDARD.decode(encoded.trim()).ok()?;
    String::from_utf8(dpapi(&blob, false).ok()?).ok()
}

#[cfg(not(windows))]
pub fn protect(plain: &str) -> Result<String, DpapiError> {
    key::seal(plain.as_bytes()).map_err(DpapiError)
}

#[cfg(not(windows))]
pub fn unprotect(encoded: &str) -> Option<String> {
    String::from_utf8(key::open(encoded.trim())?).ok()
}

/// A secret that could not be decrypted (another user / PC): left empty, the user enters it again.
#[derive(Debug, Clone, PartialEq)]
pub struct Undecryptable {
    pub field: String,
}

/// Saved dict -> plain dict. Returns (dict, legacy, failures); legacy = a secret was stored unencrypted (the file
/// should be saved again so it gets encrypted).
pub fn unseal(d: &Value) -> (Value, bool, Vec<Undecryptable>) {
    unseal_fields(d, &SECRET_FIELDS)
}

/// [`unseal`] for other fields than a block's
pub fn unseal_fields(d: &Value, fields: &[&str]) -> (Value, bool, Vec<Undecryptable>) {
    let Value::Object(map) = d else { return (d.clone(), false, vec![]) };
    let mut out = map.clone();
    let mut legacy = false;
    let mut failed = vec![];
    for k in fields {
        // (the other system's copy cannot be read here: it counts as undecryptable)
        let other = if cfg!(windows) { "_sealed" } else { "_dpapi" };
        let foreign = out.shift_remove(&format!("{k}{other}"));
        let enc =
            out.shift_remove(&format!("{k}{SUFFIX}")).or(foreign.filter(truthy).map(|_| Value::String("-".into())));
        match enc {
            Some(Value::String(s)) if !s.is_empty() => match unprotect(&s) {
                Some(p) => {
                    out.insert(k.to_string(), Value::String(p));
                }
                None => {
                    failed.push(Undecryptable { field: k.to_string() });
                    out.insert(k.to_string(), Value::String(String::new()));
                }
            },
            _ => {
                if out.get(*k).is_some_and(truthy) {
                    legacy = true;
                }
            }
        }
    }
    (Value::Object(out), legacy, failed)
}

/// Plain dict -> dict to save: the secret fields become `<field>_dpapi` (Windows) / `<field>_sealed`.
pub fn seal(d: &Map<String, Value>) -> Result<Map<String, Value>, DpapiError> {
    seal_fields(d, &SECRET_FIELDS)
}

/// [`seal`] for other fields than a block's
pub fn seal_fields(d: &Map<String, Value>, fields: &[&str]) -> Result<Map<String, Value>, DpapiError> {
    let mut out = d.clone();
    for k in fields {
        if let Some(v) = out.shift_remove(*k) {
            let plain = v.as_str().unwrap_or("");
            let enc = if plain.is_empty() { String::new() } else { protect(plain)? };
            out.insert(format!("{k}{SUFFIX}"), Value::String(enc));
        }
    }
    Ok(out)
}

/// Python truthiness of a JSON value
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn seal_then_unseal_round_trips() {
        let plain = json!({"type": "shadowsocks", "ss_password": "비밀 pass", "password": "",
            "uuid": "b831381d-6324-4d53-ad4f-8cda48b30811"});
        let sealed = seal(plain.as_object().unwrap()).unwrap();
        assert!(sealed.get("ss_password").is_none());
        let f = |k: &str| sealed[&format!("{k}{SUFFIX}")].clone();
        assert!(sealed.get("uuid").is_none() && f("uuid") != json!(""));
        assert_ne!(f("ss_password"), json!(""));
        assert_eq!(f("password"), json!(""));
        let (back, legacy, failed) = unseal(&Value::Object(sealed));
        assert!(!legacy && failed.is_empty());
        assert_eq!(back["ss_password"], json!("비밀 pass"));
        assert_eq!(back["uuid"], json!("b831381d-6324-4d53-ad4f-8cda48b30811"));
    }

    #[test]
    fn plain_secret_is_legacy() {
        let (_, legacy, _) = unseal(&json!({"password": "x"}));
        assert!(legacy);
    }

    #[test]
    fn foreign_blob_is_reported_and_emptied() {
        let (back, _, failed) = unseal(&json!({format!("password{SUFFIX}"): "AAAA"}));
        assert_eq!(failed, vec![Undecryptable { field: "password".into() }]);
        assert_eq!(back["password"], json!(""));
        // the other system's copy (a settings folder carried over): asked for again, not dropped silently
        let other = if cfg!(windows) { "uuid_sealed" } else { "uuid_dpapi" };
        let (back, _, failed) = unseal(&json!({other: "AAAA", "password_dpapi": "", "password_sealed": ""}));
        assert_eq!(failed, vec![Undecryptable { field: "uuid".into() }]);
        assert_eq!(back["uuid"], json!(""));
    }
}
