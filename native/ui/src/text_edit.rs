//! The editing model behind the text field and the text area: content, selection, the IME's composing (marked) range, and
//! the UTF-8 ↔ UTF-16 offsets the platform input APIs speak. Pure (no GPUI), so it is tested on its own.
//! Based on GPUI's `examples/input.rs` (Apache-2.0, Zed Industries).

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug, Default)]
pub struct EditState {
    pub text: String,
    /// UTF-8 byte range; empty = a caret
    pub selected: Range<usize>,
    /// the caret is at `selected.start` (selection made leftwards)
    pub reversed: bool,
    /// UTF-8 byte range of the text the IME is still composing (e.g. a Hangul syllable being typed)
    pub marked: Option<Range<usize>>,
}

impl EditState {
    pub fn caret(&self) -> usize {
        if self.reversed { self.selected.start } else { self.selected.end }
    }

    pub fn move_to(&mut self, offset: usize) {
        let o = offset.min(self.text.len());
        self.selected = o..o;
        self.reversed = false;
    }

    pub fn select_to(&mut self, offset: usize) {
        let o = offset.min(self.text.len());
        if self.reversed {
            self.selected.start = o;
        } else {
            self.selected.end = o;
        }
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
    }

    pub fn select_range(&mut self, range: Range<usize>) {
        self.selected = range;
        self.reversed = false;
    }

    /// The word at `offset` (or the spaces or the sign there), as a double click takes it.
    pub fn word_at(&self, offset: usize) -> Range<usize> {
        let of = |(i, w): (usize, &str)| i..i + w.len();
        let line = self.line_start(offset)..self.line_end(offset);
        let words = || self.text[line.clone()].split_word_bound_indices().map(|(i, w)| of((line.start + i, w)));
        // (past the line's last letter: its last word)
        words().find(|r| r.contains(&offset)).or(words().next_back()).unwrap_or(line.clone())
    }

    pub fn select_all(&mut self) {
        self.selected = 0..self.text.len();
        self.reversed = false;
    }

    pub fn prev_boundary(&self, offset: usize) -> usize {
        self.text.grapheme_indices(true).rev().find_map(|(i, _)| (i < offset).then_some(i)).unwrap_or(0)
    }

    pub fn next_boundary(&self, offset: usize) -> usize {
        self.text.grapheme_indices(true).find_map(|(i, _)| (i > offset).then_some(i)).unwrap_or(self.text.len())
    }

    /// Where the line (paragraph: between line breaks) holding `offset` starts.
    pub fn line_start(&self, offset: usize) -> usize {
        self.text[..offset.min(self.text.len())].rfind('\n').map_or(0, |i| i + 1)
    }

    /// Where the line holding `offset` ends (before its line break).
    pub fn line_end(&self, offset: usize) -> usize {
        let o = offset.min(self.text.len());
        self.text[o..].find('\n').map_or(self.text.len(), |i| o + i)
    }

    /// Start of the word left of `offset` (Ctrl+Left).
    pub fn prev_word(&self, offset: usize) -> usize {
        self.text.unicode_word_indices().map(|(i, _)| i).rfind(|&i| i < offset).unwrap_or(0)
    }

    /// End of the word right of `offset` (Ctrl+Right).
    pub fn next_word(&self, offset: usize) -> usize {
        self.text.unicode_word_indices().map(|(i, w)| i + w.len()).find(|&end| end > offset).unwrap_or(self.text.len())
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selected.clone()]
    }

    /// Replaces `range` (or the composing text, or the selection) with committed text.
    pub fn replace(&mut self, range: Option<Range<usize>>, new: &str) {
        let r = range.or(self.marked.clone()).unwrap_or(self.selected.clone());
        self.text.replace_range(r.clone(), new);
        let caret = r.start + new.len();
        self.selected = caret..caret;
        self.reversed = false;
        self.marked = None;
    }

    /// Replaces like [`Self::replace`] but keeps the new text marked as still composing; `sel` is the selection
    /// inside the new text in UTF-16 units, as the IME gives it.
    pub fn replace_and_mark(&mut self, range: Option<Range<usize>>, new: &str, sel: Option<Range<usize>>) {
        let r = range.or(self.marked.clone()).unwrap_or(self.selected.clone());
        self.text.replace_range(r.clone(), new);
        self.marked = (!new.is_empty()).then(|| r.start..r.start + new.len());
        let start16 = self.offset_to_utf16(r.start);
        let len16 = new.encode_utf16().count();
        self.selected = match sel {
            Some(s) => {
                self.utf16_to_offset(start16 + s.start.min(len16))..self.utf16_to_offset(start16 + s.end.min(len16))
            }
            None => r.start + new.len()..r.start + new.len(),
        };
        self.reversed = false;
    }

    pub fn offset_to_utf16(&self, offset: usize) -> usize {
        self.text[..offset.min(self.text.len())].encode_utf16().count()
    }

    pub fn utf16_to_offset(&self, offset16: usize) -> usize {
        let mut n16 = 0;
        for (i, ch) in self.text.char_indices() {
            if n16 >= offset16 {
                return i;
            }
            n16 += ch.len_utf16();
        }
        self.text.len()
    }

    pub fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(r.start)..self.offset_to_utf16(r.end)
    }

    pub fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.utf16_to_offset(r.start)..self.utf16_to_offset(r.end)
    }
}

/// A masked field's dot (one per character, so the caret moves as over the real text).
pub const MASK: char = '•';

impl EditState {
    /// the text as a masked field shows it
    pub fn masked(&self) -> String {
        std::iter::repeat_n(MASK, self.text.chars().count()).collect()
    }

    /// an offset in the text -> the same place in `masked()`
    pub fn masked_at(&self, offset: usize) -> usize {
        self.text[..offset.min(self.text.len())].chars().count() * MASK.len_utf8()
    }

    /// a place in `masked()` -> the offset in the text (a character boundary)
    pub fn unmasked(&self, offset: usize) -> usize {
        let n = offset / MASK.len_utf8();
        self.text.char_indices().nth(n).map_or(self.text.len(), |(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(text: &str) -> EditState {
        let mut s = EditState { text: text.into(), ..Default::default() };
        s.move_to(text.len());
        s
    }

    #[test]
    fn lines_start_and_end_at_line_breaks() {
        let s = state("ab\n가나\n\nz");
        assert_eq!((s.line_start(1), s.line_end(1)), (0, 2));
        // (가나: bytes 3..9)
        assert_eq!((s.line_start(6), s.line_end(6)), (3, 9));
        assert_eq!((s.line_start(10), s.line_end(10)), (10, 10));
        assert_eq!((s.line_start(99), s.line_end(11)), (11, 12));
    }

    #[test]
    fn hangul_composition_replaces_the_marked_syllable() {
        // typing 한 with a Korean IME: ㅎ → 하 → 한, then committed
        let mut s = state("");
        s.replace_and_mark(None, "ㅎ", None);
        s.replace_and_mark(None, "하", None);
        s.replace_and_mark(None, "한", None);
        assert_eq!(s.text, "한");
        assert_eq!(s.marked, Some(0.."한".len()));
        s.replace(None, "한");
        assert_eq!(s.text, "한");
        assert_eq!(s.marked, None);
        assert_eq!(s.caret(), "한".len());
    }

    #[test]
    fn utf16_offsets_round_trip_with_astral_characters() {
        let s = state("a한😀b");
        assert_eq!(s.offset_to_utf16(s.text.len()), 1 + 1 + 2 + 1);
        for i in [0, 1, 4, 8, 9] {
            assert_eq!(s.utf16_to_offset(s.offset_to_utf16(i)), i);
        }
    }

    #[test]
    fn backspace_boundary_is_a_whole_grapheme() {
        let s = state("e\u{301}👍🏽");
        let end = s.text.len();
        let prev = s.prev_boundary(end);
        assert_eq!(&s.text[prev..], "👍🏽");
        assert_eq!(s.prev_boundary(prev), 0);
    }

    #[test]
    fn selecting_leftwards_flips_the_range() {
        let mut s = state("hello");
        s.move_to(3);
        s.select_to(1);
        assert_eq!(s.selected, 1..3);
        assert!(s.reversed);
        assert_eq!(s.caret(), 1);
        s.select_to(5);
        assert_eq!(s.selected, 3..5);
        assert!(!s.reversed);
    }

    #[test]
    fn words_jump_over_spaces() {
        let s = state("프록시 서버 연결");
        assert_eq!(s.prev_word(s.text.len()), "프록시 서버 ".len());
        assert_eq!(s.next_word(0), "프록시".len());
    }

    #[test]
    fn a_word_is_taken_whole() {
        let s = state("proxy.example 서버, x\n\nend");
        let at = |i: usize| s.text[s.word_at(i)].to_string();
        assert_eq!(at(s.text.find("서버").unwrap() + 3), "서버");
        assert_eq!([at(s.text.find(',').unwrap()), at(s.text.find(" x").unwrap())], [",", " "]);
        // (at the end of a line: the word before it; on an empty one nothing)
        assert_eq!(at(s.text.find('\n').unwrap()), "x");
        assert_eq!(at(s.text.find("\n\n").unwrap() + 1), "");
        assert_eq!(at(s.text.len()), "end");
    }

    #[test]
    fn masked_offsets_follow_the_characters() {
        let e = EditState { text: "a한b".into(), ..Default::default() };
        assert_eq!(e.masked(), "•••");
        // (한 is 3 bytes: offsets 0, 1, 4, 5)
        assert_eq!([0, 1, 4, 5].map(|o| e.masked_at(o)), [0, 3, 6, 9]);
        assert_eq!([0, 3, 6, 9, 99].map(|m| e.unmasked(m)), [0, 1, 4, 5, 5]);
    }
}
