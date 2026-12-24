//! What is over what on the canvas: loose blocks and open groups in one stack, lowest first. An open group is one
//! thing in it: its box covers what is under it, and its blocks stand on the box together. Pure, like the board.

use std::collections::{HashMap, HashSet};

use super::{
    board::{Board, Link, Node},
    geom::Rect,
};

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

    /// Whether link `l` is drawn on open group `g`'s box, and not behind it: one of its ends is in the group, or is a
    /// loose block lying on the box. `above`: the loose blocks over the group.
    pub fn link_on(&self, l: &Link, g: usize, rect: &Rect, above: &HashSet<u32>) -> bool {
        let members = &self.groups[g].members;
        [l.from.0, l.to.0].into_iter().any(|id| {
            members.contains(&id) || (above.contains(&id) && self.node(id).is_some_and(|n| n.rect().intersects(rect)))
        })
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
        board::{Button, Hit, Kind, Mods},
        geom::View,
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
        let r = b.group_rect(0).unwrap();
        let on = |b: &Board, i: usize, above: &[u32]| b.link_on(&b.links[i], 0, &r, &above.iter().copied().collect());
        assert!(on(&b, 0, &[]));
        assert!(on(&b, 1, &[c, d]) && !on(&b, 1, &[d]));
        let stack = b.stack();
        assert_eq!(loose_above(&stack, 0), [c, d].into());
    }
}
