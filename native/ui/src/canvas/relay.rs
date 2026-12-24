//! A pass-through's own controls on the board: the header's fold button (a box with its wiring edited inside /
//! a small block that only shows it) and its lanes' names, renamed by double-clicking them (as the Slint canvas).

use super::{
    board::{Board, Edit, HEAD, Kind, LANE, Node, Side},
    geom::{P, Rect},
    groups::GroupOp,
};

/// the fold button: a round 32 at the header's right end
pub const FOLD: f32 = 32.0;
const FOLD_INSET: f32 = 12.0;
/// an IF block's switch
pub const SWITCH: P = (52.0, 32.0);

impl Node {
    /// a pass-through wired inside, open or folded (not a DNS block, a wireless half or a group's port)
    pub fn foldable(&self) -> bool {
        self.kind == Kind::Pass && self.detail.is_empty() && self.port.is_none() && !self.key.is_empty()
    }

    /// it has a fold button: a pass-through, or the block standing in for a collapsed group (it opens the group)
    pub fn folds(&self) -> bool {
        self.foldable() || self.kind == Kind::Group
    }

    /// where its fold button is (world)
    pub fn fold_button(&self) -> Option<Rect> {
        self.folds()
            .then(|| Rect::new(self.x + self.width() - FOLD_INSET - FOLD, self.y + (HEAD - FOLD) / 2.0, FOLD, FOLD))
    }

    /// where an IF block's own switch is (world): the header's right end
    pub fn switch_spot(&self) -> Option<Rect> {
        self.switch.map(|_| {
            let (w, h) = SWITCH;
            Rect::new(self.x + self.width() - FOLD_INSET - w, self.y + (HEAD - h) / 2.0, w, h)
        })
    }

    /// the lane whose name is at `w`: its row, inputs on the left half and outputs on the right
    pub fn lane_at(&self, w: P) -> Option<(Side, usize)> {
        let r = self.rect();
        let top = self.y + self.head();
        if !r.contains(w) || w.1 < top {
            return None;
        }
        let lane = ((w.1 - top) / LANE) as usize;
        if w.0 < self.x + self.width() / 2.0 {
            (lane < self.ins.len()).then_some((Side::In, lane))
        } else {
            (lane < self.outs.len()).then_some((Side::Out, lane))
        }
    }
}

/// What a double-click renames: a group's port, or a pass-through's lane (its key for the core's "rename", the
/// dialog's title key and the name it starts with).
#[derive(Clone, Debug, PartialEq)]
pub struct Renaming {
    pub key: String,
    pub title: &'static str,
    pub name: String,
}

impl Board {
    /// Folds pass-through `id` to a small block, or opens it again (here at once, and for the core).
    /// A collapsed group's block: the group opens.
    pub fn toggle_fold(&mut self, id: u32) -> bool {
        if let Some(i) = self.groups.iter().position(|g| g.standin == Some(id)) {
            return self.group_op(i, GroupOp::Collapse(false));
        }
        let Some(n) = self.nodes.iter_mut().find(|n| n.id == id && n.foldable()) else { return false };
        n.folded = !n.folded;
        n.inner = !n.folded;
        let action = if n.folded { "relay.fold" } else { "relay.open" };
        self.edits.push(Edit::Action { key: n.key.clone(), action: action.into() });
        true
    }

    /// Turns IF block `id`'s switch over (here at once, and for the core).
    pub fn turn_switch(&mut self, id: u32) -> bool {
        let Some(n) = self.nodes.iter_mut().find(|n| n.id == id) else { return false };
        let Some(on) = n.switch.as_mut() else { return false };
        *on = !*on;
        self.edits.push(Edit::Switch { key: n.key.clone(), on: *on });
        true
    }

    /// What double-clicking at `w` on block `id` renames, if anything: a port's name, a pass-through's lane name.
    pub fn renaming_at(&self, id: u32, w: P) -> Option<Renaming> {
        let n = self.node(id).filter(|n| !n.key.is_empty())?;
        if n.port.is_some() {
            return Some(Renaming { key: n.key.clone(), title: "Port name", name: n.title.clone() });
        }
        if !n.foldable() {
            return None;
        }
        let (side, i) = n.lane_at(w)?;
        let (word, names) = match side {
            Side::In => ("inputs", &n.ins),
            Side::Out => ("outputs", &n.outs),
        };
        // (a lane without a name shows its number: the box starts empty)
        let cur = names.get(i).cloned().unwrap_or_default();
        let name = if cur.parse::<usize>().is_ok_and(|k| k == i + 1) { String::new() } else { cur };
        Some(Renaming { key: format!("lane:{}:{word}:{i}", n.key), title: "Lane name", name })
    }

    /// What renaming block `id` itself asks for (None: nothing to name).
    pub fn renaming(&self, id: u32) -> Option<Renaming> {
        let n = self.node(id).filter(|n| !n.key.is_empty() && !matches!(n.kind, Kind::Pc | Kind::Group))?;
        let (key, name) = (n.key.clone(), n.title.clone());
        // (a wireless pair's half: "#2")
        let number = n.detail.strip_prefix('#').filter(|d| n.kind == Kind::Pass && d.parse::<u32>().is_ok());
        Some(match number {
            Some(number) => Renaming { key: format!("number:{key}"), title: "Pair number", name: number.into() },
            None if n.port.is_some() => Renaming { key, title: "Port name", name },
            None => Renaming { key, title: "Rename", name },
        })
    }

    /// The core renames `key` (a block, a lane, a port) to `name`.
    pub fn rename(&mut self, key: &str, name: &str) -> bool {
        let name = name.trim();
        if key.is_empty() || name.is_empty() {
            return false;
        }
        self.edits.push(Edit::Rename { key: key.into(), name: name.into() });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::board::{Hit, NODE_W};

    fn relay() -> (Board, u32) {
        let mut b = Board::default();
        let r = b.add(Kind::Pass, "R", "", (0.0, 0.0), &["1", "web"], &["1"]);
        b.nodes[0].key = "rl".into();
        (b, r)
    }

    #[test]
    fn a_block_is_renamed_by_what_it_is() {
        let (mut b, r) = relay();
        assert_eq!(b.renaming(r).unwrap(), Renaming { key: "rl".into(), title: "Rename", name: "R".into() });
        b.nodes[0].detail = "#12".into();
        assert_eq!(b.renaming(r).unwrap().key, "number:rl");
        assert_eq!(b.renaming(r).unwrap().name, "12");
        b.nodes[0].kind = Kind::Pc;
        assert!(b.renaming(r).is_none());
    }

    #[test]
    fn an_if_blocks_switch_is_turned_on_the_block() {
        let mut b = Board::default();
        let id = b.add(Kind::Router, "S", "IF", (0.0, 0.0), &["i"], &["then", "else"]);
        assert_eq!(b.node(id).unwrap().switch_spot(), None);
        (b.nodes[0].switch, b.nodes[0].key) = (Some(false), "s".into());
        let f = b.node(id).unwrap().switch_spot().unwrap();
        let at = (f.x + 10.0, f.y + 10.0);
        assert_eq!(b.hit(at, 1.0), Hit::Switch(id));
        b.press(at, &Default::default(), crate::canvas::board::Button::Left, Default::default());
        assert_eq!(b.node(id).unwrap().switch, Some(true));
        assert_eq!(b.take_edits(), vec![Edit::Switch { key: "s".into(), on: true }]);
    }

    #[test]
    fn the_fold_button_folds_and_opens_and_tells_the_core() {
        let (mut b, r) = relay();
        let f = b.node(r).unwrap().fold_button().unwrap();
        assert_eq!(b.hit((f.x + 16.0, f.y + 16.0), 1.0), Hit::Fold(r));
        assert!(b.toggle_fold(r));
        let n = b.node(r).unwrap();
        assert!(n.folded && !n.inner);
        assert!(b.toggle_fold(r));
        assert!(!b.node(r).unwrap().folded);
        let acts: Vec<Edit> = b.take_edits();
        assert_eq!(
            acts,
            vec![
                Edit::Action { key: "rl".into(), action: "relay.fold".into() },
                Edit::Action { key: "rl".into(), action: "relay.open".into() }
            ]
        );
    }

    #[test]
    fn a_lane_name_is_renamed_by_its_side_and_row() {
        let (b, r) = relay();
        let n = b.node(r).unwrap();
        let row = |i: usize| n.y + n.head() + LANE * i as f32 + LANE / 2.0;
        // a numbered lane starts empty; a named one with its name; nothing under an output that is not there
        let first = b.renaming_at(r, (20.0, row(0))).unwrap();
        assert_eq!((first.key.as_str(), first.name.as_str()), ("lane:rl:inputs:0", ""));
        assert_eq!(b.renaming_at(r, (20.0, row(1))).unwrap().name, "web");
        assert_eq!(b.renaming_at(r, (NODE_W - 20.0, row(0))).unwrap().key, "lane:rl:outputs:0");
        assert_eq!(b.renaming_at(r, (NODE_W - 20.0, row(1))), None);
        // (the header is not a lane)
        assert_eq!(b.renaming_at(r, (20.0, 10.0)), None);
    }

    #[test]
    fn a_port_is_renamed_anywhere_on_it() {
        let (mut b, r) = relay();
        b.nodes[0].port = Some(Side::In);
        let it = b.renaming_at(r, (5.0, 5.0)).unwrap();
        assert_eq!((it.key.as_str(), it.title, it.name.as_str()), ("rl", "Port name", "R"));
        assert_eq!(b.node(r).unwrap().fold_button(), None);
    }
}
