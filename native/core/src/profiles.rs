//! Profiles (workspaces): whole canvases kept under a name in `profiles/` beside the settings, one file each
//! ({"name", "graph"}), so a board for home and one for work can be switched in one step. The blocks' passwords and
//! keys are sealed as in the settings file.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub fn dir_of(config_path: &Path) -> PathBuf {
    config_path.with_file_name("profiles")
}

/// a profile's file: its name with only letters, digits, '-' and '_' kept (others as '_'), plus a hash so two names
/// that look the same differ
fn file_of(dir: &Path, name: &str) -> PathBuf {
    let slug: String =
        name.chars().take(40).map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let hash = name.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    dir.join(format!("{slug}-{:08x}.json", hash as u32))
}

/// a usable profile name: trimmed, 1-60 characters, no control characters
pub fn clean_name(name: &str) -> Option<String> {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(60).collect();
    (!n.is_empty()).then_some(n)
}

/// the saved profiles' names, sorted (case ignored)
pub fn list(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| read(&e.path()))
        .filter_map(|v| v["name"].as_str().map(String::from))
        .collect();
    out.sort_by_key(|n| n.to_lowercase());
    out.dedup();
    out
}

/// what the app lock binds a profile's encryption to
const LOCK_WHAT: &str = "profile";

/// a profile file's contents (opened with the app lock's data key when it is encrypted), the secrets still sealed
fn read(path: &Path) -> Option<Value> {
    read_with(path, crate::lock::open_keys().as_ref())
}

fn read_with(path: &Path, keys: Option<&crate::lock::Keys>) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    if crate::lock::is_sealed(&text) {
        let plain = crate::lock::open_text(keys?, LOCK_WHAT, &text)?;
        return serde_json::from_str(&plain).ok();
    }
    serde_json::from_str(&text).ok()
}

pub fn save(dir: &Path, name: &str, graph: &Value) -> std::io::Result<()> {
    save_with(dir, name, graph, crate::lock::open_keys().as_ref())
}

fn save_with(dir: &Path, name: &str, graph: &Value, keys: Option<&crate::lock::Keys>) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    write(&file_of(dir, name), name, graph, keys)
}

/// the profile's file with its secrets sealed (those sealed already, read by [`read`], stay as they are)
fn write(path: &Path, name: &str, graph: &Value, keys: Option<&crate::lock::Keys>) -> std::io::Result<()> {
    let mut graph = graph.clone();
    if let Some(g) = graph.as_object_mut() {
        crate::config::seal_graph(g).map_err(|e| std::io::Error::other(format!("{e:?}")))?;
    }
    let tmp = path.with_extension("json.tmp");
    let text = json!({"name": name, "graph": graph}).to_string();
    // (the app lock: encrypted with the data key)
    let text = match keys {
        Some(keys) => crate::lock::seal_text(keys, LOCK_WHAT, &text),
        None => text,
    };
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// Profiles of a version that kept passwords as they are (up to 4.0.0), written again with them sealed. Returns how
/// many could not be written (they stay as they were).
pub fn seal_plain(dir: &Path) -> usize {
    seal_plain_with(dir, crate::lock::open_keys().as_ref())
}

fn seal_plain_with(dir: &Path, keys: Option<&crate::lock::Keys>) -> usize {
    let mut failed = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let Some(v) = read_with(&path, keys) else { continue };
        let (Some(name), Some(graph)) = (v["name"].as_str(), v["graph"].as_object()) else { continue };
        if crate::config::unseal_graph(&mut graph.clone()).needs_save && write(&path, name, &v["graph"], keys).is_err()
        {
            failed += 1;
        }
    }
    failed
}

/// Every profile file read with `from` and written again with `to` (None = plain): when the app lock is turned on
/// or off. Returns how many could not be read (another lock's) or written.
pub fn rewrite_all(dir: &Path, from: Option<&crate::lock::Keys>, to: Option<&crate::lock::Keys>) -> usize {
    let mut failed = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.path().extension().is_none_or(|x| x != "json") {
            continue;
        }
        match read_with(&e.path(), from) {
            Some(v) if v["name"].is_string() => {
                if save_with(dir, v["name"].as_str().unwrap_or(""), &v["graph"], to).is_err() {
                    failed += 1;
                }
            }
            _ => failed += 1,
        }
    }
    failed
}

/// a profile's graph (as saved: the caller validates it)
pub fn load(dir: &Path, name: &str) -> Option<Value> {
    load_noted(dir, name).map(|(graph, _)| graph)
}

/// [`load`], and the secrets that could not be decrypted (another user's or PC's; left empty)
pub fn load_noted(dir: &Path, name: &str) -> Option<(Value, crate::config::LoadNotes)> {
    let mut v = read(&file_of(dir, name))?;
    if v["name"] != json!(name) {
        return None;
    }
    let mut graph = v["graph"].take();
    let notes = graph.as_object_mut().map(crate::config::unseal_graph).unwrap_or_default();
    Some((graph, notes))
}

pub fn delete(dir: &Path, name: &str) -> bool {
    std::fs::remove_file(file_of(dir, name)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_list_load_delete() {
        let dir = std::env::temp_dir().join(format!("pd-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(list(&dir).is_empty());
        save(&dir, "Work", &json!({"inbounds": [1]})).unwrap();
        save(&dir, "home / 집", &json!({"inbounds": [2]})).unwrap();
        save(&dir, "Work", &json!({"inbounds": [3]})).unwrap();
        assert_eq!(list(&dir), ["home / 집", "Work"]);
        assert_eq!(load(&dir, "Work").unwrap(), json!({"inbounds": [3]}));
        assert!(load(&dir, "work").is_none());
        assert!(delete(&dir, "Work") && !delete(&dir, "Work"));
        assert_eq!(list(&dir), ["home / 집"]);
        assert_eq!(clean_name("  a\tb "), Some("ab".into()));
        assert_eq!(clean_name("   "), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn board() -> Value {
        json!({"inbounds": [{"id": "a", "inbound": {"type": "trojan", "srv_password": "비밀 srv"}}],
            "outbounds": [{"id": "o", "outbound": {"type": "shadowsocks", "host": "h.example", "ss_password": "ss pw"}}]})
    }

    fn plain(text: &str) -> bool {
        text.contains("비밀 srv") || text.contains("ss pw")
    }

    #[test]
    fn passwords_are_saved_sealed() {
        let dir = std::env::temp_dir().join(format!("pd-profiles-seal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save(&dir, "Work", &board()).unwrap();
        let text = std::fs::read_to_string(file_of(&dir, "Work")).unwrap();
        assert!(!plain(&text) && text.contains("h.example"));
        let (graph, notes) = load_noted(&dir, "Work").unwrap();
        assert_eq!(graph, board());
        assert!(!notes.needs_save && notes.undecryptable.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Profiles of an older version: read as before, sealed at the next start; what cannot be opened here is kept
    #[test]
    fn plain_profiles_are_sealed_and_nothing_is_lost() {
        let dir = std::env::temp_dir().join(format!("pd-profiles-old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sealed = if cfg!(windows) { "password_dpapi" } else { "password_sealed" };
        let mut old = board();
        old["outbounds"][0]["outbound"][sealed] = json!("AAAA");
        let path = file_of(&dir, "Work");
        std::fs::write(&path, json!({"name": "Work", "graph": old}).to_string()).unwrap();
        std::fs::write(dir.join("broken.json"), "{").unwrap();
        assert_eq!(load(&dir, "Work").unwrap()["inbounds"], board()["inbounds"]);

        assert_eq!(seal_plain_with(&dir, None), 0);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!plain(&text) && text.contains("AAAA"), "{text}");
        let (graph, notes) = load_noted(&dir, "Work").unwrap();
        assert_eq!(graph["inbounds"], board()["inbounds"]);
        assert_eq!(graph["outbounds"][0]["outbound"]["ss_password"], "ss pw");
        assert_eq!((notes.undecryptable.len(), notes.undecryptable[0].0.as_str()), (1, "o"));
        // sealed already: left alone
        assert_eq!(seal_plain_with(&dir, None), 0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert_eq!(std::fs::read_to_string(dir.join("broken.json")).unwrap(), "{");

        // the app lock on and off again: the passwords stay sealed
        let pw = crate::lock::Secret::Password(zeroize::Zeroizing::new("password1".into()));
        let (_, keys, _) = crate::lock::Vault::create(&pw, 12, Default::default()).unwrap();
        std::fs::remove_file(dir.join("broken.json")).unwrap();
        assert_eq!(rewrite_all(&dir, None, Some(&keys)), 0);
        assert!(crate::lock::is_sealed(&std::fs::read_to_string(&path).unwrap()));
        assert_eq!(seal_plain_with(&dir, Some(&keys)), 0);
        assert_eq!(rewrite_all(&dir, Some(&keys), None), 0);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!plain(&text) && text.contains("AAAA"));
        assert_eq!(load(&dir, "Work").unwrap()["inbounds"], board()["inbounds"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_lock_encrypts_and_restores_profiles() {
        let dir = std::env::temp_dir().join(format!("pd-profiles-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pw = crate::lock::Secret::Password(zeroize::Zeroizing::new("password1".into()));
        let (_, keys, _) = crate::lock::Vault::create(&pw, 12, Default::default()).unwrap();
        save_with(&dir, "Work", &json!({"secret": "비밀"}), None).unwrap();
        assert_eq!(rewrite_all(&dir, None, Some(&keys)), 0);
        let text = std::fs::read_to_string(file_of(&dir, "Work")).unwrap();
        assert!(crate::lock::is_sealed(&text) && !text.contains("비밀"));
        // locked: not listed, not loaded
        assert!(read_with(&file_of(&dir, "Work"), None).is_none());
        assert_eq!(read_with(&file_of(&dir, "Work"), Some(&keys)).unwrap()["graph"]["secret"], json!("비밀"));
        assert_eq!(rewrite_all(&dir, Some(&keys), None), 0);
        assert_eq!(load(&dir, "Work").unwrap(), json!({"secret": "비밀"}));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
