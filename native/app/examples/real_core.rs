//! The real controller and engines with a window program, apart from the user's own RouteDock: to look at a window
//! with real data. `cargo run -p routedock --example real_core -- <settings folder> [--exe <window>] [--lang ko]`
//!
//! Settings, logs and certificates are in the folder given (a small board is made there the first time); start at
//! login and the system proxy go to a test key, and there is no tray. A web server of its own on 127.0.0.1 is what
//! the traffic goes to: nothing leaves this computer. `routedock-ctl` with ROUTEDOCK_HOME=<folder> talks to it. It ends
//! with the window, or without one when a file "stop" is in the folder.
use routedock::{controller, ipc};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// Answers every request with as many bytes as its path says ("/20000").
fn web() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut head = vec![0; 4096];
                let Ok(n) = s.read(&mut head) else { return };
                let head = String::from_utf8_lossy(&head[..n]).into_owned();
                let path = head.split_whitespace().nth(1).unwrap_or("");
                let size = path.rsplit('/').next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(100);
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n");
                // (slowly: there are connections to see)
                for _ in 0..20 {
                    if s.write_all(&vec![b'x'; size / 20]).is_err() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
        }
    });
    port
}

/// One request through the HTTP card on `card`.
fn visit(card: u16, host: &str, port: u16, size: usize) {
    std::thread::spawn({
        let host = host.to_string();
        move || {
            let Ok(mut s) = TcpStream::connect(("127.0.0.1", card)) else { return };
            let _ = write!(s, "CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n");
            let mut buf = vec![0; 65536];
            if !s.read(&mut buf).is_ok_and(|n| buf[..n].starts_with(b"HTTP/1.1 200")) {
                return;
            }
            let _ = write!(s, "GET /{size} HTTP/1.1\r\nHost: {host}\r\n\r\n");
            while s.read(&mut buf).is_ok_and(|n| n > 0) {}
        }
    });
}

fn board(lang: &str, singbox: &Path, port: impl Fn() -> u16) -> serde_json::Value {
    let card = |id: &str, name: &str, kind: &str, on: bool, y: i32, target: &str| {
        json!({"id": id, "name": name, "autostart": on, "pos": [0, y], "target": target,
            "inbound": {"type": kind, "host": "127.0.0.1", "port": port()}})
    };
    let exit = |id: &str, name: &str, y: i32, o: serde_json::Value| json!({"id": id, "name": name, "pos": [900, y], "outbound": o});
    json!({"version": 3, "global": {"language": lang, "singbox_path": singbox}, "graph": {
    "inbounds": [
        card("web", "Browser", "http", true, 0, "rules"),
        card("game", "Games", "socks5", true, 220, "kill"),
        card("off", "Spare", "socks5", false, 440, "home"),
    ],
    "routers": [
        {"id": "rules", "name": "Rules", "pos": [420, 0], "default": "pick", "rules": [
            {"id": "ads", "name": "Ads", "match": {"domain_suffix": ["ads.test"]}, "target": "none"},
            {"id": "local", "name": "Here", "match": {"ip_cidr": ["127.0.0.0/8"]}, "target": "home"}]},
        {"id": "kill", "name": "Kill switch", "style": "if", "switch": true, "switch_on": false, "pos": [420, 260],
            "default": "home", "rules": [{"name": "then", "match": {}, "target": "none"}]},
    ],
    "outbounds": [
        exit("home", "Direct", 0, json!({"type": "direct"})),
        exit("second", "Second", 180, json!({"type": "direct"})),
        exit("none", "Block", 360, json!({"type": "block"})),
        {"id": "pick", "name": "By hand", "pos": [900, 540], "members": ["home", "second"],
            "outbound": {"type": "group", "group_mode": "select", "group_selected": "home"}},
    ]}})
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let after = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let home = PathBuf::from(args.first().filter(|a| !a.starts_with("--")).expect("a settings folder"));
    std::fs::create_dir_all(&home).unwrap();
    let home = std::path::absolute(home).unwrap();
    // SAFETY: before any other thread is there
    unsafe { std::env::set_var("ROUTEDOCK_HOME", &home) };
    let key = format!(r"Software\RouteDockTest\real{}", std::process::id());
    routedock_core::platform::set_test_keys(&format!(r"{key}\Run"), &format!(r"{key}\Inet"));
    routedock_core::platform::set_test_dir(&home.join("login"));
    routedock_core::singbox::guard::set_run_dir(home.join("run"));
    let config = home.join("config.json");
    if !config.exists() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let exe = routedock_core::singbox::find(routedock_core::singbox::EXE, "", &[root]).expect("sing-box");
        let free = || routedock_core::util::free_port_tcp_udp([127, 0, 0, 1].into()).unwrap();
        let lang = after("--lang").unwrap_or_else(|| "en".into());
        std::fs::write(&config, board(&lang, &exe, free).to_string()).unwrap();
    }
    let said = |what: &'static str| Arc::new(move |t: &str| eprintln!("{what}: {t}")) as _;
    let core = controller::spawn_with(
        config.clone(),
        controller::Hooks { notify: said("notification"), look: said("tray"), ..Default::default() },
    )
    .unwrap();
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
    let card = saved["graph"]["inbounds"][0]["inbound"]["port"].as_u64().unwrap_or(0) as u16;
    let site = web();
    std::thread::spawn(move || {
        for i in (0..21).cycle() {
            visit(card, "127.0.0.1", site, 40_000 + i % 7 * 90_000);
            if i % 3 == 0 {
                visit(card, "banner.ads.test", 443, 100);
            }
            std::thread::sleep(Duration::from_millis(700));
        }
    });
    let mut window = after("--exe")
        .map(|exe| std::process::Command::new(exe).env(ipc::ENV, core.ipc_env()).spawn().expect("the window program"));
    eprintln!("ready: {}", home.display());
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let ended = window.as_mut().is_some_and(|w| !matches!(w.try_wait(), Ok(None)));
        if ended || home.join("stop").exists() {
            break;
        }
    }
    let _ = std::fs::remove_file(home.join("stop"));
    core.quit(Duration::from_secs(10));
    if let Some(mut w) = window {
        let _ = w.kill();
    }
}
