//! The connection test's state, pure: the sites and what each answered, from the core's messages (controller.rs
//! `conn_test`: ev "conn_sites", "conn_start", "conn_result", "conn_done"), their order, and each one's bar in the
//! waterfall (when it was asked, and how long each step took).

use std::time::{Duration, Instant};

use proxydock_core::i18n::tr;
use serde_json::Value;

/// The steps of one site's request, in order (each named as the legend shows it).
pub const PHASES: [&str; 5] = ["Proxy", "Connect", "TLS", "Waiting", "Response"];

/// What the list can be sorted by ("Site order": as the core lists them, by region).
pub const ORDERS: [&str; 7] = ["Site order", "Result", "Latency", "Ping", "Jitter", "Connect", "All"];

/// One site's times (ms): when it was asked, from the test's start; then each step's end, from that.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Times {
    pub start: f64,
    /// the ends of `PHASES` (None: not reached)
    pub ends: [Option<f64>; 5],
    /// when the request was sent (the waiting starts there)
    pub sent: Option<f64>,
}

impl Times {
    fn parse(v: &Value) -> Option<Self> {
        let at = |k: &str| v[k].as_f64().filter(|v| *v >= 0.0);
        let ends = ["tcp", "connect", "tls", "first_byte", "total"].map(at);
        Some(Self { start: at("start")?, ends, sent: at("sent") })
    }

    pub fn end(&self) -> f64 {
        self.start + self.ends.iter().flatten().copied().fold(0.0, f64::max)
    }
}

/// A piece of a site's bar: which step (None: where a failed one stopped), and from … to as parts of the whole.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub phase: Option<usize>,
    pub from: f32,
    pub to: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub ok: bool,
    /// "OK · HTTP 200"
    pub text: String,
    /// what that means, and what the site showed
    pub tip: String,
    pub times: Option<Times>,
    pub ping: Option<f64>,
    pub jitter: Option<f64>,
    /// pinged, and every one was lost
    pub ping_lost: bool,
}

impl Answer {
    fn parse(v: &Value) -> Self {
        let p = &v["pings"];
        let (ping, jitter) = (p["median"].as_f64(), p["jitter"].as_f64());
        Self {
            ok: v["result"][3] == Value::Bool(true),
            text: v["result"][0].as_str().unwrap_or("").into(),
            tip: v["tip"].as_str().unwrap_or("").into(),
            times: Times::parse(&v["timing"]),
            ping,
            jitter,
            ping_lost: p.is_object() && ping.is_none(),
        }
    }

    fn end(&self, phase: usize) -> Option<f64> {
        self.times.and_then(|t| t.ends[phase])
    }

    /// to the first byte of the answer, on a new connection
    pub fn latency(&self) -> Option<f64> {
        self.end(3)
    }
    pub fn connect(&self) -> Option<f64> {
        self.end(1)
    }
    pub fn all(&self) -> Option<f64> {
        self.end(4)
    }

    /// Its bar, on a scale whose end is `whole` ms.
    pub fn bar(&self, whole: f64) -> Vec<Piece> {
        let Some(t) = self.times.filter(|_| whole > 0.0) else { return vec![] };
        let at = |ms: f64| ((t.start + ms) / whole).clamp(0.0, 1.0) as f32;
        let mut out = vec![];
        let mut from = 0.0;
        for (i, end) in t.ends.iter().enumerate() {
            let Some(end) = end.filter(|e| *e >= from) else { continue };
            // (a failed one's last step is the one that did not finish)
            let phase = (self.ok || i != 4).then_some(i);
            out.push(Piece { phase, from: at(from), to: at(end) });
            from = end;
        }
        out
    }

    /// The bar in words: "Start +12 ms · Proxy 1.2 ms · Connect 40 ms · … · total 160 ms".
    pub fn steps(&self) -> String {
        let Some(t) = self.times else { return String::new() };
        let mut parts = vec![tr("Start +{ms}").replace("{ms}", &ms(t.start))];
        let mut from = 0.0;
        for (i, end) in t.ends.iter().enumerate() {
            let Some(end) = *end else { continue };
            if self.ok || i != 4 {
                let begin = if i == 3 { t.sent.unwrap_or(from) } else { from };
                parts.push(format!("{} {}", tr(PHASES[i]), ms((end - begin).max(0.0))));
            }
            from = end;
        }
        if let Some(all) = t.ends[4] {
            parts.push(tr("total {ms}").replace("{ms}", &ms(all)));
        }
        // (a line never starts with the dot)
        parts.join("\u{a0}· ")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Site {
    pub region: String,
    pub name: String,
    pub host: String,
    /// one of the user's own
    pub added: bool,
    pub answer: Option<Answer>,
}

/// "41 ms", "3.2 ms" (the figure and its unit stay on one line)
pub fn ms(v: f64) -> String {
    if v < 10.0 { format!("{v:.1}\u{a0}ms") } else { format!("{v:.0}\u{a0}ms") }
}

#[derive(Clone, Debug, Default)]
pub struct ConnTest {
    pub sites: Vec<Site>,
    /// the running cards (id, name), and the one to test through
    pub cards: Vec<(String, String)>,
    pub card: Option<String>,
    /// as `probe::TEST_METHODS` and `speedtest::TEST_PINGS` name them
    pub method: String,
    pub pings: i64,
    pub busy: bool,
    pub order: usize,
    /// answered so far; then, in the second pass, pinged so far
    done: usize,
    pinged: usize,
    /// what the last run came to (empty: none since the list changed)
    outcome: String,
    workers: u64,
    timeout: u64,
    wait: u64,
    ended: Option<Instant>,
}

impl ConnTest {
    pub fn apply(&mut self, v: &Value, now: Instant) {
        match v["ev"].as_str().unwrap_or("") {
            "hello" | "graph" => {
                if let Some(cards) = v["cards"].as_array() {
                    let s = |c: &Value, k: &str| c[k].as_str().unwrap_or("").to_string();
                    let running = cards.iter().filter(|c| c["state"] == "running");
                    self.cards = running.map(|c| (s(c, "id"), s(c, "name"))).collect();
                    self.keep_card();
                }
                if v["conn"].is_object() {
                    self.list(&v["conn"]);
                }
            }
            "card" => self.set_card(&v["card"]),
            "conn_sites" => self.list(&v["conn"]),
            "conn_start" => {
                self.busy = true;
                (self.done, self.pinged) = (0, 0);
                self.outcome.clear();
                self.sites.iter_mut().for_each(|s| s.answer = None);
            }
            "conn_result" => {
                if v["again"] == Value::Bool(true) {
                    self.pinged += 1
                } else {
                    self.done += 1
                }
                let row = v["row"].as_u64().map(|r| r as usize);
                if let Some(s) = row.and_then(|r| self.sites.get_mut(r)) {
                    s.answer = Some(Answer::parse(v));
                }
            }
            "conn_done" => {
                self.busy = false;
                self.outcome = v["summary"].as_str().unwrap_or("").into();
                self.ended = Some(now);
            }
            _ => {}
        }
    }

    fn list(&mut self, v: &Value) {
        let s = |x: &Value| x.as_str().unwrap_or("").to_string();
        self.sites = v["sites"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| Site {
                region: s(&x[0]),
                name: s(&x[1]),
                host: s(&x[2]),
                added: x[3] == Value::Bool(true),
                answer: None,
            })
            .collect();
        self.busy = v["running"] == Value::Bool(true);
        self.method = v["method"].as_str().unwrap_or("auto").into();
        self.pings = v["pings"].as_i64().unwrap_or(5);
        self.workers = v["workers"].as_u64().unwrap_or(6);
        self.timeout = v["timeout"].as_u64().unwrap_or(8);
        self.wait = v["cooldown"].as_u64().unwrap_or(15);
        self.outcome.clear();
    }

    fn set_card(&mut self, card: &Value) {
        let id = card["id"].as_str().unwrap_or("");
        let at = self.cards.iter().position(|c| c.0 == id);
        match (at, card["state"] == "running") {
            (None, true) => self.cards.push((id.into(), card["name"].as_str().unwrap_or("").into())),
            (Some(i), false) => {
                self.cards.remove(i);
            }
            _ => return,
        }
        self.keep_card();
    }

    /// The chosen card stays while it runs; else the first one.
    fn keep_card(&mut self) {
        if !self.cards.iter().any(|c| Some(&c.0) == self.card.as_ref()) {
            self.card = self.cards.first().map(|c| c.0.clone());
        }
    }

    pub fn card_at(&self) -> usize {
        self.cards.iter().position(|c| Some(&c.0) == self.card.as_ref()).unwrap_or(0)
    }

    pub fn answered(&self) -> bool {
        self.sites.iter().any(|s| s.answer.is_some())
    }

    pub fn cooldown(&self, now: Instant) -> u64 {
        let wait = Duration::from_secs(self.wait);
        self.ended.map_or(0, |e| wait.saturating_sub(now.duration_since(e)).as_secs_f64().ceil() as u64)
    }

    /// the button's text and whether it can be pressed
    pub fn button(&self, now: Instant) -> (String, bool) {
        let left = self.cooldown(now);
        if self.busy {
            (tr("Testing…"), false)
        } else if left > 0 {
            (tr("Test again ({cooldown}s)").replace("{cooldown}", &left.to_string()), false)
        } else {
            (tr(if self.ended.is_some() { "Test again" } else { "Start test" }), self.card.is_some())
        }
    }

    /// How far a run is: the sites asked, then the pings of those that answered (each its own bar).
    pub fn progress(&self) -> Option<f32> {
        let part = |n: usize, of: usize| n as f32 / of.max(1) as f32;
        let ok = self.sites.iter().filter(|s| s.answer.as_ref().is_some_and(|a| a.ok)).count();
        self.busy.then(|| if self.pinged > 0 { part(self.pinged, ok) } else { part(self.done, self.sites.len()) })
    }

    /// The line beside the button: how a run goes, what it came to, or what one will do (or why it can't).
    pub fn summary(&self) -> String {
        let count = |text: &str, n: usize, of: usize| {
            tr(text).replace("{len}", &n.to_string()).replace("{len2}", &of.to_string())
        };
        if self.busy {
            let ok = self.sites.iter().filter(|s| s.answer.as_ref().is_some_and(|a| a.ok)).count();
            return if self.pinged > 0 {
                count("Measuring ping… {len} / {len2}", self.pinged, ok)
            } else {
                count("Testing… {len} / {len2}", self.done, self.sites.len())
            };
        }
        if !self.outcome.is_empty() {
            return self.outcome.clone();
        }
        let Some((_, name)) = self.cards.get(self.card_at()) else {
            return tr("No proxy is running");
        };
        tr("Connects to {len} sites over HTTPS through '{name}' ({PROBE_WORKERS} at a time, up to {PROBE_TIMEOUT}s per site).")
            .replace("{name}", name)
            .replace("{len}", &self.sites.len().to_string())
            .replace("{PROBE_WORKERS}", &self.workers.to_string())
            .replace("{PROBE_TIMEOUT}", &self.timeout.to_string())
    }

    /// The waterfall's whole length (ms): the last end there is.
    pub fn whole(&self) -> f64 {
        let times = self.sites.iter().filter_map(|s| s.answer.as_ref()?.times);
        times.map(|t| t.end()).fold(0.0, f64::max)
    }

    /// The sites as shown: under a region's name each in their own order, or in one list by `order` (what is not
    /// known last).
    pub fn groups(&self) -> Vec<(String, Vec<&Site>)> {
        if self.order == 0 {
            let mut out: Vec<(String, Vec<&Site>)> = vec![];
            for s in &self.sites {
                match out.iter_mut().find(|g| g.0 == s.region) {
                    Some(g) => g.1.push(s),
                    None => out.push((s.region.clone(), vec![s])),
                }
            }
            return out;
        }
        let key = |s: &Site| -> f64 {
            let Some(a) = &s.answer else { return f64::INFINITY };
            let v = match self.order {
                // answered, then failed, then not asked
                1 => return if a.ok { 0.0 } else { 1.0 },
                2 => a.latency(),
                3 => a.ping,
                4 => a.jitter,
                5 => a.connect(),
                _ => a.all(),
            };
            // (a failed one's time says when it gave up, not how fast it is)
            v.filter(|_| a.ok).unwrap_or(f64::MAX)
        };
        let mut all: Vec<&Site> = self.sites.iter().collect();
        all.sort_by(|a, b| key(a).total_cmp(&key(b)));
        vec![(String::new(), all)]
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn test() -> ConnTest {
        let mut t = ConnTest::default();
        t.apply(
            &json!({"ev": "hello",
                "cards": [{"id": "a", "name": "Mixed", "state": "running"}, {"id": "b", "name": "LAN", "state": "stopped"}],
                "conn": {"sites": [["Global", "One", "one.com", false], ["Korea", "Two", "two.kr", false],
                    ["Global", "Three", "three.com", true]], "running": false, "workers": 6, "cooldown": 15,
                    "timeout": 8, "method": "GET", "pings": 3}}),
            Instant::now(),
        );
        t
    }

    fn result(row: usize, ok: bool, start: f64, total: f64) -> Value {
        json!({"ev": "conn_result", "row": row, "result": ["x", "", "", ok], "tip": "t", "again": false, "pings": null,
            "timing": {"start": start, "tcp": 1.0, "connect": 11.0, "tls": if ok { json!(21.0) } else { json!(null) },
                "sent": 22.0, "first_byte": if ok { json!(41.0) } else { json!(null) }, "total": total}})
    }

    #[test]
    fn the_sites_go_under_their_regions() {
        let t = test();
        let g: Vec<_> = t.groups().into_iter().map(|(r, s)| (r, s.len())).collect();
        assert_eq!(g, [("Global".to_string(), 2), ("Korea".to_string(), 1)]);
        assert_eq!((t.method.as_str(), t.pings, t.card.as_deref()), ("GET", 3, Some("a")));
    }

    #[test]
    fn a_run_from_start_to_its_wait() {
        let (mut t, t0) = (test(), Instant::now());
        assert!(t.button(t0).1 && t.progress().is_none());
        t.apply(&json!({"ev": "conn_start", "name": "Mixed", "total": 3}), t0);
        t.apply(&result(1, true, 0.0, 50.0), t0);
        assert_eq!(t.progress(), Some(1.0 / 3.0));
        assert!(!t.button(t0).1);
        t.apply(&result(0, false, 10.0, 90.0), t0);
        assert_eq!(t.whole(), 100.0);
        // the pings come with the result once more
        let mut again = result(1, true, 0.0, 50.0);
        (again["again"], again["pings"]) = (json!(true), json!({"median": 30.0, "jitter": 2.0}));
        t.apply(&again, t0);
        assert_eq!((t.progress(), t.sites[1].answer.as_ref().unwrap().ping), (Some(1.0), Some(30.0)));
        t.apply(&json!({"ev": "conn_done", "error": "", "summary": "done"}), t0);
        assert_eq!((t.summary().as_str(), t.cooldown(t0)), ("done", 15));
        assert!(t.button(t0 + Duration::from_secs(16)).1);
    }

    #[test]
    fn sorted_the_unknown_and_the_failed_go_last() {
        let (mut t, t0) = (test(), Instant::now());
        t.apply(&result(2, true, 0.0, 80.0), t0);
        t.apply(&result(1, false, 0.0, 5.0), t0);
        t.order = 6;
        let names: Vec<_> = t.groups()[0].1.iter().map(|s| s.name.clone()).collect();
        assert_eq!(names, ["Three", "Two", "One"]);
    }

    #[test]
    fn the_bar_is_its_steps_end_to_end() {
        let ok = Answer::parse(&result(0, true, 100.0, 100.0));
        let bar = ok.bar(200.0);
        assert_eq!(bar.len(), 5);
        assert_eq!((bar[0].from, bar[4].to), (0.5, 1.0));
        assert!(bar.windows(2).all(|w| w[0].to == w[1].from));
        // (it stopped after connecting)
        let failed = Answer::parse(&result(0, false, 0.0, 100.0));
        let phases: Vec<_> = failed.bar(100.0).iter().map(|p| p.phase).collect();
        assert_eq!(phases, [Some(0), Some(1), None]);
        assert!(Answer::default().bar(100.0).is_empty());
    }

    #[test]
    fn the_chosen_card_stays_while_it_runs() {
        let mut t = test();
        let now = Instant::now();
        t.apply(&json!({"ev": "card", "card": {"id": "b", "name": "LAN", "state": "running"}}), now);
        assert_eq!(t.card.as_deref(), Some("a"));
        t.apply(&json!({"ev": "card", "card": {"id": "a", "name": "Mixed", "state": "stopped"}}), now);
        assert_eq!(t.card.as_deref(), Some("b"));
        t.apply(&json!({"ev": "graph", "cards": []}), now);
        assert!(t.card.is_none() && !t.button(now).1);
    }
}
