//! The palette buffer type (spec 3.1, 3.2): an input line over a fuzzy-filtered list, with
//! ordinary keys and no modes. Commands, themes, file open and the `:` command line all use it.
//! With locations it is the picker (M5, decision 0007): diagnostics, references, files, grep,
//! recent files and buffers, each row pointing at a file, line and column.

use std::path::{Path, PathBuf};

use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{CaseMatching, Normalization, Pattern},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Commands,
    Themes,
    /// Lists the directory typed so far and filters it by the rest of the input.
    Open,
    /// The `:` command line: no list.
    Ex,
    /// The `/` and `?` search prompts: no list.
    Search,
    SearchBack,
    /// The new name for `lsp.rename`: no list.
    Rename,
    CodeActions,
    /// The completion menu's filter (not shown as a palette).
    Completion,
    /// Pickers: rows with locations. These two take no typing (j/k move, e/w/i/h filter).
    Diagnostics,
    /// References, or the several results of a go to; named by what they are.
    Locations(&'static str),
    /// `lsp.symbols`: what the file defines, in its order, indented by what it is in.
    Symbols,
    /// Files under the working directory (`rg --files`), fuzzy-filtered.
    Files,
    /// `rg` over the working directory, run again as the input changes: not fuzzy-filtered.
    Grep,
    Recent,
    Buffers,
    /// File manager prompts: a new entry's name, the selected entry's new name.
    FileNew,
    FileRename,
    /// `files.git_move`: where to, from the folder shown.
    FileGitMove,
    /// What editing names (names.rs) will do, a row each: y or n.
    FileNames,
    /// The file manager's searches (find.rs): names by `fd`'s regex, or fuzzily by `fzf`; the
    /// folders `zoxide` knows; a path typed, its folders listed as for Repo.
    FilesFind,
    FilesJump,
    FilesVisited,
    FilesGo,
    /// `git.status` away from a repository: the path of one, its folders listed as for Open, with
    /// `./` (the folder typed so far) first when that is in a repository.
    Repo,
    /// Projects (project.rs): the path of one not listed, as for Repo; the ones opened before;
    /// `project.new`'s question, name and path (Tab completes folders, Enter takes the path as
    /// typed); the question whether a file's repository is to be the project.
    Project,
    Projects,
    NewProject,
    ProjectName,
    ProjectPath,
    UseProject,
    /// `history.clear`'s question, and once more to be sure (true).
    ClearHistory(bool),
    /// The git buffer's new branch name: no list.
    Branch,
    /// A push without a remote: the URL of one to add, no list.
    Remote,
    /// `git.submodule_add`'s prompts, by what they ask: no list.
    Submodule(&'static str),
    /// The debugger's prompts (debug.rs), by what they ask: no list.
    Debug(&'static str),
    /// Which agent to start (ai.rs).
    Agent,
    /// `build.switch_dir`: the project's configured Meson directories.
    BuildDir,
    /// A new one's name: no list.
    BuildName,
    /// The bindings in effect (`help.keymap`): titles, their keys dimmed; no typing, `q` closes.
    Keymap,
    /// `help.about`: version, commit, build date; keys like Keymap's.
    About,
    /// `compile.run`: the compile command, filled in for editing.
    Compile,
    /// A script's list (`prowl.palette.open`): Enter gives it the row.
    List,
    /// `plugin.list`: the plugins, on or off; Enter switches one.
    Plugins,
    /// Offline docs (docs.rs): the entries to open, the sets to download, those to remove.
    Docs,
    DocsDownload,
    DocsRemove,
    /// Man pages (man.rs): `name(section)`, what the section holds on the right.
    Man,
    /// The color picker (color.rs): a row per channel, `h l` change it, Enter inserts.
    Color,
}

/// Where a picker row points: file, line and char column (from 0), the diagnostic severity
/// (1 error .. 4 hint, 0 none), and the dim file and `line:col` shown on the row.
#[derive(Clone, Debug, PartialEq)]
pub struct Loc {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
    pub sev: u8,
    pub file: String,
    pub pos: String,
}

impl Loc {
    pub fn new(path: PathBuf, line: usize, col: usize, sev: u8) -> Self {
        Self { file: display(&path), pos: format!("{}:{}", line + 1, col + 1), path, line, col, sev }
    }

    /// A whole file: the row's text already names it.
    pub fn file(path: PathBuf) -> Self {
        Self { path, line: 0, col: 0, sev: 0, file: String::new(), pos: String::new() }
    }
}

/// A path as rows show it: relative to the working directory when under it, else with `~`.
pub fn display(path: &Path) -> String {
    let cwd = std::env::current_dir().ok();
    match cwd.as_deref().and_then(|c| path.strip_prefix(c).ok()) {
        Some(rel) => rel.display().to_string(),
        None => tilde(path),
    }
}

/// A path with the home directory as `~`.
pub fn tilde(path: &Path) -> String {
    match std::env::var_os("HOME").and_then(|h| path.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rel) if rel.as_os_str().is_empty() => "~".into(),
        Some(rel) => format!("~/{}", rel.display()),
        None => path.display().to_string(),
    }
}

pub struct Palette {
    pub kind: Kind,
    pub input: String,
    items: Vec<String>,
    /// Kind::Commands: each item's command name (items are titles, titles.rs); typing matches
    /// either, the name is what runs, the selected row's is shown under the list. Kind::Keymap: each item's keys.
    pub ids: Vec<String>,
    /// Kind::Commands: the keys that run each item.
    pub keys: Vec<String>,
    /// Kind::Keymap: `/` was pressed, so typing goes to the filter until Enter or Esc.
    /// Chars after the caret in `input` (0: at its end, where replacing the input leaves it).
    pub back: usize,
    /// Kind::Color: the color being picked.
    pub pick: Option<crate::color::Pick>,
    /// Kind::Projects and BuildDir: each row's folder.
    pub roots: Vec<String>,
    /// Kind::List: the script it belongs to, and its name. A question: what it is about, and its text.
    pub list: (String, String),
    pub searching: bool,
    /// Item index and matched char positions, best match first.
    pub matches: Vec<(usize, Vec<u32>)>,
    pub selected: usize,
    matcher: Matcher,
    /// Kind::Open and Repo: the directory part of the input that `items` lists.
    listed: Option<String>,
    /// Pickers: each item's location (empty for the plain palette).
    pub locs: Vec<Loc>,
    /// Kind::Diagnostics: the severity shown (0: all), whether the list is the project's (else
    /// the buffer's), and the count of each severity (index 0: all).
    pub severity: u8,
    pub project: bool,
    pub counts: [usize; 5],
    /// Whether the server has a quick fix for an item, for those asked, and the request on its way.
    pub(crate) fixes: std::collections::HashMap<usize, bool>,
    pub(crate) fix_asked: Option<(u64, usize)>,
    /// Lines around the selected row's location, the item they are for, and which one is its
    /// line (None: a whole file, from its start).
    pub preview: Vec<String>,
    pub preview_of: Option<usize>,
    pub preview_line: Option<usize>,
    /// The preview's syntax colors (when its file has a language).
    pub preview_hl: Option<crate::syntax::Highlighted>,
    /// Key hints for the bottom row, from the keymap (filled by the editor).
    pub hints: Vec<crate::keymap::Hint>,
    /// The `:`, `/` and `?` prompts: what their pattern matches so far ("3 of 12").
    pub note: String,
    /// The `rg` run filling Files or Grep; dropping the palette stops it.
    pub job: Option<crate::find::Job>,
    /// Where Grep, FilesFind and FilesJump search (empty: the working directory), dotfiles too or
    /// not, and whether the rows are still the last search's.
    pub dir: PathBuf,
    pub hidden: bool,
    pub stale: bool,
    /// Kind::Ex: where the word being completed starts in the input (what filters the items).
    pub skip: usize,
    pub poke: crate::poke::Poke,
}

/// The entries of directory `dir` as typed (`""`: the working directory), folders ending in `/`, sorted.
pub fn list_dir(dir: &str) -> Vec<String> {
    let path = if dir.is_empty() { PathBuf::from(".") } else { expand(dir) };
    let mut items: Vec<String> = std::fs::read_dir(path).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned() + if e.path().is_dir() { "/" } else { "" }).collect()).unwrap_or_default();
    items.sort_by(|a, b| a.trim_end_matches('/').cmp(b.trim_end_matches('/'))); // `prowl/` before `prowl-git-test/`
    items
}

/// `~/x` to `$HOME/x`; anything else as typed (relative to the working directory).
pub fn expand(path: &str) -> PathBuf {
    match (path.strip_prefix("~/").or((path == "~").then_some("")), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

/// Where the last word of `s` starts, as Emacs's M-DEL sees it: past what is no letter or digit,
/// then past the word (`~/dev/prowl/` leaves `~/dev/`).
pub fn last_word(s: &str) -> usize {
    s.trim_end_matches(|c: char| !c.is_alphanumeric()).trim_end_matches(char::is_alphanumeric).len()
}

/// What `row` has after `typed`, which it starts with in any case; None when it does not, or has nothing more.
fn rest<'a>(row: &'a str, typed: &str) -> Option<&'a str> {
    let mut left = row.chars();
    let starts = typed.chars().all(|t| left.next().is_some_and(|r| r.to_lowercase().eq(t.to_lowercase())));
    (starts && !left.as_str().is_empty()).then_some(left.as_str())
}

impl Palette {
    pub fn new(kind: Kind, items: Vec<String>, input: String) -> Self {
        let config = if matches!(kind, Kind::Open | Kind::Repo | Kind::Project | Kind::FilesGo | Kind::FilesVisited) { Config::DEFAULT.match_paths() } else { Config::DEFAULT };
        let mut p = Self {
            kind,
            input,
            items,
            ids: Vec::new(),
            keys: Vec::new(),
            searching: false,
            matches: Vec::new(),
            selected: 0,
            matcher: Matcher::new(config),
            listed: None,
            locs: Vec::new(),
            severity: 0,
            project: false,
            counts: [0; 5],
            preview: Vec::new(),
            preview_of: None,
            preview_line: None,
            preview_hl: None,
            hints: Vec::new(),
            fixes: Default::default(),
            fix_asked: None,
            note: String::new(),
            job: None,
            dir: PathBuf::new(),
            hidden: false,
            stale: false,
            skip: 0,
            poke: Default::default(),
            pick: None,
            roots: Vec::new(),
            list: Default::default(),
            back: 0,
        };
        p.refresh();
        p
    }

    /// A picker: `rows` are (text, location).
    pub fn picker(kind: Kind, rows: Vec<(String, Loc)>) -> Self {
        let mut p = Self::new(kind, Vec::new(), String::new());
        p.extend(rows);
        p
    }

    /// Adds rows (a job's results), keeping the selection where it was.
    pub fn extend(&mut self, rows: Vec<(String, Loc)>) {
        for (text, loc) in rows {
            self.counts[0] += 1;
            self.counts[loc.sev.min(4) as usize] += (loc.sev > 0) as usize;
            self.items.push(text);
            self.locs.push(loc);
        }
        let sel = self.selected;
        self.refresh();
        self.selected = sel.min(self.matches.len().saturating_sub(1));
    }

    /// Drops every row (a new grep).
    pub fn clear(&mut self) {
        self.items.clear();
        self.locs.clear();
        self.counts = [0; 5];
        self.preview_of = None; // the next search's rows reuse the indices
        self.refresh();
    }

    /// Shown as the picker (header, rows with locations, preview, key hints), not the plain palette.
    pub fn is_picker(&self) -> bool {
        matches!(self.kind, Kind::Diagnostics | Kind::Locations(_) | Kind::Symbols | Kind::Files | Kind::Grep | Kind::Recent | Kind::Buffers | Kind::FilesFind | Kind::FilesJump | Kind::FilesVisited)
    }

    /// Shows the code around the selected row beside the rows.
    pub fn previews(&self) -> bool {
        matches!(self.kind, Kind::Locations(_) | Kind::Symbols | Kind::Files | Kind::Grep | Kind::Recent | Kind::FilesFind | Kind::FilesJump)
    }

    /// The first row is at the bottom, next to the input; not in lists with an order of their own.
    pub fn rises(&self) -> bool {
        !matches!(self.kind, Kind::Symbols | Kind::Keymap | Kind::About | Kind::Color | Kind::FileNames)
    }

    /// Nothing is written before the input: what the list is stands at the right (`about_row`).
    pub fn titled(&self) -> bool {
        self.typed() && (self.is_picker() || matches!(self.kind, Kind::Commands | Kind::Themes | Kind::Open | Kind::CodeActions | Kind::FilesGo | Kind::Projects | Kind::Agent | Kind::BuildDir | Kind::Docs | Kind::DocsDownload | Kind::DocsRemove | Kind::Man))
    }

    /// The selected command's name, or the file the selected row is in; else what the list is.
    pub fn about_row(&self) -> &str {
        match self.kind {
            Kind::Commands => self.selected_id().unwrap_or(self.prompt()),
            Kind::Grep => self.selected_loc().map_or(self.prompt(), |l| &l.file),
            _ if self.titled() => self.prompt(),
            _ => "",
        }
    }

    /// What item `i` shows at the right: its keys, its place.
    pub fn aside(&self, i: usize) -> String {
        let Some(l) = self.locs.get(i) else {
            return if self.kind == Kind::Commands { &self.keys } else { &self.ids }.get(i).cloned().unwrap_or_default();
        };
        let name = l.file.rsplit('/').next().unwrap_or_default();
        match self.kind {
            Kind::Diagnostics if !self.project => l.pos.clone(),
            Kind::Buffers => l.file.rsplit_once('/').map_or(String::new(), |f| f.0.into()),
            Kind::Diagnostics | Kind::Grep | Kind::Locations(_) => format!("{name}:{}", l.line + 1),
            _ => format!("{}  {}", l.file, l.pos).trim().into(),
        }
    }

    /// Typed text goes to the input (else keys are commands only).
    pub fn typed(&self) -> bool {
        match self.kind {
            Kind::Diagnostics | Kind::Locations(_) => false,
            Kind::Keymap | Kind::About => self.searching,
            Kind::Color | Kind::NewProject | Kind::UseProject | Kind::FileNames | Kind::ClearHistory(_) => false,
            _ => true,
        }
    }

    /// The selected row's location.
    /// The selected problem has a quick fix.
    pub fn fixable(&self) -> bool {
        self.matches.get(self.selected).is_some_and(|m| self.fixes.get(&m.0) == Some(&true))
    }

    pub fn selected_loc(&self) -> Option<&Loc> {
        self.matches.get(self.selected).and_then(|(i, _)| self.locs.get(*i))
    }

    pub fn prompt(&self) -> &str {
        match self.kind {
            Kind::Commands => "command",
            Kind::Themes => "theme",
            Kind::Open => "open",
            Kind::Ex => ":",
            Kind::Search => "/",
            Kind::SearchBack => "?",
            Kind::Rename => "rename to",
            Kind::CodeActions => "code action",
            Kind::Completion => "",
            Kind::Diagnostics => "Problems",
            Kind::Locations(what) => what,
            Kind::Symbols => "symbols",
            Kind::Files => "files",
            Kind::Grep => "grep",
            Kind::FilesFind => "find",
            Kind::FilesJump => "jump to",
            Kind::FilesVisited => "visited",
            Kind::FilesGo => "go to",
            Kind::Recent => "recent",
            Kind::Buffers => "buffers",
            Kind::FileNew => "new (end with / for a folder)",
            Kind::FileRename => "rename to",
            Kind::FileGitMove => "git mv to",
            Kind::Repo => "git repository",
            Kind::Project => "open project",
            Kind::Projects => "projects",
            Kind::NewProject | Kind::UseProject | Kind::FileNames | Kind::ClearHistory(_) => &self.list.1,
            Kind::ProjectName => "project name",
            Kind::ProjectPath => "project path",
            Kind::Branch => "new branch",
            Kind::Remote => "no remote yet, add one (URL)",
            Kind::Agent => "agent",
            Kind::BuildDir => "build directory",
            Kind::BuildName => "configuration name (empty: build)",
            Kind::Debug(what) | Kind::Submodule(what) => what,
            Kind::Keymap if self.searching => "keymap /",
            Kind::Keymap => "keymap",
            Kind::About if self.items[0] == crate::poke::ROWS[0].0 => "about prowl os",
            Kind::About => "about prowl",
            Kind::Color => "color",
            Kind::List => &self.list.1,
            Kind::Plugins => "plugins · Enter switches",
            Kind::Compile => "compile command",
            Kind::Docs => "docs",
            Kind::DocsDownload => "download docs",
            Kind::DocsRemove => "remove docs",
            Kind::Man => "man page",
        }
    }

    /// There are no rows to filter.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn item(&self, i: usize) -> &str {
        &self.items[i]
    }

    /// The command palette, items titled (titles.rs): the `recent` ones first, most recent first,
    /// then the rest sorted by title.
    pub fn commands<'a>(names: impl Iterator<Item = &'a str>, recent: &[String]) -> Self {
        let mut rows: Vec<_> = names.map(|n| (recent.iter().rev().position(|r| r == n).unwrap_or(usize::MAX), crate::titles::title(n).into_owned(), n.to_string())).collect();
        rows.sort();
        let (items, ids) = rows.into_iter().map(|(_, t, n)| (t, n)).unzip();
        let mut p = Self::new(Kind::Commands, items, String::new());
        p.ids = ids;
        p.refresh();
        p
    }

    /// New items (Kind::Ex: what Tab completes), filtered by the input.
    pub fn set_items(&mut self, items: Vec<String>) {
        self.items = items;
        self.refresh();
    }

    /// The selected command's name (Kind::Commands), else the selected item.
    pub fn selected_id(&self) -> Option<&str> {
        let i = self.matches.get(self.selected)?.0;
        Some(self.ids.get(i).unwrap_or(&self.items[i]))
    }

    /// `help.keymap`: (keys, command) rows as titled rows, by title then keys.
    pub fn keymap(bindings: Vec<(String, String)>) -> Self {
        let mut rows: Vec<_> = bindings.into_iter().map(|(keys, cmd)| (crate::titles::title(&cmd).into_owned(), keys)).collect();
        rows.sort();
        let (items, ids) = rows.into_iter().unzip();
        let mut p = Self::new(Kind::Keymap, items, String::new());
        p.ids = ids;
        p.refresh();
        p
    }

    /// Byte index of the caret in `input`.
    pub fn caret(&self) -> usize {
        let n = self.input.chars().count();
        self.input.char_indices().nth(n - self.back.min(n)).map_or(self.input.len(), |(i, _)| i)
    }

    /// Types `t` at the caret.
    pub fn type_text(&mut self, t: &str) {
        let at = self.caret();
        self.input.insert_str(at, t);
    }

    /// Deletes the char before the caret; false when there is none.
    pub fn backspace(&mut self) -> bool {
        let at = self.caret();
        let Some(c) = self.input[..at].chars().next_back() else { return false };
        self.input.remove(at - c.len_utf8());
        true
    }

    /// Deletes the word before the caret.
    pub fn delete_word(&mut self) {
        let at = self.caret();
        self.input.replace_range(last_word(&self.input[..at])..at, "");
    }

    /// Deletes to the end of the word after the caret.
    pub fn delete_word_forward(&mut self) {
        let at = self.caret();
        self.move_word(true);
        let end = self.caret();
        self.input.replace_range(at..end, "");
    }

    /// Moves the caret a char left (`-1`) or right (`1`) within the input.
    pub fn move_caret(&mut self, by: isize) {
        self.back = self.back.saturating_add_signed(-by).min(self.input.chars().count());
    }

    /// Moves the caret to the start of the word before it, or past the end of the word after it
    /// (a word: letters, digits and `_`, or a run of other non-space chars, as in Vim's `b`/`e`).
    pub fn move_word(&mut self, right: bool) {
        let chars: Vec<char> = self.input.chars().collect();
        let n = chars.len();
        let class = |c: char| if c.is_whitespace() { 0 } else if c.is_alphanumeric() || c == '_' { 1 } else { 2 };
        let mut i = n - self.back.min(n);
        if right {
            while i < n && class(chars[i]) == 0 {
                i += 1;
            }
            let k = chars.get(i).map(|&c| class(c));
            while i < n && Some(class(chars[i])) == k {
                i += 1;
            }
        } else {
            while i > 0 && class(chars[i - 1]) == 0 {
                i -= 1;
            }
            let k = i.checked_sub(1).map(|j| class(chars[j]));
            while i > 0 && Some(class(chars[i - 1])) == k {
                i -= 1;
            }
        }
        self.back = n - i;
    }

    /// The color picker, opened on `pick`.
    pub fn color(pick: crate::color::Pick) -> Self {
        let mut p = Self::new(Kind::Color, crate::color::CHANNELS.map(String::from).to_vec(), String::new());
        p.pick = Some(pick);
        p.color_rows();
        p
    }

    /// Kind::Color: the rows' values after the color changed.
    pub fn color_rows(&mut self) {
        if let Some(c) = &self.pick {
            self.ids = (0..crate::color::CHANNELS.len()).map(|i| c.value(i)).collect();
        }
    }

    /// What `help.about` shows: labels, their values dimmed on the right.
    pub fn about(again: bool) -> Self {
        let own = [("Version", env!("CARGO_PKG_VERSION")), ("Branch", env!("PROWL_BRANCH")), ("Commit", env!("PROWL_COMMIT")), ("Built", env!("PROWL_BUILT"))];
        let rows: &[(&str, &str)] = if again { &crate::poke::ROWS } else { &own };
        let mut p = Self::new(Kind::About, rows.iter().map(|r| r.0.to_string()).collect(), String::new());
        p.ids = rows.iter().map(|r| r.1.to_string()).collect();
        p.refresh();
        p
    }

    /// Item `i` is the build date of `help.about`.
    pub fn dated(&self, i: usize) -> bool {
        self.kind == Kind::About && self.items[i] == "Built"
    }

    pub fn selected_item(&self) -> Option<&str> {
        self.matches.get(self.selected).map(|(i, _)| self.items[*i].as_str())
    }

    /// Kind::Open and Repo: the input up to and including its last '/'.
    pub fn dir_part(&self) -> &str {
        &self.input[..self.input.rfind('/').map_or(0, |i| i + 1)]
    }

    /// Kind::Repo and Project: the path picked, and whether it is a folder of the list (else the
    /// one typed so far, or a typed path that is not listed).
    pub fn picked_folder(&self) -> (String, bool) {
        match self.selected_item() {
            Some("./") => (self.dir_part().to_string(), false),
            Some(d) => (format!("{}{d}", self.dir_part()), true),
            None => (self.input.clone(), false),
        }
    }

    /// The selected row when it starts with what is typed, and the part still missing.
    fn suggested(&self) -> Option<(&str, &str)> {
        let typed = self.input.get(self.skip..).filter(|t| !t.is_empty() && self.back == 0 && self.suggests())?;
        let i = self.matches.get(self.selected)?.0;
        // A command by its title, else by its name.
        [Some(&self.items[i]), self.ids.get(i)].into_iter().flatten().find_map(|row| Some((row.as_str(), rest(row, typed)?)))
    }

    /// Whether this list suggests the rest of what is typed, rows that start with it first.
    fn suggests(&self) -> bool {
        !self.is_picker() && !matches!(self.kind, Kind::Keymap | Kind::About | Kind::Completion | Kind::Docs)
    }

    /// What the selected row adds to the typed text, drawn dimmed after the caret: `nfig (init.lua)`
    /// for `Open co`, `owl/` for `~/dev/pr`.
    pub fn suggestion(&self) -> Option<&str> {
        self.suggested().map(|s| s.1)
    }

    /// Takes the suggestion, written as its row is; false when there is none.
    fn complete(&mut self) -> bool {
        let Some(row) = self.suggested().map(|s| s.0.to_string()) else { return false };
        self.input.truncate(self.skip);
        self.input.push_str(&row);
        self.refresh();
        true
    }

    /// Tab: takes the suggestion, else moves to the next row.
    pub fn complete_or_step(&mut self) {
        if !self.complete() {
            self.step(true);
        }
    }

    /// Moves the selection a row down (or up) as they are drawn.
    pub fn move_row(&mut self, down: bool) {
        self.step(down != self.rises());
    }

    pub fn step(&mut self, forward: bool) {
        let n = self.matches.len().max(1);
        self.selected = if forward { (self.selected + 1) % n } else { (self.selected + n - 1) % n };
    }

    /// Re-filters after the input changed.
    pub fn refresh(&mut self) {
        let mut needle = self.input.as_str();
        if matches!(self.kind, Kind::Open | Kind::Repo | Kind::Project | Kind::ProjectPath | Kind::FilesGo) {
            let dir = self.dir_part().to_string();
            needle = &self.input[dir.len()..];
            if self.listed.as_deref() != Some(&dir) {
                self.items = list_dir(&dir);
                if self.kind != Kind::Open {
                    self.items.retain(|i| i.ends_with('/') && i != ".git/");
                }
                if self.kind == Kind::FilesGo {
                    self.items.insert(0, "./".into());
                }
                if matches!(self.kind, Kind::Repo | Kind::Project) {
                    let here = std::fs::canonicalize(if dir.is_empty() { PathBuf::from(".") } else { expand(&dir) });
                    if here.is_ok_and(|d| d.ancestors().any(|a| a.join(".git").exists())) {
                        self.items.insert(0, "./".into());
                    }
                }
                self.skip = dir.len();
                self.listed = Some(dir);
            }
        }
        self.matches.clear();
        self.selected = 0;
        if matches!(self.kind, Kind::Ex | Kind::ProjectPath) {
            // By prefix, as Vim completes: `wq` is `wq`, not `window.equalize`.
            let needle = self.input.get(self.skip..).unwrap_or_default();
            let n = needle.chars().count() as u32;
            self.matches.extend(self.items.iter().enumerate().filter(|(_, s)| s.starts_with(needle)).map(|(i, _)| (i, (0..n).collect())));
            return;
        }
        let sev = self.severity;
        let keep = |i: usize| sev == 0 || self.locs.get(i).is_some_and(|l| l.sev == sev);
        // Grep's input is rg's pattern, not a filter; so is fd's once its rows are there.
        if needle.is_empty() || self.kind == Kind::Grep || (self.kind == Kind::FilesFind && !self.stale) {
            self.matches.extend((0..self.items.len()).filter(|&i| keep(i)).map(|i| (i, Vec::new())));
            return;
        }
        let pattern = Pattern::parse(needle, CaseMatching::Smart, Normalization::Smart);
        let mut buf = Vec::new();
        if self.kind == Kind::FilesJump && !self.stale {
            // fzf chose and ordered them: only what to light is found here.
            for (i, item) in self.items.iter().enumerate() {
                let mut idx = Vec::new();
                pattern.indices(Utf32Str::new(item, &mut buf), &mut self.matcher, &mut idx);
                idx.sort_unstable();
                idx.dedup();
                self.matches.push((i, idx));
            }
            return;
        }
        let mut scored = Vec::new();
        for (i, item) in self.items.iter().enumerate().filter(|(i, _)| keep(*i)) {
            let mut idx = Vec::new();
            if let Some(score) = pattern.indices(Utf32Str::new(item, &mut buf), &mut self.matcher, &mut idx) {
                idx.sort_unstable();
                idx.dedup();
                scored.push((score, i, idx));
            } else if let Some(score) = self.ids.get(i).filter(|_| self.kind != Kind::Docs).and_then(|id| pattern.score(Utf32Str::new(id, &mut buf), &mut self.matcher)) {
                scored.push((score, i, Vec::new())); // matched the command name: nothing in the title to light
            }
        }
        if self.suggests() {
            // Rows that start with the typed text come first, so there is one to suggest.
            let typed = needle.to_lowercase();
            let starts = |i: usize| self.items[i].to_lowercase().starts_with(&typed);
            scored.sort_by_cached_key(|s| (!starts(s.1), std::cmp::Reverse(s.0), s.1));
        } else if self.kind == Kind::Docs {
            // Of equal matches the first set's (the buffer's language), then the shortest: `Vec::push`.
            scored.sort_by_cached_key(|s| (std::cmp::Reverse(s.0), self.ids.get(s.1) != self.ids.first(), self.items[s.1].len(), s.1));
        } else {
            scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        self.matches.extend(scored.into_iter().map(|(_, i, idx)| (i, idx)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_filters_and_ranks() {
        let items = ["buffer.save", "window.split_right", "editor.quit", "buffer.close"].map(String::from).to_vec();
        let mut p = Palette::new(Kind::Commands, items, String::new());
        assert_eq!(p.matches.len(), 4);
        p.input = "bsav".into();
        p.refresh();
        assert_eq!(p.selected_item(), Some("buffer.save"));
        assert_eq!(p.matches[0].1, vec![0, 7, 8, 9]);
        p.input = "zzz".into();
        p.refresh();
        assert_eq!(p.selected_item(), None);
    }

    #[test]
    fn commands_show_titles_and_match_names_too() {
        let names = ["buffer.save", "window.split_right", "files.open_here"];
        let p = Palette::commands(names.into_iter(), &["window.split_right".into(), "buffer.save".into()]);
        assert_eq!((0..3).map(|i| p.item(p.matches[i].0)).collect::<Vec<_>>(), ["Save File", "Split Window Right", "Open File Manager Here"], "recent ones first, the last used on top");
        let mut p = Palette::commands(names.into_iter(), &[]);
        assert_eq!((0..3).map(|i| p.item(p.matches[i].0)).collect::<Vec<_>>(), ["Open File Manager Here", "Save File", "Split Window Right"]);
        p.input = "save file".into();
        p.refresh();
        assert_eq!(p.selected_id(), Some("buffer.save"));
        p.input = "buffer.save".into();
        p.refresh();
        assert_eq!((p.selected_id(), p.matches[0].1.is_empty()), (Some("buffer.save"), true), "the old name still finds it");
    }

    #[test]
    fn picker_filters_by_severity_and_keeps_the_selection() {
        let row = |t: &str, sev| (t.to_string(), Loc::new(PathBuf::from("/x/a.rs"), 2, 4, sev));
        let mut p = Palette::picker(Kind::Diagnostics, vec![row("e1", 1), row("w1", 2), row("w2", 2)]);
        assert_eq!((p.counts, p.matches.len()), ([3, 1, 2, 0, 0], 3));
        assert_eq!(p.selected_loc().map(|l| l.pos.as_str()), Some("3:5"));
        p.severity = 2;
        p.refresh();
        assert_eq!(p.selected_item(), Some("w1"));
        p.step(true);
        p.extend(vec![row("w3", 2)]);
        assert_eq!((p.selected_item(), p.matches.len()), (Some("w2"), 3));
        p.preview_of = Some(0);
        p.clear();
        assert_eq!((p.preview_of, p.matches.len()), (None, 0), "a new search previews again");
    }

    #[test]
    fn down_goes_down_on_screen() {
        let list = || vec!["a".into(), "b".into(), "c".into()];
        let mut p = Palette::new(Kind::Themes, list(), String::new());
        p.move_row(false);
        assert_eq!(p.selected_item(), Some("b"), "the first row is the lowest");
        p.move_row(true);
        assert_eq!(p.selected_item(), Some("a"));
        let mut p = Palette::new(Kind::Keymap, list(), String::new());
        p.move_row(true);
        assert_eq!(p.selected_item(), Some("b"), "this one starts at the top");
    }

    #[test]
    fn suggests_the_rest_of_what_is_typed() {
        let mut p = Palette::commands(["config.open", "terminal.open", "dashboard.open"].into_iter(), &[]);
        let typed = |p: &mut Palette, t: &str| {
            p.input = t.into();
            p.refresh();
            p.suggestion().map(String::from)
        };
        assert_eq!(typed(&mut p, ""), None);
        assert_eq!(typed(&mut p, "open co").as_deref(), Some("nfig (init.lua)"));
        assert_eq!(typed(&mut p, "config.o").as_deref(), Some("pen"), "by its name");
        assert_eq!(typed(&mut p, "cnfg"), None, "only what continues the typed text");
        let mut docs = Palette::new(Kind::DocsDownload, vec!["C".into(), "C++".into()], "c".into());
        docs.refresh();
        assert_eq!(docs.selected_item(), Some("C"), "a whole name in another case");
        typed(&mut p, "open co");
        p.back = 1;
        assert_eq!(p.suggestion(), None, "the caret is not at the end");
        p.back = 0;
        p.complete_or_step();
        assert_eq!((p.input.as_str(), p.suggestion(), p.selected_id()), ("Open Config (init.lua)", None, Some("config.open")));
        typed(&mut p, "");
        p.complete_or_step();
        assert_eq!(p.selected, 1, "nothing suggested: the next row");

        let dir = std::env::temp_dir().join(format!("prowl-suggest-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("prowl/crates")).unwrap();
        std::fs::create_dir_all(dir.join("prowl-git-test")).unwrap();
        let mut p = Palette::new(Kind::Open, Vec::new(), format!("{}/pr", dir.display()));
        assert_eq!(p.suggestion(), Some("owl/"), "`prowl-git-test/` comes after it");
        p.complete_or_step();
        assert!(p.input.ends_with("/prowl/") && p.suggestion().is_none(), "{}", p.input);
        p.type_text("c");
        p.refresh();
        assert_eq!(p.suggestion(), Some("rates/"), "on into the folder");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn open_lists_the_typed_directory() {
        let dir = std::env::temp_dir().join(format!("prowl-pal-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("main.rs"), "").unwrap();
        let mut p = Palette::new(Kind::Open, Vec::new(), format!("{}/", dir.display()));
        assert_eq!((0..p.matches.len()).map(|i| p.item(p.matches[i].0)).collect::<Vec<_>>(), ["main.rs", "sub/"]);
        p.input.push_str("su");
        p.refresh();
        assert_eq!(p.selected_item(), Some("sub/"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
