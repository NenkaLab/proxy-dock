//! Finding a block by its words (Ctrl+F): a bar over the toolbar. What is typed selects the first block that has all
//! the words and brings it to the middle; Enter goes on to the next, Shift+Enter back, Escape closes.

use gpui::{
    AppContext, ClickEvent, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Role, Styled,
    Subscription, Window, div, prelude::*, px,
};
use routedock_core::i18n::tr;

use super::{CanvasPage, NEAR, adding::short, inspect::BELOW};
use crate::{
    canvas::board::{Board, Node},
    theme::{Theme, typescale},
    ui::{IconButton, SearchBar, StyledExt, TextField, elevation, motion, text_field::TextChanged},
};

const WIDTH: f32 = 440.0;
const HEIGHT: f32 = 64.0;
/// the bar's upper edge, from the canvas's lower one
pub(super) const TOP: f32 = BELOW + HEIGHT;

pub(super) struct Finder {
    field: Entity<TextField>,
    _typed: Subscription,
    /// the one of the found blocks shown, and how many there are
    at: usize,
    of: usize,
    pub(super) closing: bool,
}

/// The blocks that have all the words of `text` in their name or what they say, from the top left on. A collapsed
/// group's block has them too when one inside does.
fn found(board: &Board, text: &str) -> Vec<u32> {
    let words: Vec<String> = text.to_lowercase().split_whitespace().map(String::from).collect();
    if words.is_empty() {
        return vec![];
    }
    let has = |n: &Node| {
        let lines = n.lines.iter().map(|l| l.0.as_str());
        let all: Vec<&str> = [n.title.as_str(), n.detail.as_str()].into_iter().chain(lines).collect();
        let all = all.join(" ").to_lowercase();
        words.iter().all(|w| all.contains(w.as_str()))
    };
    let inside = |id: u32| board.groups.iter().filter(move |g| g.standin == Some(id)).flat_map(|g| &g.inside);
    let mut hits: Vec<&Node> = board.nodes.iter().filter(|n| has(n) || inside(n.id).any(has)).collect();
    hits.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    hits.into_iter().map(|n| n.id).collect()
}

impl CanvasPage {
    /// Opens the bar, or takes the keys back to it.
    pub fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // (both are over the toolbar)
        self.close_inspect(window, cx);
        if self.finder.as_ref().is_none_or(|f| f.closing) {
            let field = cx.new(|cx| TextField::new(short(&tr("Find a block (Ctrl+F)")), cx).search());
            let _typed = cx.subscribe(&field, |t, _, _: &TextChanged, cx| t.find(None, cx));
            self.finder = Some(Finder { field, _typed, at: 0, of: 0, closing: false });
        }
        if let Some(f) = &self.finder {
            let field = f.field.read(cx).focus_handle(cx);
            self.take_keys(field, window, cx);
        }
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.finder.as_mut().filter(|f| !f.closing) else { return };
        f.closing = true;
        window.focus(&self.focus, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            let _ = this.update(cx, |p, cx| {
                if p.finder.as_ref().is_some_and(|f| f.closing) {
                    p.finder = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Shows the first block found (`back` None: the text changed), or the one after / before the one shown.
    fn find(&mut self, back: Option<bool>, cx: &mut Context<Self>) {
        let Some(f) = &mut self.finder else { return };
        let hits = found(&self.board, f.field.read(cx).text());
        let n = hits.len();
        let at = match back {
            _ if n == 0 => 0,
            None => 0,
            Some(false) => (f.at + 1) % n,
            Some(true) => (f.at + n - 1) % n,
        };
        (f.at, f.of) = (at, n);
        if let Some(&id) = hits.get(at) {
            self.show_block(id);
        }
        cx.notify();
    }

    /// Selects block `id` and brings it to the middle of what the bar and the toolbar leave.
    fn show_block(&mut self, id: u32) {
        let Some(r) = self.board.node(id).map(Node::rect) else { return };
        self.board.selected = [id].into();
        self.board.selected_links.clear();
        // (near enough to be read)
        self.view.zoom = self.view.zoom.max(NEAR);
        let ((w, h), z) = (self.size(), self.view.zoom);
        let h = (h - BELOW - HEIGHT).max(h / 2.0);
        self.view.pan = (w / 2.0 - (r.x + r.w / 2.0) * z, h / 2.0 - (r.y + r.h / 2.0) * z);
    }

    pub(super) fn find_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let f = self.finder.as_ref()?;
        let c = *Theme::colors(cx);
        let typed = !f.field.read(cx).text().trim().is_empty();
        let count = if f.of == 0 { "0/0".to_string() } else { format!("{}/{}", f.at + 1, f.of) };
        let step = |id: &'static str, icon: &'static str, label: &str, back: bool, cx: &mut Context<Self>| {
            IconButton::new(id, icon, tr(label))
                .disabled(f.of < 2)
                .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.find(Some(back), cx)))
        };
        let search = SearchBar::new("find-words", f.field.clone()).on_clear(cx.listener(|t, _, window, cx| {
            if let Some(f) = &t.finder {
                f.field.update(cx, |f, cx| f.set_text("", cx));
            }
            t.find(None, cx);
            t.search(window, cx);
        }));
        let bar = div()
            .id("find-bar")
            .debug_selector(|| "find-bar".into())
            .occlude()
            .w_full()
            .h(px(HEIGHT))
            .px(px(4.))
            .flex()
            .items_center()
            .gap(px(4.))
            .rounded_full()
            .bg(c.surface_container)
            .shadow(elevation(&c, 3))
            .on_key_down(cx.listener(|t, e: &gpui::KeyDownEvent, window, cx| match e.keystroke.key.as_str() {
                "enter" if t.finder.as_ref().is_some_and(|f| f.field.read(cx).is_focused(window)) => {
                    t.find(Some(e.keystroke.modifiers.shift), cx)
                }
                "escape" => {
                    cx.stop_propagation();
                    t.close_find(window, cx)
                }
                _ => {}
            }))
            .child(div().flex_1().min_w(px(0.)).child(search))
            .when(typed, |d| {
                d.child(
                    div()
                        .id("find-count")
                        .role(Role::Status)
                        .aria_label(count.clone())
                        .flex_none()
                        .px(px(4.))
                        .type_style(typescale::LABEL_LARGE)
                        .figures()
                        .text_color(if f.of == 0 { c.error } else { c.on_surface_variant })
                        .child(count.clone()),
                )
            })
            .child(step("find-back", "arrow_upward", "Previous result", true, cx))
            .child(step("find-next", "arrow_downward", "Next result", false, cx))
            .child(
                IconButton::new("find-close", "close", tr("Close"))
                    .on_click(cx.listener(|t, _: &ClickEvent, window, cx| t.close_find(window, cx))),
            );
        let w = WIDTH.min(self.size().0 - 32.0);
        let bar = motion::appear(bar, "find-in", !f.closing, motion::From::Below(16.0));
        Some(
            div()
                .absolute()
                .bottom(px(BELOW))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(div().w(px(w)).child(bar)),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, size};
    use serde_json::json;

    use super::*;

    #[gpui::test]
    fn typing_shows_a_block_and_enter_the_next(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
            crate::ui::text_field::bind_keys(cx);
            super::super::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| CanvasPage::new(cx));
        cx.simulate_resize(size(px(800.), px(700.)));
        page.update_in(cx, |p, window, cx| {
            let node = |key: &str, title: &str, y: i32| json!({"key": key, "kind": 1, "title": title, "y": y});
            let nodes = [node("a", "Web two", 900), node("b", "Web one", 0), node("c", "Mail", 400)];
            p.core_canvas(&json!({"nodes": nodes, "links": []}), cx);
            p.search(window, cx);
        });
        let shown = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            page.read_with(cx, |p, _| {
                let id = *p.board.selected.first()?;
                Some(p.board.node(id)?.key.clone())
            })
        };
        // (the words in any order; "delete" and letters stay in the bar)
        cx.simulate_input("we");
        assert_eq!(shown(cx).as_deref(), Some("b"), "from the top");
        cx.simulate_keystrokes("enter");
        assert_eq!(shown(cx).as_deref(), Some("a"));
        cx.simulate_keystrokes("enter");
        assert_eq!(shown(cx).as_deref(), Some("b"), "around");
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(shown(cx).as_deref(), Some("a"));
        page.read_with(cx, |p, _| {
            let r = p.view.rect_to_screen(&p.board.node(*p.board.selected.first().unwrap()).unwrap().rect());
            assert!((r.x + r.w / 2.0 - 400.0).abs() < 1.0 && r.y > 0.0, "{r:?}");
        });
        // (one in a collapsed group: the group's block, which stands in for it)
        page.update(cx, |p, cx| {
            let node = |key: &str, title: &str| json!({"key": key, "kind": 1, "title": title});
            let group = json!({"id": "g", "name": "Box", "members": ["b", "c"], "collapsed": true});
            let nodes = [node("a", "Web two"), node("b", "Web one"), node("c", "Mail")];
            p.core_canvas(&json!({"nodes": nodes, "links": [], "groups": [group]}), cx);
            assert_eq!(found(&p.board, "mail"), [p.board.groups[0].standin.unwrap()]);
            assert_eq!(found(&p.board, "web").len(), 2);
            assert!(p.go_to("c") && p.go_to("a") && !p.go_to("x"));
        });
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(motion::EXIT * 2);
        assert_eq!(shown(cx).as_deref(), Some("a"), "it stays selected");
        page.read_with(cx, |p, _| assert!(p.finder.is_none()));
    }
}
