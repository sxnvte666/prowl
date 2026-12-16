//! Tree-sitter (spec 2, M3). Grammars are loaded at runtime from `<config>/grammars/<lang>.so`
//! (built by the `syntax.update_grammars` command); highlight queries ship in `queries/` and can be replaced by
//! `<config>/queries/<lang>/highlights.scm`. Each buffer with a known language keeps a tree that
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
use tree_sitter::{InputEdit, Language, Parser, Point, Query, Tree};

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
];

/// Grammar repositories at the commits the shipped queries were taken from.
pub const GRAMMARS: &[(&str, &str, &str)] = &[
    ("rust", "tree-sitter/tree-sitter-rust", "77a3747266f4d621d0757825e6b11edcbf991ca5"),
    ("c", "tree-sitter/tree-sitter-c", "b780e47fc780ddc8da13afa35a3f4ed5c157823d"),
    ("cpp", "tree-sitter/tree-sitter-cpp", "c009222808634c1014f82438d4883753516a2c24"),
    ("css", "tree-sitter/tree-sitter-css", "dda5cfc5722c429eaba1c910ca32c2c0c5bb1a3f"),
    ("json", "tree-sitter/tree-sitter-json", "254c42a6476413b776221e03982ac8ae159eeb72"),
    ("lua", "tree-sitter-grammars/tree-sitter-lua", "10fe0054734eec83049514ea2e718b2a56acd0c9"),
    ("nix", "nix-community/tree-sitter-nix", "527c06cdd967fd5ad89204057ce9c1b1839b7645"),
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

/// Fetches grammar `name` at its pinned commit into `cache/<name>` and builds it into
/// `<config>/grammars/<name>.so`. Needs git, a C compiler and the tree-sitter CLI. Blocks: run it on a thread.
pub fn build_grammar(name: &str, config: &Path, cache: &Path) -> Result<(), String> {
    let (_, repo, rev) = GRAMMARS.iter().find(|g| g.0 == name).ok_or(format!("unknown grammar {name}"))?;
    let (src, out) = (cache.join(name), config.join("grammars"));
    fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    if !src.join(".git").exists() {
        check(Command::new("git").args(["init", "-q"]).arg(&src))?;
        check(Command::new("git").arg("-C").arg(&src).args(["remote", "add", "origin", &format!("https://github.com/{repo}")]))?;
    }
    check(Command::new("git").arg("-C").arg(&src).args(["fetch", "-q", "--depth", "1", "origin", rev]))?;
    check(Command::new("git").arg("-C").arg(&src).args(["checkout", "-q", "--force", "FETCH_HEAD"]))?;
    let tmp = out.join(format!(".{name}.tmp.so"));
    check(Command::new("tree-sitter").arg("build").arg("-o").arg(&tmp).arg(&src))?;
    // Renamed over the old file, never written into it: a running Prowl has the old one mapped.
    fs::rename(&tmp, out.join(format!("{name}.so"))).map_err(|e| format!("{name}.so: {e}"))
}

macro_rules! q {
    ($lang:literal) => {
        include_str!(concat!("../../../queries/", $lang, "/highlights.scm"))
    };
}

/// Shipped highlight queries. C++ extends C's, which comes first so C++ patterns win.
const HIGHLIGHTS: &[(&str, &str)] = &[
    ("rust", q!("rust")),
    ("c", q!("c")),
    ("cpp", concat!(q!("c"), q!("cpp"))),
    ("css", q!("css")),
    ("json", q!("json")),
    ("lua", q!("lua")),
    ("nix", q!("nix")),
];

pub struct Lang {
    pub name: &'static str,
    pub highlights: Query,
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
    let user = dir.join("queries").join(name).join("highlights.scm");
    let src = match std::fs::read_to_string(&user) {
        Ok(s) => s,
        Err(_) => HIGHLIGHTS.iter().find(|(n, _)| *n == name).map_or("", |(_, q)| q).to_string(),
    };
    let highlights = Query::new(&language, &src).map_err(|e| format!("{name} highlights.scm: {e}"))?;
    Ok(Lang { name, highlights, language, _lib: lib })
}

pub struct Syntax {
    pub lang: Arc<Lang>,
    parser: Parser,
    pub tree: Option<Tree>,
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
        Ok(Self { lang, parser, tree: None, stale: true, generation: 0 })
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
        self.generation += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_have_queries_and_grammars() {
        for (_, lang) in EXTENSIONS {
            assert!(HIGHLIGHTS.iter().any(|(n, q)| n == lang && !q.is_empty()), "{lang}");
            assert!(GRAMMARS.iter().any(|g| g.0 == *lang), "{lang}");
        }
        assert!(build_grammar("nope", Path::new("/nonexistent"), Path::new("/nonexistent")).unwrap_err().contains("unknown"));
        let mut l = Languages { dir: Some(PathBuf::from("/nonexistent")), ..Default::default() };
        assert!(l.for_path(Path::new("x.txt")).is_none());
        assert!(l.for_path(Path::new("x.rs")).unwrap().err().unwrap().contains("syntax.update_grammars"));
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
