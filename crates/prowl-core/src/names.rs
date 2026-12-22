//! Bulk rename and bulk create (decision 0023): the names as lines of a text buffer, keys in layer
//! `files.names`. Finishing it lists what will happen; `y` does all of it or, on an error, none.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use crate::{
    buffer::Buffer,
    editor::Editor,
    fileops::taken,
    palette::{Kind, Palette},
};

/// What a buffer of names is for: the folder they are in, and the names as they were (none: new ones).
#[derive(Clone, Debug)]
pub struct Names {
    root: PathBuf,
    pub(crate) old: Vec<String>,
    /// The buffer shown before, and how many there were, to go back to it.
    back: (usize, usize),
}

/// What is to be renamed, when `new` can be: every reason against it is found before anything is touched.
fn renames(root: &Path, old: &[String], new: &[&str]) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    if old.len() != new.len() {
        return Err(format!("{} names for {} entries: one line each, in the same order", new.len(), old.len()));
    }
    let pairs: Vec<_> = old.iter().zip(new).map(|(o, n)| (root.join(o), root.join(n.trim_end_matches('/')), n)).collect();
    let mut names = HashSet::new();
    for (_, to, n) in &pairs {
        if n.trim().is_empty() || to.file_name().is_none() {
            return Err("a line without a name".into());
        }
        if !names.insert(to) {
            return Err(format!("two entries would be named {n}"));
        }
    }
    let changed: Vec<_> = pairs.iter().filter(|(from, to, _)| from != to).collect();
    let leaving: HashSet<_> = changed.iter().map(|p| &p.0).collect();
    for (from, to, n) in &changed {
        if let Some((inside, ..)) = pairs.iter().find(|p| p.0 != *from && p.0.starts_with(from)) {
            return Err(format!("{} is in {}: rename one of them at a time", inside.display(), from.display()));
        }
        if taken(to) && !leaving.contains(to) {
            return Err(format!("{n} exists"));
        }
    }
    Ok(changed.into_iter().map(|(from, to, _)| (from.clone(), to.clone())).collect())
}

fn rename(from: &Path, to: &Path) -> Result<(), String> {
    if taken(to) {
        return Err(format!("{} exists", to.display()));
    }
    std::fs::rename(from, to).map_err(|e| format!("{}: {e}", from.display()))
}

/// Renames all, each once its new name is free; in a circle (`a` to `b`, `b` to `a`) one steps
/// aside first. Returns every step taken; after an error all of them are undone.
fn rename_all(mut left: Vec<(PathBuf, PathBuf)>) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let mut steps: Vec<(PathBuf, PathBuf)> = Vec::new();
    while !left.is_empty() {
        let step = match left.iter().position(|(_, to)| !taken(to)) {
            Some(i) => left.remove(i),
            None => {
                let aside = left[0].0.with_file_name(format!(".prowl-rename-{}", std::process::id()));
                (std::mem::replace(&mut left[0].0, aside.clone()), aside)
            }
        };
        if let Err(e) = rename(&step.0, &step.1) {
            let stuck: Vec<String> = steps.iter().rev().filter_map(|(from, to)| rename(to, from).err().map(|_| to.display().to_string())).collect();
            return Err(if stuck.is_empty() { format!("nothing renamed: {e}") } else { format!("{e}; could not name back: {}", stuck.join(", ")) });
        }
        steps.push(step);
    }
    Ok(steps)
}

/// The new entries, when none of them is there yet.
fn creations(root: &Path, text: &str) -> Result<Vec<String>, String> {
    let names: Vec<String> = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
    let mut seen = HashSet::new();
    for n in &names {
        let path = root.join(n.trim_end_matches('/'));
        if taken(&path) {
            return Err(format!("{n} exists"));
        }
        if !seen.insert(path) {
            return Err(format!("{n} is there twice"));
        }
    }
    Ok(names)
}

/// Makes `name` in `root` with the folders it is in: a folder when it ends in `/`, else an empty file.
pub(crate) fn create(root: &Path, name: &str) -> std::io::Result<()> {
    let path = root.join(name.trim_end_matches('/'));
    if name.ends_with('/') {
        return std::fs::create_dir_all(&path);
    }
    path.parent().map_or(Ok(()), std::fs::create_dir_all)?;
    std::fs::File::create_new(&path).map(drop)
}

/// The deepest folder all of `paths` are in.
fn common(paths: &[PathBuf]) -> PathBuf {
    let mut root = paths[0].parent().unwrap_or(Path::new("/")).to_path_buf();
    while !paths.iter().all(|p| p.starts_with(&root) && *p != root) {
        root.pop();
    }
    root
}

impl Editor {
    /// `files.bulk_rename`: the marked entries' names (else the selected one's) as lines to edit.
    pub(crate) fn files_bulk_rename(&mut self) {
        let paths = self.targets();
        if paths.is_empty() {
            return;
        }
        let root = common(&paths);
        let old: Option<Vec<String>> = paths.iter().map(|p| p.strip_prefix(&root).ok()?.to_str().filter(|n| !n.contains('\n')).map(String::from)).collect();
        // A name read lossily is not there under that name.
        let Some(old) = old.filter(|_| paths.iter().all(|p| taken(p))) else {
            return self.message = "a marked name is gone, or cannot be a line of text".into();
        };
        self.names_open(root, old);
    }

    /// `files.bulk_create`: a line for each new entry.
    pub(crate) fn files_bulk_create(&mut self) {
        if let Some(dir) = self.files.as_ref().map(|fm| fm.dir.clone()) {
            self.names_open(dir, Vec::new());
            let msg = std::mem::take(&mut self.message);
            self.enter_insert(Some(0));
            self.message = msg;
        }
    }

    fn names_open(&mut self, root: PathBuf, old: Vec<String>) {
        self.files_closing = self.files.take();
        let how = "C-c C-c goes on, C-c C-k cancels";
        if let Some(i) = self.buffers.iter().position(|b| b.names.is_some()) {
            self.show_buffer(i);
            return self.message = format!("names are being edited already: {how}");
        }
        let mut b = Buffer::new(&old.join("\n"), None);
        let msg = if old.is_empty() { format!("a new file on each line, a folder ends with /: {how}") } else { format!("edit the names, one a line: {how}") };
        b.names = Some(Names { root, old, back: (self.view().buf, self.buffers.len()) });
        self.buffers.push(b);
        self.show_buffer(self.buffers.len() - 1);
        self.message = msg; // after show_buffer, which clears it
    }

    /// `files.names_finish` (saving does the same): lists what will be done and asks.
    pub(crate) fn names_finish(&mut self) {
        let Some(n) = self.buf().names.clone() else { return };
        let text = self.buf().rope.to_string();
        let new: Vec<&str> = text.lines().collect();
        let rows: Result<Vec<String>, String> = if n.old.is_empty() {
            creations(&n.root, &text)
        } else {
            let show = |p: &Path| p.strip_prefix(&n.root).unwrap_or(p).display().to_string();
            renames(&n.root, &n.old, &new).map(|r| r.iter().map(|(from, to)| format!("{} → {}", show(from), show(to))).collect())
        };
        match rows {
            Err(e) => self.message = e,
            Ok(rows) if rows.is_empty() => self.names_close(None, "nothing to do".into()),
            Ok(rows) => {
                let what = format!("{} {} {}? y/n", if n.old.is_empty() { "create" } else { "rename" }, rows.len(), if rows.len() == 1 { "entry" } else { "entries" });
                let mut p = Palette::new(Kind::FileNames, rows, String::new());
                p.list.1 = what;
                self.palette = Some(p);
            }
        }
    }

    /// `y`: does it. An error leaves the buffer open, to correct the names.
    pub(crate) fn names_accept(&mut self) {
        let Some(n) = self.buf().names.clone() else { return };
        let text = self.buf().rope.to_string();
        let first = |name: &str| Path::new(name).components().next().map(|c| c.as_os_str().to_string_lossy().into_owned());
        if n.old.is_empty() {
            let names = match creations(&n.root, &text) {
                Ok(names) => names,
                Err(e) => return self.message = e,
            };
            let failed: Vec<String> = names.iter().filter_map(|name| create(&n.root, name).err().map(|e| format!("{name}: {e}"))).collect();
            let made = format!("created {} of {}", names.len() - failed.len(), names.len());
            let msg = failed.first().map_or(made.clone(), |e| format!("{made}: {e}"));
            return self.names_close(names.first().and_then(|n| first(n)), msg);
        }
        let new: Vec<&str> = text.lines().collect();
        let done = renames(&n.root, &n.old, &new).and_then(|r| Ok((r.len(), rename_all(r)?)));
        match done {
            Err(e) => self.message = e,
            Ok((count, steps)) => {
                for (from, to) in &steps {
                    self.moved(from, to);
                }
                self.names_close(new.first().and_then(|n| first(n)), format!("renamed {count} {}", if count == 1 { "entry" } else { "entries" }));
            }
        }
    }

    /// Closes the buffer of names and goes back to the file manager, `select` selected.
    pub(crate) fn names_close(&mut self, select: Option<String>, msg: String) {
        let bi = self.view().buf;
        let Some(n) = self.buffers[bi].names.clone() else { return };
        if self.vim.mode != crate::modal::Mode::Normal {
            self.escape();
        }
        self.remove_buffer(bi);
        if self.buffers.len() == n.back.1 {
            self.go_to_buffer(n.back.0);
        }
        self.message = msg;
        self.files_show(n.root, select.as_deref());
    }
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

    fn root(name: &str, files: &[&str]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("prowl-names-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        files.iter().for_each(|f| std::fs::write(root.join(f), f).unwrap());
        root
    }

    fn run(root: &Path, pairs: &[(&str, &str)]) -> Result<usize, String> {
        let old: Vec<String> = pairs.iter().map(|p| p.0.into()).collect();
        let new: Vec<&str> = pairs.iter().map(|p| p.1).collect();
        rename_all(renames(root, &old, &new)?).map(|s| s.len())
    }

    #[test]
    fn chains_and_circles_lose_nothing() {
        let r = root("order", &["1", "2", "3", "a", "b", "c", "d"]);
        let read = |f: &str| std::fs::read_to_string(r.join(f)).unwrap();
        assert_eq!(run(&r, &[("1", "2"), ("2", "3"), ("3", "4"), ("a", "b"), ("b", "a"), ("c", "c"), ("d", "e")]), Ok(7), "one more for the circle");
        assert_eq!(["2", "3", "4", "a", "b", "c", "e"].map(read), ["1", "2", "3", "b", "a", "c", "d"]);
        assert_eq!(std::fs::read_dir(&r).unwrap().count(), 7);
        std::fs::remove_dir_all(r).unwrap();
    }

    #[test]
    fn all_or_nothing() {
        let r = root("refuse", &["a", "b", "c"]);
        std::fs::create_dir(r.join("dir")).unwrap();
        std::fs::write(r.join("dir/x"), "").unwrap();
        std::os::unix::fs::symlink("nowhere", r.join("broken")).unwrap();
        for (pairs, why) in [
            (&[("a", "c")][..], "c exists"),
            (&[("a", "broken")], "broken exists"),
            (&[("a", "z"), ("b", "z")], "two entries"),
            (&[("a", "b"), ("b", "b")], "two entries"),
            (&[("a", "")], "without a name"),
            (&[("dir", "e"), ("dir/x", "dir/y")], "one of them at a time"),
            // Found only on the way: what was renamed gets its name back.
            (&[("a", "z"), ("b", "nowhere/b")], "nothing renamed"),
            (&[("a", "b"), ("b", "a"), ("c", "nowhere/c")], "nothing renamed"),
            (&[("a", "z"), ("dir", "dir/in")], "nothing renamed"),
        ] {
            let e = run(&r, pairs).unwrap_err();
            assert!(e.contains(why), "{pairs:?}: {e}");
            assert!(["a", "b", "c"].iter().all(|f| std::fs::read_to_string(r.join(f)).unwrap() == *f), "{pairs:?}");
            assert_eq!(std::fs::read_dir(&r).unwrap().count(), 5);
        }
        assert!(renames(&r, &["a".into(), "b".into()], &["a"]).unwrap_err().contains("1 names for 2"));
        std::fs::remove_dir_all(r).unwrap();
    }

    #[test]
    fn renames_and_creates_by_keys() {
        let r = root("keys", &["a.txt", "b.txt", "c.txt"]);
        let mut e = Editor::new(vec![Buffer::open(&r.join("a.txt")).unwrap(), Buffer::open(&r.join("c.txt")).unwrap()], Box::new(NoClip));
        let keys = |e: &mut Editor, ks: &[&str]| ks.iter().for_each(|k| e.key(k, (k.chars().count() == 1).then_some(*k)));
        let edit = |e: &mut Editor, text: &str| {
            let bi = e.view().buf;
            e.buffers[bi].rope = text.into();
        };
        keys(&mut e, &["space", ".", "space", "space", "r"]);
        assert_eq!((e.buf().rope.to_string().as_str(), e.files.is_some()), ("a.txt\nb.txt", false));
        assert!(e.message.contains("C-c C-c"), "it says how to go on");
        edit(&mut e, "b.txt\n");
        keys(&mut e, &["C-c", "C-c"]);
        assert!(e.palette.is_none() && e.message.contains("1 names for 2"), "{}", e.message);
        edit(&mut e, "b.txt\na.txt\n");
        keys(&mut e, &["C-s"]);
        let rows = |e: &Editor| e.palette.as_ref().map(|p| (p.prompt().to_string(), p.matches.iter().map(|m| p.item(m.0).to_string()).collect::<Vec<_>>())).unwrap();
        assert_eq!(rows(&e), ("rename 2 entries? y/n".into(), vec!["a.txt → b.txt".into(), "b.txt → a.txt".into()]));
        keys(&mut e, &["n"]);
        assert!(e.buf().names.is_some() && std::fs::read_to_string(r.join("a.txt")).unwrap() == "a.txt", "no: still editing");
        keys(&mut e, &["C-c", "C-c", "y"]);
        assert_eq!((std::fs::read_to_string(r.join("a.txt")).unwrap(), e.message.as_str()), ("b.txt".into(), "renamed 2 entries"));
        assert_eq!(e.buffers.iter().map(|b| b.name()).collect::<Vec<_>>(), ["b.txt", "c.txt"], "the open buffer follows the swap");
        assert_eq!(e.view().buf, 0, "back where it was opened");
        assert_eq!(e.files.as_ref().unwrap().selected_path(), Some(r.join("b.txt")));

        keys(&mut e, &["A"]);
        assert_eq!(e.vim.mode, crate::modal::Mode::Insert);
        assert!(e.message.contains("C-c C-k"), "{}", e.message);
        edit(&mut e, "new/deep/x.rs\n\n  dir/ \nc.txt\n");
        keys(&mut e, &["C-c", "C-c"]);
        assert_eq!(e.message, "c.txt exists");
        edit(&mut e, "new/deep/x.rs\n\n  dir/ \n");
        keys(&mut e, &["C-c", "C-c"]);
        assert_eq!(rows(&e), ("create 2 entries? y/n".into(), vec!["new/deep/x.rs".into(), "dir/".into()]));
        keys(&mut e, &["y"]);
        assert!(r.join("new/deep/x.rs").is_file() && r.join("dir").is_dir(), "{}", e.message);
        assert_eq!((e.buffers.len(), e.files.as_ref().unwrap().selected_path()), (2, Some(r.join("new"))));
        keys(&mut e, &["A", "z", "C-c", "C-k"]);
        assert!(!r.join("z").exists() && e.files.is_some() && e.buffers.len() == 2, "cancelled");
        std::fs::remove_dir_all(r).unwrap();
    }
}
