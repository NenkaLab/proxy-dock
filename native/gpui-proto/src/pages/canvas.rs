//! The node canvas page: GPUI drawing the board of `canvas::board`. The grid, the links, the link being drawn,
//! the traffic and the selection box are painted in one `canvas` element (paths and quads); the blocks are
//! ordinary elements placed and sized by the zoom (text stays sharp at any zoom); far out (under 30%) the
//! blocks are painted as plain boxes instead. Only what is on screen is built. Pointer input goes to the board
//! as screen points; the board decides what was hit.

mod a11y;
mod adding;
mod find;
mod groups;
mod lines;
mod notes;
mod rules;
mod snippets;
mod toolbar;

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui::{
    Anchor, App, AppContext, BorderStyle, Bounds, BoxShadow, Context, CursorStyle, DispatchPhase, Entity, FocusHandle,
    Hitbox, HitboxBehavior, Hsla, IntoElement, KeyBinding, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, PathBuilder, Pixels, Render, Role, ScrollEvent, SharedString, Styled, Subscription,
    WeakEntity, Window, actions, anchored, canvas, deferred, div, point, prelude::*, px, size,
};

use proxydock_core::i18n::tr;

use crate::{
    canvas::{
        self,
        board::{self, Board, Gesture, Hit, Kind, Mods, Node, Side, Status, Tone},
        flow::{self, Flow},
        geom::{Bezier, P, Rect, View},
        walk::Way,
        way::{Lit, wiring},
    },
    curve::Cubic,
    theme::{
        ColorRoles, Theme,
        color::{self, Custom},
        look::Look,
        shape, state, typescale,
    },
    ui::{
        StyledExt, elevation,
        icon::Icon,
        menu::{ContextMenu, MenuEntry},
    },
};

actions!(
    canvas,
    [
        Delete, Duplicate, Undo, Redo, SelectAll, Fit, ZoomIn, ZoomOut, Cancel, NudgeLeft, NudgeRight, NudgeUp,
        NudgeDown, NextBlock, PrevBlock, GoLeft, GoRight, GoUp, GoDown, OpenBlock, BlockMenu, Group, Rename
    ]
);

pub fn bind_keys(cx: &mut App) {
    let c = Some("Canvas");
    cx.bind_keys([
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("backspace", Delete, c),
        KeyBinding::new(secondary!("z"), Undo, c),
        KeyBinding::new(secondary!("y"), Redo, c),
        KeyBinding::new(secondary!("shift-z"), Redo, c),
        KeyBinding::new(secondary!("a"), SelectAll, c),
        KeyBinding::new(secondary!("d"), Duplicate, c),
        KeyBinding::new(secondary!("g"), Group, c),
        KeyBinding::new("f2", Rename, c),
        KeyBinding::new(secondary!("0"), Fit, c),
        KeyBinding::new(secondary!("="), ZoomIn, c),
        KeyBinding::new(secondary!("-"), ZoomOut, c),
        KeyBinding::new("escape", Cancel, c),
        KeyBinding::new("left", NudgeLeft, c),
        KeyBinding::new("right", NudgeRight, c),
        KeyBinding::new("up", NudgeUp, c),
        KeyBinding::new("down", NudgeDown, c),
        KeyBinding::new("pagedown", NextBlock, c),
        KeyBinding::new("pageup", PrevBlock, c),
        KeyBinding::new(secondary!("left"), GoLeft, c),
        KeyBinding::new(secondary!("right"), GoRight, c),
        KeyBinding::new(secondary!("up"), GoUp, c),
        KeyBinding::new(secondary!("down"), GoDown, c),
        KeyBinding::new("enter", OpenBlock, c),
        KeyBinding::new("shift-f10", BlockMenu, c),
        KeyBinding::new("menu", BlockMenu, c),
    ]);
}

/// grid spacing in world units
const GRID: f32 = 24.0;
use board::NEAR;
use canvas::lines::Colored;
/// below this the blocks are plain painted boxes
const FAR: f32 = 0.3;
/// how long a connection's way stays lit
const WAY_FOR: Duration = Duration::from_secs(12);

/// Which board is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// the user's settings
    Mine,
    /// a small made-up board
    Demo,
    /// 960 blocks, to measure
    Big,
}

pub struct CanvasPage {
    board: Board,
    view: View,
    /// where the canvas is in the window (from the last paint)
    bounds: Option<Bounds<Pixels>>,
    hover: Hit,
    focus: FocusHandle,
    /// the open right-click menu, where it was opened (window coordinates)
    menu: Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>,
    /// the corner of the menu that is there
    menu_anchor: Anchor,
    traffic: bool,
    /// what the traffic moves on the links, whether with fins beside them (a setting), and when it last moved
    flow: Flow,
    fins: bool,
    flowed: Instant,
    source: Source,
    /// the user's board as last read (None: not read yet, or it could not be)
    mine: Option<Board>,
    /// why the user's board is not shown, or that it is being read
    note: Option<String>,
    /// the user's board comes from the core (the window was started by ProxyDock), not from the file
    from_core: bool,
    /// whether the core has something to undo, and to redo
    steps: (bool, bool),
    /// the way to the core: the user's board's edits go there, and it sends the board back
    core: Option<crate::panel::link::Sender>,
    /// what is being renamed and the name field
    rename: Option<(groups::RenameTarget, Entity<crate::ui::text_field::TextField>)>,
    rename_closing: bool,
    /// a colour being chosen (`lines`)
    picking: Option<(Entity<crate::ui::color_picker::ColorPicker>, gpui::Subscription)>,
    /// a canvas from the core that came during a gesture or with a menu open (applied when they end)
    pending: Option<serde_json::Value>,
    /// the core's badges on blocks by key (latency or speed: text, tone 0 busy / 1 good / 2 slow / 3 failed), and
    /// how far a round of tests is
    badges: HashMap<String, (String, u8)>,
    progress: String,
    /// a connection's way shown on the board (counted, so an old one's timer leaves a new one alone), whether it
    /// still has to be brought into view, and whether the canvas takes the keyboard when next drawn
    way: Option<Lit>,
    ways: u32,
    bring: u8,
    take_focus: bool,
    /// the core's cards (id, name), and the rule tester while it is open
    cards: Vec<(String, String)>,
    rules: Option<rules::Rules>,
    /// the bar that finds a block, while it is open
    finder: Option<find::Finder>,
    /// what a menu's row opened: the keys go there once the menu has gone
    after_menu: Option<FocusHandle>,
    /// the saved snippets' names
    snippets: Vec<String>,
    /// what the core offers to add
    offer: adding::Offer,
    fitted: bool,
    /// the next block that comes is to be seen: the view fits again
    fit_new: bool,
    // measuring
    render_ms: f32,
    paint_ms: f32,
    frame_ms: f32,
    last_frame: Instant,
    frames: u32,
    fps: u32,
    fps_since: Instant,
    shown: usize,
    /// the notes on the user's board, and the minimap
    notes: notes::Notes,
    /// whole boards kept under a name (with the core only)
    profiles: Option<Entity<super::profiles::ProfilesView>>,
}

impl CanvasPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut page = Self::empty(cx);
        page.read_mine(cx);
        page
    }

    /// The page before any board is read.
    fn empty(cx: &mut Context<Self>) -> Self {
        Self {
            board: Board::default(),
            view: View::default(),
            bounds: None,
            hover: Hit::Empty,
            focus: cx.focus_handle().tab_stop(true),
            menu: None,
            menu_anchor: Anchor::TopLeft,
            traffic: true,
            flow: Flow::default(),
            fins: true,
            flowed: Instant::now(),
            source: Source::Mine,
            mine: None,
            note: None,
            from_core: false,
            steps: (false, false),
            core: None,
            rename: None,
            rename_closing: false,
            picking: None,
            pending: None,
            badges: HashMap::new(),
            progress: String::new(),
            way: None,
            ways: 0,
            bring: 0,
            take_focus: false,
            cards: Vec::new(),
            rules: None,
            finder: None,
            after_menu: None,
            snippets: Vec::new(),
            offer: Default::default(),
            fitted: false,
            fit_new: false,
            render_ms: 0.0,
            paint_ms: 0.0,
            frame_ms: 0.0,
            last_frame: Instant::now(),
            frames: 0,
            fps: 0,
            fps_since: Instant::now(),
            shown: 0,
            notes: notes::Notes::default(),
            profiles: None,
        }
    }

    /// The canvas the core sent (on start and after every change): it replaces the user's board; the view
    /// stays where it is unless this is the first.
    pub fn core_canvas(&mut self, canvas: &serde_json::Value, cx: &mut Context<Self>) {
        // (not under a drag or an open menu: it comes when they end)
        if self.board.gesture != Gesture::Idle || self.menu.is_some() {
            self.pending = Some(canvas.clone());
            return;
        }
        self.set_notes(canvas, cx);
        let first = !self.from_core;
        self.from_core = true;
        self.note = None;
        self.mine = Some(canvas::real::from_json(canvas));
        if self.source == Source::Mine {
            let more = self.mine.as_ref().is_some_and(|m| m.nodes.len() > self.board.nodes.len());
            let came = more && std::mem::take(&mut self.fit_new);
            let fitted = self.fitted && !first && !came;
            // (what was selected stays selected: blocks by key, links by their ends)
            let keys = |b: &Board, ids: &std::collections::BTreeSet<u32>| -> Vec<String> {
                b.nodes.iter().filter(|n| ids.contains(&n.id) && !n.key.is_empty()).map(|n| n.key.clone()).collect()
            };
            let picked = keys(&self.board, &self.board.selected);
            let key_of = |b: &Board, id: u32| b.node(id).map(|n| n.key.clone()).unwrap_or_default();
            let picked_links: Vec<_> = self
                .board
                .links
                .iter()
                .filter(|l| self.board.selected_links.contains(&l.id))
                .map(|l| (key_of(&self.board, l.from.0), l.from.1, key_of(&self.board, l.to.0), l.to.1))
                .collect();
            let way = self.way.take();
            let (flow, old) = (std::mem::take(&mut self.flow), std::mem::take(&mut self.board));
            self.show(Source::Mine);
            // (its links' numbers mean nothing on a board wired otherwise)
            self.way = way.filter(|_| wiring(&old) == wiring(&self.board));
            if let Some(way) = &mut self.way {
                way.follow(&self.board);
            }
            self.flow = flow.moved(&old, &self.board);
            self.fitted = fitted;
            self.board.selected = self.board.nodes.iter().filter(|n| picked.contains(&n.key)).map(|n| n.id).collect();
            self.board.selected_links = self
                .board
                .links
                .iter()
                .filter(|l| {
                    picked_links.contains(&(
                        key_of(&self.board, l.from.0),
                        l.from.1,
                        key_of(&self.board, l.to.0),
                        l.to.1,
                    ))
                })
                .map(|l| l.id)
                .collect();
        }
    }

    /// One card started, stopped or failed (ev "card"): its block shows it, also on a board that waits for a drag.
    pub fn core_card(&mut self, card: &serde_json::Value, cx: &mut Context<Self>) {
        let (id, state) = (card["id"].as_str().unwrap_or(""), card["state"].as_str().unwrap_or(""));
        for n in self.pending.iter_mut().filter_map(|c| c["nodes"].as_array_mut()).flatten() {
            if n["key"] == id {
                n["state"] = state.into();
            }
        }
        let shown = (self.source == Source::Mine).then_some(&mut self.board);
        for n in self.mine.iter_mut().chain(shown).flat_map(|b| &mut b.nodes) {
            if n.key == id {
                n.status = canvas::real::status(state);
            }
        }
        cx.notify();
    }

    /// Lights the way a connection took (the numbers of its links, ev "route") for a while. False: it is not on
    /// the board.
    pub fn show_way(&mut self, wires: impl IntoIterator<Item = usize>, cx: &mut Context<Self>) -> bool {
        if !self.light(wires) {
            return false;
        }
        self.take_focus = true;
        let this_one = self.ways;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WAY_FOR).await;
            let _ = this.update(cx, |p, cx| {
                if p.ways == this_one {
                    p.end_way(cx);
                }
            });
        })
        .detach();
        cx.notify();
        true
    }

    /// Lights a way and brings it into view, until another one or `end_way`. False: it is not on the board.
    fn light(&mut self, wires: impl IntoIterator<Item = usize>) -> bool {
        if self.source != Source::Mine {
            self.show(Source::Mine);
        }
        self.ways += 1;
        self.way = Lit::new(wires.into_iter().collect(), &self.board);
        if self.way.is_none() {
            return false;
        }
        self.board.selected.clear();
        self.board.selected_links.clear();
        // (a frame later: what covers the canvas has its new size by then)
        self.bring = 2;
        true
    }

    fn end_way(&mut self, cx: &mut Context<Self>) {
        if let Some(way) = &mut self.way {
            way.leave();
            cx.notify();
        }
    }

    /// Moves the view so that all of the way shows, over the toolbar, if it does not already.
    fn bring_way(&mut self) {
        let Some(way) = &self.way else { return };
        let rects = self.board.nodes.iter().filter(|n| way.nodes().contains(&n.id)).map(Node::rect);
        let Some(r) = rects.reduce(|a, b| a.union(&b)) else { return };
        let ((w, h), s) = (self.open_part(), self.view.rect_to_screen(&r));
        let seen = s.x >= 0.0 && s.y >= 0.0 && s.x + s.w <= w && s.y + s.h <= h;
        if !seen || self.view.zoom < NEAR {
            self.view = View::fit(&r, (w, h), 48.0);
        }
    }

    /// The core's latency / speed badges (ev "latency"); they stay over board changes, by block key.
    pub fn core_latency(&mut self, v: &serde_json::Value) {
        self.badges = v["badges"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, x)| (k.clone(), (x[0].as_str().unwrap_or("").to_string(), x[1].as_u64().unwrap_or(0) as u8)))
            .collect();
        self.progress = v["progress"].as_str().unwrap_or("").to_string();
    }

    /// Whether the core has a step to undo and to redo (ev "undo", and in its hello).
    pub fn core_steps(&mut self, v: &serde_json::Value) {
        self.steps = (v["undo"] == true, v["redo"] == true);
    }

    /// The core's traffic on the links (ev "flow", each second while there is some).
    pub fn core_flow(&mut self, v: &serde_json::Value) {
        if self.source != Source::Mine {
            return;
        }
        let list = |k: &str| -> Vec<f32> {
            v[k].as_array().into_iter().flatten().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect()
        };
        self.flow.take(&self.board, &list("up"), &list("down"), &list("conns"));
    }

    /// Settings > Display > "Flow fins".
    pub fn set_fins(&mut self, on: bool) {
        self.fins = on;
    }

    pub fn attach_core(&mut self, core: crate::panel::link::Sender) {
        self.core = Some(core);
    }

    /// Asks the core for block or group `key`'s editor (it opens with the form the core sends).
    pub fn attach_profiles(&mut self, profiles: Entity<super::profiles::ProfilesView>) {
        self.profiles = Some(profiles);
    }

    fn open_editor(&mut self, key: &str) -> bool {
        if let Some(core) = self.core.as_ref().filter(|_| self.on_core()) {
            core.send(&serde_json::json!({"cmd": "edit_open", "id": key}));
        }
        false
    }

    /// the board shown is the user's, kept by the core: its edits are the core's to do (and to undo)
    fn on_core(&self) -> bool {
        self.core.is_some() && self.from_core && self.source == Source::Mine
    }

    /// Passes the board's new edits on to the core (the user's board from the core only; others stay here).
    fn flush(&mut self) {
        let edits = self.board.take_edits();
        if !self.on_core() {
            return;
        }
        if let Some(core) = &self.core {
            for v in edits.iter().filter_map(canvas::real::command) {
                core.send(&v);
            }
        }
    }

    /// Undo here, or the core's undo for its board (it sends the board back).
    fn undo(&mut self) -> bool {
        if self.on_core() {
            self.core.as_ref().inspect(|c| c.send(&serde_json::json!({"cmd": "undo"})));
            return true;
        }
        self.board.undo()
    }

    fn redo(&mut self) -> bool {
        if self.on_core() {
            self.core.as_ref().inspect(|c| c.send(&serde_json::json!({"cmd": "redo"})));
            return true;
        }
        self.board.redo()
    }

    fn can_undo(&self) -> bool {
        if self.on_core() { self.steps.0 } else { self.board.can_undo() }
    }

    fn can_redo(&self) -> bool {
        if self.on_core() { self.steps.1 } else { self.board.can_redo() }
    }

    /// Reads the user's settings on the background pool and shows them when they come (if still asked for).
    fn read_mine(&mut self, cx: &mut Context<Self>) {
        if self.from_core || std::env::var_os(crate::panel::link::ENV).is_some() {
            // (the core sends it; until it has, nothing is read)
            return;
        }
        self.note = Some(tr("Reading the settings…"));
        let job = cx.background_spawn(async { canvas::real::load() });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |p, cx| {
                match result {
                    Ok(b) => {
                        p.note = None;
                        p.mine = Some(b);
                    }
                    Err(e) => {
                        p.note = Some(e);
                        p.mine = None;
                    }
                }
                if p.source == Source::Mine {
                    p.show(Source::Mine);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Shows a board (the user's falls back to the made-up one when it could not be read).
    fn show(&mut self, source: Source) {
        self.source = source;
        self.board = match source {
            Source::Mine => self.mine.clone().unwrap_or_else(canvas::real::sample),
            Source::Demo => canvas::real::sample(),
            Source::Big => canvas::stress(160),
        };
        self.flow = Flow::of(&self.board);
        self.menu = None;
        self.way = None;
        self.hover = Hit::Empty;
        self.fitted = false;
    }

    fn size(&self) -> P {
        self.bounds.map_or((800.0, 600.0), |b| (f32::from(b.size.width), f32::from(b.size.height)))
    }

    fn local(&self, p: gpui::Point<Pixels>) -> P {
        let o = self.bounds.map_or(point(px(0.), px(0.)), |b| b.origin);
        (f32::from(p.x - o.x), f32::from(p.y - o.y))
    }

    /// The whole board into the part of the canvas that nothing covers.
    fn fit(&mut self) {
        if let Some(b) = self.board.bounds() {
            self.view = View::fit(&b, self.open_part(), 48.0);
        }
    }

    fn zoom_by(&mut self, factor: f32) {
        let (w, h) = self.size();
        self.view.zoom_at(factor, (w / 2.0, h / 2.0));
    }

    /// Brings `r` (world) to the middle of the view.
    fn center(&mut self, r: &Rect) {
        let (w, h) = self.size();
        let z = self.view.zoom;
        self.view.pan = (w / 2.0 - (r.x + r.w / 2.0) * z, h / 2.0 - (r.y + r.h / 2.0) * z);
    }

    /// Selects the block behind `key` and brings it to the middle of the view.
    fn go_to(&mut self, key: &str) -> bool {
        let Some(n) = self.board.nodes.iter().find(|n| n.key == key) else { return false };
        let (id, r) = (n.id, n.rect());
        self.center(&r);
        self.board.selected = [id].into();
        self.board.selected_links.clear();
        true
    }

    // ---- the right-click menu ----

    /// The menu for what is under the pointer: a block (selected first if it was not), a link, or empty space.
    fn open_menu(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.board.cancel();
        let hit = self.board.hit(self.view.to_world(self.local(e.position)), self.view.zoom);
        self.open_menu_for(hit, e.position, window, cx);
    }

    /// The menu for `hit`, opened at `at` (window coordinates).
    fn open_menu_for(&mut self, hit: Hit, at: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let w = self.view.to_world(self.local(at));
        let page = cx.entity().downgrade();
        // a group: its header, or its block while collapsed
        let group = match hit {
            Hit::Group(i) => Some(i),
            Hit::Node(id) | Hit::Pin(board::Pin { node: id, .. }) => {
                self.board.groups.iter().position(|g| g.standin == Some(id))
            }
            _ => None,
        };
        let entries = match hit {
            _ if group.is_some() => {
                let i = group.expect("matched");
                let g = &self.board.groups[i];
                let (key, collapsed, color) = (g.key.clone(), g.collapsed, g.color);
                match g.standin {
                    Some(s) => self.board.selected = [s].into(),
                    None => self.board.select_group(i, false),
                }
                self.board.selected_group = Some(i);
                groups::menu(i, &key, collapsed, color, self.on_core(), page.clone())
            }
            Hit::Node(id)
            | Hit::Fold(id)
            | Hit::Pin(board::Pin { node: id, .. })
            | Hit::Dot(board::Pin { node: id, .. })
            | Hit::OutDot(board::Pin { node: id, .. }) => {
                if !self.board.selected.contains(&id) {
                    self.board.selected = [id].into();
                }
                self.board.selected_links.clear();
                // the user's board: the core's menu for the block
                if let Some(n) = self.board.node(id).filter(|n| n.menu.is_some() && self.on_core()) {
                    let m = n.menu.as_ref().expect("filtered");
                    let tail = m.tail;
                    let mut entries = core_menu(n, m, self.board.selected.len(), at, page.clone());
                    if tail {
                        // (between Duplicate and Delete)
                        entries.insert(entries.len() - 1, self.snippet_entry(cx));
                        if self.board.selected.len() == 1 && self.board.renaming(id).is_some() {
                            let page = page.clone();
                            let rename = move |window: &mut Window, cx: &mut App| {
                                let _ = page.update(cx, |p, cx| p.rename_selected(window, cx));
                            };
                            entries.insert(
                                entries.len() - 1,
                                MenuEntry::item(tr("Rename"), rename).icon("edit").shortcut("F2"),
                            );
                        }
                    }
                    entries
                } else {
                    let linked = self
                        .board
                        .links
                        .iter()
                        .any(|l| self.board.selected.contains(&l.from.0) || self.board.selected.contains(&l.to.0));
                    // a pass-through: its lanes (one kind of lane, or inputs and outputs apart when routed)
                    let lanes = match self.board.node(id) {
                        Some(n) if n.inner && n.routed => vec![
                            MenuEntry::item(tr("Add a lane"), act(page.clone(), move |p| p.board.add_lane(id, false)))
                                .icon("login"),
                            MenuEntry::item(
                                tr("Add an output lane"),
                                act(page.clone(), move |p| p.board.add_lane(id, true)),
                            )
                            .icon("logout"),
                            MenuEntry::Separator,
                        ],
                        Some(n) if n.inner => vec![
                            MenuEntry::item(tr("Add a lane"), act(page.clone(), move |p| p.board.add_lane(id, false)))
                                .icon("add"),
                            MenuEntry::Separator,
                        ],
                        _ => vec![],
                    };
                    lanes
                        .into_iter()
                        .chain([
                            MenuEntry::item(tr("Duplicate"), act(page.clone(), |p| p.board.duplicate_selected()))
                                .icon("content_copy")
                                .shortcut("Ctrl+D"),
                            MenuEntry::item(
                                tr("Disconnect all links"),
                                act(page.clone(), |p| p.board.disconnect_selected()),
                            )
                            .icon("close")
                            .disabled(!linked),
                            MenuEntry::Separator,
                            MenuEntry::item(tr("Delete"), act(page.clone(), |p| p.board.delete_selected()))
                                .icon("delete")
                                .shortcut("Delete")
                                .danger(),
                        ])
                        .collect()
                }
            }
            Hit::Link(id) => {
                self.board.selected.clear();
                self.board.selected_links = [id].into();
                vec![
                    MenuEntry::item(tr("Delete the link"), act(page.clone(), |p| p.board.delete_selected()))
                        .icon("delete")
                        .shortcut("Delete")
                        .danger(),
                ]
            }
            Hit::Empty | Hit::Group(_) => {
                let mut entries = self.add_entries(w, cx);
                if !self.on_core() {
                    // (an example's few blocks in a menu of their own)
                    entries = vec![MenuEntry::submenu(tr("Add a block"), entries).icon("add")];
                }
                entries.push(MenuEntry::Separator);
                entries.extend(self.look_entries(cx));
                entries.extend([
                    MenuEntry::item(tr("Test rules"), {
                        let page = page.clone();
                        move |window: &mut Window, cx: &mut App| {
                            let _ = page.update(cx, |p, cx| p.open_rules(window, cx));
                        }
                    })
                    .icon("alt_route")
                    .disabled(!self.on_core()),
                    MenuEntry::Separator,
                    MenuEntry::item(
                        tr("Fit"),
                        act(page.clone(), |p| {
                            p.fit();
                            true
                        }),
                    )
                    .icon("unfold_more")
                    .shortcut("Ctrl+0"),
                    MenuEntry::item(
                        tr("Select all"),
                        act(page.clone(), |p| {
                            p.board.select_all();
                            true
                        }),
                    )
                    .shortcut("Ctrl+A")
                    .disabled(self.board.nodes.is_empty()),
                    MenuEntry::Separator,
                    MenuEntry::item(tr("Undo"), act(page.clone(), |p| p.undo()))
                        .icon("undo")
                        .shortcut("Ctrl+Z")
                        .disabled(!self.can_undo()),
                    MenuEntry::item(tr("Redo"), act(page.clone(), |p| p.redo()))
                        .icon("redo")
                        .shortcut("Ctrl+Y")
                        .disabled(!self.can_redo()),
                ]);
                if let Some(p) = self.profiles.as_ref().filter(|_| self.on_core()) {
                    entries.push(MenuEntry::Separator);
                    let list = p.update(cx, |p, cx| p.entries(cx));
                    entries.push(MenuEntry::submenu(tr("Profiles"), list).icon("folder_open"));
                    entries.extend(self.snippet_delete_menu(cx));
                }
                entries
            }
        };
        self.show_menu(entries, at, Anchor::TopLeft, window, cx);
    }

    /// Opens a menu with its corner `anchor` at `at` (window coordinates).
    fn show_menu(
        &mut self,
        entries: Vec<MenuEntry>,
        at: gpui::Point<Pixels>,
        anchor: Anchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = cx.new(|cx| ContextMenu::new(entries, window, cx));
        let sub = cx.subscribe_in(&menu, window, |this, _, _: &gpui::DismissEvent, window, cx| {
            this.menu = None;
            this.flush();
            if let Some(c) = this.pending.take() {
                this.core_canvas(&c, cx);
            }
            // (a question the menu opened has the keyboard)
            if let Some(field) = this.after_menu.take() {
                window.focus(&field, cx);
            } else if !this.profiles.as_ref().is_some_and(|p| p.read(cx).asking()) {
                window.focus(&this.focus, cx);
            }
            cx.notify();
        });
        self.menu = Some((menu, at, sub));
        self.menu_anchor = anchor;
        cx.notify();
    }

    /// The keys go to `field`, also when a menu that is closing opened it (a menu gives them back when it has gone).
    fn take_keys(&mut self, field: FocusHandle, window: &mut Window, cx: &mut Context<Self>) {
        self.after_menu = self.menu.is_some().then(|| field.clone());
        window.focus(&field, cx);
    }

    /// How high the canvas's own bars reach from its lower edge.
    pub fn bars(&self) -> f32 {
        if self.finder.as_ref().is_some_and(|f| !f.closing) { find::TOP } else { rules::BELOW - 16.0 }
    }

    /// Measures the selected blocks' latency, or (none selected) every one's.
    fn test_latency(&mut self) {
        let keys: Vec<&str> =
            self.board.selected.iter().filter_map(|&id| Some(self.board.node(id)?.key.as_str())).collect();
        self.send(serde_json::json!({"cmd": "latency", "keys": keys}));
    }

    /// Rows for finding a block and for measuring (the canvas's menu and the folded toolbar's).
    fn look_entries(&self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let page = cx.entity().downgrade();
        let find = {
            let page = page.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = page.update(cx, |p, cx| p.search(window, cx));
            }
        };
        let busy = !self.progress.is_empty();
        let latency = if busy { self.progress.clone() } else { tr("Test latency") };
        vec![
            MenuEntry::item(adding::short(&tr("Find a block (Ctrl+F)")), find)
                .icon("search")
                .shortcut("Ctrl+F")
                .disabled(self.board.nodes.is_empty()),
            MenuEntry::item(
                latency,
                act(page, |p| {
                    p.test_latency();
                    false
                }),
            )
            .icon("network_check")
            .disabled(busy || !self.on_core()),
        ]
    }

    // ---- pointer ----

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if e.button != MouseButton::Middle && !self.testing_rules() {
            self.end_way(cx);
        }
        if e.button == MouseButton::Right {
            self.open_menu(e, window, cx);
            return;
        }
        // a block double-clicked on the user's board: the core opens its editor
        if e.button == MouseButton::Left && e.click_count == 2 && self.on_core() {
            let w = self.view.to_world(self.local(e.position));
            if let Hit::Node(id) = self.board.hit(w, self.view.zoom) {
                self.board.cancel();
                // (a collapsed group's block: the group opens; a port or a lane's name: its rename box)
                if let Some(it) = self.board.renaming_at(id, w) {
                    self.open_rename_key(it, window, cx);
                    return;
                }
                self.open_block(id);
                cx.notify();
                return;
            }
        }
        // an output's colour dot: its palette
        if e.button == MouseButton::Left
            && self.on_core()
            && let Hit::OutDot(p) = self.board.hit(self.view.to_world(self.local(e.position)), self.view.zoom)
        {
            self.board.selected = [p.node].into();
            self.board.selected_links.clear();
            self.open_out_colors(p.node, p.lane, e.position, window, cx);
            return;
        }
        let button = match e.button {
            MouseButton::Left => board::Button::Left,
            MouseButton::Middle => board::Button::Middle,
            MouseButton::Right => board::Button::Right,
            _ => return,
        };
        self.board.press(self.local(e.position), &self.view, button, mods(&e.modifiers));
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let s = self.local(e.position);
        // (a note held by its strip, or the minimap)
        if self.notes_pointer_moved(s, e.pressed_button == Some(MouseButton::Left)) {
            cx.notify();
            return;
        }
        if self.board.gesture != Gesture::Idle {
            if e.pressed_button.is_none() {
                // the button came up where we did not see it
                self.board.release(s, &self.view, mods(&e.modifiers));
            } else {
                self.board.drag(s, &mut self.view);
            }
            cx.notify();
        } else {
            let hit = self.board.hit(self.view.to_world(s), self.view.zoom);
            if hit != self.hover {
                self.hover = hit;
                cx.notify();
            }
        }
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.notes_pointer_up(self.local(e.position)) {
            cx.notify();
            return;
        }
        if self.board.gesture != Gesture::Idle {
            self.board.release(self.local(e.position), &self.view, mods(&e.modifiers));
            self.flush();
            if let Some(c) = self.pending.take() {
                self.core_canvas(&c, cx);
            }
            cx.notify();
        }
    }

    fn scroll(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        // the wheel zooms at the cursor (as the Slint canvas); a pixel of scroll = 0.25%
        let dy = f32::from(e.delta.pixel_delta(px(20.)).y);
        self.view.zoom_at((dy * 0.0025).exp(), self.local(e.position));
        cx.notify();
    }

    fn cursor(&self) -> CursorStyle {
        match (&self.board.gesture, self.hover) {
            (Gesture::Pan { .. }, _) | (Gesture::Move { .. }, _) => CursorStyle::ClosedHand,
            (Gesture::Wire { .. } | Gesture::Lane { .. }, _) | (_, Hit::Pin(_)) => CursorStyle::Crosshair,
            (_, Hit::Dot(p)) if p.side == Side::In => CursorStyle::Crosshair,
            (_, Hit::Link(_) | Hit::Group(_)) => CursorStyle::OpenHand,
            (_, Hit::Fold(_) | Hit::OutDot(_)) => CursorStyle::PointingHand,
            _ => CursorStyle::Arrow,
        }
    }
}

/// The colours a block can take ("Block colour", as the Slint window's palette)
const PALETTE: [(u32, &str); 10] = [
    (0xe5534b, "Red"),
    (0xe8912d, "Orange"),
    (0xd9b92f, "Yellow"),
    (0x57ab5a, "Green"),
    (0x39c5bb, "Teal"),
    (0x4f8ef7, "Blue"),
    (0x7c6cf2, "Indigo"),
    (0xb76de0, "Purple"),
    (0xe26ba5, "Pink"),
    (0x9aa0a6, "Gray"),
];

/// the icon for one of the core's block actions
fn action_icon(action: &str) -> Option<&'static str> {
    Some(match action {
        "edit" => "edit",
        "copy" | "duplicate" => "content_copy",
        "pac" => "description",
        "pc" => "devices",
        "pc.restore" => "history",
        "pc.off" => "power_settings_new",
        "disconnect" | "cut" => "close",
        "lane.add.inputs" => "login",
        "lane.add.outputs" => "logout",
        "lane.mode.straight" | "lane.mode.routed" => "swap_horiz",
        "latency" => "network_check",
        "speed" => "speed",
        "exit_ip" => "info",
        "wireless.repair" => "sync",
        a if a.starts_with("wireless.partner.") => "open_in_new",
        _ => return None,
    })
}

/// A block's right-click menu as the core sent it: its actions go back to the core (`node_action`), which
/// sends the board back; colour, duplicate and delete work on the selection here and pass on as edits.
fn core_menu(
    n: &Node,
    m: &board::CoreMenu,
    selected: usize,
    at: gpui::Point<Pixels>,
    page: WeakEntity<CanvasPage>,
) -> Vec<MenuEntry> {
    use proxydock_core::i18n::tr;
    let (id, running, fill) = (n.id, n.status == Status::Running, n.fill);
    let core = |action: String| act(page.clone(), move |p| p.board.act(id, &action));
    let mut out = vec![];
    for e in &m.head {
        let a = e.action.clone();
        let item = match a.as_str() {
            // the selected blocks in a new group (two or more)
            "group.make" => MenuEntry::item(e.title.clone(), act(page.clone(), |p| p.board.group_selected()))
                .icon("folder_open")
                .disabled(selected < 2),
            // Run / Stop by the card's state now
            "toggle" => MenuEntry::item(tr(if running { "Stop" } else { "Run" }), core(a)).icon(if running {
                "stop_circle"
            } else {
                "play_arrow"
            }),
            "fill" => {
                let pick = |color: Option<u32>| act(page.clone(), move |p| p.board.fill_selected(color));
                let of = |p: &CanvasPage| {
                    let chosen = p.board.nodes.iter().filter(|n| p.board.selected.contains(&n.id) && !n.key.is_empty());
                    let keys: Vec<_> = chosen.map(|n| n.key.clone()).collect();
                    (!keys.is_empty()).then_some(Colored::Fill(keys))
                };
                let colours = lines::choices("Default", fill, pick, Some(lines::custom("Block colour", of, &page)));
                MenuEntry::submenu(e.title.clone(), colours).icon("palette")
            }
            // a group's port
            "delete" => MenuEntry::item(e.title.clone(), act(page.clone(), |p| p.board.delete_selected()))
                .icon("delete")
                .shortcut("Delete")
                .danger(),
            // a wireless half: its other half, in the middle of the view
            a if a.starts_with("wireless.partner.") => {
                let out_half = a.ends_with(".out");
                let item = MenuEntry::item(
                    e.title.clone(),
                    act(page.clone(), move |p| {
                        let Some(key) = p.board.node(id).map(|n| n.key.clone()) else { return false };
                        let bid = key.strip_suffix("/out").unwrap_or(&key);
                        let partner = if out_half { format!("{bid}/out") } else { bid.to_string() };
                        p.go_to(&partner)
                    }),
                );
                item.icon("open_in_new")
            }
            _ => {
                let item = MenuEntry::item(e.title.clone(), core(a.clone()));
                match action_icon(&a) {
                    Some(i) => item.icon(i),
                    None => item,
                }
            }
        };
        out.push(item);
        if e.action == "toggle" {
            out.extend(lines::card_entries(n, &page));
        }
        if e.action == "fill" {
            out.extend(lines::entries(n, at, &page));
        }
    }
    // (a block without a fill of its own: a group's port)
    if !m.head.iter().any(|e| e.action == "fill") {
        out.extend(lines::entries(n, at, &page));
    }
    if !m.sub.is_empty() {
        // a group's members (the one in use checked), or the lanes to remove
        let members = m.sub.iter().any(|e| e.action.starts_with("member."));
        let sub = m
            .sub
            .iter()
            .map(|e| {
                let item = MenuEntry::item(e.title.clone(), core(e.action.clone()));
                if members { item.checked(e.checked) } else { item }
            })
            .collect();
        out.push(MenuEntry::submenu(m.sub_title.clone(), sub).icon(if members { "account_tree" } else { "remove" }));
    }
    if m.cut {
        out.push(MenuEntry::Separator);
        out.push(MenuEntry::item(tr("Disconnect all links"), core("cut".into())).icon("close"));
    }
    if m.tail {
        out.push(MenuEntry::Separator);
        out.push(
            MenuEntry::item(tr("Duplicate"), act(page.clone(), |p| p.board.duplicate_selected()))
                .icon("content_copy")
                .shortcut("Ctrl+D"),
        );
        out.push(
            MenuEntry::item(tr("Delete"), act(page.clone(), |p| p.board.delete_selected()))
                .icon("delete")
                .shortcut("Delete")
                .danger(),
        );
    }
    out
}

/// A menu action that changes the page (`f` says whether anything changed; the page redraws either way).
fn act(page: WeakEntity<CanvasPage>, f: impl Fn(&mut CanvasPage) -> bool + 'static) -> impl Fn(&mut Window, &mut App) {
    move |_, cx| {
        let _ = page.update(cx, |p, cx| {
            f(p);
            cx.notify();
        });
    }
}

fn mods(m: &Modifiers) -> Mods {
    Mods { shift: m.shift, ctrl: if cfg!(target_os = "macos") { m.platform } else { m.control } }
}

/// How a block is coloured. Its surface and text: the theme's, or with a fill colour of its own (the core's
/// "Block colour") that colour's container and on-container tones. Its kind's icon badge: the kind's container, or
/// its own colour (the card's link colour, else the fill) as the accent tone.
struct BlockColors {
    icon: &'static str,
    surface: Hsla,
    surface_selected: Hsla,
    title: Hsla,
    text: Hsla,
    badge: Hsla,
    on_badge: Hsla,
}

fn block_colors(n: &Node, c: &ColorRoles, tints: &HashMap<u32, Custom>) -> BlockColors {
    let (icon, badge, on_badge) = match n.kind {
        Kind::Inbound => ("login", c.primary_container, c.on_primary_container),
        Kind::Router => ("alt_route", c.tertiary_container, c.on_tertiary_container),
        Kind::Outbound => ("dns", c.secondary_container, c.on_secondary_container),
        Kind::Pass => ("swap_horiz", c.surface_container_highest, c.on_surface_variant),
        Kind::Pc => ("devices", c.primary_container, c.on_primary_container),
        Kind::Group => ("folder_open", c.surface_container_highest, c.on_surface_variant),
    };
    let fill = n.fill.and_then(|k| tints.get(&k));
    let (badge, on_badge) = match (n.color.and_then(|k| tints.get(&k)), fill) {
        (Some(t), _) if fill.is_none() => (t.container, t.on_container),
        (Some(t), _) | (None, Some(t)) => (t.accent, t.on_accent),
        (None, None) => (badge, on_badge),
    };
    match fill {
        Some(t) => BlockColors {
            icon,
            surface: t.container,
            surface_selected: crate::ui::layered(t.container, t.on_container, state::HOVER),
            title: t.on_container,
            text: t.on_container.opacity(0.8),
            badge,
            on_badge,
        },
        None => BlockColors {
            icon,
            surface: c.surface_container_high,
            surface_selected: c.surface_container_highest,
            title: c.on_surface,
            text: c.on_surface_variant,
            badge,
            on_badge,
        },
    }
}

/// a latency / speed badge's container and text: being tested, good, slow, failed
fn badge_colors(tone: u8, c: &ColorRoles) -> (Hsla, Hsla) {
    match tone {
        1 => (c.primary_container, c.on_primary_container),
        2 => (c.tertiary_container, c.on_tertiary_container),
        3 => (c.error_container, c.on_error_container),
        _ => (c.surface_container_highest, c.on_surface_variant),
    }
}

/// an info line's colour by its tone, `text` being the block's own text colour
/// the speed on a block with no traffic
const IDLE_RATE: f32 = 0.65;

/// How fast traffic passes each block, and the font for it (figures all as wide: it changes each second).
struct Speeds {
    passing: HashMap<u32, f32>,
    font: SharedString,
}

fn tone_color(t: Tone, c: &ColorRoles, text: Hsla) -> Hsla {
    match t {
        Tone::Normal => text,
        Tone::Warn => c.error,
        Tone::Muted => text.opacity(0.65),
        Tone::Via => c.primary,
        Tone::On => c.tertiary,
    }
}

fn status_color(s: Status, c: &ColorRoles) -> Hsla {
    match s {
        Status::Running => c.primary,
        Status::Stopped => c.outline,
        Status::Error => c.error,
        Status::Unknown => gpui::transparent_black(),
    }
}

/// a fin's outline in canvas pixels: its first point and the curves from it
type Fin = (P, Vec<Cubic>);

/// What the paint step draws, worked out in `render`.
struct Scene {
    grid: Option<(f32, P)>,
    grid_color: Hsla,
    /// the open groups' boxes, under everything else
    groups: Vec<groups::GroupBox>,
    /// (curve in canvas pixels, colour, width, dashed: several colours meet)
    links: Vec<(Bezier, Hsla, f32, bool)>,
    /// under each link's line: its fins (outline, where from, colour)
    fins: Vec<(usize, Vec<Fin>, Hsla)>,
    /// new connections, on the lines
    dots: Vec<P>,
    dot_r: f32,
    dot_color: Hsla,
    /// something of the traffic moves on
    flowing: bool,
    wire: Option<(Bezier, bool)>,
    wire_color: Hsla,
    boxes: Vec<(Rect, Hsla, bool)>,
    selection: Option<Rect>,
    sel_color: Hsla,
    outline: Hsla,
}

/// A fin set on a line at `at` (a point and the way the link goes there), its foot along the way it moves: right of
/// it, so on a link from left to right those going up stand above and those coming down below.
fn place((from, line): &Fin, (p, way): (P, P), up: bool, zoom: f32) -> Fin {
    let way = if up { way } else { (-way.0, -way.1) };
    let to = |(x, y): P| (p.0 + (way.0 * x + way.1 * y) * zoom, p.1 + (way.1 * x - way.0 * y) * zoom);
    (to(*from), line.iter().map(|Cubic(a, b, e)| Cubic(to(*a), to(*b), to(*e))).collect())
}

fn paint_scene(b: Bounds<Pixels>, s: Scene, window: &mut Window) {
    let o = b.origin;
    let at = |p: P| point(o.x + px(p.0), o.y + px(p.1));
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    // the grid: a dot every GRID world units
    if let Some((step, start)) = s.grid {
        let d = 2.0;
        let mut y = start.1;
        while y < h {
            let mut x = start.0;
            while x < w {
                window.paint_quad(gpui::fill(
                    Bounds::new(at((x - d / 2.0, y - d / 2.0)), size(px(d), px(d))),
                    s.grid_color,
                ));
                x += step;
            }
            y += step;
        }
    }
    for (r, fill, outline, width) in &s.groups {
        window.paint_quad(gpui::quad(
            Bounds::new(at((r.x, r.y)), size(px(r.w), px(r.h))),
            px(12.),
            *fill,
            px(*width),
            *outline,
            BorderStyle::default(),
        ));
    }
    let stroke = |bz: &Bezier, width: f32, dash: bool, color: Hsla, window: &mut Window| {
        let mut p = PathBuilder::stroke(px(width));
        if dash {
            p = p.dash_array(&[px(6.), px(5.)]);
        }
        p.move_to(at(bz.p0));
        p.cubic_bezier_to(at(bz.p3), at(bz.p1), at(bz.p2));
        if let Ok(path) = p.build() {
            window.paint_path(path, color);
        }
    };
    let mut fins = s.fins.iter().peekable();
    for (i, (bz, color, width, dash)) in s.links.iter().enumerate() {
        while let Some((_, group, color)) = fins.next_if(|f| f.0 == i) {
            let mut p = PathBuilder::fill();
            for (from, line) in group {
                p.move_to(at(*from));
                for Cubic(a, b, to) in line {
                    p.cubic_bezier_to(at(*to), at(*a), at(*b));
                }
                p.close();
            }
            if let Ok(path) = p.build() {
                window.paint_path(path, *color);
            }
        }
        stroke(bz, *width, *dash, *color, window);
    }
    if let Some((bz, landed)) = &s.wire {
        stroke(bz, 2.0, !landed, s.wire_color, window);
    }
    let r = s.dot_r;
    for d in &s.dots {
        window.paint_quad(gpui::quad(
            Bounds::new(at((d.0 - r, d.1 - r)), size(px(2.0 * r), px(2.0 * r))),
            px(r),
            s.dot_color,
            px(0.),
            gpui::transparent_black(),
            BorderStyle::default(),
        ));
    }
    // far out: the blocks as boxes
    for (rect, fill, sel) in &s.boxes {
        window.paint_quad(gpui::quad(
            Bounds::new(at((rect.x, rect.y)), size(px(rect.w), px(rect.h))),
            px((16.0 * rect.w / board::NODE_W).max(1.0)),
            *fill,
            px(if *sel { 2.0 } else { 0.0 }),
            s.sel_color,
            BorderStyle::default(),
        ));
    }
    if let Some(r) = s.selection {
        window.paint_quad(gpui::quad(
            Bounds::new(at((r.x, r.y)), size(px(r.w), px(r.h))),
            px(4.),
            s.sel_color.opacity(0.08),
            px(1.),
            s.sel_color,
            BorderStyle::default(),
        ));
    }
    let _ = s.outline;
}

impl CanvasPage {
    /// the board's own colours in the theme (a few distinct ones: worked out per frame)
    fn tints(&self, cx: &App) -> HashMap<u32, Custom> {
        let t = Theme::get(cx);
        let mut m = HashMap::new();
        for rgb in self
            .board
            .nodes
            .iter()
            .flat_map(|n| [n.fill, n.color].into_iter().chain(n.out_colors.iter().map(|o| o.now)))
            .flatten()
            .chain(self.board.groups.iter().filter_map(|g| g.color))
            .chain(self.board.links.iter().filter_map(|l| l.color))
        {
            m.entry(rgb).or_insert_with(|| color::custom(rgb, t.seed, t.dark, t.settings.contrast));
        }
        m
    }

    fn scene(&mut self, c: &ColorRoles, tints: &HashMap<u32, Custom>, still: bool) -> Scene {
        let v = self.view;
        let z = v.zoom;
        let (w, h) = self.size();
        let screen = Rect::new(0.0, 0.0, w, h);
        let mut step = GRID * z;
        while step < 12.0 {
            step *= 2.0;
        }
        let o = v.to_screen((0.0, 0.0));
        let grid = Some((step, (o.0.rem_euclid(step), o.1.rem_euclid(step))));

        // (far out there is no room for any of it)
        let traffic = self.traffic && z >= FAR;
        let dt = self.flowed.elapsed().as_secs_f32().min(0.1);
        self.flowed = Instant::now();
        let flowing = self.flow.step(dt, self.fins, still) && traffic;
        let (lighting, over) = self.way.as_mut().map_or((false, false), |w| w.step(dt, still));
        if over {
            self.way = None;
        }
        let way = self.way.as_ref();
        let mut lens = HashMap::new();
        let mut links = Vec::new();
        let mut fins = Vec::new();
        let mut dots = Vec::new();
        for l in &self.board.links {
            let (Some(a), Some(b)) = (self.board.node(l.from.0), self.board.node(l.to.0)) else { continue };
            let bz = Bezier::link(v.to_screen(a.pin(Side::Out, l.from.1)), v.to_screen(b.pin(Side::In, l.to.1)), z);
            if !bz.bounds().inflate(8.0).intersects(&screen) {
                continue;
            }
            let selected = self.board.selected_links.contains(&l.id);
            let hovered = self.hover == Hit::Link(l.id);
            let own = l.color.and_then(|k| tints.get(&k)).map_or(c.outline, |t| t.accent);
            let (color, width) = if selected {
                (c.primary, (3.0 * z).max(2.0))
            } else if hovered {
                (c.on_surface_variant, (2.5 * z).max(1.5))
            } else {
                (own, (2.0 * z).max(1.0))
            };
            // (a connection's way is lit, and the other links fade)
            let (color, width) = match way {
                Some(w) if w.has(l) => (
                    crate::ui::motion::blend(color, c.primary, w.amount()),
                    width + ((4.0 * z).max(2.5) - width).max(0.0) * w.amount(),
                ),
                Some(w) => (color.opacity(w.link_rest()), width),
                None => (color, width),
            };
            let flow = self.flow.get(l.id).filter(|_| traffic);
            let width = flow.map_or(width, |f| width.max(f.width * z));
            if let Some(f) = flow {
                let track = bz.track();
                let total = track.len() / z;
                lens.insert(l.id, total);
                // coming down in a stronger shade: told apart by the side and by the colour
                let back = crate::ui::motion::blend(color, c.on_surface.opacity(color.a), 0.55);
                for (way, up) in [(&f.up, true), (&f.down, false)] {
                    if way.out > 0.0 {
                        // (the two ways start half a spacing apart, so they pass between each other)
                        let first = if up { way.shift } else { (way.shift + flow::SPACING / 2.0) % flow::SPACING };
                        let shape = flow::fin(width / z, way.out);
                        let row = std::iter::successors(Some(first), |d| Some(d + flow::SPACING))
                            .take_while(|d| *d < total)
                            .map(|d| place(&shape, track.at(if up { d } else { total - d } * z), up, z))
                            .collect();
                        fins.push((links.len(), row, if up { color } else { back }));
                    }
                }
                dots.extend(f.pulses.iter().filter(|d| (0.0..total).contains(*d)).map(|d| track.at(d * z).0));
            }
            links.push((bz, color, width, l.mixed));
        }
        self.flow.arrived(|id| lens.get(&id).copied());
        let wire = match &self.board.gesture {
            Gesture::Wire { from, to, over, .. } => self.board.pin_pos(*from).map(|p| {
                let (a, b) = if from.side == Side::Out { (p, *to) } else { (*to, p) };
                let (a, b) = match over.and_then(|o| self.board.pin_pos(o)) {
                    Some(q) if from.side == Side::Out => (p, q),
                    Some(q) => (q, p),
                    None => (a, b),
                };
                (Bezier::link(v.to_screen(a), v.to_screen(b), z), over.is_some())
            }),
            _ => None,
        };
        let boxes = if z < FAR {
            self.board
                .nodes
                .iter()
                .map(|n| (v.rect_to_screen(&n.rect()), n))
                .filter(|(r, _)| r.intersects(&screen))
                .map(|(r, n)| {
                    // (far out a block is its fill colour, else its kind's)
                    let k = block_colors(n, c, tints);
                    let fill = if n.fill.is_some() { k.surface } else { k.badge };
                    (r, fill.opacity(self.seen(n.id)), self.board.selected.contains(&n.id))
                })
                .collect()
        } else {
            Vec::new()
        };
        Scene {
            grid,
            grid_color: c.outline_variant,
            groups: self.group_boxes(c, tints, &screen),
            links,
            fins,
            dots,
            dot_r: (4.0 * z).max(1.5),
            dot_color: c.on_surface,
            flowing: flowing || lighting,
            wire,
            wire_color: c.primary,
            boxes,
            selection: self.board.selection_box().map(|r| v.rect_to_screen(&r)),
            sel_color: c.primary,
            outline: c.outline,
        }
    }

    /// How much of a block is seen (one off the way that is shown fades).
    fn seen(&self, id: u32) -> f32 {
        self.way.as_ref().filter(|w| !w.nodes().contains(&id)).map_or(1.0, Lit::node_rest)
    }

    fn node(&self, n: &Node, c: &ColorRoles, tints: &HashMap<u32, Custom>, speeds: &Speeds) -> gpui::AnyElement {
        let z = self.view.zoom;
        let r = self.view.rect_to_screen(&n.rect());
        let selected = self.board.selected.contains(&n.id);
        let k = block_colors(n, c, tints);
        let head = n.head();
        let near = z >= NEAR;
        let lanes = n.ins.len().max(n.outs.len());
        let linked = |side: Side, lane: usize| {
            self.board.links.iter().any(|l| match side {
                Side::Out => l.from == (n.id, lane),
                Side::In => l.to == (n.id, lane),
            })
        };
        let target = match &self.board.gesture {
            Gesture::Wire { over: Some(p), .. } if p.node == n.id => Some(*p),
            _ => None,
        };
        let hovered_pin = match self.hover {
            Hit::Pin(p) if p.node == n.id => Some(p),
            _ => None,
        };
        let pin = |side: Side, lane: usize| {
            let p = board::Pin { node: n.id, side, lane };
            let hot = target == Some(p) || hovered_pin == Some(p);
            let d = if hot { 16.0 } else { 12.0 } * z;
            let y = (head + board::LANE * lane as f32 + board::LANE / 2.0) * z - d / 2.0;
            let on = linked(side, lane);
            div()
                .absolute()
                .top(px(y))
                .when(side == Side::In, |e| e.left(px(-d / 2.0)))
                .when(side == Side::Out, |e| e.right(px(-d / 2.0)))
                .size(px(d))
                .rounded_full()
                .bg(if hot || on { c.primary } else { c.surface_container_high })
                .border(px((2.0 * z).max(1.0)))
                .border_color(if hot || on { c.primary } else { c.outline })
        };
        // a text on one line; under the pointer, one that is cut is whole in a tooltip (measured only there: a board
        // has hundreds)
        let over = self.hover == Hit::Node(n.id) && self.board.gesture == Gesture::Idle;
        let text = |which: &str, text: &str, above: bool| {
            if !over {
                return div().min_w(px(0.)).truncate().child(text.to_string()).into_any_element();
            }
            let cut = crate::ui::cut(format!("block-{}-{which}", n.id), text.to_string());
            if above { cut.above() } else { cut }.into_any_element()
        };
        let mut shadows: Vec<BoxShadow> = elevation(c, if selected { 3 } else { 1 });
        if selected {
            shadows.push(BoxShadow {
                color: c.primary,
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px((2.0 * z).max(1.5)),
                inset: false,
            });
        }
        // a group's port: a chip with its name (and which way traffic goes), its pins level with the name
        if let Some(side) = n.port {
            return div()
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h))
                .rounded_full()
                .bg(if selected { k.surface_selected } else { k.surface })
                .shadow(shadows)
                .flex()
                .items_center()
                .gap(px(8.0 * z))
                .px(px(16.0 * z))
                .child(Icon::new(if side == Side::In { "login" } else { "logout" }).size(px(18.0 * z)).color(k.text))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .zoomed_type(typescale::LABEL_LARGE, z)
                        .text_color(k.title)
                        .child(text("title", &n.title, true)),
                )
                .when(!n.out_colors.is_empty() && near, |d| d.child(div().flex_none().w(px(16.0 * z))))
                .when(near, |d| d.children(self.out_dots(n, c, k.text, tints)))
                .children((0..n.ins.len()).map(|i| pin(Side::In, i)))
                .children((0..n.outs.len()).map(|i| pin(Side::Out, i)))
                .into_any_element();
        }
        div()
            .absolute()
            .left(px(r.x))
            .top(px(r.y))
            .w(px(r.w))
            .h(px(r.h))
            .rounded(shape::LARGE * z)
            .bg(if selected { k.surface_selected } else { k.surface })
            .shadow(shadows)
            .child(
                // header: the kind's icon, the title and what it is, its state
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0 * z))
                    .h(px(board::HEAD * z))
                    .px(px(12.0 * z))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(40.0 * z))
                            .rounded(shape::MEDIUM * z)
                            .bg(k.badge)
                            .child(Icon::new(k.icon).size(px(24.0 * z)).color(k.on_badge)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .child(
                                div()
                                    .zoomed_type(typescale::TITLE_SMALL.emphasized(), z)
                                    .text_color(k.title)
                                    .child(text("title", &n.title, true)),
                            )
                            .when(near, |d| {
                                d.child(
                                    div()
                                        .zoomed_type(typescale::BODY_SMALL, z)
                                        .text_color(k.text)
                                        .child(text("detail", &n.detail, false)),
                                )
                            }),
                    )
                    .when_some(self.badges.get(&n.key).filter(|_| self.on_core()), |d, (text, tone)| {
                        let (bg, fg) = badge_colors(*tone, c);
                        // (a new result rises in: "…" then "84 ms")
                        d.child(crate::ui::motion::changed(
                            div()
                                .flex_none()
                                .px(px(8.0 * z))
                                .rounded_full()
                                .bg(bg)
                                .text_color(fg)
                                .zoomed_type(typescale::LABEL_SMALL, z)
                                .figures()
                                .whitespace_nowrap()
                                .child(text.clone()),
                            &format!("badge-{}", n.key),
                            text,
                        ))
                    })
                    .when(n.status != Status::Unknown, |d| {
                        d.child(div().flex_none().size(px(8.0 * z)).rounded_full().bg(status_color(n.status, c)))
                    })
                    // a pass-through: fold the box to a small block / open it again (`Board::toggle_fold`; its
                    // place is `Node::fold_button`, the header's right end)
                    .when(n.foldable(), |d| {
                        let hot = self.hover == Hit::Fold(n.id);
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(canvas::relay::FOLD * z))
                                .rounded_full()
                                .when(hot, |d| d.bg(k.title.opacity(crate::theme::tokens::state::HOVER)))
                                .child(
                                    Icon::new(if n.folded { "unfold_more" } else { "unfold_less" })
                                        .size(px(20.0 * z))
                                        .color(k.title),
                                ),
                        )
                    }),
            )
            // info lines under the title (the Slint canvas's: where it goes, who uses it, warnings)
            .when(near, |d| {
                d.children(n.lines.iter().take(board::MAX_LINES).enumerate().map(|(i, (line, tone))| {
                    div()
                        .h(px(board::LINE * z))
                        .px(px(16.0 * z))
                        .zoomed_type(typescale::BODY_SMALL, z)
                        .figures()
                        .text_color(tone_color(*tone, c, k.text))
                        .child(text(&format!("line-{i}"), line, false))
                }))
            })
            // how fast traffic passes it (faded while there is none)
            .when(near && n.shows_rate(), |d| {
                let rate = speeds.passing.get(&n.id).copied().unwrap_or(0.0);
                let line = div()
                    .h(px(board::LINE * z))
                    .px(px(16.0 * z))
                    .zoomed_type(typescale::LABEL_SMALL, z)
                    .font_family(speeds.font.clone())
                    .text_color(k.text)
                    .whitespace_nowrap()
                    .child(crate::panel::state::rate(rate.into()));
                // (by its key: the board from the core comes with new ids)
                let name = if n.key.is_empty() { format!("rate-#{}", n.id) } else { format!("rate-{}", n.key) };
                let opacity = if rate > 0.0 { 1.0 } else { IDLE_RATE };
                d.child(crate::ui::motion::dim(line, SharedString::from(name), opacity))
            })
            .when(!near, |d| d.child(div().h(px((head - board::HEAD) * z))))
            .when(near, |d| {
                d.children((0..lanes).map(|i| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(board::LANE * z))
                        .px(px(16.0 * z))
                        .zoomed_type(typescale::LABEL_MEDIUM, z)
                        .text_color(k.text)
                        .child(n.ins.get(i).cloned().unwrap_or_default())
                        .child(
                            div()
                                // (its colour dot is after it)
                                .when(!n.inner && n.out_dot(i).is_some(), |d| d.pr(px(24.0 * z)))
                                .child(n.outs.get(i).cloned().unwrap_or_default()),
                        )
                }))
            })
            // (folded: its wiring only shown)
            .when((n.inner || (n.folded && !n.wires.is_empty())) && near, |d| d.child(self.inside(n, c, k.text)))
            .when(near, |d| d.children(self.out_dots(n, c, k.text, tints)))
            .children((0..n.ins.len()).map(|i| pin(Side::In, i)))
            .children((0..n.outs.len()).map(|i| pin(Side::Out, i)))
            .into_any_element()
    }

    /// A pass-through's inside: its wires from input lanes on to output lanes, the dots they are dragged between,
    /// and the wire being dragged. Drawn in the block's own (screen) space.
    fn inside(&self, n: &Node, c: &ColorRoles, text: Hsla) -> impl IntoElement + use<> {
        let z = self.view.zoom;
        let local = |p: P| ((p.0 - n.x) * z, (p.1 - n.y) * z);
        let wires: Vec<(P, P)> =
            n.wires.iter().map(|&(i, o)| (local(n.dot(Side::In, i)), local(n.dot(Side::Out, o)))).collect();
        let dragged = match &self.board.gesture {
            Gesture::Lane { node, input, to, over, .. } if *node == n.id => Some((
                local(n.dot(Side::In, *input)),
                over.map_or(local(*to), |o| local(n.dot(Side::Out, o))),
                over.is_some(),
            )),
            _ => None,
        };
        let over = match &self.board.gesture {
            Gesture::Lane { node, over, .. } if *node == n.id => *over,
            _ => None,
        };
        let hovered = match self.hover {
            Hit::Dot(p) if p.node == n.id => Some((p.side, p.lane)),
            _ => None,
        };
        let (line, hot) = (text.opacity(0.6), c.primary);
        let width = (2.0 * z).max(1.0);
        let dot = |side: Side, lane: usize| {
            let wired = match side {
                Side::In => n.wires.iter().any(|w| w.0 == lane),
                Side::Out => n.wires.iter().any(|w| w.1 == lane),
            };
            let lit = hovered == Some((side, lane)) || (side == Side::Out && over == Some(lane));
            let d = if lit { 14.0 } else { 10.0 } * z;
            let (x, y) = local(n.dot(side, lane));
            div()
                .absolute()
                .left(px(x - d / 2.0))
                .top(px(y - d / 2.0))
                .size(px(d))
                .rounded_full()
                .bg(if lit || wired { hot } else { c.surface_container_highest })
                .border(px((1.5 * z).max(1.0)))
                .border_color(if lit || wired { hot } else { c.outline })
        };
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window, _| {
                        let at = |p: P| point(b.origin.x + px(p.0), b.origin.y + px(p.1));
                        let curve = |a: P, e: P, dash: bool, color: Hsla, window: &mut Window| {
                            let mid = (a.0 + e.0) / 2.0;
                            let mut p = PathBuilder::stroke(px(width));
                            if dash {
                                p = p.dash_array(&[px(5.), px(4.)]);
                            }
                            p.move_to(at(a));
                            p.cubic_bezier_to(at(e), at((mid, a.1)), at((mid, e.1)));
                            if let Ok(path) = p.build() {
                                window.paint_path(path, color);
                            }
                        };
                        for (a, e) in &wires {
                            curve(*a, *e, false, line, window);
                        }
                        if let Some((a, e, landed)) = dragged {
                            curve(a, e, !landed, hot, window);
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .when(n.inner, |d| {
                d.children((0..n.ins.len()).map(|i| dot(Side::In, i)))
                    .children((0..n.outs.len()).map(|i| dot(Side::Out, i)))
            })
    }
}

impl Render for CanvasPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t0 = Instant::now();
        let c = *Theme::colors(cx);
        // (edits made by keys, menus and the toolbar go out here, before drawing what they did)
        self.flush();
        if std::mem::take(&mut self.take_focus) {
            window.focus(&self.focus, cx);
        }
        let tints = self.tints(cx);
        let scene = self.scene(&c, &tints, cx.reduce_motion());
        let (w, h) = self.size();
        let screen = Rect::new(0.0, 0.0, w, h);
        let speeds = Speeds { passing: self.flow.passing(&self.board), font: Look::get(cx).mono() };
        let nodes: Vec<_> = if self.view.zoom >= FAR {
            self.board
                .nodes
                .iter()
                .filter(|n| self.view.rect_to_screen(&n.rect()).inflate(16.0).intersects(&screen))
                .map(|n| {
                    let el = self.node(n, &c, &tints, &speeds).into_any_element();
                    match self.seen(n.id) {
                        1.0 => el,
                        seen => div().absolute().inset_0().opacity(seen).child(el).into_any_element(),
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        self.shown = if self.view.zoom >= FAR { nodes.len() } else { scene.boxes.len() };
        // (the big board keeps drawing so its frame rate can be read)
        let animate = scene.flowing || self.source == Source::Big;
        let page = cx.entity();
        let cursor = self.cursor();
        let source = match (self.source, &self.note) {
            (Source::Mine, Some(note)) => tr("{note}: showing the example").replace("{note}", note),
            // (with how far the core's latency round is)
            (Source::Mine, None) if self.from_core && !self.progress.is_empty() => {
                format!("{} (ProxyDock) · {}", tr("My settings"), self.progress)
            }
            (Source::Mine, None) if self.from_core => format!("{} (ProxyDock)", tr("My settings")),
            (Source::Mine, None) => tr("My settings"),
            (Source::Demo, _) => tr("Example"),
            (Source::Big, _) => tr("Test"),
        };
        let count = |text: &str, n: usize| tr(text).replace("{count}", &n.to_string());
        let size = [count("{count} blocks", self.board.nodes.len()), count("{count} links", self.board.links.len())];
        let name = format!("{}: {}", tr("Canvas"), size.join(", "));
        // (what follows the counts is the trial's own measuring)
        let size = size.join(" · ");
        let info = if self.size().0 < 660.0 {
            // (one line: the minimap is under it)
            format!("{source} · {size}")
        } else {
            format!(
                "{source} · {size} · shown {} · build {:.1} ms · paint {:.1} ms · frame {:.1} ms · {} fps",
                self.shown, self.render_ms, self.paint_ms, self.frame_ms, self.fps
            )
        };
        let surface = div().absolute().top_0().left_0().size_full().child(
            canvas(
                {
                    let page = page.clone();
                    move |bounds, window, cx| {
                        let first = page.update(cx, |p, _| {
                            let first = !p.fitted;
                            p.bounds = Some(bounds);
                            if first {
                                p.fitted = true;
                                p.fit();
                            }
                            let bring = p.bring > 0;
                            p.bring = p.bring.saturating_sub(1);
                            if bring && p.bring == 0 {
                                p.bring_way();
                            }
                            first || bring
                        });
                        if first {
                            window.request_animation_frame();
                        }
                        window.insert_hitbox(bounds, HitboxBehavior::Normal)
                    }
                },
                move |bounds, hitbox: Hitbox, window, cx| {
                    window.set_cursor_style(cursor, &hitbox);
                    let tp = Instant::now();
                    paint_scene(bounds, scene, window);
                    let paint_ms = tp.elapsed().as_secs_f32() * 1000.0;
                    if animate {
                        window.request_animation_frame();
                    }
                    page.update(cx, |p, _| {
                        p.paint_ms = paint_ms;
                        p.frame_ms = p.last_frame.elapsed().as_secs_f32() * 1000.0;
                        p.last_frame = Instant::now();
                        p.frames += 1;
                        let secs = p.fps_since.elapsed().as_secs_f32();
                        if secs >= 1.0 {
                            p.fps = (p.frames as f32 / secs).round() as u32;
                            p.frames = 0;
                            p.fps_since = Instant::now();
                        }
                    });
                    let (pd, pm, pu, ps) = (page.clone(), page.clone(), page.clone(), page.clone());
                    let (hd, hs) = (hitbox.clone(), hitbox);
                    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && hd.is_hovered(window) {
                            pd.update(cx, |p, cx| p.mouse_down(e, window, cx));
                        }
                    });
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            pm.update(cx, |p, cx| p.mouse_move(e, cx));
                        }
                    });
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            pu.update(cx, |p, cx| p.mouse_up(e, cx));
                        }
                    });
                    window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && hs.should_handle_scroll(window) {
                            ps.update(cx, |p, cx| p.scroll(e, cx));
                        }
                    });
                },
            )
            .size_full(),
        );

        let el = div()
            .id("canvas-page")
            .role(Role::Group)
            .aria_label(name)
            .aria_description(tr(a11y::KEYS))
            .key_context("Canvas")
            .track_focus(&self.focus)
            .on_action(cx.listener(|t, _: &NextBlock, window, cx| t.step_block(false, window, cx)))
            .on_action(cx.listener(|t, _: &PrevBlock, window, cx| t.step_block(true, window, cx)))
            .on_action(cx.listener(|t, _: &GoLeft, window, cx| t.go_block(Way::Left, window, cx)))
            .on_action(cx.listener(|t, _: &GoRight, window, cx| t.go_block(Way::Right, window, cx)))
            .on_action(cx.listener(|t, _: &GoUp, window, cx| t.go_block(Way::Up, window, cx)))
            .on_action(cx.listener(|t, _: &GoDown, window, cx| t.go_block(Way::Down, window, cx)))
            .on_action(cx.listener(|t, _: &OpenBlock, window, cx| t.open_current(window, cx)))
            .on_action(cx.listener(|t, _: &BlockMenu, window, cx| t.menu_by_key(window, cx)))
            .on_action(cx.listener(|t, _: &Delete, _, cx| {
                t.board.delete_selected();
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &Duplicate, _, cx| {
                t.board.duplicate_selected();
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &Group, _, cx| {
                t.board.group_selected();
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &Rename, window, cx| t.rename_selected(window, cx)))
            .on_action(cx.listener(|t, _: &Undo, _, cx| {
                t.undo();
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &Redo, _, cx| {
                t.redo();
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &SelectAll, _, cx| {
                t.board.select_all();
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &Fit, _, cx| {
                t.fit();
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &ZoomIn, _, cx| {
                t.zoom_by(1.25);
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &ZoomOut, _, cx| {
                t.zoom_by(0.8);
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &Cancel, _, cx| {
                if t.board.gesture == Gesture::Idle {
                    t.board.selected.clear();
                    t.board.selected_links.clear();
                    t.end_way(cx);
                } else {
                    t.board.cancel();
                }
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &NudgeLeft, _, cx| {
                t.board.nudge(-GRID, 0.0);
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &NudgeRight, _, cx| {
                t.board.nudge(GRID, 0.0);
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &NudgeUp, _, cx| {
                t.board.nudge(0.0, -GRID);
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &NudgeDown, _, cx| {
                t.board.nudge(0.0, GRID);
                cx.notify();
            }))
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(c.surface_container_lowest)
            .child(surface)
            .children(self.spoken_blocks(window, cx))
            .children(self.group_heads(&c, &tints, window, cx))
            // (notes over the links, under the blocks; the minimap over both)
            .children(self.note_views(&c, window, cx))
            .children(nodes)
            .children(self.minimap_view(&c, cx))
            .child(
                div()
                    .absolute()
                    .top(px(12.))
                    .left(px(12.))
                    .max_w(px(self.size().0 - 24.0))
                    .px(px(12.))
                    .py(px(6.))
                    .rounded_full()
                    .bg(c.surface_container_high)
                    .type_style(typescale::LABEL_MEDIUM)
                    .figures()
                    .text_color(c.on_surface_variant)
                    .child(crate::ui::cut("canvas-info", info)),
            )
            .child(self.toolbar(window, cx))
            .children(self.focus_frame(&c, window))
            .when_some(self.menu.as_ref(), |d, (menu, at, _)| {
                d.child(
                    deferred(
                        anchored()
                            .anchor(self.menu_anchor)
                            .position(*at)
                            .snap_to_window_with_margin(px(8.))
                            .child(menu.clone()),
                    )
                    .priority(1),
                )
            });
        self.render_ms = t0.elapsed().as_secs_f32() * 1000.0;
        // (the dialog and the tester outside the canvas's keys: typing in them does not move blocks)
        div()
            .relative()
            .size_full()
            .child(el)
            .children(self.find_bar(cx))
            .children(self.rules_sheet(cx))
            .children(self.rename_dialog(cx))
            .children(self.picking.as_ref().map(|(p, _)| p.clone()))
    }
}

impl CanvasPage {
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }
}

/// The page entity as the app view holds it.
pub fn new(cx: &mut App) -> Entity<CanvasPage> {
    cx.new(CanvasPage::new)
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use serde_json::json;

    use super::*;
    use crate::canvas::board::Status;

    #[gpui::test]
    fn a_cards_news_reaches_its_block(cx: &mut TestAppContext) {
        let page = cx.new(CanvasPage::empty);
        let state = |p: &CanvasPage, key: &str| p.board.nodes.iter().find(|n| n.key == key).map(|n| n.status);
        page.update(cx, |p, cx| {
            let node = |key: &str| json!({"key": key, "kind": 0, "title": key, "card": key, "state": "stopped"});
            let board = json!({"nodes": [node("a"), node("b")], "links": []});
            p.core_canvas(&board, cx);
            assert_eq!(state(p, "a"), Some(Status::Stopped));
            p.core_card(&json!({"id": "a", "state": "running"}), cx);
            assert_eq!((state(p, "a"), state(p, "b")), (Some(Status::Running), Some(Status::Stopped)));
            // (a board that waits for a drag to end is brought up to date too)
            p.pending = Some(board);
            p.core_card(&json!({"id": "a", "state": "error"}), cx);
            assert_eq!(state(p, "a"), Some(Status::Error));
            assert_eq!(p.pending.as_ref().unwrap()["nodes"][0]["state"], "error");
        });
    }

    #[gpui::test]
    fn a_way_stays_only_while_the_board_is_wired_the_same(cx: &mut TestAppContext) {
        let page = cx.new(CanvasPage::empty);
        page.update(cx, |p, cx| {
            let node = |key: &str, kind: u8| json!({"key": key, "kind": kind, "title": key, "ins": 1, "outs": 1});
            let link = |from: &str, to: &str| json!({"from": from, "out": 0, "to": to, "in": 0});
            let nodes = json!([node("a", 0), node("b", 1), node("c", 1)]);
            p.core_canvas(&json!({"nodes": nodes, "links": [link("a", "b")]}), cx);
            assert!(!p.show_way([4], cx), "not on the board");
            assert!(p.show_way([0], cx));
            assert!(p.bring > 0 && p.way.as_ref().unwrap().nodes().len() == 2);
            // (said again, as when a card starts: it goes on)
            p.core_canvas(&json!({"nodes": nodes, "links": [link("a", "b")]}), cx);
            assert!(p.way.is_some());
            p.core_canvas(&json!({"nodes": nodes, "links": [link("a", "c")]}), cx);
            assert!(p.way.is_none());
        });
    }

    #[gpui::test]
    fn a_cut_name_is_whole_in_a_tooltip(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
        });
        for (title, shown) in [("a name far too long for the width that a block has here", true), ("short", false)] {
            let (page, cx) = cx.add_window_view(|_, cx| CanvasPage::empty(cx));
            page.update(cx, |p, cx| {
                let node = json!({"key": "a", "kind": 1, "title": title, "x": 100, "y": 100, "ins": 1, "outs": 1});
                p.core_canvas(&json!({"nodes": [node], "links": []}), cx);
            });
            let frames = |cx: &mut gpui::VisualTestContext| {
                for _ in 0..4 {
                    cx.run_until_parked();
                    cx.update(|window, cx| window.simulate_next_frame(cx));
                }
                cx.run_until_parked();
            };
            frames(cx);
            // (on its name: right of the kind's icon)
            let at = page.read_with(cx, |p, _| {
                let r = p.view.rect_to_screen(&p.board.nodes[0].rect());
                let z = p.view.zoom;
                p.bounds.unwrap().origin + point(px(r.x + 80. * z), px(r.y + 20. * z))
            });
            cx.simulate_mouse_move(at, None, Default::default());
            frames(cx);
            cx.simulate_mouse_move(at + point(px(2.), px(0.)), None, Default::default());
            cx.executor().advance_clock(std::time::Duration::from_secs(1));
            frames(cx);
            assert_eq!(cx.debug_bounds("tooltip").is_some(), shown, "{title}");
        }
    }
}
