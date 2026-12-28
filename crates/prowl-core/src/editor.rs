//! Editor state and the command registry (spec 3.1): every action is a named command.

use std::collections::HashMap;

use crate::{
    anim::Smooth,
    buffer::{Buffer, Group, Sel},
    keymap::Keymaps,
    layout::Layout,
    modal::{self, Mode, Vim},
    motion::{self, Motion},
    palette::Palette,
    search::Search,
    syntax::{Languages, Syntax},
    theme::Theme,
};

pub trait Clipboard {
    fn get(&mut self) -> Option<String>;
    fn set(&mut self, text: String);
}

/// A window onto a buffer. Scroll is in rows (y) and pixels (x); the renderer fills the pixel parts.
#[derive(Clone)]
pub struct View {
    pub buf: usize,
    pub sel: Sel,
    pub want_col: Option<usize>,
    pub scroll_y: Smooth,
    pub scroll_x: Smooth,
    pub cursor_x: Smooth,
    pub cursor_y: Smooth,
    /// Set when the cursor moved; the renderer then scrolls horizontally to keep it visible.
    pub follow: bool,
    /// Fully visible rows, set by the renderer.
    pub rows: usize,
    /// The buffers in this pane's tab bar, in order; `buf` is always one of them.
    pub tabs: Vec<usize>,
    /// How much of the tab bar shows (0..1): all of it with more than one tab, else none.
    pub bar: Smooth,
    /// Lines (first, past the last) sliding to where they were moved, and how many rows are left (carry.rs).
    pub(crate) slide: [(usize, usize, Smooth); 3],
}

impl View {
    /// Scrolls as little as brings screen row `row` into view.
    pub(crate) fn show_row(&mut self, row: usize) {
        let (top, rows) = (self.scroll_y.target as usize, self.rows.max(1));
        if row < top {
            self.scroll_y.target = row as f32;
        } else if row >= top + rows {
            self.scroll_y.target = (row + 1 - rows) as f32;
        }
    }

    fn new(buf: usize) -> Self {
        Self {
            buf,
            sel: Sel::default(),
            want_col: None,
            scroll_y: Smooth::default(),
            scroll_x: Smooth::default(),
            cursor_x: Smooth::default(),
            cursor_y: Smooth::default(),
            follow: true,
            rows: 1,
            tabs: vec![buf],
            bar: Smooth::default(),
            slide: Default::default(),
        }
    }

    /// Advances animations by `dt` seconds; true while anything still moves.
    pub fn tick(&mut self, dt: f32, theme: &Theme) -> bool {
        let a = self.cursor_x.step(dt, theme.cursor_anim_ms);
        let b = self.cursor_y.step(dt, theme.cursor_anim_ms);
        let c = self.scroll_y.step(dt, theme.scroll_anim_ms);
        let d = self.scroll_x.step(dt, theme.scroll_anim_ms);
        // With the cursor, which is on them.
        self.slide.iter_mut().fold(a | b | c | d, |on, s| s.2.step(dt, theme.cursor_anim_ms) | on)
    }
}

pub struct Editor {
    pub buffers: Vec<Buffer>,
    pub views: Vec<View>,
    pub layout: Layout,
    pub focus: usize,
    pub clipboard: Box<dyn Clipboard>,
    /// Shown in the pill for a while (pill.rs); the next command clears it.
    pub message: String,
    pub status: crate::pill::Status,
    pub quit: bool,
    pub reload_theme: bool,
    /// Code font size steps from the theme's (`font.bigger`/`smaller`/`reset`); the app applies it.
    pub font_zoom: i32,
    /// `help.about` opened in a row.
    again: crate::poke::Again,
    /// Resize mode (`SPC <arrow>`): arrows and h j k l move the focused window's dividers until Esc.
    pub resize_mode: bool,
    /// A function being carried (`gm`).
    pub(crate) grab: Option<crate::carry::Grab>,
    /// `window.maximize`: the view that fills the window and how many there were then, until `max`
    /// is back at 0.
    pub maximized: Option<(usize, usize)>,
    pub max: Smooth,
    /// The cursor line's blame at its end (`git.blame`, `SPC l b`).
    pub blame: bool,
    /// Up/Down on the `:` line: what was typed before the first Up, and the history entry shown.
    pub(crate) ex_nav: Option<(String, usize)>,
    /// Theme to switch to, by name (`theme.set`); the app loads it.
    pub theme_request: Option<String>,
    /// `syntax.update_grammars` was run; the app builds them on a thread.
    pub update_grammars: bool,
    /// The active theme's name and tokens, set by the app (`config.export`).
    pub theme_name: String,
    pub theme_tokens: crate::theme::Tokens,
    /// Theme names offered by `theme.set`, filled by the app.
    pub themes: Vec<String>,
    pub registry: Registry,
    pub keymaps: Keymaps,
    pub vim: Vim,
    /// The open palette, which takes all keys while it is open.
    pub palette: Option<Palette>,
    /// The palette just closed, kept while the UI fades it out (the app drops it then).
    pub closing: Option<Palette>,
    /// The open file manager, which takes the keys while it is open (under a palette), and a
    /// closed one kept while the UI fades it out.
    pub files: Option<crate::fm::FileManager>,
    pub files_closing: Option<crate::fm::FileManager>,
    /// The file manager's `y`/`x`: what `p` copies (false) or moves (true).
    pub file_clip: Option<(Vec<std::path::PathBuf>, bool)>,
    pub file_look: crate::fm::Look,
    pub file_tasks: crate::fileops::Tasks,
    /// An open context menu, which takes the keys, and a closed one fading out.
    pub menu: Option<crate::fm::Menu>,
    pub menu_closing: Option<crate::fm::Menu>,
    pub search: Search,
    pub jumps: crate::jump::Jumps,
    pub languages: Languages,
    pub lsp: crate::lsp::Lsp,
    /// Breakpoints and the debug session (debug.rs).
    pub debug: crate::debug::Debug,
    pub compile: crate::compile::Compile,
    pub docs: crate::docs::Docs,
    pub man: crate::man::Man,
    /// Where `project.count` sends its page, while it counts.
    pub(crate) cloc: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    /// The open project's folder (project.rs), which is the working directory then.
    pub project: Option<std::path::PathBuf>,
    /// Where the recent files list is kept, set by the app (None: not kept).
    pub recent_file: Option<std::path::PathBuf>,
    /// The functions scripts have, sorted, and their arguments (`option.set`, `name: string, value: any`),
    /// for completion; set by the app.
    pub api: Vec<(String, String)>,
    /// What scripts have to do next (plugin.rs), what they show in the status line by (script,
    /// name), and the rows of the plugin palette (filled by the app).
    pub calls: Vec<crate::plugin::Call>,
    pub script_status: std::collections::BTreeMap<(String, String), String>,
    pub plugins: Vec<crate::plugin::Plugin>,
    /// The last key, click or turn of the wheel, and whether the window has the focus (the app says).
    pub last_input: std::time::Instant,
    pub focused: bool,
    /// Command that asked for confirmation (run it again to confirm), and the one armed by the last run.
    armed: Option<&'static str>,
    was_armed: Option<&'static str>,
}

pub type Command = fn(&mut Editor);

/// The built-in commands, and the names of those Lua scripts made.
pub struct Registry(HashMap<&'static str, Command>, Vec<String>);

impl Registry {
    pub fn get(&self, name: &str) -> Option<Command> {
        self.0.get(name).copied()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> + '_ {
        self.0.keys().copied().chain(self.1.iter().map(String::as_str))
    }

    /// There is a command called `name`, built in (`get`) or a script's.
    pub fn has(&self, name: &str) -> bool {
        self.0.contains_key(name) || self.1.iter().any(|n| n == name)
    }

    /// The scripts' commands, all of them.
    pub fn set_scripts(&mut self, names: Vec<String>) {
        self.1 = names;
    }

    pub fn builtin() -> Self {
        use Motion::*;
        let mut m: HashMap<&'static str, Command> = HashMap::new();
        macro_rules! motions {
            ($($name:literal => $motion:expr),* $(,)?) => {$(
                m.insert(concat!("cursor.", $name), |e| e.motion($motion, false));
                m.insert(concat!("select.", $name), |e| e.motion($motion, true));
            )*};
        }
        motions! {
            "left" => Left, "right" => Right, "up" => Up, "down" => Down,
            "word_left" => WordLeft, "word_right" => WordRight, "word_end" => WordEnd,
            "line_start" => LineStart, "line_end" => LineEnd,
            "buffer_start" => BufferStart, "buffer_end" => BufferEnd,
            "page_up" => PageUp, "page_down" => PageDown,
        }
        let cmds: [(&'static str, Command); 46] = [
            ("select.all", |e| {
                let len = e.buf().rope.len_chars();
                e.set_sel(Sel { anchor: 0, head: len });
            }),
            ("edit.backspace", |e| e.delete(false)),
            ("edit.delete", |e| e.delete(true)),
            ("edit.newline", Editor::newline),
            ("edit.indent", Editor::indent),
            ("edit.undo", |e| (0..e.vim.count.take().unwrap_or(1)).for_each(|_| e.undo(false))),
            ("edit.redo", |e| (0..e.vim.count.take().unwrap_or(1)).for_each(|_| e.undo(true))),
            ("edit.copy", |e| e.copy(false)),
            ("edit.cut", |e| e.copy(true)),
            ("edit.paste", Editor::paste_clipboard),
            ("buffer.save", Editor::save),
            ("buffer.count", Editor::count_text),
            ("buffer.next", |e| e.cycle_buffer(true)),
            ("buffer.prev", |e| e.cycle_buffer(false)),
            ("buffer.close", Editor::close_buffer),
            ("buffer.new", |e| {
                e.buffers.push(Buffer::new("", None));
                e.show_buffer(e.buffers.len() - 1);
            }),
            ("status.show", |e| e.status.all = true),
            ("help.keys", |e| e.status.keys = true),
            ("window.split_right", |e| e.split(true)),
            ("window.split_down", |e| e.split(false)),
            ("window.close", Editor::close_window),
            ("window.maximize", Editor::maximize),
            ("view.center", Editor::center),
            ("view.top", |e| e.scroll_cursor_to(false)),
            ("view.bottom", |e| e.scroll_cursor_to(true)),
            ("view.scroll_down", |e| e.scroll_rows(true)),
            ("view.scroll_up", |e| e.scroll_rows(false)),
            ("window.focus_next", |e| e.cycle_focus(1)),
            ("window.focus_prev", |e| e.cycle_focus(e.views.len() - 1)),
            ("window.focus_left", |e| e.focus_toward(-1.0, 0.0)),
            ("window.focus_right", |e| e.focus_toward(1.0, 0.0)),
            ("window.focus_up", |e| e.focus_toward(0.0, -1.0)),
            ("window.focus_down", |e| e.focus_toward(0.0, 1.0)),
            ("theme.reload", |e| e.reload_theme = true),
            ("font.bigger", |e| e.zoom_font(e.font_zoom + 1)),
            ("font.smaller", |e| e.zoom_font(e.font_zoom - 1)),
            ("font.reset", |e| e.zoom_font(0)),
            ("window.resize_left", |e| e.resize(true, -1.0)),
            ("window.resize_right", |e| e.resize(true, 1.0)),
            ("window.resize_up", |e| e.resize(false, -1.0)),
            ("window.resize_down", |e| e.resize(false, 1.0)),
            ("window.equalize", |e| e.layout.equalize()),
            ("window.resize_done", |e| {
                e.resize_mode = false;
                e.message.clear();
            }),
            ("syntax.update_grammars", |e| e.update_grammars = true),
            ("editor.quit", Editor::request_quit),
            ("editor.noop", |_| {}),
        ];
        m.extend(cmds);
        modal::commands(&mut m);
        crate::search::commands(&mut m);
        crate::fold::commands(&mut m);
        crate::jump::commands(&mut m);
        crate::lsp::commands(&mut m);
        crate::export::commands(&mut m);
        crate::project::commands(&mut m);
        crate::find::commands(&mut m);
        crate::fm::commands(&mut m);
        crate::block::commands(&mut m);
        crate::mc::commands(&mut m);
        crate::number::commands(&mut m);
        crate::build::commands(&mut m);
        crate::cmdline::commands(&mut m);
        crate::vcs::commands(&mut m);
        crate::wrap::commands(&mut m);
        crate::snippet::commands(&mut m);
        crate::docs::commands(&mut m);
        crate::man::commands(&mut m);
        crate::dashboard::commands(&mut m);
        crate::debug::commands(&mut m);
        crate::color::commands(&mut m);
        crate::compile::commands(&mut m);
        crate::git::commands(&mut m);
        crate::ai::commands(&mut m);
        crate::carry::commands(&mut m);
        crate::picture::commands(&mut m);
        crate::terminal::commands(&mut m);
        crate::markdown::commands(&mut m);
        Self(m, Vec::new())
    }
}

impl Editor {
    /// Opens the given files, or a scratch buffer when there are none.
    pub fn new(buffers: Vec<Buffer>, clipboard: Box<dyn Clipboard>) -> Self {
        let buffers = if buffers.is_empty() { vec![Buffer::new("", None)] } else { buffers };
        let n = buffers.len();
        Self {
            buffers,
            views: vec![View { tabs: (0..n).collect(), ..View::new(0) }],
            layout: Layout::View(0),
            focus: 0,
            clipboard,
            message: String::new(),
            status: Default::default(),
            quit: false,
            reload_theme: false,
            font_zoom: 0,
            again: Default::default(),
            resize_mode: false,
            grab: None,
            maximized: None,
            max: Smooth::default(),
            blame: false,
            ex_nav: None,
            theme_request: None,
            update_grammars: false,
            theme_name: String::new(),
            theme_tokens: Default::default(),
            themes: Vec::new(),
            registry: Registry::builtin(),
            keymaps: Keymaps::default(),
            vim: Vim::default(),
            palette: None,
            closing: None,
            files: None,
            files_closing: None,
            file_clip: None,
            file_look: Default::default(),
            file_tasks: Default::default(),
            menu: None,
            menu_closing: None,
            search: Search::default(),
            jumps: Default::default(),
            languages: Languages::default(),
            lsp: Default::default(),
            debug: Default::default(),
            compile: Default::default(),
            docs: Default::default(),
            man: Default::default(),
            cloc: None,
            project: None,
            recent_file: None,
            api: Vec::new(),
            calls: Vec::new(),
            script_status: Default::default(),
            plugins: Vec::new(),
            last_input: std::time::Instant::now(),
            focused: true,
            armed: None,
            was_armed: None,
        }
    }

    /// Runs a command. Clears the last message; a confirmation stays armed for one more command.
    pub fn run(&mut self, cmd: Command) {
        self.message.clear();
        self.status.seen.clear();
        self.was_armed = self.armed.take();
        cmd(self);
        // A preview's text is only to select: a command from the palette that changed it is undone.
        let bi = self.view().buf;
        if self.buffers[bi].changed()
            && let Some(p) = self.buffers[bi].md.take()
        {
            self.set_preview(bi, p);
            self.message = "a preview is not edited".into();
        }
    }

    pub fn type_text(&mut self, text: &str) {
        self.message.clear();
        self.armed = None;
        self.vim.fresh_indent = false;
        if self.vim.mode == Mode::Insert && self.autopair(text) {
            return self.completion_typed(text);
        }
        self.insert(text, Some(Group::Typing));
        if matches!(text, "}" | ")" | "]") {
            self.reindent_closer();
        }
        if self.vim.mode == Mode::Insert {
            self.completion_typed(text);
        }
    }

    /// Autopairs, in buffers with a language: an opener or quote typed before whitespace, a line
    /// end or a closer gets its closer, outside strings and comments; a closer or quote typed in
    /// front of the same char steps over it. True when it handled `text`.
    fn autopair(&mut self, text: &str) -> bool {
        let mut chars = text.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else { return false };
        let head = self.view().sel.head;
        let bi = self.views[self.focus].buf;
        let b = &mut self.buffers[bi];
        let Some(syn) = &mut b.syntax else { return false };
        if !self.views[self.focus].sel.range().is_empty() {
            return false;
        }
        let rope = &b.rope;
        let (prev, next) = (head.checked_sub(1).map(|i| rope.char(i)), rope.get_char(head));
        if ")]}\"'`".contains(c) && next == Some(c) {
            self.set_sel(Sel::at(head + 1));
            return true;
        }
        let closer = match c {
            '(' => ')',
            '[' => ']',
            '{' => '}',
            '"' | '\'' | '`' => c,
            _ => return false,
        };
        let quote = closer == c;
        let free_after = next.is_none_or(|n| n.is_whitespace() || ")]},;".contains(n));
        // Not after a word (`don't`), and in Rust `'` starts lifetimes more often than char literals.
        let word_before = prev.is_some_and(|p| p.is_alphanumeric() || p == '_' || p == c);
        if !free_after || (quote && word_before) || (c == '\'' && syn.lang.name == "rust") {
            return false;
        }
        syn.parse(rope);
        let p = rope.char_to_byte(head);
        // From the char before the cursor: at the end of a `// comment` the node at the cursor is the block.
        let mut node = syn.tree.as_ref().and_then(|t| t.root_node().descendant_for_byte_range(p.saturating_sub(1), p));
        while let Some(n) = node {
            let kind = n.kind();
            let in_comment = kind.contains("comment") && n.start_byte() < p && p <= n.end_byte();
            if in_comment || (kind.contains("string") && n.start_byte() < p && p < n.end_byte()) {
                return false;
            }
            node = n.parent();
        }
        self.edit_at(head..head, &format!("{c}{closer}"), head + 1, Some(Group::Typing));
        true
    }

    /// A closer typed as the first text of its line moves to its block's indentation.
    fn reindent_closer(&mut self) {
        let at = self.view().sel.head - 1;
        let rope = &self.buf().rope;
        let ls = rope.line_to_char(rope.char_to_line(at));
        let base: String = rope.slice(ls..at).into();
        if self.buf().syntax.is_none() || !base.chars().all(|c| c == ' ' || c == '\t') {
            return;
        }
        let indent = self.indent_for(at, rope.char_to_line(at), true, &base);
        if indent != base {
            self.edit_at(ls..at, &indent, ls + indent.chars().count() + 1, Some(Group::Typing));
        }
    }

    /// Indentation of a line at `row` whose text starts at char `at`, given the current line's
    /// `base`: from the syntax tree when the buffer has one, else `base`. Where the tree gives none
    /// (strings, comments, code that does not parse) it is `base`, one step more after an opening
    /// bracket unless the line starts with a closer.
    pub(crate) fn indent_for(&mut self, at: usize, row: usize, closing: bool, base: &str) -> String {
        let bi = self.views[self.focus].buf;
        let b = &mut self.buffers[bi];
        let Some(s) = &mut b.syntax else { return base.to_string() };
        s.parse(&b.rope);
        // shortcut: a step is a tab when the line is tab-indented, else 4 spaces (spec 4); make it an option when other widths are needed.
        let unit = if base.contains('\t') { "\t" } else { "    " };
        if let Some(n) = s.indent_level(&b.rope, at, row, closing) {
            return unit.repeat(n);
        }
        let rope = &b.rope;
        let ls = rope.line_to_char(rope.char_to_line(at));
        let opener = rope.slice(ls..at).chars().filter(|c| !c.is_whitespace()).last().is_some_and(|c| "([{".contains(c));
        let closer = closing && rope.get_char(at).is_some_and(|c| ")]}".contains(c));
        if opener && !closer { format!("{base}{unit}") } else { base.to_string() }
    }

    /// `=`: lines `a..=b` indented as the syntax tree says, all from the tree as it is now. Lines in
    /// strings, comments and code that does not parse stay, blank ones lose their blanks.
    pub(crate) fn reindent(&mut self, a: usize, b: usize) {
        let unit = self.step_right("");
        let bi = self.view().buf;
        let buf = &mut self.buffers[bi];
        let Some(s) = &mut buf.syntax else {
            self.message = "no grammar for this file: = does not know its indentation".into();
            return self.fail();
        };
        s.parse(&buf.rope);
        let rope = &buf.rope;
        let mut new = String::new();
        for l in a..=b {
            let (start, at) = (rope.line_to_char(l), motion::first_non_blank(rope, l));
            let end = start + motion::line_len(rope, l);
            if s.starts_in_text(rope, start) {
                new.extend(rope.slice(start..end).chunks());
            } else if at < end {
                match s.indent_level(rope, at, l, true) {
                    Some(n) => new.push_str(&unit.repeat(n)),
                    None => new.extend(rope.slice(start..at).chunks()),
                }
                new.extend(rope.slice(at..end).chunks());
            }
            if l < b {
                new.push('\n');
            }
        }
        let r = rope.line_to_char(a)..rope.line_to_char(b) + motion::line_len(rope, b);
        if rope.slice(r.clone()) != new.as_str() {
            buf.seal();
            self.edit_at(r.clone(), &new, r.start, None);
        }
        let to = motion::first_non_blank(&self.buf().rope, a);
        self.set_sel(Sel::at(to));
        self.clamp_cursor();
    }

    /// Asks once; returns true when `name` was the command armed by the previous run.
    pub(crate) fn confirm(&mut self, name: &'static str, msg: String) -> bool {
        if self.was_armed == Some(name) {
            return true;
        }
        self.armed = Some(name);
        self.message = msg;
        false
    }

    pub fn view(&self) -> &View {
        &self.views[self.focus]
    }

    pub fn buf(&self) -> &Buffer {
        &self.buffers[self.views[self.focus].buf]
    }

    /// Moves the cursor and scrolls to it. A cursor landing inside a closed fold opens it.
    pub(crate) fn set_sel(&mut self, sel: Sel) {
        let v = &mut self.views[self.focus];
        v.sel = sel;
        v.follow = true;
        let b = &mut self.buffers[v.buf];
        let (line, _) = motion::line_col(&b.rope, sel.head);
        b.folds.retain(|&(a, e)| !(a < line && line <= e));
        if let Some(p) = b.md.as_deref_mut().filter(|_| self.vim.mode.is_visual()) {
            p.reveal(sel.head);
        }
        v.show_row(b.srow_at(sel.head));
    }

    fn motion(&mut self, m: Motion, extend: bool) {
        let v = &self.views[self.focus];
        let b = &mut self.buffers[v.buf];
        b.seal();
        let sel = v.sel;
        let r = sel.range();
        // Left/Right on a selection collapse it to its edge, as in other editors.
        if !extend && !r.is_empty() && matches!(m, Motion::Left | Motion::Right) {
            self.views[self.focus].want_col = None;
            return self.set_sel(Sel::at(if m == Motion::Left { r.start } else { r.end }));
        }
        let (head, want) = motion::apply(&b.rope, sel.head, v.want_col, m, v.rows.max(1));
        self.views[self.focus].want_col = want;
        self.set_sel(Sel { anchor: if extend { sel.anchor } else { head }, head });
    }

    /// Replaces `r` with `text` and puts the cursor at `cursor`. Insert mode edits form one undo step.
    pub(crate) fn edit_at(&mut self, r: std::ops::Range<usize>, text: &str, cursor: usize, group: Option<Group>) {
        let group = if self.vim.mode.is_typing() && group != Some(Group::Move) { Some(Group::Insert) } else { group };
        let v = &self.views[self.focus];
        let after = Sel::at(cursor);
        self.buffers[v.buf].edit(r, text, v.sel, after, group);
        self.views[self.focus].want_col = None;
        self.set_sel(after);
        self.move_marks();
    }

    /// `buffer.count`: lines, words and characters of the buffer, or of the Visual selection.
    fn count_text(&mut self) {
        if self.buf().special() {
            return self.message = "no text to count here".into();
        }
        let visual = self.vim.mode.is_visual();
        let rope = &self.buf().rope;
        let text = if visual { rope.slice(self.sel_range(self.focus)).to_string() } else { rope.to_string() };
        let n = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        self.message = format!("{}{}, {}, {}", if visual { "selected: " } else { "" }, n(text.lines().count(), "line"), n(text.split_whitespace().count(), "word"), n(text.chars().count(), "character"));
    }

    /// Replaces the selection with `text`.
    fn insert(&mut self, text: &str, group: Option<Group>) {
        let r = self.view().sel.range();
        let group = if r.is_empty() { group } else { None };
        self.edit_at(r.clone(), text, r.start + text.chars().count(), group);
    }

    fn delete(&mut self, forward: bool) {
        if !forward && self.vim.mode == Mode::Replace && self.view().sel.range().is_empty() {
            return self.replace_backspace();
        }
        let v = &self.views[self.focus];
        let len = self.buffers[v.buf].rope.len_chars();
        let mut r = v.sel.range();
        let b = &self.buffers[v.buf];
        if !forward && r.is_empty() && r.start > 0 && self.vim.mode == Mode::Insert && b.syntax.is_some() {
            // Backspace inside an empty pair, `(|)`, takes both.
            let pair = (b.rope.char(r.start - 1), b.rope.get_char(r.start).unwrap_or('\0'));
            if matches!(pair, ('(', ')') | ('[', ']') | ('{', '}') | ('"', '"') | ('\'', '\'') | ('`', '`')) {
                r = r.start - 1..r.start + 1;
            }
        }
        if r.is_empty() {
            r = if forward { r.start..(r.end + 1).min(len) } else { r.start.saturating_sub(1)..r.end };
        }
        if r.is_empty() {
            return;
        }
        self.edit_at(r.clone(), "", r.start, Some(Group::Deleting));
    }

    /// Newline indented for the code around it (`indent_for`); spaces after the cursor go. Between
    /// a bracket pair (`{|}`) the pair opens onto its own lines with the cursor indented inside.
    fn newline(&mut self) {
        let mut r = self.view().sel.range();
        let rope = &self.buf().rope;
        let (line, col) = motion::line_col(rope, r.start);
        let base: String = rope.line(line).chars().take(col).take_while(|c| *c == ' ' || *c == '\t').collect();
        let end = rope.line_to_char(line) + motion::line_len(rope, line);
        let at = (r.end..end).find(|&i| !rope.char(i).is_whitespace()).unwrap_or(end.max(r.end));
        let prev = rope.slice(rope.line_to_char(line)..r.start).chars().filter(|c| !c.is_whitespace()).last();
        let next = rope.get_char(at).filter(|_| at < end);
        let pair = matches!((prev, next), (Some('('), Some(')')) | (Some('['), Some(']')) | (Some('{'), Some('}')));
        let indent = self.indent_for(at, line + 1, true, &base);
        let unit = if base.contains('\t') || indent.contains('\t') { "\t" } else { "    " };
        let first = if pair { format!("{indent}{unit}") } else { indent.clone() };
        let text = if pair { format!("\n{first}\n{indent}") } else { format!("\n{first}") };
        if std::mem::replace(&mut self.vim.fresh_indent, true) && base.chars().count() == col {
            r.start -= col; // nothing typed on this line: its indentation goes
        }
        self.edit_at(r.start..at, &text, r.start + 1 + first.chars().count(), None);
    }

    /// Spaces to the next multiple of 4 (spec 4: 4-space indentation).
    fn indent(&mut self) {
        let (_, col) = motion::line_col(&self.buf().rope, self.view().sel.head);
        self.insert(&" ".repeat(4 - col % 4), Some(Group::Typing));
    }

    fn undo(&mut self, redo: bool) {
        self.vim.rec = None; // undo is not a change that `.` repeats
        let v = &self.views[self.focus];
        let b = &mut self.buffers[v.buf];
        match if redo { b.redo() } else { b.undo() } {
            Some(sel) => {
                // Outside insert mode, undo leaves the cursor at the start of the change, not a selection.
                let sel = if self.vim.mode.is_typing() { sel } else { Sel::at(sel.range().start) };
                self.set_sel(sel);
                self.move_marks();
            }
            None => self.message = format!("nothing to {}", if redo { "redo" } else { "undo" }),
        }
    }

    /// `edit.paste`: the system clipboard where the typing goes: an open prompt (its first line),
    /// else the buffer: at the cursor in Insert mode, after it in Normal (as `"+p`), over a selection.
    fn paste_clipboard(&mut self) {
        let Some(text) = self.clipboard.get().filter(|t| !t.is_empty()) else {
            return self.message = "the clipboard has no text".into();
        };
        let line = text.lines().next().unwrap_or_default();
        if let Some(p) = &mut self.palette {
            if p.typed() {
                p.type_text(line);
                p.refresh();
                self.picker_input_changed();
            }
        } else if self.files.is_some() {
            self.files_search_edit(Some(line));
        } else if self.buf().special() {
            self.message = "no text to paste into here".into();
        } else if self.vim.mode.is_typing() {
            self.insert(&text, None);
        } else {
            self.vim.register = Some('+');
            self.paste(false);
        }
    }

    /// With no selection, copies or cuts the whole line.
    fn copy(&mut self, cut: bool) {
        let selected = self.buf().md.is_some() && !cut && self.vim.mode.is_visual();
        if self.buf().special() && !selected {
            return self.message = "no text to copy here".into();
        }
        let rope = &self.buf().rope;
        let mut r = self.sel_range(self.focus);
        if r.is_empty() {
            let (line, _) = motion::line_col(rope, r.start);
            r = rope.line_to_char(line)..rope.line_to_char((line + 1).min(rope.len_lines()));
        }
        let text: String = rope.slice(r.clone()).into();
        if let Some(b) = self.block() {
            self.clipboard.set(self.block_text(b));
            if cut {
                self.vim.register = Some('_');
                self.operator(crate::modal::Op::Delete);
            }
            return;
        }
        self.clipboard.set(text);
        if cut {
            self.views[self.focus].sel = Sel { anchor: r.start, head: r.end };
            self.delete(false);
        }
    }

    pub(crate) fn save(&mut self) {
        if self.buf().names.is_some() {
            return self.names_finish();
        }
        self.format_before_save();
        let bi = self.views[self.focus].buf;
        let b = &mut self.buffers[bi];
        self.message = match b.save() {
            Ok(()) => format!("saved {}", b.name()),
            Err(e) => return self.message = format!("save failed: {e}"),
        };
        self.calls.push(crate::plugin::Call::Event("buffer.save"));
        self.lsp_saved(bi);
        self.git_file_refresh(bi);
    }

    /// `:w path`: a buffer without a file gets this one and is saved; a buffer with one is
    /// written to `path` as a copy and keeps its own. An existing file needs `force` (`:w!`).
    pub(crate) fn save_as(&mut self, path: &str, force: bool) -> bool {
        let path = crate::palette::expand(path);
        if !force && path.exists() {
            self.message = format!("{} exists (add ! to overwrite)", path.display());
            return false;
        }
        let bi = self.views[self.focus].buf;
        let b = &self.buffers[bi];
        if b.special() {
            self.message = "an image, terminal or preview is not saved".into();
            return false;
        }
        if b.path.is_some() {
            let text = if b.crlf { b.rope.to_string().replace('\n', "\r\n") } else { b.rope.to_string() };
            self.message = match std::fs::write(&path, text) {
                Ok(()) => format!("wrote a copy to {}", path.display()),
                Err(e) => format!("save failed: {e}"),
            };
            return false; // the buffer itself is not saved
        }
        // The config directory (its themes/ too) may not be there yet.
        if let (Some(config), Some(dir)) = (&self.languages.dir, path.parent())
            && dir.starts_with(config)
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            self.message = format!("{}: {e}", dir.display());
            return false;
        }
        self.buffers[bi].path = Some(path.clone());
        self.save();
        if self.buffers[bi].disk.is_none() {
            self.buffers[bi].path = None; // failed: stays a scratch buffer
            return false;
        }
        self.remember(&path);
        self.attach_syntax(bi);
        self.attach_lsp(bi);
        true
    }

    /// `zz`: scrolls so the cursor's line is in the middle of the view (smoothly, as any scroll).
    pub(crate) fn center(&mut self) {
        let v = &mut self.views[self.focus];
        let b = &self.buffers[v.buf];
        let row = b.srow_at(v.sel.head);
        v.scroll_y.target = row.saturating_sub(v.rows.max(1) / 2) as f32;
    }

    /// `zt` and `zb`: scrolls so the cursor's line is at the top or the bottom of the view.
    fn scroll_cursor_to(&mut self, bottom: bool) {
        let v = &mut self.views[self.focus];
        let row = self.buffers[v.buf].srow_at(v.sel.head);
        v.scroll_y.target = if bottom { (row + 1).saturating_sub(v.rows.max(1)) } else { row } as f32;
    }

    /// Ctrl+E and Ctrl+Y: scrolls by count rows; the cursor stays on its line while that is in view.
    fn scroll_rows(&mut self, down: bool) {
        let n = self.vim.count.take().unwrap_or(1);
        let v = &self.views[self.focus];
        let b = &self.buffers[v.buf];
        let last = b.srow_of(motion::last_line(&b.rope));
        let top = v.scroll_y.target.max(0.0) as usize;
        let top = if down { top.saturating_add(n).min(last) } else { top.saturating_sub(n) };
        let row = b.srow_at(v.sel.head);
        let to = row.clamp(top, top + v.rows.max(1) - 1);
        self.views[self.focus].scroll_y.target = top as f32;
        if to != row {
            let (line, seg) = b.sline_of(to);
            // A line that begins above the view: the next one.
            let line = if to > row && seg > 0 { line + 1 } else { line };
            self.go(|c| c.vertical_to(line));
            self.clamp_cursor();
        }
    }

    /// Reloads open files changed on disk (by an agent, git, a formatter) that have no unsaved
    /// changes here; says which changed and which were kept.
    pub(crate) fn check_disk(&mut self) {
        let (mut reloaded, mut kept) = (Vec::new(), Vec::new());
        for b in &mut self.buffers {
            match b.check_disk() {
                Some(true) => reloaded.push(b.name()),
                Some(false) => kept.push(b.name()),
                None => {}
            }
        }
        if reloaded.is_empty() && kept.is_empty() {
            return;
        }
        for v in &mut self.views {
            let len = self.buffers[v.buf].rope.len_chars();
            v.sel = Sel { anchor: v.sel.anchor.min(len), head: v.sel.head.min(len) };
        }
        let mut m = Vec::new();
        if !reloaded.is_empty() {
            m.push(format!("reloaded {}", reloaded.join(", ")));
        }
        if !kept.is_empty() {
            m.push(format!("changed on disk, unsaved changes kept: {}", kept.join(", ")));
        }
        self.message = m.join("; ");
    }

    /// Moves what points into edited buffers with their text: the views besides the focused one
    /// (that one's command placed it) and the debugger's breakpoints, sent again if a session runs.
    /// Run after edits and once a frame, so every buffer's log is emptied.
    pub fn move_marks(&mut self) {
        for b in 0..self.buffers.len() {
            if self.buffers[b].edits.is_empty() {
                continue;
            }
            let edits = std::mem::take(&mut self.buffers[b].edits);
            self.move_places(b, &edits);
            let len = self.buffers[b].rope.len_chars();
            for (_, v) in self.views.iter_mut().enumerate().filter(|(i, v)| v.buf == b && *i != self.focus) {
                let (a, h) = edits.iter().fold((v.sel.anchor, v.sel.head), |(a, h), e| (e.char(a), e.char(h)));
                v.sel = Sel { anchor: a.min(len), head: h.min(len) };
            }
            let Some(path) = self.buffers[b].path.clone() else { continue };
            let Some(bs) = self.debug.breakpoints.get_mut(&path) else { continue };
            let before: Vec<usize> = bs.iter().map(|bp| bp.line).collect();
            for bp in bs.iter_mut() {
                bp.line = edits.iter().fold(bp.line, |l, e| e.line(l));
            }
            // Two on one line (theirs merged): one stays.
            bs.dedup_by_key(|bp| bp.line);
            if bs.iter().map(|bp| bp.line).ne(before) {
                self.send_breakpoints(&path);
            }
        }
        // The focused view's own buffer can still be shorter than another view expects.
        let len = self.buffers[self.views[self.focus].buf].rope.len_chars();
        let v = &mut self.views[self.focus];
        v.sel = Sel { anchor: v.sel.anchor.min(len), head: v.sel.head.min(len) };
    }

    /// Gives buffer `i` a syntax tree when its file is in a known language; reports a missing grammar.
    pub fn attach_syntax(&mut self, i: usize) {
        let Some(path) = self.buffers[i].path.clone() else { return };
        match self.languages.for_path(&path).map(|l| l.and_then(Syntax::new)) {
            Some(Ok(s)) => self.buffers[i].syntax = Some(s),
            Some(Err(e)) => self.message = e,
            None => {}
        }
    }

    /// Reparses the shown buffers that changed; true when any did (draw again).
    /// shortcut: parses on the UI thread between frames; move it to a thread if big files make keys wait.
    pub fn parse_syntax(&mut self) -> bool {
        let mut any = false;
        for v in &self.views {
            let b = &mut self.buffers[v.buf];
            if let Some(s) = &mut b.syntax {
                any |= s.parse(&b.rope);
            }
        }
        any
    }

    /// Called when a grammar build finished with `msg`: buffers without syntax try again.
    pub fn grammars_built(&mut self, msg: String) {
        let restart = self.languages.retry_failed();
        self.message = msg;
        for i in 0..self.buffers.len() {
            if self.buffers[i].syntax.is_none() {
                self.attach_syntax(i);
            }
        }
        if restart {
            self.message.push_str("; restart Prowl to load the updated ones");
        }
    }

    /// Moves the divider of the focused window's innermost split of that direction a step
    /// toward `sign`, and stays in resize mode.
    fn resize(&mut self, vertical: bool, sign: f32) {
        self.resize_mode = self.layout.nudge(self.focus, vertical, sign * 0.05);
        self.message = if self.resize_mode { "resize: arrows or h j k l, = equal, Esc done".into() } else { format!("no {} split to resize", if vertical { "side-by-side" } else { "stacked" }) };
    }

    /// `help.about`.
    pub(crate) fn open_about(&mut self) {
        let again = self.again.fourth(std::time::Instant::now());
        self.palette = Some(crate::palette::Palette::about(again));
    }

    /// The code font's size, `step` tenths up (down) from the theme's, within 50%..300%.
    fn zoom_font(&mut self, step: i32) {
        self.font_zoom = step.clamp(-5, 20);
        self.message = format!("code font {}%", 100 + 10 * self.font_zoom);
    }

    pub(crate) fn show_buffer(&mut self, buf: usize) {
        if buf != self.view().buf {
            self.leaving();
        }
        let v = &mut self.views[self.focus];
        self.buffers[v.buf].last_sel = v.sel;
        let mut tabs = std::mem::take(&mut v.tabs);
        if self.buffers[v.buf].dashboard.is_some() {
            tabs.retain(|b| *b != v.buf); // the start page gives its tab up
        }
        if !tabs.contains(&buf) {
            tabs.push(buf);
        }
        *v = View { rows: v.rows, tabs, bar: v.bar, ..View::new(buf) };
        let len = self.buffers[buf].rope.len_chars();
        let s = self.buffers[buf].last_sel;
        self.set_sel(Sel { anchor: s.anchor.min(len), head: s.head.min(len) });
        self.message.clear(); // its name is in the status line
        if let Some(g) = self.buffers[buf].git.as_deref_mut() {
            g.refresh(); // changes made since it was last shown
        }
        if let Some(b) = self.buffers[buf].build.as_deref_mut() {
            b.shown();
        }
        self.refresh_dashboard(buf);
        self.git_file_refresh(buf);
        self.check_disk();
    }

    /// The buffer picker's choice: the pane already showing `buf` takes the focus; else this
    /// pane when it has a tab for it, else another pane that has one; else it opens here.
    pub(crate) fn go_to_buffer(&mut self, buf: usize) {
        let other = |f: &dyn Fn(&View) -> bool| (0..self.views.len()).find(|&i| i != self.focus && f(&self.views[i]));
        let here = &self.views[self.focus];
        let target = if here.buf == buf || here.tabs.contains(&buf) { None } else { other(&|v| v.buf == buf).or_else(|| other(&|v| v.tabs.contains(&buf))) };
        if let Some(vi) = target {
            self.lsp.hover = None;
            self.focus = vi;
        }
        if self.views[self.focus].buf != buf {
            self.show_buffer(buf);
        }
    }

    /// A pane shows `buf`, and no maximized one hides it.
    pub(crate) fn in_view(&self, buf: usize) -> bool {
        (0..self.views.len()).any(|v| self.views[v].buf == buf && self.maximized.is_none_or(|m| m.0 == v || self.max.target == 0.0))
    }

    /// The next (or previous) tab of this pane.
    fn cycle_buffer(&mut self, forward: bool) {
        let v = &self.views[self.focus];
        let n = v.tabs.len();
        let i = v.tabs.iter().position(|b| *b == v.buf).unwrap_or(0);
        self.show_buffer(v.tabs[if forward { (i + 1) % n } else { (i + n - 1) % n }]);
    }

    /// Closes this pane's tab. A buffer no other pane has a tab for closes with it (asking
    /// when it has unsaved changes); one another pane has stays open there.
    pub(crate) fn close_buffer(&mut self) {
        let buf = self.views[self.focus].buf;
        if self.views.iter().enumerate().any(|(i, v)| i != self.focus && v.tabs.contains(&buf)) {
            let v = &mut self.views[self.focus];
            if v.tabs.len() == 1 {
                self.message = "the last tab of this pane (Ctrl+W q closes the pane)".into();
                return;
            }
            let i = v.tabs.iter().position(|b| *b == buf).unwrap_or(0);
            v.tabs.remove(i);
            let next = v.tabs[i.min(v.tabs.len() - 1)];
            self.show_buffer(next);
            return;
        }
        let name = self.buffers[buf].name();
        if self.buffers[buf].dirty() && !self.confirm("buffer.close", format!("{name} has unsaved changes: buffer.close again to discard")) {
            return;
        }
        self.remove_buffer(buf);
    }

    /// Closes buffer `buf` without asking; views showing it show a neighbour.
    pub(crate) fn remove_buffer(&mut self, buf: usize) {
        let name = self.buffers[buf].name();
        self.lsp_closed(buf);
        if self.buffers.len() == 1 {
            self.buffers[0] = Buffer::new("", None);
        } else {
            self.buffers.remove(buf);
        }
        self.jumps.closed(buf);
        let n = self.buffers.len();
        for v in &mut self.views {
            let at = v.tabs.iter().position(|b| *b == buf);
            v.tabs.retain(|b| *b != buf);
            v.tabs.iter_mut().filter(|b| **b > buf).for_each(|b| *b -= 1);
            if v.buf == buf {
                // The tab that took its place, else the one before it, else any buffer.
                let next = at.and_then(|i| v.tabs.get(i).or(v.tabs.last())).copied().unwrap_or(buf.min(n - 1));
                let mut tabs = std::mem::take(&mut v.tabs);
                if !tabs.contains(&next) {
                    tabs.push(next);
                }
                *v = View { rows: v.rows, tabs, bar: v.bar, ..View::new(next) };
            } else if v.buf > buf {
                v.buf -= 1;
            }
        }
        // A preview of the closed buffer keeps its last rendering.
        for p in self.buffers.iter_mut().filter_map(|b| b.md.as_deref_mut()) {
            p.source = p.source.filter(|s| *s != buf).map(|s| if s > buf { s - 1 } else { s });
        }
        self.refresh_dashboard(self.view().buf); // the last file closed: the start page is back
        self.message = format!("closed {name}");
    }

    fn split(&mut self, vertical: bool) {
        let new = self.views.len();
        self.views.push(self.views[self.focus].clone());
        self.layout.split(self.focus, new, vertical);
        self.focus = new;
    }

    /// Closes the panes showing buffer `b` (the last pane stays); the buffer stays open.
    pub(crate) fn close_panes(&mut self, b: usize) {
        while let Some(vi) = self.views.iter().position(|v| v.buf == b) {
            if !self.layout.remove(vi) {
                break;
            }
            self.views.remove(vi);
            if self.focus > vi || self.focus == self.views.len() {
                self.focus -= 1;
            }
        }
    }

    pub(crate) fn close_window(&mut self) {
        if !self.layout.remove(self.focus) {
            self.message = "last window".into();
            return;
        }
        self.views.remove(self.focus);
        self.focus = self.focus.min(self.views.len() - 1);
    }

    /// `window.maximize`: the focused window alone, and back.
    fn maximize(&mut self) {
        if self.max.target == 1.0 {
            self.max.target = 0.0;
        } else if self.views.len() == 1 {
            self.message = "only one window".into();
        } else {
            if self.maximized.is_some_and(|m| m.0 != self.focus) {
                self.max.value = 0.0; // another one is still shrinking back
            }
            self.maximized = Some((self.focus, self.views.len()));
            self.max.target = 1.0;
        }
    }

    /// Where each view is in `area` and how much of its tab bar shows, gliding; true while any moves. A maximized window goes back
    /// when another gets the focus, is opened or closed, or they are resized.
    pub fn step_panes(&mut self, dt: f32, duration_ms: f32, area: crate::layout::Rect, gap: f32, out: &mut Vec<(usize, crate::layout::Rect)>) -> bool {
        let mut moving = self.layout.step(dt, duration_ms);
        for v in &mut self.views {
            v.bar.target = (v.tabs.len() > 1) as u8 as f32;
            moving |= v.bar.step(dt, duration_ms);
        }
        self.layout.rects(area, gap, out);
        if let Some((v, n)) = self.maximized {
            if self.focus != v || self.views.len() != n || self.resize_mode {
                self.max.target = 0.0;
            }
            moving |= self.max.step(dt, duration_ms);
            if self.max.value == 0.0 && self.max.target == 0.0 || self.views.len() < n {
                (self.maximized, self.max) = (None, Smooth::default()); // a closed one renumbered them
            } else {
                crate::layout::maximize(out, v, area, self.max.value);
            }
        }
        moving
    }

    /// Buffer `i`'s name for its tab: with the folder that tells it from another open file of the
    /// same name.
    pub fn tab_name(&self, i: usize) -> String {
        let name = self.buffers[i].name();
        let Some(path) = &self.buffers[i].path else { return name };
        let others: Vec<_> = self.buffers.iter().filter_map(|b| b.path.as_ref()).filter(|p| *p != path && p.file_name() == path.file_name()).collect();
        if others.is_empty() {
            return name;
        }
        let dir = |p: &std::path::Path, up: usize| p.ancestors().nth(up).and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        let telling = (1..path.components().count()).filter_map(|up| Some((up, dir(path, up)?))).find(|(up, d)| others.iter().all(|o| dir(o, *up).as_ref() != Some(d)));
        telling.map_or(name.clone(), |(_, d)| format!("{d}/{name}"))
    }

    /// View `v` fades back: it has no focus and does not go with the one that has (a preview and its
    /// source, the debugger's panes and the code).
    pub fn dimmed(&self, v: usize) -> bool {
        let (b, f) = (self.views[v].buf, self.view().buf);
        let previews = |p: usize, of: usize| self.buffers[p].md.as_ref().is_some_and(|m| m.source == Some(of));
        v != self.focus && !previews(b, f) && !previews(f, b) && [b, f].iter().all(|&b| self.buffers[b].debug.is_none())
    }

    fn cycle_focus(&mut self, step: usize) {
        let mut order = Vec::new();
        self.layout.order(&mut order);
        let i = order.iter().position(|v| *v == self.focus).unwrap_or(0);
        self.focus = order[(i + step) % order.len()];
    }

    /// Ctrl+W h/j/k/l: the nearest window on that side, one overlapping this one's rows (or
    /// columns) first, as in Vim.
    fn focus_toward(&mut self, dx: f32, dy: f32) {
        let mut rects = Vec::new();
        self.layout.rects(crate::layout::Rect { x: 0.0, y: 0.0, w: 1000.0, h: 1000.0 }, 0.0, &mut rects);
        let Some(&(_, f)) = rects.iter().find(|(v, _)| *v == self.focus) else { return };
        let best = rects
            .iter()
            .filter_map(|&(v, r)| {
                // Distance to it along the direction (it must lie wholly that way), then how far apart sideways.
                let gap = if dx < 0.0 { f.x - (r.x + r.w) } else if dx > 0.0 { r.x - (f.x + f.w) } else if dy < 0.0 { f.y - (r.y + r.h) } else { r.y - (f.y + f.h) };
                let side = if dx != 0.0 { (r.y + r.h / 2.0 - (f.y + f.h / 2.0)).abs() } else { (r.x + r.w / 2.0 - (f.x + f.w / 2.0)).abs() };
                (v != self.focus && gap >= 0.0).then_some((gap, side, v))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        if let Some((.., v)) = best {
            self.lsp.hover = None;
            self.focus = v;
        }
    }

    pub(crate) fn dirty_names(&self) -> Vec<String> {
        self.buffers.iter().filter(|b| b.dirty()).map(|b| b.name()).collect()
    }

    pub fn request_quit(&mut self) {
        let (dirty, task) = (self.dirty_names(), self.file_tasks.text());
        let ask = match (dirty.is_empty(), task.is_empty()) {
            (true, true) => None,
            (true, false) => Some(format!("still {task}. Quit again to cut it short")),
            (false, _) => Some(format!("unsaved: {}. Quit again to discard", dirty.join(", ")) + if task.is_empty() { "" } else { " and cut the file operation short" }),
        };
        if ask.is_none_or(|q| self.confirm("editor.quit", q)) {
            self.quit = true;
        }
    }

    /// A click on a tab: focuses the view and shows the buffer in it.
    pub fn click_tab(&mut self, view: usize, buf: usize) {
        self.lsp.hover = None;
        self.focus = view;
        if self.views[view].buf != buf {
            self.show_buffer(buf);
        }
    }

    /// A click on a tab's ×: closes that tab of that pane as `SPC b d` does (asking again for
    /// unsaved changes, showing the tab meanwhile); the pane keeps showing what it showed.
    pub fn close_tab(&mut self, view: usize, buf: usize) {
        self.lsp.hover = None;
        self.focus = view;
        // A pane's only tab, with other panes open (a split the compile output or the agent
        // opened): the pane goes, the buffer stays (shown again by what opened it).
        if self.views.len() > 1 && self.views[view].tabs == [buf] {
            return self.close_window();
        }
        let shown = self.views[view].buf;
        if shown != buf {
            self.show_buffer(buf);
        }
        let n = self.buffers.len();
        self.run(Editor::close_buffer);
        let removed = self.buffers.len() < n;
        if shown != buf && (removed || !self.views[view].tabs.contains(&buf)) {
            // A closed buffer shifted the ones after it down.
            let shown = if removed && shown > buf { shown - 1 } else { shown };
            let msg = std::mem::take(&mut self.message);
            if self.views[view].tabs.contains(&shown) || self.buffers[shown].dashboard.is_some() {
                self.show_buffer(shown);
            }
            self.message = msg;
        }
    }

    /// What view `vi` shows of its content, for its scroll bar: the first row, rows shown, rows in
    /// all (in whatever unit that pane scrolls). None when it all fits.
    pub fn scroll_span(&self, vi: usize) -> Option<[f32; 3]> {
        let v = &self.views[vi];
        let b = &self.buffers[v.buf];
        let [at, page, all] = if let Some(t) = &b.term {
            t.scrolled()
        } else if let Some(p) = &b.md {
            [p.scroll.value, p.page, p.height]
        } else if let Some(x) = &b.build {
            [x.scroll.value, x.page, x.height]
        } else if let Some(g) = &b.git {
            [g.scroll.value, g.page, g.height]
        } else if let Some(d) = &b.debug {
            [d.scroll.value, d.page, d.height]
        } else if b.special() {
            return None;
        } else {
            // The last row can be scrolled up to the top.
            let last = b.rope.len_lines().saturating_sub(1);
            let page = v.rows.max(1) as f32;
            [v.scroll_y.value, page, (b.srow_of(last) + b.line_rows(last) - 1) as f32 + page]
        };
        (all > page && page > 0.0).then(|| [at.clamp(0.0, all - page), page, all])
    }

    /// Scrolls view `vi` (smoothly) to `at`, in `scroll_span`'s unit: its scroll bar was dragged.
    pub fn scroll_to(&mut self, vi: usize, at: f32) {
        let Some([_, page, all]) = self.scroll_span(vi) else { return };
        let at = at.clamp(0.0, all - page);
        let v = &mut self.views[vi];
        let b = &mut self.buffers[v.buf];
        // At the end, output that still comes keeps the end in view, as with the wheel.
        let follow = at >= all - page - 1.0;
        if let Some(t) = &b.term {
            t.scroll_to(at);
        } else if let Some(p) = &mut b.md {
            p.scroll.target = at;
        } else if let Some(x) = &mut b.build {
            (x.scroll.target, x.follow) = (at, follow);
        } else if let Some(g) = &mut b.git {
            g.scroll.target = at;
        } else if let Some(d) = &mut b.debug {
            (d.scroll.target, d.follow) = (at, follow);
        } else {
            self.lsp.hover = None; // it would float over other text
            v.scroll_y.target = at.round();
        }
    }

    /// Focuses the view and places the cursor; `extend` keeps the anchor (mouse drag).
    pub fn click(&mut self, view: usize, at: usize, extend: bool) {
        self.grab = None;
        self.lsp.hover = None;
        self.focus = view;
        self.buffers[self.views[view].buf].seal();
        let anchor = if extend { self.views[view].sel.anchor } else { at };
        self.views[view].want_col = None;
        self.set_sel(Sel { anchor, head: at });
        if !self.vim.mode.is_typing() {
            // A drag selects in Visual mode; a plain click returns to Normal.
            self.vim.mode = if anchor != at { Mode::Visual } else { Mode::Normal };
            self.clamp_cursor();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mem(Option<String>);
    impl Clipboard for Mem {
        fn get(&mut self) -> Option<String> {
            self.0.clone()
        }
        fn set(&mut self, t: String) {
            self.0 = Some(t);
        }
    }

    fn ed(text: &str) -> (Editor, Registry) {
        (Editor::new(vec![Buffer::new(text, None)], Box::new(Mem(None))), Registry::builtin())
    }

    fn run(e: &mut Editor, r: &Registry, name: &'static str) {
        e.run(r.get(name).unwrap_or_else(|| panic!("no command {name}")));
    }

    #[test]
    fn handed_over_files_open_and_let_go_when_closed() {
        use std::{io::Read, os::unix::net::UnixStream};
        let dir = std::env::temp_dir().join(format!("prowl-handed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        let (mut e, r) = ed("x");
        run(&mut e, &r, "palette.open");
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let waits = || (&ours).read(&mut [0]).is_err();
        e.open_handed(&[a.clone(), dir.clone(), b.clone()], Some(theirs));
        assert!(e.palette.is_none());
        assert_eq!(e.buf().path.as_ref(), Some(&a), "the first one is shown");
        assert!(e.message.contains(&*dir.to_string_lossy()), "a folder is no file: {}", e.message);
        e.ex("wq");
        assert!(!e.quit && waits(), "one is left");
        e.open_handed(std::slice::from_ref(&b), None);
        e.type_text("y");
        e.ex("q!");
        assert!(!e.quit && !waits(), "both closed, Prowl is not");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn resize_mode_moves_the_divider_until_escape() {
        let (mut e, r) = ed("x");
        run(&mut e, &r, "window.split_right");
        for k in ["space", "right", "l", "l"] {
            e.key(k, None);
        }
        assert_eq!(e.mode_name(), "RESIZE");
        assert!(matches!(e.layout, Layout::Split { ratio, .. } if (ratio - 0.65).abs() < 1e-6));
        e.key("x", None); // other keys do nothing here
        assert_eq!(e.buf().rope.to_string(), "x");
        e.key("escape", None);
        assert_eq!(e.mode_name(), "NORMAL");
        run(&mut e, &r, "window.resize_up");
        assert!(!e.resize_mode, "no stacked split: stays out of resize mode");
    }

    #[test]
    fn the_tab_bar_shows_with_more_than_one_tab() {
        let (mut e, r) = ed("x");
        let bar = |e: &mut Editor| {
            let mut out = Vec::new();
            while e.step_panes(1.0 / 60.0, 100.0, crate::layout::Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 }, 0.0, &mut out) {}
            e.view().bar.value
        };
        assert_eq!(bar(&mut e), 0.0);
        run(&mut e, &r, "buffer.new");
        assert_eq!(e.view().bar.value, 0.0, "it slides in");
        assert_eq!(bar(&mut e), 1.0);
        run(&mut e, &r, "buffer.close");
        assert_eq!((e.view().bar.value, bar(&mut e)), (1.0, 0.0), "and out");
    }

    #[test]
    fn maximize_goes_back_by_key_and_when_the_windows_change() {
        let (mut e, r) = ed("x");
        let area = crate::layout::Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        let shown = |e: &mut Editor| {
            let mut out = Vec::new();
            while { out.clear(); e.step_panes(1.0 / 60.0, 100.0, area, 0.0, &mut out) } {}
            out
        };
        run(&mut e, &r, "window.maximize");
        assert_eq!((shown(&mut e).len(), e.message.as_str()), (1, "only one window"));
        run(&mut e, &r, "window.split_right");
        let max = |e: &mut Editor| {
            ["C-w", "m"].iter().for_each(|k| e.key(k, None));
            assert_eq!(shown(e), [(e.focus, area)]);
        };
        max(&mut e);
        ["C-w", "m"].iter().for_each(|k| e.key(k, None));
        assert_eq!(shown(&mut e).len(), 2, "again: back");
        for (cmd, n) in [("window.focus_left", 2), ("window.resize_right", 2), ("window.split_down", 3), ("window.close", 2)] {
            e.key("escape", None);
            max(&mut e);
            run(&mut e, &r, cmd);
            assert_eq!((shown(&mut e).len(), e.maximized), (n, None), "{cmd}");
        }
    }

    #[test]
    fn ctrl_tab_goes_around_this_panes_tabs() {
        let (mut e, r) = ed("a");
        e.key("C-tab", None); // one tab: nothing to go to
        run(&mut e, &r, "buffer.new");
        run(&mut e, &r, "buffer.new");
        let mut go = |k: &str| {
            e.key(k, None);
            e.view().buf
        };
        assert_eq!(["C-tab", "C-tab", "C-S-tab", "C-S-tab"].map(&mut go), [0, 1, 0, 2]);
        go("i");
        assert_eq!(go("C-tab"), 0, "while typing too");
        e.start_dashboard();
        e.key("C-tab", None);
    }

    #[test]
    fn scroll_span_reaches_both_ends() {
        let (mut e, _) = ed("a\nb\nc\nd");
        e.views[0].rows = 2;
        assert_eq!(e.scroll_span(0), Some([0.0, 2.0, 5.0]));
        e.views[0].scroll_y.value = 3.0; // the last line at the top: as far as the wheel goes
        assert_eq!(e.scroll_span(0), Some([3.0, 2.0, 5.0]));
        for (to, at) in [(1.4, 1.0), (99.0, 3.0), (-5.0, 0.0)] {
            e.scroll_to(0, to);
            assert_eq!(e.views[0].scroll_y.target, at);
        }
        let (mut e, _) = ed("a");
        assert_eq!(e.scroll_span(0), None, "one line: nothing to scroll");
        e.start_dashboard();
        assert_eq!(e.scroll_span(0), None);
        // Shorter than its pane, as a small git diff.
        e.buffers[0] = Buffer::new("", None);
        e.buffers[0].debug = Some(Box::new(crate::debug::Pane { console: true, fade: Smooth::default(), scroll: Smooth::default(), height: 100.0, page: 524.0, line: 20.0, follow: false, glide: Default::default() }));
        assert_eq!(e.scroll_span(0), None);
        e.scroll_to(0, 50.0);
    }

    #[test]
    fn counts_the_buffer_or_the_selection() {
        let (mut e, _) = ed("one two\nżółw\n");
        for (keys, want) in [(&["g", "C-g"][..], "2 lines, 3 words, 13 characters"), (&["v", "e", "g", "C-g"], "selected: 1 line, 1 word, 3 characters"), (&["V", "g", "C-g"], "selected: 1 line, 2 words, 8 characters")] {
            for k in keys {
                e.key(k, None);
            }
            assert_eq!(e.message, want);
        }
    }

    #[test]
    fn every_default_key_has_a_command() {
        let r = Registry::builtin();
        for cmd in Keymaps::default().commands() {
            assert!(r.get(cmd).is_some(), "{cmd}");
        }
    }

    #[test]
    fn typing_editing_and_clipboard() {
        let (mut e, r) = ed("    foo\nbar");
        run(&mut e, &r, "cursor.line_end");
        run(&mut e, &r, "edit.newline");
        e.type_text("x");
        assert_eq!(e.buf().rope.to_string(), "    foo\n    x\nbar");
        run(&mut e, &r, "select.line_start");
        run(&mut e, &r, "edit.cut");
        assert_eq!(e.buf().rope.to_string(), "    foo\n    \nbar");
        run(&mut e, &r, "cursor.buffer_end");
        run(&mut e, &r, "edit.paste");
        assert_eq!(e.buf().rope.to_string(), "    foo\n    \nbarx");
        run(&mut e, &r, "edit.undo");
        run(&mut e, &r, "edit.undo");
        assert_eq!(e.buf().rope.to_string(), "    foo\n    x\nbar");
        run(&mut e, &r, "select.all");
        run(&mut e, &r, "edit.backspace");
        assert_eq!(e.buf().rope.to_string(), "");
    }

    #[test]
    fn quit_and_close_ask_when_dirty() {
        let (mut e, r) = ed("a");
        e.type_text("b");
        run(&mut e, &r, "editor.quit");
        assert!(!e.quit && e.message.contains("unsaved"));
        run(&mut e, &r, "cursor.left"); // any other command disarms
        run(&mut e, &r, "editor.quit");
        assert!(!e.quit);
        run(&mut e, &r, "editor.quit");
        assert!(e.quit);
    }

    #[test]
    fn focus_moves_by_direction() {
        // 0 | 1, then 1 split down: 0 | (1 over 2).
        let (mut e, r) = ed("x\n");
        run(&mut e, &r, "window.split_right");
        run(&mut e, &r, "window.split_down");
        let at = |e: &Editor| e.focus;
        let start = at(&e);
        run(&mut e, &r, "window.focus_up");
        let top = at(&e);
        assert_ne!(top, start, "up from the bottom right window");
        run(&mut e, &r, "window.focus_up");
        assert_eq!(at(&e), top, "nothing above: stays");
        run(&mut e, &r, "window.focus_left");
        let left = at(&e);
        run(&mut e, &r, "window.focus_left");
        assert_eq!(at(&e), left, "nothing further left");
        run(&mut e, &r, "window.focus_down");
        assert_eq!(at(&e), left, "the left window spans the height");
        run(&mut e, &r, "window.focus_right");
        assert!(at(&e) == top || at(&e) == start, "right goes back to a right-hand window");
    }

    #[test]
    fn each_pane_has_its_own_tabs() {
        let (mut e, r) = ed("a");
        e.buffers.push(Buffer::new("b", None));
        e.buffers.push(Buffer::new("c", None));
        e.views[0].tabs = vec![0];
        run(&mut e, &r, "window.split_right");
        e.show_buffer(1);
        assert_eq!((&e.views[0].tabs, &e.views[1].tabs), (&vec![0], &vec![0, 1]), "a split starts with its pane's tabs");
        run(&mut e, &r, "buffer.next");
        assert_eq!(e.view().buf, 0, "cycles this pane's tabs only");
        run(&mut e, &r, "buffer.close");
        assert_eq!((e.buffers.len(), &e.views[1].tabs, e.view().buf), (3, &vec![1], 1), "a buffer another pane has only loses this tab");
        e.focus = 0;
        e.show_buffer(1);
        e.focus = 1;
        run(&mut e, &r, "buffer.close");
        assert_eq!((e.buffers.len(), &e.views[1].tabs), (3, &vec![1]), "the pane's last tab stays");
        e.focus = 0;
        e.show_buffer(2);
        run(&mut e, &r, "buffer.close"); // c: only here, so it closes
        assert_eq!((e.buffers.len(), &e.views[0].tabs, e.views[0].buf, &e.views[1].tabs), (2, &vec![0, 1], 1, &vec![1]));
    }

    #[test]
    fn picking_a_buffer_goes_to_the_pane_that_has_it() {
        let (mut e, r) = ed("a");
        e.buffers.push(Buffer::new("b", None));
        e.buffers.push(Buffer::new("c", None));
        run(&mut e, &r, "window.split_right");
        e.show_buffer(1);
        e.focus = 0;
        e.go_to_buffer(1);
        assert_eq!((e.focus, e.views[0].buf), (1, 0), "shown in the other pane: focus moves there");
        e.go_to_buffer(2);
        assert_eq!((e.focus, e.view().buf), (1, 2), "in no pane: opens here");
        e.go_to_buffer(1);
        assert_eq!((e.focus, e.view().buf), (1, 1), "this pane has a tab for it: here");
    }

    #[test]
    fn closing_a_background_tab_keeps_the_shown_one() {
        let (mut e, _) = ed("a");
        e.buffers.push(Buffer::new("b", None));
        e.buffers.push(Buffer::new("c", None));
        e.views[0].tabs = vec![0, 1, 2];
        e.show_buffer(2);
        e.close_tab(0, 0);
        assert_eq!((e.buffers.len(), &e.views[0].tabs, e.view().buf), (2, &vec![0, 1], 1), "c is still shown, now number 1");
        e.type_text("x");
        e.close_tab(0, 1);
        assert_eq!(e.buffers.len(), 2, "unsaved: asks first");
        e.close_tab(0, 1);
        assert_eq!(e.buffers.len(), 1, "the second click closes it");
    }

    #[test]
    fn center_scrolls_the_cursor_line_to_the_middle() {
        let (mut e, r) = ed(&"x\n".repeat(100));
        e.views[0].rows = 10;
        e.set_sel(Sel::at(e.buf().rope.line_to_char(50)));
        run(&mut e, &r, "view.center");
        assert_eq!(e.view().scroll_y.target, 45.0);
        e.set_sel(Sel::at(2));
        run(&mut e, &r, "view.center");
        assert_eq!(e.view().scroll_y.target, 0.0, "not above the first line");
    }

    #[test]
    fn splits_buffers_and_scroll_follow() {
        let (mut e, r) = ed(&"line\n".repeat(50));
        e.buffers.push(Buffer::new("other", None));
        e.views[0].tabs.push(1);
        e.views[0].rows = 10;
        run(&mut e, &r, "cursor.page_down");
        run(&mut e, &r, "cursor.page_down");
        assert_eq!(e.view().scroll_y.target, 11.0);
        run(&mut e, &r, "window.split_right");
        assert_eq!((e.focus, e.views.len()), (1, 2));
        run(&mut e, &r, "buffer.next");
        assert_eq!((e.views[1].buf, e.views[0].buf), (1, 0));
        run(&mut e, &r, "buffer.close");
        assert_eq!((e.buffers.len(), e.views[1].buf), (2, 0), "the other pane still has a tab for it");
        run(&mut e, &r, "window.close");
        assert_eq!((e.focus, e.views.len()), (0, 1));
        run(&mut e, &r, "window.close");
        assert_eq!(e.message, "last window");
    }

    #[test]
    fn a_tab_names_the_folder_when_two_files_share_a_name() {
        let open = |p: &str| {
            let mut b = Buffer::new("", None);
            b.path = Some(p.into());
            b
        };
        let e = Editor::new(vec![open("/w/crates/core/src/lib.rs"), open("/w/crates/ui/src/lib.rs"), open("/w/src/main.rs")], Box::new(Mem(None)));
        assert_eq!([0, 1, 2].map(|i| e.tab_name(i)), ["core/lib.rs", "ui/lib.rs", "main.rs"]);
    }
}
