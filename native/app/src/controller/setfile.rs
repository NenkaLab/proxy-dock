//! RouteDock's files (`routedock_core::setfile`): the settings, a profile, a snippet or a prefab saved to one; and one
//! opened (or the plain backup of an older version), looked at first, then used. What the window showed is what is
//! used: the file is not read again.

use super::*;
use routedock_core::prefabs::{self, Prefab};
use routedock_core::setfile::{self, Content, Error, Meta, Payload};
use std::io::Read;

/// Settings that stay as they are here, whatever the file says: programs RouteDock would start (a file from
/// somebody else could name any), and who is signed in to this PC's dashboard.
const KEPT: [&str; 3] = ["singbox_path", "hysteria_path", "web_ui_sessions"];

/// how many names a line of the preview lists
const NAMES: usize = 5;

#[derive(Default)]
pub(super) struct SetFile {
    /// a file the user opened (a double click) that no window has shown yet
    waiting: Option<String>,
    /// what the window shows, until it is used or put away
    opened: Option<Opened>,
}

struct Opened {
    client: u64,
    path: String,
    kind: Content,
    what: Payload,
}

/// What is in it, for the window: how many blocks of what kind, and the servers' addresses.
fn holds(graph: &Map<String, Value>, msg: &mut Value) {
    let list = |k: &str| graph.get(k).and_then(Value::as_array).into_iter().flatten();
    let servers = list("outbounds").filter_map(|n| n["outbound"]["host"].as_str());
    msg["cards"] = json!(list("inbounds").count());
    msg["exits"] = json!(list("outbounds").count());
    msg["others"] = json!(list("routers").count() + list("relays").count());
    msg["servers"] = json!(names(servers));
}

enum Looked {
    /// its password is asked
    Locked(Content, Meta),
    /// a file without one
    Open(Content, Meta, Box<Payload>),
    /// a plain backup, already read
    Plain(Box<config::Loaded>),
}

fn read_text(path: &str) -> Result<String, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = vec![];
    f.take(setfile::MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > setfile::MAX_BYTES {
        return Err(tr("The file is too large"));
    }
    String::from_utf8(bytes).map_err(|e| {
        let ours = setfile::is_ours(&String::from_utf8_lossy(e.as_bytes()));
        why(if ours { Error::Broken } else { Error::NotOurs })
    })
}

fn why(e: Error) -> String {
    match e {
        Error::NotOurs => tr("This is not a RouteDock file"),
        Error::Newer(v) => tr("This file was made by a newer RouteDock ({version}): update RouteDock to open it")
            .replace("{version}", &v),
        Error::PasswordShort => tr("The password needs at least 8 characters"),
        Error::Broken => {
            tr("The file is damaged: it was cut off or changed after it was saved. Try another copy of it")
        }
        Error::Password => tr("Wrong password"),
        Error::Damaged(what) => tr("The file is damaged: {what}").replace("{what}", &what),
        Error::Disk(e) => tr("The file could not be saved: {e}").replace("{e}", &e),
        Error::NotAsWritten => tr("The file did not read back as it was saved, so it was not kept. Try another place"),
    }
}

fn look(path: &str) -> Result<Looked, String> {
    let text = read_text(path)?;
    if setfile::is_ours(&text) {
        let h = setfile::head(&text).map_err(why)?;
        if h.key.is_some() {
            return Ok(Looked::Locked(h.kind, h.meta));
        }
        return setfile::read(&text, None).map(|p| Looked::Open(h.kind, h.meta, Box::new(p))).map_err(why);
    }
    // (any JSON would read as empty settings)
    let settings = serde_json::from_str::<Value>(&text)
        .is_ok_and(|v| routedock_core::lock::is_sealed(&text) || v["graph"].is_object() || v["proxies"].is_array());
    if !settings {
        return Err(why(Error::NotOurs));
    }
    match config::parse(&text) {
        Ok(l) if !l.notes.undecryptable.is_empty() => Err(tr(
            "This backup's passwords are locked to the PC and user account that made it; restore it there, or make the backup with \"Restorable on other PCs\"",
        )),
        Ok(l) => Ok(Looked::Plain(Box::new(l))),
        Err(e) => Err(tr("This is not a RouteDock settings file: {e}").replace("{e}", &format!("{e:?}"))),
    }
}

fn names<'a>(all: impl Iterator<Item = &'a str>) -> String {
    let mut all: Vec<&str> = all.filter(|n| !n.is_empty()).collect();
    all.dedup();
    let more = all.len().saturating_sub(NAMES);
    let mut text = all.iter().take(NAMES).copied().collect::<Vec<_>>().join(", ");
    if more > 0 {
        text += &format!(", {}", tr("{n} more").replace("{n}", &more.to_string()));
    }
    text
}

/// What somebody should know before they use these settings.
fn cautions(global: &Map<String, Value>, graph: &Map<String, Value>, unknown: &[String]) -> Vec<String> {
    let list = |k: &str| graph.get(k).and_then(Value::as_array).into_iter().flatten();
    let on = |k: &str| global.get(k) == Some(&json!(true));
    let name = |n: &'_ Value| n["name"].as_str().unwrap_or("").to_string();
    let mut out = vec![];
    if let Some(card) = graph.get("pc").and_then(|p| p["inbound"].as_str())
        && let Some(n) = list("inbounds").find(|n| n["id"] == card)
    {
        out.push(tr("This PC's traffic will go through \"{name}\"").replace("{name}", &name(n)));
    }
    let start: Vec<String> = list("inbounds").filter(|n| n["autostart"] == json!(true)).map(name).collect();
    if !start.is_empty() {
        let text = tr("Cards that start by themselves: {names}");
        out.push(text.replace("{names}", &names(start.iter().map(String::as_str))));
    }
    let open: Vec<String> =
        list("inbounds").filter(|n| routedock_core::firewall::open_to_others(&n["inbound"])).map(name).collect();
    if !open.is_empty() {
        out.push(
            tr("Other devices can connect to: {names}").replace("{names}", &names(open.iter().map(String::as_str))),
        );
    }
    for (key, text) in [
        ("web_ui", "The web dashboard is on, with the file's sign-in"),
        ("sub_serve", "The subscription for other devices is on"),
        ("run_as_admin", "RouteDock will run as administrator"),
    ] {
        if on(key) {
            out.push(tr(text));
        }
    }
    let routines = global.get("routines").and_then(Value::as_array).map_or(0, Vec::len);
    if routines > 0 {
        out.push(tr("Routines: {n}").replace("{n}", &routines.to_string()));
    }
    if !unknown.is_empty() {
        let text = tr("Settings this version does not have, left out: {names}");
        out.push(text.replace("{names}", &names(unknown.iter().map(String::as_str))));
    }
    out
}

impl Controller {
    /// The window wants to save something to a file: it gets what to ask (`pages/setfile.rs`). {"kind", "what": the
    /// profile's name, the snippet's place in the list, the prefab's id}
    pub(super) fn file_new(&mut self, client: u64, v: &Value) {
        let kind = Content::of_key(v["kind"].as_str().unwrap_or(""));
        let Some((kind, p)) = kind.and_then(|k| Some((k, self.file_payload(k, &v["what"], true)?))) else { return };
        // (a prefab's passwords: they go along only under one)
        let secrets =
            kind == Content::Prefab && self.prefabs.list.iter().any(|x| x.id == p.id && x.without_secrets() != x.graph);
        let mut msg = json!({"ev": "file", "stage": "new", "kind": kind.key(), "what": v["what"], "title": p.name,
            "name": kind.file_name(&p.name), "sealed": kind.always_sealed(), "secrets": secrets});
        holds(&p.graph, &mut msg);
        self.send_to(client, &msg);
    }

    /// What a file of `kind` holds. `sealed`: it goes under a password.
    fn file_payload(&mut self, kind: Content, what: &Value, sealed: bool) -> Option<Payload> {
        match kind {
            Content::Settings => Some(Payload::settings(&self.glob, &self.board_to_file())),
            Content::Profile => {
                let name = what.as_str()?;
                // (the board is ahead of its profile's file)
                if name == self.current_profile() {
                    return Some(Payload::blocks(name, &self.board_to_file()));
                }
                let dir = routedock_core::profiles::dir_of(&self.config_path);
                let (graph, notes) = routedock_core::profiles::load_noted(&dir, name)?;
                self.warn_undecryptable(&notes);
                Some(Payload::blocks(name, &graph::validate(&graph)))
            }
            Content::Snippet => {
                let list = routedock_core::snippets::load(&self.snippets_path());
                let s = list.get(usize::try_from(what.as_u64()?).ok()?)?;
                Some(Payload::blocks(s["name"].as_str().unwrap_or(""), &graph::validate(&s["graph"])))
            }
            Content::Prefab => {
                let p = self.prefabs.list.iter().find(|p| Some(p.id.as_str()) == what.as_str())?;
                let graph = if sealed { p.graph.clone() } else { p.without_secrets() };
                Some(Payload { id: p.id.clone(), ..Payload::blocks(&p.name, &graph) })
            }
        }
    }

    /// the board without what is only true of now
    fn board_to_file(&self) -> Map<String, Value> {
        let mut graph = self.graph.clone();
        if let Some(pc) = graph.get_mut("pc").and_then(Value::as_object_mut) {
            for k in PC_RUNTIME {
                pc.remove(k);
            }
        }
        graph
    }

    /// {"kind", "what", "path", "password": "" = without one}
    pub(super) fn file_save(&mut self, client: u64, v: &Value) {
        let path = v["path"].as_str().unwrap_or("").to_string();
        let password = v["password"].as_str().filter(|p| !p.is_empty()).map(|p| zeroize::Zeroizing::new(p.to_string()));
        let Some(kind) = Content::of_key(v["kind"].as_str().unwrap_or("")) else { return };
        let title = match kind {
            Content::Settings => tr("Back up the settings"),
            _ => tr("Save to a file"),
        };
        let what = self.file_payload(kind, &v["what"], password.is_some());
        // (another window may have changed the list since the question)
        let Some(what) = what.filter(|p| v["title"].as_str().is_none_or(|t| t == p.name)) else {
            return self.notice(client, false, &title, &tr("It is not there any more"));
        };
        let tx = self.tx.clone();
        // (making the key takes a moment)
        std::thread::spawn(move || {
            let password = password.as_ref().map(|p| p.as_str());
            let done = setfile::save(Path::new(&path), kind, &what, password).map_err(why);
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| match done {
                Ok(()) => {
                    let text = match kind {
                        Content::Settings => tr("Settings backed up to {path}"),
                        _ => tr("'{name}' saved to {path}").replace("{name}", &what.name),
                    };
                    let text = text.replace("{path}", &path);
                    c.app_log(Level::Setting, &text);
                    c.notice(client, true, &title, &text);
                }
                Err(e) => c.notice(client, false, &title, &e),
            })));
        });
    }

    /// The user opened a file (a double click): the window shows it, once there is one and it is unlocked.
    pub(super) fn file_from_outside(&mut self, path: String) {
        self.setfile.waiting = Some(path);
        self.open_window(0);
        let window = self.clients.iter().find(|(_, c)| c.ready && !c.panel).map(|(n, _)| *n);
        if let Some(n) = window {
            self.file_waiting(n);
        }
    }

    /// Window `n` can show a file now.
    pub(super) fn file_waiting(&mut self, n: u64) {
        if self.ui_locked() {
            return;
        }
        if let Some(path) = self.setfile.waiting.take() {
            self.file_look(n, &path);
        }
    }

    pub(super) fn file_look(&mut self, client: u64, path: &str) {
        self.setfile.opened = None;
        let (path, tx) = (path.to_string(), self.tx.clone());
        std::thread::spawn(move || {
            let looked = look(&path);
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| match looked {
                Ok(Looked::Locked(kind, m)) => c.send_to(
                    client,
                    &json!({"ev": "file", "stage": "locked", "path": path, "kind": kind.key(), "meta": m}),
                ),
                Ok(Looked::Open(kind, m, p)) => c.file_ready(client, path, kind, *p, Some(m)),
                Ok(Looked::Plain(l)) => {
                    let p = Payload::settings(&l.global, &l.graph);
                    c.file_ready(client, path, Content::Settings, p, None);
                }
                Err(e) => c.notice(client, false, &tr("Open a file"), &e),
            })));
        });
    }

    pub(super) fn file_open(&mut self, client: u64, path: &str, password: &str) {
        let (path, tx) = (path.to_string(), self.tx.clone());
        let password = zeroize::Zeroizing::new(password.to_string());
        std::thread::spawn(move || {
            let read = read_text(&path).and_then(|text| {
                let head = setfile::head(&text).map_err(why)?;
                setfile::read(&text, Some(&password)).map(|p| (head, p)).map_err(why)
            });
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| match read {
                Ok((head, p)) => c.file_ready(client, path, head.kind, p, Some(head.meta)),
                Err(e) => c.send_to(client, &json!({"ev": "file", "stage": "refused", "path": path, "text": e})),
            })));
        });
    }

    fn file_ready(&mut self, client: u64, path: String, kind: Content, mut what: Payload, meta: Option<Meta>) {
        // (locked in the meantime: nothing of it is told)
        if self.ui_locked() {
            return;
        }
        let unknown = what.types.unknown_here();
        if kind == Content::Settings {
            what.global = config::validate_global(&Value::Object(what.global));
        }
        what.name = routedock_core::profiles::clean_name(&what.name).unwrap_or_else(|| "RouteDock".into());
        let mut there = false;
        if kind == Content::Prefab {
            let Some(p) = Prefab::from_file(&what.id, &what.name, &what.graph) else {
                return self.notice(client, false, &tr("Open a file"), &why(Error::Damaged("graph.groups".into())));
            };
            there = self.prefabs.list.iter().any(|x| x.id == p.id);
            (what.id, what.graph) = (p.id, p.graph);
        } else {
            what.graph = graph::validate(&Value::Object(what.graph));
        }
        let mut msg = json!({"ev": "file", "stage": "ready", "path": path, "meta": meta, "kind": kind.key(),
            "title": what.name, "there": there, "cautions": cautions(&what.global, &what.graph, &unknown)});
        holds(&what.graph, &mut msg);
        self.setfile.opened = Some(Opened { client, path, kind, what });
        self.send_to(client, &msg);
    }

    pub(super) fn file_close(&mut self) {
        self.setfile.opened = None;
    }

    /// What the window showed, used: "replace" (the settings, or the prefab there is with a newer version of it),
    /// "insert" (its blocks go on the board) or "add" (the settings' blocks too; the others are kept with their like).
    pub(super) fn file_apply(&mut self, client: u64, how: &str) {
        let Some(o) = self.setfile.opened.take_if(|o| o.client == client) else { return };
        if o.kind == Content::Settings && how == "replace" {
            return self.replace_settings(client, o);
        }
        let done = match (o.kind, how) {
            (Content::Settings, "add") | (Content::Snippet, "insert") => {
                let snip = json!({"graph": o.what.graph});
                let (x, y) = (0.0, self.below_blocks());
                let n = routedock_core::snippets::insert(&mut self.graph, &snip, x, y).len();
                self.graph_changed();
                Ok(tr("Added {n} blocks from {path}").replace("{n}", &n.to_string()).replace("{path}", &o.path))
            }
            (Content::Profile, "add") => self.keep_profile(&o.what),
            (Content::Snippet, "add") => self.keep_snippet(&o.what),
            (Content::Prefab, "add" | "replace") => self.keep_prefab(o.what, how == "replace"),
            _ => return,
        };
        if let Ok(text) = &done {
            self.app_log(Level::Setting, text);
        }
        let ok = done.is_ok();
        self.notice(client, ok, &tr("Open a file"), &done.unwrap_or_else(|e| e));
    }

    fn keep_profile(&mut self, p: &Payload) -> Result<String, String> {
        use routedock_core::profiles;
        let dir = profiles::dir_of(&self.config_path);
        let list = profiles::list(&dir);
        let mut names = std::iter::once(p.name.clone()).chain((2..).map(|i| format!("{} {i}", p.name)));
        let name = names.find(|n| !list.contains(n)).unwrap();
        profiles::save(&dir, &name, &Value::Object(p.graph.clone()))
            .map_err(|e| format!("{}: {e}", tr("Could not save the profile")))?;
        self.send_profiles();
        Ok(tr("Added the profile '{name}'").replace("{name}", &name))
    }

    fn keep_snippet(&mut self, p: &Payload) -> Result<String, String> {
        use routedock_core::snippets;
        let mut graph = p.graph.clone();
        // (their file is plain text)
        for list in ["inbounds", "outbounds"] {
            graph.get_mut(list).and_then(Value::as_array_mut).into_iter().flatten().for_each(snippets::without_secrets);
        }
        let path = self.snippets_path();
        let mut list = snippets::load(&path);
        list.push(json!({"name": p.name, "graph": graph}));
        snippets::save(&path, &list).map_err(|e| format!("{}: {e}", tr("Could not save the snippets")))?;
        self.broadcast(&json!({"ev": "snippets", "list": self.snippet_names()}));
        Ok(tr("Added the snippet '{name}'").replace("{name}", &p.name))
    }

    fn keep_prefab(&mut self, what: Payload, replace: bool) -> Result<String, String> {
        let damaged = || why(Error::Damaged("graph.groups".into()));
        let mut new = Prefab::from_file(&what.id, &what.name, &what.graph).ok_or_else(damaged)?;
        let old = self.prefabs.list.iter().find(|p| p.id == new.id).cloned();
        let mut graph = self.graph.clone();
        if let Some(mut p) = old.clone().filter(|_| replace) {
            p.take_file(new);
            let n = prefabs::update_all(&mut graph, &p);
            let (id, name) = (p.id.clone(), p.name.clone());
            self.prefab_put(&id, Some(p), graph)?;
            let text = tr("The prefab '{name}' is now the file's. Copies changed on this board: {n}");
            return Ok(text.replace("{name}", &name).replace("{n}", &n.to_string()));
        }
        if old.is_some() {
            new.id = routedock_core::ids::new_id();
        }
        new.name = prefabs::free_name(&self.prefabs.list, &new.name);
        let (id, name) = (new.id.clone(), new.name.clone());
        self.prefab_put(&id, Some(new), graph)?;
        Ok(tr("Added the prefab '{name}'").replace("{name}", &name))
    }

    /// The file's blocks, cards and settings in place of these (one undo step for the blocks; the PC block's live
    /// state and the app switch stay as they are)
    fn replace_settings(&mut self, client: u64, o: Opened) {
        let live: Vec<(String, Value)> = self
            .graph
            .get("pc")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(k, _)| PC_RUNTIME.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut g = o.what.graph;
        if let Some(pc) = g.get_mut("pc").and_then(Value::as_object_mut) {
            pc.extend(live);
        }
        let mut global = o.what.global;
        for k in KEPT {
            global.insert(k.into(), self.glob[k].clone());
        }
        let old = std::mem::replace(&mut self.glob, config::validate_global(&Value::Object(global)));
        self.renew_lost_addresses();
        *self.shared_glob.locked() = self.glob.clone();
        self.graph = g;
        // (the backup's current profile comes with it)
        let switched = self.glob["profile"] != old["profile"];
        self.switched_from = switched.then(|| old["profile"].as_str().unwrap_or("").to_string());
        self.graph_changed();
        self.switched_from = None;
        if switched {
            self.send_profiles();
        }
        self.manager.apply_global(&self.glob, &self.proxies);
        let to_file = self.glob["log_to_file"] == json!(true);
        self.apply_file_logging(to_file);
        if self.glob["language"] != old["language"] || self.glob["tech_terms"] != old["tech_terms"] {
            let lang = json!({"language": self.glob["language"], "tech_terms": self.glob["tech_terms"]});
            routedock_core::i18n::apply(&lang);
            self.broadcast(&json!({"ev": "language", "language": lang["language"], "tech_terms": lang["tech_terms"]}));
        }
        self.send_settings();
        let text = tr("Settings restored from {path}").replace("{path}", &o.path);
        self.app_log(Level::Setting, &text);
        self.notice(client, true, &tr("Restore from a backup"), &text);
    }

    /// where blocks from elsewhere go: under the ones there are
    pub(super) fn below_blocks(&self) -> f64 {
        let bottom = ["inbounds", "outbounds", "routers", "relays"]
            .iter()
            .flat_map(|k| self.graph[*k].as_array().into_iter().flatten())
            .filter_map(|n| n["pos"][1].as_f64())
            .fold(f64::MIN, f64::max);
        if bottom == f64::MIN { 0.0 } else { bottom + 300.0 }
    }
}
