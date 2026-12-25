//! Prefabs: a group kept as an original, its copies on the board, and what a copy's menu does with the original. The
//! core keeps them and compares (controller/prefabs.rs); their names come with hello's "add_menu", then ev "prefabs".

use gpui::{Context, WeakEntity};
use routedock_core::i18n::tr;
use serde_json::{Value, json};

use super::{CanvasPage, act};
use crate::{
    canvas::{
        geom::P,
        groups::{PrefabState, PrefabTag},
    },
    ui::menu::MenuEntry,
};

/// What a copy's header says after its name.
pub(super) fn mark(p: &PrefabTag) -> String {
    match p.state {
        PrefabState::Same => tr("Prefab"),
        PrefabState::Changed => tr("Prefab, changed here"),
        PrefabState::Behind => tr("Prefab, has a newer version"),
    }
}

/// The group menu's row: "Make a prefab", or for a copy a menu of what can be done with its prefab.
pub(super) fn group_entry(key: &str, prefab: Option<&PrefabTag>, page: &WeakEntity<CanvasPage>) -> MenuEntry {
    let send = |label: &str, v: Value| {
        let send = act(page.clone(), move |p| {
            p.send(v.clone());
            false
        });
        MenuEntry::item(tr(label), send)
    };
    let to = |cmd: &str| json!({"cmd": cmd, "id": key});
    let Some(p) = prefab else { return send("Make a prefab", to("prefab_make")).icon("save") };
    let mut rows = vec![];
    if p.state == PrefabState::Behind {
        rows.push(send("Update to the newest version", to("prefab_update")).icon("sync"));
    } else {
        let apply = send("Apply the changes to every copy", to("prefab_apply")).icon("save");
        rows.push(apply.disabled(p.state != PrefabState::Changed));
    }
    rows.extend([
        send("Put back as the prefab is", to("prefab_revert")).icon("undo").disabled(p.state == PrefabState::Same),
        MenuEntry::Separator,
        send("Save to a file…", json!({"cmd": "file_new", "kind": "prefab", "what": p.id})).icon("download"),
        send("Stop following the prefab", to("prefab_detach")).icon("close"),
    ]);
    MenuEntry::submenu(tr("Prefab: {name}").replace("{name}", &p.name), rows).icon("save")
}

impl CanvasPage {
    /// The core's list of them.
    pub fn core_prefabs(&mut self, list: &Value) {
        if let Some(list) = list.as_array() {
            let s = |v: &Value| v.as_str().unwrap_or("").to_string();
            self.prefabs = list.iter().map(|p| (s(&p["id"]), s(&p["name"]))).collect();
        }
    }

    /// "Make a prefab" of the selected blocks: they become a group. None: too few, or some are in a group already
    /// (whose own menu has it).
    pub(super) fn prefab_entry(&self, cx: &mut Context<Self>) -> Option<MenuEntry> {
        let keys: Vec<String> = self.board.selected_keys().into_iter().filter(|k| k != "pc").collect();
        if keys.len() < 2 || self.board.selected.iter().any(|&n| self.board.group_of(n).is_some()) {
            return None;
        }
        let make = act(cx.entity().downgrade(), move |p| {
            p.send(json!({"cmd": "prefab_make", "keys": keys}));
            false
        });
        Some(MenuEntry::item(tr("Make a prefab"), make).icon("save"))
    }

    /// A row for each, that sends `command` of its id.
    pub(super) fn prefab_rows(&self, command: impl Fn(&str) -> Value, cx: &Context<Self>) -> Vec<MenuEntry> {
        let page = cx.entity().downgrade();
        let rows = self.prefabs.iter().map(|(id, name)| {
            let v = command(id);
            let send = act(page.clone(), move |p| {
                p.send(v.clone());
                false
            });
            MenuEntry::item(name.clone(), send)
        });
        rows.collect()
    }

    /// Each put on the board as a copy, its top left corner at world point `w`.
    pub(super) fn prefabs_menu(&self, w: P, cx: &Context<Self>) -> MenuEntry {
        let mut rows =
            self.prefab_rows(|id| json!({"cmd": "add", "what": "prefab", "type": id, "x": w.0, "y": w.1}), cx);
        if rows.is_empty() {
            rows = ["None saved yet", "Right-click a group to make one"]
                .map(|t| MenuEntry::item(tr(t), |_, _| {}).disabled(true))
                .to_vec();
        }
        MenuEntry::submenu(tr("Prefabs"), rows).icon("save")
    }

    /// Deleting one: its copies stay, as ordinary groups. None: there are none.
    pub(super) fn prefab_delete_menu(&self, cx: &Context<Self>) -> Option<MenuEntry> {
        let rows = self.prefab_rows(|id| json!({"cmd": "prefab_delete", "prefab": id}), cx);
        let rows: Vec<_> = rows.into_iter().map(|r| r.icon("delete").danger()).collect();
        (!rows.is_empty()).then(|| MenuEntry::submenu(tr("Delete a prefab"), rows).icon("delete"))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, TestAppContext};

    use super::*;

    #[gpui::test]
    fn a_copy_says_how_it_stands_and_blocks_of_a_group_make_no_other(cx: &mut TestAppContext) {
        let page = cx.new(CanvasPage::new);
        page.update(cx, |p, cx| {
            let node = |key: &str| json!({"key": key, "kind": 2, "title": key, "ins": 1, "outs": 1});
            let group = json!({"id": "g", "name": "G", "members": ["a", "b"],
                "prefab": {"id": "p", "name": "Way", "state": "changed"}});
            p.core_canvas(
                &json!({"nodes": [node("a"), node("b"), node("c"), node("d")], "links": [], "groups": [group]}),
                cx,
            );
            let tag = p.board.groups[0].prefab.clone().unwrap();
            assert_eq!((tag.id.as_str(), tag.name.as_str(), tag.state), ("p", "Way", PrefabState::Changed));
            assert_eq!(mark(&tag), tr("Prefab, changed here"));
            p.board.select_all();
            assert!(p.prefab_entry(cx).is_none());
            let free: Vec<u32> = p.board.nodes.iter().filter(|n| n.key == "c" || n.key == "d").map(|n| n.id).collect();
            p.board.selected = free.into_iter().collect();
            assert!(p.prefab_entry(cx).is_some());

            assert!(p.prefab_delete_menu(cx).is_none() && p.to_file_menu(cx).is_none());
            p.core_prefabs(&json!([{"id": "p", "name": "Way"}]));
            p.core_prefabs(&Value::Null);
            assert!(p.prefab_delete_menu(cx).is_some() && p.to_file_menu(cx).is_some());
        });
    }
}
