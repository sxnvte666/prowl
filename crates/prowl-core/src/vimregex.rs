//! Vim pattern syntax on top of the `regex` crate (decision 0004). `translate` turns a Vim "magic"
//! (or `\v` very magic) pattern into `regex` syntax; `replace` expands a `:s` replacement.

use crate::fm::{DETAILS, Detail, Look, SORTS, Sort};
use regex::{Captures, Regex, RegexBuilder};

/// What an option takes (`prowl.option.set`).
#[derive(Debug, PartialEq)]
pub enum Takes {
    Flag,
    OneOf(&'static [&'static str]),
    /// Any text; an example.
    Text(&'static str),
}

/// Every option: what is here is checked, exported and completed.
pub const OPTIONS: [(&str, Takes); 15] = [
    ("build.env", Takes::Text("CXX=clang++")),
    ("cmdline.completion", Takes::Flag),
    ("debug.adapter", Takes::OneOf(&["lldb", "gdb"])),
    ("files.hidden", Takes::Flag),
    ("files.legacy", Takes::Flag),
    ("files.show", Takes::OneOf(&DETAILS)),
    ("files.sort", Takes::OneOf(&SORTS)),
    ("files.sort_reverse", Takes::Flag),
    ("regex.flavor", Takes::OneOf(&["vim", "rust"])),
    ("regex.ignorecase", Takes::Flag),
    ("regex.smartcase", Takes::Flag),
    ("startup.dashboard", Takes::Flag),
    ("status.autohide", Takes::Flag),
    ("text.colors", Takes::Flag),
    ("text.wrap", Takes::Flag),
];

/// Their values (init.lua: `prowl.option.set("regex.smartcase", false)`).
#[derive(Clone, Debug, PartialEq)]
pub struct Opts {
    /// `regex.flavor = "rust"`: patterns go to the engine untouched.
    pub rust: bool,
    pub ignorecase: bool,
    pub smartcase: bool,
    /// `cmdline.completion`: the `:` line lists what Tab completes.
    pub cmdline_completion: bool,
    /// `text.wrap`: long lines continue on the next rows.
    pub text_wrap: bool,
    /// `status.autohide`: the pill with a new mode hides after a while (else it stays with the mode).
    pub status_autohide: bool,
    /// `text.colors`: color literals (`#rrggbb`, `rgba(…)`) shown on their own color.
    pub text_colors: bool,
    /// `startup.dashboard`: the start page when Prowl starts without files (else an empty buffer).
    pub startup_dashboard: bool,
    /// `files.legacy`: the file manager with its keys and look from before yazi's (layer `files.legacy`).
    pub files_legacy: bool,
    /// `files.hidden`: the file manager opens with dotfiles shown.
    pub files_hidden: bool,
    /// `files.show`, `files.sort`, `files.sort_reverse`: what its listings show until its keys change that.
    pub files_look: Look,
    /// `build.env`: variables for the build buffer's configure, as `sh` takes them (`CXX=clang++`).
    pub build_env: String,
    /// `debug.adapter`: the adapter F5 starts (index in debug.rs's ADAPTERS).
    pub debug_adapter: usize,
}

impl Default for Opts {
    fn default() -> Self {
        Self { rust: false, ignorecase: false, smartcase: true, cmdline_completion: true, text_wrap: true, status_autohide: true, text_colors: true, startup_dashboard: true, files_legacy: false, files_hidden: false, files_look: Look::default(), build_env: String::new(), debug_adapter: 0 }
    }
}

impl Opts {
    /// The value of an option of `OPTIONS`, as `set` takes it.
    pub fn value(&self, name: &str) -> &str {
        let flag = |on| if on { "true" } else { "false" };
        match name {
            "build.env" => &self.build_env,
            "cmdline.completion" => flag(self.cmdline_completion),
            "debug.adapter" => ["lldb", "gdb"][self.debug_adapter],
            "files.hidden" => flag(self.files_hidden),
            "files.legacy" => flag(self.files_legacy),
            "files.show" => DETAILS[self.files_look.detail as usize],
            "files.sort" => SORTS[self.files_look.sort as usize],
            "files.sort_reverse" => flag(self.files_look.reverse),
            "regex.flavor" => if self.rust { "rust" } else { "vim" },
            "regex.ignorecase" => flag(self.ignorecase),
            "regex.smartcase" => flag(self.smartcase),
            "startup.dashboard" => flag(self.startup_dashboard),
            "text.colors" => flag(self.text_colors),
            "status.autohide" => flag(self.status_autohide),
            "text.wrap" => flag(self.text_wrap),
            _ => unreachable!("option {name} is not in OPTIONS"),
        }
    }

    pub fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        let Some((_, takes)) = OPTIONS.iter().find(|o| o.0 == name) else {
            return Err(format!("unknown option {name:?} (options: {})", OPTIONS.map(|o| o.0).join(", ")));
        };
        let value = if (name, value) == ("debug.adapter", "lldb-dap") { "lldb" } else { value };
        let wrong = match takes {
            Takes::Flag if !matches!(value, "true" | "false") => Some("true or false".to_string()),
            Takes::OneOf(all) if !all.contains(&value) => Some(all.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>().join(" or ")),
            _ => None,
        };
        if let Some(want) = wrong {
            return Err(format!("option {name}: expected {want}, got {value:?}"));
        }
        let on = value == "true";
        match name {
            "build.env" => {
                // Without a `NAME=` first, `sh` would run the value as a command.
                let var = value.split_once('=').map_or("", |v| v.0);
                if !value.is_empty() && (var.is_empty() || var.starts_with(|c: char| c.is_ascii_digit()) || !var.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())) {
                    return Err(format!("option build.env: expected variables like \"CXX=clang++\", got {value:?}"));
                }
                self.build_env = value.into();
            }
            "cmdline.completion" => self.cmdline_completion = on,
            "debug.adapter" => self.debug_adapter = (value == "gdb") as usize,
            "files.hidden" => self.files_hidden = on,
            "files.legacy" => self.files_legacy = on,
            "files.show" => self.files_look.detail = Detail::ALL[DETAILS.iter().position(|d| *d == value).expect("checked above")],
            "files.sort" => self.files_look.sort = Sort::ALL[SORTS.iter().position(|s| *s == value).expect("checked above")],
            "files.sort_reverse" => self.files_look.reverse = on,
            "regex.flavor" => self.rust = value == "rust",
            "regex.ignorecase" => self.ignorecase = on,
            "regex.smartcase" => self.smartcase = on,
            "startup.dashboard" => self.startup_dashboard = on,
            "text.colors" => self.text_colors = on,
            "status.autohide" => self.status_autohide = on,
            "text.wrap" => self.text_wrap = on,
            _ => unreachable!("option {name} is not in OPTIONS"),
        }
        Ok(())
    }
}

/// Chars that are operators when escaped in magic mode and bare in very magic mode.
const SPECIAL: &str = "()|+?={<>@%";

/// Vim pattern to `regex` syntax, and the case forced by `\c` (Some(true)) or `\C` (Some(false)).
pub fn translate(pat: &str) -> Result<(String, Option<bool>), String> {
    let (vm, pat) = match pat.strip_prefix("\\v") {
        Some(rest) => (true, rest),
        None => (false, pat),
    };
    let chars: Vec<char> = pat.chars().collect();
    let mut out = String::new();
    let mut case = None;
    // Where `^` is an anchor and `*` an operator: at the start of a branch.
    let mut branch_start = true;
    let mut i = 0;
    while i < chars.len() {
        let mut c = chars[i];
        i += 1;
        let escaped = c == '\\';
        if escaped {
            c = *chars.get(i).ok_or("pattern ends with a backslash")?;
            i += 1;
        }
        let was_start = std::mem::replace(&mut branch_start, false);
        if SPECIAL.contains(c) && escaped != vm {
            match c {
                '(' => {
                    out.push('(');
                    branch_start = true;
                }
                '|' => {
                    out.push('|');
                    branch_start = true;
                }
                ')' => out.push(')'),
                '+' => out.push('+'),
                '?' | '=' => out.push('?'),
                '<' => out.push_str(r"\b{start}"),
                '>' => out.push_str(r"\b{end}"),
                '{' => {
                    let close = (i..chars.len()).find(|&j| chars[j] == '}').ok_or("unclosed \\{")?;
                    let mut body: String = chars[i..close].iter().collect();
                    i = close + 1;
                    if body.ends_with('\\') {
                        body.pop(); // Vim also accepts `\{n,m\}`
                    }
                    let (lazy, body) = body.strip_prefix('-').map_or((false, body.as_str()), |b| (true, b));
                    if !body.chars().all(|c| c.is_ascii_digit() || c == ',') || body.matches(',').count() > 1 {
                        return Err(format!("bad repeat \\{{{body}}}"));
                    }
                    match body {
                        "" | "," | "0," => out.push('*'),
                        b if b.starts_with(',') => out.push_str(&format!("{{0{b}}}")),
                        b => out.push_str(&format!("{{{b}}}")),
                    }
                    if lazy {
                        out.push('?');
                    }
                }
                '@' => return Err("pattern uses lookaround, which this regex engine does not support".into()),
                _ => return Err(format!("unsupported pattern item {}{c}", if vm { "" } else { "\\" })),
            }
            continue;
        }
        if escaped {
            match c {
                '1'..='9' => return Err("pattern uses backreferences, which this regex engine does not support".into()),
                // In Vim no class crosses a line break: `\s\+$` must not eat the blank lines below.
                's' => out.push_str(r"[ \t]"),
                'S' => out.push_str(r"[^ \t\n]"),
                'D' => out.push_str(r"[^\d\n]"),
                'W' => out.push_str(r"[^\w\n]"),
                'd' | 'w' | 'n' | 't' => {
                    out.push('\\');
                    out.push(c);
                }
                'c' => case = Some(true),
                'C' => case = Some(false),
                c if c.is_alphanumeric() => return Err(format!("unsupported escape \\{c}")),
                c => out.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
            }
            continue;
        }
        match c {
            '^' if was_start => out.push('^'),
            // `$` is an anchor only at the end of a branch.
            '$' if i == chars.len() || (vm && matches!(chars[i], ')' | '|')) || (!vm && chars[i] == '\\' && matches!(chars.get(i + 1), Some(')' | '|'))) => out.push('$'),
            '*' if !was_start => out.push('*'),
            '.' => out.push('.'),
            '[' if chars[i..].contains(&']') => i = class(&chars, i, &mut out),
            // shortcut: `~` (the last substitute string) is a literal; translate it when it is missed.
            c => out.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
        }
    }
    Ok((out, case))
}

/// Copies a `[...]` class starting after the `[` and returns the index after the `]`. Chars that
/// are special inside `regex` classes but not in Vim's (`[`, `&`, `~`) are escaped.
fn class(chars: &[char], mut i: usize, out: &mut String) -> usize {
    out.push('[');
    if chars.get(i) == Some(&'^') {
        out.push_str(r"^\n"); // nor does a negated one
        i += 1;
    }
    if chars.get(i) == Some(&']') {
        out.push_str(r"\]");
        i += 1;
    }
    while let Some(&c) = chars.get(i) {
        i += 1;
        match c {
            ']' => break,
            '\\' if chars.get(i) == Some(&'s') => {
                out.push_str(r" \t");
                i += 1;
            }
            '\\' if i < chars.len() => {
                out.push('\\');
                out.push(chars[i]);
                i += 1;
            }
            '[' if chars.get(i) == Some(&':') && let Some(end) = (i..chars.len().saturating_sub(1)).find(|&j| chars[j] == ':' && chars[j + 1] == ']' && j > i) => {
                out.push('['); // [:alpha:]
                out.extend(&chars[i..end + 2]);
                i = end + 2;
            }
            '[' | '&' | '~' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(']');
    i
}

/// Compiles a typed pattern. `case`: Some(true) ignores case, Some(false) matches it (the `:s`
/// flags `i`/`I`); `\c`/`\C` beat it; otherwise the options decide, smartcase only when `smart`.
pub fn compile(pat: &str, o: &Opts, case: Option<bool>, smart: bool) -> Result<Regex, String> {
    let (re, forced) = if o.rust { (pat.to_string(), None) } else { translate(pat)? };
    let upper = || {
        let mut chars = pat.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                chars.next();
            } else if c.is_uppercase() {
                return true;
            }
        }
        false
    };
    let ignore = forced.or(case).unwrap_or(o.ignorecase && !(smart && o.smartcase && upper()));
    RegexBuilder::new(&re).multi_line(true).case_insensitive(ignore).build().map_err(|e| match e {
        regex::Error::Syntax(s) => s.lines().last().unwrap_or(&s).trim().to_string(),
        e => e.to_string(),
    })
}

/// Expands a `:s` replacement: `&` and `\0` the match, `\1`-`\9` groups, `\r` (and `\n`) a line
/// break, `\t` a tab, `\&` and `\\` literals; any other escaped char stands for itself.
pub fn replace(rep: &str, caps: &Captures, out: &mut String) {
    let mut chars = rep.chars();
    while let Some(c) = chars.next() {
        let group = |n: u32| caps.get(n as usize).map_or("", |m| m.as_str());
        match c {
            '&' => out.push_str(group(0)),
            '\\' => match chars.next() {
                Some(d @ '0'..='9') => out.push_str(group(d as u32 - '0' as u32)),
                // shortcut: Vim's `\n` inserts a NUL char, which no one wants in code; it is a line break here.
                Some('r' | 'n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(c) => out.push(c),
                None => out.push('\\'),
            },
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(p: &str) -> String {
        translate(p).unwrap().0
    }

    fn matches(p: &str, hay: &str) -> Vec<String> {
        compile(p, &Opts::default(), None, true).unwrap().find_iter(hay).map(|m| m.as_str().to_string()).collect()
    }

    #[test]
    fn magic_translation_table() {
        assert_eq!(t(r"\(a\)"), "(a)");
        assert_eq!(t("(a)"), r"\(a\)");
        assert_eq!(t(r"a\|b"), "a|b");
        assert_eq!(t(r"a\+"), "a+");
        assert_eq!(t(r"a\?b\="), "a?b?");
        assert_eq!(t("a+b?c|d{1}"), r"a\+b\?c\|d\{1\}");
        assert_eq!(t(r"a\{2,3}b\{2}c\{,4}d\{3,\}"), "a{2,3}b{2}c{0,4}d{3,}");
        assert_eq!(t(r"a\{-1,3}b\{-}"), "a{1,3}?b*?");
        assert_eq!(t("a*"), "a*");
        assert_eq!(t(r"\<x\>"), r"\b{start}x\b{end}");
        assert_eq!(t(r"a\nb\t"), r"a\nb\t");
        assert_eq!(t(r"\d\w\s\D\W\S"), r"\d\w[ \t][^\d\n][^\w\n][^ \t\n]");
        assert_eq!(translate(r"\cab").unwrap(), ("ab".into(), Some(true)));
        assert_eq!(translate(r"ab\C").unwrap(), ("ab".into(), Some(false)));
        assert_eq!(t(r"\.\*\/\[\\"), r"\.\*/\[\\");
    }

    #[test]
    fn anchors_classes_and_literal_specials() {
        assert_eq!(t("^a$"), "^a$");
        assert_eq!(t("a^b$c"), r"a\^b\$c", "^ and $ are literal inside");
        assert_eq!(t(r"\(^a$\|^b$\)"), "(^a$|^b$)");
        assert_eq!(t("*a"), r"\*a", "a leading * is literal");
        assert_eq!(t("[a-z]x[^]]"), r"[a-z]x[^\n\]]");
        assert_eq!(t("[[:alpha:]&~]"), r"[[:alpha:]\&\~]");
        assert_eq!(t("a[b"), r"a\[b", "unclosed [ is literal");
        assert_eq!(matches(r"x(1)\+", "x(1)) x(1"), ["x(1))"]);
        assert_eq!(matches("a+b", "aab a+b"), ["a+b"]);
    }

    #[test]
    fn very_magic() {
        assert_eq!(t(r"\v(a|b)+c?d=e{2,}f{-}<g>"), r"(a|b)+c?d?e{2,}f*?\b{start}g\b{end}");
        assert_eq!(t(r"\v\(\)\|\+\=\<"), r"\(\)\|\+=<");
        assert_eq!(t(r"\v^(a)$"), "^(a)$");
        assert_eq!(matches(r"\v<(foo|bar)>", "foo food bar"), ["foo", "bar"]);
    }

    #[test]
    fn unsupported_constructs_are_errors() {
        assert!(translate(r"\(a\)\1").unwrap_err().contains("backreferences"));
        assert!(translate(r"a\@=").unwrap_err().contains("lookaround"));
        assert!(translate(r"\v(a)@!").unwrap_err().contains("lookaround"));
        assert!(translate(r"\zsa").unwrap_err().contains("unsupported escape \\z"));
        assert!(translate(r"\%V").unwrap_err().contains("unsupported"));
        assert!(translate("a\\").is_err());
        assert!(translate(r"a\{x}").is_err());
        assert!(compile(r"\(a", &Opts::default(), None, true).is_err());
    }

    #[test]
    fn case_options_and_flavor() {
        let o = Opts { ignorecase: true, ..Opts::default() };
        assert!(compile("foo", &o, None, true).unwrap().is_match("FOO"));
        assert!(!compile("Foo", &o, None, true).unwrap().is_match("FOO"), "smartcase");
        assert!(compile("Foo", &o, None, false).unwrap().is_match("FOO"), "no smartcase for *");
        assert!(compile(r"Foo\c", &o, None, true).unwrap().is_match("FOO"));
        assert!(!compile(r"foo\C", &o, Some(true), true).unwrap().is_match("FOO"), "\\C beats the i flag");
        assert!(compile("foo", &Opts::default(), Some(true), true).unwrap().is_match("FOO"));
        assert!(!compile("foo", &Opts::default(), None, true).unwrap().is_match("FOO"));
        let rust = Opts { rust: true, ..Opts::default() };
        assert!(compile(r"(a)\1", &rust, None, true).is_err(), "rust flavor passes through");
        assert!(compile(r"a{2}", &rust, None, true).unwrap().is_match("aa"));
        let mut o = Opts::default();
        o.set("regex.flavor", "rust").unwrap();
        o.set("regex.ignorecase", "true").unwrap();
        assert!(o.rust && o.ignorecase);
        assert!(o.text_colors, "color literals painted by default");
        o.set("text.colors", "false").unwrap();
        assert!(!o.text_colors);
        assert!(o.startup_dashboard, "the start page is on by default");
        o.set("startup.dashboard", "false").unwrap();
        assert!(!o.startup_dashboard);
        assert!(o.set("regex.flavor", "pcre").is_err() && o.set("nope", "1").is_err());
        o.set("build.env", "CC=clang CXX='ccache clang++'").unwrap();
        assert!(o.set("build.env", "clang++").is_err() && o.build_env.starts_with("CC="));
        o.set("build.env", "").unwrap();
        assert!(o.set("debug.adapter", "lldbb").unwrap_err().contains("debug.adapter"));
        o.set("debug.adapter", "lldb-dap").unwrap();
        // Each option in the list can be set to all it takes, and read back.
        for (name, takes) in &OPTIONS {
            let all: &[&str] = match takes {
                Takes::Flag => &["true", "false"],
                Takes::OneOf(all) => all,
                Takes::Text(like) => &[like],
            };
            for v in all {
                o.set(name, v).unwrap();
                assert_eq!(o.value(name), *v, "{name}");
            }
        }
    }

    #[test]
    fn replacement_expansion() {
        let re = compile(r"\(\w\+\)=\(\w\+\)", &Opts::default(), None, true).unwrap();
        let caps = re.captures("ab=cd").unwrap();
        let mut out = String::new();
        replace(r"\2=\1 [&] \0\&\\\r\t\/", &caps, &mut out);
        assert_eq!(out, "cd=ab [ab=cd] ab=cd&\\\n\t/");
    }
}
