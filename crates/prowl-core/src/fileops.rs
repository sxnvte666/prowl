//! The file manager's copies, moves, trashing and deleting, on a thread (decision 0023): one at a
//! time in the order asked for, with progress, and `files.stop` to stop the running one.

use std::{
    collections::VecDeque,
    io::{BufReader, Error, ErrorKind, Read, Result},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
};

use crate::{archive, editor::Editor, fm::said, lsp::abs};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Op {
    /// Into a folder, over what is there with `true` (else a taken name gets `_1`, `_2`, …).
    Copy(PathBuf, bool),
    Move(PathBuf, bool),
    Trash,
    Delete,
    /// Archives, each into the folder.
    Extract(PathBuf),
}

/// How far a task is, in bytes copied or percent extracted (0 of 0: not known), and whether it is to stop.
#[derive(Default)]
struct Progress {
    done: AtomicU64,
    total: AtomicU64,
    stop: AtomicBool,
}

/// What a finished task tells: the new path of each entry copied or moved, and what went wrong.
type Done = (Vec<(PathBuf, PathBuf)>, Vec<String>);

struct Running {
    op: Op,
    paths: Vec<PathBuf>,
    progress: Arc<Progress>,
    rx: mpsc::Receiver<Done>,
    /// The entry selected when it started: the selection follows a paste only if it stayed there.
    selected: Option<PathBuf>,
}

/// The running file operation and those waiting for it.
// shortcut: one at a time, so two never fight over a name; run them side by side if a small one waiting for a big copy gets annoying.
#[derive(Default)]
pub struct Tasks {
    running: Option<Running>,
    queue: VecDeque<(Op, Vec<PathBuf>)>,
}

impl Tasks {
    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    /// `copying 3 entries 42%, 1 waiting`; empty with nothing to do.
    pub(crate) fn text(&self) -> String {
        let Some(r) = &self.running else { return String::new() };
        let (done, total) = (r.progress.done.load(Relaxed), r.progress.total.load(Relaxed));
        let percent = (done * 100).checked_div(total).map_or(String::new(), |n| format!(" {}%", n.min(100)));
        let waiting = if self.queue.is_empty() { String::new() } else { format!(", {} waiting", self.queue.len()) };
        format!("{} {}{percent}{waiting}", r.op.doing(), said(&r.paths).unwrap_or_default())
    }
}

impl Op {
    fn doing(&self) -> &'static str {
        match self {
            Op::Copy(..) => "copying",
            Op::Move(..) => "moving",
            Op::Trash => "trashing",
            Op::Delete => "deleting",
            Op::Extract(_) => "extracting",
        }
    }

    fn did(&self) -> &'static str {
        match self {
            Op::Copy(..) => "pasted",
            Op::Move(..) => "moved",
            Op::Trash => "trashed",
            Op::Delete => "deleted",
            Op::Extract(_) => "extracted",
        }
    }
}

/// The thread's side of a task: counts what is copied and wakes the UI, at most ten times a second.
struct Worker {
    progress: Arc<Progress>,
    wake: crate::fm::Wake,
    woke: Instant,
}

impl Worker {
    /// `n` more bytes are copied. An error once the task is to stop.
    fn copied(&mut self, n: u64) -> Result<()> {
        self.progress.done.fetch_add(n, Relaxed);
        if let Some(w) = self.wake.as_ref().filter(|_| self.woke.elapsed() > Duration::from_millis(100)) {
            self.woke = Instant::now();
            w();
        }
        if self.progress.stop.load(Relaxed) { Err(Error::new(ErrorKind::Interrupted, "stopped")) } else { Ok(()) }
    }

    fn run(&mut self, op: &Op, paths: &[PathBuf]) -> Done {
        let (mut to, mut failed) = (Vec::new(), Vec::new());
        if *op == Op::Trash {
            match Command::new("gio").arg("trash").arg("--").args(paths).output() {
                Ok(o) if o.status.success() => {}
                Ok(o) => failed.push(format!("trash: {}", String::from_utf8_lossy(&o.stderr).trim())),
                Err(e) => failed.push(format!("trash needs gio: {e}")),
            }
            return (to, failed);
        }
        if matches!(op, Op::Copy(..)) {
            self.progress.total.store(paths.iter().map(|p| size(p)).sum(), Relaxed);
        }
        if matches!(op, Op::Extract(_)) {
            self.progress.total.store(100 * paths.len() as u64, Relaxed);
        }
        for (i, p) in paths.iter().enumerate() {
            let r = self.copied(0).and_then(|_| match op {
                Op::Copy(dir, over) => self.paste(p, dir, false, *over).map(|t| to.push((p.clone(), t))),
                Op::Move(dir, over) => self.paste(p, dir, true, *over).map(|t| to.push((p.clone(), t))),
                Op::Extract(dir) => self.extract(p, dir, 100 * i as u64).map(|t| to.push((p.clone(), t))),
                Op::Trash | Op::Delete => remove_all(p),
            });
            if let Err(e) = r {
                failed.push(format!("{}: {e}", p.display()));
                if self.progress.stop.load(Relaxed) {
                    break;
                }
            }
        }
        (to, failed)
    }

    /// Copies or moves `from` into `dir`; a taken name gets `_1`, `_2`, ..., or with `over` what
    /// has it is replaced (folders are merged).
    fn paste(&mut self, from: &Path, dir: &Path, cut: bool, over: bool) -> Result<PathBuf> {
        let name = from.file_name().ok_or(ErrorKind::InvalidInput)?.to_string_lossy().into_owned();
        // Compared without symlinks in the way: a folder reached by one is the same folder.
        let real = std::fs::canonicalize(dir)?;
        let from = &std::fs::canonicalize(from.parent().unwrap_or(from))?.join(&name);
        if (cut || over) && *from == real.join(&name) {
            return Err(Error::other("is here already"));
        }
        let new = if over { name } else { free_name(&real, &name) };
        let to = real.join(&new);
        if to.starts_with(from) {
            return Err(Error::other("cannot paste a directory into itself"));
        }
        if from.starts_with(&to) {
            return Err(Error::other("cannot replace the folder it is in"));
        }
        if !cut {
            self.copy_all(from, &to, over)?;
        } else if let Err(e) = std::fs::rename(from, &to) {
            // Another file system, or a folder over one with files in it: copy, then remove the original.
            if !matches!(e.kind(), ErrorKind::CrossesDevices | ErrorKind::DirectoryNotEmpty | ErrorKind::AlreadyExists) {
                return Err(e);
            }
            self.progress.total.fetch_add(size(from), Relaxed);
            self.copy_all(from, &to, over)?;
            remove_all(from)?;
        }
        Ok(dir.join(new))
    }

    /// Copies a file, or a directory with everything in it (symlinks as links).
    fn copy_all(&mut self, from: &Path, to: &Path, over: bool) -> Result<()> {
        let meta = std::fs::symlink_metadata(from)?;
        if meta.is_dir() {
            let merge = over && std::fs::symlink_metadata(to).is_ok_and(|m| m.is_dir());
            if !merge {
                std::fs::create_dir(to)?;
            }
            for e in std::fs::read_dir(from)?.collect::<Result<Vec<_>>>()? {
                self.copy_all(&e.path(), &to.join(e.file_name()), over)?;
            }
            return if merge { Ok(()) } else { std::fs::set_permissions(to, meta.permissions()) };
        }
        // Over another file: written beside it first, so that one is whole until the new one is.
        let part = if over { to.with_file_name(format!(".prowl-part-{}", std::process::id())) } else { to.to_path_buf() };
        if meta.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(from)?, &part)?;
        } else if meta.is_file() {
            self.copy_file(from, &part, &meta)?;
        } else {
            return Err(Error::other("neither a file, a folder nor a link"));
        }
        if over {
            std::fs::rename(&part, to).inspect_err(|_| drop(std::fs::remove_file(&part)))?;
        }
        Ok(())
    }

    /// Extracts `archive` into `dir` beside what is there: its one entry, or several in a folder
    /// named after it. Unpacked in a hidden folder first, so cut short it leaves nothing.
    /// `base`: the progress so far.
    fn extract(&mut self, archive: &Path, dir: &Path, base: u64) -> Result<PathBuf> {
        let work = dir.join(free_name(dir, &format!(".prowl-extract-{}", std::process::id())));
        std::fs::create_dir(&work)?;
        let done = self.extract_in(archive, dir, &work, base);
        let cleaned = remove_all(&work);
        let to = done?;
        cleaned.map_err(|e| Error::other(format!("extracted, but {} is left: {e}", work.display())))?;
        Ok(to)
    }

    fn extract_in(&mut self, archive: &Path, dir: &Path, work: &Path, base: u64) -> Result<PathBuf> {
        let name = archive.file_name().ok_or(ErrorKind::InvalidInput)?.to_string_lossy();
        let packed = archive::is_packed_tar(&name);
        let mut root = work.join("a");
        self.unpack(archive, &root, base, if packed { 50 } else { 100 })?;
        let inside = |root: &Path| std::fs::read_dir(root)?.map(|e| Ok(e?.path())).collect::<Result<Vec<_>>>();
        if let (true, [tar]) = (packed, &inside(&root)?[..]) {
            root = work.join("b");
            self.unpack(tar, &root, base + 50, 50)?;
        }
        let (from, name) = match &inside(&root)?[..] {
            [] => return Err(Error::other("nothing in it")),
            [one] => (one.clone(), one.file_name().unwrap_or_default().to_string_lossy().into_owned()),
            _ => (root, archive::stem(&name).to_string()),
        };
        let to = dir.join(free_name(dir, &name));
        std::fs::rename(from, &to)?;
        Ok(to)
    }

    /// Runs `7z x` into the new folder `into`, taking the progress from `base` up by `span`.
    fn unpack(&mut self, file: &Path, into: &Path, base: u64, span: u64) -> Result<()> {
        std::fs::create_dir(into)?;
        let mut out = std::ffi::OsString::from("-o");
        out.push(into);
        // No wildcards in the name, no asking for a password, progress and errors on stdout.
        let args = ["x", "-aou", "-sccUTF-8", "-bso0", "-bsp1", "-bse1", "-spd", "-p"];
        let mut child = Command::new("7z").args(args).arg(out).arg("--").arg(file).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| Error::other(format!("7z: {e}")))?;
        let (out, progress) = (child.stdout.take().expect("piped"), self.progress.clone());
        // `45% 12 - name`, wiped with backspaces; the rest is errors.
        let reader = std::thread::spawn(move || {
            let (mut said, mut word) = (String::new(), Vec::new());
            for b in BufReader::new(out).bytes().map_while(Result::ok) {
                if !matches!(b, b'\n' | b'\r' | 8) {
                    word.push(b);
                    continue;
                }
                let text = String::from_utf8_lossy(&word);
                match text.split_once('%').and_then(|(n, _)| n.trim().parse::<u64>().ok()) {
                    Some(n) => progress.done.store(base + n.min(100) * span / 100, Relaxed),
                    None if said.len() < 4096 && !text.trim().is_empty() => said = said + text.trim() + "\n",
                    None => {}
                }
                word.clear();
            }
            said
        });
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break s;
            }
            if let Err(e) = self.copied(0) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let said = reader.join().unwrap_or_default();
        // 1: only warnings.
        if matches!(status.code(), Some(0 | 1)) { Ok(()) } else { Err(Error::other(archive::why(&said))) }
    }

    /// Copies a file's bytes and permissions to `to`, which must be new; cut short, it is removed.
    fn copy_file(&mut self, from: &Path, to: &Path, meta: &std::fs::Metadata) -> Result<()> {
        const CHUNK: u64 = 8 << 20;
        let mut src = std::fs::File::open(from)?;
        let mut dst = std::fs::OpenOptions::new().write(true).create_new(true).mode(meta.permissions().mode() & 0o777).open(to)?;
        let mut copy = || {
            loop {
                let n = std::io::copy(&mut (&mut src).take(CHUNK), &mut dst)?;
                if n == 0 {
                    return dst.set_permissions(meta.permissions());
                }
                self.copied(n)?;
            }
        };
        copy().inspect_err(|_| drop(std::fs::remove_file(to)))
    }
}

/// Something has this name, a broken symlink too.
pub(crate) fn taken(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// `name`, or with `_1`, `_2`, ... before its extension when `dir` has one like it.
pub(crate) fn free_name(dir: &Path, name: &str) -> String {
    let (stem, ext) = match name.rsplit_once('.').filter(|(s, _)| !s.is_empty()) {
        Some((s, e)) => (s, format!(".{e}")),
        None => (name, String::new()),
    };
    let mut new = name.to_string();
    for n in 1.. {
        if !taken(&dir.join(&new)) {
            break;
        }
        new = format!("{stem}_{n}{ext}");
    }
    new
}

/// The bytes in a file, or in all files of a directory.
fn size(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::read_dir(path).map_or(0, |d| d.flatten().map(|e| size(&e.path())).sum()),
        Ok(m) if m.is_file() => m.len(),
        _ => 0,
    }
}

fn remove_all(path: &Path) -> Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }
}

impl Editor {
    /// Runs `op` on `paths` on a thread, after the operations asked for before.
    pub(crate) fn files_task(&mut self, op: Op, paths: Vec<PathBuf>) {
        self.file_tasks.queue.push_back((op, paths));
        self.files_task_next();
    }

    fn files_task_next(&mut self) {
        if self.file_tasks.running.is_none()
            && let Some((op, paths)) = self.file_tasks.queue.pop_front()
        {
            let (tx, rx) = mpsc::channel();
            let progress = Arc::new(Progress::default());
            let mut w = Worker { progress: progress.clone(), wake: self.lsp.wake.clone(), woke: Instant::now() };
            let (o, p) = (op.clone(), paths.clone());
            std::thread::spawn(move || {
                let _ = tx.send(w.run(&o, &p));
                if let Some(wake) = w.wake {
                    wake();
                }
            });
            let selected = self.files.as_ref().and_then(|fm| fm.selected_path());
            self.file_tasks.running = Some(Running { op, paths, progress, rx, selected });
        }
        self.files_show_task();
    }

    /// Puts the running operation in the file manager's header.
    pub(crate) fn files_show_task(&mut self) {
        let text = self.file_tasks.text();
        if let Some(fm) = &mut self.files {
            fm.task = text;
        }
    }

    /// `files.stop`: stops the running file operation and drops the waiting ones.
    pub(crate) fn files_stop(&mut self) {
        let Some(r) = &self.file_tasks.running else { return self.message = "no file operation to stop".into() };
        r.progress.stop.store(true, Relaxed);
        self.file_tasks.queue.clear();
        self.files_show_task();
    }

    /// Takes in what the file manager's threads did. True when it is to be drawn again.
    pub fn files_poll(&mut self) -> bool {
        let done = match self.file_tasks.running.as_ref().map(|r| r.rx.try_recv()) {
            Some(Ok(done)) => Some(done),
            Some(Err(mpsc::TryRecvError::Disconnected)) => Some((Vec::new(), vec!["the file operation crashed".into()])),
            _ => None,
        };
        if let Some((done, r)) = done.and_then(|d| Some((d, self.file_tasks.running.take()?))) {
            self.files_task_done(r, done);
            self.files_task_next();
            return true;
        }
        if let Some(fm) = &mut self.files {
            fm.take_states();
            fm.take_sizes();
        }
        self.files_show_task();
        self.files.is_some() // also for a preview a thread decoded
    }

    fn files_task_done(&mut self, r: Running, (to, failed): Done) {
        if matches!(r.op, Op::Move(..)) {
            for (from, to) in &to {
                self.moved(&abs(from), to);
            }
        }
        let gone: Vec<PathBuf> = r.paths.iter().filter(|p| !taken(p)).cloned().collect();
        let mut select = self.files_after(&gone);
        if let (Op::Copy(dir, _) | Op::Move(dir, _) | Op::Extract(dir), Some((_, last)), Some(fm)) = (&r.op, to.last(), &self.files)
            && fm.dir == *dir
            && fm.selected_path() == r.selected
        {
            select = last.file_name().map(|n| n.to_string_lossy().into_owned());
        }
        if let Some(fm) = &mut self.files {
            fm.marked.retain(|p| taken(p));
        }
        let msg = match (&failed[..], &to[..]) {
            ([], [(_, one)]) => format!("{} {}", r.op.did(), one.file_name().unwrap_or_default().to_string_lossy()),
            ([], _) => format!("{} {}", r.op.did(), said(&r.paths).unwrap_or_default()),
            // One line: the first, and how many more.
            ([e, more @ ..], _) => format!("{}{}", e.lines().next().unwrap_or_default(), if more.is_empty() { String::new() } else { format!(" (and {} more)", more.len()) }),
        };
        self.message = msg.clone();
        self.files_reload(select.as_deref(), msg);
    }

    /// Waits for the file manager's threads, for the tests.
    #[cfg(test)]
    pub(crate) fn files_wait(&mut self) {
        let t = Instant::now();
        while self.file_tasks.busy() || self.files.as_ref().is_some_and(|fm| fm.counting.is_some()) {
            assert!(t.elapsed() < Duration::from_secs(10), "stuck: {}", self.file_tasks.text());
            self.files_poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker() -> Worker {
        Worker { progress: Default::default(), wake: None, woke: Instant::now() }
    }

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("prowl-ops-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["from/d/sub", "to/d"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for (f, t) in [("from/a", "new"), ("from/d/x", "new"), ("from/d/sub/y", "new"), ("to/a", "old"), ("to/d/x", "old"), ("to/d/keep", "old")] {
            std::fs::write(root.join(f), t).unwrap();
        }
        std::fs::canonicalize(root).unwrap()
    }

    #[test]
    fn overwrites_and_merges_only_when_told() {
        let r = root("over");
        let read = |p: &str| std::fs::read_to_string(r.join(p)).unwrap();
        let (from, to) = (r.join("from"), r.join("to"));
        let all = [from.join("a"), from.join("d")];
        let (done, failed) = worker().run(&Op::Copy(to.clone(), false), &all);
        assert_eq!((done[0].1.clone(), done[1].1.clone(), failed), (to.join("a_1"), to.join("d_1"), vec![]));
        assert_eq!((read("to/a"), read("to/a_1"), read("to/d_1/sub/y")), ("old".into(), "new".into(), "new".into()));
        std::fs::set_permissions(from.join("a"), std::fs::Permissions::from_mode(0o600)).unwrap();
        // Moved over: a file is replaced, a folder merged, the originals are gone.
        assert_eq!(worker().run(&Op::Move(to.clone(), true), &all).1, Vec::<String>::new());
        assert_eq!((read("to/a"), read("to/d/x"), read("to/d/sub/y"), read("to/d/keep")), ("new".into(), "new".into(), "new".into(), "old".into()));
        assert_eq!(std::fs::metadata(to.join("a")).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(&from).unwrap().count(), 0);
        assert!(!std::fs::read_dir(&to).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".prowl")), "no parts left");
        std::fs::remove_dir_all(r).unwrap();
    }

    #[test]
    fn never_eats_its_own_source() {
        let r = root("self");
        std::os::unix::fs::symlink(r.join("from"), r.join("link")).unwrap();
        std::os::unix::fs::symlink(r.join("from/d"), r.join("into")).unwrap();
        for (op, path, why) in [
            (Op::Copy(r.join("link"), true), "from/a", "is here already"),
            (Op::Move(r.join("link"), true), "from/d", "is here already"),
            (Op::Move(r.join("from"), false), "from/a", "is here already"),
            (Op::Copy(r.join("into"), false), "from/d", "into itself"),
            (Op::Move(r.join("from/d/sub"), false), "from/d", "into itself"),
        ] {
            let failed = worker().run(&op, &[r.join(path)]).1;
            assert!(failed.len() == 1 && failed[0].contains(why), "{op:?}: {failed:?}");
        }
        std::fs::create_dir_all(r.join("from/d/d")).unwrap();
        assert!(worker().run(&Op::Move(r.join("from"), true), &[r.join("from/d/d")]).1[0].contains("the folder it is in"));
        assert_eq!(std::fs::read_to_string(r.join("from/a")).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(r.join("from/d/x")).unwrap(), "new");
        std::fs::remove_dir_all(r).unwrap();
    }

    #[test]
    fn extracts_beside_what_is_there() {
        let r = root("extract");
        let run = |cmd: &str, args: &[&str]| assert!(Command::new(cmd).current_dir(r.join("from")).args(args).output().unwrap().status.success(), "{cmd} {args:?}");
        run("7z", &["a", "../to/two.zip", "a", "d"]);
        run("7z", &["a", "../to/lock[*].7z", "a", "-psecret", "-mhe=on"]);
        run("tar", &["czf", "../to/d.tar.gz", "d"]);
        std::fs::write(r.join("to/bad.zip"), "junk").unwrap();
        let to = r.join("to");
        let all = ["two.zip", "d.tar.gz", "lock[*].7z", "bad.zip"].map(|n| to.join(n));
        let mut w = worker();
        let (done, failed) = w.run(&Op::Extract(to.clone()), &all);
        // Several entries in a folder named after it; one as it is, its taken name kept apart.
        assert_eq!(done.iter().map(|d| d.1.clone()).collect::<Vec<_>>(), [to.join("two"), to.join("d_1")], "{failed:?}");
        let read = |p: &str| std::fs::read_to_string(to.join(p)).unwrap();
        assert_eq!((read("two/d/sub/y"), read("d_1/sub/y"), read("d/x")), ("new".into(), "new".into(), "old".into()));
        assert!(failed.len() == 2 && failed[0].ends_with("it needs a password") && failed[1].contains("Cannot open"), "{failed:?}");
        w.progress.stop.store(true, Relaxed);
        assert!(w.extract(&all[0], &to, 0).is_err());
        assert!(!std::fs::read_dir(&to).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".prowl")), "nothing left behind");
        std::fs::remove_dir_all(r).unwrap();
    }

    #[test]
    fn stopped_it_leaves_no_half_file_and_keeps_the_originals() {
        let r = root("stop");
        let mut w = worker();
        w.progress.stop.store(true, Relaxed);
        assert!(w.copy_all(&r.join("from/a"), &r.join("to/b"), false).is_err());
        assert!(!r.join("to/b").exists(), "cut short: removed");
        assert!(w.copy_all(&r.join("from/a"), &r.join("to/a"), true).is_err());
        assert_eq!(std::fs::read_to_string(r.join("to/a")).unwrap(), "old", "whole until replaced");
        let (done, failed) = w.run(&Op::Delete, &[r.join("from/a"), r.join("from/d")]);
        assert!(done.is_empty() && failed.len() == 1 && r.join("from/a").exists() && r.join("from/d").exists());
        std::fs::remove_dir_all(r).unwrap();
    }
}
