//! Ctrl+A and Ctrl+X: the number at or after the cursor up or down by the count, as Vim does with
//! decimal, `0x` and `0b` numbers. In Visual mode the first number of each line.

use std::{collections::HashMap, ops::Range, sync::LazyLock};

use regex::Regex;

use crate::{
    editor::{Command, Editor},
    modal::Mode,
    motion::{line_col, line_len},
};

static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new("0[xX][0-9a-fA-F]+|0[bB][01]+|[0-9]+").expect("a valid pattern"));

/// The first number in `text` that ends after byte `from`: its bytes, and what it is `by` more.
fn add(text: &str, from: usize, by: i64) -> Option<(Range<usize>, String)> {
    let m = NUMBER.find_iter(text).find(|m| m.end() > from)?;
    let (prefix, digits) = m.as_str().split_at(if m.as_str().contains(['x', 'X', 'b', 'B']) && m.len() > 2 { 2 } else { 0 });
    let width = digits.len();
    if !prefix.is_empty() {
        let hex = prefix.ends_with(['x', 'X']);
        let n = u64::from_str_radix(digits, if hex { 16 } else { 2 }).ok()?.wrapping_add_signed(by);
        let new = match hex {
            true if digits.contains(|c: char| c.is_ascii_uppercase()) => format!("{n:0width$X}"),
            true => format!("{n:0width$x}"),
            false => format!("{n:0width$b}"),
        };
        return Some((m.range(), format!("{prefix}{new}")));
    }
    let minus = text[..m.start()].ends_with('-');
    let n: i128 = digits.parse().ok()?;
    let n = if minus { -n } else { n }.checked_add(by.into())?;
    // `007` stays three digits wide.
    let width = if digits.starts_with('0') { width } else { 0 };
    Some((m.start() - minus as usize..m.end(), format!("{}{:0width$}", if n < 0 { "-" } else { "" }, n.unsigned_abs())))
}

impl Editor {
    /// `sign`: up or down. `each`: every further line of the selection by one count more (`g Ctrl+A`).
    fn add_to_number(&mut self, sign: i64, each: bool) {
        let by = sign * self.vim.count.take().unwrap_or(1).min(i64::MAX as usize) as i64;
        let (rope, head) = (&self.buf().rope, self.view().sel.head);
        let bi = self.view().buf;
        if !self.vim.mode.is_visual() {
            let (l, col) = line_col(rope, head);
            let start = rope.line_to_char(l);
            let text = rope.slice(start..start + line_len(rope, l)).to_string();
            let from = text.char_indices().nth(col).map_or(text.len(), |c| c.0);
            let Some((r, new)) = add(&text, from, by) else { return self.fail() };
            let at = start + text[..r.start].chars().count();
            self.buffers[bi].seal();
            return self.edit_at(at..at + r.len(), &new, at + new.len() - 1, None);
        }
        let (r, block) = (self.visual_range().0, self.block());
        let (a, b) = (rope.char_to_line(r.start), rope.char_to_line(r.end.max(r.start + 1) - 1));
        let (mut new, mut done, mut nth, mut first) = (String::new(), r.start, 0i64, r.start);
        for l in a..=b {
            let start = rope.line_to_char(l);
            let row = block.map_or(start.max(r.start)..(start + line_len(rope, l)).min(r.end), |b| b.row(rope, l));
            if l == a {
                first = row.start;
                done = row.start;
            }
            let text = rope.slice(row.start..row.end.max(row.start)).to_string();
            if let Some((n, changed)) = add(&text, 0, by.saturating_mul(if each { nth + 1 } else { 1 })) {
                nth += 1;
                let at = row.start + text[..n.start].chars().count();
                new.extend(rope.slice(done..at).chunks());
                new.push_str(&changed);
                done = at + n.len();
            }
        }
        self.vim.mode = Mode::Normal;
        self.set_sel(crate::buffer::Sel::at(first));
        if nth > 0 {
            self.buffers[bi].seal();
            self.edit_at(first..done, &new, first, None);
        }
    }
}

pub(crate) fn commands(m: &mut HashMap<&'static str, Command>) {
    let cmds: &[(&'static str, Command)] = &[
        ("edit.increment", |e| e.add_to_number(1, false)),
        ("edit.decrement", |e| e.add_to_number(-1, false)),
        ("visual.increment_each", |e| e.add_to_number(1, true)),
        ("visual.decrement_each", |e| e.add_to_number(-1, true)),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::add;

    #[test]
    fn numbers_too_big_stay() {
        assert_eq!(add("18446744073709551615", 0, 1).unwrap().1, "18446744073709551616");
        assert_eq!(add(&"9".repeat(60), 0, 1), None);
        assert_eq!(add(&format!("0x{}", "f".repeat(20)), 0, 1), None);
        assert_eq!(add("0x0", 0, -1).unwrap().1, "0xffffffffffffffff");
        assert_eq!(add("no number", 0, 1), None);
    }
}
