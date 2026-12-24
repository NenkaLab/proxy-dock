//! The app was called ProxyDock up to 4.1.0. At the first start under the new name its settings folder is copied;
//! the old one stays as it is, so going back is possible. (What the app lock's keys and the VMs are bound to keeps
//! the old name: `lock`, `hello`, `seckey`, `bypass`.)

use std::io;
use std::path::Path;

/// what belongs to a running copy or to an update of the old one
const LEFT: [&str; 5] = ["run", "update", "update-result.json", "ctl.json", "running.json"];

/// Copy the settings in `old` into `new` unless `new` has settings already. True: copied. `config.json` comes last,
/// so a copy that was cut short is made again at the next start.
pub fn copy_settings(old: &Path, new: &Path) -> io::Result<bool> {
    if new.join("config.json").exists() || !old.join("config.json").is_file() {
        return Ok(false);
    }
    std::fs::create_dir_all(new)?;
    for e in std::fs::read_dir(old)? {
        let e = e?;
        let name = e.file_name();
        if name != "config.json" && !LEFT.iter().any(|l| name == *l) {
            copy(&e.path(), &new.join(&name))?;
        }
    }
    let part = new.join("config.json.part");
    std::fs::copy(old.join("config.json"), &part)?;
    std::fs::rename(part, new.join("config.json"))?;
    Ok(true)
}

/// (`fs::copy` keeps the permissions: a key file stays readable by the user only)
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let kind = std::fs::symlink_metadata(from)?;
    if kind.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy(&e.path(), &to.join(e.file_name()))?;
        }
    } else if kind.is_file() {
        std::fs::copy(from, to)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_copied_once_and_the_old_ones_stay() {
        let base = std::env::temp_dir().join(format!("routedock-previous-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (old, new) = (base.join("ProxyDock"), base.join("RouteDock"));
        assert!(!copy_settings(&old, &new).unwrap(), "never used under the old name");
        std::fs::create_dir_all(old.join("profiles")).unwrap();
        std::fs::create_dir_all(old.join("run")).unwrap();
        for (f, text) in
            [("config.json", "c"), ("lock.json", "l"), ("ctl.json", "x"), ("run/a", "x"), ("profiles/p.json", "p")]
        {
            std::fs::write(old.join(f), text).unwrap();
        }
        // (a copy that was cut short: no config.json yet)
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("lock.json"), "half").unwrap();
        assert!(copy_settings(&old, &new).unwrap());
        for (f, text) in [("config.json", "c"), ("lock.json", "l"), ("profiles/p.json", "p")] {
            assert_eq!(std::fs::read_to_string(new.join(f)).unwrap(), text);
            assert_eq!(std::fs::read_to_string(old.join(f)).unwrap(), text, "the old one stays");
        }
        assert!(!new.join("ctl.json").exists() && !new.join("run").exists());
        std::fs::write(new.join("config.json"), "mine").unwrap();
        assert!(!copy_settings(&old, &new).unwrap(), "settings of its own: left alone");
        assert_eq!(std::fs::read_to_string(new.join("config.json")).unwrap(), "mine");
        let _ = std::fs::remove_dir_all(&base);
    }
}
