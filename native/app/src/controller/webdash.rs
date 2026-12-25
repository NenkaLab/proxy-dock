//! The web dashboard's side of the controller: the server as the settings say (address, HTTPS certificate,
//! sign-in), what the page shows, the commands only the dashboard and `routedock-ctl` send, and Let's Encrypt.

use super::*;
use routedock_core::dashcert::{self, CertInfo, Pem};
use routedock_core::webui::{self, Auth};

/// lines of the log the page keeps
const LOG_LINES: usize = 100;
/// results of tests the page keeps
const RESULTS: usize = 20;
/// how often the Let's Encrypt certificate's date is looked at; after a failed renewal, when to try again
const ACME_LOOK: Duration = Duration::from_secs(3600);
const ACME_RETRY: Duration = Duration::from_secs(6 * 3600);

/// a text for the page, made again in the language of each page that shows it
type Render = Box<dyn Fn() -> String + Send>;

/// a test's result on the page's Actions tab: what ran on its first line, what came of it under it
struct WebResult {
    time: String,
    ok: bool,
    text: Render,
    /// by language
    made: HashMap<String, String>,
}

/// a log line for the page: its message, the strings it was made from and in which language (read again in each
/// page's language, see `i18n::retranslate`)
struct WebLog {
    time: String,
    level: &'static str,
    proxy: String,
    message: String,
    keys: Vec<String>,
    from: String,
    /// by language
    made: HashMap<String, String>,
}

#[derive(Default)]
pub(super) struct WebDash {
    log: VecDeque<WebLog>,
    results: VecDeque<WebResult>,
    /// the certificate the server uses, and its fingerprint
    cert: Option<CertInfo>,
    sig: String,
    acme_busy: bool,
    acme_next: Option<Instant>,
    /// what Let's Encrypt is doing / did last (the settings page shows it)
    status: String,
    /// why a self-signed certificate stands in for the one the settings ask for ("" when it does not)
    fallback: String,
    /// the last answer the page shows as a note (its number, ok, text): a command that failed, a profile saved
    reply: Option<(u64, bool, Render)>,
    /// the app's language and words the page's texts were made with
    texts_key: String,
}

/// bytes per second as "1.2 MB/s"
fn rate(bps: f64) -> String {
    let units = ["B", "KB", "MB", "GB"];
    let (mut v, mut i) = (bps, 0);
    while v >= 1000.0 && i < units.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 { format!("{v:.0} {}/s", units[i]) } else { format!("{v:.1} {}/s", units[i]) }
}

fn on_off(w: &str) -> Option<bool> {
    match w {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

impl Controller {
    fn certs(&self) -> PathBuf {
        self.data_dir().join("certs")
    }

    /// a log line for the page
    pub(super) fn web_log(&mut self, e: &Entry) {
        self.web.log.push_back(WebLog {
            time: e.time.get(11..19).unwrap_or(&e.time).to_string(),
            level: e.level.tag(),
            proxy: e.proxy_name.clone(),
            message: e.message.clone(),
            // (and this thread's: a card's line made on its own thread can hold words made here, "Stopped: {why}")
            keys: {
                let mut k = e.keys.clone();
                for x in log::keys_of(e.level, &e.message) {
                    if !k.contains(&x) {
                        k.insert(0, x);
                    }
                }
                k
            },
            from: routedock_core::i18n::current(),
            made: HashMap::new(),
        });
        while self.web.log.len() > LOG_LINES {
            self.web.log.pop_front();
        }
    }

    /// a test's result for the page's Actions tab, as `text` makes it in a language (`tr` speaks it)
    pub(super) fn web_result(&mut self, ok: bool, text: impl Fn() -> String + Send + 'static) {
        let time = log::now_text();
        let time = time.get(11..19).unwrap_or(&time).to_string();
        self.web.results.push_back(WebResult { time, ok, text: Box::new(text), made: HashMap::new() });
        while self.web.results.len() > RESULTS {
            self.web.results.pop_front();
        }
    }

    /// the address the settings show (https with a certificate; a Let's Encrypt one: its domain)
    pub(super) fn webui_url(&self) -> String {
        let Some(s) = &self.webui else { return String::new() };
        let host = match self.glob["web_ui_tls"].as_str() {
            Some("acme") if s.tls_on() => {
                routedock_core::acme::domains(self.glob["web_ui_acme_domain"].as_str().unwrap_or(""))
                    .into_iter()
                    .find(|d| !d.starts_with("*."))
                    .unwrap_or_default()
            }
            _ => String::new(),
        };
        // every network: this PC's LAN address; one address: that one (127.0.0.1 for this PC only)
        let host = if !host.is_empty() {
            host
        } else if s.ip.is_unspecified() {
            routedock_core::wg::local_lan_ip()
        } else {
            s.ip.to_string()
        };
        format!(
            "{}://{}/{}/",
            if s.tls_on() { "https" } else { "http" },
            routedock_core::net::host_port(&host, s.port as i64),
            self.glob["web_ui_secret"].as_str().unwrap_or("")
        )
    }

    /// the certificate the settings ask for; when it cannot be had (no Let's Encrypt one yet, a file gone), a
    /// self-signed one for now, with a warning
    fn web_cert(&mut self) -> Option<Pem> {
        let dir = self.certs();
        match dashcert::load(&self.glob, &dir) {
            Ok(p) => {
                self.web.fallback.clear();
                p
            }
            Err(e) => {
                let msg = format!("{}: {e}", tr("Dashboard HTTPS: a self-signed certificate is used for now"));
                self.app_log(Level::Warn, &msg);
                self.web.fallback = msg;
                let mut g = self.glob.clone();
                g.insert("web_ui_tls".into(), json!("self"));
                dashcert::load(&g, &dir).ok().flatten()
            }
        }
    }

    /// The web dashboard as the settings say: opened (its buttons run ctl commands here), moved, given a new
    /// certificate, or closed
    pub(super) fn apply_webui(&mut self) {
        let ip: std::net::IpAddr =
            self.glob["web_ui_host"].as_str().and_then(|h| h.parse().ok()).unwrap_or([0, 0, 0, 0].into());
        let mut port = self.glob["web_ui_port"].as_u64().unwrap_or(8892) as u16;
        let on = self.glob["web_ui"] == json!(true);
        // automatic: the port it has while it stays free and no card takes it, else a new free one (kept); with
        // HTTPS its UDP side has to be free too (HTTP/3), and a new one is free for both
        let tls = self.glob["web_ui_tls"].as_str().unwrap_or("off") != "off";
        if on
            && self.glob["web_ui_port_auto"] == json!(true)
            && self.webui.as_ref().map(|s| s.port) != Some(port)
            && (self.card_on_port(port).is_some()
                || std::net::TcpListener::bind((ip, port)).is_err()
                || tls && std::net::UdpSocket::bind((ip, port)).is_err())
            && let Some(p) = (0..20)
                .filter_map(|_| routedock_core::util::free_port_tcp_udp(ip).ok())
                .find(|p| self.card_on_port(*p).is_none())
        {
            port = p;
            self.glob.insert("web_ui_port".into(), json!(p));
            self.save();
            let s = self.settings_json();
            self.broadcast(&json!({"ev": "settings", "settings": s}));
        }
        let pem = if on && self.glob["web_ui_tls"].as_str().unwrap_or("off") != "off" { self.web_cert() } else { None };
        let sig = pem.as_ref().map(|p| p.cert.clone()).unwrap_or_default();
        let want = on.then_some((ip, port, pem.is_some()));
        if let Some(s) = &self.webui
            && Some((s.ip, s.port, s.tls_on())) == want
        {
            if sig != self.web.sig
                && let Some(p) = &pem
            {
                match s.set_cert(p) {
                    Ok(()) => {
                        self.web.sig = sig;
                        self.web.cert = dashcert::info_pem(&p.cert).ok();
                        self.app_log(Level::Setting, &tr("Web dashboard: a new certificate is in use"));
                    }
                    Err(e) => self.app_log(Level::Warn, &format!("{}: {e}", tr("Web dashboard"))),
                }
            }
            self.update_webui();
            return;
        }
        self.webui = None;
        self.web.cert = None;
        self.web.sig.clear();
        let Some((ip, port, _)) = want else { return };
        let tx = std::sync::Mutex::new(self.tx.clone());
        let act: webui::Act = Box::new(move |args: Vec<String>| {
            let _ = tx.locked().send(Msg::Work(Box::new(move |c: &mut Controller| {
                let ((ok, msg), keys) = routedock_core::i18n::recording(|| c.ctl(&args));
                // (the page's commands run after its request is answered: a failure, or a profile saved, comes
                // back as a note on the page, in the page's language)
                if !ok || args.first().is_some_and(|a| a == "profile-save") {
                    let seq = c.web.reply.as_ref().map_or(0, |r| r.0) + 1;
                    let (text, from) = (msg.clone(), routedock_core::i18n::current());
                    let render: Render = Box::new(move || routedock_core::i18n::retranslate(&text, &keys, &from));
                    c.web.reply = Some((seq, ok, render));
                }
                c.app_log(
                    if ok { Level::Setting } else { Level::Warn },
                    &tr("Web dashboard: {msg}").replace("{msg}", &msg),
                );
                c.update_webui();
            })));
        });
        match webui::Server::start(ip, port, pem.as_ref(), act) {
            Ok(s) => {
                if let Some(e) = &s.h3_error {
                    self.app_log(Level::Warn, &format!("{}: {e}", tr("Web dashboard: HTTP/3 is off")));
                }
                let saved: Vec<(String, u64)> = self.glob["web_ui_sessions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| {
                        let (h, e) = x.as_str()?.split_once(':')?;
                        Some((h.to_string(), e.parse().ok()?))
                    })
                    .collect();
                s.shared.locked().restore_remembered(&saved);
                self.webui = Some(s);
                self.web.cert = pem.as_ref().and_then(|p| dashcert::info_pem(&p.cert).ok());
                self.web.sig = sig;
                self.update_webui();
                let url = self.address_for_log(&self.webui_url(), "web_ui_secret");
                self.app_log(Level::Setting, &tr("Web dashboard: {url}").replace("{url}", &url));
            }
            Err(e) => {
                let msg = format!(
                    "{}: {}",
                    tr("The web dashboard could not open its port"),
                    routedock_core::probe::describe_error(&e)
                );
                self.app_log(Level::Warn, &msg);
                self.broadcast(&json!({"ev": "error", "message": msg}));
            }
        }
    }

    /// sign-in as the settings say (asked for only when there is a password or a key to sign in with)
    fn web_auth(&self) -> Auth {
        let s = |k: &str| self.glob[k].as_str().unwrap_or("").to_string();
        let (pass_hash, key_hash) = (s("web_ui_pass_hash"), s("web_ui_key_hash"));
        Auth {
            required: self.glob["web_ui_login"] == json!(true) && !(pass_hash.is_empty() && key_hash.is_empty()),
            pass_hash,
            key_hash,
            remember_days: self.glob["web_ui_remember_days"].as_u64().unwrap_or(30) as u32,
        }
    }

    /// What the dashboard shows: the cards, switches, groups, profiles, exits, routines, results and the log
    pub(super) fn update_webui(&mut self) {
        let Some(srv) = &self.webui else { return };
        let q = self.quick.locked().clone();
        let cards: Vec<Value> = self
            .proxies
            .iter()
            .map(|p| {
                let id = p["id"].as_str().unwrap_or("");
                let st = self.manager.state(id);
                let state = match st {
                    State::Running => "running",
                    State::Starting => "starting",
                    State::Error(_) => "failed",
                    State::Stopped => "stopped",
                };
                let ib = &p["inbound"];
                let (mut rate_text, mut conns) = (String::new(), 0);
                if st == State::Running {
                    if let Some((u, d)) = self.stat_hist.get(id).and_then(|h| h.back()).copied()
                        && u + d > 0.0
                    {
                        rate_text = format!("↑ {} ↓ {}", rate(u), rate(d));
                    }
                    let s = self.manager.stats(id);
                    conns = s.tcp_active + s.udp_active;
                }
                json!({"id": id, "name": p["name"], "state": state, "type": ib["type"],
                    "port": if ib["type"] == "tun" { Value::Null } else { ib["port"].clone() },
                    "autostart": p["autostart"] == json!(true), "rate": rate_text, "conns": conns})
            })
            .collect();
        let exits: Vec<Value> = routedock_core::probe::latency_targets(&self.graph)
            .iter()
            .map(|id| json!({"id": id, "name": self.graph_node_name(id)}))
            .collect();
        let routines: Vec<Value> = routedock_core::routines::load(&self.glob)
            .iter()
            .map(|r| {
                let name = if r.name.trim().is_empty() { routedock_core::routines::title(r) } else { r.name.clone() };
                json!({"id": r.id, "name": name, "on": r.on, "active": self.routines.active.contains(&r.id)})
            })
            .collect();
        // (the page's keys of what runs now)
        let busy: Vec<&str> = [self.conn_running.then_some("test"), self.speed_busy.is_some().then_some("speed")]
            .into_iter()
            .flatten()
            .collect();
        // (results and notes in the app's language and in each open page's)
        let app_lang = routedock_core::i18n::current();
        let mut langs = srv.shared.locked().page_langs();
        if !langs.contains(&app_lang) {
            langs.push(app_lang.clone());
        }
        let in_langs = |f: &dyn Fn() -> String| -> serde_json::Map<String, Value> {
            langs.iter().map(|l| (l.clone(), json!(routedock_core::i18n::in_language(l, f)))).collect()
        };
        let reply = match &self.web.reply {
            Some((seq, ok, text)) => json!({"seq": seq, "ok": ok, "text": in_langs(text)}),
            None => Value::Null,
        };
        let mut results = Vec::new();
        for r in self.web.results.iter_mut() {
            for l in &langs {
                if !r.made.contains_key(l) {
                    let t = routedock_core::i18n::in_language(l, &r.text);
                    r.made.insert(l.clone(), t);
                }
            }
            let text: serde_json::Map<String, Value> = langs.iter().map(|l| (l.clone(), json!(r.made[l]))).collect();
            results.push(json!({"time": r.time, "ok": r.ok, "text": text}));
        }
        let mut log = Vec::new();
        for l in self.web.log.iter_mut() {
            for lang in &langs {
                if !l.made.contains_key(lang) {
                    let t = routedock_core::i18n::in_language(lang, || {
                        routedock_core::i18n::retranslate(&l.message, &l.keys, &l.from)
                    });
                    l.made.insert(lang.clone(), t);
                }
            }
            let text: serde_json::Map<String, Value> = langs
                .iter()
                .map(|lang| {
                    let m = &l.made[lang];
                    (lang.clone(), json!(if l.proxy.is_empty() { m.clone() } else { format!("[{}] {m}", l.proxy) }))
                })
                .collect();
            log.push(json!({"time": l.time, "level": l.level, "text": text}));
        }
        let state = json!({
            "app": app_lang,
            "app_on": q.app_on,
            "cards": cards,
            "exits": exits,
            "switches": q.switches.iter().map(|(id, n, on)| json!({"id": id, "name": n, "on": on})).collect::<Vec<_>>(),
            "groups": q.groups.iter().map(|(id, n, ms, sel)| json!({"id": id, "name": n, "selected": sel,
                "members": ms.iter().map(|(i, m)| json!({"id": i, "name": m})).collect::<Vec<_>>()})).collect::<Vec<_>>(),
            "profiles": self.profiles_json(),
            "routines": routines,
            "settings": {"watch-exits": self.glob["watch_exits"] == json!(true), "sub-serve": self.glob["sub_serve"] == json!(true)},
            "results": results,
            "log": log,
            "reply": reply,
            "busy": busy,
        });
        let auth = self.web_auth();
        let remembered = {
            let mut sh = srv.shared.locked();
            sh.secret = self.glob["web_ui_secret"].as_str().unwrap_or("").to_string();
            sh.state = state.to_string();
            // (made again when the app's language or its words change)
            let key = format!("{} {}", routedock_core::i18n::current(), routedock_core::i18n::technical_terms());
            if sh.texts.is_null() || self.web.texts_key != key {
                sh.texts = webui::texts();
                self.web.texts_key = key;
            }
            sh.auth = auth;
            std::mem::take(&mut sh.remembered_dirty).then(|| sh.remembered())
        };
        // (remembered devices stay signed in across restarts)
        if let Some(list) = remembered {
            // ("hash:expires": settings lists hold strings only)
            let v: Vec<Value> = list.into_iter().map(|(h, e)| json!(format!("{h}:{e}"))).collect();
            self.glob.insert("web_ui_sessions".into(), json!(v));
            *self.shared_glob.locked() = self.glob.clone();
            self.save();
        }
    }

    /// The Statistics tab's numbers and the open connections, those a page shows now (each second)
    pub(super) fn update_web_watched(&mut self) {
        let Some(srv) = &self.webui else { return };
        let watched = srv.shared.locked().watched();
        for what in watched {
            let json = if what == webui::CONNS { self.web_conns() } else { self.web_stats(what) }.to_string();
            srv.shared.locked().set_made(what, json);
        }
    }

    /// The open connections, and the time here (the device's clock may be another). A program by its name alone: its
    /// folder names this PC's user
    fn web_conns(&self) -> Value {
        let mut list = self.connection_list();
        for c in &mut list {
            let path = c["process"].as_str().unwrap_or("");
            let program = json!(path.rsplit(['\\', '/']).next().unwrap_or(""));
            if let Some(o) = c.as_object_mut() {
                o.remove("process");
                o.insert("program".into(), program);
            }
        }
        json!({"now": unix_now(), "list": list})
    }

    /// Traffic over `range` (`webui::STATS`), the oldest first: [up, down] of all together and of each card, both in
    /// one of each exit; bytes a second for "live", else bytes in each minute, hour or day. With each card's sums of
    /// today and this month, and its monthly limit (0: none)
    fn web_stats(&self, range: &str) -> Value {
        let unix = unix_now();
        let day = routedock_core::usage::local_day(unix);
        let live = range == "live";
        let pairs = |key: &str| -> Vec<[f64; 2]> {
            if live {
                self.stat_hist.get(key).map(|h| h.iter().map(|(u, d)| [*u, *d]).collect()).unwrap_or_default()
            } else {
                self.usage.series(key, range, unix)
            }
        };
        let sums = |key: &str| (self.usage.total(key, &day), self.usage.total(key, &day[..7]));
        let meta = self.stat_meta();
        let list = |k: &str| meta[k].as_array().cloned().unwrap_or_default();
        let cards: Vec<Value> = list("cards")
            .iter()
            .map(|m| {
                let id = m[0].as_str().unwrap_or("");
                let inbound = self.proxies.iter().find(|p| p["id"] == m[0]).map_or(&Value::Null, |p| &p["inbound"]);
                let (today, month) = sums(id);
                json!({"id": id, "name": m[1], "color": m[2], "running": self.manager.state(id) == State::Running,
                    "values": pairs(id), "today": today, "month": month,
                    "limit": routedock_core::usage::limit_of(inbound).0})
            })
            .collect();
        let exits: Vec<Value> = list("exits")
            .iter()
            .map(|m| {
                let id = m[0].as_str().unwrap_or("");
                let values: Vec<f64> = if live {
                    self.exit_hist.get(id).map(|h| h.iter().copied().collect()).unwrap_or_default()
                } else {
                    pairs(&format!("exit:{id}")).iter().map(|x| x[0] + x[1]).collect()
                };
                json!({"id": id, "name": m[1], "color": m[2], "values": values})
            })
            .collect();
        let (today, month) = sums("");
        json!({"range": range, "all": {"values": pairs(""), "today": today, "month": month},
            "cards": cards, "exits": exits})
    }

    /// every device signed out of the dashboard
    fn web_sign_out_all(&mut self) {
        if let Some(s) = &self.webui {
            s.shared.locked().sign_out_all();
        }
        self.glob.insert("web_ui_sessions".into(), json!([]));
    }

    fn glob_saved(&mut self) {
        *self.shared_glob.locked() = self.glob.clone();
        self.save();
    }

    /// The settings page's dashboard commands; false: not one of them
    pub(super) fn web_command(&mut self, n: u64, cmd: &str, v: &Value) -> bool {
        match cmd {
            // the address got out: a new secret path, and everyone signs in again
            "web_ui_rotate" => {
                self.glob.insert("web_ui_secret".into(), json!(routedock_core::util::random_hex(16)));
                self.web_sign_out_all();
                self.glob_saved();
                self.update_webui();
                self.app_log(Level::Setting, &tr("Web dashboard: a new address was made; the old one no longer works"));
                self.send_settings();
            }
            "sub_serve_rotate" => {
                self.glob.insert("sub_serve_secret".into(), json!(routedock_core::util::random_hex(12)));
                self.glob_saved();
                self.update_subserve();
                self.app_log(
                    Level::Setting,
                    &tr("Subscription for other devices: a new address was made; the old one no longer works"),
                );
                self.send_settings();
            }
            "web_ui_sign_out_all" => {
                self.web_sign_out_all();
                self.glob_saved();
                self.app_log(Level::Setting, &tr("Web dashboard: every device was signed out"));
            }
            // a new key file at `path`: the app keeps only its hash
            "web_ui_key_make" => {
                let path = v["path"].as_str().unwrap_or("");
                let (text, hash) = webui::make_key();
                match routedock_core::tls::write_private(Path::new(path), text.as_bytes()) {
                    Ok(()) => {
                        self.glob.insert("web_ui_key_hash".into(), json!(hash));
                        self.web_sign_out_all();
                        self.glob_saved();
                        self.update_webui();
                        self.app_log(
                            Level::Setting,
                            &tr("Web dashboard: a new key file was made: {path}").replace("{path}", path),
                        );
                        self.send_settings();
                    }
                    Err(e) => {
                        let msg = format!("{}: {e}", tr("Could not save the key file"));
                        self.send_to(n, &json!({"ev": "error", "message": msg}));
                    }
                }
            }
            "web_ui_auth_clear" => {
                let key = if v["what"] == "key" { "web_ui_key_hash" } else { "web_ui_pass_hash" };
                self.glob.insert(key.into(), json!(""));
                self.glob_saved();
                self.update_webui();
                self.send_settings();
            }
            // "Read certificate": the file in the field, or the one in use
            "web_ui_cert_read" => {
                let path = v["path"].as_str().unwrap_or("").trim().to_string();
                let r = if path.is_empty() {
                    self.web.cert.clone().ok_or_else(|| tr("The dashboard uses no certificate now"))
                } else {
                    std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|p| dashcert::info_pem(&p))
                };
                let text = match r {
                    Ok(i) => cert_text(&i),
                    Err(e) => format!("{}: {e}", tr("Could not read the certificate")),
                };
                self.send_to(n, &json!({"ev": "web_cert", "text": text}));
            }
            "web_ui_acme_issue" => self.acme_issue(true),
            _ => return false,
        }
        true
    }

    /// The commands only the dashboard and `routedock-ctl` have (None: not one of them)
    pub(super) fn web_ctl(&mut self, a: &[&str]) -> Option<(bool, String)> {
        let card_id = |c: &Controller, x: &str| {
            c.proxies
                .iter()
                .find(|p| p["id"].as_str() == Some(x) || p["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(x)))
                .map(|p| (p["id"].as_str().unwrap_or("").to_string(), p["name"].as_str().unwrap_or("").to_string()))
        };
        let exit_id = |c: &Controller, x: &str| {
            routedock_core::probe::latency_targets(&c.graph)
                .into_iter()
                .find(|id| id == x || c.graph_node_name(id).eq_ignore_ascii_case(x))
        };
        let not_running = |name: &str| (false, tr("'{name}' is not running").replace("{name}", name));
        Some(match a {
            ["test", x] => {
                let Some((id, name)) = card_id(self, x) else {
                    return Some((false, tr("No card '{name}'").replace("{name}", x)));
                };
                if self.manager.state(&id) != State::Running {
                    return Some(not_running(&name));
                }
                if self.conn_running {
                    return Some((false, tr("A connection test is already running")));
                }
                if let Err(why) = self.conn_test(&id) {
                    return Some((false, why));
                }
                (true, tr("Testing the connection of '{name}'").replace("{name}", &name))
            }
            ["speed", x] => {
                if self.speed_busy.is_some() {
                    return Some((false, tr("A speed test is already running")));
                }
                if let Some((id, name)) = card_id(self, x) {
                    if self.manager.state(&id) != State::Running {
                        return Some(not_running(&name));
                    }
                    if let Some(Err(why)) = self.proxy(&id).map(|p| routedock_core::probe::bridge_for(p, 1)) {
                        return Some((false, why));
                    }
                    self.test_speed(0, format!("card:{id}"));
                    (true, tr("Measuring the speed of '{name}'").replace("{name}", &name))
                } else if let Some(id) = exit_id(self, x) {
                    self.test_speed(0, format!("exit:{id}"));
                    (true, tr("Measuring the speed of '{name}'").replace("{name}", &self.graph_node_name(&id)))
                } else {
                    (false, tr("No card or exit '{name}'").replace("{name}", x))
                }
            }
            ["exit-ip", x] => match exit_id(self, x) {
                Some(id) => {
                    let name = self.graph_node_name(&id);
                    self.check_exit(0, id);
                    (true, tr("Checking the exit IP of '{name}'").replace("{name}", &name))
                }
                None => (false, tr("No exit '{name}'").replace("{name}", x)),
            },
            ["close-connections"] => {
                let ids: Vec<String> = self.proxies.iter().filter_map(|p| p["id"].as_str().map(String::from)).collect();
                for id in &ids {
                    self.manager.close_connections(id, &[]);
                }
                (true, tr("All connections closed"))
            }
            // (some of a card's, by id with commas between: the dashboard's list. Only those that are open: no ids
            // at all would close every one)
            ["close-connections", card, ids] => {
                let open = self.manager.connections(card);
                let ids: Vec<String> =
                    ids.split(',').filter(|i| open.iter().any(|c| c["id"] == *i)).map(String::from).collect();
                if !ids.is_empty() {
                    self.manager.close_connections(card, &ids);
                }
                (true, tr("Connections closed: {n}").replace("{n}", &ids.len().to_string()))
            }
            ["routine", x, "run"] => match self.routine_run(x) {
                Ok(m) => (true, m),
                Err(m) => (false, m),
            },
            ["routine", x, w] => {
                let Some(on) = on_off(w) else { return Some((false, crate::ctl::USAGE.to_string())) };
                let mut list = routedock_core::routines::load(&self.glob);
                let Some(r) = list.iter_mut().find(|r| r.id == *x || r.name.eq_ignore_ascii_case(x)) else {
                    return Some((false, tr("No routine '{name}'").replace("{name}", x)));
                };
                r.on = on;
                let name = r.name.clone();
                self.glob.insert("routines".into(), serde_json::to_value(&list).unwrap_or_default());
                self.glob_saved();
                self.routines_look();
                self.send_settings();
                (true, tr(if on { "Routine '{name}' on" } else { "Routine '{name}' off" }).replace("{name}", &name))
            }
            ["set", key, w] => {
                let Some(on) = on_off(w) else { return Some((false, crate::ctl::USAGE.to_string())) };
                let field = match *key {
                    "watch-exits" => "watch_exits",
                    "sub-serve" => "sub_serve",
                    _ => {
                        return Some((
                            false,
                            tr("No setting '{name}' (watch-exits, sub-serve)").replace("{name}", key),
                        ));
                    }
                };
                let was = self.glob[field] == json!(true);
                self.glob.insert(field.into(), json!(on));
                if field == "sub_serve" && on && self.glob["sub_serve_secret"].as_str().unwrap_or("").is_empty() {
                    self.glob.insert("sub_serve_secret".into(), json!(routedock_core::util::random_hex(12)));
                }
                self.glob_saved();
                if field == "watch_exits" && on && !was {
                    self.health.clear();
                    self.next_watch = Instant::now();
                }
                self.apply_subserve();
                self.send_settings();
                let text = match (field, on) {
                    ("watch_exits", true) => tr("Exit watch on"),
                    ("watch_exits", false) => tr("Exit watch off"),
                    (_, true) => tr("Subscription for other devices on"),
                    (_, false) => tr("Subscription for other devices off"),
                };
                (true, text)
            }
            ["profile-save", name @ ..] if !name.is_empty() => {
                let name = name.join(" ");
                match self.profile_command("profile_save", &name) {
                    Ok(()) => (true, tr("Saved profile '{name}'").replace("{name}", &name)),
                    Err(e) => (false, e),
                }
            }
            ["card", x, field, value] => {
                let Some((id, name)) = card_id(self, x) else {
                    return Some((false, tr("No card '{name}'").replace("{name}", x)));
                };
                match *field {
                    "name" => match edit::rename(&mut self.graph, &id, value) {
                        Some(new) => {
                            self.graph_changed();
                            (true, tr("Renamed '{name}' to '{new}'").replace("{name}", &name).replace("{new}", &new))
                        }
                        None => (false, tr("That name cannot be used")),
                    },
                    "port" => {
                        let Some(port) = value.parse::<u16>().ok().filter(|p| *p > 0) else {
                            return Some((false, tr("A port is a number from 1 to 65535")));
                        };
                        if let Some(other) = self.card_on_port(port).filter(|o| *o != name) {
                            return Some((
                                false,
                                tr("Port {port} is used by '{name}'")
                                    .replace("{port}", value)
                                    .replace("{name}", &other),
                            ));
                        }
                        let taken = |k: &str| self.glob[k].as_u64() == Some(port as u64);
                        if (self.glob["web_ui"] == json!(true) && taken("web_ui_port"))
                            || (self.glob["sub_serve"] == json!(true) && taken("sub_serve_port"))
                        {
                            return Some((false, tr("Port {port} is RouteDock's own").replace("{port}", value)));
                        }
                        let Some(n) = self
                            .graph
                            .get_mut("inbounds")
                            .and_then(Value::as_array_mut)
                            .and_then(|l| l.iter_mut().find(|n| n["id"] == json!(id)))
                            .filter(|n| n["inbound"]["type"] != "tun")
                        else {
                            return Some((false, tr("'{name}' has no port").replace("{name}", &name)));
                        };
                        n["inbound"]["port"] = json!(port);
                        self.graph_changed();
                        (
                            true,
                            tr("'{name}' now listens on port {port}")
                                .replace("{name}", &name)
                                .replace("{port}", &port.to_string()),
                        )
                    }
                    "autostart" => {
                        let Some(on) = on_off(value) else { return Some((false, crate::ctl::USAGE.to_string())) };
                        self.platform_command(&json!({"cmd": "set_flag", "id": id, "key": "autostart", "on": on}));
                        (
                            true,
                            tr(if on {
                                "'{name}' starts with RouteDock"
                            } else {
                                "'{name}' no longer starts with RouteDock"
                            })
                            .replace("{name}", &name),
                        )
                    }
                    _ => (false, crate::ctl::USAGE.to_string()),
                }
            }
            _ => return None,
        })
    }

    /// what the settings page shows of the dashboard (merged into its values)
    pub(super) fn web_settings_values(&self) -> Map<String, Value> {
        let g = &self.glob;
        let index = |list: &[&str], v: &Value| list.iter().position(|x| Some(*x) == v.as_str()).unwrap_or(0);
        let mut m = Map::new();
        for k in [
            "web_ui_cert_names",
            "web_ui_cert_days",
            "web_ui_cert_file",
            "web_ui_key_file",
            "web_ui_acme_domain",
            "web_ui_acme_email",
            "web_ui_acme_staging",
            "web_ui_acme_auto_renew",
            "web_ui_acme_renew_days",
            "web_ui_acme_tos",
            "web_ui_login",
            "web_ui_remember_days",
        ] {
            m.insert(k.into(), g[k].clone());
        }
        m.insert("web_ui_tls".into(), json!(index(&config::WEB_TLS, &g["web_ui_tls"])));
        m.insert("web_ui_acme_challenge".into(), json!(index(&["http", "dns"], &g["web_ui_acme_challenge"])));
        m.insert("web_ui_acme_cf_set".into(), json!(!g["web_ui_acme_cf_token"].as_str().unwrap_or("").is_empty()));
        m.insert("web_ui_pass_set".into(), json!(!g["web_ui_pass_hash"].as_str().unwrap_or("").is_empty()));
        m.insert("web_ui_key_set".into(), json!(!g["web_ui_key_hash"].as_str().unwrap_or("").is_empty()));
        let mut cert = self.web.cert.as_ref().map(cert_text).unwrap_or_default();
        if let Some(s) = &self.webui
            && s.tls_on()
        {
            // (browsers take HTTP/3 only with a certificate they trust: it is not offered with a self-signed one)
            cert += &if !s.h3_on() {
                tr(" · HTTP/3 off")
            } else if self.web.cert.as_ref().is_some_and(|c| c.self_signed) {
                tr(" · HTTP/3 only with a trusted certificate")
            } else {
                tr(" · HTTP/3 on")
            };
        }
        if !self.web.fallback.is_empty() && self.glob["web_ui_tls"].as_str().unwrap_or("off") != "off" {
            cert = format!("{cert}\n{}", self.web.fallback);
        }
        m.insert("web_ui_cert".into(), json!(cert));
        m.insert("web_ui_acme_status".into(), json!(self.web.status));
        m
    }

    /// The dashboard's fields of a settings save into `g`; Err: what to tell the user (nothing saved)
    pub(super) fn web_settings_save(&mut self, vals: &Value, g: &mut Map<String, Value>) -> Result<(), String> {
        let text = |k: &str| routedock_core::py::strip(vals[k].as_str().unwrap_or("")).to_string();
        let tls = config::WEB_TLS.get(vals["web_ui_tls"].as_u64().unwrap_or(0) as usize).copied().unwrap_or("off");
        if tls == "files"
            && vals["web_ui"] == json!(true)
            && (text("web_ui_cert_file").is_empty() || text("web_ui_key_file").is_empty())
        {
            return Err(tr("Choose the certificate file and its key file"));
        }
        let challenge = if vals["web_ui_acme_challenge"].as_u64() == Some(1) { "dns" } else { "http" };
        // (empty = keep the password there is)
        let password = vals["web_ui_password"].as_str().filter(|p| !p.is_empty());
        let login = vals["web_ui_login"] == json!(true);
        let has_pass = password.is_some() || !self.glob["web_ui_pass_hash"].as_str().unwrap_or("").is_empty();
        let has_key = !self.glob["web_ui_key_hash"].as_str().unwrap_or("").is_empty();
        if login && !has_pass && !has_key {
            return Err(tr("Sign-in needs a password or a key file"));
        }
        if password.is_some_and(|p| p.chars().count() < 8) {
            return Err(tr("The dashboard password needs at least 8 characters"));
        }
        g.insert("web_ui_tls".into(), json!(tls));
        for k in ["web_ui_cert_names", "web_ui_cert_file", "web_ui_key_file", "web_ui_acme_domain", "web_ui_acme_email"]
        {
            g.insert(k.into(), json!(text(k)));
        }
        for k in ["web_ui_cert_days", "web_ui_acme_renew_days", "web_ui_remember_days"] {
            if let Some(n) = vals[k].as_i64() {
                g.insert(k.into(), json!(n));
            }
        }
        for k in ["web_ui_acme_staging", "web_ui_acme_auto_renew", "web_ui_acme_tos", "web_ui_login"] {
            g.insert(k.into(), json!(vals[k] == json!(true)));
        }
        g.insert("web_ui_acme_challenge".into(), json!(challenge));
        // (a token typed in replaces the saved one, sealed to this user; an empty field keeps it)
        let token = text("web_ui_acme_cf_token");
        if !token.is_empty() {
            let sealed = routedock_core::secret::protect(&token).map_err(|e| format!("{e:?}"))?;
            g.insert("web_ui_acme_cf_token".into(), json!(sealed));
        }
        if let Some(password) = password {
            g.insert("web_ui_pass_hash".into(), json!(webui::hash_password(password)));
            // (a new password: everyone signs in with it)
            if let Some(s) = &self.webui {
                s.shared.locked().sign_out_all();
            }
            g.insert("web_ui_sessions".into(), json!([]));
        }
        Ok(())
    }

    fn acme_order(&self) -> Result<routedock_core::acme::Order, String> {
        use routedock_core::acme::{Challenge, Order, domains};
        let g = &self.glob;
        if g["web_ui_acme_tos"] != json!(true) {
            return Err(tr("Agree to Let's Encrypt's terms first"));
        }
        let challenge = if g["web_ui_acme_challenge"] == "dns" {
            let sealed = g["web_ui_acme_cf_token"].as_str().unwrap_or("");
            let token = routedock_core::secret::unprotect(sealed).unwrap_or_default();
            if token.is_empty() {
                return Err(tr("Enter the Cloudflare API token"));
            }
            Challenge::Cloudflare(token)
        } else {
            Challenge::Http
        };
        Ok(Order {
            domains: domains(g["web_ui_acme_domain"].as_str().unwrap_or("")),
            email: g["web_ui_acme_email"].as_str().unwrap_or("").to_string(),
            challenge,
            staging: g["web_ui_acme_staging"] == json!(true),
        })
    }

    fn acme_status(&mut self, text: String) {
        self.web.status = text;
        self.broadcast(&json!({"ev": "web_acme", "text": self.web.status}));
    }

    /// Gets a Let's Encrypt certificate in the background ("Get certificate now", or renewing)
    fn acme_issue(&mut self, manual: bool) {
        if self.web.acme_busy {
            return;
        }
        let order = match self.acme_order() {
            Ok(o) => o,
            Err(e) => {
                if manual {
                    self.broadcast(&json!({"ev": "error", "message": e}));
                }
                self.acme_status(e);
                return;
            }
        };
        self.web.acme_busy = true;
        self.acme_status(tr("Let's Encrypt: starting"));
        let (tx, dir) = (self.tx.clone(), self.certs());
        std::thread::spawn(move || {
            let txp = std::sync::Mutex::new(tx.clone());
            let progress = move |s: String| {
                let _ = txp.locked().send(Msg::Work(Box::new(move |c: &mut Controller| c.acme_status(s))));
            };
            let r = routedock_core::acme::issue(&order, &dir, &progress);
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                c.web.acme_busy = false;
                match r {
                    Ok(p) => {
                        let info = dashcert::info_pem(&p.cert).ok();
                        let text = info.as_ref().map(cert_text).unwrap_or_default();
                        c.app_log(Level::Setting, &format!("{} {text}", tr("Let's Encrypt: certificate received.")));
                        c.acme_status(format!("{} {text}", tr("Let's Encrypt: certificate received.")));
                        c.web.acme_next = Some(Instant::now() + ACME_LOOK);
                        c.apply_webui();
                        c.send_settings();
                    }
                    Err(e) => {
                        let msg = format!("{}: {e}", tr("Let's Encrypt failed"));
                        c.app_log(Level::Warn, &msg);
                        c.acme_status(msg.clone());
                        c.web.acme_next = Some(Instant::now() + ACME_RETRY);
                        if manual {
                            c.broadcast(&json!({"ev": "error", "message": msg}));
                        }
                    }
                }
            })));
        });
    }

    /// Once a minute: renews the Let's Encrypt certificate when it runs out within the days set
    pub(super) fn acme_tick(&mut self) {
        let g = &self.glob;
        if g["web_ui"] != json!(true) || g["web_ui_tls"] != "acme" || g["web_ui_acme_auto_renew"] != json!(true) {
            return;
        }
        let now = Instant::now();
        if self.web.acme_busy || self.web.acme_next.is_some_and(|t| now < t) {
            return;
        }
        self.web.acme_next = Some(now + ACME_LOOK);
        let days = g["web_ui_acme_renew_days"].as_u64().unwrap_or(30) as u32;
        if routedock_core::acme::due(&self.certs(), days) {
            self.app_log(Level::Info, &tr("Let's Encrypt: renewing the dashboard's certificate"));
            self.acme_issue(false);
        }
    }
}

/// a certificate in one line: who issued it, its names, until when
pub(super) fn cert_text(i: &CertInfo) -> String {
    let issuer = if i.self_signed { tr("Self-signed") } else { i.issuer.clone() };
    tr("{issuer} · {names} · until {date} ({days} days)")
        .replace("{issuer}", &issuer)
        .replace("{names}", &i.names.join(", "))
        .replace("{date}", i.not_after.get(..10).unwrap_or(&i.not_after))
        .replace("{days}", &i.days_left().to_string())
}
