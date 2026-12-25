//! A block open in the editor while the board under it changes (a link drawn on the canvas, a block renamed, moved or
//! deleted, an undo): what changed on the board goes into the editor's draft, and what was typed into it stays.

use serde_json::{Map, Value, json};

use crate::graph;

type Obj = Map<String, Value>;

/// `mine` (made from `old`) with what changed from `old` to `new` in it. Where both changed the same value, the
/// board's is the newer one and wins. Lists of rows with an id (or of plain ids) are merged row by row.
pub fn merge(old: &Value, new: &Value, mine: &Value) -> Value {
    if old == new {
        return mine.clone();
    }
    if old == mine {
        return new.clone();
    }
    match (old, new, mine) {
        (Value::Object(o), Value::Object(n), Value::Object(m)) => {
            let mut out = m.clone();
            for k in o.keys().filter(|k| !n.contains_key(*k)) {
                out.remove(k);
            }
            for (k, v) in n.iter().filter(|(k, v)| o.get(*k) != Some(*v)) {
                let merged = match (o.get(k), m.get(k)) {
                    (Some(o), Some(m)) => merge(o, v, m),
                    _ => v.clone(),
                };
                out.insert(k.clone(), merged);
            }
            Value::Object(out)
        }
        (Value::Array(o), Value::Array(n), Value::Array(m)) => match (ids(o), ids(n), ids(m)) {
            (Some(oi), Some(ni), Some(mi)) => {
                let mut out = vec![];
                for (x, id) in m.iter().zip(&mi) {
                    match (at(&oi, id), at(&ni, id)) {
                        // (taken off the board)
                        (Some(_), None) => {}
                        (Some(a), Some(b)) => out.push(merge(&o[a], &n[b], x)),
                        _ => out.push(x.clone()),
                    }
                }
                out.extend(
                    n.iter().zip(&ni).filter(|(_, id)| !oi.contains(id) && !mi.contains(id)).map(|x| x.0.clone()),
                );
                Value::Array(out)
            }
            _ => new.clone(),
        },
        _ => new.clone(),
    }
}

fn at(ids: &[&str], id: &str) -> Option<usize> {
    ids.iter().position(|x| *x == id)
}

/// Each row's id (a plain text is its own); None: rows without one.
fn ids(list: &[Value]) -> Option<Vec<&str>> {
    list.iter().map(|x| x.as_str().or_else(|| x["id"].as_str())).collect()
}

/// Whether a row of one of the block's lists has another place in `new` than in `old` (rows added at the end move none).
pub fn moved(old: &Value, new: &Value) -> bool {
    old.as_object().into_iter().flatten().any(|(k, v)| match (v.as_array(), new[k].as_array()) {
        (Some(a), Some(b)) => match (ids(a), ids(b)) {
            (Some(a), Some(b)) => !b.starts_with(&a),
            _ => false,
        },
        _ => false,
    })
}

/// Links of a draft to what is no longer on the board are cut.
pub fn cut_dead(g: &Obj, kind: &str, node: &mut Value) {
    if kind == "group" {
        return;
    }
    // (a pass-through's own lanes may be new in the draft)
    let relays = g.get("relays").and_then(Value::as_array).into_iter().flatten();
    let lanes: Vec<String> = relays
        .chain([&*node])
        .flat_map(|r| r["inputs"].as_array().into_iter().flatten())
        .filter_map(|x| x["id"].as_str().map(String::from))
        .collect();
    let alive = |t: &str| graph::find(g, t).is_some() || lanes.iter().any(|l| l == t);
    let fix = |x: &mut Value, k: &str| {
        if x[k].as_str().is_some_and(|t| !t.is_empty() && !alive(t)) {
            x[k] = json!(null);
        }
    };
    for k in ["target", "via", "default"] {
        fix(node, k);
    }
    for list in ["rules", "outputs"] {
        for x in node.get_mut(list).and_then(Value::as_array_mut).into_iter().flatten() {
            fix(x, "target");
        }
    }
    if let Some(m) = node.get_mut("members").and_then(Value::as_array_mut) {
        m.retain(|x| x.as_str().is_none_or(&alive));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_boards_changes_go_in_and_the_typed_ones_stay() {
        let old = json!({"name": "R", "pos": [0, 0], "default": null, "rules": [
            {"id": "a", "name": "kr", "target": null}, {"id": "b", "name": "ads", "target": "d"}]});
        let mut new = old.clone();
        new["pos"] = json!([40, 8]);
        new["rules"][0]["target"] = json!("d");
        new["default"] = json!("d");
        let mut mine = old.clone();
        mine["name"] = json!("typed");
        mine["rules"][0]["name"] = json!("korea");
        mine["rules"].as_array_mut().unwrap().push(json!({"id": "c", "name": "mine", "target": null}));
        let m = merge(&old, &new, &mine);
        assert_eq!((&m["name"], &m["pos"], &m["default"]), (&json!("typed"), &json!([40, 8]), &json!("d")));
        assert_eq!(m["rules"][0], json!({"id": "a", "name": "korea", "target": "d"}));
        assert_eq!(m["rules"][2]["name"], "mine");
        // nothing typed: the board's; nothing changed there: the draft
        assert_eq!(merge(&old, &new, &old), new);
        assert_eq!(merge(&old, &old, &mine), mine);
    }

    #[test]
    fn rows_come_go_and_are_told_when_they_move() {
        let (old, new) = (json!(["a", "b"]), json!(["b", "n"]));
        assert_eq!(merge(&old, &new, &json!(["b", "a", "m"])), json!(["b", "m", "n"]));
        let of = |v: Value| json!({"rules": v});
        assert!(moved(&of(old.clone()), &of(new)));
        assert!(!moved(&of(old), &of(json!(["a", "b", "c"]))));
        // the same value changed on both sides: the board's is the newer
        assert_eq!(merge(&json!("x"), &json!("y"), &json!("z")), "y");
    }

    #[test]
    fn a_link_to_a_block_that_is_gone_is_cut() {
        let g = graph::validate(&json!({"outbounds": [{"id": "d", "name": "D", "outbound": {"type": "direct"}}]}));
        let mut n = json!({"target": "gone", "rules": [{"target": "d"}, {"target": "gone"}], "members": ["d", "gone"]});
        cut_dead(&g, "router", &mut n);
        assert_eq!(n["target"], Value::Null);
        assert_eq!(n["rules"], json!([{"target": "d"}, {"target": null}]));
        assert_eq!(n["members"], json!(["d"]));
    }
}
