//! Archives in the file manager (decision 0023), read with `7z`: what the preview lists, and what
//! extracting (fileops.rs) needs to know about them.

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, OnceLock, Weak},
};

use crate::{
    find::Children,
    fm::{Entry, Stat, Wake},
};

const EXTENSIONS: [&str; 21] = ["zip", "tar", "gz", "tgz", "bz2", "tbz", "tbz2", "xz", "txz", "zst", "tzst", "7z", "rar", "jar", "apk", "cbz", "cbr", "deb", "rpm", "cab", "iso"];
/// Entries a preview lists.
const LISTED: usize = 10_000;

/// `name` ends like an archive 7z opens.
pub(crate) fn is_archive(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(s, e)| !s.is_empty() && EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// A tar compressed whole: 7z sees only the tar in it, so it is opened twice.
pub(crate) fn is_packed_tar(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tgz", ".tbz", ".tbz2", ".txz", ".tzst"].iter().any(|e| name.ends_with(e))
}

/// The name without what makes it an archive: `a` of `a.tar.gz`.
pub(crate) fn stem(name: &str) -> &str {
    let mut name = name;
    while is_archive(name) {
        name = name.rsplit_once('.').expect("is_archive saw the dot").0;
    }
    name
}

/// What went wrong, from what 7z printed.
pub(crate) fn why(said: &str) -> String {
    if said.contains("Wrong password") {
        return "it needs a password".into();
    }
    let e = said.rfind("ERROR: ").and_then(|i| said[i + 7..].lines().next());
    e.unwrap_or("7z could not read it").trim().to_string()
}

/// An archive's entries, filled in by a thread (then the UI is woken), each with how deep it is.
/// Dropping it stops 7z.
#[derive(Debug, Default)]
pub struct Listing {
    pub found: OnceLock<Result<Vec<(usize, Entry)>, String>>,
    running: Mutex<Children>,
}

impl PartialEq for Listing {
    fn eq(&self, other: &Self) -> bool {
        self.found == other.found
    }
}

pub(crate) fn list(path: &Path, wake: &Wake) -> Arc<Listing> {
    let listing = Arc::new(Listing::default());
    let (to, path, wake) = (Arc::downgrade(&listing), path.to_path_buf(), wake.clone());
    std::thread::spawn(move || {
        let found = read(&path, &to);
        if let Some(l) = to.upgrade() {
            let _ = l.found.set(found);
            if let Some(w) = wake {
                w();
            }
        }
    });
    listing
}

fn read(path: &Path, to: &Weak<Listing>) -> Result<Vec<(usize, Entry)>, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let sevenz = |args: &[&str], file: bool| {
        let mut c = Command::new("7z");
        c.args(args);
        if file {
            c.args(["-spd", "-p", "--"]).arg(path); // no wildcards in the name, no asking for a password
        }
        c
    };
    let cmds = if is_packed_tar(&name) {
        vec![sevenz(&["x", "-so"], true), sevenz(&["l", "-ba", "-slt", "-ttar", "-sccUTF-8", "-bse1", "-si"], false)]
    } else {
        vec![sevenz(&["l", "-ba", "-slt", "-sccUTF-8", "-bse1"], true)]
    };
    let (children, out) = Children::pipe(cmds).map_err(|e| e.to_string())?;
    match to.upgrade() {
        Some(l) => *l.running.lock().expect("nothing panics with it") = children,
        None => return Err(String::new()), // the selection moved on
    }
    let (mut entries, said) = parse(BufReader::new(out).split(b'\n').map_while(Result::ok).map(|l| String::from_utf8_lossy(&l).into_owned()));
    if let Some(l) = to.upgrade() {
        *l.running.lock().expect("nothing panics with it") = Children::default();
    }
    if entries.is_empty() {
        if said.contains("ERROR") {
            return Err(why(&said));
        }
        if is_packed_tar(&name) || !["gz", "bz2", "xz", "zst"].iter().any(|e| name.to_ascii_lowercase().ends_with(e)) {
            return Err("empty".into());
        }
        entries.push((stem(&name).to_string(), false, 0)); // one compressed file, which has no name in there
    }
    Ok(tree(entries))
}

/// The entries of `7z l -slt` (path, folder, size), and its other lines: errors.
fn parse(lines: impl Iterator<Item = String>) -> (Vec<(String, bool, u64)>, String) {
    let (mut v, mut said) = (Vec::<(String, bool, u64)>::new(), String::new());
    for line in lines {
        let line = line.trim_end_matches('\r');
        if let Some(p) = line.strip_prefix("Path = ") {
            if v.len() == LISTED {
                break;
            }
            v.push((p.to_string(), false, 0));
            continue;
        }
        match (line.split_once(" = "), v.last_mut()) {
            (Some(("Size", n)), Some(e)) => e.2 = n.parse().unwrap_or(0),
            (Some(("Folder", "+")), Some(e)) => e.1 = true,
            (Some(("Attributes", a)), Some(e)) => e.1 |= a.starts_with('D'),
            (None, _) if said.len() < 4096 => said = said + line + "\n",
            _ => {}
        }
    }
    (v, said)
}

/// The entries as a tree read top to bottom, folders the archive does not list added.
fn tree(entries: Vec<(String, bool, u64)>) -> Vec<(usize, Entry)> {
    let mut all = BTreeMap::new();
    for (path, dir, size) in entries {
        let path: PathBuf = Path::new(&path).components().filter(|c| matches!(c, Component::Normal(_))).collect();
        for up in path.ancestors().skip(1).filter(|a| !a.as_os_str().is_empty()) {
            all.entry(up.to_path_buf()).or_insert((true, 0));
        }
        if !path.as_os_str().is_empty() {
            all.insert(path, (dir, size));
        }
    }
    let row = |(path, (dir, size)): (PathBuf, (bool, u64))| {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        (path.components().count() - 1, Entry { name, dir, git: Default::default(), stat: Stat { size: (!dir).then_some(size), ..Default::default() } })
    };
    all.into_iter().map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_listings() {
        assert_eq!((stem("a.tar.gz"), stem("v1.2.zip"), stem(".zip"), stem("notes.txt")), ("a", "v1.2", ".zip", "notes.txt"));
        assert!(is_packed_tar("A.TGZ") && !is_packed_tar("a.tar") && is_archive("a.tar") && !is_archive(".zip"));
        let out = "Path = t/sub/b.txt\nFolder = -\nSize = 3\nAttributes =  -rw-r--r--\n\nPath = ./t/a\nSize = 7\n\nPath = e\nFolder = +\nSize = 0\n\nPath = ../x\nSize = 1\n";
        let rows: Vec<_> = tree(parse(out.lines().map(String::from)).0).into_iter().map(|(d, e)| (d, e.name, e.dir, e.stat.size)).collect();
        let row = |d, n: &str, dir: bool, size| (d, n.to_string(), dir, (!dir).then_some(size));
        assert_eq!(rows, [row(0, "e", true, 0), row(0, "t", true, 0), row(1, "a", false, 7), row(1, "sub", true, 0), row(2, "b.txt", false, 3), row(0, "x", false, 1)]);
        assert_eq!(why("ERROR: /a/b.zip\nOpen ERROR: Cannot open the file as [zip] archive\n\nERRORS:\nIs not archive\n"), "Cannot open the file as [zip] archive");
        assert_eq!(why("Cannot open encrypted archive. Wrong password?"), "it needs a password");
    }
}
