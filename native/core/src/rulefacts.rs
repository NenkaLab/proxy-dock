//! What the rule tester needs to know from outside a card's settings, asked for the way the running card would: the
//! addresses of a site's name (from the card's own DNS servers and DNS block, else this PC's) and whether a GeoIP /
//! Geosite category or a rule list has it (the same downloaded files, matched by sing-box itself).

use crate::bypass::Hidden;
use crate::i18n::tr;
use crate::ruletest::Facts;
use crate::singbox::process::{Engine, EngineEnv, Hooks};
use crate::singbox::{compile, guard, rulesets};
use crate::sync::Locked;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// The facts for one question about `proxy` (blocks: it downloads, looks up and runs sing-box).
pub struct Real<'a> {
    pub proxy: &'a Value,
    pub glob: &'a Map<String, Value>,
    /// where the cards' rule-sets are
    pub ruleset_dir: PathBuf,
    pub run_dir: PathBuf,
}

/// the card that only answers lookups, as `proxy` would make them
const RESOLVER: &str = "__resolve__";

impl Real<'_> {
    fn exe(&self) -> Result<PathBuf, String> {
        crate::singbox::find_binary(self.glob).ok_or_else(|| tr("sing-box was not found"))
    }

    fn set(&self, kind: &str, name: &str) -> Result<PathBuf, String> {
        let item = [(kind.to_string(), name.to_string())];
        let got = rulesets::ensure_in(&self.ruleset_dir, &item, &rulesets::http_get, &|_| {})?;
        got.into_iter().next().map(|(_, p)| p.into()).ok_or_else(|| tr("no rules found in it"))
    }

    /// `host` asked of a sing-box with this card's DNS settings (its servers may be reached through its exit)
    fn ask_card(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        let port = crate::util::free_port_tcp_udp([127, 0, 0, 1].into()).map_err(|e| e.to_string())?;
        let mut p = self.proxy.clone();
        p["id"] = json!(RESOLVER);
        p["inbound"] = json!({"type": "dns", "host": "127.0.0.1", "port": port});
        p["routes"] = json!([]);
        if let Some(o) = p.as_object_mut() {
            o.remove("live");
        }
        let need = rulesets::needed(&p);
        let sets = rulesets::ensure_in(&self.ruleset_dir, &need, &rulesets::http_get, &|_| {})?;
        let env = EngineEnv {
            exe: self.exe()?,
            run_dir: self.run_dir.clone(),
            bans_path: guard::bans_path(),
            rulesets: sets,
            cert: None,
            exclude_paths: vec![],
            helper: None,
            bypass: vec![],
            app_on: true,
        };
        let hooks = Hooks { log: std::sync::Arc::new(|_, _| {}), died: std::sync::Arc::new(|_| {}) };
        // (one at a time: the engine goes by its card's id)
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.locked();
        let mut engine = Engine::start(&p, self.glob, &env, hooks).map_err(|e| match e {
            crate::singbox::process::StartError::Other(t) => t,
            _ => tr("sing-box did not start in time"),
        })?;
        let got = [1u16, 28].map(|kind| ask(port, host, kind));
        engine.stop();
        let mut out = vec![];
        let mut why = None;
        for r in got {
            match r {
                Ok(ips) => out.extend(ips),
                Err(e) => why = Some(e),
            }
        }
        match why {
            Some(e) if out.is_empty() => Err(e),
            _ => Ok(out),
        }
    }
}

impl Facts for Real<'_> {
    fn addresses(&mut self, host: &str) -> Result<Vec<IpAddr>, String> {
        let cfg = Value::Object(crate::config::resolve(self.proxy, self.glob));
        let own_dns = self.proxy["dns"].is_object() || cfg["dns_server"].as_str().is_some_and(|s| !s.is_empty());
        if own_dns {
            return self.ask_card(host);
        }
        let mut out: Vec<IpAddr> = vec![];
        for a in (host, 0).to_socket_addrs().map_err(|e| crate::probe::describe_error(&e))? {
            if !out.contains(&a.ip()) {
                out.push(a.ip());
            }
        }
        Ok(out)
    }

    fn in_set(&mut self, kind: &str, name: &str, items: &[String]) -> Result<bool, String> {
        let file = self.set(kind, name)?;
        let exe = self.exe()?;
        // (each starts a sing-box: side by side)
        let answers: Vec<Result<bool, String>> = std::thread::scope(|s| {
            let runs: Vec<_> = items.iter().map(|x| s.spawn(|| matches(&exe, &file, x))).collect();
            runs.into_iter().map(|r| r.join().unwrap_or_else(|_| Err("?".into()))).collect()
        });
        if answers.contains(&Ok(true)) {
            return Ok(true);
        }
        answers.into_iter().collect::<Result<Vec<bool>, String>>().map(|_| false)
    }
}

/// Whether the rule-set in `file` has `item` (a name or an address), as sing-box says; its answer is kept while the
/// file stays the same.
fn matches(exe: &Path, file: &Path, item: &str) -> Result<bool, String> {
    type Known = HashMap<(PathBuf, String), (Option<SystemTime>, bool)>;
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    let changed = std::fs::metadata(file).and_then(|m| m.modified()).ok();
    let key = (file.to_path_buf(), item.to_string());
    if let Some((at, yes)) = KNOWN.locked().get_or_insert_default().get(&key)
        && *at == changed
    {
        return Ok(*yes);
    }
    let format = if file.extension().is_some_and(|e| e == "json") { "source" } else { "binary" };
    let out = Command::new(exe)
        .args(["rule-set", "match", "--disable-color", "-f", format])
        .arg(file)
        .arg(item)
        .stdin(std::process::Stdio::null())
        .creation_flags_hidden()
        .output()
        .map_err(|e| e.to_string())?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if !out.status.success() {
        return Err(crate::log::clean(text.lines().last().unwrap_or("?")));
    }
    let yes = text.lines().any(|l| l.contains("match rules."));
    let mut known = KNOWN.locked();
    let known = known.get_or_insert_default();
    if known.len() > 2000 {
        known.clear();
    }
    known.insert(key, (changed, yes));
    Ok(yes)
}

/// The addresses a DNS server on this PC gives for `host` (`kind`: 1 = A, 28 = AAAA).
fn ask(port: u16, host: &str, kind: u16) -> Result<Vec<IpAddr>, String> {
    let fail = |e: std::io::Error| crate::probe::describe_error(&e);
    let mut q = vec![0x51, kind as u8, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for part in host.trim_end_matches('.').split('.') {
        if part.is_empty() || part.len() > 63 {
            return Err(tr("Not a site name"));
        }
        q.push(part.len() as u8);
        q.extend_from_slice(part.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&kind.to_be_bytes());
    q.extend_from_slice(&[0, 1]);
    let s = UdpSocket::bind("127.0.0.1:0").map_err(fail)?;
    s.set_read_timeout(Some(Duration::from_secs(5))).map_err(fail)?;
    s.connect(("127.0.0.1", port)).map_err(fail)?;
    let mut buf = [0u8; 4096];
    let mut last = std::io::Error::from(std::io::ErrorKind::TimedOut);
    for _ in 0..2 {
        s.send(&q).map_err(fail)?;
        match s.recv(&mut buf) {
            Ok(n) if n >= 12 && buf[..2] == q[..2] => return answers(&buf[..n], kind),
            Ok(_) => {}
            Err(e) => last = e,
        }
    }
    Err(fail(last))
}

/// the addresses in a DNS answer
fn answers(r: &[u8], kind: u16) -> Result<Vec<IpAddr>, String> {
    let short = || tr("Not a DNS answer");
    match r[3] & 0x0f {
        0 => {}
        3 => return Err(tr("no such name")),
        c => return Err(tr("The DNS server refused ({code})").replace("{code}", &c.to_string())),
    }
    let two = |i: usize| r.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
    // past a name: labels, or a pointer
    let skip = |mut i: usize| loop {
        match *r.get(i)? {
            0 => return Some(i + 1),
            n if n & 0xc0 == 0xc0 => return Some(i + 2),
            n => i += 1 + n as usize,
        }
    };
    let mut i = 12;
    for _ in 0..two(4).ok_or_else(short)? {
        i = skip(i).ok_or_else(short)? + 4;
    }
    let mut out = vec![];
    for _ in 0..two(6).ok_or_else(short)? {
        i = skip(i).ok_or_else(short)?;
        let (t, len) = (two(i).ok_or_else(short)?, two(i + 8).ok_or_else(short)?);
        let data = r.get(i + 10..i + 10 + len).ok_or_else(short)?;
        if t == kind as usize {
            if let Ok(a) = <[u8; 4]>::try_from(data) {
                out.push(Ipv4Addr::from(a).into());
            } else if let Ok(a) = <[u8; 16]>::try_from(data) {
                out.push(Ipv6Addr::from(a).into());
            }
        }
        i += 10 + len;
    }
    Ok(out)
}

/// Whether the rule tester can start at a block: a card that takes connections, a router, an IF.
pub fn askable(g: &crate::graph::Obj, key: &str) -> bool {
    match crate::graph::find(g, key) {
        Some(("inbound", n)) => n["inbound"]["type"] != json!("dns"),
        Some((kind, _)) => kind == "router",
        None => false,
    }
}

/// The compiled card a block is asked as: a card itself; a router or an IF as if a card were linked straight to it.
pub fn asked_as(g: &crate::graph::Obj, key: &str) -> Option<Value> {
    let (kind, _) = crate::graph::find(g, key)?;
    let (g, id) = match kind {
        "inbound" => (g.clone(), key.to_string()),
        "router" => (with_card(g, key), ASKING.to_string()),
        _ => return None,
    };
    crate::graph::compile(&g).into_iter().find(|p| p["id"] == json!(id)).map(Value::Object)
}

const ASKING: &str = "__asking__";

/// the board with one more card, linked to `target`
fn with_card(g: &crate::graph::Obj, target: &str) -> crate::graph::Obj {
    let mut g = g.clone();
    let card = json!({"id": ASKING, "name": "", "inbound": {"type": "http", "host": "127.0.0.1", "port": 1},
        "target": target});
    if let Some(a) = g.get_mut("inbounds").and_then(Value::as_array_mut) {
        a.push(card);
    }
    crate::graph::validate(&Value::Object(g))
}

/// The links (their numbers on the canvas) of the way `o` took from the block asked about.
pub fn links_of(g: &crate::graph::Obj, key: &str, o: &crate::ruletest::Outcome) -> Vec<usize> {
    if o.block.is_none() {
        return vec![];
    }
    let of = |g: &crate::graph::Obj, card: &str| {
        let v = crate::canvas::build(g, &|_| String::new(), &|_| false);
        let trail = o.at.and_then(|at| crate::graph::route_trail(g, card, at)).unwrap_or_default();
        let links = crate::canvas::along(&v, card, &trail);
        (v, links)
    };
    if !matches!(crate::graph::find(g, key), Some(("router", _))) {
        return of(g, key).1;
    }
    let (v, links) = of(&with_card(g, key), ASKING);
    // (without the link of the card that is not on the board)
    let extra = v.links.iter().position(|l| l.from == ASKING).unwrap_or(usize::MAX);
    links.into_iter().filter(|i| *i != extra).map(|i| if i > extra { i - 1 } else { i }).collect()
}

/// whether a card's rules look at addresses (its first such rule looks the name up)
pub(crate) fn needs_address(r: &Value) -> bool {
    r["match"].as_array().into_iter().flatten().any(|m| compile::IP_KEYS.iter().any(|k| m.get(*k).is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dns_answers_are_read() {
        // the question, then a CNAME and an A record, both by pointer
        let mut r = vec![0x51, 1, 0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 0, 1, b'a', 0, 0, 1, 0, 1];
        r.extend([0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 3, 1, b'b', 0]);
        r.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 1, 2, 3, 4]);
        assert_eq!(answers(&r, 1), Ok(vec![IpAddr::from([1, 2, 3, 4])]));
        assert_eq!(answers(&r, 28), Ok(vec![]));
        assert!(answers(&r[..r.len() - 2], 1).is_err());
        r[3] = 0x83;
        assert!(answers(&r, 1).is_err());
    }

    #[test]
    fn a_router_is_asked_like_a_card() {
        let g = crate::graph::validate(&json!({
            "inbounds": [{"id": "c", "inbound": {"type": "http", "port": 1080}, "target": "o"}],
            "routers": [{"id": "r", "rules": [{"id": "x", "name": "work", "match": {"domain": ["a.test"]}, "target": "o2"}],
                "default": "o"}],
            "outbounds": [{"id": "o", "outbound": {"type": "direct"}}, {"id": "o2", "outbound": {"type": "block"}}],
        }));
        assert!(asked_as(&g, "o").is_none());
        let p = asked_as(&g, "r").unwrap();
        assert_eq!((p["routes"][0]["name"].as_str(), p["exit"].as_str()), (Some("work"), Some("o")));
        // the numbers are the board's own
        let v = crate::canvas::build(&g, &|_| String::new(), &|_| false);
        let one = |at: Option<usize>| {
            let l = links_of(&g, "r", &crate::ruletest::Outcome { at, block: Some("o".into()), ..Default::default() });
            assert_eq!(l.len(), 1);
            (v.links[l[0]].from.clone(), v.links[l[0]].to.clone())
        };
        assert_eq!(one(Some(0)), ("r".into(), "o2".into()));
        assert_eq!(one(None), ("r".into(), "o".into()));
    }

    /// Several rules to one exit, one of them through a switch and one through a router: each has its own way.
    #[test]
    fn each_rule_lights_its_own_way() {
        let rule = |name: &str, site: &str, to: &str| json!({"id": name, "name": name, "match": {"domain": [site]}, "target": to});
        let g = crate::graph::validate(&json!({
            "inbounds": [{"id": "c", "inbound": {"type": "http", "port": 1080}, "target": "L1"}],
            "relays": [{"id": "p", "inputs": [{"id": "L1", "out": "O1"}], "outputs": [{"id": "O1", "target": "r"}]}],
            "routers": [
                {"id": "r", "rules": [{"id": "e", "match": {}, "target": "x"}, rule("s", "s.test", "s"),
                    rule("d", "d.test", "x"), rule("n", "n.test", "n")], "default": "n"},
                {"id": "s", "style": "if", "switch": true, "switch_on": false,
                    "rules": [{"id": "z", "match": {}, "target": "o"}], "default": "x"},
                {"id": "n", "rules": [rule("in", "in.test", "x")], "default": "x"},
            ],
            "outbounds": [{"id": "x", "outbound": {"type": "socks5", "host": "h", "port": 1}, "via": "o"},
                {"id": "o", "outbound": {"type": "direct"}}],
        }));
        let v = crate::canvas::build(&g, &|_| String::new(), &|_| false);
        let p = asked_as(&g, "c").unwrap();
        let way = |site: &str| {
            let q = crate::ruletest::Query { host: site.into(), port: 443, ..Default::default() };
            let ends = links_of(&g, "c", &crate::ruletest::test(&p, &q)).into_iter().map(|i| {
                let l = &v.links[i];
                format!("{}{}>{}", l.from, l.out, l.to)
            });
            ends.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(way("s.test"), "c0>p p0>r r1>s s1>x x0>o");
        assert_eq!(way("d.test"), "c0>p p0>r r2>x x0>o");
        assert_eq!(way("n.test"), "c0>p p0>r r3>n n1>x x0>o");
        assert_eq!(way("in.test"), "c0>p p0>r r4>n n0>x x0>o");
        assert_eq!(way("other.test"), "c0>p p0>r r4>n n1>x x0>o");
    }
}
