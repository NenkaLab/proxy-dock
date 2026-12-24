//! The speed test as the core runs it (controller.rs `test_speed`): its choices ("speed_info"), a run's events
//! ("speed_start", "speed_progress", "speed_result") kept as the page shows them, and the charts' geometry. Pure:
//! no GPUI here, so it is tested on its own.

use std::time::{Duration, Instant};

use routedock_core::{i18n::tr, log::fmt_size};
use serde_json::{Value, json};

/// a new run waits this long after the last one
pub const COOLDOWN: Duration = Duration::from_secs(10);
/// the size's units: KB, MB, GB
pub const UNITS: [(&str, u64); 3] = [("KB", 1 << 10), ("MB", 1 << 20), ("GB", 1 << 30)];
/// the connections it can use at once
pub const STREAMS_SHOWN: [usize; 3] = [1, 4, 8];
/// the runs kept in the table
const HISTORY: usize = 20;

/// A speed test server the core offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub id: String,
    pub group: String,
    pub name: String,
    /// it takes uploads too (otherwise the upload goes to another one)
    pub upload: bool,
    /// one the user added (it can be removed)
    pub custom: bool,
}

/// One measurement of a direction: when (s from its start), how much went, how fast, the ping under load.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub secs: f64,
    pub bytes: u64,
    pub mbps: f64,
    pub ping: Option<f64>,
    /// how much the last pings differ from one to the next
    pub jitter: Option<f64>,
}

/// Where a run is: finding a server, measuring the ping, downloading, uploading, done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Ready,
    Server,
    Ping,
    Down,
    Up,
    Done,
}

impl Stage {
    /// the steps shown over the result, and how far a run is along them
    pub const STEPS: [&str; 4] = ["Finding the nearest server", "Ping", "Download", "Upload"];

    pub fn step(self) -> usize {
        match self {
            Stage::Ready | Stage::Server => 0,
            Stage::Ping => 1,
            Stage::Down => 2,
            Stage::Up => 3,
            Stage::Done => 4,
        }
    }
}

/// A result card: ping, download, upload (or the failure).
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub title: String,
    pub value: String,
    pub unit: String,
    pub lines: Vec<String>,
    pub failed: bool,
}

/// A finished run in this session's table.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub target: String,
    pub server: String,
    pub ping: String,
    pub down: String,
    pub up: String,
}

/// The page's figure: the big number, its unit and the line under it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    pub value: String,
    pub unit: String,
    pub sub: String,
}

#[derive(Clone, Debug, Default)]
pub struct SpeedTest {
    pub servers: Vec<Server>,
    /// the chosen server's id ("auto": the nearest)
    pub server: String,
    pub bytes: u64,
    pub streams: usize,
    /// what it measures through: the running cards ("card:<id>", name), then the exits ("exit:<id>", name)
    pub running: Vec<(String, String)>,
    pub exits: Vec<(String, String)>,
    /// the chosen one (kept while it is still there)
    pub target: Option<String>,
    pub busy: bool,
    pub stage: Stage,
    /// what is being tested or which server, while it runs
    pub heading: String,
    pub now: Now,
    pub down: Vec<Point>,
    pub up: Vec<Point>,
    /// why the upload chart is empty
    pub up_empty: String,
    pub cards: Vec<Card>,
    /// the latency's parts: proxy, connect, TLS, waiting (ms), and the line saying so
    pub phases: Vec<f32>,
    pub phases_text: String,
    pub server_text: String,
    pub history: Vec<Run>,
    /// when the last run ended (for the cool-down)
    pub ended: Option<Instant>,
    /// the last result as text (to copy)
    pub text: String,
}

/// What an event asks of the page besides drawing it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// come to the speed test (this window started it from a block's menu)
    Open,
}

/// "5.20" + "Mbps", "1.20" + "Gbps"
pub fn mbps_parts(m: f64) -> (String, String) {
    if m >= 1000.0 {
        (format!("{:.2}", m / 1000.0), "Gbps".into())
    } else if m >= 100.0 {
        (format!("{m:.0}"), "Mbps".into())
    } else if m >= 10.0 {
        (format!("{m:.1}"), "Mbps".into())
    } else {
        (format!("{m:.2}"), "Mbps".into())
    }
}

pub fn mbps(m: f64) -> String {
    let (v, u) = mbps_parts(m);
    format!("{v} {u}")
}

pub fn ms(v: f64) -> String {
    if v < 10.0 { format!("{v:.1} ms") } else { format!("{v:.0} ms") }
}

/// a size as typed in the size box: its number and unit index (`UNITS`)
pub fn size_parts(bytes: u64) -> (String, usize) {
    if bytes >= 1 << 30 && bytes.is_multiple_of(1 << 30) {
        ((bytes >> 30).to_string(), 2)
    } else if bytes >= 1 << 20 && bytes.is_multiple_of(1 << 20) {
        ((bytes >> 20).to_string(), 1)
    } else if bytes >= 1 << 20 {
        (format!("{}", (bytes as f64 / (1u64 << 20) as f64 * 100.0).round() / 100.0), 1)
    } else {
        ((bytes as f64 / 1024.0).round().to_string(), 0)
    }
}

/// the size typed (`text` in unit `unit`) in bytes, within what the core takes; None if it is not a number
pub fn size_bytes(text: &str, unit: usize) -> Option<u64> {
    use routedock_core::speedtest::{MAX_BYTES, MIN_BYTES};
    let v = text.trim().replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0)?;
    let k = UNITS.get(unit).map_or(1 << 20, |u| u.1) as f64;
    Some(((v * k).round() as i64).clamp(MIN_BYTES, MAX_BYTES) as u64)
}

fn ping_line(p: &Value) -> Option<(f64, String)> {
    let med = p["median"].as_f64()?;
    let line = tr("lowest {min} · jitter {jitter} · lost {lost}/{sent}")
        .replace("{min}", &ms(p["min"].as_f64().unwrap_or(med)))
        .replace("{jitter}", &ms(p["jitter"].as_f64().unwrap_or(0.0)))
        .replace("{lost}", &p["lost"].as_u64().unwrap_or(0).to_string())
        .replace("{sent}", &p["sent"].as_u64().unwrap_or(0).to_string());
    Some((med, line))
}

impl SpeedTest {
    /// The core's news about the speed test (ev "speed_info", "speed_open", "speed_start", "speed_progress",
    /// "speed_result"); `now` for the cool-down.
    pub fn apply(&mut self, v: &Value, now: Instant) -> Option<Ask> {
        match v["ev"].as_str().unwrap_or("") {
            "speed_info" => self.info(&v["speed"]),
            "speed_open" => return Some(Ask::Open),
            "speed_start" => {
                // (started from a block's menu: that exit is the one chosen)
                if let Some(t) = v["target"].as_str().filter(|t| self.targets().iter().any(|e| e.0 == *t)) {
                    self.target = Some(t.to_string());
                }
                self.busy = true;
                self.stage = Stage::Server;
                self.down.clear();
                self.up.clear();
                self.cards.clear();
                self.phases.clear();
                self.server_text.clear();
                self.text.clear();
                self.up_empty = tr("After the download");
                self.now = Now { value: "…".into(), ..Now::default() };
                self.heading = tr("Testing '{name}'…").replace("{name}", v["name"].as_str().unwrap_or(""));
            }
            "speed_progress" => self.progress(v),
            "speed_result" => {
                self.busy = false;
                self.stage = Stage::Done;
                self.ended = Some(now);
                self.result(v);
            }
            _ => {}
        }
        None
    }

    fn info(&mut self, v: &Value) {
        let s = |x: &Value, k: &str| x[k].as_str().unwrap_or("").to_string();
        self.servers = v["servers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| Server {
                id: s(x, "id"),
                group: s(x, "group"),
                name: s(x, "name"),
                upload: x["upload"] == true,
                custom: x["custom"] == true,
            })
            .collect();
        self.server = v["server"].as_str().unwrap_or("auto").to_string();
        self.bytes = v["bytes"].as_u64().unwrap_or(20 << 20);
        self.streams = v["streams"].as_u64().unwrap_or(4) as usize;
        self.exits = v["exits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| (format!("exit:{}", e[0].as_str().unwrap_or("")), e[1].as_str().unwrap_or("").to_string()))
            .collect();
        self.keep_target();
        // (a run another window started)
        if !v["busy"].is_null() && !self.busy {
            self.busy = true;
        }
    }

    /// The running cards, from the canvas message (its blocks with a card, running).
    pub fn set_running(&mut self, canvas: &Value) {
        self.running = canvas["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|n| n["state"] == "running" && !n["card"].as_str().unwrap_or("").is_empty())
            .map(|n| (format!("card:{}", n["card"].as_str().unwrap_or("")), n["title"].as_str().unwrap_or("").into()))
            .collect();
        self.keep_target();
    }

    /// One card's news (ev "card"): it can be measured through while it runs.
    pub fn set_card(&mut self, card: &Value) {
        let target = format!("card:{}", card["id"].as_str().unwrap_or(""));
        let at = self.running.iter().position(|(t, _)| *t == target);
        match (at, card["state"] == "running") {
            (None, true) => self.running.push((target, card["name"].as_str().unwrap_or("").into())),
            (Some(i), false) => {
                self.running.remove(i);
            }
            _ => return,
        }
        self.keep_target();
    }

    /// What it can measure through, as the menu names them: the running cards, then the exits.
    pub fn targets(&self) -> Vec<(String, String)> {
        let cards = self.running.iter().map(|(t, n)| (t.clone(), format!("{} · {n}", tr("Card"))));
        let exits = self.exits.iter().map(|(t, n)| (t.clone(), format!("{} · {n}", tr("Exit"))));
        cards.chain(exits).collect()
    }

    /// the chosen one's name in the menu
    pub fn target_name(&self) -> Option<String> {
        let t = self.target.as_ref()?;
        self.targets().into_iter().find(|x| &x.0 == t).map(|x| x.1)
    }

    /// the chosen one while it is still there, else the first
    fn keep_target(&mut self) {
        let all = self.targets();
        if !self.target.as_ref().is_some_and(|t| all.iter().any(|x| &x.0 == t)) {
            self.target = all.first().map(|x| x.0.clone());
        }
    }

    /// The chosen server is one the user added (it can be removed).
    pub fn custom_chosen(&self) -> bool {
        self.servers.iter().any(|s| s.id == self.server && s.custom)
    }

    fn progress(&mut self, v: &Value) {
        let stage = v["stage"].as_str().unwrap_or("");
        self.stage = match stage {
            "server" => Stage::Server,
            "idle" => Stage::Ping,
            "down" => Stage::Down,
            _ => Stage::Up,
        };
        if let Some(server) = v["server"].as_str().filter(|s| !s.is_empty()) {
            self.heading = tr("Server: {server}").replace("{server}", server);
        }
        let ping = v["ping"].as_f64();
        match stage {
            "server" => self.now = Now { value: "…".into(), ..Now::default() },
            "idle" => {
                if let Some(p) = ping {
                    self.now = Now { value: format!("{p:.0}"), unit: "ms".into(), sub: tr("Ping") };
                }
            }
            _ => {
                let secs = v["secs"].as_f64().unwrap_or(0.0);
                if secs <= 0.0 {
                    self.now = Now { value: "…".into(), ..Now::default() };
                    return;
                }
                let m = v["mbps"].as_f64().unwrap_or(0.0);
                let bytes = v["bytes"].as_u64().unwrap_or(0);
                let point = Point { secs, bytes, mbps: m, ping, jitter: v["jitter"].as_f64() };
                if stage == "down" {
                    self.down.push(point);
                } else {
                    self.up.push(point);
                    self.up_empty.clear();
                }
                let (value, unit) = mbps_parts(m);
                let mut sub = fmt_size(bytes as f64);
                if let Some(p) = ping {
                    sub += " · ";
                    sub += &tr("ping under load {ms}").replace("{ms}", &ms(p));
                }
                self.now = Now { value, unit, sub };
            }
        }
    }

    fn result(&mut self, v: &Value) {
        // (no name sent: the card's or exit's as listed, else the target itself)
        let target = v["target"].as_str().unwrap_or("");
        let name = v["name"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| {
            let listed = self.running.iter().chain(&self.exits).find(|x| x.0 == target);
            listed.map_or(target.to_string(), |x| x.1.clone())
        });
        if v["ok"] != true {
            let err = v["error"].as_str().unwrap_or("").to_string();
            self.cards = vec![Card {
                title: tr("Speed test failed"),
                value: "✕".into(),
                unit: String::new(),
                lines: vec![err.clone()],
                failed: true,
            }];
            self.now = Now { value: "✕".into(), unit: String::new(), sub: err };
            self.up_empty.clear();
            self.heading.clear();
            return;
        }
        let r = &v["result"];
        let idle = ping_line(&r["idle"]);
        let mut lines = vec![];
        if let Some((_, line)) = &idle {
            lines.push(line.clone());
        }
        if let Some(f) = r["latency"]["first_byte"].as_f64() {
            lines.push(tr("latency {ms} (a new connection)").replace("{ms}", &ms(f)));
        }
        let mut cards = vec![Card {
            title: tr("Ping"),
            value: idle.as_ref().map_or("✕".into(), |(m, _)| format!("{:.0}", m.round())),
            unit: "ms".into(),
            lines,
            failed: idle.is_none(),
        }];
        let transfer = |title: String, t: &Value| -> Card {
            if let Some(e) = t["error"].as_str() {
                return Card { title, value: "—".into(), unit: String::new(), lines: vec![e.into()], failed: true };
            }
            let m = t["mbps"].as_f64().unwrap_or(0.0);
            let (value, unit) = mbps_parts(m);
            let mut lines = vec![];
            let peak = t["peak_mbps"].as_f64().unwrap_or(0.0);
            if peak > 0.0 {
                lines.push(
                    tr("steady {steady} · peak {peak}")
                        .replace("{steady}", &mbps(t["steady_mbps"].as_f64().unwrap_or(m)))
                        .replace("{peak}", &mbps(peak)),
                );
            }
            lines.push(
                tr("{size} in {secs} s · {n} connections")
                    .replace("{size}", &fmt_size(t["bytes"].as_f64().unwrap_or(0.0)))
                    .replace("{secs}", &format!("{:.1}", t["secs"].as_f64().unwrap_or(0.0)))
                    .replace("{n}", &t["streams"].to_string()),
            );
            if let Some((med, line)) = ping_line(&t["loaded"]) {
                lines.push(tr("ping under load {ms}").replace("{ms}", &ms(med)) + " · " + &line);
            }
            Card { title, value, unit, lines, failed: false }
        };
        cards.push(transfer(tr("Download"), &r["down"]));
        cards.push(transfer(tr("Upload"), &r["up"]));
        self.cards = cards;
        // the latency's parts: proxy, connect, TLS, waiting
        let ph = &r["latency"];
        (self.phases, self.phases_text) =
            match (ph["proxy"].as_f64(), ph["connect"].as_f64(), ph["tls"].as_f64(), ph["first_byte"].as_f64()) {
                (Some(p), Some(c), Some(t), Some(f)) => {
                    let parts = [p, c - p, t - c, f - t];
                    let text = format!(
                        "{} {} · {} {} · TLS {} · {} {} · {}",
                        tr("Proxy"),
                        ms(parts[0]),
                        tr("Connect"),
                        ms(parts[1]),
                        ms(parts[2]),
                        tr("Waiting"),
                        ms(parts[3]),
                        tr("total {ms}").replace("{ms}", &ms(f))
                    );
                    (parts.iter().map(|x| x.max(0.0) as f32).collect(), text)
                }
                _ => (vec![], String::new()),
            };
        let server = r["server"].as_str().unwrap_or("").to_string();
        let mut text = tr("Server: {server} ({host})")
            .replace("{server}", &server)
            .replace("{host}", r["host"].as_str().unwrap_or(""));
        if let Some(up) = r["up_server"].as_str() {
            text += "\n";
            text += &tr("Upload: {server} (this server takes no uploads)").replace("{server}", up);
        }
        self.server_text = text;
        if self.up.is_empty() {
            self.up_empty = r["up"]["error"].as_str().unwrap_or("").to_string();
        }
        let down = r["down"]["mbps"].as_f64();
        let (value, unit) = mbps_parts(down.unwrap_or(0.0));
        let (d, u) = (down.map(mbps).unwrap_or_default(), r["up"]["mbps"].as_f64().map_or("—".into(), mbps));
        self.now = Now { value, unit, sub: format!("↓ {d} · ↑ {u}") };
        self.heading.clear();
        self.text = v["text"].as_str().unwrap_or("").to_string();
        self.history.insert(
            0,
            Run {
                target: name,
                server,
                ping: r["idle"]["median"].as_f64().map(ms).unwrap_or_default(),
                down: d,
                up: u,
            },
        );
        self.history.truncate(HISTORY);
    }

    /// seconds before another run may start (0: now)
    pub fn cooldown(&self, now: Instant) -> u64 {
        self.ended.map_or(0, |e| COOLDOWN.saturating_sub(now.duration_since(e)).as_secs_f64().ceil() as u64)
    }

    /// the button's text and whether it can be pressed
    pub fn button(&self, now: Instant) -> (String, bool) {
        let left = self.cooldown(now);
        if self.busy {
            (tr("Testing…"), false)
        } else if left > 0 {
            (tr("Test again ({cooldown}s)").replace("{cooldown}", &left.to_string()), false)
        } else {
            (tr(if self.ended.is_some() { "Test again" } else { "Start test" }), self.target.is_some())
        }
    }

    /// what a run will do (or why it can't), while none runs
    pub fn summary(&self) -> String {
        let Some(name) = self.target_name() else {
            return tr("Nothing to measure through: start a card, or add an exit on the board.");
        };
        let mut t = tr(
            "Measures ping and latency, then downloads and uploads {size} each through '{name}' with {n} connections.",
        )
        .replace("{size}", &fmt_size(self.bytes as f64))
        .replace("{name}", &name)
        .replace("{n}", &self.streams.to_string());
        if self.bytes < 1 << 20 {
            t += " ";
            t += &tr("A small size shows the latency more than the speed.");
        }
        t
    }

    /// the command that saves the choices (None: keep that one as it is)
    pub fn settings(server: Option<&str>, bytes: Option<u64>, streams: Option<usize>) -> Value {
        json!({"cmd": "speed_settings", "speed_server": server, "speed_bytes": bytes, "speed_streams": streams})
    }
}

// ---- the charts ----

/// The chart's top: a round number a little over `max` (1, 1.5, 2, 2.5, 3, 4, 5, 6 or 8 times a power of ten),
/// so the line never reaches it and fills most of the chart.
pub fn top(max: f64) -> f64 {
    if max <= 0.0 || !max.is_finite() {
        return 1.0;
    }
    let base = 10f64.powf((max * 1.1).log10().floor());
    [1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0]
        .iter()
        .map(|k| k * base)
        .find(|v| *v >= max * 1.1)
        .unwrap_or(10.0 * base)
}

/// How many even steps a chart up to `top` is cut into for round figures at them, `few` or one or two more.
pub fn parts(top: f64) -> usize {
    let first = top / 10f64.powf((top.log10() + 1e-9).floor());
    match (first * 10.0).round() as u64 {
        15 | 30 | 60 => 3,
        25 | 50 => 5,
        _ => 4,
    }
}

/// A figure at a chart's line: no more digits than it needs ("0", "2.5", "150").
pub fn figure(v: f64) -> String {
    let text = format!("{v:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The unit of a chart up to `top` Mbps, and what a figure in it is divided by.
pub fn unit(top: f64) -> (&'static str, f64) {
    if top >= 1000.0 { ("Gbps", 1000.0) } else { ("Mbps", 1.0) }
}

/// Where the points of a chart are across it (0 to 1): the first at its start, the last at its end (as it grows, it
/// is squeezed).
fn across(points: &[Point], secs: f64) -> f32 {
    let (Some(first), Some(last)) = (points.first(), points.last()) else { return 0.0 };
    let span = last.secs - first.secs;
    if span > 1e-6 { ((secs - first.secs) / span) as f32 } else { 1.0 }
}

/// The seconds named under a chart of `points`, by a round step: how far across, and which.
pub fn seconds(points: &[Point]) -> Vec<(f32, String)> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else { return vec![] };
    let span = last.secs - first.secs;
    if span < 0.1 {
        return vec![];
    }
    let steps = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0];
    let step = steps.into_iter().find(|s| span / s <= 5.0).unwrap_or(120.0);
    let (from, to) = ((first.secs / step - 1e-6).ceil() as u64, (last.secs / step + 1e-6).floor() as u64);
    let at = |s: f64| (across(points, s).clamp(0.0, 1.0), tr("{secs} s").replace("{secs}", &figure(s)));
    (from..=to).map(|i| at(i as f64 * step)).collect()
}

/// The line of one figure of `points` in a chart up to `top`: how far across and how far down (0 to 1), from the
/// first point that has it. One point is a flat line.
pub fn line(points: &[Point], of: impl Fn(&Point) -> Option<f64>, top: f64) -> Vec<(f32, f32)> {
    let y = |v: f64| 1.0 - (v / top).clamp(0.0, 1.0) as f32;
    let mut line: Vec<_> = points.iter().filter_map(|p| Some((across(points, p.secs), y(of(p)?)))).collect();
    if let ([(_, y)], 1) = (&line[..], points.len()) {
        line = vec![(0.0, *y), (1.0, *y)];
    }
    line
}

/// The point the pointer is over, `x` (0 to 1) across.
pub fn nearest(points: &[Point], x: f32) -> Option<usize> {
    let far = |p: &Point| (across(points, p.secs) - x).abs();
    (0..points.len()).min_by(|a, b| far(&points[*a]).total_cmp(&far(&points[*b])))
}

/// Where point `k` is, across its chart.
pub fn at(points: &[Point], k: usize) -> f32 {
    across(points, points[k].secs)
}

/// How much of the size had gone by point `p`.
pub fn done(p: &Point, total: u64) -> String {
    let done = fmt_size(p.bytes as f64);
    if total == 0 {
        return done;
    }
    tr("{done} of {total} ({pct}%)")
        .replace("{done}", &done)
        .replace("{total}", &fmt_size(total as f64))
        .replace("{pct}", &format!("{:.0}", (p.bytes as f64 / total as f64 * 100.0).min(100.0).floor()))
}

/// places across a chart its line (`curve::heights`) is kept at while it moves
pub const PLACES: usize = 160;

/// A chart's line moving to its new shape (a new point, a new top) over ~250 ms.
#[derive(Clone, Debug, Default)]
pub struct Morph {
    from: Vec<f32>,
    to: Vec<f32>,
    since: Option<Instant>,
}

impl Morph {
    /// Moves to `to` (heights at `PLACES`) from where it is now; an empty line clears it at once.
    pub fn aim(&mut self, to: Vec<f32>, now: Instant) {
        if to == self.to {
            return;
        }
        let jump = to.is_empty() || self.to.is_empty();
        self.from = if jump { to.clone() } else { self.at(now) };
        self.to = to;
        self.since = (!jump).then_some(now);
    }

    pub fn at(&self, now: Instant) -> Vec<f32> {
        let p = self.progress(now);
        if p >= 1.0 || self.from.len() != self.to.len() {
            return self.to.clone();
        }
        self.from.iter().zip(&self.to).map(|(a, b)| a + (b - a) * p).collect()
    }

    pub fn moving(&self, now: Instant) -> bool {
        self.progress(now) < 1.0
    }

    fn progress(&self, now: Instant) -> f32 {
        self.since.map_or(1.0, |s| crate::ui::motion::settle(now.duration_since(s).as_secs_f32()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> Value {
        json!({"ev": "speed_info", "speed": {"servers": [{"id": "cf", "group": "Global", "name": "Cloudflare",
            "upload": true}], "server": "auto", "bytes": 20 << 20, "streams": 4,
            "exits": [["tyo", "Tokyo"], ["lax", "LA"]], "busy": null}})
    }

    #[test]
    fn a_run_goes_from_start_to_its_result_and_then_waits() {
        // (the language is the whole process's, and other tests set it too: always to this one)
        routedock_core::i18n::apply(&json!({"language": "ko"}));
        let t0 = Instant::now();
        let mut s = SpeedTest::default();
        s.apply(&info(), t0);
        assert_eq!((s.target.as_deref(), s.servers.len(), s.bytes), (Some("exit:tyo"), 1, 20 << 20));
        assert_eq!(s.button(t0), (tr("Start test"), true));
        s.apply(&json!({"ev": "speed_start", "target": "exit:lax", "name": "LA"}), t0);
        assert_eq!(s.target.as_deref(), Some("exit:lax"));
        assert!(s.busy && !s.button(t0).1);
        s.apply(&json!({"ev": "speed_progress", "stage": "idle", "ping": 31.6}), t0);
        assert_eq!((s.stage, s.now.value.as_str(), s.now.unit.as_str()), (Stage::Ping, "32", "ms"));
        for (i, m) in [40.0, 80.0, 120.0].iter().enumerate() {
            s.apply(
                &json!({"ev": "speed_progress", "stage": "down", "secs": 0.25 * (i + 1) as f64,
                "mbps": m, "bytes": 1 << 20}),
                t0,
            );
        }
        assert_eq!((s.down.len(), s.now.value.as_str(), s.stage), (3, "120", Stage::Down));
        let result = json!({"ev": "speed_result", "name": "Tokyo", "ok": true, "result": {
            "idle": {"median": 30.0, "min": 28.0, "jitter": 1.5, "lost": 0, "sent": 10},
            "down": {"mbps": 95.0, "bytes": 20 << 20, "secs": 2.0, "streams": 4},
            "up": {"error": "no upload"}, "server": "Cloudflare", "host": "speed.cloudflare.com"}});
        s.apply(&result, t0);
        assert_eq!(s.cards.iter().map(|c| c.failed).collect::<Vec<_>>(), vec![false, false, true]);
        assert_eq!((s.up_empty.as_str(), s.history.len()), ("no upload", 1));
        // ten seconds before the next
        assert_eq!(s.cooldown(t0 + Duration::from_millis(500)), 10);
        assert!(!s.button(t0 + Duration::from_secs(3)).1);
        assert_eq!(s.button(t0 + COOLDOWN), (tr("Test again"), true));
        // one that fails leaves nothing of the last one to copy, and promises no upload
        s.text = "95 Mbps".into();
        s.apply(&json!({"ev": "speed_start", "target": "exit:lax", "name": "LA"}), t0);
        s.apply(&json!({"ev": "speed_result", "name": "LA", "ok": false, "error": "timeout"}), t0);
        assert!(s.text.is_empty() && s.up_empty.is_empty() && s.cards[0].failed);
    }

    #[test]
    fn the_size_box_reads_and_writes_the_size() {
        assert_eq!(size_parts(20 << 20), ("20".into(), 1));
        assert_eq!(size_parts(1 << 30), ("1".into(), 2));
        assert_eq!(size_parts(512 << 10), ("512".into(), 0));
        assert_eq!(size_bytes("1,5", 1), Some(3 << 19));
        assert_eq!(size_bytes("5", 2), Some(1 << 30));
        assert_eq!(size_bytes("abc", 1), None);
    }

    #[test]
    fn the_chart_fills_its_width_and_stays_under_its_top() {
        assert_eq!((top(95.0), top(0.0), top(189.0), top(4.0)), (150.0, 1.0, 250.0, 5.0));
        let p = |secs: f64, mbps: f64| Point { secs, bytes: 0, mbps, ping: None, jitter: None };
        let speed = |p: &Point| Some(p.mbps);
        assert_eq!(line(&[p(0.25, 50.0)], speed, 100.0), vec![(0.0, 0.5), (1.0, 0.5)]);
        let pts = [p(0.25, 0.0), p(0.5, 100.0), p(1.25, 50.0)];
        assert_eq!(line(&pts, speed, 100.0), vec![(0.0, 1.0), (0.25, 0.0), (1.0, 0.5)]);
        assert_eq!((nearest(&pts, 0.3), nearest(&pts, 0.9), nearest(&[], 0.5)), (Some(1), Some(2), None));
        // (a figure that came later starts later)
        let late = [p(0.5, 1.0), Point { ping: Some(10.0), ..p(1.0, 1.0) }, Point { ping: Some(20.0), ..p(1.5, 1.0) }];
        assert_eq!(line(&late, |p| p.ping, 20.0), vec![(0.5, 0.5), (1.0, 0.0)]);
    }

    #[test]
    fn the_figures_beside_and_under_a_chart_are_round() {
        for max in [0.0, 0.03, 0.9, 1.2, 4.0, 7.0, 13.0, 95.0, 130.0, 189.0, 420.0, 700.0, 940.0, 2300.0] {
            let top = top(max);
            let step = top / parts(top) as f64;
            let first = step / 10f64.powf((step.log10() + 1e-9).floor());
            assert!([1.0, 2.0, 2.5, 5.0].iter().any(|r| (first - r).abs() < 1e-6), "{top}: {step}");
        }
        assert_eq!(
            (figure(0.0), figure(2.5), figure(150.0), figure(0.025)),
            ("0".into(), "2.5".into(), "150".into(), "0.025".into())
        );
        assert_eq!((unit(800.0), unit(2500.0)), (("Mbps", 1.0), ("Gbps", 1000.0)));
        let p = |secs: f64| Point { secs, bytes: 0, mbps: 1.0, ping: None, jitter: None };
        let pts: Vec<_> = (1..=9).map(|i| p(i as f64 * 0.5)).collect();
        let all: Vec<_> = seconds(&pts).into_iter().map(|t| t.0).collect();
        assert_eq!(all, [0.125, 0.375, 0.625, 0.875]);
        assert!(seconds(&pts[..1]).is_empty() && seconds(&[]).is_empty());
    }

    #[test]
    fn a_line_moves_to_its_new_shape_and_settles() {
        let t0 = Instant::now();
        let mut m = Morph::default();
        m.aim(vec![1.0, 1.0], t0);
        // (the first shape is there at once)
        assert_eq!((m.at(t0), m.moving(t0)), (vec![1.0, 1.0], false));
        m.aim(vec![0.0, 0.5], t0);
        let mid = m.at(t0 + Duration::from_millis(40));
        assert!(mid[0] > 0.0 && mid[0] < 1.0 && m.moving(t0 + Duration::from_millis(40)));
        assert_eq!(m.at(t0 + Duration::from_millis(400)), vec![0.0, 0.5]);
    }

    #[test]
    fn running_cards_come_first_and_the_choice_stays() {
        // (the language is the whole process's, and other tests set it too: always to this one)
        routedock_core::i18n::apply(&json!({"language": "ko"}));
        let t0 = Instant::now();
        let mut s = SpeedTest::default();
        s.apply(&info(), t0);
        s.target = Some("exit:lax".into());
        s.set_running(&json!({"nodes": [
            {"card": "c1", "state": "running", "title": "Mixed"},
            {"card": "c2", "state": "stopped", "title": "LAN"},
            {"card": "", "state": "", "title": "Tokyo"}]}));
        let ids: Vec<String> = s.targets().into_iter().map(|t| t.0).collect();
        assert_eq!(ids, vec!["card:c1", "exit:tyo", "exit:lax"]);
        assert_eq!(s.target.as_deref(), Some("exit:lax"));
        assert_eq!(s.target_name(), Some(format!("{} · LA", tr("Exit"))));
        // (gone: the first one)
        s.apply(&json!({"ev": "speed_info", "speed": {"exits": []}}), t0);
        assert_eq!(s.target.as_deref(), Some("card:c1"));
        // (one starts, the other stops)
        s.set_card(&json!({"id": "c2", "name": "LAN", "state": "running"}));
        s.set_card(&json!({"id": "c2", "name": "LAN", "state": "running"}));
        s.set_card(&json!({"id": "c1", "name": "Mixed", "state": "stopped"}));
        assert_eq!(s.running, vec![("card:c2".to_string(), "LAN".to_string())]);
        assert_eq!(s.target.as_deref(), Some("card:c2"));
    }
}
