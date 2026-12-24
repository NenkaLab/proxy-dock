//! A whole Clash / mihomo (YAML) or sing-box (JSON) config as blocks: its servers, its proxy groups (outbound
//! groups), its rules (one Router, rules with the same target next to each other kept together) and a Mixed card
//! on its port that goes to the Router.
//!
//! What has no block (logical AND/OR rules, rule types RouteDock has no condition for, nested groups' own
//! settings) is skipped and counted.

use crate::clash::{self, Y};
use crate::i18n::tr;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

type Obj = Map<String, Value>;

/// What a config became: blocks for the graph (positions from 0,0) and what was left out
#[derive(Debug, Default)]
pub struct Imported {
    pub inbounds: Vec<Value>,
    pub outbounds: Vec<Value>,
    pub routers: Vec<Value>,
    pub servers: usize,
    pub groups: usize,
    pub rules: usize,
    pub skipped: Vec<String>,
}

/// the blocks being made
struct Build {
    out: Imported,
    /// a name in the config (a server, group, DIRECT, REJECT) -> its block's id
    ids: HashMap<String, String>,
    direct: Option<String>,
    block: Option<String>,
}

impl Build {
    fn new() -> Self {
        Build { out: Imported::default(), ids: HashMap::new(), direct: None, block: None }
    }

    fn special(&mut self, kind: &str) -> String {
        let slot = if kind == "direct" { &mut self.direct } else { &mut self.block };
        if let Some(id) = slot {
            return id.clone();
        }
        let id = crate::ids::new_id();
        *slot = Some(id.clone());
        let name = if kind == "direct" { tr("Direct") } else { tr("Block") };
        self.out.outbounds.push(json!({"id": id, "name": name, "outbound": {"type": kind}}));
        id
    }

    /// the block a rule or a group member names (None = not one there is)
    fn target(&mut self, name: &str) -> Option<String> {
        match name.to_ascii_uppercase().as_str() {
            "DIRECT" | "COMPATIBLE" => return Some(self.special("direct")),
            "REJECT" | "REJECT-DROP" | "BLOCK" => return Some(self.special("block")),
            _ => {}
        }
        self.ids.get(name).cloned()
    }

    fn server(&mut self, name: &str, fields: Obj) {
        let id = crate::ids::new_id();
        self.ids.insert(name.to_string(), id.clone());
        self.out.outbounds.push(json!({"id": id, "name": name, "outbound": fields}));
        self.out.servers += 1;
    }

    /// groups: (name, mode, member names). A member that is a group stands for that group's servers (a group
    /// cannot hold a group); DIRECT is a member, REJECT is not
    fn groups(&mut self, groups: Vec<(String, &'static str, Vec<String>)>) {
        let by_name: HashMap<&str, &Vec<String>> = groups.iter().map(|(n, _, m)| (n.as_str(), m)).collect();
        fn flat(name: &str, by: &HashMap<&str, &Vec<String>>, seen: &mut Vec<String>, out: &mut Vec<String>) {
            if seen.iter().any(|s| s == name) {
                return;
            }
            seen.push(name.to_string());
            match by.get(name) {
                Some(ms) => ms.iter().for_each(|m| flat(m, by, seen, out)),
                None if !out.iter().any(|o| o == name) => out.push(name.to_string()),
                None => {}
            }
        }
        // (ids first, so rules and other groups can name them)
        for (name, _, _) in &groups {
            self.ids.insert(name.clone(), crate::ids::new_id());
        }
        for (name, mode, _) in &groups {
            let mut names = vec![];
            flat(name, &by_name, &mut vec![], &mut names);
            let members: Vec<String> = names
                .iter()
                .filter(|m| !matches!(m.to_ascii_uppercase().as_str(), "REJECT" | "REJECT-DROP" | "BLOCK" | "PASS"))
                .filter_map(|m| self.target(m))
                .collect();
            let id = self.ids[name].clone();
            self.out.outbounds.push(json!({"id": id, "name": name,
                "outbound": {"type": "group", "group_mode": mode}, "members": members}));
            self.out.groups += 1;
        }
    }

    /// the Router: (match, target name) in order, merged where the next has the same target and kind
    fn router(&mut self, name: &str, rules: Vec<(Obj, String)>, default: Option<String>) {
        let mut out: Vec<Value> = vec![];
        let mut last: Option<(String, String)> = None;
        for (m, to) in rules {
            let Some(target) = self.target(&to) else {
                self.out.skipped.push(tr("a rule to '{name}', which is not in the file").replace("{name}", &to));
                continue;
            };
            self.out.rules += 1;
            let kinds: Vec<&String> = m.keys().collect();
            let key = (target.clone(), kinds.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(","));
            if last.as_ref() == Some(&key)
                && let Some(prev) = out.last_mut()
            {
                for (k, v) in m {
                    if let (Some(a), Value::Array(b)) = (prev["match"][&k].as_array_mut(), v) {
                        a.extend(b);
                    }
                }
                continue;
            }
            last = Some(key);
            out.push(json!({"id": crate::ids::new_id(), "name": to, "match": m, "target": target}));
        }
        let default = default.and_then(|d| self.target(&d));
        self.out.routers.push(json!({"id": crate::ids::new_id(), "name": name, "style": "router", "rules": out,
            "default": default}));
    }

    fn card(&mut self, name: &str, port: i64) {
        let Some(router) = self.out.routers.first().map(|r| r["id"].clone()) else { return };
        self.out.inbounds.push(json!({"id": crate::ids::new_id(), "name": name, "autostart": false,
            "inbound": {"type": "mixed", "host": "127.0.0.1", "port": port}, "target": router}));
    }

    /// block positions: the card, the Router, the groups and a column of servers per 20, left to right
    fn lay_out(&mut self) {
        let is_group = |o: &Value| matches!(o["outbound"]["type"].as_str(), Some("group" | "direct" | "block"));
        for c in &mut self.out.inbounds {
            c["pos"] = json!([0, 0]);
        }
        for (i, r) in self.out.routers.iter_mut().enumerate() {
            r["pos"] = json!([340, i * 160]);
        }
        let (mut g, mut s) = (0, 0);
        for o in &mut self.out.outbounds {
            if is_group(o) {
                o["pos"] = json!([700, g * 180]);
                g += 1;
            } else {
                o["pos"] = json!([1060 + (s / 20) * 340, (s % 20) * 150]);
                s += 1;
            }
        }
    }
}

/// `text` (a file's contents) as blocks; `name` names the Router
pub fn import(text: &str, name: &str) -> Result<Imported, String> {
    let t = text.trim_start_matches('\u{feff}').trim_start();
    let mut b = if t.starts_with('{') {
        let v: Value = serde_json::from_str(t).map_err(|e| tr("Not valid JSON: {e}").replace("{e}", &e.to_string()))?;
        if !v["outbounds"].is_array() {
            return Err(tr("This is not a sing-box config (it has no \"outbounds\")"));
        }
        singbox(&v, name)
    } else {
        let doc = clash::safe_load(t).map_err(|e| tr("Not valid YAML: {e}").replace("{e}", &e))?;
        if !matches!(doc.get("proxies"), Some(Y::Seq(_))) && !matches!(doc.get("proxy-groups"), Some(Y::Seq(_))) {
            return Err(tr("This is not a Clash config (it has no \"proxies\")"));
        }
        clash_cfg(t, &doc, name)?
    };
    if b.out.outbounds.is_empty() {
        return Err(tr("There is no server in the file"));
    }
    b.lay_out();
    Ok(b.out)
}

fn ys(v: Option<&Y>) -> String {
    match v {
        Some(Y::Str(s)) => s.clone(),
        Some(Y::Int(i)) => i.to_string(),
        _ => String::new(),
    }
}

fn clash_cfg(text: &str, doc: &Y, name: &str) -> Result<Build, String> {
    let mut b = Build::new();
    let (servers, skipped) =
        if matches!(doc.get("proxies"), Some(Y::Seq(_))) { clash::proxies(text)? } else { (vec![], 0) };
    for (fields, n) in servers {
        b.server(&n, fields);
    }
    if skipped > 0 {
        b.out.skipped.push(tr("{n} servers of a kind RouteDock cannot use").replace("{n}", &skipped.to_string()));
    }
    let mut groups = vec![];
    if let Some(Y::Seq(gs)) = doc.get("proxy-groups") {
        for g in gs {
            let n = ys(g.get("name"));
            if n.is_empty() {
                continue;
            }
            let mode = match ys(g.get("type")).as_str() {
                "select" => "select",
                "fallback" => "failover",
                _ => "auto",
            };
            let members = match g.get("proxies") {
                Some(Y::Seq(l)) => l.iter().map(|m| ys(Some(m))).filter(|m| !m.is_empty()).collect(),
                _ => vec![],
            };
            if matches!(g.get("use"), Some(Y::Seq(l)) if !l.is_empty()) {
                b.out.skipped.push(tr("the proxy providers of group '{name}'").replace("{name}", &n));
            }
            groups.push((n, mode, members));
        }
    }
    b.groups(groups);
    // rule-providers: name -> its URL or file
    let mut providers: HashMap<String, String> = HashMap::new();
    if let Some(Y::Map(ps)) = doc.get("rule-providers") {
        for (k, p) in ps {
            let src = ys(p.get("url"));
            let src = if src.is_empty() { ys(p.get("path")) } else { src };
            providers.insert(ys(Some(k)), src);
        }
    }
    let mut rules = vec![];
    let mut default = None;
    if let Some(Y::Seq(rs)) = doc.get("rules") {
        for r in rs {
            let line = ys(Some(r));
            let parts: Vec<&str> = line.split(',').map(str::trim).collect();
            let kind = parts[0].to_ascii_uppercase();
            if kind == "MATCH" || kind == "FINAL" {
                default = parts.get(1).map(|s| s.to_string());
                continue;
            }
            let (Some(value), Some(to)) = (parts.get(1), parts.get(2)) else {
                b.out.skipped.push(tr("rule '{rule}'").replace("{rule}", &line));
                continue;
            };
            let mut m = Obj::new();
            let key = match kind.as_str() {
                "DOMAIN" => "domain",
                "DOMAIN-SUFFIX" => "domain_suffix",
                "DOMAIN-KEYWORD" => "domain_keyword",
                "IP-CIDR" | "IP-CIDR6" => "ip_cidr",
                "SRC-IP-CIDR" => "source_ip_cidr",
                "DST-PORT" => "port",
                // (a path in the program condition is that one file)
                "PROCESS-NAME" | "PROCESS-PATH" => "process_name",
                "GEOSITE" => "geosite",
                "GEOIP" if value.eq_ignore_ascii_case("lan") || value.eq_ignore_ascii_case("private") => {
                    m.insert("ip_private".into(), json!(true));
                    ""
                }
                "GEOIP" => "geoip",
                "RULE-SET" => match providers.get(*value) {
                    Some(src) if !src.is_empty() => {
                        m.insert("rule_list".into(), json!([src]));
                        ""
                    }
                    _ => {
                        b.out.skipped.push(tr("rule '{rule}'").replace("{rule}", &line));
                        continue;
                    }
                },
                _ => {
                    b.out.skipped.push(tr("rule '{rule}'").replace("{rule}", &line));
                    continue;
                }
            };
            if !key.is_empty() {
                let v = if crate::graph::LOWER_KEYS.contains(&key) { value.to_lowercase() } else { value.to_string() };
                m.insert(key.into(), json!([v]));
            }
            rules.push((m, to.to_string()));
        }
    }
    if !rules.is_empty() || default.is_some() {
        b.router(&tr("{name} rules").replace("{name}", name), rules, default);
    }
    let port = [doc.get("mixed-port"), doc.get("port"), doc.get("socks-port")]
        .into_iter()
        .find_map(|p| ys(p).parse::<i64>().ok().filter(|p| (1..=65535).contains(p)))
        .unwrap_or(7890);
    b.card(name, port);
    Ok(b)
}

// --- sing-box ---

/// a sing-box outbound as a Clash proxy (the server kinds clash.rs knows), None for any other
fn as_clash(o: &Value) -> Option<Value> {
    let kind = match o["type"].as_str()? {
        "shadowsocks" => "ss",
        "socks" => "socks5",
        t @ ("vmess" | "vless" | "trojan" | "hysteria2" | "hysteria" | "tuic" | "anytls" | "http" | "ssh") => t,
        _ => return None,
    };
    let mut p = json!({"type": kind, "name": o["tag"], "server": o["server"], "port": o["server_port"]});
    let copy = |p: &mut Value, from: &str, to: &str| {
        if !o[from].is_null() {
            p[to] = o[from].clone();
        }
    };
    copy(&mut p, "uuid", "uuid");
    copy(&mut p, "password", "password");
    copy(&mut p, "method", "cipher");
    copy(&mut p, "security", "cipher");
    copy(&mut p, "alter_id", "alterId");
    copy(&mut p, "flow", "flow");
    copy(&mut p, "username", "username");
    copy(&mut p, "user", "username");
    copy(&mut p, "private_key", "private-key");
    copy(&mut p, "private_key_passphrase", "private-key-passphrase");
    copy(&mut p, "host_key", "host-key");
    copy(&mut p, "congestion_control", "congestion-controller");
    copy(&mut p, "udp_relay_mode", "udp-relay-mode");
    copy(&mut p, "up_mbps", "up");
    copy(&mut p, "down_mbps", "down");
    if let Some(ob) = o["obfs"].as_object() {
        p["obfs"] = ob.get("type").cloned().unwrap_or(json!("salamander"));
        p["obfs-password"] = ob.get("password").cloned().unwrap_or(json!(""));
    }
    let tls = &o["tls"];
    if tls["enabled"] == json!(true) {
        p["tls"] = json!(true);
        if !tls["server_name"].is_null() {
            p["servername"] = tls["server_name"].clone();
            p["sni"] = tls["server_name"].clone();
        }
        if tls["insecure"] == json!(true) {
            p["skip-cert-verify"] = json!(true);
        }
        if let Some(a) = tls["alpn"].as_array() {
            p["alpn"] = json!(a);
        }
        if let Some(fp) = tls["utls"]["fingerprint"].as_str() {
            p["client-fingerprint"] = json!(fp);
        }
        if tls["reality"]["enabled"] == json!(true) {
            p["reality-opts"] =
                json!({"public-key": tls["reality"]["public_key"], "short-id": tls["reality"]["short_id"]});
        }
    }
    let tr = &o["transport"];
    match tr["type"].as_str() {
        Some("ws") => {
            p["network"] = json!("ws");
            p["ws-opts"] = json!({"path": tr["path"], "headers": tr["headers"]});
        }
        Some("httpupgrade") => {
            p["network"] = json!("ws");
            p["ws-opts"] = json!({"path": tr["path"], "headers": {"Host": tr["host"]}, "v2ray-http-upgrade": true});
        }
        Some("grpc") => {
            p["network"] = json!("grpc");
            p["grpc-opts"] = json!({"grpc-service-name": tr["service_name"]});
        }
        Some("http") => {
            p["network"] = json!("h2");
            p["h2-opts"] = json!({"host": tr["host"], "path": tr["path"]});
        }
        Some(_) => return None,
        None => {}
    }
    Some(p)
}

fn strs(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        Value::Number(n) => vec![n.to_string()],
        _ => vec![],
    }
}

fn singbox(v: &Value, name: &str) -> Build {
    let mut b = Build::new();
    let outs = v["outbounds"].as_array().cloned().unwrap_or_default();
    // servers (through clash.rs, as a one-server Clash file)
    let mut proxies = vec![];
    let mut groups = vec![];
    for o in &outs {
        let tag = o["tag"].as_str().unwrap_or("").to_string();
        match o["type"].as_str().unwrap_or("") {
            "direct" => {
                let id = b.special("direct");
                b.ids.insert(tag, id);
            }
            "block" => {
                let id = b.special("block");
                b.ids.insert(tag, id);
            }
            "dns" => {}
            "selector" => groups.push((tag, "select", strs(&o["outbounds"]))),
            "urltest" => groups.push((tag, "auto", strs(&o["outbounds"]))),
            _ => match as_clash(o) {
                Some(p) => proxies.push(p),
                None => b.out.skipped.push(tr("server '{name}'").replace("{name}", &tag)),
            },
        }
    }
    let doc = json!({"proxies": proxies});
    let yaml = serde_json::to_string(&doc).unwrap_or_default(); // (JSON is YAML)
    match clash::proxies(&yaml) {
        Ok((servers, skipped)) => {
            for (fields, n) in servers {
                b.server(&n, fields);
            }
            if skipped > 0 {
                b.out
                    .skipped
                    .push(tr("{n} servers of a kind RouteDock cannot use").replace("{n}", &skipped.to_string()));
            }
        }
        Err(e) => b.out.skipped.push(e),
    }
    b.groups(groups);
    // rule sets: tag -> URL or file
    let route = &v["route"];
    let sets: HashMap<String, String> = route["rule_set"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let src = s["url"].as_str().or(s["path"].as_str())?;
            Some((s["tag"].as_str()?.to_string(), src.to_string()))
        })
        .collect();
    let mut rules = vec![];
    for r in route["rules"].as_array().into_iter().flatten() {
        let action = r["action"].as_str().unwrap_or("route");
        let to = match action {
            "route" => match r["outbound"].as_str() {
                Some(t) => t.to_string(),
                None => continue,
            },
            "reject" => "REJECT".to_string(),
            // (sniff, hijack-dns, resolve: not where traffic goes)
            _ => continue,
        };
        let mut m = Obj::new();
        let mut bad = false;
        for (k, val) in r.as_object().into_iter().flatten() {
            match k.as_str() {
                "outbound" | "action" | "invert" if !(k == "invert" && val == &json!(true)) => {}
                "domain" | "domain_suffix" | "domain_keyword" | "ip_cidr" | "source_ip_cidr" | "geoip" | "geosite" => {
                    m.insert(k.clone(), json!(strs(val)));
                }
                "process_name" => {
                    let mut list = strs(val);
                    list.extend(strs(m.get("process_name").unwrap_or(&json!([]))));
                    m.insert("process_name".into(), json!(list));
                }
                "port" => {
                    m.insert("port".into(), json!(strs(val)));
                }
                // (a path in the program condition is that one file)
                "process_path" => {
                    let mut list = strs(m.get("process_name").unwrap_or(&json!([])));
                    list.extend(strs(val));
                    m.insert("process_name".into(), json!(list));
                }
                "ip_is_private" if val == &json!(true) => {
                    m.insert("ip_private".into(), json!(true));
                }
                "rule_set" => {
                    let src: Vec<String> = strs(val).iter().filter_map(|t| sets.get(t).cloned()).collect();
                    if src.is_empty() {
                        bad = true;
                    }
                    m.insert("rule_list".into(), json!(src));
                }
                _ => bad = true,
            }
        }
        if bad || m.is_empty() {
            b.out.skipped.push(tr("rule {rule}").replace("{rule}", &r.to_string()));
            continue;
        }
        rules.push((m, to));
    }
    let default = route["final"].as_str().map(String::from);
    if !rules.is_empty() || default.is_some() {
        b.router(&tr("{name} rules").replace("{name}", name), rules, default);
    }
    let port = v["inbounds"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| matches!(i["type"].as_str(), Some("mixed" | "socks" | "http")))
        .and_then(|i| i["listen_port"].as_i64())
        .unwrap_or(7890);
    b.card(name, port);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASH: &str = "mixed-port: 7897
proxies:
  - {name: hk1, type: trojan, server: hk1.example, port: 443, password: p}
  - {name: jp1, type: ss, server: jp1.example, port: 8388, cipher: aes-128-gcm, password: p}
  - {name: odd, type: snell, server: x, port: 1}
proxy-groups:
  - {name: Auto, type: url-test, proxies: [hk1, jp1]}
  - {name: Pick, type: select, proxies: [Auto, DIRECT]}
rule-providers:
  ads: {type: http, behavior: domain, url: 'https://example.com/ads.yaml'}
rules:
  - DOMAIN-SUFFIX,google.com,Pick
  - DOMAIN-SUFFIX,youtube.com,Pick
  - DOMAIN-KEYWORD,netflix,Pick
  - RULE-SET,ads,REJECT
  - GEOIP,LAN,DIRECT
  - AND,((DOMAIN,a)),DIRECT
  - DST-PORT,22,DIRECT
  - MATCH,Auto
";

    #[test]
    fn clash_config() {
        let im = import(CLASH, "My config").unwrap();
        assert_eq!((im.servers, im.groups), (2, 2));
        let by_name = |n: &str| im.outbounds.iter().find(|o| o["name"] == n).unwrap().clone();
        let pick = by_name("Pick");
        assert_eq!(pick["outbound"]["group_mode"], "select");
        // (the Auto group inside Pick stands for its servers; DIRECT stays)
        let ids: Vec<&Value> = pick["members"].as_array().unwrap().iter().collect();
        assert_eq!(ids.len(), 3);
        assert!(ids.contains(&&by_name("hk1")["id"]) && ids.contains(&&by_name("Direct")["id"]));
        let r = &im.routers[0];
        let rules = r["rules"].as_array().unwrap();
        // google + youtube merged; netflix (another kind) its own; ads list; private; port
        assert_eq!(rules.len(), 5, "{rules:#?}");
        assert_eq!(rules[0]["match"]["domain_suffix"], json!(["google.com", "youtube.com"]));
        assert_eq!(rules[2]["match"]["rule_list"], json!(["https://example.com/ads.yaml"]));
        assert_eq!(rules[2]["target"], by_name("Block")["id"]);
        assert_eq!(rules[3]["match"]["ip_private"], json!(true));
        assert_eq!(r["default"], by_name("Auto")["id"]);
        assert_eq!(im.inbounds[0]["inbound"]["port"], 7897);
        assert_eq!(im.inbounds[0]["target"], r["id"]);
        assert_eq!(im.skipped.len(), 2, "{:?}", im.skipped); // snell, AND
        // (the blocks are a valid graph)
        let g = json!({"inbounds": im.inbounds, "outbounds": im.outbounds, "routers": im.routers});
        let v = crate::graph::validate(&g);
        assert_eq!(v["routers"][0]["rules"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn singbox_config() {
        let sb = json!({
            "inbounds": [{"type": "mixed", "listen": "127.0.0.1", "listen_port": 2080}],
            "outbounds": [
                {"type": "vless", "tag": "us", "server": "us.example", "server_port": 443, "uuid": "0b4c2f8e-6c1e-4c4e-9d55-3b8f8f7c1a11",
                 "flow": "xtls-rprx-vision", "tls": {"enabled": true, "server_name": "www.apple.com",
                 "utls": {"enabled": true, "fingerprint": "chrome"},
                 "reality": {"enabled": true, "public_key": "pk", "short_id": "ab"}}},
                {"type": "trojan", "tag": "de", "server": "de.example", "server_port": 443, "password": "p",
                 "tls": {"enabled": true}, "transport": {"type": "ws", "path": "/w"}},
                {"type": "selector", "tag": "proxy", "outbounds": ["us", "de", "direct"]},
                {"type": "direct", "tag": "direct"},
                {"type": "block", "tag": "block"}
            ],
            "route": {
                "rule_set": [{"tag": "cn", "type": "remote", "format": "binary", "url": "https://example.com/cn.srs"}],
                "rules": [
                    {"action": "sniff"},
                    {"ip_is_private": true, "outbound": "direct"},
                    {"rule_set": "cn", "outbound": "direct"},
                    {"domain_suffix": ["ads.example"], "action": "reject"},
                    {"type": "logical", "mode": "and", "rules": [], "outbound": "proxy"}
                ],
                "final": "proxy"
            }
        });
        let im = import(&sb.to_string(), "sb").unwrap();
        assert_eq!((im.servers, im.groups), (2, 1));
        let us = im.outbounds.iter().find(|o| o["name"] == "us").unwrap();
        assert_eq!(us["outbound"]["security"], "reality");
        assert_eq!(us["outbound"]["reality_public_key"], "pk");
        let rules = im.routers[0]["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 3, "{rules:#?}");
        assert_eq!(rules[1]["match"]["rule_list"], json!(["https://example.com/cn.srs"]));
        assert_eq!(im.inbounds[0]["inbound"]["port"], 2080);
        assert_eq!(im.skipped.len(), 1, "{:?}", im.skipped);
        assert!(import("{\"a\": 1}", "x").is_err());
        assert!(import("hello: 1", "x").is_err());
    }
}
