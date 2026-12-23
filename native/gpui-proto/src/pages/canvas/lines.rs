//! Link colours and a card's options on the canvas: the dots by the outputs, their palette, the rows in a block's menu.

use gpui::{
    Anchor, App, AppContext, Context, Focusable, Hsla, IntoElement, ParentElement, Pixels, Styled, WeakEntity, Window,
    div, prelude::*, px,
};
use proxydock_core::i18n::tr;
use serde_json::json;
use std::collections::HashMap;

use super::{CanvasPage, PALETTE, act};
use crate::{
    canvas::{
        board::{Hit, Kind, Node, Pin, Side},
        lines::Colored,
    },
    theme::{ColorRoles, color::Custom, state},
    ui::{
        color_picker::{ColorEvent, ColorPicker},
        menu::MenuEntry,
    },
};

/// the dot, and what lights up around it under the pointer (world)
const DOT: f32 = 10.0;
const AROUND: f32 = 24.0;

/// The colours for block `id`'s links, or its output `lane`'s; `follow` = what having none of its own means.
fn palette(
    id: u32,
    lane: Option<usize>,
    own: Option<u32>,
    follow: &str,
    page: &WeakEntity<CanvasPage>,
) -> Vec<MenuEntry> {
    let pick = |c: Option<u32>| act(page.clone(), move |p| p.board.line_color(id, lane, c));
    let of = move |p: &CanvasPage| {
        let n = p.board.node(id)?;
        let out = match lane {
            Some(i) => Some(n.out_colors.get(i)?.key.clone()),
            None => None,
        };
        Some(Colored::Line { key: n.key.clone(), out })
    };
    choices(follow, own, pick, Some(custom("Line colour", of, page)))
}

/// A colour's choices: none of its own (`follow`), the named ones, and any other (`custom`).
pub(super) fn choices<A: Fn(&mut Window, &mut App) + 'static>(
    follow: &str,
    own: Option<u32>,
    pick: impl Fn(Option<u32>) -> A,
    custom: Option<impl Fn(&mut Window, &mut App) + 'static>,
) -> Vec<MenuEntry> {
    let named = PALETTE.iter().map(|&(rgb, name)| {
        MenuEntry::item(tr(name), pick(Some(rgb))).swatch(gpui::rgb(rgb).into()).checked(own == Some(rgb))
    });
    let mut out: Vec<_> =
        std::iter::once(MenuEntry::item(tr(follow), pick(None)).checked(own.is_none())).chain(named).collect();
    if let Some(open) = custom {
        let item = MenuEntry::item(tr("Custom colour…"), open);
        out.push(match own.filter(|c| PALETTE.iter().all(|(rgb, _)| rgb != c)) {
            Some(c) => item.swatch(gpui::rgb(c).into()).checked(true),
            None => item.icon("tune"),
        });
    }
    out
}

/// Opens the colour picker for `of`.
pub(super) fn custom<F: Fn(&CanvasPage) -> Option<Colored> + 'static>(
    title: &'static str,
    of: F,
    page: &WeakEntity<CanvasPage>,
) -> impl Fn(&mut Window, &mut App) + use<F> {
    let page = page.clone();
    move |window, cx| {
        let _ = page.update(cx, |p, cx| {
            if let Some(of) = of(p) {
                p.open_color_picker(title, of, window, cx);
            }
        });
    }
}

/// Output `lane`'s colours. A router's follow the block's own; an IF's, a pass-through's and a port's what comes in.
fn out_palette(n: &Node, lane: usize, page: &WeakEntity<CanvasPage>) -> Vec<MenuEntry> {
    let Some(o) = n.out_colors.get(lane) else { return vec![] };
    let block = n.kind == Kind::Router && n.detail != "IF";
    let follow = if block { "Same as the block" } else { "Automatic (follow the incoming links)" };
    palette(n.id, Some(lane), o.own, follow, page)
}

/// The colour rows of a block's menu: its own links', and each output's (which opens that one's palette at `at`).
pub(super) fn entries(n: &Node, at: gpui::Point<Pixels>, page: &WeakEntity<CanvasPage>) -> Vec<MenuEntry> {
    let mut out = vec![];
    if matches!(n.kind, Kind::Inbound | Kind::Router | Kind::Outbound) {
        let own = palette(n.id, None, n.own_color, "Automatic (follow the incoming links)", page);
        out.push(MenuEntry::submenu(tr("Line colour"), own).icon("palette"));
    }
    match n.out_colors.len() {
        0 => {}
        1 => out.push(MenuEntry::submenu(tr("Line colour"), out_palette(n, 0, page)).icon("palette")),
        _ => {
            let id = n.id;
            let each = n.outs.iter().zip(&n.out_colors).enumerate().map(|(lane, (name, o))| {
                let page = page.clone();
                let name = if name.is_empty() { (lane + 1).to_string() } else { name.clone() };
                let item = MenuEntry::item(name, move |window, cx| {
                    let _ = page.update(cx, |p, cx| p.open_out_colors(id, lane, at, window, cx));
                });
                match o.now {
                    Some(rgb) => item.swatch(gpui::rgb(rgb).into()),
                    None => item,
                }
            });
            out.push(MenuEntry::submenu(tr("Colour of each output"), each.collect()).icon("alt_route"));
        }
    }
    // (one row of the name: a router with one output has its block's)
    if out.len() == 2 && n.out_colors.len() == 1 {
        out.pop();
    }
    out
}

/// A card's options, on or off at once.
pub(super) fn card_entries(n: &Node, page: &WeakEntity<CanvasPage>) -> Vec<MenuEntry> {
    let Some(card) = &n.card else { return vec![] };
    [("Start with the app", "autostart", card.autostart), ("Restart automatically", "auto_restart", card.auto_restart)]
        .map(|(name, key, on)| {
            let id = card.id.clone();
            let set = act(page.clone(), move |p| {
                p.send(json!({"cmd": "set_flag", "id": id, "key": key, "on": !on}));
                false
            });
            MenuEntry::item(tr(name), set).checked(on)
        })
        .into()
}

impl CanvasPage {
    fn open_color_picker(&mut self, title: &str, of: Colored, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.board.stored(&of).or_else(|| self.board.followed(&of)).unwrap_or_default();
        let back = self.focus.clone();
        let dialog = cx.new(|cx| ColorPicker::new(tr(title), &now, back, window, cx));
        let sub = cx.subscribe(&dialog, move |this, _, e: &ColorEvent, cx| {
            match e {
                ColorEvent::Picked(color) => {
                    this.board.paint(of.clone(), color.clone());
                    this.flush();
                }
                ColorEvent::Gone => this.picking = None,
            }
            cx.notify();
        });
        let field = dialog.focus_handle(cx);
        self.take_keys(field, window, cx);
        self.picking = Some((dialog, sub));
        cx.notify();
    }

    pub(super) fn open_out_colors(
        &mut self,
        id: u32,
        lane: usize,
        at: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity().downgrade();
        let Some(entries) = self.board.node(id).map(|n| out_palette(n, lane, &page)).filter(|e| !e.is_empty()) else {
            return;
        };
        self.show_menu(entries, at, Anchor::TopLeft, window, cx);
    }

    /// The dots by block `n`'s outputs, in the block's own (screen) space.
    pub(super) fn out_dots(
        &self,
        n: &Node,
        c: &ColorRoles,
        text: Hsla,
        tints: &HashMap<u32, Custom>,
    ) -> Vec<impl IntoElement + use<>> {
        let z = self.view.zoom;
        let dots = n.out_colors.iter().enumerate().filter_map(|(lane, o)| {
            let (x, y) = n.out_dot(lane)?;
            let (x, y) = ((x - n.x) * z, (y - n.y) * z);
            let hot = self.hover == Hit::OutDot(Pin { node: n.id, side: Side::Out, lane });
            // (inside an open pass-through the wires' own dot is there: only a colour of its own is put on it)
            if n.inner && o.own.is_none() && !hot {
                return None;
            }
            let color = o.now.and_then(|k| tints.get(&k)).map_or(c.outline, |t| t.accent);
            let own = o.own.is_some();
            let dot = div()
                .size(px(DOT * z))
                .rounded_full()
                .when(own, |d| d.bg(color))
                .when(!own, |d| d.border(px((2.0 * z).max(1.0))).border_color(color));
            Some(
                div()
                    .absolute()
                    .left(px(x - AROUND / 2.0 * z))
                    .top(px(y - AROUND / 2.0 * z))
                    .size(px(AROUND * z))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(hot, |d| d.bg(text.opacity(state::HOVER)))
                    .child(dot),
            )
        });
        dots.collect()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, TestAppContext, point, size};

    use super::*;
    use crate::theme::Theme;

    #[gpui::test]
    fn a_dot_opens_its_palette_and_a_card_has_its_options(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
        });
        let (page, cx) = cx.add_window_view(|_, cx| CanvasPage::empty(cx));
        cx.simulate_resize(size(px(900.), px(700.)));
        page.update(cx, |p, cx| {
            p.attach_core(crate::panel::link::Sender::unheard());
            let router = json!({"key": "r", "kind": 1, "title": "R", "ins": 1, "outs": 2, "out_labels": ["Ads", "Rest"],
                "out_colors": [["x", "#e5534b", "#e5534b"], ["default", "", "#4f8ef7"]], "menu": {"head": []}});
            let card = json!({"key": "a", "kind": 0, "title": "A", "x": 0, "y": 300, "outs": 1, "card": "a",
                "autostart": true, "auto_restart": false, "menu": {"head": [{"action": "toggle", "title": "Run"}]}});
            p.core_canvas(&json!({"nodes": [router, card], "links": []}), cx);
            cx.notify();
        });
        cx.run_until_parked();
        let at = page.read_with(cx, |p, _| {
            let s = p.view.to_screen(p.board.nodes[0].out_dot(1).unwrap());
            point(px(s.0), px(s.1))
        });
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        page.read_with(cx, |p, _| {
            assert!(p.menu.is_some());
            assert_eq!(p.board.gesture, crate::canvas::board::Gesture::Idle, "the block is not held");
            let page = WeakEntity::new_invalid();
            assert_eq!(out_palette(&p.board.nodes[0], 1, &page).len(), 12);
            // its own links' colour, and its outputs'
            assert_eq!(entries(&p.board.nodes[0], at, &page).len(), 2);
            let options = card_entries(&p.board.nodes[1], &page);
            let on: Vec<_> = options.iter().map(|e| matches!(e, MenuEntry::Item { checked: Some(true), .. })).collect();
            assert_eq!(on, [true, false]);
            assert!(card_entries(&p.board.nodes[0], &page).is_empty());
        });
    }
}
