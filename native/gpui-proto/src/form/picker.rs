//! The program picker's model (the Slint window's `Picker`): the programs a rule's "process name" field lists, on
//! one side, and the running programs, on the other. An entry is a file name (that program in any folder) or a
//! path (that file only). Pure, so it is tested on its own; the dialog is `picker_dialog`.

use std::collections::HashMap;

/// A row: the entry as the field keeps it, its file name, where it runs from (and how many places more), whether
/// it runs now, whether it is one file (a path), and whether it could be made one (a path is known).
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub entry: String,
    pub name: String,
    pub path: String,
    pub more: usize,
    pub running: bool,
    pub exact: bool,
    pub can_exact: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Picker {
    /// the field the programs go into
    pub key: String,
    /// the running programs: name, the files it runs from
    running: Vec<(String, Vec<String>)>,
    /// the field's programs as the picker has them now
    chosen: Vec<String>,
    /// files added by hand (lower-case name -> path)
    files: HashMap<String, String>,
}

/// a path, not a name (as the core's `is_program_path`)
pub fn is_path(entry: &str) -> bool {
    entry.contains(['\\', '/'])
}

/// the file name of an entry
pub fn file_name(entry: &str) -> &str {
    entry.rsplit(['\\', '/']).next().unwrap_or(entry)
}

/// a field's text as entries (commas or semicolons between), each once
pub fn split(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for e in text.replace(';', ",").split(',').map(str::trim).filter(|x| !x.is_empty()) {
        if !out.iter().any(|c| c.eq_ignore_ascii_case(e)) {
            out.push(e.to_string());
        }
    }
    out
}

impl Picker {
    pub fn new(key: &str, text: &str, running: Vec<(String, Vec<String>)>) -> Self {
        Self { key: key.to_string(), running, chosen: split(text), files: HashMap::new() }
    }

    /// the running programs, read after it opened (what was moved meanwhile stays)
    pub fn set_running(&mut self, running: Vec<(String, Vec<String>)>) {
        self.running = running;
    }

    fn row(&self, entry: &str, paths: &[String], running: bool, exact: bool, can_exact: bool) -> Row {
        Row {
            entry: entry.to_string(),
            name: file_name(entry).to_string(),
            path: paths.first().cloned().unwrap_or_default(),
            more: paths.len().saturating_sub(1),
            running,
            exact,
            can_exact,
        }
    }

    /// the rule's side, in its order
    pub fn chosen(&self) -> Vec<Row> {
        self.chosen
            .iter()
            .map(|e| {
                if is_path(e) {
                    let running = self.running.iter().any(|(_, ps)| ps.iter().any(|x| x.eq_ignore_ascii_case(e)));
                    self.row(e, std::slice::from_ref(e), running, true, true)
                } else {
                    match self.running.iter().find(|(r, _)| r.eq_ignore_ascii_case(e)) {
                        Some((_, ps)) => self.row(e, ps, true, false, !ps.is_empty()),
                        None => {
                            let file: Vec<String> = self.files.get(&e.to_lowercase()).cloned().into_iter().collect();
                            self.row(e, &file, false, false, !file.is_empty())
                        }
                    }
                }
            })
            .collect()
    }

    /// the running programs not on the rule's side, those whose name or path has `search` in it
    pub fn running(&self, search: &str) -> Vec<Row> {
        let words = search.trim().to_lowercase();
        self.running
            .iter()
            .filter(|(n, _)| !self.chosen.iter().any(|c| file_name(c).eq_ignore_ascii_case(n)))
            .filter(|(n, ps)| {
                words.is_empty()
                    || n.to_lowercase().contains(&words)
                    || ps.iter().any(|x| x.to_lowercase().contains(&words))
            })
            .map(|(n, ps)| self.row(n, ps, true, false, false))
            .collect()
    }

    /// `entry` onto the rule's side (`add`) or off it
    pub fn set(&mut self, entry: &str, add: bool) {
        let at = self.chosen.iter().position(|c| c.eq_ignore_ascii_case(entry));
        match (add, at) {
            (true, None) => self.chosen.push(entry.to_string()),
            (false, Some(i)) => {
                self.chosen.remove(i);
            }
            _ => {}
        }
    }

    /// "This file only": the entry becomes its file's path (`on`) or its file name again
    pub fn exact(&mut self, entry: &str, on: bool) {
        let Some(i) = self.chosen.iter().position(|c| c.eq_ignore_ascii_case(entry)) else { return };
        let new = if on {
            let known = self
                .running
                .iter()
                .find(|(r, _)| r.eq_ignore_ascii_case(entry))
                .and_then(|(_, ps)| ps.first().cloned())
                .or_else(|| self.files.get(&entry.to_lowercase()).cloned());
            let Some(path) = known else { return };
            path
        } else {
            let name = file_name(entry).to_string();
            // (the path stays known, to be chosen again)
            self.files.insert(name.to_lowercase(), entry.to_string());
            name
        };
        if self.chosen.iter().enumerate().any(|(j, c)| j != i && c.eq_ignore_ascii_case(&new)) {
            self.chosen.remove(i);
        } else {
            self.chosen[i] = new;
        }
    }

    /// a program file chosen by hand: on the rule's side by its name, its path known. Not a program: its name back.
    pub fn add_file(&mut self, path: &str) -> Result<(), String> {
        let name = file_name(path).to_string();
        if !name.to_lowercase().ends_with(".exe") || name.len() <= 4 {
            return Err(name);
        }
        self.files.insert(name.to_lowercase(), path.to_string());
        self.set(&name, true);
        Ok(())
    }

    /// the field's new text
    pub fn text(&self) -> String {
        self.chosen.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker() -> Picker {
        let running = vec![
            ("chrome.exe".to_string(), vec!["C:\\Apps\\chrome.exe".to_string(), "D:\\chrome.exe".to_string()]),
            ("code.exe".to_string(), vec!["C:\\VS\\code.exe".to_string()]),
        ];
        Picker::new("rules.0.match.process_name", "Chrome.exe; game.exe, chrome.exe", running)
    }

    #[test]
    fn the_field_splits_once_each_and_running_ones_leave_the_other_side() {
        let p = picker();
        let chosen = p.chosen();
        assert_eq!(chosen.iter().map(|r| r.entry.as_str()).collect::<Vec<_>>(), ["Chrome.exe", "game.exe"]);
        assert!(chosen[0].running && chosen[0].can_exact && chosen[0].more == 1);
        assert!(!chosen[1].running && !chosen[1].can_exact);
        assert_eq!(p.running("").iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["code.exe"]);
        assert!(p.running("chrome").is_empty() && p.running("vs\\").len() == 1);
    }

    #[test]
    fn moving_and_this_file_only() {
        let mut p = picker();
        p.set("code.exe", true);
        p.set("game.exe", false);
        assert_eq!(p.text(), "Chrome.exe, code.exe");
        p.exact("code.exe", true);
        assert_eq!(p.text(), "Chrome.exe, C:\\VS\\code.exe");
        assert!(p.chosen()[1].exact && p.chosen()[1].running);
        p.exact("C:\\VS\\code.exe", false);
        assert_eq!(p.text(), "Chrome.exe, code.exe");
    }

    #[test]
    fn a_file_added_by_hand() {
        let mut p = picker();
        assert_eq!(p.add_file("C:\\Games\\notes.txt"), Err("notes.txt".into()));
        p.add_file("C:\\Games\\game.exe").unwrap();
        // (already there by name: its path is known now)
        assert_eq!(p.text(), "Chrome.exe, game.exe");
        assert!(p.chosen()[1].can_exact);
        p.exact("game.exe", true);
        assert_eq!(p.text(), "Chrome.exe, C:\\Games\\game.exe");
    }
}
