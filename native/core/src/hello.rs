//! Windows Hello as a way to unlock the app lock: a Hello key (made once, kept in the TPM by Windows) signs a fixed
//! challenge after the face, fingerprint or Hello PIN; the signature is the same every time (RSA PKCS#1 v1.5), and
//! the lock's slot key is made from it. Nothing that opens the settings is stored: without Hello's approval there
//! is no signature. Other systems: not available (Touch ID later).

/// the Hello key's name in this user's Hello container
pub const KEY_NAME: &str = "ProxyDock app lock";

/// what is signed (the slot's own salt goes into the key made from the signature)
const CHALLENGE: &[u8] = b"proxydock-app-lock-hello-v1";

#[derive(Debug, PartialEq)]
pub enum HelloError {
    /// Hello is not set up on this PC (or this is not Windows)
    Unavailable,
    /// the user cancelled or Hello refused
    Cancelled,
    Other(String),
}

impl HelloError {
    /// the code the window turns into words
    pub fn code(&self) -> &'static str {
        match self {
            HelloError::Unavailable => "hello_unavailable",
            HelloError::Cancelled => "hello_cancelled",
            HelloError::Other(_) => "hello_failed",
        }
    }
}

/// whether Windows Hello can be used here (asks Windows: call it off the UI thread)
pub fn available() -> bool {
    imp::available()
}

/// Ask Hello to approve and return the signature (makes the Hello key the first time). Blocks while the Hello
/// prompt is up: call it on a thread of its own.
pub fn sign() -> Result<zeroize::Zeroizing<Vec<u8>>, HelloError> {
    imp::sign()
}

/// [`sign`] as the text the lock's "hello" way takes (base64)
pub fn sign_text() -> Result<zeroize::Zeroizing<String>, HelloError> {
    use base64::Engine;
    sign().map(|sig| zeroize::Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(&sig[..])))
}

/// Forget the Hello key (the lock no longer uses Hello); a key that is not there is fine.
pub fn forget() {
    imp::forget()
}

#[cfg(windows)]
mod imp {
    use super::{CHALLENGE, HelloError, KEY_NAME};
    use windows::Security::Credentials::{KeyCredentialCreationOption, KeyCredentialManager, KeyCredentialStatus};
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::core::HSTRING;

    pub fn available() -> bool {
        KeyCredentialManager::IsSupportedAsync().and_then(|op| op.join()).unwrap_or(false)
    }

    fn err(e: windows::core::Error) -> HelloError {
        HelloError::Other(e.message().to_string())
    }

    fn status(s: KeyCredentialStatus) -> HelloError {
        match s {
            KeyCredentialStatus::UserCanceled => HelloError::Cancelled,
            KeyCredentialStatus::NotFound | KeyCredentialStatus::SecurityDeviceLocked => HelloError::Unavailable,
            KeyCredentialStatus::UserPrefersPassword => HelloError::Cancelled,
            other => HelloError::Other(format!("Windows Hello: status {}", other.0)),
        }
    }

    pub fn sign() -> Result<zeroize::Zeroizing<Vec<u8>>, HelloError> {
        if !available() {
            return Err(HelloError::Unavailable);
        }
        let name = HSTRING::from(KEY_NAME);
        let mut found = KeyCredentialManager::OpenAsync(&name).and_then(|op| op.join()).map_err(err)?;
        if found.Status().map_err(err)? == KeyCredentialStatus::NotFound {
            found = KeyCredentialManager::RequestCreateAsync(&name, KeyCredentialCreationOption::FailIfExists)
                .and_then(|op| op.join())
                .map_err(err)?;
        }
        let st = found.Status().map_err(err)?;
        if st != KeyCredentialStatus::Success {
            return Err(status(st));
        }
        let cred = found.Credential().map_err(err)?;
        let challenge = CryptographicBuffer::CreateFromByteArray(CHALLENGE).map_err(err)?;
        let signed = cred.RequestSignAsync(&challenge).and_then(|op| op.join()).map_err(err)?;
        let st = signed.Status().map_err(err)?;
        if st != KeyCredentialStatus::Success {
            return Err(status(st));
        }
        let buf = signed.Result().map_err(err)?;
        let mut out = windows::core::Array::<u8>::new();
        CryptographicBuffer::CopyToByteArray(&buf, &mut out).map_err(err)?;
        if out.is_empty() {
            return Err(HelloError::Other("Windows Hello: empty signature".into()));
        }
        Ok(zeroize::Zeroizing::new(out.to_vec()))
    }

    pub fn forget() {
        let _ = KeyCredentialManager::DeleteAsync(&HSTRING::from(KEY_NAME)).and_then(|op| op.join());
    }
}

#[cfg(not(windows))]
mod imp {
    use super::HelloError;

    pub fn available() -> bool {
        false
    }

    pub fn sign() -> Result<zeroize::Zeroizing<Vec<u8>>, HelloError> {
        Err(HelloError::Unavailable)
    }

    pub fn forget() {}
}
