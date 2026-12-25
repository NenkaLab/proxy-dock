//! What the About tab shows: the version and the engines (the core's "about"), the how-to and the licences.

use routedock_core::{
    cli::Program,
    i18n::{self, tr},
};
use serde_json::Value;

const REPO: &str = "https://github.com/NenkaLab/route-dock";

#[derive(Default)]
pub struct About {
    core: Value,
}

impl About {
    /// The core's "about" (also in its "hello").
    pub fn read(&mut self, v: &Value) {
        if v.is_object() {
            self.core = v.clone();
        }
    }

    pub fn version(&self) -> String {
        match self.core["version"].as_str() {
            Some(v) => tr("Version {version}").replace("{version}", v),
            None => tr("Version unknown"),
        }
    }

    /// where the settings are ("" = not told)
    pub fn folder(&self) -> &str {
        self.core["app_dir"].as_str().unwrap_or("")
    }

    /// each engine and what is known of it
    pub fn engines(&self) -> Vec<(String, String)> {
        let Some(list) = self.core["engines"].as_array() else {
            return ["sing-box", "Hysteria2"].map(|e| (e.into(), tr("Checking…"))).into();
        };
        list.iter()
            .map(|e| {
                let text = match (e[1].as_str(), e[2].as_str()) {
                    (None, _) => tr("Not found"),
                    (Some(path), Some(v)) => format!("{}\n{path}", tr("Version {version}").replace("{version}", v)),
                    (Some(path), None) => format!("{}\n{path}", tr("Version unknown")),
                };
                (e[0].as_str().unwrap_or("").into(), text)
            })
            .collect()
    }
}

/// the pages on the web: (id, name, address)
pub fn links() -> [(&'static str, String, String); 2] {
    [("repo", tr("Source code (GitHub)"), REPO.into()), ("releases", tr("Releases"), format!("{REPO}/releases"))]
}

/// the licences that come along: (name, text)
pub fn licenses() -> Vec<(String, &'static str)> {
    vec![
        ("RouteDock · GPL v3".into(), include_str!("../../../../LICENSE")),
        (tr("Rust crates (list)"), include_str!("../../../../licenses/rust-crates.txt")),
        ("sing-box · GPL v3".into(), include_str!("../../../../licenses/sing-box-GPL-3.0.txt")),
        ("Hysteria2 · MIT".into(), include_str!("../../../../licenses/Hysteria-MIT.txt")),
        ("uPlot · MIT".into(), include_str!("../../../../licenses/uPlot-MIT.txt")),
        ("Pretendard · OFL 1.1".into(), include_str!("../../../../licenses/Pretendard-OFL-1.1.txt")),
        ("JetBrains Mono · OFL 1.1".into(), include_str!("../../../../licenses/JetBrainsMono-OFL-1.1.txt")),
        ("Material Symbols · Apache 2.0".into(), include_str!("../../../../licenses/MaterialSymbols-Apache-2.0.txt")),
    ]
}

/// A piece of text that is all alike.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub code: bool,
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(String),
    Text(Vec<Span>),
    /// a point of a list, and how deep it is
    Point(usize, Vec<Span>),
    /// a table's row; the first one names the columns
    Row {
        cells: Vec<Vec<Span>>,
        head: bool,
    },
    /// a line as it is, in the fixed-width font
    Plain(String),
}

/// The how-to in the app's language: its chapters (each "# Title").
pub fn how_to() -> Vec<(String, Vec<Block>)> {
    chapters(match i18n::current().as_str() {
        "ko" => include_str!("../../../../locales/help/ko.md"),
        "ja" => include_str!("../../../../locales/help/ja.md"),
        "zh_CN" => include_str!("../../../../locales/help/zh_CN.md"),
        "zh_TW" => include_str!("../../../../locales/help/zh_TW.md"),
        "de" => include_str!("../../../../locales/help/de.md"),
        "fr" => include_str!("../../../../locales/help/fr.md"),
        "es" => include_str!("../../../../locales/help/es.md"),
        _ => include_str!("../../../../locales/help/en.md"),
    })
}

/// How each program is used from a command line (`dir`: where they are), a chapter each.
pub fn command_line(dir: &std::path::Path) -> Vec<(String, Vec<Block>)> {
    let text = |t: &str| Span { text: t.into(), ..Default::default() };
    let code = |t: &str| Span { code: true, ..text(t) };
    let chapter = |p: &Program| {
        let mut out = vec![Block::Text(vec![text(&tr(p.about))])];
        for part in p.parts {
            out.push(Block::Heading(tr(part.title)));
            let row = |(what, does): &(&str, &str)| Block::Row {
                cells: vec![vec![code(what)], vec![text(&tr(does))]],
                head: false,
            };
            out.extend(part.rows.iter().map(row));
        }
        let examples = p.commands(dir);
        if !examples.is_empty() {
            let shell = if cfg!(windows) { " (PowerShell)" } else { "" };
            out.push(Block::Heading(tr("Examples") + shell));
            out.extend(examples.into_iter().map(|e| Block::Text(vec![code(&e)])));
        }
        (p.file.to_string(), out)
    };
    routedock_core::cli::programs().into_iter().map(chapter).collect()
}

fn chapters(md: &str) -> Vec<(String, Vec<Block>)> {
    let mut out: Vec<(String, Vec<&str>)> = Vec::new();
    for line in md.lines() {
        match (line.strip_prefix("# "), out.last_mut()) {
            (Some(title), _) => out.push((title.trim().into(), Vec::new())),
            (None, Some(last)) => last.1.push(line),
            (None, None) => {}
        }
    }
    out.into_iter().map(|(title, lines)| (title, blocks(&lines))).collect()
}

fn blocks(lines: &[&str]) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    // (a paragraph or a point goes on over lines until an empty one, or until something else begins)
    let mut open: Option<(Option<usize>, String)> = None;
    let close = |open: &mut Option<(Option<usize>, String)>, out: &mut Vec<Block>| match open.take() {
        Some((None, text)) => out.push(Block::Text(spans(&text))),
        Some((Some(depth), text)) => out.push(Block::Point(depth, spans(&text))),
        None => {}
    };
    for line in lines {
        let t = line.trim();
        if t.is_empty() {
            close(&mut open, &mut out);
        } else if t.starts_with('#') {
            close(&mut open, &mut out);
            out.push(Block::Heading(t.trim_start_matches('#').trim().into()));
        } else if t.starts_with('|') {
            close(&mut open, &mut out);
            let cells: Vec<&str> = t.trim_matches('|').split('|').map(str::trim).collect();
            // (|---|---|)
            if cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| "-: ".contains(ch))) {
                continue;
            }
            let head = !matches!(out.last(), Some(Block::Row { .. }));
            out.push(Block::Row { cells: cells.into_iter().map(spans).collect(), head });
        } else if let Some(text) = t.strip_prefix("- ") {
            close(&mut open, &mut out);
            open = Some((Some((line.len() - line.trim_start().len()) / 2), text.into()));
        } else {
            match &mut open {
                Some((_, text)) => {
                    text.push(' ');
                    text.push_str(t);
                }
                None => open = Some((None, t.into())),
            }
        }
    }
    close(&mut open, &mut out);
    out
}

/// `**bold**`, `` `code` `` and `[text](address)`; anything else is as it is.
fn spans(text: &str) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let (mut bold, mut plain, mut rest) = (false, String::new(), text);
    let flush = |plain: &mut String, bold: bool, out: &mut Vec<Span>| {
        if !plain.is_empty() {
            out.push(Span { text: std::mem::take(plain), bold, ..Default::default() });
        }
    };
    while let Some(ch) = rest.chars().next() {
        if let Some(r) = rest.strip_prefix("**") {
            flush(&mut plain, bold, &mut out);
            (bold, rest) = (!bold, r);
            continue;
        }
        if let Some((code, r)) = rest.strip_prefix('`').and_then(|r| r.split_once('`')) {
            flush(&mut plain, bold, &mut out);
            out.push(Span { text: code.into(), bold, code: true, link: None });
            rest = r;
            continue;
        }
        let link = rest.strip_prefix('[').and_then(|r| {
            let (name, r) = r.split_once(']')?;
            let (to, r) = r.strip_prefix('(')?.split_once(')')?;
            Some((name, to, r))
        });
        if let Some((name, to, r)) = link {
            flush(&mut plain, bold, &mut out);
            out.push(Span { text: name.into(), bold, code: false, link: Some(to.into()) });
            rest = r;
            continue;
        }
        plain.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    flush(&mut plain, bold, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_how_to_is_read_in_chapters() {
        let md = "# One\n\n## Head\n\nA **b `c`** [d](http://e) [f]\nmore\n\n- p\n  goes on\n  - q\n\n| a | b |\n|---|---|\n| 1 | 2 |\n# Two\n";
        let all = chapters(md);
        assert_eq!(all.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["One", "Two"]);
        let b = &all[0].1;
        assert_eq!(b[0], Block::Heading("Head".into()));
        let Block::Text(s) = &b[1] else { panic!("{b:?}") };
        let texts: Vec<_> = s.iter().map(|s| (s.text.as_str(), s.bold, s.code, s.link.is_some())).collect();
        assert_eq!(
            texts,
            [
                ("A ", false, false, false),
                ("b ", true, false, false),
                ("c", true, true, false),
                (" ", false, false, false),
                ("d", false, false, true),
                (" [f] more", false, false, false),
            ]
        );
        assert!(matches!(&b[2], Block::Point(0, s) if s[0].text == "p goes on"));
        assert!(matches!(&b[3], Block::Point(1, _)));
        assert!(matches!(&b[4], Block::Row { head: true, .. }) && matches!(&b[5], Block::Row { head: false, .. }));
        assert_eq!(b.len(), 6);
    }

    #[test]
    fn every_language_has_the_same_chapters() {
        let of = |md: &str| {
            let all = chapters(md);
            // (what is left of a mark would be read out)
            for (title, blocks) in &all {
                assert!(!title.is_empty() && !blocks.is_empty());
                for b in blocks {
                    if let Block::Text(s) | Block::Point(_, s) = b {
                        assert!(!s.iter().any(|s| !s.code && s.text.contains("**")), "{s:?}");
                    }
                }
            }
            all.len()
        };
        let en = of(include_str!("../../../../locales/help/en.md"));
        assert_eq!(of(include_str!("../../../../locales/help/ko.md")), en);
        assert_eq!(of(include_str!("../../../../locales/help/ja.md")), en);
        assert_eq!(of(include_str!("../../../../locales/help/de.md")), en);
    }

    #[test]
    fn the_engines_are_looked_for_first() {
        let mut a = About::default();
        assert_eq!(a.engines().len(), 2);
        a.read(
            &json!({"version": "3", "app_dir": "D", "engines": [["sing-box", "p", "1.2"], ["Hysteria2", null, null]]}),
        );
        assert!(a.engines()[0].1.contains("1.2\np") && a.version().contains('3'));
        assert_eq!(a.folder(), "D");
        // (a message without it changes nothing)
        a.read(&Value::Null);
        assert_eq!(a.folder(), "D");
    }
}
