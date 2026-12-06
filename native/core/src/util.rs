//! Small helpers more than one module needs.

use ring::rand::{SecureRandom, SystemRandom};

/// lower-case hex of bytes
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// bytes from the system's secure random source
pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    // (it does not fail on any system the app runs on; going on with zeros would hand out guessable tokens)
    SystemRandom::new().fill(&mut buf).expect("the system's secure random source");
    buf
}

/// `bytes` random bytes as hex (tokens, passwords the app makes for itself)
pub fn random_hex(bytes: usize) -> String {
    hex(&random_bytes(bytes))
}

/// a TCP port on 127.0.0.1 that is free now
pub fn free_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(hex(&[0, 0xab, 0x10]), "00ab10");
        assert_eq!(random_hex(8).len(), 16);
        assert_ne!(random_bytes(16), random_bytes(16));
        assert!(free_port().unwrap() > 0);
    }
}
