//! Modal editing for the text buffer type (spec 3.3): modes, counts, operators, motions, text
//! objects, registers and `.` repeat. Every action is still a registered command; this file adds
//! the key grammar around them (counts, `"x` registers, a pending char for `f`/`t`/`r`).

use std::{collections::HashMap, ops::Range};

use ropey::Rope;

use crate::{
    buffer::{Group, Sel},
    editor::{Command, Editor},
    keymap::Lookup,
    motion::{self, line_col, line_len},
    palette::{self, Kind as PaletteKind, Palette},
};

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    Visual,
    VisualLine,
    /// A rectangle (block.rs).
    VisualBlock,
    /// Typing overwrites; Backspace restores what was overwritten.
    Replace,
}

impl Mode {
    /// Insert or Replace: keys type text.
    pub fn is_typing(self) -> bool {
        matches!(self, Mode::Insert | Mode::Replace)
    }

    pub fn is_visual(self) -> bool {
        matches!(self, Mode::Visual | Mode::VisualLine | Mode::VisualBlock)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Op {
    Delete,
    Change,
    Yank,
    Comment,
    Indent,
    Outdent,
    Reindent,
    Lower,
    Upper,
    ToggleCase,
}

impl Op {
    /// `gu`, `gU`, `g~`: `text` in the other case; None for the other operators.
    pub(crate) fn cased(self, text: &str) -> Option<String> {
        match self {
            Op::Lower => Some(text.to_lowercase()),
            Op::Upper => Some(text.to_uppercase()),
            Op::ToggleCase => Some(text.chars().flat_map(|c| if c.is_lowercase() { c.to_uppercase().to_string() } else { c.to_lowercase().to_string() }.chars().collect::<Vec<_>>()).collect()),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Exclusive,
    Inclusive,
    Linewise,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reg {
    pub text: String,
    pub linewise: bool,
    /// Lines of a Visual block: `p` puts them side by side with the text.
    pub block: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum Input {
    Key(String),
    Text(String),
    /// What was selected when a Visual command ran: `.` runs it on as much text from the cursor on.
    Select(Extent),
}

/// The size of a Visual selection: its lines, and the chars on its last one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Extent {
    pub mode: Mode,
    pub lines: usize,
    /// Cells in a block.
    pub chars: usize,
    /// To the line's end (`$`).
    pub to_end: bool,
}

/// Key presses as `Editor::key` gets them: the key and the text it types.
type Keys = Vec<(String, Option<String>)>;

#[derive(Default)]
pub struct Vim {
    pub mode: Mode,
    /// Keys of an unfinished sequence ("g" waiting for "g").
    pub(crate) seq: String,
    pub(crate) count: Option<usize>,
    op: Option<(Op, Option<usize>)>,
    reg_prefix: bool,
    pub(crate) register: Option<char>,
    want_char: Option<fn(&mut Editor, char)>,
    /// Insert mode's Ctrl+O: back to typing after the next command, which goes on
    /// after the line's last char when it was there and the command left the cursor on that char.
    pub(crate) once: Option<bool>,
    /// Ctrl+O itself is the key being handled.
    once_new: bool,
    /// Ctrl+O or Ctrl+I is moving: that is no jump of its own.
    pub(crate) jumping: bool,
    /// The last motion went nowhere, or found nothing: a macro stops there, as in Vim.
    pub(crate) failed: bool,
    /// Insert mode just indented a line nothing is typed on yet: leaving it takes the blanks away.
    pub(crate) fresh_indent: bool,
    pub registers: HashMap<char, Reg>,
    last_find: Option<(char, bool, bool)>,
    /// Inputs since the last idle Normal state, with the buffer and its version when it started.
    pub(crate) rec: Option<(Vec<Input>, usize, u64)>,
    /// The last recording that changed the buffer: what `.` replays.
    dot: Vec<Input>,
    repeat: Option<Option<usize>>,
    pub(crate) replaying: bool,
    /// Insert with a count (`3ix`): times, where the typed text starts, and whether each copy
    /// goes on its own line (`3O`).
    pub(crate) insert: Option<(usize, usize, bool)>,
    /// In Visual mode: how many inputs `rec` had before the command in progress, and the selection then.
    visual_at: Option<(usize, Extent)>,
    /// Keys of an unfinished command (`"a2d`), for the status line.
    pub pending: String,
    /// Replace mode: where each char was typed and the char it overwrote (None: appended).
    pub(crate) replaced: Vec<(usize, Option<char>)>,
    /// `q`: the register being recorded and the key presses so far, as `key` got them.
    macro_rec: Option<(char, Keys)>,
    /// shortcut: macros live apart from the yank registers, so `"ap` does not paste one; share them if that is missed.
    macros: HashMap<char, Keys>,
    last_macro: Option<char>,
    pub(crate) macro_depth: usize,
    /// The lines `:g` still goes to, last first; None: deleted since.
    pub(crate) each: Option<Vec<Option<usize>>>,
    /// "recording @a" while recording, for the status line.
    pub recording: String,
    /// Multiple cursors (mc.rs): keys of the command in progress, whether one of its commands
    /// stays at the view's cursor, the mode, buffer and undo step it started in, and whether the
    /// extra cursors are running it now.
    pub(crate) mc_keys: Keys,
    pub(crate) mc_local: bool,
    pub(crate) mc_mode: Mode,
    pub(crate) mc_buf: usize,
    pub(crate) mc_step: usize,
    pub(crate) mc_fresh: bool,
    pub(crate) mc_replaying: bool,
    /// Visual block (block.rs): typing on all its lines, and the cells `.` selects.
    pub(crate) typing: Option<crate::block::Typing>,
    pub(crate) block_cells: Option<(usize, usize)>,
}

impl Vim {
    /// The next key's char goes to `f`.
    pub(crate) fn wait_char(&mut self, f: fn(&mut Editor, char)) {
        self.want_char = Some(f);
    }

    pub(crate) fn has_op(&self) -> bool {
        self.op.is_some()
    }
}

/// New head, the column to keep for vertical moves, and how an operator uses the range.
pub(crate) type Target = Option<(usize, Option<usize>, Kind)>;

fn ex(i: usize) -> Target {
    Some((i, None, Kind::Exclusive))
}

pub(crate) struct Ctx<'a> {
    pub rope: &'a Rope,
    buf: &'a crate::buffer::Buffer,
    pub head: usize,
    line: usize,
    col: usize,
    want: Option<usize>,
    pub n: usize,
    explicit: bool,
    rows: usize,
    op: Option<Op>,
}

impl Ctx<'_> {
    fn line_end(&self, l: usize) -> usize {
        self.rope.line_to_char(l) + line_len(self.rope, l)
    }

    /// `j` and `k`: as `vertical`, but they fail at the buffer's edge (`dk` on the first line deletes nothing).
    fn lines(&self, delta: isize) -> Target {
        let (row, last) = (self.buf.row_of(self.line) as isize, self.buf.row_of(motion::last_line(self.rope)) as isize);
        let room = if delta < 0 { row } else { last - row };
        if room <= 0 { None } else { self.vertical(delta) }
    }

    /// `delta` screen rows up or down: a closed fold counts as one row.
    pub(crate) fn vertical(&self, delta: isize) -> Target {
        let last = self.buf.row_of(motion::last_line(self.rope));
        self.vertical_to(self.buf.line_of((self.buf.row_of(self.line) as isize + delta).clamp(0, last as isize) as usize))
    }

    /// The same column on line `l`.
    pub(crate) fn vertical_to(&self, l: usize) -> Target {
        let l = l.min(motion::last_line(self.rope));
        let c = self.want.unwrap_or(self.col);
        Some((self.rope.line_to_char(l) + c.min(line_len(self.rope, l)), Some(c), Kind::Linewise))
    }

    fn goto(&self, l: usize) -> Target {
        Some((motion::first_non_blank(self.rope, l.min(motion::last_line(self.rope))), None, Kind::Linewise))
    }

    /// The first and last line in view `top` rows down.
    fn screen(&self, top: usize) -> (usize, usize) {
        let (a, seg) = self.buf.sline_of(top);
        let last = motion::last_line(self.rope);
        let b = self.buf.sline_of(top + self.rows - 1).0.min(last);
        ((a + (seg > 0) as usize).min(b), b)
    }

    fn repeat(&self, f: impl Fn(usize) -> usize) -> usize {
        (0..self.n).fold(self.head, |i, _| f(i))
    }

    fn word_next(&self, big: bool) -> Target {
        // `cw` on a word changes to its end, like `ce`.
        if self.op == Some(Op::Change) && self.rope.get_char(self.head).is_some_and(|c| !c.is_whitespace()) {
            let first = motion::change_end(self.rope, self.head, big);
            return Some(((1..self.n).fold(first, |i, _| motion::word_end(self.rope, i, big)), None, Kind::Inclusive));
        }
        let (mut i, mut prev) = (self.head, self.head);
        for _ in 0..self.n {
            prev = i;
            i = motion::word_next(self.rope, i, big);
        }
        // An operator stops at the end of the line the last word was on, not at the next line.
        let pl = self.rope.char_to_line(prev);
        if self.op.is_some() && self.rope.char_to_line(i) > pl {
            i = self.line_end(pl);
        }
        ex(i)
    }
}

fn key_char(key: &str) -> Option<char> {
    let mut c = key.chars();
    match (c.next(), c.next()) {
        (Some(ch), None) => Some(ch),
        _ => (key == "space").then_some(' '),
    }
}

/// Chars of whole lines `a..=b`, including the last line's break.
fn line_range(rope: &Rope, a: usize, b: usize) -> Range<usize> {
    rope.line_to_char(a)..rope.line_to_char((b + 1).min(rope.len_lines()))
}

fn indent(rope: &Rope, line: usize) -> String {
    rope.line(line).chars().take(line_len(rope, line)).take_while(|c| *c == ' ' || *c == '\t').collect()
}

/// Indentation `ws` without its last step.
fn step_left(ws: &str) -> &str {
    ws.strip_suffix('\t').unwrap_or_else(|| &ws[..ws.len() - ws.bytes().rev().take(4).take_while(|b| *b == b' ').count()])
}

enum Found {
    /// A script's command.
    Script(String),
    /// The command, and whether it runs at every cursor (`mc::per_cursor`).
    Run(Command, bool),
    Unknown(String),
    Prefix,
    Nothing,
}

impl Editor {
    /// Text of a preview is being selected (`markdown.select`, or a drag).
    fn selecting(&self) -> bool {
        self.buf().md.is_some() && self.vim.mode.is_visual()
    }

    pub(crate) fn chain(&self) -> &'static [&'static str] {
        if self.resize_mode {
            return &["resize"];
        }
        if self.grabbed().is_some() {
            return &["grab"];
        }
        if self.buf().picture.is_some() {
            return &["image", "text"]; // ordinary shortcuts, no modes (spec 3.2)
        }
        if self.buf().term.is_some() {
            return &["terminal.normal", "text"]; // after Esc; before it keys go to the shell
        }
        if self.buf().md.is_some() {
            return if self.selecting() { &["markdown.visual", "text.motion", "text"] } else { &["markdown", "text"] };
        }
        if self.buf().build.is_some() {
            return &["build", "text"];
        }
        if self.buf().git.is_some() {
            return &["git", "text"];
        }
        if self.buf().dashboard.is_some() {
            return &["dashboard", "text"];
        }
        if let Some(d) = &self.buf().debug {
            return if d.console { &["debug.console", "text"] } else { &["debug", "text"] };
        }
        if self.vim.op.is_some_and(|o| o.0 == Op::Comment) {
            return &["text.comment", "text.operator", "text.motion"];
        }
        if self.vim.op.is_some() {
            return &["text.operator", "text.motion"];
        }
        // A commit message buffer's keys (C-c C-c, C-c C-k) come first in every mode.
        // So do those of names being edited.
        let msg = self.buf().commit.is_some();
        let names = self.buf().names.is_some();
        match self.vim.mode {
            Mode::Normal if msg => &["git.message", "text.normal", "text.motion", "text"],
            Mode::Normal if names => &["files.names", "text.normal", "text.motion", "text"],
            Mode::Normal => &["text.normal", "text.motion", "text"],
            // Tab accepts the item, or goes on when the whole word is typed.
            Mode::Insert | Mode::Replace if self.buf().snippet.is_some() => match self.lsp.completion {
                None => &["snippet", "text.insert", "text"],
                Some(_) if self.completion_typed_out() => &["snippet", "completion", "text.insert", "text"],
                Some(_) => &["completion", "snippet", "text.insert", "text"],
            },
            Mode::Insert | Mode::Replace if self.lsp.completion.is_some() => &["completion", "text.insert", "text"],
            Mode::Insert | Mode::Replace if msg => &["git.message", "text.insert", "text"],
            Mode::Insert | Mode::Replace if names => &["files.names", "text.insert", "text"],
            Mode::Insert | Mode::Replace => &["text.insert", "text"],
            _ if msg => &["git.message", "text.visual", "text.motion", "text"],
            _ if names => &["files.names", "text.visual", "text.motion", "text"],
            Mode::Visual | Mode::VisualLine | Mode::VisualBlock => &["text.visual", "text.motion", "text"],
        }
    }

    fn find_command(&self, chain: &[&str], seq: &str) -> Found {
        match self.keymaps.lookup(chain, seq) {
            Lookup::Command(name) if self.registry.get(name).is_none() && self.registry.has(name) => Found::Script(name.into()),
            Lookup::Command(name) => self.registry.get(name).map_or_else(|| Found::Unknown(name.into()), |c| Found::Run(c, crate::mc::per_cursor(name))),
            Lookup::Prefix => Found::Prefix,
            Lookup::None => Found::Nothing,
        }
    }

    /// One key press. `text` is what the key types; insert mode and the palette use it.
    pub fn key(&mut self, key: &str, text: Option<&str>) {
        self.status.all = false;
        if std::mem::take(&mut self.status.keys) && key == "escape" {
            return; // closes the menu only
        }
        self.lsp.hover = None;
        // Only typed keys: not those a macro or `.` replays.
        if self.vim.macro_depth == 0
            && !self.vim.replaying
            && !self.vim.mc_replaying
            && let Some((_, keys)) = &mut self.vim.macro_rec
        {
            keys.push((key.into(), text.map(Into::into)));
        }
        if self.search.confirm.is_some() {
            if let Found::Run(cmd, _) = self.find_command(&["confirm"], key) {
                self.run(cmd);
            }
            return;
        }
        if self.menu.is_some() {
            if let Found::Run(cmd, _) = self.find_command(&["menu"], key) {
                self.run(cmd);
            }
            return;
        }
        if self.files.is_some() && self.palette.is_none() {
            let Some(fm) = &mut self.files else { return };
            let typing = fm.typing;
            let layer = if typing { "files.search" } else { fm.layer() };
            let seq = format!("{}{key}", std::mem::take(&mut fm.seq));
            self.vim.pending.clear();
            match self.find_command(&[layer], &seq) {
                Found::Prefix => {
                    self.vim.pending = seq.replace("space", "␣");
                    self.files.as_mut().expect("checked").seq = seq + " ";
                }
                Found::Run(cmd, _) => self.run(cmd),
                Found::Script(name) => self.call_command(&name),
                Found::Unknown(name) => self.message = format!("unknown command {name}"),
                _ if typing && text.is_some() => self.files_search_edit(text),
                _ => {}
            }
            return;
        }
        if self.palette.is_some() {
            // Recorded too, so `.` repeats `d/foo<Enter>`.
            let typed = self.palette.as_ref().is_some_and(|p| p.typed());
            self.vim.mc_keys.clear(); // a command through the palette stays at the view's cursor
            let layers: &[&str] = match self.palette.as_ref().map(|p| p.kind) {
                Some(PaletteKind::Keymap | PaletteKind::About) if typed => &["keymap.search", "palette"],
                Some(PaletteKind::Keymap | PaletteKind::About) => &["keymap", "palette"],
                Some(PaletteKind::Ex | PaletteKind::ProjectPath | PaletteKind::Compile) => &["cmdline", "palette"],
                Some(PaletteKind::NewProject | PaletteKind::UseProject | PaletteKind::FileNames) => &["question", "palette"],
                Some(PaletteKind::ClearHistory(_)) => &["question"], // Enter, pressed to run the command, is no yes
                Some(PaletteKind::Color) => &["color", "palette"],
                _ if typed => &["palette"],
                _ => &["picker", "palette"],
            };
            match self.find_command(layers, key) {
                Found::Run(cmd, _) => {
                    self.record(Input::Key(key.into()));
                    self.run(cmd);
                }
                Found::Script(name) => self.call_command(&name),
                Found::Unknown(name) => self.message = format!("unknown command {name}"),
                _ => {
                    if let (Some(t), Some(p), true) = (text, &mut self.palette, typed) {
                        p.type_text(t);
                        p.refresh();
                        self.record(Input::Text(t.into()));
                        self.picker_input_changed();
                    }
                }
            }
        } else if self.buf().term.as_ref().is_some_and(|t| t.input) {
            self.terminal_key(key, text);
        } else {
            if self.vim.rec.is_none() && !self.vim.replaying && !self.vim.mc_replaying && self.vim.mode == Mode::Normal && self.idle() {
                self.vim.rec = Some((Vec::new(), self.view().buf, self.buf().version));
            }
            // Keys a macro or `.` replays are repeated at the cursors as the `@a` or `.` they came from.
            let mc = !self.buf().cursors.is_empty() && !self.vim.mc_replaying && (self.vim.typing.is_some() || !self.vim.replaying && self.vim.macro_depth == 0);
            if mc && self.vim.mc_keys.is_empty() {
                (self.vim.mc_mode, self.vim.mc_buf, self.vim.mc_step, self.vim.mc_local, self.vim.mc_fresh) = (self.vim.mode, self.view().buf, self.buf().step(), false, self.vim.fresh_indent);
            }
            if self.vim.mode.is_visual() && self.idle() {
                self.vim.visual_at = Some((self.vim.rec.as_ref().map_or(0, |r| r.0.len()), self.extent()));
            }
            self.dispatch(key, text);
            if !self.vim.mode.is_visual()
                && let Some((at, extent)) = self.vim.visual_at.take()
                && let Some((rec, ..)) = &mut self.vim.rec
            {
                rec.splice(..at.min(rec.len()), [Input::Select(extent)]);
            }
            if mc {
                self.mc_after(key, text);
            }
            if !self.idle() && key_char(key).is_some() {
                self.vim.pending.push_str(if key == "space" { "␣" } else { key });
            }
            if self.vim.mode.is_visual() {
                let v = self.view();
                let (bi, last) = (v.buf, (v.sel, self.vim.mode, v.want_col == Some(usize::MAX)));
                self.buffers[bi].visual = Some(last);
            }
        }
        if self.vim.once.is_some() && self.palette.is_none() && self.idle() && !self.vim.mode.is_visual() && !std::mem::take(&mut self.vim.once_new) {
            let at_end = self.vim.once.take() == Some(true);
            if self.vim.mode == Mode::Normal && !self.buf().special() {
                let (rope, head) = (&self.buf().rope, self.view().sel.head);
                let (l, col) = line_col(rope, head);
                self.enter_insert((at_end && col + 1 == line_len(rope, l)).then_some(head + 1));
            }
        }
        if self.idle() {
            self.vim.pending.clear(); // also when the keys opened a picker (`SPC f g`)
        }
        if self.palette.is_none()
            && self.idle()
            && self.vim.mode == Mode::Normal
            && self.vim.once.is_none()
            && let Some((rec, buf, version)) = self.vim.rec.take()
            && self.buffers.get(buf).is_some_and(|b| b.version != version)
        {
            self.vim.dot = rec;
        }
        // Also after the palette, which can run `edit.repeat`.
        if let Some(count) = self.vim.repeat.take() {
            self.replay(count);
        }
    }

    pub(crate) fn idle(&self) -> bool {
        let v = &self.vim;
        v.seq.is_empty() && v.count.is_none() && v.op.is_none() && !v.reg_prefix && v.register.is_none() && v.want_char.is_none()
    }

    fn record(&mut self, input: Input) {
        if let Some((r, ..)) = &mut self.vim.rec {
            r.push(input);
        }
    }

    fn dispatch(&mut self, key: &str, text: Option<&str>) {
        if let Some(f) = self.vim.want_char.take() {
            self.record(Input::Key(key.into()));
            match key_char(key) {
                Some(c) => {
                    f(self, c);
                    self.settle();
                }
                None => self.cancel(),
            }
            return;
        }
        if self.vim.reg_prefix {
            self.vim.reg_prefix = false;
            self.record(Input::Key(key.into()));
            self.vim.register = key_char(key).filter(|c| c.is_ascii_alphanumeric() || "\"-+*_".contains(*c));
            return;
        }
        let special = self.buf().special() && !self.selecting();
        let modal = !self.vim.mode.is_typing() || special;
        // Image and terminal buffers take digits and `"` as keys: no counts or registers there.
        if modal && self.vim.seq.is_empty() && !special {
            if let Some(d) = key_char(key).and_then(|c| c.to_digit(10)).filter(|d| *d != 0 || self.vim.count.is_some()) {
                self.vim.count = Some(self.vim.count.unwrap_or(0).saturating_mul(10).saturating_add(d as usize));
                self.record(Input::Key(key.into()));
                return;
            }
            if key == "\"" && self.vim.op.is_none() {
                self.vim.reg_prefix = true;
                self.record(Input::Key(key.into()));
                return;
            }
        }
        let seq = if self.vim.seq.is_empty() { key.to_string() } else { format!("{} {key}", self.vim.seq) };
        // The leader works on images too: `SPC` sequences come from Normal mode's bindings.
        let chain = if special && seq.starts_with("space") { &["text.normal"] } else { self.chain() };
        // A script's buffer: the layer of its name comes first, in every mode.
        let own = self.buf().label.as_deref().filter(|_| self.vim.op.is_none() && !self.resize_mode && self.grabbed().is_none()).map(|l| self.find_command(&[l], &seq));
        let found = match own {
            None | Some(Found::Nothing) => self.find_command(chain, &seq),
            Some(f) => f,
        };
        match found {
            Found::Script(name) => {
                self.vim.mc_local = true;
                self.vim.seq.clear();
                self.record(Input::Key(key.into()));
                self.call_command(&name);
                self.settle();
            }
            Found::Run(cmd, every) => {
                self.vim.mc_local |= !every;
                self.vim.seq.clear();
                self.record(Input::Key(key.into()));
                self.run(cmd);
                self.settle();
            }
            Found::Unknown(name) => {
                self.cancel();
                self.message = format!("unknown command {name}");
            }
            Found::Prefix => {
                self.vim.seq = seq;
                self.record(Input::Key(key.into()));
            }
            Found::Nothing if !modal => {
                self.vim.seq.clear();
                if let Some(t) = text {
                    self.record(Input::Text(t.into()));
                    if self.vim.mode == Mode::Replace { self.replace_text(t) } else { self.type_text(t) }
                }
            }
            Found::Nothing => self.cancel(),
        }
    }

    /// After a command: drop an unused count and register, keep Normal mode's cursor on a char.
    pub(crate) fn settle(&mut self) {
        if self.vim.op.is_none() && self.vim.want_char.is_none() {
            self.vim.count = None;
            self.vim.register = None;
        }
        if self.vim.mode == Mode::Normal && !self.view().sel.range().is_empty() {
            self.vim.mode = Mode::Visual;
        }
        if !self.vim.mode.is_typing() {
            self.clamp_cursor();
        }
    }

    pub(crate) fn cancel(&mut self) {
        let v = &mut self.vim;
        (v.seq, v.count, v.op, v.reg_prefix, v.register, v.want_char) = (String::new(), None, None, false, None, None);
    }

    pub(crate) fn clamp_cursor(&mut self) {
        let v = self.view();
        let rope = &self.buf().rope;
        let (l, col) = line_col(rope, v.sel.head);
        let last = motion::last_line(rope);
        let (l, col) = if l > last { (last, usize::MAX) } else { (l, col) }; // what follows the last line break is no line
        let n = line_len(rope, l);
        if col >= n.max(1) {
            let head = rope.line_to_char(l) + n.saturating_sub(1);
            let anchor = if self.vim.mode == Mode::Normal { head } else { v.sel.anchor };
            self.views[self.focus].sel = Sel { anchor, head };
        }
    }

    fn replay(&mut self, count: Option<usize>) {
        let mut inputs = self.vim.dot.clone();
        if let Some(n) = count {
            let digits = inputs.iter().take_while(|i| matches!(i, Input::Key(k) if key_char(k).is_some_and(|c| c.is_ascii_digit()))).count();
            inputs.splice(..digits, n.to_string().chars().map(|c| Input::Key(c.into())));
        }
        self.vim.replaying = true;
        for i in inputs {
            match i {
                Input::Key(k) => self.key(&k, None),
                Input::Text(t) => self.key("", Some(&t)),
                Input::Select(x) => self.select_extent(x),
            }
        }
        self.vim.replaying = false;
    }

    fn extent(&self) -> Extent {
        if let Some(b) = self.block() {
            return self.block_extent(b);
        }
        let r = self.view().sel.range();
        let rope = &self.buf().rope;
        let (a, b) = (rope.char_to_line(r.start), rope.char_to_line(r.end));
        let from = if a == b { r.start } else { rope.line_to_char(b) };
        Extent { mode: self.vim.mode, lines: b - a, chars: r.end - from, to_end: self.view().want_col == Some(usize::MAX) }
    }

    /// Selects as much from the cursor on as `x` says, as far as the text goes.
    fn select_extent(&mut self, x: Extent) {
        if x.mode == Mode::VisualBlock {
            return self.select_block(x);
        }
        let rope = &self.buf().rope;
        let head = self.view().sel.head;
        let l = (rope.char_to_line(head) + x.lines).min(motion::last_line(rope));
        let from = if x.lines == 0 { head } else { rope.line_to_char(l) };
        let end = rope.line_to_char(l) + line_len(rope, l).saturating_sub(1);
        let to = if x.to_end { end } else { (from + x.chars).min(end) };
        self.vim.mode = x.mode;
        self.set_sel(Sel { anchor: head, head: to.max(from.min(end)) });
        self.views[self.focus].want_col = x.to_end.then_some(usize::MAX);
    }

    /// `q` then a register: a-z or 0-9; A-Z appends to a-z.
    fn start_macro(&mut self, c: char) {
        if !c.is_ascii_alphanumeric() {
            return self.message = format!("not a macro register: {c}");
        }
        let r = c.to_ascii_lowercase();
        let keys = if c.is_ascii_uppercase() { self.vim.macros.get(&r).cloned().unwrap_or_default() } else { Vec::new() };
        self.vim.macro_rec = Some((r, keys));
        self.vim.recording = format!("recording @{r}");
    }

    /// `@` then a register (`@` for the last one played), count times.
    fn play_macro(&mut self, c: char) {
        let r = if c == '@' { self.vim.last_macro } else { Some(c.to_ascii_lowercase()) };
        let Some(keys) = r.and_then(|r| self.vim.macros.get(&r)).cloned() else {
            self.vim.failed = true;
            return self.message = format!("no macro in @{c}");
        };
        // One that plays itself ends when a motion fails; without a motion it never would.
        if self.vim.macro_depth >= 100 {
            self.vim.failed = true;
            return self.message = "macros nested over 100 deep: stopped".into();
        }
        let n = self.vim.count.take().unwrap_or(1);
        self.vim.last_macro = r;
        self.vim.rec = None; // `.` repeats the macro's last change, not the macro
        self.vim.macro_depth += 1;
        'plays: for _ in 0..n {
            for (k, t) in &keys {
                self.vim.failed = false;
                self.key(k, t.as_deref());
                if self.vim.failed {
                    break 'plays;
                }
            }
        }
        self.vim.macro_depth -= 1;
    }

    /// Count for a motion: its own times the operator's. `explicit` when either was typed.
    fn take_count(&mut self) -> (usize, bool) {
        let a = self.vim.count.take();
        let b = self.vim.op.and_then(|o| o.1);
        (a.unwrap_or(1).saturating_mul(b.unwrap_or(1)), a.is_some() || b.is_some())
    }

    pub(crate) fn go(&mut self, f: impl FnOnce(&Ctx) -> Target) {
        let (n, explicit) = self.take_count();
        let op = self.vim.op.take();
        let v = self.view();
        let rope = &self.buf().rope;
        let (line, col) = line_col(rope, v.sel.head);
        let ctx = Ctx { rope, buf: self.buf(), head: v.sel.head, line, col, want: v.want_col, n, explicit, rows: v.rows.max(1), op: op.map(|o| o.0) };
        let Some((to, want, kind)) = f(&ctx) else { return self.vim.failed = true };
        let head = ctx.head;
        let len = rope.len_chars();
        match op {
            Some((op, _)) => {
                let (a, b) = (head.min(to), head.max(to));
                let (r, linewise) = match kind {
                    Kind::Linewise => (line_range(rope, rope.char_to_line(a), rope.char_to_line(b)), true),
                    Kind::Inclusive => (a..(b + 1).min(len), false),
                    Kind::Exclusive => (a..b, false),
                };
                self.apply_op(op, r, linewise);
            }
            None => {
                let anchor = if self.vim.mode.is_visual() { v.sel.anchor } else { to };
                let bi = v.buf;
                self.buffers[bi].seal();
                self.views[self.focus].want_col = want;
                self.set_sel(Sel { anchor, head: to });
            }
        }
    }

    fn find(&mut self, ch: char, forward: bool, till: bool, repeat: bool) {
        if !repeat {
            self.vim.last_find = Some((ch, forward, till));
        }
        self.go(|c| {
            // Repeating `t` from just before a match must not find that match again.
            let from = match (repeat && till, forward) {
                (true, true) => c.head + 1,
                (true, false) => c.head.saturating_sub(1),
                _ => c.head,
            };
            motion::find(c.rope, from, ch, forward, till, c.n).map(|i| (i, None, if forward { Kind::Inclusive } else { Kind::Exclusive }))
        });
    }

    fn repeat_find(&mut self, reverse: bool) {
        match self.vim.last_find {
            Some((ch, fwd, till)) => self.find(ch, fwd != reverse, till, true),
            None => self.fail(),
        }
    }

    /// Gives the command up, and stops a macro.
    pub(crate) fn fail(&mut self) {
        self.cancel();
        self.vim.failed = true;
    }

    fn textobj(&mut self, f: fn(&Rope, usize) -> Option<Range<usize>>) {
        let Some(r) = f(&self.buf().rope, self.view().sel.head) else { return self.fail() };
        self.use_object(r, false);
    }

    /// A Visual selection that a text object grows (more than the char it starts with).
    fn grown(&self) -> Option<Sel> {
        Some(self.view().sel).filter(|s| self.vim.op.is_none() && self.vim.mode.is_visual() && s.head > s.anchor)
    }

    /// `iw` `aw` `iW` `aW`, count of them; in Visual mode the next ones after the selection.
    fn word_obj(&mut self, around: bool, big: bool) {
        let n = self.take_count().0;
        let rope = &self.buf().rope;
        let sel = self.grown();
        let Some(r) = motion::word_object(rope, sel.map_or(self.view().sel.head, |s| s.head + 1).min(rope.len_chars()), around, big, n) else { return self.fail() };
        self.use_object(sel.map_or(r.start, |s| s.anchor)..r.end, false);
    }

    /// `i(` and friends, the `count`th pair around; in Visual mode the next one out of the selected.
    /// What is inside braces on lines of their own is those lines, so `ci{` leaves the braces there.
    fn pair_obj(&mut self, open: char, close: char, around: bool) {
        let n = self.take_count().0;
        let rope = &self.buf().rope;
        let sel = self.grown();
        let inside = |p: &Range<usize>| {
            let (mut a, b) = (p.start + 1, p.end - 1);
            let first = rope.char(a) == '\n';
            let ls = rope.line_to_char(rope.char_to_line(b));
            let own = ls > a && rope.slice(ls..b).chars().all(|c| c == ' ' || c == '\t');
            a += (first && own) as usize;
            match own {
                true if a >= ls => (p.start + 1..b, false), // nothing between them
                true if first => (a..ls, true),
                true => (a..ls - 1, false),
                false => (a..b, false),
            }
        };
        let object = |p: &Range<usize>| if around { (p.clone(), false) } else { inside(p) };
        let mut pair = motion::pair_object(rope, sel.map_or(self.view().sel.head, |s| s.anchor), open, close, true);
        let mut left = n - 1;
        while let Some(p) = &pair {
            let r = object(p).0;
            let taken = sel.is_some_and(|s| s.anchor <= r.start && r.end <= s.head + 1);
            if !taken && left == 0 {
                break;
            }
            left -= !taken as usize;
            pair = motion::pair_around(rope, p, open, close);
        }
        let Some((r, lines)) = pair.map(|p| object(&p)) else { return self.fail() };
        self.use_object(r, lines);
    }

    /// Applies the pending operator to a text object, or selects it in Visual mode.
    fn use_object(&mut self, r: Range<usize>, linewise: bool) {
        if let Some((op, _)) = self.vim.op.take() {
            self.vim.count = None;
            return self.apply_op(op, r, linewise);
        }
        if !self.vim.mode.is_typing() && !r.is_empty() {
            self.vim.mode = match self.vim.mode {
                _ if linewise => Mode::VisualLine,
                Mode::VisualBlock => Mode::VisualBlock,
                _ => Mode::Visual,
            };
            self.set_sel(Sel { anchor: r.start, head: r.end - 1 });
        }
    }

    /// A tree-sitter text object (`function.outer`, ...). One that covers whole lines acts
    /// linewise, like `dap`, so `daf` takes the function's lines.
    fn ts_object(&mut self, name: &str) {
        let (bi, head) = (self.view().buf, self.view().sel.head);
        let b = &mut self.buffers[bi];
        let r = b.syntax.as_mut().and_then(|s| {
            s.parse(&b.rope);
            s.object(&b.rope, name, head)
        });
        let Some(r) = r.filter(|r| !r.is_empty()) else {
            self.message = format!("no {} here", name.split('.').next().unwrap_or(name));
            return self.fail();
        };
        let rope = &self.buf().rope;
        let (first, last) = (rope.char_to_line(r.start), rope.char_to_line(r.end - 1));
        let line_end = rope.line_to_char(last) + line_len(rope, last);
        let whole = r.start <= motion::first_non_blank(rope, first) && rope.slice(r.end.min(line_end)..line_end).chars().all(char::is_whitespace);
        if whole {
            return self.use_object(line_range(rope, first, last), true);
        }
        self.use_object(r, false);
    }

    /// The selected range in Visual modes (inclusive of the cursor char), and whether it is linewise.
    pub fn visual_range(&self) -> (Range<usize>, bool) {
        let rope = &self.buf().rope;
        let r = self.view().sel.range();
        if self.vim.mode == Mode::VisualLine {
            (line_range(rope, rope.char_to_line(r.start), rope.char_to_line(r.end)), true)
        } else {
            // After `$` with the line break.
            let nl = self.view().want_col == Some(usize::MAX) && line_len(rope, rope.char_to_line(r.end)) == line_col(rope, r.end).1 + 1;
            (r.start..(r.end + 1 + nl as usize).min(rope.len_chars()), false)
        }
    }

    pub(crate) fn swap_ends(&mut self) {
        let s = self.view().sel;
        self.views[self.focus].want_col = None;
        self.set_sel(Sel { anchor: s.head, head: s.anchor });
    }

    /// `gv`: selects what was selected last in this buffer.
    fn reselect(&mut self) {
        let Some((sel, mode, to_end)) = self.buf().visual else {
            self.message = "nothing was selected here yet".into();
            return self.fail();
        };
        let len = self.buf().rope.len_chars();
        self.vim.mode = mode;
        self.vim.block_cells = None;
        self.set_sel(Sel { anchor: sel.anchor.min(len), head: sel.head.min(len) });
        self.views[self.focus].want_col = to_end.then_some(usize::MAX);
    }

    /// Visual `X`, `S`, `R`, `Y`: the operator on whole lines; `X` and `Y` take only a block.
    fn visual_lines(&mut self, op: Op) {
        if self.vim.mode == Mode::VisualBlock && op != Op::Change {
            return self.operator(op);
        }
        self.vim.mode = Mode::VisualLine;
        self.operator(op);
    }

    /// Visual `D` and `C`: whole lines; in a block from its left side to the lines' ends.
    pub(crate) fn visual_to_end(&mut self, op: Op) {
        if self.vim.mode != Mode::VisualBlock {
            return self.visual_lines(op);
        }
        self.views[self.focus].want_col = Some(usize::MAX);
        self.operator(op);
    }

    /// Visual `I` and `A`: types before the selection, or after its last char.
    fn visual_insert(&mut self, after: bool) {
        if let Some(b) = self.block() {
            return self.block_insert(b, after);
        }
        let r = self.view().sel.range();
        let rope = &self.buf().rope;
        let (l, _) = line_col(rope, if after { r.end } else { r.start });
        let to = match after {
            true => (r.end + 1).min(rope.line_to_char(l) + line_len(rope, l)),
            false if self.vim.mode == Mode::VisualLine => rope.line_to_char(l),
            false => r.start,
        };
        self.enter_insert(Some(to));
    }

    /// `ip` and `ap`, count of them; in Visual mode the next ones after the selection.
    fn paragraph_obj(&mut self, around: bool) {
        let n = self.take_count().0;
        let rope = &self.buf().rope;
        let sel = self.grown();
        let line = rope.char_to_line(sel.map_or(self.view().sel.head, |s| s.head)) + sel.is_some() as usize;
        let Some(r) = motion::paragraph_object(rope, line, around, n) else { return self.fail() };
        let to = line_range(rope, r.start, r.end - 1);
        self.use_object(sel.map_or(to.start, |s| s.anchor)..to.end, true);
    }

    /// What the renderer highlights in view `vi`.
    pub fn sel_range(&self, vi: usize) -> Range<usize> {
        if vi == self.focus && let Some(r) = self.grabbed_range() {
            return r;
        }
        if vi == self.focus && self.vim.mode.is_visual() { self.visual_range().0 } else { self.views[vi].sel.range() }
    }

    pub(crate) fn operator(&mut self, op: Op) {
        if let Some(b) = self.block() {
            return self.block_op(b, op);
        }
        if self.vim.mode.is_visual() {
            let (r, linewise) = self.visual_range();
            self.vim.mode = Mode::Normal;
            if matches!(op, Op::Indent | Op::Outdent) {
                // Over a selection the count is how many steps, not how many lines.
                let steps = self.vim.count.take().unwrap_or(1);
                return self.shift_lines(r, op == Op::Outdent, steps);
            }
            return self.apply_op(op, r, linewise);
        }
        match self.vim.op.take() {
            // `dd`, `cc`, `yy`: count lines from the cursor.
            Some((o, c)) if o == op => {
                let n = c.unwrap_or(1).saturating_mul(self.vim.count.take().unwrap_or(1));
                let rope = &self.buf().rope;
                let last = motion::last_line(rope);
                let l = rope.char_to_line(self.view().sel.head).min(last);
                let r = line_range(rope, l, (l + n - 1).min(last));
                self.apply_op(op, r, true);
            }
            Some(_) => self.cancel(),
            None => self.vim.op = Some((op, self.vim.count.take())),
        }
    }

    /// `x`, `D`, `C`, `s`: an operator over a motion.
    fn op_motion(&mut self, op: Op, motion: &str) {
        self.vim.op = Some((op, self.vim.count.take()));
        if let Some(cmd) = self.registry.get(motion) {
            cmd(self);
        }
    }

    pub(crate) fn apply_op(&mut self, op: Op, mut r: Range<usize>, linewise: bool) {
        if r.is_empty() && !linewise {
            if op == Op::Change {
                self.enter_insert(None);
            }
            return;
        }
        let rope = &self.buf().rope;
        let len = rope.len_chars();
        if op == Op::Comment {
            // Whole lines whatever the motion; one that ends where a line starts does not take that line.
            return self.comment_lines(rope.char_to_line(r.start), rope.char_to_line(r.end.max(r.start + 1) - 1));
        }
        if op == Op::Reindent {
            return self.reindent(rope.char_to_line(r.start), rope.char_to_line(r.end.max(r.start + 1) - 1));
        }
        if matches!(op, Op::Indent | Op::Outdent) {
            return self.shift_lines(r, op == Op::Outdent, 1);
        }
        let (first, cur_line) = (rope.char_to_line(r.start), rope.char_to_line(self.view().sel.head));
        let mut text: String = rope.slice(r.clone()).into();
        let col = self.view().want_col.unwrap_or(line_col(rope, self.view().sel.head).1);
        // Where a yank leaves the cursor.
        let start = if !linewise { r.start } else if first < cur_line { rope.line_to_char(first) + col.min(line_len(rope, first)) } else { self.view().sel.head };
        if let Some(new) = op.cased(&text) {
            let bi = self.view().buf;
            self.buffers[bi].seal();
            // shortcut: a char whose other case has another length (ß -> SS) shifts the cursor; fine for code.
            return self.edit_at(r, &new, start, None);
        }
        let ends_nl = text.ends_with('\n');
        if linewise && !ends_nl {
            text.push('\n');
        }
        let fill = if linewise && op == Op::Change { indent(rope, first) } else { String::new() };
        self.store(op, text, linewise);
        let bi = self.view().buf;
        self.buffers[bi].seal();
        match op {
            Op::Yank => {
                self.mark_change(r.start, r.end.max(r.start + 1) - 1);
                self.set_sel(Sel::at(start));
            }
            Op::Delete => {
                // Deleting the last lines also takes the line break before them.
                if linewise && r.end == len && !ends_nl && r.start > 0 {
                    r.start -= 1;
                }
                self.edit_at(r.clone(), "", r.start, None);
                if linewise {
                    let rope = &self.buf().rope;
                    self.set_sel(Sel::at(motion::first_non_blank(rope, first.min(motion::last_line(rope)))));
                }
            }
            Op::Change => {
                if linewise && ends_nl {
                    r.end -= 1;
                }
                self.mark_change(r.start, r.start);
                self.vim.mode = Mode::Insert;
                self.vim.fresh_indent = linewise;
                let at = r.start + fill.chars().count();
                self.edit_at(r, &fill, at, None);
            }
            _ => unreachable!("returned above"),
        }
    }

    /// Writes a yank or delete to the chosen register, as Vim does: `"0` yanks, `"1`-`"9` line
    /// deletes, `"-` small deletes, `"A` appends to `"a`, `"+` is the system clipboard, `"_` drops it.
    pub(crate) fn store(&mut self, op: Op, text: String, linewise: bool) {
        self.store_reg(op, Reg { text, linewise, block: false });
    }

    pub(crate) fn store_reg(&mut self, op: Op, reg: Reg) {
        let regs = &mut self.vim.registers;
        let unnamed = match self.vim.register.take() {
            Some('_') => return,
            Some(c @ 'A'..='Z') => {
                let r = regs.entry(c.to_ascii_lowercase()).or_default();
                if reg.block && !r.text.is_empty() {
                    r.text.push('\n');
                }
                r.text.push_str(&reg.text);
                r.linewise |= reg.linewise;
                r.block |= reg.block;
                r.clone()
            }
            Some('+' | '*') => {
                self.clipboard.set(reg.text.clone());
                reg
            }
            Some(c) => {
                regs.insert(c, reg.clone());
                reg
            }
            None if op == Op::Yank => {
                regs.insert('0', reg.clone());
                reg
            }
            None if reg.linewise || reg.text.contains('\n') => {
                for i in (b'1'..b'9').rev() {
                    if let Some(r) = regs.remove(&(i as char)) {
                        regs.insert((i + 1) as char, r);
                    }
                }
                regs.insert('1', reg.clone());
                reg
            }
            None => {
                regs.insert('-', reg.clone());
                reg
            }
        };
        regs.insert('"', unnamed);
    }

    pub(crate) fn read_register(&mut self, c: char) -> Option<Reg> {
        match c {
            '+' | '*' => self.clipboard.get().map(|t| Reg { linewise: t.ends_with('\n'), text: t, block: false }),
            c => self.vim.registers.get(&c.to_ascii_lowercase()).cloned(),
        }
    }

    pub(crate) fn paste(&mut self, before: bool) {
        let name = self.vim.register.take().unwrap_or('"');
        let n = self.vim.count.take().unwrap_or(1);
        let Some(mut reg) = self.read_register(name).filter(|r| !r.text.is_empty()) else {
            self.message = format!("register {name} is empty");
            self.vim.failed = true;
            return;
        };
        let bi = self.view().buf;
        self.buffers[bi].seal();
        if self.vim.mode.is_visual() {
            if reg.block && self.vim.mode == Mode::VisualLine {
                reg = Reg { text: reg.text + "\n", linewise: true, block: false };
            }
            if reg.block || self.vim.mode == Mode::VisualBlock {
                return self.paste_over(reg, n, before);
            }
            // Replace the selection; what it held goes to the registers like a delete, except with `P`.
            let (r, linewise) = self.visual_range();
            self.vim.mode = Mode::Normal;
            let old: String = self.buf().rope.slice(r.clone()).into();
            if !before {
                self.store(Op::Delete, old, linewise);
            }
            let mut text = reg.text.repeat(n);
            if linewise && !reg.linewise {
                text.push('\n');
            } else if !linewise && reg.linewise {
                text.insert(0, '\n'); // lines stay lines
            }
            let at = r.start;
            return self.edit_at(r, &text, at, None);
        }
        self.put(reg, n, before);
    }

    /// `reg` `n` times at the cursor.
    pub(crate) fn put(&mut self, reg: Reg, n: usize, before: bool) {
        if reg.block {
            return self.put_block(&reg.text, n, before);
        }
        let rope = &self.buf().rope;
        let head = self.view().sel.head;
        let (l, _) = line_col(rope, head);
        let mut text = reg.text.repeat(n);
        let (at, cursor) = if reg.linewise {
            let mut at = rope.line_to_char(if before { l } else { l + 1 });
            if !before && l + 1 == rope.len_lines() {
                // Last line without a line break: start a new line.
                at = rope.len_chars();
                text.insert(0, '\n');
                text.pop();
            }
            let lead = text.chars().take_while(|c| *c == '\n').count().min(1);
            (at, at + lead + text.chars().skip(lead).take_while(|c| *c == ' ' || *c == '\t').count())
        } else {
            let end = rope.line_to_char(l) + line_len(rope, l);
            let at = if before { head } else { (head + 1).min(end) };
            // Vim: one line leaves the cursor on its last char, several on the first.
            (at, if text.contains('\n') { at } else { at + text.chars().count() - 1 })
        };
        self.edit_at(at..at, &text, cursor, None);
    }

    pub(crate) fn enter_insert(&mut self, to: Option<usize>) {
        let bi = self.view().buf;
        self.buffers[bi].seal();
        self.vim.mode = Mode::Insert;
        self.vim.typing = None;
        let to = to.unwrap_or(self.view().sel.head);
        self.set_sel(Sel::at(to));
        self.mark_change(to, to);
        self.vim.insert = self.vim.count.take().filter(|n| *n > 1).map(|n| (n, to, false));
    }

    pub(crate) fn escape(&mut self) {
        // `3ix<Esc>`: repeat what was typed, still inside the same undo step.
        if let Some((n, from, newline)) = self.vim.insert.take().filter(|_| self.vim.mode == Mode::Insert) {
            let head = self.view().sel.head;
            if head > from {
                let typed: String = self.buf().rope.slice(from..head).into();
                let copy = if newline { format!("\n{typed}") } else { typed };
                let text = copy.repeat(n - 1);
                self.edit_at(head..head, &text, head + text.chars().count(), None);
            }
        }
        let was = self.vim.mode;
        self.drop_fresh_indent();
        if was == Mode::Normal && self.idle() {
            self.mc_clear();
        }
        self.cancel();
        self.vim.mode = Mode::Normal;
        self.buffers.iter_mut().for_each(|b| b.snippet = None);
        let bi = self.view().buf;
        self.buffers[bi].seal();
        let head = self.view().sel.head;
        let (_, col) = line_col(&self.buf().rope, head);
        self.views[self.focus].want_col = None;
        self.set_sel(Sel::at(if was.is_typing() && col > 0 { head - 1 } else { head }));
        self.block_typed();
    }

    /// Takes away the indentation of a line left with nothing typed on it.
    pub(crate) fn drop_fresh_indent(&mut self) {
        if !std::mem::take(&mut self.vim.fresh_indent) {
            return;
        }
        let rope = &self.buf().rope;
        let head = self.view().sel.head;
        let l = rope.char_to_line(head);
        let (start, end) = (rope.line_to_char(l), rope.line_to_char(l) + line_len(rope, l));
        if head == end && start < end && motion::first_non_blank(rope, l) == end {
            self.edit_at(start..end, "", start, None);
        }
    }

    /// Insert mode's Ctrl+W (`word`) and Ctrl+U: deletes back to the word's start, or all that was
    /// typed in the line, else its text up to the cursor. Neither goes past where typing began at once.
    fn delete_back(&mut self, word: bool) {
        let rope = &self.buf().rope;
        let head = self.view().sel.head;
        let (l, col) = line_col(rope, head);
        let start = rope.line_to_char(l);
        let began = self.mark('[').filter(|p| p.0 == l && p.1 < col).map(|p| start + p.1);
        let text = motion::first_non_blank(rope, l);
        let to = match (col, word) {
            (0, _) => head.saturating_sub(1), // joins the line before
            (_, true) => motion::word_prev(rope, head, false).max(start).max(began.unwrap_or(0)),
            (_, false) => began.unwrap_or(if text < head { text } else { start }),
        };
        if to < head {
            self.edit_at(to..head, "", to, None);
        }
    }

    /// Insert mode's Ctrl+Delete: deletes to the end of the word after the cursor, or at the line's
    /// end the break.
    fn delete_word_forward(&mut self) {
        let rope = &self.buf().rope;
        let head = self.view().sel.head;
        let l = rope.char_to_line(head);
        let end = rope.line_to_char(l) + line_len(rope, l);
        let to = if head < end { motion::past_word(rope, head).min(end) } else { rope.line_to_char((l + 1).min(rope.len_lines())) };
        if to > head {
            self.edit_at(head..to, "", head, None);
        }
    }

    /// Insert mode's Ctrl+T and Ctrl+D: the line a step right or left, the cursor staying on its text.
    fn shift_typed(&mut self, left: bool) {
        let rope = &self.buf().rope;
        let head = self.view().sel.head;
        let l = rope.char_to_line(head);
        let (start, old) = (rope.line_to_char(l), indent(rope, l));
        let new = if left { step_left(&old).to_string() } else { format!("{old}{}", self.step_right(&old)) };
        let (was, is) = (old.chars().count(), new.chars().count());
        self.edit_at(start..start + was, &new, (head + is).saturating_sub(was).max(start), None);
    }

    /// One more step of indentation for a line indented by `ws`: a line without takes the file's, a
    /// tab when its first indented line has one.
    pub(crate) fn step_right(&self, ws: &str) -> &'static str {
        let tabs = || self.buf().rope.lines().find_map(|l| l.get_char(0).filter(|c| matches!(c, ' ' | '\t'))) == Some('\t');
        if ws.contains('\t') || (ws.is_empty() && tabs()) { "\t" } else { "    " }
    }

    /// Insert mode's Ctrl+R: types what is in register `c`.
    fn insert_register(&mut self, c: char) {
        let Some(reg) = self.read_register(c).filter(|r| !r.text.is_empty()) else {
            return self.message = format!("register {c} is empty");
        };
        let head = self.view().sel.head;
        self.vim.fresh_indent = false;
        self.edit_at(head..head, &reg.text, head + reg.text.chars().count(), None);
    }

    /// Enters Replace mode, or switches between Insert and Replace (the Insert key).
    fn replace_mode(&mut self, toggle: bool) {
        match self.vim.mode {
            Mode::Replace if toggle => self.vim.mode = Mode::Insert,
            Mode::Insert if toggle => self.vim.mode = Mode::Replace,
            _ => {
                self.enter_insert(None);
                self.vim.insert = None; // shortcut: `3Rab` replaces once; repeat it when someone misses it.
                self.vim.mode = Mode::Replace;
            }
        }
        self.vim.replaced.clear();
    }

    /// Replace mode typing: overwrite the char under the cursor, append at the line end.
    fn replace_text(&mut self, t: &str) {
        self.message.clear();
        for c in t.chars() {
            let rope = &self.buf().rope;
            let head = self.view().sel.head;
            let (l, _) = line_col(rope, head);
            let old = (head < rope.line_to_char(l) + line_len(rope, l)).then(|| rope.char(head));
            let end = head + old.is_some() as usize;
            self.edit_at(head..end, c.encode_utf8(&mut [0; 4]), head + 1, None);
            self.vim.replaced.push((head, old));
        }
    }

    /// Replace mode Backspace: step left, putting back what this session overwrote there.
    pub(crate) fn replace_backspace(&mut self) {
        let head = self.view().sel.head;
        match self.vim.replaced.last() {
            Some(&(at, old)) if at + 1 == head => {
                self.vim.replaced.pop();
                let text = old.map(String::from).unwrap_or_default();
                self.edit_at(at..head, &text, at, None);
            }
            _ => {
                let start = self.buf().rope.line_to_char(self.buf().rope.char_to_line(head));
                self.set_sel(Sel::at(head.saturating_sub(1).max(start)));
            }
        }
    }

    pub(crate) fn visual(&mut self, mode: Mode) {
        self.vim.block_cells = None;
        if self.vim.mode == mode {
            self.vim.mode = Mode::Normal;
            let head = self.view().sel.head;
            return self.set_sel(Sel::at(head));
        }
        if self.vim.mode == Mode::Normal {
            let head = self.view().sel.head;
            self.set_sel(Sel::at(head));
        }
        self.vim.mode = mode;
    }

    fn open_line(&mut self, below: bool) {
        let rope = &self.buf().rope;
        let l = rope.char_to_line(self.view().sel.head);
        let base = indent(rope, l);
        if below {
            let end = rope.line_to_char(l) + line_len(rope, l);
            let ind = self.indent_for(end, l + 1, false, &base);
            self.enter_insert(Some(end));
            self.edit_at(end..end, &format!("\n{ind}"), end + 1 + ind.chars().count(), None);
            self.vim.fresh_indent = true;
        } else {
            let start = rope.line_to_char(l);
            let ind = self.indent_for(motion::first_non_blank(rope, l), l, false, &base);
            self.enter_insert(Some(start));
            if let Some(i) = &mut self.vim.insert {
                i.2 = true;
            }
            self.edit_at(start..start, &format!("{ind}\n"), start + ind.chars().count(), None);
            self.vim.fresh_indent = true;
        }
    }

    fn replace_char(&mut self, c: char) {
        let n = self.vim.count.take().unwrap_or(1);
        let rope = &self.buf().rope;
        let head = self.view().sel.head;
        if let Some(b) = self.block() {
            return self.block_replace(b, c);
        }
        if self.vim.mode.is_visual() {
            let r = self.visual_range().0;
            let new: String = rope.slice(r.clone()).chars().map(|old| if old == '\n' { old } else { c }).collect();
            self.vim.mode = Mode::Normal;
            let bi = self.view().buf;
            self.buffers[bi].seal();
            return self.edit_at(r.clone(), &new, r.start, None);
        }
        let (l, col) = line_col(rope, head);
        if col + n > line_len(rope, l) {
            return self.fail();
        }
        let bi = self.view().buf;
        self.buffers[bi].seal();
        self.edit_at(head..head + n, &c.to_string().repeat(n), head + n - 1, None);
    }

    /// `~`: toggles the case of `count` chars (or the Visual selection) and moves past them.
    fn toggle_case(&mut self) {
        if self.vim.mode == Mode::VisualBlock {
            return self.operator(Op::ToggleCase);
        }
        let n = self.vim.count.take().unwrap_or(1);
        let rope = &self.buf().rope;
        let head = self.view().sel.head;
        let (r, cursor) = if self.vim.mode.is_visual() {
            let (r, _) = self.visual_range();
            self.vim.mode = Mode::Normal;
            (r.clone(), r.start)
        } else {
            let (l, _) = line_col(rope, head);
            let end = (head + n).min(rope.line_to_char(l) + line_len(rope, l));
            (head..end, end)
        };
        let text = Op::ToggleCase.cased(&self.buf().rope.slice(r.clone()).to_string()).expect("a case operator");
        let bi = self.view().buf;
        self.buffers[bi].seal();
        self.edit_at(r, &text, cursor, None);
    }

    /// `>` and `<`: moves the lines of `r` `steps` steps right, or left as far as they go; the cursor
    /// goes to the first one's text. Blank lines stay.
    pub(crate) fn shift_lines(&mut self, r: Range<usize>, left: bool, steps: usize) {
        let rope = &self.buf().rope;
        let (first, last) = (rope.char_to_line(r.start), rope.char_to_line(r.end.max(r.start + 1) - 1));
        let (from, to) = (rope.line_to_char(first), rope.line_to_char(last) + line_len(rope, last));
        let text = rope.slice(from..to).to_string();
        let new: Vec<String> = text.split('\n').map(|l| self.shifted(l, left, steps)).collect();
        let cursor = from + new[0].chars().take_while(|c| matches!(c, ' ' | '\t')).count();
        let new = new.join("\n");
        if new == text {
            self.set_sel(Sel::at(cursor));
            return self.clamp_cursor();
        }
        let bi = self.view().buf;
        self.buffers[bi].seal();
        self.edit_at(from..to, &new, cursor, None);
        self.clamp_cursor();
    }

    /// `l` `steps` steps to the right or left; a blank one as it is.
    pub(crate) fn shifted(&self, l: &str, left: bool, steps: usize) -> String {
        let end = l.len() - l.trim_start().len();
        let (mut ws, rest) = l.split_at(end);
        if rest.is_empty() {
            return l.into();
        }
        let steps = steps.min(20); // a mistyped count is no reason to fill the memory
        if !left {
            return format!("{ws}{}{rest}", self.step_right(ws).repeat(steps));
        }
        for _ in 0..steps {
            ws = step_left(ws);
        }
        format!("{ws}{rest}")
    }

    /// `J`: joins `count` lines (at least two), or the selected ones, with single spaces.
    pub(crate) fn join(&mut self) {
        let mut n = self.vim.count.take().unwrap_or(2).max(2) - 1;
        if self.vim.mode.is_visual() {
            let r = self.view().sel.range();
            let rope = &self.buf().rope;
            n = (rope.char_to_line(r.end) - rope.char_to_line(r.start)).max(1);
            self.vim.mode = Mode::Normal;
            self.set_sel(Sel::at(r.start));
        }
        let bi = self.view().buf;
        self.buffers[bi].seal();
        for _ in 0..n {
            let rope = &self.buf().rope;
            let l = rope.char_to_line(self.view().sel.head);
            if l >= motion::last_line(rope) {
                break;
            }
            let end = rope.line_to_char(l) + line_len(rope, l);
            let next = rope.line_to_char(l + 1);
            let blanks = indent(rope, l + 1).chars().count();
            let sep = if line_len(rope, l + 1) == blanks || line_len(rope, l) == 0 { "" } else { " " };
            self.edit_at(end..next + blanks, sep, end, Some(Group::Deleting));
        }
        self.buffers[bi].seal();
    }

    pub(crate) fn open_palette(&mut self, kind: PaletteKind) {
        if kind == PaletteKind::Commands {
            let mut p = Palette::commands(self.registry.names(), &self.read_list("commands"));
            let chain: Vec<&str> = self.buf().label.as_deref().into_iter().chain(self.chain().iter().copied()).collect();
            p.keys = p.ids.iter().map(|c| self.keymaps.hint_for(&chain, c).unwrap_or_default()).collect();
            self.palette = Some(p);
            return;
        }
        let items = match kind {
            PaletteKind::Themes => self.themes.clone(),
            _ => Vec::new(),
        };
        let input = match (kind, self.buf().path.as_ref().and_then(|p| p.parent())) {
            (PaletteKind::Open, Some(dir)) if !dir.as_os_str().is_empty() => format!("{}/", dir.display()),
            _ => String::new(),
        };
        self.palette = Some(Palette::new(kind, items, input));
    }

    /// Opens the `:` line with `input`; from Visual mode it starts with the `'<,'>` range.
    pub(crate) fn command_line(&mut self, input: &str) {
        let range = if self.vim.mode.is_visual() {
            self.vim.mode = Mode::Normal;
            let head = self.view().sel.head;
            self.set_sel(Sel::at(head));
            "'<,'>"
        } else {
            ""
        };
        self.palette = Some(Palette::new(PaletteKind::Ex, Vec::new(), format!("{range}{input}")));
        self.ex_nav = None;
        self.ex_candidates();
    }

    fn palette_accept(&mut self) {
        let Some(p) = self.palette.take() else { return };
        self.search_typed_end();
        self.accept(&p);
        self.fade_out(p);
    }

    /// Keeps a closed palette for the UI to fade out, unless another one opened.
    pub(crate) fn fade_out(&mut self, mut p: Palette) {
        if self.palette.is_none() {
            p.job = None; // stop rg now, not when the fade ends
            self.closing = Some(p);
        }
    }

    fn accept(&mut self, p: &Palette) {
        if p.is_picker() {
            return self.picker_accept(p);
        }
        let item = p.selected_item().map(String::from);
        match p.kind {
            PaletteKind::Commands => {
                if let Some(name) = p.selected_id() {
                    self.push_list("commands", name);
                }
                if let Some(cmd) = p.selected_id().and_then(|n| self.registry.get(n)) {
                    cmd(self);
                    self.settle();
                } else if let Some(name) = p.selected_id().filter(|n| self.registry.has(n)) {
                    self.call_command(name);
                }
            }
            PaletteKind::Man => {
                if let Some(&(i, _)) = p.matches.get(p.selected) {
                    self.man_accept(i);
                }
            }
            PaletteKind::Docs | PaletteKind::DocsDownload | PaletteKind::DocsRemove => {
                if let Some(&(i, _)) = p.matches.get(p.selected) {
                    self.docs_accept(p.kind, i);
                }
            }
            PaletteKind::List => {
                if let (Some(&(i, _)), Some(item)) = (p.matches.get(p.selected), item) {
                    self.calls.push(crate::plugin::Call::Pick(p.list.0.clone(), item, i + 1));
                }
            }
            PaletteKind::Plugins => {
                if let Some(plugin) = p.matches.get(p.selected).and_then(|m| self.plugins.get(m.0)) {
                    self.calls.push(crate::plugin::Call::Toggle(plugin.name.clone()));
                }
            }
            PaletteKind::Themes => self.theme_request = item.or(Some(p.input.clone())).filter(|s| !s.is_empty()),
            PaletteKind::Open => match item {
                Some(dir) if dir.ends_with('/') => {
                    let input = format!("{}{dir}", p.dir_part());
                    self.palette = Some(Palette::new(PaletteKind::Open, Vec::new(), input));
                }
                Some(file) => self.open_path(&format!("{}{file}", p.dir_part())),
                None if !p.input.is_empty() => self.open_path(&p.input),
                None => {}
            },
            PaletteKind::Ex => {
                self.push_list("history", &p.input);
                self.ex(&p.input);
            }
            PaletteKind::Search => self.search_prompt(&p.input, true),
            PaletteKind::SearchBack => self.search_prompt(&p.input, false),
            PaletteKind::Rename => self.rename(&p.input),
            PaletteKind::CodeActions => {
                if let Some(&(i, _)) = p.matches.get(p.selected) {
                    self.run_code_action(i);
                }
            }
            PaletteKind::Completion => {}
            PaletteKind::FilesGo => {
                let (typed, _) = p.picked_folder();
                self.files_reveal(&palette::expand(&typed));
            }
            PaletteKind::FileNames => self.names_accept(),
            PaletteKind::FileNew => self.files_create(&p.input),
            PaletteKind::FileGitMove => self.files_git_move(&p.input),
            PaletteKind::FileRename => self.files_rename(&p.input),
            PaletteKind::Repo => self.git_repo_accept(p),
            PaletteKind::Project | PaletteKind::Projects | PaletteKind::NewProject | PaletteKind::ProjectName | PaletteKind::ProjectPath | PaletteKind::UseProject => self.project_accept(p),
            PaletteKind::ClearHistory(sure) => self.clear_history(sure),
            PaletteKind::Branch => self.git_branch_new(&p.input),
            PaletteKind::Remote => self.git_remote_add(&p.input),
            PaletteKind::Submodule(_) => self.git_submodule_add(p),
            PaletteKind::Debug(what) => self.debug_prompt(what, &p.input),
            PaletteKind::Compile => self.compile_set(&p.input),
            PaletteKind::Color => {
                if let Some(c) = &p.pick {
                    self.color_insert(c);
                }
            }
            PaletteKind::BuildDir => self.pick_build_dir(p),
            PaletteKind::BuildName => self.name_build_dir(&p.input),
            PaletteKind::Agent => {
                if let Some(row) = item {
                    self.ai_start(&row);
                }
            },
            _ => {} // pickers, above
        }
    }

    fn palette_backspace(&mut self) {
        let Some(p) = &mut self.palette else { return };
        // Backspace on an empty `:` or `/` line closes it, as in Vim; with the caret at the start of text, nothing.
        if !p.backspace() && p.input.is_empty() && matches!(p.kind, PaletteKind::Ex | PaletteKind::Search | PaletteKind::SearchBack) {
            if let Some(p) = self.palette.take() {
                self.fade_out(p);
            }
            self.search_typed_end();
            return self.cancel();
        }
        p.refresh();
        self.picker_input_changed();
    }

    /// `palette.delete_word`: in the open prompt, or the file manager's search.
    fn palette_delete_word(&mut self) {
        if let Some(p) = &mut self.palette {
            p.delete_word();
            p.refresh();
            self.picker_input_changed();
        } else if let Some(fm) = &mut self.files {
            let typed = fm.typed();
            typed.truncate(palette::last_word(typed));
            self.files_search_edit(Some("")); // lists again
        }
    }

    fn palette_delete_word_forward(&mut self) {
        let Some(p) = &mut self.palette else { return };
        p.delete_word_forward();
        p.refresh();
        self.picker_input_changed();
    }

    /// The `:` command line.
    pub(crate) fn ex(&mut self, line: &str) {
        self.vim.rec = None; // `.` does not repeat command lines
        let line = line.trim_start_matches([' ', ':']);
        let top = line.starts_with('0');
        let (range, line) = match self.ex_range(line) {
            Ok(r) => r,
            Err(e) => {
                self.message = e;
                return;
            }
        };
        if self.ex_lines(range, line.trim_start(), top) {
            return;
        }
        let line = line.trim();
        if self.substitute(range, line) {
            return;
        }
        if let Some((_, to)) = range {
            if line.is_empty() {
                let to = motion::first_non_blank(&self.buf().rope, to);
                return self.jump(|e| e.set_sel(Sel::at(to)));
            }
            self.message = format!("no range allowed: {line}");
            return;
        }
        let (cmd, arg) = line.split_once(char::is_whitespace).map_or((line, ""), |(c, a)| (c, a.trim()));
        let quit = |e: &mut Editor| {
            let dirty = e.dirty_names();
            if dirty.is_empty() {
                e.quit = true;
            } else {
                e.message = format!("unsaved: {} (add ! to discard)", dirty.join(", "));
            }
        };
        match cmd {
            "" => {}
            // A program waits for this file only: Prowl stays.
            "q" if !self.buf().waiting.is_empty() => self.close_buffer(),
            "q!" if !self.buf().waiting.is_empty() => self.remove_buffer(self.view().buf),
            "q" if self.views.len() > 1 => self.close_window(),
            "q" | "qa" => quit(self),
            "q!" | "qa!" => self.quit = true,
            "w" | "w!" if !arg.is_empty() => {
                self.save_as(arg, cmd == "w!");
            }
            "w" | "w!" => self.save(),
            "wq" | "x" | "wq!" | "x!" => {
                if arg.is_empty() || self.buf().path.is_some() {
                    self.save();
                } else if !self.save_as(arg, cmd.ends_with('!')) {
                    return;
                }
                if !self.buf().dirty() {
                    // `!`: quit even when other buffers have unsaved changes.
                    if !self.buf().waiting.is_empty() { self.close_buffer() } else if self.views.len() > 1 { self.close_window() } else if cmd.ends_with('!') { self.quit = true } else { quit(self) }
                }
            }
            "bd" | "bdelete" => self.close_buffer(),
            // `!`: unsaved changes are dropped without asking.
            "bd!" | "bdelete!" => {
                let bi = self.view().buf;
                if self.buf().dirty() { self.remove_buffer(bi) } else { self.close_buffer() }
            }
            "enew" => {
                if let Some(c) = self.registry.get("buffer.new") {
                    c(self);
                }
            }
            "e" if arg.is_empty() => self.open_palette(PaletteKind::Open),
            "e" => self.open_path(arg),
            "theme" if arg.is_empty() => self.open_palette(PaletteKind::Themes),
            "theme" => self.theme_request = Some(arg.into()),
            "noh" | "nohlsearch" => self.search_clear(),
            "about" => self.open_about(),
            "Man" | "man" => self.man_ex(arg),
            _ => {
                match self.registry.get(cmd) {
                    Some(c) => {
                        c(self);
                        self.settle();
                    }
                    None if self.registry.has(cmd) => self.call_command(cmd),
                    None => self.message = crate::poke::reply(cmd).map_or_else(|| format!("not a command: {cmd}"), String::from),
                }
            }
        }
    }

    pub fn open_path(&mut self, path: &str) {
        let path = palette::expand(path);
        let canon = std::fs::canonicalize(&path).ok();
        let open = self.buffers.iter().position(|b| b.path.as_ref().is_some_and(|p| *p == path || std::fs::canonicalize(p).ok() == canon && canon.is_some()));
        let i = match open {
            Some(i) => i,
            None => match crate::buffer::Buffer::open(&path) {
                Ok(b) => {
                    self.buffers.push(b);
                    self.buffers.len() - 1
                }
                Err(e) => {
                    self.message = format!("{}: {e}", path.display());
                    return;
                }
            },
        };
        self.vim.mode = Mode::Normal;
        // Opened from the file manager or a picker over it: the manager closes too.
        if let Some(fm) = self.files.take() {
            self.files_closing = Some(fm);
        }
        self.show_buffer(i);
        self.remember(&path);
        if open.is_none() {
            self.calls.push(crate::plugin::Call::Event("buffer.open"));
            self.attach_syntax(i); // after show_buffer, so a missing grammar's message stays
            self.attach_lsp(i);
        }
    }

    /// Files another `prowl` handed over, the first one shown; `wait` is dropped with the last of
    /// their buffers. They open in a pane with text when there is one: a terminal keeps its pane.
    pub fn open_handed(&mut self, files: &[std::path::PathBuf], wait: Option<std::os::unix::net::UnixStream>) {
        if files.is_empty() {
            return;
        }
        // What was open over the text, or half typed, was about that text.
        if let Some(p) = self.palette.take() {
            self.fade_out(p);
        }
        self.search_typed_end();
        self.cancel();
        self.menu_closing = self.menu.take().or(self.menu_closing.take());
        (self.search.confirm, self.resize_mode) = (None, false);
        if self.buf().special()
            && let Some(v) = self.views.iter().position(|v| !self.buffers[v.buf].special())
        {
            self.focus = v;
        }
        let (mut first, mut errors) = (None, Vec::new());
        for f in files {
            self.open_path(&f.to_string_lossy());
            let i = self.view().buf;
            let opened = self.buffers[i].path.as_ref().is_some_and(|p| p == f || std::fs::canonicalize(p).is_ok_and(|p| std::fs::canonicalize(f).is_ok_and(|f| p == f)));
            if opened {
                self.buffers[i].waiting.extend(wait.as_ref().and_then(|w| w.try_clone().ok()));
                first.get_or_insert(i);
            } else {
                errors.push(std::mem::take(&mut self.message));
            }
        }
        if let Some(i) = first.filter(|i| *i != self.view().buf) {
            self.show_buffer(i);
        }
        if !errors.is_empty() {
            self.message = errors.join("; ");
        }
    }

    pub fn mode_name(&self) -> &'static str {
        if self.resize_mode {
            return "RESIZE";
        }
        if self.grabbed().is_some() {
            return "GRAB";
        }
        if self.palette.as_ref().is_some_and(|p| matches!(p.kind, PaletteKind::Ex | PaletteKind::Search | PaletteKind::SearchBack)) {
            return "COMMAND";
        }
        if self.search.confirm.is_some() {
            return "CONFIRM";
        }
        if self.files.is_some() {
            return "FILES";
        }
        if self.buf().picture.is_some() {
            return "IMAGE";
        }
        if let Some(t) = &self.buf().term {
            return if t.input { "TERMINAL" } else { "NORMAL" };
        }
        if let Some(p) = self.buf().md.as_ref().filter(|_| !self.selecting()) {
            return if self.buf().man.is_some() { "MAN" } else if p.help { "HELP" } else if p.doc.is_some() { "DOCS" } else { "PREVIEW" };
        }
        if self.buf().build.is_some() {
            return "BUILD";
        }
        if self.buf().git.is_some() {
            return "GIT";
        }
        if self.buf().debug.is_some() {
            return "DEBUG";
        }
        if self.buf().dashboard.is_some() {
            return "START";
        }
        match self.vim.mode {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Replace => "REPLACE",
            Mode::Visual => "VISUAL",
            Mode::VisualLine => "V-LINE",
            Mode::VisualBlock => "V-BLOCK",
        }
    }
}

pub(crate) fn commands(m: &mut HashMap<&'static str, Command>) {
    use Kind::*;
    let cmds: &[(&'static str, Command)] = &[
        ("mode.normal", Editor::escape),
        ("mode.insert", |e| e.enter_insert(None)),
        ("mode.normal_once", |e| {
            let bi = e.view().buf;
            e.buffers[bi].seal();
            let rope = &e.buf().rope;
            let (l, col) = line_col(rope, e.view().sel.head);
            let end = col > 0 && col == line_len(rope, l);
            (e.vim.mode, e.vim.once, e.vim.once_new) = (Mode::Normal, Some(end), true);
        }),
        ("edit.delete_word_back", |e| e.delete_back(true)),
        ("edit.delete_to_line_start", |e| e.delete_back(false)),
        ("edit.delete_word_forward", Editor::delete_word_forward),
        ("edit.indent_line", |e| e.shift_typed(false)),
        ("edit.outdent_line", |e| e.shift_typed(true)),
        ("edit.insert_register", |e| e.vim.wait_char(Editor::insert_register)),
        ("mode.append", |e| {
            let rope = &e.buf().rope;
            let (l, _) = line_col(rope, e.view().sel.head);
            let end = rope.line_to_char(l) + line_len(rope, l);
            e.enter_insert(Some((e.view().sel.head + 1).min(end)));
        }),
        ("mode.insert_line_start", |e| {
            let rope = &e.buf().rope;
            e.enter_insert(Some(motion::first_non_blank(rope, rope.char_to_line(e.view().sel.head))));
        }),
        ("mode.append_line_end", |e| {
            let rope = &e.buf().rope;
            let l = rope.char_to_line(e.view().sel.head);
            e.enter_insert(Some(rope.line_to_char(l) + line_len(rope, l)));
        }),
        ("mode.replace", |e| e.replace_mode(false)),
        ("mode.toggle_replace", |e| e.replace_mode(true)),
        ("mode.visual", |e| e.visual(Mode::Visual)),
        ("mode.visual_line", |e| e.visual(Mode::VisualLine)),
        ("visual.swap_ends", Editor::swap_ends),
        ("edit.open_below", |e| e.open_line(true)),
        ("edit.open_above", |e| e.open_line(false)),
        ("op.delete", |e| e.operator(Op::Delete)),
        ("op.change", |e| e.operator(Op::Change)),
        ("op.yank", |e| e.operator(Op::Yank)),
        ("op.comment", |e| e.operator(Op::Comment)),
        ("op.indent", |e| e.operator(Op::Indent)),
        ("op.outdent", |e| e.operator(Op::Outdent)),
        ("op.reindent", |e| {
            if !e.vim.mode.is_visual() {
                return e.operator(Op::Reindent);
            }
            let (r, rope) = (e.view().sel.range(), &e.buf().rope);
            let (a, b) = (rope.char_to_line(r.start), rope.char_to_line(r.end));
            e.vim.mode = Mode::Normal;
            e.reindent(a, b);
        }),
        ("op.lowercase", |e| e.operator(Op::Lower)),
        ("op.uppercase", |e| e.operator(Op::Upper)),
        ("op.toggle_case", |e| e.operator(Op::ToggleCase)),
        ("visual.reselect", Editor::reselect),
        ("visual.delete_lines", |e| e.visual_lines(Op::Delete)),
        ("visual.change_lines", |e| e.visual_lines(Op::Change)),
        ("visual.yank_lines", |e| e.visual_lines(Op::Yank)),
        ("visual.insert", |e| e.visual_insert(false)),
        ("visual.append", |e| e.visual_insert(true)),
        ("textobj.inner_paragraph", |e| e.paragraph_obj(false)),
        ("textobj.a_paragraph", |e| e.paragraph_obj(true)),
        ("edit.delete_char", |e| e.op_motion(Op::Delete, "motion.right")),
        ("edit.delete_char_back", |e| e.op_motion(Op::Delete, "motion.left")),
        ("edit.delete_to_line_end", |e| e.op_motion(Op::Delete, "motion.line_end")),
        ("edit.change_to_line_end", |e| e.op_motion(Op::Change, "motion.line_end")),
        ("edit.substitute_char", |e| e.op_motion(Op::Change, "motion.right")),
        ("edit.yank_line", |e| {
            e.vim.op = Some((Op::Yank, e.vim.count.take()));
            e.operator(Op::Yank);
        }),
        ("edit.yank_to_line_end", |e| e.op_motion(Op::Yank, "motion.line_end")),
        ("edit.substitute_line", |e| {
            e.vim.op = Some((Op::Change, e.vim.count.take()));
            e.operator(Op::Change);
        }),
        ("edit.replace_char", |e| e.vim.want_char = Some(Editor::replace_char)),
        ("macro.record", |e| match e.vim.macro_rec.take() {
            Some((r, mut keys)) => {
                keys.pop(); // the key that stopped it
                e.vim.macros.insert(r, keys);
                e.vim.recording.clear();
            }
            None => e.vim.want_char = Some(Editor::start_macro),
        }),
        ("macro.play", |e| e.vim.want_char = Some(Editor::play_macro)),
        ("edit.join_lines", Editor::join),
        ("edit.toggle_case", Editor::toggle_case),
        ("edit.paste_after", |e| e.paste(false)),
        ("edit.paste_before", |e| e.paste(true)),
        ("edit.repeat", |e| {
            e.vim.rec = None;
            e.vim.repeat = Some(e.vim.count.take());
            // A block ends the other cursors: only at the view's.
            e.vim.mc_local |= e.vim.dot.iter().any(|i| matches!(i, Input::Select(x) if x.mode == Mode::VisualBlock));
        }),
        ("motion.left", |e| e.go(|c| if c.op.is_none() && c.col == 0 { None } else { ex(c.head.saturating_sub(c.n).max(c.rope.line_to_char(c.line))) })),
        ("motion.right", |e| e.go(|c| if c.op.is_none() && c.head + 1 >= c.line_end(c.line) { None } else { ex((c.head + c.n).min(c.line_end(c.line))) })),
        ("motion.down", |e| e.go(|c| c.lines(c.n as isize))),
        ("motion.up", |e| e.go(|c| c.lines(-(c.n as isize)))),
        ("motion.word_next", |e| e.go(|c| c.word_next(false))),
        ("motion.big_word_next", |e| e.go(|c| c.word_next(true))),
        ("motion.word_end", |e| e.go(|c| Some((c.repeat(|i| motion::word_end(c.rope, i, false)), None, Inclusive)))),
        ("motion.big_word_end", |e| e.go(|c| Some((c.repeat(|i| motion::word_end(c.rope, i, true)), None, Inclusive)))),
        ("motion.word_prev", |e| e.go(|c| ex(c.repeat(|i| motion::word_prev(c.rope, i, false))))),
        ("motion.big_word_prev", |e| e.go(|c| ex(c.repeat(|i| motion::word_prev(c.rope, i, true))))),
        ("motion.word_end_prev", |e| e.go(|c| Some((c.repeat(|i| motion::word_end_prev(c.rope, i, false)), None, Inclusive)))),
        ("motion.big_word_end_prev", |e| e.go(|c| Some((c.repeat(|i| motion::word_end_prev(c.rope, i, true)), None, Inclusive)))),
        ("motion.back", |e| e.go(|c| ex(c.head.saturating_sub(c.n)))),
        ("motion.column", |e| e.go(|c| ex((c.rope.line_to_char(c.line) + c.n - 1).min(c.line_end(c.line))))),
        ("motion.last_non_blank", |e| {
            e.go(|c| {
                let l = (c.line + c.n - 1).min(motion::last_line(c.rope));
                let blanks = (c.rope.line_to_char(l)..c.line_end(l)).rev().take_while(|&i| c.rope.char(i).is_whitespace()).count();
                Some(((c.line_end(l) - blanks).saturating_sub(1).max(c.rope.line_to_char(l)), None, Inclusive))
            })
        }),
        ("motion.line_first_non_blank", |e| e.go(|c| c.goto(c.line + c.n - 1))),
        ("motion.next_line", |e| e.go(|c| if c.line >= motion::last_line(c.rope) { None } else { c.goto(c.line + c.n) })),
        ("motion.prev_line", |e| e.go(|c| if c.line == 0 { None } else { c.goto(c.line.saturating_sub(c.n)) })),
        ("motion.screen_top", |e| {
            let top = e.view().scroll_y.target as usize;
            e.jump(|e| e.go(|c| c.goto((c.screen(top).0 + c.n - 1).min(c.screen(top).1))));
        }),
        ("motion.screen_middle", |e| {
            let top = e.view().scroll_y.target as usize;
            e.jump(|e| e.go(|c| c.goto((c.screen(top).0 + c.screen(top).1) / 2)));
        }),
        ("motion.screen_bottom", |e| {
            let top = e.view().scroll_y.target as usize;
            e.jump(|e| e.go(|c| c.goto((c.screen(top).1 + 1).saturating_sub(c.n).max(c.screen(top).0))));
        }),
        ("motion.line_start", |e| e.go(|c| ex(c.rope.line_to_char(c.line)))),
        ("motion.first_non_blank", |e| e.go(|c| ex(motion::first_non_blank(c.rope, c.line)))),
        ("motion.line_end", |e| {
            e.go(|c| {
                let l = (c.line + c.n - 1).min(motion::last_line(c.rope));
                Some((c.line_end(l), Some(usize::MAX), Exclusive))
            })
        }),
        ("motion.first_line", |e| e.jump(|e| e.go(|c| c.goto(if c.explicit { c.n - 1 } else { 0 })))),
        ("motion.last_line", |e| e.jump(|e| e.go(|c| c.goto(if c.explicit { c.n - 1 } else { usize::MAX })))),
        ("motion.paragraph_next", |e| e.jump(|e| e.go(|c| ex(c.repeat(|i| motion::paragraph(c.rope, i, true)))))),
        ("motion.paragraph_prev", |e| e.jump(|e| e.go(|c| ex(c.repeat(|i| motion::paragraph(c.rope, i, false)))))),
        ("motion.half_page_down", |e| e.go(|c| c.vertical(if c.explicit { c.n } else { (c.rows / 2).max(1) } as isize))),
        ("motion.half_page_up", |e| e.go(|c| c.vertical(-(if c.explicit { c.n } else { (c.rows / 2).max(1) } as isize)))),
        ("motion.page_down", |e| e.go(|c| c.vertical((c.rows * c.n) as isize))),
        ("motion.page_up", |e| e.go(|c| c.vertical(-((c.rows * c.n) as isize)))),
        ("motion.find_next", |e| e.vim.want_char = Some(|e, ch| e.find(ch, true, false, false))),
        ("motion.till_next", |e| e.vim.want_char = Some(|e, ch| e.find(ch, true, true, false))),
        ("motion.find_prev", |e| e.vim.want_char = Some(|e, ch| e.find(ch, false, false, false))),
        ("motion.till_prev", |e| e.vim.want_char = Some(|e, ch| e.find(ch, false, true, false))),
        // `50%`: that far down the file.
        ("motion.match_pair", |e| e.jump(|e| e.go(|c| if c.explicit { c.goto(((c.n.min(100) * (motion::last_line(c.rope) + 1)).div_ceil(100)).max(1) - 1) } else { motion::match_pair(c.rope, c.head).map(|i| (i, None, Inclusive)) }))),
        ("motion.repeat_find", |e| e.repeat_find(false)),
        ("motion.repeat_find_back", |e| e.repeat_find(true)),
        ("textobj.inner_word", |e| e.word_obj(false, false)),
        ("textobj.a_word", |e| e.word_obj(true, false)),
        ("textobj.inner_big_word", |e| e.word_obj(false, true)),
        ("textobj.a_big_word", |e| e.word_obj(true, true)),
        ("textobj.inner_double_quote", |e| e.textobj(|r, i| motion::quote_object(r, i, '"', false))),
        ("textobj.a_double_quote", |e| e.textobj(|r, i| motion::quote_object(r, i, '"', true))),
        ("textobj.inner_single_quote", |e| e.textobj(|r, i| motion::quote_object(r, i, '\'', false))),
        ("textobj.a_single_quote", |e| e.textobj(|r, i| motion::quote_object(r, i, '\'', true))),
        ("textobj.inner_backtick", |e| e.textobj(|r, i| motion::quote_object(r, i, '`', false))),
        ("textobj.a_backtick", |e| e.textobj(|r, i| motion::quote_object(r, i, '`', true))),
        ("textobj.inner_paren", |e| e.pair_obj('(', ')', false)),
        ("textobj.a_paren", |e| e.pair_obj('(', ')', true)),
        ("textobj.inner_bracket", |e| e.pair_obj('[', ']', false)),
        ("textobj.a_bracket", |e| e.pair_obj('[', ']', true)),
        ("textobj.inner_brace", |e| e.pair_obj('{', '}', false)),
        ("textobj.a_brace", |e| e.pair_obj('{', '}', true)),
        ("textobj.inner_angle", |e| e.pair_obj('<', '>', false)),
        ("textobj.a_angle", |e| e.pair_obj('<', '>', true)),
        ("textobj.a_function", |e| e.ts_object("function.outer")),
        ("textobj.inner_function", |e| e.ts_object("function.inner")),
        ("textobj.a_class", |e| e.ts_object("class.outer")),
        ("textobj.inner_class", |e| e.ts_object("class.inner")),
        ("textobj.a_parameter", |e| e.ts_object("parameter.outer")),
        ("textobj.inner_parameter", |e| e.ts_object("parameter.inner")),
        ("command.line", |e| match e.vim.count.take() {
            Some(n) if n > 1 => e.command_line(&format!(".,.+{}", n - 1)),
            Some(_) => e.command_line("."),
            None => e.command_line(""),
        }),
        ("palette.open", |e| e.open_palette(PaletteKind::Commands)),
        ("help.keymap", |e| {
            // The keys in effect here: the file manager's, or the chain of the buffer and mode it was opened from.
            let chain: Vec<&str> = match &e.files {
                Some(fm) => vec![fm.layer()],
                None => e.buf().label.as_deref().into_iter().chain(e.chain().iter().copied()).collect(),
            };
            let rows = e.keymaps.bindings(&chain);
            e.palette = Some(Palette::keymap(rows));
        }),
        ("help.about", Editor::open_about),
        ("plugin.list", |e| e.open_plugins(0)),
        ("theme.set", |e| e.open_palette(PaletteKind::Themes)),
        ("buffer.open", |e| e.open_palette(PaletteKind::Open)),
        ("palette.close", |e| {
            if let Some(p) = e.palette.take() {
                e.fade_out(p);
            }
            e.search_typed_end();
            e.cancel(); // an operator waiting for a `/` motion
        }),
        ("palette.accept", Editor::palette_accept),
        ("palette.complete", |e| e.palette.iter_mut().for_each(Palette::complete_or_step)),
        ("palette.next", |e| e.palette.iter_mut().for_each(|p| p.move_row(true))),
        ("palette.prev", |e| e.palette.iter_mut().for_each(|p| p.move_row(false))),
        ("palette.backspace", Editor::palette_backspace),
        ("palette.delete_word", Editor::palette_delete_word),
        ("palette.delete_word_forward", Editor::palette_delete_word_forward),
        ("palette.left", |e| e.palette.iter_mut().for_each(|p| p.move_caret(-1))),
        ("palette.right", |e| e.palette.iter_mut().for_each(|p| p.move_caret(1))),
        ("palette.word_left", |e| e.palette.iter_mut().for_each(|p| p.move_word(false))),
        ("palette.word_right", |e| e.palette.iter_mut().for_each(|p| p.move_word(true))),
        // The keymap popup's search, like the file manager's: Enter keeps the filter, Esc clears it.
        ("keymap.search", |e| e.palette.iter_mut().for_each(|p| (p.searching, p.hints) = (true, Vec::new()))),
        ("keymap.search_done", |e| e.palette.iter_mut().for_each(|p| (p.searching, p.hints) = (false, Vec::new()))),
        ("keymap.search_cancel", |e| {
            if let Some(p) = &mut e.palette {
                (p.searching, p.input, p.hints) = (false, String::new(), Vec::new());
                p.refresh();
            }
        }),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{buffer::Buffer, editor::Clipboard};

    struct Mem(Option<String>);
    impl Clipboard for Mem {
        fn get(&mut self) -> Option<String> {
            self.0.clone()
        }
        fn set(&mut self, t: String) {
            self.0 = Some(t);
        }
    }

    fn ed(text: &str) -> Editor {
        let mut e = Editor::new(vec![Buffer::new(text, None)], Box::new(Mem(None)));
        e.views[0].rows = 10;
        e
    }

    /// Types keys like a user: one char per key, `<name>` for named keys ("<esc>", "<C-r>").
    fn keys(e: &mut Editor, s: &str) {
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '<' {
                let name: String = chars.by_ref().take_while(|c| *c != '>').collect();
                let key = match name.as_str() {
                    "esc" => "escape".to_string(),
                    "cr" => "enter".to_string(),
                    "lt" => "<".to_string(),
                    "bs" => "backspace".to_string(),
                    n => n.to_string(),
                };
                e.key(&key, None);
            } else {
                let key = if c == ' ' { "space".to_string() } else { c.to_string() };
                e.key(&key, Some(&c.to_string()));
            }
        }
    }

    fn text(e: &Editor) -> String {
        e.buf().rope.to_string()
    }

    fn cursor(e: &Editor) -> (usize, usize) {
        line_col(&e.buf().rope, e.view().sel.head)
    }

    /// Types `keys` into `src`; what is left matches what `nvim --clean` leaves.
    fn as_nvim(src: &str, cases: &[(&str, &str)]) {
        for (k, want) in cases {
            let mut e = ed(src);
            keys(&mut e, k);
            assert_eq!(text(&e), *want, "{k}");
        }
    }

    #[test]
    fn line_commands() {
        let mut e = ed("a1\nb\na2\nc\na3");
        keys(&mut e, "jjma:g/a/normal A!<cr>");
        assert_eq!(text(&e), "a1!\nb\na2!\nc\na3!");
        keys(&mut e, "u");
        assert_eq!(text(&e), "a1\nb\na2\nc\na3", "one undo step");
        keys(&mut e, ":1m$<cr>");
        assert_eq!((text(&e).as_str(), e.mark('a').map(|m| m.0)), ("b\na2\nc\na3\na1", Some(1)), "no line break at the end is left so, marks move along");
        for (line, says) in [
            (":g/a/g/b/d", "do not go inside"),
            (":g/zz/d", "not found"),
            (":g", "pattern is missing"),
            (":2,4m2", "between themselves"),
            (":m", "a line is missing"),
            (":m99", "invalid range"),
            (":d 0", "not a register or a count"),
            (":sort k", "unknown flag k"),
            (":pu q", "register q is empty"),
            (":2,3w", "no range allowed"),
            (":normal", "keys are missing"),
        ] {
            keys(&mut e, &format!("{line}<cr>"));
            assert!(e.message.contains(says), "{line}: {}", e.message);
            assert_eq!(text(&e), "b\na2\nc\na3\na1", "{line}");
        }
        keys(&mut e, ":g/a/<cr>");
        assert_eq!(e.message, "3 lines found");
        keys(&mut e, ":g/a/s/a/aa/g<cr>");
        assert_eq!(e.message, "3 substitutions on 3 lines");
        keys(&mut e, "u");
        // What is left to do goes when it asks something.
        keys(&mut e, ":g/a/s/a/x/c<cr>y");
        assert_eq!((text(&e).as_str(), e.vim.each.is_none(), e.search.confirm.is_none()), ("b\nx2\nc\na3\na1", true, true));
        keys(&mut e, "qa:%normal @a<cr>q");
        assert!(e.vim.macro_depth == 0 && e.vim.mode == Mode::Normal);
        keys(&mut e, "@a");
        assert_eq!(e.vim.macro_depth, 0, "a macro that plays itself over all lines ends");
    }

    #[test]
    fn keys_do_what_they_do_in_neovim() {
        as_nvim("i = 0\nb c d\n", &[
            ("cwX<esc>", "X = 0\nb c d\n"),
            ("j2cwX<esc>", "i = 0\nX d\n"),
            ("dk", "i = 0\nb c d\n"),
            ("jdj", "i = 0\nb c d\n"),
            ("d9j", ""),
            ("xxx3u", "i = 0\nb c d\n"),
            ("xxx3u2<C-r>", "= 0\nb c d\n"),
            ("}iX<esc>", "i = 0\nb c Xd\n"),
            ("jd2aw", "i = 0\nd\n"),
            ("jd3iw", "i = 0\n d\n"),
            ("jviwiwd", "i = 0\n c d\n"),
            ("jvawawd", "i = 0\nd\n"),
            ("yiwjviwPwviwP", "i = 0\ni i d\n"),
            ("yyjviwp", "i = 0\n\ni = 0\n c d\n"),
            ("v$d", "b c d\n"),
            ("vlxj0.", "= 0\nc d\n"),
            ("2:s/$/;/<cr>", "i = 0;\nb c d;\n"),
        ]);
        as_nvim("f() {\n    a;\n    b;\n}\n", &[
            ("jci{X<esc>", "f() {\n    X\n}\n"),
            ("jdi{", "f() {\n}\n"),
            ("j>i{", "f() {\n        a;\n        b;\n}\n"),
            ("jo<esc>", "f() {\n    a;\n\n    b;\n}\n"),
            ("jA<cr><cr>x<esc>", "f() {\n    a;\n\n    x\n    b;\n}\n"),
            ("jcc<esc>", "f() {\n\n    b;\n}\n"),
            ("qaA!<esc>jq9@a", "f() {!\n    a;!\n    b;!\n}!\n"),
            ("jYP", "f() {\n    a;    a;\n    b;\n}\n"),
            ("2/;<cr>x", "f() {\n    a;\n    b\n}\n"),
        ]);
        as_nvim("(a (b) [c, [d]])\nx = \"s t\" + 1\n", &[
            ("fbd2i(", "()\nx = \"s t\" + 1\n"),
            ("fbva(i(d", "()\nx = \"s t\" + 1\n"),
            ("fdd2a[", "(a (b) )\nx = \"s t\" + 1\n"),
            ("jfsda\"", "(a (b) [c, [d]])\nx = + 1\n"),
        ]);
        as_nvim("  ab cd\n  ef gh\n\nij kl\n", &[
            ("dap", "ij kl\n"),
            ("dip", "\nij kl\n"),
            ("d2ap", ""),
            ("Gdap", "  ab cd\n  ef gh\n"),
            ("jcipX<esc>", "  X\n\nij kl\n"),
            ("vipipd", "ij kl\n"),
            ("VjJ", "  ab cd ef gh\n\nij kl\n"),
            ("wwvjrX", "  ab XX\nXXXXXXh\n\nij kl\n"),
            ("wveU", "  AB cd\n  ef gh\n\nij kl\n"),
            ("wvD", "  ef gh\n\nij kl\n"),
            ("wvYP", "  ab cd\n  ab cd\n  ef gh\n\nij kl\n"),
            ("wvCX<esc>", "  X\n  ef gh\n\nij kl\n"),
            ("wwveAX<esc>", "  ab cdX\n  ef gh\n\nij kl\n"),
            ("jwgUk", "  AB CD\n  EF GH\n\nij kl\n"),
            ("wgUww.", "  AB CD\n  ef gh\n\nij kl\n"),
            ("gUU", "  AB CD\n  ef gh\n\nij kl\n"),
            ("g~~guu", "  ab cd\n  ef gh\n\nij kl\n"),
            ("Vj>gv>", "          ab cd\n          ef gh\n\nij kl\n"),
            ("wve<esc>jgvd", "   cd\n  ef gh\n\nij kl\n"),
        ]);
        as_nvim("ab cd ef\n  gh  \nij\n", &[
            ("$gex", "ab c ef\n  gh  \nij\n"),
            ("$dge", "ab c\n  gh  \nij\n"),
            ("wdgE", "ad ef\n  gh  \nij\n"),
            ("jg_x", "ab cd ef\n  g  \nij\n"),
            ("4|x", "ab d ef\n  gh  \nij\n"),
            ("d+", "ij\n"),
            ("jd-", "ij\n"),
            ("d2_", "ij\n"),
            ("d<cr>", "ij\n"),
            ("<cr>x", "ab cd ef\n  h  \nij\n"),
            ("2+-x", "ab cd ef\n  h  \nij\n"),
            ("wd2<bs>", "acd ef\n  gh  \nij\n"),
            ("67%x", "ab cd ef\n  gh  \nj\n"),
            ("Lx", "ab cd ef\n  gh  \nj\n"),
            ("M^x", "ab cd ef\n  h  \nij\n"),
        ]);
        as_nvim("ab cd\n  ef gh\nij\nkl\n", &[
            ("majj'ax", "b cd\n  ef gh\nij\nkl\n"),
            ("wmaj`ax", "ab d\n  ef gh\nij\nkl\n"),
            ("majjd'a", "kl\n"),
            ("lmawwd`a", "aef gh\nij\nkl\n"),
            ("G``x", "b cd\n  ef gh\nij\nkl\n"),
            ("jjmaggOnew<esc>'ax", "new\nab cd\n  ef gh\nj\nkl\n"),
            ("jmagg:'a,$s/$/;/<cr>", "ab cd\n  ef gh;\nij;\nkl;\n"),
            ("wxG`.x", "ab \n  ef gh\nij\nkl\n"),
            ("yjGp`[ix<esc>", "ab cd\n  ef gh\nij\nkl\nxab cd\n  ef gh\n"),
            ("jwvey<esc>G`<lt>iX<esc>", "ab cd\n  Xef gh\nij\nkl\n"),
            ("3G<C-o>x", "b cd\n  ef gh\nij\nkl\n"),
            ("G3G<C-o><C-o><C-i>x", "ab cd\n  ef gh\nij\nl\n"),
        ]);
        as_nvim("ab cd\n    ef gh\nij\n", &[
            ("Afoo bar<C-w>x<esc>", "ab cdfoo x\n    ef gh\nij\n"),
            ("Afoo<C-u>x<esc>", "ab cdx\n    ef gh\nij\n"),
            ("A<C-u>x<esc>", "x\n    ef gh\nij\n"),
            ("A<C-w>x<esc>", "ab x\n    ef gh\nij\n"),
            ("Afoo<C-w><C-w>x<esc>", "ab x\n    ef gh\nij\n"),
            ("jI<C-w>x<esc>", "ab cd\nxef gh\nij\n"),
            ("jji<C-w>x<esc>", "ab cd\n    ef ghxij\n"),
            ("ywA <C-r>\"!<esc>", "ab cd ab !\n    ef gh\nij\n"),
            ("Ax<C-o>0y<esc>", "yab cdx\n    ef gh\nij\n"),
            ("Ax<C-o>hy<esc>", "ab cydx\n    ef gh\nij\n"),
            ("Ax<C-o>dby<esc>", "ab xy\n    ef gh\nij\n"),
            ("Ax<C-o>zzy<esc>", "ab cdxy\n    ef gh\nij\n"),
            ("Ax<C-o>:s/c/C/<cr>y<esc>", "yab Cdx\n    ef gh\nij\n"),
            ("ix<C-o>u<esc>", "ab cd\n    ef gh\nij\n"),
            ("Ax<C-o>vby<esc>", "ab cdx\n    ef gh\nij\n"),
            ("A<C-t>x<esc>", "    ab cdx\n    ef gh\nij\n"),
            ("jA<C-d>x<esc>", "ab cd\nef ghx\nij\n"),
            ("jo<C-d>x<esc>", "ab cd\n    ef gh\nx\nij\n"),
            ("A<C-h>x<C-[>x", "ab c\n    ef gh\nij\n"),
            ("Afoo <C-w>x<esc>j.", "ab cdx\n    ef ghx\nij\n"),
        ]);
        as_nvim("abcdef\nabcdef\nab\nabcdef\n", &[
            ("l<C-v>jld", "adef\nadef\nab\nabcdef\n"),
            ("ll<C-v>3jd", "abdef\nabdef\nab\nabdef\n"),
            ("l<C-v>jlyjj$p", "abcdef\nabcdef\nabbc\nabbccdef\n"),
            ("l<C-v>jl2yG$p", "abcdef\nabcdef\nab\nabcdefbc\n      bc\n"),
            ("ll<C-v>3jlyP", "abcdcdef\nabcdcdef\nab\nabcdcdef\n"),
            ("l<C-v>jly2p", "abbcbccdef\nabbcbccdef\nab\nabcdef\n"),
            ("ll<C-v>3jIXY<esc>", "abXYcdef\nabXYcdef\nabXY\nabXYcdef\n"),
            ("ll<C-v>3jAXY<esc>", "abcXYdef\nabcXYdef\nab XY\nabcXYdef\n"),
            ("ll<C-v>3j$AXY<esc>", "abcdefXY\nabcdefXY\nabXY\nabcdefXY\n"),
            ("ll<C-v>3jcXY<esc>iQ<esc>", "abXQYdef\nabXYdef\nabXY\nabXYdef\n"),
            ("l<C-v>jlD", "a\na\nab\nabcdef\n"),
            ("l<C-v>jlCxy<esc>", "axy\naxy\nab\nabcdef\n"),
            ("l<C-v>jlX", "adef\nadef\nab\nabcdef\n"),
            ("l<C-v>jlSxy<esc>", "xy\nab\nabcdef\n"),
            ("l<C-v>jlYP", "abcbcdef\nabcbcdef\nab\nabcdef\n"),
            ("l<C-v>jlrz", "azzdef\nazzdef\nab\nabcdef\n"),
            ("l<C-v>jl~", "aBCdef\naBCdef\nab\nabcdef\n"),
            ("l<C-v>jl2>", "a        bcdef\na        bcdef\nab\nabcdef\n"),
            ("l<C-v>jlohd", "def\ndef\nab\nabcdef\n"),
            ("l<C-v>jlOhd", "def\ndef\nab\nabcdef\n"),
            ("l<C-v>jld2j.", "adef\nadef\na\nadef\n"),
            ("l<C-v>jAxy<esc>2j.", "abxycdef\nabxycdef\nabxy\nabxycdef\n"),
            ("l<C-v>jcxy<esc>2ju", "abcdef\nabcdef\nab\nabcdef\n"),
            ("yl<C-v>jlp", "acdef\nacdef\nab\nabcdef\n"),
            ("yy<C-v>jlp", "cdef\ncdef\nabcdef\nab\nabcdef\n"),
            ("l<C-v>jlyggVp", "bc\nbc\nabcdef\nab\nabcdef\n"),
            ("l<C-v>jly<C-v>jlp", "abcdef\nabcdef\nab\nabcdef\n"),
            ("l<C-v>jld<esc>gvd", "af\naf\nab\nabcdef\n"),
            ("l<C-v>jl<C-v>x", "abcdef\nabdef\nab\nabcdef\n"),
            ("l<C-v>jiwd", "a\na\nab\nabcdef\n"),
            ("yiwll<C-v>jjp", "ababcdefdef\nababcdefdef\nababcdef\nabcdef\n"),
            ("qal<C-v>jIx<esc>q@a", "axxbcdef\naxxbcdef\nab\nabcdef\n"),
        ]);
        as_nvim("c 3\n  a 10\nb 2\na 1\nb 2\ne x\n", &[
            (":2,3d<cr>p", "c 3\na 1\n  a 10\nb 2\nb 2\ne x\n"),
            (":2d x<cr>\"xp", "c 3\nb 2\n  a 10\na 1\nb 2\ne x\n"),
            (":2d2<cr>", "c 3\na 1\nb 2\ne x\n"),
            (":$d<cr>", "c 3\n  a 10\nb 2\na 1\nb 2\n"),
            (":2,3y<cr>p", "c 3\n  a 10\nb 2\n  a 10\nb 2\na 1\nb 2\ne x\n"),
            (":1,2m$<cr>", "b 2\na 1\nb 2\ne x\nc 3\n  a 10\n"),
            ("jj:m0<cr>x", " 2\nc 3\n  a 10\na 1\nb 2\ne x\n"),
            ("jj:m-2<cr>", "c 3\nb 2\n  a 10\na 1\nb 2\ne x\n"),
            (":2,4m1<cr>", "c 3\n  a 10\nb 2\na 1\nb 2\ne x\n"),
            (":t.<cr>", "c 3\nc 3\n  a 10\nb 2\na 1\nb 2\ne x\n"),
            (":1,2t$<cr>", "c 3\n  a 10\nb 2\na 1\nb 2\ne x\nc 3\n  a 10\n"),
            (":t0<cr>", "c 3\nc 3\n  a 10\nb 2\na 1\nb 2\ne x\n"),
            (":1,3j<cr>", "c 3 a 10 b 2\na 1\nb 2\ne x\n"),
            (":2,3>><cr>", "c 3\n          a 10\n        b 2\na 1\nb 2\ne x\n"),
            ("yy:3pu<cr>", "c 3\n  a 10\nb 2\nc 3\na 1\nb 2\ne x\n"),
            ("yy:3pu!<cr>", "c 3\n  a 10\nc 3\nb 2\na 1\nb 2\ne x\n"),
            ("yy:0pu<cr>", "c 3\nc 3\n  a 10\nb 2\na 1\nb 2\ne x\n"),
            ("yiw:pu<cr>", "c 3\nc\n  a 10\nb 2\na 1\nb 2\ne x\n"),
            (":sort<cr>", "  a 10\na 1\nb 2\nb 2\nc 3\ne x\n"),
            (":sort!<cr>", "e x\nc 3\nb 2\nb 2\na 1\n  a 10\n"),
            (":sort n<cr>", "e x\na 1\nb 2\nb 2\nc 3\n  a 10\n"),
            (":sort! n<cr>", "  a 10\nc 3\nb 2\nb 2\na 1\ne x\n"),
            (":sort u<cr>", "  a 10\na 1\nb 2\nc 3\ne x\n"),
            (":2,4sort<cr>", "c 3\n  a 10\na 1\nb 2\nb 2\ne x\n"),
            (":g/a/d<cr>", "c 3\nb 2\nb 2\ne x\n"),
            (":v/a/d<cr>", "  a 10\na 1\n"),
            (":g!/a/d<cr>", "  a 10\na 1\n"),
            (":g/b/d<cr>u", "c 3\n  a 10\nb 2\na 1\nb 2\ne x\n"),
            (":g/b/s/2/9/<cr>", "c 3\n  a 10\nb 9\na 1\nb 9\ne x\n"),
            (":g/^/m0<cr>", "e x\nb 2\na 1\nb 2\n  a 10\nc 3\n"),
            (":g/b/t.<cr>", "c 3\n  a 10\nb 2\nb 2\na 1\nb 2\nb 2\ne x\n"),
            (":g/b/m$<cr>", "c 3\n  a 10\na 1\ne x\nb 2\nb 2\n"),
            (":g/a/j<cr>", "c 3\n  a 10 b 2\na 1 b 2\ne x\n"),
            (":1,3g/b/d<cr>", "c 3\n  a 10\na 1\nb 2\ne x\n"),
            (":g/b/-1d<cr>", "c 3\nb 2\nb 2\ne x\n"),
            (":%normal A;<cr>", "c 3;\n  a 10;\nb 2;\na 1;\nb 2;\ne x;\n"),
            (":%normal A;<cr>u", "c 3\n  a 10\nb 2\na 1\nb 2\ne x\n"),
            (":normal dw<cr>.", "\n  a 10\nb 2\na 1\nb 2\ne x\n"),
            (":g/b/normal ggdd<cr>", "b 2\na 1\nb 2\ne x\n"),
            (":g/a/normal cwX<cr>", "c 3\nXa 10\nb 2\nX 1\nb 2\ne x\n"),
            (":v/b/normal ix<cr>", "xc 3\nx  a 10\nb 2\nxa 1\nb 2\nxe x\n"),
            ("jVj:d<cr>", "c 3\na 1\nb 2\ne x\n"),
            ("jVj:normal Ax<cr>", "c 3\n  a 10x\nb 2x\na 1\nb 2\ne x\n"),
            ("/b<cr>:g//d<cr>", "c 3\n  a 10\na 1\ne x\n"),
            (":g/b/m0<cr>u", "c 3\n  a 10\nb 2\na 1\nb 2\ne x\n"),
        ]);
        as_nvim("a 9 b -5 c 0x0f 007\nx1y 9\n  10\n  10\n  10\nnone\n-3-4 v1.2\n", &[
            ("<C-a>", "a 10 b -5 c 0x0f 007\nx1y 9\n  10\n  10\n  10\nnone\n-3-4 v1.2\n"),
            ("20<C-x>", "a -11 b -5 c 0x0f 007\nx1y 9\n  10\n  10\n  10\nnone\n-3-4 v1.2\n"),
            ("w<C-a><C-a>.", "a 12 b -5 c 0x0f 007\nx1y 9\n  10\n  10\n  10\nnone\n-3-4 v1.2\n"),
            ("4w<C-a>", "a 9 b -4 c 0x0f 007\nx1y 9\n  10\n  10\n  10\nnone\n-3-4 v1.2\n"),
            ("$<C-a>", "a 9 b -5 c 0x0f 008\nx1y 9\n  10\n  10\n  10\nnone\n-3-4 v1.2\n"),
            ("f0<C-a>", "a 9 b -5 c 0x10 007\nx1y 9\n  10\n  10\n  10\nnone\n-3-4 v1.2\n"),
            ("f0<C-x><C-x>", "a 9 b -5 c 0x0d 007\nx1y 9\n  10\n  10\n  10\nnone\n-3-4 v1.2\n"),
            ("jl<C-a>", "a 9 b -5 c 0x0f 007\nx2y 9\n  10\n  10\n  10\nnone\n-3-4 v1.2\n"),
            ("5j<C-a>x", "a 9 b -5 c 0x0f 007\nx1y 9\n  10\n  10\n  10\none\n-3-4 v1.2\n"),
            ("6j<C-a>", "a 9 b -5 c 0x0f 007\nx1y 9\n  10\n  10\n  10\nnone\n-2-4 v1.2\n"),
            ("6jll<C-a>", "a 9 b -5 c 0x0f 007\nx1y 9\n  10\n  10\n  10\nnone\n-3-3 v1.2\n"),
            ("jjVjj<C-a>", "a 9 b -5 c 0x0f 007\nx1y 9\n  11\n  11\n  11\nnone\n-3-4 v1.2\n"),
            ("jjVjj2g<C-a>", "a 9 b -5 c 0x0f 007\nx1y 9\n  12\n  14\n  16\nnone\n-3-4 v1.2\n"),
            ("jjVjjg<C-x>", "a 9 b -5 c 0x0f 007\nx1y 9\n  9\n  8\n  7\nnone\n-3-4 v1.2\n"),
            ("jjVjj<C-a>.", "a 9 b -5 c 0x0f 007\nx1y 9\n  12\n  12\n  12\nnone\n-3-4 v1.2\n"),
            ("wwlvl<C-a>", "a 9 b -5 c 0x0f 007\nx1y 9\n  10\n  10\n  10\nnone\n-3-4 v1.2\n"),
            ("VGg<C-a>", "a 10 b -5 c 0x0f 007\nx3y 9\n  13\n  14\n  15\nnone\n3-4 v1.2\n"),
            ("w<C-a>u", "a 9 b -5 c 0x0f 007\nx1y 9\n  10\n  10\n  10\nnone\n-3-4 v1.2\n"),
            ("w5<C-a>3.", "a 17 b -5 c 0x0f 007\nx1y 9\n  10\n  10\n  10\nnone\n-3-4 v1.2\n"),
        ]);
        as_nvim("0xff 0xFF 0b101 0b1 0o17 #ff\n", &[
            ("<C-a>", "0x100 0xFF 0b101 0b1 0o17 #ff\n"),
            ("w<C-a>", "0xff 0x100 0b101 0b1 0o17 #ff\n"),
            ("2w3<C-a>", "0xff 0xFF 0b1000 0b1 0o17 #ff\n"),
            ("4w<C-a>", "0xff 0xFF 0b101 0b1 1o17 #ff\n"),
            ("f#<C-a>", "0xff 0xFF 0b101 0b1 0o17 #ff\n"),
        ]);
        as_nvim("-1\n099 010 -010 2026-12-23 1.5\n", &[
            ("<C-a>", "0\n099 010 -010 2026-12-23 1.5\n"),
            ("2<C-a>", "1\n099 010 -010 2026-12-23 1.5\n"),
            ("j<C-a>", "-1\n100 010 -010 2026-12-23 1.5\n"),
            ("jw<C-x>", "-1\n099 009 -010 2026-12-23 1.5\n"),
            ("j2w<C-a>", "-1\n099 010 -009 2026-12-23 1.5\n"),
            ("j$2b<C-a>", "-1\n099 010 -010 2026-12-23 2.5\n"),
            ("j$<C-a>", "-1\n099 010 -010 2026-12-23 1.6\n"),
        ]);
    }

    #[test]
    fn scrolling_keeps_the_cursor_in_view() {
        let mut e = ed(&"x\n".repeat(50)); // ten rows are shown
        let mut at = |k: &str| {
            keys(&mut e, k);
            (e.view().scroll_y.target as usize, cursor(&e).0)
        };
        assert_eq!(at("20Gzt"), (19, 19));
        assert_eq!(at("zb"), (10, 19));
        assert_eq!(at("<C-e>"), (11, 19));
        assert_eq!(at("12<C-e>"), (23, 23), "the cursor goes along at the top");
        assert_eq!(at("5<C-y>"), (18, 23));
        assert_eq!(at("9<C-y>"), (9, 18), "and at the bottom");
        assert_eq!(at("H"), (9, 9));
        assert_eq!(at("3H"), (9, 11));
        assert_eq!(at("L"), (9, 18));
        assert_eq!(at("M"), (9, 13));
        assert_eq!(at("3<C-d>"), (9, 16));
        assert_eq!(at("99<C-e>"), (49, 49), "up to the last line");
    }

    #[test]
    fn motions_counts_and_normal_cursor() {
        let mut e = ed("one two three\nfour\n");
        keys(&mut e, "$");
        assert_eq!(cursor(&e), (0, 12), "Normal mode stays on the last char");
        keys(&mut e, "j");
        assert_eq!(cursor(&e), (1, 3), "$ sticks to line ends");
        keys(&mut e, "j");
        assert_eq!(cursor(&e), (1, 3), "the empty line after the last break is not a line");
        keys(&mut e, "gg2w");
        assert_eq!(cursor(&e), (0, 8));
        keys(&mut e, "0fe;");
        assert_eq!(cursor(&e), (0, 11));
        keys(&mut e, ",");
        assert_eq!(cursor(&e), (0, 2));
        keys(&mut e, "2G");
        assert_eq!(cursor(&e), (1, 0));
    }

    #[test]
    fn operators_with_motions_and_text_objects() {
        let mut e = ed("foo bar baz\nqux\n");
        keys(&mut e, "dw");
        assert_eq!(text(&e), "bar baz\nqux\n");
        keys(&mut e, "w2x");
        assert_eq!(text(&e), "bar z\nqux\n");
        keys(&mut e, "0dw");
        keys(&mut e, "dw");
        assert_eq!(text(&e), "\nqux\n", "dw on the last word stops at the line end");
        let mut e = ed("call(a, \"b c\")\n");
        keys(&mut e, "fbdi\"");
        assert_eq!(text(&e), "call(a, \"\")\n");
        keys(&mut e, "ci(x<esc>");
        assert_eq!(text(&e), "call(x)\n");
        let mut e = ed("v = f(a)[1];\n");
        keys(&mut e, "ci(x<esc>0di[");
        assert_eq!(text(&e), "v = f(x)[];\n", "ci( and di[ before the pair jump to it");
        let mut e = ed("let foo = 1;\n");
        keys(&mut e, "wcwbar<esc>");
        assert_eq!(text(&e), "let bar = 1;\n", "cw changes to the word end");
        keys(&mut e, "u");
        assert_eq!(text(&e), "let foo = 1;\n", "change plus insert is one undo step");
        keys(&mut e, "dt;");
        assert_eq!(text(&e), "let ;\n");
    }

    #[test]
    fn linewise_operators_and_paste() {
        let mut e = ed("a\nb\nc\n");
        keys(&mut e, "ddp");
        assert_eq!(text(&e), "b\na\nc\n");
        assert_eq!(cursor(&e), (1, 0));
        keys(&mut e, "yyGp");
        assert_eq!(text(&e), "b\na\nc\na\n");
        keys(&mut e, "ggdj");
        assert_eq!(text(&e), "c\na\n");
        keys(&mut e, "Gdd");
        assert_eq!(text(&e), "c\n");
        let mut e = ed("x\ny");
        keys(&mut e, "jddP");
        assert_eq!(text(&e), "y\nx", "deleting the last line takes the break before it");
        let mut e = ed("    keep\n");
        keys(&mut e, "ccnew<esc>");
        assert_eq!(text(&e), "    new\n", "cc keeps the indent");
    }

    #[test]
    fn alt_backspace_deletes_a_word_in_prompts() {
        let mut e = ed("x\n");
        keys(&mut e, ":");
        for (typed, left) in [("e ~/dev/prowl/", "e ~/dev/"), ("foo_bar", "e ~/dev/foo_"), ("żółw  ", "e ~/dev/foo_")] {
            e.key("", Some(typed));
            e.key("A-backspace", None);
            assert_eq!(e.palette.as_ref().unwrap().input, left);
        }
        for _ in 0..4 {
            e.key("left", None);
        }
        e.key("A-delete", None); // before the caret only
        assert_eq!(e.palette.as_ref().unwrap().input, "e ~/foo_");
        for _ in 0..5 {
            e.key("A-backspace", None);
        }
        assert_eq!(e.palette.as_ref().unwrap().input, "foo_", "the prompt stays open");
        e.key("", Some("bar baz"));
        for _ in 0..4 {
            e.key("left", None);
        }
        e.key("C-backspace", None);
        assert_eq!(e.palette.as_ref().unwrap().input, " bazfoo_");
        e.key("C-delete", None);
        assert_eq!(e.palette.as_ref().unwrap().input, "");
        e.key("C-delete", None);
        assert!(e.palette.is_some());
    }

    #[test]
    fn alt_moves_while_typing() {
        let mut e = ed("  one two\nx\nlong line\n");
        keys(&mut e, "i");
        for (key, at) in [("w", (0, 2)), ("w", (0, 6)), ("e", (0, 9)), ("b", (0, 6)), ("e", (0, 9)), ("e", (1, 1)), ("j", (2, 1)), ("$", (2, 9)), ("k", (1, 1)), ("k", (0, 9)), ("0", (0, 0)), ("^", (0, 2)), ("l", (0, 3)), ("h", (0, 2))] {
            e.key(&format!("A-{key}"), Some(key));
            assert_eq!((cursor(&e), e.vim.mode, e.view().sel.range().len()), (at, Mode::Insert, 0), "Alt+{key}");
        }
        keys(&mut e, "a <A-w>b <esc>");
        assert_eq!(text(&e), "  a one b two\nx\nlong line\n");
        keys(&mut e, "u");
        assert_eq!(text(&e), "  a one two\nx\nlong line\n", "a move starts a new undo step, as the arrows do");
    }

    #[test]
    fn ctrl_backspace_and_delete_take_words_while_typing() {
        let mut e = ed("one two.three  \nfour\n");
        keys(&mut e, "wi<C-backspace>");
        assert_eq!(text(&e), "two.three  \nfour\n");
        keys(&mut e, "<C-delete>");
        assert_eq!(text(&e), ".three  \nfour\n");
        keys(&mut e, "<C-delete><C-delete>");
        assert_eq!(text(&e), "  \nfour\n");
        keys(&mut e, "<C-delete>");
        assert_eq!(text(&e), "\nfour\n", "blanks at the end, not the next line's word");
        keys(&mut e, "<C-delete><C-delete>");
        assert_eq!(text(&e), "\n", "the break, then the word");
        keys(&mut e, "<C-delete><C-delete>");
        assert_eq!(text(&e), "", "nothing left");
        keys(&mut e, "<esc>u");
        assert_eq!(text(&e), "one two.three  \nfour\n", "one undo step");
    }

    #[test]
    fn system_clipboard_keys_in_every_mode_and_prompt() {
        let mut e = ed("one two\nthree\n");
        // y and p stay inside Prowl.
        e.clipboard.set("OUT".into());
        keys(&mut e, "yyp");
        assert_eq!((e.buf().rope.to_string().as_str(), e.clipboard.get().as_deref()), ("one two\none two\nthree\n", Some("OUT")));
        keys(&mut e, "$");
        e.key("C-V", None); // Normal: after the cursor, as `p`
        assert_eq!(e.buf().rope.line(1).to_string(), "one twoOUT\n");
        keys(&mut e, "0ve");
        e.key("S-insert", None); // Visual: over the selection
        assert_eq!((e.buf().rope.line(1).to_string().as_str(), e.vim.mode), ("OUT twoOUT\n", Mode::Normal));
        keys(&mut e, "0i");
        e.key("C-V", None);
        assert_eq!(e.buf().rope.line(1).to_string(), "OUTOUT twoOUT\n");
        e.key("escape", None);

        keys(&mut e, "ggve");
        e.key("C-C", None);
        assert_eq!((e.clipboard.get().as_deref(), e.vim.mode), (Some("one"), Mode::Visual), "the last char too");
        e.key("escape", None);
        keys(&mut e, "V");
        e.key("C-C", None);
        assert_eq!(e.clipboard.get().as_deref(), Some("one two\n"));
        e.key("escape", None);

        // A prompt takes the first line, at the caret.
        e.clipboard.set("bcd\nmore".into());
        keys(&mut e, ":ae");
        e.key("left", None);
        e.key("C-V", None);
        assert_eq!(e.palette.as_ref().unwrap().input, "abcde");
        e.key("escape", None);

        // A buffer without text neither takes any nor empties the clipboard.
        let mut e = ed("");
        e.clipboard.set("bcd\nmore".into());
        e.start_dashboard();
        e.key("C-V", None);
        e.key("C-C", None);
        assert!(e.buf().rope.len_chars() == 0 && e.clipboard.get().as_deref() == Some("bcd\nmore"));
    }

    #[test]
    fn multiline_paste_from_the_clipboard() {
        let mut e = ed("x {\n    a\n}\n");
        e.clipboard.set("fn f() {\n    1\n}".into());
        keys(&mut e, "j$\"+p");
        assert_eq!(text(&e), "x {\n    afn f() {\n    1\n}\n}\n");
        assert_eq!(cursor(&e), (1, 5), "several lines: cursor at the start of the paste");
        keys(&mut e, "u");
        e.clipboard.set("fn f() {}\n".into());
        keys(&mut e, "\"+p");
        assert_eq!(text(&e), "x {\n    a\nfn f() {}\n}\n", "a trailing newline pastes as lines");
    }

    #[test]
    fn registers() {
        let mut e = ed("one two\nthree\n");
        keys(&mut e, "\"ayw");
        keys(&mut e, "w\"Ayw");
        assert_eq!(e.vim.registers[&'a'].text, "one two");
        assert!(!e.vim.registers.contains_key(&'0'), "a named yank leaves \"0 alone");
        keys(&mut e, "ywdd");
        assert_eq!(e.vim.registers[&'1'].text, "one two\n");
        assert_eq!(e.vim.registers[&'0'].text, "two", "yank register keeps the last yank");
        keys(&mut e, "x");
        assert_eq!(e.vim.registers[&'-'].text, "t", "small delete");
        keys(&mut e, "dd");
        assert_eq!(e.vim.registers[&'2'].text, "one two\n", "line deletes shift");
        keys(&mut e, "\"+yy\"_dd");
        assert_eq!(e.clipboard.get().as_deref(), Some("\n"));
        assert_eq!(e.vim.registers[&'"'].text, "\n", "black hole leaves the unnamed register");
        keys(&mut e, "\"ap");
        assert_eq!(text(&e), "one two");
    }

    #[test]
    fn a_yank_pastes_in_another_buffer() {
        let mut e = ed("one\ntwo\n");
        e.buffers.push(crate::buffer::Buffer::new("other\n", None));
        keys(&mut e, "yy");
        e.show_buffer(1);
        keys(&mut e, "p");
        assert_eq!(text(&e), "other\none\n");
        keys(&mut e, "ggyw");
        e.show_buffer(0);
        keys(&mut e, "P");
        assert_eq!(text(&e), "otherone\ntwo\n");
    }

    #[test]
    fn dot_repeats_the_last_change() {
        let mut e = ed("a b c d e\n");
        keys(&mut e, "dw..");
        assert_eq!(text(&e), "d e\n");
        let mut e = ed("x\ny\nz\n");
        keys(&mut e, "A;<esc>j.j.");
        assert_eq!(text(&e), "x;\ny;\nz;\n");
        keys(&mut e, "u");
        assert_eq!(text(&e), "x;\ny;\nz\n", "a repeat is one undo step");
        keys(&mut e, "ggjk.");
        assert_eq!(text(&e), "x;;\ny;\nz\n", "motions and undo do not replace the repeat");
        let mut e = ed("a b c d e f\n");
        keys(&mut e, "dw3.");
        assert_eq!(text(&e), "e f\n", "a count replaces the recorded one");
    }

    #[test]
    fn visual_mode() {
        let mut e = ed("hello world\nnext\n");
        keys(&mut e, "vllly");
        assert_eq!(e.vim.registers[&'0'].text, "hell");
        assert_eq!(e.vim.mode, Mode::Normal);
        keys(&mut e, "wviwd");
        assert_eq!(text(&e), "hello \nnext\n");
        keys(&mut e, "Vjd");
        assert_eq!(text(&e), "");
        let mut e = ed("aa bb\n");
        keys(&mut e, "yiwwviwp");
        assert_eq!(text(&e), "aa aa\n");
        assert_eq!(e.vim.registers[&'"'].text, "bb", "replaced text goes to the registers");
    }

    #[test]
    fn counted_insert_case_match_and_pending_keys() {
        let mut e = ed("a\nb\n");
        keys(&mut e, "3ix<esc>");
        assert_eq!(text(&e), "xxxa\nb\n");
        assert_eq!(cursor(&e), (0, 2));
        keys(&mut e, "u");
        assert_eq!(text(&e), "a\nb\n", "one undo step");
        keys(&mut e, "2oy<esc>");
        assert_eq!(text(&e), "a\ny\ny\nb\n");
        keys(&mut e, "G2Oz<esc>");
        assert_eq!(text(&e), "a\ny\ny\nz\nz\nb\n");
        let mut e = ed("f(Ab, c)\n");
        keys(&mut e, "%");
        assert_eq!(cursor(&e), (0, 7));
        keys(&mut e, "d%");
        assert_eq!(text(&e), "f\n");
        let mut e = ed("aBc\n");
        keys(&mut e, "2~");
        assert_eq!((text(&e), cursor(&e)), ("Abc\n".into(), (0, 2)));
        keys(&mut e, "0vl~");
        assert_eq!(text(&e), "aBc\n");
        keys(&mut e, "\"a2d");
        assert_eq!(e.vim.pending, "\"a2d");
        keys(&mut e, "<esc>");
        assert_eq!(e.vim.pending, "");
    }

    #[test]
    fn replace_mode() {
        let mut e = ed("abcd\nx\n");
        keys(&mut e, "lRXYZW<bs><bs><bs>Q");
        assert_eq!(text(&e), "aXQd\nx\n", "backspace restores, appended chars go away");
        keys(&mut e, "<esc>");
        assert_eq!((e.vim.mode, cursor(&e)), (Mode::Normal, (0, 2)));
        keys(&mut e, "u");
        assert_eq!(text(&e), "abcd\nx\n", "one undo step");
        keys(&mut e, "jRyz<esc>");
        assert_eq!(text(&e), "abcd\nyz\n", "past the line end it appends");
        keys(&mut e, "k0.");
        assert_eq!(text(&e), "yzcd\nyz\n", "dot repeats a replace");
        keys(&mut e, "<insert>a<insert>b<esc>");
        assert_eq!(text(&e), "yabcd\nyz\n", "Insert enters insert, then toggles to replace (b overwrites z)");
    }

    #[test]
    fn insert_commands_and_join() {
        let mut e = ed("  a\nb\n");
        keys(&mut e, "ox<esc>");
        assert_eq!(text(&e), "  a\n  x\nb\n", "o keeps the indent");
        keys(&mut e, "Oy<esc>");
        assert_eq!(text(&e), "  a\n  y\n  x\nb\n");
        keys(&mut e, "gg3J");
        assert_eq!(text(&e), "  a y x\nb\n");
        keys(&mut e, "rZ");
        assert_eq!(text(&e), "  a yZx\nb\n");
        keys(&mut e, "Iq<esc>");
        assert_eq!(text(&e), "  qa yZx\nb\n");
    }

    #[test]
    fn multiple_cursors() {
        let mut e = ed("foo a foo\nbar foo\n");
        keys(&mut e, "gzm");
        assert_eq!(e.buf().cursors.len(), 2);
        keys(&mut e, "ciwxy<esc>");
        assert_eq!(text(&e), "xy a xy\nbar xy\n", "each cursor ran ciw and got the typed text");
        keys(&mut e, "u");
        assert_eq!(text(&e), "foo a foo\nbar foo\n", "one undo step");
        keys(&mut e, "<esc>");
        assert!(e.buf().cursors.is_empty(), "Esc in Normal drops them");

        let mut e = ed("a1\na2\na3\n");
        keys(&mut e, "gzjgzjA;<esc>");
        assert_eq!(text(&e), "a1;\na2;\na3;\n");
        keys(&mut e, "<esc>ggVjjgzAa!<esc>");
        assert_eq!(text(&e), "a1;!\na2;!\na3;!\n", "gzA: a cursor at each line's end");
        let mut e = ed("ab ab\nab\n");
        e.key("C-n", None);
        e.key("C-n", None);
        keys(&mut e, "x");
        assert_eq!(text(&e), "b b\nb\n", "Ctrl+N twice, then x deletes at all three");
        let mut e = ed("x1 x1\n");
        keys(&mut e, "qaA!<esc>q0");
        e.key("C-n", None);
        keys(&mut e, "@a");
        assert_eq!(text(&e), "x1 x1!!!\n", "a macro plays at every cursor");
    }

    #[test]
    fn enew_and_write_as() {
        let dir = std::env::temp_dir().join(format!("prowl-wname-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("new.txt");
        let mut e = ed("x\n");
        keys(&mut e, ":enew<cr>ihi<esc>");
        assert_eq!((e.buffers.len(), text(&e).as_str()), (2, "hi"));
        keys(&mut e, &format!(":w {}<cr>", file.display()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "hi");
        assert!(!e.buf().dirty() && e.buf().path.as_deref() == Some(file.as_path()));
        keys(&mut e, &format!(":enew<cr>:w {}<cr>", file.display()));
        assert!(e.message.contains("exists"), "no overwrite without !");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shifts_lines() {
        let mut e = ed("a\n  b\n\n    c\nd\n");
        keys(&mut e, ">>");
        assert_eq!((text(&e).as_str(), cursor(&e)), ("    a\n  b\n\n    c\nd\n", (0, 4)));
        keys(&mut e, "u>3>");
        assert_eq!(text(&e), "    a\n      b\n\n    c\nd\n", "a blank line stays blank");
        keys(&mut e, "<lt><lt>j.");
        assert_eq!(text(&e), "a\n  b\n\n    c\nd\n", "back, and repeated");
        keys(&mut e, "<lt><lt>3j");
        assert_eq!(text(&e), "a\nb\n\n    c\nd\n", "as far as it goes");
        keys(&mut e, "kVj2>");
        assert_eq!((text(&e).as_str(), e.vim.mode), ("a\nb\n\n            c\n        d\n", Mode::Normal), "two steps");
        keys(&mut e, "u2>>");
        assert_eq!(text(&e), "a\nb\n\n        c\n    d\n");
        keys(&mut e, "ugg>G");
        assert_eq!(text(&e), "    a\n    b\n\n        c\n    d\n", "over a motion");
        keys(&mut e, "u");
        assert_eq!(text(&e), "a\nb\n\n    c\nd\n", "one undo");
        keys(&mut e, "><lt>");
        assert!(e.idle() && text(&e) == "a\nb\n\n    c\nd\n", "another operator cancels");
        let mut e = ed("x:\n\ty\nz\n");
        keys(&mut e, "G>>k>>");
        assert_eq!(text(&e), "x:\n\t\ty\n\tz\n", "tabs where the file has tabs");
        keys(&mut e, "<lt><lt>");
        assert_eq!(text(&e), "x:\n\ty\n\tz\n");
    }

    #[test]
    fn cursors_below_and_above_take_a_count() {
        let at = |e: &Editor| {
            let mut h: Vec<_> = e.buf().cursors.iter().map(|c| c.sel.head).chain([e.view().sel.head]).map(|i| line_col(&e.buf().rope, i)).collect();
            h.sort_unstable();
            h
        };
        let mut e = ed("abc\nabc\na\nabc\nabc\n");
        keys(&mut e, "ll3gzj");
        assert_eq!((at(&e), line_col(&e.buf().rope, e.view().sel.head)), (vec![(0, 2), (1, 2), (2, 0), (3, 2)], (3, 2)), "three more, past a short line");
        keys(&mut e, "gzq10gzk");
        assert_eq!(at(&e).len(), 4, "stops at the first line: {}", e.message);
        e.buffers[0].path = Some("/nonexistent/a.rs".into());
        keys(&mut e, "gcc");
        assert_eq!(text(&e), "// abc\n// abc\n// a\n// abc\nabc\n", "a comment at each");
        keys(&mut e, "u");
        assert_eq!(text(&e), "abc\nabc\na\nabc\nabc\n", "one undo");
    }

    #[test]
    fn extra_cursors_keep_their_column() {
        // Two columns of cursors: line 0 and line 4, column 5; short lines below each.
        let mut e = ed("abcdefgh\nab\nabcdefgh\nabcdefghij\nabcdefgh\nab\nabcdefgh\nabc\n");
        keys(&mut e, "5l");
        e.mc_click(0, e.buf().rope.line_to_char(4) + 5);
        keys(&mut e, "jj");
        let heads = |e: &Editor| {
            let mut h: Vec<_> = e.buf().cursors.iter().map(|c| c.sel.head).chain([e.view().sel.head]).map(|i| line_col(&e.buf().rope, i)).collect();
            h.sort();
            h
        };
        assert_eq!(heads(&e), [(2, 5), (6, 5)], "back at column 5 after crossing a short line");
        keys(&mut e, "k$j");
        assert_eq!(heads(&e), [(2, 7), (6, 7)], "`$` sticks to the line end at every cursor");
        keys(&mut e, "j");
        assert_eq!(heads(&e), [(3, 9), (7, 2)]);
    }

    #[test]
    fn alt_click_adds_and_removes_cursors() {
        let mut e = ed("abc\ndef\n");
        e.mc_click(0, 5);
        assert_eq!((e.view().sel.head, e.buf().cursors.clone()), (5, vec![crate::buffer::Cursor::at(0)]));
        e.mc_click(0, 0);
        assert!(e.buf().cursors.is_empty(), "again: off");
    }

    #[test]
    fn edits_move_breakpoints_and_other_views_with_the_text() {
        let path = std::path::PathBuf::from("/tmp/prowl-marks.c");
        let mut e = Editor::new(vec![Buffer::new("a\nb\nc\nd\ne\n", Some(path.clone()))], Box::new(Mem(None)));
        e.views[0].rows = 10;
        keys(&mut e, "3j");
        e.run(e.registry.get("debug.toggle_breakpoint").unwrap());
        keys(&mut e, "<C-w>v");
        assert_eq!(e.views.len(), 2);
        let other = 1 - e.focus;
        let line = |e: &Editor| e.debug.breakpoints[&path].iter().map(|b| b.line).collect::<Vec<_>>();
        let other_line = |e: &Editor| e.buf().rope.char_to_line(e.views[other].sel.head);
        keys(&mut e, "ggOx<esc>");
        e.move_marks(); // as each frame does, for the edits typed in Insert mode
        assert_eq!((line(&e), other_line(&e)), (vec![4], 4), "a line added above");
        keys(&mut e, "ggdd");
        assert_eq!((line(&e), other_line(&e)), (vec![3], 3), "a line removed above");
        keys(&mut e, "Gkdd");
        assert_eq!(line(&e), [3], "a line removed below leaves it");
        keys(&mut e, "4Gdd");
        assert_eq!(line(&e), [3], "its own line removed: it stays on the line that comes up");
    }

    #[test]
    fn color_picker_replaces_the_literal_under_the_cursor_or_inserts() {
        let mut e = ed("bg = \"#000000\"\nx\n");
        keys(&mut e, "8l");
        e.run(e.registry.get("color.pick").unwrap());
        let p = e.palette.as_ref().expect("opened");
        assert_eq!((p.kind, p.pick.as_ref().unwrap().text()), (PaletteKind::Color, "#000000".to_string()));
        keys(&mut e, "jj"); // Value
        keys(&mut e, "LLLLL"); // 50%
        keys(&mut e, "<tab>");
        assert_eq!(e.palette.as_ref().unwrap().ids[2], "50%");
        e.key("enter", None);
        assert!(e.palette.is_none());
        assert_eq!(e.buf().rope.line(0).to_string(), "bg = \"rgba(128, 128, 128, 1)\"\n", "the literal replaced");
        keys(&mut e, "j0");
        e.run(e.registry.get("color.pick").unwrap());
        keys(&mut e, "q");
        assert!(e.palette.is_none(), "q closes without inserting");
        assert_eq!(e.buf().rope.line(1).to_string(), "x\n");
        e.run(e.registry.get("color.pick").unwrap());
        e.key("enter", None);
        assert!(e.buf().rope.line(1).to_string().starts_with('#'), "inserted at the cursor: {}", e.buf().rope.line(1));
    }

    #[test]
    fn closing_a_panes_only_tab_closes_the_pane_and_keeps_the_buffer() {
        let mut e = ed("a\n");
        e.buffers.push(Buffer::new("output\n", None));
        keys(&mut e, "<C-w>s");
        e.show_buffer(1);
        e.views[e.focus].tabs = vec![1];
        let pane = e.focus;
        e.close_tab(pane, 1);
        assert_eq!((e.views.len(), e.buffers.len()), (1, 2), "the pane went, the buffer stayed");
        assert_eq!(e.view().buf, 0, "the other pane shows its own buffer");
        e.close_tab(0, 0);
        assert_eq!(e.views.len(), 1, "the last pane stays");
    }

    #[test]
    fn prompt_caret_moves_and_edits_mid_text() {
        let mut e = ed("abc\n");
        keys(&mut e, ":testtesst");
        for k in ["left", "C-h"] {
            e.key(k, None);
        }
        e.key("backspace", None);
        assert_eq!(e.palette.as_ref().unwrap().input, "testtest", "the extra s before the caret went");
        e.key("C-l", None);
        keys(&mut e, "X");
        assert_eq!(e.palette.as_ref().unwrap().input, "testtesXt");
        for _ in 0..20 {
            e.key("left", None);
        }
        e.key("backspace", None);
        assert!(e.palette.is_some(), "Backspace at the start of text does not close the line");
        keys(&mut e, "é");
        e.key("right", None);
        e.key("backspace", None);
        assert_eq!(e.palette.as_ref().unwrap().input, "éesttesXt", "chars, not bytes");
        for _ in 0..20 {
            e.key("right", None);
        }
        let p = e.palette.as_ref().unwrap();
        assert_eq!(p.caret(), p.input.len(), "stops at the end");
        e.key("escape", None);
        keys(&mut e, ":cc -O0 gej.c && ./a.out");
        let caret = |e: &Editor| e.palette.as_ref().map(|p| p.input[p.caret()..].to_string()).unwrap();
        e.key("C-left", None);
        assert_eq!(caret(&e), "out", "the word before the caret");
        e.key("C-left", None);
        assert_eq!(caret(&e), ".out", "punctuation is a word of its own");
        e.key("C-left", None);
        e.key("C-left", None);
        assert_eq!(caret(&e), "./a.out");
        for _ in 0..4 {
            e.key("C-left", None);
        }
        assert_eq!(caret(&e), "gej.c && ./a.out", "spaces are skipped");
        e.key("C-right", None);
        assert_eq!(caret(&e), ".c && ./a.out", "to the end of the word after it");
        for _ in 0..10 {
            e.key("C-right", None);
        }
        assert_eq!(caret(&e), "", "stops at the end");
    }

    #[test]
    fn about_shows_version_branch_commit_and_date_and_q_closes() {
        let mut e = ed("abc\n");
        e.ex("about");
        let p = e.palette.as_ref().expect(":about opened it");
        assert_eq!(p.kind, PaletteKind::About);
        let rows: Vec<_> = (0..p.matches.len()).map(|i| (p.item(i), p.ids[i].as_str())).collect();
        assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), ["Version", "Branch", "Commit", "Built"]);
        assert!(rows.iter().all(|r| !r.1.is_empty() && r.1 != "unknown"), "{rows:?}");
        e.key("q", Some("q"));
        assert!(e.palette.is_none(), "q closes");
        e.run(e.registry.get("help.about").expect("registered"));
        assert_eq!(e.palette.as_ref().map(|p| p.kind), Some(PaletteKind::About), "the palette's command too");
        let dated = |e: &Editor| e.palette.as_ref().map(|p| (0..p.matches.len()).filter(|&i| p.dated(i)).collect::<Vec<_>>());
        assert_eq!(dated(&e), Some(vec![3]), "the date's row, wherever it is");
        e.ex("about");
        e.ex("about");
        assert_eq!(dated(&e), Some(vec![]));
        assert_eq!(e.palette.as_ref().unwrap().prompt(), "about prowl os");
        e.ex("about");
        assert_eq!(dated(&e), Some(vec![3]));
    }

    #[test]
    fn keymap_popup_lists_bindings_and_q_closes() {
        let mut e = ed("abc\n");
        for k in ["space", "k", "m"] {
            e.key(k, None);
        }
        let p = e.palette.as_ref().expect("SPC k m opened it");
        assert_eq!(p.kind, PaletteKind::Keymap);
        let row = |p: &Palette, title: &str| (0..p.matches.len()).map(|i| p.matches[i].0).find(|&i| p.item(i) == title).map(|i| p.ids[i].clone());
        assert_eq!(row(p, "Split Window Right").as_deref(), Some("Ctrl+W v"));
        assert_eq!(row(p, "Insert Mode").as_deref(), Some("i"), "Normal mode's own keys");
        assert!(row(p, "Completion: Accept").is_none(), "not the keys of other modes");
        e.key("j", Some("j"));
        assert_eq!(e.palette.as_ref().unwrap().selected, 1, "j moves");
        let title = |e: &Editor| e.palette.as_ref().and_then(|p| p.selected_item()).map(String::from);
        let typed = |e: &mut Editor, t: &str| t.chars().for_each(|c| e.key(&c.to_string(), Some(&c.to_string())));
        e.key("/", Some("/"));
        typed(&mut e, "split right");
        assert_eq!(title(&e).as_deref(), Some("Split Window Right"), "typing filters by title");
        e.key("enter", None);
        assert!(e.palette.as_ref().is_some_and(|p| !p.searching && p.input == "split right"), "Enter keeps the filter");
        e.key("escape", None);
        assert!(e.palette.is_none(), "then Esc closes");
        for k in ["space", "k", "m", "/"] {
            e.key(k, if k == "/" { Some("/") } else { None });
        }
        typed(&mut e, "ctrl+w v");
        assert_eq!(title(&e).as_deref(), Some("Split Window Right"), "typing keys finds them too");
        e.key("escape", None);
        assert!(e.palette.as_ref().is_some_and(|p| p.input.is_empty() && p.matches.len() > 50), "Esc while searching clears the filter");
        e.key("q", Some("q"));
        assert!(e.palette.is_none() && text(&e) == "abc\n", "q closes and types nothing");
    }

    #[test]
    fn macros_record_and_play() {
        let mut e = ed("a1\na2\na3\na4\na5\n");
        keys(&mut e, "qaA!<esc>jq");
        assert_eq!(e.vim.recording, "");
        assert_eq!(text(&e), "a1!\na2\na3\na4\na5\n");
        keys(&mut e, "2@a");
        assert_eq!(text(&e), "a1!\na2!\na3!\na4\na5\n", "a count plays it that many times");
        keys(&mut e, "@@");
        assert_eq!(text(&e), "a1!\na2!\na3!\na4!\na5\n");
        keys(&mut e, ".");
        assert_eq!(text(&e), "a1!\na2!\na3!\na4!\na5!\n", "`.` repeats the macro's last change");
        keys(&mut e, "qAxq");
        assert_eq!(e.vim.macros[&'a'].len(), 5, "A appends");
        keys(&mut e, "qbq@b");
        keys(&mut e, "qb@bq@b");
        assert!(e.message.contains("100"), "a macro playing itself stops");
    }

    #[test]
    fn write_quit_bang_ignores_other_buffers() {
        let dir = std::env::temp_dir().join(format!("prowl-wq-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("f.txt");
        std::fs::write(&file, "ab\n").unwrap();
        let mut e = ed("s\n");
        keys(&mut e, "x"); // the scratch buffer stays unsaved
        keys(&mut e, &format!(":e {}<cr>x:wq<cr>", file.display()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "b\n");
        assert!(!e.quit && e.message.contains("unsaved"));
        keys(&mut e, ":wq!<cr>");
        assert!(e.quit);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bd_closes_the_buffer() {
        let mut e = ed("a\n");
        keys(&mut e, ":enew<cr>ix<esc>:bd<cr>");
        assert_eq!((e.buffers.len(), e.message.contains("unsaved")), (2, true), "asks first");
        keys(&mut e, ":bd!<cr>");
        assert_eq!((e.buffers.len(), e.buf().rope.to_string().as_str()), (1, "a\n"));
        keys(&mut e, ":bd<cr>");
        assert_eq!(e.buffers.len(), 1, "the last buffer is replaced by a scratch one");
    }

    #[test]
    fn command_line_and_palette() {
        let mut e = ed("a\nb\nc\n");
        keys(&mut e, ":3<cr>");
        assert_eq!(cursor(&e), (2, 0));
        keys(&mut e, "x:q<cr>");
        assert!(!e.quit && e.message.contains("unsaved"));
        keys(&mut e, ":theme light<cr>");
        assert_eq!(e.theme_request.as_deref(), Some("light"));
        keys(&mut e, ":bogus<cr>");
        assert!(e.message.contains("not a command"));
        keys(&mut e, ":vim<cr>");
        assert!(e.message.contains("exit") && !e.quit);
        e.key("C-p", None);
        assert!(e.palette.is_some());
        keys(&mut e, "edlast<cr>");
        assert!(e.palette.is_none());
        assert_eq!(cursor(&e), (2, 0), "ran motion.last_line from the palette");
        keys(&mut e, "dd");
        e.key("C-p", None);
        keys(&mut e, "edit.repeat<cr>");
        assert_eq!(text(&e), "a\n", "repeat from the palette");
        keys(&mut e, ":q!<cr>");
        assert!(e.quit);
    }

    /// Needs the built rust grammar; skipped when it is not there.
    #[test]
    fn tree_sitter_text_objects() {
        let src = "fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n\nstruct P { x: i32 }\n";
        let mut e = Editor::new(vec![Buffer::new(src, Some("t.rs".into()))], Box::new(Mem(None)));
        e.views[0].rows = 10;
        e.languages.grammars = crate::syntax::built();
        e.attach_syntax(0);
        if e.buf().syntax.is_none() {
            return eprintln!("rust grammar not built, skipped");
        }
        keys(&mut e, "jdif");
        assert_eq!(text(&e), "fn add(a: u32, b: u32) -> u32 {\n}\n\nstruct P { x: i32 }\n", "a body on whole lines goes linewise");
        keys(&mut e, "udaf");
        assert_eq!(text(&e), "\nstruct P { x: i32 }\n", "daf takes the function's lines");
        keys(&mut e, "ugg0f(lciaq: i8<esc>");
        assert_eq!(text(&e), "fn add(q: i8, b: u32) -> u32 {\n    a + b\n}\n\nstruct P { x: i32 }\n");
        keys(&mut e, "fbdaa");
        assert_eq!(text(&e), "fn add(q: i8) -> u32 {\n    a + b\n}\n\nstruct P { x: i32 }\n", "aa takes the comma too");
        keys(&mut e, "3Gyac");
        assert_eq!(e.vim.registers[&'0'], Reg { text: "struct P { x: i32 }\n".into(), linewise: true, block: false }, "looks ahead to the next one");
        keys(&mut e, "ggvic");
        assert_eq!(e.vim.mode, Mode::Visual, "the next class from the top: P's fields");
        keys(&mut e, "<esc>Gdif");
        assert_eq!(e.message, "no function here");
    }

    /// Needs the built rust and lua grammars; skipped when they are not there.
    #[test]
    fn tree_sitter_indentation() {
        let ts = |src: &str, name: &str| {
            let mut e = Editor::new(vec![Buffer::new(src, Some(name.into()))], Box::new(Mem(None)));
            e.views[0].rows = 10;
            e.languages.grammars = crate::syntax::built();
            e.attach_syntax(0);
            e.buf().syntax.is_some().then_some(e)
        };
        let Some(mut e) = ts("fn f() {\n    let x = 1;\n}\n", "t.rs") else { return eprintln!("rust grammar not built, skipped") };
        keys(&mut e, "oa<esc>");
        assert_eq!(text(&e), "fn f() {\n    a\n    let x = 1;\n}\n", "o after an opening line");
        keys(&mut e, "Gob<esc>");
        assert_eq!(text(&e), "fn f() {\n    a\n    let x = 1;\n}\nb\n", "o after the closing line");
        keys(&mut e, "kOc<esc>");
        assert_eq!(text(&e), "fn f() {\n    a\n    let x = 1;\n    c\n}\nb\n", "O above a closer");
        keys(&mut e, "ggA<cr>if y {}<esc>i<cr>z<esc>");
        assert_eq!(text(&e), "fn f() {\n    if y {\n        z\n    }\n    a\n    let x = 1;\n    c\n}\nb\n", "Enter between a pair opens it");
        keys(&mut e, "jA foo(1,<cr>2)<esc>");
        assert_eq!(text(&e), "fn f() {\n    if y {\n        z\n    } foo(1,\n    2)\n    a\n    let x = 1;\n    c\n}\nb\n", "the autopaired ) moves down with Enter and keeps the call's level");
        let Some(mut e) = ts("fn g() {\n    let v = 1;\n", "t.rs") else { return };
        keys(&mut e, "jo}<esc>");
        assert_eq!(text(&e), "fn g() {\n    let v = 1;\n}\n", "a closer typed on its own line dedents");
        let Some(mut e) = ts("x\n", "t.rs") else { return };
        keys(&mut e, "A<cr>y<esc>");
        assert_eq!((text(&e).as_str(), cursor(&e)), ("x\ny\n", (1, 0)), "no indentation, cursor after the break");
        let Some(mut e) = ts("if a then\n  b()\nend\n", "t.lua") else { return eprintln!("lua grammar not built, skipped") };
        keys(&mut e, "oc()<esc>Go-- d<esc>");
        assert_eq!(text(&e), "if a then\n    c()\n  b()\nend\n-- d\n");
        let src = "fn f() {\nif x {\n  \n            y(1,\n2);\n/* a\n  b */\n}\nlet s = \"q\n  \n r\";\n    }\n";
        let all = "fn f() {\n    if x {\n\n        y(1,\n            2);\n        /* a\n  b */\n    }\n    let s = \"q\n  \n r\";\n}\n";
        for k in ["gg=G", "=11j", "12==", "VG=", "V11j="] {
            let Some(mut e) = ts(src, "t.rs") else { return };
            keys(&mut e, k);
            assert_eq!((text(&e).as_str(), cursor(&e)), (all, (0, 0)), "{k}: what is inside a comment or a string stays");
            keys(&mut e, "u");
            assert_eq!(text(&e), src, "one undo step");
        }
        let Some(mut e) = ts(src, "t.rs") else { return };
        keys(&mut e, "j==jjj.");
        assert_eq!(text(&e), "fn f() {\n    if x {\n  \n            y(1,\n            2);\n/* a\n  b */\n}\nlet s = \"q\n  \n r\";\n    }\n", "only those lines, `.` too");
        let mut e = ed("  a\n b\n");
        keys(&mut e, "gg=G");
        assert!(text(&e) == "  a\n b\n" && e.message.contains("no grammar"), "{}", e.message);
    }

    /// Needs the built rust grammar; skipped when it is not there.
    #[test]
    fn autopairs() {
        let mut e = ed("fn f() {\n    \n}\n");
        e.buffers[0].path = Some("t.rs".into());
        e.languages.grammars = crate::syntax::built();
        e.attach_syntax(0);
        if e.buf().syntax.is_none() {
            return eprintln!("rust grammar not built, skipped");
        }
        keys(&mut e, "jA");
        keys(&mut e, "g(x)");
        assert_eq!(text(&e), "fn f() {\n    g(x)\n}\n", "( pairs, ) steps over");
        keys(&mut e, "; let s = \"ab\"; t(<bs>");
        assert_eq!(text(&e), "fn f() {\n    g(x); let s = \"ab\"; t\n}\n", "quotes pair and step over, backspace takes the pair");
        keys(&mut e, " &'a [y]z");
        assert_eq!(text(&e), "fn f() {\n    g(x); let s = \"ab\"; t &'a [y]z\n}\n", "no ' pair in Rust");
        keys(&mut e, " // (<esc>^i(<esc>");
        assert_eq!(text(&e), "fn f() {\n    (g(x); let s = \"ab\"; t &'a [y]z // (\n}\n", "not in comments, not before text");
        keys(&mut e, "u");
        let mut e = ed("x\n");
        keys(&mut e, "A (");
        assert_eq!(text(&e), "x (\n", "no pairs without a language");
    }

    #[test]
    fn a_block_goes_by_cells_not_chars() {
        let mut e = ed("\tab\n    cd\n日本x\n");
        keys(&mut e, "l<C-v>");
        assert_eq!(e.mode_name(), "V-BLOCK");
        e.key("j", None);
        for _ in 0..3 {
            e.key("l", None);
        }
        let b = e.block().unwrap();
        assert_eq!([b.row(&e.buf().rope, 0), b.row(&e.buf().rope, 1), b.row(&e.buf().rope, 2)], [1..2, 8..9, 11..11], "a tab is four cells, other lines have none");
        keys(&mut e, "d");
        assert_eq!(text(&e), "\tb\n    d\n日本x\n");
        let mut e = ed("abc\nabc\n");
        keys(&mut e, "l<C-v>jl>gv");
        assert_eq!(text(&e), "a    bc\na    bc\n");
        e.key("<", None);
        assert_eq!(text(&e), "abc\nabc\n", "back again");
    }

    #[test]
    fn a_block_types_on_every_line_as_one_step() {
        let mut e = ed("ab\n\nab\nab\nab\nab\n");
        keys(&mut e, "l<C-v>jjIxy<esc>");
        assert_eq!(text(&e), "axyb\n\naxyb\nab\nab\nab\n", "not on the empty line");
        assert!(e.buf().cursors.is_empty() && e.block().is_none());
        keys(&mut e, "jjj.");
        assert_eq!(text(&e), "axyb\n\naxyb\naxyb\naxyb\naxyb\n", "as many lines again");
        keys(&mut e, "uu");
        assert_eq!(text(&e), "ab\n\nab\nab\nab\nab\n", "one undo step each");
    }

    #[test]
    fn repeating_a_block_reaches_past_a_short_last_line() {
        let mut e = ed("abcd\nabcd\nabcd\na\n");
        keys(&mut e, "l<C-v>jlldjjl.");
        assert_eq!(text(&e), "a\na\na\na\n");
    }

    #[test]
    fn a_block_with_other_cursors_or_the_clipboard() {
        let mut e = ed("abc\nabc\nabc\n");
        keys(&mut e, "gzj<C-v>jd");
        assert!(e.buf().cursors.is_empty());
        assert_eq!(text(&e), "abc\nbc\nbc\n", "it drops the cursors that were there");
        keys(&mut e, "gg<C-v>jl<C-C>");
        assert_eq!(e.clipboard.get().as_deref(), Some("ab\nbc"));
        // `.` of a block's typing, at a cursor that has others beside it.
        let mut e = ed("abc\nabc\nabc\nabc\n");
        keys(&mut e, "<C-v>jIx<esc>jjgzj.");
        assert_eq!(text(&e), "xabc\nxabc\nabc\nxabc\n");
    }
}
