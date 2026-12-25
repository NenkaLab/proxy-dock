//! Desktop shortcuts to one action: turn a switch over, start or stop a card, run a routine. A shortcut starts
//! `RouteDock.exe --do <kind> <id> <name>`; that start hands it to the running RouteDock (or becomes it). The id
//! says what is meant, so it still works once the block has another name; the name is for telling the user when the
//! block is gone, or while the settings are locked and cannot be read. `--key <file>` after it (written into a
//! shortcut by hand) is a key file of the app lock: with it the action is done without asking.

use crate::i18n::tr;
use std::path::PathBuf;

pub const ARG: &str = "--do";
/// a key file that opens the lock for the action
pub const KEY_ARG: &str = "--key";
/// the settings folder of a RouteDock that has one of its own (ROUTEDOCK_HOME)
pub const HOME_ARG: &str = "--home";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Switch,
    Card,
    Routine,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Switch, Kind::Card, Kind::Routine];

    pub fn key(self) -> &'static str {
        match self {
            Kind::Switch => "switch",
            Kind::Card => "card",
            Kind::Routine => "routine",
        }
    }

    pub fn of_key(key: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.key() == key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub kind: Kind,
    pub id: String,
    pub name: String,
    /// the key file's path
    pub key: Option<String>,
}

impl Shortcut {
    /// None: no such kind, or no id
    pub fn new(kind: &str, id: &str, name: &str) -> Option<Shortcut> {
        let name: String = name.chars().filter(|c| !c.is_control()).take(80).collect();
        let id = id.to_string();
        (!id.is_empty()).then_some(Shortcut { kind: Kind::of_key(kind)?, id, name, key: None })
    }

    /// Takes the shortcut out of a start's arguments (a name may look like a file or another option).
    pub fn take(args: &mut Vec<String>) -> Option<Shortcut> {
        let at = args.iter().position(|a| a == ARG)?;
        let end = (at + 4).min(args.len());
        let a: Vec<String> = args.drain(at..end).skip(1).collect();
        let key = args.iter().position(|a| a == KEY_ARG).and_then(|at| {
            let end = (at + 2).min(args.len());
            args.drain(at..end).nth(1).filter(|k| !k.is_empty())
        });
        let s = Shortcut::new(a.first()?, a.get(1)?, a.get(2).map_or("", String::as_str))?;
        Some(Shortcut { key, ..s })
    }

    pub fn args(&self) -> Vec<String> {
        let mut args = vec![ARG.into(), self.kind.key().into(), self.id.clone(), self.name.clone()];
        args.extend(self.key.iter().flat_map(|k| [KEY_ARG.to_string(), k.clone()]));
        args
    }

    /// What it does, for the user: asked when the app is locked.
    pub fn text(&self) -> String {
        tr(match self.kind {
            Kind::Switch => "Turn the switch '{name}' on or off",
            Kind::Card => "Start or stop the card '{name}'",
            Kind::Routine => "Run the routine '{name}'",
        })
        .replace("{name}", &self.name)
    }

    /// The shortcut's own name, one a file can have.
    pub fn label(&self) -> String {
        let text = tr(match self.kind {
            Kind::Switch => "{name} on or off",
            Kind::Card => "{name} start or stop",
            Kind::Routine => "Run {name}",
        });
        let text = text.replace("{name}", self.name.trim());
        let clean = |c: char| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c };
        let text: String = text.chars().map(clean).collect();
        text.trim_matches([' ', '.']).to_string()
    }
}

/// `arg` as a program reads it back from its command line (Windows' C rules).
#[cfg_attr(not(windows), allow(dead_code))]
fn quote(arg: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                (slashes, _) = (0, out.push('"'));
            }
            c => {
                out.extend(std::iter::repeat_n('\\', slashes));
                (slashes, _) = (0, out.push(c));
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}

/// This user's desktop (it may be in OneDrive).
#[cfg(windows)]
pub fn desktop() -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath};
    unsafe {
        let mut p: *mut u16 = std::ptr::null_mut();
        let ok = SHGetKnownFolderPath(&FOLDERID_Desktop, 0, std::ptr::null_mut(), &mut p) >= 0 && !p.is_null();
        let path = ok.then(|| {
            let len = (0..).take_while(|i| *p.add(*i) != 0).count();
            PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(p, len)))
        });
        CoTaskMemFree(p as _);
        path
    }
}

/// (shortcuts are made on Windows only so far)
#[cfg(not(windows))]
pub fn desktop() -> Option<PathBuf> {
    None
}

/// Puts `s` into `dir` as a shortcut to `exe`; the same one made again replaces itself, another file of that name
/// stays. Runs COM: call it on a thread of its own.
#[cfg(windows)]
pub fn create(dir: &std::path::Path, exe: &std::path::Path, s: &Shortcut) -> Result<PathBuf, String> {
    let mut args: Vec<String> = s.args();
    if let Some(home) = std::env::var("ROUTEDOCK_HOME").ok().filter(|h| !h.is_empty()) {
        args.extend([HOME_ARG.into(), home]);
    }
    let args: Vec<String> = args.iter().map(|a| quote(a)).collect();
    let args = args.join(" ");
    let label = s.label();
    for n in 1..100 {
        let file = if n == 1 { format!("{label}.lnk") } else { format!("{label} ({n}).lnk") };
        let path = dir.join(file);
        let ours = || crate::progicon::shortcut_args(&path).is_some_and(|a| a == args);
        if !path.exists() || ours() {
            return crate::progicon::write_shortcut(&path, exe, &args, &s.text()).map(|()| path);
        }
    }
    Err(tr("There are too many shortcuts with this name"))
}

#[cfg(not(windows))]
pub fn create(_: &std::path::Path, _: &std::path::Path, _: &Shortcut) -> Result<PathBuf, String> {
    Err(tr("Shortcuts can be made on Windows only"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_of_a_starts_arguments() {
        let s = Shortcut::new("switch", "a1", "--logs").unwrap();
        let mut args = vec!["--hidden".to_string()];
        args.extend(s.args());
        args.push("x".into());
        assert_eq!(Shortcut::take(&mut args), Some(s));
        assert_eq!(args, ["--hidden", "x"]);
        assert_eq!(Shortcut::take(&mut args), None);
        for bad in [vec!["--do"], vec!["--do", "switch"], vec!["--do", "wipe", "a", "b"], vec!["--do", "card", ""]] {
            let mut bad: Vec<String> = bad.into_iter().map(String::from).collect();
            assert_eq!(Shortcut::take(&mut bad), None);
            assert!(bad.is_empty());
        }
        // with a key file, before or after it; a block may be called "--key"
        let s = Shortcut { key: Some(r"E:\my key".into()), ..Shortcut::new("card", "c", "--key").unwrap() };
        let mut args = s.args();
        args.push("--hidden".into());
        assert_eq!(Shortcut::take(&mut args), Some(s.clone()));
        assert_eq!(args, ["--hidden"]);
        let mut args: Vec<String> = ["--key", r"E:\my key", "--do", "card", "c", "--key"].map(String::from).into();
        assert_eq!(Shortcut::take(&mut args), Some(s));
        let mut args: Vec<String> = ["--do", "card", "c", "n", "--key"].map(String::from).into();
        assert_eq!(Shortcut::take(&mut args).unwrap().key, None);
        assert_eq!(Shortcut::new("card", "c", "a\nb").unwrap().name, "ab");
    }

    #[test]
    fn quoted_as_the_c_rules_say() {
        for (plain, quoted) in [
            ("a b", r#""a b""#),
            (r#"say "hi""#, r#""say \"hi\"""#),
            (r"C:\x\", r#""C:\x\\""#),
            (r#"a\"b"#, r#""a\\\"b""#),
            ("", r#""""#),
        ] {
            assert_eq!(quote(plain), quoted);
        }
    }

    #[test]
    #[cfg(windows)]
    fn a_shortcut_is_made_once_and_leaves_others_alone() {
        let dir = std::env::temp_dir().join(format!("routedock-shortcut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = std::env::current_exe().unwrap();
        let s = Shortcut::new("switch", "a1", "광고: \"막기\"").unwrap();
        let first = create(&dir, &exe, &s).unwrap();
        assert_eq!(crate::progicon::shortcut_target(&first), Some(exe.clone()));
        let args = crate::progicon::shortcut_args(&first).unwrap();
        assert!(args.starts_with(r#""--do" "switch" "a1" "광고: \"막기\"""#), "{args}");
        assert_eq!(create(&dir, &exe, &s).unwrap(), first);
        // another block of the same name gets its own
        let other = create(&dir, &exe, &Shortcut { id: "b2".into(), ..s }).unwrap();
        assert_ne!(other, first);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
