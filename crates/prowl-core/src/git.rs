//! The git buffer (spec 3.4, decision 0008): a repository's status like lazygit's panels
//! (branch, files, branches, stashes, commits) beside the selected item's diff, staging files and
//! hunks on single keys, and the rest from magit-style key menus (`c`, then the menu's key).
//! Commit messages are typed in a text buffer (`COMMIT_EDITMSG`), as in magit. Everything runs
//! the `git` command in its machine formats.

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
};

use crate::{anim::Smooth, buffer::Buffer, editor::Editor, modal::Mode, palette::Palette};

/// A changed file: index and worktree status (`git status --porcelain`'s X and Y: `M`, `A`,
/// `D`, `R`, `?` untracked, ` ` unchanged) and its path in the repository.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub x: char,
    pub y: char,
    pub path: String,
}

/// The panels, in the order `h`/`l` move through them.
pub const FILES: usize = 0;
pub const BRANCHES: usize = 1;
pub const STASHES: usize = 2;
/// Skipped while the repository has none.
pub const SUBMODULES: usize = 3;
pub const COMMITS: usize = 4;

/// A submodule (`.gitmodules`' name, path and URL) and how it stands to what the index records.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Submodule {
    name: String,
    pub path: String,
    url: String,
    /// The commit it is on (the recorded one while it is missing), short.
    pub hash: String,
    /// Its folder has no repository: not downloaded.
    pub missing: bool,
    /// It is on another commit than the recorded one.
    pub other: bool,
    /// It has uncommitted changes or untracked files.
    pub changed: bool,
}

impl Submodule {
    pub fn state(&self) -> &'static str {
        match (self.missing, self.other, self.changed) {
            (true, ..) => "not downloaded",
            (_, true, true) => "other commit, changed",
            (_, true, _) => "other commit",
            (_, _, true) => "changed",
            _ => "up to date",
        }
    }
}

/// The submodules of the repository at `root`, by path.
fn submodules(root: &Path) -> Vec<Submodule> {
    if !root.join(".gitmodules").exists() {
        return Vec::new();
    }
    let mut list: Vec<Submodule> = Vec::new();
    let config = git(root, &["config", "-z", "-f", ".gitmodules", "--get-regexp", r"^submodule\..*\.(path|url)$"]).unwrap_or_default();
    for (key, value) in config.split('\0').filter_map(|e| e.split_once('\n')) {
        let Some((name, field)) = key.strip_prefix("submodule.").and_then(|k| k.rsplit_once('.')) else { continue };
        let i = list.iter().position(|s| s.name == name).unwrap_or_else(|| {
            list.push(Submodule { name: name.into(), ..Default::default() });
            list.len() - 1
        });
        *if field == "path" { &mut list[i].path } else { &mut list[i].url } = value.into();
    }
    list.retain(|s| !s.path.is_empty());
    let paths: Vec<String> = list.iter().map(|s| s.path.clone()).collect();
    let on = |args: &[&str]| git(root, &["--literal-pathspecs"].iter().chain(args).copied().chain(paths.iter().map(String::as_str)).collect::<Vec<_>>()).unwrap_or_default();
    // `160000 <hash> <stage>\t<path>`: those listed but not in the index are none.
    for e in on(&["ls-files", "-s", "-z", "--"]).split('\0') {
        let Some((info, path)) = e.split_once('\t') else { continue };
        if let (Some(hash), Some(s)) = (info.strip_prefix("160000 "), list.iter_mut().find(|s| s.path == path)) {
            s.hash = hash.chars().take(7).collect();
        }
    }
    list.retain(|s| !s.hash.is_empty());
    for s in &mut list {
        s.missing = !root.join(&s.path).join(".git").exists();
    }
    // `1 XY S<commit><modified><untracked> … <path>`; a renamed one has a score more, and its old path after it.
    let status = on(&["status", "--porcelain=v2", "-z", "--ignore-submodules=none", "--"]);
    let mut entries = status.split('\0');
    while let Some(e) = entries.next() {
        let n = match e.as_bytes().first() {
            Some(b'1') => 9,
            Some(b'2') => 10,
            Some(b'u') => 11,
            _ => continue,
        };
        if n == 10 {
            entries.next();
        }
        let f: Vec<&str> = e.splitn(n, ' ').collect();
        let Some(s) = list.iter_mut().find(|s| f.get(n - 1) == Some(&s.path.as_str()) && !s.missing) else { continue };
        (s.other, s.changed) = (f[2].contains('C'), f[2].contains(['M', 'U']));
        if s.other {
            s.hash = git(&root.join(&s.path), &["rev-parse", "--short=7", "HEAD"]).unwrap_or_default().trim().into();
        }
    }
    list.sort_by(|a, b| a.path.cmp(&b.path));
    list
}

pub struct Git {
    pub root: PathBuf,
    /// The branch (or `HEAD (no branch)`), and how it stands to its upstream.
    pub branch: String,
    pub upstream: String,
    pub files: Vec<File>,
    /// Branches (the current one marked), stashes (`stash@{0}`, subject) and the latest commits
    /// (short hash, subject).
    pub branches: Vec<(bool, String)>,
    pub stashes: Vec<(String, String)>,
    pub commits: Vec<(String, String)>,
    pub submodules: Vec<Submodule>,
    /// The panel with the focus, and the selected row of each.
    pub panel: usize,
    pub sel: [usize; 5],
    /// The selected item's diff (a file's without its header, which `header` keeps for hunk
    /// patches), its title and what it shows (`unstaged`, `staged`, `untracked`, `commit`, ...).
    pub diff: Vec<String>,
    header: Vec<String>,
    pub title: String,
    pub side: &'static str,
    /// Show a file's staged changes even while it has unstaged ones (`d t`).
    pub staged: bool,
    /// The selected hunk (counted among the diff's `@@` lines).
    pub hunk: usize,
    /// Line selection inside the hunk (`v`): anchor and cursor, as indices in `diff`; the hunk
    /// keys then act on those lines only.
    pub lines: Option<(usize, usize)>,
    /// A rebase stopped halfway (conflicts, `edit`): the status panel says so.
    pub rebasing: bool,
    git_dir: PathBuf,
    /// A push, pull or fetch running on a thread: what it is, and where its result comes.
    pub job: Option<(&'static str, mpsc::Receiver<Result<String, String>>)>,
    /// Diff scroll (points), content and pane height, a line's height (set by the UI), fade in.
    pub scroll: Smooth,
    pub height: f32,
    pub page: f32,
    pub line: f32,
    pub fade: Smooth,
    /// Each panel's selected and first shown row, easing to their places (the UI's).
    pub glide: [[Smooth; 2]; 5],
    /// How far each panel is unfolded (the UI's).
    pub open: [Smooth; 5],
}

/// A commit message (or rebase todo) buffer: the repository, and what `git commit` gets besides
/// the message (for a todo: the rebase's base).
#[derive(Clone, Debug)]
pub struct Message {
    pub root: PathBuf,
    pub args: Vec<String>,
    pub rebase: bool,
}

/// Runs `git` in `root` (with `input` on its stdin); its output, or its error message.
fn git_in(root: &Path, args: &[&str], input: Option<&str>) -> Result<String, String> {
    let mut c = Command::new("git");
    c.arg("-C").arg(root).args(args).env("GIT_TERMINAL_PROMPT", "0").stdout(Stdio::piped()).stderr(Stdio::piped());
    // Git takes submodules from a local path only when told to: the tests have no other remote.
    #[cfg(test)]
    c.envs([("GIT_CONFIG_COUNT", "1"), ("GIT_CONFIG_KEY_0", "protocol.file.allow"), ("GIT_CONFIG_VALUE_0", "always")]);
    c.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = c.spawn().map_err(|e| format!("git: {e}"))?;
    if let (Some(i), Some(mut w)) = (input, child.stdin.take()) {
        w.write_all(i.as_bytes()).map_err(|e| format!("git: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        // Past progress like `Cloning into …`.
        let why = err.lines().find(|l| l.starts_with("fatal: ") || l.starts_with("error: "));
        return Err(why.or_else(|| err.lines().find(|l| !l.trim().is_empty())).unwrap_or("git failed").trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub(crate) fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    git_in(root, args, None)
}

/// `git status --porcelain=v1 -b -z`: the branch line's branch and upstream state, then the files.
pub fn parse_status(out: &str) -> (String, String, Vec<File>) {
    let mut parts = out.split('\0');
    let head = parts.next().unwrap_or("").strip_prefix("## ").unwrap_or("");
    let (branch, upstream) = if let Some(b) = head.strip_prefix("No commits yet on ") {
        (b.to_string(), "no commits yet".to_string())
    } else {
        // `main...origin/main [ahead 1, behind 2]`, `main`, `HEAD (no branch)`
        let (refs, state) = head.split_once(" [").map_or((head, ""), |(r, s)| (r, s.trim_end_matches(']')));
        match refs.split_once("...") {
            Some((b, up)) if state.is_empty() => (b.to_string(), format!("up to date with {up}")),
            Some((b, up)) => (b.to_string(), format!("{state} · {up}")),
            None => (refs.to_string(), if refs.starts_with("HEAD") { "detached".into() } else { "no upstream".into() }),
        }
    };
    let mut files = Vec::new();
    while let Some(e) = parts.next() {
        let mut c = e.chars();
        let (Some(x), Some(y)) = (c.next(), c.next()) else { continue };
        if x == 'R' || x == 'C' {
            parts.next(); // the old path
        }
        files.push(File { x, y, path: e.get(3..).unwrap_or("").to_string() });
    }
    (branch, upstream, files)
}

/// The base for rebasing `hash` and what follows it: its parent, or `--root` for a first commit.
fn parent_or_root(root: &Path, hash: &str) -> String {
    let parent = format!("{hash}^");
    if git(root, &["rev-parse", "--verify", "-q", &parent]).is_ok() { parent } else { "--root".into() }
}

/// What `git.browse` shows on the remote's website.
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Repo,
    /// A file at a branch (or commit), with an optional line (from 1).
    File(String, String, Option<usize>),
    Commit(String),
    Branch(String),
}

/// The web address of `page` on the host of remote URL `remote` (`git@host:o/r.git`,
/// `ssh://git@host/o/r`, `https://host/o/r.git`): GitHub's paths, GitLab's `/-/` ones, Gitea's
/// (Codeberg) `src/branch`. None for a remote that is a local path.
pub fn browse_url(remote: &str, page: &Page) -> Option<String> {
    let r = remote.trim().trim_end_matches('/').trim_end_matches(".git");
    if r.starts_with("file://") {
        return None;
    }
    let (host, path) = if let Some(rest) = r.strip_prefix("https://").or_else(|| r.strip_prefix("http://")).or_else(|| r.strip_prefix("ssh://")).or_else(|| r.strip_prefix("git://")) {
        let rest = rest.rsplit_once('@').map_or(rest, |(_, h)| h); // user@ or user:token@
        rest.split_once('/')?
    } else {
        let (user_host, path) = r.split_once(':')?; // scp-like: git@host:owner/repo
        (user_host.rsplit_once('@').map_or(user_host, |(_, h)| h), path)
    };
    let host = host.split(':').next()?; // ssh://host:2222/…
    let base = format!("https://{host}/{path}");
    let (gitlab, gitea) = (host.contains("gitlab"), host.contains("codeberg") || host.contains("gitea"));
    Some(match page {
        Page::Repo => base,
        Page::File(rev, file, line) => {
            let at = line.map_or(String::new(), |l| format!("#L{l}"));
            match (gitlab, gitea) {
                (true, _) => format!("{base}/-/blob/{rev}/{file}{at}"),
                (_, true) => format!("{base}/src/branch/{rev}/{file}{at}"),
                _ => format!("{base}/blob/{rev}/{file}{at}"),
            }
        }
        Page::Commit(h) => format!("{base}{}/commit/{h}", if gitlab { "/-" } else { "" }),
        Page::Branch(b) => match (gitlab, gitea) {
            (true, _) => format!("{base}/-/tree/{b}"),
            (_, true) => format!("{base}/src/branch/{b}"),
            _ => format!("{base}/tree/{b}"),
        },
    })
}

/// Lines `a\0b`, split.
fn pairs(out: Result<String, String>) -> Vec<(String, String)> {
    out.unwrap_or_default().lines().filter_map(|l| l.split_once('\0').map(|(a, b)| (a.to_string(), b.to_string()))).collect()
}

/// Hunk `h` (its `@@` line first) cut down to the changes at `pick` (indices in `h`): the other
/// changes stay as they are, so an added line is left out and a removed one becomes context
/// (the other way round for a patch applied with `--reverse`). `git apply --recount` fixes the
/// `@@` counts.
fn cut_hunk(h: &[String], pick: std::ops::Range<usize>, reverse: bool) -> Vec<String> {
    let mut out = vec![h[0].clone()];
    let mut kept = true;
    for (i, l) in h.iter().enumerate().skip(1) {
        let on = pick.contains(&i);
        let line = match l.as_bytes().first() {
            Some(b'+') if !on && !reverse => None,
            Some(b'-') if !on && reverse => None,
            Some(b'+' | b'-') if !on => Some(format!(" {}", &l[1..])),
            Some(b'\\') => kept.then(|| l.clone()), // "\ No newline" goes with the line before it
            _ => Some(l.clone()),
        };
        if !l.starts_with('\\') {
            kept = line.is_some();
        }
        out.extend(line);
    }
    out
}

impl Git {
    pub fn new(root: PathBuf) -> Self {
        let git_dir = git(&root, &["rev-parse", "--absolute-git-dir"]).map(|d| PathBuf::from(d.trim_end())).unwrap_or_else(|_| root.join(".git"));
        let mut g = Self { root, branch: String::new(), upstream: String::new(), files: Vec::new(), branches: Vec::new(), stashes: Vec::new(), commits: Vec::new(), submodules: Vec::new(), panel: FILES, sel: [0; 5], diff: Vec::new(), header: Vec::new(), title: String::new(), side: "", staged: false, hunk: 0, lines: None, rebasing: false, git_dir: PathBuf::new(), job: None, scroll: Smooth::default(), height: 0.0, page: 0.0, line: 0.0, fade: Smooth::default(), glide: Default::default(), open: Default::default() };
        g.git_dir = git_dir;
        g.refresh();
        g
    }

    pub fn len(&self, panel: usize) -> usize {
        [self.files.len(), self.branches.len(), self.stashes.len(), self.submodules.len(), self.commits.len()][panel]
    }

    /// Reads the status, branches, stashes and commits again, keeping the selected file (and,
    /// when the diff still shows the same thing, its hunk and scroll).
    // shortcut: git runs on the UI thread (a few ms on ordinary repos); move it to a thread if a big repository makes keys lag.
    pub fn refresh(&mut self) {
        let keep = self.files.get(self.sel[FILES]).map(|f| f.path.clone());
        let status = git(&self.root, &["status", "--porcelain=v1", "-b", "-z", "--untracked-files=all"]).unwrap_or_default();
        (self.branch, self.upstream, self.files) = parse_status(&status);
        self.rebasing = self.git_dir.join("rebase-merge").exists() || self.git_dir.join("rebase-apply").exists();
        if self.rebasing {
            self.upstream = "rebase stopped: R c continues, R s skips, R a aborts".into();
        }
        self.branches = pairs(git(&self.root, &["branch", "--format=%(HEAD)%00%(refname:short)"])).into_iter().map(|(h, n)| (h == "*", n)).collect();
        self.stashes = pairs(git(&self.root, &["stash", "list", "--format=%gd%x00%s"]));
        self.commits = pairs(git(&self.root, &["log", "-n", "50", "--format=%h%x00%s"]));
        self.submodules = submodules(&self.root);
        if self.panel == SUBMODULES && self.submodules.is_empty() {
            self.panel = FILES;
        }
        self.sel[FILES] = keep.and_then(|k| self.files.iter().position(|f| f.path == k)).unwrap_or(self.sel[FILES]);
        for p in 0..self.sel.len() {
            self.sel[p] = self.sel[p].min(self.len(p).saturating_sub(1));
        }
        let (title, side, hunk, scroll) = (std::mem::take(&mut self.title), self.side, self.hunk, self.scroll);
        self.load_diff();
        if (self.title.as_str(), self.side) == (title.as_str(), side) {
            (self.hunk, self.scroll) = (hunk.min(self.hunks().saturating_sub(1)), scroll);
        }
    }

    /// The diff of the focused panel's selected item: a file's unstaged changes while it has any
    /// (unless `staged`), else its staged ones; a branch's log; a stash's or commit's patch.
    fn load_diff(&mut self) {
        (self.hunk, self.scroll, self.header, self.lines) = (0, Smooth::default(), Vec::new(), None);
        let i = self.sel[self.panel];
        let (title, side, out) = match self.panel {
            FILES => {
                let Some(f) = self.files.get(i) else {
                    (self.diff, self.title, self.side) = (Vec::new(), String::new(), "");
                    return;
                };
                let p = f.path.as_str();
                let (side, out) = match (f.x, f.y) {
                    // `--no-index` exits 1 when the files differ, which they do: read stdout regardless.
                    ('?', _) => ("untracked", Command::new("git").arg("-C").arg(&self.root).args(["diff", "--no-color", "--no-index", "--", "/dev/null", p]).stdin(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).map_err(|e| e.to_string())),
                    (x, y) if y == ' ' || (self.staged && x != ' ') => ("staged", git(&self.root, &["diff", "--no-color", "--cached", "--", p])),
                    _ => ("unstaged", git(&self.root, &["diff", "--no-color", "--", p])),
                };
                (p.to_string(), side, out)
            }
            BRANCHES => match self.branches.get(i) {
                Some((_, b)) => (b.clone(), "log", git(&self.root, &["log", "--no-color", "-n", "100", "--format=%h %s", b, "--"])),
                None => (String::new(), "", Ok(String::new())),
            },
            STASHES => match self.stashes.get(i) {
                Some((r, _)) => (r.clone(), "stash", git(&self.root, &["stash", "show", "-p", "--no-color", r])),
                None => (String::new(), "", Ok(String::new())),
            },
            SUBMODULES => match self.submodules.get(i) {
                Some(s) if s.missing => (s.path.clone(), s.state(), Ok(format!("{}\n\nm u downloads it.", s.url))),
                Some(s) => {
                    // Its commits since the recorded one and its changed files, else its log.
                    let dir = self.root.join(&s.path);
                    let moved = if s.other { git(&self.root, &["--literal-pathspecs", "diff", "--no-color", "--ignore-submodules=dirty", "--submodule=log", "--", &s.path]).unwrap_or_default() } else { String::new() };
                    let files = if s.changed { git(&dir, &["status", "--short"]).unwrap_or_default() } else { String::new() };
                    let parts: Vec<&str> = [moved.trim_end(), files.trim_end()].into_iter().filter(|p| !p.is_empty()).collect();
                    let out = if parts.is_empty() { git(&dir, &["log", "--no-color", "-n", "100", "--format=%h %s"]) } else { Ok(parts.join("\n\n")) };
                    (s.path.clone(), s.state(), out)
                }
                None => (String::new(), "", Ok(String::new())),
            },
            _ => match self.commits.get(i) {
                Some((h, _)) => (h.clone(), "commit", git(&self.root, &["show", "--no-color", h, "--"])),
                None => (String::new(), "", Ok(String::new())),
            },
        };
        (self.title, self.side) = (title, side);
        self.diff = match out {
            Ok(o) => o.lines().map(str::to_string).collect(),
            Err(e) => vec![e],
        };
        if self.panel == FILES {
            // The header (`diff --git`, `index`, `---`, `+++`) says what the title says; hunk patches need it.
            let n = self.diff.iter().position(|l| l.starts_with("@@") || l.starts_with("Binary")).unwrap_or(self.diff.len());
            self.header = self.diff.drain(..n).collect();
        }
    }

    pub fn hunks(&self) -> usize {
        self.diff.iter().filter(|l| l.starts_with("@@")).count()
    }

    /// The selected hunk's lines in `diff`.
    pub fn hunk_range(&self) -> Option<std::ops::Range<usize>> {
        let mut starts = self.diff.iter().enumerate().filter(|(_, l)| l.starts_with("@@")).map(|(i, _)| i);
        let a = starts.nth(self.hunk)?;
        Some(a..starts.next().unwrap_or(self.diff.len()))
    }

    /// The selected hunk (or its selected lines) as a patch `git apply --recount` takes;
    /// `reverse` when it will be applied with `--reverse`.
    fn patch(&self, reverse: bool) -> Option<String> {
        let r = self.hunk_range()?;
        let hunk = match self.lines {
            Some((a, b)) => cut_hunk(&self.diff[r.clone()], a.min(b) - r.start..a.max(b) + 1 - r.start, reverse),
            None => self.diff[r].to_vec(),
        };
        Some(self.header.iter().chain(&hunk).fold(String::new(), |s, l| s + l + "\n"))
    }

    /// `v`: starts (or ends) a line selection at the hunk's first change.
    fn toggle_lines(&mut self) {
        let Some(r) = self.hunk_range().filter(|_| self.panel == FILES) else { return };
        let first = (r.start + 1..r.end).find(|&i| self.diff[i].starts_with(['+', '-'])).unwrap_or(r.start + 1);
        self.lines = if self.lines.is_some() { None } else { Some((first, first)) };
    }

    /// Moves the line selection's cursor inside its hunk, keeping it in view.
    fn move_line(&mut self, by: isize) {
        let (Some((a, c)), Some(r)) = (self.lines, self.hunk_range()) else { return };
        let c = (c as isize + by).clamp(r.start as isize + 1, r.end as isize - 1) as usize;
        self.lines = Some((a, c));
        let (top, line) = (c as f32 * self.line, self.line);
        if top < self.scroll.target {
            self.scroll.target = top;
        } else if top + line > self.scroll.target + self.page {
            self.scroll.target = top + line - self.page;
        }
    }

    fn select(&mut self, by: isize) {
        if self.lines.is_some() {
            return self.move_line(by);
        }
        let n = self.len(self.panel);
        if n == 0 {
            return;
        }
        let i = (self.sel[self.panel] as isize + by).clamp(0, n as isize - 1) as usize;
        if i != self.sel[self.panel] {
            self.sel[self.panel] = i;
            self.load_diff();
        }
    }

    fn focus(&mut self, panel: usize) {
        if panel != self.panel {
            self.panel = panel;
            self.load_diff();
        }
    }

    fn step_panel(&mut self, by: usize) {
        let n = self.sel.len();
        let mut to = (self.panel + by) % n;
        if to == SUBMODULES && self.submodules.is_empty() {
            to = (to + by) % n;
        }
        self.focus(to);
    }

    /// The next (or previous) hunk, glided to the top of the diff.
    fn step_hunk(&mut self, by: isize) {
        let n = self.hunks();
        if n == 0 {
            return;
        }
        self.hunk = (self.hunk as isize + by).clamp(0, n as isize - 1) as usize;
        self.lines = None;
        let top = self.hunk_range().map_or(0, |r| r.start) as f32 * self.line;
        self.scroll.target = top.min((self.height - self.page).max(0.0));
    }

    fn scroll_by(&mut self, d: f32) {
        self.scroll.target = (self.scroll.target + d).clamp(0.0, (self.height - self.page).max(0.0));
    }
}

#[derive(Clone, Copy)]
enum Hunk {
    Stage,
    Unstage,
    Reset,
}

impl Editor {
    fn git(&mut self) -> Option<&mut Git> {
        let bi = self.view().buf;
        self.buffers[bi].git.as_deref_mut()
    }

    /// `git.browse`: the remote's web page (`origin`, else the first remote) for what is selected
    /// in the git buffer (file, branch, commit), or for the open file at the cursor's line.
    fn git_browse(&mut self) {
        let (root, page) = match self.buf().git.as_deref() {
            Some(g) => {
                let page = match g.panel {
                    FILES => g.files.get(g.sel[FILES]).map(|f| Page::File(g.branch.clone(), f.path.clone(), None)),
                    BRANCHES => g.branches.get(g.sel[BRANCHES]).map(|b| Page::Branch(b.1.clone())),
                    COMMITS => g.commits.get(g.sel[COMMITS]).map(|c| Page::Commit(c.0.clone())),
                    _ => None,
                };
                (g.root.clone(), page.unwrap_or(Page::Repo))
            }
            None => {
                let Some(path) = self.buf().path.as_deref().map(crate::lsp::abs) else { return self.message = "not a file in a repository".into() };
                let dir = path.parent().unwrap_or(Path::new("/"));
                let root = match git(dir, &["rev-parse", "--show-toplevel"]) {
                    Ok(r) => PathBuf::from(r.trim_end()),
                    Err(e) => return self.message = e,
                };
                let rev = git(&root, &["rev-parse", "--abbrev-ref", "HEAD"]).map(|r| r.trim().to_string()).unwrap_or_default();
                let rel = path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().into_owned();
                let line = self.buf().rope.char_to_line(self.view().sel.head) + 1;
                (root, Page::File(rev, rel, Some(line)))
            }
        };
        let remote = git(&root, &["remote"]).ok().and_then(|r| r.lines().find(|l| *l == "origin").or_else(|| r.lines().next()).map(String::from));
        let Some(remote) = remote else { return self.message = "no remote in this repository".into() };
        let url = git(&root, &["remote", "get-url", &remote]).ok().and_then(|u| browse_url(&u, &page));
        let Some(url) = url else { return self.message = format!("{remote}: not a web host") };
        self.message = match Command::new("xdg-open").arg(&url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            Ok(_) => format!("opening {url}"),
            Err(e) => format!("xdg-open: {e}"),
        };
    }

    /// The git buffer of the repository at `root`.
    fn git_buffer(&self, root: &Path) -> Option<usize> {
        self.buffers.iter().position(|b| b.git.as_ref().is_some_and(|g| g.root == root))
    }

    /// `git.status`: the git buffer of the repository around this file (else the working
    /// directory), opened in this pane, or shown (and read again) if it is open. Where there is no
    /// repository, it asks for one first.
    fn open_git(&mut self) {
        let start = self.git_start();
        if let Err(e) = self.open_repo(&start) {
            self.message = e;
            self.ask_repo(&start);
        }
    }

    /// `git.status_other`: asks for a repository, starting among this one's neighbours.
    fn open_git_other(&mut self) {
        let start = self.git_start();
        let root = git(&start, &["rev-parse", "--show-toplevel"]).map(|r| PathBuf::from(r.trim_end()));
        self.ask_repo(root.as_deref().ok().and_then(Path::parent).unwrap_or(&start));
    }

    /// Where the current repository is looked for: this file's folder, else the working directory.
    fn git_start(&self) -> PathBuf {
        self.buf().path.as_deref().and_then(Path::parent).map(Path::to_path_buf).or_else(|| std::env::current_dir().ok()).unwrap_or_default()
    }

    fn ask_repo(&mut self, dir: &Path) {
        let dir = crate::palette::tilde(&crate::lsp::abs(dir));
        self.palette = Some(Palette::new(crate::palette::Kind::Repo, Vec::new(), format!("{}/", dir.trim_end_matches('/'))));
    }

    /// Enter on a path: `./`, a repository or a typed path opens it, another folder is gone into.
    /// A path that is not in a repository says so and stays in the prompt.
    pub(crate) fn git_repo_accept(&mut self, p: &Palette) {
        let (typed, into) = p.picked_folder();
        let path = crate::palette::expand(if typed.is_empty() { "." } else { &typed });
        if !(into && !path.join(".git").exists()) {
            match self.open_repo(&path) {
                Ok(()) => return,
                Err(e) => self.message = e,
            }
        }
        self.palette = Some(Palette::new(crate::palette::Kind::Repo, Vec::new(), typed));
    }

    /// Shows the git buffer of the repository around `dir`.
    fn open_repo(&mut self, dir: &Path) -> Result<(), String> {
        let root = PathBuf::from(git(dir, &["rev-parse", "--show-toplevel"])?.trim_end());
        let i = match self.git_buffer(&root) {
            Some(i) => i,
            None => {
                let mut b = Buffer::new("", None);
                b.git = Some(Box::new(Git::new(root)));
                self.buffers.push(b);
                self.buffers.len() - 1
            }
        };
        self.show_buffer(i);
        self.message.clear();
        Ok(())
    }

    /// Runs `git args…` (with the selected file's path when `file`), then reads the status again.
    fn git_run(&mut self, args: &[&str], file: bool) {
        let Some(g) = self.git() else { return };
        let path = g.files.get(g.sel[FILES]).map(|f| f.path.clone());
        let mut args = args.to_vec();
        if file {
            let Some(p) = &path else { return };
            args.extend(["--", p.as_str()]);
        }
        let r = git(&g.root, &args);
        g.refresh();
        self.message = match r {
            Ok(out) => out.lines().next().unwrap_or("").to_string(),
            Err(e) => e,
        };
    }

    /// Runs `git args… item` with the focused-or-not `panel`'s selected item (a branch, stash or
    /// commit hash) after the `args` (`{}` in an arg is replaced by it instead).
    fn git_on(&mut self, panel: usize, args: &[&str]) {
        let Some(g) = self.git() else { return };
        let i = g.sel[panel];
        let item = match panel {
            BRANCHES => g.branches.get(i).map(|b| b.1.clone()),
            STASHES => g.stashes.get(i).map(|s| s.0.clone()),
            _ => g.commits.get(i).map(|c| c.0.clone()),
        };
        let Some(item) = item else { return self.message = ["", "no branch", "no stash", "", "no commit"][panel].into() };
        let args: Vec<String> = if args.iter().any(|a| a.contains("{}")) { args.iter().map(|a| a.replace("{}", &item)).collect() } else { args.iter().map(|a| a.to_string()).chain([item]).collect() };
        self.git_run(&args.iter().map(String::as_str).collect::<Vec<_>>(), false);
    }

    /// Stages, unstages or (asking first) throws away the selected hunk of the file's diff.
    fn git_hunk(&mut self, op: Hunk) {
        let Some(g) = self.git() else { return };
        let want = if let Hunk::Unstage = op { "staged" } else { "unstaged" };
        if g.panel != FILES || g.side != want {
            let shows = if g.panel == FILES { g.side } else { "no file" };
            return self.message = format!("the diff shows {shows} changes; this needs {want} ones (d t switches a file's side)");
        }
        let Some(patch) = g.patch(!matches!(op, Hunk::Stage)) else { return self.message = "no hunk".into() };
        let what = if g.lines.is_some() { "lines" } else { "hunk" };
        let root = g.root.clone();
        let args: &[&str] = match op {
            Hunk::Stage => &["apply", "--recount", "--cached"],
            Hunk::Unstage => &["apply", "--recount", "--cached", "--reverse"],
            Hunk::Reset => &["apply", "--recount", "--reverse"],
        };
        if let Hunk::Reset = op
            && !self.confirm("git.reset_hunk", format!("throw away the selected {what}? d r again to do it"))
        {
            return;
        }
        let r = git_in(&root, args, Some(&patch));
        let Some(g) = self.git() else { return };
        g.refresh();
        self.message = r.err().unwrap_or_else(|| format!("{what} {}", ["staged", "unstaged", "thrown away"][op as usize]));
    }

    /// Push, pull or fetch: `git args…` on a thread (it can wait on the network), the result
    /// shown when it ends. `{remote}` in an arg is the first remote.
    fn git_net(&mut self, what: &'static str, args: &'static [&'static str]) {
        self.git_job(what, move |root| {
            let remote = git(root, &["remote"]).ok().and_then(|r| r.lines().next().map(str::to_string));
            match (args.contains(&"{remote}"), remote) {
                (true, None) => Err("no remote".into()),
                (_, remote) => git(root, &args.iter().map(|a| if *a == "{remote}" { remote.as_deref().unwrap_or("") } else { a }).collect::<Vec<_>>()),
            }
        });
    }

    /// Pushes; without a remote it asks for one first.
    fn git_push(&mut self, args: &'static [&'static str]) {
        let Some(g) = self.git() else { return };
        if git(&g.root, &["remote"]).is_ok_and(|r| r.trim().is_empty()) {
            self.palette = Some(Palette::new(crate::palette::Kind::Remote, Vec::new(), String::new()));
            return;
        }
        self.git_net("push", args);
    }

    /// Enter in that prompt: adds the URL as `origin` when there is a repository to reach, and pushes
    /// the branch there, setting it as upstream.
    pub(crate) fn git_remote_add(&mut self, url: &str) {
        let url = url.trim().to_string();
        if url.is_empty() {
            return;
        }
        self.git_job("push", move |root| {
            git(root, &["ls-remote", "--", &url])?; // a mistyped one is not kept
            git(root, &["remote", "add", "--", "origin", &url])?;
            git(root, &["push", "-u", "origin", "HEAD"]).map_err(|e| format!("origin added, but {e}"))
        });
    }

    /// Runs `job` with the repository's root on a thread, one at a time; `git_poll` shows its result.
    fn git_job(&mut self, what: &'static str, job: impl FnOnce(&Path) -> Result<String, String> + Send + 'static) {
        let wake = self.lsp.wake.clone();
        let Some(g) = self.git() else { return };
        if let Some((running, _)) = &g.job {
            return self.message = format!("{running} is still running");
        }
        let root = g.root.clone();
        let (tx, rx) = mpsc::channel();
        g.job = Some((what, rx));
        std::thread::spawn(move || {
            let _ = tx.send(job(&root));
            if let Some(w) = wake {
                w();
            }
        });
        self.message = format!("{what}…");
    }

    /// Ends push, pull and fetch jobs that finished; true when one did. Run when a thread wakes the UI.
    pub fn git_poll(&mut self) -> bool {
        let mut done = None;
        for g in self.buffers.iter_mut().filter_map(|b| b.git.as_deref_mut()) {
            let Some((what, rx)) = &g.job else { continue };
            let r = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => continue,
                Err(mpsc::TryRecvError::Disconnected) => Err("stopped".into()),
            };
            done = Some(r.map_or_else(|e| format!("{what}: {e}"), |out| out.lines().next().filter(|l| !l.is_empty()).map_or(format!("{what}: done"), str::to_string)));
            g.job = None;
            g.refresh();
        }
        done.map(|m| self.message = m).is_some()
    }

    /// `c c`, `c a`, `c w`: a buffer for the commit message, as magit's: `.git/COMMIT_EDITMSG`
    /// with the last message when `last`, and comments saying what goes in. `C-c C-c` commits
    /// (`git commit` with `args`), `C-c C-k` aborts.
    fn git_message(&mut self, what: &str, args: &'static [&'static str], last: bool) {
        let Some(g) = self.git() else { return };
        let (root, git_dir) = (g.root.clone(), g.git_dir.clone());
        let staged: String = g.files.iter().filter(|f| f.x != ' ' && f.x != '?').map(|f| format!("#   {}  {}\n", f.x, f.path)).collect();
        if let Some(i) = self.buffers.iter().position(|b| b.commit.as_ref().is_some_and(|m| m.root == root)) {
            self.show_buffer(i);
            return self.message = "a commit message is open already: C-c C-c commits, C-c C-k aborts".into();
        }
        let path = git_dir.join("COMMIT_EDITMSG");
        let msg = if last { git(&root, &["log", "-1", "--format=%B"]).unwrap_or_default().trim_end().to_string() } else { String::new() };
        let goes = match (args.contains(&"--only"), staged.is_empty()) {
            (true, _) => "# Only the message changes.\n".to_string(),
            (_, true) => "# No staged changes.\n".to_string(),
            _ => format!("# Changes to be committed:\n{staged}"),
        };
        let text = format!("{msg}\n\n# {what}: C-c C-c commits, C-c C-k aborts. Lines starting with # are left out.\n#\n{goes}");
        self.git_message_open(&text, path, Message { root, args: args.iter().map(|a| a.to_string()).collect(), rebase: false });
        if msg.is_empty() {
            self.enter_insert(Some(0));
        }
    }

    fn git_message_open(&mut self, text: &str, path: PathBuf, m: Message) {
        let mut b = Buffer::new(text, Some(path));
        b.commit = Some(m);
        self.buffers.push(b);
        self.show_buffer(self.buffers.len() - 1);
    }

    /// `R i`: an interactive rebase of the commits after the one selected in Commits (that one
    /// included). The todo opens as a text buffer, as magit's does; C-c C-c starts the rebase
    /// with it, C-c C-k aborts.
    fn git_rebase_todo(&mut self) {
        let Some(g) = self.git() else { return };
        let Some((hash, _)) = g.commits.get(g.sel[COMMITS]).cloned() else { return self.message = "no commit".into() };
        let (root, path) = (g.root.clone(), g.git_dir.join("PROWL_REBASE_TODO"));
        if self.buffers.iter().any(|b| b.commit.as_ref().is_some_and(|m| m.root == root)) {
            return self.message = "a commit message or rebase todo is open already".into();
        }
        let base = parent_or_root(&root, &hash);
        let range = if base == "--root" { "HEAD".to_string() } else { format!("{base}..HEAD") };
        let todo = match git(&root, &["log", "--reverse", "--no-merges", "--format=pick %h %s", &range]) {
            Ok(t) => t,
            Err(e) => return self.message = e,
        };
        let text = format!("{todo}\n# Rebase onto {base}: C-c C-c starts it, C-c C-k aborts.\n# p pick, r reword, e edit (stops there), s squash, f fixup, d drop; move lines to reorder.\n# Reword and squash keep the messages as they are (git gets no editor): reword with c w after.\n");
        self.git_message_open(&text, path, Message { root, args: vec![base], rebase: true });
    }

    /// `C-c C-c` in a commit message buffer: commits with its text, then shows the git buffer.
    fn git_message_finish(&mut self) {
        let bi = self.view().buf;
        let (Some(m), Some(path)) = (self.buffers[bi].commit.clone(), self.buffers[bi].path.clone()) else { return };
        if let Err(e) = std::fs::write(&path, self.buffers[bi].rope.to_string()) {
            return self.message = format!("{}: {e}", path.display());
        }
        let p = path.to_str().unwrap_or_default();
        if m.rebase && p.contains('\'') {
            return self.message = "the repository's path has a ' in it: rebase from a shell".into();
        }
        let editor = format!("sequence.editor=cp '{p}'");
        let mut a: Vec<&str> = if m.rebase { vec!["-c", &editor, "-c", "core.editor=true", "rebase", "-i", "--autostash"] } else { vec!["commit", "--cleanup=strip", "-F", p] };
        a.extend(m.args.iter().map(String::as_str));
        let r = git(&m.root, &a);
        if m.rebase {
            // Stopped or not, the todo is used: back to the git buffer, which says how it stands.
            self.git_message_close(bi, &m.root);
            self.message = r.map_or_else(|e| e, |_| "rebased".into());
            return;
        }
        match r {
            Ok(out) => {
                self.git_message_close(bi, &m.root);
                self.message = out.lines().next().unwrap_or("").to_string();
            }
            Err(e) => self.message = e,
        }
    }

    /// Closes the commit message buffer `bi` and shows the git buffer of `root`.
    fn git_message_close(&mut self, bi: usize, root: &Path) {
        if self.vim.mode != Mode::Normal {
            self.escape();
        }
        self.remove_buffer(bi);
        if let Some(i) = self.git_buffer(root) {
            self.go_to_buffer(i);
            if let Some(g) = self.buffers[i].git.as_deref_mut() {
                g.refresh(); // also when the pane showed it already
            }
        }
    }

    /// A click on row `link` (the panel in the bits above 20) of git buffer `buf`: focuses that
    /// panel and selects the row.
    pub fn git_click(&mut self, buf: usize, link: usize) {
        if let Some(g) = self.buffers[buf].git.as_deref_mut() {
            g.focus(link >> 20);
            g.select((link & 0xfffff) as isize - g.sel[g.panel] as isize);
        }
    }

    /// The wheel over row `link` of git buffer `buf`: that panel gets the focus, its selection moves a row.
    pub fn git_wheel(&mut self, buf: usize, link: usize, down: bool) {
        if let Some(g) = self.buffers[buf].git.as_deref_mut() {
            g.focus(link >> 20);
            g.select(if down { 1 } else { -1 });
        }
    }
}

/// The prefixes with a key menu, and its title.
pub(crate) const MENUS: [(&str, &str); 8] = [("m", "Submodule"), ("c", "Commit"), ("d", "Hunk"), ("b", "Branch"), ("z", "Stash"), ("P", "Push"), ("F", "Pull"), ("R", "Rebase")];

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("git.status", Editor::open_git),
        ("git.status_other", Editor::open_git_other),
        ("git.refresh", |e| e.git().into_iter().for_each(Git::refresh)),
        ("git.browse", Editor::git_browse),
        ("git.next", |e| e.git().into_iter().for_each(|g| g.select(1))),
        ("git.previous", |e| e.git().into_iter().for_each(|g| g.select(-1))),
        ("git.panel_next", |e| e.git().into_iter().for_each(|g| g.step_panel(1))),
        ("git.panel_previous", |e| e.git().into_iter().for_each(|g| g.step_panel(g.sel.len() - 1))),
        ("git.stage", |e| e.git_run(&["add", "-A"], true)),
        ("git.unstage", |e| e.git_run(&["reset", "-q"], true)),
        ("git.stage_all", |e| e.git_run(&["add", "-A"], false)),
        ("git.unstage_all", |e| e.git_run(&["reset", "-q"], false)),
        ("git.next_hunk", |e| e.git().into_iter().for_each(|g| g.step_hunk(1))),
        ("git.previous_hunk", |e| e.git().into_iter().for_each(|g| g.step_hunk(-1))),
        ("git.stage_hunk", |e| e.git_hunk(Hunk::Stage)),
        ("git.unstage_hunk", |e| e.git_hunk(Hunk::Unstage)),
        ("git.reset_hunk", |e| e.git_hunk(Hunk::Reset)),
        ("git.toggle_staged", |e| {
            if let Some(g) = e.git() {
                g.staged = !g.staged;
                g.load_diff();
                e.message = if g.staged { "showing staged changes first" } else { "showing unstaged changes first" }.into();
            }
        }),
        ("git.commit", |e| e.git_message("Commit", &[], false)),
        ("git.amend", |e| e.git_message("Amend", &["--amend"], true)),
        ("git.reword", |e| e.git_message("Reword", &["--amend", "--only"], true)),
        ("git.extend", |e| e.git_run(&["commit", "--amend", "--no-edit"], false)),
        ("git.fixup", |e| e.git_on(COMMITS, &["commit", "--fixup={}"])),
        ("git.squash", |e| e.git_on(COMMITS, &["commit", "--no-edit", "--squash={}"])),
        ("git.instant_fixup", |e| {
            let Some(g) = e.git() else { return };
            let Some((hash, _)) = g.commits.get(g.sel[COMMITS]).cloned() else { return e.message = "no commit".into() };
            let root = g.root.clone();
            let base = parent_or_root(&root, &hash);
            let r = git(&root, &["commit", "--fixup", &hash]).and_then(|_| git(&root, &["-c", "sequence.editor=true", "rebase", "-i", "--autosquash", "--autostash", &base]));
            e.git().into_iter().for_each(Git::refresh);
            e.message = r.map_or_else(|e| e, |_| format!("folded into {hash}"));
        }),
        ("git.rebase_interactive", Editor::git_rebase_todo),
        ("git.rebase_branch", |e| e.git_on(BRANCHES, &["rebase", "--autostash"])),
        ("git.rebase_upstream", |e| e.git_run(&["rebase", "--autostash", "@{upstream}"], false)),
        ("git.rebase_continue", |e| e.git_run(&["-c", "core.editor=true", "rebase", "--continue"], false)),
        ("git.rebase_skip", |e| e.git_run(&["rebase", "--skip"], false)),
        ("git.rebase_abort", |e| e.git_run(&["rebase", "--abort"], false)),
        ("git.select_lines", |e| e.git().into_iter().for_each(Git::toggle_lines)),
        ("git.select_lines_end", |e| e.git().into_iter().for_each(|g| g.lines = None)),
        ("git.commit_finish", Editor::git_message_finish),
        ("git.commit_abort", |e| {
            let bi = e.view().buf;
            let Some(m) = e.buffers[bi].commit.clone() else { return };
            e.git_message_close(bi, &m.root);
            e.message = "commit aborted".into();
        }),
        ("git.checkout", |e| e.git_on(BRANCHES, &["switch", "-q"])),
        ("git.branch_new", |e| e.palette = Some(Palette::new(crate::palette::Kind::Branch, Vec::new(), String::new()))),
        ("git.branch_delete", |e| e.git_on(BRANCHES, &["branch", "-d"])),
        ("git.branch_delete_force", |e| {
            if e.confirm("git.branch_delete_force", "delete the selected branch even if unmerged? b D again to delete it".into()) {
                e.git_on(BRANCHES, &["branch", "-D"]);
            }
        }),
        ("git.stash", |e| e.git_run(&["stash", "push", "-q"], false)),
        ("git.stash_pop", |e| e.git_on(STASHES, &["stash", "pop", "-q"])),
        ("git.stash_apply", |e| e.git_on(STASHES, &["stash", "apply", "-q"])),
        ("git.stash_drop", |e| {
            if e.confirm("git.stash_drop", "drop the selected stash? z d again to drop it".into()) {
                e.git_on(STASHES, &["stash", "drop", "-q"]);
            }
        }),
        ("git.push", |e| e.git_push(&["push"])),
        ("git.push_upstream", |e| e.git_push(&["push", "-u", "{remote}", "HEAD"])),
        ("git.pull", |e| e.git_net("pull", &["pull"])),
        ("git.fetch", |e| e.git_net("fetch", &["fetch", "--all", "--prune"])),
        ("git.open", |e| {
            let Some(g) = e.git() else { return };
            match g.panel {
                FILES => {
                    let Some(p) = g.files.get(g.sel[FILES]).map(|f| g.root.join(&f.path)) else { return };
                    e.open_path(&p.to_string_lossy());
                }
                BRANCHES => e.git_on(BRANCHES, &["switch", "-q"]),
                SUBMODULES => {
                    let Some(s) = g.submodules.get(g.sel[SUBMODULES]) else { return };
                    if s.missing {
                        return e.message = "not downloaded: m u gets it".into();
                    }
                    let dir = g.root.join(&s.path);
                    if let Err(err) = e.open_repo(&dir) {
                        e.message = err;
                    }
                }
                _ => {}
            }
        }),
        ("git.submodule_add", |e| e.palette = Some(Palette::new(crate::palette::Kind::Submodule("submodule URL"), Vec::new(), String::new()))),
        ("git.submodule_update", |e| e.git_submodule("submodule update", &["update", "--init"])),
        ("git.submodule_update_all", |e| e.git_net("submodule update", &["submodule", "update", "--init", "--recursive"])),
        ("git.submodule_latest", |e| e.git_submodule("submodule update", &["update", "--init", "--remote"])),
        ("git.submodule_sync", |e| e.git_submodule("submodule sync", &["sync", "--recursive"])),
        ("git.submodule_remove", Editor::git_submodule_remove),
        ("git.scroll_down", |e| e.git().into_iter().for_each(|g| g.scroll_by(3.0 * g.line))),
        ("git.scroll_up", |e| e.git().into_iter().for_each(|g| g.scroll_by(-3.0 * g.line))),
        ("git.half_page_down", |e| e.git().into_iter().for_each(|g| g.scroll_by(g.page / 2.0))),
        ("git.half_page_up", |e| e.git().into_iter().for_each(|g| g.scroll_by(-g.page / 2.0))),
    ];
    m.extend(cmds.iter().copied());
}

impl Editor {
    /// The new branch prompt's Enter: creates the branch at HEAD and switches to it.
    pub(crate) fn git_branch_new(&mut self, name: &str) {
        if name.trim().is_empty() {
            return;
        }
        self.git_run(&["switch", "-q", "-c", name.trim()], false);
    }

    /// Runs `git submodule args… path` for the selected submodule, on a thread.
    fn git_submodule(&mut self, what: &'static str, args: &'static [&'static str]) {
        let Some(g) = self.git() else { return };
        let Some(path) = g.submodules.get(g.sel[SUBMODULES]).map(|s| s.path.clone()) else { return self.message = "no submodule".into() };
        self.git_job(what, move |root| git(root, &["submodule"].iter().chain(args).copied().chain(["--", &path]).collect::<Vec<_>>()));
    }

    /// Enter in `git.submodule_add`'s prompts: the URL, then the folder, filled in from it.
    pub(crate) fn git_submodule_add(&mut self, p: &Palette) {
        let typed = p.input.trim().trim_end_matches('/').to_string();
        if typed.is_empty() {
            return;
        }
        let url = p.list.0.clone();
        if url.is_empty() {
            let name = typed.trim_end_matches(".git").rsplit(['/', ':']).next().unwrap_or_default().to_string();
            let mut next = Palette::new(crate::palette::Kind::Submodule("submodule folder"), Vec::new(), name);
            next.list.0 = typed;
            self.palette = Some(next);
            return;
        }
        let Some(kept) = self.git().map(|g| g.git_dir.join("modules").join(&typed)) else { return };
        self.git_job("submodule add", move |root| {
            let mut args = vec!["submodule", "add"];
            // A removed submodule's history stays in `.git/modules`; git takes it up again only when told to.
            if kept.exists() {
                let old = git(root, &["config", "-f", &kept.join("config").to_string_lossy(), "remote.origin.url"]).unwrap_or_default();
                if old.trim_end().trim_end_matches('/') != url {
                    return Err(format!("{} keeps the history of {}: pick another folder", kept.display(), old.trim_end()));
                }
                args.push("--force");
            }
            args.extend(["--", &url, &typed]);
            git(root, &args).map(|_| format!("{typed} added: commit it"))
        });
    }

    /// `git.submodule_remove`: deletes the selected submodule's folder and its entry, after asking;
    /// not while it holds work that is not committed. Its history stays in `.git/modules`.
    fn git_submodule_remove(&mut self) {
        let Some(g) = self.git() else { return };
        let Some(s) = g.submodules.get(g.sel[SUBMODULES]).cloned() else { return self.message = "no submodule".into() };
        let root = g.root.clone();
        let dir = root.join(&s.path);
        // Asked now, not from the last refresh. Without a repository of its own, git there would answer for this one.
        let busy = if dir.join(".git").exists() {
            git(&dir, &["status", "--porcelain", "--untracked-files=all", "--ignore-submodules=none"]).map(|o| !o.is_empty())
        } else {
            Ok(std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_some()))
        };
        match busy {
            Err(e) => return self.message = e,
            Ok(true) => return self.message = format!("{} has changes that are not committed: commit or drop them first", s.path),
            Ok(false) => {}
        }
        if !self.confirm("git.submodule_remove", format!("remove {} and its folder, ignored files too? m k again to do it", s.path)) {
            return;
        }
        // `-f`: without it git refuses one that was added but not committed yet, or is on another commit.
        let r = git(&root, &["--literal-pathspecs", "rm", "-q", "-f", "--", &s.path]);
        if r.is_ok() {
            let _ = git(&root, &["config", "--remove-section", &format!("submodule.{}", s.name)]); // there only once it was downloaded
        }
        if let Some(g) = self.git() {
            g.refresh();
        }
        self.message = r.map_or_else(|e| e, |_| format!("{} removed: commit it", s.path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_urls() {
        let f = Page::File("main".into(), "src/a.rs".into(), Some(3));
        assert_eq!(browse_url("git@github.com:me/prowl.git\n", &f).as_deref(), Some("https://github.com/me/prowl/blob/main/src/a.rs#L3"));
        assert_eq!(browse_url("https://user:tok@gitlab.com/me/p.git", &Page::Commit("abc1234".into())).as_deref(), Some("https://gitlab.com/me/p/-/commit/abc1234"));
        assert_eq!(browse_url("ssh://git@codeberg.org:2222/me/p", &Page::Branch("dev".into())).as_deref(), Some("https://codeberg.org/me/p/src/branch/dev"));
        assert_eq!(browse_url("https://github.com/me/p/", &Page::Repo).as_deref(), Some("https://github.com/me/p"));
        assert_eq!(browse_url("/tmp/g-remote.git", &Page::Repo), None, "a local path");
    }

    #[test]
    fn reads_porcelain_status() {
        let f = |x, y, p: &str| File { x, y, path: p.into() };
        let (b, up, files) = parse_status("## main...origin/main [ahead 1, behind 2]\0M  src/a.rs\0 M b.rs\0R  new.rs\0old.rs\0?? notes.md\0");
        assert_eq!((b.as_str(), up.as_str()), ("main", "ahead 1, behind 2 · origin/main"));
        assert_eq!(files, [f('M', ' ', "src/a.rs"), f(' ', 'M', "b.rs"), f('R', ' ', "new.rs"), f('?', '?', "notes.md")]);
        assert_eq!(parse_status("## main...origin/main\0").1, "up to date with origin/main");
        assert_eq!(parse_status("## No commits yet on main\0").0, "main");
        assert_eq!(parse_status("## HEAD (no branch)\0").1, "detached");
        assert_eq!(parse_status("## topic\0").1, "no upstream");
    }

    struct NoClip;
    impl crate::editor::Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    fn repo(name: &str) -> (PathBuf, impl Fn(&[&str]) -> String) {
        let t = std::env::temp_dir().join(format!("prowl-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(&t).unwrap();
        let r = t.clone();
        let run = move |a: &[&str]| git(&r, a).unwrap();
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.email", "t@t"]);
        run(&["config", "user.name", "t"]);
        (t, run)
    }

    fn editor(g: Git) -> Editor {
        let mut b = Buffer::new("", None);
        b.git = Some(Box::new(g));
        Editor::new(vec![b], Box::new(NoClip))
    }

    fn keys(e: &mut Editor, ks: &str) {
        for k in ks.split(' ') {
            e.key(k, (k.chars().count() == 1).then_some(k));
        }
    }

    #[test]
    fn asks_for_a_repository_outside_one_and_for_another() {
        let (t, _) = repo("ask/inner/proj");
        let (outer, inner) = (t.parent().unwrap().parent().unwrap().to_path_buf(), t.parent().unwrap().to_path_buf());
        let file = outer.join("x.txt");
        std::fs::write(&file, "x\n").unwrap();
        let mut e = Editor::new(vec![Buffer::open(&file).unwrap()], Box::new(NoClip));
        let rows = |e: &Editor| e.palette.as_ref().map(|p| p.matches.iter().map(|m| p.item(m.0).to_string()).collect::<Vec<_>>());
        e.open_git();
        let folder = inner.file_name().unwrap().to_string_lossy().into_owned() + "/";
        assert_eq!(rows(&e), Some(vec![folder]), "asked, folders only: {}", e.message);
        e.key("enter", None);
        assert_eq!(rows(&e).unwrap().len(), 1, "a folder that is no repository is gone into");
        e.key("enter", None);
        assert!(e.palette.is_none() && e.buf().git.as_ref().is_some_and(|g| g.root == std::fs::canonicalize(&t).unwrap()), "a repository opens: {}", e.message);

        // A typed path in no repository: said, and the prompt stays.
        e.show_buffer(0);
        e.open_git();
        for _ in 0..2 {
            e.key("z", Some("z"));
        }
        e.key("enter", None);
        assert!(e.palette.as_ref().is_some_and(|p| p.input.ends_with("/zz")) && !e.message.is_empty());
        e.key("escape", None);

        // From the start page: the repository of the working directory.
        e.start_dashboard();
        e.show_buffer(0);
        e.key("g", Some("g"));
        assert!(e.palette.is_none() && e.buf().git.is_some());

        // Another one, from a file in a repository: the folders beside it.
        std::fs::write(t.join("y.txt"), "y\n").unwrap();
        e.open_path(&t.join("y.txt").to_string_lossy());
        e.run(e.registry.get("git.status_other").unwrap());
        assert_eq!(rows(&e), Some(vec![t.file_name().unwrap().to_string_lossy().into_owned() + "/"]), "{}", e.palette.as_ref().unwrap().input);
        e.key("enter", None);
        assert!(e.palette.is_none() && e.buf().git.is_some());
        std::fs::remove_dir_all(&outer).unwrap();
    }

    #[test]
    fn stages_and_commits_in_a_repository() {
        let (t, run) = repo("commit");
        std::fs::write(t.join("a.txt"), "one\n").unwrap();
        let mut g = Git::new(t.clone());
        assert_eq!((g.files.len(), g.side, g.diff.last().map(String::as_str)), (1, "untracked", Some("+one")));
        run(&["add", "-A", "--", "a.txt"]);
        g.refresh();
        assert_eq!((g.files[0].x, g.side), ('A', "staged"));
        let mut e = editor(g);
        // `?` lists every key, a menu's once; the pill has the most used.
        let pill = e.pill(std::time::Instant::now(), false, None, "", std::time::Duration::ZERO).0.expect("the git pill");
        assert_eq!(pill.keys.iter().map(|k| k.0.as_str()).collect::<String>(), "scP?");
        e.key("?", Some("?"));
        let (title, items) = e.key_menu().expect("all keys");
        assert_eq!((title, items.iter().filter(|i| i.0.starts_with('c')).collect::<Vec<_>>()), ("Git", vec![&("c".to_string(), "Commit…".to_string())]));
        e.key("escape", None);
        assert!(e.key_menu().is_none());
        e.key("c", Some("c"));
        let (title, items) = e.key_menu().expect("menu after c");
        assert_eq!((title, items.iter().map(|i| i.0.as_str()).collect::<String>()), ("Commit", "aceFfsw".into()));
        e.key("escape", None);
        assert!(e.key_menu().is_none());

        // `c c` opens the message buffer in Insert mode; typed lines and C-c C-c commit them.
        keys(&mut e, "c c");
        assert!(e.buf().commit.is_some() && e.vim.mode == Mode::Insert);
        assert!(e.buf().rope.to_string().contains("#   A  a.txt"));
        e.key("F", Some("F"));
        e.key("enter", None);
        e.key("enter", None);
        e.key("b", Some("b"));
        keys(&mut e, "C-c C-c");
        assert_eq!(run(&["log", "-1", "--format=%B"]), "F\n\nb\n\n");
        assert!(e.buf().git.is_some() && e.buffers.iter().all(|b| b.commit.is_none()) && e.vim.mode == Mode::Normal);
        assert!(e.buf().git.as_ref().unwrap().files.is_empty());

        // `c w` rewords: the old message is there; C-c C-k leaves the commit alone.
        keys(&mut e, "c w");
        assert!(e.buf().rope.to_string().starts_with("F\n\nb\n"));
        keys(&mut e, "C-c C-k");
        assert!(e.buf().git.is_some() && e.buffers.len() == 1);
        assert_eq!(run(&["log", "-1", "--format=%s"]), "F\n");
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn stages_hunks_stashes_and_fixes_up() {
        let (t, run) = repo("hunk");
        let lines: String = (1..=20).map(|i| format!("{i}\n")).collect();
        std::fs::write(t.join("a.txt"), &lines).unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "first"]);
        std::fs::write(t.join("a.txt"), lines.replacen("2\n", "two\n", 1).replace("19\n", "nineteen\n")).unwrap();
        let mut e = editor(Git::new(t.clone()));
        assert_eq!(e.buf().git.as_ref().unwrap().hunks(), 2);
        // The second hunk staged: the file is now on both sides.
        keys(&mut e, "n d s");
        assert_eq!(run(&["diff", "--cached", "--numstat"]), "1\t1\ta.txt\n");
        assert_eq!(run(&["diff", "--numstat"]), "1\t1\ta.txt\n");
        assert!(run(&["diff", "--cached"]).contains("+nineteen"));
        // Unstaging needs the staged side; then it goes back.
        keys(&mut e, "d u");
        assert!(e.message.contains("needs staged"));
        keys(&mut e, "d t d u");
        assert_eq!(run(&["diff", "--cached"]), "");
        // Throwing a hunk away asks first.
        keys(&mut e, "d t d r");
        assert!(run(&["diff"]).contains("+two"));
        keys(&mut e, "d r");
        assert!(!run(&["diff"]).contains("+two") && run(&["diff"]).contains("+nineteen"));
        // Stash it, the stash panel lists it, pop it back.
        keys(&mut e, "z z");
        assert_eq!(e.buf().git.as_ref().unwrap().stashes.len(), 1);
        assert_eq!(run(&["diff"]), "");
        keys(&mut e, "z p");
        assert!(run(&["diff"]).contains("+nineteen") && e.buf().git.as_ref().unwrap().stashes.is_empty());
        // A fixup for the commit picked in the commits panel.
        keys(&mut e, "S h c f");
        assert_eq!(e.buf().git.as_ref().unwrap().panel, COMMITS);
        assert_eq!(run(&["log", "-1", "--format=%s"]), "fixup! first\n");
        // A new branch from the prompt, then back to main from the branches panel.
        keys(&mut e, "b c");
        e.key("x", Some("x"));
        e.key("enter", None);
        assert_eq!(run(&["branch", "--show-current"]), "x\n");
        e.git().unwrap().focus(BRANCHES);
        e.git().unwrap().sel[BRANCHES] = 0; // `main` sorts before `x`
        keys(&mut e, "b b");
        assert_eq!(run(&["branch", "--show-current"]), "main\n");
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn stages_lines_fixes_up_and_rebases() {
        let (t, run) = repo("lines");
        std::fs::write(t.join("a.txt"), "a\nb\nc\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "one"]);
        std::fs::write(t.join("b.txt"), "x\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "two"]);
        // One hunk: b -> B and a new line d. Pick only the first change line (`-b`).
        std::fs::write(t.join("a.txt"), "a\nB\nc\nd\n").unwrap();
        let mut e = editor(Git::new(t.clone()));
        keys(&mut e, "v d s");
        assert_eq!(run(&["show", ":a.txt"]), "a\nc\n"); // the removal alone, the B not added
        // Unstage that line back from the staged side, picking it there.
        keys(&mut e, "d t v d u d t");
        assert_eq!(run(&["show", ":a.txt"]), "a\nb\nc\n");
        // Lines `-b` and `+B` picked (the cursor moved down twice): staged; `+d` stays out.
        keys(&mut e, "v j j d s");
        assert_eq!(run(&["show", ":a.txt"]), "a\nB\nc\n");
        // Instant fixup into `one` (selected in Commits: the second row).
        keys(&mut e, "h j c F");
        assert_eq!(run(&["log", "--format=%s"]), "two\none\n");
        assert_eq!(run(&["show", "HEAD~1:a.txt"]), "a\nB\nc\n");
        assert_eq!(run(&["diff", "--numstat"]), "1\t0\ta.txt\n"); // `d` still unstaged (autostash)
        // Interactive rebase from `one`: the todo lists both; drop `two`.
        keys(&mut e, "R i");
        let todo = e.buf().rope.to_string();
        assert!(todo.starts_with("pick ") && todo.lines().nth(1).unwrap().ends_with(" two"), "{todo}");
        let at = e.buf().rope.line_to_char(1);
        let bi = e.view().buf;
        e.buffers[bi].edit(at..at + 4, "drop", Default::default(), Default::default(), None);
        keys(&mut e, "C-c C-c");
        assert!(e.buf().git.is_some(), "{}", e.message);
        assert_eq!(run(&["log", "--format=%s"]), "one\n");
        // A branch with a commit main lacks: `b d` refuses, `b D` asks, then deletes.
        run(&["branch", "side", "HEAD@{2}"]);
        e.git().unwrap().refresh();
        e.git().unwrap().focus(BRANCHES);
        e.git().unwrap().sel[BRANCHES] = 1;
        keys(&mut e, "b d");
        assert!(run(&["branch"]).contains("side"));
        keys(&mut e, "b D");
        assert!(run(&["branch"]).contains("side"));
        keys(&mut e, "b D");
        assert!(!run(&["branch"]).contains("side"));
        std::fs::remove_dir_all(&t).unwrap();
    }

    /// Runs keys, waits for the job they started, and gives the message.
    fn wait(e: &mut Editor, ks: &str) -> String {
        keys(e, ks);
        while e.git().unwrap().job.is_some() {
            std::thread::sleep(std::time::Duration::from_millis(5));
            e.git_poll();
        }
        e.message.clone()
    }

    #[test]
    fn a_push_without_a_remote_asks_for_one() {
        let (t, run) = repo("push");
        run(&["commit", "-q", "--allow-empty", "-m", "one"]);
        let there = t.with_extension("bare");
        let _ = std::fs::remove_dir_all(&there);
        run(&["init", "-q", "--bare", &there.to_string_lossy()]);
        let mut e = editor(Git::new(t.clone()));
        let answer = |e: &mut Editor, url: &str| {
            keys(e, "P p");
            assert_eq!(e.palette.as_ref().map(|p| p.kind), Some(crate::palette::Kind::Remote));
            e.palette.as_mut().unwrap().input = url.into();
            wait(e, "enter")
        };
        answer(&mut e, "");
        assert!(answer(&mut e, "/nonexistent/x.git").contains("does not"), "{}", e.message);
        assert_eq!(run(&["remote"]), "", "a wrong one is not kept");
        answer(&mut e, &there.to_string_lossy());
        assert_eq!(e.git().unwrap().upstream.clone(), "up to date with origin/main", "{}", e.message);
        run(&["commit", "-q", "--allow-empty", "-m", "two"]);
        wait(&mut e, "P p");
        assert!(e.palette.is_none() && e.git().unwrap().upstream.starts_with("up to date"), "no question with a remote: {}", e.message);
        for d in [&t, &there] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    #[test]
    fn adds_updates_and_removes_submodules() {
        let (lib, in_lib) = repo("sub-lib");
        let commit = |msg: &str| {
            std::fs::write(lib.join("l.txt"), msg).unwrap();
            in_lib(&["add", "-A"]);
            in_lib(&["commit", "-q", "-m", msg]);
        };
        commit("one");
        let (t, run) = repo("sub");
        run(&["commit", "-q", "--allow-empty", "-m", "first"]);
        let mut e = editor(Git::new(t.clone()));
        let state = |e: &mut Editor| e.git().unwrap().submodules.iter().map(|s| (s.path.clone(), s.state())).collect::<Vec<_>>();
        let is = |s: &'static str| vec![("my lib".to_string(), s)];
        let name = lib.file_name().unwrap().to_string_lossy().into_owned();
        keys(&mut e, "h");
        assert_eq!(e.git().unwrap().panel, COMMITS);
        keys(&mut e, "h");
        assert_eq!(e.git().unwrap().panel, STASHES, "no submodules: their panel is passed over");
        assert_eq!(wait(&mut e, "m u"), "no submodule");

        // Added, its folder filled in from the URL and changed.
        let add = |e: &mut Editor, url: &Path, dir: &str| {
            keys(e, "m a");
            e.palette.as_mut().unwrap().input = url.to_string_lossy().into_owned();
            e.key("enter", None);
            assert_eq!(e.palette.as_ref().unwrap().input, url.file_name().unwrap().to_string_lossy());
            e.palette.as_mut().unwrap().input = dir.into();
            wait(e, "enter")
        };
        assert_eq!(add(&mut e, &lib, "my lib"), "my lib added: commit it");
        assert_eq!(state(&mut e), is("up to date"));
        assert!(add(&mut e, &lib.join("nope"), "x").contains("does not exist"), "{}", e.message);
        run(&["commit", "-q", "-m", "lib"]);

        // A newer commit on its remote: `m l` goes there, `m u` back to the recorded one.
        commit("two");
        e.git().unwrap().focus(SUBMODULES);
        wait(&mut e, "m l");
        assert_eq!(state(&mut e), is("other commit"), "{}", e.message);
        assert!(e.git().unwrap().diff.iter().any(|l| l.contains("> two")), "{:?}", e.git().unwrap().diff);
        wait(&mut e, "m u");
        assert_eq!(state(&mut e), is("up to date"), "{}", e.message);

        // Work in it: seen, and neither update nor remove throws it away.
        std::fs::write(t.join("my lib/new.txt"), "x").unwrap();
        keys(&mut e, "r");
        assert_eq!(state(&mut e), is("changed"));
        keys(&mut e, "m k");
        keys(&mut e, "m k");
        assert!(e.message.contains("not committed") && t.join("my lib/new.txt").exists(), "{}", e.message);
        std::fs::remove_file(t.join("my lib/new.txt")).unwrap();

        // Enter opens its own git buffer.
        keys(&mut e, "r enter");
        assert_eq!(e.git().unwrap().root, std::fs::canonicalize(t.join("my lib")).unwrap());
        e.show_buffer(0);

        // Removed after asking; its history stays, so the same one comes back and another does not.
        keys(&mut e, "m k");
        assert!(t.join("my lib/l.txt").exists(), "asks first");
        keys(&mut e, "m k");
        assert_eq!(e.message, "my lib removed: commit it");
        assert_eq!((state(&mut e), t.join("my lib").exists(), e.git().unwrap().panel), (vec![], false, FILES));
        assert!(!run(&["config", "-l", "--local"]).contains("submodule"));
        assert!(add(&mut e, &t, "my lib").contains(&format!("keeps the history of {}", lib.parent().unwrap().join(&name).display())), "{}", e.message);
        assert_eq!(add(&mut e, &lib, "my lib"), "my lib added: commit it");
        // Added and not committed yet: still removable.
        keys(&mut e, "m k");
        keys(&mut e, "m k");
        assert_eq!((e.message.as_str(), t.join("my lib").exists()), ("my lib removed: commit it", false));

        // A fresh clone has none of it until `m U`.
        run(&["reset", "-q", "--hard"]);
        let copy = t.with_extension("copy");
        let _ = std::fs::remove_dir_all(&copy);
        run(&["clone", "-q", &t.to_string_lossy(), &copy.to_string_lossy()]);
        let mut e = editor(Git::new(copy.clone()));
        e.git().unwrap().focus(SUBMODULES);
        assert_eq!((state(&mut e), e.git().unwrap().diff.last().map(String::as_str)), (is("not downloaded"), Some("m u downloads it.")));
        std::fs::write(copy.join("my lib/mine.txt"), "x").unwrap();
        keys(&mut e, "m k");
        assert!(e.message.contains("not committed"), "files in a folder never downloaded: {}", e.message);
        std::fs::remove_file(copy.join("my lib/mine.txt")).unwrap();
        wait(&mut e, "m U");
        assert_eq!(state(&mut e), is("up to date"), "{}", e.message);
        for d in [&lib, &t, &copy] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }
}
