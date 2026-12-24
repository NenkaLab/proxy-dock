//! What is selected in a text shown as rows (paragraphs, table rows), each of one part or more (a table's cells),
//! pure: a press, a drag, everything, and what of it is copied. Drawn by `ui::select_text`.

use std::{ops::Range, rc::Rc};

use unicode_segmentation::UnicodeSegmentation;

/// A place in the text: its row, the part of it, and how many bytes in.
pub type Place = (usize, usize, usize);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum By {
    #[default]
    Letter,
    Word,
    Part,
}

#[derive(Clone, Default)]
pub struct Selected {
    texts: Rc<Vec<Vec<String>>>,
    /// what was pressed (a word, with two clicks; a whole part, with three), and where the drag went
    from: Option<(Place, Place)>,
    to: Option<(Place, Place)>,
    by: By,
}

impl Selected {
    pub fn new(texts: Vec<Vec<String>>) -> Self {
        Self { texts: Rc::new(texts), ..Default::default() }
    }

    fn text_of(&self, row: usize, part: usize) -> &str {
        self.texts.get(row).and_then(|r| r.get(part)).map_or("", String::as_str)
    }

    /// what is at `p`, as much as is selected at a time
    fn around(&self, p: Place) -> (Place, Place) {
        let (row, part, at) = p;
        let text = self.text_of(row, part);
        let at = text.floor_char_boundary(at);
        let (a, b) = match self.by {
            By::Letter => (at, at),
            By::Part => (0, text.len()),
            By::Word => text
                .split_word_bound_indices()
                .map(|(i, w)| (i, i + w.len()))
                .find(|(_, end)| *end > at)
                .unwrap_or((at, at)),
        };
        ((row, part, a), (row, part, b))
    }

    /// A press at `p`, the `clicks`th in a row; `on`: the selection goes on to there instead.
    pub fn press(&mut self, p: Place, clicks: usize, on: bool) {
        if on && self.from.is_some() {
            return self.drag(p);
        }
        self.by = match clicks {
            0 | 1 => By::Letter,
            2 => By::Word,
            _ => By::Part,
        };
        self.from = Some(self.around(p));
        self.to = self.from;
    }

    pub fn drag(&mut self, p: Place) {
        if self.from.is_some() {
            self.to = Some(self.around(p));
        }
    }

    pub fn all(&mut self) {
        let Some(row) = self.texts.len().checked_sub(1) else { return };
        let part = self.texts[row].len().saturating_sub(1);
        self.by = By::Letter;
        self.from = Some(((0, 0, 0), (0, 0, 0)));
        self.to = Some(self.around((row, part, usize::MAX)));
    }

    pub fn none(&mut self) {
        (self.from, self.to) = (None, None);
    }

    fn ends(&self) -> Option<(Place, Place)> {
        let (from, to) = (self.from?, self.to?);
        let ends = (from.0.min(to.0), from.1.max(to.1));
        (ends.0 < ends.1).then_some(ends)
    }

    pub fn is_empty(&self) -> bool {
        self.ends().is_none()
    }

    /// What of a part is selected.
    pub fn range(&self, row: usize, part: usize) -> Option<Range<usize>> {
        let (a, b) = self.ends()?;
        let (here, len) = ((row, part), self.text_of(row, part).len());
        if here < (a.0, a.1) || here > (b.0, b.1) {
            return None;
        }
        let start = if here == (a.0, a.1) { a.2 } else { 0 };
        let end = if here == (b.0, b.1) { b.2 } else { len };
        (start < end).then_some(start..end)
    }

    /// The selection as text: a line for each row, tabs between a row's parts.
    pub fn copy(&self) -> Option<String> {
        let (a, b) = self.ends()?;
        let row = |r: usize| {
            let first = if r == a.0 { a.1 } else { 0 };
            let last = if r == b.0 { b.1 } else { self.texts[r].len().saturating_sub(1) };
            let part = |p: usize| self.range(r, p).map_or("", |x| &self.text_of(r, p)[x]);
            (first..=last).map(part).collect::<Vec<_>>().join("\t")
        };
        Some((a.0..=b.0).map(row).collect::<Vec<_>>().join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text() -> Selected {
        let rows: [&[&str]; 4] = [&["Hello big world"], &[""], &["name", "값 하나"], &["end"]];
        Selected::new(rows.iter().map(|r| r.iter().map(|t| t.to_string()).collect()).collect())
    }

    #[test]
    fn a_drag_selects_across_rows_either_way() {
        let mut s = text();
        s.press((0, 0, 6), 1, false);
        assert!(s.is_empty() && s.copy().is_none());
        s.drag((2, 1, 3));
        assert_eq!(s.copy().unwrap(), "big world\n\nname\t값");
        assert_eq!((s.range(0, 0), s.range(1, 0), s.range(2, 0), s.range(3, 0)), (Some(6..15), None, Some(0..4), None));
        // (inside a letter: before it)
        s.drag((2, 1, 2));
        assert_eq!(s.copy().unwrap(), "big world\n\nname\t");
        s.drag((0, 0, 0));
        assert_eq!(s.copy().unwrap(), "Hello ");
        // Shift and a press go on from the start
        s.press((0, 0, 9), 1, true);
        assert_eq!(s.copy().unwrap(), "big");
    }

    #[test]
    fn two_clicks_take_words_and_three_a_part() {
        let mut s = text();
        s.press((0, 0, 7), 2, false);
        assert_eq!(s.copy().unwrap(), "big");
        s.drag((0, 0, 12));
        assert_eq!(s.copy().unwrap(), "big world");
        // (backwards the word pressed stays)
        s.drag((0, 0, 2));
        assert_eq!(s.copy().unwrap(), "Hello big");
        s.press((2, 1, 0), 3, false);
        assert_eq!(s.copy().unwrap(), "값 하나");
    }

    #[test]
    fn everything_and_nothing() {
        let mut s = text();
        s.all();
        assert_eq!(s.copy().unwrap(), "Hello big world\n\nname\t값 하나\nend");
        s.none();
        assert!(s.is_empty());
        let mut none = Selected::default();
        none.all();
        none.press((3, 1, 9), 2, false);
        assert!(none.is_empty());
    }
}
