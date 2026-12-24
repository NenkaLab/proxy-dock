//! Snippets: selected blocks saved with the links among them, to be put on the canvas again later (any number of
//! times). Kept in `snippets.json` beside the settings, without passwords and keys: those are typed again.

use crate::graph;
use crate::i18n::tr;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;

type Obj = Map<String, Value>;

const LISTS: [(&str, &str); 4] =
    [("inbound", "inbounds"), ("outbound", "outbounds"), ("router", "routers"), ("relay", "relays")];

/// every id a block owns: its own, its rules', its lanes'
fn owned_ids(n: &Value) -> Vec<String> {
    let mut ids = vec![n["id"].as_str().unwrap_or("").to_string()];
    for list in ["rules", "inputs", "outputs"] {
        ids.extend(n[list].as_array().into_iter().flatten().filter_map(|x| x["id"].as_str()).map(String::from));
    }
    ids
}

/// The blocks `keys` (canvas keys: "<id>" or "<id>/out") as a snippet named `name`: links to blocks outside it are
/// cut, secrets emptied, positions from the top-left corner. None: nothing that can be saved.
pub fn take(g: &Obj, keys: &[&str], name: &str) -> Option<Value> {
    let mut ids: Vec<&str> = vec![];
    for k in keys {
        let id = k.strip_suffix("/out").unwrap_or(k);
        if *k != "pc" && !ids.contains(&id) && graph::find(g, id).is_some() {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return None;
    }
    let nodes: Vec<(&str, Value)> =
        ids.iter().filter_map(|id| graph::find(g, id)).map(|(k, n)| (k, n.clone())).collect();
    let inside: HashSet<String> = nodes.iter().flat_map(|(_, n)| owned_ids(n)).collect();
    let keep = |v: &Value| match v.as_str() {
        Some(s) if inside.contains(s) => v.clone(),
        _ => Value::Null,
    };
    let (mut x0, mut y0) = (f64::MAX, f64::MAX);
    for (_, n) in &nodes {
        x0 = x0.min(n["pos"][0].as_f64().unwrap_or(0.0));
        y0 = y0.min(n["pos"][1].as_f64().unwrap_or(0.0));
    }
    let shift = |p: &Value| json!([p[0].as_f64().unwrap_or(0.0) - x0, p[1].as_f64().unwrap_or(0.0) - y0]);
    let mut out: Map<String, Value> = Map::new();
    for (kind, mut n) in nodes {
        n["pos"] = shift(&n["pos"]);
        if n.get("pos_out").is_some_and(Value::is_array) {
            n["pos_out"] = shift(&n["pos_out"]);
        }
        match kind {
            "inbound" => {
                n["target"] = keep(&n["target"]);
                n["autostart"] = json!(false);
                for k in crate::secret::SECRET_FIELDS {
                    if n["inbound"].get(k).is_some() {
                        n["inbound"][k] = json!("");
                    }
                }
            }
            "outbound" => {
                n["via"] = keep(&n["via"]);
                if let Some(m) = n["members"].as_array_mut() {
                    m.retain(|x| x.as_str().is_some_and(|s| inside.contains(s)));
                }
                for k in crate::secret::SECRET_FIELDS {
                    if k == "ss_plugin_opts" {
                        // (the host and the rest are no secret)
                        let opts = n["outbound"][k].as_str().map(crate::transport::plugin_opts_without_password);
                        n["outbound"][k] = json!(opts.unwrap_or_default());
                    } else if n["outbound"].get(k).is_some() {
                        n["outbound"][k] = if k == "wg_peers" || k == "sub_servers" { json!([]) } else { json!("") };
                    }
                }
            }
            "router" => {
                n["default"] = keep(&n["default"]);
                for r in n["rules"].as_array_mut().into_iter().flatten() {
                    r["target"] = keep(&r["target"]);
                }
            }
            _ => {
                for o in n["outputs"].as_array_mut().into_iter().flatten() {
                    o["target"] = keep(&o["target"]);
                }
            }
        }
        let list = LISTS.iter().find(|(k, _)| *k == kind).unwrap().1;
        out.entry(list).or_insert_with(|| json!([])).as_array_mut().unwrap().push(n);
    }
    crate::lines::copy(g, &mut out, &HashMap::new(), (-x0, -y0));
    Some(json!({"name": name, "graph": out}))
}

/// Snippet `snip` on the canvas with its top-left corner at x, y: fresh ids, free names, inbounds on free ports
/// (not starting by themselves), wireless pairs with numbers of their own. Returns the new block ids.
pub fn insert(g: &mut Obj, snip: &Value, x: f64, y: f64) -> Vec<String> {
    let src = &snip["graph"];
    // old id -> new id, for every block, rule and lane
    let mut map: HashMap<String, String> = HashMap::new();
    for (_, list) in LISTS {
        for n in src[list].as_array().into_iter().flatten() {
            for id in owned_ids(n) {
                map.insert(id, crate::ids::new_id());
            }
        }
    }
    let re = |v: &Value| match v.as_str().and_then(|s| map.get(s)) {
        Some(new) => json!(new),
        None => v.clone(),
    };
    let place = |p: &Value| json!([p[0].as_f64().unwrap_or(0.0) + x, p[1].as_f64().unwrap_or(0.0) + y]);
    let mut made = vec![];
    for (kind, list) in LISTS {
        for n in src[list].as_array().into_iter().flatten() {
            let mut n = n.clone();
            n["id"] = re(&n["id"]);
            for l in ["rules", "inputs", "outputs"] {
                for x in n[l].as_array_mut().into_iter().flatten() {
                    x["id"] = re(&x["id"]);
                    for k in ["target", "out"] {
                        if x.get(k).is_some() {
                            x[k] = re(&x[k]);
                        }
                    }
                }
            }
            for k in ["target", "via", "default"] {
                if n.get(k).is_some() {
                    n[k] = re(&n[k]);
                }
            }
            if let Some(m) = n["members"].as_array_mut() {
                for v in m.iter_mut() {
                    *v = re(v);
                }
            }
            n["pos"] = place(&n["pos"]);
            if n.get("pos_out").is_some_and(Value::is_array) {
                n["pos_out"] = place(&n["pos_out"]);
            }
            n["name"] = json!(crate::edit::unique_name(g, n["name"].as_str().unwrap_or("")));
            match kind {
                "inbound" => {
                    let used: HashSet<i64> = g["inbounds"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|x| x["inbound"]["port"].as_i64())
                        .collect();
                    let start = n["inbound"]["port"].as_i64().unwrap_or(1080);
                    n["inbound"]["port"] = json!((start..).find(|p| !used.contains(p)).unwrap());
                    n["autostart"] = json!(false);
                }
                "relay" if n["wireless"] == json!(true) => {
                    n["number"] = json!(graph::next_wireless_number(g));
                }
                _ => {}
            }
            made.push(n["id"].as_str().unwrap_or("").to_string());
            g.entry(list).or_insert_with(|| json!([])).as_array_mut().unwrap().push(n);
        }
    }
    if let Some(src) = src.as_object() {
        crate::lines::copy(src, g, &map, (x, y));
    }
    made
}

/// a name for a snippet of these blocks: "A + B + 1 more"
pub fn default_name(g: &Obj, keys: &[&str]) -> String {
    let mut names: Vec<String> = vec![];
    for k in keys {
        let id = k.strip_suffix("/out").unwrap_or(k);
        if let Some((_, n)) = graph::find(g, id) {
            let s = n["name"].as_str().unwrap_or("").to_string();
            if !names.contains(&s) {
                names.push(s);
            }
        }
    }
    match names.len() {
        0 => tr("Snippet"),
        1 | 2 => names.join(" + "),
        n => format!("{} + {}", names[..2].join(" + "), tr("{n} more").replace("{n}", &(n - 2).to_string())),
    }
}

/// the saved snippets (none if the file is missing or unreadable)
pub fn load(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["snippets"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s["graph"].is_object())
        .collect()
}

pub fn save(path: &Path, list: &[Value]) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(&json!({"version": 1, "snippets": list})).unwrap_or_default();
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_and_insert() {
        let mut g = graph::validate(&json!({
            "inbounds": [{"id": "a", "name": "A", "inbound": {"type": "socks5", "port": 1080, "password": "pw"},
                          "target": "r", "pos": [100, 100], "autostart": true}],
            "outbounds": [
                {"id": "s", "name": "S", "outbound": {"type": "shadowsocks", "host": "h", "port": 1, "ss_password": "k",
                    "ss_plugin": "shadow-tls", "ss_plugin_opts": "host=h.example; Password=stls;version=3"},
                 "via": "x", "pos": [400, 150]},
                {"id": "x", "name": "X", "outbound": {"type": "direct"}, "pos": [700, 0]},
            ],
            "routers": [{"id": "r", "name": "R", "rules": [{"id": "q", "name": "q", "match": {}, "target": "s"}],
                         "default": "x", "pos": [250, 100]}],
        }));
        let snip = take(&g, &["a", "r", "s"], "My").unwrap();
        let sg = &snip["graph"];
        // inside links kept, the one to X cut, secrets gone, corner at 0,0
        assert_eq!(sg["inbounds"][0]["target"], "r");
        assert_eq!(sg["routers"][0]["rules"][0]["target"], "s");
        assert_eq!(sg["routers"][0]["default"], Value::Null);
        assert_eq!(sg["outbounds"][0]["via"], Value::Null);
        assert_eq!(sg["outbounds"][0]["outbound"]["ss_password"], "");
        assert_eq!(sg["outbounds"][0]["outbound"]["ss_plugin_opts"], "host=h.example;version=3");
        assert_eq!(sg["inbounds"][0]["inbound"]["password"], "");
        assert_eq!(sg["inbounds"][0]["pos"], json!([0.0, 0.0]));
        assert_eq!(sg["outbounds"][0]["pos"], json!([300.0, 50.0]));

        let made = insert(&mut g, &snip, 1000.0, 1000.0);
        assert_eq!(made.len(), 3);
        let (_, ib) = graph::find(&g, &made[0]).unwrap();
        assert_eq!(ib["inbound"]["port"], 1081);
        assert_eq!(ib["name"], "A 2");
        assert_eq!(ib["autostart"], false);
        let rid = ib["target"].as_str().unwrap();
        assert!(made.contains(&rid.to_string()) && rid != "r");
        let (_, r) = graph::find(&g, rid).unwrap();
        assert!(made.contains(&r["rules"][0]["target"].as_str().unwrap().to_string()));
        assert_ne!(r["rules"][0]["id"], "q");
        assert_eq!(ib["pos"], json!([1000.0, 1000.0]));
        // and the result still checks out
        let again = graph::validate(&Value::Object(g.clone()));
        assert_eq!(again["inbounds"].as_array().unwrap().len(), 2);
        assert!(take(&g, &["pc"], "x").is_none());
    }

    /// a server card's sign-in and key stay out of the snippets file, which is plain text
    #[test]
    fn a_server_cards_secrets_are_emptied() {
        let g = graph::validate(&json!({"inbounds": [{"id": "a", "name": "A", "inbound": {"type": "vless",
            "port": 8443, "srv_uuid": "id", "srv_password": "pw", "reality_private_key": "key",
            "reality_short_id": "ab12"}}]}));
        let snip = take(&g, &["a"], "My").unwrap();
        let ib = &snip["graph"]["inbounds"][0]["inbound"];
        for k in ["srv_uuid", "srv_password", "reality_private_key"] {
            assert_eq!(ib[k], "", "{k}");
        }
        assert_eq!(ib["reality_short_id"], "ab12");
    }

    #[test]
    fn names() {
        let g = graph::validate(&json!({"outbounds": [
            {"id": "a", "name": "A", "outbound": {"type": "direct"}},
            {"id": "b", "name": "B", "outbound": {"type": "direct"}},
            {"id": "c", "name": "C", "outbound": {"type": "direct"}}]}));
        assert_eq!(default_name(&g, &["a", "b"]), "A + B");
        assert!(default_name(&g, &["a", "b", "c"]).starts_with("A + B + "));
    }
}
