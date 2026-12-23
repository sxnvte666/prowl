//! Compile like Emacs (spec 5, M7): a command per file extension from init.lua (`prowl.cc.set`),
//! `{file}` and `{out}` filled in, asked about in a prompt, then run in a terminal pane below the code: the compiler's output,
//! a status line, then the program itself (reading input, `Ctrl+C` stops it) and its status line.
//! The pane stays when it is done; compiling again reuses it.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use crate::{
    editor::Editor,
    palette::{Kind, Palette},
    terminal::Terminal,
};

#[derive(Default)]
pub struct Compile {
    /// Command templates by extension, from init.lua.
    pub commands: HashMap<String, String>,
    /// The prompt's edits, as templates by extension, until Prowl quits.
    pub overrides: HashMap<String, String>,
}

impl Compile {
    pub fn command(&self, ext: &str) -> Option<&str> {
        self.overrides.get(ext).or_else(|| self.commands.get(ext)).map(String::as_str)
    }
}

/// `prowl.cc.set(ext, cmd [, flags])` as a template: with flags, `cmd flags {file} -o {out}`;
/// without, `cmd` as written if it has `{file}`, else `cmd {file}` (an interpreter).
pub fn template(cmd: &str, flags: Option<&str>) -> String {
    match flags {
        Some(f) => format!("{cmd} {f} {{file}} -o {{out}}"),
        None if cmd.contains("{file}") => cmd.to_string(),
        None => format!("{cmd} {{file}}"),
    }
}

/// One `sh` word, in quotes only when it needs them (the prompt shows it).
fn quote(s: &str) -> String {
    if s.chars().all(|c| c.is_alphanumeric() || "._-+/".contains(c)) {
        return s.into();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// What `{file}` and `{out}` stand for.
fn names(file: &Path) -> (String, String) {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    (quote(&name), quote(&format!("./{stem}")))
}

/// `template` as the command line for `file`.
fn fill(template: &str, file: &Path) -> String {
    let (file, out) = names(file);
    template.replace("{file}", &file).replace("{out}", &out)
}

/// The template of a command line typed for `file`, so that it works for other files: its name
/// back to `{file}`, what it builds to `{out}` (also without the `./` after `-o`).
fn unfill(line: &str, file: &Path) -> String {
    let (name, out) = names(file);
    let stem = quote(&file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let line = replace_word(line, &out, "{out}");
    let line = replace_word(&line, &format!("-o {stem}"), "-o {out}");
    replace_word(&line, &name, "{file}")
}

/// `s` with `word` replaced where it stands alone, not inside a longer name.
fn replace_word(s: &str, word: &str, with: &str) -> String {
    let edge = |c: Option<char>| c.is_none_or(|c| c.is_whitespace() || "=;|&()<>".contains(c));
    let (mut r, mut from) = (String::new(), 0);
    for (i, _) in s.match_indices(word) {
        if edge(s[..i].chars().next_back()) && edge(s[i + word.len()..].chars().next()) {
            r += &s[from..i];
            r += with;
            from = i + word.len();
        }
    }
    r + &s[from..]
}

/// `template` as what compiles and what then runs (None: one step, that just runs): split before
/// `&& {out} args`, so each step reports by itself; `{out}` alone runs when the command does not.
fn steps(template: &str) -> (&str, Option<String>) {
    let whole = |s: &str| ["'", "\""].iter().all(|q| s.matches(q).count() % 2 == 0) && s.matches('(').count() == s.matches(')').count();
    if let Some((build, args)) = template.split_once("&& {out}")
        && build.contains("{out}")
        && (args.is_empty() || args.starts_with(char::is_whitespace))
        && whole(build)
    {
        return (build.trim_end(), Some(format!("{{out}}{args}")));
    }
    let runs = template.split(['&', ';', '|']).any(|c| c.trim_start().starts_with("{out}"));
    (template, (template.contains("{out}") && !runs).then(|| "{out}".into()))
}

/// The `sh` script for `template` on `file`, run in the file's directory (names are relative to
/// it, as Emacs shows them): with `{out}`, compile, then run what it built
/// (see `steps`); without, just run. Each step ends with a status line, green (`terminal.green`, the theme's
/// `ok`) or red (`terminal.red`, its `error`), with the exit code and the time taken.
pub fn script(template: &str, file: &Path) -> String {
    let (build, run) = steps(template);
    let cmd = fill(build, file);
    // `trap : INT`: Ctrl+C stops the program, not this script, so its status line still comes.
    let mut s = String::from(concat!(
        "printf '\\033]0;compile\\007'\n",
        "trap : INT\n",
        "took() { d=$(( ($(date +%s%N) - t) / 1000000 )); printf '%d.%03d s' $((d / 1000)) $((d % 1000)); }\n",
        "say() { if [ $1 -eq 0 ]; then printf '\\n\\033[32m%s finished\\033[0m (exit 0) in %s\\n' \"$2\" \"$(took)\"; else printf '\\n\\033[31m%s failed\\033[0m (exit %d) in %s\\n' \"$2\" $1 \"$(took)\"; fi; }\n",
    ));
    let echo = |c: &str| format!("printf '\\033[2m$ %s\\033[0m\\n' {}\n", quote(c));
    if let Some(run) = run {
        let run = fill(&run, file);
        s += &echo(&cmd);
        s += &format!("t=$(date +%s%N); {cmd}; c=$?; say $c Compilation; [ $c -eq 0 ] || exit $c\n");
        s += &format!("printf '\\n'\n{}t=$(date +%s%N); {run}; say $? Program\n", echo(&run));
    } else {
        s += &echo(&cmd);
        s += &format!("t=$(date +%s%N); {cmd}; say $? Program\n");
    }
    s
}

impl Editor {
    /// The file and extension `compile.*` work on.
    fn compile_target(&mut self) -> Option<(PathBuf, String)> {
        let path = self.buf().path.clone().filter(|_| !self.buf().special());
        let Some(path) = path else {
            self.message = "compile: not a file".into();
            return None;
        };
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        Some((path, ext))
    }

    /// `compile.again`: saves the file, then compiles and runs it with its extension's command;
    /// without one, asks.
    fn compile_again(&mut self) {
        let Some((path, ext)) = self.compile_target() else { return };
        let Some(template) = self.compile.command(&ext).map(String::from) else { return self.compile_run() };
        if self.buf().dirty() {
            self.save();
        }
        let dir = path.parent().map(Path::to_path_buf);
        let program = ("sh".to_string(), vec!["-c".to_string(), script(&template, &path)]);
        let mut t = match Terminal::spawn(dir, Some(program), self.lsp.wake.clone()) {
            Ok(t) => t,
            Err(e) => return self.message = format!("compile: {e}"),
        };
        t.compile = true;
        t.input = false; // the focus stays in the code; in the pane, `i` types to the program
        let from = self.focus;
        // Again: the old run (stopped if it still runs) gives way in the same pane.
        let b = match self.buffers.iter().position(|b| b.term.as_ref().is_some_and(|t| t.compile)) {
            Some(b) => {
                self.buffers[b].term = Some(Box::new(t));
                b
            }
            None => {
                let mut b = crate::buffer::Buffer::new("", None);
                b.term = Some(Box::new(t));
                self.buffers.push(b);
                self.buffers.len() - 1
            }
        };
        if !self.views.iter().any(|v| v.buf == b) {
            self.run(|e| e.registry.get("window.split_down").expect("builtin")(e));
            self.show_buffer(b);
            self.views[self.focus].tabs = vec![b];
            self.focus = from;
        }
        self.message.clear();
    }

    /// `compile.run`: asks for the command, this extension's filled in for editing; Enter keeps it
    /// (until Prowl quits) and compiles.
    fn compile_run(&mut self) {
        let Some((path, ext)) = self.compile_target() else { return };
        let current = fill(self.compile.command(&ext).unwrap_or_default(), &path);
        self.ex_nav = None;
        self.palette = Some(Palette::new(Kind::Compile, Vec::new(), current));
    }

    /// What Up and Down go through in that prompt, oldest first: init.lua's command, then those
    /// typed for this extension (also in earlier sessions), filled in for this file.
    pub(crate) fn compile_history(&mut self) -> Vec<String> {
        let Some((path, ext)) = self.compile_target() else { return Vec::new() };
        let typed = self.read_list("compile");
        let typed = typed.iter().filter_map(|l| l.strip_prefix(&format!("{ext}: ")));
        self.compile.commands.get(&ext).map(String::as_str).into_iter().chain(typed).map(|t| fill(t, &path)).collect()
    }

    /// Enter in that prompt; with nothing in it: init.lua's command again.
    pub(crate) fn compile_set(&mut self, line: &str) {
        let Some((path, ext)) = self.compile_target() else { return };
        let line = line.trim();
        if line.is_empty() {
            self.compile.overrides.remove(&ext);
            if self.compile.command(&ext).is_none() {
                return self.message = format!("no compile command for .{ext} (prowl.cc.set(\"{ext}\", …) in init.lua sets one)");
            }
        } else {
            let typed = unfill(line, &path);
            if self.compile.commands.get(&ext).is_none_or(|c| fill(c, &path).trim() != line) {
                self.push_list("compile", &format!("{ext}: {typed}"));
            }
            if self.compile.command(&ext).is_none_or(|c| fill(c, &path).trim() != line) {
                self.compile.overrides.insert(ext, typed);
            }
        }
        self.compile_again();
    }
}

pub(crate) fn commands(m: &mut HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[("compile.run", Editor::compile_run), ("compile.again", Editor::compile_again)];
    m.extend(cmds.iter().copied());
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
    fn templates_from_the_lua_forms() {
        assert_eq!(template("clang++", Some("-Wall -O0 -g")), "clang++ -Wall -O0 -g {file} -o {out}");
        assert_eq!(template("python3", None), "python3 {file}");
        assert_eq!(template("gcc {file} -lm -o {out}", None), "gcc {file} -lm -o {out}");
    }

    #[test]
    fn the_prompts_line_works_for_other_files() {
        let (a, b) = (Path::new("/x/main.cpp"), Path::new("/x/my file.cpp"));
        let t = "g++ -Wall {file} -o {out}";
        assert_eq!(fill(t, a), "g++ -Wall main.cpp -o ./main");
        assert_eq!(fill(t, b), "g++ -Wall 'my file.cpp' -o './my file'");
        assert_eq!((unfill(&fill(t, a), a), unfill(&fill(t, b), b)), (t.into(), t.into()));
        assert_eq!(unfill("g++ main.cpp domain.cpp main.cpp.o -o main", a), "g++ {file} domain.cpp main.cpp.o -o {out}");
        assert_eq!(unfill("g++ main.cpp -o main && ./main", a), "g++ {file} -o {out} && {out}");
        assert_eq!(unfill("make main", a), "make main");
    }

    #[test]
    fn compile_asks_and_remembers_the_edit_for_the_extension() {
        let dir = std::env::temp_dir().join(format!("prowl-cc-ask-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.sh");
        std::fs::write(&file, "echo hi\n").unwrap();
        let mut e = Editor::new(vec![crate::buffer::Buffer::open(&file).unwrap()], Box::new(NoClip));
        let asked = |e: &mut Editor| {
            e.run_name("compile.run");
            e.palette.take().unwrap().input
        };
        e.run_name("compile.again");
        assert!(e.palette.take().is_some_and(|p| p.kind == Kind::Compile && p.input.is_empty()), "none yet: asks");
        e.compile_set("");
        assert!(e.message.contains("no compile command for .sh"), "{}", e.message);
        e.compile.commands.insert("sh".into(), "sh {file}".into());
        assert_eq!(asked(&mut e), "sh a.sh");
        assert!(!e.buffers.iter().any(|b| b.term.is_some()), "nothing runs before Enter");
        e.compile_set("sh a.sh");
        assert!(e.compile.overrides.is_empty() && e.buffers.iter().any(|b| b.term.is_some()), "unchanged: init.lua's stays");
        e.compile_set("sh -x a.sh");
        assert_eq!((asked(&mut e).as_str(), e.compile.overrides["sh"].as_str()), ("sh -x a.sh", "sh -x {file}"));
        e.compile_set(" ");
        assert_eq!(asked(&mut e), "sh a.sh", "empty: init.lua's again");
        e.run_name("terminal.open");
        assert_eq!(e.buffers.iter().filter(|b| b.term.is_some()).count(), 2, "a shell, not the compile output");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn up_and_down_go_through_the_commands_of_the_file_type() {
        let dir = std::env::temp_dir().join(format!("prowl-cc-hist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["a.sh", "b.sh", "c.py"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let open = |f: &str| {
            let mut e = Editor::new(vec![crate::buffer::Buffer::open(&dir.join(f)).unwrap()], Box::new(NoClip));
            e.recent_file = Some(dir.join("state/recent"));
            e.compile.commands.insert("sh".into(), "sh {file}".into());
            e
        };
        let go = |e: &mut Editor, keys: &str| {
            keys.split(' ').for_each(|k| e.key(k, None));
            e.palette.as_ref().unwrap().input.clone()
        };
        let mut e = open("a.sh");
        for c in ["true a.sh 1", "true a.sh 2", "sh a.sh", "true a.sh 1"] {
            e.compile_set(c);
        }
        // Another session and file, one with the command typed last not kept: init.lua's is filled in.
        let mut e = open("b.sh");
        assert_eq!(go(&mut e, "space c c"), "sh b.sh");
        assert_eq!(go(&mut e, "up"), "true b.sh 1", "the newest first, each once");
        assert_eq!(go(&mut e, "up"), "true b.sh 2");
        assert_eq!(go(&mut e, "up"), "true b.sh 2", "the filled in one is where it started");
        assert_eq!(go(&mut e, "down down"), "sh b.sh");
        e.key("", Some(" x"));
        assert_eq!((go(&mut e, "up up up"), go(&mut e, "down down down")), ("sh b.sh".into(), "sh b.sh x".into()), "what was typed is not lost");
        assert_eq!(go(&mut e, "escape space c c up"), "true b.sh 1", "opened again: from the newest");
        e.key("enter", None);
        assert_eq!((go(&mut e, "space c c"), go(&mut e, "up")), ("true b.sh 1".into(), "true b.sh 2".into()));
        let mut e = open("c.py");
        assert_eq!(go(&mut e, "space c c up"), "", "another type has its own");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Runs the script as the pane would (without the terminal) and returns its output.
    fn run(template: &str, src: &str, name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("prowl-cc-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(name);
        std::fs::write(&file, src).unwrap();
        let o = std::process::Command::new("sh").arg("-c").arg(script(template, &file)).current_dir(&dir).output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    #[test]
    fn compiles_then_runs_and_reports_each_step() {
        if std::process::Command::new("cc").arg("--version").output().is_err() {
            return eprintln!("no cc: skipped");
        }
        let out = run("cc {file} -o {out}", "#include <stdio.h>\nint main(void) { puts(\"hi\"); return 3; }\n", "it's.c");
        assert!(out.contains("Compilation finished\x1b[0m (exit 0) in "), "{out}");
        assert!(out.contains("\nhi\n"), "the program ran: {out}");
        assert!(out.contains("Program failed\x1b[0m (exit 3) in "), "{out}");
        let out = run("cc {file} -o {out}", "int main(void) { return x; }\n", "bad.c");
        assert!(out.contains("Compilation failed\x1b[0m (exit 1) in "), "{out}");
        assert!(!out.contains("Program"), "nothing ran: {out}");
    }

    #[test]
    fn a_command_that_runs_what_it_built_runs_it_once() {
        let out = run("cp {file} {out} && sh {out}; {out}", "echo ran\n", "s.sh");
        assert_eq!(out.matches("Program").count(), 1, "{out}");
        assert!(!out.contains("Compilation"), "{out}");
        // With arguments after `&& {out}`: two steps, as without it.
        let t = "cp {file} {out} && chmod +x {out} && {out} one 'two 2'";
        assert_eq!(steps(t), ("cp {file} {out} && chmod +x {out}", Some("{out} one 'two 2'".into())));
        let out = run(t, "#!/bin/sh\necho \"$# $2\"\n", "a.sh");
        assert!(out.contains("Compilation finished") && out.contains("\n2 two 2\n"), "{out}");
        assert_eq!(out.matches("Program").count(), 1, "{out}");
        let out = run("false {out} && {out} one", "", "b.sh");
        assert!(out.contains("Compilation failed\x1b[0m (exit 1)") && !out.contains("Program"), "{out}");
        assert_eq!(steps("sh -c 'cc {file} -o {out} && {out} a'").1, None, "not inside quotes");
    }

    #[test]
    fn a_command_without_out_just_runs() {
        let out = run("sh {file}", "echo ran\n", "plain.sh");
        assert!(out.contains("ran\n") && out.contains("Program finished\x1b[0m (exit 0)"), "{out}");
        assert!(!out.contains("Compilation"), "{out}");
    }
}
