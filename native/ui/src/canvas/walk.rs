//! Getting around the board without a pointer: the order blocks are read in, the next block in a direction, and
//! what a screen reader says of each (`pages/canvas/a11y.rs` puts it in the accessibility tree).

use std::collections::HashMap;

use proxydock_core::i18n::tr;

use super::board::{Board, Kind, Node, Status, Tone};

/// Blocks whose left edges are this close are one column.
const COLUMN: f32 = 120.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Left,
    Right,
    Up,
    Down,
}

/// What is said of a block: its name (title, what it is, its state) and more (info lines, its links).
#[derive(Clone, Debug, PartialEq)]
pub struct Spoken {
    pub id: u32,
    pub label: String,
    pub more: String,
}

/// The blocks in reading order: columns from the left (the way traffic goes), each from the top.
pub fn order(b: &Board) -> Vec<&Node> {
    let mut v: Vec<&Node> = b.nodes.iter().collect();
    v.sort_by(|a, b| a.x.total_cmp(&b.x));
    // (a column starts at its leftmost block, so near-equal edges never split on a rounding line)
    let mut start = 0;
    while start < v.len() {
        let end = v[start..].iter().position(|n| n.x - v[start].x > COLUMN).map_or(v.len(), |i| start + i);
        v[start..end].sort_by(|a, b| a.y.total_cmp(&b.y).then(a.id.cmp(&b.id)));
        start = end;
    }
    v
}

/// The block after `from` in reading order (before it when `back`); from nothing, the first (the last). None at
/// the end.
pub fn step(b: &Board, from: Option<u32>, back: bool) -> Option<u32> {
    let ids: Vec<u32> = order(b).iter().map(|n| n.id).collect();
    match from.and_then(|f| ids.iter().position(|i| *i == f)) {
        Some(i) if back => i.checked_sub(1).map(|i| ids[i]),
        Some(i) => ids.get(i + 1).copied(),
        None if back => ids.last().copied(),
        None => ids.first().copied(),
    }
}

/// The nearest block that way from `from`; one straight ahead before one off to the side.
pub fn toward(b: &Board, from: u32, way: Way) -> Option<u32> {
    let mid = |n: &Node| {
        let r = n.rect();
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    };
    let (x, y) = mid(b.node(from)?);
    b.nodes
        .iter()
        .filter(|n| n.id != from)
        .filter_map(|n| {
            let (dx, dy) = (mid(n).0 - x, mid(n).1 - y);
            let (ahead, aside) = match way {
                Way::Left => (-dx, dy.abs()),
                Way::Right => (dx, dy.abs()),
                Way::Up => (-dy, dx.abs()),
                Way::Down => (dy, dx.abs()),
            };
            (ahead > 1.0 && aside <= ahead * 2.0).then_some((ahead + aside * 2.0, n.id))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, id)| id)
}

/// Every block in reading order with what is said of it, kept short (it is heard at every step): the title, the
/// kind, the state and the core's latency / speed (`badges`, by block key); then its warnings and where it leads.
/// Addresses, who uses it and where it comes from are left to its editor and to the block before it.
pub fn spoken(b: &Board, badges: &HashMap<String, (String, u8)>) -> Vec<Spoken> {
    let titles: HashMap<u32, &str> = b.nodes.iter().map(|n| (n.id, n.title.as_str())).collect();
    let mut to: HashMap<u32, Vec<&str>> = HashMap::new();
    for l in &b.links {
        if let Some(z) = titles.get(&l.to.0) {
            let outs = to.entry(l.from.0).or_default();
            // (two lanes to the same block are said once)
            if !outs.contains(z) {
                outs.push(z);
            }
        }
    }
    order(b)
        .into_iter()
        .map(|n| {
            let state = match n.status {
                Status::Running => tr("Running"),
                Status::Stopped => tr("Stopped"),
                Status::Error => tr("Error"),
                Status::Unknown => String::new(),
            };
            let kind = kind(&n.detail);
            let kind = if kind == n.title { String::new() } else { kind };
            let badge = badges.get(&n.key).map(|(t, _)| t.clone()).unwrap_or_default();
            let mut more: Vec<String> =
                n.lines.iter().filter(|(_, tone)| *tone == Tone::Warn).map(|(t, _)| t.clone()).collect();
            match to.get(&n.id) {
                Some(v) => more.push(format!("{}: {}", tr("Output"), v.join(", "))),
                // (a way out needs nothing after it)
                None if !n.outs.is_empty() && n.kind != Kind::Outbound => {
                    more.push(format!("{}: {}", tr("Output"), tr("not connected")));
                }
                None => {}
            }
            Spoken { id: n.id, label: said(&[n.title.clone(), kind, state, badge], ", "), more: said(&more, ". ") }
        })
        .collect()
}

/// What a block is, without its address ("VLESS tunnel tokyo.example:443", "mixed · 127.0.0.1:7890").
fn kind(detail: &str) -> String {
    let words: Vec<&str> = detail.split_whitespace().filter(|w| !w.contains(':')).collect();
    words.join(" ").trim_end_matches(['·', ' ']).to_string()
}

/// the parts that say something, joined
fn said(parts: &[String], with: &str) -> String {
    parts.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(with)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::demo;

    fn titles(b: &Board) -> Vec<&str> {
        order(b).iter().map(|n| n.title.as_str()).collect()
    }

    #[test]
    fn blocks_are_read_by_column_then_from_the_top() {
        let b = demo();
        assert_eq!(titles(&b), ["혼합 프록시", "HTTP", "IF 규칙", "직접 연결", "차단", "도쿄", "중계 서버"]);
        // a block a little to the right is still in the column
        let mut b = Board::default();
        b.add(Kind::Inbound, "low", "", (0.0, 200.0), &[], &[]);
        b.add(Kind::Inbound, "high", "", (90.0, 0.0), &[], &[]);
        assert_eq!(titles(&b), ["high", "low"]);
    }

    #[test]
    fn stepping_visits_every_block_once_and_stops_at_the_ends() {
        let b = demo();
        let (mut at, mut seen) = (step(&b, None, false), Vec::new());
        while let Some(id) = at {
            seen.push(id);
            at = step(&b, Some(id), false);
        }
        assert_eq!(seen, order(&b).iter().map(|n| n.id).collect::<Vec<_>>());
        assert_eq!(step(&b, None, true), seen.last().copied());
        assert_eq!(step(&b, Some(seen[0]), true), None);
        assert_eq!(step(&Board::default(), None, false), None);
    }

    #[test]
    fn a_direction_finds_the_nearest_block_that_way() {
        let b = demo();
        let id = |t: &str| b.nodes.iter().find(|n| n.title == t).unwrap().id;
        assert_eq!(toward(&b, id("혼합 프록시"), Way::Right), Some(id("IF 규칙")));
        assert_eq!(toward(&b, id("혼합 프록시"), Way::Down), Some(id("HTTP")));
        assert_eq!(toward(&b, id("도쿄"), Way::Up), Some(id("차단")));
        assert_eq!(toward(&b, id("도쿄"), Way::Right), Some(id("중계 서버")));
        assert_eq!(toward(&b, id("혼합 프록시"), Way::Left), None);
    }

    #[test]
    fn a_block_says_its_state_and_its_links() {
        // (the language is the whole process's, and other tests set it too: always to this one)
        proxydock_core::i18n::apply(&serde_json::json!({"language": "ko"}));
        let mut b = demo();
        b.nodes.iter_mut().for_each(|n| n.key = n.title.clone());
        let badges = HashMap::from([("도쿄".to_string(), ("84 ms".to_string(), 1))]);
        let all = spoken(&b, &badges);
        let of = |t: &str| all.iter().find(|s| s.label.starts_with(t)).unwrap();
        assert!(of("차단").label.ends_with(&tr("Stopped")));
        assert!(of("도쿄").label.ends_with("84 ms"));
        assert_eq!(of("IF 규칙").more, format!("{}: 직접 연결, 차단, 도쿄", tr("Output")));
        // no address; a warning is kept, other lines are not; the title is not said again as the kind
        assert!(of("혼합 프록시").label.starts_with("혼합 프록시, mixed"));
        assert!(!of("혼합 프록시").label.contains("7890"));
        let i = b.nodes.iter().position(|n| n.title == "차단").unwrap();
        b.nodes[i].detail = "차단".into();
        b.nodes[i].lines = vec![("평소".into(), Tone::Normal), ("주의".into(), Tone::Warn)];
        let block = spoken(&b, &badges).into_iter().find(|s| s.id == b.nodes[i].id).unwrap();
        assert_eq!(block.label.matches("차단").count(), 1);
        assert_eq!(block.more, "주의");
        // an output that leads nowhere
        let links = std::mem::take(&mut b.links);
        assert!(!links.is_empty());
        assert!(spoken(&b, &badges)[0].more.contains(&tr("not connected")));
    }
}
