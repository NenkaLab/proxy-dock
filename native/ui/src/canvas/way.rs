//! The way one connection takes over the board, lit while the rest fades (asked for from a log line). The core
//! names it by the numbers of its links (`Link::wire`).

use std::collections::BTreeSet;

use super::board::{Board, Link};

/// how much of itself a link or a block off the way loses
const LINK_FADE: f32 = 0.75;
const NODE_FADE: f32 = 0.55;

pub struct Lit {
    wires: BTreeSet<usize>,
    /// the blocks it goes through
    nodes: BTreeSet<u32>,
    /// how far it is lit (0 … 1), and whether it goes out again
    amount: f32,
    leaving: bool,
}

impl Lit {
    /// None: none of it is on the board.
    pub fn new(wires: BTreeSet<usize>, board: &Board) -> Option<Self> {
        let mut way = Self { wires, nodes: BTreeSet::new(), amount: 0.0, leaving: false };
        way.follow(board);
        (!way.nodes.is_empty()).then_some(way)
    }

    /// Finds its blocks (again, on a board that came anew); a collapsed group stands in for what is inside it.
    pub fn follow(&mut self, board: &Board) {
        let ends = board.links.iter().filter(|l| self.has(l)).flat_map(|l| [l.from.0, l.to.0]);
        let inside = board.groups.iter().filter(|g| g.hidden_wires.iter().any(|w| self.wires.contains(w)));
        self.nodes = ends.chain(inside.filter_map(|g| g.standin)).collect();
    }

    pub fn has(&self, l: &Link) -> bool {
        l.wire.is_some_and(|w| self.wires.contains(&w))
    }

    pub fn nodes(&self) -> &BTreeSet<u32> {
        &self.nodes
    }

    pub fn leave(&mut self) {
        self.leaving = true;
    }

    /// `dt` seconds on (`still`: at once). Whether it is moving, and whether it is over.
    pub fn step(&mut self, dt: f32, still: bool) -> (bool, bool) {
        let to = if self.leaving { 0.0 } else { 1.0 };
        self.amount += (to - self.amount) * (1.0 - (-dt * 14.0).exp());
        if still || (to - self.amount).abs() < 0.01 {
            self.amount = to;
        }
        (self.amount != to, self.leaving && self.amount == 0.0)
    }

    /// how lit it is, and how much of what is not on it is still seen
    pub fn amount(&self) -> f32 {
        self.amount
    }
    pub fn link_rest(&self) -> f32 {
        1.0 - LINK_FADE * self.amount
    }
    pub fn node_rest(&self) -> f32 {
        1.0 - NODE_FADE * self.amount
    }
}

/// How the board is wired: a way's numbers hold only while this is the same.
pub fn wiring(b: &Board) -> Vec<(Option<usize>, String, String)> {
    let key = |id: u32| b.node(id).map(|n| n.key.clone()).unwrap_or_default();
    b.links.iter().map(|l| (l.wire, key(l.from.0), key(l.to.0))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{board::Kind, groups::Group};

    /// card -> a -> out, and a second card -> out
    fn board() -> (Board, [u32; 4]) {
        let mut b = Board::default();
        let card = b.add(Kind::Inbound, "card", "", (0.0, 0.0), &[], &["o"]);
        let a = b.add(Kind::Pass, "a", "", (400.0, 0.0), &["1"], &["1"]);
        let out = b.add(Kind::Outbound, "out", "", (900.0, 0.0), &["i"], &[]);
        let other = b.add(Kind::Inbound, "other", "", (0.0, 400.0), &[], &["o"]);
        for (n, k) in b.nodes.iter_mut().zip(["card", "a", "out", "other"]) {
            n.key = k.into();
        }
        for (i, (f, t)) in [(card, a), (a, out), (other, out)].into_iter().enumerate() {
            let id = b.connect((f, 0), (t, 0)).unwrap();
            b.links.iter_mut().find(|l| l.id == id).unwrap().wire = Some(i);
        }
        (b, [card, a, out, other])
    }

    #[test]
    fn it_goes_through_its_links_blocks() {
        let (b, [card, a, out, _]) = board();
        let w = Lit::new([0, 1].into(), &b).unwrap();
        assert_eq!(*w.nodes(), [card, a, out].into());
        assert_eq!(b.links.iter().filter(|l| w.has(l)).count(), 2);
        assert!(Lit::new([7].into(), &b).is_none());
    }

    #[test]
    fn a_collapsed_group_stands_in_for_it() {
        let (mut b, [card, a, out, _]) = board();
        b.groups.push(Group::new("g", "G", None, vec![card, a, out], true));
        b.collapse(0, "");
        let w = Lit::new([0, 1].into(), &b).unwrap();
        assert_eq!(*w.nodes(), [b.groups[0].standin.unwrap()].into());
    }

    #[test]
    fn it_lights_up_and_goes_out() {
        let (b, _) = board();
        let mut w = Lit::new([0].into(), &b).unwrap();
        assert_eq!(w.step(0.016, false), (true, false));
        assert!(w.link_rest() < 1.0);
        for _ in 0..60 {
            w.step(0.016, false);
        }
        assert_eq!((w.amount(), w.step(0.016, false)), (1.0, (false, false)));
        w.leave();
        assert_eq!(w.step(0.016, true), (false, true));
    }
}
