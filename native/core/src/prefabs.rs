//! Prefabs: groups of blocks that stay linked to an original. A group is made one, then put on boards any number of
//! times. Each copy is an ordinary group that can be edited; "apply" makes one copy's changes the original's, and
//! every other copy follows. What was changed in a copy by hand stays as it is there (until it is put back).
//!
//! The original is a small board of its own: its blocks with ids of their own, and one group. A copy's group has a
//! `prefab` tag {id, rev, ids}: which original, the version it follows, and which block, rule or lane here is which
//! there. A copy is brought to a new version by comparing three: the version it had, the new one, and the copy.
//!
//! Every copy keeps for itself its blocks' names, places and ports, what starts by itself, what the app changes as it
//! runs (a switch, the exit in use, a subscription's servers), and its links to blocks outside the group.
//!
//! Kept in `prefabs.json` beside the settings, the blocks' passwords sealed as there (and the whole file with the
//! app lock's key).

use crate::graph;
use crate::snippets::{LISTS, each_link, free_port, owned_ids, place, rename_ids};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

type Obj = Map<String, Value>;
/// ids of one side -> the other's
type Ids = BTreeMap<String, String>;

/// how many earlier versions are kept (a copy on a board not opened for longer stays as it is)
const OLD: usize = 30;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prefab {
    pub id: String,
    pub name: String,
    pub rev: u64,
    pub graph: Obj,
    /// earlier versions, the oldest first
    #[serde(default)]
    pub old: Vec<Version>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub rev: u64,
    pub graph: Obj,
}

/// How a copy stands to its original.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Same,
    /// changed here
    Changed,
    /// the original has a newer version
    Behind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Tag {
    id: String,
    rev: u64,
    /// the original's id -> the copy's
    ids: Ids,
}

/// a group's `prefab` as kept; None: none that can be used
pub(crate) fn clean_tag(v: &Value) -> Option<Value> {
    let tag = Tag::deserialize(v).ok().filter(|t| !t.id.is_empty())?;
    serde_json::to_value(tag).ok()
}

impl Prefab {
    fn version(&self, rev: u64) -> Option<&Obj> {
        if rev == self.rev { Some(&self.graph) } else { self.old.iter().find(|v| v.rev == rev).map(|v| &v.graph) }
    }

    /// `graph` becomes the newest version.
    fn push(&mut self, graph: Obj) {
        let graph = std::mem::replace(&mut self.graph, graph);
        self.old.push(Version { rev: self.rev, graph });
        self.rev += 1;
        let over = self.old.len().saturating_sub(OLD);
        self.old.drain(..over);
    }

    /// its newest version and the earlier ones
    pub fn graphs(&self) -> impl Iterator<Item = &Obj> {
        std::iter::once(&self.graph).chain(self.old.iter().map(|v| &v.graph))
    }

    /// One from a backup, checked; None: it cannot be used.
    pub fn from_backup(mut self) -> Option<Prefab> {
        self.graph = board(self.graph);
        group(&self.graph)?;
        if self.id.is_empty() || self.id.len() > 64 || self.rev > u64::from(u32::MAX) {
            return None;
        }
        self.old.retain(|v| v.rev < self.rev);
        self.old.sort_by_key(|v| v.rev);
        self.old.dedup_by_key(|v| v.rev);
        for v in &mut self.old {
            v.graph = board(std::mem::take(&mut v.graph));
        }
        Some(self)
    }

    /// The same prefab as it is here and as it is in a backup, made one: as `self` is, and copies that follow a
    /// version of either still find it. (Changed on both sides since they parted, `self`'s versions count.)
    pub fn join(self, other: Prefab) -> Prefab {
        let versions = |p: &Prefab| {
            let mut all: BTreeMap<u64, Obj> = p.old.iter().map(|v| (v.rev, v.graph.clone())).collect();
            all.insert(p.rev, p.graph.clone());
            all
        };
        let (mine, mut all) = (versions(&self), versions(&other));
        let has = |a: &BTreeMap<u64, Obj>, b: &BTreeMap<u64, Obj>| {
            let first = a.keys().next().copied().unwrap_or(0);
            b.iter().all(|(rev, g)| *rev < first || a.get(rev) == Some(g))
        };
        if has(&mine, &all) {
            return self;
        }
        if self.graph == other.graph && has(&all, &mine) {
            return Prefab { name: self.name, ..other };
        }
        all.extend(mine);
        let rev = all.keys().next_back().copied().unwrap_or(0) + 1;
        let over = all.len().saturating_sub(OLD);
        let old = all.into_iter().skip(over).map(|(rev, graph)| Version { rev, graph }).collect();
        Prefab { rev, old, ..self }
    }

    /// One from a file.
    pub fn from_file(id: &str, name: &str, graph: &Obj) -> Option<Prefab> {
        let graph = board(graph.clone());
        group(&graph)?;
        let id = if id.is_empty() || id.len() > 64 { crate::ids::new_id() } else { id.to_string() };
        Some(Prefab { id, name: name.into(), rev: 1, graph, old: vec![] })
    }

    /// Another file of this prefab: its newest version. The passwords and keys the file came without stay.
    pub fn take_file(&mut self, new: Prefab) {
        let mut graph = new.graph;
        for (_, list) in LISTS {
            for n in graph.get_mut(list).and_then(Value::as_array_mut).into_iter().flatten() {
                if let Some(old) = find(&self.graph, n["id"].as_str().unwrap_or("")) {
                    keep_secrets(n, old);
                }
            }
        }
        self.name = new.name;
        self.push(graph);
    }

    /// The original without its passwords and keys, for a file anyone can read.
    pub fn without_secrets(&self) -> Obj {
        let mut graph = self.graph.clone();
        for (_, list) in LISTS {
            for n in graph.get_mut(list).and_then(Value::as_array_mut).into_iter().flatten() {
                crate::snippets::without_secrets(n);
            }
        }
        board(graph)
    }
}

fn keep_secrets(n: &mut Value, old: &Value) {
    let mut bare = old.clone();
    crate::snippets::without_secrets(&mut bare);
    for side in ["inbound", "outbound"] {
        for k in crate::secret::SECRET_FIELDS {
            let empty = |v: &Value| v.is_null() || v == "" || v.as_array().is_some_and(Vec::is_empty);
            if n[side].get(k).is_some_and(|v| empty(v) || *v == bare[side][k]) && old[side].get(k).is_some() {
                n[side][k] = old[side][k].clone();
            }
        }
    }
}

// --- the file ---

pub fn path_of(config_path: &Path) -> PathBuf {
    config_path.with_file_name("prefabs.json")
}

/// what the app lock binds the file's encryption to
const LOCK_WHAT: &str = "prefabs";

/// The saved prefabs (none: there is no file). Err: there is one that cannot be read, which must not be written over.
pub fn load(path: &Path) -> Result<Vec<Prefab>, String> {
    load_with(path, crate::lock::open_keys().as_ref())
}

fn load_with(path: &Path, keys: Option<&crate::lock::Keys>) -> Result<Vec<Prefab>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.to_string()),
    };
    let text = if crate::lock::is_sealed(&text) {
        keys.and_then(|k| crate::lock::open_text(k, LOCK_WHAT, &text)).ok_or("locked")?
    } else {
        zeroize::Zeroizing::new(text)
    };
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let mut list: Vec<Prefab> = serde_json::from_value(v["prefabs"].clone()).map_err(|e| e.to_string())?;
    for p in &mut list {
        for g in std::iter::once(&mut p.graph).chain(p.old.iter_mut().map(|v| &mut v.graph)) {
            crate::config::unseal_graph(g);
            *g = board(std::mem::take(g));
        }
    }
    list.retain(|p| group(&p.graph).is_some());
    Ok(list)
}

pub fn save(path: &Path, list: &[Prefab]) -> Result<(), String> {
    save_with(path, list, crate::lock::open_keys().as_ref())
}

fn save_with(path: &Path, list: &[Prefab], keys: Option<&crate::lock::Keys>) -> Result<(), String> {
    let mut list = list.to_vec();
    for p in &mut list {
        for g in std::iter::once(&mut p.graph).chain(p.old.iter_mut().map(|v| &mut v.graph)) {
            crate::config::seal_graph(g).map_err(|e| format!("{e:?}"))?;
        }
    }
    let text = json!({"version": 1, "prefabs": list}).to_string();
    let text = match keys {
        Some(keys) => crate::lock::seal_text(keys, LOCK_WHAT, &text),
        None => text,
    };
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| e.to_string())
}

/// Read with `from` and written again with `to` (None = plain), when the app lock is turned on or off. How many files
/// that failed for (0 or 1).
pub fn rewrite(path: &Path, from: Option<&crate::lock::Keys>, to: Option<&crate::lock::Keys>) -> usize {
    if !path.exists() {
        return 0;
    }
    usize::from(load_with(path, from).and_then(|list| save_with(path, &list, to)).is_err())
}

/// `name`, or with a number when one has it already
pub fn free_name(list: &[Prefab], name: &str) -> String {
    let taken = |n: &str| list.iter().any(|p| p.name == n);
    let mut names = std::iter::once(name.to_string()).chain((2..).map(|i| format!("{name} {i}")));
    names.find(|n| !taken(n)).unwrap()
}

// --- a copy seen as its original's kind of board ---

/// an original as it is kept: checked, and without the PC's block
fn board(g: Obj) -> Obj {
    let mut g = graph::validate(&Value::Object(g));
    g.shift_remove("pc");
    g
}

/// the original's one group
fn group(lib: &Obj) -> Option<&Value> {
    lib.get("groups")?.as_array()?.first()
}

fn row<'a>(g: &'a Obj, gid: &str) -> Option<&'a Value> {
    g.get("groups")?.as_array()?.iter().find(|x| x["id"] == gid)
}

fn row_mut<'a>(g: &'a mut Obj, gid: &str) -> Option<&'a mut Value> {
    g.get_mut("groups")?.as_array_mut()?.iter_mut().find(|x| x["id"] == gid)
}

fn tag(g: &Obj, gid: &str) -> Option<Tag> {
    Tag::deserialize(row(g, gid)?.get("prefab")?).ok()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
}

fn block_of(key: &str) -> &str {
    key.strip_suffix("/out").unwrap_or(key)
}

/// a canvas key ("<id>" or "<id>/out") with its id changed
fn key_as(key: &str, ids: &Ids) -> String {
    let id = block_of(key);
    format!("{}{}", ids.get(id).map_or(id, String::as_str), &key[id.len()..])
}

fn find<'a>(g: &'a Obj, id: &str) -> Option<&'a Value> {
    graph::find(g, id).map(|(_, n)| n)
}

fn ports(row: &Value) -> Vec<String> {
    ["in", "out"].iter().flat_map(|k| strings(&row["ports"][*k])).collect()
}

/// everything the group's box holds: its blocks' and ports' ids
fn held(row: &Value) -> Vec<String> {
    let mut ids: Vec<String> = vec![];
    for k in strings(&row["members"]).iter().filter(|k| *k != "pc").chain(&ports(row)) {
        if !ids.iter().any(|i| i == block_of(k)) {
            ids.push(block_of(k).to_string());
        }
    }
    ids
}

/// what is kept beside the blocks, by a block's canvas key or a lane's id
const LOOKS: [&str; 3] = ["fills", "lane_names", "lane_colors"];

/// Group `gid` as a small board, its ids as `ids` says (the others the same). Links that leave the group are cut, or
/// with `outside` kept.
fn part(g: &Obj, gid: &str, ids: &Ids, outside: bool) -> Option<Obj> {
    let row = row(g, gid)?;
    let held = held(row);
    let nodes: Vec<(&str, Value)> =
        held.iter().filter_map(|id| graph::find(g, id)).map(|(k, n)| (k, n.clone())).collect();
    if nodes.is_empty() {
        return None;
    }
    let inside: HashSet<String> = nodes.iter().flat_map(|(_, n)| owned_ids(n)).collect();
    let cut = |v: &Value| if v.as_str().is_some_and(|s| inside.contains(s)) { v.clone() } else { Value::Null };
    // (a block taken out of the group is one outside like any other)
    let re = |v: &Value| {
        let id = v.as_str().filter(|s| inside.contains(*s)).and_then(|s| ids.get(s));
        id.map_or_else(|| v.clone(), |s| json!(s))
    };
    let mut out = Obj::new();
    for (kind, mut n) in nodes {
        if !outside {
            each_link(&mut n, &cut);
        }
        rename_ids(&mut n, &re);
        let list = LISTS.iter().find(|(k, _)| *k == kind)?.1;
        out.entry(list).or_insert_with(|| json!([])).as_array_mut()?.push(n);
    }
    for k in LOOKS {
        let Some(all) = g.get(k).and_then(Value::as_object) else { continue };
        let own = all.iter().filter(|(key, _)| inside.contains(block_of(key)));
        out.insert(k.into(), Value::Object(own.map(|(key, v)| (key_as(key, ids), v.clone())).collect()));
    }
    let keys =
        |v: &Value| -> Vec<String> { strings(v).iter().filter(|k| *k != "pc").map(|k| key_as(k, ids)).collect() };
    out.insert(
        "groups".into(),
        json!([{"id": "prefab", "name": row["name"], "color": row["color"], "members": keys(&row["members"]),
            "ports": {"in": keys(&row["ports"]["in"]), "out": keys(&row["ports"]["out"])}}]),
    );
    Some(out)
}

/// What a copy keeps for itself: the block's own fields, then its settings'.
fn own_fields(kind: &str, port: bool) -> (&'static [&'static str], &'static str, &'static [&'static str]) {
    match kind {
        "inbound" => (&["name", "autostart", "pos"], "inbound", &["port"]),
        "outbound" => (
            &["name", "pos"],
            "outbound",
            &["sub_servers", "sub_updated", "sub_used", "sub_total", "sub_expire", "sub_selected", "group_selected"],
        ),
        "router" => (&["name", "pos", "switch_on"], "", &[]),
        // (a port's name is the group's, not a block's)
        _ if port => (&["pos", "number"], "", &[]),
        _ => (&["name", "name_out", "pos", "pos_out", "number"], "", &[]),
    }
}

/// `to`'s own fields as `from` has them
fn copy_own(kind: &str, port: bool, from: &Value, to: &mut Value) {
    let (fields, side, inner) = own_fields(kind, port);
    for k in fields {
        if let Some(v) = from.get(k) {
            to[*k] = v.clone();
        }
    }
    for k in inner {
        if let Some(v) = from[side].get(k) {
            to[side][*k] = v.clone();
        }
    }
}

/// What the original would be with this copy's changes: its ids, and the own fields of the blocks it has already.
fn as_original(g: &Obj, gid: &str, tag: &Tag, lib: &Obj) -> Option<Obj> {
    let back: Ids = tag.ids.iter().map(|(a, b)| (b.clone(), a.clone())).collect();
    let mut out = part(g, gid, &back, false)?;
    let ports: HashSet<String> = ports(group(&out)?).into_iter().collect();
    for (kind, list) in LISTS {
        for n in out.get_mut(list).and_then(Value::as_array_mut).into_iter().flatten() {
            let id = n["id"].as_str().unwrap_or("").to_string();
            if let Some(old) = find(lib, &id) {
                copy_own(kind, ports.contains(&id), old, n);
            } else if kind == "inbound" {
                n["autostart"] = json!(false);
            }
        }
    }
    Some(board(out))
}

/// two boards of a prefab are the same (its name and how its lines run are not looked at)
fn same(a: &Obj, b: &Obj) -> bool {
    let sorted = |v: Option<&Value>| {
        let mut list = v.and_then(Value::as_array).cloned().unwrap_or_default();
        list.sort_by_key(|n| n["id"].as_str().or(n.as_str()).unwrap_or("").to_string());
        list
    };
    let of = |g: &Obj, k: &str| group(g).map(|x| x[k].clone()).unwrap_or_default();
    LISTS.iter().all(|(_, l)| sorted(a.get(*l)) == sorted(b.get(*l)))
        && LOOKS.iter().all(|k| a.get(*k) == b.get(*k))
        && sorted(Some(&of(a, "members"))) == sorted(Some(&of(b, "members")))
        && ["color", "ports"].iter().all(|k| of(a, k) == of(b, k))
}

// --- what can be done ---

/// The prefab group `gid` is a copy of.
pub fn of_group(g: &Obj, gid: &str) -> Option<String> {
    Some(tag(g, gid)?.id)
}

/// None: it is no copy, or of a prefab that is not `p`
pub fn state(g: &Obj, gid: &str, p: &Prefab) -> Option<State> {
    let tag = tag(g, gid).filter(|t| t.id == p.id)?;
    if tag.rev != p.rev {
        return Some(State::Behind);
    }
    let mine = as_original(g, gid, &tag, &p.graph)?;
    Some(if same(&mine, &p.graph) { State::Same } else { State::Changed })
}

/// Fresh ids of the original's for what a copy has and the original has not yet (so no id is ever both a block's here
/// and one of the original's).
fn new_ids(g: &Obj, gid: &str, ids: &mut Ids) {
    let known: HashSet<String> = ids.values().cloned().collect();
    let Some(row) = row(g, gid) else { return };
    for id in held(row).iter().filter_map(|id| find(g, id)).flat_map(owned_ids) {
        if !known.contains(&id) {
            ids.insert(crate::ids::new_id(), id);
        }
    }
}

fn set_tag(g: &mut Obj, gid: &str, tag: &Tag) {
    if let Some(row) = row_mut(g, gid) {
        row["prefab"] = serde_json::to_value(tag).unwrap_or_default();
    }
}

/// The original as the copy has it, laid out as there from its top left corner.
fn draw(g: &Obj, gid: &str, tag: &Tag, lib: &Obj) -> Option<Obj> {
    let mut out = as_original(g, gid, tag, lib)?;
    let corner = |n: &Value| [n.get("pos"), n.get("pos_out")].into_iter().flatten().filter_map(xy).collect::<Vec<_>>();
    let here: Vec<(f64, f64)> = held(row(g, gid)?).iter().filter_map(|id| find(g, id)).flat_map(corner).collect();
    let x0 = here.iter().map(|p| p.0).fold(f64::MAX, f64::min);
    let y0 = here.iter().map(|p| p.1).fold(f64::MAX, f64::min);
    for (_, list) in LISTS {
        for n in out.get_mut(list).and_then(Value::as_array_mut).into_iter().flatten() {
            let Some(real) = tag.ids.get(n["id"].as_str().unwrap_or("")).and_then(|id| find(g, id)) else { continue };
            for k in ["pos", "pos_out"] {
                if let Some((x, y)) = real.get(k).and_then(xy) {
                    n[k] = json!([x - x0, y - y0]);
                }
            }
        }
    }
    let back: HashMap<String, String> = tag.ids.iter().map(|(a, b)| (b.clone(), a.clone())).collect();
    crate::lines::copy(g, &mut out, &back, (-x0, -y0));
    Some(out)
}

fn xy(p: &Value) -> Option<(f64, f64)> {
    Some((p.get(0)?.as_f64()?, p.get(1)?.as_f64()?))
}

/// Group `gid` becomes the first copy of a new prefab with its name.
pub fn make(g: &mut Obj, gid: &str, list: &[Prefab]) -> Option<Prefab> {
    let mut tag = Tag { id: crate::ids::new_id(), rev: 1, ids: Ids::new() };
    new_ids(g, gid, &mut tag.ids);
    let graph = draw(g, gid, &tag, &Obj::new())?;
    group(&graph)?;
    let name = free_name(list, row(g, gid)?["name"].as_str().unwrap_or(""));
    set_tag(g, gid, &tag);
    Some(Prefab { id: tag.id, name, rev: 1, graph, old: vec![] })
}

/// A copy with its top left corner at x, y; its group's id.
pub fn insert(g: &mut Obj, p: &Prefab, x: f64, y: f64) -> Option<String> {
    let lib = group(&p.graph)?.clone();
    let src = Value::Object(p.graph.clone());
    let (_, map) = place(g, &src, x, y);
    let ids: Ids = map.into_iter().collect();
    let keys = |v: &Value| -> Vec<String> { strings(v).iter().map(|k| key_as(k, &ids)).collect() };
    for old in ports(&lib) {
        rename_port(g, &key_as(&old, &ids), find(&p.graph, &old).map(|n| n["name"].clone()));
    }
    looks_as(g, &p.graph, &Obj::new(), &ids);
    let gid = crate::ids::new_id();
    let tag = Tag { id: p.id.clone(), rev: p.rev, ids: ids.clone() };
    let new = json!({"id": gid, "name": p.name, "color": lib["color"], "members": keys(&lib["members"]),
        "collapsed": false, "ports": {"in": keys(&lib["ports"]["in"]), "out": keys(&lib["ports"]["out"])},
        "prefab": tag});
    g.entry("groups").or_insert_with(|| json!([])).as_array_mut()?.push(new);
    graph::clean_groups(g);
    Some(gid)
}

/// (ports' names may repeat, unlike blocks')
fn rename_port(g: &mut Obj, id: &str, name: Option<Value>) {
    let mut relays = g.get_mut("relays").and_then(Value::as_array_mut).into_iter().flatten();
    if let (Some(n), Some(name)) = (relays.find(|n| n["id"] == id), name) {
        n["name"] = name;
    }
}

/// The colours and lane names of `new` on the board, where they differ from `old`'s.
fn looks_as(g: &mut Obj, new: &Obj, old: &Obj, ids: &Ids) {
    for k in LOOKS {
        let of = |g: &Obj| g.get(k).and_then(Value::as_object).cloned().unwrap_or_default();
        let (new, old) = (of(new), of(old));
        for key in new.keys().chain(old.keys()) {
            if !ids.contains_key(block_of(key)) || new.get(key) == old.get(key) {
                continue;
            }
            let here = key_as(key, ids);
            let all = g.entry(k).or_insert_with(|| json!({}));
            // (changed in the copy: it stays)
            if all.get(&here) != old.get(key) {
                continue;
            }
            all[here] = new.get(key).cloned().unwrap_or(json!(""));
        }
    }
    graph::clean_fills(g);
    graph::clean_relay_ui(g);
}

/// What applying a copy's changes came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Applied {
    /// so many other copies on the board follow
    Yes(usize),
    /// there was nothing to apply
    Same,
    /// the original is newer than this copy: that has to come here first
    Behind,
}

/// Copy `gid`'s changes become the original's, and the board's other copies follow.
pub fn apply(g: &mut Obj, gid: &str, p: &mut Prefab) -> Applied {
    match state(g, gid, p) {
        Some(State::Changed) => {}
        Some(State::Behind) => return Applied::Behind,
        _ => return Applied::Same,
    }
    let Some(mut tag) = tag(g, gid) else { return Applied::Same };
    new_ids(g, gid, &mut tag.ids);
    let Some(graph) = draw(g, gid, &tag, &p.graph) else { return Applied::Same };
    p.push(graph);
    tag.rev = p.rev;
    let there: HashSet<String> = LISTS
        .iter()
        .flat_map(|(_, l)| p.graph.get(*l).and_then(Value::as_array).into_iter().flatten())
        .flat_map(owned_ids)
        .collect();
    tag.ids.retain(|k, _| there.contains(k));
    set_tag(g, gid, &tag);
    Applied::Yes(update_all(g, p))
}

/// Every copy of `p` on the board brought to its newest version; how many were behind it.
pub fn update_all(g: &mut Obj, p: &Prefab) -> usize {
    let all: Vec<String> = g
        .get("groups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|x| x["prefab"]["id"] == p.id.as_str())
        .filter_map(|x| x["id"].as_str().map(String::from))
        .collect();
    all.iter().filter(|gid| update(g, gid, p)).count()
}

/// Copy `gid` brought to the newest version, its own changes kept. False: it has it, or the version it had is not
/// known any more.
pub fn update(g: &mut Obj, gid: &str, p: &Prefab) -> bool {
    let Some(tag) = tag(g, gid).filter(|t| t.id == p.id && t.rev != p.rev) else { return false };
    let Some(old) = p.version(tag.rev).cloned() else { return false };
    follow(g, gid, tag, &old, p, false).is_some()
}

/// Copy `gid` as the original is: its own changes go.
pub fn revert(g: &mut Obj, gid: &str, p: &Prefab) -> bool {
    let Some(tag) = tag(g, gid).filter(|t| t.id == p.id) else { return false };
    if state(g, gid, p) == Some(State::Same) {
        return false;
    }
    let base = p.version(tag.rev).unwrap_or(&p.graph);
    let Some(old) = as_original(g, gid, &tag, base) else { return false };
    follow(g, gid, tag, &old, p, true).is_some()
}

/// Group `gid` is an ordinary one from now on.
pub fn detach(g: &mut Obj, gid: &str) -> bool {
    row_mut(g, gid).and_then(Value::as_object_mut).is_some_and(|r| r.shift_remove("prefab").is_some())
}

/// Makes the copy (`mine`, with the original's ids) go as the original went from `old` to `new`: what it has as the old one had
/// it follows, the rest stays. `all`: everything follows but links to outside (`out` tells them).
struct Follow<'a> {
    all: bool,
    out: &'a dyn Fn(&Value) -> bool,
}

impl Follow<'_> {
    fn value(&self, old: Option<&Value>, new: Option<&Value>, mine: Option<&Value>) -> Option<Value> {
        if let (Some(Value::Object(n)), Some(Value::Object(m))) = (new, mine) {
            let mut out = Obj::new();
            for k in n.keys().chain(m.keys().filter(|k| !n.contains_key(*k))) {
                let old = old.and_then(|o| o.get(k));
                let v = match n.get(k) {
                    Some(new) if k == "members" => Some(self.members(old, new, m.get(k))),
                    new => self.value(old, new, m.get(k)),
                };
                if let Some(v) = v {
                    out.insert(k.clone(), v);
                }
            }
            return Some(Value::Object(out));
        }
        if let (Some(Value::Array(n)), Some(Value::Array(m))) = (new, mine)
            && n.iter().chain(m).all(|x| x["id"].is_string())
        {
            return Some(Value::Array(self.rows(old, n, m)));
        }
        let keep = if self.all { new.is_none_or(Value::is_null) && mine.is_some_and(self.out) } else { mine != old };
        if keep { mine.cloned() } else { new.cloned() }
    }

    /// rules, lanes: each by its id, in the new order, those made here after them
    fn rows(&self, old: Option<&Value>, new: &[Value], mine: &[Value]) -> Vec<Value> {
        let in_ = |list: &'_ [Value], id: &Value| list.iter().find(|x| x["id"] == *id).cloned();
        let old = old.and_then(Value::as_array).cloned().unwrap_or_default();
        let mut out = vec![];
        for n in new {
            match (in_(&old, &n["id"]), in_(mine, &n["id"])) {
                (o, Some(m)) => out.extend(self.value(o.as_ref(), Some(n), Some(&m))),
                // (taken out here)
                (Some(_), None) if !self.all => {}
                _ => out.push(n.clone()),
            }
        }
        let own = |m: &&Value| in_(new, &m["id"]).is_none() && in_(&old, &m["id"]).is_none();
        out.extend(mine.iter().filter(own).cloned());
        out
    }

    /// a group block's members: those outside the prefab's group stay beside the ones that follow
    fn members(&self, old: Option<&Value>, new: &Value, mine: Option<&Value>) -> Value {
        let mine = mine.and_then(Value::as_array).cloned().unwrap_or_default();
        let (outside, inside): (Vec<Value>, Vec<Value>) = mine.iter().cloned().partition(|v| (self.out)(v));
        if self.all || Some(&json!(inside)) == old {
            json!(new.as_array().into_iter().flatten().cloned().chain(outside).collect::<Vec<_>>())
        } else {
            json!(mine)
        }
    }
}

fn follow(g: &mut Obj, gid: &str, tag: Tag, old: &Obj, p: &Prefab, all: bool) -> Option<()> {
    let new = &p.graph;
    let back: Ids = tag.ids.iter().map(|(a, b)| (b.clone(), a.clone())).collect();
    let mine = part(g, gid, &back, true)?;
    let owned = |g: &Obj| -> HashSet<String> {
        let lists = LISTS.iter().flat_map(|(_, l)| g.get(*l).and_then(Value::as_array).into_iter().flatten());
        lists.flat_map(owned_ids).collect()
    };
    let (in_new, in_mine) = (owned(new), owned(&mine));
    let on_board = owned(g);
    let out = |v: &Value| v.as_str().is_some_and(|s| on_board.contains(s) && !in_mine.contains(s));
    let how = Follow { all, out: &out };
    let new_ports: HashSet<String> = ports(group(new)?).into_iter().collect();

    // the blocks as they come out, still with the original's ids
    let mut put: Vec<(&str, &str, Value, bool)> = vec![];
    for (kind, list) in LISTS {
        for n in new.get(list).and_then(Value::as_array).into_iter().flatten() {
            let id = n["id"].as_str().unwrap_or("");
            match (find(old, id), find(&mine, id)) {
                (o, Some(m)) => {
                    let mut v = how.value(o, Some(n), Some(m))?;
                    copy_own(kind, new_ports.contains(id), m, &mut v);
                    put.push((kind, list, v, false));
                }
                (Some(_), None) if !all => {}
                _ => put.push((kind, list, n.clone(), true)),
            }
        }
    }
    // ids for what is new here
    let mut ids: Ids = tag.ids.into_iter().filter(|(k, _)| in_mine.contains(k)).collect();
    for id in put.iter().flat_map(|(_, _, n, _)| owned_ids(n)) {
        if in_new.contains(&id) && !in_mine.contains(&id) {
            ids.insert(id, crate::ids::new_id());
        }
    }
    let here = |v: &Value| match v.as_str() {
        Some(s) if ids.contains_key(s) => json!(ids[s]),
        // (to a block that was taken out here)
        Some(s) if in_new.contains(s) => Value::Null,
        _ => v.clone(),
    };
    // a new block's place: from a block both have
    let (dx, dy) = put
        .iter()
        .filter(|(_, _, _, made)| !made)
        .find_map(|(_, _, v, _)| {
            let (a, b) = (xy(&v["pos"])?, xy(&find(new, v["id"].as_str()?)?["pos"])?);
            Some((a.0 - b.0, a.1 - b.1))
        })
        .unwrap_or_default();

    for (kind, list, mut n, made) in put {
        let port = n["id"].as_str().is_some_and(|id| new_ports.contains(id));
        rename_ids(&mut n, &here);
        if !made {
            let at = g.get_mut(list)?.as_array_mut()?.iter_mut().find(|x| x["id"] == n["id"])?;
            *at = n;
            continue;
        }
        for k in ["pos", "pos_out"] {
            if let Some((x, y)) = n.get(k).and_then(xy) {
                n[k] = json!([x + dx, y + dy]);
            }
        }
        if !port {
            n["name"] = json!(crate::edit::unique_name(g, n["name"].as_str().unwrap_or("")));
        }
        if kind == "inbound" {
            n["inbound"]["port"] = json!(free_port(g, n["inbound"]["port"].as_i64().unwrap_or(1080)));
            n["autostart"] = json!(false);
        }
        if n["wireless"] == json!(true) {
            n["number"] = json!(graph::next_wireless_number(g));
        }
        g.entry(list).or_insert_with(|| json!([])).as_array_mut()?.push(n);
    }
    looks_as(g, new, old, &ids);

    // the group's box: what it held and holds no more goes, what is new comes
    let (was, is) = (group(old)?, group(new)?);
    let keys = |v: &Value| -> Vec<String> {
        strings(v).iter().filter(|k| ids.contains_key(block_of(k))).map(|k| key_as(k, &ids)).collect()
    };
    let held_now: HashSet<String> = held(is).into_iter().collect();
    let gone: Vec<String> = held(was)
        .into_iter()
        .filter(|id| !held_now.contains(id) && in_mine.contains(id))
        .map(|id| back.iter().find(|(_, a)| **a == id).map_or(id, |(b, _)| b.clone()))
        .collect();
    let row = row_mut(g, gid)?;
    let mut join = |k: &str, side: Option<&str>| {
        let (new, at) = match side {
            Some(s) => (keys(&is[k][s]), &mut row[k][s]),
            None => (keys(&is[k]), &mut row[k]),
        };
        // (in the original's order, what was made here after it)
        let mine = strings(at);
        let own = mine.iter().filter(|m| !new.contains(m) && !gone.iter().any(|g| g == block_of(m)));
        let next: Vec<&String> = new.iter().chain(own).collect();
        *at = json!(next);
    };
    join("members", None);
    join("ports", Some("in"));
    join("ports", Some("out"));
    if all || row["color"] == was["color"] {
        row["color"] = is["color"].clone();
    }
    let tag = Tag { id: p.id.clone(), rev: p.rev, ids };
    set_tag(g, gid, &tag);
    for id in &gone {
        // (a wireless pair: its halves one after the other)
        for _ in 0..2 {
            crate::edit::delete(g, id);
        }
    }
    *g = graph::validate(&Value::Object(std::mem::take(g)));
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit;

    /// a -> [in] -> r (rule q -> s, default -> [out] -> x); r and s are the group "Way"
    fn board() -> (Obj, String) {
        let mut g = graph::validate(&json!({
            "inbounds": [{"id": "a", "name": "A", "inbound": {"type": "socks5", "port": 1080}, "target": "r"}],
            "outbounds": [
                {"id": "s", "name": "S", "pos": [600, 100], "outbound": {"type": "trojan", "host": "one.example", "port": 443, "password": "made up"}},
                {"id": "x", "name": "X", "pos": [900, 0], "outbound": {"type": "direct"}},
            ],
            "routers": [{"id": "r", "name": "R", "pos": [300, 100], "default": "x",
                "rules": [{"id": "q", "name": "q", "match": {"domain": ["a.example"]}, "target": "s"}]}],
        }));
        let gid = edit::group_blocks(&mut g, &["r", "s"]).unwrap();
        edit::rename_group(&mut g, &gid, "Way");
        let i = edit::add_group_port(&mut g, &gid, "in", 200.0, 100.0).unwrap();
        let lane = find(&g, &i).unwrap().clone();
        g["inbounds"][0]["target"] = lane["inputs"][0]["id"].clone();
        let port = g["relays"].as_array_mut().unwrap().iter_mut().find(|n| n["id"] == i.as_str()).unwrap();
        port["outputs"][0]["target"] = json!("r");
        (graph::validate(&Value::Object(g)), gid)
    }

    /// group `gid`'s block of `list` whose name starts so
    fn of<'a>(g: &'a mut Obj, gid: &str, list: &str, name: &str) -> &'a mut Value {
        let held = held(row(g, gid).unwrap());
        let ours = |n: &&mut Value| {
            held.iter().any(|h| n["id"] == h.as_str()) && n["name"].as_str().unwrap().starts_with(name)
        };
        g[list].as_array_mut().unwrap().iter_mut().find(ours).unwrap()
    }

    fn two() -> (Obj, String, String, Prefab) {
        let (mut g, a) = board();
        let p = make(&mut g, &a, &[]).unwrap();
        let b = insert(&mut g, &p, 0.0, 900.0).unwrap();
        (graph::validate(&Value::Object(g)), a, b, p)
    }

    #[test]
    fn a_copy_is_whole_and_stands_alone() {
        let (mut g, a, b, p) = two();
        assert_eq!((p.name.as_str(), p.rev), ("Way", 1));
        assert_eq!((state(&g, &a, &p), state(&g, &b, &p)), (Some(State::Same), Some(State::Same)));
        // its links inside, none to outside; its passwords
        let (r, s) = (of(&mut g, &b, "routers", "R").clone(), of(&mut g, &b, "outbounds", "S").clone());
        assert_eq!((r["name"].as_str(), &r["default"]), (Some("R 2"), &Value::Null));
        assert_eq!(r["rules"][0]["target"], s["id"]);
        assert_eq!(s["outbound"]["password"], "made up");
        assert!(r["id"] != "r" && r["rules"][0]["id"] != "q");
        let port = ports(row(&g, &b).unwrap());
        let port = find(&g, &port[0]).unwrap();
        assert_eq!((port["name"].as_str(), &port["outputs"][0]["target"]), (Some("Input 1"), &r["id"]));
        // (a pass-through stays one)
        assert!(port.get("dns").is_none());
        // where it is, what it is called and where it leads is its own
        of(&mut g, &b, "routers", "R")["name"] = json!("Mine");
        of(&mut g, &b, "routers", "Mine")["pos"] = json!([5, 5]);
        of(&mut g, &b, "routers", "Mine")["default"] = json!("x");
        of(&mut g, &b, "outbounds", "S")["via"] = json!("x");
        assert_eq!(state(&g, &b, &p), Some(State::Same));
        assert!(detach(&mut g, &b) && !detach(&mut g, &b));
        assert_eq!(state(&g, &b, &p), None);
        assert!(insert(&mut g, &p, 0.0, 0.0).is_some());
    }

    #[test]
    fn what_is_applied_goes_to_every_copy_and_their_own_changes_stay() {
        let (mut g, a, b, mut p) = two();
        let c = insert(&mut g, &p, 0.0, 1800.0).unwrap();
        // b: its own server, and a link to outside
        of(&mut g, &b, "outbounds", "S")["outbound"]["host"] = json!("own.example");
        of(&mut g, &b, "routers", "R")["default"] = json!("x");
        assert_eq!(state(&g, &b, &p), Some(State::Changed));
        assert_eq!(apply(&mut g, &c, &mut p), Applied::Same);

        // a: another port and server, a rule, a block, a rule's sites
        of(&mut g, &a, "outbounds", "S")["outbound"]["host"] = json!("two.example");
        of(&mut g, &a, "outbounds", "S")["outbound"]["port"] = json!(8443);
        let n = edit::add_outbound(&mut g, "direct", None, Some("New"), 700.0, 300.0);
        assert!(edit::add_to_group(&mut g, &a, &n));
        let r = of(&mut g, &a, "routers", "R");
        r["rules"][0]["match"] = json!({"domain": ["b.example"]});
        r["rules"].as_array_mut().unwrap().push(json!({"id": "q2", "name": "q2", "match": {}, "target": n}));
        g = graph::validate(&Value::Object(g));
        assert_eq!(apply(&mut g, &a, &mut p), Applied::Yes(2));
        assert_eq!((p.rev, p.old.len()), (2, 1));
        assert_eq!((state(&g, &a, &p), state(&g, &c, &p)), (Some(State::Same), Some(State::Same)));
        assert_eq!(state(&g, &b, &p), Some(State::Changed));
        for (gid, host, default) in [(&b, "own.example", json!("x")), (&c, "two.example", Value::Null)] {
            let s = of(&mut g, gid, "outbounds", "S")["outbound"].clone();
            assert_eq!((s["host"].as_str(), s["port"].as_i64()), (Some(host), Some(8443)));
            let new = of(&mut g, gid, "outbounds", "New").clone();
            let r = of(&mut g, gid, "routers", "R").clone();
            assert_eq!(r["rules"][0]["match"]["domain"], json!(["b.example"]));
            assert_eq!((&r["rules"][1]["target"], &r["default"]), (&new["id"], &default));
            assert!(r["rules"][1]["id"] != "q2" && new["id"] != n.as_str());
            // (beside the blocks it came with)
            assert_eq!(new["pos"][0].as_f64().unwrap() - r["pos"][0].as_f64().unwrap(), 400.0);
        }

        // the block goes again: everywhere, with what led to it
        edit::delete(&mut g, &n);
        graph::clean_groups(&mut g);
        assert_eq!(apply(&mut g, &a, &mut p), Applied::Yes(2));
        assert!(!g["outbounds"].as_array().unwrap().iter().any(|n| n["name"].as_str().unwrap().starts_with("New")));
        assert_eq!(of(&mut g, &c, "routers", "R")["rules"][1]["target"], Value::Null);
        assert_eq!(state(&g, &c, &p), Some(State::Same));

        // put back: b's own server goes, its link to outside stays
        assert!(revert(&mut g, &b, &p) && !revert(&mut g, &b, &p));
        assert_eq!(of(&mut g, &b, "outbounds", "S")["outbound"]["host"], "two.example");
        assert_eq!(of(&mut g, &b, "routers", "R")["default"], "x");
        assert_eq!(state(&g, &b, &p), Some(State::Same));
    }

    #[test]
    fn a_change_can_come_from_any_copy_and_blocks_taken_out_stay_out() {
        let (mut g, a, b, mut p) = two();
        // the server is taken out of b; a change elsewhere does not bring it back
        let s = of(&mut g, &b, "outbounds", "S")["id"].as_str().unwrap().to_string();
        assert!(edit::take_from_groups(&mut g, &[&s]));
        of(&mut g, &a, "outbounds", "S")["outbound"]["host"] = json!("two.example");
        assert_eq!(apply(&mut g, &a, &mut p), Applied::Yes(1));
        assert_eq!(find(&g, &s).unwrap()["outbound"]["host"], "one.example");
        assert_eq!(held(row(&g, &b).unwrap()).len(), 2);
        assert_eq!(of(&mut g, &b, "routers", "R")["rules"][0]["target"], s.as_str());
        // put back it comes again, a new block
        assert!(revert(&mut g, &b, &p));
        let new = of(&mut g, &b, "outbounds", "S").clone();
        assert!(new["id"] != s.as_str() && new["outbound"]["host"] == "two.example");
        assert_eq!(of(&mut g, &b, "routers", "R")["rules"][0]["target"], new["id"]);
        assert_eq!(state(&g, &b, &p), Some(State::Same));
        // from the copy to the first
        of(&mut g, &b, "routers", "R")["rules"][0]["match"] = json!({"domain": ["c.example"]});
        let port = edit::add_group_port(&mut g, &b, "out", 0.0, 0.0).unwrap();
        edit::set_port_name(&mut g, &port, "Rest");
        assert!(edit::set_group_color(&mut g, &b, "#57ab5a"));
        assert_eq!(apply(&mut g, &b, &mut p), Applied::Yes(1));
        assert_eq!(of(&mut g, &a, "routers", "R")["rules"][0]["match"]["domain"], json!(["c.example"]));
        let first = row(&g, &a).unwrap().clone();
        assert_eq!((first["color"].as_str(), first["ports"]["out"].as_array().unwrap().len()), (Some("#57ab5a"), 1));
        assert_eq!(find(&g, first["ports"]["out"][0].as_str().unwrap()).unwrap()["name"], "Rest");
        // (a's own way in still leads there)
        assert!(crate::graph::loose_end(&g, Some("a")).is_none() || find(&g, "a").unwrap()["target"].is_string());
    }

    #[test]
    fn a_board_opened_later_catches_up() {
        let (mut g, a, _, mut p) = two();
        let left = g.clone();
        for host in ["two.example", "three.example"] {
            of(&mut g, &a, "outbounds", "S")["outbound"]["host"] = json!(host);
            assert_eq!(apply(&mut g, &a, &mut p), Applied::Yes(1));
        }
        let mut later = left.clone();
        assert_eq!(state(&later, &a, &p), Some(State::Behind));
        assert_eq!(apply(&mut later, &a, &mut p.clone()), Applied::Behind);
        assert_eq!(update_all(&mut later, &p), 2);
        assert_eq!(of(&mut later, &a, "outbounds", "S")["outbound"]["host"], "three.example");
        // so long ago that its version is gone: as it is, until it is put back
        p.old.clear();
        let mut later = left;
        assert_eq!(update_all(&mut later, &p), 0);
        assert!(revert(&mut later, &a, &p));
        assert_eq!(state(&later, &a, &p), Some(State::Same));
        for _ in 0..OLD + 5 {
            p.push(p.graph.clone());
        }
        assert_eq!((p.old.len(), p.old.last().unwrap().rev), (OLD, p.rev - 1));
    }

    /// a prefab here and the same one in a backup: whichever counts, copies that follow either's versions find them
    #[test]
    fn two_histories_become_one() {
        let (mut g, a, b, first) = two();
        let host = |g: &mut Obj, gid: &str, to: &str| of(g, gid, "outbounds", "S")["outbound"]["host"] = json!(to);
        let mut here = first.clone();
        host(&mut g, &a, "here.example");
        assert_eq!(apply(&mut g, &a, &mut here), Applied::Yes(1));
        // (the backup is older: nothing new here; put back, it is a newer version of it)
        assert_eq!(here.clone().join(first.clone()), here);
        let mut back = first.clone().join(here.clone());
        assert_eq!((back.rev, &back.graph, back.old.len()), (3, &first.graph, 2));
        assert_eq!(back.clone().join(here.clone()), back);
        assert_eq!(first.clone().join(back.clone()), back);
        assert_eq!(update_all(&mut g, &back), 2);
        assert_eq!(of(&mut g, &b, "outbounds", "S")["outbound"]["host"], "one.example");
        assert_eq!(state(&g, &a, &back), Some(State::Same));

        // changed on both sides since: one's versions count, and the number is new to both
        let mut there = first.clone();
        there.push(first.without_secrets());
        there.push(first.without_secrets());
        let both = here.clone().join(there.clone());
        assert_eq!((both.rev, &both.graph), (4, &here.graph));
        assert_eq!((both.version(2), both.version(3)), (Some(&here.graph), Some(&there.graph)));
        // however often: no more are kept than of any
        for _ in 0..OLD + 5 {
            back.push(first.graph.clone());
        }
        assert_eq!(here.join(back).old.len(), OLD);
        // numbers no version has are not taken
        assert!(Prefab { rev: u64::MAX, ..first.clone() }.from_backup().is_none());
        assert_eq!(first.clone().from_backup(), Some(first));
    }

    #[test]
    fn cards_wireless_pairs_and_looks() {
        let mut g = graph::validate(&json!({
            "inbounds": [{"id": "a", "name": "A", "autostart": true, "inbound": {"type": "socks5", "port": 1080}, "target": "wi"}],
            "outbounds": [{"id": "d", "name": "D", "outbound": {"type": "direct"}}],
            "relays": [{"id": "w", "name": "W", "wireless": true, "number": 1, "inputs": [{"id": "wi", "out": "wo"}],
                "outputs": [{"id": "wo", "target": "d"}]}],
            "fills": {"a": "#57ab5a", "w/out": "#112233"},
        }));
        let gid = edit::group_blocks(&mut g, &["a", "w", "w/out", "d"]).unwrap();
        let mut p = make(&mut g, &gid, &[]).unwrap();
        let b = insert(&mut g, &p, 0.0, 500.0).unwrap();
        let card = of(&mut g, &b, "inbounds", "A").clone();
        assert_eq!((card["inbound"]["port"].as_i64(), card["autostart"].as_bool()), (Some(1081), Some(false)));
        let pair = of(&mut g, &b, "relays", "W").clone();
        assert_ne!(pair["number"], json!(1));
        assert_eq!(g["fills"][card["id"].as_str().unwrap()], "#57ab5a");
        assert_eq!(g["fills"][format!("{}/out", pair["id"].as_str().unwrap())], "#112233");
        assert_eq!((state(&g, &gid, &p), state(&g, &b, &p)), (Some(State::Same), Some(State::Same)));
        // a port of its own is no change; another colour is, and the pair can go
        of(&mut g, &b, "inbounds", "A")["inbound"]["port"] = json!(5000);
        assert_eq!(state(&g, &b, &p), Some(State::Same));
        assert!(edit::set_fill(&mut g, &[card["id"].as_str().unwrap()], "#ff0000"));
        for _ in 0..2 {
            edit::delete(&mut g, pair["id"].as_str().unwrap());
        }
        graph::clean_groups(&mut g);
        assert_eq!(apply(&mut g, &b, &mut p), Applied::Yes(1));
        assert_eq!((g["fills"]["a"].as_str(), find(&g, "w").is_none()), (Some("#ff0000"), true));
        let a = find(&g, "a").unwrap();
        assert_eq!((a["inbound"]["port"].as_i64(), a["autostart"].as_bool()), (Some(1080), Some(true)));
        assert_eq!(state(&g, &gid, &p), Some(State::Same));
    }

    #[test]
    fn kept_sealed_and_shared_without_secrets() {
        let dir = std::env::temp_dir().join(format!("routedock-prefabs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = path_of(&dir.join("config.json"));
        let (mut g, a, b, mut p) = two();
        assert_eq!(load(&path).unwrap(), vec![]);
        save(&path, &[p.clone()]).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("made up"));
        assert_eq!(load(&path).unwrap(), vec![p.clone()]);
        assert_eq!(free_name(&[p.clone()], "Way"), "Way 2");
        // a file that cannot be read is not taken for none
        std::fs::write(&path, "{").unwrap();
        assert!(load(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);

        // a file without the passwords, changed by somebody: a new version, and the passwords stay
        let bare = p.without_secrets();
        assert!(!json!(bare).to_string().contains("made up"));
        let mut theirs = Prefab::from_file(&p.id, "Their way", &bare).unwrap();
        theirs.graph["outbounds"][0]["outbound"]["host"] = json!("new.example");
        p.take_file(theirs);
        assert_eq!((p.rev, p.name.as_str()), (2, "Their way"));
        assert_eq!(update_all(&mut g, &p), 2);
        for gid in [&a, &b] {
            let s = of(&mut g, gid, "outbounds", "S")["outbound"].clone();
            assert_eq!((s["host"].as_str(), s["password"].as_str()), (Some("new.example"), Some("made up")));
        }
        assert!(Prefab::from_file("", "No group", &Obj::new()).is_none());
    }
}
