//! The automatic IP version of a Direct exit: per site, IPv4 or IPv6 first, whichever ProxyDock measured faster
//! through that exit.
//!
//! * A running card with such exits gets a probe inbound in its sing-box ([`crate::singbox::compile`]): a SOCKS5
//!   CONNECT through it with an exit's account leaves exactly the way that exit's connections do (a Direct line
//!   VM, a network card), so the time to its answer is the time to connect that way.
//! * When the card's log shows a connection to a name through such an exit, the name is measured unless it was in
//!   the last [`STALE`] (and again sooner when connections to it fail, after [`RETRY_GAP`]): one IPv4 and one IPv6
//!   address of it, twice each, one site at a time, [`SPACING`] apart.
//! * The faster one wins with a margin ([`decide`]: no flapping between two close results); a version that does not
//!   connect loses. Names IPv6 won go into the exit's rule-set file, which sing-box reloads by itself: from then on
//!   they are looked up IPv6 first, the rest IPv4 first.
//! * Results are kept in `ipversion.json` in the settings folder (next to the run folder) under a salted SHA-256 of (way out, name): no site
//!   names on disk there. The rule-set files of a running card do hold the names (sing-box must read them); they
//!   are removed when it stops.

use crate::bypass::hub::Endpoint;
use crate::singbox::compile::AutoExit;
use crate::sync::Locked;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// a site is measured again after this long
pub const STALE: Duration = Duration::from_secs(24 * 3600);
/// connections to it failing get it measured again, at most this often
pub const RETRY_GAP: Duration = Duration::from_secs(600);
/// between two measurements (all cards together)
pub const SPACING: Duration = Duration::from_secs(2);
/// sites waiting to be measured, per card (more are dropped: they come back with their next connection)
const QUEUE_MAX: usize = 200;
/// results kept (the oldest go first)
const KEEP: usize = 20000;
const TRY_TIMEOUT: Duration = Duration::from_secs(5);

/// one site's result: the winner (4 / 6), when, and the times (ms; None = did not connect, or no such address)
#[derive(Clone, Debug, PartialEq)]
pub struct Rec {
    pub pick: u8,
    pub at: u64,
    pub v4: Option<u32>,
    pub v6: Option<u32>,
}

struct Db {
    path: PathBuf,
    salt: String,
    recs: HashMap<String, Rec>,
    dirty: bool,
    saved: Instant,
}

impl Db {
    fn load(path: PathBuf) -> Db {
        let v: Value =
            std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        let mut salt = v["salt"].as_str().unwrap_or("").to_string();
        if salt.len() < 16 {
            salt = crate::util::random_hex(16);
        }
        let recs = v["sites"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, r)| {
                let ms = |x: &Value| x.as_u64().map(|n| n as u32);
                Some((
                    k.clone(),
                    Rec { pick: r["p"].as_u64()? as u8, at: r["t"].as_u64()?, v4: ms(&r["a"]), v6: ms(&r["b"]) },
                ))
            })
            .collect();
        Db { path, salt, recs, dirty: false, saved: Instant::now() }
    }

    fn key(&self, way: &str, name: &str) -> String {
        site_key(&self.salt, way, name)
    }

    fn save(&mut self) {
        if self.recs.len() > KEEP {
            let mut by_age: Vec<(u64, String)> = self.recs.iter().map(|(k, r)| (r.at, k.clone())).collect();
            by_age.sort();
            for (_, k) in by_age.into_iter().take(self.recs.len() - KEEP) {
                self.recs.remove(&k);
            }
        }
        let sites: serde_json::Map<String, Value> =
            self.recs.iter().map(|(k, r)| (k.clone(), json!({"p": r.pick, "t": r.at, "a": r.v4, "b": r.v6}))).collect();
        let text = json!({"version": 1, "salt": self.salt, "sites": sites}).to_string();
        if let Some(d) = self.path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = self.path.with_extension("tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
        self.dirty = false;
        self.saved = Instant::now();
    }
}

static DB: OnceLock<Mutex<Db>> = OnceLock::new();
/// the results file: next to the run folder of the first card that measured (the settings folder in the app; a
/// test's own folder in tests, never the user's)
static DB_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

fn db() -> &'static Mutex<Db> {
    DB.get_or_init(|| {
        let path = DB_PATH.locked().clone().unwrap_or_else(|| crate::paths::app_dir().join("ipversion.json"));
        Mutex::new(Db::load(path))
    })
}

/// the salted hash a site's result is kept under (lower-case name, the way out it was measured on)
pub fn site_key(salt: &str, way: &str, name: &str) -> String {
    let mut h = Sha256::new();
    h.update(salt.as_bytes());
    h.update([0]);
    h.update(way.as_bytes());
    h.update([0]);
    h.update(name.to_ascii_lowercase().as_bytes());
    crate::util::hex(&h.finalize()[..16])
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Which version wins: the one that connects; with both, the faster by a margin (10 ms or 15 %), else the one
/// that won before (`prev`, IPv4 at first).
pub fn decide(v4: Option<u32>, v6: Option<u32>, prev: u8) -> u8 {
    match (v4, v6) {
        (None, None) => prev,
        (Some(_), None) => 4,
        (None, Some(_)) => 6,
        (Some(a), Some(b)) => {
            let margin = (a.min(b) * 15 / 100).max(10);
            if prev == 6 {
                if a + margin < b { 4 } else { 6 }
            } else if b + margin < a {
                6
            } else {
                4
            }
        }
    }
}

/// "host:port" -> (name, port) when host is a name (not an address)
fn split_target(target: &str) -> Option<(String, u16)> {
    let (host, port) = target.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() || host.parse::<IpAddr>().is_ok() {
        return None;
    }
    Some((host.to_ascii_lowercase(), port))
}

struct Exit {
    e: AutoExit,
    set_path: PathBuf,
    /// the names IPv6 won that this card has seen (its rule-set)
    v6: Mutex<BTreeSet<String>>,
}

struct Job {
    exit: usize,
    name: String,
    port: u16,
}

/// The measuring of one running card.
pub struct Card {
    exits: Vec<Exit>,
    probe_port: u16,
    secret: String,
    queue: Mutex<VecDeque<Job>>,
    queued: Mutex<HashSet<(usize, String)>>,
    /// (exit, name) -> when connections failing last asked for a measurement
    retried: Mutex<HashMap<(usize, String), Instant>>,
    wake: Condvar,
    stop: AtomicBool,
}

/// one measurement at a time across cards
static TURN: Mutex<()> = Mutex::new(());

impl Card {
    /// The card's automatic exits, its probe and the folder of its rule-sets (written empty now).
    pub fn start(card_id: &str, exits: Vec<AutoExit>, probe_port: u16, secret: &str, dir: &Path) -> Arc<Card> {
        Self::start_with(card_id, exits, probe_port, secret, dir, false)
    }

    /// `start` for a sing-box taken over across a restart (`crate::handoff`): its rule-sets stay as they are
    pub fn resume(card_id: &str, exits: Vec<AutoExit>, probe_port: u16, secret: &str, dir: &Path) -> Arc<Card> {
        Self::start_with(card_id, exits, probe_port, secret, dir, true)
    }

    fn start_with(
        card_id: &str,
        exits: Vec<AutoExit>,
        probe_port: u16,
        secret: &str,
        dir: &Path,
        keep: bool,
    ) -> Arc<Card> {
        {
            let mut p = DB_PATH.locked();
            if p.is_none() {
                *p = Some(dir.parent().unwrap_or(dir).join("ipversion.json"));
            }
        }
        let exits: Vec<Exit> = exits
            .into_iter()
            .map(|e| {
                let set_path = PathBuf::from(crate::singbox::compile::ip6_set_path(
                    &dir.display().to_string(),
                    card_id,
                    &e.set_tag,
                ));
                let v6 = if keep { read_set(&set_path) } else { BTreeSet::new() };
                if !keep || !set_path.exists() {
                    write_set(&set_path, &v6);
                }
                Exit { e, set_path, v6: Mutex::new(v6) }
            })
            .collect();
        let card = Arc::new(Card {
            exits,
            probe_port,
            secret: secret.to_string(),
            queue: Mutex::new(VecDeque::new()),
            queued: Mutex::new(HashSet::new()),
            retried: Mutex::new(HashMap::new()),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        let c = card.clone();
        std::thread::Builder::new().name("ipver".into()).spawn(move || c.run()).ok();
        card
    }

    /// The rule-set files written before sing-box starts (empty).
    pub fn set_paths(&self) -> Vec<PathBuf> {
        self.exits.iter().map(|x| x.set_path.clone()).collect()
    }

    /// A connection to `target` ("name:port") left through sing-box outbound `leaf`.
    pub fn seen(&self, leaf: &str, target: &str) {
        let Some((name, port)) = split_target(target) else { return };
        for (i, x) in self.exits.iter().enumerate().filter(|(_, x)| x.e.leaf == leaf) {
            let rec = {
                let db = db().locked();
                db.recs.get(&db.key(&x.e.way, &name)).cloned()
            };
            match rec {
                Some(r) => {
                    self.apply(i, &name, r.pick);
                    if unix_now().saturating_sub(r.at) > STALE.as_secs() {
                        self.enqueue(i, name.clone(), port);
                    }
                }
                None => self.enqueue(i, name.clone(), port),
            }
        }
    }

    /// A connection to `target` through `leaf` failed: measured again (not more often than [`RETRY_GAP`]).
    pub fn failed(&self, leaf: &str, target: &str) {
        let Some((name, port)) = split_target(target) else { return };
        for (i, x) in self.exits.iter().enumerate().filter(|(_, x)| x.e.leaf == leaf) {
            let measured = {
                let db = db().locked();
                db.recs.get(&db.key(&x.e.way, &name)).map(|r| r.at)
            };
            let recent = measured.is_some_and(|t| unix_now().saturating_sub(t) < RETRY_GAP.as_secs());
            let mut retried = self.retried.locked();
            let key = (i, name.clone());
            if recent || retried.get(&key).is_some_and(|t| t.elapsed() < RETRY_GAP) {
                continue;
            }
            retried.insert(key, Instant::now());
            if retried.len() > 5000 {
                retried.clear();
            }
            drop(retried);
            self.enqueue(i, name.clone(), port);
        }
    }

    fn enqueue(&self, exit: usize, name: String, port: u16) {
        if !self.queued.locked().insert((exit, name.clone())) {
            return;
        }
        let mut q = self.queue.locked();
        if q.len() >= QUEUE_MAX {
            self.queued.locked().remove(&(exit, name));
            return;
        }
        q.push_back(Job { exit, name, port });
        self.wake.notify_all();
    }

    /// the name goes into (6) or out of (4) the exit's rule-set
    fn apply(&self, exit: usize, name: &str, pick: u8) {
        let x = &self.exits[exit];
        let mut set = x.v6.locked();
        let changed = if pick == 6 { set.insert(name.to_string()) } else { set.remove(name) };
        if changed {
            write_set(&x.set_path, &set);
        }
    }

    fn run(&self) {
        loop {
            let job = {
                let mut q = self.queue.locked();
                while q.is_empty() && !self.stop.load(Ordering::SeqCst) {
                    q = self.wake.wait_timeout(q, Duration::from_secs(30)).unwrap().0;
                    flush(false);
                }
                if self.stop.load(Ordering::SeqCst) {
                    return;
                }
                q.pop_front().unwrap()
            };
            {
                let _turn = TURN.locked();
                if self.stop.load(Ordering::SeqCst) {
                    return;
                }
                self.measure(&job);
                std::thread::sleep(SPACING);
            }
            self.queued.locked().remove(&(job.exit, job.name.clone()));
            flush(false);
        }
    }

    fn measure(&self, job: &Job) {
        let x = &self.exits[job.exit];
        let Ok(addrs) = (job.name.as_str(), job.port).to_socket_addrs() else { return };
        let addrs: Vec<SocketAddr> = addrs.collect();
        let v4 = addrs.iter().find(|a| a.is_ipv4()).copied();
        let v6 = addrs.iter().find(|a| a.is_ipv6()).copied();
        if v4.is_none() && v6.is_none() {
            return;
        }
        let ep = Endpoint { port: self.probe_port, user: x.e.user.clone(), pass: self.secret.clone() };
        let time = |a: Option<SocketAddr>| -> Option<u32> {
            let a = a?;
            let mut best: Option<u32> = None;
            for _ in 0..2 {
                if self.stop.load(Ordering::SeqCst) {
                    return best;
                }
                if let crate::bypass::health::Reply::Ok(d) = crate::bypass::health::connect(&ep, a, TRY_TIMEOUT) {
                    let ms = d.as_millis().min(u32::MAX as u128) as u32;
                    best = Some(best.map_or(ms, |b| b.min(ms)));
                }
            }
            best
        };
        let (t4, t6) = (time(v4), time(v6));
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        let pick = {
            let mut db = db().locked();
            let key = db.key(&x.e.way, &job.name);
            let prev = db.recs.get(&key).map_or(4, |r| r.pick);
            let pick = decide(t4, t6, prev);
            db.recs.insert(key, Rec { pick, at: unix_now(), v4: t4, v6: t6 });
            db.dirty = true;
            pick
        };
        self.apply(job.exit, &job.name, pick);
    }

    /// the probe inbound's port and secret
    pub fn probe(&self) -> (u16, String) {
        (self.probe_port, self.secret.clone())
    }

    /// Handed over to the next copy of ProxyDock: no more measuring here, the results saved, the rule-sets left for
    /// the sing-box that goes on running (the next copy measures on).
    pub fn pause(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.wake.notify_all();
        flush(true);
    }

    /// The card stopped: no more measuring, its rule-sets removed, the results saved.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.wake.notify_all();
        for x in &self.exits {
            let _ = std::fs::remove_file(&x.set_path);
        }
        flush(true);
    }
}

/// save the results when they changed (at most every 30 s unless `now`)
fn flush(now: bool) {
    // (nothing measured yet: nothing to save, and the file is not even read)
    let Some(db) = DB.get() else { return };
    let mut db = db.locked();
    if db.dirty && (now || db.saved.elapsed() > Duration::from_secs(30)) {
        db.save();
    }
}

/// a sing-box source rule-set of these names (written whole, then moved over: sing-box never reads half of it)
/// the names in a rule-set file `write_set` wrote (none when it cannot be read)
fn read_set(path: &Path) -> BTreeSet<String> {
    let v: Value = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    v["rules"][0]["domain"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect()
}

fn write_set(path: &Path, names: &BTreeSet<String>) {
    let rules = if names.is_empty() { json!([]) } else { json!([{"domain": names}]) };
    let text = json!({"version": 3, "rules": rules}).to_string();
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decisions() {
        assert_eq!(decide(Some(50), Some(20), 4), 6);
        assert_eq!(decide(Some(50), Some(45), 4), 4, "within the margin: stays");
        assert_eq!(decide(Some(45), Some(50), 6), 6, "within the margin: stays IPv6");
        assert_eq!(decide(Some(20), Some(60), 6), 4);
        assert_eq!(decide(None, Some(300), 4), 6);
        assert_eq!(decide(Some(300), None, 6), 4);
        assert_eq!(decide(None, None, 6), 6);
        // big times: 15 %
        assert_eq!(decide(Some(400), Some(350), 4), 4);
        assert_eq!(decide(Some(400), Some(330), 4), 6);
    }

    #[test]
    fn keys_and_targets() {
        let k = site_key("salt", "@bypass|", "Example.COM");
        assert_eq!(k, site_key("salt", "@bypass|", "example.com"));
        assert_ne!(k, site_key("salt", "Wi-Fi|", "example.com"));
        assert_ne!(k, site_key("other", "@bypass|", "example.com"));
        assert_eq!(k.len(), 32);
        assert!(!k.contains("example"));
        assert_eq!(split_target("www.Example.com:443"), Some(("www.example.com".into(), 443)));
        assert_eq!(split_target("1.2.3.4:443"), None);
        assert_eq!(split_target("[2001:db8::1]:443"), None);
        assert_eq!(split_target("intranet:80"), Some(("intranet".into(), 80)));
        assert_eq!(split_target("example.com"), None);
    }

    #[test]
    fn rule_set_files() {
        let dir = std::env::temp_dir().join(format!("pd-ipver-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let e = AutoExit {
            tag: "out0".into(),
            leaf: "out0".into(),
            way: "|".into(),
            set_tag: "ip6_0".into(),
            user: "p0".into(),
        };
        // (port 9: nothing measures; only the rule-set is looked at)
        let card = Card::start("c1", vec![e], 9, "secret12", &dir);
        let path = card.set_paths()[0].clone();
        let read = || serde_json::from_str::<Value>(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(read(), json!({"version": 3, "rules": []}));
        card.apply(0, "a.example", 6);
        card.apply(0, "b.example", 6);
        assert_eq!(read()["rules"][0]["domain"], json!(["a.example", "b.example"]));
        card.apply(0, "a.example", 4);
        assert_eq!(read()["rules"][0]["domain"], json!(["b.example"]));
        card.stop();
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
