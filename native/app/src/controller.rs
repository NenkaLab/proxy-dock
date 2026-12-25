//! The core process's controller (Python: the non-UI half of `ui/window.py`): reads the settings, runs the cards
//! through the manager (autostart, auto-restart with back-off), keeps the recent log, and serves the window
//! process over ipc. Everything happens on one controller thread fed by a channel.

use crate::{canvas, ipc};
use routedock_core::i18n::tr;
use routedock_core::log::{Entry, Level};
use routedock_core::manager::{self, Events, Manager, State};
use routedock_core::sync::Locked;
use routedock_core::{config, edit, form, graph, lines, log};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet, VecDeque};

/// a canvas block's port: the block's key and the port's index (auto ports)
type PortRef = (String, usize);
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod applock;
mod firewall;
mod webdash;
mod wizard;

pub const LOG_KEEP: usize = 5000;
/// log lines a newly opened window gets
pub const LOG_SEND: usize = 2000;
/// a part of a card (its compiled keys) as the log names it
fn part_name(key: &str) -> String {
    tr(match key {
        "name" => "its name",
        "inbound" => "the inbound",
        "outbound" | "exit" => "the outbound",
        "overrides" => "its options",
        "routes" => "the routing rules",
        _ => "other settings",
    })
}

/// seconds before restart attempt 1, 2, 3, ... (then every 60 s)
pub const RESTART_DELAYS: [u64; 5] = [3, 6, 12, 30, 60];

enum Msg {
    Status(String, State),
    Log(Entry),
    Client(u64, TcpStream),
    Command(u64, Value),
    ClientGone(u64),
    Tick,
    Toggle(String),
    StopAll,
    /// a command from the tray menu (start at login, the PC block)
    Tray(Value),
    Quit(Sender<()>),
    /// the result of work done on another thread (a network check, a download), applied on the controller's
    Work(Box<dyn FnOnce(&mut Controller) + Send>),
}

/// work for another thread: it returns what to do with its result on the controller's thread
type Job = Box<dyn FnOnce() -> Box<dyn FnOnce(&mut Controller) + Send> + Send>;

/// editor buttons that need the network (their work runs on another thread)
const NETWORK_ACTIONS: [&str; 3] = ["sub.update", "sni.detect", "probe"];

/// undo steps kept (Python `UNDO_LIMIT`)
const UNDO_LIMIT: usize = 100;
/// the PC block's live state: never undone (Python `PC_RUNTIME`)
const PC_RUNTIME: [&str; 3] = ["backup", "applied", "server"];

/// shows a message in the tray when no window is open (Python `on_notify` -> `tray.showMessage`)
pub type Notify = Arc<dyn Fn(&str) + Send + Sync>;

/// What the tray process does for the controller.
#[derive(Clone)]
pub struct Hooks {
    pub notify: Notify,
    /// quit the whole app (the window closed with "Quit with the X button" on)
    pub quit: Arc<dyn Fn() + Send + Sync>,
    /// start again: the whole app (true) or only the window (false: a new app scale)
    pub restart: Arc<dyn Fn(bool) + Send + Sync>,
    /// the tray icon's tooltip (cards running, rates, connections), once a second when it changes
    pub tooltip: Notify,
    /// the tray icon's look when it changes: "ok", "updating", "off" (switched off), "error" (a card failed)
    pub look: Notify,
    /// open the window on page n (the tray's status panel: "Open RouteDock", "Settings")
    pub open: Arc<dyn Fn(u32) + Send + Sync>,
    /// the global hotkeys changed: register them again (on the tray's thread)
    pub hotkeys: Arc<dyn Fn() + Send + Sync>,
}

impl Default for Hooks {
    fn default() -> Self {
        Hooks {
            notify: Arc::new(|_| {}),
            quit: Arc::new(|| {}),
            restart: Arc::new(|_| {}),
            tooltip: Arc::new(|_| {}),
            look: Arc::new(|_| {}),
            open: Arc::new(|_| {}),
            hotkeys: Arc::new(|| {}),
        }
    }
}

/// seconds of throughput the statistics graph shows (Python `stats.POINTS`)
pub const STAT_POINTS: usize = 60;

/// the first automatic update check after starting (Python: 10 s)
const UPDATE_FIRST: Duration = Duration::from_secs(10);
/// how often it is seen whether the next one is due (one that got no answer stays due)
const UPDATE_POLL: Duration = Duration::from_secs(10 * 60);

/// updates (Python `ui/updater.py`): the newer release found, what the About page says, a download in progress
#[derive(Default)]
struct UpdateState {
    release: Option<routedock_core::update::Release>,
    status: String,
    checking: bool,
    downloading: bool,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    /// when to see whether an automatic check is due
    next_check: Option<Instant>,
    /// the last check got no answer (the automatic ones after it do not log that again)
    unanswered: bool,
    /// an update that did not go through: (what happened, "setup" | "restart" | "": what its button does)
    failure: Option<(String, String)>,
    /// the update is being put in place (until this copy quits, or it failed)
    installing: bool,
    /// downloads take the installer (the usual way), not the program archive: an in-place update failed
    no_in_place: bool,
    /// "Install the usual way" waits on the release check, then downloads
    setup_after_check: bool,
}

/// outbound blocks measured at the same time (Python: a pool of 4)
const LATENCY_WORKERS: usize = 4;

/// the first subscription check after starting, then how often (Python `update_due_subscriptions` timers)
const SUB_FIRST: Duration = Duration::from_secs(20);
const SUB_EVERY: Duration = Duration::from_secs(15 * 60);
/// the log and settings backups: looked at this long after the start, then every hour
const BACKUP_FIRST: Duration = Duration::from_secs(30);
/// the exit watch measures first this long after the start (the cards are up by then)
const WATCH_FIRST: Duration = Duration::from_secs(60);
const BACKUP_EVERY: Duration = Duration::from_secs(3600);

/// the label of an editor button while its work runs
fn busy_label(action: &str) -> &'static str {
    match action {
        "sub.update" => "Updating…",
        "sni.detect" => "Connecting…",
        _ => "Checking…",
    }
}

/// a hand-picked group for the tray: (id, name, [(member id, name)], the member in use)
pub type QuickGroup = (String, String, Vec<(String, String)>, String);

/// What the tray menu can change without the window (Python `_tray_quick_actions`)
#[derive(Clone, Debug, Default)]
pub struct Quick {
    /// IF blocks in switch mode: (id, name, on)
    pub switches: Vec<(String, String, bool)>,
    /// groups that use the member picked by hand: (id, name, [(member id, name)], the member in use)
    pub groups: Vec<QuickGroup>,
    /// RouteDock's own switch (home page)
    pub app_on: bool,
}

/// a card as the tray menu shows it
#[derive(Clone, Debug)]
pub struct CardInfo {
    pub id: String,
    pub name: String,
    pub state: State,
    pub autostart: bool,
}

/// What the tray holds: commands to the controller and the window's connection details.
#[derive(Clone)]
pub struct Handle {
    tx: Sender<Msg>,
    pub port: u16,
    pub token: String,
    cards: Arc<Mutex<Vec<CardInfo>>>,
    glob: Arc<Mutex<Map<String, Value>>>,
    pc: Arc<Mutex<Option<String>>>,
    quick: Arc<Mutex<Quick>>,
}

impl Handle {
    /// a global setting as saved (the window's scale, ...)
    pub fn setting(&self, key: &str) -> Value {
        self.glob.locked().get(key).cloned().unwrap_or(Value::Null)
    }

    pub fn cards(&self) -> Vec<CardInfo> {
        self.cards.locked().clone()
    }

    /// start a stopped card, stop a running one
    pub fn toggle(&self, id: &str) {
        let _ = self.tx.send(Msg::Toggle(id.to_string()));
    }

    pub fn stop_all(&self) {
        let _ = self.tx.send(Msg::StopAll);
    }

    /// a warning in the log (from the tray process)
    pub fn warn(&self, message: &str) {
        let m = message.to_string();
        let _ = self.tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.app_log(Level::Warn, &m))));
    }

    /// the tray menu: "startup" {on}, "startup_hidden" {on}, "pc_off"
    pub fn tray(&self, cmd: Value) {
        let _ = self.tx.send(Msg::Tray(cmd));
    }

    /// the card the PC block uses as the system proxy (its name), if any
    pub fn pc_card(&self) -> Option<String> {
        self.pc.locked().clone()
    }

    /// what registering the global hotkeys gave ("" = all of them work): shown in Settings and the log
    pub fn hotkey_status(&self, problems: String) {
        let _ = self.tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
            if !problems.is_empty() && problems != c.hotkey_error {
                c.app_log(Level::Warn, &format!("{}\n{problems}", tr("Some hotkeys could not be registered")));
            }
            c.hotkey_error = problems;
            c.send_settings();
        })));
    }

    /// the IF switches and hand-picked groups for the tray menu
    pub fn quick(&self) -> Quick {
        self.quick.locked().clone()
    }

    /// opens the window on `page` (0: where it starts), or brings the open one to the front and turns it there; also
    /// with the app locked (the window asks for the lock itself)
    pub fn open_window(&self, page: u32) {
        let _ = self.tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.open_window(page))));
    }

    /// close the window only (it keeps its place; the tray and the cards go on)
    pub fn close_window(&self) {
        let _ = self.tx.send(Msg::Work(Box::new(|c: &mut Controller| c.broadcast(&json!({"ev": "close_window"})))));
    }

    /// A restart that keeps the cards running (`routedock_core::handoff`): the engines that can be are handed over
    /// and the package for the next copy written. Its path, or None (then the restart stops and starts the cards).
    pub fn handoff(&self, timeout: Duration) -> Option<PathBuf> {
        let (t, r) = channel();
        let work = move |c: &mut Controller| {
            let _ = t.send(c.hand_over());
        };
        self.tx.send(Msg::Work(Box::new(work))).ok()?;
        r.recv_timeout(timeout).ok().flatten()
    }

    /// stop every card and the controller (waits at most `timeout`)
    pub fn quit(&self, timeout: Duration) {
        let (t, r) = channel();
        if self.tx.send(Msg::Quit(t)).is_ok() {
            let _ = r.recv_timeout(timeout);
        }
    }

    /// ROUTEDOCK_IPC for the window process
    pub fn ipc_env(&self) -> String {
        format!("{} {}", self.port, self.token)
    }
}

/// This copy's arguments for the next one (a restart, an update): without what only this start was told
/// (`--restart`, `--adopt <file>`)
pub fn app_args(args: Vec<String>) -> Vec<String> {
    let mut out = vec![];
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--restart" => {}
            "--adopt" => {
                it.next();
            }
            _ => out.push(a),
        }
    }
    out
}

pub fn state_name(s: &State) -> &'static str {
    match s {
        State::Stopped => "stopped",
        State::Starting => "starting",
        State::Running => "running",
        State::Error(_) => "error",
    }
}

/// Read the settings at `config_path` and start the controller (autostart cards start right away).
pub fn spawn(config_path: PathBuf) -> std::io::Result<Handle> {
    spawn_with(config_path, Hooks::default())
}

/// `spawn` with what the tray does for it (notifications, quitting)
pub fn spawn_with(config_path: PathBuf, hooks: Hooks) -> std::io::Result<Handle> {
    let (tx, rx) = channel();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let token = routedock_core::util::random_hex(16);
    {
        let tx = tx.clone();
        std::thread::Builder::new().name("ipc-accept".into()).spawn(move || {
            for (n, s) in listener.incoming().flatten().enumerate() {
                if tx.send(Msg::Client(n as u64, s)).is_err() {
                    break;
                }
            }
        })?;
    }
    {
        let tx = tx.clone();
        std::thread::Builder::new().name("tick".into()).spawn(move || {
            while tx.send(Msg::Tick).is_ok() {
                std::thread::sleep(Duration::from_secs(1));
            }
        })?;
    }
    let cards = Arc::new(Mutex::new(vec![]));
    let shared_glob = Arc::new(Mutex::new(config::validate_global(&json!({}))));
    let pc = Arc::new(Mutex::new(None));
    let quick = Arc::new(Mutex::new(Quick::default()));
    let events = {
        let (a, b) = (tx.clone(), tx.clone());
        Events {
            status: Arc::new(move |id, st| {
                let _ = a.send(Msg::Status(id.to_string(), st.clone()));
            }),
            log: Arc::new(move |e| {
                let _ = b.send(Msg::Log(e));
            }),
        }
    };
    let manager = Manager::new(events);
    let mut c = Controller {
        tx: tx.clone(),
        token: token.clone(),
        manager,
        glob: config::validate_global(&json!({})),
        proxies: vec![],
        logs: VecDeque::new(),
        clients: HashMap::new(),
        restart_at: HashMap::new(),
        restart_count: HashMap::new(),
        waiting_link: HashSet::new(),
        waiting_vm: HashMap::new(),
        wanted: HashSet::new(),
        running_since: HashMap::new(),
        cards: cards.clone(),
        config_path,
        view: canvas::View::default(),
        graph: graph::empty(),
        can_save: false,
        tooltip: String::new(),
        tray_look: "ok",
        drafts: HashMap::new(),
        draft_base: HashMap::new(),
        flow_last: HashMap::new(),
        flow_sent: vec![],
        busy: std::collections::HashSet::new(),
        sub_busy: std::collections::HashSet::new(),
        next_sub_check: Instant::now() + SUB_FIRST,
        next_backup_check: Instant::now() + BACKUP_FIRST,
        backup_busy: false,
        rulesets_busy: false,
        probe_text: HashMap::new(),
        hooks,
        shared_glob: shared_glob.clone(),
        pc_card: pc.clone(),
        quick: quick.clone(),
        firewall: None,
        hotkey_error: String::new(),
        handing_off: false,
        pc_guard: None,
        update_watch: None,
        hotkey_targets: vec![],
        bypass_reason: Some(String::new()),
        bypass_code: "",
        bypass_checked: false,
        app_on: true,
        bypass_adapters: vec![],
        bypass_working: false,
        bypass_progress: String::new(),
        bypass_failed: String::new(),
        bypass_cancel: Arc::default(),
        bypass_getting: false,
        bypass_health_rev: 0,
        panel_point: Value::Null,
        fw_busy: false,
        fw: Default::default(),
        engines: None,
        update: UpdateState { next_check: Some(Instant::now() + UPDATE_FIRST), ..Default::default() },
        engine_text: String::new(),
        latency: HashMap::new(),
        latency_busy: std::collections::HashSet::new(),
        latency_round: None,
        speed: HashMap::new(),
        speed_busy: None,
        next_watch: Instant::now() + WATCH_FIRST,
        usage: Default::default(),
        usage_minute: 0,
        subserve: None,
        webui: None,
        web: Default::default(),
        net_last: None,
        net_busy: false,
        next_net: Instant::now(),
        routines_active: HashSet::new(),
        routines_minute: (7, 0),
        net_watching: false,
        net_looked: Instant::now(),
        // (the minute before now: what is due this minute still happens)
        sched_last: {
            let (wd, m) = routedock_core::log::local_clock();
            if m == 0 { ((wd + 6) % 7, 1439) } else { (wd, m - 1) }
        },
        watch_pending: std::collections::HashSet::new(),
        health: HashMap::new(),
        stat_last: HashMap::new(),
        stat_last_t: Instant::now(),
        stat_hist: HashMap::new(),
        exit_last: HashMap::new(),
        exit_hist: HashMap::new(),
        conn_running: false,
        wizard: None,
        conn_ok: vec![],
        conn_pings: vec![],
        conn_total: 0,
        file_log: None,
        event_log: None,
        masker: None,
        undo: vec![],
        redo: vec![],
        undo_base: Value::Null,
        undo_open: false,
        undo_quiet: false,
        switched_from: None,
        lock: Default::default(),
    };
    c.load();
    c.usage = routedock_core::usage::Usage::load(&c.config_path.with_file_name("usage.json"));
    c.apply_subserve();
    c.apply_webui();
    crate::ctl::publish(&c.config_path, port, &token);
    std::thread::Builder::new().name("controller".into()).spawn(move || c.run(rx))?;
    Ok(Handle { tx, port, token, cards, glob: shared_glob, pc, quick })
}

struct Client {
    stream: TcpStream,
    /// said hello with the right token
    ready: bool,
    /// the tray's status panel (a small window): only its own state, the settings and the language
    panel: bool,
}

struct Controller {
    tx: Sender<Msg>,
    token: String,
    manager: Manager,
    glob: Map<String, Value>,
    proxies: Vec<Value>,
    logs: VecDeque<Entry>,
    clients: HashMap<u64, Client>,
    restart_at: HashMap<String, Instant>,
    restart_count: HashMap<String, usize>,
    /// cards with auto-restart that stopped because their blocks no longer led to an exit: started again once
    /// they do
    waiting_link: HashSet<String>,
    /// cards with auto-restart that wait for a direct line VM switched off (its name -> card ids): they start
    /// when it comes up, and stay "meant to run" meanwhile (also over a restart of RouteDock)
    waiting_vm: HashMap<String, HashSet<String>>,
    /// the cards meant to run (running, starting, or failed and waiting to start again), kept in `running.json`:
    /// the ones with auto-restart start again at the next launch
    wanted: HashSet<String>,
    running_since: HashMap<String, Instant>,
    cards: Arc<Mutex<Vec<CardInfo>>>,
    config_path: PathBuf,
    /// the canvas of the loaded graph
    view: canvas::View,
    /// the block graph (validated; secrets in plain text, sealed when saved)
    graph: Map<String, Value>,
    /// false when the settings file could not be read: it is never overwritten then
    can_save: bool,
    /// the tray tooltip last sent
    tooltip: String,
    /// the tray icon's look last sent
    tray_look: &'static str,
    /// the block each window is editing: (kind, draft)
    drafts: HashMap<u64, (&'static str, Value)>,
    /// each window's draft as it was opened: the editor has unsaved changes while the draft differs
    draft_base: HashMap<u64, Value>,
    /// per way (card, exit block, by a rule): up bytes, down bytes and connections opened, at the last tick (for the
    /// per-link rates)
    flow_last: HashMap<crate::canvas::Way, [f64; 3]>,
    /// the per-link up + down rates and new connections last sent (all zero = nothing flowing)
    flow_sent: Vec<f64>,
    /// editor buttons whose work is running: (window, action)
    busy: std::collections::HashSet<(u64, String)>,
    /// subscription blocks being refreshed in the background
    sub_busy: std::collections::HashSet<String>,
    next_sub_check: Instant,
    /// the next look at the log / settings backups, and one running on its own thread
    next_backup_check: Instant,
    backup_busy: bool,
    /// a rule-set refresh is downloading
    rulesets_busy: bool,
    /// the last connection check of each window: (block, text, tone 0 / 1 ok / 2 failed)
    probe_text: HashMap<u64, (String, String, i32)>,
    hooks: Hooks,
    /// the global settings as the tray reads them
    shared_glob: Arc<Mutex<Map<String, Value>>>,
    /// the PC block's card (its name) for the tray menu
    pc_card: Arc<Mutex<Option<String>>>,
    quick: Arc<Mutex<Quick>>,
    /// the firewall block rule: None while it is being checked or changed
    firewall: Option<bool>,
    /// the hotkeys the tray could not register (one per line)
    hotkey_error: String,
    /// the running engines were handed over to the next copy (a restart): quitting leaves the system proxy set
    handing_off: bool,
    /// the guard that puts the system proxy back if this copy ends without doing it (`routedock_core::pcguard`)
    pc_guard: Option<routedock_core::pcguard::Guard>,
    /// until when to look for the updater's report (it writes it once this copy is up)
    update_watch: Option<std::time::Instant>,
    /// the IF switch and group names Settings > Hotkeys was last sent
    hotkey_targets: Vec<String>,
    /// VPN bypass (Settings > VPN bypass): why it cannot run here (None = it can), the physical network cards,
    /// a VM being prepared / removed and what it is doing
    bypass_reason: Option<String>,
    /// which reason (`bypass::Trouble`)
    bypass_code: &'static str,
    /// the first check after startup is done (kept-on VMs start once)
    bypass_checked: bool,
    /// RouteDock's own switch (home page): off = every card refuses all connections
    app_on: bool,
    bypass_adapters: Vec<String>,
    bypass_working: bool,
    bypass_progress: String,
    /// what Hyper-V said when a VM could not be made or started (told in the settings, with what else there is)
    bypass_failed: String,
    /// stops the download of QEMU
    bypass_cancel: Arc<std::sync::atomic::AtomicBool>,
    bypass_getting: bool,
    /// the direct line watchdog's revision last sent to the window
    bypass_health_rev: u64,
    /// the last second's rates, for the status panel
    panel_point: Value,
    fw_busy: bool,
    /// the firewall rules that shut other devices out
    fw: firewall::Firewall,
    /// the About page's engines: [name, program, version] (None while they are being asked)
    engines: Option<Vec<Value>>,
    update: UpdateState,
    /// the settings page's sing-box line (path and version)
    engine_text: String,
    /// latency of outbound blocks: id -> (ok, ms, error, what it depends on)
    latency: HashMap<String, (bool, Option<i64>, String, Value)>,
    latency_busy: std::collections::HashSet<String>,
    /// the running test: (total, done, ok)
    latency_round: Option<(usize, usize, usize)>,
    /// download speed of outbound blocks: id -> (Mbit/s or the reason, what it depends on); one test at a time
    speed: HashMap<String, (Result<routedock_core::speedtest::Speed, String>, Value)>,
    speed_busy: Option<String>,
    /// exit watch: when it measures next, the exits it measures now, and each exit's (answering, failures in a row)
    next_watch: Instant,
    /// traffic over time (usage.json), and the minute it was last saved
    usage: routedock_core::usage::Usage,
    usage_minute: i64,
    /// the subscription for other devices while it is on
    subserve: Option<routedock_core::subserve::Server>,
    webui: Option<routedock_core::webui::Server>,
    /// the dashboard's log, results, certificate and Let's Encrypt state
    web: webdash::WebDash,
    /// switching by network: the network last seen (None = act on the next look), a look under way, the next one
    net_last: Option<routedock_core::netwatch::NetState>,
    net_busy: bool,
    next_net: Instant,
    /// the routines active now (by id; routines.rs), and the minute they were last looked at for their times
    routines_active: HashSet<String>,
    routines_minute: (u32, u32),
    /// the system tells when the networks change (netwatch::watch), and when they were last looked at
    net_watching: bool,
    net_looked: Instant,
    /// the last minute the schedules were checked for (weekday, minute of the day)
    sched_last: (u32, u32),
    watch_pending: std::collections::HashSet<String>,
    health: HashMap<String, (bool, u32)>,
    /// statistics: each card's up / down bytes at the last tick, and the last minute per second of each card
    /// ("" = all of them: up, down) and of each outbound block (up + down)
    stat_last: HashMap<String, (f64, f64)>,
    stat_last_t: Instant,
    stat_hist: HashMap<String, VecDeque<(f64, f64)>>,
    exit_last: HashMap<String, (f64, f64)>,
    exit_hist: HashMap<String, VecDeque<f64>>,
    /// the window that made a card step by step, and the card, until it runs or fails
    wizard: Option<(u64, String)>,
    /// a connection test runs; the times of the sites that answered and how many sites
    conn_running: bool,
    conn_ok: Vec<f64>,
    /// the answered sites' (median ping, jitter), for the summary
    conn_pings: Vec<(f64, f64)>,
    conn_total: usize,
    /// "Save the log to a file" (global setting `log_to_file`)
    file_log: Option<log::FileLog>,
    /// the event log (always on: the cards' and the app's events, a file a day; `log::EventLog`)
    event_log: Option<log::EventLog>,
    /// "Hide addresses in saved logs" (global `log_mask`): made with the log folder's salt when first needed
    masker: Option<log::Masker>,
    /// undo / redo: the graph before each change; the changes one message makes are one step
    undo: Vec<Step>,
    redo: Vec<Step>,
    undo_base: Value,
    /// this message already made a step (further changes join it)
    undo_open: bool,
    /// background changes (a subscription refresh) are not steps
    undo_quiet: bool,
    /// the graph change under way switches the profile: the one it leaves ("" = none), for its undo step
    switched_from: Option<String>,
    /// the app lock (applock.rs)
    lock: applock::LockState,
}

/// one undo (or redo) step
struct Step {
    graph: Value,
    /// the current profile that comes back with the graph ("" = none): only for a step that switched it (None =
    /// an ordinary change: the current profile stays)
    profile: Option<String>,
}

fn entry_json(e: &Entry) -> Value {
    json!({"time": e.time, "level": e.level.tag(), "message": e.message, "name": e.proxy_name, "id": e.proxy_id})
}

/// The client and destination of a connection log line: "who -> host:port …" or "who UDP session ended …"
pub fn conn_of_line(message: &str) -> Option<(String, Option<String>)> {
    if let Some((who, rest)) = message.split_once(" -> ") {
        let target = rest.split_whitespace().next()?.to_string();
        return Some((who.trim().to_string(), Some(target)));
    }
    let (who, _) = message.split_once(" UDP ")?;
    (!who.contains(' ')).then(|| (who.to_string(), None))
}

impl Controller {
    fn app_log(&mut self, level: Level, message: &str) {
        let e = Entry {
            time: log::now_text(),
            level,
            message: log::clean(message),
            proxy_id: String::new(),
            proxy_name: String::new(),
            keys: log::keys_of(level, message),
        };
        self.add_log(e);
    }

    fn add_log(&mut self, e: Entry) {
        if cfg!(debug_assertions) {
            eprintln!(
                "[{}] {:<5} {}{}",
                e.time,
                e.level.tag(),
                if e.proxy_name.is_empty() { String::new() } else { format!("[{}] ", e.proxy_name) },
                e.message
            );
        }
        self.broadcast(&json!({"ev": "log", "entries": [entry_json(&e)]}));
        self.web_log(&e);
        // (the files get the addresses hidden when the user asked; the window always shows them)
        if self.file_log.is_some() || log::is_event(e.level) {
            let dir = self.log_dir();
            let masked = (self.glob["log_mask"] == json!(true))
                .then(|| self.masker.get_or_insert_with(|| log::Masker::for_dir(&dir)).entry(&e));
            let saved = masked.as_ref().unwrap_or(&e);
            if let Some(f) = self.file_log.as_mut() {
                let _ = f.write(&log::format_line(saved));
            }
            if log::is_event(e.level) {
                let _ = self.event_log.get_or_insert_with(|| log::EventLog::open(&dir)).write(saved);
            }
        }
        // a settings change is shown to the user too (Python `notify_hook`)
        if e.level == Level::Setting {
            self.notify_user(&e.message);
        }
        self.logs.push_back(e);
        while self.logs.len() > LOG_KEEP {
            self.logs.pop_front();
        }
    }

    /// A message for the user (Python `on_notify`): in the open window, else in the tray.
    fn notify_user(&mut self, message: &str) {
        if self.has_window() {
            self.broadcast(&json!({"ev": "info", "message": message}));
        } else {
            (self.hooks.notify)(message);
        }
    }

    /// "Save the log to a file" on or off (Python `_apply_file_logging`)
    fn apply_file_logging(&mut self, enabled: bool) {
        if enabled && self.file_log.is_none() {
            let dir = self.log_dir();
            match log::FileLog::open(&dir) {
                Ok(f) => self.file_log = Some(f),
                Err(e) => {
                    let msg = tr("Cannot open the log file: {e}").replace("{e}", &e.to_string());
                    self.app_log(Level::Error, &msg);
                }
            }
        } else if !enabled {
            self.file_log = None;
        }
    }

    /// the graph as undo keeps it (without the PC block's live state)
    fn snapshot(&self) -> Value {
        let mut g = self.graph.clone();
        if let Some(pc) = g.get_mut("pc").and_then(Value::as_object_mut) {
            for k in PC_RUNTIME {
                pc.remove(k);
            }
        }
        Value::Object(g)
    }

    /// After a save (Python `_note_change`): if the graph changed, the state before it becomes an undo step (one
    /// per message, however many changes it makes).
    fn note_change(&mut self) {
        let snap = self.snapshot();
        let mut from = self.switched_from.take();
        // (joining this message's step: the first profile it left is the one its graph belongs to)
        if self.undo_open
            && let Some(last) = self.undo.last_mut()
            && last.profile.is_none()
        {
            last.profile = from.take();
        }
        // (a switch to a profile with the same board is a step too: it changes whose board it is)
        if snap == self.undo_base && from.is_none() {
            return;
        }
        // the save while loading (an older file sealed again, a new file): the starting point, not a step
        if self.undo_base.is_null() {
            self.undo_base = snap;
            return;
        }
        if !self.undo_quiet && !self.undo_open {
            let before = std::mem::replace(&mut self.undo_base, Value::Null);
            self.undo.push(Step { graph: before, profile: from });
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
            self.redo.clear();
            self.undo_open = true;
        }
        self.undo_base = snap;
        self.send_undo_state();
    }

    fn send_undo_state(&mut self) {
        let msg = json!({"ev": "undo", "undo": !self.undo.is_empty(), "redo": !self.redo.is_empty()});
        self.broadcast(&msg);
    }

    /// Undo (or redo) one step (Python `_step`). A step that switched the profile brings back which one the board
    /// is too: else the next switch would save this board over the other profile's.
    fn undo_step(&mut self, redo: bool) {
        if !self.can_save {
            return;
        }
        let popped = if redo { self.redo.pop() } else { self.undo.pop() };
        let Some(step) = popped else { return };
        let current = self.current_profile();
        let now = Step { graph: self.snapshot(), profile: step.profile.is_some().then(|| current.clone()) };
        if redo {
            self.undo.push(now);
        } else {
            self.redo.push(now);
        }
        let mut g = graph::validate(&step.graph);
        let live: Vec<(String, Value)> = self
            .graph
            .get("pc")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(k, _)| PC_RUNTIME.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if let Some(pc) = g.get_mut("pc").and_then(Value::as_object_mut) {
            pc.extend(live);
        }
        self.graph = g;
        let mut switched = false;
        if let Some(mut name) = step.profile {
            use routedock_core::profiles;
            // (its file is gone: a board without a profile)
            if !name.is_empty() && profiles::load(&profiles::dir_of(&self.config_path), &name).is_none() {
                name.clear();
            }
            switched = name != current;
            self.glob.insert("profile".into(), json!(name));
            *self.shared_glob.locked() = self.glob.clone();
        }
        self.undo_quiet = true;
        self.graph_changed();
        self.undo_quiet = false;
        self.undo_base = self.snapshot();
        if switched {
            self.send_profiles();
        }
        self.app_log(Level::Setting, &tr(if redo { "Redone" } else { "Undone" }));
        self.send_undo_state();
    }

    /// The settings page: the values to show, the choices and what the app found (Python `SettingsInterface.load`)
    fn settings_json(&self) -> Value {
        let g = &self.glob;
        let index = |list: &[&str], v: &Value| list.iter().position(|x| Some(*x) == v.as_str()).unwrap_or(0);
        let codes: Vec<&str> = routedock_core::i18n::LANGUAGES.iter().map(|(c, _)| *c).collect();
        let scale = config::UI_SCALES.iter().position(|x| Some(*x) == g["ui_scale"].as_i64()).unwrap_or(1);
        let domains: Vec<&str> =
            g["allowed_domains"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let mut out = json!({
            "values": {
                "allowed_domains": domains.join(", "), "block_private": g["block_private"], "timeout": g["timeout"],
                "log_connections": g["log_connections"], "log_close": g["log_close"],
                "dns_server": config::dns_list_text(g["dns_server"].as_str().unwrap_or(""), &g["dns_extra"]),
                "dns_via_outbound": g["dns_via_outbound"], "watch_exits": g["watch_exits"], "watch_minutes": g["watch_minutes"],
                "sub_serve": g["sub_serve"], "sub_serve_port": g["sub_serve_port"], "sub_serve_url": self.subserve_url(),
                "web_ui": g["web_ui"], "web_ui_port": g["web_ui_port"], "web_ui_host": g["web_ui_host"], "web_ui_port_auto": g["web_ui_port_auto"], "web_ui_url": self.webui_url(),
                "canvas_minimap": g["canvas_minimap"],
                "routines": serde_json::to_value(routedock_core::routines::load(g)).unwrap_or_default(),
                "routines_active": self.routines_active.iter().collect::<Vec<_>>(),
                "routines_problems": routedock_core::routines::problems(&routedock_core::routines::load(g)),
                "routine_targets": self.routine_targets(),
                "network_now": self.net_last.as_ref().map(|n| n.label()).unwrap_or_default(),
                "network_name": self.net_last.as_ref().map(|n| n.name()).unwrap_or_default(),
                "network_ip": self.net_last.as_ref().map(|n| n.ip()).unwrap_or_default(),
                "network_gateway": self.net_last.as_ref().map(|n| n.gateway()).unwrap_or_default(),
                "network_links": serde_json::to_value(self.net_last.as_ref().map(|n| n.links.clone()).unwrap_or_default()).unwrap_or_default(),
                "log_to_file": g["log_to_file"], "log_mask": g["log_mask"],
                "language": index(&codes, &g["language"]), "tech_terms": g["tech_terms"], "theme": index(&config::THEMES, &g["theme"]), "ui_scale": scale,
                "theme_color": g["theme_color"],
                "log_font_size": g["log_font_size"], "close_exits": g["close_exits"], "flow_fins": g["flow_fins"], "singbox_latest": g["singbox_latest"],
                "run_as_admin": g["run_as_admin"], "check_updates": g["check_updates"],
                "log_dir": g["log_dir"], "log_backup": g["log_backup"], "log_backup_dir": g["log_backup_dir"],
                "log_backup_keep": g["log_backup_keep"], "log_backup_unit": index(&config::BACKUP_UNITS, &g["log_backup_unit"]),
                "log_backup_prune": g["log_backup_prune"],
                "settings_backup": g["settings_backup"], "settings_backup_dir": g["settings_backup_dir"],
                "settings_backup_every": index(&config::BACKUP_EVERY, &g["settings_backup_every"]),
                "settings_backup_keep": g["settings_backup_keep"], "settings_backup_unit": index(&config::BACKUP_UNITS, &g["settings_backup_unit"]),
                "settings_backup_prune": g["settings_backup_prune"], "settings_backup_plain": g["settings_backup_plain"],
                "text_size": config::TEXT_SIZES.iter().position(|x| Some(*x) == g["text_size"].as_i64()).unwrap_or(1),
                "ui_font": g["ui_font"], "mono_font": g["mono_font"],
            },
            "languages": routedock_core::i18n::LANGUAGES.iter().map(|(_, n)| *n).collect::<Vec<_>>(),
            "themes": [tr("System"), tr("Light"), tr("Dark")],
            "text_sizes": config::TEXT_SIZES.iter().map(|s| format!("{s}%") + &if *s == 115 { tr(" (default)") } else { String::new() }).collect::<Vec<_>>(),
            "scales": config::UI_SCALES.iter().map(|s| format!("{s}%") + &if *s == 100 { tr(" (default)") } else { String::new() }).collect::<Vec<_>>(),
            "engine": self.engine_text,
            "windows": routedock_core::platform::supported(),
            "startup_supported": routedock_core::platform::startup_supported(),
            "startup": {"registered": routedock_core::platform::startup_state().0, "hidden": routedock_core::platform::startup_state().1},
            "firewall": self.firewall,
            "firewall_shut": self.firewall_json(),
            "log_dir": self.log_dir().display().to_string(),
            "data_dir": self.data_dir().display().to_string(),
            "default_log_dir": self.data_dir().join("logs").display().to_string(),
            "default_log_backup_dir": self.data_dir().join("backups").join("logs").display().to_string(),
            "default_settings_backup_dir": self.data_dir().join("backups").join("settings").display().to_string(),
            "log_backup_last": self.glob["log_backup_last"],
            "settings_backup_last": match self.glob["settings_backup_last"].as_i64().unwrap_or(0) {
                0 => String::new(),
                t => log::local_minute(t),
            },
            "backup_busy": self.backup_busy,
            "log_files": self.log_files_json(),
            "bypass": self.bypass_json(),
            "app_on": self.app_on,
            "hotkeys": self.hotkeys_json(),
        });
        if let Some(v) = out["values"].as_object_mut() {
            v.extend(self.web_settings_values());
        }
        out
    }

    /// What a routine's actions can pick: the cards and the hand-picked groups (with their members), by id
    fn routine_targets(&self) -> Value {
        let q = self.quick.locked().clone();
        json!({
            "cards": self.proxies.iter().map(|p| json!({"id": p["id"], "name": p["name"]})).collect::<Vec<_>>(),
            "groups": q.groups.iter().map(|(id, n, ms, _)| json!({"id": id, "name": n,
                "members": ms.iter().map(|(i, m)| json!({"id": i, "name": m})).collect::<Vec<_>>()})).collect::<Vec<_>>(),
        })
    }

    /// Settings > System > Hotkeys: the keys, the IF switches and groups they can act on, what failed
    fn hotkeys_json(&self) -> Value {
        let q = self.quick.locked().clone();
        let g = &self.glob;
        let switches: Vec<(String, String)> = q.switches.iter().map(|(i, n, _)| (i.clone(), n.clone())).collect();
        let groups: Vec<(String, String)> = q.groups.iter().map(|(i, n, _, _)| (i.clone(), n.clone())).collect();
        let at = |list: &[(String, String)], k: &str| {
            list.iter().position(|(i, _)| Some(i.as_str()) == g[k].as_str()).map_or(0, |p| p as i64)
        };
        json!({
            "app": g["hotkey_app"], "switch": g["hotkey_switch"], "group": g["hotkey_group"],
            "switches": switches.iter().map(|(_, n)| n).collect::<Vec<_>>(),
            "groups": groups.iter().map(|(_, n)| n).collect::<Vec<_>>(),
            "switch_index": at(&switches, "hotkey_switch_id"), "group_index": at(&groups, "hotkey_group_id"),
            "error": self.hotkey_error,
        })
    }

    /// Settings > Hotkeys changed: {"which": "app" | "switch" | "group", "key"} or {"which": "switch_id" |
    /// "group_id", "index"}; saved at once and registered again by the tray
    fn hotkey_set(&mut self, v: &Value) {
        let which = v["which"].as_str().unwrap_or("");
        let q = self.quick.locked().clone();
        let (k, val) = match which {
            "app" | "switch" | "group" => (format!("hotkey_{which}"), json!(v["key"].as_str().unwrap_or(""))),
            "switch_id" => {
                let i = v["index"].as_u64().unwrap_or(0) as usize;
                ("hotkey_switch_id".into(), json!(q.switches.get(i).map(|s| s.0.clone()).unwrap_or_default()))
            }
            "group_id" => {
                let i = v["index"].as_u64().unwrap_or(0) as usize;
                ("hotkey_group_id".into(), json!(q.groups.get(i).map(|s| s.0.clone()).unwrap_or_default()))
            }
            _ => return,
        };
        // (a key used twice would only register once)
        if which == "app" || which == "switch" || which == "group" {
            let key = val.as_str().unwrap_or("").to_string();
            for other in ["hotkey_app", "hotkey_switch", "hotkey_group"] {
                if other != k
                    && !key.is_empty()
                    && self.glob[other].as_str().is_some_and(|o| o.eq_ignore_ascii_case(&key))
                {
                    self.glob.insert(other.into(), json!(""));
                }
            }
        }
        self.glob.insert(k, val);
        // (an IF or group not picked yet: the first one)
        if self.glob["hotkey_switch_id"] == json!("") && !self.glob["hotkey_switch"].as_str().unwrap_or("").is_empty() {
            self.glob
                .insert("hotkey_switch_id".into(), json!(q.switches.first().map(|s| s.0.clone()).unwrap_or_default()));
        }
        if self.glob["hotkey_group_id"] == json!("") && !self.glob["hotkey_group"].as_str().unwrap_or("").is_empty() {
            self.glob
                .insert("hotkey_group_id".into(), json!(q.groups.first().map(|s| s.0.clone()).unwrap_or_default()));
        }
        *self.shared_glob.locked() = self.glob.clone();
        self.save();
        (self.hooks.hotkeys)();
        self.send_settings();
    }

    /// a global hotkey was pressed: "app" (RouteDock's switch), "switch" (the chosen IF), "group" (next member)
    fn hotkey_pressed(&mut self, action: &str) {
        let q = self.quick.locked().clone();
        let text = match action {
            "app" => {
                let on = !self.app_on;
                self.home_power(on);
                tr(if on { "RouteDock switched on" } else { "RouteDock switched off: every connection is refused" })
            }
            "switch" => {
                // (the one chosen, else the first: what Settings shows)
                let chosen = self.glob["hotkey_switch_id"].as_str().unwrap_or("");
                let Some((id, name, on)) = q.switches.iter().find(|s| s.0 == chosen).or(q.switches.first()) else {
                    return;
                };
                let id = id.clone();
                self.platform_command(&json!({"cmd": "set_switch", "id": id, "on": !on}));
                tr("Switch '{name}' turned {state}")
                    .replace("{name}", name)
                    .replace("{state}", &tr(if !on { "on" } else { "off" }))
            }
            "group" => {
                let chosen = self.glob["hotkey_group_id"].as_str().unwrap_or("");
                let Some((id, name, members, cur)) = q.groups.iter().find(|g| g.0 == chosen).or(q.groups.first())
                else {
                    return;
                };
                let id = id.clone();
                if members.is_empty() {
                    return;
                }
                let at = members.iter().position(|(m, _)| m == cur).map_or(0, |i| (i + 1) % members.len());
                let (mid, mname) = &members[at];
                self.platform_command(&json!({"cmd": "select_member", "group": id, "member": mid}));
                tr("Group '{group}' now uses '{name}'").replace("{group}", name).replace("{name}", mname)
            }
            _ => return,
        };
        (self.hooks.notify)(&text);
    }

    /// Settings > Direct line: the VMs the user made, the choices and what is going on
    fn bypass_json(&self) -> Value {
        use routedock_core::bypass;
        let store = bypass::Store::load();
        // (the hub is busy while a VM starts: the counts are left out then)
        let hub = bypass::hub::hub().try_lock().ok();
        let engine = bypass::likely();
        let items: Vec<Value> = store
            .instances
            .iter()
            .map(|i| {
                json!({
                    "name": i.name, "label": bypass::label(&i.name), "adapter": i.adapter,
                    "memory_mb": i.memory_mb, "ip_mode": i.ip_mode, "address": i.address, "gateway": i.gateway,
                    "dns": i.dns, "ready": i.ready(engine), "enabled": i.enabled,
                    "engine": hub.as_ref().and_then(|h| h.engine_of(&i.name)).map_or("", |e| e.key()),
                    "in_use": hub.as_ref().map_or(0, |h| h.in_use(&i.name)),
                    "running": hub.as_ref().is_some_and(|h| h.running(&i.name)),
                    "auto_recover": i.auto_recover, "max_mbps": i.max_mbps,
                    "health": bypass::health::to_json(&i.name),
                })
            })
            .collect();
        json!({
            "available": self.bypass_reason.is_none(),
            "reason": self.bypass_reason.clone().unwrap_or_default(),
            "code": self.bypass_code,
            "adapters": self.bypass_adapters,
            "memories": BYPASS_MEMORY,
            "bandwidths": bypass::BANDWIDTH_MBPS,
            "keep_running": store.keep_running,
            "working": self.bypass_working,
            "progress": self.bypass_progress,
            "items": items,
            "mode": store.mode.key(),
            "engine": engine.key(),
            "failed": self.bypass_failed,
            "fallback": store.fallback,
            "qemu": self.qemu_json(),
        })
    }

    /// QEMU for the direct line on this PC (null where there is none)
    fn qemu_json(&self) -> Value {
        #[cfg(windows)]
        {
            use routedock_core::bypass::{hub, npcap};
            json!({"files": hub::qemu_state(), "npcap": npcap::installed(), "page": npcap::PAGE,
                "getting": self.bypass_getting})
        }
        #[cfg(not(windows))]
        Value::Null
    }

    /// whether Hyper-V is there and the physical network cards, asked in the background
    fn refresh_bypass(&mut self) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let trouble = routedock_core::bypass::check().err();
            let adapters = routedock_core::bypass::physical_adapters();
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                let first = !c.bypass_checked;
                c.bypass_checked = true;
                let ok = trouble.is_none();
                c.bypass_code = trouble.as_ref().map_or("", |t| t.code);
                c.bypass_reason = trouble.map(|t| t.text);
                c.bypass_adapters = adapters;
                c.send_settings();
                if first && ok {
                    c.start_kept_vms();
                }
            })));
        });
    }

    /// At startup, with "Keep the VMs running" on: the VMs that are switched on start (they would otherwise wait
    /// for a card; off, no administrator prompt comes at startup)
    fn start_kept_vms(&mut self) {
        use routedock_core::bypass;
        let store = bypass::Store::load();
        if !store.keep_running {
            return;
        }
        let names: Vec<String> =
            store.instances.iter().filter(|i| i.enabled && i.ready(bypass::likely())).map(|i| i.name.clone()).collect();
        if names.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for n in names {
                let r = bypass::hub::hub().locked().hold(&n);
                let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                    if let Err(e) = r {
                        c.app_log(Level::Error, &format!("{}: {e}", bypass::label(&n)));
                    }
                    c.send_settings();
                })));
            }
        });
    }

    /// Hyper-V could not make or start a VM: kept for the settings, which say what else there is.
    fn hyper_v_failed(&mut self, e: String) {
        if routedock_core::platform::supported() && routedock_core::bypass::likely().key() == "hyper-v" {
            self.bypass_failed = e;
        }
    }

    /// Something for the direct line done apart from this thread (`bypass_working` is set); what goes wrong is told.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn bypass_work(&self, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = work();
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                c.bypass_working = false;
                c.bypass_getting = false;
                c.bypass_progress = String::new();
                if let Err(e) = r {
                    c.app_log(Level::Error, &format!("{}: {e}", tr("Direct line")));
                    c.broadcast(&json!({"ev": "error", "message": e}));
                }
                c.refresh_bypass();
                c.send_settings();
            })));
        });
    }

    /// Settings > VPN bypass actions
    fn bypass_command(&mut self, v: &Value) {
        use routedock_core::bypass::{self, Consent, Instance, Store};
        let name = v["name"].as_str().unwrap_or("").to_string();
        if !name.is_empty() && !bypass::valid_name(&name) {
            self.broadcast(&json!({"ev": "error", "message": tr("A name: up to 24 letters, digits, spaces, - or _")}));
            return;
        }
        let mut store = Store::load();
        let first_adapter = self.bypass_adapters.first().cloned().unwrap_or_default();
        let mut inst = store.get(&name).cloned().unwrap_or_else(|| Instance::new(&name, &first_adapter));
        let cmd = v["cmd"].as_str().unwrap_or("");
        let error = |c: &mut Controller, m: String| c.broadcast(&json!({"ev": "error", "message": m}));
        match cmd {
            "bypass_refresh" => {
                self.refresh_bypass();
                return;
            }
            // the VM's own switch: on = started now and usable; off = its cards stop, then the VM
            "bypass_enable" => {
                let on = v["on"] == json!(true);
                if self.bypass_working || store.get(&name).is_none() {
                    return;
                }
                inst.enabled = on;
                store.put(inst.clone());
                if let Err(e) = store.save() {
                    return error(self, format!("{}: {e}", tr("Save failed")));
                }
                let label = bypass::label(&name);
                let users: Vec<String> = self
                    .proxies
                    .iter()
                    .filter(|p| bypass::instances_in(p).contains(&name))
                    .filter_map(|p| p["id"].as_str().map(String::from))
                    .filter(|id| matches!(self.manager.state(id), State::Running | State::Starting))
                    .collect();
                if !on {
                    for id in &users {
                        self.restart_at.remove(id);
                        if self.proxy(id).is_some_and(|p| p["auto_restart"] == json!(true)) {
                            self.waiting_vm.entry(name.clone()).or_default().insert(id.clone());
                        }
                    }
                }
                self.bypass_working = true;
                self.bypass_progress =
                    tr(if on { "Starting the VM \"{name}\"..." } else { "Stopping the VM \"{name}\"..." })
                        .replace("{name}", &label);
                self.send_settings();
                let remote = self.manager.remote();
                let tx = self.tx.clone();
                let label2 = label.clone();
                std::thread::spawn(move || {
                    let r = if on {
                        bypass::hub::hub().locked().hold(&name)
                    } else {
                        let why = tr("its direct line VM \"{name}\" was switched off").replace("{name}", &label2);
                        for id in &users {
                            let _ = remote.stop_because(id, &why).recv();
                        }
                        bypass::hub::hub().locked().force_stop(&name);
                        Ok(())
                    };
                    let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                        c.bypass_working = false;
                        c.bypass_progress = String::new();
                        match r {
                            Ok(()) => {
                                let m = tr(if on {
                                    "Direct line VM \"{name}\" switched on"
                                } else {
                                    "Direct line VM \"{name}\" switched off"
                                })
                                .replace("{name}", &label);
                                c.app_log(Level::Setting, &m);
                                if !on && !users.is_empty() {
                                    let m =
                                        tr("Stopped {n} cards that use it").replace("{n}", &users.len().to_string());
                                    c.app_log(Level::Setting, &m);
                                }
                            }
                            Err(e) => {
                                c.app_log(Level::Error, &format!("{label}: {e}"));
                                c.broadcast(&json!({"ev": "error", "message": e}));
                                c.hyper_v_failed(e);
                            }
                        }
                        c.send_settings();
                    })));
                });
                return;
            }
            "bypass_keep" => {
                store.keep_running = v["on"] == json!(true);
            }
            "bypass_auto" => {
                if store.get(&name).is_none() {
                    return;
                }
                inst.auto_recover = v["on"] == json!(true);
                store.put(inst);
            }
            // the speed limit (Windows): saved, and put on a running VM at once (one not running gets it at its start)
            "bypass_bandwidth" => {
                if store.get(&name).is_none() || !routedock_core::platform::supported() {
                    return;
                }
                let mbps = v["mbps"].as_u64().unwrap_or(0).min(bypass::MAX_MBPS as u64) as u32;
                inst.max_mbps = mbps;
                store.put(inst);
                if let Err(e) = store.save() {
                    return error(self, format!("{}: {e}", tr("Save failed")));
                }
                let label = bypass::label(&name);
                let what = if mbps == 0 { tr("no limit") } else { format!("{mbps} Mbps") };
                self.app_log(
                    Level::Setting,
                    &tr("Direct line \"{name}\": speed limit {value}")
                        .replace("{name}", &label)
                        .replace("{value}", &what),
                );
                self.send_settings();
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let r = bypass::hub::hub().locked().bandwidth(&name, mbps);
                    if let Err(e) = r {
                        let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                            c.app_log(Level::Error, &format!("{label}: {e}"));
                            c.broadcast(&json!({"ev": "error", "message": e}));
                        })));
                    }
                });
                return;
            }
            // "Check now": the watchdog looks at it at once (the window shows what it finds)
            "bypass_check" => {
                bypass::health::check_now(&name);
                return;
            }
            "bypass_add" => {
                if name.is_empty() {
                    return error(self, tr("A name: up to 24 letters, digits, spaces, - or _"));
                }
                if store.get(&name).is_some() {
                    return error(self, tr("That name is already used"));
                }
                store.put(inst);
            }
            "bypass_set" => {
                if self.bypass_working || bypass::hub::hub().try_lock().map_or(true, |h| h.in_use(&name) > 0) {
                    return error(self, tr("Stop the cards that use this direct line first"));
                }
                if let Some(a) = v["adapter"].as_str() {
                    inst.adapter = a.to_string();
                }
                if let Some(m) = v["memory_mb"].as_u64() {
                    inst.memory_mb = bypass::clamp_memory(m as u32);
                }
                if let Some(mode) = v["ip_mode"].as_str() {
                    let text = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
                    if mode == "static" {
                        let probe = json!({"op": "net", "mode": "static", "address": text("address"),
                            "gateway": text("gateway"), "dns": text("dns").split([',', ' ']).filter(|d| !d.is_empty()).collect::<Vec<_>>()});
                        if let Err(e) = check_static(&probe) {
                            return error(self, e);
                        }
                        inst.address = text("address");
                        inst.gateway = text("gateway");
                        inst.dns = text("dns");
                    }
                    inst.ip_mode = if mode == "static" { "static".into() } else { "dhcp".into() };
                }
                store.put(inst);
            }
            "bypass_prepare" => {
                if self.bypass_working {
                    return;
                }
                if store.get(&name).is_none() {
                    return error(self, tr("Add the VM first"));
                }
                if v["consent"] == json!(true) {
                    inst.consent = Some(Consent { time: unix_now(), adapter: inst.adapter.clone() });
                    let msg = tr("Direct line: consent given for \"{name}\" on {adapter}")
                        .replace("{name}", &bypass::label(&name))
                        .replace("{adapter}", &inst.adapter);
                    self.app_log(Level::Setting, &msg);
                }
                if !inst.consented() {
                    // the window asks first (the warning with its check box)
                    self.broadcast(&json!({"ev": "bypass_consent", "name": name, "adapter": inst.adapter,
                        "memory_mb": inst.memory_mb, "engine": bypass::likely().key()}));
                    return;
                }
                store.put(inst.clone());
                if let Err(e) = store.save() {
                    return error(self, format!("{}: {e}", tr("Save failed")));
                }
                self.bypass_working = true;
                self.bypass_progress = tr("Preparing...");
                self.send_settings();
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let ptx = tx.clone();
                    let progress = move |m: &str| {
                        let m = m.to_string();
                        let _ = ptx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                            c.bypass_progress = m;
                            c.send_settings();
                        })));
                    };
                    let r = bypass::hub::hub().locked().prepare(&inst, &progress);
                    let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                        c.bypass_working = false;
                        c.bypass_progress = String::new();
                        c.bypass_failed = String::new();
                        let label = bypass::label(&inst.name);
                        match r {
                            Ok(_) => c.app_log(
                                Level::Setting,
                                &tr("Direct line \"{name}\" is ready").replace("{name}", &label),
                            ),
                            Err(e) => {
                                let m = tr("Direct line \"{name}\" could not be prepared: {e}")
                                    .replace("{name}", &label)
                                    .replace("{e}", &e);
                                c.app_log(Level::Error, &m);
                                c.broadcast(&json!({"ev": "error", "message": m}));
                                c.hyper_v_failed(e);
                            }
                        }
                        // (what runs the VMs may be another now)
                        c.refresh_bypass();
                        c.send_settings();
                    })));
                });
                return;
            }
            "bypass_mode" => {
                let mode = bypass::Mode::of(v["mode"].as_str().unwrap_or(""));
                if self.bypass_working || mode == store.mode || !routedock_core::platform::supported() {
                    return;
                }
                self.bypass_working = true;
                self.bypass_progress = tr("Changing over...");
                self.bypass_failed = String::new();
                self.send_settings();
                self.bypass_work(move || bypass::hub::hub().locked().set_mode(mode));
                return;
            }
            #[cfg(windows)]
            "bypass_qemu_get" => {
                if self.bypass_working {
                    return;
                }
                self.bypass_working = true;
                self.bypass_getting = true;
                self.bypass_progress = tr("Downloading QEMU...");
                self.bypass_cancel.store(false, std::sync::atomic::Ordering::SeqCst);
                self.send_settings();
                let (cancel, tx) = (self.bypass_cancel.clone(), self.tx.clone());
                self.bypass_work(move || {
                    let say = |m: String| {
                        let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                            c.bypass_progress = m;
                            c.send_settings();
                        })));
                    };
                    let files = bypass::hub::get_qemu(
                        &|pct| say(tr("Downloading QEMU... {pct}%").replace("{pct}", &pct.to_string())),
                        &|| cancel.load(std::sync::atomic::Ordering::SeqCst),
                    );
                    let files = match files {
                        Ok(f) => f,
                        Err(routedock_core::update::FetchError::Cancelled) => return Ok(()),
                        Err(routedock_core::update::FetchError::Failed(e)) => {
                            return Err(tr("QEMU could not be downloaded: {e}").replace("{e}", &e));
                        }
                    };
                    say(tr("Unpacking QEMU..."));
                    bypass::hub::hub().locked().install_qemu(&files)
                });
                return;
            }
            "bypass_qemu_cancel" => {
                self.bypass_cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                return;
            }
            #[cfg(windows)]
            "bypass_qemu_remove" => {
                if self.bypass_working {
                    return;
                }
                self.bypass_working = true;
                self.bypass_progress = tr("Deleting QEMU...");
                self.send_settings();
                self.bypass_work(|| bypass::hub::hub().locked().remove_qemu());
                return;
            }
            "bypass_remove" => {
                if self.bypass_working {
                    return;
                }
                let made = inst.made;
                store.remove(&name);
                if let Err(e) = store.save() {
                    return error(self, format!("{}: {e}", tr("Save failed")));
                }
                if inst.consent.is_some() {
                    self.bypass_working = true;
                    self.bypass_progress = tr("Removing the VM...");
                    let tx = self.tx.clone();
                    std::thread::spawn(move || {
                        let r = bypass::hub::hub().locked().remove(&name, made);
                        let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                            c.bypass_working = false;
                            c.bypass_progress = String::new();
                            if let Err(e) = r {
                                c.app_log(Level::Error, &format!("{}: {e}", tr("Direct line")));
                            }
                            c.send_settings();
                        })));
                    });
                }
                self.send_settings();
                return;
            }
            _ => return,
        }
        if let Err(e) = store.save() {
            return error(self, format!("{}: {e}", tr("Save failed")));
        }
        self.send_settings();
    }

    /// the folder RouteDock keeps its files in (config.json's)
    fn data_dir(&self) -> PathBuf {
        self.config_path.parent().map(Path::to_path_buf).unwrap_or_else(routedock_core::paths::app_dir)
    }

    /// the log folder: the one chosen in the settings, else `logs` next to config.json
    fn log_dir(&self) -> PathBuf {
        match self.glob["log_dir"].as_str().map(str::trim).filter(|d| !d.is_empty()) {
            Some(d) => PathBuf::from(d),
            None => self.data_dir().join("logs"),
        }
    }

    /// where the log backups go (`backups/logs` in the data folder unless chosen)
    fn log_backup_dir(&self) -> PathBuf {
        match self.glob["log_backup_dir"].as_str().map(str::trim).filter(|d| !d.is_empty()) {
            Some(d) => PathBuf::from(d),
            None => self.data_dir().join("backups").join("logs"),
        }
    }

    /// where the settings backups go (`backups/settings` in the data folder unless chosen)
    fn settings_backup_dir(&self) -> PathBuf {
        match self.glob["settings_backup_dir"].as_str().map(str::trim).filter(|d| !d.is_empty()) {
            Some(d) => PathBuf::from(d),
            None => self.data_dir().join("backups").join("settings"),
        }
    }

    /// The backups that are due (or `force`d: "Back up now"), on a thread of their own: the logs of each day not
    /// packed yet (up to yesterday), the settings when their interval passed and they changed; then the backups
    /// older than the kept period go when the user asked for that.
    fn run_backups(&mut self, logs: bool, settings: bool, force: bool) {
        if self.backup_busy {
            return;
        }
        use routedock_core::archive;
        let today: String = log::now_text().chars().take(10).collect();
        let g = &self.glob;
        let unit = |k: &str| archive::Unit::from_str(g[k].as_str().unwrap_or("")).unwrap_or(archive::Unit::Month);
        let keep = |k: &str| g[k].as_u64().unwrap_or(0) as u32;
        let log_job = (logs && (force || g["log_backup"] == json!(true))).then(|| {
            (
                self.log_dir(),
                self.log_backup_dir(),
                g["log_backup_prune"] == json!(true),
                keep("log_backup_keep"),
                unit("log_backup_unit"),
            )
        });
        let every = match g["settings_backup_every"].as_str() {
            Some("day") => 86_400,
            Some("month") => 30 * 86_400,
            _ => 7 * 86_400,
        };
        let last = g["settings_backup_last"].as_i64().unwrap_or(0);
        let settings_due =
            settings && (force || (g["settings_backup"] == json!(true) && unix_now() - last >= every - 600));
        let settings_job = if settings_due {
            let mut graph = self.graph.clone();
            if let Some(pc) = graph.get_mut("pc").and_then(Value::as_object_mut) {
                for k in PC_RUNTIME {
                    pc.remove(k);
                }
            }
            // (sealed: the settings file's own form, whose passwords only this user on this PC can open)
            let mut glob = self.glob.clone();
            glob.insert("settings_backup_last".into(), json!(0));
            // (never plain while the app lock is on: sealed with its data key, like the settings file)
            let text = if g["settings_backup_plain"] == json!(true) && !self.lock.enabled {
                Ok(config::backup_text(&glob, &graph))
            } else {
                config::save_text(&glob, &graph).map_err(|e| format!("{e:?}"))
            };
            Some((
                text,
                self.settings_backup_dir(),
                g["settings_backup_prune"] == json!(true),
                keep("settings_backup_keep"),
                unit("settings_backup_unit"),
                force,
            ))
        } else {
            None
        };
        if log_job.is_none() && settings_job.is_none() {
            return;
        }
        self.backup_busy = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let mut lines: Vec<(Level, String)> = vec![];
            let mut packed_day: Option<String> = None;
            if let Some((log_dir, out, prune, keep, unit)) = log_job {
                // (the full log's files changed since the newest backup go with the first day packed)
                let mut since = newest_mtime(&out, "logs-", ".tar.xz");
                let mut days = archive::unpacked_days(&log_dir, &out, &today);
                if force && days.is_empty() {
                    days.push(today.clone());
                }
                for day in days {
                    match archive::pack_logs(&log_dir, &day, since, &out) {
                        Ok(Some(path)) => {
                            since = unix_now();
                            packed_day = Some(day);
                            lines.push((
                                Level::Info,
                                tr("Logs backed up to {path}").replace("{path}", &path.display().to_string()),
                            ));
                        }
                        Ok(None) => {}
                        Err(e) => lines.push((Level::Warn, tr("Log backup failed: {e}").replace("{e}", &e))),
                    }
                }
                if force && packed_day.is_none() && lines.is_empty() {
                    lines.push((Level::Info, tr("No logs to back up")));
                }
                if prune {
                    let gone = archive::prune(&out, "logs-", ".tar.xz", keep, unit, &today);
                    if !gone.is_empty() {
                        lines.push((
                            Level::Info,
                            tr("Deleted {n} old log backups").replace("{n}", &gone.len().to_string()),
                        ));
                    }
                }
            }
            let mut settings_done = false;
            if let Some((text, out, prune, keep, unit, force)) = settings_job {
                match text {
                    Ok(text) => {
                        let path = out.join(format!("RouteDock-settings-{today}.json"));
                        // (the same as the newest backup: nothing new to keep, unless asked)
                        let same = newest_file(&out, "RouteDock-settings-", ".json")
                            .and_then(|p| std::fs::read_to_string(p).ok())
                            .is_some_and(|t| t == text);
                        if same && !force {
                            settings_done = true;
                        } else {
                            let r = std::fs::create_dir_all(&out).map_err(|e| e.to_string()).and_then(|()| {
                                routedock_core::singbox::process::write_private(&path, &text).map_err(|e| e.to_string())
                            });
                            match r {
                                Ok(()) => {
                                    settings_done = true;
                                    lines.push((
                                        Level::Info,
                                        tr("Settings backed up to {path}")
                                            .replace("{path}", &path.display().to_string()),
                                    ));
                                }
                                Err(e) => {
                                    lines.push((Level::Warn, tr("Settings backup failed: {e}").replace("{e}", &e)))
                                }
                            }
                        }
                    }
                    Err(e) => lines.push((Level::Warn, tr("Settings backup failed: {e}").replace("{e}", &e))),
                }
                if prune {
                    let gone = archive::prune(&out, "RouteDock-settings-", ".json", keep, unit, &today);
                    if !gone.is_empty() {
                        lines.push((
                            Level::Info,
                            tr("Deleted {n} old settings backups").replace("{n}", &gone.len().to_string()),
                        ));
                    }
                }
            }
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                c.backup_busy = false;
                for (level, m) in lines {
                    c.app_log(level, &m);
                }
                let mut changed = false;
                if let Some(day) = packed_day {
                    c.glob.insert("log_backup_last".into(), json!(day));
                    changed = true;
                }
                if settings_done {
                    c.glob.insert("settings_backup_last".into(), json!(unix_now()));
                    changed = true;
                }
                if changed {
                    *c.shared_glob.locked() = c.glob.clone();
                    if let Err(e) = config::save_to(&c.config_path, &c.glob, &c.graph) {
                        c.app_log(Level::Warn, &tr("Failed to save settings: {e}").replace("{e}", &format!("{e:?}")));
                    }
                }
                c.send_settings();
            })));
        });
    }

    /// Settings > Logs: the saved files (count and size, in words)
    fn log_files_json(&self) -> Value {
        let (n, size) = log::saved_size(&self.log_dir());
        let text = if n == 0 {
            tr("No saved log files")
        } else {
            // (one file: its own words, for the languages whose plural differs)
            if n == 1 {
                tr("1 file, {size} (the event log keeps {days} days)")
            } else {
                tr("{n} files, {size} (the event log keeps {days} days)")
            }
            .replace("{n}", &n.to_string())
            .replace("{size}", &log::fmt_size(size as f64))
            .replace("{days}", &log::EVENT_DAYS.to_string())
        };
        json!({"count": n, "bytes": size, "text": text})
    }

    /// "Delete log files": every saved log file goes (the files open again with the next line)
    fn delete_log_files(&mut self) {
        self.file_log = None;
        self.event_log = None;
        let files = log::saved_files(&self.log_dir());
        let (mut n, mut size, mut failed) = (0usize, 0u64, 0usize);
        for f in files {
            let len = std::fs::metadata(&f).map(|m| m.len()).unwrap_or(0);
            if std::fs::remove_file(&f).is_ok() {
                n += 1;
                size += len;
            } else {
                failed += 1;
            }
        }
        let to_file = self.glob["log_to_file"] == json!(true);
        self.apply_file_logging(to_file);
        let mut m = tr("Deleted {n} log files ({size})")
            .replace("{n}", &n.to_string())
            .replace("{size}", &log::fmt_size(size as f64));
        if failed > 0 {
            m += &format!(" - {}", tr("{n} could not be deleted").replace("{n}", &failed.to_string()));
        }
        self.app_log(Level::Setting, &m);
        self.send_settings();
    }

    /// "Apply" on the settings page (Python `SettingsInterface.apply` + `Controller.apply_global`)
    fn save_settings(&mut self, v: &Value) {
        let vals = &v["values"];
        let text = |k: &str| vals[k].as_str().unwrap_or("").to_string();
        let domains: Vec<String> = text("allowed_domains")
            .replace(';', ",")
            .split(',')
            .map(|d| routedock_core::py::strip(d).to_string())
            .filter(|d| !d.is_empty())
            .collect();
        if domains.is_empty() {
            let msg = json!({"ev": "error", "message": format!("{}: {}", tr("Allowed domains"), tr("Enter at least one (* allows all)"))});
            self.broadcast(&msg);
            return;
        }
        // the main DNS server and the extra ones that race it
        let Ok((dns_main, dns_extra)) = config::parse_dns_list(&text("dns_server")) else {
            let msg = json!({"ev": "error", "message": tr("DNS server: use an address like 1.1.1.1, tls://dns.google or https://cloudflare-dns.com/dns-query")});
            self.broadcast(&msg);
            return;
        };
        let web_host = match text("web_ui_host").trim() {
            "" => "0.0.0.0".to_string(),
            h => h.trim_matches(['[', ']']).to_string(),
        };
        // a port set by hand is the dashboard's: a card on it would take it away
        if vals["web_ui"] == json!(true)
            && vals["web_ui_port_auto"] != json!(true)
            && let Some(card) = vals["web_ui_port"].as_u64().and_then(|p| self.card_on_port(p as u16))
        {
            let msg = json!({"ev": "error", "message": tr("Dashboard port: the card '{name}' uses port {port}").replace("{name}", &card).replace("{port}", &vals["web_ui_port"].to_string())});
            self.broadcast(&msg);
            return;
        }
        if web_host.parse::<std::net::IpAddr>().is_err() {
            let msg = json!({"ev": "error", "message": tr("Dashboard listens on: use an IP address of this PC, such as 0.0.0.0 (every network) or 127.0.0.1 (this PC only)")});
            self.broadcast(&msg);
            return;
        }
        if !self.can_save {
            self.broadcast(&json!({"ev": "error", "message": tr("Save failed")}));
            return;
        }
        let pick = |list: &[&str], k: &str| {
            list.get(vals[k].as_u64().unwrap_or(0) as usize).copied().unwrap_or(list[0]).to_string()
        };
        let codes: Vec<&str> = routedock_core::i18n::LANGUAGES.iter().map(|(c, _)| *c).collect();
        let mut g = self.glob.clone();
        if let Err(e) = self.web_settings_save(vals, &mut g) {
            self.broadcast(&json!({"ev": "error", "message": format!("{}: {e}", tr("Web dashboard"))}));
            return;
        }
        for k in [
            "block_private",
            "log_connections",
            "log_close",
            "dns_via_outbound",
            "log_to_file",
            "log_mask",
            "close_exits",
            "flow_fins",
            "tech_terms",
            "singbox_latest",
            "run_as_admin",
            "check_updates",
            "log_backup",
            "log_backup_prune",
            "settings_backup",
            "settings_backup_prune",
            "settings_backup_plain",
            "watch_exits",
            "sub_serve",
            "web_ui",
            "web_ui_port_auto",
        ] {
            g.insert(k.into(), json!(vals[k] == json!(true)));
        }
        // (a secret for the subscription's address the first time it is turned on; kept after that)
        if vals["sub_serve"] == json!(true) && self.glob["sub_serve_secret"].as_str().unwrap_or("").is_empty() {
            g.insert("sub_serve_secret".into(), json!(routedock_core::util::random_hex(12)));
        }
        if vals["web_ui"] == json!(true) && self.glob["web_ui_secret"].as_str().unwrap_or("").is_empty() {
            g.insert("web_ui_secret".into(), json!(routedock_core::util::random_hex(16)));
        }
        for k in ["log_dir", "log_backup_dir", "settings_backup_dir"] {
            g.insert(k.into(), json!(routedock_core::py::strip(vals[k].as_str().unwrap_or(""))));
        }
        g.insert("log_backup_unit".into(), json!(pick(&config::BACKUP_UNITS, "log_backup_unit")));
        g.insert("settings_backup_unit".into(), json!(pick(&config::BACKUP_UNITS, "settings_backup_unit")));
        g.insert("settings_backup_every".into(), json!(pick(&config::BACKUP_EVERY, "settings_backup_every")));
        for k in [
            "timeout",
            "log_font_size",
            "log_backup_keep",
            "settings_backup_keep",
            "watch_minutes",
            "sub_serve_port",
            "web_ui_port",
        ] {
            if let Some(n) = vals[k].as_i64() {
                g.insert(k.into(), json!(n));
            }
        }
        g.insert("allowed_domains".into(), json!(domains));
        g.insert("dns_server".into(), json!(dns_main));
        g.insert("dns_extra".into(), json!(dns_extra));
        g.insert("web_ui_host".into(), json!(web_host));
        g.insert("language".into(), json!(pick(&codes, "language")));
        g.insert("theme".into(), json!(pick(&config::THEMES, "theme")));
        g.insert("theme_color".into(), json!(vals["theme_color"].as_str().unwrap_or("")));
        let size = config::TEXT_SIZES.get(vals["text_size"].as_u64().unwrap_or(1) as usize).copied().unwrap_or(115);
        g.insert("text_size".into(), json!(size));
        for k in ["ui_font", "mono_font"] {
            g.insert(k.into(), json!(routedock_core::py::strip(vals[k].as_str().unwrap_or(""))));
        }
        let scale = config::UI_SCALES.get(vals["ui_scale"].as_u64().unwrap_or(1) as usize).copied().unwrap_or(100);
        g.insert("ui_scale".into(), json!(scale));
        let g = config::validate_global(&Value::Object(g));
        let old = std::mem::replace(&mut self.glob, g);
        *self.shared_glob.locked() = self.glob.clone();
        self.save();
        self.manager.apply_global(&self.glob, &self.proxies);
        // (the watch just turned on: measure now, from what is known so far)
        if self.glob["watch_exits"] == json!(true) && old["watch_exits"] != json!(true) {
            self.health.clear();
            self.next_watch = Instant::now();
        }
        if self.glob["log_dir"] != old["log_dir"] {
            // (the files open again in the new folder with the next line)
            self.file_log = None;
            self.event_log = None;
            self.masker = None;
        }
        let to_file = self.glob["log_to_file"] == json!(true);
        self.apply_file_logging(to_file);
        self.apply_subserve();
        self.apply_webui();
        let mut pending = vec![];
        if self.glob["ui_scale"] != old["ui_scale"] {
            pending.push(tr("App scale"));
        }
        let mut msg = tr("Settings saved");
        if !pending.is_empty() {
            msg += &tr(" (applies after restart: {join})").replace("{join}", &pending.join(", "));
        }
        self.app_log(Level::Setting, &msg);
        if !pending.is_empty() {
            // (Python: a warning bar with "Restart now")
            let text = format!(
                "{}\n{}",
                tr("Restart required"),
                tr("Applies after a restart: {join}").replace("{join}", &pending.join(", "))
            );
            self.broadcast(&json!({"ev": "restart_needed", "message": text}));
        }
        if self.glob["singbox_latest"] == json!(true) && old["singbox_latest"] != json!(true) {
            self.update_latest_singbox();
        }
        if self.glob["singbox_latest"] != old["singbox_latest"] {
            self.engine_text = engine_text(&self.glob);
        }
        if self.glob["language"] != old["language"] || self.glob["tech_terms"] != old["tech_terms"] {
            routedock_core::i18n::apply(
                &json!({"language": self.glob["language"], "tech_terms": self.glob["tech_terms"]}),
            );
            let lang =
                json!({"ev": "language", "language": self.glob["language"], "tech_terms": self.glob["tech_terms"]});
            self.broadcast(&lang);
            self.rebuild();
            self.send_canvas();
            self.app_log(Level::Setting, &tr("Language changed"));
            self.send_conn_sites();
        }
        let settings = json!({"ev": "settings", "settings": self.settings_json()});
        self.broadcast(&settings);
    }

    /// "Use the latest sing-box": check for a newer release in the background (at most once a day)
    fn update_latest_singbox(&mut self) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = routedock_core::singbox::latest::update(false);
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                match result {
                    Ok(routedock_core::singbox::latest::Outcome::Installed(v)) => {
                        let msg = tr("Downloaded sing-box {version}; each card uses it from its next start")
                            .replace("{version}", &v.to_string());
                        c.app_log(Level::Setting, &msg);
                    }
                    Ok(_) => {}
                    Err(e) => {
                        let msg = tr("Could not get the latest sing-box: {error}").replace("{error}", &e);
                        c.app_log(Level::Warn, &msg);
                    }
                }
                c.engine_text = engine_text(&c.glob);
                let settings = json!({"ev": "settings", "settings": c.settings_json()});
                c.broadcast(&settings);
            })));
        });
    }

    /// Measure outbound blocks (the given ones, else every one but Block), 4 at a time (Python `test_latency`).
    /// Exit watch (Settings): every few minutes the exits that cards use are measured quietly; an exit that fails
    /// twice in a row is reported (tray and log), and again when it answers.
    fn watch_exits(&mut self) {
        let running: Vec<&Value> = self
            .proxies
            .iter()
            .filter(|p| matches!(self.manager.state(p["id"].as_str().unwrap_or("")), State::Running))
            .collect();
        if running.is_empty() || self.latency_round.is_some() || !self.watch_pending.is_empty() {
            return;
        }
        let used = routedock_core::probe::exits_in_use(&self.graph, &running);
        let ids: Vec<String> = used.into_iter().filter(|i| !self.latency_busy.contains(i)).collect();
        if ids.is_empty() {
            return;
        }
        self.watch_pending.extend(ids.iter().cloned());
        self.measure(ids);
    }

    /// what one measurement says about an exit's health (watched or not): a change is reported
    fn note_health(&mut self, id: &str, ok: bool, error: &str) {
        if !self.glob["watch_exits"].as_bool().unwrap_or(false) {
            return;
        }
        let (alive, fails) = self.health.get(id).copied().unwrap_or((true, 0));
        let name = self.graph_node_name(id);
        let (now_alive, fails) = if ok { (true, 0) } else { (fails + 1 < 2 && alive, fails + 1) };
        if alive && !now_alive {
            let text = tr("Exit '{name}' stopped answering").replace("{name}", &name);
            let detail = if error.is_empty() { text.clone() } else { format!("{text}: {error}") };
            self.app_log(Level::Warn, &detail);
            (self.hooks.notify)(&text);
        } else if !alive && now_alive {
            let text = tr("Exit '{name}' answers again").replace("{name}", &name);
            self.app_log(Level::Info, &text);
            (self.hooks.notify)(&text);
        }
        self.health.insert(id.to_string(), (now_alive, fails));
    }

    fn test_latency(&mut self, keys: &[String]) {
        let targets = routedock_core::probe::latency_targets(&self.graph);
        let mut ids: Vec<String> = keys
            .iter()
            .map(|k| k.strip_suffix("/out").unwrap_or(k).to_string())
            .filter(|k| targets.contains(k))
            .collect();
        if ids.is_empty() {
            ids = targets;
        }
        ids.retain(|i| !self.latency_busy.contains(i));
        ids.dedup();
        if ids.is_empty() {
            return;
        }
        // (a new latency shows instead of an older speed)
        for id in &ids {
            self.speed.remove(id);
        }
        self.latency_round = Some((ids.len(), 0, 0));
        self.measure(ids);
    }

    /// measure the latency of exits `ids` in the background (badges "…" meanwhile)
    fn measure(&mut self, ids: Vec<String>) {
        let jobs: Vec<(String, Value, Value)> = ids
            .iter()
            .map(|id| {
                (
                    id.clone(),
                    routedock_core::probe::outbound_proxy(&self.graph, id),
                    routedock_core::probe::latency_key(&self.graph, id),
                )
            })
            .collect();
        self.latency_busy.extend(ids.iter().cloned());
        self.send_latency();
        let queue = Arc::new(Mutex::new(jobs));
        for _ in 0..LATENCY_WORKERS.min(ids.len()) {
            let (queue, tx, remote, glob) = (queue.clone(), self.tx.clone(), self.manager.remote(), self.glob.clone());
            std::thread::spawn(move || {
                loop {
                    let Some((id, p, key)) = queue.locked().pop() else { break };
                    let r = routedock_core::probe::check_outbound(&remote, &p, &glob, &format!("__latency_{id}__"));
                    let ok = r.get("ok") == Some(&json!(true));
                    let ms =
                        if ok { r.get("total_ms").and_then(Value::as_f64).map(|m| m.round() as i64) } else { None };
                    let pick = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    let error = if !pick("detail").is_empty() { pick("detail") } else { pick("error") };
                    let _ =
                        tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.on_latency(id, (ok, ms, error, key)))));
                }
            });
        }
    }

    /// The speed test (pings, latency, download, upload) of `target`: "exit:<id>" (an outbound block, through a
    /// temporary card like the latency test) or "card:<id>" (a running card, through a bridge to it). One at a
    /// time; its progress and result go to every window (the network test page's speed tab).
    fn test_speed(&mut self, n: u64, target: String) {
        if self.speed_busy.is_some() {
            self.send_to(n, &json!({"ev": "warn", "message": tr("A speed test is already running")}));
            return;
        }
        use routedock_core::{probe, speedtest};
        const SPEED_ID: &str = "__speed__";
        let port = probe::free_local_port();
        let (card, name, key) = if let Some(id) = target.strip_prefix("exit:") {
            if !probe::latency_targets(&self.graph).contains(&id.to_string()) {
                return;
            }
            let proxy = probe::outbound_proxy(&self.graph, id);
            (
                probe::checker_for(&proxy, &self.glob, SPEED_ID, port),
                self.graph_node_name(id),
                Some(probe::latency_key(&self.graph, id)),
            )
        } else if let Some(id) = target.strip_prefix("card:") {
            let Some(proxy) = self.proxy(id).cloned() else { return };
            if self.manager.state(id) != State::Running {
                self.send_to(n, &json!({"ev": "warn", "message": tr("Start the card first")}));
                return;
            }
            match probe::bridge_as(&proxy, port, SPEED_ID) {
                Ok(bridge) => (bridge, name_of(&proxy), None),
                Err(why) => {
                    self.send_to(n, &json!({"ev": "warn", "message": why}));
                    return;
                }
            }
        } else {
            return;
        };
        self.speed_busy = Some(target.clone());
        self.send_latency();
        self.send_to(n, &json!({"ev": "speed_open"}));
        self.broadcast(&json!({"ev": "speed_start", "target": target, "name": name}));
        self.app_log(Level::Info, &tr("Speed test started: {name}").replace("{name}", &name));
        let (tx, remote, glob) = (self.tx.clone(), self.manager.remote(), self.glob.clone());
        std::thread::spawn(move || {
            let report = |p: speedtest::Progress| {
                let msg = json!({"ev": "speed_progress", "stage": p.stage, "mbps": p.mbps, "secs": p.secs,
                                 "bytes": p.bytes, "ping": p.ping, "jitter": p.jitter, "server": p.server});
                let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.broadcast(&msg))));
            };
            let r = speedtest::speed_through(&remote, &card, &glob, &report);
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.on_speed(target, name, r, key))));
        });
    }

    /// "Check exit IP and DNS" on an outbound block: the address sites see through it and the DNS servers that
    /// look names up for it (bash.ws), shown to the window that asked
    fn check_exit(&mut self, n: u64, id: String) {
        if !routedock_core::probe::latency_targets(&self.graph).contains(&id) {
            return;
        }
        let name = self.graph_node_name(&id);
        self.send_to(n, &json!({"ev": "info", "message": tr("Checking the exit's address and DNS servers…")}));
        let proxy = routedock_core::probe::outbound_proxy(&self.graph, &id);
        let (tx, remote, glob) = (self.tx.clone(), self.manager.remote(), self.glob.clone());
        std::thread::spawn(move || {
            let r = routedock_core::probe::exit_check(&remote, &proxy, &glob, &format!("__exitip_{id}__"));
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                let title = name.clone();
                match r.clone() {
                    Ok(info) => {
                        c.web_result(true, move || format!("{title} · {}\n{}", tr("Exit IP"), exit_info_text(&info)))
                    }
                    Err(e) => c.web_result(false, move || format!("{title} · {}\n{e}", tr("Exit check failed"))),
                }
                let msg = match r {
                    Ok(info) => json!({"ev": "show_text", "title": name, "text": exit_info_text(&info)}),
                    Err(e) => json!({"ev": "warn", "message": format!("{}
{name}: {e}", tr("Exit check failed"))}),
                };
                c.send_to(n, &msg);
            })));
        });
    }

    fn on_speed(
        &mut self,
        target: String,
        name: String,
        r: Result<routedock_core::speedtest::Speed, String>,
        key: Option<Value>,
    ) {
        self.speed_busy = None;
        let msg = match &r {
            Ok(sp) => {
                let text = speed_text(sp);
                self.app_log(Level::Info, &format!("{} · {name}\n{text}", tr("Speed test finished")));
                let (title, sp2) = (name.clone(), sp.clone());
                self.web_result(true, move || format!("{title} · {}\n{}", tr("Speed test"), speed_text(&sp2)));
                json!({"ev": "speed_result", "target": target, "name": name, "ok": true, "result": sp.to_json(), "text": text})
            }
            Err(e) => {
                self.app_log(Level::Fail, &format!("{} · {name}: {e}", tr("Speed test failed")));
                let (title, e2) = (name.clone(), e.clone());
                self.web_result(false, move || format!("{title} · {}\n{e2}", tr("Speed test failed")));
                json!({"ev": "speed_result", "target": target, "name": name, "ok": false, "error": e})
            }
        };
        self.broadcast(&msg);
        if let (Some(id), Some(key)) = (target.strip_prefix("exit:"), key) {
            self.speed.insert(id.to_string(), (r, key));
        }
        self.send_latency();
    }

    fn graph_node_name(&self, id: &str) -> String {
        routedock_core::graph::find(&self.graph, id)
            .and_then(|(_, n)| n["name"].as_str().map(String::from))
            .unwrap_or_default()
    }

    fn on_latency(&mut self, id: String, result: (bool, Option<i64>, String, Value)) {
        self.latency_busy.remove(&id);
        let ok = result.0;
        self.note_health(&id, ok, &result.2);
        let watched = self.watch_pending.remove(&id);
        self.speed.remove(&id);
        self.latency.insert(id, result);
        let mut finished = None;
        if watched {
            // (a quiet measurement: no round, no message)
        } else if let Some((total, done, oks)) = self.latency_round.as_mut() {
            *done += 1;
            *oks += usize::from(ok);
            if *done >= *total {
                finished = Some((*total, *oks));
            }
        }
        if let Some((total, oks)) = finished {
            self.latency_round = None;
            let text = tr("{ok} working, {failed} not responding")
                .replace("{ok}", &oks.to_string())
                .replace("{failed}", &(total - oks).to_string());
            // (Python: a success bar, a warning one when some did not respond)
            let ev = if oks == total { "info" } else { "warn" };
            let msg = json!({"ev": ev, "message": format!("{}
{text}", tr("Latency test finished"))});
            self.broadcast(&msg);
        }
        self.send_latency();
    }

    /// The badges on outbound blocks (Python `update_latency`): "…" while testing, the time (tone 1 fast, 2 slow,
    /// 3 very slow) or "✕" (3) for a block that did not respond; a result shows only while its block is unchanged.
    fn latency_json(&self) -> Value {
        let mut badges = Map::new();
        for n in self.graph.get("outbounds").and_then(Value::as_array).into_iter().flatten() {
            let id = n["id"].as_str().unwrap_or("");
            let key = || routedock_core::probe::latency_key(&self.graph, id);
            // (a speed result shows instead of the latency until the block changes)
            let speed = match self.speed.get(id) {
                Some((Ok(s), k)) if *k == key() => Some((speed_badge(s), 1)),
                Some((Err(_), k)) if *k == key() => Some(("✕".to_string(), 3)),
                _ => None,
            };
            let badge = if self.latency_busy.contains(id)
                || self.speed_busy.as_deref().and_then(|t| t.strip_prefix("exit:")) == Some(id)
            {
                Some(("…".to_string(), 0))
            } else if speed.is_some() {
                speed
            } else {
                match self.latency.get(id) {
                    Some((ok, ms, _, key)) if *key == routedock_core::probe::latency_key(&self.graph, id) => {
                        Some(match (ok, ms) {
                            (true, Some(ms)) => (
                                format!("{ms} ms"),
                                if *ms < 400 {
                                    1
                                } else if *ms < 1000 {
                                    2
                                } else {
                                    3
                                },
                            ),
                            _ => ("✕".to_string(), 3),
                        })
                    }
                    _ => None,
                }
            };
            if let Some((text, tone)) = badge {
                badges.insert(id.into(), json!([text, tone]));
            }
        }
        let progress = match self.latency_round {
            Some((total, done, _)) => tr("Testing… {done}/{total}")
                .replace("{done}", &done.to_string())
                .replace("{total}", &total.to_string()),
            None => String::new(),
        };
        json!({"badges": badges, "progress": progress})
    }

    fn send_latency(&mut self) {
        let msg = json!({"ev": "latency", "latency": self.latency_json()});
        self.broadcast(&msg);
    }

    /// The PC block's state (Python `pc_status`): (off | waiting | applied | error | unsupported, text)
    fn pc_status(&self) -> (&'static str, String) {
        let pc = &self.graph["pc"];
        if !routedock_core::platform::system_proxy_supported() {
            return ("unsupported", tr("This desktop has no system proxy setting RouteDock can change"));
        }
        let Some(p) = pc["inbound"].as_str().and_then(|id| self.proxy(id)) else {
            return ("off", tr("Not connected - the PC uses its own settings"));
        };
        if let Err(e) = routedock_core::platform::system_proxy_server(&p["inbound"]) {
            return ("error", e);
        }
        if pc["applied"] == json!(true) {
            let text = tr("In use: {name} ({server})")
                .replace("{name}", &name_of(p))
                .replace("{server}", pc["server"].as_str().unwrap_or(""));
            return ("applied", text);
        }
        ("waiting", tr("Applied while '{name}' is running").replace("{name}", &name_of(p)))
    }

    /// The system proxy follows the PC block (Python `_sync_pc`): set while its card runs, put back otherwise.
    /// True when it changed (the caller saves).
    fn sync_pc(&mut self) -> bool {
        use routedock_core::platform;
        if !platform::system_proxy_supported() {
            return false;
        }
        let card = self.graph["pc"]["inbound"].as_str().and_then(|id| self.proxy(id)).cloned();
        let server = card
            .filter(|p| self.manager.state(p["id"].as_str().unwrap_or("")) == State::Running)
            .and_then(|p| platform::system_proxy_server(&p["inbound"]).ok());
        let applied = self.graph["pc"]["applied"] == json!(true);
        let result = match server {
            Some(server) => {
                if applied && self.graph["pc"]["server"] == json!(server) {
                    return false;
                }
                let backup = if applied {
                    Ok(self.graph["pc"]["backup"].clone())
                } else {
                    platform::get_system_proxy().map(Value::Object)
                };
                backup.and_then(|b| {
                    platform::set_system_proxy(&platform::proxy_values_for(&server, &b))?;
                    let pc = self.graph.get_mut("pc").unwrap();
                    pc["backup"] = b;
                    pc["applied"] = json!(true);
                    pc["server"] = json!(server);
                    Ok(tr("System proxy set to {server}").replace("{server}", &server))
                })
            }
            None if applied => {
                self.pc_restore_backup();
                Ok(tr("System proxy restored to the previous settings"))
            }
            None => return false,
        };
        match result {
            Ok(msg) => {
                self.app_log(Level::Setting, &msg);
                self.pc_guard_arm();
                true
            }
            Err(e) => {
                self.app_log(Level::Error, &tr("Could not change the system proxy: {e}").replace("{e}", &e));
                false
            }
        }
    }

    fn open_window(&mut self, page: u32) {
        // (an open window comes to the front and turns to that page)
        if page != 0 {
            self.broadcast(&json!({"ev": "go", "page": page}));
        }
        (self.hooks.open)(page);
    }

    /// where the PC block's guard marker lives (next to the settings)
    fn pc_marker(&self) -> PathBuf {
        self.config_path.with_file_name(routedock_core::pcguard::FILE)
    }

    /// While the system proxy is ours: the marker says so (with the PC's own values) and a guard watches this copy,
    /// to put them back if it ends without doing it (killed, a crash).
    fn pc_guard_arm(&mut self) {
        use routedock_core::pcguard;
        let pc = &self.graph["pc"];
        if pc["applied"] != json!(true) {
            return;
        }
        let server = pc["server"].as_str().unwrap_or("").to_string();
        if let Err(e) = pcguard::arm(&self.pc_marker(), std::process::id(), &server, &pc["backup"]) {
            self.app_log(Level::Warn, &tr("Could not watch the system proxy: {e}").replace("{e}", &e.to_string()));
            return;
        }
        if self.pc_guard.is_none() {
            match pcguard::spawn(&self.pc_marker()) {
                Some(Ok(g)) => self.pc_guard = Some(g),
                Some(Err(e)) => self
                    .app_log(Level::Warn, &tr("Could not watch the system proxy: {e}").replace("{e}", &e.to_string())),
                None => {}
            }
        }
    }

    /// the PC's settings from before RouteDock changed them (Python `_pc_restore_backup`)
    fn pc_restore_backup(&mut self) {
        routedock_core::pcguard::disarm(&self.pc_marker());
        let backup = self.graph["pc"]["backup"].clone();
        if let Value::Object(b) = &backup
            && let Err(e) = routedock_core::platform::set_system_proxy(b)
        {
            self.app_log(Level::Error, &tr("Could not change the system proxy: {e}").replace("{e}", &e));
        }
        let pc = self.graph.get_mut("pc").unwrap();
        pc["applied"] = json!(false);
        pc["server"] = json!("");
    }

    /// start at login, the PC block's off / restore, the firewall rule (from the window or the tray)
    fn platform_command(&mut self, v: &Value) {
        use routedock_core::platform;
        let on = v["on"] == json!(true);
        match v["cmd"].as_str().unwrap_or("") {
            // Python `set_startup` / `set_hidden`
            "startup" | "startup_hidden" => {
                let (registered, hidden) = platform::startup_state();
                let startup = v["cmd"] == json!("startup");
                if !startup && !registered {
                    self.send_settings();
                    return;
                }
                let exe = std::env::current_exe().unwrap_or_default();
                let (reg, hid) = if startup { (on, hidden) } else { (true, on) };
                match platform::set_startup(&exe, reg, hid) {
                    Ok(()) => {
                        let msg = if startup {
                            tr(if on { "Start at login" } else { "Removed from startup" })
                        } else {
                            tr("Hide startup notification {value}")
                                .replace("{value}", &tr(if on { "On" } else { "Off" }))
                        };
                        self.app_log(Level::Setting, &msg);
                    }
                    Err(e) => self.app_log(Level::Error, &tr("Startup registration error: {e}").replace("{e}", &e)),
                }
                self.send_settings();
            }
            // Python `pc_off`: the PC block disconnected and the system proxy turned off
            "pc_off" | "pc_restore" => {
                let off = v["cmd"] == json!("pc_off");
                let mut values = Map::new();
                values.insert("ProxyEnable".into(), json!(0));
                let backup = self.graph["pc"]["backup"].clone();
                let r = if off {
                    platform::set_system_proxy(&values).map(|()| tr("System proxy turned off"))
                } else if let Value::Object(b) = &backup {
                    platform::set_system_proxy(b).map(|()| tr("System proxy restored to the previous settings"))
                } else {
                    Ok(String::new())
                };
                match r {
                    Ok(msg) if !msg.is_empty() => self.app_log(Level::Setting, &msg),
                    Ok(_) => {}
                    Err(e) => {
                        self.app_log(Level::Error, &tr("Could not change the system proxy: {e}").replace("{e}", &e))
                    }
                }
                let pc = self.graph.get_mut("pc").unwrap();
                pc["inbound"] = Value::Null;
                pc["applied"] = json!(false);
                pc["server"] = json!("");
                pc["backup"] = Value::Null;
                self.graph_changed();
            }
            // Python `set_switch`: an IF block in switch mode, everything to "then" (on) or "else" (off)
            "set_switch" => {
                let id = v["id"].as_str().unwrap_or("").to_string();
                let Some(r) = self
                    .graph
                    .get_mut("routers")
                    .and_then(Value::as_array_mut)
                    .and_then(|a| a.iter_mut().find(|r| r["id"] == json!(id)))
                else {
                    return;
                };
                if r["switch"] != json!(true) || r["switch_on"] == json!(on) {
                    return;
                }
                r["switch_on"] = json!(on);
                let msg = tr("Switch '{name}' turned {state}")
                    .replace("{name}", r["name"].as_str().unwrap_or(""))
                    .replace("{state}", &tr(if on { "on" } else { "off" }));
                self.app_log(Level::Setting, &msg);
                self.graph_changed();
            }
            // Python `set_flag`: a card's options that need no restart (its block's chips)
            "set_flag" => {
                let id = v["id"].as_str().unwrap_or("").to_string();
                let key = v["key"].as_str().unwrap_or("");
                if !matches!(key, "autostart" | "auto_restart") {
                    return;
                }
                let Some(n) = self
                    .graph
                    .get_mut("inbounds")
                    .and_then(Value::as_array_mut)
                    .and_then(|a| a.iter_mut().find(|n| n["id"] == json!(id)))
                else {
                    return;
                };
                if n[key] == json!(on) {
                    return;
                }
                n[key] = json!(on);
                if key == "auto_restart" && !on {
                    self.restart_at.remove(&id);
                }
                self.graph_changed();
            }
            // Python `select_member`: a hand-picked group uses another member (its cards restart with it)
            "select_member" => {
                let (gid, mid) = (v["group"].as_str().unwrap_or("").to_string(), v["member"].clone());
                let member = graph::find(&self.graph, mid.as_str().unwrap_or(""))
                    .map(|(_, m)| name_of(m))
                    .unwrap_or_else(|| "?".into());
                let Some(g) = self
                    .graph
                    .get_mut("outbounds")
                    .and_then(Value::as_array_mut)
                    .and_then(|a| a.iter_mut().find(|n| n["id"] == json!(gid)))
                else {
                    return;
                };
                let is_member = g["members"].as_array().is_some_and(|m| m.contains(&mid));
                if !is_member || g["outbound"]["group_selected"] == mid {
                    return;
                }
                g["outbound"]["group_selected"] = mid;
                let msg = tr("Group '{group}' now uses '{name}'")
                    .replace("{group}", g["name"].as_str().unwrap_or(""))
                    .replace("{name}", &member);
                self.app_log(Level::Setting, &msg);
                self.graph_changed();
            }
            // RouteDock's own switch, from the tray menu
            "home_power" => self.home_power(on),
            "hotkey" => self.hotkey_pressed(v["action"].as_str().unwrap_or("")),
            // Python `firewall`: the rule changes through UAC, in the background
            "firewall" => {
                if self.fw_busy || !platform::supported() {
                    return;
                }
                self.fw_busy = true;
                self.firewall = None;
                self.send_settings();
                let mut programs: Vec<std::path::PathBuf> = std::env::current_exe().into_iter().collect();
                programs.extend(routedock_core::singbox::find_binary(&self.glob));
                programs.extend(routedock_core::singbox::find_hysteria(&self.glob));
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let r = platform::firewall_apply(on, &programs);
                    let exists = platform::firewall_rule_exists();
                    let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                        c.fw_busy = false;
                        c.firewall = Some(exists);
                        match r {
                            Ok(msg) => c.app_log(Level::Setting, &tr("Firewall: {msg}").replace("{msg}", &msg)),
                            Err(e) => {
                                let msg =
                                    json!({"ev": "error", "message": format!("{}: {e}", tr("Firewall change failed"))});
                                c.broadcast(&msg);
                            }
                        }
                        c.send_settings();
                    })));
                });
            }
            _ => {}
        }
    }

    /// whether the firewall rule exists, checked in the background (Python `refresh_firewall`)
    fn refresh_firewall(&mut self) {
        if !routedock_core::platform::supported() {
            return;
        }
        self.firewall = None;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let exists = routedock_core::platform::firewall_rule_exists();
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                c.firewall = Some(exists);
                c.send_settings();
            })));
        });
    }

    /// the sing-box and Hysteria programs and their versions, asked in the background (Python `probe_cores`)
    fn refresh_engines(&mut self) {
        let glob = self.glob.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let mut out = vec![];
            for (name, exe) in [
                ("sing-box", routedock_core::singbox::find_binary(&glob)),
                ("Hysteria2", routedock_core::singbox::find_hysteria(&glob)),
            ] {
                let version = exe.as_deref().and_then(routedock_core::singbox::core_version);
                out.push(json!([name, exe.map(|e| e.display().to_string()), version]));
            }
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                c.engines = Some(out);
                let msg = json!({"ev": "about", "about": c.about_json()});
                c.broadcast(&msg);
            })));
        });
    }

    /// the About page (Python `AboutInterface`)
    fn about_json(&self) -> Value {
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "app_dir": self.config_path.parent().map(|d| d.display().to_string()).unwrap_or_default(),
            "engines": self.engines,
        })
    }

    /// what the window shows about updates: the status, and the newer release with what installing it does
    fn update_json(&self) -> Value {
        use routedock_core::update;
        let u = &self.update;
        let release = u.release.as_ref().map(|r| {
            let exe = std::env::current_exe().unwrap_or_default();
            let (os, arch) = update::platform_key();
            let asset = update::install_kind(&exe).and_then(|k| self.update_asset(r, os, arch, k));
            let size = asset.as_ref().and_then(|a| r.assets.get(a)).map_or(0, |a| a.1);
            json!({"version": r.version, "notes": r.notes, "url": r.url, "asset": asset, "size": size})
        });
        let failure = u.failure.as_ref().map(|(m, a)| json!({"message": m, "action": a}));
        json!({"status": u.status, "busy": u.checking || u.downloading, "release": release, "current": update::current_version(),
            "failure": failure})
    }

    fn send_update(&mut self) {
        let msg = json!({"ev": "update", "update": self.update_json()});
        self.broadcast(&msg);
    }

    /// Look for a newer release (Python `Updater.check`); `manual` from the About page's button
    fn check_update(&mut self, manual: bool) {
        if self.update.checking {
            return;
        }
        self.update.checking = true;
        self.update.status = tr("Checking for updates…");
        self.send_update();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = routedock_core::update::check();
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.on_update_checked(r, manual))));
        });
    }

    fn on_update_checked(&mut self, r: Result<Option<routedock_core::update::Release>, String>, manual: bool) {
        self.update.checking = false;
        let repeated = std::mem::replace(&mut self.update.unanswered, r.is_err());
        // (what is found again, a day later or after a restart, is not news)
        let mut news = false;
        if let Ok(found) = &r {
            let now =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
            let version = json!(found.as_ref().map_or("", |rel| rel.version.as_str()));
            news = self.glob.get("update_found") != Some(&version);
            self.glob.insert("update_checked".into(), json!(now));
            self.glob.insert("update_found".into(), version);
            self.save();
        }
        match r {
            Err(e) => {
                self.update.status = tr("Update check failed");
                if manual || !repeated {
                    self.app_log(Level::Warn, &tr("Update check failed: {e}").replace("{e}", &e));
                }
                // (the failed update's "Install the usual way" waits on this check: say so, and give up on it)
                if manual || std::mem::take(&mut self.update.setup_after_check) {
                    self.broadcast(&json!({"ev": "error", "message": format!("{}: {e}", tr("Update check failed"))}));
                }
            }
            Ok(None) => {
                self.update.setup_after_check = false;
                self.update.release = None;
                self.update.status = tr("This is the latest version");
                if manual {
                    let text = tr("{APP_NAME} {version} is the latest version")
                        .replace("{APP_NAME}", "RouteDock")
                        .replace("{version}", routedock_core::update::current_version());
                    self.broadcast(&json!({"ev": "info", "message": text}));
                }
            }
            Ok(Some(rel)) => {
                let text = tr("Version {version} is available").replace("{version}", &rel.version);
                self.update.status = text.clone();
                self.update.release = Some(rel);
                self.app_log(Level::Info, &text);
                if !manual && news {
                    // the window shows it (with a way to the details); with no window, the tray
                    self.notify_user(&text);
                }
            }
        }
        // (the release first, then the dialog that shows it)
        self.send_update();
        if std::mem::take(&mut self.update.setup_after_check) && self.update.release.is_some() {
            // ("Install the usual way" after a restart: the release had to be looked up first)
            self.download_update();
            return;
        }
        if manual && self.update.release.is_some() {
            self.broadcast(&json!({"ev": "update_dialog"}));
        }
    }

    /// Download the release file, check it, then the window asks before installing (Python `start_download`)
    /// the release file to download: the program archive (in place), or the installer after an in-place failure
    fn update_asset(&self, rel: &routedock_core::update::Release, os: &str, arch: &str, kind: &str) -> Option<String> {
        use routedock_core::update;
        if self.update.no_in_place {
            update::pick_asset(rel, os, arch, kind)
        } else {
            update::pick_update_asset(rel, os, arch, kind)
        }
    }

    fn download_update(&mut self) {
        use routedock_core::update;
        let Some(rel) = self.update.release.clone() else { return };
        let exe = std::env::current_exe().unwrap_or_default();
        let (os, arch) = update::platform_key();
        let Some(kind) = update::install_kind(&exe) else { return };
        let Some(name) = self.update_asset(&rel, os, arch, kind) else { return };
        if self.update.downloading {
            return;
        }
        self.update.downloading = true;
        self.update.cancel.store(false, std::sync::atomic::Ordering::SeqCst);
        self.app_log(Level::Info, &tr("Downloading {name}").replace("{name}", &name));
        self.send_update();
        let (tx, cancel) = (self.tx.clone(), self.update.cancel.clone());
        std::thread::spawn(move || {
            let folder = std::env::temp_dir().join(format!("routedock-update-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&folder);
            let tx2 = tx.clone();
            let progress = move |done: u64, total: u64| {
                let _ = tx2.send(Msg::Work(Box::new(move |c: &mut Controller| {
                    let msg = json!({"ev": "update_progress", "done": done, "total": total});
                    c.broadcast(&msg);
                })));
            };
            let r = update::fetch_verified(&rel, &name, &folder, &progress, &|| {
                cancel.load(std::sync::atomic::Ordering::SeqCst)
            });
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.on_update_downloaded(r))));
        });
    }

    fn on_update_downloaded(&mut self, r: Result<std::path::PathBuf, routedock_core::update::FetchError>) {
        use routedock_core::update::FetchError;
        self.update.downloading = false;
        self.send_update();
        match r {
            Ok(path) => {
                self.app_log(
                    Level::Info,
                    &tr("Downloaded and verified (SHA-256): {path}").replace("{path}", &path.display().to_string()),
                );
                let msg = json!({"ev": "update_ready", "path": path.display().to_string()});
                self.broadcast(&msg);
            }
            Err(FetchError::Cancelled) => {
                self.app_log(Level::Info, &tr("Update download cancelled"));
                self.broadcast(&json!({"ev": "update_ready", "path": ""}));
            }
            Err(FetchError::Failed(e)) => {
                self.app_log(Level::Error, &tr("Update download failed: {e}").replace("{e}", &e));
                self.broadcast(&json!({"ev": "update_ready", "path": ""}));
                self.broadcast(&json!({"ev": "error", "message": format!("{}: {e}", tr("Update download failed"))}));
            }
        }
    }

    /// Install the downloaded update (Python `install`): Windows runs the installer and quits (it closes this
    /// program, updates it and starts it again); macOS opens the disk image (the user drags the app over the old
    /// one); Linux puts the new AppImage in place of this one and restarts
    fn install_update(&mut self, path: &str) {
        let setup = std::path::Path::new(path);
        let app_dir =
            std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf())).unwrap_or_default();
        let kind = routedock_core::update::install_kind(&std::env::current_exe().unwrap_or_default());
        if !setup.is_file() || kind.is_none() {
            return;
        }
        let fail = |c: &mut Self, e: String| {
            c.app_log(Level::Error, &tr("Update failed: {e}").replace("{e}", &e));
            c.broadcast(&json!({"ev": "error", "message": format!("{}: {e}", tr("Update failed"))}));
        };
        if kind == Some("installer") && path.ends_with(".zip") {
            self.install_in_place(setup.to_path_buf(), app_dir);
            return;
        }
        match kind {
            Some("dmg") => {
                if let Err(e) = std::process::Command::new("open").arg(setup).spawn() {
                    fail(self, e.to_string());
                }
                return;
            }
            Some("appimage") => {
                let target = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from).unwrap_or_default();
                match routedock_core::update::replace_appimage(setup, &target) {
                    Ok(()) => (self.hooks.restart)(true),
                    Err(e) => fail(self, e.to_string()),
                }
                return;
            }
            _ => {}
        }
        let cmd = routedock_core::update::installer_command(setup, &app_dir, &routedock_core::i18n::current());
        self.app_log(Level::Info, &tr("Starting the installer: {path}").replace("{path}", path));
        let mut c = std::process::Command::new(&cmd[0]);
        c.args(&cmd[1..]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0000_0008 | 0x0000_0200); // detached, its own group
        }
        match c.spawn() {
            Ok(_) => (self.hooks.quit)(),
            Err(e) => fail(self, e.to_string()),
        }
    }

    /// The in-place update of a Windows install (`routedock_core::selfupdate`): the release unpacked, its changed
    /// files put in place by its own updater while this copy still runs (elevated for Program Files: the prompt comes
    /// now, and a no changes nothing), then the cards handed over and the new updater restarts the app with them.
    fn install_in_place(&mut self, zip: PathBuf, app_dir: PathBuf) {
        use routedock_core::{selfupdate, update};
        // (the release checked, or the version in the archive's name: "RouteDock-<version>-windows-x64.zip")
        let named = zip
            .file_name()
            .and_then(|n| n.to_str()?.split('-').nth(1).map(String::from))
            .filter(|v| update::parse_version(v).is_some());
        let Some(version) = self.update.release.as_ref().map(|r| r.version.clone()).or(named) else { return };
        let config = self.config_path.clone();
        let tx = self.tx.clone();
        self.app_log(Level::Info, &tr("Installing the update {version}…").replace("{version}", &version));
        self.update.installing = true;
        // (for the updater's window)
        let (lang, running) = (routedock_core::i18n::current(), self.manager.running_ids().len().to_string());
        std::thread::spawn(move || {
            let record = config.with_file_name("update-swap.json");
            let swapped = (|| -> Result<bool, String> {
                let staging = selfupdate::staging_dir(&config);
                selfupdate::stage(&zip, &staging)?;
                let updater = staging.join(selfupdate::UPDATER);
                if !updater.is_file() {
                    return Err(tr("The release has no updater"));
                }
                let _ = std::fs::remove_file(&record);
                let args: Vec<String> = [
                    "--swap",
                    "--staging",
                    &staging.display().to_string(),
                    "--app",
                    &app_dir.display().to_string(),
                    "--record",
                    &record.display().to_string(),
                    "--version",
                    &version,
                    "--window",
                    "--lang",
                    &lang,
                    "--running",
                    &running,
                ]
                .map(String::from)
                .to_vec();
                let admin = update::under_program_files(&app_dir) && !routedock_core::manager::is_admin();
                // (done once the record is there: the updater's window stays until the next one shows)
                #[cfg(windows)]
                let code = if admin {
                    routedock_core::singbox::helper::runas_wait_or(&updater, &args, || record.exists())?
                } else {
                    let mut c = std::process::Command::new(&updater);
                    use std::os::windows::process::CommandExt;
                    c.args(&args).creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                    let mut child = c.spawn().map_err(|e| e.to_string())?;
                    loop {
                        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
                            break s.code().unwrap_or(1) as u32;
                        }
                        if record.exists() {
                            break 0;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                };
                // (Windows only: elsewhere an update installs the usual way)
                #[cfg(not(windows))]
                let code = {
                    let _ = &args;
                    1u32
                };
                let rec = selfupdate::Record::load(&record);
                match rec.and_then(|r| r.error) {
                    Some(e) => Err(e),
                    None if code != 0 => {
                        Err(tr("The updater ended with code {code}").replace("{code}", &code.to_string()))
                    }
                    None => Ok(admin),
                }
            })();
            let work = move |c: &mut Controller| c.after_swap(swapped, app_dir, record);
            let _ = tx.send(Msg::Work(Box::new(work)));
        });
    }

    /// the files are in place: hand the cards over and let the new version's updater restart the app
    fn after_swap(&mut self, swapped: Result<bool, String>, app_dir: PathBuf, record: PathBuf) {
        use routedock_core::{handoff, selfupdate};
        let admin = match swapped {
            Ok(a) => a,
            Err(e) if e == selfupdate::CANCELLED => {
                // (by the user, in the updater's window: the downloaded release stays for another try)
                self.app_log(Level::Info, &tr("The update was cancelled"));
                self.update.installing = false;
                let _ = std::fs::remove_file(&record);
                let _ = std::fs::remove_dir_all(selfupdate::staging_dir(&self.config_path));
                self.send_update();
                return;
            }
            Err(e) => {
                self.app_log(Level::Error, &tr("Update failed: {e}").replace("{e}", &e));
                let m = tr("The new files could not be put in place ({e}). Nothing was changed.").replace("{e}", &e);
                self.update_failed(m, "setup");
                return;
            }
        };
        let running = self.manager.running_ids().len();
        let package = self.hand_over();
        let mut args: Vec<String> = vec![
            "--restart-app".into(),
            "--protocol".into(),
            selfupdate::PROTOCOL.to_string(),
            "--app".into(),
            app_dir.display().to_string(),
            "--config".into(),
            self.config_path.display().to_string(),
            "--record".into(),
            record.display().to_string(),
            "--pid".into(),
            std::process::id().to_string(),
        ];
        if let Some(p) = &package {
            args.push("--package".into());
            args.push(p.display().to_string());
        }
        if admin {
            args.push("--admin".into());
        }
        args.extend(["--lang".into(), routedock_core::i18n::current(), "--running".into(), running.to_string()]);
        args.push("--".into());
        args.extend(app_args(std::env::args().skip(1).collect()));
        let mut cmd = std::process::Command::new(app_dir.join(selfupdate::UPDATER));
        cmd.args(&args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0000_0008 | 0x0000_0200); // detached, its own group
        }
        match cmd.spawn() {
            Ok(_) => {
                let quit = self.hooks.quit.clone();
                std::thread::spawn(move || {
                    // (the updater deletes the package once it holds the engines; it waits for this copy to end)
                    if let Some(p) = &package {
                        handoff::wait_taken(p, Duration::from_secs(20));
                    }
                    quit();
                });
            }
            Err(e) => {
                // the engines back (this copy still runs): the new files are used at the next start
                if let Some(p) = &package {
                    self.take_back(p);
                }
                let m = tr("Could not start the updater ({e}); restart RouteDock to finish the update")
                    .replace("{e}", &e.to_string());
                self.app_log(Level::Error, &m);
                self.update_failed(m, "restart");
            }
        }
    }

    /// An update that did not go through: kept for the window (its dialog offers another way) and told by the tray
    /// when no window is open.
    fn update_failed(&mut self, message: String, action: &str) {
        self.update.installing = false;
        self.notify_user(&message);
        // (the same way would likely fail again: this session's downloads take the installer)
        self.update.no_in_place |= action == "setup";
        self.update.failure = Some((message, action.to_string()));
        self.send_update();
    }

    /// A handover that did not happen: the package taken back by this copy and its cards started (they take their
    /// engines over again).
    fn take_back(&mut self, package: &std::path::Path) {
        self.handing_off = false;
        let _ = routedock_core::handoff::receive(package);
        for id in routedock_core::handoff::take_running() {
            if let Some(p) = self.proxy(&id).cloned() {
                let _ = self.manager.start(&p, &self.glob);
            }
        }
    }

    /// What the updater reported (it writes it once this copy is up, so it is looked for every tick for a while),
    /// and its leftovers cleaned up once it has finished.
    fn report_update(&mut self) {
        use routedock_core::selfupdate;
        let path = selfupdate::result_path(&self.config_path);
        let found = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        if let Some(v) = &found {
            let _ = std::fs::remove_file(&path);
            let version = v["version"].as_str().unwrap_or("").to_string();
            if v["ok"] == json!(true) {
                let m = tr("Updated to {version} ({n} files replaced)")
                    .replace("{version}", &version)
                    .replace("{n}", &v["files"].as_u64().unwrap_or(0).to_string());
                self.app_log(Level::Info, &m);
                // (the updater's window has closed by now: this says it once more, where it stays to be seen)
                self.notify_user(&tr("Updated RouteDock to {version}").replace("{version}", &version));
            } else {
                let m = tr("The update to {version} did not start; the previous version was put back")
                    .replace("{version}", &version);
                self.app_log(Level::Error, &m);
                self.update_failed(m, "setup");
            }
        }
        let watching = self.update_watch.is_some_and(|t| std::time::Instant::now() < t);
        if found.is_some() || !watching {
            self.update_watch = None;
            // (the updater's record is gone once it is done: until then it may still put the old files back)
            if !self.config_path.with_file_name("update-swap.json").exists() {
                let _ = std::fs::remove_dir_all(selfupdate::staging_dir(&self.config_path));
                if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf())) {
                    std::thread::spawn(move || selfupdate::clean_old(&dir));
                }
            }
        }
    }

    fn send_settings(&mut self) {
        let msg = json!({"ev": "settings", "settings": self.settings_json()});
        self.broadcast(&msg);
    }

    /// Secrets of the board that could not be decrypted (another user's or PC's) are empty now: said in the log
    fn warn_undecryptable(&mut self, notes: &config::LoadNotes) {
        for (id, failed) in &notes.undecryptable {
            // (the card's name when there is one, else its id)
            let name = self.proxy(id).map(name_of).filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone());
            let msg = tr("Could not decrypt the saved {field} of '{name}': enter it again")
                .replace("{field}", &failed.field)
                .replace("{name}", &name);
            self.app_log(Level::Warn, &msg);
        }
    }

    /// The dashboard or the subscription is on but its secret path is gone (it could not be decrypted: the settings
    /// of another PC). Nothing is served without one, so a new one is made. Returns whether one was.
    fn renew_lost_addresses(&mut self) -> bool {
        let mut renewed = false;
        for (on, key, bytes, text) in [
            ("web_ui", "web_ui_secret", 16, "Web dashboard: a new address was made; the old one no longer works"),
            (
                "sub_serve",
                "sub_serve_secret",
                12,
                "Subscription for other devices: a new address was made; the old one no longer works",
            ),
        ] {
            if self.glob[on] == json!(true) && self.glob[key].as_str().unwrap_or("").is_empty() {
                self.glob.insert(key.into(), json!(routedock_core::util::random_hex(bytes)));
                self.app_log(Level::Setting, &tr(text));
                renewed = true;
            }
        }
        renewed
    }

    /// an address for the log, which may be a plain file: without its secret path
    fn address_for_log(&self, url: &str, key: &str) -> String {
        match self.glob[key].as_str() {
            Some(secret) if !secret.is_empty() => url.replace(secret, "…"),
            _ => url.to_string(),
        }
    }

    /// settings file -> global settings and the compiled cards; then the autostart cards start
    fn load(&mut self) {
        if !self.lock_start() {
            // (the app lock: nothing is read or started until it opens)
            self.load_locked();
            return;
        }
        match config::load_from(&self.config_path) {
            Ok(l) => {
                self.glob = l.global;
                routedock_core::i18n::apply(
                    &json!({"language": self.glob["language"], "tech_terms": self.glob["tech_terms"]}),
                );
                self.graph = graph::validate(&Value::Object(l.graph));
                self.can_save = true;
                self.warn_undecryptable(&l.notes);
                let to_file = self.glob["log_to_file"] == json!(true);
                self.apply_file_logging(to_file);
                if self.renew_lost_addresses() || l.notes.needs_save {
                    // plain-text passwords of an older version: saved sealed right away (as the Python app does)
                    self.save();
                }
                // (the same for the profiles)
                let failed = routedock_core::profiles::seal_plain(&routedock_core::profiles::dir_of(&self.config_path));
                if failed > 0 {
                    self.app_log(
                        Level::Warn,
                        &tr("{n} profiles or key files could not be encrypted").replace("{n}", &failed.to_string()),
                    );
                }
            }
            Err(config::LoadError::Missing) => {
                self.can_save = true;
                // no settings yet: the previous version's (SOCKS5 Proxy), if it was used (Python `migrate_from_old`)
                let old = routedock_core::paths::old_app_dir();
                if let Some((g, graph_old, n)) = old.as_deref().and_then(config::migrate_from_old) {
                    self.glob = g;
                    routedock_core::i18n::apply(
                        &json!({"language": self.glob["language"], "tech_terms": self.glob["tech_terms"]}),
                    );
                    self.graph = graph::validate(&Value::Object(graph_old));
                    let msg = tr("Imported settings from the previous version ({old_dir}) - {len} cards")
                        .replace("{old_dir}", &old.unwrap_or_default().display().to_string())
                        .replace("{len}", &n.to_string());
                    self.app_log(Level::Info, &msg);
                }
                self.save();
            }
            Err(e) => {
                // (Python `config.load`): the unreadable file is kept next to it, the app starts with defaults
                let backup = std::path::PathBuf::from(format!("{}.broken", self.config_path.display()));
                let e = match &e {
                    config::LoadError::Unreadable(m) => m.clone(),
                    other => format!("{other:?}"),
                };
                let msg = match std::fs::copy(&self.config_path, &backup) {
                    Ok(_) => tr("Could not read the settings file, starting with defaults ({e}). The original was kept as {backup}")
                        .replace("{e}", &e)
                        .replace("{backup}", &backup.display().to_string()),
                    Err(_) => tr("Could not read the settings file, starting with defaults: {e}").replace("{e}", &e),
                };
                self.app_log(Level::Warn, &msg);
                self.glob = config::validate_global(&json!({}));
                self.graph = graph::validate(&json!({}));
                self.can_save = true;
            }
        }
        if self.graph["pc"]["applied"] == json!(true) {
            use routedock_core::pcguard;
            let server = self.graph["pc"]["server"].as_str().unwrap_or("").to_string();
            if routedock_core::handoff::pc_kept() {
                // a restart: the system proxy stays ours, watched by this copy now
                self.pc_guard_arm();
            } else if self.pc_marker().exists() || pcguard::still_ours(&server) {
                // left applied by a crash: the PC's own settings come back first (Python `_pc_restore_backup`)
                self.pc_restore_backup();
            } else {
                // put back by the guard already, or changed by someone since: left as it is
                let pc = self.graph.get_mut("pc").unwrap();
                pc["applied"] = json!(false);
                pc["server"] = json!("");
            }
        }
        self.rebuild();
        self.undo_base = self.snapshot();
        *self.shared_glob.locked() = self.glob.clone();
        self.refresh_firewall();
        self.refresh_bypass();
        self.refresh_engines();
        self.engine_text = engine_text(&self.glob);
        if self.glob["singbox_latest"] == json!(true) {
            self.update_latest_singbox();
        }
        // (before the cards start: off, they start refusing)
        self.load_app_on();
        let auto: Vec<Value> = self.proxies.iter().filter(|p| p["autostart"] == json!(true)).cloned().collect();
        // (cards with auto-restart that ran when RouteDock last quit, or were killed with it: they start again)
        let last = self.load_wanted();
        let again: Vec<Value> = self
            .proxies
            .iter()
            .filter(|p| p["autostart"] != json!(true) && p["auto_restart"] == json!(true))
            .filter(|p| p["unlinked"] != json!(true))
            .filter(|p| p["id"].as_str().is_some_and(|id| last.contains(id)))
            .cloned()
            .collect();
        if !again.is_empty() {
            let names: Vec<String> = again.iter().map(name_of).collect();
            self.app_log(
                Level::Info,
                &tr("Starting again the cards with auto-restart that ran when RouteDock last quit: {names}")
                    .replace("{names}", &names.join(", ")),
            );
        }
        // (a restart that kept the cards running: every card that ran starts again, taking its engine over)
        let handed: HashSet<String> = routedock_core::handoff::take_running().into_iter().collect();
        let known: HashSet<String> = self.proxies.iter().filter_map(|p| p["id"].as_str().map(String::from)).collect();
        routedock_core::handoff::discard_except(&known);
        let mut starting: HashSet<String> = HashSet::new();
        let carried: Vec<Value> =
            self.proxies.iter().filter(|p| p["id"].as_str().is_some_and(|id| handed.contains(id))).cloned().collect();
        for p in auto.into_iter().chain(again).chain(carried) {
            if starting.insert(p["id"].as_str().unwrap_or("").to_string()) {
                let _ = self.manager.start(&p, &self.glob);
            }
        }
        self.update_watch = Some(std::time::Instant::now() + Duration::from_secs(120));
        self.report_update();
    }

    /// cards and canvas from the graph
    fn rebuild(&mut self) {
        self.proxies = graph::compile(&self.graph).into_iter().map(Value::Object).collect();
        let summaries: HashMap<String, String> =
            self.proxies.iter().map(|p| (p["id"].as_str().unwrap_or("").to_string(), manager::summary(p))).collect();
        let unlinked: std::collections::HashSet<String> = self
            .proxies
            .iter()
            .filter(|p| p["unlinked"] == json!(true))
            .map(|p| p["id"].as_str().unwrap_or("").to_string())
            .collect();
        self.view = canvas::build(&self.graph, &|id| summaries.get(id).cloned().unwrap_or_default(), &|id| {
            unlinked.contains(id)
        });
        let (_, pc_text) = self.pc_status();
        if let Some(n) = self.view.nodes.iter_mut().find(|n| n.key == "pc") {
            n.detail = pc_text;
        }
        self.publish_cards();
        // (Settings > Hotkeys lists the IF switches and groups by name)
        let q = self.quick.locked().clone();
        let now: Vec<String> = q
            .switches
            .iter()
            .map(|s| format!("s{}", s.1))
            .chain(q.groups.iter().map(|g| format!("g{}", g.1)))
            .collect();
        if now != self.hotkey_targets {
            self.hotkey_targets = now;
            self.send_settings();
        }
    }

    fn save(&mut self) {
        if !self.can_save {
            return;
        }
        if let Err(e) = config::save_to(&self.config_path, &self.glob, &self.graph) {
            let msg = tr("Failed to save settings: {e}").replace("{e}", &format!("{e:?}"));
            self.app_log(Level::Warn, &msg);
        }
        self.lock_save_ui();
        self.note_change();
    }

    /// The graph changed (Python `_recompile`): rebuild the cards, apply to running ones that changed (a card
    /// left with nothing to send to stops), stop deleted ones, save, and show the window the new canvas.
    fn graph_changed(&mut self) {
        let old: HashMap<String, Value> =
            self.proxies.iter().map(|p| (p["id"].as_str().unwrap_or("").to_string(), p.clone())).collect();
        edit::drop_empty_groups(&mut self.graph);
        graph::clean_groups(&mut self.graph);
        graph::clean_fills(&mut self.graph);
        graph::clean_relay_ui(&mut self.graph);
        lines::clean(&mut self.graph);
        self.rebuild();
        self.update_subserve();
        let mut alive = std::collections::HashSet::new();
        for p in self.proxies.clone() {
            let id = p["id"].as_str().unwrap_or("").to_string();
            alive.insert(id.clone());
            if !matches!(self.manager.state(&id), State::Running | State::Starting) {
                continue;
            }
            const PARTS: [&str; 6] = ["name", "inbound", "outbound", "exit", "overrides", "routes"];
            let changed: Vec<&str> = match old.get(&id) {
                Some(b) => PARTS.iter().copied().filter(|k| b.get(*k) != p.get(*k)).collect(),
                None => vec![],
            };
            if changed.is_empty() {
                continue;
            }
            let mut words: Vec<String> = changed.iter().map(|k| part_name(k)).collect();
            words.dedup();
            self.card_log(&p, Level::Info, &tr("Settings changed: {what}").replace("{what}", &words.join(", ")));
            if p["unlinked"] == json!(true) {
                let mut why = tr("its blocks no longer lead to an exit");
                if p["auto_restart"] == json!(true) {
                    self.waiting_link.insert(id.clone());
                    why += &format!(" ({})", tr("auto-restart starts it again once they do"));
                }
                let _ = self.manager.stop_because(&id, &why);
            } else {
                let _ = self.manager.apply(&p, &self.glob);
            }
        }
        for id in old.keys().filter(|id| !alive.contains(*id)) {
            self.restart_at.remove(id);
            self.waiting_link.remove(id);
            let _ = self.manager.stop_because(id, &tr("its block was removed"));
        }
        self.start_relinked();
        self.sync_pc();
        self.save();
        self.send_canvas();
        self.send_latency();
    }

    /// the canvas for the window, each block with its right-click menu
    fn canvas_json(&self) -> Value {
        let mut canvas = canvas::to_json(&self.view, &|id| state_name(&self.manager.state(id)));
        canvas["groups"] = self.graph.get("groups").cloned().unwrap_or(json!([]));
        canvas["fills"] = self.graph.get("fills").cloned().unwrap_or(json!({}));
        canvas["notes"] = self.graph.get("notes").cloned().unwrap_or(json!([]));
        // the list page's PC bar (Python `PcBar`): its state and text
        let (state, text) = self.pc_status();
        canvas["pc_status"] = json!([state, text]);
        for n in canvas["nodes"].as_array_mut().into_iter().flatten() {
            let key = n["key"].as_str().unwrap_or("").to_string();
            n["menu"] = edit::block_menu(&self.graph, &key);
            // a card's options (its block's chips)
            if let Some((_, b)) = graph::find(&self.graph, &key).filter(|(k, _)| *k == "inbound") {
                n["autostart"] = json!(b["autostart"] == json!(true));
                n["auto_restart"] = json!(b["auto_restart"] == json!(true));
                self.firewall_on_block(&key, n);
            }
            // an IF in switch mode: its switch (the list page shows it on the block's card)
            if let Some((_, r)) = graph::find(&self.graph, &key)
                .filter(|(k, r)| *k == "router" && r["style"] == json!("if") && r["switch"] == json!(true))
            {
                n["switch"] = json!(r["switch_on"] == json!(true));
                // where it sends traffic now (the home page shows it under the switch)
                let to = r.as_object().and_then(|r| crate::canvas::switch_exit(&self.graph, r));
                n["switch_to"] = json!(to.unwrap_or_else(|| tr("not connected")));
            }
        }
        canvas
    }

    /// what the canvas's "add" menus offer: the inbound and outbound types with their names
    fn add_menu_json(&self) -> Value {
        let ib: Vec<Value> =
            routedock_core::config::INBOUND_TYPES.iter().map(|t| json!([t, edit::inbound_label(t)])).collect();
        let ob: Vec<Value> =
            routedock_core::config::OUTBOUND_TYPES.iter().map(|t| json!([t, graph::outbound_label(t)])).collect();
        let templates: Vec<Value> = edit::templates().into_iter().map(|(n, d, _, _)| json!([n, d])).collect();
        json!({"inbounds": ib, "outbounds": ob, "templates": templates, "snippets": self.snippet_names()})
    }

    /// where the snippets are kept: beside the settings file
    fn snippets_path(&self) -> PathBuf {
        self.config_path.with_file_name("snippets.json")
    }

    fn snippet_names(&self) -> Vec<String> {
        routedock_core::snippets::load(&self.snippets_path())
            .iter()
            .map(|s| s["name"].as_str().unwrap_or("").to_string())
            .collect()
    }

    /// "Save as snippet" (the selected blocks) and deleting one: the file, then every window's menus
    fn snippet_command(&mut self, cmd: &str, v: &Value) {
        let path = self.snippets_path();
        let mut list = routedock_core::snippets::load(&path);
        let msg = if cmd == "snippet_save" {
            let keys: Vec<&str> = v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let name = routedock_core::snippets::default_name(&self.graph, &keys);
            let Some(s) = routedock_core::snippets::take(&self.graph, &keys, &name) else { return };
            list.push(s);
            tr("Saved snippet '{name}'").replace("{name}", &name)
        } else {
            let i = v["index"].as_u64().unwrap_or(u64::MAX) as usize;
            if i >= list.len() {
                return;
            }
            let s = list.remove(i);
            tr("Deleted snippet '{name}'").replace("{name}", s["name"].as_str().unwrap_or(""))
        };
        if let Err(e) = routedock_core::snippets::save(&path, &list) {
            self.broadcast(&json!({"ev": "error", "message": format!("{}
{e}", tr("Could not save the snippets"))}));
            return;
        }
        self.app_log(Level::Setting, &msg);
        self.broadcast(&json!({"ev": "info", "message": msg}));
        self.broadcast(&json!({"ev": "snippets", "list": self.snippet_names()}));
    }

    fn send_canvas(&mut self) {
        let cards: Vec<Value> = self.proxies.iter().map(|p| self.card_json(p)).collect();
        let canvas = self.canvas_json();
        self.broadcast(&json!({"ev": "graph", "cards": cards, "canvas": canvas, "stat_meta": self.stat_meta()}));
        // (the speed test's choice of exits follows the board)
        let speed = json!({"ev": "speed_info", "speed": self.speed_json()});
        self.broadcast(&speed);
    }

    /// The block editor. open: a draft of the block and its fields; preview: the typed values go into the draft and
    /// the fields come back (which ones show depends on them); action: a button on the draft; save: the draft is
    /// checked and saved like a canvas edit.
    fn editor(&mut self, client: u64, cmd: &str, v: &Value) {
        let reply = |c: &mut Self, msg: Value| {
            if let Some(cl) = c.clients.get_mut(&client) {
                let _ = ipc::send(&mut cl.stream, &msg);
            }
        };
        let mut values = v["values"].as_object().cloned().unwrap_or_default();
        if cmd == "edit_open" {
            let key = v["id"].as_str().unwrap_or("");
            // a canvas group ("group:<id>"): its row is the draft (name, the order of its ports)
            if let Some(gid) = key.strip_prefix("group:") {
                let Some(row) = self
                    .graph
                    .get("groups")
                    .and_then(Value::as_array)
                    .and_then(|a| a.iter().find(|x| x["id"] == json!(gid)))
                    .cloned()
                else {
                    return;
                };
                self.draft_base.insert(client, row.clone());
                self.drafts.insert(client, ("group", row));
                self.probe_text.remove(&client);
                self.send_form(client);
                return;
            }
            let id = key.strip_suffix("/out").unwrap_or(key).to_string();
            let Some((kind, node)) = graph::find(&self.graph, &id).map(|(k, n)| (k, n.clone())) else { return };
            if !matches!(kind, "inbound" | "outbound" | "router" | "relay") {
                reply(self, json!({"ev": "error", "message": tr("This block has no settings to edit yet")}));
                return;
            }
            let mut node = node;
            form::on_open(kind, &mut node);
            if matches!(kind, "inbound" | "outbound") {
                form::refresh_ifaces();
            }
            self.drafts.insert(client, (kind, node));
            self.probe_text.remove(&client);
        }
        let Some((kind, draft)) = self.drafts.get(&client).cloned() else { return };
        form::start_own(&self.glob, &draft, &mut values);
        let mut node = form::apply(kind, &draft, &values);
        if cmd == "edit_open" {
            self.draft_base.insert(client, node.clone());
        }
        let id = node["id"].as_str().unwrap_or("").to_string();
        // a card picked that has no default route (e.g. a Hyper-V / VMware switch): only its own network is reachable
        let iface = node["outbound"]["interface"].as_str().unwrap_or("").to_string();
        if kind == "outbound"
            && !iface.is_empty()
            && draft["outbound"]["interface"] != json!(iface)
            && form::iface_unrouted(&iface)
        {
            let text = tr("'{name}' has no gateway, so it only reaches its own network (e.g. VMs or a LAN). Connections to the internet through it will fail.").replace("{name}", &iface);
            reply(self, json!({"ev": "notice", "ok": false, "title": tr("No internet route"), "text": text}));
        }
        let action = v["action"].as_str().unwrap_or("");
        let checks = cmd == "edit_save" || (cmd == "edit_action" && matches!(action, "port.check" | "probe"));
        let wrong = if checks {
            form::number_errors(&form::form(&self.graph, &self.glob, kind, &node), &values)
        } else {
            vec![]
        };
        if !wrong.is_empty() && cmd == "edit_action" {
            self.notice(client, false, &tr("Please fix first"), &wrong.join("\n"));
            self.drafts.insert(client, (kind, node));
            self.send_form(client);
            return;
        }
        if cmd == "edit_action" && action == "port.check" {
            self.check_port(client, &node);
        }
        if cmd == "edit_action" && NETWORK_ACTIONS.contains(&action) {
            self.drafts.insert(client, (kind, node.clone()));
            self.start_work(client, action, kind, &node);
            self.send_form(client);
            return;
        }
        if cmd == "edit_action" {
            match form::act(&self.graph, kind, &node, action, &values) {
                Ok(done) => {
                    node = done.node;
                    if let Some((name, text)) = done.save {
                        reply(self, json!({"ev": "save_file", "name": name, "text": text}));
                    }
                    if let Some(key) = done.pick {
                        reply(self, json!({"ev": "pick_programs", "key": key}));
                    }
                    if let Some((title, text)) = done.show {
                        reply(self, json!({"ev": "show_text", "title": title, "text": text}));
                    }
                    if let Some((title, text)) = done.qr {
                        reply(self, json!({"ev": "show_qr", "title": title, "text": text}));
                    }
                    if let Some((ok, title, text)) = done.notice {
                        reply(self, json!({"ev": "notice", "ok": ok, "title": title, "text": text}));
                    }
                }
                Err(msg) if !msg.is_empty() => reply(self, json!({"ev": "form_errors", "errors": [msg]})),
                Err(_) => {}
            }
        }
        self.drafts.insert(client, (kind, node.clone()));
        if cmd != "edit_save" {
            self.send_form(client);
            return;
        }
        if !self.can_save {
            reply(self, json!({"ev": "form_errors", "errors": [tr("Save failed")]}));
            return;
        }
        let mut errs = wrong;
        errs.extend(form::errors(&self.graph, kind, &node));
        if !errs.is_empty() {
            reply(self, json!({"ev": "form_errors", "errors": errs}));
            return;
        }
        self.graph = form::with_node(&self.graph, kind, &node);
        self.drafts.remove(&client);
        self.draft_base.remove(&client);
        let name = node["name"].as_str().unwrap_or("").to_string();
        self.app_log(Level::Setting, &tr("Saved card '{name}'").replace("{name}", &name));
        self.graph_changed();
        if kind == "inbound" {
            let ib = &node["inbound"];
            let host = ib["host"].as_str().unwrap_or("");
            let local = host.eq_ignore_ascii_case("localhost") || routedock_core::singbox::guard::is_loopback_ip(host);
            if !local
                && routedock_core::config::AUTH_INBOUND_TYPES.contains(&ib["type"].as_str().unwrap_or(""))
                && ib["auth_enabled"] != json!(true)
            {
                // (Python: a warning bar over the window as the editor closes; sent after the "saved" message so it stays)
                let text = format!(
                    "{}\n{}",
                    tr("Exposed without authentication"),
                    tr("Anyone on the same network can use this proxy. Turning on user authentication is recommended.")
                );
                reply(self, json!({"ev": "warn", "message": text}));
            }
        }
        reply(self, json!({"ev": "form_saved", "id": id}));
    }

    /// the editor's fields for the window's draft (buttons whose work runs are shown busy)
    fn send_form(&mut self, client: u64) {
        let Some((kind, node)) = self.drafts.get(&client).cloned() else { return };
        let id = node["id"].as_str().unwrap_or("").to_string();
        let fields: Vec<Value> = form::form(&self.graph, &self.glob, kind, &node)
            .iter()
            .map(|f| {
                let mut j = f.to_json();
                if self.busy.contains(&(client, f.key.clone())) {
                    j["label"] = json!(tr(busy_label(&f.key)));
                    j["busy"] = json!(true);
                }
                if f.key == "probe"
                    && let Some((_, text, tone)) = self.probe_text.get(&client).filter(|(b, _, _)| *b == id)
                {
                    j["desc"] = json!(text);
                    j["tone"] = json!(tone);
                }
                j
            })
            .collect();
        let title = if kind == "group" {
            node["name"].as_str().unwrap_or("").to_string()
        } else {
            graph::find(&self.graph, &id).and_then(|(_, n)| n["name"].as_str().map(String::from)).unwrap_or_default()
        };
        let dirty = self.draft_base.get(&client).is_some_and(|base| *base != node);
        let msg = json!({"ev": "form", "id": id, "kind": kind, "title": title, "fields": fields, "dirty": dirty});
        self.send_to(client, &msg);
    }

    fn send_to(&mut self, client: u64, msg: &Value) {
        if let Some(cl) = self.clients.get_mut(&client) {
            let _ = ipc::send(&mut cl.stream, msg);
        }
    }

    /// Settings > Backup: every block, card and setting in one file (passwords as they are)
    fn backup(&mut self, client: u64, path: &str) {
        let mut graph = self.graph.clone();
        if let Some(pc) = graph.get_mut("pc").and_then(Value::as_object_mut) {
            for k in PC_RUNTIME {
                pc.remove(k);
            }
        }
        let text = config::backup_text(&self.glob, &graph);
        let title = tr("Back up the settings");
        match routedock_core::singbox::process::write_private(std::path::Path::new(path), &text) {
            Ok(()) => {
                self.app_log(Level::Setting, &tr("Settings backed up to {path}").replace("{path}", path));
                self.notice(client, true, &title, &tr("Settings backed up to {path}").replace("{path}", path));
            }
            Err(e) => self.notice(client, false, &title, &e.to_string()),
        }
    }

    /// Settings > Backup > Restore: the backup's blocks, cards and settings in place of these (one undo step for
    /// the blocks; the PC block's live state and the app switch stay as they are)
    fn restore(&mut self, client: u64, path: &str) {
        let title = tr("Restore from a backup");
        let loaded = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|t| config::parse(&t).map_err(|e| format!("{e:?}")));
        let l = match loaded {
            Ok(l) if !l.notes.undecryptable.is_empty() => {
                let msg = tr(
                    "This backup's passwords are locked to the PC and user account that made it; restore it there, or make the backup with \"Restorable on other PCs\"",
                );
                self.notice(client, false, &title, &msg);
                return;
            }
            Ok(l) => l,
            Err(e) => {
                self.notice(
                    client,
                    false,
                    &title,
                    &tr("This is not a RouteDock settings file: {e}").replace("{e}", &e),
                );
                return;
            }
        };
        let live: Vec<(String, Value)> = self
            .graph
            .get("pc")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(k, _)| PC_RUNTIME.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut g = graph::validate(&Value::Object(l.graph));
        if let Some(pc) = g.get_mut("pc").and_then(Value::as_object_mut) {
            pc.extend(live);
        }
        let old = std::mem::replace(&mut self.glob, config::validate_global(&Value::Object(l.global)));
        self.renew_lost_addresses();
        *self.shared_glob.locked() = self.glob.clone();
        self.graph = g;
        // (the backup's current profile comes with it)
        let switched = self.glob["profile"] != old["profile"];
        self.switched_from = switched.then(|| old["profile"].as_str().unwrap_or("").to_string());
        self.graph_changed();
        self.switched_from = None;
        if switched {
            self.send_profiles();
        }
        self.manager.apply_global(&self.glob, &self.proxies);
        let to_file = self.glob["log_to_file"] == json!(true);
        self.apply_file_logging(to_file);
        if self.glob["language"] != old["language"] || self.glob["tech_terms"] != old["tech_terms"] {
            routedock_core::i18n::apply(
                &json!({"language": self.glob["language"], "tech_terms": self.glob["tech_terms"]}),
            );
            let lang =
                json!({"ev": "language", "language": self.glob["language"], "tech_terms": self.glob["tech_terms"]});
            self.broadcast(&lang);
        }
        self.send_settings();
        self.app_log(Level::Setting, &tr("Settings restored from {path}").replace("{path}", path));
        self.notice(client, true, &title, &tr("Settings restored from {path}").replace("{path}", path));
    }

    fn notice(&mut self, client: u64, ok: bool, title: &str, text: &str) {
        self.send_to(client, &json!({"ev": "notice", "ok": ok, "title": title, "text": text}));
    }

    /// An editor button that needs the network: the work runs on its own thread and its result goes into the
    /// window's draft when it is still editing the same block.
    fn start_work(&mut self, client: u64, action: &str, kind: &'static str, node: &Value) {
        let key = (client, action.to_string());
        if self.busy.contains(&key) {
            return;
        }
        let Some(job) = self.network_job(client, action, kind, node) else { return };
        self.busy.insert(key.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let apply = job();
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                c.busy.remove(&key);
                apply(c);
                c.send_form(key.0);
            })));
        });
    }

    /// the work of a network button (None: nothing to do, a message was shown)
    fn network_job(&mut self, client: u64, action: &str, kind: &'static str, node: &Value) -> Option<Job> {
        let id = node["id"].as_str().unwrap_or("").to_string();
        match action {
            "sub.update" => {
                let url = routedock_core::py::strip(node["outbound"]["sub_url"].as_str().unwrap_or("")).to_string();
                let ua = node["outbound"]["sub_ua"].as_str().unwrap_or("").to_string();
                if url.is_empty() {
                    self.notice(
                        client,
                        false,
                        &tr("Subscription"),
                        &tr("Enter the subscription address (https://...)"),
                    );
                    return None;
                }
                Some(Box::new(move || {
                    let result = routedock_core::subscription::update(&url, &ua);
                    Box::new(move |c: &mut Controller| {
                        let (ok, text) = match result {
                            Ok((fields, note)) => {
                                c.with_draft(client, &id, |n| {
                                    for (k, v) in fields {
                                        n["outbound"][k] = v;
                                    }
                                });
                                (true, note)
                            }
                            Err(e) => (false, e),
                        };
                        c.notice(client, ok, &tr("Subscription"), &text);
                    })
                }))
            }
            "sni.detect" => {
                let ob = node["outbound"].clone();
                if routedock_core::py::strip(ob["host"].as_str().unwrap_or("")).is_empty()
                    || ob["port"].as_i64().unwrap_or(0) == 0
                {
                    self.notice(
                        client,
                        false,
                        &tr("Detect from server"),
                        &tr("Enter the server address and port first"),
                    );
                    return None;
                }
                Some(Box::new(move || {
                    let result = routedock_core::certinfo::detect(&ob);
                    Box::new(move |c: &mut Controller| match result {
                        Ok(d) => {
                            if !d.sni.is_empty() {
                                c.with_draft(client, &id, |n| n["outbound"]["sni"] = json!(d.sni));
                            }
                            let (ok, title, text) = routedock_core::certinfo::message(&d);
                            c.notice(client, ok, &title, &text);
                        }
                        Err(e) => c.notice(client, false, &tr("Detect from server"), &e),
                    })
                }))
            }
            "probe" => {
                if kind == "outbound" && node["outbound"]["type"] == json!("block") {
                    let text = tr("A Block outbound refuses every connection, so there is nothing to check.");
                    self.probe_text.insert(client, (id, text, 0));
                    return None;
                }
                let errs = form::check_errors(&self.graph, kind, node);
                if !errs.is_empty() {
                    self.notice(
                        client,
                        false,
                        &tr("Please fix first"),
                        &errs.iter().take(4).cloned().collect::<Vec<_>>().join("\n"),
                    );
                    return None;
                }
                let p = form::as_proxy(&self.graph, kind, node)?;
                let inbound = kind == "inbound";
                // the card runs on these settings already: its port is in use by itself
                let running = inbound
                    && self.manager.state(&id) == State::Running
                    && graph::find(&self.graph, &id).is_some_and(|(_, saved)| {
                        saved["inbound"]["host"] == node["inbound"]["host"]
                            && saved["inbound"]["port"] == node["inbound"]["port"]
                    });
                self.probe_text.insert(client, (id.clone(), tr("Connecting through the outbound\u{2026}"), 0));
                let (remote, glob, ot) = (
                    self.manager.remote(),
                    self.glob.clone(),
                    p["outbound"]["type"].as_str().unwrap_or("direct").to_string(),
                );
                let check_id = format!("__check_{client}__");
                Some(Box::new(move || {
                    let out = routedock_core::probe::check_outbound(&remote, &p, &glob, &check_id);
                    let inb = inbound.then(|| routedock_core::probe::check_inbound(&p, running));
                    let (ok, text) = routedock_core::probe::result_text(&ot, &out, inb);
                    Box::new(move |c: &mut Controller| {
                        if c.drafts.get(&client).is_some_and(|(_, n)| n["id"] == json!(id)) {
                            c.probe_text.insert(client, (id.clone(), text.clone(), if ok { 1 } else { 2 }));
                            let title = tr("Connection check ") + &tr(if ok { "succeeded" } else { "failed" });
                            c.notice(client, ok, &title, text.lines().next().unwrap_or(""));
                        }
                    })
                }))
            }
            _ => None,
        }
    }

    /// "Check availability" next to a card's port (Python `_check_port`)
    fn check_port(&mut self, client: u64, node: &Value) {
        let ib = &node["inbound"];
        let host = match routedock_core::py::strip(ib["host"].as_str().unwrap_or("")) {
            "" => "127.0.0.1".to_string(),
            h => h.to_string(),
        };
        let port = ib["port"].as_i64().unwrap_or(0).clamp(0, 65535) as u16;
        let id = node["id"].as_str().unwrap_or("");
        let saved_same = graph::find(&self.graph, id).is_some_and(|(_, saved)| {
            saved["inbound"]["port"] == json!(port) && saved["inbound"]["host"] == json!(host)
        });
        if self.manager.state(id) == State::Running && saved_same {
            let title = tr("Port {port}").replace("{port}", &port.to_string());
            self.notice(client, true, &title, &tr("This card is running on this port."));
            return;
        }
        let (ok, msg) = routedock_core::probe::check_port(&host, port, routedock_core::checks::udp_only(ib));
        let title =
            tr("Port {port} ").replace("{port}", &port.to_string()) + &tr(if ok { "available" } else { "unavailable" });
        self.notice(client, ok, &title, &msg);
    }

    /// change the window's draft if it still edits block `id`
    fn with_draft(&mut self, client: u64, id: &str, f: impl FnOnce(&mut Value)) {
        if let Some((_, n)) = self.drafts.get_mut(&client)
            && n["id"] == json!(id)
        {
            f(n);
        }
    }

    /// Refresh the subscription blocks whose interval has passed, in the background (Python
    /// `update_due_subscriptions`): changed servers apply to the cards, the same ones only move the update time.
    fn update_due_subscriptions(&mut self) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let due: Vec<(String, String, String)> = self
            .graph
            .get("outbounds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|n| n["outbound"]["type"] == json!("subscription"))
            .filter(|n| {
                let ob = &n["outbound"];
                let every = ob["sub_interval"].as_i64().unwrap_or(0);
                every > 0 && now - ob["sub_updated"].as_i64().unwrap_or(0) >= every * 3600
            })
            .map(|n| {
                (
                    n["id"].as_str().unwrap_or("").to_string(),
                    n["outbound"]["sub_url"].as_str().unwrap_or("").to_string(),
                    n["outbound"]["sub_ua"].as_str().unwrap_or("").to_string(),
                )
            })
            .filter(|(id, _, _)| !self.sub_busy.contains(id))
            .collect();
        for (id, url, ua) in due {
            self.sub_busy.insert(id.clone());
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let result = routedock_core::subscription::update(&url, &ua);
                let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.on_sub_updated(&id, result))));
            });
        }
    }

    /// the running cards' rule-sets that are a day old, downloaded again (in the background)
    fn refresh_rulesets(&mut self) {
        let running: Vec<Value> = self
            .proxies
            .iter()
            .filter(|p| self.manager.is_running(p["id"].as_str().unwrap_or("")))
            .filter(|p| !routedock_core::singbox::rulesets::needed(p).is_empty())
            .cloned()
            .collect();
        if running.is_empty() || self.rulesets_busy {
            return;
        }
        self.rulesets_busy = true;
        let (tx, dir) = (self.tx.clone(), self.manager.ruleset_dir.clone());
        std::thread::spawn(move || {
            let warn = |m: &str| {
                let m = m.to_string();
                let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.app_log(Level::Warn, &m))));
            };
            routedock_core::singbox::rulesets::refresh_in(
                &dir,
                &running,
                &routedock_core::singbox::rulesets::http_get,
                &warn,
            );
            let _ = tx.send(Msg::Work(Box::new(|c: &mut Controller| c.rulesets_busy = false)));
        });
    }

    fn on_sub_updated(&mut self, id: &str, result: Result<(Map<String, Value>, String), String>) {
        self.sub_busy.remove(id);
        let Some(name) = graph::find(&self.graph, id)
            .filter(|(k, _)| *k == "outbound")
            .map(|(_, n)| n["name"].as_str().unwrap_or("").to_string())
        else {
            return;
        };
        let (fields, note) = match result {
            Ok(x) => x,
            Err(e) => {
                let msg = tr("Subscription '{name}' could not be updated: {note}")
                    .replace("{name}", &name)
                    .replace("{note}", &e);
                self.app_log(Level::Warn, &msg);
                return;
            }
        };
        let mut same = false;
        for n in self.graph.get_mut("outbounds").and_then(Value::as_array_mut).into_iter().flatten() {
            if n["id"] == json!(id) {
                same = n["outbound"]["sub_servers"] == fields["sub_servers"];
                for (k, v) in &fields {
                    if !same || routedock_core::subscription::INFO_FIELDS.contains(&k.as_str()) {
                        n["outbound"][k] = v.clone();
                    }
                }
            }
        }
        self.undo_quiet = true;
        if same {
            self.save();
        } else {
            let msg = tr("Subscription '{name}' updated: {note}").replace("{name}", &name).replace("{note}", &note);
            self.app_log(Level::Setting, &msg);
            self.graph_changed();
        }
        self.undo_quiet = false;
    }

    /// a canvas edit from the window
    fn edit(&mut self, cmd: &str, v: &Value) {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let n = |k: &str| v[k].as_u64().unwrap_or(0) as usize;
        let f = |k: &str| v[k].as_f64().unwrap_or(0.0);
        if !self.can_save {
            self.broadcast(&json!({"ev": "error", "message": tr("Save failed")}));
            self.send_canvas();
            return;
        }
        let result = match cmd {
            "move" => {
                for m in v["blocks"].as_array().into_iter().flatten() {
                    let key = m["key"].as_str().unwrap_or("");
                    edit::move_block(
                        &mut self.graph,
                        key,
                        m["x"].as_f64().unwrap_or(0.0),
                        m["y"].as_f64().unwrap_or(0.0),
                    );
                }
                for l in v["lines"].as_array().into_iter().flatten() {
                    lines::edit(&mut self.graph, l);
                }
                // positions only: saved (the window already shows them)
                self.rebuild();
                self.save();
                return;
            }
            // a link's own shape and the points it bends at, or the shape of the board's (the window shows them)
            "line" | "line_shape" => {
                let changed = match cmd {
                    "line" => lines::edit(&mut self.graph, v),
                    _ => lines::set_board_shape(&mut self.graph, &s("shape")),
                };
                if changed {
                    self.rebuild();
                    self.save();
                }
                return;
            }
            "connect" => {
                let r = edit::connect(&mut self.graph, &s("from"), n("out"), &s("to"), n("in"));
                if r.is_ok()
                    && s("from") == "pc"
                    && let Some(Err(e)) = graph::find(&self.graph, &s("to"))
                        .map(|(_, b)| routedock_core::platform::system_proxy_server(&b["inbound"]))
                {
                    self.broadcast(&json!({"ev": "error", "message": format!("{}: {e}", tr("PC (system proxy)"))}));
                }
                // (a link moved to another pin keeps its shape)
                if r.is_ok() {
                    lines::edit(&mut self.graph, v);
                }
                r
            }
            "disconnect" => edit::disconnect(&mut self.graph, &s("from"), n("out"), &s("to"), n("in")),
            "lane_map" => {
                let out = v["out"].as_u64().map(|x| x as usize);
                match edit::set_lane_map(&mut self.graph, &s("id"), n("in"), out) {
                    Ok(false) => return,
                    r => r.map(|_| ()),
                }
            }
            "delete" => {
                // selected links are cut first (a refused one is skipped), then the selected blocks deleted
                for l in v["links"].as_array().into_iter().flatten() {
                    let s = |k: &str| l[k].as_str().unwrap_or("").to_string();
                    let n = |k: &str| l[k].as_u64().unwrap_or(0) as usize;
                    let _ = edit::disconnect(&mut self.graph, &s("from"), n("out"), &s("to"), n("in"));
                }
                for k in v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    edit::delete(&mut self.graph, k);
                }
                Ok(())
            }
            "duplicate" => {
                let keys: Vec<&str> = v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                if edit::duplicate(&mut self.graph, &keys).is_empty() {
                    return;
                }
                Ok(())
            }
            // a wireless pair's number (its key is "number:<id>")
            "rename" if s("key").starts_with("number:") => {
                match edit::set_wireless_number(&mut self.graph, &s("key")["number:".len()..], &s("name")) {
                    Ok(true) => Ok(()),
                    Ok(false) => return,
                    Err(e) => Err(format!("{}\n{e}", tr("Cannot change the number"))),
                }
            }
            // a pass-through lane's name (its key is "lane:<relay id>:<inputs|outputs>:<index>")
            "rename" if s("key").starts_with("lane:") => {
                let key = s("key");
                let mut it = key["lane:".len()..].splitn(3, ':');
                let (rid, side, i) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
                let side = if side == "outputs" { "outputs" } else { "inputs" };
                if !edit::rename_lane(&mut self.graph, rid, side, i.parse().unwrap_or(usize::MAX), &s("name")) {
                    self.send_canvas();
                    return;
                }
                Ok(())
            }
            // a group port's name (it may repeat)
            "rename" if edit::port_of(&self.graph, &s("key")).is_some() => {
                if !edit::set_port_name(&mut self.graph, &s("key"), &s("name")) {
                    self.send_canvas();
                    return;
                }
                Ok(())
            }
            // a canvas group's title (its key is "group:<id>")
            "rename" if s("key").starts_with("group:") => {
                if !edit::rename_group(&mut self.graph, &s("key")["group:".len()..], &s("name")) {
                    self.send_canvas();
                    return;
                }
                Ok(())
            }
            // canvas groups: a box around blocks (display only)
            "group" => {
                let keys: Vec<String> =
                    v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
                let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
                let Some(gid) = edit::group_blocks(&mut self.graph, &refs) else {
                    self.broadcast(&json!({"ev": "error", "message": tr("Select two blocks or more")}));
                    return;
                };
                self.auto_ports(&gid);
                Ok(())
            }
            // a port added to a group's edge (from its header): "in" / "out", where the window placed it
            "group_port_add" => {
                if edit::add_group_port(&mut self.graph, &s("id"), &s("side"), f("x"), f("y")).is_none() {
                    return;
                }
                Ok(())
            }
            // blocks' fill colour ("" = by kind)
            "fill" => {
                let keys: Vec<String> =
                    v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
                let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
                if !edit::set_fill(&mut self.graph, &refs, &s("color")) {
                    return;
                }
                Ok(())
            }
            // a block dropped onto a group's box
            "group_add" => {
                if !edit::add_to_group(&mut self.graph, &s("id"), &s("key")) {
                    return;
                }
                self.auto_ports(&s("id"));
                Ok(())
            }
            // blocks dragged out of their group, or taken out from the menu
            "group_remove" => {
                let keys: Vec<&str> = v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                if !edit::take_from_groups(&mut self.graph, &keys) {
                    return;
                }
                Ok(())
            }
            "ungroup" | "group_delete" | "group_color" | "group_collapse" => {
                let id = s("id");
                let changed = match cmd {
                    "ungroup" => edit::ungroup(&mut self.graph, &id),
                    "group_delete" => edit::delete_group(&mut self.graph, &id),
                    "group_color" => edit::set_group_color(&mut self.graph, &id, &s("color")),
                    _ => edit::set_group_collapsed(&mut self.graph, &id, v["collapsed"] == json!(true)),
                };
                if !changed {
                    return;
                }
                Ok(())
            }
            "rename" => match edit::rename(&mut self.graph, &s("key"), &s("name")) {
                Some(name) => {
                    self.app_log(Level::Setting, &tr("Saved card '{name}'").replace("{name}", &name));
                    Ok(())
                }
                None => {
                    // nothing to change: the window shows the saved title again
                    self.send_canvas();
                    return;
                }
            },
            "add" => {
                edit::add(&mut self.graph, v["kind"].as_i64().unwrap_or(2) as i32, f("x"), f("y"));
                Ok(())
            }
            // a block's colour, or one router output's ("out" = rule id / "default"); "" = automatic
            "color" => {
                let key = s("key");
                let changed = match v["out"].as_str() {
                    Some(out) => {
                        routedock_core::colors::output_color(&self.graph, &key, out) != s("color")
                            && routedock_core::colors::set_output_color(&mut self.graph, &key, out, &s("color"))
                    }
                    None => routedock_core::colors::set_color(
                        &mut self.graph,
                        key.strip_suffix("/out").unwrap_or(&key),
                        &s("color"),
                    ),
                };
                if !changed {
                    return;
                }
                Ok(())
            }
            _ => return,
        };
        match result {
            Ok(()) => self.graph_changed(),
            Err(msg) => {
                self.broadcast(&json!({"ev": "error", "message": msg}));
                self.send_canvas(); // the refused link disappears again
            }
        }
    }

    /// the profiles for the window: {list, current}
    fn profiles_json(&self) -> Value {
        json!({"list": routedock_core::profiles::list(&routedock_core::profiles::dir_of(&self.config_path)),
            "current": self.glob["profile"]})
    }

    /// the name of the profile the board is ("" = none)
    fn current_profile(&self) -> String {
        self.glob["profile"].as_str().unwrap_or("").to_string()
    }

    /// tell the windows the profiles and the current one
    fn send_profiles(&mut self) {
        let p = self.profiles_json();
        self.broadcast(&json!({"ev": "profiles", "profiles": p}));
    }

    /// Save the board as a profile, switch to one (the board it leaves saved into its own profile first, the new
    /// board's autostart cards started), or delete one
    pub fn profile_command(&mut self, cmd: &str, name: &str) -> Result<(), String> {
        use routedock_core::profiles;
        let dir = profiles::dir_of(&self.config_path);
        let name = profiles::clean_name(name).ok_or_else(|| tr("A profile needs a name"))?;
        let current = self.current_profile();
        let graph = Value::Object(self.graph.clone());
        let msg = match cmd {
            "profile_save" => {
                profiles::save(&dir, &name, &graph)
                    .map_err(|e| format!("{}: {e}", tr("Could not save the profile")))?;
                self.glob.insert("profile".into(), json!(name));
                tr("Saved profile '{name}'").replace("{name}", &name)
            }
            "profile_load" => {
                let (loaded, notes) = profiles::load_noted(&dir, &name)
                    .ok_or_else(|| tr("There is no profile '{name}'").replace("{name}", &name))?;
                if !current.is_empty()
                    && current != name
                    && let Err(e) = profiles::save(&dir, &current, &graph)
                {
                    self.app_log(Level::Warn, &format!("{}: {e}", tr("Could not save the profile")));
                }
                self.graph = graph::validate(&loaded);
                self.glob.insert("profile".into(), json!(name));
                *self.shared_glob.locked() = self.glob.clone();
                self.switched_from = (current != name).then_some(current);
                self.graph_changed();
                self.switched_from = None;
                self.warn_undecryptable(&notes);
                for p in self.proxies.clone() {
                    let id = p["id"].as_str().unwrap_or("");
                    if p["autostart"] == json!(true)
                        && matches!(self.manager.state(id), State::Stopped | State::Error(_))
                    {
                        let _ = self.manager.start(&p, &self.glob);
                    }
                }
                tr("Switched to profile '{name}'").replace("{name}", &name)
            }
            _ => {
                if !profiles::delete(&dir, &name) {
                    return Err(tr("There is no profile '{name}'").replace("{name}", &name));
                }
                if current == name {
                    self.glob.insert("profile".into(), json!(""));
                }
                // (undo does not bring the name back, even if another board is saved under it later)
                for step in self.undo.iter_mut().chain(&mut self.redo) {
                    if step.profile.as_deref() == Some(name.as_str()) {
                        step.profile = Some(String::new());
                    }
                }
                tr("Deleted profile '{name}'").replace("{name}", &name)
            }
        };
        *self.shared_glob.locked() = self.glob.clone();
        self.save();
        self.app_log(Level::Setting, &msg);
        self.broadcast(&json!({"ev": "info", "message": msg}));
        self.send_profiles();
        Ok(())
    }

    /// the first-run guide: not answered yet and nothing on the board
    fn welcome_due(&self) -> bool {
        let empty = |k: &str| self.graph.get(k).and_then(Value::as_array).is_none_or(|a| a.is_empty());
        // (not while the settings are still sealed: nothing is known of them yet)
        (!self.lock.enabled || self.lock.data_open)
            && self.glob["welcome_done"] != json!(true)
            && empty("inbounds")
            && empty("outbounds")
            && empty("routers")
    }

    /// A canvas note: {op: "move" (x, y) | "text" (text) | "delete", id}. Saved; only a deletion redraws the canvas
    /// (the window already shows a move or what was typed)
    fn note(&mut self, v: &Value) {
        let id = v["id"].as_str().unwrap_or("");
        let Some(notes) = self.graph.get_mut("notes").and_then(Value::as_array_mut) else { return };
        let Some(at) = notes.iter().position(|n| n["id"] == json!(id)) else { return };
        match v["op"].as_str().unwrap_or("") {
            "move" => {
                notes[at]["x"] = json!(v["x"].as_f64().unwrap_or(0.0));
                notes[at]["y"] = json!(v["y"].as_f64().unwrap_or(0.0));
            }
            "text" => {
                notes[at]["text"] = json!(v["text"].as_str().unwrap_or("").chars().take(4000).collect::<String>())
            }
            "delete" => {
                notes.remove(at);
                if notes.is_empty() {
                    self.graph.remove("notes");
                }
                self.save();
                self.send_canvas();
                return;
            }
            _ => return,
        }
        self.save();
    }

    /// A new block from the canvas's menus or toolbar: {"what": "inbound" | "outbound" | "router" | "if" | "relay" |
    /// "wireless" | "link", "type", "text" (a share link), "x", "y"}; older form {"kind"}. Returns the block to open
    /// in the editor, if any.
    fn add_block(&mut self, v: &Value) -> Option<String> {
        let f = |k: &str| v[k].as_f64().unwrap_or(0.0);
        let (x, y) = (f("x"), f("y"));
        let what = v["what"].as_str().unwrap_or("");
        let t = v["type"].as_str().unwrap_or("");
        let mut open = None;
        let id = match what {
            "inbound" if routedock_core::config::INBOUND_TYPES.contains(&t) => {
                edit::add_inbound(&mut self.graph, t, x, y)
            }
            "outbound" if routedock_core::config::OUTBOUND_TYPES.contains(&t) => {
                let id = edit::add_outbound(&mut self.graph, t, None, None, x, y);
                if t != "direct" {
                    open = Some(id.clone());
                }
                id
            }
            "router" | "if" => {
                let id = edit::add_router(&mut self.graph, what, x, y);
                open = Some(id.clone());
                id
            }
            "relay" => edit::add_relay(&mut self.graph, x, y),
            "dns" => {
                let id = edit::add_dns(&mut self.graph, x, y);
                open = Some(id.clone());
                id
            }
            // the list page's "New card": an inbound (and its outbound); the outbound opens, else the inbound
            "template" => {
                let (id, fresh) = edit::add_template(&mut self.graph, v["index"].as_u64().unwrap_or(0) as usize)?;
                let name = graph::find(&self.graph, &id).map(|(_, n)| name_of(n)).unwrap_or_default();
                self.app_log(Level::Setting, &tr("Created card '{name}'").replace("{name}", &name));
                self.graph_changed();
                return Some(fresh.unwrap_or(id));
            }
            "wireless" => edit::add_wireless(&mut self.graph, x, y),
            "link" => match routedock_core::links::parse(v["text"].as_str().unwrap_or("").trim()) {
                Ok((fields, name)) => {
                    let id = edit::add_outbound(&mut self.graph, "", Some(&fields), Some(&name), x, y);
                    open = Some(id.clone());
                    id
                }
                Err(e) => {
                    // (Python `add_from_link`'s message)
                    let msg = format!(
                        "{}: {e}\n{}",
                        tr("Cannot use the clipboard"),
                        tr(
                            "Copy a share link first (vless://, vmess://, trojan://, anytls://, tuic://, ss://, hysteria2://, socks:// or http(s)://)"
                        )
                    );
                    self.broadcast(&json!({"ev": "error", "message": msg}));
                    return None;
                }
            },
            "" => edit::add(&mut self.graph, v["kind"].as_i64().unwrap_or(2) as i32, x, y),
            // a canvas note where the menu was opened
            "note" => {
                let note = json!({"id": routedock_core::ids::new_id(), "x": x, "y": y, "text": ""});
                self.graph.entry("notes").or_insert_with(|| json!([])).as_array_mut()?.push(note);
                self.save();
                self.send_canvas();
                return None;
            }
            // a whole Clash / sing-box config file (its text, its file name) as blocks, from where the menu was
            "import" => {
                let text = v["text"].as_str().unwrap_or("").to_string();
                match self.import_config(&text, v["name"].as_str().unwrap_or(""), x, y) {
                    Ok(msg) => self.broadcast(&json!({"ev": "info", "message": msg})),
                    Err(e) => self.broadcast(&json!({"ev": "error", "message": e})),
                }
                return None;
            }
            // a saved snippet, its top-left corner where the menu was opened
            "snippet" => {
                let list = routedock_core::snippets::load(&self.snippets_path());
                let s = list.get(t.parse::<usize>().unwrap_or(usize::MAX))?;
                if routedock_core::snippets::insert(&mut self.graph, s, x, y).is_empty() {
                    return None;
                }
                let name = s["name"].as_str().unwrap_or("");
                self.app_log(Level::Setting, &tr("Inserted snippet '{name}'").replace("{name}", name));
                self.graph_changed();
                return None;
            }
            _ => return None,
        };
        // (a wireless pair is named by its number: Python `graph.wireless_label`)
        let name: Option<String> = graph::find(&self.graph, &id).map(|(_, n)| {
            if n["wireless"] == json!(true) {
                tr("Wireless {name}").replace("{name}", &format!("#{}", n["number"].as_i64().unwrap_or(0)))
            } else {
                name_of(n)
            }
        });
        if let Some(name) = name {
            self.app_log(Level::Setting, &tr("Created block '{name}'").replace("{name}", &name));
        }
        self.graph_changed();
        open
    }

    /// An entry of a block's right-click menu (`edit::block_menu`) chosen: {"key", "action"}
    fn node_action(&mut self, n: u64, v: &Value) {
        let key = v["key"].as_str().unwrap_or("").to_string();
        let action = v["action"].as_str().unwrap_or("").to_string();
        let (bid, _) = key.split_once("/out").map(|(b, _)| (b.to_string(), true)).unwrap_or((key.clone(), false));
        let changed = match action.as_str() {
            "edit" => {
                self.on_command(n, &json!({"cmd": "edit_open", "id": key}));
                return;
            }
            "toggle" => {
                self.toggle(&bid);
                return;
            }
            "pac" => {
                let url =
                    self.proxy(&bid).and_then(|p| routedock_core::pac::pac_url(&p["inbound"])).unwrap_or_default();
                self.send_to(n, &json!({"ev": "show_text", "title": "", "text": url}));
                return;
            }
            "copy" | "qr" => {
                self.on_command(n, &json!({"cmd": "copy_client", "id": bid, "qr": action == "qr"}));
                return;
            }
            "firewall.allow" => {
                self.firewall_allow(Some(&bid));
                return;
            }
            "pc" => {
                self.edit("connect", &json!({"from": "pc", "out": 0, "to": bid, "in": 0}));
                return;
            }
            "pc.restore" | "pc.off" => {
                let cmd = if action == "pc.off" { "pc_off" } else { "pc_restore" };
                self.platform_command(&json!({"cmd": cmd}));
                return;
            }
            "latency" => {
                self.test_latency(&[bid]);
                return;
            }
            "speed" => {
                self.test_speed(n, format!("exit:{bid}"));
                return;
            }
            "exit_ip" => {
                self.check_exit(n, bid.to_string());
                return;
            }
            "duplicate" | "delete" => {
                self.edit(&action, &json!({"keys": [key]}));
                return;
            }
            "disconnect" => match graph::find(&self.graph, &bid).map(|(k, _)| k) {
                Some("inbound") => edit::set_target(&mut self.graph, &bid, None).is_ok(),
                Some("outbound") => edit::set_via(&mut self.graph, &bid, None).is_ok(),
                _ => false,
            },
            "cut" => edit::cut_links(&mut self.graph, &key),
            "wireless.repair" => edit::repair_wireless(&mut self.graph, &bid),
            a if a.starts_with("lane.add.") => edit::add_lane(&mut self.graph, &bid, &a["lane.add.".len()..]),
            "lane.mode.straight" => edit::set_relay_routed(&mut self.graph, &bid, false),
            "lane.mode.routed" => edit::set_relay_routed(&mut self.graph, &bid, true),
            "relay.fold" => edit::set_relay_folded(&mut self.graph, &bid, true),
            "relay.open" => edit::set_relay_folded(&mut self.graph, &bid, false),
            a if a.starts_with("lane.del.") => edit::remove_lane(&mut self.graph, &bid, &a["lane.del.".len()..]),
            a if a.starts_with("member.") => {
                self.platform_command(&json!({"cmd": "select_member", "group": bid, "member": &a["member.".len()..]}));
                return;
            }
            _ => false,
        };
        if changed {
            self.graph_changed();
        }
    }

    /// Every link crossing group gid's edge gets a port (Rust app only): links into one inner input share a port,
    /// named after the block inside; a link that cannot run through a pass-through (an outbound's via, a group
    /// outbound's member) stays as it is.
    fn auto_ports(&mut self, gid: &str) {
        self.rebuild();
        let Some(row) =
            self.graph.get("groups").and_then(Value::as_array).and_then(|a| a.iter().find(|x| x["id"] == json!(gid)))
        else {
            return;
        };
        let strs = |v: &Value| -> HashSet<String> {
            v.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
        };
        let members = strs(&row["members"]);
        let mut ports = strs(&row["ports"]["in"]);
        ports.extend(strs(&row["ports"]["out"]));
        let inside = |k: &str| members.contains(k) || ports.contains(k);
        let node = |k: &str| self.view.nodes.iter().find(|n| n.key == k);
        let inner: Vec<&canvas::Node> = self.view.nodes.iter().filter(|n| members.contains(&n.key)).collect();
        if inner.is_empty() {
            return;
        }
        let x0 = inner.iter().map(|n| n.x).fold(f64::MAX, f64::min);
        let x1 = inner
            .iter()
            .map(|n| {
                n.x + if n.kind == 1 {
                    280.0
                } else if n.open {
                    400.0
                } else {
                    260.0
                }
            })
            .fold(f64::MIN, f64::max);
        // (inner input -> outside sources), (inner output -> outside input)
        let mut incoming: Vec<(PortRef, Vec<PortRef>)> = vec![];
        let mut outgoing: Vec<(PortRef, PortRef)> = vec![];
        for l in &self.view.links {
            let (a, b) = (inside(&l.from), inside(&l.to));
            if !a && b && !ports.contains(&l.to) {
                let k = (l.to.clone(), l.inp);
                match incoming.iter_mut().find(|(t, _)| *t == k) {
                    Some((_, srcs)) => srcs.push((l.from.clone(), l.out)),
                    None => incoming.push((k, vec![(l.from.clone(), l.out)])),
                }
            } else if a && !b && !ports.contains(&l.from) {
                outgoing.push(((l.from.clone(), l.out), (l.to.clone(), l.inp)));
            }
        }
        // a port's name: the inner block, and its port when it has several
        let label = |key: &str, k: usize, input: bool| -> String {
            let Some(n) = node(key) else { return String::new() };
            let (count, labels) = if input { (n.ins, &n.in_labels) } else { (n.outs, &n.out_labels) };
            match labels.get(k).filter(|_| count > 1) {
                Some(l) => format!("{}: {l}", n.title),
                None => n.title.clone(),
            }
        };
        let todo: Vec<(&str, PortRef, Vec<PortRef>, PortRef)> = incoming
            .into_iter()
            .map(|(to, srcs)| ("in", to.clone(), srcs, to))
            .chain(outgoing.into_iter().map(|(from, to)| ("out", from.clone(), vec![from], to)))
            .collect();
        // the input ports take the blocks' place on the left (the blocks move right to make room), so the group's
        // box does not grow over what feeds it; the output ports go right of the blocks
        let positions: Vec<(String, f64, f64)> = inner.iter().map(|n| (n.key.clone(), n.x, n.y)).collect();
        let mut shift = 0.0;
        for (side, (key, k), srcs, (to, inp)) in todo {
            let name = label(&key, k, side == "in");
            let y = node(&key).map_or(0.0, |n| n.y) + 56.0 + k as f64 * 28.0;
            let x = if side == "in" { x0 } else { x1 + shift + 60.0 };
            if side == "in" && shift == 0.0 {
                shift = 240.0;
                for (key, x, y) in &positions {
                    edit::move_block(&mut self.graph, key, x + shift, *y);
                }
                // (the links between them bend where they did)
                for l in &self.view.links {
                    if !l.points.is_empty() && members.contains(&l.from) && members.contains(&l.to) {
                        let points: Vec<_> = l.points.iter().map(|p| (p.0 + shift, p.1)).collect();
                        let ends = (l.from.as_str(), l.out, l.to.as_str(), l.inp);
                        lines::set(&mut self.graph, ends, &json!({"points": points}));
                    }
                }
            }
            let before = self.graph.clone();
            let Some(p) = edit::add_group_port(&mut self.graph, gid, side, x, y) else { continue };
            if !name.is_empty() {
                edit::set_port_name(&mut self.graph, &p, &name);
            }
            let ok = srcs.iter().all(|(f, o)| edit::connect(&mut self.graph, f, *o, &p, 0).is_ok())
                && edit::connect(&mut self.graph, &p, 0, &to, inp).is_ok();
            if !ok {
                self.graph = before;
                continue;
            }
            // (the part outside goes the way the whole link did)
            for (f, o) in &srcs {
                let was = (f.as_str(), *o, to.as_str(), inp);
                let now =
                    if side == "in" { (f.as_str(), *o, p.as_str(), 0) } else { (p.as_str(), 0, to.as_str(), inp) };
                lines::carry(&before, was, &mut self.graph, now);
            }
        }
    }

    fn proxy(&self, id: &str) -> Option<&Value> {
        self.proxies.iter().find(|p| p["id"] == json!(id))
    }

    fn card_json(&self, p: &Value) -> Value {
        let id = p["id"].as_str().unwrap_or("");
        let st = self.manager.state(id);
        let error = if let State::Error(m) = &st { m.clone() } else { String::new() };
        json!({
            "id": id, "name": p["name"], "summary": manager::summary(p), "state": state_name(&st), "error": error,
            "autostart": p["autostart"], "auto_restart": p["auto_restart"],
        })
    }

    fn publish_cards(&self) {
        let pc = self.graph["pc"]["inbound"].as_str().and_then(|id| self.proxy(id)).map(name_of);
        *self.pc_card.locked() = pc;
        let list = |k: &str| self.graph.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
        let st = |v: &Value| v.as_str().unwrap_or("").to_string();
        let switches = list("routers")
            .iter()
            .filter(|r| r["style"] == json!("if") && r["switch"] == json!(true))
            .map(|r| (st(&r["id"]), st(&r["name"]), r["switch_on"] == json!(true)))
            .collect();
        let groups = list("outbounds")
            .iter()
            .filter(|n| n["outbound"]["type"] == json!("group") && n["outbound"]["group_mode"] == json!("select"))
            .filter_map(|n| {
                let members: Vec<(String, String)> = n["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| m.as_str())
                    .filter_map(|m| graph::find(&self.graph, m).map(|(_, b)| (m.to_string(), st(&b["name"]))))
                    .collect();
                let first = members.first()?.0.clone();
                let sel = st(&n["outbound"]["group_selected"]);
                let cur = if members.iter().any(|(m, _)| *m == sel) { sel } else { first };
                Some((st(&n["id"]), st(&n["name"]), members, cur))
            })
            .collect();
        *self.quick.locked() = Quick { switches, groups, app_on: self.app_on };
        *self.cards.locked() = self
            .proxies
            .iter()
            .map(|p| CardInfo {
                id: p["id"].as_str().unwrap_or("").into(),
                name: p["name"].as_str().unwrap_or("").into(),
                state: self.manager.state(p["id"].as_str().unwrap_or("")),
                autostart: p["autostart"] == json!(true),
            })
            .collect();
    }

    /// a window is open (the status panel does not count)
    fn has_window(&self) -> bool {
        self.clients.values().any(|c| c.ready && !c.panel)
    }

    /// what a window is sent first (and again when the app lock opens the settings); `logs`: the recent log lines
    fn window_hello(&self, logs: bool) -> Value {
        let cards: Vec<Value> = self.proxies.iter().map(|p| self.card_json(p)).collect();
        let skip = self.logs.len().saturating_sub(LOG_SEND);
        let logs: Vec<Value> = if logs { self.logs.iter().skip(skip).map(entry_json).collect() } else { vec![] };
        let canvas = self.canvas_json();
        json!({"ev": "hello", "language": self.glob["language"], "tech_terms": self.glob["tech_terms"], "cards": cards, "logs": logs, "stats": self.stats_json(), "canvas": canvas, "undo": !self.undo.is_empty(), "redo": !self.redo.is_empty(),
            "add_menu": self.add_menu_json(), "welcome": self.welcome_due(), "profiles": self.profiles_json(),
            "settings": self.settings_json(), "latency": self.latency_json(),
            "history": self.stat_history_json(), "conn": self.conn_sites_json(), "about": self.about_json(),
            "update": self.update_json(), "lock": self.lock_json()})
    }

    /// what the tray's status panel is sent first
    fn panel_hello(&self) -> Value {
        json!({"ev": "hello", "language": self.glob["language"], "tech_terms": self.glob["tech_terms"], "settings": self.settings_json(),
            "state": self.panel_json(), "history": self.stat_hist.get("").map(|h| h.iter().map(|(u, d)| [*u, *d]).collect::<Vec<_>>()).unwrap_or_default(),
            "lock": self.lock_json()})
    }

    /// the settings were read after the app lock opened: every window and panel starts over with them
    fn resend_hello(&mut self) {
        let window = self.window_hello(false);
        let panel = self.panel_hello();
        let ids: Vec<(u64, bool)> = self.clients.iter().filter(|(_, c)| c.ready).map(|(n, c)| (*n, c.panel)).collect();
        for (n, is_panel) in ids {
            // (routedock-ctl clients are panels that ask for nothing: a hello does them no harm)
            self.send_to(n, if is_panel { &panel } else { &window });
        }
    }

    /// what the tray's status panel shows: RouteDock's switch, the cards, the rates and connections, the switch
    /// blocks and the groups picked by hand
    fn panel_json(&self) -> Value {
        let (mut running, mut errors) = (0, 0);
        for p in &self.proxies {
            match self.manager.state(p["id"].as_str().unwrap_or("")) {
                State::Running | State::Starting => running += 1,
                State::Error(_) => errors += 1,
                State::Stopped => {}
            }
        }
        let all = &self.stats_json()[""];
        let rate = &self.panel_point["cards"][""];
        let q = self.quick.locked().clone();
        let switches: Vec<Value> =
            q.switches.iter().map(|(id, name, on)| json!({"id": id, "name": name, "on": on})).collect();
        let groups: Vec<Value> = q
            .groups
            .iter()
            .map(|(id, name, members, cur)| {
                let members: Vec<Value> = members.iter().map(|(m, n)| json!({"id": m, "name": n})).collect();
                json!({"id": id, "name": name, "members": members, "current": cur})
            })
            .collect();
        json!({"app_on": self.app_on, "running": running, "errors": errors, "total": self.proxies.len(),
            "up": rate[0].as_f64().unwrap_or(0.0), "down": rate[1].as_f64().unwrap_or(0.0),
            "tcp": all["tcp"], "udp": all["udp"], "switches": switches, "groups": groups,
            // (the app lock: the switches hidden behind the tray's own unlock)
            "locked": self.tray_locked()})
    }

    /// the state to every status panel that is open
    fn send_panels(&mut self) {
        if !self.clients.values().any(|c| c.ready && c.panel) {
            return;
        }
        let msg = json!({"ev": "panel", "state": self.panel_json()});
        let mut gone = vec![];
        for (id, c) in self.clients.iter_mut().filter(|(_, c)| c.ready && c.panel) {
            if ipc::send(&mut c.stream, &msg).is_err() {
                gone.push(*id);
            }
        }
        for id in gone {
            self.clients.remove(&id);
        }
    }

    fn broadcast(&mut self, v: &Value) {
        // (a status panel only follows the settings, the language and the lock, and closes with the windows)
        let panel_too = matches!(v["ev"].as_str(), Some("settings" | "language" | "close_window" | "lock"));
        let mut gone = vec![];
        for (id, c) in self.clients.iter_mut().filter(|(_, c)| c.ready && (panel_too || !c.panel)) {
            if ipc::send(&mut c.stream, v).is_err() {
                gone.push(*id);
            }
        }
        for id in gone {
            self.clients.remove(&id);
        }
    }

    fn run(mut self, rx: Receiver<Msg>) {
        while let Ok(m) = rx.recv() {
            match m {
                Msg::Status(id, st) => {
                    self.on_status(&id, st);
                    self.update_subserve();
                }
                Msg::Log(e) => self.add_log(e),
                Msg::Client(n, s) => self.on_client(n, s),
                Msg::Command(n, v) => {
                    self.on_command(n, &v);
                    // a status panel's switch or pick: its new state right away
                    if v["cmd"] != json!("hello") && self.clients.get(&n).is_some_and(|c| c.panel) {
                        self.send_panels();
                    }
                }
                Msg::ClientGone(n) => {
                    let window = self.clients.remove(&n).is_some_and(|c| c.ready && !c.panel);
                    self.lock.forget(n);
                    if window {
                        self.lock_window_closed();
                    }
                }
                Msg::Tick => self.on_tick(),
                Msg::Work(f) => f(&mut self),
                // (the tray's menu and hotkeys: not while the app lock is closed)
                Msg::Toggle(id) => {
                    if self.lock_allows_tray() {
                        self.toggle(&id)
                    }
                }
                Msg::StopAll => {
                    if self.lock_allows_tray() {
                        self.stop_all()
                    }
                }
                Msg::Tray(v) => {
                    if self.lock_allows_tray() {
                        self.platform_command(&v)
                    }
                }
                Msg::Quit(done) => {
                    self.restart_at.clear();
                    self.manager.stop_all(Duration::from_secs(10), &tr("RouteDock is quitting"));
                    // (handed over: the next copy carries on with the system proxy as it is)
                    if self.graph["pc"]["applied"] == json!(true) && !self.handing_off {
                        self.pc_restore_backup();
                        self.app_log(Level::Setting, &tr("System proxy restored to the previous settings"));
                        self.save();
                    }
                    // (handed over: the next copy writes the marker again and starts its own guard)
                    if self.handing_off {
                        routedock_core::pcguard::disarm(&self.pc_marker());
                    }
                    if let Some(g) = self.pc_guard.take() {
                        g.finish(Duration::from_secs(2));
                    }
                    crate::ctl::unpublish(&self.config_path, &self.token);
                    // (the app lock's keys go with it)
                    routedock_core::lock::set_open(None);
                    let _ = self.usage.save(&self.config_path.with_file_name("usage.json"));
                    // (their ports are free once this has quit: the next controller opens them again)
                    self.webui = None;
                    self.subserve = None;
                    let _ = done.send(());
                    break;
                }
            }
            // one message, one undo step (Python: one turn of the event loop)
            self.undo_open = false;
        }
    }

    fn on_client(&mut self, n: u64, s: TcpStream) {
        // (a window says hello within seconds; anything else on this port is cut off before it costs much)
        if self.clients.values().filter(|c| !c.ready).count() >= 4 {
            let _ = s.shutdown(std::net::Shutdown::Both);
            return;
        }
        let Ok(reader) = routedock_core::net::clone_stream(&s) else { return };
        let tx = self.tx.clone();
        let token = self.token.clone();
        std::thread::spawn(move || {
            let _ = reader.set_read_timeout(Some(Duration::from_secs(10)));
            let mut msgs = ipc::messages(reader);
            msgs.max = ipc::HELLO_MAX_LINE;
            let hello = msgs
                .next()
                .filter(|v| v["cmd"] == json!("hello") && ipc::same(v["token"].as_str().unwrap_or(""), &token));
            let Some(hello) = hello else {
                let _ = msgs.stream().shutdown(std::net::Shutdown::Both);
                let _ = tx.send(Msg::ClientGone(n));
                return;
            };
            // (on the handle being read: on Windows clearing it on a clone does not reach this one, and a window
            // that sends nothing for a while would be cut off)
            let _ = msgs.stream().set_read_timeout(None);
            msgs.max = ipc::MAX_LINE;
            for v in std::iter::once(hello).chain(msgs) {
                if tx.send(Msg::Command(n, v)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Msg::ClientGone(n));
        });
        self.clients.insert(n, Client { stream: s, ready: false, panel: false });
    }

    fn on_command(&mut self, n: u64, v: &Value) {
        let cmd = v["cmd"].as_str().unwrap_or("");
        let ready = self.clients.get(&n).is_some_and(|c| c.ready);
        if !ready {
            if cmd == "hello" && ipc::same(v["token"].as_str().unwrap_or(""), &self.token) && v["ctl"] == json!(true) {
                // `routedock-ctl`: a bare hello; it follows nothing (as a status panel: few events)
                if let Some(c) = self.clients.get_mut(&n) {
                    c.panel = true;
                    c.ready = ipc::send(&mut c.stream, &json!({"ev": "hello"})).is_ok();
                }
            } else if cmd == "hello"
                && ipc::same(v["token"].as_str().unwrap_or(""), &self.token)
                && v["panel"] == json!(true)
            {
                // the tray's status panel: a small hello
                let hello = self.panel_hello();
                if let Some(c) = self.clients.get_mut(&n) {
                    c.panel = true;
                    c.ready = ipc::send(&mut c.stream, &hello).is_ok();
                }
            } else if cmd == "hello" && ipc::same(v["token"].as_str().unwrap_or(""), &self.token) {
                self.lock_window_opens();
                let hello = self.window_hello(true);
                if let Some(c) = self.clients.get_mut(&n) {
                    c.ready = ipc::send(&mut c.stream, &hello).is_ok();
                }
            } else if let Some(c) = self.clients.remove(&n) {
                let _ = c.stream.shutdown(std::net::Shutdown::Both); // wrong token: drop it
            }
            return;
        }
        if cmd.starts_with("lock_") {
            self.lock_command(n, cmd, v);
            return;
        }
        if !self.lock_gate(n, cmd, v) {
            return;
        }
        let id = v["id"].as_str().unwrap_or("");
        match cmd {
            "start" => {
                if let Some(p) = self.proxy(id).cloned() {
                    self.restart_at.remove(id);
                    self.waiting_link.remove(id);
                    let _ = self.manager.start(&p, &self.glob);
                }
            }
            "stop" => {
                self.restart_at.remove(id);
                self.waiting_link.remove(id);
                self.forget_waiting(id);
                let _ = self.manager.stop_because(id, &tr("by the user"));
            }
            "toggle" => self.toggle(id),
            "stop_all" => self.stop_all(),
            "log_files_delete" => self.delete_log_files(),
            "backup" => self.backup(n, v["path"].as_str().unwrap_or("")),
            "restore" => self.restore(n, v["path"].as_str().unwrap_or("")),
            "backup_now" => {
                let what = v["what"].as_str().unwrap_or("");
                self.run_backups(what == "logs", what == "settings", true);
            }
            "route_of" => self.route_of(n, id, v["message"].as_str().unwrap_or("")),
            "rule_test" => self.rule_test(n, v),
            "link_check" => self.link_check(n, v),
            "usage_series" => self.usage_series(n, v),
            "connections" => self.connections(n),
            "close_connections" => self.close_connections(v),
            "ctl" => {
                let args: Vec<String> =
                    v["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
                let (ok, text) = self.ctl(&args);
                self.send_to(n, &json!({"ev": "ctl", "ok": ok, "text": text}));
            }
            // the log page's Clear: one card's lines ("" = all of them) are forgotten
            "log_clear" => {
                if id.is_empty() {
                    self.logs.clear();
                } else {
                    self.logs.retain(|e| e.proxy_id != id);
                }
            }
            // the address or link a client app needs for card `id` (Python `proxies.copy_url`)
            "copy_client" => {
                let url = self
                    .proxy(id)
                    .map(|p| routedock_core::links::client_url(p, &routedock_core::wg::local_lan_ip()))
                    .unwrap_or_default();
                let is = |t: &str| self.proxy(id).is_some_and(|p| p["inbound"]["type"] == t);
                let (tun, ovpn) = (is("tun"), is("openvpn"));
                let msg = if url.is_empty() {
                    let why = if tun {
                        tr("A TUN card captures apps on this PC directly; there is no address for clients")
                    } else {
                        tr("Nothing to copy")
                    };
                    json!({"ev": "error", "message": why})
                } else if v["qr"] == json!(true) && ovpn {
                    json!({"ev": "error", "message": tr("An OpenVPN config is too long for a QR code. Save the device's .ovpn file in the editor and open it on the device")})
                } else if v["qr"] == json!(true) {
                    let title = self.proxy(id).and_then(|p| p["name"].as_str()).unwrap_or("").to_string();
                    json!({"ev": "show_qr", "title": title, "text": url})
                } else {
                    json!({"ev": "show_text", "title": "", "text": url})
                };
                self.send_to(n, &msg);
            }
            "note" => self.note(v),
            c if c.starts_with("web_ui_") || c == "sub_serve_rotate" => {
                self.web_command(n, c, v);
            }
            "profile_save" | "profile_load" | "profile_delete" => {
                let r = self.profile_command(cmd, v["name"].as_str().unwrap_or(""));
                if let Err(e) = r {
                    self.send_to(n, &json!({"ev": "error", "message": e}));
                }
            }
            "wizard_info" => self.wizard_info(n),
            "wizard_make" => self.wizard_make(n, v),
            "welcome_done" => {
                self.glob.insert("welcome_done".into(), json!(true));
                *self.shared_glob.locked() = self.glob.clone();
                self.save();
            }
            // the Routines page: the routines as it has them (each change; the 3.12 rule text is taken too)
            "routines_save" => {
                use routedock_core::routines;
                let mut list: Vec<routines::Routine> = match v.get("routines") {
                    Some(r) => serde_json::from_value(r.clone()).unwrap_or_default(),
                    None => routines::from_legacy(v["text"].as_str().unwrap_or("")),
                };
                routines::ensure_ids(&mut list);
                let value = serde_json::to_value(&list).unwrap_or_default();
                if self.glob.get("routines") != Some(&value) {
                    self.glob.insert("routines".into(), value);
                    *self.shared_glob.locked() = self.glob.clone();
                    self.save();
                    // (the new routines act on the network as it is now)
                    self.run_routines(false);
                    self.send_settings();
                }
            }
            "canvas_minimap" => {
                self.glob.insert("canvas_minimap".into(), json!(v["on"] == json!(true)));
                *self.shared_glob.locked() = self.glob.clone();
                self.save();
            }
            "line" | "line_shape" | "move" | "connect" | "disconnect" | "lane_map" | "delete" | "duplicate"
            | "rename" | "color" | "fill" | "group" | "ungroup" | "group_delete" | "group_color" | "group_collapse"
            | "group_add" | "group_remove" | "group_port_add" => self.edit(cmd, v),
            "add" => {
                // (Python opens the editor for a new outbound other than Direct, and for a router / IF)
                if let Some(open) = self.add_block(v) {
                    self.on_command(n, &json!({"cmd": "edit_open", "id": open}));
                }
            }
            "node_action" => self.node_action(n, v),
            "snippet_save" | "snippet_delete" => self.snippet_command(cmd, v),
            "settings_save" => self.save_settings(v),
            "latency" => {
                let keys: Vec<String> =
                    v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
                self.test_latency(&keys);
            }
            "quit" => (self.hooks.quit)(),
            "update_check" => self.check_update(true),
            "update_download" => self.download_update(),
            // the failed update's button: the installer (the usual way), or a restart that finishes it
            "update_fallback" => match self.update.failure.take().map(|f| f.1).as_deref() {
                Some("setup") => {
                    self.update.no_in_place = true;
                    self.send_update();
                    if self.update.release.is_some() {
                        self.download_update();
                    } else {
                        self.update.setup_after_check = true;
                        self.check_update(false);
                    }
                }
                Some("restart") => (self.hooks.restart)(true),
                _ => self.send_update(),
            },
            "update_failure_seen" => {
                self.update.failure = None;
                self.send_update();
            }
            "update_cancel" => self.update.cancel.store(true, std::sync::atomic::Ordering::SeqCst),
            "update_install" => {
                let path = v["path"].as_str().unwrap_or("").to_string();
                self.install_update(&path);
            }
            "startup" | "startup_hidden" | "pc_off" | "pc_restore" | "firewall" | "set_switch" | "set_flag"
            | "select_member" => self.platform_command(v),
            "bypass_refresh" | "bypass_keep" | "bypass_add" | "bypass_set" | "bypass_prepare" | "bypass_remove"
            | "bypass_enable" | "bypass_auto" | "bypass_check" | "bypass_bandwidth" | "bypass_mode"
            | "bypass_qemu_get" | "bypass_qemu_cancel" | "bypass_qemu_remove" => self.bypass_command(v),
            "firewall_allow" => self.firewall_allow(None),
            "home_power" => self.home_power(v["on"] == json!(true)),
            "hotkey_set" => self.hotkey_set(v),
            // the status panel's "Open RouteDock" / "Settings"
            "open_window" => self.open_window(v["page"].as_u64().unwrap_or(0) as u32),
            // "Restart now" (a new app scale: the window opens again) / the whole app
            "restart" => {
                let app = v["app"] == json!(true);
                if !app {
                    // the window closes itself (keeping its place), not the app ("Quit with the X button" or not)
                    self.broadcast(&json!({"ev": "close_window"}));
                }
                (self.hooks.restart)(app);
            }
            "conn_test" => {
                if let Err(why) = self.conn_test(id) {
                    self.send_to(n, &json!({"ev": "warn", "message": why}));
                }
            }
            "speed_test" => self.test_speed(n, v["target"].as_str().unwrap_or("").to_string()),
            // the speed test's choices and the user's servers (kept in the settings)
            "speed_settings" | "conn_pings" | "speed_server_add" | "speed_server_remove" => {
                self.speed_command(n, cmd, v)
            }
            "test_site_add" => {
                let text = v["text"].as_str().unwrap_or("").to_string();
                self.add_test_site(&text);
            }
            // the connection test's request method (kept in the settings)
            "conn_method" => {
                let mut g = self.glob.clone();
                g.insert("test_method".into(), v["method"].clone());
                let g = config::validate_global(&Value::Object(g));
                if !self.conn_running && g["test_method"] != self.glob["test_method"] {
                    self.glob = g;
                    *self.shared_glob.locked() = self.glob.clone();
                    self.save();
                }
                self.send_conn_sites();
            }
            "test_site_remove" => {
                if !self.conn_running {
                    let host = v["host"].clone();
                    let list: Vec<Value> = self.glob["test_sites"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|h| *h != host)
                        .collect();
                    self.set_test_sites(list);
                }
            }
            "undo" => self.undo_step(false),
            "redo" => self.undo_step(true),
            "edit_open" | "edit_preview" | "edit_action" | "edit_save" => self.editor(n, cmd, v),
            "edit_close" => {
                self.drafts.remove(&n);
                self.draft_base.remove(&n);
            }
            _ => {}
        }
    }

    fn toggle(&mut self, id: &str) {
        let Some(p) = self.proxy(id).cloned() else { return };
        self.restart_at.remove(id);
        self.waiting_link.remove(id);
        match self.manager.state(id) {
            State::Running | State::Starting => {
                self.forget_waiting(id);
                let _ = self.manager.stop_because(id, &tr("switched off by the user"));
            }
            _ => {
                let _ = self.manager.start(&p, &self.glob);
            }
        }
    }

    /// RouteDock's own switch (the home page): off = every card refuses all connections while keeping its own
    /// on / off (a kill switch for the whole app), on = back to normal. Kept in home.json for the next start.
    fn home_power(&mut self, on: bool) {
        if self.app_on == on {
            return;
        }
        self.app_on = on;
        self.quick.locked().app_on = on;
        let path = self.config_path.with_file_name("home.json");
        let _ = std::fs::write(&path, json!({"app_on": on}).to_string());
        let _ = self.manager.set_app_on(on);
        self.app_log(
            Level::Setting,
            &tr(if on { "RouteDock switched on" } else { "RouteDock switched off: every connection is refused" }),
        );
        self.send_settings();
    }

    /// `running.json` (next to the settings): the cards meant to run
    fn wanted_path(&self) -> PathBuf {
        self.config_path.with_file_name("running.json")
    }

    /// The running engines handed over to the next copy and the package written (`Handle::handoff`).
    fn hand_over(&mut self) -> Option<PathBuf> {
        if !cfg!(any(windows, unix)) || !self.can_save {
            return None;
        }
        let running = self.manager.running_ids();
        let cards = self.manager.detach_all(Duration::from_secs(10));
        let package =
            routedock_core::handoff::Package { cards, running, pc_kept: self.graph["pc"]["applied"] == json!(true) };
        let path = routedock_core::handoff::package_path(&self.config_path);
        match routedock_core::handoff::write(&path, &package) {
            Ok(()) => {
                self.handing_off = true;
                self.app_log(
                    Level::Info,
                    &tr("Restarting: {n} cards keep running").replace("{n}", &package.cards.len().to_string()),
                );
                Some(path)
            }
            Err(e) => {
                self.app_log(Level::Warn, &tr("Restart failed: {e}").replace("{e}", &e.to_string()));
                None
            }
        }
    }

    fn save_wanted(&self) {
        if !self.can_save {
            return;
        }
        let mut ids: Vec<&String> = self.wanted.iter().collect();
        ids.sort();
        let _ = std::fs::write(self.wanted_path(), json!({"running": ids}).to_string());
    }

    fn load_wanted(&self) -> HashSet<String> {
        std::fs::read_to_string(self.wanted_path())
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v["running"].as_array().cloned())
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(String::from))
            .collect()
    }

    /// the switch as home.json says (on when there is none)
    fn load_app_on(&mut self) {
        let path = self.config_path.with_file_name("home.json");
        self.app_on = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v["app_on"].as_bool())
            .unwrap_or(true);
        self.quick.locked().app_on = self.app_on;
        if !self.app_on {
            let _ = self.manager.set_app_on(false);
        }
    }

    fn stop_all(&mut self) {
        self.restart_at.clear();
        self.waiting_link.clear();
        let ids: Vec<String> = self.proxies.iter().filter_map(|p| p["id"].as_str().map(String::from)).collect();
        for id in ids {
            self.forget_waiting(&id);
            let _ = self.manager.stop_because(&id, &tr("Stop all"));
        }
    }

    /// The cards with auto-restart left waiting for their blocks to lead to an exit again: start the ones that do
    /// and have stopped. Checked when the graph changes, when a card stops and every tick, since a link cut and
    /// put back quickly is seen while the card's stop is still on its way (it still reads "running" then).
    fn start_relinked(&mut self) {
        for id in self.waiting_link.clone() {
            // (a card whose block was removed or whose auto-restart was switched off meanwhile is let go)
            let Some(p) = self.proxy(&id).cloned().filter(|p| p["auto_restart"] == json!(true)) else {
                self.waiting_link.remove(&id);
                continue;
            };
            if p["unlinked"] == json!(true) || matches!(self.manager.state(&id), State::Running | State::Starting) {
                continue;
            }
            self.waiting_link.remove(&id);
            self.restart_at.remove(&id);
            self.card_log(&p, Level::Info, &tr("Auto-restart: its blocks lead to an exit again, starting"));
            let _ = self.manager.start(&p, &self.glob);
        }
    }

    fn on_status(&mut self, id: &str, st: State) {
        self.wizard_status(id, &st);
        if st == State::Running {
            self.running_since.insert(id.to_string(), Instant::now());
        }
        // (a failed card stays meant to run: auto-restart tries again; stopped = the user, or nothing left to do)
        let changed = match st {
            State::Running | State::Starting => self.wanted.insert(id.to_string()),
            // (stopped for a VM switched off: still meant to run once it is on)
            State::Stopped if self.waiting_vm.values().any(|w| w.contains(id)) => false,
            State::Stopped => self.wanted.remove(id),
            _ => false,
        };
        if changed {
            self.save_wanted();
        }
        if let (State::Error(msg), Some(p)) = (&st, self.proxy(id).cloned()) {
            if p["auto_restart"] == json!(true)
                && let Some(vm) = vm_switched_off(&p)
            {
                // (no use trying again every minute: it starts when the VM is switched on)
                self.restart_at.remove(id);
                self.waiting_vm.entry(vm.clone()).or_default().insert(id.to_string());
                let m = tr("Auto-restart waits for the direct line VM \"{name}\" to be switched on")
                    .replace("{name}", &routedock_core::bypass::label(&vm));
                self.card_log(&p, Level::Warn, &m);
            } else if p["auto_restart"] == json!(true) {
                self.schedule_restart(&p);
            } else {
                let text = tr("'{name}' failed to start: {msg}").replace("{name}", &name_of(&p)).replace("{msg}", msg);
                self.notify_user(&text);
            }
        }
        if st == State::Stopped && self.waiting_link.contains(id) {
            self.start_relinked();
        }
        if let Some(p) = self.proxy(id).cloned() {
            let card = self.card_json(&p);
            self.broadcast(&json!({"ev": "card", "card": card}));
        }
        if self.graph["pc"]["inbound"] == json!(id) && self.sync_pc() {
            self.save();
            self.rebuild();
            self.send_canvas();
        }
        self.publish_cards();
    }

    /// a log line for one card (its name in front, as the engine's own lines)
    fn card_log(&mut self, p: &Value, level: Level, message: &str) {
        self.add_log(Entry {
            time: log::now_text(),
            level,
            message: log::clean(message),
            proxy_id: p["id"].as_str().unwrap_or("").into(),
            proxy_name: p["name"].as_str().unwrap_or("").into(),
            keys: log::keys_of(level, message),
        });
    }

    /// A direct line VM came up (started, or restarted by its watchdog): the cards with auto-restart that wait
    /// for it start now (not at their next try); after a restart that moved its relay, the cards running through
    /// it start again to reach it there.
    fn on_vm_event(&mut self, name: &str, ev: routedock_core::bypass::health::VmEvent) {
        use routedock_core::bypass;
        let mut ids: Vec<String> = self.waiting_vm.remove(name).into_iter().flatten().collect();
        let uses = |p: &Value| bypass::instances_in(p).iter().any(|n| n == name);
        for p in self.proxies.iter().filter(|p| uses(p) && p["auto_restart"] == json!(true)) {
            let id = p["id"].as_str().unwrap_or("").to_string();
            if !ids.contains(&id)
                && (self.restart_at.contains_key(&id) || matches!(self.manager.state(&id), State::Error(_)))
            {
                ids.push(id);
            }
        }
        let label = bypass::label(name);
        for id in ids {
            self.restart_at.remove(&id);
            let Some(p) = self.proxy(&id).cloned() else { continue };
            if p["auto_restart"] != json!(true)
                || p["unlinked"] == json!(true)
                || matches!(self.manager.state(&id), State::Running | State::Starting)
            {
                continue;
            }
            let m = tr("Auto-restart: the direct line VM \"{name}\" is up, starting").replace("{name}", &label);
            self.card_log(&p, Level::Info, &m);
            let _ = self.manager.start(&p, &self.glob);
        }
        if ev == (bypass::health::VmEvent::Restarted { moved: true }) {
            let running: Vec<Value> = self
                .proxies
                .iter()
                .filter(|p| uses(p))
                .filter(|p| matches!(self.manager.state(p["id"].as_str().unwrap_or("")), State::Running))
                .cloned()
                .collect();
            if running.is_empty() {
                return;
            }
            let why = tr("its direct line VM \"{name}\" was restarted").replace("{name}", &label);
            let remote = self.manager.remote();
            let glob = self.glob.clone();
            // (a stop waits for the engine: off this thread)
            std::thread::spawn(move || {
                for p in running {
                    let id = p["id"].as_str().unwrap_or("");
                    let _ = remote.stop_because(id, &why).recv();
                    let _ = remote.start(&p, &glob);
                }
            });
        }
    }

    /// the user stopped it: it no longer waits for a VM
    fn forget_waiting(&mut self, id: &str) {
        for w in self.waiting_vm.values_mut() {
            w.remove(id);
        }
        self.waiting_vm.retain(|_, w| !w.is_empty());
    }

    fn schedule_restart(&mut self, p: &Value) {
        let id = p["id"].as_str().unwrap_or("").to_string();
        if self.restart_at.contains_key(&id) {
            return;
        }
        if self.running_since.get(&id).is_none_or(|t| t.elapsed() > Duration::from_secs(120)) {
            self.restart_count.insert(id.clone(), 0); // it ran a while (or never): count again
        }
        let n = self.restart_count.get(&id).copied().unwrap_or(0);
        let delay = RESTART_DELAYS[n.min(RESTART_DELAYS.len() - 1)];
        self.restart_count.insert(id.clone(), n + 1);
        let msg = tr("'{name}' stopped; restarting in {sec} s (attempt {n})")
            .replace("{name}", &name_of(p))
            .replace("{sec}", &delay.to_string())
            .replace("{n}", &(n + 1).to_string());
        self.app_log(Level::Warn, &msg);
        self.restart_at.insert(id, Instant::now() + Duration::from_secs(delay));
    }

    fn stats_json(&self) -> Value {
        let mut out = Map::new();
        let mut sum = [0.0f64; 2];
        let mut counts = [0u64; 5];
        for p in &self.proxies {
            let id = p["id"].as_str().unwrap_or("");
            let s = self.manager.stats(id);
            sum[0] += s.up as f64;
            sum[1] += s.down as f64;
            for (c, v) in counts.iter_mut().zip([s.tcp_active, s.udp_active, s.total, s.failed, s.blocked]) {
                *c += v;
            }
            out.insert(id.into(), json!({"up": s.up, "down": s.down, "tcp": s.tcp_active, "udp": s.udp_active, "total": s.total, "failed": s.failed, "blocked": s.blocked}));
        }
        // "" = every card together (Python `Stats.sum`)
        out.insert("".into(), json!({"up": sum[0], "down": sum[1], "tcp": counts[0], "udp": counts[1], "total": counts[2], "failed": counts[3], "blocked": counts[4]}));
        Value::Object(out)
    }

    /// Once a second (Python `_tick` / `_exit_rates`): each card's and every exit block's rate since the last tick,
    /// kept for the last minute. Returns this second's point for the window.
    fn stat_tick(&mut self) -> Value {
        let now = Instant::now();
        let dt = now.duration_since(self.stat_last_t).as_secs_f64().max(1e-3);
        self.stat_last_t = now;
        let mut cards = Map::new();
        let (mut up_all, mut down_all) = (0.0, 0.0);
        let mut seen = std::collections::HashSet::new();
        let mut exits_now: HashMap<String, (f64, f64)> = HashMap::new();
        for p in &self.proxies {
            let id = p["id"].as_str().unwrap_or("").to_string();
            let s = self.manager.stats(&id);
            let (u, d) = (s.up as f64, s.down as f64);
            let (lu, ld) = self.stat_last.get(&id).copied().unwrap_or((u, d));
            let (ru, rd) = ((u - lu).max(0.0) / dt, (d - ld).max(0.0) / dt);
            self.stat_last.insert(id.clone(), (u, d));
            let unix = unix_now();
            self.usage.add(&id, (u - lu).max(0.0), (d - ld).max(0.0), unix);
            self.usage.add("", (u - lu).max(0.0), (d - ld).max(0.0), unix);
            up_all += ru;
            down_all += rd;
            push_point(self.stat_hist.entry(id.clone()).or_default(), (ru, rd));
            cards.insert(id.clone(), json!([ru, rd]));
            for (exit, (eu, ed)) in self.manager.exit_totals(&id) {
                let e = exits_now.entry(exit).or_default();
                e.0 += eu;
                e.1 += ed;
            }
            seen.insert(id);
        }
        self.stat_last.retain(|k, _| seen.contains(k));
        self.stat_hist.retain(|k, _| k.is_empty() || seen.contains(k));
        push_point(self.stat_hist.entry(String::new()).or_default(), (up_all, down_all));
        cards.insert(String::new(), json!([up_all, down_all]));
        let mut exits = Map::new();
        for (oid, (u, d)) in &exits_now {
            let (lu, ld) = self.exit_last.get(oid).copied().unwrap_or((*u, *d));
            self.usage.add(&format!("exit:{oid}"), (u - lu).max(0.0), (d - ld).max(0.0), unix_now());
            let r = ((u - lu).max(0.0) + (d - ld).max(0.0)) / dt;
            exits.insert(oid.clone(), json!(r));
        }
        for (oid, h) in self.exit_hist.iter_mut() {
            if !exits_now.contains_key(oid) {
                push_point(h, 0.0);
            }
        }
        for (oid, r) in &exits {
            push_point(self.exit_hist.entry(oid.clone()).or_default(), r.as_f64().unwrap_or(0.0));
        }
        self.exit_last = exits_now;
        json!({"cards": cards, "exits": exits})
    }

    /// the last minute for a newly opened window, and the names and colours the graph needs
    fn stat_history_json(&self) -> Value {
        let cards: Map<String, Value> = self
            .stat_hist
            .iter()
            .map(|(k, h)| (k.clone(), json!(h.iter().map(|(u, d)| [*u, *d]).collect::<Vec<_>>())))
            .collect();
        let exits: Map<String, Value> = self.exit_hist.iter().map(|(k, h)| (k.clone(), json!(h))).collect();
        json!({"cards": cards, "exits": exits, "meta": self.stat_meta()})
    }

    /// cards and outbound blocks for the graph: [id, name, colour]
    fn stat_meta(&self) -> Value {
        let colour = |id: &str| {
            graph::find(&self.graph, id).and_then(|(_, n)| n["color"].as_str().map(String::from)).unwrap_or_default()
        };
        let cards: Vec<Value> = self
            .proxies
            .iter()
            .map(|p| {
                let id = p["id"].as_str().unwrap_or("");
                json!([id, p["name"], colour(id)])
            })
            .collect();
        let exits: Vec<Value> = self
            .graph
            .get("outbounds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|n| n["outbound"]["type"] != "block")
            .map(|n| json!([n["id"], n["name"], n["color"].as_str().unwrap_or("")]))
            .collect();
        json!({"cards": cards, "exits": exits})
    }

    /// The network test page: the connection test's sites and whether it runs (Python `ConnTestInterface.sites`),
    /// and the speed test's choices
    fn conn_sites_json(&self) -> Value {
        let sites: Vec<Value> =
            routedock_core::probe::test_sites(&self.glob).into_iter().map(|(g, n, h, a)| json!([g, n, h, a])).collect();
        json!({"sites": sites, "running": self.conn_running, "workers": routedock_core::probe::PROBE_WORKERS,
               "cooldown": routedock_core::probe::PROBE_COOLDOWN, "timeout": 8,
               "method": self.glob["test_method"].as_str().unwrap_or("auto"),
               "pings": self.glob["test_pings"].as_i64().unwrap_or(5),
               "speed": self.speed_json()})
    }

    /// The speed test's choices: its servers (grouped by region, the user's last), the one chosen, the size each
    /// way, the connections, the exits it can measure and whether one runs
    fn speed_json(&self) -> Value {
        use routedock_core::speedtest::{self, Kind};
        let (server, bytes, streams) = speedtest::settings(&self.glob);
        let servers: Vec<Value> = speedtest::servers(&self.glob)
            .iter()
            .map(|s| {
                json!({"id": s.id, "group": tr(&s.region), "name": s.name(), "upload": s.up_url().is_some(),
                       "custom": s.kind == Kind::Custom, "host": s.host()})
            })
            .collect();
        let exits: Vec<Value> = routedock_core::probe::latency_targets(&self.graph)
            .iter()
            .map(|id| json!([id, self.graph_node_name(id)]))
            .collect();
        json!({"servers": servers, "server": server, "bytes": bytes, "streams": streams, "exits": exits,
               "busy": self.speed_busy})
    }

    /// The speed test's and the connection test's choices, and the user's speed test servers
    fn speed_command(&mut self, n: u64, cmd: &str, v: &Value) {
        use routedock_core::speedtest;
        let mut g = self.glob.clone();
        match cmd {
            "conn_pings" => {
                if self.conn_running {
                    return;
                }
                g.insert("test_pings".into(), v["pings"].clone());
            }
            "speed_settings" => {
                for k in ["speed_server", "speed_bytes", "speed_streams"] {
                    if !v[k].is_null() {
                        g.insert(k.into(), v[k].clone());
                    }
                }
            }
            "speed_server_add" => {
                let list = g["speed_servers"].as_array().cloned().unwrap_or_default();
                if list.len() >= speedtest::MAX_SERVERS {
                    let msg = tr("Up to {n} servers of your own").replace("{n}", &speedtest::MAX_SERVERS.to_string());
                    self.send_to(n, &json!({"ev": "error", "message": format!("{}: {msg}", tr("Cannot add"))}));
                    return;
                }
                let id =
                    (1..).map(|i| format!("custom-{i}")).find(|id| !list.iter().any(|x| x["id"] == json!(id))).unwrap();
                let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
                match speedtest::custom_server(&id, &s("name"), &s("download"), &s("upload")) {
                    Ok(server) => {
                        let mut list = list;
                        list.push(server);
                        g.insert("speed_servers".into(), Value::Array(list));
                        g.insert("speed_server".into(), json!(id));
                    }
                    Err(e) => {
                        self.send_to(n, &json!({"ev": "error", "message": format!("{}: {e}", tr("Cannot add"))}));
                        return;
                    }
                }
            }
            _ => {
                let id = v["id"].clone();
                let list: Vec<Value> = g["speed_servers"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|x| x["id"] != id)
                    .collect();
                g.insert("speed_servers".into(), Value::Array(list));
            }
        }
        let g = config::validate_global(&Value::Object(g));
        if g != self.glob {
            self.glob = g;
            *self.shared_glob.locked() = self.glob.clone();
            self.save();
        }
        // (the speed test's choices alone: the connection test's results stay)
        if cmd == "conn_pings" {
            self.send_conn_sites();
        } else {
            let speed = json!({"ev": "speed_info", "speed": self.speed_json()});
            self.broadcast(&speed);
        }
    }

    fn send_conn_sites(&mut self) {
        let msg = json!({"ev": "conn_sites", "conn": self.conn_sites_json()});
        self.broadcast(&msg);
    }

    /// "Add" on the connection test page (Python `ConnTestInterface.add_site` / `set_test_sites`)
    fn add_test_site(&mut self, text: &str) {
        if self.conn_running {
            return;
        }
        let Some(host) = config::test_site_host(text) else {
            let msg = json!({"ev": "error", "message": format!("{}: {}", tr("Cannot add"), tr("Enter a site name like example.com"))});
            self.broadcast(&msg);
            return;
        };
        if routedock_core::probe::test_sites(&self.glob).iter().any(|(_, _, h, _)| *h == host) {
            let msg = json!({"ev": "info", "message": format!("{}: {host}", tr("Already in the list"))});
            self.broadcast(&msg);
            return;
        }
        let mut list: Vec<Value> = self.glob["test_sites"].as_array().cloned().unwrap_or_default();
        if list.len() >= config::MAX_TEST_SITES {
            let msg = json!({"ev": "error", "message": format!("{}: {}", tr("Cannot add"), tr("Up to {n} added sites").replace("{n}", &config::MAX_TEST_SITES.to_string()))});
            self.broadcast(&msg);
            return;
        }
        list.push(json!(host));
        self.set_test_sites(list);
    }

    fn set_test_sites(&mut self, hosts: Vec<Value>) {
        let mut g = self.glob.clone();
        g.insert("test_sites".into(), Value::Array(hosts));
        let g = config::validate_global(&Value::Object(g));
        if g["test_sites"] != self.glob["test_sites"] {
            self.glob = g;
            *self.shared_glob.locked() = self.glob.clone();
            self.save();
        }
        self.send_conn_sites();
    }

    /// "Start test": a temporary SOCKS5 bridge to the running card, then every site over HTTPS through it, 6 at
    /// a time; each result as it comes (Python `ConnTestInterface._start` / `_on_result` / `_on_done`). Err: why that
    /// card cannot be tested.
    fn conn_test(&mut self, id: &str) -> Result<(), String> {
        if self.conn_running {
            return Ok(());
        }
        let Some(proxy) = self.proxy(id).cloned() else { return Ok(()) };
        if self.manager.state(id) != State::Running {
            return Ok(());
        }
        let port = routedock_core::probe::free_local_port();
        let bridge = routedock_core::probe::bridge_for(&proxy, port)?;
        let hosts: Vec<String> =
            routedock_core::probe::test_sites(&self.glob).into_iter().map(|(_, _, h, _)| h).collect();
        self.conn_running = true;
        self.conn_ok.clear();
        self.conn_pings.clear();
        self.conn_total = hosts.len();
        let name = name_of(&proxy);
        let msg = tr("Connection test started: {name} ({len} sites)")
            .replace("{name}", &name)
            .replace("{len}", &hosts.len().to_string());
        self.app_log(Level::Info, &msg);
        let start = json!({"ev": "conn_start", "name": name, "total": hosts.len()});
        self.broadcast(&start);
        let (tx, remote, glob) = (self.tx.clone(), self.manager.remote(), self.glob.clone());
        let method = self.glob["test_method"].as_str().unwrap_or("auto").to_string();
        let pings = self.glob["test_pings"].as_i64().unwrap_or(5).max(0) as usize;
        std::thread::spawn(move || {
            use routedock_core::{probe, speedtest};
            let started = remote.start(&bridge, &glob).recv_timeout(Duration::from_secs(15)).unwrap_or(false);
            let mut err = String::new();
            if started {
                // the exit's first connection (its handshake, a QUIC session) is not the first site's to pay
                if let Some(first) = hosts.first() {
                    probe::warm_up(first, port);
                }
                // the waterfall's zero: every site's start is measured from here
                let t_test = Instant::now();
                // (taken from the end: reversed, so the first site starts first)
                let queue = Arc::new(Mutex::new(hosts.iter().cloned().enumerate().rev().collect::<Vec<_>>()));
                // the sites that answered, for the pings after
                let answered = Arc::new(Mutex::new(Vec::new()));
                let workers: Vec<_> = (0..probe::PROBE_WORKERS.min(hosts.len()))
                    .map(|_| {
                        let (queue, tx, method, answered) =
                            (queue.clone(), tx.clone(), method.clone(), answered.clone());
                        std::thread::spawn(move || {
                            loop {
                                let next = queue.locked().pop();
                                let Some((row, host)) = next else { break };
                                let begin = t_test.elapsed().as_secs_f64() * 1000.0;
                                let mut res = probe::probe_site_with(&host, port, &method);
                                res.insert("start_ms".into(), json!(begin));
                                if pings > 0 && res.get("ok") == Some(&json!(true)) {
                                    answered.locked().push((row, host, res.clone()));
                                }
                                let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                                    c.on_conn_result(row, res, false)
                                })));
                            }
                        })
                    })
                    .collect();
                for w in workers {
                    let _ = w.join();
                }
                // then the pings, each site on a connection of its own: after every site, so they neither
                // delay the later sites nor share the line with them (the waterfall stays the sites' own)
                let mut list = std::mem::take(&mut *answered.locked());
                list.sort_by_key(|(row, _, _)| std::cmp::Reverse(*row));
                let queue = Arc::new(Mutex::new(list));
                let workers: Vec<_> = (0..probe::PROBE_WORKERS)
                    .map(|_| {
                        let (queue, tx) = (queue.clone(), tx.clone());
                        std::thread::spawn(move || {
                            loop {
                                let next = queue.locked().pop();
                                let Some((row, host, mut res)) = next else { break };
                                let url = format!("https://{host}/");
                                let st = speedtest::ping(port, &url, "HEAD", pings, Duration::ZERO, None, &|_| {});
                                res.insert("pings".into(), st.to_json());
                                let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                                    c.on_conn_result(row, res, true)
                                })));
                            }
                        })
                    })
                    .collect();
                for w in workers {
                    let _ = w.join();
                }
            } else {
                err = match remote.state(probe::BRIDGE_ID) {
                    State::Error(m) if !m.is_empty() => m,
                    _ => tr("Could not create the test connection"),
                };
            }
            let _ = remote.stop(probe::BRIDGE_ID).recv_timeout(Duration::from_secs(5));
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.on_conn_done(err))));
        });
        Ok(())
    }

    /// a site's result; `again`: the same result once more with its pings (the second pass)
    fn on_conn_result(&mut self, row: usize, res: Map<String, Value>, again: bool) {
        let (text, conn, total, ok) = routedock_core::probe::site_result(&res);
        let pings = res.get("pings").cloned().unwrap_or(Value::Null);
        if ok && !again {
            self.conn_ok.push(res.get("total_ms").and_then(Value::as_f64).unwrap_or(0.0));
        }
        if let (Some(p), Some(j)) = (pings["median"].as_f64(), pings["jitter"].as_f64()) {
            self.conn_pings.push((p, j));
        }
        // the waterfall: when the site started and the end of each phase (ms; null = not reached)
        let at = |k: &str| res.get(k).cloned().unwrap_or(Value::Null);
        let timing = json!({"start": at("start_ms"), "tcp": at("tcp_ms"), "connect": at("connect_ms"), "tls": at("tls_ms"),
            "sent": at("sent_ms"), "first_byte": at("first_byte_ms"), "total": at("total_ms")});
        let mut tip = routedock_core::probe::site_tip(&res);
        if pings.is_object() {
            let st = routedock_core::speedtest::LatencyStats {
                samples: pings["samples"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect(),
                lost: pings["lost"].as_u64().unwrap_or(0) as usize,
            };
            let list: Vec<String> = st.samples.iter().map(|v| format!("{v:.0}")).collect();
            tip += &format!("\n{}: {}", tr("Ping"), ping_line(&st));
            if !list.is_empty() {
                tip += &format!(" ({} ms)", list.join(" · "));
            }
        }
        let msg = json!({"ev": "conn_result", "row": row, "result": [text, conn, total, ok], "tip": tip,
                         "timing": timing, "pings": pings, "again": again});
        self.broadcast(&msg);
    }

    fn on_conn_done(&mut self, err: String) {
        self.conn_running = false;
        let n = self.conn_ok.len();
        let total = self.conn_total;
        let avg = (n > 0).then(|| self.conn_ok.iter().sum::<f64>() / n as f64);
        let k = self.conn_pings.len();
        let pings = (k > 0).then(|| {
            let ping = self.conn_pings.iter().map(|x| x.0).sum::<f64>() / k as f64;
            (ping, self.conn_pings.iter().map(|x| x.1).sum::<f64>() / k as f64)
        });
        // (made again in the language of the page that shows it)
        let counts = move || {
            let mut msg =
                tr("Succeeded {len} / {len2}").replace("{len}", &n.to_string()).replace("{len2}", &total.to_string());
            if let Some(avg) = avg {
                msg += &tr(" · average {avg:.0f} ms").replace("{avg:.0f}", &format!("{avg:.0}"));
            }
            if let Some((ping, jitter)) = pings {
                msg += &tr(" · ping {ping} · jitter {jitter}")
                    .replace("{ping}", &ms_text(ping))
                    .replace("{jitter}", &ms_text(jitter));
            }
            msg
        };
        let summary = if !err.is_empty() {
            self.app_log(Level::Fail, &tr("Connection test failed: {err}").replace("{err}", &err));
            tr("Could not start the test: {err}").replace("{err}", &err)
        } else {
            let msg = counts();
            self.app_log(Level::Info, &tr("Connection test finished: {msg}").replace("{msg}", &msg));
            let clock = log::now_text();
            msg + &tr("  ·  finished at {strftime}").replace("{strftime}", clock.get(11..).unwrap_or(""))
        };
        let e2 = err.clone();
        self.web_result(err.is_empty(), move || {
            let body =
                if e2.is_empty() { counts() } else { tr("Could not start the test: {err}").replace("{err}", &e2) };
            format!("{}\n{body}", tr("Connection test"))
        });
        let msg = json!({"ev": "conn_done", "error": err, "summary": summary});
        self.broadcast(&msg);
    }

    /// The schedules: everything due in the minutes since the last check (at most two hours back: a PC that slept
    /// longer starts from now)
    fn run_schedules(&mut self) {
        use routedock_core::schedule::{Action, due};
        let now = routedock_core::log::local_clock();
        if now == self.sched_last {
            return;
        }
        let (mut wd, mut m) = self.sched_last;
        let mut steps = 0;
        let mut actions = vec![];
        while (wd, m) != now && steps < 120 {
            m += 1;
            if m == 1440 {
                m = 0;
                wd = (wd + 1) % 7;
            }
            steps += 1;
            actions.extend(due(&self.graph, wd, m));
        }
        if (wd, m) != now {
            actions = due(&self.graph, now.0, now.1);
        }
        self.sched_last = now;
        for a in actions {
            match a {
                Action::Card { id, start } => {
                    let Some(p) = self.proxy(&id).cloned() else { continue };
                    let running = matches!(self.manager.state(&id), State::Running | State::Starting);
                    if start && !running {
                        self.card_log(&p, Level::Info, &tr("Started by its schedule"));
                        self.restart_at.remove(&id);
                        let _ = self.manager.start(&p, &self.glob);
                    } else if !start && running {
                        self.restart_at.remove(&id);
                        self.waiting_link.remove(&id);
                        let _ = self.manager.stop_because(&id, &tr("by its schedule"));
                    }
                }
                Action::Switch { id, on } => {
                    self.platform_command(&json!({"cmd": "set_switch", "id": id, "on": on}));
                }
                Action::Member { group, member } => {
                    self.platform_command(&json!({"cmd": "select_member", "group": group, "member": member}));
                }
            }
        }
    }

    /// the subscription's address ("" while it is off or could not open)
    fn subserve_url(&self) -> String {
        match &self.subserve {
            Some(s) => format!(
                "http://{}/{}",
                routedock_core::net::host_port(&routedock_core::wg::local_lan_ip(), s.port as i64),
                self.glob["sub_serve_secret"].as_str().unwrap_or("")
            ),
            None => String::new(),
        }
    }

    /// The subscription server as the settings say: opened, moved to another port, or closed
    fn apply_subserve(&mut self) {
        let want = (self.glob["sub_serve"] == json!(true))
            .then(|| self.glob["sub_serve_port"].as_u64().unwrap_or(8891) as u16);
        if self.subserve.as_ref().map(|s| s.port) == want {
            self.update_subserve();
            return;
        }
        self.subserve = None;
        let Some(port) = want else { return };
        // (every address, so other devices reach it; the tests keep it on this PC)
        let ip = self.glob["sub_serve_host"].as_str().and_then(|h| h.parse().ok()).unwrap_or([0, 0, 0, 0].into());
        match routedock_core::subserve::Server::start(ip, port) {
            Ok(s) => {
                self.subserve = Some(s);
                self.update_subserve();
                let url = self.address_for_log(&self.subserve_url(), "sub_serve_secret");
                self.app_log(Level::Setting, &tr("Subscription for other devices: {url}").replace("{url}", &url));
            }
            Err(e) => {
                let msg = format!(
                    "{}: {}",
                    tr("The subscription could not open its port"),
                    routedock_core::probe::describe_error(&e)
                );
                self.app_log(Level::Warn, &msg);
                (self.hooks.notify)(&msg);
            }
        }
    }

    /// what the subscription hands out: the running cards other devices can use
    fn update_subserve(&mut self) {
        let Some(srv) = &self.subserve else { return };
        let running: Vec<Value> = self
            .proxies
            .iter()
            .filter(|p| matches!(self.manager.state(p["id"].as_str().unwrap_or("")), State::Running))
            .cloned()
            .collect();
        let lan = routedock_core::wg::local_lan_ip();
        let mut c = srv.content.lock().unwrap_or_else(|e| e.into_inner());
        c.secret = self.glob["sub_serve_secret"].as_str().unwrap_or("").to_string();
        c.links = routedock_core::subserve::links(&running, &lan);
        c.clash = routedock_core::subserve::clash(&running, &lan);
    }

    /// Once a minute: the usage saved (old buckets and removed cards dropped) and the monthly limits checked
    fn usage_minute(&mut self) {
        let unix = unix_now();
        if unix.div_euclid(60) == self.usage_minute {
            return;
        }
        self.usage_minute = unix.div_euclid(60);
        let cards: HashSet<String> = self.proxies.iter().filter_map(|p| p["id"].as_str().map(String::from)).collect();
        let exits: HashSet<String> = self
            .graph
            .get("outbounds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|n| n["id"].as_str().map(|id| format!("exit:{id}")))
            .collect();
        self.usage.trim(unix, &|k| cards.contains(k) || exits.contains(k));
        let _ = self.usage.save(&self.config_path.with_file_name("usage.json"));
        let month = routedock_core::usage::local_day(unix)[..7].to_string();
        for p in self.proxies.clone() {
            let id = p["id"].as_str().unwrap_or("").to_string();
            let (limit, stop) = routedock_core::usage::limit_of(&p["inbound"]);
            if limit <= 0.0 {
                continue;
            }
            let t = self.usage.total(&id, &month);
            if t[0] + t[1] < limit {
                continue;
            }
            let running = matches!(self.manager.state(&id), State::Running | State::Starting);
            if self.usage.notified.get(&id) != Some(&month) {
                self.usage.notified.insert(id.clone(), month.clone());
                let msg = tr("'{name}' reached its monthly limit ({size})")
                    .replace("{name}", p["name"].as_str().unwrap_or(""))
                    .replace("{size}", &routedock_core::log::fmt_size(limit));
                self.card_log(&p, Level::Warn, &msg);
                (self.hooks.notify)(&msg);
            }
            if stop && running {
                self.restart_at.remove(&id);
                let _ = self.manager.stop_because(&id, &tr("its monthly limit is reached"));
            }
        }
    }

    /// The live connections page
    fn connections(&mut self, n: u64) {
        self.send_to(n, &json!({"ev": "connections", "list": self.connection_list()}));
    }

    /// Every running card's open connections, the newest first, with the card's and the exit's names
    fn connection_list(&self) -> Vec<Value> {
        let name_of = |id: &str| {
            graph::find(&self.graph, id).and_then(|(_, b)| b["name"].as_str().map(String::from)).unwrap_or_default()
        };
        let mut list = vec![];
        for p in &self.proxies {
            let id = p["id"].as_str().unwrap_or("");
            for mut c in self.manager.connections(id) {
                c["card"] = json!(id);
                c["card_name"] = p["name"].clone();
                let exit = c["exit"].as_str().unwrap_or("").to_string();
                c["exit_name"] = json!(if exit.is_empty() { String::new() } else { name_of(&exit) });
                list.push(c);
            }
        }
        list.sort_by(|a, b| b["start"].as_f64().unwrap_or(0.0).total_cmp(&a["start"].as_f64().unwrap_or(0.0)));
        list
    }

    /// close connections: {items: [[card, connection id], ...]}
    fn close_connections(&mut self, v: &Value) {
        let mut by_card: HashMap<String, Vec<String>> = HashMap::new();
        for it in v["items"].as_array().into_iter().flatten() {
            if let (Some(card), Some(id)) = (it[0].as_str(), it[1].as_str()) {
                by_card.entry(card.to_string()).or_default().push(id.to_string());
            }
        }
        for (card, ids) in by_card {
            self.manager.close_connections(&card, &ids);
        }
    }

    /// the statistics page past its live minute: {key (card, "" all), mode (0 one, 1 cards, 2 exits), range}
    fn usage_series(&mut self, n: u64, v: &Value) {
        let range = v["range"].as_str().unwrap_or("hour");
        let key = v["key"].as_str().unwrap_or("");
        let unix = unix_now();
        let sum = |s: Vec<[f64; 2]>| s.iter().map(|x| x[0] + x[1]).collect::<Vec<f64>>();
        let msg = match v["mode"].as_u64().unwrap_or(0) {
            1 => {
                let series: Vec<Value> = self
                    .proxies
                    .iter()
                    .filter_map(|p| p["id"].as_str())
                    .map(|id| json!([id, sum(self.usage.series(id, range, unix))]))
                    .collect();
                json!({"series": series})
            }
            2 => {
                let series: Vec<Value> = self
                    .usage
                    .keys
                    .keys()
                    .filter_map(|k| k.strip_prefix("exit:"))
                    .map(|id| json!([id, sum(self.usage.series(&format!("exit:{id}"), range, unix))]))
                    .collect();
                json!({"series": series})
            }
            _ => {
                let s = self.usage.series(key, range, unix);
                json!({"up": s.iter().map(|x| x[0]).collect::<Vec<_>>(), "down": s.iter().map(|x| x[1]).collect::<Vec<_>>()})
            }
        };
        let day = routedock_core::usage::local_day(unix);
        let mut msg = msg;
        msg["ev"] = json!("usage_series");
        msg["range"] = json!(range);
        msg["mode"] = v["mode"].clone();
        msg["key"] = json!(key);
        msg["today"] = json!(self.usage.total(key, &day));
        msg["month"] = json!(self.usage.total(key, &day[..7]));
        self.send_to(n, &msg);
    }

    /// Every 20 s: which network this PC is on (looked up off this thread; the Routines page shows it); when it
    /// changed, what the routines say is done
    fn watch_network(&mut self) {
        if !self.net_watching {
            self.net_watching = true;
            let tx = std::sync::Mutex::new(self.tx.clone());
            routedock_core::netwatch::watch(move || {
                let tx = tx.lock().unwrap_or_else(|e| e.into_inner());
                let _ = tx.send(Msg::Work(Box::new(|c: &mut Controller| c.network_changed())));
            });
        }
        if self.net_busy || Instant::now() < self.next_net {
            return;
        }
        self.net_busy = true;
        self.net_looked = Instant::now();
        self.next_net = Instant::now() + Duration::from_secs(20);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let now = routedock_core::netwatch::current();
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.network_seen(now))));
        });
    }

    /// The system says a network changed (often several times for one change): look again in a second, and not
    /// more often than every 3 seconds
    fn network_changed(&mut self) {
        let soon = (Instant::now() + Duration::from_secs(1)).max(self.net_looked + Duration::from_secs(3));
        if soon < self.next_net {
            self.next_net = soon;
        }
    }

    fn network_seen(&mut self, now: routedock_core::netwatch::NetState) {
        self.net_busy = false;
        if self.net_last.as_ref() == Some(&now) {
            return;
        }
        let first = self.net_last.is_none();
        if !first && !routedock_core::routines::load(&self.glob).is_empty() {
            self.app_log(Level::Setting, &tr("Network: {net}").replace("{net}", &now.label()));
        }
        self.net_last = Some(now);
        self.run_routines(first);
        // (the Routines page shows the network)
        self.send_settings();
    }

    /// Routines that look at the time: looked at again when the minute changes (between network looks too)
    fn routines_clock(&mut self) {
        let clock = routedock_core::log::local_clock();
        if clock == self.routines_minute || self.net_last.is_none() {
            return;
        }
        if routedock_core::routines::uses_time(&routedock_core::routines::load(&self.glob)) && self.run_routines(false)
        {
            self.send_settings();
        }
    }

    /// The routines on the networks now (the last look) and the time: what started runs its "then", what
    /// stopped its "otherwise" (on the first look only what started). Whether anything started or stopped.
    fn run_routines(&mut self, first: bool) -> bool {
        use routedock_core::routines::{self, Action, Now};
        let Some(net) = self.net_last.clone() else { return false };
        let list = routines::load(&self.glob);
        let clock = routedock_core::log::local_clock();
        self.routines_minute = clock;
        let active = routines::evaluate(&list, &Now { net: &net, weekday: clock.0, minute: clock.1 });
        let changes = routines::changes(&list, &self.routines_active, &active, first);
        self.routines_active = list.iter().zip(&active).filter(|(_, a)| **a).map(|(r, _)| r.id.clone()).collect();
        if changes.is_empty() {
            return false;
        }
        for (i, started, acts) in routines::plan(&list, &changes) {
            let msg = tr(if started { "Routine '{name}' started" } else { "Routine '{name}' stopped" })
                .replace("{name}", &routines::title(&list[i]));
            self.app_log(Level::Setting, &msg);
            for a in acts {
                match a {
                    Action::Profile { name } => {
                        if !name.is_empty()
                            && self.glob["profile"].as_str() != Some(name.as_str())
                            && let Err(e) = self.profile_command("profile_load", &name)
                        {
                            self.app_log(Level::Warn, &e);
                        }
                    }
                    Action::Switch { name, on } => {
                        let q = self.quick.locked().clone();
                        match q.switches.iter().find(|(id, n, _)| *id == name || n.eq_ignore_ascii_case(&name)) {
                            Some((id, _, cur)) if *cur != on => {
                                self.platform_command(&json!({"cmd": "set_switch", "id": id, "on": on}));
                            }
                            Some(_) => {}
                            None if name.is_empty() => {}
                            None => {
                                self.app_log(Level::Warn, &tr("There is no switch '{name}'").replace("{name}", &name))
                            }
                        }
                    }
                    Action::Power { on } => self.home_power(on),
                    Action::Card { id, start } => {
                        let Some(p) = self.proxy(&id).cloned() else {
                            if !id.is_empty() {
                                self.app_log(Level::Warn, &tr("A routine's card is no longer on the board"));
                            }
                            continue;
                        };
                        let running = matches!(self.manager.state(&id), State::Running | State::Starting);
                        if start && !running {
                            self.card_log(&p, Level::Info, &tr("Started by a routine"));
                            self.restart_at.remove(&id);
                            let _ = self.manager.start(&p, &self.glob);
                        } else if !start && running {
                            self.restart_at.remove(&id);
                            self.waiting_link.remove(&id);
                            let _ = self.manager.stop_because(&id, &tr("by a routine"));
                        }
                    }
                    Action::Member { group, member } => {
                        self.platform_command(&json!({"cmd": "select_member", "group": group, "member": member}));
                    }
                    Action::Notify { text } => {
                        if !text.trim().is_empty() {
                            self.notify_user(text.trim());
                        }
                    }
                    // (opened up by plan)
                    Action::Run { .. } => {}
                }
            }
        }
        true
    }

    /// the name of the card whose inbound listens on `port` (TUN cards have none)
    fn card_on_port(&self, port: u16) -> Option<String> {
        self.graph
            .get("inbounds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|n| n["inbound"]["type"] != "tun" && n["inbound"]["port"].as_u64() == Some(port as u64))
            .map(|n| n["name"].as_str().unwrap_or("").to_string())
    }

    fn on_tick(&mut self) {
        self.lock_tick();
        if self.update_watch.is_some() {
            self.report_update();
        }
        if !self.lock.data_open {
            // (locked: no settings to act on)
            return;
        }
        self.run_schedules();
        self.update_webui();
        self.update_web_watched();
        self.acme_tick();
        self.watch_network();
        self.firewall_tick();
        self.routines_clock();
        self.usage_minute();

        let now = Instant::now();
        if now >= self.next_sub_check {
            self.next_sub_check = now + SUB_EVERY;
            self.update_due_subscriptions();
            self.refresh_rulesets();
        }
        if now >= self.next_watch {
            let minutes = self.glob["watch_minutes"].as_u64().unwrap_or(5).max(1);
            self.next_watch = now + Duration::from_secs(minutes * 60);
            if self.glob["watch_exits"] == json!(true) {
                self.watch_exits();
            }
        }
        if now >= self.next_backup_check {
            self.next_backup_check = now + BACKUP_EVERY;
            self.run_backups(true, true, false);
        }
        let due: Vec<String> = self.restart_at.iter().filter(|(_, t)| **t <= now).map(|(id, _)| id.clone()).collect();
        for id in due {
            self.restart_at.remove(&id);
            let Some(p) = self.proxy(&id).cloned() else { continue };
            let n = self.restart_count.get(&id).copied().unwrap_or(1);
            if p["auto_restart"] != json!(true) {
                self.card_log(&p, Level::Info, &tr("Auto-restart left out: it was switched off meanwhile"));
            } else if matches!(self.manager.state(&id), State::Running | State::Starting) {
                self.card_log(&p, Level::Info, &tr("Auto-restart left out: it runs again already"));
            } else if p["unlinked"] == json!(true) {
                self.waiting_link.insert(id.clone());
                self.card_log(
                    &p,
                    Level::Warn,
                    &tr("Auto-restart waits: its blocks no longer lead to an exit (it starts once they do)"),
                );
            } else {
                self.card_log(
                    &p,
                    Level::Info,
                    &tr("Auto-restart: starting (attempt {n})").replace("{n}", &n.to_string()),
                );
                let _ = self.manager.start(&p, &self.glob);
            }
        }
        if !self.waiting_link.is_empty() {
            self.start_relinked();
        }
        if self.update.next_check.is_some_and(|t| now >= t) {
            use routedock_core::update;
            self.update.next_check = Some(now + UPDATE_POLL);
            let unix =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
            let lost = self.update.release.is_none() && update::found_before(&self.glob);
            if !(self.update.downloading || self.update.installing) && (update::due(&self.glob, unix) || lost) {
                self.check_update(false);
            }
        }
        // the direct line watchdog: what it did goes to the log, a changed state to the window
        for (level, m) in routedock_core::bypass::health::take_logs() {
            self.app_log(level, &m);
        }
        for (name, ev) in routedock_core::bypass::health::take_events() {
            self.on_vm_event(&name, ev);
        }
        let rev = routedock_core::bypass::health::revision();
        if rev != self.bypass_health_rev {
            self.bypass_health_rev = rev;
            self.send_settings();
        }
        let point = self.stat_tick();
        self.panel_point = point.clone();
        self.send_panels();
        // the tray icon's tooltip (Python `_tick`)
        let running = self
            .proxies
            .iter()
            .filter(|p| self.manager.state(p["id"].as_str().unwrap_or("")) == State::Running)
            .count();
        let (up, down) = (point["cards"][""][0].as_f64().unwrap_or(0.0), point["cards"][""][1].as_f64().unwrap_or(0.0));
        let conns: u64 = self
            .proxies
            .iter()
            .map(|p| {
                let s = self.manager.stats(p["id"].as_str().unwrap_or(""));
                s.tcp_active + s.udp_active
            })
            .sum();
        // the tray's look: updating, switched off, a card that failed, or all well
        let failed = self
            .proxies
            .iter()
            .filter(|p| matches!(self.manager.state(p["id"].as_str().unwrap_or("")), State::Error(_)))
            .count();
        let updating = self.update.downloading || self.update.installing;
        let look = if updating {
            "updating"
        } else if !self.app_on {
            "off"
        } else if failed > 0 {
            "error"
        } else {
            "ok"
        };
        if look != self.tray_look {
            (self.hooks.look)(look);
            self.tray_look = look;
        }
        let head = if updating { tr("Updating RouteDock…") } else { "RouteDock".to_string() };
        let tip = tr("{APP_NAME}\n{running} cards running\n↓ {fmt_rate}  ↑ {fmt_rate2}  · connections {value}")
            .replace("{APP_NAME}", &head)
            .replace("{running}", &running.to_string())
            .replace("{fmt_rate2}", &format!("{}/s", routedock_core::log::fmt_size(up)))
            .replace("{fmt_rate}", &format!("{}/s", routedock_core::log::fmt_size(down)))
            .replace("{value}", &conns.to_string());
        let tip = if self.app_on {
            tip
        } else {
            format!(
                "{tip}
{}",
                tr("RouteDock is off")
            )
        };
        let tip = if failed > 0 {
            format!("{tip}\n{}", tr("{n} cards stopped with an error").replace("{n}", &failed.to_string()))
        } else {
            tip
        };
        if tip != self.tooltip {
            (self.hooks.tooltip)(&tip);
            self.tooltip = tip;
        }
        if self.has_window() {
            let stats = self.stats_json();
            self.broadcast(&json!({"ev": "stats", "stats": stats, "point": point}));
            self.send_flow();
        }
    }
}

impl Controller {
    /// The canvas links a logged connection of card `id` went along (answered to the asking window only):
    /// the exit from the engine's recent connections, or the card's only exit.
    /// `routedock-ctl <args>`: (done, what to print). Cards, switches and groups by name (any case) or id.
    /// A whole Clash / sing-box config as blocks with their top-left corner at x, y: what was made (for a toast),
    /// or why not
    fn import_config(&mut self, text: &str, name: &str, x: f64, y: f64) -> Result<String, String> {
        let name = if name.is_empty() { tr("Imported") } else { name.to_string() };
        let im =
            routedock_core::fullimport::import(text, &name).map_err(|e| format!("{}: {e}", tr("Cannot import")))?;
        let snip = json!({"graph": {"inbounds": im.inbounds, "outbounds": im.outbounds, "routers": im.routers}});
        routedock_core::snippets::insert(&mut self.graph, &snip, x, y);
        let mut msg = tr("Imported '{name}': {s} servers, {g} groups, {r} rules")
            .replace("{name}", &name)
            .replace("{s}", &im.servers.to_string())
            .replace("{g}", &im.groups.to_string())
            .replace("{r}", &im.rules.to_string());
        self.app_log(Level::Setting, &msg);
        for s in &im.skipped {
            self.app_log(Level::Warn, &format!("{}: {s}", tr("Not imported")));
        }
        if !im.skipped.is_empty() {
            msg += "\n";
            msg += &tr("{n} things were left out (see the log)").replace("{n}", &im.skipped.len().to_string());
        }
        self.graph_changed();
        Ok(msg)
    }

    fn ctl(&mut self, args: &[String]) -> (bool, String) {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let same = |n: &Value, x: &str| {
            n["id"].as_str() == Some(x) || n["name"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(x))
        };
        let card = |c: &Controller, x: &str| c.proxies.iter().find(|p| same(p, x)).cloned();
        if let Err(e) = self.lock_allows_ctl(&a) {
            return (false, e);
        }
        if let Some(r) = self.web_ctl(&a) {
            return r;
        }
        let q = self.quick.locked().clone();
        match a.as_slice() {
            // (ctl reads the file and sends its name and text)
            ["import", name, text] => {
                // (under the blocks there are)
                let bottom = ["inbounds", "outbounds", "routers", "relays"]
                    .iter()
                    .flat_map(|k| self.graph[*k].as_array().cloned().unwrap_or_default())
                    .filter_map(|n| n["pos"][1].as_f64())
                    .fold(f64::MIN, f64::max);
                let y = if bottom == f64::MIN { 0.0 } else { bottom + 300.0 };
                match self.import_config(text, name, 0.0, y) {
                    Ok(msg) => (true, msg),
                    Err(e) => (false, e),
                }
            }
            ["profile"] | ["profiles"] => {
                let p = self.profiles_json();
                let cur = p["current"].as_str().unwrap_or("");
                let out: Vec<String> = p["list"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|n| format!("{} {n}", if n == cur { "*" } else { " " }))
                    .collect();
                (true, out.join("\n"))
            }
            ["profile", name @ ..] => {
                let name = name.join(" ");
                match self.profile_command("profile_load", &name) {
                    Ok(()) => (true, tr("Loaded profile '{name}'").replace("{name}", &name)),
                    Err(e) => (false, e),
                }
            }
            [] | ["status"] => {
                let mut out = vec![format!("RouteDock: {}", if self.app_on { "on" } else { "off" })];
                if let Some(p) = self.glob["profile"].as_str().filter(|p| !p.is_empty()) {
                    out.push(format!("profile {p}"));
                }
                for p in &self.proxies {
                    let id = p["id"].as_str().unwrap_or("");
                    let ib = &p["inbound"];
                    out.push(format!(
                        "card    {:<24} {:<9} {} {}:{}",
                        p["name"].as_str().unwrap_or(""),
                        state_name(&self.manager.state(id)),
                        ib["type"].as_str().unwrap_or(""),
                        ib["host"].as_str().unwrap_or(""),
                        ib["port"]
                    ));
                }
                for (_, name, on) in &q.switches {
                    out.push(format!("switch  {name:<24} {}", if *on { "on" } else { "off" }));
                }
                for (_, name, members, cur) in &q.groups {
                    let now = members.iter().find(|(m, _)| m == cur).map(|(_, n)| n.as_str()).unwrap_or("?");
                    out.push(format!("group   {name:<24} {now}"));
                }
                (true, out.join("\n"))
            }
            [verb @ ("start" | "stop" | "restart"), "all"] => {
                let ids: Vec<String> = self.proxies.iter().filter_map(|p| p["id"].as_str().map(String::from)).collect();
                if *verb == "stop" {
                    self.stop_all();
                } else {
                    for id in &ids {
                        self.ctl(&[verb.to_string(), id.clone()]);
                    }
                }
                let text = match *verb {
                    "start" => tr("Started {n} cards"),
                    "stop" => tr("Stopped {n} cards"),
                    _ => tr("Restarted {n} cards"),
                };
                (true, text.replace("{n}", &ids.len().to_string()))
            }
            [verb @ ("start" | "stop" | "restart"), name] => {
                let Some(p) = card(self, name) else { return (false, tr("No card '{name}'").replace("{name}", name)) };
                let id = p["id"].as_str().unwrap_or("").to_string();
                self.restart_at.remove(&id);
                self.waiting_link.remove(&id);
                if *verb != "start" {
                    let _ = self
                        .manager
                        .stop_because(&id, &tr("from the command line"))
                        .recv_timeout(Duration::from_secs(10));
                }
                if *verb != "stop" {
                    if p["unlinked"] == json!(true) {
                        return (
                            false,
                            tr("'{name}' leads to no exit: it cannot start")
                                .replace("{name}", p["name"].as_str().unwrap_or("")),
                        );
                    }
                    let _ = self.manager.start(&p, &self.glob);
                }
                let text = match *verb {
                    "start" => tr("Started '{name}'"),
                    "stop" => tr("Stopped '{name}'"),
                    _ => tr("Restarted '{name}'"),
                };
                (true, text.replace("{name}", p["name"].as_str().unwrap_or("")))
            }
            ["switch", name, state @ ("on" | "off" | "toggle")] => {
                let Some((id, sname, on)) =
                    q.switches.iter().find(|(id, n, _)| id == name || n.eq_ignore_ascii_case(name))
                else {
                    return (false, tr("No switch '{name}'").replace("{name}", name));
                };
                let to = match *state {
                    "on" => true,
                    "off" => false,
                    _ => !on,
                };
                self.platform_command(&json!({"cmd": "set_switch", "id": id, "on": to}));
                (true, tr(if to { "Switch '{name}' on" } else { "Switch '{name}' off" }).replace("{name}", sname))
            }
            ["group", name, member @ ..] if !member.is_empty() => {
                let member = member.join(" ");
                let Some((gid, gname, members, _)) =
                    q.groups.iter().find(|(id, n, _, _)| id == name || n.eq_ignore_ascii_case(name))
                else {
                    return (false, tr("No hand-picked group '{name}'").replace("{name}", name));
                };
                let Some((mid, mname)) =
                    members.iter().find(|(id, n)| *id == member || n.eq_ignore_ascii_case(&member))
                else {
                    return (
                        false,
                        tr("'{member}' is not a member of '{group}'")
                            .replace("{member}", &member)
                            .replace("{group}", gname),
                    );
                };
                self.platform_command(&json!({"cmd": "select_member", "group": gid, "member": mid}));
                (true, tr("Group '{group}': {member}").replace("{group}", gname).replace("{member}", mname))
            }
            [state @ ("on" | "off")] => {
                self.home_power(*state == "on");
                (true, tr(if *state == "on" { "RouteDock on" } else { "RouteDock off" }))
            }
            _ => (false, crate::ctl::USAGE.to_string()),
        }
    }

    /// The rule tester: which way a card (or a router, as if a card were linked to it) would send a site / address
    /// (port, program, client), as text, and that way's links lit on the canvas. Worked out in the background: names
    /// are looked up and GeoIP / Geosite data is read (downloaded when it is not here), as the card would.
    fn rule_test(&mut self, client: u64, v: &Value) {
        use routedock_core::{rulefacts, ruletest};
        let key = v["card"].as_str().unwrap_or("").to_string();
        let ask = v["ask"].clone();
        let answer = move |lines: Vec<String>, links: Vec<usize>| json!({"ev": "rule_test", "ask": ask, "text": lines.join("\n"), "links": links});
        let host = v["host"].as_str().unwrap_or("").trim().to_string();
        if host.is_empty() {
            self.send_to(client, &answer(vec![tr("Type a site name or an address")], vec![]));
            return;
        }
        let q = ruletest::Query {
            host: host.clone(),
            port: v["port"].as_str().and_then(|s| s.trim().parse().ok()).unwrap_or(443),
            process: v["process"].as_str().unwrap_or("").trim().to_string(),
            source: v["source"].as_str().and_then(|s| s.trim().parse().ok()),
        };
        let (graph, glob, ruleset_dir) = (self.graph.clone(), self.glob.clone(), self.manager.ruleset_dir.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let Some(p) = rulefacts::asked_as(&graph, &key) else {
                // (deleted meanwhile: whoever asked waits for an answer)
                let said = answer(vec![tr("The rule test starts at a card, a router or an IF")], vec![]);
                let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.send_to(client, &said))));
                return;
            };
            let cfg = Value::Object(config::resolve(&p, &glob));
            let run_dir = routedock_core::singbox::guard::run_dir();
            let mut facts = rulefacts::Real { proxy: &p, glob: &glob, ruleset_dir, run_dir };
            // (a router alone has no card's settings)
            let cfg = matches!(graph::find(&graph, &key), Some(("inbound", _))).then_some(&cfg);
            let o = ruletest::judge(&p, cfg, &q, Some(&mut facts));
            let name = |b: &str| graph::find(&graph, b).map_or("?", |(_, n)| n["name"].as_str().unwrap_or("?")).into();
            let lines = ruletest::told(&o, &host, &name);
            let links = rulefacts::links_of(&graph, &key, &o);
            let said = answer(lines, links);
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.send_to(client, &said))));
        });
    }

    /// Whether block `a` leads to block `b`, as the canvas is linked now
    fn link_check(&mut self, client: u64, v: &Value) {
        let s = |k: &str| v[k].as_str().unwrap_or("");
        let Some(a) = routedock_core::linkcheck::check(&self.view, &self.graph, s("a"), s("b")) else { return };
        self.send_to(client, &a.to_json());
    }

    fn route_of(&mut self, client: u64, id: &str, message: &str) {
        let ways: Vec<(String, bool)> = self
            .view
            .paths
            .keys()
            .filter(|(card, ..)| card == id)
            .map(|(_, exit, rule)| (exit.clone(), *rule))
            .collect();
        let way = conn_of_line(message)
            .and_then(|(who, target)| self.manager.route_of(id, &who, target.as_deref()))
            .or_else(|| (ways.len() == 1).then(|| ways[0].clone()));
        let links: Vec<usize> =
            way.and_then(|(e, rule)| self.view.paths.get(&(id.to_string(), e, rule)).cloned()).unwrap_or_default();
        let error = if links.is_empty() {
            tr("This connection's way is no longer known (only recent connections of running cards are)")
        } else {
            String::new()
        };
        self.send_to(client, &json!({"ev": "route", "links": links, "error": error}));
    }

    /// bytes per second going up (toward the exit) and down (back to the card), and connections opened, on each
    /// canvas link over the last tick: each running card's traffic on each way (exit block, by a router rule or
    /// not; from its sing-box connections) counted on the links of that way
    fn send_flow(&mut self) {
        let n = self.view.links.len();
        let (mut up, mut down, mut conns) = (vec![0.0f64; n], vec![0.0f64; n], vec![0.0f64; n]);
        let mut now: HashMap<crate::canvas::Way, [f64; 3]> = HashMap::new();
        for p in &self.proxies {
            let id = p["id"].as_str().unwrap_or("");
            for ((exit, rule), t) in self.manager.way_totals(id) {
                now.insert((id.to_string(), exit, rule), t);
            }
        }
        for (key, total) in &now {
            let before = self.flow_last.get(key).copied().unwrap_or(*total);
            let delta: Vec<f64> = (0..3).map(|k| (total[k] - before[k]).max(0.0)).collect();
            if delta.iter().any(|d| *d > 0.0) {
                for li in self.view.paths.get(key).into_iter().flatten() {
                    up[*li] += delta[0];
                    down[*li] += delta[1];
                    conns[*li] += delta[2];
                }
            }
        }
        self.flow_last = now;
        let sent: Vec<f64> = (0..n).map(|i| up[i] + down[i] + conns[i]).collect();
        // nothing flowing now and nothing shown: no message
        if sent.iter().all(|r| *r == 0.0) && self.flow_sent.iter().all(|r| *r == 0.0) {
            return;
        }
        self.broadcast(&json!({"ev": "flow", "up": up, "down": down, "conns": conns}));
        self.flow_sent = sent;
    }
}

/// the settings page's sing-box line: the program the cards use and its version
fn engine_text(glob: &Map<String, Value>) -> String {
    match routedock_core::singbox::find_binary(glob) {
        Some(exe) => match routedock_core::singbox::version::of(&exe) {
            Some(v) => format!("sing-box {v} · {}", exe.display()),
            None => exe.display().to_string(),
        },
        None => tr("sing-box was not found"),
    }
}

/// one more second in a last-minute history
fn push_point<T: Default + Clone>(h: &mut VecDeque<T>, v: T) {
    if h.is_empty() {
        h.extend(std::iter::repeat_n(T::default(), STAT_POINTS));
    }
    h.push_back(v);
    while h.len() > STAT_POINTS {
        h.pop_front();
    }
}

/// What "Check exit IP and DNS" found, as the dialog shows it
pub fn exit_info_text(info: &routedock_core::probe::ExitInfo) -> String {
    let line = |s: &routedock_core::probe::Seen| {
        let mut l = s.ip.clone();
        let more: Vec<&str> = [s.country.as_str(), s.asn.as_str()].into_iter().filter(|x| !x.is_empty()).collect();
        if !more.is_empty() {
            l += &format!(" ({})", more.join(" · "));
        }
        l
    };
    let mut out =
        vec![format!("{}: {}", tr("Address sites see"), info.ip.as_ref().map(line).unwrap_or_else(|| "?".into()))];
    out.push(String::new());
    if info.dns.is_empty() {
        out.push(tr("No DNS server was seen (the names were not looked up)"));
    } else {
        out.push(format!("{}:", tr("DNS servers that look names up")));
        out.extend(info.dns.iter().map(|d| format!("  {}", line(d))));
        let country = info.ip.as_ref().map(|i| i.country.as_str()).unwrap_or("");
        if !country.is_empty() && info.dns.iter().any(|d| !d.country.is_empty() && d.country != country) {
            out.push(String::new());
            out.push(tr("Some DNS servers are in another country than the exit: the sites you visit can be seen there, and location-based sites may notice"));
        }
    }
    out.join(
        "
",
    )
}

/// a speed for a badge: "85 Mbps", "4.2 Mbps", "1.2 Gbps"
fn mbps_text(m: f64) -> String {
    if m >= 1000.0 {
        format!("{:.1} Gbps", m / 1000.0)
    } else if m >= 10.0 {
        format!("{m:.0} Mbps")
    } else {
        format!("{m:.1} Mbps")
    }
}

/// a block's badge after a speed test: "↓ 85 ↑ 20 Mbps" (just the download when the upload failed)
fn speed_badge(s: &routedock_core::speedtest::Speed) -> String {
    match &s.up {
        Ok(u) => format!("↓ {} ↑ {}", mbps_text(s.down.mbps).trim_end_matches(" Mbps"), mbps_text(u.mbps)),
        Err(_) => format!("↓ {}", mbps_text(s.down.mbps)),
    }
}

/// a ms value as the results show it
fn ms_text(v: f64) -> String {
    if v < 10.0 { format!("{v:.1} ms") } else { format!("{v:.0} ms") }
}

/// pings in a line: "median 41 ms · lowest 39 · jitter 3 ms · lost 0/10"
pub fn ping_line(st: &routedock_core::speedtest::LatencyStats) -> String {
    let (Some(med), Some(min), Some(jit)) = (st.median(), st.min(), st.jitter()) else {
        return tr("no answer ({lost} lost)").replace("{lost}", &st.lost.to_string());
    };
    tr("median {median} · lowest {min} · jitter {jitter} · lost {lost}/{sent}")
        .replace("{median}", &ms_text(med))
        .replace("{min}", &ms_text(min))
        .replace("{jitter}", &ms_text(jit))
        .replace("{lost}", &st.lost.to_string())
        .replace("{sent}", &st.sent().to_string())
}

/// the speed test's result, a line each (the log, "Copy result"): the server, idle pings and latency, the
/// download and the upload with their pings under load
pub fn speed_text(s: &routedock_core::speedtest::Speed) -> String {
    use routedock_core::log::fmt_size;
    let transfer = |t: &routedock_core::speedtest::Transfer| {
        let mut l = format!(
            "{} · {}",
            mbps_text(t.mbps),
            tr("{size} in {secs} s")
                .replace("{size}", &fmt_size(t.bytes as f64))
                .replace("{secs}", &format!("{:.1}", t.secs))
        );
        if t.peak_mbps > 0.0 {
            l += &format!(" · {}", tr("steady {rate}").replace("{rate}", &mbps_text(t.steady_mbps)));
            l += &format!(" · {}", tr("peak {rate}").replace("{rate}", &mbps_text(t.peak_mbps)));
        }
        l += &format!(" · {}", tr("{n} connections").replace("{n}", &t.streams.to_string()));
        format!("{l}\n  {}: {}", tr("Ping under load"), ping_line(&t.loaded))
    };
    let mut out = vec![format!("{}: {}", tr("Server"), s.server.name())];
    out.push(format!("{}: {}", tr("Ping"), ping_line(&s.idle)));
    if let Some(p) = s.latency {
        out.push(format!(
            "{}: {} ({} {} · {} {} · TLS {} · {} {})",
            tr("Latency"),
            ms_text(p.first_byte),
            tr("Proxy"),
            ms_text(p.proxy),
            tr("Connect"),
            ms_text(p.connect - p.proxy),
            ms_text(p.tls - p.connect),
            tr("Waiting"),
            ms_text(p.first_byte - p.sent)
        ));
    }
    out.push(format!("{}: {}", tr("Download"), transfer(&s.down)));
    let up_name = s.up_server.as_ref().map(|u| format!(" ({})", u.name())).unwrap_or_default();
    out.push(match &s.up {
        Ok(u) => format!("{}{up_name}: {}", tr("Upload"), transfer(u)),
        Err(e) => format!("{}{up_name}: {}", tr("Upload"), tr("not measured ({reason})").replace("{reason}", e)),
    });
    out.join("\n")
}

fn name_of(p: &Value) -> String {
    p["name"].as_str().unwrap_or("").to_string()
}

/// the memory choices of a VPN bypass VM (MB; at least bypass::MIN_MEMORY_MB)
pub const BYPASS_MEMORY: [u32; 7] = [200, 256, 384, 512, 768, 1024, 2048];

/// a fixed address as pd-agent will check it (the same rules, so the VM never gets one it refuses)
fn check_static(req: &Value) -> Result<(), String> {
    use std::net::{IpAddr, Ipv4Addr};
    let s = |k: &str| req[k].as_str().unwrap_or("").to_string();
    let cidr = s("address");
    let (ip, prefix) = cidr.split_once('/').ok_or_else(|| tr("Address: like 192.168.0.50/24"))?;
    let ip: Ipv4Addr = ip.parse().map_err(|_| tr("Address: like 192.168.0.50/24"))?;
    let prefix: u32 =
        prefix.parse().ok().filter(|p| (1..=32).contains(p)).ok_or_else(|| tr("Address: like 192.168.0.50/24"))?;
    let gw: Ipv4Addr = s("gateway").parse().map_err(|_| tr("Gateway: like 192.168.0.1"))?;
    let mask = u32::MAX << (32 - prefix);
    if u32::from(ip) & mask != u32::from(gw) & mask {
        return Err(tr("The gateway must be in the address's network"));
    }
    let dns: Vec<&str> = req["dns"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if dns.is_empty() || dns.iter().any(|d| d.parse::<IpAddr>().is_err()) {
        return Err(tr("DNS servers: addresses like 1.1.1.1, 8.8.8.8"));
    }
    Ok(())
}

/// the first direct line VM this card leaves through that the user switched off (or never set up)
fn vm_switched_off(p: &Value) -> Option<String> {
    use routedock_core::bypass;
    let names = bypass::instances_in(p);
    if names.is_empty() {
        return None;
    }
    let store = bypass::Store::load();
    names.into_iter().find(|n| store.get(n).is_none_or(|i| !i.enabled))
}

/// the newest `<prefix>…<suffix>` file in `dir` (by name: they carry their date)
fn newest_file(dir: &Path, prefix: &str, suffix: &str) -> Option<PathBuf> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with(prefix) && n.ends_with(suffix))
        .collect();
    names.sort();
    names.pop().map(|n| dir.join(n))
}

/// when the newest such file was written (Unix seconds, 0 = none)
fn newest_mtime(dir: &Path, prefix: &str, suffix: &str) -> i64 {
    newest_file(dir, prefix, suffix)
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod route_tests {
    use super::conn_of_line;

    #[test]
    fn connection_lines_give_client_and_destination() {
        assert_eq!(
            conn_of_line("127.0.0.1:5000 -> example.com:443"),
            Some(("127.0.0.1:5000".into(), Some("example.com:443".into())))
        );
        assert_eq!(
            conn_of_line("127.0.0.1:5000 -> 1.1.1.1:53 UDP"),
            Some(("127.0.0.1:5000".into(), Some("1.1.1.1:53".into())))
        );
        assert_eq!(
            conn_of_line("[::1]:5000 -> example.com:443 closed · normal close · ↑ 1 KB ↓ 2 KB · 1.0s"),
            Some(("[::1]:5000".into(), Some("example.com:443".into())))
        );
        assert_eq!(
            conn_of_line("127.0.0.1:5000 UDP session ended · ↑ 1 B ↓ 2 B · 0.5s"),
            Some(("127.0.0.1:5000".into(), None))
        );
        assert_eq!(conn_of_line("Card started"), None);
        assert_eq!(conn_of_line("sing-box: something UDP failed"), None);
    }
}
