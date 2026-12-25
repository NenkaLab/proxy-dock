//! RouteDock's files (`routedock_core::setfile`): the settings, a profile, a snippet or a prefab saved to one; and one
//! opened (or the plain backup of an older version), looked at first, then used. What the window showed is what is
//! used: the file is not read again.

use super::*;
use routedock_core::prefabs::{self, Prefab};
use routedock_core::setfile::{self, Content, Error, Meta, Named, Payload};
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

/// ... and of a whole backup how many profiles, snippets and prefabs (null: it says nothing of them)
fn holds_kept(p: &Payload, msg: &mut Value) {
    msg["profiles"] = json!(p.profiles.as_ref().map(Vec::len));
    msg["snippets"] = json!(p.snippets.as_ref().map(Vec::len));
    msg["prefabs"] = json!(p.prefabs.as_ref().map(Vec::len));
}

/// a board without what is only true of now
fn at_rest(mut graph: Map<String, Value>) -> Map<String, Value> {
    if let Some(pc) = graph.get_mut("pc").and_then(Value::as_object_mut) {
        for k in PC_RUNTIME {
            pc.remove(k);
        }
    }
    graph
}

/// a snippet as it is kept: its file is plain text, and the PC is no part of it
fn as_snippet(mut graph: Map<String, Value>) -> Map<String, Value> {
    for list in ["inbounds", "outbounds"] {
        let blocks = graph.get_mut(list).and_then(Value::as_array_mut).into_iter().flatten();
        blocks.for_each(routedock_core::snippets::without_secrets);
    }
    graph.shift_remove("pc");
    graph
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
        Error::TooLarge => tr("The file is too large"),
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

/// What was done, and what came of the backup's profiles, snippets and prefabs.
fn with_kept(done: String, kept: Result<usize, String>) -> Result<String, String> {
    match kept {
        Ok(0) => Ok(done),
        Ok(n) => {
            Ok(format!("{done}\n{}", tr("Profiles, snippets and prefabs from it: {n}").replace("{n}", &n.to_string())))
        }
        Err(e) => Err(format!("{done}\n{e}")),
    }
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
        holds_kept(&p, &mut msg);
        self.send_to(client, &msg);
    }

    /// What a file of `kind` holds. `sealed`: it goes under a password.
    fn file_payload(&mut self, kind: Content, what: &Value, sealed: bool) -> Option<Payload> {
        match kind {
            Content::Settings => {
                let names = routedock_core::profiles::list(&routedock_core::profiles::dir_of(&self.config_path));
                let profiles = names.into_iter().filter_map(|name| {
                    let graph = self.profile_graph(&name)?;
                    Some(Named { name, graph })
                });
                let profiles = profiles.collect();
                // (some that cannot be read are not the same as none)
                let prefabs = self.prefabs.bad.is_none().then(|| self.prefabs.list.clone());
                let p = Payload::settings(&self.glob, &self.board_to_file());
                Some(p.with_kept(profiles, self.snippets_kept(), prefabs))
            }
            Content::Profile => {
                let name = what.as_str()?;
                Some(Payload::blocks(name, &self.profile_graph(name)?))
            }
            Content::Snippet => {
                let list = self.snippets_kept();
                let s = list.get(usize::try_from(what.as_u64()?).ok()?)?;
                Some(Payload::blocks(&s.name, &s.graph))
            }
            Content::Prefab => {
                let p = self.prefabs.list.iter().find(|p| Some(p.id.as_str()) == what.as_str())?;
                let graph = if sealed { p.graph.clone() } else { p.without_secrets() };
                Some(Payload { id: p.id.clone(), ..Payload::blocks(&p.name, &graph) })
            }
        }
    }

    fn board_to_file(&self) -> Map<String, Value> {
        at_rest(self.graph.clone())
    }

    fn profile_graph(&mut self, name: &str) -> Option<Map<String, Value>> {
        // (the board is ahead of its profile's file)
        if name == self.current_profile() {
            return Some(at_rest(graph::validate(&Value::Object(self.graph.clone()))));
        }
        let dir = routedock_core::profiles::dir_of(&self.config_path);
        let (graph, notes) = routedock_core::profiles::load_noted(&dir, name)?;
        self.warn_undecryptable(&notes);
        Some(at_rest(graph::validate(&graph)))
    }

    fn snippets_kept(&self) -> Vec<Named> {
        let list = routedock_core::snippets::load(&self.snippets_path());
        let named = |s: &Value| Named {
            name: s["name"].as_str().unwrap_or("").into(),
            graph: as_snippet(graph::validate(&s["graph"])),
        };
        list.iter().map(named).collect()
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
                    let mut text = text.replace("{path}", &path);
                    c.app_log(Level::Setting, &text);
                    let whole = kind != Content::Settings || what.prefabs.is_some();
                    if !whole {
                        text += &format!("\n{}", tr("The prefabs could not be read"));
                    }
                    c.notice(client, whole, &title, &text);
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
        for (list, profile) in [(&mut what.profiles, true), (&mut what.snippets, false)] {
            let mut seen = std::collections::HashSet::new();
            *list = list.take().map(|list| {
                let checked = list.into_iter().filter_map(|n| {
                    let graph = graph::validate(&Value::Object(n.graph));
                    if !profile {
                        return Some(Named { name: n.name, graph: as_snippet(graph) });
                    }
                    let name = routedock_core::profiles::clean_name(&n.name).filter(|n| seen.insert(n.clone()))?;
                    Some(Named { name, graph: at_rest(graph) })
                });
                checked.collect()
            });
        }
        what.prefabs = what.prefabs.map(|l| l.into_iter().filter_map(Prefab::from_backup).collect());
        let mut cautions = cautions(&what.global, &what.graph, &unknown);
        let lost = self.kept_replaced(&what);
        if !lost.is_empty() {
            let text = tr("Replaced too, and Undo does not bring them back: {names}");
            cautions.push(text.replace("{names}", &names(lost.iter().map(String::as_str))));
        }
        let mut msg = json!({"ev": "file", "stage": "ready", "path": path, "meta": meta, "kind": kind.key(),
            "title": what.name, "there": there, "cautions": cautions});
        holds(&what.graph, &mut msg);
        holds_kept(&what, &mut msg);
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
        let kept = if o.kind == Content::Settings && how == "add" { self.keep_all(&o.what, false) } else { Ok(0) };
        let done = match (o.kind, how) {
            (Content::Settings, "add") | (Content::Snippet, "insert") => {
                let snip = json!({"graph": o.what.graph});
                let (x, y) = (0.0, self.below_blocks());
                let n = routedock_core::snippets::insert(&mut self.graph, &snip, x, y).len();
                self.graph_changed();
                let text = tr("Added {n} blocks from {path}").replace("{n}", &n.to_string());
                with_kept(text.replace("{path}", &o.path), kept)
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
        let graph = as_snippet(p.graph.clone());
        let path = self.snippets_path();
        let mut list = snippets::load(&path);
        list.push(json!({"name": p.name, "graph": graph}));
        snippets::save(&path, &list).map_err(|e| format!("{}: {e}", tr("Could not save the snippets")))?;
        self.broadcast(&json!({"ev": "snippets", "list": self.snippet_names()}));
        Ok(tr("Added the snippet '{name}'").replace("{name}", &p.name))
    }

    /// The names of what [`Self::keep_all`] would replace for good. (Not the profile this board is: Undo brings the
    /// board back, and which profile it is.)
    fn kept_replaced(&mut self, what: &Payload) -> Vec<String> {
        let mut out = vec![];
        let current = self.current_profile();
        for p in what.profiles.iter().flatten().filter(|p| p.name != current) {
            if self.profile_graph(&p.name).is_some_and(|g| g != p.graph) {
                out.push(p.name.clone());
            }
        }
        let theirs = what.snippets.as_deref().unwrap_or_default();
        let lost = self.snippets_kept().into_iter().filter(|s| theirs.iter().any(|t| t.name == s.name));
        out.extend(lost.filter(|s| !theirs.contains(s)).map(|s| s.name));
        for p in what.prefabs.iter().flatten() {
            let mine = self.prefabs.list.iter().find(|x| x.id == p.id && x.graph != p.graph);
            out.extend(mine.map(|x| x.name.clone()));
        }
        out
    }

    /// A backup's profiles, snippets and prefabs kept here. `replace`: they take the place of those of the same name
    /// (a prefab: the same one); else these stay, and what differs comes beside them. The others stay either way.
    /// How many came; Err: what could not be saved (the rest is).
    fn keep_all(&mut self, what: &Payload, replace: bool) -> Result<usize, String> {
        let (mut n, mut errors) = (0, vec![]);
        for p in what.profiles.iter().flatten() {
            match self.keep_one_profile(p, replace) {
                Ok(new) => n += usize::from(new),
                Err(e) => errors.push(format!("{} ({}): {e}", tr("Could not save the profile"), p.name)),
            }
        }
        if let Some(theirs) = &what.snippets {
            let mine = self.snippets_kept();
            let mut list = mine.clone();
            if replace {
                list.retain(|s| theirs.contains(s) || !theirs.iter().any(|t| t.name == s.name));
            }
            let new: Vec<_> = theirs.iter().filter(|t| !mine.contains(t)).cloned().collect();
            if !new.is_empty() || list != mine {
                n += new.len();
                list.extend(new);
                let rows: Vec<Value> = list.iter().map(|s| json!({"name": s.name, "graph": s.graph})).collect();
                match routedock_core::snippets::save(&self.snippets_path(), &rows) {
                    Ok(()) => self.broadcast(&json!({"ev": "snippets", "list": self.snippet_names()})),
                    Err(e) => errors.push(format!("{}: {e}", tr("Could not save the snippets"))),
                }
            }
        }
        match self.keep_prefabs(what.prefabs.as_deref().unwrap_or_default(), replace) {
            Ok(new) => n += new,
            Err(e) => errors.push(format!("{}: {e}", tr("Could not save the prefabs"))),
        }
        if what.profiles.is_some() {
            self.send_profiles();
        }
        if errors.is_empty() { Ok(n) } else { Err(errors.join("\n")) }
    }

    /// false: it is here already
    fn keep_one_profile(&mut self, p: &Named, replace: bool) -> std::io::Result<bool> {
        let mut name = p.name.clone();
        for i in 2.. {
            match self.profile_graph(&name) {
                Some(g) if g == p.graph => return Ok(false),
                Some(_) if !replace => name = format!("{} {i}", p.name),
                _ => break,
            }
        }
        let dir = routedock_core::profiles::dir_of(&self.config_path);
        routedock_core::profiles::save(&dir, &name, &Value::Object(p.graph.clone())).map(|()| true)
    }

    fn keep_prefabs(&mut self, theirs: &[Prefab], replace: bool) -> Result<usize, String> {
        let mut list = self.prefabs.list.clone();
        let mut n = 0;
        for p in theirs.iter().cloned() {
            if let Some(i) = list.iter().position(|x| x.id == p.id) {
                let mine = list[i].clone();
                n += usize::from(replace && mine.graph != p.graph);
                list[i] = if replace { p.join(mine) } else { mine.join(p) };
            } else {
                let name = prefabs::free_name(&list, &p.name);
                list.push(Prefab { name, ..p });
                n += 1;
            }
        }
        if list != self.prefabs.list {
            if let Some(e) = &self.prefabs.bad {
                return Err(e.clone());
            }
            prefabs::save(&prefabs::path_of(&self.config_path), &list)?;
            self.prefabs.list = list;
            self.send_prefabs();
            // (the board's copies: the same blocks, under the number the version has now)
            self.prefabs_catch_up();
        }
        Ok(n)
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
        // (the profile this board is: its file has the board as it is left, unless the backup has another)
        let current = self.current_profile();
        let mut kept = Ok(0);
        if !current.is_empty() {
            let dir = routedock_core::profiles::dir_of(&self.config_path);
            if let Err(e) = routedock_core::profiles::save(&dir, &current, &Value::Object(self.board_to_file())) {
                kept = Err(format!("{} ({current}): {e}", tr("Could not save the profile")));
            }
        }
        kept = match (kept, self.keep_all(&o.what, true)) {
            (Err(a), Err(b)) => Err(format!("{a}\n{b}")),
            (Err(e), _) | (_, Err(e)) => Err(e),
            (_, n) => n,
        };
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
        self.prefabs_catch_up();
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
        let done = with_kept(tr("Settings restored from {path}").replace("{path}", &o.path), kept);
        let ok = done.is_ok();
        let text = done.unwrap_or_else(|e| e);
        self.app_log(if ok { Level::Setting } else { Level::Warn }, &text);
        self.notice(client, ok, &tr("Restore from a backup"), &text);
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
