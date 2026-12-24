//! Whether one block of the canvas leads to another: the ways from the first to the second along the links, through
//! pass-through lanes, wireless pairs, routers and groups. A way that is wired but that nothing takes now (the other
//! side of a switch, a rule with no condition) is told apart from none at all.

use crate::canvas::{Node, View};
use crate::graph::Obj;
use crate::i18n::tr;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};

/// a block, reached on this input lane
type At = (usize, usize);

struct Step {
    from: At,
    to: At,
    link: Option<usize>,
    /// why nothing goes this way now
    shut: Option<String>,
    /// the rule or side it takes ("" = the only way on)
    by: String,
}

/// What is said about A and B.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub linked: bool,
    /// the first line, then what more there is to say
    pub lines: Vec<String>,
    /// the links of every way between them (their numbers on the canvas)
    pub links: Vec<usize>,
}

impl Answer {
    pub fn to_json(&self) -> Value {
        json!({"ev": "link_check", "linked": self.linked, "text": self.lines.join("\n"), "links": self.links})
    }
}

/// a wireless pair's two halves
fn other_half(v: &View, key: &str) -> Option<usize> {
    let out = format!("{key}/out");
    v.nodes.iter().position(|n| n.key == out)
}

/// everything that leads on, from every block on every lane it can be reached on
fn steps(v: &View) -> Vec<Step> {
    let index: HashMap<&str, usize> = v.nodes.iter().enumerate().map(|(i, n)| (n.key.as_str(), i)).collect();
    let mut out = vec![];
    for (i, n) in v.nodes.iter().enumerate() {
        for lane in 0..n.ins.max(1) {
            if n.kind == 3
                && let Some(half) = other_half(v, &n.key)
            {
                out.push(Step { from: (i, lane), to: (half, 0), link: None, shut: None, by: String::new() });
                continue;
            }
            let ways: Vec<(usize, Option<String>, String)> = match n.kind {
                // (the half a wireless pair comes out of has no wires, only its one way on)
                3 if n.ins > 0 => n.wires.iter().filter(|w| w.0 == lane).map(|w| (w.1, None, String::new())).collect(),
                1 => (0..n.outs).map(|o| (o, shut(n, o), n.out_labels.get(o).cloned().unwrap_or_default())).collect(),
                _ => vec![(0, None, String::new())],
            };
            for (o, shut, by) in ways {
                for (k, l) in v.links.iter().enumerate().filter(|(_, l)| l.from == n.key && l.out == o) {
                    let Some(&to) = index.get(l.to.as_str()) else { continue };
                    let (shut, by) = (shut.clone(), by.clone());
                    out.push(Step { from: (i, lane), to: (to, l.inp), link: Some(k), shut, by });
                }
            }
        }
    }
    out
}

/// why a router's output `o` takes nothing now
fn shut(n: &Node, o: usize) -> Option<String> {
    let last = o + 1 == n.outs;
    match n.switch {
        Some(on) if on == last => {
            let t = if on { tr("The switch '{name}' is on") } else { tr("The switch '{name}' is off") };
            Some(t.replace("{name}", &n.title))
        }
        None if !last && !n.conds.get(o).copied().unwrap_or(false) => {
            let rule = n.out_labels.get(o).cloned().unwrap_or_default();
            Some(tr("Rule '{rule}' of '{name}' has no condition").replace("{rule}", &rule).replace("{name}", &n.title))
        }
        _ => None,
    }
}

/// The shortest way from a block of `a` to one of `b` (`open`: only what traffic takes now), as numbers of `steps`; and
/// the links on any such way.
fn way(steps: &[Step], a: &[usize], b: &[usize], open: bool) -> Option<(Vec<usize>, Vec<usize>)> {
    let used: Vec<usize> = (0..steps.len()).filter(|i| !open || steps[*i].shut.is_none()).collect();
    let spread = |start: Vec<At>, back: bool| {
        let mut came: HashMap<At, Option<usize>> = start.iter().map(|s| (*s, None)).collect();
        let mut next: VecDeque<At> = start.into();
        while let Some(at) = next.pop_front() {
            for &i in &used {
                let (from, to) = if back { (steps[i].to, steps[i].from) } else { (steps[i].from, steps[i].to) };
                if from == at && !came.contains_key(&to) {
                    came.insert(to, Some(i));
                    next.push_back(to);
                }
            }
        }
        came
    };
    let start: HashSet<At> = used.iter().map(|&i| steps[i].from).filter(|s| a.contains(&s.0)).collect();
    let there = spread(start.into_iter().collect(), false);
    let ends: Vec<At> = there.keys().filter(|s| b.contains(&s.0)).copied().collect();
    let length = |mut at: At| {
        let mut path = vec![];
        while let Some(Some(i)) = there.get(&at) {
            path.push(*i);
            at = steps[*i].from;
        }
        path.reverse();
        path
    };
    let path = ends.iter().map(|e| length(*e)).filter(|p| !p.is_empty()).min_by_key(|p| (p.len(), p.clone()))?;
    let back = spread(ends, true);
    // (what is inside the group it starts from is not the way out of it)
    let inside = |s: &Step| a.contains(&s.from.0) && a.contains(&s.to.0);
    let mut links: Vec<usize> = used
        .iter()
        .filter(|&&i| {
            there.contains_key(&steps[i].from) && back.contains_key(&steps[i].to) && !b.contains(&steps[i].from.0)
        })
        .filter(|&&i| !inside(&steps[i]))
        .filter_map(|&i| steps[i].link)
        .collect();
    links.sort_unstable();
    links.dedup();
    Some((path, links))
}

/// "A → router (rule) → B"
fn told(v: &View, steps: &[Step], path: &[usize]) -> String {
    let mut out = String::new();
    for (k, i) in path.iter().enumerate() {
        let s = &steps[*i];
        if k == 0 {
            out += &v.nodes[s.from.0].title;
        }
        if !s.by.is_empty() {
            out += &format!(" ({})", s.by);
        }
        out += " → ";
        out += &v.nodes[s.to.0].title;
    }
    out
}

/// What `key` names: its name, and its blocks (one; a canvas group's, "group:<id>", all of them).
fn end(v: &View, g: &Obj, key: &str) -> Option<(String, Vec<usize>)> {
    let Some(id) = key.strip_prefix("group:") else {
        let i = v.nodes.iter().position(|n| n.key == key)?;
        return Some((v.nodes[i].title.clone(), vec![i]));
    };
    let group = g.get("groups")?.as_array()?.iter().find(|x| x["id"] == json!(id))?;
    let of = |n: &Node| {
        let has = |k: &str| group["members"].as_array().is_some_and(|m| m.contains(&json!(k)));
        has(&n.key) || n.key.strip_suffix("/out").is_some_and(has)
    };
    let blocks = (0..v.nodes.len()).filter(|i| of(&v.nodes[*i])).collect();
    Some((group["name"].as_str().unwrap_or("").to_string(), blocks))
}

/// Whether `a` leads to `b` on this canvas (`v`, the view of `g`): blocks by their keys, or groups.
pub fn check(v: &View, g: &Obj, a: &str, b: &str) -> Option<Answer> {
    let ((from, a), (to, b)) = (end(v, g, a)?, end(v, g, b)?);
    let names = |t: &str| tr(t).replace("{a}", &from).replace("{b}", &to);
    let (a, b) = (a.as_slice(), b.as_slice());
    if a.iter().any(|x| b.contains(x)) {
        return Some(Answer { linked: false, lines: vec![tr("Choose two different blocks")], links: vec![] });
    }
    let steps = steps(v);
    if let Some((path, links)) = way(&steps, a, b, true) {
        let mut lines = vec![names("Connected: '{a}' leads to '{b}'"), told(v, &steps, &path)];
        if links.len() > path.iter().filter(|i| steps[**i].link.is_some()).count() {
            lines.push(tr("There are other ways too"));
        }
        return Some(Answer { linked: true, lines, links });
    }
    if let Some((path, links)) = way(&steps, a, b, false) {
        let mut lines = vec![names("Wired, but nothing goes from '{a}' to '{b}' now"), told(v, &steps, &path)];
        lines.extend(path.iter().filter_map(|i| steps[*i].shut.clone()));
        return Some(Answer { linked: false, lines, links });
    }
    if let Some((path, links)) = way(&steps, b, a, true).or_else(|| way(&steps, b, a, false)) {
        let lines = vec![names("Only the other way round: '{b}' leads to '{a}'"), told(v, &steps, &path)];
        return Some(Answer { linked: false, lines, links });
    }
    Some(Answer {
        linked: false,
        lines: vec![names("Not connected: no link leads from '{a}' to '{b}'")],
        links: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph;

    fn board(on: bool) -> (View, Obj) {
        let g = graph::validate(&json!({
            "inbounds": [{"id": "c", "name": "Card", "inbound": {"type": "http", "port": 1080}, "target": "L1"}],
            "relays": [
                {"id": "p", "name": "Lanes", "routed": true, "inputs": [{"id": "L1", "out": "O2"}, {"id": "L2", "out": "O1"}],
                    "outputs": [{"id": "O1", "target": "x"}, {"id": "O2", "target": "W1"}]},
                {"id": "w", "name": "Near", "name_out": "Far", "wireless": true, "number": 1,
                    "inputs": [{"id": "W1", "out": "V1"}], "outputs": [{"id": "V1", "target": "s"}]},
            ],
            "routers": [
                {"id": "s", "name": "Mode", "style": "if", "switch": true, "switch_on": on,
                    "rules": [{"id": "z", "match": {}, "target": "r"}], "default": "k"},
                {"id": "r", "name": "Rules", "rules": [{"id": "e", "name": "empty", "match": {}, "target": "x"},
                    {"id": "f", "name": "sites", "match": {"domain": ["a.test"]}, "target": "grp"}], "default": "d"},
            ],
            "outbounds": [{"id": "d", "name": "Direct", "outbound": {"type": "direct"}},
                {"id": "x", "name": "Unused", "outbound": {"type": "direct"}},
                {"id": "k", "name": "Stop", "outbound": {"type": "block"}},
                {"id": "grp", "name": "Group", "members": ["d", "m"], "outbound": {"type": "group"}},
                {"id": "m", "name": "Member", "outbound": {"type": "socks5", "host": "h", "port": 1}}],
            "groups": [{"id": "box", "name": "Exits", "members": ["d", "m"]}, {"id": "in", "name": "In", "members": ["c", "p"]}],
        }));
        (crate::canvas::build(&g, &|_| String::new(), &|_| false), g)
    }

    #[test]
    fn through_lanes_pairs_and_routers() {
        let (v, g) = board(true);
        let a = check(&v, &g, "c", "m").unwrap();
        assert!(a.linked);
        assert_eq!(
            a.lines[1],
            format!("Card → Lanes → Near → Far → Mode ({}) → Rules (sites) → Group → Member", tr("then"))
        );
        // (one link each, and none for the pair's jump)
        assert_eq!(a.links.len(), 6);
        // by the default and by a rule's group: both are lit
        let a = check(&v, &g, "c", "d").unwrap();
        assert!(a.linked && a.lines.len() == 3 && a.links.len() == 7, "{a:?}");
        // the lane beside it goes elsewhere, a rule with no condition takes nothing
        let a = check(&v, &g, "c", "x").unwrap();
        assert!(!a.linked && a.links.len() == 5 && a.lines.last().unwrap().contains("empty"), "{a:?}");
    }

    #[test]
    fn switches_and_the_way_back() {
        let (v, g) = board(false);
        let a = check(&v, &g, "c", "m").unwrap();
        assert!(!a.linked && a.lines.iter().any(|l| l.contains("Mode")), "{a:?}");
        assert!(check(&v, &g, "c", "k").unwrap().linked);
        assert!(check(&v, &g, "w/out", "k").unwrap().linked, "from a pair's far half");
        let a = check(&v, &g, "d", "c").unwrap();
        assert!(!a.linked && !a.links.is_empty());
        let a = check(&v, &g, "k", "d").unwrap();
        assert_eq!((a.linked, a.links.len(), a.lines.len()), (false, 0, 1));
        assert!(check(&v, &g, "c", "gone").is_none() && !check(&v, &g, "c", "c").unwrap().linked);
    }

    #[test]
    fn between_groups() {
        let (v, g) = board(true);
        let a = check(&v, &g, "group:in", "group:box").unwrap();
        assert!(a.linked && a.lines[0].contains("Exits") && !a.links.contains(&0), "{a:?}");
        assert!(check(&v, &g, "c", "group:box").unwrap().linked);
        assert!(!check(&v, &g, "c", "group:in").unwrap().linked);
        assert!(check(&v, &g, "c", "group:gone").is_none());
    }
}
