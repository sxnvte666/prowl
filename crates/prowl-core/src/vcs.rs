//! Git in code buffers (spec 3.4): gutter marks for what changed since the index, the cursor
//! line's blame, staging or throwing away the hunk at the cursor, and each file's state (tab
//! names and the file manager show it). Runs the `git` command, like the git buffer (decision 0008).

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use crate::editor::Editor;

/// A gutter mark: lines added, changed, or removed below this line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Add,
    Change,
    Delete,
}

/// A file's git state, ordered by what a folder shows when its files differ.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    #[default]
    Clean,
    Ignored,
    Untracked,
    Added,
    Staged,
    Modified,
    Deleted,
    Conflict,
}

impl State {
    /// Its color for tab names and the file manager; None when clean.
    pub fn color(self, t: &crate::theme::Theme) -> Option<crate::theme::Rgb> {
        Some(match self {
            State::Clean => return None,
            State::Ignored => t.git_ignored,
            State::Untracked => t.git_untracked,
            State::Added => t.git_added,
            State::Staged => t.git_staged,
            State::Modified => t.git_modified,
            State::Deleted => t.git_removed,
            State::Conflict => t.git_conflict,
        })
    }

    /// The letter the file manager shows after a name.
    pub fn sign(self) -> &'static str {
        match self {
            State::Clean => "",
            State::Ignored => "!",
            State::Untracked => "?",
            State::Added => "A",
            State::Staged => "S",
            State::Modified => "M",
            State::Deleted => "D",
            State::Conflict => "U",
        }
    }
}

/// A `git diff -U0` hunk: its new lines (from 0) and its text, `@@` line first.
#[derive(Clone, Debug, PartialEq)]
pub struct Hunk {
    pub start: usize,
    pub count: usize,
    pub removed: usize,
    pub text: String,
}

/// A code buffer's git: its repository root (None outside one) and path in it, the diff
/// against the index (marks by line, and the hunks), the file's state and each line's blame.
#[derive(Clone, Debug, Default)]
pub struct FileGit {
    pub root: Option<PathBuf>,
    pub rel: String,
    pub marks: Vec<(usize, Mark)>,
    header: String,
    hunks: Vec<Hunk>,
    pub state: State,
    pub blame: Vec<String>,
}

fn git(dir: &Path, args: &[&str], input: Option<&str>) -> Result<String, String> {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).args(args).env("GIT_TERMINAL_PROMPT", "0").stdout(Stdio::piped()).stderr(Stdio::piped());
    c.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = c.spawn().map_err(|e| format!("git: {e}"))?;
    if let (Some(i), Some(mut w)) = (input, child.stdin.take()) {
        w.write_all(i.as_bytes()).map_err(|e| format!("git: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().find(|l| !l.trim().is_empty()).unwrap_or("git failed").trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `git diff -U0` output: the file header (`diff --git` to `+++`) and the hunks.
pub fn parse_diff(out: &str) -> (String, Vec<Hunk>) {
    let mut header = String::new();
    let mut hunks: Vec<Hunk> = Vec::new();
    for l in out.split_inclusive('\n') {
        if let Some(rest) = l.strip_prefix("@@ -") {
            // `@@ -a[,b] +c[,d] @@`: a count left out is 1.
            let mut nums = rest.split(' ').take(2).map(|r| {
                let r = r.trim_start_matches('+');
                let (s, n) = r.split_once(',').unwrap_or((r, "1"));
                (s.parse::<usize>().unwrap_or(0), n.parse::<usize>().unwrap_or(0))
            });
            let ((_, removed), (c, d)) = (nums.next().unwrap_or_default(), nums.next().unwrap_or_default());
            hunks.push(Hunk { start: if d == 0 { c } else { c.saturating_sub(1) }, count: d, removed, text: l.to_string() });
        } else if let Some(h) = hunks.last_mut() {
            h.text.push_str(l);
        } else {
            header.push_str(l);
        }
    }
    (header, hunks)
}

/// The gutter marks of `hunks`: added or changed lines, or a removal below a line (a removal
/// at the very top marks line 0).
pub fn marks(hunks: &[Hunk]) -> Vec<(usize, Mark)> {
    let mut out = Vec::new();
    for h in hunks {
        match (h.removed, h.count) {
            (_, 0) => out.push((h.start.saturating_sub(1), Mark::Delete)),
            (0, n) => out.extend((h.start..h.start + n).map(|l| (l, Mark::Add))),
            (_, n) => out.extend((h.start..h.start + n).map(|l| (l, Mark::Change))),
        }
    }
    out
}

/// `git status --porcelain -z --ignored` output: each path (folders end in `/`) and its state.
pub fn parse_status(out: &str) -> Vec<(String, State)> {
    let mut out_list = Vec::new();
    let mut entries = out.split('\0');
    while let Some(e) = entries.next() {
        if e.len() < 4 {
            continue;
        }
        let (x, y) = (e.as_bytes()[0], e.as_bytes()[1]);
        let state = match (x, y) {
            (b'!', b'!') => State::Ignored,
            (b'?', b'?') => State::Untracked,
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => State::Conflict,
            (_, b'M' | b'T') => State::Modified,
            (_, b'D') | (b'D', _) => State::Deleted,
            (_, b'A') | (b'A' | b'C', _) => State::Added,
            _ => State::Staged,
        };
        out_list.push((e[3..].to_string(), state));
        if matches!(x, b'R' | b'C') {
            entries.next(); // the old path
        }
    }
    out_list
}

/// The state of `rel` (a folder when `dir`) in a status list: its own entry, or an untracked or
/// ignored folder it is in; a folder's is the strongest of its files' (ignored files aside).
pub fn state_of(list: &[(String, State)], rel: &str, dir: bool) -> State {
    let mut s = State::Clean;
    for (p, st) in list {
        let p = p.trim_end_matches('/');
        let own = p == rel || rel.strip_prefix(p).is_some_and(|r| r.starts_with('/'));
        let inside = dir && p.strip_prefix(rel).is_some_and(|r| r.starts_with('/')) && *st != State::Ignored;
        if own || inside {
            s = s.max(*st);
        }
    }
    s
}

/// A repository's folder and the status of its files.
pub type Repo = (PathBuf, Vec<(String, State)>);

/// The repository `dir` is in; None outside one. Slow in big ones: run it on a thread.
pub fn repo_states(dir: &Path) -> Option<Repo> {
    let root = git(dir, &["rev-parse", "--show-toplevel"], None).ok()?.trim_end_matches('\n').into();
    let list = git(dir, &["--no-optional-locks", "status", "--porcelain", "-z", "--ignored"], None).ok()?;
    Some((root, parse_status(&list)))
}

/// `git blame --porcelain` output: each line's `author, when · summary` (`now` in Unix seconds).
pub fn parse_blame(out: &str, now: u64) -> Vec<String> {
    let mut commits: std::collections::HashMap<&str, (String, u64, String)> = std::collections::HashMap::new();
    let mut lines = Vec::new();
    let mut hash = "";
    for l in out.lines() {
        let header = l.len() > 40 && l.as_bytes()[..40].iter().all(u8::is_ascii_hexdigit) && l.as_bytes()[40] == b' ';
        if l.starts_with('\t') {
            lines.push(match commits.get(hash) {
                _ if hash.bytes().all(|b| b == b'0') => "not committed yet".to_string(),
                Some((author, time, summary)) => format!("{author}, {} · {summary}", ago(now.saturating_sub(*time))),
                None => String::new(),
            });
        } else if header {
            hash = &l[..40];
        } else if let Some((key, value)) = l.split_once(' ') {
            let c = commits.entry(hash).or_default();
            match key {
                "author" => c.0 = value.to_string(),
                "author-time" => c.1 = value.parse().unwrap_or(0),
                "summary" => c.2 = value.to_string(),
                _ => {}
            }
        }
    }
    lines
}

/// `3 days ago` for a span of seconds.
pub(crate) fn ago(s: u64) -> String {
    let (n, unit) = match s {
        0..60 => return "just now".into(),
        60..3600 => (s / 60, "minute"),
        3600..86400 => (s / 3600, "hour"),
        86400..2_592_000 => (s / 86400, "day"),
        2_592_000..31_536_000 => (s / 2_592_000, "month"),
        _ => (s / 31_536_000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

impl Editor {
    /// Reads buffer `bi`'s marks (and its blame while shown) and every open file's state. Run
    /// when a buffer is shown or saved.
    // shortcut: marks come from the saved file, so they move on save, not while typing; diff the buffer against the index blob in-process (a diff crate) if that bothers.
    // shortcut: git runs on the UI thread (a few ms); move it to a thread if a big repository makes switching buffers lag.
    pub fn git_file_refresh(&mut self, bi: usize) {
        for b in self.buffers.iter_mut().filter(|b| b.vcs.is_none() && !b.special()) {
            let Some(path) = b.path.as_deref().map(crate::lsp::abs) else { continue };
            let root = path.parent().and_then(|d| git(d, &["rev-parse", "--show-toplevel"], None).ok()).map(|r| PathBuf::from(r.trim_end()));
            let rel = root.as_deref().and_then(|r| path.strip_prefix(r).ok()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            b.vcs = Some(Box::new(FileGit { root, rel, ..Default::default() }));
        }
        let mut roots: Vec<PathBuf> = self.buffers.iter().filter_map(|b| b.vcs.as_ref()?.root.clone()).collect();
        roots.sort();
        roots.dedup();
        for root in roots {
            let list = git(&root, &["status", "--porcelain", "-z", "--ignored"], None).map(|o| parse_status(&o)).unwrap_or_default();
            for g in self.buffers.iter_mut().filter_map(|b| b.vcs.as_deref_mut()).filter(|g| g.root.as_ref() == Some(&root)) {
                g.state = state_of(&list, &g.rel, false);
            }
        }
        let blame = self.blame;
        let Some(g) = self.buffers.get_mut(bi).and_then(|b| b.vcs.as_deref_mut()) else { return };
        let Some(root) = g.root.clone() else { return };
        (g.header, g.hunks) = git(&root, &["diff", "-U0", "--no-color", "--no-ext-diff", "--", &g.rel], None).map(|o| parse_diff(&o)).unwrap_or_default();
        g.marks = marks(&g.hunks);
        g.blame = if blame {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            git(&root, &["blame", "--porcelain", "--", &g.rel], None).map(|o| parse_blame(&o, now)).unwrap_or_default()
        } else {
            Vec::new()
        };
    }

    /// `SPC l s` / `SPC l r`: stages (or throws away, asking first) the hunk at the cursor.
    fn git_file_hunk(&mut self, reset: bool) {
        let bi = self.view().buf;
        if self.buffers[bi].dirty() {
            return self.message = "save first: hunks are the saved file's".into();
        }
        let line = self.buf().rope.char_to_line(self.view().sel.head);
        let Some(g) = self.buffers[bi].vcs.as_deref() else { return self.message = "not in a git repository".into() };
        let Some(root) = g.root.clone() else { return self.message = "not in a git repository".into() };
        let hunk = g.hunks.iter().find(|h| if h.count == 0 { h.start.saturating_sub(1) == line } else { (h.start..h.start + h.count).contains(&line) });
        let Some(h) = hunk else { return self.message = "no change on this line".into() };
        let patch = format!("{}{}", g.header, h.text);
        if reset && !self.confirm("git.reset_file_hunk", "throw away this hunk? SPC l r again to do it".into()) {
            return;
        }
        let args: &[&str] = if reset { &["apply", "--unidiff-zero", "--reverse", "-"] } else { &["apply", "--unidiff-zero", "--cached", "-"] };
        self.message = match git(&root, args, Some(&patch)) {
            Ok(_) if reset => "hunk thrown away".into(),
            Ok(_) => "hunk staged".into(),
            Err(e) => e,
        };
        if reset {
            self.check_disk(); // the file changed under the buffer
        }
        self.git_file_refresh(bi);
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("git.stage_hunk_here", |e| e.git_file_hunk(false)),
        ("git.reset_hunk_here", |e| e.git_file_hunk(true)),
        ("git.blame", |e| {
            e.blame = !e.blame;
            e.message = if e.blame { "blame: on (the cursor line)" } else { "blame: off" }.into();
            e.git_file_refresh(e.view().buf);
        }),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_marks() {
        let out = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,0 +2,2 @@\n+a\n+b\n@@ -5 +7 @@\n-c\n+d\n@@ -9,2 +10,0 @@\n-e\n-f\n";
        let (header, hunks) = parse_diff(out);
        assert!(header.starts_with("diff --git") && header.ends_with("+++ b/x\n"));
        assert_eq!(hunks.len(), 3);
        assert_eq!(hunks[1].text, "@@ -5 +7 @@\n-c\n+d\n");
        assert_eq!(marks(&hunks), [(1, Mark::Add), (2, Mark::Add), (6, Mark::Change), (9, Mark::Delete)]);
    }

    #[test]
    fn states() {
        let list = parse_status(" M src/a.rs\0M  b.rs\0R  new.rs\0old.rs\0?? tmp/\0!! target/\0");
        assert_eq!(list.len(), 5);
        assert_eq!(state_of(&list, "src/a.rs", false), State::Modified);
        assert_eq!(state_of(&list, "b.rs", false), State::Staged);
        assert_eq!(state_of(&list, "new.rs", false), State::Staged);
        assert_eq!(state_of(&list, "tmp/x/y.rs", false), State::Untracked, "inside an untracked folder");
        assert_eq!(state_of(&list, "target/debug/x", false), State::Ignored);
        assert_eq!(state_of(&list, "src", true), State::Modified, "a folder shows its files");
        assert_eq!(state_of(&list, "srcx.rs", false), State::Clean);
    }

    #[test]
    fn blame_lines() {
        let h = "a".repeat(40);
        let out = format!("{h} 1 1 2\nauthor Ann\nauthor-time 1000\nsummary Fix it\nfilename x\n\tline one\n{h} 2 2\n\tline two\n{} 3 3 1\nauthor Not Committed Yet\n\tnew\n", "0".repeat(40));
        assert_eq!(parse_blame(&out, 1000 + 3 * 86400), ["Ann, 3 days ago · Fix it", "Ann, 3 days ago · Fix it", "not committed yet"]);
    }

    /// In a scratch repository: marks after a save, staging the hunk at the cursor, throwing one
    /// away (asks first), tab states.
    #[test]
    fn marks_and_hunks_in_a_repository() {
        let dir = std::env::temp_dir().join(format!("prowl-vcs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sh = |c: &str| assert!(Command::new("sh").arg("-c").arg(c).current_dir(&dir).status().unwrap().success(), "{c}");
        sh("git init -q -b main && git config user.email t@t && git config user.name T && printf 'a\\nb\\nc\\nd\\n' > f.txt && echo x > ig.log && echo '*.log' > .gitignore && git add f.txt .gitignore && git commit -qm one");
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let mut e = Editor::new(vec![crate::buffer::Buffer::open(&dir.join("f.txt")).unwrap(), crate::buffer::Buffer::open(&dir.join("ig.log")).unwrap()], Box::new(NoClip));
        e.git_file_refresh(0);
        assert_eq!(e.buffers[1].vcs.as_ref().unwrap().state, State::Ignored);
        // Change line 2 and add one after line 4, save: two hunks.
        std::fs::write(dir.join("f.txt"), "a\nB\nc\nd\ne\n").unwrap();
        e.check_disk();
        e.git_file_refresh(0);
        let g = e.buffers[0].vcs.as_ref().unwrap();
        assert_eq!((g.state, g.marks.clone()), (State::Modified, vec![(1, Mark::Change), (4, Mark::Add)]));
        // Stage the second hunk (cursor on line 5).
        e.set_sel(crate::buffer::Sel::at(e.buf().rope.line_to_char(4)));
        e.git_file_hunk(false);
        assert_eq!(e.message, "hunk staged");
        assert_eq!(e.buffers[0].vcs.as_ref().unwrap().marks, [(1, Mark::Change)]);
        // Throw the first away: asks, then the file and the buffer lose it.
        e.set_sel(crate::buffer::Sel::at(e.buf().rope.line_to_char(1)));
        e.run(e.registry.get("git.reset_hunk_here").unwrap());
        assert!(e.message.contains("again"), "{}", e.message);
        e.run(e.registry.get("git.reset_hunk_here").unwrap());
        assert_eq!(std::fs::read_to_string(dir.join("f.txt")).unwrap(), "a\nb\nc\nd\ne\n");
        assert_eq!(e.buffers[0].rope.to_string(), "a\nb\nc\nd\ne\n");
        assert_eq!(e.buffers[0].vcs.as_ref().unwrap().state, State::Staged);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
