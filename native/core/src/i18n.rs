//! Translations (Python: `proxydock/i18n.py`). Source strings are English and double as lookup keys; each
//! `locales/<code>.json` maps them to the translation, anything missing stays English. Placeholders are filled
//! after translating: `tr("Rule {n}").replace("{n}", ...)`.
//!
//! A translation is a string, or `{"easy": ..., "prof": ...}` where plain words and the technical terms (inbound,
//! outbound, router, ...) differ: Settings > Display > "Technical terms" picks `prof` (missing: `easy`).
//!
//! The tables are the Python app's own files, built in.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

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
    RECORD.with(|r| {
        if let Some(keys) = r.borrow_mut().as_mut() {
            keys.push(text.to_string());
        }
    });
    RECENT.with(|r| {
        let mut r = r.borrow_mut();
        if r.len() >= RECENT_KEYS {
            r.pop_front();
        }
        r.push_back(text.to_string());
    });
    if let Some((_, t)) = OVERRIDE.with(|o| o.borrow().clone()) {
        return t.get(text).cloned().unwrap_or_else(|| text.to_string());
    }
    STATE.read().unwrap().as_ref().and_then(|s| s.table.get(text).cloned()).unwrap_or_else(|| text.to_string())
}

thread_local! {
    /// the table `tr` uses on this thread instead of the app's ([`in_language`])
    static OVERRIDE: std::cell::RefCell<Option<(String, Table)>> =
        const { std::cell::RefCell::new(None) };
    /// the source strings `tr` was asked for on this thread ([`recording`])
    static RECORD: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
    /// the last source strings `tr` was asked for on this thread ([`recent_for`])
    static RECENT: std::cell::RefCell<std::collections::VecDeque<String>> =
        const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

/// the language `tr` speaks on this thread now (the app's, or the one of [`in_language`])
pub fn speaking() -> String {
    OVERRIDE.with(|o| o.borrow().as_ref().map(|(c, _)| c.clone())).unwrap_or_else(current)
}

/// how many of the last source strings are kept
const RECENT_KEYS: usize = 64;

/// The source strings `tr` was asked for lately on this thread that `text` (made with them just now) may hold:
/// for [`retranslate`] later. A text made on another thread finds none, and stays as it is.
pub fn recent_for(text: &str) -> Vec<String> {
    let from = speaking();
    let src = table_of(&from);
    RECENT.with(|r| {
        let mut keys: Vec<String> = Vec::new();
        for k in r.borrow().iter() {
            let made = src.get(k).map(String::as_str).unwrap_or(k);
            // (its longest piece between placeholders is in the text; all placeholders: anything, so not)
            let piece = made.split(['{', '}']).step_by(2).max_by_key(|p| p.len()).unwrap_or("");
            if !piece.trim().is_empty() && text.contains(piece) && !keys.contains(k) {
                keys.push(k.clone());
            }
        }
        keys
    })
}

/// a language's table, shared
type Table = Arc<HashMap<String, String>>;

/// a language's code, technical terms or not, and its table
type Made = (String, bool, Table);

/// the tables made for [`in_language`]
static TABLES: std::sync::Mutex<Vec<Made>> = std::sync::Mutex::new(Vec::new());

fn table_of(code: &str) -> Arc<HashMap<String, String>> {
    let prof = technical_terms();
    let mut tables = TABLES.lock().unwrap();
    if let Some((_, _, t)) = tables.iter().find(|(c, p, _)| c == code && *p == prof) {
        return t.clone();
    }
    let t = Arc::new(load_table_terms(code, prof));
    tables.push((code.to_string(), prof, t.clone()));
    t
}

/// `f` with `tr` in the language `code` on this thread (another device's page, say), with the app's words
pub fn in_language<R>(code: &str, f: impl FnOnce() -> R) -> R {
    let t = table_of(code);
    let old = OVERRIDE.with(|o| o.replace(Some((code.to_string(), t))));
    let r = f();
    OVERRIDE.with(|o| *o.borrow_mut() = old);
    r
}

/// `f`, and the source strings `tr` was asked for meanwhile on this thread (for [`retranslate`])
pub fn recording<R>(f: impl FnOnce() -> R) -> (R, Vec<String>) {
    let old = RECORD.with(|r| r.replace(Some(Vec::new())));
    let out = f();
    let keys = RECORD.with(|r| std::mem::replace(&mut *r.borrow_mut(), old)).unwrap_or_default();
    (out, keys)
}

/// The values of a template's placeholders in `text` ("Started '{name}'" and "Started 'A'": name = A), when the
/// whole of `text` is the template filled in
fn fill_values(template: &str, text: &str) -> Option<Vec<(String, String)>> {
    // literal, placeholder, literal, ...
    let mut parts: Vec<&str> = Vec::new();
    let mut names = Vec::new();
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        let j = rest[i..].find('}')? + i;
        parts.push(&rest[..i]);
        names.push(rest[i..=j].to_string());
        rest = &rest[j + 1..];
    }
    parts.push(rest);
    let mut at = text.strip_prefix(parts[0])?;
    let mut values = Vec::new();
    for (k, name) in names.iter().enumerate() {
        let lit = parts[k + 1];
        let end = if k + 1 == names.len() {
            if !at.ends_with(lit) {
                return None;
            }
            at.len() - lit.len()
        } else if lit.is_empty() {
            return None;
        } else {
            at.find(lit)?
        };
        values.push((name.clone(), at[..end].to_string()));
        at = &at[end + lit.len()..];
    }
    // (no placeholder: the text is the template)
    (!names.is_empty() || at.is_empty()).then_some(values)
}

/// `text`, made in the language `from` with `tr` asked for `keys` (see [`recording`], [`recent_for`]), in the
/// language `tr` speaks now: a key that is the whole of it is filled in (its values read the same way); else
/// its lines and its pieces between " · " and ": " each; what no key makes stays as it is
pub fn retranslate(text: &str, keys: &[String], from: &str) -> String {
    let src = table_of(from);
    again(text, keys, &src, 0)
}

fn again(text: &str, keys: &[String], src: &HashMap<String, String>, depth: u32) -> String {
    if text.trim().is_empty() || depth > 4 {
        return text.to_string();
    }
    if let Some(t) = whole(text, keys, src, depth) {
        return t;
    }
    for sep in ["\n", " · ", ": "] {
        if !text.contains(sep) {
            continue;
        }
        // (pieces in a row that a key makes together come first: "Web dashboard: {msg}" holds a ": ")
        let parts: Vec<&str> = text.split(sep).collect();
        let (mut out, mut i) = (Vec::new(), 0);
        while i < parts.len() {
            let joined = (i + 2..=parts.len())
                .rev()
                .find_map(|j| whole(&parts[i..j].join(sep), keys, src, depth).map(|t| (t, j)));
            match joined {
                Some((t, j)) => {
                    out.push(t);
                    i = j;
                }
                None => {
                    out.push(again(parts[i], keys, src, depth + 1));
                    i += 1;
                }
            }
        }
        return out.join(sep);
    }
    // (the spaces around it kept)
    let t = text.trim();
    if t.len() != text.len() {
        let at = text.find(t).unwrap_or(0);
        return format!("{}{}{}", &text[..at], again(t, keys, src, depth + 1), &text[at + t.len()..]);
    }
    text.to_string()
}

/// `text` when one key makes the whole of it, in the language `tr` speaks now
fn whole(text: &str, keys: &[String], src: &HashMap<String, String>, depth: u32) -> Option<String> {
    // (the last string asked for is most likely the text itself)
    for k in keys.iter().rev() {
        let made = src.get(k).map(String::as_str).unwrap_or(k);
        if made.split(['{', '}']).step_by(2).all(|p| p.trim().is_empty()) {
            continue;
        }
        if let Some(values) = fill_values(made, text) {
            let mut out = tr(k);
            for (name, v) in values {
                out = out.replace(&name, &again(&v, keys, src, depth + 1));
            }
            return Some(out);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_line_in_parts() {
        // (a line made of pieces, one of them a value made with another string)
        let (text, keys) = in_language("ko", || {
            let msg = tr("Started '{name}'").replace("{name}", "A");
            let line =
                format!("{} · B: {}", tr("Speed test failed"), tr("Web dashboard: {msg}").replace("{msg}", &msg));
            let keys = recent_for(&line);
            (line, keys)
        });
        assert!(!keys.is_empty(), "{keys:?}");
        assert_eq!(
            in_language("en", || retranslate(&text, &keys, "ko")),
            "Speed test failed · B: Web dashboard: Started 'A'"
        );
    }

    #[test]
    fn another_language_and_back() {
        // (made in Korean, read in German and English)
        let (text, keys) = in_language("ko", || recording(|| tr("Started '{name}'").replace("{name}", "A b")));
        assert_eq!(text, "'A b' 시작함");
        assert_eq!(in_language("de", || retranslate(&text, &keys, "ko")), "'A b' gestartet");
        assert_eq!(in_language("en", || retranslate(&text, &keys, "ko")), "Started 'A b'");
        // (not one of the keys as a whole: as it is)
        assert_eq!(in_language("de", || retranslate("x: 1", &keys, "ko")), "x: 1");
        let (t2, k2) = in_language("ko", || recording(|| tr("Exit watch on")));
        assert_eq!(in_language("fr", || retranslate(&t2, &k2, "ko")), "Surveillance des sorties activée");
    }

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
