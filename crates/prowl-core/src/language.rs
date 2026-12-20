//! What Prowl knows about a language (M8, decision 0012): its file extensions, its tree-sitter
//! grammar and its language server. The built-in ones are here; init.lua adds more, or changes
//! fields of these, with `prowl.language.set`.

use std::sync::Arc;

use serde_json::{Value, json};

/// Fields that are None are not set; `Languages::set` fills them from the built-in language.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spec {
    /// Also the grammar's own name: its library exports `tree_sitter_<name>`.
    pub name: String,
    pub ext: Option<Vec<String>>,
    /// Whole file names, for files the extension does not tell (`.zshrc`, `Makefile`).
    pub files: Option<Vec<String>>,
    /// GitHub repository, `owner/repo`, or `owner/repo/folder` when it holds several grammars.
    pub grammar: Option<String>,
    pub commit: Option<String>,
    /// The server's command line; empty: none.
    pub server: Option<String>,
    /// What `gc` puts before a line (`//`), or around it (`/* */`). None: by the file (comment.rs).
    pub comment: Option<String>,
    /// LSP language id, when it is not the name.
    pub id: Option<String>,
    /// Project root markers; the first one found in some ancestor wins. None: `.git`.
    pub root: Option<Vec<String>>,
    /// The server's initializationOptions.
    pub options: Option<Value>,
}

/// The fields `prowl.language.set` takes, and the kind of each (`list`: of strings).
pub const FIELDS: [(&str, &str); 9] = [("ext", "list"), ("files", "list"), ("grammar", "string"), ("commit", "string"), ("server", "string"), ("comment", "string"), ("root", "list"), ("id", "string"), ("options", "table")];

impl Spec {
    /// This one with `new`'s fields in place of its own.
    pub fn with(&self, new: &Spec) -> Spec {
        let new = new.clone();
        Spec {
            name: new.name,
            ext: new.ext.or_else(|| self.ext.clone()),
            files: new.files.or_else(|| self.files.clone()),
            grammar: new.grammar.or_else(|| self.grammar.clone()),
            commit: new.commit.or_else(|| self.commit.clone()),
            server: new.server.or_else(|| self.server.clone()),
            comment: new.comment.or_else(|| self.comment.clone()),
            id: new.id.or_else(|| self.id.clone()),
            root: new.root.or_else(|| self.root.clone()),
            options: new.options.or_else(|| self.options.clone()),
        }
    }

    pub fn has_ext(&self, ext: &str) -> bool {
        self.ext.iter().flatten().any(|e| e == ext)
    }

    /// The server's program and arguments.
    /// shortcut: split at spaces, no quoting; take a list too if an argument ever needs a space.
    pub fn command(&self) -> Option<(&str, impl Iterator<Item = &str>)> {
        let mut words = self.server.as_deref()?.split_whitespace();
        Some((words.next()?, words))
    }

    /// The server's program, for messages.
    pub fn program(&self) -> &str {
        self.command().map_or("", |c| c.0)
    }
}

/// clangd's, for C and C++.
pub fn clangd_options() -> Value {
    json!({ "fallbackFlags": ["-std=c++23"] })
}

/// The built-in languages, grammars at the commits the shipped queries were taken from.
pub fn builtin() -> Vec<Arc<Spec>> {
    let spec = |name: &str, ext: &[&str], grammar: &str, commit: &str, server: &str, root: &[&str], options: Option<Value>| {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        let server = Some(server.to_string()).filter(|s| !s.is_empty());
        Arc::new(Spec { name: name.into(), ext: Some(list(ext)), files: None, grammar: Some(grammar.into()), commit: Some(commit.into()), server, comment: None, id: None, root: Some(list(root)), options })
    };
    const CLANGD: &str = "clangd --background-index --clang-tidy --header-insertion=iwyu --completion-style=detailed";
    const C_ROOT: &[&str] = &["compile_commands.json", "compile_flags.txt", ".git"];
    const MARKDOWN: &str = "41ff24a6c775492c543b09228aeb98d1cd2b3a0f";
    vec![
        spec("rust", &["rs"], "tree-sitter/tree-sitter-rust", "77a3747266f4d621d0757825e6b11edcbf991ca5", "rust-analyzer", &["Cargo.lock", "Cargo.toml", ".git"], Some(json!({ "check": { "command": "clippy" } }))),
        spec("c", &["c", "h"], "tree-sitter/tree-sitter-c", "b780e47fc780ddc8da13afa35a3f4ed5c157823d", CLANGD, C_ROOT, Some(clangd_options())),
        spec("cpp", &["cpp", "cc", "cxx", "hpp", "hh", "hxx"], "tree-sitter/tree-sitter-cpp", "c009222808634c1014f82438d4883753516a2c24", CLANGD, C_ROOT, Some(clangd_options())),
        spec("lua", &["lua"], "tree-sitter-grammars/tree-sitter-lua", "10fe0054734eec83049514ea2e718b2a56acd0c9", "lua-language-server", &[".luarc.json", ".git"], Some(json!({ "Lua": { "completion": { "callSnippet": "Replace" }, "diagnostics": { "globals": ["prowl"] } } }))),
        spec("markdown", &["md", "markdown"], "tree-sitter-grammars/tree-sitter-markdown/tree-sitter-markdown", MARKDOWN, "marksman server", &[".marksman.toml", ".git"], None),
        // Markdown's second layer (`INLINE` in syntax.rs): no files of its own.
        spec("markdown_inline", &[], "tree-sitter-grammars/tree-sitter-markdown/tree-sitter-markdown-inline", MARKDOWN, "", &[], None),
    ]
}
