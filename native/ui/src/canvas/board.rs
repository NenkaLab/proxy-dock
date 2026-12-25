//! The canvas's model and its pointer gestures, pure: blocks with input and output lanes, links from an output
//! lane to an input lane (their lines: `bends`), the selection, undo / redo, and what a press, a drag and a release do. The view only
//! draws this and feeds it screen points; everything here is tested without a window.
//!
//! Gestures: left on an output pin drags a new link (on an input pin with links, it picks
//! the last one up again); left on a block selects it (Ctrl toggles) and drags the selection; left on a link
//! selects it on release, and dragged lifts its nearer end to move it to another pin; left on empty space draws a selection box (Shift or Ctrl adds); the middle button
//! pans; the wheel zooms at the cursor.

use std::collections::BTreeSet;

use routedock_core::i18n::tr;

use super::bends::Bent;
use super::geom::{P, Rect, Route, Shape, Stretch, View};
use super::groups::{Group, GroupOp, HEAD as HEADER, STANDIN};

pub const NODE_W: f32 = 240.0;
pub const HEAD: f32 = 64.0;
pub const LANE: f32 = 32.0;
pub const FOOT: f32 = 12.0;
/// one info line under the title
pub const LINE: f32 = 18.0;
/// at most this many info lines are shown (the rest is cut)
pub const MAX_LINES: usize = 3;
/// a pass-through's inner dots: this far in from its sides
pub const INSET: f32 = 64.0;
/// below this zoom the blocks lose their lanes' labels
pub const NEAR: f32 = 0.5;
/// a group's port: a chip with its name, its one lane level with the name
pub const PORT_W: f32 = 180.0;
pub const PORT_PAD: f32 = 4.0;
/// how near (in screen pixels) the pointer must be to a pin or a link to take it
pub const PIN_HIT: f32 = 12.0;
pub const LINK_HIT: f32 = 6.0;
const UNDO_DEPTH: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// a card: where traffic comes in (no input)
    Inbound,
    /// an IF / router: one output per rule
    Router,
    /// a way out (direct, block, a server)
    Outbound,
    /// a pass-through: lanes in, lanes out (also a DNS block and the halves of a wireless pair)
    Pass,
    /// the PC (system proxy): no input
    Pc,
    /// a collapsed canvas group standing in for its blocks (`groups`)
    Group,
}

/// How an info line under the title reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Warn,
    Muted,
    /// the way on ("→ Exit")
    Via,
    On,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Stopped,
    Error,
    /// not known (no core to ask): no dot
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: u32,
    pub kind: Kind,
    pub title: String,
    pub detail: String,
    pub status: Status,
    pub x: f32,
    pub y: f32,
    pub ins: Vec<String>,
    pub outs: Vec<String>,
    /// the block in the settings ("" = made here)
    pub key: String,
    /// the colour its links leave in, 0xRRGGBB (None = the theme's)
    pub color: Option<u32>,
    /// info lines under the title
    pub lines: Vec<(String, Tone)>,
    /// its outputs may lead to many blocks (a group's members); otherwise one link per output
    pub fan_out: bool,
    /// a pass-through wired inside: which input lane goes on through which output lane
    pub inner: bool,
    pub wires: Vec<(usize, usize)>,
    /// its inputs and outputs are added apart (otherwise a lane is an input and an output together)
    pub routed: bool,
    /// the block's own fill colour, 0xRRGGBB ("Block colour"; None = by its kind)
    pub fill: Option<u32>,
    /// its right-click menu as the core sends it (None: the window's own menu)
    pub menu: Option<CoreMenu>,
    /// a group's port (a pass-through on the group's edge) and its side: drawn as a chip
    pub port: Option<Side>,
    /// a pass-through folded to its small block (its wiring only shown; the header's button opens it)
    pub folded: bool,
    /// the colour its links leave in as the user set it (`color` is what is drawn), and its outputs'
    pub own_color: Option<u32>,
    pub out_colors: Vec<super::lines::Out>,
    /// a card's options (None: no card)
    pub card: Option<super::lines::Card>,
    /// an IF block that is a switch: on ("then") or off ("else")
    pub switch: Option<bool>,
}

/// One entry of a block's menu from the core: what it does (sent back as `node_action`) and what it reads.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuItem {
    pub action: String,
    pub title: String,
    pub checked: bool,
}

/// A block's right-click menu as the core builds it (`edit::block_menu`): the block's own entries, one submenu,
/// then "Disconnect all links" (`cut`) and Duplicate / Delete (`tail`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CoreMenu {
    pub head: Vec<MenuItem>,
    pub sub_title: String,
    pub sub: Vec<MenuItem>,
    pub cut: bool,
    pub tail: bool,
    /// the rule tester can start at it
    pub rules: bool,
}

impl Node {
    /// Whether it has a line for how fast traffic passes it: always there, also with none, so it keeps its size.
    pub fn shows_rate(&self) -> bool {
        self.port.is_none() && matches!(self.kind, Kind::Inbound | Kind::Router | Kind::Outbound | Kind::Pass)
    }

    /// the header: the title row, the info lines and the traffic's
    pub fn head(&self) -> f32 {
        if self.port.is_some() {
            return PORT_PAD;
        }
        HEAD + (self.lines.len().min(MAX_LINES) + usize::from(self.shows_rate())) as f32 * LINE
    }

    pub fn width(&self) -> f32 {
        if self.port.is_some() { PORT_W } else { NODE_W }
    }

    pub fn rect(&self) -> Rect {
        let foot = if self.port.is_some() { PORT_PAD } else { FOOT };
        Rect::new(self.x, self.y, self.width(), self.head() + self.ins.len().max(self.outs.len()) as f32 * LANE + foot)
    }

    /// a pass-through's inner dot for a lane (where its inside wires start and end)
    pub fn dot(&self, side: Side, lane: usize) -> P {
        let (_, y) = self.pin(side, lane);
        match side {
            Side::In => (self.x + INSET, y),
            Side::Out => (self.x + self.width() - INSET, y),
        }
    }

    pub fn pin(&self, side: Side, lane: usize) -> P {
        let y = self.y + self.head() + LANE * lane as f32 + LANE / 2.0;
        match side {
            Side::In => (self.x, y),
            Side::Out => (self.x + self.width(), y),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    In,
    Out,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pin {
    pub node: u32,
    pub side: Side,
    pub lane: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub id: u32,
    /// (node, output lane)
    pub from: (u32, usize),
    /// (node, input lane)
    pub to: (u32, usize),
    /// a sample's traffic, bytes per second (the core's comes by `wire`: see `flow`)
    pub rate: f32,
    /// its number in the core's canvas
    pub wire: Option<usize>,
    /// 0xRRGGBB (None = the theme's)
    pub color: Option<u32>,
    /// several colours come together here (drawn dashed)
    pub mixed: bool,
    /// its line's own shape (None: the board's), and the points it bends at, from its output on
    pub shape: Option<Shape>,
    pub points: Vec<P>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    /// blocks dropped with it change their group (`groups`)
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// What is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Pin(Pin),
    /// a pass-through's inner dot
    Dot(Pin),
    Node(u32),
    /// a pass-through's fold button, or a collapsed group's block's
    Fold(u32),
    /// an IF block's own switch
    Switch(u32),
    /// the dot with an output's link colour (`lines`)
    OutDot(Pin),
    Link(u32),
    /// one of the points a link bends at
    Bend {
        link: u32,
        point: usize,
    },
    /// a canvas group's header (by its index in `Board::groups`)
    Group(usize),
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Gesture {
    Idle,
    Pan {
        last: P,
    },
    Move {
        last: P,
        moved: bool,
    },
    /// a link being drawn from `from` to the pointer (world); `over` = the pin it would land on
    Wire {
        from: Pin,
        to: P,
        over: Option<Pin>,
        saved: bool,
    },
    /// a selection box, in world coordinates
    Select {
        start: P,
        now: P,
        extend: bool,
    },
    PressLink {
        link: u32,
        at: P,
    },
    /// a point of a link pressed at `at` (screen); `off`: from the pointer to it (world)
    Bend {
        link: u32,
        point: usize,
        at: P,
        off: P,
        moved: bool,
    },
    /// a pass-through's inside wire drawn from input lane `input` to the pointer (world); `over` = the output
    /// lane it would land on
    Lane {
        node: u32,
        input: usize,
        to: P,
        over: Option<usize>,
        moved: bool,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Snapshot {
    nodes: Vec<Node>,
    links: Vec<Link>,
    shape: Shape,
}

/// A lane of a block in the settings: (block key, lane).
pub type End = (String, usize);

/// What changed in the settings' graph, by block key, for the core to do as well (the window's canvas commands).
/// Blocks made here only (no key) are left out.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// blocks now at these places, links bending at these points
    Move(Vec<(String, f32, f32)>, Vec<Bent>),
    /// (`shape`: a line's own, taken along from another pin)
    Connect {
        from: End,
        to: End,
        shape: Option<Shape>,
    },
    /// a link's line: its own shape (None: the board's) and the points it bends at
    Line {
        from: End,
        to: End,
        shape: Option<Shape>,
        points: Vec<P>,
    },
    /// the shape of the links without one of their own
    BoardShape(Shape),
    Disconnect {
        from: End,
        to: End,
    },
    Delete {
        keys: Vec<String>,
        links: Vec<(End, End)>,
    },
    Duplicate(Vec<String>),
    Add {
        kind: Kind,
        at: P,
    },
    /// a pass-through's input lane wired on to an output lane (None: to none)
    LaneMap {
        key: String,
        input: usize,
        out: Option<usize>,
    },
    /// a block, a pass-through's lane ("lane:<key>:<inputs|outputs>:<i>") or a group's port renamed
    Rename {
        key: String,
        name: String,
    },
    /// a block's own action, from its menu ("lane.add.inputs", "toggle", "cut", ...)
    Action {
        key: String,
        action: String,
    },
    /// blocks' fill colour, 0xRRGGBB (None: back to their kind's)
    Fill {
        keys: Vec<String>,
        color: Option<u32>,
    },
    /// the colour a block's links leave in, or only its output `out`'s (None: automatic)
    LineColor {
        key: String,
        out: Option<String>,
        color: Option<u32>,
    },
    /// any colour, as the core keeps it ("#rrggbb" or "oklch(…)")
    Paint {
        of: super::lines::Colored,
        color: String,
    },
    /// a canvas group around these blocks
    MakeGroup(Vec<String>),
    /// a block dropped onto a group's box
    GroupAdd {
        group: String,
        key: String,
    },
    /// blocks out of the groups they are in
    GroupRemove(Vec<String>),
    /// an IF block's switch turned
    Switch {
        key: String,
        on: bool,
    },
    /// something done to a group (by its id)
    Group {
        group: String,
        op: GroupOp,
    },
}

#[derive(Clone, Debug)]
pub struct Board {
    /// in drawing order: the last is on top
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    /// how the links' lines go, but for those with a shape of their own
    pub shape: Shape,
    pub selected: BTreeSet<u32>,
    pub selected_links: BTreeSet<u32>,
    /// the point picked last, while its link is the one selected (`bend`)
    pub(super) picked_bend: Option<(u32, usize)>,
    pub gesture: Gesture,
    /// the colours of one's own that are beyond sRGB, as the core keeps them (`Board::stored`)
    pub wide: std::collections::HashMap<super::lines::Colored, String>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    next_id: u32,
    /// edits not yet passed on (`take_edits`)
    pub(super) edits: Vec<Edit>,
    /// the link picked up by the pointer, as it was (passed on as cut once it lands elsewhere or is dropped)
    lifted: Option<(End, End)>,
    /// the shape and the points it had
    lifted_line: Option<(Option<Shape>, Vec<P>)>,
    /// canvas groups (boxes around blocks), as the core sends them
    pub groups: Vec<Group>,
    /// the group whose header was pressed last (drawn selected; its menu)
    pub selected_group: Option<usize>,
    /// Alt is held
    pub(super) alt: bool,
    /// the open groups' boxes as they were when the blocks being moved were picked up
    pub(super) homes: Option<Vec<Option<Rect>>>,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            links: Vec::new(),
            selected: BTreeSet::new(),
            shape: Shape::default(),
            selected_links: BTreeSet::new(),
            picked_bend: None,
            gesture: Gesture::Idle,
            wide: Default::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            next_id: 1,
            edits: Vec::new(),
            lifted: None,
            lifted_line: None,
            groups: Vec::new(),
            selected_group: None,
            alt: false,
            homes: None,
        }
    }
}

impl Board {
    // ---- building ----

    pub fn add(&mut self, kind: Kind, title: &str, detail: &str, at: P, ins: &[&str], outs: &[&str]) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.nodes.push(Node {
            id,
            kind,
            title: title.into(),
            detail: detail.into(),
            status: Status::Running,
            x: at.0,
            y: at.1,
            ins: ins.iter().map(|s| s.to_string()).collect(),
            outs: outs.iter().map(|s| s.to_string()).collect(),
            key: String::new(),
            color: None,
            lines: Vec::new(),
            fan_out: false,
            inner: kind == Kind::Pass,
            wires: Vec::new(),
            routed: false,
            fill: None,
            menu: None,
            port: None,
            folded: false,
            own_color: None,
            out_colors: Vec::new(),
            card: None,
            switch: None,
        });
        id
    }

    /// Links an output lane to an input lane. An output leads to one place (unless its block fans out): a link
    /// already leaving it is replaced. Refused: a block to itself, a lane that does not exist, the same link twice.
    pub fn connect(&mut self, from: (u32, usize), to: (u32, usize)) -> Option<u32> {
        let ok = from.0 != to.0
            && self.node(from.0).is_some_and(|n| from.1 < n.outs.len())
            && self.node(to.0).is_some_and(|n| to.1 < n.ins.len());
        if !ok || self.links.iter().any(|l| l.from == from && l.to == to) {
            return None;
        }
        if !self.node(from.0).is_some_and(|n| n.fan_out) {
            self.links.retain(|l| l.from != from);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.links.push(Link {
            id,
            from,
            to,
            rate: 0.0,
            wire: None,
            color: None,
            mixed: false,
            shape: None,
            points: vec![],
        });
        Some(id)
    }

    pub fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn pin_pos(&self, p: Pin) -> Option<P> {
        self.node(p.node).map(|n| n.pin(p.side, p.lane))
    }

    /// The box around every block and every point of a link (None when empty).
    pub fn bounds(&self) -> Option<Rect> {
        let points = self.links.iter().flat_map(|l| &l.points).map(|p| Rect::new(p.0, p.1, 0.0, 0.0));
        self.nodes.iter().map(Node::rect).chain(points).reduce(|a, b| a.union(&b))
    }

    // ---- hit testing (world coordinates; `zoom` turns the screen tolerances into world ones) ----

    pub fn hit(&self, w: P, zoom: f32) -> Hit {
        let stack = self.stack();
        // (an open group's box covers what is under it: only the blocks' bodies are reached through it)
        let mut covered = false;
        for (k, layer) in stack.iter().enumerate().rev() {
            for n in layer.nodes.iter().rev().filter_map(|&id| self.node(id)) {
                if covered {
                    if n.rect().contains(w) {
                        return Hit::Node(n.id);
                    }
                } else if let Some(hit) = self.hit_node(n, w, zoom) {
                    return hit;
                }
            }
            if let Some(g) = layer.group.filter(|_| !covered)
                && let Some(r) = self.group_rect(g).filter(|r| r.contains(w))
            {
                let (above, view) = (super::stack::loose_above(&stack, k), View::default());
                let behind = |l: &Link, line: &Route| self.link_behind(l, line, g, &view, &above);
                if let Some(hit) = self.link_at(w, zoom, behind) {
                    return hit;
                }
                if w.1 <= r.y + HEADER {
                    return Hit::Group(g);
                }
                covered = true;
            }
        }
        if covered {
            return Hit::Empty;
        }
        self.link_at(w, zoom, |_, _| None).unwrap_or(Hit::Empty)
    }

    /// the link at `w`, or the point of one, without the stretches that are `behind` something there
    fn link_at(&self, w: P, zoom: f32, behind: impl Fn(&Link, &Route) -> Option<Stretch>) -> Option<Hit> {
        let lr = LINK_HIT / zoom;
        let near = |l: &&Link| {
            let Some(line) = self.line(l).filter(|r| r.bounds().inflate(lr).contains(w)) else { return false };
            match behind(l, &line) {
                None => line.nearest(w).1 <= lr,
                Some(gone) => line.without(&gone).any(|r| r.nearest(w).1 <= lr),
            }
        };
        let line = || self.links.iter().rev().find(near).map(|l| Hit::Link(l.id));
        self.bend_at(w, zoom, &behind).or_else(line)
    }

    /// what of block `n` is at `w`: its pins first (they sit on its edges)
    fn hit_node(&self, n: &Node, w: P, zoom: f32) -> Option<Hit> {
        let r = PIN_HIT / zoom;
        if !n.rect().inflate(r).contains(w) {
            return None;
        }
        let near = |p: P| (p.0 - w.0).powi(2) + (p.1 - w.1).powi(2) <= r * r;
        let sides = [(Side::Out, n.outs.len()), (Side::In, n.ins.len())];
        for (side, count) in sides {
            if let Some(lane) = (0..count).find(|&i| near(n.pin(side, i))) {
                return Some(Hit::Pin(Pin { node: n.id, side, lane }));
            }
        }
        if zoom >= NEAR
            && let Some(lane) = n.out_dot_at(w)
        {
            return Some(Hit::OutDot(Pin { node: n.id, side: Side::Out, lane }));
        }
        if n.inner {
            for (side, count) in [(Side::In, n.ins.len()), (Side::Out, n.outs.len())] {
                if let Some(lane) = (0..count).find(|&i| near(n.dot(side, i))) {
                    return Some(Hit::Dot(Pin { node: n.id, side, lane }));
                }
            }
        }
        if n.fold_button().is_some_and(|f| f.contains(w)) {
            return Some(Hit::Fold(n.id));
        }
        if n.switch_spot().is_some_and(|f| f.contains(w)) {
            return Some(Hit::Switch(n.id));
        }
        n.rect().contains(w).then_some(Hit::Node(n.id))
    }

    // ---- gestures (screen points; the view turns them into world ones) ----

    pub fn press(&mut self, s: P, view: &View, button: Button, mods: Mods) {
        let w = view.to_world(s);
        self.gesture = match button {
            Button::Middle => Gesture::Pan { last: s },
            Button::Right => Gesture::Idle,
            Button::Left => match self.hit(w, view.zoom) {
                Hit::Pin(p) if p.side == Side::Out => Gesture::Wire { from: p, to: w, over: None, saved: false },
                Hit::Pin(p) => {
                    // an input with links: pick the last one up from its output
                    if let Some(i) = self.links.iter().rposition(|l| l.to == (p.node, p.lane)) {
                        self.save();
                        let l = self.links.remove(i);
                        self.lift(&l);
                        let from = Pin { node: l.from.0, side: Side::Out, lane: l.from.1 };
                        Gesture::Wire { from, to: w, over: Some(p), saved: true }
                    } else {
                        Gesture::Wire { from: p, to: w, over: None, saved: false }
                    }
                }
                Hit::Node(id) => {
                    self.selected_group = None;
                    if mods.ctrl {
                        if !self.selected.remove(&id) {
                            self.selected.insert(id);
                        }
                    } else if !self.selected.contains(&id) {
                        self.selected.clear();
                        self.selected.insert(id);
                    }
                    self.selected_links.clear();
                    self.raise_selected();
                    Gesture::Move { last: w, moved: false }
                }
                Hit::Link(id) => Gesture::PressLink { link: id, at: s },
                Hit::Bend { link, point } => {
                    self.pick_link(link, Some(point));
                    let p = self.link(link).expect("just hit").points[point];
                    Gesture::Bend { link, point, at: s, off: (p.0 - w.0, p.1 - w.1), moved: false }
                }
                Hit::Fold(id) => {
                    self.toggle_fold(id);
                    Gesture::Idle
                }
                Hit::Switch(id) => {
                    self.turn_switch(id);
                    Gesture::Idle
                }
                // a group's header: its blocks, moved together
                Hit::Group(i) => {
                    self.select_group(i, mods.ctrl);
                    Gesture::Move { last: w, moved: false }
                }
                // (an inside wire is drawn from its input; an output dot is part of the block)
                Hit::Dot(p) if p.side == Side::In => {
                    Gesture::Lane { node: p.node, input: p.lane, to: w, over: None, moved: false }
                }
                Hit::Dot(p) | Hit::OutDot(p) => {
                    self.selected = BTreeSet::from([p.node]);
                    self.selected_links.clear();
                    Gesture::Move { last: w, moved: false }
                }
                Hit::Empty => {
                    self.selected_group = None;
                    Gesture::Select { start: w, now: w, extend: mods.shift || mods.ctrl }
                }
            },
        };
    }

    pub fn drag(&mut self, s: P, view: &mut View) {
        let w = view.to_world(s);
        match &mut self.gesture {
            Gesture::Pan { last } => {
                view.pan = (view.pan.0 + s.0 - last.0, view.pan.1 + s.1 - last.1);
                *last = s;
            }
            Gesture::Move { last, moved } => {
                let (dx, dy) = (w.0 - last.0, w.1 - last.1);
                *last = w;
                if !*moved {
                    *moved = true;
                    self.homes = Some(self.boxes());
                    self.save();
                }
                self.move_selected(dx, dy);
            }
            Gesture::Wire { from, .. } => {
                let from = *from;
                let over = match self.hit(w, view.zoom) {
                    Hit::Pin(p) if p.side != from.side && p.node != from.node => Some(p),
                    _ => None,
                };
                if let Gesture::Wire { to, over: o, .. } = &mut self.gesture {
                    *to = w;
                    *o = over;
                }
            }
            Gesture::Select { now, .. } => *now = w,
            Gesture::Lane { node, input, .. } => {
                let (node, input) = (*node, *input);
                let start = self.node(node).map(|n| view.to_screen(n.dot(Side::In, input)));
                let over = match self.hit(w, view.zoom) {
                    Hit::Dot(p) | Hit::OutDot(p) if p.node == node && p.side == Side::Out => Some(p.lane),
                    _ => None,
                };
                if let Gesture::Lane { to, over: o, moved, .. } = &mut self.gesture {
                    *to = w;
                    *o = over;
                    *moved |= start.is_some_and(|a| (s.0 - a.0).abs() + (s.1 - a.1).abs() > 4.0);
                }
            }
            Gesture::PressLink { link, at } => {
                // a link dragged: its end nearer the press comes off and follows the pointer, the other end stays
                if (s.0 - at.0).abs() + (s.1 - at.1).abs() > 4.0 {
                    let (link, pressed) = (*link, view.to_world(*at));
                    self.pick_up(link, pressed, w);
                    self.drag(s, view);
                }
            }
            Gesture::Bend { link, point, at, off, moved } => {
                let (id, i, to, first) = (*link, *point, (w.0 + off.0, w.1 + off.1), !*moved);
                if first && (s.0 - at.0).abs() + (s.1 - at.1).abs() <= 3.0 {
                    return;
                }
                *moved = true;
                if first {
                    self.save();
                }
                self.drag_bend(id, i, to, view.zoom);
            }
            Gesture::Idle => {}
        }
    }

    pub fn release(&mut self, s: P, view: &View, mods: Mods) {
        let w = view.to_world(s);
        self.alt = mods.alt;
        match std::mem::replace(&mut self.gesture, Gesture::Idle) {
            Gesture::Wire { from, over: Some(to), saved, .. } => {
                let (o, i) = if from.side == Side::Out { (from, to) } else { (to, from) };
                let before = self.snapshot();
                let made = self.connect((o.node, o.lane), (i.node, i.lane));
                if made.is_some() && !saved {
                    self.push_undo(before);
                }
                let now = (self.end(o), self.end(i));
                let lifted = self.lifted.take();
                // (it keeps its shape, and its points only where they belong)
                let (shape, points) = self.lifted_line.take().unwrap_or_default();
                let back = lifted.is_some() && lifted == now.0.clone().zip(now.1.clone());
                if let Some(l) = self.links.iter_mut().find(|l| Some(l.id) == made) {
                    l.shape = shape;
                    l.points = if back { points } else { vec![] };
                }
                // (put back where it was: nothing changed)
                if lifted != now.0.clone().zip(now.1.clone()) {
                    if let Some((from, to)) = lifted {
                        self.edits.push(Edit::Disconnect { from, to });
                    }
                    if let (Some(_), (Some(from), Some(to))) = (made, now) {
                        self.edits.push(Edit::Connect { from, to, shape });
                    }
                }
            }
            Gesture::Wire { .. } => {
                // a picked-up link dropped on nothing: cut
                self.lifted_line = None;
                if let Some((from, to)) = self.lifted.take() {
                    self.edits.push(Edit::Disconnect { from, to });
                }
            }
            Gesture::Move { moved: true, .. } => {
                self.moved();
                if mods.alt {
                    self.regroup();
                }
                self.homes = None;
            }
            Gesture::Bend { link, moved: true, .. } => self.bend_moved(link),
            // (a press on the dot without a drag changes nothing)
            Gesture::Lane { node, input, over, moved: true, .. } => {
                self.set_lane(node, input, over);
            }
            Gesture::Select { start, extend, .. } => {
                let r = Rect::span(start, w);
                if !extend {
                    self.selected.clear();
                    self.selected_links.clear();
                }
                // (a click without a drag only clears)
                if r.w * view.zoom > 3.0 || r.h * view.zoom > 3.0 {
                    self.selected.extend(self.nodes.iter().filter(|n| n.rect().intersects(&r)).map(|n| n.id));
                }
            }
            Gesture::PressLink { link, .. } => {
                if !(mods.shift || mods.ctrl) {
                    self.selected.clear();
                    self.selected_links.clear();
                }
                self.selected_links.insert(link);
                self.picked_bend = None;
            }
            _ => {}
        }
    }

    /// Takes link `id` off for moving: the end nearer `pressed` (world) is lifted, so the link is drawn again
    /// from its other end. Dropped on a pin it lands there; dropped on nothing it is gone (Esc puts it back).
    fn pick_up(&mut self, id: u32, pressed: P, to: P) {
        let Some(i) = self.links.iter().position(|l| l.id == id) else {
            self.gesture = Gesture::Idle;
            return;
        };
        let l = self.links[i].clone();
        let (Some(a), Some(b)) = (self.node(l.from.0), self.node(l.to.0)) else { return };
        let (a, b) = (a.pin(Side::Out, l.from.1), b.pin(Side::In, l.to.1));
        let d = |p: P| (p.0 - pressed.0).powi(2) + (p.1 - pressed.1).powi(2);
        let from = if d(b) <= d(a) {
            // the input end lifted: drawn on from the output
            Pin { node: l.from.0, side: Side::Out, lane: l.from.1 }
        } else {
            // the output end lifted: drawn back from the input
            Pin { node: l.to.0, side: Side::In, lane: l.to.1 }
        };
        self.save();
        self.lift(&l);
        self.links.remove(i);
        self.selected_links.remove(&id);
        self.gesture = Gesture::Wire { from, to, over: None, saved: true };
    }

    /// link `l` is taken off and follows the pointer
    fn lift(&mut self, l: &Link) {
        self.lifted = self.ends(l);
        self.lifted_line = Some((l.shape, l.points.clone()));
    }

    /// The shape of the link being drawn: the board's, or that of the link picked up.
    pub fn drawn_shape(&self) -> Shape {
        self.lifted_line.as_ref().and_then(|l| l.0).unwrap_or(self.shape)
    }

    /// Stops what the pointer was doing (Esc, focus lost); what was picked up is back where it was.
    pub fn cancel(&mut self) {
        if let Gesture::Wire { saved: true, .. }
        | Gesture::Move { moved: true, .. }
        | Gesture::Bend { moved: true, .. } = self.gesture
        {
            self.undo_once();
        }
        self.lifted = None;
        self.lifted_line = None;
        self.homes = None;
        self.gesture = Gesture::Idle;
    }

    /// The selection box in world coordinates, while one is drawn.
    pub fn selection_box(&self) -> Option<Rect> {
        match self.gesture {
            Gesture::Select { start, now, .. } => Some(Rect::span(start, now)),
            _ => None,
        }
    }

    // ---- edits ----

    fn move_selected(&mut self, dx: f32, dy: f32) {
        for n in self.nodes.iter_mut().filter(|n| self.selected.contains(&n.id)) {
            n.x += dx;
            n.y += dy;
        }
        let picked = self.selected.clone();
        self.shift_bends(dx, dy, |id| picked.contains(&id));
    }

    /// Moves the selection by a step (the arrow keys).
    pub fn nudge(&mut self, dx: f32, dy: f32) {
        if self.nudge_bend(dx, dy) {
            return;
        }
        if !self.selected.is_empty() {
            self.save();
            self.move_selected(dx, dy);
            self.moved();
        }
    }

    pub fn select_all(&mut self) {
        self.selected = self.nodes.iter().map(|n| n.id).collect();
    }

    /// Deletes the selected blocks (with their links) and links, or only the selected point of one.
    pub fn delete_selected(&mut self) -> bool {
        if self.delete_bend() {
            return true;
        }
        if self.selected.is_empty() && self.selected_links.is_empty() {
            return false;
        }
        self.save();
        // (a collapsed group's block: the group goes, with its blocks)
        for g in self.groups.iter().filter(|g| g.standin.is_some_and(|s| self.selected.contains(&s))) {
            self.edits.push(Edit::Group { group: g.key.clone(), op: GroupOp::Delete });
        }
        let keys: Vec<String> = self.selected.iter().filter_map(|&id| self.key(id)).collect();
        let cut: Vec<(End, End)> =
            self.links.iter().filter(|l| self.selected_links.contains(&l.id)).filter_map(|l| self.ends(l)).collect();
        if !keys.is_empty() || !cut.is_empty() {
            self.edits.push(Edit::Delete { keys, links: cut });
        }
        let gone = std::mem::take(&mut self.selected);
        let links = std::mem::take(&mut self.selected_links);
        self.nodes.retain(|n| !gone.contains(&n.id));
        self.links.retain(|l| !links.contains(&l.id) && !gone.contains(&l.from.0) && !gone.contains(&l.to.0));
        true
    }

    /// Copies the selected blocks a step down and right, with the links between them, and selects the copies.
    pub fn duplicate_selected(&mut self) -> bool {
        if self.selected.is_empty() {
            return false;
        }
        self.save();
        let keys = self.selected_keys();
        if !keys.is_empty() {
            self.edits.push(Edit::Duplicate(keys));
        }
        let mut map = std::collections::BTreeMap::new();
        // (a collapsed group's blocks are not on the board: their copies come from the core)
        let here = |n: &&Node| self.selected.contains(&n.id) && !n.key.starts_with(STANDIN);
        let copies: Vec<Node> = self.nodes.iter().filter(here).cloned().collect();
        for mut n in copies {
            let old = n.id;
            n.id = self.next_id;
            self.next_id += 1;
            // (a copy made here: the core makes its own and sends it back)
            n.key = String::new();
            n.x += 32.0;
            n.y += 32.0;
            map.insert(old, n.id);
            self.nodes.push(n);
        }
        let inner: Vec<Link> =
            self.links.iter().filter(|l| map.contains_key(&l.from.0) && map.contains_key(&l.to.0)).cloned().collect();
        for mut l in inner {
            l.id = self.next_id;
            self.next_id += 1;
            l.from.0 = map[&l.from.0];
            l.to.0 = map[&l.to.0];
            l.points.iter_mut().for_each(|p| *p = (p.0 + 32.0, p.1 + 32.0));
            self.links.push(l);
        }
        self.selected = map.values().copied().collect();
        self.selected_links.clear();
        true
    }

    /// Removes every link into or out of the selected blocks.
    pub fn disconnect_selected(&mut self) -> bool {
        let touches = |l: &Link| self.selected.contains(&l.from.0) || self.selected.contains(&l.to.0);
        if !self.links.iter().any(touches) {
            return false;
        }
        self.save();
        let sel = self.selected.clone();
        let cut: Vec<(End, End)> = self
            .links
            .iter()
            .filter(|l| sel.contains(&l.from.0) || sel.contains(&l.to.0))
            .filter_map(|l| self.ends(l))
            .collect();
        self.edits.extend(cut.into_iter().map(|(from, to)| Edit::Disconnect { from, to }));
        self.links.retain(|l| !sel.contains(&l.from.0) && !sel.contains(&l.to.0));
        true
    }

    /// Adds a block with its top-left at `at` (world), as one undo step, and selects it.
    pub fn add_at(&mut self, kind: Kind, at: P) -> u32 {
        self.save();
        self.edits.push(Edit::Add { kind, at });
        let id = match kind {
            Kind::Inbound => self.add(kind, &tr("Card"), "mixed", at, &[], &[&tr("Forward to")]),
            Kind::Router => self.add(kind, "IF", "", at, &[&tr("Input")], &[&tr("Default")]),
            Kind::Outbound => self.add(kind, &tr("Server"), "vless", at, &[&tr("Input")], &[&tr("Through")]),
            Kind::Pass => self.add(kind, &tr("Pass-through"), "", at, &["1"], &["1"]),
            Kind::Pc => self.add(kind, "PC", "", at, &[], &[&tr("Forward to")]),
            Kind::Group => self.add(kind, &tr("Group"), "", at, &[], &[]),
        };
        self.selected = BTreeSet::from([id]);
        self.selected_links.clear();
        id
    }

    // ---- undo ----

    fn snapshot(&self) -> Snapshot {
        Snapshot { nodes: self.nodes.clone(), links: self.links.clone(), shape: self.shape }
    }

    fn push_undo(&mut self, s: Snapshot) {
        self.undo.push(s);
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Keeps the current state to come back to.
    pub fn save(&mut self) {
        let s = self.snapshot();
        self.push_undo(s);
    }

    fn restore(&mut self, s: Snapshot) {
        self.nodes = s.nodes;
        self.links = s.links;
        self.shape = s.shape;
        self.selected.retain(|id| self.nodes.iter().any(|n| n.id == *id));
        self.selected_links.retain(|id| self.links.iter().any(|l| l.id == *id));
    }

    /// Wires a pass-through's input lane on to an output lane (None: to none), as one undo step.
    pub fn set_lane(&mut self, node: u32, input: usize, out: Option<usize>) -> bool {
        let Some(n) = self.node(node) else { return false };
        let now = n.wires.iter().find(|w| w.0 == input).map(|w| w.1);
        if now == out || input >= n.ins.len() || out.is_some_and(|o| o >= n.outs.len()) {
            return false;
        }
        let key = n.key.clone();
        self.save();
        let n = self.nodes.iter_mut().find(|n| n.id == node).expect("found above");
        n.wires.retain(|w| w.0 != input);
        if let Some(o) = out {
            n.wires.push((input, o));
        }
        if !key.is_empty() {
            self.edits.push(Edit::LaneMap { key, input, out });
        }
        true
    }

    /// Adds a lane to a pass-through: an input or an output when it is routed, else both, wired through.
    pub fn add_lane(&mut self, node: u32, output: bool) -> bool {
        let Some(n) = self.node(node).filter(|n| n.inner) else { return false };
        let (key, routed) = (n.key.clone(), n.routed);
        self.save();
        let n = self.nodes.iter_mut().find(|n| n.id == node).expect("found above");
        if !routed || !output {
            n.ins.push((n.ins.len() + 1).to_string());
        }
        if !routed || output {
            n.outs.push((n.outs.len() + 1).to_string());
        }
        if !routed {
            n.wires.push((n.ins.len() - 1, n.outs.len() - 1));
        }
        if !key.is_empty() {
            let action = if output && routed { "lane.add.outputs" } else { "lane.add.inputs" };
            self.edits.push(Edit::Action { key, action: action.into() });
        }
        true
    }

    /// One of block `node`'s actions from the core's menu: passed on (the core does it and sends the board back).
    pub fn act(&mut self, node: u32, action: &str) -> bool {
        let Some(key) = self.key(node) else { return false };
        self.edits.push(Edit::Action { key, action: action.into() });
        true
    }

    /// The selected blocks take fill colour `color` (None: their kind's again).
    pub fn fill_selected(&mut self, color: Option<u32>) -> bool {
        // (a collapsed group's block has the group's colour)
        let takes = |n: &Node, picked: &BTreeSet<u32>| picked.contains(&n.id) && !n.key.starts_with(STANDIN);
        if !self.nodes.iter().any(|n| takes(n, &self.selected) && n.fill != color) {
            return false;
        }
        self.save();
        let mut keys = vec![];
        for n in self.nodes.iter_mut().filter(|n| takes(n, &self.selected)) {
            n.fill = color;
            if !n.key.is_empty() {
                keys.push(n.key.clone());
            }
        }
        if !keys.is_empty() {
            self.edits.push(Edit::Fill { keys, color });
        }
        true
    }

    // ---- what to pass on ----

    /// The edits made since the last call, oldest first.
    pub fn take_edits(&mut self) -> Vec<Edit> {
        std::mem::take(&mut self.edits)
    }

    /// the block's key in the settings (None: made here, or a collapsed group's block)
    pub(super) fn key(&self, id: u32) -> Option<String> {
        self.node(id).map(|n| n.key.clone()).filter(|k| !k.is_empty() && !k.starts_with(STANDIN))
    }

    /// Pin `p` as the settings know it (a collapsed group's: the pin inside that it stands for).
    fn end(&self, p: Pin) -> Option<End> {
        match self.groups.iter().find(|g| g.standin == Some(p.node)) {
            Some(g) => g.lanes[p.side as usize].get(p.lane)?.clone(),
            None => self.key(p.node).map(|k| (k, p.lane)),
        }
    }

    pub(super) fn ends(&self, l: &Link) -> Option<(End, End)> {
        let pin = |side, (node, lane)| self.end(Pin { node, side, lane });
        Some((pin(Side::Out, l.from)?, pin(Side::In, l.to)?))
    }

    /// the selection has been moved: where its blocks are now (a collapsed group's: its hidden blocks)
    fn moved(&mut self) {
        let mut at: Vec<(String, f32, f32)> = self
            .nodes
            .iter()
            .filter(|n| self.selected.contains(&n.id) && !n.key.is_empty() && !n.key.starts_with(STANDIN))
            .map(|n| (n.key.clone(), n.x, n.y))
            .collect();
        let mut lines = self.bent(|id| self.selected.contains(&id));
        let (blocks, inside) = self.standins_moved();
        at.extend(blocks);
        lines.extend(inside);
        if !at.is_empty() {
            self.edits.push(Edit::Move(at, lines));
        }
    }

    fn undo_once(&mut self) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        self.restore(s);
        true
    }

    pub fn undo(&mut self) -> bool {
        let now = self.snapshot();
        if self.undo_once() {
            self.redo.push(now);
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        self.undo.push(self.snapshot());
        self.restore(s);
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: View = View { pan: (0.0, 0.0), zoom: 1.0 };
    const NO: Mods = Mods { shift: false, ctrl: false, alt: false };

    /// card (0,0) → router (400,0) with two rule outputs; outbound at (800,0)
    fn board() -> (Board, u32, u32, u32) {
        let mut b = Board::default();
        let card = b.add(Kind::Inbound, "Mixed", "7890", (0.0, 0.0), &[], &["target"]);
        let r = b.add(Kind::Router, "IF", "", (400.0, 0.0), &["in"], &["kr", "default"]);
        let out = b.add(Kind::Outbound, "Direct", "", (800.0, 0.0), &["in"], &[]);
        (b, card, r, out)
    }

    fn pin(b: &Board, node: u32, side: Side, lane: usize) -> P {
        b.pin_pos(Pin { node, side, lane }).unwrap()
    }

    #[test]
    fn one_link_per_output_and_no_loops() {
        let (mut b, card, r, out) = board();
        assert!(b.connect((card, 0), (r, 0)).is_some());
        assert!(b.connect((card, 0), (r, 0)).is_none(), "the same link twice");
        assert!(b.connect((r, 0), (r, 0)).is_none(), "to itself");
        assert!(b.connect((r, 5), (out, 0)).is_none(), "no such lane");
        b.connect((card, 0), (out, 0));
        assert_eq!(b.links.len(), 1, "the card's output now leads to the outbound only");
        assert_eq!(b.links[0].to, (out, 0));
    }

    #[test]
    fn hits_pins_then_blocks_then_links() {
        let (mut b, card, r, _) = board();
        b.connect((card, 0), (r, 0));
        assert_eq!(b.hit(pin(&b, card, Side::Out, 0), 1.0), Hit::Pin(Pin { node: card, side: Side::Out, lane: 0 }));
        assert_eq!(b.hit((120.0, 30.0), 1.0), Hit::Node(card));
        let mid = b.line(&b.links[0]).unwrap().at(0.5);
        assert_eq!(b.hit(mid, 1.0), Hit::Link(b.links[0].id));
        assert_eq!(b.hit((300.0, 400.0), 1.0), Hit::Empty);
        // far out the pin's reach is wider in world units
        let p = pin(&b, card, Side::Out, 0);
        assert_eq!(b.hit((p.0 + 30.0, p.1 + 30.0), 1.0), Hit::Empty);
        assert!(matches!(b.hit((p.0 + 30.0, p.1 + 30.0), 0.25), Hit::Pin(_)));
    }

    #[test]
    fn dragging_from_an_output_to_an_input_links_them_and_undoes() {
        let (mut b, card, r, _) = board();
        let mut v = V;
        b.press(pin(&b, card, Side::Out, 0), &v, Button::Left, NO);
        b.drag((300.0, 50.0), &mut v);
        assert!(matches!(b.gesture, Gesture::Wire { over: None, .. }));
        let target = pin(&b, r, Side::In, 0);
        b.drag(target, &mut v);
        assert!(matches!(b.gesture, Gesture::Wire { over: Some(_), .. }));
        b.release(target, &v, NO);
        assert_eq!(b.links.len(), 1);
        assert!(b.undo());
        assert!(b.links.is_empty());
        assert!(b.redo());
        assert_eq!(b.links.len(), 1);
    }

    #[test]
    fn an_input_gives_its_link_back_to_move_it() {
        let (mut b, card, r, out) = board();
        b.connect((card, 0), (r, 0));
        let mut v = V;
        b.press(pin(&b, r, Side::In, 0), &v, Button::Left, NO);
        assert!(b.links.is_empty(), "picked up");
        let to = pin(&b, out, Side::In, 0);
        b.drag(to, &mut v);
        b.release(to, &v, NO);
        assert_eq!(b.links[0].to, (out, 0));
        // one undo brings the old link back
        assert!(b.undo());
        assert_eq!(b.links[0].to, (r, 0));
        // picked up and dropped on nothing: removed (Esc would put it back)
        b.press(pin(&b, r, Side::In, 0), &v, Button::Left, NO);
        b.cancel();
        assert_eq!(b.links.len(), 1);
    }

    #[test]
    fn selecting_moving_and_the_box() {
        let (mut b, card, r, out) = board();
        let mut v = V;
        b.press((100.0, 30.0), &v, Button::Left, NO);
        assert_eq!(b.selected, BTreeSet::from([card]));
        assert_eq!(b.nodes.last().unwrap().id, card, "raised");
        b.drag((150.0, 60.0), &mut v);
        b.release((150.0, 60.0), &v, NO);
        assert_eq!((b.node(card).unwrap().x, b.node(card).unwrap().y), (50.0, 30.0));
        assert!(b.undo());
        assert_eq!(b.node(card).unwrap().x, 0.0);
        // ctrl adds
        b.press((500.0, 30.0), &v, Button::Left, Mods { ctrl: true, ..NO });
        b.release((500.0, 30.0), &v, NO);
        assert_eq!(b.selected, BTreeSet::from([card, r]));
        // a box over the right two
        b.press((380.0, -50.0), &v, Button::Left, NO);
        b.drag((1200.0, 30.0), &mut v);
        assert!(b.selection_box().is_some());
        b.release((1200.0, 30.0), &v, NO);
        assert_eq!(b.selected, BTreeSet::from([r, out]));
        // a click on nothing clears
        b.press((300.0, 600.0), &v, Button::Left, NO);
        b.release((300.0, 600.0), &v, NO);
        assert!(b.selected.is_empty());
    }

    #[test]
    fn deleting_takes_the_links_along() {
        let (mut b, card, r, out) = board();
        b.connect((card, 0), (r, 0));
        b.connect((r, 1), (out, 0));
        b.selected.insert(r);
        assert!(b.delete_selected());
        assert_eq!(b.nodes.len(), 2);
        assert!(b.links.is_empty());
        assert!(b.undo());
        assert_eq!((b.nodes.len(), b.links.len()), (3, 2));
    }

    #[test]
    fn a_link_is_selected_by_clicking_it() {
        let (mut b, card, r, _) = board();
        let id = b.connect((card, 0), (r, 0)).unwrap();
        let mid = b.line(&b.links[0]).unwrap().at(0.5);
        let v = V;
        b.press(mid, &v, Button::Left, NO);
        b.release(mid, &v, NO);
        assert_eq!(b.selected_links, BTreeSet::from([id]));
        assert!(b.delete_selected());
        assert!(b.links.is_empty());
    }

    #[test]
    fn dragging_a_link_moves_its_nearer_end() {
        let (mut b, card, r, out) = board();
        let id = b.connect((card, 0), (r, 0)).unwrap();
        let mut v = V;
        // pressed near the router's end, dragged to the outbound's input: the card now leads there
        let near_in = b.line(&b.links[0]).unwrap().at(0.8);
        b.press(near_in, &v, Button::Left, NO);
        b.drag((near_in.0, near_in.1 + 30.0), &mut v);
        assert!(b.links.is_empty(), "lifted");
        let to = pin(&b, out, Side::In, 0);
        b.drag(to, &mut v);
        b.release(to, &v, NO);
        assert_eq!((b.links[0].from, b.links[0].to), ((card, 0), (out, 0)));
        assert!(b.undo());
        assert_eq!(b.links[0].id, id, "one undo puts the old link back");

        // pressed near the card's end, dropped on the router's second output: the router's rule leads in
        let near_out = b.line(&b.links[0]).unwrap().at(0.2);
        b.press(near_out, &v, Button::Left, NO);
        b.drag((near_out.0, near_out.1 - 30.0), &mut v);
        let to = pin(&b, r, Side::Out, 1);
        // (a router output into the router itself is refused: nothing lands)
        b.drag(to, &mut v);
        assert!(matches!(b.gesture, Gesture::Wire { over: None, .. }));
        b.cancel();
        assert_eq!(b.links[0].id, id, "Esc puts it back");
    }

    #[test]
    fn of_several_links_into_one_input_the_dragged_one_moves() {
        let (mut b, card, r, out) = board();
        let other = b.add(Kind::Inbound, "HTTP", "", (0.0, 300.0), &[], &["target"]);
        b.connect((card, 0), (r, 0));
        b.connect((other, 0), (r, 0));
        let mut v = V;
        // the first link (the card's), not the last
        let p = b.line(&b.links[0]).unwrap().at(0.85);
        assert_eq!(b.hit(p, 1.0), Hit::Link(b.links[0].id));
        b.press(p, &v, Button::Left, NO);
        b.drag((p.0, p.1 + 20.0), &mut v);
        let to = pin(&b, out, Side::In, 0);
        b.drag(to, &mut v);
        b.release(to, &v, NO);
        let mut ends: Vec<_> = b.links.iter().map(|l| (l.from.0, l.to.0)).collect();
        ends.sort();
        assert_eq!(ends, vec![(card, out), (other, r)]);
    }

    #[test]
    fn duplicating_copies_blocks_and_the_links_between_them() {
        let (mut b, card, r, out) = board();
        b.connect((card, 0), (r, 0));
        b.connect((r, 1), (out, 0));
        b.selected = BTreeSet::from([card, r]);
        assert!(b.duplicate_selected());
        assert_eq!(b.nodes.len(), 5);
        // the card→router link is copied, router→outbound is not (the outbound was not copied)
        assert_eq!(b.links.len(), 3);
        let copies: Vec<&Node> = b.nodes.iter().filter(|n| b.selected.contains(&n.id)).collect();
        assert_eq!(copies.len(), 2);
        assert!(copies.iter().all(|n| n.id != card && n.id != r));
        let c = copies.iter().find(|n| n.kind == Kind::Inbound).unwrap();
        assert_eq!((c.x, c.y), (32.0, 32.0));
        assert!(b.undo());
        assert_eq!((b.nodes.len(), b.links.len()), (3, 2));
    }

    #[test]
    fn disconnecting_a_block_keeps_the_others_links() {
        let (mut b, card, r, out) = board();
        let other = b.add(Kind::Inbound, "HTTP", "", (0.0, 300.0), &[], &["target"]);
        b.connect((card, 0), (r, 0));
        b.connect((r, 1), (out, 0));
        b.connect((other, 0), (out, 0));
        b.selected = BTreeSet::from([r]);
        assert!(b.disconnect_selected());
        assert_eq!(b.links.len(), 1);
        assert_eq!(b.links[0].from.0, other);
        assert!(!b.disconnect_selected(), "nothing left to cut");
        assert!(b.undo());
        assert_eq!(b.links.len(), 3);
    }

    #[test]
    fn adding_at_a_point_selects_the_new_block() {
        let (mut b, ..) = board();
        let id = b.add_at(Kind::Router, (100.0, 500.0));
        assert_eq!(b.selected, BTreeSet::from([id]));
        assert_eq!((b.node(id).unwrap().x, b.node(id).unwrap().y), (100.0, 500.0));
        assert!(b.undo());
        assert!(b.node(id).is_none());
    }

    #[test]
    fn the_middle_button_pans() {
        let (mut b, ..) = board();
        let mut v = V;
        b.press((10.0, 10.0), &v, Button::Middle, NO);
        b.drag((40.0, -10.0), &mut v);
        b.release((40.0, -10.0), &v, NO);
        assert_eq!(v.pan, (30.0, -20.0));
    }

    /// the board with keys, as one from the settings
    fn keyed() -> (Board, u32, u32, u32) {
        let (mut b, card, r, out) = board();
        for (n, k) in b.nodes.iter_mut().zip(["card", "r", "out"]) {
            n.key = k.into();
        }
        (b, card, r, out)
    }

    fn end(k: &str, lane: usize) -> End {
        (k.into(), lane)
    }

    #[test]
    fn edits_are_passed_on_by_key() {
        let (mut b, card, r, out) = keyed();
        // a wire drawn: connect
        b.press(pin(&b, card, Side::Out, 0), &V, Button::Left, NO);
        b.drag(pin(&b, r, Side::In, 0), &mut V.clone());
        b.release(pin(&b, r, Side::In, 0), &V, NO);
        assert_eq!(b.take_edits(), vec![Edit::Connect { from: end("card", 0), to: end("r", 0), shape: None }]);
        assert!(b.take_edits().is_empty(), "taken once");
        // a block dragged: where the selection is now
        let at = (r_rect(&b, r).x + 100.0, r_rect(&b, r).y + 20.0);
        b.press(at, &V, Button::Left, NO);
        b.drag((at.0 + 30.0, at.1 + 10.0), &mut V.clone());
        b.release((at.0 + 30.0, at.1 + 10.0), &V, NO);
        assert_eq!(b.take_edits(), vec![Edit::Move(vec![("r".into(), 430.0, 10.0)], vec![])]);
        // a click without a drag moves nothing
        b.press(at, &V, Button::Left, NO);
        b.release(at, &V, NO);
        assert!(b.take_edits().is_empty());
        // the link picked up at its input and dropped on nothing: cut
        b.connect((r, 0), (out, 0));
        b.take_edits();
        b.press(pin(&b, out, Side::In, 0), &V, Button::Left, NO);
        b.drag((2000.0, 2000.0), &mut V.clone());
        b.release((2000.0, 2000.0), &V, NO);
        assert_eq!(b.take_edits(), vec![Edit::Disconnect { from: end("r", 0), to: end("out", 0) }]);
        // put back where it was: nothing
        b.connect((r, 0), (out, 0));
        b.press(pin(&b, out, Side::In, 0), &V, Button::Left, NO);
        b.drag(pin(&b, out, Side::In, 0), &mut V.clone());
        b.release(pin(&b, out, Side::In, 0), &V, NO);
        assert!(b.take_edits().is_empty());
        // deleted: the block, and a selected link apart
        b.selected = BTreeSet::from([card]);
        b.selected_links = BTreeSet::from([b.links.iter().find(|l| l.from.0 == r).unwrap().id]);
        b.delete_selected();
        assert_eq!(
            b.take_edits(),
            vec![Edit::Delete { keys: vec!["card".into()], links: vec![(end("r", 0), end("out", 0))] }]
        );
    }

    #[test]
    fn blocks_made_here_are_not_passed_on() {
        let (mut b, _, r, _) = keyed();
        let new = b.add_at(Kind::Outbound, (0.0, 600.0));
        assert_eq!(b.take_edits(), vec![Edit::Add { kind: Kind::Outbound, at: (0.0, 600.0) }]);
        b.connect((r, 0), (new, 0));
        b.selected = BTreeSet::from([r]);
        b.duplicate_selected();
        let copy = *b.selected.iter().next().unwrap();
        assert_eq!(b.node(copy).unwrap().key, "", "a copy has no key until the core makes it");
        assert_eq!(b.take_edits(), vec![Edit::Duplicate(vec!["r".into()])]);
        // its links to the new block: no key at one end, nothing to pass on
        b.selected = BTreeSet::from([r]);
        b.disconnect_selected();
        assert!(b.take_edits().is_empty());
    }

    fn r_rect(b: &Board, id: u32) -> Rect {
        b.node(id).unwrap().rect()
    }

    #[test]
    fn a_pass_throughs_inside_wire_is_dragged_from_an_input_dot() {
        let mut b = Board::default();
        let p = b.add(Kind::Pass, "lanes", "", (0.0, 0.0), &["1", "2"], &["1", "2"]);
        b.nodes[0].key = "rl".into();
        b.nodes[0].wires = vec![(0, 0)];
        let dot = |b: &Board, side, lane| b.node(p).unwrap().dot(side, lane);
        assert_eq!(b.hit(dot(&b, Side::In, 1), 1.0), Hit::Dot(Pin { node: p, side: Side::In, lane: 1 }));
        // input 1 on to output 0
        b.press(dot(&b, Side::In, 1), &V, Button::Left, NO);
        b.drag(dot(&b, Side::Out, 0), &mut V.clone());
        assert!(matches!(b.gesture, Gesture::Lane { over: Some(0), .. }));
        b.release(dot(&b, Side::Out, 0), &V, NO);
        assert_eq!(b.node(p).unwrap().wires, vec![(0, 0), (1, 0)]);
        assert_eq!(b.take_edits(), vec![Edit::LaneMap { key: "rl".into(), input: 1, out: Some(0) }]);
        // input 0 dropped on nothing: unwired
        b.press(dot(&b, Side::In, 0), &V, Button::Left, NO);
        b.drag((120.0, -300.0), &mut V.clone());
        b.release((120.0, -300.0), &V, NO);
        assert_eq!(b.node(p).unwrap().wires, vec![(1, 0)]);
        assert_eq!(b.take_edits(), vec![Edit::LaneMap { key: "rl".into(), input: 0, out: None }]);
        // a press on the dot without a drag: nothing
        b.press(dot(&b, Side::In, 1), &V, Button::Left, NO);
        b.release(dot(&b, Side::In, 1), &V, NO);
        assert!(b.take_edits().is_empty());
        assert!(b.undo());
        assert_eq!(b.node(p).unwrap().wires, vec![(0, 0), (1, 0)]);
    }

    #[test]
    fn lanes_are_added_together_or_apart_when_routed() {
        let mut b = Board::default();
        let p = b.add(Kind::Pass, "lanes", "", (0.0, 0.0), &["1"], &["1"]);
        b.nodes[0].key = "rl".into();
        assert!(b.add_lane(p, false));
        let n = b.node(p).unwrap();
        assert_eq!((n.ins.len(), n.outs.len(), n.wires.clone()), (2, 2, vec![(1, 1)]));
        b.nodes[0].routed = true;
        b.take_edits();
        assert!(b.add_lane(p, true));
        let n = b.node(p).unwrap();
        assert_eq!((n.ins.len(), n.outs.len()), (2, 3));
        assert_eq!(b.take_edits(), vec![Edit::Action { key: "rl".into(), action: "lane.add.outputs".into() }]);
    }

    #[test]
    fn menu_actions_and_fills_are_passed_on_by_key() {
        let mut b = Board::default();
        let a = b.add(Kind::Outbound, "a", "", (0.0, 0.0), &["in"], &[]);
        let c = b.add(Kind::Outbound, "c", "", (0.0, 200.0), &["in"], &[]);
        let here = b.add(Kind::Outbound, "here", "", (0.0, 400.0), &["in"], &[]);
        b.nodes[0].key = "a".into();
        b.nodes[1].key = "c".into();
        assert!(b.act(a, "latency"));
        assert!(!b.act(here, "latency"));
        b.selected = [a, c, here].into();
        assert!(b.fill_selected(Some(0xe5534b)));
        assert!(!b.fill_selected(Some(0xe5534b)));
        assert_eq!(b.node(here).unwrap().fill, Some(0xe5534b));
        assert_eq!(
            b.take_edits(),
            vec![
                Edit::Action { key: "a".into(), action: "latency".into() },
                Edit::Fill { keys: vec!["a".into(), "c".into()], color: Some(0xe5534b) },
            ]
        );
        assert!(b.undo());
        assert_eq!(b.node(a).unwrap().fill, None);
    }
}
