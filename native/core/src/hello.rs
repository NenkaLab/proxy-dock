//! The system's own approval as a way to unlock the app lock (the "hello" kind):
//! - Windows Hello: a Hello key (made once, kept in the TPM by Windows) signs a fixed challenge after the face,
//!   fingerprint or Hello PIN; the signature is the same every time (RSA PKCS#1 v1.5), and the lock's slot key is
//!   made from it. Nothing that opens the settings is stored: without Hello's approval there is no signature.
//! - macOS Touch ID and Linux fingerprint (fprintd): the system checks the finger, then a random secret the login
//!   Keychain / Secret Service keeps for this account is given out and the slot key is made from it. The check is
//!   the app's own, so this is as strong as the account's store (like the PIN's OS part): it keeps out someone at an
//!   unlocked session, not a program already running as you.

/// the Hello key's name in this user's Hello container
pub const KEY_NAME: &str = "ProxyDock app lock";

/// the name of the secret in the system's store (macOS, Linux)
#[cfg(not(windows))]
const STORE_NAME: &str = "biometric-key";

/// what the system calls it, for the window
pub fn name() -> &'static str {
    if cfg!(windows) {
        "Windows Hello"
    } else if cfg!(target_os = "macos") {
        "Touch ID"
    } else {
        "Fingerprint"
    }
}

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
    use super::{HelloError, KEY_NAME};
    use windows::Security::Credentials::{KeyCredentialCreationOption, KeyCredentialManager, KeyCredentialStatus};
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::core::HSTRING;

    /// what is signed (the slot's own salt goes into the key made from the signature)
    const CHALLENGE: &[u8] = b"proxydock-app-lock-hello-v1";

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

/// the store's secret, after the system's check passed (macOS, Linux)
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn stored() -> Result<zeroize::Zeroizing<Vec<u8>>, HelloError> {
    let key = crate::secret::named_secret(STORE_NAME).map_err(HelloError::Other)?;
    Ok(zeroize::Zeroizing::new(key.to_vec()))
}

#[cfg(target_os = "macos")]
mod imp {
    //! LocalAuthentication: Touch ID only (no password fallback: the lock has its own password)
    use super::HelloError;
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSError, NSString};
    use objc2_local_authentication::{LAContext, LAPolicy};

    const POLICY: LAPolicy = LAPolicy::DeviceOwnerAuthenticationWithBiometrics;

    pub fn available() -> bool {
        let ctx = unsafe { LAContext::new() };
        unsafe { ctx.canEvaluatePolicy_error(POLICY) }.is_ok()
    }

    pub fn sign() -> Result<zeroize::Zeroizing<Vec<u8>>, HelloError> {
        let ctx = unsafe { LAContext::new() };
        if let Err(e) = unsafe { ctx.canEvaluatePolicy_error(POLICY) } {
            return Err(error(e.code()));
        }
        let (tx, rx) = std::sync::mpsc::channel::<(bool, isize)>();
        let reply = RcBlock::new(move |ok: Bool, err: *mut NSError| {
            let code = if err.is_null() { 0 } else { unsafe { (*err).code() } };
            let _ = tx.send((ok.as_bool(), code));
        });
        let reason = NSString::from_str("unlock ProxyDock");
        unsafe { ctx.evaluatePolicy_localizedReason_reply(POLICY, &reason, &reply) };
        match rx.recv() {
            Ok((true, _)) => super::stored(),
            Ok((false, code)) => Err(error(code)),
            Err(_) => Err(HelloError::Other("Touch ID did not answer".into())),
        }
    }

    /// LAError codes
    fn error(code: isize) -> HelloError {
        match code {
            // userCancel, userFallback, systemCancel, appCancel
            -2 | -3 | -4 | -9 => HelloError::Cancelled,
            // passcodeNotSet, biometryNotAvailable, biometryNotEnrolled, biometryLockout
            -8..=-5 => HelloError::Unavailable,
            // authenticationFailed and the rest
            c => HelloError::Other(format!("Touch ID: error {c}")),
        }
    }

    pub fn forget() {
        crate::secret::forget_named(super::STORE_NAME);
    }
}

#[cfg(target_os = "linux")]
mod imp {
    //! fprintd's own tools (no D-Bus code here): `fprintd-list` says whether a finger is enrolled, `fprintd-verify`
    //! asks for it (on the reader, or a polkit prompt) and prints "verify-match" when it matched
    use super::HelloError;
    use std::process::{Command, Stdio};

    fn user() -> String {
        std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).unwrap_or_default()
    }

    fn run(tool: &str, args: &[&str]) -> Option<(bool, String)> {
        let out = Command::new(tool).args(args).stdin(Stdio::null()).stderr(Stdio::piped()).output().ok()?;
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        Some((out.status.success(), text))
    }

    /// a finger is enrolled for this user (and the Secret Service tool is there to keep the secret)
    pub fn available() -> bool {
        let user = user();
        let enrolled = run("fprintd-list", &[&user])
            .is_some_and(|(ok, text)| ok && text.lines().any(|l| l.trim_start().starts_with("- #")));
        enrolled && run("secret-tool", &["--version"]).is_some()
    }

    pub fn sign() -> Result<zeroize::Zeroizing<Vec<u8>>, HelloError> {
        if !available() {
            return Err(HelloError::Unavailable);
        }
        match run("fprintd-verify", &[&user()]) {
            Some((true, text)) if text.contains("verify-match") => super::stored(),
            Some((_, text)) if text.contains("verify-no-match") => {
                Err(HelloError::Other("the finger was not recognised".into()))
            }
            Some(_) => Err(HelloError::Cancelled),
            None => Err(HelloError::Unavailable),
        }
    }

    pub fn forget() {
        crate::secret::forget_named(super::STORE_NAME);
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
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
