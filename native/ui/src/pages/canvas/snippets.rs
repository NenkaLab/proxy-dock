//! Snippets: the selected blocks saved in the core with the links among them, and put on the board again where the
//! menu was opened. The core keeps them and tells their names (hello's "add_menu", then ev "snippets").

use gpui::Context;
use routedock_core::i18n::tr;
use serde_json::{Value, json};

use super::{CanvasPage, act};
use crate::{canvas::geom::P, ui::menu::MenuEntry};

impl CanvasPage {
    /// The saved ones' names, in the core's order.
    pub fn core_snippets(&mut self, list: &Value) {
        if let Some(list) = list.as_array() {
            self.snippets = list.iter().map(|s| s.as_str().unwrap_or("").to_string()).collect();
        }
    }

    /// The selected blocks a snippet can hold (not the PC), those in a collapsed group too.
    fn snippet_keys(&self) -> Vec<String> {
        self.board.selected_keys().into_iter().filter(|k| k != "pc").collect()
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

    /// A row for each saved one, that sends `command` of its index.
    fn snippet_rows(&self, command: impl Fn(usize) -> Value + Clone + 'static, cx: &Context<Self>) -> Vec<MenuEntry> {
        let page = cx.entity().downgrade();
        let rows = self.snippets.iter().enumerate().map(|(i, name)| {
            let command = command.clone();
            let send = act(page.clone(), move |p| {
                p.send(command(i));
                false
            });
            MenuEntry::item(name.clone(), send)
        });
        rows.collect()
    }

    /// The saved ones, each put on the board with its top left corner at world point `w`.
    pub(super) fn snippets_menu(&self, w: P, cx: &Context<Self>) -> MenuEntry {
        if self.snippets.is_empty() {
            let none = ["None saved yet", "Right-click blocks to save them"]
                .map(|t| MenuEntry::item(tr(t), |_, _| {}).disabled(true))
                .to_vec();
            return MenuEntry::submenu(tr("Snippets"), none).icon("save");
        }
        let put = move |i: usize| json!({"cmd": "add", "what": "snippet", "type": i.to_string(), "x": w.0, "y": w.1});
        MenuEntry::submenu(tr("Snippets"), self.snippet_rows(put, cx)).icon("save")
    }

    /// A snippet or a prefab to a file: a row for each. None: there are none.
    pub(super) fn to_file_menu(&self, cx: &Context<Self>) -> Option<MenuEntry> {
        let mut rows = self.snippet_rows(|i| json!({"cmd": "file_new", "kind": "snippet", "what": i}), cx);
        let prefabs = self.prefab_rows(|id| json!({"cmd": "file_new", "kind": "prefab", "what": id}), cx);
        if !rows.is_empty() && !prefabs.is_empty() {
            rows.push(MenuEntry::Separator);
        }
        rows.extend(prefabs);
        (!rows.is_empty()).then(|| MenuEntry::submenu(tr("Save a snippet or prefab to a file"), rows).icon("download"))
    }

    /// Deleting a saved one: a menu of its own, away from them (it cannot be undone). None: there are none.
    pub(super) fn snippet_delete_menu(&self, cx: &Context<Self>) -> Option<MenuEntry> {
        let rows = self.snippet_rows(|i| json!({"cmd": "snippet_delete", "index": i}), cx);
        let rows: Vec<_> = rows.into_iter().map(|r| r.icon("delete").danger()).collect();
        (!rows.is_empty()).then(|| MenuEntry::submenu(tr("Delete a snippet"), rows).icon("delete"))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, TestAppContext};

    use super::*;

    #[gpui::test]
    fn what_a_snippet_holds_and_what_is_saved(cx: &mut TestAppContext) {
        let page = cx.new(CanvasPage::new);
        page.update(cx, |p, cx| {
            let node = |key: &str, kind: u8| json!({"key": key, "kind": kind, "title": key, "ins": 1, "outs": 1});
            p.core_canvas(&json!({"nodes": [node("a", 0), node("b", 2), node("pc", 4)], "links": []}), cx);
            assert!(p.snippet_keys().is_empty());
            p.board.select_all();
            assert_eq!(p.snippet_keys(), ["a", "b"]);

            assert!(p.snippet_delete_menu(cx).is_none(), "nothing to delete");
            p.core_snippets(&json!(["a + b"]));
            p.core_snippets(&Value::Null);
            assert_eq!(p.snippets, ["a + b"]);
            assert!(p.snippet_delete_menu(cx).is_some());
        });
    }
}
