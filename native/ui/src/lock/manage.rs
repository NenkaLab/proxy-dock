//! What managing the lock needs, without a window: the ways as the settings list them, the policy's choices, the
//! recovery phrase to check back, how long a pause is (as the Slint window's ui_lock.rs has them).

use proxydock_core::{i18n::tr, lock, log::local_minute};
use serde_json::{Value, json};

use super::state::{kind_icon, kind_title};

pub const WORDS: [u32; 3] = [12, 18, 24];
const IDLE: [u32; 5] = [0, 5, 10, 15, 30];
const GRACE: [u32; 5] = [0, 1, 5, 15, 30];
const WIPE: [u32; 4] = [0, 5, 10, 20];
/// the lengths of a pause (minutes): those chosen add up
pub const PAUSES: [i64; 11] = [5, 15, 30, 60, 180, 360, 720, 1440, 2880, 10080, 20160];

/// A way to unlock as the settings show it.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub title: String,
    pub desc: String,
    pub icon: &'static str,
    pub admin: bool,
}

impl Slot {
    /// (the phrase is the way out when the others are lost: always there, always last)
    pub fn fixed(&self) -> bool {
        self.kind == "recovery"
    }
}

/// One choice of the policy, as its drop-down shows it.
pub struct Choice {
    pub key: &'static str,
    pub label: String,
    pub desc: String,
    pub items: Vec<String>,
    values: Vec<Value>,
    pub now: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Manage {
    core: Value,
    pub slots: Vec<Slot>,
}

fn minutes(n: u32) -> String {
    if n == 1 { tr("1 minute") } else { tr("{n} minutes").replace("{n}", &n.to_string()) }
}

pub fn words(n: u32) -> String {
    tr("{n} words").replace("{n}", &n.to_string())
}

impl Manage {
    pub fn read(&mut self, v: &Value) {
        let mut slots: Vec<Slot> = v["slots"].as_array().into_iter().flatten().map(slot).collect();
        slots.sort_by_key(Slot::fixed);
        *self = Self { core: v.clone(), slots };
    }

    fn is(&self, key: &str) -> bool {
        self.core[key] == json!(true)
    }

    pub fn enabled(&self) -> bool {
        self.is("enabled")
    }

    pub fn locked(&self) -> bool {
        self.is("locked")
    }

    pub fn admin_separate(&self) -> bool {
        self.is("admin_separate")
    }

    /// When the two-step code is asked ("" never, "unlock", "change").
    pub fn otp(&self) -> &str {
        self.core["policy"]["otp"].as_str().unwrap_or("")
    }

    /// The automatic locks are paused: until when, in words.
    pub fn paused(&self) -> Option<String> {
        self.is("paused").then(|| match self.core["pause_until"].as_i64().unwrap_or(0) {
            0 => tr("Automatic locks are paused until you turn them back on"),
            t => tr("Automatic locks are paused until {time}").replace("{time}", &local_minute(t)),
        })
    }

    /// The ways that can be put in order.
    pub fn movable(&self) -> usize {
        self.slots.iter().filter(|s| !s.fixed()).count()
    }

    /// The ways' ids with the one at `from` moved to `to` (None: it cannot).
    pub fn moved(&self, from: usize, to: usize) -> Option<Vec<String>> {
        let n = self.movable();
        if from == to || from >= n || to >= n {
            return None;
        }
        let mut ids: Vec<String> = self.slots.iter().map(|s| s.id.clone()).collect();
        let id = ids.remove(from);
        ids.insert(to, id);
        Some(ids)
    }

    /// The policy with `key` as `value`, whole as the core takes it.
    pub fn policy(&self, key: &str, value: Value) -> Value {
        let mut p = self.core["policy"].clone();
        p[key] = value;
        json!({"cmd": "lock_policy", "policy": p})
    }

    /// The command for the `i`th item of a choice.
    pub fn choose(&self, choice: &Choice, i: usize) -> Value {
        self.policy(choice.key, choice.values.get(i).cloned().unwrap_or_default())
    }

    /// The policy's switches: (key, label, description, on).
    pub fn switches(&self) -> Vec<(&'static str, String, String, bool)> {
        let on = |k: &str| self.core["policy"][k] != json!(false);
        let mut out = vec![(
            "lock_on_open",
            tr("Lock when the window opens"),
            tr("Asks each time the window opens, and locks the panel when the last window closes"),
            on("lock_on_open"),
        )];
        if self.core["os_lock_known"] != json!(false) {
            out.push((
                "lock_on_os_lock",
                tr("Lock with the computer"),
                tr("When the session is locked or the computer sleeps"),
                on("lock_on_os_lock"),
            ));
        }
        out
    }

    pub fn choices(&self) -> Vec<Choice> {
        let p = &self.core["policy"];
        let numbers = |key, label: &str, desc: &str, list: &[u32], or: usize, name: &dyn Fn(u32) -> String| Choice {
            key,
            label: tr(label),
            desc: tr(desc),
            items: list.iter().map(|n| name(*n)).collect(),
            values: list.iter().map(|n| json!(n)).collect(),
            now: list.iter().position(|n| p[key] == json!(n)).unwrap_or(or),
        };
        let texts = |key, label: &str, desc: &str, items: Vec<(String, String)>| Choice {
            key,
            label: tr(label),
            desc: if desc.is_empty() { String::new() } else { tr(desc) },
            now: items.iter().position(|i| p[key].as_str() == Some(&i.0)).unwrap_or(0),
            values: items.iter().map(|i| json!(i.0)).collect(),
            items: items.into_iter().map(|i| i.1).collect(),
        };
        let idle = if self.core["idle_known"] == json!(false) {
            "After this long without using ProxyDock's window"
        } else {
            "After this long without keyboard or mouse input"
        };
        let typed = |s: &&Slot| !s.fixed() && !matches!(s.kind.as_str(), "os" | "network" | "tang");
        let mut tray = vec![(String::new(), tr("The first in the list"))];
        tray.extend(self.slots.iter().filter(typed).map(|s| (s.id.clone(), s.title.clone())));
        vec![
            numbers("idle_minutes", "Lock when idle", idle, &IDLE, 2, &|n| {
                if n == 0 { tr("Never") } else { minutes(n) }
            }),
            numbers(
                "grace_minutes",
                "Confirm changes again after",
                "After a confirmation, further changes go through for this long",
                &GRACE,
                2,
                &|n| if n == 0 { tr("Every time") } else { minutes(n) },
            ),
            numbers(
                "wipe_after",
                "Wipe after failed attempts",
                "Deletes the settings after this many wrong attempts in a row. A copy of the files is not stopped by this",
                &WIPE,
                0,
                &|n| if n == 0 { tr("Never") } else { tr("After {n} failures").replace("{n}", &n.to_string()) },
            ),
            texts(
                "autostart",
                "At sign-in",
                "For a PC only you use, opening with this OS account is easier: the proxies start and the window still asks",
                vec![("prompt".into(), tr("Ask to unlock")), ("os".into(), tr("Open with this OS account"))],
            ),
            texts(
                "tray_slot",
                "Tray unlock",
                "The way the tray panel offers first. Unlocking there opens the tray only (its switches and groups): the window still asks. Unlocking the window opens the tray too",
                tray,
            ),
        ]
    }

    /// When the two-step code is asked for.
    pub fn otp_choice(&self) -> Choice {
        Choice {
            key: "otp",
            label: tr("Ask for it"),
            desc: String::new(),
            items: otp_times(),
            values: vec![json!("unlock"), json!("change")],
            now: usize::from(self.otp() == "change"),
        }
    }
}

pub fn otp_times() -> Vec<String> {
    vec![tr("At every unlock"), tr("Only to confirm changes")]
}

fn slot(s: &Value) -> Slot {
    let text = |k: &str| s[k].as_str().unwrap_or("").to_string();
    let (kind, label) = (text("kind"), text("label"));
    let name = kind_title(&kind);
    // (the local day it was added: "YYYY-MM-DD HH:MM" without the time)
    let day: String = local_minute(s["created"].as_i64().unwrap_or(0)).chars().take(10).collect();
    let mut desc = tr("Added {when}").replace("{when}", &day);
    if matches!(kind.as_str(), "pin" | "os" | "hello") {
        desc = format!("{desc} · {}", tr("this PC and account only"));
    }
    if !text("net").is_empty() {
        desc = format!("{desc} · {}", text("net"));
    }
    Slot {
        id: text("id"),
        title: if label.is_empty() { name } else { format!("{label} · {name}") },
        icon: kind_icon(&kind),
        admin: s["admin"] == json!(true),
        kind,
        label,
        desc,
    }
}

/// The kinds of way that can be added here. `hello` and `fido`: whether this computer has them.
pub fn add_kinds(hello: bool, fido: bool) -> Vec<&'static str> {
    let mut out = vec!["password", "pin", "os", "keyfile"];
    out.extend(hello.then_some("hello"));
    if fido {
        out.extend(["fido2", "passkey"]);
    }
    out.extend(proxydock_core::seckey::yubikey::available().then_some("yubikey"));
    out.extend(["network", "tang"]);
    out
}

/// The recovery phrase, shown once, and the two words asked back.
#[derive(Clone, PartialEq)]
pub struct Phrase {
    pub words: Vec<String>,
    pub ask: (usize, usize),
}

impl Phrase {
    /// `random` picks the words asked.
    pub fn new(phrase: &str, random: usize) -> Option<Self> {
        let words: Vec<String> = phrase.split_whitespace().map(String::from).collect();
        let n = words.len();
        if n < 2 {
            return None;
        }
        let a = random % n;
        let b = (a + 1 + (random / n) % (n - 1)) % n;
        Some(Self { words, ask: (a.min(b), a.max(b)) })
    }

    pub fn right(&self, a: &str, b: &str) -> bool {
        self.words[self.ask.0].eq_ignore_ascii_case(a.trim()) && self.words[self.ask.1].eq_ignore_ascii_case(b.trim())
    }
}

/// A password's rough strength: the characters it draws from times its length (bits), in a word.
pub fn strength(pw: &str) -> String {
    let has = |f: fn(char) -> bool| pw.chars().any(f);
    let pool: f64 = [
        (has(|c| c.is_ascii_lowercase()), 26.0),
        (has(|c| c.is_ascii_uppercase()), 26.0),
        (has(|c| c.is_ascii_digit()), 10.0),
        (has(|c| c.is_ascii_punctuation() || c == ' '), 33.0),
        (has(|c| !c.is_ascii()), 100.0),
    ]
    .iter()
    .filter(|p| p.0)
    .map(|p| p.1)
    .sum();
    // (repeated characters count once)
    let mut distinct: Vec<char> = pw.chars().collect();
    distinct.sort_unstable();
    distinct.dedup();
    let n = pw.chars().count();
    let bits = (n as f64).min(distinct.len() as f64 * 2.0) * f64::log2(pool.max(2.0));
    let word = match bits {
        _ if n < lock::MIN_PASSWORD => tr("too short"),
        b if b < 40.0 => tr("weak"),
        b if b < 64.0 => tr("fair"),
        _ => tr("strong"),
    };
    tr("Strength: {word}").replace("{word}", &word)
}

/// A pause's length on its chip: "15 min", "3 h", "2 d", "1 wk".
pub fn pause_label(min: i64) -> String {
    let (n, unit) = match min {
        m if m < 60 => (m, "{n} min"),
        m if m < 1440 => (m / 60, "{n} h"),
        m if m < 10080 => (m / 1440, "{n} d"),
        m => (m / 10080, "{n} wk"),
    };
    tr(unit).replace("{n}", &n.to_string())
}

/// The chosen lengths together, at most what the core allows.
pub fn pause_minutes(on: &[bool; PAUSES.len()]) -> i64 {
    let sum: i64 = PAUSES.iter().zip(on).filter(|(_, on)| **on).map(|(m, _)| m).sum();
    sum.min(lock::PAUSE_MAX_SECS / 60)
}

/// "4 h in all · until …"
pub fn pause_text(min: i64) -> String {
    if min == 0 {
        return tr("Choose one or more lengths of time: they add up");
    }
    tr("{time} in all · until {end}")
        .replace("{time}", &proxydock_core::util::duration_text(min as u64 * 60))
        .replace("{end}", &local_minute(lock::now() + min * 60))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manage() -> Manage {
        let mut m = Manage::default();
        m.read(&json!({"enabled": true, "policy": {"idle_minutes": 15, "tray_slot": "b", "otp": "change", "new": 7},
            "slots": [{"id": "r", "kind": "recovery"}, {"id": "a", "kind": "password", "label": "Home"},
            {"id": "b", "kind": "pin"}, {"id": "n", "kind": "network", "net": "192.168.0.0/24"}]}));
        m
    }

    #[test]
    fn the_phrase_stays_last_and_the_rest_moves() {
        let m = manage();
        assert_eq!(m.slots.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["a", "b", "n", "r"]);
        assert_eq!(m.moved(0, 1).unwrap(), ["b", "a", "n", "r"]);
        assert!(m.moved(2, 3).is_none() && m.moved(1, 1).is_none() && m.moved(3, 0).is_none());
        assert!(m.slots[0].title.starts_with("Home · ") && m.slots[2].desc.ends_with("192.168.0.0/24"));
    }

    #[test]
    fn a_policy_goes_back_whole() {
        let m = manage();
        let all = m.choices();
        let tray = all.iter().find(|c| c.key == "tray_slot").unwrap();
        // (a network opens nothing by hand: the tray does not offer it)
        assert_eq!((tray.now, tray.items.len()), (2, 3));
        let v = m.choose(tray, 0);
        assert_eq!((&v["policy"]["tray_slot"], &v["policy"]["idle_minutes"]), (&json!(""), &json!(15)));
        assert_eq!((&v["policy"]["new"], &v["policy"]["otp"]), (&json!(7), &json!("change")));
        assert_eq!(all[0].now, 3);
        assert_eq!(m.otp_choice().now, 1);
    }

    #[test]
    fn two_different_words_are_asked_back() {
        let text = (1..=12).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
        for r in 0..500 {
            let p = Phrase::new(&text, r).unwrap();
            assert!(p.ask.0 < p.ask.1 && p.ask.1 < 12);
            let (a, b) = (p.words[p.ask.0].clone(), p.words[p.ask.1].clone());
            assert!(p.right(&format!(" {} ", a.to_uppercase()), &b) && !p.right(&b, &a));
        }
        assert!(Phrase::new("one", 3).is_none());
    }

    #[test]
    fn pauses_add_up_to_the_limit() {
        let mut on = [false; PAUSES.len()];
        assert_eq!(pause_minutes(&on), 0);
        (on[1], on[3]) = (true, true);
        assert_eq!(pause_minutes(&on), 75);
        assert!(pause_minutes(&[true; PAUSES.len()]) <= 30 * 1440);
    }
}
