//! Search and files (M5, decision 0007). The picker's lists: diagnostics, references and other
//! locations, files and grep (`rg` on a thread, results streamed into the open picker), recent
//! files and buffers. Enter jumps to the selected row's location.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use crate::{
    buffer::Sel,
    editor::Editor,
    lsp::abs,
    motion::{line_col, line_len},
    palette::{Kind, Loc, Palette},
};

/// Results kept from one `rg` run; the rest is not read (rg then stops on a closed pipe).
const MAX_RESULTS: usize = 10_000;
/// Lines kept on each side of the selected row's line for the preview.
const CONTEXT: usize = 5;
const RECENT_MAX: usize = 200;

/// A running search, `rg` or a pipeline (`fd | fzf`): a thread reads its lines and sends rows in
/// batches, waking the UI.
pub struct Job {
    _children: Children,
    rx: mpsc::Receiver<Vec<(String, Loc)>>,
}

#[derive(Debug, Default)]
pub(crate) struct Children(Vec<Child>);

impl Drop for Children {
    fn drop(&mut self) {
        for c in &mut self.0 {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Children {
    /// Runs `cmds`, each reading what the one before writes, and gives the last one's output.
    pub(crate) fn pipe(cmds: Vec<Command>) -> std::io::Result<(Self, ChildStdout)> {
        let mut children = Children(Vec::new());
        let mut out = None;
        for mut c in cmds {
            c.stdin(out.take().map_or(Stdio::null(), Stdio::from)).stdout(Stdio::piped()).stderr(Stdio::null());
            let mut child = c.spawn().map_err(|e| std::io::Error::other(format!("{}: {e}", c.get_program().display())))?;
            out = child.stdout.take();
            children.0.push(child);
        }
        Ok((children, out.expect("a command, piped")))
    }
}

type Wake = Option<Arc<dyn Fn() + Send + Sync>>;

/// Runs `cmds`, each reading what the one before writes; `parse` makes a row of a line of the last one's.
fn spawn(cmds: Vec<Command>, parse: impl Fn(&str) -> Option<(String, Loc)> + Send + 'static, wake: Wake) -> std::io::Result<Job> {
    let (children, out) = Children::pipe(cmds)?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut batch = Vec::new();
        let mut sent = Instant::now();
        let mut n = 0;
        let send = |batch: &mut Vec<_>| {
            let ok = tx.send(std::mem::take(batch)).is_ok();
            if let Some(w) = &wake {
                w();
            }
            ok
        };
        for line in BufReader::new(out).split(b'\n').map_while(Result::ok) {
            let Some(row) = parse(&String::from_utf8_lossy(&line)) else { continue };
            batch.push(row);
            n += 1;
            // shortcut: a batch goes out on the line after 30 ms, so a slow search's last few rows wait for the next line or the end.
            if n >= MAX_RESULTS || sent.elapsed() > Duration::from_millis(30) {
                if !send(&mut batch) {
                    return;
                }
                sent = Instant::now();
            }
            if n >= MAX_RESULTS {
                return;
            }
        }
        send(&mut batch);
    });
    Ok(Job { _children: children, rx })
}

/// `program args…` in `dir` (empty: the working directory).
fn command(program: &str, args: &[&str], dir: &Path) -> Command {
    let mut c = Command::new(program);
    c.args(args);
    if !dir.as_os_str().is_empty() {
        c.current_dir(dir);
    }
    c
}

/// A line of `rg --files` or `fd` run in `dir`.
fn parse_file(line: &str, dir: &Path) -> Option<(String, Loc)> {
    (!line.is_empty()).then(|| (line.to_string(), Loc::file(dir.join(line))))
}

/// A line of `rg --vimgrep`: `path:line:col:text`, col a 1-based byte column.
fn parse_grep(line: &str, dir: &Path) -> Option<(String, Loc)> {
    // shortcut: a path containing `:` is split wrong; switch to `rg --json` if that ever matters.
    let mut it = line.splitn(4, ':');
    let (path, l, c, text) = (it.next()?, it.next()?.parse::<usize>().ok()?, it.next()?.parse::<usize>().ok()?, it.next()?);
    let col = text.get(..c.saturating_sub(1)).map_or(0, |s| s.chars().count());
    Some((text.trim().to_string(), Loc::new(dir.join(path), l.saturating_sub(1), col, 0)))
}

fn same(a: &Path, b: &Path) -> bool {
    abs(a) == abs(b)
}

/// Lines `from..from + n` of a file, from its buffer when it is open.
fn lines(e: &Editor, path: &Path, from: usize, n: usize) -> Vec<String> {
    if let Some(b) = e.buffers.iter().find(|b| b.path.as_deref().is_some_and(|p| same(p, path))) {
        let end = (from + n).min(b.rope.len_lines());
        return (from.min(end)..end).map(|l| b.rope.line(l).to_string().trim_end_matches(['\n', '\r']).to_string()).collect();
    }
    if path.is_dir() {
        return crate::palette::list_dir(&path.to_string_lossy()).into_iter().take(n).collect();
    }
    if !path.is_file() {
        return Vec::new(); // reading a named pipe would wait forever
    }
    let Ok(f) = std::fs::File::open(path) else { return Vec::new() };
    BufReader::new(f).split(b'\n').map_while(Result::ok).skip(from).take(n).map(|l| String::from_utf8_lossy(&l).trim_end_matches('\r').to_string()).collect()
}

impl Editor {
    /// Opens a picker over `rows`.
    pub(crate) fn open_picker(&mut self, kind: Kind, rows: Vec<(String, Loc)>) {
        self.palette = Some(Palette::picker(kind, rows));
    }

    /// `SPC e`: the focused buffer's diagnostics, or with `project` every file's, most severe first.
    pub(crate) fn open_diagnostics(&mut self, project: bool, severity: u8) {
        let cur = self.view().buf;
        let mut rows = Vec::new();
        for (_, b) in self.buffers.iter().enumerate().filter(|(bi, _)| project || *bi == cur) {
            let Some(path) = &b.path else { continue };
            for d in &b.diagnostics {
                let (l, c) = line_col(&b.rope, d.start.min(b.rope.len_chars()));
                rows.push((d.message.lines().next().unwrap_or_default().to_string(), Loc::new(abs(path), l, c, d.severity)));
            }
        }
        if project {
            rows.extend(self.lsp.files.values().flatten().cloned());
        }
        rows.sort_by(|a, b| (a.1.sev, &a.1.path, a.1.line, a.1.col).cmp(&(b.1.sev, &b.1.path, b.1.line, b.1.col)));
        self.open_picker(Kind::Diagnostics, rows);
        if let Some(p) = &mut self.palette {
            (p.project, p.severity) = (project, severity);
            p.refresh();
        }
    }

    /// Several places (references, definitions): a picker titled `what`, rows showing each
    /// place's line. One place is jumped to.
    pub(crate) fn show_locations(&mut self, what: &'static str, places: Vec<(PathBuf, usize, usize)>) {
        if let [(path, line, col)] = &places[..] {
            return self.jump_to(&path.clone(), *line, *col);
        }
        let mut files: HashMap<PathBuf, Vec<String>> = HashMap::new();
        let rows = places
            .into_iter()
            .map(|(path, line, col)| {
                // shortcut: reads each file whole (once); fine for reference lists, stream if a list ever spans huge files.
                let text = files.entry(path.clone()).or_insert_with(|| lines(self, &path, 0, usize::MAX)).get(line).map_or("", |s| s.trim()).to_string();
                (text, Loc::new(path, line, col, 0))
            })
            .collect();
        self.open_picker(Kind::Locations(what), rows);
    }

    /// `SPC f f`: files under the working directory, hidden ones too, as `.gitignore` allows.
    fn open_files(&mut self) {
        self.open_picker(Kind::Files, Vec::new());
        let job = spawn(vec![command("rg", &["--files", "--hidden", "-g", "!.git"], Path::new(""))], |l| parse_file(l, Path::new("")), self.lsp.wake.clone());
        self.start_job(job);
    }

    /// `SPC f g`: grep the working directory; the search reruns as the pattern changes.
    fn open_grep(&mut self) {
        self.open_picker(Kind::Grep, Vec::new());
    }

    /// The file manager's searches, in the folder it shows (else the working directory): names by
    /// `fd`'s regex, or fuzzily by `fzf`, which unlike the picker's own matcher sees every file
    /// and not only the first `MAX_RESULTS`; or text by `rg`.
    pub(crate) fn files_search_in(&mut self, kind: Kind) {
        let (dir, hidden) = self.files.as_ref().map_or_else(|| (std::env::current_dir().unwrap_or_default(), false), |fm| (fm.dir.clone(), fm.hidden));
        self.open_picker(kind, Vec::new());
        if let Some(p) = &mut self.palette {
            (p.dir, p.hidden) = (dir, hidden);
        }
        self.picker_input_changed();
    }

    /// `Z`: the folders `zoxide` knows, the most visited first. It is only asked, never told.
    pub(crate) fn files_visited(&mut self) {
        let here = self.files.as_ref().map_or_else(String::new, |fm| fm.dir.to_string_lossy().into_owned());
        self.open_picker(Kind::FilesVisited, Vec::new());
        let parse = |l: &str| (!l.is_empty()).then(|| (crate::palette::tilde(Path::new(l)), Loc::file(PathBuf::from(l))));
        let job = spawn(vec![command("zoxide", &["query", "--list", "--exclude", &here], Path::new(""))], parse, self.lsp.wake.clone());
        self.start_job(job);
    }

    /// The picker's input changed: Grep and the file manager's searches run again.
    pub(crate) fn picker_input_changed(&mut self) {
        self.ex_nav = None;
        self.ex_candidates();
        self.search_typed();
        self.substitute_typed();
        let Some(p) = self.palette.as_mut().filter(|p| matches!(p.kind, Kind::Grep | Kind::FilesFind | Kind::FilesJump)) else { return };
        p.job = None;
        let (pattern, dir) = (p.input.clone(), p.dir.clone());
        if p.kind == Kind::Grep {
            p.clear();
            if pattern.is_empty() {
                return;
            }
            let rg = command("rg", &["--vimgrep", "--smart-case", "--hidden", "-g", "!.git", "-M", "500", "--", &pattern], &dir);
            let job = spawn(vec![rg], move |l| parse_grep(l, &dir), self.lsp.wake.clone());
            return self.start_job(job);
        }
        // The rows there are stay, filtered here, until the new ones come: no flicker.
        p.stale = true;
        p.refresh();
        let mut fd = command("fd", &["--color", "never"], &dir);
        if p.hidden {
            fd.args(["--hidden", "--exclude", ".git"]);
        }
        let cmds = match p.kind {
            Kind::FilesFind => {
                fd.args(["--", &pattern]);
                vec![fd]
            }
            _ if pattern.is_empty() => vec![fd],
            _ => vec![fd, command("fzf", &[&format!("--filter={pattern}")], &dir)],
        };
        let job = spawn(cmds, move |l| parse_file(l, &dir), self.lsp.wake.clone());
        self.start_job(job);
    }

    fn start_job(&mut self, job: std::io::Result<Job>) {
        match job {
            Ok(j) => {
                if let Some(p) = &mut self.palette {
                    p.job = Some(j);
                }
            }
            Err(e) => {
                self.palette = None;
                self.message = e.to_string();
            }
        }
    }

    /// Takes the open picker's new results. True when there were any.
    pub fn picker_poll(&mut self) -> bool {
        let Some(p) = &mut self.palette else { return false };
        let Some(job) = &p.job else { return false };
        let batches: Vec<_> = job.rx.try_iter().collect();
        let any = batches.iter().any(|b| !b.is_empty());
        // The last batch comes even when empty: then nothing was found.
        let fresh = !batches.is_empty() && std::mem::take(&mut p.stale);
        if fresh {
            p.clear();
        }
        if any {
            p.extend(batches.into_iter().flatten().collect());
        }
        any || fresh
    }

    /// `SPC f o`: files opened before, most recent first.
    fn open_recent(&mut self) {
        let rows = self.recent().into_iter().map(|(p, _)| p).filter(|p| p.exists()).map(|p| (crate::palette::display(&p), Loc::file(p))).collect();
        self.open_picker(Kind::Recent, rows);
    }

    /// `SPC b l`: the open buffers.
    fn open_buffers(&mut self) {
        let rows = self
            .buffers
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let sel = if i == self.view().buf { self.view().sel } else { b.last_sel };
                let (l, c) = line_col(&b.rope, sel.head.min(b.rope.len_chars()));
                (b.name(), b.path.clone().map_or_else(|| Loc::file(PathBuf::new()), |p| Loc::new(p, l, c, 0)))
            })
            .collect();
        self.open_picker(Kind::Buffers, rows);
    }

    /// Files opened before, most recent first, with when (seconds since 1970). A line is the path,
    /// a tab and the time; older versions wrote the path alone.
    pub(crate) fn recent(&self) -> Vec<(PathBuf, Option<u64>)> {
        let Some(f) = &self.recent_file else { return Vec::new() };
        std::fs::read_to_string(f).unwrap_or_default().lines().filter(|l| !l.is_empty()).map(|l| match l.rsplit_once('\t').and_then(|(p, t)| Some((p, t.parse().ok()?))) {
            Some((p, t)) => (PathBuf::from(p), Some(t)),
            None => (PathBuf::from(l), None),
        }).collect()
    }

    /// Puts `path` first in the recent files list (when the app gave one).
    pub fn remember(&mut self, path: &Path) {
        let Some(f) = self.recent_file.clone() else { return };
        let path = abs(path);
        let mut list = self.recent();
        list.retain(|(p, _)| *p != path);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs());
        list.insert(0, (path, now));
        list.truncate(RECENT_MAX);
        let text: String = list.iter().map(|(p, t)| format!("{}{}\n", p.display(), t.map_or(String::new(), |t| format!("\t{t}")))).collect();
        if let Err(e) = f.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&f, text)) {
            self.message = format!("{}: {e}", f.display());
        }
    }

    /// Enter in a picker.
    pub(crate) fn picker_accept(&mut self, p: &Palette) {
        let Some(&(i, _)) = p.matches.get(p.selected) else { return };
        if p.kind == Kind::Buffers {
            return self.go_to_buffer(i);
        }
        let loc = &p.locs[i];
        if matches!(p.kind, Kind::FilesFind | Kind::FilesJump | Kind::FilesVisited) {
            return self.files_reveal(&loc.path.clone());
        }
        self.jump_to(&loc.path, loc.line, loc.col);
    }

    /// Opens `path` (unless it is the focused buffer's) and puts the cursor at line, char column.
    pub(crate) fn jump_to(&mut self, path: &Path, line: usize, col: usize) {
        if !self.buf().path.as_deref().is_some_and(|p| same(p, path)) {
            self.open_path(&path.to_string_lossy());
            if !self.buf().path.as_deref().is_some_and(|p| same(p, path)) {
                return; // could not open: open_path said why
            }
        } else {
            self.jump(|e| e.cursor_to(line, col));
            return;
        }
        self.cursor_to(line, col);
    }

    fn cursor_to(&mut self, line: usize, col: usize) {
        let rope = &self.buf().rope;
        let l = line.min(rope.len_lines() - 1);
        let c = rope.line_to_char(l) + col.min(line_len(rope, l));
        self.set_sel(Sel::at(c));
        self.clamp_cursor();
    }

    /// Before drawing: the picker's preview (when the selection moved to another row) and the
    /// file manager's, with syntax colors, and the key hints from the keymap.
    pub fn prepare_overlays(&mut self) {
        self.picker_preview();
        if let Some(fm) = self.files.as_mut().filter(|fm| fm.hl_stale) {
            fm.hl_stale = false;
            if let (crate::fm::Preview::Text(lines), Some(path)) = (&fm.preview, fm.selected_path()) {
                let lines = lines.clone();
                let hl = self.highlight_preview(&path, 0, &lines);
                if let Some(fm) = &mut self.files {
                    fm.preview_hl = hl;
                }
            }
        }
        // shortcut: hints are read once per palette or file manager; one open while the keymap reloads keeps the old keys.
        let hints = |e: &Editor, chain: &[&str], spec: &[(&[&'static str], &'static str)]| -> Vec<crate::keymap::Hint> {
            spec.iter().filter_map(|(cmds, label)| Some((cmds.iter().map(|c| e.keymaps.hint_for(chain, c)).collect::<Option<Vec<_>>>()?.join(" "), *label, *cmds.first()?))).collect()
        };
        if let Some(p) = self.palette.as_ref().filter(|p| p.hints.is_empty() && (p.is_picker() || matches!(p.kind, Kind::Keymap | Kind::About | Kind::Color))) {
            let move_ = (&["palette.next", "palette.prev"][..], "move");
            let close = (&["palette.close"][..], "close");
            let h = match p.kind {
                Kind::Diagnostics => hints(self, &["picker", "palette"], &[move_, (&["palette.accept"], "jump"), (&["picker.only_errors", "picker.only_warnings", "picker.only_info", "picker.only_hints"], "filter"), (&["picker.quick_fix"], "quick fix"), (&["picker.scope"], "scope"), close]),
                Kind::Locations(_) => hints(self, &["picker", "palette"], &[move_, (&["palette.accept"], "jump"), close]),
                Kind::Symbols => hints(self, &["palette"], &[move_, (&["palette.accept"], "jump"), close]),
                Kind::Keymap if p.searching => hints(self, &["keymap.search", "palette"], &[(&["keymap.search_done"], "keep"), (&["keymap.search_cancel"], "clear")]),
                Kind::Keymap => hints(self, &["keymap", "palette"], &[move_, (&["keymap.search"], "search"), close]),
                Kind::About => hints(self, &["keymap", "palette"], &[close]),
                Kind::Color => hints(self, &["color", "palette"], &[move_, (&["color.decrease", "color.increase"], "change"), (&["color.decrease_more", "color.increase_more"], "more"), (&["color.format"], "format"), (&["palette.accept"], "insert"), close]),
                _ => hints(self, &["palette"], &[move_, (&["palette.accept"], "open"), close]),
            };
            self.palette.as_mut().expect("checked").hints = h;
        }
        if self.files.as_ref().is_some_and(|fm| fm.hints.is_empty()) {
            let layer = self.files.as_ref().expect("checked").layer();
            let h = hints(self, &[layer], &[
                (&["files.down", "files.up"], "move"),
                (&["files.mark"], "mark"),
                (&["files.find"], "find"),
                (&["files.search"], if layer == "files" { "filter" } else { "search" }),
                (&["files.parent"], "parent"),
                (&["files.enter"], "open"),
                (&["files.new"], "new"),
                (&["files.rename"], "rename"),
                (&["files.trash"], "trash"),
                (&["files.copy", "files.cut"], "copy / cut"),
                (&["files.paste"], "paste"),
                (&["files.toggle_hidden"], "hidden"),
                (&["help.keymap"], "keys"),
                (&["files.close"], "close"),
            ]);
            self.files.as_mut().expect("checked").hints = h;
        }
    }

    /// Syntax colors for `lines` (from line `first`) of the file at `path`: from its buffer's tree
    /// when it is open, else from the file parsed whole, else (a big file) from the lines alone.
    fn highlight_preview(&mut self, path: &Path, first: usize, lines: &[String]) -> Option<crate::syntax::Highlighted> {
        if let Some(b) = self.buffers.iter_mut().find(|b| b.path.as_deref().is_some_and(|p| same(p, path))) {
            let syn = b.syntax.as_mut()?;
            syn.parse(&b.rope);
            return Some(crate::syntax::highlight_rope(syn.lang.clone(), syn.tree.as_ref()?, &b.rope, first, lines.len()));
        }
        let lang = self.languages.for_path(path)?.ok()?;
        // shortcut: the whole-file parse runs on the UI thread when the selection moves (files up to 256 KiB); move it to a thread if it shows in key latency.
        crate::syntax::highlight_file(lang.clone(), path, first, lines.len()).or_else(|| Some(crate::syntax::highlight_lines(lang, lines)))
    }

    /// Loads the lines around the selected picker row (with syntax colors), when the selection
    /// moved to another row.
    fn picker_preview(&mut self) {
        let Some(p) = &self.palette else { return };
        let item = p.matches.get(p.selected).map(|m| m.0);
        if p.preview_of == item {
            return;
        }
        let path = p.selected_loc().filter(|l| !l.path.as_os_str().is_empty()).map(|l| l.path.clone());
        let (text, at) = match p.selected_loc().filter(|l| !l.path.as_os_str().is_empty()) {
            Some(l) if l.pos.is_empty() => (lines(self, &l.path, 0, 2 * CONTEXT + 1), None),
            Some(l) => {
                let from = l.line.saturating_sub(CONTEXT);
                (lines(self, &l.path, from, 2 * CONTEXT + 1), Some(l.line - from))
            }
            None => (Vec::new(), None),
        };
        let first = at.map_or(0, |a| p.selected_loc().map_or(0, |l| l.line - a));
        let hl = path.and_then(|path| self.highlight_preview(&path, first, &text));
        let p = self.palette.as_mut().expect("checked");
        (p.preview, p.preview_line, p.preview_of, p.preview_hl) = (text, at, item, hl);
    }

    /// Errors and warnings in every file, for the status line.
    pub fn diagnostic_counts(&self) -> [usize; 2] {
        let mut n = [0; 2];
        let sevs = self.buffers.iter().flat_map(|b| b.diagnostics.iter().map(|d| d.severity)).chain(self.lsp.files.values().flatten().map(|r| r.1.sev));
        for s in sevs.filter(|s| (1..=2).contains(s)) {
            n[s as usize - 1] += 1;
        }
        n
    }

    /// The picker's severity chip: shows only `sev`, or everything when it already did.
    fn picker_filter(&mut self, sev: u8) {
        if let Some(p) = self.palette.as_mut().filter(|p| p.kind == Kind::Diagnostics) {
            p.severity = if p.severity == sev { 0 } else { sev };
            p.refresh();
        }
    }

    /// Tab in the diagnostics picker: buffer or project.
    fn picker_scope(&mut self) {
        if let Some(p) = self.palette.as_ref().filter(|p| p.kind == Kind::Diagnostics) {
            let (project, sev) = (!p.project, p.severity);
            self.open_diagnostics(project, sev);
        }
    }

    /// `a` in the diagnostics picker: jump to the selected one and list its code actions.
    fn picker_quick_fix(&mut self) {
        let Some(p) = self.palette.take_if(|p| p.kind == Kind::Diagnostics) else { return };
        self.picker_accept(&p);
        self.fade_out(p);
        if let Some(cmd) = self.registry.get("lsp.code_action") {
            cmd(self);
        }
    }
}

pub(crate) fn commands(m: &mut HashMap<&'static str, crate::editor::Command>) {
    let cmds: [(&'static str, crate::editor::Command); 12] = [
        ("diagnostic.list", |e| e.open_diagnostics(false, 0)),
        ("find.files", Editor::open_files),
        ("find.grep", Editor::open_grep),
        ("find.recent", Editor::open_recent),
        ("buffer.list", Editor::open_buffers),
        ("picker.show_all", |e| e.picker_filter(0)),
        ("picker.only_errors", |e| e.picker_filter(1)),
        ("picker.only_warnings", |e| e.picker_filter(2)),
        ("picker.only_info", |e| e.picker_filter(3)),
        ("picker.only_hints", |e| e.picker_filter(4)),
        ("picker.scope", Editor::picker_scope),
        ("picker.quick_fix", Editor::picker_quick_fix),
    ];
    m.extend(cmds);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{buffer::Buffer, lsp::Diagnostic};

    struct NoClip;
    impl crate::editor::Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    #[test]
    fn diagnostics_and_buffer_pickers_by_keys() {
        let d = |start, severity| Diagnostic { start, end: start + 1, severity, message: format!("d{start}\nmore"), raw: serde_json::Value::Null };
        let mut b = Buffer::new("one\ntwo\nthree\n", Some(PathBuf::from("/nonexistent/a.rs")));
        b.diagnostics = vec![d(5, 2), d(9, 1)];
        let mut e = Editor::new(vec![b, Buffer::new("x", Some(PathBuf::from("/nonexistent/b.rs")))], Box::new(NoClip));
        e.lsp.files.insert("/nonexistent/c.rs".into(), vec![("far".into(), Loc::new("/nonexistent/c.rs".into(), 0, 0, 1))]);
        assert_eq!(e.diagnostic_counts(), [2, 1]);
        for k in ["space", "e"] {
            e.key(k, Some(" "));
        }
        let p = e.palette.as_ref().expect("SPC e opens the list");
        assert_eq!((p.selected_item(), p.counts), (Some("d9"), [2, 1, 1, 0, 0]), "errors first, first message line");
        e.key("w", Some("w"));
        e.key("x", Some("x")); // not typed: this picker has no input
        let p = e.palette.as_ref().unwrap();
        assert_eq!((p.selected_item(), p.input.as_str()), (Some("d5"), ""));
        e.key("tab", None);
        assert_eq!(e.palette.as_ref().map(|p| (p.project, p.severity, p.counts[0])), Some((true, 2, 3)));
        e.key("e", Some("e"));
        assert_eq!(e.palette.as_ref().map(|p| p.matches.len()), Some(2), "errors of a.rs and c.rs");
        e.key("enter", None);
        assert!(e.palette.is_none());
        assert_eq!(e.view().sel.head, 9, "jumped to line 3, col 2");
        for k in ["space", "b", "l"] {
            e.key(k, Some(k));
        }
        e.key("b", Some("b"));
        e.key("enter", None);
        assert_eq!(e.view().buf, 1, "typed `b` picked b.rs");
    }

    #[test]
    fn file_manager_searches_with_fd_fzf_and_rg() {
        let root = std::env::temp_dir().join(format!("prowl-fmfd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        for f in ["main.rs", "src/deep/needle.rs", "src/other.txt", ".hidden.rs"] {
            std::fs::write(root.join(f), format!("text of {f}\n")).unwrap();
        }
        assert!(Command::new("mkfifo").arg(root.join("pipe")).status().unwrap().success());
        let mut e = Editor::new(vec![Buffer::open(&root.join("main.rs")).unwrap()], Box::new(NoClip));
        // Presses `ks`, waits for the search they started, and gives the rows, sorted.
        let press = |e: &mut Editor, ks: &[&str]| {
            for k in ks {
                e.key(k, (k.chars().count() == 1).then_some(*k));
            }
            let t = Instant::now();
            while e.palette.as_ref().is_some_and(|p| p.stale) || (e.palette.as_ref().is_some_and(|p| p.kind == Kind::Grep && p.matches.is_empty() && !p.input.is_empty())) {
                assert!(t.elapsed() < Duration::from_secs(10), "no answer");
                e.picker_poll();
                std::thread::sleep(Duration::from_millis(1));
            }
            // The rest of what came in more than one batch.
            std::thread::sleep(Duration::from_millis(50));
            e.picker_poll();
            e.prepare_overlays(); // the preview of a named pipe must not wait for it
            let p = e.palette.as_ref();
            let mut rows: Vec<String> = p.map(|p| p.matches.iter().map(|m| p.item(m.0).to_string()).collect()).unwrap_or_default();
            rows.sort();
            rows
        };
        assert_eq!(press(&mut e, &["space", ".", "s"]), ["main.rs", "pipe", "src/", "src/deep/", "src/deep/needle.rs", "src/other.txt"]);
        assert_eq!(press(&mut e, &["p", "i"]), ["pipe"]);
        assert_eq!(press(&mut e, &["backspace", "backspace", "r", "s", "$"]), ["main.rs", "src/deep/needle.rs"], "a regex");
        assert!(press(&mut e, &["x"]).is_empty());
        let on = |e: &Editor| e.files.as_ref().unwrap().selected_path();
        press(&mut e, &["escape", "z"]);
        assert_eq!(press(&mut e, &["s", "d", "n", "d", "l"]), ["src/deep/needle.rs"], "fuzzy");
        press(&mut e, &["enter"]);
        assert_eq!((on(&e), e.palette.is_none()), (Some(root.join("src/deep/needle.rs")), true));
        press(&mut e, &["h", "h", ".", "s"]);
        assert_eq!(press(&mut e, &["h", "i", "d"]), [".hidden.rs"], "dotfiles when they are shown");
        press(&mut e, &["escape", "S"]);
        assert_eq!(press(&mut e, &["o", "t", "h", "e", "r"]), ["text of src/other.txt"]);
        press(&mut e, &["enter"]);
        assert_eq!((e.buf().name(), e.files.is_none()), ("other.txt".into(), true));
        // `g space`: a path, folders completed.
        press(&mut e, &["space", ".", "g", "space"]);
        let p = e.palette.as_mut().unwrap();
        assert!(p.input.ends_with("/src/"), "{}", p.input);
        p.input = format!("{}/", root.display());
        p.refresh();
        assert_eq!(press(&mut e, &["d"]), Vec::<String>::new());
        let p = e.palette.as_mut().unwrap();
        p.input = format!("{}/sr", root.display());
        p.refresh();
        press(&mut e, &["enter"]);
        assert_eq!(e.files.as_ref().unwrap().dir, root.join("src"));
        e.files_reveal(&root.join(".hidden.rs"));
        assert_eq!(on(&e), Some(root.join(".hidden.rs")));
        e.files_reveal(&root.join("gone"));
        assert!(e.message.contains("gone"), "{}", e.message);
        e.files_reveal(&root.join("pipe"));
        assert_eq!(on(&e), Some(root.join("pipe")), "selecting a named pipe does not hang");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn parses_rg_lines() {
        let (text, loc) = parse_grep("src/a.rs:12:9:    let ñ = foo();", Path::new("")).unwrap();
        assert_eq!((text.as_str(), loc.line, loc.col, loc.pos.as_str()), ("let ñ = foo();", 11, 8, "12:9"));
        let (_, loc) = parse_grep("a.rs:1:7:ñañ x", Path::new("/d")).unwrap();
        assert_eq!(loc.path, Path::new("/d/a.rs"));
        assert_eq!(loc.col, 4, "byte column 7 is the 5th char");
        assert!(parse_grep("garbage", Path::new("")).is_none());
        assert_eq!(parse_file("src/main.rs", Path::new("")).unwrap().0, "src/main.rs");
    }
}
