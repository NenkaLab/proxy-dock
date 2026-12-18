//! Security keys as ways to unlock the app lock: a FIDO2 key's `hmac-secret` ([`fido`]) and a YubiKey's HMAC-SHA1
//! challenge-response ([`yubikey`]). Both turn a fixed input into a secret only the key can make (after a touch);
//! the slot key is made from it, so nothing that opens the settings is stored.
//!
//! Windows only for now: FIDO2 through `webauthn.dll` (raw access to FIDO devices needs an administrator there),
//! the YubiKey through HID feature reports. macOS and Linux show them as not available. Debug builds can use a
//! software key instead (`PROXYDOCK_MOCK_KEYS=1`); release builds do not hold that code.

pub mod fido;
pub mod passkey;
pub mod yubikey;

pub use zeroize::Zeroizing;

#[derive(Debug, PartialEq)]
pub enum KeyError {
    /// this kind of key cannot be used on this system
    Unavailable,
    /// no such key is plugged in (or it was not registered here)
    Missing,
    /// the user cancelled
    Cancelled,
    /// the key was not touched in time
    Timeout,
    /// the key is already a way to unlock (it holds one of the lock's credentials)
    Added,
    /// the key signed but gave no secret (no hmac-secret / PRF)
    NoSecret,
    Other(String),
}

impl KeyError {
    /// the code the window turns into words
    pub fn code(&self) -> &'static str {
        match self {
            KeyError::Unavailable => "key_unavailable",
            KeyError::Missing => "key_missing",
            KeyError::Cancelled => "key_cancelled",
            KeyError::Timeout => "key_timeout",
            KeyError::Added => "key_added",
            KeyError::NoSecret => "key_no_secret",
            KeyError::Other(_) => "key_failed",
        }
    }
}

/// Debug builds with PROXYDOCK_MOCK_KEYS=1: software keys stand in for real ones (to try the screens without a key)
pub fn mock() -> bool {
    #[cfg(debug_assertions)]
    {
        std::env::var("PROXYDOCK_MOCK_KEYS").is_ok_and(|v| v == "1")
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

pub(crate) fn b64(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(b)
}
