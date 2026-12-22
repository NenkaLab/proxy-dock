//! The settings page's state, without a window: what the core sent ("settings"), what is changed and not applied
//! yet, and which settings each tab shows. The core saves the whole of its values at once (controller.rs
//! `save_settings`), so what this page does not show goes back as it came.

use proxydock_core::i18n::tr;
use serde_json::{Map, Value, json};

use crate::theme::{look, system::Fonts};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Proxy,
    Display,
    System,
    Logs,
    /// the app lock: applied at once, not with these (`lock::settings`)
    Lock,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Proxy, Tab::Display, Tab::System, Tab::Logs, Tab::Lock];

    pub fn label(self) -> String {
        match self {
            Tab::Proxy => tr("Proxy"),
            Tab::Display => tr("Display"),
            Tab::System => tr("System and startup"),
            Tab::Logs => tr("Logs"),
            Tab::Lock => tr("App lock"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Switch,
    Text,
    Number {
        min: i64,
        max: i64,
    },
    /// one of these, kept as its index
    Choice(Vec<String>),
    /// one of these fonts, kept by its name; the first is the app's own, kept as ""
    Font(Vec<String>),
    /// "" (the app's), "system" or a colour
    Colour,
    /// a switch the core does at once (this command, `on`), not with the others
    Now(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// the value's key (a `Now` row's: its command)
    pub key: &'static str,
    pub label: String,
    pub desc: String,
    pub kind: Kind,
    pub enabled: bool,
}

pub struct Section {
    pub title: String,
    pub rows: Vec<Row>,
}

#[derive(Default)]
pub struct Settings {
    core: Value,
    edits: Map<String, Value>,
    /// the PC's fonts, once they are known
    pub fonts: Fonts,
}

/// The theme colours to choose from, besides the system's: the app's own first (kept as "").
pub const COLOURS: [(&str, &str); 8] = {
    let p = proxydock_core::theme::PRESETS;
    [
        ("Blue", ""),
        ("Teal", p[1]),
        ("Green", p[2]),
        ("Purple", p[3]),
        ("Pink", p[4]),
        ("Red", p[5]),
        ("Orange", p[6]),
        ("Gray", p[7]),
    ]
};

/// A typed colour as the core keeps it.
fn colour(text: &str) -> Option<String> {
    let t = text.trim().to_lowercase();
    let t = if t.len() == 6 && t.chars().all(|c| c.is_ascii_hexdigit()) { format!("#{t}") } else { t };
    proxydock_core::colors::parse_color(&t).map(|_| t)
}

/// Texts that save as the same: the core tidies lists ("a;b" → "a, b").
fn same(a: &Value, b: &Value) -> bool {
    let tidy = |s: &str| s.replace(';', ",").chars().filter(|c| !c.is_whitespace()).collect::<String>();
    match (a.as_str(), b.as_str()) {
        (Some(a), Some(b)) => tidy(a) == tidy(b),
        _ => a == b,
    }
}

impl Settings {
    /// The core's settings, new or again. What was changed here stays, unless the core now has it or has something
    /// else there than before (this page's own save, tidied, or a change made elsewhere).
    pub fn read(&mut self, v: &Value) {
        let old = std::mem::replace(&mut self.core, v.clone());
        let new = &self.core["values"];
        self.edits.retain(|k, e| !same(e, &new[k]) && old["values"][k] == new[k]);
    }

    pub fn loaded(&self) -> bool {
        self.core["values"].is_object()
    }

    pub fn value(&self, key: &str) -> &Value {
        self.edits.get(key).unwrap_or(&self.core["values"][key])
    }

    pub fn on(&self, row: &Row) -> bool {
        match row.kind {
            Kind::Now(on) => on,
            _ => self.value(row.key) == &json!(true),
        }
    }

    /// `key` as text for its field (an unfinished number: None, the field has it).
    pub fn text(&self, key: &str) -> Option<String> {
        match self.value(key) {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    }

    pub fn set(&mut self, key: &str, value: Value) {
        if same(&value, &self.core["values"][key]) {
            self.edits.remove(key);
        } else {
            self.edits.insert(key.into(), value);
        }
    }

    /// What was typed in `row`'s field; false: it is not a number in range (it is kept from being applied).
    pub fn typed(&mut self, row: &Row, text: &str) -> bool {
        let Kind::Number { min, max } = row.kind else {
            let value = if row.kind == Kind::Colour { json!(colour(text)) } else { json!(text) };
            let ok = !value.is_null();
            self.set(row.key, value);
            return ok;
        };
        let n = text.trim().parse::<i64>().ok().filter(|n| (min..=max).contains(n));
        self.set(row.key, n.map_or(Value::Null, |n| json!(n)));
        n.is_some()
    }

    pub fn changed(&self) -> bool {
        !self.edits.is_empty()
    }

    pub fn edited(&self, key: &str) -> bool {
        self.edits.contains_key(key)
    }

    /// The first change that cannot be applied (a number that is not one), and its tab.
    pub fn invalid(&self) -> Option<(Tab, &'static str)> {
        let wrong = |r: &Row| self.edits.get(r.key).is_some_and(Value::is_null);
        Tab::ALL.into_iter().find_map(|tab| {
            let row = self.sections(tab).into_iter().flat_map(|s| s.rows).find(wrong)?;
            Some((tab, row.key))
        })
    }

    pub fn row(&self, tab: Tab, key: &str) -> Option<Row> {
        self.sections(tab).into_iter().flat_map(|s| s.rows).find(|r| r.key == key)
    }

    pub fn revert(&mut self) {
        self.edits.clear();
    }

    /// All values, with what is changed.
    pub fn values(&self) -> Value {
        let mut values = self.core["values"].as_object().cloned().unwrap_or_default();
        values.extend(self.edits.clone());
        values.into()
    }

    /// The command that saves them.
    pub fn save(&self) -> Value {
        json!({"cmd": "settings_save", "values": self.values()})
    }

    /// The fonts for `key`: the app's own (`builtin`), then `found`; the chosen one too when it is not there.
    fn font_list(&self, key: &str, builtin: String, found: &[String]) -> Kind {
        let now = self.value(key).as_str().unwrap_or("");
        let gone = (!now.is_empty() && !found.iter().any(|f| f == now)).then(|| now.to_string());
        Kind::Font([builtin].into_iter().chain(gone).chain(found.iter().cloned()).collect())
    }

    pub fn sections(&self, tab: Tab) -> Vec<Section> {
        let row = |key, label: &str, desc: &str, kind| Row {
            key,
            label: tr(label),
            desc: if desc.is_empty() { String::new() } else { tr(desc) },
            kind,
            enabled: true,
        };
        let section = |title: &str, rows| Section { title: tr(title), rows };
        let list = |k: &str| {
            self.core[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
        };
        match tab {
            Tab::Proxy => {
                let mut dns = row(
                    "dns_server",
                    "DNS server",
                    "Empty = the PC's DNS. Otherwise 1.1.1.1 (UDP), tcp://, tls:// (DoT), https://…/dns-query (DoH), quic:// or h3://. Used where ProxyDock looks names up itself (Direct, IP rules, TUN). Needs the sing-box engine",
                    Kind::Text,
                );
                dns.desc += " ";
                dns.desc +=
                    &tr("Several servers (separated by commas): all are asked at once and the first answer is used.");
                vec![
                    section(
                        "Proxy defaults (apply to items set to 'Use global' in each proxy)",
                        vec![
                            row(
                                "allowed_domains",
                                "Allowed domains",
                                "Comma separated · * = all · *.example.com = including subdomains",
                                Kind::Text,
                            ),
                            row(
                                "timeout",
                                "Idle timeout (s)",
                                "Time after which an idle TCP connection is closed",
                                Kind::Number { min: 10, max: 86400 },
                            ),
                            row(
                                "block_private",
                                "Block private network destinations",
                                "Refuses connections to loopback, private and link-local addresses",
                                Kind::Switch,
                            ),
                            row(
                                "log_connections",
                                "Log connections",
                                "When off, successful connections are not logged (errors always are)",
                                Kind::Switch,
                            ),
                            row(
                                "log_close",
                                "Log connection close details",
                                "Upload/download amount, duration and reason when a connection ends",
                                Kind::Switch,
                            ),
                        ],
                    ),
                    section(
                        "DNS",
                        vec![
                            dns,
                            row(
                                "dns_via_outbound",
                                "DNS through the outbound",
                                "The card's own lookups go through its tunnel or upstream instead of leaving this PC directly (needs a DNS server above)",
                                Kind::Switch,
                            ),
                        ],
                    ),
                    section(
                        "Watch exits",
                        vec![
                            row(
                                "watch_exits",
                                "Watch exits",
                                "Every few minutes the exits of running cards are measured; when one stops answering, or answers again, a notification and a log line say so",
                                Kind::Switch,
                            ),
                            row("watch_minutes", "Minutes between checks", "", Kind::Number { min: 1, max: 1440 }),
                        ],
                    ),
                ]
            }
            Tab::Display => vec![
                section(
                    "Language",
                    vec![
                        row("language", "Language", "", Kind::Choice(list("languages"))),
                        row(
                            "tech_terms",
                            "Technical terms",
                            "Networking words as tools and documents write them (inbound, outbound, router) instead of plain words",
                            Kind::Switch,
                        ),
                    ],
                ),
                section(
                    "Display",
                    vec![
                        row("theme", "Theme", "Follow the system or force light/dark", Kind::Choice(list("themes"))),
                        row("theme_color", "Theme colour", "", Kind::Colour),
                        row(
                            "text_size",
                            "Text size",
                            "Size of the text in menus and pages (applies right away)",
                            Kind::Choice(list("text_sizes")),
                        ),
                        row(
                            "close_exits",
                            "Quit with the X button",
                            "When off, the app keeps running in the tray after X",
                            Kind::Switch,
                        ),
                    ],
                ),
                section(
                    "Fonts",
                    vec![
                        row(
                            "ui_font",
                            "UI font",
                            "Menus, settings and the whole window",
                            self.font_list(
                                "ui_font",
                                tr("Built-in · {builtin_ui}").replace(
                                    "{builtin_ui}",
                                    look::language_font_name(&proxydock_core::i18n::current()),
                                ),
                                &self.fonts.all,
                            ),
                        ),
                        row(
                            "mono_font",
                            "Log font",
                            "Monospace font of the log view (CJK text uses the UI font)",
                            self.font_list(
                                "mono_font",
                                tr("Built-in · {builtin_mono}").replace("{builtin_mono}", look::JETBRAINS_MONO),
                                &self.fonts.mono,
                            ),
                        ),
                        row("log_font_size", "Log font size", "", Kind::Number { min: 8, max: 20 }),
                    ],
                ),
            ],
            Tab::System => {
                let st = &self.core["startup"];
                let registered = st["registered"] == json!(true);
                let mut out = Vec::new();
                if self.core["startup_supported"] == json!(true) {
                    let mut hidden = row(
                        "startup_hidden",
                        "Hide startup notification",
                        "Do not show the 'running' notification when started automatically",
                        Kind::Now(st["hidden"] == json!(true)),
                    );
                    hidden.enabled = registered;
                    out.push(section(
                        "Startup (applied immediately)",
                        vec![
                            row(
                                "startup",
                                "Start at login",
                                "Runs ProxyDock automatically when you sign in",
                                Kind::Now(registered),
                            ),
                            hidden,
                        ],
                    ));
                }
                let mut app = vec![row(
                    "check_updates",
                    "Check for updates at startup",
                    "Asks GitHub for the latest release at most once a day. Only the app version is sent (as the User-Agent).",
                    Kind::Switch,
                )];
                if self.core["windows"] == json!(true) {
                    app.insert(
                        0,
                        row(
                            "run_as_admin",
                            "Run as administrator",
                            "ProxyDock restarts itself with administrator rights (UAC prompt) when it starts, so TUN cards start without asking. Applies from the next start.",
                            Kind::Switch,
                        ),
                    );
                }
                out.push(section("General", app));
                use proxydock_core::singbox::latest;
                out.push(section(
                    "Proxy engine",
                    vec![row("singbox_latest", latest::SETTING_LABEL, latest::SETTING_HELP, Kind::Switch)],
                ));
                out
            }
            Tab::Lock => Vec::new(),
            Tab::Logs => {
                let mut file = row("log_to_file", "Save to file", "", Kind::Switch);
                file.desc = self.core["log_dir"].as_str().unwrap_or("").into();
                vec![section(
                    "Logs",
                    vec![
                        file,
                        row(
                            "log_mask",
                            "Hide addresses in saved logs",
                            "The log files keep only the first part of public IP addresses, and a short code for site names (the same site, the same code). The log page still shows them in full",
                            Kind::Switch,
                        ),
                    ],
                )]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from_core() -> Settings {
        let mut s = Settings::default();
        s.read(&json!({"values": {"allowed_domains": "*", "timeout": 300, "log_mask": false, "web_ui_port": 9091},
            "languages": ["English", "한국어"], "startup": {"registered": false}, "startup_supported": true}));
        s
    }

    fn row(s: &Settings, tab: Tab, key: &str) -> Row {
        s.row(tab, key).unwrap()
    }

    #[test]
    fn a_change_put_back_is_no_change() {
        let mut s = from_core();
        assert!(s.loaded() && !s.changed());
        s.set("log_mask", json!(true));
        assert!(s.changed() && s.invalid().is_none() && s.on(&row(&s, Tab::Logs, "log_mask")));
        s.set("log_mask", json!(false));
        assert!(!s.changed());
    }

    #[test]
    fn a_number_out_of_range_is_not_applied() {
        let mut s = from_core();
        let r = row(&s, Tab::Proxy, "timeout");
        assert!(!s.typed(&r, "5") && s.invalid() == Some((Tab::Proxy, "timeout")));
        assert!(!s.typed(&r, "") && s.text("timeout").is_none());
        assert!(s.typed(&r, " 60 ") && s.changed() && s.invalid().is_none());
        assert!(s.typed(&r, "300") && !s.changed());
    }

    #[test]
    fn a_colour_is_typed_with_or_without_its_sign() {
        let mut s = from_core();
        s.core["values"]["theme_color"] = json!("");
        let r = row(&s, Tab::Display, "theme_color");
        assert!(s.typed(&r, "A1B2C3") && s.value("theme_color") == &json!("#a1b2c3"));
        assert!(!s.typed(&r, "#a1b2") && s.invalid() == Some((Tab::Display, "theme_color")));
    }

    #[test]
    fn a_font_no_longer_there_stays_in_its_list() {
        let mut s = from_core();
        s.fonts.all = vec!["Arial".into()];
        s.core["values"]["ui_font"] = json!("Gone");
        let Kind::Font(items) = row(&s, Tab::Display, "ui_font").kind else { panic!() };
        assert_eq!(items[1..], ["Gone", "Arial"]);
        s.set("ui_font", json!("Arial"));
        assert_eq!(s.values()["ui_font"], "Arial");
    }

    #[test]
    fn everything_goes_back_with_what_changed() {
        let mut s = from_core();
        s.set("timeout", json!(60));
        let v = s.save();
        assert_eq!((&v["cmd"], &v["values"]["timeout"]), (&json!("settings_save"), &json!(60)));
        assert_eq!((&v["values"]["web_ui_port"], &v["values"]["log_mask"]), (&json!(9091), &json!(false)));
    }

    #[test]
    fn a_save_the_core_tidied_is_done_and_other_edits_stay() {
        let mut s = from_core();
        s.set("allowed_domains", json!("a.com;b.com"));
        s.set("log_mask", json!(true));
        s.read(&json!({"values": {"allowed_domains": "a.com, b.com", "timeout": 300, "log_mask": false}}));
        assert_eq!(s.text("allowed_domains").as_deref(), Some("a.com, b.com"));
        assert!(s.changed() && s.value("log_mask") == &json!(true));
        s.read(&json!({"values": {"allowed_domains": "a.com, b.com", "timeout": 300, "log_mask": true}}));
        assert!(!s.changed());
    }

    #[test]
    fn every_text_is_translated() {
        // (the pages take the Slint window's texts: a changed one would show in English)
        let mut s = from_core();
        s.core["windows"] = json!(true);
        proxydock_core::i18n::apply(&json!({"language": "ko"}));
        let korean = |t: &str| t.is_empty() || t == "DNS" || t.chars().any(|c| ('가'..='힣').contains(&c));
        let mut english = Vec::new();
        for tab in Tab::ALL {
            english.extend(Some(tab.label()).filter(|t| !korean(t)));
            for sec in s.sections(tab) {
                english.extend(Some(sec.title).filter(|t| !korean(t)));
                english.extend(sec.rows.into_iter().flat_map(|r| [r.label, r.desc]).filter(|t| !korean(t)));
            }
        }
        assert!(english.is_empty(), "{english:?}");
    }
}
