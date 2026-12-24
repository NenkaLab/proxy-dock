//! One proxy card run by its own sing-box process (Python: `singbox/process.py`, `SingBoxInstance`).
//!
//! Threads instead of an event loop: one reads sing-box's output (stdout and stderr each), one polls the Clash
//! API once a second (traffic, open connections, idle TCP timeout, per-IP limit). The owner gets log entries and
//! a "died" notice through the hooks it passes in.

use super::compile::{self as sbc, BuildEnv, Reason};
use super::guard;
use crate::config;
use crate::i18n::tr;
use crate::log::{Level, fmt_size};
use crate::net::host_port;
use crate::sync::Locked;
use crate::util::{free_port, random_hex};
use regex_lite::Regex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const START_TIMEOUT: Duration = Duration::from_secs(10);
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);

// "LEVEL[0001] [1234567 5ms] message" (the bracket with the connection id is only on connection lines)
static LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([A-Z]+)\[\d+\]\s+(?:\[(\d+)\s[^\]]*\]\s+)?(.*)$").unwrap());
static FROM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:inbound|endpoint)/[\w-]+\[[^\]]*\]: (?:inbound )?(?:packet )?connection from (\S+)$").unwrap()
});
static TO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:inbound|endpoint)/[\w-]+\[[^\]]*\]: (?:\[[^\]]*\] )?inbound (packet )?connection to (\S+)$")
        .unwrap()
});
// the outbound sing-box chose for a connection (logged right after the inbound "connection to")
static OUT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^outbound/[\w-]+\[([^\]]+)\]: outbound (?:packet )?connection to (\S+)$").unwrap());
static PROC_ERR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:inbound|endpoint)/[\w-]+\[[^\]]*\]: process connection from (\S+): (.*)$").unwrap()
});
static AUTH_USER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"authentication failed, username=(.*?), password=").unwrap());
static OPEN_FAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^connection: open (?:packet )?connection to (\S+) using outbound/[\w-]+\[([^\]]*)\]: (.*)$").unwrap()
});
// (a refused connection: "=> reject", "=> reject(drop)"; one a Block exit answers in its own way (FIN, tarpit, TLS,
// HTTP): "=> route(sink...)". "pre-match": refused before it is a connection, on a WireGuard / OpenVPN server or a TUN
// card; sing-box then says neither who asked nor for what)
static REJECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^router: (?:pre-)?match\[(\d+)\].*=> (?:reject(?:\([^)]*\))?|route\(sink\b.*)$").unwrap()
});
// a lookup (its name) and a Block exit's answer to it ("no such name" / 0.0.0.0)
static DNS_ASK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^dns: exchange (\S+?)\.? IN \S+$").unwrap());
static DNS_BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^dns: match\[(\d+)\].*=> predefined\(").unwrap());
static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new("\x1b\\[[0-9;]*m").unwrap());
static SECRET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(password|secret)=\S+").unwrap());
const BENIGN: [&str; 11] = [
    "use of closed network connection",
    "wsasend",
    "wsarecv",
    "EOF",
    "connection reset",
    "broken pipe",
    "forcibly closed",
    "aborted",
    "i/o timeout",
    "context canceled",
    "no Proxy-Authorization header",
];

fn hide_secrets(text: &str) -> String {
    SECRET.replace_all(text, "$1=***").into_owned()
}

// one attempt of a failed dial: "dial tcp 1.1.1.1:81: i/o timeout", "dial tcp [::1]:1: connectex: No connection ..."
static DIAL_PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^dial \w+ (\S+?): (.+)$").unwrap());

/// a dial attempt's reason in short: the common ones in the user's words, the rest as sing-box wrote it
fn dial_reason(raw: &str) -> String {
    let r = raw.to_ascii_lowercase();
    if r.contains("refused") {
        tr("Connection refused")
    } else if r.contains("i/o timeout") || r.contains("timed out") {
        tr("Connection timed out")
    } else if r.contains("unreachable network") || r.contains("network is unreachable") {
        tr("Network unreachable")
    } else if r.contains("unreachable host") || r.contains("host is unreachable") || r.contains("no route to host") {
        tr("Host unreachable")
    } else {
        raw.trim_start_matches("connectex: ").trim_end_matches('.').to_string()
    }
}

/// A dial to every address of a name, failed, is one long line in sing-box: "(dial tcp A: why | dial tcp B: why |
/// ...)". Shown as one address (an IPv4 one if any), how many more, and each reason once with its count:
/// "1.0.0.1:81 and 3 more: Connection timed out ×2, Network unreachable ×2". Anything else (one address,
/// another wording) is left as it is.
fn shorten_dials(err: &str) -> String {
    let (head, body, tail) = match (err.find("(dial "), err.rfind(')')) {
        (Some(i), Some(j)) if j > i => (&err[..i], &err[i + 1..j], &err[j + 1..]),
        _ => return err.to_string(),
    };
    let mut addrs = vec![];
    let mut reasons: Vec<(String, usize)> = vec![];
    for part in body.split(" | ") {
        let Some(c) = DIAL_PART.captures(part.trim()) else { return err.to_string() };
        addrs.push(c[1].to_string());
        let why = dial_reason(c[2].trim());
        match reasons.iter_mut().find(|(r, _)| *r == why) {
            Some(r) => r.1 += 1,
            None => reasons.push((why, 1)),
        }
    }
    if addrs.len() < 2 {
        return err.to_string();
    }
    let shown = addrs.iter().find(|a| !a.starts_with('[')).unwrap_or(&addrs[0]);
    let why: Vec<String> = reasons.iter().map(|(r, n)| if *n > 1 { format!("{r} ×{n}") } else { r.clone() }).collect();
    let text = tr("{addr} and {n} more: {reasons}")
        .replace("{addr}", shown)
        .replace("{n}", &(addrs.len() - 1).to_string())
        .replace("{reasons}", &why.join(", "));
    format!("{head}{text}{tail}")
}

/// Python `repr()` of a string
fn py_repr(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::from(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// Traffic and connection counters of a card (Python `common.Stats`), kept across restarts by the owner.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stats {
    pub tcp_active: u64,
    pub udp_active: u64,
    pub total: u64,
    pub failed: u64,
    pub blocked: u64,
    pub up: u64,
    pub down: u64,
}

/// Why a card did not start.
#[derive(Debug, Clone, PartialEq)]
pub enum StartError {
    PortInUse(String),
    AccessDenied(String),
    AddressNotAvailable(String),
    /// sing-box missing, the config cannot be built, the files cannot be written, ...
    Other(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            StartError::PortInUse(t)
            | StartError::AccessDenied(t)
            | StartError::AddressNotAvailable(t)
            | StartError::Other(t) => f.write_str(t),
        }
    }
}

pub(crate) fn start_error(text: &str) -> StartError {
    let t = text.to_lowercase();
    if t.contains("only one usage of each socket address") || t.contains("address already in use") {
        StartError::PortInUse(text.into())
    } else if t.contains("forbidden by its access permissions") || t.contains("permission denied") {
        StartError::AccessDenied(text.into())
    } else if t.contains("requested address is not valid") || t.contains("cannot assign requested address") {
        StartError::AddressNotAvailable(text.into())
    } else {
        StartError::Other(format!("sing-box: {}", hide_secrets(text)))
    }
}

/// a log entry of a card (level, message)
pub type OnCardLog = Arc<dyn Fn(Level, &str) + Send + Sync>;

/// What the owner of a running card hears from it.
#[derive(Clone)]
pub struct Hooks {
    /// a log entry of this card (level, message)
    pub log: OnCardLog,
    /// sing-box exited on its own (the message says how)
    pub died: Arc<dyn Fn(String) + Send + Sync>,
}

/// What this card knows about a connection between two polls (close details, idle timeout).
struct Live {
    who: String,
    target: String,
    udp: bool,
    up: u64,
    down: u64,
    start: f64,
    change: Instant,
    reason: Option<String>,
    /// the outbound tag the route chose, the program (TUN / process rules) and the rule that matched
    tag: String,
    process: String,
    rule: String,
    /// bytes per second up / down over the last poll
    rate: (f64, f64),
}

struct State {
    proxy: Value,
    cfg: Value,
    reasons: Vec<Option<Reason>>,
    /// what each DNS rule blocks (a Block exit that answers lookups)
    dns_reasons: Vec<Option<Reason>>,
    stats: Stats,
    last_error: String,
    last_reason: String,
    /// sing-box connection id -> client "ip:port" / destination "host:port"
    clients: HashMap<String, String>,
    targets: HashMap<String, String>,
    last_totals: (u64, u64),
    live: HashMap<String, Live>,
    /// outbound tag the route chose for a connection (`route_tag`) -> [up, down] so far / in this poll only
    tag_bytes: HashMap<String, (f64, f64)>,
    tick_tags: HashMap<String, (f64, f64)>,
    /// outbound tag -> connections seen opening through it so far (the canvas's request dots)
    tag_conns: HashMap<String, u64>,
    /// a Block exit's way (exit block, by a router rule) -> connections it refused so far (their dots too)
    way_rejects: HashMap<(String, bool), u64>,
    raw_tail: VecDeque<String>,
    /// the latest connections' (client, destination, outbound tag), newest last: the way a log line's
    /// connection took (`Engine::route_of`); and the connection ids already in it
    routes: VecDeque<(String, String, String)>,
    routed: HashSet<String>,
    /// connection ids of the IP version probe (not the card's own: left out of the log and the counts)
    probes: HashSet<String>,
}

struct Shared {
    id: String,
    hooks: Hooks,
    state: Mutex<State>,
    stopping: AtomicBool,
    /// handed over to the next copy of RouteDock: the process lives on, its end is not this copy's to report
    detached: AtomicBool,
    /// the automatic IP version's measuring (a card with such Direct exits)
    ipver: Mutex<Option<Arc<crate::ipver::Card>>>,
}

/// The measuring of a card being started: stopped (its rule-sets removed) unless the start goes through.
struct IpGuard(Option<Arc<crate::ipver::Card>>);

impl Drop for IpGuard {
    fn drop(&mut self) {
        if let Some(c) = self.0.take() {
            c.stop();
        }
    }
}

impl Shared {
    fn log(&self, level: Level, message: &str) {
        let message = crate::log::clean(message);
        if level.is_problem() {
            self.state.locked().last_error = message.clone();
        }
        (self.hooks.log)(level, &message);
    }

    fn log_conn(&self, level: Level, message: &str) {
        let on = self.state.locked().cfg["log_connections"].as_bool().unwrap_or(true);
        if on {
            self.log(level, message);
        }
    }
}

/// Where a card's sing-box runs from and the files it needs.
#[derive(Clone)]
pub struct EngineEnv {
    pub exe: PathBuf,
    pub run_dir: PathBuf,
    pub bans_path: PathBuf,
    /// rule-set tag -> local file (GeoIP / Geosite)
    pub rulesets: Vec<(String, String)>,
    /// (certificate, key) for https / hysteria2 inbounds
    pub cert: Option<(String, String)>,
    /// RouteDock's own engines: a TUN card routes them around itself
    pub exclude_paths: Vec<String>,
    /// run sing-box through the administrator helper (a TUN card while RouteDock is not elevated)
    pub helper: Option<super::helper::Launch>,
    /// the VPN bypass VMs the card leaves through (started for it by the manager)
    pub bypass: Vec<(String, crate::bypass::hub::Endpoint)>,
    /// RouteDock's own switch: off = the card starts refusing every connection
    pub app_on: bool,
}

/// sing-box started directly, or by the administrator helper
enum Proc {
    Local(Child),
    Helper(super::helper::Conn),
    /// taken over from the copy of RouteDock that ran before a restart (`crate::handoff`)
    Adopted(crate::handoff::Process),
}

impl Proc {
    fn kill_and_wait(&mut self) {
        match self {
            Proc::Local(c) => {
                let _ = c.kill();
                let _ = c.wait();
            }
            Proc::Helper(h) => {
                h.kill();
                let until = Instant::now() + Duration::from_secs(5);
                while h.code().is_none() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(50));
                }
                h.close(); // ends the reader if the helper did not answer
            }
            Proc::Adopted(p) => p.kill(),
        }
    }

    /// the exit code once the process ended (its output is closed)
    fn exit_code(&mut self) -> Option<i32> {
        match self {
            Proc::Local(c) => c.wait().ok().and_then(|s| s.code()),
            Proc::Helper(h) => h.code(),
            Proc::Adopted(p) => p.exit_code(),
        }
    }
}

static TUN_OWNER: Mutex<Option<String>> = Mutex::new(None);

/// A running card.
pub struct Engine {
    shared: Arc<Shared>,
    child: Arc<Mutex<Option<Proc>>>,
    config_path: PathBuf,
    /// the settings sing-box was started with (it read them from stdin: there is no file to look at)
    config: zeroize::Zeroizing<String>,
    api: (u16, String),
    threads: Vec<std::thread::JoinHandle<()>>,
    /// the threads reading sing-box's pipes (stopped when the engine is handed over)
    readers: Vec<std::thread::JoinHandle<()>>,
    /// copies of those pipes' handles, kept for a handover (sing-box started by this copy or taken over)
    keep_pipes: Vec<std::fs::File>,
    /// stops the readers (Linux / macOS; Windows cancels their reads)
    reader_stop: Arc<AtomicBool>,
    /// where it runs from: a changed card's config is built the same way, to see whether it is another one
    env: EngineEnv,
    /// the IP version probe's port and secret (a card with automatic Direct exits)
    probe: Option<(u16, String)>,
}

/// A thread per output pipe of `child` (stdout, stderr) sending its lines, then None when the pipe closes
pub(crate) fn read_pipes(child: &mut Child, tx: &mpsc::Sender<Option<String>>) -> Vec<std::thread::JoinHandle<()>> {
    let pipes = [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
    ];
    read_streams(pipes.into_iter().flatten().collect(), tx)
}

/// A thread per stream sending its lines, then None when it closes
fn read_streams(
    streams: Vec<Box<dyn Read + Send>>,
    tx: &mpsc::Sender<Option<String>>,
) -> Vec<std::thread::JoinHandle<()>> {
    streams
        .into_iter()
        .map(|pipe| {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).split(b'\n').map_while(Result::ok) {
                    let _ = tx.send(Some(String::from_utf8_lossy(&line).into_owned()));
                }
                let _ = tx.send(None);
            })
        })
        .collect()
}

/// the job object the engines run in (0 until one starts): a handover passes it on (`crate::handoff`)
static JOB: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

/// this copy's job handle (0 when no engine has started)
pub fn job_handle() -> usize {
    JOB.get().copied().unwrap_or(0)
}

/// the job taken over from the copy that ran before a restart (before any engine starts here)
#[cfg(windows)]
pub(crate) fn set_job(handle: usize) {
    let _ = JOB.set(handle);
}

#[cfg(windows)]
pub(crate) fn attach_to_job(child: &Child) {
    // a job object that kills its processes when RouteDock's handle closes (even if RouteDock crashes)
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::*;
    let job = *JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        job as usize
    });
    unsafe {
        AssignProcessToJobObject(job as _, child.as_raw_handle() as _);
    }
}

/// An anonymous pipe for sing-box's output: (this side's read end, sing-box's write end). Made here rather than by
/// `Stdio::piped()` so the read end is a plain handle another process can copy and read (a handover); 1 MiB
/// buffer, so sing-box does not wait on its log while the handover is under way.
#[cfg(windows)]
fn output_pipe() -> std::io::Result<(std::fs::File, std::os::windows::io::OwnedHandle)> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Pipes::CreatePipe;
    let (mut r, mut w) = (std::ptr::null_mut(), std::ptr::null_mut());
    if unsafe { CreatePipe(&mut r, &mut w, std::ptr::null(), 1 << 20) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // (neither end inheritable: Command makes the child's copy itself)
    Ok(unsafe { (std::fs::File::from_raw_handle(r as _), OwnedHandle::from_raw_handle(w as _)) })
}

/// the Clash API: one request, the JSON body (None when empty)
fn api(port: u16, secret: &str, method: &str, path: &str) -> std::io::Result<Option<Value>> {
    api_with(port, secret, method, path, None)
}

/// the Clash API with a JSON body
fn api_with(port: u16, secret: &str, method: &str, path: &str, body: Option<&Value>) -> std::io::Result<Option<Value>> {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    match body {
        None => write!(s, "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {secret}\r\n\r\n")?,
        Some(b) => {
            let b = b.to_string();
            write!(
                s,
                "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {secret}\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
                b.len()
            )?
        }
    }
    let mut data = vec![];
    s.read_to_end(&mut data)?;
    let body = match data.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(i) => &data[i + 4..],
        None => &[][..],
    };
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    serde_json::from_slice(body).map(Some).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Clash API "start" (RFC 3339 with nanoseconds) -> epoch seconds (now if it cannot be read)
pub fn started_at(text: &str) -> f64 {
    fn now() -> f64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
    }
    let re = Regex::new(r"^(\d{4})-(\d\d)-(\d\d)T(\d\d):(\d\d):(\d\d)(?:\.(\d+))?(Z|[+-]\d\d:\d\d)?$").unwrap();
    let Some(c) = re.captures(text) else { return now() };
    let n = |i: usize| c.get(i).unwrap().as_str().parse::<i64>().unwrap();
    let (y, mo, d, h, mi, s) = (n(1), n(2), n(3), n(4), n(5), n(6));
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 59 {
        return now();
    }
    // days from civil (Howard Hinnant)
    let yy = if mo <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let frac = c.get(7).map(|f| {
        let six: String = f.as_str().chars().take(6).collect();
        format!("{six:0<6}").parse::<f64>().unwrap() / 1e6
    });
    let offset = match c.get(8).map(|m| m.as_str()) {
        None | Some("Z") => 0,
        Some(tz) => {
            let sign = if tz.starts_with('-') { -1 } else { 1 };
            sign * (tz[1..3].parse::<i64>().unwrap() * 3600 + tz[4..6].parse::<i64>().unwrap() * 60)
        }
    };
    (days * 86400 + h * 3600 + mi * 60 + s - offset) as f64 + frac.unwrap_or(0.0)
}

impl Engine {
    /// Start sing-box for this card and wait until it reports "sing-box started". The ports only the app uses (the
    /// clash API, the IP version probe) are picked free just before; another program may take one first, and then
    /// it starts again on new ones (the user's own ports are not changed).
    pub fn start(
        proxy: &Value,
        glob: &serde_json::Map<String, Value>,
        env: &EngineEnv,
        hooks: Hooks,
    ) -> Result<Engine, StartError> {
        let mut tries = 0;
        loop {
            match Self::start_once(proxy, glob, env, hooks.clone()) {
                Err(StartError::PortInUse(t)) if tries < 3 && own_port_taken(&t) => tries += 1,
                r => return r,
            }
        }
    }

    fn start_once(
        proxy: &Value,
        glob: &serde_json::Map<String, Value>,
        env: &EngineEnv,
        hooks: Hooks,
    ) -> Result<Engine, StartError> {
        let id = proxy["id"].as_str().unwrap_or("").to_string();
        if !env.exe.is_file() {
            return Err(StartError::Other(tr("sing-box was not found")));
        }
        if !guard::write_bans(true) && !env.bans_path.exists() {
            return Err(StartError::Other(
                tr("Could not write {path}").replace("{path}", &env.bans_path.display().to_string()),
            ));
        }
        let tun = proxy["inbound"]["type"] == json!("tun");
        if tun {
            let mut owner = TUN_OWNER.locked();
            if owner.as_ref().is_some_and(|o| *o != id) {
                return Err(StartError::Other(tr("Another TUN card is already running; only one can run at a time")));
            }
            *owner = Some(id.clone());
        }
        let release_tun = || {
            let mut owner = TUN_OWNER.locked();
            if owner.as_deref() == Some(id.as_str()) {
                *owner = None;
            }
        };
        let cfg = Value::Object(config::resolve(proxy, glob));
        // the engine the copy before a restart left running for this card: taken over below if it runs exactly
        // the settings this start would give it (on the same Clash API and probe); not through the helper
        let mut adopted = crate::handoff::take(&id);
        if env.helper.is_some()
            && let Some(mut a) = adopted.take()
        {
            a.process.kill();
        }
        let (port, secret) = match &adopted {
            Some(a) => (a.api_port, a.api_secret.clone()),
            None => (free_port().map_err(|e| StartError::Other(e.to_string()))?, random_hex(16)),
        };
        // Direct exits with the automatic IP version: a probe inbound, and their rule-sets (written before sing-box
        // reads them)
        let auto_exits = sbc::auto_ip_exits(proxy);
        let adopted_probe = adopted.as_ref().and_then(|a| a.probe.clone());
        let probe_secret = adopted_probe.as_ref().map(|p| p.1.clone()).unwrap_or_else(|| random_hex(12));
        let run_dir = env.run_dir.display().to_string();
        let mut ip_guard = IpGuard(None);
        let ip_auto = if auto_exits.is_empty() {
            None
        } else {
            let probe_port = match &adopted_probe {
                Some(p) => p.0,
                None => free_port().map_err(|e| StartError::Other(e.to_string()))?,
            };
            // (a sing-box taken over keeps the rule-sets it reads)
            let start = if adopted.is_some() { crate::ipver::Card::resume } else { crate::ipver::Card::start };
            ip_guard.0 = Some(start(&id, auto_exits, probe_port, &probe_secret, &env.run_dir));
            Some(sbc::IpAutoEnv { probe_port, secret: &probe_secret, dir: &run_dir })
        };
        let probe = ip_auto.map(|a| (a.probe_port, a.secret.to_string()));
        // (before sing-box reads them)
        if let Err(e) = write_switches(&env.bans_path, proxy) {
            release_tun();
            return Err(StartError::Other(e));
        }
        let (conf, reasons) = match build(proxy, &cfg, env, (port, &secret), probe.as_ref()) {
            Ok(x) => x,
            Err(e) => {
                release_tun();
                return Err(StartError::Other(e.to_string()));
            }
        };
        // the settings hold the card's passwords: handed to sing-box on its stdin, never written down. Only the
        // elevated helper gets a file, which it reads and deletes before it starts sing-box
        let config_path = env.run_dir.join(format!("{id}.json"));
        let config_text = serde_json::to_string_pretty(&conf).unwrap();
        let adopted = adopted.and_then(|mut a| {
            let same = crate::handoff::sha(&config_text) == a.config_sha
                && a.process.alive()
                && api(port, &secret, "GET", "/version").is_ok();
            if !same {
                a.process.kill();
            }
            same.then_some(a)
        });
        if env.helper.is_some() {
            if let Err(e) = write_private(&config_path, &config_text) {
                release_tun();
                return Err(StartError::Other(e.to_string()));
            }
        } else {
            // (one left behind by an older version or a crash)
            let _ = std::fs::remove_file(&config_path);
        }
        // both pipes (or the helper's one stream) feed one line handler, in the order lines arrive on each
        let (line_tx, mut line_rx) = mpsc::channel::<Option<String>>();
        let mut threads = vec![];
        let mut readers = vec![];
        let mut keep_pipes = vec![];
        let mut reader_stop = Arc::new(AtomicBool::new(false));
        let (proc_, pipes) = if let Some(a) = adopted {
            line_rx = a.lines;
            keep_pipes = a.keep_pipes;
            readers = a.readers;
            reader_stop = a.stop;
            (hooks.log)(Level::Info, &tr("Kept running through the restart"));
            (Proc::Adopted(a.process), a.pipes)
        } else if let Some(how) = &env.helper {
            (hooks.log)(Level::Info, &tr("Asking for administrator permission to start the TUN…"));
            let conn = match super::helper::launch(how, &config_path, &env.run_dir) {
                Ok(c) => c,
                Err(e) => {
                    release_tun();
                    let _ = std::fs::remove_file(&config_path);
                    return Err(StartError::Other(e));
                }
            };
            match conn.spawn_reader(line_tx.clone()) {
                Ok(t) => threads.push(t),
                Err(e) => {
                    release_tun();
                    let _ = std::fs::remove_file(&config_path);
                    return Err(StartError::Other(e.to_string()));
                }
            }
            (Proc::Helper(conn), 1)
        } else {
            let mut cmd = Command::new(&env.exe);
            cmd.arg("run").arg("--disable-color").arg("-c").arg("stdin").arg("-D").arg(&env.run_dir);
            cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            #[allow(unused_mut)]
            let mut own_pipes: Vec<std::fs::File> = vec![];
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                // (pipes of our own, which a handover can pass on; std's if they cannot be made)
                if let (Ok((ro, wo)), Ok((re, we))) = (output_pipe(), output_pipe()) {
                    cmd.stdout(Stdio::from(wo)).stderr(Stdio::from(we));
                    own_pipes = vec![ro, re];
                }
            }
            let spawned = cmd.spawn();
            // (sing-box's ends of our pipes are closed here: the pipes end with sing-box)
            drop(cmd);
            let mut child = match spawned {
                Ok(c) => c,
                Err(e) => {
                    release_tun();
                    let _ = std::fs::remove_file(&config_path);
                    return Err(StartError::Other(e.to_string()));
                }
            };
            #[cfg(windows)]
            attach_to_job(&child);
            #[cfg(unix)]
            {
                // (std's pipes, read so that the reading can stop for a handover; and the pid written down, for
                // the next start to end it should this copy crash)
                use std::os::fd::OwnedFd;
                let out: Vec<std::fs::File> = [
                    child.stdout.take().map(|p| std::fs::File::from(OwnedFd::from(p))),
                    child.stderr.take().map(|p| std::fs::File::from(OwnedFd::from(p))),
                ]
                .into_iter()
                .flatten()
                .collect();
                own_pipes = out;
                let exe = std::fs::canonicalize(&env.exe).unwrap_or(env.exe.clone());
                let _ = write_private(&pid_path(&config_path), &format!("{}\n{}\n", child.id(), exe.display()));
            }
            // (sing-box reads to the end: the pipe is closed when the text is in)
            if let Some(mut stdin) = child.stdin.take()
                && let Err(e) = stdin.write_all(config_text.as_bytes())
            {
                let _ = child.kill();
                let _ = child.wait();
                release_tun();
                return Err(StartError::Other(e.to_string()));
            }
            #[cfg(unix)]
            {
                // (stoppable readers: a handover leaves what follows in the pipes for the next copy)
                keep_pipes = own_pipes.iter().filter_map(|f| f.try_clone().ok()).collect();
                for f in own_pipes {
                    let tx = line_tx.clone();
                    readers.push(crate::handoff::pump(f, reader_stop.clone(), move |line| tx.send(line).is_ok()));
                }
            }
            #[cfg(not(unix))]
            {
                let streams: Vec<Box<dyn Read + Send>> = if own_pipes.is_empty() {
                    [
                        child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
                        child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
                    ]
                    .into_iter()
                    .flatten()
                    .collect()
                } else {
                    keep_pipes = own_pipes.iter().filter_map(|f| f.try_clone().ok()).collect();
                    own_pipes.into_iter().map(|f| Box::new(f) as Box<dyn Read + Send>).collect()
                };
                readers = read_streams(streams, &line_tx);
            }
            let n = readers.len();
            (Proc::Local(child), n)
        };
        let started_already = matches!(proc_, Proc::Adopted(_));
        drop(line_tx);
        let dns_reasons = sbc::dns_reasons(proxy, &cfg);
        let shared = Arc::new(Shared {
            id: id.clone(),
            hooks,
            state: Mutex::new(State {
                proxy: proxy.clone(),
                cfg,
                reasons,
                dns_reasons,
                stats: Stats::default(),
                last_error: String::new(),
                last_reason: String::new(),
                clients: HashMap::new(),
                targets: HashMap::new(),
                last_totals: (0, 0),
                live: HashMap::new(),
                tag_bytes: HashMap::new(),
                tag_conns: HashMap::new(),
                way_rejects: HashMap::new(),
                tick_tags: HashMap::new(),
                raw_tail: VecDeque::new(),
                routes: VecDeque::new(),
                routed: HashSet::new(),
                probes: HashSet::new(),
            }),
            stopping: AtomicBool::new(false),
            detached: AtomicBool::new(false),
            ipver: Mutex::new(None),
        });
        let child = Arc::new(Mutex::new(Some(proc_)));
        let (started_tx, started_rx) = mpsc::channel::<Result<(), StartError>>();
        {
            let shared = shared.clone();
            let child = child.clone();
            threads.push(std::thread::spawn(move || {
                read_output(&shared, &child, line_rx, pipes, started_tx, started_already)
            }));
        }
        let result = started_rx
            .recv_timeout(START_TIMEOUT)
            .unwrap_or_else(|_| Err(StartError::Other(tr("sing-box did not start in time"))));
        let config = zeroize::Zeroizing::new(config_text);
        let mut engine = Engine {
            shared,
            child,
            config_path,
            config,
            api: (port, secret),
            threads,
            readers,
            keep_pipes,
            reader_stop,
            env: env.clone(),
            probe,
        };
        if let Err(e) = result {
            engine.stop();
            return Err(e);
        }
        *engine.shared.ipver.locked() = ip_guard.0.take();
        {
            let shared = engine.shared.clone();
            let (port, secret) = engine.api.clone();
            engine.threads.push(std::thread::spawn(move || poll(&shared, port, &secret)));
        }
        Ok(engine)
    }

    /// the settings sing-box was started with, as JSON text
    pub fn config_text(&self) -> &str {
        &self.config
    }

    pub fn id(&self) -> &str {
        &self.shared.id
    }

    /// RouteDock's switch at run time: off refuses every new connection and closes the open ones; on lets them
    /// through again (the Clash mode, no restart)
    pub fn set_app_on(&self, on: bool) -> Result<(), String> {
        let (port, secret) = (&self.api.0, &self.api.1);
        let mode = json!({"mode": if on { sbc::APP_ON } else { sbc::APP_OFF }});
        api_with(*port, secret, "PATCH", "/configs", Some(&mode)).map_err(|e| e.to_string())?;
        if !on {
            let _ = api(*port, secret, "DELETE", "/connections");
        }
        Ok(())
    }

    pub fn stats(&self) -> Stats {
        self.shared.state.locked().stats.clone()
    }

    pub fn last_error(&self) -> String {
        self.shared.state.locked().last_error.clone()
    }

    /// "denied" / "auth" / "net": the kind of the last failure (for the connection check)
    pub fn last_reason(&self) -> String {
        self.shared.state.locked().last_reason.clone()
    }

    /// forget the last failure (the connection check reads the one of each test)
    pub fn clear_last(&self) {
        let mut st = self.shared.state.locked();
        st.last_error.clear();
        st.last_reason.clear();
    }

    /// Take the card's new settings while sing-box runs: when its config is the same but for the members its
    /// groups have chosen (told over the Clash API) and the state of the switches (their rule-sets, which it reads
    /// again). The connections that a switch sends another way now are closed, to come back on it; the others
    /// stay. False: the config is another one, which needs a restart (nothing was changed).
    pub fn apply(&mut self, proxy: &Value, glob: &serde_json::Map<String, Value>) -> bool {
        let cfg = Value::Object(config::resolve(proxy, glob));
        let (port, secret) = self.api.clone();
        let Ok((conf, reasons)) = build(proxy, &cfg, &self.env, (port, &secret), self.probe.as_ref()) else {
            return false;
        };
        let text = serde_json::to_string_pretty(&conf).unwrap();
        let picks = if text == *self.config {
            vec![]
        } else {
            let Some(p) = serde_json::from_str(&self.config).ok().and_then(|old| picks(old, conf)) else {
                return false;
            };
            p
        };
        // (a file or a request that fails: a restart does it)
        if write_switches(&self.env.bans_path, proxy).is_err() {
            return false;
        }
        for (tag, now) in &picks {
            // (tags are ours: letters, digits and "_")
            if api_with(port, &secret, "PUT", &format!("/proxies/{tag}"), Some(&json!({"name": now}))).is_err() {
                return false;
            }
        }
        let old = {
            let mut st = self.shared.state.locked();
            let old = std::mem::replace(&mut st.proxy, proxy.clone());
            st.cfg = cfg;
            st.reasons = reasons;
            st.dns_reasons = sbc::dns_reasons(proxy, &st.cfg);
            old
        };
        self.config = zeroize::Zeroizing::new(text);
        if sbc::switches(&old) != sbc::switches(proxy) {
            let (shared, new) = (self.shared.clone(), proxy.clone());
            self.threads.retain(|t| !t.is_finished());
            self.threads.push(std::thread::spawn(move || {
                // (once sing-box has read the rule-sets again, or they would come back the old way)
                std::thread::sleep(RULESET_RELOAD);
                let Ok(Some(d)) = api(port, &secret, "GET", "/connections") else { return };
                let conns = d["connections"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                for id in moved(conns, &old, &new) {
                    if shared.stopping.load(Ordering::SeqCst) {
                        return;
                    }
                    let _ = api(port, &secret, "DELETE", &format!("/connections/{id}"));
                }
            }));
        }
        true
    }

    /// The way (`sbc::way_of_tag`: exit block, by a rule) a recent connection from `who` (client "ip:port") to
    /// `target` ("host:port", None = any) took, from the outbound sing-box chose for it (newest match first).
    pub fn route_of(&self, who: &str, target: Option<&str>) -> Option<(String, bool)> {
        let st = self.shared.state.locked();
        st.routes
            .iter()
            .rev()
            .find(|(w, t, _)| w == who && target.is_none_or(|x| t == x))
            .and_then(|(_, _, tag)| sbc::way_of_tag(&st.proxy, tag))
    }

    /// The open connections as of the last poll: {id, who, target, udp, up, down, rate_up, rate_down, start (Unix
    /// s), exit (outbound block id), ruled, process, rule}
    pub fn connections(&self) -> Vec<Value> {
        let st = self.shared.state.locked();
        st.live
            .iter()
            .map(|(id, e)| {
                let way = sbc::way_of_tag(&st.proxy, &e.tag);
                let rule = rule_text(&st.proxy, way.as_ref(), &e.rule);
                json!({"id": id, "who": e.who, "target": e.target, "udp": e.udp, "up": e.up, "down": e.down,
                    "rate_up": e.rate.0, "rate_down": e.rate.1, "start": e.start,
                    "exit": way.as_ref().map(|w| w.0.clone()).unwrap_or_default(),
                    "ruled": way.map(|w| w.1).unwrap_or(false), "process": e.process, "rule": rule})
            })
            .collect()
    }

    /// close open connections by id (none given: all of them)
    pub fn close_connections(&self, ids: &[String]) {
        let (port, secret) = (&self.api.0, &self.api.1);
        if ids.is_empty() {
            let _ = api(*port, secret, "DELETE", "/connections");
        }
        for id in ids {
            let _ = api(*port, secret, "DELETE", &format!("/connections/{id}"));
        }
    }

    /// {outbound block id: (up, down) bytes so far} from this card's connections
    pub fn exit_totals(&self) -> HashMap<String, (f64, f64)> {
        let st = self.shared.state.locked();
        let mut out: HashMap<String, (f64, f64)> = HashMap::new();
        for (tag, (up, down)) in &st.tag_bytes {
            if let Some(block) = sbc::exit_of_tag(&st.proxy, tag) {
                let e = out.entry(block).or_default();
                e.0 += up;
                e.1 += down;
            }
        }
        out
    }

    /// {(outbound block id, by a router rule): [up, down, connections opened] so far} from this card's connections
    /// (connections counted when seen open at a poll): what the canvas draws on each way's links
    pub fn way_totals(&self) -> HashMap<(String, bool), [f64; 3]> {
        let st = self.shared.state.locked();
        let mut out: HashMap<(String, bool), [f64; 3]> = HashMap::new();
        for (tag, (up, down)) in &st.tag_bytes {
            if let Some(way) = sbc::way_of_tag(&st.proxy, tag) {
                let e = out.entry(way).or_default();
                e[0] += up;
                e[1] += down;
            }
        }
        for (tag, n) in &st.tag_conns {
            if let Some(way) = sbc::way_of_tag(&st.proxy, tag) {
                out.entry(way).or_default()[2] += *n as f64;
            }
        }
        for (way, n) in &st.way_rejects {
            out.entry(way.clone()).or_default()[2] += *n as f64;
        }
        out
    }

    /// Hand this engine over to the next copy of RouteDock (`crate::handoff`): its output stops being read here and
    /// sing-box keeps running, its handles left open for the next copy to copy. None (and nothing changed) when it
    /// cannot be: sing-box run by the helper or by std's pipes.
    pub fn detach(&mut self) -> Option<crate::handoff::Detached> {
        #[cfg(any(windows, unix))]
        {
            if self.keep_pipes.len() != 2 {
                return None;
            }
            let pid = match self.child.locked().as_ref() {
                Some(Proc::Local(c)) => c.id(),
                Some(Proc::Adopted(p)) => p.pid,
                _ => return None,
            };
            self.shared.detached.store(true, Ordering::SeqCst);
            self.shared.stopping.store(true, Ordering::SeqCst);
            let probe = self.shared.ipver.locked().take().map(|c| {
                c.pause();
                c.probe()
            });
            // stop the readers (Windows: a read waiting on a pipe is cancelled, again until each thread has ended,
            // since one may be between two reads); what sing-box writes from now on waits in the pipe for the next
            // copy
            self.reader_stop.store(true, Ordering::SeqCst);
            let until = Instant::now() + Duration::from_secs(3);
            while self.readers.iter().any(|t| !t.is_finished()) && Instant::now() < until {
                #[cfg(windows)]
                for t in self.readers.iter().filter(|t| !t.is_finished()) {
                    use std::os::windows::io::AsRawHandle;
                    unsafe { windows_sys::Win32::System::IO::CancelSynchronousIo(t.as_raw_handle() as _) };
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            for t in self.threads.drain(..).chain(self.readers.drain(..)) {
                if t.is_finished() {
                    let _ = t.join();
                }
            }
            // (the process and the pipes' copies stay open until this copy ends; Linux / macOS: through the exec
            // into the next copy, which is this process: sing-box stays its child)
            let process = match self.child.locked().take() {
                Some(Proc::Local(c)) => {
                    #[cfg(windows)]
                    let h = std::os::windows::io::AsRawHandle::as_raw_handle(&c) as usize;
                    #[cfg(unix)]
                    let h = c.id() as usize;
                    std::mem::forget(c);
                    h
                }
                Some(Proc::Adopted(p)) => p.into_raw(),
                _ => unreachable!(),
            };
            let pipes = std::mem::take(&mut self.keep_pipes).into_iter().map(pass_on).collect();
            Some(crate::handoff::Detached {
                id: self.shared.id.clone(),
                pid,
                process,
                pipes,
                api_port: self.api.0,
                api_secret: self.api.1.clone(),
                config_sha: crate::handoff::sha(&self.config),
                probe,
                exe: self.env.exe.display().to_string(),
                backlog: None,
            })
        }
        #[cfg(not(any(windows, unix)))]
        None
    }

    pub fn stop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        guard::forget(&self.shared.id);
        {
            let mut owner = TUN_OWNER.locked();
            if owner.as_deref() == Some(self.shared.id.as_str()) {
                *owner = None;
            }
        }
        let proc_ = self.child.locked().take();
        if let Some(mut c) = proc_ {
            c.kill_and_wait();
        }
        if let Some(c) = self.shared.ipver.locked().take() {
            c.stop();
        }
        for t in self.threads.drain(..).chain(self.readers.drain(..)) {
            let _ = t.join();
        }
        let _ = std::fs::remove_file(&self.config_path);
        if let Some((_, key)) = &mut self.env.cert {
            zeroize::Zeroize::zeroize(key);
        }
        for (tag, _) in sbc::switches(&self.shared.state.locked().proxy) {
            let bans = self.env.bans_path.display().to_string();
            let _ = std::fs::remove_file(sbc::switch_path(&bans, &self.shared.id, &tag));
        }
        #[cfg(unix)]
        let _ = std::fs::remove_file(pid_path(&self.config_path));
    }
}

/// how long sing-box may take to read a changed rule-set again (it was 0.1 s)
const RULESET_RELOAD: Duration = Duration::from_millis(400);

/// the card's sing-box config on this start's ports (`api`: the Clash API's port and secret, `probe`: the IP version
/// probe's) and what each route rule blocks
fn build(
    proxy: &Value,
    cfg: &Value,
    env: &EngineEnv,
    api: (u16, &str),
    probe: Option<&(u16, String)>,
) -> Result<(Value, Vec<Option<Reason>>), sbc::BuildError> {
    let (bans, dir) = (env.bans_path.display().to_string(), env.run_dir.display().to_string());
    let ip_auto = probe.map(|(port, secret)| sbc::IpAutoEnv { probe_port: *port, secret, dir: &dir });
    let build_env = BuildEnv {
        bans_path: &bans,
        api_port: api.0,
        api_secret: api.1,
        cert: env.cert.as_ref().map(|(c, k)| (c.as_str(), k.as_str())),
        rulesets: &env.rulesets,
        exclude_paths: &env.exclude_paths,
        bypass: &env.bypass,
        app_switch: Some(env.app_on),
        ip_auto,
    };
    sbc::build(proxy, cfg, &build_env)
}

/// the members chosen now in the selectors of two configs that are the same otherwise: (selector, member) of each
/// that changed (None: more than that changed)
fn picks(mut old: Value, mut new: Value) -> Option<Vec<(String, String)>> {
    let mut out = vec![];
    let (a, b) = (old["outbounds"].as_array_mut()?, new["outbounds"].as_array_mut()?);
    if a.len() != b.len() {
        return None;
    }
    for (x, y) in a.iter_mut().zip(b) {
        if x["type"] == json!("selector") && y["type"] == json!("selector") && x["default"] != y["default"] {
            out.push((y["tag"].as_str()?.to_string(), y["default"].as_str()?.to_string()));
            x["default"] = y["default"].clone();
        }
    }
    (old == new).then_some(out)
}

/// the rule-set files of a card's switches as they stand (one that is right already is left alone: a write makes
/// sing-box read it again)
fn write_switches(bans_path: &Path, proxy: &Value) -> Result<(), String> {
    let bans = bans_path.display().to_string();
    for (tag, on) in sbc::switches(proxy) {
        let path = sbc::switch_path(&bans, proxy["id"].as_str().unwrap_or(""), &tag);
        guard::write_ruleset(&path, &sbc::switch_ruleset(on).to_string()).map_err(|e| {
            format!("{}: {e}", tr("Could not write {path}").replace("{path}", &path.display().to_string()))
        })?;
    }
    Ok(())
}

/// Which of the open connections (the Clash API's) would go another way now that the card's switches changed (`old`:
/// the card before, `new`: now): the ones on a way no switch leads to any more, and those the rules send elsewhere.
fn moved(conns: &[Value], old: &Value, new: &Value) -> Vec<String> {
    let mut open: Vec<(String, bool)> = sbc::default_way(new).2.map(|b| (b, false)).into_iter().collect();
    for r in new["routes"].as_array().into_iter().flatten().filter(|r| r["bare"] != json!(true)) {
        if sbc::switches_hold(new, r) {
            open.push((r["block"].as_str().unwrap_or("").to_string(), true));
        }
    }
    let goes = |p: &Value, md: &Value| {
        let text = |k: &str| md[k].as_str().unwrap_or("");
        let q = crate::ruletest::Query {
            host: if text("host").is_empty() { text("destinationIP") } else { text("host") }.into(),
            port: text("destinationPort").parse().unwrap_or(0),
            process: text("processPath").into(),
            source: text("sourceIP").parse().ok(),
        };
        let o = crate::ruletest::test(p, &q);
        (o.block, o.rule.filter(|r| r != "default"))
    };
    conns
        .iter()
        .filter(|c| {
            let way = sbc::way_of_tag(old, &route_tag(c));
            way.is_some_and(|w| !open.contains(&w)) || goes(old, &c["metadata"]) != goes(new, &c["metadata"])
        })
        .filter_map(|c| c["id"].as_str().map(String::from))
        .collect()
}

/// a pipe's copy left open for the next copy: its raw value (Linux / macOS: kept open through exec)
#[cfg(any(windows, unix))]
fn pass_on(f: std::fs::File) -> usize {
    #[cfg(windows)]
    {
        std::os::windows::io::IntoRawHandle::into_raw_handle(f) as usize
    }
    #[cfg(unix)]
    {
        let fd = std::os::fd::IntoRawFd::into_raw_fd(f);
        unsafe { libc::fcntl(fd, libc::F_SETFD, 0) };
        fd as usize
    }
}

/// where a card's sing-box writes its pid (`<id>.pid` next to `<id>.json`; Linux / macOS)
#[cfg(unix)]
fn pid_path(config_path: &Path) -> PathBuf {
    config_path.with_extension("pid")
}

/// Linux / macOS: end the engines a crash left running (nothing like Windows' job ends them with RouteDock). Each
/// started sing-box wrote `<id>.pid` (its pid and program); one still running that program and not taken over by
/// this copy (`crate::handoff`) is ended. Returns how many were.
#[cfg(unix)]
pub fn end_leftovers(run_dir: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(run_dir) else { return 0 };
    let kept = crate::handoff::adopted_pids();
    let mut n = 0;
    for f in rd.flatten() {
        let path = f.path();
        if path.extension().is_none_or(|e| e != "pid") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut lines = text.lines();
        let (Some(pid), Some(exe)) = (lines.next().and_then(|p| p.trim().parse::<i32>().ok()), lines.next()) else {
            let _ = std::fs::remove_file(&path);
            continue;
        };
        if kept.contains(&(pid as u32)) {
            continue;
        }
        // (the pid may belong to another program by now: only our sing-box is ended)
        if pid > 1 && runs(pid, Path::new(exe)) {
            unsafe { libc::kill(pid, libc::SIGTERM) };
            let until = Instant::now() + Duration::from_secs(3);
            while Instant::now() < until && runs(pid, Path::new(exe)) {
                std::thread::sleep(Duration::from_millis(50));
            }
            if runs(pid, Path::new(exe)) {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            n += 1;
        }
        let _ = std::fs::remove_file(&path);
    }
    n
}

/// process `pid` runs the program `exe` (and is not a zombie)
#[cfg(unix)]
fn runs(pid: i32, exe: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        let zombie = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|s| s.rsplit_once(')').map(|(_, rest)| rest.trim_start().starts_with('Z')))
            .unwrap_or(true);
        let path = std::fs::read_link(format!("/proc/{pid}/exe")).unwrap_or_default();
        // (a program replaced since shows as "<path> (deleted)")
        let path = path.to_string_lossy();
        !zombie && (path == exe.to_string_lossy() || path.strip_suffix(" (deleted)") == Some(&exe.to_string_lossy()))
    }
    #[cfg(target_os = "macos")]
    {
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr() as *mut _, buf.len() as u32) };
        n > 0 && Path::new(std::str::from_utf8(&buf[..n as usize]).unwrap_or("")) == exe
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (pid, exe);
        false
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if !self.threads.is_empty() || !self.readers.is_empty() || self.child.locked().is_some() {
            self.stop();
        }
    }
}

/// a file only the user may read (a card's engine settings hold its passwords): 0600 on Unix; on Windows the run
/// folder is in the user's own profile, which only they (and administrators) can open
pub fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
        f.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    std::fs::write(path, text)
}

fn read_output(
    shared: &Shared,
    child: &Mutex<Option<Proc>>,
    lines: mpsc::Receiver<Option<String>>,
    pipes: usize,
    started: mpsc::Sender<Result<(), StartError>>,
    started_already: bool,
) {
    let mut errors: Vec<String> = vec![];
    let mut fatal: Option<String> = None;
    // (an engine taken over from the copy before a restart has started long ago)
    let mut is_started = started_already;
    if started_already {
        let _ = started.send(Ok(()));
    }
    let mut open_pipes = pipes;
    while open_pipes > 0 {
        let Ok(item) = lines.recv() else { break };
        let Some(raw) = item else {
            open_pipes -= 1;
            continue;
        };
        let line = ANSI.replace_all(&raw, "").trim_end().to_string();
        {
            let mut st = shared.state.locked();
            st.raw_tail.push_back(line.clone());
            if st.raw_tail.len() > 30 {
                st.raw_tail.pop_front();
            }
        }
        let Some(c) = LINE.captures(&line) else { continue };
        let level = c.get(1).unwrap().as_str().to_string();
        let cid = c.get(2).map(|m| m.as_str().to_string());
        let msg = c.get(3).unwrap().as_str().to_string();
        if !is_started {
            if msg.starts_with("sing-box started") {
                is_started = true;
                let _ = started.send(Ok(()));
                continue;
            }
            if ["FATAL", "PANIC", "ERROR"].contains(&level.as_str()) {
                errors.push(msg.clone());
            }
        } else if ["FATAL", "PANIC"].contains(&level.as_str()) {
            // (what ended it, if it says; a connection's ERROR lines are too common to tell)
            fatal = Some(msg.clone());
        }
        handle(shared, &level, cid, &msg);
    }
    if shared.detached.load(Ordering::SeqCst) {
        // (handed over: the pipes stopped being read here, sing-box runs on)
        return;
    }
    // the pipes closed: sing-box ended
    let code = child.locked().as_mut().and_then(|c| c.exit_code());
    let code_text = code.map(|c| c.to_string()).unwrap_or_else(|| "?".into());
    if !is_started {
        let text =
            errors.last().cloned().unwrap_or_else(|| tr("sing-box exited (code {code})").replace("{code}", &code_text));
        let text = text.strip_prefix("start service: ").unwrap_or(&text).to_string();
        let _ = started.send(Err(start_error(&text)));
    } else if !shared.stopping.load(Ordering::SeqCst) {
        let mut text = tr("sing-box exited (code {code})").replace("{code}", &code_text);
        let panic = shared
            .state
            .locked()
            .raw_tail
            .iter()
            .find(|x| x.starts_with("panic:") || x.starts_with("fatal error:"))
            .cloned();
        if let Some(p) = panic {
            text = format!("{text}: {p}");
        } else if let Some(e) = fatal.as_ref().or(errors.last()) {
            text = format!("{text} - {}", tr("last error: {e}").replace("{e}", e));
        }
        shared.log(Level::Error, &text);
        (shared.hooks.died)(text);
    }
}

/// how many recent connections `Engine::route_of` can find
const ROUTES_KEPT: usize = 4000;

/// One sing-box log line (level, connection id, message): connection lines, rejects, authentication failures,
/// failed outbound connections. (Python `SingBoxInstance._handle`.)
fn handle(shared: &Shared, level: &str, cid: Option<String>, msg: &str) {
    let mut cid = cid;
    if cid.is_none() && msg.starts_with("endpoint/") && (FROM.is_match(msg) || TO.is_match(msg)) {
        cid = Some("endpoint".into()); // a WireGuard or OpenVPN server's lines have no connection id ("from" is followed by "to")
    }
    if msg.starts_with("endpoint/openvpn-server") && msg.contains("bad source address from client") {
        return; // a device's own IPv6 housekeeping (link-local) that reached the tunnel: nothing is wrong
    }
    let Some(cid) = cid else {
        if ["WARN", "ERROR", "FATAL", "PANIC"].contains(&level) {
            let lv = if level == "WARN" { Level::Warn } else { Level::Error };
            shared.log(lv, &format!("sing-box: {}", hide_secrets(msg)));
        }
        return;
    };
    if let Some(c) = FROM.captures(msg) {
        let mut st = shared.state.locked();
        if msg.starts_with(&format!("inbound/socks[{}]", sbc::PROBE_TAG)) {
            st.probes.insert(cid);
            return;
        }
        st.clients.insert(cid, c[1].to_string());
        if st.clients.len() > 20000 {
            st.clients.clear();
            st.targets.clear();
            st.routed.clear();
            st.probes.clear();
        }
        return;
    }
    if shared.state.locked().probes.contains(&cid) {
        return;
    }
    let who = shared.state.locked().clients.get(&cid).cloned().unwrap_or_else(|| "?".into());
    if let Some(c) = TO.captures(msg) {
        let udp = c.get(1).is_some();
        let target = c[2].to_string();
        {
            let mut st = shared.state.locked();
            st.targets.insert(cid, target.clone());
            st.stats.total += 1;
        }
        if udp {
            shared.log_conn(Level::Udp, &format!("{who} -> {target} UDP"));
        } else {
            shared.log_conn(Level::Tcp, &format!("{who} -> {target}"));
        }
        return;
    }
    if let Some(c) = OUT.captures(msg) {
        // the first outbound a connection names is the one the route chose (a chain's next hops follow)
        let mut st = shared.state.locked();
        if st.routed.insert(cid.clone()) {
            let target = st.targets.get(&cid).cloned().unwrap_or_else(|| c[2].to_string());
            if let Some(ip) = shared.ipver.locked().as_ref() {
                ip.seen(&c[1], &target);
            }
            st.routes.push_back((who, target, c[1].to_string()));
            if st.routes.len() > ROUTES_KEPT {
                st.routes.pop_front();
            }
        }
        return;
    }
    if let Some(c) = DNS_ASK.captures(msg) {
        // (the name a lookup asks for: what a Block exit's answer is about)
        shared.state.locked().targets.insert(cid, c[1].to_string());
        return;
    }
    let target = shared.state.locked().targets.get(&cid).cloned().unwrap_or_else(|| "?".into());
    let refused = REJECT.captures(msg).map(|c| (c[1].parse::<usize>().unwrap_or(usize::MAX), false));
    let refused = refused.or_else(|| DNS_BLOCK.captures(msg).map(|c| (c[1].parse().unwrap_or(usize::MAX), true)));
    if let Some((idx, dns)) = refused {
        let reason = {
            let mut st = shared.state.locked();
            let reason = if dns { &st.dns_reasons } else { &st.reasons }.get(idx).cloned().flatten();
            if dns && reason.is_none() {
                return;
            }
            st.stats.blocked += 1;
            st.last_reason = "denied".into();
            // a router rule's (or default's) Block exit: counted on its way, so its link shows the connection
            if let Some(Reason::Rule(name)) = &reason {
                let way = if name == "default" {
                    sbc::default_way(&st.proxy).2.map(|e| (e, false))
                } else {
                    st.proxy["routes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|r| r["name"] == json!(name) && r["outbound"]["type"] == json!("block"))
                        .and_then(|r| r["block"].as_str())
                        .map(|b| (b.to_string(), true))
                };
                if let Some(w) = way {
                    *st.way_rejects.entry(w).or_default() += 1;
                }
            }
            reason
        };
        if msg.starts_with("router: pre-match") {
            return; // counted; a line without addresses would tell nothing
        }
        let text = match reason {
            Some(Reason::Allow) => {
                Some(tr("{who} -> {target} not in the allow list").replace("{who}", &who).replace("{target}", &target))
            }
            Some(Reason::Private) => {
                Some(format!("{who} -> {target} {}", tr("private address {host}").replace("{host}", &target)))
            }
            Some(Reason::Banned) => Some(format!("{who} -> {target} {}", tr("blocked (temporarily banned IP)"))),
            Some(Reason::SelfPort) => Some(format!("{who} -> {target} {}", tr("blocked (this proxy's own port)"))),
            Some(Reason::Off) => Some(format!("{who} -> {target} {}", tr("blocked (RouteDock is switched off)"))),
            Some(Reason::DnsRule(name)) => {
                Some(format!("{who} -> {target} {}", tr("blocked by DNS rule '{name}'").replace("{name}", &name)))
            }
            Some(Reason::Rule(name)) => {
                let name = if name == "default" { tr("default") } else { name };
                Some(format!("{who} -> {target} {}", tr("blocked by router rule '{name}'").replace("{name}", &name)))
            }
            None => None,
        };
        if let Some(t) = text {
            shared.log(Level::Blocked, &t);
        }
        return;
    }
    if let Some(c) = PROC_ERR.captures(msg) {
        let (client, err) = (c[1].to_string(), c[2].to_string());
        if err.contains("authentication failed") && !err.contains("no Proxy-Authorization header") {
            shared.state.locked().stats.blocked += 1;
            match AUTH_USER.captures(&err) {
                Some(u) => shared.log(
                    Level::Auth,
                    &tr("{client} authentication failed (user {user!r})")
                        .replace("{client}", &client)
                        .replace("{user!r}", &py_repr(&u[1])),
                ),
                None => shared.log(
                    Level::Auth,
                    &format!("{client} {}", tr("authentication failed (wrong key or not Shadowsocks)")),
                ),
            }
            if let Some(m) = guard::auth_failure(&crate::net::host_of(&client)) {
                shared.log(Level::Blocked, &m);
            }
        } else if !BENIGN.iter().any(|b| err.contains(b)) {
            shared.log_conn(Level::Fail, &format!("{client} {}", shorten_dials(&hide_secrets(&err))));
        }
        return;
    }
    if let Some(c) = OPEN_FAIL.captures(msg) {
        let (dest, tag, err) = (c[1].to_string(), c[2].to_string(), c[3].to_string());
        // (through a direct line VM: the watchdog counts what points at the VM, and says what it found)
        let vm = crate::bypass::health::instance_of_tag(&tag);
        // (the state first, then the measuring: the order the "outbound" line takes them in)
        let target = shared.state.locked().targets.get(&cid).cloned();
        if let (Some(t), Some(ip)) = (target, shared.ipver.locked().as_ref()) {
            ip.failed(&tag, &t);
        }
        if let Some(n) = &vm
            && crate::bypass::health::is_vm_fault(&err)
        {
            crate::bypass::health::note_failure(n);
        }
        {
            let mut st = shared.state.locked();
            st.stats.failed += 1;
            st.last_reason = if err.contains("authentication failed") { "auth".into() } else { "net".into() };
        }
        let hint = if err.contains("no such network interface") {
            format!(" - {}", tr("the chosen network interface does not exist (renamed or removed?)"))
        } else if err.contains("unreachable network") || err.contains("network is unreachable") {
            format!(" - {}", tr("the chosen network interface may be disconnected"))
        } else if let Some(n) = &vm {
            crate::bypass::health::hint(n)
        } else {
            String::new()
        };
        shared.log(Level::Fail, &format!("{who} -> {dest} {}{hint}", shorten_dials(&hide_secrets(&err))));
    }
}

fn poll(shared: &Shared, port: u16, secret: &str) {
    while !shared.stopping.load(Ordering::SeqCst) {
        // sleep in short steps so stop() does not wait a whole interval
        let until = Instant::now() + POLL_INTERVAL;
        while Instant::now() < until {
            if shared.stopping.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        guard::tick();
        let Ok(Some(d)) = api(port, secret, "GET", "/connections") else { continue };
        let conns: Vec<Value> = d["connections"].as_array().cloned().unwrap_or_default();
        let (idle, is_tun) = {
            let mut st = shared.state.locked();
            let tcp = conns.iter().filter(|c| c["metadata"]["network"] == json!("tcp")).count() as u64;
            st.stats.tcp_active = tcp;
            st.stats.udp_active = conns.len() as u64 - tcp;
            let up = d["uploadTotal"].as_u64().unwrap_or(0);
            let down = d["downloadTotal"].as_u64().unwrap_or(0);
            let (lu, ld) = st.last_totals;
            let (du, dd) = (up.saturating_sub(lu), down.saturating_sub(ld));
            st.stats.up += du;
            st.stats.down += dd;
            st.last_totals = (up, down);
            let is_tun = st.proxy["inbound"]["type"] == json!("tun");
            let idle = track(&mut st, &conns, shared);
            attribute(&mut st, du as f64, dd as f64);
            (idle, is_tun)
        };
        let over = guard::report_connections(&shared.id, is_tun, &conns);
        if !over.is_empty() {
            shared.state.locked().stats.blocked += over.len() as u64;
            shared.log(
                Level::Blocked,
                &tr("Closed {count} connections over the per-IP limit ({limit})")
                    .replace("{count}", &over.len().to_string())
                    .replace("{limit}", &guard::MAX_CONN_PER_IP.to_string()),
            );
        }
        for cid in over.iter().chain(idle.iter()) {
            let _ = api(port, secret, "DELETE", &format!("/connections/{cid}"));
        }
    }
}

/// Follow the open connections between polls: returns the TCP connections idle longer than the timeout (to
/// close) and logs a close line for connections that are gone (amounts as of the last poll).
fn track(st: &mut State, conns: &[Value], shared: &Shared) -> Vec<String> {
    let now = Instant::now();
    let timeout = Duration::from_secs(st.cfg["timeout"].as_u64().unwrap_or(120));
    let mut seen = HashSet::new();
    let mut idle = vec![];
    for c in conns {
        let Some(cid) = c["id"].as_str().filter(|s| !s.is_empty()) else { continue };
        if c["metadata"]["type"].as_str().is_some_and(|t| t.ends_with(&format!("/{}", sbc::PROBE_TAG))) {
            continue;
        }
        seen.insert(cid.to_string());
        let up = c["upload"].as_u64().unwrap_or(0);
        let down = c["download"].as_u64().unwrap_or(0);
        let tag = route_tag(c);
        let (pu, pd) = st.live.get(cid).map(|e| (e.up, e.down)).unwrap_or((0, 0));
        if !st.live.contains_key(cid) {
            *st.tag_conns.entry(tag.clone()).or_default() += 1;
        }
        let got = st.tick_tags.entry(tag).or_default();
        got.0 += up.saturating_sub(pu) as f64;
        got.1 += down.saturating_sub(pd) as f64;
        let e = st.live.entry(cid.to_string()).or_insert_with(|| {
            let md = &c["metadata"];
            let port = md["destinationPort"]
                .as_str()
                .and_then(|p| p.parse::<i64>().ok())
                .or_else(|| md["destinationPort"].as_i64())
                .unwrap_or(0);
            let src_port = md["sourcePort"]
                .as_str()
                .map(String::from)
                .or_else(|| md["sourcePort"].as_i64().map(|p| p.to_string()))
                .unwrap_or("?".into());
            let src = md["sourceIP"].as_str().unwrap_or("?");
            let host = md["host"].as_str().filter(|h| !h.is_empty()).or(md["destinationIP"].as_str()).unwrap_or("?");
            Live {
                who: if src.contains(':') { format!("[{src}]:{src_port}") } else { format!("{src}:{src_port}") },
                target: host_port(host, port),
                udp: md["network"] == json!("udp"),
                up,
                down,
                start: started_at(c["start"].as_str().unwrap_or("")),
                change: now,
                reason: None,
                tag: route_tag(c),
                process: md["processPath"].as_str().unwrap_or("").to_string(),
                rule: c["rule"].as_str().unwrap_or("").to_string(),
                rate: (0.0, 0.0),
            }
        });
        let secs = POLL_INTERVAL.as_secs_f64();
        e.rate = (up.saturating_sub(e.up) as f64 / secs, down.saturating_sub(e.down) as f64 / secs);
        if (up, down) != (e.up, e.down) {
            e.up = up;
            e.down = down;
            e.change = now;
        }
        if !e.udp && e.reason.is_none() && now.duration_since(e.change) >= timeout {
            e.reason = Some(tr("idle timeout"));
            idle.push(cid.to_string());
        }
    }
    let gone: Vec<String> = st.live.keys().filter(|k| !seen.contains(*k)).cloned().collect();
    for cid in gone {
        let e = st.live.remove(&cid).unwrap();
        closed(st, &e, shared);
    }
    idle
}

fn closed(st: &State, e: &Live, shared: &Shared) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let secs = (now - e.start).max(0.0);
    let log_close = st.cfg["log_close"].as_bool().unwrap_or(false);
    let log_conn = st.cfg["log_connections"].as_bool().unwrap_or(true);
    let text = if e.udp {
        (log_close || log_conn).then(|| {
            (
                Level::Udp,
                tr("{who} UDP session ended · ↑ {fmt_size} ↓ {fmt_size2} · {value:.1f}s{extra}")
                    .replace("{who}", &e.who)
                    .replace("{fmt_size}", &fmt_size(e.up as f64))
                    .replace("{fmt_size2}", &fmt_size(e.down as f64))
                    .replace("{value:.1f}", &format!("{secs:.1}"))
                    .replace("{extra}", ""),
            )
        })
    } else {
        log_close.then(|| {
            (
                Level::Tcp,
                tr("{who} -> {target} closed · {reason} · ↑ {fmt_size} ↓ {fmt_size2} · {value:.1f}s")
                    .replace("{who}", &e.who)
                    .replace("{target}", &e.target)
                    .replace("{reason}", &e.reason.clone().unwrap_or_else(|| tr("normal close")))
                    .replace("{fmt_size}", &fmt_size(e.up as f64))
                    .replace("{fmt_size2}", &fmt_size(e.down as f64))
                    .replace("{value:.1f}", &format!("{secs:.1}")),
            )
        })
    };
    if let Some((level, t)) = text {
        // (logged without the state lock: the hook may call back into the owner)
        let message = crate::log::clean(&t);
        (shared.hooks.log)(level, &message);
    }
}

/// What sent a connection its `way`: the router rule's name when only one leads to that exit, else sing-box's words
/// for its conditions ("ip_cidr=10.0.0.0/8 => route(r0_0)") without the tag, which says nothing to anybody.
fn rule_text(proxy: &Value, way: Option<&(String, bool)>, raw: &str) -> String {
    if let Some((block, true)) = way {
        let routes = proxy["routes"].as_array().into_iter().flatten();
        let mut names = routes
            .filter(|r| r["block"] == json!(block) && r["bare"] != json!(true))
            .map(|r| r["name"].as_str().unwrap_or(""));
        if let (Some(name), None) = (names.next().filter(|n| !n.is_empty()), names.next()) {
            return name.into();
        }
    }
    if way.is_some_and(|w| !w.1) {
        // (a switch's rule-set says nothing to anybody)
        return "final".into();
    }
    raw.split(" => ").next().unwrap_or("").to_string()
}

/// The outbound tag the route chose for a Clash API connection: the last of its `chains`. sing-box lists the
/// chain from the outbound that dialled to the one the rule picked (through groups and selectors), so the first
/// can be an outbound of no block: a Direct block that leaves through a VPN bypass VM is a selector "r0_0" whose
/// connections dial through "bypass:<name>" (chains ["bypass:<name>", "r0_0"]).
fn route_tag(c: &Value) -> String {
    c["chains"].as_array().and_then(|a| a.last()).and_then(Value::as_str).unwrap_or("").to_string()
}

/// Add this poll's bytes (the card's exact totals du / dd) to tag_bytes. The Clash API lists only open
/// connections: a card without router rules has one exit and gets the whole amount; with rules, the unseen rest is
/// split like the seen bytes of this poll (or goes to the default exit when none was seen).
/// (Switches count as no rules: the default way as they stand.)
fn attribute(st: &mut State, du: f64, dd: f64) {
    let mut tick = std::mem::take(&mut st.tick_tags);
    let default = sbc::default_way(&st.proxy).0;
    if !sbc::route_exit_tags(&st.proxy).iter().any(|t| t.ruled) {
        tick = HashMap::from([(default, (du, dd))]);
    } else {
        let su: f64 = tick.values().map(|v| v.0).sum();
        let sd: f64 = tick.values().map(|v| v.1).sum();
        let (ru, rd) = ((du - su).max(0.0), (dd - sd).max(0.0));
        if ru > 0.0 || rd > 0.0 {
            let mut weights: Vec<(String, f64)> =
                tick.iter().filter(|(_, v)| v.0 + v.1 > 0.0).map(|(t, v)| (t.clone(), v.0 + v.1)).collect();
            let mut total: f64 = weights.iter().map(|w| w.1).sum();
            if total == 0.0 {
                weights = vec![(default, 1.0)];
                total = 1.0;
            }
            for (t, w) in weights {
                let got = tick.entry(t).or_default();
                got.0 += ru * w / total;
                got.1 += rd * w / total;
            }
        }
    }
    for (t, (u, d)) in tick {
        let got = st.tag_bytes.entry(t).or_default();
        got.0 += u;
        got.1 += d;
    }
}

/// a port in use that the app picked itself, not one the user set: the clash API's ("external controller") or the
/// IP version probe's inbound
fn own_port_taken(text: &str) -> bool {
    text.contains("external controller") || text.contains(&format!("[{}]", sbc::PROBE_TAG))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dial_to_many_addresses_is_one_short_line() {
        // as sing-box 1.15 wrote them (Windows)
        let four = "(dial tcp [2606:4700:4700::1001]:81: connectex: A socket operation was attempted to an unreachable \
                    network. | dial tcp [2606:4700:4700::1111]:81: connectex: A socket operation was attempted to an \
                    unreachable network. | dial tcp 1.0.0.1:81: i/o timeout | dial tcp 1.1.1.1:81: i/o timeout)";
        assert_eq!(shorten_dials(four), "1.0.0.1:81 and 3 more: Network unreachable ×2, Connection timed out ×2");
        let two = "(dial tcp 127.0.0.1:1: connectex: No connection could be made because the target machine actively \
                   refused it. | dial tcp [::1]:1: connectex: No connection could be made because the target machine \
                   actively refused it.)";
        assert_eq!(shorten_dials(two), "127.0.0.1:1 and 1 more: Connection refused ×2");
        // an unknown reason is kept (without "connectex:"); text around the list stays
        assert_eq!(
            shorten_dials("open outbound connection: (dial tcp [::1]:9: connectex: odd. | dial tcp [::2]:9: eof)!"),
            "open outbound connection: [::1]:9 and 1 more: odd, eof!"
        );
        // one address, or a list in another wording: as it was
        for same in ["dial tcp 1.1.1.1:81: i/o timeout", "(dial tcp 1.1.1.1:81: i/o timeout)", "(a | b)", "EOF"] {
            assert_eq!(shorten_dials(same), same);
        }
    }

    #[test]
    fn route_tag_is_the_one_the_rule_picked() {
        // a Direct block through a bypass VM (a selector), a group's member, a plain outbound
        assert_eq!(route_tag(&json!({"chains": ["bypass:DirectLink", "r0_0"]})), "r0_0");
        // the rule that sent it: by name when there is one way there only
        let route = |name: &str, block: &str| json!({"name": name, "block": block});
        let p = json!({"routes": [route("Work", "w"), route("A", "x"), route("B", "x"), route("", "y")]});
        let said =
            |block: &str, ruled| rule_text(&p, Some(&(block.to_string(), ruled)), "ip_cidr=10.0.0.0/8 => route(r0_0)");
        assert_eq!((said("w", true).as_str(), said("x", true).as_str()), ("Work", "ip_cidr=10.0.0.0/8"));
        assert_eq!((said("y", true).as_str(), rule_text(&p, None, "final").as_str()), ("ip_cidr=10.0.0.0/8", "final"));
        assert_eq!(route_tag(&json!({"chains": ["r1_m2", "r1_"]})), "r1_");
        assert_eq!(route_tag(&json!({"chains": ["out0"]})), "out0");
        assert_eq!(route_tag(&json!({})), "");
        let proxy = json!({"exit": "x", "routes": [{"block": "d", "outbound": {"type": "direct"}}]});
        assert_eq!(
            sbc::exit_of_tag(&proxy, &route_tag(&json!({"chains": ["bypass:DirectLink", "r0_0"]}))).as_deref(),
            Some("d")
        );
    }

    #[test]
    fn line_patterns() {
        let c = LINE
            .captures("INFO[0001] [3245104543 0ms] inbound/socks[in]: inbound connection from 127.0.0.1:51000")
            .unwrap();
        assert_eq!(&c[1], "INFO");
        assert_eq!(&c[2], "3245104543");
        assert_eq!(FROM.captures(&c[3]).unwrap()[1].to_string(), "127.0.0.1:51000");
        assert!(TO.is_match("inbound/socks[in]: inbound packet connection to 1.1.1.1:53"));
        assert!(REJECT.is_match("router: match[3] => reject"));
        assert_eq!(&REJECT.captures("router: pre-match[7] inbound=in ip_cidr=192.0.2.9/32 => reject").unwrap()[1], "7");
        assert!(REJECT.is_match("router: match[5] network=tcp => route(sink, override_address=127.0.0.1)"));
        assert_eq!(&DNS_ASK.captures("dns: exchange ads.example.com. IN AAAA").unwrap()[1], "ads.example.com");
        let m = "dns: match[1] query_type=A domain_suffix=a.com => predefined(NOERROR,*.\t3600\tIN\tA\t0.0.0.0)";
        assert_eq!(&DNS_BLOCK.captures(m).unwrap()[1], "1");
        assert!(DNS_BLOCK.is_match("dns: match[0] domain_suffix=a.com => predefined(NXDOMAIN)"));
        let e = PROC_ERR.captures("inbound/socks[in]: process connection from 10.0.0.9:5000: socks5: authentication failed, username=bob, password=x").unwrap();
        assert_eq!(&e[1], "10.0.0.9:5000");
        assert_eq!(&AUTH_USER.captures(&e[2]).unwrap()[1], "bob");
        let f = OPEN_FAIL
            .captures("connection: open connection to [1.2.3.4,::1] using outbound/socks[bypass:DirectLink]: socks5: request rejected, code=4")
            .unwrap();
        assert_eq!((&f[1], &f[2], &f[3]), ("[1.2.3.4,::1]", "bypass:DirectLink", "socks5: request rejected, code=4"));
        assert_eq!(hide_secrets("a password=hunter2 b"), "a password=*** b");
        assert_eq!(py_repr("bob"), "'bob'");
        assert_eq!(py_repr("o'k"), "\"o'k\"");
    }

    #[test]
    fn start_errors() {
        assert!(matches!(
            start_error("listen tcp 127.0.0.1:1080: bind: Only one usage of each socket address"),
            StartError::PortInUse(_)
        ));
        assert!(own_port_taken(
            "finish-start clash server: external controller listen error: listen tcp 127.0.0.1:38013: bind: address already in use"
        ));
        assert!(own_port_taken(
            "start inbound/socks[ipprobe]: listen tcp 127.0.0.1:5555: bind: address already in use"
        ));
        assert!(!own_port_taken("start inbound/socks[in]: listen tcp 127.0.0.1:1080: bind: address already in use"));
        assert!(
            matches!(start_error("decode config: password=abc bad"), StartError::Other(t) if t == "sing-box: decode config: password=*** bad")
        );
    }

    #[test]
    fn clash_start_times() {
        assert_eq!(started_at("2026-11-24T00:00:00Z"), 1795478400.0);
        assert_eq!(started_at("2026-11-24T09:00:00.5+09:00"), 1795478400.5);
    }
}
