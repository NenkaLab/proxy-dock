//! Finding a setting: by words in its name, in what it does or in where it is (as routedock-ui.rs `find_settings`).

use routedock_core::i18n::tr;
use serde_json::{Value, json};

use super::{Settings, Tab, bypass};

/// One that can be found.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// what its row is marked by (`Row::key`, or a name its tab gave it)
    pub key: String,
    pub label: String,
    pub desc: String,
    pub tab: Tab,
    /// the group it is in ("": told by the tab alone)
    pub section: String,
}

/// the most results shown
const MOST: usize = 40;

impl Hit {
    pub fn new(key: &str, label: String, desc: String, tab: Tab, section: String) -> Self {
        Self { key: key.into(), label, desc, tab, section }
    }

    /// Where it is: its tab, and its group.
    pub fn place(&self) -> String {
        let tab = self.tab.label();
        if self.section.is_empty() || self.section == tab { tab } else { format!("{tab} · {}", self.section) }
    }
}

/// Those with every word of `typed`: in the name first, then elsewhere, each in the order they are on the page.
pub fn find(typed: &str, all: &[Hit]) -> Vec<Hit> {
    let words: Vec<String> = typed.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let has_all = |text: String| {
        let text = text.to_lowercase();
        words.iter().all(|w| text.contains(w.as_str()))
    };
    let (mut named, rest): (Vec<&Hit>, Vec<&Hit>) = all.iter().partition(|h| has_all(h.label.clone()));
    named.extend(rest.into_iter().filter(|h| has_all(format!("{}\n{}\n{}", h.label, h.desc, h.place()))));
    named.into_iter().take(MOST).cloned().collect()
}

impl Settings {
    /// Everything on the page's own tabs, also what shows only while another setting is on. The app lock's is its
    /// own (`lock::settings`).
    pub fn all(&self) -> Vec<Hit> {
        let with = |change: &dyn Fn(&mut serde_json::Map<String, Value>)| {
            let mut core = self.core.clone();
            core["values"] = self.values();
            if let Some(values) = core["values"].as_object_mut() {
                values.values_mut().filter(|v| v.is_boolean()).for_each(|v| *v = json!(true));
                change(values);
            }
            Settings { core, ..Default::default() }
        };
        // (HTTPS has other rows for each way to get a certificate)
        let ways = [(1, true), (2, false), (3, true)].map(|(tls, port_auto)| {
            with(&|v| {
                v.insert("web_ui_tls".into(), json!(tls));
                v.insert("web_ui_port_auto".into(), json!(port_auto));
                v.insert("web_ui_acme_challenge".into(), json!(1));
            })
        });
        let mut out: Vec<Hit> = Vec::new();
        for tab in Tab::ALL {
            for of in std::iter::once(self).chain(&ways) {
                for section in of.sections(tab) {
                    for row in section.rows {
                        // (two boxes of one setting: the first)
                        let same = |h: &Hit| {
                            h.tab == tab && (h.key == row.key || (h.label == row.label && h.section == section.title))
                        };
                        if !out.iter().any(same) {
                            out.push(Hit::new(row.key, row.label, row.desc, tab, section.title.clone()));
                        }
                    }
                }
            }
            if tab == Tab::Bypass {
                let windows = self.core["windows"] == true;
                out.extend(bypass::ROWS.iter().filter(|r| windows || !r.windows).map(|r| {
                    let (label, desc) = r.texts();
                    Hit::new(r.key, label, desc, tab, String::new())
                }));
            }
        }
        out
    }

    /// The row to go to for `hit`: itself, or, while it is not shown, the first of its group (what shows it), or of
    /// its tab.
    pub fn shown_for(&self, hit: &Hit) -> String {
        let sections = self.sections(hit.tab);
        if sections.is_empty() || sections.iter().flat_map(|s| &s.rows).any(|r| r.key == hit.key) {
            return hit.key.clone();
        }
        let group = sections.iter().find(|s| s.title == hit.section).unwrap_or(&sections[0]);
        group.rows.first().map_or_else(|| hit.key.clone(), |r| r.key.to_string())
    }
}

/// What a reader hears of the results while typing.
pub fn told(found: usize) -> String {
    match found {
        0 => tr("No setting matches"),
        n => tr("{n} results, Down arrow to choose").replace("{n}", &n.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(label: &str, desc: &str, tab: Tab) -> Hit {
        Hit::new(label, label.into(), desc.into(), tab, String::new())
    }

    #[test]
    fn every_word_is_found_and_names_come_first() {
        let all = [hit("Port", "the web page's", Tab::Remote), hit("Web page", "its port", Tab::Remote)];
        let names = |t: &str| find(t, &all).into_iter().map(|h| h.label).collect::<Vec<_>>();
        assert_eq!(names("WEB"), ["Web page", "Port"]);
        assert_eq!(names(" port  web "), ["Port", "Web page"]);
        assert!(names("web none").is_empty() && names("  ").is_empty());
    }

    #[test]
    fn a_setting_not_shown_now_leads_to_what_shows_it() {
        let mut s = Settings::default();
        s.read(&json!({"windows": true, "values": {"log_backup": false, "log_backup_keep": 3, "web_ui": false,
            "web_ui_port_auto": true, "web_ui_tls": 0}}));
        let all = s.all();
        let of = |key: &str| all.iter().find(|h| h.key == key).unwrap_or_else(|| panic!("{key}"));
        assert_eq!(s.shown_for(of("log_backup_keep")), "log_backup");
        assert_eq!(s.shown_for(of("log_to_file")), "log_to_file");
        assert_eq!(s.shown_for(of("web_ui_port")), "web_ui");
        assert_eq!(s.shown_for(of("web_ui_acme_domain")), "web_ui");
        assert_eq!(s.shown_for(of("vm-keep")), "vm-keep");
        // (one of each)
        let mut keys: Vec<_> = all.iter().map(|h| (h.tab as usize, &h.key)).collect();
        let n = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }
}
