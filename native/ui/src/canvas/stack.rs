//! What is over what on the canvas: loose blocks and open groups in one stack, lowest first. An open group is one
//! thing in it: its box covers what is under it, and its blocks stand on the box together. Pure, like the board.

use std::collections::{HashMap, HashSet};

use super::{
    board::{Board, Link, Node},
    geom::{Route, Stretch, View},
};

/// a line this far out of a group's box has left it (world units)
const OUT: f32 = 1.0;
/// one that comes this near the edge and turns back has left it as well: next to a port there is no room to go out
/// (less than `groups::PAD`, so no pin of the group's blocks is that near)
const RIM: f32 = 16.0;

/// One level of the stack: an open group with its blocks, or loose blocks with no group between them.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// the group (its index in `Board::groups`)
    pub group: Option<usize>,
    /// its blocks, the last on top
    pub nodes: Vec<u32>,
}

impl Board {
    /// each block's open group
    fn open_groups(&self) -> HashMap<u32, usize> {
        let open = self.groups.iter().enumerate().filter(|(_, g)| !g.collapsed);
        open.flat_map(|(i, g)| g.members.iter().map(move |&m| (m, i))).collect()
    }

    /// The stack, lowest first. A group is where its topmost block is.
    pub fn stack(&self) -> Vec<Layer> {
        let of = self.open_groups();
        let last: HashMap<usize, usize> =
            self.nodes.iter().enumerate().filter_map(|(k, n)| Some((*of.get(&n.id)?, k))).collect();
        let mut out: Vec<Layer> = vec![];
        for (k, n) in self.nodes.iter().enumerate() {
            match of.get(&n.id) {
                None => match out.last_mut().filter(|l| l.group.is_none()) {
                    Some(l) => l.nodes.push(n.id),
                    None => out.push(Layer { group: None, nodes: vec![n.id] }),
                },
                Some(g) if last[g] == k => {
                    let members = self.nodes.iter().filter(|m| of.get(&m.id) == Some(g)).map(|m| m.id).collect();
                    out.push(Layer { group: Some(*g), nodes: members });
                }
                Some(_) => {}
            }
        }
        out
    }

    /// The selected blocks to the top, each with the whole of its group.
    pub(super) fn raise_selected(&mut self) {
        let of = self.open_groups();
        let touched: HashSet<usize> = self.selected.iter().filter_map(|id| of.get(id).copied()).collect();
        let level = |n: &Node| match of.get(&n.id) {
            _ if self.selected.contains(&n.id) => 2,
            Some(g) if touched.contains(g) => 1,
            _ => 0,
        };
        let mut order: Vec<(u8, Node)> = self.nodes.iter().map(|n| (level(n), n.clone())).collect();
        order.sort_by_key(|(l, _)| *l);
        self.nodes = order.into_iter().map(|(_, n)| n).collect();
    }

    /// The blocks in the order they had on `old` (the core sends a board in its own order); new ones on top.
    pub fn stacked_like(&mut self, old: &Board) {
        let was: HashMap<&str, usize> =
            old.nodes.iter().enumerate().filter(|(_, n)| !n.key.is_empty()).map(|(i, n)| (n.key.as_str(), i)).collect();
        self.nodes.sort_by_key(|n| was.get(n.key.as_str()).copied().unwrap_or(usize::MAX));
    }

    /// The stretch of link `l` that is behind open group `g`'s box, not on it (None: it is all on it). `line`: the
    /// link as `view` shows it; `above`: the loose blocks over the group.
    ///
    /// On the box is what comes from a block in the group, or from a loose one lying on the box, up to where the line
    /// leaves the box: where it comes back it passes behind. A link between two blocks of the group is the group's
    /// own, all of it on the box: it moves with the box, so what is behind could never be reached.
    pub fn link_behind(&self, l: &Link, line: &Route, g: usize, view: &View, above: &HashSet<u32>) -> Option<Stretch> {
        let end = line.end();
        let members = &self.groups[g].members;
        let ends = [l.from.0, l.to.0];
        if ends.iter().all(|id| members.contains(id)) {
            return None;
        }
        let Some(rect) = self.group_rect(g) else { return Some(0.0..=end) };
        let on = ends.map(|id| {
            members.contains(&id) || (above.contains(&id) && self.node(id).is_some_and(|n| n.rect().intersects(&rect)))
        });
        if on == [false, false] {
            return Some(0.0..=end);
        }
        let inside = |by: f32| line.inside(&view.rect_to_screen(&rect.inflate(by)));
        let (inner, outer) = (inside(-RIM), inside(OUT));
        // (each from its own end: to halfway through where it is out of the box, so nothing shows at the edge, but not
        // on from the rim back into the middle)
        let (mut from, mut to) = (0.0, end);
        if on[0]
            && let Some(s) = outer.first().filter(|s| *s.start() == 0.0)
        {
            let out = (s.end() + outer.get(1).map_or(end, |next| *next.start())) / 2.0;
            from = inner.get(1).map_or(out, |back| out.min(*back.start()));
        }
        if on[1]
            && let Some(s) = outer.last().filter(|s| *s.end() == end)
        {
            let out = (s.start() + outer.iter().rev().nth(1).map_or(0.0, |before| *before.end())) / 2.0;
            to = inner.iter().rev().nth(1).map_or(out, |back| out.max(*back.end()));
        }
        (from < to).then_some(from..=to)
    }
}

/// The loose blocks above layer `k` of the stack.
pub fn loose_above(stack: &[Layer], k: usize) -> HashSet<u32> {
    stack[k + 1..].iter().filter(|l| l.group.is_none()).flat_map(|l| l.nodes.iter().copied()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{
        board::{Button, Hit, Kind, Mods, Pin, Side},
        geom::{P, Shape},
        groups::Group,
    };

    /// a, b in group "g"; c loose on the box, d loose elsewhere
    fn board() -> (Board, [u32; 4]) {
        let mut b = Board::default();
        let mut add = |key: &str, x: f32| {
            let id = b.add(Kind::Outbound, key, "", (x, 0.0), &["i"], &["o"]);
            b.nodes.last_mut().unwrap().key = key.into();
            id
        };
        let ids = [add("a", 0.0), add("b", 600.0), add("c", 300.0), add("d", 2000.0)];
        b.groups.push(Group::new("g", "G", None, vec![ids[0], ids[1]], false));
        (b, ids)
    }

    #[test]
    fn a_chosen_group_covers_the_blocks_that_are_not_in_it() {
        let (mut b, [ga, gb, c, d]) = board();
        let loose = Layer { group: None, nodes: vec![c, d] };
        assert_eq!(b.stack(), [Layer { group: Some(0), nodes: vec![ga, gb] }, loose.clone()]);
        // one of its blocks chosen: all of it comes up, that one on top
        b.selected = [ga].into();
        b.raise_selected();
        assert_eq!(b.stack(), [loose, Layer { group: Some(0), nodes: vec![gb, ga] }]);
        // the block it covers: its body can still be pressed (it comes up), its pins cannot
        let at = b.node(c).unwrap().rect();
        assert_eq!(b.hit((at.x + 20.0, at.y + 20.0), 1.0), Hit::Node(c));
        let pin = b.node(c).unwrap().pin(crate::canvas::board::Side::In, 0);
        assert_eq!(b.hit((pin.0 + 1.0, pin.1), 1.0), Hit::Node(c));
        b.press((at.x + 20.0, at.y + 20.0), &View::default(), Button::Left, Mods::default());
        assert_eq!(b.stack().last().unwrap().nodes, [c]);
        assert!(matches!(b.hit(pin, 1.0), Hit::Pin(_)));
    }

    #[test]
    fn the_order_stays_when_the_core_sends_the_board_again() {
        let (mut b, [ga, _, c, _]) = board();
        b.selected = [c].into();
        b.raise_selected();
        b.selected = [ga].into();
        b.raise_selected();
        let (mut new, _) = board();
        let id = new.add(Kind::Outbound, "e", "", (0.0, 900.0), &[], &[]);
        new.nodes.last_mut().unwrap().key = "e".into();
        new.stacked_like(&b);
        let keys = |b: &Board| b.nodes.iter().map(|n| n.key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(&new)[..4], keys(&b)[..]);
        assert_eq!(new.nodes.last().unwrap().id, id);
    }

    #[test]
    fn a_link_is_on_the_box_only_from_what_is_on_it() {
        let (mut b, [ga, _, c, d]) = board();
        b.connect((ga, 0), (d, 0));
        b.connect((c, 0), (d, 0));
        // (as far as the box: d is out of it)
        assert!(*behind(&b, 0, &[]).unwrap().start() > 0.0);
        assert!(*behind(&b, 1, &[c, d]).unwrap().start() > 0.0);
        assert_eq!(behind(&b, 1, &[d]), Some(0.0..=1.0));
        let stack = b.stack();
        assert_eq!(loose_above(&stack, 0), [c, d].into());
    }

    /// what of link `i` is behind the group's box
    fn behind(b: &Board, i: usize, above: &[u32]) -> Option<Stretch> {
        let (l, v) = (&b.links[i], View::default());
        b.link_behind(l, &b.line(l).unwrap(), 0, &v, &above.iter().copied().collect())
    }

    #[test]
    fn a_link_that_left_the_box_comes_back_behind_it() {
        let (mut b, [ga, gb, c, d]) = board();
        b.shape = Shape::Square;
        b.nodes.iter_mut().find(|n| n.id == ga).unwrap().y = 300.0;
        b.nodes.iter_mut().find(|n| n.id == d).unwrap().x = -900.0;
        b.groups[0].members = vec![ga, gb];
        let r = b.group_rect(0).unwrap();
        let (left, right) = (r.x, r.x + r.w);
        // from the right of the group back over it to a block on its left; by a point that is over the box
        let id = b.connect((gb, 0), (d, 0)).unwrap();
        let start = b.pin_pos(Pin { node: gb, side: Side::Out, lane: 0 }).unwrap();
        let points = |b: &mut Board, p: Vec<P>| b.links.iter_mut().find(|l| l.id == id).unwrap().points = p;
        // (well out of the box; hardly out of it; along its edge, but not out)
        for x in [right + 80.0, right + 3.0, right - 4.0] {
            points(&mut b, vec![(x, start.1), (x, 200.0), (300.0, 200.0)]);
            // (nothing else in the way)
            b.nodes.iter_mut().find(|n| n.id == c).unwrap().y = 2000.0;
            // (the line, or its first point there)
            let hit = b.hit((start.0 + 16.0, start.1), 1.0);
            assert!(matches!(hit, Hit::Link(_) | Hit::Bend { point: 0, .. }), "{x}: {hit:?} on its way out");
            for at in [(300.0, 200.0), (right - 40.0, 200.0), (left + 30.0, 200.0)] {
                assert_eq!(b.hit(at, 1.0), Hit::Empty, "{x}: {at:?} is behind the box");
            }
            // out of the box on the other side it can be taken again
            assert_eq!(b.hit((left - 30.0, 200.0), 1.0), Hit::Link(id));
            // the same at any zoom
            let v = View { pan: (30.0, -70.0), zoom: 0.4 };
            let l = b.link(id).unwrap();
            let far = b.link_behind(l, &b.route(l, &v).unwrap(), 0, &v, &HashSet::new()).unwrap();
            let near = behind(&b, 0, &[]).unwrap();
            assert!((far.start() - near.start()).abs() < 1e-2 && far.end() == near.end(), "{x}: {far:?} {near:?}");
        }
        // the group collapsed, or moved away: the point can be taken
        let at = (300.0, 200.0);
        for n in b.nodes.iter_mut().filter(|n| [ga, gb].contains(&n.id)) {
            n.y += 1000.0;
        }
        assert_eq!(b.hit(at, 1.0), Hit::Bend { link: id, point: 2 });
        for n in b.nodes.iter_mut().filter(|n| [ga, gb].contains(&n.id)) {
            n.y -= 1000.0;
        }
        assert_eq!(b.hit(at, 1.0), Hit::Empty);
        b.collapse(0, "2");
        assert!(matches!(b.hit(at, 1.0), Hit::Bend { point: 2, .. }));
    }

    #[test]
    fn a_link_into_the_group_is_on_the_box_where_it_comes_in_last() {
        let (mut b, [ga, gb, c, d]) = board();
        b.shape = Shape::Square;
        b.nodes.iter_mut().find(|n| n.id == ga).unwrap().y = 300.0;
        b.nodes.iter_mut().find(|n| n.id == c).unwrap().y = 2000.0;
        let r = b.group_rect(0).unwrap();
        // d is on the right: over the box to its left, round and into a
        let id = b.connect((d, 0), (ga, 0)).unwrap();
        let pin = b.pin_pos(Pin { node: ga, side: Side::In, lane: 0 }).unwrap();
        b.links[0].points = vec![(2400.0, 200.0), (r.x - 60.0, 200.0), (r.x - 60.0, pin.1)];
        assert_eq!(b.hit((400.0, 200.0), 1.0), Hit::Empty);
        assert_eq!(b.hit((pin.0 - 16.0, pin.1), 1.0), Hit::Link(id));
        // between two blocks of the group: its own, wherever it goes
        b.links.clear();
        let id = b.connect((gb, 0), (ga, 0)).unwrap();
        assert!(!b.line(&b.links[0]).unwrap().inside(&r).is_empty());
        b.links[0].points = vec![(r.x + r.w + 60.0, 200.0), (r.x - 60.0, 200.0)];
        assert_eq!((behind(&b, 0, &[]), b.hit((400.0, 200.0), 1.0)), (None, Hit::Link(id)));
    }
}
