//! LSP client (spec 4, M4; decision 0006). Servers come from the system, one per (server, project
//! root). Each has a writer thread (serializes, writes stdin) and a reader thread (parses stdout,
//! wakes the UI), so no JSON work or pipe I/O happens on the key path. Documents sync in full after
//! the frame showing an edit (`Editor::sync_lsp`), from a rope clone.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use lsp_types as lt;
use ropey::Rope;
use serde_json::{Value, json};

use crate::{
    buffer::{Buffer, Group, Sel},
    editor::Editor,
    language::{Spec, clangd_options},
    motion::line_len,
    palette::{Kind as PaletteKind, Loc, Palette},
};

/// How long a save waits for the server's formatting before it saves unformatted.
const FORMAT_TIMEOUT: Duration = Duration::from_millis(1000);

/// A diagnostic as a char range in its buffer; edits shift it (`Buffer::splice`).
#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub start: usize,
    pub end: usize,
    /// 1 error, 2 warning, 3 information, 4 hint (LSP's numbers).
    pub severity: u8,
    pub message: String,
    /// As the server sent it: code action requests send it back.
    pub raw: Value,
}

/// A buffer's link to its server.
pub struct Doc {
    pub client: usize,
    /// The LSP language id.
    lang: String,
    /// Buffer version last sent; None until didOpen.
    sent: Option<u64>,
}

/// The completion menu: the server's items, a folder's files or a `prowl.*` argument's values, filtered by what is typed since `start`.
pub struct Completion {
    pub buf: usize,
    /// Char where the completed word starts.
    pub start: usize,
    pub items: Vec<Item>,
    /// Filters `items` by the typed word (its input), with the selection.
    pub menu: Palette,
    /// The server said the list is incomplete: ask again as the word grows.
    incomplete: bool,
    /// Prowl's own (files, values), not the server's items.
    local: bool,
}

pub struct Item {
    pub label: String,
    pub detail: String,
    insert: String,
    /// `insert` has placeholders (snippet.rs).
    snippet: bool,
    /// Where the server's edit starts, when it gave one; it ends at the cursor.
    edit_start: Option<usize>,
    /// Edits elsewhere (imports), applied with the item.
    additional: Vec<lt::TextEdit>,
}

/// Hover documentation, as lines.
#[derive(Clone)]
pub struct Hover {
    pub lines: Vec<(HoverLine, String)>,
    pub server: String,
    /// Opened by the mouse resting on text: shown at the pointer and kept while the pointer stays
    /// on `range` (buffer, chars) or on the card.
    pub mouse: bool,
    pub range: (usize, usize, usize),
    /// The char it was asked for, and the quick fix's label once the server has one there.
    at: usize,
    pub fix: Option<String>,
    fix_seq: u64,
    /// Tells one hover from the next (the UI restarts its fade and scroll).
    pub id: u64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum HoverLine {
    /// A diagnostic at the position, by severity (1 error .. 4 hint).
    Diagnostic(u8),
    Code,
    /// A markdown heading, without its `#`s.
    Heading,
    Text,
    Rule,
}

/// Inline markdown in a hover's text and heading lines.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Inline {
    Plain,
    /// `code`
    Code,
    /// **strong** or __strong__
    Strong,
}

/// Splits a line of markdown into plain, code and strong runs. Links keep their text, `\` escapes
/// their char. shortcut: single `*em*`/`_em_` stays as written (`*const T`, snake_case); handle
/// CommonMark's flanking rules if it shows up wrong.
pub fn inline(line: &str) -> Vec<(Inline, String)> {
    let mut out: Vec<(Inline, String)> = Vec::new();
    let push = |out: &mut Vec<(Inline, String)>, kind, s: &str| match out.last_mut() {
        Some((k, t)) if *k == kind => t.push_str(s),
        _ if s.is_empty() => {}
        _ => out.push((kind, s.to_string())),
    };
    let mut strong = false;
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let plain = if strong { Inline::Strong } else { Inline::Plain };
        let after = &rest[c.len_utf8()..];
        if c == '\\' && after.starts_with(|n: char| n.is_ascii_punctuation()) {
            push(&mut out, plain, &after[..1]);
            rest = &after[1..];
        } else if c == '`' && let Some(end) = after.find('`') {
            push(&mut out, Inline::Code, &after[..end]);
            rest = &after[end + 1..];
        } else if rest.starts_with("**") || rest.starts_with("__") {
            strong = !strong;
            rest = &rest[2..];
        } else if c == '[' && let Some(mid) = after.find("](") && let Some(end) = after[mid..].find(')') {
            push(&mut out, plain, &after[..mid]);
            rest = &after[mid + end + 1..];
        } else {
            push(&mut out, plain, &rest[..c.len_utf8()]);
            rest = after;
        }
    }
    out
}

pub(crate) enum Out {
    Msg(Value),
    Change { uri: String, version: u64, text: Rope },
}

/// From the reader thread: a message, or the server is gone.
pub(crate) enum In {
    Msg(Value),
    Exit,
}

enum Pending {
    Initialize,
    /// The word being completed starts at `start`.
    Completion { buf: usize, start: usize },
    /// Go to definition, implementation or type definition: what it was, for "no ..." messages.
    Jump(&'static str),
    References,
    /// What buffer `buf` defines.
    Symbols { buf: usize },
    /// Ctrl held over char `at` of buffer `buf`: is there a definition to click through to?
    Link { buf: usize, at: usize, seq: u64 },
    /// Hover at char `at` of buffer `buf`; `seq` drops answers that a newer hover replaced.
    Hover { buf: usize, at: usize, mouse: bool, seq: u64 },
    Rename,
    CodeActions,
    /// Is there a quick fix for what asked as `seq` (`fix_asked`)?
    Fix { seq: u64 },
    Format,
    /// The answer is not used (workspace/executeCommand).
    Ignore,
}

pub struct Client {
    server: Arc<Spec>,
    root: PathBuf,
    tx: mpsc::Sender<Out>,
    rx: mpsc::Receiver<In>,
    child: Child,
    next_id: u64,
    pending: HashMap<u64, Pending>,
    ready: bool,
    dead: bool,
    /// Positions count UTF-16 code units (the LSP default) instead of chars (utf-32).
    utf16: bool,
    caps: Value,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
pub struct Lsp {
    pub clients: Vec<Client>,
    /// Wakes the event loop when a server sent something; set by the app.
    pub wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Servers (command lines) that failed to start: not tried again until init.lua changes languages.
    failed: Vec<String>,
    pub completion: Option<Completion>,
    /// Typing asked for completion; sent after the edit is synced.
    want_completion: bool,
    pub hover: Option<Hover>,
    hover_seq: u64,
    /// With Ctrl held: the range (buffer, chars) under the pointer that has a definition, drawn as
    /// a link; the word last asked about, and the answer that counts.
    pub link: Option<(usize, usize, usize)>,
    link_asked: Option<(usize, usize, usize)>,
    link_seq: u64,
    /// The code actions the palette offers, by item index.
    actions: Vec<(usize, lt::CodeActionOrCommand)>,
    fix_seq: u64,
    /// Diagnostics of files that are not open, as picker rows (message, location), by path.
    pub files: HashMap<PathBuf, Vec<(String, Loc)>>,
}

impl Lsp {
    /// Closes the menu, and asks for none.
    pub(crate) fn close_completion(&mut self) {
        (self.completion, self.want_completion) = (None, false);
    }
}

/// `file://` URI of an absolute path, percent-encoding everything but unreserved chars and `/`.
pub fn file_uri(path: &Path) -> String {
    let mut s = String::from("file://");
    for b in path.as_os_str().as_encoded_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => s.push(*b as char),
            _ => s.push_str(&format!("%{b:02X}")),
        }
    }
    s
}

/// Path of a `file://` URI.
pub fn uri_path(uri: &str) -> Option<PathBuf> {
    let enc = uri.strip_prefix("file://")?.as_bytes();
    let mut out = Vec::with_capacity(enc.len());
    let mut i = 0;
    while i < enc.len() {
        let hex = (enc[i] == b'%').then(|| enc.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match hex {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(enc[i]);
                i += 1;
            }
        }
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

pub fn abs(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or(path.to_path_buf())
}

/// Char index of an LSP position, clamped to the line's end and the buffer.
pub fn to_char(rope: &Rope, p: lt::Position, utf16: bool) -> usize {
    let line = (p.line as usize).min(rope.len_lines() - 1);
    let ls = rope.line_to_char(line);
    let col = if utf16 {
        let cu = (rope.char_to_utf16_cu(ls) + p.character as usize).min(rope.len_utf16_cu());
        rope.utf16_cu_to_char(cu) - ls
    } else {
        p.character as usize
    };
    ls + col.min(line_len(rope, line))
}

/// LSP position of a char index.
pub fn to_pos(rope: &Rope, c: usize, utf16: bool) -> lt::Position {
    let line = rope.char_to_line(c);
    let ls = rope.line_to_char(line);
    let col = if utf16 { rope.char_to_utf16_cu(c) - rope.char_to_utf16_cu(ls) } else { c - ls };
    lt::Position::new(line as u32, col as u32)
}

/// Where a definition answer points: (file, the target's name range).
fn targets(resp: lt::GotoDefinitionResponse) -> Vec<(PathBuf, lt::Range)> {
    let locs: Vec<(lt::Uri, lt::Range)> = match resp {
        lt::GotoDefinitionResponse::Scalar(l) => vec![(l.uri, l.range)],
        lt::GotoDefinitionResponse::Array(ls) => ls.into_iter().map(|l| (l.uri, l.range)).collect(),
        lt::GotoDefinitionResponse::Link(ls) => ls.into_iter().map(|l| (l.target_uri, l.target_selection_range)).collect(),
    };
    locs.into_iter().filter_map(|(u, r)| Some((uri_path(u.as_str())?, r))).collect()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Start of the word that ends at `at`.
fn word_start(rope: &Rope, at: usize) -> usize {
    let mut s = at;
    while s > 0 && is_word(rope.char(s - 1)) {
        s -= 1;
    }
    s
}

/// The path being typed at the end of `line`, as byte offsets of the path and of its last name: it
/// starts with `/`, `~/`, `./` or `../`, after an open quote (then it may hold spaces) or as a word.
fn path_at(line: &str) -> Option<(usize, usize)> {
    let is_path = |s: &str| s.starts_with('/') && !s.starts_with("//") || ["~/", "./", "../"].iter().any(|p| s.starts_with(p));
    let open = line.rfind(['"', '\'', '`']).filter(|&i| line.matches(&line[i..i + 1]).count() % 2 == 1).map(|i| i + 1);
    let start = open.filter(|&i| is_path(&line[i..])).or_else(|| {
        let i = line.rfind(|c: char| c.is_whitespace() || "\"'`=:,;|&()[]{}".contains(c)).map_or(0, |i| i + line[i..].chars().next().map_or(0, char::len_utf8));
        // A lone `/` outside quotes is a division or a comment's start.
        (is_path(&line[i..]) && &line[i..] != "/").then_some(i)
    })?;
    Some((start, line.rfind('/')? + 1))
}

/// End of the word that starts at `at`.
fn word_end(rope: &Rope, at: usize) -> usize {
    let mut e = at;
    while e < rope.len_chars() && is_word(rope.char(e)) {
        e += 1;
    }
    e
}

/// Replaces LSP edits in `b` as one undo step. All ranges refer to the text before any of them
/// (LSP's rule), so they are applied from the last to the first. Returns `cursor` moved by them.
fn apply_edits(b: &mut Buffer, edits: &[lt::TextEdit], utf16: bool, mut cursor: usize) -> usize {
    let mut es: Vec<(usize, usize, &str)> = edits.iter().map(|e| (to_char(&b.rope, e.range.start, utf16), to_char(&b.rope, e.range.end, utf16), e.new_text.as_str())).collect();
    es.sort_by_key(|e| std::cmp::Reverse((e.0, e.1)));
    b.seal();
    for (s, e, text) in es {
        let e = e.max(s);
        let n = text.chars().count();
        b.edit(s..e, text, Sel::at(cursor), Sel::at(s + n), Some(Group::Lsp));
        if cursor >= e {
            cursor = cursor + n - (e - s);
        } else if cursor > s {
            cursor = s + n.min(cursor - s);
        }
    }
    b.seal();
    cursor
}

/// Markdown from a hover, as code, text and rule lines. shortcut: inline markdown (`code`,
/// [links](..), **bold**) stays as written; render it when it bothers.
fn hover_lines(contents: lt::HoverContents) -> Vec<(HoverLine, String)> {
    let marked = |m: lt::MarkedString| match m {
        lt::MarkedString::String(s) => s,
        lt::MarkedString::LanguageString(l) => format!("```{}\n{}\n```", l.language, l.value),
    };
    let md = match contents {
        lt::HoverContents::Scalar(m) => marked(m),
        lt::HoverContents::Array(ms) => ms.into_iter().map(marked).collect::<Vec<_>>().join("\n---\n"),
        lt::HoverContents::Markup(m) => m.value,
    };
    let mut out: Vec<(HoverLine, String)> = Vec::new();
    let mut code = false;
    for line in md.lines() {
        let kind = if line.trim_start().starts_with("```") {
            code = !code;
            continue;
        } else if code {
            HoverLine::Code
        } else if line.trim() == "---" || line.trim() == "___" {
            HoverLine::Rule
        } else if line.starts_with('#') && line.trim_start_matches('#').starts_with(' ') {
            out.push((HoverLine::Heading, line.trim_start_matches('#').trim().to_string()));
            continue;
        } else {
            HoverLine::Text
        };
        // A blank line only between paragraphs.
        let blank = kind == HoverLine::Text && line.trim().is_empty();
        if blank && out.last().is_none_or(|(k, l)| *k != HoverLine::Text || l.is_empty()) {
            continue;
        }
        out.push((kind, if blank { String::new() } else { line.trim_end().to_string() }));
    }
    while out.last().is_some_and(|(k, l)| *k != HoverLine::Code && l.is_empty() || *k == HoverLine::Rule) {
        out.pop();
    }
    out
}

/// clangd's fallback flags are C++'s (`-std=c++23`), an error in C: a `.c` file with no compile
/// database above it gets its own command, C23, through clangd's per-file settings.
fn c_fallback(path: &Path) -> Option<Value> {
    if path.extension()? != "c" {
        return None;
    }
    let db = |d: &Path| ["compile_commands.json", "build/compile_commands.json", "compile_flags.txt"].iter().any(|f| d.join(f).is_file());
    if path.ancestors().skip(1).any(db) {
        return None;
    }
    let p = path.to_str()?;
    Some(json!({ "settings": { "compilationDatabaseChanges": { p: { "workingDirectory": path.parent()?, "compilationCommand": ["clang", "-std=c23", p] } } } }))
}

/// The project root for `file`: the nearest ancestor holding the server's first root marker that
/// any ancestor holds, else the file's directory.
fn root_for(server: &Spec, file: &Path) -> PathBuf {
    let dir = file.parent().unwrap_or(Path::new("/"));
    let git = [".git".to_string()];
    server.root.as_deref().unwrap_or(&git).iter().find_map(|m| dir.ancestors().find(|a| a.join(m).exists())).unwrap_or(dir).to_path_buf()
}

fn frame(v: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(v).expect("JSON values serialize");
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend(body);
    out
}

pub(crate) fn writer(mut stdin: ChildStdin, rx: mpsc::Receiver<Out>) {
    for out in rx {
        let v = match out {
            Out::Msg(v) => v,
            Out::Change { uri, version, text } => json!({
                "jsonrpc": "2.0", "method": "textDocument/didChange",
                "params": { "textDocument": { "uri": uri, "version": version }, "contentChanges": [{ "text": text.to_string() }] },
            }),
        };
        if stdin.write_all(&frame(&v)).and_then(|_| stdin.flush()).is_err() {
            return;
        }
    }
}

/// One message: headers up to a blank line, then Content-Length bytes of JSON.
fn read_message(r: &mut impl BufRead) -> Option<Value> {
    let mut len = None;
    let mut line = String::new();
    loop {
        line.clear();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some(n) = l.strip_prefix("Content-Length:") {
            len = n.trim().parse().ok();
        }
    }
    let mut body = vec![0; len?];
    r.read_exact(&mut body).ok()?;
    // A body that is not JSON is skipped, not fatal.
    Some(serde_json::from_slice(&body).unwrap_or(Value::Null))
}

pub(crate) fn reader(stdout: impl Read, tx: mpsc::Sender<In>, wake: Option<Arc<dyn Fn() + Send + Sync>>) {
    let mut r = BufReader::new(stdout);
    while let Some(v) = read_message(&mut r) {
        if tx.send(In::Msg(v)).is_err() {
            return;
        }
        if let Some(w) = &wake {
            w();
        }
    }
    let _ = tx.send(In::Exit);
    if let Some(w) = &wake {
        w();
    }
}

impl Client {
    fn start(server: Arc<Spec>, root: PathBuf, wake: Option<Arc<dyn Fn() + Send + Sync>>) -> std::io::Result<Self> {
        let (program, args) = server.command().ok_or(std::io::ErrorKind::InvalidInput)?;
        let mut child = Command::new(program).args(args).current_dir(&root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let (tx, out_rx) = mpsc::channel();
        let (in_tx, rx) = mpsc::channel();
        let (stdin, stdout) = (child.stdin.take().expect("piped"), child.stdout.take().expect("piped"));
        std::thread::spawn(move || writer(stdin, out_rx));
        std::thread::spawn(move || reader(stdout, in_tx, wake));
        let mut c = Self { server, root, tx, rx, child, next_id: 0, pending: HashMap::new(), ready: false, dead: false, utf16: true, caps: Value::Null };
        let uri = file_uri(&c.root);
        let name = c.root.file_name().map_or("root".into(), |n| n.to_string_lossy().into_owned());
        c.request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": uri,
                "workspaceFolders": [{ "uri": uri, "name": name }],
                "initializationOptions": c.server.options,
                "capabilities": {
                    "general": { "positionEncodings": ["utf-32", "utf-16"] },
                    // Only for the server that takes its options no other way: others could reset theirs.
                    "workspace": { "configuration": c.server.program() == "lua-language-server", "applyEdit": true, "workspaceEdit": { "documentChanges": true } },
                    "textDocument": {
                        "synchronization": { "didSave": true },
                        "publishDiagnostics": { "versionSupport": true },
                        "completion": { "completionItem": { "snippetSupport": true } },
                        "hover": { "contentFormat": ["markdown", "plaintext"] },
                        "definition": {}, "typeDefinition": {}, "implementation": {},
                        "documentSymbol": { "hierarchicalDocumentSymbolSupport": true, "symbolKind": { "valueSet": (1..=26).collect::<Vec<_>>() } },
                        "rename": {},
                        "codeAction": { "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [
                            "", "quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source", "source.organizeImports",
                        ] } } },
                        "formatting": {},
                    },
                },
            }),
            Pending::Initialize,
        );
        Ok(c)
    }

    fn request(&mut self, method: &str, params: Value, kind: Pending) -> u64 {
        self.next_id += 1;
        self.pending.insert(self.next_id, kind);
        let _ = self.tx.send(Out::Msg(json!({ "jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params })));
        self.next_id
    }

    fn notify(&self, method: &str, params: Value) {
        let _ = self.tx.send(Out::Msg(json!({ "jsonrpc": "2.0", "method": method, "params": params })));
    }

    fn reply(&self, id: &Value, result: Value) {
        let _ = self.tx.send(Out::Msg(json!({ "jsonrpc": "2.0", "id": id, "result": result })));
    }

    /// Whether this server is the one `spec` asks for (C and C++ share one clangd).
    fn serves(&self, spec: &Spec) -> bool {
        (&self.server.server, &self.server.root, &self.server.options) == (&spec.server, &spec.root, &spec.options)
    }

    fn can(&self, provider: &str) -> bool {
        self.caps.get(provider).is_some_and(|v| !v.is_null() && *v != Value::Bool(false))
    }
}

impl Editor {
    /// Links buffer `i` to the language server for its file type, starting the server if needed.
    pub fn attach_lsp(&mut self, i: usize) {
        let Some(path) = self.buffers[i].path.clone() else { return };
        let Some(server) = self.languages.spec(&path).filter(|s| s.command().is_some()).cloned() else { return };
        let line = server.server.clone().unwrap_or_default();
        if self.lsp.failed.contains(&line) {
            return;
        }
        let root = root_for(&server, &abs(&path));
        let client = match self.lsp.clients.iter().position(|c| c.serves(&server) && c.root == root && !c.dead) {
            Some(c) => c,
            None => match Client::start(server.clone(), root.clone(), self.lsp.wake.clone()) {
                Ok(c) => {
                    self.lsp.clients.push(c);
                    self.lsp.clients.len() - 1
                }
                Err(e) => {
                    self.lsp.failed.push(line);
                    // A missing project folder is "not found" too.
                    let missing = e.kind() == std::io::ErrorKind::NotFound && root.is_dir();
                    self.message = if missing { format!("{} is not installed (the language server for {})", server.program(), server.name) } else { format!("{}: {e}", server.program()) };
                    return;
                }
            },
        };
        let lang = server.id.as_ref().unwrap_or(&server.name).clone();
        self.buffers[i].lsp = Some(Doc { client, lang, sent: None });
    }

    /// The languages init.lua declares now. When they changed, open files get their new language
    /// and server, and servers no file uses any more stop. Returns the mistakes in them.
    pub fn set_languages(&mut self, declared: Vec<Spec>) -> Vec<String> {
        let changed = declared != self.languages.declared;
        let errors = self.languages.set(declared);
        if !changed {
            return errors;
        }
        self.lsp.failed.clear();
        for i in 0..self.buffers.len() {
            let Some(path) = self.buffers[i].path.clone().filter(|_| !self.buffers[i].special()) else { continue };
            let spec = self.languages.spec(&path).cloned();
            let grammar = spec.as_ref().filter(|s| s.grammar.is_some()).map(|s| &s.name);
            if self.buffers[i].syntax.as_ref().map(|s| &s.lang.name) != grammar {
                self.buffers[i].syntax = None;
                self.attach_syntax(i);
            }
            let id = spec.as_ref().map(|s| s.id.as_ref().unwrap_or(&s.name));
            let kept = self.buffers[i].lsp.as_ref().is_some_and(|d| spec.as_ref().is_some_and(|s| self.lsp.clients[d.client].serves(s)) && Some(&d.lang) == id);
            if !kept {
                self.lsp_closed(i);
                self.buffers[i].lsp = None;
                self.buffers[i].diagnostics.clear();
                self.attach_lsp(i);
            }
        }
        for (ci, c) in self.lsp.clients.iter_mut().enumerate() {
            if !c.dead && !self.buffers.iter().any(|b| b.lsp.as_ref().is_some_and(|d| d.client == ci)) {
                c.dead = true;
                let _ = c.child.kill();
                let _ = c.child.wait();
            }
        }
        errors
    }

    /// Sends didOpen/didChange for buffers whose text the server has not seen, then a completion
    /// request typing asked for, and keeps the completion menu in step with the cursor. Call after
    /// present. True when something shown changed.
    pub fn sync_lsp(&mut self) -> bool {
        for b in &mut self.buffers {
            let (Some(doc), Some(path)) = (&mut b.lsp, &b.path) else { continue };
            let c = &self.lsp.clients[doc.client];
            if !c.ready || c.dead || doc.sent == Some(b.version) {
                continue;
            }
            let uri = file_uri(&abs(path));
            if doc.sent.is_none() {
                // Not when init.lua gave C options of its own.
                if c.server.options == Some(clangd_options())
                    && let Some(settings) = c_fallback(&abs(path))
                {
                    c.notify("workspace/didChangeConfiguration", settings);
                }
                c.notify("textDocument/didOpen", json!({ "textDocument": { "uri": uri, "languageId": doc.lang, "version": b.version, "text": b.rope.to_string() } }));
            } else {
                let _ = c.tx.send(Out::Change { uri, version: b.version, text: b.rope.clone() });
            }
            doc.sent = Some(b.version);
        }
        if std::mem::take(&mut self.lsp.want_completion) {
            self.request_completion();
            // A path's files are there at once; a server's items come later (`lsp_poll`).
            if self.lsp.completion.as_ref().is_some_and(|c| c.local) {
                return true;
            }
        }
        self.update_completion()
    }

    /// The focused buffer's server and `{textDocument, position}` at the cursor, synced first; None
    /// (with a message) when there is no ready server.
    fn lsp_ready(&self, buf: usize) -> bool {
        self.buffers[buf].lsp.as_ref().is_some_and(|d| self.lsp.clients[d.client].ready && !self.lsp.clients[d.client].dead)
    }

    fn at_cursor(&mut self) -> Option<(usize, Value)> {
        self.at_char(self.view().buf, self.view().sel.head)
    }

    /// As `at_cursor`, at char `at` of buffer `buf`.
    fn at_char(&mut self, buf: usize, at: usize) -> Option<(usize, Value)> {
        let Some(doc) = &self.buffers[buf].lsp else {
            self.message = "no language server for this buffer".into();
            return None;
        };
        let ci = doc.client;
        let c = &self.lsp.clients[ci];
        if c.dead || !c.ready {
            self.message = format!("{} is {}", c.server.program(), if c.dead { "not running" } else { "starting" });
            return None;
        }
        self.sync_lsp();
        let b = &self.buffers[buf];
        let uri = file_uri(&abs(b.path.as_ref()?));
        let pos = to_pos(&b.rope, at.min(b.rope.len_chars()), self.lsp.clients[ci].utf16);
        Some((ci, json!({ "textDocument": { "uri": uri }, "position": pos })))
    }

    fn request_completion(&mut self) {
        // shortcut: no completion with multiple cursors (an accepted item would land at one only); apply it at each if missed.
        if !self.vim.mode.is_typing() || !self.buf().cursors.is_empty() {
            return;
        }
        if let Some((start, values)) = self.api_values() {
            // Nothing fits: a server's guesses would be no better.
            self.lsp.completion = self.local_completion(start, values.into_iter().map(|(name, note, snippet)| (name.clone(), note, snippet.is_some(), snippet.unwrap_or(name))).collect());
            return;
        }
        if let Some(c) = self.path_completion() {
            self.lsp.completion = Some(c);
            return;
        }
        if self.buf().lsp.is_none() {
            return;
        }
        let Some((ci, params)) = self.at_cursor() else { return };
        let (buf, start) = (self.view().buf, word_start(&self.buf().rope, self.view().sel.head));
        self.lsp.clients[ci].request("textDocument/completion", params, Pending::Completion { buf, start });
    }

    /// The path being typed at the cursor: its folder as written, and the char where its last name starts.
    fn path_at_cursor(&self) -> Option<(String, usize)> {
        let (rope, head) = (&self.buf().rope, self.view().sel.head);
        let first = rope.line_to_char(rope.char_to_line(head));
        let line = String::from(rope.slice(first..head));
        let (start, name) = path_at(&line)?;
        Some((line[start..name].to_string(), first + line[..name].chars().count()))
    }

    /// The menu of the files that fit the path at the cursor; `./` and `../` are from the file's own folder.
    fn path_completion(&self) -> Option<Completion> {
        let (dir, start) = self.path_at_cursor()?;
        let dir = match self.buf().path.as_deref().map(abs) {
            Some(file) if dir.starts_with('.') => file.parent()?.join(&dir).to_string_lossy().into_owned(),
            _ => dir,
        };
        let mut names = crate::palette::list_dir(&dir);
        names.sort_by_key(|n| n.starts_with('.')); // hidden ones last
        // A folder goes in without its `/`: typing that lists it, and Enter after a whole path is a new line.
        self.local_completion(start, names.into_iter().map(|n| (n.clone(), String::new(), false, n.trim_end_matches('/').into())).collect())
    }

    /// A menu Prowl makes itself, of (label, detail, whether it is a snippet, text to insert), for what is typed since `start`:
    /// None when nothing fits, or it is typed in full.
    fn local_completion(&self, start: usize, rows: Vec<(String, String, bool, String)>) -> Option<Completion> {
        let typed: String = self.buf().rope.slice(start..self.view().sel.range().start).into();
        let items: Vec<Item> = rows.into_iter().map(|(label, detail, snippet, insert)| Item { label, detail, insert, snippet, edit_start: None, additional: Vec::new() }).collect();
        if items.iter().any(|i| i.insert == typed) {
            return None;
        }
        let menu = Palette::new(PaletteKind::Completion, items.iter().map(|i| i.label.clone()).collect(), typed);
        (!menu.matches.is_empty()).then_some(Completion { buf: self.view().buf, start, items, menu, incomplete: false, local: true })
    }

    /// Where the word of Prowl's own menus starts: a `prowl.*` argument, or a path's last name.
    fn local_start(&self) -> Option<usize> {
        self.api_values().map(|a| a.0).or_else(|| self.path_at_cursor().map(|p| p.1))
    }

    /// At a placeholder: the menu, when it is a `prowl.*` argument with known values.
    pub(crate) fn complete_placeholder(&mut self) {
        self.lsp.want_completion = !self.api_in_table() && self.api_values().is_some();
    }

    /// Typed text in Insert mode: a path's char lists its folder, a `prowl.*` argument's its values; a word char opens completion (or asks again for an incomplete
    /// list), a trigger char (`.`, `::`) asks anew.
    pub(crate) fn completion_typed(&mut self, text: &str) {
        let Some(c) = text.chars().last() else { return };
        if let Some(start) = self.local_start() {
            if self.lsp.completion.as_ref().is_some_and(|c| c.start != start) {
                self.lsp.completion = None; // the next folder, the next argument
            }
            self.lsp.want_completion = self.lsp.completion.is_none() && (is_word(c) || !self.api_in_table());
            return;
        }
        // A number is no name: `8` is not the start of `utf8`.
        let rope = &self.buf().rope;
        if is_word(c) && rope.char(word_start(rope, self.view().sel.head - 1)).is_ascii_digit() {
            return;
        }
        let Some(doc) = &self.buf().lsp else { return };
        let client = &self.lsp.clients[doc.client];
        let trigger = client.caps.pointer("/completionProvider/triggerCharacters").and_then(Value::as_array).is_some_and(|t| t.iter().any(|t| t.as_str().is_some_and(|t| t.ends_with(c))));
        if trigger {
            self.lsp.completion = None;
            self.lsp.want_completion = true;
        } else if is_word(c) && self.lsp.completion.as_ref().is_none_or(|m| m.incomplete) {
            self.lsp.want_completion = true;
        }
    }

    /// Closes the menu when the cursor left the word or Insert mode, else filters by the word.
    fn update_completion(&mut self) -> bool {
        let local = self.lsp.completion.as_ref().is_some_and(|c| c.local).then(|| [self.api_start(), self.path_at_cursor().map(|p| p.1)]);
        let Some(c) = &mut self.lsp.completion else { return false };
        let v = &self.views[self.focus];
        let rope = &self.buffers[v.buf].rope;
        let head = v.sel.range().start; // a selected placeholder is not typed
        let typed: Option<String> = (self.vim.mode.is_typing() && v.buf == c.buf && head >= c.start && head <= rope.len_chars()).then(|| rope.slice(c.start..head).into());
        let valid = |t: &String| match &local {
            Some(at) => at.contains(&Some(c.start)) && !c.items.iter().any(|i| i.insert == *t),
            None => t.chars().all(is_word),
        };
        match typed.filter(valid) {
            Some(t) if t == c.menu.input => false,
            Some(t) => {
                c.menu.input = t;
                c.menu.refresh();
                if c.menu.matches.is_empty() {
                    self.lsp.completion = None;
                }
                true
            }
            None => {
                self.lsp.completion = None;
                true
            }
        }
    }

    /// The chars from the start of the menu's word to the cursor. Not the menu's input: that follows
    /// the cursor only after the frame. None without a menu, or once the cursor left the word's line.
    pub fn completion_len(&self) -> Option<usize> {
        let (c, head, rope) = (self.lsp.completion.as_ref()?, self.view().sel.head, &self.buf().rope);
        let near = self.view().buf == c.buf && (c.start..=rope.len_chars()).contains(&head) && rope.char_to_line(c.start) == rope.char_to_line(head);
        near.then(|| head - c.start)
    }

    /// Whether the selected item is already typed in full.
    pub(crate) fn completion_typed_out(&self) -> bool {
        let Some(c) = &self.lsp.completion else { return false };
        let head = self.view().sel.head;
        let item = c.menu.matches.get(c.menu.selected).map(|m| &c.items[m.0]);
        item.is_some_and(|i| !i.snippet && c.start <= head && self.buf().rope.slice(c.start..head) == i.insert.as_str())
    }

    fn completion_accept(&mut self) {
        let Some(c) = self.lsp.completion.take() else { return };
        let Some(&(i, _)) = c.menu.matches.get(c.menu.selected) else { return };
        let item = &c.items[i];
        let head = self.view().sel.head;
        let start = item.edit_start.unwrap_or(c.start).min(head);
        if item.snippet {
            self.insert_snippet(start, head, &item.insert);
        } else {
            self.edit_at(start..head, &item.insert, start + item.insert.chars().count(), Some(Group::Typing));
        }
        if !item.additional.is_empty() {
            let bi = self.views[self.focus].buf;
            let utf16 = self.buffers[bi].lsp.as_ref().is_some_and(|d| self.lsp.clients[d.client].utf16);
            let Sel { anchor, head } = self.view().sel;
            let moved = apply_edits(&mut self.buffers[bi], &item.additional, utf16, head);
            self.set_sel(Sel { anchor: moved - (head - anchor), head: moved }); // a placeholder stays selected
        }
    }

    /// Tells the server a buffer was saved.
    pub(crate) fn lsp_saved(&mut self, i: usize) {
        self.sync_lsp();
        let b = &self.buffers[i];
        let (Some(doc), Some(path)) = (&b.lsp, &b.path) else { return };
        let c = &self.lsp.clients[doc.client];
        if doc.sent.is_some() && !c.dead {
            c.notify("textDocument/didSave", json!({ "textDocument": { "uri": file_uri(&abs(path)) } }));
        }
    }

    /// Tells the server a buffer is gone. Call before removing it.
    pub(crate) fn lsp_closed(&mut self, i: usize) {
        let b = &self.buffers[i];
        let (Some(doc), Some(path)) = (&b.lsp, &b.path) else { return };
        let c = &self.lsp.clients[doc.client];
        if doc.sent.is_some() && !c.dead {
            c.notify("textDocument/didClose", json!({ "textDocument": { "uri": file_uri(&abs(path)) } }));
        }
    }

    /// Before a save: formats the focused buffer with its server, waiting up to FORMAT_TIMEOUT.
    /// Servers without formatting are skipped silently.
    pub(crate) fn format_before_save(&mut self) {
        let Some(doc) = &self.buf().lsp else { return };
        let ci = doc.client;
        if !self.lsp.clients[ci].can("documentFormattingProvider") || self.at_cursor().is_none() {
            return;
        }
        let uri = file_uri(&abs(self.buf().path.as_ref().expect("a buffer with a server has a path")));
        let id = self.lsp.clients[ci].request("textDocument/formatting", json!({ "textDocument": { "uri": uri }, "options": { "tabSize": 4, "insertSpaces": true } }), Pending::Format);
        let deadline = Instant::now() + FORMAT_TIMEOUT;
        while self.lsp.clients[ci].pending.contains_key(&id) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lsp.clients[ci].rx.recv_timeout(left) {
                Ok(msg) => self.lsp_handle(ci, msg),
                Err(_) => {
                    self.lsp.clients[ci].pending.remove(&id);
                    self.message = format!("{} did not format in time", self.lsp.clients[ci].server.program());
                }
            }
        }
    }

    /// Handles what the servers sent. True when anything shown may have changed.
    pub fn lsp_poll(&mut self) -> bool {
        let mut changed = false;
        for ci in 0..self.lsp.clients.len() {
            while let Ok(msg) = self.lsp.clients[ci].rx.try_recv() {
                changed = true;
                self.lsp_handle(ci, msg);
            }
        }
        changed
    }

    fn lsp_handle(&mut self, ci: usize, msg: In) {
        match msg {
            In::Exit => {
                let c = &mut self.lsp.clients[ci];
                // Already dead: Prowl stopped it.
                if !std::mem::replace(&mut c.dead, true) {
                    self.message = format!("{} exited", c.server.program());
                }
            }
            In::Msg(v) => match (v.get("id").cloned(), v.get("method").and_then(Value::as_str).map(String::from)) {
                (Some(id), Some(method)) => self.lsp_request(ci, &id, &method, v),
                (Some(id), None) => self.lsp_response(ci, id.as_u64().unwrap_or(0), v),
                (None, Some(method)) => self.lsp_notification(ci, &method, v),
                (None, None) => {}
            },
        }
    }

    /// A request from the server: workspace/applyEdit is applied; others get an empty answer
    /// (Prowl announces no capability that needs one).
    fn lsp_request(&mut self, ci: usize, id: &Value, method: &str, mut v: Value) {
        let result = match method {
            "workspace/applyEdit" => {
                let applied = serde_json::from_value::<lt::ApplyWorkspaceEditParams>(v["params"].take()).map_err(|e| e.to_string()).and_then(|p| self.apply_workspace_edit(ci, p.edit));
                if let Err(e) = &applied {
                    self.message = e.clone();
                }
                json!({ "applied": applied.is_ok() })
            }
            "workspace/configuration" => {
                let options = &self.lsp.clients[ci].server.options;
                let section = |i: &Value| options.as_ref().and_then(|o| o.get(i["section"].as_str()?)).cloned().unwrap_or_default();
                v["params"]["items"].as_array().map(|items| items.iter().map(section).collect()).unwrap_or_default()
            }
            _ => Value::Null,
        };
        self.lsp.clients[ci].reply(id, result);
    }

    fn lsp_response(&mut self, ci: usize, id: u64, mut v: Value) {
        let c = &mut self.lsp.clients[ci];
        let Some(kind) = c.pending.remove(&id) else { return };
        let cmd = c.server.program().to_string();
        if let Some(e) = v.get("error") {
            if let Pending::Fix { seq } = kind {
                return self.fix_found(seq, false);
            }
            if !matches!(kind, Pending::Completion { .. } | Pending::Hover { mouse: true, .. } | Pending::Link { .. }) {
                self.message = format!("{cmd}: {}", e.get("message").and_then(Value::as_str).unwrap_or("request failed"));
            }
            return;
        }
        let result = v["result"].take();
        let utf16 = c.utf16;
        match kind {
            Pending::Initialize => {
                c.utf16 = result.pointer("/capabilities/positionEncoding").and_then(Value::as_str) != Some("utf-32");
                c.caps = result.get("capabilities").cloned().unwrap_or_default();
                c.ready = true;
                c.notify("initialized", json!({}));
            }
            Pending::Completion { buf, start } => {
                let Ok(Some(resp)) = serde_json::from_value::<Option<lt::CompletionResponse>>(result) else { return };
                // A path typed meanwhile keeps its own menu.
                if buf != self.view().buf || !self.vim.mode.is_typing() || self.lsp.completion.as_ref().is_some_and(|c| c.local) {
                    return;
                }
                let (incomplete, mut items) = match resp {
                    lt::CompletionResponse::Array(a) => (false, a),
                    lt::CompletionResponse::List(l) => (l.is_incomplete, l.items),
                };
                items.sort_by(|a, b| a.sort_text.as_ref().unwrap_or(&a.label).cmp(b.sort_text.as_ref().unwrap_or(&b.label)));
                let rope = &self.buffers[buf].rope;
                let head = self.view().sel.head;
                // The cursor went on to another word, or a placeholder is selected.
                if word_start(rope, head) != start || !self.view().sel.range().is_empty() {
                    return;
                }
                let filters = items.iter().map(|i| i.filter_text.clone().unwrap_or_else(|| i.label.clone())).collect();
                let items: Vec<Item> = items
                    .into_iter()
                    .map(|i| {
                        let edit = i.text_edit.map(|e| match e {
                            lt::CompletionTextEdit::Edit(e) => (e.range.start, e.new_text),
                            lt::CompletionTextEdit::InsertAndReplace(e) => (e.insert.start, e.new_text),
                        });
                        Item {
                            detail: i.label_details.as_ref().and_then(|d| d.description.clone()).or(i.detail).unwrap_or_default(),
                            insert: edit.as_ref().map(|e| e.1.clone()).or(i.insert_text).unwrap_or_else(|| i.label.clone()),
                            snippet: i.insert_text_format == Some(lt::InsertTextFormat::SNIPPET),
                            edit_start: edit.map(|e| to_char(rope, e.0, utf16)),
                            additional: i.additional_text_edits.unwrap_or_default(),
                            label: i.label,
                        }
                    })
                    .collect();
                let typed: String = rope.slice(start..head).into();
                let menu = Palette::new(PaletteKind::Completion, filters, typed);
                self.lsp.completion = (!menu.matches.is_empty()).then_some(Completion { buf, start, items, menu, incomplete, local: false });
            }
            Pending::Jump(what) => {
                let Ok(Some(resp)) = serde_json::from_value::<Option<lt::GotoDefinitionResponse>>(result) else { return self.message = format!("no {what} found") };
                let locs = targets(resp);
                if locs.is_empty() {
                    return self.message = format!("no {what} found");
                }
                let (buf, at) = (self.view().buf, self.view().sel.head);
                if self.only_here(&locs, buf, at, utf16) {
                    // At a declaration, as in VS Code, Zed and JetBrains: its references.
                    return self.references();
                }
                let title = match what {
                    "definition" => "Definitions",
                    "implementation" => "Implementations",
                    _ => "Type definitions",
                };
                let places = self.places(&locs, utf16);
                self.show_locations(title, places);
            }
            Pending::References => {
                let refs: Vec<lt::Location> = serde_json::from_value::<Option<_>>(result).ok().flatten().unwrap_or_default();
                let locs: Vec<_> = refs.into_iter().filter_map(|l| Some((uri_path(l.uri.as_str())?, l.range))).collect();
                if locs.is_empty() {
                    return self.message = "no references found".into();
                }
                let places = self.places(&locs, utf16);
                self.show_locations("References", places);
            }
            Pending::Symbols { buf } => {
                if buf != self.view().buf {
                    return; // went elsewhere meanwhile
                }
                let found = serde_json::from_value::<Option<lt::DocumentSymbolResponse>>(result).ok().flatten().map(symbols).unwrap_or_default();
                let Some(path) = self.buffers[buf].path.as_deref().map(abs).filter(|_| !found.is_empty()) else { return self.message = "no symbols in this file".into() };
                let locs: Vec<_> = found.iter().map(|s| (path.clone(), s.2)).collect();
                let rows = found.into_iter().zip(self.places(&locs, utf16)).map(|((name, kind, _), (path, l, c))| (name, Loc { file: kind, ..Loc::new(path, l, c, 0) })).collect();
                self.open_picker(PaletteKind::Symbols, rows);
            }
            Pending::Link { buf, at, seq } => {
                let Some(resp) = serde_json::from_value::<Option<lt::GotoDefinitionResponse>>(result).ok().flatten() else { return };
                if seq != self.lsp.link_seq || buf >= self.buffers.len() {
                    return;
                }
                // A link says which text it starts from; a location only where it goes.
                let range = match &resp {
                    lt::GotoDefinitionResponse::Link(ls) => ls.first().and_then(|l| l.origin_selection_range),
                    _ => None,
                };
                // Nothing to follow at the declaration itself (or with no answer): not a link.
                if self.only_here(&targets(resp), buf, at, utf16) {
                    return;
                }
                let rope = &self.buffers[buf].rope;
                let (s, e) = match range {
                    Some(r) => (to_char(rope, r.start, utf16), to_char(rope, r.end, utf16)),
                    None => (word_start(rope, at), word_end(rope, at)),
                };
                self.lsp.link = (s < e).then_some((buf, s, e));
            }
            Pending::Hover { buf, at, mouse, seq } => {
                if seq == self.lsp.hover_seq {
                    let h = serde_json::from_value::<Option<lt::Hover>>(result).ok().flatten();
                    self.show_hover(h, buf, at, mouse, cmd, utf16, seq);
                }
            }
            Pending::Rename => {
                let Ok(Some(edit)) = serde_json::from_value::<Option<lt::WorkspaceEdit>>(result) else { return self.message = "nothing to rename".into() };
                self.message = match self.apply_workspace_edit(ci, edit) {
                    Ok(1) => "renamed".into(),
                    Ok(n) => format!("renamed in {n} files (not saved)"),
                    Err(e) => e,
                };
            }
            Pending::CodeActions => {
                let actions: Vec<lt::CodeActionOrCommand> = serde_json::from_value::<Option<_>>(result).ok().flatten().unwrap_or_default();
                if actions.is_empty() {
                    return self.message = "no code actions here".into();
                }
                let titles = actions
                    .iter()
                    .map(|a| match a {
                        lt::CodeActionOrCommand::Command(c) => c.title.clone(),
                        lt::CodeActionOrCommand::CodeAction(a) => a.title.clone(),
                    })
                    .collect();
                self.lsp.actions = actions.into_iter().map(|a| (ci, a)).collect();
                self.palette = Some(Palette::new(PaletteKind::CodeActions, titles, String::new()));
            }
            Pending::Fix { seq } => {
                let actions: Vec<lt::CodeActionOrCommand> = serde_json::from_value::<Option<_>>(result).ok().flatten().unwrap_or_default();
                // Some servers answer with every kind.
                let fix = |a: &lt::CodeActionOrCommand| match a {
                    lt::CodeActionOrCommand::Command(_) => true,
                    lt::CodeActionOrCommand::CodeAction(a) => a.disabled.is_none() && a.kind.as_ref().is_none_or(|k| k.as_str().starts_with("quickfix")),
                };
                self.fix_found(seq, actions.iter().any(fix));
            }
            Pending::Format => {
                let edits: Vec<lt::TextEdit> = serde_json::from_value::<Option<_>>(result).ok().flatten().unwrap_or_default();
                let bi = self.views[self.focus].buf;
                let head = self.view().sel.head;
                let head = apply_edits(&mut self.buffers[bi], &edits, utf16, head);
                self.set_sel(Sel::at(head));
                self.move_marks();
                self.clamp_cursor();
            }
            Pending::Ignore => {}
        }
    }

    fn lsp_notification(&mut self, ci: usize, method: &str, mut v: Value) {
        let c = &self.lsp.clients[ci];
        match method {
            "textDocument/publishDiagnostics" => {
                let Ok(p) = serde_json::from_value::<lt::PublishDiagnosticsParams>(v["params"].take()) else { return };
                let Some(path) = uri_path(p.uri.as_str()) else { return };
                let utf16 = c.utf16;
                let severity = |d: &lt::Diagnostic| match d.severity {
                    Some(lt::DiagnosticSeverity::WARNING) => 2,
                    Some(lt::DiagnosticSeverity::INFORMATION) => 3,
                    Some(lt::DiagnosticSeverity::HINT) => 4,
                    _ => 1,
                };
                let Some(b) = self.buffers.iter_mut().find(|b| b.lsp.as_ref().is_some_and(|d| d.client == ci) && b.path.as_deref().is_some_and(|bp| abs(bp) == path)) else {
                    // A file that is not open: kept for the project's diagnostics list and counts.
                    // shortcut: columns are the server's units (UTF-16 for some), not chars; convert if a non-BMP line shows it.
                    let rows: Vec<_> = p.diagnostics.iter().map(|d| (d.message.lines().next().unwrap_or_default().to_string(), Loc::new(path.clone(), d.range.start.line as usize, d.range.start.character as usize, severity(d)))).collect();
                    if rows.is_empty() {
                        self.lsp.files.remove(&path);
                    } else {
                        self.lsp.files.insert(path, rows);
                    }
                    return;
                };
                self.lsp.files.remove(&path);
                // About text since edited: the ones shown (moved with the edits) stay until the
                // server answers for the current text. One that sends no version is taken as current.
                if p.version.is_some_and(|v| v as u64 != b.version) {
                    return;
                }
                b.diagnostics = p
                    .diagnostics
                    .into_iter()
                    .map(|d| Diagnostic {
                        start: to_char(&b.rope, d.range.start, utf16),
                        end: to_char(&b.rope, d.range.end, utf16),
                        severity: severity(&d),
                        message: d.message.clone(),
                        raw: serde_json::to_value(&d).unwrap_or_default(),
                    })
                    .collect();
                b.diagnostics.sort_by_key(|d| (d.start, d.severity));
            }
            "window/showMessage" => {
                if let Some(m) = v.pointer("/params/message").and_then(Value::as_str) {
                    self.message = format!("{}: {m}", c.server.program());
                }
            }
            _ => {}
        }
    }

    /// Every target is char `at` of buffer `buf` itself (the name is its own declaration), or
    /// there is none: going to the definition would go nowhere.
    fn only_here(&self, targets: &[(PathBuf, lt::Range)], buf: usize, at: usize, utf16: bool) -> bool {
        let b = &self.buffers[buf];
        let here = b.path.as_deref().map(abs);
        targets.iter().all(|(p, r)| here.as_ref() == Some(p) && (to_char(&b.rope, r.start, utf16)..=to_char(&b.rope, r.end, utf16)).contains(&at))
    }

    /// The buffer showing `path`, opening it (hidden) when no buffer does.
    fn buffer_for(&mut self, path: &Path) -> Result<usize, String> {
        if let Some(i) = self.buffers.iter().position(|b| b.path.as_deref().is_some_and(|p| abs(p) == path)) {
            return Ok(i);
        }
        let b = Buffer::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.buffers.push(b);
        let i = self.buffers.len() - 1;
        self.attach_syntax(i);
        self.attach_lsp(i);
        Ok(i)
    }

    /// Applies a workspace edit (rename, code action): each file is one undo step; files that are
    /// not open are opened and left unsaved. Returns the number of files changed.
    fn apply_workspace_edit(&mut self, ci: usize, edit: lt::WorkspaceEdit) -> Result<usize, String> {
        let mut files: Vec<(lt::Uri, Vec<lt::TextEdit>)> = edit.changes.into_iter().flatten().collect();
        let doc_edit = |e: lt::TextDocumentEdit| {
            let edits = e.edits.into_iter().map(|e| match e {
                lt::OneOf::Left(e) => e,
                lt::OneOf::Right(a) => a.text_edit,
            });
            (e.text_document.uri, edits.collect())
        };
        match edit.document_changes {
            Some(lt::DocumentChanges::Edits(es)) => files.extend(es.into_iter().map(doc_edit)),
            Some(lt::DocumentChanges::Operations(ops)) => {
                for op in ops {
                    match op {
                        lt::DocumentChangeOperation::Edit(e) => files.push(doc_edit(e)),
                        lt::DocumentChangeOperation::Op(_) => return Err("the edit creates, renames or deletes files, which Prowl does not do yet".into()),
                    }
                }
            }
            None => {}
        }
        let utf16 = self.lsp.clients[ci].utf16;
        // All files load before any changes, so a file that fails to open leaves everything as it was.
        let targets = files.iter().map(|(uri, _)| uri_path(uri.as_str()).ok_or(format!("not a file: {}", uri.as_str())).and_then(|p| self.buffer_for(&p))).collect::<Result<Vec<_>, _>>()?;
        for (bi, (_, edits)) in targets.iter().zip(&files) {
            let focused = self.views[self.focus].buf == *bi;
            let head = if focused { self.view().sel.head } else { 0 };
            let head = apply_edits(&mut self.buffers[*bi], edits, utf16, head);
            if focused {
                self.set_sel(Sel::at(head));
                self.move_marks();
                self.clamp_cursor();
            }
        }
        // Views on other changed buffers keep valid positions.
        let lens: Vec<usize> = self.buffers.iter().map(|b| b.rope.len_chars()).collect();
        for v in &mut self.views {
            v.sel = Sel { anchor: v.sel.anchor.min(lens[v.buf]), head: v.sel.head.min(lens[v.buf]) };
        }
        Ok(files.len())
    }

    /// `grr`: every reference to the name at the cursor, its declaration included.
    fn references(&mut self) {
        if let Some((ci, mut params)) = self.at_cursor() {
            params["context"] = json!({ "includeDeclaration": true });
            self.lsp.clients[ci].request("textDocument/references", params, Pending::References);
        }
    }

    /// `gO`: what the file defines.
    fn symbols(&mut self) {
        let Some((ci, params)) = self.at_cursor() else { return };
        let c = &mut self.lsp.clients[ci];
        if !c.can("documentSymbolProvider") {
            return self.message = format!("{} lists no symbols", c.server.program());
        }
        let buf = self.views[self.focus].buf;
        c.request("textDocument/documentSymbol", json!({ "textDocument": params["textDocument"] }), Pending::Symbols { buf });
    }

    /// Server locations as (file, line, char column): exact for open buffers, the server's
    /// column (UTF-16 for some) for other files.
    fn places(&self, locs: &[(PathBuf, lt::Range)], utf16: bool) -> Vec<(PathBuf, usize, usize)> {
        locs.iter()
            .map(|(p, r)| match self.buffers.iter().find(|b| b.path.as_deref().is_some_and(|bp| abs(bp) == *p)) {
                Some(b) => {
                    let c = to_char(&b.rope, r.start, utf16);
                    let l = b.rope.char_to_line(c);
                    (p.clone(), l, c - b.rope.line_to_char(l))
                }
                None => (p.clone(), r.start.line as usize, r.start.character as usize),
            })
            .collect()
    }

    fn goto(&mut self, method: &str, what: &'static str) {
        if let Some((ci, params)) = self.at_cursor() {
            self.lsp.clients[ci].request(method, params, Pending::Jump(what));
        }
    }

    fn hover(&mut self) {
        let (buf, at) = (self.view().buf, self.view().sel.head);
        self.request_hover(buf, at, false);
    }

    /// The mouse rested on char `at` of buffer `buf`: hover there, unless a hover for that place
    /// is shown. Silent when the buffer has no ready server.
    pub fn hover_at(&mut self, buf: usize, at: usize) {
        if self.lsp.hover.as_ref().is_some_and(|h| h.range.0 == buf && (h.range.1..h.range.2).contains(&at)) {
            return;
        }
        if self.lsp_ready(buf) {
            self.request_hover(buf, at, true);
        }
    }

    /// Ctrl is held with the pointer on char `at` of buffer `buf`: asks whether it has a
    /// definition (once per word), and the answer draws it as a link.
    pub fn link_at(&mut self, buf: usize, at: usize) {
        let inside = |r: Option<(usize, usize, usize)>| r.is_some_and(|(b, s, e)| b == buf && (s..e).contains(&at));
        if inside(self.lsp.link) || inside(self.lsp.link_asked) {
            return;
        }
        self.clear_link();
        let rope = &self.buffers[buf].rope;
        let (s, e) = (word_start(rope, at), word_end(rope, at));
        if s == e || !self.lsp_ready(buf) {
            return;
        }
        if let Some((ci, params)) = self.at_char(buf, at) {
            self.lsp.link_asked = Some((buf, s, e));
            let seq = self.lsp.link_seq;
            self.lsp.clients[ci].request("textDocument/definition", params, Pending::Link { buf, at, seq });
        }
    }

    /// Ctrl released or the pointer left the text: no link, and pending answers no longer count.
    pub fn clear_link(&mut self) {
        self.lsp.link = None;
        self.lsp.link_asked = None;
        self.lsp.link_seq += 1;
    }

    fn request_hover(&mut self, buf: usize, at: usize, mouse: bool) {
        if let Some((ci, params)) = self.at_char(buf, at) {
            self.lsp.hover_seq += 1;
            let seq = self.lsp.hover_seq;
            self.lsp.clients[ci].request("textDocument/hover", params, Pending::Hover { buf, at, mouse, seq });
        }
    }

    /// A hover answer for char `at` of buffer `buf`: the diagnostics there (in full), then the
    /// server's documentation. Its range is the server's, else the word, widened by the diagnostics.
    #[allow(clippy::too_many_arguments)]
    fn show_hover(&mut self, h: Option<lt::Hover>, buf: usize, at: usize, mouse: bool, server: String, utf16: bool, id: u64) {
        let Some(b) = self.buffers.get(buf) else { return };
        let rope = &b.rope;
        let diags: Vec<&Diagnostic> = b.diagnostics.iter().filter(|d| d.start <= at && at < d.end.max(d.start + 1)).collect();
        let (mut start, mut end) = match h.as_ref().and_then(|h| h.range) {
            Some(r) => (to_char(rope, r.start, utf16), to_char(rope, r.end, utf16)),
            None => (word_start(rope, at), word_end(rope, at).max(at + 1)),
        };
        let mut lines: Vec<(HoverLine, String)> = Vec::new();
        for d in &diags {
            (start, end) = (start.min(d.start), end.max(d.end));
            lines.extend(d.message.lines().map(|l| (HoverLine::Diagnostic(d.severity), l.to_string())));
        }
        let docs = h.map(|h| hover_lines(h.contents)).unwrap_or_default();
        if !lines.is_empty() && !docs.is_empty() {
            lines.push((HoverLine::Rule, String::new()));
        }
        lines.extend(docs);
        if lines.is_empty() {
            if !mouse {
                self.message = "no hover information".into();
            }
            return;
        }
        let fix_seq = if diags.is_empty() { 0 } else { self.ask_fix(buf, at).unwrap_or(0) };
        self.lsp.hover = Some(Hover { lines, server, mouse, range: (buf, start, end), at, fix: None, fix_seq, id });
    }

    /// `grn`: asks for the new name, prefilled with the word under the cursor (a Markdown
    /// heading: all of it, which is what gets renamed).
    fn rename_prompt(&mut self) {
        if self.at_cursor().is_none() {
            return;
        }
        let rope = &self.buf().rope;
        let head = self.view().sel.head;
        let mut end = head;
        while end < rope.len_chars() && is_word(rope.char(end)) {
            end += 1;
        }
        let mut word: String = rope.slice(word_start(rope, head)..end).into();
        let line = rope.line(rope.char_to_line(head)).to_string();
        if line.starts_with('#') && self.buf().path.as_deref().is_some_and(crate::markdown::is_markdown) {
            word = line.trim_matches(|c: char| c == '#' || c.is_whitespace()).into();
        }
        self.palette = Some(Palette::new(PaletteKind::Rename, Vec::new(), word));
    }

    /// The rename prompt's Enter.
    pub(crate) fn rename(&mut self, name: &str) {
        if name.is_empty() {
            return;
        }
        if let Some((ci, mut params)) = self.at_cursor() {
            params["newName"] = json!(name);
            self.lsp.clients[ci].request("textDocument/rename", params, Pending::Rename);
        }
    }

    /// `gra`: code actions for the selection (or the cursor) and the diagnostics touching it.
    fn code_actions(&mut self) {
        let Some((ci, params)) = self.actions_at(self.view().buf, self.view().sel.range()) else { return };
        self.lsp.clients[ci].request("textDocument/codeAction", params, Pending::CodeActions);
    }

    /// Asks whether `gra` at char `at` of buffer `buf` would have a quick fix. The answer goes to
    /// the hover card or picker that kept the number.
    pub(crate) fn ask_fix(&mut self, buf: usize, at: usize) -> Option<u64> {
        let ci = self.buffers[buf].lsp.as_ref()?.client;
        if !self.lsp_ready(buf) || !self.lsp.clients[ci].can("codeActionProvider") {
            return None;
        }
        let (ci, mut params) = self.actions_at(buf, at..at)?;
        params["context"]["only"] = json!(["quickfix"]);
        self.lsp.fix_seq += 1;
        let seq = self.lsp.fix_seq;
        self.lsp.clients[ci].request("textDocument/codeAction", params, Pending::Fix { seq });
        Some(seq)
    }

    fn fix_found(&mut self, seq: u64, found: bool) {
        if let Some(p) = &mut self.palette
            && let Some((_, item)) = p.fix_asked.take_if(|a| a.0 == seq)
        {
            p.fixes.insert(item, found);
        }
        if found && self.lsp.hover.as_ref().is_some_and(|h| h.fix_seq == seq) {
            let key = self.keymaps.hint_for(self.chain(), "lsp.code_action").map_or(String::new(), |k| k + " ");
            self.lsp.hover.as_mut().expect("checked").fix = Some(key + "quick fix");
        }
    }

    /// `hover.quick_fix`, a click on the card's label: the cursor to what the card is about, and
    /// its code actions. Without a card, those at the cursor.
    fn hover_fix(&mut self) {
        if let Some(h) = self.lsp.hover.take().filter(|h| h.range.0 == self.view().buf) {
            self.jump(|e| e.set_sel(Sel::at(h.at)));
        }
        self.code_actions();
    }

    /// The server of buffer `buf` and what to ask it for the code actions of chars `r`.
    fn actions_at(&mut self, buf: usize, r: std::ops::Range<usize>) -> Option<(usize, Value)> {
        let (ci, params) = self.at_char(buf, r.start)?;
        let b = &self.buffers[buf];
        let utf16 = self.lsp.clients[ci].utf16;
        let range = json!({ "start": to_pos(&b.rope, r.start, utf16), "end": to_pos(&b.rope, r.end, utf16) });
        let diags: Vec<&Value> = b.diagnostics.iter().filter(|d| d.start <= r.end && d.end >= r.start).map(|d| &d.raw).collect();
        Some((ci, json!({ "textDocument": params["textDocument"], "range": range, "context": { "diagnostics": diags, "triggerKind": 1 } })))
    }

    /// The code action palette's Enter on item `i`.
    pub(crate) fn run_code_action(&mut self, i: usize) {
        let Some((ci, action)) = (i < self.lsp.actions.len()).then(|| self.lsp.actions.swap_remove(i)) else { return };
        self.lsp.actions.clear();
        let command = match action {
            lt::CodeActionOrCommand::Command(c) => Some(c),
            lt::CodeActionOrCommand::CodeAction(a) => {
                if let Some(edit) = a.edit
                    && let Err(e) = self.apply_workspace_edit(ci, edit)
                {
                    return self.message = e;
                }
                a.command
            }
        };
        if let Some(c) = command {
            self.lsp.clients[ci].request("workspace/executeCommand", json!({ "command": c.command, "arguments": c.arguments }), Pending::Ignore);
        }
    }

    /// `[d` / `]d`: the cursor to the previous or next diagnostic's start, with its message shown.
    fn diagnostic_jump(&mut self, next: bool) {
        let head = self.view().sel.head;
        let ds = &self.buf().diagnostics;
        let d = if next { ds.iter().find(|d| d.start > head).or(ds.first()) } else { ds.iter().rev().find(|d| d.start < head).or(ds.last()) };
        match d.cloned() {
            Some(d) => {
                self.jump(|e| e.set_sel(Sel::at(d.start)));
                self.clamp_cursor();
                self.message = d.message.lines().next().unwrap_or_default().to_string();
            }
            None => self.message = "no diagnostics".into(),
        }
    }
}

/// A file's symbols in its order: the name indented by what it is in, the kind (`enum member`), where.
fn symbols(resp: lt::DocumentSymbolResponse) -> Vec<(String, String, lt::Range)> {
    fn add(mut list: Vec<lt::DocumentSymbol>, depth: usize, out: &mut Vec<(String, String, lt::Range)>) {
        list.sort_by_key(|s| s.range.start);
        for s in list {
            out.push((format!("{}{}", "    ".repeat(depth), s.name), kind(s.kind), s.selection_range));
            add(s.children.unwrap_or_default(), depth + 1, out);
        }
    }
    fn kind(k: lt::SymbolKind) -> String {
        let name = format!("{k:?}"); // `EnumMember`
        name.char_indices().flat_map(|(i, c)| (i > 0 && c.is_uppercase()).then_some(' ').into_iter().chain(c.to_lowercase())).collect()
    }
    let mut out = Vec::new();
    match resp {
        lt::DocumentSymbolResponse::Nested(list) => add(list, 0, &mut out),
        lt::DocumentSymbolResponse::Flat(mut list) => {
            list.sort_by_key(|s| s.location.range.start);
            out.extend(list.into_iter().map(|s| (s.name, kind(s.kind), s.location.range)));
        }
    }
    out
}

pub(crate) fn commands(m: &mut HashMap<&'static str, crate::editor::Command>) {
    let cmds: [(&'static str, crate::editor::Command); 16] = [
        ("hover.quick_fix", Editor::hover_fix),
        ("lsp.references", Editor::references),
        ("lsp.symbols", Editor::symbols),
        ("diagnostic.next", |e| e.diagnostic_jump(true)),
        ("diagnostic.prev", |e| e.diagnostic_jump(false)),
        ("lsp.definition", |e| e.goto("textDocument/definition", "definition")),
        ("lsp.implementation", |e| e.goto("textDocument/implementation", "implementation")),
        ("lsp.type_definition", |e| e.goto("textDocument/typeDefinition", "type definition")),
        ("lsp.hover", Editor::hover),
        ("lsp.rename", Editor::rename_prompt),
        ("lsp.code_action", Editor::code_actions),
        ("completion.open", |e| {
            e.lsp.completion = None;
            // On a placeholder the item replaces it, as typing does.
            if e.buf().snippet.is_some() && !e.view().sel.range().is_empty() {
                let r = e.view().sel.range();
                e.edit_at(r.clone(), "", r.start, None);
            }
            e.request_completion();
        }),
        ("completion.next", |e| {
            if let Some(c) = &mut e.lsp.completion {
                c.menu.step(true);
            }
        }),
        ("completion.prev", |e| {
            if let Some(c) = &mut e.lsp.completion {
                c.menu.step(false);
            }
        }),
        ("completion.accept", Editor::completion_accept),
        ("completion.close", |e| e.lsp.completion = None),
    ];
    m.extend(cmds);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_path_being_typed() {
        for (line, path) in [
            ("x = \"/usr/lo", "/usr/|lo"),
            ("\"/", "/|"),
            ("f(\"a\", '/my dir/b c", "/my dir/|b c"),
            ("source ~/.config/", "~/.config/|"),
            ("don't cd ../", "../|"),
            ("[ż](./a.b", "./|a.b"),
            ("PATH=/usr/bin:/op", "/|op"),
        ] {
            let (s, n) = path_at(line).unwrap_or_else(|| panic!("{line}"));
            assert_eq!(format!("{}|{}", &line[s..n], &line[n..]), path, "{line}");
        }
        for line in ["", "a /", "// x", "//x", "https://x.y/z", "</div", "a/b", "\"/a\"", "\"/a b\" c", "1 / 2"] {
            assert_eq!(path_at(line), None, "{line}");
        }
    }

    /// A real clangd (skipped when it is missing): a missing `;` has a quick fix, an undeclared name none.
    #[test]
    fn a_quick_fix_shows_only_where_there_is_one() {
        if !Command::new("clangd").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return eprintln!("clangd missing: skipped");
        }
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("prowl-fix-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("t.cpp");
        std::fs::write(&file, "int main() {\n    int b = zzz;\n    int a = 1\n    return b;\n}\n").unwrap();
        let mut e = Editor::new(vec![Buffer::open(&file).unwrap()], Box::new(NoClip));
        e.attach_lsp(0);
        let wait = |e: &mut Editor, what: &str, done: &dyn Fn(&Editor) -> bool| {
            let t = std::time::Instant::now();
            while !done(e) {
                assert!(t.elapsed().as_secs() < 10, "no {what}: {} {:?}", e.message, e.buf().diagnostics);
                e.lsp_poll();
                e.sync_lsp();
                e.prepare_overlays();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        wait(&mut e, "diagnostics", &|e| e.buf().diagnostics.len() == 2);
        for k in ["space", "e"] {
            e.key(k, Some(" "));
        }
        let known = |e: &Editor| e.palette.as_ref().is_some_and(|p| p.fixes.contains_key(&p.matches[p.selected].0));
        let mut seen = Vec::new();
        for _ in 0..2 {
            wait(&mut e, "answer", &known);
            let p = e.palette.as_ref().unwrap();
            seen.push((p.selected_loc().unwrap().line, p.fixable()));
            e.key("j", Some("j"));
        }
        seen.sort();
        assert_eq!(seen, [(1, false), (3, true)]);
        e.key("escape", None);
        // The hover card: its label, and a click on it.
        let at = e.buf().diagnostics[1].start;
        e.hover_at(0, at);
        wait(&mut e, "quick fix on the card", &|e| e.lsp.hover.as_ref().is_some_and(|h| h.fix.is_some()));
        assert_eq!(e.lsp.hover.as_ref().unwrap().fix.as_deref(), Some("g r a quick fix"));
        let cmd = e.registry.get("hover.quick_fix").unwrap();
        e.run(cmd);
        wait(&mut e, "code actions", &|e| e.palette.is_some());
        e.key("enter", None);
        assert_eq!(e.buf().rope.line(2).to_string(), "    int a = 1;\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_complete_without_a_server() {
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("prowl-paths-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        for f in [".hidden", "some file.txt", "src/main.c"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let mut e = Editor::new(vec![Buffer::new("", Some(dir.join("a.txt")))], Box::new(NoClip));
        let typed = |e: &mut Editor, keys: &str| {
            for c in keys.chars() {
                e.key(&c.to_string(), Some(&c.to_string()));
                let before = e.lsp.completion.is_some();
                assert!(e.sync_lsp() || before == e.lsp.completion.is_some(), "a menu that opens is drawn");
            }
        };
        let shown = |e: &Editor| e.lsp.completion.as_ref().map(|c| c.menu.matches.iter().map(|m| c.items[m.0].label.clone()).collect::<Vec<_>>()).unwrap_or_default();
        typed(&mut e, "i\"./");
        assert_eq!(shown(&e), ["some file.txt", "src/", ".hidden"]);
        typed(&mut e, "sr");
        assert_eq!(shown(&e), ["src/"]);
        e.key("tab", None);
        e.sync_lsp();
        assert!(e.buf().rope.to_string().starts_with("\"./src"), "{}", e.buf().rope);
        assert!(shown(&e).is_empty());
        typed(&mut e, "/");
        assert_eq!(shown(&e), ["deep/", "main.c"], "a / lists the next folder");
        typed(&mut e, "deep");
        assert!(shown(&e).is_empty(), "a whole name: Enter is a new line again");
        e.key("enter", None);
        typed(&mut e, &format!("{}/some f", dir.display()));
        assert!(shown(&e).is_empty(), "no spaces outside quotes");
        typed(&mut e, &format!(" \"{}/some f", dir.display()));
        assert_eq!(shown(&e), ["some file.txt"], "an absolute path, with a space");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn changed_languages_reach_open_files() {
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let toy = |server: &str| Spec { name: "toy".into(), ext: Some(vec!["toy".into()]), server: Some(server.into()), ..Default::default() };
        let file = |n: &str| Buffer::new("x\n", Some(std::env::temp_dir().join(n)));
        let mut e = Editor::new(vec![file("a.toy"), file("b.toy")], Box::new(NoClip));
        // Any program that stays will do: it never answers.
        e.set_languages(vec![toy("sleep 60")]);
        assert_eq!(e.lsp.clients.len(), 1, "one server for both: {}", e.message);
        assert_eq!(e.buffers[1].lsp.as_ref().unwrap().lang, "toy");
        e.set_languages(vec![toy("sleep 60")]);
        assert_eq!(e.lsp.clients.len(), 1, "unchanged: left alone");
        e.set_languages(vec![toy("sleep 61")]);
        assert!(e.lsp.clients[0].dead && !e.lsp.clients[1].dead, "the old one stops");
        assert_eq!(e.buffers[0].lsp.as_ref().unwrap().client, 1);
        e.message.clear();
        e.lsp.clients[0].child.wait().unwrap();
        assert!(matches!(e.lsp.clients[0].rx.recv(), Ok(In::Exit)));
        e.lsp_handle(0, In::Exit);
        assert_eq!(e.message, "", "a server Prowl stopped is no news");
        e.set_languages(vec![toy("prowl-no-such-server --stdio")]);
        assert!(e.message.starts_with("prowl-no-such-server is not installed"), "{}", e.message);
        e.message.clear();
        e.attach_lsp(0);
        assert!(e.message.is_empty() && e.buffers[0].lsp.is_none(), "said once: {}", e.message);
        e.set_languages(vec![toy("")]);
        assert!(e.message.is_empty() && e.lsp.clients.iter().all(|c| c.dead), "switched off");
    }

    #[test]
    fn c_files_without_a_database_get_c23() {
        let t = std::env::temp_dir().join(format!("prowl-cfb-{}", std::process::id()));
        std::fs::create_dir_all(t.join("a/src")).unwrap();
        let c = t.join("a/src/x.c");
        let cmd = c_fallback(&c).unwrap()["settings"]["compilationDatabaseChanges"][c.to_str().unwrap()]["compilationCommand"].clone();
        assert_eq!(cmd, json!(["clang", "-std=c23", c.to_str().unwrap()]));
        assert_eq!(c_fallback(&t.join("a/src/x.cpp")), None);
        std::fs::create_dir_all(t.join("a/build")).unwrap();
        std::fs::write(t.join("a/build/compile_commands.json"), "[]").unwrap();
        assert_eq!(c_fallback(&c), None);
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn symbols_in_file_order_under_what_they_are_in() {
        let range = |l: u32| json!({ "start": { "line": l, "character": 0 }, "end": { "line": l, "character": 9 } });
        let sym = |name: &str, kind: u32, l: u32, children: Value| json!({ "name": name, "kind": kind, "range": range(l), "selectionRange": range(l), "children": children });
        let list = |v: Value| symbols(serde_json::from_value(v).unwrap()).into_iter().map(|s| (s.0, s.1, s.2.start.line)).collect::<Vec<_>>();
        let nested = list(json!([sym("f", 12, 5, json!([])), sym("Color", 10, 0, json!([sym("Red", 22, 1, Value::Null)]))]));
        assert_eq!(nested, [("Color".into(), "enum".into(), 0), ("    Red".into(), "enum member".into(), 1), ("f".into(), "function".into(), 5)]);
        let flat = |name: &str, l: u32| json!({ "name": name, "kind": 12, "location": { "uri": "file:///a.c", "range": range(l) } });
        assert_eq!(list(json!([flat("b", 3), flat("a", 1)])).iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(list(json!([])).is_empty());
    }

    #[test]
    fn uris_and_positions_roundtrip() {
        let p = Path::new("/home/me/a b/ł+.rs");
        let u = file_uri(p);
        assert_eq!(u, "file:///home/me/a%20b/%C5%82%2B.rs");
        assert_eq!(uri_path(&u).as_deref(), Some(p));
        let rope = Rope::from_str("a😀b\nxy\n");
        // 😀 is one char but two UTF-16 units: `b` is char 2, unit 3.
        assert_eq!(to_char(&rope, lt::Position::new(0, 3), true), 2);
        assert_eq!(to_char(&rope, lt::Position::new(0, 2), false), 2);
        assert_eq!(to_pos(&rope, 2, true), lt::Position::new(0, 3));
        assert_eq!(to_char(&rope, lt::Position::new(1, 99), false), 6, "clamped to the line end");
        assert_eq!(to_char(&rope, lt::Position::new(9, 0), true), rope.len_chars(), "past the end");
    }

    #[test]
    fn reads_framed_messages() {
        let v = json!({ "jsonrpc": "2.0", "method": "x" });
        let mut bytes = frame(&v);
        bytes.extend(b"Content-Length: 2\r\nContent-Type: x\r\n\r\n{}");
        let mut r = BufReader::new(bytes.as_slice());
        assert_eq!(read_message(&mut r), Some(v));
        assert_eq!(read_message(&mut r), Some(json!({})));
        assert_eq!(read_message(&mut r), None);
    }

    #[test]
    fn edits_apply_against_the_original_text_and_move_the_cursor() {
        let mut b = Buffer::new("use a;\nfn f() { x }\n", None);
        let e = |l1, c1, l2, c2, t: &str| lt::TextEdit { range: lt::Range::new(lt::Position::new(l1, c1), lt::Position::new(l2, c2)), new_text: t.into() };
        // An import added above and `x` renamed: both ranges refer to the text before either.
        let cursor = apply_edits(&mut b, &[e(1, 9, 1, 10, "yy"), e(0, 0, 0, 0, "use b;\n")], false, 17);
        assert_eq!(b.rope.to_string(), "use b;\nuse a;\nfn f() { yy }\n");
        assert_eq!(cursor, 7 + 18, "after the renamed word, shifted by both edits");
        b.undo();
        assert_eq!(b.rope.to_string(), "use a;\nfn f() { x }\n", "one undo step");
    }

    #[test]
    fn hover_shows_diagnostics_first_and_covers_their_range() {
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let mut e = Editor::new(vec![Buffer::new("let x = foo(1);\n", None)], Box::new(NoClip));
        let d = Diagnostic { start: 8, end: 14, severity: 2, message: "unused\nresult".into(), raw: Value::Null };
        e.buffers[0].diagnostics = vec![d];
        e.show_hover(None, 0, 9, true, "srv".into(), false, 1);
        let h = e.lsp.hover.as_ref().expect("diagnostics alone make a hover");
        assert_eq!(h.lines, [(HoverLine::Diagnostic(2), "unused".into()), (HoverLine::Diagnostic(2), "result".into())]);
        assert_eq!(h.range, (0, 8, 14), "the word `foo` widened to the diagnostic");
        e.lsp.hover = None;
        e.show_hover(None, 0, 4, true, "srv".into(), false, 2);
        assert!(e.lsp.hover.is_none() && e.message.is_empty(), "nothing to show: silent for the mouse");
    }

    #[test]
    fn the_menu_stays_under_its_word_while_typing() {
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let mut e = Editor::new(vec![Buffer::new("a pr", None)], Box::new(NoClip));
        let key = |e: &mut Editor, k: &str| e.key(k, (k.len() == 1).then_some(k));
        key(&mut e, "A");
        let items = vec![Item { label: "print".into(), detail: String::new(), insert: "print".into(), snippet: false, edit_start: None, additional: Vec::new() }];
        e.lsp.completion = Some(Completion { buf: 0, start: 2, items, menu: Palette::new(PaletteKind::Completion, vec!["print".into()], "pr".into()), incomplete: false, local: false });
        assert_eq!(e.completion_len(), Some(2));
        key(&mut e, "i");
        assert_eq!(e.completion_len(), Some(3), "before the menu is synced");
        e.sync_lsp();
        assert_eq!(e.completion_len(), Some(3), "and after");
        e.set_sel(Sel { anchor: 1, head: 1 });
        assert_eq!(e.completion_len(), None, "left the word");
    }

    #[test]
    fn tab_in_a_parameter_accepts_then_goes_on() {
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let mut e = Editor::new(vec![Buffer::new("ini", None)], Box::new(NoClip));
        let menu = |e: &mut Editor, start: usize, typed: &str, items: &[(&str, bool)]| {
            let labels = items.iter().map(|i| i.0.to_string()).collect();
            let items = items.iter().map(|i| Item { label: i.0.into(), detail: String::new(), insert: i.0.into(), snippet: i.1, edit_start: None, additional: Vec::new() }).collect();
            e.lsp.completion = Some(Completion { buf: 0, start, items, menu: Palette::new(PaletteKind::Completion, labels, typed.into()), incomplete: false, local: false });
        };
        let key = |e: &mut Editor, k: &str| e.key(k, (k.len() == 1).then_some(k));
        key(&mut e, "A");
        menu(&mut e, 0, "ini", &[("init(${1:int w}, ${2:int h})", true)]);
        e.lsp.completion.as_mut().unwrap().items[0].additional = vec![lt::TextEdit { range: Default::default(), new_text: "use x;\n".into() }];
        key(&mut e, "tab");
        let picked = |e: &Editor| e.buf().rope.slice(e.view().sel.range()).to_string();
        assert_eq!(e.buf().rope.to_string(), "use x;\ninit(int w, int h)");
        assert_eq!(picked(&e), "int w", "selected, below the added import");
        "sc".chars().for_each(|c| key(&mut e, &c.to_string()));
        menu(&mut e, 12, "sc", &[("screen", false)]);
        key(&mut e, "tab");
        assert_eq!(e.buf().rope.to_string(), "use x;\ninit(screen, int h)", "accepted");
        menu(&mut e, 12, "screen", &[("screen", false)]);
        key(&mut e, "tab");
        assert_eq!(picked(&e), "int h", "typed in full: goes on");
        assert!(e.lsp.completion.is_none());
    }

    #[test]
    fn a_declaration_is_no_link_but_a_use_is() {
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let path = PathBuf::from("/tmp/a.rs");
        let e = Editor::new(vec![Buffer::new("let v = 1;\nv + 1;\n", Some(path.clone()))], Box::new(NoClip));
        let decl = lt::Range::new(lt::Position::new(0, 4), lt::Position::new(0, 5));
        let here = [(path, decl)];
        assert!(e.only_here(&here, 0, 4, false), "on `let v`: its own declaration");
        assert!(!e.only_here(&here, 0, 11, false), "on the use of `v`: goes to the declaration");
        assert!(!e.only_here(&[(PathBuf::from("/tmp/b.rs"), decl)], 0, 4, false), "a declaration elsewhere (a header)");
        assert!(e.only_here(&[], 0, 11, false), "no answer: nothing to follow");
    }

    #[test]
    fn inline_markdown() {
        use Inline::*;
        let s = |v: &[(Inline, &str)]| v.iter().map(|(k, t)| (*k, t.to_string())).collect::<Vec<_>>();
        assert_eq!(inline("namespace `Something`"), s(&[(Plain, "namespace "), (Code, "Something")]));
        assert_eq!(inline("a **b `c`** [d](http://x) e\\_f *const T"), s(&[(Plain, "a "), (Strong, "b "), (Code, "c"), (Plain, " d e_f *const T")]));
        assert_eq!(inline("unclosed `tick"), s(&[(Plain, "unclosed `tick")]));
        let md = lt::HoverContents::Markup(lt::MarkupContent { kind: lt::MarkupKind::Markdown, value: "### namespace `Something`\n\n```cpp\nnamespace Something {}\n```".into() });
        assert_eq!(hover_lines(md), [(HoverLine::Heading, "namespace `Something`".into()), (HoverLine::Code, "namespace Something {}".into())]);
    }

    #[test]
    fn hover_markdown_to_lines() {
        let md = lt::HoverContents::Markup(lt::MarkupContent { kind: lt::MarkupKind::Markdown, value: "\n```rust\nfn f()\n```\n\n---\n\nDoes a thing.\n\n\nMore.\n".into() });
        let lines = hover_lines(md);
        use HoverLine::*;
        assert_eq!(lines, [(Code, "fn f()".into()), (Rule, "---".into()), (Text, "Does a thing.".into()), (Text, String::new()), (Text, "More.".into())]);
    }
}
