//! The key that seals the secret fields outside Windows (where DPAPI keeps it instead).
//!
//! It is 32 random bytes the system keeps for the user: the login Keychain on macOS, the Secret Service (GNOME
//! Keyring, KWallet) through `secret-tool` on Linux. Where there is no such store (no `secret-tool`, a session
//! without a keyring) and with PROXYDOCK_HOME (tests, a portable copy) it is `secret.key` in the settings folder,
//! readable by the user only: then the passwords are not in the settings file itself, so a copy of only that file
//! does not give them away.
//!
//! Sealed form: base64 of version (1) | 12-byte nonce | ChaCha20-Poly1305 ciphertext and tag. Opening tries every
//! key there is (the store's, then the file's), so a store that was locked once and a file key made then still
//! open what each sealed.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};

use crate::sync::Locked;

const VERSION: u8 = 1;
/// the name of the key in the system's store
const SERVICE: &str = "ProxyDock";
const ACCOUNT: &str = "settings-key";
const FILE: &str = "secret.key";

type Key = [u8; 32];

/// the keys of each settings folder: the one new secrets are sealed with first
static KEYS: Mutex<Vec<(PathBuf, Vec<Key>)>> = Mutex::new(Vec::new());

fn keys() -> Result<Vec<Key>, String> {
    let dir = crate::paths::app_dir();
    // (held while a key is made, so one process makes one)
    let mut cache = KEYS.locked();
    if let Some((_, k)) = cache.iter().find(|(d, _)| *d == dir) {
        return Ok(k.clone());
    }
    let k = load(&dir)?;
    cache.push((dir, k.clone()));
    Ok(k)
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0u8; N];
    SystemRandom::new().fill(&mut b).map_err(|_| "no secure random source".to_string())?;
    Ok(b)
}

fn decode(text: &str) -> Option<Key> {
    let raw = base64::engine::general_purpose::STANDARD.decode(text.trim()).ok()?;
    raw.try_into().ok()
}

fn encode(k: &Key) -> String {
    base64::engine::general_purpose::STANDARD.encode(k)
}

fn load(dir: &Path) -> Result<Vec<Key>, String> {
    if cfg!(test) {
        // (unit tests: never the user's keychain or settings folder)
        return Ok(vec![random()?]);
    }
    let file = dir.join(FILE);
    let from_file = std::fs::read_to_string(&file).ok().and_then(|t| decode(&t));
    let portable = std::env::var_os("PROXYDOCK_HOME").is_some_and(|p| !p.is_empty());
    let mut keys = vec![];
    if !portable {
        match store::get(ACCOUNT) {
            Ok(Some(k)) => keys.push(k),
            // the first time: a new key in the store (not when a file key already sealed the secrets)
            Ok(None) if from_file.is_none() && store::set(ACCOUNT, &encode(&random()?)).is_ok() => {
                // (what is there now: another process may have stored its own at the same moment)
                keys.extend(store::get(ACCOUNT).ok().flatten());
            }
            // locked, not running, not installed: the key file
            _ => {}
        }
    }
    match from_file {
        Some(k) => keys.push(k),
        None if keys.is_empty() => keys.push(make_file(dir, &file)?),
        None => {}
    }
    Ok(keys)
}

/// A new key file only the user can read (the one another process made at the same moment, if it was first)
fn make_file(dir: &Path, file: &Path) -> Result<Key, String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let k = random()?;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    match o.open(file) {
        Ok(mut f) => {
            f.write_all(encode(&k).as_bytes()).map_err(|e| e.to_string())?;
            Ok(k)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // (it may still be being written)
            for _ in 0..20 {
                if let Some(k) = std::fs::read_to_string(file).ok().and_then(|t| decode(&t)) {
                    return Ok(k);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(format!("{} is not a key", file.display()))
        }
        Err(e) => Err(e.to_string()),
    }
}

/// A 32-byte secret the system's store keeps for the user under `name` (made the first time); for the app lock's
/// fingerprint / Touch ID way, given out only after the system checked the finger. No file fallback: None when there
/// is no store.
pub fn named(name: &str) -> Result<zeroize::Zeroizing<Key>, String> {
    if let Some(k) = store::get(name)? {
        return Ok(zeroize::Zeroizing::new(k));
    }
    store::set(name, &encode(&random()?))?;
    store::get(name)?.map(zeroize::Zeroizing::new).ok_or_else(|| "the system's store did not keep the key".into())
}

/// Forget a [`named`] secret (one that is not there is fine).
pub fn forget_named(name: &str) {
    store::remove(name);
}

fn cipher(k: &Key) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, k).expect("a 32-byte key"))
}

pub fn seal(plain: &[u8]) -> Result<String, String> {
    let keys = keys()?;
    let nonce: [u8; NONCE_LEN] = random()?;
    let mut data = plain.to_vec();
    cipher(&keys[0])
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from([VERSION]), &mut data)
        .map_err(|_| "sealing failed".to_string())?;
    let mut out = vec![VERSION];
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&data);
    Ok(base64::engine::general_purpose::STANDARD.encode(out))
}

/// None: not sealed by any key here (another user or computer, a lost key)
pub fn open(sealed: &str) -> Option<Vec<u8>> {
    let raw = base64::engine::general_purpose::STANDARD.decode(sealed).ok()?;
    if raw.len() < 1 + NONCE_LEN || raw[0] != VERSION {
        return None;
    }
    let nonce: [u8; NONCE_LEN] = raw[1..1 + NONCE_LEN].try_into().ok()?;
    keys().ok()?.iter().find_map(|k| {
        let mut data = raw[1 + NONCE_LEN..].to_vec();
        let n = Nonce::assume_unique_for_key(nonce);
        cipher(k).open_in_place(n, Aad::from([VERSION]), &mut data).ok().map(|p| p.to_vec())
    })
}

#[cfg(target_os = "macos")]
mod store {
    use super::{Key, SERVICE, decode};
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    /// errSecItemNotFound
    const NOT_FOUND: i32 = -25300;

    pub fn get(account: &str) -> Result<Option<Key>, String> {
        match get_generic_password(SERVICE, account) {
            Ok(v) => Ok(std::str::from_utf8(&v).ok().and_then(decode)),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn set(account: &str, key: &str) -> Result<(), String> {
        set_generic_password(SERVICE, account, key.as_bytes()).map_err(|e| e.to_string())
    }

    pub fn remove(account: &str) {
        let _ = delete_generic_password(SERVICE, account);
    }
}

#[cfg(not(target_os = "macos"))]
mod store {
    //! `secret-tool` (libsecret): the key goes in on stdin, never on the command line
    use super::{Key, SERVICE, decode};
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// (the keyring may ask the user to unlock it)
    const WAIT: Duration = Duration::from_secs(60);

    /// (exit code, stdout, stderr)
    fn run(args: &[&str], input: Option<&str>) -> Result<(i32, String, String), String> {
        let mut c = Command::new("secret-tool")
            .args(args)
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        if let (Some(text), Some(mut w)) = (input, c.stdin.take()) {
            w.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        }
        let until = Instant::now() + WAIT;
        let status = loop {
            if let Some(s) = c.try_wait().map_err(|e| e.to_string())? {
                break s;
            }
            if Instant::now() > until {
                let _ = c.kill();
                let _ = c.wait();
                return Err("secret-tool did not answer".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let (mut out, mut err) = (String::new(), String::new());
        if let Some(mut o) = c.stdout.take() {
            let _ = o.read_to_string(&mut out);
        }
        if let Some(mut e) = c.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        Ok((status.code().unwrap_or(-1), out, err))
    }

    fn place(account: &str) -> [&str; 4] {
        ["application", SERVICE, "name", account]
    }

    pub fn get(account: &str) -> Result<Option<Key>, String> {
        let (code, out, err) = run(&[&["lookup"][..], &place(account)].concat(), None)?;
        match code {
            0 => Ok(decode(&out)),
            // (not found: no output at all; anything else said why it failed)
            _ if err.trim().is_empty() => Ok(None),
            _ => Err(err.trim().to_string()),
        }
    }

    pub fn set(account: &str, key: &str) -> Result<(), String> {
        let label = format!("--label=ProxyDock {}", account.replace('-', " "));
        let (code, _, err) = run(&[&["store", &label][..], &place(account)].concat(), Some(key))?;
        if code == 0 { Ok(()) } else { Err(err.trim().to_string()) }
    }

    pub fn remove(account: &str) {
        let _ = run(&[&["clear"][..], &place(account)].concat(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_opens_and_tampered_does_not() {
        let s = seal("비밀 pass".as_bytes()).unwrap();
        assert_ne!(s, seal("비밀 pass".as_bytes()).unwrap(), "a new nonce each time");
        assert_eq!(open(&s).unwrap(), "비밀 pass".as_bytes());
        let mut raw = base64::engine::general_purpose::STANDARD.decode(&s).unwrap();
        *raw.last_mut().unwrap() ^= 1;
        assert!(open(&base64::engine::general_purpose::STANDARD.encode(raw)).is_none());
        assert!(open("AAAA").is_none() && open("-").is_none());
    }

    #[test]
    fn a_key_file_is_made_once_and_private() {
        let dir = std::env::temp_dir().join(format!("pd-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join(FILE);
        let a = make_file(&dir, &file).unwrap();
        assert_eq!(make_file(&dir, &file).unwrap(), a, "the one already there");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
