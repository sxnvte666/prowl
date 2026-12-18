//! Projects change the working directory, so this is a process of its own, with one test.

use std::path::{Path, PathBuf};

use prowl_core::{buffer::Buffer, editor::{Clipboard, Editor}, palette::Kind};

struct NoClip;
impl Clipboard for NoClip {
    fn get(&mut self) -> Option<String> {
        None
    }
    fn set(&mut self, _: String) {}
}

fn kind(e: &Editor) -> Option<Kind> {
    e.palette.as_ref().map(|p| p.kind)
}

fn type_(e: &mut Editor, text: &str) {
    for c in text.chars() {
        e.key(&c.to_string(), Some(&c.to_string()));
    }
}

/// Empties the prompt and types `text`.
fn retype(e: &mut Editor, text: &str) {
    for _ in 0..e.palette.as_ref().unwrap().input.chars().count() {
        e.key("backspace", None);
    }
    type_(e, text);
}

fn cwd() -> PathBuf {
    std::env::current_dir().unwrap()
}

#[test]
fn projects_open_are_made_and_remembered() {
    let t = std::env::temp_dir().join(format!("prowl-project-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    for d in ["one/.git", "one/sub", "two/.git", "plain/deep", "state"] {
        std::fs::create_dir_all(t.join(d)).unwrap();
    }
    let t = std::fs::canonicalize(t).unwrap();
    std::fs::write(t.join("one/sub/a.txt"), "a\n").unwrap();
    std::fs::write(t.join("two/b.txt"), "b\n").unwrap();
    std::env::set_current_dir(t.join("one/sub")).unwrap();
    let editor = |path: &str| {
        let mut e = Editor::new(vec![Buffer::open(Path::new(path)).unwrap()], Box::new(NoClip));
        e.recent_file = Some(t.join("state/recent"));
        e
    };

    // Started in a project with one of its files: that one, without a question.
    let mut e = editor("a.txt");
    e.start_project();
    assert_eq!((e.project_name().as_deref(), kind(&e), cwd()), (Some("one"), None, t.join("one")));
    // The buffer is still the same file, though it was opened by a relative path.
    type_(&mut e, "x");
    assert!(e.run_name("buffer.save"), "{}", e.message);
    assert_eq!(std::fs::read_to_string(t.join("one/sub/a.txt")).unwrap(), "\n");
    assert!(!t.join("one/a.txt").exists());

    // With a file of another: asks, `n` keeps, `y` switches.
    for (answer, name) in [("n", "one"), ("y", "two")] {
        std::env::set_current_dir(t.join("one")).unwrap();
        let mut e = editor("../two/b.txt");
        e.start_project();
        assert_eq!((kind(&e), e.palette.as_ref().unwrap().prompt()), (Some(Kind::UseProject), "open the project two? y/n"));
        type_(&mut e, answer);
        assert_eq!((e.project_name().as_deref(), kind(&e), cwd()), (Some(name), None, t.join(name)));
    }

    // project.open with none opened before: says so, with the row that asks for a folder selected.
    let mut e = editor("b.txt");
    e.recent_file = Some(t.join("fresh/recent"));
    e.run_name("project.open");
    let p = e.palette.as_ref().unwrap();
    assert_eq!((p.kind, p.item(0), p.item(1), p.selected), (Kind::Projects, "No projects opened yet", "Find another folder…", 1));
    e.key("enter", None);
    assert_eq!(kind(&e), Some(Kind::Project));

    // Else the ones opened before, then a row that asks; so does a name that is not listed.
    let mut e = editor("b.txt");
    e.start_project();
    e.run_name("project.open");
    let p = e.palette.as_ref().unwrap();
    assert_eq!((p.kind, p.roots.len(), p.matches.len()), (Kind::Projects, 2, 3));
    type_(&mut e, "zzz");
    e.key("enter", None);
    assert_eq!(kind(&e), Some(Kind::Project));
    e.key("escape", None);
    e.run_name("project.open");
    e.key("down", None);
    e.key("down", None);
    e.key("enter", None);
    assert_eq!(kind(&e), Some(Kind::Project));
    // A folder without a repository says so and stays; one with it opens, in the file manager.
    retype(&mut e, &format!("{}/plain/deep/", t.display()));
    e.key("enter", None);
    assert!(kind(&e) == Some(Kind::Project) && e.message.contains("no git repository"), "{}", e.message);
    retype(&mut e, &format!("{}/one", t.display()));
    e.key("enter", None);
    assert_eq!((e.project_name().as_deref(), e.files.as_ref().map(|f| f.dir.clone())), (Some("one"), Some(t.join("one"))));
    assert_eq!(e.buffers.len(), 1, "open files stay");
    e.key("q", Some("q"));

    // project.new: no and Esc leave nothing behind.
    e.run_name("project.new");
    assert_eq!(e.palette.as_ref().unwrap().prompt(), "initialize a git repository? y/n");
    type_(&mut e, "n");
    assert_eq!(kind(&e), None);
    e.run_name("project.new");
    type_(&mut e, "y");
    type_(&mut e, "a/b");
    e.key("enter", None);
    assert!(kind(&e) == Some(Kind::ProjectName) && e.message.contains("a name, not a path"));
    retype(&mut e, "on"); // `one/` is there: Enter takes the path as typed, not the folder listed
    e.key("enter", None);
    assert_eq!((kind(&e), e.palette.as_ref().unwrap().input.ends_with("/on")), (Some(Kind::ProjectPath), true));
    e.key("escape", None);
    assert!(!t.join("on").exists());

    // Made, with the folders above it; what is in a folder stays.
    for (path, name) in [("new/deep/app", "app"), ("plain", "plain")] {
        e.run_name("project.new");
        type_(&mut e, "y");
        type_(&mut e, name);
        e.key("enter", None);
        retype(&mut e, &format!("{}/{path}", t.display()));
        e.key("enter", None);
        assert_eq!((e.project_name().as_deref(), cwd()), (Some(name), t.join(path)), "{}", e.message);
        assert!(t.join(path).join(".git/HEAD").exists() && e.files.is_some());
        e.key("q", Some("q"));
    }
    assert!(t.join("plain/deep").exists());

    // One that cannot be made says why, and the path stays.
    e.run_name("project.new");
    type_(&mut e, "y");
    type_(&mut e, "c");
    e.key("enter", None);
    retype(&mut e, &format!("{}/two/b.txt/c", t.display()));
    e.key("enter", None);
    assert!(kind(&e) == Some(Kind::ProjectPath) && !e.message.is_empty());
    // Tab completes folders.
    retype(&mut e, &format!("{}/pl", t.display()));
    e.key("tab", None);
    assert!(e.palette.as_ref().unwrap().input.ends_with("/plain/"));
    e.key("escape", None);

    // project.list: the last one first; one that is gone is left out.
    std::fs::remove_dir_all(t.join("new")).unwrap();
    e.run_name("project.list");
    let p = e.palette.as_ref().unwrap();
    assert_eq!(p.roots.iter().map(|r| Path::new(r).file_name().unwrap().to_str().unwrap()).collect::<Vec<_>>(), ["plain", "one", "two"]);
    type_(&mut e, "two");
    e.key("enter", None);
    assert_eq!((e.project_name().as_deref(), cwd()), (Some("two"), t.join("two")));
    std::env::set_current_dir("/").unwrap();
    std::fs::remove_dir_all(&t).unwrap();
}
