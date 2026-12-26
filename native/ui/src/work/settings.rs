//! The settings page's state, without a window: what the core sent ("settings"), what is changed and not applied
//! yet, and which settings each tab shows. The core saves the whole of its values at once (controller.rs
//! `save_settings`), so what this page does not show goes back as it came.

pub mod bypass;
pub mod find;
pub mod remote;

use routedock_core::i18n::tr;
use serde_json::{Map, Value, json};

use super::updates::Updates;
use crate::theme::{look, system::Fonts};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Proxy,
    Display,
    System,
    Remote,
    /// the VMs past a VPN: applied at once too (`bypass`)
    Bypass,
    Logs,
    /// the app lock: applied at once, not with these (`lock::settings`)
    Lock,
    /// the version, the how-to and the licences (`about`)
    About,
}

impl Tab {
    pub const ALL: [Tab; 8] =
        [Tab::Proxy, Tab::Display, Tab::System, Tab::Remote, Tab::Bypass, Tab::Logs, Tab::Lock, Tab::About];

    pub fn label(self) -> String {
        match self {
            Tab::Proxy => tr("Cards and DNS"),
            Tab::Display => tr("Display"),
            Tab::System => tr("System and startup"),
            Tab::Remote => tr("Remote access"),
            Tab::Bypass => tr("Direct line"),
            Tab::Logs => tr("Logs and backup"),
            Tab::Lock => tr("App lock"),
            Tab::About => tr("About"),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Tab::Proxy => "dns",
            Tab::Display => "palette",
            Tab::System => "power_settings_new",
            Tab::Remote => "devices",
            Tab::Bypass => "alt_route",
            Tab::Logs => "description",
            Tab::Lock => "lock",
            Tab::About => "info",
        }
    }

    /// Some of what is in it.
    pub fn holds(self) -> String {
        let some = match self {
            Tab::Proxy => [tr("Allowed domains"), tr("DNS"), tr("Watch exits")],
            Tab::Display => [tr("Language"), tr("Theme"), tr("Fonts")],
            Tab::System => [tr("Start at login"), tr("Updates"), tr("Hotkeys")],
            Tab::Remote => [tr("Web dashboard"), tr("HTTPS"), tr("Sign-in")],
            Tab::Bypass => [tr("Add a VM"), tr("Network card"), tr("Speed limit")],
            Tab::Logs => [tr("Logs"), tr("Backup"), tr("Automatic backup")],
            Tab::Lock => [tr("When to lock"), tr("Two-step code"), tr("Admin lock")],
            Tab::About => [tr("How to use"), tr("Links"), tr("Licenses")],
        };
        some.join(" · ")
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
    /// a folder; "" is the app's own (this one)
    Folder(String),
    /// a button for something done at once
    Do(Do),
    /// a global hotkey, kept at once: which ("app", "switch", "group"), its keys and what is wrong with them
    Hotkey {
        which: &'static str,
        keys: String,
        error: String,
    },
    /// what a hotkey acts on, kept at once: which, the choices and the chosen one
    Target {
        which: &'static str,
        items: Vec<String>,
        now: usize,
    },
    /// a text, with the usual values (their names, them) to pick
    Pick(Vec<(String, &'static str)>),
    /// a password: at least this long, and what the core is told to forget it (None: nothing to forget)
    Secret {
        min: usize,
        clear: Option<&'static str>,
    },
    /// a file's path
    File,
    /// an address the core made, shown with what can be done with it
    Address(remote::Address),
    /// the dashboard's key file: whether there is one
    KeyFile {
        set: bool,
    },
    /// a switch the core does at once (this command, `on`), not with the others
    Now(bool),
}

/// What a settings row's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    DeleteLogs,
    LogsNow,
    SettingsNow,
    Backup,
    Restore,
    Restart,
    /// take away the firewall rules that shut other devices out
    AllowFirewall,
    CheckUpdate,
    ShowUpdate,
    SignOutAll,
    GetCert,
    ReadCert,
}

impl Do {
    /// (the English text, for `tr`)
    pub fn button(self) -> &'static str {
        match self {
            Do::DeleteLogs => "Delete",
            Do::LogsNow | Do::SettingsNow => "Back up now",
            Do::Backup => "Save",
            Do::Restore => "Restore",
            Do::Restart => "Restart",
            Do::AllowFirewall => "Allow",
            Do::CheckUpdate => "Check now",
            Do::ShowUpdate => "Details",
            Do::SignOutAll => "Sign out",
            Do::GetCert => "Get certificate now",
            Do::ReadCert => "Read certificate",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Do::DeleteLogs => "delete",
            Do::LogsNow | Do::SettingsNow | Do::Backup => "save",
            Do::Restore => "history",
            Do::Restart | Do::CheckUpdate => "sync",
            Do::ShowUpdate => "info",
            Do::SignOutAll => "logout",
            Do::GetCert | Do::AllowFirewall => "shield",
            Do::ReadCert => "description",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// the value's key (a `Now` row's: its command)
    pub key: &'static str,
    pub label: String,
    pub desc: String,
    pub kind: Kind,
    pub enabled: bool,
    /// the core is at it: a loading indicator beside it
    pub waiting: bool,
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
    pub updates: Updates,
    /// what "Read certificate" found
    cert_read: String,
    /// a save was sent and not answered yet
    saving: bool,
}

/// The theme colours to choose from, besides the system's: the app's own first (kept as "").
pub const COLOURS: [(&str, &str); 8] = {
    let p = routedock_core::theme::PRESETS;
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
    routedock_core::colors::parse_color(&t).map(|_| t)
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
        let saved = std::mem::take(&mut self.saving);
        self.edits.retain(|k, e| {
            // (the core never tells a secret: it has it once a save went through)
            if Self::is_secret(k) { !saved } else { !same(e, &new[k]) && old["values"][k] == new[k] }
        });
        self.cert_read.clear();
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
            // (never told, and nothing typed)
            _ if Self::is_secret(key) && !self.edited(key) => Some(String::new()),
            _ => None,
        }
    }

    pub fn set(&mut self, key: &str, value: Value) {
        let as_it_was = if Self::is_secret(key) { value == json!("") } else { same(&value, &self.core["values"][key]) };
        if as_it_was {
            self.edits.remove(key);
        } else {
            self.edits.insert(key.into(), value);
        }
    }

    /// What was typed in `row`'s field; false: it is not a number in range (it is kept from being applied).
    pub fn typed(&mut self, row: &Row, text: &str) -> bool {
        let Kind::Number { min, max } = row.kind else {
            let value = match row.kind {
                Kind::Colour => json!(colour(text)),
                Kind::Secret { min, .. } if !text.is_empty() && text.chars().count() < min => Value::Null,
                _ => json!(text),
            };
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

    /// The tabs with a change that is not applied yet.
    pub fn changed_tabs(&self) -> Vec<Tab> {
        if !self.changed() {
            return Vec::new();
        }
        let changed = |tab: &Tab| self.sections(*tab).iter().flat_map(|s| &s.rows).any(|r| self.edited(r.key));
        Tab::ALL.into_iter().filter(changed).collect()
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
        let mut values = self.values();
        // (a wrong number in a row that is no longer shown: the core's stays)
        for (key, v) in values.as_object_mut().into_iter().flatten().filter(|(_, v)| v.is_null()) {
            *v = self.core["values"][key].clone();
        }
        json!({"cmd": "settings_save", "values": values})
    }

    /// The global hotkeys and what they act on.
    fn hotkeys(&self) -> Vec<Row> {
        let h = &self.core["hotkeys"];
        let errors: Vec<&str> = h["error"].as_str().unwrap_or("").lines().collect();
        let list =
            |k: &str| h[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
        let row = |key, label: &str, desc: &str, kind, enabled| Row {
            key,
            label: tr(label),
            desc: tr(desc),
            kind,
            enabled,
            waiting: false,
        };
        let hotkey = |which: &'static str| {
            let keys = h[which].as_str().unwrap_or("").to_string();
            // ("Ctrl+Alt+P: why"; one about no key of these is told at the first)
            let own = |e: &&&str| !keys.is_empty() && e.starts_with(&format!("{keys}: "));
            let of_a_key = |e: &str| {
                ["app", "switch", "group"]
                    .iter()
                    .filter_map(|w| h[*w].as_str())
                    .any(|k| e.starts_with(&format!("{k}: ")))
            };
            let any = |e: &&&str| which == "app" && !of_a_key(e);
            let error = errors.iter().find(own).or(errors.iter().find(any)).map(|e| e.to_string());
            Kind::Hotkey { which, keys, error: error.unwrap_or_default() }
        };
        let mut rows = vec![row(
            "hotkey_app",
            "Turn RouteDock on or off",
            "Click the field and press the keys, e.g. Ctrl+Alt+P. They work in any program while RouteDock runs. Backspace clears, Esc cancels",
            hotkey("app"),
            true,
        )];
        for (key, target, which, id, items, now, label, desc, none) in [
            (
                "hotkey_switch",
                "hotkey_switch_id",
                "switch",
                "switch_id",
                "switches",
                "switch_index",
                "Flip an IF switch",
                "Turns the chosen IF block's switch on or off",
                "No IF block is in switch mode",
            ),
            (
                "hotkey_group",
                "hotkey_group_id",
                "group",
                "group_id",
                "groups",
                "group_index",
                "Next member of a group",
                "The chosen hand-picked group uses its next member",
                "No group picks its member by hand",
            ),
        ] {
            let items: Vec<String> = list(items);
            let any = !items.is_empty();
            rows.push(row(key, label, if any { desc } else { none }, hotkey(which), any));
            if any {
                let now = h[now].as_u64().unwrap_or(0) as usize;
                let label = if which == "group" { "Group" } else { "IF" };
                rows.push(Row {
                    desc: String::new(),
                    ..row(target, label, "", Kind::Target { which: id, items, now }, true)
                });
            }
        }
        rows
    }

    /// The settings' backup folder now.
    pub fn backup_dir(&self) -> String {
        let own = self.value("settings_backup_dir").as_str().unwrap_or("").trim();
        if own.is_empty() { self.core["default_settings_backup_dir"].as_str().unwrap_or("") } else { own }.into()
    }

    /// Whether a backup runs, and when the last one was.
    fn last_backup(&self, key: &str) -> String {
        let last = self.core[key].as_str().filter(|t| !t.is_empty()).map_or_else(|| tr("Not yet"), String::from);
        format!("{}: {last}", tr("Last backup"))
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
            waiting: false,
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
                    "Empty = the PC's DNS. Otherwise 1.1.1.1 (UDP), tcp://, tls:// (DoT), https://…/dns-query (DoH), quic:// or h3://. Used where RouteDock looks names up itself (Direct, IP rules, TUN, VPN server and DNS server cards). Needs the sing-box engine",
                    Kind::Text,
                );
                // (on a line of its own: the first text ends without a full stop)
                dns.desc += "\n";
                dns.desc +=
                    &tr("Several servers (separated by commas): all are asked at once and the first answer is used.");
                vec![
                    section(
                        "Card defaults (apply to items set to 'Use global' in each card)",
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
                                "Time after which an idle connection (TCP or UDP) is closed",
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
                                "The card's own lookups go out through its outbound instead of leaving this PC directly (needs a DNS server above)",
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
                            "flow_fins",
                            "Flow fins",
                            "Fins beside the canvas links show traffic going up (above) and coming down (below)",
                            Kind::Switch,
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
                                    look::language_font_name(&routedock_core::i18n::current()),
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
                    let mut window = row(
                        "startup_window",
                        "Open the window at login",
                        "Off: only the tray icon when started automatically",
                        Kind::Now(st["window"] == json!(true)),
                    );
                    window.enabled = registered;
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
                                "Runs RouteDock automatically when you sign in",
                                Kind::Now(registered),
                            ),
                            window,
                            hidden,
                        ],
                    ));
                }
                let mut found = row(
                    "update",
                    "Check for updates",
                    "",
                    Kind::Do(if self.updates.has_release() { Do::ShowUpdate } else { Do::CheckUpdate }),
                );
                found.desc = self.updates.status();
                found.enabled = !self.updates.busy();
                found.waiting = self.updates.busy();
                let updates = vec![
                    row(
                        "check_updates",
                        "Check for updates automatically",
                        "Asks GitHub for the latest release once a day, and at the start while an update is waiting. Only the app version is sent (as the User-Agent).",
                        Kind::Switch,
                    ),
                    found,
                ];
                let mut app = Vec::new();
                if self.core["windows"] == json!(true) {
                    app.insert(
                        0,
                        row(
                            "run_as_admin",
                            "Run as administrator",
                            "RouteDock restarts itself with administrator rights (UAC prompt) when it starts, so TUN cards start without asking. Applies from the next start.",
                            Kind::Switch,
                        ),
                    );
                }
                app.push(row(
                    "restart",
                    "Restart RouteDock",
                    "Starts the whole app again. Running cards keep running (TUN, Hysteria and direct line VM cards restart briefly).",
                    Kind::Do(Do::Restart),
                ));
                out.push(section("General", app));
                out.push(section("Updates", updates));
                out.push(section("Hotkeys", self.hotkeys()));
                if self.core["windows"] == json!(true) {
                    // (none: it is being looked up or changed)
                    let on = self.core["firewall"].as_bool();
                    let mut block = row(
                        "firewall",
                        "Block external access",
                        "Blocks connections from other devices to RouteDock (all cards, needs administrator rights). Turn off to let other devices use a card (a VPN, proxy or DNS server)",
                        Kind::Now(on == Some(true)),
                    );
                    block.enabled = on.is_some();
                    if on.is_none() {
                        block.desc = tr("Checking…");
                        block.waiting = true;
                    }
                    let mut rows = vec![block];
                    let shut = &self.core["firewall_shut"];
                    if let Some(names) = shut["names"].as_str() {
                        let mut allow = row(
                            "firewall_allow",
                            "Windows Firewall blocks other devices",
                            "",
                            Kind::Do(Do::AllowFirewall),
                        );
                        allow.desc = tr(
                            "They cannot connect to: {names}. Windows adds such a rule when its permission prompt is closed or refused. Allow removes it (needs administrator rights).",
                        )
                        .replace("{names}", names);
                        allow.waiting = shut["busy"] == json!(true);
                        allow.enabled = !allow.waiting;
                        rows.insert(0, allow);
                    }
                    out.push(section("Windows Firewall", rows));
                }
                use routedock_core::singbox::latest;
                out.push(section(
                    "Engine",
                    vec![row("singbox_latest", latest::SETTING_LABEL, latest::SETTING_HELP, Kind::Switch)],
                ));
                out
            }
            Tab::Remote => self.remote(),
            Tab::Bypass | Tab::Lock | Tab::About => Vec::new(),
            Tab::Logs => {
                let text = |k: &str| self.core[k].as_str().unwrap_or("").to_string();
                let on = |k: &str| self.value(k) == &json!(true);
                let units = || ["Days", "Months", "Years"].map(tr).to_vec();
                // how long backups are kept, the same for both kinds
                let kept = |keep, unit, prune| {
                    [
                        row(keep, "Keep backups for", "", Kind::Number { min: 1, max: 999 }),
                        row(unit, "Keep backups for", "Counted by the calendar from today", Kind::Choice(units())),
                        row(
                            prune,
                            "Delete older backups automatically",
                            "Backups older than the period above are deleted when the next backup runs",
                            Kind::Switch,
                        ),
                    ]
                };
                let now = |key, last: &str, what| {
                    let mut r = row(key, "Back up now", "", Kind::Do(what));
                    r.desc = self.last_backup(last);
                    r.enabled = self.core["backup_busy"] != json!(true);
                    r
                };
                let mut saved = row("saved_logs", "Saved logs", "", Kind::Do(Do::DeleteLogs));
                saved.desc = self.core["log_files"]["text"].as_str().unwrap_or("").into();
                saved.enabled = self.core["log_files"]["count"].as_u64().unwrap_or(0) > 0;
                let logs = vec![
                    row("log_to_file", "Save to file", "", Kind::Switch),
                    row("log_dir", "Log folder", "", Kind::Folder(text("default_log_dir"))),
                    row(
                        "log_mask",
                        "Hide addresses in saved logs",
                        "The log files keep only the first part of public IP addresses, and a short code for site names (the same site, the same code). The log page still shows them in full",
                        Kind::Switch,
                    ),
                    saved,
                ];
                let mut daily = vec![row(
                    "log_backup",
                    "Back up the logs every day",
                    "Each day's logs are packed into one file (logs-YYYY-MM-DD.tar.xz, strongest compression). Days missed while RouteDock was closed are packed the next time it runs.",
                    Kind::Switch,
                )];
                if on("log_backup") {
                    daily.push(row(
                        "log_backup_dir",
                        "Backup folder",
                        "",
                        Kind::Folder(text("default_log_backup_dir")),
                    ));
                    daily.extend(kept("log_backup_keep", "log_backup_unit", "log_backup_prune"));
                }
                daily.push(now("log_backup_now", "log_backup_last", Do::LogsNow));
                let mut auto = vec![row(
                    "settings_backup",
                    "Back up the settings automatically",
                    "Every block, card and setting in RouteDock-settings-YYYY-MM-DD.json; skipped when nothing changed since the last one",
                    Kind::Switch,
                )];
                if on("settings_backup") {
                    auto.push(row(
                        "settings_backup_every",
                        "How often",
                        "Checked every hour while RouteDock runs",
                        Kind::Choice(["Every day", "Every week", "Every month"].map(tr).to_vec()),
                    ));
                    auto.extend(kept("settings_backup_keep", "settings_backup_unit", "settings_backup_prune"));
                }
                // (these two are for "Back up now" too)
                auto.push(row(
                    "settings_backup_dir",
                    "Backup folder",
                    "",
                    Kind::Folder(text("default_settings_backup_dir")),
                ));
                auto.push(row(
                    "settings_backup_plain",
                    "Restorable on other PCs",
                    "Off: passwords and keys stay locked to this PC and user account. On: they are saved as plain text, so anyone who gets the file can read them.",
                    Kind::Switch,
                ));
                auto.push(now("settings_backup_now", "settings_backup_last", Do::SettingsNow));
                let whole = vec![
                    row(
                        "backup",
                        "Back up the settings",
                        "Every block, card and setting, and your profiles, snippets and prefabs, in one .rdconf file, encrypted with a password you choose, to keep or to open on another PC",
                        Kind::Do(Do::Backup),
                    ),
                    row(
                        "restore",
                        "Restore from a backup",
                        "Shows what is in a backup (.rdconf or .json), then replaces yours with it or adds it to yours. Files of a single profile, snippet or prefab open here too",
                        Kind::Do(Do::Restore),
                    ),
                ];
                vec![
                    section("Logs", logs),
                    section("Backup", whole),
                    section("Back up the logs every day", daily),
                    section("Automatic backup", auto),
                ]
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
    fn a_wrong_number_put_out_of_sight_is_not_saved() {
        let mut s = from_core();
        s.core["values"]["log_backup"] = json!(true);
        s.core["values"]["log_backup_keep"] = json!(3);
        let r = row(&s, Tab::Logs, "log_backup_keep");
        assert!(!s.typed(&r, "0") && s.invalid().is_some());
        s.set("log_backup", json!(false));
        assert!(s.invalid().is_none() && s.row(Tab::Logs, "log_backup_keep").is_none());
        assert_eq!(s.save()["values"]["log_backup_keep"], 3);
    }

    #[test]
    fn a_hotkey_says_what_is_wrong_with_it() {
        let mut s = from_core();
        s.core["hotkeys"] = json!({"app": "Ctrl+Alt+P", "switch": "F9", "group": "", "switches": ["IF 1"],
            "groups": [], "switch_index": 0, "error": "F9: used"});
        let error = |s: &Settings, key| match row(s, Tab::System, key).kind {
            Kind::Hotkey { error, .. } => error,
            k => panic!("{k:?}"),
        };
        assert_eq!((error(&s, "hotkey_app"), error(&s, "hotkey_switch")), (String::new(), "F9: used".into()));
        assert!(s.row(Tab::System, "hotkey_switch_id").is_some() && s.row(Tab::System, "hotkey_group_id").is_none());
        assert!(!row(&s, Tab::System, "hotkey_group").enabled);
        s.core["hotkeys"]["error"] = json!("Not here: x");
        assert_eq!(error(&s, "hotkey_app"), "Not here: x");
    }

    #[test]
    fn the_firewall_waits_until_it_is_known() {
        let mut s = from_core();
        s.core["windows"] = json!(true);
        assert!(!row(&s, Tab::System, "firewall").enabled);
        s.core["firewall"] = json!(true);
        let r = row(&s, Tab::System, "firewall");
        assert!(r.enabled && s.on(&r));
        // a rule of Windows' own: said first, with the way out
        assert!(s.row(Tab::System, "firewall_allow").is_none());
        s.core["firewall_shut"] = json!({"names": "Phone VPN", "busy": false});
        let r = row(&s, Tab::System, "firewall_allow");
        assert!(r.enabled && r.desc.contains("Phone VPN") && r.kind == Kind::Do(Do::AllowFirewall));
        s.core["firewall_shut"]["busy"] = json!(true);
        assert!(!row(&s, Tab::System, "firewall_allow").enabled);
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
        // (a changed text without a translation would show in English)
        let mut s = from_core();
        s.core["windows"] = json!(true);
        s.core["hotkeys"] = json!({"groups": ["g"]});
        for k in ["log_backup", "settings_backup"] {
            s.core["values"][k] = json!(true);
        }
        routedock_core::i18n::apply(&json!({"language": "ko"}));
        let korean = |t: &str| t.is_empty() || t == "DNS" || t.chars().any(|c| ('가'..='힣').contains(&c));
        let mut english = Vec::new();
        for tab in Tab::ALL {
            english.extend(Some(tab.label()).filter(|t| !korean(t)));
            for sec in s.sections(tab) {
                english.extend(Some(sec.title).filter(|t| !korean(t)));
                let buttons = sec.rows.iter().filter_map(|r| match r.kind {
                    Kind::Do(d) => Some(tr(d.button())),
                    _ => None,
                });
                english.extend(buttons.filter(|t| !korean(t)));
                english.extend(sec.rows.into_iter().flat_map(|r| [r.label, r.desc]).filter(|t| !korean(t)));
            }
        }
        assert!(english.is_empty(), "{english:?}");
    }
}
