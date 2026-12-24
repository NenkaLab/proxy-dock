//! The rule tester: which way a card would send a connection (a site or an address, a port, the program, the
//! client), following its router rules the way sing-box checks them. What its settings do not tell (a name's
//! addresses, what a GeoIP / Geosite category or a rule list has) comes from [`Facts`]; without them, or where they
//! cannot be had, such rules are named in the answer and taken as not matching.

use crate::i18n::tr;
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

/// What has to be found out while a card's rules are followed (`rulefacts::Real`).
pub trait Facts {
    /// the addresses of a site's name
    fn addresses(&mut self, host: &str) -> Result<Vec<IpAddr>, String>;
    /// whether the "geoip" / "geosite" category or the "list" `name` has one of `items` (a name, addresses)
    fn in_set(&mut self, kind: &str, name: &str, items: &[String]) -> Result<bool, String>;
}

/// what a card refuses before its rules are looked at
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Refused {
    NotAllowed,
    Private,
}

/// The answer: the rule that took it (None: the card's default way), the exit block, the rules that could not
/// be checked on the way there
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Outcome {
    pub rule: Option<String>,
    /// the rule's place among the card's "routes"
    pub at: Option<usize>,
    pub block: Option<String>,
    pub unknown: Vec<String>,
    /// why they could not
    pub why: Option<String>,
    /// the category or list that decided it: its kind and name
    pub by: Option<(String, String)>,
    /// the name's addresses, when it was looked up
    pub addresses: Vec<IpAddr>,
    /// the card itself refuses it
    pub refused: Option<Refused>,
    /// the lookup failed: the connection ends there
    pub failed: Option<String>,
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

/// what is known while the rules are followed
struct Known<'a> {
    facts: Option<&'a mut dyn Facts>,
    /// the destination: a name (""), and its addresses as far as they are known
    name: String,
    ips: Vec<IpAddr>,
    looked: bool,
    why: Option<String>,
    by: Option<(String, String)>,
}

impl Known<'_> {
    /// the name's addresses from here on (a card looks a name up once)
    fn look_up(&mut self) -> Result<(), String> {
        if self.looked || self.name.is_empty() {
            return Ok(());
        }
        let Some(f) = self.facts.as_mut() else { return Ok(()) };
        self.looked = true;
        self.ips = f.addresses(&self.name)?;
        if self.ips.is_empty() { Err(tr("it has no address")) } else { Ok(()) }
    }

    /// whether one of the categories / lists of a rule has the destination (None: not known)
    fn in_sets(&mut self, m: &Value) -> Option<bool> {
        let mut known = true;
        for (key, kind) in [("geosite", "geosite"), ("geoip", "geoip"), ("rule_list", "list")] {
            for set in m[key].as_array().into_iter().flatten().filter_map(Value::as_str) {
                let mut items: Vec<String> = vec![];
                if kind != "geoip" && !self.name.is_empty() {
                    items.push(self.name.clone());
                }
                if kind != "geosite" {
                    items.extend(self.ips.iter().map(IpAddr::to_string));
                }
                if items.is_empty() {
                    // (by address, of a name that was not looked up)
                    known &= kind == "geosite" || self.looked;
                    continue;
                }
                match self.facts.as_mut().map(|f| f.in_set(kind, set, &items)) {
                    Some(Ok(true)) => {
                        self.by = Some((kind.into(), set.into()));
                        return Some(true);
                    }
                    Some(Ok(false)) => {}
                    Some(Err(e)) => {
                        self.why = Some(e);
                        known = false;
                    }
                    None => known = false,
                }
            }
        }
        known.then_some(false)
    }
}

/// One condition set (one router rule): the destination conditions are any-of, then the port, the client and
/// the program must each hold (sing-box's order of a default rule)
fn check(p: &Value, m: &Value, q: &Query, k: &mut Known) -> Verdict {
    if let Some(tag) = m["switch"].as_str() {
        let now = p["switches"].as_array().into_iter().flatten().find(|s| s["tag"] == tag);
        return if now.is_some_and(|s| s["on"] == m["on"]) { Verdict::Yes } else { Verdict::No };
    }
    let mut dest_set = false;
    let mut dest_yes = false;
    let mut dest_unknown = false;
    let host = k.name.clone();
    if !host.is_empty() {
        let d = strs(&m["domain"]);
        let s = strs(&m["domain_suffix"]);
        let words = strs(&m["domain_keyword"]);
        dest_set |= !(d.is_empty() && s.is_empty() && words.is_empty());
        dest_yes |= d.iter().any(|x| x.trim_end_matches('.') == host);
        dest_yes |= s.iter().any(|x| {
            let x = x.trim_start_matches('*').trim_start_matches('.').trim_end_matches('.');
            host == x || host.ends_with(&format!(".{x}"))
        });
        dest_yes |= words.iter().any(|x| host.contains(x.as_str()));
    } else {
        dest_set |= m["domain"].is_array() || m["domain_suffix"].is_array() || m["domain_keyword"].is_array();
    }
    let c = strs(&m["ip_cidr"]);
    if !c.is_empty() {
        dest_set = true;
        dest_yes |= k.ips.iter().any(|ip| c.iter().any(|x| in_cidr(*ip, x)));
    }
    if m["ip_private"] == Value::Bool(true) {
        dest_set = true;
        dest_yes |= k.ips.iter().any(|ip| is_private(*ip));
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
    // (last: what takes a download or a lookup is asked only when it decides)
    if m["geoip"].is_array() || m["geosite"].is_array() || m["rule_list"].is_array() {
        dest_set = true;
        if !dest_yes {
            match k.in_sets(m) {
                Some(yes) => dest_yes = yes,
                None => dest_unknown = true,
            }
        }
    }
    if dest_set && !dest_yes && !dest_unknown {
        return Verdict::No;
    }
    if (dest_set && !dest_yes) || proc_unknown { Verdict::Unknown } else { Verdict::Yes }
}

/// Which way card `p` (a compiled proxy: `routes`, `exit`) sends `q`, as far as its settings tell
pub fn test(p: &Value, q: &Query) -> Outcome {
    judge(p, None, q, None)
}

/// Which way card `p` sends `q`, with what else has to be known; `cfg` (its effective settings): also whether the
/// card refuses it before its rules (the allowed sites, private addresses).
pub fn judge(p: &Value, cfg: Option<&Value>, q: &Query, facts: Option<&mut dyn Facts>) -> Outcome {
    let host = q.host.trim().trim_end_matches('.').to_lowercase();
    let ip: Option<IpAddr> = host.trim_matches(['[', ']']).parse().ok();
    let mut k = Known {
        facts,
        name: if ip.is_some() { String::new() } else { host },
        ips: ip.into_iter().collect(),
        looked: false,
        why: None,
        by: None,
    };
    let mut out = follow(p, cfg, q, &mut k);
    if k.looked {
        out.addresses = k.ips;
    }
    if !out.unknown.is_empty() {
        out.why = k.why;
    }
    out.by = k.by.filter(|_| out.rule.is_some());
    out
}

fn follow(p: &Value, cfg: Option<&Value>, q: &Query, k: &mut Known) -> Outcome {
    let mut out = Outcome::default();
    if let Some(cfg) = cfg {
        match refused(p, cfg, k) {
            Ok(None) => {}
            Ok(why) => return Outcome { refused: why, ..out },
            Err(e) => return Outcome { failed: Some(e), ..out },
        }
    }
    for (at, r) in p["routes"].as_array().into_iter().flatten().enumerate() {
        if crate::rulefacts::needs_address(r) && crate::singbox::compile::switches_hold(p, r) {
            // (sing-box looks a name up before its first rule about addresses, whether that rule takes it or not)
            if let Err(e) = k.look_up() {
                return Outcome { failed: Some(e), ..out };
            }
        }
        k.by = None;
        let mut unknown = false;
        let mut no = false;
        for m in r["match"].as_array().into_iter().flatten() {
            match check(p, m, q, k) {
                Verdict::No => no = true,
                Verdict::Unknown => unknown = true,
                Verdict::Yes => {}
            }
            if no {
                break;
            }
        }
        if no {
            continue;
        }
        let name = r["name"].as_str().unwrap_or("").to_string();
        if unknown {
            out.unknown.push(name);
            continue;
        }
        return Outcome { rule: Some(name), at: Some(at), block: r["block"].as_str().map(String::from), ..out };
    }
    Outcome { block: p["exit"].as_str().map(String::from), ..out }
}

/// Whether the card refuses the destination before its rules (`compile::route`'s first ones).
fn refused(p: &Value, cfg: &Value, k: &mut Known) -> Result<Option<Refused>, String> {
    let allowed = strs(&cfg["allowed_domains"]);
    if !allowed.iter().any(|d| d == "*") {
        let ok = allowed.iter().map(|d| d.trim_end_matches('.')).any(|d| match d.strip_prefix("*.") {
            Some(s) => k.name == s || k.name.ends_with(&format!(".{s}")),
            None => {
                (!k.name.is_empty() && k.name == d)
                    || d.trim_matches(['[', ']']).parse().is_ok_and(|a: IpAddr| k.ips.contains(&a))
            }
        });
        if !ok {
            return Ok(Some(Refused::NotAllowed));
        }
    }
    if cfg["block_private"] == Value::Bool(true) {
        if crate::singbox::compile::default_way(p).1["type"] == "direct" {
            k.look_up()?;
        }
        let local = k.name == "localhost" || k.name.ends_with(".localhost");
        let inside =
            |ip: &IpAddr| is_private(*ip) || crate::singbox::compile::EXTRA_INTERNAL.iter().any(|c| in_cidr(*ip, c));
        if local || k.ips.iter().any(inside) {
            return Ok(Some(Refused::Private));
        }
    }
    Ok(None)
}

/// The answer in words, the outcome first (`name_of`: a block's name; `host`: what was asked about).
pub fn told(o: &Outcome, host: &str, name_of: &dyn Fn(&str) -> String) -> Vec<String> {
    let mut lines = vec![];
    let exit = o.block.as_deref().filter(|b| !b.is_empty()).map_or_else(|| tr("not connected"), name_of);
    lines.push(match (&o.failed, o.refused, &o.rule) {
        (Some(e), ..) => {
            tr("The name could not be looked up, so the connection ends here: {error}").replace("{error}", e)
        }
        (_, Some(Refused::NotAllowed), _) => tr("The card refuses it: it is not in the allow list"),
        (_, Some(Refused::Private), _) => tr("The card refuses it: private addresses are blocked"),
        (.., Some(r)) => tr("Rule '{rule}' takes it → {exit}").replace("{rule}", r).replace("{exit}", &exit),
        _ => tr("No rule takes it: the default way → {exit}").replace("{exit}", &exit),
    });
    if !o.addresses.is_empty() {
        const SHOWN: usize = 4;
        let mut list: Vec<String> = o.addresses.iter().take(SHOWN).map(IpAddr::to_string).collect();
        if o.addresses.len() > SHOWN {
            list.push("…".into());
        }
        lines.push(
            tr("Looked up as the card does: {host} = {addresses}")
                .replace("{host}", host)
                .replace("{addresses}", &list.join(", ")),
        );
    }
    if let Some((kind, name)) = &o.by {
        let label = match kind.as_str() {
            "geoip" => tr("GeoIP country"),
            "geosite" => tr("Geosite category"),
            _ => tr("Rule list"),
        };
        lines.push(tr("It is in {list}").replace("{list}", &format!("{label}: {name}")));
    }
    if !o.unknown.is_empty() {
        lines.push(
            tr("Could not be checked: {rules}. If one of them matches, it goes there instead")
                .replace("{rules}", &o.unknown.join(", ")),
        );
        lines.extend(o.why.clone());
    }
    lines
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
        assert_eq!((o.rule.clone(), o.block.as_deref(), o.unknown), (None, Some("d"), vec!["geo".to_string()]));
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

    /// a made-up world: a name's address, and one list
    struct World(Vec<String>);

    impl Facts for World {
        fn addresses(&mut self, host: &str) -> Result<Vec<IpAddr>, String> {
            self.0.push(format!("look {host}"));
            match host {
                "gone.test" => Err("no such name".into()),
                "nas.test" => Ok(vec![[192, 168, 0, 9].into()]),
                _ => Ok(vec![[1, 2, 3, 4].into(), [5, 6, 7, 8].into()]),
            }
        }
        fn in_set(&mut self, kind: &str, name: &str, items: &[String]) -> Result<bool, String> {
            self.0.push(format!("{kind} {name}"));
            match (kind, name) {
                ("geoip", "kr") => Ok(items.iter().any(|x| x == "5.6.7.8")),
                ("geosite", "news") => Ok(items == ["a.news.test"]),
                ("list", "down") => Err("no net".into()),
                _ => Ok(false),
            }
        }
    }

    #[test]
    fn categories_and_addresses_as_the_card_finds_them() {
        let p = json!({"exit": "d", "outbound": {"type": "socks5"}, "routes": [
            {"name": "news", "block": "n", "match": [{"geosite": ["news"]}]},
            {"name": "own", "block": "o", "match": [{"domain": ["own.test"], "port": ["22"], "geosite": ["x"]}]},
            {"name": "kr", "block": "k", "match": [{"geoip": ["jp", "kr"], "port": ["443"]}]},
            {"name": "list", "block": "l", "match": [{"rule_list": ["down"]}]},
        ]});
        let ask = |host: &str, port: u16| {
            let mut w = World(vec![]);
            (judge(&p, None, &q(host, port), Some(&mut w)), w.0)
        };
        // by its name: nothing is looked up
        let (o, asked) = ask("A.news.test", 443);
        assert_eq!((o.block.as_deref(), asked.len()), (Some("n"), 1));
        assert_eq!(o.by, Some(("geosite".into(), "news".into())));
        // by one of its addresses
        let (o, asked) = ask("b.test", 443);
        assert_eq!((o.rule.as_deref(), o.addresses.len()), (Some("kr"), 2));
        assert_eq!(asked, ["geosite news", "look b.test", "geoip jp", "geoip kr"]);
        // a list that cannot be had is named, with the reason
        let (o, _) = ask("b.test", 80);
        assert_eq!((o.block.as_deref(), o.unknown, o.why.as_deref()), (Some("d"), vec!["list".into()], Some("no net")));
        assert!(o.by.is_none());
        // no address: the card gives up at its first rule about addresses
        let (o, _) = ask("gone.test", 443);
        assert_eq!((o.block, o.failed.as_deref()), (None, Some("no such name")));
        // an address needs no lookup
        assert_eq!(ask("5.6.7.8", 443).1, ["geoip jp", "geoip kr"]);
    }

    #[test]
    fn what_a_card_refuses_first() {
        let p = json!({"exit": "d", "outbound": {"type": "direct"}, "routes": [
            {"name": "all", "block": "a", "match": [{"port": ["443"]}]}]});
        let ask = |cfg: Value, host: &str| judge(&p, Some(&cfg), &q(host, 443), Some(&mut World(vec![]))).refused;
        let open = json!({"allowed_domains": ["*"], "block_private": true});
        assert_eq!(ask(open.clone(), "nas.test"), Some(Refused::Private));
        assert_eq!(ask(open.clone(), "x.localhost"), Some(Refused::Private));
        assert_eq!(ask(open, "b.test"), None);
        let some = json!({"allowed_domains": ["*.b.test", "9.9.9.9"], "block_private": false});
        assert_eq!(ask(some.clone(), "x.b.test"), None);
        assert_eq!(ask(some.clone(), "9.9.9.9"), None);
        assert_eq!(ask(some, "xb.test"), Some(Refused::NotAllowed));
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
