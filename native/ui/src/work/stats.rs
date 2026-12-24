//! What the statistics page shows, pure: the live minute kept here a second at a time, the ranges past it as the
//! core counts them (controller.rs: ev "hello", "graph", "card", "stats", "usage_series").

use std::collections::{HashMap, HashSet, VecDeque};

use routedock_core::{i18n::tr, log::fmt_size};
use serde_json::{Value, json};

/// seconds in the live graph
const POINTS: usize = 60;
/// what the graph splits the traffic by, and the time it covers
pub const MODES: [&str; 3] = ["Combined", "Per proxy", "Per exit"];
pub const RANGES: [&str; 4] = ["Live", "Hour", "Day", "Month"];
/// how often the live graph moves on (seconds; 0: it does not, and what comes meanwhile is not kept)
pub const SPEEDS: [(&str, u32); 4] =
    [("Every second", 1), ("Every 2 seconds", 2), ("Every 5 seconds", 5), ("Paused", 0)];
/// lines for cards and blocks without a colour of their own
const OWN: [u32; 10] =
    [0x4f8ef7, 0xe8912d, 0x57ab5a, 0xb76de0, 0xe5534b, 0x39c5bb, 0xd9b92f, 0xe26ba5, 0x7c6cf2, 0x9aa0a6];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tint {
    Down,
    Up,
    /// 0xRRGGBB
    Own(u32),
}

/// One line of the graph, in bytes a second, the oldest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub name: String,
    pub tint: Tint,
    pub values: Vec<f64>,
}

/// A card or an exit block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Source {
    pub id: String,
    pub name: String,
    color: Option<u32>,
}

/// A figure over the graph.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub title: String,
    pub value: String,
    pub more: String,
}

#[derive(Default)]
pub struct Stats {
    /// card ("" = all) → [up, down] each second; exit block → both together
    cards: HashMap<String, VecDeque<[f64; 2]>>,
    exits: HashMap<String, VecDeque<f64>>,
    pub sources: Vec<Source>,
    exit_sources: Vec<Source>,
    running: HashSet<String>,
    /// the counters and this second's rates as last told
    totals: Value,
    point: Value,
    /// the last answer about a time past the live minute
    usage: Value,
    /// the card shown ("" = all), and the places in MODES and RANGES
    pub key: String,
    pub mode: usize,
    pub range: usize,
    /// the place in SPEEDS, and the seconds since the live graph last moved
    pub speed: usize,
    ticks: u32,
    /// the graph as last drawn, and why there is none
    pub lines: Vec<Line>,
    pub empty: String,
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

pub(super) fn pair(v: &Value) -> [f64; 2] {
    [num(&v[0]), num(&v[1])]
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

pub(super) fn push<T: Default + Clone>(h: &mut VecDeque<T>, v: T) {
    if h.is_empty() {
        h.resize(POINTS, T::default());
    }
    h.push_back(v);
    while h.len() > POINTS {
        h.pop_front();
    }
}

impl Stats {
    /// Takes in what `v` says.
    pub fn apply(&mut self, v: &Value) {
        match v["ev"].as_str().unwrap_or("") {
            ev @ ("hello" | "graph") => {
                if ev == "hello" {
                    self.history(&v["history"]);
                    self.totals = v["stats"].clone();
                }
                self.names(&v["stat_meta"]);
                if let Some(cards) = v["cards"].as_array() {
                    self.running.clear();
                    cards.iter().for_each(|c| self.card(c));
                }
                self.draw();
            }
            "card" => self.card(&v["card"]),
            "stats" => self.second(v),
            "usage_series" => {
                self.usage = v.clone();
                if self.range > 0 {
                    self.draw();
                }
            }
            _ => {}
        }
    }

    fn card(&mut self, c: &Value) {
        let id = c["id"].as_str().unwrap_or("").to_string();
        if c["state"] == "running" {
            self.running.insert(id);
        } else {
            self.running.remove(&id);
        }
    }

    fn names(&mut self, v: &Value) {
        if !v.is_object() {
            return;
        }
        let read = |v: &Value| -> Vec<Source> {
            let s = |v: &Value| v.as_str().unwrap_or("").to_string();
            let color = |v: &Value| u32::from_str_radix(v.as_str()?.strip_prefix('#')?, 16).ok();
            list(v).map(|x| Source { id: s(&x[0]), name: s(&x[1]), color: color(&x[2]) }).collect()
        };
        (self.sources, self.exit_sources) = (read(&v["cards"]), read(&v["exits"]));
        if !self.sources.iter().any(|s| s.id == self.key) {
            self.key.clear();
        }
    }

    /// the minute the core kept
    fn history(&mut self, v: &Value) {
        let of = |k: &str| v[k].as_object().into_iter().flatten().map(|(id, h)| (id.clone(), h.clone()));
        self.cards = of("cards").map(|(id, h)| (id, list(&h).map(pair).collect())).collect();
        self.exits = of("exits").map(|(id, h)| (id, list(&h).map(num).collect())).collect();
        self.names(&v["meta"]);
    }

    fn second(&mut self, v: &Value) {
        self.totals = v["stats"].clone();
        if v["point"].is_null() {
            return;
        }
        self.point = v["point"].clone();
        let every = SPEEDS[self.speed].1;
        if every == 0 {
            return;
        }
        let of = |k: &str| v["point"][k].as_object().cloned().unwrap_or_default();
        let cards = of("cards");
        self.cards.retain(|id, _| cards.contains_key(id));
        for (id, r) in &cards {
            push(self.cards.entry(id.clone()).or_default(), pair(r));
        }
        let exits = of("exits");
        for id in exits.keys() {
            self.exits.entry(id.clone()).or_default();
        }
        for (id, h) in &mut self.exits {
            push(h, exits.get(id).map_or(0.0, num));
        }
        self.ticks += 1;
        if self.range == 0 && self.ticks >= every {
            self.draw();
        }
    }

    pub fn choose(&mut self, key: &str, mode: usize, range: usize) {
        (self.key, self.mode, self.range) = (key.into(), mode, range);
        self.draw();
    }

    pub fn set_speed(&mut self, speed: usize) {
        self.speed = speed;
        self.draw();
    }

    /// The live minute starts over.
    pub fn clear(&mut self) {
        self.cards.clear();
        self.exits.clear();
        self.draw();
    }

    /// What to ask the core for: the time shown (the days' and months' sums come with each answer).
    pub fn question(&self) -> Value {
        let range = ["hour", "hour", "day", "month"][self.range];
        json!({"cmd": "usage_series", "range": range, "mode": self.mode, "key": self.key})
    }

    /// The last answer is for the card shown.
    fn mine(&self) -> bool {
        self.usage["key"].as_str() == Some(&self.key)
    }

    fn draw(&mut self) {
        self.ticks = 0;
        self.lines = if self.mode == 0 { self.combined() } else { self.split() };
        let quiet = match (self.range, self.mode) {
            (0, 1) => "No proxy is running",
            (0, _) => "No traffic in the last minute",
            _ => "No traffic in this time",
        };
        // (while an answer is on its way, nothing is said yet)
        let known = self.range == 0 || self.answered();
        self.empty = if self.lines.is_empty() && known { tr(quiet) } else { String::new() };
    }

    /// The core has told of what is shown past the live minute.
    fn answered(&self) -> bool {
        let q = self.question();
        self.mine() && self.usage["mode"] == q["mode"] && self.usage["range"] == q["range"]
    }

    /// the core's bytes in each minute, hour or day → a second
    fn stored(&self, v: &Value) -> Vec<f64> {
        let secs = [1.0, 60.0, 3600.0, 86400.0][self.range];
        list(v).map(|b| num(b) / secs).collect()
    }

    fn combined(&self) -> Vec<Line> {
        let (down, up) = if self.range > 0 {
            if !self.answered() {
                return Vec::new();
            }
            (self.stored(&self.usage["down"]), self.stored(&self.usage["up"]))
        } else {
            let h = self.cards.get(&self.key);
            let of = |i: usize| h.map_or(vec![0.0; POINTS], |h| h.iter().map(|x| x[i]).collect());
            (of(1), of(0))
        };
        vec![
            Line { name: tr("Download"), tint: Tint::Down, values: down },
            Line { name: tr("Upload"), tint: Tint::Up, values: up },
        ]
    }

    /// a line for each card or exit, but for those with nothing to show
    fn split(&self) -> Vec<Line> {
        let sources = if self.mode == 1 { &self.sources } else { &self.exit_sources };
        let mut own = own_colors(sources.iter().filter_map(|s| s.color).collect());
        let line = |s: &Source| {
            let (values, keep) = if self.range > 0 {
                let row = list(&self.usage["series"]).find(|r| r[0] == s.id.as_str() && self.answered())?;
                (self.stored(&row[1]), false)
            } else if self.mode == 1 {
                let h = self.cards.get(&s.id)?;
                (h.iter().map(|x| x[0] + x[1]).collect(), self.running.contains(&s.id))
            } else {
                (self.exits.get(&s.id)?.iter().copied().collect(), false)
            };
            if !keep && values.iter().all(|v| *v == 0.0) {
                return None;
            }
            let tint = Tint::Own(s.color.unwrap_or_else(|| own.next().expect("endless")));
            Some(Line { name: s.name.clone(), tint, values })
        };
        sources.iter().filter_map(line).collect()
    }

    pub fn title(&self) -> String {
        let title = tr([
            "Throughput (last 60 s)",
            "Average throughput (last hour, a minute each)",
            "Average throughput (last 24 hours, an hour each)",
            "Average throughput (last 30 days, a day each)",
        ][self.range]);
        if self.range == 0 && SPEEDS[self.speed].1 == 0 { format!("{title} · {}", tr("Paused")) } else { title }
    }

    pub fn points(&self) -> usize {
        self.lines.iter().map(|l| l.values.len()).max().unwrap_or(0)
    }

    pub fn peak(&self) -> f64 {
        self.lines.iter().flat_map(|l| l.values.iter().copied()).fold(0.0, f64::max)
    }

    /// How long ago point `i` was.
    pub fn ago(&self, i: usize) -> String {
        ago(self.points().saturating_sub(i + 1), self.range)
    }

    /// The times named under the graph.
    pub fn times(&self) -> Vec<(f32, String)> {
        times(self.points(), self.range)
    }

    pub fn tiles(&self) -> Vec<Tile> {
        let c = &self.totals[self.key.as_str()];
        let n = |k: &str| thousands(c[k].as_u64().unwrap_or(0));
        let [up, down] = pair(&self.point["cards"][self.key.as_str()]);
        let tile = |title: &str, value: String, more: String| Tile { title: tr(title), value, more };
        let total = |k: &str| tr("total {fmt_size}").replace("{fmt_size}", &unbroken(fmt_size(num(&c[k]))));
        vec![
            tile("Download", rate(down), total("down")),
            tile("Upload", rate(up), total("up")),
            tile("Active TCP connections", n("tcp"), String::new()),
            tile("Active UDP sessions", n("udp"), String::new()),
            tile("Total connections", n("total"), String::new()),
            tile("Blocked / failed", unbroken(format!("{} / {}", n("blocked"), n("failed"))), String::new()),
        ]
    }

    /// Today's and this month's traffic of the card shown (title, [down, up]); none until the core told.
    pub fn sums(&self) -> Vec<(String, [String; 2])> {
        let sum = |title: &str, k: &str| {
            let [up, down] = pair(&self.usage[k]);
            (tr(title), [down, up].map(|b| unbroken(fmt_size(b))))
        };
        if self.mine() { vec![sum("Today", "today"), sum("This month", "month")] } else { Vec::new() }
    }

    /// The graph as a table for another program (tabs, a line a point, the oldest first; bytes a second).
    pub fn table(&self) -> String {
        let n = self.points();
        let first = if self.range == 0 { "Seconds ago" } else { RANGES[self.range] };
        let mut out = tr(first);
        for l in &self.lines {
            out += &format!("\t{} (B/s)", l.name);
        }
        for i in 0..n {
            out += &if self.range == 0 { format!("\n{}", n - 1 - i) } else { format!("\n{}", self.ago(i)) };
            for l in &self.lines {
                // (a shorter line has the latest ones)
                let v = (i + l.values.len()).checked_sub(n).and_then(|j| l.values.get(j));
                out += &v.map_or("\t".into(), |v| format!("\t{v:.0}"));
            }
        }
        out
    }
}

/// The colours of OWN to give out, over and over: without those that look like one the user gave (`taken`).
fn own_colors(taken: Vec<u32>) -> impl Iterator<Item = u32> {
    let near = |a: u32, b: u32| {
        let d = (hue(a) - hue(b)).rem_euclid(360.0);
        d.min(360.0 - d) < 25.0
    };
    let free: Vec<u32> = OWN.into_iter().filter(|o| !taken.iter().any(|t| near(*o, *t))).collect();
    if free.is_empty() { OWN.to_vec() } else { free }.into_iter().cycle()
}

/// The hue of 0xRRGGBB in degrees.
fn hue(rgb: u32) -> f32 {
    let [_, r, g, b] = rgb.to_be_bytes().map(f32::from);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let d = (most - least).max(1.0);
    60.0 * if most == r {
        (g - b) / d
    } else if most == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    }
}

/// (a figure and its unit stay on one line)
fn unbroken(s: String) -> String {
    s.replace(' ', "\u{a0}")
}

pub fn rate(b: f64) -> String {
    unbroken(format!("{}/s", fmt_size(b)))
}

/// A rate at a grid line ("250 KB/s", not "250.0 KB/s").
pub fn axis(b: f64) -> String {
    unbroken(format!("{}/s", fmt_size(b).replace(".0 ", " ")))
}

/// `n` points of `range` (`RANGES`) ago.
pub fn ago(n: usize, range: usize) -> String {
    match n {
        0 => tr("now"),
        n => tr(["{n} s ago", "{n} min ago", "{n} h ago", "{n} days ago"][range]).replace("{n}", &n.to_string()),
    }
}

/// The times named under a graph of `points`, back from now by a round step: how far along (0 to 1), and when.
pub fn times(points: usize, range: usize) -> Vec<(f32, String)> {
    let Some(last) = points.checked_sub(1).filter(|n| *n > 0) else { return vec![] };
    let step = [1, 2, 5, 10, 15, 30].into_iter().find(|s| last / s <= 4).unwrap_or(60);
    let ages = (0..=last / step).rev().map(|i| i * step);
    ages.map(|age| ((last - age) as f32 / last as f32, ago(age, range))).collect()
}

/// A round top for the graph over `peak` (at least 1 KB/s), so its four parts are round too.
pub fn top(peak: f64) -> f64 {
    let (peak, mut unit) = (peak.max(1024.0), 1.0);
    while peak / unit >= 1024.0 && unit < 1024f64.powi(4) {
        unit *= 1024.0;
    }
    let step = peak / unit / 4.0;
    let mag = 10f64.powf(step.log10().floor());
    let m = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().find(|m| m * mag >= step * (1.0 - 1e-9)).unwrap_or(10.0);
    4.0 * m * mag * unit
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told() -> Stats {
        let mut s = Stats::default();
        s.apply(&json!({"ev": "hello",
            "history": {"cards": {"": [[1, 2], [3, 4]], "a": [[1, 2], [3, 4]], "b": [[0, 0], [0, 0]]},
                "exits": {"x": [0, 9], "y": [0, 0]},
                "meta": {"cards": [["a", "Mixed", "#112233"], ["b", "Lan", ""]], "exits": [["x", "Tokyo", ""], ["y", "Direct", ""]]}},
            "stats": {"": {"up": 10, "down": 2048, "tcp": 3, "udp": 1, "total": 1234567, "failed": 2, "blocked": 5}},
            "cards": [{"id": "a", "state": "running"}, {"id": "b", "state": "stopped"}]}));
        s
    }

    #[test]
    fn the_live_minute_moves_on() {
        let mut s = told();
        assert_eq!(s.lines[0].values, [2.0, 4.0]);
        let second = |u: u32, d: u32| {
            json!({"ev": "stats", "stats": {"": {"total": 7}},
            "point": {"cards": {"": [u, d], "a": [u, d]}, "exits": {"y": u + d}}})
        };
        s.apply(&second(5, 6));
        assert_eq!((&s.lines[0].values[..], &s.lines[1].values[..]), (&[2.0, 4.0, 6.0][..], &[1.0, 3.0, 5.0][..]));
        assert_eq!(s.tiles()[0].value, rate(6.0));
        // paused: the figures go on, the graph does not
        s.set_speed(3);
        s.apply(&second(7, 8));
        assert_eq!((s.lines[0].values.len(), s.tiles()[0].value.clone()), (3, rate(8.0)));
        // every other second
        s.set_speed(1);
        s.apply(&second(7, 8));
        assert_eq!(s.lines[0].values.len(), 3);
        s.apply(&second(7, 8));
        assert_eq!(s.lines[0].values.len(), 5);
        s.choose("", 2, 0);
        assert_eq!(s.lines.len(), 2, "an exit that went quiet stays until its minute is over");
        s.choose("", 0, 0);
        for _ in 0..70 {
            s.apply(&second(1, 1));
        }
        assert_eq!(s.points(), 60);
        s.choose("", 2, 0);
        assert_eq!(s.lines.len(), 1);
    }

    #[test]
    fn a_line_each_for_what_runs_or_had_traffic() {
        let mut s = told();
        s.choose("", 1, 0);
        assert_eq!(s.lines, [Line { name: "Mixed".into(), tint: Tint::Own(0x112233), values: vec![3.0, 7.0] }]);
        s.choose("", 2, 0);
        assert_eq!((s.lines.len(), s.lines[0].tint), (1, Tint::Own(OWN[0])));
        s.clear();
        assert!(s.lines.is_empty() && !s.empty.is_empty());
    }

    #[test]
    fn a_longer_time_waits_for_its_own_answer() {
        let mut s = told();
        s.choose("a", 0, 2);
        assert_eq!(s.question(), json!({"cmd": "usage_series", "range": "day", "mode": 0, "key": "a"}));
        assert!(s.lines.is_empty() && s.empty.is_empty() && s.sums().is_empty());
        let mut answer = json!({"ev": "usage_series", "range": "hour", "mode": 0, "key": "a",
            "up": [3600, 0], "down": [7200, 3600], "today": [1, 2], "month": [3, 4]});
        s.apply(&answer);
        assert!(s.lines.is_empty(), "that was for another time");
        answer["range"] = json!("day");
        s.apply(&answer);
        assert_eq!((s.lines[0].values.clone(), s.sums().len()), (vec![2.0, 1.0], 2));
        assert_eq!(s.table().lines().count(), 3);
        // the card is gone: all of them again
        s.apply(&json!({"ev": "graph", "stat_meta": {"cards": [], "exits": []}}));
        assert_eq!(s.key, "");
    }

    #[test]
    fn a_given_colour_is_not_given_out_again() {
        let green = 0x4caf50;
        let own: Vec<u32> = own_colors(vec![green]).take(3).collect();
        assert_eq!(own, [OWN[0], OWN[1], OWN[3]]);
    }

    #[test]
    fn figures() {
        // (the language is the whole process's, and other tests set it too: always to this one)
        routedock_core::i18n::apply(&json!({"language": "ko"}));
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(top(0.0), 1024.0);
        assert_eq!(top(3.1 * 1024.0 * 1024.0), 4.0 * 1024.0 * 1024.0);
        assert_eq!(
            told().table(),
            format!("{}\t{} (B/s)\t{} (B/s)\n1\t2\t1\n0\t4\t3", tr("Seconds ago"), tr("Download"), tr("Upload"))
        );
    }
}
