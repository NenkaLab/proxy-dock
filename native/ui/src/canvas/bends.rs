//! How a link goes from pin to pin: the shape of its line (the board's, or its own) and the points it bends at. A
//! point is part of its link, not a block: it takes no other link and goes when the link does. Pure, like the board.

use super::{
    board::{Board, Edit, End, Hit, Link, Pin, Side},
    geom::{P, Rect, Route, STUB, Shape, Stretch, View, apart},
};

/// a point's little box on the board, and from which zoom it is there to be seen and taken
pub const BOX: f32 = 18.0;
pub const SEEN: f32 = 0.3;
/// how near (in screen pixels) the pointer must be to a point to take it at least
const HIT: f32 = 10.0;
/// a point dragged goes level (or upright) with the one before or after it when it is this near (in screen pixels)
const SNAP: f32 = 8.0;
/// a link bends at no more points than the core keeps
const MOST: usize = 64;
/// a link goes no nearer than this past another block of its group on its way out of the box
const CLEAR: f32 = 8.0;
/// links at right angles from one block's outputs turn this far apart
const APART: f32 = 12.0;

/// A link by its ends in the settings, with the points it bends at.
pub type Bent = (End, End, Vec<P>);

impl Board {
    pub fn link(&self, id: u32) -> Option<&Link> {
        self.links.iter().find(|l| l.id == id)
    }

    pub fn shape_of(&self, l: &Link) -> Shape {
        l.shape.unwrap_or(self.shape)
    }

    /// The line of link `l` as `view` shows it.
    pub fn route(&self, l: &Link, view: &View) -> Option<Route> {
        let n = self.node(l.from.0)?;
        let (a, b) = (n.pin(Side::Out, l.from.1), self.node(l.to.0)?.pin(Side::In, l.to.1));
        // (down: the lower one turns first; up: the upper one. So they do not cross)
        let aside = (l.from.1 as f32 - (n.outs.len() as f32 - 1.0) / 2.0) * APART * (a.1 - b.1).signum();
        let reach = [
            self.reach(l.from.0, l.to.0, Side::Out, a, *l.points.first().unwrap_or(&b)),
            self.reach(l.to.0, l.from.0, Side::In, b, *l.points.last().unwrap_or(&a)),
        ];
        let points: Vec<P> = l.points.iter().map(|p| view.to_screen(*p)).collect();
        let (a, b) = (view.to_screen(a), view.to_screen(b));
        Some(Route::reaching(self.shape_of(l), a, &points, b, view.zoom, aside, reach))
    }

    /// How far a link goes straight on from `pin` of block `id` before it may turn: out of an open group to block
    /// `other`, which is not in it, clear of the group's box. `next`: where it goes from there.
    fn reach(&self, id: u32, other: u32, side: Side, pin: P, next: P) -> f32 {
        let Some(i) = self.groups.iter().position(|g| !g.collapsed && g.members.contains(&id)) else { return STUB };
        let members = &self.groups[i].members;
        let Some(rect) = self.group_rect(i).filter(|_| !members.contains(&other)) else { return STUB };
        let (gap, ahead) = match side {
            Side::Out => (rect.x + rect.w - pin.0, next.0 - pin.0),
            Side::In => (pin.0 - rect.x, pin.0 - next.0),
        };
        // (it leaves through the top or the bottom)
        if (STUB..=gap).contains(&ahead) {
            return STUB;
        }
        // (not across another block of the group)
        let x = if side == Side::Out { pin.0 } else { rect.x };
        let way = Rect::new(x, pin.1 - CLEAR, gap.max(0.0), 2.0 * CLEAR);
        if self.nodes.iter().any(|n| n.id != id && members.contains(&n.id) && n.rect().intersects(&way)) {
            return STUB;
        }
        // (a loose block lying on the box is not out of it)
        let place = |id: u32| self.nodes.iter().position(|n| n.id == id);
        let loose = !self.groups.iter().any(|g| !g.collapsed && g.members.contains(&other));
        let over = loose && place(other) > members.iter().filter_map(|&m| place(m)).max();
        if over && self.node(other).is_some_and(|n| n.rect().intersects(&rect)) {
            return STUB;
        }
        (gap + STUB).max(STUB)
    }

    /// The line of link `l` on the board.
    pub fn line(&self, l: &Link) -> Option<Route> {
        self.route(l, &View::default())
    }

    /// The point that is selected, by its link and its place in it.
    pub fn bend(&self) -> Option<(u32, usize)> {
        let (link, i) = self.picked_bend?;
        let only = self.selected.is_empty() && self.selected_links.len() == 1 && self.selected_links.contains(&link);
        (only && i < self.link(link)?.points.len()).then_some((link, i))
    }

    /// Selects link `link`, or (`point`) one of its points.
    pub fn pick_link(&mut self, link: u32, point: Option<usize>) {
        self.selected.clear();
        self.selected_links = [link].into();
        self.selected_group = None;
        self.picked_bend = point.map(|i| (link, i));
    }

    /// The point at `w`, of those that are not on a stretch `behind` something there.
    pub(super) fn bend_at(&self, w: P, zoom: f32, behind: impl Fn(&Link, &Route) -> Option<Stretch>) -> Option<Hit> {
        let r = (HIT / zoom).max(BOX / 2.0);
        let free = |l: &Link, i: usize| {
            self.line(l).is_some_and(|line| behind(l, &line).is_none_or(|s| !s.contains(&line.along(i, l.points[i]))))
        };
        let of = |l: &Link| {
            let point = (0..l.points.len()).find(|&i| apart(l.points[i], w) <= r && free(l, i))?;
            Some(Hit::Bend { link: l.id, point })
        };
        self.links.iter().rev().filter(|_| zoom >= SEEN).find_map(of)
    }

    /// A new point on link `id`, where its line is nearest to `w`; it is selected then.
    pub fn add_bend(&mut self, id: u32, w: P) -> bool {
        let Some(l) = self.link(id).filter(|l| l.points.len() < MOST) else { return false };
        let Some((at, _, i)) = self.line(l).map(|r| r.nearest(w)) else { return false };
        self.save();
        self.points_mut(id).insert(i, at);
        self.pick_link(id, Some(i));
        self.line_changed(id);
        true
    }

    /// Takes the selected point out of its link, which stays.
    pub(super) fn delete_bend(&mut self) -> bool {
        let Some((id, i)) = self.bend() else { return false };
        self.save();
        self.points_mut(id).remove(i);
        // (nothing selected: Delete once more must not take the link)
        self.selected_links.clear();
        self.line_changed(id);
        true
    }

    /// Takes every point out of link `id`.
    pub fn clear_bends(&mut self, id: u32) -> bool {
        if self.link(id).is_none_or(|l| l.points.is_empty()) {
            return false;
        }
        self.save();
        self.points_mut(id).clear();
        self.line_changed(id);
        true
    }

    /// Link `id`'s line gets this shape (None: the board's).
    pub fn shape_link(&mut self, id: u32, shape: Option<Shape>) -> bool {
        if self.link(id).is_none_or(|l| l.shape == shape) {
            return false;
        }
        self.save();
        self.links.iter_mut().filter(|l| l.id == id).for_each(|l| l.shape = shape);
        self.line_changed(id);
        true
    }

    /// The shape of all links without one of their own.
    pub fn shape_board(&mut self, shape: Shape) -> bool {
        if self.shape == shape {
            return false;
        }
        self.save();
        self.shape = shape;
        self.edits.push(Edit::BoardShape(shape));
        true
    }

    /// Point `i` of link `id` dragged to `to`; near level or upright with its neighbours it goes there (not with Alt).
    pub(super) fn drag_bend(&mut self, id: u32, i: usize, to: P, zoom: f32) {
        let Some(l) = self.link(id) else { return };
        let mut at = to;
        if !self.alt {
            let pin = |side, (node, lane)| self.pin_pos(Pin { node, side, lane }).map(|p| (None, p.1));
            let point = |i: usize| l.points.get(i).map(|p| (Some(p.0), p.1));
            let before = if i == 0 { pin(Side::Out, l.from) } else { point(i - 1) };
            let after = if i + 1 == l.points.len() { pin(Side::In, l.to) } else { point(i + 1) };
            let near = |v: f32, to: Vec<f32>| {
                let best = to.into_iter().min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()));
                best.filter(|b| (b - v).abs() <= SNAP / zoom).unwrap_or(v)
            };
            let both = || [before, after].into_iter().flatten();
            at = (near(to.0, both().filter_map(|p| p.0).collect()), near(to.1, both().map(|p| p.1).collect()));
        }
        if let Some(p) = self.points_mut(id).get_mut(i) {
            *p = at;
        }
    }

    /// Moves the selected point by a step (the arrow keys).
    pub(super) fn nudge_bend(&mut self, dx: f32, dy: f32) -> bool {
        let Some((id, i)) = self.bend() else { return false };
        self.save();
        let p = &mut self.points_mut(id)[i];
        *p = (p.0 + dx, p.1 + dy);
        self.bend_moved(id);
        true
    }

    /// The points of the links between blocks that are `moved`, by as much as those.
    pub(super) fn shift_bends(&mut self, dx: f32, dy: f32, moved: impl Fn(u32) -> bool) {
        for p in self.links.iter_mut().filter(|l| moved(l.from.0) && moved(l.to.0)).flat_map(|l| &mut l.points) {
            *p = (p.0 + dx, p.1 + dy);
        }
    }

    /// Those links as they are now, for the core.
    pub(super) fn bent(&self, moved: impl Fn(u32) -> bool) -> Vec<Bent> {
        let all = self.links.iter().filter(|l| !l.points.is_empty() && moved(l.from.0) && moved(l.to.0));
        all.filter_map(|l| self.ends(l).map(|(from, to)| (from, to, l.points.clone()))).collect()
    }

    fn points_mut(&mut self, id: u32) -> &mut Vec<P> {
        &mut self.links.iter_mut().find(|l| l.id == id).expect("a link of this board").points
    }

    /// a point of link `id` is somewhere else now
    pub(super) fn bend_moved(&mut self, id: u32) {
        if let Some((l, (from, to))) = self.link(id).and_then(|l| Some((l, self.ends(l)?))) {
            let line = (from, to, l.points.clone());
            self.edits.push(Edit::Move(vec![], vec![line]));
        }
    }

    fn line_changed(&mut self, id: u32) {
        if let Some((l, (from, to))) = self.link(id).and_then(|l| Some((l, self.ends(l)?))) {
            let (shape, points) = (l.shape, l.points.clone());
            self.edits.push(Edit::Line { from, to, shape, points });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{
        board::{Button, Kind, Mods},
        groups::Group,
    };

    const V: View = View { pan: (0.0, 0.0), zoom: 1.0 };
    const NO: Mods = Mods { shift: false, ctrl: false, alt: false };

    /// a card, a pass-through and a way out in a row, linked; the first link's id
    fn board() -> (Board, [u32; 3], u32) {
        let mut b = Board::default();
        let card = b.add(Kind::Inbound, "card", "", (0.0, 0.0), &[], &["o"]);
        let pass = b.add(Kind::Pass, "pass", "", (600.0, 300.0), &["1"], &["1"]);
        let out = b.add(Kind::Outbound, "out", "", (1200.0, 0.0), &["i"], &[]);
        for (n, k) in b.nodes.iter_mut().zip(["card", "pass", "out"]) {
            n.key = k.into();
        }
        let id = b.connect((card, 0), (pass, 0)).unwrap();
        b.connect((pass, 0), (out, 0)).unwrap();
        (b, [card, pass, out], id)
    }

    fn end(k: &str) -> End {
        (k.into(), 0)
    }

    fn drag(b: &mut Board, from: P, to: P, mods: Mods) {
        b.press(from, &V, Button::Left, mods);
        b.hold_alt(mods.alt);
        b.drag(to, &mut V.clone());
        b.release(to, &V, mods);
    }

    #[test]
    fn a_point_is_added_where_the_line_is_and_moved() {
        let (mut b, _, id) = board();
        assert!(b.shape_board(Shape::Square) && !b.shape_board(Shape::Square));
        assert_eq!(b.take_edits(), [Edit::BoardShape(Shape::Square)]);
        let (a, z) = (b.links[0].clone(), b.line(&b.links[0]).unwrap());
        let (from, to) = (z.at(0.0), z.at(1.0));
        let mid = (from.0 + to.0) / 2.0;
        // (a little off the line)
        assert_eq!(b.hit((mid + 3.0, 200.0), 1.0), Hit::Link(id));
        assert!(b.add_bend(id, (mid + 3.0, 200.0)));
        assert_eq!(b.link(id).unwrap().points, [(mid, 200.0)]);
        assert_eq!(b.line(&b.links[0]).unwrap().nearest((mid, 250.0)).1, 0.0, "the line is where it was");
        assert_eq!(b.bend(), Some((id, 0)));
        // a second one after it, a third between the two
        assert!(b.add_bend(id, (mid + 80.0, to.1)) && b.add_bend(id, (mid + 80.0, 260.0)));
        let points = b.link(id).unwrap().points.clone();
        assert_eq!((points.len(), points[1]), (3, (mid + 80.0, 260.0)));
        let line =
            |points: &[P]| Edit::Line { from: end("card"), to: end("pass"), shape: None, points: points.to_vec() };
        assert_eq!(b.take_edits().last(), Some(&line(&points)));

        // dragged: near its neighbour's height it goes level with it, with Alt it does not
        assert_eq!(b.hit(points[0], 1.0), Hit::Bend { link: id, point: 0 });
        drag(&mut b, points[0], (mid - 60.0, from.1 + 5.0), NO);
        assert_eq!(b.link(id).unwrap().points[0], (mid - 60.0, from.1));
        let now = b.link(id).unwrap().points.clone();
        assert_eq!(b.take_edits(), [Edit::Move(vec![], vec![(end("card"), end("pass"), now)])]);
        let alt = Mods { alt: true, ..NO };
        drag(&mut b, (mid - 60.0, from.1), (mid - 60.0, from.1 + 5.0), alt);
        assert_eq!(b.link(id).unwrap().points[0], (mid - 60.0, from.1 + 5.0));
        assert!(b.undo());
        assert_eq!(b.link(id).unwrap().points[0], (mid - 60.0, from.1), "one step back");
        // Esc puts it back; a click only selects it
        b.press((mid - 60.0, from.1), &V, Button::Left, NO);
        b.drag((mid, 500.0), &mut V.clone());
        b.cancel();
        assert_eq!(b.link(id).unwrap().points[0], (mid - 60.0, from.1));
        b.take_edits();
        drag(&mut b, (mid - 60.0, from.1), (mid - 59.0, from.1), NO);
        assert!(b.take_edits().is_empty() && b.bend() == Some((id, 0)));
        // the arrow keys move it
        b.nudge(24.0, 0.0);
        assert_eq!(b.link(id).unwrap().points[0], (mid - 36.0, from.1));
        assert_eq!((a.from, a.to), (b.links[0].from, b.links[0].to));
        // (far out the points are not there)
        assert_eq!(b.bend_at((mid - 36.0, from.1), 0.2, |_, _| None), None);
    }

    #[test]
    fn delete_takes_the_point_and_leaves_the_link() {
        let (mut b, _, id) = board();
        let mid = b.line(&b.links[0]).unwrap().at(0.5);
        b.add_bend(id, mid);
        b.take_edits();
        assert!(b.delete_selected());
        let bare = Edit::Line { from: end("card"), to: end("pass"), shape: None, points: vec![] };
        assert_eq!((b.links.len(), b.take_edits()), (2, vec![bare.clone()]));
        assert!(!b.delete_selected(), "nothing is selected then");
        // all of them; the link itself selected: it goes, with its points
        b.add_bend(id, mid);
        assert!(b.clear_bends(id) && !b.clear_bends(id));
        assert_eq!(b.take_edits().last(), Some(&bare));
        b.add_bend(id, mid);
        b.pick_link(id, None);
        assert!(b.delete_selected() && b.link(id).is_none());
    }

    #[test]
    fn points_go_with_the_blocks_at_both_ends() {
        let (mut b, [card, pass, _], id) = board();
        b.add_bend(id, (400.0, 200.0));
        let at = b.link(id).unwrap().points[0];
        b.take_edits();
        b.selected = [card].into();
        b.nudge(10.0, 0.0);
        assert_eq!(b.link(id).unwrap().points, [at], "one end moved: it stays");
        b.selected = [card, pass].into();
        b.nudge(10.0, 5.0);
        let moved = (at.0 + 10.0, at.1 + 5.0);
        assert_eq!(b.link(id).unwrap().points, [moved]);
        let edits = b.take_edits();
        assert!(matches!(&edits[0], Edit::Move(blocks, lines) if blocks.len() == 1 && lines.is_empty()));
        let line = (end("card"), end("pass"), vec![moved]);
        assert!(
            matches!(&edits[1], Edit::Move(blocks, lines) if blocks.len() == 2 && lines[..] == *std::slice::from_ref(&line))
        );

        // in a collapsed group it is not there, and moves with the group's block
        b.groups.push(Group::new("g", "G", None, vec![card, pass], true));
        b.collapse(0, "2");
        assert_eq!(b.links.len(), 1);
        b.selected = [b.groups[0].standin.unwrap()].into();
        b.nudge(100.0, 0.0);
        let line = (line.0, line.1, vec![(moved.0 + 100.0, moved.1)]);
        assert!(matches!(&b.take_edits()[..], [Edit::Move(blocks, lines)] if blocks.len() == 2 && lines == &[line]));
    }

    #[test]
    fn a_link_put_back_keeps_its_points_and_a_moved_one_its_shape() {
        let (mut b, [card, pass, out], id) = board();
        assert!(b.shape_link(id, Some(Shape::Straight)));
        b.add_bend(id, (400.0, 200.0));
        let points = b.link(id).unwrap().points.clone();
        b.take_edits();
        let pin = |b: &Board, node| b.pin_pos(Pin { node, side: Side::In, lane: 0 }).unwrap();
        // picked up by its input pin and dropped there again
        let at = pin(&b, pass);
        drag(&mut b, at, at, NO);
        let l = b.links.iter().find(|l| l.from.0 == card).unwrap();
        assert_eq!((l.shape, &l.points), (Some(Shape::Straight), &points));
        assert!(b.take_edits().is_empty());
        let to = pin(&b, out);
        drag(&mut b, at, to, NO);
        let l = b.links.iter().find(|l| l.from.0 == card).unwrap();
        assert_eq!((l.to.0, l.shape, l.points.len()), (out, Some(Shape::Straight), 0));
        let shape = Some(Shape::Straight);
        assert_eq!(b.take_edits().last(), Some(&Edit::Connect { from: end("card"), to: end("out"), shape }));
    }

    #[test]
    fn a_link_out_of_a_group_turns_clear_of_its_box() {
        let (mut b, [card, pass, out], _) = board();
        b.shape = Shape::Square;
        // the pass-through is in a group with a block further right; its link goes back to the left
        b.nodes.iter_mut().find(|n| n.id == out).unwrap().x = -600.0;
        let more = b.add(Kind::Outbound, "more", "", (660.0, 600.0), &["i"], &[]);
        b.groups.push(Group::new("g", "G", None, vec![pass, more], false));
        let r = b.group_rect(0).unwrap();
        let ends = |b: &Board, from: u32| {
            let box_ = b.line(b.links.iter().find(|l| l.from.0 == from).unwrap()).unwrap().bounds();
            (box_.x, box_.x + box_.w)
        };
        assert_eq!(ends(&b, pass).1, r.x + r.w + STUB);
        // into the group from its right: round clear of its left side
        b.nodes.iter_mut().find(|n| n.id == card).unwrap().x = 1500.0;
        assert_eq!(ends(&b, card).0, r.x - STUB);
        // another block of the group in the way: not across it
        let y = b.node(pass).unwrap().y;
        (b.nodes[3].x, b.nodes[3].y) = (900.0, y);
        let pin = b.pin_pos(Pin { node: pass, side: Side::Out, lane: 0 }).unwrap();
        assert_eq!(ends(&b, pass).1, pin.0 + STUB);
        // to a loose block lying on the box: it stays there; under the box: out and round
        (b.nodes[3].x, b.nodes[3].y) = (660.0, 900.0);
        let at = b.nodes.iter_mut().find(|n| n.id == out).unwrap();
        (at.x, at.y) = (590.0, 600.0);
        assert_eq!(ends(&b, pass).1, b.group_rect(0).unwrap().x + b.group_rect(0).unwrap().w + STUB);
        let on_top = b.nodes.remove(2);
        b.nodes.push(on_top);
        assert_eq!(ends(&b, pass).1, pin.0 + STUB);
    }

    #[test]
    fn links_from_one_blocks_outputs_turn_beside_each_other() {
        let mut b = Board::default();
        b.shape = Shape::Square;
        let r = b.add(Kind::Router, "r", "", (0.0, 0.0), &["i"], &["a", "b", "c"]);
        for i in 0..3 {
            let o = b.add(Kind::Outbound, "o", "", (700.0, 200.0 + 200.0 * i as f32), &["i"], &[]);
            b.connect((r, i), (o, 0));
        }
        // (the lower output turns first: no two cross)
        let turns: Vec<f32> = b.links.iter().map(|l| b.line(l).unwrap().at(0.5).0).collect();
        assert!(turns[0] > turns[1] + 10.0 && turns[1] > turns[2] + 10.0, "{turns:?}");
    }
}
