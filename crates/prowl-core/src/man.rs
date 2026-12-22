//! Man pages (decision 0019): every page of the man path in a palette, `name(section)` with what
//! the section holds; the one picked rendered by `mandoc` on a thread and shown in the preview's
//! pane on the right (layer `man`), its references as links. Without `mandoc`: `man`'s plain text
//! in a text buffer.

use std::{
    collections::HashMap,
    process::{Command, Stdio},
    sync::mpsc,
};

use crate::{
    buffer::{Buffer, Sel},
    editor::Editor,
    markdown::Preview,
    palette::{Kind, Palette},
};

/// What the links to other pages start with, before `printf(3)`.
pub(crate) const LINK: &str = "man:";

/// Where a page was left: the cursor (a char), and a rendered one's scroll.
type At = (usize, f32);

/// The page a man buffer shows, and those Backspace goes back to.
pub struct Page {
    pub name: String,
    back: Vec<(String, At)>,
}

/// A page as rendered: `mandoc`'s HTML, or `man`'s text.
enum Rendered {
    Html(String),
    Text(String),
}

/// What a rendering thread sends: the page (`printf(3)`), where it opens, the pages to go back to,
/// and the page itself.
type News = (String, At, Vec<(String, At)>, Result<Rendered, String>);

pub struct Man {
    /// Every page (name, section), listed when the palette opens.
    pages: Vec<(String, String)>,
    tx: mpsc::Sender<News>,
    rx: mpsc::Receiver<News>,
}

impl Default for Man {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { pages: Vec::new(), tx, rx }
    }
}

/// What a section holds, by its number (`3type` is a part of 3).
pub fn section(sec: &str) -> &'static str {
    match sec.chars().next() {
        Some('1') => "User Commands",
        Some('2') => "System Calls",
        Some('3') => "Library Functions",
        Some('4') => "Devices",
        Some('5') => "File Formats",
        Some('6') => "Games",
        Some('7') => "Overviews",
        Some('8') => "Admin Commands",
        Some('9') => "Kernel Routines",
        _ => "",
    }
}

/// A page's file name as (name, section): `printf.3.bz2` is `printf`, `3`.
fn page_of(file: &str) -> Option<(String, String)> {
    let file = [".gz", ".bz2", ".xz", ".zst", ".lzma", ".Z"].iter().find_map(|z| file.strip_suffix(z)).unwrap_or(file);
    let (name, sec) = file.rsplit_once('.')?;
    (!name.is_empty() && sec.starts_with(|c: char| c.is_ascii_digit() || c == 'n')).then(|| (name.into(), sec.into()))
}

/// Every page in the folders of `path` (`:`-separated, as `manpath` gives it), sorted, each once.
fn pages(path: &str) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = path
        .split(':')
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter(|d| d.file_name().to_string_lossy().starts_with("man")) // not the translations
        .filter_map(|d| std::fs::read_dir(d.path()).ok())
        .flatten()
        .flatten()
        .filter_map(|f| page_of(&f.file_name().to_string_lossy()))
        .collect();
    all.sort();
    all.dedup();
    all
}

/// The man path: `manpath`'s answer, else the usual folders.
fn man_path() -> String {
    let out = Command::new("manpath").arg("-q").stderr(Stdio::null()).output();
    out.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_else(|| "/usr/local/share/man:/usr/share/man".into())
}

/// `mandoc`'s HTML of a page, for the preview; None when it cannot (not installed, a page it does
/// not read): `render` can.
fn html(name: &str, sec: &str) -> Option<String> {
    let quiet = |c: &mut Command| c.stderr(Stdio::null()).stdout(Stdio::piped()).spawn().ok();
    let out = Command::new("man").args(["-w", sec, name]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let file = String::from_utf8_lossy(&out.stdout).lines().next()?.to_string();
    let unzip = match file.rsplit('.').next()? {
        "gz" | "Z" => "gzip",
        "bz2" => "bzip2",
        "xz" | "lzma" => "xz",
        "zst" => "zstd",
        _ => "",
    };
    let mut source = None;
    let input: Stdio = if unzip.is_empty() {
        std::fs::File::open(&file).ok()?.into()
    } else {
        source.insert(quiet(Command::new(unzip).args(["-dc", &file]).stdin(Stdio::null()))?).stdout.take()?.into()
    };
    let out = quiet(Command::new("mandoc").args(["-T", "html", "-O", "fragment"]).stdin(input)).and_then(|m| m.wait_with_output().ok());
    source.into_iter().for_each(|mut s| drop(s.wait()));
    tidy(&String::from_utf8_lossy(&out?.stdout), sec)
}

/// `mandoc`'s HTML as the preview shows it: references like `printf(3)` as links, headings and
/// options no links to themselves, line breaks in code not doubled, code in the language the
/// section is about, no page header, the footer as a line. None when the page is not whole.
fn tidy(html: &str, sec: &str) -> Option<String> {
    let re = |s: &str| regex::Regex::new(s).expect("valid");
    let body = &html[html.find("<div class=\"manual-text\">")?..];
    let (body, foot) = body.split_once("<table class=\"foot\">").unwrap_or((body, ""));
    // The second: it includes another page, which mandoc only names (`bash_builtins(1)`).
    if !body.contains("<h1") || body.contains("<p class=\"Pp\">See the file man") {
        return None;
    }
    let lang = match sec {
        "3pm" => "perl",
        s if s.starts_with(['2', '3']) => "c",
        _ => "",
    };
    let body = re(r"(?s)<pre[^>]*>(.*?)</pre>").replace_all(body, |c: &regex::Captures| format!("<pre data-language=\"{lang}\">{}</pre>", c[1].replace("<br/>\n", "")));
    // A command's synopsis is a table only to indent it.
    let cells = re(r"</?t(able|r|d)[^>]*>");
    let body = re(r#"(?s)<table class="Nm">.*?</table>"#).replace_all(&body, |c: &regex::Captures| format!("<p>{}</p>", cells.replace_all(&c[0], " ")));
    // A reference, its name bold or not; else a tag, so that nothing in one is taken for a reference.
    let body = re(r"(?:<[bi]>)?([\w.:+-]+)(?:</[bi]>)?\((\d\w*)\)|<[^>]*>").replace_all(&body, |c: &regex::Captures| match (c.get(1), &c[0]) {
        (Some(name), all) => format!("<a href=\"{LINK}{}({})\">{all}</a>", name.as_str(), &c[2]),
        (None, tag) if tag.starts_with("<a class=\"permalink\"") => String::new(),
        (None, tag) => tag.into(),
    });
    let foot = re("<[^>]*>").replace_all(foot, " ").split_whitespace().collect::<Vec<_>>().join(" ");
    // Sections as a document's second level: there are many, and the tab has the title.
    let body = re(r"(</?h)([12])").replace_all(&body, |c: &regex::Captures| format!("{}{}", &c[1], if &c[2] == "1" { 2 } else { 3 }));
    Some(format!("{body}<hr><p>{foot}</p>"))
}

/// `man`'s text of a page, plain: no overstruck bold or underline, no color codes.
fn render(name: &str, sec: &str, width: usize) -> Result<String, String> {
    let out = Command::new("man").args([sec, name]).env("MANWIDTH", width.to_string()).env("MANPAGER", "cat").env("PAGER", "cat").env_remove("MAN_KEEP_FORMATTING").stdin(Stdio::null()).output().map_err(|e| format!("man: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().next().unwrap_or("man failed").to_string());
    }
    Ok(plain(&String::from_utf8_lossy(&out.stdout)))
}

/// Text without `x\bx` (bold), `_\bx` (underline) and `\e[…m` (color).
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{8}' => {
                out.pop();
            }
            '\u{1b}' => {
                // up to the sequence's final letter
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// `printf(3)`, `3 printf` or `printf` as (name, section if given).
fn parse(s: &str) -> Option<(String, Option<String>)> {
    let s = s.trim();
    if let Some((name, sec)) = s.strip_suffix(')').and_then(|s| s.split_once('(')) {
        return Some((name.trim().into(), Some(sec.into())));
    }
    match s.split_once(char::is_whitespace) {
        Some((sec, name)) => Some((name.trim().into(), Some(sec.into()))),
        None => (!s.is_empty()).then(|| (s.into(), None)),
    }
}

/// The `name(section)` reference at char column `col` of `line`.
fn reference_at(line: &str, col: usize) -> Option<(String, String)> {
    let re = regex::Regex::new(r"[\w.:+-]+\((\d\w*)\)").expect("valid");
    let byte = line.char_indices().nth(col).map_or(line.len(), |(b, _)| b);
    let m = re.find_iter(line).find(|m| m.start() <= byte && byte < m.end())?;
    let (name, sec) = m.as_str().strip_suffix(')')?.split_once('(')?;
    Some((name.into(), sec.into()))
}

impl Editor {
    fn man_list(&mut self) {
        if self.man.pages.is_empty() {
            self.man.pages = pages(&man_path());
        }
    }

    /// `man.open`: every page, filtered by `typed`.
    fn man_open(&mut self, typed: &str) {
        self.man_list();
        if self.man.pages.is_empty() {
            return self.message = "no man pages found (is man installed?)".into();
        }
        let (items, ids) = self.man.pages.iter().map(|(n, s)| (format!("{n}({s})"), section(s).to_string())).unzip();
        let mut p = Palette::new(Kind::Man, items, typed.into());
        p.ids = ids;
        self.palette = Some(p);
    }

    /// A page by name (`printf`), and section if given: the one page opens, several are listed.
    fn man_find(&mut self, name: &str, sec: Option<&str>) {
        self.man_list();
        let found: Vec<&(String, String)> = self.man.pages.iter().filter(|p| p.0 == name && sec.is_none_or(|s| p.1 == s)).collect();
        match found[..] {
            [(n, s)] => {
                let (n, s) = (n.clone(), s.clone());
                self.man_show(&n, &s, None, (0, 0.0));
            }
            // `man` itself may still know it: a section it lists under another number, a link.
            [] if sec.is_some() => self.man_show(name, sec.unwrap_or_default(), None, (0, 0.0)),
            [] => {
                self.man_open(name);
                self.message = format!("no man page named {name}");
            }
            _ => self.man_open(name),
        }
    }

    /// `man.open_word`: the page of the word under the cursor.
    fn man_open_word(&mut self) {
        let rope = &self.buf().rope;
        let word = crate::search::word_at(rope, self.view().sel.head).map(|r| rope.slice(r).to_string());
        match word {
            Some(w) => self.man_find(&w, None),
            None => self.man_open(""),
        }
    }

    /// `:Man printf`, `:Man 3 printf`, `:Man printf(3)`; with nothing, the list.
    pub(crate) fn man_ex(&mut self, arg: &str) {
        match parse(arg) {
            Some((name, sec)) => self.man_find(&name, sec.as_deref()),
            None => self.man_open(""),
        }
    }

    /// Enter in the palette, on row `i`.
    pub(crate) fn man_accept(&mut self, i: usize) {
        if let Some((n, s)) = self.man.pages.get(i).cloned() {
            self.man_show(&n, &s, None, (0, 0.0));
        }
    }

    /// Renders a page on a thread; `man_poll` shows it where `at` says, and
    /// `back` as the pages to go back to (None: those of the page shown, and it).
    fn man_show(&mut self, name: &str, sec: &str, back: Option<Vec<(String, At)>>, at: At) {
        // The page open (in any pane) goes on the pages to go back to.
        let back = back.unwrap_or_else(|| {
            let Some(bi) = self.buffers.iter().position(|b| b.man.is_some()) else { return Vec::new() };
            let head = self.views.iter().find(|v| v.buf == bi).map_or(0, |v| v.sel.head);
            let scroll = self.buffers[bi].md.as_ref().map_or(0.0, |p| p.scroll.target);
            let p = self.buffers[bi].man.as_ref().expect("found");
            p.back.iter().cloned().chain([(p.name.clone(), (head, scroll))]).collect()
        });
        let width = self.man_width();
        let (name, sec, tx, wake) = (name.to_string(), sec.to_string(), self.man.tx.clone(), self.lsp.wake.clone());
        std::thread::spawn(move || {
            let page = html(&name, &sec).map(Rendered::Html).map_or_else(|| render(&name, &sec, width).map(Rendered::Text), Ok);
            let _ = tx.send((format!("{name}({sec})"), at, back, page));
            if let Some(w) = wake {
                w();
            }
        });
    }

    /// Columns to render at: the man pane's or its neighbor's, else half the focused one's (the pane it splits off).
    /// shortcut: a pane resized later wraps the page's lines; render again on resize if that bothers.
    fn man_width(&self) -> usize {
        let wrap = |b: &Buffer| Some(b.wrap.get()).filter(|w| *w > 0);
        // A rendered page has no columns: those of the text beside it, about as wide.
        let rendered = self.buffers.iter().any(|b| b.man.is_some() && b.md.is_some());
        let shown = self.buffers.iter().filter(|b| b.man.is_some()).find_map(wrap).or_else(|| self.views.iter().filter(|_| rendered).find_map(|v| wrap(&self.buffers[v.buf])));
        let cols = shown.unwrap_or_else(|| (self.buf().wrap.get() / 2).saturating_sub(4));
        if cols == 0 { 80 } else { cols.clamp(40, 120) - 1 }
    }

    /// Shows what the rendering threads sent. True when there was something.
    pub fn man_poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok((name, at, back, page)) = self.man.rx.try_recv() {
            changed = true;
            let mut b = match page {
                Ok(Rendered::Html(h)) => Buffer::preview(Box::new(Preview::page(name.clone(), &h, None, "", at.1, &mut self.languages))),
                Ok(Rendered::Text(t)) => Buffer::new(&t, None),
                Err(e) => {
                    self.message = e;
                    continue;
                }
            };
            b.label = Some("man".into());
            b.man = Some(Box::new(Page { name, back }));
            let bi = match self.buffers.iter().position(|b| b.man.is_some()) {
                Some(bi) => {
                    self.buffers[bi] = b;
                    bi
                }
                None => {
                    self.buffers.push(b);
                    self.buffers.len() - 1
                }
            };
            self.beside(bi);
            self.vim.mode = crate::modal::Mode::Normal;
            let at = at.0.min(self.buf().rope.len_chars());
            self.set_sel(Sel::at(at));
            self.clamp_cursor();
            self.message.clear();
        }
        changed
    }

    /// `man.follow`: the page of the `name(section)` under the cursor; in a rendered page that is
    /// where the search is, or the selection's end.
    fn man_follow(&mut self) {
        let head = self.view().sel.head;
        if self.buf().md.as_ref().is_some_and(|p| !p.view.contains(&head)) {
            return self.message = "search for a page reference first, or click it".into();
        }
        let rope = &self.buf().rope;
        let line = rope.char_to_line(head);
        let text = rope.line(line).to_string();
        match reference_at(&text, head - rope.line_to_char(line)) {
            Some((n, s)) => self.man_show(&n, &s, None, (0, 0.0)),
            None => self.message = "no page reference here, like printf(3)".into(),
        }
    }

    /// `man.back`: the page shown before, the cursor where it was.
    fn man_back(&mut self) {
        let Some(mut back) = self.buf().man.as_ref().map(|p| p.back.clone()) else { return };
        let Some((page, at)) = back.pop() else { return self.message = "no page to go back to".into() };
        if let Some((name, Some(sec))) = parse(&page) {
            self.man_show(&name, &sec, Some(back), at);
        }
    }

    /// `man.close`: the man page and its pane.
    fn man_close(&mut self) {
        let bi = self.view().buf;
        if self.buffers[bi].md.is_some() {
            self.run_name("markdown.preview"); // fades out
        } else if self.buffers[bi].man.is_some() {
            self.close_panes(bi);
            self.remove_buffer(bi);
        }
    }
}

pub(crate) fn commands(m: &mut HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("man.open", |e| e.man_open("")),
        ("man.open_word", Editor::man_open_word),
        ("man.follow", Editor::man_follow),
        ("man.back", Editor::man_back),
        ("man.close", Editor::man_close),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoClip;
    impl crate::editor::Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    #[test]
    fn names_sections_and_references() {
        assert_eq!(page_of("printf.3.bz2"), Some(("printf".into(), "3".into())));
        assert_eq!(page_of("size_t.3type.gz"), Some(("size_t".into(), "3type".into())));
        assert_eq!(page_of("git-log.1"), Some(("git-log".into(), "1".into())));
        assert_eq!((page_of("README"), page_of("index.db")), (None, None));
        assert_eq!((section("3type"), section("1")), ("Library Functions", "User Commands"));
        assert_eq!(parse("printf(3)"), Some(("printf".into(), Some("3".into()))));
        assert_eq!(parse(" 3 printf "), Some(("printf".into(), Some("3".into()))));
        assert_eq!((parse("printf"), parse(" ")), (Some(("printf".into(), None)), None));
        let line = "     see feature_test_macros(7) and printf(3).";
        assert_eq!(reference_at(line, 12), Some(("feature_test_macros".into(), "7".into())));
        assert_eq!(reference_at(line, 37), Some(("printf".into(), "3".into())));
        assert_eq!(reference_at(line, 2), None);
        assert_eq!(plain("N\u{8}NA\u{8}A _\u{8}x \u{1b}[1mb\u{1b}[0m"), "NA x b");
    }

    #[test]
    fn lists_each_page_once_from_the_man_folders() {
        let dir = std::env::temp_dir().join(format!("prowl-man-{}", std::process::id()));
        for (sub, f) in [("man3", "printf.3.gz"), ("man1", "printf.1"), ("man3", "abs.3.bz2"), ("de/man1", "printf.1")] {
            std::fs::create_dir_all(dir.join("a").join(sub)).unwrap();
            std::fs::write(dir.join("a").join(sub).join(f), "").unwrap();
        }
        std::fs::create_dir_all(dir.join("b/man1")).unwrap();
        std::fs::write(dir.join("b/man1/printf.1.xz"), "").unwrap();
        let path = format!("{}:{}:/nowhere", dir.join("a").display(), dir.join("b").display());
        let p = |n: &str, s: &str| (n.to_string(), s.to_string());
        assert_eq!(pages(&path), [p("abs", "3"), p("printf", "1"), p("printf", "3")]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Waits for the page asked for to show.
    fn shown(e: &mut Editor) -> String {
        for _ in 0..500 {
            if e.man_poll() {
                return e.buf().name();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no page came: {}", e.message);
    }

    #[test]
    fn mandocs_html_gets_links_and_plain_code() {
        let head = "<table class=\"head\"><tr><td>x(3)</td></tr></table>\n<div class=\"manual-text\">";
        let h = "<h1 id=\"a(3)\"><a class=\"permalink\" href=\"#a(3)\">NAME</a></h1><p>see <b>feature_test_macros</b>(7), printf(3) or f(x)</p><pre>a\n<br/>\n  b</pre><table class=\"Nm\"><tr><td>cmd</td><td>-a</td></tr></table>";
        let foot = "</div>\n<table class=\"foot\"><tr><td>2026</td>\n<td>Linux</td></tr></table>";
        let out = tidy(&format!("{head}{h}{foot}"), "3").unwrap();
        assert!(!out.contains("head") && out.contains("<h2 id=\"a(3)\">NAME</a></h2>"), "{out}");
        assert!(out.contains("see <a href=\"man:feature_test_macros(7)\"><b>feature_test_macros</b>(7)</a>, <a href=\"man:printf(3)\">printf(3)</a> or f(x)"), "{out}");
        assert!(out.contains("<pre data-language=\"c\">a\n  b</pre>") && out.ends_with("<hr><p>2026 Linux</p>"), "{out}");
        let p = Preview::page("x".into(), &out, None, "", 0.0, &mut Default::default());
        assert_eq!(p.links, ["man:feature_test_macros(7)", "man:printf(3)"]);
        assert_eq!(tidy("", "3"), None);
        assert_eq!(tidy(&format!("{head}{h}<p class=\"Pp\">See the file man1/bash.1.</p>{foot}"), "1"), None);
        assert_eq!(tidy(&format!("{head}{foot}"), "3"), None, "nothing in it: man's text instead");
    }

    #[test]
    fn opens_rendered_follows_and_goes_back() {
        if html("printf", "3").is_none() {
            return eprintln!("no mandoc or no printf(3): skipped");
        }
        let mut e = Editor::new(vec![Buffer::new("printf\n", None)], Box::new(NoClip));
        e.man_ex("printf");
        assert!(e.palette.as_ref().is_some_and(|p| p.kind == Kind::Man && p.input == "printf"), "printf(1) and printf(3): a list");
        let p = e.palette.take().unwrap();
        let rows: Vec<String> = p.matches.iter().map(|m| format!("{} {}", p.item(m.0), p.ids[m.0])).collect();
        assert!(rows.contains(&"printf(3) Library Functions".to_string()), "{rows:?}");
        e.man_ex("3 printf");
        assert_eq!(shown(&mut e), "printf(3)");
        assert_eq!((e.views.len(), e.focus, e.mode_name()), (2, 1, "MAN"), "in a pane on the right, focused");
        let len = e.buf().rope.len_chars();
        let drawn = |e: &mut Editor, scroll: f32| {
            let p = e.preview().unwrap();
            (p.view, p.scroll.target) = (0..len, scroll);
        };
        // A click on a link, and back to where it was scrolled.
        drawn(&mut e, 70.0);
        let link = e.preview().unwrap().links.iter().position(|l| l == "man:feature_test_macros(7)").expect("printf(3) names it");
        let bi = e.view().buf;
        e.open_link(bi, link);
        assert_eq!(shown(&mut e), "feature_test_macros(7)");
        assert_eq!(e.views.len(), 2, "the same pane");
        e.key("backspace", None);
        assert_eq!(shown(&mut e), "printf(3)");
        assert_eq!(e.preview().unwrap().scroll.target, 70.0);
        // Enter on the search's match, and a copy.
        drawn(&mut e, 0.0);
        e.key("/", None);
        e.key("", Some("feature_test"));
        e.key("enter", None);
        for k in ["v", "e", "y"] {
            e.key(k, None);
        }
        assert_eq!(e.vim.registers[&'"'].text, "feature_test_macros");
        e.key("enter", None);
        assert_eq!(shown(&mut e), "feature_test_macros(7)");
        e.run_name("op.delete");
        e.key("escape", None);
        e.key("backspace", None);
        assert_eq!(shown(&mut e), "printf(3)");
        e.key("q", None);
        assert_eq!((e.views.len(), e.buffers.iter().any(|b| b.man.is_some())), (1, false), "q closes page and pane");
    }

    #[test]
    fn without_mandoc_a_page_is_text() {
        let mut e = Editor::new(vec![Buffer::new("x\n", None)], Box::new(NoClip));
        let page = |e: &mut Editor, name: &str, at, back, text: &str| {
            e.man.tx.send((name.into(), at, back, Ok(Rendered::Text(text.into())))).unwrap();
            shown(e)
        };
        assert_eq!(page(&mut e, "a(3)", (0, 0.0), vec![], "A\n  see b(7)\n"), "a(3)");
        assert_eq!((e.views.len(), e.focus, e.mode_name(), e.buf().dirty()), (2, 1, "NORMAL", false));
        for k in ["j", "y", "y"] {
            e.key(k, None);
        }
        assert_eq!(e.vim.registers[&'"'].text, "  see b(7)\n");
        page(&mut e, "b(7)", (0, 0.0), vec![("a(3)".into(), (4, 0.0))], "B\n");
        assert_eq!((e.views.len(), e.buffers.len()), (2, 2), "the same pane");
        e.key("q", None);
        assert_eq!((e.views.len(), e.buffers.len()), (1, 1));
    }
}
