//! Profiles (workspaces): whole canvases kept under a name in `profiles/` beside the settings, one file each
//! ({"name", "graph"}), so a board for home and one for work can be switched in one step.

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

/// a profile file's contents (opened with the app lock's data key when it is encrypted)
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
    let path = file_of(dir, name);
    let tmp = path.with_extension("json.tmp");
    let text = json!({"name": name, "graph": graph}).to_string();
    // (the app lock: encrypted with the data key)
    let text = match keys {
        Some(keys) => crate::lock::seal_text(keys, LOCK_WHAT, &text),
        None => text,
    };
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)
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
    let v = read(&file_of(dir, name))?;
    (v["name"] == json!(name)).then(|| v["graph"].clone())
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
