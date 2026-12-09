//! Translations (Python: `proxydock/i18n.py`). Source strings are English and double as lookup keys; each
//! `locales/<code>.json` maps them to the translation, anything missing stays English. Placeholders are filled
//! after translating: `tr("Rule {n}").replace("{n}", ...)`.
//!
//! A translation is a string, or `{"easy": ..., "prof": ...}` where plain words and the technical terms (inbound,
//! outbound, router, ...) differ: Settings > Display > "Technical terms" picks `prof` (missing: `easy`).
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
    prof: bool,
    table: HashMap<String, String>,
}

static STATE: RwLock<Option<State>> = RwLock::new(None);

/// a translation's text in plain words or with the technical terms (a plain string is both)
fn pick(v: serde_json::Value, prof: bool) -> Option<String> {
    let s = match v {
        serde_json::Value::String(s) => s,
        serde_json::Value::Object(mut m) => {
            let mut take = |k: &str| m.remove(k).and_then(|x| x.as_str().map(String::from)).unwrap_or_default();
            let (easy, tech) = (take("easy"), take("prof"));
            if prof && !tech.is_empty() { tech } else { easy }
        }
        _ => return None,
    };
    (!s.is_empty()).then_some(s)
}

/// English -> translation table for `code` in plain words (empty for English or an unknown code)
pub fn load_table(code: &str) -> HashMap<String, String> {
    load_table_terms(code, false)
}

/// English -> translation table for `code`, with the technical terms when `prof`
pub fn load_table_terms(code: &str, prof: bool) -> HashMap<String, String> {
    let Some(text) = source(code) else { return HashMap::new() };
    let Ok(serde_json::Value::Object(m)) = serde_json::from_str::<serde_json::Value>(text) else {
        return HashMap::new();
    };
    m.into_iter().filter_map(|(k, v)| pick(v, prof).map(|s| (k, s))).collect()
}

fn set(code: &str, prof: bool) {
    let code = if LANGUAGES.iter().any(|(c, _)| *c == code) { code } else { DEFAULT_LANGUAGE };
    *STATE.write().unwrap() = Some(State { code: code.to_string(), prof, table: load_table_terms(code, prof) });
}

/// the language, keeping the words in use (plain or technical)
pub fn set_language(code: &str) {
    set(code, technical_terms());
}

/// the language and the words from the settings, or a message that carries them ("language", "tech_terms")
pub fn apply(v: &serde_json::Value) {
    set(v["language"].as_str().unwrap_or(DEFAULT_LANGUAGE), v["tech_terms"] == serde_json::Value::Bool(true));
}

/// Settings > Display > "Technical terms" is on
pub fn technical_terms() -> bool {
    STATE.read().unwrap().as_ref().is_some_and(|s| s.prof)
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
        // (in plain words and with the technical terms)
        let tables: Vec<(String, HashMap<String, String>)> = LANGUAGES
            .iter()
            .filter(|(c, _)| *c != "en")
            .flat_map(|(c, _)| [(c.to_string(), load_table(c)), (format!("{c} prof"), load_table_terms(c, true))])
            .collect();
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

    /// `{"easy", "prof"}` picks by the setting; a plain string is both
    #[test]
    fn plain_words_or_terms() {
        let v = serde_json::json!({"easy": "받는 쪽", "prof": "인바운드"});
        assert_eq!(pick(v.clone(), false).as_deref(), Some("받는 쪽"));
        assert_eq!(pick(v, true).as_deref(), Some("인바운드"));
        assert_eq!(pick(serde_json::json!({"easy": "저장"}), true).as_deref(), Some("저장"));
        assert_eq!(pick(serde_json::json!("저장"), true).as_deref(), Some("저장"));
    }
}
