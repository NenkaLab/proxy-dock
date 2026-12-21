//! The status panel's data, pure: what the core sends (ev "hello" / "panel", see app/src/controller.rs
//! `panel_json`) read into plain values, the last minute of rates, and the chart's points and scale.

use std::collections::VecDeque;

use serde_json::Value;

/// Seconds of rates the chart shows (controller.rs `STAT_POINTS`).
pub const POINTS: usize = 60;

#[derive(Clone, Debug, PartialEq)]
pub struct Switch {
    pub id: String,
    pub name: String,
    pub on: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: String,
    pub name: String,
    /// (id, name)
    pub members: Vec<(String, String)>,
    pub current: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PanelState {
    pub app_on: bool,
    pub running: u64,
    pub errors: u64,
    pub total: u64,
    /// bytes per second
    pub up: f64,
    pub down: f64,
    pub tcp: u64,
    pub udp: u64,
    pub switches: Vec<Switch>,
    pub groups: Vec<Group>,
    pub locked: bool,
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

impl PanelState {
    pub fn from_json(v: &Value) -> Self {
        let n = |k: &str| v[k].as_u64().unwrap_or(0);
        Self {
            app_on: v["app_on"] != Value::Bool(false),
            running: n("running"),
            errors: n("errors"),
            total: n("total"),
            up: v["up"].as_f64().unwrap_or(0.0),
            down: v["down"].as_f64().unwrap_or(0.0),
            tcp: n("tcp"),
            udp: n("udp"),
            switches: v["switches"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|x| Switch { id: s(&x["id"]), name: s(&x["name"]), on: x["on"] == Value::Bool(true) })
                .collect(),
            groups: v["groups"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|g| Group {
                    id: s(&g["id"]),
                    name: s(&g["name"]),
                    members: g["members"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|m| (s(&m["id"]), s(&m["name"])))
                        .collect(),
                    current: g["current"].as_str().map(String::from),
                })
                .collect(),
            locked: v["locked"] == Value::Bool(true),
        }
    }
}

/// The last minute of (up, down) rates.
#[derive(Clone, Debug, Default)]
pub struct History(pub VecDeque<(f64, f64)>);

impl History {
    pub fn from_json(v: &Value) -> Self {
        let mut h = Self::default();
        for x in v.as_array().into_iter().flatten() {
            h.push(x[0].as_f64().unwrap_or(0.0), x[1].as_f64().unwrap_or(0.0));
        }
        h
    }

    pub fn push(&mut self, up: f64, down: f64) {
        self.0.push_back((up, down));
        while self.0.len() > POINTS {
            self.0.pop_front();
        }
    }

    /// The chart's top (a round number) and the down and up lines as 0…1 heights over POINTS slots, the newest
    /// on the right (missing seconds at the left are 0).
    pub fn chart(&self) -> (f64, Vec<f32>, Vec<f32>) {
        let top = nice_top(self.0.iter().flat_map(|(u, d)| [*u, *d]).fold(1024.0, f64::max));
        let pad = POINTS.saturating_sub(self.0.len());
        let line = |pick: fn(&(f64, f64)) -> f64| {
            std::iter::repeat_n(0.0, pad).chain(self.0.iter().map(|x| (pick(x) / top).clamp(0.0, 1.0) as f32)).collect()
        };
        (top, line(|x| x.1), line(|x| x.0))
    }
}

/// The graph's top: four grid steps of 1, 2, 2.5 or 5 × 10^k in the shown unit (as app/src/ui_math.rs).
pub fn nice_top(top: f64) -> f64 {
    let mut unit = 1.0;
    while top / unit >= 1024.0 && unit < 1024f64.powi(4) {
        unit *= 1024.0;
    }
    let step = (top / unit / 4.0).max(1e-9);
    let mag = 10f64.powf(step.log10().floor());
    let m = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().find(|m| m * mag >= step * (1.0 - 1e-9)).unwrap_or(10.0);
    4.0 * m * mag * unit
}

/// "1.5 MB/s" (one decimal above bytes, like the core's `fmt_size`).
pub fn rate(b: f64) -> String {
    format!("{}/s", proxydock_core::log::fmt_size(b))
}

/// A rate on the chart's scale ("250 KB/s", not "250.0 KB/s").
pub fn axis_rate(b: f64) -> String {
    rate(b).replace(".0 ", " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_cores_panel_state() {
        let v = json!({"app_on": true, "running": 3, "errors": 1, "total": 4, "up": 2048.0, "down": 1.5e6,
            "tcp": 12, "udp": 3, "locked": false,
            "switches": [{"id": "s1", "name": "게임 직결", "on": true}],
            "groups": [{"id": "g1", "name": "해외", "members": [{"id": "a", "name": "도쿄"}, {"id": "b", "name": "LA"}], "current": "b"}]});
        let st = PanelState::from_json(&v);
        assert!(st.app_on && !st.locked);
        assert_eq!((st.running, st.errors, st.total, st.tcp, st.udp), (3, 1, 4, 12, 3));
        assert_eq!(st.switches[0], Switch { id: "s1".into(), name: "게임 직결".into(), on: true });
        assert_eq!(st.groups[0].members.len(), 2);
        assert_eq!(st.groups[0].current.as_deref(), Some("b"));
    }

    #[test]
    fn a_missing_app_on_means_on() {
        assert!(PanelState::from_json(&json!({})).app_on);
        assert!(!PanelState::from_json(&json!({"app_on": false})).app_on);
    }

    #[test]
    fn history_keeps_a_minute_and_pads_the_left() {
        let mut h = History::default();
        for i in 0..70 {
            h.push(i as f64, 0.0);
        }
        assert_eq!(h.0.len(), POINTS);
        assert_eq!(h.0.front().unwrap().0, 10.0);
        let mut short = History::default();
        short.push(0.0, 4096.0);
        let (top, down, up) = short.chart();
        assert_eq!(down.len(), POINTS);
        assert_eq!(up.len(), POINTS);
        assert!(down[..POINTS - 1].iter().all(|v| *v == 0.0));
        assert!(down[POINTS - 1] > 0.0 && top >= 4096.0);
    }

    #[test]
    fn the_scale_is_round() {
        assert_eq!(nice_top(1000.0), 1000.0);
        assert_eq!(nice_top(1100.0), 2048.0); // (in KB: 1.07 → 2)
        assert_eq!(nice_top(3.0 * 1024.0 * 1024.0), 4.0 * 1024.0 * 1024.0);
        assert_eq!(axis_rate(250.0 * 1024.0), "250 KB/s");
    }
}
