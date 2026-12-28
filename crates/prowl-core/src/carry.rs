//! Moving code (decision 0027): Alt and an arrow move the cursor's line or the selected ones, `gm`
//! grabs the function under the cursor and `j k` carry it past its neighbours.

use crate::{
    anim::Smooth,
    buffer::{Group, Sel},
    editor::{Editor, View},
    motion::{self, line_col},
};

/// First and last line.
type Lines = (usize, usize);

/// A function being carried: the items beside it in their parent (their lines, in order), which
/// one it is, and what `escape` goes back to. Any other change to the buffer ends it.
pub struct Grab {
    buf: usize,
    version: u64,
    step: usize,
    sel: Sel,
    items: Vec<Lines>,
    at: usize,
}

impl View {
    /// How many rows away from its place line `l` is drawn, while it slides there.
    pub fn slid(&self, l: usize) -> f32 {
        self.slide.iter().find(|s| (s.0..s.1).contains(&l)).map_or(0.0, |s| s.2.value)
    }
}

impl Editor {
    /// Swaps lines `a..=b` with `c..=d` above or below them; what is between stays between. The
    /// selection stays on its text. Returns where the first ones start now.
    fn swap_lines(&mut self, (a, b): Lines, (c, d): Lines) -> usize {
        let down = c > b;
        let gap = if down { (b + 1, c - 1) } else { (d + 1, a - 1) };
        let (buf, v) = (self.buf(), self.view());
        let text = |(from, to): Lines| {
            (from..=to).fold(String::new(), |mut s, l| {
                s.extend(buf.rope.line(l).chunks());
                if !s.ends_with('\n') {
                    s.push('\n');
                }
                s
            })
        };
        // The others move, so that marks and problems in these lines stay.
        let others = if down { text((c, d)) + &text(gap) } else { text(gap) + &text((c, d)) };
        let (anchor, head) = (line_col(&buf.rope, v.sel.anchor), line_col(&buf.rope, v.sel.head));
        let row = |e: &Editor, l: usize| e.buf().srow_of(l) as f32;
        let old = [row(self, a), row(self, c), row(self, gap.0)];
        let sliding = v.slide[0];
        let want = v.want_col;

        let (n, others_n) = (b - a + 1, if down { d - b } else { a - c });
        let to = if down { a + others_n } else { c };
        let gap_n = gap.1 + 1 - gap.0;
        let (c2, gap2) = if down { (a, a + d - c + 1) } else { (c + n + gap_n, c + n) };
        // Closed folds go with their lines.
        let bi = self.view().buf;
        let mut folds = std::mem::take(&mut self.buffers[bi].folds);
        if down {
            self.cut_lines(b + 1, d, Some(Group::Move));
            self.insert_lines(a, &others, Some(Group::Move));
        } else {
            self.cut_lines(c, a - 1, Some(Group::Move));
            self.insert_lines(c + n, &others, Some(Group::Move));
        }
        for (x, y) in &mut folds {
            let moved = [((a, b), to), ((c, d), c2), (gap, gap2)].into_iter().find(|((from, last), _)| from <= x && *y <= *last);
            if let Some(((from, _), at)) = moved {
                (*x, *y) = (*x - from + at, *y - from + at);
            }
        }
        folds.sort_by_key(|&(x, y)| (x, std::cmp::Reverse(y)));
        self.buffers[bi].folds = folds;
        let there = |(l, col): (usize, usize)| self.buf().rope.line_to_char(l - a + to) + col;
        let sel = Sel { anchor: there(anchor), head: there(head) };
        self.set_sel(sel);

        let from = |e: &Editor, i: usize, l: usize, len: usize, was: f32| (l, l + len, Smooth { value: old[i] - row(e, l) + was, target: 0.0 });
        // Pressed again before it got there: it goes on from where it is.
        let was = if (sliding.0, sliding.1) == (a, b + 1) { sliding.2.value } else { 0.0 };
        let slide = [from(self, 0, to, n, was), from(self, 1, c2, d - c + 1, 0.0), from(self, 2, gap2, gap_n, 0.0)];
        let v = &mut self.views[self.focus];
        (v.slide, v.want_col) = (slide, want);
        to
    }

    /// `edit.move_lines_down` and `up`: the cursor's line, or the selected ones, past the next line
    /// (a closed fold in one go), a step in or out when that changes what they are in.
    fn move_lines(&mut self, down: bool) {
        self.lsp.close_completion();
        for _ in 0..self.vim.count.take().unwrap_or(1) {
            let (b, r) = (self.buf(), self.view().sel.range());
            let last = motion::last_line(&b.rope);
            let end = |l: usize| b.closed_at(l).map_or(l, |f| f.1);
            let (first, to) = (b.rope.char_to_line(r.start), end(b.rope.char_to_line(r.end)));
            if to > last || if down { to == last } else { first == 0 } {
                return self.vim.failed = true;
            }
            let other = if down { (to + 1, end(to + 1)) } else { (b.line_of(b.row_of(first - 1)), first - 1) };
            // By how the level changes, not to what it is: indentation of the file's own stays.
            let was = self.level(first, to);
            let at = self.swap_lines((first, to), other);
            let to = at + to - first;
            if let (Some(was), Some(is)) = (was, self.level(at, to))
                && was != is
            {
                self.shift_moved(at, to, is < was, is.abs_diff(was));
            }
        }
    }

    /// The indentation the syntax tree gives the first of lines `a..=b` with text.
    fn level(&mut self, a: usize, b: usize) -> Option<usize> {
        let bi = self.view().buf;
        let buf = &mut self.buffers[bi];
        let (rope, s) = (&buf.rope, buf.syntax.as_mut()?);
        s.parse(rope);
        let l = (a..=b).find(|&l| motion::first_non_blank(rope, l) < rope.line_to_char(l) + motion::line_len(rope, l))?;
        if s.starts_in_text(rope, rope.line_to_char(l)) {
            return None;
        }
        s.indent_level(rope, motion::first_non_blank(rope, l), l, true)
    }

    /// Lines `a..=b` some steps left or right, the selection staying on its text.
    fn shift_moved(&mut self, a: usize, b: usize, left: bool, steps: usize) {
        let (slide, want) = (self.view().slide, self.view().want_col);
        let rope = &self.buf().rope;
        let (mut anchor, mut head) = (line_col(rope, self.view().sel.anchor), line_col(rope, self.view().sel.head));
        for l in a..=b {
            let rope = &self.buf().rope;
            let start = rope.line_to_char(l);
            if self.buf().syntax.as_ref().is_some_and(|s| s.starts_in_text(rope, start)) {
                continue; // a string's or comment's own lines
            }
            let was = motion::first_non_blank(rope, l) - start;
            let line: String = rope.slice(start..start + motion::line_len(rope, l)).into();
            let new = self.shifted(&line, left, steps);
            let ws: String = new.chars().take_while(|c| matches!(c, ' ' | '\t')).collect();
            let is = ws.chars().count();
            if was == is {
                continue;
            }
            self.edit_at(start..start + was, &ws, start, Some(Group::Move));
            for p in [&mut anchor, &mut head] {
                if p.0 == l {
                    p.1 = (p.1 + is).saturating_sub(was);
                }
            }
        }
        let at = |(l, col): (usize, usize)| self.buf().rope.line_to_char(l) + col;
        let sel = Sel { anchor: at(anchor), head: at(head) };
        self.set_sel(sel);
        let v = &mut self.views[self.focus];
        (v.slide, v.want_col) = (slide, want);
    }

    /// The function being carried, while nothing else changed the buffer.
    pub(crate) fn grabbed(&self) -> Option<&Grab> {
        self.grab.as_ref().filter(|g| g.buf == self.view().buf && g.version == self.buf().version)
    }

    /// Its chars, drawn as selected.
    pub(crate) fn grabbed_range(&self) -> Option<std::ops::Range<usize>> {
        let g = self.grabbed()?;
        let (rope, (a, b)) = (&self.buf().rope, g.items[g.at]);
        Some(rope.line_to_char(a)..rope.line_to_char((b + 1).min(rope.len_lines())))
    }

    /// `grab.function` (`gm`): from here `j k` carry the function under the cursor.
    fn grab_function(&mut self) {
        let (bi, sel) = (self.view().buf, self.view().sel);
        let b = &mut self.buffers[bi];
        let line = b.rope.char_to_line(sel.head);
        let found = b.syntax.as_mut().and_then(|s| {
            s.parse(&b.rope);
            s.items_beside(&b.rope, "function.outer", sel.head)
        });
        let Some((items, at)) = found.filter(|(items, at)| (items[*at].0..=items[*at].1).contains(&line)) else {
            self.message = "no function here".into();
            return self.fail();
        };
        b.seal();
        self.grab = Some(Grab { buf: bi, version: b.version, step: b.step(), sel, items, at });
        self.message = "j k carry it, Enter drops it, Esc puts it back".into();
    }

    fn carry(&mut self, down: bool) {
        self.vim.rec = None; // `.` would press `j` alone
        for _ in 0..self.vim.count.take().unwrap_or(1) {
            let Some(g) = self.grabbed() else { return };
            let (i, n) = (g.at, g.items.len());
            if if down { i + 1 == n } else { i == 0 } {
                return self.message = format!("it is the {} one here", if down { "last" } else { "first" });
            }
            let j = if down { i + 1 } else { i - 1 };
            let (it, other) = (g.items[i], g.items[j]);
            let a = self.swap_lines(it, other);
            let len = other.1 - other.0;
            let c = if down { it.0 } else { it.1 - len };
            let version = self.buf().version;
            let Some(g) = &mut self.grab else { return };
            (g.items[j], g.items[i]) = ((a, a + it.1 - it.0), (c, c + len));
            (g.at, g.version) = (j, version);
        }
    }

    /// `grab.cancel`: everything back where it was.
    fn put_back(&mut self) {
        if let Some(g) = self.grabbed().map(|g| (g.step, g.sel)) {
            let bi = self.view().buf;
            while self.buffers[bi].step() != g.0 && self.buffers[bi].undo().is_some() {}
            self.move_marks();
            self.set_sel(g.1);
        }
        self.grab = None;
    }

    fn drop_grabbed(&mut self) {
        let bi = self.view().buf;
        self.buffers[bi].seal();
        self.grab = None;
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    let cmds: [(&'static str, crate::editor::Command); 7] = [
        ("edit.move_lines_down", |e| e.move_lines(true)),
        ("edit.move_lines_up", |e| e.move_lines(false)),
        ("grab.function", Editor::grab_function),
        ("grab.down", |e| e.carry(true)),
        ("grab.up", |e| e.carry(false)),
        ("grab.drop", Editor::drop_grabbed),
        ("grab.cancel", Editor::put_back),
    ];
    m.extend(cmds);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{buffer::Buffer, modal::Mode};

    struct NoClip;
    impl crate::editor::Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    /// An editor on `src`, with the grammar for `name` (None when it is not built).
    fn ed(src: &str, name: &str) -> Option<Editor> {
        let mut e = Editor::new(vec![Buffer::new(src, Some(name.into()))], Box::new(NoClip));
        e.languages.grammars = Some(std::path::Path::new(&std::env::var("HOME").ok()?).join(".local/state/prowl/grammars"));
        e.attach_syntax(0);
        let has = name.ends_with(".txt") || e.buf().syntax.is_some();
        if !has {
            eprintln!("no grammar for {name}: skipped");
        }
        has.then_some(e)
    }

    /// Named keys are given whole, others by the letter.
    fn keys(e: &mut Editor, ks: &str) {
        for k in ks.split(' ') {
            let named = k.starts_with("A-") || ["escape", "enter", "down", "up"].contains(&k);
            match named {
                true => e.key(k, None),
                false => k.chars().for_each(|c| e.key(&c.to_string(), Some(&c.to_string()))),
            }
        }
    }

    fn text(e: &Editor) -> String {
        e.buf().rope.to_string()
    }

    fn cursor(e: &Editor) -> (usize, usize) {
        line_col(&e.buf().rope, e.view().sel.head)
    }

    #[test]
    fn lines_move_and_the_cursor_stays_on_them() {
        let mut e = ed("one\ntwo\nthree\nfour", "a.txt").unwrap();
        keys(&mut e, "l A-down");
        assert_eq!((text(&e).as_str(), cursor(&e)), ("two\none\nthree\nfour", (1, 1)));
        keys(&mut e, "A-down A-down A-down");
        assert_eq!((text(&e).trim_end(), cursor(&e)), ("two\nthree\nfour\none", (3, 1)), "and stops at the end");
        keys(&mut e, "A-up");
        assert_eq!((text(&e).trim_end(), cursor(&e)), ("two\nthree\none\nfour", (2, 1)));
        keys(&mut e, "u");
        assert_eq!(text(&e), "one\ntwo\nthree\nfour", "one undo step for all of it");
        keys(&mut e, "gg2 A-down");
        assert_eq!(text(&e), "two\nthree\none\nfour", "a count");
        keys(&mut e, "u");
        // The selection stays, so it moves again.
        keys(&mut e, "ggVj A-down A-down A-down");
        assert_eq!((text(&e).trim_end(), e.vim.mode), ("three\nfour\none\ntwo", Mode::VisualLine));
        keys(&mut e, "A-up d");
        assert_eq!(text(&e).trim_end(), "three\nfour", "d takes the two lines moved");
        // While typing, apart from what is typed.
        let mut e = ed("a\nb\n", "a.txt").unwrap();
        keys(&mut e, "ix A-down y escape");
        assert_eq!(text(&e), "b\nxya\n");
        keys(&mut e, "u");
        assert_eq!(text(&e), "b\nxa\n");
        keys(&mut e, "u");
        assert_eq!(text(&e), "xa\nb\n");
    }

    #[test]
    fn a_closed_fold_moves_as_one_line() {
        let mut e = ed("a\nb\nc\nd\n", "a.txt").unwrap();
        e.buffers[0].folds = vec![(1, 2)];
        keys(&mut e, "A-down");
        assert_eq!((text(&e).as_str(), cursor(&e)), ("b\nc\na\nd\n", (2, 0)), "past it");
        assert_eq!(e.buf().folds, [(0, 1)]);
        let mut e = ed("a\nb\nc\nd\n", "a.txt").unwrap();
        e.buffers[0].folds = vec![(1, 2)];
        keys(&mut e, "j A-down");
        assert_eq!((text(&e).as_str(), cursor(&e), e.buf().folds.clone()), ("a\nd\nb\nc\n", (2, 0), vec![(2, 3)]), "the fold itself");
        keys(&mut e, "A-up A-up");
        assert_eq!((text(&e).as_str(), e.buf().folds.clone()), ("b\nc\na\nd\n", vec![(0, 1)]));
    }

    #[test]
    fn lines_take_the_indentation_of_where_they_go() {
        let Some(mut e) = ed("fn f() {\n    a();\n    if x {\n        b();\n    }\n}\n", "t.rs") else { return };
        keys(&mut e, "j$ A-down");
        assert_eq!((text(&e).as_str(), cursor(&e)), ("fn f() {\n    if x {\n        a();\n        b();\n    }\n}\n", (2, 11)));
        keys(&mut e, "A-down A-down");
        assert_eq!((text(&e).as_str(), cursor(&e)), ("fn f() {\n    if x {\n        b();\n    }\n    a();\n}\n", (4, 7)));
        // A file with other steps keeps them where nothing changes.
        let Some(mut e) = ed("fn f() {\n  a();\n  b();\n}\n", "t.rs") else { return };
        keys(&mut e, "j A-down");
        assert_eq!(text(&e), "fn f() {\n  b();\n  a();\n}\n");
    }

    #[test]
    fn gm_carries_a_function_with_what_is_above_it() {
        let src = "struct S;\n\nimpl S {\n    /// One.\n    #[inline]\n    fn one() {\n        1;\n    }\n\n    // Two.\n    fn two() {}\n    fn three() {}\n}\n";
        let Some(mut e) = ed(src, "t.rs") else { return };
        keys(&mut e, "gm");
        assert_eq!(e.message, "no function here", "not the first one further down");
        keys(&mut e, "6jgm");
        assert_eq!((e.mode_name(), e.sel_range(0)), ("GRAB", e.buf().rope.line_to_char(3)..e.buf().rope.line_to_char(8)));
        keys(&mut e, "kxj");
        assert_eq!(text(&e), "struct S;\n\nimpl S {\n    // Two.\n    fn two() {}\n\n    /// One.\n    #[inline]\n    fn one() {\n        1;\n    }\n    fn three() {}\n}\n", "other keys do nothing");
        assert_eq!(cursor(&e), (9, 0));
        keys(&mut e, "jj");
        let last = "struct S;\n\nimpl S {\n    // Two.\n    fn two() {}\n\n    fn three() {}\n    /// One.\n    #[inline]\n    fn one() {\n        1;\n    }\n}\n";
        assert_eq!((text(&e).as_str(), e.message.as_str()), (last, "it is the last one here"));
        keys(&mut e, "escape");
        assert_eq!((text(&e).as_str(), cursor(&e), e.mode_name()), (src, (6, 0), "NORMAL"), "put back");
        keys(&mut e, "gm2j enter");
        assert_eq!((text(&e).as_str(), e.mode_name()), (last, "NORMAL"));
        keys(&mut e, "u");
        assert_eq!(text(&e), src, "one undo step");
        keys(&mut e, "6Ggmjkj escape");
        assert_eq!(text(&e), src, "there and back");
    }

    #[test]
    fn gm_in_cpp_and_lua() {
        if let Some(mut e) = ed("#include <a>\n\ntemplate <class T>\nvoid a(T) {\n}\n\nint x;\nint b() { return 1; }\n", "t.cpp") {
            keys(&mut e, "3jgmj enter");
            assert_eq!(text(&e), "#include <a>\n\nint x;\n\ntemplate <class T>\nvoid a(T) {\n}\nint b() { return 1; }\n", "its template line goes along");
        }
        if let Some(mut e) = ed("-- A\nM.a = function()\n  return 1\nend\n\nlocal function b()\nend\n", "t.lua") {
            keys(&mut e, "jgmj enter");
            assert_eq!(text(&e), "local function b()\nend\n\n-- A\nM.a = function()\n  return 1\nend\n");
        }
    }
}
