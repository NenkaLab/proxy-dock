//! RouteDock's own files, to keep or to give to another PC or person. One layout, a kind for each ([`Content`]):
//! `.rdconf` the whole settings (blocks, cards, passwords; the kept profiles, snippets and prefabs), `.rdprofile` one board, `.rdsnippet` a few blocks,
//! `.rdprefab` a prefab. The first two are always under a password of the user's; the others can go without one, and
//! then hold no passwords or keys.
//!
//! ```text
//! 14 bytes  89 "ROUTEDOCK" 0D 0A 1A 0A   what it is (an editor that saves it as text breaks these)
//!  2        the layout's version, 4 the head's length (little endian)
//!           the head: {"kind": "settings", "meta": {"app", "app_version", "created"},
//!               "key": {"algorithm": "argon2id", "memory_kib", "passes", "lanes", "salt"},
//!               "cipher": "chacha20-poly1305"}
//!           the content: nonce | ciphertext and tag, or without a password (no "key" and "cipher") as it is
//! 32        SHA-256 of all the rest
//! ```
//! The head and the content are JSON, deflated.
//!
//! What is outside the content can be read without the password, so it says nothing of what is inside; it is bound to
//! the encryption all the same (the AEAD's additional data), so nothing of the file can be changed without the
//! password. The checksum keeps nobody out (anyone can make a new one, also of a file without a password): it tells a
//! file broken on its way, or edited as text, before a password is asked for.
//! Inside is a [`Payload`]: the settings with the type of every field ([`Types`]). A value that is not of its
//! field's type makes the file damaged, and a field this version knows differently is told before it is used.

use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::Path,
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{config, lock, prefabs::Prefab, util};

/// the newest layout this version reads, and the one it writes
pub const VERSION: u16 = 1;
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// the most a file's content, and its head, may be once inflated
const MAX_PLAIN: u64 = 256 * 1024 * 1024;
const MAX_HEAD: u64 = 64 * 1024;

/// how each file starts, whatever its version
pub const MAGIC: &[u8; 14] = b"\x89ROUTEDOCK\r\n\x1a\n";
/// the magic, the version and the head's length
const START: usize = MAGIC.len() + 2 + 4;
const SUM: usize = 32;

type Obj = Map<String, Value>;

/// What the file holds. (What it says counts, not the file name's ending.)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    /// every block, card and setting
    Settings,
    /// one board under a name
    Profile,
    /// a few blocks
    Snippet,
    Prefab,
}

impl Content {
    pub const ALL: [Content; 4] = [Content::Settings, Content::Profile, Content::Snippet, Content::Prefab];

    /// the file name's ending
    pub fn ext(self) -> &'static str {
        match self {
            Content::Settings => "rdconf",
            Content::Profile => "rdprofile",
            Content::Snippet => "rdsnippet",
            Content::Prefab => "rdprefab",
        }
    }

    /// what it is called in the file
    pub fn key(self) -> &'static str {
        match self {
            Content::Settings => "settings",
            Content::Profile => "profile",
            Content::Snippet => "snippet",
            Content::Prefab => "prefab",
        }
    }

    pub fn of_key(key: &str) -> Option<Content> {
        Content::ALL.into_iter().find(|k| k.key() == key)
    }

    /// never written or read without a password: it has passwords in it
    pub fn always_sealed(self) -> bool {
        matches!(self, Content::Settings | Content::Profile)
    }

    pub fn file_name(self, name: &str) -> String {
        let clean = |c: char| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c };
        let name: String = name.chars().take(80).map(clean).collect();
        let name = name.trim_matches([' ', '.']);
        format!("{}.{}", if name.is_empty() { "RouteDock" } else { name }, self.ext())
    }
}

/// Who made it and when (readable without the password)
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub app: String,
    pub app_version: String,
    /// seconds since 1970, UTC
    pub created: i64,
}

/// how the key is made from the password
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "algorithm", rename_all = "lowercase")]
pub enum KeyFrom {
    Argon2id { memory_kib: u32, passes: u32, lanes: u32, salt: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cipher {
    #[serde(rename = "chacha20-poly1305")]
    ChaCha20Poly1305,
}

/// What is told of the content before it
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    pub kind: Content,
    pub meta: Meta,
    /// both or neither: under a password or not
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<KeyFrom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cipher: Option<Cipher>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldType {
    Bool,
    Integer,
    Number,
    Text,
    List,
    Object,
    /// blocks have it with different types (or it was empty everywhere)
    Any,
}

impl FieldType {
    fn of(v: &Value) -> FieldType {
        match v {
            Value::Null => FieldType::Any,
            Value::Bool(_) => FieldType::Bool,
            Value::Number(n) if n.is_f64() => FieldType::Number,
            Value::Number(_) => FieldType::Integer,
            Value::String(_) => FieldType::Text,
            Value::Array(_) => FieldType::List,
            Value::Object(_) => FieldType::Object,
        }
    }

    /// the type that holds both
    fn with(self, other: FieldType) -> FieldType {
        use FieldType::*;
        match (self, other) {
            (a, b) if a == b => a,
            (Integer, Number) | (Number, Integer) => Number,
            _ => Any,
        }
    }

    fn holds(self, v: &Value) -> bool {
        self == FieldType::Any || self.with(FieldType::of(v)) == self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    #[serde(rename = "type")]
    pub kind: FieldType,
    /// it may be null
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

pub type Fields = BTreeMap<String, Field>;

/// The type of every field, by what has it: the app's settings, an inbound / outbound card's settings, and the
/// blocks themselves (name, place, links).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Types {
    pub global: Fields,
    pub inbound: Fields,
    pub outbound: Fields,
    pub inbound_block: Fields,
    pub outbound_block: Fields,
    pub router_block: Fields,
    pub relay_block: Fields,
}

fn fields_of<'a>(records: impl Iterator<Item = &'a Obj>) -> Fields {
    let mut out = Fields::new();
    for (k, v) in records.flatten() {
        let new = Field { kind: FieldType::of(v), optional: v.is_null() };
        out.entry(k.clone())
            .and_modify(|f| {
                // (a null says nothing of the type)
                f.kind = match (f.optional && f.kind == FieldType::Any, v.is_null()) {
                    (_, true) => f.kind,
                    (true, false) => new.kind,
                    (false, false) => f.kind.with(new.kind),
                };
                f.optional |= new.optional;
            })
            .or_insert(new);
    }
    out
}

fn blocks<'a>(graph: &'a Obj, list: &str) -> impl Iterator<Item = &'a Obj> {
    graph.get(list).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object)
}

fn settings_of<'a>(graph: &'a Obj, list: &str, field: &'static str) -> impl Iterator<Item = &'a Obj> {
    blocks(graph, list).filter_map(move |b| b.get(field)?.as_object())
}

impl Types {
    pub fn of(global: &Obj, graphs: &[&Obj]) -> Types {
        let blocks = |list: &'static str| graphs.iter().flat_map(move |g| blocks(g, list));
        let settings_of = |list: &'static str, field| graphs.iter().flat_map(move |g| settings_of(g, list, field));
        Types {
            global: fields_of(std::iter::once(global)),
            inbound: fields_of(settings_of("inbounds", "inbound")),
            outbound: fields_of(settings_of("outbounds", "outbound")),
            inbound_block: fields_of(blocks("inbounds")),
            outbound_block: fields_of(blocks("outbounds")),
            router_block: fields_of(blocks("routers")),
            relay_block: fields_of(blocks("relays")),
        }
    }

    /// every value is of the type its field is said to have
    fn check(&self, global: &Obj, graph: &Obj) -> Result<(), Error> {
        fn all<'a>(what: &str, fields: &Fields, records: impl Iterator<Item = &'a Obj>) -> Result<(), Error> {
            for (k, v) in records.flatten() {
                let ok = fields.get(k).is_some_and(|f| if v.is_null() { f.optional } else { f.kind.holds(v) });
                if !ok {
                    return Err(Error::Damaged(format!("{what}.{k}")));
                }
            }
            Ok(())
        }
        all("global", &self.global, std::iter::once(global))?;
        all("inbound", &self.inbound, settings_of(graph, "inbounds", "inbound"))?;
        all("outbound", &self.outbound, settings_of(graph, "outbounds", "outbound"))?;
        all("inbound_block", &self.inbound_block, blocks(graph, "inbounds"))?;
        all("outbound_block", &self.outbound_block, blocks(graph, "outbounds"))?;
        all("router_block", &self.router_block, blocks(graph, "routers"))?;
        all("relay_block", &self.relay_block, blocks(graph, "relays"))
    }

    /// The settings this version does not have, or has with another type: it leaves them out.
    pub fn unknown_here(&self) -> Vec<String> {
        let ours = [
            ("global", &self.global, config::global_defaults()),
            ("inbound", &self.inbound, config::inbound_defaults()),
            ("outbound", &self.outbound, config::outbound_defaults()),
        ];
        let mut out = vec![];
        for (what, fields, defaults) in ours {
            for (k, f) in fields {
                // up to 4.7 every file had it, always with the same value
                if (what, k.as_str()) == ("global", "engine") {
                    continue;
                }
                let same = defaults.get(k).is_some_and(|d| {
                    let d = FieldType::of(d);
                    d == FieldType::Any || f.kind == FieldType::Any || d.with(f.kind) != FieldType::Any
                });
                if !same {
                    out.push(format!("{what}.{k}"));
                }
            }
        }
        out
    }
}

/// What is encrypted
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Payload {
    pub types: Types,
    /// a profile's, a snippet's or a prefab's
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// a prefab's id: the same one again is a new version of it
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// the whole settings': the app's own
    #[serde(default, skip_serializing_if = "Obj::is_empty")]
    pub global: Obj,
    pub graph: Obj,
    /// the whole settings': what is kept beside them (None: the file says nothing of it)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profiles: Option<Vec<Named>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippets: Option<Vec<Named>>,
    /// with their earlier versions: copies on the boards may follow one of those
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefabs: Option<Vec<Prefab>>,
}

/// blocks kept under a name: a profile or a snippet
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Named {
    pub name: String,
    pub graph: Obj,
}

impl Payload {
    pub fn settings(global: &Obj, graph: &Obj) -> Payload {
        Payload {
            types: Types::of(global, &[graph]),
            name: String::new(),
            id: String::new(),
            global: global.clone(),
            graph: graph.clone(),
            profiles: None,
            snippets: None,
            prefabs: None,
        }
    }

    /// The whole settings with what is kept beside them.
    pub fn with_kept(mut self, profiles: Vec<Named>, snippets: Vec<Named>, prefabs: Option<Vec<Prefab>>) -> Payload {
        (self.profiles, self.snippets, self.prefabs) = (Some(profiles), Some(snippets), prefabs);
        self.types = Types::of(&self.global, &self.graphs());
        self
    }

    /// every board in it
    fn graphs(&self) -> Vec<&Obj> {
        let named = self.profiles.iter().chain(&self.snippets).flatten().map(|n| &n.graph);
        std::iter::once(&self.graph)
            .chain(named)
            .chain(self.prefabs.iter().flatten().flat_map(Prefab::graphs))
            .collect()
    }

    pub fn blocks(name: &str, graph: &Obj) -> Payload {
        Payload { name: name.into(), ..Payload::settings(&Obj::new(), graph) }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// not one of these files
    NotOurs,
    /// made by a newer RouteDock (its version, if it can be read), or of a kind only that one knows
    Newer(String),
    /// fewer than [`lock::MIN_PASSWORD`] characters (writing)
    PasswordShort,
    /// cut off, or not as it was written (its checksum tells)
    Broken,
    /// the password is not the file's (or somebody changed the file and its checksum: the two look the same)
    Password,
    /// decrypted, but not what it says it is: where
    Damaged(String),
    /// it could not be written: what the system said
    Disk(String),
    /// written, but it does not read back
    NotAsWritten,
    /// over [`MAX_BYTES`]: it could not be read again
    TooLarge,
}

/// The file. Without a password anybody can read it: the caller has taken the secrets out.
pub fn write(kind: Content, payload: &Payload, password: Option<&str>) -> Result<Vec<u8>, Error> {
    if password.map_or(kind.always_sealed(), |p| p.chars().count() < lock::MIN_PASSWORD) {
        return Err(Error::PasswordShort);
    }
    let (memory_kib, passes, lanes) = lock::KDF;
    let head = Head {
        kind,
        meta: Meta {
            app: "RouteDock".into(),
            app_version: crate::update::current_version().into(),
            created: lock::now(),
        },
        key: password.map(|_| {
            let salt = lock::b64(&lock::random::<16>());
            KeyFrom::Argon2id { memory_kib, passes, lanes, salt }
        }),
        cipher: password.map(|_| Cipher::ChaCha20Poly1305),
    };
    seal(&head, payload, password.unwrap_or(""))
}

fn seal(head: &Head, payload: &Payload, password: &str) -> Result<Vec<u8>, Error> {
    let bad = |e: serde_json::Error| Error::Damaged(e.to_string());
    let plain = Zeroizing::new(serde_json::to_vec(payload).map_err(bad)?);
    if plain.len() as u64 > MAX_PLAIN {
        return Err(Error::TooLarge);
    }
    let plain = deflate(&plain);
    let head_bytes = deflate(&serde_json::to_vec(head).map_err(bad)?);
    let mut file = MAGIC.to_vec();
    file.extend(VERSION.to_le_bytes());
    file.extend(u32::try_from(head_bytes.len()).map_err(|_| Error::TooLarge)?.to_le_bytes());
    file.extend(head_bytes.iter());
    match &head.key {
        Some(from) => {
            let data = lock::seal_raw(&*key(from, password)?, &plain, &file);
            file.extend(data);
        }
        None => file.extend(plain.iter()),
    }
    file.extend(Sha256::digest(&file));
    Ok(file)
}

fn deflate(plain: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut e = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::best());
    e.write_all(plain).expect("writing to memory");
    Zeroizing::new(e.finish().expect("writing to memory"))
}

/// None: it is not deflated, or more than `max` (a small file from somebody else must not fill the memory)
fn inflate(data: &[u8], max: u64) -> Option<Zeroizing<Vec<u8>>> {
    let mut plain = Zeroizing::new(vec![]);
    flate2::read::DeflateDecoder::new(data).take(max + 1).read_to_end(&mut plain).ok()?;
    (plain.len() as u64 <= max).then_some(plain)
}

/// Writes a file to `path`. It is written beside it, read back and opened first, so that a file already there
/// is lost only to a good one.
pub fn save(path: &Path, kind: Content, payload: &Payload, password: Option<&str>) -> Result<(), Error> {
    let file = write(kind, payload, password)?;
    if file.len() as u64 > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    // (a link stays one: what it points to is replaced)
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", util::hex(&lock::random::<4>())));
    let tmp = path.with_file_name(name);
    let saved = put(&tmp, &file).and_then(|()| {
        let back = std::fs::read(&tmp).map_err(disk)?;
        if back != file || read(&back, password).is_err() {
            return Err(Error::NotAsWritten);
        }
        std::fs::rename(&tmp, &path).map_err(disk)
    });
    if saved.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    saved
}

/// a new file, on the disk when this returns
fn put(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(disk)?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path).map_err(disk)?;
    f.write_all(bytes).and_then(|()| f.sync_all()).map_err(disk)
}

fn disk(e: std::io::Error) -> Error {
    Error::Disk(e.to_string())
}

fn key(from: &KeyFrom, password: &str) -> Result<lock::Key, Error> {
    let KeyFrom::Argon2id { memory_kib, passes, lanes, salt } = from;
    // (a file from somebody else must not take the PC's memory or minutes)
    if *memory_kib > 512 * 1024 || *passes > 16 || *lanes > 8 {
        return Err(Error::Damaged("key".into()));
    }
    let salt = lock::unb64(salt).ok_or_else(|| Error::Damaged("key.salt".into()))?;
    lock::argon2id(password.as_bytes(), &salt, (*memory_kib, *passes, *lanes)).map_err(Error::Damaged)
}

/// Whether a program argument is such a file's path (the system starts RouteDock with it when one is opened).
pub fn is_path(arg: &str) -> bool {
    let ext = Path::new(arg).extension();
    !arg.starts_with("--") && ext.is_some_and(|e| Content::ALL.iter().any(|k| e.eq_ignore_ascii_case(k.ext())))
}

/// Whether it is meant to be one of these files, a broken one too (a backup of an older version is not).
pub fn is_ours(file: &[u8]) -> bool {
    // (saved as text by an editor the name is still there, a few bytes further on)
    let name = &MAGIC[1..10];
    file.iter().take(32).copied().collect::<Vec<_>>().windows(name.len()).any(|w| w == name)
}

/// A file in its parts, whole: the head, and where the content is.
fn parts(file: &[u8]) -> Result<(Head, std::ops::Range<usize>), Error> {
    if !file.starts_with(MAGIC) {
        return Err(if is_ours(file) { Error::Broken } else { Error::NotOurs });
    }
    let start = file.get(MAGIC.len()..START).ok_or(Error::Broken)?;
    let version = u16::from_le_bytes([start[0], start[1]]);
    let len = u32::from_le_bytes([start[2], start[3], start[4], start[5]]) as usize;
    let head = file[START..].get(..len).and_then(|h| inflate(h, MAX_HEAD));
    let head = head.and_then(|h| serde_json::from_slice::<Value>(&h).ok());
    let newer = || {
        let v = head.as_ref().and_then(|h| h["meta"]["app_version"].as_str());
        Error::Newer(v.unwrap_or("").chars().take(32).collect())
    };
    // (looked at first: the rest of a newer file may not be readable)
    if version > VERSION {
        return Err(newer());
    }
    let end = file.len().checked_sub(SUM).filter(|end| *end >= START).ok_or(Error::Broken)?;
    if Sha256::digest(&file[..end])[..] != file[end..] {
        return Err(Error::Broken);
    }
    let v = head.as_ref().filter(|_| START + len <= end).ok_or_else(|| Error::Damaged("head".into()))?;
    // (whole, but with something this version has no name for)
    let known = |v: &Value, ok: fn(&str) -> bool| v.as_str().is_none_or(ok);
    if !known(&v["kind"], |k| Content::of_key(k).is_some())
        || !known(&v["cipher"], |c| c == "chacha20-poly1305")
        || !known(&v["key"]["algorithm"], |a| a == "argon2id")
    {
        return Err(newer());
    }
    let head = Head::deserialize(v).map_err(|e| Error::Damaged(e.to_string()))?;
    if head.key.is_some() != head.cipher.is_some() || (head.key.is_none() && head.kind.always_sealed()) {
        return Err(Error::Damaged("key".into()));
    }
    Ok((head, START + len..end))
}

/// What can be told without the password.
pub fn head(file: &[u8]) -> Result<Head, Error> {
    parts(file).map(|(head, _)| head)
}

/// What is in the file, each value of the type the file says its field has. (The password: of one that has one.)
pub fn read(file: &[u8], password: Option<&str>) -> Result<Payload, Error> {
    let (head, content) = parts(file)?;
    let (before, data) = (&file[..content.start], &file[content]);
    let plain = match &head.key {
        Some(from) => {
            let key = key(from, password.unwrap_or(""))?;
            inflate(&lock::open_raw(&key, data, before).ok_or(Error::Password)?, MAX_PLAIN)
        }
        None => inflate(data, MAX_PLAIN),
    };
    let plain = plain.ok_or_else(|| Error::Damaged("content".into()))?;
    let p: Payload = serde_json::from_slice(&plain).map_err(|e| Error::Damaged(e.to_string()))?;
    p.graphs().into_iter().try_for_each(|g| p.types.check(&p.global, g))?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PW: &str = "made up 1";

    fn obj(v: Value) -> Obj {
        v.as_object().unwrap().clone()
    }

    fn settings() -> (Obj, Obj) {
        let global = config::validate_global(&json!({"language": "ko", "routines": [{"id": "r", "name": "R"}],
            "speed_servers": [{"id": "custom-1", "name": "A", "download": "https://a.example/f"}]}));
        let graph = crate::graph::validate(&json!({
            "inbounds": [{"id": "i", "name": "In", "target": "r", "pos": [1.5, 2],
                "inbound": {"type": "socks5", "port": 1080, "auth_enabled": true, "username": "u", "password": "secret-in"}},
                {"id": "j", "name": "Alone", "inbound": {"type": "http", "port": 1081}}],
            "outbounds": [{"id": "o", "name": "Out", "outbound": {"type": "trojan", "host": "h.example", "port": 443,
                "password": "secret-out"}}],
            "routers": [{"id": "r", "name": "Router", "default": "o", "rules": []}]}));
        (global, graph)
    }

    fn write(global: &Obj, graph: &Obj, password: &str) -> Result<Vec<u8>, Error> {
        super::write(Content::Settings, &Payload::settings(global, graph), Some(password))
    }

    fn save(path: &Path, global: &Obj, graph: &Obj, password: &str) -> Result<(), Error> {
        super::save(path, Content::Settings, &Payload::settings(global, graph), Some(password))
    }

    fn read(file: &[u8], password: &str) -> Result<Payload, Error> {
        super::read(file, Some(password))
    }

    fn has(file: &[u8], text: &str) -> bool {
        file.windows(text.len()).any(|w| w == text.as_bytes())
    }

    /// `file` with its head changed by `f`, the checksum still the old one
    fn with_head(file: &[u8], f: impl FnOnce(&mut Value)) -> Vec<u8> {
        let (_, content) = parts(file).unwrap();
        let mut head = serde_json::from_slice(&inflate(&file[START..content.start], MAX_HEAD).unwrap()).unwrap();
        f(&mut head);
        let head = deflate(&serde_json::to_vec(&head).unwrap());
        let len = u32::try_from(head.len()).unwrap().to_le_bytes();
        [&file[..START - 4], &len, &head, &file[content.start..]].concat()
    }

    /// as somebody would who changes a file on purpose
    fn sum_again(mut file: Vec<u8>) -> Vec<u8> {
        file.truncate(file.len() - SUM);
        file.extend(Sha256::digest(&file));
        file
    }

    #[test]
    fn settings_come_back_as_they_were() {
        let (global, graph) = settings();
        let text = write(&global, &graph, PW).unwrap();
        assert!(text.starts_with(MAGIC) && std::str::from_utf8(&text).is_err());
        for hidden in ["secret-in", "secret-out", "h.example", "Router"] {
            assert!(!has(&text, hidden), "{hidden} can be read without the password");
        }
        let h = head(&text).unwrap();
        assert_eq!((h.meta.app.as_str(), h.kind), ("RouteDock", Content::Settings));
        assert!(h.meta.created > 1_700_000_000 && !h.meta.app_version.is_empty());
        let p = read(&text, PW).unwrap();
        assert_eq!((&p.global, &p.graph), (&global, &graph));
        assert_eq!(p.types.inbound["port"], Field { kind: FieldType::Integer, optional: false });
        assert_eq!(p.types.inbound["auth_enabled"].kind, FieldType::Bool);
        // (one card goes somewhere, the other nowhere)
        assert_eq!(p.types.inbound_block["target"], Field { kind: FieldType::Text, optional: true });
        // what this version wrote it knows
        assert_eq!(p.types.unknown_here(), Vec::<String>::new());
        assert!(is_path(r"C:\My files\a.RdConf") && !is_path("a.json") && !is_path("--x.rdconf"));
        assert!(is_ours(&text) && !is_ours(b"{\"version\": 3}") && !is_ours(b"no"));
    }

    #[test]
    fn nothing_opens_it_but_its_password_and_no_part_can_be_changed() {
        let (global, graph) = settings();
        assert_eq!(write(&global, &graph, "short").unwrap_err(), Error::PasswordShort);
        let text = write(&global, &graph, PW).unwrap();
        assert_eq!(read(&text, "made up 2").unwrap_err(), Error::Password);
        let changed = |file: Vec<u8>| {
            // (seen without the password, unless the checksum is made again)
            assert_eq!(head(&file).unwrap_err(), Error::Broken);
            read(&sum_again(file), PW).map(|_| ()).unwrap_err()
        };
        assert_eq!(changed(with_head(&text, |h| h["meta"]["created"] = json!(1))), Error::Password);
        assert_eq!(changed(with_head(&text, |h| h["note"] = json!("trust me"))), Error::Password);
        let mut one = text.clone();
        let at = one.len() - SUM - 20;
        one[at] ^= 1;
        assert_eq!(changed(one), Error::Password);
    }

    #[test]
    fn files_that_are_not_to_be_read() {
        let (global, graph) = settings();
        let file = write(&global, &graph, PW).unwrap();
        for other in ["{}", "hello", "", "\u{89}PNG"] {
            assert_eq!(head(other.as_bytes()).unwrap_err(), Error::NotOurs);
        }
        let mut newer = with_head(&file, |h| {
            h["cipher"] = json!("something new");
            h["meta"]["app_version"] = json!("9.0.0");
        });
        assert_eq!(head(&sum_again(newer.clone())).unwrap_err(), Error::Newer("9.0.0".into()));
        newer[MAGIC.len()] = 2;
        assert_eq!(head(&newer).unwrap_err(), Error::Newer("9.0.0".into()));
        // (one that has another head altogether)
        assert_eq!(head(&newer[..START]).unwrap_err(), Error::Newer(String::new()));
        // a kind of a later version is no damage
        let kind = with_head(&file, |h| {
            h["kind"] = json!("theme");
            h["meta"]["app_version"] = json!("9.0.0");
        });
        assert_eq!(head(&sum_again(kind)).unwrap_err(), Error::Newer("9.0.0".into()));
        // a key that would take all the memory is not even tried
        let greedy = with_head(&file, |h| h["key"]["memory_kib"] = json!(u32::MAX));
        assert_eq!(read(&sum_again(greedy), PW).unwrap_err(), Error::Damaged("key".into()));
        // a head longer than the file, and no content
        let mut long = file.clone();
        long[MAGIC.len() + 2..START].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(head(&sum_again(long)).unwrap_err(), Error::Damaged("head".into()));
        let mut empty = file[..parts(&file).unwrap().1.start].to_vec();
        empty.extend([0; SUM]);
        assert_eq!(read(&sum_again(empty), PW).unwrap_err(), Error::Password);
        // what would inflate to more than there may be is not taken
        assert!(inflate(&deflate(&[0; 1000]), 999).is_none() && inflate(&deflate(&[0; 1000]), 1000).is_some());
    }

    /// a few blocks can go without a password, the whole settings and a board cannot: not written and not read so
    #[test]
    fn what_needs_a_password_and_what_does_not() {
        let (global, graph) = settings();
        let blocks = Payload::blocks("My blocks", &graph);
        let text = super::write(Content::Snippet, &blocks, None).unwrap();
        assert!(head(&text).unwrap().key.is_none() && std::str::from_utf8(&text).is_err());
        let p = super::read(&text, None).unwrap();
        assert_eq!((p.name.as_str(), &p.graph, p.global.is_empty()), ("My blocks", &graph, true));
        assert_eq!(p.types.unknown_here(), Vec::<String>::new());
        assert_eq!(super::write(Content::Snippet, &blocks, Some("short")).unwrap_err(), Error::PasswordShort);
        let sealed = super::write(Content::Snippet, &blocks, Some(PW)).unwrap();
        assert!(!has(&sealed, "My blocks"));
        assert_eq!(super::read(&sealed, None).unwrap_err(), Error::Password);
        assert_eq!(super::read(&sealed, Some(PW)).unwrap().name, "My blocks");
        for kind in [Content::Settings, Content::Profile] {
            let p = Payload::settings(&global, &graph);
            assert_eq!(super::write(kind, &p, None).unwrap_err(), Error::PasswordShort);
            let other = with_head(&text, |h| h["kind"] = json!(kind.key()));
            assert_eq!(head(&sum_again(other)).unwrap_err(), Error::Damaged("key".into()));
        }
    }

    /// the kept profiles, snippets and prefabs go along, and their values are looked at like the board's
    #[test]
    fn what_is_kept_beside_the_settings() {
        let (global, graph) = settings();
        let named = |name: &str, host: &str| {
            let g = json!({"outbounds": [{"id": "p", "name": "P", "outbound": {"type": "trojan", "host": host,
                "port": 443, "password": "secret-kept"}}],
                "groups": [{"id": "g", "name": "G", "members": ["p"]}]});
            Named { name: name.into(), graph: crate::graph::validate(&g) }
        };
        let mut prefab = Prefab::from_file("lib", "Way", &named("", "old.example").graph).unwrap();
        prefab.take_file(Prefab::from_file("lib", "Way", &named("", "new.example").graph).unwrap());
        let p = Payload::settings(&global, &graph).with_kept(
            vec![named("Work", "work.example")],
            vec![],
            Some(vec![prefab]),
        );
        let text = super::write(Content::Settings, &p, Some(PW)).unwrap();
        assert!(!has(&text, "work.example") && !has(&text, "secret-kept"));
        let back = read(&text, PW).unwrap();
        assert_eq!((&back.profiles, &back.snippets, &back.prefabs), (&p.profiles, &Some(vec![]), &p.prefabs));
        assert_eq!(back.prefabs.unwrap()[0].graphs().count(), 2);
        // (a file without them says nothing of them)
        assert!(read(&write(&global, &graph, PW).unwrap(), PW).unwrap().profiles.is_none());
        let mut bad = p;
        bad.profiles.as_mut().unwrap()[0].graph["outbounds"][0]["outbound"]["port"] = json!("443");
        let text = super::write(Content::Settings, &bad, Some(PW)).unwrap();
        assert_eq!(read(&text, PW).unwrap_err(), Error::Damaged("outbound.port".into()));
    }

    #[test]
    fn names_of_files() {
        assert_eq!(Content::Prefab.file_name("a/b: \"c\" "), "a_b_ _c_.rdprefab");
        assert_eq!(Content::Snippet.file_name(" .. "), "RouteDock.rdsnippet");
        for k in Content::ALL {
            assert_eq!((Content::of_key(k.key()), serde_json::to_value(k).unwrap()), (Some(k), json!(k.key())));
            assert!(is_path(&k.file_name("x")));
        }
    }

    #[test]
    fn a_broken_file_is_told_from_a_wrong_password() {
        let (global, graph) = settings();
        let text = write(&global, &graph, PW).unwrap();
        // cut off anywhere after its start, or the rest never written
        for part in [MAGIC.len(), START + 3, text.len() / 2, text.len() - 1] {
            let cut = &text[..part];
            assert!(is_ours(cut), "{part}");
            assert_eq!(head(cut).unwrap_err(), Error::Broken, "{part}");
            assert_eq!(head(&[cut, &[0; 50]].concat()).unwrap_err(), Error::Broken, "{part}");
        }
        // opened in a text editor and saved again, in one way or another
        let as_text = String::from_utf8_lossy(&text);
        let latin: String = text.iter().map(|b| char::from(*b)).collect();
        let lines: Vec<u8> = text.iter().copied().filter(|b| *b != b'\r').collect();
        for saved in [as_text.as_bytes(), format!("\u{feff}{as_text}").as_bytes(), latin.as_bytes(), &lines] {
            assert!(is_ours(saved));
            assert_eq!(head(saved).unwrap_err(), Error::Broken);
        }
    }

    #[test]
    fn a_file_is_replaced_only_by_a_good_one() {
        let dir = std::env::temp_dir().join(format!("routedock-setfile-{}", util::hex(&lock::random::<8>())));
        let names = |dir: &Path| {
            let mut names: Vec<_> =
                std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        };
        let (mut global, graph) = settings();
        // (the folder is made)
        let path = dir.join("a.rdconf");
        save(&path, &global, &graph, PW).unwrap();
        global["language"] = json!("de");
        save(&path, &global, &graph, PW).unwrap();
        assert_eq!(read(&std::fs::read(&path).unwrap(), PW).unwrap().global["language"], "de");
        // what cannot be put in place leaves everything as it was
        let taken = dir.join("taken.rdconf");
        std::fs::create_dir(&taken).unwrap();
        std::fs::write(taken.join("x"), "x").unwrap();
        assert!(matches!(save(&taken, &global, &graph, PW).unwrap_err(), Error::Disk(_)));
        assert_eq!(save(&path, &global, &graph, "short").unwrap_err(), Error::PasswordShort);
        assert_eq!((names(&dir), names(&taken)), (vec!["a.rdconf".into(), "taken.rdconf".into()], vec!["x".into()]));
        assert!(read(&std::fs::read(&path).unwrap(), PW).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_value_of_another_type_is_found() {
        let (global, graph) = settings();
        let head = head(&write(&global, &graph, PW).unwrap()).unwrap();
        let types = Types::of(&global, &[&graph]);
        let read_with = |types: Types, global: Obj, graph: Obj| {
            read(&seal(&head, &Payload { types, ..Payload::settings(&global, &graph) }, PW).unwrap(), PW)
        };
        let mut g = graph.clone();
        g["inbounds"][0]["inbound"]["port"] = json!("1080");
        assert_eq!(read_with(types.clone(), global.clone(), g).unwrap_err(), Error::Damaged("inbound.port".into()));
        let mut g = global.clone();
        g["language"] = Value::Null;
        assert_eq!(read_with(types.clone(), g, graph.clone()).unwrap_err(), Error::Damaged("global.language".into()));
        // a field without a type
        let mut g = global.clone();
        g.insert("surprise".into(), json!(1));
        assert_eq!(read_with(types, g.clone(), graph.clone()).unwrap_err(), Error::Damaged("global.surprise".into()));
        // with one it is a setting of another version: told, not refused
        g["timeout"] = json!("long");
        let p = read_with(Types::of(&g, &[&graph]), g, graph).unwrap();
        assert_eq!(p.types.unknown_here(), ["global.surprise", "global.timeout"]);
    }

    #[test]
    fn types_that_differ_between_blocks() {
        let rows = [
            obj(json!({"a": 1, "b": null, "c": 1, "d": [], "e": null})),
            obj(json!({"a": 1.5, "b": "x", "c": "x", "d": [1], "e": null})),
            obj(json!({"a": 2, "b": null, "c": true, "d": [2]})),
        ];
        let f = fields_of(rows.iter());
        let kinds: Vec<_> = f.values().map(|f| (f.kind, f.optional)).collect();
        use FieldType::*;
        assert_eq!(kinds, [(Number, false), (Text, true), (Any, false), (List, false), (Any, true)]);
        assert_eq!(serde_json::to_value(f["b"]).unwrap(), json!({"type": "text", "optional": true}));
    }
}
