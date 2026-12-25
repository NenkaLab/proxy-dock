//! The node canvas page: GPUI drawing the board of `canvas::board`. The grid, the links, the link being drawn,
//! the traffic and the selection box are painted in one `canvas` element (paths and quads); the blocks are
//! ordinary elements placed and sized by the zoom (text stays sharp at any zoom); far out (under 30%) the
//! blocks are painted as plain boxes instead. Only what is on screen is built. Pointer input goes to the board
//! as screen points; the board decides what was hit.

mod a11y;
mod adding;
mod bends;
pub use adding::NewProxy;
mod find;
mod groups;
mod inspect;
mod lines;
mod notes;
mod paint;
mod prefabs;
mod rules;
mod snippets;
mod toolbar;
mod unsaved;
pub use unsaved::Waits;

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui::{
    Anchor, App, AppContext, Bounds, BoxShadow, Context, CursorStyle, DispatchPhase, Entity, FocusHandle, Hitbox,
    HitboxBehavior, Hsla, IntoElement, KeyBinding, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, PathBuilder, Pixels, Render, Role, ScrollEvent, SharedString, Styled, Subscription,
    WeakEntity, Window, actions, anchored, canvas, deferred, div, point, prelude::*, px,
};

use routedock_core::i18n::tr;

use crate::{
    canvas::{
        self,
        board::{self, Board, Gesture, Hit, Kind, Mods, Node, Side, Status, Tone},
        flow::Flow,
        geom::{P, Rect, View},
        walk::Way,
        way::{Lit, wiring},
    },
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
        switch::Switch,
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
use inspect::What;
/// below this the blocks are plain painted boxes
const FAR: f32 = 0.3;
/// how long a connection's way stays lit
const WAY_FOR: Duration = Duration::from_secs(12);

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
    /// the board as the core last sent it, and whether it has yet
    mine: Board,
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
    /// the inspection mode, while it is on
    inspect: Option<inspect::Inspect>,
    /// the bar that finds a block, while it is open
    finder: Option<find::Finder>,
    /// the block editor beside it, and what waits for the answer about its unsaved changes (`unsaved`)
    editor: Option<WeakEntity<crate::form::sheet::EditorSheet>>,
    waiting: Option<unsaved::Then>,
    /// what a menu's row opened: the keys go there once the menu has gone
    after_menu: Option<FocusHandle>,
    /// the saved snippets' names
    snippets: Vec<String>,
    /// the prefabs: (id, name)
    prefabs: Vec<(String, String)>,
    /// what the core offers to add
    offer: adding::Offer,
    fitted: bool,
    /// the next block that comes is to be seen: the view fits again
    fit_new: bool,
    /// the notes on the user's board, and the minimap
    notes: notes::Notes,
    /// whole boards kept under a name (with the core only)
    profiles: Option<Entity<super::profiles::ProfilesView>>,
}

impl CanvasPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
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
            mine: Board::default(),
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
            inspect: None,
            finder: None,
            editor: None,
            waiting: None,
            after_menu: None,
            snippets: Vec::new(),
            prefabs: Vec::new(),
            offer: Default::default(),
            fitted: false,
            fit_new: false,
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
        // (an older one that waited must not come over this one later)
        self.pending = None;
        self.set_notes(canvas, cx);
        let first = !self.from_core;
        self.from_core = true;
        self.mine = canvas::real::from_json(canvas);
        {
            let more = self.mine.nodes.len() > self.board.nodes.len();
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
            let bend = self.board.bend().map(|b| b.1);
            let way = self.way.take();
            let (flow, old) = (std::mem::take(&mut self.flow), std::mem::take(&mut self.board));
            self.show();
            self.board.stacked_like(&old);
            // (its links' numbers mean nothing on a board wired otherwise)
            let same = wiring(&old) == wiring(&self.board);
            self.way = way.filter(|_| same);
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
            if let (Some(i), Some(&link)) = (bend, self.board.selected_links.first()) {
                self.board.pick_link(link, Some(i));
            }
            // (what is asked in the inspection goes by the switches too)
            let switches = |b: &Board| b.nodes.iter().map(|n| (n.key.clone(), n.switch)).collect::<Vec<_>>();
            if self.inspecting() && !(same && switches(&old) == switches(&self.board)) {
                self.inspect_again();
            }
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
        for n in [&mut self.mine, &mut self.board].into_iter().flat_map(|b| &mut b.nodes) {
            if n.key == id {
                n.status = canvas::real::status(state);
            }
        }
        cx.notify();
    }

    /// Lights the way a connection took (the numbers of its links, ev "route") for a while. False: it is not on
    /// the board.
    pub fn show_way(&mut self, wires: impl IntoIterator<Item = usize>, cx: &mut Context<Self>) -> bool {
        // (over whatever was being looked at)
        self.inspect = None;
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
        self.core.is_some() && self.from_core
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

    /// Shows the board the core sent, as new.
    fn show(&mut self) {
        self.board = self.mine.clone();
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

    /// Selects the block behind `key` (in a collapsed group: the group's) and brings it to the middle of the view.
    pub fn go_to(&mut self, key: &str) -> bool {
        let Some(n) = self.board.shown_as(key) else { return false };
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
        let at = e.position;
        self.after_unsaved(window, cx, move |p, window, cx| {
            let hit = p.board.hit(p.view.to_world(p.local(at)), p.view.zoom);
            p.open_menu_for(hit, at, window, cx);
        });
    }

    /// The menu for `hit`, opened at `at` (window coordinates).
    fn open_menu_for(&mut self, hit: Hit, at: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let w = self.view.to_world(self.local(at));
        let page = cx.entity().downgrade();
        if self.inspecting() {
            let entries = self.inspect_menu(self.key_at(self.local(at)), page);
            self.show_menu(entries, at, Anchor::TopLeft, window, cx);
            return;
        }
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
                let (key, collapsed, color, prefab) = (g.key.clone(), g.collapsed, g.color, g.prefab.clone());
                match g.standin {
                    Some(s) => self.board.selected = [s].into(),
                    None => self.board.select_group(i, false),
                }
                self.board.selected_group = Some(i);
                groups::menu(i, &key, collapsed, color, prefab.as_ref(), self.on_core(), page.clone())
            }
            Hit::Node(id)
            | Hit::Fold(id)
            | Hit::Switch(id)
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
                    let leave = self.board.can_leave_group();
                    let mut entries = core_menu(n, m, self.board.selected.len(), leave, at, page.clone());
                    if tail {
                        // (between Duplicate and Delete)
                        entries.insert(entries.len() - 1, self.snippet_entry(cx));
                        if let Some(make) = self.prefab_entry(cx) {
                            entries.insert(entries.len() - 1, make);
                        }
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
                self.board.pick_link(id, None);
                self.link_menu(id, None, w, &page)
            }
            Hit::Bend { link, point } => {
                self.board.pick_link(link, Some(point));
                self.link_menu(link, Some(point), w, &page)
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
                    MenuEntry::item(tr("Inspection mode"), {
                        let page = page.clone();
                        move |window: &mut Window, cx: &mut App| {
                            let _ = page.update(cx, |p, cx| p.open_inspect(What::Link, None, window, cx));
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
                    entries.extend(self.to_file_menu(cx));
                    entries.extend(self.snippet_delete_menu(cx));
                    entries.extend(self.prefab_delete_menu(cx));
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

    /// Measures the selected blocks' latency, or (none selected) every one's.
    fn test_latency(&mut self) {
        let keys = self.board.selected_keys();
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
                act(page.clone(), |p| {
                    p.test_latency();
                    false
                }),
            )
            .icon("network_check")
            .disabled(busy || !self.on_core()),
            self.shape_entry(&page),
        ]
    }

    // ---- pointer ----

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let looking = self.inspecting();
        if e.button != MouseButton::Middle && !looking {
            self.end_way(cx);
        }
        if e.button == MouseButton::Right {
            self.open_menu(e, window, cx);
            return;
        }
        // (only looked at: a drag moves the view, a click picks a block)
        if looking {
            let s = self.local(e.position);
            if e.button == MouseButton::Left {
                self.inspect_press(s, e.click_count);
            }
            self.board.press(s, &self.view, board::Button::Middle, mods(&e.modifiers));
            cx.notify();
            return;
        }
        // a link double-clicked: it bends there
        if e.button == MouseButton::Left && e.click_count == 2 {
            let w = self.view.to_world(self.local(e.position));
            if let Hit::Link(id) = self.board.hit(w, self.view.zoom) {
                self.board.cancel();
                self.board.add_bend(id, w);
                cx.notify();
                return;
            }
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
                self.open_block(id, window, cx);
                cx.notify();
                return;
            }
        }
        // an output's colour dot: its palette
        if e.button == MouseButton::Left
            && self.on_core()
            && let Hit::OutDot(_) = self.board.hit(self.view.to_world(self.local(e.position)), self.view.zoom)
        {
            let at = e.position;
            self.after_unsaved(window, cx, move |t, window, cx| {
                let hit = t.board.hit(t.view.to_world(t.local(at)), t.view.zoom);
                let Hit::OutDot(p) = hit else { return };
                t.board.selected = [p.node].into();
                t.board.selected_links.clear();
                t.open_out_colors(p.node, p.lane, at, window, cx);
            });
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
                self.flush();
                if let Some(c) = self.pending.take() {
                    self.core_canvas(&c, cx);
                }
            } else {
                self.board.hold_alt(e.modifiers.alt);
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

    fn mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.notes_pointer_up(self.local(e.position)) {
            cx.notify();
            return;
        }
        if self.board.gesture != Gesture::Idle {
            self.board.release(self.local(e.position), &self.view, mods(&e.modifiers));
            if e.button == MouseButton::Left {
                self.inspect_release(e.position, window, cx);
            }
            self.flush();
            if let Some(c) = self.pending.take() {
                self.core_canvas(&c, cx);
            }
            cx.notify();
        }
    }

    fn scroll(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        // the wheel zooms at the cursor; a pixel of scroll = 0.25%
        let dy = f32::from(e.delta.pixel_delta(px(20.)).y);
        self.view.zoom_at((dy * 0.0025).exp(), self.local(e.position));
        cx.notify();
    }

    fn cursor(&self) -> CursorStyle {
        match (&self.board.gesture, self.hover) {
            (Gesture::Pan { .. } | Gesture::Move { .. } | Gesture::Bend { .. }, _) => CursorStyle::ClosedHand,
            (_, Hit::Empty | Hit::Link(_) | Hit::Bend { .. }) if self.inspecting() => CursorStyle::Arrow,
            _ if self.inspecting() => CursorStyle::PointingHand,
            (Gesture::Wire { .. } | Gesture::Lane { .. }, _) | (_, Hit::Pin(_)) => CursorStyle::Crosshair,
            (_, Hit::Dot(p)) if p.side == Side::In => CursorStyle::Crosshair,
            (_, Hit::Link(_) | Hit::Bend { .. } | Hit::Group(_)) => CursorStyle::OpenHand,
            (_, Hit::Fold(_) | Hit::Switch(_) | Hit::OutDot(_)) => CursorStyle::PointingHand,
            _ => CursorStyle::Arrow,
        }
    }
}

/// The colours a block can take ("Block colour")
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
        "firewall.allow" => "shield",
        "shortcut" => "open_in_new",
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
    leave: bool,
    at: gpui::Point<Pixels>,
    page: WeakEntity<CanvasPage>,
) -> Vec<MenuEntry> {
    use routedock_core::i18n::tr;
    let (id, running, fill) = (n.id, n.status == Status::Running, n.fill);
    let core = |action: String| act(page.clone(), move |p| p.board.act(id, &action));
    let mut out = vec![];
    // (an IF block's own switch, for the keyboard too)
    if let Some(on) = n.switch {
        let turn = act(page.clone(), move |p| p.board.turn_switch(id));
        out.push(MenuEntry::item(tr(if on { "Turn off" } else { "Turn on" }), turn).icon("bolt"));
    }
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
        if e.action == "group.make" && leave {
            out.push(groups::leave_entry(&page));
        }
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
    if !n.key.is_empty() {
        out.push(MenuEntry::Separator);
        out.extend(inspect::entries(&n.key, m.rules, &page));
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
    Mods { shift: m.shift, ctrl: if cfg!(target_os = "macos") { m.platform } else { m.control }, alt: m.alt }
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
    /// it has a fill colour of its own: the theme's roles do not show on it
    filled: bool,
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
            text: t.on_container.opacity(state::QUIET),
            badge,
            on_badge,
            filled: true,
        },
        None => BlockColors {
            icon,
            surface: c.surface_container_high,
            surface_selected: c.surface_container_highest,
            title: c.on_surface,
            text: c.on_surface_variant,
            badge,
            on_badge,
            filled: false,
        },
    }
}

/// A block on the minimap: its own colour (the fill, else its links'), or its kind's, strong enough for a small box.
fn map_color(n: &Node, c: &ColorRoles, tints: &HashMap<u32, Custom>) -> Hsla {
    if let Some(t) = n.fill.or(n.color).and_then(|k| tints.get(&k)) {
        return t.accent;
    }
    match n.kind {
        Kind::Inbound | Kind::Pc => c.primary,
        Kind::Router => c.tertiary,
        Kind::Outbound => c.secondary,
        Kind::Pass | Kind::Group => c.outline,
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
const IDLE_RATE: f32 = 0.8;

/// How fast traffic passes each block, and the font for it (figures all as wide: it changes each second).
struct Speeds {
    passing: HashMap<u32, f32>,
    font: SharedString,
}

fn tone_color(t: Tone, c: &ColorRoles, of: &BlockColors) -> Hsla {
    match t {
        Tone::Normal | Tone::Muted => of.text,
        // (on a colour of the user's only its own content colour can be read; the words say what it is)
        _ if of.filled => of.title,
        Tone::Warn => c.error,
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
        // a text too small to read: a bar about as wide
        let bar = |text: &str, room: f32, color: Hsla| {
            div().w(px(paint::bar_width(text, room) * z)).h(px(8.0 * z)).rounded_full().bg(color.opacity(0.4))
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
                            .relative()
                            .size(px(40.0 * z))
                            .rounded(shape::MEDIUM * z)
                            .bg(k.badge)
                            // (its state on the icon's corner: the title keeps its room)
                            .when(n.status != Status::Unknown, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .right(px(-4.0 * z))
                                        .bottom(px(-4.0 * z))
                                        .size(px(14.0 * z))
                                        .rounded_full()
                                        .bg(status_color(n.status, c))
                                        .border(px(2.0 * z))
                                        // (on a colour of the user's the ring is the plain surface: the dot shows on it)
                                        .border_color(match (k.filled, selected) {
                                            (true, _) => c.surface_container_high,
                                            (_, true) => k.surface_selected,
                                            _ => k.surface,
                                        }),
                                )
                            })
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
                            })
                            .when(!near && !n.detail.is_empty(), |d| d.child(bar(&n.detail, 140.0, k.text))),
                    )
                    // a pass-through: fold the box to a small block / open it again (`Board::toggle_fold`; its
                    // place is `Node::fold_button`, the header's right end)
                    .when_some(n.switch, |d, on| {
                        let id = format!("block-switch-{}", n.key);
                        d.child(Switch::new(id, n.title.clone(), on).shown(z, self.hover == Hit::Switch(n.id)))
                    })
                    .when(n.folds(), |d| {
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
                                    Icon::new(if n.folded || n.kind == Kind::Group {
                                        "unfold_more"
                                    } else {
                                        "unfold_less"
                                    })
                                    .size(px(20.0 * z))
                                    .color(k.title),
                                ),
                        )
                    }),
            )
            // info lines under the title (where it goes, who uses it, warnings)
            .when(near, |d| {
                d.children(n.lines.iter().take(board::MAX_LINES).enumerate().map(|(i, (line, tone))| {
                    div()
                        .h(px(board::LINE * z))
                        .px(px(16.0 * z))
                        .zoomed_type(typescale::BODY_SMALL, z)
                        .figures()
                        .text_color(tone_color(*tone, c, &k))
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
            // (from afar a bar for each line)
            .when(!near, |d| {
                d.child(div().h(px((head - board::HEAD) * z)).children(n.lines.iter().take(board::MAX_LINES).map(
                    |(line, tone)| {
                        let line = bar(line, board::NODE_W - 32.0, tone_color(*tone, c, &k));
                        div().flex().items_center().h(px(board::LINE * z)).px(px(16.0 * z)).child(line)
                    },
                )))
            })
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
            // its latency or speed: a chip on the lower edge, over none of the block's text
            .when_some(self.badges.get(&n.key).filter(|_| self.on_core()), |d, (text, tone)| {
                let (bg, fg) = badge_colors(*tone, c);
                // (a new result rises in: "…" then "84 ms")
                let chip = div()
                    .flex()
                    .items_center()
                    .h(px(20.0 * z))
                    .px(px(8.0 * z))
                    .rounded_full()
                    .bg(bg)
                    .text_color(fg)
                    .zoomed_type(typescale::LABEL_SMALL, z)
                    .figures()
                    .whitespace_nowrap()
                    .shadow(elevation(c, 1))
                    .child(text.clone());
                d.child(div().absolute().left(px(12.0 * z)).bottom(px(-10.0 * z)).child(crate::ui::motion::changed(
                    chip,
                    &format!("badge-{}", n.key),
                    text,
                )))
            })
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
        let c = *Theme::colors(cx);
        // (edits made by keys, menus and the toolbar go out here, before drawing what they did)
        self.flush();
        if std::mem::take(&mut self.take_focus) {
            window.focus(&self.focus, cx);
        }
        let tints = self.tints(cx);
        let stack = self.board.stack();
        let scene = self.scene(&c, &tints, &stack, Theme::get(cx).dark, cx.reduce_motion());
        let (w, h) = self.size();
        let screen = Rect::new(0.0, 0.0, w, h);
        let speeds = Speeds { passing: self.flow.passing(&self.board), font: Look::get(cx).mono() };
        let animate = scene.flowing;
        let (ground, levels, top) = scene.painters();
        let sheet = |paint: paint::Painter| {
            canvas(|_, _, _| (), move |b, (), window, cx| paint(b, window, cx)).absolute().inset_0().size_full()
        };
        // level by level: an open group's box with its header and the notes on it, then the blocks
        let mut notes = self.note_views(&c, &stack, window, cx);
        let mut board = Vec::new();
        for (k, (layer, paint)) in stack.iter().zip(levels).enumerate() {
            board.push(sheet(paint).into_any_element());
            if let Some(g) = layer.group {
                board.extend(self.group_head(
                    g,
                    self.head_clear(&stack, k) && !self.inspecting(),
                    &c,
                    &tints,
                    window,
                    cx,
                ));
                board.extend(notes.extract_if(.., |n| n.0 == Some(g)).map(|n| n.1));
            }
            if self.view.zoom < FAR {
                continue;
            }
            let of_layer = layer.nodes.iter().filter_map(|&id| self.board.node(id));
            let nodes =
                of_layer.filter(|n| self.view.rect_to_screen(&n.rect()).inflate(16.0).intersects(&screen)).map(|n| {
                    let el = self.node(n, &c, &tints, &speeds).into_any_element();
                    match self.seen(n.id) {
                        1.0 => el,
                        seen => div().absolute().inset_0().opacity(seen).child(el).into_any_element(),
                    }
                });
            board.extend(nodes);
        }
        let notes: Vec<_> = notes.into_iter().map(|n| n.1).collect();
        let page = cx.entity();
        let cursor = self.cursor();
        let count = |text: &str, n: usize| tr(text).replace("{count}", &n.to_string());
        let size = [count("{count} blocks", self.board.nodes.len()), count("{count} links", self.board.links.len())];
        let name = format!("{}: {}", tr("Canvas"), size.join(", "));
        // (with how far the core's latency round is)
        let info = match self.progress.is_empty() {
            true => size.join(" · "),
            false => format!("{} · {}", size.join(" · "), self.progress),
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
                    ground(bounds, window, cx);
                    if animate {
                        window.request_animation_frame();
                    }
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
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble {
                            pu.update(cx, |p, cx| p.mouse_up(e, window, cx));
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
                t.edit(cx, |t| {
                    t.board.delete_selected();
                });
            }))
            .on_action(cx.listener(|t, _: &Duplicate, _, cx| {
                t.edit(cx, |t| {
                    t.board.duplicate_selected();
                });
            }))
            .on_action(cx.listener(|t, _: &Group, _, cx| {
                t.edit(cx, |t| {
                    t.board.group_selected();
                });
            }))
            .on_action(cx.listener(|t, _: &Rename, window, cx| {
                if !t.inspecting() {
                    t.rename_selected(window, cx)
                }
            }))
            .on_action(cx.listener(|t, _: &Undo, _, cx| {
                t.edit(cx, |t| {
                    t.undo();
                });
            }))
            .on_action(cx.listener(|t, _: &Redo, _, cx| {
                t.edit(cx, |t| {
                    t.redo();
                });
            }))
            .on_action(cx.listener(|t, _: &SelectAll, _, cx| {
                t.edit(cx, |t| {
                    t.board.select_all();
                });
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
            .on_action(cx.listener(|t, _: &Cancel, window, cx| {
                if t.board.gesture == Gesture::Idle && t.inspecting() {
                    t.close_inspect(window, cx);
                } else if t.board.gesture == Gesture::Idle {
                    t.board.selected.clear();
                    t.board.selected_links.clear();
                    t.end_way(cx);
                } else {
                    t.board.cancel();
                }
                cx.notify();
            }))
            .on_action(cx.listener(|t, _: &NudgeLeft, _, cx| {
                t.edit(cx, |t| {
                    t.board.nudge(-GRID, 0.0);
                });
            }))
            .on_action(cx.listener(|t, _: &NudgeRight, _, cx| {
                t.edit(cx, |t| {
                    t.board.nudge(GRID, 0.0);
                });
            }))
            .on_action(cx.listener(|t, _: &NudgeUp, _, cx| {
                t.edit(cx, |t| {
                    t.board.nudge(0.0, -GRID);
                });
            }))
            .on_action(cx.listener(|t, _: &NudgeDown, _, cx| {
                t.edit(cx, |t| {
                    t.board.nudge(0.0, GRID);
                });
            }))
            // (Alt pressed or let go while the pointer rests)
            .on_modifiers_changed(cx.listener(|t, e: &gpui::ModifiersChangedEvent, _, cx| {
                if t.board.hold_alt(e.modifiers.alt) {
                    cx.notify();
                }
            }))
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(c.surface_container_lowest)
            .child(surface)
            .children(self.spoken_blocks(window, cx))
            // (notes over the links, under the blocks; the minimap over both)
            .children(notes)
            .children(board)
            .child(sheet(top))
            .children(self.inspect_marks(&c))
            .children(self.minimap_view(&c, &tints, cx))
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
            .children((!self.inspecting()).then(|| self.toolbar(window, cx)))
            .children(self.focus_frame(&c, window))
            .children(self.regroup_hint(&c))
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
        // (the dialog and the dock outside the canvas's keys: typing in them does not move blocks)
        div()
            .relative()
            .size_full()
            .child(el)
            .children(self.find_bar(cx))
            .children(self.inspect_dock(window, cx))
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
    fn alt_and_the_menu_change_a_blocks_group(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
            crate::ui::menu::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| CanvasPage::new(cx));
        cx.simulate_resize(gpui::size(px(1200.), px(900.)));
        let menu = json!({"head": [{"action": "group.make", "title": "Group blocks"}], "cut": true, "tail": true});
        let node =
            |key: &str, x: f32, y: f32| json!({"key": key, "kind": 1, "title": key, "x": x, "y": y, "menu": menu});
        let nodes = [node("a", 0., 0.), node("b", 0., 300.), node("c", 700., 0.)];
        let group = json!({"id": "g", "name": "Box", "members": ["a", "b"]});
        let (core, mut heard) = crate::panel::link::Sender::heard();
        heard.set_read_timeout(Some(std::time::Duration::from_millis(300))).unwrap();
        // what the core was told about groups since the last time
        let mut regrouped = || {
            let (mut all, mut buf) = (vec![], [0; 4096]);
            while let Ok(n @ 1..) = std::io::Read::read(&mut heard, &mut buf) {
                all.extend_from_slice(&buf[..n]);
            }
            let said = String::from_utf8(all).unwrap();
            let said = said.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap());
            said.filter(|v| v["cmd"].as_str().unwrap().starts_with("group")).collect::<Vec<_>>()
        };
        page.update_in(cx, |p, window, cx| {
            p.core = Some(core);
            p.core_canvas(&json!({"nodes": nodes, "links": [], "groups": [group]}), cx);
            window.focus(&p.focus, cx);
        });
        cx.run_until_parked();
        let at = |cx: &mut gpui::VisualTestContext, key: &str| {
            page.read_with(cx, |p, _| {
                let r = p.view.rect_to_screen(&p.board.nodes.iter().find(|n| n.key == key).unwrap().rect());
                p.bounds.unwrap().origin + point(px(r.x + r.w / 2.), px(r.y + r.h / 2.))
            })
        };
        let (none, alt) = (Modifiers::default(), Modifiers { alt: true, ..Default::default() });
        let hint = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.debug_bounds("regroup-hint").is_some()
        };
        // c onto a, in the box: the hint, then Alt pressed without the pointer moving
        let (from, to) = (at(cx, "c"), at(cx, "a"));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        assert!(!hint(cx));
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        assert!(hint(cx) && page.read_with(cx, |p, _| !p.board.takes_drop(0)));
        cx.simulate_modifiers_change(alt);
        assert!(hint(cx) && page.read_with(cx, |p, _| p.board.takes_drop(0)));
        cx.simulate_mouse_up(to, MouseButton::Left, alt);
        assert!(!hint(cx));
        assert_eq!(regrouped(), [json!({"cmd": "group_add", "id": "g", "key": "c"})]);
        // out again from the menu: the row after "Group blocks" (which one block alone cannot do)
        let on = at(cx, "c");
        cx.simulate_mouse_down(on, MouseButton::Right, none);
        cx.simulate_mouse_up(on, MouseButton::Right, none);
        cx.run_until_parked();
        cx.simulate_keystrokes("down down enter");
        cx.executor().advance_clock(crate::ui::motion::EXIT * 2);
        cx.run_until_parked();
        assert_eq!(regrouped(), [json!({"cmd": "group_remove", "keys": ["c"]})]);
        // (in none now: its menu has no such row)
        assert!(page.read_with(cx, |p, _| !p.board.can_leave_group()));
    }

    #[gpui::test]
    fn a_cards_news_reaches_its_block(cx: &mut TestAppContext) {
        let page = cx.new(CanvasPage::new);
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
    fn a_board_that_waited_does_not_come_over_a_newer_one(cx: &mut TestAppContext) {
        let page = cx.new(CanvasPage::new);
        page.update(cx, |p, cx| {
            let board = |keys: &[&str]| {
                let nodes: Vec<_> = keys.iter().map(|k| json!({"key": k, "kind": 0, "title": k})).collect();
                json!({"nodes": nodes, "links": []})
            };
            p.pending = Some(board(&["old"]));
            p.core_canvas(&board(&["a", "b"]), cx);
            assert!(p.pending.is_none());
            // (a deleted block the core still has is back with its board)
            p.board.nodes.retain(|n| n.key != "b");
            p.core_canvas(&board(&["a", "b"]), cx);
            assert_eq!(p.board.nodes.len(), 2);
        });
    }

    #[gpui::test]
    fn a_way_stays_only_while_the_board_is_wired_the_same(cx: &mut TestAppContext) {
        let page = cx.new(CanvasPage::new);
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
            let (page, cx) = cx.add_window_view(|_, cx| CanvasPage::new(cx));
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
