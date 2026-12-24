//! What the home page shows, pure: RouteDock's own switch, the cards, the traffic and the switch blocks, read from
//! the core's messages (controller.rs: ev "hello", "graph", "card", "stats", "settings").

use std::collections::VecDeque;

use routedock_core::i18n::tr;
use serde_json::Value;

use super::stats::{pair, push};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CardState {
    #[default]
    Stopped,
    Starting,
    Running,
    Error,
}

impl CardState {
    fn parse(v: &Value) -> Self {
        match v.as_str() {
            Some("starting") => Self::Starting,
            Some("running") => Self::Running,
            Some("error") => Self::Error,
            _ => Self::Stopped,
        }
    }

    /// switched on by the user (a failed one is not: its switch starts it again)
    pub fn on(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }

    pub fn label(self) -> String {
        tr(match self {
            Self::Stopped => "Stopped",
            Self::Starting => "Starting",
            Self::Running => "Running",
            Self::Error => "Error",
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub id: String,
    pub name: String,
    /// "SOCKS5 127.0.0.1:1080 → Direct"
    pub summary: String,
    pub state: CardState,
    pub error: String,
}

impl Card {
    fn parse(v: &Value) -> Self {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Self {
            id: s("id"),
            name: s("name"),
            summary: s("summary"),
            state: CardState::parse(&v["state"]),
            error: s("error"),
        }
    }

    /// Under its name: how it is, then what went wrong or what it does.
    pub fn text(&self) -> String {
        let more = if self.state == CardState::Error { &self.error } else { &self.summary };
        if more.is_empty() { self.state.label() } else { format!("{} · {more}", self.state.label()) }
    }
}

/// An IF block in switch mode.
#[derive(Clone, Debug, PartialEq)]
pub struct SwitchBlock {
    pub id: String,
    pub name: String,
    pub on: bool,
    /// where it sends traffic now
    pub to: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Home {
    pub app_on: bool,
    pub cards: Vec<Card>,
    pub switches: Vec<SwitchBlock>,
    /// bytes per second
    pub up: f64,
    pub down: f64,
    /// bytes since the start
    pub up_total: f64,
    pub down_total: f64,
    pub tcp: u64,
    pub udp: u64,
    /// [up, down] of each of the last seconds, the oldest first
    pub minute: VecDeque<[f64; 2]>,
}

impl Home {
    /// Takes in what `v` says; whether anything shown changed.
    pub fn apply(&mut self, v: &Value) -> bool {
        let before = self.clone();
        match v["ev"].as_str().unwrap_or("") {
            ev @ ("hello" | "graph" | "settings") => {
                if let Some(on) = v["settings"]["app_on"].as_bool() {
                    self.app_on = on;
                }
                if let Some(minute) = v["history"]["cards"][""].as_array() {
                    self.minute = minute.iter().map(pair).collect();
                }
                if ev != "settings" {
                    self.board(v);
                }
            }
            "card" => {
                let card = Card::parse(&v["card"]);
                // (one it does not know comes with the next "graph")
                if let Some(c) = self.cards.iter_mut().find(|c| c.id == card.id) {
                    *c = card;
                }
            }
            "stats" => {
                self.totals(&v["stats"]);
                let rate = &v["point"]["cards"][""];
                (self.up, self.down) = (rate[0].as_f64().unwrap_or(0.0), rate[1].as_f64().unwrap_or(0.0));
                if !v["point"].is_null() {
                    push(&mut self.minute, pair(rate));
                }
            }
            _ => {}
        }
        *self != before
    }

    fn board(&mut self, v: &Value) {
        if let Some(cards) = v["cards"].as_array() {
            self.cards = cards.iter().map(Card::parse).collect();
        }
        if let Some(nodes) = v["canvas"]["nodes"].as_array() {
            let s = |n: &Value, k: &str| n[k].as_str().unwrap_or("").to_string();
            self.switches = nodes
                .iter()
                .filter_map(|n| {
                    let on = n["switch"].as_bool()?;
                    Some(SwitchBlock { id: s(n, "key"), name: s(n, "title"), on, to: s(n, "switch_to") })
                })
                .collect();
        }
        if v["stats"].is_object() {
            self.totals(&v["stats"]);
        }
    }

    /// ("" = every card together)
    fn totals(&mut self, stats: &Value) {
        let all = &stats[""];
        (self.up_total, self.down_total) = (all["up"].as_f64().unwrap_or(0.0), all["down"].as_f64().unwrap_or(0.0));
        (self.tcp, self.udp) = (all["tcp"].as_u64().unwrap_or(0), all["udp"].as_u64().unwrap_or(0));
    }

    /// The minute's lines: what came down, what went up.
    pub fn lines(&self) -> [Vec<f64>; 2] {
        [1, 0].map(|i| self.minute.iter().map(|r| r[i]).collect())
    }

    /// The most in a second of the minute, either way.
    pub fn peak(&self) -> f64 {
        self.minute.iter().flatten().copied().fold(0.0, f64::max)
    }

    /// "2 of 3 proxies running · 1 with errors"
    pub fn status(&self) -> String {
        let count = |f: fn(&Card) -> bool| self.cards.iter().filter(|c| f(c)).count() as u64;
        status(count(|c| c.state.on()), self.cards.len() as u64, count(|c| c.state == CardState::Error))
    }
}

/// How many cards run, as the home page and the status panel say it.
pub fn status(running: u64, total: u64, errors: u64) -> String {
    let text = tr("{running} of {total} proxies running")
        .replace("{running}", &running.to_string())
        .replace("{total}", &total.to_string());
    if errors == 0 {
        return text;
    }
    format!("{text} · {}", tr("{n} with errors").replace("{n}", &errors.to_string()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn hello() -> Value {
        json!({"ev": "hello", "settings": {"app_on": true},
            "cards": [{"id": "a", "name": "Mixed", "summary": "SOCKS5 :1", "state": "running", "error": ""},
                {"id": "b", "name": "LAN", "summary": "HTTP :2", "state": "stopped", "error": ""}],
            "canvas": {"nodes": [{"key": "a", "title": "Mixed"},
                {"key": "s", "title": "Work", "switch": false, "switch_to": "Direct"}]},
            "stats": {"": {"up": 10, "down": 20, "tcp": 3, "udp": 1}}})
    }

    #[test]
    fn hello_fills_the_page() {
        let mut h = Home::default();
        assert!(h.apply(&hello()));
        assert!(h.app_on && h.cards.len() == 2 && h.cards[0].state.on());
        assert_eq!(h.switches, [SwitchBlock { id: "s".into(), name: "Work".into(), on: false, to: "Direct".into() }]);
        assert_eq!((h.up_total, h.down_total, h.tcp, h.udp), (10.0, 20.0, 3, 1));
        assert!(!h.apply(&hello()), "the same again changes nothing");
    }

    #[test]
    fn a_card_changes_alone_and_an_unknown_one_waits() {
        let mut h = Home::default();
        h.apply(&hello());
        assert!(h.apply(&json!({"ev": "card", "card": {"id": "b", "name": "LAN", "state": "error", "error": "port"}})));
        assert!(h.cards[1].text().ends_with("· port") && !h.cards[1].state.on());
        assert!(!h.apply(&json!({"ev": "card", "card": {"id": "zz", "state": "running"}})));
        assert_eq!(h.cards.len(), 2);
    }

    #[test]
    fn a_second_brings_rates_and_settings_the_switch() {
        let mut h = Home::default();
        h.apply(&hello());
        h.apply(&json!({"ev": "stats", "stats": {"": {"up": 5, "down": 6, "tcp": 0, "udp": 0}},
            "point": {"cards": {"": [1.5, 2.5]}}}));
        assert_eq!((h.up, h.down, h.down_total), (1.5, 2.5, 6.0));
        let [down, up] = h.lines();
        assert_eq!((down.len(), down.last(), up.last(), h.peak()), (60, Some(&2.5), Some(&1.5), 2.5));
        h.apply(&json!({"ev": "settings", "settings": {"app_on": false}}));
        assert!(!h.app_on && h.cards.len() == 2);
        // (an edit of the board says nothing of the switch or the traffic)
        h.apply(&json!({"ev": "graph", "canvas": {"nodes": []}, "cards": []}));
        assert!(!h.app_on && h.cards.is_empty() && h.switches.is_empty() && h.down_total == 6.0);
    }
}
