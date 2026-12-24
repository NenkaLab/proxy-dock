//! Time-based one-time codes (RFC 6238 TOTP: HMAC-SHA1, 6 digits, 30 seconds), the app lock's second step. Any
//! authenticator app reads the `otpauth://` link from a QR code.

use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::Zeroizing;

pub const DIGITS: u32 = 6;
pub const PERIOD: i64 = 30;
/// steps either side of now that are still taken (a phone's clock a little off)
const SKEW: i64 = 1;

/// a secret's bytes (wiped when dropped)
pub type SecretBytes = Zeroizing<Vec<u8>>;

/// a new secret (20 random bytes, as RFC 4226 suggests)
pub fn new_secret() -> SecretBytes {
    let mut b = Zeroizing::new(vec![0u8; 20]);
    SystemRandom::new().fill(&mut b[..]).expect("random");
    b
}

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32 without padding (what authenticator apps take)
pub fn base32(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    for chunk in bytes.chunks(5) {
        let mut buf = [0u8; 5];
        buf[..chunk.len()].copy_from_slice(chunk);
        let n = u64::from_be_bytes([0, 0, 0, buf[0], buf[1], buf[2], buf[3], buf[4]]);
        let chars = (chunk.len() * 8).div_ceil(5);
        for i in 0..chars {
            out.push(B32[((n >> (35 - i * 5)) & 31) as usize] as char);
        }
    }
    out
}

/// base32 back to bytes (spaces, dashes, lower case and padding allowed)
pub fn unbase32(text: &str) -> Option<Zeroizing<Vec<u8>>> {
    let mut out = Zeroizing::new(Vec::new());
    let (mut acc, mut bits) = (0u64, 0u32);
    for c in text.chars().filter(|c| !matches!(c, ' ' | '-' | '=')) {
        let v = B32.iter().position(|&b| b as char == c.to_ascii_uppercase())? as u64;
        acc = (acc << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// the code for time step `step`
pub fn code_at(secret: &[u8], step: i64) -> u32 {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let mac = hmac::sign(&key, &step.to_be_bytes());
    let h = mac.as_ref();
    let at = (h[h.len() - 1] & 0x0f) as usize;
    let n = u32::from_be_bytes([h[at] & 0x7f, h[at + 1], h[at + 2], h[at + 3]]);
    n % 10u32.pow(DIGITS)
}

pub fn step_of(unix: i64) -> i64 {
    unix.div_euclid(PERIOD)
}

/// The step a typed code belongs to, when it is right for a step near `unix` and newer than `last` (a code is
/// taken once). Spaces in the code are ignored.
pub fn verify(secret: &[u8], code: &str, unix: i64, last: i64) -> Option<i64> {
    let digits: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() != DIGITS as usize || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let typed: u32 = digits.parse().ok()?;
    let now = step_of(unix);
    (now - SKEW..=now + SKEW).find(|&s| s > last && code_at(secret, s) == typed)
}

/// the link an authenticator app reads from the QR code
pub fn uri(secret: &[u8], account: &str) -> String {
    let enc = |s: &str| -> String {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect()
    };
    format!(
        "otpauth://totp/RouteDock:{}?secret={}&issuer=RouteDock&algorithm=SHA1&digits={DIGITS}&period={PERIOD}",
        enc(account),
        base32(secret)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_vectors() {
        // RFC 6238 appendix B, SHA-1, 8 digits there: the last 6 digits here
        let secret = b"12345678901234567890";
        for (t, code8) in [(59, 94287082u32), (1111111109, 7081804), (1234567890, 89005924), (2000000000, 69279037)] {
            assert_eq!(code_at(secret, step_of(t)), code8 % 1_000_000, "t={t}");
        }
    }

    #[test]
    fn base32_both_ways() {
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32(b"12345678901234567890"), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(&unbase32("mzxw 6ytb-oi==").unwrap()[..], b"foobar");
        assert!(unbase32("not base32!").is_none());
    }

    #[test]
    fn codes_are_taken_once_and_near_now() {
        let secret = b"12345678901234567890";
        let t = 1_800_000_000;
        let now = format!("{:06}", code_at(secret, step_of(t)));
        let step = verify(secret, &now, t, 0).unwrap();
        assert_eq!(verify(secret, &now, t, step), None, "used once");
        let prev = format!("{:06}", code_at(secret, step_of(t) - 1));
        assert!(verify(secret, &prev, t, 0).is_some(), "30 s late is fine");
        let old = format!("{:06}", code_at(secret, step_of(t) - 3));
        assert_eq!(verify(secret, &old, t, 0), None);
        assert_eq!(verify(secret, "12345", t, 0), None);
        let spaced = format!("{} {}", &now[..3], &now[3..]);
        assert!(verify(secret, &spaced, t, 0).is_some());
        assert!(uri(secret, "My PC").starts_with("otpauth://totp/RouteDock:My%20PC?secret=GEZDGNBV"));
    }
}
