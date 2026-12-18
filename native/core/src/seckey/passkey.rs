//! A passkey that gives no secret (a phone's passkey app without PRF, Samsung's among them) as a way to unlock on
//! this PC only: the slot's key is kept in the OS account's store, like the PIN's part, and the passkey's signature
//! over a fresh challenge from the core is the check. The public key is saved when it is added.
//!
//! Weaker than the other key ways: someone signed in as this OS account can read the stored part without the
//! phone. It is still a real check against anyone at the window, and the file alone opens nothing elsewhere.

use ring::signature::{ECDSA_P256_SHA256_ASN1, UnparsedPublicKey};

/// a P-256 public key as SEC1 bytes: 0x04, x, y
pub const KEY_LEN: usize = 65;
/// the authenticator data's "user present" flag
const FLAG_UP: u8 = 0x01;
/// ... and "attested credential data included" (registration)
const FLAG_AT: u8 = 0x40;

/// The core's challenge for passkey signatures: random from the start, new after every try (so a signature cannot
/// be used twice).
pub struct Challenge([u8; 32]);

impl Default for Challenge {
    fn default() -> Self {
        let mut c = Challenge([0; 32]);
        c.renew();
        c
    }
}

impl Challenge {
    pub fn renew(&mut self) {
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut self.0).expect("random");
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// as the window gets it (base64)
    pub fn text(&self) -> String {
        super::b64(&self.0)
    }
}

/// The client data WebAuthn signs (its SHA-256): the type and the challenge (standard base64) are checked.
pub fn client_data(kind: &str, challenge: &[u8]) -> Vec<u8> {
    serde_json::json!({"type": kind, "challenge": super::b64(challenge), "origin": super::fido::RP_ID})
        .to_string()
        .into_bytes()
}

/// Whether `sig` is the passkey `key`'s signature for ProxyDock over this `challenge`: the authenticator data is
/// for ProxyDock's relying party with the user present, and the client data asks for an assertion with the challenge.
pub fn verify(key: &[u8], auth: &[u8], client: &[u8], sig: &[u8], challenge: &[u8]) -> bool {
    if key.len() != KEY_LEN || auth.len() < 37 || challenge.is_empty() {
        return false;
    }
    let rp = ring::digest::digest(&ring::digest::SHA256, super::fido::RP_ID.as_bytes());
    if &auth[..32] != rp.as_ref() || auth[32] & FLAG_UP == 0 {
        return false;
    }
    let Ok(cd) = serde_json::from_slice::<serde_json::Value>(client) else { return false };
    if cd["type"] != "webauthn.get" || cd["challenge"].as_str() != Some(super::b64(challenge).as_str()) {
        return false;
    }
    let mut msg = auth.to_vec();
    msg.extend_from_slice(ring::digest::digest(&ring::digest::SHA256, client).as_ref());
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, key).verify(&msg, sig).is_ok()
}

/// The new credential's public key (SEC1, P-256) from a registration's authenticator data, or None when it is not
/// an ES256 key.
pub fn key_of(auth: &[u8]) -> Option<Vec<u8>> {
    // rpIdHash(32) flags(1) signCount(4) aaguid(16) credIdLen(2) credId, then the COSE key
    if auth.len() < 55 || auth[32] & FLAG_AT == 0 {
        return None;
    }
    let n = u16::from_be_bytes([auth[53], auth[54]]) as usize;
    let cose = auth.get(55 + n..)?;
    let (mut kty, mut alg, mut crv, mut x, mut y) = (None, None, None, None, None);
    let mut c = Cbor { b: cose, i: 0 };
    for _ in 0..c.map()? {
        match c.int()? {
            1 => kty = c.int(),
            3 => alg = c.int(),
            -1 => crv = c.int(),
            -2 => x = c.bytes(),
            -3 => y = c.bytes(),
            _ => c.skip()?,
        }
    }
    // EC2, ES256, P-256
    if (kty, alg, crv) != (Some(2), Some(-7), Some(1)) {
        return None;
    }
    let (x, y) = (x?, y?);
    if x.len() != 32 || y.len() != 32 {
        return None;
    }
    let mut key = vec![0x04];
    key.extend_from_slice(x);
    key.extend_from_slice(y);
    Some(key)
}

/// just enough CBOR for a COSE key: maps, integers, byte and text strings
struct Cbor<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Cbor<'a> {
    fn head(&mut self) -> Option<(u8, u64)> {
        let ib = *self.b.get(self.i)?;
        self.i += 1;
        let (major, info) = (ib >> 5, ib & 31);
        let n = match info {
            0..=23 => u64::from(info),
            24..=27 => {
                let len = 1usize << (info - 24);
                let s = self.b.get(self.i..self.i + len)?;
                self.i += len;
                s.iter().fold(0u64, |a, &x| (a << 8) | u64::from(x))
            }
            _ => return None,
        };
        Some((major, n))
    }

    fn map(&mut self) -> Option<u64> {
        match self.head()? {
            (5, n) if n <= 16 => Some(n),
            _ => None,
        }
    }

    fn int(&mut self) -> Option<i64> {
        match self.head()? {
            (0, n) => i64::try_from(n).ok(),
            (1, n) => i64::try_from(n).ok().map(|n| -1 - n),
            _ => None,
        }
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        match self.head()? {
            (2 | 3, n) => {
                let s = self.b.get(self.i..self.i + n as usize)?;
                self.i += n as usize;
                Some(s)
            }
            _ => None,
        }
    }

    fn skip(&mut self) -> Option<()> {
        let at = self.i;
        match self.head()? {
            (0 | 1 | 7, _) => Some(()),
            (2 | 3, _) => {
                self.i = at;
                self.bytes().map(|_| ())
            }
            _ => None,
        }
    }
}

/// The debug builds' software passkey: one P-256 key kept in the temp folder (so it survives a restart).
/// (public for the controller's tests; release builds never call it)
#[doc(hidden)]
pub mod mock {
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};

    /// its one credential's ID
    pub const CRED: &[u8] = b"proxydock-mock-passkey";

    fn pair() -> Option<EcdsaKeyPair> {
        let rng = ring::rand::SystemRandom::new();
        let path = std::env::temp_dir().join("proxydock-mock-passkey.p8");
        let pkcs8 = match std::fs::read(&path) {
            Ok(b) => b,
            Err(_) => {
                let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).ok()?;
                std::fs::write(&path, doc.as_ref()).ok()?;
                doc.as_ref().to_vec()
            }
        };
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &pkcs8, &rng).ok()
    }

    /// its public key (SEC1)
    pub fn key() -> Option<Vec<u8>> {
        Some(pair()?.public_key().as_ref().to_vec())
    }

    /// authenticator data, client data and signature for `challenge`
    pub fn sign(challenge: &[u8]) -> Option<(Vec<u8>, Vec<u8>, Vec<u8>)> {
        let mut auth =
            ring::digest::digest(&ring::digest::SHA256, super::super::fido::RP_ID.as_bytes()).as_ref().to_vec();
        auth.extend_from_slice(&[super::FLAG_UP, 0, 0, 0, 0]);
        let client = super::client_data("webauthn.get", challenge);
        let mut msg = auth.clone();
        msg.extend_from_slice(ring::digest::digest(&ring::digest::SHA256, &client).as_ref());
        let sig = pair()?.sign(&ring::rand::SystemRandom::new(), &msg).ok()?;
        Some((auth, client, sig.as_ref().to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_are_checked() {
        let challenge = [7u8; 32];
        let key = mock::key().unwrap();
        let (auth, client, sig) = mock::sign(&challenge).unwrap();
        assert!(verify(&key, &auth, &client, &sig, &challenge));
        // another challenge (a replay), another key, a changed byte: refused
        assert!(!verify(&key, &auth, &client, &sig, &[8u8; 32]));
        let mut other = key.clone();
        other[10] ^= 1;
        assert!(!verify(&other, &auth, &client, &sig, &challenge));
        let mut bad = sig.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(!verify(&key, &auth, &client, &bad, &challenge));
        // no user presence
        let mut absent = auth.clone();
        absent[32] = 0;
        assert!(!verify(&key, &absent, &client, &sig, &challenge));
    }

    #[test]
    fn public_key_from_registration() {
        // the authenticator data a Samsung passkey sent at registration (2026-12-19)
        let hex = "ef0591def2c9ce7835eeb3a00cd179b42f02a12be9d28ed4ded42cb0e66522d55d0000000053414d53554e4700000000000000000000206941b02ad793e30bdfac2fc2ad0c1107b92421d68aafcfa1b379c3643f2ef460a5010203262001215820ab6202cec5c1afff1abedef869a92444b0da5f863f376df25c2c3ea774547fbe2258209455b952bc64138dc36c69a081090638f795abb54cd2537d3959733de3c854c3";
        let auth: Vec<u8> =
            (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let key = key_of(&auth).unwrap();
        assert_eq!(key.len(), KEY_LEN);
        assert_eq!(key[0], 4);
        assert_eq!(&key[1..5], &[0xab, 0x62, 0x02, 0xce]);
        assert!(key_of(&auth[..60]).is_none());
    }
}
