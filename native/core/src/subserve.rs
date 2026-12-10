//! A subscription for other devices: while it is on, `http://<this PC>:<port>/<secret>` gives the running
//! server cards that other devices can reach as share links (base64, the usual subscription format) and
//! `.../<secret>/clash` as a Clash file, so a phone app keeps them up to date.

use base64::Engine;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// the card types other devices can use from a subscription
pub const TYPES: [&str; 11] =
    ["shadowsocks", "hysteria2", "vless", "vmess", "trojan", "tuic", "anytls", "socks5", "mixed", "http", "https"];

/// whether card `p` belongs in the subscription: a type above, open to the network
pub fn shared(p: &Value) -> bool {
    let ib = &p["inbound"];
    let host = ib["host"].as_str().unwrap_or("");
    TYPES.contains(&ib["type"].as_str().unwrap_or(""))
        && !host.starts_with("127.")
        && host != "::1"
        && host != "localhost"
}

/// The share links of `cards` (devices reach a card open to every address at `lan_ip`)
pub fn links(cards: &[Value], lan_ip: &str) -> Vec<String> {
    cards.iter().filter(|p| shared(p)).map(|p| crate::links::client_url(p, lan_ip)).filter(|l| !l.is_empty()).collect()
}

fn yq(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// The same cards as a Clash file (proxies and one group that picks among them)
pub fn clash(cards: &[Value], lan_ip: &str) -> String {
    let mut proxies = vec![];
    let mut names = vec![];
    for p in cards.iter().filter(|p| shared(p)) {
        let ib = &p["inbound"];
        let s = |k: &str| ib[k].as_str().unwrap_or("").to_string();
        let host = match s("host").as_str() {
            "0.0.0.0" | "::" | "" => lan_ip.to_string(),
            h => h.to_string(),
        };
        let name = p["name"].as_str().unwrap_or("ProxyDock").to_string();
        let port = ib["port"].as_i64().unwrap_or(0);
        let head = format!("  - name: {}\n    server: {}\n    port: {port}\n", yq(&name), yq(&host));
        let auth = ib["auth_enabled"] == Value::Bool(true);
        let creds = || {
            if auth {
                format!("    username: {}\n    password: {}\n", yq(&s("username")), yq(&s("password")))
            } else {
                String::new()
            }
        };
        let body = match s("type").as_str() {
            "shadowsocks" => {
                format!(
                    "    type: ss\n    cipher: {}\n    password: {}\n    udp: true\n",
                    yq(&s("ss_method")),
                    yq(&s("ss_password"))
                )
            }
            "hysteria2" => {
                let mut b = format!("    type: hysteria2\n    password: {}\n", yq(&s("hy2_password")));
                if s("tls_cert").is_empty() {
                    b += "    skip-cert-verify: true\n";
                }
                if !s("hy2_obfs_password").is_empty() {
                    b += &format!("    obfs: salamander\n    obfs-password: {}\n", yq(&s("hy2_obfs_password")));
                }
                b
            }
            t @ ("vless" | "vmess" | "trojan" | "tuic" | "anytls") => {
                let sec = s("srv_security");
                let skip = format!("    skip-cert-verify: {}\n", s("tls_cert").is_empty());
                let mut b = format!("    type: {t}\n    udp: true\n");
                match t {
                    "vless" | "vmess" => {
                        b += &format!("    uuid: {}\n", yq(&s("srv_uuid")));
                        if t == "vmess" {
                            b += "    alterId: 0\n    cipher: auto\n";
                        }
                        if sec != "none" {
                            b += "    tls: true\n";
                            if !s("srv_flow").is_empty() && t == "vless" {
                                b += &format!("    flow: {}\n", yq(&s("srv_flow")));
                            }
                        }
                        if sec == "reality" {
                            let hs = s("reality_handshake");
                            let sni = hs.rsplit_once(':').map_or(hs.as_str(), |(h, _)| h).to_string();
                            b += &format!(
                                "    servername: {}\n    client-fingerprint: chrome\n    reality-opts:\n      public-key: {}\n      short-id: {}\n",
                                yq(&sni),
                                yq(&s("reality_public_key")),
                                yq(&s("reality_short_id"))
                            );
                        } else if sec == "tls" {
                            b += &skip;
                        }
                    }
                    "tuic" => {
                        b += &format!(
                            "    uuid: {}\n    password: {}\n    alpn: [h3]\n    congestion-controller: bbr\n{skip}",
                            yq(&s("srv_uuid")),
                            yq(&s("srv_password"))
                        );
                    }
                    _ => b += &format!("    password: {}\n{skip}", yq(&s("srv_password"))),
                }
                b
            }
            "socks5" | "mixed" => format!("    type: socks5\n{}    udp: true\n", creds()),
            "http" => format!("    type: http\n{}", creds()),
            "https" => format!(
                "    type: http\n    tls: true\n    skip-cert-verify: {}\n{}",
                s("tls_cert").is_empty(),
                creds()
            ),
            _ => continue,
        };
        proxies.push(head + &body);
        names.push(yq(&name));
    }
    let mut out = String::from("# ProxyDock\nproxies:\n");
    if proxies.is_empty() {
        out = String::from("# ProxyDock\nproxies: []\n");
    } else {
        out += &proxies.concat();
    }
    out += &format!(
        "proxy-groups:\n  - name: ProxyDock\n    type: select\n    proxies: [{}]\nrules:\n  - MATCH,{}\n",
        if names.is_empty() { "DIRECT".to_string() } else { names.join(", ") },
        if names.is_empty() { "DIRECT" } else { "ProxyDock" }
    );
    out
}

/// what the server hands out: the secret path, the links, the Clash file
#[derive(Default)]
pub struct Content {
    pub secret: String,
    pub links: Vec<String>,
    pub clash: String,
}

/// A running subscription server; stops when dropped
pub struct Server {
    pub port: u16,
    pub content: Arc<Mutex<Content>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    /// listen on `ip` (every address: 0.0.0.0), port `port`
    pub fn start(ip: std::net::IpAddr, port: u16) -> std::io::Result<Server> {
        let listener = TcpListener::bind(SocketAddr::new(ip, port))?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let content = Arc::new(Mutex::new(Content::default()));
        let (flag, c) = (stop.clone(), content.clone());
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((s, _)) => {
                        let c = c.clone();
                        std::thread::spawn(move || answer(s, &c));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        });
        Ok(Server { port, content, stop, thread: Some(thread) })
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

fn answer(mut s: TcpStream, content: &Mutex<Content>) {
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
    let path = line.split_whitespace().nth(1).unwrap_or("").split('?').next().unwrap_or("").to_string();
    let found = {
        let c = content.lock().unwrap_or_else(|e| e.into_inner());
        let base = format!("/{}", c.secret);
        if c.secret.is_empty() {
            None
        } else if path == base {
            let text = base64::engine::general_purpose::STANDARD.encode(c.links.join("\n"));
            Some(("text/plain; charset=utf-8", text))
        } else if path == format!("{base}/clash") {
            Some(("text/yaml; charset=utf-8", c.clash.clone()))
        } else {
            None
        }
    };
    let reply = match found {
        Some((ty, body)) => format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {ty}\r\nContent-Length: {}\r\nProfile-Update-Interval: 6\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
        None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
    };
    let _ = s.write_all(reply.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cards() -> Vec<Value> {
        vec![
            json!({"name": "SS", "inbound": {"type": "shadowsocks", "host": "0.0.0.0", "port": 8388,
                "ss_method": "aes-128-gcm", "ss_password": "pw"}}),
            json!({"name": "Hy", "inbound": {"type": "hysteria2", "host": "0.0.0.0", "port": 8443, "hy2_password": "h"}}),
            json!({"name": "Local", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": 1080}}),
            json!({"name": "Mix", "inbound": {"type": "mixed", "host": "192.168.0.5", "port": 7890,
                "auth_enabled": true, "username": "u", "password": "p"}}),
        ]
    }

    #[test]
    fn links_and_clash() {
        let l = links(&cards(), "192.168.0.5");
        assert_eq!(l.len(), 3, "the local-only card is left out: {l:?}");
        assert!(l[0].starts_with("ss://") && l[0].contains("@192.168.0.5:8388"));
        let y = clash(&cards(), "192.168.0.5");
        let parsed = crate::clash::proxies(&y).unwrap().0;
        assert_eq!(parsed.len(), 3, "{y}");
        assert!(y.contains("skip-cert-verify: true") && y.contains("username: \"u\""));
        assert!(clash(&[], "x").contains("proxies: []"));
    }

    #[test]
    fn server_cards_in_clash() {
        let uuid = "0b5b8d9e-1234-4567-89ab-0123456789ab";
        let ib = |t: &str, extra: Value| {
            let mut i = json!({"type": t, "host": "0.0.0.0", "port": 8443, "srv_uuid": uuid, "srv_password": "pw",
                "tls_cert": "", "srv_security": "tls"});
            for (k, v) in extra.as_object().unwrap() {
                i[k] = v.clone();
            }
            json!({"name": t, "inbound": i})
        };
        let cards = vec![
            ib(
                "vless",
                json!({"srv_security": "reality", "reality_public_key": "PUB", "reality_short_id": "ab",
                "reality_handshake": "www.microsoft.com:443", "srv_flow": "xtls-rprx-vision"}),
            ),
            ib("vmess", json!({})),
            ib("trojan", json!({})),
            ib("tuic", json!({})),
            ib("anytls", json!({})),
        ];
        let text = clash(&cards, "192.168.0.5");
        let (got, skipped) = crate::clash::proxies(&text).unwrap();
        assert_eq!((got.len(), skipped), (5, 0), "{text}");
        assert_eq!(got[0].0["security"], "reality");
        assert_eq!(got[0].0["reality_public_key"], "PUB");
        assert_eq!(got[2].0["tls_verify"], json!(false));
    }

    #[test]
    fn serves_only_under_the_secret() {
        let port = crate::util::free_port().unwrap();
        let srv = Server::start([127, 0, 0, 1].into(), port).unwrap();
        {
            let mut c = srv.content.lock().unwrap();
            c.secret = "abc".into();
            c.links = links(&cards(), "10.0.0.1");
            c.clash = clash(&cards(), "10.0.0.1");
        }
        let get = |path: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        };
        let r = get("/abc");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        let body = r.split("\r\n\r\n").nth(1).unwrap();
        let text = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(body).unwrap()).unwrap();
        assert_eq!(text.lines().count(), 3);
        assert!(get("/abc/clash").contains("proxy-groups"));
        assert!(get("/").starts_with("HTTP/1.1 404"));
        assert!(get("/ab").starts_with("HTTP/1.1 404"));
    }
}
