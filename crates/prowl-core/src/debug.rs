//! The debugger (spec 4, decision 0008): a Debug Adapter Protocol client, like dape. The adapter
//! is a program from the system (`lldb-dap`, or GDB's own `gdb -i dap`) talking DAP over stdio,
//! framed like LSP, so it reuses lsp.rs's reader and writer threads. Breakpoints live here and are
//! drawn in code buffers' gutters; a session adds a side pane (state, call stack, variables,
//! watches, breakpoints) and a console pane (program output, evaluations) around the code.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
};

use serde_json::{Value, json};

use crate::{
    anim::Smooth,
    buffer::Buffer,
    editor::Editor,
    lsp::{In, Out},
    palette::{Kind, Palette},
};

/// The adapters: name and command line. Both take the same launch arguments.
pub const ADAPTERS: [(&str, &[&str]); 2] = [("lldb-dap", &["lldb-dap"]), ("gdb", &["gdb", "-i", "dap"])];

/// The side pane's panels, in the order Tab moves through them.
pub const STACK: usize = 0;
pub const VARS: usize = 1;
pub const WATCH: usize = 2;
pub const BREAKPOINTS: usize = 3;

/// The side pane's buttons, by the command a click runs (link `BUTTON + k`), and their labels.
pub const BUTTONS: [(&str, &str); 6] = [("debug.continue", "Continue"), ("debug.next", "Over"), ("debug.step_in", "Into"), ("debug.step_out", "Out"), ("debug.restart", "Restart"), ("debug.stop", "Stop")];
pub const BUTTON: usize = 1 << 32;

#[derive(Clone, Debug, PartialEq)]
pub struct Breakpoint {
    /// From 0.
    pub line: usize,
    pub condition: Option<String>,
    /// The adapter placed it (false until a session says so), and its id there.
    pub verified: bool,
    pub id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub id: i64,
    pub name: String,
    pub path: Option<PathBuf>,
    /// From 0.
    pub line: usize,
}

/// A row of the variables tree: a scope (depth 0) or a variable. `reference` > 0 has children,
/// shown after it one deeper while `open`.
#[derive(Clone, Debug, PartialEq)]
pub struct Var {
    pub name: String,
    pub value: String,
    pub ty: String,
    pub reference: i64,
    pub depth: usize,
    pub open: bool,
}

/// What a console line is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Line {
    /// The program's output.
    Program,
    Error,
    /// The adapter's or Prowl's own notes.
    Info,
    /// An expression typed (`e`), and what it gave.
    Input,
    Result,
}

enum Pending {
    Initialize,
    Breakpoints(PathBuf),
    Stack,
    Scopes,
    Vars(i64),
    Watch(usize),
    Eval,
    Ignore,
}

pub struct Session {
    pub adapter: &'static str,
    tx: mpsc::Sender<Out>,
    rx: mpsc::Receiver<In>,
    child: Child,
    seq: i64,
    pending: HashMap<i64, Pending>,
    /// The launch request's arguments, sent once the adapter is initialized.
    launch: Value,
    pub thread: Option<i64>,
    /// `starting`, `running`, `paused · breakpoint`, `stopping`.
    pub state: String,
    pub stopped: bool,
    pub frames: Vec<Frame>,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Session {
    fn send(&mut self, command: &str, arguments: Value, kind: Pending) {
        self.seq += 1;
        self.pending.insert(self.seq, kind);
        let _ = self.tx.send(Out::Msg(json!({ "seq": self.seq, "type": "request", "command": command, "arguments": arguments })));
    }
}

/// A debug pane's own state: the console's scroll (as the build output's), and the fade in.
#[derive(Default)]
pub struct Pane {
    pub console: bool,
    pub fade: Smooth,
    pub scroll: Smooth,
    /// Content and pane height, a line's height (set by the UI); `follow` keeps the newest line in view.
    pub height: f32,
    pub page: f32,
    pub line: f32,
    pub follow: bool,
}

/// The most lines the console keeps.
const CONSOLE_LINES: usize = 10_000;

#[derive(Default)]
pub struct Debug {
    /// By the path as its buffer has it; edits move them with the text (`Editor::move_marks`).
    pub breakpoints: BTreeMap<PathBuf, Vec<Breakpoint>>,
    /// Expressions, and what they gave at the last stop.
    pub watches: Vec<(String, String)>,
    pub session: Option<Session>,
    /// The frame shown, and its scopes and variables.
    pub frame: usize,
    pub vars: Vec<Var>,
    pub console: Vec<(Line, String)>,
    /// Where the shown frame is (its buffer's path, line): the code buffer marks the line.
    pub at: Option<(PathBuf, usize)>,
    /// The panel with the focus, and each one's selected row.
    pub panel: usize,
    pub sel: [usize; 4],
    /// The adapter F5 starts (index in ADAPTERS): option `debug.adapter`, lldb by default.
    pub adapter: usize,
    /// The last start: adapter and the program line typed.
    last: Option<(usize, String)>,
    /// Where the program runs and its typed path is relative to: guessed from the code's file.
    dir: PathBuf,
    /// Start again when the session ends.
    restart: bool,
}

impl Debug {
    /// The breakpoints panel's rows.
    pub fn breakpoint_rows(&self) -> impl Iterator<Item = (&PathBuf, &Breakpoint)> {
        self.breakpoints.iter().flat_map(|(p, bs)| bs.iter().map(move |b| (p, b)))
    }

    pub fn len(&self, panel: usize) -> usize {
        match panel {
            STACK => self.session.as_ref().map_or(0, |s| s.frames.len()),
            VARS => self.vars.len(),
            WATCH => self.watches.len(),
            _ => self.breakpoint_rows().count(),
        }
    }

    fn select(&mut self, by: isize) {
        let n = self.len(self.panel);
        let s = &mut self.sel[self.panel];
        *s = (*s as isize + by).clamp(0, n.saturating_sub(1) as isize) as usize;
    }

    /// init.lua's `prowl.option.set("debug.adapter", "lldb" | "gdb")`.
    pub fn set_adapter(&mut self, value: &str) -> Result<(), String> {
        self.adapter = match value {
            "lldb" | "lldb-dap" => 0,
            "gdb" => 1,
            _ => return Err(format!("option debug.adapter: expected \"lldb\" or \"gdb\", got {value:?}")),
        };
        Ok(())
    }

    fn console_add(&mut self, kind: Line, text: &str) {
        self.console.extend(text.trim_end_matches('\n').split('\n').map(|l| (kind, l.trim_end_matches('\r').to_string())));
        // A chatty program would grow it without end: the oldest lines go.
        if let Some(over) = self.console.len().checked_sub(CONSOLE_LINES).filter(|&n| n > 0) {
            self.console.drain(..over);
        }
    }
}

/// `program args…` as typed: the program (relative to `dir`) and its arguments.
fn parse_program(line: &str, dir: &Path) -> Option<(PathBuf, Vec<String>)> {
    let mut words = line.split_whitespace();
    let program = dir.join(crate::palette::expand(words.next()?));
    Some((program, words.map(String::from).collect()))
}

fn str_of(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

impl Editor {
    /// The view to show code in: this one unless it is a debug pane, else the first that is not.
    fn code_view(&self) -> usize {
        let code = |v: usize| self.buffers[self.views[v].buf].debug.is_none();
        if code(self.focus) { self.focus } else { (0..self.views.len()).find(|&v| code(v)).unwrap_or(self.focus) }
    }

    fn debug_pane(&self, console: bool) -> Option<usize> {
        self.buffers.iter().position(|b| b.debug.as_ref().is_some_and(|p| p.console == console))
    }

    /// Shows the side pane left of the code and the console under it (creating their buffers).
    fn debug_show(&mut self) {
        let mut code = self.code_view();
        for console in [false, true] {
            let b = self.debug_pane(console).unwrap_or_else(|| {
                let mut b = Buffer::new("", None);
                b.debug = Some(Box::new(Pane { console, follow: true, ..Pane::default() }));
                self.buffers.push(b);
                self.buffers.len() - 1
            });
            if self.views.iter().any(|v| v.buf == b) {
                continue;
            }
            let new = self.views.len();
            self.focus = code;
            self.views.push(self.views[code].clone());
            self.layout.split(code, new, !console);
            // The side pane takes the old view (left), the console the new one (below).
            let pane = if console { new } else { code };
            self.layout.ratio_above(new, if console { 0.72 } else { 0.26 });
            self.focus = pane;
            self.show_buffer(b);
            self.views[pane].tabs = vec![b];
            if !console {
                code = new;
            }
        }
        self.focus = code;
        self.message.clear();
    }

    /// `debug.panes`: hides the debug panes, or shows them.
    fn debug_toggle_panes(&mut self) {
        let shown: Vec<usize> = (0..self.buffers.len()).filter(|&b| self.buffers[b].debug.is_some() && self.views.iter().any(|v| v.buf == b)).collect();
        if shown.is_empty() {
            return self.debug_show();
        }
        for b in shown {
            self.close_panes(b);
        }
    }

    /// Asks for the program to debug with adapter `a`, offering the last one (else a guess).
    fn debug_ask(&mut self, a: usize) {
        if self.debug.session.is_some() {
            return self.message = "a debug session is running (S-F5 stops it)".into();
        }
        if let Some(l) = &self.debug.last {
            let line = l.1.clone();
            return self.palette = Some(Palette::new(Kind::Debug(["debug (lldb-dap): program args", "debug (gdb): program args"][a]), Vec::new(), line));
        }
        let cwd = std::env::current_dir().unwrap_or_default();
        let start = self.buffers[self.views[self.code_view()].buf].path.as_deref().and_then(Path::parent).map_or(cwd.clone(), |p| cwd.join(p));
        // The nearest folder, going up from the file, with `build/<its name>` or `target/debug/<its name>`.
        let found = start.ancestors().find_map(|d| {
            let name = d.file_name()?.to_string_lossy();
            ["target/debug/", "build/"].iter().map(|p| format!("{p}{name}")).find(|p| d.join(p).is_file()).map(|p| (d.to_path_buf(), p))
        });
        let (dir, guess) = found.unwrap_or((start, String::new()));
        self.debug.dir = dir;
        let prompt = ["debug (lldb-dap): program args", "debug (gdb): program args"][a];
        self.palette = Some(Palette::new(Kind::Debug(prompt), Vec::new(), guess));
    }

    /// The debug prompts' Enter.
    pub(crate) fn debug_prompt(&mut self, prompt: &'static str, input: &str) {
        let input = input.trim();
        if input.is_empty() {
            return;
        }
        match prompt {
            "evaluate" => self.debug_eval(input),
            "watch" => {
                self.debug.watches.push((input.to_string(), String::new()));
                self.debug_watches();
            }
            "breakpoint condition" => self.debug_condition(Some(input.to_string())),
            _ => self.debug_start(if prompt.contains("gdb") { 1 } else { 0 }, input),
        }
    }

    fn debug_start(&mut self, a: usize, line: &str) {
        let dir = self.debug.dir.clone();
        let Some((program, args)) = parse_program(line, &dir) else { return };
        let (name, cmd) = ADAPTERS[a];
        let mut child = match Command::new(cmd[0]).args(&cmd[1..]).current_dir(&dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
            Ok(c) => c,
            Err(e) => return self.message = format!("{name}: {e}"),
        };
        self.debug.last = Some((a, line.to_string()));
        let (tx, out_rx) = mpsc::channel();
        let (in_tx, rx) = mpsc::channel();
        let (stdin, stdout) = (child.stdin.take().expect("piped"), child.stdout.take().expect("piped"));
        std::thread::spawn(move || crate::lsp::writer(stdin, out_rx));
        let wake = self.lsp.wake.clone();
        std::thread::spawn(move || crate::lsp::reader(stdout, in_tx, wake));
        let launch = json!({ "program": program, "args": args, "cwd": dir });
        let mut s = Session { adapter: name, tx, rx, child, seq: 0, pending: HashMap::new(), launch, thread: None, state: "starting".into(), stopped: false, frames: Vec::new() };
        s.send(
            "initialize",
            json!({ "clientID": "prowl", "clientName": "Prowl", "adapterID": name, "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path", "supportsVariableType": true }),
            Pending::Initialize,
        );
        self.debug.session = Some(s);
        self.debug.console.clear();
        self.debug.console_add(Line::Info, &format!("{name}: {line}  (in {})", dir.display()));
        self.debug_show();
    }

    /// Sends a request about the stopped program; says so when there is none.
    fn debug_request(&mut self, command: &str, arguments: Value, kind: Pending) -> bool {
        match &mut self.debug.session {
            Some(s) if s.stopped => {
                s.send(command, arguments, kind);
                true
            }
            Some(_) => {
                self.message = "the program is running (F6 pauses it)".into();
                false
            }
            None => {
                self.message = "no debug session (F5 starts one)".into();
                false
            }
        }
    }

    /// Continue or a step: the program runs, so what was shown of its state goes.
    fn debug_resume(&mut self, command: &str) {
        if command == "continue" && self.debug.session.is_none() {
            return self.debug_ask(self.debug.adapter);
        }
        let thread = self.debug.session.as_ref().and_then(|s| s.thread).unwrap_or(0);
        if self.debug_request(command, json!({ "threadId": thread }), Pending::Ignore) {
            self.debug_running();
        }
    }

    fn debug_running(&mut self) {
        if let Some(s) = &mut self.debug.session {
            s.stopped = false;
            s.state = "running".into();
            s.frames.clear();
        }
        self.debug.vars.clear();
        self.debug.at = None;
    }

    fn debug_pause(&mut self) {
        match &mut self.debug.session {
            Some(s) if !s.stopped => {
                let thread = s.thread.unwrap_or(0);
                s.send("pause", json!({ "threadId": thread }), Pending::Ignore);
            }
            _ => self.message = "not running".into(),
        }
    }

    /// Ends the session: the adapter is asked to (ending the program); asked again, it is killed.
    fn debug_stop(&mut self) {
        let Some(s) = &mut self.debug.session else { return self.message = "no debug session".into() };
        if s.state == "stopping" {
            return self.debug_ended();
        }
        s.state = "stopping".into();
        s.send("disconnect", json!({ "terminateDebuggee": true }), Pending::Ignore);
    }

    fn debug_restart(&mut self) {
        if self.debug.session.is_none() {
            return match self.debug.last.clone() {
                Some((a, line)) => self.debug_start(a, &line),
                None => self.debug_ask(self.debug.adapter),
            };
        }
        self.debug.restart = true;
        self.debug_stop();
    }

    fn debug_ended(&mut self) {
        self.debug.session = None;
        self.debug.vars.clear();
        self.debug.at = None;
        self.debug.breakpoints.values_mut().flatten().for_each(|b| (b.verified, b.id) = (false, None));
        self.debug.console_add(Line::Info, "session ended");
        if std::mem::take(&mut self.debug.restart)
            && let Some((a, line)) = self.debug.last.clone()
        {
            self.debug_start(a, &line);
        }
    }

    /// The breakpoint on the cursor's line of this file: added, or (`toggle`) removed if there is one.
    fn debug_toggle_breakpoint(&mut self) {
        let Some(path) = self.buf().path.clone().filter(|_| !self.buf().special()) else { return self.message = "not a file".into() };
        let line = self.buf().rope.char_to_line(self.view().sel.head);
        let bs = self.debug.breakpoints.entry(path.clone()).or_default();
        match bs.iter().position(|b| b.line == line) {
            Some(i) => {
                bs.remove(i);
            }
            None => {
                bs.push(Breakpoint { line, condition: None, verified: false, id: None });
                bs.sort_by_key(|b| b.line);
            }
        }
        if bs.is_empty() {
            self.debug.breakpoints.remove(&path);
        }
        self.send_breakpoints(&path);
    }

    /// Sets the condition of the cursor line's breakpoint (adding it); None asks for it.
    fn debug_condition(&mut self, condition: Option<String>) {
        let Some(path) = self.buf().path.clone().filter(|_| !self.buf().special()) else { return self.message = "not a file".into() };
        let Some(condition) = condition else {
            return self.palette = Some(Palette::new(Kind::Debug("breakpoint condition"), Vec::new(), String::new()));
        };
        let line = self.buf().rope.char_to_line(self.view().sel.head);
        let bs = self.debug.breakpoints.entry(path.clone()).or_default();
        match bs.iter_mut().find(|b| b.line == line) {
            Some(b) => b.condition = Some(condition),
            None => {
                bs.push(Breakpoint { line, condition: Some(condition), verified: false, id: None });
                bs.sort_by_key(|b| b.line);
            }
        }
        self.send_breakpoints(&path);
    }

    /// Tells the adapter this file's breakpoints (all of them: DAP sets a file's at once).
    pub(crate) fn send_breakpoints(&mut self, path: &Path) {
        let Some(s) = &mut self.debug.session else { return };
        let bs = self.debug.breakpoints.get(path).map_or(&[][..], Vec::as_slice);
        let list: Vec<Value> = bs.iter().map(|b| json!({ "line": b.line + 1, "condition": b.condition })).collect();
        let source = json!({ "path": crate::lsp::abs(path), "name": path.file_name().map(|n| n.to_string_lossy()) });
        s.send("setBreakpoints", json!({ "source": source, "breakpoints": list }), Pending::Breakpoints(path.to_path_buf()));
    }

    fn debug_eval(&mut self, expr: &str) {
        self.debug.console_add(Line::Input, expr);
        if let Some(p) = self.debug_pane(true).and_then(|b| self.buffers[b].debug.as_deref_mut()) {
            p.follow = true;
        }
        let frame = self.debug.session.as_ref().and_then(|s| s.frames.get(self.debug.frame)).map(|f| f.id);
        if !self.debug_request("evaluate", json!({ "expression": expr, "frameId": frame, "context": "repl" }), Pending::Eval) {
            let msg = std::mem::take(&mut self.message);
            self.debug.console_add(Line::Error, &msg);
        }
    }

    /// Evaluates the watches in the shown frame.
    fn debug_watches(&mut self) {
        let Some(s) = self.debug.session.as_mut().filter(|s| s.stopped) else { return };
        let frame = s.frames.get(self.debug.frame).map(|f| f.id);
        for (i, (expr, _)) in self.debug.watches.iter().enumerate() {
            s.send("evaluate", json!({ "expression": expr, "frameId": frame, "context": "watch" }), Pending::Watch(i));
        }
    }

    /// Shows frame `i`: its source line in the code pane, its variables, the watches in it.
    fn debug_frame(&mut self, i: usize) {
        let Some(s) = &mut self.debug.session else { return };
        let Some(f) = s.frames.get(i).cloned() else { return };
        self.debug.frame = i;
        self.debug.sel[STACK] = i;
        self.debug.vars.clear();
        s.send("scopes", json!({ "frameId": f.id }), Pending::Scopes);
        self.debug_watches();
        match f.path.filter(|p| p.is_file()) {
            Some(p) => self.debug_go(&p, f.line),
            None => self.debug.at = None,
        }
    }

    /// Shows line `line` of `path` in the code pane (the focus stays in a debug pane).
    fn debug_go(&mut self, path: &Path, line: usize) {
        let from = self.focus;
        self.focus = self.code_view();
        self.jump_to(path, line, 0);
        self.center();
        let msg = std::mem::take(&mut self.message);
        self.debug.at = self.buf().path.clone().map(|p| (p, line));
        if self.buffers[self.views[from].buf].debug.is_some() {
            self.focus = from;
        }
        self.message = msg;
    }

    /// Enter in the side pane: the frame shown, a variable opened or closed, a breakpoint's line.
    fn debug_enter(&mut self) {
        let d = &mut self.debug;
        let i = d.sel[d.panel];
        match d.panel {
            STACK => self.debug_frame(i),
            VARS => {
                let Some(v) = d.vars.get_mut(i).filter(|v| v.reference > 0) else { return };
                v.open = !v.open;
                let (open, depth, reference) = (v.open, v.depth, v.reference);
                if open {
                    self.debug_request("variables", json!({ "variablesReference": reference }), Pending::Vars(reference));
                } else {
                    let end = d.vars[i + 1..].iter().position(|v| v.depth <= depth).map_or(d.vars.len(), |n| i + 1 + n);
                    d.vars.drain(i + 1..end);
                }
            }
            WATCH => {}
            _ => {
                let Some((p, b)) = d.breakpoint_rows().nth(i).map(|(p, b)| (p.clone(), b.line)) else { return };
                self.debug_go(&p, b);
            }
        }
    }

    /// `x` in the side pane: removes the selected watch or breakpoint.
    fn debug_delete(&mut self) {
        let d = &mut self.debug;
        let i = d.sel[d.panel];
        match d.panel {
            WATCH if i < d.watches.len() => {
                d.watches.remove(i);
            }
            BREAKPOINTS => {
                let Some(p) = d.breakpoint_rows().nth(i).map(|(p, _)| p.clone()) else { return };
                let before = d.breakpoint_rows().take_while(|(q, _)| **q != p).count();
                let bs = d.breakpoints.get_mut(&p).expect("listed");
                bs.remove(i - before);
                if bs.is_empty() {
                    d.breakpoints.remove(&p);
                }
                self.send_breakpoints(&p);
            }
            _ => return,
        }
        self.debug.select(0);
    }

    /// A click in debug pane `buf`: a toolbar button, or row `link` (the panel in the bits above 20).
    pub fn debug_click(&mut self, _buf: usize, link: usize) {
        if let Some(&(name, _)) = link.checked_sub(BUTTON).and_then(|k| BUTTONS.get(k)) {
            let cmd = self.registry.get(name).expect("builtin");
            return self.run(cmd);
        }
        self.debug.panel = (link >> 20).min(BREAKPOINTS);
        self.debug.sel[self.debug.panel] = link & 0xfffff;
        self.debug_enter();
    }

    /// The wheel over row `link` of the side pane: that panel gets the focus, its selection moves a row.
    pub fn debug_wheel(&mut self, link: usize, down: bool) {
        if link < BUTTON {
            self.debug.panel = (link >> 20).min(BREAKPOINTS);
            self.debug.select(if down { 1 } else { -1 });
        }
    }

    /// Handles what the adapter sent; true when anything shown may have changed. Run when its thread wakes the UI.
    pub fn debug_poll(&mut self) -> bool {
        let mut changed = false;
        while let Some(msg) = self.debug.session.as_ref().and_then(|s| s.rx.try_recv().ok()) {
            changed = true;
            match msg {
                In::Exit => self.debug_ended(),
                In::Msg(v) => match v.get("type").and_then(Value::as_str) {
                    Some("response") => self.debug_response(v),
                    Some("event") => self.debug_event(v),
                    Some("request") => {
                        // runInTerminal and the like: not offered, so refused.
                        let Some(s) = &mut self.debug.session else { continue };
                        s.seq += 1;
                        let _ = s.tx.send(Out::Msg(json!({ "seq": s.seq, "type": "response", "request_seq": v["seq"], "command": v["command"], "success": false })));
                    }
                    _ => {}
                },
            }
        }
        changed
    }

    fn debug_event(&mut self, v: Value) {
        let body = &v["body"];
        match v["event"].as_str().unwrap_or_default() {
            "initialized" => {
                let paths: Vec<PathBuf> = self.debug.breakpoints.keys().cloned().collect();
                for p in paths {
                    self.send_breakpoints(&p);
                }
                let Some(s) = &mut self.debug.session else { return };
                s.send("setExceptionBreakpoints", json!({ "filters": [] }), Pending::Ignore);
                s.send("configurationDone", json!({}), Pending::Ignore);
            }
            "stopped" => {
                let Some(s) = &mut self.debug.session else { return };
                s.stopped = true;
                s.thread = body["threadId"].as_i64().or(s.thread);
                s.state = format!("paused · {}", str_of(body, "reason"));
                let thread = s.thread.unwrap_or(0);
                s.send("stackTrace", json!({ "threadId": thread, "startFrame": 0, "levels": 64 }), Pending::Stack);
            }
            // GDB places breakpoints once the program is loaded, and says so here.
            "breakpoint" => {
                let id = body["breakpoint"]["id"].as_i64();
                if let Some(b) = self.debug.breakpoints.values_mut().flatten().find(|b| id.is_some() && b.id == id) {
                    b.verified = body["breakpoint"]["verified"].as_bool().unwrap_or(false);
                }
            }
            "continued" => self.debug_running(),
            "output" => {
                let kind = match body["category"].as_str() {
                    Some("telemetry") => return,
                    Some("stderr") => Line::Error,
                    Some("console" | "important") => Line::Info,
                    _ => Line::Program,
                };
                self.debug.console_add(kind, &str_of(body, "output"));
            }
            "exited" => self.debug.console_add(Line::Info, &format!("exited with code {}", body["exitCode"])),
            "terminated" => self.debug_ended(),
            _ => {}
        }
    }

    fn debug_response(&mut self, v: Value) {
        let Some(s) = &mut self.debug.session else { return };
        let Some(kind) = v["request_seq"].as_i64().and_then(|id| s.pending.remove(&id)) else { return };
        // A reply about a stop the program has since left (a step sent before it came) is stale; asking
        // on about a running program shows error rows and can throw lldb's step a line too far.
        if !s.stopped && matches!(kind, Pending::Stack | Pending::Scopes | Pending::Vars(_)) {
            return;
        }
        let ok = v["success"].as_bool().unwrap_or(false);
        let error = || v.get("message").and_then(Value::as_str).or(v["body"]["error"]["format"].as_str()).unwrap_or("failed").to_string();
        let body = &v["body"];
        match kind {
            Pending::Initialize if ok => {
                let launch = s.launch.take();
                s.send("launch", launch, Pending::Ignore);
            }
            Pending::Breakpoints(path) if ok => {
                let got = body["breakpoints"].as_array().cloned().unwrap_or_default();
                for (b, r) in self.debug.breakpoints.get_mut(&path).into_iter().flatten().zip(got) {
                    b.verified = r["verified"].as_bool().unwrap_or(false);
                    b.id = r["id"].as_i64();
                }
            }
            Pending::Stack if ok => {
                s.frames = body["stackFrames"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|f| Frame {
                        id: f["id"].as_i64().unwrap_or(0),
                        name: str_of(f, "name"),
                        path: f["source"]["path"].as_str().map(PathBuf::from),
                        line: (f["line"].as_u64().unwrap_or(1) as usize).saturating_sub(1),
                    })
                    .collect();
                // The innermost frame with source (a pause often lands in a library).
                let i = s.frames.iter().position(|f| f.path.as_deref().is_some_and(Path::is_file)).unwrap_or(0);
                self.debug_frame(i);
            }
            Pending::Scopes if ok => {
                let scopes = body["scopes"].as_array().cloned().unwrap_or_default();
                self.debug.vars = scopes.iter().map(|sc| Var { name: str_of(sc, "name"), value: String::new(), ty: String::new(), reference: sc["variablesReference"].as_i64().unwrap_or(0), depth: 0, open: false }).collect();
                // The first scope (locals) opens; registers and globals wait for Enter.
                if let Some(v) = self.debug.vars.first_mut().filter(|v| v.reference > 0) {
                    v.open = true;
                    let r = v.reference;
                    s.send("variables", json!({ "variablesReference": r }), Pending::Vars(r));
                }
                self.debug.sel[VARS] = 0;
            }
            Pending::Vars(r) if ok => {
                let d = &mut self.debug;
                let Some(i) = d.vars.iter().position(|v| v.reference == r && v.open) else { return };
                let depth = d.vars[i].depth + 1;
                let kids = body["variables"].as_array().into_iter().flatten().map(|v| Var { name: str_of(v, "name"), value: str_of(v, "value"), ty: str_of(v, "type"), reference: v["variablesReference"].as_i64().unwrap_or(0), depth, open: false });
                d.vars.splice(i + 1..i + 1, kids.collect::<Vec<_>>());
            }
            Pending::Watch(i) => {
                let value = if ok { str_of(body, "result") } else { error() };
                if let Some(w) = self.debug.watches.get_mut(i) {
                    w.1 = value;
                }
            }
            Pending::Eval => {
                if ok {
                    self.debug.console_add(Line::Result, &str_of(body, "result"));
                } else {
                    self.debug.console_add(Line::Error, &error());
                }
            }
            Pending::Ignore if !ok => {
                let msg = format!("{}: {}", s.adapter, error());
                self.debug.console_add(Line::Error, &msg);
                self.message = msg;
            }
            _ if !ok => self.message = format!("{}: {}", s.adapter, error()),
            _ => {}
        }
    }

    fn debug_console(&mut self) -> Option<&mut Pane> {
        let b = self.view().buf;
        self.buffers[b].debug.as_deref_mut().filter(|p| p.console)
    }
}

pub(crate) fn commands(m: &mut HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("debug.start", |e| e.debug_ask(e.debug.adapter)),
        ("debug.start_gdb", |e| e.debug_ask(1)),
        ("debug.continue", |e| e.debug_resume("continue")),
        ("debug.next", |e| e.debug_resume("next")),
        ("debug.step_in", |e| e.debug_resume("stepIn")),
        ("debug.step_out", |e| e.debug_resume("stepOut")),
        ("debug.pause", Editor::debug_pause),
        ("debug.stop", Editor::debug_stop),
        ("debug.restart", Editor::debug_restart),
        ("debug.toggle_breakpoint", Editor::debug_toggle_breakpoint),
        ("debug.condition", |e| e.debug_condition(None)),
        ("debug.clear_breakpoints", |e| {
            let paths: Vec<PathBuf> = std::mem::take(&mut e.debug.breakpoints).into_keys().collect();
            for p in paths {
                e.send_breakpoints(&p);
            }
        }),
        ("debug.evaluate", |e| e.palette = Some(Palette::new(Kind::Debug("evaluate"), Vec::new(), String::new()))),
        ("debug.watch", |e| e.palette = Some(Palette::new(Kind::Debug("watch"), Vec::new(), String::new()))),
        ("debug.panes", Editor::debug_toggle_panes),
        ("debug.down", |e| e.debug.select(1)),
        ("debug.up", |e| e.debug.select(-1)),
        ("debug.panel_next", |e| e.debug.panel = (e.debug.panel + 1) % 4),
        ("debug.panel_previous", |e| e.debug.panel = (e.debug.panel + 3) % 4),
        ("debug.open", Editor::debug_enter),
        ("debug.delete", Editor::debug_delete),
        ("debug.scroll_down", |e| e.debug_console().into_iter().for_each(|p| p.scroll_by(3.0 * p.line))),
        ("debug.scroll_up", |e| e.debug_console().into_iter().for_each(|p| p.scroll_by(-3.0 * p.line))),
        ("debug.half_page_down", |e| e.debug_console().into_iter().for_each(|p| p.scroll_by(p.page / 2.0))),
        ("debug.half_page_up", |e| e.debug_console().into_iter().for_each(|p| p.scroll_by(-p.page / 2.0))),
        ("debug.bottom", |e| e.debug_console().into_iter().for_each(|p| p.follow = true)),
    ];
    m.extend(cmds.iter().copied());
}

impl Pane {
    /// Scrolls the console by `dy` points; scrolling to the end follows new lines again.
    pub fn scroll_by(&mut self, dy: f32) {
        let max = (self.height - self.page).max(0.0);
        self.scroll.target = (self.scroll.target + dy).clamp(0.0, max);
        self.follow = self.scroll.target >= max;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_line_splits_into_program_and_args() {
        let (p, a) = parse_program("target/debug/x --flag 3", Path::new("/w")).unwrap();
        assert_eq!(p, Path::new("/w/target/debug/x"));
        assert_eq!(a, ["--flag", "3"]);
        assert_eq!(parse_program("/abs/x", Path::new("/w")).unwrap().0, Path::new("/abs/x"));
        assert!(parse_program("  ", Path::new("/w")).is_none());
    }

    /// Polls until `done` holds, at most 20 s.
    fn wait(e: &mut Editor, what: &str, done: impl Fn(&Editor) -> bool) {
        let t = std::time::Instant::now();
        while !done(e) {
            assert!(t.elapsed().as_secs() < 20, "timed out waiting for {what}; console: {:?}, message: {}", e.debug.console, e.message);
            e.debug_poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn console_keeps_the_newest_lines() {
        let mut d = Debug::default();
        for i in 0..CONSOLE_LINES + 5 {
            d.console_add(Line::Program, &format!("{i}\n"));
        }
        assert_eq!(d.console.len(), CONSOLE_LINES);
        assert_eq!(d.console[0].1, "5");
    }

    #[test]
    fn adapter_option() {
        let mut d = Debug::default();
        assert_eq!(d.adapter, 0, "lldb by default");
        d.set_adapter("gdb").unwrap();
        assert_eq!(ADAPTERS[d.adapter].0, "gdb");
        d.set_adapter("lldb").unwrap();
        assert_eq!(ADAPTERS[d.adapter].0, "lldb-dap");
        assert!(d.set_adapter("lldbb").unwrap_err().contains("debug.adapter"));
    }

    #[test]
    fn lldb_dap_session() {
        session(0);
    }

    #[test]
    fn gdb_session() {
        session(1);
    }

    /// A real session with adapter `a` (skipped when it or a C compiler is missing): a breakpoint
    /// stops the program, the frame and its variables show, a step and a continue run it out.
    fn session(a: usize) {
        let have = |c: &str| Command::new(c).arg("--version").output().is_ok_and(|o| o.status.success());
        if !have(ADAPTERS[a].1[0]) || !have("cc") {
            return eprintln!("{} or cc missing: skipped", ADAPTERS[a].0);
        }
        let dir = std::env::temp_dir().join(format!("prowl-dap-{}-{a}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("t.c");
        std::fs::write(&src, "#include <stdio.h>\nint add(int a, int b) {\n    int s = a + b;\n    return s;\n}\nint main(void) {\n    int x = add(2, 3);\n    printf(\"x=%d\\n\", x);\n    return 0;\n}\n").unwrap();
        assert!(Command::new("cc").args(["-g", "-O0", "-o"]).arg(dir.join("t")).arg(&src).status().unwrap().success());
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let mut e = Editor::new(vec![Buffer::open(&src).unwrap()], Box::new(NoClip));
        e.set_sel(crate::buffer::Sel::at(e.buf().rope.line_to_char(2)));
        e.debug_toggle_breakpoint();
        e.debug.dir = dir.clone();
        e.debug_start(a, "t");
        wait(&mut e, "the breakpoint", |e| e.debug.at.is_some());
        assert_eq!(e.debug.at, Some((src.clone(), 2)));
        assert!(e.debug.breakpoints[&src][0].verified);
        let s = e.debug.session.as_ref().unwrap();
        assert!(s.frames[0].name.contains("add"), "{:?}", s.frames);
        assert!(s.frames.iter().any(|f| f.name.contains("main")));
        wait(&mut e, "the locals", |e| e.debug.vars.iter().any(|v| v.name == "b"));
        let var = |e: &Editor, n: &str| e.debug.vars.iter().find(|v| v.name == n).map(|v| v.value.clone());
        assert_eq!(var(&e, "a").as_deref(), Some("2"));
        assert_eq!(var(&e, "b").as_deref(), Some("3"));
        // The code pane, not a debug pane, shows the source.
        assert_eq!(e.buf().path.as_deref(), Some(src.as_path()));
        assert!(e.buffers.iter().filter(|b| b.debug.is_some()).count() == 2 && e.views.len() == 3);
        // The console speaks the adapter's own language: `p` prints in both lldb and GDB.
        e.debug_eval("p a * 10");
        wait(&mut e, "the evaluation", |e| e.debug.console.iter().any(|l| l.0 == Line::Result && l.1.ends_with(" 20")));
        // Restart: a new session (its console starts empty) stops at the breakpoint again.
        e.debug_restart();
        wait(&mut e, "the restart", |e| e.debug.at.is_some() && !e.debug.console.iter().any(|l| l.0 == Line::Input));
        e.debug_resume("next");
        wait(&mut e, "the step", |e| e.debug.at.as_ref().is_some_and(|a| a.1 == 3));
        e.debug_resume("continue");
        wait(&mut e, "the end", |e| e.debug.session.is_none());
        assert!(e.debug.console.iter().any(|l| l.1.contains("exited with code 0")), "{:?}", e.debug.console);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F5's prompt guesses from the code's file, not from where Prowl started.
    #[test]
    fn program_guess() {
        let root = std::env::temp_dir().join(format!("prowl-guess-{}", std::process::id()));
        std::fs::create_dir_all(root.join("proj/build")).unwrap();
        std::fs::create_dir_all(root.join("proj/src")).unwrap();
        std::fs::write(root.join("proj/build/proj"), "").unwrap();
        std::fs::write(root.join("proj/src/x.c"), "").unwrap();
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let mut e = Editor::new(vec![Buffer::open(&root.join("proj/src/x.c")).unwrap()], Box::new(NoClip));
        e.debug_ask(0);
        assert_eq!(e.palette.as_ref().unwrap().input, "build/proj");
        assert_eq!(e.debug.dir, root.join("proj"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
