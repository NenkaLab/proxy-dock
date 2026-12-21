//! Canvas groups: a box around blocks, with a header to move them by (the core's graph "groups": display only,
//! the wiring does not change). A collapsed group shows as one block standing in for its blocks, with a lane for
//! each link crossing its edge. Pure, like the board.

use super::{
    board::{Board, Edit, Kind, Node, Tone},
    geom::{P, Rect},
};

/// the key of a collapsed group's block: this and the group's id (the core's key for a group, as in "rename")
pub const STANDIN: &str = "group:";
/// the space around a group's blocks, and its header over them
pub const PAD: f32 = 20.0;
pub const HEAD: f32 = 40.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// the core's id
    pub key: String,
    pub name: String,
    /// 0xRRGGBB (None: the theme's)
    pub color: Option<u32>,
    /// its blocks on the board (its ports too) while it is open
    pub members: Vec<u32>,
    pub collapsed: bool,
    /// collapsed: the block standing in for it, where it was put, and its blocks as they were (key, x, y)
    pub standin: Option<u32>,
    pub standin_at: P,
    pub hidden: Vec<(String, f32, f32)>,
}

impl Group {
    pub fn new(key: &str, name: &str, color: Option<u32>, members: Vec<u32>, collapsed: bool) -> Self {
        Self {
            key: key.into(),
            name: name.into(),
            color,
            members,
            collapsed,
            standin: None,
            standin_at: (0.0, 0.0),
            hidden: Vec::new(),
        }
    }
}

/// What can be done to a group (its menu).
#[derive(Clone, Debug, PartialEq)]
pub enum GroupOp {
    /// the box goes, its blocks stay
    Ungroup,
    /// the box goes with its blocks
    Delete,
    Color(Option<u32>),
    Collapse(bool),
    Rename(String),
}

impl Board {
    /// Group `i`'s box while it is open: around its blocks, the header on top.
    pub fn group_rect(&self, i: usize) -> Option<Rect> {
        let g = self.groups.get(i).filter(|g| !g.collapsed)?;
        let r = g.members.iter().filter_map(|&id| self.node(id)).map(Node::rect).reduce(|a, b| a.union(&b))?;
        Some(Rect::new(r.x - PAD, r.y - PAD - HEAD, r.w + 2.0 * PAD, r.h + 2.0 * PAD + HEAD))
    }

    /// the group whose header is at `w` (world), the last drawn first
    pub fn group_header_at(&self, w: P) -> Option<usize> {
        (0..self.groups.len())
            .rev()
            .find(|&i| self.group_rect(i).is_some_and(|r| Rect::new(r.x, r.y, r.w, HEAD).contains(w)))
    }

    /// the group block `node` is in (or stands in for)
    pub fn group_of(&self, node: u32) -> Option<usize> {
        self.groups.iter().position(|g| g.members.contains(&node) || g.standin == Some(node))
    }

    /// Selects group `i`'s blocks (`add`: as well as what is selected).
    pub fn select_group(&mut self, i: usize, add: bool) {
        let Some(g) = self.groups.get(i) else { return };
        let members = g.members.clone();
        if !add {
            self.selected.clear();
        }
        self.selected.extend(members);
        self.selected_links.clear();
        self.selected_group = Some(i);
        self.raise_selected();
    }

    /// Puts the selected blocks in a new group (two or more of the settings' own; the core makes it).
    pub fn group_selected(&mut self) -> bool {
        let keys: Vec<String> = self.selected.iter().filter_map(|&id| self.key(id)).collect();
        if keys.len() < 2 {
            return false;
        }
        self.edits.push(Edit::MakeGroup(keys));
        true
    }

    /// Does `op` to group `i` (the core does it and sends the canvas back).
    pub fn group_op(&mut self, i: usize, op: GroupOp) -> bool {
        let Some(g) = self.groups.get(i) else { return false };
        self.edits.push(Edit::Group { group: g.key.clone(), op });
        true
    }

    /// The blocks just moved, each dropped with its middle in another group's box: into that group. (Not when a
    /// whole group was moved by its header.)
    pub(super) fn dropped_on_group(&mut self) {
        if self.selected_group.is_some() {
            return;
        }
        let moved: Vec<u32> = self.selected.iter().copied().collect();
        for id in moved {
            let (Some(key), Some(r)) = (self.key(id), self.node(id).map(Node::rect)) else { continue };
            let middle = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            let own = self.group_of(id);
            let Some(to) = (0..self.groups.len())
                .rev()
                .filter(|&i| Some(i) != own)
                .find(|&i| self.group_rect(i).is_some_and(|r| r.contains(middle)))
            else {
                continue;
            };
            if let Some(o) = own {
                self.groups[o].members.retain(|&m| m != id);
            }
            self.groups[to].members.push(id);
            self.edits.push(Edit::GroupAdd { group: self.groups[to].key.clone(), key });
        }
    }

    /// The collapsed groups' blocks that were moved: their hidden blocks moved by as much (key, x, y).
    pub(super) fn standins_moved(&mut self) -> Vec<(String, f32, f32)> {
        let mut at = Vec::new();
        for gi in 0..self.groups.len() {
            let Some(s) = self.groups[gi].standin.filter(|s| self.selected.contains(s)) else { continue };
            let Some((x, y)) = self.node(s).map(|n| (n.x, n.y)) else { continue };
            let g = &mut self.groups[gi];
            let (dx, dy) = (x - g.standin_at.0, y - g.standin_at.1);
            if dx == 0.0 && dy == 0.0 {
                continue;
            }
            g.standin_at = (x, y);
            for h in &mut g.hidden {
                h.1 += dx;
                h.2 += dy;
                at.push(h.clone());
            }
        }
        at
    }

    /// Group `i` (collapsed) shown as one block where its blocks were: its blocks hidden, a lane for each link
    /// crossing its edge (named after the block inside), the links inside gone. `blocks`: its info line.
    pub fn collapse(&mut self, i: usize, blocks: &str) {
        let Some(g) = self.groups.get(i) else { return };
        let members = g.members.clone();
        let (name, color, key) = (g.name.clone(), g.color, format!("{STANDIN}{}", g.key));
        let Some(r) = members.iter().filter_map(|&id| self.node(id)).map(Node::rect).reduce(|a, b| a.union(&b)) else {
            return;
        };
        let inside = |id: u32| members.contains(&id);
        let title = |b: &Board, id: u32| b.node(id).map(|n| n.title.clone()).unwrap_or_default();
        // its lanes: the block lanes inside that links cross the edge to / from
        let mut ins: Vec<(u32, usize)> = vec![];
        let mut outs: Vec<(u32, usize)> = vec![];
        for l in &self.links {
            match (inside(l.from.0), inside(l.to.0)) {
                (true, false) if !outs.contains(&l.from) => outs.push(l.from),
                (false, true) if !ins.contains(&l.to) => ins.push(l.to),
                _ => {}
            }
        }
        let in_names: Vec<String> = ins.iter().map(|e| title(self, e.0)).collect();
        let out_names: Vec<String> = outs.iter().map(|e| title(self, e.0)).collect();
        let hidden: Vec<(String, f32, f32)> = members
            .iter()
            .filter_map(|&id| self.node(id))
            .filter(|n| !n.key.is_empty())
            .map(|n| (n.key.clone(), n.x, n.y))
            .collect();
        let in_refs: Vec<&str> = in_names.iter().map(String::as_str).collect();
        let out_refs: Vec<&str> = out_names.iter().map(String::as_str).collect();
        let s = self.add(Kind::Group, &name, "", (r.x, r.y), &in_refs, &out_refs);
        let node = self.nodes.last_mut().expect("just added");
        node.key = key;
        node.lines = vec![(blocks.to_string(), Tone::Muted)];
        node.fill = color;
        node.fan_out = true;
        self.links.retain(|l| !(inside(l.from.0) && inside(l.to.0)));
        for l in &mut self.links {
            if let Some(k) = outs.iter().position(|e| *e == l.from) {
                l.from = (s, k);
            }
            if let Some(k) = ins.iter().position(|e| *e == l.to) {
                l.to = (s, k);
            }
        }
        self.nodes.retain(|n| !inside(n.id));
        self.selected.retain(|id| !inside(*id));
        let g = &mut self.groups[i];
        g.standin = Some(s);
        g.standin_at = (r.x, r.y);
        g.hidden = hidden;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{
        board::{Button, Mods},
        geom::View,
    };

    const V: View = View { pan: (0.0, 0.0), zoom: 1.0 };
    const NO: Mods = Mods { shift: false, ctrl: false };

    /// card -> a, a -> b, b -> out; a and b in group "g"
    fn grouped() -> (Board, [u32; 4]) {
        let mut b = Board::default();
        let card = b.add(Kind::Inbound, "card", "", (0.0, 0.0), &[], &["o"]);
        let a = b.add(Kind::Pass, "A", "", (400.0, 0.0), &["1"], &["1"]);
        let bb = b.add(Kind::Pass, "B", "", (400.0, 300.0), &["1"], &["1"]);
        let out = b.add(Kind::Outbound, "out", "", (900.0, 0.0), &["i"], &[]);
        for (n, k) in b.nodes.iter_mut().zip(["card", "a", "b", "out"]) {
            n.key = k.into();
        }
        b.connect((card, 0), (a, 0));
        b.connect((a, 0), (bb, 0));
        b.connect((bb, 0), (out, 0));
        b.groups.push(Group::new("g", "G", None, vec![a, bb], false));
        (b, [card, a, bb, out])
    }

    #[test]
    fn the_box_is_around_its_blocks_and_its_header_moves_them() {
        let (mut b, [_, a, bb, _]) = grouped();
        let r = b.group_rect(0).unwrap();
        let (ra, rb) = (b.node(a).unwrap().rect(), b.node(bb).unwrap().rect());
        assert_eq!((r.x, r.y), (ra.x - PAD, ra.y - PAD - HEAD));
        assert_eq!(r.y + r.h, rb.y + rb.h + PAD);
        // the header pressed and dragged: both blocks move, no group change
        let head = (r.x + 30.0, r.y + 10.0);
        assert_eq!(b.hit(head, 1.0), crate::canvas::board::Hit::Group(0));
        b.press(head, &V, Button::Left, NO);
        b.drag((head.0 + 50.0, head.1 + 10.0), &mut V.clone());
        b.release((head.0 + 50.0, head.1 + 10.0), &V, NO);
        assert_eq!((b.node(a).unwrap().x, b.node(bb).unwrap().y), (450.0, 310.0));
        let edits = b.take_edits();
        assert_eq!(edits.len(), 1);
        assert!(matches!(&edits[0], Edit::Move(at) if at.len() == 2));
        // the box's body is not the header: a selection box starts there
        assert_eq!(b.hit((r.x + 5.0, r.y + HEAD + 5.0), 1.0), crate::canvas::board::Hit::Empty);
    }

    #[test]
    fn a_block_dropped_in_a_box_joins_the_group() {
        let (mut b, [card, ..]) = grouped();
        let r = b.group_rect(0).unwrap();
        let c = b.node(card).unwrap().rect();
        let from = (c.x + 10.0, c.y + 10.0);
        let to = (r.x + r.w / 2.0 - c.w / 2.0 + 10.0, r.y + r.h / 2.0 - c.h / 2.0 + 10.0);
        b.press(from, &V, Button::Left, NO);
        b.drag(to, &mut V.clone());
        b.release(to, &V, NO);
        let edits = b.take_edits();
        assert!(edits.contains(&Edit::GroupAdd { group: "g".into(), key: "card".into() }), "{edits:?}");
        assert!(b.groups[0].members.contains(&card));
    }

    #[test]
    fn grouping_and_the_groups_menu_are_passed_on() {
        let (mut b, [card, _, _, out]) = grouped();
        b.selected = [card].into();
        assert!(!b.group_selected(), "one block: no group");
        b.selected = [card, out].into();
        assert!(b.group_selected());
        assert!(b.group_op(0, GroupOp::Collapse(true)));
        assert_eq!(
            b.take_edits(),
            vec![
                Edit::MakeGroup(vec!["card".into(), "out".into()]),
                Edit::Group { group: "g".into(), op: GroupOp::Collapse(true) }
            ]
        );
    }

    #[test]
    fn a_collapsed_group_is_one_block_with_the_links_that_cross_its_edge() {
        let (mut b, [card, a, bb, out]) = grouped();
        b.groups[0].collapsed = true;
        b.collapse(0, "2 blocks");
        let s = b.groups[0].standin.unwrap();
        assert!(b.node(a).is_none() && b.node(bb).is_none());
        let n = b.node(s).unwrap();
        assert_eq!((n.ins.clone(), n.outs.clone()), (vec!["A".to_string()], vec!["B".to_string()]));
        assert_eq!(n.key, "group:g");
        assert_eq!(b.links.len(), 2, "the link inside is gone");
        assert!(b.links.iter().any(|l| l.from == (card, 0) && l.to == (s, 0)));
        assert!(b.links.iter().any(|l| l.from == (s, 0) && l.to == (out, 0)));
        assert_eq!(b.group_of(s), Some(0));
        // moved: its blocks move by as much; deleted: the group goes
        b.selected = [s].into();
        b.nudge(10.0, 0.0);
        assert_eq!(b.take_edits(), vec![Edit::Move(vec![("a".into(), 410.0, 0.0), ("b".into(), 410.0, 300.0)])]);
        b.selected = [s].into();
        b.delete_selected();
        assert_eq!(b.take_edits(), vec![Edit::Group { group: "g".into(), op: GroupOp::Delete }]);
    }
}
