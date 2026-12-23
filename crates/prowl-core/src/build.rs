//! The build buffer (spec 3.2, decision 0008): a Meson or CMake project's configure, build,
//! test, run and clean on single keys, its targets, options and tests listed, and the output,
//! where `n`/`p` step through the compiler's problems and Enter jumps to the source. Steps run
//! the build tools through `sh` on a thread, like `rg` for grep; the UI draws the buffer.

use std::{
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Instant,
};

use crate::{
    anim::Smooth,
    buffer::Buffer,
    editor::Editor,
    palette::{Kind, Palette},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum System {
    Meson,
    Cmake,
}

impl System {
    pub fn name(self) -> &'static str {
        match self {
            System::Meson => "Meson",
            System::Cmake => "CMake",
        }
    }

    pub fn file(self) -> &'static str {
        match self {
            System::Meson => "meson.build",
            System::Cmake => "CMakeLists.txt",
        }
    }
}

/// The five steps, in the toolbar's order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Configure,
    Build,
    Test,
    Run,
    Clean,
}

impl Step {
    pub const ALL: [Step; 5] = [Step::Configure, Step::Build, Step::Test, Step::Run, Step::Clean];

    pub fn name(self) -> &'static str {
        match self {
            Step::Configure => "Configure",
            Step::Build => "Build",
            Step::Test => "Test",
            Step::Run => "Run",
            Step::Clean => "Clean",
        }
    }

    /// While it runs: "Building".
    pub fn doing(self) -> &'static str {
        match self {
            Step::Configure => "Configuring",
            Step::Build => "Building",
            Step::Test => "Testing",
            Step::Run => "Running",
            Step::Clean => "Cleaning",
        }
    }
}

/// The toolbar's buttons after the steps (Config, then the system switch's two halves), by the
/// command a click runs; then the build directory's chip. A click on button `k` is link
/// `BUTTON + k` in the UI's link list.
pub const BUTTONS: [&str; 9] = ["build.configure", "build.build", "build.test", "build.run", "build.clean", "build.edit", "build.switch_system", "build.switch_system", "build.switch_dir"];
pub const BUTTON: usize = 1 << 32;
/// A click on `Build::files[k]` is link `FILE + k`.
pub const FILE: usize = 1 << 33;

/// A compiler's `path:line:col: error|warning: …` in the output.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// Output line it is on.
    pub at: usize,
    pub path: PathBuf,
    /// Line and column, from 0.
    pub line: usize,
    pub col: usize,
    pub error: bool,
}

/// Another file the output names (a log, a failed test's source), to click on.
#[derive(Clone, Debug, PartialEq)]
pub struct FileLink {
    /// Output line it is on, and its characters there.
    pub at: usize,
    pub chars: std::ops::Range<usize>,
    pub path: PathBuf,
    /// Line and column, from 0, when it names them.
    pub pos: Option<(usize, usize)>,
}

/// A step's output as its thread reads it: lines, then the exit code (None: killed) and time.
#[derive(Default)]
pub struct Output {
    pub lines: Vec<String>,
    pub done: Option<(Option<i32>, f32)>,
}

pub struct Build {
    pub root: PathBuf,
    pub system: System,
    /// Meson: one of the root's configured directories (`pick_dir`), or a new one's name; CMake: `build`.
    pub dir: PathBuf,
    /// Name and kind (`executable`, `static library`, `test`), the file of each, options (name,
    /// value) and tests (name, passed in the last run).
    pub targets: Vec<(String, String, Option<PathBuf>)>,
    pub options: Vec<(String, String)>,
    pub tests: Vec<(String, Option<bool>)>,
    /// The build file changed since the last configure; the root also has the other system's file.
    pub stale: bool,
    pub switchable: bool,
    /// The compiler, as `clang 22`, from the configured build directory.
    pub compiler: Option<String>,
    /// The step running or last run, its command line and output.
    pub step: Option<Step>,
    pub command: String,
    pub output: Arc<Mutex<Output>>,
    /// Output lines read for problems and test results so far, the problems, the one `n`/`p`
    /// went to.
    seen: usize,
    pub problems: Vec<Problem>,
    pub files: Vec<FileLink>,
    pub current: Option<usize>,
    /// The step's process group, to stop it.
    pid: Option<u32>,
    /// Ninja's `[done/total]`, for the progress bar.
    pub progress: Option<(usize, usize)>,
    /// Output scroll from the top (points), content and pane height, a line's height (set by the
    /// UI); `follow` keeps the newest output in view; `goto` an output line to bring into view.
    pub scroll: Smooth,
    pub height: f32,
    pub page: f32,
    pub line: f32,
    pub follow: bool,
    pub goto: Option<usize>,
    pub fade: Smooth,
    /// Wrapped output (set by the UI): characters per row, and the rows through each line.
    pub cols: usize,
    pub rows: Vec<usize>,
}

impl Drop for Build {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The project around `start`: the outermost of the directories, going up, that hold a
/// `meson.build` (else `CMakeLists.txt`) one after another.
pub fn find_root(start: &Path) -> Option<(PathBuf, System)> {
    for system in [System::Meson, System::Cmake] {
        let mut found = None;
        for dir in start.ancestors() {
            if dir.join(system.file()).is_file() {
                found = Some(dir.to_path_buf());
            } else if found.is_some() {
                break;
            }
        }
        if let Some(root) = found {
            return Some((root, system));
        }
    }
    None
}

/// The directories in `root` that Meson configured for it, the last configured first.
/// shortcut: only directly in the root, look deeper when a project keeps them in `builds/…`
fn meson_dirs(root: &Path) -> Vec<PathBuf> {
    let root = std::fs::canonicalize(root).unwrap_or(root.to_path_buf());
    let mut dirs: Vec<_> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let dir = e.path();
            let source = json(&dir.join("meson-info/meson-info.json"))?["directories"]["source"].as_str().map(std::fs::canonicalize)?.ok()?;
            let time = std::fs::metadata(dir.join("build.ninja")).and_then(|m| m.modified()).ok()?;
            (source == root).then_some((time, dir))
        })
        .collect();
    dirs.sort_by(|a, b| b.cmp(a));
    dirs.into_iter().map(|d| d.1).collect()
}

/// The Meson build directory to show: the one picked before, else the one `.clangd` names, else
/// the last configured, else `build`, still to be made.
fn pick_dir(root: &Path, picked: Option<PathBuf>) -> PathBuf {
    let dirs = meson_dirs(root);
    let clangd = std::fs::read_to_string(root.join(".clangd")).unwrap_or_default();
    let named = clangd.lines().find_map(|l| l.trim().strip_prefix("CompilationDatabase:")).map(|v| root.join(v.split(" #").next().unwrap_or(v).trim().trim_matches(['"', '\''])));
    [picked, named].into_iter().flatten().find(|d| dirs.contains(d)).or_else(|| dirs.first().cloned()).unwrap_or_else(|| root.join("build"))
}

fn json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// The C++ (else C) compiler in Meson's `--compilers` answer.
fn meson_compiler(v: &serde_json::Value) -> Option<String> {
    ["cpp", "c"].iter().find_map(|l| Some(compiler(v["host"][l]["id"].as_str()?, v["host"][l]["version"].as_str()?)))
}

/// A configured Meson directory's row in the list: `build-meson   clang 22, debug`.
fn dir_row(dir: &Path) -> String {
    let info = |name: &str| json(&dir.join("meson-info").join(name)).unwrap_or_default();
    let kind = info("intro-buildoptions.json").as_array().into_iter().flatten().find(|o| o["name"] == "buildtype").and_then(|o| o["value"].as_str().map(String::from));
    let about: Vec<String> = [meson_compiler(&info("intro-compilers.json")), kind].into_iter().flatten().collect();
    format!("{}   {}", dir.file_name().unwrap_or_default().to_string_lossy(), about.join(", "))
}

/// A path for `sh`, in single quotes.
fn quote(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"))
}

/// The problem a compiler line reports: `path:line:col: error: …` (also `fatal error`, and
/// without a column), the path relative to `dir`.
pub fn problem(text: &str, dir: &Path) -> Option<(PathBuf, usize, usize, bool)> {
    let (head, rest) = text.split_once(": ")?;
    let error = if rest.starts_with("error") || rest.starts_with("fatal error") {
        true
    } else if rest.starts_with("warning") {
        false
    } else {
        return None;
    };
    let mut parts = head.rsplitn(3, ':');
    let (a, b, c) = (parts.next()?, parts.next(), parts.next());
    let (path, line, col) = match (b, c) {
        (Some(l), Some(p)) if l.parse::<usize>().is_ok() => (p, l.parse::<usize>().ok()?, a.parse::<usize>().ok()?),
        (Some(p), _) => (p, a.parse::<usize>().ok()?, 1),
        _ => return None,
    };
    if path.is_empty() || path.contains(' ') {
        return None;
    }
    Some((dir.join(path), line.saturating_sub(1), col.saturating_sub(1), error))
}

/// The text files and images that output line `at` names, as `path`, `path:line` or
/// `path:line:col`, relative to the first of `dirs` that has them.
/// shortcut: a path with a space in it is not found, match against the directory when one is needed
fn file_links(at: usize, text: &str, dirs: [&Path; 2]) -> Vec<FileLink> {
    let edge = |c: char| c.is_whitespace() || "'\"`()[]<>{},;=".contains(c);
    text.split(edge)
        .filter_map(|word| {
            let word = word.trim_end_matches([':', '.']);
            let (path, pos) = match word.rsplit_once(':').and_then(|(p, n)| Some((p, n.parse::<usize>().ok()?))) {
                Some((p, n)) => match p.rsplit_once(':').and_then(|(p, l)| Some((p, l.parse::<usize>().ok()?))) {
                    Some((p, l)) => (p, Some((l.saturating_sub(1), n.saturating_sub(1)))),
                    None => (p, Some((n.saturating_sub(1), 0))),
                },
                None => (word, None),
            };
            if !path.contains(['/', '.']) {
                return None; // a plain word, or a program
            }
            let path = dirs.iter().map(|d| d.join(path)).find(|p| p.is_file())?;
            if !crate::picture::is_image(&path) {
                // Objects, libraries and programs are no use in the editor.
                let mut head = Vec::new();
                std::fs::File::open(&path).ok()?.take(1024).read_to_end(&mut head).ok()?;
                if head.contains(&0) {
                    return None;
                }
            }
            let start = text[..word.as_ptr() as usize - text.as_ptr() as usize].chars().count();
            Some(FileLink { at, chars: start..start + word.chars().count(), path: std::fs::canonicalize(&path).unwrap_or(path), pos })
        })
        .collect()
}

/// A test result line: Meson's ` 1/3 suite:name  OK  0.01s` or CTest's `1/3 Test #1: name ....   Passed`.
fn test_result(text: &str) -> Option<(&str, bool)> {
    let mut words = text.split_whitespace();
    if !words.next()?.split_once('/').is_some_and(|(a, b)| a.parse::<u32>().is_ok() && b.parse::<u32>().is_ok()) {
        return None;
    }
    let (name, words): (&str, Vec<&str>) = match words.next()? {
        "Test" => (words.nth(1)?, words.collect()),
        n => (n, words.collect()),
    };
    let name = name.rsplit(':').next()?;
    let pass = words.iter().find_map(|w| match w.trim_start_matches(['.', '*']) {
        "OK" | "Passed" | "EXPECTEDFAIL" => Some(true),
        "FAIL" | "Failed" | "TIMEOUT" | "UNEXPECTEDPASS" | "ERROR" | "Timeout" => Some(false),
        _ => None,
    })?;
    Some((name, pass))
}

/// `clang 22` for Meson's compiler id `clang` (CMake's `Clang`; `GNU` is gcc) of version 22.1.0.
fn compiler(id: &str, version: &str) -> String {
    let name = if id == "GNU" { "gcc".into() } else { id.to_lowercase() };
    format!("{name} {}", version.split('.').next().unwrap_or(version))
}

/// The language standard as the toolbar's chip shows it: `c++23` or CMake's `23` as `C++23`.
pub fn standard(options: &[(String, String)]) -> Option<String> {
    let v = &options.iter().find(|o| matches!(o.0.as_str(), "cpp_std" | "CMAKE_CXX_STANDARD"))?.1;
    let v = v.split(',').next()?; // newer Meson lists fallbacks: `c++23,c++20`
    let n = v.strip_prefix("gnu++").or_else(|| v.strip_prefix("c++")).unwrap_or(v);
    n.starts_with(|c: char| c.is_ascii_digit()).then(|| format!("{}++{n}", if v.starts_with("gnu") { "GNU" } else { "C" }))
}

/// Progress at a line's start: Ninja's `[done/total]`, or Make's `[ 25%]` (as 25/100).
fn progress(text: &str) -> Option<(usize, usize)> {
    let inside = text.strip_prefix('[')?.split_once(']')?.0;
    if let Some(pct) = inside.strip_suffix('%') {
        return Some((pct.trim().parse().ok()?, 100));
    }
    let (a, b) = inside.split_once('/')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

impl Build {
    /// `dir`: the build directory, configured or not.
    pub fn new(root: PathBuf, system: System, dir: PathBuf) -> Self {
        let mut b = Self { root, system, dir, targets: Vec::new(), options: Vec::new(), tests: Vec::new(), stale: false, switchable: false, compiler: None, step: None, command: String::new(), output: Arc::default(), seen: 0, problems: Vec::new(), files: Vec::new(), current: None, pid: None, progress: None, scroll: Smooth::default(), height: 0.0, page: 0.0, line: 0.0, follow: true, goto: None, fade: Smooth::default(), cols: 0, rows: Vec::new() };
        b.introspect();
        b
    }

    pub fn running(&self) -> bool {
        self.pid.is_some()
    }

    /// The file `meson`/`cmake` writes when configured, to tell whether the build file is newer.
    fn configured(&self) -> PathBuf {
        match self.system {
            System::Meson => self.dir.join("build.ninja"),
            System::Cmake => self.dir.join("CMakeCache.txt"),
        }
    }

    /// The first executable that is not a test: what Run runs.
    pub fn program(&self) -> Option<&Path> {
        self.targets.iter().find(|t| t.1 == "executable").and_then(|t| t.2.as_deref())
    }

    /// `env`: option `build.env`, put before a configure (both tools keep the compiler they find then).
    fn command_for(&self, step: Step, env: &str) -> Result<String, String> {
        let d = quote(&self.dir);
        let configured = self.configured().is_file();
        let cmd = match (self.system, step) {
            (System::Meson, Step::Configure) if configured => format!("meson setup --reconfigure {d}"),
            (System::Meson, Step::Configure) => format!("{env} meson setup {d}").trim_start().into(),
            (System::Meson, Step::Build) => format!("meson compile -C {d}"),
            (System::Meson, Step::Test) => format!("meson test -C {d}"),
            (System::Meson, Step::Clean) => format!("meson compile -C {d} --clean"),
            // The file API's query makes CMake describe its targets (read by `introspect`).
            (System::Cmake, Step::Configure) => {
                let q = self.dir.join(".cmake/api/v1/query/codemodel-v2");
                q.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::write(&q, "")).map_err(|e| format!("build: {e}"))?;
                format!("{env} cmake -S {} -B {d} -DCMAKE_EXPORT_COMPILE_COMMANDS=ON", quote(&self.root)).trim_start().into()
            }
            (System::Cmake, Step::Build) => format!("cmake --build {d}"),
            (System::Cmake, Step::Test) => format!("ctest --test-dir {d} --output-on-failure"),
            (System::Cmake, Step::Clean) => format!("cmake --build {d} --target clean"),
            (_, Step::Run) => {
                let p = self.program().ok_or("no executable target (configure first?)")?;
                let build = self.command_for(Step::Build, env)?;
                format!("{build} && {}", quote(p))
            }
        };
        if !configured && !matches!(step, Step::Configure) {
            return Err(format!("{} is not configured: press c", self.dir.display()));
        }
        Ok(cmd)
    }

    /// Starts `step` (stopping one running), its output read on a thread that calls `wake`.
    pub fn start(&mut self, step: Step, env: &str, wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Result<(), String> {
        let cmd = self.command_for(step, env)?;
        self.stop();
        use std::os::unix::process::CommandExt;
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(format!("exec 2>&1; {cmd}"))
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("sh: {e}"))?;
        let out = Arc::new(Mutex::new(Output { lines: vec![format!("$ {cmd}")], done: None }));
        (self.step, self.command, self.output, self.seen, self.pid) = (Some(step), cmd, out.clone(), 0, Some(child.id()));
        (self.problems, self.current, self.progress, self.follow) = (Vec::new(), None, None, true);
        self.files.clear();
        self.rows.clear();
        if step == Step::Test {
            self.tests.iter_mut().for_each(|t| t.1 = None);
        }
        let stdout = child.stdout.take().expect("piped");
        std::thread::spawn(move || {
            let t = Instant::now();
            let wake = || {
                if let Some(w) = &wake {
                    w();
                }
            };
            for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line).trim_end_matches('\r').to_string();
                out.lock().expect("build output").lines.push(line);
                wake();
            }
            let code = child.wait().ok().and_then(|s| s.code());
            out.lock().expect("build output").done = Some((code, t.elapsed().as_secs_f32()));
            wake();
        });
        Ok(())
    }

    /// Stops the running step: its whole process group (`sh`, ninja, the compilers).
    pub fn stop(&mut self) {
        if let Some(pid) = self.pid.take() {
            let _ = Command::new("kill").args(["-TERM", "--", &format!("-{pid}")]).stderr(Stdio::null()).status();
        }
    }

    /// Reads new output for problems, progress and test results; when the step ended, lists the
    /// project again. True when anything changed.
    pub fn poll(&mut self) -> bool {
        let out = self.output.clone();
        let out = out.lock().expect("build output");
        let mut changed = self.seen < out.lines.len();
        // Compilers name files relative to the build directory (Meson) or absolute.
        for (i, l) in out.lines.iter().enumerate().skip(self.seen) {
            if let Some((path, line, col, error)) = problem(l, &self.dir) {
                let path = std::fs::canonicalize(&path).unwrap_or(path); // `build/../src/a.cpp` is the open `src/a.cpp`
                self.problems.push(Problem { at: i, path, line, col, error });
            } else {
                self.files.extend(file_links(i, l, [&self.dir, &self.root]));
            }
            if let Some(p) = progress(l) {
                self.progress = Some(p);
            }
            if let Some((name, pass)) = test_result(l)
                && let Some(t) = self.tests.iter_mut().find(|t| t.0 == name)
            {
                t.1 = Some(pass);
            }
        }
        self.seen = out.lines.len();
        if out.done.is_some() && self.pid.is_some() {
            self.pid = None;
            drop(out);
            self.introspect();
            changed = true;
        }
        changed
    }

    /// Targets, options and tests from the configured build directory, and whether the build
    /// file changed since.
    pub fn introspect(&mut self) {
        if !self.check_stale() {
            return;
        }
        let old: Vec<(String, Option<bool>)> = std::mem::take(&mut self.tests);
        match self.system {
            System::Meson => self.meson(),
            System::Cmake => self.cmake(),
        }
        // Results of the last run stay with the tests still there.
        for t in &mut self.tests {
            t.1 = old.iter().find(|o| o.0 == t.0).and_then(|o| o.1);
        }
    }

    /// Sets `stale` (the build file is newer than the configure) and `switchable`; false when
    /// not configured.
    pub fn check_stale(&mut self) -> bool {
        let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let conf = mtime(&self.configured());
        self.stale = conf.is_some_and(|c| mtime(&self.root.join(self.system.file())).is_some_and(|f| f > c));
        self.switchable = self.root.join(self.other().file()).is_file();
        conf.is_some()
    }

    /// The buffer is shown: the build file may have changed (Meson's own steps reconfigure
    /// first), or the project been configured outside Prowl.
    pub fn shown(&mut self) {
        if self.targets.is_empty() && !self.running() {
            if self.system == System::Meson && self.step.is_none() && !self.configured().is_file() {
                self.dir = pick_dir(&self.root, None);
            }
            self.introspect();
        } else {
            self.check_stale();
        }
    }

    fn other(&self) -> System {
        match self.system {
            System::Meson => System::Cmake,
            System::Cmake => System::Meson,
        }
    }

    fn meson(&mut self) {
        let Ok(out) = Command::new("meson").args(["introspect", "--targets", "--tests", "--buildoptions", "--compilers"]).arg(&self.dir).stderr(Stdio::null()).output() else { return };
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else { return };
        self.compiler = meson_compiler(&v["compilers"]);
        let tests: Vec<&str> = v["tests"].as_array().into_iter().flatten().filter_map(|t| t["cmd"][0].as_str()).collect();
        self.tests = v["tests"].as_array().into_iter().flatten().filter_map(|t| Some((t["name"].as_str()?.to_string(), None))).collect();
        self.targets = v["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                let file = t["filename"][0].as_str().map(PathBuf::from);
                let kind = t["type"].as_str()?;
                let kind = if file.as_deref().is_some_and(|f| tests.iter().any(|c| Path::new(c) == f)) { "test" } else { kind };
                Some((t["name"].as_str()?.to_string(), kind.to_string(), file))
            })
            .collect();
        // The options people change, then the project's own.
        const SHOWN: [&str; 6] = ["buildtype", "cpp_std", "c_std", "b_sanitize", "b_lto", "warning_level"];
        let opts: Vec<&serde_json::Value> = v["buildoptions"].as_array().into_iter().flatten().collect();
        // Lists (newer Meson's `b_sanitize`) joined, an empty one as `none`.
        let value = |o: &serde_json::Value| match &o["value"] {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Array(a) if a.is_empty() => "none".into(),
            serde_json::Value::Array(a) => a.iter().map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string)).collect::<Vec<_>>().join(","),
            other => other.to_string(),
        };
        let mut shown: Vec<(String, String)> = SHOWN.iter().filter_map(|n| opts.iter().find(|o| o["name"] == *n).map(|o| (n.to_string(), value(o)))).collect();
        shown.extend(opts.iter().filter(|o| o["section"] == "user").filter_map(|o| Some((o["name"].as_str()?.to_string(), value(o)))));
        self.options = shown;
    }

    fn cmake(&mut self) {
        // Targets from the file API's reply: index → codemodel → one file per target.
        let reply = self.dir.join(".cmake/api/v1/reply");
        let read = |name: &str| std::fs::read(reply.join(name)).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
        let index = std::fs::read_dir(&reply).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("index-")).max();
        let model = index.as_deref().and_then(read).and_then(|i| read(i["reply"]["codemodel-v2"]["jsonFile"].as_str()?));
        let tests = Command::new("ctest").args(["--test-dir"]).arg(&self.dir).arg("-N").stderr(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        // `  Test #1: name`
        self.tests = tests.lines().filter_map(|l| Some((l.trim().strip_prefix("Test #")?.split_once(": ")?.1.trim().to_string(), None))).collect();
        self.targets = model
            .iter()
            .flat_map(|m| m["configurations"][0]["targets"].as_array().cloned().unwrap_or_default())
            .filter_map(|t| {
                let t = read(t["jsonFile"].as_str()?)?;
                let kind = t["type"].as_str()?.to_lowercase().replace('_', " ");
                if kind == "utility" {
                    return None;
                }
                let file = t["artifacts"][0]["path"].as_str().map(|p| self.dir.join(p));
                let name = t["name"].as_str()?.to_string();
                let kind = if self.tests.iter().any(|x| x.0 == name) { "test".into() } else { kind };
                Some((name, kind, file))
            })
            .collect();
        // Options: the build type, then the cache's plain switches and strings that are not CMake's own.
        let cache = std::fs::read_to_string(self.dir.join("CMakeCache.txt")).unwrap_or_default();
        // The compiler from what CMake found out about it: `CMakeFiles/<version>/CMakeCXXCompiler.cmake`.
        let found = std::fs::read_dir(self.dir.join("CMakeFiles")).into_iter().flatten().flatten().find_map(|e| std::fs::read_to_string(e.path().join("CMakeCXXCompiler.cmake")).ok()).unwrap_or_default();
        let set = |var: &str| found.lines().find_map(|l| l.strip_prefix("set(")?.strip_prefix(var)?.strip_prefix(" \"")?.strip_suffix("\")"));
        self.compiler = set("CMAKE_CXX_COMPILER_ID").zip(set("CMAKE_CXX_COMPILER_VERSION")).map(|(id, v)| compiler(id, v));
        self.options = cache
            .lines()
            .filter_map(|l| {
                let (key, value) = l.split_once('=')?;
                let (name, ty) = key.split_once(':')?;
                let shown = name == "CMAKE_BUILD_TYPE" || name == "CMAKE_CXX_STANDARD" || (matches!(ty, "BOOL" | "STRING") && !name.starts_with("CMAKE_") && !name.starts_with("FETCHCONTENT_"));
                shown.then(|| (name.to_string(), if value.is_empty() { "none".into() } else { value.to_string() }))
            })
            .collect();
    }

    /// Moves to the next (or previous) problem, wrapping, and brings its line into view.
    fn step_problem(&mut self, by: isize) {
        if self.problems.is_empty() {
            return;
        }
        let n = self.problems.len() as isize;
        let i = match self.current {
            Some(c) => (c as isize + by).rem_euclid(n),
            None if by > 0 => 0,
            None => n - 1,
        } as usize;
        self.current = Some(i);
        self.goto = Some(self.problems[i].at);
        self.follow = false;
    }

    fn scroll_by(&mut self, d: f32) {
        self.scroll.target = (self.scroll.target + d).clamp(0.0, (self.height - self.page).max(0.0));
        self.follow = self.scroll.target >= self.height - self.page - 1.0;
    }
}

impl Editor {
    /// The focused build buffer; from another buffer (the palette), the project's, opened first.
    fn build(&mut self) -> Option<&mut Build> {
        if self.buf().build.is_none() {
            self.open_build();
        }
        let bi = self.view().buf;
        self.buffers[bi].build.as_deref_mut()
    }

    /// `build.open`: the build buffer of the project around this file (else the working
    /// directory), opened in this pane, or shown if it is open.
    fn open_build(&mut self) {
        let start = self.buf().path.as_deref().and_then(Path::parent).map(Path::to_path_buf).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
        let start = std::fs::canonicalize(&start).unwrap_or(start);
        let Some((root, system)) = find_root(&start) else {
            self.message = "no meson.build or CMakeLists.txt here or above".into();
            return;
        };
        let i = match self.buffers.iter().position(|b| b.build.as_ref().is_some_and(|b| b.root == root)) {
            Some(i) => i,
            None => {
                let mut b = Buffer::new("", None);
                let dir = self.build_dir(&root, system);
                b.build = Some(Box::new(Build::new(root, system, dir)));
                self.buffers.push(b);
                self.buffers.len() - 1
            }
        };
        self.show_buffer(i);
        self.message.clear();
    }

    /// The build directory last picked for the project `root` (kept in the state directory).
    fn picked_dir(&self, root: &Path) -> Option<PathBuf> {
        self.read_list("builds").into_iter().rev().map(PathBuf::from).find(|d| d.parent() == Some(root))
    }

    /// The directory to show the project `root` with.
    fn build_dir(&self, root: &Path, system: System) -> PathBuf {
        match system {
            System::Meson => pick_dir(root, self.picked_dir(root)),
            System::Cmake => root.join("build"),
        }
    }

    /// Shows the project with another build system or directory, stopping a step that runs.
    fn reopen_build(&mut self, system: System, dir: PathBuf) {
        let Some(b) = self.build() else { return };
        let fade = b.fade;
        *b = Build::new(b.root.clone(), system, dir);
        b.fade = fade;
    }

    /// `build.switch_dir`: lists the project's configured Meson directories, then a row for a new one.
    fn list_build_dirs(&mut self) {
        let Some(b) = self.build() else { return };
        if b.system != System::Meson {
            return self.message = "only Meson build directories can be switched".into();
        }
        let dirs = meson_dirs(&b.root);
        let rows = dirs.iter().map(|d| dir_row(d)).chain(["New configuration…".into()]).collect();
        let mut p = Palette::new(Kind::BuildDir, rows, String::new());
        p.selected = dirs.iter().position(|d| *d == b.dir).unwrap_or(0);
        p.roots = dirs.iter().map(|d| d.to_string_lossy().into_owned()).collect();
        self.palette = Some(p);
    }

    /// Enter in that list: shows the directory, and remembers it for the project. The last row,
    /// or a name that is not listed: asks for the new one's name.
    pub(crate) fn pick_build_dir(&mut self, p: &Palette) {
        let Some(dir) = p.matches.get(p.selected).and_then(|m| p.roots.get(m.0)) else {
            let typed = if p.matches.is_empty() { p.input.clone() } else { String::new() };
            return self.palette = Some(Palette::new(Kind::BuildName, Vec::new(), typed));
        };
        self.push_list("builds", dir);
        if self.build().is_some_and(|b| b.dir != Path::new(dir)) {
            self.reopen_build(System::Meson, dir.into());
        }
    }

    /// The new configuration's name (none: `build`): configures the project in that directory.
    pub(crate) fn name_build_dir(&mut self, input: &str) {
        let Some(root) = self.build().map(|b| b.root.clone()) else { return };
        let name = Some(input.trim()).filter(|n| !n.is_empty()).unwrap_or("build");
        let dir = root.join(name);
        let wrong = if name.contains('/') || matches!(name, "." | "..") {
            Some("a name, not a path")
        } else if meson_dirs(&root).contains(&dir) {
            Some("configured already (d shows it)")
        } else if dir.exists() && !dir.join("meson-private").is_dir() && !std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_none()) {
            Some("there already, and not Meson's") // `src`: the build files would land among the sources
        } else {
            None
        };
        if let Some(why) = wrong {
            self.message = format!("{name}: {why}");
            return self.palette = Some(Palette::new(Kind::BuildName, Vec::new(), input.into()));
        }
        self.push_list("builds", &dir.to_string_lossy());
        self.reopen_build(System::Meson, dir);
        self.run_step(Step::Configure);
    }

    /// `build.configure`: asks for a name first when the project has no Meson directory yet.
    fn configure(&mut self) {
        let Some(b) = self.build() else { return };
        // After a configure that failed, again in the same directory.
        if b.system == System::Meson && b.step.is_none() && !b.configured().is_file() {
            return self.palette = Some(Palette::new(Kind::BuildName, Vec::new(), String::new()));
        }
        self.run_step(Step::Configure);
    }

    fn run_step(&mut self, step: Step) {
        let env = self.search.opts.build_env.clone();
        let wake = self.lsp.wake.clone();
        let Some(b) = self.build() else { return };
        let r = b.start(step, &env, wake);
        self.message = r.err().unwrap_or_default();
    }

    /// Enter: the source of the problem `n`/`p` went to (else the first).
    fn jump_problem(&mut self) {
        let Some(b) = self.build() else { return };
        let Some(p) = b.problems.get(b.current.unwrap_or(0)).cloned() else {
            self.message = "no problems".into();
            return;
        };
        self.jump_to(&p.path, p.line, p.col);
    }

    /// A click in build buffer `buf`: on problem `i`'s path, on file `i - FILE` of the output, or
    /// on toolbar button `i - BUTTON`.
    pub fn build_click(&mut self, buf: usize, i: usize) {
        if let Some(k) = i.checked_sub(FILE) {
            let Some(f) = self.buffers[buf].build.as_ref().and_then(|b| b.files.get(k)).cloned() else { return };
            return match f.pos {
                Some((line, col)) => self.jump_to(&f.path, line, col),
                None => self.open_path(&f.path.to_string_lossy()),
            };
        }
        if let Some(name) = i.checked_sub(BUTTON).and_then(|k| BUTTONS.get(k)) {
            let cmd = self.registry.get(name).expect("builtin");
            return self.run(cmd);
        }
        if let Some(b) = self.buffers[buf].build.as_deref_mut()
            && i < b.problems.len()
        {
            b.current = Some(i);
            self.jump_problem();
        }
    }

    /// Reads build steps' new output; true when any changed. Run when a step's thread wakes the UI.
    pub fn refresh_builds(&mut self) -> bool {
        let mut changed = false;
        for b in self.buffers.iter_mut().filter_map(|b| b.build.as_deref_mut()) {
            changed |= b.poll();
        }
        changed
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("build.open", Editor::open_build),
        ("build.configure", Editor::configure),
        ("build.build", |e| e.run_step(Step::Build)),
        ("build.test", |e| e.run_step(Step::Test)),
        ("build.run", |e| e.run_step(Step::Run)),
        ("build.clean", |e| e.run_step(Step::Clean)),
        ("build.stop", |e| e.build().into_iter().for_each(Build::stop)),
        ("build.next_problem", |e| e.build().into_iter().for_each(|b| b.step_problem(1))),
        ("build.previous_problem", |e| e.build().into_iter().for_each(|b| b.step_problem(-1))),
        ("build.jump", Editor::jump_problem),
        ("build.edit", |e| {
            let Some(f) = e.build().map(|b| b.root.join(b.system.file())) else { return };
            e.open_path(&f.to_string_lossy());
        }),
        ("build.switch_system", |e| {
            let Some(b) = e.build() else { return };
            if !b.switchable {
                return e.message = format!("no {} here", b.other().file());
            }
            let other = b.other();
            let root = b.root.clone();
            let dir = e.build_dir(&root, other);
            e.reopen_build(other, dir);
        }),
        ("build.switch_dir", Editor::list_build_dirs),
        ("build.scroll_down", |e| e.build().into_iter().for_each(|b| b.scroll_by(3.0 * b.line))),
        ("build.scroll_up", |e| e.build().into_iter().for_each(|b| b.scroll_by(-3.0 * b.line))),
        ("build.half_page_down", |e| e.build().into_iter().for_each(|b| b.scroll_by(b.page / 2.0))),
        ("build.half_page_up", |e| e.build().into_iter().for_each(|b| b.scroll_by(-b.page / 2.0))),
        ("build.top", |e| e.build().into_iter().for_each(|b| b.scroll_by(-b.height))),
        ("build.bottom", |e| e.build().into_iter().for_each(|b| b.scroll_by(b.height))),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_compiler_problems_tests_and_progress() {
        let d = Path::new("/p/build");
        assert_eq!(problem("../src/parser.cpp:57:21: error: no member named 'peek_token'", d), Some((PathBuf::from("/p/build/../src/parser.cpp"), 56, 20, true)));
        assert_eq!(problem("/abs/a.c:3: warning: x", d), Some((PathBuf::from("/abs/a.c"), 2, 0, false)));
        assert_eq!(problem("a.cpp:1:2: fatal error: 'x.h' file not found", d).map(|p| p.3), Some(true));
        assert_eq!(problem("a.cpp:1:2: note: here", d), None);
        assert_eq!(problem("[27/34] Compiling C++ object", d), None);
        assert_eq!(problem("ninja: build stopped: subcommand failed.", d), None);
        assert_eq!(test_result(" 1/3 scalc:lexer_basic        OK              0.01s"), Some(("lexer_basic", true)));
        assert_eq!(test_result("3/3 parser_basic     FAIL            0.02s   exit status 1"), Some(("parser_basic", false)));
        assert_eq!(test_result("1/2 Test #1: lexer_basic ......................   Passed    0.00 sec"), Some(("lexer_basic", true)));
        assert_eq!(test_result("2/2 Test #2: parser_basic .....................***Failed    0.00 sec"), Some(("parser_basic", false)));
        assert_eq!(test_result("[1/2] Compiling"), None);
        assert_eq!(progress("[27/34] Compiling C++ object scalc.p/src_parser.cpp.o"), Some((27, 34)));
        assert_eq!(progress("[ 25%] Building CXX object"), Some((25, 100)));
        assert_eq!(compiler("clang", "22.1.0"), "clang 22");
        assert_eq!(compiler("GNU", "16.2.1"), "gcc 16");
        let opt = |n: &str, v: &str| vec![(n.to_string(), v.to_string())];
        assert_eq!(standard(&opt("cpp_std", "c++23")).as_deref(), Some("C++23"));
        assert_eq!(standard(&opt("cpp_std", "gnu++20,c++17")).as_deref(), Some("GNU++20"));
        assert_eq!(standard(&opt("CMAKE_CXX_STANDARD", "23")).as_deref(), Some("C++23"));
        assert_eq!(standard(&opt("cpp_std", "none")), None);
    }

    #[test]
    fn finds_the_outermost_project() {
        let t = std::env::temp_dir().join(format!("prowl-build-{}", std::process::id()));
        std::fs::create_dir_all(t.join("sub/src")).unwrap();
        std::fs::write(t.join("meson.build"), "").unwrap();
        std::fs::write(t.join("sub/meson.build"), "").unwrap();
        assert_eq!(find_root(&t.join("sub/src")), Some((t.clone(), System::Meson)));
        // A Build: command from a code buffer (the palette) opens the project's build buffer.
        std::fs::write(t.join("sub/src/a.c"), "").unwrap();
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let mut e = Editor::new(vec![Buffer::open(&t.join("sub/src/a.c")).unwrap()], Box::new(NoClip));
        e.run(e.registry.get("build.next_problem").unwrap());
        assert_eq!(e.buf().build.as_ref().map(|b| b.root.clone()), Some(std::fs::canonicalize(&t).unwrap()));
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn finds_and_switches_meson_directories() {
        let t = std::env::temp_dir().join(format!("prowl-dirs-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        let t = std::fs::canonicalize(&t).unwrap();
        let root = t.join("p");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("meson.build"), "").unwrap();
        assert_eq!(pick_dir(&root, None), root.join("build"), "nothing configured");
        let configure = |name: &str, source: &Path, age: u64| {
            let info = root.join(name).join("meson-info");
            std::fs::create_dir_all(&info).unwrap();
            std::fs::write(info.join("meson-info.json"), serde_json::json!({ "directories": { "source": source } }).to_string()).unwrap();
            std::fs::write(info.join("intro-compilers.json"), r#"{"host":{"cpp":{"id":"clang","version":"22.1.8"}}}"#).unwrap();
            std::fs::write(info.join("intro-buildoptions.json"), r#"[{"name":"buildtype","value":"release"}]"#).unwrap();
            let f = std::fs::File::create(root.join(name).join("build.ninja")).unwrap();
            f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age)).unwrap();
        };
        configure("old", &root, 30);
        configure("mid", &root, 20);
        configure("new", &root, 10);
        configure("copied", &t, 0); // another project's
        assert_eq!(meson_dirs(&root), ["new", "mid", "old"].map(|d| root.join(d)));
        assert_eq!(pick_dir(&root, None), root.join("new"), "the last configured");
        std::fs::write(root.join(".clangd"), "CompileFlags:\n  CompilationDatabase: \"./mid/\" # clang\n").unwrap();
        assert_eq!(pick_dir(&root, None), root.join("mid"), "the one clangd uses");
        assert_eq!(pick_dir(&root, Some(root.join("gone"))), root.join("mid"));
        assert_eq!(dir_row(&root.join("old")), "old   clang 22, release");

        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let open = || {
            let mut e = Editor::new(vec![Buffer::open(&root.join("src/a.c")).unwrap()], Box::new(NoClip));
            e.recent_file = Some(t.join("state/recent"));
            e.open_build();
            e
        };
        std::fs::write(root.join("src/a.c"), "").unwrap();
        let mut e = open();
        e.list_build_dirs();
        let mut p = e.palette.take().unwrap();
        assert_eq!((p.selected, p.roots.len()), (1, 3), "the shown one is selected");
        assert_eq!(p.item(3), "New configuration…");
        p.selected = 2;
        e.pick_build_dir(&p);
        assert_eq!(e.build().unwrap().dir, root.join("old"));
        assert_eq!(open().build().unwrap().dir, root.join("old"), "remembered");

        // A new one: refused names ask again.
        for (name, why) in [("a/b", "not a path"), ("old", "already"), ("src", "not Meson's"), ("..", "not a path")] {
            e.palette = None;
            e.name_build_dir(name);
            assert!(e.message.contains(why) && e.palette.as_ref().is_some_and(|p| p.kind == Kind::BuildName && p.input == name), "{name}: {}", e.message);
        }
        assert_eq!(e.build().unwrap().dir, root.join("old"));
        e.palette = None;
        e.name_build_dir(" ");
        let b = e.build().unwrap();
        assert!(b.dir == root.join("build") && b.command.starts_with("meson setup"), "{}", b.command);
        while b.running() {
            b.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // A click on a file in the output.
        std::fs::write(root.join("src/a.c"), "one\ntwo\n").unwrap();
        e.build().unwrap().files = file_links(0, "src/a.c:2:2: x", [&root, &root]);
        let bi = e.view().buf;
        e.build_click(bi, FILE);
        assert_eq!((e.buf().path.clone(), e.view().sel.head), (Some(root.join("src/a.c")), 5));

        // Nothing configured: `c` asks for the name.
        for d in ["old", "mid", "new", "build"] {
            let _ = std::fs::remove_dir_all(root.join(d));
        }
        let mut e = open();
        e.configure();
        assert!(e.palette.as_ref().is_some_and(|p| p.kind == Kind::BuildName) && !e.build().unwrap().running());
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn finds_files_named_in_the_output() {
        let t = std::env::temp_dir().join(format!("prowl-files-{}", std::process::id()));
        std::fs::create_dir_all(t.join("build/logs")).unwrap();
        let t = std::fs::canonicalize(&t).unwrap();
        let dir = t.join("build");
        for (name, text) in [("build/logs/testlog.txt", "log"), ("meson.build", "x"), ("test.cpp", "x"), ("build/a.o", "\x7fELF\0")] {
            std::fs::write(t.join(name), text).unwrap();
        }
        let find = |text: &str| file_links(0, text, [&dir, &t]).into_iter().map(|f| (f.chars, f.path, f.pos)).collect::<Vec<_>>();
        let log = dir.join("logs/testlog.txt");
        let line = format!("żółw: Full log written to {}", log.display());
        assert_eq!(find(&line), [(26..line.chars().count(), log, None)], "counted in characters");
        assert_eq!(find("../test.cpp:42: Failure"), [(0..14, t.join("test.cpp"), Some((41, 0)))], "gtest's, from the build directory");
        assert_eq!(find("at ('../test.cpp:4:2')."), [(5..20, t.join("test.cpp"), Some((3, 1)))]);
        assert_eq!(find("meson.build:61: WARNING: x"), [(0..14, t.join("meson.build"), Some((60, 0)))], "from the root");
        assert_eq!(find("[1/2] Compiling a.o logs/ gone.txt 0.01s . ::"), [], "binary, a folder, not there, no file");
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn a_first_configure_gets_the_environment() {
        let root = std::env::temp_dir().join(format!("prowl-env-{}", std::process::id()));
        let b = Build::new(root.clone(), System::Meson, root.join("build"));
        let d = quote(&root.join("build"));
        assert_eq!(b.command_for(Step::Configure, "CXX=clang++"), Ok(format!("CXX=clang++ meson setup {d}")));
        assert_eq!(b.command_for(Step::Configure, ""), Ok(format!("meson setup {d}")));
        assert!(b.command_for(Step::Build, "CXX=clang++").is_err(), "not configured");
    }
}
