//! `gc`: comments lines out, and back in.

use std::path::Path;

use crate::{buffer::Sel, editor::Editor, motion::line_len};

/// Comment markers by file name or extension, for languages without a `comment` of their own.
const MARKERS: [(&str, &[&str]); 9] = [
    ("//", &["rs", "c", "h", "cpp", "cc", "cxx", "hpp", "hh", "hxx", "js", "jsx", "mjs", "ts", "tsx", "go", "java", "kt", "cs", "swift", "zig", "dart", "scala", "php", "qml", "glsl", "vert", "frag", "wgsl", "scss", "jsonc"]),
    ("#", &["sh", "bash", "zsh", "fish", "py", "pyi", "rb", "pl", "toml", "yaml", "yml", "nix", "cmake", "conf", "r", "jl", "ex", "exs", "mk", "Makefile", "makefile", "CMakeLists.txt", "meson.build", "meson.options", "meson_options.txt", "Dockerfile", "PKGBUILD", ".gitignore", ".gitmodules", ".zshrc", ".zprofile", ".zshenv", ".bashrc", ".bash_profile", ".profile"]),
    ("--", &["lua", "sql", "hs", "elm"]),
    ("<!-- -->", &["md", "markdown", "html", "htm", "xml", "svg"]),
    ("/* */", &["css"]),
    (";;", &["el", "lisp", "scm", "clj"]),
    (";", &["ini", "asm"]),
    ("%", &["tex"]),
    ("\"", &["vim"]),
];

fn marker(path: &Path) -> Option<&'static str> {
    let of = |key: &str| MARKERS.iter().find(|m| m.1.contains(&key)).map(|m| m.0);
    of(path.file_name()?.to_str()?).or_else(|| of(path.extension()?.to_str()?))
}

/// What a line's text is past `open` (and one space) and before `close`, when it is commented out.
/// A doc comment (`///`, `//!`, `---`) is text of its own: it gets a marker more, not one less.
fn inside<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(open)?;
    if close.is_empty() {
        return (!rest.starts_with([open.chars().next_back()?, '!'])).then(|| rest.strip_prefix(' ').unwrap_or(rest));
    }
    let rest = rest.trim_end().strip_suffix(close)?;
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    Some(rest.strip_suffix(' ').unwrap_or(rest))
}

/// `lines` with `marker` (`//`, or `/* */` around) put before each at the least indented one's
/// column, or taken away when all have it. Blank lines stay, unless there is nothing else.
// shortcut: a `/* */` already inside a line ends the new one early; escape it when that bites.
fn toggle(lines: &[&str], marker: &str) -> Vec<String> {
    let (open, close) = marker.split_once(' ').unwrap_or((marker, ""));
    let blank = |l: &str| l.trim().is_empty();
    let only_blank = lines.iter().all(|l| blank(l));
    let start = |l: &str| l.len() - l.trim_start().len();
    let bare = |l: &str| inside(&l[start(l)..], open, close).map(|t| format!("{}{t}", &l[..start(l)]));
    if !only_blank && let Some(out) = lines.iter().map(|l| if blank(l) { Some(l.to_string()) } else { bare(l) }).collect() {
        return out;
    }
    let at = lines.iter().filter(|l| only_blank || !blank(l)).map(|l| start(l)).min().unwrap_or(0);
    let end = if close.is_empty() { String::new() } else { format!(" {close}") };
    lines.iter().map(|l| match blank(l) {
        true if only_blank => format!("{}{open}{end}", &l[..at]),
        true => l.to_string(),
        false => format!("{}{open} {}{end}", &l[..at], &l[at..]),
    }).collect()
}

impl Editor {
    /// Toggles the comments of lines `first..=last`, the cursor staying on its char.
    pub(crate) fn comment_lines(&mut self, first: usize, last: usize) {
        let b = self.buf();
        let own = b.path.as_deref().and_then(|p| self.languages.spec(p)?.comment.clone());
        let Some(marker) = own.or_else(|| marker(b.path.as_deref()?).map(String::from)).filter(|m| !m.trim().is_empty()) else {
            let head = self.view().sel.head;
            self.set_sel(Sel::at(head)); // out of a Visual selection all the same
            return self.message = "no comment marker known for this file: give its language a `comment` in init.lua".into();
        };
        let rope = &b.rope;
        let (from, to) = (rope.line_to_char(first), rope.line_to_char(last) + line_len(rope, last));
        let text = rope.slice(from..to).to_string();
        let lines: Vec<&str> = text.split('\n').collect();
        let new = toggle(&lines, marker.trim());
        // The cursor: as far from its line's end as before, when it was past the indentation.
        let head = self.view().sel.head.clamp(from, to);
        let line = rope.char_to_line(head) - first;
        let col = head - rope.line_to_char(first + line);
        let (old, now) = (lines[line], &new[line]);
        let close = marker.trim().split_once(' ').map_or(0, |m| m.1.chars().count() + 1);
        let (was, is) = (old.chars().count(), now.chars().count());
        let shift = match is >= was {
            true => is - was - close.min(is - was),
            false => was - is - close.min(was - is),
        };
        let edge = old.chars().zip(now.chars()).take_while(|(a, b)| a == b).count();
        let col = if col < edge { col } else if is >= was { col + shift } else { col.saturating_sub(shift).max(edge) };
        let cursor = from + new[..line].iter().map(|l| l.chars().count() + 1).sum::<usize>() + col.min(is);
        let bi = self.view().buf;
        self.buffers[bi].seal();
        self.edit_at(from..to, &new.join("\n"), cursor, None);
        self.clamp_cursor();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;

    #[test]
    fn toggles_lines() {
        let there = |lines: &[&str], m: &str, want: &[&str]| {
            assert_eq!(toggle(lines, m), want);
            assert_eq!(toggle(want, m), lines, "and back");
        };
        there(&["    a", "", "  b"], "//", &["  //   a", "", "  // b"]);
        there(&["/// doc", "//! doc"], "//", &["// /// doc", "// //! doc"]);
        there(&["// a", "b"], "//", &["// // a", "// b"]);
        there(&["\ta { }"], "/* */", &["\t/* a { } */"]);
        there(&["# Żółw"], "<!-- -->", &["<!-- # Żółw -->"]);
        assert_eq!(toggle(&["//a", " //"], "//"), ["a", " "], "without the space too");
        assert_eq!(toggle(&["  "], "//"), ["  //"], "a blank line alone gets one");
        assert_eq!(marker(Path::new("x/CMakeLists.txt")), Some("#"));
        assert_eq!(marker(Path::new("notes.txt")), None);
    }

    struct NoClip;
    impl crate::editor::Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    #[test]
    fn gc_by_keys() {
        let start = "fn f() {\n    one();\n    two();\n\n    three();\n}\n";
        let mut e = Editor::new(vec![Buffer::new(start, Some("/nonexistent/a.rs".into()))], Box::new(NoClip));
        let keys = |e: &mut Editor, ks: &str| ks.split(' ').for_each(|k| e.key(k, (k.len() == 1).then_some(k)));
        let text = |e: &Editor| e.buf().rope.to_string();
        let under = |e: &Editor| e.buf().rope.char(e.view().sel.head);
        keys(&mut e, "j w w g c c");
        let one = start.replace("one", "// one");
        assert_eq!((text(&e), under(&e)), (one.clone(), '('), "the cursor stays on its char");
        keys(&mut e, "g c c");
        assert_eq!((text(&e).as_str(), under(&e)), (start, '('));
        keys(&mut e, "j . u");
        assert_eq!(text(&e), start, "`.` repeats it, one undo takes it back");
        keys(&mut e, "k g c j");
        let two = one.replace("two", "// two");
        assert_eq!(text(&e), two, "over a motion");
        keys(&mut e, "2 g c c");
        assert_eq!(text(&e), start, "with a count");
        keys(&mut e, "V j j j g c");
        assert_eq!(text(&e), two.replace("three", "// three"), "a selection, its blank line left alone");
        assert_eq!(e.vim.mode, crate::modal::Mode::Normal);
        keys(&mut e, "u g c i { u");
        assert_eq!(text(&e), start, "a text object");
        keys(&mut e, "x p g c d");
        assert!(e.idle(), "another operator cancels");

        let mut e = Editor::new(vec![Buffer::new("a\n", Some("/nonexistent/a.txt".into()))], Box::new(NoClip));
        keys(&mut e, "g c c");
        assert!(text(&e) == "a\n" && e.message.contains("no comment marker"));
        e.languages.set(vec![crate::language::Spec { name: "txt".into(), ext: Some(vec!["txt".into()]), comment: Some("%".into()), ..Default::default() }]);
        keys(&mut e, "g c c");
        assert_eq!(text(&e), "% a\n", "init.lua's marker");
    }
}
