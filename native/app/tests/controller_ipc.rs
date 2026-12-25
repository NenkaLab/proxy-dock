//! The controller with a settings file of two cards, talked to like the window does (needs bin/<platform>/sing-box).

use routedock::{controller, ipc};
use serde_json::{Value, json};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// the run folder is process-wide: the tests of this file take turns
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// One test at a time, and the registry keys of start at login and the system proxy pointed at a test key
/// (never the real settings).
fn serial() -> std::sync::MutexGuard<'static, ()> {
    let g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let base = format!(r"Software\RouteDockTest\ipc{}", std::process::id());
    routedock_core::platform::set_test_keys(&format!(r"{base}\Run"), &format!(r"{base}\Inet"));
    // (macOS / Linux: the login items in a temporary folder)
    routedock_core::platform::set_test_dir(
        &std::env::temp_dir().join(format!("routedock-ipc-login-{}", std::process::id())),
    );
    g
}

/// a port free for TCP and UDP both (cards listen on both; Windows keeps some ranges for UDP alone)
fn free_port() -> u16 {
    routedock_core::util::free_port_tcp_udp([127, 0, 0, 1].into()).unwrap()
}

fn singbox() -> Option<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    routedock_core::singbox::find(routedock_core::singbox::EXE, "", &[root])
}

/// the window's side: (writer, messages from the core)
fn connect(h: &controller::Handle, token: &str) -> (TcpStream, Receiver<Value>) {
    let mut s = TcpStream::connect(("127.0.0.1", h.port)).unwrap();
    ipc::send(&mut s, &json!({"cmd": "hello", "token": token})).unwrap();
    let (tx, rx) = channel();
    let r = routedock_core::net::clone_stream(&s).unwrap();
    std::thread::spawn(move || {
        for v in ipc::messages(r) {
            if tx.send(v).is_err() {
                break;
            }
        }
    });
    (s, rx)
}

/// the next message matching f within secs
fn expect(rx: &Receiver<Value>, secs: u64, f: impl Fn(&Value) -> bool) -> Option<Value> {
    let until = Instant::now() + Duration::from_secs(secs);
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(v) if f(&v) => return Some(v),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

#[test]
fn window_protocol() {
    let _serial = serial();
    let Some(exe) = singbox() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let home = std::env::temp_dir().join(format!("routedock-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let (p1, p2) = (free_port(), free_port());
    let settings = json!({
        "version": 3,
        "global": {"language": "ko", "singbox_path": exe.display().to_string()},
        "graph": {
            "inbounds": [
                {"id": "a1", "name": "auto", "autostart": true, "inbound": {"type": "http", "host": "127.0.0.1", "port": p1}, "target": "o"},
                {"id": "b2", "name": "manual", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": p2}, "target": "o"},
            ],
            "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    // the run folder and certificates go under the test folder too
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path).unwrap();

    // a wrong token gets nothing and is dropped
    let (_bad, bad_rx) = connect(&h, "nope");
    assert!(expect(&bad_rx, 2, |_| true).is_none());

    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    assert_eq!(hello["language"], "ko");
    let cards = hello["cards"].as_array().unwrap();
    assert_eq!(cards.iter().map(|c| c["name"].as_str().unwrap()).collect::<Vec<_>>(), ["auto", "manual"]);
    assert!(cards[0]["summary"].as_str().unwrap().starts_with("HTTP 127.0.0.1:"), "{}", cards[0]);

    // the autostart card runs (it may have been running before the hello)
    let until = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", p1)).is_err() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(TcpStream::connect(("127.0.0.1", p1)).is_ok(), "autostart card not listening");
    // (the port opens a moment before the card is marked running)
    let running = || h.cards().iter().any(|c| c.id == "a1" && c.state == routedock_core::manager::State::Running);
    while !running() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(running(), "autostart card not running");

    // toggle the manual one on and off
    ipc::send(&mut w, &json!({"cmd": "toggle", "id": "b2"})).unwrap();
    assert!(
        expect(&rx, 10, |v| v["ev"] == "card" && v["card"]["id"] == "b2" && v["card"]["state"] == "running").is_some()
    );
    assert!(TcpStream::connect(("127.0.0.1", p2)).is_ok());
    assert!(
        expect(&rx, 5, |v| v["ev"] == "log"
            && v["entries"][0]["name"] == "manual"
            && v["entries"][0]["message"].as_str().unwrap().starts_with("시작: "))
        .is_some()
    );
    assert!(expect(&rx, 3, |v| v["ev"] == "stats" && v["stats"]["b2"].is_object()).is_some());
    ipc::send(&mut w, &json!({"cmd": "toggle", "id": "b2"})).unwrap();
    assert!(
        expect(&rx, 10, |v| v["ev"] == "card" && v["card"]["id"] == "b2" && v["card"]["state"] == "stopped").is_some()
    );

    // stop all, then quit: nothing listening
    ipc::send(&mut w, &json!({"cmd": "stop_all"})).unwrap();
    assert!(
        expect(&rx, 10, |v| v["ev"] == "card" && v["card"]["id"] == "a1" && v["card"]["state"] == "stopped").is_some()
    );
    h.quit(Duration::from_secs(10));
    assert!(TcpStream::connect(("127.0.0.1", p1)).is_err() && TcpStream::connect(("127.0.0.1", p2)).is_err());
    let _ = std::fs::remove_dir_all(&home);
}

fn saved(path: &std::path::Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn editing_saves_and_applies() {
    let _serial = serial();
    let Some(exe) = singbox() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let home = std::env::temp_dir().join(format!("routedock-edit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let (p1, up) = (free_port(), free_port());
    let settings = json!({
        "version": 3,
        "global": {"singbox_path": exe.display().to_string()},
        "graph": {
            "inbounds": [{"id": "a1", "name": "card", "autostart": true, "inbound": {"type": "http", "host": "127.0.0.1", "port": p1, "auth_enabled": true, "username": "u", "password": "secret pw"}, "target": "d"}],
            "outbounds": [
                {"id": "d", "name": "Direct", "outbound": {"type": "direct"}},
                {"id": "s", "name": "Up", "outbound": {"type": "socks5", "host": "127.0.0.1", "port": up}},
                {"id": "g", "name": "Group", "outbound": {"type": "group"}},
            ],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let until = Instant::now() + Duration::from_secs(10);
    while !h.cards().iter().any(|c| c.state == routedock_core::manager::State::Running) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }

    // plain-text password of the hand-written file: sealed on load (Windows DPAPI; elsewhere the settings key)
    let f = saved(&path);
    assert_eq!(f["version"], 3);
    let sealed = if cfg!(windows) { "password_dpapi" } else { "password_sealed" };
    assert!(f["graph"]["inbounds"][0]["inbound"].get("password").is_none());
    assert!(f["graph"]["inbounds"][0]["inbound"][sealed].as_str().unwrap().len() > 20);

    // moving: saved
    ipc::send(&mut w, &json!({"cmd": "move", "blocks": [{"key": "a1", "x": 33.5, "y": 44.0}]})).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while saved(&path)["graph"]["inbounds"][0]["pos"] != json!([33.5, 44.0]) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(saved(&path)["graph"]["inbounds"][0]["pos"], json!([33.5, 44.0]));

    // a refused link: Direct ends a chain -> error with the reason, canvas sent again
    ipc::send(&mut w, &json!({"cmd": "connect", "from": "d", "out": 0, "to": "s", "in": 0})).unwrap();
    let e = expect(&rx, 5, |v| v["ev"] == "error").expect("error");
    assert!(e["message"].as_str().unwrap().contains("Direct"), "{e}");
    assert!(expect(&rx, 5, |v| v["ev"] == "graph").is_some());

    // the card now goes to Up: saved, and the running card restarts with it
    ipc::send(&mut w, &json!({"cmd": "connect", "from": "a1", "out": 0, "to": "s", "in": 0})).unwrap();
    let g = expect(&rx, 5, |v| v["ev"] == "graph").expect("graph");
    assert!(g["canvas"]["links"].as_array().unwrap().iter().any(|l| l["from"] == "a1" && l["to"] == "s"));
    assert_eq!(saved(&path)["graph"]["inbounds"][0]["target"], "s");
    assert!(
        expect(&rx, 10, |v| v["ev"] == "card"
            && v["card"]["id"] == "a1"
            && v["card"]["state"] == "running"
            && v["card"]["summary"].as_str().unwrap().contains(&format!("127.0.0.1:{up}")))
        .is_some()
    );

    // group members, adding and deleting blocks
    ipc::send(&mut w, &json!({"cmd": "connect", "from": "g", "out": 0, "to": "d", "in": 0})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "graph").expect("graph");
    assert_eq!(saved(&path)["graph"]["outbounds"][2]["members"], json!(["d"]));
    ipc::send(&mut w, &json!({"cmd": "add", "kind": 1, "x": 10.0, "y": 20.0})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "graph").expect("graph");
    assert_eq!(saved(&path)["graph"]["routers"][0]["name"], "Router");
    ipc::send(&mut w, &json!({"cmd": "delete", "keys": ["s"]})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "graph").expect("graph");
    let f = saved(&path);
    assert!(f["graph"]["outbounds"].as_array().unwrap().iter().all(|o| o["id"] != "s"));
    assert!(f["graph"]["inbounds"][0]["target"].is_null());
    // left with nothing to send to: the card stops
    assert!(
        expect(&rx, 10, |v| v["ev"] == "card" && v["card"]["id"] == "a1" && v["card"]["state"] == "stopped").is_some()
    );

    // the saved file reads back with the same password
    let l = routedock_core::config::load_from(&path).unwrap();
    assert_eq!(l.graph["inbounds"][0]["inbound"]["password"], "secret pw");
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn block_editor() {
    let _serial = serial();
    let Some(exe) = singbox() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let home = std::env::temp_dir().join(format!("routedock-form-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let (p1, p2) = (free_port(), free_port());
    let settings = json!({
        "version": 3,
        "global": {"singbox_path": exe.display().to_string()},
        "graph": {
            "inbounds": [{"id": "a1", "name": "card", "autostart": true, "inbound": {"type": "socks5", "host": "127.0.0.1", "port": p1}, "target": "r"}],
            "outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}}],
            "routers": [{"id": "r", "name": "R", "rules": [{"id": "x", "name": "kr", "match": {"domain_suffix": ["kr"]}, "target": "d"}], "default": "d"}],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let field =
        |form: &Value, key: &str| form["fields"].as_array().unwrap().iter().find(|f| f["key"] == key).cloned().unwrap();

    // a card: account fields appear with authentication on
    ipc::send(&mut w, &json!({"cmd": "edit_open", "id": "a1"})).unwrap();
    let f = expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    assert_eq!(f["kind"], "inbound");
    assert_eq!(field(&f, "inbound.port")["value"], p1);
    assert_eq!(field(&f, "inbound.username")["visible"], false);
    ipc::send(&mut w, &json!({"cmd": "edit_preview", "id": "a1", "values": {"inbound.auth_enabled": true}})).unwrap();
    let f = expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    assert_eq!(field(&f, "inbound.username")["visible"], true);
    // saving without an account: the reason, nothing saved
    ipc::send(&mut w, &json!({"cmd": "edit_save", "id": "a1", "values": {"inbound.auth_enabled": true}})).unwrap();
    let e = expect(&rx, 5, |v| v["ev"] == "form_errors").expect("errors");
    assert!(e["errors"][0].as_str().unwrap().contains("username"), "{e}");
    // a port that is none: said, not another port saved in its place
    ipc::send(
        &mut w,
        &json!({"cmd": "edit_save", "id": "a1", "values": {"inbound.auth_enabled": false, "inbound.port": "70000"}}),
    )
    .unwrap();
    let e = expect(&rx, 5, |v| v["ev"] == "form_errors").expect("errors");
    assert!(e["errors"][0].as_str().unwrap().contains("65535"), "{e}");
    // a new port: saved, the running card restarts on it
    let until = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", p1)).is_err() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    ipc::send(&mut w, &json!({"cmd": "edit_save", "id": "a1", "values": {"inbound.auth_enabled": false, "inbound.port": p2.to_string(), "name": " renamed "}})).unwrap();
    expect(&rx, 10, |v| v["ev"] == "form_saved").expect("saved");
    let f: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(f["graph"]["inbounds"][0]["inbound"]["port"], p2);
    assert_eq!(f["graph"]["inbounds"][0]["name"], "renamed");
    assert_eq!(f["graph"]["inbounds"][0]["target"], "r");
    let until = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", p2)).is_err() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(TcpStream::connect(("127.0.0.1", p2)).is_ok() && TcpStream::connect(("127.0.0.1", p1)).is_err());

    // a router rule: a bad port is refused, a good condition saved
    ipc::send(&mut w, &json!({"cmd": "edit_open", "id": "r"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    ipc::send(&mut w, &json!({"cmd": "edit_save", "id": "r", "values": {"rules.0.match.port": "443, 99999"}})).unwrap();
    let e = expect(&rx, 5, |v| v["ev"] == "form_errors").expect("errors");
    assert!(e["errors"].to_string().contains("99999"), "{e}");
    // (the bad port is still in the draft: corrected with the new values)
    ipc::send(
        &mut w,
        &json!({"cmd": "edit_action", "id": "r", "action": "rule.add.0",
        "values": {"rules.0.match.port": "", "rules.0.match.geoip": "kr, jp", "rules.0.match.domain_suffix": ""}}),
    )
    .unwrap();
    let f = expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    assert!(f["fields"].as_array().unwrap().iter().any(|x| x["key"] == "rules.1.target"));
    ipc::send(&mut w, &json!({"cmd": "edit_save", "id": "r", "values": {"rules.1.match.domain_keyword": "ads", "rules.1.target": "d"}})).unwrap();
    let r = expect(&rx, 10, |v| v["ev"] == "form_saved" || v["ev"] == "form_errors").expect("answer");
    assert_eq!(r["ev"], "form_saved", "{r}");
    let f: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(f["graph"]["routers"][0]["rules"][0]["match"], json!({"geoip": ["kr", "jp"]}));
    assert_eq!(f["graph"]["routers"][0]["rules"][1]["match"], json!({"domain_keyword": ["ads"]}));
    assert_eq!(f["graph"]["routers"][0]["rules"][1]["target"], "d");

    // the card becomes a WireGuard server: a key is there, devices get addresses and configs
    ipc::send(&mut w, &json!({"cmd": "edit_open", "id": "a1"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    ipc::send(&mut w, &json!({"cmd": "edit_preview", "id": "a1", "values": {"inbound.type": "wireguard"}})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    ipc::send(&mut w, &json!({"cmd": "edit_action", "id": "a1", "action": "gen.inbound.wg_private_key", "values": {}}))
        .unwrap();
    expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    ipc::send(
        &mut w,
        &json!({"cmd": "edit_action", "id": "a1", "action": "wgdev.add", "values": {"wg_new_name": "phone"}}),
    )
    .unwrap();
    let f = expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    assert_eq!(field(&f, "wgdev.0")["value"], "10.66.0.2/32");
    ipc::send(&mut w, &json!({"cmd": "edit_action", "id": "a1", "action": "wgdev.conf.0", "values": {}})).unwrap();
    let t = expect(&rx, 5, |v| v["ev"] == "show_text").expect("config");
    assert!(t["text"].as_str().unwrap().contains("Address = 10.66.0.2/32"));
    expect(&rx, 5, |v| v["ev"] == "form").expect("form after the config");
    ipc::send(&mut w, &json!({"cmd": "edit_close"})).unwrap();

    // an outbound: the type decides the fields; a VLESS block needs a UUID
    ipc::send(&mut w, &json!({"cmd": "edit_open", "id": "d"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    ipc::send(&mut w, &json!({"cmd": "edit_preview", "id": "d", "values": {"outbound.type": "vless"}})).unwrap();
    let f = expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    assert_eq!(field(&f, "outbound.uuid")["visible"], true);
    assert_eq!(field(&f, "outbound.bind")["visible"], false);
    ipc::send(&mut w, &json!({"cmd": "edit_save", "id": "d", "values": {"outbound.type": "vless", "outbound.host": "h", "outbound.port": "443"}})).unwrap();
    let e = expect(&rx, 5, |v| v["ev"] == "form_errors").expect("errors");
    assert!(e["errors"].to_string().contains("UUID"), "{e}");
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// one HTTP response on a local port (a subscription server); returns the URL
fn serve_once(body: String) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}/sub", l.local_addr().unwrap().port());
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        if let Ok((mut s, _)) = l.accept() {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    url
}

/// a TLS server for one handshake, with a self-signed certificate for `name`; returns its port
fn tls_once(name: &str) -> u16 {
    use std::sync::Arc;
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let cert = rcgen::CertificateParams::new(vec![name.to_string()]).unwrap().self_signed(&key).unwrap();
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()))
        .unwrap();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let cfg = Arc::new(cfg);
    std::thread::spawn(move || {
        if let Ok((mut s, _)) = l.accept() {
            let mut c = rustls::ServerConnection::new(cfg).unwrap();
            while c.is_handshaking() && c.complete_io(&mut s).is_ok() {}
        }
    });
    port
}

#[test]
fn share_links_and_subscriptions() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-links-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({
        "version": 3,
        "graph": {
            "inbounds": [],
            "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}},
                          {"id": "s", "name": "Sub", "outbound": {"type": "subscription"}}],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let field =
        |form: &Value, key: &str| form["fields"].as_array().unwrap().iter().find(|f| f["key"] == key).cloned().unwrap();

    // a share link fills the outbound and, over a type name, the block's name
    ipc::send(&mut w, &json!({"cmd": "edit_open", "id": "o"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    ipc::send(
        &mut w,
        &json!({"cmd": "edit_action", "id": "o", "action": "link.paste", "values": {"clipboard": "not a link"}}),
    )
    .unwrap();
    let n = expect(&rx, 5, |v| v["ev"] == "notice").expect("notice");
    assert_eq!(n["ok"], false);
    let link = "trojan://secret@example.com:8443?sni=a.example.com&type=ws&path=%2Fws#My%20Trojan";
    ipc::send(&mut w, &json!({"cmd": "edit_action", "id": "o", "action": "link.paste", "values": {"clipboard": link}}))
        .unwrap();
    let n = expect(&rx, 5, |v| v["ev"] == "notice").expect("notice");
    assert_eq!((n["ok"].as_bool(), n["text"].as_str()), (Some(true), Some("My Trojan")));
    let f = expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    assert_eq!(field(&f, "outbound.type")["value"], "trojan");
    assert_eq!(field(&f, "outbound.transport_path")["value"], "/ws");
    assert_eq!(field(&f, "name")["value"], "My Trojan");
    ipc::send(&mut w, &json!({"cmd": "edit_save", "id": "o", "values": {}})).unwrap();
    expect(&rx, 10, |v| v["ev"] == "form_saved").expect("saved");
    assert_eq!(saved(&path)["graph"]["outbounds"][0]["outbound"]["sni"], "a.example.com");

    // "Detect from server": the name in the server's certificate becomes the SNI
    let tls = tls_once("proxy.example.net");
    ipc::send(&mut w, &json!({"cmd": "edit_open", "id": "o"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    ipc::send(&mut w, &json!({"cmd": "edit_action", "id": "o", "action": "sni.detect",
                              "values": {"outbound.host": "127.0.0.1", "outbound.port": tls.to_string(), "outbound.sni": ""}})).unwrap();
    let n = expect(&rx, 15, |v| v["ev"] == "notice").expect("notice");
    assert_eq!(n["ok"], true, "{n}");
    assert!(n["text"].as_str().unwrap().contains("proxy.example.net"), "{n}");
    let f = expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    assert_eq!(field(&f, "outbound.sni")["value"], "proxy.example.net");
    ipc::send(&mut w, &json!({"cmd": "edit_close"})).unwrap();

    // "Update now": the button is busy until the list arrives, then the servers are in the draft
    use base64::Engine;
    let list = "trojan://pw@a.com:443#A\nvless://u@b.com:1?type=kcp#bad\nss://YWVzLTI1Ni1nY206cGFzcw@1.2.3.4:8388#C\n";
    let url = serve_once(base64::engine::general_purpose::STANDARD.encode(list));
    ipc::send(&mut w, &json!({"cmd": "edit_open", "id": "s"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    ipc::send(
        &mut w,
        &json!({"cmd": "edit_action", "id": "s", "action": "sub.update", "values": {"outbound.sub_url": url}}),
    )
    .unwrap();
    let f = expect(&rx, 5, |v| v["ev"] == "form").expect("busy form");
    assert_eq!(field(&f, "sub.update")["busy"], true);
    let n = expect(&rx, 25, |v| v["ev"] == "notice").expect("notice");
    assert_eq!(n["ok"], true, "{n}");
    assert!(n["text"].as_str().unwrap().contains('2') && n["text"].as_str().unwrap().contains('1'), "{n}");
    let f = expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    assert!(field(&f, "sub.update").get("busy").is_none());
    assert!(field(&f, "outbound.sub_url")["desc"].as_str().unwrap().starts_with('2'));
    ipc::send(&mut w, &json!({"cmd": "edit_save", "id": "s", "values": {}})).unwrap();
    expect(&rx, 10, |v| v["ev"] == "form_saved").expect("saved");
    // (the servers are saved sealed, like passwords)
    let g = routedock_core::config::load_from(&path).unwrap().graph;
    let servers: Value = serde_json::from_str(g["outbounds"][1]["outbound"]["sub_servers"].as_str().unwrap()).unwrap();
    assert_eq!(servers.as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect::<Vec<_>>(), ["A", "C"]);
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn connection_check_and_port_check() {
    let _serial = serial();
    let Some(exe) = singbox() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let home = std::env::temp_dir().join(format!("routedock-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let busy = TcpListener::bind("127.0.0.1:0").unwrap();
    let busy_port = busy.local_addr().unwrap().port();
    let dead = free_port();
    let settings = json!({
        "version": 3,
        "global": {"singbox_path": exe.display().to_string()},
        "graph": {
            "inbounds": [{"id": "a1", "name": "card", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": busy_port}, "target": "u"}],
            "outbounds": [{"id": "u", "name": "Up", "outbound": {"type": "socks5", "host": "127.0.0.1", "port": dead}},
                          {"id": "b", "name": "Nothing", "outbound": {"type": "block"}}],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let field =
        |form: &Value, key: &str| form["fields"].as_array().unwrap().iter().find(|f| f["key"] == key).cloned().unwrap();

    // the card's port is taken by another program
    ipc::send(&mut w, &json!({"cmd": "edit_open", "id": "a1"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    ipc::send(&mut w, &json!({"cmd": "edit_action", "id": "a1", "action": "port.check", "values": {}})).unwrap();
    let n = expect(&rx, 5, |v| v["ev"] == "notice").expect("notice");
    assert_eq!(n["ok"], false, "{n}");
    expect(&rx, 5, |v| v["ev"] == "form").expect("form after the port check");
    // the check: the upstream does not answer, and the inbound port is reported too
    ipc::send(&mut w, &json!({"cmd": "edit_action", "id": "a1", "action": "probe", "values": {}})).unwrap();
    let f = expect(&rx, 5, |v| v["ev"] == "form").expect("busy form");
    assert_eq!(field(&f, "probe")["busy"], true);
    let n = expect(&rx, 40, |v| v["ev"] == "notice").expect("notice");
    assert_eq!(n["ok"], false, "{n}");
    let f = expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    let probe = field(&f, "probe");
    assert_eq!(probe["tone"], 2);
    let text = probe["desc"].as_str().unwrap();
    assert!(text.contains(&busy_port.to_string()) && text.lines().count() >= 2, "{text}");
    drop(busy);

    // a Block outbound: nothing to check
    ipc::send(&mut w, &json!({"cmd": "edit_open", "id": "b"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    ipc::send(&mut w, &json!({"cmd": "edit_action", "id": "b", "action": "probe", "values": {}})).unwrap();
    let f = expect(&rx, 5, |v| v["ev"] == "form").expect("form");
    assert!(field(&f, "probe")["desc"].as_str().unwrap().contains("Block"));
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn undo_rename_duplicate_and_notices() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-undo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let port = free_port();
    // the card cannot start (no sing-box there): with no window open, the tray says so
    let settings = json!({
        "version": 3,
        "global": {"log_to_file": true, "singbox_path": home.join("missing.exe").display().to_string()},
        "graph": {
            // a plain-text password: saved sealed while loading, which is not an undo step
            "inbounds": [{"id": "c1", "name": "card", "autostart": true, "inbound": {"type": "socks5", "host": "127.0.0.1", "port": port, "auth_enabled": true, "username": "u", "password": "pw"}, "target": "d"}],
            "outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}}],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let tray: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let notify: controller::Notify = {
        let tray = tray.clone();
        std::sync::Arc::new(move |m: &str| tray.lock().unwrap().push(m.to_string()))
    };
    let h = controller::spawn_with(path.clone(), controller::Hooks { notify, ..Default::default() }).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !tray.lock().unwrap().iter().any(|m| m.starts_with("'card' failed to start: ")) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        tray.lock().unwrap().iter().any(|m| m.starts_with("'card' failed to start: ")),
        "{:?}",
        tray.lock().unwrap()
    );

    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    assert_eq!((hello["undo"].clone(), hello["redo"].clone()), (json!(false), json!(false)));
    let names = |p: &std::path::Path| -> Vec<String> {
        let g = saved(p)["graph"].clone();
        ["inbounds", "outbounds"]
            .iter()
            .flat_map(|k| g[*k].as_array().cloned().unwrap_or_default())
            .map(|n| n["name"].as_str().unwrap().to_string())
            .collect()
    };

    // rename: a settings change, shown in the open window (not the tray) and saved; one undo step
    let before = tray.lock().unwrap().len();
    ipc::send(&mut w, &json!({"cmd": "rename", "key": "d", "name": "  Exit  "})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "info" && v["message"] == "Saved card 'Exit'").is_some());
    assert!(expect(&rx, 5, |v| v["ev"] == "undo" && v["undo"] == true && v["redo"] == false).is_some());
    assert_eq!(names(&path), ["card", "Exit"]);
    assert_eq!(tray.lock().unwrap().len(), before);
    // the same name again: nothing changes, the window gets the canvas back
    ipc::send(&mut w, &json!({"cmd": "rename", "key": "d", "name": "Exit"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "graph").is_some());

    // duplicate two blocks in one message: one step
    ipc::send(&mut w, &json!({"cmd": "duplicate", "keys": ["c1", "d"]})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "graph" && v["cards"].as_array().unwrap().len() == 2).is_some());
    assert_eq!(names(&path), ["card", "card copy", "Exit", "Exit copy"]);
    let copy = saved(&path)["graph"]["inbounds"][1].clone();
    assert_eq!(
        (copy["inbound"]["port"].clone(), copy["autostart"].clone(), copy["target"].clone()),
        (json!(port + 1), json!(false), Value::Null)
    );

    // undo twice, redo once
    ipc::send(&mut w, &json!({"cmd": "undo"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "info" && v["message"] == "Undone").is_some());
    assert!(expect(&rx, 5, |v| v["ev"] == "undo" && v["undo"] == true && v["redo"] == true).is_some());
    assert_eq!(names(&path), ["card", "Exit"]);
    ipc::send(&mut w, &json!({"cmd": "undo"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "undo" && v["undo"] == false && v["redo"] == true).is_some());
    assert_eq!(names(&path), ["card", "Direct"]);
    ipc::send(&mut w, &json!({"cmd": "redo"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "info" && v["message"] == "Redone").is_some());
    assert!(expect(&rx, 5, |v| v["ev"] == "undo" && v["undo"] == true && v["redo"] == true).is_some());
    assert_eq!(names(&path), ["card", "Exit"]);
    // a new change drops what could be redone
    ipc::send(&mut w, &json!({"cmd": "delete", "keys": [], "links": [{"from": "c1", "out": 0, "to": "d", "in": 0}]}))
        .unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "undo" && v["undo"] == true && v["redo"] == false).is_some());
    assert_eq!(saved(&path)["graph"]["inbounds"][0]["target"], Value::Null);

    // "Save the log to a file": the settings changes are in it, one line each
    h.quit(Duration::from_secs(10));
    let text = std::fs::read_to_string(home.join("logs").join("routedock.log")).unwrap();
    assert!(text.lines().any(|l| l.ends_with("] SET   Saved card 'Exit'")), "{text}");
    assert!(text.lines().any(|l| l.ends_with("] SET   Undone")), "{text}");
    let _ = std::fs::remove_dir_all(&home);
}

/// Undo and redo across a profile switch bring back which profile the board is, so the next switch saves it into
/// its own file and never over another profile's.
#[test]
fn undo_restores_the_profile_of_the_board() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-undo-profile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({
        "version": 3,
        "global": {},
        "graph": {"outbounds": [{"id": "d", "name": "First", "outbound": {"type": "direct"}}]},
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    assert!(expect(&rx, 5, |v| v["ev"] == "hello").is_some());
    let dir = routedock_core::profiles::dir_of(&path);
    // the block's name in a profile's file, and (the board's block, the current profile) as saved
    let kept = |name: &str| routedock_core::profiles::load(&dir, name).map(|g| g["outbounds"][0]["name"].clone());
    let now = || {
        let c = saved(&path);
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        (s(&c["graph"]["outbounds"][0]["name"]), s(&c["global"]["profile"]))
    };
    let at = |board: &str, profile: &str| (board.to_string(), profile.to_string());
    // a command, waited for by the message it ends with; the current profile the windows were told of, if any
    let mut look = routedock_core::net::clone_stream(&w).unwrap();
    let mut run = |cmd: Value| -> Option<String> {
        let (last, message) = match cmd["cmd"].as_str().unwrap() {
            // (an undo sends its "undo" event twice: the message comes once, when it is done)
            "undo" => ("info", json!("Undone")),
            "redo" => ("info", json!("Redone")),
            "rename" => ("undo", Value::Null),
            "file_apply" => ("notice", Value::Null),
            _ => ("profiles", Value::Null),
        };
        ipc::send(&mut w, &cmd).unwrap();
        let told = std::cell::RefCell::new(None);
        let end = expect(&rx, 5, |v| {
            if v["ev"] == "profiles" {
                *told.borrow_mut() = v["profiles"]["current"].as_str().map(String::from);
            }
            v["ev"] == last && (message.is_null() || v["message"] == message)
        });
        assert!(end.is_some(), "no answer to {cmd}");
        told.into_inner()
    };
    let save = |name: &str| json!({"cmd": "profile_save", "name": name});
    let load = |name: &str| json!({"cmd": "profile_load", "name": name});
    let rename = |name: &str| json!({"cmd": "rename", "key": "d", "name": name});
    let undo = || json!({"cmd": "undo"});
    let redo = || json!({"cmd": "redo"});

    // A holds "First", B holds "Second"
    run(save("A"));
    run(rename("Second"));
    run(save("B"));
    // an ordinary step leaves the current profile alone (B was saved after it), and says nothing of profiles
    assert_eq!(run(undo()), None);
    assert_eq!(now(), at("First", "B"));
    assert_eq!(run(redo()), None);
    assert_eq!(now(), at("Second", "B"));

    // the reported loss: on A, load B, undo, load A
    run(load("A"));
    run(load("B"));
    assert_eq!(run(undo()), Some("A".into()));
    assert_eq!(now(), at("First", "A"));
    run(load("A"));
    assert_eq!((kept("A"), kept("B")), (Some(json!("First")), Some(json!("Second"))));
    // redo the other way: the board is B's again, and leaving it does not write it over A
    assert_eq!(run(redo()), Some("B".into()));
    assert_eq!(now(), at("Second", "B"));
    run(load("A"));
    assert_eq!((kept("A"), kept("B")), (Some(json!("First")), Some(json!("Second"))));

    // saved under a new name after the switch: undo goes back to A, redo to the new name
    run(load("B"));
    run(save("C"));
    assert_eq!(run(undo()), Some("A".into()));
    assert_eq!(run(redo()), Some("C".into()));
    assert_eq!(now(), at("Second", "C"));

    // two profiles with the same board: the switch alone is a step, or undo would take back a change made on the
    // one it left and the next switch write that over this one
    run(load("B"));
    assert_eq!(now(), at("Second", "B"));
    assert_eq!(run(undo()), Some("C".into()));
    assert_eq!(now(), at("Second", "C"));

    // a backup brings its own current profile: undone, the board is C's again
    let backup = home.join("backup.json");
    let mut b = settings.clone();
    b["global"]["profile"] = json!("A");
    std::fs::write(&backup, b.to_string()).unwrap();
    ipc::send(&mut look, &json!({"cmd": "file_look", "path": backup.display().to_string()})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "file" && v["stage"] == "ready").is_some());
    assert_eq!(run(json!({"cmd": "file_apply", "how": "replace"})), Some("A".into()));
    assert_eq!(now(), at("First", "A"));
    assert_eq!(run(undo()), Some("C".into()));
    assert_eq!(now(), at("Second", "C"));

    // A deleted since: its board comes back without a name, even when another board took the name meanwhile
    run(json!({"cmd": "profile_delete", "name": "A"}));
    run(save("A"));
    assert_eq!(run(undo()), Some("".into()));
    assert_eq!(now(), at("First", ""));
    run(load("B"));
    assert_eq!((kept("A"), kept("B")), (Some(json!("Second")), Some(json!("Second"))));

    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn settings_page_and_latency() {
    let _serial = serial();
    let Some(exe) = singbox() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let home = std::env::temp_dir().join(format!("routedock-settings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({
        "version": 3,
        "global": {"singbox_path": exe.display().to_string()},
        "graph": {
            "outbounds": [
                {"id": "d", "name": "Direct", "outbound": {"type": "direct"}},
                {"id": "x", "name": "Refuse", "outbound": {"type": "block"}},
                {"id": "s", "name": "Dead", "outbound": {"type": "socks5", "host": "127.0.0.1", "port": free_port()}},
            ],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let st = &hello["settings"];
    assert_eq!(st["values"]["allowed_domains"], "*");
    assert_eq!(st["values"]["ui_scale"], 1);
    assert_eq!(st["languages"][1], "한국어");
    assert!(st["engine"].as_str().unwrap().starts_with("sing-box "), "{}", st["engine"]);

    // latency: every outbound block but Block, "…" while measuring, then a time or ✕
    ipc::send(&mut w, &json!({"cmd": "latency", "keys": []})).unwrap();
    let busy = expect(&rx, 5, |v| v["ev"] == "latency" && !v["latency"]["progress"].as_str().unwrap().is_empty())
        .expect("busy");
    assert_eq!(busy["latency"]["badges"]["d"][0], "…");
    assert_eq!(busy["latency"]["badges"]["s"][0], "…");
    assert!(busy["latency"]["badges"].get("x").is_none());
    // (a warning when some did not respond, as Python's bar)
    let done = expect(&rx, 60, |v| {
        (v["ev"] == "info" || v["ev"] == "warn") && v["message"].as_str().unwrap().contains("not responding")
    })
    .expect("finished");
    assert_eq!(done["ev"], "warn", "the SOCKS5 block has no server: one did not respond");
    eprintln!("{}", done["message"]);
    let last = expect(&rx, 5, |v| v["ev"] == "latency").expect("badges");
    assert_eq!(last["latency"]["progress"], "");
    assert_eq!(last["latency"]["badges"]["s"], json!(["✕", 3]));
    let d = last["latency"]["badges"]["d"][0].as_str().unwrap().to_string();
    eprintln!("Direct: {d}");
    assert!(d.ends_with(" ms") || d == "✕");
    // the block changed: its result is no longer shown
    ipc::send(&mut w, &json!({"cmd": "edit_open", "id": "s"})).unwrap();
    ipc::send(&mut w, &json!({"cmd": "edit_save", "id": "s", "values": {"outbound.port": "1"}})).unwrap();
    let after = expect(&rx, 5, |v| v["ev"] == "latency").expect("after");
    assert_eq!(after["latency"]["badges"]["d"], last["latency"]["badges"]["d"]);
    assert!(after["latency"]["badges"].get("s").is_none(), "{after}");
    // refused: no allowed domain, a DNS server that is not one
    let mut vals = st["values"].clone();
    vals["allowed_domains"] = json!(" ; ");
    ipc::send(&mut w, &json!({"cmd": "settings_save", "values": vals})).unwrap();
    assert!(
        expect(&rx, 5, |v| v["ev"] == "error" && v["message"].as_str().unwrap().starts_with("Allowed domains: "))
            .is_some()
    );
    vals["allowed_domains"] = json!("a.com; *.b.com ,");
    vals["dns_server"] = json!("ftp://x");
    ipc::send(&mut w, &json!({"cmd": "settings_save", "values": vals})).unwrap();
    assert!(
        expect(&rx, 5, |v| v["ev"] == "error" && v["message"].as_str().unwrap().starts_with("DNS server: ")).is_some()
    );

    // saved: Korean, a bigger window, quit with X
    vals["dns_server"] = json!(" 1.1.1.1 ,tls://dns.google");
    vals["language"] = json!(1);
    vals["ui_scale"] = json!(3);
    vals["close_exits"] = json!(true);
    vals["timeout"] = json!(300);
    ipc::send(&mut w, &json!({"cmd": "settings_save", "values": vals})).unwrap();
    assert!(
        expect(&rx, 5, |v| v["ev"] == "info" && v["message"] == "Settings saved (applies after restart: App scale)")
            .is_some()
    );
    assert!(expect(&rx, 5, |v| v["ev"] == "language" && v["language"] == "ko").is_some());
    // (not the one the network check sends)
    let s2 =
        expect(&rx, 5, |v| v["ev"] == "settings" && v["settings"]["values"]["allowed_domains"] == "a.com, *.b.com")
            .expect("settings");
    assert_eq!(s2["settings"]["values"]["allowed_domains"], "a.com, *.b.com");
    assert_eq!(s2["settings"]["values"]["dns_server"], "1.1.1.1, tls://dns.google");
    assert_eq!(s2["settings"]["themes"][0], "기기 설정");
    let g = saved(&path)["global"].clone();
    assert_eq!(
        (
            g["language"].clone(),
            g["ui_scale"].clone(),
            g["close_exits"].clone(),
            g["timeout"].clone(),
            g["dns_server"].clone()
        ),
        (json!("ko"), json!(125), json!(true), json!(300), json!("1.1.1.1"))
    );
    assert_eq!(saved(&path)["global"]["dns_extra"], json!(["tls://dns.google"]));
    assert_eq!(h.setting("ui_scale"), json!(125));

    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn statistics_and_connection_test() {
    let _serial = serial();
    let Some(exe) = singbox() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let home = std::env::temp_dir().join(format!("routedock-conn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let port = free_port();
    let settings = json!({
        "version": 3,
        "global": {"singbox_path": exe.display().to_string()},
        "graph": {
            "inbounds": [{"id": "c", "name": "card", "autostart": true, "inbound": {"type": "http", "host": "127.0.0.1", "port": port}, "target": "d"}],
            "outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}}],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    const BUILT_IN: usize = routedock_core::probe::TEST_SITES.len();
    assert_eq!(hello["conn"]["sites"].as_array().unwrap().len(), BUILT_IN);
    assert_eq!(hello["conn"]["sites"][0], json!(["Global", "Google", "www.google.com", false]));
    assert_eq!(hello["history"]["meta"]["exits"][0], json!(["d", "Direct", ""]));

    // sites: refused, added, already there, removed
    ipc::send(&mut w, &json!({"cmd": "test_site_add", "text": "localhost"})).unwrap();
    assert!(
        expect(&rx, 5, |v| v["ev"] == "error" && v["message"].as_str().unwrap().starts_with("Cannot add: ")).is_some()
    );
    ipc::send(&mut w, &json!({"cmd": "test_site_add", "text": "https://Example.COM/x"})).unwrap();
    let sites = expect(&rx, 5, |v| v["ev"] == "conn_sites").expect("sites");
    assert_eq!(sites["conn"]["sites"][BUILT_IN], json!(["Added", "example.com", "example.com", true]));
    assert_eq!(saved(&path)["global"]["test_sites"], json!(["example.com"]));
    ipc::send(&mut w, &json!({"cmd": "test_site_add", "text": "www.google.com"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "info" && v["message"] == "Already in the list: www.google.com").is_some());
    ipc::send(&mut w, &json!({"cmd": "test_site_remove", "host": "example.com"})).unwrap();
    let sites = expect(&rx, 5, |v| v["ev"] == "conn_sites").expect("sites");
    assert_eq!(sites["conn"]["sites"].as_array().unwrap().len(), BUILT_IN);

    // the card runs: each second a point with every card, the total and the exit blocks
    let until = Instant::now() + Duration::from_secs(10);
    while !h.cards().iter().any(|c| c.state == routedock_core::manager::State::Running) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    let st = expect(&rx, 5, |v| v["ev"] == "stats").expect("stats");
    assert!(st["point"]["cards"]["c"].is_array() && st["point"]["cards"][""].is_array(), "{st}");
    assert!(st["stats"][""]["tcp"].is_number());

    // the connection test through the card: every site answers or fails, then the summary
    ipc::send(&mut w, &json!({"cmd": "conn_test", "id": "c"})).unwrap();
    let start = expect(&rx, 10, |v| v["ev"] == "conn_start").expect("start");
    assert_eq!(start["total"], BUILT_IN);
    let mut rows = std::collections::HashSet::new();
    let done = loop {
        let v = expect(&rx, 60, |v| v["ev"] == "conn_result" || v["ev"] == "conn_done").expect("results");
        if v["ev"] == "conn_done" {
            break v;
        }
        rows.insert(v["row"].as_u64().unwrap());
    };
    assert_eq!(rows.len(), BUILT_IN);
    assert_eq!(done["error"], "");
    eprintln!("{}", done["summary"]);
    assert!(done["summary"].as_str().unwrap().starts_with("Succeeded "));
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// The guard (the real app started with `--pc-guard`) puts the PC's own proxy back when the copy that set it ends
/// without doing it: its pipe breaks. A copy that quit cleanly (the marker gone) is left alone.
#[cfg(windows)]
#[test]
fn pc_guard_puts_the_proxy_back_when_its_copy_ends() {
    use routedock_core::{pcguard, platform};
    let _serial = serial();
    pcguard::set_exe(PathBuf::from(env!("CARGO_BIN_EXE_routedock")));
    let home = std::env::temp_dir().join(format!("routedock-pcguard-ipc-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let marker = home.join(pcguard::FILE);
    let values = |enable: u64, server: &str| {
        let mut m = serde_json::Map::new();
        m.insert("ProxyEnable".into(), json!(enable));
        m.insert("ProxyServer".into(), json!(server));
        m
    };
    let own = Value::Object(values(0, "old.example:3128"));
    let wait_for = |server: &str| {
        let until = Instant::now() + Duration::from_secs(10);
        while platform::get_system_proxy().unwrap()["ProxyServer"] != json!(server) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        platform::get_system_proxy().unwrap()
    };

    // the copy ends without putting it back: the guard does
    platform::set_system_proxy(&values(1, "127.0.0.1:18080")).unwrap();
    pcguard::arm(&marker, std::process::id(), "127.0.0.1:18080", &own).unwrap();
    let guard = pcguard::spawn(&marker).unwrap().expect("the guard starts");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(platform::get_system_proxy().unwrap()["ProxyServer"], json!("127.0.0.1:18080"), "only once it ends");
    drop(guard);
    let now = wait_for("old.example:3128");
    assert_eq!((now["ProxyEnable"].clone(), now["ProxyServer"].clone()), (json!(0), json!("old.example:3128")));
    let until = Instant::now() + Duration::from_secs(5);
    while marker.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!marker.exists());

    // a clean quit: put back by the copy itself (the marker gone), the guard ends and changes nothing
    platform::set_system_proxy(&values(1, "127.0.0.1:18080")).unwrap();
    pcguard::arm(&marker, std::process::id(), "127.0.0.1:18080", &own).unwrap();
    let guard = pcguard::spawn(&marker).unwrap().expect("the guard starts");
    pcguard::disarm(&marker);
    platform::set_system_proxy(&values(1, "user.example:8080")).unwrap();
    let started = Instant::now();
    guard.finish(Duration::from_secs(5));
    assert!(started.elapsed() < Duration::from_secs(4), "the guard ended when let go");
    assert_eq!(platform::get_system_proxy().unwrap()["ProxyServer"], json!("user.example:8080"));

    let _ = std::fs::remove_dir_all(&home);
}

#[cfg(windows)]
#[test]
fn pc_block_and_start_at_login() {
    use routedock_core::platform;
    let _serial = serial();
    let Some(exe) = singbox() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let home = std::env::temp_dir().join(format!("routedock-pc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let port = free_port();
    // the PC's own settings before RouteDock
    let mut before = serde_json::Map::new();
    before.insert("ProxyEnable".into(), json!(0));
    before.insert("ProxyServer".into(), json!("old.example:3128"));
    platform::set_system_proxy(&before).unwrap();
    let settings = json!({
        "version": 3,
        "global": {"singbox_path": exe.display().to_string()},
        "graph": {
            "inbounds": [
                {"id": "h", "name": "web", "autostart": true, "inbound": {"type": "http", "host": "127.0.0.1", "port": port}, "target": "d"},
                {"id": "s", "name": "socks", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": free_port()}, "target": "d"},
            ],
            "outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}}],
            "pc": {"inbound": "h"},
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    // (the guard runs as the real app)
    routedock_core::pcguard::set_exe(PathBuf::from(env!("CARGO_BIN_EXE_routedock")));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");

    // the card runs: the system proxy is ours, the PC's own values kept as the backup
    let server = format!("127.0.0.1:{port}");
    let until = Instant::now() + Duration::from_secs(10);
    while platform::get_system_proxy().unwrap()["ProxyServer"] != json!(server) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    let now = platform::get_system_proxy().unwrap();
    assert_eq!((now["ProxyEnable"].clone(), now["ProxyServer"].clone()), (json!(1), json!(server)));
    assert_eq!(now["ProxyOverride"], json!("localhost;127.*;<local>"));
    // (the file is saved just after the registry changes)
    let until = Instant::now() + Duration::from_secs(5);
    while saved(&path)["graph"]["pc"]["applied"] != json!(true) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let pc = saved(&path)["graph"]["pc"].clone();
    assert_eq!((pc["applied"].clone(), pc["backup"]["ProxyServer"].clone()), (json!(true), json!("old.example:3128")));
    assert_eq!(h.pc_card().as_deref(), Some("web"));
    // ... and watched: the marker names this process and the server set
    let marker = home.join(routedock_core::pcguard::FILE);
    let m: Value = serde_json::from_str(&std::fs::read_to_string(&marker).expect("the guard's marker")).unwrap();
    assert_eq!((m["pid"].as_u64(), m["server"].clone()), (Some(std::process::id() as u64), json!(server)));
    assert_eq!(m["backup"]["ProxyServer"], json!("old.example:3128"));

    // the card stops: the PC's own settings come back
    ipc::send(&mut w, &json!({"cmd": "stop", "id": "h"})).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while platform::get_system_proxy().unwrap()["ProxyServer"] != json!("old.example:3128") && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(platform::get_system_proxy().unwrap()["ProxyEnable"], json!(0));
    let until = Instant::now() + Duration::from_secs(5);
    while saved(&path)["graph"]["pc"]["applied"] != json!(false) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(saved(&path)["graph"]["pc"]["applied"], json!(false));
    assert!(!marker.exists(), "put back: nothing left for the guard");

    // a SOCKS5 card cannot be the system proxy: said so
    ipc::send(&mut w, &json!({"cmd": "connect", "from": "pc", "out": 0, "to": "s", "in": 0})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "error" && v["message"].as_str().unwrap().contains("HTTP")).is_some());
    // "turn off": disconnected and the proxy off
    ipc::send(&mut w, &json!({"cmd": "pc_off"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "log" && v["entries"][0]["message"] == "System proxy turned off").is_some());
    assert!(expect(&rx, 5, |v| v["ev"] == "graph").is_some());
    assert_eq!(saved(&path)["graph"]["pc"]["inbound"], Value::Null);

    // start at login: on, hidden, off (the test Run key)
    ipc::send(&mut w, &json!({"cmd": "startup", "on": true})).unwrap();
    let st = expect(&rx, 5, |v| v["ev"] == "settings" && v["settings"]["startup"]["registered"] == true)
        .expect("registered");
    assert_eq!(st["settings"]["startup"], json!({"registered": true, "window": false, "hidden": false}));
    let me = std::env::current_exe().unwrap();
    assert_eq!(platform::startup_command(), Some(format!("\"{}\" --background", me.display())));
    ipc::send(&mut w, &json!({"cmd": "startup_window", "on": true})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "settings" && v["settings"]["startup"]["window"] == true).is_some());
    assert!(platform::startup_command().unwrap().ends_with(" --foreground"));
    ipc::send(&mut w, &json!({"cmd": "startup_hidden", "on": true})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "settings" && v["settings"]["startup"]["hidden"] == true).is_some());
    assert!(platform::startup_command().unwrap().ends_with(" --foreground --hidden"));
    ipc::send(&mut w, &json!({"cmd": "startup", "on": false})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "settings" && v["settings"]["startup"]["registered"] == false).is_some());
    assert_eq!(platform::startup_command(), None);

    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
    unsafe {
        let w: Vec<u16> = r"Software\RouteDockTest".encode_utf16().chain(Some(0)).collect();
        windows_sys::Win32::System::Registry::RegDeleteTreeW(
            windows_sys::Win32::System::Registry::HKEY_CURRENT_USER,
            w.as_ptr(),
        );
    }
}

#[test]
fn tray_switches_and_group_members() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-quick-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({
        "version": 3,
        "graph": {
            "inbounds": [{"id": "c", "name": "card", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": free_port()}, "target": "k"}],
            "routers": [{"id": "k", "name": "Kill", "style": "if", "switch": true, "switch_on": false, "rules": [{"name": "then", "match": {}, "target": "g"}], "default": "d1"}],
            "outbounds": [
                {"id": "d1", "name": "One", "outbound": {"type": "direct"}},
                {"id": "d2", "name": "Two", "outbound": {"type": "direct"}},
                {"id": "g", "name": "Pick", "outbound": {"type": "group", "group_mode": "select"}, "members": ["d1", "d2"]},
            ],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    let (open_tx, open_rx) = channel();
    let open_tx = std::sync::Mutex::new(open_tx);
    let open = std::sync::Arc::new(move |page: u32| {
        let _ = open_tx.lock().unwrap().send(page);
    });
    let h = controller::spawn_with(path.clone(), controller::Hooks { open, ..Default::default() }).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while h.quick().switches.is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let q = h.quick();
    assert_eq!(q.switches, vec![("k".to_string(), "Kill".to_string(), false)]);
    assert_eq!(q.groups.len(), 1);
    assert_eq!((q.groups[0].1.as_str(), q.groups[0].2.len(), q.groups[0].3.as_str()), ("Pick", 2, "d1"));

    // from the tray: the switch on, the other member
    h.tray(json!({"cmd": "set_switch", "id": "k", "on": true}));
    h.tray(json!({"cmd": "select_member", "group": "g", "member": "d2"}));
    // the window's state can come back before the file is written: wait for both
    let on_disk = || {
        std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|v| {
            v["graph"]["routers"][0]["switch_on"] == json!(true)
                && v["graph"]["outbounds"][2]["outbound"]["group_selected"] == json!("d2")
        })
    };
    let until = Instant::now() + Duration::from_secs(5);
    while (h.quick().switches.first().map(|s| s.2) != Some(true) || h.quick().groups[0].3 != "d2" || !on_disk())
        && Instant::now() < until
    {
        std::thread::sleep(Duration::from_millis(50));
    }
    let g = saved(&path)["graph"].clone();
    assert_eq!(g["routers"][0]["switch_on"], json!(true));
    assert_eq!(g["outbounds"][2]["outbound"]["group_selected"], json!("d2"));
    // not a member: nothing changes
    h.tray(json!({"cmd": "select_member", "group": "g", "member": "c"}));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(saved(&path)["graph"]["outbounds"][2]["outbound"]["group_selected"], json!("d2"));

    // the tray's status panel: a small hello with its own state, a change it makes comes back at once, and none
    // of the window's events (canvas, log lines) reach it
    let mut s = TcpStream::connect(("127.0.0.1", h.port)).unwrap();
    ipc::send(&mut s, &json!({"cmd": "hello", "token": h.token, "panel": true})).unwrap();
    let (tx, rx) = channel();
    let r = routedock_core::net::clone_stream(&s).unwrap();
    std::thread::spawn(move || {
        for v in ipc::messages(r) {
            if tx.send(v).is_err() {
                break;
            }
        }
    });
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("panel hello");
    assert!(hello.get("canvas").is_none() && hello.get("logs").is_none(), "{hello}");
    let st = &hello["state"];
    assert_eq!((st["app_on"].clone(), st["total"].clone()), (json!(true), json!(1)));
    assert_eq!(st["switches"], json!([{"id": "k", "name": "Kill", "on": true}]));
    assert_eq!(st["groups"][0]["current"], json!("d2"));
    assert_eq!(st["groups"][0]["members"].as_array().unwrap().len(), 2);
    ipc::send(&mut s, &json!({"cmd": "set_switch", "id": "k", "on": false})).unwrap();
    let after = expect(&rx, 5, |v| v["ev"] == "panel" && v["state"]["switches"][0]["on"] == json!(false));
    assert!(after.is_some(), "the panel's switch did not come back");
    // (a canvas edit makes the window's "graph" event; the panel gets only its own)
    let (mut w, wrx) = connect(&h, &h.token);
    expect(&wrx, 5, |v| v["ev"] == "hello").expect("window hello");
    ipc::send(&mut w, &json!({"cmd": "rename", "id": "d1", "name": "Uno"})).unwrap();
    expect(&wrx, 5, |v| v["ev"] == "graph").expect("graph to the window");
    // (the settings it follows for its colours may come along)
    let other = expect(&rx, 2, |v| !matches!(v["ev"].as_str(), Some("panel" | "settings")));
    assert!(other.is_none(), "the panel got a window event: {other:?}");
    // "Open RouteDock" / "Settings": the tray opens the window on that page
    ipc::send(&mut s, &json!({"cmd": "open_window", "page": 4})).unwrap();
    assert_eq!(open_rx.recv_timeout(Duration::from_secs(5)), Ok(4));
    expect(&wrx, 5, |v| v["ev"] == "go" && v["page"] == json!(4)).expect("an open window turns to the page");
    // the tray's "Logs", and a second start with --logs
    h.open_window(2);
    assert_eq!(open_rx.recv_timeout(Duration::from_secs(5)), Ok(2));
    expect(&wrx, 5, |v| v["ev"] == "go" && v["page"] == json!(2)).expect("the tray turns an open window too");
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn settings_v2_become_a_graph() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-v2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    // two proxies through the same upstream: one shared outbound block
    let up = json!({"type": "socks5", "host": "10.0.0.1", "port": 1080});
    let v2 = json!({"version": 2, "global": {"language": "en"}, "proxies": [
        {"id": "aaaaaaaa", "name": "first", "autostart": false, "inbound": {"type": "socks5", "port": free_port()}, "outbound": up},
        {"id": "bbbbbbbb", "name": "second", "inbound": {"type": "http", "port": free_port()}, "outbound": up},
    ]});
    let path = home.join("config.json");
    std::fs::write(&path, v2.to_string()).unwrap();
    let h = controller::spawn(path.clone()).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while saved(&path)["version"] != json!(3) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let s = saved(&path);
    assert_eq!(s["version"], json!(3));
    let g = &s["graph"];
    assert_eq!(g["inbounds"].as_array().unwrap().len(), 2);
    assert_eq!(g["outbounds"].as_array().unwrap().len(), 1);
    let shared = g["outbounds"][0]["id"].clone();
    assert_eq!(
        (g["inbounds"][0]["id"].clone(), g["inbounds"][0]["target"].clone()),
        (json!("aaaaaaaa"), shared.clone())
    );
    assert_eq!(g["inbounds"][1]["target"], shared);
    // the v2 file kept for an older RouteDock
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(home.join("config.v2.json")).unwrap()).unwrap();
    assert_eq!(kept["version"], json!(2));
    assert_eq!(h.cards().len(), 2);
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn update_check_finds_a_newer_release() {
    // (only debug builds read the release from ROUTEDOCK_UPDATE_URL; a release build asks GitHub itself)
    if !cfg!(debug_assertions) {
        eprintln!("release build: skipped");
        return;
    }
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-upd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    // no automatic check at startup in this test (switched off)
    std::fs::write(&path, json!({"version": 3, "global": {"check_updates": false}, "graph": {}}).to_string()).unwrap();
    let release = json!({"tag_name": "v99.0.0", "name": "RouteDock 99", "body": "**New**", "html_url": "https://github.com/x/releases/v99",
                         "assets": [{"name": "RouteDock-99.0.0-windows-x64-setup.exe", "browser_download_url": "https://dl/x", "size": 5242880}]});
    // (debug builds read the release from here instead of GitHub)
    unsafe { std::env::set_var("ROUTEDOCK_UPDATE_URL", serve_once(release.to_string())) };
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    assert_eq!(hello["update"]["release"], Value::Null);
    ipc::send(&mut w, &json!({"cmd": "update_check"})).unwrap();
    let u = expect(&rx, 10, |v| v["ev"] == "update" && v["update"]["release"].is_object()).expect("release");
    assert_eq!(u["update"]["release"]["version"], "99.0.0");
    assert_eq!(u["update"]["status"], "Version 99.0.0 is available");
    // this copy was not installed by the setup program: the release page instead of a download
    assert_eq!(u["update"]["release"]["asset"], Value::Null);
    assert!(expect(&rx, 5, |v| v["ev"] == "update_dialog").is_some());
    assert!(saved(&path)["global"]["update_checked"].as_i64().unwrap() > 0);
    unsafe { std::env::remove_var("ROUTEDOCK_UPDATE_URL") };
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// A version found before the restart: looked up again by itself, though the last check is not a day old, and shown
/// without another message or dialog about it
#[test]
fn a_newer_release_is_still_known_after_a_restart() {
    if !cfg!(debug_assertions) {
        eprintln!("release build: skipped");
        return;
    }
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-upd-again-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    let checked = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() - 60;
    let global = json!({"check_updates": true, "update_checked": checked, "update_found": "99.0.0"});
    std::fs::write(&path, json!({"version": 3, "global": global, "graph": {}}).to_string()).unwrap();
    let release = json!({"tag_name": "v99.0.0", "name": "RouteDock 99", "body": "", "html_url": "https://github.com/x",
                         "assets": []});
    unsafe { std::env::set_var("ROUTEDOCK_UPDATE_URL", serve_once(release.to_string())) };
    let h = controller::spawn(path.clone()).unwrap();
    let (_w, rx) = connect(&h, &h.token);
    let told = std::cell::Cell::new(false);
    let u = expect(&rx, 25, |v| {
        told.set(told.get() || v["ev"] == "info" || v["ev"] == "update_dialog");
        v["ev"] == "update" && v["update"]["release"].is_object()
    });
    assert_eq!(u.expect("release")["update"]["release"]["version"], "99.0.0");
    assert!(!told.get() && expect(&rx, 1, |v| v["ev"] == "info" || v["ev"] == "update_dialog").is_none());
    assert!(saved(&path)["global"]["update_checked"].as_u64().unwrap() > checked);
    unsafe { std::env::remove_var("ROUTEDOCK_UPDATE_URL") };
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// A check without an answer does not count as the day's check, and what was found stays known
#[test]
fn an_update_check_without_an_answer_stays_due() {
    if !cfg!(debug_assertions) {
        eprintln!("release build: skipped");
        return;
    }
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-upd-none-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    let global = json!({"check_updates": false, "update_checked": 5, "update_found": "99.0.0"});
    std::fs::write(&path, json!({"version": 3, "global": global, "graph": {}}).to_string()).unwrap();
    unsafe { std::env::set_var("ROUTEDOCK_UPDATE_URL", serve_once("no json".into())) };
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    ipc::send(&mut w, &json!({"cmd": "update_check"})).unwrap();
    expect(&rx, 10, |v| v["ev"] == "update" && v["update"]["status"] == "Update check failed").expect("failed");
    unsafe { std::env::remove_var("ROUTEDOCK_UPDATE_URL") };
    h.quit(Duration::from_secs(10));
    let g = saved(&path)["global"].clone();
    assert_eq!((&g["update_checked"], &g["update_found"]), (&json!(5), &json!("99.0.0")));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn unreadable_settings_are_kept_aside() {
    // (Python `config.load`): a broken config.json is copied to config.json.broken and the app starts with defaults
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-broken-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    std::fs::write(&path, "{ this is not json").unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    assert!(
        hello["logs"].as_array().unwrap().iter().any(|l| l["message"].as_str().unwrap_or("").contains(".broken")),
        "{}",
        hello["logs"]
    );
    assert_eq!(std::fs::read_to_string(home.join("config.json.broken")).unwrap(), "{ this is not json");
    // it can save again: a new block is written over the broken file (its copy stays)
    ipc::send(&mut w, &json!({"cmd": "add", "what": "outbound", "type": "direct", "x": 0, "y": 0})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "graph").expect("graph");
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["graph"]["outbounds"].as_array().unwrap().len(), 1);
    h.quit(std::time::Duration::from_secs(5));
    let _ = std::fs::remove_dir_all(&home);
}

/// an HTTP server that answers every request with `size` bytes
fn big_http(size: usize) -> u16 {
    use std::io::{Read, Write};
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut s = s;
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n");
                let _ = s.write_all(&vec![b'x'; size]);
            });
        }
    });
    port
}

#[test]
fn speed_test_badge() {
    let _serial = serial();
    let Some(exe) = singbox() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let home = std::env::temp_dir().join(format!("routedock-speed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let web = big_http(4_000_000);
    let settings = json!({
        "version": 3,
        "global": {"singbox_path": exe.display().to_string(), "speed_test_url": format!("http://127.0.0.1:{web}/x")},
        "graph": {
            "outbounds": [
                {"id": "d", "name": "Direct", "outbound": {"type": "direct"}},
                {"id": "s", "name": "Dead", "outbound": {"type": "socks5", "host": "127.0.0.1", "port": free_port()}},
            ],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    // the menu entry: "…" while it runs, the speed tab opens and follows it, then the result there and the
    // speed in the block's badge
    ipc::send(&mut w, &json!({"cmd": "node_action", "key": "d", "action": "speed"})).unwrap();
    let busy = expect(&rx, 5, |v| v["ev"] == "latency" && v["latency"]["badges"]["d"][0] == "…").expect("busy");
    assert!(busy["latency"]["badges"].get("s").is_none());
    expect(&rx, 5, |v| v["ev"] == "speed_open").expect("the tab opens");
    let start = expect(&rx, 5, |v| v["ev"] == "speed_start").expect("started");
    assert_eq!((start["target"].as_str(), start["name"].as_str()), (Some("exit:d"), Some("Direct")));
    expect(&rx, 30, |v| v["ev"] == "speed_progress" && v["stage"] == "down").expect("downloading");
    let done = expect(&rx, 60, |v| v["ev"] == "speed_result").expect("finished");
    assert_eq!(done["ok"], true, "{done}");
    // (the server sends 4 MB whatever is asked: each of the 4 connections reads that much)
    assert_eq!(done["result"]["down"]["bytes"], 16_000_000, "{done}");
    assert!(done["result"]["idle"]["median"].as_f64().is_some(), "{done}");
    // (the text: the server, ping, latency, the download and its pings, the upload)
    let text = done["text"].as_str().unwrap();
    assert!(text.lines().next().unwrap().ends_with("127.0.0.1") && text.contains("bps"), "{text}");
    let badge = expect(&rx, 5, |v| v["ev"] == "latency").expect("badge");
    let text = badge["latency"]["badges"]["d"][0].as_str().unwrap().to_string();
    assert!(text.starts_with("↓ ") && text.contains("bps"), "{text}");
    // a dead exit: a failed result and ✕
    ipc::send(&mut w, &json!({"cmd": "node_action", "key": "s", "action": "speed"})).unwrap();
    let done = expect(&rx, 40, |v| v["ev"] == "speed_result").expect("failed");
    assert_eq!(done["ok"], false, "{done}");
    eprintln!("{}", done["error"]);
    let badge = expect(&rx, 5, |v| v["ev"] == "latency").expect("badge");
    assert_eq!(badge["latency"]["badges"]["s"], json!(["✕", 3]));
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn pac_file_while_the_card_runs() {
    use std::io::{Read, Write};
    let _serial = serial();
    let Some(exe) = singbox() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let home = std::env::temp_dir().join(format!("routedock-pac-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let (port, pac) = (free_port(), free_port());
    let settings = json!({
        "version": 3,
        "global": {"singbox_path": exe.display().to_string()},
        "graph": {
            "inbounds": [{"id": "a1", "name": "web", "autostart": true, "target": "o",
                "inbound": {"type": "mixed", "host": "127.0.0.1", "port": port, "pac_port": pac}}],
            "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let get = || -> Option<String> {
        let mut s = TcpStream::connect(("127.0.0.1", pac)).ok()?;
        write!(s, "GET /proxy.pac HTTP/1.1\r\nHost: x\r\n\r\n").ok()?;
        let mut out = String::new();
        s.read_to_string(&mut out).ok()?;
        Some(out)
    };
    let until = Instant::now() + Duration::from_secs(20);
    let mut got = None;
    while got.is_none() && Instant::now() < until {
        got = get();
        if got.is_none() {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    let got = got.expect("the PAC file is served");
    assert!(got.contains(&format!("PROXY 127.0.0.1:{port}")), "{got}");
    // the menu entry gives its address
    ipc::send(&mut w, &json!({"cmd": "node_action", "key": "a1", "action": "pac"})).unwrap();
    let shown = expect(&rx, 5, |v| v["ev"] == "show_text").expect("address");
    assert_eq!(shown["text"], format!("http://127.0.0.1:{pac}/proxy.pac"));
    h.quit(Duration::from_secs(10));
    assert!(get().is_none(), "closed with the card");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn hotkeys_are_saved_and_act() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-hotkeys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({
        "version": 3,
        "global": {},
        "graph": {
            "routers": [{"id": "r", "name": "Work", "style": "if", "switch": true, "switch_on": true, "rules": []}],
            "outbounds": [
                {"id": "d1", "name": "One", "outbound": {"type": "direct"}},
                {"id": "d2", "name": "Two", "outbound": {"type": "direct"}},
                {"id": "g", "name": "Pick", "outbound": {"type": "group", "group_mode": "select"}, "members": ["d1", "d2"]},
            ],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let a = asked.clone();
    let hooks = controller::Hooks {
        hotkeys: std::sync::Arc::new(move || {
            a.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }),
        ..Default::default()
    };
    let h = controller::spawn_with(path.clone(), hooks).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    assert_eq!(hello["settings"]["hotkeys"]["switches"], json!(["Work"]));
    assert_eq!(hello["settings"]["hotkeys"]["groups"], json!(["Pick"]));
    // a key for the switch: saved with the IF it acts on, and the tray asked to register again
    ipc::send(&mut w, &json!({"cmd": "hotkey_set", "which": "switch", "key": "Ctrl+Alt+F9"})).unwrap();
    // (not the one the network check sends)
    let s = expect(&rx, 5, |v| v["ev"] == "settings" && v["settings"]["hotkeys"]["switch"] != "").expect("settings");
    assert_eq!(s["settings"]["hotkeys"]["switch"], "Ctrl+Alt+F9");
    let g = &saved(&path)["global"];
    assert_eq!((g["hotkey_switch"].clone(), g["hotkey_switch_id"].clone()), (json!("Ctrl+Alt+F9"), json!("r")));
    assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 1);
    // the same key for another action moves it there
    ipc::send(&mut w, &json!({"cmd": "hotkey_set", "which": "group", "key": "ctrl+alt+f9"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "settings" && v["settings"]["hotkeys"]["group"] != "").expect("settings");
    assert_eq!(saved(&path)["global"]["hotkey_switch"], "");
    // pressed (as the tray reports it): the switch flips, the group goes to its next member
    h.tray(json!({"cmd": "hotkey", "action": "switch"}));
    h.tray(json!({"cmd": "hotkey", "action": "group"}));
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let g = saved(&path)["graph"].clone();
        if g["routers"][0]["switch_on"] == json!(false) && g["outbounds"][2]["outbound"]["group_selected"] == "d2" {
            break;
        }
        assert!(Instant::now() < until, "{g}");
        std::thread::sleep(Duration::from_millis(100));
    }
    // what the tray could not register shows in Settings
    h.hotkey_status("Win+L: taken".into());
    let s = expect(&rx, 5, |v| v["ev"] == "settings" && v["settings"]["hotkeys"]["error"] != "").expect("error");
    assert_eq!(s["settings"]["hotkeys"]["error"], "Win+L: taken");
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn exit_watch_reports_a_dead_exit() {
    let _serial = serial();
    let Some(exe) = singbox() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let home = std::env::temp_dir().join(format!("routedock-watch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({
        "version": 3,
        "global": {"singbox_path": exe.display().to_string()},
        "graph": {
            "inbounds": [{"id": "a1", "name": "c", "autostart": true, "target": "s",
                "inbound": {"type": "socks5", "host": "127.0.0.1", "port": free_port()}}],
            "outbounds": [
                {"id": "s", "name": "Dead", "outbound": {"type": "socks5", "host": "127.0.0.1", "port": free_port()}},
                {"id": "d", "name": "Unused", "outbound": {"type": "direct"}},
            ],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let (ntx, nrx) = channel::<String>();
    let ntx = std::sync::Mutex::new(ntx);
    let notify: std::sync::Arc<dyn Fn(&str) + Send + Sync> =
        std::sync::Arc::new(move |t: &str| drop(ntx.lock().unwrap().send(t.to_string())));
    let h = controller::spawn_with(path.clone(), controller::Hooks { notify, ..Default::default() }).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let until = Instant::now() + Duration::from_secs(20);
    while !h.cards().iter().any(|c| c.state == routedock_core::manager::State::Running) {
        assert!(Instant::now() < until, "the card did not start");
        std::thread::sleep(Duration::from_millis(100));
    }
    // turned on: the running card's exit is measured at once, quietly (no progress), not the unused one
    let mut vals = hello["settings"]["values"].clone();
    vals["watch_exits"] = json!(true);
    vals["watch_minutes"] = json!(1);
    ipc::send(&mut w, &json!({"cmd": "settings_save", "values": vals})).unwrap();
    let busy = expect(&rx, 5, |v| v["ev"] == "latency" && v["latency"]["badges"]["s"][0] == "…").expect("measured");
    assert_eq!(busy["latency"]["progress"], "");
    assert!(busy["latency"]["badges"].get("d").is_none());
    expect(&rx, 40, |v| v["ev"] == "latency" && v["latency"]["badges"]["s"][0] == "✕").expect("failed once");
    assert!(nrx.try_recv().is_err(), "one failure is not reported");
    // a second failure (here from a manual test) is
    ipc::send(&mut w, &json!({"cmd": "latency", "keys": ["s"]})).unwrap();
    let said = nrx.recv_timeout(Duration::from_secs(40)).expect("reported");
    assert!(said.contains("Dead"), "{said}");
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// through bash.ws (needs the internet: `cargo test -- --ignored exit_ip`)
#[test]
#[ignore]
fn exit_ip_and_dns_real() {
    let _serial = serial();
    let Some(exe) = singbox() else { return };
    let home = std::env::temp_dir().join(format!("routedock-exitip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({"version": 3, "global": {"singbox_path": exe.display().to_string()},
        "graph": {"outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}}]}});
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    ipc::send(&mut w, &json!({"cmd": "node_action", "key": "d", "action": "exit_ip"})).unwrap();
    let r = expect(&rx, 60, |v| v["ev"] == "show_text" || v["ev"] == "warn").expect("answer");
    assert_eq!(r["ev"], "show_text", "{r}");
    let text = r["text"].as_str().unwrap();
    // (the addresses are this PC's: only whether they came)
    assert!(text.contains("DNS") && text.lines().count() >= 3, "{}", text.lines().count());
    eprintln!("{} lines, country found: {}", text.lines().count(), text.contains('('));
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// "Save as snippet", then the snippet put on the canvas (fresh names, the inside link kept) and deleted
#[test]
fn snippets_are_saved_inserted_and_deleted() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-snip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({"version": 3, "global": {}, "graph": {
        "inbounds": [{"id": "a1", "name": "web", "target": "o",
            "inbound": {"type": "socks5", "host": "127.0.0.1", "port": 1080, "password": "secret"}}],
        "outbounds": [{"id": "o", "name": "Exit", "outbound": {"type": "direct"}}],
    }});
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    assert_eq!(hello["add_menu"]["snippets"], json!([]));
    ipc::send(&mut w, &json!({"cmd": "snippet_save", "keys": ["a1", "o"]})).unwrap();
    let ev = expect(&rx, 5, |v| v["ev"] == "snippets").expect("snippets");
    assert_eq!(ev["list"], json!(["web + Exit"]));
    let file = std::fs::read_to_string(home.join("snippets.json")).unwrap();
    assert!(!file.contains("secret"), "no passwords in the file");
    ipc::send(&mut w, &json!({"cmd": "add", "what": "snippet", "type": "0", "x": 500.0, "y": 500.0})).unwrap();
    let g = expect(&rx, 5, |v| v["ev"] == "graph" && v.to_string().contains("web 2")).expect("inserted");
    assert!(g.to_string().contains("Exit 2"));
    ipc::send(&mut w, &json!({"cmd": "snippet_delete", "index": 0})).unwrap();
    let ev = expect(&rx, 5, |v| v["ev"] == "snippets").expect("deleted");
    assert_eq!(ev["list"], json!([]));
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// the rule tester: the rule that takes a site, the default way otherwise, and the links of that way
#[test]
fn rule_tester_finds_the_way() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-rt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({"version": 3, "global": {}, "graph": {
        "inbounds": [{"id": "a1", "name": "web", "target": "r",
            "inbound": {"type": "socks5", "host": "127.0.0.1", "port": 1080}}],
        "routers": [{"id": "r", "name": "R", "default": "d",
            "rules": [{"id": "q", "name": "Work", "match": {"domain_suffix": ["corp.example"]}, "target": "w"}]}],
        "outbounds": [{"id": "w", "name": "WorkExit", "outbound": {"type": "direct"}},
                      {"id": "d", "name": "Home", "outbound": {"type": "direct"}}],
    }});
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let ask = |w: &mut _, host: &str| {
        ipc::send(w, &json!({"cmd": "rule_test", "card": "a1", "host": host, "port": "443"})).unwrap();
        expect(&rx, 5, |v| v["ev"] == "rule_test").expect("answer")
    };
    let a = ask(&mut w, "git.corp.example");
    assert!(a["text"].as_str().unwrap().contains("WorkExit"), "{a}");
    assert!(!a["links"].as_array().unwrap().is_empty(), "the way is lit");
    let b = ask(&mut w, "example.org");
    assert!(b["text"].as_str().unwrap().contains("Home"), "{b}");
    assert_ne!(a["links"], b["links"]);
    // (a block that has gone meanwhile is answered too: the window waits for it)
    ipc::send(&mut w, &json!({"cmd": "rule_test", "card": "gone", "host": "a.test", "port": "443", "ask": 7})).unwrap();
    let c = expect(&rx, 5, |v| v["ev"] == "rule_test").expect("answer");
    assert!(c["ask"] == 7 && c["links"] == json!([]), "{c}");
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// a block taken out of its group: the board without it comes back, and one undo puts it in again
#[test]
fn a_block_leaves_its_group() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-leave-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({"version": 3, "global": {}, "graph": {
        "outbounds": [{"id": "w", "name": "W", "outbound": {"type": "direct"}},
                      {"id": "d", "name": "D", "outbound": {"type": "direct"}}],
        "groups": [{"id": "g", "name": "Box", "members": ["w", "d"]}],
    }});
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let mut then = |cmd: Value, members: Value| {
        ipc::send(&mut w, &cmd).unwrap();
        let there = |v: &Value| v["ev"] == "graph" && v["canvas"]["groups"][0]["members"] == members;
        expect(&rx, 5, there).unwrap_or_else(|| panic!("{cmd}: no board with {members}"));
    };
    then(json!({"cmd": "group_remove", "keys": ["w"]}), json!(["d"]));
    then(json!({"cmd": "undo"}), json!(["w", "d"]));
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// a switch whose schedule turns it on at this minute is on soon after the start (and the schedule is kept)
#[test]
fn schedule_turns_a_switch_on() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-sched-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let (_, m) = routedock_core::log::local_clock();
    let at = format!("{:02}:{:02}", m / 60, m % 60);
    let settings = json!({"version": 3, "global": {}, "graph": {
        "routers": [{"id": "s", "name": "Kill", "style": "if", "switch": true, "switch_on": false,
            "schedule": {"days": "all", "on": at}}],
    }});
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (_w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    // (the schedules are checked with the controller's once-a-second tick)
    std::thread::sleep(Duration::from_secs(3));
    h.quit(Duration::from_secs(10));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["graph"]["routers"][0]["switch_on"], json!(true));
    assert_eq!(saved["graph"]["routers"][0]["schedule"]["on"], json!(at));
    let _ = std::fs::remove_dir_all(&home);
}

/// `routedock-ctl`: status, a switch, a group member, a card started and stopped, wrong names, and nothing to
/// talk to after quitting
#[test]
fn command_line_control() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-ctl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let exe = singbox();
    let port = free_port();
    let settings = json!({"version": 3,
        "global": {"singbox_path": exe.as_ref().map(|e| e.display().to_string()).unwrap_or_default()},
        "graph": {
        "inbounds": [{"id": "a1", "name": "web", "target": "o",
            "inbound": {"type": "socks5", "host": "127.0.0.1", "port": port}}],
        "routers": [{"id": "s", "name": "Kill", "style": "if", "switch": true}],
        "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}},
            {"id": "x", "name": "Other", "outbound": {"type": "direct"}},
            {"id": "g", "name": "Pick", "outbound": {"type": "group", "group_mode": "select", "group_selected": "o"},
             "members": ["o", "x"]}],
    }});
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let run = |a: &[&str]| routedock::ctl::send(&path, &a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let (code, text) = run(&["status"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("web") && text.contains("switch  Kill") && text.contains("group   Pick"), "{text}");
    assert_eq!(run(&["switch", "kill", "on"]), (0, "Switch 'Kill' on".into()));
    assert!(run(&["status"]).1.contains("Kill                     on"));
    assert_eq!(run(&["group", "Pick", "other"]).0, 0);
    assert!(run(&["status"]).1.lines().any(|l| l.starts_with("group   Pick") && l.ends_with("Other")));
    assert_eq!(run(&["start", "nobody"]).0, 1);
    assert_eq!(run(&["fly"]).0, 1);
    if exe.is_some() {
        assert_eq!(run(&["start", "web"]).0, 0);
        let up = (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(200));
            h.cards().iter().any(|c| c.state == routedock_core::manager::State::Running)
        });
        assert!(up, "the card runs");
        assert_eq!(run(&["stop", "web"]).0, 0);
    }
    h.quit(Duration::from_secs(10));
    assert!(!home.join("ctl.json").exists(), "the file goes with the app");
    assert_eq!(run(&["status"]).0, 3);
    let _ = std::fs::remove_dir_all(&home);
}

/// the subscription for other devices: its address in the settings, answering under its secret only
#[test]
fn subscription_for_other_devices() {
    use std::io::{Read, Write};
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-subs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let port = free_port();
    let settings = json!({"version": 3,
        "global": {"sub_serve": true, "sub_serve_port": port, "sub_serve_secret": "s3cret", "sub_serve_host": "127.0.0.1"},
        "graph": {}});
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (_w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let url = hello["settings"]["values"]["sub_serve_url"].as_str().unwrap().to_string();
    assert!(url.ends_with(&format!(":{port}/s3cret")), "{url}");
    assert!(!std::fs::read_to_string(&path).unwrap().contains("s3cret"), "saved sealed");
    let logs = hello["logs"].to_string();
    assert!(logs.contains(&format!(":{port}/…")) && !logs.contains("s3cret"), "not in the log: {logs}");
    let get = |p: &str| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {p} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    assert!(get("/s3cret").starts_with("HTTP/1.1 200"));
    assert!(get("/s3cret/clash").contains("proxies: []"));
    assert!(get("/other").starts_with("HTTP/1.1 404"));
    h.quit(Duration::from_secs(10));

    // its secret cannot be decrypted (the settings of another PC): a new address, kept
    let sealed = if cfg!(windows) { "sub_serve_secret_dpapi" } else { "sub_serve_secret_sealed" };
    let mut settings = settings;
    settings["global"].as_object_mut().unwrap().remove("sub_serve_secret");
    settings["global"][sealed] = json!("AAAA");
    // (another port: this process may still be closing the first one)
    settings["global"]["sub_serve_port"] = json!(free_port());
    std::fs::write(&path, settings.to_string()).unwrap();
    let h = controller::spawn(path.clone()).unwrap();
    let (_w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let url = hello["settings"]["values"]["sub_serve_url"].as_str().unwrap().to_string();
    let made = url.rsplit('/').next().unwrap().to_string();
    assert_eq!(made.len(), 24, "{url} {}", hello["logs"]);
    assert_eq!(routedock_core::config::load_from(&path).unwrap().global["sub_serve_secret"], json!(made));
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// traffic kept across restarts: a month over a card's limit is reported once, and the stats page gets its totals
#[test]
fn usage_and_monthly_limit() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-usage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let today = routedock_core::usage::local_day(now);
    let gb = 1024.0 * 1024.0 * 1024.0;
    std::fs::write(
        home.join("usage.json"),
        json!({"version": 1, "keys": {"a1": {"d": {today.clone(): [0.0, 2.0 * gb]}}}}).to_string(),
    )
    .unwrap();
    let settings = json!({"version": 3, "global": {}, "graph": {
        "inbounds": [{"id": "a1", "name": "web", "target": "o",
            "inbound": {"type": "socks5", "host": "127.0.0.1", "port": free_port(), "limit_gb": 1}}],
        "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}]}});
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    ipc::send(&mut w, &json!({"cmd": "usage_series", "range": "month", "mode": 0, "key": "a1"})).unwrap();
    let s = expect(&rx, 5, |v| v["ev"] == "usage_series").expect("usage_series");
    assert_eq!(s["month"][1], json!(2.0 * gb));
    assert_eq!(s["down"].as_array().unwrap().len(), 30);
    std::thread::sleep(Duration::from_secs(2));
    h.quit(Duration::from_secs(10));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(home.join("usage.json")).unwrap()).unwrap();
    assert_eq!(saved["notified"]["a1"], json!(&today[..7]));
    let _ = std::fs::remove_dir_all(&home);
}

/// the live connections page: an open connection through a card is listed with its target and closed on request
#[test]
fn live_connections_listed_and_closed() {
    use std::io::{Read, Write};
    let _serial = serial();
    let Some(exe) = singbox() else { return };
    let home = std::env::temp_dir().join(format!("routedock-conns-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    // a server that keeps the connection open
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let sport = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in server.incoming().flatten() {
            std::thread::spawn(move || {
                let mut s = s;
                let mut b = [0u8; 64];
                while let Ok(n) = s.read(&mut b) {
                    if n == 0 || s.write_all(&b[..n]).is_err() {
                        break;
                    }
                }
            });
        }
    });
    let port = free_port();
    let settings = json!({"version": 3, "global": {"singbox_path": exe.display().to_string(), "block_private": false},
        "graph": {
        "inbounds": [{"id": "a1", "name": "web", "target": "o", "autostart": true,
            "inbound": {"type": "socks5", "host": "127.0.0.1", "port": port}}],
        "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}]}});
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let up = (0..75).any(|_| {
        std::thread::sleep(Duration::from_millis(200));
        h.cards().iter().any(|c| c.state == routedock_core::manager::State::Running)
    });
    assert!(up, "the card runs");
    // SOCKS5 to the server, then some bytes
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(&[5, 1, 0]).unwrap();
    let mut b = [0u8; 10];
    s.read_exact(&mut b[..2]).unwrap();
    let mut req = vec![5, 1, 0, 1, 127, 0, 0, 1];
    req.extend(sport.to_be_bytes());
    s.write_all(&req).unwrap();
    s.read_exact(&mut b).unwrap();
    s.write_all(b"hello").unwrap();
    s.read_exact(&mut b[..5]).unwrap();
    // (the engine's poll sees it within a second or two)
    let mut found = None;
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(300));
        ipc::send(&mut w, &json!({"cmd": "connections"})).unwrap();
        let list = expect(&rx, 5, |v| v["ev"] == "connections").expect("connections");
        found = list["list"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["target"].as_str().unwrap_or("").ends_with(&format!(":{sport}")))
            .cloned();
        if found.is_some() {
            break;
        }
    }
    let c = found.expect("the connection is listed");
    assert_eq!(c["card_name"], "web");
    assert_eq!(c["exit_name"], "Direct");
    ipc::send(&mut w, &json!({"cmd": "close_connections", "items": [[c["card"], c["id"]]]})).unwrap();
    // closed: the read ends (0 bytes or an error), not the timeout
    let t = std::time::Instant::now();
    let r = s.read(&mut b);
    assert!(t.elapsed() < Duration::from_secs(4) && !matches!(r, Ok(n) if n > 0), "{r:?}");
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// canvas notes: added where the menu was opened, typed into, moved and deleted, kept in the settings file
#[test]
fn canvas_notes() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-notes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    std::fs::write(&path, json!({"version": 3, "global": {}, "graph": {}}).to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    ipc::send(&mut w, &json!({"cmd": "add", "what": "note", "type": "", "x": 10, "y": 20})).unwrap();
    let canvas =
        expect(&rx, 5, |v| v["ev"] == "graph" && v["canvas"]["notes"].as_array().is_some_and(|a| !a.is_empty()))
            .expect("the note on the canvas");
    let id = canvas["canvas"]["notes"][0]["id"].as_str().unwrap().to_string();
    ipc::send(&mut w, &json!({"cmd": "note", "op": "text", "id": id, "text": "remember"})).unwrap();
    ipc::send(&mut w, &json!({"cmd": "note", "op": "move", "id": id, "x": 300, "y": 400})).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["graph"]["notes"], json!([{"id": id, "x": 300.0, "y": 400.0, "text": "remember"}]));
    ipc::send(&mut w, &json!({"cmd": "note", "op": "delete", "id": id})).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    h.quit(Duration::from_secs(10));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(saved["graph"].get("notes").is_none(), "{saved}");
    let _ = std::fs::remove_dir_all(&home);
}

/// links' shapes and the points they bend at: saved, undone in one step, kept when their blocks are grouped
#[test]
fn canvas_link_lines() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-lines-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    let graph = json!({
        "inbounds": [{"id": "a", "name": "A", "inbound": {"type": "socks5", "port": 1080}, "target": "r"}],
        "outbounds": [{"id": "d", "name": "D", "outbound": {"type": "direct"}, "pos": [900, 0]}],
        "routers": [{"id": "r", "name": "R", "rules": [], "default": "d", "pos": [500, 0]}],
    });
    std::fs::write(&path, json!({"version": 3, "global": {}, "graph": graph}).to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let saved = || -> Value {
        std::thread::sleep(Duration::from_millis(400));
        serde_json::from_str::<Value>(&std::fs::read_to_string(&path).unwrap()).unwrap()["graph"].clone()
    };
    let mut say = |v: Value| ipc::send(&mut w, &v).unwrap();
    say(json!({"cmd": "line_shape", "shape": "square"}));
    say(json!({"cmd": "line", "from": "a", "out": 0, "to": "r", "in": 0, "shape": "", "points": [[300, 40]]}));
    say(json!({"cmd": "line", "from": "r", "out": 0, "to": "d", "in": 0, "shape": "straight", "points": [[800, 90]]}));
    // a block moved with a point: one step
    say(json!({"cmd": "move", "blocks": [{"key": "a", "x": 0, "y": 70}],
        "lines": [{"from": "a", "out": 0, "to": "r", "in": 0, "points": [[310, 45]]}]}));
    let g = saved();
    assert_eq!(g["line_shape"], "square");
    assert_eq!(g["lines"]["a>r"], json!({"points": [[310.0, 45.0]]}));
    say(json!({"cmd": "undo"}));
    let back = expect(&rx, 5, |v| v["ev"] == "graph").expect("the board as it was");
    let links = back["canvas"]["links"].as_array().unwrap();
    assert_eq!(links.iter().find(|l| l["from"] == "a").unwrap()["points"], json!([[300.0, 40.0]]));
    assert_eq!(back["canvas"]["line_shape"], "square");
    assert_eq!(back["canvas"]["nodes"].as_array().unwrap().iter().find(|n| n["key"] == "a").unwrap()["y"], 0.0);
    // grouped: the link from outside goes through a port now and bends where it did, the one inside moves along
    say(json!({"cmd": "group", "keys": ["r", "d"]}));
    let g = saved();
    let port = g["inbounds"][0]["target"].as_str().unwrap();
    assert_ne!(port, "r");
    assert_eq!(g["lines"][format!("a>{port}")], json!({"points": [[300.0, 40.0]]}));
    assert_eq!(g["lines"]["r/default>d"], json!({"shape": "straight", "points": [[1040.0, 90.0]]}));
    // the port gone again: still there
    let id = g["groups"][0]["id"].clone();
    say(json!({"cmd": "ungroup", "id": id}));
    let g = saved();
    assert_eq!((&g["inbounds"][0]["target"], &g["lines"]["a>r"]["points"]), (&json!("r"), &json!([[300.0, 40.0]])));
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// the first-run guide: offered while the board is empty, not again once answered
#[test]
fn first_run_guide() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-welcome-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    std::fs::write(&path, json!({"version": 3, "global": {}, "graph": {}}).to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    assert_eq!(hello["welcome"], json!(true));
    ipc::send(&mut w, &json!({"cmd": "welcome_done"})).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let (_w2, rx2) = connect(&h, &h.token);
    let hello = expect(&rx2, 5, |v| v["ev"] == "hello").expect("hello");
    assert_eq!(hello["welcome"], json!(false));
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// the step-by-step maker: refused with a reason, then made, run and its exit asked; the guide is answered by it
#[test]
fn proxy_step_by_step() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-wizard-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    let folder = if cfg!(windows) { "windows-amd64" } else { "linux-amd64" };
    let engine = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../bin")
        .join(folder)
        .join(routedock_core::singbox::EXE)
        .canonicalize()
        .unwrap_or_default();
    let engine = engine.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let settings = json!({"version": 3, "global": {"singbox_path": engine}, "graph": {}});
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    ipc::send(&mut w, &json!({"cmd": "wizard_info"})).unwrap();
    let info = expect(&rx, 10, |v| v["ev"] == "wizard_info").expect("info");
    assert!(info["port"].as_i64().unwrap() >= 7890 && info["exits"] == json!([]), "{info}");
    let port = free_port();
    let make = |host: &str| {
        json!({"cmd": "wizard_make", "use": "app", "name": "Step", "port": port,
        "exit": {"kind": "server", "type": "socks5", "host": host, "port": free_port()}})
    };
    ipc::send(&mut w, &make("")).unwrap();
    let no = expect(&rx, 5, |v| v["ev"] == "wizard").expect("refused");
    assert!(no["stage"] == "refused" && !no["error"].as_str().unwrap().is_empty(), "{no}");
    assert!(h.cards().is_empty());
    ipc::send(&mut w, &make("127.0.0.1")).unwrap();
    let made = expect(&rx, 5, |v| v["ev"] == "wizard").expect("made");
    assert_eq!((&made["stage"], &made["address"]["port"]), (&json!("made"), &json!(port)), "{made}");
    let end = expect(&rx, 60, |v| v["ev"] == "wizard").expect("how it went");
    assert_eq!(end["id"], made["id"]);
    // (nothing listens there: the card runs, its exit does not answer. Without the engine it cannot start)
    let stage = if engine.is_empty() { "failed" } else { "checked" };
    assert_eq!(end["stage"], json!(stage), "{end}");
    assert_ne!(end["ok"], json!(true));
    let (_w2, rx2) = connect(&h, &h.token);
    let hello = expect(&rx2, 5, |v| v["ev"] == "hello").expect("hello");
    assert_eq!(hello["welcome"], json!(false));
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// profiles: the board saved under names, switched (the other board comes back), listed and deleted
#[test]
fn profiles_switch_boards() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-prof-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    let settings = json!({"version": 3, "global": {}, "graph": {
        "inbounds": [{"id": "a1", "name": "web", "target": "o", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": free_port()}}],
        "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}]}});
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    // (a profile of an older version, its password as it is)
    let dir = routedock_core::profiles::dir_of(&path);
    routedock_core::profiles::save(&dir, "Old", &json!({})).unwrap();
    let old = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    let board = json!({"inbounds": [{"id": "s1", "name": "server", "target": "o", "inbound": {"type": "trojan", "port": free_port(), "srv_password": "plainsecret"}}],
        "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}]});
    std::fs::write(&old, json!({"name": "Old", "graph": board}).to_string()).unwrap();
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    assert!(!std::fs::read_to_string(&old).unwrap().contains("plainsecret"), "sealed at the start");
    ipc::send(&mut w, &json!({"cmd": "profile_load", "name": "Old"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "profiles" && v["profiles"]["current"] == "Old").expect("switched");
    let l = routedock_core::config::load_from(&path).unwrap();
    assert_eq!(l.graph["inbounds"][0]["inbound"]["srv_password"], "plainsecret");
    ipc::send(&mut w, &json!({"cmd": "undo"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "profiles" && v["profiles"]["current"] == "").expect("back");
    ipc::send(&mut w, &json!({"cmd": "profile_delete", "name": "Old"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "profiles" && v["profiles"]["list"] == json!([])).expect("deleted");
    ipc::send(&mut w, &json!({"cmd": "profile_save", "name": "Work"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "profiles" && v["profiles"]["current"] == "Work").expect("saved");
    ipc::send(&mut w, &json!({"cmd": "add", "what": "template", "index": 1})).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(h.cards().len(), 2);
    ipc::send(&mut w, &json!({"cmd": "profile_save", "name": "Home"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "profiles" && v["profiles"]["current"] == "Home").expect("saved");
    let run = |a: &[&str]| routedock::ctl::send(&path, &a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(run(&["profile"]), (0, "* Home\n  Work".into()));
    assert_eq!(run(&["profile", "work"]).0, 1, "names are exact");
    assert_eq!(run(&["profile", "Work"]).0, 0);
    assert_eq!(h.cards().len(), 1, "the Work board is back");
    assert!(run(&["status"]).1.contains("profile Work"));
    ipc::send(&mut w, &json!({"cmd": "profile_load", "name": "Home"})).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(h.cards().len(), 2, "the Home board, as it was saved");
    ipc::send(&mut w, &json!({"cmd": "profile_delete", "name": "Work"})).unwrap();
    let p = expect(&rx, 5, |v| v["ev"] == "profiles" && v["profiles"]["list"] == json!(["Home"])).expect("deleted");
    assert_eq!(p["profiles"]["current"], "Home");
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// a routine that holds on any network loads its profile once the network has been looked up
#[test]
fn a_routine_loads_a_profile() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-net-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    routedock_core::profiles::save(
        &routedock_core::profiles::dir_of(&path),
        "Away",
        &json!({"outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}],
            "inbounds": [{"id": "a1", "name": "web", "target": "o", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": free_port()}}]}),
    )
    .unwrap();
    let settings = json!({"version": 3, "graph": {}, "global": {"routines": [
            {"id": "home", "start": [{"at": "while", "cond": {"if": "network", "name": "NoSuchNet"}}],
             "steps": [{"do": "profile", "name": "Home"}]},
            {"id": "away", "start": [{"at": "while", "cond": {"if": "no_other"}}],
             "steps": [{"do": "profile", "name": "Away"}]}]}});
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (_w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    // (the lookup runs small system tools, and can be done before the hello: then the hello has the profile; on
    // a failure, what was seen: the network, the routines, the log)
    let seen = std::cell::RefCell::new(vec![]);
    let switched = |v: &Value| v["ev"] == "profiles" && v["profiles"]["current"] == "Away";
    let p = if hello["profiles"]["current"] == "Away" {
        hello
    } else {
        expect(&rx, 30, |v| {
            let s = &v["settings"]["values"];
            if v["ev"] == "settings" {
                seen.borrow_mut().push(format!(
                    "settings: links {} active {} problems {}",
                    s["network_links"], s["routines_active"], s["routines_problems"]
                ));
            } else if v["ev"] == "log" {
                seen.borrow_mut().push(format!("log: {}", v["entries"][0]["message"]));
            }
            switched(v)
        })
        .unwrap_or_else(|| panic!("not switched; seen:\n{}", seen.borrow().join("\n")))
    };
    assert_eq!(p["profiles"]["list"], json!(["Away"]));
    assert_eq!(h.cards().len(), 1);
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// a whole Clash config as blocks: from the canvas menu (its text) and from routedock-ctl (a file); a card on a
/// port of its own that does not start by itself
#[test]
fn import_a_whole_config() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-imp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    std::fs::write(&path, json!({"version": 3, "global": {"welcome_done": true}, "graph": {}}).to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let clash = "mixed-port: 7897\nproxies:\n  - {name: hk, type: trojan, server: hk.example, port: 443, password: p}\nproxy-groups:\n  - {name: Pick, type: select, proxies: [hk, DIRECT]}\nrules:\n  - DOMAIN-SUFFIX,example.org,Pick\n  - FOO,bar,DIRECT\n  - MATCH,DIRECT\n";
    ipc::send(&mut w, &json!({"cmd": "add", "what": "import", "text": clash, "name": "work", "x": 0, "y": 0})).unwrap();
    let info = expect(&rx, 5, |v| v["ev"] == "info").expect("info");
    let msg = info["message"].as_str().unwrap();
    assert!(msg.contains("1 servers") && msg.contains("1 groups") && msg.contains("1 rules"), "{msg}");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(h.cards().len(), 1);
    ipc::send(&mut w, &json!({"cmd": "add", "what": "import", "text": "nope: 1", "x": 0, "y": 0})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "error").expect("not a config");
    // routedock-ctl, from a file: a second card (a free port, a free name)
    let file = home.join("other.yaml");
    std::fs::write(&file, clash).unwrap();
    let run = |a: &[&str]| routedock::ctl::send(&path, &a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let (code, out) = run(&["import", file.to_str().unwrap()]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("'other'"), "{out}");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(h.cards().len(), 2);
    assert_eq!(run(&["import", home.join("missing.yaml").to_str().unwrap()]).0, 2);
    h.quit(Duration::from_secs(10));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let g = &saved["graph"];
    let ports: Vec<i64> =
        g["inbounds"].as_array().unwrap().iter().map(|c| c["inbound"]["port"].as_i64().unwrap()).collect();
    assert_ne!(ports[0], ports[1]);
    assert!(g["inbounds"].as_array().unwrap().iter().all(|c| c["autostart"] == json!(false)));
    assert_eq!(g["routers"].as_array().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(&home);
}

/// the web dashboard: its state lists the card; its "start" starts it (as routedock-ctl would); a wrong secret
/// gets nothing
#[test]
fn web_dashboard_controls_cards() {
    use std::io::{Read, Write};
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-web-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    let wport = free_port();
    let exe = singbox();
    let settings = json!({"version": 3, "global": {"singbox_path": exe.as_ref().map(|e| e.display().to_string()).unwrap_or_default(), "web_ui": true, "web_ui_port": wport, "web_ui_secret": "s3cr3t-s3cr3t",
            "web_ui_host": "127.0.0.1", "welcome_done": true},
        "graph": {
        "inbounds": [{"id": "a1", "name": "web", "target": "o", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": free_port(), "limit_gb": 5}}],
        "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}]}});
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    // listening on 127.0.0.1: the address shown is that one; an address that is not one is refused
    let vals = hello["settings"]["values"].clone();
    assert_eq!(vals["web_ui_host"], "127.0.0.1");
    assert_eq!(vals["web_ui_url"], format!("http://127.0.0.1:{wport}/s3cr3t-s3cr3t/"));
    let mut bad = vals.clone();
    bad["web_ui_host"] = json!("my-pc");
    ipc::send(&mut w, &json!({"cmd": "settings_save", "values": bad})).unwrap();
    assert!(
        expect(&rx, 5, |v| v["ev"] == "error" && v["message"].as_str().unwrap().starts_with("Dashboard listens on"))
            .is_some()
    );
    let http = |req: String| {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", wport)).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    let state = || {
        let r = http("GET /s3cr3t-s3cr3t/state HTTP/1.1\r\nConnection: close\r\n\r\n".into());
        serde_json::from_str::<Value>(r.split("\r\n\r\n").nth(1).unwrap()).unwrap()
    };
    let s = state();
    assert_eq!(s["cards"][0]["name"], "web");
    assert_eq!(s["cards"][0]["state"], "stopped");
    // the Statistics tab: made from the first question on, with the card's limit
    let stats = |range: &str| {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let r = http(format!("GET /s3cr3t-s3cr3t/stats/{range} HTTP/1.1\r\nConnection: close\r\n\r\n"));
            let v: Value = serde_json::from_str(r.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            if v["range"] == range {
                return v;
            }
            assert!(Instant::now() < until, "no statistics: {r}");
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    for (range, points) in [("hour", 60), ("day", 24), ("month", 30)] {
        let v = stats(range);
        assert_eq!(v["all"]["values"].as_array().unwrap().len(), points, "{range}");
        assert_eq!(v["cards"][0]["values"].as_array().unwrap().len(), points, "{range}");
        assert_eq!(v["exits"][0]["name"], "Direct");
    }
    let v = stats("live");
    assert_eq!(v["cards"][0]["name"], "web");
    assert_eq!(v["cards"][0]["running"], false);
    assert_eq!(v["cards"][0]["month"], json!([0.0, 0.0]));
    assert_eq!(v["cards"][0]["limit"].as_f64(), Some(5.0 * 1024f64.powi(3)), "{v}");
    assert!(http("GET /wrong/state HTTP/1.1\r\nConnection: close\r\n\r\n".into()).starts_with("HTTP/1.1 404"));
    if exe.is_none() {
        eprintln!("sing-box not found: start not tried");
        h.quit(Duration::from_secs(10));
        return;
    }
    let body = r#"{"args":["start","a1"]}"#;
    let r = http(format!(
        "POST /s3cr3t-s3cr3t/do HTTP/1.1\r\nConnection: close\r\nX-RouteDock: 1\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    ));
    assert!(r.starts_with("HTTP/1.1 202"), "{r}");
    let until = Instant::now() + Duration::from_secs(20);
    while state()["cards"][0]["state"] != "running" && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(state()["cards"][0]["state"], "running");
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// The dashboard's connections, with sign-in on: two through a card are listed, one of them is closed
#[test]
fn web_dashboard_lists_and_closes_connections() {
    use std::io::{Read, Write};
    let _serial = serial();
    let Some(exe) = singbox() else {
        eprintln!("sing-box not found: skipped");
        return;
    };
    let home = std::env::temp_dir().join(format!("routedock-webconns-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    let (wport, cport) = (free_port(), free_port());
    let settings = json!({"version": 3, "global": {"singbox_path": exe.display().to_string(), "web_ui": true,
            "web_ui_port": wport, "web_ui_secret": "s3cr3t-s3cr3t", "web_ui_host": "127.0.0.1", "welcome_done": true,
            "web_ui_login": true, "web_ui_pass_hash": routedock_core::webui::hash_password("correct horse")},
        "graph": {
        "inbounds": [{"id": "a1", "name": "web", "target": "o", "autostart": true, "inbound": {"type": "socks5", "host": "127.0.0.1", "port": cport}}],
        "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}]}});
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (_w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let http = |method: &str, p: &str, extra: &str, body: &str| {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", wport)).unwrap();
        let len = body.len();
        write!(s, "{method} /s3cr3t-s3cr3t/{p} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nX-RouteDock: 1\r\nContent-Length: {len}\r\n{extra}\r\n{body}").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    let json_of = |r: &str| serde_json::from_str::<Value>(r.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert!(http("GET", "conns", "", "").starts_with("HTTP/1.1 401"));
    let token = json_of(&http("POST", "login", "", r#"{"password":"correct horse"}"#))["token"].clone();
    let bearer = format!("Authorization: Bearer {}\r\n", token.as_str().unwrap());
    let act = |args: Value| http("POST", "do", &bearer, &json!({"args": args}).to_string());
    assert!(act(json!(["start", "a1"])).starts_with("HTTP/1.1 202"));

    // a server that only takes connections, and two of them through the card
    let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let to = server.local_addr().unwrap().port();
    let through = || {
        let until = Instant::now() + Duration::from_secs(20);
        let mut s = loop {
            match std::net::TcpStream::connect(("127.0.0.1", cport)) {
                Ok(s) => break s,
                Err(e) => assert!(Instant::now() < until, "the card does not listen: {e}"),
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(&[5, 1, 0]).unwrap();
        let mut a = [0; 2];
        s.read_exact(&mut a).unwrap();
        let [hi, lo] = to.to_be_bytes();
        s.write_all(&[5, 1, 0, 1, 127, 0, 0, 1, hi, lo]).unwrap();
        let mut b = [0; 10];
        s.read_exact(&mut b).unwrap();
        assert_eq!((a, b[1]), ([5, 0], 0));
        (s, server.accept().unwrap().0)
    };
    let (mut one, mut two) = (through(), through());
    let target = format!("127.0.0.1:{to}");
    let listed = |want: usize| {
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            let v = json_of(&http("GET", "conns", &bearer, ""));
            let list: Vec<Value> = v["list"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["target"] == target.as_str())
                .cloned()
                .collect();
            if list.len() == want {
                return list;
            }
            assert!(Instant::now() < until, "not {want}: {v}");
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    let list = listed(2);
    for c in &list {
        assert_eq!((&c["card"], &c["card_name"], &c["exit_name"]), (&json!("a1"), &json!("web"), &json!("Direct")));
        // (a program's folder names the user: only its name is told)
        assert!(c["process"].is_null() && !c["program"].as_str().unwrap().contains(['/', '\\']), "{c}");
    }
    // ids that are not open close nothing (none at all would mean every one)
    assert!(act(json!(["close-connections", "a1", "nope,../configs"])).starts_with("HTTP/1.1 202"));
    std::thread::sleep(Duration::from_millis(1500));
    let list = {
        assert_eq!(listed(2).len(), 2);
        list
    };
    let (gone, stays) = (list[0]["id"].as_str().unwrap(), &list[1]["id"]);
    assert!(act(json!(["close-connections", "a1", gone])).starts_with("HTTP/1.1 202"));
    assert_eq!(&listed(1)[0]["id"], stays);
    // one of the two ends is really closed, the other still carries data
    let alive = [&mut one, &mut two]
        .into_iter()
        .filter(|(c, s)| {
            let mut b = [0; 1];
            (&*s).write_all(b"x").is_ok() && (&*c).read_exact(&mut b).is_ok()
        })
        .count();
    assert_eq!(alive, 1);
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// The dashboard with HTTPS (a self-signed certificate made for it) and sign-in: the address is https, plain
/// HTTP is answered only for clients that cannot do HTTPS, the password signs in, a new address takes the old
/// one away and signs everyone out; the dashboard's ctl words edit a card and a setting
#[test]
fn web_dashboard_https_sign_in_and_new_address() {
    use std::io::{Read, Write};
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-webtls-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    let (wport, cport, newport) = (free_port(), free_port(), free_port());
    let settings = json!({"version": 3, "global": {"web_ui": true, "web_ui_port": wport, "web_ui_secret": "s3cr3t-s3cr3t",
            "web_ui_host": "127.0.0.1", "welcome_done": true, "web_ui_tls": "self", "web_ui_cert_names": "localhost",
            "web_ui_login": true, "web_ui_pass_hash": routedock_core::webui::hash_password("correct horse")},
        "graph": {
        "inbounds": [{"id": "a1", "name": "web", "target": "o", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": cport}}],
        "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}]}});
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let mut h = controller::spawn(path.clone()).unwrap();
    let (mut w, mut rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let vals = hello["settings"]["values"].clone();
    assert_eq!(vals["web_ui_url"], format!("https://127.0.0.1:{wport}/s3cr3t-s3cr3t/"));
    assert_eq!(vals["web_ui_tls"], json!(1));
    assert_eq!(vals["web_ui_pass_set"], json!(true));
    assert!(vals["web_ui_cert"].as_str().unwrap().contains("localhost"), "{vals}");
    let http = |req: String| {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", wport)).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    let get = |p: &str, extra: &str| http(format!("GET {p} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{extra}\r\n"));
    let post = |p: &str, body: &str, extra: &str| {
        http(format!(
            "POST {p} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nX-RouteDock: 1\r\nContent-Length: {}\r\n{extra}\r\n{body}",
            body.len()
        ))
    };
    // a browser that can do HTTPS goes there; the rest are asked to sign in
    assert!(get("/s3cr3t-s3cr3t/", "Upgrade-Insecure-Requests: 1\r\n").starts_with("HTTP/1.1 307"));
    assert!(get("/s3cr3t-s3cr3t/state", "").starts_with("HTTP/1.1 401"));
    let ok = post("/s3cr3t-s3cr3t/login", r#"{"password":"correct horse"}"#, "");
    assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
    let token = serde_json::from_str::<Value>(ok.split("\r\n\r\n").nth(1).unwrap()).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let bearer = format!("Authorization: Bearer {token}\r\n");
    let st = get("/s3cr3t-s3cr3t/state", &bearer);
    assert!(st.starts_with("HTTP/1.1 200") && st.contains("\"exits\"") && st.contains("\"log\""), "{st}");
    // "remember this device": a cookie that still signs in after a restart
    let rem = post("/s3cr3t-s3cr3t/login", r#"{"password":"correct horse","remember":true}"#, "");
    let cookie = rem
        .lines()
        .find_map(|l| l.to_ascii_lowercase().starts_with("set-cookie:").then(|| l[11..].trim().to_string()))
        .expect("a cookie");
    let jar = format!("Cookie: {}\r\n", cookie.split(';').next().unwrap());
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        if v["global"]["web_ui_sessions"].as_array().is_some_and(|a| !a.is_empty()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    h.quit(Duration::from_secs(10));
    drop(w);
    std::net::TcpListener::bind(("127.0.0.1", wport)).expect("the dashboard's port is free after quitting");
    h = controller::spawn(path.clone()).unwrap();
    (w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello again");
    let st = get("/s3cr3t-s3cr3t/state", &jar);
    assert!(st.starts_with("HTTP/1.1 200"), "remembered across a restart: {st}");
    let ok = post("/s3cr3t-s3cr3t/login", r#"{"password":"correct horse"}"#, "");
    let token = serde_json::from_str::<Value>(ok.split("\r\n\r\n").nth(1).unwrap()).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let bearer = format!("Authorization: Bearer {token}\r\n");
    // the dashboard's words: a card's port and name, a setting
    let body = json!({"args": ["card", "a1", "port", newport.to_string()]}).to_string();
    assert!(post("/s3cr3t-s3cr3t/do", &body, &bearer).starts_with("HTTP/1.1 202"));
    let body = json!({"args": ["set", "watch-exits", "on"]}).to_string();
    assert!(post("/s3cr3t-s3cr3t/do", &body, &bearer).starts_with("HTTP/1.1 202"));
    // a command that fails comes back as the page's note
    let body = json!({"args": ["test", "nothing"]}).to_string();
    assert!(post("/s3cr3t-s3cr3t/do", &body, &bearer).starts_with("HTTP/1.1 202"));
    let until = Instant::now() + Duration::from_secs(5);
    // (a page in German: the note comes in English, the app's language, and in German)
    let de = format!("{bearer}X-RouteDock-Lang: de\r\n");
    let reply = loop {
        let st = get("/s3cr3t-s3cr3t/state", &de);
        let v: Value = serde_json::from_str(st.split("\r\n\r\n").nth(1).unwrap_or("null")).unwrap_or_default();
        if v["reply"]["text"]["de"].is_string() || Instant::now() > until {
            break v["reply"].clone();
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(reply["ok"], json!(false), "{reply}");
    assert_eq!(reply["text"]["en"], json!("No card 'nothing'"), "{reply}");
    assert_eq!(reply["text"]["de"], json!("Keine Karte 'nothing'"), "{reply}");
    let run = |a: &[&str]| routedock::ctl::send(&path, &a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(run(&["card", "web", "name", "renamed"]).0, 0);
    assert_eq!(run(&["card", "renamed", "port", "0"]).0, 1, "not a port");
    assert_eq!(run(&["set", "nothing", "on"]).0, 1);
    let until = Instant::now() + Duration::from_secs(5);
    let saved = loop {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        if v["graph"]["inbounds"][0]["inbound"]["port"] == json!(newport) && v["global"]["watch_exits"] == json!(true)
            || Instant::now() > until
        {
            break v;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(saved["graph"]["inbounds"][0]["inbound"]["port"], json!(newport));
    assert_eq!(saved["graph"]["inbounds"][0]["name"], "renamed");
    assert_eq!(saved["global"]["watch_exits"], json!(true));
    // a new address: the old one is gone at once, and the sign-in with it
    ipc::send(&mut w, &json!({"cmd": "web_ui_rotate"})).unwrap();
    let v = expect(&rx, 5, |v| {
        v["ev"] == "settings" && v["settings"]["values"]["web_ui_url"].as_str().is_some_and(|u| !u.contains("s3cr3t"))
    })
    .expect("a new address");
    let url = v["settings"]["values"]["web_ui_url"].as_str().unwrap().to_string();
    let secret = url.trim_end_matches('/').rsplit('/').next().unwrap().to_string();
    assert_eq!(secret.len(), 32);
    assert!(get("/s3cr3t-s3cr3t/state", &bearer).starts_with("HTTP/1.1 404"));
    assert!(get(&format!("/{secret}/state"), &bearer).starts_with("HTTP/1.1 401"), "signed out");
    // the settings: sign-in without a password or key is refused
    let mut bad = v["settings"]["values"].clone();
    ipc::send(&mut w, &json!({"cmd": "web_ui_auth_clear", "what": "password"})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "settings" && v["settings"]["values"]["web_ui_pass_set"] == json!(false))
        .expect("cleared");
    bad["web_ui_login"] = json!(true);
    ipc::send(&mut w, &json!({"cmd": "settings_save", "values": bad})).unwrap();
    let err = expect(&rx, 5, |v| v["ev"] == "error").expect("refused");
    assert!(err["message"].as_str().unwrap().contains("password or a key file"), "{err}");
    // Settings' "Make key file": the file is written, and signs in on the page
    let key_path = home.join("made.key");
    ipc::send(&mut w, &json!({"cmd": "web_ui_key_make", "path": key_path.display().to_string()})).unwrap();
    expect(&rx, 5, |v| v["ev"] == "settings" && v["settings"]["values"]["web_ui_key_set"] == json!(true))
        .expect("a key");
    let key = std::fs::read_to_string(&key_path).unwrap();
    assert!(key.starts_with("RouteDock dashboard key\n"), "{key}");
    let body = json!({"key": key}).to_string();
    let ok = post(&format!("/{secret}/login"), &body, "");
    assert!(ok.starts_with("HTTP/1.1 200") && ok.contains("\"token\""), "{ok}");
    let wrong = json!({"key": "RouteDock dashboard key\nAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n"}).to_string();
    assert!(post(&format!("/{secret}/login"), &wrong, "").starts_with("HTTP/1.1 401"));
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// The dashboard's port: automatic moves off a port a card uses (and keeps the new one); set by hand, a port a
/// card uses is refused
#[test]
fn web_dashboard_port_reserved_or_automatic() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-webport-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    let card_port = free_port();
    let settings = json!({"version": 3, "global": {"web_ui": true, "web_ui_port": card_port, "web_ui_port_auto": true,
            "web_ui_secret": "s3cr3t-s3cr3t", "web_ui_host": "127.0.0.1", "welcome_done": true},
        "graph": {
        "inbounds": [{"id": "a1", "name": "taken", "target": "o", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": card_port}}],
        "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}]}});
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let mut vals = hello["settings"]["values"].clone();
    if vals["web_ui_port"] == json!(card_port) {
        vals = expect(&rx, 5, |v| v["ev"] == "settings" && v["settings"]["values"]["web_ui_port"] != json!(card_port))
            .expect("a new port")["settings"]["values"]
            .clone();
    }
    let port = vals["web_ui_port"].as_u64().unwrap() as u16;
    assert_ne!(port, card_port);
    assert_eq!(vals["web_ui_url"], format!("http://127.0.0.1:{port}/s3cr3t-s3cr3t/"));
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok(), "the dashboard listens on {port}");
    // (kept in the file)
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["global"]["web_ui_port"], json!(port));
    // by hand: the card's port is the card's
    let mut hand = vals.clone();
    hand["web_ui_port_auto"] = json!(false);
    hand["web_ui_port"] = json!(card_port);
    ipc::send(&mut w, &json!({"cmd": "settings_save", "values": hand})).unwrap();
    let err = expect(&rx, 5, |v| v["ev"] == "error").expect("refused");
    let msg = err["message"].as_str().unwrap();
    assert!(msg.starts_with("Dashboard port") && msg.contains("taken"), "{msg}");
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// The Routines page saves its routines as they are (one that is off too, conditions in groups); the settings carry
/// them, which are active and the networks now
#[test]
fn routines_save_keeps_the_routines() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-routines-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    std::fs::write(
        &path,
        json!({"version": 3, "global": {"welcome_done": true}, "graph": {"inbounds": [], "outbounds": []}}).to_string(),
    )
    .unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    // one that never holds (wired and offline at once), one that always does, one that looks at it
    let holds = |cond: Value| json!([{"at": "while", "cond": cond}]);
    let group = |all: bool, items: Value| json!({"if": "group", "group": {"all": all, "items": items}});
    let list = json!([
        {"id": "never", "name": "Never", "start": holds(group(true, json!([{"if": "wired"}, {"if": "offline"}]))),
         "steps": [{"do": "notify", "text": "no"}]},
        {"id": "always", "name": "Always",
         "start": holds(group(false, json!([{"if": "offline"}, {"if": "offline", "not": true}]))),
         "steps": [{"do": "notify", "text": "routine ran"}],
         "end": {"do": "steps", "steps": [{"do": "power", "on": true}]}},
        {"id": "", "name": "No id", "start": holds(json!({"if": "routine", "id": "always"})),
         "only": {"items": [{"if": "days", "days": 127}]}, "steps": []}
    ]);
    ipc::send(&mut w, &json!({"cmd": "routines_save", "routines": list})).unwrap();
    // (once the networks are looked up: Always and the one that looks at it are active, Never is not)
    let s = expect(&rx, 30, |v| {
        v["ev"] == "settings" && v["settings"]["values"]["routines_active"].as_array().is_some_and(|a| a.len() == 2)
    })
    .expect("active");
    let v = &s["settings"]["values"];
    assert!(v["routines_active"].as_array().unwrap().contains(&json!("always")), "{v}");
    assert!(v["network_links"].is_array() && v["network_now"].is_string());
    assert!(v["routines_problems"].as_array().unwrap().iter().any(|p| p.as_str().unwrap().contains("does nothing")));
    // whether an address answers, as the editor asks
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let target = listener.local_addr().unwrap().to_string();
    for (target, ok) in [(target.as_str(), true), ("udp://127.0.0.1:1", false)] {
        ipc::send(&mut w, &json!({"cmd": "reach_check", "target": target})).unwrap();
        let r = expect(&rx, 10, |v| v["ev"] == "reach").expect("an answer");
        assert!(r["ok"] == json!(ok) && r["target"] == target && r["text"].is_string(), "{r}");
    }
    h.quit(Duration::from_secs(10));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let r = &saved["global"]["routines"];
    assert_eq!(r[0]["id"], "never");
    assert_eq!(r[1]["start"][0]["cond"]["group"]["items"][1], json!({"if": "offline", "not": true}));
    assert_eq!(r[2]["id"].as_str().map(str::len), Some(8), "an id is given: {r}");
    let _ = std::fs::remove_dir_all(&home);
}

/// A routine's steps are done in order (a wait, an "if" that asks an address), what they changed goes back when its
/// state is over, after a restart too, and one without a start is run by hand
#[test]
fn a_routine_does_its_steps_and_puts_things_back() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-steps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let up = listener.local_addr().unwrap().to_string();
    let switch = |id: &str| {
        json!({"id": id, "name": id, "style": "if", "switch": true, "switch_on": false, "default": "o",
            "rules": [{"id": format!("{id}r"), "target": "o"}]})
    };
    let set = |name: &str, on: bool| json!({"do": "switch", "name": name, "on": on});
    let settings = json!({"version": 3,
        "graph": {"outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}],
            "routers": [switch("a"), switch("b"), switch("c"), switch("d")]},
        "global": {"welcome_done": true, "routines": [
            {"id": "r", "name": "Follow", "start": [{"at": "while", "cond": {"if": "switch", "name": "a"}}],
             "steps": [set("b", true), {"do": "wait", "secs": 1},
                {"do": "if", "when": {"items": [{"if": "reach", "target": up}]},
                 "then": [set("c", true)], "other": [set("d", true)]}],
             "end": {"do": "restore"}},
            {"id": "hand", "name": "By hand", "steps": [set("d", true), {"do": "stop"}, set("d", false)]}]}});
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let on = |h: &controller::Handle| -> String {
        h.quick().switches.iter().filter(|s| s.2).map(|s| s.1.clone()).collect::<Vec<_>>().join("")
    };
    let becomes = |h: &controller::Handle, want: &str| {
        let until = Instant::now() + Duration::from_secs(30);
        while on(h) != want {
            assert!(Instant::now() < until, "on: {:?}, not {want:?}", on(h));
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    ipc::send(&mut w, &json!({"cmd": "set_switch", "id": "a", "on": true})).unwrap();
    becomes(&h, "ab");
    becomes(&h, "abc");
    h.quit(Duration::from_secs(10));
    // started again: still active, and it knows how things were before it
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    ipc::send(&mut w, &json!({"cmd": "ctl", "args": ["routine", "by hand", "run"]})).unwrap();
    becomes(&h, "abcd");
    // (it may have started before this client came: the hello has the log so far)
    let started = |entries: &Value| {
        let mut all = entries.as_array().into_iter().flatten();
        all.any(|e| e["message"].as_str().is_some_and(|m| m.contains("'Follow' started")))
    };
    if !started(&hello["logs"]) {
        expect(&rx, 30, |v| v["ev"] == "log" && started(&v["entries"])).expect("active again");
    }
    // (what the one run by hand did stays)
    ipc::send(&mut w, &json!({"cmd": "set_switch", "id": "a", "on": false})).unwrap();
    becomes(&h, "d");
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// A `.routedock` file: saved under a password, shown before it is used, then in place of the settings or added.
#[test]
fn settings_files_are_shown_then_used() {
    use routedock_core::{
        config,
        setfile::{self, Content},
    };
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-setfile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let mine = home.join("missing.exe").display().to_string();
    let settings = |name: &str, exe: &str| {
        json!({"version": 3, "global": {"language": "en", "singbox_path": exe, "timeout": 77, "web_ui": false},
            "graph": {"inbounds": [{"id": "i", "name": name, "target": "d", "autostart": false,
                "inbound": {"type": "socks5", "host": "0.0.0.0", "port": 31080, "auth_enabled": true,
                    "username": "u", "password": "made up pw"}}],
                "outbounds": [{"id": "d", "name": "Out", "outbound": {"type": "trojan", "host": "exit.example",
                    "port": 443, "password": "made up too"}}]}})
    };
    let path = home.join("config.json");
    std::fs::write(&path, settings("First", &mine).to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    assert!(expect(&rx, 5, |v| v["ev"] == "hello").is_some());
    let mut say = |v: Value| ipc::send(&mut w, &v).unwrap();
    let file = |stage: &str| {
        expect(&rx, 20, |v| v["ev"] == "file" && v["stage"] == stage).unwrap_or_else(|| panic!("no file {stage}"))
    };
    let told = |ok: bool| expect(&rx, 20, |v| v["ev"] == "notice" && v["ok"] == ok).expect("a notice");
    let names = || -> Vec<String> {
        let list = saved(&path)["graph"]["inbounds"].clone();
        list.as_array().unwrap().iter().map(|n| n["name"].as_str().unwrap().to_string()).collect()
    };

    // saved: not under a short password, and nothing of it readable
    let out = home.join("mine.rdconf").display().to_string();
    say(json!({"cmd": "file_save", "kind": "settings", "path": out, "password": "short"}));
    told(false);
    assert!(!std::path::Path::new(&out).exists());
    say(json!({"cmd": "file_save", "kind": "settings", "path": out, "password": "correct horse"}));
    told(true);
    let text = std::fs::read(&out).unwrap();
    let seen = String::from_utf8_lossy(&text);
    assert!(["made up", "exit.example", "First"].iter().all(|s| !seen.contains(s)), "{seen}");

    // cut off on its way, or saved in a text editor: told at once, no password asked
    let cut = home.join("cut.rdconf");
    for bytes in [&text[..text.len() / 2], seen.as_bytes()] {
        std::fs::write(&cut, bytes).unwrap();
        say(json!({"cmd": "file_look", "path": cut.display().to_string()}));
        told(false);
    }

    // opened from outside (a second start of RouteDock): its password is asked
    let args = [routedock::ctl::OPEN_FILE.to_string(), out.clone()];
    assert_eq!(routedock::ctl::send(&path, &args).0, 0);
    let v = file("locked");
    assert_eq!((v["path"].as_str(), v["meta"]["app"].as_str()), (Some(out.as_str()), Some("RouteDock")));
    say(json!({"cmd": "file_open", "path": out, "password": "wrong horse"}));
    file("refused");
    // (nothing was opened: nothing is used)
    say(json!({"cmd": "file_apply", "how": "replace"}));
    say(json!({"cmd": "file_open", "path": out, "password": "correct horse"}));
    let v = file("ready");
    assert_eq!(
        (v["cards"].as_u64(), v["exits"].as_u64(), v["servers"].as_str()),
        (Some(1), Some(1), Some("exit.example"))
    );
    assert_eq!(v["cautions"], json!(["Other devices can connect to: First"]));

    // added: the blocks come beside the ones there are, on a free port, with their passwords
    say(json!({"cmd": "file_apply", "how": "add"}));
    told(true);
    assert_eq!(names(), ["First", "First 2"]);
    let l = config::load_from(&path).unwrap();
    let (a, b) = (&l.graph["inbounds"][0], &l.graph["inbounds"][1]);
    assert_eq!((b["inbound"]["password"].as_str(), b["autostart"].as_bool()), (Some("made up pw"), Some(false)));
    assert!(a["inbound"]["port"] != b["inbound"]["port"] && a["id"] != b["id"] && a["target"] != b["target"]);

    // in place of the settings; the file used is the one shown, and it cannot name a program to run
    let theirs = home.join("theirs.rdconf");
    let l = config::parse(&settings("Theirs", r"\\evil.example\x.exe").to_string()).unwrap();
    let what = setfile::Payload::settings(&l.global, &l.graph);
    std::fs::write(&theirs, setfile::write(Content::Settings, &what, Some("correct horse")).unwrap()).unwrap();
    let theirs_path = theirs.display().to_string();
    say(json!({"cmd": "file_open", "path": theirs_path, "password": "correct horse"}));
    file("ready");
    std::fs::write(&theirs, "changed since").unwrap();
    say(json!({"cmd": "file_apply", "how": "replace"}));
    told(true);
    assert_eq!(names(), ["Theirs"]);
    let now = saved(&path);
    assert_eq!(
        (now["global"]["singbox_path"].as_str(), now["global"]["timeout"].as_i64()),
        (Some(mine.as_str()), Some(77))
    );

    // not settings at all, and a file put away
    let other = home.join("other.json");
    std::fs::write(&other, r#"{"hello": 1}"#).unwrap();
    say(json!({"cmd": "file_look", "path": other.display().to_string()}));
    told(false);
    say(json!({"cmd": "file_open", "path": out, "password": "correct horse"}));
    file("ready");
    say(json!({"cmd": "file_close"}));
    say(json!({"cmd": "file_apply", "how": "replace"}));
    say(json!({"cmd": "file_look", "path": out}));
    file("locked");
    assert_eq!(names(), ["Theirs"]);

    // opened from outside while the app is locked: shown once it is unlocked, and using it is confirmed first
    let policy = json!({"lock_on_open": false, "idle_minutes": 0, "lock_on_os_lock": false, "grace_minutes": 0,
        "wipe_after": 0, "autostart": "prompt"});
    say(json!({"cmd": "lock_setup", "kind": "password", "text": "battery staple", "words": 12, "policy": policy}));
    assert!(expect(&rx, 20, |v| v["ev"] == "lock_phrase").is_some());
    say(json!({"cmd": "lock_now"}));
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == true).is_some());
    assert_eq!(routedock::ctl::send(&path, &args).0, 0);
    assert!(expect(&rx, 1, |v| v["ev"] == "file").is_none(), "nothing of it while locked");
    let unlock = json!({"cmd": "lock_unlock", "kind": "password", "text": "battery staple"});
    say(unlock.clone());
    file("locked");
    say(json!({"cmd": "file_open", "path": out, "password": "correct horse"}));
    file("ready");
    say(json!({"cmd": "file_apply", "how": "replace"}));
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm").is_some());
    say(unlock);
    told(true);

    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn app_lock_phone_passkey() {
    use routedock_core::seckey::passkey::mock;
    let b64 = |b: &[u8]| {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(b)
    };
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-passkey-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({
        "version": 3,
        "global": {"language": "en", "singbox_path": home.join("missing.exe").display().to_string()},
        "graph": {"inbounds": [], "outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}}]},
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    assert!(expect(&rx, 5, |v| v["ev"] == "hello").is_some());
    let policy = json!({"lock_on_open": false, "idle_minutes": 0, "lock_on_os_lock": false, "grace_minutes": 0,
        "wipe_after": 0, "autostart": "prompt"});
    let setup =
        json!({"cmd": "lock_setup", "kind": "password", "text": "correct horse", "words": 12, "policy": policy});
    ipc::send(&mut w, &setup).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_phrase").is_some());
    let pw = json!({"cmd": "lock_unlock", "kind": "password", "text": "correct horse"});

    // the phone's credential and public key added (confirmed like any change)
    let new = format!("new:{}:{}", b64(b"phone"), b64(&mock::key().unwrap()));
    ipc::send(&mut w, &json!({"cmd": "lock_add", "kind": "passkey", "text": new})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm").is_some());
    ipc::send(&mut w, &pw).unwrap();
    let state = expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["passkey_creds"][0] == b64(b"phone")).expect("added");

    // locked: a signature over the core's challenge opens it; that challenge is then used up
    ipc::send(&mut w, &json!({"cmd": "lock_now"})).unwrap();
    let locked = expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == true).expect("locked");
    let challenge = locked["lock"]["challenge"].as_str().unwrap().to_string();
    assert_eq!(challenge, state["lock"]["challenge"].as_str().unwrap(), "the same until it is tried");
    let raw = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.decode(&challenge).unwrap()
    };
    let (auth, client, sig) = mock::sign(&raw).unwrap();
    let proof = format!("{}:{}:{}:{}", b64(b"phone"), b64(&auth), b64(&client), b64(&sig));
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "passkey", "text": proof})).unwrap();
    let open = expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == false).expect("opened");
    assert_ne!(open["lock"]["challenge"].as_str().unwrap(), challenge);

    // the same signature again (a replay) is refused
    ipc::send(&mut w, &json!({"cmd": "lock_now"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == true).is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "passkey", "text": proof})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_error" && v["code"] == "wrong").is_some());
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn app_lock_second_step() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-otp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({
        "version": 3,
        "global": {"language": "en", "singbox_path": home.join("missing.exe").display().to_string()},
        "graph": {"inbounds": [], "outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}}]},
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    assert!(expect(&rx, 5, |v| v["ev"] == "hello").is_some());
    let policy = json!({"lock_on_open": false, "idle_minutes": 0, "lock_on_os_lock": false, "grace_minutes": 0,
        "wipe_after": 0, "autostart": "prompt"});
    let setup =
        json!({"cmd": "lock_setup", "kind": "password", "text": "correct horse", "words": 12, "policy": policy});
    ipc::send(&mut w, &setup).unwrap();
    let phrase = expect(&rx, 5, |v| v["ev"] == "lock_phrase").expect("phrase")["phrase"].as_str().unwrap().to_string();
    let pw = json!({"cmd": "lock_unlock", "kind": "password", "text": "correct horse"});

    // the QR code's secret, then its first code turns it on (confirmed like any change)
    ipc::send(&mut w, &json!({"cmd": "lock_otp_new"})).unwrap();
    let new = expect(&rx, 5, |v| v["ev"] == "lock_otp_new").expect("secret");
    assert!(new["uri"].as_str().unwrap().starts_with("otpauth://totp/RouteDock:"));
    let secret = routedock_core::totp::unbase32(new["secret"].as_str().unwrap()).unwrap();
    let code = |step_ahead: i64| {
        let step = routedock_core::totp::step_of(routedock_core::lock::now()) + step_ahead;
        format!("{:06}", routedock_core::totp::code_at(&secret, step))
    };
    ipc::send(&mut w, &json!({"cmd": "lock_otp_on", "code": "000000x", "when": "unlock"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm").is_some());
    ipc::send(&mut w, &pw).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_error" && v["code"] == "otp_wrong").is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_otp_on", "code": code(0), "when": "unlock"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm").is_some());
    ipc::send(&mut w, &pw).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["policy"]["otp"] == "unlock").is_some());

    // locked: the password, then the code (a wrong one is counted and asked again)
    ipc::send(&mut w, &json!({"cmd": "lock_now"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == true).is_some());
    ipc::send(&mut w, &pw).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_otp").is_some());
    let wrong = if code(1) == "123456" { "654321" } else { "123456" };
    ipc::send(&mut w, &json!({"cmd": "lock_otp", "text": wrong})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_error" && v["code"] == "wrong").is_some());
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_otp" && v["lock"]["locked"] == true).is_some());
    // (the code used to turn it on is taken: the next one)
    ipc::send(&mut w, &json!({"cmd": "lock_otp", "text": code(1)})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == false).is_some());

    // the recovery phrase skips the code; off with it confirmed by the phrase
    ipc::send(&mut w, &json!({"cmd": "lock_now"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == true).is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "recovery", "text": phrase})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == false).is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_otp_off"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm").is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "recovery", "text": phrase})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["policy"].get("otp").is_none()).is_some());
    h.quit(Duration::from_secs(10));
    routedock_core::lock::set_open(None);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn app_lock_pause() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-pause-ipc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({
        "version": 3,
        "global": {"language": "en", "singbox_path": home.join("missing.exe").display().to_string()},
        "graph": {"inbounds": [], "outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}}]},
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    assert!(expect(&rx, 5, |v| v["ev"] == "hello").is_some());
    // (locks when a window opens: what the pause stops)
    let policy = json!({"lock_on_open": true, "idle_minutes": 0, "lock_on_os_lock": false, "grace_minutes": 0,
        "wipe_after": 0, "autostart": "prompt"});
    let setup =
        json!({"cmd": "lock_setup", "kind": "password", "text": "correct horse", "words": 12, "policy": policy});
    ipc::send(&mut w, &setup).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_phrase").is_some());
    let pw = json!({"cmd": "lock_unlock", "kind": "password", "text": "correct horse"});

    // until turned back on: confirmed like a settings change; then back on
    ipc::send(&mut w, &json!({"cmd": "lock_pause", "minutes": 0})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm").is_some());
    ipc::send(&mut w, &pw).unwrap();
    assert!(
        expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["paused"] == true && v["lock"]["pause_until"] == 0).is_some()
    );
    assert!(home.join(routedock_core::lock::PAUSE_FILE).exists() || routedock_core::secret::protect("x").is_err());
    ipc::send(&mut w, &json!({"cmd": "lock_resume"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["paused"] == false).is_some());
    assert!(!home.join(routedock_core::lock::PAUSE_FILE).exists());

    // an hour (more than 30 days is cut to 30)
    ipc::send(&mut w, &json!({"cmd": "lock_pause", "minutes": 60})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm").is_some());
    ipc::send(&mut w, &pw).unwrap();
    let paused = expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["paused"] == true).expect("paused");
    let until = paused["lock"]["pause_until"].as_i64().unwrap();
    assert!((until - routedock_core::lock::now() - 3600).abs() < 30, "{until}");

    // the app restarts (the computer does not): open, still paused, the window not locked
    if routedock_core::secret::protect("x").is_ok() {
        h.quit(Duration::from_secs(10));
        drop(w);
        routedock_core::lock::set_open(None);
        let h2 = controller::spawn(path.clone()).unwrap();
        let (w2, rx2) = connect(&h2, &h2.token);
        let hello = expect(&rx2, 5, |v| v["ev"] == "hello").expect("hello");
        assert_eq!(hello["lock"]["locked"], false);
        assert_eq!(hello["lock"]["data_open"], true);
        assert_eq!(hello["lock"]["paused"], true);
        assert_eq!(hello["lock"]["pause_until"], until);
        // locking by hand ends the pause
        let mut w2 = w2;
        ipc::send(&mut w2, &json!({"cmd": "lock_now"})).unwrap();
        assert!(
            expect(&rx2, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == true && v["lock"]["paused"] == false)
                .is_some()
        );
        assert!(!home.join(routedock_core::lock::PAUSE_FILE).exists());
        h2.quit(Duration::from_secs(10));
    } else {
        h.quit(Duration::from_secs(10));
    }
    routedock_core::lock::set_open(None);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn app_lock_tray_opens_alone() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-tray-lock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({
        "version": 3,
        "global": {"language": "en", "singbox_path": home.join("missing.exe").display().to_string()},
        "graph": {"inbounds": [], "outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}}]},
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    assert!(expect(&rx, 5, |v| v["ev"] == "hello").is_some());
    let policy = json!({"lock_on_open": false, "idle_minutes": 0, "lock_on_os_lock": false, "grace_minutes": 0,
        "wipe_after": 0, "autostart": "prompt"});
    let setup =
        json!({"cmd": "lock_setup", "kind": "password", "text": "correct horse", "words": 12, "policy": policy});
    ipc::send(&mut w, &setup).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_phrase").is_some());
    let pw = json!({"cmd": "lock_unlock", "kind": "password", "text": "correct horse"});
    // every change confirmed (no grace)
    let mut change = |cmd: Value, done: &dyn Fn(&Value) -> bool| {
        ipc::send(&mut w, &cmd).unwrap();
        assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm").is_some(), "{cmd}");
        ipc::send(&mut w, &pw).unwrap();
        expect(&rx, 5, |v| v["ev"] == "lock" && done(&v["lock"])).unwrap_or_else(|| panic!("{cmd}"))
    };

    // a PIN, moved to the top; the tray offers the password first
    let added = change(json!({"cmd": "lock_add", "kind": "pin", "text": "123456", "label": "Tray"}), &|l| {
        l["slots"].as_array().unwrap().iter().any(|s| s["kind"] == "pin")
    });
    let slots = added["lock"]["slots"].as_array().unwrap().clone();
    let pin = slots.iter().find(|s| s["kind"] == "pin").unwrap()["id"].clone();
    let password = slots.iter().find(|s| s["kind"] == "password").unwrap()["id"].clone();
    let moved = change(json!({"cmd": "lock_order", "ids": [pin]}), &|l| l["slots"][0]["kind"] == "pin");
    assert_eq!(moved["lock"]["slots"].as_array().unwrap().len(), slots.len());
    let mut p2 = policy.clone();
    p2["tray_slot"] = password.clone();
    let set = change(json!({"cmd": "lock_policy", "policy": p2}), &|l| l["policy"]["tray_slot"] != json!(null));
    assert_eq!(set["lock"]["policy"]["tray_slot"], password);

    // locked: the window and the tray
    ipc::send(&mut w, &json!({"cmd": "lock_now"})).unwrap();
    assert!(
        expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == true && v["lock"]["tray_locked"] == true)
            .is_some()
    );
    // the tray's panel: locked, and only its unlock gets through
    let mut s = TcpStream::connect(("127.0.0.1", h.port)).unwrap();
    ipc::send(&mut s, &json!({"cmd": "hello", "token": h.token, "panel": true})).unwrap();
    let (tx, prx) = channel();
    let r = routedock_core::net::clone_stream(&s).unwrap();
    std::thread::spawn(move || {
        for v in ipc::messages(r) {
            if tx.send(v).is_err() {
                break;
            }
        }
    });
    let hello = expect(&prx, 5, |v| v["ev"] == "hello").expect("panel hello");
    assert_eq!(hello["state"]["locked"], true);
    assert_eq!(hello["lock"]["tray_locked"], true);
    ipc::send(&mut s, &json!({"cmd": "lock_pause", "minutes": 0})).unwrap();
    assert!(expect(&prx, 1, |v| v["ev"] == "lock_confirm").is_none(), "the panel may not pause");
    ipc::send(&mut s, &json!({"cmd": "lock_unlock", "kind": "pin", "text": "000000"})).unwrap();
    assert!(expect(&prx, 5, |v| v["ev"] == "lock_error" && v["code"] == "wrong").is_some());
    ipc::send(&mut s, &json!({"cmd": "lock_unlock", "kind": "pin", "text": "123456"})).unwrap();
    assert!(expect(&prx, 5, |v| v["ev"] == "panel" && v["state"]["locked"] == false).is_some());
    // the window still asks
    let l = expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["tray_locked"] == false).expect("tray open");
    assert_eq!(l["lock"]["locked"], true);
    ipc::send(&mut w, &json!({"cmd": "rename", "id": "d", "name": "No"})).unwrap();
    assert!(expect(&rx, 2, |v| v["ev"] == "graph").is_none(), "the window worked while locked");

    // locked again: both; the window's unlock opens the tray too
    ipc::send(&mut w, &json!({"cmd": "lock_now"})).unwrap();
    assert!(expect(&prx, 5, |v| v["ev"] == "panel" && v["state"]["locked"] == true).is_some());
    ipc::send(&mut w, &pw).unwrap();
    assert!(
        expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == false && v["lock"]["tray_locked"] == false)
            .is_some()
    );
    h.quit(Duration::from_secs(10));
    routedock_core::lock::set_open(None);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_restart_opens_the_window_that_was_open() {
    let args = |a: &str, window: bool| {
        controller::app_args(a.split_whitespace().map(String::from).collect(), window).join(" ")
    };
    assert_eq!(args("--background --hidden --restart", false), "--background --hidden");
    assert_eq!(args("--background --hidden", true), "--hidden --foreground");
    assert_eq!(args("--foreground --do card c n --key k --logs", true), "--logs --foreground");
    assert_eq!(args("--home x --adopt y", false), "");
}

/// Each command `routedock-ctl --help` lists is one the core knows (whatever it answers to names that are not there).
#[test]
fn every_listed_command_is_known() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    let settings = json!({"version": 3, "global": {"language": "en", "singbox_path": "C:/none.exe"},
        "graph": {"inbounds": [], "routers": [], "outbounds": []}});
    std::fs::write(&path, settings.to_string()).unwrap();
    std::fs::write(home.join("none"), "{}").unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn_with(path.clone(), Default::default()).unwrap();
    let usage = routedock::ctl::usage();
    let ask = |line: &str| {
        let word = |w: &str| if w.contains('<') { "none".into() } else { w.split('|').next().unwrap().to_string() };
        let args: Vec<String> = line.replace("<new name>", "<name>").split_whitespace().map(word).collect();
        routedock::ctl::send(&path, &args)
    };
    for (what, _) in routedock_core::cli::CTL.parts[0].rows {
        let help = *what == routedock_core::cli::HELP.0;
        assert_eq!(ask(what).1 == usage, help, "{what}");
    }
    assert_eq!(ask("dance"), (1, usage.clone()));
    assert_eq!(ask("help"), (0, usage));
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn desktop_shortcuts_do_one_thing_and_ask_when_locked() {
    use routedock_core::shortcut::{Kind, Shortcut};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-shortcuts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let desktop = home.join("Desktop");
    std::fs::create_dir_all(&desktop).unwrap();
    let settings = json!({
        "version": 3,
        "global": {"language": "en", "singbox_path": home.join("missing.exe").display().to_string(),
            "routines": [{"id": "r1", "name": "Evening", "enabled": false, "steps": []}]},
        "graph": {
            "inbounds": [{"id": "c1", "name": "Card", "inbound": {"type": "http", "host": "127.0.0.1", "port": 1}}],
            "routers": [{"id": "s1", "name": "Work", "style": "if", "switch": true, "switch_on": false,
                "rules": [{"id": "x", "target": "d"}], "default": "d"}],
            "outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}}],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let (told, notes) = channel::<String>();
    let told = std::sync::Mutex::new(told);
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let a = asked.clone();
    let hooks = controller::Hooks {
        notify: std::sync::Arc::new(move |t: &str| drop(told.lock().unwrap().send(t.to_string()))),
        ask: std::sync::Arc::new(move || {
            let _ = a.fetch_add(1, Ordering::SeqCst);
        }),
        desktop: Some(desktop.clone()),
        ..Default::default()
    };
    let h = controller::spawn_with(path.clone(), hooks).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    let head = |key: &str| {
        let nodes = hello["canvas"]["nodes"].as_array().unwrap();
        let n = nodes.iter().find(|n| n["key"] == key).unwrap();
        n["menu"]["head"].as_array().unwrap().iter().any(|e| e["action"] == "shortcut")
    };
    assert!(head("c1") && head("s1") && !head("d"));

    let open = |kind: &str, id: &str, name: &str| {
        let (code, _) = routedock::ctl::send(&path, &Shortcut::new(kind, id, name).unwrap().args());
        assert_eq!(code, 0);
    };
    let note = |has: &str| {
        let t = notes.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| panic!("no notice: {has}"));
        assert!(t.contains(has), "{t}");
    };
    let quiet = || assert!(notes.recv_timeout(Duration::from_millis(300)).is_err());
    let on = || h.quick().switches.iter().any(|s| s.0 == "s1" && s.2);
    // open: done at once, under the name the block has now
    open("switch", "s1", "Old name");
    note("'Work' on");
    assert!(on());
    open("switch", "gone", "Old name");
    note("'Old name'");
    open("routine", "r1", "");
    note("Evening");
    assert_eq!(asked.load(Ordering::SeqCst), 0);

    #[cfg(windows)]
    {
        ipc::send(&mut w, &json!({"cmd": "shortcut_make", "kind": "routine", "id": "r1"})).unwrap();
        let is_made = |v: &Value| v["ev"] == "error" || v["message"].as_str().is_some_and(|m| m.contains("desktop"));
        let made = expect(&rx, 10, is_made).expect("made");
        assert!(made["message"].as_str().unwrap().contains("Run Evening"), "{made}");
        ipc::send(&mut w, &json!({"cmd": "node_action", "key": "s1", "action": "shortcut"})).unwrap();
        assert!(expect(&rx, 10, |v| v["ev"] == "info").is_some());
        let args = routedock_core::progicon::shortcut_args(&desktop.join("Work on or off.lnk")).unwrap();
        assert!(args.starts_with(r#""--do" "switch" "s1" "Work""#), "{args}");
        assert!(desktop.join("Run Evening.lnk").exists());
        // its icon says whether the switch is on
        let icon = |on: bool| {
            let want = routedock_core::shortcut::icon(Kind::Switch, on);
            let lnk = desktop.join("Work on or off.lnk");
            let end = Instant::now() + Duration::from_secs(8);
            let mut now = None;
            while Instant::now() < end && now != Some(want) {
                std::thread::sleep(Duration::from_millis(50));
                now = routedock_core::progicon::shortcut_icon(&lnk).map(|i| i.1);
            }
            assert_eq!(now, Some(want));
        };
        icon(true);
        open("switch", "s1", "");
        note("'Work' off");
        icon(false);
        open("switch", "s1", "");
        note("'Work' on");
        icon(true);
    }

    let policy = json!({"lock_on_open": false, "idle_minutes": 0, "lock_on_os_lock": false, "grace_minutes": 0,
        "wipe_after": 0, "autostart": "prompt"});
    let setup =
        json!({"cmd": "lock_setup", "kind": "password", "text": "correct horse", "words": 12, "policy": policy});
    ipc::send(&mut w, &setup).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_phrase").is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_now"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["tray_locked"] == true).is_some());

    // locked: nothing is done, a window is asked for
    open("switch", "s1", "Old name");
    quiet();
    assert!(on() && asked.load(Ordering::SeqCst) == 1);
    let ask = || {
        let mut s = TcpStream::connect(("127.0.0.1", h.port)).unwrap();
        ipc::send(&mut s, &json!({"cmd": "hello", "token": h.token, "panel": true, "ask": true})).unwrap();
        let (tx, arx) = channel();
        let r = routedock_core::net::clone_stream(&s).unwrap();
        std::thread::spawn(move || {
            for v in ipc::messages(r) {
                if tx.send(v).is_err() {
                    break;
                }
            }
        });
        (s, arx)
    };
    let (mut s, arx) = ask();
    let hello = expect(&arx, 5, |v| v["ev"] == "hello").expect("ask hello");
    assert_eq!(hello["ask"], Shortcut::new("switch", "s1", "Work").unwrap().text());
    // (it can do nothing by itself)
    ipc::send(&mut s, &json!({"cmd": "set_switch", "id": "s1", "on": false})).unwrap();
    ipc::send(&mut s, &json!({"cmd": "lock_unlock", "kind": "password", "text": "not it"})).unwrap();
    assert!(expect(&arx, 5, |v| v["ev"] == "lock_error" && v["code"] == "wrong").is_some());
    quiet();
    assert!(on());
    let pw = json!({"cmd": "lock_unlock", "kind": "password", "text": "correct horse"});
    ipc::send(&mut s, &pw).unwrap();
    assert!(expect(&arx, 5, |v| v["ev"] == "ask_done").is_some());
    note("'Work' off");
    assert!(!on());
    // and all is as locked as before: the same way again does nothing more
    ipc::send(&mut s, &json!({"cmd": "lock_state"})).unwrap();
    let l = expect(&arx, 5, |v| v["ev"] == "lock").unwrap();
    assert!(l["lock"]["tray_locked"] == true && l["lock"]["locked"] == true, "{l}");
    ipc::send(&mut s, &pw).unwrap();
    assert!(expect(&arx, 5, |v| v["ev"] == "ask_done").is_some());
    quiet();

    // another one while it asks: told, and no second window
    open("routine", "r1", "");
    let told = expect(&arx, 5, |v| v["ev"] == "ask").expect("told");
    assert!(told["text"].as_str().unwrap().contains("Evening"));
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    // given up: unlocking later does not do it after all
    let _ = s.shutdown(std::net::Shutdown::Both);
    drop((s, arx));
    std::thread::sleep(Duration::from_millis(300));
    let (mut s, arx) = ask();
    assert_eq!(expect(&arx, 5, |v| v["ev"] == "hello").unwrap()["ask"], "");
    ipc::send(&mut s, &pw).unwrap();
    assert!(expect(&arx, 5, |v| v["ev"] == "ask_done").is_some());
    quiet();

    // with a key file: done without asking, all as locked as before; one that is not right asks, and is no try
    let (right, wrong) = (home.join("right.key"), home.join("wrong.key"));
    routedock_core::lock::new_keyfile(&right).unwrap();
    routedock_core::lock::new_keyfile(&wrong).unwrap();
    let lock_dir = path.parent().unwrap();
    let mut vault = routedock_core::lock::Vault::load(lock_dir).unwrap();
    let secret = |kind: &str, text: &str| routedock_core::lock::Secret::of(kind, text).unwrap();
    let keys = vault.open(&secret("password", "correct horse")).ok().unwrap();
    vault.add(&keys, &secret("keyfile", &right.display().to_string()), "", false).unwrap();
    vault.save(lock_dir).unwrap();
    let with_key = |file: &std::path::Path| {
        let key = Some(file.display().to_string());
        let s = Shortcut { key, ..Shortcut::new("switch", "s1", "").unwrap() };
        assert_eq!(routedock::ctl::send(&path, &s.args()).0, 0);
    };
    with_key(&right);
    note("'Work' on");
    assert!(expect(&arx, 1, |v| v["ev"] == "ask").is_none());
    for file in [&wrong, &home.join("no such file")] {
        with_key(file);
        assert!(expect(&arx, 5, |v| v["ev"] == "ask").is_some());
        quiet();
        assert!(on());
    }
    assert_eq!(routedock_core::lock::Vault::load(lock_dir).unwrap().wait_left(routedock_core::lock::now()), 0);
    // (the one that asks now is given up)
    ipc::send(&mut s, &pw).unwrap();
    assert!(expect(&arx, 5, |v| v["ev"] == "ask_done").is_some());
    note("'Work' off");

    // unlocked in the window while it asks: done, the asking window goes
    open("switch", "s1", "");
    ipc::send(&mut w, &pw).unwrap();
    assert!(expect(&arx, 5, |v| v["ev"] == "ask_done").is_some());
    note("'Work' on");
    h.quit(Duration::from_secs(10));

    // started for it with the settings still closed: they are opened, and the action done
    routedock_core::lock::set_open(None);
    let (told, notes) = channel::<String>();
    let told = std::sync::Mutex::new(told);
    let hooks = controller::Hooks {
        notify: std::sync::Arc::new(move |t: &str| drop(told.lock().unwrap().send(t.to_string()))),
        ..Default::default()
    };
    let h = controller::spawn_with(path.clone(), hooks).unwrap();
    h.shortcut(Shortcut { kind: Kind::Switch, id: "s1".into(), name: "From the file".into(), key: None });
    let mut s = TcpStream::connect(("127.0.0.1", h.port)).unwrap();
    ipc::send(&mut s, &json!({"cmd": "hello", "token": h.token, "panel": true, "ask": true})).unwrap();
    let mut msgs = ipc::messages(routedock_core::net::clone_stream(&s).unwrap());
    let hello = msgs.next().unwrap();
    assert!(hello["ask"].as_str().unwrap().contains("From the file"), "{}", hello["ask"]);
    ipc::send(&mut s, &pw).unwrap();
    assert!(msgs.any(|v| v["ev"] == "ask_done"));
    let said = notes.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(said.contains("'Work' turned off"), "{said}");
    assert!(notes.recv_timeout(Duration::from_millis(300)).is_err(), "told twice");
    h.quit(Duration::from_secs(10));
    routedock_core::lock::set_open(None);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn app_lock_locks_confirms_and_opens() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-lock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({
        "version": 3,
        "global": {"language": "en", "singbox_path": home.join("missing.exe").display().to_string()},
        "graph": {
            "inbounds": [{"id": "c1", "name": "secretcard", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": free_port(), "auth_enabled": true, "username": "u", "password": "hunter22"}, "target": "d"},
                {"id": "c2", "name": "server", "inbound": {"type": "trojan", "host": "127.0.0.1", "port": free_port(), "srv_password": "srvsecret"}, "target": "d"}],
            "outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}}],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    routedock_core::profiles::save(&routedock_core::profiles::dir_of(&path), "Work", &json!({"x": "profilesecret"}))
        .unwrap();
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    assert_eq!(hello["lock"]["enabled"], false);
    // (the hand-written plain secrets are saved sealed right after loading)
    let no_secrets = |text: &str| !text.contains("hunter22") && !text.contains("srvsecret");
    assert!(no_secrets(&std::fs::read_to_string(&path).unwrap()));

    // on: a short password is refused, then the recovery phrase is shown once
    let policy = json!({"lock_on_open": false, "idle_minutes": 0, "lock_on_os_lock": false, "grace_minutes": 0,
        "wipe_after": 0, "autostart": "prompt"});
    ipc::send(
        &mut w,
        &json!({"cmd": "lock_setup", "kind": "password", "text": "short", "words": 12, "policy": policy}),
    )
    .unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_error" && v["code"] == "password_short").is_some());
    ipc::send(
        &mut w,
        &json!({"cmd": "lock_setup", "kind": "password", "text": "correct horse", "words": 12, "policy": policy}),
    )
    .unwrap();
    let phrase = expect(&rx, 5, |v| v["ev"] == "lock_phrase").expect("phrase")["phrase"].as_str().unwrap().to_string();
    assert_eq!(phrase.split(' ').count(), 12);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(routedock_core::lock::is_sealed(&text) && !text.contains("secretcard") && no_secrets(&text));
    let profile = std::fs::read_dir(routedock_core::profiles::dir_of(&path)).unwrap().next().unwrap().unwrap().path();
    assert!(!std::fs::read_to_string(profile).unwrap().contains("profilesecret"));

    // locked: the window's commands wait, a wrong password is counted
    ipc::send(&mut w, &json!({"cmd": "lock_now"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == true).is_some());
    ipc::send(&mut w, &json!({"cmd": "rename", "key": "c1", "name": "renamed"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == true).is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "password", "text": "wrong horse"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_error" && v["code"] == "wrong").is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "password", "text": "correct horse"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == false).is_some());

    // a change asks for a confirmation (no grace here), then runs
    ipc::send(&mut w, &json!({"cmd": "rename", "key": "c1", "name": "renamed"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm" && v["admin"] == false).is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "password", "text": "correct horse"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "graph").is_some());

    // ctl only reads while locked
    ipc::send(&mut w, &json!({"cmd": "lock_now"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == true).is_some());
    ipc::send(&mut w, &json!({"cmd": "ctl", "args": ["stop", "renamed"]})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "ctl" && v["ok"] == false).is_some());
    ipc::send(&mut w, &json!({"cmd": "ctl", "args": ["status"]})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "ctl" && v["ok"] == true).is_some());

    // a restart: nothing is read until it opens (here with the recovery phrase); then the window starts over
    h.quit(Duration::from_secs(10));
    drop(w);
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    let hello = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello");
    assert_eq!(hello["lock"]["locked"], true);
    assert_eq!(hello["lock"]["data_open"], false);
    assert!(hello["cards"].as_array().unwrap().is_empty());
    assert_eq!(hello["lock"]["kinds"], json!(["password", "recovery"]));
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "recovery", "text": phrase.to_uppercase()})).unwrap();
    let again = expect(&rx, 5, |v| v["ev"] == "hello").expect("hello again");
    assert_eq!(again["cards"][0]["name"], "renamed");

    // a key file made here, and a trusted network that is not this one: confirmed like any change
    let keyfile = home.join("RouteDock.key");
    let add = json!({"cmd": "lock_add", "kind": "keyfile", "text": keyfile.display().to_string(), "make": true});
    ipc::send(&mut w, &add).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm").is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "password", "text": "correct horse"})).unwrap();
    let added =
        expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["kinds"].as_array().unwrap().contains(&json!("keyfile")));
    assert!(added.is_some() && keyfile.is_file());
    let rules = json!({"gateway_mac": "02:00:5e:10:00:01", "ip_range": "", "ssid": "", "dns_suffix": ""}).to_string();
    ipc::send(&mut w, &json!({"cmd": "lock_add", "kind": "network", "text": rules})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm").is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "password", "text": "correct horse"})).unwrap();
    let with_net = expect(&rx, 5, |v| {
        v["ev"] == "lock" && v["lock"]["slots"].as_array().unwrap().iter().any(|s| s["kind"] == "network")
    })
    .expect("network slot");
    let net = with_net["lock"]["slots"].as_array().unwrap().iter().find(|s| s["kind"] == "network").unwrap().clone();
    assert_eq!((net["admin"].clone(), net["net"].clone()), (json!(false), json!("02:00:5e:10:00:01")));
    assert!(!with_net["lock"]["kinds"].as_array().unwrap().contains(&json!("network")), "not typed in");
    // a bad condition is refused
    let bad = json!({"gateway_mac": "nope"}).to_string();
    ipc::send(&mut w, &json!({"cmd": "lock_add", "kind": "network", "text": bad})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm").is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "password", "text": "correct horse"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_error" && v["code"] == "net_mac").is_some());
    // the key file opens it; a file that is not there says so
    ipc::send(&mut w, &json!({"cmd": "lock_now"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == true).is_some());
    let missing = home.join("nothing.key").display().to_string();
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "keyfile", "text": missing})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_error" && v["code"] == "keyfile_read").is_some());
    ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "keyfile", "text": keyfile.display().to_string()}))
        .unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["locked"] == false).is_some());
    // the networks now, for the form
    ipc::send(&mut w, &json!({"cmd": "lock_net_look"})).unwrap();
    let look = expect(&rx, 30, |v| v["ev"] == "lock_net" && v["suggest"].is_object()).expect("networks");
    let (h, w, rx) = match look["facts"]["ips"][0].as_str() {
        // this PC's own address as the trusted network: after a restart the data opens by itself, the window
        // stays locked (no address, as in some sandboxes: not tried)
        Some(ip) => {
            let rules = json!({"ip_range": ip}).to_string();
            ipc::send(&mut w, &json!({"cmd": "lock_add", "kind": "network", "text": rules})).unwrap();
            assert!(expect(&rx, 5, |v| v["ev"] == "lock_confirm").is_some());
            ipc::send(&mut w, &json!({"cmd": "lock_unlock", "kind": "password", "text": "correct horse"})).unwrap();
            assert!(
                expect(&rx, 5, |v| v["ev"] == "lock"
                    && v["lock"]["slots"].as_array().unwrap().iter().filter(|s| s["kind"] == "network").count() == 2)
                .is_some()
            );
            h.quit(Duration::from_secs(10));
            drop(w);
            routedock_core::lock::set_open(None);
            let h = controller::spawn(path.clone()).unwrap();
            let (w, rx) = connect(&h, &h.token);
            let opened =
                expect(&rx, 30, |v| v["ev"] == "hello" && v["lock"]["data_open"] == true).expect("opened alone");
            assert_eq!(opened["lock"]["locked"], true, "the window still asks");
            assert_eq!(opened["cards"][0]["name"], "renamed");
            (h, w, rx)
        }
        None => (h, w, rx),
    };
    let mut w = w;

    // off: an admin's way again; the files are plain again
    ipc::send(&mut w, &json!({"cmd": "lock_disable", "kind": "password", "text": "correct horse"})).unwrap();
    assert!(expect(&rx, 5, |v| v["ev"] == "lock" && v["lock"]["enabled"] == false).is_some());
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("renamed") && no_secrets(&text), "plain again, but for the secrets");
    let l = routedock_core::config::load_from(&path).unwrap();
    assert_eq!(l.graph["inbounds"][1]["inbound"]["srv_password"], "srvsecret");
    assert!(!routedock_core::lock::enabled_in(&home));
    assert_eq!(
        routedock_core::profiles::load(&routedock_core::profiles::dir_of(&path), "Work").unwrap()["x"],
        "profilesecret"
    );
    h.quit(Duration::from_secs(10));
    routedock_core::lock::set_open(None);
    let _ = std::fs::remove_dir_all(&home);
}

/// The tray icon's look follows RouteDock's switch: grey ("off") while it is off, back to "ok" when it is on.
#[test]
fn the_tray_look_follows_the_switch() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-look-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let path = home.join("config.json");
    std::fs::write(&path, json!({"version": 3, "graph": {"inbounds": [], "outbounds": []}}).to_string()).unwrap();
    let (tx, rx) = channel();
    let tx = std::sync::Mutex::new(tx);
    let look = std::sync::Arc::new(move |l: &str| {
        let _ = tx.lock().unwrap().send(l.to_string());
    });
    let h = controller::spawn_with(path.clone(), controller::Hooks { look, ..Default::default() }).unwrap();
    let wait_for = |want: &str| {
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            if rx.recv_timeout(Duration::from_millis(200)).is_ok_and(|l| l == want) {
                return true;
            }
        }
        false
    };
    h.tray(json!({"cmd": "home_power", "on": false}));
    assert!(wait_for("off"), "switched off: grey");
    h.tray(json!({"cmd": "home_power", "on": true}));
    assert!(wait_for("ok"), "switched on again");
    h.quit(Duration::from_secs(5));
    let _ = std::fs::remove_dir_all(&home);
}

/// A prefab: made of blocks, put on the board, changed from one copy, undone, deleted. And files of a profile, a
/// snippet and a prefab, with a password or without: saved, opened, kept.
#[test]
fn prefabs_and_files_to_share() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-share-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({"version": 3,
        "global": {"language": "en", "singbox_path": home.join("missing.exe").display().to_string(), "web_ui": false},
        "graph": {"inbounds": [], "outbounds": [
            {"id": "s", "name": "Server", "pos": [0, 0], "outbound": {"type": "trojan", "host": "one.example", "port": 443, "password": "made up pw"}},
            {"id": "d", "name": "Out", "pos": [300, 0], "outbound": {"type": "direct"}}]}});
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path.clone()).unwrap();
    let (mut w, rx) = connect(&h, &h.token);
    assert!(expect(&rx, 5, |v| v["ev"] == "hello").is_some());
    let mut say = |v: Value| ipc::send(&mut w, &v).unwrap();
    // the board's groups, once `f` is so
    let groups = |what: &str, f: &dyn Fn(&[Value]) -> bool| -> Vec<Value> {
        let v = expect(&rx, 10, |v| v["ev"] == "graph" && f(v["canvas"]["groups"].as_array().unwrap()));
        v.unwrap_or_else(|| panic!("{what}"))["canvas"]["groups"].as_array().unwrap().clone()
    };
    let states = |g: &[Value]| -> Vec<String> {
        g.iter().map(|x| x["prefab"]["state"].as_str().unwrap_or("-").to_string()).collect()
    };
    let kept = |n: usize| {
        let v = expect(&rx, 10, |v| v["ev"] == "prefabs" && v["list"].as_array().unwrap().len() == n);
        v.unwrap_or_else(|| panic!("{n} prefabs"))["list"].clone()
    };
    let file = |stage: &str| {
        expect(&rx, 20, |v| v["ev"] == "file" && v["stage"] == stage).unwrap_or_else(|| panic!("no file {stage}"))
    };
    let told = |ok: bool| expect(&rx, 20, |v| v["ev"] == "notice" && v["ok"] == ok).expect("a notice");
    let hosts = || -> Vec<String> {
        let list = saved(&path)["graph"]["outbounds"].clone();
        let host = |n: &Value| n["outbound"]["host"].as_str().unwrap_or("").to_string();
        list.as_array().unwrap().iter().map(host).filter(|h| h.contains("example")).collect()
    };

    say(json!({"cmd": "prefab_make", "keys": ["s"]}));
    assert!(expect(&rx, 5, |v| v["ev"] == "error").is_some());
    say(json!({"cmd": "prefab_make", "keys": ["s", "d"]}));
    let g = groups("made", &|g| g.len() == 1 && states(g) == ["same"]);
    let (first, id) = (g[0]["id"].clone(), g[0]["prefab"]["id"].clone());
    assert!(g[0]["prefab"].get("ids").is_none());
    assert_eq!(kept(1)[0]["id"], id);
    assert!(!std::fs::read_to_string(home.join("prefabs.json")).unwrap().contains("made up pw"));
    say(json!({"cmd": "add", "what": "prefab", "type": id, "x": 0, "y": 600}));
    let g = groups("a copy", &|g| states(g) == ["same", "same"]);
    let second = g.iter().find(|x| x["id"] != first).unwrap()["id"].clone();
    assert_eq!(hosts(), ["one.example", "one.example"]);

    // changed in one, applied to both; one undo takes both and the prefab back
    let graph = saved(&path)["graph"].clone();
    let of = |g: &Value, i: usize| g["outbounds"][i]["id"].as_str().unwrap().to_string();
    let mut copy = (0..4).filter(|&i| graph["outbounds"][i]["outbound"]["type"] == "trojan").map(|i| of(&graph, i));
    let copy = copy.find(|i| i != "s").unwrap();
    say(json!({"cmd": "edit_open", "id": copy}));
    assert!(expect(&rx, 5, |v| v["ev"] == "form").is_some());
    say(json!({"cmd": "edit_save", "id": copy, "values": {"outbound.host": "two.example"}}));
    groups("a changed copy", &|g| states(g).iter().filter(|s| *s == "changed").count() == 1);
    say(json!({"cmd": "prefab_apply", "id": second}));
    groups("applied", &|g| states(g) == ["same", "same"]);
    assert_eq!(hosts(), ["two.example", "two.example"]);
    say(json!({"cmd": "undo"}));
    groups("undone", &|g| states(g).iter().filter(|s| *s == "changed").count() == 1);
    say(json!({"cmd": "redo"}));
    groups("redone", &|g| states(g) == ["same", "same"]);
    assert_eq!(hosts(), ["two.example", "two.example"]);

    // to a file without a password: nothing secret in it; a short password is none
    let at = |name: &str| home.join(name).display().to_string();
    say(json!({"cmd": "file_new", "kind": "prefab", "what": id}));
    let v = file("new");
    assert_eq!((v["sealed"].as_bool(), v["secrets"].as_bool()), (Some(false), Some(true)));
    assert_eq!((v["exits"].as_u64(), v["servers"].as_str()), (Some(2), Some("two.example")));
    assert!(v["name"].as_str().unwrap().ends_with(".rdprefab"));
    let title = v["title"].clone();
    let save = |kind: &str, what: &Value, title: &Value, path: &str, password: &str| json!({"cmd": "file_save", "kind": kind, "what": what, "title": title, "path": path, "password": password});
    let (open, sealed) = (at("open.rdprefab"), at("sealed.rdprefab"));
    say(save("prefab", &id, &title, &open, "short"));
    told(false);
    say(save("prefab", &id, &title, &open, ""));
    told(true);
    let what = routedock_core::setfile::read(&std::fs::read(&open).unwrap(), None).unwrap();
    let text = serde_json::to_string(&what).unwrap();
    assert!(text.contains("two.example") && !text.contains("made up pw") && !text.contains("dpapi"), "{text}");
    say(save("prefab", &id, &title, &sealed, "correct horse"));
    told(true);
    assert!(!String::from_utf8_lossy(&std::fs::read(&sealed).unwrap()).contains("two.example"));

    // opened: it is there already, so it can take its place (the passwords stay) or come beside it
    say(json!({"cmd": "file_look", "path": open}));
    let v = file("ready");
    assert_eq!((v["kind"].as_str(), v["there"].as_bool()), (Some("prefab"), Some(true)));
    say(json!({"cmd": "file_apply", "how": "replace"}));
    told(true);
    assert_eq!(hosts(), ["two.example", "two.example"]);
    let l = routedock_core::config::load_from(&path).unwrap();
    let pw = |n: &Value| n["outbound"]["type"] != "trojan" || n["outbound"]["password"] == "made up pw";
    assert!(l.graph["outbounds"].as_array().unwrap().iter().all(pw));
    say(json!({"cmd": "file_look", "path": sealed}));
    assert_eq!(file("locked")["kind"], "prefab");
    say(json!({"cmd": "file_open", "path": sealed, "password": "correct horse"}));
    file("ready");
    say(json!({"cmd": "file_apply", "how": "add"}));
    let list = kept(2);
    assert!(list[0]["id"] != list[1]["id"] && list[0]["name"] != list[1]["name"]);

    // deleted: its copies are ordinary groups, until that is undone
    say(json!({"cmd": "prefab_delete", "prefab": id}));
    groups("ordinary", &|g| states(g) == ["-", "-"]);
    say(json!({"cmd": "undo"}));
    groups("copies again", &|g| states(g) == ["same", "same"]);
    say(json!({"cmd": "prefab_detach", "id": second}));
    groups("one follows", &|g| states(g).iter().filter(|s| *s == "same").count() == 1);

    // a snippet: into the list, or on the board
    say(json!({"cmd": "snippet_save", "keys": ["s", "d"]}));
    let v = expect(&rx, 10, |v| v["ev"] == "snippets").unwrap();
    let title = v["list"][0].clone();
    let snip = at("a.rdsnippet");
    say(save("snippet", &json!(0), &json!("another"), &snip, ""));
    told(false);
    say(save("snippet", &json!(0), &title, &snip, ""));
    told(true);
    say(json!({"cmd": "file_look", "path": snip}));
    file("ready");
    say(json!({"cmd": "file_apply", "how": "add"}));
    let v = expect(&rx, 10, |v| v["ev"] == "snippets").unwrap();
    assert_eq!(v["list"], json!([title, title]));
    let before = hosts().len();
    say(json!({"cmd": "file_look", "path": snip}));
    file("ready");
    say(json!({"cmd": "file_apply", "how": "insert"}));
    told(true);
    assert_eq!(hosts().len(), before + 1);

    // a profile: always under a password, with its blocks' own; added beside the one of that name
    say(json!({"cmd": "profile_save", "name": "Work"}));
    assert!(expect(&rx, 10, |v| v["ev"] == "profiles" && v["profiles"]["current"] == "Work").is_some());
    say(json!({"cmd": "file_new", "kind": "profile", "what": "Work"}));
    assert_eq!(file("new")["sealed"], true);
    let prof = at("w.rdprofile");
    say(save("profile", &json!("Work"), &json!("Work"), &prof, ""));
    told(false);
    say(save("profile", &json!("Work"), &json!("Work"), &prof, "correct horse"));
    told(true);
    say(json!({"cmd": "file_open", "path": prof, "password": "correct horse"}));
    file("ready");
    say(json!({"cmd": "file_apply", "how": "add"}));
    let v = expect(&rx, 10, |v| v["ev"] == "profiles").unwrap();
    assert_eq!(
        (v["profiles"]["list"].clone(), v["profiles"]["current"].as_str()),
        (json!(["Work", "Work 2"]), Some("Work"))
    );
    // another board, then that one: a copy on it follows what became of the prefab meanwhile
    say(json!({"cmd": "file_look", "path": open}));
    file("ready");
    say(json!({"cmd": "file_apply", "how": "replace"}));
    told(true);
    say(json!({"cmd": "profile_load", "name": "Work 2"}));
    groups("caught up", &|g| states(g).iter().filter(|s| *s == "same").count() == 1);

    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// A controller without cards that run: Direct, another exit, a router and a card, with the window's side of it.
fn quiet_board(name: &str) -> (controller::Handle, TcpStream, Receiver<Value>, PathBuf) {
    let home = std::env::temp_dir().join(format!("routedock-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let settings = json!({
        "version": 3,
        "global": {"language": "en", "singbox_path": home.join("missing.exe").display().to_string()},
        "graph": {
            "inbounds": [{"id": "a", "name": "A", "inbound": {"type": "socks5", "host": "127.0.0.1", "port": 1080}, "target": null}],
            "outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}},
                {"id": "e", "name": "Other", "outbound": {"type": "direct"}}],
            "routers": [{"id": "r", "name": "R", "rules": [{"id": "x", "name": "kr", "match": {"geoip": ["kr"]}, "target": "e"}], "default": "d"}],
        },
    });
    let path = home.join("config.json");
    std::fs::write(&path, settings.to_string()).unwrap();
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let h = controller::spawn(path).unwrap();
    let (w, rx) = connect(&h, &h.token);
    assert!(expect(&rx, 5, |v| v["ev"] == "hello").is_some());
    (h, w, rx, home)
}

#[test]
fn a_change_not_confirmed_is_put_back_in_the_window() {
    let _serial = serial();
    let (h, mut w, rx, home) = quiet_board("refused");
    let mut say = |v: Value| ipc::send(&mut w, &v).unwrap();
    let policy = json!({"lock_on_open": false, "idle_minutes": 0, "lock_on_os_lock": false, "grace_minutes": 0,
        "wipe_after": 0, "autostart": "prompt"});
    say(json!({"cmd": "lock_setup", "kind": "password", "text": "correct horse", "words": 12, "policy": policy}));
    assert!(expect(&rx, 20, |v| v["ev"] == "lock_phrase").is_some());
    let asked = |rx: &Receiver<Value>| assert!(expect(rx, 5, |v| v["ev"] == "lock_confirm").is_some());
    let has = |v: &Value, key: &str| v["canvas"]["nodes"].as_array().unwrap().iter().any(|n| n["key"] == key);
    let unlock = json!({"cmd": "lock_unlock", "kind": "password", "text": "correct horse"});

    // given up: told so, and the board comes again with the block
    say(json!({"cmd": "delete", "keys": ["d"], "links": []}));
    asked(&rx);
    say(json!({"cmd": "lock_cancel"}));
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_refused").is_some());
    let g = expect(&rx, 5, |v| v["ev"] == "graph").expect("the board as it is");
    assert!(has(&g, "d") && has(&g, "e"));
    // locked while it asked: the same, once it is unlocked
    say(json!({"cmd": "delete", "keys": ["d"], "links": []}));
    asked(&rx);
    say(json!({"cmd": "lock_now"}));
    assert!(expect(&rx, 5, |v| v["ev"] == "lock_refused").is_some());
    // (nothing of the board while locked: with the unlock)
    assert!(expect(&rx, 1, |v| v["ev"] == "graph").is_none());
    say(unlock.clone());
    assert!(expect(&rx, 20, |v| v["ev"] == "lock" && v["lock"]["locked"] == false).is_some());
    assert!(has(&expect(&rx, 5, |v| v["ev"] == "graph").unwrap(), "d"));

    // several commands wait for one confirmation: all of them are done
    say(json!({"cmd": "rename", "key": "a", "name": "Renamed"}));
    asked(&rx);
    say(json!({"cmd": "delete", "keys": ["e"], "links": []}));
    asked(&rx);
    say(unlock);
    let g = expect(&rx, 20, |v| v["ev"] == "graph" && !has(v, "e")).expect("deleted");
    assert!(g["canvas"]["nodes"].as_array().unwrap().iter().any(|n| n["title"] == "Renamed"), "{g}");
    h.quit(Duration::from_secs(10));
    routedock_core::lock::set_open(None);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn an_open_editor_follows_the_canvas() {
    let _serial = serial();
    let (h, mut w, rx, home) = quiet_board("follows");
    let mut say = |v: Value| ipc::send(&mut w, &v).unwrap();
    let value = |f: &Value, key: &str| {
        f["fields"].as_array().unwrap().iter().find(|f| f["key"] == key).unwrap_or_else(|| panic!("{key}"))["value"]
            .clone()
    };
    let form = |rx: &Receiver<Value>| expect(rx, 5, |v| v["ev"] == "form").expect("form");

    // linked on the canvas with its editor open: shown there, and nothing to save
    say(json!({"cmd": "edit_open", "id": "r"}));
    assert_eq!(value(&form(&rx), "rules.0.target"), "e");
    say(json!({"cmd": "connect", "from": "r", "out": 0, "to": "d", "in": 0}));
    let f = form(&rx);
    assert_eq!((&f["board"], &f["dirty"]), (&json!({"moved": false}), &json!(false)));
    assert_eq!(value(&f, "rules.0.target"), "d");
    // moved (which redraws nothing), then a name typed and saved: the link and the place stay
    say(json!({"cmd": "move", "blocks": [{"key": "r", "x": 640.0, "y": 80.0}]}));
    say(json!({"cmd": "edit_save", "id": "r", "values": {"name": "Typed"}}));
    assert!(expect(&rx, 5, |v| v["ev"] == "form_saved").is_some());
    let file: Value = serde_json::from_str(&std::fs::read_to_string(home.join("config.json")).unwrap()).unwrap();
    let r = &file["graph"]["routers"][0];
    assert_eq!((&r["name"], &r["rules"][0]["target"]), (&json!("Typed"), &json!("d")));
    assert_eq!(r["pos"], json!([640.0, 80.0]));

    // closed without saving: the canvas's work stays
    say(json!({"cmd": "edit_open", "id": "a"}));
    form(&rx);
    say(json!({"cmd": "connect", "from": "a", "out": 0, "to": "r", "in": 0}));
    assert_eq!(value(&form(&rx), "target"), "r");
    say(json!({"cmd": "edit_close"}));
    say(json!({"cmd": "edit_open", "id": "a"}));
    assert_eq!(value(&form(&rx), "target"), "r");
    // the block deleted: its editor has nothing to edit
    say(json!({"cmd": "delete", "keys": ["a"], "links": []}));
    assert_eq!(expect(&rx, 5, |v| v["ev"] == "form_gone").expect("gone")["id"], "a");
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}

/// A whole backup has the profiles, snippets and prefabs too: added beside what is here, in place of it, and on
/// another PC.
#[test]
fn a_backup_has_what_is_kept() {
    let _serial = serial();
    let home = std::env::temp_dir().join(format!("routedock-whole-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let start = |dir: &str, outbounds: Value| {
        let dir = home.join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("missing.exe").display().to_string();
        let settings = json!({"version": 3, "global": {"language": "en", "singbox_path": exe, "web_ui": false},
            "graph": {"inbounds": [], "outbounds": outbounds}});
        let path = dir.join("config.json");
        std::fs::write(&path, settings.to_string()).unwrap();
        routedock_core::singbox::guard::set_run_dir(dir.join("run"));
        let h = controller::spawn(path.clone()).unwrap();
        let (w, rx) = connect(&h, &h.token);
        assert!(expect(&rx, 5, |v| v["ev"] == "hello").is_some());
        (h, w, rx, path)
    };
    let (h, mut w, rx, path) = start(
        "one",
        json!([{"id": "s", "name": "Server", "pos": [0, 0], "outbound": {"type": "trojan", "host": "one.example", "port": 443, "password": "made up pw"}},
            {"id": "d", "name": "Out", "pos": [300, 0], "outbound": {"type": "direct"}}]),
    );
    let mut say = |v: Value| ipc::send(&mut w, &v).unwrap();
    let profiles = |rx: &Receiver<Value>, names: Value| {
        let v = expect(rx, 10, |v| v["ev"] == "profiles" && v["profiles"]["list"] == names);
        v.unwrap_or_else(|| panic!("no profiles {names}"))["profiles"]["current"].clone()
    };
    let ready =
        |rx: &Receiver<Value>| expect(rx, 20, |v| v["ev"] == "file" && v["stage"] == "ready").expect("the file");
    let told = |rx: &Receiver<Value>| expect(rx, 20, |v| v["ev"] == "notice" && v["ok"] == true).expect("a notice");
    let host = |path: &std::path::Path| {
        let list = saved(path)["graph"]["outbounds"].clone();
        list.as_array()
            .unwrap()
            .iter()
            .find_map(|n| n["outbound"]["host"].as_str().filter(|h| h.contains("example")).map(String::from))
            .unwrap()
    };
    let same = |rx: &Receiver<Value>| {
        let ok = |v: &Value| v["ev"] == "graph" && v["canvas"]["groups"][0]["prefab"]["state"] == "same";
        expect(rx, 10, ok).expect("a copy like its prefab");
    };

    say(json!({"cmd": "prefab_make", "keys": ["s", "d"]}));
    let v = expect(&rx, 5, |v| v["ev"] == "graph" && v["canvas"]["groups"][0]["prefab"].is_object()).unwrap();
    let group = v["canvas"]["groups"][0].clone();
    say(json!({"cmd": "snippet_save", "keys": ["s", "d"]}));
    say(json!({"cmd": "profile_save", "name": "Work"}));
    say(json!({"cmd": "profile_save", "name": "Home"}));
    assert_eq!(profiles(&rx, json!(["Home", "Work"])), "Home");
    say(json!({"cmd": "file_new", "kind": "settings"}));
    let v = expect(&rx, 10, |v| v["ev"] == "file" && v["stage"] == "new").unwrap();
    assert_eq!((&v["profiles"], &v["snippets"], &v["prefabs"]), (&json!(2), &json!(1), &json!(1)));
    let out = home.join("all.rdconf").display().to_string();
    say(json!({"cmd": "file_save", "kind": "settings", "path": out, "password": "correct horse"}));
    told(&rx);
    let open = json!({"cmd": "file_open", "path": out, "password": "correct horse"});

    // nothing has changed: nothing is lost, and only the blocks are added
    say(open.clone());
    assert_eq!(ready(&rx)["cautions"], json!([]));
    say(json!({"cmd": "file_close"}));

    // the prefab and "Home" change, "Work" goes, another comes
    say(json!({"cmd": "edit_open", "id": "s"}));
    assert!(expect(&rx, 5, |v| v["ev"] == "form").is_some());
    say(json!({"cmd": "edit_save", "id": "s", "values": {"outbound.host": "two.example"}}));
    // (the board is "Home", which Undo brings back: not said to be lost)
    say(open.clone());
    assert_eq!(ready(&rx)["cautions"], json!([]));
    say(json!({"cmd": "file_apply", "how": "replace"}));
    told(&rx);
    assert_eq!(host(&path), "one.example");
    say(json!({"cmd": "undo"}));
    assert!(expect(&rx, 5, |v| v["ev"] == "graph").is_some());
    assert_eq!(host(&path), "two.example");
    say(json!({"cmd": "prefab_apply", "id": group["id"]}));
    say(json!({"cmd": "profile_save", "name": "Home"}));
    say(json!({"cmd": "profile_save", "name": "Mine"}));
    say(json!({"cmd": "profile_delete", "name": "Work"}));
    assert_eq!(profiles(&rx, json!(["Home", "Mine"])), "Mine");
    say(open.clone());
    let v = ready(&rx);
    assert_eq!((&v["profiles"], &v["snippets"], &v["prefabs"]), (&json!(2), &json!(1), &json!(1)));
    let lost =
        format!("Replaced too, and Undo does not bring them back: Home, {}", group["prefab"]["name"].as_str().unwrap());
    assert_eq!(v["cautions"], json!([lost]));

    // added: mine stay, what differs comes beside them; again: it is all here
    for _ in 0..2 {
        say(json!({"cmd": "file_apply", "how": "add"}));
        assert_eq!(profiles(&rx, json!(["Home", "Home 2", "Mine", "Work"])), "Mine");
        told(&rx);
        say(open.clone());
        ready(&rx);
    }
    assert_eq!(host(&path), "two.example");
    let prefab = || routedock_core::prefabs::load(&path.with_file_name("prefabs.json")).unwrap();
    assert_eq!(prefab().len(), 1);
    assert_eq!(routedock_core::snippets::load(&path.with_file_name("snippets.json")).len(), 1);

    // in place of mine: the others stay, and a copy on a board that is not in the backup follows
    say(json!({"cmd": "file_apply", "how": "replace"}));
    same(&rx);
    assert_eq!(profiles(&rx, json!(["Home", "Home 2", "Mine", "Work"])), "Home");
    told(&rx);
    assert_eq!(host(&path), "one.example");
    let p = prefab().remove(0);
    assert!(p.graph["outbounds"].as_array().unwrap().iter().any(|n| n["outbound"]["password"] == "made up pw"));
    say(json!({"cmd": "profile_load", "name": "Mine"}));
    assert_eq!(profiles(&rx, json!(["Home", "Home 2", "Mine", "Work"])), "Mine");
    assert_eq!(host(&path), "one.example");
    h.quit(Duration::from_secs(10));

    // on another PC
    let (h, mut w, rx, path) = start("two", json!([]));
    let mut say = |v: Value| ipc::send(&mut w, &v).unwrap();
    say(open);
    assert_eq!(ready(&rx)["cautions"], json!([]));
    say(json!({"cmd": "file_apply", "how": "replace"}));
    same(&rx);
    assert_eq!(profiles(&rx, json!(["Home", "Work"])), "Home");
    told(&rx);
    assert_eq!(routedock_core::snippets::load(&path.with_file_name("snippets.json")).len(), 1);
    let all = std::fs::read_dir(path.with_file_name("profiles")).unwrap().map(|e| e.unwrap().path());
    for file in all.chain([path.clone(), path.with_file_name("snippets.json"), path.with_file_name("prefabs.json")]) {
        assert!(!std::fs::read_to_string(&file).unwrap().contains("made up pw"), "{file:?}");
    }
    h.quit(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
}
