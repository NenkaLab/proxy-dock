//! Address helpers (Python: `common.split_host_port`, `is_ip_literal`, `valid_domain`, `strip_scope`).

use std::net::IpAddr;

/// 'host:port', '[v6]:port' for IPv6
pub fn host_port(host: &str, port: i64) -> String {
    if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }
}

pub fn strip_scope(addr: &str) -> &str {
    addr.split('%').next().unwrap_or(addr)
}

pub fn is_ip_literal(host: &str) -> bool {
    strip_scope(host).parse::<IpAddr>().is_ok()
}

pub fn valid_domain(addr: &str) -> bool {
    !addr.is_empty() && !addr.chars().any(|c| (c as u32) < 33 || c as u32 == 0x7f) && addr.chars().count() <= 255
}

#[derive(Debug, PartialEq)]
pub struct BadAddress;

/// the host of 'host:port' / '[v6]:port' (a client's address in a log line: its IP), or the text itself
pub fn host_of(addr: &str) -> String {
    split_host_port(addr, Some(0)).map(|(h, _)| h).unwrap_or_else(|_| addr.to_string())
}

/// 'host:port' / '[v6]:port' -> (host, port); without a port, `default_port` (error if None).
pub fn split_host_port(s: &str, default_port: Option<u16>) -> Result<(String, u16), BadAddress> {
    let s = s.trim();
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        let (host, rest) = rest.split_once(']').unwrap_or((rest, ""));
        (host, rest.strip_prefix(':').unwrap_or(""))
    } else if s.matches(':').count() == 1 {
        s.rsplit_once(':').unwrap()
    } else {
        (s, "")
    };
    if port.is_empty() {
        return default_port.map(|p| (host.to_string(), p)).ok_or(BadAddress);
    }
    // Python int(): surrounding spaces allowed, sign allowed (then rejected by the range check)
    let p: i64 = port.trim().parse().map_err(|_| BadAddress)?;
    if !(1..65536).contains(&p) {
        return Err(BadAddress);
    }
    Ok((host.to_string(), p as u16))
}

/// `TcpStream::try_clone`, the copy kept from the programs this one starts. On Windows std's copy is inheritable
/// (WSADuplicateSocket): every process started afterwards (sing-box, the updater, the next copy of ProxyDock) would
/// hold the connection open after this one ended, and the other side would never see it close.
pub fn clone_stream(s: &std::net::TcpStream) -> std::io::Result<std::net::TcpStream> {
    #[allow(clippy::disallowed_methods)]
    let copy = s.try_clone()?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        if unsafe { SetHandleInformation(copy.as_raw_socket() as _, HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_port_forms() {
        assert_eq!(split_host_port("1.1.1.1:5353", None), Ok(("1.1.1.1".into(), 5353)));
        assert_eq!(split_host_port("[::1]:53", None), Ok(("::1".into(), 53)));
        assert_eq!(split_host_port("[::1]", Some(53)), Ok(("::1".into(), 53)));
        assert_eq!(split_host_port("::1", Some(53)), Ok(("::1".into(), 53)));
        assert_eq!(split_host_port("dns.google", Some(853)), Ok(("dns.google".into(), 853)));
        assert_eq!(split_host_port("a:0", None), Err(BadAddress));
        assert_eq!(split_host_port("a:x", None), Err(BadAddress));
        assert_eq!(split_host_port("a", None), Err(BadAddress));
    }

    #[cfg(windows)]
    #[test]
    fn a_cloned_stream_is_not_inherited() {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let c = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let copy = clone_stream(&c).unwrap();
        let mut flags = 0u32;
        assert_ne!(unsafe { GetHandleInformation(copy.as_raw_socket() as _, &mut flags) }, 0);
        assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
    }
}
