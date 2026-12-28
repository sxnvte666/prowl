//! Cursor motions over a rope, in char indices. Columns count chars.
//! CRLF files are edited as LF (see `Buffer::open`); only files with mixed line endings keep "\r".
//! shortcut: in those, a "\r\n" counts as two chars and the cursor can sit between them; fine while mixed files are rare.

use ropey::Rope;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordEnd,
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

/// Past the end of the word at or after `i`, blanks before it skipped.
pub fn past_word(rope: &Rope, mut i: usize) -> usize {
    let at = |i: usize| rope.get_char(i).map(class);
    while at(i) == Some(0) {
        i += 1;
    }
    let k = at(i);
    while k.is_some() && at(i) == k {
        i += 1;
    }
    i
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
        Motion::WordEnd => (past_word(rope, head), None),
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

/// Vim word class: blank, keyword, punctuation. A WORD (`big`) is any run of non-blanks.
fn vclass(c: char, big: bool) -> u8 {
    if c.is_whitespace() { 0 } else if big { 1 } else { class(c) }
}

/// Last line a Vim motion may land on: the empty "line" after a final newline is not a line.
pub fn last_line(rope: &Rope) -> usize {
    let n = rope.len_lines() - 1;
    if n > 0 && line_len(rope, n) == 0 && rope.line(n).len_chars() == 0 { n - 1 } else { n }
}

pub fn first_non_blank(rope: &Rope, line: usize) -> usize {
    let start = rope.line_to_char(line);
    start + rope.line(line).chars().take(line_len(rope, line)).take_while(|c| *c == ' ' || *c == '\t').count()
}

/// `w`: start of the next word; an empty line counts as a word.
pub fn word_next(rope: &Rope, mut i: usize, big: bool) -> usize {
    let len = rope.len_chars();
    if i >= len {
        return len;
    }
    let k = vclass(rope.char(i), big);
    if k != 0 {
        while i < len && vclass(rope.char(i), big) == k {
            i += 1;
        }
    }
    while i < len && vclass(rope.char(i), big) == 0 {
        i += 1;
        if rope.char(i - 1) == '\n' && i < len && rope.char(i) == '\n' {
            break;
        }
    }
    i
}

/// `e`: end of the current or next word (inclusive position).
pub fn word_end(rope: &Rope, i: usize, big: bool) -> usize {
    let len = rope.len_chars();
    let mut i = i + 1;
    while i < len && vclass(rope.char(i), big) == 0 {
        i += 1;
    }
    if i >= len {
        return len.saturating_sub(1);
    }
    let k = vclass(rope.char(i), big);
    while i + 1 < len && vclass(rope.char(i + 1), big) == k {
        i += 1;
    }
    i
}

/// Where `cw` ends: as `e`, but the last char of a word is its own end.
pub fn change_end(rope: &Rope, i: usize, big: bool) -> usize {
    if rope.get_char(i + 1).is_none_or(|c| vclass(c, big) != vclass(rope.char(i), big)) { i } else { word_end(rope, i, big) }
}

/// `ge`: end of the previous word; an empty line counts as a word.
pub fn word_end_prev(rope: &Rope, i: usize, big: bool) -> usize {
    let at = |i: usize| vclass(rope.char(i), big);
    let mut i = i.min(rope.len_chars().saturating_sub(1));
    let k = if rope.len_chars() == 0 { 0 } else { at(i) };
    if k != 0 {
        while i > 0 && at(i) == k {
            i -= 1;
        }
    } else {
        i = i.saturating_sub(1);
    }
    while i > 0 && at(i) == 0 && !(rope.char(i) == '\n' && rope.char(i - 1) == '\n') {
        i -= 1;
    }
    i
}

/// `b`: start of the current or previous word; an empty line counts as a word.
pub fn word_prev(rope: &Rope, i: usize, big: bool) -> usize {
    if i == 0 {
        return 0;
    }
    let mut i = i - 1;
    while i > 0 && vclass(rope.char(i), big) == 0 {
        if rope.char(i) == '\n' && rope.char(i - 1) == '\n' {
            return i;
        }
        i -= 1;
    }
    let k = vclass(rope.char(i), big);
    while i > 0 && vclass(rope.char(i - 1), big) == k {
        i -= 1;
    }
    i
}

/// `}` / `{`: the next or previous blank line after the current block.
pub fn paragraph(rope: &Rope, i: usize, forward: bool) -> usize {
    let blank = |l: usize| rope.line(l).chars().take(line_len(rope, l)).all(char::is_whitespace);
    let (last, mut l) = (last_line(rope), rope.char_to_line(i));
    if forward {
        while l < last && blank(l) {
            l += 1;
        }
        while l < last && !blank(l) {
            l += 1;
        }
        if l == last && !blank(l) { rope.len_chars() } else { rope.line_to_char(l) }
    } else {
        while l > 0 && blank(l) {
            l -= 1;
        }
        while l > 0 && !blank(l) {
            l -= 1;
        }
        rope.line_to_char(l)
    }
}

/// `f`/`t` (forward) and `F`/`T`: the `n`th `c` on the current line; `till` stops one short.
pub fn find(rope: &Rope, i: usize, c: char, forward: bool, till: bool, n: usize) -> Option<usize> {
    let (line, _) = line_col(rope, i);
    let (start, end) = (rope.line_to_char(line), rope.line_to_char(line) + line_len(rope, line));
    let mut hits = 0;
    if forward {
        for j in (i + 1).min(end)..end {
            if rope.char(j) == c {
                hits += 1;
                if hits == n {
                    return Some(if till { j - 1 } else { j });
                }
            }
        }
    } else {
        for j in (start..i.max(start)).rev() {
            if rope.char(j) == c {
                hits += 1;
                if hits == n {
                    return Some(if till { j + 1 } else { j });
                }
            }
        }
    }
    None
}

/// `%`: from the first bracket at or after `i` on its line, the bracket that matches it.
pub fn match_pair(rope: &Rope, i: usize) -> Option<usize> {
    const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
    let (line, _) = line_col(rope, i);
    let end = rope.line_to_char(line) + line_len(rope, line);
    let at = (i..end).find(|&j| PAIRS.iter().any(|&(o, c)| rope.char(j) == o || rope.char(j) == c))?;
    let ch = rope.char(at);
    let &(open, close) = PAIRS.iter().find(|&&(o, c)| ch == o || ch == c)?;
    let r = pair_object(rope, if ch == open { at + 1 } else { at }, open, close, true)?;
    Some(if ch == open { r.end - 1 } else { r.start })
}

/// `iw` / `aw`, `n` of them: runs of same-class chars from the one at `i` on, on its line. `around`
/// takes a word with the blanks after it (else before it), or from blanks on, them with the word after.
pub fn word_object(rope: &Rope, i: usize, around: bool, big: bool, n: usize) -> Option<std::ops::Range<usize>> {
    let (line, _) = line_col(rope, i);
    let (start, end) = (rope.line_to_char(line), rope.line_to_char(line) + line_len(rope, line));
    if i >= end {
        return None;
    }
    Some(runs(start, end, i, around, n, |i| vclass(rope.char(i), big)))
}

/// `ip` / `ap`, `n` of them: lines `a..b`, a paragraph being lines with text or the blank ones between.
pub fn paragraph_object(rope: &Rope, line: usize, around: bool, n: usize) -> Option<std::ops::Range<usize>> {
    let end = last_line(rope) + 1;
    let text = |l: usize| rope.line(l).chars().any(|c| !c.is_whitespace()) as u8;
    (line < end).then(|| runs(0, end, line, around, n, text))
}

/// Runs of items of the same class (0: blank) from the one at `i` on, within `start..end`.
fn runs(start: usize, end: usize, i: usize, around: bool, n: usize, at: impl Fn(usize) -> u8) -> std::ops::Range<usize> {
    let run = |mut b: usize| {
        let k = (b < end).then(|| at(b));
        while b < end && Some(at(b)) == k {
            b += 1;
        }
        b
    };
    let k = at(i);
    let mut a = i;
    while a > start && at(a - 1) == k {
        a -= 1;
    }
    let mut b = i;
    let mut blanks = false; // taken after the last word
    for _ in 0..n {
        if b >= end {
            break;
        }
        b = run(b);
        if around {
            blanks = k == 0 || (b < end && at(b) == 0);
            if blanks {
                b = run(b);
            }
        }
    }
    if around && !blanks {
        while a > start && at(a - 1) == 0 {
            a -= 1;
        }
    }
    a..b
}

/// `i(` / `a(` and friends: the innermost `open`..`close` pair around `i`, across lines. When `i`
/// is not inside one, the next pair that opens later on the cursor's line (as `i"` does).
pub fn pair_object(rope: &Rope, i: usize, open: char, close: char, around: bool) -> Option<std::ops::Range<usize>> {
    enclosing_pair(rope, i, open, close, around).or_else(|| {
        let (line, _) = line_col(rope, i);
        let end = rope.line_to_char(line) + line_len(rope, line);
        let next = (i..end).find(|&j| rope.char(j) == open)?;
        enclosing_pair(rope, next, open, close, around)
    })
}

/// The pair around the pair `p` (its brackets included).
pub fn pair_around(rope: &Rope, p: &std::ops::Range<usize>, open: char, close: char) -> Option<std::ops::Range<usize>> {
    let mut i = p.start;
    loop {
        // From a closing bracket this finds the pair it closes, which is beside `p`: go on before it.
        let q = enclosing_pair(rope, i.checked_sub(1)?, open, close, true)?;
        if q.end >= p.end {
            return Some(q);
        }
        i = q.start;
    }
}

fn enclosing_pair(rope: &Rope, i: usize, open: char, close: char, around: bool) -> Option<std::ops::Range<usize>> {
    let len = rope.len_chars();
    let mut depth = 0;
    let mut a = None;
    // On a closing char, the pair is the one it closes.
    let mut j = if i < len && rope.char(i) == close { i } else { i + 1 };
    while j > 0 {
        j -= 1;
        let c = rope.char(j);
        if c == close && j != i {
            depth += 1;
        } else if c == open {
            if depth == 0 {
                a = Some(j);
                break;
            }
            depth -= 1;
        }
    }
    let a = a?;
    depth = 0;
    let mut b = None;
    for j in a + 1..len {
        let c = rope.char(j);
        if c == open {
            depth += 1;
        } else if c == close {
            if depth == 0 {
                b = Some(j);
                break;
            }
            depth -= 1;
        }
    }
    let b = b?;
    Some(if around { a..b + 1 } else { a + 1..b })
}

/// `i"` / `a"`: the quoted string on the current line that contains `i`, or the next one.
pub fn quote_object(rope: &Rope, i: usize, q: char, around: bool) -> Option<std::ops::Range<usize>> {
    let (line, col) = line_col(rope, i);
    let start = rope.line_to_char(line);
    let mut quotes = Vec::new();
    let mut escaped = false;
    for (j, c) in rope.line(line).chars().take(line_len(rope, line)).enumerate() {
        if c == q && !escaped {
            quotes.push(j);
        }
        escaped = c == '\\' && !escaped;
    }
    let (a, b) = quotes.as_chunks::<2>().0.iter().map(|p| (p[0], p[1])).find(|&(a, b)| col <= b || a > col)?;
    if !around {
        return Some(start + a + 1..start + b);
    }
    // With the blanks after it, else those before it.
    let blank = |i: usize| matches!(rope.char(i), ' ' | '\t');
    let end = start + line_len(rope, line);
    let after = (start + b + 1..end).take_while(|&i| blank(i)).count();
    let before = if after == 0 { (start..start + a).rev().take_while(|&i| blank(i)).count() } else { 0 };
    Some(start + a - before..start + b + 1 + after)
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

    #[test]
    fn vim_words() {
        let r = Rope::from_str("foo.bar baz\n\n  qux");
        assert_eq!(word_next(&r, 0, false), 3);
        assert_eq!(word_next(&r, 0, true), 8);
        assert_eq!(word_next(&r, 8, false), 12, "stops at the empty line");
        assert_eq!(word_next(&r, 12, false), 15);
        assert_eq!(word_end(&r, 0, false), 2);
        assert_eq!(word_end(&r, 2, false), 3);
        assert_eq!(word_end(&r, 8, false), 10);
        assert_eq!(word_end(&r, 10, false), 17, "skips blank lines");
        assert_eq!(word_prev(&r, 15, false), 12);
        assert_eq!(word_prev(&r, 12, false), 8);
        assert_eq!(word_prev(&r, 8, true), 0);
        assert_eq!(last_line(&Rope::from_str("a\nb\n")), 1);
        assert_eq!(first_non_blank(&r, 2), 15);
    }

    #[test]
    fn paragraphs_and_find() {
        let r = Rope::from_str("a\nb\n\nc\n");
        assert_eq!(paragraph(&r, 0, true), 4);
        assert_eq!(paragraph(&r, 4, true), 7);
        assert_eq!(paragraph(&r, 5, false), 4);
        let r = Rope::from_str("a,b,c");
        assert_eq!(find(&r, 0, ',', true, false, 2), Some(3));
        assert_eq!(find(&r, 0, ',', true, true, 1), Some(0));
        assert_eq!(find(&r, 0, ',', true, true, 2), Some(2));
        assert_eq!(find(&r, 4, 'a', false, false, 1), Some(0));
        assert_eq!(find(&r, 4, 'x', true, false, 1), None);
    }

    #[test]
    fn matching_brackets() {
        let r = Rope::from_str("x = f(a[1], {b});");
        assert_eq!(match_pair(&r, 0), Some(15), "first bracket on the line, then its match");
        assert_eq!(match_pair(&r, 15), Some(5));
        assert_eq!(match_pair(&r, 7), Some(9));
        assert_eq!(match_pair(&r, 16), None);
    }

    #[test]
    fn text_objects() {
        let r = Rope::from_str("f(a, (b)) \"x \\\" y\" z");
        let s = |o: Option<std::ops::Range<usize>>| o.map(|o| r.slice(o).to_string());
        assert_eq!(s(word_object(&r, 0, false, false, 1)), Some("f".into()));
        assert_eq!(s(pair_object(&r, 2, '(', ')', false)), Some("a, (b)".into()));
        assert_eq!(s(pair_object(&r, 6, '(', ')', true)), Some("(b)".into()));
        assert_eq!(s(pair_object(&r, 8, '(', ')', false)), Some("a, (b)".into()), "on the closing paren");
        assert_eq!(s(pair_object(&r, 0, '(', ')', false)), Some("a, (b)".into()), "before the pair: the next one on the line");
        let r2 = Rope::from_str("x = [1]\n[2]");
        assert_eq!(pair_object(&r2, 7, '[', ']', false), None, "not past the line end");
        assert_eq!(s(quote_object(&r, 0, '"', false)), Some("x \\\" y".into()), "next string, escapes skipped");
        assert_eq!(s(quote_object(&r, 12, '"', true)), Some("\"x \\\" y\" ".into()), "with the blank after it");
        let r = Rope::from_str("foo  bar");
        assert_eq!(word_object(&r, 0, true, false, 1), Some(0..5));
        assert_eq!(word_object(&r, 6, true, false, 1), Some(3..8), "no trailing blank: take leading");
    }
}
