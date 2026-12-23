//! The window's texts are English keys of `locales/`, shown with `tr`. These tests read the sources, so a text
//! written straight in one language, or a key no table has, does not go unseen.

use std::path::{Path, PathBuf};

/// What keeps its own texts: pages and made-up data that only the trial has.
const TRIAL: [&str; 4] = ["pages/gallery.rs", "pages/live.rs", "work/log_feed.rs", "canvas/mod.rs"];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let path = e.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

/// Every source: its path under `src`, and its code without the tests and the comment lines.
fn code() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    files
        .into_iter()
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap();
            let text = text.split("mod tests").next().unwrap_or_default();
            let lines: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
            (p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"), lines.join("\n"))
        })
        .collect()
}

/// The string that starts at `s` (after its opening quote), unescaped.
fn string(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' => break,
            '\\' => match it.next() {
                Some('n') => out.push('\n'),
                // (a line that goes on)
                Some('\n') => while it.next_if(|c| c.is_whitespace()).is_some() {},
                Some(c) => out.push(c),
                None => break,
            },
            c => out.push(c),
        }
    }
    out
}

#[test]
fn no_text_is_written_in_one_language() {
    let mut found = Vec::new();
    for (path, code) in code() {
        if TRIAL.contains(&path.as_str()) || path == "texts.rs" {
            continue;
        }
        for line in code.lines() {
            // (a comment after the code may be in any language)
            let line = line.split(" // ").next().unwrap_or_default();
            if line.contains('"') && line.chars().any(|c| ('가'..='힣').contains(&c)) {
                found.push(format!("{path}: {}", line.trim()));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn every_key_is_in_the_tables() {
    let table = proxydock_core::i18n::load_table("ko");
    let mut found = Vec::new();
    let mut keys = 0;
    for (path, code) in code().into_iter().filter(|(p, _)| p != "texts.rs") {
        for (at, _) in code.match_indices("tr(") {
            let before = code[..at].chars().next_back();
            let after = code[at + 3..].trim_start();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_') || !after.starts_with('"') {
                continue;
            }
            keys += 1;
            let key = string(&after[1..]);
            // (the app's name is the same everywhere)
            if key != "ProxyDock" && !table.contains_key(&key) {
                found.push(format!("{path}: {key}"));
            }
        }
    }
    assert!(keys > 200, "only {keys} keys read");
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// (a word longer than the rail's line would be broken in the middle)
#[test]
fn the_navigation_has_short_words() {
    for (code, _) in proxydock_core::i18n::LANGUAGES {
        let labels = proxydock_core::i18n::in_language(code, crate::app_view::AppView::items);
        for label in labels.into_iter().map(|i| i.label) {
            assert!(label.split(' ').all(|w| w.chars().count() <= 14), "{code}: {label}");
        }
    }
}
