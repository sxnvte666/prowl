//! Line wrapping in text buffers (option `text.wrap`, on by default): a line longer than the view
//! continues on the rows below, broken after a space when it can (word wrap), else anywhere.
//! Lines are measured in cells of the monospace font; the renderer tells each buffer how many
//! fit (`Buffer::wrap`). Screen rows (`srow`) count the wrapped rows; the folds' rows (`row_of`)
//! count lines, so `j`/`k` keep moving by lines and `gj`/`gk` by screen rows.

use crate::buffer::Buffer;

/// Spaces a tab takes, as the renderer draws it.
const TAB: usize = 4;

/// Cells a char takes: two for wide (East Asian, emoji) ones.
// shortcut: wide chars by Unicode block ranges, not the full East Asian Width table; use the unicode-width crate if some script wraps wrong.
fn cells(c: char, col: usize) -> usize {
    match c as u32 {
        0x09 => TAB - col % TAB,
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// The rows of a line's `text` (no line break) at `cols` cells: each one's byte range. `cols` 0:
/// one row. A row breaks after its last space when it has one, else before the char that does
/// not fit; a row always takes at least one char.
pub fn rows(text: &str, cols: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut start = 0;
    std::iter::from_fn(move || {
        if start > text.len() || start == text.len() && start > 0 {
            return None;
        }
        if cols == 0 {
            start = text.len() + 1;
            return Some((0, text.len()));
        }
        let (mut col, mut space, mut end) = (0, None, text.len());
        for (i, c) in text[start..].char_indices().map(|(i, c)| (start + i, c)) {
            let w = cells(c, col);
            if col + w > cols && i > start {
                end = space.filter(|&s| s > start).unwrap_or(i);
                break;
            }
            col += w;
            if c == ' ' {
                space = Some(i + 1);
            }
        }
        let row = (start, end);
        start = if end == text.len() { text.len() + 1 } else { end };
        Some(row)
    })
}

/// Wrapped rows per line, for a buffer version and width.
#[derive(Default)]
pub struct Cache {
    key: (u64, usize),
    counts: Vec<u32>,
    /// Rows before each line (and the total last), with no fold closed.
    before: Vec<u32>,
}

impl Buffer {
    /// Rows each line takes at the current width (cached until the text or the width changes).
    // shortcut: every line is measured again after each edit; measure only the edited lines if huge files lag.
    fn counts(&self) -> std::cell::Ref<'_, Cache> {
        let cols = self.wrap.get();
        if self.wraps.borrow().key != (self.version, cols) {
            let mut c = self.wraps.borrow_mut();
            c.key = (self.version, cols);
            c.counts.clear();
            let mut s = String::new();
            for line in self.rope.lines() {
                s.clear();
                s.extend(line.chunks());
                let t = s.trim_end_matches(['\n', '\r']);
                c.counts.push(rows(t, cols).count().max(1) as u32);
            }
            let mut at = 0;
            c.before.clear();
            for i in 0..c.counts.len() {
                c.before.push(at);
                at += c.counts[i];
            }
            c.before.push(at);
        }
        self.wraps.borrow()
    }

    /// Screen rows `line` takes (a closed fold: one).
    pub fn line_rows(&self, line: usize) -> usize {
        if self.wrap.get() == 0 || self.closed_at(line).is_some() {
            return 1;
        }
        self.counts().counts.get(line).map_or(1, |&n| n as usize)
    }

    /// The screen row `line` starts on.
    pub fn srow_of(&self, line: usize) -> usize {
        if self.wrap.get() == 0 {
            return self.row_of(line);
        }
        if self.folds.is_empty() {
            let c = self.counts();
            return c.before[line.min(c.before.len() - 1)] as usize;
        }
        let first = self.line_of(self.row_of(line)); // a hidden line counts as its fold
        self.shown_lines(0).take_while(|&l| l < first).map(|l| self.line_rows(l)).sum()
    }

    /// The line on screen row `srow`, and which of its rows it is (past the end: the last row).
    pub fn sline_of(&self, srow: usize) -> (usize, usize) {
        if self.wrap.get() == 0 {
            return (self.line_of(srow).min(self.rope.len_lines() - 1), 0);
        }
        if self.folds.is_empty() {
            let c = self.counts();
            let l = c.before.partition_point(|&b| b as usize <= srow).saturating_sub(1).min(c.counts.len() - 1);
            return (l, (srow - c.before[l] as usize).min(c.counts[l] as usize - 1));
        }
        let mut at = 0;
        let mut last = (0, 0);
        for l in self.shown_lines(0) {
            let n = self.line_rows(l);
            if srow < at + n {
                return (l, srow - at);
            }
            at += n;
            last = (l, n - 1);
        }
        last
    }

    /// The screen row of char `c` (its line's row, plus the wrapped row it falls on).
    pub fn srow_at(&self, c: usize) -> usize {
        let line = self.rope.char_to_line(c);
        let rows = self.line_rows(line);
        let mut seg = 0;
        if rows > 1 {
            let text: String = self.rope.line(line).chunks().collect();
            let byte = self.rope.char_to_byte(c) - self.rope.line_to_byte(line);
            seg = crate::wrap::rows(text.trim_end_matches(['\n', '\r']), self.wrap.get()).take_while(|r| r.1 <= byte && r.1 != r.0).count().min(rows - 1);
        }
        self.srow_of(line) + seg
    }
}

impl crate::editor::Editor {
    /// `gj` / `gk`: the cursor to the screen row below (above), at the same cell column as near as
    /// the row allows; Visual mode keeps its anchor.
    fn screen_row(&mut self, down: bool) {
        let b = self.buf();
        let head = self.view().sel.head;
        let (rope, cols) = (&b.rope, b.wrap.get());
        let text = |l: usize| -> String { rope.line(l).chunks().collect::<String>().trim_end_matches(['\n', '\r']).to_string() };
        let line = rope.char_to_line(head);
        let t = text(line);
        let byte = rope.char_to_byte(head) - rope.line_to_byte(line);
        let (start, _) = rows(&t, cols).filter(|r| r.0 <= byte).last().unwrap_or((0, 0));
        let col = t[start..byte].chars().count();
        let row = b.srow_at(head);
        let last = { let l = crate::motion::last_line(rope); b.srow_of(l) + b.line_rows(l) - 1 };
        if (down && row >= last) || (!down && row == 0) {
            return;
        }
        let (l2, seg) = b.sline_of(if down { row + 1 } else { row - 1 });
        let t2 = text(l2);
        let (a, e) = rows(&t2, cols).nth(seg).unwrap_or((0, t2.len()));
        let chars = t2[a..e].chars().count();
        // Not past the row's end; a row that wraps ends before its last char's successor.
        let max = if e < t2.len() { chars.saturating_sub(1) } else { chars.saturating_sub(self.normal_end()) };
        let c = rope.byte_to_char(rope.line_to_byte(l2) + a) + col.min(max);
        let anchor = self.view().sel.anchor;
        let visual = matches!(self.vim.mode, crate::modal::Mode::Visual | crate::modal::Mode::VisualLine);
        self.set_sel(crate::buffer::Sel { anchor: if visual { anchor } else { c }, head: c });
    }

    /// 1 in Normal mode (the cursor sits on the last char, not after it), else 0.
    fn normal_end(&self) -> usize {
        (self.vim.mode == crate::modal::Mode::Normal) as usize
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[("cursor.row_down", |e| e.screen_row(true)), ("cursor.row_up", |e| e.screen_row(false))];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_wrap() {
        fn rows(t: &str, cols: usize) -> Vec<&str> {
            super::rows(t, cols).map(|(a, b)| &t[a..b]).collect()
        }
        assert_eq!(rows("the quick brown fox", 10), ["the quick ", "brown fox"]);
        assert_eq!(rows("abcdefghij", 4), ["abcd", "efgh", "ij"], "no space: anywhere");
        assert_eq!(rows("short", 10), ["short"]);
        assert_eq!(rows("", 10), [""]);
        assert_eq!(rows("日本語のテキスト", 6), ["日本語", "のテキ", "スト"], "wide chars take two cells");
        assert_eq!(rows("a long line", 0), ["a long line"]);
    }

    #[test]
    fn screen_rows() {
        let b = Buffer::new("one two three four\nx\nfive six\n", None);
        b.wrap.set(14);
        assert_eq!((b.line_rows(0), b.line_rows(1)), (2, 1));
        assert_eq!((b.srow_of(1), b.srow_of(2)), (2, 3));
        assert_eq!(b.sline_of(1), (0, 1));
        assert_eq!(b.sline_of(3), (2, 0));
        assert_eq!(b.srow_at(b.rope.line_to_char(0) + 14), 1, "`four` is on the second row");
        assert_eq!(b.sline_of(99), (3, 0), "past the end: the last row");
        let mut b = b;
        b.folds = vec![(0, 1)]; // a closed fold is one row
        assert_eq!((b.srow_of(2), b.sline_of(1)), (1, (2, 0)));
        b.folds.clear();
        b.wrap.set(0);
        assert_eq!(b.srow_of(2), 2);
        assert_eq!(Buffer::new("", None).sline_of(16), (0, 0), "a row past the end (an emptier buffer shown in a scrolled view): the last line");
    }

    #[test]
    fn gj_gk_move_by_screen_rows() {
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let mut e = crate::editor::Editor::new(vec![Buffer::new("one two three four\nx\n", None)], Box::new(NoClip));
        e.buf().wrap.set(14);
        e.set_sel(crate::buffer::Sel::at(1));
        for k in ["g", "j"] {
            e.key(k, None);
        }
        assert_eq!(e.view().sel.head, 15, "`four`, same column");
        for k in ["g", "j"] {
            e.key(k, None);
        }
        assert_eq!(e.view().sel.head, 19, "line `x`: its only char");
        for k in ["g", "k", "g", "k"] {
            e.key(k, None);
        }
        assert_eq!(e.view().sel.head, 0);
        e.key("j", None);
        assert_eq!(e.view().sel.head, 19, "j moves by lines");
    }
}
