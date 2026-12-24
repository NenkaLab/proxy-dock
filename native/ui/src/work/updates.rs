//! A newer release of RouteDock, as the core tells it ("update", "update_progress", "update_ready"): what there is,
//! and which question about it is open. The core looks, downloads, checks and installs.

use routedock_core::i18n::tr;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// what is new, with a button to get it
    Release,
    /// bytes so far, of how many (0: not known)
    Getting(f64, f64),
    /// got and checked: this file is ready to install
    Ready(String),
    /// an update that did not go through: what went wrong, and the button for the way out of it, if there is one
    Failed(String, Option<String>),
}

#[derive(Default)]
pub struct Updates {
    news: Value,
    pub stage: Option<Stage>,
    /// the installer was asked for before its release was known: its download shows when it starts
    pub awaited: bool,
}

fn mb(bytes: f64) -> String {
    format!("{:.1} MB", bytes / (1024.0 * 1024.0))
}

/// Release notes without Markdown's signs: (a heading, the line).
fn plain(notes: &str) -> Vec<(bool, String)> {
    notes
        .lines()
        .map(|line| {
            let l = line.trim();
            let heading = l.starts_with('#');
            let l = l.trim_start_matches('#').trim();
            let l = match l.strip_prefix("- ").or(l.strip_prefix("* ")) {
                Some(item) => format!("• {item}"),
                None => l.to_string(),
            };
            // (a link: its words)
            let mut out = String::new();
            let mut rest = l.as_str();
            while let Some((before, words, after)) = rest.split_once("](").and_then(|(a, b)| {
                let (before, words) = a.rsplit_once('[')?;
                Some((before, words, b.split_once(')')?.1))
            }) {
                out.push_str(before);
                out.push_str(words);
                rest = after;
            }
            out.push_str(rest);
            (heading, out.replace("**", "").replace('`', ""))
        })
        .filter(|(_, l)| !l.is_empty())
        .collect()
}

impl Updates {
    /// The core's news; whether a question opened or closed.
    pub fn event(&mut self, v: &Value) {
        match v["ev"].as_str().unwrap_or("") {
            "update_dialog" if self.has_release() => self.stage = Some(Stage::Release),
            "update_progress" => {
                if std::mem::take(&mut self.awaited) || matches!(self.stage, Some(Stage::Getting(..))) {
                    let n = |k: &str| v[k].as_f64().unwrap_or(0.0);
                    self.stage = Some(Stage::Getting(n("done"), n("total")));
                }
            }
            "update_ready" => {
                let path = v["path"].as_str().unwrap_or("");
                self.awaited = false;
                // (none: cancelled, or it failed)
                self.stage = (!path.is_empty()).then(|| Stage::Ready(path.into()));
            }
            _ => {}
        }
    }

    /// "update": what there is now.
    pub fn read(&mut self, v: &Value) {
        self.news = v.clone();
        let failed = v["failure"].is_object();
        match &self.stage {
            None if failed => {
                let (text, way) = self.failure();
                self.stage = Some(Stage::Failed(text, way));
            }
            Some(Stage::Failed(..)) if !failed => self.stage = None,
            Some(Stage::Release) if !self.has_release() => self.stage = None,
            _ => {}
        }
    }

    pub fn has_release(&self) -> bool {
        self.news["release"].is_object()
    }

    pub fn busy(&self) -> bool {
        self.news["busy"] == json!(true)
    }

    /// The row's text: what the last look found, else the version there is.
    pub fn status(&self) -> String {
        match self.news["status"].as_str().filter(|s| !s.is_empty()) {
            Some(s) => s.into(),
            None => self.installed(),
        }
    }

    pub fn installed(&self) -> String {
        tr("Installed version: {version}").replace("{version}", self.news["current"].as_str().unwrap_or("—"))
    }

    pub fn title(&self) -> String {
        tr("{APP_NAME} {version} is available")
            .replace("{APP_NAME}", "RouteDock")
            .replace("{version}", self.news["release"]["version"].as_str().unwrap_or(""))
    }

    pub fn notes(&self) -> Vec<(bool, String)> {
        let notes = plain(self.news["release"]["notes"].as_str().unwrap_or(""));
        if notes.is_empty() { vec![(false, tr("No release notes."))] } else { notes }
    }

    /// What getting it does: the page to open where this copy cannot update itself; and the button's text.
    pub fn get(&self) -> (Option<String>, String) {
        let r = &self.news["release"];
        if r["asset"].is_string() {
            let size = r["size"].as_f64().filter(|s| *s > 0.0).map(|s| format!(" ({})", mb(s)));
            return (None, tr("Download and install") + &size.unwrap_or_default());
        }
        let url = r["url"].as_str().filter(|u| u.starts_with("https://"));
        (Some(url.unwrap_or(routedock_core::update::RELEASES_URL).into()), tr("Open the release page"))
    }

    pub fn file(&self) -> String {
        self.news["release"]["asset"].as_str().unwrap_or("").into()
    }

    /// How much of it is here (None: not known), and that as text.
    pub fn progress(done: f64, total: f64) -> (Option<f32>, String) {
        match (done > 0.0, total > 0.0) {
            (false, _) => (None, tr("Starting…")),
            (true, true) => (Some((done / total) as f32), format!("{} / {}", mb(done), mb(total))),
            (true, false) => (None, mb(done)),
        }
    }

    /// What installing `path` does to what runs.
    pub fn install_text(path: &str) -> String {
        tr(if cfg!(target_os = "macos") {
            "The disk image opens. Quit RouteDock, then drag RouteDock into Applications to replace the old version."
        } else if cfg!(target_os = "linux") {
            "The AppImage file is replaced with the new version and RouteDock restarts. Running proxies stop until then."
        } else if path.ends_with(".zip") {
            "RouteDock restarts with the new version. Running proxies keep running."
        } else {
            "RouteDock closes, the installer updates it and then starts it again. Running proxies stop until then."
        })
    }

    fn failure(&self) -> (String, Option<String>) {
        let f = &self.news["failure"];
        let way = match f["action"].as_str() {
            Some("setup") => Some(tr("Install the usual way")),
            Some("restart") => Some(tr("Restart now")),
            _ => None,
        };
        (f["message"].as_str().unwrap_or("").into(), way)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found() -> Updates {
        let mut u = Updates::default();
        u.read(&json!({"status": "x", "current": "4.0.0", "release": {"version": "4.1.0", "asset": "a.zip",
            "size": 1048576, "notes": "## New\n- **Fast** [docs](https://x.y)\n\nmore"}}));
        u
    }

    #[test]
    fn from_the_release_to_the_file() {
        let mut u = found();
        assert!(u.stage.is_none(), "found by itself: only the row says so");
        u.event(&json!({"ev": "update_dialog"}));
        assert_eq!(u.stage, Some(Stage::Release));
        // (a progress left from a cancelled one opens nothing)
        u.event(&json!({"ev": "update_progress", "done": 1, "total": 2}));
        assert_eq!(u.stage, Some(Stage::Release));
        u.stage = Some(Stage::Getting(0.0, 0.0));
        u.event(&json!({"ev": "update_progress", "done": 1, "total": 2}));
        assert_eq!(u.stage, Some(Stage::Getting(1.0, 2.0)));
        u.event(&json!({"ev": "update_ready", "path": "C:/t/a.zip"}));
        assert_eq!(u.stage, Some(Stage::Ready("C:/t/a.zip".into())));
        u.event(&json!({"ev": "update_ready", "path": ""}));
        assert!(u.stage.is_none());
    }

    #[test]
    fn a_failure_opens_until_the_core_forgets_it() {
        let mut u = Updates::default();
        u.read(&json!({"failure": {"message": "no", "action": "setup"}}));
        assert!(matches!(&u.stage, Some(Stage::Failed(text, Some(_))) if text == "no"));
        u.read(&json!({"failure": null}));
        assert!(u.stage.is_none());
        // (its installer, looked up first: shown once it comes)
        u.awaited = true;
        u.event(&json!({"ev": "update_progress", "done": 1, "total": 2}));
        assert_eq!(u.stage, Some(Stage::Getting(1.0, 2.0)));
    }

    #[test]
    fn notes_lose_their_markdown() {
        let notes = found().notes();
        assert_eq!(notes, [(true, "New".into()), (false, "• Fast docs".into()), (false, "more".into())]);
        assert!(found().get().0.is_none());
        let mut u = Updates::default();
        u.read(&json!({"release": {"version": "1", "url": "file:///c:/x"}}));
        assert_eq!(u.get().0.as_deref(), Some(routedock_core::update::RELEASES_URL));
    }
}
