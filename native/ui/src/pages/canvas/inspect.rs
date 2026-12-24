//! The inspection mode: the board is looked at and not changed, with a dock in the toolbar's place. Two things can be
//! asked there: whether one block leads to another (A and B, picked on the board), and which way a card's rules send
//! a site. The core answers (ev "link_check", "rule_test"), and the way stays lit until the mode ends.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, AppContext, Bounds, ClickEvent, Context, Entity, Focusable, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window,
    canvas, div, prelude::*, px,
};
use routedock_core::i18n::tr;
use serde_json::{Value, json};

use super::{
    CanvasPage, act,
    rules::{CLIENT, HOST, PORT, PROGRAM, question},
};
use crate::{
    canvas::{
        board::{Hit, Node, Pin},
        geom::{P, Rect},
        groups::{Group, STANDIN},
    },
    theme::{ColorRoles, Theme, shape, typescale},
    ui::{
        Button, ButtonGroup, ButtonStyle, Icon, IconButton, StyledExt, TextField, elevation, focus_shown_inside,
        loading::LoadingIndicator,
        menu::MenuEntry,
        motion,
        ripple::{self, Ripple, RippleExt},
        select::Dropdown,
        text_field::TextChanged,
    },
};

/// its width where there is room, the room around it, and from the canvas's bottom
const WIDTH: f32 = 720.0;
const AROUND: f32 = 16.0;
/// from the canvas's bottom to over the toolbar
pub(super) const BELOW: f32 = 96.0;
/// a dock this wide has its parts side by side
const WIDE: f32 = 640.0;
/// the least room worth moving a way into
const LEAST: f32 = 160.0;
/// a press that moved less than this is a click
const STILL: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum What {
    /// whether A leads to B
    Link,
    /// which way the rules send a site
    Rules,
}

/// What the dock says: its lines, whether that is good or bad news, the links it is about.
#[derive(Clone, Default)]
struct Said {
    text: String,
    good: Option<bool>,
    wires: Vec<usize>,
}

pub(super) struct Inspect {
    what: What,
    /// A and B, by their keys, and which of them the next block pressed is
    ends: [Option<String>; 2],
    next: usize,
    linked: Option<Said>,
    fields: [Entity<TextField>; 4],
    _typed: [Subscription; 4],
    /// the block the rules are asked of ("": the first that has any)
    from: String,
    /// the program's and the client's boxes show
    more: bool,
    ruled: Option<Said>,
    /// the last question, its number, and whether its answer is still to come
    asked: Option<Value>,
    round: u64,
    waiting: bool,
    /// where the pointer went down, and on what
    pressed: Option<(P, Option<String>)>,
    closing: bool,
    /// where the dock is in the window
    at: Rc<Cell<Option<Bounds<Pixels>>>>,
    scroll: gpui::ScrollHandle,
}

impl Inspect {
    fn said(&self) -> Option<&Said> {
        match self.what {
            What::Link => self.linked.as_ref(),
            What::Rules => self.ruled.as_ref(),
        }
    }
}

/// A menu's rows that start the mode at the block (or group) `key`.
pub(super) fn entries(key: &str, rules: bool, page: &WeakEntity<CanvasPage>) -> Vec<MenuEntry> {
    let open = |label: &str, icon: &'static str, what: What| {
        let (page, key) = (page.clone(), key.to_string());
        MenuEntry::item(tr(label), move |window: &mut Window, cx: &mut gpui::App| {
            let _ = page.update(cx, |p, cx| p.open_inspect(what, Some(key.clone()), window, cx));
        })
        .icon(icon)
    };
    let mut out = vec![open("Check a connection", "swap_horiz", What::Link)];
    if rules {
        out.push(open("Test rules", "alt_route", What::Rules));
    }
    out
}

impl CanvasPage {
    /// Whether the mode is on.
    pub(super) fn inspecting(&self) -> bool {
        self.inspect.as_ref().is_some_and(|i| !i.closing)
    }

    /// An edit asked for by a key: none while the board is only looked at.
    pub(super) fn edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Self)) {
        if !self.inspecting() {
            f(self);
            cx.notify();
        }
    }

    /// Turns the mode on (or goes over to `what`), from the block `key` if there is one.
    pub(super) fn open_inspect(
        &mut self,
        what: What,
        key: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_find(window, cx);
        if !self.inspecting() {
            let fields = ["Site or address", "Port", "Program (optional)", "Client address (optional)"]
                .map(|l| cx.new(|cx| TextField::new(tr(l), cx)));
            fields[PORT].update(cx, |f, cx| f.set_text("443", cx));
            let _typed = [HOST, PORT, PROGRAM, CLIENT].map(|i| {
                // (what was wrong with it is being put right)
                cx.subscribe(&fields[i], |_, f, _: &TextChanged, cx| f.update(cx, |f, _| f.set_supporting(None, false)))
            });
            self.inspect = Some(Inspect {
                what,
                ends: [None, None],
                next: 0,
                linked: None,
                fields,
                _typed,
                from: String::new(),
                more: false,
                ruled: None,
                asked: None,
                round: 0,
                waiting: false,
                pressed: None,
                closing: false,
                at: Rc::default(),
                scroll: Default::default(),
            });
            self.board.cancel();
            self.board.selected.clear();
            self.board.selected_links.clear();
            self.board.selected_group = None;
        }
        self.look_at(what, cx);
        if let Some(key) = key {
            if let Some(i) = self.inspect.as_mut().filter(|_| what == What::Link) {
                i.next = 0;
            }
            self.pick(key, cx);
        }
        self.keys_to_dock(window, cx);
        cx.notify();
    }

    /// The toolbar's button: the mode with the one selected block, if there is one, as its start.
    pub(super) fn inspect_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let one = Some(&self.board.selected).filter(|s| s.len() == 1).and_then(|s| s.first());
        let key = one.and_then(|&id| self.board.node(id)).map(|n| n.key.clone()).filter(|k| !k.is_empty());
        self.open_inspect(What::Link, key, window, cx);
    }

    /// The keyboard where the next step is: on the board to pick blocks, or in the site's box.
    fn keys_to_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = &self.inspect else { return };
        let to = match i.what {
            What::Link => self.focus.clone(),
            What::Rules => i.fields[HOST].read(cx).focus_handle(cx),
        };
        self.take_keys(to, window, cx);
    }

    /// Shows the other of the two questions, with what was said about it.
    fn look_at(&mut self, what: What, cx: &mut Context<Self>) {
        let Some(i) = &mut self.inspect else { return };
        i.what = what;
        let wires = i.said().map(|s| s.wires.clone()).unwrap_or_default();
        self.light_only(wires);
        cx.notify();
    }

    pub(super) fn close_inspect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.inspect.as_mut().filter(|i| !i.closing) else { return };
        i.closing = true;
        self.end_way(cx);
        window.focus(&self.focus, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            let _ = this.update(cx, |p, cx| {
                if p.inspect.as_ref().is_some_and(|i| i.closing) {
                    p.inspect = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn light_only(&mut self, wires: Vec<usize>) {
        if !self.light(wires) {
            self.way = None;
        }
    }

    // ---- picking blocks ----

    /// The key of the block (or open group) at `s`.
    pub(super) fn key_at(&self, s: P) -> Option<String> {
        let id = match self.board.hit(self.view.to_world(s), self.view.zoom) {
            Hit::Pin(Pin { node, .. }) | Hit::Dot(Pin { node, .. }) | Hit::OutDot(Pin { node, .. }) => node,
            Hit::Node(id) | Hit::Fold(id) | Hit::Switch(id) => id,
            Hit::Group(i) => return Some(format!("{STANDIN}{}", self.board.groups[i].key)),
            Hit::Link(_) | Hit::Bend { .. } | Hit::Empty => return None,
        };
        self.board.node(id).map(|n| n.key.clone()).filter(|k| !k.is_empty())
    }

    /// The left button went down in the mode: a block is picked when it comes up in place, a drag moves the view.
    pub(super) fn inspect_press(&mut self, s: P, clicks: usize) {
        let key = self.key_at(s).filter(|_| clicks < 2);
        if let Some(i) = &mut self.inspect {
            i.pressed = Some((s, key));
        }
    }

    /// It came up at `at` (window coordinates).
    pub(super) fn inspect_release(&mut self, at: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.local(at);
        let Some((from, Some(key))) = self.inspect.as_mut().and_then(|i| i.pressed.take()) else { return };
        if (s.0 - from.0).hypot(s.1 - from.1) < STILL {
            self.pick_at(key, at, window, cx);
        }
    }

    /// The block (or group) `key` pressed at `at`. The rules are asked of a block, so a group gives the one inside
    /// that has any, or a menu of them there.
    fn pick_at(&mut self, key: String, at: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let rules = self.inspect.as_ref().is_some_and(|i| i.what == What::Rules);
        let mut inside = key.strip_prefix(STANDIN).filter(|_| rules).map_or(vec![], |g| self.asked_inside(g));
        if inside.len() < 2 {
            return self.pick(inside.pop().map_or(key, |b| b.0), cx);
        }
        let page = cx.entity().downgrade();
        let row = |(key, name): (String, String)| {
            let page = page.clone();
            MenuEntry::item(name, move |_: &mut Window, cx: &mut gpui::App| {
                let _ = page.update(cx, |p, cx| p.pick(key.clone(), cx));
            })
        };
        let entries = inside.into_iter().map(row).collect();
        self.show_menu(entries, at, gpui::Anchor::TopLeft, window, cx);
    }

    /// The block `key` picked: A, then B (which a further one replaces); or the block whose rules are asked.
    pub(super) fn pick(&mut self, key: String, cx: &mut Context<Self>) {
        let askable = self.askable(&key);
        let Some(i) = &mut self.inspect else { return };
        match i.what {
            What::Link => {
                i.ends[i.next] = Some(key);
                i.next = 1;
                self.ask_link();
            }
            What::Rules if askable => {
                i.from = key;
                if !i.fields[HOST].read(cx).text().trim().is_empty() {
                    let _ = self.ask_rules(cx);
                }
            }
            What::Rules => {
                let text = tr("The rule test starts at a card, a router or an IF");
                (i.asked, i.ruled, i.waiting) = (None, Some(Said { text, ..Default::default() }), false);
                self.light_only(vec![]);
            }
        }
        cx.notify();
    }

    /// Block `id` picked by the keyboard or a screen reader.
    pub(super) fn pick_block(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.board.node(id).map(|n| n.key.clone()).filter(|k| !k.is_empty()) else { return };
        let (Some(b), Some((x, y))) = (self.bounds, self.under_title(id)) else { return };
        self.pick_at(key, b.origin + gpui::point(px(x), px(y)), window, cx);
    }

    fn askable(&self, key: &str) -> bool {
        self.asked_blocks().any(|(n, _)| n.key == key)
    }

    /// Every block, those in a collapsed group with that group.
    fn all_blocks(&self) -> impl Iterator<Item = (&Node, Option<&Group>)> {
        let folded = self.mine.groups.iter().flat_map(|g| g.inside.iter().map(move |n| (n, Some(g))));
        self.mine.nodes.iter().map(|n| (n, None)).chain(folded)
    }

    /// The blocks the rule tester can start at (those in a collapsed group too).
    fn asked_blocks(&self) -> impl Iterator<Item = (&Node, Option<&Group>)> {
        self.all_blocks().filter(|(n, _)| n.menu.as_ref().is_some_and(|m| m.rules))
    }

    /// Those of them in the group `id`, collapsed or open: their keys and names.
    fn asked_inside(&self, id: &str) -> Vec<(String, String)> {
        let Some(g) = self.mine.groups.iter().find(|g| g.key == id) else { return vec![] };
        let inside = self.asked_blocks().filter(|(n, _)| g.members.contains(&n.id));
        inside.map(|(n, _)| (n.key.clone(), n.title.clone())).collect()
    }

    /// What is called `key` now (None: it is gone).
    fn name_of(&self, key: &str) -> Option<String> {
        if let Some(id) = key.strip_prefix(STANDIN) {
            return self.board.groups.iter().find(|g| g.key == id).map(|g| g.name.clone());
        }
        self.all_blocks().find(|(n, _)| n.key == key).map(|(n, _)| n.title.clone())
    }

    // ---- questions and answers ----

    fn ask_link(&mut self) {
        let Some(i) = &mut self.inspect else { return };
        if let [Some(a), Some(b)] = &i.ends {
            let v = json!({"cmd": "link_check", "a": a, "b": b});
            self.send(v);
        } else {
            i.linked = None;
            self.light_only(vec![]);
        }
    }

    /// Asks the core which way the site goes; or which box is wrong and why.
    fn ask_rules(&mut self, cx: &mut Context<Self>) -> Result<(), (usize, String)> {
        let first = self.asked_blocks().next().map(|(n, _)| n.key.clone());
        let known = self.inspect.as_ref().is_some_and(|i| self.askable(&i.from));
        let Some(i) = &mut self.inspect else { return Ok(()) };
        let Some(from) = known.then(|| i.from.clone()).or(first) else { return Ok(()) };
        let texts = i.fields.each_ref().map(|f| f.read(cx).text().to_string());
        i.asked = Some(question(&from, texts.each_ref().map(String::as_str))?);
        self.send_rules();
        cx.notify();
        Ok(())
    }

    fn send_rules(&mut self) {
        let Some(i) = &mut self.inspect else { return };
        let Some(mut v) = i.asked.clone() else { return };
        i.round += 1;
        i.waiting = true;
        v["ask"] = json!(i.round);
        self.send(v);
    }

    fn run_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Err((at, why)) = self.ask_rules(cx) else { return };
        let Some(i) = &mut self.inspect else { return };
        i.more |= at == PROGRAM || at == CLIENT;
        let field = i.fields[at].clone();
        field.update(cx, |f, cx| {
            f.set_supporting(Some(why.into()), true);
            window.focus(&f.focus_handle(cx), cx);
            cx.notify();
        });
        cx.notify();
    }

    /// The core's answer (ev "link_check" or "rule_test"): its words, and the links of the way.
    pub fn inspect_answer(&mut self, v: &Value, cx: &mut Context<Self>) {
        let Some(i) = self.inspect.as_mut().filter(|i| !i.closing) else { return };
        let what = if v["ev"] == "link_check" { What::Link } else { What::Rules };
        let said = Said {
            text: v["text"].as_str().unwrap_or("").to_string(),
            good: v["linked"].as_bool(),
            wires: v["links"].as_array().into_iter().flatten().filter_map(|l| Some(l.as_u64()? as usize)).collect(),
        };
        let wires = said.wires.clone();
        match what {
            What::Link if i.ends.iter().all(Option::is_some) => i.linked = Some(said),
            // (an answer to an earlier question)
            What::Rules if v["ask"].as_u64() == Some(i.round) => (i.ruled, i.waiting) = (Some(said), false),
            _ => return,
        }
        if i.what == what {
            self.light_only(wires);
        }
        cx.notify();
    }

    /// The board came anew, wired otherwise: what was asked is asked again.
    pub(super) fn inspect_again(&mut self) {
        let Some(i) = &self.inspect else { return };
        // (a block that has gone answers nothing)
        let asks = i.asked.as_ref().map(|q| self.askable(q["card"].as_str().unwrap_or("")));
        let gone = i.ends.each_ref().map(|e| e.as_ref().is_some_and(|k| self.name_of(k).is_none()));
        let Some(i) = &mut self.inspect else { return };
        for (end, gone) in i.ends.iter_mut().zip(gone) {
            if gone {
                *end = None;
            }
        }
        if let Some(empty) = i.ends.iter().position(Option::is_none) {
            i.next = empty;
        }
        if asks == Some(false) {
            (i.asked, i.ruled, i.waiting) = (None, None, false);
        }
        let ruled = i.asked.is_some() && (i.ruled.take().is_some() || i.waiting);
        if i.what == What::Link || i.linked.is_some() {
            self.ask_link();
        }
        if ruled {
            self.send_rules();
        }
    }

    // ---- where it is ----

    /// The dock's upper edge, from the canvas's.
    fn dock_top(&self) -> Option<f32> {
        let at = self.inspect.as_ref().filter(|i| !i.closing)?.at.get()?;
        Some(f32::from(at.top() - self.bounds?.top()))
    }

    /// How high the canvas's own bars reach from its lower edge.
    pub fn bars(&self) -> f32 {
        if let Some(top) = self.dock_top() {
            return self.size().1 - top;
        }
        if self.finder.as_ref().is_some_and(|f| !f.closing) { super::find::TOP } else { BELOW - 16.0 }
    }

    /// The part of the canvas (from its top left corner) that neither the toolbar nor the dock covers.
    pub(super) fn open_part(&self) -> (f32, f32) {
        let (w, h) = self.size();
        match self.dock_top() {
            Some(top) if top >= LEAST => (w, top),
            _ => (w, (h - BELOW).max(h / 2.0)),
        }
    }

    // ---- what is drawn ----

    /// The menu in the mode: for the block `key`, or for the board.
    pub(super) fn inspect_menu(&self, key: Option<String>, page: WeakEntity<Self>) -> Vec<MenuEntry> {
        let mut out = vec![];
        if let Some(key) = key {
            for (end, label) in ["Start here (A)", "End here (B)"].into_iter().enumerate() {
                let (page, key) = (page.clone(), key.clone());
                out.push(MenuEntry::item(tr(label), move |_: &mut Window, cx: &mut gpui::App| {
                    let _ = page.update(cx, |p, cx| {
                        p.look_at(What::Link, cx);
                        if let Some(i) = &mut p.inspect {
                            i.next = end;
                        }
                        p.pick(key.clone(), cx);
                        // (the other end is still to be picked)
                        if let Some(i) = p.inspect.as_mut().filter(|i| i.ends[0].is_none()) {
                            i.next = 0;
                        }
                    });
                }));
            }
            if self.askable(&key) {
                out.extend(entries(&key, true, &page).pop());
            }
            out.push(MenuEntry::Separator);
        }
        let fit = act(page.clone(), |p| {
            p.fit();
            true
        });
        out.push(MenuEntry::item(tr("Fit"), fit).icon("unfold_more").shortcut("Ctrl+0"));
        let end = move |window: &mut Window, cx: &mut gpui::App| {
            let _ = page.update(cx, |p, cx| p.close_inspect(window, cx));
        };
        out.push(MenuEntry::item(tr("End the inspection"), end).icon("close").shortcut("Esc"));
        out
    }

    /// Rings around the picked blocks, with A and B (or where the rules start) at their corners.
    pub(super) fn inspect_marks(&self, c: &ColorRoles) -> Vec<AnyElement> {
        let Some(i) = self.inspect.as_ref().filter(|i| !i.closing) else { return vec![] };
        let picked: Vec<(&String, usize)> = match i.what {
            What::Link => i.ends.iter().enumerate().filter_map(|(n, e)| Some((e.as_ref()?, n))).collect(),
            What::Rules => (!i.from.is_empty()).then_some((&i.from, 0)).into_iter().collect(),
        };
        let place = |key: &str| -> Option<Rect> {
            let b = &self.board;
            // (in a collapsed group: at the block that stands in for it)
            let open =
                || b.group_rect(b.groups.iter().position(|g| Some(g.key.as_str()) == key.strip_prefix(STANDIN))?);
            b.shown_as(key).map(Node::rect).or_else(open)
        };
        let mark = |(key, n): (&String, usize)| {
            let r = self.view.rect_to_screen(&place(key)?).inflate(3.0);
            let (fill, on) = end_colors(n, c);
            let badge = match i.what {
                What::Link => badge(n, fill, on),
                What::Rules => badge_box(fill).child(Icon::new("alt_route").size(px(16.)).color(on)),
            };
            let ring = div()
                .size_full()
                .border_2()
                .border_color(fill)
                .rounded(px(12.0 * self.view.zoom + 3.0))
                .child(badge.absolute().left(px(-12.)).top(px(-12.)));
            let id = SharedString::from(format!("mark-{n}-{key}"));
            let ring = motion::appear(ring, id, true, motion::From::Below(0.0));
            let at = div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h));
            Some(at.child(ring).into_any_element())
        };
        picked.into_iter().filter_map(mark).collect()
    }

    pub(super) fn inspect_dock(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let i = self.inspect.as_ref()?;
        let c = *Theme::colors(cx);
        let (w, h) = self.size();
        let width = WIDTH.min(w - 2.0 * AROUND);
        let wide = width >= WIDE;
        let place = i.at.clone();
        let body = match i.what {
            What::Link => self.link_body(i, wide, &c, window, cx),
            What::Rules => self.rules_body(i, wide, &c, cx),
        };
        let kinds = ButtonGroup::new("inspect-what", tr("What to inspect"), i.what as usize)
            .item(tr("Check a connection"), Some("swap_horiz"))
            .item(tr("Test rules"), Some("alt_route"))
            .on_select(cx.listener(|t, n: &usize, window, cx| {
                let what = if *n == 0 { What::Link } else { What::Rules };
                t.look_at(what, cx);
                if window.last_input_was_keyboard() {
                    // (the arrows still go through the choices)
                    return;
                }
                t.keys_to_dock(window, cx);
            }));
        let dock = div()
            .id("inspect-dock")
            .debug_selector(|| "inspect-dock".into())
            .role(Role::Group)
            .aria_label(tr("Inspection mode"))
            .occlude()
            .w_full()
            .max_h(px((h - 2.0 * AROUND).max(LEAST)))
            .overflow_y_scroll()
            .track_scroll(&i.scroll)
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .rounded(shape::EXTRA_LARGE)
            .bg(c.surface_container_low)
            .shadow(elevation(&c, 3))
            .on_key_down(cx.listener(|t, e: &gpui::KeyDownEvent, window, cx| match e.keystroke.key.as_str() {
                // (Enter in a field; a focused button takes its own)
                "enter"
                    if t.inspect.as_ref().is_some_and(|i| i.fields.iter().any(|f| f.read(cx).is_focused(window))) =>
                {
                    t.run_rules(window, cx)
                }
                "escape" => {
                    cx.stop_propagation();
                    t.close_inspect(window, cx)
                }
                _ => {}
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .when(wide, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .pl(px(8.))
                                .type_style(typescale::TITLE_MEDIUM)
                                .text_color(c.on_surface)
                                .child(tr("Inspection mode")),
                        )
                    })
                    .child(div().flex_1().min_w(px(0.)).child(kinds))
                    .child(
                        IconButton::new("inspect-close", "close", tr("End the inspection"))
                            .on_click(cx.listener(|t, _: &ClickEvent, window, cx| t.close_inspect(window, cx))),
                    ),
            )
            .child(body)
            .children(self.inspect_words(i, &c));
        let measure = canvas(
            move |b, window, _| {
                // (what goes by its height is drawn again once it is known)
                if place.replace(Some(b)).map(|p| p.size.height) != Some(b.size.height) {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        );
        Some(
            div().absolute().bottom(px(AROUND)).left_0().right_0().flex().justify_center().child(
                div()
                    .relative()
                    .w(px(width))
                    .child(measure.absolute().inset_0())
                    .child(motion::appear(dock, "inspect-in", !i.closing, motion::From::Below(24.0)))
                    .when(!i.closing, |d| {
                        d.child(
                            crate::ui::scrollbar::over("inspect-dock", &i.scroll)
                                .behind(c.surface_container_low)
                                .rounded(shape::EXTRA_LARGE),
                        )
                    }),
            ),
        )
    }

    /// The two ends: pressed, the next block picked goes there.
    fn link_body(
        &self,
        i: &Inspect,
        wide: bool,
        c: &ColorRoles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut slot = |n: usize| {
            let id = SharedString::from(["inspect-a", "inspect-b"][n]);
            let name = i.ends[n].as_ref().and_then(|k| self.name_of(k));
            let (letter, roles) = (["A", "B"][n], *c);
            let empty = tr("Press a block");
            let spoken = format!("{letter}: {}", name.as_deref().unwrap_or(&empty));
            let next = i.next == n;
            let text = if name.is_some() { c.on_surface } else { c.on_surface_variant };
            let (fill, on) = end_colors(n, c);
            let line = motion::color(&format!("{id}-line"), if next { fill } else { c.outline_variant }, window, cx);
            let press = ripple::state(&id, window, cx);
            let r = Ripple::new(&id, &press, c.on_surface, cx).radius(shape::MEDIUM);
            let base = c.surface_container_low;
            ripple::track(
                div()
                    .id(id.clone())
                    .debug_selector(|| id.to_string())
                    .role(Role::Button)
                    .aria_label(spoken)
                    .aria_toggled(if next { gpui::Toggled::True } else { gpui::Toggled::False })
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(56.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(shape::MEDIUM)
                    .border(if next { px(2.) } else { px(1.) })
                    .border_color(line)
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(move |s| focus_shown_inside(s, &roles, base, roles.on_surface))
                    .child(badge(n, fill, on))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .type_style(typescale::BODY_LARGE)
                            .text_color(text)
                            .child(crate::ui::cut(format!("{id}-name"), name.unwrap_or(empty))),
                    )
                    .on_click(cx.listener(move |t, _: &ClickEvent, window, cx| {
                        if let Some(i) = &mut t.inspect {
                            i.next = n;
                        }
                        // (on to the board, to pick it there)
                        window.focus(&t.focus, cx);
                        cx.notify();
                    })),
                press,
            )
            .ripple(r)
        };
        let (a, b) = (slot(0), slot(1));
        let swap = IconButton::new("inspect-swap", if wide { "swap_horiz" } else { "swap_vert" }, tr("Swap A and B"))
            .disabled(i.ends.iter().all(Option::is_none))
            .on_click(cx.listener(|t, _: &ClickEvent, _, cx| {
                if let Some(i) = &mut t.inspect {
                    i.ends.swap(0, 1);
                    i.next = i.ends.iter().position(Option::is_none).unwrap_or(1);
                }
                t.ask_link();
                cx.notify();
            }));
        let row = div().flex().items_center().gap(px(8.));
        if wide {
            row.child(a).child(swap).child(b).into_any_element()
        } else {
            // (each a row of its own: a flex child of a column takes its height, not its width, from flex)
            let ends = [a, b].map(|s| div().flex().child(s));
            row.child(div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(8.)).children(ends))
                .child(swap)
                .into_any_element()
        }
    }

    fn rules_body(&self, i: &Inspect, wide: bool, c: &ColorRoles, cx: &mut Context<Self>) -> AnyElement {
        // (one that is not seen on the board: with the group it is in)
        let name = |n: &Node, g: Option<&Group>| match g {
            Some(g) => format!("{} · {}", n.title, g.name),
            None => n.title.clone(),
        };
        let blocks: Vec<(String, SharedString)> =
            self.asked_blocks().map(|(n, g)| (n.key.clone(), name(n, g).into())).collect();
        if blocks.is_empty() {
            return div()
                .type_style(typescale::BODY_MEDIUM)
                .text_color(c.on_surface_variant)
                .child(tr("No cards yet"))
                .into_any_element();
        }
        let names: Vec<SharedString> = blocks.iter().map(|b| b.1.clone()).collect();
        let now = blocks.iter().position(|b| b.0 == i.from).unwrap_or(0);
        let from = Dropdown::new("inspect-from", tr("Start block"), &names, now).on_pick(cx.listener(
            move |t, n: &usize, _, cx| {
                if let Some(b) = blocks.get(*n) {
                    t.pick(b.0.clone(), cx);
                }
            },
        ));
        let mut from = Some(from);
        let [host, port, program, client] = i.fields.clone();
        let more = IconButton::new("inspect-more", "tune", tr("Program and client")).selected(i.more).on_click(
            cx.listener(|t, _: &ClickEvent, _, cx| {
                if let Some(i) = &mut t.inspect {
                    i.more = !i.more;
                    cx.notify();
                }
            }),
        );
        let run = Button::new("inspect-run", tr("Test"))
            .style(ButtonStyle::Filled)
            .on_click(cx.listener(|t, _: &ClickEvent, window, cx| t.run_rules(window, cx)));
        let grow = || div().flex_1().min_w(px(0.));
        // (buttons beside a box: at the middle of its 56)
        let beside = || div().flex_none().h(px(56.)).flex().items_center();
        let row = || div().flex().items_start().gap(px(8.));
        let site = row()
            .children(from.take_if(|_| wide).map(|f| div().w(px(200.)).flex_none().child(f)))
            .child(grow().child(host))
            .child(div().w(px(if wide { 96. } else { 88. })).flex_none().child(port));
        let column = div().flex().flex_col().gap(px(12.));
        if wide {
            column
                .child(site.child(beside().child(more)).child(beside().child(run)))
                .when(i.more, |d| d.child(row().child(grow().child(program)).child(grow().child(client))))
        } else {
            column
                .children(from)
                .child(site)
                .when(i.more, |d| d.child(program).child(client))
                .child(div().flex().items_center().justify_between().child(more).child(run))
        }
        .into_any_element()
    }

    /// What was found, or what to do next.
    fn inspect_words(&self, i: &Inspect, c: &ColorRoles) -> Option<AnyElement> {
        let waiting = i.waiting && i.what == What::Rules;
        let hint = match i.what {
            _ if waiting => tr("Checking…"),
            What::Link => tr(match i.next {
                0 => "Press the block to start from (A) on the canvas",
                _ => "Press the block it should reach (B) on the canvas",
            }),
            What::Rules => tr("Names, GeoIP and Geosite are looked up as the card does"),
        };
        let said = i.said().filter(|_| !waiting);
        let text = said.map_or(hint, |s| s.text.clone());
        let mark = match said.map(|s| s.good) {
            Some(Some(true)) => Some(("check", c.primary)),
            Some(Some(false)) => Some(("close", c.error)),
            Some(None) => Some(("info", c.on_surface_variant)),
            None => None,
        };
        let mut lines = text.lines().map(|l| SharedString::from(l.to_string()));
        let first = lines.next()?;
        let (style, color) = match said {
            Some(_) => (typescale::TITLE_SMALL, c.on_surface),
            None => (typescale::BODY_MEDIUM, c.on_surface_variant),
        };
        let words = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().type_style(style).text_color(color).child(first))
            .children(
                lines.map(|l| div().type_style(typescale::BODY_MEDIUM).text_color(c.on_surface_variant).child(l)),
            );
        let row = div()
            .id("inspect-answer")
            .debug_selector(|| "inspect-answer".into())
            .role(Role::Status)
            .aria_label(text.clone())
            .px(px(8.))
            .flex()
            .items_start()
            .gap(px(12.))
            .children(mark.map(|(icon, color)| Icon::new(icon).size(px(20.)).color(color)))
            .when(waiting, |d| d.child(LoadingIndicator::new("inspect-wait", tr("Checking…")).size(px(24.))))
            .child(words);
        Some(motion::changed(row, "inspect-answer", &text).into_any_element())
    }
}

fn end_colors(n: usize, c: &ColorRoles) -> (Hsla, Hsla) {
    if n == 0 { (c.primary, c.on_primary) } else { (c.tertiary, c.on_tertiary) }
}

fn badge_box(fill: Hsla) -> gpui::Div {
    div().flex_none().size(px(24.)).rounded_full().bg(fill).flex().items_center().justify_center()
}

/// "A" or "B" in its colour
fn badge(n: usize, fill: Hsla, on: Hsla) -> gpui::Div {
    badge_box(fill).type_style(typescale::LABEL_LARGE).text_color(on).child(["A", "B"][n])
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, size};

    use super::*;

    /// a -> b, and c by itself; a and c can be asked for their rules
    fn open(cx: &mut TestAppContext, w: f32, h: f32) -> (Entity<CanvasPage>, &mut VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(Theme::build(Default::default(), cx.window_appearance()));
            cx.set_reduce_motion(true);
            crate::ui::menu::bind_keys(cx);
            crate::ui::text_field::bind_keys(cx);
            super::super::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| CanvasPage::new(cx));
        cx.simulate_resize(size(px(w), px(h)));
        page.update(cx, |p, cx| {
            p.attach_core(crate::panel::link::Sender::unheard());
            p.core_canvas(&board(&["a", "b", "c"]), cx);
        });
        frames(cx);
        (page, cx)
    }

    fn board(keys: &[&str]) -> Value {
        let node = |(i, key): (usize, &&str)| {
            json!({"key": key, "kind": 1, "title": key, "x": 0, "y": 400 * i, "ins": 1, "outs": 1,
                "menu": {"head": [], "sub": [], "rules": *key != "b"}})
        };
        let nodes: Vec<Value> = keys.iter().enumerate().map(node).collect();
        json!({"nodes": nodes, "links": [{"from": "a", "out": 0, "to": "b", "in": 0}]})
    }

    /// a, b and c with some of them in a collapsed group
    fn folded(members: &[&str]) -> Value {
        let mut v = board(&["a", "b", "c"]);
        v["groups"] = json!([{"id": "g", "name": "Home", "members": members, "collapsed": true}]);
        v
    }

    fn frames(cx: &mut VisualTestContext) {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| window.simulate_next_frame(cx));
        }
        cx.run_until_parked();
    }

    /// the middle of a block's head, in the window
    fn head(page: &Entity<CanvasPage>, cx: &mut VisualTestContext, key: &str) -> gpui::Point<Pixels> {
        page.read_with(cx, |p, _| {
            let n = p.board.nodes.iter().find(|n| n.key == key).unwrap();
            let r = p.view.rect_to_screen(&n.rect());
            p.bounds.unwrap().origin + point(px(r.x + r.w / 2.0), px(r.y + 10.0))
        })
    }

    fn ends(page: &Entity<CanvasPage>, cx: &mut VisualTestContext) -> (Option<String>, Option<String>, usize) {
        page.read_with(cx, |p, _| {
            let i = p.inspect.as_ref().unwrap();
            (i.ends[0].clone(), i.ends[1].clone(), i.next)
        })
    }

    #[gpui::test]
    fn blocks_are_picked_and_nothing_is_changed(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, 1000., 900.);
        assert!(cx.debug_bounds("canvas-tools").is_some());
        page.update_in(cx, |p, window, cx| p.open_inspect(What::Link, None, window, cx));
        frames(cx);
        assert!(cx.debug_bounds("canvas-tools").is_none(), "the dock is in its place");
        let s = |k: &str| Some(k.to_string());
        // A, then B; a further one is B
        let at = head(&page, cx, "a");
        cx.simulate_click(at, Modifiers::default());
        assert_eq!(ends(&page, cx), (s("a"), None, 1));
        for key in ["c", "b"] {
            let at = head(&page, cx, key);
            cx.simulate_click(at, Modifiers::default());
            assert_eq!(ends(&page, cx), (s("a"), s(key), 1));
        }
        // a drag on a block moves the view, not the block, and picks nothing
        let (pan, x) = page.read_with(cx, |p, _| (p.view.pan, p.board.nodes[2].x));
        let at = head(&page, cx, "c");
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(at + point(px(60.), px(0.)), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(at + point(px(60.), px(0.)), MouseButton::Left, Modifiers::default());
        assert_eq!(ends(&page, cx).1, s("b"));
        page.read_with(cx, |p, _| {
            assert!((p.view.pan.0 - pan.0 - 60.0).abs() < 0.5);
            assert_eq!(p.board.nodes[2].x, x);
        });
        // the keys neither, but Enter picks the block they are on
        cx.simulate_keystrokes("pagedown delete right enter");
        page.read_with(cx, |p, _| assert_eq!((p.board.nodes.len(), p.board.nodes[2].x), (3, x)));
        assert_eq!(ends(&page, cx).1, s("a"));
        // pressed again, a slot takes the next block
        let slot = cx.debug_bounds("inspect-a").unwrap().center();
        cx.simulate_click(slot, Modifiers::default());
        let at = head(&page, cx, "c");
        cx.simulate_click(at, Modifiers::default());
        assert_eq!(ends(&page, cx), (s("c"), s("a"), 1));
        // a block that has gone is no end any more
        page.update(cx, |p, cx| p.core_canvas(&board(&["a", "b"]), cx));
        assert_eq!(ends(&page, cx), (None, s("a"), 0));
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(motion::EXIT * 2);
        frames(cx);
        page.read_with(cx, |p, _| assert!(p.inspect.is_none()));
        assert!(cx.debug_bounds("canvas-tools").is_some());
    }

    #[gpui::test]
    fn the_way_is_lit_over_the_dock_until_the_mode_ends(cx: &mut TestAppContext) {
        for (w, h) in [(500., 690.), (1100., 800.)] {
            let (page, cx) = open(cx, w, h);
            page.update_in(cx, |p, window, cx| {
                p.open_inspect(What::Link, Some("a".into()), window, cx);
                p.pick("b".into(), cx);
                let said = json!({"ev": "link_check", "linked": true, "text": "Connected\na → b", "links": [0]});
                p.inspect_answer(&said, cx);
            });
            frames(cx);
            let dock = cx.debug_bounds("inspect-dock").unwrap();
            assert!(dock.left() >= px(16.) && dock.right() <= px(w - 16.) && dock.bottom() <= px(h - 16.));
            page.read_with(cx, |p, _| {
                for n in p.board.nodes.iter().filter(|n| n.key != "c") {
                    let r = p.view.rect_to_screen(&n.rect());
                    assert!(r.y >= 0.0 && r.y + r.h <= f32::from(dock.top()), "{r:?} {dock:?}");
                }
            });
            // a press on the empty board leaves it, and longer than a connection's way is lit
            cx.executor().advance_clock(super::super::WAY_FOR * 2);
            cx.simulate_click(point(px(20.), px(80.)), Modifiers::default());
            frames(cx);
            page.read_with(cx, |p, _| assert!(p.way.is_some()));
            page.update_in(cx, |p, window, cx| p.close_inspect(window, cx));
            cx.executor().advance_clock(motion::EXIT * 2);
            frames(cx);
            page.read_with(cx, |p, _| assert!(p.inspect.is_none() && p.way.is_none()));
        }
    }

    #[gpui::test]
    fn rules_are_asked_of_the_picked_block(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, 1000., 800.);
        // from a menu: the site's box has the keyboard once the menu has gone
        page.update_in(cx, |p, window, cx| {
            let entries = entries("c", true, &cx.entity().downgrade());
            p.show_menu(entries, point(px(50.), px(50.)), gpui::Anchor::TopLeft, window, cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("down down enter");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        frames(cx);
        cx.simulate_input("x.test");
        cx.simulate_keystrokes("enter");
        let round = page.read_with(cx, |p, cx| {
            let i = p.inspect.as_ref().unwrap();
            assert_eq!(i.fields[HOST].read(cx).text(), "x.test");
            assert_eq!(i.asked.as_ref().unwrap()["card"], "c");
            assert!(i.waiting);
            i.round
        });
        // a late answer to an earlier question is left out
        let answer = |page: &Entity<CanvasPage>, cx: &mut VisualTestContext, ask: u64| {
            let v = json!({"ev": "rule_test", "ask": ask, "text": "Rule", "links": []});
            page.update(cx, |p, cx| p.inspect_answer(&v, cx));
            page.read_with(cx, |p, _| p.inspect.as_ref().unwrap().ruled.is_some())
        };
        assert!(!answer(&page, cx, round - 1) && answer(&page, cx, round));
        // another block is asked at once; one without rules is refused in words
        page.update(cx, |p, cx| p.pick("a".into(), cx));
        page.read_with(cx, |p, _| {
            let i = p.inspect.as_ref().unwrap();
            assert_eq!((i.asked.as_ref().unwrap()["card"].as_str(), i.round), (Some("a"), round + 1));
        });
        page.update(cx, |p, cx| p.pick("b".into(), cx));
        page.read_with(cx, |p, _| {
            let i = p.inspect.as_ref().unwrap();
            assert!(i.from == "a" && !i.waiting && i.ruled.is_some());
        });
        // a wrong box is named, also one that was folded away
        page.update_in(cx, |p, window, cx| {
            let client = p.inspect.as_ref().unwrap().fields[CLIENT].clone();
            client.update(cx, |f, cx| f.set_text("me", cx));
            p.run_rules(window, cx);
            assert!(p.inspect.as_ref().unwrap().more);
        });
    }

    #[gpui::test]
    fn rules_are_asked_of_a_block_in_a_collapsed_group(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, 1000., 800.);
        let from = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.inspect.as_ref().unwrap().from.clone());
        let press = |cx: &mut VisualTestContext| {
            let at = head(&page, cx, "group:g");
            cx.simulate_click(at, Modifiers::default());
            frames(cx);
        };
        // one that has rules: the group's block gives it, and it is still among those to choose from
        page.update_in(cx, |p, window, cx| {
            p.core_canvas(&folded(&["b", "c"]), cx);
            p.open_inspect(What::Rules, None, window, cx);
            let all: Vec<_> = p.asked_blocks().map(|(n, g)| (n.key.as_str(), g.map(|g| g.name.as_str()))).collect();
            assert_eq!(all, [("a", None), ("c", Some("Home"))]);
        });
        frames(cx);
        press(cx);
        assert_eq!(from(cx), "c");
        page.read_with(cx, |p, _| assert!(p.menu.is_none()));
        // several: a menu of them, by the pointer and by the keyboard
        page.update(cx, |p, cx| p.core_canvas(&folded(&["a", "b", "c"]), cx));
        frames(cx);
        press(cx);
        assert_eq!(from(cx), "c", "nothing is picked yet");
        page.read_with(cx, |p, _| assert!(p.menu.is_some()));
        cx.simulate_keystrokes("down enter");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        frames(cx);
        let first = from(cx);
        page.update_in(cx, |p, window, cx| {
            assert!(p.menu.is_none());
            let id = p.board.groups[0].standin.unwrap();
            p.pick_block(id, window, cx);
            assert!(p.menu.is_some());
        });
        assert_eq!(first, "a");
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        frames(cx);
        // none: said in words
        page.update(cx, |p, cx| p.core_canvas(&folded(&["b"]), cx));
        frames(cx);
        press(cx);
        page.read_with(cx, |p, _| {
            let i = p.inspect.as_ref().unwrap();
            assert!(i.from == "a" && i.ruled.is_some() && p.menu.is_none());
        });
    }

    #[gpui::test]
    fn rules_are_asked_again_when_the_board_changes(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, 1000., 800.);
        page.update_in(cx, |p, window, cx| {
            p.open_inspect(What::Rules, None, window, cx);
            p.inspect.as_ref().unwrap().fields[HOST].clone().update(cx, |f, cx| f.set_text("x.test", cx));
            p.pick("c".into(), cx);
            let round = p.inspect.as_ref().unwrap().round;
            // (the card refused it: no way is lit)
            p.inspect_answer(&json!({"ev": "rule_test", "ask": round, "text": "No", "links": []}), cx);
            let mut wired = board(&["a", "b", "c"]);
            wired["links"] = json!([]);
            p.core_canvas(&wired, cx);
            let i = p.inspect.as_ref().unwrap();
            assert!(i.waiting && i.round == round + 1);
            // the block asked has gone: nothing is waited for
            p.core_canvas(&board(&["a", "b"]), cx);
            let i = p.inspect.as_ref().unwrap();
            assert!(!i.waiting && i.ruled.is_none() && i.round == round + 1);
        });
    }

    #[gpui::test]
    fn an_end_stays_when_its_group_is_collapsed(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, 1000., 800.);
        page.update_in(cx, |p, window, cx| {
            p.open_inspect(What::Link, Some("a".into()), window, cx);
            p.pick("b".into(), cx);
            p.core_canvas(&folded(&["b", "c"]), cx);
        });
        assert_eq!(ends(&page, cx), (Some("a".into()), Some("b".into()), 1));
    }
}
