//! Multiple cursors (spec 3.3), the evil-mc way: the extra cursors live in `Buffer::cursors`, and
//! each command finished at the view's cursor runs again at every extra one (`Editor::key`).

use regex::Regex;

use crate::{
    buffer::{Cursor, Sel},
    editor::{Command, Editor},
    modal::Mode,
    motion::{self, line_len},
    search::word_at,
};

/// Commands that run at every cursor: motions and edits; not undo, `:s`, windows, pickers or LSP.
pub(crate) fn per_cursor(name: &str) -> bool {
    let edit = ["motion.", "textobj.", "op.", "mode.", "visual.", "select.", "cursor.", "edit.", "search.next", "search.prev", "search.word_"].iter().any(|p| name.starts_with(p));
    edit && !matches!(name, "edit.undo" | "edit.redo" | "edit.substitute" | "edit.substitute_repeat" | "select.all" | "edit.move_lines_down" | "edit.move_lines_up" | "mode.normal_once" | "mode.visual_block") || name == "macro.play"
}

impl Editor {
    /// What `gzd`/`gzm` look for: the Visual selection's text, else the word under the cursor as
    /// a whole word. Also where the cursor's match starts and the cursor's offset in it.
    fn mc_pattern(&self) -> Option<(Regex, usize, usize)> {
        let rope = &self.buf().rope;
        let visual = self.vim.mode.is_visual();
        let r = if visual { self.visual_range().0 } else { word_at(rope, self.view().sel.head)? };
        let text = regex::escape(&rope.slice(r.clone()).to_string());
        let re = Regex::new(&if visual { text } else { format!(r"\b{text}\b") }).ok()?;
        Some((re, r.start, if visual { 0 } else { self.view().sel.head - r.start }))
    }

    /// Char starts of the pattern's matches in the buffer.
    fn mc_matches(&self, re: &Regex) -> Vec<usize> {
        let rope = &self.buf().rope;
        re.find_iter(&rope.to_string()).map(|m| rope.byte_to_char(m.start())).collect()
    }

    /// Keeps a cursor here and moves to the next match (`gzd`, Ctrl+N), wrapping.
    fn mc_add_next(&mut self) {
        let Some((re, from, off)) = self.mc_pattern() else { return self.message = "no identifier under cursor".into() };
        let starts = self.mc_matches(&re);
        let taken = |e: &Editor, s: usize| s == from || e.buf().cursors.iter().any(|c| c.sel.head == s + off);
        let next = starts.iter().filter(|&&s| s > from).chain(&starts).copied().find(|&s| !taken(self, s));
        let Some(s) = next else { return self.message = "no other match".into() };
        self.mc_push(vec![Sel::at(from + off)], Sel::at(s + off));
    }

    /// A cursor at every match (`gzm`).
    fn mc_add_all(&mut self) {
        let Some((re, from, off)) = self.mc_pattern() else { return self.message = "no identifier under cursor".into() };
        let more = self.mc_matches(&re).into_iter().filter(|&s| s != from).map(|s| Sel::at(s + off)).collect();
        self.mc_push(more, Sel::at(from + off));
    }

    /// A cursor at each line of the Visual selection: its first non-blank (`gzI`) or last char (`gzA`).
    fn mc_add_lines(&mut self, end: bool) {
        let rope = &self.buf().rope;
        let r = self.visual_range().0;
        let (a, b) = (rope.char_to_line(r.start), rope.char_to_line(r.end.saturating_sub(1).max(r.start)));
        let at = |l: usize| if end { rope.line_to_char(l) + line_len(rope, l).saturating_sub(1) } else { motion::first_non_blank(rope, l) };
        let more = (a + 1..=b).map(|l| Sel::at(at(l))).collect();
        let first = Sel::at(at(a));
        self.mc_push(more, first);
    }

    /// Keeps a cursor here and moves a line down or up (`gzj`, `gzk`), count times: `3gzj` adds three.
    fn mc_add_vertical(&mut self, down: bool) {
        let mut left = Vec::new();
        for _ in 0..self.vim.count.take().unwrap_or(1) {
            let here = self.view().sel.head;
            self.go(|c| c.vertical(if down { 1 } else { -1 }));
            self.clamp_cursor(); // onto a short line's last char, as after each key
            if self.view().sel.head == here {
                break; // the first or last line
            }
            left.push(Sel::at(here));
        }
        let to = self.view().sel;
        self.mc_push(left, to);
    }

    /// Adds cursors, puts the view's cursor at `main` in Normal mode, drops doubles.
    fn mc_push(&mut self, more: Vec<Sel>, main: Sel) {
        self.vim.mode = Mode::Normal;
        let bi = self.view().buf;
        self.buffers[bi].cursors.extend(more.into_iter().map(|sel| Cursor { sel, want: None }));
        self.mc_tidy(main);
        self.message = format!("{} cursors", self.buf().cursors.len() + 1);
    }

    /// Puts the view's cursor at `main`; cursors that met it or each other become one.
    fn mc_tidy(&mut self, main: Sel) {
        let bi = self.view().buf;
        let cursors = &mut self.buffers[bi].cursors;
        cursors.retain(|c| c.sel.head != main.head);
        cursors.sort_by_key(|c| c.sel.head);
        cursors.dedup_by_key(|c| c.sel.head);
        self.set_sel(main);
    }

    /// Alt+click: a cursor at `at` (the view's cursor goes there, the old one stays), or off
    /// again where there is one.
    pub fn mc_click(&mut self, view: usize, at: usize) {
        if view != self.focus {
            return self.click(view, at, false);
        }
        let bi = self.view().buf;
        let n = self.buffers[bi].cursors.len();
        self.buffers[bi].cursors.retain(|c| c.sel.head != at);
        if self.buffers[bi].cursors.len() < n {
            return self.message = format!("{} cursors", n);
        }
        if self.view().sel.head == at {
            return;
        }
        let here = Sel::at(self.view().sel.head);
        self.mc_push(vec![here], Sel::at(at));
        self.clamp_cursor();
    }

    pub(crate) fn mc_clear(&mut self) {
        let bi = self.view().buf;
        self.buffers[bi].cursors.clear();
    }

    /// After a key at the view's cursor: once the command is complete (Insert mode: every key),
    /// the same keys run at each extra cursor, and its edits become one undo step.
    pub(crate) fn mc_after(&mut self, key: &str, text: Option<&str>) {
        self.vim.mc_keys.push((key.into(), text.map(Into::into)));
        if !self.idle() {
            return;
        }
        let keys = std::mem::take(&mut self.vim.mc_keys);
        let local = std::mem::take(&mut self.vim.mc_local);
        let bi = self.view().buf;
        if local || bi != self.vim.mc_buf || self.buffers[bi].cursors.is_empty() || self.palette.is_some() || self.files.is_some() || self.menu.is_some() || self.search.confirm.is_some() {
            return;
        }
        let fi = self.focus;
        // The view's cursor and its per-cursor state, put back after.
        let (main, want) = (self.views[fi].sel, self.views[fi].want_col);
        let (mode, fresh) = (self.vim.mode, self.vim.fresh_indent);
        let insert = self.vim.insert.take();
        let replaced = std::mem::take(&mut self.vim.replaced);
        let rec = self.vim.rec.take();
        let message = std::mem::take(&mut self.message);
        // In the list while the others run, so their edits move it.
        self.buffers[bi].cursors.push(Cursor { sel: main, want });
        self.vim.mc_replaying = true;
        for i in 0..self.buffers[bi].cursors.len() - 1 {
            let c = self.buffers[bi].cursors[i];
            (self.views[fi].sel, self.views[fi].want_col) = (c.sel, c.want);
            self.vim.mode = self.vim.mc_mode;
            self.vim.fresh_indent = self.vim.mc_fresh;
            for (k, t) in &keys {
                self.key(k, t.as_deref());
            }
            self.cancel();
            self.buffers[bi].cursors[i] = Cursor { sel: self.views[fi].sel, want: self.views[fi].want_col };
            self.vim.replaced.clear();
            self.vim.insert = None;
        }
        self.vim.mc_replaying = false;
        let main = self.buffers[bi].cursors.pop().map_or(main, |c| c.sel);
        (self.vim.mode, self.vim.insert, self.vim.replaced, self.vim.rec, self.vim.fresh_indent) = (mode, insert, replaced, rec, fresh);
        self.buffers[bi].join_since(self.vim.mc_step);
        self.mc_tidy(main);
        self.views[fi].want_col = want;
        self.message = message;
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, Command>) {
    let cmds: &[(&'static str, Command)] = &[
        ("mc.add_next", Editor::mc_add_next),
        ("mc.add_all", Editor::mc_add_all),
        ("mc.add_below", |e| e.mc_add_vertical(true)),
        ("mc.add_above", |e| e.mc_add_vertical(false)),
        ("mc.add_line_starts", |e| e.mc_add_lines(false)),
        ("mc.add_line_ends", |e| e.mc_add_lines(true)),
        ("mc.clear", Editor::mc_clear),
    ];
    m.extend(cmds.iter().copied());
}
