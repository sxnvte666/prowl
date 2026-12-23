//! Visual block (Ctrl+V): a rectangle of cells, one piece of each line. Its operators edit all the
//! pieces in one go; `I`, `A` and `c` type at every line through multiple cursors (mc.rs).

use std::ops::Range;

use ropey::Rope;

use crate::{
    buffer::{Cursor, Sel},
    editor::{Command, Editor},
    modal::{Extent, Mode, Op, Reg},
    motion::{last_line, line_col, line_len},
    wrap::cells,
};

/// Lines `first..=last`, cells `from..=to` (`to` is `usize::MAX` after `$`: to each line's end).
#[derive(Clone, Copy, Debug)]
pub struct Block {
    pub first: usize,
    pub last: usize,
    from: usize,
    to: usize,
}

/// `I`, `A` or `c` in a block: the undo step and buffer it began in, and where Esc leaves the cursor.
#[derive(Clone, Copy)]
pub(crate) struct Typing {
    step: usize,
    buf: usize,
    cursor: Option<usize>,
}

impl Block {
    /// The chars of line `l` in the block: none after the end of a shorter line, or on other lines.
    pub fn row(&self, rope: &Rope, l: usize) -> Range<usize> {
        let (start, n) = (rope.line_to_char(l), line_len(rope, l));
        if !(self.first..=self.last).contains(&l) {
            return start..start;
        }
        let (mut cell, mut a, mut b) = (0, n, n);
        for (i, c) in rope.line(l).chars().take(n).enumerate() {
            if cell > self.to {
                b = i;
                break;
            }
            cell += cells(c, cell);
            if a == n && cell > self.from {
                a = i;
            }
        }
        start + a..start + b
    }
}

/// Cells the first `n` chars of line `l` take, without its line break.
fn width(rope: &Rope, l: usize, n: usize) -> usize {
    rope.line(l).chars().take(n.min(line_len(rope, l))).fold(0, |cell, c| cell + cells(c, cell))
}

impl Editor {
    /// The Visual block in the focused view.
    pub fn block(&self) -> Option<Block> {
        if self.vim.mode != Mode::VisualBlock {
            return None;
        }
        let (rope, v) = (&self.buf().rope, self.view());
        let to_end = v.want_col == Some(usize::MAX);
        // On a line too short for it `j` leaves the block's side after the last char.
        let at = |i, want: usize| {
            let (l, col) = line_col(rope, i);
            let col = col.max(want.min(line_len(rope, l)));
            let from = width(rope, l, col);
            (l, from, width(rope, l, col + 1).max(from + 1) - 1)
        };
        let ((la, a1, a2), (lh, h1, h2)) = (at(v.sel.anchor, 0), at(v.sel.head, if to_end { 0 } else { v.want_col.unwrap_or(0) }));
        let to = if to_end { usize::MAX } else { a2.max(h2) };
        let (from, to) = self.vim.block_cells.unwrap_or((a1.min(h1), to));
        Some(Block { first: la.min(lh), last: la.max(lh), from, to })
    }

    /// The text of the block, a line for each of its lines.
    pub(crate) fn block_text(&self, b: Block) -> String {
        let rope = &self.buf().rope;
        (b.first..=b.last).map(|l| rope.slice(b.row(rope, l)).to_string()).collect::<Vec<_>>().join("\n")
    }

    /// Lines and cells of the block, for `.`.
    pub(crate) fn block_extent(&self, b: Block) -> Extent {
        Extent { mode: Mode::VisualBlock, lines: b.last - b.first, chars: b.to - b.from, to_end: b.to == usize::MAX }
    }

    /// Selects a block of that size from the cursor on.
    pub(crate) fn select_block(&mut self, x: Extent) {
        let rope = &self.buf().rope;
        let head = self.view().sel.head;
        let (l, col) = line_col(rope, head);
        let from = width(rope, l, col);
        let last = (l + x.lines).min(last_line(rope));
        let to = if x.to_end { usize::MAX } else { from + x.chars };
        let end = rope.line_to_char(last);
        // Kept apart from the ends of the selection: the last line may be too short for them.
        self.vim.block_cells = Some((from, to));
        self.vim.mode = Mode::VisualBlock;
        self.set_sel(Sel { anchor: head, head: end });
    }

    /// Puts `f(line, its piece)` in place of each piece, as one edit that leaves the cursor at the
    /// block's top left; returns where each new piece ends.
    fn map_block(&mut self, b: Block, f: impl Fn(usize, &str) -> String) -> Vec<usize> {
        let rope = &self.buf().rope;
        let span = b.row(rope, b.first).start..b.row(rope, b.last).end;
        let (mut new, mut at, mut done, mut ends) = (String::new(), span.start, span.start, Vec::new());
        for l in b.first..=b.last {
            let r = b.row(rope, l);
            let piece = f(l, &rope.slice(r.clone()).to_string());
            at += r.start - done + piece.chars().count();
            new.extend(rope.slice(done..r.start).chunks());
            new.push_str(&piece);
            done = r.end;
            ends.push(at);
        }
        let changed = rope.slice(span.clone()) != new.as_str();
        let bi = self.view().buf;
        self.buffers[bi].seal();
        if changed {
            self.edit_at(span.clone(), &new, span.start, None);
        } else {
            self.set_sel(Sel::at(span.start));
        }
        ends
    }

    /// An operator on the block.
    pub(crate) fn block_op(&mut self, b: Block, op: Op) {
        self.vim.mode = Mode::Normal;
        let steps = self.vim.count.take().unwrap_or(1);
        let rope = &self.buf().rope;
        match op {
            Op::Comment => return self.comment_lines(b.first, b.last),
            Op::Indent | Op::Outdent => {
                // Moves what is right of the block's left side.
                let rest = Block { to: usize::MAX, ..b };
                let lines: Vec<String> = (b.first..=b.last).map(|l| self.shifted(&rope.slice(rest.row(rope, l)).to_string(), op == Op::Outdent, steps)).collect();
                self.map_block(rest, |l, _| lines[l - b.first].clone());
                return;
            }
            Op::Lower | Op::Upper | Op::ToggleCase => {
                self.map_block(b, |_, t| op.cased(t).expect("a case operator"));
                return;
            }
            _ => {}
        }
        let (step, start) = (self.buf().step(), b.row(rope, b.first).start);
        // Lines that end before the block are not typed on.
        let reach: Vec<bool> = (b.first..=b.last).map(|l| width(rope, l, usize::MAX) >= b.from).collect();
        self.store_reg(op, Reg { text: self.block_text(b), block: true, ..Reg::default() });
        if op == Op::Yank {
            return self.set_sel(Sel::at(start));
        }
        let ends = self.map_block(b, |_, _| String::new());
        if op == Op::Change {
            self.block_type(step, ends.into_iter().zip(reach).filter(|e| e.1).map(|e| e.0).collect(), None);
        }
    }

    /// Visual `r` in a block.
    pub(crate) fn block_replace(&mut self, b: Block, c: char) {
        self.vim.mode = Mode::Normal;
        self.map_block(b, |_, t| t.chars().map(|_| c).collect());
    }

    /// Visual `I` and `A` in a block. `I` leaves shorter lines out, `A` fills them up with spaces.
    pub(crate) fn block_insert(&mut self, b: Block, after: bool) {
        let rope = &self.buf().rope;
        let (step, start) = (self.buf().step(), b.row(rope, b.first).start);
        let at = if after {
            let pad: Vec<usize> = (b.first..=b.last).map(|l| if b.to == usize::MAX { 0 } else { (b.to + 1).saturating_sub(width(rope, l, usize::MAX)) }).collect();
            self.map_block(b, |l, t| format!("{t}{}", " ".repeat(pad[l - b.first])))
        } else {
            (b.first..=b.last).filter(|&l| width(rope, l, usize::MAX) >= b.from).map(|l| b.row(rope, l).start).collect()
        };
        self.block_type(step, at, Some(start));
    }

    /// Insert mode with a cursor at each of `at`, until Esc.
    // shortcut: a count (`3I`) is dropped; repeat what was typed at each cursor when someone misses it.
    fn block_type(&mut self, step: usize, at: Vec<usize>, cursor: Option<usize>) {
        self.vim.count = None;
        self.vim.mode = Mode::Normal;
        let Some((&main, more)) = at.split_first() else { return };
        self.enter_insert(Some(main));
        let buf = self.view().buf;
        self.buffers[buf].cursors = more.iter().map(|&i| Cursor { sel: Sel::at(i), want: None }).collect();
        self.vim.typing = Some(Typing { step, buf, cursor });
        self.vim.mc_local = true; // this key is done at all of them
    }

    /// Esc after `block_type`: the extra cursors go, and all of it is one undo step.
    pub(crate) fn block_typed(&mut self) {
        let Some(t) = self.vim.typing.take().filter(|t| t.buf == self.view().buf) else { return };
        self.buffers[t.buf].join_since(t.step);
        self.mc_clear();
        if let Some(c) = t.cursor {
            self.set_sel(Sel::at(c));
        }
    }

    /// Pastes `reg` over a block, or a block over a selection; `keep`: the registers stay as they are.
    pub(crate) fn paste_over(&mut self, reg: Reg, n: usize, keep: bool) {
        let (step, over) = (self.buf().step(), self.block());
        let start = over.map_or(self.view().sel.range().start, |b| b.row(&self.buf().rope, b.first).start);
        self.vim.register = keep.then_some('_');
        self.operator(Op::Delete);
        self.set_sel(Sel::at(start)); // also after the line's last char
        match over {
            Some(b) if reg.linewise => {
                let below = self.buf().rope.line_to_char(b.last);
                self.set_sel(Sel::at(below));
                self.put(reg, n, false);
            }
            // One piece of text goes to every line.
            Some(b) if !reg.block && !reg.text.contains('\n') => self.put_block(&vec![reg.text; b.last - b.first + 1].join("\n"), n, true),
            _ => self.put(reg, n, true),
        }
        let bi = self.view().buf;
        self.buffers[bi].join_since(step);
    }

    /// `p` and `P` of a block: a piece in each line from the cursor's down, all in the same column.
    pub(crate) fn put_block(&mut self, text: &str, n: usize, before: bool) {
        let rope = &self.buf().rope;
        let (first, col) = line_col(rope, self.view().sel.head);
        let from = width(rope, first, col + !before as usize);
        let cells_of = |t: &str| t.chars().fold(0, |cell, c| cell + cells(c, cell));
        let wide = text.split('\n').map(cells_of).max().unwrap_or(0);
        let last = last_line(rope);
        let column = Block { first, last, from, to: from };
        let start = column.row(rope, first).start;
        let end = rope.line_to_char(last.min(first + text.matches('\n').count()));
        let end = end + line_len(rope, rope.char_to_line(end));
        let (mut new, mut done) = (String::new(), start);
        for (l, piece) in (first..).zip(text.split('\n')) {
            let pad = " ".repeat(wide - cells_of(piece));
            let at = if l <= last { column.row(rope, l).start } else { end };
            new.extend(rope.slice(done..at).chunks());
            done = at;
            let have = if l <= last { width(rope, l, usize::MAX) } else { 0 };
            if l > last {
                new.push('\n');
            }
            new.push_str(&" ".repeat(from.saturating_sub(have)));
            new.push_str(&format!("{piece}{pad}").repeat(n - 1));
            new.push_str(piece);
            if have > from {
                new.push_str(&pad); // no blanks at a line's end
            }
        }
        new.extend(rope.slice(done..end).chunks());
        self.edit_at(start..end, &new, start, None);
    }

    /// Visual `O`: to the other corner on the same line of a block, else to the other end.
    fn swap_corners(&mut self) {
        let Some(b) = self.block() else { return self.swap_ends() };
        let (rope, sel) = (&self.buf().rope, self.view().sel);
        let ((la, _), (lh, _)) = (line_col(rope, sel.anchor), line_col(rope, sel.head));
        let cell = |i| line_col(rope, i).1;
        let (a, h) = (width(rope, la, cell(sel.anchor)), width(rope, lh, cell(sel.head)));
        let at = |l, from| Block { from, to: from, ..b }.row(rope, l).start;
        let sel = Sel { anchor: at(la, h), head: at(lh, a) };
        self.views[self.focus].want_col = None;
        self.set_sel(sel);
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, Command>) {
    let cmds: &[(&'static str, Command)] = &[
        ("mode.visual_block", |e| {
            e.mc_clear(); // a block types through cursors of its own
            e.visual(Mode::VisualBlock);
        }),
        ("visual.swap_corners", Editor::swap_corners),
        ("visual.delete_to_end", |e| e.visual_to_end(Op::Delete)),
        ("visual.change_to_end", |e| e.visual_to_end(Op::Change)),
    ];
    m.extend(cmds.iter().copied());
}
