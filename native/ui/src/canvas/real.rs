//! The user's own canvas: the settings' block graph as the core builds it
//! (`routedock_core::canvas::build`), turned into this board. Reading the file is `load`; the turning is pure.

use std::collections::HashMap;

use routedock_core::canvas::View;
use serde_json::{Value, json};

use super::{
    bends::Bent,
    board::{Board, CoreMenu, Edit, End, Kind, MenuItem, Side, Status, Tone},
    geom::Shape,
    groups::{Group, GroupOp, PrefabState, PrefabTag},
    lines::{Card, Colored, Out},
};

/// "#rrggbb" or "oklch(…)" -> 0xRRGGBB ("" or anything else: None)
pub fn hex(s: &str) -> Option<u32> {
    crate::theme::hex(s)
}

fn kind(k: i32) -> Kind {
    match k {
        0 => Kind::Inbound,
        1 => Kind::Router,
        3 => Kind::Pass,
        4 => Kind::Pc,
        _ => Kind::Outbound,
    }
}

fn tone(t: i32) -> Tone {
    match t {
        1 => Tone::Warn,
        2 => Tone::Muted,
        3 => Tone::Via,
        4 => Tone::On,
        _ => Tone::Normal,
    }
}

/// `n` lane names from `labels` (a lane without one is numbered)
fn lanes(n: usize, labels: &[String]) -> Vec<String> {
    (0..n).map(|i| labels.get(i).cloned().unwrap_or_default()).collect()
}

/// The core's canvas view as a board: every block with its lanes, colour and info lines, every link.
pub fn board(v: &View) -> Board {
    let mut b = Board::default();
    let mut ids: HashMap<&str, u32> = HashMap::new();
    for n in &v.nodes {
        let ins = lanes(n.ins, &n.in_labels);
        let outs = lanes(n.outs, &n.out_labels);
        let ins: Vec<&str> = ins.iter().map(String::as_str).collect();
        let outs: Vec<&str> = outs.iter().map(String::as_str).collect();
        let id = b.add(kind(n.kind), &n.title, &n.detail, (n.x as f32, n.y as f32), &ins, &outs);
        let node = b.nodes.last_mut().expect("just added");
        node.key = n.key.clone();
        node.status = Status::Unknown;
        node.color = hex(&n.swatch).or_else(|| hex(&n.color));
        node.own_color = hex(&n.color);
        let out = |(key, own, now): &(String, String, String)| Out { key: key.clone(), own: hex(own), now: hex(now) };
        node.out_colors = n.out_colors.iter().map(out).collect();
        node.lines = n.lines.iter().map(|(t, k)| (t.clone(), tone(*k))).collect();
        // a group's members all leave from its one output
        // a pass-through wired inside (not a DNS block or a wireless half: those have a detail)
        // (folded: its wiring only shown)
        node.folded = n.kind == 3 && n.detail.is_empty() && !n.open;
        node.inner = n.kind == 3 && n.detail.is_empty() && n.open;
        node.wires = n.wires.clone();
        node.routed = n.routed;
        node.switch = n.switch;
        node.fan_out = v.links.iter().filter(|l| l.from == n.key).count() > 1
            && v.links.iter().filter(|l| l.from == n.key).all(|l| l.out == 0);
        ids.insert(&n.key, id);
    }
    for (i, l) in v.links.iter().enumerate() {
        let (Some(&from), Some(&to)) = (ids.get(l.from.as_str()), ids.get(l.to.as_str())) else { continue };
        if let Some(id) = b.connect((from, l.out), (to, l.inp)) {
            let link = b.links.iter_mut().find(|k| k.id == id).expect("just linked");
            link.color = hex(&l.color);
            link.mixed = l.mixed;
            link.wire = Some(i);
            link.shape = Shape::of(&l.shape);
            link.points = l.points.iter().map(|p| (p.0 as f32, p.1 as f32)).collect();
        }
    }
    b.shape = Shape::of(&v.shape).unwrap_or_default();
    b
}

/// A block's right-click menu as the core sends it (`edit::block_menu`); None when it sent none.
fn menu(m: &Value) -> Option<CoreMenu> {
    let items = |k: &str| -> Vec<MenuItem> {
        m[k].as_array()
            .into_iter()
            .flatten()
            .map(|e| MenuItem {
                action: e["action"].as_str().unwrap_or("").to_string(),
                title: e["title"].as_str().unwrap_or("").to_string(),
                checked: e["checked"] == Value::Bool(true),
            })
            .collect()
    };
    m.is_object().then(|| CoreMenu {
        head: items("head"),
        sub_title: m["sub_title"].as_str().unwrap_or("").to_string(),
        sub: items("sub"),
        cut: m["cut"] == Value::Bool(true),
        tail: m["tail"] == Value::Bool(true),
        rules: m["rules"] == Value::Bool(true),
    })
}

/// The blocks' own fill colours (the graph's or the canvas message's "fills": key -> "#rrggbb").
fn fills(b: &mut Board, fills: &Value) {
    for n in &mut b.nodes {
        n.fill = fills[&n.key].as_str().and_then(hex);
    }
}

/// The canvas groups (the graph's or the canvas message's "groups": id, name, color, members, ports, collapsed)
/// on the board; the collapsed ones shown as one block each.
fn groups(b: &mut Board, rows: &Value) {
    let ids: HashMap<String, u32> = b.nodes.iter().map(|n| (n.key.clone(), n.id)).collect();
    let keys = |v: &Value| -> Vec<u32> {
        v.as_array().into_iter().flatten().filter_map(|k| ids.get(k.as_str()?).copied()).collect()
    };
    for r in rows.as_array().into_iter().flatten() {
        let mut members = keys(&r["members"]);
        let blocks = members.len();
        // (its ports are pass-throughs on its edge: inside the box)
        members.extend(keys(&r["ports"]["in"]));
        members.extend(keys(&r["ports"]["out"]));
        // (drawn as chips with their names, on their side)
        for (side, k) in [(Side::In, "in"), (Side::Out, "out")] {
            for id in keys(&r["ports"][k]) {
                if let Some(n) = b.nodes.iter_mut().find(|n| n.id == id) {
                    n.port = Some(side);
                    n.inner = false;
                }
            }
        }
        let s = |k: &str| r[k].as_str().unwrap_or("");
        let collapsed = r["collapsed"] == Value::Bool(true);
        let mut group = Group::new(s("id"), s("name"), hex(s("color")), members, collapsed);
        group.ports = [keys(&r["ports"]["in"]), keys(&r["ports"]["out"])];
        group.prefab = r["prefab"].as_object().map(|p| PrefabTag {
            id: p["id"].as_str().unwrap_or("").into(),
            name: p["name"].as_str().unwrap_or("").into(),
            state: match p["state"].as_str() {
                Some("changed") => PrefabState::Changed,
                Some("behind") => PrefabState::Behind,
                _ => PrefabState::Same,
            },
        });
        b.groups.push(group);
        if collapsed {
            let i = b.groups.len() - 1;
            b.collapse(i, &routedock_core::i18n::tr("{count} blocks").replace("{count}", &blocks.to_string()));
        }
    }
}

/// A card's state as the core names it.
pub fn status(state: &str) -> Status {
    match state {
        "running" | "starting" => Status::Running,
        "stopped" => Status::Stopped,
        "error" => Status::Error,
        _ => Status::Unknown,
    }
}

/// The colours of one's own beyond sRGB, as they are kept (the board has the nearest it can draw).
fn wide(c: &Value) -> HashMap<Colored, String> {
    let list = |v: &'_ Value| v.as_array().cloned().unwrap_or_default();
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let mut all = vec![];
    for n in list(&c["nodes"]) {
        all.push((Colored::Line { key: s(&n["key"]), out: None }, s(&n["color"])));
        for o in list(&n["out_colors"]) {
            all.push((Colored::Line { key: s(&n["key"]), out: Some(s(&o[0])) }, s(&o[1])));
        }
    }
    for (key, v) in c["fills"].as_object().into_iter().flatten() {
        all.push((Colored::Fill(vec![key.clone()]), s(v)));
    }
    for g in list(&c["groups"]) {
        all.push((Colored::Group(s(&g["id"])), s(&g["color"])));
    }
    all.into_iter().filter(|(_, v)| v.starts_with("oklch(")).collect()
}

/// The canvas the core sends the window (ev "hello" / "graph", `canvas::to_json` plus the window's extras) as
/// a board, each card with its running state.
pub fn from_json(c: &Value) -> Board {
    let str_ = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let num = |v: &Value, k: &str| v[k].as_u64().unwrap_or(0) as usize;
    let labels = |v: &Value, k: &str| -> Vec<String> {
        v[k].as_array().into_iter().flatten().map(|x| x.as_str().unwrap_or("").to_string()).collect()
    };
    let mut v = View { shape: str_(c, "line_shape"), ..Default::default() };
    let mut states: HashMap<String, String> = HashMap::new();
    let mut menus: HashMap<String, CoreMenu> = HashMap::new();
    let mut cards: HashMap<String, Card> = HashMap::new();
    for n in c["nodes"].as_array().into_iter().flatten() {
        let key = str_(n, "key");
        states.insert(key.clone(), str_(n, "state"));
        if let Some(autostart) = n["autostart"].as_bool() {
            let auto_restart = n["auto_restart"] == Value::Bool(true);
            cards.insert(key.clone(), Card { id: key.clone(), autostart, auto_restart });
        }
        if let Some(m) = menu(&n["menu"]) {
            menus.insert(key.clone(), m);
        }
        v.nodes.push(routedock_core::canvas::Node {
            key,
            kind: n["kind"].as_i64().unwrap_or(2) as i32,
            title: str_(n, "title"),
            detail: str_(n, "detail"),
            x: n["x"].as_f64().unwrap_or(0.0),
            y: n["y"].as_f64().unwrap_or(0.0),
            ins: num(n, "ins"),
            outs: num(n, "outs"),
            in_labels: labels(n, "in_labels"),
            out_labels: labels(n, "out_labels"),
            wires: n["wires"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|w| Some((w[0].as_u64()? as usize, w[1].as_u64()? as usize)))
                .collect(),
            routed: n["routed"] == Value::Bool(true),
            open: n["open"] == Value::Bool(true),
            color: str_(n, "color"),
            card: str_(n, "card"),
            lines: n["lines"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|l| (l[0].as_str().unwrap_or("").to_string(), l[1].as_i64().unwrap_or(0) as i32))
                .collect(),
            swatch: str_(n, "swatch"),
            out_colors: (n["out_colors"].as_array().into_iter().flatten())
                .map(|c| [0, 1, 2].map(|i| c[i].as_str().unwrap_or("").to_string()).into())
                .collect(),
            switch: n["switch"].as_bool(),
            conds: vec![],
        });
    }
    for l in c["links"].as_array().into_iter().flatten() {
        v.links.push(routedock_core::canvas::Link {
            from: str_(l, "from"),
            out: num(l, "out"),
            to: str_(l, "to"),
            inp: num(l, "in"),
            color: str_(l, "color"),
            mixed: l["mixed"] == Value::Bool(true),
            shape: str_(l, "shape"),
            points: serde_json::from_value(l["points"].clone()).unwrap_or_default(),
        });
    }
    let mut b = board(&v);
    for n in &mut b.nodes {
        n.status = status(states.get(&n.key).map_or("", String::as_str));
        n.menu = menus.remove(&n.key);
        n.card = cards.remove(&n.key);
    }
    fills(&mut b, &c["fills"]);
    groups(&mut b, &c["groups"]);
    b.wide = wide(c);
    b
}

/// An edit as the window's command to the core (controller.rs `edit` / `add_block`); None: nothing to send.
pub fn command(e: &Edit) -> Option<Value> {
    let lane = |(from, to): (&End, &End)| json!({"from": from.0, "out": from.1, "to": to.0, "in": to.1});
    let shape = |s: &Option<Shape>| json!(s.map_or("", Shape::key));
    Some(match e {
        Edit::Move(at, lines) => {
            let at: Vec<_> = at.iter().map(|(k, x, y)| json!({"key": k, "x": x, "y": y})).collect();
            let mut v = json!({"cmd": "move", "blocks": at});
            if !lines.is_empty() {
                let line = |(from, to, points): &Bent| {
                    let mut v = lane((from, to));
                    v["points"] = json!(points);
                    v
                };
                v["lines"] = lines.iter().map(line).collect();
            }
            v
        }
        Edit::Connect { from, to, shape: own } => {
            let mut v = lane((from, to));
            v["cmd"] = json!("connect");
            if own.is_some() {
                v["shape"] = shape(own);
            }
            v
        }
        Edit::Line { from, to, shape: own, points } => {
            let mut v = lane((from, to));
            v["cmd"] = json!("line");
            v["shape"] = shape(own);
            v["points"] = json!(points);
            v
        }
        Edit::BoardShape(s) => json!({"cmd": "line_shape", "shape": s.key()}),
        Edit::Disconnect { from, to } => {
            let mut v = lane((from, to));
            v["cmd"] = json!("disconnect");
            v
        }
        Edit::Delete { keys, links } => json!({"cmd": "delete", "keys": keys,
            "links": links.iter().map(|(f, t)| lane((f, t))).collect::<Vec<_>>()}),
        Edit::Duplicate(keys) => json!({"cmd": "duplicate", "keys": keys}),
        Edit::LaneMap { key, input, out } => json!({"cmd": "lane_map", "id": key, "in": input, "out": out}),
        Edit::Rename { key, name } => json!({"cmd": "rename", "key": key, "name": name}),
        Edit::Action { key, action } => json!({"cmd": "node_action", "key": key, "action": action}),
        Edit::Switch { key, on } => json!({"cmd": "set_switch", "id": key, "on": on}),
        Edit::Fill { keys, color } => {
            json!({"cmd": "fill", "keys": keys, "color": color.map(|c| format!("#{c:06x}")).unwrap_or_default()})
        }
        Edit::LineColor { key, out, color } => {
            let mut v =
                json!({"cmd": "color", "key": key, "color": color.map(|c| format!("#{c:06x}")).unwrap_or_default()});
            if let Some(out) = out {
                v["out"] = json!(out);
            }
            v
        }
        Edit::Paint { of, color } => match of {
            Colored::Fill(keys) => json!({"cmd": "fill", "keys": keys, "color": color}),
            Colored::Line { key, out: None } => json!({"cmd": "color", "key": key, "color": color}),
            Colored::Line { key, out: Some(out) } => json!({"cmd": "color", "key": key, "out": out, "color": color}),
            Colored::Group(id) => json!({"cmd": "group_color", "id": id, "color": color}),
        },
        Edit::MakeGroup(keys) => json!({"cmd": "group", "keys": keys}),
        Edit::GroupAdd { group, key } => json!({"cmd": "group_add", "id": group, "key": key}),
        Edit::GroupRemove(keys) => json!({"cmd": "group_remove", "keys": keys}),
        Edit::Group { group, op } => match op {
            GroupOp::Ungroup => json!({"cmd": "ungroup", "id": group}),
            GroupOp::Delete => json!({"cmd": "group_delete", "id": group}),
            GroupOp::Color(c) => {
                json!({"cmd": "group_color", "id": group, "color": c.map(|c| format!("#{c:06x}")).unwrap_or_default()})
            }
            GroupOp::Collapse(on) => json!({"cmd": "group_collapse", "id": group, "collapsed": on}),
            GroupOp::Rename(name) => json!({"cmd": "rename", "key": format!("group:{group}"), "name": name}),
            GroupOp::AddPort { side, at } => json!({"cmd": "group_port_add", "id": group,
                "side": if *side == Side::In { "in" } else { "out" }, "x": at.0, "y": at.1}),
        },
        Edit::Add { kind, at } => {
            let (what, ty) = match kind {
                Kind::Inbound => ("inbound", "mixed"),
                Kind::Router => ("if", ""),
                Kind::Outbound => ("outbound", "direct"),
                Kind::Pass => ("relay", ""),
                Kind::Pc | Kind::Group => return None,
            };
            json!({"cmd": "add", "what": what, "type": ty, "x": at.0, "y": at.1})
        }
    })
}

/// A made-up graph like a real one (cards, an IF, a router, a group, a pass-through, the PC), built the way
/// the user's is, with some traffic on it.
#[cfg(test)]
pub fn sample() -> Board {
    // (in this app's language: the user's settings, which would say theirs, could not be read)
    routedock_core::i18n::apply(&serde_json::json!({"language": "ko"}));
    let raw: Value = serde_json::from_str(include_str!("../../examples/sample-graph.json")).expect("sample graph");
    let mut b = from_graph(&routedock_core::graph::validate(&raw));
    for (i, l) in b.links.iter_mut().enumerate() {
        l.rate = [180_000.0, 0.0, 900_000.0, 40_000.0, 2_400_000.0][i % 5];
    }
    b
}

/// The canvas of a validated graph, with a card's detail line and whether its traffic reaches a way out (as
/// the controller's `rebuild`).
#[cfg(test)]
pub fn from_graph(g: &serde_json::Map<String, Value>) -> Board {
    let proxies = routedock_core::graph::compile(g);
    let id = |p: &serde_json::Map<String, Value>| p["id"].as_str().unwrap_or("").to_string();
    let summaries: HashMap<String, String> =
        proxies.iter().map(|p| (id(p), routedock_core::manager::summary(&Value::Object(p.clone())))).collect();
    let unlinked: std::collections::HashSet<String> =
        proxies.iter().filter(|p| p["unlinked"] == Value::Bool(true)).map(id).collect();
    let v = routedock_core::canvas::build(g, &|id| summaries.get(id).cloned().unwrap_or_default(), &|id| {
        unlinked.contains(id)
    });
    let mut b = board(&v);
    fills(&mut b, g.get("fills").unwrap_or(&Value::Null));
    groups(&mut b, g.get("groups").unwrap_or(&Value::Null));
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        let g = routedock_core::graph::validate(&json!({
            "inbounds": [{"id": "in1", "name": "card", "inbound": {"type": "socks5", "port": 1080}, "target": "r", "color": "#e5534b"}],
            "outbounds": [
                {"id": "d", "name": "Direct", "outbound": {"type": "direct"}},
                {"id": "s", "name": "SS", "outbound": {"type": "shadowsocks", "host": "h", "port": 8388, "ss_password": "x"}},
                {"id": "g", "name": "Group", "outbound": {"type": "group"}, "members": ["d", "s"]},
            ],
            "routers": [{"id": "r", "name": "R", "rules": [{"id": "x1", "name": "kr", "match": {"geoip": ["kr"]}, "target": "d"}], "default": "g"}],
        }));
        routedock_core::canvas::build(&g, &|_| "SOCKS5".into(), &|_| false)
    }

    fn by_id(b: &Board, id: u32) -> String {
        b.node(id).unwrap().key.clone()
    }

    #[test]
    fn the_sample_builds_every_block_and_link() {
        let b = sample();
        // PC, 2 cards, 2 routers, 6 ways out, 1 pass-through
        assert_eq!(b.nodes.len(), 12);
        let by = |k: &str| b.nodes.iter().find(|n| n.key == k).unwrap();
        assert_eq!(by("pc").kind, Kind::Pc);
        assert_eq!(by("rl").kind, Kind::Pass);
        assert_eq!(by("router1").outs.len(), 4);
        assert!(by("group1").fan_out);
        assert!(by("rl").inner);
        assert_eq!(by("rl").wires, vec![(0, 0), (1, 1)], "a lane is wired through unless routed");
        assert!(!by("block").inner);
        // PC→card, 2 cards, IF 2 (its rule into the pass-through), router 4, group 2, the lanes on to Tokyo and
        // Direct, Tokyo via the hop
        let names: Vec<String> =
            b.links.iter().map(|l| format!("{}:{}->{}", by_id(&b, l.from.0), l.from.1, by_id(&b, l.to.0))).collect();
        assert_eq!(b.links.len(), 14, "{names:?}");
        assert!(b.links.iter().any(|l| l.mixed), "the router gets two colours");
    }

    #[test]
    fn the_cores_canvas_message_reads_back_with_its_states() {
        let v = view();
        let states = |id: &str| if id == "in1" { "running" } else { "stopped" };
        let msg = routedock_core::canvas::to_json(&v, &states);
        let b = from_json(&msg);
        let direct = board(&v);
        assert_eq!(b.nodes.len(), direct.nodes.len());
        assert_eq!(b.links.len(), direct.links.len());
        for (a, d) in b.nodes.iter().zip(&direct.nodes) {
            assert_eq!((&a.key, &a.ins, &a.outs, &a.lines, a.color), (&d.key, &d.ins, &d.outs, &d.lines, d.color));
        }
        let by = |k: &str| b.nodes.iter().find(|n| n.key == k).unwrap();
        assert_eq!(by("in1").status, Status::Running);
        // (only cards have a state)
        assert_eq!(by("r").status, Status::Unknown);
        assert!(from_json(&Value::Null).nodes.is_empty());
    }

    #[test]
    fn edits_as_the_cores_commands() {
        let e = |k: &str, l: usize| (k.to_string(), l);
        assert_eq!(
            command(&Edit::Connect { from: e("a", 1), to: e("b", 0), shape: None }).unwrap(),
            json!({"cmd": "connect", "from": "a", "out": 1, "to": "b", "in": 0})
        );
        let bent = Edit::Line { from: e("a", 1), to: e("b", 0), shape: Some(Shape::Square), points: vec![(1.5, 2.0)] };
        assert_eq!(
            command(&bent).unwrap(),
            json!({"cmd": "line", "from": "a", "out": 1, "to": "b", "in": 0, "shape": "square", "points": [[1.5, 2.0]]})
        );
        assert_eq!(
            command(&Edit::Move(vec![], vec![(e("a", 1), e("b", 0), vec![(1.5, 2.0)])])).unwrap(),
            json!({"cmd": "move", "blocks": [],
                "lines": [{"from": "a", "out": 1, "to": "b", "in": 0, "points": [[1.5, 2.0]]}]})
        );
        assert_eq!(command(&Edit::BoardShape(Shape::Curve)).unwrap(), json!({"cmd": "line_shape", "shape": "curve"}));
        assert_eq!(
            command(&Edit::Delete { keys: vec!["x".into()], links: vec![(e("a", 0), e("b", 2))] }).unwrap(),
            json!({"cmd": "delete", "keys": ["x"], "links": [{"from": "a", "out": 0, "to": "b", "in": 2}]})
        );
        assert_eq!(
            command(&Edit::Move(vec![("a".into(), 10.0, -4.5)], vec![])).unwrap(),
            json!({"cmd": "move", "blocks": [{"key": "a", "x": 10.0, "y": -4.5}]})
        );
        assert_eq!(command(&Edit::Add { kind: Kind::Router, at: (1.0, 2.0) }).unwrap()["what"], "if");
        assert_eq!(command(&Edit::Add { kind: Kind::Pc, at: (0.0, 0.0) }), None);
        assert_eq!(
            command(&Edit::Fill { keys: vec!["a".into()], color: Some(0x4f8ef7) }).unwrap(),
            json!({"cmd": "fill", "keys": ["a"], "color": "#4f8ef7"})
        );
        assert_eq!(command(&Edit::Fill { keys: vec!["a".into()], color: None }).unwrap()["color"], "");
    }

    #[test]
    fn blocks_take_the_cores_menus_and_fills() {
        // (as the controller's `canvas_json`: each block with its menu, the graph's fills)
        let raw: Value = serde_json::from_str(include_str!("../../examples/sample-graph.json")).unwrap();
        let mut g = routedock_core::graph::validate(&raw);
        assert!(routedock_core::edit::set_fill(&mut g, &["router1"], "#57ab5a"));
        let v = routedock_core::canvas::build(&g, &|_| String::new(), &|_| false);
        let mut msg = routedock_core::canvas::to_json(&v, &|_| "stopped");
        msg["fills"] = g["fills"].clone();
        for n in msg["nodes"].as_array_mut().unwrap() {
            n["menu"] = routedock_core::edit::block_menu(&g, n["key"].as_str().unwrap());
        }
        let b = from_json(&msg);
        let by = |k: &str| b.nodes.iter().find(|n| n.key == k).unwrap();
        assert_eq!(by("router1").fill, Some(0x57ab5a));
        assert_eq!(by("tokyo").fill, None);
        let card = by("mixed").menu.as_ref().unwrap();
        assert!(card.head.iter().any(|e| e.action == "toggle"));
        assert!(card.cut && card.tail);
        let pc = by("pc").menu.as_ref().unwrap();
        assert!(!pc.tail && pc.head.iter().any(|e| e.action == "pc.off"));
        // a group chosen by hand: its members in the submenu, the one in use checked
        let group = by("group1").menu.as_ref().unwrap();
        let picked: Vec<(&str, bool)> = group.sub.iter().map(|e| (e.action.as_str(), e.checked)).collect();
        assert_eq!(picked, [("member.tokyo", false), ("member.osaka", true)]);
        let relay = by("rl").menu.as_ref().unwrap();
        assert!(relay.head.iter().any(|e| e.action.starts_with("lane.add.")));
        assert!(from_json(&json!({"nodes": [{"key": "x"}]})).nodes[0].menu.is_none());
    }

    #[test]
    fn hex_colours() {
        assert_eq!(hex("#e5534b"), Some(0xe5534b));
        assert_eq!(hex(""), None);
        assert_eq!(hex("#fff"), None);
        assert_eq!(hex("e5534b"), None);
    }

    #[test]
    fn the_graph_becomes_blocks_and_links() {
        let v = view();
        let b = board(&v);
        assert_eq!(b.nodes.len(), v.nodes.len());
        assert_eq!(b.links.len(), v.links.len(), "every link lands (a group's two members included)");
        let by = |k: &str| b.nodes.iter().find(|n| n.key == k).unwrap();
        assert_eq!(by("in1").kind, Kind::Inbound);
        assert_eq!(by("r").kind, Kind::Router);
        assert_eq!(by("r").outs.len(), 2);
        assert_eq!(by("in1").color, Some(0xe5534b));
        assert!(by("g").fan_out);
        assert!(!by("r").fan_out);
        // the card's colour runs on along its link
        let card_link = b.links.iter().find(|l| l.from.0 == by("in1").id).unwrap();
        assert_eq!(card_link.color, Some(0xe5534b));
    }
}
