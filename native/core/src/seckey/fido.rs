//! A FIDO2 security key's `hmac-secret` (the WebAuthn PRF): a credential made on the key for ProxyDock answers a
//! fixed salt with a secret only that key can make, after a touch. The credential's ID is kept in the slot (it is
//! not secret); the answer never is.
//!
//! Windows asks the key through `webauthn.dll` (its own dialog; API version 4 or later, Windows 11 22H2+). User
//! verification is discouraged at both steps, so the key's PIN is not asked and the answer stays the same.

use super::KeyError;
use zeroize::Zeroizing;

/// the relying party ProxyDock registers as (desktop apps are not tied to a web origin)
pub const RP_ID: &str = "proxydock";
/// what is asked (the slot's own salt goes into the key made from the answer)
pub const SALT: &[u8; 32] = b"proxydock-app-lock-fido2-salt-v1";

/// whether FIDO2 keys can be used here (asks Windows for the WebAuthn version)
pub fn available() -> bool {
    super::mock() || imp::available()
}

/// A new credential on the key for the lock (a touch); its ID. A key holding one of `known` (the lock's
/// credentials) is refused: each registration makes a new credential, so the same key would be added twice.
pub fn register(hwnd: isize, known: &[Vec<u8>]) -> Result<Vec<u8>, KeyError> {
    if super::mock() {
        // (the software key is a single device: it holds every credential the lock knows)
        return if known.is_empty() { Ok(mock::register()) } else { Err(KeyError::Added) };
    }
    imp::register(hwnd, known)
}

/// The answer from one of the credentials in `creds` (a touch): which credential, and the answer.
pub fn answer(hwnd: isize, creds: &[Vec<u8>]) -> Result<(Vec<u8>, Zeroizing<Vec<u8>>), KeyError> {
    if creds.is_empty() {
        return Err(KeyError::Missing);
    }
    if super::mock() {
        return Ok(mock::answer(creds));
    }
    imp::answer(hwnd, creds)
}

/// the credential IDs from the lock's state (base64), skipping any that cannot be read
pub fn creds_of<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<Vec<u8>> {
    use base64::Engine;
    ids.into_iter().filter_map(|c| base64::engine::general_purpose::STANDARD.decode(c).ok()).collect()
}

/// the text the lock's "fido2" way takes: the credential's ID and the answer (base64, `id:answer`)
pub fn text(cred: &[u8], answer: &[u8]) -> Zeroizing<String> {
    Zeroizing::new(format!("{}:{}", super::b64(cred), super::b64(answer)))
}

/// A new key for the lock: a credential, then its answer (two touches). Blocks: call it on a thread of its own.
pub fn add_text(hwnd: isize, known: &[Vec<u8>]) -> Result<Zeroizing<String>, KeyError> {
    let cred = register(hwnd, known)?;
    let (cred, out) = answer(hwnd, &[cred])?;
    Ok(text(&cred, &out))
}

/// Unlock with one of the registered credentials (one touch). Blocks: call it on a thread of its own.
pub fn unlock_text(hwnd: isize, creds: &[Vec<u8>]) -> Result<Zeroizing<String>, KeyError> {
    let (cred, out) = answer(hwnd, creds)?;
    Ok(text(&cred, &out))
}

/// The debug builds' software key: a fixed device secret, HMAC-SHA256 over the credential and the salt.
mod mock {
    use ring::rand::SecureRandom;
    use zeroize::Zeroizing;

    pub fn register() -> Vec<u8> {
        let mut id = vec![0u8; 32];
        ring::rand::SystemRandom::new().fill(&mut id).expect("random");
        id
    }

    pub fn answer(creds: &[Vec<u8>]) -> (Vec<u8>, Zeroizing<Vec<u8>>) {
        let cred = creds[0].clone();
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, b"proxydock mock fido2 key");
        let mut msg = cred.clone();
        msg.extend_from_slice(super::SALT);
        (cred, Zeroizing::new(ring::hmac::sign(&key, &msg).as_ref().to_vec()))
    }
}

#[cfg(windows)]
mod imp {
    use super::{KeyError, RP_ID, SALT};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Networking::WindowsWebServices::*;
    use windows::core::{BOOL, HSTRING, PCWSTR, w};
    use zeroize::Zeroizing;

    pub fn available() -> bool {
        unsafe { WebAuthNGetApiVersionNumber() >= WEBAUTHN_API_VERSION_4 }
    }

    fn error(e: windows::core::Error) -> KeyError {
        match e.code().0 as u32 {
            // NTE_USER_CANCELLED, ERROR_CANCELLED
            0x8009_0036 | 0x8007_04C7 => KeyError::Cancelled,
            // NTE_NOT_FOUND: no credential of these on the key
            0x8009_0011 => KeyError::Missing,
            // ERROR_TIMEOUT
            0x8007_05B4 => KeyError::Timeout,
            // NTE_EXISTS: the key holds an excluded credential
            0x8009_000F => KeyError::Added,
            _ => KeyError::Other(e.message()),
        }
    }

    /// the client data WebAuthn signs (nothing checks it: only the hmac-secret is used)
    fn client_data(kind: &str) -> Vec<u8> {
        let mut challenge = [0u8; 32];
        let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut challenge);
        serde_json::json!({"type": kind, "challenge": super::super::b64(&challenge), "origin": RP_ID})
            .to_string()
            .into_bytes()
    }

    pub fn register(hwnd: isize, known: &[Vec<u8>]) -> Result<Vec<u8>, KeyError> {
        if !available() {
            return Err(KeyError::Unavailable);
        }
        let rp_id = HSTRING::from(RP_ID);
        let rp = WEBAUTHN_RP_ENTITY_INFORMATION {
            dwVersion: WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION,
            pwszId: PCWSTR(rp_id.as_ptr()),
            pwszName: w!("ProxyDock"),
            pwszIcon: PCWSTR::null(),
        };
        let mut user_id = [0u8; 16];
        let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut user_id);
        let user = WEBAUTHN_USER_ENTITY_INFORMATION {
            dwVersion: WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION,
            cbId: user_id.len() as u32,
            pbId: user_id.as_mut_ptr(),
            pwszName: w!("ProxyDock app lock"),
            pwszIcon: PCWSTR::null(),
            pwszDisplayName: w!("ProxyDock app lock"),
        };
        let mut param = WEBAUTHN_COSE_CREDENTIAL_PARAMETER {
            dwVersion: WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION,
            pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
            lAlg: WEBAUTHN_COSE_ALGORITHM_ECDSA_P256_WITH_SHA256,
        };
        let params =
            WEBAUTHN_COSE_CREDENTIAL_PARAMETERS { cCredentialParameters: 1, pCredentialParameters: &mut param };
        let mut cd_json = client_data("webauthn.create");
        let cd = WEBAUTHN_CLIENT_DATA {
            dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
            cbClientDataJSON: cd_json.len() as u32,
            pbClientDataJSON: cd_json.as_mut_ptr(),
            pwszHashAlgId: WEBAUTHN_HASH_ALGORITHM_SHA_256,
        };
        // the hmac-secret extension on
        let mut on = BOOL(1);
        let mut ext = WEBAUTHN_EXTENSION {
            pwszExtensionIdentifier: WEBAUTHN_EXTENSIONS_IDENTIFIER_HMAC_SECRET,
            cbExtension: std::mem::size_of::<BOOL>() as u32,
            pvExtension: (&mut on as *mut BOOL).cast(),
        };
        let mut opts: WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS = unsafe { std::mem::zeroed() };
        let prf = unsafe { WebAuthNGetApiVersionNumber() } >= WEBAUTHN_API_VERSION_6;
        if prf {
            // PRF (WebAuthn's name for hmac-secret): Windows asks a USB key for hmac-secret with it, and a phone
            // (passkeys over Bluetooth) only knows PRF and gives it only to credentials made with it on
            opts.dwVersion = WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_6;
            opts.bEnablePrf = BOOL(1);
        } else {
            opts.dwVersion = WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_3;
            opts.Extensions = WEBAUTHN_EXTENSIONS { cExtensions: 1, pExtensions: &mut ext };
        }
        opts.dwTimeoutMilliseconds = 60_000;
        opts.dwAuthenticatorAttachment = WEBAUTHN_AUTHENTICATOR_ATTACHMENT_CROSS_PLATFORM;
        opts.dwUserVerificationRequirement = WEBAUTHN_USER_VERIFICATION_REQUIREMENT_DISCOURAGED;
        opts.dwAttestationConveyancePreference = WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_NONE;
        // (a key that holds one of these is refused)
        let mut ids: Vec<Vec<u8>> = known.to_vec();
        let mut excluded: Vec<WEBAUTHN_CREDENTIAL> = ids
            .iter_mut()
            .map(|id| WEBAUTHN_CREDENTIAL {
                dwVersion: WEBAUTHN_CREDENTIAL_CURRENT_VERSION,
                cbId: id.len() as u32,
                pbId: id.as_mut_ptr(),
                pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
            })
            .collect();
        opts.CredentialList =
            WEBAUTHN_CREDENTIALS { cCredentials: excluded.len() as u32, pCredentials: excluded.as_mut_ptr() };
        unsafe {
            let att = WebAuthNAuthenticatorMakeCredential(HWND(hwnd as _), &rp, &user, &params, &cd, Some(&opts))
                .map_err(error)?;
            let a = &*att;
            let id = std::slice::from_raw_parts(a.pbCredentialId, a.cbCredentialId as usize).to_vec();
            // (a key or phone that turned PRF down will give no secret: say so now, not after a second touch)
            let refused = prf && a.dwVersion >= WEBAUTHN_CREDENTIAL_ATTESTATION_VERSION_5 && !a.bPrfEnabled.as_bool();
            WebAuthNFreeCredentialAttestation(Some(att));
            if refused {
                return Err(KeyError::NoSecret);
            }
            Ok(id)
        }
    }

    pub fn answer(hwnd: isize, creds: &[Vec<u8>]) -> Result<(Vec<u8>, Zeroizing<Vec<u8>>), KeyError> {
        if !available() {
            return Err(KeyError::Unavailable);
        }
        let mut ids: Vec<Vec<u8>> = creds.to_vec();
        let mut list: Vec<WEBAUTHN_CREDENTIAL> = ids
            .iter_mut()
            .map(|id| WEBAUTHN_CREDENTIAL {
                dwVersion: WEBAUTHN_CREDENTIAL_CURRENT_VERSION,
                cbId: id.len() as u32,
                pbId: id.as_mut_ptr(),
                pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
            })
            .collect();
        let mut salt = *SALT;
        let mut first = WEBAUTHN_HMAC_SECRET_SALT {
            cbFirst: salt.len() as u32,
            pbFirst: salt.as_mut_ptr(),
            cbSecond: 0,
            pbSecond: std::ptr::null_mut(),
        };
        let mut values = WEBAUTHN_HMAC_SECRET_SALT_VALUES {
            pGlobalHmacSalt: &mut first,
            cCredWithHmacSecretSaltList: 0,
            pCredWithHmacSecretSaltList: std::ptr::null_mut(),
        };
        let mut cd_json = client_data("webauthn.get");
        let cd = WEBAUTHN_CLIENT_DATA {
            dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
            cbClientDataJSON: cd_json.len() as u32,
            pbClientDataJSON: cd_json.as_mut_ptr(),
            pwszHashAlgId: WEBAUTHN_HASH_ALGORITHM_SHA_256,
        };
        let mut opts: WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS = unsafe { std::mem::zeroed() };
        opts.dwVersion = WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_6;
        opts.dwTimeoutMilliseconds = 60_000;
        opts.CredentialList = WEBAUTHN_CREDENTIALS { cCredentials: list.len() as u32, pCredentials: list.as_mut_ptr() };
        opts.dwAuthenticatorAttachment = WEBAUTHN_AUTHENTICATOR_ATTACHMENT_CROSS_PLATFORM;
        opts.dwUserVerificationRequirement = WEBAUTHN_USER_VERIFICATION_REQUIREMENT_DISCOURAGED;
        opts.pHmacSecretSaltValues = &mut values;
        let rp_id = HSTRING::from(RP_ID);
        unsafe {
            let a = WebAuthNAuthenticatorGetAssertion(HWND(hwnd as _), PCWSTR(rp_id.as_ptr()), &cd, Some(&opts))
                .map_err(error)?;
            let r = &*a;
            let got = if r.dwVersion >= WEBAUTHN_ASSERTION_VERSION_3 && !r.pHmacSecret.is_null() {
                let s = &*r.pHmacSecret;
                let out = Zeroizing::new(std::slice::from_raw_parts(s.pbFirst, s.cbFirst as usize).to_vec());
                let id = std::slice::from_raw_parts(r.Credential.pbId, r.Credential.cbId as usize).to_vec();
                Ok((id, out))
            } else {
                Err(KeyError::NoSecret)
            };
            WebAuthNFreeAssertion(a);
            got
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::KeyError;
    use zeroize::Zeroizing;

    pub fn available() -> bool {
        false
    }

    pub fn register(_: isize, _: &[Vec<u8>]) -> Result<Vec<u8>, KeyError> {
        Err(KeyError::Unavailable)
    }

    pub fn answer(_: isize, _: &[Vec<u8>]) -> Result<(Vec<u8>, Zeroizing<Vec<u8>>), KeyError> {
        Err(KeyError::Unavailable)
    }
}
