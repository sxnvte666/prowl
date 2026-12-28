//! A text buffer: rope, file path, undo history as a tree.

use std::{fs, io::{self, Write}, path::{Path, PathBuf}};

use ropey::Rope;

/// Selection as char indices; `head` is the cursor. Empty when anchor == head.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sel {
    pub anchor: usize,
    pub head: usize,
}

impl Sel {
    pub fn at(i: usize) -> Self {
        Self { anchor: i, head: i }
    }
    pub fn range(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}

/// An extra cursor (mc.rs): its selection and the column vertical moves keep, as `View` has.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cursor {
    pub sel: Sel,
    pub want: Option<usize>,
}

impl Cursor {
    pub fn at(i: usize) -> Self {
        Self { sel: Sel::at(i), want: None }
    }
}

/// Consecutive edits of the same kind merge into one undo step.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Group {
    Typing,
    Deleting,
    /// Everything typed in one Insert mode session.
    Insert,
    /// The replacements of one confirmed `:s///c`.
    Substitute,
    /// The edits of one language server change (format, rename, code action).
    Lsp,
    /// Lines or a function moved with keys, one press after the other.
    Move,
}

#[derive(Debug)]
struct Edit {
    at: usize,
    removed: String,
    inserted: String,
}

#[derive(Debug)]
struct Node {
    parent: usize,
    /// Child that redo goes to: the most recently created or undone one.
    redo: Option<usize>,
    edits: Vec<Edit>,
    before: Sel,
    after: Sel,
    open: Option<Group>,
}

/// One change to the text: `n` chars at `at` replaced by `len`; lines `first..=last` (of the old text)
/// replaced by `added + 1` lines, `at_start` when the replaced text ends at the start of line `last`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Splice {
    pub at: usize,
    pub n: usize,
    pub len: usize,
    pub first: usize,
    pub last: usize,
    pub added: usize,
    pub at_start: bool,
    /// The replaced text starts at the start of line `first`.
    pub from_start: bool,
}

impl Splice {
    /// Where char `p` goes: after the edit it moves with the text, inside it to its start.
    pub fn char(&self, p: usize) -> usize {
        if p >= self.at + self.n { p + self.len - self.n } else { p.min(self.at) }
    }

    /// Where a mark on line `l` (as on its first char) goes.
    pub fn line(&self, l: usize) -> usize {
        if self.added == self.last - self.first {
            l // as many lines as before: each is its own
        } else if l > self.last || (l == self.last && self.at_start) {
            l + self.added - (self.last - self.first)
        } else {
            l.min(self.first)
        }
    }

    /// Where line `l` itself goes: nowhere when it was deleted, or joined to the one before.
    pub fn line_kept(&self, l: usize) -> Option<usize> {
        let whole = self.at_start && self.from_start;
        let fewer = self.added < self.last - self.first;
        if !fewer || l < self.first || l > self.last || (l == self.last && whole) {
            return Some(self.line(l));
        }
        (l - self.first < self.added + !whole as usize).then_some(l)
    }
}

pub struct Buffer {
    pub rope: Rope,
    pub path: Option<PathBuf>,
    /// Cursor to restore when a view switches back to this buffer.
    pub last_sel: Sel,
    /// Bumped by every change to the text, undo and redo included.
    pub version: u64,
    /// Every line break in the file was "\r\n": edited as "\n", written back as "\r\n".
    pub crlf: bool,
    /// The tree-sitter tree, for files in a known language.
    pub syntax: Option<crate::syntax::Syntax>,
    /// Closed folds as (first, last) lines, by first line then outermost first (fold.rs).
    pub folds: Vec<(usize, usize)>,
    /// Link to the language server, for files it handles.
    pub lsp: Option<crate::lsp::Doc>,
    /// The server's diagnostics, by start.
    pub diagnostics: Vec<crate::lsp::Diagnostic>,
    /// Multiple cursors besides the view's own (mc.rs); edits move them with the text.
    /// shortcut: kept per buffer, so every view of the buffer shows them; move them to the view if splits of one file with cursors show up.
    pub cursors: Vec<Cursor>,
    /// Marks by letter (jump.rs), and `'` the place before the last jump, `.` `[` `]` the last change's.
    pub(crate) marks: std::collections::HashMap<char, crate::jump::Place>,
    /// The last Visual selection: what `gv` selects and `:'<,'>` means, and whether it went to the lines' ends (`$`).
    pub(crate) visual: Option<(Sel, crate::modal::Mode, bool)>,
    /// The placeholders of an accepted completion, while they are filled in (snippet.rs).
    pub snippet: Option<crate::snippet::Snippet>,
    /// Edits not yet applied to the other views of this buffer and its breakpoints (`Editor::move_marks`).
    pub(crate) edits: Vec<Splice>,
    /// An image buffer's picture (picture.rs); its text stays empty and it is never saved.
    pub picture: Option<Box<crate::picture::Picture>>,
    /// A terminal buffer's shell (terminal.rs); its text stays empty and it is never saved.
    pub term: Option<Box<crate::terminal::Terminal>>,
    /// A Markdown preview buffer's rendering (markdown.rs); its text is the page's, only to select, and never saved.
    pub md: Option<Box<crate::markdown::Preview>>,
    /// A build buffer's project and steps (build.rs); its text stays empty and it is never saved.
    pub build: Option<Box<crate::build::Build>>,
    pub git: Option<Box<crate::git::Git>>,
    /// A debug pane (debug.rs): the session's side pane or console; its text stays empty.
    pub debug: Option<Box<crate::debug::Pane>>,
    /// The start page (dashboard.rs); its text stays empty and it is never saved.
    pub dashboard: Option<Box<crate::dashboard::Dashboard>>,
    /// A man page (man.rs), layer `man`: a preview, or a text buffer without `mandoc`.
    pub man: Option<Box<crate::man::Page>>,
    /// The name a script gave it, and its key layer; until it is saved to a file it is scratch.
    pub label: Option<String>,
    /// A file's git: gutter marks, state, blame (`Editor::git_file_refresh`).
    pub vcs: Option<Box<crate::vcs::FileGit>>,
    /// Cells a row holds when lines wrap (set by the renderer from the view's width); 0: no wrap.
    pub wrap: std::cell::Cell<usize>,
    pub(crate) wraps: std::cell::RefCell<crate::wrap::Cache>,
    /// A commit message buffer's commit (git.rs): an ordinary text buffer otherwise.
    pub commit: Option<crate::git::Message>,
    /// Names being edited for the file manager (names.rs): an ordinary text buffer otherwise.
    pub names: Option<crate::names::Names>,
    /// The file's modification time when it was read or saved (`check_disk`).
    pub disk: Option<std::time::SystemTime>,
    /// Each `prowl --wait` this file is open for: it goes on when the buffer, and this, is dropped.
    pub(crate) waiting: Vec<std::os::unix::net::UnixStream>,
    nodes: Vec<Node>,
    current: usize,
    saved: usize,
}

fn mtime(p: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(p).and_then(|m| m.modified()).ok()
}

impl Buffer {
    pub fn new(text: &str, path: Option<PathBuf>) -> Self {
        let root = Node { parent: 0, redo: None, edits: Vec::new(), before: Sel::default(), after: Sel::default(), open: None };
        Self { rope: Rope::from_str(text), path, last_sel: Sel::default(), version: 0, crlf: false, syntax: None, folds: Vec::new(), lsp: None, diagnostics: Vec::new(), cursors: Vec::new(), marks: Default::default(), visual: None, snippet: None, edits: Vec::new(), picture: None, term: None, md: None, build: None, git: None, debug: None, dashboard: None, man: None, label: None, vcs: None, wrap: Default::default(), wraps: Default::default(), commit: None, names: None, disk: None, waiting: Vec::new(), nodes: vec![root], current: 0, saved: 0 }
    }

    /// A preview's buffer: the page's text, to select and copy (`Preview::plain`).
    pub(crate) fn preview(mut p: Box<crate::markdown::Preview>) -> Self {
        let text = p.plain();
        Self { md: Some(p), ..Self::new(&text, None) }
    }

    /// Opens a file; a missing file gives an empty buffer that saving will create.
    pub fn open(path: &Path) -> io::Result<Self> {
        if crate::picture::is_image(path) {
            let picture = crate::picture::Picture::open(path).map_err(io::Error::other)?;
            return Ok(Self { picture: Some(Box::new(picture)), ..Self::new("", Some(path.to_path_buf())) });
        }
        match fs::read(path) {
            Ok(bytes) => {
                let text = String::from_utf8(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not UTF-8, refusing to open"))?;
                // Mixed line endings stay as they are, so saving never rewrites them.
                let crlf = text.contains("\r\n") && text.matches('\n').count() == text.matches("\r\n").count();
                let mut b = Self::new(&if crlf { text.replace("\r\n", "\n") } else { text }, Some(path.to_path_buf()));
                b.crlf = crlf;
                b.disk = mtime(path);
                Ok(b)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::new("", Some(path.to_path_buf()))),
            Err(e) => Err(e),
        }
    }

    /// Writes to a temp file next to the target and renames it over, so a failed save never truncates the file.
    pub fn save(&mut self) -> io::Result<()> {
        if self.special() {
            return Err(io::Error::other("an image, terminal or preview is not saved")); // its text is empty: it would wipe the file
        }
        let path = self.path.clone().ok_or_else(|| io::Error::other("buffer has no file"))?;
        let target = fs::canonicalize(&path).unwrap_or(path); // write through symlinks, not over them
        let name = target.file_name().ok_or_else(|| io::Error::other("bad path"))?.to_string_lossy();
        let tmp = target.with_file_name(format!(".{name}.prowl-tmp"));
        let mut file = fs::File::create(&tmp)?;
        let res = (|| {
            let mut w = io::BufWriter::new(&mut file);
            if self.crlf {
                for chunk in self.rope.chunks() {
                    w.write_all(chunk.replace('\n', "\r\n").as_bytes())?;
                }
            } else {
                self.rope.write_to(&mut w)?;
            }
            w.flush()?;
            drop(w);
            file.sync_all()?;
            if let Ok(meta) = fs::metadata(&target) {
                fs::set_permissions(&tmp, meta.permissions())?;
            }
            fs::rename(&tmp, &target)
        })();
        if res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        res?;
        self.saved = self.current;
        self.disk = mtime(&target);
        self.seal();
        Ok(())
    }

    /// When the file changed on disk since it was read or saved: reloads it as one undo step,
    /// unless this buffer has unsaved changes. `Some(reloaded)` when it changed.
    pub fn check_disk(&mut self) -> Option<bool> {
        if self.special() {
            return None;
        }
        let path = self.path.clone()?;
        let m = mtime(&path)?;
        if self.disk == Some(m) {
            return None;
        }
        self.disk = Some(m);
        if self.dirty() {
            return Some(false);
        }
        let text = fs::read_to_string(&path).ok()?;
        let text = if self.crlf { text.replace("\r\n", "\n") } else { text };
        if self.rope == text.as_str() {
            return None;
        }
        let n = self.rope.len_chars();
        self.edit(0..n, &text, Sel::default(), Sel::default(), None);
        self.saved = self.current;
        Some(true)
    }

    /// Its text is not the one it was opened or saved with.
    pub(crate) fn changed(&self) -> bool {
        self.current != self.saved
    }

    pub fn dirty(&self) -> bool {
        self.current != self.saved && (self.label.is_none() || self.path.is_some())
    }

    /// An image, terminal, preview, build, git or debug buffer, or the start page: no text of its own, no modes, never saved.
    pub fn special(&self) -> bool {
        self.picture.is_some() || self.term.is_some() || self.md.is_some() || self.build.is_some() || self.git.is_some() || self.debug.is_some() || self.dashboard.is_some()
    }

    /// Its tab's icon (Nerd Font glyph) and `icon.*` color: by what the buffer is, a file by its name.
    pub fn icon(&self) -> (&'static str, &'static str) {
        if self.term.as_ref().is_some_and(|t| t.compile) {
            ("\u{f0ad}", "build")
        } else if self.git.is_some() {
            ("\u{e702}", "git")
        } else if self.debug.is_some() {
            ("\u{f188}", "debug")
        } else if self.build.is_some() {
            ("\u{e779}", "build")
        } else if self.dashboard.is_some() {
            ("\u{f015}", "start")
        } else if self.man.is_some() || self.md.as_ref().is_some_and(|p| p.doc.is_some() || p.help) {
            ("\u{f02d}", "markdown")
        } else if self.md.is_some() {
            ("\u{f48a}", "markdown")
        } else {
            crate::fm::icon(&self.name(), false) // a terminal by its program's name
        }
    }

    pub fn name(&self) -> String {
        if let Some(t) = &self.term {
            // the shell's title is in the status line
            return if t.compile { "compile" } else { t.agent.as_ref().map_or("terminal", |a| a.0) }.into();
        }
        if self.dashboard.is_some() {
            return "Start".into();
        }
        if let Some(n) = &self.names {
            return if n.old.is_empty() { "new files" } else { "rename files" }.into();
        }
        if let Some(p) = &self.md {
            return p.title.clone();
        }
        if let Some(p) = &self.man {
            return p.name.clone();
        }
        if let Some(b) = &self.build {
            return format!("build: {}", b.root.file_name().unwrap_or_default().to_string_lossy());
        }
        if let Some(d) = &self.debug {
            return if d.console { "debug console" } else { "debug" }.into();
        }
        if let Some(g) = &self.git {
            return format!("git: {}", g.root.file_name().unwrap_or_default().to_string_lossy());
        }
        self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).or_else(|| self.label.clone()).unwrap_or("[scratch]".into())
    }

    /// Replaces `range` (chars) with `text`, recording it for undo.
    pub fn edit(&mut self, range: std::ops::Range<usize>, text: &str, before: Sel, after: Sel, group: Option<Group>) {
        self.version += 1;
        let removed: String = self.rope.slice(range.clone()).into();
        self.splice(range.start, range.len(), text);
        let edit = Edit { at: range.start, removed, inserted: text.into() };
        let cur = &mut self.nodes[self.current];
        if group.is_some() && cur.open == group && self.current != 0 && cur.redo.is_none() && self.current != self.saved {
            cur.edits.push(edit);
            cur.after = after;
            return;
        }
        let id = self.nodes.len();
        self.nodes[self.current].redo = Some(id);
        self.nodes.push(Node { parent: self.current, redo: None, edits: vec![edit], before, after, open: group });
        self.current = id;
    }

    /// Replaces `n` chars at `at`, keeping the syntax tree in step.
    fn splice(&mut self, at: usize, n: usize, text: &str) {
        let (first, last) = (self.rope.char_to_line(at), self.rope.char_to_line(at + n));
        let at_start = self.rope.line_to_char(last) == at + n;
        let from_start = self.rope.line_to_char(first) == at;
        let moved = Splice { at, n, len: text.chars().count(), first, last, added: text.matches('\n').count(), at_start, from_start };
        self.edits.push(moved);
        if self.snippet.as_mut().is_some_and(|s| !s.splice(&moved)) {
            self.snippet = None;
        }
        if let Some(s) = &mut self.syntax {
            s.edit(&self.rope, at, n, text);
        }
        if !self.folds.is_empty() {
            self.shift_folds(first, last, text.matches('\n').count() as isize);
        }
        if !self.diagnostics.is_empty() {
            // Positions after the edit move with the text, positions inside it go to its start, and
            // a diagnostic whose text is all deleted goes.
            let delta = text.chars().count() as isize - n as isize;
            let shift = |p: usize| if p >= at + n { (p as isize + delta) as usize } else { p.min(at) };
            self.diagnostics.retain_mut(|d| {
                let gone = n > 0 && at <= d.start && d.end <= at + n;
                (d.start, d.end) = (shift(d.start), shift(d.end));
                !gone
            });
        }
        if !self.cursors.is_empty() {
            let delta = text.chars().count() as isize - n as isize;
            let shift = |p: usize| if p >= at + n { (p as isize + delta) as usize } else { p.min(at) };
            for Cursor { sel: c, .. } in &mut self.cursors {
                (c.anchor, c.head) = (shift(c.anchor), shift(c.head));
            }
        }
        // Text put over as many lines as it has (`>`, `gU`, comments) keeps places on their line and column.
        let place = |rope: &Rope, p: usize| match n > 0 && moved.added == last - first && (at..at + n).contains(&p) {
            true => Err(crate::motion::line_col(rope, p)),
            false => Ok(moved.char(p)),
        };
        let visual = self.visual.map(|v| (place(&self.rope, v.0.anchor), place(&self.rope, v.0.head)));
        self.rope.remove(at..at + n);
        self.rope.insert(at, text);
        let there = |p: Result<usize, (usize, usize)>| match p {
            Ok(p) => p,
            Err((l, c)) => self.rope.line_to_char(l) + c.min(crate::motion::line_len(&self.rope, l)),
        };
        if let (Some(v), Some((a, h))) = (&mut self.visual, visual) {
            v.0 = Sel { anchor: there(a), head: there(h) };
        }
    }

    /// The undo step the buffer is at, for `join_since`.
    pub fn step(&self) -> usize {
        self.current
    }

    /// Makes the steps made since `step` one undo step (a command run at every cursor).
    pub fn join_since(&mut self, step: usize) {
        let mut chain = vec![self.current];
        while let Some(&id) = chain.last().filter(|&&id| id != step && id != 0) {
            chain.push(self.nodes[id].parent);
        }
        // Not a descendant of `step` (undone past it): leave the history alone.
        if chain.pop() != Some(step) || chain.len() < 2 {
            return;
        }
        let first = chain.pop().unwrap();
        for id in chain.into_iter().rev() {
            let edits = std::mem::take(&mut self.nodes[id].edits);
            self.nodes[first].edits.extend(edits);
            if self.saved == id {
                self.saved = first;
            }
        }
        let (after, open) = (self.nodes[self.current].after, self.nodes[self.current].open);
        let node = &mut self.nodes[first];
        (node.after, node.open, node.redo) = (after, open, None);
        self.current = first;
    }

    /// Ends the current undo group, so the next edit starts a new step.
    pub fn seal(&mut self) {
        self.nodes[self.current].open = None;
    }

    pub fn undo(&mut self) -> Option<Sel> {
        if self.current == 0 {
            return None;
        }
        self.version += 1;
        let id = self.current;
        let edits = std::mem::take(&mut self.nodes[id].edits);
        for e in edits.iter().rev() {
            self.splice(e.at, e.inserted.chars().count(), &e.removed);
        }
        let node = &mut self.nodes[id];
        node.edits = edits;
        let (parent, before) = (node.parent, node.before);
        self.nodes[id].open = None;
        self.nodes[parent].redo = Some(id);
        self.current = parent;
        Some(before)
    }

    pub fn redo(&mut self) -> Option<Sel> {
        let id = self.nodes[self.current].redo?;
        self.version += 1;
        let edits = std::mem::take(&mut self.nodes[id].edits);
        for e in &edits {
            self.splice(e.at, e.removed.chars().count(), &e.inserted);
        }
        self.nodes[id].edits = edits;
        self.current = id;
        Some(self.nodes[id].after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(b: &mut Buffer, at: usize, s: &str) {
        b.edit(at..at, s, Sel::at(at), Sel::at(at + 1), Some(Group::Typing));
    }

    #[test]
    fn typing_groups_and_undo_redo_roundtrip() {
        let mut b = Buffer::new("x", None);
        typed(&mut b, 1, "a");
        typed(&mut b, 2, "b");
        b.seal();
        typed(&mut b, 3, "c");
        assert_eq!(b.rope.to_string(), "xabc");
        assert_eq!(b.undo(), Some(Sel::at(3)));
        assert_eq!(b.rope.to_string(), "xab");
        assert_eq!(b.undo(), Some(Sel::at(1)));
        assert_eq!(b.rope.to_string(), "x");
        assert!(!b.dirty());
        assert_eq!(b.undo(), None);
        b.redo();
        b.redo();
        assert_eq!(b.rope.to_string(), "xabc");
        assert_eq!(b.redo(), None);
    }

    #[test]
    fn undo_tree_keeps_branches_and_replacements() {
        let mut b = Buffer::new("hello", None);
        b.edit(0..5, "bye", Sel { anchor: 0, head: 5 }, Sel::at(3), None);
        b.undo();
        typed(&mut b, 5, "!");
        assert_eq!(b.rope.to_string(), "hello!");
        b.undo();
        assert_eq!(b.rope.to_string(), "hello");
        b.redo(); // most recent branch
        assert_eq!(b.rope.to_string(), "hello!");
        assert_eq!(b.nodes.len(), 3, "old branch kept in the tree");
    }

    #[test]
    fn joined_steps_undo_together_and_cursors_shift() {
        let mut b = Buffer::new("ab", None);
        b.cursors.push(Cursor::at(2));
        let step = b.step();
        b.edit(0..0, "x", Sel::at(0), Sel::at(1), None);
        b.edit(2..2, "y", Sel::at(2), Sel::at(3), None);
        assert_eq!(b.cursors, [Cursor::at(4)], "both inserts were before it");
        b.join_since(step);
        assert_eq!(b.undo(), Some(Sel::at(0)));
        assert_eq!(b.rope.to_string(), "ab", "one step");
        assert_eq!(b.redo(), Some(Sel::at(3)));
        assert_eq!(b.rope.to_string(), "xayb");
    }

    #[test]
    fn reloads_files_changed_on_disk_unless_edited_here() {
        let f = std::env::temp_dir().join(format!("prowl-disk-{}.txt", std::process::id()));
        std::fs::write(&f, "one\n").unwrap();
        let mut b = Buffer::open(&f).unwrap();
        assert_eq!(b.check_disk(), None);
        let later = |b: &Buffer| std::fs::File::options().write(true).open(&f).unwrap().set_modified(b.disk.unwrap() + std::time::Duration::from_secs(1)).unwrap();
        std::fs::write(&f, "two\n").unwrap();
        later(&b);
        assert_eq!((b.check_disk(), b.rope.to_string(), b.dirty()), (Some(true), "two\n".into(), false));
        b.undo();
        assert_eq!((b.rope.to_string(), b.dirty()), ("one\n".into(), true)); // the reload is one undo step
        std::fs::write(&f, "three\n").unwrap();
        later(&b);
        assert_eq!((b.check_disk(), b.rope.to_string()), (Some(false), "one\n".into()));
        std::fs::remove_file(&f).unwrap();
    }

    #[test]
    fn edits_shift_diagnostics() {
        let mut b = Buffer::new("let x = 1;\nlet y = 2;\n", None);
        let d = |start, end| crate::lsp::Diagnostic { start, end, severity: 1, message: String::new(), raw: Default::default() };
        b.diagnostics = vec![d(4, 6), d(15, 16)];
        typed(&mut b, 0, "\n");
        assert_eq!(b.diagnostics, [d(5, 7), d(16, 17)], "after the edit: moved");
        b.edit(6..8, "", Sel::at(6), Sel::at(6), None);
        assert_eq!(b.diagnostics, [d(5, 6), d(14, 15)], "partly deleted: cut at the deletion");
        b.edit(14..15, "", Sel::at(14), Sel::at(14), None);
        assert_eq!(b.diagnostics, [d(5, 6)], "all deleted: gone");
    }

    #[test]
    fn save_is_atomic_and_clears_dirty() {
        let dir = std::env::temp_dir().join(format!("prowl-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        let mut b = Buffer::open(&path).unwrap();
        typed(&mut b, 0, "hi\n");
        assert!(b.dirty());
        b.save().unwrap();
        assert!(!b.dirty());
        assert_eq!(fs::read_to_string(&path).unwrap(), "hi\n");
        typed(&mut b, 3, "x");
        assert!(b.dirty(), "edit after save starts a new step");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no temp file left");
        fs::write(&path, "a\r\nb\r\n").unwrap();
        let mut b = Buffer::open(&path).unwrap();
        assert_eq!(b.rope.to_string(), "a\nb\n", "CRLF file edits as LF");
        typed(&mut b, 2, "x\n");
        b.save().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "a\r\nx\r\nb\r\n", "and saves as CRLF");
        fs::write(&path, "a\r\nb\n").unwrap();
        assert!(!Buffer::open(&path).unwrap().crlf, "mixed endings stay raw");
        fs::write(&path, [0xff, 0xfe]).unwrap();
        assert!(Buffer::open(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
