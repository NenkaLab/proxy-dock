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
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Value>(&t).ok())
        .filter_map(|v| v["name"].as_str().map(String::from))
        .collect();
    out.sort_by_key(|n| n.to_lowercase());
    out.dedup();
    out
}

pub fn save(dir: &Path, name: &str, graph: &Value) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = file_of(dir, name);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json!({"name": name, "graph": graph}).to_string())?;
    std::fs::rename(&tmp, &path)
}

/// a profile's graph (as saved: the caller validates it)
pub fn load(dir: &Path, name: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(file_of(dir, name)).ok()?).ok()?;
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
}
