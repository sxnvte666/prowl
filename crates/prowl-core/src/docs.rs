//! Offline docs (decision 0015): DevDocs' sets of pages, downloaded one by one on request, searched
//! in a palette and shown in the Markdown preview's pane.

use std::{
    collections::HashMap,
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
};

use serde_json::Value;

use crate::{
    buffer::Buffer,
    editor::Editor,
    markdown::Preview,
    palette::{Kind, Palette},
};

const HELP: &str = include_str!("../../../docs/HELP.md");
const LIST: &str = "https://devdocs.io/docs.json";
const PAGES: &str = "https://documents.devdocs.io";

/// `index.json` of a downloaded set: its name, its entries (name, `page#anchor`), and where each
/// page is in `pages.html` (byte offset, length).
type Index = (String, Vec<(String, String)>, HashMap<String, (u64, u64)>);

pub struct Set {
    slug: String,
    index: Index,
}

/// The page a docs pane shows, and those Backspace goes back to with their scroll.
#[derive(Clone, Default)]
pub struct Page {
    pub slug: String,
    pub path: String,
    back: Vec<(String, String, f32)>,
}

/// What a download thread sends: DevDocs' list (slug, name, MB), or a set's name and entry count.
enum News {
    List(Result<Vec<(String, String, u64)>, String>),
    Set(String, Result<usize, String>),
}

pub struct Docs {
    /// The downloaded sets, in the order the palette lists their entries. Read when first needed.
    sets: Vec<Set>,
    loaded: bool,
    /// The slugs the download or remove palette lists, with their names.
    listed: Vec<(String, String)>,
    tx: mpsc::Sender<News>,
    rx: mpsc::Receiver<News>,
}

impl Default for Docs {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { sets: Vec::new(), loaded: false, listed: Vec::new(), tx, rx }
    }
}

/// Safe as a folder name (slugs come from the network): `python~3.14`.
fn is_slug(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || "._~-".contains(c))
}

fn curl(url: &str) -> Result<Vec<u8>, String> {
    let out = Command::new("curl").args(["-fsSL", "--proto", "=https", "--connect-timeout", "15", "--compressed", url]).output().map_err(|e| format!("curl: {e}"))?;
    if out.status.success() { Ok(out.stdout) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

/// DevDocs' list of sets: slug, name with its version, size in MB.
fn parse_list(json: &[u8]) -> Result<Vec<(String, String, u64)>, String> {
    let v: Vec<Value> = serde_json::from_slice(json).map_err(|e| format!("devdocs.io: {e}"))?;
    let text = |d: &Value, k: &str| d[k].as_str().unwrap_or_default().to_string();
    let row = |d: &Value| (text(d, "slug"), format!("{} {}", text(d, "name"), text(d, "version")).trim().to_string(), d["db_size"].as_u64().unwrap_or(0).div_ceil(1_000_000));
    Ok(v.iter().map(row).filter(|r| is_slug(&r.0)).collect())
}

/// Writes set `slug` into `dir`, in place of an older one: its pages in one file, so that showing one
/// does not read them all. Returns how many entries it has.
fn install(dir: &Path, slug: &str, name: &str, index: &[u8], db: &[u8]) -> Result<usize, String> {
    let bad = |e: serde_json::Error| format!("devdocs.io: {e}");
    let index: Value = serde_json::from_slice(index).map_err(bad)?;
    let db: HashMap<String, String> = serde_json::from_slice(db).map_err(bad)?;
    let entry = |e: &Value| Some((e["name"].as_str()?.to_string(), e["path"].as_str()?.to_string()));
    let entries: Vec<_> = index["entries"].as_array().into_iter().flatten().filter_map(entry).collect();
    let (mut html, mut pages) = (String::new(), HashMap::new());
    for (path, page) in db {
        pages.insert(path, (html.len() as u64, page.len() as u64));
        html.push_str(&page);
    }
    let n = entries.len();
    let index: Index = (name.into(), entries, pages);
    let (tmp, to) = (dir.join(format!(".{slug}")), dir.join(slug));
    let write = || -> std::io::Result<()> {
        if tmp.exists() {
            fs::remove_dir_all(&tmp)?; // left by a download that was cut off
        }
        fs::create_dir_all(&tmp)?;
        fs::write(tmp.join("pages.html"), html)?;
        fs::write(tmp.join("index.json"), serde_json::to_vec(&index)?)?;
        if to.exists() {
            fs::remove_dir_all(&to)?;
        }
        fs::rename(&tmp, &to)
    };
    write().map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(n)
}

fn read_set(dir: &Path) -> Option<Set> {
    let slug = dir.file_name()?.to_str().filter(|s| is_slug(s))?.to_string();
    let index = serde_json::from_slice(&fs::read(dir.join("index.json")).ok()?).ok()?;
    Some(Set { slug, index })
}

/// Page `path` with `href` followed from it: its path, and the anchor after `#`.
fn resolve(path: &str, href: &str) -> (String, String) {
    let (file, anchor) = href.split_once('#').unwrap_or((href, ""));
    if file.is_empty() {
        return (path.into(), anchor.into());
    }
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    for p in file.split('/') {
        match p {
            ".." => drop(parts.pop()),
            "" | "." => {}
            p => parts.push(p),
        }
    }
    (parts.join("/"), anchor.into())
}

impl Editor {
    fn docs_dir(&self) -> Option<PathBuf> {
        self.state_file("docs")
    }

    /// Reads the downloaded sets when they changed; the docs of the focused buffer (its language's, or those it shows) come first.
    fn docs_load(&mut self) {
        if !std::mem::replace(&mut self.docs.loaded, true) {
            let dirs = self.docs_dir().and_then(|d| fs::read_dir(d).ok());
            self.docs.sets = dirs.into_iter().flatten().flatten().filter_map(|d| read_set(&d.path())).collect();
        }
        let lang = self.buf().path.as_deref().and_then(|p| self.languages.spec(p)).map(|s| s.name.clone());
        let shown = self.buf().md.as_ref().and_then(|p| Some(p.doc.as_ref()?.slug.clone()));
        self.docs.sets.sort_by_cached_key(|s| (Some(&s.slug) != shown.as_ref() && s.slug.split('~').next() != lang.as_deref(), s.slug.clone()));
    }

    /// `docs.open`: every entry of the downloaded docs, filtered by `word`. With none downloaded,
    /// the list to download from.
    fn docs_open(&mut self, word: String) {
        self.docs_load();
        if self.docs.sets.is_empty() {
            self.docs_download();
            self.message = "no docs downloaded yet: pick some".into();
            return;
        }
        let (items, ids) = self.docs.sets.iter().flat_map(|s| s.index.1.iter().map(|e| (e.0.clone(), s.index.0.clone()))).unzip();
        let mut p = Palette::new(Kind::Docs, items, word);
        p.ids = ids;
        self.palette = Some(p);
    }

    /// `docs.open_word`: as `docs.open`, for the word under the cursor.
    fn docs_open_word(&mut self) {
        let rope = &self.buf().rope;
        let word = crate::search::word_at(rope, self.view().sel.head).map(|r| rope.slice(r).to_string());
        self.docs_open(word.unwrap_or_default());
    }

    /// `docs.download`: DevDocs' list, fetched now; Enter downloads a set (again: its newest version).
    fn docs_download(&mut self) {
        self.palette = Some(Palette::new(Kind::DocsDownload, Vec::new(), String::new()));
        self.message = "getting the list from devdocs.io…".into();
        self.docs_job(|| News::List(curl(LIST).and_then(|j| parse_list(&j))));
    }

    /// `docs.remove`: the downloaded sets; Enter deletes one.
    fn docs_remove(&mut self) {
        self.docs_load();
        if self.docs.sets.is_empty() {
            return self.message = "no docs downloaded".into();
        }
        self.docs.listed = self.docs.sets.iter().map(|s| (s.slug.clone(), s.index.0.clone())).collect();
        self.palette = Some(Palette::new(Kind::DocsRemove, self.docs.listed.iter().map(|l| l.1.clone()).collect(), String::new()));
    }

    fn docs_job(&self, job: impl FnOnce() -> News + Send + 'static) {
        let (tx, wake) = (self.docs.tx.clone(), self.lsp.wake.clone());
        std::thread::spawn(move || {
            let _ = tx.send(job());
            if let Some(w) = wake {
                w();
            }
        });
    }

    /// Takes what the download threads sent. True when there was something.
    pub fn docs_poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(news) = self.docs.rx.try_recv() {
            changed = true;
            match news {
                News::List(Ok(sets)) => {
                    let dir = self.docs_dir();
                    let Some(p) = self.palette.as_mut().filter(|p| p.kind == Kind::DocsDownload) else { continue };
                    let have = |slug: &str| dir.as_ref().is_some_and(|d| d.join(slug).exists());
                    p.ids = sets.iter().map(|(slug, _, mb)| format!("{}{slug} · {mb} MB", if have(slug) { "downloaded · " } else { "" })).collect();
                    p.set_items(sets.iter().map(|s| s.1.clone()).collect());
                    self.docs.listed = sets.into_iter().map(|s| (s.0, s.1)).collect();
                    self.message.clear();
                }
                News::Set(name, Ok(n)) => {
                    self.docs.loaded = false;
                    self.message = format!("{name} docs downloaded: {n} entries");
                }
                News::List(Err(e)) => self.message = format!("no list of docs: {e}"),
                News::Set(name, Err(e)) => self.message = format!("{name} docs not downloaded: {e}"),
            }
        }
        changed
    }

    /// Enter in the docs palettes, on row `i`.
    pub(crate) fn docs_accept(&mut self, kind: Kind, i: usize) {
        if kind == Kind::Docs {
            let mut i = i;
            let entry = self.docs.sets.iter().find_map(|s| match s.index.1.get(i) {
                Some(e) => Some((s.slug.clone(), e.1.clone())),
                None => {
                    i -= s.index.1.len();
                    None
                }
            });
            if let Some((slug, path)) = entry {
                let (path, anchor) = path.split_once('#').unwrap_or((&path, ""));
                self.docs_show(&slug, path, anchor, None);
            }
            return;
        }
        let (Some((slug, name)), Some(dir)) = (self.docs.listed.get(i).cloned(), self.docs_dir()) else { return };
        if kind == Kind::DocsRemove {
            self.docs.loaded = false;
            self.message = match fs::remove_dir_all(dir.join(&slug)) {
                Ok(()) => format!("{name} docs removed"),
                Err(e) => format!("{name} docs: {e}"),
            };
            return;
        }
        self.message = format!("downloading the {name} docs…");
        self.docs_job(move || {
            let get = |f: &str| curl(&format!("{PAGES}/{slug}/{f}.json"));
            let done = get("index").and_then(|i| install(&dir, &slug, &name, &i, &get("db")?));
            News::Set(name, done)
        });
    }

    /// Shows a page at `anchor` (or scrolled to `scroll`, going back) in the docs pane, opened on the
    /// right when there is none.
    fn docs_show(&mut self, slug: &str, path: &str, anchor: &str, scroll: Option<f32>) {
        let open = self.buffers.iter().position(|b| b.md.as_ref().is_some_and(|p| p.doc.is_some()));
        let old = open.and_then(|i| self.buffers[i].md.as_deref());
        let mut page = old.and_then(|p| p.doc.clone()).unwrap_or_default();
        if scroll.is_none() && let Some(p) = old {
            page.back.push((page.slug, page.path, p.scroll.target));
        }
        (page.slug, page.path) = (slug.into(), path.into());
        let Some(set) = self.docs.sets.iter().find(|s| s.slug == slug) else { return self.message = format!("the {slug} docs are gone") };
        let Some(&(at, len)) = set.index.2.get(path) else { return self.message = format!("{path} is not in the {} docs", set.index.0) };
        let full = format!("{path}#{anchor}");
        let entry = |at: &str| set.index.1.iter().find(|e| e.1 == at);
        let title = format!("{} · {}", entry(&full).or_else(|| entry(path)).map_or(path, |e| e.0.as_str()), set.index.0);
        let read = || -> std::io::Result<String> {
            let mut f = fs::File::open(self.docs_dir().unwrap_or_default().join(slug).join("pages.html"))?;
            f.seek(SeekFrom::Start(at))?;
            let mut html = String::new();
            f.take(len).read_to_string(&mut html)?;
            Ok(html)
        };
        let html = match read() {
            Ok(h) => h,
            Err(e) => return self.message = format!("{title}: {e}"),
        };
        let pv = Box::new(Preview::page(title, &html, Some(page), anchor, scroll.unwrap_or(0.0), &mut self.languages));
        let Some(bi) = open else {
            return self.side_page(pv);
        };
        self.set_preview(bi, pv);
        self.beside(bi);
    }

    /// Opens a page in a new pane on the right.
    pub(crate) fn side_page(&mut self, pv: Box<Preview>) {
        self.buffers.push(Buffer::preview(pv));
        self.beside(self.buffers.len() - 1);
    }

    /// Goes to page `bi`, in a new pane on the right when no pane has it (any more).
    pub(crate) fn beside(&mut self, bi: usize) {
        self.vim.mode = crate::modal::Mode::Normal; // the page starts with nothing selected
        if self.views.iter().any(|v| v.tabs.contains(&bi)) {
            return self.go_to_buffer(bi);
        }
        self.run(|e| e.registry.get("window.split_right").expect("builtin")(e));
        self.show_buffer(bi);
        self.views[self.focus].tabs = vec![bi];
    }

    /// `help.open`: docs/HELP.md, beside the code; the page already open when there is one.
    fn help_open(&mut self) {
        match self.buffers.iter().position(|b| b.md.as_ref().is_some_and(|p| p.help)) {
            Some(bi) => {
                self.buffers[bi].md.as_mut().expect("checked").closing = false;
                self.beside(bi);
            }
            None => {
                let pv = Preview::help(HELP, &mut self.languages);
                self.side_page(Box::new(pv));
            }
        }
    }

    /// Follows a link of the docs page in buffer `buf`.
    pub(crate) fn docs_follow(&mut self, buf: usize, href: &str) {
        let Some(page) = self.buffers[buf].md.as_ref().and_then(|p| p.doc.clone()) else { return };
        let (path, anchor) = resolve(&page.path, href);
        self.docs_load();
        self.docs_show(&page.slug, &path, &anchor, None);
    }

    /// `docs.back`: the page shown before, where it was scrolled to.
    fn docs_back(&mut self) {
        let bi = self.view().buf;
        let Some((slug, path, scroll)) = self.buffers[bi].md.as_mut().and_then(|p| p.doc.as_mut()?.back.pop()) else {
            return self.message = "no page to go back to".into();
        };
        self.docs_load();
        self.docs_show(&slug, &path, "", Some(scroll));
    }
}

pub(crate) fn commands(m: &mut HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("docs.open", |e| e.docs_open(String::new())),
        ("docs.open_word", Editor::docs_open_word),
        ("docs.download", Editor::docs_download),
        ("docs.remove", Editor::docs_remove),
        ("docs.back", Editor::docs_back),
        ("help.open", Editor::help_open),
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
    fn help_opens_once_in_a_pane_and_q_closes_it() {
        let mut e = Editor::new(vec![Buffer::new("x\n", None)], Box::new(NoClip));
        let keys = |e: &mut Editor, ks: &[&str]| ks.iter().for_each(|k| e.key(k, None));
        keys(&mut e, &["space", "f", "h"]);
        assert_eq!((e.buf().name().as_str(), e.views.len()), ("Help", 2));
        let bi = e.view().buf;
        // Every entry of its contents leads to a heading.
        for i in 0..e.buf().md.as_ref().unwrap().links.len() {
            e.open_link(bi, i);
            assert!(e.message.is_empty() && e.buffers[bi].md.as_mut().unwrap().goto.take().is_some(), "{}", e.message);
        }
        keys(&mut e, &["C-w", "w", "space", "f", "h"]);
        assert_eq!((e.buf().name().as_str(), e.views.len()), ("Help", 2), "goes to the one open");
        keys(&mut e, &["C-w", "q", "space", "f", "h"]);
        assert_eq!((e.buf().name().as_str(), e.views.len(), e.buffers.len()), ("Help", 2, 2), "beside again after its pane was closed");
        keys(&mut e, &["q"]);
        assert_eq!((e.views.len(), e.buffers.len()), (1, 1));
    }

    /// Walks every key the help shows through the default keymap, so a key that moves fails here.
    #[test]
    fn help_shows_keys_that_exist() {
        use crate::keymap::{Keymaps, Lookup};
        let maps = Keymaps::default();
        let normal: &[&str] = &["text.normal", "text.motion", "text"];
        let visual: &[&str] = &["text.visual", "text.motion", "text"];
        let key = |t: &str| {
            let (mut mods, mut k) = (String::new(), t);
            while let Some((m, rest)) = k.split_once('+').filter(|m| !m.1.is_empty()) {
                mods += &format!("{}-", &m[..1]);
                k = rest;
            }
            match k {
                "SPC" => "space".into(),
                "Esc" => "escape".into(),
                _ if mods == "C-S-" && k.len() == 1 => format!("C-{k}"),
                _ if k.len() == 1 && !mods.is_empty() => mods + &k.to_lowercase(),
                _ => mods + &k.to_lowercase(),
            }
        };
        let (mut start, mut seen) = (None, 0);
        for line in HELP.lines() {
            let Some(cell) = line.strip_prefix("| ").and_then(|l| l.split(" | ").next()) else { continue };
            match cell {
                "Keys" => start = Some(normal),
                "While typing" => start = Some(&["completion", "text.insert", "text"][..]),
                "With a selection" => start = Some(visual),
                "In the file manager" => start = Some(&["files"][..]),
                _ if !cell.contains('`') => start = None,
                _ => {}
            }
            let Some(start) = start else { continue };
            for span in cell.split('`').skip(1).step_by(2) {
                let named = |t: &str| t.len() > 1 && (t.contains('+') || ["SPC", "Esc", "Tab", "Enter", "Space"].contains(&t) || t.starts_with('F'));
                let parts: Vec<String> = if span.contains(' ') || named(span) { span.split(' ').map(|t| if t.len() == 1 { t.into() } else { key(t) }).collect() } else { span.chars().map(String::from).collect() };
                let (mut chain, mut seq, mut skip) = (start, String::new(), 0);
                for (i, k) in parts.iter().enumerate() {
                    if skip > 0 || (seq.is_empty() && k.starts_with(|c: char| ('1'..='9').contains(&c))) {
                        skip = usize::saturating_sub(skip, 1);
                        continue;
                    }
                    if seq.is_empty() && k == "\"" {
                        skip = 1; // the register's name
                        continue;
                    }
                    seq = format!("{seq} {k}").trim().to_string();
                    match maps.lookup(chain, &seq) {
                        Lookup::Prefix => assert!(i + 1 < parts.len(), "`{span}` is not a whole key"),
                        Lookup::None => panic!("`{span}`: nothing on {seq:?}"),
                        Lookup::Command(c) => {
                            chain = match c {
                                _ if chain.contains(&"text.operator") => start,
                                "op.comment" => &["text.comment", "text.operator", "text.motion"],
                                "op.delete" | "op.change" | "op.yank" | "op.indent" | "op.outdent" | "op.reindent" => &["text.operator", "text.motion"],
                                "mode.visual" | "mode.visual_line" | "mode.visual_block" => visual,
                                _ => chain,
                            };
                            skip = ["motion.find_next", "motion.till_next", "edit.replace_char", "macro.record", "macro.play"].contains(&c) as usize;
                            seq.clear();
                        }
                    }
                }
                seen += 1;
            }
        }
        assert!(seen > 100, "read only {seen}");
    }

    #[test]
    fn links_resolve_from_their_page() {
        for (href, path, anchor) in [("../header/stdio", "header/stdio", ""), ("puts#x", "io/puts", "x"), ("#top", "io/printf", "top"), ("../../../a", "a", "")] {
            assert_eq!(resolve("io/printf", href), (path.into(), anchor.into()), "{href}");
        }
        assert!(is_slug("python~3.14") && !is_slug("../x") && !is_slug("..") && !is_slug(""));
    }

    #[test]
    fn downloaded_docs_open_follow_links_and_go_back() {
        let state = std::env::temp_dir().join(format!("prowl-docs-{}", std::process::id()));
        let mut e = Editor::new(vec![Buffer::new("printf\n", Some("a.c".into()))], Box::new(NoClip));
        e.recent_file = Some(state.join("recent"));
        let index = br#"{"entries":[{"name":"printf()","path":"io/printf"},{"name":"EOF","path":"io#eof"}],"types":[]}"#;
        let db = br#"{"io/printf":"<h1>printf</h1><p>See <a href=\"../io#eof\">EOF</a>.</p>","io":"<p>\u017b</p><h2 id=\"eof\">EOF</h2>"}"#;
        assert_eq!(install(&state.join("docs"), "c", "C", index, db), Ok(2));
        assert_eq!(install(&state.join("docs"), "c", "C", index, db), Ok(2), "again: replaced");
        assert!(install(&state.join("docs"), "c", "C", index, b"<html>").is_err());

        let shown = |e: &Editor| e.buf().md.as_ref().map(|p| (p.title.clone(), p.goto));
        e.docs_open_word();
        let p = e.palette.as_ref().unwrap();
        assert_eq!((p.input.as_str(), p.matches.len(), p.selected_item()), ("printf", 1, Some("printf()")));
        e.key("enter", None);
        assert_eq!(shown(&e), Some(("printf() · C".into(), None)));
        assert_eq!(e.views.len(), 2, "in a pane of its own");
        let bi = e.view().buf;
        e.open_link(bi, 0);
        assert_eq!(shown(&e), Some(("EOF · C".into(), Some(1))), "at the anchor's block");
        assert_eq!((e.views.len(), e.buffers.len()), (2, 2), "in the same pane");
        e.key("backspace", None);
        assert_eq!(shown(&e).unwrap().0, "printf() · C");
        e.key("backspace", None);
        assert_eq!(e.message, "no page to go back to");

        e.docs_remove();
        e.key("enter", None);
        assert!(!state.join("docs/c").exists(), "{}", e.message);
        fs::remove_dir_all(&state).unwrap();
    }
}
