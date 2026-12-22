//! Projects (decision 0011): a project is a folder with a git repository. The open one is
//! Prowl's working directory, so the file finder, grep, the file manager, new terminals and the
//! agent work in it. `project.open` (and `project.list`) offers the ones opened before, or asks
//! for a folder; `project.new` makes one: "initialize a git repository?", its name, its path.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

use crate::{
    editor::{Command, Editor},
    git::git,
    lsp::abs,
    palette::{Kind, Palette, expand, tilde},
};

/// The folder of the repository around `dir`, the innermost one.
pub fn repository(dir: &Path) -> Option<PathBuf> {
    let dir = std::fs::canonicalize(dir).ok()?;
    dir.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

/// A folder's own name, as the project's.
fn name(root: &Path) -> String {
    root.file_name().unwrap_or(root.as_os_str()).to_string_lossy().into_owned()
}

impl Editor {
    /// The open project's name.
    pub fn project_name(&self) -> Option<String> {
        self.project.as_deref().map(name)
    }

    /// Prowl started: the repository it was started in is the project. A file given from another
    /// one is asked about.
    pub fn start_project(&mut self) {
        let here = std::env::current_dir().ok().and_then(|d| repository(&d));
        let file = self.buf().path.as_deref().and_then(|p| repository(abs(p).parent()?));
        if let Some(root) = &here {
            self.set_project(root);
        }
        if let Some(root) = file.filter(|f| Some(f) != here.as_ref()) {
            self.ask(Kind::UseProject, format!("open the project {}? y/n", name(&root)), &root.to_string_lossy());
        }
    }

    /// A yes or no question: `about` is what it is about, for the answer.
    pub(crate) fn ask(&mut self, kind: Kind, question: String, about: &str) {
        let mut p = Palette::new(kind, Vec::new(), String::new());
        p.list = (about.into(), question);
        self.palette = Some(p);
    }

    /// Makes `root` the working directory and remembers it. False (and why) when it is gone.
    fn set_project(&mut self, root: &Path) -> bool {
        // What was opened by a relative path stays the same file.
        for b in &mut self.buffers {
            b.path = b.path.take().map(|p| abs(&p));
        }
        let marks: BTreeMap<_, _> = std::mem::take(&mut self.debug.breakpoints).into_iter().map(|(p, b)| (abs(&p), b)).collect();
        self.debug.breakpoints = marks;
        if let Err(e) = std::env::set_current_dir(root) {
            self.message = format!("{}: {e}", tilde(root));
            return false;
        }
        self.push_list("projects", &root.to_string_lossy());
        self.project = Some(root.to_path_buf());
        true
    }

    /// Opens the project at `root` and shows it in the file manager. Open buffers stay.
    fn open_project(&mut self, root: &Path) {
        if self.set_project(root)
            && let Some(c) = self.registry.get("files.open_cwd")
        {
            c(self);
            self.message = format!("project {}", name(root));
        }
    }

    /// Asks for a repository's path, as `git.status` does.
    fn ask_project(&mut self) {
        let dir = self.project.clone().or_else(|| std::env::current_dir().ok()).unwrap_or_default();
        // Beside the open one: another project is more likely there than in it.
        let dir = self.project.as_ref().and_then(|p| p.parent()).map_or(dir.clone(), Path::to_path_buf);
        self.palette = Some(Palette::new(Kind::Project, Vec::new(), folder(&dir)));
    }

    /// `project.open`, `project.list`: the projects opened before that are still there, the last
    /// one first (or a line saying there are none), then a row that asks for a folder.
    fn list_projects(&mut self) {
        let roots: Vec<String> = self.read_list("projects").into_iter().rev().filter(|r| Path::new(r).join(".git").exists()).collect();
        let mut rows: Vec<String> = roots.iter().map(|r| format!("{}   {}", name(Path::new(r)), tilde(Path::new(r)))).collect();
        if roots.is_empty() {
            rows.push("No projects opened yet".into());
        }
        rows.push("Find another folder…".into());
        let mut p = Palette::new(Kind::Projects, rows, String::new());
        p.selected = roots.is_empty() as usize; // past the line that only says so
        p.roots = roots;
        self.palette = Some(p);
    }

    /// Enter (or `y`) in one of the prompts above.
    pub(crate) fn project_accept(&mut self, p: &Palette) {
        match p.kind {
            Kind::UseProject => {
                let root = PathBuf::from(&p.list.0);
                if self.set_project(&root) {
                    self.message = format!("project {}", name(&root));
                }
            }
            Kind::Project => {
                let (typed, into) = p.picked_folder();
                let path = expand(if typed.is_empty() { "." } else { &typed });
                if !(into && !path.join(".git").exists()) {
                    if let Some(root) = repository(&path) {
                        return self.open_project(&root);
                    }
                    self.message = format!("{}: no git repository (project.new makes one)", tilde(&path));
                }
                self.palette = Some(Palette::new(Kind::Project, Vec::new(), typed));
            }
            Kind::Projects => {
                // The last row, or a name that is not listed: look for it.
                match p.matches.get(p.selected).and_then(|m| p.roots.get(m.0)) {
                    Some(root) => self.open_project(Path::new(root)),
                    None => self.ask_project(),
                }
            }
            Kind::NewProject => self.palette = Some(Palette::new(Kind::ProjectName, Vec::new(), String::new())),
            Kind::ProjectName => {
                let name = p.input.trim();
                if name.is_empty() || name.contains('/') || matches!(name, "." | "..") {
                    self.message = if name.is_empty() { "a project needs a name".into() } else { format!("{name:?}: a name, not a path (that comes next)") };
                    self.palette = Some(Palette::new(Kind::ProjectName, Vec::new(), p.input.clone()));
                    return;
                }
                // Where the last project is, else the home directory.
                let last = self.read_list("projects").pop().and_then(|r| Some(Path::new(&r).parent()?.to_path_buf()));
                let dir = last.or_else(|| std::env::var_os("HOME").map(PathBuf::from)).unwrap_or_default();
                self.palette = Some(Palette::new(Kind::ProjectPath, Vec::new(), format!("{}{name}", folder(&dir))));
            }
            Kind::ProjectPath => {
                if let Err(e) = self.create_project(p.input.trim()) {
                    self.message = e;
                    self.palette = Some(Palette::new(Kind::ProjectPath, Vec::new(), p.input.clone()));
                }
            }
            _ => {}
        }
    }

    /// Makes the folder `path` (and those above it) and a repository in it, and opens it. What is
    /// in the folder stays; one that is a project already is just opened.
    fn create_project(&mut self, path: &str) -> Result<(), String> {
        if path.is_empty() {
            return Err("a project needs a path".into());
        }
        let path = abs(&expand(path));
        if !path.join(".git").exists() {
            let new = !path.exists();
            std::fs::create_dir_all(&path).map_err(|e| format!("{}: {e}", tilde(&path)))?;
            if let Err(e) = git(&path, &["init", "-q"]) {
                if new {
                    let _ = std::fs::remove_dir(&path); // only when empty
                }
                return Err(e);
            }
        }
        self.open_project(&std::fs::canonicalize(&path).unwrap_or(path));
        Ok(())
    }
}

/// `dir` as a prompt's start: `~/dev/`.
pub(crate) fn folder(dir: &Path) -> String {
    format!("{}/", tilde(&abs(dir)).trim_end_matches('/'))
}

pub(crate) fn commands(m: &mut HashMap<&'static str, Command>) {
    let cmds: &[(&'static str, Command)] = &[
        ("project.open", Editor::list_projects),
        ("project.count", Editor::count_code),
        ("project.list", Editor::list_projects),
        ("project.new", |e| e.ask(Kind::NewProject, "initialize a git repository? y/n".into(), "")),
    ];
    m.extend(cmds.iter().copied());
}
