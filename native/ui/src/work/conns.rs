//! What the connections page shows, pure: the open connections as the core lists them (controller.rs: ev
//! "connections"), those the words of the filter pick, and what to tell the core to close some.

use std::collections::HashMap;

use routedock_core::{i18n::tr, log::fmt_size};
use serde_json::{Value, json};

use super::stats::rate;

/// so many that are over keep their place under the pointer
const MOST_OVER: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub struct Conn {
    card: String,
    id: String,
    pub udp: bool,
    /// "example.com:443"
    pub target: String,
    /// its card, program, exit, …, how much and how long
    pub detail: String,
    up: f64,
    down: f64,
    /// what the filter looks in, in lower case
    text: String,
    /// closed since, but still in its place (see `Conns::hold`)
    pub over: bool,
}

impl Conn {
    fn parse(v: &Value, now: f64) -> Self {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let n = |k: &str| v[k].as_f64().unwrap_or(0.0);
        let process = s("process");
        let program = process.rsplit(['\\', '/']).next().unwrap_or("");
        let exit = Some(s("exit_name")).filter(|e| !e.is_empty()).map_or(String::new(), |e| format!("→ {e}"));
        let rule = Some(s("rule")).filter(|r| r != "final").unwrap_or_default();
        let age = age((now - v["start"].as_f64().unwrap_or(now)).max(0.0) as u64);
        let sums = format!("↓ {} ↑ {}", fmt_size(n("down")), fmt_size(n("up")));
        let parts = [program.to_string(), s("card_name"), exit, rule, s("who"), sums, age];
        let detail = parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ");
        let target = s("target");
        Self {
            card: s("card"),
            id: s("id"),
            udp: v["udp"] == json!(true),
            text: format!("{target} {detail} {process}").to_lowercase(),
            target,
            detail,
            up: n("rate_up"),
            down: n("rate_down"),
            over: false,
        }
    }

    pub fn key(&self) -> String {
        format!("{}-{}", self.card, self.id)
    }

    /// Its traffic now ("" while there is none).
    pub fn rate(&self) -> String {
        if self.up + self.down > 0.0 { format!("↓ {} ↑ {}", rate(self.down), rate(self.up)) } else { String::new() }
    }
}

fn age(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {}s", secs / 60, secs % 60),
        _ => format!("{}h {}m", secs / 3600, secs / 60 % 60),
    }
}

#[derive(Default)]
pub struct Conns {
    all: Vec<Conn>,
    /// the places in `all` of those shown
    shown: Vec<usize>,
    words: Vec<String>,
    /// the core has told
    pub known: bool,
    /// every connection keeps its place (the pointer is on the list: no other one may slip under it)
    held: bool,
}

impl Conns {
    /// Takes in the core's list (the newest first), at Unix time `now`.
    pub fn apply(&mut self, list: &Value, now: f64) {
        self.known = true;
        let new: Vec<Conn> = list.as_array().into_iter().flatten().map(|v| Conn::parse(v, now)).collect();
        if self.held {
            let mut new: Vec<Option<Conn>> = new.into_iter().map(Some).collect();
            let at: HashMap<String, usize> =
                new.iter().enumerate().filter_map(|(i, c)| Some((c.as_ref()?.key(), i))).collect();
            for c in &mut self.all {
                match at.get(&c.key()).and_then(|i| new[*i].take()) {
                    Some(now) => *c = now,
                    None => (c.over, c.up, c.down) = (true, 0.0, 0.0),
                }
            }
            // (those that opened meanwhile, after the others)
            self.all.extend(new.into_iter().flatten());
            // (a pointer left on a busy list: what is over does not pile up for ever)
            if self.all.iter().filter(|c| c.over).count() > MOST_OVER {
                self.all.retain(|c| !c.over);
            }
        } else {
            self.all = new;
        }
        self.pick();
    }

    /// The pointer came to the list or left it. Whether the core's list is wanted at once (what is over goes).
    pub fn hold(&mut self, held: bool) -> bool {
        self.held = held;
        !held
    }

    pub fn search(&mut self, text: &str) {
        self.words = text.to_lowercase().split_whitespace().map(String::from).collect();
        self.pick();
    }

    fn pick(&mut self) {
        let fits = |c: &Conn| self.words.iter().all(|w| c.text.contains(w));
        self.shown = (0..self.all.len()).filter(|i| fits(&self.all[*i])).collect();
    }

    pub fn len(&self) -> usize {
        self.shown.len()
    }

    pub fn at(&self, i: usize) -> Option<&Conn> {
        self.all.get(*self.shown.get(i)?)
    }

    fn open(&self) -> impl Iterator<Item = &Conn> {
        self.shown.iter().map(|i| &self.all[*i]).filter(|c| !c.over)
    }

    pub fn any_open(&self) -> bool {
        self.open().next().is_some()
    }

    /// What closes `one`, or all that are shown.
    pub fn close(&self, one: Option<&Conn>) -> Value {
        let items: Vec<Value> = match one {
            Some(c) => vec![json!([c.card, c.id])],
            None => self.open().map(|c| json!([c.card, c.id])).collect(),
        };
        json!({"cmd": "close_connections", "items": items})
    }

    /// "3 of 12 open · ↓ 1.2 MB/s ↑ 3.0 KB/s"
    pub fn summary(&self) -> String {
        let sum = |f: fn(&Conn) -> f64| fmt_size(self.open().map(f).fold(0.0, |a, b| a + b)).replace(' ', "\u{a0}");
        // (an arrow stays with its figure)
        tr("{n} of {total} open · ↓ {down}/s ↑ {up}/s")
            .replace("↓ ", "↓\u{a0}")
            .replace("↑ ", "↑\u{a0}")
            .replace("{n}", &self.open().count().to_string())
            .replace("{total}", &self.all.iter().filter(|c| !c.over).count().to_string())
            .replace("{down}", &sum(|c| c.down))
            .replace("{up}", &sum(|c| c.up))
    }

    /// Why nothing is shown ("" until the core has told).
    pub fn empty(&self) -> String {
        match (self.known, self.all.is_empty()) {
            (false, _) => String::new(),
            (_, true) => tr("No open connections"),
            _ => tr("Nothing matches the filter"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(id: &str, target: &str) -> Value {
        json!({"card": "a", "id": id, "target": target, "card_name": "Mixed", "exit_name": "Tokyo", "rule": "final",
            "process": "C:\\Apps\\chrome.exe", "who": "127.0.0.1:1", "start": 100.0, "up": 1024, "down": 2048,
            "rate_up": 0, "rate_down": if id == "1" { 1024 } else { 0 }})
    }

    fn targets(c: &Conns) -> Vec<&str> {
        (0..c.len()).map(|i| &*c.at(i).unwrap().target).collect()
    }

    #[test]
    fn the_filter_wants_every_word() {
        let mut c = Conns::default();
        assert_eq!(c.empty(), "");
        assert!(!c.summary().contains('-'), "{}", c.summary());
        c.apply(&json!([conn("1", "example.com:443"), conn("2", "other.net:80")]), 165.0);
        assert_eq!(c.at(0).unwrap().detail, "chrome.exe · Mixed · → Tokyo · 127.0.0.1:1 · ↓ 2.0 KB ↑ 1.0 KB · 1m 5s");
        assert!(!c.at(0).unwrap().rate().is_empty() && c.at(1).unwrap().rate().is_empty());
        c.search("CHROME example");
        assert_eq!(targets(&c), ["example.com:443"]);
        assert_eq!(c.close(None)["items"], json!([["a", "1"]]));
        c.search("chrome nothing");
        assert!(c.len() == 0 && !c.any_open() && !c.empty().is_empty());
    }

    #[test]
    fn nothing_moves_under_the_pointer() {
        let mut c = Conns::default();
        c.apply(&json!([conn("1", "one"), conn("2", "two")]), 100.0);
        c.hold(true);
        c.apply(&json!([conn("3", "three"), conn("2", "two")]), 101.0);
        assert_eq!(targets(&c), ["one", "two", "three"]);
        assert!(c.at(0).unwrap().over);
        // (what is over is not closed again)
        assert_eq!(c.close(None)["items"], json!([["a", "2"], ["a", "3"]]));
        assert!(c.hold(false));
        c.apply(&json!([conn("3", "three"), conn("2", "two")]), 102.0);
        assert_eq!(targets(&c), ["three", "two"]);
    }

    #[test]
    fn what_is_over_does_not_pile_up() {
        let mut c = Conns::default();
        c.hold(true);
        for i in 0..1000 {
            c.apply(&json!([conn(&i.to_string(), "x")]), 100.0);
            assert!(c.len() <= MOST_OVER + 1);
        }
        assert!(!c.at(c.len() - 1).unwrap().over);
    }
}
