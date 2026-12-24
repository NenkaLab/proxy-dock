//! Runs the proxy cards (Python: `runtime.ProxyManager`). One worker thread takes the commands in order, so a
//! start, a stop and a settings change of the same card never overlap and the caller (UI / tray) never waits on
//! sing-box. A sing-box that exits on its own comes back through the same queue.

use crate::i18n::tr;
use crate::log::{Entry, Level, clean, now_text};
use crate::net::host_port;
use crate::singbox::helper::Launch;
use crate::singbox::hysteria::HyEngine;
use crate::singbox::process::{Engine, EngineEnv, Hooks, StartError, Stats};
use crate::singbox::{self, Kind, guard, rulesets};
use crate::sync::Locked;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Glob = Map<String, Value>;

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Stopped,
    Starting,
    Running,
    /// could not start, or its engine stopped on its own (the message says why)
    Error(String),
}

/// What the owner of the manager hears. Both are called on the worker thread (log also on sing-box reader
/// threads): keep them short, hand the work to the UI's own thread.
/// a card's state changed (its id, the state)
pub type OnStatus = Arc<dyn Fn(&str, &State) + Send + Sync>;
/// a log entry
pub type OnLog = Arc<dyn Fn(Entry) + Send + Sync>;

#[derive(Clone)]
pub struct Events {
    pub status: OnStatus,
    pub log: OnLog,
}

enum Cmd {
    Start(Value, Glob, Option<Sender<bool>>),
    /// the card, why it stops ("" = said by the caller elsewhere)
    Stop(String, String, Option<Sender<()>>),
    StopAll(String, Sender<()>),
    /// hand the running engines that can be over to the next copy of ProxyDock (`crate::handoff`)
    Detach(Sender<Vec<crate::handoff::Detached>>),
    Apply(Value, Glob, Option<Sender<()>>),
    ApplyGlobal(Glob, Vec<Value>),
    Died(String, u64, String),
    /// ProxyDock's own switch (the home page): every running card refuses / lets through at once
    AppSwitch(bool, Option<Sender<()>>),
    /// the manager is dropped (the worker holds a sender itself, so the channel never closes on its own)
    Quit,
}

/// the engine of a running card
enum Card {
    // (boxed: the engines are big and differ in size)
    SingBox(Box<Engine>),
    Hysteria(Box<HyEngine>),
}

impl Card {
    fn stats(&self) -> Stats {
        match self {
            Card::SingBox(e) => e.stats(),
            Card::Hysteria(e) => e.stats(),
        }
    }
    fn last_error(&self) -> String {
        match self {
            Card::SingBox(e) => e.last_error(),
            Card::Hysteria(e) => e.last_error(),
        }
    }
    fn last_reason(&self) -> String {
        match self {
            Card::SingBox(e) => e.last_reason(),
            Card::Hysteria(e) => e.last_reason(),
        }
    }
    fn clear_last(&self) {
        match self {
            Card::SingBox(e) => e.clear_last(),
            Card::Hysteria(e) => e.clear_last(),
        }
    }
    /// (a Hysteria server card has one exit: the caller falls back to it)
    fn route_of(&self, who: &str, target: Option<&str>) -> Option<(String, bool)> {
        match self {
            Card::SingBox(e) => e.route_of(who, target),
            Card::Hysteria(_) => None,
        }
    }
    fn exit_totals(&self) -> HashMap<String, (f64, f64)> {
        match self {
            Card::SingBox(e) => e.exit_totals(),
            Card::Hysteria(e) => e.exit_totals(),
        }
    }
    fn connections(&self) -> Vec<Value> {
        match self {
            Card::SingBox(e) => e.connections(),
            Card::Hysteria(e) => e.connections(),
        }
    }
    fn close_connections(&self, ids: &[String]) {
        match self {
            Card::SingBox(e) => e.close_connections(ids),
            Card::Hysteria(e) => e.close_connections(ids),
        }
    }
    fn way_totals(&self) -> HashMap<(String, bool), [f64; 3]> {
        match self {
            Card::SingBox(e) => e.way_totals(),
            Card::Hysteria(e) => e.way_totals(),
        }
    }
    /// take new settings while it runs (false: they need a restart)
    fn apply(&mut self, proxy: &Value, glob: &Glob) -> bool {
        match self {
            Card::SingBox(e) => e.apply(proxy, glob),
            Card::Hysteria(e) => e.apply(proxy, glob),
        }
    }
    fn stop(&mut self) {
        match self {
            Card::SingBox(e) => e.stop(),
            Card::Hysteria(e) => e.stop(),
        }
    }
    fn set_app_on(&self, on: bool) -> Result<(), String> {
        match self {
            Card::SingBox(e) => e.set_app_on(on),
            Card::Hysteria(e) => e.set_app_on(on),
        }
    }
}

struct Running {
    engine: Card,
    proxy: Value,
    /// it runs both sides of the switches on its way (`live_form`), not only the one they stand on
    live: bool,
    /// what engine_for chose at start (a change of it means a restart)
    engine_choice: (Kind, PathBuf),
    generation: u64,
    /// the VPN bypass instances it holds (released when it stops)
    bypass: Vec<String>,
    /// its PAC file server (stops when dropped)
    pac: Option<crate::pac::Server>,
}

#[derive(Default)]
struct Shared {
    status: HashMap<String, State>,
    /// counters of earlier runs of each card (Python keeps one Stats object across restarts)
    carried: HashMap<String, Stats>,
    running: HashMap<String, Running>,
}

pub struct Manager {
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Shared>>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// where the cards' rule-sets are (refreshed while they run)
    pub ruleset_dir: PathBuf,
}

/// What another thread needs of the manager (the connection check starts and reads its own card).
#[derive(Clone)]
pub struct Remote {
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Shared>>,
}

impl Remote {
    pub fn start(&self, proxy: &Value, glob: &Glob) -> Receiver<bool> {
        let (t, r) = channel();
        let _ = self.tx.send(Cmd::Start(proxy.clone(), glob.clone(), Some(t)));
        r
    }

    pub fn stop(&self, id: &str) -> Receiver<()> {
        self.stop_because(id, "")
    }

    /// stop a card, the log saying why
    pub fn stop_because(&self, id: &str, why: &str) -> Receiver<()> {
        let (t, r) = channel();
        let _ = self.tx.send(Cmd::Stop(id.to_string(), why.to_string(), Some(t)));
        r
    }

    pub fn state(&self, id: &str) -> State {
        self.shared.locked().status.get(id).cloned().unwrap_or(State::Stopped)
    }

    pub fn last_error(&self, id: &str) -> String {
        self.shared.locked().running.get(id).map(|r| r.engine.last_error()).unwrap_or_default()
    }

    pub fn last_reason(&self, id: &str) -> String {
        self.shared.locked().running.get(id).map(|r| r.engine.last_reason()).unwrap_or_default()
    }

    pub fn clear_last(&self, id: &str) {
        if let Some(r) = self.shared.locked().running.get(id) {
            r.engine.clear_last();
        }
    }
}

/// A card's engine settings (`<id>.json`, `<id>-hysteria.yaml`) hold its passwords and live only while it runs;
/// ProxyDock deletes them when the card stops. Ones a crash or a power cut left behind are deleted at the next start
/// (before any card runs). Other files of the run folder (the bans, the IP version measurements) stay.
pub fn remove_stale_engine_files(run_dir: &std::path::Path) -> usize {
    let Ok(rd) = std::fs::read_dir(run_dir) else { return 0 };
    let mut n = 0;
    for f in rd.flatten() {
        let name = f.file_name().to_string_lossy().to_string();
        let engine = if name.ends_with("-hysteria.yaml") {
            true
        } else if name.ends_with(".json") {
            std::fs::read_to_string(f.path())
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .is_some_and(|v| v.get("outbounds").is_some() || v.get("inbounds").is_some())
        } else {
            false
        };
        if engine && std::fs::remove_file(f.path()).is_ok() {
            n += 1;
        }
    }
    n
}

/// where the worker finds the engines' folders (replaceable for tests)
#[derive(Clone)]
pub struct Folders {
    pub run_dir: PathBuf,
    pub cert_dir: PathBuf,
    pub ruleset_dir: PathBuf,
    /// tests: run every Hysteria2 server card on the official core, loopback ones too
    pub force_hysteria: bool,
    /// tests: start every sing-box card through this helper (normally only TUN cards without administrator
    /// rights, through UAC)
    pub force_helper: Option<Launch>,
}

impl Default for Folders {
    fn default() -> Self {
        Folders {
            run_dir: guard::run_dir(),
            cert_dir: crate::paths::cert_dir(),
            ruleset_dir: rulesets::ruleset_dir(),
            force_hysteria: false,
            force_helper: None,
        }
    }
}

impl Manager {
    pub fn new(events: Events) -> Manager {
        let folders = Folders::default();
        remove_stale_engine_files(&folders.run_dir);
        // (Linux / macOS: the engines a crash left running; Windows' job ended them with that copy)
        #[cfg(unix)]
        crate::singbox::process::end_leftovers(&folders.run_dir);
        Manager::with_folders(events, folders)
    }

    pub fn with_folders(events: Events, folders: Folders) -> Manager {
        guard::set_run_dir(folders.run_dir.clone());
        let (tx, rx) = channel();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let ruleset_dir = folders.ruleset_dir.clone();
        let w = Worker { tx: tx.clone(), shared: shared.clone(), events, folders, generation: 0, app_on: true };
        let worker = std::thread::Builder::new().name("proxy-manager".into()).spawn(move || w.run(rx)).ok();
        Manager { tx, shared, worker, ruleset_dir }
    }

    pub fn remote(&self) -> Remote {
        Remote { tx: self.tx.clone(), shared: self.shared.clone() }
    }

    /// Start a card (a running one restarts). The receiver says whether it is running now.
    pub fn start(&self, proxy: &Value, glob: &Glob) -> Receiver<bool> {
        let (t, r) = channel();
        let _ = self.tx.send(Cmd::Start(proxy.clone(), glob.clone(), Some(t)));
        r
    }

    pub fn stop(&self, id: &str) -> Receiver<()> {
        self.stop_because(id, "")
    }

    /// stop a card, the log saying why ("Stopped: <why>")
    pub fn stop_because(&self, id: &str, why: &str) -> Receiver<()> {
        let (t, r) = channel();
        let _ = self.tx.send(Cmd::Stop(id.to_string(), why.to_string(), Some(t)));
        r
    }

    /// ProxyDock's own on / off switch: off = every card (running ones and any that start later) refuses all
    /// connections while staying up, on = back to normal. The cards' own on / off is left as it is.
    pub fn set_app_on(&self, on: bool) -> Receiver<()> {
        let (t, r) = channel();
        let _ = self.tx.send(Cmd::AppSwitch(on, Some(t)));
        r
    }

    /// stop every card, waiting at most `timeout` (`why`: what the log says)
    pub fn stop_all(&self, timeout: Duration, why: &str) {
        let (t, r) = channel();
        if self.tx.send(Cmd::StopAll(why.to_string(), t)).is_ok() {
            let _ = r.recv_timeout(timeout);
        }
    }

    /// A card's settings changed: a running card restarts when its inbound / outbound / routes, its engine or a
    /// setting that lives in the sing-box config changed; other changes apply at once.
    pub fn apply(&self, proxy: &Value, glob: &Glob) -> Receiver<()> {
        let (t, r) = channel();
        let _ = self.tx.send(Cmd::Apply(proxy.clone(), glob.clone(), Some(t)));
        r
    }

    /// The global settings changed: apply them to the running cards among `proxies`.
    pub fn apply_global(&self, glob: &Glob, proxies: &[Value]) {
        let _ = self.tx.send(Cmd::ApplyGlobal(glob.clone(), proxies.to_vec()));
    }

    pub fn state(&self, id: &str) -> State {
        self.shared.locked().status.get(id).cloned().unwrap_or(State::Stopped)
    }

    /// the cards running now (or starting)
    pub fn running_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.shared.locked().running.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Hand the running engines that can be over to the next copy of ProxyDock (a restart): they leave the running
    /// set without stopping (no "Stopped" in the log, their state left as it is). Waits at most `timeout`.
    pub fn detach_all(&self, timeout: Duration) -> Vec<crate::handoff::Detached> {
        let (t, r) = channel();
        if self.tx.send(Cmd::Detach(t)).is_err() {
            return vec![];
        }
        r.recv_timeout(timeout).unwrap_or_default()
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.shared.locked().running.contains_key(id)
    }

    /// a card's counters: earlier runs plus the running one
    pub fn stats(&self, id: &str) -> Stats {
        let sh = self.shared.locked();
        let mut s = sh.carried.get(id).cloned().unwrap_or_default();
        if let Some(r) = sh.running.get(id) {
            add(&mut s, &r.engine.stats(), true);
        }
        s
    }

    /// the message of the card's last failure (connection check), "" when none or not running
    pub fn last_error(&self, id: &str) -> String {
        self.shared.locked().running.get(id).map(|r| r.engine.last_error()).unwrap_or_default()
    }

    pub fn last_reason(&self, id: &str) -> String {
        self.shared.locked().running.get(id).map(|r| r.engine.last_reason()).unwrap_or_default()
    }

    /// the way (exit block, by a router rule) a recent connection of a running card took (`Engine::route_of`)
    pub fn route_of(&self, id: &str, who: &str, target: Option<&str>) -> Option<(String, bool)> {
        self.shared.locked().running.get(id).and_then(|r| r.engine.route_of(who, target))
    }

    /// {outbound block id: (up, down)} of a running card
    pub fn exit_totals(&self, id: &str) -> HashMap<String, (f64, f64)> {
        self.shared.locked().running.get(id).map(|r| r.engine.exit_totals()).unwrap_or_default()
    }

    /// the open connections of a running card (Engine::connections)
    pub fn connections(&self, id: &str) -> Vec<Value> {
        self.shared.locked().running.get(id).map(|r| r.engine.connections()).unwrap_or_default()
    }

    /// close a running card's connections by id (none: all)
    pub fn close_connections(&self, id: &str, ids: &[String]) {
        if let Some(r) = self.shared.locked().running.get(id) {
            r.engine.close_connections(ids);
        }
    }

    /// {(outbound block id, by a router rule): [up, down, connections opened]} of a running card
    pub fn way_totals(&self, id: &str) -> HashMap<(String, bool), [f64; 3]> {
        self.shared.locked().running.get(id).map(|r| r.engine.way_totals()).unwrap_or_default()
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.stop_all(Duration::from_secs(5), "");
        let _ = self.tx.send(Cmd::Quit);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

fn add(to: &mut Stats, s: &Stats, with_active: bool) {
    to.total += s.total;
    to.failed += s.failed;
    to.blocked += s.blocked;
    to.up += s.up;
    to.down += s.down;
    if with_active {
        to.tcp_active += s.tcp_active;
        to.udp_active += s.udp_active;
    }
}

/// "SOCKS5 127.0.0.1:1080 → Direct" (Python `ProxyInstance.summary`)
pub fn summary(proxy: &Value) -> String {
    summary_of(proxy, Kind::SingBox)
}

fn summary_of(proxy: &Value, kind_: Kind) -> String {
    let ib = &proxy["inbound"];
    let t = ib["type"].as_str().unwrap_or("");
    let kind = match t {
        "socks5" => "SOCKS5".to_string(),
        "socks4" => "SOCKS4".into(),
        "http" => "HTTP".into(),
        "https" => "HTTPS".into(),
        "mixed" => "SOCKS5 + HTTP".into(),
        "shadowsocks" => "Shadowsocks".into(),
        "hysteria2" => "Hysteria2".into(),
        "wireguard" => "WireGuard".into(),
        "openvpn" => "OpenVPN".into(),
        "forward" => tr("Port forward"),
        "tun" => "TUN".into(),
        "dns" => tr("DNS server"),
        other => other.into(),
    };
    let port = ib["port"].as_i64().unwrap_or(0);
    let where_ = match t {
        "tun" => format!("{} · {}", tr("all apps"), ib["tun_stack"].as_str().unwrap_or("mixed")),
        "wireguard" => format!("UDP {port}"),
        "openvpn" => format!("{} {port}", crate::ovpn::network(ib).to_uppercase()),
        _ => host_port(ib["host"].as_str().unwrap_or(""), port),
    };
    let mut parts = vec![];
    let mut ob = Some(&proxy["outbound"]);
    while let Some(o) = ob.filter(|o| o.is_object()) {
        let ot = o["type"].as_str().unwrap_or("");
        if ot == "group" {
            let names: Vec<&str> =
                o["members"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str()).collect();
            parts.push(format!("{} ({})", crate::graph::outbound_label("group"), names.join(", ")));
            break;
        }
        parts.push(match ot {
            "direct" | "block" => crate::graph::outbound_label(ot),
            _ => format!(
                "{} {}",
                crate::graph::outbound_label(ot),
                host_port(o["host"].as_str().unwrap_or(""), o["port"].as_i64().unwrap_or(0))
            ),
        });
        ob = o.get("via").filter(|v| !v.is_null());
    }
    let engine = if kind_ == Kind::Hysteria { " · Hysteria2 + sing-box" } else { "" };
    format!("{kind} {where_} → {}{engine}", parts.join(" ⇢ "))
}

/// may this process create a TUN device (Windows: elevated, elsewhere: root)
pub fn is_admin() -> bool {
    #[cfg(windows)]
    {
        unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
    }
    #[cfg(not(windows))]
    {
        // (the effective user: 0 is root)
        std::process::Command::new("id")
            .arg("-u")
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
    }
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || guard::is_loopback_ip(host)
}

/// A card with both sides of its switches (`graph::compile`'s "live"), as its engine runs it: turning one restarts
/// nothing then. None: no switch, or a side that needs a direct line VM of its own (it is started for nothing).
pub fn live_form(proxy: &Value) -> Option<Value> {
    let live = proxy.get("live")?.as_object()?;
    let mut p = proxy.clone();
    p.as_object_mut()?.remove("live");
    for (k, v) in live {
        p[k.as_str()] = v.clone();
    }
    (crate::bypass::instances_in(&p) == crate::bypass::instances_in(proxy)).then_some(p)
}

/// the card on the sides its switches stand on now
fn one_side(proxy: &Value) -> Value {
    let mut p = proxy.clone();
    if let Some(o) = p.as_object_mut() {
        o.remove("live");
    }
    p
}

struct Worker {
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Shared>>,
    events: Events,
    folders: Folders,
    generation: u64,
    /// ProxyDock's own switch (cards started while it is off start refusing everything)
    app_on: bool,
}

impl Worker {
    fn run(mut self, rx: Receiver<Cmd>) {
        while let Ok(cmd) = rx.recv() {
            match cmd {
                Cmd::Start(p, g, done) => {
                    let ok = self.start(&p, &g);
                    if let Some(d) = done {
                        let _ = d.send(ok);
                    }
                }
                Cmd::Stop(id, why, done) => {
                    self.stop_for(&id, &why);
                    if let Some(d) = done {
                        let _ = d.send(());
                    }
                }
                Cmd::Detach(done) => {
                    let _ = done.send(self.detach_all());
                }
                Cmd::StopAll(why, done) => {
                    let ids: Vec<String> = self.shared.locked().running.keys().cloned().collect();
                    for id in ids {
                        self.stop_for(&id, &why);
                    }
                    let _ = done.send(());
                }
                Cmd::Apply(p, g, done) => {
                    self.apply(&p, &g);
                    if let Some(d) = done {
                        let _ = d.send(());
                    }
                }
                Cmd::ApplyGlobal(g, proxies) => {
                    for p in proxies {
                        self.apply(&p, &g);
                    }
                }
                Cmd::Died(id, generation, text) => self.died(&id, generation, text),
                Cmd::AppSwitch(on, done) => {
                    self.app_on = on;
                    let sh = self.shared.locked();
                    for r in sh.running.values() {
                        if let Err(e) = r.engine.set_app_on(on) {
                            self.log(Level::Error, &e, Some(&r.proxy));
                        }
                    }
                    drop(sh);
                    if let Some(d) = done {
                        let _ = d.send(());
                    }
                }
                Cmd::Quit => break,
            }
        }
        // the manager is gone: nothing may outlive it
        let all: Vec<Running> = self.shared.locked().running.drain().map(|(_, r)| r).collect();
        for mut r in all {
            r.engine.stop();
            release_bypass(&r.bypass);
        }
    }

    fn set(&self, id: &str, st: State) {
        self.shared.locked().status.insert(id.to_string(), st.clone());
        (self.events.status)(id, &st);
    }

    fn log(&self, level: Level, message: &str, proxy: Option<&Value>) {
        let (pid, name) =
            proxy.map_or(("", ""), |p| (p["id"].as_str().unwrap_or(""), p["name"].as_str().unwrap_or("")));
        (self.events.log)(Entry {
            time: now_text(),
            level,
            message: clean(message),
            proxy_id: pid.into(),
            proxy_name: name.into(),
            keys: crate::log::keys_of(level, message),
        });
    }

    /// everything a card's sing-box needs besides its settings: the engine, rule-sets, certificate, TUN exclusions
    fn prepare(&self, proxy: &Value, glob: &Glob) -> Result<(EngineEnv, (Kind, PathBuf)), String> {
        let mut choice = singbox::engine_for(proxy, glob)?;
        let ib_type = proxy["inbound"]["type"].as_str().unwrap_or("");
        if self.folders.force_hysteria && ib_type == "hysteria2" {
            singbox::find_hysteria(glob).ok_or_else(|| tr("The Hysteria2 core was not found"))?;
            choice.0 = Kind::Hysteria;
        }
        let mut helper = self.folders.force_helper.clone();
        if helper.is_none() && ib_type == "tun" && !is_admin() {
            // TUN needs administrator rights: this card's sing-box runs through the UAC helper, which only runs
            // the bundled sing-box (never a configured or downloaded one), so that is the one checked here
            helper = Some(Launch::this_program().ok_or_else(|| tr("sing-box was not found"))?);
            let bundled = singbox::find_bundled(singbox::EXE).ok_or_else(|| tr("sing-box was not found"))?;
            if singbox::uses_certificate_pin(proxy)
                && !singbox::version::of(&bundled).is_some_and(|v| v.has_certificate_pin())
            {
                return Err(tr("certificate pinning needs sing-box 1.15 or later"));
            }
            choice.1 = bundled;
        }
        let need = rulesets::needed(proxy);
        let rulesets = if need.is_empty() {
            vec![]
        } else {
            rulesets::ensure_in(&self.folders.ruleset_dir, &need, &rulesets::http_get, &|m| {
                self.log(Level::Warn, m, Some(proxy))
            })?
        };
        let cert = if crate::config::inbound_uses_cert(&proxy["inbound"]) {
            Some(crate::tls::server_cert_paths(proxy, &self.folders.cert_dir).map_err(|e| e.to_string())?)
        } else {
            None
        };
        let mut exclude_paths = vec![];
        if ib_type == "tun" {
            let mut v: Vec<String> =
                [Some(choice.1.clone()), singbox::find_hysteria(glob), std::env::current_exe().ok()]
                    .into_iter()
                    .flatten()
                    .map(|p| std::path::absolute(&p).unwrap_or(p).display().to_string())
                    .collect();
            v.sort();
            v.dedup();
            exclude_paths = v;
        }
        let env = EngineEnv {
            exe: choice.1.clone(),
            run_dir: self.folders.run_dir.clone(),
            bans_path: guard::bans_path(),
            rulesets,
            cert,
            exclude_paths,
            helper,
            bypass: vec![],
            app_on: self.app_on,
        };
        Ok((env, choice))
    }

    /// the engine choice prepare would make (without downloads or certificates)
    fn prepare_choice(&self, proxy: &Value, glob: &Glob) -> Option<(Kind, PathBuf)> {
        let mut c = singbox::engine_for(proxy, glob).ok()?;
        let ib_type = proxy["inbound"]["type"].as_str().unwrap_or("");
        if self.folders.force_hysteria && ib_type == "hysteria2" {
            c.0 = Kind::Hysteria;
        }
        if self.folders.force_helper.is_none() && ib_type == "tun" && !is_admin() {
            c.1 = singbox::find_bundled(singbox::EXE)?;
        }
        Some(c)
    }

    fn start(&mut self, proxy: &Value, glob: &Glob) -> bool {
        let id = proxy["id"].as_str().unwrap_or("").to_string();
        self.set(&id, State::Starting);
        // (what takes long, the direct line VM and the downloads, comes before the engine that runs now is stopped)
        let bypass = self.acquire_bypass(proxy);
        let one = one_side(proxy);
        let live = live_form(proxy).and_then(|p| self.prepare(&p, glob).ok().map(|x| (p, x)));
        let own = if bypass.is_ok() && live.is_none() { Some(self.prepare(&one, glob)) } else { None };
        if self.shared.locked().running.contains_key(&id) {
            self.stop(&id, true);
        }
        let bypass = match bypass {
            Ok(b) => b,
            Err(msg) => {
                self.fail(proxy, msg);
                return false;
            }
        };
        let held: Vec<String> = bypass.iter().map(|(n, _)| n.clone()).collect();
        let mut started = Err(String::new());
        if let Some((form, prepared)) = live {
            started = self.launch(proxy, &form, true, glob, prepared, &bypass);
        }
        if started.is_err() {
            // (no switch, or the side it does not stand on is what cannot run)
            started = own
                .unwrap_or_else(|| self.prepare(&one, glob))
                .and_then(|prepared| self.launch(proxy, &one, false, glob, prepared, &bypass));
        }
        match started {
            Ok(mut r) => {
                let kind = r.engine_choice.0;
                r.pac = self.start_pac(proxy);
                self.shared.locked().running.insert(id.clone(), r);
                self.set(&id, State::Running);
                self.log(
                    Level::Info,
                    &tr("Started: {summary}").replace("{summary}", &summary_of(proxy, kind)),
                    Some(proxy),
                );
                self.open_proxy_warnings(proxy);
                true
            }
            Err(msg) => {
                release_bypass(&held);
                self.fail(proxy, msg);
                false
            }
        }
    }

    /// run `form` of the card `proxy` (its "live" form, or itself)
    fn launch(
        &mut self,
        proxy: &Value,
        form: &Value,
        live: bool,
        glob: &Glob,
        (mut env, choice): (EngineEnv, (Kind, PathBuf)),
        bypass: &[(String, crate::bypass::hub::Endpoint)],
    ) -> Result<Running, String> {
        let id = proxy["id"].as_str().unwrap_or("").to_string();
        env.bypass = bypass.to_vec();
        self.generation += 1;
        let generation = self.generation;
        let (tx, log_events, log_proxy) = (self.tx.clone(), self.events.log.clone(), proxy.clone());
        let hooks = Hooks {
            log: Arc::new(move |lv, m| {
                (log_events)(Entry {
                    time: now_text(),
                    level: lv,
                    message: clean(m),
                    proxy_id: log_proxy["id"].as_str().unwrap_or("").into(),
                    proxy_name: log_proxy["name"].as_str().unwrap_or("").into(),
                    keys: crate::log::keys_of(lv, m),
                })
            }),
            died: Arc::new(move |text| {
                let _ = tx.send(Cmd::Died(id.clone(), generation, text));
            }),
        };
        let engine = if choice.0 == Kind::Hysteria {
            let hy = singbox::find_hysteria(glob).ok_or_else(|| tr("The Hysteria2 core was not found"))?;
            HyEngine::start(form, glob, &env, hooks, &hy).map(|e| Card::Hysteria(Box::new(e)))
        } else {
            Engine::start(form, glob, &env, hooks).map(|e| Card::SingBox(Box::new(e)))
        };
        let engine = engine.map_err(|e| start_message(&e, proxy))?;
        let held = bypass.iter().map(|(n, _)| n.clone()).collect();
        Ok(Running { engine, proxy: proxy.clone(), live, engine_choice: choice, generation, bypass: held, pac: None })
    }

    fn fail(&self, proxy: &Value, msg: String) {
        let id = proxy["id"].as_str().unwrap_or("");
        self.set(id, State::Error(msg.clone()));
        let name = proxy["name"].as_str().unwrap_or("");
        self.log(
            Level::Error,
            &tr("[{name}] failed to start: {msg}").replace("{name}", name).replace("{msg}", &msg),
            None,
        );
    }

    /// start (or join) the VPN bypass VMs the card leaves through; all or none
    fn acquire_bypass(&self, proxy: &Value) -> Result<Vec<(String, crate::bypass::hub::Endpoint)>, String> {
        let names = crate::bypass::instances_in(proxy);
        let mut got = vec![];
        for n in names {
            let hub = crate::bypass::hub::hub();
            if hub.locked().in_use(&n) == 0 {
                self.log(
                    Level::Info,
                    &tr("Starting the direct line VM ({name})...").replace("{name}", &crate::bypass::label(&n)),
                    Some(proxy),
                );
            }
            let r = hub.locked().acquire(&n);
            match r {
                Ok(ep) => got.push((n, ep)),
                Err(e) => {
                    release_bypass(&got.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>());
                    return Err(e);
                }
            }
        }
        Ok(got)
    }

    fn open_proxy_warnings(&self, proxy: &Value) {
        let ib = &proxy["inbound"];
        let t = ib["type"].as_str().unwrap_or("");
        let host = ib["host"].as_str().unwrap_or("");
        if t == "tun" || is_loopback_host(host) {
            return;
        }
        if t == "socks4" {
            self.log(
                Level::Warn,
                &tr("SOCKS4 has no password authentication; anyone can use it if it is exposed"),
                Some(proxy),
            );
        } else if crate::config::AUTH_INBOUND_TYPES.contains(&t) && ib["auth_enabled"] != Value::Bool(true) {
            let hp = host_port(host, ib["port"].as_i64().unwrap_or(0));
            self.log(
                Level::Warn,
                &tr("Listening on {host_port} without authentication (open proxy)").replace("{host_port}", &hp),
                Some(proxy),
            );
        }
    }

    /// take a card out of the running set and stop its engine (counters carried over)
    /// the card's PAC file, when it has one (a port that cannot be opened is logged; the card still runs)
    fn start_pac(&self, proxy: &Value) -> Option<crate::pac::Server> {
        let ib = &proxy["inbound"];
        let t = ib["type"].as_str().unwrap_or("");
        let pac_port = ib["pac_port"].as_u64().filter(|p| (1..=65535).contains(p))? as u16;
        if !crate::pac::PAC_TYPES.contains(&t) {
            return None;
        }
        let host = ib["host"].as_str().unwrap_or("127.0.0.1");
        let port = ib["port"].as_u64().unwrap_or(0) as u16;
        match crate::pac::Server::start(t, host, port, pac_port) {
            Ok(s) => {
                let url = crate::pac::pac_url(ib).unwrap_or_default();
                self.log(Level::Info, &tr("PAC file: {url}").replace("{url}", &url), Some(proxy));
                Some(s)
            }
            Err(e) => {
                let m = tr("Could not open the PAC file on port {port}: {error}")
                    .replace("{port}", &pac_port.to_string())
                    .replace("{error}", &e.to_string());
                self.log(Level::Warn, &m, Some(proxy));
                None
            }
        }
    }

    /// (a card through a VPN bypass VM is not handed over: the VM ends with this copy)
    fn detach_all(&mut self) -> Vec<crate::handoff::Detached> {
        let ids: Vec<String> = self.shared.locked().running.keys().cloned().collect();
        let mut out = vec![];
        for id in ids {
            let detached = {
                let mut sh = self.shared.locked();
                let Some(r) = sh.running.get_mut(&id) else { continue };
                match &mut r.engine {
                    Card::SingBox(e) if r.bypass.is_empty() => e.detach(),
                    _ => None,
                }
            };
            if let Some(d) = detached {
                // (its engine stops nothing when dropped now; the PAC server ends)
                let r = self.shared.locked().running.remove(&id);
                drop(r);
                out.push(d);
            }
        }
        out
    }

    fn take_and_stop(&self, id: &str) -> Option<Value> {
        let r = self.shared.locked().running.remove(id)?;
        let Running { mut engine, proxy, bypass, pac, .. } = r;
        drop(pac);
        engine.stop();
        release_bypass(&bypass);
        let s = engine.stats();
        add(self.shared.locked().carried.entry(id.to_string()).or_default(), &s, false);
        Some(proxy)
    }

    fn stop(&self, id: &str, quiet: bool) {
        let proxy = self.take_and_stop(id);
        if !quiet {
            if let Some(p) = &proxy {
                self.log(Level::Info, &tr("Stopped"), Some(p));
            }
            self.set(id, State::Stopped);
        }
    }

    /// stop, the log line saying why ("Stopped" alone when `why` is "")
    fn stop_for(&self, id: &str, why: &str) {
        let proxy = self.take_and_stop(id);
        if let Some(p) = &proxy {
            let m = if why.is_empty() { tr("Stopped") } else { tr("Stopped: {why}").replace("{why}", why) };
            self.log(Level::Info, &m, Some(p));
        }
        self.set(id, State::Stopped);
    }

    fn died(&self, id: &str, generation: u64, text: String) {
        let current = self.shared.locked().running.get(id).map(|r| r.generation);
        if current != Some(generation) {
            return; // an older run of the card, already replaced or stopped
        }
        self.take_and_stop(id);
        self.set(id, State::Error(text));
    }

    fn apply(&mut self, proxy: &Value, glob: &Glob) {
        let id = proxy["id"].as_str().unwrap_or("").to_string();
        // (what makes it restart, for the log)
        let why: Vec<String> = {
            let mut sh = self.shared.locked();
            let Some(r) = sh.running.get_mut(&id) else { return };
            // (None: it ran both sides of a switch, and there is no such form of it now)
            let form = if r.live { live_form(proxy) } else { Some(one_side(proxy)) };
            let mut why = vec![];
            if r.proxy["inbound"] != proxy["inbound"] {
                why.push(tr("its listening address or port"));
            }
            match self.prepare_choice(form.as_ref().unwrap_or(proxy), glob) {
                None => why.push(tr("its core")),
                Some(c) if c != r.engine_choice => {
                    why.push(if c.0 != r.engine_choice.0 { tr("its core") } else { tr("its core's version") })
                }
                Some(_) => {}
            }
            if why.is_empty() && !form.is_some_and(|f| r.engine.apply(&f, glob)) {
                why.push(tr("settings that need a restart"));
            }
            if why.is_empty() {
                r.proxy = proxy.clone();
            }
            why
        };
        if why.is_empty() {
            self.log(Level::Info, &tr("Applied without a restart"), Some(proxy));
        } else {
            self.log(Level::Info, &tr("Restarting to apply: {what}").replace("{what}", &why.join(", ")), Some(proxy));
            self.start(proxy, glob);
        }
    }
}

fn release_bypass(names: &[String]) {
    if names.is_empty() {
        return;
    }
    let mut hub = crate::bypass::hub::hub().locked();
    for n in names {
        hub.release(n);
    }
}

/// a start error as the card shows it (Python `ProxyManager._start`)
fn start_message(e: &StartError, proxy: &Value) -> String {
    let ib = &proxy["inbound"];
    let port = ib["port"].as_i64().unwrap_or(0).to_string();
    match e {
        StartError::PortInUse(_) => tr("Port {port} is already in use by another program").replace("{port}", &port),
        StartError::AccessDenied(_) => {
            tr("Port {port} cannot be used (reserved by Windows, or no permission)").replace("{port}", &port)
        }
        StartError::AddressNotAvailable(_) => {
            tr("This PC does not have the address {host}").replace("{host}", ib["host"].as_str().unwrap_or(""))
        }
        StartError::Other(t) => t.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stale_engine_files_go_and_the_rest_stays() {
        let dir = std::env::temp_dir().join(format!("pd-run-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let put = |n: &str, t: &str| std::fs::write(dir.join(n), t).unwrap();
        put("abc.json", r#"{"inbounds": [], "outbounds": [{"password": "x"}]}"#);
        put("abc-hysteria.yaml", "{}");
        put("bans.json", r#"{"version": 3, "rules": []}"#);
        put("abc-ip6_0.json", r#"{"version": 3, "rules": []}"#);
        assert_eq!(remove_stale_engine_files(&dir), 2);
        let mut left: Vec<String> =
            std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.file_name().to_string_lossy().into()).collect();
        left.sort();
        assert_eq!(left, ["abc-ip6_0.json", "bans.json"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn summaries() {
        let p = json!({"inbound": {"type": "socks5", "host": "::1", "port": 1080},
            "outbound": {"type": "socks5", "host": "10.0.0.1", "port": 9, "via": {"type": "direct", "via": null}}});
        assert_eq!(summary(&p), "SOCKS5 [::1]:1080 → SOCKS5 proxy 10.0.0.1:9 ⇢ Direct");
        let p = json!({"inbound": {"type": "wireguard", "host": "0.0.0.0", "port": 51820},
            "outbound": {"type": "group", "members": [{"name": "a"}, {"name": "b"}]}});
        assert_eq!(summary(&p), "WireGuard UDP 51820 → Group (a, b)");
    }
}
