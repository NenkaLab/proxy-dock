//! Settings files: a `.routedock` file (`routedock_core::setfile`) or the plain backup of an older version, looked
//! at first, then put in place of the settings or added to the board. What the window showed is what is used: the
//! file is not read again.

use super::*;
use routedock_core::setfile::{self, Error, Meta};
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
    global: Map<String, Value>,
    graph: Map<String, Value>,
}

enum Looked {
    /// a `.routedock` file: its password is asked
    Locked(Meta),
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
        Error::NotOurs => tr("This is not a RouteDock settings file"),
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
        return setfile::head(&text).map(|h| Looked::Locked(h.meta)).map_err(why);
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
    /// Settings > Backup: every block, card and setting in one `.routedock` file under `password`
    pub(super) fn backup(&mut self, client: u64, path: &str, password: &str) {
        let mut graph = self.graph.clone();
        if let Some(pc) = graph.get_mut("pc").and_then(Value::as_object_mut) {
            for k in PC_RUNTIME {
                pc.remove(k);
            }
        }
        let (global, tx) = (self.glob.clone(), self.tx.clone());
        let (path, password) = (path.to_string(), zeroize::Zeroizing::new(password.to_string()));
        // (making the key takes a moment)
        std::thread::spawn(move || {
            let done = setfile::save(Path::new(&path), &global, &graph, &password).map_err(why);
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                let title = tr("Back up the settings");
                match done {
                    Ok(()) => {
                        let text = tr("Settings backed up to {path}").replace("{path}", &path);
                        c.app_log(Level::Setting, &text);
                        c.notice(client, true, &title, &text);
                    }
                    Err(e) => c.notice(client, false, &title, &e),
                }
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
                Ok(Looked::Locked(m)) => {
                    c.send_to(client, &json!({"ev": "file", "stage": "locked", "path": path, "meta": m}))
                }
                Ok(Looked::Plain(l)) => c.file_ready(client, path, l.global, l.graph, None, &[]),
                Err(e) => c.notice(client, false, &tr("Restore from a backup"), &e),
            })));
        });
    }

    pub(super) fn file_open(&mut self, client: u64, path: &str, password: &str) {
        let (path, tx) = (path.to_string(), self.tx.clone());
        let password = zeroize::Zeroizing::new(password.to_string());
        std::thread::spawn(move || {
            let read = read_text(&path).and_then(|text| {
                let meta = setfile::head(&text).map_err(why)?.meta;
                setfile::read(&text, &password).map(|p| (meta, p)).map_err(why)
            });
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| match read {
                Ok((meta, p)) => {
                    let unknown = p.types.unknown_here();
                    let global = config::validate_global(&Value::Object(p.global));
                    c.file_ready(client, path, global, p.graph, Some(meta), &unknown);
                }
                Err(e) => c.send_to(client, &json!({"ev": "file", "stage": "refused", "path": path, "text": e})),
            })));
        });
    }

    fn file_ready(
        &mut self,
        client: u64,
        path: String,
        global: Map<String, Value>,
        graph: Map<String, Value>,
        meta: Option<Meta>,
        unknown: &[String],
    ) {
        // (locked in the meantime: nothing of it is told)
        if self.ui_locked() {
            return;
        }
        let graph = graph::validate(&Value::Object(graph));
        let count = |k: &str| graph[k].as_array().map_or(0, Vec::len);
        let servers =
            graph["outbounds"].as_array().into_iter().flatten().filter_map(|n| n["outbound"]["host"].as_str());
        let msg = json!({"ev": "file", "stage": "ready", "path": path, "meta": meta,
            "cards": count("inbounds"), "exits": count("outbounds"), "others": count("routers") + count("relays"),
            "servers": names(servers), "cautions": cautions(&global, &graph, unknown)});
        self.setfile.opened = Some(Opened { client, path, global, graph });
        self.send_to(client, &msg);
    }

    pub(super) fn file_close(&mut self) {
        self.setfile.opened = None;
    }

    /// What the window showed: in place of the settings, or its blocks added to the board.
    pub(super) fn file_apply(&mut self, client: u64, add: bool) {
        let Some(o) = self.setfile.opened.take_if(|o| o.client == client) else { return };
        if add {
            let snip = json!({"graph": o.graph});
            let (x, y) = (0.0, self.below_blocks());
            let n = routedock_core::snippets::insert(&mut self.graph, &snip, x, y).len();
            self.graph_changed();
            let text = tr("Added {n} blocks from {path}").replace("{n}", &n.to_string()).replace("{path}", &o.path);
            self.app_log(Level::Setting, &text);
            self.notice(client, true, &tr("Restore from a backup"), &text);
        } else {
            self.replace_settings(client, o);
        }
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
        let mut g = o.graph;
        if let Some(pc) = g.get_mut("pc").and_then(Value::as_object_mut) {
            pc.extend(live);
        }
        let mut global = o.global;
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
