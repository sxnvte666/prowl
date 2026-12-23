//! Marks (`ma`, `'a`, `` `a ``) and the jump list (Ctrl+O, Ctrl+I): places as (line, column), which
//! edits move with their lines (`Editor::move_marks`).

use ropey::Rope;

use crate::{
    buffer::{Sel, Splice},
    editor::{Command, Editor},
    modal::{Ctx, Kind, Mode, Target},
    motion::{self, line_col, line_len},
};

/// A line and a column in it.
pub(crate) type Place = (usize, usize);

/// Places kept in the jump list.
const MAX: usize = 100;

/// Where the cursor was before each jump, oldest first, as (buffer, place).
/// shortcut: one list for all panes, Vim has one for each; move it to `View` if they get in each other's way.
#[derive(Default)]
pub struct Jumps {
    list: Vec<(usize, Place)>,
    /// The entry Ctrl+O went to last; past the end when not going through the list.
    at: usize,
}

impl Jumps {
    fn push(&mut self, buf: usize, place: Place) {
        self.list.retain(|(b, p)| (*b, p.0) != (buf, place.0));
        if self.list.len() == MAX {
            self.list.remove(0);
        }
        self.list.push((buf, place));
        self.at = self.list.len();
    }

    /// Buffer `buf` was closed: its places go, the later buffers' numbers change.
    pub(crate) fn closed(&mut self, buf: usize) {
        self.list.retain(|j| j.0 != buf);
        self.list.iter_mut().filter(|j| j.0 > buf).for_each(|j| j.0 -= 1);
        self.at = self.at.min(self.list.len());
    }
}

fn char_at(rope: &Rope, (line, col): Place) -> usize {
    let l = line.min(motion::last_line(rope));
    rope.line_to_char(l) + col.min(line_len(rope, l))
}

impl Editor {
    fn here(&self) -> (usize, Place) {
        (self.view().buf, line_col(&self.buf().rope, self.view().sel.head))
    }

    /// Remembers `from` as the place before a jump.
    fn jumped(&mut self, (buf, place): (usize, Place)) {
        if self.vim.jumping || self.buffers[buf].special() {
            return;
        }
        self.buffers[buf].marks.insert('\'', place);
        self.jumps.push(buf, place);
    }

    /// Runs `f`, which may move the cursor far: where it was goes on the jump list then.
    pub(crate) fn jump(&mut self, f: impl FnOnce(&mut Self)) {
        let (from, version) = (self.here(), self.buf().version);
        f(self);
        let to = self.here();
        // An edit is an operator's, not a jump; another buffer was noted by `leaving`.
        if to.0 == from.0 && to != from && self.buf().version == version && self.vim.mode != Mode::Insert {
            self.jumped(from);
        }
    }

    /// This view is about to show another buffer.
    pub(crate) fn leaving(&mut self) {
        self.jumped(self.here());
    }

    /// Ctrl+O and Ctrl+I: `count` places back or forward in the jump list.
    fn jump_step(&mut self, back: bool) {
        let n = self.vim.count.take().unwrap_or(1);
        let here = self.here();
        let j = &mut self.jumps;
        let mut at = j.at;
        if back && at == j.list.len() && !self.buffers[here.0].special() {
            j.push(here.0, here.1); // so Ctrl+I comes back here
            at = j.list.len() - 1;
        }
        let to = if back { at.checked_sub(n) } else { Some(at + n).filter(|&i| i < j.list.len()) };
        let Some((i, &(buf, place))) = to.and_then(|i| Some((i, j.list.get(i)?))) else {
            j.at = at;
            self.message = if back { "no older place" } else { "no newer place" }.into();
            return self.fail();
        };
        j.at = i;
        self.go_to_place(buf, place);
    }

    /// Shows `place` of buffer `buf`, without noting the jump.
    fn go_to_place(&mut self, buf: usize, place: Place) {
        self.vim.jumping = true;
        if buf != self.view().buf {
            self.show_buffer(buf);
        }
        self.vim.jumping = false;
        let to = char_at(&self.buf().rope, place);
        self.views[self.focus].want_col = None;
        self.set_sel(Sel::at(to));
        self.clamp_cursor();
    }

    /// `m`: marks the cursor's place, `a`-`z` in this buffer, `A`-`Z` over all of them, `'` as before a jump.
    // shortcut: marks live as long as their buffer is open; keep `A`-`Z` in the state directory when that is missed.
    fn set_mark(&mut self, c: char) {
        if !c.is_ascii_alphabetic() && !matches!(c, '\'' | '`') {
            self.message = format!("not a mark: {c}");
            return self.fail();
        }
        if c.is_ascii_uppercase() {
            for b in &mut self.buffers {
                b.marks.remove(&c);
            }
        }
        let (buf, place) = self.here();
        self.buffers[buf].marks.insert(if c == '`' { '\'' } else { c }, place);
    }

    /// The place of mark `c` in this buffer.
    pub(crate) fn mark(&self, c: char) -> Option<Place> {
        let b = self.buf();
        let ends = || b.visual.map(|v| v.0.range());
        match c {
            '<' => ends().map(|r| line_col(&b.rope, r.start.min(b.rope.len_chars()))),
            '>' => ends().map(|r| line_col(&b.rope, r.end.min(b.rope.len_chars()))),
            '`' => b.marks.get(&'\'').copied(),
            c => b.marks.get(&c).copied(),
        }
    }

    /// `'` (the line's first non-blank) and `` ` `` (the very place), as motions.
    fn go_to_mark(&mut self, c: char, line: bool) {
        // An `A`-`Z` mark in another buffer.
        if let Some(b) = self.buffers.iter().position(|b| c.is_ascii_uppercase() && b.marks.contains_key(&c)).filter(|b| *b != self.view().buf) {
            if self.vim.has_op() || self.vim.mode != Mode::Normal {
                self.message = format!("mark {c} is in another file");
                return self.fail();
            }
            let place = self.buffers[b].marks[&c];
            self.leaving();
            return self.go_to_place(b, place);
        }
        let Some(place) = self.mark(c) else {
            self.message = format!("mark {c} is not set");
            return self.fail();
        };
        self.vim.count = None;
        self.jump(|e| {
            e.go(|c: &Ctx| -> Target {
                let to = char_at(c.rope, place);
                if line { Some((motion::first_non_blank(c.rope, c.rope.char_to_line(to)), None, Kind::Linewise)) } else { Some((to, None, Kind::Exclusive)) }
            })
        });
    }

    /// `` `[ `` and `` `] ``: from `a` to the char `b`, what was changed or yanked last.
    pub(crate) fn mark_change(&mut self, a: usize, b: usize) {
        let buf = self.view().buf;
        let b_ = &mut self.buffers[buf];
        let (a, b) = (line_col(&b_.rope, a), line_col(&b_.rope, b));
        b_.marks.extend([('[', a), (']', b)]);
    }

    /// Edits of buffer `buf` move its marks and jumps, and set the marks of the last change.
    pub(crate) fn move_places(&mut self, buf: usize, edits: &[Splice]) {
        let typing = self.vim.mode.is_typing();
        let b = &mut self.buffers[buf];
        for e in edits {
            self.vim.each.iter_mut().flatten().for_each(|l| *l = l.and_then(|l| e.line_kept(l))); // `:g`
            b.marks.values_mut().for_each(|p| p.0 = e.line(p.0));
            self.jumps.list.iter_mut().filter(|j| j.0 == buf).for_each(|j| j.1.0 = e.line(j.1.0));
        }
        // Several edits at once (a server's, `:s///c`): the last one counts.
        let Some(e) = edits.last() else { return };
        let len = b.rope.len_chars();
        let (start, end) = (line_col(&b.rope, e.at.min(len)), line_col(&b.rope, (e.at + e.len.max(1) - 1).min(len)));
        let (was, till) = (b.marks.get(&'[').copied(), b.marks.get(&']').copied());
        b.marks.insert('.', end);
        b.marks.insert('[', was.filter(|w| typing && *w < start).unwrap_or(start));
        b.marks.insert(']', till.filter(|t| typing && *t > end).unwrap_or(end));
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, Command>) {
    let cmds: &[(&'static str, Command)] = &[
        ("jump.back", |e| e.jump_step(true)),
        ("jump.forward", |e| e.jump_step(false)),
        ("mark.set", |e| e.vim.wait_char(Editor::set_mark)),
        ("motion.mark", |e| e.vim.wait_char(|e, c| e.go_to_mark(c, false))),
        ("motion.mark_line", |e| e.vim.wait_char(|e, c| e.go_to_mark(c, true))),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use crate::{buffer::Buffer, editor::{Clipboard, Editor}, motion::line_col};

    struct NoClip;
    impl Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    /// Runs one-char keys; `<` and `>` stand for Ctrl+O and Ctrl+I. Returns the buffer and the line.
    fn at(e: &mut Editor, keys: &str) -> (usize, usize) {
        for c in keys.chars() {
            match c {
                '<' => e.key("C-o", None),
                '>' => e.key("C-i", None),
                '\n' => e.key("enter", None),
                c => e.key(&c.to_string(), Some(&c.to_string())),
            }
        }
        (e.view().buf, line_col(&e.buf().rope, e.view().sel.head).0)
    }

    #[test]
    fn jumps_go_back_and_forward_over_files() {
        let text = "a\nb\nc\nd\ne\n";
        let mut e = Editor::new(vec![Buffer::new(text, None), Buffer::new(text, None)], Box::new(NoClip));
        e.views[0].rows = 10;
        assert_eq!(at(&mut e, "G"), (0, 4));
        assert_eq!(at(&mut e, "/c\n"), (0, 2));
        e.show_buffer(1);
        assert_eq!(at(&mut e, "3G"), (1, 2));
        assert_eq!(at(&mut e, "<"), (1, 0));
        assert_eq!(at(&mut e, "<"), (0, 2), "in the file before");
        assert_eq!(at(&mut e, "<<"), (0, 0));
        assert_eq!(at(&mut e, "<"), (0, 0), "no older one");
        assert_eq!(at(&mut e, "4>"), (1, 2), "and all the way back");
        assert_eq!(at(&mut e, "<<"), (0, 2));
        assert_eq!(at(&mut e, "ggOx"), (0, 0), "a line more above");
        e.key("escape", None);
        assert_eq!(at(&mut e, "``"), (0, 3), "the place moved with its line");
        e.remove_buffer(1);
        assert_eq!(at(&mut e, "<<<<").0, 0, "places of a closed buffer are gone");
    }

    #[test]
    fn capital_marks_reach_other_files() {
        let mut e = Editor::new(vec![Buffer::new("a\nb\n", None), Buffer::new("c\n", None)], Box::new(NoClip));
        at(&mut e, "jmA");
        e.show_buffer(1);
        assert_eq!(at(&mut e, "d'A"), (1, 0), "no deleting over files");
        assert_eq!(e.buf().rope.to_string(), "c\n");
        assert_eq!(at(&mut e, "'A"), (0, 1));
        assert_eq!(at(&mut e, "<"), (1, 0));
    }
}
