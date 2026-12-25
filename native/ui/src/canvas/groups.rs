//! Canvas groups: a box around blocks, with a header to move them by (the core's graph "groups": display only,
//! the wiring does not change). A collapsed group shows as one block standing in for its blocks, with a lane for
//! each link crossing its edge. Pure, like the board.

use super::{
    bends::Bent,
    board::{Board, Edit, End, Kind, Node, Side, Tone},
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
    /// collapsed: the links inside that bend somewhere, as they were
    pub hidden_lines: Vec<Bent>,
    /// collapsed: its blocks, which are not among the board's
    pub inside: Vec<Node>,
    /// collapsed: the block and lane behind each of its lanes, inputs and outputs (None: a block made here)
    pub lanes: [Vec<Option<End>>; 2],
    /// collapsed: the core's numbers of the links inside
    pub hidden_wires: Vec<usize>,
    /// its ports in the order its settings give them, inputs and outputs
    pub ports: [Vec<u32>; 2],
    /// the prefab it is a copy of
    pub prefab: Option<PrefabTag>,
}

/// A group's prefab: the core's id and name of it, and how the copy stands to it.
#[derive(Clone, Debug, PartialEq)]
pub struct PrefabTag {
    pub id: String,
    pub name: String,
    pub state: PrefabState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefabState {
    Same,
    /// changed here
    Changed,
    /// the prefab has a newer version
    Behind,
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
            hidden_lines: Vec::new(),
            inside: Vec::new(),
            lanes: Default::default(),
            hidden_wires: Vec::new(),
            ports: Default::default(),
            prefab: None,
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
    /// a port on that side, at that place (`Board::port_spot`)
    AddPort {
        side: Side,
        at: P,
    },
}

/// how far the blocks move right when the first input port takes their place (a port's width and a gap)
pub const PORT_SHIFT: f32 = 220.0;
/// the gap under a port before the next one on its side
pub const PORT_GAP: f32 = 12.0;

impl Board {
    /// Where a new port on `side` goes in group `i`: under the ports already on
    /// that side; the first input port takes the blocks' place on the left and they move right (returned with
    /// their new places); the first output port goes right of the blocks.
    pub fn port_spot(&self, i: usize, side: Side) -> Option<(P, Vec<(u32, P)>)> {
        let g = self.groups.get(i)?;
        let r = self.group_rect(i)?;
        let nodes: Vec<&Node> = g.members.iter().filter_map(|&id| self.node(id)).collect();
        let last = nodes
            .iter()
            .filter(|n| n.port == Some(side))
            .max_by(|a, b| (a.y + a.rect().h).total_cmp(&(b.y + b.rect().h)));
        Some(match (last, side) {
            (Some(n), _) => ((n.x, n.y + n.rect().h + PORT_GAP), vec![]),
            (None, Side::In) => {
                let moved =
                    nodes.iter().filter(|n| n.port.is_none()).map(|n| (n.id, (n.x + PORT_SHIFT, n.y))).collect();
                ((r.x + PAD, r.y + HEAD + PAD), moved)
            }
            (None, Side::Out) => ((r.x + r.w - PAD + 40.0, r.y + HEAD + PAD), vec![]),
        })
    }

    /// Adds a port on `side` to group `i` (the blocks moved first, if they make room): edits for the core.
    pub fn add_port(&mut self, i: usize, side: Side) -> bool {
        let Some((at, moved)) = self.port_spot(i, side) else { return false };
        let key = self.groups[i].key.clone();
        let moves: Vec<(String, f32, f32)> = moved
            .iter()
            .filter_map(|&(id, (x, y))| {
                let n = self.nodes.iter_mut().find(|n| n.id == id)?;
                (n.x, n.y) = (x, y);
                (!n.key.is_empty()).then(|| (n.key.clone(), x, y))
            })
            .collect();
        if !moves.is_empty() {
            let there = |id| moved.iter().any(|m| m.0 == id);
            self.shift_bends(PORT_SHIFT, 0.0, there);
            let lines = self.bent(there);
            self.edits.push(Edit::Move(moves, lines));
        }
        self.edits.push(Edit::Group { group: key, op: GroupOp::AddPort { side, at } });
        true
    }

    /// Group `i`'s box while it is open: around its blocks, the header on top. While Alt lifts blocks off it: as it
    /// was before.
    pub fn group_rect(&self, i: usize) -> Option<Rect> {
        match &self.homes {
            Some(homes) if self.alt && self.selected_group.is_none() => *homes.get(i)?,
            _ => self.box_of(i),
        }
    }

    pub(super) fn boxes(&self) -> Vec<Option<Rect>> {
        (0..self.groups.len()).map(|i| self.box_of(i)).collect()
    }

    fn box_of(&self, i: usize) -> Option<Rect> {
        let g = self.groups.get(i).filter(|g| !g.collapsed)?;
        let r = g.members.iter().filter_map(|&id| self.node(id)).map(Node::rect).reduce(|a, b| a.union(&b))?;
        Some(Rect::new(r.x - PAD, r.y - PAD - HEAD, r.w + 2.0 * PAD, r.h + 2.0 * PAD + HEAD))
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

    /// Whether Alt is held now; true when that changes what is seen.
    pub fn hold_alt(&mut self, alt: bool) -> bool {
        std::mem::replace(&mut self.alt, alt) != alt && self.homes.is_some()
    }

    /// The blocks being moved whose group changes if they are dropped here with Alt, each with the group whose box
    /// its middle is in (None: none's). (Not when a whole group is moved by its header; a port stays its group's.)
    fn regroups(&self) -> Vec<(u32, Option<usize>)> {
        let Some(homes) = self.homes.as_ref().filter(|_| self.selected_group.is_none()) else { return vec![] };
        // (the topmost box is the one seen there)
        let open: Vec<usize> = self.stack().iter().rev().filter_map(|l| l.group).collect();
        let picked = self.selected.iter().filter_map(|&id| self.node(id));
        let to = |n: &Node| {
            let r = n.rect();
            let middle = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            open.iter().copied().find(|&g| homes.get(g).copied().flatten().is_some_and(|r| r.contains(middle)))
        };
        picked
            .filter(|n| n.port.is_none() && self.key(n.id).is_some())
            .map(|n| (n.id, to(n)))
            .filter(|&(id, to)| to != self.group_of(id))
            .collect()
    }

    /// What Alt does, or would do, to the blocks being moved: into that group, or (None) out of theirs.
    pub fn regrouping(&self) -> Option<(bool, Option<usize>)> {
        let all = self.regroups();
        let into = all.iter().find_map(|r| r.1);
        (!all.is_empty()).then_some((self.alt, into))
    }

    /// Whether blocks go into group `i` if they are dropped now.
    pub fn takes_drop(&self, i: usize) -> bool {
        self.alt && self.regroups().iter().any(|r| r.1 == Some(i))
    }

    /// The blocks just moved, dropped with Alt: into the group whose box they are on, or out of theirs.
    pub(super) fn regroup(&mut self) {
        let mut out = vec![];
        for (id, to) in self.regroups() {
            let Some(key) = self.key(id) else { continue };
            for g in &mut self.groups {
                g.members.retain(|&m| m != id);
            }
            match to {
                Some(to) => {
                    self.groups[to].members.push(id);
                    self.edits.push(Edit::GroupAdd { group: self.groups[to].key.clone(), key });
                }
                None => out.push(key),
            }
        }
        if !out.is_empty() {
            self.edits.push(Edit::GroupRemove(out));
        }
    }

    /// The selected blocks that are in an open group and can leave it (not its ports).
    fn leaving(&self) -> impl Iterator<Item = u32> {
        let picked = self.selected.iter().filter_map(|&id| self.node(id));
        picked.filter(|n| n.port.is_none() && self.key(n.id).is_some() && self.group_of(n.id).is_some()).map(|n| n.id)
    }

    pub fn can_leave_group(&self) -> bool {
        self.leaving().next().is_some()
    }

    /// Takes the selected blocks out of their groups, where they are.
    pub fn leave_group(&mut self) -> bool {
        let ids: Vec<u32> = self.leaving().collect();
        let keys: Vec<String> = ids.iter().filter_map(|&id| self.key(id)).collect();
        if keys.is_empty() {
            return false;
        }
        for g in &mut self.groups {
            g.members.retain(|m| !ids.contains(m));
        }
        self.edits.push(Edit::GroupRemove(keys));
        true
    }

    /// The block that shows for `key`: itself, or the collapsed group's it is in.
    pub fn shown_as(&self, key: &str) -> Option<&Node> {
        let folded = || self.groups.iter().find(|g| g.hidden.iter().any(|h| h.0 == key))?.standin;
        self.nodes.iter().find(|n| n.key == key).or_else(|| self.node(folded()?))
    }

    /// The selected blocks' keys in the settings; a collapsed group's block means those in it.
    pub fn selected_keys(&self) -> Vec<String> {
        let keys = |&id: &u32| match self.groups.iter().find(|g| g.standin == Some(id)) {
            Some(g) => g.hidden.iter().map(|h| h.0.clone()).collect(),
            None => self.key(id).into_iter().collect::<Vec<_>>(),
        };
        self.selected.iter().flat_map(keys).collect()
    }

    /// The collapsed groups' blocks that were moved: their hidden blocks moved by as much (key, x, y), and the links
    /// between those.
    pub(super) fn standins_moved(&mut self) -> (Vec<(String, f32, f32)>, Vec<Bent>) {
        let (mut at, mut lines) = (Vec::new(), Vec::new());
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
            for l in &mut g.hidden_lines {
                l.2.iter_mut().for_each(|p| *p = (p.0 + dx, p.1 + dy));
                lines.push(l.clone());
            }
        }
        (at, lines)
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
        // (its ports first, in their order, one that is not wired too)
        let [mut ins, mut outs] = g.ports.clone().map(|p| p.into_iter().map(|id| (id, 0)).collect::<Vec<_>>());
        for l in &self.links {
            match (inside(l.from.0), inside(l.to.0)) {
                (true, false) if !outs.contains(&l.from) => outs.push(l.from),
                (false, true) if !ins.contains(&l.to) => ins.push(l.to),
                _ => {}
            }
        }
        let lanes = [&ins, &outs].map(|l| l.iter().map(|&(id, lane)| Some((self.key(id)?, lane))).collect());
        let in_names: Vec<String> = ins.iter().map(|e| title(self, e.0)).collect();
        let out_names: Vec<String> = outs.iter().map(|e| title(self, e.0)).collect();
        let hidden: Vec<(String, f32, f32)> = members
            .iter()
            .filter_map(|&id| self.node(id))
            .filter(|n| !n.key.is_empty())
            .map(|n| (n.key.clone(), n.x, n.y))
            .collect();
        let hidden_lines = self.bent(inside);
        let in_refs: Vec<&str> = in_names.iter().map(String::as_str).collect();
        let out_refs: Vec<&str> = out_names.iter().map(String::as_str).collect();
        let s = self.add(Kind::Group, &name, "", (r.x, r.y), &in_refs, &out_refs);
        let node = self.nodes.last_mut().expect("just added");
        node.key = key;
        node.lines = vec![(blocks.to_string(), Tone::Muted)];
        node.fill = color;
        node.fan_out = true;
        node.status = super::board::Status::Unknown;
        let within = |l: &super::board::Link| inside(l.from.0) && inside(l.to.0);
        let hidden_wires = self.links.iter().filter(|l| within(l)).filter_map(|l| l.wire).collect();
        self.links.retain(|l| !within(l));
        for l in &mut self.links {
            if let Some(k) = outs.iter().position(|e| *e == l.from) {
                l.from = (s, k);
            }
            if let Some(k) = ins.iter().position(|e| *e == l.to) {
                l.to = (s, k);
            }
        }
        let (within, rest) = std::mem::take(&mut self.nodes).into_iter().partition(|n| inside(n.id));
        self.nodes = rest;
        self.selected.retain(|id| !inside(*id));
        let g = &mut self.groups[i];
        g.standin = Some(s);
        g.standin_at = (r.x, r.y);
        g.hidden = hidden;
        g.hidden_lines = hidden_lines;
        g.inside = within;
        g.lanes = lanes;
        g.hidden_wires = hidden_wires;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{
        board::{Button, LANE, Mods, PORT_PAD, PORT_W},
        geom::View,
    };

    const V: View = View { pan: (0.0, 0.0), zoom: 1.0 };
    const NO: Mods = Mods { shift: false, ctrl: false, alt: false };
    const ALT: Mods = Mods { alt: true, ..NO };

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
        assert!(matches!(&edits[0], Edit::Move(at, _) if at.len() == 2));
        // the box's body is not the header: a selection box starts there
        assert_eq!(b.hit((r.x + 5.0, r.y + HEAD + 5.0), 1.0), crate::canvas::board::Hit::Empty);
    }

    /// block `id` dragged by its top left corner so that its middle is at `to`
    fn carry(b: &mut Board, id: u32, to: P, view: &mut View) -> P {
        let r = b.node(id).unwrap().rect();
        let from = (r.x + 10.0, r.y + 10.0);
        let to = (to.0 - r.w / 2.0 + 10.0, to.1 - r.h / 2.0 + 10.0);
        b.press(from, view, Button::Left, NO);
        b.drag(to, view);
        to
    }

    #[test]
    fn a_block_dropped_in_a_box_with_alt_joins_the_group() {
        let (mut b, [card, ..]) = grouped();
        let r = b.group_rect(0).unwrap();
        let middle = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        // without Alt it is only moved
        let at = carry(&mut b, card, middle, &mut V.clone());
        assert_eq!((b.regrouping(), b.takes_drop(0)), (Some((false, Some(0))), false));
        b.release(at, &V, NO);
        assert!(matches!(&b.take_edits()[..], [Edit::Move(..)]));
        assert!(!b.groups[0].members.contains(&card) && b.regrouping().is_none());
        // with it (pressed on the way): into the group
        let at = carry(&mut b, card, middle, &mut V.clone());
        assert!(b.hold_alt(true) && b.takes_drop(0) && !b.hold_alt(true));
        b.release(at, &V, ALT);
        let edits = b.take_edits();
        assert!(edits.contains(&Edit::GroupAdd { group: "g".into(), key: "card".into() }), "{edits:?}");
        assert!(b.groups[0].members.contains(&card));
    }

    #[test]
    fn a_block_dragged_out_of_its_box_with_alt_leaves_the_group() {
        let away = (3000.0, 3000.0);
        // without Alt the box goes along
        let (mut b, [_, a, ..]) = grouped();
        let home = b.group_rect(0).unwrap();
        let at = carry(&mut b, a, away, &mut V.clone());
        assert!(b.group_rect(0).unwrap().contains(away));
        assert_eq!(b.regrouping(), Some((false, None)));
        // with it the box stays as it was, and the block is out when it is dropped
        b.hold_alt(true);
        assert_eq!((b.group_rect(0), b.regrouping()), (Some(home), Some((true, None))));
        b.release(at, &V, ALT);
        assert!(matches!(&b.take_edits()[..], [Edit::Move(..), Edit::GroupRemove(k)] if k == &["a"]));
        assert!(!b.groups[0].members.contains(&a));
        assert!(!b.group_rect(0).unwrap().contains(away));
        // dropped in the box it came from, or Alt let go before: still in it
        let (mut b, [_, a, bb, _]) = grouped();
        let at = carry(&mut b, a, (home.x + home.w / 2.0, home.y + home.h / 2.0), &mut V.clone());
        assert!(b.regrouping().is_none());
        b.release(at, &V, ALT);
        let at = carry(&mut b, bb, away, &mut V.clone());
        b.hold_alt(true);
        b.release(at, &V, NO);
        assert_eq!(b.groups[0].members, [a, bb]);
        assert!(b.take_edits().iter().all(|e| matches!(e, Edit::Move(..))));
        // Esc: back where it was
        let was = b.node(a).unwrap().rect();
        carry(&mut b, a, (0.0, 0.0), &mut V.clone());
        b.cancel();
        assert_eq!((b.node(a).unwrap().rect(), b.regrouping()), (was, None));
        assert!(b.take_edits().is_empty());
    }

    #[test]
    fn a_port_and_a_whole_group_do_not_change_groups() {
        let away = (3000.0, 3000.0);
        let (mut b, [card, a, bb, _]) = grouped();
        b.nodes.iter_mut().find(|n| n.id == a).unwrap().port = Some(Side::In);
        let at = carry(&mut b, a, away, &mut V.clone());
        b.hold_alt(true);
        assert!(b.regrouping().is_none());
        b.release(at, &V, ALT);
        assert_eq!(b.groups[0].members, [a, bb]);
        // from the menu: the blocks chosen that are in a group, but not its port
        b.take_edits();
        b.selected = [card, a].into();
        assert!(!b.can_leave_group() && !b.leave_group());
        b.selected = [card, a, bb].into();
        assert!(b.can_leave_group() && b.leave_group());
        assert_eq!(b.take_edits(), [Edit::GroupRemove(vec!["b".into()])]);
        // by its header: all of it moves
        let (mut b, [_, a, bb, _]) = grouped();
        let r = b.group_rect(0).unwrap();
        b.press((r.x + 30.0, r.y + 10.0), &V, Button::Left, ALT);
        b.hold_alt(true);
        b.drag(away, &mut V.clone());
        assert!(b.regrouping().is_none() && b.group_rect(0).unwrap().contains(away));
        b.release(away, &V, ALT);
        assert_eq!(b.groups[0].members, [a, bb]);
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
        assert_eq!(
            b.take_edits(),
            vec![Edit::Move(vec![("a".into(), 410.0, 0.0), ("b".into(), 410.0, 300.0)], vec![])]
        );
        b.selected = [s].into();
        b.delete_selected();
        assert_eq!(b.take_edits(), vec![Edit::Group { group: "g".into(), op: GroupOp::Delete }]);
    }

    #[test]
    fn links_at_a_collapsed_groups_edge_are_those_of_its_blocks() {
        let folded = || {
            let (mut b, [card, .., out]) = grouped();
            b.groups[0].collapsed = true;
            b.collapse(0, "");
            let s = b.groups[0].standin.unwrap();
            (b, card, s, out)
        };
        let end = |k: &str| (k.to_string(), 0);
        let at = |b: &Board, node: u32, side: Side| b.node(node).unwrap().pin(side, 0);
        let drag = |b: &mut Board, from: P, to: P| {
            b.press(from, &V, Button::Left, NO);
            b.drag(to, &mut V.clone());
            b.release(to, &V, NO);
        };
        let away = (3000.0, 3000.0);
        // picked up at its input and dropped on nothing: cut; drawn again: linked
        let (mut b, card, s, out) = folded();
        let input = at(&b, s, Side::In);
        drag(&mut b, input, away);
        assert_eq!(b.take_edits(), [Edit::Disconnect { from: end("card"), to: end("a") }]);
        let output = at(&b, card, Side::Out);
        drag(&mut b, output, input);
        assert_eq!(b.take_edits(), [Edit::Connect { from: end("card"), to: end("a"), shape: None }]);
        // selected and deleted, or all of the group's cut
        b.selected_links = b.links.iter().filter(|l| l.to.0 == out).map(|l| l.id).collect();
        b.delete_selected();
        assert_eq!(b.take_edits(), [Edit::Delete { keys: vec![], links: vec![(end("b"), end("out"))] }]);
        let (mut b, _, s, _) = folded();
        b.selected = [s].into();
        assert!(b.disconnect_selected());
        assert_eq!(b.take_edits().len(), 2);
    }

    #[test]
    fn what_is_done_to_a_collapsed_groups_block_is_done_to_its_blocks() {
        let (mut b, [card, ..]) = grouped();
        b.groups[0].collapsed = true;
        b.collapse(0, "");
        let s = b.groups[0].standin.unwrap();
        assert_eq!(b.shown_as("a").map(|n| n.id), Some(s));
        assert_eq!(b.shown_as("card").map(|n| n.id), Some(card));
        assert!(b.shown_as("gone").is_none());
        b.selected = [card, s].into();
        assert_eq!(b.selected_keys(), ["card", "a", "b"]);
        // (coloured: the group keeps its own colour)
        b.fill_selected(Some(0x112233));
        assert_eq!(b.take_edits(), [Edit::Fill { keys: vec!["card".into()], color: Some(0x112233) }]);
        // copied: only what is on the board is copied here, the rest comes from the core
        let n = b.nodes.len();
        b.selected = [s].into();
        assert!(b.duplicate_selected());
        assert_eq!(b.take_edits(), [Edit::Duplicate(vec!["a".into(), "b".into()])]);
        assert_eq!(b.nodes.len(), n);
    }

    #[test]
    fn a_collapsed_groups_ports_are_in_the_order_its_settings_give() {
        for turned in [false, true] {
            let (mut b, [card, a, ..]) = grouped();
            let p = b.add(Kind::Pass, "P", "", (300.0, 0.0), &["1"], &["1"]);
            let q = b.add(Kind::Pass, "Q", "", (300.0, 60.0), &["1"], &["1"]);
            b.groups[0].members.extend([p, q]);
            b.groups[0].ports[0] = if turned { vec![q, p] } else { vec![p, q] };
            b.connect((card, 0), (p, 0));
            b.connect((p, 0), (a, 0));
            b.collapse(0, "2 blocks");
            let n = b.node(b.groups[0].standin.unwrap()).unwrap();
            assert_eq!(n.ins, if turned { ["Q", "P"] } else { ["P", "Q"] }, "one that is not wired too");
            let lane = usize::from(turned);
            assert!(b.links.iter().any(|l| l.from == (card, 0) && l.to == (n.id, lane)));
        }
    }

    #[test]
    fn the_first_input_port_takes_the_blocks_place_and_the_next_goes_under_it() {
        let (mut b, [_, a, bb, _]) = grouped();
        let r = b.group_rect(0).unwrap();
        assert!(b.add_port(0, Side::In));
        // (the blocks move right, the port goes where they began)
        assert_eq!(b.node(a).map(|n| n.x), Some(400.0 + PORT_SHIFT));
        let edits = b.take_edits();
        assert_eq!(edits[0], Edit::Move(vec![("a".into(), 620.0, 0.0), ("b".into(), 620.0, 300.0)], vec![]));
        assert_eq!(
            edits[1],
            Edit::Group {
                group: "g".into(),
                op: GroupOp::AddPort { side: Side::In, at: (r.x + PAD, r.y + HEAD + PAD) }
            }
        );
        // the core sends the port back: a chip on the box's left; the next one goes under it
        let p = b.add(Kind::Pass, "Input 1", "", (r.x + PAD, r.y + HEAD + PAD), &["out"], &["out"]);
        b.nodes.iter_mut().find(|n| n.id == p).unwrap().port = Some(Side::In);
        b.groups[0].members.push(p);
        let n = b.node(p).unwrap();
        assert_eq!((n.rect().w, n.rect().h), (PORT_W, PORT_PAD * 2.0 + LANE));
        let (at, moved) = b.port_spot(0, Side::In).unwrap();
        assert_eq!((at, moved.len()), ((n.x, n.y + n.rect().h + PORT_GAP), 0));
        let _ = bb;
    }

    #[test]
    fn the_first_output_port_goes_right_of_the_blocks() {
        let (b, _) = grouped();
        let r = b.group_rect(0).unwrap();
        let (at, moved) = b.port_spot(0, Side::Out).unwrap();
        assert_eq!(at, (r.x + r.w - PAD + 40.0, r.y + HEAD + PAD));
        assert!(moved.is_empty());
    }
}
