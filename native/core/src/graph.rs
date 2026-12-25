//! Block graph (Python: `routedock/graph.py`): inbound, outbound, router (and IF) and pass-through blocks plus
//! the PC block. This part is `validate()` - normalizing a graph read from the settings file: every node gets
//! its defaults, broken links and loops are cut, wireless pairs get unique numbers.
//!
//! See the Python module's docstring for what each kind of block means. The JSON shape is the same.

use crate::config;
use crate::i18n::tr;
use crate::ids::new_id;
use crate::net::host_port;
use crate::py;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

/// end a chain (their servers dial out themselves)
pub const NO_VIA: [&str; 6] = ["direct", "hysteria2", "hysteria", "block", "subscription", "group"];
/// cannot be a group member
pub const NO_MEMBER: [&str; 2] = ["group", "block"];
/// ("source_ip_cidr": the client's address; "inbound": the cards the rule is for, by id - a card's own sing-box
/// gets only its rules, see `compile`)
/// ("rule_list": rule lists by URL or file path, see `singbox::rulesets`)
pub const MATCH_LISTS: [&str; 11] = [
    "domain",
    "domain_suffix",
    "domain_keyword",
    "ip_cidr",
    "port",
    "process_name",
    "geoip",
    "geosite",
    "source_ip_cidr",
    "inbound",
    "rule_list",
];
pub const LOWER_KEYS: [&str; 5] = ["domain", "domain_suffix", "domain_keyword", "geoip", "geosite"];
pub const MAX_LANES: usize = 24;
pub const MAX_GAP: i64 = 4;
pub const MAX_WIRELESS: i64 = 9999;

pub type Obj = Map<String, Value>;

pub fn empty() -> Obj {
    match json!({"inbounds": [], "outbounds": [], "routers": [], "relays": [],
                 "pc": {"inbound": null, "pos": [460, -200], "backup": null, "applied": false, "server": ""}})
    {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

/// a non-empty string (Python `isinstance(v, str) and v`)
fn text(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn id_or_new(v: Option<&Value>) -> String {
    text(v).unwrap_or_else(new_id)
}

fn opt(s: Option<String>) -> Value {
    s.map(Value::String).unwrap_or(Value::Null)
}

/// Python `isinstance(x, (int, float))` (bool counts) -> float
fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// Python `_pos`: a valid [x, y] becomes floats; otherwise the default exactly as given (ints stay ints)
fn pos(v: Option<&Value>, default: Value) -> Value {
    if let Some(Value::Array(a)) = v
        && a.len() == 2
        && let (Some(x), Some(y)) = (num(&a[0]), num(&a[1]))
    {
        return json!([x, y]);
    }
    default
}

/// Python `x + d` for a JSON number (int stays int)
fn plus(x: &Value, d: i64) -> Value {
    match x.as_i64() {
        Some(i) if !x.is_f64() => json!(i + d),
        _ => json!(x.as_f64().unwrap_or(0.0) + d as f64),
    }
}

fn name(v: Option<&Value>, default: impl FnOnce() -> String) -> String {
    match v {
        Some(Value::String(s)) if !py::strip(s).is_empty() => py::head(py::strip(s), 60),
        _ => default(),
    }
}

/// '#rrggbb' (lower case), 'oklch(L C H)' for a colour beyond sRGB (normalised, kept within Display P3; the Python
/// app reads it as no colour) or '' (no colour: the default)
pub fn valid_color(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) if s.chars().count() == 7 && s.starts_with('#') && py::int16_ok(&s[1..]) => {
            s.to_lowercase()
        }
        Some(Value::String(s)) if s.starts_with("oklch(") => {
            crate::colors::parse_color(s).map(crate::colors::store_color).unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// Python `type(v) is int` (not bool) within lo..=hi
fn int_in(v: Option<&Value>, lo: i64, hi: i64) -> Option<i64> {
    match v {
        Some(Value::Number(n)) if n.is_i64() || n.is_u64() => n.as_i64().filter(|x| (lo..=hi).contains(x)),
        _ => None,
    }
}

pub fn outbound_label(t: &str) -> String {
    match t {
        "direct" => "Direct".into(),
        "http" => tr("HTTP proxy"),
        "https" => tr("HTTPS proxy"),
        "socks4" => tr("SOCKS4 proxy"),
        "socks5" => tr("SOCKS5 proxy"),
        "shadowsocks" => tr("Shadowsocks tunnel"),
        "hysteria2" => tr("Hysteria2 tunnel"),
        "hysteria" => tr("Hysteria tunnel (v1)"),
        "wireguard" => tr("WireGuard tunnel"),
        "vless" => tr("VLESS tunnel"),
        "vmess" => tr("VMess tunnel"),
        "trojan" => tr("Trojan tunnel"),
        "anytls" => tr("AnyTLS tunnel"),
        "tuic" => tr("TUIC tunnel"),
        "ssh" => tr("SSH tunnel"),
        "subscription" => tr("Subscription"),
        "group" => tr("Group"),
        "block" => tr("Block"),
        other => other.into(),
    }
}

fn s<'a>(m: &'a Obj, k: &str) -> &'a str {
    m.get(k).and_then(Value::as_str).unwrap_or("")
}

pub fn default_outbound_name(ob: &Obj) -> String {
    match s(ob, "type") {
        "block" => tr("Block"),
        "subscription" => tr("Subscription"),
        "group" => tr("Group"),
        "direct" => {
            let wh = if !s(ob, "interface").is_empty() { s(ob, "interface") } else { s(ob, "bind") };
            if wh.is_empty() { "Direct".into() } else { format!("Direct ({wh})") }
        }
        t => {
            let label = outbound_label(t);
            if s(ob, "host").is_empty() {
                label
            } else {
                format!("{label} {}", host_port(s(ob, "host"), ob["port"].as_i64().unwrap_or(0)))
            }
        }
    }
}

pub fn validate_outbound_node(raw: &Value) -> Obj {
    let empty = Obj::new();
    let r = raw.as_object().unwrap_or(&empty);
    let ob = config::validate_outbound(r.get("outbound").unwrap_or(&Value::Null));
    let id = id_or_new(r.get("id"));
    let t = s(&ob, "type").to_string();
    let mut members: Vec<Value> = vec![];
    if t == "group"
        && let Some(Value::Array(ms)) = r.get("members")
    {
        for m in ms {
            if let Value::String(x) = m
                && !x.is_empty()
                && !members.contains(m)
            {
                members.push(Value::String(x.clone()));
            }
        }
    }
    let via = text(r.get("via")).filter(|_| !NO_VIA.contains(&t.as_str()));
    let mut n = Obj::new();
    n.insert("id".into(), json!(id));
    n.insert("name".into(), json!(name(r.get("name"), || default_outbound_name(&ob))));
    n.insert("outbound".into(), Value::Object(ob));
    n.insert("via".into(), opt(via));
    n.insert("members".into(), Value::Array(members));
    n.insert("pos".into(), pos(r.get("pos"), json!([0, 0])));
    n.insert("color".into(), json!(valid_color(r.get("color"))));
    if let Some(s) = crate::schedule::validate(r.get("schedule")) {
        n.insert("schedule".into(), s);
    }
    n
}

pub fn validate_inbound_node(raw: &Value) -> Obj {
    let empty = Obj::new();
    let r = raw.as_object().unwrap_or(&empty);
    let p = config::validate_proxy(raw);
    let mut n = Obj::new();
    for k in ["id", "name", "autostart", "auto_restart", "inbound", "overrides"] {
        n.insert(k.into(), p[k].clone());
    }
    n.insert("target".into(), opt(text(r.get("target"))));
    n.insert("pos".into(), pos(r.get("pos"), json!([0, 0])));
    n.insert("color".into(), json!(valid_color(r.get("color"))));
    // (key order as Python: inbound before overrides)
    let order = ["id", "name", "autostart", "auto_restart", "inbound", "overrides", "target", "pos", "color"];
    let mut out: Obj = order.iter().map(|k| (k.to_string(), n[*k].clone())).collect();
    if let Some(s) = crate::schedule::validate(r.get("schedule")) {
        out.insert("schedule".into(), s);
    }
    out
}

pub fn validate_match(raw: Option<&Value>) -> Obj {
    let empty = Obj::new();
    let r = raw.and_then(Value::as_object).unwrap_or(&empty);
    let mut m = Obj::new();
    for k in MATCH_LISTS {
        if let Some(Value::Array(v)) = r.get(k) {
            let mut items: Vec<String> = v
                .iter()
                .filter_map(|x| x.as_str().map(|t| py::strip(t).to_string()).filter(|t| !t.is_empty()))
                .collect();
            if LOWER_KEYS.contains(&k) {
                items = items.into_iter().map(|x| x.to_lowercase()).collect();
            }
            if !items.is_empty() {
                m.insert(k.into(), json!(items));
            }
        }
    }
    if r.get("ip_private") == Some(&Value::Bool(true)) {
        m.insert("ip_private".into(), json!(true));
    }
    m
}

pub fn validate_router_node(raw: &Value) -> Obj {
    let empty = Obj::new();
    let r = raw.as_object().unwrap_or(&empty);
    let mut rules: Vec<Obj> = vec![];
    let mut seen = HashSet::new();
    if let Some(Value::Array(items)) = r.get("rules") {
        for (i, x) in items.iter().enumerate() {
            let Value::Object(x) = x else { continue };
            let mut rid = id_or_new(x.get("id"));
            if seen.contains(&rid) {
                rid = new_id();
            }
            seen.insert(rid.clone());
            let mut rule = Obj::new();
            rule.insert("id".into(), json!(rid));
            rule.insert(
                "name".into(),
                json!(name(x.get("name"), || tr("Rule {n}").replace("{n}", &(i + 1).to_string()))),
            );
            rule.insert("match".into(), Value::Object(validate_match(x.get("match"))));
            rule.insert("target".into(), opt(text(x.get("target"))));
            rule.insert("color".into(), json!(valid_color(x.get("color"))));
            rules.push(rule);
        }
    }
    let style = if r.get("style") == Some(&json!("if")) { "if" } else { "router" };
    let mut color = valid_color(r.get("color"));
    let mut default_color = valid_color(r.get("default_color"));
    if style == "if" {
        rules.truncate(1);
        if rules.is_empty() {
            let mut rule = Obj::new();
            rule.insert("id".into(), json!(new_id()));
            rule.insert("name".into(), json!("IF"));
            rule.insert("match".into(), json!({}));
            rule.insert("target".into(), Value::Null);
            rule.insert("color".into(), json!(""));
            rules.push(rule);
        }
        if !color.is_empty() {
            if rules[0]["color"] == json!("") {
                rules[0].insert("color".into(), json!(color));
            }
            if default_color.is_empty() {
                default_color = color.clone();
            }
            color = String::new();
        }
    }
    let mut n = Obj::new();
    n.insert("id".into(), json!(id_or_new(r.get("id"))));
    n.insert("name".into(), json!(name(r.get("name"), || if style == "if" { "IF".into() } else { "Router".into() })));
    n.insert("style".into(), json!(style));
    n.insert("rules".into(), Value::Array(rules.into_iter().map(Value::Object).collect()));
    n.insert("switch".into(), json!(style == "if" && r.get("switch") == Some(&Value::Bool(true))));
    n.insert("switch_on".into(), json!(r.get("switch_on") == Some(&Value::Bool(true))));
    if let Some(s) = crate::schedule::validate(r.get("schedule")) {
        n.insert("schedule".into(), s);
    }
    n.insert("default".into(), opt(text(r.get("default"))));
    n.insert("pos".into(), pos(r.get("pos"), json!([0, 0])));
    n.insert("color".into(), json!(color));
    n.insert("default_color".into(), json!(default_color));
    n
}

fn lanes(items: Option<&Value>, key: &str) -> Vec<Obj> {
    let mut out = vec![];
    let mut seen = HashSet::new();
    let Some(Value::Array(items)) = items else { return out };
    for x in items.iter().take(MAX_LANES) {
        let Value::Object(x) = x else { continue };
        let mut lid = id_or_new(x.get("id"));
        if seen.contains(&lid) {
            lid = new_id();
        }
        seen.insert(lid.clone());
        let mut lane = Obj::new();
        lane.insert("id".into(), json!(lid));
        lane.insert("gap".into(), json!(int_in(x.get("gap"), 0, MAX_GAP).unwrap_or(0)));
        lane.insert(key.into(), opt(text(x.get(key))));
        out.push(lane);
    }
    out
}

pub fn new_lane(key: &str) -> Obj {
    let mut lane = Obj::new();
    lane.insert("id".into(), json!(new_id()));
    lane.insert("gap".into(), json!(0));
    lane.insert(key.into(), Value::Null);
    lane
}

fn valid_wireless_number(v: Option<&Value>) -> Option<i64> {
    int_in(v, 1, MAX_WIRELESS)
}

/// "#123" (1-4 digits) -> 123: the name a wireless pair had before 2.4.1
fn old_wireless_name(n: &str) -> Option<i64> {
    let d = n.strip_prefix('#')?;
    (!d.is_empty() && d.len() <= 4 && d.chars().all(|c| c.is_ascii_digit())).then(|| d.parse().unwrap())
}

pub fn validate_relay_node(raw: &Value) -> Obj {
    let empty = Obj::new();
    let r = raw.as_object().unwrap_or(&empty);
    let wireless = r.get("wireless") == Some(&Value::Bool(true));
    let routed = r.get("routed") == Some(&Value::Bool(true)) && !wireless;
    let mut ins = lanes(r.get("inputs"), "out");
    if ins.is_empty() {
        ins.push(new_lane("out"));
    }
    let mut outs = lanes(r.get("outputs"), "target");
    if outs.is_empty() {
        outs.push(new_lane("target"));
    }
    if wireless {
        ins.truncate(1);
        outs.truncate(1);
        ins[0].insert("gap".into(), json!(0));
        outs[0].insert("gap".into(), json!(0));
    }
    if routed {
        let out_ids: HashSet<Value> = outs.iter().map(|o| o["id"].clone()).collect();
        for i in ins.iter_mut() {
            if !out_ids.contains(&i["out"]) {
                i.insert("out".into(), Value::Null);
            }
        }
    } else {
        while outs.len() < ins.len() {
            outs.push(new_lane("target"));
        }
        outs.truncate(ins.len());
        for (i, o) in ins.iter_mut().zip(outs.iter_mut()) {
            o.insert("gap".into(), i["gap"].clone());
            i.insert("out".into(), o["id"].clone());
        }
    }
    let mut n = Obj::new();
    n.insert("id".into(), json!(id_or_new(r.get("id"))));
    let dns = !wireless && r.get("dns").is_some_and(Value::is_object);
    n.insert(
        "name".into(),
        json!(name(r.get("name"), || if wireless {
            tr("Wireless in")
        } else if dns {
            "DNS".to_string()
        } else {
            tr("Pass-through")
        })),
    );
    n.insert("routed".into(), json!(routed));
    n.insert("inputs".into(), Value::Null);
    n.insert("outputs".into(), Value::Null);
    let p = pos(r.get("pos"), json!([0, 0]));
    n.insert("pos".into(), p.clone());
    n.insert("color".into(), json!(""));
    n.insert("wireless".into(), json!(wireless));
    if wireless {
        let mut number = r.get("number").cloned();
        if let Some(old) = old_wireless_name(s(&n, "name")) {
            n.insert("name".into(), json!(tr("Wireless in")));
            if valid_wireless_number(number.as_ref()).is_none() {
                number = Some(json!(old));
            }
        }
        n.insert("number".into(), json!(valid_wireless_number(number.as_ref()).unwrap_or(0)));
        n.insert("name_out".into(), json!(name(r.get("name_out"), || tr("Wireless out"))));
        n.insert("pos_out".into(), pos(r.get("pos_out"), json!([plus(&p[0], 300), plus(&p[1], 120)])));
        let broken = match r.get("broken") {
            Some(Value::String(b)) if b == "in" || b == "out" => Value::String(b.clone()),
            _ => Value::Null,
        };
        if !broken.is_null() {
            ins[0].insert("out".into(), Value::Null);
            outs[0].insert("target".into(), Value::Null);
        }
        n.insert("broken".into(), broken);
    }
    n.insert("inputs".into(), Value::Array(ins.into_iter().map(Value::Object).collect()));
    n.insert("outputs".into(), Value::Array(outs.into_iter().map(Value::Object).collect()));
    if dns {
        n.insert("dns".into(), crate::dns::validate(&r["dns"]));
    }
    n
}

/// a DNS block (a pass-through with DNS settings)
pub fn is_dns(n: &Value) -> bool {
    n.get("dns").is_some_and(Value::is_object)
}

/// The DNS block a card's traffic passes right after leaving it, from the card's target `tid`: through
/// pass-through lanes only (a DNS block behind a router or an outbound changes nothing).
pub fn dns_of<'a>(g: &'a Obj, tid: Option<&str>) -> Option<&'a Value> {
    let mut lane_of: HashMap<&str, (&Value, Option<&str>)> = HashMap::new();
    for r in list(g, "relays") {
        if r.get("broken").is_some_and(crate::secret::truthy) {
            continue;
        }
        let outs: HashMap<&str, Option<&str>> = r["outputs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| Some((o["id"].as_str()?, o["target"].as_str())))
            .collect();
        for i in r["inputs"].as_array().into_iter().flatten() {
            if let Some(id) = i["id"].as_str() {
                lane_of.insert(id, (r, i["out"].as_str().and_then(|o| outs.get(o).copied().flatten())));
            }
        }
    }
    let mut cur = tid;
    let mut seen = HashSet::new();
    while let Some(t) = cur {
        let (r, next) = lane_of.get(t)?;
        if is_dns(r) {
            return Some(r);
        }
        if !seen.insert(t) {
            return None;
        }
        cur = *next;
    }
    None
}

/// the cards (ids) whose lookups DNS block `rid` answers
pub fn dns_cards(g: &Obj, rid: &str) -> Vec<String> {
    list(g, "inbounds")
        .iter()
        .filter(|n| dns_of(g, n["target"].as_str()).is_some_and(|r| r["id"].as_str() == Some(rid)))
        .filter_map(|n| n["id"].as_str().map(String::from))
        .collect()
}

/// A DNS block's settings for a compiled card: each server's outbound block resolved (its via chain), the block's
/// id and name.
fn compiled_dns(g: &Obj, r: &Value) -> Value {
    let mut d = r["dns"].clone();
    for s in d["servers"].as_array_mut().into_iter().flatten() {
        let ob = match s["via"].as_str().and_then(|v| find(g, v)) {
            Some(("outbound", n)) => resolve_outbound(g, n["id"].as_str().unwrap_or("")),
            _ => Value::Null,
        };
        s["outbound"] = ob;
    }
    d["block"] = r["id"].clone();
    d["name"] = r["name"].clone();
    d
}

// --- lookups over a validated graph ---

fn list<'a>(g: &'a Obj, key: &str) -> &'a [Value] {
    g.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// Input lane id -> output lane id it is wired to, output lane id -> its target. A broken wireless pair takes
/// no links (its inputs are left out).
pub struct LaneIndex {
    ins: HashMap<String, Option<String>>,
    outs: HashMap<String, Option<String>>,
}

pub fn lane_index(g: &Obj) -> LaneIndex {
    let mut ins = HashMap::new();
    let mut outs = HashMap::new();
    for r in list(g, "relays") {
        let broken = r.get("broken").is_some_and(crate::secret::truthy);
        for x in r["inputs"].as_array().unwrap() {
            if !broken {
                ins.insert(s(x.as_object().unwrap(), "id").to_string(), x["out"].as_str().map(String::from));
            }
        }
        for x in r["outputs"].as_array().unwrap() {
            outs.insert(s(x.as_object().unwrap(), "id").to_string(), x["target"].as_str().map(String::from));
        }
    }
    LaneIndex { ins, outs }
}

impl LaneIndex {
    pub fn is_input(&self, id: &str) -> bool {
        self.ins.contains_key(id)
    }

    /// (block id at the end of the pass-through lanes from tid or None, true if they loop)
    fn walk(&self, tid: Option<&str>) -> (Option<String>, bool) {
        let mut tid = tid.map(String::from);
        let mut seen = HashSet::new();
        while let Some(t) = tid.clone().filter(|t| self.ins.contains_key(t)) {
            if !seen.insert(t.clone()) {
                return (None, true);
            }
            tid = self.ins[&t].as_ref().and_then(|o| self.outs.get(o)).and_then(|x| x.clone());
        }
        (tid, false)
    }

    /// where a link to tid really goes: through pass-through lanes to the block behind them
    pub fn follow(&self, tid: Option<&str>) -> Option<String> {
        self.walk(tid).0
    }

    pub fn lane_loop(&self, tid: &str) -> bool {
        self.walk(Some(tid)).1
    }
}

/// (rule id or "default", target id) for every link out of router r
pub fn router_targets(r: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = r["rules"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x["target"].as_str().map(|t| (x["id"].as_str().unwrap().to_string(), t.to_string())))
        .collect();
    if let Some(d) = r["default"].as_str() {
        out.push(("default".into(), d.to_string()));
    }
    out
}

/// true if following router links from router rid comes back to it
pub fn router_loop(g: &Obj, rid: &str) -> bool {
    let routers: HashMap<&str, &Value> = list(g, "routers").iter().map(|r| (r["id"].as_str().unwrap(), r)).collect();
    let idx = lane_index(g);
    let mut stack: Vec<Option<String>> = match routers.get(rid) {
        Some(r) => router_targets(r).iter().map(|(_, t)| idx.follow(Some(t))).collect(),
        None => vec![],
    };
    let mut seen = HashSet::new();
    while let Some(cur) = stack.pop() {
        let Some(cur) = cur else { continue };
        if cur == rid {
            return true;
        }
        if seen.contains(&cur) || !routers.contains_key(cur.as_str()) {
            continue;
        }
        seen.insert(cur.clone());
        stack.extend(router_targets(routers[cur.as_str()]).iter().map(|(_, t)| idx.follow(Some(t))));
    }
    false
}

/// ("inbound" | "outbound" | "router" | "relay", node); pass-through lane ids are not blocks
pub fn find<'a>(g: &'a Obj, nid: &str) -> Option<(&'static str, &'a Value)> {
    for (key, kind) in [("inbounds", "inbound"), ("outbounds", "outbound"), ("routers", "router"), ("relays", "relay")]
    {
        if let Some(n) = list(g, key).iter().find(|n| n["id"].as_str() == Some(nid)) {
            return Some((kind, n));
        }
    }
    None
}

/// true if following the via links from outbound nid comes back to it
pub fn via_loop(g: &Obj, nid: &str) -> bool {
    let mut seen = HashSet::new();
    let mut cur = Some(nid.to_string());
    while let Some(c) = cur {
        if !seen.insert(c.clone()) {
            return true;
        }
        cur = find(g, &c).and_then(|(_, n)| n.get("via")).and_then(Value::as_str).map(String::from);
    }
    false
}

/// the smallest number no wireless pair uses yet
pub fn next_wireless_number(g: &Obj) -> i64 {
    let used: HashSet<i64> = list(g, "relays")
        .iter()
        .filter(|r| r["wireless"] == json!(true))
        .filter_map(|r| r["number"].as_i64())
        .collect();
    let mut i = 1;
    while used.contains(&i) {
        i += 1;
    }
    i
}

fn arr_mut<'a>(g: &'a mut Obj, key: &str) -> &'a mut Vec<Value> {
    g.get_mut(key).unwrap().as_array_mut().unwrap()
}

fn ids_of(g: &Obj, key: &str) -> HashSet<String> {
    list(g, key).iter().map(|n| n["id"].as_str().unwrap().to_string()).collect()
}

fn keep(target: &Value, allowed: &HashSet<String>, own: Option<&str>) -> bool {
    target.as_str().is_some_and(|t| allowed.contains(t) && Some(t) != own)
}

/// A graph as read from the settings file -> a valid graph (Python `graph.validate`).
pub fn validate(raw: &Value) -> Obj {
    let empty_obj = Obj::new();
    let r = raw.as_object().unwrap_or(&empty_obj);
    let mut g = empty();
    let mut seen: HashSet<String> = HashSet::new();
    let items = |k: &str| r.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    for item in items("outbounds") {
        let n = validate_outbound_node(&item);
        if seen.insert(s(&n, "id").to_string()) {
            arr_mut(&mut g, "outbounds").push(Value::Object(n));
        }
    }
    for item in items("inbounds") {
        let n = validate_inbound_node(&item);
        if seen.insert(s(&n, "id").to_string()) {
            arr_mut(&mut g, "inbounds").push(Value::Object(n));
        }
    }
    for item in items("routers") {
        let n = validate_router_node(&item);
        if seen.insert(s(&n, "id").to_string()) {
            arr_mut(&mut g, "routers").push(Value::Object(n));
        }
    }
    for item in items("relays") {
        let n = validate_relay_node(&item);
        let lane_ids: Vec<String> = n["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .chain(n["outputs"].as_array().unwrap())
            .map(|x| x["id"].as_str().unwrap().to_string())
            .collect();
        let id = s(&n, "id").to_string();
        if !seen.contains(&id) && !lane_ids.iter().any(|l| seen.contains(l)) {
            seen.insert(id);
            seen.extend(lane_ids);
            arr_mut(&mut g, "relays").push(Value::Object(n));
        }
    }
    // wireless pair numbers: unique, missing ones get a free number
    let mut used = HashSet::new();
    for r in arr_mut(&mut g, "relays") {
        if r["wireless"] == json!(true) {
            let num = r["number"].as_i64().unwrap();
            if used.contains(&num) {
                r["number"] = json!(0);
            }
            used.insert(r["number"].as_i64().unwrap());
        }
    }
    for i in 0..list(&g, "relays").len() {
        let r = &list(&g, "relays")[i];
        if r["wireless"] == json!(true) && r["number"] == json!(0) {
            let n = next_wireless_number(&g);
            arr_mut(&mut g, "relays")[i]["number"] = json!(n);
        }
    }
    // a rule's cards as typed (names) become ids, so renaming a card keeps its rules
    let cards: Vec<(String, String)> = list(&g, "inbounds")
        .iter()
        .map(|n| (n["id"].as_str().unwrap_or("").to_string(), n["name"].as_str().unwrap_or("").to_lowercase()))
        .collect();
    for r in arr_mut(&mut g, "routers") {
        for rule in r["rules"].as_array_mut().into_iter().flatten() {
            // (indexing would put an empty "inbound" into a rule without conditions: it would take everything then)
            if let Some(a) = rule["match"].get_mut("inbound").and_then(Value::as_array_mut) {
                for x in a.iter_mut() {
                    let t = x.as_str().unwrap_or("").to_string();
                    if !cards.iter().any(|c| c.0 == t)
                        && let Some(c) = cards.iter().find(|c| c.1 == t.to_lowercase())
                    {
                        *x = json!(c.0);
                    }
                }
            }
        }
    }
    let lanes_in: HashSet<String> = lane_index(&g).ins.keys().cloned().collect();
    let mut ids = ids_of(&g, "inbounds");
    ids.extend(ids_of(&g, "outbounds"));
    ids.extend(ids_of(&g, "routers"));
    let ids_lanes: HashSet<String> = ids.union(&lanes_in).cloned().collect();
    for n in arr_mut(&mut g, "inbounds") {
        let own = n["id"].as_str().map(String::from);
        if !keep(&n["target"], &ids_lanes, own.as_deref()) {
            n["target"] = Value::Null;
        }
    }
    let mut rule_ids = ids_of(&g, "outbounds");
    rule_ids.extend(ids_of(&g, "routers"));
    let router_ids = ids_of(&g, "routers");
    let rule_lanes: HashSet<String> = rule_ids.union(&lanes_in).cloned().collect();
    // lanes lead on to outbound blocks, routers or other lanes
    for r in arr_mut(&mut g, "relays") {
        for x in r["outputs"].as_array_mut().unwrap() {
            if !keep(&x["target"], &rule_lanes, None) {
                x["target"] = Value::Null;
            }
        }
    }
    // lanes going round in a circle cannot be used: cut them (one at a time, in order)
    let n_relays = list(&g, "relays").len();
    for ri in 0..n_relays {
        let n_out = list(&g, "relays")[ri]["outputs"].as_array().unwrap().len();
        for oi in 0..n_out {
            let target = list(&g, "relays")[ri]["outputs"][oi]["target"].as_str().map(String::from);
            if let Some(t) = target
                && lanes_in.contains(&t)
                && lane_index(&g).lane_loop(&t)
            {
                arr_mut(&mut g, "relays")[ri]["outputs"][oi]["target"] = Value::Null;
            }
        }
    }
    // router links go to outbound blocks, other routers or lanes
    for r in arr_mut(&mut g, "routers") {
        let own = r["id"].as_str().unwrap().to_string();
        for x in r["rules"].as_array_mut().unwrap() {
            if !keep(&x["target"], &rule_lanes, Some(&own)) {
                x["target"] = Value::Null;
            }
        }
        if !keep(&r["default"], &rule_lanes, Some(&own)) {
            r["default"] = Value::Null;
        }
    }
    // a router loop cannot be used: cut it (the last link of the router that leads to a router)
    for ri in 0..list(&g, "routers").len() {
        loop {
            let rid = list(&g, "routers")[ri]["id"].as_str().unwrap().to_string();
            if !router_loop(&g, &rid) {
                break;
            }
            let idx = lane_index(&g);
            let key = router_targets(&list(&g, "routers")[ri])
                .into_iter()
                .rev()
                .find(|(_, t)| idx.follow(Some(t)).is_some_and(|f| router_ids.contains(&f)))
                .map(|(k, _)| k)
                .expect("a router loop has a link to a router");
            let r = &mut arr_mut(&mut g, "routers")[ri];
            if key == "default" {
                r["default"] = Value::Null;
            } else {
                for x in r["rules"].as_array_mut().unwrap() {
                    if x["id"] == json!(key) {
                        x["target"] = Value::Null;
                        break;
                    }
                }
            }
        }
    }
    let out_ids = ids_of(&g, "outbounds");
    for n in arr_mut(&mut g, "outbounds") {
        let own = n["id"].as_str().map(String::from);
        if !keep(&n["via"], &out_ids, own.as_deref()) {
            n["via"] = Value::Null;
        }
    }
    // a via loop cannot be used: cut it
    for i in 0..list(&g, "outbounds").len() {
        let id = list(&g, "outbounds")[i]["id"].as_str().unwrap().to_string();
        if via_loop(&g, &id) {
            arr_mut(&mut g, "outbounds")[i]["via"] = Value::Null;
        }
    }
    // nothing goes through a group; members are plain outbound blocks
    let types: HashMap<String, String> = list(&g, "outbounds")
        .iter()
        .map(|n| (n["id"].as_str().unwrap().to_string(), n["outbound"]["type"].as_str().unwrap().to_string()))
        .collect();
    for n in arr_mut(&mut g, "outbounds") {
        if n["via"].as_str().is_some_and(|v| types[v] == "group") {
            n["via"] = Value::Null;
        }
        let own = n["id"].as_str().unwrap().to_string();
        let members: Vec<Value> = n["members"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| {
                let m = m.as_str().unwrap();
                types.get(m).is_some_and(|t| !NO_MEMBER.contains(&t.as_str())) && m != own
            })
            .cloned()
            .collect();
        n["members"] = Value::Array(members);
    }
    // the PC block
    let pc_empty = Value::Object(Obj::new());
    let pc = r.get("pc").filter(|v| v.is_object()).unwrap_or(&pc_empty);
    let inbound_ids = ids_of(&g, "inbounds");
    let gpc = g.get_mut("pc").unwrap();
    let default_pos = gpc["pos"].clone();
    gpc["pos"] = pos(pc.get("pos"), default_pos);
    if let Some(Value::String(i)) = pc.get("inbound")
        && inbound_ids.contains(i)
    {
        gpc["inbound"] = json!(i);
    }
    if let Some(Value::Object(b)) = pc.get("backup") {
        let kept: Obj = b
            .iter()
            .filter(|(_, v)| match v {
                Value::Null | Value::String(_) | Value::Bool(_) => true,
                Value::Number(n) => n.is_i64() || n.is_u64(),
                _ => false,
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        gpc["backup"] = Value::Object(kept);
    }
    gpc["applied"] = json!(pc.get("applied") == Some(&Value::Bool(true)));
    gpc["server"] = json!(pc.get("server").and_then(Value::as_str).unwrap_or(""));
    // canvas groups (Rust app only; Python ignores the key): kept only when there are any
    if let Some(groups) = r.get("groups").and_then(Value::as_array) {
        g.insert("groups".into(), Value::Array(groups.clone()));
        clean_groups(&mut g);
    }
    // block fill colours (Rust app only, like groups): {canvas key: colour}
    if let Some(fills) = r.get("fills").and_then(Value::as_object) {
        g.insert("fills".into(), Value::Object(fills.clone()));
        clean_fills(&mut g);
    }
    // pass-through boxes (Rust app only): lane names {lane id: name}, the folded ones [relay id]
    for k in ["lane_names", "relays_folded", "lane_colors"] {
        if let Some(v) = r.get(k) {
            g.insert(k.into(), v.clone());
        }
    }
    clean_relay_ui(&mut g);
    // how links are drawn (Rust app only): the board's shape, and links' own with the points they bend at
    for k in ["line_shape", "lines"] {
        if let Some(v) = r.get(k) {
            g.insert(k.into(), v.clone());
        }
    }
    crate::lines::clean(&mut g);
    // canvas notes (Rust app only): [{id, x, y, text}]
    if let Some(notes) = r.get("notes").and_then(Value::as_array) {
        let kept: Vec<Value> = notes.iter().filter_map(clean_note).collect();
        if !kept.is_empty() {
            g.insert("notes".into(), Value::Array(kept));
        }
    }
    g
}

/// a canvas note as kept: an id, a place, text (at most 4000 characters); None when it has no id
pub fn clean_note(n: &Value) -> Option<Value> {
    let id = n["id"].as_str().filter(|s| !s.is_empty() && s.len() <= 64)?;
    let num = |k: &str| n[k].as_f64().filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-100_000.0, 100_000.0);
    let text: String = n["text"].as_str().unwrap_or("").chars().take(4000).collect();
    Some(json!({"id": id, "x": num("x"), "y": num("y"), "text": text}))
}

/// Pass-through lane names {lane id: name} and folded pass-throughs [relay id]: lanes and blocks that are gone
/// and empty names are dropped; none = no key.
pub fn clean_relay_ui(g: &mut Obj) {
    let relays: Vec<Value> = list(g, "relays").iter().filter(|r| r["wireless"] != json!(true)).cloned().collect();
    let lanes: HashSet<String> = relays
        .iter()
        .flat_map(|r| ["inputs", "outputs"].map(|s| r[s].as_array().cloned().unwrap_or_default()))
        .flatten()
        .filter_map(|l| l["id"].as_str().map(String::from))
        .collect();
    let names: Obj = g
        .get("lane_names")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(k, _)| lanes.contains(k.as_str()))
        .filter_map(|(k, v)| {
            let name = crate::py::head(crate::py::strip(v.as_str()?), 40);
            (!name.is_empty()).then(|| (k.clone(), json!(name)))
        })
        .collect();
    if names.is_empty() {
        g.remove("lane_names");
    } else {
        g.insert("lane_names".into(), Value::Object(names));
    }
    // a lane's own wire colour (output lanes)
    let colors: Obj = g
        .get("lane_colors")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(k, _)| lanes.contains(k.as_str()))
        .map(|(k, v)| (k.clone(), json!(valid_color(Some(v)))))
        .filter(|(_, v)| v != &json!(""))
        .collect();
    if colors.is_empty() {
        g.remove("lane_colors");
    } else {
        g.insert("lane_colors".into(), Value::Object(colors));
    }
    let ids: HashSet<&str> = relays.iter().filter_map(|r| r["id"].as_str()).collect();
    let mut seen = HashSet::new();
    let folded: Vec<Value> = g
        .get("relays_folded")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|id| ids.contains(id) && seen.insert(id.to_string()))
        .map(|id| json!(id))
        .collect();
    if folded.is_empty() {
        g.remove("relays_folded");
    } else {
        g.insert("relays_folded".into(), Value::Array(folded));
    }
}

/// Block fill colours {canvas key: colour}: blocks that are gone and empty colours are dropped; none = no key.
pub fn clean_fills(g: &mut Obj) {
    let Some(raw) = g.get("fills").and_then(Value::as_object).cloned() else { return };
    let keys = canvas_keys(g);
    let out: Obj = raw
        .iter()
        .filter(|(k, _)| keys.contains(k.as_str()))
        .map(|(k, v)| (k.clone(), json!(valid_color(Some(v)))))
        .filter(|(_, v)| v != &json!(""))
        .collect();
    if out.is_empty() {
        g.remove("fills");
    } else {
        g.insert("fills".into(), Value::Object(out));
    }
}

/// The canvas keys a group can hold: blocks, the output half of a wireless pair ("<id>/out"), the PC block.
pub fn canvas_keys(g: &Obj) -> HashSet<String> {
    let mut keys: HashSet<String> =
        ["inbounds", "outbounds", "routers", "relays"].iter().flat_map(|k| ids_of(g, k)).collect();
    for r in list(g, "relays") {
        if r["wireless"] == json!(true) {
            keys.insert(format!("{}/out", r["id"].as_str().unwrap_or("")));
        }
    }
    keys.insert("pc".into());
    keys
}

/// Canvas groups as rows {id, name, color, members, collapsed, ports: {in, out}} (and `prefab`): members that are gone are
/// dropped (and a block is in one group only), a group left with none goes; no groups = no key. A port is a
/// pass-through with one lane (its outer end on the group's edge, its inner end inside), in one group only and
/// never a member.
pub fn clean_groups(g: &mut Obj) {
    let Some(raw) = g.get("groups").and_then(Value::as_array).cloned() else { return };
    let keys = canvas_keys(g);
    let lane1: HashSet<String> = list(g, "relays")
        .iter()
        .filter(|r| r["wireless"] != json!(true))
        .filter_map(|r| r["id"].as_str().map(String::from))
        .collect();
    let mut taken: HashSet<String> = HashSet::new();
    // ports first: a port relay is never also a member
    let mut ports_of: Vec<(Vec<Value>, Vec<Value>)> = vec![];
    for x in raw.iter() {
        let mut side = |k: &str| -> Vec<Value> {
            x["ports"][k]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|p| lane1.contains(*p) && taken.insert(p.to_string()))
                .map(|p| json!(p))
                .collect()
        };
        let i = side("in");
        let o = side("out");
        ports_of.push((i, o));
    }
    let mut out = vec![];
    for (x, (pin, pout)) in raw.iter().zip(ports_of).filter_map(|(x, p)| Some((x.as_object()?, p))) {
        let members: Vec<Value> = x
            .get("members")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|m| keys.contains(*m) && taken.insert(m.to_string()))
            .map(|m| json!(m))
            .collect();
        if members.is_empty() {
            continue;
        }
        let mut row = json!({
            "id": id_or_new(x.get("id")),
            "name": x.get("name").and_then(Value::as_str).map(|s| crate::py::head(crate::py::strip(s), 60)).unwrap_or_default(),
            "color": valid_color(x.get("color")),
            "members": members,
            "collapsed": x.get("collapsed") == Some(&json!(true)),
            "ports": {"in": pin, "out": pout},
        });
        // (a prefab's: which one, the version, and its blocks' ids there and here)
        if let Some(tag) = x.get("prefab").and_then(crate::prefabs::clean_tag) {
            row["prefab"] = tag;
        }
        out.push(row);
    }
    if out.is_empty() {
        g.remove("groups");
    } else {
        g.insert("groups".into(), Value::Array(out));
    }
}

// --- compile to runtime proxies ---

/// The graph with every link into a pass-through lane replaced by where the lanes lead (and no relays).
pub fn without_relays(g: &Obj) -> Obj {
    if list(g, "relays").is_empty() {
        return g.clone();
    }
    let idx = lane_index(g);
    let follow = |v: &Value| opt(idx.follow(v.as_str()));
    let mut out = g.clone();
    out.insert("relays".into(), json!([]));
    for n in arr_mut(&mut out, "inbounds") {
        n["target"] = follow(&n["target"]);
    }
    if let Some(Value::Array(routers)) = out.get_mut("routers") {
        for r in routers {
            r["default"] = follow(&r["default"]);
            for x in r["rules"].as_array_mut().unwrap() {
                x["target"] = follow(&x["target"]);
            }
        }
    }
    out
}

/// Outbound settings with the via chain nested in ob["via"] (null at the end); a group gets its members
/// ({id, name, outbound}) resolved the same way.
pub fn resolve_outbound(g: &Obj, nid: &str) -> Value {
    let mut seen = HashSet::new();
    let mut chain: Vec<&Value> = vec![];
    let mut cur = Some(nid.to_string());
    while let Some(c) = cur.filter(|c| !seen.contains(c)) {
        seen.insert(c.clone());
        match find(g, &c) {
            Some(("outbound", n)) => {
                chain.push(n);
                cur = n["via"].as_str().map(String::from);
            }
            _ => break,
        }
    }
    let mut ob = Value::Null;
    for n in chain.into_iter().rev() {
        let mut d = n["outbound"].clone();
        d["via"] = ob;
        if d["type"] == json!("group") {
            let members: Vec<Value> = n
                .get("members")
                .and_then(Value::as_array)
                .map(|ms| {
                    ms.iter()
                        .filter_map(Value::as_str)
                        .filter_map(|mid| match find(g, mid) {
                            Some(("outbound", m)) => {
                                Some(json!({"id": mid, "name": m["name"], "outbound": resolve_outbound(g, mid)}))
                            }
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            d["members"] = Value::Array(members);
        }
        ob = d;
    }
    ob
}

/// names of the outbound blocks of nid's via chain
pub fn chain_names(g: &Obj, nid: &str) -> Vec<String> {
    let mut names = vec![];
    let mut seen = HashSet::new();
    let mut cur = Some(nid.to_string());
    while let Some(c) = cur.filter(|c| !seen.contains(c)) {
        seen.insert(c.clone());
        match find(g, &c) {
            Some(("outbound", n)) => {
                names.push(n["name"].as_str().unwrap_or("").to_string());
                cur = n["via"].as_str().map(String::from);
            }
            _ => break,
        }
    }
    names
}

/// what an inbound block is connected to, for lists and messages
pub fn target_label(g: &Obj, n: &Value) -> String {
    let found = n["target"].as_str().and_then(|t| find(g, t));
    match found {
        None => tr("not connected"),
        Some(("outbound", t)) => chain_names(g, t["id"].as_str().unwrap()).join(" ⇢ "),
        Some(("router", t)) => {
            let fmt = if t["style"] == json!("if") { tr("IF {name}") } else { tr("Router {name}") };
            fmt.replace("{name}", t["name"].as_str().unwrap_or(""))
        }
        Some((_, t)) => tr("relay → {name}").replace("{name}", t["name"].as_str().unwrap_or("")),
    }
}

/// Outbound that hands traffic to the local inbound ib (relay / connection test bridge).
pub fn chain_outbound(ib: &Value) -> Value {
    let host = match ib["host"].as_str().unwrap_or("") {
        "0.0.0.0" => "127.0.0.1",
        "::" => "::1",
        h => h,
    };
    let t = match ib["type"].as_str().unwrap_or("") {
        // (a mixed port speaks SOCKS5 too, which also carries UDP)
        "mixed" => "socks5",
        t => t,
    };
    let mut ob = json!({"type": t, "host": host, "port": ib["port"], "tls_verify": false});
    if ["socks5", "http", "https"].contains(&t) && ib["auth_enabled"] == json!(true) {
        ob["username"] = ib["username"].clone();
        ob["password"] = ib["password"].clone();
    }
    if t == "shadowsocks" {
        ob["ss_method"] = ib["ss_method"].clone();
        ob["ss_password"] = ib["ss_password"].clone();
    }
    if t == "hysteria2" {
        ob["hy2_password"] = ib["hy2_password"].clone();
        ob["hy2_obfs_password"] = ib["hy2_obfs_password"].clone();
    }
    if ["vless", "vmess", "tuic"].contains(&t) {
        ob["uuid"] = ib["srv_uuid"].clone();
    }
    if ["trojan", "tuic", "anytls"].contains(&t) {
        ob["password"] = ib["srv_password"].clone();
    }
    if ["vless", "vmess"].contains(&t) {
        ob["security"] = ib["srv_security"].clone();
    }
    if t == "vless" && ib["srv_security"] != json!("none") {
        ob["vless_flow"] = ib["srv_flow"].clone();
    }
    if t == "vless" && ib["srv_security"] == json!("reality") {
        let site = ib["reality_handshake"].as_str().unwrap_or("").trim();
        ob["sni"] = json!(site.rsplit_once(':').map_or(site, |(h, _)| h));
        ob["reality_public_key"] = ib["reality_public_key"].clone();
        ob["reality_short_id"] = ib["reality_short_id"].clone();
    }
    ob
}

/// Why no other inbound can relay into one of type `t` (None: it can).
pub fn no_relay(t: &str) -> Option<String> {
    Some(match t {
        "tun" => tr("A TUN card takes traffic from apps; another inbound cannot relay into it"),
        "wireguard" => tr("A WireGuard server takes traffic from devices; another inbound cannot relay into it"),
        "openvpn" => tr("An OpenVPN server takes traffic from devices; another inbound cannot relay into it"),
        "forward" => tr("A port forward sends everything to one address; another inbound cannot relay into it"),
        "dns" => tr("A DNS server card only answers lookups; another inbound cannot relay into it"),
        _ => return None,
    })
}

/// Where the way from a card's target `tid` ends before it comes to an exit, on the board with its pass-through
/// lanes: ("stops at '<block>'", what is missing there). None: it comes to one, or the card has no link.
pub fn loose_end(g: &Obj, tid: Option<&str>) -> Option<(String, String)> {
    let name = |n: &Value, k: &str| n[k].as_str().unwrap_or("").to_string();
    // a lane's own name, else its number
    let lane = |l: &Value, k: usize| {
        let own = l["id"].as_str().and_then(|id| g.get("lane_names")?.get(id)?.as_str());
        own.map_or_else(|| (k + 1).to_string(), String::from)
    };
    let no_output = |output: &str| tr("its output '{output}' is not connected").replace("{output}", output);
    let mut cur = tid?.to_string();
    let mut seen = HashSet::new();
    while seen.insert(cur.clone()) {
        let relay = list(g, "relays")
            .iter()
            .find_map(|r| Some((r, r["inputs"].as_array()?.iter().position(|i| i["id"].as_str() == Some(&cur))?)));
        // the block it is at (its canvas key and name), where it goes on from there, and what is missing if nowhere
        let (key, block, next, missing) = if let Some((r, i)) = relay {
            let (input, outs) = (&r["inputs"][i], r["outputs"].as_array()?);
            let id = name(r, "id");
            match outs.iter().position(|o| o["id"] == input["out"]) {
                None => {
                    let missing = tr("its input '{lane}' leads to no output").replace("{lane}", &lane(input, i));
                    (id, name(r, "name"), None, missing)
                }
                Some(k) => {
                    let missing = if outs.len() > 1 {
                        no_output(&lane(&outs[k], k))
                    } else {
                        tr("nothing is connected after it")
                    };
                    let next = outs[k]["target"].as_str();
                    if r["wireless"] == json!(true) {
                        (format!("{id}/out"), name(r, "name_out"), next, missing)
                    } else {
                        (id, name(r, "name"), next, missing)
                    }
                }
            }
        } else {
            match find(g, &cur)? {
                ("router", r) => {
                    let on = r["switch"] == json!(true) && r["switch_on"] == json!(true);
                    let output = match r["style"].as_str() {
                        Some("if") => tr(if on { "then" } else { "else" }),
                        _ => tr("Default"),
                    };
                    let next = if on { &r["rules"][0]["target"] } else { &r["default"] };
                    (cur.clone(), name(r, "name"), next.as_str(), no_output(&output))
                }
                ("inbound", t) => {
                    (cur.clone(), name(t, "name"), None, no_relay(t["inbound"]["type"].as_str().unwrap_or(""))?)
                }
                _ => return None,
            }
        };
        let Some(next) = next else {
            // (a collapsed group hides the block: the group is named with it)
            let has = |v: &Value| v.as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some(&key)));
            let group = list(g, "groups")
                .iter()
                .find(|x| has(&x["members"]) || has(&x["ports"]["in"]) || has(&x["ports"]["out"]))
                .map(|x| name(x, "name"))
                .filter(|n| !n.is_empty());
            let place = group.map_or(block.clone(), |group| format!("{group} › {block}"));
            return Some((tr("stops at '{name}'").replace("{name}", &place), missing));
        };
        cur = next.to_string();
    }
    None
}

/// One flattened router rule: every condition set on the way (all must match), the outbound block, the name.
pub struct Route {
    pub conds: Vec<Value>,
    pub outbound: String,
    pub name: String,
    /// no rule on the way, only switches: a card's default way while they stand so
    bare: bool,
    /// which output each router on the way takes, from the first on (after the last one: its default way)
    trail: Vec<usize>,
}

/// in a `trail`: the router's default output (or a switch's side)
pub const DEFAULT_WAY: usize = usize::MAX;

/// The switches (IF blocks turned by hand) met when both their sides are wanted: the id and state of each. A
/// condition names one by its place here ("sw0").
struct Sides {
    switches: Vec<(String, bool)>,
    /// rules made so far: every switch doubles what is behind it
    made: usize,
}

const MOST_ROUTES: usize = 400;

impl Sides {
    fn tag(&mut self, id: &str, on: bool) -> String {
        let k = self.switches.iter().position(|(s, _)| s == id).unwrap_or_else(|| {
            self.switches.push((id.into(), on));
            self.switches.len() - 1
        });
        format!("sw{k}")
    }
}

/// Router rules as a flat list plus the default outbound block. Rules without a target or without any condition
/// are skipped; a rule that leads to another router takes that router's rules (and its default) under its own
/// condition. (Python `graph.flatten_router`.)
pub fn flatten_router(g: &Obj, rid: &str, prefix: &[Value], seen: &HashSet<String>) -> (Vec<Route>, Option<String>) {
    flatten(g, rid, prefix, seen, &mut None)
}

/// `flatten_router`; with `sides`, a switch keeps both its ways, each under the condition of its state
fn flatten(
    g: &Obj,
    rid: &str,
    prefix: &[Value],
    seen: &HashSet<String>,
    sides: &mut Option<Sides>,
) -> (Vec<Route>, Option<String>) {
    let Some((_, r)) = find(g, rid) else { return (vec![], None) };
    if sides.as_ref().is_some_and(|s| s.made > MOST_ROUTES) {
        return (vec![], None);
    }
    let mut seen = seen.clone();
    seen.insert(rid.to_string());
    let mut r = r.clone();
    if r.get("switch").is_some_and(crate::secret::truthy) {
        let on = r.get("switch_on").is_some_and(crate::secret::truthy);
        if let Some(s) = sides.as_mut() {
            let tag = s.tag(rid, on);
            let [yes, no] = [true, false].map(|on| {
                let mut c = prefix.to_vec();
                c.push(json!({"switch": tag, "on": on}));
                c
            });
            let mut side = |target: &Value, conds: &[Value]| match target.as_str().and_then(|t| find(g, t)) {
                Some(("outbound", t)) => (vec![], t["id"].as_str().map(String::from)),
                Some(("router", t)) if !seen.contains(t["id"].as_str().unwrap()) => {
                    flatten(g, t["id"].as_str().unwrap(), conds, &seen, sides)
                }
                _ => (vec![], None),
            };
            let bare = |conds: &[Value], outbound| Route {
                conds: conds.to_vec(),
                outbound,
                name: "".into(),
                bare: true,
                trail: vec![],
            };
            let (mut routes, way) = side(&r["rules"][0]["target"], &yes);
            // (what is left after a way for everything is the other side already)
            let rest = if way.is_some() { prefix } else { &no[..] };
            routes.extend(way.map(|w| bare(&yes, w)));
            let whole = rest.len() == prefix.len();
            let (sub, way) = side(&r["default"], rest);
            routes.extend(sub);
            if whole {
                return (routes, way);
            }
            routes.extend(way.map(|w| bare(&no, w)));
            return (routes, None);
        }
        // manual switch: no condition, everything takes one side
        let side = if on { r["rules"][0]["target"].clone() } else { r["default"].clone() };
        r["rules"] = json!([]);
        r["default"] = side;
    }
    let mut routes = vec![];
    for (i, rule) in r["rules"].as_array().unwrap().iter().enumerate() {
        let has_match = rule["match"].as_object().is_some_and(|m| !m.is_empty());
        let Some(target) = rule["target"].as_str().filter(|_| has_match) else { continue };
        let mut conds = prefix.to_vec();
        conds.push(rule["match"].clone());
        let rname = rule["name"].as_str().unwrap_or("").to_string();
        let route = |conds, outbound, name, more: &[usize]| Route {
            conds,
            outbound,
            name,
            bare: false,
            trail: [&[i], more].concat(),
        };
        match find(g, target) {
            Some(("outbound", t)) => routes.push(route(conds, t["id"].as_str().unwrap().into(), rname, &[])),
            Some(("router", t)) if !seen.contains(t["id"].as_str().unwrap()) => {
                let (sub, sub_default) = flatten(g, t["id"].as_str().unwrap(), &conds, &seen, sides);
                routes.extend(sub.into_iter().map(|x| {
                    let name = if x.bare { rname.clone() } else { format!("{rname} › {}", x.name) };
                    route(x.conds, x.outbound, name, &x.trail)
                }));
                if let Some(d) = sub_default {
                    routes.push(route(conds, d, rname, &[]));
                }
            }
            _ => {}
        }
        if let Some(s) = sides.as_mut() {
            s.made += 1;
        }
    }
    match r["default"].as_str().and_then(|d| find(g, d)) {
        Some(("outbound", t)) => (routes, Some(t["id"].as_str().unwrap().into())),
        Some(("router", t)) if !seen.contains(t["id"].as_str().unwrap()) => {
            let (sub, sub_default) = flatten(g, t["id"].as_str().unwrap(), prefix, &seen, sides);
            routes.extend(sub.into_iter().map(|x| Route { trail: [&[DEFAULT_WAY], &x.trail[..]].concat(), ..x }));
            (routes, sub_default)
        }
        _ => (routes, None),
    }
}

/// A card's routes, exit and outbound with both sides of every switch on its way, each rule under the states it is
/// for: {routes, exit, outbound, switches: [{tag, on}]}. The engine runs this, so that turning a switch changes one
/// condition and restarts nothing. None: no switch there, or one that has no exit when it is turned.
fn both_sides(g: &Obj, n: &Value, rid: &str) -> Option<Value> {
    let mut sides = Some(Sides { switches: vec![], made: 0 });
    let (flat, exit) = flatten(g, rid, &[], &HashSet::new(), &mut sides);
    let sides = sides?;
    let exit = exit.filter(|_| !sides.switches.is_empty() && sides.made <= MOST_ROUTES)?;
    let routes: Vec<Value> = card_routes(g, n, flat);
    Some(json!({"routes": routes, "exit": exit, "outbound": card_outbound(n, &resolve_outbound(g, &exit)),
        "switches": sides.switches.iter().enumerate()
            .map(|(k, (_, on))| json!({"tag": format!("sw{k}"), "on": on})).collect::<Vec<_>>()}))
}

/// the rules that are for card `n`, as its engine takes them
fn card_routes(g: &Obj, n: &Value, flat: Vec<Route>) -> Vec<Value> {
    let card = n["id"].as_str().unwrap_or("");
    let own = flat.into_iter().filter_map(|mut x| for_card(&mut x.conds, card).then_some(x));
    own.map(|x| {
        let mut r = json!({"match": x.conds, "outbound": resolve_outbound(g, &x.outbound), "name": x.name,
            "block": x.outbound});
        if x.bare {
            r["bare"] = json!(true);
            r["name"] = json!("default");
        }
        r
    })
    .collect()
}

/// The outputs card `id`'s route number `at` (of its compiled "routes") takes at the routers on its way.
pub fn route_trail(graph: &Obj, id: &str, at: usize) -> Option<Vec<usize>> {
    let g = without_relays(graph);
    let (_, n) = find(&g, id)?;
    let (flat, _) = flatten_router(&g, n["target"].as_str()?, &[], &HashSet::new());
    flat.into_iter().filter_map(|mut x| for_card(&mut x.conds, id).then_some(x.trail)).nth(at)
}

/// `ob` with every setting an outbound has (its via chain and members kept), as a runtime proxy holds it
fn card_outbound(n: &Value, ob: &Value) -> Value {
    let p = config::validate_proxy(&json!({"id": n["id"], "name": n["name"], "inbound": n["inbound"], "outbound": ob}));
    let mut po = p["outbound"].clone();
    po["via"] = ob.get("via").cloned().unwrap_or(Value::Null);
    if let Some(m) = ob.get("members") {
        po["members"] = m.clone();
    }
    po
}

/// Whether a route's conditions hold for card `card` ("inbound": the rule is only for the cards named); the card
/// condition is taken out (the card's own sing-box has only that card)
fn for_card(conds: &mut [Value], card: &str) -> bool {
    let mut ok = true;
    for c in conds.iter_mut() {
        if let Some(a) = c.get("inbound").and_then(Value::as_array) {
            ok &= a.iter().any(|x| x.as_str() == Some(card));
            c.as_object_mut().unwrap().remove("inbound");
        }
    }
    ok
}

/// Runtime proxies, one per inbound block (Python `graph.compile`): the inbound, the resolved outbound (via
/// chain, group members), router routes, overrides. "unlinked" = nothing to send to: cannot start ("cut": where its
/// way ends, if it has a link; `loose_end`).
pub fn compile(graph: &Obj) -> Vec<Obj> {
    let g = without_relays(graph);
    let mut out = vec![];
    for n in list(&g, "inbounds") {
        let dns_card = n["inbound"]["type"] == json!("dns");
        // (the DNS block is found on the graph with its lanes; the card's target is followed through them)
        let own = list(graph, "inbounds").iter().find(|x| x["id"] == n["id"]);
        let dns = own.and_then(|x| dns_of(graph, x["target"].as_str())).map(|r| compiled_dns(graph, r));
        let found = if dns_card { None } else { n["target"].as_str().and_then(|t| find(&g, t)) };
        let mut routes = vec![];
        let mut live = None;
        let mut exit_id = Value::Null;
        let mut linked = found.is_some();
        let ob = match found {
            Some(("router", t)) => {
                let (flat, default) = flatten_router(&g, t["id"].as_str().unwrap(), &[], &HashSet::new());
                exit_id = opt(default.clone());
                routes = card_routes(&g, n, flat);
                live = both_sides(&g, n, t["id"].as_str().unwrap());
                match default {
                    Some(d) => resolve_outbound(&g, &d),
                    None => {
                        linked = false; // no default exit: cannot start
                        json!({"type": "direct"})
                    }
                }
            }
            Some(("outbound", t)) => {
                exit_id = t["id"].clone();
                resolve_outbound(&g, t["id"].as_str().unwrap())
            }
            Some(("inbound", t)) if no_relay(t["inbound"]["type"].as_str().unwrap_or("")).is_none() => {
                chain_outbound(&t["inbound"])
            }
            _ => {
                // nothing to send to (or a card that takes no relay); a DNS server card sends nothing on
                linked = dns_card;
                json!({"type": "direct"})
            }
        };
        let mut p = config::validate_proxy(&json!({
            "id": n["id"], "name": n["name"], "autostart": n["autostart"],
            "auto_restart": n.get("auto_restart").cloned().unwrap_or(json!(false)),
            "inbound": n["inbound"], "outbound": ob, "overrides": n["overrides"],
        }));
        p.insert("outbound".into(), card_outbound(n, &ob));
        p.insert("routes".into(), Value::Array(routes));
        p.insert("target".into(), n["target"].clone());
        p.insert("exit".into(), exit_id);
        p.insert("target_name".into(), json!(target_label(&g, n)));
        p.insert("unlinked".into(), json!(!linked));
        if !linked && let Some((at, missing)) = own.and_then(|x| loose_end(graph, x["target"].as_str())) {
            p.insert("cut".into(), json!([at, missing]));
        }
        if let Some(d) = dns {
            p.insert("dns".into(), d);
        }
        if let Some(l) = live.filter(|_| linked) {
            p.insert("live".into(), l);
        }
        out.push(p);
    }
    out
}

/// Settings v2 (one inbound + outbound per proxy) -> graph; identical outbounds become one shared block (Python
/// `from_proxies` with `add_outbound` / `add_inbound`)
pub fn from_proxies(proxies: &[Value]) -> Obj {
    let mut g = empty();
    let mut shared: Vec<(Value, String)> = vec![];
    for (i, p) in proxies.iter().enumerate() {
        let ob = &p["outbound"];
        let target = match shared.iter().find(|(o, _)| o == ob) {
            Some((_, id)) => id.clone(),
            None => {
                let n = validate_outbound_node(
                    &json!({"id": new_id(), "name": null, "outbound": ob, "pos": [460, shared.len() * 190]}),
                );
                let id = n["id"].as_str().unwrap_or("").to_string();
                g.get_mut("outbounds").and_then(Value::as_array_mut).unwrap().push(Value::Object(n));
                shared.push((ob.clone(), id.clone()));
                id
            }
        };
        let mut n = validate_inbound_node(&json!({
            "id": new_id(), "name": p["name"], "autostart": p["autostart"], "inbound": p["inbound"],
            "target": target, "pos": [0, i * 170],
        }));
        n.insert("target".into(), json!(target));
        n.insert("id".into(), p["id"].clone());
        n.insert("overrides".into(), p["overrides"].clone());
        g.get_mut("inbounds").and_then(Value::as_array_mut).unwrap().push(Value::Object(n));
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_without_conditions_takes_nothing() {
        let g = validate(&json!({
            "inbounds": [{"id": "c", "inbound": {"type": "http", "port": 1080}, "target": "r"}],
            "routers": [{"id": "r", "rules": [{"id": "x", "match": {}, "target": "b"}], "default": "d"}],
            "outbounds": [{"id": "d", "outbound": {"type": "direct"}}, {"id": "b", "outbound": {"type": "block"}}],
        }));
        assert_eq!(g["routers"][0]["rules"][0]["match"], json!({}));
        let p = compile(&g).remove(0);
        assert_eq!((p["routes"].clone(), p["exit"].clone()), (json!([]), json!("d")));
    }

    #[test]
    fn a_card_has_both_sides_of_its_switches() {
        let of = |on: bool, side: &str| {
            let g = validate(&json!({
                "inbounds": [{"id": "c", "inbound": {"type": "http", "port": 1080}, "target": "r"}],
                "routers": [
                    {"id": "r", "rules": [{"id": "x", "name": "sites", "match": {"domain": ["a.test"]}, "target": "s"}],
                        "default": "s"},
                    {"id": "s", "style": "if", "switch": true, "switch_on": on,
                        "rules": [{"id": "y", "match": {}, "target": "b"}], "default": side},
                ],
                "outbounds": [{"id": "d", "outbound": {"type": "direct"}}, {"id": "b", "outbound": {"type": "block"}}],
            }));
            Value::Object(compile(&g).remove(0))
        };
        let (on, off) = (of(true, "d"), of(false, "d"));
        // as they stand now, for everything that shows them
        assert_eq!((&on["exit"], &off["exit"]), (&json!("b"), &json!("d")));
        // the engine's form differs in the switches alone
        assert_eq!(on["live"]["routes"], off["live"]["routes"]);
        assert_eq!((&on["live"]["exit"], &off["live"]["exit"]), (&json!("d"), &json!("d")));
        assert_eq!(on["live"]["switches"], json!([{"tag": "sw0", "on": true}]));
        assert_eq!(off["live"]["switches"], json!([{"tag": "sw0", "on": false}]));
        let names: Vec<&str> =
            on["live"]["routes"].as_array().unwrap().iter().filter_map(|r| r["name"].as_str()).collect();
        assert_eq!(names, ["sites", "sites", "default"]);
        // a side that leads nowhere: only the one it stands on can run
        assert!(of(true, "gone")["live"].is_null());
    }
}
