//! The app lock (Settings > App lock and security): the settings are encrypted with a data key, and every way to
//! unlock them (password, PIN, recovery phrase, the OS account) keeps its own copy of that key, wrapped with a key
//! made from what the user gives (a key slot, as LUKS and KeePassXC do). Adding or removing a way never re-encrypts
//! the settings.
//!
//! `lock.json` beside the settings holds the slots, the lock policy and the failure count. The settings file itself
//! becomes `{"proxydock-vault": 1, "data": base64(nonce | ChaCha20-Poly1305 ciphertext and tag)}`.
//!
//! Roles: every slot wraps the data key; a slot that may change settings also wraps the admin key. While the admin
//! lock is off every slot can (unlocking is enough); turning it on keeps the admin key only in the slots chosen as
//! the admin's, so the people who only open the app cannot change its settings. The recovery phrase is always one of
//! the admin's.
//!
//! What it does not do: someone who can run their own code as this user can copy the files and attack the password
//! offline (Argon2id makes each guess cost ~0.3 s and 64 MiB; a PIN is also tied to this OS account), or delete them
//! (losing the settings). The failure limit and wiping stop a person at the keyboard, not a copied file.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::sync::Locked;

/// the lock's file in the settings folder
pub const FILE: &str = "lock.json";
const VERSION: i64 = 1;
/// the key that marks an encrypted file
const SEALED_TAG: &str = "proxydock-vault";

/// Argon2id cost of passwords and PINs: 64 MiB, 3 passes (about 0.3 s here); kept in each slot so it can grow
#[cfg(not(test))]
pub(crate) const KDF: (u32, u32, u32) = (64 * 1024, 3, 1);
#[cfg(test)]
pub(crate) const KDF: (u32, u32, u32) = (256, 1, 1);

/// failures allowed before each try must wait
const FREE_TRIES: u32 = 5;

pub type Key = Zeroizing<[u8; 32]>;

pub(crate) fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

pub(crate) fn unb64(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(s.trim()).ok()
}

pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    SystemRandom::new().fill(&mut b).expect("the system has a secure random source");
    b
}

fn new_key() -> Key {
    Zeroizing::new(random())
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// [`seal_raw`] in base64
pub(crate) fn seal_bytes(key: &[u8; 32], plain: &[u8], aad: &[u8]) -> String {
    b64(&seal_raw(key, plain, aad))
}

pub(crate) fn open_bytes(key: &[u8; 32], sealed: &str, aad: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    open_raw(key, &unb64(sealed)?, aad)
}

/// nonce | ciphertext and tag of `plain` under `key`, bound to `aad`
pub(crate) fn seal_raw(key: &[u8; 32], plain: &[u8], aad: &[u8]) -> Vec<u8> {
    let k = LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, key).expect("32-byte key"));
    let nonce: [u8; NONCE_LEN] = random();
    let mut buf = plain.to_vec();
    k.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad), &mut buf)
        .expect("sealing a small buffer");
    let mut out = nonce.to_vec();
    out.extend_from_slice(&buf);
    zeroize::Zeroize::zeroize(&mut buf);
    out
}

pub(crate) fn open_raw(key: &[u8; 32], raw: &[u8], aad: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    if raw.len() < NONCE_LEN + 16 {
        return None;
    }
    let (nonce, rest) = raw.split_at(NONCE_LEN);
    let k = LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, key).ok()?);
    let mut buf = Zeroizing::new(rest.to_vec());
    let n = k.open_in_place(Nonce::try_assume_unique_for_key(nonce).ok()?, Aad::from(aad), &mut buf).ok()?.len();
    buf.truncate(n);
    Some(buf)
}

/// HKDF-SHA256 of `ikm` with `salt` for one purpose
fn hkdf(ikm: &[u8], salt: &[u8], info: &str) -> Key {
    struct Len32;
    impl ring::hkdf::KeyType for Len32 {
        fn len(&self) -> usize {
            32
        }
    }
    let prk = ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA256, salt).extract(ikm);
    let info = [info.as_bytes()];
    let okm = prk.expand(&info, Len32).expect("32 bytes is a valid HKDF length");
    let mut out = new_key();
    okm.fill(&mut out[..]).expect("32 bytes is a valid HKDF length");
    out
}

pub(crate) fn argon2id(secret: &[u8], salt: &[u8], (m, t, p): (u32, u32, u32)) -> Result<Key, String> {
    let params = argon2::Params::new(m, t, p, Some(32)).map_err(|e| e.to_string())?;
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut out = new_key();
    a.hash_password_into(secret, salt, &mut out[..]).map_err(|e| e.to_string())?;
    Ok(out)
}

// ---------------------------------------------------------------------------------------------------------------
// What the user gives

/// The kinds of slot. Portable ones open the settings on another PC too; the others are tied to this OS account.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Password,
    /// 6-12 digits, tied to this OS account (DPAPI / Keychain / Secret Service)
    Pin,
    /// the BIP39 phrase shown once
    Recovery,
    /// no input: opens on this OS account alone (unlock at sign-in)
    Os,
    /// a file's contents (made here, or any file the user picks): carried on a USB stick, say
    KeyFile,
    /// Windows Hello's signature (face, fingerprint or Hello PIN; hello.rs)
    Hello,
    /// no input: opens the data alone while this PC is on a network that meets the slot's conditions (trustnet.rs)
    Network,
    /// a FIDO2 security key's hmac-secret (seckey/fido.rs); the credential's ID is in the slot
    Fido2,
    /// a YubiKey's HMAC-SHA1 challenge-response, slot 2 (seckey/yubikey.rs)
    Yubikey,
    /// a passkey that gives no secret (a phone's): its signature is checked, the key is in the OS store
    /// (seckey/passkey.rs); this PC only
    Passkey,
    /// no input: opens the data alone while the company's Tang key server answers (tang.rs); this PC only
    Tang,
}

impl Kind {
    pub const ALL: [Kind; 11] = [
        Kind::Password,
        Kind::Pin,
        Kind::Recovery,
        Kind::Os,
        Kind::KeyFile,
        Kind::Hello,
        Kind::Network,
        Kind::Fido2,
        Kind::Yubikey,
        Kind::Passkey,
        Kind::Tang,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Password => "password",
            Kind::Pin => "pin",
            Kind::Recovery => "recovery",
            Kind::Os => "os",
            Kind::KeyFile => "keyfile",
            Kind::Hello => "hello",
            Kind::Network => "network",
            Kind::Fido2 => "fido2",
            Kind::Yubikey => "yubikey",
            Kind::Passkey => "passkey",
            Kind::Tang => "tang",
        }
    }

    /// opens by itself, with nobody there (only the data: the window and the panel stay locked)
    pub fn automatic(self) -> bool {
        matches!(self, Kind::Os | Kind::Network | Kind::Tang)
    }

    /// opens only the data, never holds the admin key (it opens with nobody there, away from the OS account's
    /// own sign-in)
    pub fn data_only(self) -> bool {
        matches!(self, Kind::Network | Kind::Tang)
    }

    pub fn from_name(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == s)
    }

    /// opens the settings on another computer or account too
    pub fn portable(self) -> bool {
        matches!(self, Kind::Password | Kind::Recovery | Kind::KeyFile | Kind::Fido2 | Kind::Yubikey)
    }
}

/// What the user typed (wiped from memory when dropped)
pub enum Secret {
    Password(Zeroizing<String>),
    Pin(Zeroizing<String>),
    Recovery(Zeroizing<String>),
    Os,
    /// the key file's contents
    KeyFile(Zeroizing<Vec<u8>>),
    /// Hello's signature
    Hello(Zeroizing<Vec<u8>>),
    /// a new trusted network slot's conditions (opening one goes through [`Vault::open_network`])
    Network(crate::trustnet::Rules),
    /// a FIDO2 key's answer and the credential that made it
    Fido2 {
        cred: Vec<u8>,
        answer: Zeroizing<Vec<u8>>,
    },
    /// a YubiKey's answer
    Yubikey(Zeroizing<Vec<u8>>),
    /// a new passkey: its credential and public key
    PasskeyNew {
        cred: Vec<u8>,
        key: Vec<u8>,
    },
    /// a passkey's signature; `challenge` is the core's own (set by the controller, never taken from the window)
    Passkey(PasskeyProof),
    /// the company key server's binding and the key it gives
    Tang {
        binding: crate::tang::Binding,
        key: Zeroizing<Vec<u8>>,
    },
}

/// what a passkey signed
pub struct PasskeyProof {
    pub cred: Vec<u8>,
    pub auth: Vec<u8>,
    pub client: Vec<u8>,
    pub sig: Vec<u8>,
    pub challenge: Vec<u8>,
}

impl Secret {
    pub fn kind(&self) -> Kind {
        match self {
            Secret::Password(_) => Kind::Password,
            Secret::Pin(_) => Kind::Pin,
            Secret::Recovery(_) => Kind::Recovery,
            Secret::Os => Kind::Os,
            Secret::KeyFile(_) => Kind::KeyFile,
            Secret::Hello(_) => Kind::Hello,
            Secret::Network(_) => Kind::Network,
            Secret::Fido2 { .. } => Kind::Fido2,
            Secret::Yubikey(_) => Kind::Yubikey,
            Secret::PasskeyNew { .. } | Secret::Passkey(_) => Kind::Passkey,
            Secret::Tang { .. } => Kind::Tang,
        }
    }

    /// a passkey's signature is checked against this challenge
    pub fn set_challenge(&mut self, challenge: &[u8]) {
        if let Secret::Passkey(p) = self {
            p.challenge = challenge.to_vec();
        }
    }

    /// From a kind's name and what the window sent: the text typed ("" for os), a key file's path, Hello's
    /// signature in base64, a network's conditions as JSON. None when the kind is unknown or that cannot be read.
    pub fn of(kind: &str, text: &str) -> Option<Secret> {
        let t = Zeroizing::new(text.to_string());
        Some(match Kind::from_name(kind)? {
            Kind::Password => Secret::Password(t),
            Kind::Pin => Secret::Pin(t),
            Kind::Recovery => Secret::Recovery(t),
            Kind::Os => Secret::Os,
            Kind::KeyFile => Secret::KeyFile(read_keyfile(Path::new(text)).ok()?),
            Kind::Hello => Secret::Hello(Zeroizing::new(unb64(text)?)),
            Kind::Network => Secret::Network(serde_json::from_str(text).ok()?),
            Kind::Fido2 => {
                let (cred, answer) = text.split_once(':')?;
                Secret::Fido2 { cred: unb64(cred)?, answer: Zeroizing::new(unb64(answer)?) }
            }
            Kind::Yubikey => Secret::Yubikey(Zeroizing::new(unb64(text)?)),
            // "new:cred:key" when adding, "cred:auth:client:sig" when unlocking (base64 each)
            Kind::Passkey => {
                let parts: Vec<&str> = text.split(':').collect();
                match parts[..] {
                    ["new", cred, key] => Secret::PasskeyNew { cred: unb64(cred)?, key: unb64(key)? },
                    [cred, auth, client, sig] => Secret::Passkey(PasskeyProof {
                        cred: unb64(cred)?,
                        auth: unb64(auth)?,
                        client: unb64(client)?,
                        sig: unb64(sig)?,
                        challenge: Vec::new(),
                    }),
                    _ => return None,
                }
            }
            // {"binding": ..., "key": base64}
            Kind::Tang => {
                let v: serde_json::Value = serde_json::from_str(text).ok()?;
                let binding = serde_json::from_value(v["binding"].clone()).ok()?;
                Secret::Tang { binding, key: Zeroizing::new(unb64(v["key"].as_str()?)?) }
            }
        })
    }
}

/// the largest key file read (a photo is fine; a film is not)
pub const KEYFILE_MAX: u64 = 16 * 1024 * 1024;
/// the smallest (fewer bytes would be guessable)
pub const KEYFILE_MIN: usize = 16;

/// a key file's contents
pub fn read_keyfile(path: &Path) -> std::io::Result<Zeroizing<Vec<u8>>> {
    if std::fs::metadata(path)?.len() > KEYFILE_MAX {
        return Err(std::io::Error::other("the key file is larger than 16 MiB"));
    }
    Ok(Zeroizing::new(std::fs::read(path)?))
}

/// Make a new key file at `path`: 64 random bytes as text (opens the settings; anyone who has it can).
pub fn new_keyfile(path: &Path) -> std::io::Result<()> {
    let bytes: Zeroizing<[u8; 64]> = Zeroizing::new(random());
    let text = Zeroizing::new(format!(
        "RouteDock key file: it opens the app lock. Keep it safe and do not edit it.\n{}\n",
        b64(&bytes[..])
    ));
    write_private(path, text.as_bytes())
}

/// shortest password allowed (the window also rates its strength)
pub const MIN_PASSWORD: usize = 8;

/// why a new password / PIN cannot be used
pub fn check_new(secret: &Secret) -> Result<(), &'static str> {
    match secret {
        Secret::Password(p) if p.chars().count() < MIN_PASSWORD => Err("password_short"),
        Secret::Pin(p) if !(6..=12).contains(&p.len()) || !p.bytes().all(|b| b.is_ascii_digit()) => Err("pin_digits"),
        Secret::KeyFile(b) if b.len() < KEYFILE_MIN => Err("keyfile_small"),
        Secret::Fido2 { cred, answer } if cred.is_empty() || answer.len() < 16 => Err("bad_input"),
        Secret::Yubikey(r) if r.len() < 16 => Err("bad_input"),
        Secret::PasskeyNew { cred, key }
            if cred.is_empty() || key.len() != crate::seckey::passkey::KEY_LEN || key[0] != 4 =>
        {
            Err("bad_input")
        }
        // (a signature is not a way to add)
        Secret::Passkey(_) => Err("bad_input"),
        Secret::Tang { binding, key } if key.len() < 32 || crate::tang::clean_url(&binding.url).is_none() => {
            Err("bad_input")
        }
        Secret::Network(r) => r.clean().map(|_| ()),
        _ => Ok(()),
    }
}

/// recovery phrase lengths offered (128, 192, 256 bits)
pub const RECOVERY_WORDS: [u32; 3] = [12, 18, 24];

/// a new recovery phrase of `words` words (12, 18 or 24)
pub fn new_recovery(words: u32) -> Zeroizing<String> {
    let bytes = match words {
        18 => 24,
        24 => 32,
        _ => 16,
    };
    let entropy: Zeroizing<[u8; 32]> = Zeroizing::new(random());
    let m = bip39::Mnemonic::from_entropy(&entropy[..bytes]).expect("16/24/32 bytes are valid BIP39 entropy");
    Zeroizing::new(m.to_string())
}

/// the phrase's entropy: words are matched without case and extra spaces; None when a word is unknown or the
/// checksum is wrong (a typo)
fn recovery_entropy(phrase: &str) -> Option<Zeroizing<Vec<u8>>> {
    let clean = Zeroizing::new(phrase.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>().join(" "));
    let m = bip39::Mnemonic::parse_in(bip39::Language::English, clean.as_str()).ok()?;
    Some(Zeroizing::new(m.to_entropy()))
}

/// whether a recovery phrase is well formed (known words, right checksum), for the window's hint
pub fn recovery_valid(phrase: &str) -> bool {
    recovery_entropy(phrase).is_some()
}

/// the English BIP39 words starting with `prefix` (the recovery field's completion)
pub fn recovery_words(prefix: &str) -> Vec<&'static str> {
    bip39::Language::English.words_by_prefix(&prefix.to_lowercase()).iter().take(8).copied().collect()
}

// ---------------------------------------------------------------------------------------------------------------
// The file

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Slot {
    pub id: String,
    pub kind: String,
    /// the user's name for it ("" = the kind's name)
    #[serde(default)]
    pub label: String,
    pub salt: String,
    /// Argon2id memory (KiB), passes, lanes (password and PIN)
    #[serde(default)]
    pub kdf: (u32, u32, u32),
    /// the OS account's part (PIN, os): base64 of 32 random bytes, protected like the secret fields
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub os: String,
    /// the data key
    pub wrapped: String,
    /// the admin key (slots that may change settings)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub admin: String,
    /// a trusted network slot's conditions (trustnet::Rules as JSON); bound into its encryption, so changing them
    /// in the file breaks the slot
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub net: String,
    /// a FIDO2 or passkey slot's credential ID (base64; not secret), bound into its encryption too
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cred: String,
    /// a passkey slot's public key (base64 SEC1), bound into its encryption too
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// a Tang slot's binding (JSON of [`crate::tang::Binding`]), bound into its encryption too
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tang: String,
    #[serde(default)]
    pub created: i64,
}

impl Slot {
    pub fn kind(&self) -> Option<Kind> {
        Kind::from_name(&self.kind)
    }

    pub fn is_admin(&self) -> bool {
        !self.admin.is_empty()
    }

    fn aad(&self, what: &str) -> Vec<u8> {
        let mut a = format!("{}|{}|{what}", self.id, self.kind);
        for extra in [&self.net, &self.cred, &self.key, &self.tang] {
            if !extra.is_empty() {
                a.push('|');
                a.push_str(extra);
            }
        }
        a.into_bytes()
    }

    /// a trusted network slot's conditions
    pub fn rules(&self) -> Option<crate::trustnet::Rules> {
        serde_json::from_str(&self.net).ok()
    }

    /// a Tang slot's key server binding
    pub fn binding(&self) -> Option<crate::tang::Binding> {
        serde_json::from_str(&self.tang).ok()
    }
}

/// When to lock and what happens on failures (in the file so it applies before unlocking; signed with the data key)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Policy {
    /// lock again when the window opens (otherwise only at start, idle and OS lock)
    pub lock_on_open: bool,
    /// lock after this many idle minutes (0 = never)
    pub idle_minutes: u32,
    /// lock when the OS session locks or sleeps
    pub lock_on_os_lock: bool,
    /// minutes a confirmed change lets the next ones through
    pub grace_minutes: u32,
    /// wipe the settings after this many failures in a row (0 = never)
    pub wipe_after: u32,
    /// at sign-in: "prompt" asks, "os" opens with the OS account (an os slot)
    pub autostart: String,
    /// the second step (a TOTP code): "" off, "unlock" after every way, "change" only to confirm changes
    // (left out while off: the signature of a lock file made before it still matches)
    #[serde(skip_serializing_if = "String::is_empty")]
    pub otp: String,
    /// the way the tray's panel offers first (a slot's id; "" or a slot gone: the first in the list)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tray_slot: String,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            lock_on_open: true,
            idle_minutes: 10,
            lock_on_os_lock: true,
            grace_minutes: 5,
            wipe_after: 0,
            autostart: "prompt".into(),
            otp: String::new(),
            tray_slot: String::new(),
        }
    }
}

pub const IDLE_CHOICES: [u32; 5] = [0, 5, 10, 15, 30];
pub const WIPE_CHOICES: [u32; 4] = [0, 5, 10, 20];

impl Policy {
    /// a policy with every value in range
    pub fn clean(mut self) -> Policy {
        self.idle_minutes = self.idle_minutes.min(24 * 60);
        self.grace_minutes = self.grace_minutes.min(60);
        if self.wipe_after != 0 {
            self.wipe_after = self.wipe_after.clamp(3, 100);
        }
        if self.autostart != "os" {
            self.autostart = "prompt".into();
        }
        if !matches!(self.otp.as_str(), "unlock" | "change") {
            self.otp = String::new();
        }
        if self.tray_slot.len() > 64 {
            self.tray_slot.clear();
        }
        self
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Vault {
    pub version: i64,
    /// the admin lock: only admin slots may change settings
    #[serde(default)]
    pub admin_separate: bool,
    pub slots: Vec<Slot>,
    #[serde(default)]
    pub policy: Policy,
    /// failures in a row and until when the next try must wait (unix seconds)
    #[serde(default)]
    pub fails: u32,
    #[serde(default)]
    pub wait_until: i64,
    /// HMAC of the policy and roles with a key made from the data key
    #[serde(default)]
    pub mac: String,
    /// what the lock screen needs before the settings open (language, theme, sizes: nothing secret)
    #[serde(default)]
    pub ui: serde_json::Map<String, Value>,
    /// the second step's TOTP secret (base32), encrypted with the data key ("" = none)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub otp: String,
    /// the last code's time step: a code is taken once
    #[serde(default)]
    pub otp_last: i64,
}

/// what a TOTP secret is sealed as
const OTP_WHAT: &str = "lock-otp";

/// the global settings kept readable in the lock file for the lock screen
pub const UI_KEYS: [&str; 5] = ["language", "tech_terms", "theme", "ui_scale", "text_size"];

pub fn path_in(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// whether the settings in `dir` are locked (a lock file is there)
pub fn enabled_in(dir: &Path) -> bool {
    path_in(dir).exists()
}

#[derive(Debug, PartialEq)]
pub enum UnlockError {
    /// wait this many seconds before the next try
    Wait(i64),
    /// wrong; `left` tries before the settings are wiped (None = no limit)
    Wrong { left: Option<u32> },
    /// too many failures: the settings were wiped
    Wiped,
    /// no slot of that kind
    NoSlot,
    /// the file cannot be read or written
    File(String),
}

impl Vault {
    pub fn load(dir: &Path) -> Result<Vault, String> {
        let text = std::fs::read_to_string(path_in(dir)).map_err(|e| e.to_string())?;
        let v: Vault = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        if v.version > VERSION {
            return Err(format!("lock file version {} (newer than this RouteDock)", v.version));
        }
        Ok(v)
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        write_private(&path_in(dir), text.as_bytes()).map_err(|e| e.to_string())
    }

    /// A new lock: a data key and an admin key, the recovery phrase (`words` words) and the first way to unlock.
    /// Returns the vault, the keys and the phrase to show once.
    pub fn create(first: &Secret, words: u32, policy: Policy) -> Result<(Vault, Keys, Zeroizing<String>), String> {
        if matches!(first, Secret::Recovery(_)) {
            return Err("the first way cannot be the recovery phrase".into());
        }
        check_new(first).map_err(String::from)?;
        let keys = Keys { data: new_key(), admin: Some(new_key()), slot: String::new() };
        let mut v = Vault {
            version: VERSION,
            admin_separate: false,
            slots: vec![],
            policy: policy.clean(),
            fails: 0,
            wait_until: 0,
            mac: String::new(),
            ui: Default::default(),
            otp: String::new(),
            otp_last: 0,
        };
        let phrase = new_recovery(words);
        v.add(&keys, &Secret::Recovery(phrase.clone()), "", true)?;
        v.add(&keys, first, "", true)?;
        v.sign(&keys);
        Ok((v, keys, phrase))
    }

    pub fn has(&self, kind: Kind) -> bool {
        self.slots.iter().any(|s| s.kind() == Some(kind))
    }

    /// Add a way to unlock. `admin`: it may change settings (with the admin lock on, that needs the admin key; with
    /// it off the new way gets the admin key whenever `keys` has it). Returns the new slot's id.
    pub fn add(&mut self, keys: &Keys, secret: &Secret, label: &str, admin: bool) -> Result<String, String> {
        if !matches!(secret, Secret::Recovery(_)) {
            check_new(secret).map_err(String::from)?;
        }
        if secret.kind() == Kind::Os && self.has(Kind::Os) {
            return Err("already unlocks with the OS account".into());
        }
        if secret.kind() == Kind::Hello && self.has(Kind::Hello) {
            return Err("already unlocks with Windows Hello".into());
        }
        if let Secret::Fido2 { cred, .. } | Secret::PasskeyNew { cred, .. } = secret
            && self.slots.iter().any(|s| s.cred == b64(cred))
        {
            return Err("key_added".into());
        }
        // (with the admin lock off every slot may change settings: it gets the admin key when it is open here;
        // a trusted network never does: it only opens the data)
        let admin = admin && !secret.kind().data_only();
        let admin_key = match (admin || (!self.admin_separate && !secret.kind().data_only()), &keys.admin) {
            (true, Some(k)) => Some(k),
            (true, None) if self.admin_separate || secret.kind() == Kind::Recovery => {
                return Err("admin_needed".into());
            }
            _ => None,
        };
        let salt: [u8; 16] = random();
        let mut slot = Slot {
            id: crate::ids::new_id(),
            kind: secret.kind().name().into(),
            label: label.trim().chars().take(40).collect(),
            salt: b64(&salt),
            kdf: if matches!(secret.kind(), Kind::Password | Kind::Pin) { KDF } else { (0, 0, 0) },
            os: String::new(),
            wrapped: String::new(),
            admin: String::new(),
            net: String::new(),
            cred: String::new(),
            key: String::new(),
            tang: String::new(),
            created: now(),
        };
        if let Secret::Fido2 { cred, .. } = secret {
            slot.cred = b64(cred);
        }
        if let Secret::PasskeyNew { cred, key } = secret {
            slot.cred = b64(cred);
            slot.key = b64(key);
        }
        if let Secret::Tang { binding, .. } = secret {
            if self.slots.iter().any(|s| s.binding().is_some_and(|b| b.url == binding.url)) {
                return Err("already unlocks with that key server".into());
            }
            slot.tang = serde_json::to_string(binding).map_err(|e| e.to_string())?;
        }
        if let Secret::Network(r) = secret {
            slot.net = serde_json::to_string(&r.clean().map_err(String::from)?).map_err(|e| e.to_string())?;
        }
        if matches!(secret.kind(), Kind::Pin | Kind::Os | Kind::Network | Kind::Passkey | Kind::Tang) {
            let part: Zeroizing<[u8; 32]> = Zeroizing::new(random());
            slot.os = crate::secret::protect(&b64(&part[..])).map_err(|e| e.0)?;
        }
        let kek = derive(&slot, secret).ok_or("the OS account's key cannot be read")?;
        slot.wrapped = seal_bytes(&kek, &keys.data[..], &slot.aad("data"));
        if let Some(a) = admin_key {
            slot.admin = seal_bytes(&kek, &a[..], &slot.aad("admin"));
        }
        let id = slot.id.clone();
        self.slots.push(slot);
        self.sign(keys);
        Ok(id)
    }

    /// Remove a way. The recovery phrase cannot be removed (only made again), and one other way must stay; with the
    /// admin lock on, one admin way besides the phrase too.
    pub fn remove(&mut self, keys: &Keys, id: &str) -> Result<(), String> {
        let Some(i) = self.slots.iter().position(|s| s.id == id) else { return Err("no such slot".into()) };
        if self.slots[i].kind() == Some(Kind::Recovery) {
            return Err("recovery_kept".into());
        }
        let others: Vec<&Slot> = self.slots.iter().filter(|s| s.id != id && s.kind() != Some(Kind::Recovery)).collect();
        if !others.iter().any(|s| s.kind().is_some_and(|k| !k.automatic())) {
            return Err("last_way".into());
        }
        if self.admin_separate && !others.iter().any(|s| s.is_admin()) {
            return Err("last_admin_way".into());
        }
        self.slots.remove(i);
        self.sign(keys);
        Ok(())
    }

    /// Give a way another name ("" = the kind's name). The name is not part of the slot's encryption.
    pub fn rename(&mut self, keys: &Keys, id: &str, label: &str) -> Result<(), String> {
        let Some(slot) = self.slots.iter_mut().find(|s| s.id == id) else { return Err("no such slot".into()) };
        slot.label = label.trim().chars().take(40).collect();
        self.sign(keys);
        Ok(())
    }

    /// The ways in the order of `ids` (the first is offered first); any not named keep their order after them.
    pub fn reorder(&mut self, keys: &Keys, ids: &[String]) {
        let at = |s: &Slot| ids.iter().position(|i| *i == s.id).unwrap_or(usize::MAX);
        // (a stable sort: the ones not named stay as they were)
        self.slots.sort_by_key(at);
        self.sign(keys);
    }

    /// A new recovery phrase in place of the old one (which stops working). Needs the admin key.
    pub fn renew_recovery(&mut self, keys: &Keys, words: u32) -> Result<Zeroizing<String>, String> {
        if keys.admin.is_none() {
            return Err("admin_needed".into());
        }
        let phrase = new_recovery(words);
        let old: Vec<String> =
            self.slots.iter().filter(|s| s.kind() == Some(Kind::Recovery)).map(|s| s.id.clone()).collect();
        self.add(keys, &Secret::Recovery(phrase.clone()), "", true)?;
        self.slots.retain(|s| !old.contains(&s.id));
        self.sign(keys);
        Ok(phrase)
    }

    /// Turn the admin lock on or off. On: only the slots in `admins` (and the recovery phrase) keep the admin key,
    /// and at least one of them is not the phrase. Off: the roles stay as they are but are no longer asked for
    /// (their keys are not known here, so a slot without the admin key cannot get it back without its secret).
    pub fn set_admin_separate(&mut self, keys: &Keys, on: bool, admins: &[String]) -> Result<(), String> {
        if keys.admin.is_none() {
            return Err("admin_needed".into());
        }
        if on {
            let keep = |s: &Slot| s.kind() == Some(Kind::Recovery) || admins.contains(&s.id);
            if !self.slots.iter().any(|s| s.kind() != Some(Kind::Recovery) && admins.contains(&s.id) && s.is_admin()) {
                return Err("last_admin_way".into());
            }
            if !self.slots.iter().any(|s| !keep(s)) {
                return Err("no_user_way".into());
            }
            for s in &mut self.slots {
                if !keep(s) {
                    s.admin.clear();
                }
            }
        }
        self.admin_separate = on;
        self.sign(keys);
        Ok(())
    }

    /// whether `keys` may change settings here
    pub fn may_change(&self, keys: &Keys) -> bool {
        !self.admin_separate || keys.admin.is_some()
    }

    /// what the signature covers: the roles, the admin lock and the policy
    fn signed_text(&self) -> String {
        let roles: Vec<Value> = self.slots.iter().map(|s| json!([s.id, s.kind, s.is_admin()])).collect();
        json!({"admin_separate": self.admin_separate, "policy": self.policy, "roles": roles}).to_string()
    }

    fn mac_of(&self, keys: &Keys) -> String {
        let k = hkdf(&keys.data[..], b"proxydock-lock", "policy-mac");
        b64(hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &k[..]), self.signed_text().as_bytes()).as_ref())
    }

    pub fn sign(&mut self, keys: &Keys) {
        self.mac = self.mac_of(keys);
    }

    /// whether the policy and roles are as the app last wrote them (not changed in the file by hand)
    pub fn signed_by(&self, keys: &Keys) -> bool {
        let k = hkdf(&keys.data[..], b"proxydock-lock", "policy-mac");
        let tag = unb64(&self.mac).unwrap_or_default();
        hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, &k[..]), self.signed_text().as_bytes(), &tag).is_ok()
    }

    /// Whether a code is asked after a way opened `keys`: `change` for a confirmation of a change. Never after the
    /// recovery phrase (the phone may be what was lost). A secret there, or a policy that does not match its
    /// signature, asks for it whatever the policy says (the file edited to skip it).
    pub fn otp_needed(&self, keys: &Keys, change: bool) -> bool {
        if self.slots.iter().any(|s| s.id == keys.slot && s.kind() == Some(Kind::Recovery)) {
            return false;
        }
        match self.policy.otp.as_str() {
            "unlock" => true,
            "change" => change,
            _ => !self.otp.is_empty() || !self.signed_by(keys),
        }
    }

    /// the second step's secret (None: none, or not this data key's)
    pub fn otp_secret(&self, keys: &Keys) -> Option<Zeroizing<Vec<u8>>> {
        if self.otp.is_empty() {
            return None;
        }
        crate::totp::unbase32(&open_text(keys, OTP_WHAT, &self.otp)?)
    }

    /// Turn the second step on with `secret` (asked as `when`: "unlock" or "change"), or off with None.
    pub fn set_otp(&mut self, keys: &Keys, secret: Option<&[u8]>, when: &str) {
        match secret {
            Some(sec) => {
                self.otp = seal_text(keys, OTP_WHAT, &crate::totp::base32(sec));
                self.policy.otp = if when == "change" { "change" } else { "unlock" }.into();
            }
            None => {
                self.otp.clear();
                self.policy.otp.clear();
            }
        }
        self.otp_last = 0;
        self.sign(keys);
    }

    /// seconds to wait before the next try (0 = now)
    pub fn wait_left(&self, at: i64) -> i64 {
        (self.wait_until - at).max(0)
    }

    /// Try to open the keys with `secret` (no file is touched; see [`attempt`]).
    pub fn open(&self, secret: &Secret) -> Result<Keys, UnlockError> {
        match secret {
            Secret::Network(_) => Err(UnlockError::NoSlot),
            // (only the slot of the credential that answered)
            Secret::Fido2 { cred, .. } | Secret::Passkey(PasskeyProof { cred, .. }) => {
                let id = b64(cred);
                self.open_slots(secret, |s| s.cred == id)
            }
            // (a new passkey has signed nothing; a key server's key comes through [`Vault::open_tang`])
            Secret::PasskeyNew { .. } | Secret::Tang { .. } => Err(UnlockError::NoSlot),
            _ => self.open_slots(secret, |_| true),
        }
    }

    /// the credentials of one kind of key slot (asked for at unlock)
    pub fn creds_of(&self, kind: Kind) -> Vec<String> {
        self.slots.iter().filter(|s| s.kind() == Some(kind)).map(|s| s.cred.clone()).collect()
    }

    /// the FIDO2 credentials the lock knows
    pub fn fido_creds(&self) -> Vec<String> {
        self.creds_of(Kind::Fido2)
    }

    /// Open the data with a trusted network slot whose conditions the networks now meet (never the admin key).
    /// the key server bindings of the Tang slots, by slot ID (asked by the controller off its thread)
    pub fn tang_bindings(&self) -> Vec<(String, crate::tang::Binding)> {
        self.slots.iter().filter_map(|s| Some((s.id.clone(), s.binding()?))).collect()
    }

    /// Open the data with the key a key server gave for slot `id` (only the data: no admin key).
    pub fn open_tang(&self, id: &str, key: Zeroizing<Vec<u8>>) -> Result<Keys, UnlockError> {
        let Some(binding) = self.slots.iter().find(|s| s.id == id).and_then(|s| s.binding()) else {
            return Err(UnlockError::NoSlot);
        };
        self.open_slots(&Secret::Tang { binding, key }, |s| s.id == id)
    }

    pub fn open_network(&self, now: &crate::trustnet::Facts) -> Result<Keys, UnlockError> {
        let secret = Secret::Network(Default::default());
        self.open_slots(&secret, |s| s.rules().is_some_and(|r| r.matches(now)))
    }

    fn open_slots(&self, secret: &Secret, take: impl Fn(&Slot) -> bool) -> Result<Keys, UnlockError> {
        let mut any = false;
        for s in self.slots.iter().filter(|s| s.kind() == Some(secret.kind()) && take(s)) {
            any = true;
            let Some(kek) = derive(s, secret) else { continue };
            let Some(data) = open_bytes(&kek, &s.wrapped, &s.aad("data")) else { continue };
            let Some(data) = key_of(&data) else { continue };
            let admin = if s.admin.is_empty() {
                None
            } else {
                open_bytes(&kek, &s.admin, &s.aad("admin")).as_deref().and_then(|b| key_of(b))
            };
            return Ok(Keys { data, admin, slot: s.id.clone() });
        }
        Err(if any { UnlockError::Wrong { left: None } } else { UnlockError::NoSlot })
    }

    /// the wait after `fails` failures in a row: none for the first five, then 30 s doubling up to an hour
    pub fn backoff(fails: u32) -> i64 {
        if fails < FREE_TRIES { 0 } else { (30i64 << (fails - FREE_TRIES).min(7)).min(3600) }
    }
}

fn key_of(b: &[u8]) -> Option<Key> {
    let arr: [u8; 32] = b.try_into().ok()?;
    Some(Zeroizing::new(arr))
}

/// the key that wraps a slot's copies, from what the user gave
fn derive(slot: &Slot, secret: &Secret) -> Option<Key> {
    let salt = unb64(&slot.salt)?;
    let os_part = || -> Option<Zeroizing<Vec<u8>>> {
        let text = Zeroizing::new(crate::secret::unprotect(&slot.os)?);
        unb64(&text).map(Zeroizing::new)
    };
    match secret {
        Secret::Password(p) => argon2id(p.as_bytes(), &salt, slot.kdf).ok(),
        Secret::Pin(p) => {
            let stretched = argon2id(p.as_bytes(), &salt, slot.kdf).ok()?;
            let mut ikm = Zeroizing::new(stretched.to_vec());
            ikm.extend_from_slice(&os_part()?);
            Some(hkdf(&ikm, &salt, "pin"))
        }
        Secret::Recovery(phrase) => Some(hkdf(&recovery_entropy(phrase)?, &salt, "recovery")),
        Secret::Os => Some(hkdf(&os_part()?, &salt, "os")),
        Secret::KeyFile(bytes) => {
            let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
            Some(hkdf(digest.as_ref(), &salt, "keyfile"))
        }
        Secret::Hello(sig) => Some(hkdf(sig, &salt, "hello")),
        Secret::Network(_) => Some(hkdf(&os_part()?, &salt, "network")),
        Secret::Fido2 { answer, .. } => Some(hkdf(answer, &salt, "fido2")),
        Secret::Yubikey(r) => Some(hkdf(r, &salt, "yubikey")),
        Secret::PasskeyNew { .. } => Some(hkdf(&os_part()?, &salt, "passkey")),
        Secret::Tang { key, .. } => {
            let mut ikm = Zeroizing::new(key.to_vec());
            ikm.extend_from_slice(&os_part()?);
            Some(hkdf(&ikm, &salt, "tang"))
        }
        Secret::Passkey(p) => {
            let key = unb64(&slot.key)?;
            if !crate::seckey::passkey::verify(&key, &p.auth, &p.client, &p.sig, &p.challenge) {
                return None;
            }
            Some(hkdf(&os_part()?, &salt, "passkey"))
        }
    }
}

/// The opened keys: the data key, the admin key when the slot may change settings, and which slot opened them
pub struct Keys {
    pub data: Key,
    pub admin: Option<Key>,
    pub slot: String,
}

impl Clone for Keys {
    fn clone(&self) -> Keys {
        Keys { data: self.data.clone(), admin: self.admin.clone(), slot: self.slot.clone() }
    }
}

/// One try at unlocking the settings in `dir`, with the failure count, the wait and the wipe kept in the file.
/// `wipe` removes the settings (called when the policy's limit is reached).
pub fn attempt(dir: &Path, secret: &Secret, at: i64, wipe: impl FnOnce()) -> Result<Keys, UnlockError> {
    let mut v = Vault::load(dir).map_err(UnlockError::File)?;
    let wait = v.wait_left(at);
    if wait > 0 {
        return Err(UnlockError::Wait(wait));
    }
    match v.open(secret) {
        Ok(keys) => {
            if v.fails != 0 || v.wait_until != 0 {
                v.fails = 0;
                v.wait_until = 0;
                v.save(dir).map_err(UnlockError::File)?;
            }
            Ok(keys)
        }
        // (no slot of that kind is not a guess: not counted)
        Err(UnlockError::NoSlot) => Err(UnlockError::NoSlot),
        Err(_) => Err(failed(v, dir, at, wipe)),
    }
}

/// a wrong try counted: the wait, or the wipe at the policy's limit
fn failed(mut v: Vault, dir: &Path, at: i64, wipe: impl FnOnce()) -> UnlockError {
    v.fails += 1;
    let limit = v.policy.wipe_after;
    if limit > 0 && v.fails >= limit {
        wipe();
        let _ = std::fs::remove_file(path_in(dir));
        return UnlockError::Wiped;
    }
    v.wait_until = at + Vault::backoff(v.fails);
    if let Err(e) = v.save(dir) {
        return UnlockError::File(e);
    }
    UnlockError::Wrong { left: (limit > 0).then(|| limit - v.fails) }
}

/// The second step after a way opened `keys`: the code typed, counted like a way (a wrong code waits and can wipe).
/// No secret to check it with (the file edited) is [`UnlockError::NoSlot`]: only the recovery phrase opens then.
pub fn otp_attempt(dir: &Path, keys: &Keys, code: &str, at: i64, wipe: impl FnOnce()) -> Result<(), UnlockError> {
    let mut v = Vault::load(dir).map_err(UnlockError::File)?;
    let wait = v.wait_left(at);
    if wait > 0 {
        return Err(UnlockError::Wait(wait));
    }
    let Some(secret) = v.otp_secret(keys) else { return Err(UnlockError::NoSlot) };
    match crate::totp::verify(&secret, code, at, v.otp_last) {
        Some(step) => {
            v.otp_last = step;
            v.fails = 0;
            v.wait_until = 0;
            v.save(dir).map_err(UnlockError::File)
        }
        None => Err(failed(v, dir, at, wipe)),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The open keys of this process, and the encrypted files

/// the keys while the settings are open (None while locked or when there is no lock)
static OPEN: Mutex<Option<Keys>> = Mutex::new(None);

/// Once the lock is in use: the open keys' memory is kept out of the page file / swap (VirtualLock, mlock), and on
/// Linux and macOS the process leaves no core dump that could hold them. Best effort: a refusal only means less
/// protection, not a failure.
pub fn harden_memory() {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        let at = std::ptr::addr_of!(OPEN) as *const u8;
        let len = std::mem::size_of_val(&OPEN);
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::System::Memory::VirtualLock(at as *const _, len);
        }
        #[cfg(unix)]
        unsafe {
            libc::mlock(at as *const libc::c_void, len);
            let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &none);
        }
    });
}

pub fn set_open(keys: Option<Keys>) {
    *OPEN.locked() = keys;
}

/// the open keys (a copy, wiped when dropped)
pub fn open_keys() -> Option<Keys> {
    OPEN.locked().clone()
}

pub fn is_open() -> bool {
    OPEN.locked().is_some()
}

/// whether a file's text is an encrypted one
pub fn is_sealed(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with('{') && t.contains(SEALED_TAG) && sealed_data(text).is_some()
}

fn sealed_data(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    v.get(SEALED_TAG)?.as_i64()?;
    v.get("data")?.as_str().map(String::from)
}

/// `plain` encrypted with the data key, as a file's text; `what` binds it to one use (a file cannot stand in for
/// another)
pub fn seal_text(keys: &Keys, what: &str, plain: &str) -> String {
    let data = seal_bytes(&keys.data, plain.as_bytes(), what.as_bytes());
    json!({SEALED_TAG: 1, "data": data}).to_string()
}

/// an encrypted file's text opened with the data key (None: not sealed, another key, or changed)
pub fn open_text(keys: &Keys, what: &str, text: &str) -> Option<Zeroizing<String>> {
    let plain = open_bytes(&keys.data, &sealed_data(text)?, what.as_bytes())?;
    String::from_utf8(plain.to_vec()).ok().map(Zeroizing::new)
}

/// Write a file only the user can read, through `<file>.tmp` (replaced in one step).
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_file_name(format!("{}.tmp", path.file_name().and_then(|n| n.to_str()).unwrap_or("file")));
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    }
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

// ---------------------------------------------------------------------------------------------------------------
// Debug builds only: skip the lock while developing. In release builds none of this (not even the variables'
// names) is compiled in; `release_has_no_bypass` checks it.

/// ROUTEDOCK_LOCK=off (debug builds): the lock screens are skipped
pub fn dev_skip_screens() -> bool {
    #[cfg(debug_assertions)]
    {
        std::env::var("ROUTEDOCK_LOCK").is_ok_and(|v| v == "off")
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

/// ROUTEDOCK_DEV_UNLOCK=<password> (debug builds): the settings open with it at start
pub fn dev_unlock_password() -> Option<Zeroizing<String>> {
    #[cfg(debug_assertions)]
    {
        std::env::var("ROUTEDOCK_DEV_UNLOCK").ok().filter(|v| !v.is_empty()).map(Zeroizing::new)
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// whether this build can skip the lock at all (shown as a red banner when it does)
pub const DEV_BYPASS_BUILT: bool = cfg!(debug_assertions);

/// The pause of the automatic locks, kept across a restart of the app but not of the computer: the data key under
/// the OS account's store, bound to this boot (Windows: also sealed for this logon session, which a restart or a
/// sign-out ends). The end time is inside, so it cannot be moved by editing the file.
pub const PAUSE_FILE: &str = "lock-pause.json";

/// the longest pause: 30 days (a pause "until turned back on" has no end: `until` 0)
pub const PAUSE_MAX_SECS: i64 = 30 * 86400;

/// this boot of the computer (None where it cannot be told: the pause then does not outlive the app)
fn boot_session() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok().map(|s| s.trim().to_string())
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("sysctl").args(["-n", "kern.bootsessionuuid"]).output().ok()?;
        let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!id.is_empty()).then_some(id)
    }
    #[cfg(windows)]
    {
        // (the logon session's own key: CryptProtectMemory below)
        Some("logon".into())
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// Windows: the key sealed with the logon session's key (gone after a sign-out or a restart); elsewhere as it is
fn session_seal(key: &[u8; 32], seal: bool) -> Option<Key> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Cryptography::{
            CRYPTPROTECTMEMORY_SAME_LOGON, CryptProtectMemory, CryptUnprotectMemory,
        };
        let mut out = Zeroizing::new(*key);
        // (32 bytes: a whole number of the 16-byte blocks it needs)
        let ok = unsafe {
            if seal {
                CryptProtectMemory(out.as_mut_ptr().cast(), 32, CRYPTPROTECTMEMORY_SAME_LOGON)
            } else {
                CryptUnprotectMemory(out.as_mut_ptr().cast(), 32, CRYPTPROTECTMEMORY_SAME_LOGON)
            }
        };
        (ok != 0).then_some(out)
    }
    #[cfg(not(windows))]
    {
        let _ = seal;
        Some(Zeroizing::new(*key))
    }
}

/// Keep the pause (until `until`, Unix seconds; 0 = until turned back on) for a restart of the app.
pub fn save_pause(dir: &Path, keys: &Keys, until: i64) -> Result<(), String> {
    let boot = boot_session().ok_or("this system cannot tell its boots apart")?;
    let sealed = session_seal(&keys.data, true).ok_or("the logon session could not seal the key")?;
    let inner = Zeroizing::new(
        json!({"v": 1, "key": b64(&sealed[..]), "slot": keys.slot, "until": until, "boot": boot}).to_string(),
    );
    let blob = crate::secret::protect(&inner).map_err(|e| e.0)?;
    write_private(&dir.join(PAUSE_FILE), json!({"pause": blob}).to_string().as_bytes()).map_err(|e| e.to_string())
}

/// The pause kept by `save_pause`, if it is for this boot, has not ended and its key opens this vault: the keys
/// (the data key alone) and its end. Anything else removes the file.
pub fn load_pause(dir: &Path, vault: &Vault) -> Option<(Keys, i64)> {
    let path = dir.join(PAUSE_FILE);
    let text = std::fs::read_to_string(&path).ok()?;
    let found = (|| {
        let outer: Value = serde_json::from_str(&text).ok()?;
        let inner = Zeroizing::new(crate::secret::unprotect(outer["pause"].as_str()?)?);
        let v: Value = serde_json::from_str(&inner).ok()?;
        let until = v["until"].as_i64()?;
        if v["boot"].as_str()? != boot_session()? || (until != 0 && until <= now()) || until > now() + PAUSE_MAX_SECS {
            return None;
        }
        let raw = Zeroizing::new(unb64(v["key"].as_str()?)?);
        let sealed: [u8; 32] = raw.as_slice().try_into().ok()?;
        let keys = Keys { data: session_seal(&sealed, false)?, admin: None, slot: v["slot"].as_str()?.to_string() };
        // (the policy's signature is made with the data key: a wrong key, or a changed lock file, does not pass)
        vault.signed_by(&keys).then_some((keys, until))
    })();
    if found.is_none() {
        clear_pause(dir);
    }
    found
}

pub fn clear_pause(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(PAUSE_FILE));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pw(s: &str) -> Secret {
        Secret::Password(Zeroizing::new(s.into()))
    }

    fn pin(s: &str) -> Secret {
        Secret::Pin(Zeroizing::new(s.into()))
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("routedock-lock-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn security_keys() {
        use crate::seckey::yubikey::{self, SoftKey};
        let (mut v, keys, _) = Vault::create(&pw("correct horse"), 12, Policy::default()).unwrap();
        // two FIDO2 keys: each opens only through its own credential's slot
        let fido =
            |cred: &[u8], answer: &[u8]| Secret::Fido2 { cred: cred.to_vec(), answer: Zeroizing::new(answer.to_vec()) };
        v.add(&keys, &fido(b"cred-one", &[1u8; 32]), "", true).unwrap();
        v.add(&keys, &fido(b"cred-two", &[2u8; 32]), "", true).unwrap();
        assert_eq!(v.fido_creds(), vec![b64(b"cred-one"), b64(b"cred-two")]);
        assert_eq!(v.open(&fido(b"cred-two", &[2u8; 32])).unwrap().data, keys.data);
        assert_eq!(v.open(&fido(b"cred-one", &[2u8; 32])).err(), Some(UnlockError::Wrong { left: None }));
        assert_eq!(v.open(&fido(b"cred-three", &[1u8; 32])).err(), Some(UnlockError::NoSlot), "not this lock's");
        assert_eq!(v.add(&keys, &fido(b"cred-one", &[9u8; 32]), "", true).err().as_deref(), Some("key_added"));
        let text = format!("{}:{}", b64(b"cred-one"), b64(&[1u8; 32]));
        assert!(Secret::of("fido2", &text).is_some() && Secret::of("fido2", "nope").is_none());
        // the credential ID changed in the file: the slot no longer opens
        let mut forged = v.clone();
        forged.slots.iter_mut().find(|s| s.kind() == Some(Kind::Fido2)).unwrap().cred = b64(b"cred-xxx");
        assert!(forged.open(&fido(b"cred-xxx", &[1u8; 32])).is_err());

        // a YubiKey: its answer to the fixed challenge
        let answer = |secret: &[u8]| {
            let r =
                yubikey::exchange(&mut SoftKey::new(secret), yubikey::CMD_HMAC_SLOT2, yubikey::CHALLENGE, 20).unwrap();
            Secret::Yubikey(Zeroizing::new(r))
        };
        v.add(&keys, &answer(b"my yubikey"), "", true).unwrap();
        assert!(v.open(&answer(b"my yubikey")).unwrap().admin.is_some());
        assert!(v.open(&answer(b"someone else's")).is_err());
        assert!(Kind::Fido2.portable() && Kind::Yubikey.portable() && !Kind::Yubikey.automatic());
    }

    #[test]
    fn passkey_signatures() {
        use crate::seckey::passkey::mock;
        let (mut v, keys, _) = Vault::create(&pw("correct horse"), 12, Policy::default()).unwrap();
        let key = mock::key().unwrap();
        let new = Secret::of("passkey", &format!("new:{}:{}", b64(b"phone-cred"), b64(&key))).unwrap();
        v.add(&keys, &new, "", true).unwrap();
        assert!(!Kind::Passkey.portable() && !Kind::Passkey.automatic());
        assert_eq!(v.creds_of(Kind::Passkey), vec![b64(b"phone-cred")]);
        assert_eq!(v.open(&new).err(), Some(UnlockError::NoSlot), "a new passkey has signed nothing");
        assert_eq!(v.add(&keys, &new, "", true).err().as_deref(), Some("key_added"));
        let proof = |challenge: &[u8], signed_for: &[u8]| {
            let (auth, client, sig) = mock::sign(signed_for).unwrap();
            let text = format!("{}:{}:{}:{}", b64(b"phone-cred"), b64(&auth), b64(&client), b64(&sig));
            let mut s = Secret::of("passkey", &text).unwrap();
            s.set_challenge(challenge);
            s
        };
        // a signature over the core's challenge opens it; one over another challenge (a replay) does not
        assert_eq!(v.open(&proof(&[1; 32], &[1; 32])).unwrap().data, keys.data);
        assert!(v.open(&proof(&[2; 32], &[1; 32])).is_err());
        // no challenge set by the core: refused
        assert!(v.open(&proof(&[], &[1; 32])).is_err());
        // the public key swapped in the file: the slot no longer opens
        let mut forged = v.clone();
        forged.slots.iter_mut().find(|s| s.kind() == Some(Kind::Passkey)).unwrap().key = b64(&[4u8; 65]);
        assert!(forged.open(&proof(&[1; 32], &[1; 32])).is_err());
    }

    #[test]
    fn ways_can_be_renamed() {
        let (mut v, keys, _) = Vault::create(&pw("correct horse"), 12, Policy::default()).unwrap();
        let id = v.add(&keys, &pw("second password"), "  work laptop  ", true).unwrap();
        assert_eq!(v.slots.iter().find(|s| s.id == id).unwrap().label, "work laptop");
        v.rename(&keys, &id, &"x".repeat(60)).unwrap();
        assert_eq!(v.slots.iter().find(|s| s.id == id).unwrap().label.len(), 40);
        v.rename(&keys, &id, "home").unwrap();
        // (a new name still opens with the same password, and the file stays signed)
        assert!(v.open(&pw("second password")).is_ok());
        assert!(v.signed_by(&keys));
        assert!(v.rename(&keys, "nope", "x").is_err());
    }

    #[test]
    fn pause_outlives_the_app_not_its_end() {
        // (the OS account's store: not on every CI machine)
        if crate::secret::protect("x").is_err() || boot_session().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("routedock-pause-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (v, keys, _) = Vault::create(&pw("correct horse"), 12, Policy::default()).unwrap();
        // until turned back on, then a time ahead: the data key comes back, without the admin key
        for until in [0, now() + 3600] {
            save_pause(&dir, &keys, until).unwrap();
            let (back, end) = load_pause(&dir, &v).expect("the pause");
            assert_eq!((&back.data[..], end, back.admin.is_none()), (&keys.data[..], until, true));
        }
        // the file says nothing readable (no key, no end time)
        let text = std::fs::read_to_string(dir.join(PAUSE_FILE)).unwrap();
        assert!(!text.contains(&b64(&keys.data[..])) && !text.contains("until"));
        // over: removed
        save_pause(&dir, &keys, now() - 1).unwrap();
        assert!(load_pause(&dir, &v).is_none() && !dir.join(PAUSE_FILE).exists());
        // another vault (its key does not sign this one's policy): removed
        let (other, _, _) = Vault::create(&pw("other horse"), 12, Policy::default()).unwrap();
        save_pause(&dir, &keys, 0).unwrap();
        assert!(load_pause(&dir, &other).is_none() && !dir.join(PAUSE_FILE).exists());
        // a changed file: removed
        save_pause(&dir, &keys, 0).unwrap();
        std::fs::write(dir.join(PAUSE_FILE), r#"{"pause":"AAAA"}"#).unwrap();
        assert!(load_pause(&dir, &v).is_none() && !dir.join(PAUSE_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn company_key_server() {
        use crate::tang;
        let server = tang::testserver::start(tang::testserver::Keys::new());
        let (mut v, keys, _) = Vault::create(&pw("correct horse"), 12, Policy::default()).unwrap();
        let (binding, key) = tang::provision(&server.url, &server.thp).unwrap();
        let text = tang::text(&binding, &key);
        let secret = Secret::of("tang", &text).unwrap();
        let id = v.add(&keys, &secret, "", true).unwrap();
        assert!(Kind::Tang.automatic() && Kind::Tang.data_only() && !Kind::Tang.portable());
        assert_eq!(v.add(&keys, &secret, "", true).err().as_deref(), Some("already unlocks with that key server"));
        // typed in a window it opens nothing
        assert_eq!(v.open(&secret).err(), Some(UnlockError::NoSlot));
        // the server's answer opens the data only
        let (sid, b) = v.tang_bindings().pop().unwrap();
        assert_eq!((sid.as_str(), &b), (id.as_str(), &binding));
        let opened = v.open_tang(&id, tang::recover(&b).unwrap()).unwrap();
        assert_eq!(opened.data, keys.data);
        assert!(opened.admin.is_none(), "a key server never gives the admin key");
        // another key (the binding changed in the file, or a wrong answer): not opened
        assert!(v.open_tang(&id, Zeroizing::new(vec![7u8; 66])).is_err());
        let mut forged = v.clone();
        forged.slots.iter_mut().find(|s| s.kind() == Some(Kind::Tang)).unwrap().tang =
            serde_json::to_string(&tang::Binding { url: "http://elsewhere".into(), ..binding.clone() }).unwrap();
        assert!(forged.open_tang(&id, tang::recover(&binding).unwrap()).is_err());
    }

    #[test]
    fn the_second_step() {
        use crate::totp;
        let dir = temp("otp");
        let (mut v, keys, phrase) = Vault::create(&pw("correct horse"), 12, Policy::default()).unwrap();
        v.save(&dir).unwrap();
        assert!(!v.otp_needed(&keys, true), "off");
        assert!(!v.signed_text().contains("otp"), "a lock file from before it is still signed right");
        let secret = totp::new_secret();
        v.set_otp(&keys, Some(&secret), "change");
        v.save(&dir).unwrap();
        assert!(v.signed_by(&keys) && v.policy.otp == "change");
        assert!(!v.otp_needed(&keys, false) && v.otp_needed(&keys, true));
        let by_phrase = v.open(&Secret::Recovery(phrase)).unwrap();
        assert!(!v.otp_needed(&by_phrase, true), "the recovery phrase skips it");
        v.set_otp(&keys, Some(&secret), "unlock");
        v.save(&dir).unwrap();
        assert!(v.otp_needed(&keys, false));

        // a right code once; a wrong one is counted like a wrong password
        let at = 1_800_000_000;
        let code = format!("{:06}", totp::code_at(&secret, totp::step_of(at)));
        assert_eq!(otp_attempt(&dir, &keys, &code, at, || {}), Ok(()));
        assert_eq!(otp_attempt(&dir, &keys, &code, at, || {}), Err(UnlockError::Wrong { left: None }), "taken once");
        assert_eq!(Vault::load(&dir).unwrap().fails, 1);

        // the file edited to skip it: still asked (by the signature), and without the secret only the phrase opens
        let mut forged = Vault::load(&dir).unwrap();
        forged.policy.otp.clear();
        assert!(forged.otp_needed(&keys, false), "secret still there");
        forged.otp.clear();
        assert!(forged.otp_needed(&keys, false), "policy no longer matches its signature");
        forged.save(&dir).unwrap();
        assert_eq!(otp_attempt(&dir, &keys, &code, at + 60, || {}), Err(UnlockError::NoSlot));

        // off
        let mut v = Vault::load(&dir).unwrap();
        v.set_otp(&keys, None, "");
        assert!(!v.otp_needed(&keys, true) && v.otp.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn key_file_hello_and_trusted_network() {
        use crate::trustnet::{Facts, Rules};
        let dir = temp("ways2");
        let (mut v, keys, _) = Vault::create(&pw("correct horse"), 12, Policy::default()).unwrap();
        // a key file made here, and any other file
        let made = dir.join("routedock.key");
        new_keyfile(&made).unwrap();
        let file = Secret::of("keyfile", &made.display().to_string()).expect("readable");
        v.add(&keys, &file, "", true).unwrap();
        assert_eq!(v.open(&Secret::of("keyfile", &made.display().to_string()).unwrap()).unwrap().data, keys.data);
        std::fs::write(dir.join("other.bin"), b"0123456789abcdef-something else").unwrap();
        let other = Secret::of("keyfile", &dir.join("other.bin").display().to_string()).unwrap();
        assert_eq!(v.open(&other).err(), Some(UnlockError::Wrong { left: None }), "another file");
        std::fs::write(dir.join("tiny"), b"short").unwrap();
        let tiny = Secret::of("keyfile", &dir.join("tiny").display().to_string()).unwrap();
        assert_eq!(v.add(&keys, &tiny, "", true).err().as_deref(), Some("keyfile_small"));
        assert!(Secret::of("keyfile", &dir.join("missing").display().to_string()).is_none());
        assert!(Kind::KeyFile.portable());

        // Hello: the signature (the same every time) is the key
        let sig = b64(&[7u8; 256]);
        v.add(&keys, &Secret::of("hello", &sig).unwrap(), "", true).unwrap();
        assert!(v.open(&Secret::of("hello", &sig).unwrap()).unwrap().admin.is_some());
        assert!(v.open(&Secret::of("hello", &b64(&[8u8; 256])).unwrap()).is_err());
        assert_eq!(
            v.add(&keys, &Secret::of("hello", &sig).unwrap(), "", true).err().as_deref(),
            Some("already unlocks with Windows Hello")
        );

        // a trusted network: opens the data (never the admin key) only on a network that meets every condition
        let office = Facts {
            ips: vec!["10.1.20.33".parse().unwrap()],
            gateways: vec![("10.1.0.1".into(), "00:0a:c8:ff:da:90".into())],
            ssids: vec![],
            suffixes: vec!["corp.example".into()],
        };
        let rules =
            Rules { gateway_mac: "00-0A-C8-FF-DA-90".into(), dns_suffix: "corp.example".into(), ..Default::default() };
        let id = v.add(&keys, &Secret::Network(rules), "", true).unwrap();
        let slot = v.slots.iter().find(|s| s.id == id).unwrap();
        assert!(!slot.is_admin() && slot.rules().unwrap().gateway_mac == "00:0a:c8:ff:da:90");
        let opened = v.open_network(&office).unwrap();
        assert_eq!(opened.data, keys.data);
        assert!(opened.admin.is_none());
        let mut home = office.clone();
        home.gateways[0].1 = "11:22:33:44:55:66".into();
        assert_eq!(v.open_network(&home).err(), Some(UnlockError::NoSlot));
        assert_eq!(v.open(&Secret::Network(Default::default())).err(), Some(UnlockError::NoSlot), "never by hand");
        assert_eq!(v.add(&keys, &Secret::Network(Rules::default()), "", true).err().as_deref(), Some("net_empty"));
        // conditions changed in the file: the slot no longer opens even on a network that meets them
        let mut forged = v.clone();
        forged.slots.iter_mut().find(|s| s.id == id).unwrap().net =
            serde_json::to_string(&Rules { ip_range: "0.0.0.0/0".into(), ..Default::default() }).unwrap();
        assert!(forged.open_network(&home).is_err());
        // automatic ways are not ways a person can use: the password cannot go while only they would be left
        let mut few = v.clone();
        let removable: Vec<String> = few
            .slots
            .iter()
            .filter(|s| matches!(s.kind(), Some(Kind::KeyFile | Kind::Hello)))
            .map(|s| s.id.clone())
            .collect();
        for r in removable {
            few.remove(&keys, &r).unwrap();
        }
        let password = few.slots.iter().find(|s| s.kind() == Some(Kind::Password)).unwrap().id.clone();
        assert_eq!(few.remove(&keys, &password).err().as_deref(), Some("last_way"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ways_reorder_and_the_tray_way() {
        let (mut v, keys, _) = Vault::create(&pw("correct horse"), 12, Policy::default()).unwrap();
        // (a lock file without a tray way: nothing new in what is signed)
        assert!(!serde_json::to_string(&v.policy).unwrap().contains("tray_slot"));
        v.add(&keys, &pin("123456"), "", true).unwrap();
        let ids: Vec<String> = v.slots.iter().map(|s| s.id.clone()).collect();
        let pin_id = v.slots.iter().find(|s| s.kind() == Some(Kind::Pin)).unwrap().id.clone();
        v.reorder(&keys, std::slice::from_ref(&pin_id));
        assert_eq!(v.slots[0].id, pin_id);
        assert_eq!(v.slots.len(), ids.len());
        assert!(v.signed_by(&keys));
        // (moved by hand in the file: the signature no longer matches)
        v.slots.swap(0, 1);
        assert!(!v.signed_by(&keys));
        v.policy.tray_slot = pin_id;
        v.sign(&keys);
        assert!(v.signed_by(&keys));
    }

    #[test]
    fn create_and_open_every_way() {
        let (mut v, keys, phrase) = Vault::create(&pw("correct horse"), 12, Policy::default()).unwrap();
        assert_eq!(phrase.split(' ').count(), 12);
        assert!(v.signed_by(&keys));
        v.add(&keys, &pin("123456"), "", true).unwrap();
        v.add(&keys, &Secret::Os, "", true).unwrap();
        for s in
            [pw("correct horse"), pin("123456"), Secret::Recovery(Zeroizing::new(phrase.to_uppercase())), Secret::Os]
        {
            let k = v.open(&s).unwrap_or_else(|e| panic!("{:?}: {e:?}", s.kind()));
            assert_eq!(k.data, keys.data);
            assert_eq!(k.admin, keys.admin);
        }
        assert_eq!(v.open(&pw("wrong horse")).err(), Some(UnlockError::Wrong { left: None }));
        assert_eq!(v.open(&pin("654321")).err(), Some(UnlockError::Wrong { left: None }));
    }

    #[test]
    fn new_secrets_are_checked() {
        assert_eq!(check_new(&pw("short")), Err("password_short"));
        assert_eq!(check_new(&pin("12345")), Err("pin_digits"));
        assert_eq!(check_new(&pin("12a456")), Err("pin_digits"));
        assert_eq!(check_new(&pin("1234567890123")), Err("pin_digits"));
        assert!(check_new(&pin("123456789012")).is_ok());
        assert!(Vault::create(&pin("123"), 12, Policy::default()).is_err());
    }

    #[test]
    fn recovery_phrases() {
        for w in RECOVERY_WORDS {
            let p = new_recovery(w);
            assert_eq!(p.split(' ').count() as u32, w);
            assert!(recovery_valid(&p));
            assert!(recovery_valid(&format!("  {}  ", p.to_uppercase().replace(' ', "   "))));
        }
        // a changed word breaks the checksum (fixed phrases: 12 words have a 4-bit checksum, so a random change
        // still passes 1 time in 16)
        let ok = format!("{} about", ["abandon"; 11].join(" "));
        assert!(recovery_valid(&ok));
        assert!(!recovery_valid(&["abandon"; 12].join(" ")));
        assert_eq!(recovery_words("zo"), vec!["zone", "zoo"]);
    }

    #[test]
    fn renewing_the_phrase_retires_the_old_one() {
        let (mut v, keys, old) = Vault::create(&pw("password1"), 12, Policy::default()).unwrap();
        let new = v.renew_recovery(&keys, 24).unwrap();
        assert_eq!(new.split(' ').count(), 24);
        assert!(v.open(&Secret::Recovery(old)).is_err());
        assert!(v.open(&Secret::Recovery(new)).is_ok());
        assert_eq!(v.slots.iter().filter(|s| s.kind() == Some(Kind::Recovery)).count(), 1);
    }

    #[test]
    fn removing_keeps_a_way_in() {
        let (mut v, keys, _) = Vault::create(&pw("password1"), 12, Policy::default()).unwrap();
        let rec = v.slots.iter().find(|s| s.kind() == Some(Kind::Recovery)).unwrap().id.clone();
        let first = v.slots.iter().find(|s| s.kind() == Some(Kind::Password)).unwrap().id.clone();
        assert_eq!(v.remove(&keys, &rec), Err("recovery_kept".into()));
        assert_eq!(v.remove(&keys, &first), Err("last_way".into()));
        let os = v.add(&keys, &Secret::Os, "", true).unwrap();
        // the OS account alone is not a way in elsewhere
        assert_eq!(v.remove(&keys, &first), Err("last_way".into()));
        v.add(&keys, &pin("123456"), "", true).unwrap();
        v.remove(&keys, &first).unwrap();
        v.remove(&keys, &os).unwrap();
        assert!(v.signed_by(&keys));
    }

    #[test]
    fn the_admin_lock_keeps_settings_to_the_admin() {
        let (mut v, keys, phrase) = Vault::create(&pw("admin password"), 12, Policy::default()).unwrap();
        let admin_pw = v.slots[1].id.clone();
        v.add(&keys, &pin("246810"), "staff", true).unwrap();
        // on: at least one admin way besides the phrase
        assert_eq!(v.set_admin_separate(&keys, true, &[]), Err("last_admin_way".into()));
        v.set_admin_separate(&keys, true, std::slice::from_ref(&admin_pw)).unwrap();
        let staff = v.open(&pin("246810")).unwrap();
        assert!(staff.admin.is_none() && !v.may_change(&staff));
        assert_eq!(staff.data, keys.data);
        let admin = v.open(&pw("admin password")).unwrap();
        assert!(v.may_change(&admin));
        assert!(v.may_change(&v.open(&Secret::Recovery(phrase)).unwrap()));
        // the staff cannot add an admin way, renew the phrase or turn the lock off
        assert_eq!(v.add(&staff, &pw("another one"), "", true), Err("admin_needed".into()));
        assert!(v.renew_recovery(&staff, 12).is_err());
        assert!(v.set_admin_separate(&staff, false, &[]).is_err());
        // but may add their own way (without the admin key)
        let id = v.add(&staff, &pin("135790"), "", false).unwrap();
        assert!(!v.slots.iter().find(|s| s.id == id).unwrap().is_admin());
        // the last admin way stays
        assert_eq!(v.remove(&admin, &admin_pw), Err("last_admin_way".into()));
        // off: anyone who opens may change settings
        v.set_admin_separate(&admin, false, &[]).unwrap();
        assert!(v.may_change(&staff));
    }

    #[test]
    fn hand_edits_break_the_signature() {
        let (mut v, keys, _) = Vault::create(&pw("password1"), 12, Policy::default()).unwrap();
        v.policy.wipe_after = 0;
        v.policy.idle_minutes = 0;
        assert!(!v.signed_by(&keys));
        v.sign(&keys);
        assert!(v.signed_by(&keys));
        v.slots[1].admin = v.slots[0].admin.clone();
        assert!(!v.signed_by(&keys) || v.slots[1].is_admin());
    }

    #[test]
    fn failures_wait_then_wipe() {
        let dir = temp("fails");
        let policy = Policy { wipe_after: 7, ..Policy::default() };
        let (v, _, _) = Vault::create(&pw("password1"), 12, policy).unwrap();
        v.save(&dir).unwrap();
        let mut t = 1000;
        for i in 1..=6 {
            let r = attempt(&dir, &pw("nope"), t, || panic!("not yet"));
            assert_eq!(r.err(), Some(UnlockError::Wrong { left: Some(7 - i) }));
            let wait = Vault::load(&dir).unwrap().wait_left(t);
            assert_eq!(wait, Vault::backoff(i));
            if wait > 0 {
                assert_eq!(attempt(&dir, &pw("password1"), t, || {}).err(), Some(UnlockError::Wait(wait)));
            }
            t += wait;
        }
        // a right answer clears the count
        assert!(attempt(&dir, &pw("password1"), t, || {}).is_ok());
        assert_eq!(Vault::load(&dir).unwrap().fails, 0);
        // a kind with no slot is not counted
        assert_eq!(attempt(&dir, &pin("123456"), t, || {}).err(), Some(UnlockError::NoSlot));
        let mut wiped = false;
        for _ in 0..7 {
            t += 3600;
            if attempt(&dir, &pw("nope"), t, || wiped = true).err() == Some(UnlockError::Wiped) {
                break;
            }
        }
        assert!(wiped && !enabled_in(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backoff_grows_to_an_hour() {
        assert_eq!((0..5).map(Vault::backoff).sum::<i64>(), 0);
        assert_eq!(Vault::backoff(5), 30);
        assert_eq!(Vault::backoff(6), 60);
        assert_eq!(Vault::backoff(40), 3600);
    }

    #[test]
    fn sealed_files() {
        let (_, keys, _) = Vault::create(&pw("password1"), 12, Policy::default()).unwrap();
        let text = seal_text(&keys, "config", "{\"a\": \"비밀\"}");
        assert!(is_sealed(&text) && !is_sealed("{\"version\": 3}"));
        assert!(!text.contains("비밀"));
        assert_eq!(open_text(&keys, "config", &text).unwrap().as_str(), "{\"a\": \"비밀\"}");
        // bound to its use and its key
        assert!(open_text(&keys, "profile", &text).is_none());
        let (_, other, _) = Vault::create(&pw("password1"), 12, Policy::default()).unwrap();
        assert!(open_text(&other, "config", &text).is_none());
    }

    #[test]
    fn the_file_round_trips() {
        let dir = temp("file");
        let (v, keys, _) = Vault::create(&pin("123456"), 18, Policy::default()).unwrap();
        v.save(&dir).unwrap();
        let back = Vault::load(&dir).unwrap();
        assert!(back.signed_by(&keys));
        assert_eq!(back.open(&pin("123456")).unwrap().data, keys.data);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn release_has_no_bypass() {
        // SAFETY of the test: only this test reads these variables
        unsafe {
            std::env::set_var("ROUTEDOCK_LOCK", "off");
            std::env::set_var("ROUTEDOCK_DEV_UNLOCK", "pw");
        }
        assert_eq!(dev_skip_screens(), cfg!(debug_assertions));
        assert_eq!(dev_unlock_password().is_some(), cfg!(debug_assertions));
        unsafe {
            std::env::remove_var("ROUTEDOCK_LOCK");
            std::env::remove_var("ROUTEDOCK_DEV_UNLOCK");
        }
    }

    #[test]
    fn policy_values_are_kept_in_range() {
        let p = Policy { wipe_after: 1, idle_minutes: 99999, autostart: "x".into(), ..Policy::default() }.clean();
        assert_eq!((p.wipe_after, p.idle_minutes, p.autostart.as_str()), (3, 1440, "prompt"));
    }
}
