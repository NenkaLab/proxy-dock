//! What the window keeps between runs, pure: its place, keep-on-top and how see-through it is. The "rust" entry of
//! window.json, as the Slint window reads and writes it; whatever else is in the file stays.

use serde_json::{Map, Value, json};

/// the most see-through it gets
pub const LEAST: f32 = 0.3;
/// the mouse makes a see-through window opaque in about this many steps
const STEPS: f32 = 5.0;

/// the window's normal place on the screens (physical pixels), and whether it fills one
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub maximized: bool,
}

impl Place {
    pub fn json(&self) -> Value {
        json!({"left": self.left, "top": self.top, "right": self.right, "bottom": self.bottom,
            "maximized": self.maximized})
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Saved {
    pub place: Option<Place>,
    pub pinned: bool,
    /// LEAST to 1
    pub opacity: f32,
    pub opaque_hover: bool,
    /// long log lines are wrapped (else scrolled sideways)
    pub log_wrap: bool,
}

impl Default for Saved {
    fn default() -> Self {
        Self { place: None, pinned: false, opacity: 1.0, opaque_hover: false, log_wrap: false }
    }
}

/// `v` as an opacity the window can have, in whole percents.
pub fn opacity(v: f32) -> f32 {
    if v.is_finite() { (v.clamp(LEAST, 1.0) * 100.0).round() / 100.0 } else { 1.0 }
}

/// What `text` (window.json; anything) says.
pub fn read(text: &str) -> Saved {
    let v = serde_json::from_str::<Value>(text).map(|v| v["rust"].clone()).unwrap_or(Value::Null);
    let n = |k: &str| v[k].as_i64().and_then(|n| i32::try_from(n).ok());
    let on = |k: &str| v[k] == json!(true);
    let place = || {
        let (left, top, right, bottom) = (n("left")?, n("top")?, n("right")?, n("bottom")?);
        // (no smaller than anything it can have been)
        let fits = right.checked_sub(left)? >= 200 && bottom.checked_sub(top)? >= 150;
        fits.then_some(Place { left, top, right, bottom, maximized: on("maximized") })
    };
    Saved {
        place: place(),
        pinned: on("pinned"),
        opacity: opacity(v["opacity"].as_f64().unwrap_or(1.0) as f32),
        opaque_hover: on("opaque_hover"),
        log_wrap: on("log_wrap"),
    }
}

/// `text` (window.json as it is now) with `changes` in the window's entry.
pub fn write(text: &str, changes: &Map<String, Value>) -> String {
    let mut all: Map<String, Value> = serde_json::from_str(text).unwrap_or_default();
    let mut entry = all.get("rust").and_then(Value::as_object).cloned().unwrap_or_default();
    entry.extend(changes.clone());
    all.insert("rust".into(), Value::Object(entry));
    Value::Object(all).to_string()
}

/// The next step from `now` for a window set to `base`: fully opaque with the mouse over it, but not while the
/// value is being chosen (`setting`: it shows what is chosen). None: it is there.
pub fn toward(now: f32, base: f32, over: bool, setting: bool) -> Option<f32> {
    let to = if over && !setting { 1.0 } else { base };
    let step = (1.0 - base).max(0.05) / STEPS;
    match to - now {
        d if d.abs() < 0.001 => None,
        d if d > 0.0 => Some((now + step).min(to)),
        _ => Some((now - step).max(to)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_it_kept_comes_back_and_the_rest_of_the_file_stays() {
        let old = r#"{"geometry": "AbC=", "rust": {"left": 1, "other": "x", "opacity": 0.8}}"#;
        assert_eq!(read(old), Saved { opacity: 0.8, ..Default::default() });
        let place = Place { left: -1200, top: 40, right: 0, bottom: 800, maximized: true };
        let mut changes = place.json().as_object().unwrap().clone();
        changes.insert("pinned".into(), json!(true));
        changes.insert("log_wrap".into(), json!(true));
        let new = write(old, &changes);
        assert_eq!(
            read(&new),
            Saved { place: Some(place), pinned: true, opacity: 0.8, opaque_hover: false, log_wrap: true }
        );
        let v: Value = serde_json::from_str(&new).unwrap();
        assert_eq!((&v["geometry"], &v["rust"]["other"]), (&json!("AbC="), &json!("x")));
    }

    #[test]
    fn a_file_that_makes_no_sense_is_a_plain_window() {
        for text in
            ["", "nonsense", "[]", r#"{"rust": 3}"#, r#"{"rust": {"left": 0, "top": 0, "right": 9, "bottom": 9}}"#]
        {
            assert_eq!(read(text), Saved::default(), "{text}");
        }
        assert!(read(&write("nonsense", json!({"pinned": true}).as_object().unwrap())).pinned);
        // (never so see-through that it is lost)
        assert_eq!(read(r#"{"rust": {"opacity": 0.01}}"#).opacity, LEAST);
        assert_eq!(opacity(f32::NAN), 1.0);
    }

    #[test]
    fn the_mouse_makes_it_opaque_and_it_goes_back() {
        let run = |mut now: f32, over: bool, setting: bool| {
            let mut steps = 0;
            while let Some(next) = toward(now, 0.5, over, setting) {
                now = next;
                steps += 1;
                assert!(steps < 20);
            }
            (now, steps)
        };
        assert_eq!(run(0.5, true, false), (1.0, 5));
        assert_eq!(run(1.0, false, false), (0.5, 5));
        assert_eq!(run(1.0, true, true).0, 0.5);
        // (just made more see-through: it starts from what was)
        assert_eq!(run(0.9, false, false).0, 0.5);
    }
}
