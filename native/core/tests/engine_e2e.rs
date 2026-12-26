//! Cards on the real sing-box (bin/<platform>/ of the repository; skipped when it is not there). Everything runs on
//! loopback in a temporary run folder.

use routedock_core::log::Level;
use routedock_core::singbox::process::{Engine, EngineEnv, Hooks, StartError};
use routedock_core::singbox::{self, guard};
use routedock_core::{config, graph};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// the bundled sing-box, or the one in ROUTEDOCK_TEST_SINGBOX (to try a newer version: every test runs on it)
fn exe() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ROUTEDOCK_TEST_SINGBOX").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    singbox::find(singbox::EXE, "", &[root])
}

/// a port free for TCP and UDP both (cards listen on both; Windows keeps some ranges for UDP alone)
fn free_port() -> u16 {
    routedock_core::util::free_port_tcp_udp([127, 0, 0, 1].into()).unwrap()
}

/// a card from a tiny graph: inbound block -> outbound block
fn card(inbound: Value, outbound: Value) -> Value {
    let g = graph::validate(&json!({
        "inbounds": [{"id": "card1", "name": "test", "inbound": inbound, "target": "out1"}],
        "outbounds": [{"id": "out1", "outbound": outbound}],
    }));
    Value::Object(graph::compile(&g).remove(0))
}

struct Log(Arc<Mutex<Vec<(Level, String)>>>);

impl Log {
    fn hooks() -> (Hooks, Log, Arc<Mutex<Vec<String>>>) {
        let entries = Arc::new(Mutex::new(vec![]));
        let died = Arc::new(Mutex::new(vec![]));
        let (e, d) = (entries.clone(), died.clone());
        let hooks = Hooks {
            log: Arc::new(move |lv, m| e.lock().unwrap().push((lv, m.to_string()))),
            died: Arc::new(move |m| d.lock().unwrap().push(m)),
        };
        (hooks, Log(entries), died)
    }

    fn wait_for(&self, what: impl Fn(&(Level, String)) -> bool, secs: u64) -> bool {
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            if self.0.lock().unwrap().iter().any(&what) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }
}

/// The run folder (and the bans file in it) is process-wide: the tests of this file take turns.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn env(dir: &std::path::Path) -> EngineEnv {
    guard::set_run_dir(dir.to_path_buf());
    EngineEnv {
        exe: exe().unwrap(),
        run_dir: dir.to_path_buf(),
        bans_path: guard::bans_path(),
        rulesets: vec![],
        cert: None,
        exclude_paths: vec![],
        helper: None,
        bypass: vec![],
        app_on: true,
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("routedock-e2e-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// a TCP server that answers every line with "echo: <line>"
fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut s = s;
                let mut buf = [0u8; 4096];
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut out = b"echo: ".to_vec();
                    out.extend_from_slice(&buf[..n]);
                    if s.write_all(&out).is_err() {
                        break;
                    }
                }
            });
        }
    });
    port
}

/// SOCKS5 CONNECT with username / password; Ok(stream) when the proxy accepted
fn socks5(proxy: u16, user: &str, pass: &str, dest_port: u16) -> std::io::Result<TcpStream> {
    let mut s = TcpStream::connect(("127.0.0.1", proxy))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.write_all(&[5, 1, 2])?;
    let mut r = [0u8; 2];
    s.read_exact(&mut r)?;
    let mut auth = vec![1, user.len() as u8];
    auth.extend_from_slice(user.as_bytes());
    auth.push(pass.len() as u8);
    auth.extend_from_slice(pass.as_bytes());
    s.write_all(&auth)?;
    s.read_exact(&mut r)?;
    if r[1] != 0 {
        return Err(std::io::Error::other("auth refused"));
    }
    s.write_all(&[5, 1, 0, 1, 127, 0, 0, 1, (dest_port >> 8) as u8, dest_port as u8])?;
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep)?;
    if rep[1] != 0 {
        return Err(std::io::Error::other(format!("connect refused ({})", rep[1])));
    }
    Ok(s)
}

#[test]
fn socks5_card_relays_counts_and_logs() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("socks");
    let port = free_port();
    let echo = echo_server();
    let p = card(
        json!({"type": "socks5", "host": "127.0.0.1", "port": port, "auth_enabled": true, "username": "u", "password": "pw"}),
        json!({"type": "direct"}),
    );
    let glob = config::validate_global(&json!({"log_close": true}));
    let (hooks, log, died) = Log::hooks();
    let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    // (the settings went over stdin: no file holds the password)
    assert!(!dir.join("card1.json").exists());
    assert!(engine.config_text().contains("\"pw\""));

    // a relayed connection: data both ways, a TCP log line
    let mut s = socks5(port, "u", "pw", echo).expect("socks5 connect");
    s.write_all(&vec![b'x'; 50_000]).unwrap();
    let mut got = vec![0u8; 50_006];
    s.read_exact(&mut got).unwrap();
    assert!(got.starts_with(b"echo: "));
    assert!(
        log.wait_for(|(lv, m)| *lv == Level::Tcp && m.contains(&format!("-> 127.0.0.1:{echo}")), 5),
        "{:?}",
        log.0.lock().unwrap()
    );

    // the way it took: the outbound sing-box chose, mapped to the exit block (a log line -> the canvas)
    let who = log
        .0
        .lock()
        .unwrap()
        .iter()
        .find(|(lv, m)| *lv == Level::Tcp && m.contains(&format!("-> 127.0.0.1:{echo}")))
        .map(|(_, m)| m.split(" -> ").next().unwrap().to_string())
        .unwrap();
    let target = format!("127.0.0.1:{echo}");
    let until = Instant::now() + Duration::from_secs(5);
    while engine.route_of(&who, Some(&target)).is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(engine.route_of(&who, Some(&target)).map(|w| w.0).as_deref(), Some("out1"));
    assert_eq!(engine.route_of(&who, None).map(|w| w.0).as_deref(), Some("out1"));
    assert_eq!(engine.route_of("10.9.9.9:1", None), None);

    // traffic counted from the Clash API (polled once a second)
    let until = Instant::now() + Duration::from_secs(5);
    while engine.stats().up < 50_000 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    let st = engine.stats();
    assert!(st.up >= 50_000 && st.down >= 50_000, "{st:?}");
    assert!(st.total >= 1);
    assert_eq!(engine.exit_totals().get("out1").map(|t| t.0 >= 50_000.0), Some(true), "{:?}", engine.exit_totals());

    // closing it: a close line (log_close)
    drop(s);
    assert!(log.wait_for(|(lv, m)| *lv == Level::Tcp && m.contains("closed"), 5), "{:?}", log.0.lock().unwrap());

    // a wrong password: an AUTH entry naming the user, and the card's last error
    assert!(socks5(port, "mallory", "nope", echo).is_err());
    assert!(log.wait_for(|(lv, m)| *lv == Level::Auth && m.contains("'mallory'"), 5), "{:?}", log.0.lock().unwrap());
    assert!(engine.last_error().contains("mallory"));

    engine.stop();
    assert!(!dir.join("card1.json").exists());
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "port still open after stop");
    assert!(died.lock().unwrap().is_empty(), "a stop is not a death");
}

/// HTTP CONNECT with basic authentication; Ok(stream) after a 200
fn http_connect(proxy: u16, user: &str, pass: &str, dest_port: u16) -> std::io::Result<TcpStream> {
    use base64::Engine as _;
    let mut s = TcpStream::connect(("127.0.0.1", proxy))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let cred = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
    let req = format!(
        "CONNECT 127.0.0.1:{dest_port} HTTP/1.1\r\nHost: 127.0.0.1:{dest_port}\r\nProxy-Authorization: Basic {cred}\r\n\r\n"
    );
    s.write_all(req.as_bytes())?;
    let mut head = vec![];
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut b)?;
        head.push(b[0]);
    }
    let line = String::from_utf8_lossy(&head);
    if !line.starts_with("HTTP/1.1 200") && !line.starts_with("HTTP/1.0 200") {
        return Err(std::io::Error::other(line.lines().next().unwrap_or("").to_string()));
    }
    Ok(s)
}

#[test]
fn mixed_card_answers_socks5_and_http_on_one_port() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("mixed");
    let port = free_port();
    let echo = echo_server();
    let p = card(
        json!({"type": "mixed", "host": "127.0.0.1", "port": port, "auth_enabled": true, "username": "u", "password": "pw"}),
        json!({"type": "direct"}),
    );
    let glob = config::validate_global(&json!({}));
    let (hooks, log, _died) = Log::hooks();
    let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    for mut s in [socks5(port, "u", "pw", echo).expect("socks5"), http_connect(port, "u", "pw", echo).expect("http")] {
        s.write_all(b"hi").unwrap();
        let mut got = [0u8; 8];
        s.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"echo: hi");
    }
    assert!(socks5(port, "mallory", "nope", echo).is_err());
    assert!(http_connect(port, "mallory", "nope", echo).is_err());
    assert!(log.wait_for(|(lv, m)| *lv == Level::Auth && m.contains("'mallory'"), 5), "{:?}", log.0.lock().unwrap());
    engine.stop();
}

#[test]
fn sniffing_card_applies_domain_rules_to_ip_connections() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let echo = echo_server();
    // the app connects to 127.0.0.1 and names the site only in its request
    let get = b"GET / HTTP/1.1\r\nHost: blocked.test\r\n\r\n";
    for sniff in [false, true] {
        let dir = temp_dir(&format!("sniff{sniff}"));
        let port = free_port();
        let p = card_graph(json!({
            "inbounds": [{"id": "card1", "name": "s", "target": "r1",
                "inbound": {"type": "socks5", "host": "127.0.0.1", "port": port, "sniff": sniff}}],
            "outbounds": [{"id": "out1", "outbound": {"type": "direct"}}, {"id": "out2", "outbound": {"type": "block"}}],
            "routers": [{"id": "r1", "rules": [{"id": "x", "match": {"domain": ["blocked.test"]}, "target": "out2"}], "default": "out1"}],
        }));
        let glob = config::validate_global(&json!({}));
        let (hooks, _log, _) = Log::hooks();
        let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
        let mut s = socks5_noauth(port, echo).expect("connect");
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        s.write_all(get).unwrap();
        let mut got = vec![0u8; 6];
        let echoed = s.read_exact(&mut got).is_ok() && got == b"echo: ";
        assert_eq!(echoed, !sniff, "sniff={sniff}");
        engine.stop();
    }
}

/// A name is looked up only once a rule needs its address: a rule before that one also takes names that have none.
#[test]
fn a_domain_rule_before_an_ip_rule_takes_names_without_an_address() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("noaddress");
    let port = free_port();
    let p = card_graph(json!({
        "inbounds": [{"id": "card1", "name": "s", "target": "r1",
            "inbound": {"type": "socks5", "host": "127.0.0.1", "port": port}}],
        "outbounds": [{"id": "out1", "outbound": {"type": "direct"}}, {"id": "out2", "outbound": {"type": "block"}}],
        "routers": [{"id": "r1", "default": "out1", "rules": [
            {"id": "x", "name": "Ads", "match": {"domain_suffix": ["ads.invalid"]}, "target": "out2"},
            {"id": "y", "name": "Here", "match": {"ip_cidr": ["127.0.0.0/8"]}, "target": "out1"}]}],
    }));
    let glob = config::validate_global(&json!({}));
    let (hooks, log, _) = Log::hooks();
    let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let name = b"x.ads.invalid";
    s.write_all(&[5, 1, 0]).unwrap();
    let mut two = [0u8; 2];
    s.read_exact(&mut two).unwrap();
    s.write_all(&[&[5, 1, 0, 3, name.len() as u8], &name[..], &[1, 187]].concat()).unwrap();
    assert!(
        log.wait_for(|(lv, m)| *lv == Level::Blocked && m.contains("x.ads.invalid") && m.contains("Ads"), 8),
        "{:?}",
        log.0.lock().unwrap()
    );
    assert_eq!(engine.stats().blocked, 1);
    engine.stop();
}

#[test]
fn client_ip_rule_picks_the_exit() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let echo = echo_server();
    // this test's client is 127.0.0.1: a rule for it blocks, a rule for another network lets it through
    for (net, through) in [("127.0.0.1", false), ("10.0.0.0/8", true)] {
        let dir = temp_dir(&format!("srcip{through}"));
        let port = free_port();
        let p = card_graph(json!({
            "inbounds": [{"id": "card1", "name": "s", "target": "r1",
                "inbound": {"type": "socks5", "host": "127.0.0.1", "port": port}}],
            "outbounds": [{"id": "out1", "outbound": {"type": "direct"}}, {"id": "out2", "outbound": {"type": "block"}}],
            "routers": [{"id": "r1", "rules": [{"id": "x", "match": {"source_ip_cidr": [net], "inbound": ["s"]}, "target": "out2"}], "default": "out1"}],
        }));
        let glob = config::validate_global(&json!({}));
        let (hooks, _log, _) = Log::hooks();
        let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
        let echoed = socks5_noauth(port, echo).is_ok_and(|mut s| {
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut got = [0u8; 8];
            s.write_all(b"hi").is_ok() && s.read_exact(&mut got).is_ok() && &got == b"echo: hi"
        });
        assert_eq!(echoed, through, "{net}");
        engine.stop();
    }
}

/// an HTTP server that answers every request with `size` bytes
fn big_http(size: usize) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut s = s;
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n");
                let chunk = vec![b'x'; 64 * 1024];
                let mut left = size;
                while left > 0 {
                    let n = left.min(chunk.len());
                    if s.write_all(&chunk[..n]).is_err() {
                        break;
                    }
                    left -= n;
                }
            });
        }
    });
    port
}

#[test]
fn speed_test_downloads_through_a_card() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("speed");
    let port = free_port();
    let web = big_http(8_000_000);
    let p = card(json!({"type": "socks5", "host": "127.0.0.1", "port": port}), json!({"type": "direct"}));
    let glob = config::validate_global(&json!({}));
    let (hooks, _log, _) = Log::hooks();
    let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    let url = format!("http://127.0.0.1:{web}/big");
    let (bytes, secs) = routedock_core::probe::download_via_socks(port, &url, 10.0, 100_000_000).expect("download");
    assert_eq!(bytes, 8_000_000);
    assert!(routedock_core::probe::mbps(bytes, secs) > 1.0, "{bytes} in {secs}s");
    // the byte limit ends it early
    let (bytes, _) = routedock_core::probe::download_via_socks(port, &url, 10.0, 1_000_000).expect("download");
    assert!((1_000_000..2_000_000).contains(&bytes), "{bytes}");
    // not a web address
    assert!(routedock_core::probe::download_via_socks(port, "ftp://x/y", 1.0, 1).is_err());
    engine.stop();
}

/// a web server for the whole speed test: GET sends `size` bytes, POST reads its body and answers "ok"
fn speed_http(size: usize) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut s = s;
                let mut head = vec![];
                let mut buf = [0u8; 64 * 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&head).to_string();
                if text.starts_with("POST") {
                    let len: usize = text
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().to_string())
                        })
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    let end = head.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                    let mut got = head.len() - end;
                    while got < len {
                        match s.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => got += n,
                        }
                    }
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                    return;
                }
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n");
                let chunk = vec![b'x'; 64 * 1024];
                let mut left = size;
                while left > 0 {
                    let n = left.min(chunk.len());
                    if s.write_all(&chunk[..n]).is_err() {
                        break;
                    }
                    left -= n;
                }
            });
        }
    });
    port
}

#[test]
fn speed_test_measures_response_time_download_and_upload() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("speedall");
    let port = free_port();
    let web = speed_http(8_000_000);
    let p = card(json!({"type": "socks5", "host": "127.0.0.1", "port": port}), json!({"type": "direct"}));
    let server = |up: String| {
        json!({"speed_server": "custom-1", "speed_bytes": 8_000_000, "speed_servers": [
            {"id": "custom-1", "name": "Here", "download": format!("http://127.0.0.1:{web}/big"), "upload": up}]})
    };
    let glob = config::validate_global(&server(format!("http://127.0.0.1:{web}/up")));
    let (hooks, _log, _) = Log::hooks();
    let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    let s = routedock_core::speedtest::speed_parts(port, &glob, &|_| {}).expect("speed test");
    assert_eq!(s.server.host(), "127.0.0.1");
    assert!(!s.idle.samples.is_empty(), "{s:?}");
    let (min, avg) = (s.idle.min().unwrap(), s.idle.avg().unwrap());
    assert!(min > 0.0 && min <= avg && avg < 2000.0, "{s:?}");
    assert_eq!(s.down.bytes, 8_000_000);
    assert!(s.down.mbps > 1.0, "{s:?}");
    let up = s.up.clone().expect("upload");
    assert!(up.bytes == 8_000_000 && up.mbps > 1.0, "{s:?}");
    // an upload address that refuses: the download still counts, the upload says why
    let glob2 = config::validate_global(&server(format!("http://127.0.0.1:{}/up", free_port())));
    let s = routedock_core::speedtest::speed_parts(port, &glob2, &|_| {}).expect("speed test");
    assert!(s.down.bytes > 0 && s.up.is_err(), "{s:?}");
    engine.stop();
}

/// the real test address over HTTPS (needs the internet: `cargo test -- --ignored speed_test_real`)
#[test]
#[ignore]
fn speed_test_real_site() {
    let _serial = serial();
    if exe().is_none() {
        return;
    }
    let dir = temp_dir("speedreal");
    let port = free_port();
    let p = card(json!({"type": "socks5", "host": "127.0.0.1", "port": port}), json!({"type": "direct"}));
    let glob = config::validate_global(&json!({}));
    let (hooks, _log, _) = Log::hooks();
    let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    let s = routedock_core::speedtest::speed_parts(port, &glob, &|p| eprintln!("{p:?}")).expect("speed test");
    eprintln!("{s:?}");
    assert!(s.down.bytes > 0 && !s.idle.samples.is_empty());
    assert!(s.up.is_ok(), "{s:?}");
    engine.stop();
}

/// a key made for this test only (ssh-keygen -t ed25519), pasted into one line as a line edit would
const TEST_SSH_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY----- b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW QyNTUxOQAAACBsJlbw/4Hnkmd46dM/u6UtVFvYm88ekIjDSutOYVXiNgAAAIhGg74iRoO+ IgAAAAtzc2gtZWQyNTUxOQAAACBsJlbw/4Hnkmd46dM/u6UtVFvYm88ekIjDSutOYVXiNg AAAEBaSz3gXUX0rtxYvANuJDqQiS3kl+TWbB54IEgNXUkqdmwmVvD/geeSZ3jp0z+7pS1U W9ibzx6QiMNK605hVeI2AAAABHRlc3QB -----END OPENSSH PRIVATE KEY-----";

#[test]
fn ssh_exit_starts_with_a_pasted_key() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let glob = config::validate_global(&json!({}));
    // no SSH server here: the card starts (sing-box read the key) and a connection through it fails
    let dir = temp_dir("ssh");
    let port = free_port();
    let ob = json!({"type": "ssh", "host": "127.0.0.1", "port": free_port(), "username": "me", "ssh_private_key": TEST_SSH_KEY});
    let p = card(json!({"type": "socks5", "host": "127.0.0.1", "port": port}), ob);
    let (hooks, _log, _) = Log::hooks();
    let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    assert!(routedock_core::probe::download_via_socks(port, "http://example.com/", 2.0, 10).is_err());
    engine.stop();
    // a key that is not one: the card does not start
    let dir = temp_dir("sshbad");
    let bad = "-----BEGIN OPENSSH PRIVATE KEY----- AAAAAAAA -----END OPENSSH PRIVATE KEY-----";
    let ob = json!({"type": "ssh", "host": "127.0.0.1", "port": 22, "username": "me", "ssh_private_key": bad});
    let p = card(json!({"type": "socks5", "host": "127.0.0.1", "port": free_port()}), ob);
    let (hooks, _log, _) = Log::hooks();
    assert!(Engine::start(&p, &glob, &env(&dir), hooks).is_err());
}

#[test]
fn multiplex_between_two_cards() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let glob = config::validate_global(&json!({}));
    let echo = echo_server();
    let key = "Wz0hy6cymXGm7d8E5Pd4jxB3c8L6ytxFVCbmqaa5bz8=";
    // a Shadowsocks server card that accepts multiplex, and a SOCKS card whose exit multiplexes to it
    let (ss_port, socks_port) = (free_port(), free_port());
    let server = card(
        json!({"type": "shadowsocks", "host": "127.0.0.1", "port": ss_port, "ss_method": "2022-blake3-aes-256-gcm",
            "ss_password": key, "mux_accept": true}),
        json!({"type": "direct"}),
    );
    let client = card(
        json!({"type": "socks5", "host": "127.0.0.1", "port": socks_port}),
        json!({"type": "shadowsocks", "host": "127.0.0.1", "port": ss_port, "ss_method": "2022-blake3-aes-256-gcm",
            "ss_password": key, "mux": "h2mux", "mux_max_conns": 1}),
    );
    assert_eq!(client["outbound"]["mux"], "h2mux");
    let (dir1, dir2) = (temp_dir("muxs"), temp_dir("muxc"));
    let (h1, _l1, _) = Log::hooks();
    let (h2, _l2, _) = Log::hooks();
    let mut s = Engine::start(&server, &glob, &env(&dir1), h1).expect("server");
    let mut c = Engine::start(&client, &glob, &env(&dir2), h2).expect("client");
    // several connections at once, all through one multiplexed one
    let threads: Vec<_> = (0..4)
        .map(|i| {
            std::thread::spawn(move || {
                let mut st = socks5_noauth(socks_port, echo).expect("socks");
                let msg = format!("m{i}");
                st.write_all(msg.as_bytes()).unwrap();
                let mut got = vec![0u8; 6 + msg.len()];
                st.read_exact(&mut got).unwrap();
                assert_eq!(got, format!("echo: {msg}").into_bytes());
            })
        })
        .collect();
    for t in threads {
        t.join().expect("echoed");
    }
    c.stop();
    s.stop();
    // TCP Brutal's settings are taken (it needs the server's kernel module to do anything)
    let brutal = card(
        json!({"type": "socks5", "host": "127.0.0.1", "port": free_port()}),
        json!({"type": "shadowsocks", "host": "127.0.0.1", "port": ss_port, "ss_method": "2022-blake3-aes-256-gcm",
            "ss_password": key, "mux": "smux", "mux_brutal_up": 50, "mux_brutal_down": 100}),
    );
    let (h3, _l3, _) = Log::hooks();
    Engine::start(&brutal, &glob, &env(&temp_dir("muxb")), h3).expect("brutal").stop();
}

#[test]
fn port_in_use_and_death_are_reported() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("busy");
    let busy = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = busy.local_addr().unwrap().port();
    let p = card(json!({"type": "http", "host": "127.0.0.1", "port": port}), json!({"type": "direct"}));
    let glob = config::validate_global(&json!({}));
    let (hooks, _, _) = Log::hooks();
    match Engine::start(&p, &glob, &env(&dir), hooks) {
        Err(StartError::PortInUse(_)) => {}
        Err(other) => panic!("expected port in use, got {other:?}"),
        Ok(_) => panic!("started on a busy port"),
    }
    drop(busy);

    // sing-box killed from outside: the died hook hears about it
    let port = free_port();
    let p = card(json!({"type": "http", "host": "127.0.0.1", "port": port}), json!({"type": "direct"}));
    let (hooks, log, died) = Log::hooks();
    let engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    // find this card's sing-box by its working folder on the command line and end it
    let pid_filter = format!("{}", dir.display());
    kill_by_command_line(&pid_filter);
    let until = Instant::now() + Duration::from_secs(5);
    while died.lock().unwrap().is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(died.lock().unwrap().len(), 1, "{:?}", log.0.lock().unwrap());
    assert!(died.lock().unwrap()[0].contains("sing-box"));
    drop(engine);
}

/// End the processes whose command line contains `pattern` (a sing-box killed from outside)
fn kill_by_command_line(pattern: &str) {
    #[cfg(windows)]
    {
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &format!(
                "Get-CimInstance Win32_Process -Filter \"Name='sing-box.exe'\" | Where-Object {{ $_.CommandLine -like '*{}*' }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force }}",
                pattern.replace('\'', "''"))])
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    // (Linux: /proc/<pid>/cmdline, arguments separated by NULs)
    #[cfg(target_os = "linux")]
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        let Ok(cmd) = std::fs::read(entry.path().join("cmdline")) else { continue };
        // (sing-box only, as on Windows: the helper's command line names the same config)
        let comm = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        if comm.trim() == "sing-box" && String::from_utf8_lossy(&cmd).contains(pattern) {
            let ok = std::process::Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap();
            assert!(ok.success());
        }
    }
    #[cfg(target_os = "macos")]
    {
        let ok = std::process::Command::new("pkill")
            .args(["-9", "-f", &format!("sing-box run.*{pattern}")])
            .status()
            .unwrap();
        assert!(ok.success());
    }
}

fn card_graph(g: Value) -> Value {
    Value::Object(graph::compile(&graph::validate(&g)).remove(0))
}

#[test]
fn https_card_with_self_signed_cert() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("https");
    let port = free_port();
    let p = card(json!({"type": "https", "host": "127.0.0.1", "port": port}), json!({"type": "direct"}));
    let cert = routedock_core::tls::server_cert_paths(&p, &dir.join("certs")).unwrap();
    assert!(cert.0.ends_with("proxy-card1.crt"));
    let glob = config::validate_global(&json!({}));
    let mut e = env(&dir);
    e.cert = Some(cert);
    let (hooks, log, _) = Log::hooks();
    let mut engine =
        Engine::start(&p, &glob, &e, hooks).unwrap_or_else(|err| panic!("{err:?} {:?}", log.0.lock().unwrap()));
    assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
    engine.stop();
}

#[test]
fn router_geoip_rule_downloads_its_rule_set() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("geo");
    let port = free_port();
    let p = card_graph(json!({
        "inbounds": [{"id": "card1", "name": "geo", "inbound": {"type": "http", "host": "127.0.0.1", "port": port}, "target": "r1"}],
        "outbounds": [{"id": "out1", "outbound": {"type": "direct"}}, {"id": "out2", "outbound": {"type": "block"}}],
        "routers": [{"id": "r1", "rules": [{"id": "x", "match": {"geoip": ["cn"]}, "target": "out2"}], "default": "out1"}],
    }));
    let need = routedock_core::singbox::rulesets::needed(&p);
    assert_eq!(need, vec![("geoip".to_string(), "cn".to_string())]);
    let rs_dir = dir.join("rulesets");
    let rs = match routedock_core::singbox::rulesets::ensure_in(
        &rs_dir,
        &need,
        &routedock_core::singbox::rulesets::http_get,
        &|_| {},
    ) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("no network ({err}): skipped");
            return;
        }
    };
    assert_eq!(rs[0].0, "geoip-cn");
    assert!(std::fs::read(&rs[0].1).unwrap().starts_with(b"SRS"));
    let glob = config::validate_global(&json!({}));
    let mut e = env(&dir);
    e.rulesets = rs;
    let (hooks, log, _) = Log::hooks();
    let mut engine =
        Engine::start(&p, &glob, &e, hooks).unwrap_or_else(|err| panic!("{err:?} {:?}", log.0.lock().unwrap()));
    let conf = engine.config_text().to_string();
    assert!(conf.contains("geoip-cn"), "{conf}");
    engine.stop();
}

/// sing-box 1.15+ for the pinning test: ROUTEDOCK_SINGBOX_115 (a path), else none (skipped)
fn exe_115() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("ROUTEDOCK_SINGBOX_115")?);
    let v = singbox::version::of(&p)?;
    v.has_certificate_pin().then_some(p)
}

fn der_sha256_hex(pem_path: &str) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let pem = std::fs::read_to_string(pem_path).unwrap();
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let der = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
    Sha256::digest(der).iter().map(|b| format!("{b:02x}")).collect()
}

/// Hysteria2 server card with a self-signed certificate; a SOCKS5 client card whose Hysteria2 outbound pins it.
/// Ok when a relayed connection through the client card worked.
fn pinned_hy2(exe: &std::path::Path, pin: &str, verify: bool) -> Result<(), String> {
    let dir = temp_dir(&format!("pin-{}-{verify}", &pin[..4]));
    let (sport, cport, echo) = (free_udp_port(), free_port(), echo_server());
    let server = card(
        json!({"type": "hysteria2", "host": "127.0.0.1", "port": sport, "hy2_password": "hpw"}),
        json!({"type": "direct"}),
    );
    let cert = routedock_core::tls::server_cert_paths(&server, &dir.join("certs")).unwrap();
    let pin = if pin == "RIGHT" { der_sha256_hex(&cert.0) } else { pin.to_string() };
    let glob = config::validate_global(&json!({}));
    let mut e = env(&dir);
    e.exe = exe.to_path_buf();
    e.cert = Some(cert);
    let (h1, l1, _) = Log::hooks();
    let mut s =
        Engine::start(&server, &glob, &e, h1).map_err(|x| format!("server {x:?} {:?}", l1.0.lock().unwrap()))?;
    let client = card_graph(json!({
        "inbounds": [{"id": "card2", "name": "c", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": cport}, "target": "o"}],
        "outbounds": [{"id": "o", "outbound": {"type": "hysteria2", "host": "127.0.0.1", "port": sport, "hy2_password": "hpw",
            "sni": "localhost", "pin_sha256": pin, "tls_verify": verify}}],
    }));
    let mut e2 = env(&dir);
    e2.exe = exe.to_path_buf();
    let (h2, l2, _) = Log::hooks();
    let mut c = Engine::start(&client, &glob, &e2, h2).map_err(|x| format!("client {x:?}"))?;
    let conf = c.config_text().to_string();
    assert!(conf.contains("certificate_sha256"), "{conf}");
    let r = (|| -> Result<(), String> {
        let mut st = socks5_noauth(cport, echo).map_err(|x| x.to_string())?;
        st.write_all(b"hi").map_err(|x| x.to_string())?;
        let mut got = [0u8; 8];
        st.read_exact(&mut got).map_err(|x| x.to_string())?;
        (&got == b"echo: hi").then_some(()).ok_or("wrong reply".into())
    })();
    let _ = l2;
    c.stop();
    s.stop();
    r
}

fn free_udp_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn socks5_noauth(proxy: u16, dest_port: u16) -> std::io::Result<TcpStream> {
    let mut s = TcpStream::connect(("127.0.0.1", proxy))?;
    s.set_read_timeout(Some(Duration::from_secs(8)))?;
    s.write_all(&[5, 1, 0])?;
    let mut r = [0u8; 2];
    s.read_exact(&mut r)?;
    s.write_all(&[5, 1, 0, 1, 127, 0, 0, 1, (dest_port >> 8) as u8, dest_port as u8])?;
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep)?;
    if rep[1] != 0 {
        return Err(std::io::Error::other(format!("connect refused ({})", rep[1])));
    }
    Ok(s)
}

#[test]
fn certificate_pin_on_sing_box_115() {
    let _serial = serial();
    let Some(exe) = exe_115() else {
        eprintln!("no sing-box 1.15 (ROUTEDOCK_SINGBOX_115): skipped");
        return;
    };
    let wrong = "00".repeat(32);
    for verify in [true, false] {
        // the pin replaces CA checks (a self-signed certificate passes) and holds even with verification off
        assert_eq!(pinned_hy2(&exe, "RIGHT", verify), Ok(()), "right pin, tls_verify={verify}");
        assert!(pinned_hy2(&exe, &wrong, verify).is_err(), "wrong pin accepted, tls_verify={verify}");
    }
}

#[test]
fn pinned_cards_need_sing_box_115() {
    let _serial = serial();
    let Some(old) = exe() else { return };
    let pinned = json!({"type": "hysteria2", "host": "192.0.2.1", "port": 443, "hy2_password": "x", "pin_sha256": "ab".repeat(32)});
    // pinned in the card's own chain, and only behind a router rule
    let own = card(json!({"type": "socks5", "port": 1080}), pinned.clone());
    let routed = card_graph(json!({
        "inbounds": [{"id": "card1", "inbound": {"type": "socks5", "port": 1080}, "target": "r"}],
        "outbounds": [{"id": "d", "outbound": {"type": "direct"}}, {"id": "p", "outbound": pinned}],
        "routers": [{"id": "r", "rules": [{"id": "x", "match": {"domain_suffix": ["example.com"]}, "target": "p"}], "default": "d"}],
    }));
    let plain = card(json!({"type": "socks5", "port": 1080}), json!({"type": "direct"}));
    let glob = |path: &PathBuf| config::validate_global(&json!({"singbox_path": path.display().to_string()}));
    let has_pin = singbox::version::of(&old).unwrap().has_certificate_pin();
    for p in [&own, &routed] {
        assert!(singbox::uses_certificate_pin(p));
        assert_eq!(singbox::engine_for(p, &glob(&old)).is_ok(), has_pin);
    }
    assert!(!singbox::uses_certificate_pin(&plain));
    assert!(singbox::engine_for(&plain, &glob(&old)).is_ok());
    if let Some(new) = exe_115() {
        assert_eq!(
            singbox::engine_for(&routed, &glob(&new)).map(|(k, e)| (k, e == new)),
            Ok((singbox::Kind::SingBox, true))
        );
    }
}

/// "Detect from server" over QUIC: a Hysteria2 server card's self-signed certificate is read (names, fingerprint)
#[test]
fn detect_sni_over_quic() {
    let _serial = serial();
    let Some(exe) = exe() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let dir = temp_dir("detect");
    let sport = free_udp_port();
    let server = card(
        json!({"type": "hysteria2", "host": "127.0.0.1", "port": sport, "hy2_password": "hpw"}),
        json!({"type": "direct"}),
    );
    let cert = routedock_core::tls::server_cert_paths(&server, &dir.join("certs")).unwrap();
    let want = der_sha256_hex(&cert.0);
    let mut e = env(&dir);
    e.exe = exe;
    e.cert = Some(cert);
    let (h, _, _) = Log::hooks();
    let mut s = Engine::start(&server, &config::validate_global(&json!({})), &e, h).expect("server");
    let d =
        routedock_core::certinfo::detect(&json!({"type": "hysteria2", "host": "127.0.0.1", "port": sport, "sni": ""}));
    s.stop();
    let d = d.expect("certificate");
    assert_eq!(d.names, ["localhost"]);
    assert_eq!(d.sni, "localhost");
    assert_eq!(d.sha256, want);
}

/// a DNS server on loopback: A queries for `name` get 127.0.0.1, everything else an empty answer
fn fake_dns(name: &str) -> u16 {
    let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = s.local_addr().unwrap().port();
    let want: Vec<u8> =
        name.split('.').flat_map(|p| std::iter::once(p.len() as u8).chain(p.bytes())).chain([0]).collect();
    std::thread::spawn(move || {
        let mut buf = [0u8; 1500];
        while let Ok((n, from)) = s.recv_from(&mut buf) {
            let q = &buf[..n];
            let qname_end = 12 + q[12..].iter().position(|b| *b == 0).unwrap_or(0) + 1;
            let qtype = u16::from_be_bytes([q[qname_end], q[qname_end + 1]]);
            let hit = q[12..qname_end].eq_ignore_ascii_case(&want) && qtype == 1;
            let mut out = q[..2].to_vec();
            out.extend_from_slice(&[0x81, 0x80, 0, 1, 0, u8::from(hit), 0, 0, 0, 0]);
            out.extend_from_slice(&q[12..qname_end + 4]);
            if hit {
                out.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 127, 0, 0, 1]);
            }
            let _ = s.send_to(&out, from);
        }
    });
    port
}

/// SOCKS5 CONNECT (no auth) to a domain name
fn socks5_domain(proxy: u16, host: &str, dest_port: u16) -> std::io::Result<TcpStream> {
    let mut s = TcpStream::connect(("127.0.0.1", proxy))?;
    s.set_read_timeout(Some(Duration::from_secs(15)))?;
    s.write_all(&[5, 1, 0])?;
    let mut r = [0u8; 2];
    s.read_exact(&mut r)?;
    let mut req = vec![5, 1, 0, 3, host.len() as u8];
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&dest_port.to_be_bytes());
    s.write_all(&req)?;
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep)?;
    if rep[1] != 0 {
        return Err(std::io::Error::other(format!("connect refused ({})", rep[1])));
    }
    Ok(s)
}

#[test]
fn several_dns_servers_race() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("dnsrace");
    let port = free_port();
    let echo = echo_server();
    // the main server never answers; the extra one does
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let dead = silent.local_addr().unwrap().port();
    let good = fake_dns("race.test");
    let p = card(json!({"type": "socks5", "host": "127.0.0.1", "port": port}), json!({"type": "direct"}));
    let glob = config::validate_global(
        &json!({"dns_server": format!("127.0.0.1:{dead}"), "dns_extra": [format!("127.0.0.1:{good}")]}),
    );
    assert_eq!(glob["dns_extra"], json!([format!("127.0.0.1:{good}")]));
    let (hooks, log, _) = Log::hooks();
    let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    let t0 = Instant::now();
    let mut s = socks5_domain(port, "race.test", echo).unwrap_or_else(|e| panic!("{e}: {:?}", log.0.lock().unwrap()));
    s.write_all(b"hi").unwrap();
    let mut got = [0u8; 8];
    s.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"echo: hi");
    // answered by the extra server, not after the main one's timeout
    assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
    engine.stop();
}

/// whether what came back (and whether the connection was closed) is the answer expected
type Answer = Box<dyn Fn(&[u8], bool) -> bool>;

/// what a Block exit's sink sent back to `send` through a SOCKS card (everything until it closed, or what came
/// within the read timeout)
fn through_block(port: u16, host: &str, dest: u16, send: &[u8]) -> (Vec<u8>, bool) {
    let mut s = socks5_domain(port, host, dest).expect("the card accepts the connection");
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    s.write_all(send).unwrap();
    let mut got = vec![];
    let mut buf = [0u8; 4096];
    loop {
        match s.read(&mut buf) {
            Ok(0) => return (got, true),
            Ok(n) => got.extend_from_slice(&buf[..n]),
            Err(_) => return (got, false),
        }
    }
}

#[test]
fn block_exits_answer_in_their_own_way() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let hello = [0x16, 0x03, 0x01, 0x00, 0x05, 1, 0, 0, 1, 0];
    let get = b"GET /ad.js HTTP/1.1\r\nHost: blocked.test\r\n\r\n";
    let cases: Vec<(Value, u16, &[u8], Answer)> = vec![
        (
            json!({"block_method": "http_status", "block_status": 451}),
            80,
            get,
            Box::new(|b, closed| closed && b.starts_with(b"HTTP/1.1 451 ")),
        ),
        (
            json!({"block_method": "http_empty"}),
            80,
            get,
            Box::new(|b, closed| closed && b.starts_with(b"HTTP/1.1 200 OK\r\nContent-Length: 0")),
        ),
        (
            json!({"block_method": "http_status"}),
            443,
            &hello,
            Box::new(|b, closed| closed && b == [0x15, 3, 3, 0, 2, 2, 49]),
        ),
        (
            json!({"block_method": "tls_alert", "block_alert": "unrecognized_name"}),
            443,
            &hello,
            Box::new(|b, closed| closed && b == [0x15, 3, 3, 0, 2, 2, 112]),
        ),
        (json!({"block_method": "cert"}), 80, get, Box::new(|b, closed| closed && b.starts_with(b"HTTP/1.1 403 "))),
        // a tarpit: open, nothing said
        (json!({"block_method": "tarpit"}), 443, &hello, Box::new(|b, closed| !closed && b.is_empty())),
    ];
    for (i, (way, dest, send, ok)) in cases.into_iter().enumerate() {
        let dir = temp_dir(&format!("block{i}"));
        let port = free_port();
        let mut ob = json!({"type": "block"});
        ob.as_object_mut().unwrap().extend(way.as_object().unwrap().clone());
        let p = card(json!({"type": "socks5", "host": "127.0.0.1", "port": port}), ob);
        assert_eq!(p["outbound"]["block_method"], way["block_method"], "{p}");
        let glob = config::validate_global(&json!({}));
        let (hooks, log, _) = Log::hooks();
        let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
        let (got, closed) = through_block(port, "blocked.test", dest, send);
        assert!(ok(&got, closed), "{way}: {:?} closed={closed}", String::from_utf8_lossy(&got));
        // counted as blocked, explained as the router's default
        assert!(
            log.wait_for(|(lv, m)| *lv == Level::Blocked && m.contains("blocked.test"), 5),
            "{way}: {:?}",
            log.0.lock().unwrap()
        );
        assert!(engine.stats().blocked >= 1);
        engine.stop();
    }
}

#[test]
fn tun_card_dns_answers_pass_sing_box_check() {
    let _serial = serial();
    let Some(exe) = exe() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let dir = temp_dir("blockdns");
    let _ = env(&dir);
    guard::write_bans(true);
    for (method, default) in
        [("nxdomain", "direct"), ("null_ip", "direct"), ("null_ip", "block"), ("nxdomain", "block")]
    {
        let block = json!({"type": "block", "block_method": method});
        let g = graph::validate(&json!({
            "inbounds": [{"id": "card1", "name": "t", "inbound": {"type": "tun"}, "target": "r1"}],
            "routers": [{"id": "r1", "name": "R", "rules": [
                {"id": "ads", "name": "ads", "match": {"domain_suffix": ["ads.test"]}, "target": "blk"},
                {"id": "work", "name": "work", "match": {"domain": ["corp.test"]}, "target": "out1"},
            ], "default": if default == "block" { "blk2" } else { "out1" }}],
            "outbounds": [
                {"id": "out1", "outbound": {"type": "direct"}},
                {"id": "blk", "outbound": block},
                {"id": "blk2", "outbound": block},
            ],
        }));
        let p = Value::Object(graph::compile(&g).remove(0));
        let cfg = Value::Object(config::resolve(&p, &config::validate_global(&json!({}))));
        let bans = guard::bans_path().to_string_lossy().to_string();
        let env = singbox::compile::BuildEnv {
            bans_path: &bans,
            api_port: 1,
            api_secret: "s",
            cert: None,
            rulesets: &[],
            exclude_paths: &[],
            app_switch: Some(true),
            ip_auto: None,
            bypass: &[],
        };
        let (conf, _) = singbox::compile::build(&p, &cfg, &env).unwrap();
        let rules = conf["dns"]["rules"].as_array().cloned().unwrap_or_default();
        assert!(rules.iter().any(|r| r["action"] == json!("predefined")), "{method}/{default}: {conf}");
        if default == "block" {
            assert!(
                rules.iter().any(|r| r["invert"] == json!(true) || r["rules"][0]["invert"] == json!(true)),
                "{conf}"
            );
        }
        let path = dir.join(format!("{method}-{default}.json"));
        std::fs::write(&path, serde_json::to_string_pretty(&conf).unwrap()).unwrap();
        let out = std::process::Command::new(&exe).arg("check").arg("-c").arg(&path).output().unwrap();
        assert!(out.status.success(), "{method}/{default}: {}\n{conf}", String::from_utf8_lossy(&out.stderr));
    }
}

/// a graph of a SOCKS card and a DNS server card, both through one DNS block (a record for nas.test, a rule that
/// answers ads.test "no such name", the fake server for the rest), the SOCKS card going on to Direct
fn dns_block_graph(socks: u16, dns_port: u16, server: u16) -> graph::Obj {
    graph::validate(&json!({
        "inbounds": [
            {"id": "card1", "name": "web", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": socks}, "target": "L1"},
            {"id": "card2", "name": "lan dns", "inbound": {"type": "dns", "host": "127.0.0.1", "port": dns_port}, "target": "L2"},
        ],
        "relays": [{"id": "dns1", "name": "DNS",
            "inputs": [{"id": "L1", "out": "O1"}, {"id": "L2", "out": "O2"}],
            "outputs": [{"id": "O1", "target": "out1"}, {"id": "O2", "target": null}],
            "dns": {
                "servers": [{"id": "s1", "name": "fake", "address": format!("127.0.0.1:{server}")}],
                "rules": [{"name": "ads", "match": {"domain_suffix": ["ads.test"]}, "action": "nxdomain"}],
                "records": [{"name": "nas.test", "type": "A", "value": "127.0.0.1"},
                            {"name": "*.dev.test", "type": "A", "value": "127.0.0.1"}],
                "final": "s1",
            }}],
        "outbounds": [{"id": "out1", "outbound": {"type": "direct"}}],
    }))
}

/// (rcode, first IPv4 answer) of an A query for `name` to a DNS server on loopback
fn dns_query(port: u16, name: &str) -> (u8, Option<std::net::Ipv4Addr>) {
    let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut q = vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for p in name.split('.') {
        q.push(p.len() as u8);
        q.extend_from_slice(p.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]);
    let mut buf = [0u8; 1500];
    let mut n = 0;
    for _ in 0..3 {
        s.send_to(&q, ("127.0.0.1", port)).unwrap();
        if let Ok((got, _)) = s.recv_from(&mut buf) {
            n = got;
            break;
        }
    }
    assert!(n > 12, "no answer for {name}");
    let r = &buf[..n];
    let answers = u16::from_be_bytes([r[6], r[7]]);
    // the answer after the question: a name pointer, type, class, TTL, length, data
    let mut i = q.len();
    let mut ip = None;
    for _ in 0..answers {
        let t = u16::from_be_bytes([r[i + 2], r[i + 3]]);
        let len = u16::from_be_bytes([r[i + 10], r[i + 11]]) as usize;
        if t == 1 && len == 4 && ip.is_none() {
            ip = Some(std::net::Ipv4Addr::new(r[i + 12], r[i + 13], r[i + 14], r[i + 15]));
        }
        i += 12 + len;
    }
    (r[3] & 0x0f, ip)
}

#[test]
fn dns_block_answers_a_cards_lookups() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("dnsblock");
    let (port, dns_port) = (free_port(), free_port());
    let echo = echo_server();
    let server = fake_dns("real.test");
    let g = dns_block_graph(port, dns_port, server);
    let cards = graph::compile(&g);
    let p = Value::Object(cards[0].clone());
    assert_eq!(p["dns"]["block"], json!("dns1"), "{p}");
    let glob = config::validate_global(&json!({}));
    let (hooks, log, _) = Log::hooks();
    let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    let talk = |host: &str| -> std::io::Result<Vec<u8>> {
        let mut s = socks5_domain(port, host, echo)?;
        s.write_all(b"hi")?;
        let mut got = [0u8; 8];
        s.read_exact(&mut got)?;
        Ok(got.to_vec())
    };
    // a record, a name under a wildcard record, a name the server knows
    for host in ["nas.test", "a.dev.test", "real.test"] {
        assert_eq!(talk(host).unwrap_or_else(|e| panic!("{host}: {e}: {:?}", log.0.lock().unwrap())), b"echo: hi");
    }
    // a name the rule answers "no such name": the connection fails, counted and explained as blocked
    assert!(talk("x.ads.test").is_err());
    assert!(
        log.wait_for(|(lv, m)| *lv == Level::Blocked && m.contains("DNS") && m.contains("ads"), 5),
        "{:?}",
        log.0.lock().unwrap()
    );
    engine.stop();
}

#[test]
fn dns_server_card_answers_other_devices() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("dnscard");
    let (port, dns_port) = (free_port(), free_port());
    let server = fake_dns("real.test");
    let g = dns_block_graph(port, dns_port, server);
    let cards = graph::compile(&g);
    let p = Value::Object(cards[1].clone());
    assert_eq!(p["unlinked"], json!(false), "a DNS server card needs no exit");
    let glob = config::validate_global(&json!({}));
    let (hooks, log, _) = Log::hooks();
    let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    let localhost = Some(std::net::Ipv4Addr::LOCALHOST);
    assert_eq!(dns_query(dns_port, "nas.test"), (0, localhost), "{:?}", log.0.lock().unwrap());
    assert_eq!(dns_query(dns_port, "b.dev.test"), (0, localhost));
    assert_eq!(dns_query(dns_port, "real.test"), (0, localhost));
    assert_eq!(dns_query(dns_port, "x.ads.test").0, 3, "NXDOMAIN");
    assert!(
        log.wait_for(|(lv, m)| *lv == Level::Blocked && m.contains("x.ads.test"), 5),
        "{:?}",
        log.0.lock().unwrap()
    );
    // a card without a DNS block answers with this PC's DNS (it starts)
    let mut g2 = g.clone();
    g2["inbounds"][1]["target"] = Value::Null;
    let p2 = Value::Object(graph::compile(&g2).remove(1));
    assert!(p2.get("dns").is_none());
    engine.stop();
    let (hooks, _, _) = Log::hooks();
    let mut e2 = Engine::start(&p2, &glob, &env(&dir), hooks).expect("starts with this PC's DNS");
    e2.stop();
}

#[test]
fn dns_block_configs_pass_sing_box_check() {
    let _serial = serial();
    let Some(exe) = exe() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let dir = temp_dir("dnscheck");
    let _ = env(&dir);
    guard::write_bans(true);
    for (k, (inbound, race, strategy)) in [
        (json!({"type": "tun", "tun_fakeip": true}), true, "ipv4_only"),
        (json!({"type": "tun"}), false, ""),
        (json!({"type": "http", "port": 18080}), true, "prefer_ipv6"),
        (json!({"type": "dns", "port": 15353}), false, ""),
    ]
    .into_iter()
    .enumerate()
    {
        let g = graph::validate(&json!({
            "inbounds": [{"id": "card1", "name": "c", "inbound": inbound, "target": "L1"}],
            "relays": [{"id": "dns1", "inputs": [{"id": "L1", "out": "O1"}], "outputs": [{"id": "O1", "target": "r1"}],
                "dns": {
                    "servers": [
                        {"id": "a", "name": "work", "address": "10.0.0.53", "via": "vpn"},
                        {"id": "b", "address": "https://dns.google/dns-query"},
                        {"id": "c", "address": "tls://1.1.1.1"},
                        {"id": "d", "address": "local"},
                    ],
                    "rules": [
                        {"name": "corp", "match": {"domain_suffix": ["corp.test"]}, "action": "server", "server": "a"},
                        {"name": "ads", "match": {"domain_keyword": ["ads"]}, "action": "null_ip"},
                    ],
                    "records": [
                        {"name": "nas.home", "type": "A", "value": "192.168.0.10"},
                        {"name": "nas.home", "type": "AAAA", "value": "fd00::10"},
                        {"name": "*.dev.test", "type": "CNAME", "value": "web.test"},
                        {"name": "txt.test", "type": "TXT", "value": "hello world"},
                    ],
                    "final": "b", "race": race, "strategy": strategy,
                }}],
            "routers": [{"id": "r1", "name": "R", "rules": [
                {"id": "x", "name": "lan", "match": {"domain_suffix": ["lan.test"]}, "target": "out1"},
                {"id": "y", "name": "blocked", "match": {"domain_suffix": ["bad.test"]}, "target": "blk"},
            ], "default": "vpn"}],
            "outbounds": [
                {"id": "out1", "outbound": {"type": "direct"}},
                {"id": "vpn", "outbound": {"type": "socks5", "host": "127.0.0.1", "port": 1081}},
                {"id": "blk", "outbound": {"type": "block", "block_method": "nxdomain"}},
            ],
        }));
        let p = Value::Object(graph::compile(&g).remove(0));
        assert!(p["dns"].is_object(), "{p}");
        let cfg = Value::Object(config::resolve(&p, &config::validate_global(&json!({}))));
        let bans = guard::bans_path().to_string_lossy().to_string();
        let env = singbox::compile::BuildEnv {
            bans_path: &bans,
            api_port: 1,
            api_secret: "s",
            cert: None,
            rulesets: &[],
            exclude_paths: &[],
            app_switch: Some(true),
            ip_auto: None,
            bypass: &[],
        };
        let (conf, _) = singbox::compile::build(&p, &cfg, &env).unwrap();
        // the work server is asked through the VPN block
        let work =
            conf["dns"]["servers"].as_array().unwrap().iter().find(|s| s["server"] == json!("10.0.0.53")).cloned();
        assert_eq!(work.as_ref().map(|w| w["detour"].clone()), Some(json!("d0_0")), "{conf}");
        assert!(conf["outbounds"].as_array().unwrap().iter().any(|o| o["tag"] == json!("d0_0")), "{conf}");
        let path = dir.join(format!("dns{k}.json"));
        std::fs::write(&path, serde_json::to_string_pretty(&conf).unwrap()).unwrap();
        let out = std::process::Command::new(&exe).arg("check").arg("-c").arg(&path).output().unwrap();
        assert!(out.status.success(), "case {k}: {}\n{conf}", String::from_utf8_lossy(&out.stderr));
    }
}

/// A Direct exit with the automatic IP version: a site that answers on IPv6 only gets measured through the card's
/// probe and goes into the exit's rule-set (IPv6 first); the probe's own connections stay out of the card's log;
/// the results are kept hashed; stopping removes the rule-set.
#[test]
fn direct_auto_ip_version_measures_through_its_exit() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    // a server on ::1 only (127.0.0.1 refuses the same port)
    let Ok(l6) = TcpListener::bind("[::1]:0") else {
        eprintln!("no IPv6 loopback: skipped");
        return;
    };
    let site = l6.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l6.incoming().flatten() {
            std::thread::spawn(move || {
                let mut s = s;
                let mut buf = [0u8; 64];
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 || s.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            });
        }
    });
    if TcpStream::connect(("127.0.0.1", site)).is_ok() {
        eprintln!("the IPv4 port is taken: skipped");
        return;
    }
    use std::net::ToSocketAddrs;
    if !("localhost", site).to_socket_addrs().is_ok_and(|mut a| a.any(|a| a.is_ipv6())) {
        eprintln!("localhost has no IPv6 address here: skipped");
        return;
    }
    let dir = temp_dir("ipver");
    let port = free_port();
    let p = card(json!({"type": "socks5", "host": "127.0.0.1", "port": port}), json!({"type": "direct"}));
    let glob = config::validate_global(&json!({}));
    let (hooks, log, _) = Log::hooks();
    let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    let set = dir.join("card1-ip6_0.json");
    assert!(set.is_file(), "the rule-set is written before sing-box starts");
    let conf: Value = serde_json::from_str(engine.config_text()).unwrap();
    let probe = conf["inbounds"].as_array().unwrap().iter().find(|i| i["tag"] == json!("ipprobe")).cloned().unwrap();
    assert_eq!(probe["listen"], json!("127.0.0.1"));
    assert_eq!(probe["users"][0]["username"], json!("p0"));

    // the card's own connection by name: it works (IPv4 first, then IPv6) and has the name measured
    // (sing-box looks names up itself: where it gets no ::1 for localhost, or cannot dial it - GitHub's Windows
    // runners - the name only reaches the refusing 127.0.0.1, and there is nothing to measure)
    let mut s = match socks5_domain(port, "localhost", site) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("sing-box finds no IPv6 address for localhost here ({e}): skipped");
            engine.stop();
            let _ = std::fs::remove_file(std::env::temp_dir().join("ipversion.json"));
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
    };
    s.write_all(b"hi").unwrap();
    // (the reply's bound address may be IPv6: the helper read 10 bytes of it, the rest comes first)
    let mut got = vec![];
    let mut buf = [0u8; 64];
    while !got.ends_with(b"hi") {
        let n = s.read(&mut buf).unwrap();
        assert!(n > 0 && got.len() < 64, "{got:?}");
        got.extend_from_slice(&buf[..n]);
    }
    let until = Instant::now() + Duration::from_secs(30);
    let names = || -> Value {
        serde_json::from_str::<Value>(&std::fs::read_to_string(&set).unwrap_or_default()).unwrap_or(Value::Null)
            ["rules"][0]["domain"]
            .clone()
    };
    while names() != json!(["localhost"]) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(names(), json!(["localhost"]), "IPv6 won: the name is looked up IPv6 first now");
    // the probe went to the addresses: none of that in the card's log
    let lines = log.0.lock().unwrap().clone();
    assert!(
        !lines.iter().any(|(_, m)| m.contains(&format!("[::1]:{site}")) || m.contains(&format!("127.0.0.1:{site}"))),
        "{lines:?}"
    );
    drop(s);
    engine.stop();
    assert!(!set.exists(), "the rule-set goes with the card");
    // (next to the run folder of the first card that measured in this process: the temp folder here, never the
    // user's settings folder)
    let db = std::env::temp_dir().join("ipversion.json");
    let saved = std::fs::read_to_string(&db).expect("results saved");
    assert!(!saved.contains("localhost"), "only hashes are kept: {saved}");
    let v: Value = serde_json::from_str(&saved).unwrap();
    assert!(
        v["sites"].as_object().unwrap().values().any(|r| r["p"] == json!(6) && r["a"].is_null() && r["b"].is_u64()),
        "{saved}"
    );
    let _ = std::fs::remove_file(&db);
    let _ = std::fs::remove_dir_all(&dir);
}

/// a rule list from a file (a hosts-style IP and a Clash payload, converted to a source rule-set) blocks its
/// addresses; one that does not list the address lets it through
#[test]
fn rule_list_from_a_file() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let echo = echo_server();
    for (list, through) in [("payload:\n  - IP-CIDR,127.0.0.0/8\n", false), ("10.0.0.0/8\nexample.com\n", true)] {
        let dir = temp_dir(&format!("rulelist{through}"));
        let file = dir.join("list.yaml");
        std::fs::write(&file, list).unwrap();
        let port = free_port();
        let p = card_graph(json!({
            "inbounds": [{"id": "card1", "name": "s", "target": "r1",
                "inbound": {"type": "socks5", "host": "127.0.0.1", "port": port}}],
            "outbounds": [{"id": "out1", "outbound": {"type": "direct"}}, {"id": "out2", "outbound": {"type": "block"}}],
            "routers": [{"id": "r1", "rules": [{"id": "x", "match": {"rule_list": [file.display().to_string()]}, "target": "out2"}], "default": "out1"}],
        }));
        let glob = config::validate_global(&json!({"block_private": false}));
        let mut e = env(&dir);
        let need = routedock_core::singbox::rulesets::needed(&p);
        e.rulesets =
            routedock_core::singbox::rulesets::ensure_in(&dir.join("sets"), &need, &|_| Err("offline".into()), &|_| {})
                .unwrap();
        let (hooks, _log, _) = Log::hooks();
        let mut engine = Engine::start(&p, &glob, &e, hooks).expect("start");
        let echoed = socks5_noauth(port, echo).is_ok_and(|mut s| {
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut got = [0u8; 8];
            s.write_all(b"hi").is_ok() && s.read_exact(&mut got).is_ok() && &got == b"echo: hi"
        });
        assert_eq!(echoed, through, "{list}");
        engine.stop();
    }
}

/// One server card (`ib`, on 127.0.0.1) and a SOCKS5 client card whose outbound is read from the server card's
/// share link, then one linked to the server card's block: Ok when a relayed connection through both worked each way.
fn server_card_roundtrip(name: &str, mut ib: Value, cert_dir: &std::path::Path) -> Result<(), String> {
    let dir = temp_dir(&format!("srv-{name}"));
    let udp = ib["type"] == "tuic" || ib["type"] == "hysteria2";
    let (sport, echo) = (if udp { free_udp_port() } else { free_port() }, echo_server());
    ib["host"] = json!("127.0.0.1");
    ib["port"] = json!(sport);
    let server = card(ib.clone(), json!({"type": "direct"}));
    let glob = config::validate_global(&json!({}));
    let mut e = env(&dir);
    if config::inbound_uses_cert(&server["inbound"]) {
        e.cert = Some(routedock_core::tls::server_cert_paths(&server, cert_dir).unwrap());
    }
    let (h1, l1, _) = Log::hooks();
    let mut s =
        Engine::start(&server, &glob, &e, h1).map_err(|x| format!("server {x:?} {:?}", l1.0.lock().unwrap()))?;
    let link = routedock_core::links::client_url(&json!({"name": name, "inbound": server["inbound"]}), "127.0.0.1");
    let (ob, _) = routedock_core::links::parse(&link).map_err(|x| format!("{link}: {x}"))?;
    let mut r = Ok(());
    for target in ["o", "card1"] {
        let cport = free_port();
        let client = card_graph(json!({
            "inbounds": [
                {"id": "card2", "name": "c", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": cport}, "target": target},
                {"id": "card1", "name": "s", "inbound": server["inbound"], "target": "d"},
            ],
            "outbounds": [{"id": "o", "outbound": ob}, {"id": "d", "outbound": {"type": "direct"}}],
        }));
        let (h2, l2, _) = Log::hooks();
        let mut c = match Engine::start(&client, &glob, &env(&dir), h2) {
            Ok(c) => c,
            Err(x) => {
                r = Err(format!("client to {target}: {x:?}"));
                break;
            }
        };
        let one = (|| -> Result<(), String> {
            let mut st = socks5_noauth(cport, echo).map_err(|x| x.to_string())?;
            st.write_all(b"hi").map_err(|x| x.to_string())?;
            let mut got = [0u8; 8];
            st.read_exact(&mut got).map_err(|x| x.to_string())?;
            (&got == b"echo: hi").then_some(()).ok_or("wrong reply".into())
        })();
        c.stop();
        if let Err(x) = one {
            let (l1, l2) = (l1.0.lock().unwrap(), l2.0.lock().unwrap());
            r = Err(format!("to {target}: {x}\nlink {link}\nserver {l1:?}\nclient {l2:?}"));
            break;
        }
    }
    s.stop();
    r
}

/// The connection test of a TUN or WireGuard card, which is no proxy to connect to: its stand-in follows the card's
/// rules to its exits (here one that lets through and Block).
#[test]
fn a_test_through_a_card_that_is_no_proxy() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let (open, shut) = (echo_server(), echo_server());
    for t in ["tun", "wireguard"] {
        let p = card_graph(json!({
            "inbounds": [{"id": "card1", "name": "c", "inbound": {"type": t, "port": 51820}, "target": "r"}],
            "routers": [{"id": "r", "rules": [{"id": "x", "match": {"port": [open.to_string()]}, "target": "d"}], "default": "b"}],
            "outbounds": [{"id": "d", "outbound": {"type": "direct"}}, {"id": "b", "outbound": {"type": "block"}}],
        }));
        let port = free_port();
        let bridge = routedock_core::probe::bridge_for(&p, port).unwrap();
        let (hooks, log, _) = Log::hooks();
        let glob = config::validate_global(&json!({}));
        let mut e = Engine::start(&bridge, &glob, &env(&temp_dir(&format!("standin-{t}"))), hooks).expect("start");
        let mut got = [0u8; 8];
        let mut talk = |to: u16| -> std::io::Result<[u8; 8]> {
            let mut s = socks5_noauth(port, to)?;
            s.write_all(b"hi")?;
            s.read_exact(&mut got)?;
            Ok(got)
        };
        assert_eq!(talk(open).unwrap_or_else(|x| panic!("{t}: {x} {:?}", log.0.lock().unwrap())), *b"echo: hi");
        assert!(talk(shut).is_err(), "{t}: went past the card's rules");
        e.stop();
    }
}

/// VLESS (TLS, REALITY, none), VMess, Trojan, TUIC, AnyTLS and Hysteria2 (obfs) server cards, each used through its own
/// share link and by another card linked to it
#[test]
fn server_cards_through_their_links() {
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let certs = temp_dir("srv-certs").join("certs");
    let uuid = "0b5b8d9e-1234-4567-89ab-0123456789ab";
    // (REALITY borrows the handshake of a real TLS 1.3 site: an HTTPS card here)
    let dir = temp_dir("srv-site");
    let site_port = free_port();
    let site = card(json!({"type": "https", "host": "127.0.0.1", "port": site_port}), json!({"type": "direct"}));
    let mut e = env(&dir);
    e.cert = Some(routedock_core::tls::server_cert_paths(&site, &dir.join("certs")).unwrap());
    let (h, _, _) = Log::hooks();
    let mut site_engine = Engine::start(&site, &config::validate_global(&json!({})), &e, h).unwrap();
    let (private, public) = routedock_core::wg::reality_keypair();
    let cases = [
        ("vless-tls", json!({"type": "vless", "srv_uuid": uuid, "srv_security": "tls"})),
        (
            "vless-reality",
            json!({"type": "vless", "srv_uuid": uuid, "srv_security": "reality", "srv_flow": "xtls-rprx-vision",
            "reality_private_key": private, "reality_public_key": public, "reality_short_id": "ab12",
            "reality_handshake": format!("localhost:{site_port}")}),
        ),
        ("vless-none", json!({"type": "vless", "srv_uuid": uuid, "srv_security": "none"})),
        ("vmess", json!({"type": "vmess", "srv_uuid": uuid, "srv_security": "tls"})),
        ("hysteria2-obfs", json!({"type": "hysteria2", "hy2_password": "pw-hy2", "hy2_obfs_password": "pw-obfs"})),
        ("trojan", json!({"type": "trojan", "srv_password": "pw-trojan"})),
        ("tuic", json!({"type": "tuic", "srv_uuid": uuid, "srv_password": "pw-tuic"})),
        ("anytls", json!({"type": "anytls", "srv_password": "pw-any"})),
    ];
    let mut failed = vec![];
    for (name, ib) in cases {
        if let Err(e) = server_card_roundtrip(name, ib, &certs) {
            failed.push(format!("{name}: {e}"));
        }
    }
    site_engine.stop();
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// A restart that keeps the card running (`handoff`): the engine is handed over and taken back (here within one
/// process: the handles are copied out of itself), a connection open before it goes on after, the log lines come
/// to the new engine, and its death is reported again. Settings that changed meanwhile: a new sing-box instead.
#[cfg(any(windows, unix))]
#[test]
fn a_handed_over_engine_keeps_its_connections() {
    use routedock_core::handoff;
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("handoff");
    let port = free_port();
    let echo = echo_server();
    let p = card(
        json!({"type": "socks5", "host": "127.0.0.1", "port": port, "auth_enabled": true, "username": "u", "password": "pw"}),
        json!({"type": "direct"}),
    );
    let glob = config::validate_global(&json!({}));
    let (hooks, _log, died) = Log::hooks();
    let mut old = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    let mut s = socks5(port, "u", "pw", echo).expect("socks5 connect");
    s.write_all(b"before").unwrap();
    let mut got = [0u8; 12];
    s.read_exact(&mut got).unwrap();

    let d = old.detach().expect("detach");
    drop(old);
    let path = dir.join("handoff.json");
    handoff::write(&path, &handoff::Package { cards: vec![d], running: vec!["card1".into()], pc_kept: false }).unwrap();
    // (sing-box logs while nobody reads: it waits in the pipe)
    let mut s2 = socks5(port, "u", "pw", echo).expect("a connection between the two copies");
    assert_eq!(handoff::receive(&path), Ok(1));
    assert!(!path.exists(), "the package is the old copy's sign: deleted once taken");
    assert_eq!(handoff::take_running(), vec!["card1".to_string()]);

    let (hooks, log, died2) = Log::hooks();
    let mut new = Engine::start(&p, &glob, &env(&dir), hooks).expect("take over");
    assert!(log.wait_for(|(_, m)| m == "Kept running through the restart", 1), "{:?}", log.0.lock().unwrap());
    // the connection opened before the restart still relays
    s.write_all(b"after!").unwrap();
    s.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"echo: after!");
    s2.write_all(b"middle").unwrap();
    s2.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"echo: middle");
    // the new engine reads the log (a new connection's line) and polls the Clash API
    let _s3 = socks5(port, "u", "pw", echo).unwrap();
    assert!(
        log.wait_for(|(lv, m)| *lv == Level::Tcp && m.contains(&format!("-> 127.0.0.1:{echo}")), 5),
        "{:?}",
        log.0.lock().unwrap()
    );
    let until = Instant::now() + Duration::from_secs(5);
    while new.stats().tcp_active < 2 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(new.stats().tcp_active >= 2, "{:?}", new.stats());

    // handed over again, and this time the settings changed: the running sing-box ends, a new one starts
    let d = new.detach().expect("detach again");
    drop(new);
    handoff::write(&path, &handoff::Package { cards: vec![d], running: vec![], pc_kept: false }).unwrap();
    assert_eq!(handoff::receive(&path), Ok(1));
    let changed = config::validate_global(&json!({"timeout": 77}));
    let (hooks, log, _) = Log::hooks();
    let mut fresh = Engine::start(&p, &changed, &env(&dir), hooks).expect("start anew");
    assert!(!log.0.lock().unwrap().iter().any(|(_, m)| m == "Kept running through the restart"));
    let mut buf = [0u8; 1];
    assert!(matches!(s.read(&mut buf), Ok(0) | Err(_)), "the old sing-box ended with its connections");
    let mut s4 = socks5(port, "u", "pw", echo).expect("the new sing-box answers");
    s4.write_all(b"fresh!").unwrap();
    s4.read_exact(&mut got).unwrap();
    fresh.stop();
    assert!(died.lock().unwrap().is_empty() && died2.lock().unwrap().is_empty(), "a handover is not a death");
}

/// Linux / macOS: a sing-box that a crashed copy left running (its pid file there, nobody holding it) is ended at the
/// next start; a pid file of a process that is no longer sing-box goes without ending anything.
#[cfg(unix)]
#[test]
fn an_engine_a_crash_left_running_is_ended_at_the_next_start() {
    use routedock_core::singbox::process::end_leftovers;
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let dir = temp_dir("leftover");
    let port = free_port();
    let p = card(json!({"type": "socks5", "host": "127.0.0.1", "port": port}), json!({"type": "direct"}));
    let glob = config::validate_global(&json!({}));
    let (hooks, _log, _) = Log::hooks();
    let mut old = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    // (as after a crash: the engine let go of, its process and pid file left)
    let d = old.detach().expect("detach");
    drop(old);
    let pid_file = dir.join("card1.pid");
    assert!(pid_file.exists(), "the pid is written when sing-box starts");
    assert!(TcpStream::connect(("127.0.0.1", port)).is_ok(), "still running");
    // a pid file whose process runs another program
    std::fs::write(dir.join("other.pid"), format!("{}\n/not/sing-box\n", std::process::id())).unwrap();
    assert_eq!(end_leftovers(&dir), 1);
    assert!(!pid_file.exists() && !dir.join("other.pid").exists());
    let until = Instant::now() + Duration::from_secs(5);
    while TcpStream::connect(("127.0.0.1", port)).is_ok() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "sing-box {} ended", d.pid);
}

/// an echo server that also counts the connections that reached it (a leak shows as a count above zero)
fn counting_echo() -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            h.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let mut s = s;
                let mut buf = [0u8; 4096];
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 || s.write_all(&[b"echo: ", &buf[..n]].concat()).is_err() {
                        break;
                    }
                }
            });
        }
    });
    (port, hits)
}

/// whether "hi" comes back as "echo: hi" over this connection
fn echoes(s: &mut TcpStream) -> bool {
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut got = [0u8; 8];
    s.write_all(b"hi").is_ok() && s.read_exact(&mut got).is_ok() && &got == b"echo: hi"
}

/// whether a new connection through the card reaches the echo server and comes back
fn reaches(card: u16, dest: u16) -> bool {
    socks5_noauth(card, dest).is_ok_and(|mut s| echoes(&mut s))
}

/// The kill switches refuse the traffic itself, not only show a state, and a dead exit never falls back to a way
/// out that skips it: the destination counts every connection that reached it.
#[test]
fn kill_switches_refuse_connections_and_never_leak() {
    use std::sync::atomic::Ordering;
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let glob = config::validate_global(&json!({}));

    // 1. an IF switch used as a kill switch: off, everything goes to its Block exit; on, out directly
    for on in [false, true] {
        let (echo, hits) = counting_echo();
        let dir = temp_dir(&format!("killif{on}"));
        let port = free_port();
        let p = card_graph(json!({
            "inbounds": [{"id": "card1", "name": "s", "target": "k",
                "inbound": {"type": "socks5", "host": "127.0.0.1", "port": port}}],
            "routers": [{"id": "k", "name": "Kill", "style": "if", "switch": true, "switch_on": on,
                "rules": [{"name": "then", "match": {}, "target": "out1"}], "default": "blk"}],
            "outbounds": [{"id": "out1", "outbound": {"type": "direct"}}, {"id": "blk", "outbound": {"type": "block"}}],
        }));
        let (hooks, _log, _) = Log::hooks();
        let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
        assert_eq!(reaches(port, echo), on, "switch on = {on}");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(hits.load(Ordering::SeqCst) > 0, on, "switch on = {on}: connections that reached the site");
        engine.stop();
    }

    // 2. RouteDock's own switch at run time: off closes the open connections and refuses new ones; on again lets
    //    them through; a card started while it is off refuses from the first connection
    let (echo, hits) = counting_echo();
    let dir = temp_dir("killapp");
    let port = free_port();
    let p = card(json!({"type": "socks5", "host": "127.0.0.1", "port": port}), json!({"type": "direct"}));
    let (hooks, _log, _) = Log::hooks();
    let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
    let mut open = socks5_noauth(port, echo).expect("connect while on");
    assert!(echoes(&mut open));
    engine.set_app_on(false).expect("switch off");
    // (the close reaches the client a moment later)
    let until = Instant::now() + Duration::from_secs(5);
    let mut closed = false;
    while !closed && Instant::now() < until {
        closed = !echoes(&mut open);
    }
    assert!(closed, "a connection open before the switch went off still carries data");
    let before = hits.load(Ordering::SeqCst);
    for _ in 0..3 {
        assert!(!reaches(port, echo), "a new connection got through while off");
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(hits.load(Ordering::SeqCst), before, "the site was reached while off");
    engine.set_app_on(true).expect("switch on");
    assert!(reaches(port, echo), "on again: connections go through");
    engine.stop();

    let (echo, hits) = counting_echo();
    let dir = temp_dir("killappstart");
    let port = free_port();
    let p = card(json!({"type": "socks5", "host": "127.0.0.1", "port": port}), json!({"type": "direct"}));
    let (hooks, _log, _) = Log::hooks();
    let mut e = env(&dir);
    e.app_on = false;
    let mut engine = Engine::start(&p, &glob, &e, hooks).expect("start while off");
    assert!(!reaches(port, echo), "a card started while off let a connection through");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    engine.stop();

    // 3. a dead exit (a proxy server that is not there): the connection fails, it does not go out directly; and
    //    a failover group of dead exits does not either
    let dead = [free_port(), free_port()];
    let socks = |p: u16| json!({"type": "socks5", "host": "127.0.0.1", "port": p});
    let graphs = [
        ("single", json!({"outbounds": [{"id": "out1", "outbound": socks(dead[0])}]}), "out1"),
        (
            "failover",
            json!({"outbounds": [
                {"id": "a", "outbound": socks(dead[0])},
                {"id": "b", "outbound": socks(dead[1])},
                {"id": "g", "outbound": {"type": "group", "group_mode": "failover"}, "members": ["a", "b"]},
            ]}),
            "g",
        ),
    ];
    for (name, outs, target) in graphs {
        let (echo, hits) = counting_echo();
        let dir = temp_dir(&format!("killdead{name}"));
        let port = free_port();
        let mut g = outs;
        g["inbounds"] = json!([{"id": "card1", "name": "s", "target": target,
            "inbound": {"type": "socks5", "host": "127.0.0.1", "port": port}}]);
        let p = card_graph(g);
        let (hooks, _log, _) = Log::hooks();
        let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
        for _ in 0..3 {
            assert!(!reaches(port, echo), "{name}: a dead exit let a connection through");
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(hits.load(Ordering::SeqCst), 0, "{name}: the site was reached past a dead exit");
        engine.stop();
    }
}

/// Both sides of a switch in one config (a TUN card with Block answers to lookups, DNS through the exit, an address
/// rule behind the switch): sing-box takes it, and the switch's state changes nothing but the selectors' defaults.
#[test]
fn switch_configs_pass_sing_box_check() {
    let _serial = serial();
    let Some(exe) = exe() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let dir = temp_dir("switchcheck");
    let _ = env(&dir);
    guard::write_bans(true);
    let bans = guard::bans_path().to_string_lossy().to_string();
    let env = singbox::compile::BuildEnv {
        bans_path: &bans,
        api_port: 1,
        api_secret: "s",
        cert: None,
        rulesets: &[],
        exclude_paths: &[],
        app_switch: Some(true),
        ip_auto: None,
        bypass: &[],
    };
    for (k, inbound) in
        [json!({"type": "tun", "tun_fakeip": true}), json!({"type": "http", "port": 18080})].iter().enumerate()
    {
        let conf = |on: bool| {
            let g = graph::validate(&json!({
                "inbounds": [{"id": "card1", "name": "c", "inbound": inbound, "target": "s"}],
                "routers": [
                    {"id": "s", "style": "if", "switch": true, "switch_on": on,
                        "rules": [{"id": "z", "match": {}, "target": "r"}], "default": "k"},
                    {"id": "r", "rules": [{"id": "x", "name": "lan", "match": {"ip_cidr": ["10.0.0.0/8"]}, "target": "d"},
                        {"id": "y", "name": "corp", "match": {"domain_suffix": ["corp.test"]}, "target": "d"}],
                        "default": "vpn"},
                ],
                "outbounds": [
                    {"id": "d", "outbound": {"type": "direct"}},
                    {"id": "vpn", "outbound": {"type": "socks5", "host": "127.0.0.1", "port": 1081}},
                    {"id": "k", "outbound": {"type": "block", "block_method": "nxdomain"}},
                ],
            }));
            let p = routedock_core::manager::live_form(&Value::Object(graph::compile(&g).remove(0))).unwrap();
            let glob = config::validate_global(&json!({"dns_server": "tls://1.1.1.1", "dns_via_outbound": true}));
            let cfg = Value::Object(config::resolve(&p, &glob));
            for (tag, on) in singbox::compile::switches(&p) {
                let file = singbox::compile::switch_path(&bans, "card1", &tag);
                std::fs::write(file, singbox::compile::switch_ruleset(on).to_string()).unwrap();
            }
            singbox::compile::build(&p, &cfg, &env).unwrap().0
        };
        let (mut on, off) = (conf(true), conf(false));
        for c in [&on, &off] {
            let path = dir.join(format!("switch{k}.json"));
            std::fs::write(&path, serde_json::to_string_pretty(c).unwrap()).unwrap();
            let out = std::process::Command::new(&exe).arg("check").arg("-c").arg(&path).output().unwrap();
            assert!(out.status.success(), "case {k}: {}\n{c}", String::from_utf8_lossy(&out.stderr));
        }
        let mut changed = 0;
        for (a, b) in on["outbounds"].as_array_mut().unwrap().iter_mut().zip(off["outbounds"].as_array().unwrap()) {
            if a["default"] != b["default"] {
                assert_eq!((&a["tag"], &a["type"]), (&json!("dnsway"), &json!("selector")));
                a["default"] = b["default"].clone();
                changed += 1;
            }
        }
        assert_eq!((on, changed), (off, 1), "case {k}");
    }
}

/// The rule tester finds out what the card would: names from the card's own DNS, lists and categories by sing-box.
#[test]
fn the_rule_test_knows_what_the_card_would() {
    use routedock_core::{rulefacts, ruletest};
    let _serial = serial();
    let Some(sing_box) = exe() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let dir = temp_dir("facts");
    let glob = config::validate_global(&json!({"singbox_path": sing_box.to_string_lossy()}));
    let ask = |p: &Value, host: &str| {
        let q = ruletest::Query { host: host.into(), port: 443, ..Default::default() };
        let (ruleset_dir, run_dir) = (dir.join("rulesets"), dir.clone());
        let mut facts = rulefacts::Real { proxy: p, glob: &glob, ruleset_dir, run_dir };
        ruletest::judge(p, None, &q, Some(&mut facts))
    };
    let (names, nets) = (dir.join("names.txt"), dir.join("nets.txt"));
    std::fs::write(&names, "listed.test\n").unwrap();
    std::fs::write(&nets, "127.0.0.0/8\n").unwrap();
    let rule = |id: &str, m: Value| json!({"id": id, "name": id, "match": m, "target": id});
    let out = |id: &str| json!({"id": id, "outbound": {"type": "direct"}});
    let graph = |server: u16, rules: Vec<Value>| {
        card_graph(json!({
            "inbounds": [{"id": "card1", "inbound": {"type": "http", "host": "127.0.0.1", "port": free_port()},
                "target": "r", "overrides": {"dns_server": format!("127.0.0.1:{server}")}}],
            "outbounds": [out("names"), out("far"), out("nets"), out("d")],
            "routers": [{"id": "r", "rules": rules, "default": "d"}],
        }))
    };
    let p = graph(
        fake_dns("known.test"),
        vec![
            rule("names", json!({"rule_list": [names.to_string_lossy()]})),
            rule("far", json!({"ip_cidr": ["10.0.0.0/8"]})),
            rule("nets", json!({"rule_list": [nets.to_string_lossy()]})),
        ],
    );
    let o = ask(&p, "www.listed.test");
    assert_eq!((o.block.as_deref(), o.addresses.len()), (Some("names"), 0), "{o:?}");
    // (only the card's DNS server knows this one)
    let o = ask(&p, "known.test");
    assert_eq!((o.block.as_deref(), o.addresses.clone()), (Some("nets"), vec![[127, 0, 0, 1].into()]), "{o:?}");
    let o = ask(&p, "unknown.test");
    assert!(o.failed.is_some() && o.block.is_none(), "{o:?}");
    // a DNS block's records and rules answer
    let mut g = Value::Object(dns_block_graph(free_port(), free_port(), fake_dns("known.test")));
    g["routers"] = json!([{"id": "r", "rules": [rule("in", json!({"ip_cidr": ["127.0.0.0/8"]}))], "default": "out1"}]);
    g["routers"][0]["rules"][0]["target"] = json!("out1");
    g["relays"][0]["outputs"][0]["target"] = json!("r");
    let p = Value::Object(graph::compile(&graph::validate(&g)).remove(0));
    assert_eq!(ask(&p, "nas.test").rule.as_deref(), Some("in"));
    assert!(ask(&p, "x.ads.test").failed.is_some());

    // the categories (downloaded)
    let p = graph(
        fake_dns("known.test"),
        vec![rule("names", json!({"geosite": ["google"]})), rule("far", json!({"geoip": ["cn"]}))],
    );
    // (each is downloaded when first asked for, and either may fail)
    let missing = |o: &ruletest::Outcome, kind: &str, name: &str| {
        let gone = o.why.is_some() && !dir.join("rulesets").join(singbox::rulesets::tag(kind, name) + ".srs").exists();
        if gone {
            eprintln!("{kind} {name} was not downloaded ({:?}): skipped", o.why);
        }
        gone
    };
    let o = ask(&p, "www.google.com");
    if missing(&o, "geosite", "google") {
        return;
    }
    assert_eq!((o.block.as_deref(), &o.by), (Some("names"), &Some(("geosite".into(), "google".into()))), "{o:?}");
    let o = ask(&p, "114.114.114.114");
    if missing(&o, "geoip", "cn") {
        return;
    }
    assert_eq!(o.block.as_deref(), Some("far"), "{o:?}");
    let o = ask(&p, "8.8.8.8");
    assert_eq!(o.block.as_deref(), Some("d"), "{o:?}");
}

/// a SOCKS5 server that reaches every address, each an echo ("echo: hi"): the internet behind a card's exit
fn echo_internet() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || -> std::io::Result<()> {
                let mut s = s;
                let mut hello = [0u8; 2];
                s.read_exact(&mut hello)?;
                s.read_exact(&mut vec![0u8; hello[1] as usize])?;
                s.write_all(&[5, 0])?;
                let mut head = [0u8; 4];
                s.read_exact(&mut head)?;
                s.read_exact(&mut vec![0u8; if head[3] == 4 { 18 } else { 6 }])?; // (an address and a port)
                s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
                let mut buf = [0u8; 4096];
                loop {
                    let n = s.read(&mut buf)?;
                    if n == 0 {
                        return Ok(());
                    }
                    s.write_all(&[b"echo: ", &buf[..n]].concat())?;
                }
            });
        }
    });
    port
}

/// a device's sing-box, connected with the .ovpn file's own certificates: SOCKS5 on `port` into the tunnel
struct Device(std::process::Child, u16);

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Device {
    fn connect(dir: &std::path::Path, name: &str, conf: &str) -> Device {
        let block = |tag: &str| -> Vec<String> {
            let text = conf.split(&format!("<{tag}>\n")).nth(1).unwrap().split(&format!("\n</{tag}>")).next().unwrap();
            text.lines().map(String::from).collect()
        };
        let word = |line: &str, n: usize| {
            conf.lines().find(|l| l.starts_with(line)).and_then(|l| l.split(' ').nth(n)).unwrap().to_string()
        };
        let port = free_port();
        let c = json!({
            "log": {"level": "error"},
            "inbounds": [{"type": "socks", "listen": "127.0.0.1", "listen_port": port}],
            "endpoints": [{"type": "openvpn-client", "tag": "vpn", "server": word("remote ", 1),
                "server_port": word("remote ", 2).parse::<u16>().unwrap(), "network": word("proto ", 1),
                "tls": {"server_name": word("verify-x509-name", 1), "server_name_type": "name",
                    "certificate": block("ca"), "client_certificate": block("cert"), "client_key": block("key"),
                    "control_wrap": {"type": "tls_crypt", "key": block("tls-crypt")}}}],
            "route": {"final": "vpn"},
        });
        let path = dir.join(format!("{name}.json"));
        std::fs::write(&path, c.to_string()).unwrap();
        let mut cmd = std::process::Command::new(exe().unwrap());
        cmd.args(["run", "-c"]).arg(&path);
        cmd.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        Device(cmd.spawn().unwrap(), port)
    }

    /// whether `ip` echoes through the tunnel, asked until it does or `secs` are over
    fn reaches(&self, ip: &str, secs: u64) -> bool {
        let to = match ip.parse().unwrap() {
            std::net::IpAddr::V4(a) => [&[5, 1, 0, 1][..], &a.octets(), &[0, 80]].concat(),
            std::net::IpAddr::V6(a) => [&[5, 1, 0, 4][..], &a.octets(), &[0, 80]].concat(),
        };
        let once = || -> std::io::Result<bool> {
            let mut s = TcpStream::connect(("127.0.0.1", self.1))?;
            s.set_read_timeout(Some(Duration::from_secs(3)))?;
            s.write_all(&[5, 1, 0])?;
            s.read_exact(&mut [0u8; 2])?;
            s.write_all(&to)?;
            let mut rep = [0u8; 4];
            s.read_exact(&mut rep)?;
            s.read_exact(&mut vec![0u8; if rep[3] == 4 { 18 } else { 6 }])?;
            Ok(rep[1] == 0 && echoes(&mut s))
        };
        let until = Instant::now() + Duration::from_secs(secs);
        loop {
            if once().unwrap_or(false) {
                return true;
            }
            if Instant::now() > until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// An OpenVPN server card, over UDP and TCP: a device connects with its .ovpn file, the Router decides where its
/// traffic goes, and a device removed from the card is refused (its certificate is still a valid one). The devices'
/// IPv6 follows the same rules when the card allows it (here: over UDP), else it is refused.
#[test]
fn openvpn_server_card_takes_its_devices_and_follows_rules() {
    use routedock_core::ovpn;
    let _serial = serial();
    if exe().is_none() {
        eprintln!("sing-box not found: skipped");
        return;
    }
    let internet = echo_internet();
    for (net, ipv6) in [("udp", "allow"), ("tcp", "refuse")] {
        let dir = temp_dir(&format!("ovpn-{net}"));
        let mut ib = json!({"type": "openvpn", "host": "127.0.0.1", "port": free_port(), "ovpn_network": net, "ovpn_ipv6": ipv6,
            "ovpn_pki": ovpn::new_pki().unwrap()});
        let (phone, lost) = (ovpn::new_device(&ib, "phone").unwrap(), ovpn::new_device(&ib, "lost").unwrap());
        ib["ovpn_peers"] = json!(json!([phone]).to_string());
        let p = card_graph(json!({
            "inbounds": [{"id": "card1", "name": "vpn", "target": "r1", "inbound": ib}],
            "outbounds": [{"id": "out1", "outbound": {"type": "socks5", "host": "127.0.0.1", "port": internet}},
                {"id": "out2", "outbound": {"type": "block"}}],
            "routers": [{"id": "r1", "rules": [{"id": "x", "name": "no", "match": {"ip_cidr": ["192.0.2.9/32", "2001:db8::9/128"]}, "target": "out2"}], "default": "out1"}],
        }));
        assert!(
            routedock_core::checks::check_proxy(&p, &[]).is_empty(),
            "{:?}",
            routedock_core::checks::check_proxy(&p, &[])
        );
        let glob = config::validate_global(&json!({}));
        let (hooks, log, died) = Log::hooks();
        let mut engine = Engine::start(&p, &glob, &env(&dir), hooks).expect("start");
        let conf = |d: &Value| ovpn::client_conf(&p["inbound"], d, "127.0.0.1");
        let good = Device::connect(&dir, "phone", &conf(&phone));
        assert!(good.reaches("192.0.2.1", 15), "{net}: {:?}", log.0.lock().unwrap());
        assert!(!good.reaches("192.0.2.9", 0), "{net}: the rule blocks this address");
        assert_eq!(good.reaches("2001:db8::1", if ipv6 == "allow" { 5 } else { 0 }), ipv6 == "allow", "{net}");
        assert!(!good.reaches("2001:db8::9", 0), "{net}: the rule blocks this address");
        let has = |lv: Level, text: &str| log.wait_for(|(l, m)| *l == lv && m.contains(text), 5);
        assert!(has(Level::Tcp, "10.77.0.2:") && has(Level::Tcp, "-> 192.0.2.1:80"), "{:?}", log.0.lock().unwrap());
        assert!(engine.stats().blocked > 0, "a refused connection is counted: {:?}", engine.stats());
        let gone = Device::connect(&dir, "lost", &conf(&lost));
        assert!(!gone.reaches("192.0.2.1", 5), "{net}: a removed device got in");
        assert!(good.reaches("192.0.2.1", 5), "{net}: the other device is still connected");
        drop((good, gone));
        engine.stop();
        assert!(died.lock().unwrap().is_empty());
    }
}

/// A WireGuard server card answers its devices' lookups itself, whichever server they ask (its own address in new
/// configs, 1.1.1.1 in older ones), by the card's DNS block; the rest of the traffic goes on to its exit.
#[test]
fn wireguard_server_card_answers_its_devices_names() {
    use routedock_core::wg;
    let _serial = serial();
    let Some(exe) = exe() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let dir = temp_dir("wgdns");
    let (listen, internet) = (free_udp_port(), echo_internet());
    let mut g = serde_json::to_value(dns_block_graph(free_port(), free_port(), fake_dns("real.test"))).unwrap();
    let (private, public) = wg::keypair();
    let peer = json!({"name": "phone", "private_key": private, "public_key": public, "address": "10.66.0.2/32"});
    g["inbounds"][0]["inbound"] = json!({"type": "wireguard", "host": "0.0.0.0", "port": listen,
        "wg_private_key": wg::keypair().0, "wg_peers": json!([peer]).to_string()});
    g["outbounds"][0]["outbound"] = json!({"type": "socks5", "host": "127.0.0.1", "port": internet});
    let p = card_graph(g);
    let (hooks, log, _) = Log::hooks();
    let mut engine = Engine::start(&p, &config::validate_global(&json!({})), &env(&dir), hooks).expect("start");

    // the device, by its .conf file: its lookups (as its system sends them) come in at `ports`
    let conf = wg::client_conf(&p["inbound"], &peer, "127.0.0.1");
    let of = |k: &str| {
        conf.lines().find_map(|l| l.strip_prefix(&format!("{k} = "))).unwrap_or_else(|| panic!("{k}")).to_string()
    };
    assert_eq!(of("DNS"), "10.66.0.1");
    let ports = [free_udp_port(), free_udp_port()];
    let socks = free_port();
    let ask = |port: u16, server: &str| {
        json!({"type": "direct", "listen": "127.0.0.1", "listen_port": port, "network": "udp",
            "override_address": server, "override_port": 53})
    };
    let c = json!({
        "log": {"level": "error"},
        "inbounds": [ask(ports[0], &of("DNS")), ask(ports[1], "1.1.1.1"),
            {"type": "socks", "listen": "127.0.0.1", "listen_port": socks}],
        "endpoints": [{"type": "wireguard", "tag": "vpn", "address": [of("Address")], "private_key": of("PrivateKey"),
            "peers": [{"address": "127.0.0.1", "port": listen, "public_key": of("PublicKey"),
                "allowed_ips": [of("AllowedIPs")]}]}],
        "route": {"final": "vpn"},
    });
    let path = dir.join("phone.json");
    std::fs::write(&path, c.to_string()).unwrap();
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["run", "-c"]).arg(&path).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let phone = Device(cmd.spawn().unwrap(), socks);

    assert!(phone.reaches("192.0.2.1", 15), "{:?}", log.0.lock().unwrap());
    let localhost = Some(std::net::Ipv4Addr::LOCALHOST);
    for port in ports {
        assert_eq!(dns_query(port, "nas.test"), (0, localhost), "{:?}", log.0.lock().unwrap());
        assert_eq!(dns_query(port, "real.test"), (0, localhost));
        assert_eq!(dns_query(port, "x.ads.test").0, 3, "NXDOMAIN");
    }
    assert!(
        log.wait_for(|(lv, m)| *lv == Level::Blocked && m.contains("x.ads.test"), 5),
        "{:?}",
        log.0.lock().unwrap()
    );
    drop(phone);
    engine.stop();
}
