//! Translations (Python: `proxydock/i18n.py`). Source strings are English and double as lookup keys; each
//! `locales/<code>.json` maps them to the translation, anything missing stays English. Placeholders are filled
//! after translating: `tr("Rule {n}").replace("{n}", ...)`.
//!
//! The tables are the Python app's own files, built in.

use std::collections::HashMap;
use std::sync::RwLock;

pub const DEFAULT_LANGUAGE: &str = "en";
pub const LANGUAGES: [(&str, &str); 8] = [
    ("en", "English"),
    ("ko", "한국어"),
    ("ja", "日本語"),
    ("zh_CN", "简体中文"),
    ("zh_TW", "繁體中文"),
    ("de", "Deutsch"),
    ("fr", "Français"),
    ("es", "Español"),
];

fn source(code: &str) -> Option<&'static str> {
    Some(match code {
        "ko" => include_str!("../../../locales/ko.json"),
        "ja" => include_str!("../../../locales/ja.json"),
        "zh_CN" => include_str!("../../../locales/zh_CN.json"),
        "zh_TW" => include_str!("../../../locales/zh_TW.json"),
        "de" => include_str!("../../../locales/de.json"),
        "fr" => include_str!("../../../locales/fr.json"),
        "es" => include_str!("../../../locales/es.json"),
        _ => return None,
    })
}

struct State {
    code: String,
    table: HashMap<String, String>,
}

static STATE: RwLock<Option<State>> = RwLock::new(None);

/// English -> translation table for `code` (empty for English or an unknown code)
pub fn load_table(code: &str) -> HashMap<String, String> {
    let Some(text) = source(code) else { return HashMap::new() };
    let Ok(serde_json::Value::Object(m)) = serde_json::from_str::<serde_json::Value>(text) else {
        return HashMap::new();
    };
    m.into_iter()
        .filter_map(|(k, v)| match v {
            serde_json::Value::String(s) if !s.is_empty() => Some((k, s)),
            _ => None,
        })
        .collect()
}

pub fn set_language(code: &str) {
    let code = if LANGUAGES.iter().any(|(c, _)| *c == code) { code } else { DEFAULT_LANGUAGE };
    *STATE.write().unwrap() = Some(State { code: code.to_string(), table: load_table(code) });
}

pub fn current() -> String {
    STATE.read().unwrap().as_ref().map(|s| s.code.clone()).unwrap_or_else(|| DEFAULT_LANGUAGE.into())
}

/// Python `_t(text)`
pub fn tr(text: &str) -> String {
    STATE.read().unwrap().as_ref().and_then(|s| s.table.get(text).cloned()).unwrap_or_else(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn korean_table() {
        let t = load_table("ko");
        assert_eq!(t.get("Rule {n}").map(String::as_str), Some("규칙 {n}"));
        assert!(load_table("en").is_empty());
    }

    /// every language has every string the others have, with the same placeholders: a string added in one
    /// language only would show in English elsewhere
    #[test]
    fn languages_have_the_same_strings() {
        let placeholders = |s: &str| {
            let mut v: Vec<String> = s
                .split('{')
                .skip(1)
                .filter_map(|p| p.split_once('}').map(|(n, _)| n.to_string()))
                .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
                .collect();
            v.sort();
            v
        };
        let tables: Vec<(&str, HashMap<String, String>)> =
            LANGUAGES.iter().filter(|(c, _)| *c != "en").map(|(c, _)| (*c, load_table(c))).collect();
        let all: std::collections::BTreeSet<&String> = tables.iter().flat_map(|(_, t)| t.keys()).collect();
        let mut problems = vec![];
        for (code, t) in &tables {
            assert!(!t.is_empty(), "{code}: no table");
            for k in &all {
                match t.get(*k) {
                    None => problems.push(format!("{code}: missing {k:?}")),
                    Some(v) if v.trim().is_empty() => problems.push(format!("{code}: empty {k:?}")),
                    Some(v) if placeholders(v) != placeholders(k) => {
                        problems.push(format!("{code}: placeholders differ in {k:?}: {v:?}"))
                    }
                    _ => {}
                }
            }
        }
        assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
    }
}
