//! Tree-sitter (spec 2, M3). Grammars are loaded at runtime from `<config>/grammars/<lang>.so`
//! (built by the `syntax.update_grammars` command); highlight, fold, text object and indent queries
//! ship in `queries/` and can be replaced by `<config>/queries/<lang>/<kind>.scm`. Each buffer with a known language keeps a tree that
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
use tree_sitter::{InputEdit, Language, Node, Parser, Point, Query, QueryCursor, StreamingIterator, Tree};

/// File extension to language name.
const EXTENSIONS: &[(&str, &str)] = &[
    ("rs", "rust"),
    ("c", "c"),
    ("h", "c"),
    ("cpp", "cpp"),
    ("cc", "cpp"),
    ("cxx", "cpp"),
    ("hpp", "cpp"),
    ("hh", "cpp"),
    ("hxx", "cpp"),
    ("css", "css"),
    ("json", "json"),
    ("lua", "lua"),
    ("nix", "nix"),
    ("md", "markdown"),
    ("markdown", "markdown"),
];

/// Languages parsed in two layers: the second grammar parses the first's nodes of some kinds
/// (Markdown's blocks, then the `inline` text in them and in table cells: emphasis, links, code spans).
const INLINE: &[(&str, &str, &[&str])] = &[("markdown", "markdown_inline", &["inline", "pipe_table_cell"])];

/// Grammar repositories at the commits the shipped queries were taken from.
pub const GRAMMARS: &[(&str, &str, &str)] = &[
    ("rust", "tree-sitter/tree-sitter-rust", "77a3747266f4d621d0757825e6b11edcbf991ca5"),
    ("c", "tree-sitter/tree-sitter-c", "b780e47fc780ddc8da13afa35a3f4ed5c157823d"),
    ("cpp", "tree-sitter/tree-sitter-cpp", "c009222808634c1014f82438d4883753516a2c24"),
    ("css", "tree-sitter/tree-sitter-css", "dda5cfc5722c429eaba1c910ca32c2c0c5bb1a3f"),
    ("json", "tree-sitter/tree-sitter-json", "254c42a6476413b776221e03982ac8ae159eeb72"),
    ("lua", "tree-sitter-grammars/tree-sitter-lua", "10fe0054734eec83049514ea2e718b2a56acd0c9"),
    ("nix", "nix-community/tree-sitter-nix", "527c06cdd967fd5ad89204057ce9c1b1839b7645"),
    // Two grammars in one repository: `owner/repo/folder`.
    ("markdown", "tree-sitter-grammars/tree-sitter-markdown/tree-sitter-markdown", "41ff24a6c775492c543b09228aeb98d1cd2b3a0f"),
    ("markdown_inline", "tree-sitter-grammars/tree-sitter-markdown/tree-sitter-markdown-inline", "41ff24a6c775492c543b09228aeb98d1cd2b3a0f"),
];

fn check(c: &mut Command) -> Result<(), String> {
    let program = c.get_program().to_string_lossy().into_owned();
    let out = c.output().map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(format!("{program} failed: {}", err.trim().lines().last().unwrap_or("no output")))
}

/// `<config>/grammars`, made when missing, with a .gitignore that keeps the built files out of a
/// dotfiles repository. One already there is left as it is.
fn grammar_dir(config: &Path) -> Result<PathBuf, String> {
    let out = config.join("grammars");
    fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let ignore = out.join(".gitignore");
    if !ignore.exists() {
        let text = "# Added by Prowl: compiled for this machine, made again by \"Update Tree-sitter Grammars\".\n*\n";
        fs::write(&ignore, text).map_err(|e| format!("{}: {e}", ignore.display()))?;
    }
    Ok(out)
}

/// Fetches grammar `name` at its pinned commit into `cache/<name>` and builds it into
/// `<config>/grammars/<name>.so`. Needs git, a C compiler and the tree-sitter CLI. Blocks: run it on a thread.
pub fn build_grammar(name: &str, config: &Path, cache: &Path) -> Result<(), String> {
    let (_, repo, rev) = GRAMMARS.iter().find(|g| g.0 == name).ok_or(format!("unknown grammar {name}"))?;
    let (repo, folder) = match repo.match_indices('/').nth(1) {
        Some((i, _)) => (&repo[..i], &repo[i + 1..]),
        None => (*repo, ""),
    };
    let (src, out) = (cache.join(name), grammar_dir(config)?);
    if !src.join(".git").exists() {
        check(Command::new("git").args(["init", "-q"]).arg(&src))?;
        check(Command::new("git").arg("-C").arg(&src).args(["remote", "add", "origin", &format!("https://github.com/{repo}")]))?;
    }
    check(Command::new("git").arg("-C").arg(&src).args(["fetch", "-q", "--depth", "1", "origin", rev]))?;
    check(Command::new("git").arg("-C").arg(&src).args(["checkout", "-q", "--force", "FETCH_HEAD"]))?;
    let tmp = out.join(format!(".{name}.tmp.so"));
    check(Command::new("tree-sitter").arg("build").arg("-o").arg(&tmp).arg(src.join(folder)))?;
    // Renamed over the old file, never written into it: a running Prowl has the old one mapped.
    fs::rename(&tmp, out.join(format!("{name}.so"))).map_err(|e| format!("{name}.so: {e}"))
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
    lang!("css"),
    lang!("json"),
    lang!("lua"),
    lang!("nix"),
    lang!("markdown"),
    lang!("markdown_inline"),
];

pub struct Lang {
    pub name: &'static str,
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

#[derive(Default)]
pub struct Languages {
    /// The config dir: grammars and query overrides live under it.
    pub dir: Option<PathBuf>,
    loaded: HashMap<&'static str, Result<Arc<Lang>, String>>,
}

impl Languages {
    /// The language for a file, by extension: None when Prowl knows no language for it, an error
    /// when its grammar or query does not load.
    pub fn for_path(&mut self, path: &Path) -> Option<Result<Arc<Lang>, String>> {
        let ext = path.extension()?.to_str()?;
        let name = EXTENSIONS.iter().find(|(e, _)| *e == ext)?.1;
        let dir = self.dir.as_deref();
        Some(self.loaded.entry(name).or_insert_with(|| load(dir, name).map(Arc::new)).clone())
    }

    /// After grammars were built: languages that failed load again on next use. True when some
    /// were already loaded, which only a restart replaces (a loaded library cannot be swapped).
    pub fn retry_failed(&mut self) -> bool {
        self.loaded.retain(|_, l| l.is_ok());
        !self.loaded.is_empty()
    }
}

type LangFn = unsafe extern "C" fn() -> *const ();

fn load(dir: Option<&Path>, name: &'static str) -> Result<Lang, String> {
    let dir = dir.ok_or("no config dir for grammars")?;
    let so = dir.join("grammars").join(format!("{name}.so"));
    if !so.exists() {
        return Err(format!("no {name} grammar: run syntax.update_grammars"));
    }
    // Safety: the file is a tree-sitter grammar (syntax.update_grammars builds it); loading runs no
    // code beyond its static initializers, and the symbol has the signature every grammar exports.
    let lib = unsafe { libloading::Library::new(&so) }.map_err(|e| format!("{}: {e}", so.display()))?;
    let f: LangFn = *unsafe { lib.get::<LangFn>(format!("tree_sitter_{name}").as_bytes()) }.map_err(|e| format!("{}: {e}", so.display()))?;
    let language = Language::new(unsafe { tree_sitter_language::LanguageFn::from_raw(f) });
    let shipped = QUERIES.iter().find(|q| q.0 == name);
    let query = |file: &str, builtin: Option<&str>| {
        let src = std::fs::read_to_string(dir.join("queries").join(name).join(format!("{file}.scm"))).unwrap_or_else(|_| builtin.unwrap_or_default().to_string());
        Query::new(&language, &src).map_err(|e| format!("{name} {file}.scm: {e}"))
    };
    let highlights = query("highlights", shipped.map(|q| q.1))?;
    let folds = query("folds", shipped.map(|q| q.2))?;
    let textobjects = query("textobjects", shipped.map(|q| q.3))?;
    let indents = query("indents", shipped.map(|q| q.4))?;
    let inline = match INLINE.iter().find(|i| i.0 == name) {
        Some(&(_, inner, kinds)) => Some((Arc::new(load(Some(dir), inner)?), kinds)),
        None => None,
    };
    Ok(Lang { name, highlights, folds, textobjects, indents, inline, language, _lib: lib })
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
        for (_, lang) in EXTENSIONS {
            assert!(QUERIES.iter().any(|q| q.0 == *lang && !q.1.is_empty() && !q.2.is_empty() && !q.3.is_empty() && !q.4.is_empty()), "{lang}");
            assert!(GRAMMARS.iter().any(|g| g.0 == *lang), "{lang}");
        }
        assert!(build_grammar("nope", Path::new("/nonexistent"), Path::new("/nonexistent")).unwrap_err().contains("unknown"));
        let mut l = Languages { dir: Some(PathBuf::from("/nonexistent")), ..Default::default() };
        assert!(l.for_path(Path::new("x.txt")).is_none());
        assert!(l.for_path(Path::new("x.rs")).unwrap().err().unwrap().contains("syntax.update_grammars"));
    }

    #[test]
    fn built_grammars_stay_out_of_git() {
        let config = std::env::temp_dir().join(format!("prowl-grammar-dir-{}", std::process::id()));
        let ignore = grammar_dir(&config).unwrap().join(".gitignore");
        assert!(fs::read_to_string(&ignore).unwrap().ends_with("\n*\n"));
        fs::write(&ignore, "mine").unwrap();
        grammar_dir(&config).unwrap();
        assert_eq!(fs::read_to_string(&ignore).unwrap(), "mine", "the user's own is kept");
        fs::remove_dir_all(config).unwrap();
    }

    /// Every built grammar loads with the shipped queries (missing grammars are skipped).
    #[test]
    fn shipped_queries_compile() {
        let mut l = Languages { dir: std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/prowl")), ..Default::default() };
        for (ext, _) in EXTENSIONS {
            match l.for_path(Path::new(&format!("x.{ext}"))).unwrap() {
                Err(e) if !e.contains("update_grammars") => panic!("{e}"),
                _ => {}
            }
        }
    }

    /// Needs the built rust grammar; skipped when it is not built.
    #[test]
    fn highlights_a_snippet_by_line() {
        let dir = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/prowl"));
        let mut l = Languages { dir, ..Default::default() };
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
        let dir = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/prowl"));
        let mut l = Languages { dir, ..Default::default() };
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
        let dir = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/prowl"));
        let mut l = Languages { dir, ..Default::default() };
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
