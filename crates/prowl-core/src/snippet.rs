//! Snippets (decision 0013): an accepted completion with placeholders (a call's parameters) to
//! fill in one by one, in the LSP's snippet syntax.

use crate::buffer::{Sel, Splice};
use crate::editor::Editor;

/// The placeholders being filled in.
#[derive(Debug)]
pub struct Snippet {
    /// As char ranges, in the order Tab visits them; the last is where the cursor ends up.
    stops: Vec<(usize, usize)>,
    /// The one being typed in.
    at: usize,
}

impl Snippet {
    /// The placeholders still to fill in, the current one first.
    pub fn left(&self) -> &[(usize, usize)] {
        &self.stops[self.at..]
    }

    /// Moves the placeholders with an edit. False when it deleted the current one.
    pub(crate) fn splice(&mut self, e: &Splice) -> bool {
        let (from, to, insert) = (e.at, e.at + e.n, e.n == 0);
        let mut at = Some(self.at);
        let mut i = 0;
        self.stops.retain_mut(|(s, end)| {
            let gone = if s == end { from < *s && *s < to } else { from <= *s && *end <= to && (from, to) != (*s, *end) };
            if gone {
                at = at.filter(|&a| a != i).map(|a| if i < a { a - 1 } else { a });
            } else {
                // Text typed at an edge belongs to the current one: those before it stay, those after it move.
                if !(insert && *s == from && i <= self.at) {
                    *s = e.char(*s);
                }
                if !(insert && *end == from && i < self.at) {
                    *end = e.char(*end);
                }
            }
            i += 1;
            !gone
        });
        self.at = at.unwrap_or(0);
        at.is_some()
    }
}

/// Parses the LSP's snippet syntax: the plain text, and its placeholders as char ranges in the order
/// to visit them, the last one where the cursor ends up (`$0`, else the end).
/// shortcut: a number used twice is a placeholder only the first time, and variables are left out; mirror and fill them if a server sends them.
fn parse(src: &str) -> (String, Vec<(usize, usize)>) {
    let mut p = Parser { src: src.chars().collect(), i: 0, out: Vec::new(), stops: Vec::new() };
    p.run(false);
    p.stops.sort_by_key(|s| (s.0.wrapping_sub(1), s.1)); // 0 comes last
    p.stops.dedup_by_key(|s| s.0);
    if p.stops.last().is_none_or(|s| s.0 != 0) {
        p.stops.push((0, p.out.len(), p.out.len()));
    }
    (p.out.into_iter().collect(), p.stops.into_iter().map(|s| (s.1, s.2)).collect())
}

struct Parser {
    src: Vec<char>,
    i: usize,
    out: Vec<char>,
    /// Number, start, end.
    stops: Vec<(u32, usize, usize)>,
}

impl Parser {
    fn eat(&mut self, c: char) -> bool {
        let yes = self.src.get(self.i) == Some(&c);
        self.i += yes as usize;
        yes
    }

    /// Up to the end, or inside a placeholder past its `}`.
    fn run(&mut self, inside: bool) {
        while let Some(&c) = self.src.get(self.i) {
            self.i += 1;
            match c {
                '}' if inside => return,
                '\\' => {
                    let escaped = self.src.get(self.i).copied().filter(|c| "\\$}".contains(*c));
                    self.i += escaped.is_some() as usize;
                    self.out.push(escaped.unwrap_or(c));
                }
                '$' => self.placeholder(),
                c => self.out.push(c),
            }
        }
    }

    /// After a `$`: `1`, `{1}`, `{1:text}`, `{1|one,two|}`, or a variable's name in place of the number.
    fn placeholder(&mut self) {
        let from = self.i;
        let brace = self.eat('{');
        let name: String = self.src[self.i..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == '_').collect();
        if name.is_empty() {
            self.i = from;
            return self.out.push('$');
        }
        self.i += name.len();
        let start = self.out.len();
        if brace {
            if self.eat(':') {
                self.run(true);
            } else {
                let choice = self.eat('|');
                let rest: String = self.src[self.i..].iter().take_while(|c| **c != '}').collect();
                self.i = (self.i + rest.chars().count() + 1).min(self.src.len());
                if choice {
                    self.out.extend(rest.split([',', '|']).next().unwrap_or_default().chars());
                }
            }
        }
        if let Ok(n) = name.parse() {
            self.stops.push((n, start, self.out.len()));
        }
    }
}

impl Editor {
    /// Replaces `start..head` with a snippet and selects its first placeholder. Accepted inside a
    /// placeholder, its own come before the ones left there.
    pub(crate) fn insert_snippet(&mut self, start: usize, head: usize, src: &str) {
        let rope = &self.buf().rope;
        let base: String = rope.line(rope.char_to_line(start)).chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let src = if base.contains('\t') { src.into() } else { src.replace('\t', "    ") };
        let (text, mut stops) = parse(&src.replace('\n', &format!("\n{base}")));
        let end = start + text.chars().count();
        for s in &mut stops {
            *s = (s.0 + start, s.1 + start);
        }
        let first = stops[0];
        let inside = self.buf().snippet.as_ref().is_some_and(|s| s.left()[0].0 <= start && head <= s.left()[0].1);
        self.edit_at(start..head, &text, end, Some(crate::buffer::Group::Typing));
        let bi = self.view().buf;
        match &mut self.buffers[bi].snippet {
            Some(s) if inside => {
                if stops.last() == Some(&(end, end)) {
                    stops.pop(); // from its last placeholder straight to the outer one's next
                }
                if !stops.is_empty() {
                    s.stops.splice(s.at + 1..s.at + 1, stops);
                    s.at += 1;
                }
            }
            s if stops.len() > 1 => *s = Some(Snippet { stops, at: 0 }),
            _ => {}
        }
        self.set_sel(Sel { anchor: first.0, head: first.1 });
        self.complete_placeholder();
    }

    /// Selects the next or previous placeholder; the last one ends the snippet.
    fn snippet_jump(&mut self, next: bool) {
        let bi = self.view().buf;
        let b = &mut self.buffers[bi];
        let Some(s) = &mut b.snippet else { return };
        s.at = if next { (s.at + 1).min(s.stops.len() - 1) } else { s.at.saturating_sub(1) };
        let (anchor, head) = s.stops[s.at];
        if next && s.at + 1 == s.stops.len() {
            b.snippet = None;
        }
        b.seal();
        self.lsp.close_completion();
        self.views[self.focus].want_col = None;
        self.set_sel(Sel { anchor, head });
        self.complete_placeholder();
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    m.insert("snippet.next", |e| e.snippet_jump(true));
    m.insert("snippet.prev", |e| e.snippet_jump(false));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;

    struct NoClip;
    impl crate::editor::Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    const INIT: &str = "InitWindow(${1:int width}, ${2:int height})";

    fn editor(text: &str) -> Editor {
        let mut e = Editor::new(vec![Buffer::new(text, None)], Box::new(NoClip));
        e.key("i", Some("i"));
        e
    }

    fn typed(e: &mut Editor, keys: &str) {
        for c in keys.chars() {
            e.key(&c.to_string(), Some(&c.to_string()));
        }
    }

    /// The text with the selection in `[]`.
    fn shown(e: &Editor) -> String {
        let r = e.view().sel.range();
        let rope = &e.buf().rope;
        format!("{}[{}]{}", rope.slice(..r.start), rope.slice(r.clone()), rope.slice(r.end..))
    }

    #[test]
    fn parses_the_lsp_syntax() {
        for (src, text, stops) in [
            ("f(${1:int a}, ${2:b})", "f(int a, b)", vec![(2, 7), (9, 10), (11, 11)]),
            ("f(${1:a});$0", "f(a);", vec![(2, 3), (5, 5)]),
            ("m!($0)", "m!()", vec![(3, 3)]),
            ("$2 ${1} ${3|x,y|}", "  x", vec![(1, 1), (0, 0), (2, 3), (3, 3)]),
            ("${1:a ${2:ł}} $1", "a ł ", vec![(0, 3), (2, 3), (4, 4)]),
            (r"\$x \} \\ \n $ ${", r"$x } \ \n $ ${", vec![(14, 14)]),
            ("${1:open", "open", vec![(0, 4), (4, 4)]),
            ("${TM_X:d}$TM_Y{}", "d{}", vec![(3, 3)]),
        ] {
            assert_eq!(parse(src), (text.to_string(), stops), "{src}");
        }
    }

    #[test]
    fn tab_fills_in_the_parameters() {
        let mut e = editor("");
        e.insert_snippet(0, 0, INIT);
        assert_eq!(shown(&e), "InitWindow([int width], int height)");
        typed(&mut e, "800");
        e.key("tab", None);
        assert_eq!(shown(&e), "InitWindow(800, [int height])");
        e.key("S-tab", None);
        assert_eq!(shown(&e), "InitWindow([800], int height)", "back");
        typed(&mut e, "9");
        e.key("backspace", None);
        typed(&mut e, "64");
        // Moving away does not end it.
        e.key("home", None);
        typed(&mut e, "x ");
        e.key("tab", None);
        assert_eq!(shown(&e), "x InitWindow(64, [int height])");
        e.key("tab", None);
        assert_eq!(shown(&e), "x InitWindow(64, int height)[]");
        assert!(e.buf().snippet.is_none(), "after the last one");
        e.key("tab", None);
        assert!(e.buf().rope.to_string().ends_with(")    "), "Tab indents again");
    }

    #[test]
    fn a_call_in_a_parameter_comes_first() {
        let mut e = editor("");
        e.insert_snippet(0, 0, "f(${1:a}, ${2:b});$0");
        typed(&mut e, "g");
        e.insert_snippet(2, 3, "g(${1:c}, ${2:d})");
        assert_eq!(shown(&e), "f(g([c], d), b);");
        e.key("tab", None);
        typed(&mut e, "1");
        assert_eq!(shown(&e), "f(g(c, 1[]), b);");
        e.key("tab", None);
        assert_eq!(shown(&e), "f(g(c, 1), [b]);");
        typed(&mut e, "h");
        e.insert_snippet(11, 12, "h()");
        assert_eq!(shown(&e), "f(g(c, 1), h()[]);", "no parameters: the outer call goes on");
        e.key("tab", None);
        assert_eq!(shown(&e), "f(g(c, 1), h());[]");
    }

    #[test]
    fn escape_undo_and_deleting_it_end_it() {
        let mut e = editor("");
        e.insert_snippet(0, 0, INIT);
        e.key("escape", None);
        assert!(e.buf().snippet.is_none());
        let mut e = editor("");
        e.insert_snippet(0, 0, INIT);
        e.key("C-z", None);
        assert_eq!(e.buf().rope.to_string(), "");
        assert!(e.buf().snippet.is_none());
        let mut e = editor("");
        e.insert_snippet(0, 0, INIT);
        e.key("C-a", None);
        e.key("backspace", None);
        assert!(e.buf().snippet.is_none());
    }

    #[test]
    fn lines_take_the_indentation() {
        let mut e = editor("    ");
        e.key("end", None);
        e.insert_snippet(4, 4, "for ${1:i} do\n\t$0\nend");
        e.key("tab", None);
        assert_eq!(shown(&e), "    for i do\n        []\n    end");
    }
}
