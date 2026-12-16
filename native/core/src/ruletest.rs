//! The rule tester: which way a card would send a connection (a site or an address, a port, the program, the
//! client), following its router rules the way sing-box checks them. Rules with GeoIP / GeoSite need data this
//! side does not read: they are named in the answer and taken as not matching.

use serde_json::Value;
use std::net::IpAddr;

/// what is being sent: a site name or an address, its port, the program (file name), the client's address
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub host: String,
    pub port: u16,
    pub process: String,
    pub source: Option<IpAddr>,
}

/// The answer: the rule that took it (None: the card's default way), the exit block, the rules that could not
/// be checked (GeoIP / GeoSite) on the way there
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub rule: Option<String>,
    pub block: Option<String>,
    pub unknown: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Verdict {
    Yes,
    No,
    Unknown,
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(|s| s.trim().to_lowercase()).collect()
}

/// a program condition (lower-case entries: file names, or paths of one file) against the program asked about
/// (a file name or a path): a path entry asked about by name alone cannot be told
fn program_verdict(entries: &[String], asked: &str) -> Verdict {
    let norm = |p: &str| p.trim().to_lowercase().replace('/', "\\");
    let base = |p: &str| norm(p).rsplit('\\').next().unwrap_or_default().to_string();
    let asked_path = crate::singbox::compile::is_program_path(asked);
    let mut unknown = false;
    for e in entries {
        if !crate::singbox::compile::is_program_path(e) {
            if *e == base(asked) {
                return Verdict::Yes;
            }
        } else if asked_path {
            if norm(e) == norm(asked) {
                return Verdict::Yes;
            }
        } else if base(e) == base(asked) {
            unknown = true;
        }
    }
    if unknown { Verdict::Unknown } else { Verdict::No }
}

/// whether `s` is an address or an address range ("10.0.0.0/8")
pub fn parse_cidr(s: &str) -> Option<IpAddr> {
    let (a, p) = s.split_once('/').unwrap_or((s, "0"));
    p.parse::<u8>().ok()?;
    a.parse::<IpAddr>().ok()
}

pub fn in_cidr(ip: IpAddr, cidr: &str) -> bool {
    let (a, p) = cidr.split_once('/').unwrap_or((cidr, ""));
    let Ok(net) = a.parse::<IpAddr>() else { return false };
    match (ip, net) {
        (IpAddr::V4(x), IpAddr::V4(n)) => {
            let p: u32 = p.parse().unwrap_or(32).min(32);
            let mask = if p == 0 { 0 } else { u32::MAX << (32 - p) };
            u32::from(x) & mask == u32::from(n) & mask
        }
        (IpAddr::V6(x), IpAddr::V6(n)) => {
            let p: u32 = p.parse().unwrap_or(128).min(128);
            let mask = if p == 0 { 0 } else { u128::MAX << (128 - p) };
            u128::from(x) & mask == u128::from(n) & mask
        }
        _ => false,
    }
}

/// sing-box's `ip_is_private`: private, loopback, link-local and the like
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_private() || v.is_loopback() || v.is_link_local() || in_cidr(ip, "100.64.0.0/10"),
        IpAddr::V6(_) => ["fc00::/7", "fe80::/10", "::1/128"].iter().any(|c| in_cidr(ip, c)),
    }
}

/// One condition set (one router rule): the destination conditions are any-of, then the port, the client and
/// the program must each hold (sing-box's order of a default rule)
fn check(m: &Value, q: &Query) -> Verdict {
    let host = q.host.trim().trim_end_matches('.').to_lowercase();
    let ip: Option<IpAddr> = host.trim_matches(['[', ']']).parse().ok();
    let mut dest_set = false;
    let mut dest_yes = false;
    let mut dest_unknown = false;
    if ip.is_none() {
        let d = strs(&m["domain"]);
        let s = strs(&m["domain_suffix"]);
        let k = strs(&m["domain_keyword"]);
        dest_set |= !(d.is_empty() && s.is_empty() && k.is_empty());
        dest_yes |= d.iter().any(|x| x.trim_end_matches('.') == host);
        dest_yes |= s.iter().any(|x| {
            let x = x.trim_start_matches('*').trim_start_matches('.').trim_end_matches('.');
            host == x || host.ends_with(&format!(".{x}"))
        });
        dest_yes |= k.iter().any(|x| host.contains(x.as_str()));
    } else {
        dest_set |= m["domain"].is_array() || m["domain_suffix"].is_array() || m["domain_keyword"].is_array();
    }
    let c = strs(&m["ip_cidr"]);
    if !c.is_empty() {
        dest_set = true;
        dest_yes |= ip.is_some_and(|ip| c.iter().any(|x| in_cidr(ip, x)));
    }
    if m["ip_private"] == Value::Bool(true) {
        dest_set = true;
        dest_yes |= ip.is_some_and(is_private);
    }
    if m["geoip"].is_array() || m["geosite"].is_array() || m["rule_list"].is_array() {
        dest_set = true;
        dest_unknown = true;
    }
    if dest_set && !dest_yes && !dest_unknown {
        return Verdict::No;
    }
    let ports = strs(&m["port"]);
    if !ports.is_empty() {
        let ok = ports.iter().any(|p| match p.split_once('-') {
            Some((a, b)) => {
                let (a, b) = (a.trim().parse().unwrap_or(1), b.trim().parse().unwrap_or(0));
                (a..=b).contains(&q.port)
            }
            None => p.parse() == Ok(q.port),
        });
        if !ok {
            return Verdict::No;
        }
    }
    let src = strs(&m["source_ip_cidr"]);
    if !src.is_empty() {
        let from = q.source.unwrap_or(IpAddr::from([127, 0, 0, 1]));
        if !src.iter().any(|x| in_cidr(from, x)) {
            return Verdict::No;
        }
    }
    let procs = strs(&m["process_name"]);
    let mut proc_unknown = false;
    if !procs.is_empty() {
        match program_verdict(&procs, &q.process) {
            Verdict::No => return Verdict::No,
            Verdict::Unknown => proc_unknown = true,
            Verdict::Yes => {}
        }
    }
    if (dest_set && !dest_yes) || proc_unknown { Verdict::Unknown } else { Verdict::Yes }
}

/// Which way card `p` (a compiled proxy: `routes`, `exit`) sends `q`
pub fn test(p: &Value, q: &Query) -> Outcome {
    let mut unknown = vec![];
    for r in p["routes"].as_array().into_iter().flatten() {
        let conds: Vec<Verdict> = r["match"].as_array().into_iter().flatten().map(|m| check(m, q)).collect();
        if conds.contains(&Verdict::No) {
            continue;
        }
        let name = r["name"].as_str().unwrap_or("").to_string();
        if conds.contains(&Verdict::Unknown) {
            unknown.push(name);
            continue;
        }
        return Outcome { rule: Some(name), block: r["block"].as_str().map(String::from), unknown };
    }
    Outcome { rule: None, block: p["exit"].as_str().map(String::from), unknown }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn q(host: &str, port: u16) -> Query {
        Query { host: host.into(), port, ..Default::default() }
    }

    #[test]
    fn rules_in_order() {
        let p = json!({"exit": "d", "routes": [
            {"name": "ads", "block": "b", "match": [{"domain_keyword": ["ads"]}]},
            {"name": "work", "block": "w", "match": [{"domain_suffix": ["corp.example"], "port": ["443", "8000-8100"]}]},
            {"name": "lan", "block": "l", "match": [{"ip_cidr": ["192.168.0.0/16"]}, {"source_ip_cidr": ["10.0.0.5"]}]},
            {"name": "geo", "block": "g", "match": [{"geoip": ["kr"]}]},
            {"name": "app", "block": "a", "match": [{"process_name": ["Telegram.exe"]}]},
        ]});
        let t = |q: &Query| test(&p, q);
        assert_eq!(t(&q("ads.example.com", 80)).rule.as_deref(), Some("ads"));
        assert_eq!(t(&q("git.corp.example", 8080)).block.as_deref(), Some("w"));
        assert_eq!(t(&q("corp.example", 443)).block.as_deref(), Some("w"));
        assert_ne!(t(&q("xcorp.example", 443)).block.as_deref(), Some("w"));
        assert_ne!(t(&q("git.corp.example", 22)).block.as_deref(), Some("w"));
        // both conditions of a nested rule
        let mut lan = q("192.168.1.9", 80);
        assert_ne!(t(&lan).block.as_deref(), Some("l"));
        lan.source = "10.0.0.5".parse().ok();
        assert_eq!(t(&lan).block.as_deref(), Some("l"));
        // GeoIP is named, not decided; the default way after it
        let o = t(&q("example.org", 443));
        assert_eq!((o.rule, o.block.as_deref(), o.unknown), (None, Some("d"), vec!["geo".to_string()]));
        let mut app = q("example.org", 443);
        app.process = "telegram.exe".into();
        assert_eq!(t(&app).block.as_deref(), Some("a"));
        app.process = r"C:\Apps\Telegram.EXE".into();
        assert_eq!(t(&app).block.as_deref(), Some("a"));
    }

    #[test]
    fn programs_by_path() {
        let p = json!({"exit": "d", "routes": [
            {"name": "game", "block": "g", "match": [{"process_name": [r"C:\Games\game.exe"]}]},
        ]});
        let mut a = q("example.org", 443);
        a.process = r"c:/games/GAME.exe".into();
        assert_eq!(test(&p, &a).block.as_deref(), Some("g"));
        a.process = r"D:\Other\game.exe".into();
        assert_eq!(test(&p, &a).block.as_deref(), Some("d"));
        // by name alone it may or may not be that file
        a.process = "game.exe".into();
        let o = test(&p, &a);
        assert_eq!((o.block.as_deref(), o.unknown), (Some("d"), vec!["game".to_string()]));
        a.process = "other.exe".into();
        assert_eq!(test(&p, &a).unknown, Vec::<String>::new());
    }

    #[test]
    fn private_addresses() {
        let p = json!({"exit": "d", "routes": [{"name": "p", "block": "x", "match": [{"ip_private": true}]}]});
        assert_eq!(test(&p, &q("10.1.2.3", 1)).block.as_deref(), Some("x"));
        assert_eq!(test(&p, &q("fe80::1", 1)).block.as_deref(), Some("x"));
        assert_eq!(test(&p, &q("8.8.8.8", 1)).block.as_deref(), Some("d"));
        // a name is not an address: an IP-only rule does not take it
        assert_eq!(test(&p, &q("router.local", 1)).block.as_deref(), Some("d"));
    }
}
