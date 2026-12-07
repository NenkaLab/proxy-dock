//! How each direct line VM is doing, and the watchdog that keeps it working.
//!
//! The state lives here, apart from the [`super::hub`] lock (a VM start holds that for a minute), so the window can
//! always show it. The watchdog checks every VM a card (or the user's switch) holds:
//!
//! 1. pd-agent's own status (through the helper): the network card's link, an address and a gateway, its SOCKS5
//!    server;
//! 2. a SOCKS5 CONNECT through the VM's relay to 1.1.1.1:443 and 8.8.8.8:443 (the way the cards go);
//! 3. when both fail, a CONNECT to the gateway itself: an answer (or "refused") means the gateway is there and the
//!    internet beyond it is not; "host unreachable" means the gateway does not answer (no ARP reply).
//!
//! It checks every [`CHECK_EVERY`], sooner when sing-box logs failures through a VM ([`note_failure`]). A VM that
//! stays broken is recovered in steps (when the instance's "Recover automatically" is on): its address is asked for
//! again (DHCP), then the VM is restarted; its relay port and account stay, so the cards go on without a restart.
//! Restarts are limited ([`RESTART_GAP`], [`RESTARTS_PER_HOUR`]); past that it gives up and says why.

use super::hub::Endpoint;
use crate::i18n::tr;
use crate::log::Level;
use crate::sync::Locked;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// a working VM is checked this often
pub const CHECK_EVERY: Duration = Duration::from_secs(150);
/// a broken one this often
const RECHECK_EVERY: Duration = Duration::from_secs(15);
/// failures sing-box logs through a VM within [`FAILURE_WINDOW`] that make it checked at once
const FAILURE_BURST: usize = 4;
const FAILURE_WINDOW: Duration = Duration::from_secs(30);
/// failures counted for the "unsteady" state and the details
const RECENT: Duration = Duration::from_secs(300);
/// at least this long between two restarts of one VM, and at most this many in an hour
pub const RESTART_GAP: Duration = Duration::from_secs(600);
pub const RESTARTS_PER_HOUR: usize = 3;
/// the addresses the probe reaches (port 443): two operators, so one being down is not the VM's fault
const PROBES: [Ipv4Addr; 2] = [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)];
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// what a VM is doing; the `key` goes to the window, which picks its colour and icon from it
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// not running for ProxyDock
    Off,
    /// being started (the step in [`Health::step`])
    Starting,
    /// started, the first check not done yet
    Checking,
    Healthy,
    /// the probe works but connections through it have been failing
    Unsteady,
    /// the network card has no link (cable out, Wi-Fi off): nothing to recover until it comes back
    NoLink,
    /// no address or gateway (DHCP gave none)
    NoAddress,
    /// the gateway does not answer (no ARP reply)
    GatewayDown,
    /// the gateway answers, the internet beyond it does not
    InternetDown,
    /// pd-agent or its SOCKS5 server does not answer, or the VM is not running
    AgentDown,
    /// being recovered (the step in [`Health::step`])
    Recovering,
    /// broken, and no more automatic restarts for now
    GaveUp,
    /// could not start (the message says why)
    Error,
}

impl Phase {
    pub fn key(self) -> &'static str {
        match self {
            Phase::Off => "off",
            Phase::Starting => "starting",
            Phase::Checking => "checking",
            Phase::Healthy => "healthy",
            Phase::Unsteady => "unsteady",
            Phase::NoLink => "no_link",
            Phase::NoAddress => "no_address",
            Phase::GatewayDown => "gateway_down",
            Phase::InternetDown => "internet_down",
            Phase::AgentDown => "agent_down",
            Phase::Recovering => "recovering",
            Phase::GaveUp => "gave_up",
            Phase::Error => "error",
        }
    }

    /// the state in words
    pub fn text(self) -> String {
        tr(match self {
            Phase::Off => "Not running",
            Phase::Starting => "Starting",
            Phase::Checking => "Checking",
            Phase::Healthy => "Working",
            Phase::Unsteady => "Unsteady",
            Phase::NoLink => "Network card not connected",
            Phase::NoAddress => "No address from the router",
            Phase::GatewayDown => "Gateway does not answer",
            Phase::InternetDown => "No internet past the gateway",
            Phase::AgentDown => "VM does not answer",
            Phase::Recovering => "Recovering",
            Phase::GaveUp => "Recovery stopped",
            Phase::Error => "Could not start",
        })
    }

    /// broken in a way recovering may fix
    pub fn broken(self) -> bool {
        matches!(self, Phase::NoAddress | Phase::GatewayDown | Phase::InternetDown | Phase::AgentDown)
    }

    /// "good" / "warn" / "bad" / "busy" / "off": the window's colour
    pub fn tone(self) -> &'static str {
        match self {
            Phase::Healthy => "good",
            Phase::Unsteady | Phase::NoLink => "warn",
            Phase::Starting | Phase::Checking | Phase::Recovering => "busy",
            Phase::Off => "off",
            _ => "bad",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Health {
    pub phase: Phase,
    /// what a start or a recovery is doing now; or why it could not start / gave up
    pub step: String,
    /// pd-agent's last status (ip, gateway, mac, mode, uptime_s, mem_*)
    pub agent: Value,
    pub latency_ms: Option<u64>,
    /// unix seconds of the last check
    pub checked: Option<u64>,
    /// failures sing-box logged through it
    failures: VecDeque<Instant>,
    /// consecutive checks that found it broken
    bad_checks: u32,
    /// the recovery steps taken since it last worked: 0 none, 1 address asked again, 2 restarted
    ladder: u8,
    restarts: VecDeque<Instant>,
    /// unix seconds of the last recovery and how many there were since ProxyDock started
    pub last_recovery: Option<u64>,
    pub recoveries: u32,
    next_check: Option<Instant>,
    /// the helper cannot recover a VM on this system (it is only watched)
    unsupported: bool,
}

impl Default for Health {
    fn default() -> Self {
        Health {
            phase: Phase::Off,
            step: String::new(),
            agent: Value::Null,
            latency_ms: None,
            checked: None,
            failures: VecDeque::new(),
            bad_checks: 0,
            ladder: 0,
            restarts: VecDeque::new(),
            last_recovery: None,
            recoveries: 0,
            next_check: None,
            unsupported: false,
        }
    }
}

impl Health {
    fn recent_failures(&self) -> usize {
        self.failures.iter().filter(|t| t.elapsed() < RECENT).count()
    }
}

struct Store {
    map: Mutex<HashMap<String, Health>>,
    /// bumped on every change (the window sends the settings again when it moves)
    revision: AtomicU64,
    /// wakes the watchdog early
    wake: Condvar,
    wake_flag: Mutex<bool>,
    /// log lines for the window to take ([`take_logs`])
    logs: Mutex<Vec<(Level, String)>>,
    /// what happened to the VMs, for the controller to take ([`take_events`])
    events: Mutex<Vec<(String, VmEvent)>>,
}

/// A VM came up: the cards waiting for it (auto-restart) can start, the running ones may need its new port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VmEvent {
    /// it started (a card's start or the user's switch)
    Started,
    /// the watchdog restarted it; `moved`: its relay is on another port now (the running cards must restart)
    Restarted { moved: bool },
}

fn store() -> &'static Store {
    static S: OnceLock<Store> = OnceLock::new();
    S.get_or_init(|| Store {
        map: Mutex::new(HashMap::new()),
        revision: AtomicU64::new(0),
        wake: Condvar::new(),
        wake_flag: Mutex::new(false),
        logs: Mutex::new(vec![]),
        events: Mutex::new(vec![]),
    })
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn update<R>(name: &str, f: impl FnOnce(&mut Health) -> R) -> R {
    let s = store();
    let r = f(s.map.locked().entry(name.to_string()).or_default());
    s.revision.fetch_add(1, Ordering::SeqCst);
    r
}

fn log(level: Level, message: String) {
    store().logs.locked().push((level, message));
    store().revision.fetch_add(1, Ordering::SeqCst);
}

/// What the watchdog did since the last call (the controller puts it in the log).
pub fn take_logs() -> Vec<(Level, String)> {
    std::mem::take(&mut *store().logs.locked())
}

/// What happened to the VMs since the last call (the controller starts the cards waiting for one).
pub fn take_events() -> Vec<(String, VmEvent)> {
    std::mem::take(&mut *store().events.locked())
}

pub(crate) fn event(name: &str, e: VmEvent) {
    store().events.locked().push((name.to_string(), e));
}

/// changes so far (the window compares it with the one it last sent)
pub fn revision() -> u64 {
    store().revision.load(Ordering::SeqCst)
}

pub fn get(name: &str) -> Health {
    store().map.locked().get(name).cloned().unwrap_or_default()
}

/// a start or a recovery moved on (the helper's progress lines)
pub fn set_step(name: &str, step: &str) {
    update(name, |h| h.step = step.to_string());
}

pub(crate) fn starting(name: &str) {
    update(name, |h| {
        h.phase = Phase::Starting;
        h.step = String::new();
    });
}

pub(crate) fn started(name: &str, agent: &Value) {
    let addr = |k: &str| agent[k].as_str().unwrap_or("?").to_string();
    log(
        Level::Info,
        tr("Direct line \"{name}\": the VM runs (address {ip}, gateway {gateway})")
            .replace("{name}", &super::label(name))
            .replace("{ip}", &addr("ip"))
            .replace("{gateway}", &addr("gateway")),
    );
    update(name, |h| {
        h.phase = Phase::Checking;
        h.step = String::new();
        h.agent = agent.clone();
        h.bad_checks = 0;
        h.ladder = 0;
        h.next_check = Some(Instant::now());
    });
    event(name, VmEvent::Started);
    ensure_watchdog();
    wake();
}

/// a line for the app's log from the direct line's side (the hub: why a VM stops)
pub(crate) fn note(level: Level, message: String) {
    log(level, message);
}

pub(crate) fn failed_to_start(name: &str, why: &str) {
    update(name, |h| {
        h.phase = Phase::Error;
        h.step = why.to_string();
    });
}

pub(crate) fn stopped(name: &str) {
    update(name, |h| {
        let keep = (h.last_recovery, h.recoveries, h.restarts.clone(), h.unsupported);
        *h = Health::default();
        (h.last_recovery, h.recoveries, h.restarts, h.unsupported) = keep;
    });
}

/// every VM stopped (the helper is gone)
pub(crate) fn all_stopped() {
    let names: Vec<String> = store().map.locked().keys().cloned().collect();
    for n in names {
        stopped(&n);
    }
}

/// Check now (the window's "Check now", or a card's failures).
pub fn check_now(name: &str) {
    update(name, |h| h.next_check = Some(Instant::now()));
    wake();
}

fn wake() {
    let s = store();
    *s.wake_flag.locked() = true;
    s.wake.notify_all();
}

/// The sing-box outbound tag of a VM ("bypass", "bypass:<name>") -> the instance, None when it is not one.
pub fn instance_of_tag(tag: &str) -> Option<String> {
    if tag == "bypass" {
        return Some(String::new());
    }
    tag.strip_prefix("bypass:").map(str::to_string)
}

/// Whether a connection error through a VM points at the VM rather than at the site: "host unreachable" (code 4),
/// a general failure (1: timeouts too), or the relay itself gone. "Network unreachable" (3) is IPv6 (the VM has
/// none), "refused" (5) is the site's answer.
pub fn is_vm_fault(err: &str) -> bool {
    ["code=4", "code=1", "EOF", "connection refused", "actively refused", "forcibly closed"]
        .iter()
        .any(|k| err.contains(k))
}

/// sing-box logged a failed connection through instance `name`; a burst of them gets it checked at once.
pub fn note_failure(name: &str) {
    // (quietly: a stream of failures must not send the window the settings each second; the check that follows
    // shows the count)
    let burst = {
        let mut map = store().map.locked();
        let h = map.entry(name.to_string()).or_default();
        let now = Instant::now();
        h.failures.push_back(now);
        while h.failures.front().is_some_and(|t| t.elapsed() > RECENT) {
            h.failures.pop_front();
        }
        let burst = h.failures.iter().filter(|t| now.duration_since(**t) < FAILURE_WINDOW).count() >= FAILURE_BURST
            && h.next_check.is_some_and(|t| t > now)
            && matches!(h.phase, Phase::Healthy | Phase::Unsteady);
        if burst {
            h.next_check = Some(now);
        }
        burst
    };
    if burst {
        wake();
    }
}

/// what to add to a failed connection's log line through `name` ("" when the VM is fine)
pub fn hint(name: &str) -> String {
    let h = get(name);
    if h.phase.broken() || matches!(h.phase, Phase::NoLink | Phase::Recovering | Phase::GaveUp) {
        format!(
            " - {}",
            tr("direct line \"{name}\": {state}")
                .replace("{name}", &super::label(name))
                .replace("{state}", &h.phase.text())
        )
    } else {
        String::new()
    }
}

/// The window's view of instance `name`: state key, words, tone, step and details.
pub fn to_json(name: &str) -> Value {
    let h = get(name);
    let a = &h.agent;
    let mut lines: Vec<String> = vec![];
    if let Some(ip) = a["ip"].as_str() {
        let gw = a["gateway"].as_str().unwrap_or("-");
        lines.push(format!("{} {ip} · {} {gw}", tr("Address"), tr("Gateway")));
    }
    if let Some(mac) = a["mac"].as_str() {
        let mode = if a["mode"] == json!("static") { tr("Fixed address") } else { tr("Automatic (DHCP)") };
        lines.push(format!("MAC {mac} · {mode}"));
    }
    if let Some(up) = a["uptime_s"].as_u64() {
        let (total, avail) = (a["mem_total_kb"].as_u64().unwrap_or(0), a["mem_available_kb"].as_u64().unwrap_or(0));
        let mut l = tr("Up {time}").replace("{time}", &duration_text(up));
        if total > 0 {
            l += &format!(" · {} {} / {} MB", tr("Memory"), (total - avail.min(total)) / 1024, total / 1024);
        }
        lines.push(l);
    }
    if let Some(t) = h.checked {
        let ago = unix_now().saturating_sub(t);
        let mut l = tr("Checked {time} ago").replace("{time}", &duration_text(ago));
        if let Some(ms) = h.latency_ms {
            l += &format!(" · {ms} ms");
        }
        let f = h.recent_failures();
        if f > 0 {
            l += &format!(" · {}", tr("{n} failed connections in 5 min").replace("{n}", &f.to_string()));
        }
        lines.push(l);
    }
    if let Some(t) = h.last_recovery {
        let ago = unix_now().saturating_sub(t);
        lines.push(
            tr("Recovered {n} times, last {time} ago")
                .replace("{n}", &h.recoveries.to_string())
                .replace("{time}", &duration_text(ago)),
        );
    }
    json!({
        "state": h.phase.key(),
        "state_text": h.phase.text(),
        "tone": h.phase.tone(),
        "step": h.step,
        "details": lines.join("\n"),
    })
}

fn duration_text(s: u64) -> String {
    if s < 60 {
        tr("{n} s").replace("{n}", &s.to_string())
    } else if s < 3600 {
        tr("{n} min").replace("{n}", &(s / 60).to_string())
    } else if s < 86400 {
        tr("{n} h {m} min").replace("{n}", &(s / 3600).to_string()).replace("{m}", &(s % 3600 / 60).to_string())
    } else {
        tr("{n} d {m} h").replace("{n}", &(s / 86400).to_string()).replace("{m}", &(s % 86400 / 3600).to_string())
    }
}

// ---- the probe ----

/// what a SOCKS5 CONNECT through the relay got
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// connected (the time the CONNECT took)
    Ok(Duration),
    /// the VM's SOCKS5 server refused it with this reply code (1 failure, 3 network / 4 host unreachable,
    /// 5 refused, ...)
    Code(u8),
    /// no answer in time
    Timeout,
    /// the relay or the VM's SOCKS5 server is not there (no connection, closed, wrong account)
    Down(String),
}

/// One SOCKS5 CONNECT to `to` through the relay `ep` (username/password).
pub fn connect(ep: &Endpoint, to: SocketAddr, timeout: Duration) -> Reply {
    let relay = SocketAddr::from(([127, 0, 0, 1], ep.port));
    let mut s = match TcpStream::connect_timeout(&relay, Duration::from_secs(3)) {
        Ok(s) => s,
        Err(e) => return Reply::Down(e.to_string()),
    };
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
    let _ = s.set_nodelay(true);
    let down = |e: std::io::Error| {
        if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) {
            Reply::Timeout
        } else {
            Reply::Down(e.to_string())
        }
    };
    let mut buf = [0u8; 2];
    if let Err(e) = s.write_all(&[5, 1, 2]).and_then(|_| s.read_exact(&mut buf)) {
        return down(e);
    }
    if buf != [5, 2] {
        return Reply::Down(format!("socks method {buf:?}"));
    }
    let mut auth = vec![1, ep.user.len() as u8];
    auth.extend(ep.user.as_bytes());
    auth.push(ep.pass.len() as u8);
    auth.extend(ep.pass.as_bytes());
    if let Err(e) = s.write_all(&auth).and_then(|_| s.read_exact(&mut buf)) {
        return down(e);
    }
    if buf[1] != 0 {
        return Reply::Down("socks auth".into());
    }
    let mut req = vec![5, 1, 0];
    match to.ip() {
        IpAddr::V4(ip) => {
            req.push(1);
            req.extend(ip.octets());
        }
        IpAddr::V6(ip) => {
            req.push(4);
            req.extend(ip.octets());
        }
    }
    req.extend(to.port().to_be_bytes());
    let t0 = Instant::now();
    let mut head = [0u8; 2];
    if let Err(e) = s.write_all(&req).and_then(|_| s.read_exact(&mut head)) {
        return down(e);
    }
    if head[1] == 0 { Reply::Ok(t0.elapsed()) } else { Reply::Code(head[1]) }
}

/// What a check found: the phase and the latency of the probe that worked.
pub fn diagnose(agent: Option<&Value>, ep: &Endpoint) -> (Phase, Option<Duration>) {
    let Some(a) = agent else { return (Phase::AgentDown, None) };
    if a["link"] == json!(false) {
        return (Phase::NoLink, None);
    }
    if !a["ip"].is_string() || !a["gateway"].is_string() {
        return (Phase::NoAddress, None);
    }
    if a["singbox"] == json!(false) {
        return (Phase::AgentDown, None);
    }
    let mut down = false;
    for ip in PROBES {
        match connect(ep, SocketAddr::from((ip, 443)), PROBE_TIMEOUT) {
            Reply::Ok(d) => return (Phase::Healthy, Some(d)),
            Reply::Down(_) => down = true,
            Reply::Code(_) | Reply::Timeout => {}
        }
    }
    if down {
        return (Phase::AgentDown, None);
    }
    // is the gateway there? (an answer or "refused" on any port: yes; "host unreachable": no ARP reply)
    let gw: Option<IpAddr> = a["gateway"].as_str().and_then(|g| g.parse().ok());
    if let Some(gw) = gw {
        for port in [53, 80] {
            match connect(ep, SocketAddr::new(gw, port), Duration::from_secs(6)) {
                Reply::Ok(_) | Reply::Code(5) => return (Phase::InternetDown, None),
                Reply::Code(4) => return (Phase::GatewayDown, None),
                _ => {}
            }
        }
    }
    (Phase::GatewayDown, None)
}

// ---- the watchdog ----

fn ensure_watchdog() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        std::thread::Builder::new().name("bypass-watchdog".into()).spawn(watchdog).ok();
    });
}

fn watchdog() {
    loop {
        {
            let s = store();
            let flag = s.wake_flag.locked();
            let (mut flag, _) = s.wake.wait_timeout_while(flag, Duration::from_secs(5), |f| !*f).unwrap();
            *flag = false;
        }
        let held = super::hub::hub().lock().map(|h| h.held()).unwrap_or_default();
        for (name, ep) in held {
            let due = get(&name).next_check.is_some_and(|t| t <= Instant::now());
            if due {
                check(&name, &ep);
            }
        }
    }
}

/// One check of a held VM, and the next recovery step when it is broken.
fn check(name: &str, ep: &Endpoint) {
    // (pd-agent's status goes through the helper; a start or a recovery holding it: later)
    let agent = match super::hub::hub().try_lock() {
        Ok(mut h) => {
            if !h.running(name) {
                return;
            }
            h.status(name).ok().map(|r| r["agent"].clone()).filter(|a| a.is_object())
        }
        Err(_) => {
            update(name, |h| h.next_check = Some(Instant::now() + Duration::from_secs(5)));
            return;
        }
    };
    let (mut phase, latency) = diagnose(agent.as_ref(), ep);
    let before = get(name);
    let auto = super::Store::load().get(name).is_none_or(|i| i.auto_recover);
    let act = update(name, |h| {
        match h.phase {
            // (a start or a recovery runs: leave it)
            Phase::Starting | Phase::Recovering => {
                h.next_check = Some(Instant::now() + RECHECK_EVERY);
                return None;
            }
            // (stopped meanwhile)
            Phase::Off => return None,
            _ => {}
        }
        if let Some(a) = &agent {
            h.agent = a.clone();
        }
        h.checked = Some(unix_now());
        h.latency_ms = latency.map(|d| d.as_millis() as u64);
        if phase == Phase::Healthy {
            if h.recent_failures() >= FAILURE_BURST * 2 {
                phase = Phase::Unsteady;
            }
            if h.ladder > 0 {
                h.last_recovery = Some(unix_now());
                h.recoveries += 1;
                log(Level::Info, tr("Direct line \"{name}\" works again").replace("{name}", &super::label(name)));
            }
            h.bad_checks = 0;
            h.ladder = 0;
            h.step = String::new();
            h.phase = phase;
            h.next_check =
                Some(Instant::now() + if phase == Phase::Unsteady { RECHECK_EVERY * 4 } else { CHECK_EVERY });
            return None;
        }
        h.next_check = Some(Instant::now() + RECHECK_EVERY);
        if phase == Phase::NoLink {
            // (nothing a restart could fix: wait for the link)
            h.phase = phase;
            h.bad_checks = 0;
            return None;
        }
        if h.unsupported {
            h.phase = phase;
            return None;
        }
        if h.phase == Phase::GaveUp {
            // (it stays given up until it works again, or the hour has room for another restart)
            if !restart_allowed(h) {
                return None;
            }
            h.ladder = 1;
        }
        h.phase = phase;
        h.bad_checks += 1;
        // (one bad check may be a moment's trouble: act on the second)
        if !auto || h.bad_checks < 2 {
            return None;
        }
        Some(if h.ladder == 0 && phase != Phase::AgentDown { Step::Renew } else { Step::Restart })
    });
    // (a change of state goes to the log once; a recovery says it itself)
    let after = get(name);
    let fault = |p: Phase| p.broken() || matches!(p, Phase::NoLink | Phase::Unsteady);
    if act.is_none() && after.phase != before.phase {
        let label = super::label(name);
        if fault(after.phase) {
            log(
                Level::Warn,
                tr("Direct line \"{name}\": {state}").replace("{name}", &label).replace("{state}", &after.phase.text()),
            );
        } else if after.phase == Phase::Healthy && fault(before.phase) && before.ladder == 0 {
            log(Level::Info, tr("Direct line \"{name}\" works again").replace("{name}", &label));
        }
    }
    let Some(step) = act else { return };
    if step == Step::Restart {
        let allowed = update(name, |h| {
            if restart_allowed(h) {
                true
            } else if h.restarts.len() < RESTARTS_PER_HOUR {
                // (restarted a moment ago: the next one waits its turn)
                let wait = h.restarts.back().map_or(Duration::ZERO, |t| RESTART_GAP.saturating_sub(t.elapsed()));
                h.step = tr("Next restart in {time}").replace("{time}", &duration_text(wait.as_secs()));
                false
            } else {
                h.phase = Phase::GaveUp;
                h.step = tr("The VM was restarted {n} times in the last hour; it keeps failing, so the line itself may be the trouble (an internet provider that gives one address per line, for example: try a fixed address)")
                    .replace("{n}", &h.restarts.len().to_string());
                false
            }
        });
        if !allowed {
            let h = get(name);
            if h.phase == Phase::GaveUp && before.phase != Phase::GaveUp {
                log(
                    Level::Error,
                    tr("Direct line \"{name}\": recovery gave up: {why}")
                        .replace("{name}", &super::label(name))
                        .replace("{why}", &h.step),
                );
            }
            return;
        }
    }
    recover(name, step, phase);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Renew,
    Restart,
}

fn restart_allowed(h: &mut Health) -> bool {
    while h.restarts.front().is_some_and(|t| t.elapsed() > Duration::from_secs(3600)) {
        h.restarts.pop_front();
    }
    h.restarts.len() < RESTARTS_PER_HOUR && h.restarts.back().is_none_or(|t| t.elapsed() >= RESTART_GAP)
}

fn recover(name: &str, step: Step, found: Phase) {
    let label = super::label(name);
    let (what, msg) = match step {
        Step::Renew => {
            (tr("Asking for an address again..."), "Direct line \"{name}\": {state}, asking for an address again")
        }
        Step::Restart => (tr("Restarting the VM..."), "Direct line \"{name}\": {state}, restarting the VM"),
    };
    log(Level::Warn, tr(msg).replace("{name}", &label).replace("{state}", &found.text()));
    update(name, |h| {
        h.phase = Phase::Recovering;
        h.step = what;
        h.bad_checks = 0;
        h.ladder = if step == Step::Renew { 1 } else { 2 };
        if step == Step::Restart {
            h.restarts.push_back(Instant::now());
        }
    });
    let net = super::Store::load().get(name).map(|i| i.net_request()).unwrap_or(json!({"op": "net", "mode": "dhcp"}));
    let r = {
        let mut hub = super::hub::hub().locked();
        match step {
            Step::Renew => hub.renew(name, &net),
            Step::Restart => hub.restart(name, &net),
        }
    };
    let failed = r.as_ref().err().cloned();
    update(name, |h| {
        if let Ok(v) = &r
            && v["status"].is_object()
        {
            h.agent = v["status"].clone();
        }
        h.phase = found;
        h.step = failed.clone().unwrap_or_default();
        // (look again soon: the next check says whether it worked)
        h.bad_checks = 1;
        h.next_check = Some(Instant::now() + Duration::from_secs(5));
        if let Some(e) = &failed
            && e.starts_with("unknown request")
        {
            h.unsupported = true;
            h.phase = Phase::GaveUp;
            h.step = tr("Automatic recovery is not supported on this system");
        }
    });
    if let Some(e) = failed {
        log(Level::Error, format!("{label}: {e}"));
    }
    wake();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn tags_and_faults() {
        assert_eq!(instance_of_tag("bypass"), Some(String::new()));
        assert_eq!(instance_of_tag("bypass:DirectLink"), Some("DirectLink".into()));
        assert_eq!(instance_of_tag("out0"), None);
        assert!(is_vm_fault("socks5: request rejected, code=4 | socks5: request rejected, code=3"));
        assert!(is_vm_fault("socks5: request rejected, code=1"));
        assert!(!is_vm_fault("socks5: request rejected, code=3"));
        assert!(!is_vm_fault("socks5: request rejected, code=5"));
    }

    /// a fake VM SOCKS5 server: checks the account, answers CONNECTs to `ok` with success and others with `code`
    fn fake(ok: Ipv4Addr, code: u8) -> Endpoint {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { continue };
                std::thread::spawn(move || {
                    let mut b = [0u8; 3];
                    c.read_exact(&mut b).unwrap();
                    c.write_all(&[5, 2]).unwrap();
                    let mut v = [0u8; 2];
                    c.read_exact(&mut v).unwrap();
                    let mut user = vec![0u8; v[1] as usize];
                    c.read_exact(&mut user).unwrap();
                    let mut pl = [0u8; 1];
                    c.read_exact(&mut pl).unwrap();
                    let mut pass = vec![0u8; pl[0] as usize];
                    c.read_exact(&mut pass).unwrap();
                    let good = user == b"user1234" && pass == b"pass5678";
                    c.write_all(&[1, if good { 0 } else { 1 }]).unwrap();
                    if !good {
                        return;
                    }
                    let mut r = [0u8; 10];
                    c.read_exact(&mut r).unwrap();
                    let ip = Ipv4Addr::new(r[4], r[5], r[6], r[7]);
                    let rep = if ip == ok { 0 } else { code };
                    c.write_all(&[5, rep, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
                });
            }
        });
        Endpoint { port, user: "user1234".into(), pass: "pass5678".into() }
    }

    fn agent() -> Value {
        json!({"link": true, "ip": "192.168.0.50", "gateway": "127.0.0.9", "singbox": true})
    }

    #[test]
    fn diagnosis() {
        let ep = fake(Ipv4Addr::new(1, 1, 1, 1), 4);
        assert_eq!(diagnose(Some(&agent()), &ep).0, Phase::Healthy);
        assert_eq!(diagnose(None, &ep).0, Phase::AgentDown);
        assert_eq!(diagnose(Some(&json!({"link": false})), &ep).0, Phase::NoLink);
        assert_eq!(diagnose(Some(&json!({"link": true, "ip": null})), &ep).0, Phase::NoAddress);
        // nothing reachable, the gateway "host unreachable"
        let ep = fake(Ipv4Addr::new(9, 9, 9, 9), 4);
        assert_eq!(diagnose(Some(&agent()), &ep).0, Phase::GatewayDown);
        // the gateway answers, the internet does not
        let ep = fake(Ipv4Addr::new(127, 0, 0, 9), 1);
        assert_eq!(diagnose(Some(&agent()), &ep).0, Phase::InternetDown);
        // the wrong account: the VM's server is not ours
        let mut ep = fake(Ipv4Addr::new(1, 1, 1, 1), 4);
        ep.pass = "wrong".into();
        assert_eq!(diagnose(Some(&agent()), &ep).0, Phase::AgentDown);
        // nothing listens
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let ep = Endpoint { port, user: "a".into(), pass: "b".into() };
        assert_eq!(diagnose(Some(&agent()), &ep).0, Phase::AgentDown);
    }

    #[test]
    fn restart_limits() {
        let mut h = Health::default();
        assert!(restart_allowed(&mut h));
        h.restarts.push_back(Instant::now());
        assert!(!restart_allowed(&mut h), "too soon after the last one");
        let mut h = Health::default();
        for _ in 0..RESTARTS_PER_HOUR {
            h.restarts.push_back(Instant::now() - RESTART_GAP - Duration::from_secs(1));
        }
        assert!(!restart_allowed(&mut h), "the hour is full");
    }
}
