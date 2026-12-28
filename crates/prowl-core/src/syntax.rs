//! Tree-sitter (spec 2, M3). Grammars are loaded at runtime from `<state>/grammars/<lang>.so`
//! (built by the `syntax.update_grammars` command); highlight, fold, text object and indent queries
//! ship in `queries/` for the built-in languages (language.rs), come from the grammar's repository
//! for init.lua's, and can be replaced by `<config>/queries/<lang>/<kind>.scm`. Each buffer with a known language keeps a tree that
//! edits shift at once and that is reparsed after the frame showing the edit (`Editor::parse_syntax`),
//! so parsing stays off the key-to-screen path.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use ropey::Rope;
use crate::language::{Spec, builtin};

use tree_sitter::{InputEdit, Language, Node, Parser, Point, Query, QueryCursor, StreamingIterator, Tree};

/// Languages parsed in two layers: the second grammar parses the first's nodes of some kinds
/// (Markdown's blocks, then the `inline` text in them and in table cells: emphasis, links, code spans).
const INLINE: &[(&str, &str, &[&str])] = &[("markdown", "markdown_inline", &["inline", "pipe_table_cell"])];

fn check(c: &mut Command) -> Result<(), String> {
    let program = c.get_program().to_string_lossy().into_owned();
    let out = c.output().map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(format!("{program} failed: {}", err.trim().lines().last().unwrap_or("no output")))
}

const KINDS: [&str; 4] = ["highlights", "folds", "textobjects", "indents"];

/// Fetches `spec`'s grammar at its pinned commit into `cache/<name>` and builds it into
/// `out/<name>.so`; the repository's queries go beside it when Prowl ships none.
/// Needs git, a C compiler and the tree-sitter CLI. Blocks: run it on a thread.
pub fn build_grammar(spec: &Spec, out: &Path, cache: &Path) -> Result<(), String> {
    let name = &spec.name;
    let (Some(repo), Some(rev)) = (&spec.grammar, &spec.commit) else { return Err(format!("{name} has no grammar")) };
    let (repo, folder) = match repo.match_indices('/').nth(1) {
        Some((i, _)) => (&repo[..i], &repo[i + 1..]),
        None => (repo.as_str(), ""),
    };
    let src = cache.join(name);
    fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    if !src.join(".git").exists() {
        check(Command::new("git").args(["init", "-q"]).arg(&src))?;
    }
    check(Command::new("git").arg("-C").arg(&src).args(["fetch", "-q", "--depth", "1", &format!("https://github.com/{repo}"), rev]))?;
    check(Command::new("git").arg("-C").arg(&src).args(["checkout", "-q", "--force", "FETCH_HEAD"]))?;
    let tmp = out.join(format!(".{name}.tmp.so"));
    check(Command::new("tree-sitter").arg("build").arg("-o").arg(&tmp).arg(src.join(folder)))?;
    // Renamed over the old file, never written into it: a running Prowl has the old one mapped.
    fs::rename(&tmp, out.join(format!("{name}.so"))).map_err(|e| format!("{name}.so: {e}"))?;
    if shipped(spec).is_none() {
        for kind in KINDS {
            let to = out.join(format!("{name}.{kind}.scm"));
            // A repository of several grammars may keep the queries at its top.
            let from = [src.join(folder), src.clone()].map(|d| d.join(format!("queries/{kind}.scm"))).into_iter().find(|f| f.exists());
            match from {
                Some(from) => fs::copy(from, &to).map(|_| ()),
                None if to.exists() => fs::remove_file(&to),
                None => Ok(()),
            }
            .map_err(|e| format!("{}: {e}", to.display()))?;
        }
    }
    Ok(())
}

macro_rules! q {
    ($lang:literal, $file:literal) => {
        include_str!(concat!("../../../queries/", $lang, "/", $file, ".scm"))
    };
}

macro_rules! lang {
    ($lang:literal) => {
        ($lang, q!($lang, "highlights"), q!($lang, "folds"), q!($lang, "textobjects"), q!($lang, "indents"))
    };
}

/// Shipped queries: (language, highlights, folds, text objects, indents). C++ extends C's, which
/// comes first so C++ patterns win.
const QUERIES: &[(&str, &str, &str, &str, &str)] = &[
    lang!("rust"),
    lang!("c"),
    (
        "cpp",
        concat!(q!("c", "highlights"), q!("cpp", "highlights")),
        concat!(q!("c", "folds"), q!("cpp", "folds")),
        concat!(q!("c", "textobjects"), q!("cpp", "textobjects")),
        concat!(q!("c", "indents"), q!("cpp", "indents")),
    ),
    lang!("lua"),
    lang!("markdown"),
    lang!("markdown_inline"),
];

/// The queries shipped for `spec`, unless init.lua gave it another grammar: they fit only their own.
fn shipped(spec: &Spec) -> Option<&'static (&'static str, &'static str, &'static str, &'static str, &'static str)> {
    let own = builtin().iter().any(|b| b.name == spec.name && b.grammar == spec.grammar);
    QUERIES.iter().find(|q| own && q.0 == spec.name)
}

pub struct Lang {
    pub name: String,
    pub highlights: Query,
    folds: Query,
    textobjects: Query,
    indents: Query,
    /// The second layer's language and the node kind it parses (`INLINE`).
    pub inline: Option<(Arc<Lang>, &'static [&'static str])>,
    language: Language,
    // Dropped last: the language and query point into it.
    _lib: libloading::Library,
}

pub struct Languages {
    /// The config dir: query overrides live under it.
    pub dir: Option<PathBuf>,
    /// The built grammars' folder, in the state dir: built for this machine, not configuration.
    pub grammars: Option<PathBuf>,
    /// init.lua's languages first, the last declared before the others, so their extensions win.
    pub specs: Vec<Arc<Spec>>,
    /// What `prowl.language.set` gave, as given.
    pub declared: Vec<Spec>,
    loaded: HashMap<String, Result<Arc<Lang>, String>>,
}

impl Default for Languages {
    fn default() -> Self {
        Self { dir: None, grammars: None, specs: builtin(), declared: Vec::new(), loaded: HashMap::new() }
    }
}

impl Languages {
    /// The built-in languages with `declared` (`prowl.language.set`) over them, each call on top of
    /// the ones before it. Returns what is wrong with those that were skipped.
    pub fn set(&mut self, declared: Vec<Spec>) -> Vec<String> {
        self.specs = builtin();
        let mut errors = Vec::new();
        for new in &declared {
            let old = self.specs.iter().position(|s| s.name == new.name);
            let spec = old.map_or_else(|| Spec::default().with(new), |i| self.specs[i].with(new));
            if old.is_none() && spec.ext.is_none() && spec.files.is_none() {
                errors.push(format!("language.set: {}: a new language needs ext, its file extensions, or files, whole file names", new.name));
            } else {
                old.map(|i| self.specs.remove(i));
                self.specs.insert(0, Arc::new(spec));
            }
        }
        self.declared = declared;
        // A missing grammar may be named differently now; a loaded one stays until a restart.
        self.loaded.retain(|_, l| l.is_ok());
        errors
    }

    /// What is known about a file's language, by its name, else by its extension.
    pub fn spec(&self, path: &Path) -> Option<&Arc<Spec>> {
        let name = path.file_name()?.to_str()?;
        if let Some(s) = self.specs.iter().find(|s| s.files.iter().flatten().any(|f| f == name)) {
            return Some(s);
        }
        let ext = path.extension()?.to_str()?;
        self.specs.iter().find(|s| s.has_ext(ext))
    }

    /// The language for a file: None when Prowl knows no grammar for it, an error when its
    /// grammar or query does not load.
    pub fn for_path(&mut self, path: &Path) -> Option<Result<Arc<Lang>, String>> {
        self.load(self.spec(path)?.clone())
    }

    /// The same for a Markdown fence's language: a name (`rust`) or an extension (`rs`).
    pub fn for_name(&mut self, name: &str) -> Option<Result<Arc<Lang>, String>> {
        let spec = self.specs.iter().find(|s| s.name == name).or_else(|| self.specs.iter().find(|s| s.has_ext(name)));
        self.load(spec?.clone())
    }

    fn load(&mut self, spec: Arc<Spec>) -> Option<Result<Arc<Lang>, String>> {
        spec.grammar.as_ref()?;
        let (config, dir, specs) = (self.dir.as_deref(), self.grammars.as_deref(), &self.specs);
        Some(self.loaded.entry(spec.name.clone()).or_insert_with(|| load(config, dir, &spec, specs).map(Arc::new)).clone())
    }

    /// After grammars were built: languages that failed load again on next use. True when some
    /// were already loaded, which only a restart replaces (a loaded library cannot be swapped).
    pub fn retry_failed(&mut self) -> bool {
        self.loaded.retain(|_, l| l.is_ok());
        !self.loaded.is_empty()
    }
}

/// The grammars this machine has built, for tests (skipped where there are none).
#[cfg(test)]
pub(crate) fn built() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state/prowl/grammars"))
}

type LangFn = unsafe extern "C" fn() -> *const ();

fn load(config: Option<&Path>, dir: Option<&Path>, spec: &Spec, specs: &[Arc<Spec>]) -> Result<Lang, String> {
    let name = &spec.name;
    let dir = dir.ok_or("no state dir for grammars")?;
    let so = dir.join(format!("{name}.so"));
    if !so.exists() {
        return Err(format!("no {name} grammar: run syntax.update_grammars"));
    }
    // Safety: the file is a tree-sitter grammar (syntax.update_grammars builds it); loading runs no
    // code beyond its static initializers, and the symbol has the signature every grammar exports.
    let lib = unsafe { libloading::Library::new(&so) }.map_err(|e| format!("{}: {e}", so.display()))?;
    let f: LangFn = *unsafe { lib.get::<LangFn>(format!("tree_sitter_{name}").as_bytes()) }.map_err(|_| format!("{}: no tree_sitter_{name} in it: name the language as its grammar does", so.display()))?;
    let language = Language::new(unsafe { tree_sitter_language::LanguageFn::from_raw(f) });
    let shipped = shipped(spec);
    let query = |file: &str, builtin: Option<&str>| {
        let own = config.and_then(|c| fs::read_to_string(c.join("queries").join(name).join(format!("{file}.scm"))).ok());
        let src = own.unwrap_or_else(|| match builtin {
            Some(q) => q.to_string(),
            None => fs::read_to_string(dir.join(format!("{name}.{file}.scm"))).unwrap_or_default(),
        });
        let mut q = Query::new(&language, &src).map_err(|e| format!("{name} {file}.scm: {e}"))?;
        // A test only Neovim knows (`#lua-match?`) would pass for every node: the pattern is left out
        // instead. Its `#not-…?` ones nearly always pass, so those patterns stay.
        for i in 0..q.pattern_count() {
            if q.general_predicates(i).iter().any(|p| p.operator.ends_with('?') && !p.operator.starts_with("not-")) {
                q.disable_pattern(i);
            }
        }
        Ok::<_, String>(q)
    };
    let highlights = query("highlights", shipped.map(|q| q.1))?;
    let folds = query("folds", shipped.map(|q| q.2))?;
    let textobjects = query("textobjects", shipped.map(|q| q.3))?;
    let indents = query("indents", shipped.map(|q| q.4))?;
    let inline = match INLINE.iter().find(|i| i.0 == name) {
        Some(&(_, inner, kinds)) => {
            let inner = specs.iter().find(|s| s.name == inner).expect("built in");
            Some((Arc::new(load(config, Some(dir), inner, specs)?), kinds))
        }
        None => None,
    };
    Ok(Lang { name: name.clone(), highlights, folds, textobjects, indents, inline, language, _lib: lib })
}

pub struct Syntax {
    pub lang: Arc<Lang>,
    parser: Parser,
    pub tree: Option<Tree>,
    /// The second layer (`Lang::inline`): its parser and tree, parsed again whole after each parse.
    inner: Option<(Parser, Option<Tree>)>,
    stale: bool,
    /// Bumped by every parse, so cached highlights know the tree changed.
    pub generation: u64,
}

/// Row and byte column of `byte`. shortcut: ropey also breaks lines at \r and U+2028, tree-sitter
/// only at \n; positions differ after such chars, byte offsets (which highlighting uses) do not.
fn point(rope: &Rope, byte: usize) -> Point {
    let line = rope.byte_to_line(byte);
    Point::new(line, byte - rope.line_to_byte(line))
}

impl Syntax {
    pub fn new(lang: Arc<Lang>) -> Result<Self, String> {
        let mut parser = Parser::new();
        parser.set_language(&lang.language).map_err(|e| format!("{} grammar: {e}", lang.name))?;
        let inner = match &lang.inline {
            Some((l, _)) => {
                let mut p = Parser::new();
                p.set_language(&l.language).map_err(|e| format!("{} grammar: {e}", l.name))?;
                Some((p, None))
            }
            None => None,
        };
        Ok(Self { lang, parser, tree: None, inner, stale: true, generation: 0 })
    }

    /// The trees to highlight with their languages: the file's, then the second layer's.
    pub fn layers(&self) -> impl Iterator<Item = (&Lang, &Tree)> {
        let inner = self.inner.as_ref().and_then(|(_, t)| Some((&*self.lang.inline.as_ref()?.0, t.as_ref()?)));
        self.tree.as_ref().map(|t| (&*self.lang, t)).into_iter().chain(inner)
    }

    /// Call before `rope` changes: chars `at..at + removed` become `inserted`.
    pub fn edit(&mut self, rope: &Rope, at: usize, removed: usize, inserted: &str) {
        self.stale = true;
        let Some(tree) = &mut self.tree else { return };
        let start_byte = rope.char_to_byte(at);
        let old_end_byte = rope.char_to_byte(at + removed);
        let start_position = point(rope, start_byte);
        let new_end_position = match inserted.rfind('\n') {
            Some(i) => Point::new(start_position.row + inserted.matches('\n').count(), inserted.len() - i - 1),
            None => Point::new(start_position.row, start_position.column + inserted.len()),
        };
        tree.edit(&InputEdit {
            start_byte,
            old_end_byte,
            new_end_byte: start_byte + inserted.len(),
            start_position,
            old_end_position: point(rope, old_end_byte),
            new_end_position,
        });
    }

    /// Fold ranges as (first, last) lines, smallest first. A node ending at the start of a line
    /// does not take that line; several captures in one match (`(use_declaration)+`) form one fold.
    pub fn folds(&self) -> Vec<(usize, usize)> {
        let Some(tree) = &self.tree else { return Vec::new() };
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(&self.lang.folds, tree.root_node(), &[] as &[u8]); // fold queries test no text
        let mut out = Vec::new();
        while let Some(m) = matches.next() {
            let (mut a, mut b) = (usize::MAX, 0);
            for c in m.captures() {
                let end = c.node.end_position();
                a = a.min(c.node.start_position().row);
                b = b.max(if end.column == 0 && end.row > 0 { end.row - 1 } else { end.row });
            }
            if b > a {
                out.push((a, b));
            }
        }
        out.sort_by_key(|&(a, b)| (b - a, a));
        out.dedup();
        out
    }

    /// The text object `name` (`function.outer`, `parameter.inner`, ...) around char `at`: the
    /// smallest one containing it, else the first one after it. Several captures of the name in one
    /// match form one object (a parameter and its comma).
    pub fn object(&self, rope: &Rope, name: &str, at: usize) -> Option<std::ops::Range<usize>> {
        let (tree, q) = (self.tree.as_ref()?, &self.lang.textobjects);
        let idx = q.capture_index_for_name(name)?;
        let at = rope.char_to_byte(at);
        let mut cursor = QueryCursor::new();
        let text = |n: Node| rope.byte_slice(n.byte_range()).chunks().map(str::as_bytes);
        let mut matches = cursor.matches(q, tree.root_node(), text);
        let (mut inside, mut after): (Option<std::ops::Range<usize>>, Option<std::ops::Range<usize>>) = (None, None);
        while let Some(m) = matches.next() {
            let Some(r) = m.captures().iter().filter(|c| c.index == idx).map(|c| c.node.byte_range()).reduce(|a, b| a.start.min(b.start)..a.end.max(b.end)) else { continue };
            if r.start <= at && at < r.end {
                if inside.as_ref().is_none_or(|i| r.len() < i.len()) {
                    inside = Some(r);
                }
            } else if r.start > at && after.as_ref().is_none_or(|a| r.start < a.start) {
                after = Some(r);
            }
        }
        inside.or(after).map(|r| rope.byte_to_char(r.start)..rope.byte_to_char(r.end))
    }

    /// The object `name` around char `at` and what is beside it in its parent, each as its lines
    /// (first, last) with the comments and attributes right above, and which one it is. Things
    /// sharing a line are one. None when nothing it could swap with a neighbour holds it.
    pub(crate) fn items_beside(&self, rope: &Rope, name: &str, at: usize) -> Option<(Vec<(usize, usize)>, usize)> {
        let r = self.object(rope, name, at)?;
        let (start, end) = (rope.char_to_byte(r.start), rope.char_to_byte(r.end));
        let mut node = self.tree.as_ref()?.root_node().descendant_for_byte_range(start, end)?;
        let leads = |n: Node| rope.byte_to_char(n.start_byte()) == crate::motion::first_non_blank(rope, n.start_position().row);
        // Out to the whole statement: `M.f = function() … end`, and what a `template <…>` line belongs to.
        let parent = loop {
            let p = node.parent()?;
            let wrapper = p.byte_range() == node.byte_range() && p.parent().is_some();
            if !wrapper && leads(node) && !matches!(p.kind(), "template_declaration" | "decorated_definition") {
                break p;
            }
            node = p;
        };
        let (mut items, mut this) = (Vec::<(usize, usize)>::new(), None);
        let mut above: Option<(usize, usize)> = None;
        for i in 0..parent.named_child_count() {
            let Some(c) = parent.named_child(i as u32) else { continue };
            let (first, end) = (c.start_position().row, c.end_position());
            let last = if end.column == 0 && end.row > first { end.row - 1 } else { end.row };
            let near = above.filter(|a| first <= a.1 + 1).map_or(first, |a| a.0);
            if c.kind().contains("comment") || c.kind() == "attribute_item" {
                if leads(c) {
                    above = Some((near, last));
                }
                continue;
            }
            above = None;
            match items.last_mut().filter(|l| near <= l.1) {
                Some(l) => l.1 = l.1.max(last),
                None => items.push((near, last)),
            }
            if c.id() == node.id() {
                this = Some(items.len() - 1);
            }
        }
        Some((items, this?))
    }

    /// Indent level (in steps) of a line at `row` whose text starts at char `at`: one step for each
    /// `@indent.begin` node around `at` that started on an earlier row (one per row). `closing`:
    /// the line's text is there, so an `@indent.branch` at `at` (`}`, `end`, `else`) takes one off.
    /// None inside `@indent.ignore`/`@indent.auto` (strings, comments) or code that does not parse:
    /// the caller keeps the indentation it has.
    pub fn indent_level(&self, rope: &Rope, at: usize, row: usize, closing: bool) -> Option<usize> {
        let (tree, q) = (self.tree.as_ref()?, &self.lang.indents);
        let p = rope.char_to_byte(at);
        // Start from the last text before `at` on its line (a `{` or `then`), else from `at`.
        let line_start = rope.line_to_byte(rope.byte_to_line(p));
        let (mut from, mut b) = (p, line_start);
        for c in rope.byte_slice(line_start..p).chars() {
            if !c.is_whitespace() {
                from = b;
            }
            b += c.len_utf8();
        }
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(from..p + 1);
        let text = |n: Node| rope.byte_slice(n.byte_range()).chunks().map(str::as_bytes);
        let mut caps = cursor.captures(q, tree.root_node(), text);
        let mut tagged = Vec::new();
        while let Some((m, i)) = caps.next() {
            let c = m.captures()[*i];
            tagged.push((c.node.id(), c.index));
        }
        let is = |n: Node, name: &str| q.capture_index_for_name(name).is_some_and(|i| tagged.contains(&(n.id(), i)));
        let (mut level, mut counted_row) = (0usize, None);
        let mut node = tree.root_node().descendant_for_byte_range(from, from);
        while let Some(n) = node {
            let inside = n.start_byte() < p && p < n.end_byte();
            if n.is_error() || (inside && (is(n, "indent.ignore") || is(n, "indent.auto"))) {
                return None;
            }
            // An unclosed node (its closer is MISSING) still contains what is typed after it.
            let open = inside || (n.start_byte() < p && n.end_byte() == p && n.child(n.child_count().saturating_sub(1)).is_some_and(|c| c.is_missing()));
            let row_of = n.start_position().row;
            if open && row_of < row && counted_row != Some(row_of) && is(n, "indent.begin") {
                level += 1;
                counted_row = Some(row_of);
            }
            node = n.parent();
        }
        if closing && let Some(first) = tree.root_node().descendant_for_byte_range(p, p + 1).filter(|n| n.start_byte() == p) {
            let mut n = Some(first);
            while let Some(x) = n.filter(|x| x.start_byte() == p) {
                if is(x, "indent.branch") {
                    return Some(level.saturating_sub(1));
                }
                n = x.parent();
            }
        }
        Some(level)
    }

    /// Whether the line starting at char `start` starts inside a string or a comment: its blanks are text.
    pub fn starts_in_text(&self, rope: &Rope, start: usize) -> bool {
        let p = rope.char_to_byte(start);
        let mut node = self.tree.as_ref().and_then(|t| t.root_node().descendant_for_byte_range(p, p));
        while let Some(n) = node {
            if n.start_byte() < p && p < n.end_byte() && (n.kind().contains("string") || n.kind().contains("comment")) {
                return true;
            }
            node = n.parent();
        }
        false
    }

    /// Reparses after edits, reusing the old tree. False when nothing changed since the last parse.
    pub fn parse(&mut self, rope: &Rope) -> bool {
        if !std::mem::take(&mut self.stale) {
            return false;
        }
        let mut read = |byte: usize, _: Point| -> &[u8] {
            if byte >= rope.len_bytes() {
                return &[];
            }
            let (chunk, start, _, _) = rope.chunk_at_byte(byte);
            &chunk.as_bytes()[byte - start..]
        };
        self.tree = self.parser.parse_with_options(&mut read, self.tree.as_ref(), None);
        if let (Some((parser, inner)), Some(tree), Some((_, kinds))) = (&mut self.inner, &self.tree, &self.lang.inline) {
            // shortcut: the second layer parses whole every time; keep its old tree (edited) if long files lag.
            let mut ranges = Vec::new();
            let mut c = tree.walk();
            'walk: loop {
                if kinds.contains(&c.node().kind()) {
                    ranges.push(c.node().range());
                } else if c.goto_first_child() {
                    continue;
                }
                while !c.goto_next_sibling() {
                    if !c.goto_parent() {
                        break 'walk;
                    }
                }
            }
            *inner = (!ranges.is_empty() && parser.set_included_ranges(&ranges).is_ok()).then(|| parser.parse_with_options(&mut read, None, None)).flatten();
        }
        self.generation += 1;
        true
    }
}

/// One line's text as runs: (byte start, byte end, highlight capture index or none).
pub type Runs = Vec<(usize, usize, Option<u32>)>;

/// A highlighted snippet (a preview): its language, for the capture names, and each line's runs.
#[derive(Clone)]
pub struct Highlighted {
    pub lang: Arc<Lang>,
    pub lines: Vec<Runs>,
}

/// Files up to this size are parsed whole for a preview, so its colors match the text view;
/// bigger ones have just the previewed lines parsed.
const PREVIEW_PARSE_MAX: u64 = 256 * 1024;

/// Highlights lines `first..first + n` of `rope` with its `tree` (an open buffer's, or a file
/// parsed for a preview): the same colors the text view gives them.
pub fn highlight_rope(lang: Arc<Lang>, tree: &Tree, rope: &Rope, first: usize, n: usize) -> Highlighted {
    let last = (first + n).min(rope.len_lines());
    let first = first.min(last);
    let (sb, eb) = (rope.line_to_byte(first), rope.line_to_byte(last));
    // Per byte: the capture index colouring it; later patterns win, as in the text view.
    let mut by_byte: Vec<Option<u32>> = vec![None; eb - sb];
    let mut qc = QueryCursor::new();
    qc.set_byte_range(sb..eb);
    let text = |n: Node| rope.byte_slice(n.byte_range()).chunks().map(str::as_bytes);
    let mut caps = qc.captures(&lang.highlights, tree.root_node(), text);
    while let Some((m, i)) = caps.next() {
        let c = m.captures()[*i];
        let r = c.node.byte_range();
        let (s, e) = (r.start.max(sb), r.end.min(eb));
        if s < e {
            by_byte[s - sb..e - sb].fill(Some(c.index));
        }
    }
    let lines = (first..last)
        .map(|l| {
            let ls = rope.line_to_byte(l) - sb;
            let line = rope.line(l);
            // Line breaks are one byte per char (\n, \r).
            let len = line.len_bytes() - (line.len_chars() - crate::motion::line_len(rope, l));
            let mut runs: Runs = Vec::new();
            for (b, cap) in by_byte[ls..ls + len].iter().enumerate() {
                match runs.last_mut() {
                    Some(r) if r.2 == *cap => r.1 = b + 1,
                    _ => runs.push((b, b + 1, *cap)),
                }
            }
            runs
        })
        .collect();
    Highlighted { lang, lines }
}

fn parse_str(lang: &Lang, text: &str) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(&lang.language).ok()?;
    parser.parse(text, None)
}

/// Highlights `lines` parsed on their own (a preview of a big file): a snippet cut from the
/// middle of a file may parse a little wrong at its edges.
pub fn highlight_lines(lang: Arc<Lang>, lines: &[String]) -> Highlighted {
    let text = lines.join("\n");
    match parse_str(&lang, &text) {
        Some(tree) => highlight_rope(lang, &tree, &Rope::from_str(&text), 0, lines.len()),
        None => Highlighted { lang, lines: Vec::new() },
    }
}

/// Lines `first..first + n` of the file at `path`, parsed whole when it is small enough
/// (`PREVIEW_PARSE_MAX`); None for a bigger or unreadable file.
pub fn highlight_file(lang: Arc<Lang>, path: &Path, first: usize, n: usize) -> Option<Highlighted> {
    if fs::metadata(path).ok()?.len() > PREVIEW_PARSE_MAX {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let tree = parse_str(&lang, &text)?;
    Some(highlight_rope(lang, &tree, &Rope::from_str(&text), first, n))
}

/// The tags in a comment's text: (byte offset, length, syntax role) for TODO, FIX (FIXME, BUG),
/// NOTE (INFO), WARN (WARNING), HACK and PERF as whole uppercase words.
pub fn comment_tags(text: &str) -> impl Iterator<Item = (usize, usize, &'static str)> + '_ {
    const TAGS: [(&str, &str); 10] = [("TODO", "comment.todo"), ("FIXME", "comment.fix"), ("FIX", "comment.fix"), ("BUG", "comment.fix"), ("NOTE", "comment.note"), ("INFO", "comment.note"), ("WARNING", "comment.warn"), ("WARN", "comment.warn"), ("HACK", "comment.hack"), ("PERF", "comment.perf")];
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let b = text.as_bytes();
    (0..b.len()).filter(move |&i| i == 0 || !word(b[i - 1])).filter_map(move |i| TAGS.iter().find(|t| b[i..].starts_with(t.0.as_bytes()) && !b.get(i + t.0.len()).is_some_and(|&c| word(c))).map(|t| (i, t.0.len(), t.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_tags_are_whole_words() {
        let tags: Vec<_> = comment_tags("// TODO: x FIXME(me) NOTES XTODO PERF").collect();
        assert_eq!(tags, [(3, 4, "comment.todo"), (11, 5, "comment.fix"), (33, 4, "comment.perf")]);
    }

    #[test]
    fn extensions_have_queries_and_grammars() {
        for s in builtin().iter().filter(|s| s.name != "markdown_inline") {
            assert!(shipped(s).is_some_and(|q| !q.1.is_empty() && !q.2.is_empty() && !q.3.is_empty() && !q.4.is_empty()), "{}", s.name);
            assert!(s.grammar.is_some() && s.commit.is_some() && s.ext.as_ref().is_some_and(|e| !e.is_empty()), "{}", s.name);
        }
        assert!(build_grammar(&Spec::default(), Path::new("/nonexistent"), Path::new("/nonexistent")).unwrap_err().contains("no grammar"));
        let mut l = Languages { grammars: Some(PathBuf::from("/nonexistent")), ..Default::default() };
        assert!(l.for_path(Path::new("x.txt")).is_none());
        assert!(l.for_path(Path::new("x.rs")).unwrap().err().unwrap().contains("syntax.update_grammars"));
    }

    #[test]
    fn declared_languages_add_and_override() {
        let list = |l: &[&str]| Some(l.iter().map(|s| s.to_string()).collect());
        let mut l = Languages::default();
        let python = Spec { name: "python".into(), ext: list(&["py"]), server: Some("pyright-langserver --stdio".into()), ..Default::default() };
        let cpp = Spec { name: "cpp".into(), ext: list(&["cpp", "h"]), ..Default::default() };
        let off = Spec { name: "cpp".into(), server: Some(String::new()), ..Default::default() };
        let typo = Spec { name: "pyton".into(), ..Default::default() };
        let errors = l.set(vec![python, cpp, off, typo]);
        assert!(errors.len() == 1 && errors[0].contains("pyton"), "{errors:?}");
        assert!(l.for_path(Path::new("x.py")).is_none(), "a server alone is fine: no grammar to miss");
        let (program, args) = l.spec(Path::new("x.py")).unwrap().command().unwrap();
        assert_eq!((program, args.collect::<Vec<_>>()), ("pyright-langserver", vec!["--stdio"]));
        let h = l.spec(Path::new("x.h")).unwrap();
        assert_eq!(h.name, "cpp", "init.lua's extensions win");
        assert!(h.command().is_none(), "the second call is on top of the first");
        assert_eq!(h.grammar, builtin()[2].grammar, "what is not given stays");
        assert!(l.spec(Path::new("x.cc")).is_none(), "a list is replaced whole");
        let sh = Spec { name: "sh".into(), files: list(&[".zshrc", "x.cpp"]), ..Default::default() };
        let txt = Spec { name: "txt".into(), ext: list(&["cpp", "zshrc"]), ..Default::default() };
        assert!(l.set(vec![sh, txt]).is_empty(), "files alone is enough");
        assert_eq!(l.spec(Path::new("/home/me/.zshrc")).unwrap().name, "sh");
        assert_eq!(l.spec(Path::new("x.cpp")).unwrap().name, "sh", "a name wins over an extension");
        assert_eq!(l.spec(Path::new("y.cpp")).unwrap().name, "txt");
        assert!(l.spec(Path::new("zshrc")).is_none(), "the whole name");
        l.set(Vec::new());
        assert_eq!(l.spec(Path::new("x.h")).unwrap().name, "c");
    }

    /// Every built grammar loads with the shipped queries (missing grammars are skipped).
    #[test]
    fn shipped_queries_compile() {
        let mut l = Languages { grammars: built(), ..Default::default() };
        for s in builtin() {
            match l.for_name(&s.name).unwrap() {
                Err(e) if !e.contains("update_grammars") => panic!("{e}"),
                _ => {}
            }
        }
    }

    /// Needs the built rust grammar; skipped when it is not built.
    #[test]
    fn highlights_a_snippet_by_line() {
        let mut l = Languages { grammars: built(), ..Default::default() };
        let Some(Ok(lang)) = l.for_path(Path::new("a.rs")) else { return eprintln!("rust grammar not built, skipped") };
        let h = highlight_lines(lang.clone(), &["fn f() {".into(), "    1".into(), "}".into()]);
        let name = |line: usize, byte: usize| h.lines[line].iter().find(|r| r.0 <= byte && byte < r.1).and_then(|r| r.2).map(|i| h.lang.highlights.capture_names()[i as usize]);
        assert_eq!(name(0, 0), Some("keyword"));
        assert!(name(1, 4).is_some_and(|n| n.starts_with("constant") || n.starts_with("number")), "{:?}", name(1, 4));
        assert_eq!(h.lines[1].first().map(|r| (r.0, r.1)), Some((0, 4)), "runs cover the line from its start");
        assert_eq!(h.lines[2].last().map(|r| r.1), Some(1));
        // A string opened above the previewed lines colors them as string, as the text view does.
        let rope = Rope::from_str("let s = \"a\nb\nc\";\n");
        let mut s = Syntax::new(lang).unwrap();
        s.parse(&rope);
        let h = highlight_rope(s.lang.clone(), s.tree.as_ref().unwrap(), &rope, 1, 1);
        assert_eq!(h.lines.len(), 1);
        assert_eq!(h.lines[0].iter().map(|r| r.2.map(|i| h.lang.highlights.capture_names()[i as usize])).collect::<Vec<_>>(), [Some("string")]);
    }

    /// Markdown parses in two layers: blocks, then the inline text. Needs both grammars built.
    #[test]
    fn markdown_inline_layer() {
        let mut l = Languages { grammars: built(), ..Default::default() };
        let Some(Ok(lang)) = l.for_path(Path::new("a.md")) else { return eprintln!("markdown grammars not built, skipped") };
        let rope = Rope::from_str("# Title\n\nSome **bold** and `code`.\n\n| a | *b* |\n|---|---|\n");
        let mut s = Syntax::new(lang).unwrap();
        s.parse(&rope);
        let caps = |at: usize| -> Vec<String> {
            let mut out = Vec::new();
            for (lang, tree) in s.layers() {
                let mut c = QueryCursor::new();
                let text = |n: Node| rope.byte_slice(n.byte_range()).chunks().map(str::as_bytes);
                let mut caps = c.captures(&lang.highlights, tree.root_node(), text);
                while let Some((m, i)) = caps.next() {
                    let cap = m.captures()[*i];
                    if cap.node.byte_range().contains(&at) {
                        out.push(lang.highlights.capture_names()[cap.index as usize].to_string());
                    }
                }
            }
            out
        };
        assert!(caps(3).contains(&"markup.heading".to_string()), "{:?}", caps(3));
        assert!(caps(16).contains(&"markup.strong".to_string()), "{:?}", caps(16));
        assert!(caps(27).contains(&"markup.raw".to_string()), "{:?}", caps(27));
        assert!(caps(43).contains(&"markup.italic".to_string()), "a table cell's inline text: {:?}", caps(43));
    }

    /// Needs the built rust grammar; skipped when it is not built.
    #[test]
    fn incremental_parse_matches_a_fresh_one() {
        let mut l = Languages { grammars: built(), ..Default::default() };
        let Some(Ok(lang)) = l.for_path(Path::new("a.rs")) else { return eprintln!("rust grammar not built, skipped") };
        let mut rope = Rope::from_str("fn main() {\n    let x = 1;\n}\n");
        let mut s = Syntax::new(lang.clone()).unwrap();
        s.parse(&rope);
        for (at, removed, text) in [(20, 1, "\"two\nlines\""), (0, 2, "pub fn"), (5, 0, "é")] {
            s.edit(&rope, at, removed, text);
            rope.remove(at..at + removed);
            rope.insert(at, text);
            s.parse(&rope);
        }
        let mut fresh = Syntax::new(lang).unwrap();
        fresh.parse(&rope);
        assert_eq!(s.tree.unwrap().root_node().to_sexp(), fresh.tree.unwrap().root_node().to_sexp());
    }
}
