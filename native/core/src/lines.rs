//! How the canvas's links are drawn (Rust app only, like groups; nothing about the wiring): the graph's "line_shape" for
//! the whole board ("curve" = no key) and "lines", {link: {"shape", "points"}}: a link's own shape ("" = the board's)
//! and the points it bends at, from its output to its input. A link is named by what it leaves and what it leads to, so
//! what is kept for one that is gone goes with it.

use crate::graph::{self, Obj};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub const SHAPES: [&str; 3] = ["curve", "square", "straight"];
/// a link bends at no more points than this
const MOST: usize = 64;

/// A link as the canvas has it: block and output lane, block and input lane.
pub type Ends<'a> = (&'a str, usize, &'a str, usize);

/// What a link leaves: a block's id ("pc"), a pass-through's output lane, or a router and its rule's id ("default").
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Source(pub String, pub Option<String>);

/// The name a link's row has.
pub fn key(from: &Source, target: &str) -> String {
    match &from.1 {
        Some(rule) => format!("{}/{rule}>{target}", from.0),
        None => format!("{}>{target}", from.0),
    }
}

fn list<'a>(g: &'a Obj, k: &str) -> impl Iterator<Item = &'a Value> {
    g.get(k).and_then(Value::as_array).into_iter().flatten()
}

/// Every link: what it leaves and what it leads to (a block's id or a pass-through's input lane).
pub fn links(g: &Obj) -> Vec<(Source, String)> {
    let mut out = vec![];
    let mut add = |id: &Value, rule: Option<&Value>, to: &Value| {
        if let (Some(id), Some(to)) = (id.as_str(), to.as_str()) {
            out.push((Source(id.into(), rule.and_then(Value::as_str).map(String::from)), to.to_string()));
        }
    };
    for n in list(g, "inbounds") {
        add(&n["id"], None, &n["target"]);
    }
    for n in list(g, "outbounds") {
        add(&n["id"], None, &n["via"]);
        n["members"].as_array().into_iter().flatten().for_each(|m| add(&n["id"], None, m));
    }
    for n in list(g, "routers") {
        n["rules"].as_array().into_iter().flatten().for_each(|r| add(&n["id"], Some(&r["id"]), &r["target"]));
        add(&n["id"], Some(&json!("default")), &n["default"]);
    }
    for o in list(g, "relays").flat_map(|n| n["outputs"].as_array().into_iter().flatten()) {
        add(&o["id"], None, &o["target"]);
    }
    if let Some(pc) = g.get("pc") {
        add(&json!("pc"), None, &pc["inbound"]);
    }
    out
}

/// The name of the link the canvas has at `ends`; None: no such lanes.
fn key_at(g: &Obj, (from, out, to, inp): Ends) -> Option<String> {
    let id = |k: &str| k.strip_suffix("/out").unwrap_or(k).to_string();
    let lane = |n: &Value, side: &str, i: usize| n[side].get(i)?["id"].as_str().map(String::from);
    let source = match graph::find(g, &id(from)) {
        None if from == "pc" => Source("pc".into(), None),
        Some(("router", n)) => {
            let rule = lane(n, "rules", out).unwrap_or_else(|| "default".into());
            Source(id(from), Some(rule))
        }
        Some(("relay", n)) => Source(lane(n, "outputs", out)?, None),
        Some(("inbound" | "outbound", _)) => Source(id(from), None),
        _ => return None,
    };
    let target = match graph::find(g, &id(to))? {
        ("relay", n) => lane(n, "inputs", inp)?,
        _ => id(to),
    };
    Some(key(&source, &target))
}

fn shape(v: &Value) -> &str {
    v.as_str().filter(|s| SHAPES.contains(s)).unwrap_or("")
}

fn points(v: &Value) -> Vec<(f64, f64)> {
    let at = |v: &Value| v.as_f64().filter(|v| v.is_finite()).map(|v| v.clamp(-100_000.0, 100_000.0));
    v.as_array().into_iter().flatten().filter_map(|p| Some((at(&p[0])?, at(&p[1])?))).take(MOST).collect()
}

/// A link's own shape ("" = the board's) and the points it bends at.
pub fn of(g: &Obj, link: &str) -> (String, Vec<(f64, f64)>) {
    let row = g.get("lines").map_or(&Value::Null, |l| &l[link]);
    (shape(&row["shape"]).into(), points(&row["points"]))
}

fn put(g: &mut Obj, link: String, shape: &str, points: &[(f64, f64)]) {
    if !g.get("lines").is_some_and(Value::is_object) {
        g.insert("lines".into(), json!({}));
    }
    let rows = g.get_mut("lines").and_then(Value::as_object_mut).unwrap();
    let mut row = Obj::new();
    if !shape.is_empty() {
        row.insert("shape".into(), json!(shape));
    }
    if !points.is_empty() {
        row.insert("points".into(), points.iter().map(|p| json!([p.0, p.1])).collect());
    }
    if row.is_empty() {
        rows.remove(&link);
    } else {
        rows.insert(link, Value::Object(row));
    }
    if rows.is_empty() {
        g.remove("lines");
    }
}

/// The shape of every link that has none of its own.
pub fn board_shape(g: &Obj) -> &str {
    match shape(g.get("line_shape").unwrap_or(&Value::Null)) {
        "" => "curve",
        s => s,
    }
}

pub fn set_board_shape(g: &mut Obj, to: &str) -> bool {
    if !SHAPES.contains(&to) || board_shape(g) == to {
        return false;
    }
    if to == "curve" {
        g.remove("line_shape");
    } else {
        g.insert("line_shape".into(), json!(to));
    }
    true
}

/// Gives the link at `ends` what `v` has of "shape" ("" = the board's) and "points"; false when nothing changed.
pub fn set(g: &mut Obj, ends: Ends, v: &Value) -> bool {
    let Some(link) = key_at(g, ends).filter(|k| links(g).iter().any(|(s, t)| key(s, t) == *k)) else { return false };
    let was = of(g, &link);
    let mut now = was.clone();
    if v["shape"].is_string() {
        now.0 = shape(&v["shape"]).into();
    }
    if v["points"].is_array() {
        now.1 = points(&v["points"]);
    }
    put(g, link, &now.0, &now.1);
    was != now
}

/// `set` as the window asks for it: {"from", "out", "to", "in"} and what the link gets.
pub fn edit(g: &mut Obj, v: &Value) -> bool {
    let (s, n) = (|k: &str| v[k].as_str().unwrap_or(""), |k: &str| v[k].as_u64().unwrap_or(0) as usize);
    set(g, (s("from"), n("out"), s("to"), n("in")), v)
}

/// The links into pass-through lane `lane` are about to go straight to where it leads: each takes the points of both.
pub fn join(g: &mut Obj, lane: &str) {
    let inside = list(g, "relays").flat_map(|n| n["inputs"].as_array().into_iter().flatten());
    let Some(out) = inside.filter(|x| x["id"] == lane).find_map(|x| x["out"].as_str().map(String::from)) else {
        return;
    };
    let all = links(g);
    let Some(on) = all.iter().find(|(s, _)| s.0 == out).map(|(s, t)| (of(g, &key(s, t)), t.clone())) else { return };
    let ((on_shape, on_points), to) = on;
    for (s, _) in all.iter().filter(|(_, t)| t == lane) {
        let (shape, mut points) = of(g, &key(s, lane));
        points.extend(&on_points);
        points.truncate(MOST);
        put(g, key(s, &to), if shape.is_empty() { &on_shape } else { &shape }, &points);
    }
}

/// The link at `now` takes what the one at `was` had on board `before`.
pub fn carry(before: &Obj, was: Ends, g: &mut Obj, now: Ends) {
    if let (Some(was), Some(now)) = (key_at(before, was), key_at(g, now)) {
        let (shape, points) = of(before, &was);
        put(g, now, &shape, &points);
    }
}

/// What is kept for links that are gone, and what means nothing, is dropped; none = no key.
pub fn clean(g: &mut Obj) {
    let to = board_shape(g).to_string();
    if to == "curve" {
        g.remove("line_shape");
    }
    if let Some(rows) = g.remove("lines").as_ref().and_then(Value::as_object) {
        let there: HashSet<String> = links(g).iter().map(|(s, t)| key(s, t)).collect();
        for (link, row) in rows.iter().filter(|(k, _)| there.contains(*k)) {
            put(g, link.clone(), shape(&row["shape"]), &points(&row["points"]));
        }
    }
}

/// The rows of `from`'s links that `to` has as well, its ids being `ids` of those (the others the same), their points
/// moved by (dx, dy).
pub fn copy(from: &Obj, to: &mut Obj, ids: &HashMap<String, String>, (dx, dy): (f64, f64)) {
    let new = |id: &String| ids.get(id).unwrap_or(id).clone();
    let there: HashSet<(Source, String)> = links(to).into_iter().collect();
    for (s, t) in links(from) {
        let (shape, points) = of(from, &key(&s, &t));
        let link = (Source(new(&s.0), s.1.as_ref().map(new)), new(&t));
        if there.contains(&link) && !(shape.is_empty() && points.is_empty()) {
            let points: Vec<_> = points.iter().map(|p| (p.0 + dx, p.1 + dy)).collect();
            put(to, key(&link.0, &link.1), &shape, &points);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit;

    /// a -> r (rule q -> lane L1 -> s, default -> d), the PC's traffic to a
    fn board() -> Obj {
        graph::validate(&json!({
            "inbounds": [{"id": "a", "name": "A", "inbound": {"type": "socks5", "port": 1080}, "target": "r", "pos": [10, 20]}],
            "outbounds": [
                {"id": "s", "name": "S", "outbound": {"type": "socks5", "host": "h", "port": 1}, "via": "d"},
                {"id": "d", "name": "D", "outbound": {"type": "direct"}},
            ],
            "routers": [{"id": "r", "name": "R", "rules": [{"id": "q", "name": "q", "match": {}, "target": "L1"}], "default": "d"}],
            "relays": [{"id": "p", "name": "P", "inputs": [{"id": "L1", "out": "O1"}], "outputs": [{"id": "O1", "target": "s"}]}],
            "pc": {"inbound": "a"},
            "line_shape": "square",
            "lines": {
                "a>r": {"points": [[1, 2], [3, "x"], [4, 5]], "shape": "wavy"},
                "r/q>L1": {"points": [[6, 7]], "shape": "straight"},
                "O1>s": {"points": [[8, 9]]},
                "gone>r": {"points": [[0, 0]]},
                "pc>a": {}
            }
        }))
    }

    #[test]
    fn a_links_shape_and_points_are_kept_while_it_is_there() {
        let mut g = board();
        assert_eq!(
            g["lines"],
            json!({
                "a>r": {"points": [[1.0, 2.0], [4.0, 5.0]]},
                "r/q>L1": {"points": [[6.0, 7.0]], "shape": "straight"},
                "O1>s": {"points": [[8.0, 9.0]]},
            })
        );
        assert_eq!(graph::validate(&Value::Object(g.clone()))["lines"], g["lines"], "saved and read again");
        // (the canvas has them)
        let v = crate::canvas::build(&g, &|_| String::new(), &|_| false);
        let link = v.links.iter().find(|l| l.from == "r" && l.to == "p").unwrap();
        assert_eq!((link.shape.as_str(), &link.points[..]), ("straight", &[(6.0, 7.0)][..]));
        assert_eq!(v.shape, "square");
        // by the canvas's lanes: a rule's, the default's, a pass-through's, the PC's
        for ends in [("r", 0, "p", 0), ("r", 1, "d", 0), ("p", 0, "s", 0), ("pc", 0, "a", 0), ("s", 0, "d", 0)] {
            assert!(set(&mut g, ends, &json!({"points": [[5, 5]]})), "{ends:?}");
            assert!(!set(&mut g, ends, &json!({"points": [[5, 5]]})), "{ends:?}: the same again");
        }
        assert_eq!(of(&g, "r/q>L1"), ("straight".into(), vec![(5.0, 5.0)]), "its shape stays");
        assert_eq!(of(&g, "r/default>d").1, [(5.0, 5.0)]);
        assert!(edit(&mut g, &json!({"from": "a", "out": 0, "to": "r", "in": 0, "shape": "curve", "points": []})));
        assert_eq!(of(&g, "a>r"), ("curve".into(), vec![]));
        // no such link, no such block
        assert!(!set(&mut g, ("a", 0, "d", 0), &json!({"points": [[5, 5]]})));
        assert!(!set(&mut g, ("x", 0, "d", 0), &json!({"shape": "curve"})));
        // cut: its row goes; nothing left: no keys
        edit::disconnect(&mut g, "a", 0, "r", 0).unwrap();
        clean(&mut g);
        assert!(g["lines"].get("a>r").is_none() && g["lines"].get("O1>s").is_some());
        assert!(
            set_board_shape(&mut g, "curve") && !set_board_shape(&mut g, "wavy") && !set_board_shape(&mut g, "curve")
        );
        for k in ["outbounds", "routers", "relays", "inbounds"] {
            g.insert(k.into(), json!([]));
        }
        g["pc"]["inbound"] = Value::Null;
        clean(&mut g);
        assert!(!g.contains_key("lines") && !g.contains_key("line_shape"));
    }

    #[test]
    fn a_link_through_a_deleted_pass_through_keeps_both_parts_points() {
        let mut g = board();
        edit::delete(&mut g, "p");
        clean(&mut g);
        assert_eq!(g["routers"][0]["rules"][0]["target"], "s");
        assert_eq!(of(&g, "r/q>s"), ("straight".into(), vec![(6.0, 7.0), (8.0, 9.0)]));
        assert!(g["lines"].get("O1>s").is_none());
    }

    #[test]
    fn a_snippet_keeps_the_points_between_its_blocks() {
        let mut g = board();
        let snip = crate::snippets::take(&g, &["a", "r", "p"], "S").unwrap();
        // (its corner, a card at 10, 20 and the others at 0, 0, is 0, 0)
        assert_eq!(snip["graph"]["lines"].as_object().unwrap().len(), 2);
        crate::snippets::insert(&mut g, &snip, 100.0, 1000.0);
        clean(&mut g);
        assert_eq!(g["lines"].as_object().unwrap().len(), 5);
        let r = g["routers"][1].clone();
        let to = r["rules"][0]["target"].as_str().unwrap();
        let link = key(&Source(r["id"].as_str().unwrap().into(), r["rules"][0]["id"].as_str().map(String::from)), to);
        assert_eq!(of(&g, &link), ("straight".into(), vec![(106.0, 1007.0)]));
    }
}
