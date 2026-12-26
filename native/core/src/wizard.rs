//! The step-by-step maker of a card (the window's "New card, step by step"): where it is used (apps on this PC, a
//! phone on the same network, the whole PC), where it goes (straight out, a share link's server, a subscription, a
//! server typed in, an exit already on the board), its name and port. What it makes are ordinary blocks.

use serde_json::{Map, Value, json};

use crate::{
    checks, edit,
    graph::{self, Obj},
    i18n::tr,
    links,
};

/// The card takes HTTP and SOCKS5 on one port: whichever an app asks for works.
const INBOUND: &str = "mixed";
const FIRST_PORT: i64 = 7890;

fn list<'a>(g: &'a Obj, k: &str) -> &'a [Value] {
    g.get(k).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// The first port no card has and `free` says nothing else on this PC uses.
pub fn port(g: &Obj, free: impl Fn(u16) -> bool) -> i64 {
    let used = |p: i64| {
        list(g, "inbounds").iter().any(|n| n["inbound"]["port"] == json!(p) || n["inbound"]["pac_port"] == json!(p))
    };
    // (a few only: asking the system takes time, and a taken port is said when the card starts)
    (FIRST_PORT..FIRST_PORT + 200)
        .filter(|p| !used(*p))
        .take(20)
        .find(|p| free(*p as u16))
        .or_else(|| (FIRST_PORT..=65535).find(|p| !used(*p)))
        .unwrap_or(FIRST_PORT)
}

/// The exits on the board a new card can share: (id, name).
pub fn exits(g: &Obj) -> Vec<(String, String)> {
    let text = |n: &Value, k: &str| n[k].as_str().unwrap_or("").to_string();
    list(g, "outbounds")
        .iter()
        .filter(|n| !matches!(n["outbound"]["type"].as_str(), Some("direct" | "block")))
        .map(|n| (text(n, "id"), text(n, "name")))
        .collect()
}

/// What the subscription at `exit` would be fetched with, when it is one: (address, app name)
pub fn subscription(spec: &Value) -> Option<(String, String)> {
    let e = &spec["exit"];
    (e["kind"] == json!("subscription")).then(|| {
        (crate::parse::strip(e["url"].as_str().unwrap_or("")).to_string(), e["ua"].as_str().unwrap_or("").to_string())
    })
}

/// what an exit is made of: its fields and its name
type NamedFields = (Map<String, Value>, String);

/// An exit's fields and the name it gets, or why there is none. (None: straight out.)
fn exit_fields(e: &Value, fetched: Option<&Map<String, Value>>) -> Result<Option<NamedFields>, String> {
    let s = |k: &str| crate::parse::strip(e[k].as_str().unwrap_or("")).to_string();
    match e["kind"].as_str().unwrap_or("") {
        "link" => links::parse(&s("text")).map(Some),
        "subscription" => {
            let mut f = Map::new();
            f.insert("type".into(), json!("subscription"));
            f.insert("sub_url".into(), json!(s("url")));
            f.extend(fetched.cloned().unwrap_or_default());
            // (its site's name: a provider's address says little else)
            let host =
                s("url").split("//").nth(1).unwrap_or("").split(['/', '?', ':']).next().unwrap_or("").to_string();
            Ok(Some((f, if host.is_empty() { tr("Subscription") } else { host })))
        }
        "server" => {
            let t = s("type");
            if !matches!(t.as_str(), "socks5" | "http" | "https") {
                return Err(tr("Enter the outbound server address and port"));
            }
            let mut f = Map::new();
            for (k, v) in [("type", json!(t)), ("host", json!(s("host"))), ("port", e["port"].clone())] {
                f.insert(k.into(), v);
            }
            if !s("username").is_empty() {
                f.insert("username".into(), json!(s("username")));
                f.insert("password".into(), e["password"].clone());
            }
            let name = s("host");
            Ok(Some((f, name)))
        }
        _ => Ok(None),
    }
}

/// Makes the proxy `spec` asks for and returns its id; on an error the board is as it was.
/// spec: {"use": "app" | "lan" | "pc", "name", "port", "username", "password" (lan: "" = open),
/// "exit": {"kind": "direct" | "link" (text) | "subscription" (url) | "server" (type, host, port, username, password)
/// | "block" (id)}}; `fetched`: a subscription's servers.
pub fn make(g: &mut Obj, spec: &Value, fetched: Option<&Map<String, Value>>) -> Result<String, String> {
    let s = |k: &str| crate::parse::strip(spec[k].as_str().unwrap_or("")).to_string();
    let mut new = g.clone();
    // below everything that takes connections in
    let y = list(g, "inbounds")
        .iter()
        .chain(list(g, "outbounds"))
        .filter_map(|n| n["pos"][1].as_f64())
        .fold(None, |m: Option<f64>, y| Some(m.map_or(y, |m| m.max(y))))
        .map_or(0.0, |y| y + 170.0);
    let e = &spec["exit"];
    let exit = if e["kind"] == json!("block") {
        let id = e["id"].as_str().unwrap_or("").to_string();
        if !matches!(graph::find(g, &id), Some(("outbound", _))) {
            return Err(tr("That exit is no longer on the canvas"));
        }
        id
    } else {
        match exit_fields(e, fetched)? {
            Some((fields, name)) => edit::add_outbound(&mut new, "", Some(&fields), Some(&name), 460.0, y),
            None => edit::add_outbound(&mut new, "direct", None, None, 460.0, y),
        }
    };
    let to = s("use");
    let mut ib =
        json!({"type": INBOUND, "host": if to == "lan" { "0.0.0.0" } else { "127.0.0.1" }, "port": spec["port"]});
    if to == "lan" && !s("username").is_empty() {
        ib["auth_enabled"] = json!(true);
        ib["username"] = json!(s("username"));
        ib["password"] = spec["password"].clone();
    }
    // (the graph's own cleaning would put the usual port in place of one that is none)
    if !(1..=65535).contains(&spec["port"].as_i64().unwrap_or(0)) {
        return Err(tr("Invalid inbound port"));
    }
    let base = if s("name").is_empty() { edit::inbound_label(INBOUND) } else { crate::parse::head(&s("name"), 60) };
    let name = edit::unique_name(&new, &base);
    let mut n = Value::Object(graph::validate_inbound_node(
        &json!({"id": crate::ids::new_id(), "name": name, "inbound": ib, "pos": [0.0, y]}),
    ));
    n["target"] = json!(exit);
    let id = n["id"].as_str().unwrap_or("").to_string();
    new.entry("inbounds").or_insert_with(|| json!([])).as_array_mut().ok_or_else(String::new)?.push(n);
    if to == "pc" {
        edit::connect(&mut new, "pc", 0, &id, 0)?;
    }
    let cards: Vec<Value> = graph::compile(&new).into_iter().map(Value::Object).collect();
    let card = cards.iter().find(|p| p["id"] == json!(id)).ok_or_else(String::new)?;
    let errs = checks::check_proxy(card, &cards);
    if !errs.is_empty() {
        return Err(errs.join("\n"));
    }
    *g = new;
    Ok(id)
}

/// What an app or phone is to be told to use card `p`.
pub fn address(p: &Value, lan_ip: &str) -> Value {
    let ib = &p["inbound"];
    let on_lan = matches!(ib["host"].as_str(), Some("0.0.0.0" | "::"));
    let auth = ib["auth_enabled"] == json!(true);
    json!({
        "name": p["name"], "host": if on_lan { json!(lan_ip) } else { ib["host"].clone() }, "port": ib["port"],
        "username": if auth { ib["username"].clone() } else { json!("") },
        "password": if auth { ib["password"].clone() } else { json!("") },
        "url": links::client_url(p, lan_ip),
    })
}

/// Whether what `spec` types in can be used, for the step it is typed in (nothing is made): the exit's name, or what
/// is wrong. Empty fields are no error yet: None.
pub fn look(exit: &Value) -> Option<Result<String, String>> {
    let s = |k: &str| crate::parse::strip(exit[k].as_str().unwrap_or("")).to_string();
    match exit["kind"].as_str().unwrap_or("") {
        "link" => (!s("text").is_empty()).then(|| {
            let (fields, name) = links::parse(&s("text"))?;
            let ob = Value::Object(graph::validate_outbound_node(&json!({"id": "x", "outbound": fields})));
            let errs = checks::outbound_errors(&ob["outbound"]);
            if let Some(e) = errs.first() {
                return Err(e.clone());
            }
            let kind = graph::outbound_label(ob["outbound"]["type"].as_str().unwrap_or(""));
            Ok(if name.trim().is_empty() { kind } else { format!("{kind} · {}", name.trim()) })
        }),
        "subscription" => {
            let url = s("url");
            let low = url.to_lowercase();
            (!url.is_empty()).then(|| match low.strip_prefix("https://").or(low.strip_prefix("http://")) {
                Some(rest) if !rest.is_empty() => Ok(String::new()),
                _ => Err(tr("Enter the subscription address (https://...)")),
            })
        }
        "server" => (!s("host").is_empty() && !exit["port"].is_null()).then(|| {
            if (1..=65535).contains(&exit["port"].as_i64().unwrap_or(0)) {
                Ok(String::new())
            } else {
                Err(tr("Enter the outbound server address and port"))
            }
        }),
        _ => Some(Ok(String::new())),
    }
}

/// The types a server can be typed in as (the others have too much to type: their share links do it).
pub const TYPED: [&str; 3] = ["socks5", "http", "https"];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

    fn card(g: &Obj, id: &str) -> Value {
        graph::compile(g).into_iter().map(Value::Object).find(|p| p["id"] == json!(id)).unwrap()
    }

    #[test]
    fn each_use_and_exit_makes_a_card_that_can_start() {
        let link = "trojan://pw@a.example:443#Tokyo";
        let mut servers = Map::new();
        servers.insert(
            "sub_servers".into(),
            json!(
                r#"[{"name": "A", "outbound": {"type": "trojan", "host": "a.example", "port": 443, "password": "x"}}]"#
            ),
        );
        let exits = [
            (json!({"kind": "direct"}), "direct"),
            (json!({"kind": "link", "text": link}), "trojan"),
            (json!({"kind": "subscription", "url": "https://sub.example/x?token=1"}), "subscription"),
            (
                json!({"kind": "server", "type": "socks5", "host": "10.0.0.1", "port": 1080, "username": "u", "password": "p"}),
                "socks5",
            ),
        ];
        let mut g = graph::empty();
        for to in ["app", "lan", "pc"] {
            for (exit, kind) in &exits {
                let p = port(&g, |_| true);
                let spec =
                    json!({"use": to, "name": "Mine", "port": p, "username": "me", "password": "secret", "exit": exit});
                let id = make(&mut g, &spec, Some(&servers)).unwrap_or_else(|e| panic!("{to} {kind}: {e}"));
                let c = card(&g, &id);
                assert_eq!(c["unlinked"], json!(false));
                assert_eq!(c["outbound"]["type"], json!(kind));
                assert_eq!(
                    c["inbound"]["auth_enabled"],
                    json!(to == "lan"),
                    "only what others can reach asks for a password"
                );
                assert_eq!(g["pc"]["inbound"] == json!(id), to == "pc");
                let a = address(&c, "192.168.0.7");
                assert_eq!(a["host"], json!(if to == "lan" { "192.168.0.7" } else { "127.0.0.1" }));
            }
        }
        let names: std::collections::HashSet<_> = list(&g, "inbounds").iter().map(|n| n["name"].to_string()).collect();
        assert_eq!(names.len(), 12);
        assert!(list(&g, "outbounds").iter().any(|n| n["name"] == json!("sub.example")));
        // the board is the same after its own cleaning
        assert_eq!(Value::Object(graph::validate(&Value::Object(g.clone())))["inbounds"], g["inbounds"]);
    }

    #[test]
    fn what_cannot_work_leaves_the_board_alone() {
        let mut g = graph::empty();
        make(&mut g, &json!({"use": "app", "port": 7890, "exit": {"kind": "direct"}}), None).unwrap();
        let before = g.clone();
        for spec in [
            json!({"use": "app", "port": 7890, "exit": {"kind": "direct"}}),
            json!({"use": "app", "port": 0, "exit": {"kind": "direct"}}),
            json!({"use": "app", "port": 7891, "exit": {"kind": "link", "text": "hello"}}),
            json!({"use": "app", "port": 7891, "exit": {"kind": "server", "type": "http", "host": "", "port": 80}}),
            json!({"use": "app", "port": 7891, "exit": {"kind": "subscription", "url": "https://a.example"}}),
            json!({"use": "app", "port": 7891, "exit": {"kind": "block", "id": "gone"}}),
        ] {
            assert!(make(&mut g, &spec, None).is_err(), "{spec}");
            assert_eq!(g, before);
        }
    }

    #[test]
    fn an_exit_on_the_board_is_shared_and_the_port_is_free() {
        let mut g = graph::empty();
        let link = json!({"kind": "link", "text": "ss://YWVzLTI1Ni1nY206cHc@1.2.3.4:8388#S"});
        make(&mut g, &json!({"use": "app", "port": 7890, "exit": link}), None).unwrap();
        assert_eq!(port(&g, |p| p != 7891), 7892);
        let (id, name) = exits(&g).remove(0);
        assert_eq!(name, "S");
        make(&mut g, &json!({"use": "app", "port": 7892, "exit": {"kind": "block", "id": id}}), None).unwrap();
        assert_eq!((list(&g, "inbounds").len(), list(&g, "outbounds").len()), (2, 1));
    }

    #[test]
    fn what_is_typed_is_looked_at() {
        assert_eq!(look(&json!({"kind": "link", "text": " "})), None);
        let ok = look(&json!({"kind": "link", "text": "trojan://pw@a.example:443#Tokyo"})).unwrap().unwrap();
        assert!(ok.ends_with("· Tokyo"), "{ok}");
        assert!(look(&json!({"kind": "link", "text": "hello"})).unwrap().is_err());
        assert!(look(&json!({"kind": "subscription", "url": "ftp://x"})).unwrap().is_err());
        assert!(look(&json!({"kind": "subscription", "url": "HTTPS://x"})).unwrap().is_ok());
        assert!(look(&json!({"kind": "server", "host": "a", "port": 70000})).unwrap().is_err());
    }

    #[test]
    fn typed_servers_are_exits() {
        assert!(TYPED.iter().all(|t| config::OUTBOUND_TYPES.contains(t)));
    }
}
