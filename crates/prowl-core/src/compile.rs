//! Compile like Emacs (spec 5, M7): a command per file extension from init.lua (`prowl.cc.set`),
//! `{file}` and `{out}` filled in, run in a terminal pane below the code: the compiler's output,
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
    /// `compile.override`'s edits, by extension, until Prowl quits.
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

/// One `sh` word.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The `sh` script for `template` on `file`, run in the file's directory (names are relative to
/// it, as Emacs shows them): with `{out}`, compile, then run what it built;
/// without, just run. Each step ends with a status line, green (`terminal.green`, the theme's
/// `ok`) or red (`terminal.red`, its `error`), with the exit code and the time taken.
pub fn script(template: &str, file: &Path) -> String {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (file, out) = (quote(&name), quote(&format!("./{stem}")));
    let cmd = template.replace("{file}", &file).replace("{out}", &out);
    // `trap : INT`: Ctrl+C stops the program, not this script, so its status line still comes.
    let mut s = String::from(concat!(
        "printf '\\033]0;compile\\007'\n",
        "trap : INT\n",
        "took() { d=$(( ($(date +%s%N) - t) / 1000000 )); printf '%d.%03d s' $((d / 1000)) $((d % 1000)); }\n",
        "say() { if [ $1 -eq 0 ]; then printf '\\n\\033[32m%s finished\\033[0m (exit 0) in %s\\n' \"$2\" \"$(took)\"; else printf '\\n\\033[31m%s failed\\033[0m (exit %d) in %s\\n' \"$2\" $1 \"$(took)\"; fi; }\n",
    ));
    let echo = |c: &str| format!("printf '\\033[2m$ %s\\033[0m\\n' {}\n", quote(c));
    if template.contains("{out}") {
        s += &echo(&cmd);
        s += &format!("t=$(date +%s%N); {cmd}; c=$?; say $c Compilation; [ $c -eq 0 ] || exit $c\n");
        s += &format!("printf '\\n'\n{}t=$(date +%s%N); {out}; say $? Program\n", echo(&out));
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

    /// `compile.run`: saves the file, then compiles and runs it with its extension's command.
    fn compile_run(&mut self) {
        let Some((path, ext)) = self.compile_target() else { return };
        let Some(template) = self.compile.command(&ext).map(String::from) else {
            return self.message = format!("no compile command for .{ext} (prowl.cc.set(\"{ext}\", …) in init.lua, or Override Compile Command)");
        };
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

    /// `compile.override`: this extension's command, filled in for editing; Enter keeps it (until
    /// Prowl quits) and compiles.
    fn compile_override(&mut self) {
        let Some((_, ext)) = self.compile_target() else { return };
        let current = self.compile.command(&ext).unwrap_or_default().to_string();
        self.palette = Some(Palette::new(Kind::Compile, Vec::new(), current));
    }

    pub(crate) fn compile_set(&mut self, command: &str) {
        let Some((_, ext)) = self.compile_target() else { return };
        if command.trim().is_empty() {
            self.compile.overrides.remove(&ext);
        } else {
            self.compile.overrides.insert(ext, command.trim().to_string());
        }
        self.compile_run();
    }
}

pub(crate) fn commands(m: &mut HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[("compile.run", Editor::compile_run), ("compile.override", Editor::compile_override)];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_from_the_lua_forms() {
        assert_eq!(template("clang++", Some("-Wall -O0 -g")), "clang++ -Wall -O0 -g {file} -o {out}");
        assert_eq!(template("python3", None), "python3 {file}");
        assert_eq!(template("gcc {file} -lm -o {out}", None), "gcc {file} -lm -o {out}");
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
    fn a_command_without_out_just_runs() {
        let out = run("sh {file}", "echo ran\n", "s.sh");
        assert!(out.contains("ran\n") && out.contains("Program finished\x1b[0m (exit 0)"), "{out}");
        assert!(!out.contains("Compilation"), "{out}");
    }
}
