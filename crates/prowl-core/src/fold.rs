//! Code folding (spec 3.3): fold ranges come from tree-sitter fold queries, closed folds live on
//! the buffer as line ranges. A closed fold shows as its first line; the view, scrolling and
//! vertical motions count screen rows, which skip the hidden lines.

use crate::{
    buffer::{Buffer, Sel},
    editor::Editor,
    motion::line_col,
};

/// The outermost closed folds, in order: the ones that hide lines.
fn outer(folds: &[(usize, usize)]) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut end = None;
    folds.iter().copied().filter(move |&(a, b)| {
        if end.is_some_and(|e| a <= e) {
            return false;
        }
        end = Some(b);
        true
    })
}

impl Buffer {
    /// Screen row of `line`; a hidden line has its fold's row.
    pub fn row_of(&self, line: usize) -> usize {
        let mut hidden = 0;
        for (a, b) in outer(&self.folds) {
            if a >= line {
                break;
            }
            if b >= line {
                return a - hidden;
            }
            hidden += b - a;
        }
        line - hidden
    }

    /// The line shown at screen row `row`.
    pub fn line_of(&self, row: usize) -> usize {
        let mut hidden = 0;
        for (a, b) in outer(&self.folds) {
            if row <= a - hidden {
                break;
            }
            hidden += b - a;
        }
        row + hidden
    }

    /// The lines shown, from `line` (a shown line) on: a closed fold is its first line.
    pub fn shown_lines(&self, line: usize) -> impl Iterator<Item = usize> + '_ {
        let mut folds = outer(&self.folds).skip_while(move |f| f.1 < line).peekable();
        let n = self.rope.len_lines();
        std::iter::successors(Some(line), move |&l| {
            let next = match folds.peek() {
                Some(&(a, b)) if a == l => {
                    folds.next();
                    b + 1
                }
                _ => l + 1,
            };
            (next < n).then_some(next)
        })
        .take_while(move |l| *l < n)
    }

    /// The outermost closed fold starting at `line`.
    pub fn closed_at(&self, line: usize) -> Option<(usize, usize)> {
        outer(&self.folds).find(|f| f.0 == line)
    }

    /// Keeps closed folds on their lines when lines `first..=last` become `added` line breaks more
    /// or fewer. A fold the edit only partly overlaps opens.
    pub(crate) fn shift_folds(&mut self, first: usize, last: usize, added: isize) {
        let removed = (last - first) as isize;
        let delta = added - removed;
        self.folds.retain_mut(|(a, b)| {
            if *a > last {
                *a = (*a as isize + delta) as usize;
                *b = (*b as isize + delta) as usize;
            } else if *b >= first {
                if first < *a || last > *b {
                    return false;
                }
                *b = (*b as isize + delta) as usize;
            }
            *b > *a
        });
    }
}

impl Editor {
    /// Fold ranges of the current buffer, smallest first; reports when there is no syntax tree.
    fn fold_ranges(&mut self) -> Option<Vec<(usize, usize)>> {
        let b = &mut self.buffers[self.views[self.focus].buf];
        let ranges = b.syntax.as_mut().map(|s| {
            s.parse(&b.rope);
            s.folds()
        });
        if ranges.is_none() {
            self.message = "no folds: this buffer has no syntax tree".into();
        }
        ranges
    }

    fn cursor_line(&self) -> (usize, usize) {
        line_col(&self.buf().rope, self.view().sel.head)
    }

    /// Puts the cursor on `line` (a shown line), keeping its column where it fits.
    fn cursor_to_line(&mut self, line: usize) {
        let (_, col) = self.cursor_line();
        let rope = &self.buf().rope;
        let at = rope.line_to_char(line) + col.min(crate::motion::line_len(rope, line).saturating_sub(1));
        self.set_sel(Sel::at(at));
    }

    /// `zc`: closes the innermost open fold at the cursor, or the one around a closed fold there.
    fn fold_close(&mut self) {
        let Some(ranges) = self.fold_ranges() else { return };
        let (line, _) = self.cursor_line();
        let b = &self.buffers[self.views[self.focus].buf];
        let inside = b.closed_at(line).unwrap_or((line, line));
        let Some(&f) = ranges.iter().find(|r| r.0 <= inside.0 && r.1 >= inside.1 && **r != inside) else {
            self.message = "no fold here".into();
            return;
        };
        let b = &mut self.buffers[self.views[self.focus].buf];
        b.folds.push(f);
        b.folds.sort_by_key(|&(a, e)| (a, std::cmp::Reverse(e)));
        self.cursor_to_line(f.0);
    }

    /// `zo`: opens the closed fold at the cursor.
    fn fold_open(&mut self) -> bool {
        let (line, _) = self.cursor_line();
        let b = &mut self.buffers[self.views[self.focus].buf];
        let Some(f) = b.closed_at(line) else { return false };
        b.folds.retain(|x| *x != f);
        true
    }

    /// `zO`: opens the closed fold at the cursor and every fold inside it.
    fn fold_open_recursive(&mut self) {
        let (line, _) = self.cursor_line();
        let b = &mut self.buffers[self.views[self.focus].buf];
        match b.closed_at(line) {
            Some(f) => b.folds.retain(|x| !(f.0 <= x.0 && x.1 <= f.1)),
            None => self.message = "no closed fold here".into(),
        }
    }

    /// `zC`: closes every fold around the cursor's line.
    fn fold_close_recursive(&mut self) {
        let Some(ranges) = self.fold_ranges() else { return };
        let (line, _) = self.cursor_line();
        let b = &mut self.buffers[self.views[self.focus].buf];
        let around: Vec<_> = ranges.into_iter().filter(|r| r.0 <= line && line <= r.1 && !b.folds.contains(r)).collect();
        if around.is_empty() && b.closed_at(line).is_none() {
            self.message = "no fold here".into();
            return;
        }
        b.folds.extend(around);
        b.folds.sort_by_key(|&(a, e)| (a, std::cmp::Reverse(e)));
        let top = b.line_of(b.row_of(line));
        self.cursor_to_line(top);
    }

    /// `zM`: closes every fold.
    fn fold_close_all(&mut self) {
        let Some(mut ranges) = self.fold_ranges() else { return };
        ranges.sort_by_key(|&(a, e)| (a, std::cmp::Reverse(e)));
        let (line, _) = self.cursor_line();
        let b = &mut self.buffers[self.views[self.focus].buf];
        b.folds = ranges;
        let top = b.line_of(b.row_of(line));
        self.cursor_to_line(top);
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("fold.close", Editor::fold_close),
        ("fold.open", |e| {
            if !e.fold_open() {
                e.message = "no closed fold here".into();
            }
        }),
        ("fold.toggle", |e| {
            if !e.fold_open() {
                e.fold_close();
            }
        }),
        ("fold.open_all", |e| {
            let bi = e.views[e.focus].buf;
            e.buffers[bi].folds.clear();
        }),
        ("fold.close_all", Editor::fold_close_all),
        ("fold.open_recursive", Editor::fold_open_recursive),
        ("fold.close_recursive", Editor::fold_close_recursive),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Clipboard;
    use std::path::{Path, PathBuf};

    fn buf(lines: usize, folds: &[(usize, usize)]) -> Buffer {
        let mut b = Buffer::new(&"x\n".repeat(lines), None);
        b.folds = folds.to_vec();
        b
    }

    #[test]
    fn rows_and_lines_skip_closed_folds() {
        // Lines 2..=5 closed (with 3..=4 nested inside), 8..=9 closed.
        let b = buf(12, &[(2, 5), (3, 4), (8, 9)]);
        let shown: Vec<usize> = b.shown_lines(0).collect();
        assert_eq!(shown, [0, 1, 2, 6, 7, 8, 10, 11, 12]);
        for (row, line) in shown.iter().enumerate() {
            assert_eq!((b.row_of(*line), b.line_of(row)), (row, *line));
        }
        assert_eq!(b.row_of(4), 2, "a hidden line has its fold's row");
        assert_eq!(b.shown_lines(6).collect::<Vec<_>>()[..3], [6, 7, 8]);
        assert_eq!(b.closed_at(2), Some((2, 5)));
    }

    #[test]
    fn edits_shift_or_open_folds() {
        let mut b = buf(20, &[(2, 5), (10, 12)]);
        b.shift_folds(0, 0, 2); // two lines added at the top
        assert_eq!(b.folds, [(4, 7), (12, 14)]);
        b.shift_folds(5, 6, 0); // a line removed inside the first fold
        assert_eq!(b.folds, [(4, 6), (11, 13)]);
        b.shift_folds(3, 4, 0); // joins the line before into the fold's first line
        assert_eq!(b.folds, [(10, 12)], "a partly overlapped fold opens");
        let mut b = Buffer::new("a\nb\nc\nd\n", None);
        b.folds = vec![(1, 3)];
        b.edit(0..0, "new\n", Sel::default(), Sel::default(), None);
        assert_eq!(b.folds, [(2, 4)], "Buffer::edit shifts them");
        b.undo();
        assert_eq!(b.folds, [(1, 3)], "and so does undo");
    }

    struct Mem;
    impl Clipboard for Mem {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    fn keys(e: &mut Editor, s: &str) {
        for c in s.chars() {
            e.key(&c.to_string(), Some(&c.to_string()));
        }
    }

    /// Needs the built rust grammar; skipped when it is not there.
    #[test]
    fn z_commands_with_a_rust_file() {
        let src = "fn a() {\n    if x {\n        y();\n    }\n}\n\nfn b() {\n    z();\n}\n";
        let mut e = Editor::new(vec![Buffer::new(src, Some(PathBuf::from("t.rs")))], Box::new(Mem));
        e.views[0].rows = 20;
        e.languages.dir = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/prowl"));
        if !matches!(e.languages.for_path(Path::new("t.rs")), Some(Ok(_))) {
            return eprintln!("rust grammar not built, skipped");
        }
        e.attach_syntax(0);
        let line = |e: &Editor| e.cursor_line().0;
        keys(&mut e, "jjzc");
        assert_eq!((e.buf().folds.clone(), line(&e)), (vec![(1, 3)], 1), "innermost: the if block, cursor to its start");
        keys(&mut e, "zc");
        assert_eq!(e.buf().folds, [(0, 4), (1, 3)], "again: the enclosing function");
        keys(&mut e, "j");
        assert_eq!(line(&e), 5, "j steps over the closed fold");
        keys(&mut e, "kzo");
        assert_eq!(e.buf().folds, [(1, 3)], "zo opens one level");
        keys(&mut e, "zR");
        assert!(e.buf().folds.is_empty());
        keys(&mut e, "GzM");
        assert_eq!((e.buf().folds.iter().filter(|f| f.0 == 6).count(), line(&e)), (1, 6), "zM closes all, cursor to its fold");
        keys(&mut e, "za");
        assert!(e.buf().closed_at(6).is_none(), "za toggles");
        keys(&mut e, "zRggjjzC");
        assert_eq!((e.buf().folds.clone(), line(&e)), (vec![(0, 4), (1, 3)], 0), "zC closes every fold around the cursor");
        keys(&mut e, "zMggzO");
        assert_eq!(e.buf().folds, [(6, 8)], "zO opens the fold and the ones inside it");
        keys(&mut e, "gg/y(");
        e.key("enter", None);
        assert_eq!((line(&e), e.buf().closed_at(0)), (2, None), "the cursor landing in a fold opens it");
    }
}
