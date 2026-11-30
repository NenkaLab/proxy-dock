//! A DNS block: a pass-through block (its lanes carry traffic straight through) with DNS settings of its own.
//! The cards whose traffic passes it right after leaving the card (straight, or through other pass-throughs) look
//! names up its way, instead of with their DNS settings:
//! - servers: where names are asked (UDP / TCP / DoT / DoH / DoQ / the PC's DNS), each through an outbound block
//!   if chosen; the default server answers what no rule sends elsewhere; all of them can race
//! - rules: names (domain, suffix, keyword, Geosite) that go to another server, or are answered "no such name" /
//!   0.0.0.0 at once
//! - records: names answered with fixed values (A, AAAA, CNAME, TXT), like a hosts file; "*.name" takes the
//!   names under it
//!
//! Stored as the relay node's "dns" object (Rust app only). A DNS server card (inbound type "dns") answers the
//! lookups of other devices with the DNS block it is linked to.
use crate::i18n::tr;
use crate::ids::new_id;
use serde_json::{Map, Value, json};

/// what a DNS rule does with the names it matches
pub const ACTIONS: [&str; 3] = ["server", "nxdomain", "null_ip"];
pub const RECORD_TYPES: [&str; 4] = ["A", "AAAA", "CNAME", "TXT"];
/// which addresses lookups return ("" = both)
pub const STRATEGIES: [&str; 5] = ["", "ipv4_only", "ipv6_only", "prefer_ipv4", "prefer_ipv6"];
/// the conditions a DNS rule can have (all told from the name)
pub const MATCH_KEYS: [&str; 4] = ["domain", "domain_suffix", "domain_keyword", "geosite"];
/// at most this many servers / rules / records
pub const MAX_ITEMS: usize = 200;

fn text(v: Option<&Value>, max: usize) -> String {
    crate::py::head(crate::py::strip(v.and_then(Value::as_str).unwrap_or("")), max)
}

fn id_of(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).filter(|s| !s.is_empty()).map_or_else(new_id, String::from)
}

fn items(raw: &Value, key: &str) -> Vec<Map<String, Value>> {
    raw.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .take(MAX_ITEMS)
        .cloned()
        .collect()
}

/// A record's name as stored: lower case, no final dot.
pub fn record_name(t: &str) -> String {
    crate::py::strip(t).trim_end_matches('.').to_lowercase()
}

/// The DNS settings of a block as read from the settings file (anything missing or wrong gets its default; what
/// the user typed stays as typed, so the editor can say what is wrong with it).
pub fn validate(raw: &Value) -> Value {
    let mut seen = std::collections::HashSet::new();
    let mut unique = |id: String| if seen.insert(id.clone()) { id } else { new_id() };
    let servers: Vec<Value> = items(raw, "servers")
        .iter()
        .map(|x| {
            json!({
                "id": unique(id_of(x.get("id"))),
                "name": text(x.get("name"), 60),
                "address": text(x.get("address"), 300),
                "via": x.get("via").and_then(Value::as_str).filter(|s| !s.is_empty()),
            })
        })
        .collect();
    let rules: Vec<Value> = items(raw, "rules")
        .iter()
        .map(|x| {
            let mut m = Map::new();
            for k in MATCH_KEYS {
                let list: Vec<String> = x
                    .get("match")
                    .and_then(|m| m.get(k))
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|t| crate::py::strip(t).to_lowercase())
                    .filter(|t| !t.is_empty())
                    .collect();
                if !list.is_empty() {
                    m.insert(k.into(), json!(list));
                }
            }
            let action = x.get("action").and_then(Value::as_str).filter(|a| ACTIONS.contains(a)).unwrap_or("server");
            json!({
                "id": unique(id_of(x.get("id"))),
                "name": text(x.get("name"), 60),
                "match": m,
                "action": action,
                "server": x.get("server").and_then(Value::as_str).filter(|s| !s.is_empty()),
            })
        })
        .collect();
    let records: Vec<Value> = items(raw, "records")
        .iter()
        .map(|x| {
            let t = x.get("type").and_then(Value::as_str).filter(|t| RECORD_TYPES.contains(t)).unwrap_or("A");
            json!({
                "id": unique(id_of(x.get("id"))),
                "name": record_name(x.get("name").and_then(Value::as_str).unwrap_or("")),
                "type": t,
                "value": text(x.get("value"), 255),
            })
        })
        .collect();
    let strategy = raw.get("strategy").and_then(Value::as_str).filter(|s| STRATEGIES.contains(s)).unwrap_or("");
    json!({
        "servers": servers,
        "rules": rules,
        "records": records,
        "final": raw.get("final").and_then(Value::as_str).filter(|s| !s.is_empty()),
        "race": raw.get("race") == Some(&json!(true)),
        "strategy": strategy,
    })
}

/// a name a record or rule can take: labels of letters, digits, '-' and '_' (one label is fine: "nas")
fn name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 253
        && n.split('.').all(|l| {
            !l.is_empty() && l.len() <= 63 && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

/// A record's name and value: what is wrong with them (None: usable).
pub fn record_error(r: &Value) -> Option<String> {
    let name = r["name"].as_str().unwrap_or("");
    let value = r["value"].as_str().unwrap_or("");
    let bare = name.strip_prefix("*.").unwrap_or(name);
    if !name_ok(bare) {
        return Some(tr("Record '{name}': enter a name like nas.home or *.dev.test").replace("{name}", name));
    }
    let ok = match r["type"].as_str().unwrap_or("A") {
        "A" => value.parse::<std::net::Ipv4Addr>().is_ok(),
        "AAAA" => value.parse::<std::net::Ipv6Addr>().is_ok(),
        "CNAME" => name_ok(value.trim_end_matches('.')),
        _ => !value.is_empty() && !value.contains(['"', '\\']),
    };
    (!ok).then(|| {
        let what = match r["type"].as_str().unwrap_or("A") {
            "A" => tr("an IPv4 address"),
            "AAAA" => tr("an IPv6 address"),
            "CNAME" => tr("a name"),
            _ => tr("some text (no quotes)"),
        };
        tr("Record '{name}': the value must be {what}").replace("{name}", name).replace("{what}", &what)
    })
}

/// A server's address as sing-box server fields (None: not a DNS server). Empty or "local" = the PC's DNS.
pub fn server_spec(address: &str) -> Option<Map<String, Value>> {
    let a = address.trim();
    if a.is_empty() || a.eq_ignore_ascii_case("local") {
        let mut m = Map::new();
        m.insert("type".into(), json!("local"));
        return Some(m);
    }
    crate::config::dns_server_spec(a).filter(|m| !m.is_empty())
}

/// What has to be fixed in a DNS block's settings.
pub fn errors(dns: &Value) -> Vec<String> {
    let mut errs = vec![];
    let servers: Vec<&Value> = dns["servers"].as_array().into_iter().flatten().collect();
    for (i, s) in servers.iter().enumerate() {
        if server_spec(s["address"].as_str().unwrap_or("")).is_none() {
            let name = s["name"].as_str().filter(|n| !n.is_empty()).map_or_else(|| (i + 1).to_string(), String::from);
            errs.push(
                tr("DNS server '{name}': the address is no DNS server (e.g. 1.1.1.1, tls://dns.google, https://dns.google/dns-query)")
                    .replace("{name}", &name),
            );
        }
    }
    let ids: Vec<&str> = servers.iter().filter_map(|s| s["id"].as_str()).collect();
    for r in dns["rules"].as_array().into_iter().flatten() {
        let name = r["name"].as_str().unwrap_or("");
        if r["match"].as_object().is_none_or(Map::is_empty) {
            errs.push(
                tr("DNS rule '{name}': add a condition (a domain, suffix, keyword or Geosite)").replace("{name}", name),
            );
        }
        if r["action"] == json!("server") && !r["server"].as_str().is_some_and(|s| ids.contains(&s)) {
            errs.push(tr("DNS rule '{name}': choose the server it asks").replace("{name}", name));
        }
    }
    for r in dns["records"].as_array().into_iter().flatten() {
        errs.extend(record_error(r));
    }
    errs
}

/// "2 servers · 3 rules · 1 record" (what the block's line on the canvas says)
pub fn summary(dns: &Value) -> String {
    let n = |k: &str| dns[k].as_array().map_or(0, Vec::len);
    let mut parts = vec![];
    let servers = n("servers");
    parts.push(if servers == 0 { tr("this PC's DNS") } else { tr("{n} servers").replace("{n}", &servers.to_string()) });
    if n("rules") > 0 {
        parts.push(tr("{n} rules").replace("{n}", &n("rules").to_string()));
    }
    if n("records") > 0 {
        parts.push(tr("{n} records").replace("{n}", &n("records").to_string()));
    }
    parts.join(" · ")
}

/// a new DNS block's settings: one server (Cloudflare), nothing else
pub fn new_settings() -> Value {
    validate(&json!({"servers": [{"name": "Cloudflare", "address": "1.1.1.1"}]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_keeps_what_was_typed_and_drops_the_rest() {
        let d = validate(&json!({
            "servers": [{"id": "s", "name": " A ", "address": " tls://dns.google ", "via": ""}, "junk"],
            "rules": [{"id": "s", "name": "ads", "match": {"domain_suffix": [" Ads.COM ", ""], "ip_cidr": ["1.2.3.4"]},
                       "action": "odd", "server": "s"}],
            "records": [{"name": "NAS.Home.", "type": "MX", "value": " 10.0.0.2 "}],
            "final": "s", "race": 1, "strategy": "ipv4_only",
        }));
        assert_eq!(d["servers"], json!([{"id": "s", "name": "A", "address": "tls://dns.google", "via": null}]));
        let r = &d["rules"][0];
        assert_ne!(r["id"], json!("s"), "ids stay unique");
        assert_eq!(r["match"], json!({"domain_suffix": ["ads.com"]}));
        assert_eq!(r["action"], json!("server"));
        assert_eq!(d["records"][0]["name"], json!("nas.home"));
        assert_eq!(d["records"][0]["type"], json!("A"));
        assert_eq!(d["records"][0]["value"], json!("10.0.0.2"));
        assert_eq!(d["race"], json!(false));
        assert_eq!(d["strategy"], json!("ipv4_only"));
        assert_eq!(validate(&json!(null))["servers"], json!([]));
    }

    #[test]
    fn what_is_wrong() {
        let rec = |n: &str, t: &str, v: &str| record_error(&json!({"name": n, "type": t, "value": v}));
        assert_eq!(rec("nas.home", "A", "192.168.0.10"), None);
        assert_eq!(rec("nas", "AAAA", "fd00::10"), None);
        assert_eq!(rec("*.dev.test", "CNAME", "web.test."), None);
        assert_eq!(rec("x.test", "TXT", "v=spf1 -all"), None);
        assert!(rec("nas.home", "A", "fd00::1").is_some());
        assert!(rec("bad name", "A", "1.2.3.4").is_some());
        assert!(rec("x.test", "TXT", "say \"hi\"").is_some());
        let d = validate(&json!({
            "servers": [{"id": "a", "name": "A", "address": "ftp://x"}, {"id": "b", "address": "local"}],
            "rules": [{"name": "r", "match": {}, "action": "server", "server": "zz"}],
        }));
        let errs = errors(&d);
        assert_eq!(errs.len(), 3, "{errs:?}");
        assert!(server_spec("").is_some() && server_spec("https://dns.google/dns-query").is_some());
        assert!(server_spec("ftp://x").is_none());
    }
}
