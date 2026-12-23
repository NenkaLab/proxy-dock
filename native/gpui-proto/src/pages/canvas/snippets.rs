//! Snippets: the selected blocks saved in the core with the links among them, and put on the board again where the
//! menu was opened. The core keeps them and tells their names (hello's "add_menu", then ev "snippets").

use gpui::Context;
use proxydock_core::i18n::tr;
use serde_json::{Value, json};

use super::{CanvasPage, act};
use crate::{
    canvas::{board::Kind, geom::P},
    ui::menu::MenuEntry,
};

impl CanvasPage {
    /// The saved ones' names, in the core's order.
    pub fn core_snippets(&mut self, list: &Value) {
        if let Some(list) = list.as_array() {
            self.snippets = list.iter().map(|s| s.as_str().unwrap_or("").to_string()).collect();
        }
    }

    /// The selected blocks a snippet can hold (not the PC, not a group's port: that belongs to its group).
    fn snippet_keys(&self) -> Vec<String> {
        let own = |k: Kind| !matches!(k, Kind::Pc | Kind::Group);
        let picked = self.board.nodes.iter().filter(|n| self.board.selected.contains(&n.id) && own(n.kind));
        picked.map(|n| n.key.clone()).filter(|k| !k.is_empty()).collect()
    }

    /// "Save as snippet", for the selected blocks.
    pub(super) fn snippet_entry(&self, cx: &mut Context<Self>) -> MenuEntry {
        let keys = self.snippet_keys();
        let none = keys.is_empty() || !self.on_core();
        let save = act(cx.entity().downgrade(), move |p| {
            p.send(json!({"cmd": "snippet_save", "keys": keys}));
            false
        });
        MenuEntry::item(tr("Save as snippet"), save).icon("save").disabled(none)
    }

    /// The saved ones, each put on the board with its top left corner at world point `w`; deleting one is a menu
    /// of its own, away from them (it cannot be undone).
    pub(super) fn snippet_menus(&self, w: P, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let page = cx.entity().downgrade();
        let each = |command: fn(usize, P) -> Value, danger: bool| -> Vec<MenuEntry> {
            let rows = self.snippets.iter().enumerate().map(|(i, name)| {
                let row = act(page.clone(), move |p| {
                    p.send(command(i, w));
                    false
                });
                let row = MenuEntry::item(name.clone(), row);
                if danger { row.icon("delete").danger() } else { row }
            });
            rows.collect()
        };
        if self.snippets.is_empty() {
            let none = ["None saved yet", "Right-click blocks to save them"]
                .map(|t| MenuEntry::item(tr(t), |_, _| {}).disabled(true))
                .to_vec();
            return vec![MenuEntry::submenu(tr("Snippets"), none).icon("save")];
        }
        let put =
            each(|i, w| json!({"cmd": "add", "what": "snippet", "type": i.to_string(), "x": w.0, "y": w.1}), false);
        let delete = each(|i, _| json!({"cmd": "snippet_delete", "index": i}), true);
        vec![
            MenuEntry::submenu(tr("Snippets"), put).icon("save"),
            MenuEntry::submenu(tr("Delete a snippet"), delete).icon("delete"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, TestAppContext};

    use super::*;

    #[gpui::test]
    fn what_a_snippet_holds_and_what_is_saved(cx: &mut TestAppContext) {
        let page = cx.new(CanvasPage::empty);
        page.update(cx, |p, cx| {
            let node = |key: &str, kind: u8| json!({"key": key, "kind": kind, "title": key, "ins": 1, "outs": 1});

            p.core_canvas(&json!({"nodes": [node("a", 0), node("b", 2), node("pc", 4)], "links": []}), cx);
            assert!(p.snippet_keys().is_empty());
            p.board.select_all();
            assert_eq!(p.snippet_keys(), ["a", "b"]);

            assert_eq!(p.snippet_menus((0.0, 0.0), cx).len(), 1, "nothing to delete");
            p.core_snippets(&json!(["a + b"]));
            p.core_snippets(&Value::Null);
            assert_eq!(p.snippets, ["a + b"]);
            assert_eq!(p.snippet_menus((0.0, 0.0), cx).len(), 2);
        });
    }
}
