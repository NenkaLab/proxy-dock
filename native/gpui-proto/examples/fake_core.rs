//! A stand-in for the core process, to try the GPUI status panel without running ProxyDock: listens on
//! 127.0.0.1, starts the panel (this crate's exe, same profile) with PROXYDOCK_IPC / PROXYDOCK_PANEL as the tray
//! does, answers its hello like controller.rs `panel_hello`, sends a "panel" event a second with moving rates,
//! and prints and applies the commands the panel sends.
//!
//!     cargo run --example fake_core [-- --lang ko|ja|en] [--dark] [--locked] [--exe path\to\panel.exe]
//!
//! With --window it starts the window instead (as the tray's "Open"): answers its hello with the canvas of
//! `sample-graph.json` built by the core as controller.rs does, then every 3 s starts or stops a card and sends
//! the canvas again (ev "graph").

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use serde_json::{Value, json};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let lang = args.iter().position(|a| a == "--lang").and_then(|i| args.get(i + 1)).cloned().unwrap_or("ko".into());
    let dark = args.iter().any(|a| a == "--dark");
    let locked = args.iter().any(|a| a == "--locked");
    let window = args.iter().any(|a| a == "--window");

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let token = "fake-token";
    // --exe <path>: another panel program (the Slint one, proxydock-ui.exe, to compare)
    let exe = match args.iter().position(|a| a == "--exe").and_then(|i| args.get(i + 1)) {
        Some(p) => std::path::PathBuf::from(p),
        None => std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("proxydock-gpui-proto.exe"),
    };
    let mut cmd = std::process::Command::new(&exe);
    cmd.env("PROXYDOCK_IPC", format!("{port} {token}"));
    if !window {
        cmd.env("PROXYDOCK_PANEL", "1800 1100"); // a click on a tray icon at the bottom right (physical pixels)
    }
    let mut child = cmd.spawn().expect("start the panel (build it first: cargo build)");

    let (stream, _) = listener.accept().unwrap();
    #[allow(clippy::disallowed_methods)]
    let writer = Arc::new(Mutex::new(stream.try_clone().unwrap()));
    let state = Arc::new(Mutex::new(json!({
        "app_on": true, "running": 3, "errors": 1, "total": 4, "up": 0.0, "down": 0.0, "tcp": 14, "udp": 3,
        "locked": locked,
        "switches": [{"id": "s1", "name": "게임은 직결", "on": true}, {"id": "s2", "name": "회사 VPN 경유", "on": false}],
        "groups": [{"id": "g1", "name": "해외 서버", "members": [{"id": "tyo", "name": "도쿄"}, {"id": "lax", "name": "로스앤젤레스"}, {"id": "fra", "name": "프랑크푸르트"}], "current": "tyo"}],
    })));
    let send = {
        let w = writer.clone();
        move |v: Value| {
            let mut line = serde_json::to_vec(&v).unwrap();
            line.push(b'\n');
            w.lock().unwrap().write_all(&line).is_ok()
        }
    };

    if window {
        return serve_window(stream, send, &lang, child);
    }

    // the rates: a slow wave plus noise
    {
        let (send, state) = (send.clone(), state.clone());
        thread::spawn(move || {
            let mut t = 0f64;
            loop {
                thread::sleep(Duration::from_secs(1));
                t += 1.0;
                let v = {
                    let mut s = state.lock().unwrap();
                    let on = s["app_on"] == json!(true);
                    s["down"] = json!(if on {
                        (1.5 + (t / 6.0).sin()) * 1024.0 * 1024.0 * (0.8 + 0.4 * ((t * 7.3).sin().abs()))
                    } else {
                        0.0
                    });
                    s["up"] = json!(if on { (0.4 + 0.3 * (t / 4.0).cos()) * 1024.0 * 1024.0 } else { 0.0 });
                    s.clone()
                };
                if !send(json!({"ev": "panel", "state": v})) {
                    break;
                }
            }
        });
    }

    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        println!("panel → core: {v}");
        let mut s = state.lock().unwrap();
        match v["cmd"].as_str().unwrap_or("") {
            "hello" => {
                assert_eq!(v["token"], token);
                let history: Vec<Value> = (0..40)
                    .map(|i| json!([3e5 + 1e5 * (i as f64 / 3.0).sin(), 1.2e6 + 4e5 * (i as f64 / 5.0).cos()]))
                    .collect();
                send(json!({"ev": "hello", "language": lang, "tech_terms": false,
                    "settings": {"values": {"theme": if dark { 2 } else { 0 }, "theme_color": "system"}},
                    "state": *s, "history": history, "lock": {}}));
            }
            "home_power" => s["app_on"] = v["on"].clone(),
            "set_switch" => {
                for sw in s["switches"].as_array_mut().unwrap() {
                    if sw["id"] == v["id"] {
                        sw["on"] = v["on"].clone();
                    }
                }
            }
            "select_member" => s["groups"][0]["current"] = v["member"].clone(),
            _ => {}
        }
    }
    let _ = child.wait();
}

/// The canvas message of the sample graph, `running` naming the cards that run (controller.rs `canvas_json`).
fn canvas(running: &[&str]) -> Value {
    let raw: Value = serde_json::from_str(include_str!("sample-graph.json")).unwrap();
    let g = proxydock_core::graph::validate(&raw);
    let v = proxydock_core::canvas::build(&g, &|_| String::new(), &|_| false);
    proxydock_core::canvas::to_json(&v, &|id| if running.contains(&id) { "running" } else { "stopped" })
}

fn serve_window(
    stream: std::net::TcpStream,
    send: impl Fn(Value) -> bool + Clone + Send + 'static,
    lang: &str,
    mut child: std::process::Child,
) {
    proxydock_core::i18n::apply(&json!({"language": lang}));
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        println!("window → core: {v}");
        if v["cmd"] == "hello" {
            assert_eq!(v["panel"], false);
            send(json!({"ev": "hello", "language": lang, "tech_terms": false, "canvas": canvas(&["mixed"])}));
            let send = send.clone();
            thread::spawn(move || {
                let mut on = true;
                loop {
                    thread::sleep(Duration::from_secs(3));
                    on = !on;
                    let running: &[&str] = if on { &["mixed"] } else { &["mixed", "lan"] };
                    if !send(json!({"ev": "graph", "canvas": canvas(running)})) {
                        break;
                    }
                }
            });
        }
    }
    let _ = child.wait();
}
