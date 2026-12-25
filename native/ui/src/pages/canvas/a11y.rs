//! The canvas without a pointer: moving between blocks by keys, and the blocks in the accessibility tree.
//!
//! The canvas is one tab stop and keeps the focus; the block it is on (the only selected one) is reported as the
//! focused item (`aria_active_descendant`). Blocks are drawn by zoom and only when on screen, so what a screen
//! reader sees is a layer of its own: every block, in reading order, built only while one is listening.

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, accesskit::Action, div, point, prelude::*, px,
};
use routedock_core::i18n::tr;

use super::CanvasPage;
use crate::{
    canvas::{
        board::{Gesture, Hit},
        geom::{P, Rect},
        groups::GroupOp,
        walk::{self, Way},
    },
    theme::ColorRoles,
};

/// How to get around, said after the canvas's name: only the two keys nobody would guess.
pub(super) const KEYS: &str = "Page Down: next block. Shift+F10: menu";

/// room kept around a block brought into view
const MARGIN: f32 = 24.0;

impl CanvasPage {
    /// The block the keys are on: the only one selected.
    fn current(&self) -> Option<u32> {
        let mut it = self.board.selected.iter();
        it.next().copied().filter(|_| it.next().is_none())
    }

    /// Puts the keys on block `id`, bringing it into view if any of it is out.
    fn put_on(&mut self, id: u32, cx: &mut Context<Self>) {
        let Some(r) = self.board.node(id).map(|n| n.rect()) else { return };
        self.board.selected = [id].into();
        self.board.selected_links.clear();
        self.board.selected_group = None;
        let (w, h) = self.size();
        let s = self.view.rect_to_screen(&r);
        if s.x < MARGIN || s.y < MARGIN || s.x + s.w > w - MARGIN || s.y + s.h > h - MARGIN {
            self.center(&r);
        }
        cx.notify();
    }

    /// The keys are the canvas's: it has the focus itself (not a note, a button or a menu in it) and nothing is
    /// being dragged. Otherwise the key goes on to whoever has the focus.
    fn takes_keys(&self, window: &Window, cx: &mut Context<Self>) -> bool {
        let ours = self.focus.is_focused(window) && self.board.gesture == Gesture::Idle;
        if !ours {
            cx.propagate();
        }
        ours
    }

    pub(super) fn step_block(&mut self, back: bool, window: &Window, cx: &mut Context<Self>) {
        if self.takes_keys(window, cx)
            && let Some(id) = walk::step(&self.board, self.current(), back)
        {
            self.put_on(id, cx);
        }
    }

    pub(super) fn go_block(&mut self, way: Way, window: &Window, cx: &mut Context<Self>) {
        if !self.takes_keys(window, cx) {
            return;
        }
        let to = match self.current() {
            Some(id) => walk::toward(&self.board, id, way),
            None => walk::step(&self.board, None, false),
        };
        if let Some(id) = to {
            self.put_on(id, cx);
        }
    }

    /// A block opened (double click, Enter): a collapsed group opens up, any other goes to the core's editor.
    pub(super) fn open_block(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.board.groups.iter().position(|g| g.standin == Some(id)) {
            self.board.group_op(i, GroupOp::Collapse(false));
            return;
        }
        let Some(key) = self.board.node(id).map(|n| n.key.clone()) else { return };
        // (open already, with changes: it stays as it is)
        if self.changing(&key, cx) {
            return;
        }
        self.after_unsaved(window, cx, move |p, _, _| {
            if let Some(id) = p.board.nodes.iter().find(|n| n.key == key).map(|n| n.id) {
                p.board.act(id, "edit");
                p.flush();
            }
        });
    }

    pub(super) fn open_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.takes_keys(window, cx) || !self.on_core() {
            return;
        }
        let Some(id) = self.current() else { return };
        if self.inspecting() {
            self.pick_block(id, window, cx);
        } else {
            self.open_block(id, window, cx);
        }
        cx.notify();
    }

    /// The menu key: the current block's menu under its title, or the empty canvas's in the middle.
    pub(super) fn menu_by_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.takes_keys(window, cx) {
            self.after_unsaved(window, cx, |p, window, cx| p.menu_on(p.current(), window, cx));
        }
    }

    /// Where block `id`'s menu goes when no pointer says so: under its title (from the canvas's corner).
    pub(super) fn under_title(&self, id: u32) -> Option<P> {
        let n = self.board.node(id)?;
        let r = self.view.rect_to_screen(&n.rect());
        Some((r.x + r.w / 4.0, r.y + (n.head() * self.view.zoom).min(r.h)))
    }

    fn menu_on(&mut self, id: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.bounds else { return };
        if let Some(id) = id {
            self.put_on(id, cx);
        }
        let (w, h) = self.size();
        let (hit, (x, y)) = match id.and_then(|id| Some((id, self.under_title(id)?))) {
            Some((id, at)) => (Hit::Node(id), at),
            None => (Hit::Empty, (w / 2.0, h / 2.0)),
        };
        self.open_menu_for(hit, b.origin + point(px(x), px(y)), window, cx);
    }

    /// Every block for a screen reader (None while none is listening). Nothing here is drawn.
    pub(super) fn spoken_blocks(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !window.is_a11y_active() {
            return None;
        }
        let none = Default::default();
        let all = walk::spoken(&self.board, if self.on_core() { &self.badges } else { &none });
        let (n, current) = (all.len(), self.current());
        let rows: Vec<_> = all
            .into_iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let id = s.id;
                let node = self.board.node(id)?;
                let r: Rect = self.view.rect_to_screen(&node.rect());
                // (by its key in the settings: the board from the core comes with new ids)
                let name = if node.key.is_empty() { format!("#{id}") } else { node.key.clone() };
                Some(
                    div()
                        .id(SharedString::from(format!("block-{name}")))
                        .role(Role::ListBoxOption)
                        .aria_label(s.label)
                        .when(!s.more.is_empty(), |d| d.aria_description(s.more))
                        .aria_selected(self.board.selected.contains(&id))
                        // (counted from 0; how many there are is the list's to say)
                        .aria_position_in_set(i)
                        .when(current == Some(id), |d| d.aria_active_descendant())
                        .on_a11y_action(Action::Click, self.told(id, true, cx))
                        .on_a11y_action(Action::Focus, self.told(id, false, cx))
                        // (accesskit_windows 0.34 does not pass this on: there it is Shift+F10 or the menu key)
                        .on_a11y_action(Action::ShowContextMenu, {
                            let page = cx.entity().downgrade();
                            move |_, window, cx| {
                                let _ = page.update(cx, |p, cx| p.menu_on(Some(id), window, cx));
                            }
                        })
                        .absolute()
                        .left(px(r.x))
                        .top(px(r.y))
                        .w(px(r.w))
                        .h(px(r.h)),
                )
            })
            .collect();
        Some(
            div()
                .id("canvas-blocks")
                .role(Role::ListBox)
                .aria_label(tr("{count} blocks").replace("{count}", &n.to_string()))
                .aria_size_of_set(n)
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .children(rows),
        )
    }

    /// A screen reader went to block `id`, or pressed it (`click`): the keys go there; the inspection picks it.
    fn told(
        &self,
        id: u32,
        click: bool,
        cx: &mut Context<Self>,
    ) -> impl FnMut(Option<&gpui::accesskit::ActionData>, &mut Window, &mut gpui::App) + 'static + use<> {
        let page = cx.entity().downgrade();
        move |_, window, cx| {
            let _ = page.update(cx, |p, cx| {
                window.focus(&p.focus, cx);
                p.put_on(id, cx);
                if click && p.inspecting() {
                    p.pick_block(id, window, cx);
                }
            });
        }
    }

    /// The canvas reached by the keyboard with no block to show it on: a frame along its edge.
    pub(super) fn focus_frame(&self, c: &ColorRoles, window: &Window) -> Option<impl IntoElement + use<>> {
        let shown = self.focus.is_focused(window) && window.last_input_was_keyboard() && self.board.selected.is_empty();
        shown.then(|| div().absolute().top_0().left_0().size_full().border_2().border_color(c.secondary))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext, WindowAppearance};

    use super::*;
    use crate::{
        canvas::demo,
        pages::canvas::bind_keys,
        theme::{Theme, ThemeSettings},
    };

    /// The page with the made-up board in a test window, the canvas focused.
    fn open(cx: &mut TestAppContext) -> (Entity<CanvasPage>, &mut VisualTestContext) {
        // (the language is the whole process's, and other tests set it too: always to this one)
        routedock_core::i18n::apply(&serde_json::json!({"language": "ko"}));
        cx.update(|cx| {
            cx.set_global(Theme::build(ThemeSettings::default(), WindowAppearance::Dark));
            bind_keys(cx);
            crate::ui::menu::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| {
            let mut p = CanvasPage::new(cx);
            p.board = demo();
            p
        });
        cx.update(|window, cx| {
            let focus = page.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
        (page, cx)
    }

    fn on(page: &Entity<CanvasPage>, cx: &mut VisualTestContext) -> Option<String> {
        page.read_with(cx, |p, _| p.current().and_then(|id| p.board.node(id)).map(|n| n.title.clone()))
    }

    #[gpui::test]
    fn keys_walk_the_blocks(cx: &mut TestAppContext) {
        let (page, cx) = open(cx);
        assert_eq!(on(&page, cx), None);
        for (keys, title) in [
            ("pagedown", "혼합 프록시"),
            ("pagedown", "HTTP"),
            ("pageup", "혼합 프록시"),
            ("pageup", "혼합 프록시"),
            ("secondary-right", "IF 규칙"),
            ("secondary-left", "혼합 프록시"),
            ("secondary-down", "HTTP"),
        ] {
            cx.simulate_keystrokes(keys);
            assert_eq!(on(&page, cx).as_deref(), Some(title), "{keys}");
        }
        // the plain arrows still move the block
        let x = |p: &CanvasPage| p.board.node(p.current().unwrap()).unwrap().x;
        let before = page.read_with(cx, |p, _| x(p));
        cx.simulate_keystrokes("right");
        assert!(page.read_with(cx, |p, _| x(p)) > before);
        cx.simulate_keystrokes("escape");
        assert_eq!(on(&page, cx), None);
    }

    #[gpui::test]
    fn a_block_out_of_view_is_brought_in(cx: &mut TestAppContext) {
        let (page, cx) = open(cx);
        page.update(cx, |p, _| p.view.pan = (-9000.0, -9000.0));
        cx.simulate_keystrokes("pagedown");
        page.read_with(cx, |p, _| {
            let r = p.view.rect_to_screen(&p.board.node(p.current().unwrap()).unwrap().rect());
            let (w, h) = p.size();
            assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= w && r.y + r.h <= h, "{r:?} in {w}x{h}");
        });
    }

    #[gpui::test]
    fn the_menu_key_opens_the_menu_and_keeps_the_block(cx: &mut TestAppContext) {
        let (page, cx) = open(cx);
        cx.simulate_keystrokes("pagedown shift-f10");
        assert!(page.read_with(cx, |p, _| p.menu.is_some()));
        // (the open menu has the keys now)
        cx.simulate_keystrokes("pagedown");
        assert_eq!(on(&page, cx).as_deref(), Some("혼합 프록시"));
    }

    /// What a screen reader is told has the focus: its label.
    fn heard(cx: &mut VisualTestContext) -> String {
        let tree = cx.update(|window, _| window.debug_a11y_tree_json()).expect("a tree");
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
        let id = &tree["active_descendant_focus"];
        let id = if id.is_null() { &tree["gpui_focus"] } else { id };
        let node = &tree["nodes"][id.as_str().unwrap_or_default()];
        find(node, "label").unwrap_or_else(|| panic!("no label: focus {id}, node {node}"))
    }

    fn find(v: &serde_json::Value, key: &str) -> Option<String> {
        match v {
            serde_json::Value::Object(m) => {
                m.get(key).and_then(|x| x.as_str().map(String::from)).or_else(|| m.values().find_map(|x| find(x, key)))
            }
            _ => None,
        }
    }

    #[gpui::test]
    fn a_screen_reader_hears_blocks_and_menu_rows(cx: &mut TestAppContext) {
        let (_, cx) = open(cx);
        cx.simulate_accessibility_activation();
        cx.simulate_keystrokes("pagedown");
        assert!(heard(cx).starts_with("혼합 프록시"));
        // a menu opened by the keyboard is on its first row at once
        cx.simulate_keystrokes("shift-f10");
        assert_eq!(heard(cx), "복제");
        cx.simulate_keystrokes("down");
        assert_eq!(heard(cx), "모든 연결 끊기");
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(crate::ui::motion::EXIT * 2);
        cx.run_until_parked();
        assert!(heard(cx).starts_with("혼합 프록시"));
        // the empty canvas's menu starts with a submenu: into it, along it, and back
        cx.simulate_keystrokes("escape shift-f10");
        assert_eq!(heard(cx), "블록 추가");
        cx.simulate_keystrokes("right");
        assert_eq!(heard(cx), tr("Inbound"));
        cx.simulate_keystrokes("down");
        assert_eq!(heard(cx), tr("IF (one condition: then / else)"));
        cx.simulate_keystrokes("left");
        assert_eq!(heard(cx), "블록 추가");
    }

    #[gpui::test]
    fn a_submenu_of_choices_is_heard_too(cx: &mut TestAppContext) {
        let (page, cx) = open(cx);
        cx.simulate_accessibility_activation();
        // the core's menu for a block: Edit, then the colours (checked rows)
        let item = |action: &str, title: &str| crate::canvas::board::MenuItem {
            action: action.into(),
            title: title.into(),
            checked: false,
        };
        let menu = crate::canvas::board::CoreMenu {
            head: vec![item("edit", "Edit"), item("fill", "Colour")],
            cut: true,
            tail: true,
            ..Default::default()
        };
        cx.simulate_keystrokes("pagedown");
        cx.update(|window, cx| {
            page.update(cx, |p, cx| {
                let at = point(px(300.), px(300.));
                let node = p.board.node(1).unwrap();
                let entries = crate::pages::canvas::core_menu(node, &menu, 1, false, at, cx.entity().downgrade());
                let menu = cx.new(|cx| crate::ui::menu::ContextMenu::new(entries, window, cx));
                let sub = cx.subscribe(&menu, |_, _, _: &gpui::DismissEvent, _| {});
                p.menu = Some((menu, at, sub));
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert_eq!(heard(cx), "Edit");
        cx.simulate_keystrokes("down right");
        assert_eq!(heard(cx), "기본");
        cx.simulate_keystrokes("down");
        assert_eq!(heard(cx), "빨강");
        cx.simulate_keystrokes("left");
        assert_eq!(heard(cx), "Colour");
    }
}
