//! Schedules: on chosen days, a card starts and stops, an IF switch turns on and off, a hand-picked group changes
//! member, at set times. Kept on the block as `schedule`: {"days": "all" | "weekdays" | "weekend", "on": "HH:MM",
//! "off": "HH:MM"} (cards, switches) or {"days", "slots": "HH:MM name, HH:MM name"} (groups).

use crate::graph;
use serde_json::{Map, Value, json};

type Obj = Map<String, Value>;

pub const DAYS: [&str; 3] = ["all", "weekdays", "weekend"];

/// What a schedule does at a minute
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Card { id: String, start: bool },
    Switch { id: String, on: bool },
    Member { group: String, member: String },
}

/// "8:05" / "08:05" -> minutes of the day
pub fn minute_of(t: &str) -> Option<u32> {
    let (h, m) = t.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// whether `days` covers weekday `wd` (0 = Monday ... 6 = Sunday)
fn on_day(days: &str, wd: u32) -> bool {
    match days {
        "all" => true,
        "weekdays" => wd < 5,
        "weekend" => wd >= 5,
        _ => false,
    }
}

/// a block's schedule, kept only with known days and valid times ("" where not set); None = no schedule
pub fn validate(raw: Option<&Value>) -> Option<Value> {
    let r = raw?.as_object()?;
    let days = r.get("days").and_then(Value::as_str).filter(|d| DAYS.contains(d))?;
    let mut s = json!({"days": days});
    for k in ["on", "off", "slots"] {
        if let Some(v) = r.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
            s[k] = json!(v);
        }
    }
    Some(s)
}

/// "08:00 Work, 18:30 Home" -> [(480, "Work"), (1110, "Home")]; errors name the bad piece
pub fn slots(text: &str) -> Result<Vec<(u32, String)>, String> {
    let mut out = vec![];
    for piece in text.split([',', ';', '\n']).map(str::trim).filter(|p| !p.is_empty()) {
        let (t, name) = piece.split_once(char::is_whitespace).ok_or_else(|| piece.to_string())?;
        let m = minute_of(t).ok_or_else(|| piece.to_string())?;
        out.push((m, name.trim().to_string()));
    }
    Ok(out)
}

/// Problems with a block's schedule, for the editor: times that are not HH:MM, members that do not exist
pub fn errors(g: &Obj, node: &Value) -> Vec<String> {
    use crate::i18n::tr;
    let s = &node["schedule"];
    if !s["days"].as_str().is_some_and(|d| DAYS.contains(&d)) {
        return vec![];
    }
    let mut errs = vec![];
    for k in ["on", "off"] {
        if let Some(t) = s[k].as_str().filter(|t| !t.trim().is_empty())
            && minute_of(t).is_none()
        {
            errs.push(tr("Not a time (HH:MM): {value}").replace("{value}", t));
        }
    }
    if let Some(text) = s["slots"].as_str() {
        match slots(text) {
            Err(bad) => errs.push(tr("Not 'HH:MM member': {value}").replace("{value}", &bad)),
            Ok(list) => {
                for (_, name) in list {
                    if member_id(g, node, &name).is_none() {
                        errs.push(tr("Not a member of this group: {value}").replace("{value}", &name));
                    }
                }
            }
        }
    }
    errs
}

/// a group member by its name
fn member_id(g: &Obj, group: &Value, name: &str) -> Option<String> {
    group["members"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .find_map(|m| graph::find(g, m).filter(|(_, n)| n["name"].as_str() == Some(name)).map(|_| m.to_string()))
}

/// What every schedule does at minute `minute` of weekday `wd`
pub fn due(g: &Obj, wd: u32, minute: u32) -> Vec<Action> {
    let mut out = vec![];
    let at = |s: &Value, k: &str| s[k].as_str().and_then(minute_of) == Some(minute);
    for (list, kind) in [("inbounds", "card"), ("routers", "switch"), ("outbounds", "group")] {
        for n in g.get(list).and_then(Value::as_array).into_iter().flatten() {
            let s = &n["schedule"];
            if !s["days"].as_str().is_some_and(|d| on_day(d, wd)) {
                continue;
            }
            let id = n["id"].as_str().unwrap_or("").to_string();
            match kind {
                "card" => {
                    for (k, start) in [("on", true), ("off", false)] {
                        if at(s, k) {
                            out.push(Action::Card { id: id.clone(), start });
                        }
                    }
                }
                "switch" if n["switch"] == json!(true) => {
                    for (k, on) in [("on", true), ("off", false)] {
                        if at(s, k) {
                            out.push(Action::Switch { id: id.clone(), on });
                        }
                    }
                }
                "group" if n["outbound"]["group_mode"] == json!("select") => {
                    for (m, name) in s["slots"].as_str().and_then(|t| slots(t).ok()).unwrap_or_default() {
                        if m == minute
                            && let Some(member) = member_id(g, n, &name)
                        {
                            out.push(Action::Member { group: id.clone(), member });
                        }
                    }
                }
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_days() {
        assert_eq!(minute_of("8:05"), Some(485));
        assert_eq!(minute_of("24:00"), None);
        assert_eq!(
            slots("08:00 Work, 18:30 Home Wi-Fi").unwrap(),
            vec![(480, "Work".into()), (1110, "Home Wi-Fi".into())]
        );
        assert!(slots("8 Work").is_err());
        assert!(on_day("weekdays", 4) && !on_day("weekdays", 5) && on_day("weekend", 6));
        assert_eq!(validate(Some(&json!({"days": "never"}))), None);
        assert_eq!(
            validate(Some(&json!({"days": "all", "on": " 9:00 ", "off": ""}))),
            Some(json!({"days": "all", "on": "9:00"}))
        );
    }

    #[test]
    fn what_is_due() {
        let g = graph::validate(&json!({
            "inbounds": [{"id": "c", "name": "C", "inbound": {"type": "socks5", "port": 1080},
                          "schedule": {"days": "weekdays", "on": "09:00", "off": "18:00"}}],
            "routers": [{"id": "s", "name": "S", "style": "if", "switch": true,
                         "schedule": {"days": "all", "on": "22:00"}}],
            "outbounds": [
                {"id": "a", "name": "Work", "outbound": {"type": "direct"}},
                {"id": "b", "name": "Home", "outbound": {"type": "direct"}},
                {"id": "grp", "name": "G", "outbound": {"type": "group", "group_mode": "select"}, "members": ["a", "b"],
                 "schedule": {"days": "all", "slots": "09:00 Work, 18:00 Home"}},
            ],
        }));
        assert_eq!(
            due(&g, 0, 540),
            vec![
                Action::Card { id: "c".into(), start: true },
                Action::Member { group: "grp".into(), member: "a".into() }
            ]
        );
        // Saturday: the card's weekdays schedule rests
        assert_eq!(due(&g, 5, 540), vec![Action::Member { group: "grp".into(), member: "a".into() }]);
        assert_eq!(due(&g, 6, 1320), vec![Action::Switch { id: "s".into(), on: true }]);
        assert!(due(&g, 0, 541).is_empty());
        let grp = graph::find(&g, "grp").unwrap().1.clone();
        let mut bad = grp.clone();
        bad["schedule"]["slots"] = json!("09:00 Nobody");
        assert_eq!(errors(&g, &bad).len(), 1);
        assert!(errors(&g, &grp).is_empty());
    }
}
