//! The canvas page's notes and minimap. Notes: sticky notes on the board (the core keeps them; Rust app only),
//! moved by their top strip, typed into in place, sent after a pause in typing. Minimap: the board in a little box
//! at the top right, the part in view outlined; a press or drag on it brings that part into view.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use gpui::{
    AnyElement, AppContext, BorderStyle, Context, CursorStyle, Entity, Hsla, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, PathBuilder, Role, SharedString, Styled, Subscription, Window, canvas, div, point, prelude::*, px,
    size,
};
use routedock_core::i18n::tr;
use serde_json::json;

use super::{CanvasPage, FAR, groups, map_color};
use crate::{
    canvas::{
        board::Node,
        geom::{P, Rect},
        notes::{self, MAP_H, MAP_W, Map, NOTE_H, NOTE_W, Note},
        stack::Layer,
    },
    theme::{ColorRoles, color::Custom, typescale},
    ui::{
        StyledExt, TextArea, elevation, focus_shown_inside,
        icon::Icon,
        ripple::{self, Ripple, RippleExt},
        text_field::TextChanged,
    },
};

/// How long typing pauses before a note's text goes to the core.
const TYPING_PAUSE: Duration = Duration::from_millis(600);

/// The notes' state on the page: what the core sent, each one's text box, the one being moved.
#[derive(Default)]
pub(super) struct Notes {
    pub list: Vec<Note>,
    fields: HashMap<String, (Entity<TextArea>, Subscription)>,
    /// the note held by its strip: its id, where the press was (screen px) and how far it has moved
    drag: Option<(String, P, P)>,
    /// bumped by each keystroke, so only the last pause sends
    typing: u64,
    /// notes typed into whose text has not gone to the core yet (a board it sends meanwhile keeps what is typed)
    unsent: HashSet<String>,
    pub minimap: bool,
    /// the minimap is held (the view follows the pointer)
    map_held: bool,
}

impl CanvasPage {
    /// The notes in the core's canvas, with a text box each (one being typed into keeps what is typed).
    pub(super) fn set_notes(&mut self, canvas: &serde_json::Value, cx: &mut Context<Self>) {
        self.notes.list = notes::from_json(canvas);
        for n in self.notes.list.iter_mut().filter(|n| self.notes.unsent.contains(&n.id)) {
            if let Some((f, _)) = self.notes.fields.get(&n.id) {
                n.text = f.read(cx).text().to_string();
            }
        }
        let ids: Vec<String> = self.notes.list.iter().map(|n| n.id.clone()).collect();
        self.notes.fields.retain(|id, _| ids.contains(id));
        for n in self.notes.list.clone() {
            match self.notes.fields.get(&n.id) {
                Some((f, _)) => {
                    if !self.notes.unsent.contains(&n.id) {
                        f.update(cx, |f, cx| f.set_text(&n.text, cx));
                    }
                }
                None => {
                    let f = cx.new(|cx| {
                        let mut f = TextArea::new(cx).placeholder(tr("Note")).label(tr("Note"));
                        f.set_text(&n.text, cx);
                        f
                    });
                    let id = n.id.clone();
                    let sub = cx.subscribe(&f, move |this, _, e: &TextChanged, cx| this.note_typed(&id, &e.0, cx));
                    self.notes.fields.insert(n.id, (f, sub));
                }
            }
        }
    }

    /// A note's text changed: kept here now, sent once typing pauses.
    fn note_typed(&mut self, id: &str, text: &str, cx: &mut Context<Self>) {
        if let Some(n) = self.notes.list.iter_mut().find(|n| n.id == id) {
            n.text = text.to_string();
        }
        self.notes.typing += 1;
        self.notes.unsent.insert(id.to_string());
        let round = self.notes.typing;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let _ = this.update(cx, |this, _| {
                if this.notes.typing != round {
                    return;
                }
                // (another note may have been typed in just before)
                for id in std::mem::take(&mut this.notes.unsent) {
                    if let Some(n) = this.notes.list.iter().find(|n| n.id == id) {
                        this.send(json!({"cmd": "note", "op": "text", "id": id, "text": n.text}));
                    }
                }
            });
        })
        .detach();
    }

    fn delete_note(&mut self, id: &str) {
        self.notes.list.retain(|n| n.id != id);
        self.notes.fields.remove(id);
        self.send(json!({"cmd": "note", "op": "delete", "id": id, "x": 0, "y": 0}));
    }

    pub(super) fn send(&self, v: serde_json::Value) {
        if self.on_core() {
            self.core.as_ref().inspect(|c| c.send(&v));
        }
    }

    /// The pointer moved: a note held by its strip follows, or the view follows the held minimap. Whether it was
    /// one of those.
    pub(super) fn notes_pointer_moved(&mut self, s: P, held: bool) -> bool {
        if !held {
            return self.notes_pointer_up(s);
        }
        if let Some((_, from, by)) = &mut self.notes.drag {
            *by = (s.0 - from.0, s.1 - from.1);
            return true;
        }
        if self.notes.map_held {
            self.map_look(s);
            return true;
        }
        false
    }

    /// The button came up: a moved note goes where it was let go. Whether a note or the minimap was held.
    pub(super) fn notes_pointer_up(&mut self, s: P) -> bool {
        let held = self.notes.map_held;
        self.notes.map_held = false;
        let Some((id, from, _)) = self.notes.drag.take() else { return held };
        let z = self.view.zoom;
        let by = ((s.0 - from.0) / z, (s.1 - from.1) / z);
        if by.0.abs() + by.1.abs() < 1.0 {
            return true;
        }
        if let Some(n) = self.notes.list.iter_mut().find(|n| n.id == id) {
            n.x += by.0;
            n.y += by.1;
            let (x, y) = (n.x, n.y);
            self.send(json!({"cmd": "note", "op": "move", "id": id, "x": x, "y": y}));
        }
        true
    }

    /// The notes over the board.
    /// The notes, each with the open group whose box it lies on.
    pub(super) fn note_views(
        &self,
        c: &ColorRoles,
        stack: &[Layer],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(Option<usize>, AnyElement)> {
        let z = self.view.zoom;
        let (w, h) = self.size();
        let screen = Rect::new(0.0, 0.0, w, h);
        let on = c.on_tertiary_container;
        let mut out = Vec::new();
        for n in &self.notes.list {
            let by = match &self.notes.drag {
                Some((id, _, by)) if *id == n.id => *by,
                _ => (0.0, 0.0),
            };
            let (x, y) = (n.x + NOTE_W / 2.0 + by.0 / z, n.y + NOTE_H / 2.0 + by.1 / z);
            let mut open = stack.iter().rev().filter_map(|l| l.group);
            let on_group = open.find(|&g| self.board.group_rect(g).is_some_and(|r| r.contains((x, y))));
            let r = self.view.rect_to_screen(&n.rect());
            let r = Rect::new(r.x + by.0, r.y + by.1, r.w, r.h);
            if !r.inflate(200.0 * z).intersects(&screen) {
                continue;
            }
            let id = n.id.clone();
            let roles = *c;
            let close_id = SharedString::from(format!("note-x-{id}"));
            let press = ripple::state(&close_id, window, cx);
            let ripple = Ripple::new(&close_id, &press, on, cx).radius(px(13.0 * z));
            let close = ripple::track(
                div()
                    .id(close_id)
                    .role(Role::Button)
                    .aria_label(tr("Delete the note"))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(move |s| focus_shown_inside(s, &roles, on.opacity(0.0), on))
                    .size(px(26.0 * z))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|d| d.bg(on.opacity(0.08)))
                    .child(Icon::new("close").size(px(16.0 * z)).color(on))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |this, _, _, cx| {
                            this.delete_note(&id);
                            cx.notify();
                        }
                    })),
                press,
            )
            .ripple(ripple);
            let held = self.notes.drag.as_ref().is_some_and(|d| d.0 == n.id);
            let strip = div()
                .id(SharedString::from(format!("note-strip-{id}")))
                .flex()
                .items_center()
                .justify_between()
                .h(px(28.0 * z))
                .pl(px(12.0 * z))
                .pr(px(2.0 * z))
                .cursor(if held { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
                .zoomed_type(typescale::LABEL_SMALL, z)
                .text_color(on.opacity(crate::theme::tokens::state::QUIET))
                .child(tr("Note"))
                .child(close)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener({
                        let id = id.clone();
                        move |this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.notes.drag = Some((id.clone(), this.local(e.position), (0.0, 0.0)));
                            cx.notify();
                        }
                    }),
                );
            let body = self.notes.fields.get(&n.id).filter(|_| z >= FAR).map(|(f, _)| {
                div()
                    .px(px(12.0 * z))
                    .pb(px(12.0 * z))
                    .zoomed_type(typescale::BODY_MEDIUM, z)
                    .text_color(on)
                    .child(f.clone())
            });
            out.push((
                on_group,
                div()
                    .id(SharedString::from(format!("note-{id}")))
                    .role(Role::Note)
                    .aria_label(SharedString::from(format!("{}: {}", tr("Note"), n.text)))
                    .absolute()
                    .left(px(r.x))
                    .top(px(r.y))
                    .w(px(NOTE_W * z))
                    .min_h(px(NOTE_H * z))
                    .flex()
                    .flex_col()
                    .rounded(px(12.0 * z))
                    .bg(c.tertiary_container)
                    .shadow(elevation(c, if held { 3 } else { 1 }))
                    // (the board under it takes no presses; the wheel still zooms it)
                    .block_mouse_except_scroll()
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(strip)
                    .children(body)
                    .into_any_element(),
            ));
        }
        out
    }

    // ---- the minimap ----

    /// the minimap's map of the board now (None with nothing on it)
    fn map(&self) -> Option<Map> {
        let mut items: Vec<Rect> = self.board.nodes.iter().map(|n| n.rect()).collect();
        items.extend(self.notes.list.iter().map(Note::rect));
        Map::new(&items, self.view.visible(self.size()))
    }

    /// the minimap's top-left corner in the canvas (screen px)
    fn map_corner(&self) -> P {
        let (w, _) = self.size();
        (w - MAP_W - 16.0, 56.0)
    }

    /// Brings the world point under screen point `s` on the minimap to the middle of the view.
    fn map_look(&mut self, s: P) {
        let Some(m) = self.map() else { return };
        let o = self.map_corner();
        let p = (s.0 - o.0, s.1 - o.1);
        let p = (p.0.clamp(0.0, MAP_W), p.1.clamp(0.0, MAP_H));
        let w = m.to_world(p);
        let (vw, vh) = self.size();
        self.view.pan = (vw / 2.0 - w.0 * self.view.zoom, vh / 2.0 - w.1 * self.view.zoom);
    }

    pub fn set_minimap(&mut self, on: bool) {
        self.notes.minimap = on;
    }

    pub(super) fn toggle_minimap(&mut self) {
        self.notes.minimap = !self.notes.minimap;
        let on = self.notes.minimap;
        if self.core.is_some() && self.from_core {
            self.core.as_ref().inspect(|c| c.send(&json!({"cmd": "canvas_minimap", "on": on})));
        }
    }

    /// The minimap, when it is on and the board has something.
    pub(super) fn minimap_view(
        &self,
        c: &ColorRoles,
        tints: &HashMap<u32, Custom>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.notes.minimap {
            return None;
        }
        let m = self.map()?;
        // under the blocks the open groups, each in its colour, and the links
        let stack = self.board.stack();
        let groups = stack.iter().filter_map(|l| l.group).filter_map(|g| {
            let (fill, outline, _) = groups::colors(self.board.groups[g].color, false, c, tints);
            Some((m.to_map(&self.board.group_rect(g)?), fill, outline))
        });
        let groups: Vec<(Rect, Hsla, Hsla)> = groups.collect();
        let spot = |p: P| {
            let r = m.to_map(&Rect::new(p.0, p.1, 0.0, 0.0));
            (r.x, r.y)
        };
        // (from corner to corner: this small a curve is not seen)
        let links = self.board.links.iter().filter_map(|l| self.board.line(l));
        let links = links.map(|r| {
            let ends = r.pieces().iter().map(|b| spot(b.p3));
            [spot(r.pieces()[0].p0)].into_iter().chain(ends).collect()
        });
        let links: Vec<Vec<P>> = links.collect();
        let seen = |n: &Node| self.seen(n.id);
        let blocks = self.board.nodes.iter().map(|n| (m.to_map(&n.rect()), map_color(n, c, tints).opacity(seen(n))));
        let blocks: Vec<(Rect, Hsla)> = blocks.collect();
        let notes: Vec<Rect> = self.notes.list.iter().map(|n| m.to_map(&n.rect())).collect();
        let view = m.to_map(&self.view.visible(self.size()));
        let (link_c, note_c, view_c) = (c.outline, c.tertiary_container, c.primary);
        let corner = self.map_corner();
        Some(
            div()
                .id("canvas-minimap")
                .role(Role::Figure)
                .aria_label(tr("Minimap"))
                .absolute()
                .left(px(corner.0))
                .top(px(corner.1))
                .w(px(MAP_W))
                .h(px(MAP_H))
                .rounded(px(12.))
                .overflow_hidden()
                .bg(c.surface_container_high.opacity(0.92))
                .shadow(elevation(c, 2))
                .block_mouse_except_scroll()
                .cursor(CursorStyle::Crosshair)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.notes.map_held = true;
                        this.map_look(this.local(e.position));
                        cx.notify();
                    }),
                )
                .child(
                    canvas(
                        |_, _, _| {},
                        move |b, _, window, _| {
                            let o = b.origin;
                            let at = |r: &Rect| {
                                gpui::Bounds::new(o + point(px(r.x), px(r.y)), size(px(r.w.max(1.5)), px(r.h.max(1.5))))
                            };
                            for (r, fill, outline) in &groups {
                                let line = BorderStyle::default();
                                window.paint_quad(gpui::quad(at(r), px(2.), *fill, px(1.), *outline, line));
                            }
                            // (all in one path)
                            let mut wires = PathBuilder::stroke(px(1.));
                            for line in &links {
                                wires.move_to(o + point(px(line[0].0), px(line[0].1)));
                                line[1..].iter().for_each(|p| wires.line_to(o + point(px(p.0), px(p.1))));
                            }
                            if let Some(p) = (!links.is_empty()).then(|| wires.build().ok()).flatten() {
                                window.paint_path(p, link_c.opacity(0.6));
                            }
                            for (r, color) in &blocks {
                                window.paint_quad(gpui::fill(at(r), *color).corner_radii(px(1.5)));
                            }
                            for r in &notes {
                                window.paint_quad(gpui::fill(at(r), note_c).corner_radii(px(1.5)));
                            }
                            // the part in view: an outline over a faint fill
                            window.paint_quad(gpui::fill(at(&view), view_c.opacity(0.1)));
                            let v = at(&view);
                            let mut path = PathBuilder::stroke(px(1.5));
                            path.move_to(v.origin);
                            path.line_to(point(v.right(), v.top()));
                            path.line_to(point(v.right(), v.bottom()));
                            path.line_to(point(v.left(), v.bottom()));
                            path.close();
                            if let Ok(p) = path.build() {
                                window.paint_path(p, view_c);
                            }
                        },
                    )
                    .size_full(),
                )
                .into_any_element(),
        )
    }
}
