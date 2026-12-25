//! A stand-in for the core process, to try the status panel without running RouteDock: listens on
//! 127.0.0.1, starts the panel (this crate's exe, same profile) with ROUTEDOCK_IPC / ROUTEDOCK_PANEL as the tray
//! does, answers its hello like controller.rs `panel_hello`, sends a "panel" event a second with moving rates,
//! and prints and applies the commands the panel sends.
//!
//!     cargo run --example fake_core [-- --lang ko|ja|en] [--dark] [--light] [--locked] [--confirm] [--lock-on] [--otp] [--large] [--edit <block>] [--programs] [--exe path\to\panel.exe]
//!
//! With --window it starts the window instead (as the tray's "Open"): answers its hello with the canvas of
//! `sample-graph.json` built by the core as controller.rs does, does the window's canvas edits (move, connect,
//! disconnect, bend, delete, duplicate, add, undo, redo) with the core's own edit functions and sends the canvas back,
//! and every 3 s starts or stops a card (ev "graph" each time).

#[path = "fake/bypass.rs"]
mod fake_bypass;

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

/// The board with two of its ways out in a group with two input ports.
fn grouped(mut g: Graph) -> Graph {
    use routedock_core::edit;
    let gid = edit::group_blocks(&mut g, &["tokyo", "work"]).unwrap();
    for (y, name) in [(-180.0, "첫째 포트"), (-120.0, "둘째 포트")] {
        let id = edit::add_group_port(&mut g, &gid, "in", 380.0, y).unwrap();
        let relays = g["relays"].as_array_mut().unwrap();
        relays.iter_mut().find(|r| r["id"] == json!(id)).unwrap()["name"] = json!(name);
    }
    g
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let lang = args.iter().position(|a| a == "--lang").and_then(|i| args.get(i + 1)).cloned().unwrap_or("ko".into());
    let dark = args.iter().any(|a| a == "--dark");
    let locked = args.iter().any(|a| a == "--locked");
    let window = args.iter().any(|a| a == "--window");

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let token = "fake-token";
    // --exe <path>: another panel program (another build, to compare)
    let exe = match args.iter().position(|a| a == "--exe").and_then(|i| args.get(i + 1)) {
        Some(p) => std::path::PathBuf::from(p),
        None => std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("routedock-ui{}", std::env::consts::EXE_SUFFIX)),
    };
    let mut cmd = std::process::Command::new(&exe);
    cmd.env("ROUTEDOCK_IPC", format!("{port} {token}"));
    // (a settings folder of its own: the window keeps its place there, not in the real app's)
    cmd.env("ROUTEDOCK_HOME", std::env::temp_dir().join("routedock-gpui-fake"));
    if !window {
        cmd.env("ROUTEDOCK_PANEL", "1800 1100"); // a click on a tray icon at the bottom right (physical pixels)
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

    // (the window can turn a lock on in its settings; the panel has one only when asked)
    let (confirm, otp) = (args.iter().any(|a| a == "--confirm"), args.iter().any(|a| a == "--otp"));
    // (--lock-on: a lock that is open and asks nothing, to look at its settings)
    let with_lock = locked || confirm || otp || args.iter().any(|a| a == "--lock-on");
    let mut lock = (with_lock || window).then(|| {
        let mut l = FakeLock { locked, confirm, otp, ..FakeLock::new(with_lock) };
        if otp {
            l.policy["otp"] = json!("unlock");
        }
        l
    });
    if window {
        return serve_window(stream, send, &lang, child, lock);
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
        if let Some(l) = lock.as_mut() {
            let held = l.takes(&v, &send, &mut None);
            let mut s = state.lock().unwrap();
            if s["locked"] != json!(l.locked) {
                s["locked"] = json!(l.locked);
                send(json!({"ev": "panel", "state": *s}));
            }
            if held {
                continue;
            }
        }
        let mut s = state.lock().unwrap();
        match v["cmd"].as_str().unwrap_or("") {
            "hello" => {
                assert_eq!(v["token"], token);
                let history: Vec<Value> = (0..40)
                    .map(|i| json!([3e5 + 1e5 * (i as f64 / 3.0).sin(), 1.2e6 + 4e5 * (i as f64 / 5.0).cos()]))
                    .collect();
                send(json!({"ev": "hello", "language": lang, "tech_terms": false,
                    "settings": {"values": {"theme": if dark { 2 } else if args.iter().any(|a| a == "--light") { 1 } else { 0 }, "theme_color": "system",
                        "text_size": if args.iter().any(|a| a == "--large") { 3 } else { 0 }}},
                    "state": *s, "history": history, "lock": lock.as_ref().map_or(json!({}), FakeLock::json)}));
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

type Graph = serde_json::Map<String, Value>;

/// Made-up log line `i` (controller.rs `entry_json`): the app's own first, then what the cards do.
fn log_entry(i: usize, cards: &[(String, String)]) -> Value {
    let time = format!("{:02}:{:02}:{:02}", 9 + i / 3600 % 12, i / 60 % 60, i % 60);
    let from = format!("127.0.0.1:{}", 50000 + i % 9000);
    let site =
        ["example.com", "www.google.com", "github.com", "static.a-rather-long-name-for-one-site.example.net"][i % 4];
    let (level, message) = match i % 12 {
        _ if i < 2 || cards.is_empty() => ("INFO", "RouteDock 4.0.0".to_string()),
        3 => ("UDP", format!("{from} -> 1.1.1.1:53 UDP")),
        5 => ("BLOCK", format!("{from} -> ads.example.net:443 blocked by a rule")),
        7 => ("FAIL", format!("{from} -> {site}:443 connection reset by peer")),
        8 => ("SET", "The settings were saved".into()),
        9 => ("WARN", "The certificate runs out in 12 days".into()),
        10 if i % 24 == 10 => ("AUTH", format!("{from} wrong user name or password")),
        11 if i % 48 == 11 => ("ERROR", "The port is already in use".into()),
        k if k % 2 == 0 => ("TCP", format!("{from} -> {site}:443")),
        _ => ("TCP", format!("{from} -> {site}:443 closed · normal close · ↑ 1.2 KB ↓ 38.4 KB · 1.8s")),
    };
    let own = matches!(level, "INFO" | "SET");
    let (id, name) = if own { Default::default() } else { cards[i / 3 % cards.len()].clone() };
    json!({"time": time, "level": level, "message": message, "name": name, "id": id})
}

/// What can be added to the canvas (controller.rs `add_menu_json`)
fn add_menu() -> Value {
    use routedock_core::{config, edit, graph};
    let of = |types: &[&str], name: fn(&str) -> String| types.iter().map(|t| json!([t, name(t)])).collect::<Vec<_>>();
    json!({"inbounds": of(&config::INBOUND_TYPES, edit::inbound_label),
        "outbounds": of(&config::OUTBOUND_TYPES, graph::outbound_label),
        "templates": edit::templates().into_iter().map(|(n, d, _, _)| json!([n, d])).collect::<Vec<_>>(),
        "snippets": []})
}

/// A few names and lists the example's rule tester knows.
struct Facts;

impl routedock_core::ruletest::Facts for Facts {
    fn addresses(&mut self, host: &str) -> Result<Vec<std::net::IpAddr>, String> {
        if host.starts_with("gone") {
            return Err(routedock_core::i18n::tr("no such name"));
        }
        Ok(vec![[203, 0, 113, 7].into(), [203, 0, 113, 8].into()])
    }
    fn in_set(&mut self, _: &str, _: &str, items: &[String]) -> Result<bool, String> {
        Ok(items.iter().any(|x| x.contains("geo") || x == "203.0.113.8"))
    }
}

/// What the rule tester says (controller.rs `rule_test`), and the links of the way.
fn rule_test(g: &Graph, v: &Value) -> Value {
    use routedock_core::{rulefacts, ruletest};
    let s = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    let Some(card) = rulefacts::asked_as(g, &s("card")) else { return json!({"ev": "rule_test"}) };
    let q = ruletest::Query {
        host: s("host"),
        port: s("port").parse().unwrap_or(443),
        process: s("process"),
        source: s("source").parse().ok(),
    };
    std::thread::sleep(std::time::Duration::from_millis(400));
    let o = ruletest::judge(&card, None, &q, Some(&mut Facts));
    let name =
        |b: &str| routedock_core::graph::find(g, b).map_or("?", |(_, n)| n["name"].as_str().unwrap_or("?")).into();
    let text = ruletest::told(&o, &q.host, &name).join("\n");
    let links = rulefacts::links_of(g, &s("card"), &o);
    json!({"ev": "rule_test", "ask": v["ask"], "text": text, "links": links})
}

/// Whether one block leads to another (controller.rs `link_check`).
fn link_check(g: &Graph, v: &Value) -> Value {
    let view = routedock_core::canvas::build(g, &|_| String::new(), &|_| false);
    let s = |k: &str| v[k].as_str().unwrap_or("");
    routedock_core::linkcheck::check(&view, g, s("a"), s("b")).map_or(Value::Null, |a| a.to_json())
}

/// The way of a log line's connection (controller.rs `route_of`): from the card on, one link after another; a failed
/// one's is not known.
fn route(c: &Value, id: &str, message: &str) -> Value {
    let list = c["links"].as_array().cloned().unwrap_or_default();
    let (mut at, mut links) = (json!(id), Vec::<usize>::new());
    while !message.contains("reset") {
        let on: Vec<usize> = (0..list.len()).filter(|i| list[*i]["from"] == at && !links.contains(i)).collect();
        let Some(i) = on.get(message.len() % on.len().max(1)) else { break };
        at = list[*i]["to"].clone();
        links.push(*i);
    }
    let gone = "This connection's way is no longer known (only recent connections of running cards are)";
    let error = if links.is_empty() { routedock_core::i18n::tr(gone) } else { String::new() };
    json!({"ev": "route", "links": links, "error": error})
}

/// the cards (id, name) of the "cards" the window gets
fn log_cards(cards: &[Value]) -> Vec<(String, String)> {
    let s = |c: &Value, k: &str| c[k].as_str().unwrap_or("").to_string();
    cards.iter().map(|c| (s(c, "id"), s(c, "name"))).collect()
}

/// The connection test's sites and choices (controller.rs `conn_sites_json`).
fn conn_sites(glob: &Graph, busy: bool) -> Value {
    let sites: Vec<Value> =
        routedock_core::probe::test_sites(glob).into_iter().map(|(g, n, h, a)| json!([g, n, h, a])).collect();
    json!({"sites": sites, "running": busy, "workers": 6, "cooldown": 15, "timeout": 8,
        "method": glob.get("test_method").cloned().unwrap_or(json!("auto")),
        "pings": glob.get("test_pings").cloned().unwrap_or(json!(5))})
}

/// A made-up connection test, paced like a real one (six at a time): every tenth site fails, one loses its pings.
fn fake_conn(send: &dyn Fn(Value) -> bool, name: &str, glob: &Graph, busy: &Mutex<bool>) {
    use routedock_core::{i18n::tr, probe};
    let n = probe::test_sites(glob).len();
    let pings = glob.get("test_pings").and_then(Value::as_i64).unwrap_or(5);
    send(json!({"ev": "conn_start", "name": name, "total": n}));
    let one = |i: usize, again: bool| {
        let (k, lane) = (i as f64, (i / 6) as f64);
        let ok = i % 10 != 7;
        let slow = 1.0 + (k * 1.7).sin().abs() * 2.0;
        let mut res = Graph::new();
        for (key, v) in [
            ("tcp_ms", 0.6),
            ("connect_ms", 45.0 * slow),
            ("tls_ms", 90.0 * slow),
            ("sent_ms", 91.0 * slow),
            ("first_byte_ms", 140.0 * slow),
            ("total_ms", 152.0 * slow),
        ] {
            if ok || matches!(key, "tcp_ms" | "connect_ms") {
                res.insert(key.into(), json!(v));
            }
        }
        if ok {
            res.extend(
                json!({"ok": true, "status": if i % 9 == 4 { "403" } else { "200" }, "method": "HEAD",
                "tls": "TLSv1.3", "issuer": "Example CA", "server": "nginx"})
                .as_object()
                .unwrap()
                .clone(),
            );
        } else {
            res.extend(
                json!({"ok": false, "error": "connection reset by peer", "total_ms": 900.0})
                    .as_object()
                    .unwrap()
                    .clone(),
            );
        }
        let (text, conn, total, good) = probe::site_result(&res);
        let at = |k: &str| res.get(k).cloned().unwrap_or(Value::Null);
        let stats = match (again, i) {
            (false, _) => Value::Null,
            (_, 3) => json!({"samples": [], "lost": pings}),
            _ => json!({"median": 31.0 * slow, "jitter": 1.4 * slow, "lost": 0}),
        };
        send(json!({"ev": "conn_result", "row": i, "result": [text, conn, total, good], "tip": probe::site_tip(&res),
            "again": again, "pings": stats, "timing": {"start": lane * 210.0 + (i % 6) as f64 * 9.0, "tcp": at("tcp_ms"),
                "connect": at("connect_ms"), "tls": at("tls_ms"), "sent": at("sent_ms"),
                "first_byte": at("first_byte_ms"), "total": at("total_ms")}}));
        ok
    };
    let mut good = vec![];
    for i in 0..n {
        thread::sleep(Duration::from_millis(60));
        if one(i, false) {
            good.push(i);
        }
    }
    if pings > 0 {
        for i in &good {
            thread::sleep(Duration::from_millis(40));
            one(*i, true);
        }
    }
    *busy.lock().unwrap() = false;
    let text =
        tr("Succeeded {len} / {len2}").replace("{len}", &good.len().to_string()).replace("{len2}", &n.to_string());
    send(json!({"ev": "conn_done", "error": "", "summary": text}));
}

/// The speed test's choices (controller.rs `speed_json`): the servers, the chosen one, size, connections, exits.
fn speed_info(g: &Graph, glob: &Graph, busy: bool) -> Value {
    use routedock_core::{i18n::tr, speedtest};
    let (server, bytes, streams) = speedtest::settings(glob);
    let servers: Vec<Value> = speedtest::servers(glob)
        .iter()
        .map(|s| {
            json!({"id": s.id, "group": tr(&s.region), "name": s.name(), "upload": s.up_url().is_some(),
                "custom": s.kind == speedtest::Kind::Custom})
        })
        .collect();
    let exits: Vec<Value> = routedock_core::probe::latency_targets(g)
        .iter()
        .map(|id| {
            let name = routedock_core::graph::find(g, id).and_then(|(_, n)| n["name"].as_str().map(String::from));
            json!([id, name.unwrap_or_default()])
        })
        .collect();
    json!({"ev": "speed_info", "speed": {"servers": servers, "server": server, "bytes": bytes, "streams": streams,
        "exits": exits, "busy": if busy { json!("fake") } else { Value::Null }}})
}

/// A made-up run, paced like a real one: the server, the idle ping, ~3 s down, ~2.5 s up, the result.
fn fake_speed(send: &dyn Fn(Value) -> bool, target: &str, name: &str, bytes: u64, streams: usize, busy: &Mutex<bool>) {
    let tick = Duration::from_millis(250);
    let server = "Cloudflare (Tokyo)";
    send(json!({"ev": "speed_start", "target": target, "name": name}));
    thread::sleep(tick);
    send(json!({"ev": "speed_progress", "stage": "server", "server": server, "secs": 0, "mbps": 0, "bytes": 0}));
    thread::sleep(Duration::from_millis(600));
    send(
        json!({"ev": "speed_progress", "stage": "idle", "ping": 31.4, "server": "", "secs": 0, "mbps": 0, "bytes": 0}),
    );
    thread::sleep(Duration::from_millis(700));
    let run = |stage: &str, n: usize, peak: f64| -> f64 {
        let mut sum = 0.0;
        for i in 1..=n {
            let t = i as f64 / n as f64;
            // ramps up, then wobbles
            let m = peak * (1.0 - (-6.0 * t).exp()) * (1.0 + 0.08 * (i as f64 * 1.7).sin());
            sum += m;
            send(json!({"ev": "speed_progress", "stage": stage, "secs": 0.25 * i as f64, "mbps": m,
                "bytes": (bytes as f64 * t) as u64, "ping": 40.0 + 25.0 * t + 9.0 * (i as f64 * 2.3).sin(),
                "jitter": if i > 1 { json!(6.0 + 3.0 * (i as f64 * 0.9).cos()) } else { Value::Null }, "server": ""}));
            thread::sleep(tick);
        }
        sum / n as f64
    };
    let down = run("down", 12, 180.0);
    let up = run("up", 10, 42.0);
    let ping = |med: f64| json!({"median": med, "min": med - 2.5, "jitter": 1.8, "lost": 0, "sent": 10});
    let transfer = |m: f64, secs: f64| {
        json!({"mbps": m, "steady_mbps": m * 1.05, "peak_mbps": m * 1.2, "bytes": bytes, "secs": secs,
            "streams": streams, "loaded": ping(58.0)})
    };
    let result = json!({"idle": ping(31.4), "down": transfer(down, 3.0), "up": transfer(up, 2.5),
        "latency": {"proxy": 2.1, "connect": 48.0, "tls": 96.0, "first_byte": 131.0},
        "server": server, "host": "speed.cloudflare.com", "bytes": bytes});
    *busy.lock().unwrap() = false;
    send(json!({"ev": "speed_result", "target": target, "name": name, "ok": true, "result": result,
        "text": format!("↓ {down:.0} Mbps · ↑ {up:.0} Mbps")}));
}

/// The canvas message of `g`, `running` naming the cards that run (controller.rs `canvas_json`).
fn canvas(g: &Graph, running: &[String]) -> Value {
    let v = routedock_core::canvas::build(g, &|_| String::new(), &|_| false);
    let mut c =
        routedock_core::canvas::to_json(&v, &|id| if running.iter().any(|r| r == id) { "running" } else { "stopped" });
    c["fills"] = g.get("fills").cloned().unwrap_or(json!({}));
    c["groups"] = g.get("groups").cloned().unwrap_or(json!([]));
    c["notes"] = g.get("notes").cloned().unwrap_or(json!([]));
    for n in c["nodes"].as_array_mut().into_iter().flatten() {
        let key = n["key"].as_str().unwrap_or("").to_string();
        n["menu"] = routedock_core::edit::block_menu(g, &key);
        if let Some((_, b)) = routedock_core::graph::find(g, &key).filter(|(k, _)| *k == "inbound") {
            n["autostart"] = json!(b["autostart"] == json!(true));
            n["auto_restart"] = json!(b["auto_restart"] == json!(true));
        }
        if let Some((_, r)) =
            routedock_core::graph::find(g, &key).filter(|(k, r)| *k == "router" && r["switch"] == json!(true))
        {
            n["switch"] = json!(r["switch_on"] == json!(true));
            let to = r.as_object().and_then(|r| routedock_core::canvas::switch_exit(g, r));
            n["switch_to"] = json!(to.unwrap_or_else(|| routedock_core::i18n::tr("not connected")));
        }
    }
    c
}

/// The cards and exits of the graph: [id, name, colour] (controller.rs `stat_meta`).
fn stat_meta(g: &Graph) -> Value {
    let of = |k: &str| -> Vec<Value> {
        let all = g.get(k).and_then(Value::as_array).into_iter().flatten();
        all.filter(|n| n["outbound"]["type"] != "block")
            .map(|n| json!([n["id"], n["name"], n["color"].as_str().unwrap_or("")]))
            .collect()
    };
    let cards: Vec<Value> = routedock_core::graph::compile(g).iter().map(|p| json!([p["id"], p["name"], ""])).collect();
    json!({"cards": cards, "exits": of("outbounds")})
}

/// How much of the traffic goes through the `i`th card or exit.
fn share(i: usize, t: f64) -> f64 {
    if i > 3 { 0.0 } else { (0.5 / (i + 1) as f64) * (1.0 + 0.6 * (t / (3.0 + i as f64) + i as f64).sin()) }
}

fn ids(meta: &Value, k: &str) -> Vec<String> {
    meta[k].as_array().into_iter().flatten().filter_map(|x| x[0].as_str()).map(String::from).collect()
}

/// This second's traffic (controller.rs `stat_tick`).
fn stat_point(meta: &Value, up: f64, down: f64, t: f64) -> Value {
    let mut cards = json!({"": [up, down]});
    for (i, id) in ids(meta, "cards").iter().enumerate() {
        cards[id] = json!([up * share(i, t), down * share(i, t)]);
    }
    let mut exits = json!({});
    for (i, id) in ids(meta, "exits").iter().enumerate() {
        exits[id] = json!((up + down) * share(i, t + 9.0));
    }
    json!({"cards": cards, "exits": exits})
}

/// The minute before the window opened (controller.rs `stat_history_json`).
fn stat_history(g: &Graph) -> Value {
    let meta = stat_meta(g);
    let mut h = json!({"cards": {}, "exits": {}, "meta": meta});
    for t in -60..0 {
        let t = t as f64;
        let p = stat_point(&meta, 2.1e5 * (1.2 + (t / 4.0).sin()), 1.9e6 * (1.2 + (t / 3.0).sin()), t);
        for k in ["cards", "exits"] {
            for (id, v) in p[k].as_object().unwrap() {
                if h[k][id].is_null() {
                    h[k][id] = json!([]);
                }
                h[k][id].as_array_mut().unwrap().push(v.clone());
            }
        }
    }
    h
}

/// The open connections of the running cards (controller.rs `connections`), each open for a while and then replaced
/// by a new one; those in `closed` are gone until then.
fn connections(cards: &[Value], closed: &[String]) -> Value {
    const SITES: [&str; 8] = [
        "www.youtube.com:443",
        "github.com:443",
        "discord.com:443",
        "api.steampowered.com:443",
        "very-long-host-name-of-a-content-delivery-network.example-cdn.com:443",
        "1.1.1.1:53",
        "naver.com:443",
        "10.0.0.12:3389",
    ];
    const PROGRAMS: [&str; 4] = ["chrome.exe", "Discord.exe", "steam.exe", ""];
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let running: Vec<&Value> = cards.iter().filter(|c| c["state"] == "running").collect();
    let mut list = vec![];
    for i in 0..if running.is_empty() { 0 } else { 60u64 } {
        let life = 25 + i * 17;
        let (start, card) = (now - now % life, running[i as usize % running.len()]);
        let id = format!("{i}-{start}");
        if closed.contains(&id) {
            continue;
        }
        let (site, program) = (SITES[i as usize % SITES.len()], PROGRAMS[i as usize % PROGRAMS.len()]);
        let busy = if i % 3 == 0 { 1.0 + ((now + i) as f64 / 3.0).sin() } else { 0.0 };
        let secs = (now - start) as f64;
        let process = if program.is_empty() { String::new() } else { format!("C:\\Program Files\\{program}") };
        list.push(json!({"card": card["id"], "card_name": card["name"], "id": id, "target": site,
            "udp": site.ends_with(":53"), "who": format!("127.0.0.1:{}", 50_000 + i), "process": process,
            "exit_name": if i % 2 == 0 { "도쿄" } else { "직접 연결" }, "rule": if i % 5 == 0 { "domain" } else { "final" },
            "start": start, "up": secs * 900.0, "down": secs * 24_000.0, "rate_up": busy * 2e3, "rate_down": busy * 3e5}));
    }
    list.sort_by_key(|c| std::cmp::Reverse(c["start"].as_u64()));
    json!({"ev": "connections", "list": list})
}

/// The traffic over a longer time (controller.rs `usage_series`), busier by day.
fn usage_series(g: &Graph, v: &Value) -> Value {
    let (n, secs) = match v["range"].as_str() {
        Some("day") => (24, 3600.0),
        Some("month") => (30, 86400.0),
        _ => (60, 60.0),
    };
    let line = |i: usize, most: f64| -> Vec<f64> {
        (0..n).map(|t| most * secs * share(i, t as f64 * 1.7).max(0.0) * if t % 7 == 6 { 0.1 } else { 1.0 }).collect()
    };
    let meta = stat_meta(g);
    let rows =
        |k: &str| -> Vec<Value> { ids(&meta, k).iter().enumerate().map(|(i, id)| json!([id, line(i, 9e5)])).collect() };
    let mut m = match v["mode"].as_u64() {
        Some(1) => json!({"series": rows("cards")}),
        Some(2) => json!({"series": rows("exits")}),
        _ => json!({"up": line(1, 2e5), "down": line(0, 1.4e6)}),
    };
    m["ev"] = json!("usage_series");
    for k in ["range", "mode", "key"] {
        m[k] = v[k].clone();
    }
    (m["today"], m["month"]) = (json!([4.1e8, 6.3e9]), json!([9.6e9, 1.7e11]));
    m
}

/// The cards (controller.rs `card_json`). `error`: "lan" could not start.
fn cards(g: &Graph, running: &[String], error: bool) -> Vec<Value> {
    let card = |p: Graph| {
        let p = Value::Object(p);
        let id = p["id"].as_str().unwrap_or("").to_string();
        let (state, why) = match (running.contains(&id), error && id == "lan") {
            (true, _) => ("running", String::new()),
            (_, true) => ("error", "127.0.0.1:1080: the address is already in use by another program".into()),
            _ => ("stopped", String::new()),
        };
        json!({"id": id, "name": p["name"], "summary": routedock_core::manager::summary(&p), "state": state, "error": why})
    };
    routedock_core::graph::compile(g).into_iter().map(card).collect()
}

/// The editor's form for `node` (controller.rs `send_form`): its fields, whether it differs from `base`.
fn form_msg(g: &Graph, kind: &str, node: &Value, base: &Value) -> Value {
    let id = node["id"].as_str().unwrap_or("");
    let fields: Vec<Value> =
        routedock_core::form::form(g, &serde_json::Map::new(), kind, node).iter().map(|f| f.to_json()).collect();
    let title = routedock_core::graph::find(g, id)
        .and_then(|(_, n)| n["name"].as_str())
        .or(node["name"].as_str())
        .unwrap_or("")
        .to_string();
    json!({"ev": "form", "id": id, "kind": kind, "title": title, "fields": fields, "dirty": node != base})
}

/// A canvas edit from the window, done as controller.rs `edit` / `add_block` does it.
fn edit(g: &mut Graph, v: &Value) -> bool {
    use routedock_core::edit;
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let n = |k: &str| v[k].as_u64().unwrap_or(0) as usize;
    let f = |k: &str| v[k].as_f64().unwrap_or(0.0);
    match v["cmd"].as_str().unwrap_or("") {
        // a note moved, typed into or deleted (controller.rs `note`): only a delete sends the board back
        "note" => {
            let Some(list) = g.get_mut("notes").and_then(Value::as_array_mut) else { return false };
            let Some(at) = list.iter().position(|x| x["id"] == v["id"]) else { return false };
            match s("op").as_str() {
                "move" => {
                    list[at]["x"] = json!(f("x"));
                    list[at]["y"] = json!(f("y"));
                }
                "text" => list[at]["text"] = json!(s("text").chars().take(4000).collect::<String>()),
                "delete" => {
                    list.remove(at);
                    return true;
                }
                _ => {}
            }
            return false;
        }
        "move" => {
            for m in v["blocks"].as_array().into_iter().flatten() {
                edit::move_block(
                    g,
                    m["key"].as_str().unwrap_or(""),
                    m["x"].as_f64().unwrap_or(0.0),
                    m["y"].as_f64().unwrap_or(0.0),
                );
            }
            for l in v["lines"].as_array().into_iter().flatten() {
                routedock_core::lines::edit(g, l);
            }
        }
        "line" => return routedock_core::lines::edit(g, v),
        "line_shape" => return routedock_core::lines::set_board_shape(g, &s("shape")),
        "connect" => {
            if let Err(e) = edit::connect(g, &s("from"), n("out"), &s("to"), n("in")) {
                println!("  refused: {e}");
            }
            routedock_core::lines::edit(g, v);
        }
        "disconnect" => {
            let _ = edit::disconnect(g, &s("from"), n("out"), &s("to"), n("in"));
        }
        "delete" => {
            for l in v["links"].as_array().into_iter().flatten() {
                let s = |k: &str| l[k].as_str().unwrap_or("").to_string();
                let n = |k: &str| l[k].as_u64().unwrap_or(0) as usize;
                let _ = edit::disconnect(g, &s("from"), n("out"), &s("to"), n("in"));
            }
            for k in v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                edit::delete(g, k);
            }
        }
        "lane_map" => {
            let out = v["out"].as_u64().map(|x| x as usize);
            if !matches!(edit::set_lane_map(g, &s("id"), n("in"), out), Ok(true)) {
                return false;
            }
        }
        // a block's menu entry (controller.rs `node_action`; what is not about the graph is only printed)
        "node_action" => {
            let (key, action) = (s("key"), s("action"));
            let bid = key.split_once("/out").map_or(key.as_str(), |(b, _)| b).to_string();
            let done = match action.as_str() {
                a if a.starts_with("lane.add.") => edit::add_lane(g, &bid, &a["lane.add.".len()..]),
                a if a.starts_with("lane.del.") => edit::remove_lane(g, &bid, &a["lane.del.".len()..]),
                "lane.mode.straight" => edit::set_relay_routed(g, &bid, false),
                "lane.mode.routed" => edit::set_relay_routed(g, &bid, true),
                "relay.fold" => edit::set_relay_folded(g, &bid, true),
                "relay.open" => edit::set_relay_folded(g, &bid, false),
                "cut" => edit::cut_links(g, &key),
                "disconnect" => match routedock_core::graph::find(g, &bid).map(|(k, _)| k) {
                    Some("inbound") => edit::set_target(g, &bid, None).is_ok(),
                    Some("outbound") => edit::set_via(g, &bid, None).is_ok(),
                    _ => false,
                },
                a if a.starts_with("member.") => {
                    let ob = g.get_mut("outbounds").and_then(Value::as_array_mut);
                    match ob.into_iter().flatten().find(|o| o["id"] == json!(bid)) {
                        Some(o) => {
                            o["outbound"]["group_selected"] = json!(&a["member.".len()..]);
                            true
                        }
                        None => false,
                    }
                }
                a => {
                    println!("  (not a graph change: {a})");
                    false
                }
            };
            if !done {
                return false;
            }
        }
        // canvas groups (controller.rs `edit`; no automatic ports here)
        "group" => {
            let keys: Vec<&str> = v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if edit::group_blocks(g, &keys).is_none() {
                return false;
            }
        }
        "group_add" => {
            if !edit::add_to_group(g, &s("id"), &s("key")) {
                return false;
            }
        }
        "group_remove" => {
            let keys: Vec<&str> = v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            return edit::take_from_groups(g, &keys);
        }
        "ungroup" => return edit::ungroup(g, &s("id")),
        "group_delete" => return edit::delete_group(g, &s("id")),
        "group_port_add" => return edit::add_group_port(g, &s("id"), &s("side"), f("x"), f("y")).is_some(),
        "group_color" => return edit::set_group_color(g, &s("id"), &s("color")),
        "group_collapse" => return edit::set_group_collapsed(g, &s("id"), v["collapsed"] == json!(true)),
        // a pass-through lane's name ("lane:<relay id>:<inputs|outputs>:<index>") and a group port's
        "rename" if s("key").starts_with("lane:") => {
            let key = s("key");
            let mut it = key["lane:".len()..].splitn(3, ':');
            let (rid, side, i) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
            let side = if side == "outputs" { "outputs" } else { "inputs" };
            return edit::rename_lane(g, rid, side, i.parse().unwrap_or(usize::MAX), &s("name"));
        }
        "rename" if edit::port_of(g, &s("key")).is_some() => return edit::set_port_name(g, &s("key"), &s("name")),
        "rename" if s("key").starts_with("group:") => {
            return edit::rename_group(g, &s("key")["group:".len()..], &s("name"));
        }
        // a block's links' colour, or one output's; a card's options
        "color" => {
            let (key, color) = (s("key"), s("color"));
            return match v["out"].as_str() {
                Some(out) => routedock_core::colors::set_output_color(g, &key, out, &color),
                None => routedock_core::colors::set_color(g, &key, &color),
            };
        }
        "set_flag" => {
            let id = s("id");
            let cards = g.get_mut("inbounds").and_then(Value::as_array_mut).into_iter().flatten();
            let Some(card) = cards.into_iter().find(|c| c["id"] == json!(id)) else { return false };
            card[s("key").as_str()] = v["on"].clone();
        }
        "fill" => {
            let keys: Vec<&str> = v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if !edit::set_fill(g, &keys, &s("color")) {
                return false;
            }
        }
        "duplicate" => {
            let keys: Vec<&str> = v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            edit::duplicate(g, &keys);
        }
        "add" => {
            let (x, y) = (f("x"), f("y"));
            match s("what").as_str() {
                "inbound" => {
                    edit::add_inbound(g, &s("type"), x, y);
                }
                "outbound" => {
                    edit::add_outbound(g, &s("type"), None, None, x, y);
                }
                "if" | "router" => {
                    edit::add_router(g, &s("what"), x, y);
                }
                "relay" => {
                    edit::add_relay(g, x, y);
                }
                "dns" => {
                    edit::add_dns(g, x, y);
                }
                "wireless" => {
                    edit::add_wireless(g, x, y);
                }
                "template" => {
                    edit::add_template(g, v["index"].as_u64().unwrap_or(0) as usize);
                }
                "link" => match routedock_core::links::parse(s("text").trim()) {
                    Ok((fields, name)) => {
                        edit::add_outbound(g, "", Some(&fields), Some(&name), x, y);
                    }
                    Err(_) => return false,
                },
                // a canvas note (controller.rs `add_block`)
                "note" => {
                    let note = json!({"id": routedock_core::ids::new_id(), "x": x, "y": y, "text": ""});
                    let notes = g.entry("notes").or_insert_with(|| json!([]));
                    notes.as_array_mut().expect("notes are a list").push(note);
                }
                _ => return false,
            }
        }
        _ => return false,
    }
    true
}

/// The app lock as controller/applock.rs answers it. What opens it is made up and only for this fake: the password
/// "fake password", the PIN 135790, the code 000000. Five wrong tries wait 10 s.
#[derive(Default)]
struct FakeLock {
    enabled: bool,
    /// the ways as the core lists them, and what opens those that are typed
    slots: Vec<Value>,
    secrets: Vec<(String, String, String)>,
    policy: Value,
    admin_separate: bool,
    pause: Option<i64>,
    made: usize,
    locked: bool,
    /// changes ask first, unless one was confirmed in the last 20 s
    confirm: bool,
    otp: bool,
    code_wanted: bool,
    fails: u32,
    wait_until: Option<Instant>,
    grace_until: Option<Instant>,
    pending: Option<Value>,
}

impl FakeLock {
    fn wait(&self) -> u64 {
        self.wait_until.map_or(0, |t| t.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u64)
    }

    /// (`enabled`: with the ways above; else to be turned on in the settings)
    fn new(enabled: bool) -> Self {
        let mut l = FakeLock {
            enabled,
            policy: json!({"lock_on_open": true, "idle_minutes": 10, "lock_on_os_lock": true, "grace_minutes": 5,
                "wipe_after": 0, "autostart": "prompt"}),
            ..FakeLock::default()
        };
        if enabled {
            for (kind, label, text) in [
                ("password", "", "fake password"),
                ("pin", "Desk", "135790"),
                ("keyfile", "", ""),
                ("hello", "", ""),
                ("recovery", "", ""),
            ] {
                l.add(kind, label, text);
            }
        }
        l
    }

    fn add(&mut self, kind: &str, label: &str, text: &str) {
        self.made += 1;
        let id = format!("s{}", self.made);
        let net = if matches!(kind, "network" | "tang") { "192.168.0.0/24" } else { "" };
        self.slots.push(json!({"id": id, "kind": kind, "label": label, "admin": !self.admin_separate,
            "created": 1_797_000_000 + self.made as i64 * 90_000, "net": net}));
        self.secrets.push((id, kind.into(), text.into()));
    }

    fn opens(&self, kind: &str, text: &str) -> bool {
        !text.is_empty() && self.secrets.iter().any(|s| s.1 == kind && s.2 == text)
    }

    fn json(&self) -> Value {
        json!({"enabled": self.enabled, "locked": self.locked, "tray_locked": self.locked, "wait": self.wait(),
            "challenge": "", "slots": self.slots, "policy": self.policy, "admin_separate": self.admin_separate,
            "paused": self.pause.is_some(), "pause_until": self.pause.unwrap_or(0), "os_lock_known": true,
            "idle_known": true})
    }

    fn phrase(words: u64) -> String {
        let list = [
            "apple", "river", "stone", "cloud", "maple", "ocean", "tiger", "lemon", "piano", "candle", "forest",
            "window",
        ];
        (0..words as usize).map(|i| list[i % list.len()]).collect::<Vec<_>>().join(" ")
    }

    /// The settings' lock commands (applock.rs `lock_setup`, `lock_change`): what they change, or the refusal.
    fn change(&mut self, v: &Value, send: &impl Fn(Value) -> bool) {
        let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let (kind, secret, id) = (text("kind"), text("text"), text("id"));
        let bad = |kind: &str, s: &str| match kind {
            "password" if s.chars().count() < 8 => Some("password_short"),
            "pin" if !(6..=12).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_digit()) => Some("pin_digits"),
            _ => None,
        };
        let words = v["words"].as_u64().unwrap_or(12);
        let mut phrase = None;
        let refused = match v["cmd"].as_str().unwrap_or("") {
            "lock_setup" => bad(&kind, &secret).or_else(|| {
                self.enabled = true;
                self.add(&kind, "", &secret);
                self.add("recovery", "", "");
                phrase = Some((words, true));
                None
            }),
            "lock_add" => bad(&kind, &secret).or_else(|| {
                self.add(&kind, &text("label"), &secret);
                None
            }),
            "lock_remove" => {
                let typed = |s: &&Value| s["kind"] == "password" || s["kind"] == "pin";
                if self.slots.iter().filter(typed).all(|s| s["id"] == json!(id)) {
                    Some("last_way")
                } else {
                    self.slots.retain(|s| s["id"] != json!(id));
                    self.secrets.retain(|s| s.0 != id);
                    None
                }
            }
            "lock_rename" => {
                self.slots.iter_mut().filter(|s| s["id"] == json!(id)).for_each(|s| s["label"] = v["label"].clone());
                None
            }
            "lock_order" => {
                let at = |s: &Value| v["ids"].as_array().into_iter().flatten().position(|i| *i == s["id"]);
                self.slots.sort_by_key(at);
                None
            }
            "lock_renew" => {
                phrase = Some((words, false));
                None
            }
            "lock_policy" => {
                let os = self.slots.iter().any(|s| s["kind"] == "os");
                if v["policy"]["autostart"] == "os" && !os {
                    Some("os_slot_needed")
                } else {
                    self.policy = v["policy"].clone();
                    None
                }
            }
            "lock_otp_on" if text("code") != "000000" => Some("otp_wrong"),
            "lock_otp_on" => {
                self.policy["otp"] = v["when"].clone();
                self.otp = true;
                None
            }
            "lock_otp_off" => {
                self.policy["otp"] = json!("");
                self.otp = false;
                None
            }
            "lock_admin" => {
                let on = v["on"] == json!(true);
                match bad("password", &secret).filter(|_| on) {
                    Some(code) => Some(code),
                    None => {
                        self.slots.iter_mut().for_each(|s| s["admin"] = json!(!on));
                        self.admin_separate = false;
                        if on {
                            self.add("password", "Admin", &secret);
                        }
                        self.admin_separate = on;
                        None
                    }
                }
            }
            "lock_pause" => {
                let minutes = v["minutes"].as_i64().unwrap_or(0);
                self.pause = Some(if minutes == 0 { 0 } else { routedock_core::lock::now() + minutes * 60 });
                None
            }
            _ => None,
        };
        if let Some(code) = refused {
            send(json!({"ev": "lock_error", "code": code, "wait": 0, "left": null, "lock": self.json()}));
            return;
        }
        if let Some((words, first)) = phrase {
            send(json!({"ev": "lock_phrase", "phrase": Self::phrase(words), "first": first}));
        }
        send(json!({"ev": "lock", "lock": self.json()}));
    }

    /// Answers a lock command, or holds back what may not run now (false: it may).
    fn takes(&mut self, v: &Value, send: &impl Fn(Value) -> bool, confirmed: &mut Option<Value>) -> bool {
        const FREE: [&str; 9] = [
            "hello",
            "move",
            "canvas_minimap",
            "speed_settings",
            "speed_test",
            "edit_open",
            "edit_preview",
            "edit_close",
            "group_collapse",
        ];
        let cmd = v["cmd"].as_str().unwrap_or("");
        let (kind, text) = (v["kind"].as_str().unwrap_or(""), v["text"].as_str().unwrap_or(""));
        let right = match cmd {
            "lock_now" => {
                self.locked = true;
                self.grace_until = None;
                send(json!({"ev": "lock", "lock": self.json()}));
                return true;
            }
            "lock_cancel" => {
                self.pending = None;
                self.code_wanted = false;
                return true;
            }
            "lock_setup" if !self.enabled => {
                self.change(v, send);
                return true;
            }
            _ if !self.enabled => return cmd.starts_with("lock_"),
            "lock_resume" => {
                self.pause = None;
                send(json!({"ev": "lock", "lock": self.json()}));
                return true;
            }
            "lock_otp_new" => {
                let secret = "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP";
                let uri = format!("otpauth://totp/RouteDock:fake?secret={secret}&issuer=RouteDock");
                send(json!({"ev": "lock_otp_new", "uri": uri, "secret": secret}));
                return true;
            }
            "lock_net_look" => {
                send(
                    json!({"ev": "lock_net", "facts": {"ips": ["192.168.0.12"], "gateways": [["192.168.0.1", "00:11:22:33:44:55"]],
                    "ssids": ["Fake Wi-Fi"], "suffixes": []}, "suggest": {"gateway_mac": "00:11:22:33:44:55",
                    "ip_range": "192.168.0.0/24", "ssid": "Fake Wi-Fi", "dns_suffix": ""}}),
                );
                return true;
            }
            "lock_unlock" | "lock_disable" => self.opens(kind, text),
            "lock_otp" if self.code_wanted => text == "000000",
            _ if self.locked && !matches!(cmd, "hello" | "open_window") => {
                send(json!({"ev": "lock", "lock": self.json()}));
                return true;
            }
            _ if !self.confirm || FREE.contains(&cmd) || self.grace_until.is_some_and(|t| Instant::now() < t) => {
                if cmd.starts_with("lock_") {
                    self.change(v, send);
                    return true;
                }
                return false;
            }
            _ => {
                self.pending = Some(v.clone());
                send(json!({"ev": "lock_confirm", "admin": false, "lock": self.json()}));
                return true;
            }
        };
        // (a real key takes about this long to work out)
        thread::sleep(Duration::from_millis(400));
        if self.wait() > 0 || !right {
            let code = if self.wait() > 0 {
                "wait"
            } else {
                self.fails += 1;
                if self.fails.is_multiple_of(5) {
                    self.wait_until = Some(Instant::now() + Duration::from_secs(10));
                }
                if cmd == "lock_otp" { "otp_wrong" } else { "wrong" }
            };
            send(json!({"ev": "lock_error", "code": code, "wait": self.wait(), "left": null, "lock": self.json()}));
            if cmd == "lock_otp" {
                send(json!({"ev": "lock_otp", "lock": self.json()}));
            }
            return true;
        }
        self.fails = 0;
        if cmd == "lock_disable" {
            *self = FakeLock { confirm: self.confirm, ..FakeLock::new(false) };
            send(json!({"ev": "lock", "lock": self.json()}));
            return true;
        }
        if self.otp && cmd == "lock_unlock" {
            self.code_wanted = true;
            send(json!({"ev": "lock_otp", "lock": self.json()}));
            return true;
        }
        self.code_wanted = false;
        self.locked = false;
        self.grace_until = Some(Instant::now() + Duration::from_secs(20));
        send(json!({"ev": "lock", "lock": self.json()}));
        *confirmed = self.pending.take();
        true
    }
}

/// The settings as the core sends them (controller.rs `settings_json`), those the page shows.
/// The routines `list` in the settings, looked at on a made-up office network (nothing is run).
fn fake_routines(settings: &mut Value, list: Value) {
    use routedock_core::{netwatch, routines};
    let list: Vec<routines::Routine> = serde_json::from_value(list).unwrap();
    let link = netwatch::Link {
        kind: netwatch::LinkKind::Wired,
        alias: "Ethernet".into(),
        ssid: String::new(),
        name: "Office".into(),
        ip: "10.20.3.4".into(),
        gateway: "10.0.0.1".into(),
    };
    let net = netwatch::NetState { links: vec![link] };
    let now = routines::Now {
        net: &net,
        weekday: 2,
        minute: 600,
        card: &|_| false,
        switch: &|_| false,
        reach: &|_| Some(true),
    };
    let active = routines::evaluate(&list, &now, &Default::default());
    let v = &mut settings["values"];
    v["routines_active"] = json!(active);
    v["routines_problems"] = json!(routines::problems(&list));
    v["routines"] = json!(list);
    v["network_now"] = json!(net.label());
    (v["network_name"], v["network_ip"], v["network_gateway"]) =
        (json!(net.name()), json!(net.ip()), json!(net.gateway()));
    v["network_links"] = json!(net.links);
    v["routine_targets"] = json!({"cards": [{"id": "mixed", "name": "혼합 프록시"}, {"id": "lan", "name": "공유 (LAN)"}],
        "groups": [{"id": "g", "name": "그룹", "members": [{"id": "t", "name": "도쿄"}, {"id": "o", "name": "오사카"}]}]});
}

fn fake_settings(lang: &str) -> Value {
    use routedock_core::i18n::{LANGUAGES, tr};
    // (a folder of its own: "Open folder" makes the one it opens)
    let dir = |sub: &str| std::env::temp_dir().join("routedock-fake").join(sub).display().to_string();
    let mut all = json!({
        "values": {"canvas_minimap": false, "allowed_domains": "*", "timeout": 300, "block_private": true,
            "log_connections": true, "log_close": false, "dns_server": "", "dns_via_outbound": false,
            "watch_exits": false, "watch_minutes": 5, "tech_terms": false, "theme": 0, "theme_color": "",
            "text_size": 1, "ui_font": "", "mono_font": "", "log_font_size": 10,
            "language": LANGUAGES.iter().position(|(c, _)| *c == lang).unwrap_or(0), "close_exits": false, "flow_fins": true,
            "run_as_admin": false, "check_updates": true, "singbox_latest": false, "log_to_file": true,
            "log_mask": false, "log_dir": "", "log_backup": true, "log_backup_dir": "", "log_backup_keep": 3,
            "log_backup_unit": 1, "log_backup_prune": true, "settings_backup": false, "settings_backup_dir": "",
            "settings_backup_every": 1, "settings_backup_keep": 6, "settings_backup_unit": 1,
            "settings_backup_prune": true, "settings_backup_plain": false,},
        "languages": LANGUAGES.iter().map(|(_, n)| *n).collect::<Vec<_>>(),
        "text_sizes": routedock_core::config::TEXT_SIZES.map(|s| if s == 115 { format!("{s}% ({})", tr("Default")) } else { format!("{s}%") }),
        "themes": [tr("System"), tr("Light"), tr("Dark")],
        "windows": true, "startup_supported": true, "startup": {"registered": false, "window": false, "hidden": false},
        "firewall": false, "log_dir": dir("logs"), "default_log_dir": dir("logs"),
        "default_log_backup_dir": dir("backups/logs"), "default_settings_backup_dir": dir("backups/settings"),
        "log_backup_last": "2026-12-22", "settings_backup_last": "", "backup_busy": false,
        "log_files": {"count": 4, "bytes": 81920, "text": "4 files, 80 KB"},
    });
    let remote = json!({
        "sub_serve": false, "sub_serve_port": 8891, "sub_serve_url": "", "web_ui": false, "web_ui_port": 8892,
        "web_ui_host": "0.0.0.0", "web_ui_port_auto": true, "web_ui_url": "", "web_ui_tls": 0,
        "web_ui_cert_names": "", "web_ui_cert_days": 825, "web_ui_cert_file": "", "web_ui_key_file": "",
        "web_ui_acme_domain": "", "web_ui_acme_email": "", "web_ui_acme_challenge": 0,
        "web_ui_acme_cf_set": false, "web_ui_acme_staging": false, "web_ui_acme_auto_renew": true,
        "web_ui_acme_renew_days": 30, "web_ui_acme_tos": false, "web_ui_acme_status": "", "web_ui_cert": "",
        "web_ui_login": false, "web_ui_pass_set": false, "web_ui_key_set": false, "web_ui_remember_days": 30});
    for (k, v) in remote.as_object().unwrap() {
        all["values"][k] = v.clone();
    }
    // (--https: the dashboard on, with Let's Encrypt and sign-in, all of it set)
    if std::env::args().any(|a| a == "--https") {
        for k in
            ["web_ui", "web_ui_acme_tos", "web_ui_login", "web_ui_pass_set", "web_ui_key_set", "web_ui_acme_cf_set"]
        {
            all["values"][k] = json!(true);
        }
        all["values"]["web_ui_tls"] = json!(3);
        all["values"]["web_ui_acme_challenge"] = json!(1);
        fake_addresses(&mut all["values"], 1);
    }
    all
}

/// The dashboard's part of a save (controller/webdash.rs `web_settings_save`): nothing is opened, the addresses are
/// made up, a password or a token is forgotten at once.
fn fake_remote_save(values: &mut Value) -> Result<(), String> {
    use routedock_core::i18n::tr;
    let password = values["web_ui_password"].as_str().unwrap_or("").chars().count();
    let known = values["web_ui_pass_set"] == json!(true) || values["web_ui_key_set"] == json!(true);
    if values["web_ui_login"] == json!(true) && password == 0 && !known {
        return Err(format!("{}: {}", tr("Web dashboard"), tr("Sign-in needs a password or a key file")));
    }
    let token = values["web_ui_acme_cf_token"].as_str().is_some_and(|t| !t.is_empty());
    let map = values.as_object_mut().unwrap();
    map.remove("web_ui_password");
    map.remove("web_ui_acme_cf_token");
    if password > 0 {
        values["web_ui_pass_set"] = json!(true);
    }
    if token {
        values["web_ui_acme_cf_set"] = json!(true);
    }
    fake_addresses(values, 1);
    Ok(())
}

fn fake_addresses(values: &mut Value, n: u64) {
    let tls = values["web_ui_tls"].as_u64().unwrap_or(0);
    let on = |k: &str| values[k] == json!(true);
    let scheme = if tls == 0 { "http" } else { "https" };
    let web = format!("{scheme}://192.0.2.10:{}/{:032x}/", values["web_ui_port"], 0xfa4e_u64 * n);
    let sub = format!("http://192.0.2.10:{}/{:024x}", values["sub_serve_port"], 0xfa4e_u64 * n);
    let web = if on("web_ui") { web } else { String::new() };
    let sub = if on("sub_serve") { sub } else { String::new() };
    values["web_ui_url"] = json!(web);
    values["sub_serve_url"] = json!(sub);
    values["web_ui_cert"] =
        json!(if tls == 0 { "" } else { "Self-signed · localhost, 192.0.2.10 · until 2029-03-27 (825 days)" });
}

/// The dashboard's buttons (`web_command`): only told; no key file is written, no certificate asked for.
fn fake_remote(cmd: &str, v: &Value, settings: &mut Value, send: &(impl Fn(Value) -> bool + Clone + Send + 'static)) {
    let values = &mut settings["values"];
    match cmd {
        "web_ui_rotate" | "sub_serve_rotate" => {
            static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(2);
            fake_addresses(values, MADE.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
        }
        "web_ui_key_make" => values["web_ui_key_set"] = json!(true),
        "web_ui_auth_clear" => {
            values[if v["what"] == "key" { "web_ui_key_set" } else { "web_ui_pass_set" }] = json!(false);
        }
        "web_ui_cert_read" => {
            send(json!({"ev": "web_cert", "text": format!("example.com · until 2027-03-01 (68 days) {}", v["path"])}));
            return;
        }
        "web_ui_acme_issue" => {
            let send = send.clone();
            thread::spawn(move || {
                for text in
                    ["Let's Encrypt: starting", "Let's Encrypt: checking the domain", "Let's Encrypt failed: made up"]
                {
                    send(json!({"ev": "web_acme", "text": text}));
                    thread::sleep(Duration::from_millis(1500));
                }
            });
            return;
        }
        _ => {
            send(json!({"ev": "info", "message": cmd}));
            return;
        }
    }
    send(json!({"ev": "settings", "settings": settings}));
}

fn serve_window(
    stream: std::net::TcpStream,
    send: impl Fn(Value) -> bool + Clone + Send + 'static,
    lang: &str,
    mut child: std::process::Child,
    mut lock: Option<FakeLock>,
) {
    routedock_core::i18n::apply(&json!({"language": lang}));
    let mut raw: Value = serde_json::from_str(include_str!("sample-graph.json")).unwrap();
    // (--programs: the router's first rule is of programs, to see the program picker; the IF has several conditions)
    if std::env::args().any(|a| a == "--programs") {
        raw["routers"][1]["rules"][0]["match"] = json!({"process_name": ["chrome.exe", "C:\\Games\\game.exe"]});
        raw["routers"][0]["rules"][0]["match"] = json!({"geoip": ["jp"], "domain_suffix": ["example.com", "ads.example.net"], "process_name": ["chrome.exe"]});
    }
    // (a switch block, for the home page)
    raw["routers"].as_array_mut().unwrap().push(
        json!({"id": "work", "name": "업무 시간", "style": "if", "switch": true,
        "switch_on": true, "rules": [{"id": "w1", "match": {}, "target": "tokyo"}], "default": "direct",
        "pos": [380, -300]}),
    );
    // (--readme: the board of the README's pictures, in English, with every card running)
    let readme = std::env::args().any(|a| a == "--readme");
    if readme {
        raw = serde_json::from_str(include_str!("readme-graph.json")).unwrap();
    }
    // (--devices: a WireGuard card "wg" with devices of short and long names, a DNS block "dns", to --edit)
    if std::env::args().any(|a| a == "--devices") {
        let peer = |name: &str, n: u8| json!({"name": name, "address": format!("10.66.0.{n}"), "private_key": "", "public_key": "", "preshared_key": ""});
        let peers = json!([
            peer("기기 1", 2),
            peer("거실 태블릿 (아이들이 같이 쓰는 것)", 3),
            peer("Notebook-of-the-living-room", 254)
        ]);
        raw["inbounds"].as_array_mut().unwrap().push(json!({"id": "wg", "name": "WireGuard", "type": "wireguard",
            "target": "direct", "pos": [40, 520], "inbound": {"type": "wireguard", "port": 51820,
            "wg_address": "10.66.0.1/24", "wg_peers": peers.to_string()}}));
    }
    // (--grouped: a group with ports, lying over blocks that are not in it)
    if std::env::args().any(|a| a == "--grouped") {
        let g = routedock_core::graph::validate(&raw);
        raw = Value::Object(grouped(g));
    }
    // (--bent: links at right angles, some with points they bend at, one straight, one a curve)
    if std::env::args().any(|a| a == "--bent") {
        raw["line_shape"] = json!("square");
        raw["lines"] = json!({
            "pc>mixed": {"points": [[-60, 200]]},
            "lan>router1": {"points": [[330, 340], [560, 460]]},
            "O1>tokyo": {"points": [[1480, -80], [1700, 60]]},
            "router1/k3>block": {"shape": "straight"},
            "O2>direct": {"shape": "curve", "points": [[1500, -40], [1100, -40]]},
        });
    }
    // (--empty: nothing on the board yet, with the first-run guide)
    let empty = std::env::args().any(|a| a == "--empty");
    if empty {
        raw = json!({});
    }
    let graph = Arc::new(Mutex::new(routedock_core::graph::validate(&raw)));
    // (--card-error: a card that could not start)
    let card_error = std::env::args().any(|a| a == "--card-error");
    let app_on = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (mut undo, mut redo): (Vec<Graph>, Vec<Graph>) = (vec![], vec![]);
    let mut snippets: Vec<Value> = vec![];
    let on: &[&str] = if readme { &["browser", "apps", "Phone"] } else { &["mixed"] };
    let running = Arc::new(Mutex::new(on.iter().map(|s| s.to_string()).collect::<Vec<_>>()));
    // the open editor's block: (its id, its kind, the block as opened, the draft)
    // the profiles, by name, and the one the board is (--no-profile: none yet)
    let mut profiles: std::collections::BTreeMap<String, Graph> = Default::default();
    let mut profile = String::new();
    if !std::env::args().any(|a| a == "--no-profile") {
        let mut other = graph.lock().unwrap().clone();
        other.get_mut("routers").and_then(Value::as_array_mut).and_then(Vec::pop);
        profiles.insert("집".into(), graph.lock().unwrap().clone());
        profiles.insert("회사".into(), other);
        profile = "집".into();
    }
    // the connections closed by the window (their ids)
    let mut closed: Vec<String> = Vec::new();
    let mut draft: Option<(String, String, Value, Value)> = None;
    // the speed test's choices (the settings' speed_*) and whether a run is going
    let mut glob = Graph::new();
    glob.insert("test_sites".into(), json!(["example.com"]));
    let mut settings = fake_settings(lang);
    if std::env::args().any(|a| a == "--light") {
        settings["values"]["theme"] = json!(1);
    }
    let vms = fake_bypass::new();
    // (--color <#rrggbb>: the theme's colour)
    let args: Vec<String> = std::env::args().collect();
    if let Some(color) = args.iter().position(|a| a == "--color").and_then(|i| args.get(i + 1)) {
        settings["values"]["theme_color"] = json!(color);
    }
    // (--large: the text at its largest)
    if std::env::args().any(|a| a == "--large") {
        settings["values"]["text_size"] = json!(3);
    }
    fake_routines(
        &mut settings,
        json!([
            {"id": "work", "name": "회사", "start": [
                {"at": "while", "cond": {"if": "group", "group": {"all": true, "items": [{"if": "wired"},
                    {"if": "gateway", "ip": "10.0.0.1"}]}}},
                {"at": "while", "cond": {"if": "wifi", "name": "Office"}}],
                "only": {"items": [{"if": "days", "days": 31}]},
                "steps": [{"do": "profile", "name": "회사"}, {"do": "wait", "secs": 5},
                    {"do": "if", "when": {"items": [{"if": "reach", "target": "https://intra.example"}]},
                        "then": [{"do": "card", "id": "mixed", "start": true}],
                        "other": [{"do": "notify", "text": "회사 서버에 연결할 수 없습니다"}]}],
                "end": {"do": "restore"}},
            {"id": "night", "name": "밤", "on": false, "start": [{"at": "time", "time": "22:00", "days": 31}],
                "steps": [{"do": "card", "id": "mixed", "start": false}]},
            {"id": "bad", "name": "", "start": [{"at": "while", "cond": {"if": "range", "cidr": "10.0"}}],
                "steps": [{"do": "switch", "name": "업무 시간", "on": true}]}]),
    );
    if readme {
        // (the pictures show the font of an English Windows)
        settings["values"]["ui_font"] = json!("Segoe UI");
        fake_routines(
            &mut settings,
            json!([
                {"id": "work", "name": "At the office", "start": [
                    {"at": "while", "cond": {"if": "group", "group": {"all": true, "items": [{"if": "wired"},
                        {"if": "range", "cidr": "10.20.0.0/16"}]}}}],
                    "only": {"items": [{"if": "days", "days": 31}]},
                    "steps": [{"do": "profile", "name": "Office"}, {"do": "notify", "text": "Office network"}],
                    "end": {"do": "restore"}},
                {"id": "night", "name": "Night", "start": [{"at": "time", "time": "22:00", "days": 127}],
                    "steps": [{"do": "card", "id": "Phone", "start": false}]}]),
        );
        settings["routine_targets"]["cards"] = json!([{"id": "Phone", "name": "Phone"}]);
        settings["routine_targets"]["switches"] = json!(["Kill switch"]);
    }
    settings["hotkeys"] = json!({"app": "Ctrl+Alt+P", "switch": "", "group": "", "switches": ["업무 시간", "IF 2"],
        "groups": [], "switch_index": 0, "group_index": 0, "error": ""});
    let update_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // (--update-failed: the last update did not go through)
    let update_failed = std::env::args().any(|a| a == "--update-failed");
    let speed_busy = Arc::new(Mutex::new(false));
    let conn_busy = Arc::new(Mutex::new(false));
    let mut lines = BufReader::new(stream).lines();
    // (a change that waited for its confirmation, done now)
    let mut confirmed: Option<Value> = None;
    loop {
        let v = match confirmed.take() {
            Some(v) => {
                if let Some(l) = lock.as_mut().filter(|_| v["cmd"].as_str().is_some_and(|c| c.starts_with("lock_"))) {
                    l.change(&v, &send);
                    continue;
                }
                v
            }
            None => {
                let Some(Ok(line)) = lines.next() else { break };
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                // (what is typed for the lock is not printed)
                let mut shown = v.clone();
                if v["cmd"].as_str().is_some_and(|c| c.starts_with("lock_")) && v["text"].is_string() {
                    shown["text"] = json!("…");
                }
                println!("window → core: {shown}");
                if let Some(l) = lock.as_mut()
                    && l.takes(&v, &send, &mut confirmed)
                {
                    continue;
                }
                v
            }
        };
        settings["bypass"] = vms.lock().unwrap().clone();
        let cmd = v["cmd"].as_str().unwrap_or("");
        if cmd == "hello" {
            assert_eq!(v["panel"], false);
            // (--edit <block>: its sheet is open from the start)
            let args: Vec<String> = std::env::args().collect();
            confirmed = args
                .iter()
                .position(|a| a == "--edit")
                .and_then(|i| args.get(i + 1))
                .map(|id| json!({"cmd": "edit_open", "id": id}));
            let c = canvas(&graph.lock().unwrap(), &running.lock().unwrap());
            let list = cards(&graph.lock().unwrap(), &running.lock().unwrap(), card_error);
            settings["app_on"] = json!(true);
            // (as the real one: the speed test's choices come inside "conn" at the start)
            let mut conn = conn_sites(&glob, false);
            conn["speed"] = speed_info(&graph.lock().unwrap(), &glob, *speed_busy.lock().unwrap())["speed"].take();
            send(
                json!({"ev": "hello", "language": lang, "welcome": empty, "tech_terms": false, "canvas": c, "cards": list,
                "conn": conn, "add_menu": add_menu(),
                "logs": (0..300).map(|i| log_entry(i, &log_cards(&list))).collect::<Vec<_>>(),
                "stats": {"": {"up": 3.1e7, "down": 1.4e9, "tcp": 0, "udp": 0}},
                "history": stat_history(&graph.lock().unwrap()),
                "lock": lock.as_ref().map_or(json!({}), FakeLock::json),
                // (--update: a newer version is known already)
                "update": {"status": "", "busy": false, "release": args.iter().any(|a| a == "--update").then(||
                    json!({"version": "4.1.0", "asset": "RouteDock-4.1.0-windows-x64.zip", "size": 48_234_496, "url": "",
                        "notes": "## New\n- **Hotkeys** for the switches"})), "current": "4.0.0", "failure": update_failed.then(
                    || json!({"message": "The new files could not be put in place", "action": "setup"}))},
                "profiles": {"list": profiles.keys().collect::<Vec<_>>(), "current": profile},
                "settings": settings}),
            );
            // `--way`: a connection's way as if asked for, again and again (to look at it)
            if args.iter().any(|a| a == "--way") {
                let (send, way) = (send.clone(), route(&c, list[0]["id"].as_str().unwrap_or(""), ""));
                thread::spawn(move || {
                    loop {
                        thread::sleep(Duration::from_secs(5));
                        if !send(way.clone()) {
                            break;
                        }
                    }
                });
            }
            // a log line or two a second
            {
                let (send, cards) = (send.clone(), log_cards(&list));
                thread::spawn(move || {
                    for i in 300.. {
                        thread::sleep(Duration::from_millis(700));
                        if !send(json!({"ev": "log", "entries": [log_entry(i, &cards)]})) {
                            break;
                        }
                    }
                });
            }
            // made-up traffic on the links, a message a second (controller.rs `send_flow`): each busy at its own pace,
            // every fourth not at all, all quiet for a few seconds now and then
            {
                let (send, graph, running) = (send.clone(), graph.clone(), running.clone());
                thread::spawn(move || {
                    for tick in 0u32.. {
                        thread::sleep(Duration::from_secs(1));
                        let links = canvas(&graph.lock().unwrap(), &running.lock().unwrap())["links"]
                            .as_array()
                            .map_or(0, Vec::len);
                        let quiet = tick % 25 >= 20;
                        let rate = |i: usize, most: f64| {
                            if quiet || i % 4 == 3 {
                                return 0.0;
                            }
                            most * 10f64.powi(i as i32 % 3) * (1.2 + (tick as f64 / 3.0 + i as f64).sin())
                        };
                        let up: Vec<f64> = (0..links).map(|i| rate(i, 6e3)).collect();
                        let down: Vec<f64> = (0..links).map(|i| rate(i + usize::from(i % 4 == 2), 9e4)).collect();
                        let conns: Vec<f64> =
                            (0..links).map(|i| if quiet { 0.0 } else { ((tick as usize + i) % 3) as f64 }).collect();
                        if !send(json!({"ev": "flow", "up": up, "down": down, "conns": conns})) {
                            break;
                        }
                    }
                });
            }
            // the traffic, once a second (controller.rs `tick`)
            {
                let (send, app_on, running, graph) = (send.clone(), app_on.clone(), running.clone(), graph.clone());
                thread::spawn(move || {
                    let (mut up, mut down) = (3.1e7, 1.4e9);
                    for t in 1u32.. {
                        thread::sleep(Duration::from_secs(1));
                        let on =
                            app_on.load(std::sync::atomic::Ordering::SeqCst) && !running.lock().unwrap().is_empty();
                        let wave = |most: f64, pace: f64| if on { most * (1.2 + (t as f64 / pace).sin()) } else { 0.0 };
                        let (u, d) = (wave(2.1e5, 4.0), wave(1.9e6, 3.0));
                        (up, down) = (up + u, down + d);
                        let (tcp, udp) = if on { (9 + t % 5, t % 3) } else { (0, 0) };
                        let meta = stat_meta(&graph.lock().unwrap());
                        let all = json!({"up": up, "down": down, "tcp": tcp, "udp": udp, "total": 18_240 + t,
                            "failed": 12, "blocked": 1_305});
                        let mut stats = json!({"": all});
                        for (i, id) in ids(&meta, "cards").iter().enumerate() {
                            let part = |n: f64| (n * share(i, 0.0)).round();
                            stats[id] = json!({"up": part(up), "down": part(down), "tcp": part(tcp as f64) as u64,
                                "udp": 0, "total": part(18_240.0) as u64, "failed": i, "blocked": 0});
                        }
                        if !send(json!({"ev": "stats", "point": stat_point(&meta, u, d, t as f64), "stats": stats})) {
                            break;
                        }
                    }
                });
            }
            // a card starts and stops by itself: only that is told, as the real core does
            let (send, graph, running) = (send.clone(), graph.clone(), running.clone());
            thread::spawn(move || {
                loop {
                    thread::sleep(Duration::from_secs(3));
                    if card_error {
                        break;
                    }
                    let list = {
                        let mut r = running.lock().unwrap();
                        match r.iter().position(|x| x == "lan") {
                            Some(i) => {
                                r.remove(i);
                            }
                            None => r.push("lan".into()),
                        }
                        r.clone()
                    };
                    // (the graph is never locked while `running` is: elsewhere it goes first)
                    let list = cards(&graph.lock().unwrap(), &list, false);
                    let Some(card) = list.into_iter().find(|c| c["id"] == "lan") else { break };
                    if !send(json!({"ev": "card", "card": card})) {
                        break;
                    }
                }
            });
            continue;
        }
        // the home page: RouteDock's own switch, a card's, a switch block's
        if cmd == "home_power" {
            let on = v["on"] == json!(true);
            app_on.store(on, std::sync::atomic::Ordering::SeqCst);
            settings["app_on"] = json!(on);
            send(json!({"ev": "settings", "settings": settings}));
            continue;
        }
        if cmd == "wizard_info" {
            let g = graph.lock().unwrap();
            send(json!({"ev": "wizard_info", "port": routedock_core::wizard::port(&g, |_| true),
                "exits": routedock_core::wizard::exits(&g), "pc": "", "pc_can": true, "password": "7f3a9c21b0"}));
            continue;
        }
        if cmd == "start" || cmd == "stop" {
            let id = v["id"].as_str().unwrap_or("").to_string();
            running.lock().unwrap().retain(|r| *r != id);
            let find =
                |r: &[String]| cards(&graph.lock().unwrap(), r, card_error).into_iter().find(|c| c["id"] == json!(id));
            let now = running.lock().unwrap().clone();
            let Some(mut card) = find(&now) else { continue };
            if cmd == "start" {
                card["state"] = json!("starting");
            }
            send(json!({"ev": "card", "card": card}));
            if cmd == "start" {
                // (one that cannot start fails again)
                let fails = card_error && id == "lan";
                if !fails {
                    running.lock().unwrap().push(id.clone());
                }
                let now = running.lock().unwrap().clone();
                let card = find(&now);
                let send = send.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(1500));
                    send(json!({"ev": "card", "card": card}));
                });
            }
            continue;
        }
        if cmd == "set_switch" {
            let mut g = graph.lock().unwrap();
            let r = g.get_mut("routers").and_then(Value::as_array_mut);
            if let Some(r) = r.and_then(|a| a.iter_mut().find(|r| r["id"] == v["id"])) {
                r["switch_on"] = v["on"].clone();
            }
            let r = running.lock().unwrap();
            send(
                json!({"ev": "graph", "canvas": canvas(&g, &r), "cards": cards(&g, &r, card_error), "stat_meta": stat_meta(&g)}),
            );
            continue;
        }
        if cmd == "reach_check" {
            let ok = !v["target"].as_str().unwrap_or("").contains("nas");
            let text = routedock_core::i18n::tr(if ok { "It answers" } else { "No answer" });
            send(json!({"ev": "reach", "target": v["target"], "via": v["via"], "ok": ok, "text": text}));
            continue;
        }
        if cmd == "routines_save" {
            fake_routines(&mut settings, v["routines"].clone());
            send(json!({"ev": "settings", "settings": settings}));
            continue;
        }
        if cmd.starts_with("profile_") {
            let name = v["name"].as_str().unwrap_or("").to_string();
            let mut g = graph.lock().unwrap();
            let message = match cmd {
                "profile_save" => {
                    profiles.insert(name.clone(), g.clone());
                    profile = name.clone();
                    "Saved profile '{name}'"
                }
                "profile_load" => {
                    if !profile.is_empty() {
                        profiles.insert(profile.clone(), g.clone());
                    }
                    *g = profiles[&name].clone();
                    profile = name.clone();
                    let r = running.lock().unwrap();
                    send(json!({"ev": "graph", "canvas": canvas(&g, &r), "cards": cards(&g, &r, card_error),
                        "stat_meta": stat_meta(&g)}));
                    "Switched to profile '{name}'"
                }
                _ => {
                    profiles.remove(&name);
                    if profile == name {
                        profile.clear();
                    }
                    "Deleted profile '{name}'"
                }
            };
            send(json!({"ev": "info", "message": routedock_core::i18n::tr(message).replace("{name}", &name)}));
            send(
                json!({"ev": "profiles", "profiles": {"list": profiles.keys().collect::<Vec<_>>(), "current": profile}}),
            );
            continue;
        }
        if cmd == "close_connections" {
            closed.extend(v["items"].as_array().into_iter().flatten().filter_map(|i| i[1].as_str()).map(String::from));
            continue;
        }
        if cmd == "connections" {
            send(connections(&cards(&graph.lock().unwrap(), &running.lock().unwrap(), card_error), &closed));
            continue;
        }
        if cmd == "usage_series" {
            send(usage_series(&graph.lock().unwrap(), &v));
            continue;
        }
        // the rule tester (controller.rs `rule_test`, its main lines)
        if cmd == "rule_test" {
            send(rule_test(&graph.lock().unwrap(), &v));
            continue;
        }
        if cmd == "link_check" {
            send(link_check(&graph.lock().unwrap(), &v));
            continue;
        }
        // the snippets, kept while it runs (controller.rs `snippet_command`)
        if cmd == "snippet_save" || cmd == "snippet_delete" {
            use routedock_core::snippets::{default_name, take};
            let g = graph.lock().unwrap();
            if cmd == "snippet_save" {
                let keys: Vec<&str> = v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                snippets.extend(take(&g, &keys, &default_name(&g, &keys)));
            } else if let Some(i) = v["index"].as_u64().map(|i| i as usize).filter(|i| *i < snippets.len()) {
                snippets.remove(i);
            }
            send(json!({"ev": "snippets", "list": snippets.iter().map(|s| s["name"].clone()).collect::<Vec<_>>()}));
            continue;
        }
        // the way of a log line's connection
        if cmd == "route_of" {
            let c = canvas(&graph.lock().unwrap(), &running.lock().unwrap());
            send(route(&c, v["id"].as_str().unwrap_or(""), v["message"].as_str().unwrap_or("")));
            continue;
        }
        // the connection test (controller.rs `conn_test`, `add_test_site`, "conn_method", "conn_pings")
        if matches!(cmd, "conn_test" | "conn_method" | "conn_pings" | "test_site_add" | "test_site_remove") {
            let mut busy = conn_busy.lock().unwrap();
            if *busy {
                continue;
            }
            let mut own = glob.get("test_sites").and_then(Value::as_array).cloned().unwrap_or_default();
            match cmd {
                "conn_test" => {
                    let id = v["id"].as_str().unwrap_or("");
                    let name = routedock_core::graph::find(&graph.lock().unwrap(), id)
                        .and_then(|(_, n)| n["name"].as_str().map(String::from))
                        .unwrap_or_default();
                    *busy = true;
                    let (send, busy, glob) = (send.clone(), conn_busy.clone(), glob.clone());
                    thread::spawn(move || fake_conn(&send, &name, &glob, &busy));
                    continue;
                }
                "conn_method" => {
                    glob.insert("test_method".into(), v["method"].clone());
                }
                "conn_pings" => {
                    glob.insert("test_pings".into(), v["pings"].clone());
                }
                "test_site_add" => match routedock_core::config::test_site_host(v["text"].as_str().unwrap_or("")) {
                    Some(host) => own.push(json!(host)),
                    None => {
                        send(
                            json!({"ev": "error", "message": format!("{}: {}", routedock_core::i18n::tr("Cannot add"),
                            routedock_core::i18n::tr("Enter a site name like example.com"))}),
                        );
                        continue;
                    }
                },
                _ => own.retain(|h| *h != v["host"]),
            }
            glob.insert("test_sites".into(), Value::Array(own));
            send(json!({"ev": "conn_sites", "conn": conn_sites(&glob, false)}));
            continue;
        }
        // the minimap on or off (kept with the settings)
        if cmd == "canvas_minimap" {
            settings["values"]["canvas_minimap"] = json!(v["on"] == json!(true));
            continue;
        }
        // the settings page (controller.rs `save_settings`, "startup")
        if cmd == "settings_save" {
            let mut values = v["values"].clone();
            let domains = values["allowed_domains"].as_str().unwrap_or("").replace(';', ",");
            let domains: Vec<&str> = domains.split(',').map(str::trim).filter(|d| !d.is_empty()).collect();
            if domains.is_empty() {
                send(json!({"ev": "error", "message": format!("{}: {}", routedock_core::i18n::tr("Allowed domains"),
                    routedock_core::i18n::tr("Enter at least one (* allows all)"))}));
                continue;
            }
            values["allowed_domains"] = json!(domains.join(", "));
            if let Err(e) = fake_remote_save(&mut values) {
                send(json!({"ev": "error", "message": e}));
                continue;
            }
            settings["values"] = values;
            let code = routedock_core::i18n::LANGUAGES[settings["values"]["language"].as_u64().unwrap_or(0) as usize].0;
            let language = json!({"ev": "language", "language": code, "tech_terms": settings["values"]["tech_terms"]});
            routedock_core::i18n::apply(&language);
            send(language);
            send(json!({"ev": "settings", "settings": settings}));
            send(json!({"ev": "info", "message": routedock_core::i18n::tr("Settings saved")}));
            continue;
        }
        if cmd.starts_with("web_ui_") || cmd == "sub_serve_rotate" {
            fake_remote(cmd, &v, &mut settings, &send);
            continue;
        }
        if cmd.starts_with("bypass_") {
            fake_bypass::command(&v, &vms, &settings, &send);
            continue;
        }
        if let "startup" | "startup_window" | "startup_hidden" = cmd {
            let key = cmd.strip_prefix("startup_").unwrap_or("registered");
            settings["startup"][key] = json!(v["on"] == json!(true));
            send(json!({"ev": "settings", "settings": settings}));
            continue;
        }
        // what the settings do at once (controller.rs "firewall", "log_files_delete", "backup_now", "backup",
        // "restore", "restart"): only told here, nothing is written, deleted or restarted
        if cmd == "firewall" {
            // (as the core: not known while it is changed)
            settings["firewall"] = Value::Null;
            send(json!({"ev": "settings", "settings": settings}));
            settings["firewall"] = json!(v["on"] == json!(true));
            let (send, settings) = (send.clone(), settings.clone());
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(3000));
                send(json!({"ev": "settings", "settings": settings}));
            });
            continue;
        }
        if cmd == "log_files_delete" {
            settings["log_files"] =
                json!({"count": 0, "bytes": 0, "text": routedock_core::i18n::tr("No saved log files")});
            send(json!({"ev": "settings", "settings": settings}));
            continue;
        }
        if ["backup_now", "backup", "restore", "restart"].contains(&cmd) {
            send(json!({"ev": "info", "message": format!("{cmd}: {} {}", v["what"], v["path"])}));
            continue;
        }
        // the hotkeys (controller.rs `hotkey_set`): kept, not registered; F9 is "taken"
        if cmd == "hotkey_set" {
            let which = v["which"].as_str().unwrap_or("");
            let h = &mut settings["hotkeys"];
            match which.strip_suffix("_id") {
                Some(w) => h[format!("{w}_index")] = v["index"].clone(),
                None => {
                    for other in ["app", "switch", "group"] {
                        if h[other] == v["key"] {
                            h[other] = json!("");
                        }
                    }
                    h[which] = v["key"].clone();
                }
            }
            let taken = ["app", "switch", "group"].iter().any(|k| h[k] == "F9");
            let why = routedock_core::i18n::tr("used by another program or by the system");
            h["error"] = json!(if taken { format!("F9: {why}") } else { String::new() });
            send(json!({"ev": "settings", "settings": settings}));
            continue;
        }
        // a made-up update (controller.rs `check_update` and on): nothing is looked up, downloaded or installed
        if let Some(what) = cmd.strip_prefix("update_") {
            use std::sync::atomic::Ordering;
            let news = |busy: bool, found: bool| {
                let release = found.then(|| {
                    json!({"version": "4.1.0", "asset": "RouteDock-4.1.0-windows-x64.zip", "size": 48_234_496,
                    "url": "", "notes": "## New\n- **Hotkeys** for the switches and groups\n- Text size and fonts\n\n## Fixed\n- The window keeps its place on `two displays`"})
                });
                let status = match (busy, found) {
                    (true, false) => routedock_core::i18n::tr("Checking for updates…"),
                    (_, true) => {
                        routedock_core::i18n::tr("Version {version} is available").replace("{version}", "4.1.0")
                    }
                    _ => String::new(),
                };
                json!({"ev": "update", "update": {"status": status, "busy": busy, "release": release,
                    "current": "4.0.0", "failure": null}})
            };
            match what {
                "check" => {
                    send(news(true, false));
                    let send = send.clone();
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(1200));
                        send(news(false, true));
                        send(json!({"ev": "update_dialog"}));
                    });
                }
                "download" | "fallback" => {
                    update_cancel.store(false, Ordering::SeqCst);
                    send(news(true, true));
                    let (send, cancel) = (send.clone(), update_cancel.clone());
                    thread::spawn(move || {
                        let steps = 100u64;
                        // (connecting: how much there is is not known yet)
                        thread::sleep(Duration::from_millis(3000));
                        for i in 1..=steps {
                            thread::sleep(Duration::from_millis(100));
                            if cancel.load(Ordering::SeqCst) {
                                break;
                            }
                            send(json!({"ev": "update_progress", "done": 48_234_496 * i / steps, "total": 48_234_496}));
                        }
                        let path = if cancel.load(Ordering::SeqCst) { "" } else { "C:/fake/RouteDock-4.1.0.zip" };
                        send(news(false, true));
                        send(json!({"ev": "update_ready", "path": path}));
                    });
                }
                "cancel" => update_cancel.store(true, Ordering::SeqCst),
                "failure_seen" => {
                    send(news(false, false));
                }
                _ => {
                    send(json!({"ev": "info", "message": format!("{cmd}: {}", v["path"])}));
                }
            }
            continue;
        }
        // the speed test (controller.rs `test_speed` / `speed_command`): its choices, and a made-up run
        if cmd == "speed_settings" {
            for k in ["speed_server", "speed_bytes", "speed_streams"] {
                if !v[k].is_null() {
                    glob.insert(k.into(), v[k].clone());
                }
            }
            send(speed_info(&graph.lock().unwrap(), &glob, *speed_busy.lock().unwrap()));
            continue;
        }
        // your own speed test servers (controller.rs `speed_command`)
        if cmd == "speed_server_add" || cmd == "speed_server_remove" {
            use routedock_core::{i18n::tr, speedtest};
            let mut list = glob.get("speed_servers").and_then(Value::as_array).cloned().unwrap_or_default();
            if cmd == "speed_server_add" {
                let id = (1..).map(|i| format!("custom-{i}")).find(|id| !list.iter().any(|x| x["id"] == json!(id)));
                let id = id.expect("a free id");
                let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
                match speedtest::custom_server(&id, &s("name"), &s("download"), &s("upload")) {
                    Ok(server) => {
                        list.push(server);
                        glob.insert("speed_server".into(), json!(id));
                    }
                    Err(e) => {
                        send(json!({"ev": "error", "message": format!("{}: {e}", tr("Cannot add"))}));
                        continue;
                    }
                }
            } else {
                list.retain(|x| x["id"] != v["id"]);
                if glob.get("speed_server") == Some(&v["id"]) {
                    glob.insert("speed_server".into(), json!("auto"));
                }
            }
            glob.insert("speed_servers".into(), Value::Array(list));
            send(speed_info(&graph.lock().unwrap(), &glob, *speed_busy.lock().unwrap()));
            continue;
        }
        let speed_target = match cmd {
            "speed_test" => v["target"].as_str().map(String::from),
            "node_action" if v["action"] == "speed" => v["key"].as_str().map(|k| format!("exit:{k}")),
            _ => None,
        };
        if let Some(target) = speed_target {
            let mut busy = speed_busy.lock().unwrap();
            if *busy {
                send(json!({"ev": "warn", "message": routedock_core::i18n::tr("A speed test is already running")}));
                continue;
            }
            *busy = true;
            let id = target.strip_prefix("exit:").unwrap_or(&target).to_string();
            let name = routedock_core::graph::find(&graph.lock().unwrap(), &id)
                .and_then(|(_, n)| n["name"].as_str().map(String::from))
                // (a card: no name here, the window has it)
                .unwrap_or_default();
            if cmd == "node_action" {
                send(json!({"ev": "speed_open"}));
            }
            let (send, busy, settings) = (send.clone(), speed_busy.clone(), routedock_core::speedtest::settings(&glob));
            thread::spawn(move || fake_speed(&send, &target, &name, settings.1, settings.2, &busy));
            continue;
        }
        // Run / Stop from a card's menu
        if cmd == "node_action" && v["action"] == "toggle" {
            let key = v["key"].as_str().unwrap_or("").to_string();
            let g = graph.lock().unwrap();
            let mut r = running.lock().unwrap();
            match r.iter().position(|x| *x == key) {
                Some(i) => {
                    r.remove(i);
                }
                None => r.push(key),
            }
            send(
                json!({"ev": "graph", "canvas": canvas(&g, &r), "cards": cards(&g, &r, card_error), "stat_meta": stat_meta(&g)}),
            );
            continue;
        }
        // the block editor (controller.rs `editor`)
        let open = match cmd {
            "edit_open" => v["id"].as_str().map(String::from),
            "node_action" if v["action"] == "edit" => v["key"].as_str().map(String::from),
            _ => None,
        };
        if let Some(key) = open {
            let id = key.strip_suffix("/out").unwrap_or(&key).to_string();
            let g = graph.lock().unwrap();
            // (a canvas group: its row, key "group:<id>")
            let row = id.strip_prefix("group:").and_then(|gid| {
                g.get("groups")?.as_array()?.iter().find(|r| r["id"] == json!(gid)).map(|r| ("group", r.clone()))
            });
            match row.or_else(|| routedock_core::graph::find(&g, &id).map(|(k, n)| (k, n.clone()))) {
                Some((kind, node)) if kind == "group" => {
                    send(form_msg(&g, kind, &node, &node));
                    draft = Some((id, kind.to_string(), node.clone(), node));
                }
                Some((kind, mut node)) if matches!(kind, "inbound" | "outbound" | "router" | "relay") => {
                    routedock_core::form::on_open(kind, &mut node);
                    routedock_core::form::refresh_ifaces();
                    send(form_msg(&g, kind, &node, &node));
                    draft = Some((id, kind.to_string(), node.clone(), node));
                }
                _ => {
                    send(
                        json!({"ev": "error", "message": routedock_core::i18n::tr("This block has no settings to edit yet")}),
                    );
                }
            }
            continue;
        }
        if cmd == "edit_close" {
            draft = None;
            continue;
        }
        if matches!(cmd, "edit_preview" | "edit_action" | "edit_save") {
            let Some((id, kind, base, node)) = draft.clone() else { continue };
            let values = v["values"].as_object().cloned().unwrap_or_default();
            let mut node = routedock_core::form::apply(&kind, &node, &values);
            let mut g = graph.lock().unwrap();
            if cmd == "edit_action" {
                match routedock_core::form::act(&g, &kind, &node, v["action"].as_str().unwrap_or(""), &values) {
                    Ok(done) => {
                        node = done.node;
                        if let Some((title, text)) = done.show {
                            send(json!({"ev": "show_text", "title": title, "text": text}));
                        }
                        if let Some((title, text)) = done.qr {
                            send(json!({"ev": "show_qr", "title": title, "text": text}));
                        }
                        if let Some((ok, title, text)) = done.notice {
                            send(json!({"ev": "notice", "ok": ok, "title": title, "text": text}));
                        }
                    }
                    Err(m) if !m.is_empty() => {
                        send(json!({"ev": "form_errors", "errors": [m]}));
                    }
                    Err(_) => {}
                }
            }
            if cmd != "edit_save" {
                send(form_msg(&g, &kind, &node, &base));
                draft = Some((id, kind, base, node));
                continue;
            }
            let errors = routedock_core::form::errors(&g, &kind, &node);
            if !errors.is_empty() {
                draft = Some((id, kind, base, node));
                send(json!({"ev": "form_errors", "errors": errors}));
                continue;
            }
            undo.push(g.clone());
            redo.clear();
            *g = routedock_core::form::with_node(&g, &kind, &node);
            draft = None;
            send(json!({"ev": "graph", "canvas": canvas(&g, &running.lock().unwrap())}));
            send(json!({"ev": "form_saved", "id": id}));
            continue;
        }
        // what the core answers with a result, not a new graph (controller.rs `node_action`)
        if cmd == "node_action" {
            use routedock_core::i18n::tr;
            let key = v["key"].as_str().unwrap_or("").to_string();
            let answered = match v["action"].as_str().unwrap_or("") {
                // a made-up round: "…" now, a time a moment later (the next block slow, the one after failing)
                "latency" => {
                    let send = send.clone();
                    let badges = |text: &str, tone: u8| json!({"badges": {&key: [text, tone]}, "progress": ""});
                    send(json!({"ev": "latency", "latency": {"badges": {&key: ["…", 0]},
                        "progress": tr("Testing… {done}/{total}").replace("{done}", "0").replace("{total}", "1")}}));
                    let tone = (key.len() % 3) as u8 + 1;
                    let text = ["", "84 ms", "620 ms", "✕"][tone as usize].to_string();
                    let done = badges(&text, tone);
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(900));
                        send(json!({"ev": "latency", "latency": done}));
                    });
                    true
                }
                "copy" => {
                    send(json!({"ev": "show_text", "title": "", "text": format!("socks5://127.0.0.1:7890#{key}")}))
                }
                "qr" => send(json!({"ev": "show_qr", "title": key,
                    "text": format!("socks5://192.168.0.10:7890#{key}")})),
                "exit_ip" => {
                    send(json!({"ev": "info", "message": tr("Checking the exit's address and DNS servers…")}));
                    let send = send.clone();
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(1200));
                        send(json!({"ev": "show_text", "title": key, "text": "203.0.113.7 (JP)\nDNS: 1.1.1.1"}));
                    });
                    true
                }
                "pc" | "pc.off" | "pc.restore" => {
                    send(json!({"ev": "notice", "ok": false, "title": tr("PC (system proxy)"), "text": "fake core"}))
                }
                _ => false,
            };
            if answered {
                continue;
            }
        }
        let mut g = graph.lock().unwrap();
        let before = routedock_core::graph::canvas_keys(&g);
        let mut made: Option<Result<String, String>> = None;
        let changed = match cmd {
            "undo" | "redo" => {
                let (from, to) = if cmd == "undo" { (&mut undo, &mut redo) } else { (&mut redo, &mut undo) };
                match from.pop() {
                    Some(prev) => {
                        to.push(std::mem::replace(&mut *g, prev));
                        true
                    }
                    None => false,
                }
            }
            "wizard_make" => {
                let before = g.clone();
                let mut servers = Graph::new();
                servers.insert("sub_servers".into(), json!(r#"[{"name": "A", "outbound": {"type": "trojan", "host": "a.example", "port": 443, "password": "x"}}]"#));
                let r = routedock_core::wizard::make(&mut g, &v, Some(&servers));
                match &r {
                    Ok(_) => undo.push(before),
                    Err(e) => {
                        send(json!({"ev": "wizard", "stage": "refused", "error": e}));
                    }
                }
                let ok = r.is_ok();
                made = Some(r);
                ok
            }
            _ => {
                let before = g.clone();
                let done = if v["what"] == "snippet" {
                    let i = v["type"].as_str().and_then(|t| t.parse::<usize>().ok());
                    let at = |k: &str| v[k].as_f64().unwrap_or(0.0);
                    i.and_then(|i| snippets.get(i))
                        .is_some_and(|s| !routedock_core::snippets::insert(&mut g, s, at("x"), at("y")).is_empty())
                } else {
                    edit(&mut g, &v)
                };
                if done && *g != before {
                    undo.push(before);
                    redo.clear();
                }
                // (a move is saved only: the window already shows it)
                done && !matches!(cmd, "move" | "line" | "line_shape")
            }
        };
        send(json!({"ev": "undo", "undo": !undo.is_empty(), "redo": !redo.is_empty()}));
        if changed {
            let r = running.lock().unwrap();
            send(
                json!({"ev": "graph", "canvas": canvas(&g, &r), "cards": cards(&g, &r, card_error), "stat_meta": stat_meta(&g)}),
            );
            drop(r);
            // (the speed test's exits follow the board)
            send(speed_info(&g, &glob, *speed_busy.lock().unwrap()));
        }
        // (the maker's steps: made, then it runs and is checked, as controller/wizard.rs)
        if let (true, Some(Ok(id))) = (changed, &made) {
            running.lock().unwrap().push(id.clone());
            let r = running.lock().unwrap().clone();
            let list: Vec<Value> = routedock_core::graph::compile(&g).into_iter().map(Value::Object).collect();
            let card = list.iter().find(|p| p["id"] == json!(id)).cloned().unwrap_or_default();
            let address = routedock_core::wizard::address(&card, "192.168.0.7");
            send(json!({"ev": "wizard", "stage": "made", "id": id, "address": address}));
            send(json!({"ev": "graph", "canvas": canvas(&g, &r), "cards": cards(&g, &r, card_error)}));
            let (send, id) = (send.clone(), id.clone());
            // (--wizard-bad: no site answers through it)
            let ok = !std::env::args().any(|a| a == "--wizard-bad");
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(2500));
                let text = if ok {
                    "출구 정상 · www.google.com 응답 204 · 연결 41 ms · 전체 96 ms"
                } else {
                    "출구 실패 · 시간 초과"
                };
                send(json!({"ev": "wizard", "stage": "checked", "id": id, "ok": ok, "text": text}));
            });
        }
        // (as the real core: a new router / IF, or a server other than Direct, opens in the editor)
        let opens =
            matches!(v["what"].as_str(), Some("if" | "router")) || (v["what"] == "outbound" && v["type"] != "direct");
        if cmd == "add" && changed && opens {
            let new = routedock_core::graph::canvas_keys(&g).into_iter().find(|k| !before.contains(k));
            if let Some((id, (kind, mut node))) =
                new.and_then(|id| routedock_core::graph::find(&g, &id).map(|(k, n)| (id.clone(), (k, n.clone()))))
            {
                routedock_core::form::on_open(kind, &mut node);
                send(form_msg(&g, kind, &node, &node));
                draft = Some((id, kind.to_string(), node.clone(), node));
            }
        }
    }
    let _ = child.wait();
}
