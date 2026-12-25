//! Prefabs in the app (`routedock_core::prefabs`): the kept ones, what the group menu does with a copy, and the undo
//! steps that change a prefab with the board.

use super::*;
use routedock_core::prefabs::{self, Applied, Prefab, State as Copy};

#[derive(Default)]
pub(super) struct Prefabs {
    pub(super) list: Vec<Prefab>,
    /// the file is there but cannot be read (why): nothing is written over it
    pub(super) bad: Option<String>,
    /// for the undo step of the change under way: the prefab it changes, as it was
    pub(super) before: Option<(String, Option<Prefab>)>,
}

impl Controller {
    pub(super) fn load_prefabs(&mut self) {
        self.prefabs = Prefabs::default();
        match prefabs::load(&prefabs::path_of(&self.config_path)) {
            Ok(list) => self.prefabs.list = list,
            Err(e) => {
                self.app_log(Level::Warn, &format!("{}: {e}", tr("The prefabs could not be read")));
                self.prefabs.bad = Some(e);
            }
        }
    }

    /// The kept ones, to put on the board: [{id, name}]
    pub(super) fn prefab_names(&self) -> Value {
        self.prefabs.list.iter().map(|p| json!({"id": p.id, "name": p.name})).collect()
    }

    /// The board's groups for the window; a prefab's copy says which and how it stands to it.
    pub(super) fn groups_json(&self) -> Value {
        let mut groups = self.graph.get("groups").cloned().unwrap_or(json!([]));
        for x in groups.as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut) {
            if x.shift_remove("prefab").is_none() {
                continue;
            }
            let gid = x["id"].as_str().unwrap_or("").to_string();
            if let Some((p, state)) = self.prefab_of(&gid) {
                let state = match state {
                    Copy::Same => "same",
                    Copy::Changed => "changed",
                    Copy::Behind => "behind",
                };
                x.insert("prefab".into(), json!({"id": p.id, "name": p.name, "state": state}));
            }
        }
        groups
    }

    fn prefab_of(&self, gid: &str) -> Option<(&Prefab, Copy)> {
        let id = prefabs::of_group(&self.graph, gid)?;
        let p = self.prefabs.list.iter().find(|p| p.id == id)?;
        Some((p, prefabs::state(&self.graph, gid, p)?))
    }

    /// `p` in place of the kept one with its id (or a new one), with what the board became: saved, one undo step.
    /// Err: it could not be saved, and the board and the prefabs are as they were.
    pub(super) fn prefab_put(&mut self, id: &str, p: Option<Prefab>, graph: Map<String, Value>) -> Result<(), String> {
        let could_not = |e: &str| format!("{}: {e}", tr("Could not save the prefabs"));
        if let Some(e) = &self.prefabs.bad {
            return Err(could_not(e));
        }
        let was = self.prefab_set(id, p);
        if let Err(e) = prefabs::save(&prefabs::path_of(&self.config_path), &self.prefabs.list) {
            self.prefab_set(id, was);
            return Err(could_not(&e));
        }
        self.graph = graph;
        self.prefabs.before = Some((id.to_string(), was));
        self.graph_changed();
        self.prefabs.before = None;
        self.send_prefabs();
        Ok(())
    }

    /// What was there before.
    fn prefab_set(&mut self, id: &str, p: Option<Prefab>) -> Option<Prefab> {
        let at = self.prefabs.list.iter().position(|x| x.id == id);
        match (at, p) {
            (Some(i), Some(p)) => Some(std::mem::replace(&mut self.prefabs.list[i], p)),
            (Some(i), None) => Some(self.prefabs.list.remove(i)),
            (None, Some(p)) => {
                self.prefabs.list.push(p);
                None
            }
            (None, None) => None,
        }
    }

    /// An undo step's prefab back; what the step the other way keeps.
    pub(super) fn prefab_swap(&mut self, id: String, was: Option<Prefab>) -> (String, Option<Prefab>) {
        let now = self.prefab_set(&id, was);
        if let Err(e) = prefabs::save(&prefabs::path_of(&self.config_path), &self.prefabs.list) {
            self.app_log(Level::Warn, &format!("{}: {e}", tr("Could not save the prefabs")));
        }
        self.send_prefabs();
        (id, now)
    }

    pub(super) fn send_prefabs(&mut self) {
        let list = self.prefab_names();
        self.broadcast(&json!({"ev": "prefabs", "list": list}));
    }

    /// Another board has come: its copies are brought to the prefabs' newest versions.
    pub(super) fn prefabs_catch_up(&mut self) {
        let n: usize = self.prefabs.list.iter().map(|p| prefabs::update_all(&mut self.graph, p)).sum();
        if n > 0 {
            let text = tr("Prefab copies on this board brought up to date: {n}").replace("{n}", &n.to_string());
            self.app_log(Level::Setting, &text);
        }
    }

    /// A copy with its top left corner at x, y.
    pub(super) fn prefab_insert(&mut self, id: &str, x: f64, y: f64) {
        let Some(p) = self.prefabs.list.iter().find(|p| p.id == id).cloned() else { return };
        if prefabs::insert(&mut self.graph, &p, x, y).is_some() {
            self.app_log(Level::Setting, &tr("Inserted prefab '{name}'").replace("{name}", &p.name));
            self.graph_changed();
        }
    }

    pub(super) fn prefab_command(&mut self, client: u64, cmd: &str, v: &Value) {
        match self.prefab_do(cmd, v) {
            Ok(text) if text.is_empty() => {}
            Ok(text) => {
                self.app_log(Level::Setting, &text);
                self.broadcast(&json!({"ev": "info", "message": text}));
            }
            Err(e) => self.send_to(client, &json!({"ev": "error", "message": e})),
        }
    }

    /// {"id": the group} (or "keys": blocks to be grouped first), "prefab_delete": {"prefab": its id}
    fn prefab_do(&mut self, cmd: &str, v: &Value) -> Result<String, String> {
        let gid = v["id"].as_str().unwrap_or("").to_string();
        let named = |text: &str, name: &str| tr(text).replace("{name}", name);
        if cmd == "prefab_make" {
            let before = self.graph.clone();
            let made = self.prefab_make(gid, v);
            return match made {
                Ok(name) => Ok(named("Made the prefab '{name}'", &name)),
                Err(e) => {
                    // (what was grouped for it goes back)
                    self.graph = before;
                    self.rebuild();
                    self.send_canvas();
                    Err(e)
                }
            };
        }
        if cmd == "prefab_delete" {
            let id = v["prefab"].as_str().unwrap_or("").to_string();
            let Some(p) = self.prefabs.list.iter().find(|p| p.id == id) else { return Ok(String::new()) };
            let name = p.name.clone();
            self.prefab_put(&id, None, self.graph.clone())?;
            return Ok(named("Deleted the prefab '{name}'. Its copies are ordinary groups now", &name));
        }
        let Some((p, _)) = self.prefab_of(&gid) else { return Ok(String::new()) };
        let mut p = p.clone();
        let mut graph = self.graph.clone();
        let done = match cmd {
            "prefab_apply" => match prefabs::apply(&mut graph, &gid, &mut p) {
                Applied::Yes(n) => {
                    let (id, name) = (p.id.clone(), p.name.clone());
                    self.prefab_put(&id, Some(p), graph)?;
                    let text = named("Applied to the prefab '{name}'. Other copies changed on this board: {n}", &name);
                    return Ok(text.replace("{n}", &n.to_string()));
                }
                Applied::Same => return Ok(named("The prefab '{name}' is already like this", &p.name)),
                Applied::Behind => {
                    return Err(named("The prefab '{name}' has a newer version. Update this copy first", &p.name));
                }
            },
            "prefab_update" if prefabs::update(&mut graph, &gid, &p) => "Updated this copy of the prefab '{name}'",
            "prefab_update" => {
                return Err(named(
                    "This copy is too old to keep its changes. Put it back to the prefab '{name}' instead",
                    &p.name,
                ));
            }
            "prefab_revert" if prefabs::revert(&mut graph, &gid, &p) => "Put back as the prefab '{name}' is",
            "prefab_detach" if prefabs::detach(&mut graph, &gid) => "This group no longer follows the prefab '{name}'",
            _ => return Ok(String::new()),
        };
        self.graph = graph;
        self.graph_changed();
        Ok(named(done, &p.name))
    }

    /// Its name.
    fn prefab_make(&mut self, mut gid: String, v: &Value) -> Result<String, String> {
        if gid.is_empty() {
            let keys: Vec<&str> = v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            gid = edit::group_blocks(&mut self.graph, &keys).ok_or_else(|| tr("Select two blocks or more"))?;
            self.auto_ports(&gid);
        }
        let mut graph = self.graph.clone();
        let p = prefabs::make(&mut graph, &gid, &self.prefabs.list)
            .ok_or_else(|| tr("There is nothing in this group that a prefab can hold"))?;
        let (id, name) = (p.id.clone(), p.name.clone());
        self.prefab_put(&id, Some(p), graph)?;
        Ok(name)
    }
}
