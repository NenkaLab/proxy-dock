//! The log page's state, pure: the lines from the core (ev "hello": "logs", then "log": "entries"), which of them
//! the filters show, and the selection. Lines are named by their number (`Line::seq`, rising), so a selection
//! stays with its lines while others come, go and are filtered out.

use std::collections::{BTreeSet, VecDeque};

use proxydock_core::i18n::tr;
use serde_json::Value;

/// how many lines are kept
pub const CAP: usize = 5000;

/// What can be picked to see only some levels: its name, and the levels ([]: every one).
pub const KINDS: [(&str, &[&str]); 11] = [
    ("All", &[]),
    ("Connections (TCP+UDP)", &["TCP", "UDP"]),
    ("TCP", &["TCP"]),
    ("UDP", &["UDP"]),
    ("All problems", &["BLOCK", "AUTH", "FAIL", "ERROR", "WARN"]),
    ("Blocked", &["BLOCK"]),
    ("Auth failures", &["AUTH"]),
    ("Connection failures", &["FAIL"]),
    ("Errors & warnings", &["ERROR", "WARN"]),
    ("Settings", &["SET"]),
    ("Info", &["INFO"]),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub seq: u64,
    /// the card it is about ("": the app)
    pub card: String,
    pub time: String,
    pub level: String,
    /// the card's name, and what happened
    name: String,
    pub message: String,
    /// all of it in small letters, for the search
    low: String,
    /// about how wide it is (a CJK letter takes two)
    wide: usize,
}

impl Line {
    /// As it is copied: "[time] LEVEL [card] what happened".
    pub fn text(&self) -> String {
        format!("[{}] {:<5} {}", self.time, self.level, self.rest())
    }

    /// "[card] what happened"
    pub fn rest(&self) -> String {
        if self.name.is_empty() { self.message.clone() } else { format!("[{}] {}", self.name, self.message) }
    }

    /// It tells of a connection through a card ("who -> host:port …", "who UDP session ended …"): the core may know
    /// the way it took (controller.rs `conn_of_line`).
    pub fn has_way(&self) -> bool {
        let udp = || self.message.split_once(" UDP ").is_some_and(|(who, _)| !who.contains(' '));
        !self.card.is_empty() && (self.message.contains(" -> ") || udp())
    }
}

/// Where a key takes the cursor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    Up,
    Down,
    Home,
    End,
    /// by so many lines
    PageUp(usize),
    PageDown(usize),
}

#[derive(Default)]
pub struct Logs {
    lines: VecDeque<Line>,
    /// the lines the filters let through
    shown: VecDeque<u64>,
    /// the longest of them (by its number)
    longest: Option<(u64, usize)>,
    next: u64,
    /// the cards (id, name), and the one whose lines are shown (None: all, and the app's)
    pub cards: Vec<(String, String)>,
    pub card: Option<String>,
    pub kind: usize,
    words: String,
    pub selected: BTreeSet<u64>,
    /// where a range starts, and the line the keys are on
    anchor: Option<u64>,
    cursor: Option<u64>,
}

impl Logs {
    /// Takes the core's news; how many shown lines went away at the top. None: the lines are others altogether.
    pub fn apply(&mut self, v: &Value) -> Option<usize> {
        let mut same = true;
        if let Some(cards) = v["cards"].as_array() {
            let s = |c: &Value, k: &str| c[k].as_str().unwrap_or("").to_string();
            self.cards = cards.iter().map(|c| (s(c, "id"), s(c, "name"))).collect();
            if self.card.as_ref().is_some_and(|c| !self.cards.iter().any(|x| x.0 == *c)) {
                self.card = None;
                self.filter();
                same = false;
            }
        }
        if let Some(all) = v["logs"].as_array() {
            // (all there is: said again when the app lock opens)
            self.forget(|_| true);
            self.add(all);
            return None;
        }
        let gone = v["entries"].as_array().map_or(0, |e| self.add(e));
        same.then_some(gone)
    }

    fn add(&mut self, entries: &[Value]) -> usize {
        for e in entries {
            let s = |k: &str| e[k].as_str().unwrap_or("").to_string();
            let mut line = Line {
                seq: self.next,
                card: s("id"),
                time: s("time"),
                level: s("level"),
                name: s("name"),
                message: s("message"),
                low: String::new(),
                wide: 0,
            };
            let text = line.text();
            line.low = text.to_lowercase();
            line.wide = text.chars().map(|c| if c as u32 >= 0x1100 { 2 } else { 1 }).sum();
            self.next += 1;
            if self.passes(&line) {
                self.show(&line);
            }
            self.lines.push_back(line);
        }
        let mut gone = 0;
        while self.lines.len() > CAP {
            let old = self.lines.pop_front().expect("a line").seq;
            self.selected.remove(&old);
            if self.shown.front() == Some(&old) {
                self.shown.pop_front();
                gone += 1;
            }
        }
        if self.longest.is_some_and(|(seq, _)| self.shown.front().is_none_or(|f| seq < *f)) {
            self.measure();
        }
        gone
    }

    fn show(&mut self, line: &Line) {
        self.shown.push_back(line.seq);
        if self.longest.is_none_or(|(_, w)| line.wide > w) {
            self.longest = Some((line.seq, line.wide));
        }
    }

    fn passes(&self, l: &Line) -> bool {
        let levels = KINDS[self.kind].1;
        self.card.as_ref().is_none_or(|c| *c == l.card)
            && (levels.is_empty() || levels.contains(&l.level.as_str()))
            && (self.words.is_empty() || l.low.contains(&self.words))
    }

    fn filter(&mut self) {
        self.shown = self.lines.iter().filter(|l| self.passes(l)).map(|l| l.seq).collect();
        self.measure();
    }

    fn measure(&mut self) {
        let wide = |seq: &u64| self.line(*seq).map(|l| (*seq, l.wide));
        self.longest = self.shown.iter().filter_map(wide).max_by_key(|(_, w)| *w);
    }

    pub fn show_card(&mut self, card: Option<String>) {
        self.card = card;
        self.filter();
    }

    pub fn show_kind(&mut self, kind: usize) {
        self.kind = kind;
        self.filter();
    }

    pub fn search(&mut self, words: &str) {
        self.words = words.trim().to_lowercase();
        self.filter();
    }

    /// Not every line is meant to show.
    pub fn filtered(&self) -> bool {
        self.card.is_some() || self.kind != 0 || !self.words.is_empty()
    }

    /// The chosen card's lines go away (all, with none chosen).
    pub fn clear(&mut self) {
        let card = self.card.clone();
        self.forget(|l| card.as_ref().is_none_or(|c| *c == l.card));
    }

    fn forget(&mut self, gone: impl Fn(&Line) -> bool) {
        self.lines.retain(|l| !gone(l));
        self.select_none();
        self.filter();
    }

    fn line(&self, seq: u64) -> Option<&Line> {
        self.lines.binary_search_by_key(&seq, |l| l.seq).ok().map(|i| &self.lines[i])
    }

    /// how many lines are shown, and the `i`th of them
    pub fn len(&self) -> usize {
        self.shown.len()
    }
    pub fn at(&self, i: usize) -> Option<&Line> {
        self.line(*self.shown.get(i)?)
    }

    fn place(&self, seq: Option<u64>) -> Option<usize> {
        self.shown.binary_search(&seq?).ok()
    }

    /// where the longest line shown is, and the one the keys are on
    pub fn longest(&self) -> Option<usize> {
        self.place(self.longest.map(|l| l.0))
    }
    pub fn cursor(&self) -> Option<usize> {
        self.place(self.cursor)
    }

    // ---- the selection ----

    /// Line `i` is pressed: it alone, the range from the last one pressed, or (`toggle`) one more or less.
    pub fn press(&mut self, i: usize, range: bool, toggle: bool) {
        let Some(&seq) = self.shown.get(i) else { return };
        if range {
            return self.range_to(i);
        }
        if !toggle {
            self.selected = [seq].into();
        } else if !self.selected.remove(&seq) {
            self.selected.insert(seq);
        }
        (self.anchor, self.cursor) = (Some(seq), Some(seq));
    }

    /// Selects from where the range started to line `i` (past the end: to the last).
    pub fn range_to(&mut self, i: usize) {
        let Some(last) = self.len().checked_sub(1) else { return };
        let to = i.min(last);
        let from = self.place(self.anchor).unwrap_or(to);
        self.selected = self.shown.range(from.min(to)..=from.max(to)).copied().collect();
        self.anchor = Some(self.shown[from]);
        self.cursor = Some(self.shown[to]);
    }

    /// A key moves the cursor (`range`: the selection grows with it).
    pub fn go(&mut self, way: Move, range: bool) {
        let Some(last) = self.len().checked_sub(1) else { return };
        let to = match (way, self.cursor()) {
            (Move::Home, _) => 0,
            (Move::End, _) => last,
            // (nothing chosen yet: up starts at the newest line, down at the oldest)
            (Move::Up | Move::PageUp(_), None) => last,
            (Move::Down | Move::PageDown(_), None) => 0,
            (Move::Up, Some(c)) => c.saturating_sub(1),
            (Move::Down, Some(c)) => (c + 1).min(last),
            (Move::PageUp(n), Some(c)) => c.saturating_sub(n.max(1)),
            (Move::PageDown(n), Some(c)) => (c + n.max(1)).min(last),
        };
        self.press(to, range, false);
    }

    pub fn select_all(&mut self) {
        self.selected = self.shown.iter().copied().collect();
        self.anchor = self.shown.front().copied();
    }

    pub fn select_none(&mut self) {
        self.selected.clear();
        (self.anchor, self.cursor) = (None, None);
    }

    /// The selected lines that show (every line shown when none is) as text, and what to say about it. None:
    /// there are none.
    pub fn copy(&self) -> Option<(String, String)> {
        let chosen: Vec<u64> = self.shown.iter().filter(|s| self.selected.contains(s)).copied().collect();
        let text = |seqs: &mut dyn Iterator<Item = u64>| {
            seqs.filter_map(|s| self.line(s)).map(Line::text).collect::<Vec<_>>().join("\n")
        };
        if self.shown.is_empty() {
            None
        } else if chosen.is_empty() {
            Some((text(&mut self.shown.iter().copied()), tr("Copied the visible log to the clipboard.")))
        } else {
            let said = tr("Copied {n} log lines to the clipboard.").replace("{n}", &chosen.len().to_string());
            Some((text(&mut chosen.into_iter()), said))
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn entry(level: &str, id: &str, message: &str) -> Value {
        json!({"time": "12:00:00", "level": level, "message": message, "name": id, "id": id})
    }

    fn logs() -> Logs {
        let mut l = Logs::default();
        l.apply(&json!({"ev": "hello", "cards": [{"id": "a", "name": "Mixed"}], "logs": [
            entry("INFO", "", "Started"), entry("TCP", "a", "1.1.1.1:5 -> Example.com:443"),
            entry("FAIL", "a", "example.org refused"), entry("UDP", "b", "x UDP y")]}));
        l
    }

    fn shown(l: &Logs) -> Vec<u64> {
        l.shown.iter().copied().collect()
    }

    #[test]
    fn the_filters_work_together() {
        let mut l = logs();
        assert_eq!(l.at(1).unwrap().text(), "[12:00:00] TCP   [a] 1.1.1.1:5 -> Example.com:443");
        l.show_card(Some("a".into()));
        assert_eq!(shown(&l), [1, 2]);
        l.show_kind(4);
        assert_eq!(shown(&l), [2]);
        l.show_kind(0);
        l.search(" EXAMPLE.com");
        assert_eq!(shown(&l), [1]);
        // (only a card's connection has a way)
        let ways: Vec<_> = l.lines.iter().map(Line::has_way).collect();
        assert_eq!(ways, [false, true, false, true]);
        // a line that comes is asked too; and a card taken away shows all again
        l.apply(&json!({"ev": "log", "entries": [entry("TCP", "a", "nothing"), entry("TCP", "a", "to example.com")]}));
        assert_eq!(shown(&l), [1, 5]);
        l.search("");
        l.apply(&json!({"ev": "graph", "cards": []}));
        assert!(l.len() == 6 && !l.filtered());
    }

    #[test]
    fn the_oldest_lines_go_and_say_how_many() {
        let mut l = logs();
        l.press(0, false, false);
        let many: Vec<Value> = (0..CAP - 1).map(|i| entry("INFO", "", &format!("line {i}"))).collect();
        assert_eq!(l.apply(&json!({"ev": "log", "entries": many})), Some(3));
        assert_eq!((l.len(), l.at(0).unwrap().seq, l.selected.len()), (CAP, 3, 0));
        assert!(l.longest().is_some());
    }

    #[test]
    fn a_range_grows_and_shrinks_from_where_it_started() {
        let mut l = logs();
        l.press(1, false, false);
        l.press(3, true, false);
        assert_eq!(l.selected, [1, 2, 3].into());
        l.range_to(0);
        assert_eq!(l.selected, [0, 1].into());
        l.press(3, false, true);
        assert_eq!(l.selected, [0, 1, 3].into());
        assert_eq!(l.copy().unwrap().0.lines().count(), 3);
        // what is filtered out is not copied
        l.show_card(Some("a".into()));
        assert_eq!(l.copy().unwrap().0.lines().count(), 1);
    }

    #[test]
    fn the_keys_move_and_extend() {
        let mut l = logs();
        l.go(Move::Up, false);
        assert_eq!(l.cursor(), Some(3));
        l.go(Move::PageUp(2), true);
        assert_eq!((l.cursor(), l.selected.len()), (Some(1), 3));
        l.go(Move::Home, false);
        assert_eq!(l.selected, [0].into());
        l.select_none();
        assert_eq!(l.copy().unwrap().0.lines().count(), 4);
    }

    #[test]
    fn clearing_takes_the_chosen_card_alone() {
        let mut l = logs();
        l.show_card(Some("a".into()));
        l.clear();
        assert!(l.len() == 0 && l.copy().is_none());
        l.show_card(None);
        assert_eq!(shown(&l), [0, 3]);
        l.clear();
        assert_eq!(l.len(), 0);
    }
}
