//! GeoIP / Geosite rule-sets for router rules (Python: `singbox/rulesets.py`; official SagerNet sing-geoip /
//! sing-geosite builds).
//!
//! RouteDock downloads them itself into one shared folder instead of letting sing-box fetch them: sing-box refuses
//! to start when a remote rule-set cannot be downloaded on first use, and its download option is deprecated in
//! 1.14. A file older than a day is refreshed; if that fails the last good copy keeps working (offline start).

use crate::i18n::tr;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const MAX_AGE: Duration = Duration::from_secs(24 * 3600);

fn url(kind: &str, name: &str) -> Option<String> {
    // valid names only use [a-z0-9!@._-], which need no URL quoting
    match kind {
        "geoip" => Some(format!("https://raw.githubusercontent.com/SagerNet/sing-geoip/rule-set/geoip-{name}.srs")),
        "geosite" => {
            Some(format!("https://raw.githubusercontent.com/SagerNet/sing-geosite/rule-set/geosite-{name}.srs"))
        }
        _ => None,
    }
}

pub fn ruleset_dir() -> PathBuf {
    crate::paths::app_dir().join("rulesets")
}

pub fn tag(kind: &str, name: &str) -> String {
    if kind == "list" {
        // (a rule list's name is its URL or path: the tag is a hash of it)
        return format!("list-{:016x}", fnv(name));
    }
    format!("{kind}-{name}")
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// A rule list's text as a sing-box source rule-set: hosts files ("0.0.0.0 ads.example"), AdGuard / Adblock
/// ("||ads.example^"; exceptions, cosmetic and regex lines left out), Clash rule-providers (`payload:` with
/// "+.example.com", "DOMAIN-SUFFIX,example.com", "IP-CIDR,1.2.3.0/24"...), or one domain / address per line.
/// None when nothing usable is in it.
pub fn convert_list(text: &str) -> Option<Value> {
    use serde_json::json;
    let (mut domain, mut suffix, mut keyword, mut cidr) = (vec![], vec![], vec![], vec![]);
    let is_ip = |s: &str| s.parse::<std::net::IpAddr>().is_ok();
    let is_cidr = |s: &str| s.split_once('/').is_some_and(|(a, n)| is_ip(a) && n.parse::<u8>().is_ok()) || is_ip(s);
    let is_host = |s: &str| {
        !s.is_empty()
            && s.contains('.')
            && s.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c))
            && !s.starts_with('.')
    };
    for raw in text.lines() {
        let mut l = raw.trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with('!') || l.starts_with("@@") || l == "payload:" {
            continue;
        }
        // (a Clash payload item, quoted or not)
        if let Some(x) = l.strip_prefix("- ") {
            l = x.trim().trim_matches(|c| c == '\'' || c == '"');
        }
        if let Some(x) = l.strip_prefix("||") {
            let host = x.split(['^', '$', '/']).next().unwrap_or("");
            if x[host.len()..].contains('$') || !is_host(host) {
                continue;
            }
            suffix.push(host.to_lowercase());
            continue;
        }
        if let Some((kind, rest)) = l.split_once(',') {
            let value = rest.split(',').next().unwrap_or("").trim().to_string();
            match kind.trim().to_ascii_uppercase().as_str() {
                "DOMAIN" => domain.push(value.to_lowercase()),
                "DOMAIN-SUFFIX" => suffix.push(value.trim_start_matches('.').to_lowercase()),
                "DOMAIN-KEYWORD" => keyword.push(value.to_lowercase()),
                "IP-CIDR" | "IP-CIDR6" if is_cidr(&value) => cidr.push(value),
                _ => {}
            }
            continue;
        }
        let mut parts = l.split_whitespace();
        let first = parts.next().unwrap_or("");
        // hosts: an address, then names
        if is_ip(first) && !l.contains('/') {
            let names: Vec<&str> = parts.take_while(|p| !p.starts_with('#')).collect();
            if names.is_empty() {
                cidr.push(first.to_string());
            }
            for n in names.into_iter().filter(|n| is_host(n) && *n != "localhost" && !n.ends_with(".localdomain")) {
                domain.push(n.to_lowercase());
            }
            continue;
        }
        if is_cidr(first) {
            cidr.push(first.to_string());
        } else if let Some(x) = first.strip_prefix("+.").or_else(|| first.strip_prefix("*.")) {
            if is_host(x) {
                suffix.push(x.to_lowercase());
            }
        } else if let Some(x) = first.strip_prefix('.') {
            if is_host(x) {
                suffix.push(x.to_lowercase());
            }
        } else if is_host(first) {
            // (a bare name in a list: it and its subdomains, as most lists mean)
            suffix.push(first.to_lowercase());
        }
    }
    let mut rule = serde_json::Map::new();
    for (k, mut v) in [("domain", domain), ("domain_suffix", suffix), ("domain_keyword", keyword), ("ip_cidr", cidr)] {
        v.sort();
        v.dedup();
        if !v.is_empty() {
            rule.insert(k.into(), json!(v));
        }
    }
    (!rule.is_empty()).then(|| json!({"version": 2, "rules": [rule]}))
}

/// a rule list (URL or local path) into `dest_base` + ".srs" (binary as it is) or ".json" (a source rule-set)
fn fetch_list(fetch: Fetch, source: &str, dest_base: &Path) -> Result<PathBuf, String> {
    let data =
        if source.contains("://") { fetch(source)? } else { std::fs::read(source).map_err(|e| e.to_string())? };
    let (ext, body) = if data.starts_with(b"SRS") {
        ("srs", data)
    } else {
        let text = String::from_utf8_lossy(&data);
        let v: Option<Value> = serde_json::from_str::<Value>(&text).ok().filter(|v| v["rules"].is_array());
        let v = v.or_else(|| convert_list(&text)).ok_or_else(|| tr("no rules found in it"))?;
        ("json", v.to_string().into_bytes())
    };
    let dest = dest_base.with_extension(ext);
    let tmp = dest_base.with_extension(format!("{ext}.tmp"));
    std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

/// `^[a-z0-9][a-z0-9!@._-]{0,63}$`
pub fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    let first = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    !b.is_empty() && b.len() <= 64 && first(b[0]) && b[1..].iter().all(|&c| first(c) || b"!@._-".contains(&c))
}

pub fn path_in(dir: &Path, kind: &str, name: &str) -> PathBuf {
    dir.join(format!("{}.srs", tag(kind, name)))
}

/// (kind, name) pairs a compiled proxy card's router rules use, on both sides of its switches.
pub fn needed(proxy: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    let mut add = |kind: &str, x: &str| {
        if !out.iter().any(|(k, n)| k == kind && n == x) {
            out.push((kind.to_string(), x.to_string()));
        }
    };
    let routes = [&proxy["routes"], &proxy["live"]["routes"]];
    for r in routes.into_iter().flat_map(|r| r.as_array().into_iter().flatten()) {
        for m in r["match"].as_array().into_iter().flatten() {
            for (key, kind) in [("geoip", "geoip"), ("geosite", "geosite"), ("rule_list", "list")] {
                m[key].as_array().into_iter().flatten().filter_map(Value::as_str).for_each(|x| add(kind, x));
            }
        }
    }
    // a DNS block's rules
    for r in proxy["dns"]["rules"].as_array().into_iter().flatten() {
        for x in r["match"]["geosite"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            add("geosite", x);
        }
    }
    out
}

/// fetch one URL's body (the downloader is replaceable for tests)
pub type Fetch<'a> = &'a dyn Fn(&str) -> Result<Vec<u8>, String>;

/// HTTPS GET with a 30 s timeout and the RouteDock user agent
pub fn http_get(url: &str) -> Result<Vec<u8>, String> {
    crate::http::get(url, "", Duration::from_secs(30), 64 << 20)
}

fn download(fetch: Fetch, kind: &str, name: &str, dest: &Path) -> Result<(), String> {
    let data = fetch(&url(kind, name).unwrap_or_default())?;
    if !data.starts_with(b"SRS") {
        // sing-box binary rule-set magic
        return Err(tr("not a rule-set file"));
    }
    // (a name of its own: a card that starts may refresh the same file meanwhile)
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dest.with_extension(format!("srs.{n}.tmp"));
    std::fs::write(&tmp, &data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dest).map_err(|e| e.to_string())
}

fn fill(t: &str, kind: &str, name: &str, e: &str) -> String {
    tr(t).replace("{kind}", kind).replace("{name}", name).replace("{e}", e)
}

/// Make sure every (kind, name) is in `dir` and not older than a day. Returns (tag, path) sorted by kind and name.
/// Err when one is missing and cannot be downloaded; log(message) hears about a failed refresh of a saved copy.
pub fn ensure_in(
    dir: &Path,
    items: &[(String, String)],
    fetch: Fetch,
    log: &dyn Fn(&str),
) -> Result<Vec<(String, String)>, String> {
    let _ = std::fs::create_dir_all(dir);
    let mut out = vec![];
    for (kind, name) in items.iter().collect::<BTreeSet<_>>() {
        if kind == "list" {
            // (a file is read again at every start; a web list is refreshed after a day like the others)
            let base = dir.join(tag(kind, name));
            let saved = ["srs", "json"].iter().map(|e| base.with_extension(e)).find(|p| p.exists());
            let age = saved
                .as_ref()
                .and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
                .map(|t| SystemTime::now().duration_since(t).unwrap_or_default());
            let p = if !name.contains("://") || age.is_none_or(|a| a >= MAX_AGE) {
                match fetch_list(fetch, name, &base) {
                    Ok(p) => p,
                    Err(e) => match saved {
                        Some(p) => {
                            log(&fill(
                                "Could not update {kind} '{name}', using the saved copy: {e}",
                                "rule list",
                                name,
                                &e,
                            ));
                            p
                        }
                        None => return Err(fill("Could not load the rule list '{name}': {e}", kind, name, &e)),
                    },
                }
            } else {
                saved.unwrap()
            };
            out.push((tag(kind, name), p.display().to_string()));
            continue;
        }
        if url(kind, name).is_none() || !valid_name(name) {
            return Err(tr("Invalid {kind} name: {name}").replace("{kind}", kind).replace("{name}", name));
        }
        let p = path_in(dir, kind, name);
        let age = std::fs::metadata(&p)
            .and_then(|m| m.modified())
            .ok()
            .map(|t| SystemTime::now().duration_since(t).unwrap_or_default());
        if age.is_none_or(|a| a >= MAX_AGE)
            && let Err(e) = download(fetch, kind, name, &p)
        {
            if !p.exists() {
                return Err(fill("Could not download {kind} '{name}' for a router rule: {e}", kind, name, &e));
            }
            log(&fill("Could not update {kind} '{name}', using the saved copy: {e}", kind, name, &e));
        }
        out.push((tag(kind, name), p.display().to_string()));
    }
    Ok(out)
}

/// The rule-sets the running cards use, refreshed when older than a day (sing-box reloads a local rule-set file
/// that changes, so a card that runs for days keeps current rules without a restart).
pub fn refresh_in(dir: &Path, running: &[Value], fetch: Fetch, log: &dyn Fn(&str)) {
    let items: Vec<(String, String)> = running.iter().flat_map(needed).collect();
    if !items.is_empty() {
        let _ = ensure_in(dir, &items, fetch, log);
    }
}

/// ensure_in with the shared rule-set folder and real downloads
pub fn ensure(items: &[(String, String)], log: &dyn Fn(&str)) -> Result<Vec<(String, String)>, String> {
    ensure_in(&ruleset_dir(), items, &http_get, log)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn names() {
        assert!(valid_name("cn") && valid_name("category-ads-all") && valid_name("google@cn") && valid_name("a!b.c_d"));
        assert!(
            !valid_name("")
                && !valid_name("-cn")
                && !valid_name("CN")
                && !valid_name("a/b")
                && !valid_name(&"a".repeat(65))
        );
        assert!(valid_name(&"a".repeat(64)));
    }

    #[test]
    fn rule_lists_convert() {
        let hosts = "# blocklist\n0.0.0.0 ads.example.com tracker.example.net # x\n127.0.0.1 localhost\n";
        assert_eq!(
            convert_list(hosts).unwrap()["rules"][0],
            serde_json::json!({"domain": ["ads.example.com", "tracker.example.net"]})
        );
        let adguard = "! comment\n||ads.example.com^\n||x.com^$third-party\n@@||ok.com^\n##.banner\n";
        assert_eq!(
            convert_list(adguard).unwrap()["rules"][0],
            serde_json::json!({"domain_suffix": ["ads.example.com"]})
        );
        let clash = "payload:\n  - '+.google.com'\n  - DOMAIN,www.a.com\n  - DOMAIN-KEYWORD,ads\n  - IP-CIDR,1.2.3.0/24,no-resolve\n  - '10.0.0.0/8'\n";
        assert_eq!(
            convert_list(clash).unwrap()["rules"][0],
            serde_json::json!({"domain": ["www.a.com"], "domain_suffix": ["google.com"], "domain_keyword": ["ads"],
                "ip_cidr": ["1.2.3.0/24", "10.0.0.0/8"]})
        );
        assert!(convert_list("<html><body>nope</body></html>").is_none());
        assert!(tag("list", "https://a/b").starts_with("list-") && tag("list", "x") != tag("list", "y"));
        // a local file and a web list, into the folder
        let dir = std::env::temp_dir().join(format!("routedock-rl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("mine.txt");
        std::fs::write(&file, "example.org\n").unwrap();
        let web = |_: &str| Ok(b"SRS\x01bin".to_vec());
        let items = vec![("list".to_string(), file.display().to_string()), ("list".into(), "https://l/x.srs".into())];
        let got = ensure_in(&dir.join("sets"), &items, &web, &|_| {}).unwrap();
        assert!(got.iter().any(|(_, p)| p.ends_with(".json")) && got.iter().any(|(_, p)| p.ends_with(".srs")));
        let json_path = &got.iter().find(|(_, p)| p.ends_with(".json")).unwrap().1;
        assert!(std::fs::read_to_string(json_path).unwrap().contains("example.org"));
        let gone = vec![("list".to_string(), dir.join("missing.txt").display().to_string())];
        assert!(ensure_in(&dir.join("sets"), &gone, &web, &|_| {}).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn downloads_refreshes_and_falls_back() {
        let dir = std::env::temp_dir().join(format!("routedock-rs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let items = vec![
            ("geosite".to_string(), "cn".to_string()),
            ("geoip".into(), "cn".into()),
            ("geoip".into(), "cn".into()),
        ];
        let urls = RefCell::new(vec![]);
        let ok = |u: &str| {
            urls.borrow_mut().push(u.to_string());
            Ok(b"SRS\x01data".to_vec())
        };
        let got = ensure_in(&dir, &items, &ok, &|_| {}).unwrap();
        assert_eq!(got.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["geoip-cn", "geosite-cn"]);
        assert_eq!(urls.borrow().len(), 2);
        assert!(urls.borrow()[0].ends_with("/sing-geoip/rule-set/geoip-cn.srs"));
        // fresh: no second download
        ensure_in(&dir, &items, &ok, &|_| {}).unwrap();
        assert_eq!(urls.borrow().len(), 2);

        // stale + failing download: the saved copy is used and the failure logged
        let old = SystemTime::now() - Duration::from_secs(2 * 24 * 3600);
        std::fs::File::options().write(true).open(path_in(&dir, "geoip", "cn")).unwrap().set_modified(old).unwrap();
        let logged = RefCell::new(vec![]);
        let bad = |_: &str| Ok(b"<html>".to_vec());
        ensure_in(&dir, &items[1..2], &bad, &|m| logged.borrow_mut().push(m.to_string())).unwrap();
        assert_eq!(logged.borrow().len(), 1);
        assert_eq!(std::fs::read(path_in(&dir, "geoip", "cn")).unwrap(), b"SRS\x01data");

        // missing + failing: an error
        let err = |_: &str| Err("offline".to_string());
        let e = ensure_in(&dir, &[("geoip".into(), "us".into())], &err, &|_| {}).unwrap_err();
        assert!(e.contains("'us'") && e.contains("offline"), "{e}");
        assert!(ensure_in(&dir, &[("geoip".into(), "../x".into())], &err, &|_| {}).is_err());
        assert!(ensure_in(&dir, &[("asn".into(), "x".into())], &err, &|_| {}).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
