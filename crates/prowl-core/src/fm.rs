//! The file manager buffer type (spec 3.2, M5; decision 0007): yazi-style columns, the parent
//! directory, the current one and a preview of the selected entry. Ordinary keys (`files` layer),
//! no modes. Enter or `l` on a file opens it.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use crate::{editor::Editor, syntax::Highlighted};

/// The Nerd Font glyph for an entry and the `icon.<name>` theme token that colours it (a theme
/// without that token draws it in the text color).
pub fn icon(name: &str, dir: bool) -> (&'static str, &'static str) {
    if dir {
        return ("\u{f07b}", "dir");
    }
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map_or("", |(_, e)| e);
    match (lower.as_str(), ext) {
        // shortcut: a terminal buffer is known by its name, so a file named `terminal` gets its icon too; pass the buffer kind if that matters.
        ("terminal", "") => ("\u{f489}", "terminal"),
        ("claude" | "codex", "") => ("\u{f06a9}", "terminal"),
        ("makefile" | "cmakelists.txt" | "meson.build" | "justfile", _) => ("\u{e779}", "build"),
        ("cargo.lock" | "flake.lock", _) | (_, "lock") => ("\u{f023}", "lock"),
        (".gitignore" | ".gitmodules" | ".gitattributes", _) => ("\u{e702}", "git"),
        ("license" | "license.md" | "copying", _) => ("\u{f0219}", "text"),
        (_, "rs") => ("\u{e7a8}", "rust"),
        (_, "c") => ("\u{e61e}", "c"),
        (_, "h") => ("\u{f0fd}", "c"),
        (_, "cpp" | "cc" | "cxx" | "c++") => ("\u{e61d}", "cpp"),
        (_, "hpp" | "hh" | "hxx" | "h++") => ("\u{f0fd}", "cpp"),
        (_, "py") => ("\u{e606}", "python"),
        (_, "lua") => ("\u{e620}", "lua"),
        (_, "js" | "mjs" | "cjs") => ("\u{e74e}", "javascript"),
        (_, "ts" | "tsx") => ("\u{e628}", "typescript"),
        (_, "json") => ("\u{e60b}", "json"),
        (_, "toml" | "yaml" | "yml" | "ini" | "conf" | "cfg") => ("\u{e615}", "config"),
        (_, "md" | "markdown") => ("\u{f48a}", "markdown"),
        (_, "sh" | "bash" | "zsh" | "fish") => ("\u{e795}", "shell"),
        (_, "nix") => ("\u{f313}", "nix"),
        (_, "qml") => ("\u{f375}", "qml"),
        (_, "go") => ("\u{e626}", "go"),
        (_, "html" | "htm") => ("\u{e736}", "html"),
        (_, "css" | "scss") => ("\u{e749}", "css"),
        (_, "scm") => ("\u{e6b1}", "scheme"),
        (_, "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico") => ("\u{f1c5}", "image"),
        (_, "pdf") => ("\u{f1c1}", "pdf"),
        (_, "zip" | "tar" | "gz" | "xz" | "zst" | "7z" | "bz2") => ("\u{f410}", "archive"),
        (_, "txt" | "log") => ("\u{f0219}", "text"),
        (_, "so" | "o" | "a" | "dll" | "exe") => ("\u{eae8}", "binary"),
        _ => ("\u{f15b}", "file"),
    }
}

/// Lines of a file read for its preview.
const PREVIEW_LINES: usize = 200;
/// Bytes looked at to tell a binary file (it has a NUL) from text.
const SNIFF: usize = 8192;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    /// Its git state (the current and parent columns; clean elsewhere).
    pub git: crate::vcs::State,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Preview {
    Dir(Vec<Entry>),
    Text(Vec<String>),
    /// Binary, unreadable or empty: a one-line note.
    Note(String),
    /// A picture, filled in by a thread decoding it (then the UI is woken), or why it could not be.
    Image(Arc<OnceLock<Result<image::RgbaImage, String>>>),
}

/// Longest side of an image preview, in pixels.
const THUMBNAIL: u32 = 1024;

type Wake = Option<Arc<dyn Fn() + Send + Sync>>;

#[derive(Clone)]
pub struct FileManager {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub selected: usize,
    /// The parent directory's entries and which one is `dir` (none at `/`).
    pub parent: Vec<Entry>,
    pub parent_sel: Option<usize>,
    pub preview: Preview,
    /// The text preview's syntax colors, filled by the editor (it knows the languages); `stale`
    /// until it looked.
    pub preview_hl: Option<Highlighted>,
    pub hl_stale: bool,
    /// Key hints for the bottom row, from the keymap (filled by the editor).
    pub hints: Vec<crate::keymap::Hint>,
    pub hidden: bool,
    /// Entries marked with Space (any directory): what `y`, `x` and `d` act on.
    pub marked: Vec<PathBuf>,
    /// `/`: only entries whose name contains this (case ignored unless it has a capital), and
    /// whether it is being typed. Leaving the directory clears it.
    pub filter: String,
    pub typing: bool,
    /// The entry last selected in each directory left, to come back to it.
    remembered: HashMap<PathBuf, String>,
    /// Wakes the UI when an image preview is decoded.
    wake: Wake,
}

/// Where `filter` is in `name` (byte range): smart case, like the pickers. Empty matches all.
pub fn filter_match(name: &str, filter: &str) -> Option<std::ops::Range<usize>> {
    if filter.chars().any(char::is_uppercase) {
        return name.find(filter).map(|i| i..i + filter.len());
    }
    // Lowercasing can change byte lengths (non-ASCII): search char by char in the original.
    let lower = filter.to_lowercase();
    name.char_indices().find_map(|(i, _)| {
        let rest = &name[i..];
        let mut end = 0;
        let mut want = lower.chars();
        for (j, c) in rest.char_indices() {
            let mut lc = c.to_lowercase();
            if !lc.all(|l| want.next() == Some(l)) {
                return None;
            }
            end = j + c.len_utf8();
            if want.clone().next().is_none() {
                return Some(i..i + end);
            }
        }
        (lower.is_empty()).then_some(i..i + end)
    }).or(lower.is_empty().then_some(0..0))
}

/// A context menu (right click): items as (label, command, keys shown), the selected one, and
/// where it opens (physical pixels).
#[derive(Clone)]
pub struct Menu {
    pub items: Vec<(&'static str, &'static str, String)>,
    pub selected: usize,
    pub at: [f32; 2],
}

/// Directories first, then by name ignoring case; dotfiles only with `hidden`.
fn list(dir: &Path, hidden: bool) -> std::io::Result<Vec<Entry>> {
    let mut v: Vec<Entry> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| Entry { name: e.file_name().to_string_lossy().into_owned(), dir: e.path().is_dir(), git: Default::default() })
        .filter(|e| hidden || !e.name.starts_with('.'))
        .collect();
    v.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(v)
}

fn preview(path: &Path, dir: bool, hidden: bool, wake: &Wake) -> Preview {
    if !dir && crate::picture::is_image(path) {
        // shortcut: a thread per selected picture, also for ones scrolled past; cancel stale ones if fast scrolling through photos loads the CPU.
        let cell = Arc::new(OnceLock::new());
        let (out, path, wake) = (cell.clone(), path.to_path_buf(), wake.clone());
        std::thread::spawn(move || {
            let _ = out.set(crate::picture::thumbnail(&path, THUMBNAIL));
            if let Some(w) = wake {
                w();
            }
        });
        return Preview::Image(cell);
    }
    if dir {
        return match list(path, hidden) {
            Ok(v) if v.is_empty() => Preview::Note("empty".into()),
            Ok(v) => Preview::Dir(v),
            Err(e) => Preview::Note(e.to_string()),
        };
    }
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => return Preview::Note(e.to_string()),
    };
    let mut head = Vec::with_capacity(SNIFF);
    if let Err(e) = (&mut f).take(SNIFF as u64).read_to_end(&mut head) {
        return Preview::Note(e.to_string());
    }
    if head.contains(&0) {
        let size = f.metadata().map(|m| m.len()).unwrap_or(0);
        return Preview::Note(format!("binary, {size} bytes"));
    }
    let lines: Vec<String> = BufReader::new(std::io::Cursor::new(head).chain(f))
        .split(b'\n')
        .map_while(Result::ok)
        .take(PREVIEW_LINES)
        .map(|l| String::from_utf8_lossy(&l).trim_end_matches('\r').to_string())
        .collect();
    if lines.is_empty() { Preview::Note("empty".into()) } else { Preview::Text(lines) }
}

impl FileManager {
    /// Opens at `dir` with the entry named `select` selected (when there is one).
    pub fn new(dir: PathBuf, select: Option<&str>, wake: Wake) -> std::io::Result<Self> {
        let mut fm = Self { wake, dir, entries: Vec::new(), selected: 0, parent: Vec::new(), parent_sel: None, preview: Preview::Note(String::new()), preview_hl: None, hl_stale: false, hints: Vec::new(), hidden: false, marked: Vec::new(), filter: String::new(), typing: false, remembered: HashMap::new() };
        fm.load(select)?;
        Ok(fm)
    }

    fn load(&mut self, select: Option<&str>) -> std::io::Result<()> {
        self.entries = list(&self.dir, self.hidden)?;
        let f = &self.filter;
        self.entries.retain(|e| filter_match(&e.name, f).is_some());
        let name = select.map(String::from).or_else(|| self.remembered.get(&self.dir).cloned());
        self.selected = name.and_then(|n| self.entries.iter().position(|e| e.name == n)).unwrap_or(0);
        let own = self.dir.file_name().map(|n| n.to_string_lossy().into_owned());
        self.parent = self.dir.parent().and_then(|p| list(p, self.hidden).ok()).unwrap_or_default();
        self.parent_sel = own.and_then(|n| self.parent.iter().position(|e| e.name == n));
        if let Some((prefix, list)) = crate::vcs::dir_states(&self.dir) {
            for e in &mut self.entries {
                e.git = crate::vcs::state_of(&list, &format!("{prefix}{}", e.name), e.dir);
            }
            // The parent column, when the parent is in the repository too.
            if let Some(up) = prefix.strip_suffix('/') {
                let up = up.rsplit_once('/').map_or(String::new(), |(p, _)| format!("{p}/"));
                for e in &mut self.parent {
                    e.git = crate::vcs::state_of(&list, &format!("{up}{}", e.name), e.dir);
                }
            }
        }
        self.update_preview();
        Ok(())
    }

    fn update_preview(&mut self) {
        (self.preview_hl, self.hl_stale) = (None, true);
        self.preview = match self.entries.get(self.selected) {
            // shortcut: read on the UI thread at each move; move to a thread if huge directories or slow disks make keys wait.
            Some(e) => preview(&self.dir.join(&e.name), e.dir, self.hidden, &self.wake),
            None => Preview::Note("empty".into()),
        };
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        self.entries.get(self.selected).map(|e| self.dir.join(&e.name))
    }

    fn step(&mut self, by: isize) {
        let n = self.entries.len();
        if n == 0 {
            return;
        }
        self.selected = (self.selected as isize + by).clamp(0, n as isize - 1) as usize;
        self.update_preview();
    }

    fn go(&mut self, dir: PathBuf, select: Option<&str>) -> std::io::Result<()> {
        if let Some(e) = self.entries.get(self.selected) {
            self.remembered.insert(self.dir.clone(), e.name.clone());
        }
        let old = std::mem::replace(&mut self.dir, dir);
        let filter = std::mem::take(&mut self.filter);
        self.typing = false;
        self.load(select).inspect_err(|_| {
            self.dir = old;
            self.filter = filter;
        })
    }
}

impl Editor {
    /// `SPC .`: at the focused file's directory with the file selected; `SPC c w`: the working directory.
    fn open_file_manager(&mut self, here: bool) {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let file = self.buf().path.as_deref().filter(|_| here).map(crate::lsp::abs);
        let (dir, name) = match &file {
            Some(f) => (f.parent().map_or(cwd, Path::to_path_buf), f.file_name().map(|n| n.to_string_lossy().into_owned())),
            None => (cwd, None),
        };
        match FileManager::new(dir, name.as_deref(), self.lsp.wake.clone()) {
            Ok(fm) => self.files = Some(fm),
            Err(e) => self.message = e.to_string(),
        }
    }

    fn files_step(&mut self, by: isize) {
        if let Some(fm) = &mut self.files {
            fm.step(by);
        }
    }

    /// `h`: up to the parent, with the directory left selected.
    fn files_parent(&mut self) {
        let Some(fm) = &mut self.files else { return };
        let Some(parent) = fm.dir.parent().map(Path::to_path_buf) else { return };
        let own = fm.dir.file_name().map(|n| n.to_string_lossy().into_owned());
        if let Err(e) = fm.go(parent, own.as_deref()) {
            self.message = e.to_string();
        }
    }

    /// `l` or Enter: into a directory, or open a file and close the manager.
    fn files_enter(&mut self) {
        let Some(fm) = &mut self.files else { return };
        let Some(path) = fm.selected_path() else { return };
        if fm.entries[fm.selected].dir {
            if let Err(e) = fm.go(path, None) {
                self.message = e.to_string();
            }
            return;
        }
        self.open_path(&path.to_string_lossy()); // closes the manager, search or marks or not
    }

    fn files_toggle_hidden(&mut self) {
        let Some(fm) = &mut self.files else { return };
        fm.hidden = !fm.hidden;
        let name = fm.entries.get(fm.selected).map(|e| e.name.clone());
        if let Err(e) = fm.load(name.as_deref()) {
            self.message = e.to_string();
        }
    }

    /// Closes it, keeping a copy for the UI to fade out; with entries marked or a search on, it
    /// clears those first.
    fn files_close(&mut self) {
        if let Some(fm) = self.files.as_mut().filter(|fm| !fm.marked.is_empty()) {
            return fm.marked.clear();
        }
        if self.files.as_ref().is_some_and(|fm| !fm.filter.is_empty()) {
            return self.files_search_cancel();
        }
        self.files_closing = self.files.take();
    }

    /// Reloads the listing with `select` selected (after a file operation), reporting `msg`.
    fn files_reload(&mut self, select: Option<&str>, msg: String) {
        let Some(fm) = &mut self.files else { return };
        self.message = match fm.load(select) {
            Ok(()) => msg,
            Err(e) => e.to_string(),
        };
    }

    /// `a`: asks for a name; one ending in `/` makes a directory.
    fn files_new_prompt(&mut self) {
        if self.files.is_some() {
            self.palette = Some(crate::palette::Palette::new(crate::palette::Kind::FileNew, Vec::new(), String::new()));
        }
    }

    pub(crate) fn files_create(&mut self, name: &str) {
        let Some(fm) = &self.files else { return };
        let (name, dir) = (name.trim_end_matches('/'), name.ends_with('/'));
        if name.is_empty() {
            return;
        }
        let path = fm.dir.join(name);
        let made = if dir {
            std::fs::create_dir_all(&path)
        } else {
            path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::File::create_new(&path).map(drop))
        };
        // A nested name (`a/b.rs`) selects its first part, which is what this directory lists.
        let first = Path::new(name).components().next().map(|c| c.as_os_str().to_string_lossy().into_owned());
        match made {
            Ok(()) => self.files_reload(first.as_deref(), format!("created {name}")),
            Err(e) => self.message = format!("{name}: {e}"),
        }
    }

    /// `r`: asks for the selected entry's new name.
    fn files_rename_prompt(&mut self) {
        let Some(name) = self.files.as_ref().and_then(|fm| fm.entries.get(fm.selected)).map(|e| e.name.clone()) else { return };
        self.palette = Some(crate::palette::Palette::new(crate::palette::Kind::FileRename, Vec::new(), name));
    }

    pub(crate) fn files_rename(&mut self, to: &str) {
        let Some(from) = self.files.as_ref().and_then(FileManager::selected_path) else { return };
        let to = from.with_file_name(to.trim_end_matches('/'));
        if to == from || to.file_name().is_none() {
            return;
        }
        if to.exists() {
            return self.message = format!("{} exists", to.display());
        }
        match std::fs::rename(&from, &to) {
            Ok(()) => {
                self.moved(&from, &to);
                let name = to.file_name().map(|n| n.to_string_lossy().into_owned());
                self.files_reload(name.as_deref(), format!("renamed to {}", name.as_deref().unwrap_or_default()));
            }
            Err(e) => self.message = format!("rename: {e}"),
        }
    }

    /// Buffers of files under `from` follow it to `to`, and their language server is told.
    fn moved(&mut self, from: &Path, to: &Path) {
        for i in 0..self.buffers.len() {
            let Some(p) = self.buffers[i].path.as_deref().map(crate::lsp::abs) else { continue };
            let Ok(rest) = p.strip_prefix(from) else { continue };
            self.lsp_closed(i);
            self.buffers[i].path = Some(if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) });
            self.buffers[i].lsp = None;
            self.attach_lsp(i);
            self.buffers[i].vcs = None; // it knows the file by its old path
            self.git_file_refresh(i);
        }
    }

    /// What an operation acts on: the marked entries, else the selected one.
    fn targets(&self) -> Vec<PathBuf> {
        match &self.files {
            Some(fm) if !fm.marked.is_empty() => fm.marked.clone(),
            Some(fm) => fm.selected_path().into_iter().collect(),
            None => Vec::new(),
        }
    }

    /// The entry to select once `paths` are gone: the next one that stays, else the one before.
    fn files_after(&self, paths: &[PathBuf]) -> Option<String> {
        let fm = self.files.as_ref()?;
        fm.entries[fm.selected..].iter().chain(fm.entries[..fm.selected].iter().rev()).find(|e| !paths.contains(&fm.dir.join(&e.name))).map(|e| e.name.clone())
    }

    /// `R`: asks where `git mv` moves the marked entries (else the selected one): a name, or a path from here.
    fn files_git_move_prompt(&mut self) {
        let name = match &self.targets()[..] {
            [] => return,
            [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            _ => String::new(), // several: only a folder takes them
        };
        self.palette = Some(crate::palette::Palette::new(crate::palette::Kind::FileGitMove, Vec::new(), name));
    }

    pub(crate) fn files_git_move(&mut self, to: &str) {
        let paths = self.targets();
        let (Some(what), Some(dir)) = (said(&paths), self.files.as_ref().map(|fm| fm.dir.clone())) else { return };
        if to.trim().is_empty() {
            return;
        }
        let to = dir.join(crate::palette::expand(to.trim()));
        if paths == [to.clone()] {
            return;
        }
        let into = to.is_dir();
        if let Err(e) = git_files(&dir, &["mv"], &[&paths[..], std::slice::from_ref(&to)].concat()) {
            return self.message = e;
        }
        // Open files get a path without `..`, so they are known by it again.
        let to = if to.components().any(|c| c == std::path::Component::ParentDir) { std::fs::canonicalize(&to).unwrap_or(to) } else { to };
        for p in &paths {
            let new = if into { to.join(p.file_name().unwrap_or_default()) } else { to.clone() };
            self.moved(p, &new);
        }
        let stays = to.parent() == Some(&dir) && !into;
        let select = if stays { to.file_name().map(|n| n.to_string_lossy().into_owned()) } else { self.files_after(&paths) };
        if let Some(fm) = &mut self.files {
            fm.marked.clear();
        }
        self.files_reload(select.as_deref(), format!("git mv: {what} to {}", crate::palette::display(&to)));
    }

    /// `X`: `git rm` of the marked entries (else the selected one), after asking once (`X` again). Git
    /// refuses what it could not give back: untracked files and changes not committed.
    fn files_git_remove(&mut self) {
        let paths = self.targets();
        let (Some(what), Some(dir)) = (said(&paths), self.files.as_ref().map(|fm| fm.dir.clone())) else { return };
        if !self.confirm("files.git_remove", format!("git rm {what}? X again to confirm")) {
            return;
        }
        if let Err(e) = git_files(&dir, &["rm", "-r", "-q"], &paths) {
            // `the following file has local modifications:`, with the advice to force it after.
            let changed = e.contains("the following file");
            return self.message = if changed { format!("git rm: {what}: changes not committed yet, left alone") } else { e };
        }
        let next = self.files_after(&paths);
        if let Some(fm) = &mut self.files {
            fm.marked.clear();
            // Git deletes folders left empty, the one shown too.
            if let Some(up) = dir.ancestors().find(|d| d.is_dir()).filter(|d| *d != dir) {
                let _ = fm.go(up.to_path_buf(), None); // an error shows in the reload below
            }
        }
        self.files_reload(next.as_deref(), format!("git rm: {what}, commit it"));
    }

    /// `d`: moves the marked entries (else the selected one) to the trash (`gio trash`), after
    /// asking once (`d` again). Never deletes for good: what gio cannot trash stays.
    fn files_trash(&mut self) {
        let paths = self.targets();
        let Some(what) = said(&paths) else { return };
        if !self.confirm("files.trash", format!("trash {what}? d again to confirm")) {
            return;
        }
        let out = std::process::Command::new("gio").arg("trash").arg("--").args(&paths).output();
        let next = self.files_after(&paths);
        if let Some(fm) = &mut self.files {
            fm.marked.retain(|p| p.exists() && !paths.contains(p));
        }
        let msg = match out {
            Ok(o) if o.status.success() => format!("trashed {what}"),
            Ok(o) => format!("trash: {}", String::from_utf8_lossy(&o.stderr).trim()),
            Err(e) => format!("trash needs gio: {e}"),
        };
        self.files_reload(next.as_deref(), msg);
    }

    /// `D`: deletes the marked entries (else the selected one) for good, directories with all
    /// they hold, after asking once (`D` again). No trash: it cannot be undone.
    fn files_delete(&mut self) {
        let paths = self.targets();
        let Some(what) = said(&paths) else { return };
        if !self.confirm("files.delete", format!("delete {what} for good (no trash)? D again to confirm")) {
            return;
        }
        let next = self.files_after(&paths);
        let failed: Vec<String> = paths.iter().filter_map(|p| remove_all(p).err().map(|e| format!("{}: {e}", p.display()))).collect();
        if let Some(fm) = &mut self.files {
            fm.marked.retain(|p| p.exists());
        }
        let msg = if failed.is_empty() { format!("deleted {what}") } else { format!("delete: {}", failed.join("; ")) };
        self.files_reload(next.as_deref(), msg);
    }

    /// `y` / `x`: remembers the marked entries (else the selected one) to copy or move with `p`.
    fn files_clip(&mut self, cut: bool) {
        let paths = self.targets();
        if paths.is_empty() {
            return;
        }
        let what = match &paths[..] {
            [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            many => format!("{} entries", many.len()),
        };
        self.message = format!("{} {what} (p to paste)", if cut { "cut" } else { "copied" });
        if let Some(fm) = &mut self.files {
            fm.marked.clear();
        }
        self.file_clip = Some((paths, cut));
    }

    /// `p`: copies or moves the remembered entries here; a taken name gets `_1`, `_2`, ...
    fn files_paste(&mut self) {
        let (Some(fm), Some((paths, cut))) = (&self.files, self.file_clip.clone()) else { return };
        let dir = fm.dir.clone();
        let (mut done, mut last, mut err) = (0, None, None);
        for from in &paths {
            match paste_one(from, &dir, cut) {
                Ok(to) => {
                    if cut {
                        self.moved(from, &to);
                    }
                    done += 1;
                    last = to.file_name().map(|n| n.to_string_lossy().into_owned());
                }
                Err(e) => err = Some(format!("{}: {e}", from.display())),
            }
        }
        if cut {
            self.file_clip = None;
        }
        let msg = err.unwrap_or_else(|| format!("{} {}", if cut { "moved" } else { "pasted" }, if done == 1 { last.clone().unwrap_or_default() } else { format!("{done} entries") }));
        self.files_reload(last.as_deref(), msg);
    }

    /// `/`: starts typing a search that narrows the listing.
    fn files_search(&mut self) {
        if let Some(fm) = &mut self.files {
            fm.typing = true;
        }
    }

    /// Typed text (while searching) or Backspace: the listing narrows or widens at once.
    pub(crate) fn files_search_edit(&mut self, text: Option<&str>) {
        let Some(fm) = &mut self.files else { return };
        match text {
            Some(t) => fm.filter.push_str(t),
            None => drop(fm.filter.pop()),
        }
        let keep = fm.entries.get(fm.selected).map(|e| e.name.clone());
        if let Err(e) = fm.load(keep.as_deref()) {
            self.message = e.to_string();
        }
    }

    /// Esc while searching (or with a search on): the full listing again, the selection kept.
    fn files_search_cancel(&mut self) {
        let Some(fm) = &mut self.files else { return };
        (fm.typing, fm.filter) = (false, String::new());
        let keep = fm.entries.get(fm.selected).map(|e| e.name.clone());
        if let Err(e) = fm.load(keep.as_deref()) {
            self.message = e.to_string();
        }
    }

    /// Selects entry `i` of the current listing (a right click on it).
    pub fn files_select(&mut self, i: usize) {
        if let Some(fm) = self.files.as_mut().filter(|fm| i < fm.entries.len()) {
            fm.selected = i;
            fm.update_preview();
        }
    }

    /// Right click in the file manager: the actions on the selection, at physical (x, y).
    pub fn files_menu(&mut self, x: f32, y: f32) {
        if self.files.is_none() {
            return;
        }
        let items = [
            ("Open", "files.enter"),
            ("New…", "files.new"),
            ("Rename…", "files.rename"),
            ("Copy", "files.copy"),
            ("Cut", "files.cut"),
            ("Paste", "files.paste"),
            ("Mark", "files.mark"),
            ("Search", "files.search"),
            ("Trash", "files.trash"),
            ("Delete for good", "files.delete"),
            ("Git mv…", "files.git_move"),
            ("Git rm", "files.git_remove"),
            ("Show hidden", "files.toggle_hidden"),
        ];
        let items = items.into_iter().map(|(l, c)| (l, c, self.keymaps.hint_for(&["files"], c).unwrap_or_default())).collect();
        self.menu = Some(Menu { items, selected: 0, at: [x, y] });
    }

    /// Enter or a click on a menu item: closes the menu and runs the item's command.
    fn menu_accept(&mut self) {
        let Some(m) = self.menu.take() else { return };
        let cmd = m.items.get(m.selected).and_then(|i| self.registry.get(i.1));
        self.menu_closing = Some(m);
        if let Some(cmd) = cmd {
            cmd(self);
        }
    }

    /// Space: marks or unmarks the selected entry and moves down.
    fn files_mark(&mut self) {
        let Some(fm) = &mut self.files else { return };
        let Some(path) = fm.selected_path() else { return };
        match fm.marked.iter().position(|p| *p == path) {
            Some(i) => drop(fm.marked.remove(i)),
            None => fm.marked.push(path),
        }
        fm.step(1);
    }

    /// A click in the file manager: in the parent column goes up, on a row of the current column
    /// selects it (on the selected one: opens it), in the preview opens the selection.
    pub fn files_click(&mut self, column: usize, row: Option<usize>) {
        let Some(fm) = &mut self.files else { return };
        match (column, row) {
            (0, _) => self.files_parent(),
            (1, Some(i)) if i == fm.selected => self.files_enter(),
            (1, Some(i)) if i < fm.entries.len() => {
                fm.selected = i;
                fm.update_preview();
            }
            (2, _) => self.files_enter(),
            _ => {}
        }
    }
}

/// What an operation on `paths` is about, for its messages: the name, or how many. None: nothing.
fn said(paths: &[PathBuf]) -> Option<String> {
    Some(match paths {
        [] => return None,
        [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        many => format!("{} entries", many.len()),
    })
}

/// `git args… -- paths` in `dir`, each path taken as it is (`*` too).
fn git_files(dir: &Path, args: &[&str], paths: &[PathBuf]) -> Result<String, String> {
    let paths: Vec<_> = paths.iter().map(|p| p.to_string_lossy()).collect();
    crate::git::git(dir, &["--literal-pathspecs"].iter().chain(args).chain(&["--"]).copied().chain(paths.iter().map(|p| &**p)).collect::<Vec<_>>())
}

/// Copies or moves `from` into `dir`, renaming to `_1`, `_2`, ... when the name is taken.
fn paste_one(from: &Path, dir: &Path, cut: bool) -> std::io::Result<PathBuf> {
    let name = from.file_name().ok_or(std::io::ErrorKind::InvalidInput)?.to_string_lossy().into_owned();
    let (stem, ext) = match name.rsplit_once('.').filter(|(s, _)| !s.is_empty()) {
        Some((s, e)) => (s.to_string(), format!(".{e}")),
        None => (name.clone(), String::new()),
    };
    let mut to = dir.join(&name);
    for n in 1.. {
        if !to.exists() {
            break;
        }
        to = dir.join(format!("{stem}_{n}{ext}"));
    }
    if to.starts_with(from) {
        return Err(std::io::Error::other("cannot paste a directory into itself"));
    }
    // A move across file systems cannot rename: copy, then remove the original.
    if cut {
        std::fs::rename(from, &to).or_else(|_| copy_all(from, &to).and_then(|_| remove_all(from)))?;
    } else {
        copy_all(from, &to)?;
    }
    Ok(to)
}

/// Copies a file, or a directory with everything in it (symlinks as links).
fn copy_all(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
    }
    if !meta.is_dir() {
        return std::fs::copy(from, to).map(drop);
    }
    std::fs::create_dir(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        copy_all(&e.path(), &to.join(e.file_name()))?;
    }
    Ok(())
}

fn remove_all(path: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }
}

pub(crate) fn commands(m: &mut HashMap<&'static str, crate::editor::Command>) {
    let cmds: [(&'static str, crate::editor::Command); 30] = [
        ("files.git_move", Editor::files_git_move_prompt),
        ("files.git_remove", Editor::files_git_remove),
        ("files.delete", Editor::files_delete),
        ("files.search", Editor::files_search),
        ("files.search_done", |e| e.files.iter_mut().for_each(|fm| fm.typing = false)),
        ("files.search_cancel", Editor::files_search_cancel),
        ("files.search_backspace", |e| e.files_search_edit(None)),
        ("menu.next", |e| e.menu.iter_mut().for_each(|m| m.selected = (m.selected + 1).min(m.items.len().saturating_sub(1)))),
        ("menu.prev", |e| e.menu.iter_mut().for_each(|m| m.selected = m.selected.saturating_sub(1))),
        ("menu.accept", Editor::menu_accept),
        ("files.mark", Editor::files_mark),
        ("files.new", Editor::files_new_prompt),
        ("files.rename", Editor::files_rename_prompt),
        ("files.trash", Editor::files_trash),
        ("files.copy", |e| e.files_clip(false)),
        ("files.cut", |e| e.files_clip(true)),
        ("files.paste", Editor::files_paste),
        ("files.open_here", |e| e.open_file_manager(true)),
        ("files.open_cwd", |e| e.open_file_manager(false)),
        ("files.down", |e| e.files_step(1)),
        ("files.up", |e| e.files_step(-1)),
        ("files.page_down", |e| e.files_step(10)),
        ("files.page_up", |e| e.files_step(-10)),
        ("files.top", |e| e.files_step(isize::MIN / 2)),
        ("files.bottom", |e| e.files_step(isize::MAX / 2)),
        ("files.parent", Editor::files_parent),
        ("files.enter", Editor::files_enter),
        ("files.toggle_hidden", Editor::files_toggle_hidden),
        ("files.close", Editor::files_close),
        ("menu.close", |e| e.menu_closing = e.menu.take()),
    ];
    m.extend(cmds);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoClip;
    impl crate::editor::Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    #[test]
    fn file_operations_by_keys() {
        let root = std::env::temp_dir().join(format!("prowl-fmops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), "hi").unwrap();
        let buf = crate::buffer::Buffer::open(&root.join("a.txt")).unwrap();
        let mut e = Editor::new(vec![buf], Box::new(NoClip));
        let keys = |e: &mut Editor, ks: &[&str]| ks.iter().for_each(|k| e.key(k, (k.chars().count() == 1).then_some(*k)));
        keys(&mut e, &["space", "."]);
        assert_eq!(e.files.as_ref().map(|f| f.dir.clone()), Some(root.clone()));
        keys(&mut e, &["a", "d", "/", "x", ".", "r", "s", "enter"]);
        assert!(root.join("d/x.rs").is_file(), "a nested new file");
        assert_eq!(e.files.as_ref().and_then(|f| f.selected_path()), Some(root.join("d")));
        keys(&mut e, &["j", "y", "k", "l", "p"]);
        assert_eq!(std::fs::read_to_string(root.join("d/a.txt")).unwrap(), "hi", "copied into d");
        keys(&mut e, &["p"]);
        assert!(root.join("d/a_1.txt").is_file(), "a taken name gets _1");
        keys(&mut e, &["h", "j", "x", "k", "l", "j", "p"]);
        assert!(!root.join("a.txt").exists() && root.join("d/a_2.txt").is_file(), "moved");
        assert_eq!(e.buffers[0].path.as_deref(), Some(root.join("d/a_2.txt").as_path()), "the open buffer follows");
        keys(&mut e, &["r"]);
        e.palette.as_mut().unwrap().input = "b.txt".into();
        keys(&mut e, &["enter"]);
        assert!(root.join("d/b.txt").is_file());
        // Multi-select: mark two, copy them up a level, then trash needs `d` twice.
        keys(&mut e, &["g", "space", "space"]);
        assert_eq!(e.files.as_ref().map(|f| f.marked.len()), Some(2));
        keys(&mut e, &["y", "h", "p"]);
        assert!(root.join("a.txt").is_file() && root.join("a_1.txt").is_file(), "both pasted");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 3, "d and the two copies");
        keys(&mut e, &["space", "escape"]);
        assert!(e.files.as_ref().is_some_and(|f| f.marked.is_empty()), "Esc unmarks first, then closes");
        // `D` deletes for good, but only when pressed twice in a row.
        keys(&mut e, &["g", "D", "j", "D"]);
        assert!(root.join("a.txt").exists() && root.join("a_1.txt").exists(), "another key disarms it");
        keys(&mut e, &["D", "D"]);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2, "one copy deleted for good");
        assert_eq!(fm_icon_check(), ("\u{e61d}", "cpp"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn git_mv_and_rm_by_keys() {
        let root = std::env::temp_dir().join(format!("prowl-fmgit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        for f in ["a*.txt", "ab.txt", "c.txt", "sub/d.txt"] {
            std::fs::write(root.join(f), f).unwrap();
        }
        let git = |a: &[&str]| crate::git::git(&root, a).unwrap();
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "one"]);
        std::fs::write(root.join("new.txt"), "").unwrap();
        let mut e = Editor::new(vec![crate::buffer::Buffer::open(&root.join("c.txt")).unwrap()], Box::new(NoClip));
        let keys = |e: &mut Editor, ks: &[&str]| ks.iter().for_each(|k| e.key(k, (k.chars().count() == 1).then_some(*k)));
        let select = |e: &mut Editor, name: &str| {
            let fm = e.files.as_mut().unwrap();
            fm.selected = fm.entries.iter().position(|x| x.name == name).unwrap();
        };
        let mv = |e: &mut Editor, to: &str| {
            keys(e, &["R"]);
            e.palette.as_mut().unwrap().input = to.into();
            keys(e, &["enter"]);
        };
        let on = |e: &Editor| e.files.as_ref().unwrap().selected_path().unwrap();

        // Renamed in place, then into a folder; the open buffer follows, its git marks too.
        keys(&mut e, &["space", "."]);
        mv(&mut e, "e.txt");
        assert_eq!((git(&["status", "--short"]).as_str(), on(&e)), ("R  c.txt -> e.txt\n?? new.txt\n", root.join("e.txt")), "{}", e.message);
        mv(&mut e, "sub");
        assert_eq!(e.buffers[0].path.as_deref(), Some(root.join("sub/e.txt").as_path()), "{}", e.message);
        assert_eq!(e.buffers[0].vcs.as_ref().unwrap().rel, "sub/e.txt");
        // What git does not know, and a name that is taken: its error, nothing moved.
        select(&mut e, "new.txt");
        mv(&mut e, "x.txt");
        assert!(e.message.contains("not under version control") && root.join("new.txt").exists(), "{}", e.message);
        select(&mut e, "ab.txt");
        mv(&mut e, "new.txt");
        assert!(e.message.contains("exists") && root.join("ab.txt").exists(), "{}", e.message);

        // Removed after asking, that file alone (`*` is no pattern).
        select(&mut e, "a*.txt");
        keys(&mut e, &["X"]);
        assert!(root.join("a*.txt").exists(), "asks first");
        keys(&mut e, &["X"]);
        assert!(!root.join("a*.txt").exists() && root.join("ab.txt").exists(), "{}", e.message);
        assert!(git(&["status", "--short"]).contains("D  a*.txt") && on(&e) == root.join("ab.txt"));
        // Not with changes git could not give back, nor a file it does not know.
        std::fs::write(root.join("ab.txt"), "changed").unwrap();
        keys(&mut e, &["X", "X"]);
        assert!(root.join("ab.txt").exists() && e.message.contains("not committed"), "{}", e.message);
        select(&mut e, "new.txt");
        keys(&mut e, &["X", "X"]);
        assert!(root.join("new.txt").exists() && e.message.contains("did not match"), "{}", e.message);

        // Several marked go into a folder together.
        git(&["checkout", "-q", "ab.txt"]);
        std::fs::create_dir(root.join("to")).unwrap();
        git(&["add", "new.txt"]);
        keys(&mut e, &["."]);
        for f in ["ab.txt", "new.txt"] {
            select(&mut e, f);
            keys(&mut e, &["space"]);
        }
        mv(&mut e, "to/");
        assert!(root.join("to/ab.txt").exists() && root.join("to/new.txt").exists() && e.files.as_ref().unwrap().marked.is_empty(), "{}", e.message);

        // Up and out of a folder by path; its last file removed, the manager still stands in it.
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-a", "-m", "two"]);
        select(&mut e, "sub");
        keys(&mut e, &["l"]);
        select(&mut e, "e.txt");
        mv(&mut e, "../back.txt");
        assert_eq!(e.buffers[0].path, std::fs::canonicalize(root.join("back.txt")).ok(), "{}", e.message);
        keys(&mut e, &["X", "X"]);
        assert!(!root.join("sub").exists() && e.message.starts_with("git rm: d.txt"), "{}", e.message);
        assert_eq!(e.files.as_ref().unwrap().dir, root, "git took the empty folder: out of it");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn search_narrows_and_menu_runs_commands() {
        assert_eq!(filter_match("Cargo.toml", "toml"), Some(6..10));
        assert_eq!(filter_match("Cargo.toml", "Toml"), None, "a capital makes it case-sensitive");
        assert_eq!(filter_match("ÄBC.rs", "äb"), Some(0..3));
        assert_eq!(filter_match("x", ""), Some(0..0));
        let root = std::env::temp_dir().join(format!("prowl-fmsearch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        for f in ["alpha.rs", "beta.rs", "gamma.txt"] {
            std::fs::write(root.join(f), "").unwrap();
        }
        let mut e = Editor::new(vec![crate::buffer::Buffer::open(&root.join("beta.rs")).unwrap()], Box::new(NoClip));
        let keys = |e: &mut Editor, ks: &[&str]| ks.iter().for_each(|k| e.key(k, (k.chars().count() == 1).then_some(*k)));
        keys(&mut e, &["space", ".", "/", "r", "s"]);
        let names = |e: &Editor| e.files.as_ref().unwrap().entries.iter().map(|x| x.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&e), ["alpha.rs", "beta.rs"]);
        assert_eq!(e.files.as_ref().unwrap().selected_path(), Some(root.join("beta.rs")), "the selection stays");
        keys(&mut e, &["backspace", "backspace", "x", "t", "enter", "j"]);
        assert_eq!(names(&e), ["gamma.txt"], "Enter keeps the search; keys move again");
        keys(&mut e, &["escape"]);
        assert_eq!(names(&e).len(), 4, "Esc clears the search first");
        assert!(e.files.is_some());
        e.files_menu(10.0, 10.0);
        keys(&mut e, &["j", "j", "j", "enter"]); // Copy
        assert!(e.menu.is_none() && e.file_clip.is_some(), "the menu ran files.copy");
        keys(&mut e, &["escape"]);
        assert!(e.files.is_none());
        keys(&mut e, &["space", ".", "/", "g", "a", "m", "enter", "enter"]);
        assert!(e.files.is_none(), "a file opened from a search closes the manager");
        assert_eq!(e.buf().name(), "gamma.txt");
        std::fs::remove_dir_all(root).unwrap();
    }

    fn fm_icon_check() -> (&'static str, &'static str) {
        assert_eq!(icon("src", true).1, "dir");
        assert_eq!(icon("Cargo.lock", false).1, "lock");
        icon("file.cpp", false)
    }

    #[test]
    fn image_preview_decodes_on_a_thread_and_wakes() {
        let root = std::env::temp_dir().join(format!("prowl-fmimage-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        image::RgbaImage::from_pixel(2000, 100, image::Rgba([1, 2, 3, 255])).save(root.join("wide.png")).unwrap();
        let woke = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let w = woke.clone();
        let fm = FileManager::new(root.clone(), Some("wide.png"), Some(Arc::new(move || w.store(true, std::sync::atomic::Ordering::SeqCst)))).unwrap();
        let Preview::Image(cell) = &fm.preview else { panic!("not an image preview: {:?}", fm.preview) };
        let t = std::time::Instant::now();
        while !woke.load(std::sync::atomic::Ordering::SeqCst) && t.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let img = cell.get().unwrap().as_ref().unwrap();
        assert_eq!(img.dimensions(), (THUMBNAIL, 51), "shrunk to the thumbnail size");
        assert!(woke.load(std::sync::atomic::Ordering::SeqCst));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lists_navigates_and_previews() {
        let root = std::env::temp_dir().join(format!("prowl-fm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("b_dir/inner")).unwrap();
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(root.join(".hidden"), "").unwrap();
        std::fs::write(root.join("bin"), [1u8, 0, 2]).unwrap();
        let mut fm = FileManager::new(root.clone(), Some("a.txt"), None).unwrap();
        let names: Vec<_> = fm.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["b_dir", "a.txt", "bin"], "directories first, no dotfiles");
        assert_eq!(fm.preview, Preview::Text(vec!["one".into(), "two".into()]));
        assert_eq!(fm.parent_sel.map(|i| fm.parent[i].name.clone()), root.file_name().map(|n| n.to_string_lossy().into_owned()));
        fm.step(1);
        assert_eq!(fm.preview, Preview::Note("binary, 3 bytes".into()));
        fm.step(-5);
        assert_eq!(fm.preview, Preview::Dir(vec![Entry { name: "inner".into(), dir: true, git: Default::default() }]));
        fm.go(root.join("b_dir"), None).unwrap();
        assert_eq!(fm.preview, Preview::Note("empty".into()));
        fm.go(root.clone(), Some("b_dir")).unwrap();
        fm.hidden = true;
        fm.load(None).unwrap();
        assert_eq!(fm.entries.len(), 4);
        std::fs::remove_dir_all(root).unwrap();
    }
}
