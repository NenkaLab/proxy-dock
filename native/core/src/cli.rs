//! How each of RouteDock's programs is used from a command line: one list for `--help`, for what `routedock-ctl` says
//! of a command it does not know, and for Settings > About > Command line. The texts are English keys, translated
//! where they are shown.

use crate::i18n::tr;
use std::path::Path;

/// What is written on a command line, and what it does.
pub type Row = (&'static str, &'static str);

pub struct Part {
    pub title: &'static str,
    pub rows: &'static [Row],
}

pub struct Program {
    /// the file, without an extension
    pub file: &'static str,
    pub about: &'static str,
    pub parts: &'static [Part],
    /// arguments worth trying
    pub examples: &'static [&'static str],
}

pub const HELP: Row = ("--help", "Show this and end");
const HOME: Row = ("ROUTEDOCK_HOME=<folder>", "The settings folder to use instead of the usual one");

pub const APP: Program = Program {
    file: if cfg!(windows) { "RouteDock" } else { "routedock" },
    about: "Starts RouteDock: the tray icon, the cards and the window. When it runs already, its window is shown.",
    parts: &[
        Part {
            title: "Options",
            rows: &[
                ("--background", "Start in the tray, without the window"),
                ("--foreground", "Start with the window (also when --background or --hidden is given)"),
                ("--hidden", "Like --background, and without the notice that says what runs"),
                ("--logs", "Open the window on the log page"),
                ("<file>", "Open a RouteDock file: .rdconf, .rdprofile, .rdsnippet or .rdprefab"),
                ("--home <folder>", "The settings folder to use instead of the usual one"),
                ("--version", "Show the version and end"),
                HELP,
            ],
        },
        Part {
            title: "One action (what a desktop shortcut runs)",
            rows: &[
                ("--do switch <id> [<name>]", "Turn a switch over"),
                ("--do card <id> [<name>]", "Start a card, or stop it when it runs"),
                ("--do routine <id> [<name>]", "Run a routine"),
                ("--key <key file>", "After --do: a key file of the app lock, so the action is done without asking"),
            ],
        },
        Part { title: "Environment", rows: &[HOME] },
        Part {
            title: "Used by RouteDock itself",
            rows: &[
                ("--restart", "Wait for the copy that is ending, then start"),
                ("--adopt <file>", "Take over the running cards of the copy that is ending"),
                ("--elevated", "This is the copy with administrator rights"),
                ("--tun-helper ...", "The TUN helper with administrator rights"),
                ("--bypass-helper ...", "The direct line helper with administrator rights"),
                ("--pc-guard ...", "Puts the system proxy back if RouteDock ends without doing it"),
            ],
        },
    ],
    examples: &["--background", "--logs"],
};

pub const CTL: Program = Program {
    file: "routedock-ctl",
    about: "Controls the RouteDock that is running, from a terminal or a script. Names are matched in any case; put a name with spaces in quotes.",
    parts: &[
        Part {
            title: "Commands",
            rows: &[
                ("status", "The cards, switches and hand-picked groups"),
                ("start <card|all>", "Start a card, or every card"),
                ("stop <card|all>", "Stop a card, or every card"),
                ("restart <card|all>", "Restart a card, or every card"),
                ("switch <name> on|off|toggle", "Turn a switch on, off or over"),
                ("group <name> <member>", "The member a hand-picked group uses"),
                ("on|off", "RouteDock's own switch"),
                ("profile", "The saved profiles"),
                ("profile <name>", "Change to a profile"),
                ("profile-save <name>", "Save the canvas as a profile"),
                ("test <card>", "Test the connection of a running card"),
                ("speed <card|exit>", "Test the speed of a running card or an exit block"),
                ("exit-ip <exit>", "The address and DNS servers that sites see through an exit block"),
                ("close-connections", "Close the connections of every card"),
                ("routine <name> on|off", "Turn a routine on or off"),
                ("routine <name> run", "Run a routine"),
                ("set watch-exits on|off", "Watch the exits"),
                ("set sub-serve on|off", "The subscription for other devices"),
                ("card <card> name <new name>", "Rename a card"),
                ("card <card> port <port>", "Change the port a card listens on"),
                ("card <card> autostart on|off", "Whether a card starts with RouteDock"),
                ("import <file>", "Add a Clash or sing-box config as blocks"),
                HELP,
            ],
        },
        Part {
            title: "Exit codes",
            rows: &[
                ("0", "Done"),
                ("1", "Not done (the reason is shown)"),
                ("2", "The file to import could not be read"),
                ("3", "RouteDock is not running"),
            ],
        },
        Part { title: "Environment", rows: &[HOME] },
    ],
    examples: &["status", "start all", "switch \"Work\" toggle"],
};

pub const WINDOW: Program = Program {
    file: "routedock-ui",
    about: "The window. RouteDock starts it; to open the window, start RouteDock instead.",
    parts: &[Part { title: "Options", rows: &[HELP] }],
    examples: &[],
};

pub const UPDATER: Program = Program {
    file: "routedock-update",
    about: "Updates RouteDock without stopping the cards (Windows). RouteDock runs it by itself; there is no need to start it.",
    parts: &[
        Part { title: "Options", rows: &[HELP] },
        Part {
            title: "Used by RouteDock itself",
            rows: &[
                (
                    "--swap --staging <dir> --app <dir> --record <file> --version <x.y.z> [--window] [--lang <code>] [--running <n>]",
                    "Put the files of the new version in place",
                ),
                ("--rollback --app <dir> --record <file>", "Put the files of the old version back"),
                (
                    "--restart-app --protocol <n> --app <dir> --config <file> --record <file> --pid <pid> [--package <file>] [--admin] [--lang <code>] [--running <n>] -- <arguments>",
                    "Start the new version with the running cards, or the old one again if that fails",
                ),
            ],
        },
    ],
    examples: &[],
};

/// The programs that come with RouteDock here.
pub fn programs() -> Vec<&'static Program> {
    let mut all = vec![&APP, &CTL, &WINDOW];
    if cfg!(windows) {
        all.push(&UPDATER);
    }
    all
}

/// how wide a command may be to have its text beside it
const WIDE: usize = 30;

impl Program {
    /// What `--help` prints.
    pub fn help(&self) -> String {
        let mut out = format!("{}\n\n{}\n", self.file, tr(self.about));
        for p in self.parts {
            out += &format!("\n{}:\n", tr(p.title));
            for (what, does) in p.rows {
                if what.len() > WIDE {
                    out += &format!("  {what}\n  {:WIDE$}  {}\n", "", tr(does));
                } else {
                    out += &format!("  {what:WIDE$}  {}\n", tr(does));
                }
            }
        }
        if !self.examples.is_empty() {
            out += &format!("\n{}:\n", tr("Examples"));
            out.extend(self.examples.iter().map(|e| format!("  {} {e}\n", self.file)));
        }
        out.trim_end().to_string()
    }

    /// The examples as they can be pasted into a terminal (PowerShell on Windows), the program being in `dir`.
    pub fn commands(&self, dir: &Path) -> Vec<String> {
        let exe = dir.join(format!("{}{}", self.file, std::env::consts::EXE_SUFFIX)).display().to_string();
        let exe = if cfg!(windows) {
            format!("& '{}'", exe.replace('\'', "''"))
        } else {
            format!("'{}'", exe.replace('\'', r"'\''"))
        };
        self.examples.iter().map(|e| format!("{exe} {e}")).collect()
    }
}

/// Whether an argument asks for the help.
pub fn is_help(arg: &str) -> bool {
    matches!(arg, "--help" | "-h" | "/?")
}

/// The texts in the language of the settings (of the lock file, while they are locked).
pub fn use_language() {
    let config = crate::paths::config_path();
    let locked = config.parent().and_then(|dir| crate::lock::Vault::load(dir).ok()).map(|v| v.ui);
    let from =
        locked.or_else(|| config.exists().then(|| crate::config::load_from(&config).ok().map(|l| l.global)).flatten());
    if let Some(from) = from {
        crate::i18n::apply(&serde_json::Value::Object(from));
    }
}

/// Prints `program`'s help. A program without a console of its own writes to the one it was started from; started
/// from none (a shortcut, the Run box), it shows a box.
pub fn show_help(program: &Program) {
    use_language();
    show(&program.help());
}

/// Prints `text` for a program that has no console of its own: see [`show_help`].
pub fn show(text: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Console::{
            ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_SETFOREGROUND, MessageBoxW};
        unsafe {
            let out = GetStdHandle(STD_OUTPUT_HANDLE);
            let nowhere = out.is_null() || out == INVALID_HANDLE_VALUE;
            if nowhere && AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
                let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
                MessageBoxW(std::ptr::null_mut(), w(text).as_ptr(), w("RouteDock").as_ptr(), MB_SETFOREGROUND);
                return;
            }
            // (the shell did not wait: its prompt is on this line already)
            if nowhere {
                println!();
            }
        }
    }
    use std::io::Write;
    // (a reader that has left, as `| head`, is no error)
    let _ = writeln!(std::io::stdout(), "{text}");
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [&Program; 4] = [&APP, &CTL, &WINDOW, &UPDATER];

    #[test]
    fn every_text_is_translated() {
        let mut keys = vec!["Examples", "Command line", "How each RouteDock program is used"];
        for p in ALL {
            keys.push(p.about);
            for part in p.parts {
                keys.push(part.title);
                keys.extend(part.rows.iter().map(|r| r.1));
            }
        }
        for lang in ["ko", "ja", "zh_CN", "zh_TW", "de", "fr", "es"] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../locales/{lang}.json"));
            let t: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            let missing: Vec<_> = keys.iter().filter(|k| !t[**k].is_string()).collect();
            assert!(missing.is_empty(), "{lang}: {missing:?}");
        }
    }

    #[test]
    fn the_help_names_everything() {
        for p in ALL {
            let text = p.help();
            assert!(text.starts_with(p.file) && p.parts.iter().any(|x| x.rows.contains(&HELP)));
            for (what, _) in p.parts.iter().flat_map(|x| x.rows) {
                assert!(text.contains(what), "{what}");
            }
        }
        assert!(APP.help().contains(crate::shortcut::KEY_ARG) && APP.help().contains(crate::pcguard::ARG));
        assert!(is_help("-h") && !is_help("help me"));
    }

    #[test]
    fn examples_can_be_pasted() {
        let all = CTL.commands(Path::new("/it's here"));
        assert_eq!(all.len(), CTL.examples.len());
        let quoted = if cfg!(windows) { "it''s here" } else { r"it'\''s here" };
        assert!(all[0].contains(quoted) && all[0].ends_with("' status"), "{}", all[0]);
    }
}
