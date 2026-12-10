//! Traffic over time, kept across restarts (`usage.json` beside the settings): for every card, every exit block
//! ("exit:<id>") and all together (""), bytes up and down per minute (the last hour), per hour (the last 31
//! days) and per local day (the last 400). The statistics page draws them; monthly limits read them.

use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

const KEEP_MINUTES: i64 = 60;
const KEEP_HOURS: i64 = 24 * 31;
const KEEP_DAYS: usize = 400;

/// the time ranges the statistics page offers past its live minute
pub const RANGES: [&str; 3] = ["hour", "day", "month"];

#[derive(Default, Clone, Debug)]
pub struct Series {
    minutes: BTreeMap<i64, [f64; 2]>,
    hours: BTreeMap<i64, [f64; 2]>,
    days: BTreeMap<String, [f64; 2]>,
}

#[derive(Default, Debug)]
pub struct Usage {
    pub keys: HashMap<String, Series>,
    /// the month a card's limit was last reported in ("YYYY-MM")
    pub notified: HashMap<String, String>,
}

/// this PC's local date of a Unix time ("YYYY-MM-DD")
pub fn local_day(unix: i64) -> String {
    crate::log::local_minute(unix)[..10].to_string()
}

fn add2(a: &mut [f64; 2], up: f64, down: f64) {
    a[0] += up;
    a[1] += down;
}

impl Usage {
    /// `up` / `down` bytes for `key` at Unix time `unix`
    pub fn add(&mut self, key: &str, up: f64, down: f64, unix: i64) {
        if up <= 0.0 && down <= 0.0 {
            return;
        }
        let s = self.keys.entry(key.to_string()).or_default();
        add2(s.minutes.entry(unix.div_euclid(60)).or_default(), up, down);
        add2(s.hours.entry(unix.div_euclid(3600)).or_default(), up, down);
        add2(s.days.entry(local_day(unix)).or_default(), up, down);
    }

    /// old buckets dropped, keys no longer wanted dropped (`alive`: card ids and "exit:<id>")
    pub fn trim(&mut self, unix: i64, alive: &dyn Fn(&str) -> bool) {
        self.keys.retain(|k, _| k.is_empty() || alive(k));
        for s in self.keys.values_mut() {
            let (m, h) = (unix.div_euclid(60) - KEEP_MINUTES, unix.div_euclid(3600) - KEEP_HOURS);
            s.minutes.retain(|k, _| *k > m);
            s.hours.retain(|k, _| *k > h);
            while s.days.len() > KEEP_DAYS {
                let first = s.days.keys().next().cloned().unwrap();
                s.days.remove(&first);
            }
        }
    }

    /// [up, down] of `key` on a local day ("YYYY-MM-DD") or in a month ("YYYY-MM")
    pub fn total(&self, key: &str, period: &str) -> [f64; 2] {
        let mut t = [0.0; 2];
        if let Some(s) = self.keys.get(key) {
            for (_, v) in s.days.iter().filter(|(d, _)| d.starts_with(period)) {
                add2(&mut t, v[0], v[1]);
            }
        }
        t
    }

    /// The buckets of `key` for a range, oldest first, ending now: "hour" = 60 minutes, "day" = 24 hours,
    /// "month" = 30 days
    pub fn series(&self, key: &str, range: &str, unix: i64) -> Vec<[f64; 2]> {
        let empty = Series::default();
        let s = self.keys.get(key).unwrap_or(&empty);
        match range {
            "hour" => {
                let now = unix.div_euclid(60);
                (now - 59..=now).map(|m| s.minutes.get(&m).copied().unwrap_or_default()).collect()
            }
            "day" => {
                let now = unix.div_euclid(3600);
                (now - 23..=now).map(|h| s.hours.get(&h).copied().unwrap_or_default()).collect()
            }
            _ => (0..30).rev().map(|k| s.days.get(&local_day(unix - k * 86400)).copied().unwrap_or_default()).collect(),
        }
    }

    pub fn load(path: &Path) -> Usage {
        let Some(v) = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
            return Usage::default();
        };
        let pair = |x: &Value| [x[0].as_f64().unwrap_or(0.0), x[1].as_f64().unwrap_or(0.0)];
        let mut u = Usage::default();
        for (k, s) in v["keys"].as_object().into_iter().flatten() {
            let mut series = Series::default();
            for (b, x) in s["m"].as_object().into_iter().flatten() {
                if let Ok(b) = b.parse() {
                    series.minutes.insert(b, pair(x));
                }
            }
            for (b, x) in s["h"].as_object().into_iter().flatten() {
                if let Ok(b) = b.parse() {
                    series.hours.insert(b, pair(x));
                }
            }
            for (b, x) in s["d"].as_object().into_iter().flatten() {
                series.days.insert(b.clone(), pair(x));
            }
            u.keys.insert(k.clone(), series);
        }
        for (k, m) in v["notified"].as_object().into_iter().flatten() {
            u.notified.insert(k.clone(), m.as_str().unwrap_or("").to_string());
        }
        u
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let round = |v: &[f64; 2]| json!([v[0].round(), v[1].round()]);
        let mut keys = Map::new();
        for (k, s) in &self.keys {
            let m: Map<String, Value> = s.minutes.iter().map(|(b, v)| (b.to_string(), round(v))).collect();
            let h: Map<String, Value> = s.hours.iter().map(|(b, v)| (b.to_string(), round(v))).collect();
            let d: Map<String, Value> = s.days.iter().map(|(b, v)| (b.clone(), round(v))).collect();
            keys.insert(k.clone(), json!({"m": m, "h": h, "d": d}));
        }
        let text = json!({"version": 1, "keys": keys, "notified": self.notified}).to_string();
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }
}

/// A card's monthly limit in bytes (0: none) and whether reaching it stops the card
pub fn limit_of(inbound: &Value) -> (f64, bool) {
    let gb = inbound["limit_gb"].as_f64().unwrap_or(0.0).max(0.0);
    (gb * 1024.0 * 1024.0 * 1024.0, inbound["limit_action"] == json!("stop"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_totals_and_file() {
        let mut u = Usage::default();
        let t = 1_800_000_000; // a fixed moment
        u.add("c", 100.0, 1000.0, t);
        u.add("c", 1.0, 2.0, t - 120);
        u.add("c", 5.0, 5.0, t - 3 * 86400);
        u.add("c", 0.0, 0.0, t); // nothing: no bucket
        let h = u.series("c", "hour", t);
        assert_eq!(h.len(), 60);
        assert_eq!(h[59], [100.0, 1000.0]);
        assert_eq!(h[57], [1.0, 2.0]);
        let m = u.series("c", "month", t);
        assert_eq!(m.len(), 30);
        assert_eq!(m[29][1] + m[28][1] + m[27][1] + m[26][1], 1007.0);
        let month = &local_day(t)[..7];
        let today = local_day(t);
        assert_eq!(u.total("c", &today), [101.0, 1002.0]);
        assert!(u.total("c", month)[0] >= 101.0);
        // kept across a restart
        let dir = std::env::temp_dir().join(format!("pd-usage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("usage.json");
        u.notified.insert("c".into(), month.into());
        u.save(&p).unwrap();
        let back = Usage::load(&p);
        assert_eq!(back.series("c", "day", t), u.series("c", "day", t));
        assert_eq!(back.notified["c"], month);
        // old minutes go; a key no longer wanted goes
        u.trim(t + 3 * 3600, &|k| k != "gone");
        assert!(u.series("c", "hour", t).iter().all(|v| *v == [0.0, 0.0]));
        u.add("gone", 1.0, 1.0, t);
        u.trim(t, &|k| k != "gone");
        assert!(!u.keys.contains_key("gone"));
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(limit_of(&json!({"limit_gb": 2, "limit_action": "stop"})), (2.0 * 1073741824.0, true));
    }
}
