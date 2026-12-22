//! Man pages (decision 0019): every page of the man path in a palette, `name(section)` with what
//! the section holds; the one picked rendered by `man` on a thread and shown as plain text in a
//! pane on the right, an ordinary text buffer (layer `man`), so Vim's keys search and copy in it.
//! shortcut: plain text, no bold or links drawn; render into the docs pane once it can select text.

use std::{
    collections::HashMap,
    process::{Command, Stdio},
    sync::mpsc,
};

use crate::{
    buffer::{Buffer, Sel},
    editor::Editor,
    palette::{Kind, Palette},
};

/// The page a man buffer shows, and those Backspace goes back to with the cursor there.
pub struct Page {
    pub name: String,
    back: Vec<(String, usize)>,
}

/// What a rendering thread sends: the page (`printf(3)`), where the cursor goes, the pages to go
/// back to, and its text.
type News = (String, usize, Vec<(String, usize)>, Result<String, String>);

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
                self.man_show(&n, &s, None, 0);
            }
            // `man` itself may still know it: a section it lists under another number, a link.
            [] if sec.is_some() => self.man_show(name, sec.unwrap_or_default(), None, 0),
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
            self.man_show(&n, &s, None, 0);
        }
    }

    /// Renders a page on a thread; `man_poll` shows it with the cursor at `at` (a char), and
    /// `back` as the pages to go back to (None: those of the page shown, and it).
    fn man_show(&mut self, name: &str, sec: &str, back: Option<Vec<(String, usize)>>, at: usize) {
        // The page open (in any pane) goes on the pages to go back to.
        let back = back.unwrap_or_else(|| {
            let Some(bi) = self.buffers.iter().position(|b| b.man.is_some()) else { return Vec::new() };
            let head = self.views.iter().find(|v| v.buf == bi).map_or(0, |v| v.sel.head);
            let p = self.buffers[bi].man.as_ref().expect("found");
            p.back.iter().cloned().chain([(p.name.clone(), head)]).collect()
        });
        let width = self.man_width();
        let (name, sec, tx, wake) = (name.to_string(), sec.to_string(), self.man.tx.clone(), self.lsp.wake.clone());
        std::thread::spawn(move || {
            let text = render(&name, &sec, width);
            let _ = tx.send((format!("{name}({sec})"), at, back, text));
            if let Some(w) = wake {
                w();
            }
        });
    }

    /// Columns to render at: the man pane's, else half the focused one's (the pane it splits off).
    /// shortcut: a pane resized later wraps the page's lines; render again on resize if that bothers.
    fn man_width(&self) -> usize {
        let shown = self.buffers.iter().find(|b| b.man.is_some() && b.wrap.get() > 0).map(|b| b.wrap.get());
        let cols = shown.unwrap_or_else(|| (self.buf().wrap.get() / 2).saturating_sub(4));
        if cols == 0 { 80 } else { cols.clamp(40, 120) - 1 }
    }

    /// Shows what the rendering threads sent. True when there was something.
    pub fn man_poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok((name, at, back, text)) = self.man.rx.try_recv() {
            changed = true;
            let text = match text {
                Ok(t) => t,
                Err(e) => {
                    self.message = e;
                    continue;
                }
            };
            let mut b = Buffer::new(&text, None);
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
            let at = at.min(self.buf().rope.len_chars());
            self.set_sel(Sel::at(at));
            self.clamp_cursor();
            self.message.clear();
        }
        changed
    }

    /// `man.follow`: the page of the `name(section)` under the cursor.
    fn man_follow(&mut self) {
        let rope = &self.buf().rope;
        let head = self.view().sel.head;
        let line = rope.char_to_line(head);
        let text = rope.line(line).to_string();
        match reference_at(&text, head - rope.line_to_char(line)) {
            Some((n, s)) => self.man_show(&n, &s, None, 0),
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
        if self.buffers[bi].man.is_some() {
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
    fn opens_follows_goes_back_and_copies() {
        if Command::new("man").args(["-w", "3", "printf"]).output().is_ok_and(|o| !o.status.success()) || Command::new("man").arg("-w").output().is_err() {
            return eprintln!("no man or no printf(3): skipped");
        }
        let mut e = Editor::new(vec![Buffer::new("printf\n", None)], Box::new(NoClip));
        e.man_ex("printf");
        assert!(e.palette.as_ref().is_some_and(|p| p.kind == Kind::Man && p.input == "printf"), "printf(1) and printf(3): a list");
        let p = e.palette.take().unwrap();
        let rows: Vec<String> = p.matches.iter().map(|m| format!("{} {}", p.item(m.0), p.ids[m.0])).collect();
        assert!(rows.contains(&"printf(3) Library Functions".to_string()), "{rows:?}");
        e.man_ex("3 printf");
        assert_eq!(shown(&mut e), "printf(3)");
        assert_eq!((e.views.len(), e.focus), (2, 1), "in a pane on the right, focused");
        assert!(e.buf().rope.to_string().contains("formatted output"));
        assert!(!e.buf().dirty(), "nothing to save");
        let text = e.buf().rope.to_string();
        let at = text.find("feature_test_macros(7)").expect("printf(3) names it");
        e.set_sel(Sel::at(text[..at].chars().count() + 3));
        e.key("enter", None);
        assert_eq!(shown(&mut e), "feature_test_macros(7)");
        assert_eq!(e.views.len(), 2, "the same pane");
        e.key("backspace", None);
        assert_eq!(shown(&mut e), "printf(3)");
        assert_eq!(e.view().sel.head, text[..at].chars().count() + 3, "back where it was");
        e.key("y", None);
        e.key("y", None);
        assert!(e.vim.registers.get(&'"').is_some_and(|r| r.text.contains("feature_test_macros(7)")), "yy copies the line");
        e.key("q", None);
        assert_eq!((e.views.len(), e.buffers.iter().any(|b| b.man.is_some())), (1, false), "q closes page and pane");
    }
}
