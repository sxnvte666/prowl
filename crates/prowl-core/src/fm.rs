//! The file manager buffer type (spec 3.2, M5; decision 0007): yazi-style columns, the parent
//! directory, the current one and a preview of the selected entry. Ordinary keys (`files` layer),
//! no modes. Enter or `l` on a file opens it.

use std::{
    cmp::Ordering,
    collections::{BTreeSet, HashMap, HashSet},
    io::{BufRead, BufReader, Read},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, Ordering::*},
    },
    time::SystemTime,
};

use crate::{
    archive,
    editor::Editor,
    fileops::{Op, free_name, taken},
    syntax::Highlighted,
};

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
        _ if archive::is_archive(name) => ("\u{f410}", "archive"),
        (_, "txt" | "log") => ("\u{f0219}", "text"),
        (_, "so" | "o" | "a" | "dll" | "exe") => ("\u{eae8}", "binary"),
        _ => ("\u{f15b}", "file"),
    }
}

/// Lines of a file read for its preview; scrolled past them, the rest up to `PREVIEW_BYTES`.
const PREVIEW_LINES: usize = 200;
// shortcut: a preview ends after 1 MiB; read further in pieces if longer files are to be read there and not opened.
const PREVIEW_BYTES: u64 = 1 << 20;
/// Bytes looked at to tell a binary file (it has a NUL) from text.
const SNIFF: usize = 8192;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    /// Its git state (the current and parent columns; clean elsewhere).
    pub git: crate::vcs::State,
    pub stat: Stat,
}

/// What a file system tells of an entry (of its target, for a symlink).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stat {
    /// None for a folder until its files are counted (`count_sizes`).
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub mode: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Sort {
    #[default]
    Name,
    /// By name, numbers in it by value: `a2` before `a10`.
    Natural,
    Extension,
    Size,
    Modified,
    Created,
}

impl Sort {
    pub(crate) const ALL: [Self; 6] = [Self::Name, Self::Natural, Self::Extension, Self::Size, Self::Modified, Self::Created];
}

/// The names of `Sort::ALL` and `Detail::ALL` in the options `files.sort` and `files.show`.
pub(crate) const SORTS: [&str; 6] = ["name", "natural", "extension", "size", "modified", "created"];
pub(crate) const DETAILS: [&str; 5] = ["none", "size", "permissions", "modified", "created"];

/// What is shown at the right of each entry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Detail {
    #[default]
    None,
    Size,
    Permissions,
    Modified,
    Created,
}

impl Detail {
    pub(crate) const ALL: [Self; 5] = [Self::None, Self::Size, Self::Permissions, Self::Modified, Self::Created];
}

/// How listings are ordered (directories always first) and what they show: the options' until the
/// keys change it, then kept until Prowl quits.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub sort: Sort,
    pub reverse: bool,
    pub detail: Detail,
    /// `files.maximize`: it fills the window.
    pub max: bool,
}

impl Look {
    /// Folder sizes are needed.
    fn sizes(&self) -> bool {
        self.detail == Detail::Size || self.sort == Sort::Size
    }
}

/// Folder sizes a thread is counting, and whether it has them all. Dropping it stops the thread.
#[derive(Debug, Default)]
pub(crate) struct Count {
    found: Mutex<Vec<(PathBuf, u64)>>,
    done: AtomicBool,
}

/// The bytes of all files under `dir` (links not followed, other file systems mounted in it left
/// out, a file with several hard links once), as far as they can be read. None when nobody waits for `to` any more.
fn folder_size(dir: &Path, to: &Weak<Count>) -> Option<u64> {
    let dev = dir.symlink_metadata().ok()?.dev();
    let (mut dirs, mut total, mut linked) = (vec![dir.to_path_buf()], 0, HashSet::new());
    while let Some(d) = dirs.pop() {
        if to.strong_count() == 0 {
            return None;
        }
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            match e.metadata() {
                Ok(m) if !m.is_dir() => if m.nlink() < 2 || linked.insert((m.dev(), m.ino())) { total += m.len() },
                Ok(m) if m.dev() == dev => dirs.push(e.path()),
                _ => {}
            }
        }
    }
    Some(total)
}

impl Entry {
    /// Empty when there is nothing to tell: the size of a folder not counted yet.
    pub fn detail(&self, what: Detail) -> String {
        let since = |t: Option<SystemTime>| t.map_or(String::new(), |t| crate::vcs::ago(t.elapsed().unwrap_or_default().as_secs()));
        match what {
            Detail::None => String::new(),
            Detail::Size => self.stat.size.map_or(String::new(), size),
            Detail::Permissions => permissions(self.stat.mode),
            Detail::Modified => since(self.stat.modified),
            Detail::Created => since(self.stat.created),
        }
    }
}

/// `512B`, `1.5K`, `20M`.
fn size(bytes: u64) -> String {
    let (mut n, mut unit) = (bytes as f64, 0);
    while n >= 1000.0 && unit < 5 {
        (n, unit) = (n / 1024.0, unit + 1);
    }
    let digits = (unit > 0 && n < 9.95) as usize;
    format!("{n:.digits$}{}", ["B", "K", "M", "G", "T", "P"][unit])
}

/// `drwxr-xr-x`, as `ls -l` writes it.
fn permissions(mode: u32) -> String {
    let kind = match mode & 0o170000 {
        0o040000 => 'd',
        0o120000 => 'l',
        0o140000 => 's',
        0o010000 => 'p',
        0o060000 => 'b',
        0o020000 => 'c',
        _ => '-',
    };
    let bits = (0..9).map(|i| {
        let on = mode & (0o400 >> i) != 0;
        // Setuid, setgid and sticky take the place of an x.
        match (i, mode & (0o4000 >> (i / 3)) != 0) {
            (2 | 5, true) => if on { 's' } else { 'S' },
            (8, true) => if on { 't' } else { 'T' },
            _ if on => ['r', 'w', 'x'][i % 3],
            _ => '-',
        }
    });
    std::iter::once(kind).chain(bits).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Preview {
    Dir(Vec<Entry>),
    Text(Vec<String>),
    /// Binary, unreadable or empty: a one-line note.
    Note(String),
    /// A picture, filled in by a thread decoding it (then the UI is woken), or why it could not be.
    Image(Arc<OnceLock<Result<image::RgbaImage, String>>>),
    /// What an archive holds, filled in by a thread too.
    Archive(Arc<archive::Listing>),
}

/// The prefixes with a key menu, and its title.
const MENUS: [(&str, &str); 4] = [("g", "Go"), (",", "Sort"), ("c", "Copy"), ("m", "Show")];

/// Longest side of an image preview, in pixels.
const THUMBNAIL: u32 = 1024;

pub(crate) type Wake = Option<Arc<dyn Fn() + Send + Sync>>;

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
    /// Lines the preview is scrolled down.
    pub scroll: usize,
    pub hidden: bool,
    /// How it is sorted and what it shows of each entry.
    pub look: Look,
    /// Entries marked with Space (any directory): what `y`, `x` and `d` act on.
    pub marked: BTreeSet<PathBuf>,
    /// `v` and `V`: the entry the range starts at, whether it marks, and what was marked before.
    range: Option<(usize, bool, BTreeSet<PathBuf>)>,
    /// Directories to go back to (`H`) and forward again (`L`).
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    /// `/`: only entries whose name contains this (case ignored unless it has a capital), and
    /// whether it is being typed. Leaving the directory clears it.
    pub filter: String,
    pub typing: bool,
    /// What is typed is a find (`/`, `?`), not the filter: the selection jumps between the names
    /// holding `find`, starting at `find_from`.
    finding: bool,
    find: String,
    find_back: bool,
    find_from: usize,
    /// Option `files.legacy`: the keys and look from before yazi's.
    pub legacy: bool,
    /// The file operation running (fileops.rs), for the header.
    pub task: String,
    /// Rows the current column shows (set by the app after drawing): what a page is.
    pub rows: usize,
    /// The keys of a sequence typed so far (`g `).
    pub(crate) seq: String,
    /// The repository last read, and the reading under way.
    repo: Option<crate::vcs::Repo>,
    reading: Option<Arc<OnceLock<Option<crate::vcs::Repo>>>>,
    /// The folder sizes counted so far, and the counting under way.
    sizes: HashMap<PathBuf, u64>,
    pub(crate) counting: Option<Arc<Count>>,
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

/// Names with the numbers in them compared by value.
fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let digits = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (na, nb) = (digits(a), digits(b));
        let o = if na > 0 && nb > 0 {
            let (x, y) = (a[..na].trim_start_matches('0'), b[..nb].trim_start_matches('0'));
            (a, b) = (&a[na..], &b[nb..]);
            x.len().cmp(&y.len()).then_with(|| x.cmp(y))
        } else {
            let (mut ca, mut cb) = (a.chars(), b.chars());
            let (x, y) = (ca.next(), cb.next());
            if x.is_none() && y.is_none() {
                return Ordering::Equal;
            }
            (a, b) = (ca.as_str(), cb.as_str());
            x.cmp(&y)
        };
        if o.is_ne() {
            return o;
        }
    }
}

/// Sorted as `look` says, directories first, entries that tie by name ignoring case.
fn sort(v: &mut [Entry], look: Look) {
    let name = |a: &Entry, b: &Entry| a.name.to_lowercase().cmp(&b.name.to_lowercase());
    let ext = |e: &Entry| e.name.rsplit_once('.').filter(|(s, _)| !e.dir && !s.is_empty()).map(|(_, x)| x.to_lowercase());
    let by = |a: &Entry, b: &Entry| match look.sort {
        Sort::Name => name(a, b),
        Sort::Natural => natural(&a.name.to_lowercase(), &b.name.to_lowercase()),
        Sort::Extension => ext(a).cmp(&ext(b)),
        Sort::Size => a.stat.size.cmp(&b.stat.size),
        Sort::Modified => a.stat.modified.cmp(&b.stat.modified),
        Sort::Created => a.stat.created.cmp(&b.stat.created),
    };
    v.sort_by(|a, b| {
        let o = by(a, b);
        b.dir.cmp(&a.dir).then(if look.reverse { o.reverse() } else { o }).then_with(|| name(a, b))
    });
}

/// The entries of `dir`, sorted; dotfiles only with `hidden`.
fn list(dir: &Path, hidden: bool, look: Look) -> std::io::Result<Vec<Entry>> {
    let mut v: Vec<Entry> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e))
        .filter(|(name, _)| hidden || !name.starts_with('.'))
        .map(|(name, e)| {
            let meta = e.path().metadata().or_else(|_| e.metadata()).ok(); // a broken link: its own
            let stat = meta.as_ref().map_or_else(Stat::default, |m| Stat { size: (!m.is_dir()).then_some(m.len()), modified: m.modified().ok(), created: m.created().ok(), mode: m.permissions().mode() });
            Entry { name, dir: meta.is_some_and(|m| m.is_dir()), git: Default::default(), stat }
        })
        .collect();
    sort(&mut v, look);
    Ok(v)
}

fn preview(path: &Path, dir: bool, hidden: bool, look: Look, wake: &Wake) -> Preview {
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
        return match list(path, hidden, look) {
            Ok(v) if v.is_empty() => Preview::Note("empty".into()),
            Ok(v) => Preview::Dir(v),
            Err(e) => Preview::Note(e.to_string()),
        };
    }
    if !path.is_file() {
        return Preview::Note("not a regular file".into()); // reading a named pipe would wait forever
    }
    if path.file_name().is_some_and(|n| archive::is_archive(&n.to_string_lossy())) {
        return Preview::Archive(archive::list(path, wake));
    }
    text(path, PREVIEW_LINES)
}

/// The preview of a file: its first `lines` lines, if it is text.
fn text(path: &Path, lines: usize) -> Preview {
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
    let lines: Vec<String> = BufReader::new(std::io::Cursor::new(head).chain(f.take(PREVIEW_BYTES)))
        .split(b'\n')
        .map_while(Result::ok)
        .take(lines)
        .map(|l| String::from_utf8_lossy(&l).trim_end_matches('\r').to_string())
        .collect();
    if lines.is_empty() { Preview::Note("empty".into()) } else { Preview::Text(lines) }
}

impl FileManager {
    /// Opens at `dir` with the entry named `select` selected (when there is one).
    pub fn new(dir: PathBuf, select: Option<&str>, look: Look, wake: Wake) -> std::io::Result<Self> {
        let mut fm = Self { wake, dir, entries: Vec::new(), selected: 0, parent: Vec::new(), parent_sel: None, preview: Preview::Note(String::new()), preview_hl: None, hl_stale: false, scroll: 0, hidden: false, look, marked: BTreeSet::new(), range: None, back: Vec::new(), forward: Vec::new(), filter: String::new(), typing: false, finding: false, find: String::new(), find_back: false, find_from: 0, legacy: false, task: String::new(), rows: 20, seq: String::new(), repo: None, reading: None, sizes: HashMap::new(), counting: None, remembered: HashMap::new() };
        fm.load(select)?;
        fm.read_states();
        Ok(fm)
    }

    fn load(&mut self, select: Option<&str>) -> std::io::Result<()> {
        self.entries = list(&self.dir, self.hidden, self.look)?;
        self.show_sizes();
        if self.look.sort == Sort::Size {
            sort(&mut self.entries, self.look); // now with the folders' sizes
        }
        self.range = None; // it counts in the old entries
        let f = &self.filter;
        self.entries.retain(|e| filter_match(&e.name, f).is_some());
        let name = select.map(String::from).or_else(|| self.remembered.get(&self.dir).cloned());
        self.selected = name.and_then(|n| self.entries.iter().position(|e| e.name == n)).unwrap_or(0);
        let own = self.dir.file_name().map(|n| n.to_string_lossy().into_owned());
        self.parent = self.dir.parent().and_then(|p| list(p, self.hidden, self.look).ok()).unwrap_or_default();
        self.parent_sel = own.and_then(|n| self.parent.iter().position(|e| e.name == n));
        self.show_states();
        self.update_preview();
        Ok(())
    }

    /// Counts the sizes of the folders in `dir` on a thread, if they are shown; `files_poll` shows
    /// each as it comes, and until then what was counted last.
    fn count_sizes(&mut self) {
        self.counting = None; // stops the last one
        if !self.look.sizes() {
            return;
        }
        let count = Arc::new(Count::default());
        let (to, dir, hidden, wake) = (Arc::downgrade(&count), self.dir.clone(), self.hidden, self.wake.clone());
        self.counting = Some(count);
        std::thread::spawn(move || {
            let wake = || wake.iter().for_each(|w| w());
            let shown = |e: &std::fs::DirEntry| e.file_type().is_ok_and(|t| t.is_dir()) && (hidden || !e.file_name().as_encoded_bytes().starts_with(b"."));
            for path in std::fs::read_dir(&dir).into_iter().flatten().flatten().filter(shown).map(|e| e.path()) {
                // The kernel's files have made-up sizes (/proc/kcore: 128T); a folder that cannot be read has none.
                if path.starts_with("/proc") || path.starts_with("/sys") || std::fs::read_dir(&path).is_err() {
                    continue;
                }
                let Some(size) = folder_size(&path, &to) else { return };
                let Some(count) = to.upgrade() else { return };
                let mut found = count.found.lock().expect("nothing panics with it");
                found.push((path, size));
                if found.len() == 1 {
                    drop(found);
                    wake(); // else it is awake already, and takes this one too
                }
            }
            if let Some(count) = to.upgrade() {
                count.done.store(true, Release);
                wake();
            }
        });
    }

    /// Takes in the folder sizes counted since. Sorted by size, the entries move once all are known.
    pub(crate) fn take_sizes(&mut self) {
        let Some(count) = &self.counting else { return };
        let done = count.done.load(Acquire); // before looking at what it found
        self.sizes.extend(std::mem::take(&mut *count.found.lock().expect("nothing panics with it")));
        self.show_sizes();
        if !done {
            return;
        }
        self.counting = None;
        if self.look.sort == Sort::Size {
            let name = |i: usize| self.entries.get(i).map(|e| e.name.clone());
            let kept = [name(self.selected), name(self.find_from), self.range.as_ref().and_then(|r| name(r.0))];
            sort(&mut self.entries, self.look);
            let [selected, from, range] = kept.map(|n| self.entries.iter().position(|e| Some(&e.name) == n.as_ref()));
            (self.selected, self.find_from) = (selected.unwrap_or(0), from.unwrap_or(0));
            if let (Some(r), Some(i)) = (&mut self.range, range) {
                r.0 = i;
            }
        }
    }

    fn show_sizes(&mut self) {
        for e in self.entries.iter_mut().filter(|e| e.dir) {
            e.stat.size = self.sizes.get(&self.dir.join(&e.name)).copied();
        }
    }

    /// Reads what takes a thread: folder sizes, and the repository's status, which `files_poll` shows.
    fn read_states(&mut self) {
        self.count_sizes();
        let cell = Arc::new(OnceLock::new());
        let (out, dir, wake) = (cell.clone(), self.dir.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let _ = out.set(crate::vcs::repo_states(&dir));
            if let Some(w) = wake {
                w();
            }
        });
        self.reading = Some(cell);
    }

    /// Takes in what `read_states` found, once it is there.
    pub(crate) fn take_states(&mut self) {
        if let Some(repo) = self.reading.as_ref().and_then(|c| c.get()) {
            self.repo = repo.clone();
            self.reading = None;
            self.show_states();
        }
    }

    /// Gives the entries their states: what is known of the repository until the next reading.
    fn show_states(&mut self) {
        let dir = std::fs::canonicalize(&self.dir).unwrap_or_else(|_| self.dir.clone());
        let mark = |entries: &mut [Entry], dir: Option<&Path>| {
            let found = self.repo.as_ref().and_then(|(root, list)| Some((dir?.strip_prefix(root).ok()?, list)));
            for e in entries {
                e.git = found.map_or_else(Default::default, |(rel, list)| crate::vcs::state_of(list, &rel.join(&e.name).to_string_lossy(), e.dir));
            }
        };
        mark(&mut self.entries, Some(&dir));
        mark(&mut self.parent, dir.parent());
    }

    fn update_preview(&mut self) {
        (self.preview_hl, self.hl_stale, self.scroll) = (None, true, 0);
        self.preview = match self.entries.get(self.selected) {
            // shortcut: read on the UI thread at each move; move to a thread if huge directories or slow disks make keys wait.
            Some(e) => preview(&self.dir.join(&e.name), e.dir, self.hidden, self.look, &self.wake),
            None => Preview::Note("empty".into()),
        };
    }

    /// The keymap layer its keys are in.
    pub fn layer(&self) -> &'static str {
        if self.legacy { "files.legacy" } else { "files" }
    }

    /// The text being typed: the find's or the filter's.
    pub(crate) fn typed(&mut self) -> &mut String {
        if self.finding { &mut self.find } else { &mut self.filter }
    }

    /// The find or filter to show, after what says which; its matches are highlighted.
    pub fn query(&self) -> Option<(&'static str, &str)> {
        if self.finding || !self.find.is_empty() {
            return Some((if self.find_back { "?" } else { "/" }, &self.find));
        }
        (self.typing || !self.filter.is_empty()).then_some((if self.legacy { "/" } else { "filter: " }, &self.filter))
    }

    /// Selects the first name holding the find's text from entry `from` on (it included when
    /// `here`), around the end; false when there is none.
    fn find_step(&mut self, from: usize, back: bool, here: bool) -> bool {
        let n = self.entries.len();
        let at = |k: usize| if back { (from + n - k % n) % n } else { (from + k) % n };
        let hit = (!here as usize..n + !here as usize).map(at).find(|i| filter_match(&self.entries[*i].name, &self.find).is_some());
        if let Some(i) = hit {
            self.select_at(i);
        }
        hit.is_some()
    }

    /// Selects entry `i`; a range being marked reaches to it.
    fn select_at(&mut self, i: usize) {
        self.selected = i;
        self.mark_range();
        self.update_preview();
    }

    fn mark_range(&mut self) {
        let Some((from, on, before)) = &self.range else { return };
        self.marked = before.clone();
        for e in &self.entries[*from.min(&self.selected)..=*from.max(&self.selected)] {
            let path = self.dir.join(&e.name);
            if *on { self.marked.insert(path) } else { self.marked.remove(&path) };
        }
    }

    /// Scrolls the preview `by` lines, reading the rest of a text when it comes to that.
    fn seek(&mut self, by: isize) {
        let to = self.scroll.saturating_add_signed(by);
        if let (Preview::Text(lines), Some(path)) = (&self.preview, self.selected_path())
            && lines.len() == PREVIEW_LINES
            && to + self.rows > PREVIEW_LINES
        {
            // Gone or changed since: what is shown stays.
            if let all @ Preview::Text(_) = text(&path, usize::MAX) {
                (self.preview, self.preview_hl, self.hl_stale) = (all, None, true);
            }
        }
        let n = match &self.preview {
            Preview::Dir(v) => v.len(),
            Preview::Text(v) => v.len(),
            Preview::Archive(l) => l.found.get().and_then(|r| r.as_ref().ok()).map_or(0, Vec::len),
            Preview::Note(_) | Preview::Image(_) => 0,
        };
        self.scroll = to.min(n.saturating_sub(self.rows));
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        self.entries.get(self.selected).map(|e| self.dir.join(&e.name))
    }

    fn step(&mut self, by: isize) {
        let n = self.entries.len();
        if n == 0 {
            return;
        }
        self.select_at((self.selected as isize + by).clamp(0, n as isize - 1) as usize);
    }

    /// Into `dir`, from where `H` comes back.
    fn go(&mut self, dir: PathBuf, select: Option<&str>) -> std::io::Result<()> {
        let from = self.dir.clone();
        self.show(dir, select)?;
        if self.dir != from {
            self.back.push(from);
            self.forward.clear();
        }
        Ok(())
    }

    fn show(&mut self, dir: PathBuf, select: Option<&str>) -> std::io::Result<()> {
        if let Some(e) = self.entries.get(self.selected) {
            self.remembered.insert(self.dir.clone(), e.name.clone());
        }
        let old = std::mem::replace(&mut self.dir, dir);
        let filter = std::mem::take(&mut self.filter);
        (self.typing, self.finding, self.find) = (false, false, String::new());
        self.load(select).inspect_err(|_| {
            self.dir = old;
            self.filter = filter;
        })?;
        self.read_states();
        Ok(())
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
        self.files_show(dir, name.as_deref());
    }

    /// Opens the file manager at `dir`, with the entry named `select` selected.
    pub(crate) fn files_show(&mut self, dir: PathBuf, select: Option<&str>) {
        match FileManager::new(dir, select, self.file_look, self.lsp.wake.clone()) {
            Ok(mut fm) => {
                (fm.legacy, fm.hidden) = (self.search.opts.files_legacy, self.search.opts.files_hidden);
                if fm.hidden {
                    fm.count_sizes();
                    if let Err(e) = fm.load(select) {
                        self.message = e.to_string();
                    }
                }
                self.files = Some(fm);
            }
            Err(e) => self.message = e.to_string(),
        }
        self.files_show_task();
    }

    fn files_step(&mut self, by: isize) {
        if let Some(fm) = &mut self.files {
            fm.step(by);
        }
    }

    /// `part` of a page up (-1) or down (1); ten rows in the legacy one.
    fn files_page(&mut self, part: f32) {
        if let Some(fm) = &mut self.files {
            fm.step(if fm.legacy { part.signum() * 10.0 } else { (fm.rows as f32 * part).round() } as isize);
        }
    }

    /// `g h` and the like: into the folder `path` (`~/…`).
    fn files_go(&mut self, path: &str) {
        let Some(fm) = &mut self.files else { return };
        if let Err(e) = fm.go(crate::palette::expand(path), None) {
            self.message = format!("{path}: {e}");
        }
    }

    /// What the keys after a pressed prefix (`g`, `,`, `c`, `m`) do, while one waits for its next key.
    pub fn files_keys(&self) -> Option<crate::keymap::KeyMenu> {
        let fm = self.files.as_ref()?;
        self.keymaps.menu(fm.layer(), fm.seq.trim_end(), &MENUS, "File Manager: ")
    }

    /// Shows `path`: goes into a folder, or to the one a file is in with it selected.
    pub(crate) fn files_reveal(&mut self, path: &Path) {
        let path = crate::lsp::abs(path);
        if !taken(&path) {
            return self.message = format!("{}: not there any more", path.display());
        }
        let name = path.file_name().filter(|_| !path.is_dir()).map(|n| n.to_string_lossy().into_owned());
        let dir = if name.is_some() { path.parent().unwrap_or(&path) } else { &path }.to_path_buf();
        let Some(fm) = &mut self.files else { return self.files_show(dir, name.as_deref()) };
        fm.hidden |= name.as_ref().is_some_and(|n| n.starts_with('.'));
        if let Err(e) = fm.go(dir, name.as_deref()) {
            self.message = format!("{}: {e}", path.display());
        }
    }

    /// `g space`: asks for a path to go to.
    fn files_go_prompt(&mut self) {
        let dir = self.files.as_ref().map_or_else(|| PathBuf::from("."), |fm| fm.dir.clone());
        self.palette = Some(crate::palette::Palette::new(crate::palette::Kind::FilesGo, Vec::new(), crate::project::folder(&dir)));
    }

    /// `g f`: where the selected symlink points, that entry selected.
    fn files_follow_link(&mut self) {
        let Some(fm) = &mut self.files else { return };
        let Some(path) = fm.selected_path() else { return };
        if !path.is_symlink() {
            return self.message = "not a symlink".into();
        }
        let r = std::fs::canonicalize(&path).and_then(|to| {
            let name = to.file_name().map(|n| n.to_string_lossy().into_owned());
            fm.go(to.parent().unwrap_or(&to).to_path_buf(), name.as_deref())
        });
        if let Err(e) = r {
            self.message = format!("{}: {e}", path.display());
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
        if !fm.legacy && archive::is_archive(&fm.entries[fm.selected].name) {
            if self.confirm("files.enter", format!("extract {} here? Again to confirm", said(std::slice::from_ref(&path)).unwrap_or_default())) {
                self.files_extract(vec![path]);
            }
            return;
        }
        self.open_path(&path.to_string_lossy()); // closes the manager, search or marks or not
    }

    /// Extracts the archives among `paths` into the folder shown.
    fn files_extract(&mut self, mut paths: Vec<PathBuf>) {
        let Some(fm) = &self.files else { return };
        paths.retain(|p| !p.is_dir() && p.file_name().is_some_and(|n| archive::is_archive(&n.to_string_lossy())));
        if paths.is_empty() {
            return self.message = "not an archive".into();
        }
        let dir = fm.dir.clone();
        self.files_unmark();
        self.files_task(Op::Extract(dir), paths);
    }

    /// `H` and `L`: the directory shown before, or the one `H` left; one that is gone is skipped.
    fn files_history(&mut self, back: bool) {
        let Some(fm) = &mut self.files else { return };
        let from = fm.dir.clone();
        while let Some(dir) = if back { fm.back.pop() } else { fm.forward.pop() } {
            if fm.show(dir, None).is_ok() {
                if back { fm.forward.push(from) } else { fm.back.push(from) }
                return;
            }
        }
        self.message = format!("nowhere to go {}", if back { "back to" } else { "forward to" });
    }

    /// `, m` and the like: sorts, showing what it sorts by, as yazi does.
    fn files_sort(&mut self, sort: Sort, reverse: bool) {
        let detail = match sort {
            Sort::Size => Detail::Size,
            Sort::Modified => Detail::Modified,
            Sort::Created => Detail::Created,
            _ => self.file_look.detail,
        };
        self.files_look(Look { sort, reverse, detail, ..self.file_look });
    }

    /// `m s` and the like: what is shown of each entry.
    fn files_detail(&mut self, detail: Detail) {
        self.files_look(Look { detail, ..self.file_look });
    }

    /// Lists as `look` says from now on.
    pub fn files_look(&mut self, look: Look) {
        self.file_look = look;
        let Some(fm) = &mut self.files else { return };
        let sorted = (fm.look.sort, fm.look.reverse) != (look.sort, look.reverse);
        let sizes = fm.look.sizes() != look.sizes();
        fm.look = look;
        if sizes {
            fm.count_sizes();
        }
        let name = fm.entries.get(fm.selected).map(|e| e.name.clone());
        if sorted && let Err(e) = fm.load(name.as_deref()) {
            self.message = e.to_string();
        }
    }

    /// `J` and `K`: scrolls the preview.
    fn files_seek(&mut self, by: isize) {
        if let Some(fm) = &mut self.files {
            fm.seek(by);
        }
    }

    /// `C-a`: marks every entry shown; `C-r` (`invert`): marks those not marked, unmarks the others.
    fn files_mark_all(&mut self, invert: bool) {
        let Some(fm) = &mut self.files else { return };
        fm.range = None;
        for e in &fm.entries {
            let path = fm.dir.join(&e.name);
            if !(invert && fm.marked.remove(&path)) {
                fm.marked.insert(path);
            }
        }
    }

    /// `v` and `V`: marks (or unmarks) from the selected entry to where the selection goes, until
    /// pressed again or Esc.
    fn files_mark_range(&mut self, on: bool) {
        let Some(fm) = self.files.as_mut().filter(|fm| !fm.entries.is_empty()) else { return };
        if fm.range.take().is_none() {
            fm.range = Some((fm.selected, on, fm.marked.clone()));
            fm.mark_range();
        }
    }

    /// `c c` and the like: `part` of the path of each marked entry (else the selected one) to the
    /// clipboard, a line each.
    fn files_copy_text(&mut self, part: fn(&Path) -> Option<&std::ffi::OsStr>) {
        let paths = self.targets();
        let mut lines: Vec<_> = paths.iter().filter_map(|p| Some(part(p)?.to_string_lossy())).collect();
        lines.dedup(); // the folder of several
        let Some(first) = lines.first() else { return };
        self.message = if lines.len() == 1 { format!("copied {first}") } else { format!("copied {} lines", lines.len()) };
        let text = lines.join("\n");
        self.clipboard.set(text);
    }

    /// `-`, `_` and `C--`: makes links here to what `y` remembered, a taken name gets `_1`, `_2`, ...
    fn files_link(&mut self, link: fn(&Path, &Path) -> std::io::Result<()>) {
        let (Some(fm), Some((paths, _))) = (&self.files, &self.file_clip) else { return self.message = "nothing copied to link to".into() };
        let make = |p: &PathBuf| {
            // Without symlinks in the way, or a relative link would count its `..` wrong.
            let dir = std::fs::canonicalize(&fm.dir)?;
            let name = p.file_name().unwrap_or_default();
            let to = std::fs::canonicalize(p.parent().unwrap_or(p))?.join(name);
            let new = free_name(&dir, &name.to_string_lossy());
            if !taken(&to) {
                return Err(std::io::ErrorKind::NotFound.into());
            }
            link(&to, &dir.join(&new)).map(|_| new)
        };
        let mut made = Vec::new();
        let mut msg = None;
        for p in paths {
            match make(p) {
                Ok(new) => made.push(new),
                Err(e) => msg = Some(format!("link to {}: {e}", p.display())),
            }
        }
        let msg = msg.unwrap_or_else(|| format!("linked {}", said(paths).unwrap_or_default()));
        self.files_reload(made.last().map(|s| s.as_str()), msg);
    }

    fn files_toggle_hidden(&mut self) {
        let Some(fm) = &mut self.files else { return };
        fm.hidden = !fm.hidden;
        fm.count_sizes();
        let name = fm.entries.get(fm.selected).map(|e| e.name.clone());
        if let Err(e) = fm.load(name.as_deref()) {
            self.message = e.to_string();
        }
    }

    /// Closes it, keeping a copy for the UI to fade out; with a range being marked, entries marked
    /// or a search on, it ends or clears those first.
    fn files_close(&mut self) {
        if self.files.as_mut().is_some_and(|fm| fm.range.take().is_some()) {
            return;
        }
        if let Some(fm) = self.files.as_mut().filter(|fm| !fm.marked.is_empty()) {
            return fm.marked.clear();
        }
        if let Some(fm) = self.files.as_mut().filter(|fm| !fm.find.is_empty()) {
            return fm.find.clear();
        }
        if self.files.as_ref().is_some_and(|fm| !fm.filter.is_empty()) {
            return self.files_search_cancel();
        }
        self.files_closing = self.files.take();
    }

    /// Reloads the listing with `select` selected (after a file operation), reporting `msg`.
    pub(crate) fn files_reload(&mut self, select: Option<&str>, msg: String) {
        let Some(fm) = &mut self.files else { return };
        fm.read_states();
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
        if name.trim_end_matches('/').is_empty() {
            return;
        }
        let made = crate::names::create(&fm.dir, name);
        let name = name.trim_end_matches('/');
        // A nested name (`a/b.rs`) selects its first part, which is what this directory lists.
        let first = Path::new(name).components().next().map(|c| c.as_os_str().to_string_lossy().into_owned());
        match made {
            Ok(()) => self.files_reload(first.as_deref(), format!("created {name}")),
            Err(e) => self.message = format!("{name}: {e}"),
        }
    }

    /// `r`: asks for the selected entry's new name; with marked ones, all their names in a buffer.
    fn files_rename_prompt(&mut self) {
        if self.files.as_ref().is_some_and(|fm| !fm.legacy && !fm.marked.is_empty()) {
            return self.files_bulk_rename();
        }
        let Some(name) = self.files.as_ref().and_then(|fm| fm.entries.get(fm.selected)).map(|e| e.name.clone()) else { return };
        self.palette = Some(crate::palette::Palette::new(crate::palette::Kind::FileRename, Vec::new(), name));
    }

    pub(crate) fn files_rename(&mut self, to: &str) {
        let Some(from) = self.files.as_ref().and_then(FileManager::selected_path) else { return };
        let to = from.with_file_name(to.trim_end_matches('/'));
        if to == from || to.file_name().is_none() {
            return;
        }
        if taken(&to) {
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
    pub(crate) fn moved(&mut self, from: &Path, to: &Path) {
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
    pub(crate) fn targets(&self) -> Vec<PathBuf> {
        match &self.files {
            Some(fm) if !fm.marked.is_empty() => fm.marked.iter().cloned().collect(),
            Some(fm) => fm.selected_path().into_iter().collect(),
            None => Vec::new(),
        }
    }

    /// The entry to select once `paths` are gone: the next one that stays, else the one before.
    pub(crate) fn files_after(&self, paths: &[PathBuf]) -> Option<String> {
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
        self.files_unmark();
        self.files_task(Op::Trash, paths);
    }

    fn files_unmark(&mut self) {
        if let Some(fm) = &mut self.files {
            fm.range = None;
            fm.marked.clear();
        }
    }

    /// `D`: deletes the marked entries (else the selected one) for good, directories with all
    /// they hold, after asking once (`D` again). No trash: it cannot be undone.
    fn files_delete(&mut self) {
        let paths = self.targets();
        let Some(what) = said(&paths) else { return };
        if !self.confirm("files.delete", format!("delete {what} for good (no trash)? D again to confirm")) {
            return;
        }
        self.files_unmark();
        self.files_task(Op::Delete, paths);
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
        self.files_unmark();
        self.file_clip = Some((paths, cut));
    }

    /// `p`: copies or moves the remembered entries here; a taken name gets `_1`, `_2`, ... `P`
    /// (`over`) replaces what has the name, after asking once.
    fn files_paste(&mut self, over: bool) {
        let (Some(fm), Some((paths, cut))) = (&self.files, self.file_clip.clone()) else { return };
        let dir = fm.dir.clone();
        let lost: Vec<PathBuf> = paths.iter().filter_map(|p| Some(dir.join(p.file_name()?))).filter(|p| over && taken(p)).collect();
        if let Some(what) = said(&lost)
            && !self.confirm("files.paste_over", format!("replace {what} here for good (no trash)? P again to confirm"))
        {
            return;
        }
        if cut {
            self.file_clip = None;
        }
        self.files_task(if cut { Op::Move(dir, over) } else { Op::Copy(dir, over) }, paths);
    }

    /// `/` (and `files.find_back`): starts typing a name to jump to, down or up from the selection.
    fn files_find(&mut self, back: bool) {
        if let Some(fm) = &mut self.files {
            (fm.typing, fm.finding, fm.find_back, fm.find_from) = (true, true, back, fm.selected);
            fm.find.clear();
        }
    }

    /// `n` and `N`: the next match in the find's direction, or against it.
    fn files_find_next(&mut self, against: bool) {
        let Some(fm) = &mut self.files else { return };
        if fm.find.is_empty() {
            return self.message = "nothing to find yet".into();
        }
        if !fm.find_step(fm.selected, fm.find_back != against, false) {
            self.message = format!("not found: {}", fm.find);
        }
    }

    /// `f`: starts typing a filter that narrows the listing.
    fn files_search(&mut self) {
        if let Some(fm) = &mut self.files {
            fm.typing = true;
        }
    }

    /// Typed text (while searching) or Backspace: the listing narrows or widens at once.
    pub(crate) fn files_search_edit(&mut self, text: Option<&str>) {
        let Some(fm) = &mut self.files else { return };
        match text {
            Some(t) => fm.typed().push_str(t),
            None => drop(fm.typed().pop()),
        }
        if fm.finding {
            // Nothing typed, or nothing found: back where it started.
            if fm.find.is_empty() || !fm.find_step(fm.find_from, fm.find_back, true) {
                fm.select_at(fm.find_from);
            }
            return;
        }
        let keep = fm.entries.get(fm.selected).map(|e| e.name.clone());
        if let Err(e) = fm.load(keep.as_deref()) {
            self.message = e.to_string();
        }
    }

    /// Esc while searching (or with a search on): the full listing again, the selection kept.
    fn files_search_cancel(&mut self) {
        let Some(fm) = &mut self.files else { return };
        fm.typing = false;
        if std::mem::take(&mut fm.finding) {
            fm.find.clear();
            return fm.select_at(fm.find_from);
        }
        fm.filter.clear();
        let keep = fm.entries.get(fm.selected).map(|e| e.name.clone());
        if let Err(e) = fm.load(keep.as_deref()) {
            self.message = e.to_string();
        }
    }

    /// Selects entry `i` of the current listing (a right click on it).
    pub fn files_select(&mut self, i: usize) {
        if let Some(fm) = self.files.as_mut().filter(|fm| i < fm.entries.len()) {
            fm.select_at(i);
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
            ("Filter", "files.search"),
            ("Trash", "files.trash"),
            ("Delete for good", "files.delete"),
            ("Git mv…", "files.git_move"),
            ("Git rm", "files.git_remove"),
            ("Show hidden", "files.toggle_hidden"),
        ];
        let layer = self.files.as_ref().map_or("files", FileManager::layer);
        let items = items.into_iter().map(|(l, c)| (l, c, self.keymaps.hint_for(&[layer], c).unwrap_or_default())).collect();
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
        fm.range = None;
        if !fm.marked.remove(&path) {
            fm.marked.insert(path);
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
            (1, Some(i)) if i < fm.entries.len() => fm.select_at(i),
            (2, _) => self.files_enter(),
            _ => {}
        }
    }
}

/// What an operation on `paths` is about, for its messages: the name, or how many. None: nothing.
pub(crate) fn said(paths: &[PathBuf]) -> Option<String> {
    Some(match paths {
        [] => return None,
        [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        many => format!("{} entries", many.len()),
    })
}

/// `to` as a path from the folder `dir`, both absolute.
fn relative(dir: &Path, to: &Path) -> PathBuf {
    let same = dir.components().zip(to.components()).take_while(|(a, b)| a == b).count();
    dir.components().skip(same).map(|_| Component::ParentDir).chain(to.components().skip(same)).collect()
}

/// `git args… -- paths` in `dir`, each path taken as it is (`*` too).
fn git_files(dir: &Path, args: &[&str], paths: &[PathBuf]) -> Result<String, String> {
    let paths: Vec<_> = paths.iter().map(|p| p.to_string_lossy()).collect();
    crate::git::git(dir, &["--literal-pathspecs"].iter().chain(args).chain(&["--"]).copied().chain(paths.iter().map(|p| &**p)).collect::<Vec<_>>())
}

pub(crate) fn commands(m: &mut HashMap<&'static str, crate::editor::Command>) {
    let cmds: [(&'static str, crate::editor::Command); 87] = [
        ("files.git_move", Editor::files_git_move_prompt),
        ("files.git_remove", Editor::files_git_remove),
        ("files.delete", Editor::files_delete),
        ("files.search", Editor::files_search),
        ("files.search_done", |e| e.files.iter_mut().for_each(|fm| (fm.typing, fm.finding) = (false, false))),
        ("files.find", |e| e.files_find(false)),
        ("files.find_back", |e| e.files_find(true)),
        ("files.find_next", |e| e.files_find_next(false)),
        ("files.find_prev", |e| e.files_find_next(true)),
        ("files.copy_cancel", |e| {
            e.file_clip = None;
            e.message = "nothing to paste any more".into();
        }),
        ("files.go_home", |e| e.files_go("~")),
        ("files.go_config", |e| e.files_go("~/.config")),
        ("files.go_downloads", |e| e.files_go("~/Downloads")),
        ("files.go_trash", |e| e.files_go(&format!("{}/Trash/files", std::env::var("XDG_DATA_HOME").unwrap_or("~/.local/share".into())))),
        ("files.follow_link", Editor::files_follow_link),
        ("files.history_back", |e| e.files_history(true)),
        ("files.history_forward", |e| e.files_history(false)),
        ("files.mark_all", |e| e.files_mark_all(false)),
        ("files.mark_invert", |e| e.files_mark_all(true)),
        ("files.mark_range", |e| e.files_mark_range(true)),
        ("files.unmark_range", |e| e.files_mark_range(false)),
        ("files.copy_path", |e| e.files_copy_text(|p| Some(p.as_os_str()))),
        ("files.copy_folder", |e| e.files_copy_text(|p| p.parent().map(Path::as_os_str))),
        ("files.copy_name", |e| e.files_copy_text(Path::file_name)),
        ("files.copy_stem", |e| e.files_copy_text(Path::file_stem)),
        ("files.link", |e| e.files_link(|to, at| std::os::unix::fs::symlink(to, at))),
        ("files.link_relative", |e| e.files_link(|to, at| std::os::unix::fs::symlink(relative(at.parent().unwrap_or(at), to), at))),
        ("files.link_hard", |e| e.files_link(|to, at| std::fs::hard_link(to, at))),
        ("files.preview_down", |e| e.files_seek(5)),
        ("files.preview_up", |e| e.files_seek(-5)),
        ("files.extract", |e| e.files_extract(e.targets())),
        ("files.sort_name", |e| e.files_sort(Sort::Name, false)),
        ("files.sort_name_reverse", |e| e.files_sort(Sort::Name, true)),
        ("files.sort_natural", |e| e.files_sort(Sort::Natural, false)),
        ("files.sort_natural_reverse", |e| e.files_sort(Sort::Natural, true)),
        ("files.sort_extension", |e| e.files_sort(Sort::Extension, false)),
        ("files.sort_extension_reverse", |e| e.files_sort(Sort::Extension, true)),
        ("files.sort_size", |e| e.files_sort(Sort::Size, false)),
        ("files.sort_size_reverse", |e| e.files_sort(Sort::Size, true)),
        ("files.sort_modified", |e| e.files_sort(Sort::Modified, false)),
        ("files.sort_modified_reverse", |e| e.files_sort(Sort::Modified, true)),
        ("files.sort_created", |e| e.files_sort(Sort::Created, false)),
        ("files.sort_created_reverse", |e| e.files_sort(Sort::Created, true)),
        ("files.show_size", |e| e.files_detail(Detail::Size)),
        ("files.show_permissions", |e| e.files_detail(Detail::Permissions)),
        ("files.show_modified", |e| e.files_detail(Detail::Modified)),
        ("files.show_created", |e| e.files_detail(Detail::Created)),
        ("files.show_none", |e| e.files_detail(Detail::None)),
        ("files.maximize", |e| e.files_look(Look { max: !e.file_look.max, ..e.file_look })),
        ("files.half_page_down", |e| e.files_page(0.5)),
        ("files.half_page_up", |e| e.files_page(-0.5)),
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
        ("files.paste", |e| e.files_paste(false)),
        ("files.paste_over", |e| e.files_paste(true)),
        ("files.stop", Editor::files_stop),
        ("files.search_names", |e| e.files_search_in(crate::palette::Kind::FilesFind)),
        ("files.search_text", |e| e.files_search_in(crate::palette::Kind::Grep)),
        ("files.jump", |e| e.files_search_in(crate::palette::Kind::FilesJump)),
        ("files.jump_visited", Editor::files_visited),
        ("files.go_to", Editor::files_go_prompt),
        ("files.bulk_rename", Editor::files_bulk_rename),
        ("files.bulk_create", Editor::files_bulk_create),
        ("files.names_finish", Editor::names_finish),
        ("files.names_cancel", |e| e.names_close(None, "cancelled".into())),
        ("files.open_here", |e| e.open_file_manager(true)),
        ("files.open_cwd", |e| e.open_file_manager(false)),
        ("files.down", |e| e.files_step(1)),
        ("files.up", |e| e.files_step(-1)),
        ("files.page_down", |e| e.files_page(1.0)),
        ("files.page_up", |e| e.files_page(-1.0)),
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
        let keys = |e: &mut Editor, ks: &[&str]| {
            for k in ks {
                e.key(k, (k.chars().count() == 1).then_some(*k));
                e.files_wait();
            }
        };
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
        keys(&mut e, &["g", "g", "space", "space"]);
        assert_eq!(e.files.as_ref().map(|f| f.marked.len()), Some(2));
        keys(&mut e, &["y", "h", "p"]);
        assert!(root.join("a.txt").is_file() && root.join("a_1.txt").is_file(), "both pasted");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 3, "d and the two copies");
        keys(&mut e, &["space", "escape"]);
        assert!(e.files.as_ref().is_some_and(|f| f.marked.is_empty()), "Esc unmarks first, then closes");
        // `D` deletes for good, but only when pressed twice in a row.
        keys(&mut e, &["g", "g", "D", "j", "D"]);
        assert!(root.join("a.txt").exists() && root.join("a_1.txt").exists(), "another key disarms it");
        keys(&mut e, &["D", "D"]);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2, "one copy deleted for good");
        // `P` replaces, asking first.
        std::fs::write(root.join("d/a_1.txt"), "newer").unwrap();
        keys(&mut e, &["g", "g", "l"]);
        let fm = e.files.as_mut().unwrap();
        fm.selected = fm.entries.iter().position(|x| x.name == "a_1.txt").unwrap();
        keys(&mut e, &["y", "h", "P"]);
        assert_eq!(std::fs::read_to_string(root.join("a_1.txt")).unwrap(), "hi", "{}", e.message);
        keys(&mut e, &["P"]);
        assert_eq!(std::fs::read_to_string(root.join("a_1.txt")).unwrap(), "newer", "{}", e.message);
        assert_eq!(fm_icon_check(), ("\u{e61d}", "cpp"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sorts_and_details() {
        let e = |name: &str, dir, size| Entry { name: name.into(), dir, git: Default::default(), stat: Stat { size: (!dir).then_some(size), ..Default::default() } };
        let mut v = [e("a10.rs", false, 5), e("B2.c", false, 9), e("a2.rs", false, 7), e("d", true, 0), e("c", true, 3)];
        let mut by = |sort, reverse| {
            super::sort(&mut v, Look { sort, reverse, ..Default::default() });
            v.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(by(Sort::Name, false), "c d a10.rs a2.rs B2.c");
        assert_eq!(by(Sort::Name, true), "d c B2.c a2.rs a10.rs", "folders stay first");
        assert_eq!(by(Sort::Natural, false), "c d a2.rs a10.rs B2.c");
        assert_eq!(by(Sort::Extension, false), "c d B2.c a10.rs a2.rs");
        assert_eq!(by(Sort::Size, true), "c d B2.c a2.rs a10.rs");
        assert_eq!((natural("a02", "a2"), natural("a", "a1"), natural("1é", "1e")), (Ordering::Equal, Ordering::Less, Ordering::Greater));
        assert_eq!([0, 999, 1000, 1536, 10 << 10, 5 << 30].map(size), ["0B", "999B", "1.0K", "1.5K", "10K", "5.0G"]);
        assert_eq!([0o100644, 0o041777, 0o104755, 0o102640].map(permissions), ["-rw-r--r--", "drwxrwxrwt", "-rwsr-xr-x", "-rw-r-S---"]);
        assert_eq!(relative(Path::new("/a/b"), Path::new("/a/c/d")), Path::new("../c/d"));
    }

    #[test]
    fn folder_sizes_and_options() {
        let root = std::env::temp_dir().join(format!("prowl-fmsizes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (f, n) in [("small/a", 10), ("big/a", 3000), ("big/in/b", 2000), (".dot/a", 1), ("file", 7)] {
            let f = root.join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, vec![b'x'; n]).unwrap();
        }
        std::fs::create_dir(root.join("empty")).unwrap();
        std::fs::hard_link(root.join("big/a"), root.join("big/in/again")).unwrap();
        std::os::unix::fs::symlink(root.join("big"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("big"), root.join("small/link")).unwrap();
        let link = std::fs::symlink_metadata(root.join("small/link")).unwrap().len();
        let mut e = Editor::new(vec![crate::buffer::Buffer::open(&root.join("file")).unwrap()], Box::new(NoClip));
        for (name, value) in [("files.show", "size"), ("files.sort", "size"), ("files.sort_reverse", "true"), ("files.hidden", "true")] {
            e.search.opts.set(name, value).unwrap();
            assert_eq!(e.search.opts.value(name), value);
        }
        assert!(e.search.opts.set("files.show", "sizes").is_err());
        let shown = |e: &Editor| e.files.as_ref().unwrap().entries.iter().map(|e| (e.name.clone(), e.detail(Detail::Size))).collect::<Vec<_>>();
        let want = |v: &[(&str, &str)]| v.iter().map(|(n, s)| (n.to_string(), s.to_string())).collect::<Vec<_>>();
        e.files_look(e.search.opts.files_look);
        e.key("space", Some(" "));
        e.key(".", Some("."));
        e.files_wait();
        let small = format!("{}B", 10 + link);
        assert_eq!(shown(&e), want(&[("big", "4.9K"), ("small", &small), (".dot", "1B"), ("empty", "0B"), ("link", ""), ("file", "7B")]), "links are not followed");
        assert!(e.files.as_ref().unwrap().selected_path().unwrap().ends_with("file"), "the selection stays on its entry");

        // Known sizes show at once when coming back, and are counted again.
        std::fs::write(root.join("empty/a"), "xx").unwrap();
        e.files_reload(None, String::new());
        assert_eq!(shown(&e)[3].1, "0B");
        e.files_wait();
        assert_eq!(shown(&e)[2..4], want(&[("empty", "2B"), (".dot", "1B")]));
        e.key(".", Some("."));
        e.key(".", Some("."));
        e.files_wait();
        assert_eq!(shown(&e)[3], (".dot".into(), "1B".into()));
        e.key("m", Some("m"));
        e.key("n", Some("n"));
        e.key(",", Some(","));
        e.key("l", Some("l"));
        assert!(e.files.as_ref().unwrap().counting.is_none(), "not counted when nobody sees them");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn extras_by_keys() {
        struct Clip(Arc<std::sync::Mutex<String>>);
        impl crate::editor::Clipboard for Clip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, s: String) {
                *self.0.lock().unwrap() = s;
            }
        }
        let root = std::env::temp_dir().join(format!("prowl-fmextra-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("d/e")).unwrap();
        for f in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(root.join(f), f.repeat(f.as_bytes()[0] as usize - 96)).unwrap();
        }
        std::fs::write(root.join("long.txt"), (0..1000).map(|i| format!("{i}\n")).collect::<String>()).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        let clip = Arc::new(std::sync::Mutex::new(String::new()));
        let mut e = Editor::new(vec![crate::buffer::Buffer::open(&root.join("a.txt")).unwrap()], Box::new(Clip(clip.clone())));
        let keys = |e: &mut Editor, ks: &str| {
            for k in ks.split(' ') {
                e.key(k, (k.chars().count() == 1).then_some(k));
                e.files_wait();
            }
        };
        let marked = |e: &Editor| e.files.as_ref().unwrap().marked.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
        let names = |e: &Editor| e.files.as_ref().unwrap().entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>().join(" ");
        let on = |e: &Editor| e.files.as_ref().unwrap().selected_path().unwrap().file_name().unwrap().to_string_lossy().into_owned();

        // `?` lists its own keys over it, and closing them leaves it open.
        keys(&mut e, "space . ?");
        let p = e.palette.as_ref().unwrap();
        assert!(p.kind == crate::palette::Kind::Keymap && p.ids.contains(&"g h".into()) && !p.ids.contains(&"Ctrl+W v".into()), "{:?}", p.ids);
        keys(&mut e, "q");
        assert!(e.palette.is_none() && e.files.is_some());
        keys(&mut e, "q");

        // Ranges, both ways, over what was marked; Esc ends one and keeps its marks.
        keys(&mut e, "space . g g space v j j");
        assert_eq!(marked(&e), "a.txt b.txt c.txt d");
        keys(&mut e, "k k k");
        assert_eq!(marked(&e), "a.txt d", "drawn back in");
        keys(&mut e, "escape j");
        assert_eq!((marked(&e).as_str(), e.files.as_ref().unwrap().selected), ("a.txt d", 1));
        keys(&mut e, "V escape C-r");
        assert_eq!(marked(&e), "a.txt b.txt c.txt long.txt");
        keys(&mut e, "c f");
        assert_eq!(*clip.lock().unwrap(), "a.txt\nb.txt\nc.txt\nlong.txt");
        keys(&mut e, "c d");
        assert_eq!(*clip.lock().unwrap(), root.to_string_lossy());
        keys(&mut e, "C-a");
        assert_eq!(e.files.as_ref().unwrap().marked.len(), 5);
        keys(&mut e, "escape c n");
        assert_eq!(*clip.lock().unwrap(), "a");

        // The order outlives the file manager, the selection stays on its entry.
        keys(&mut e, ", S");
        assert_eq!((names(&e).as_str(), on(&e).as_str()), ("d long.txt c.txt b.txt a.txt", "a.txt"));
        keys(&mut e, "escape space .");
        assert_eq!((names(&e).as_str(), e.files.as_ref().unwrap().look.detail), ("d long.txt c.txt b.txt a.txt", Detail::Size));
        keys(&mut e, "m n , l");
        assert_eq!((names(&e).as_str(), e.files.as_ref().unwrap().look), ("d a.txt b.txt c.txt long.txt", Look::default()));
        keys(&mut e, "M , l escape space .");
        assert!(e.files.as_ref().unwrap().look.max, "stays maximized: sorted, and opened again");
        keys(&mut e, "M");
        assert!(!e.files.as_ref().unwrap().look.max);

        // The preview reads on past its first lines, and stops at the end.
        keys(&mut e, "G J");
        assert_eq!(e.files.as_ref().unwrap().scroll, 5);
        (0..300).for_each(|_| keys(&mut e, "J"));
        let fm = e.files.as_ref().unwrap();
        assert!(matches!(&fm.preview, Preview::Text(l) if l.len() == 1000) && fm.scroll == 1000 - fm.rows);
        keys(&mut e, "k");
        assert_eq!(e.files.as_ref().unwrap().scroll, 0);

        // Links to what was copied; then back and forward.
        keys(&mut e, "y g g l - _ C--");
        assert_eq!(names(&e), "e c.txt c_1.txt c_2.txt", "{}", e.message);
        let link = |n: &str| std::fs::read_link(root.join("d").join(n));
        assert_eq!((link("c.txt").unwrap(), link("c_1.txt").unwrap()), (root.join("c.txt"), PathBuf::from("../c.txt")));
        assert!(link("c_2.txt").is_err() && std::fs::read(root.join("d/c_2.txt")).unwrap() == std::fs::read(root.join("c.txt")).unwrap());
        let dir = |e: &Editor| e.files.as_ref().unwrap().dir.clone();
        keys(&mut e, "g g l H");
        assert_eq!((dir(&e), on(&e).as_str()), (root.join("d"), "e"));
        keys(&mut e, "H H");
        assert_eq!((dir(&e), e.message.as_str()), (root.clone(), "nowhere to go back to"));
        keys(&mut e, "L L");
        assert_eq!(dir(&e), root.join("d/e"));

        // An archive lists what it holds; Enter twice extracts it.
        assert!(std::process::Command::new("7z").current_dir(&root).args(["a", "z.zip", "d", "a.txt"]).output().unwrap().status.success());
        keys(&mut e, "h h G");
        let t = std::time::Instant::now();
        let list = loop {
            let Preview::Archive(l) = &e.files.as_ref().unwrap().preview else { panic!("no archive: {}", on(&e)) };
            if let Some(r) = l.found.get() {
                break r.as_ref().unwrap().iter().map(|(d, e)| format!("{d}{}", e.name)).collect::<Vec<_>>().join(" ");
            }
            assert!(t.elapsed().as_secs() < 10);
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        assert_eq!(list, "0a.txt 0d 1c.txt 1c_1.txt 1c_2.txt 1e");
        keys(&mut e, "enter");
        assert!(!root.join("z").exists() && e.message.contains("Again"), "{}", e.message);
        keys(&mut e, "enter");
        assert!(root.join("z/d/e").is_dir() && root.join("z/a.txt").is_file() && on(&e) == "z", "{}", e.message);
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
    fn git_states_come_from_a_thread() {
        use crate::vcs::State;
        let root = std::env::temp_dir().join(format!("prowl-fmstates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        for f in ["both", "clean", "gone", "mod", "staged", "sub/x"] {
            std::fs::write(root.join(f), "1\n").unwrap();
        }
        let git = |a: &[&str]| crate::git::git(&root, a).unwrap();
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "one"]);
        for f in ["both", "mod", "staged", "added", "sub/x"] {
            std::fs::write(root.join(f), "2\n").unwrap();
        }
        git(&["add", "both", "staged", "added"]);
        std::fs::write(root.join("both"), "3\n").unwrap();
        std::fs::write(root.join("new"), "").unwrap();
        std::fs::remove_file(root.join("sub/x")).unwrap();
        std::fs::write(root.join("sub/y"), "").unwrap();
        let wait = |fm: &mut FileManager| {
            let t = std::time::Instant::now();
            while fm.reading.is_some() {
                assert!(t.elapsed() < std::time::Duration::from_secs(10));
                fm.take_states();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            fm.entries.iter().map(|e| (e.name.clone(), e.git.sign())).collect::<Vec<_>>()
        };
        let mut fm = FileManager::new(root.clone(), None, Look::default(), None).unwrap();
        let want = [("sub", "D"), ("added", "A"), ("both", "M"), ("clean", ""), ("gone", ""), ("mod", "M"), ("new", "?"), ("staged", "S")];
        assert_eq!(wait(&mut fm), want.map(|(n, s)| (n.to_string(), s)));
        fm.go(root.join("sub"), None).unwrap();
        assert_eq!((fm.entries[0].git, fm.parent[1].git), (State::Untracked, State::Added), "known at once in the same repository");
        assert_eq!(wait(&mut fm), [("y".to_string(), "?")]);
        fm.go(std::env::temp_dir(), None).unwrap();
        assert!(wait(&mut fm).iter().all(|e| e.1.is_empty()), "outside: none");
        assert_eq!(crate::vcs::parse_status("UU a\0AA b\0 D c\0AM d\0").into_iter().map(|e| e.1).collect::<Vec<_>>(), [State::Conflict, State::Conflict, State::Deleted, State::Modified]);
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
        keys(&mut e, &["space", ".", "f", "r", "s"]);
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
        keys(&mut e, &["space", ".", "f", "g", "a", "m", "enter", "enter"]);
        assert!(e.files.is_none(), "a file opened from a search closes the manager");
        assert_eq!(e.buf().name(), "gamma.txt");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn find_jumps_and_legacy_keys() {
        let root = std::env::temp_dir().join(format!("prowl-fmfind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for f in ["a.rs", "b.txt", "c.rs", "d.rs"] {
            std::fs::write(root.join(f), "").unwrap();
        }
        std::os::unix::fs::symlink(root.join("d.rs"), root.join("link")).unwrap();
        let mut e = Editor::new(vec![crate::buffer::Buffer::open(&root.join("b.txt")).unwrap()], Box::new(NoClip));
        let keys = |e: &mut Editor, ks: &[&str]| ks.iter().for_each(|k| e.key(k, (k.chars().count() == 1).then_some(*k)));
        let on = |e: &Editor| e.files.as_ref().unwrap().selected_path().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        keys(&mut e, &["space", ".", "/", ".", "r"]);
        assert_eq!((on(&e), e.files.as_ref().unwrap().entries.len()), ("c.rs".into(), 5), "it jumps, nothing is hidden");
        keys(&mut e, &["enter", "n"]);
        assert_eq!(on(&e), "d.rs");
        keys(&mut e, &["n"]);
        assert_eq!(on(&e), "a.rs", "around the end");
        keys(&mut e, &["N", "N"]);
        assert_eq!(on(&e), "c.rs");
        keys(&mut e, &["?", "b", "escape"]);
        assert_eq!(on(&e), "c.rs", "Esc goes back");
        keys(&mut e, &["g"]);
        assert_eq!(e.vim.pending, "g");
        let (title, items) = e.files_keys().expect("menu after g");
        let shows = |k: &str, what: &str| items.contains(&(k.into(), what.into()));
        assert!(title == "Go" && shows("h", "Go Home") && shows("t", "Go to the Trash") && shows("Space", "Go to a Path"), "{items:?}");
        keys(&mut e, &["escape"]);
        assert!(e.files_keys().is_none() && e.files.is_some(), "Esc closes the menu only");
        keys(&mut e, &["g"]);
        keys(&mut e, &["g"]);
        assert_eq!((on(&e), e.vim.pending.as_str()), ("a.rs".into(), ""));
        keys(&mut e, &["G", "g", "f"]);
        assert_eq!(on(&e), "d.rs", "the link's target");
        keys(&mut e, &["q"]);
        e.search.opts.set("files.legacy", "true").unwrap();
        keys(&mut e, &["space", ".", "G", "g"]);
        assert_eq!(on(&e), "a.rs", "one g");
        keys(&mut e, &["/", "t", "x", "t"]);
        assert_eq!(e.files.as_ref().unwrap().entries.len(), 1, "/ narrows");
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
        let fm = FileManager::new(root.clone(), Some("wide.png"), Look::default(), Some(Arc::new(move || w.store(true, std::sync::atomic::Ordering::SeqCst)))).unwrap();
        let Preview::Image(cell) = &fm.preview else { panic!("not an image preview: {:?}", fm.preview) };
        let t = std::time::Instant::now();
        while (cell.get().is_none() || !woke.load(std::sync::atomic::Ordering::SeqCst)) && t.elapsed() < std::time::Duration::from_secs(5) {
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
        let mut fm = FileManager::new(root.clone(), Some("a.txt"), Look::default(), None).unwrap();
        let names: Vec<_> = fm.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["b_dir", "a.txt", "bin"], "directories first, no dotfiles");
        assert_eq!(fm.preview, Preview::Text(vec!["one".into(), "two".into()]));
        assert_eq!(fm.parent_sel.map(|i| fm.parent[i].name.clone()), root.file_name().map(|n| n.to_string_lossy().into_owned()));
        fm.step(1);
        assert_eq!(fm.preview, Preview::Note("binary, 3 bytes".into()));
        fm.step(-5);
        assert!(matches!(&fm.preview, Preview::Dir(v) if v.len() == 1 && v[0].name == "inner" && v[0].dir), "{:?}", fm.preview);
        fm.go(root.join("b_dir"), None).unwrap();
        assert_eq!(fm.preview, Preview::Note("empty".into()));
        fm.go(root.clone(), Some("b_dir")).unwrap();
        fm.hidden = true;
        fm.load(None).unwrap();
        assert_eq!(fm.entries.len(), 4);
        std::fs::remove_dir_all(root).unwrap();
    }
}
