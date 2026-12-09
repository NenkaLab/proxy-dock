//! A card's PAC file (proxy auto-config): `http://<card address>:<pac_port>/proxy.pac` while the card runs, so a
//! browser or a phone set to "automatic proxy" sends the web through the card and local addresses straight.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// the card types a PAC file can point at
pub const PAC_TYPES: [&str; 3] = ["http", "mixed", "socks5"];

/// The PAC file for a card of type `t` listening on `host:port`
pub fn pac_text(t: &str, host: &str, port: u16) -> String {
    let addr = crate::net::host_port(host, port as i64);
    let proxy = if t == "socks5" { format!("SOCKS5 {addr}; SOCKS {addr}") } else { format!("PROXY {addr}") };
    // (no "; DIRECT" at the end: when the card is off, the web does not leak past it)
    format!(
        r#"// ProxyDock
function FindProxyForURL(url, host) {{
  if (isPlainHostName(host) || host == "localhost" || shExpMatch(host, "*.local") || shExpMatch(host, "*.lan"))
    return "DIRECT";
  if (/^\d+\.\d+\.\d+\.\d+$/.test(host) && (isInNet(host, "10.0.0.0", "255.0.0.0") ||
      isInNet(host, "172.16.0.0", "255.240.0.0") || isInNet(host, "192.168.0.0", "255.255.0.0") ||
      isInNet(host, "127.0.0.0", "255.0.0.0") || isInNet(host, "169.254.0.0", "255.255.0.0")))
    return "DIRECT";
  return "{proxy}";
}}
"#
    )
}

/// The PAC address of a card (its own address; a card open to the network shows this PC's LAN address)
pub fn pac_url(inbound: &serde_json::Value) -> Option<String> {
    let pac_port = inbound["pac_port"].as_u64().filter(|p| (1..=65535).contains(p))?;
    let host = inbound["host"].as_str().unwrap_or("127.0.0.1");
    let host = if matches!(host, "0.0.0.0" | "::" | "") { crate::wg::local_lan_ip() } else { host.to_string() };
    Some(format!("http://{}/proxy.pac", crate::net::host_port(&host, pac_port as i64)))
}

/// A running PAC server; stops when dropped
pub struct Server {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    /// listen on the card's host and `pac_port`, answering for the card of type `t` on `port`
    pub fn start(t: &str, host: &str, port: u16, pac_port: u16) -> std::io::Result<Server> {
        let ip: IpAddr = match host {
            "" | "0.0.0.0" => IpAddr::from([0, 0, 0, 0]),
            "::" => IpAddr::from([0u16; 8]),
            h => h.trim_matches(['[', ']']).parse().map_err(std::io::Error::other)?,
        };
        let listener = TcpListener::bind(SocketAddr::new(ip, pac_port))?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (flag, t, open) = (stop.clone(), t.to_string(), ip.is_unspecified());
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((s, _)) => {
                        // a card open to the network: the address the asker reached it on
                        let h = if open {
                            s.local_addr().map(|a| a.ip().to_string()).unwrap_or_else(|_| "127.0.0.1".into())
                        } else {
                            ip.to_string()
                        };
                        let text = pac_text(&t, &h, port);
                        std::thread::spawn(move || answer(s, &text));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(100))
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        });
        Ok(Server { stop, thread: Some(thread) })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn answer(mut s: TcpStream, text: &str) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut req = vec![];
    let mut buf = [0u8; 1024];
    while !req.windows(4).any(|w| w == b"\r\n\r\n") && req.len() < 16 * 1024 {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => req.extend_from_slice(&buf[..n]),
        }
    }
    let line = String::from_utf8_lossy(&req);
    let path = line.split_whitespace().nth(1).unwrap_or("");
    let path = path.split('?').next().unwrap_or("");
    let head_only = line.starts_with("HEAD ");
    let reply = if matches!(path, "/proxy.pac" | "/wpad.dat" | "/") {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n{}",
            text.len(),
            if head_only { "" } else { text }
        )
    } else {
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
    };
    let _ = s.write_all(reply.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_server() {
        let t = pac_text("socks5", "192.168.0.5", 1080);
        assert!(t.contains(r#"return "SOCKS5 192.168.0.5:1080; SOCKS 192.168.0.5:1080";"#), "{t}");
        assert!(!t.contains("; DIRECT\""));
        assert!(pac_text("mixed", "::1", 7890).contains(r#""PROXY [::1]:7890""#));
        let port = crate::util::free_port().unwrap();
        let srv = Server::start("http", "127.0.0.1", 8080, port).unwrap();
        let get = |path: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        };
        let r = get("/proxy.pac");
        assert!(r.starts_with("HTTP/1.1 200") && r.contains("PROXY 127.0.0.1:8080"), "{r}");
        assert!(get("/other").starts_with("HTTP/1.1 404"));
        drop(srv);
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "closed when dropped");
    }
}
