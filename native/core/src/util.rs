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

/// A port free on `ip` for both TCP and UDP (HTTP/3 next to HTTPS). The UDP side picks it: a port the system picks
/// for TCP can fall in a range Windows keeps for UDP alone (Hyper-V, WinNAT), where UDP gets "access denied"
pub fn free_port_tcp_udp(ip: std::net::IpAddr) -> std::io::Result<u16> {
    let mut last = std::io::Error::other("no free port");
    for _ in 0..20 {
        let u = std::net::UdpSocket::bind((ip, 0))?;
        let port = u.local_addr()?.port();
        match std::net::TcpListener::bind((ip, port)) {
            Ok(_) => return Ok(port),
            Err(e) => last = e,
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_for_tcp_and_udp() {
        let ip: std::net::IpAddr = [127, 0, 0, 1].into();
        let p = free_port_tcp_udp(ip).unwrap();
        let _t = std::net::TcpListener::bind((ip, p)).unwrap();
        let _u = std::net::UdpSocket::bind((ip, p)).unwrap();
    }

    #[test]
    fn helpers() {
        assert_eq!(hex(&[0, 0xab, 0x10]), "00ab10");
        assert_eq!(random_hex(8).len(), 16);
        assert_ne!(random_bytes(16), random_bytes(16));
        assert!(free_port().unwrap() > 0);
    }
}
