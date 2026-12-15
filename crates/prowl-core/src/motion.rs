//! Cursor motions over a rope, in char indices. Columns count chars.
//! shortcut: a "\r\n" counts as two chars and the cursor can sit between them; handle CRLF properly when it matters.

use ropey::Rope;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    BufferStart,
    BufferEnd,
    PageUp,
    PageDown,
}

/// Length of line `l` without its line break.
pub fn line_len(rope: &Rope, l: usize) -> usize {
    let line = rope.line(l);
    let n = line.len_chars();
    let nl = match (n > 0).then(|| line.char(n - 1)) {
        Some('\n') => 1 + (n > 1 && line.char(n - 2) == '\r') as usize,
        _ => 0,
    };
    n - nl
}

pub fn line_col(rope: &Rope, i: usize) -> (usize, usize) {
    let l = rope.char_to_line(i);
    (l, i - rope.line_to_char(l))
}

fn class(c: char) -> u8 {
    if c.is_whitespace() { 0 } else if c.is_alphanumeric() || c == '_' { 1 } else { 2 }
}

/// Moves `head`. `want_col` is the column kept across vertical moves; returns the new head and want_col.
pub fn apply(rope: &Rope, head: usize, want_col: Option<usize>, m: Motion, page: usize) -> (usize, Option<usize>) {
    let len = rope.len_chars();
    let (line, col) = line_col(rope, head);
    let last = rope.len_lines() - 1;
    let vertical = |to: usize| {
        let c = want_col.unwrap_or(col);
        (rope.line_to_char(to) + c.min(line_len(rope, to)), Some(c))
    };
    match m {
        Motion::Left => (head.saturating_sub(1), None),
        Motion::Right => ((head + 1).min(len), None),
        Motion::Up => vertical(line.saturating_sub(1)),
        Motion::Down => vertical((line + 1).min(last)),
        Motion::PageUp => vertical(line.saturating_sub(page)),
        Motion::PageDown => vertical((line + page).min(last)),
        Motion::LineStart => {
            // Smart home: first non-blank, or column 0 if already there.
            let start = rope.line_to_char(line);
            let indent = rope.line(line).chars().take(line_len(rope, line)).take_while(|c| *c == ' ' || *c == '\t').count();
            (if col == indent { start } else { start + indent }, None)
        }
        Motion::LineEnd => (rope.line_to_char(line) + line_len(rope, line), None),
        Motion::BufferStart => (0, None),
        Motion::BufferEnd => (len, None),
        Motion::WordRight => {
            let mut i = head;
            if i < len {
                let k = class(rope.char(i));
                while i < len && class(rope.char(i)) == k {
                    i += 1;
                }
                while i < len && class(rope.char(i)) == 0 && rope.char(i) != '\n' {
                    i += 1;
                }
            }
            (i, None)
        }
        Motion::WordLeft => {
            let mut i = head;
            while i > 0 && class(rope.char(i - 1)) == 0 && rope.char(i - 1) != '\n' {
                i -= 1;
            }
            if i > 0 {
                let k = class(rope.char(i - 1));
                while i > 0 && class(rope.char(i - 1)) == k && rope.char(i - 1) != '\n' {
                    i -= 1;
                }
            }
            (i, None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Motion::*;

    #[test]
    fn vertical_keeps_column() {
        let r = Rope::from_str("abcdef\nab\nabcdef\r\nx");
        let (i, w) = apply(&r, 5, None, Down, 1);
        assert_eq!((line_col(&r, i), w), ((1, 2), Some(5)));
        let (i, w) = apply(&r, i, w, Down, 1);
        assert_eq!(line_col(&r, i), (2, 5));
        assert_eq!(line_len(&r, 2), 6, "CRLF not counted");
        let (i, _) = apply(&r, i, w, PageDown, 10);
        assert_eq!(line_col(&r, i), (3, 1));
        assert_eq!(apply(&r, 0, None, Up, 1).0, 0);
    }

    #[test]
    fn words_and_line_edges() {
        let r = Rope::from_str("    let foo_bar = 1;\n");
        assert_eq!(apply(&r, 4, None, WordRight, 1).0, 8);
        assert_eq!(apply(&r, 8, None, WordRight, 1).0, 16);
        assert_eq!(apply(&r, 16, None, WordLeft, 1).0, 8);
        assert_eq!(apply(&r, 10, None, LineStart, 1).0, 4);
        assert_eq!(apply(&r, 4, None, LineStart, 1).0, 0);
        assert_eq!(apply(&r, 0, None, LineEnd, 1).0, 20);
        assert_eq!(apply(&r, 20, None, Right, 1).0, 21);
        assert_eq!(apply(&r, 21, None, Right, 1).0, 21);
    }
}
