//! Markdown preview (spec 3.2, decision 0008): a buffer beside a Markdown buffer showing it
//! rendered as GitHub does. The source is parsed with pulldown-cmark into a flat list of blocks
//! (each knowing its list depth and quote) that the UI lays out; keys are the `markdown` layer's.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use image::RgbaImage;
use pulldown_cmark::{BlockQuoteKind, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::{
    anim::Smooth,
    buffer::{Buffer, Sel},
    editor::Editor,
    modal::Mode,
    syntax::Highlighted,
};

/// Longest side images are decoded to.
const IMAGE_MAX: u32 = 1600;

pub fn is_markdown(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Alert {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl Alert {
    pub fn title(self) -> &'static str {
        match self {
            Alert::Note => "Note",
            Alert::Tip => "Tip",
            Alert::Important => "Important",
            Alert::Warning => "Warning",
            Alert::Caution => "Caution",
        }
    }
}

/// Span styles, or-ed.
pub const STRONG: u8 = 1;
pub const EMPHASIS: u8 = 2;
pub const CODE: u8 = 4;
pub const STRIKE: u8 = 8;
pub const SUB: u8 = 16;
pub const SUP: u8 = 32;

/// Link targets that toggle `<details>` N instead of going anywhere (NUL is never in a URL).
const DETAILS: &str = "\0details:";

#[derive(Clone, Debug)]
pub struct Span {
    pub text: String,
    pub style: u8,
    /// Index into `Preview::links`.
    pub link: Option<usize>,
    /// A picture in a table cell (`text` is its alt text).
    pub pic: Option<Box<Pic>>,
}

/// A decoded image, filled by a thread (the UI shows "loading…" until then).
pub type Image = Arc<OnceLock<Result<RgbaImage, String>>>;

/// A local picture: its decode, alt text, and the width HTML asked for (logical pixels).
#[derive(Clone, Debug)]
pub struct Pic {
    pub image: Image,
    pub alt: String,
    pub width: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Marker {
    /// A bullet at this list depth (0 outermost).
    Bullet(u8),
    Number(u64),
    Task(bool),
}

pub enum Kind {
    Heading(u8, Vec<Span>),
    Text(Vec<Span>),
    /// A fenced or indented code block, with syntax colors when its language is known.
    Code(String, Option<Highlighted>),
    Rule,
    /// Column alignments (-1 left, 0 center, 1 right, None unset), then rows of cells, the
    /// first row the header when the flag is set.
    Table(Vec<Option<i8>>, Vec<Vec<Vec<Span>>>, bool),
    Image(Pic),
    /// The first line of a GitHub alert: its icon and title.
    AlertTitle(Alert),
    /// A `<details>` element's summary: its index in `Preview::details`, the link that toggles
    /// it, and its text.
    Summary(usize, usize, Vec<Span>),
}

/// A `<details>` element: open in the source or not, flipped by clicks on its summary, the one
/// it is in, and its opening (0 closed, 1 open) gliding.
#[derive(Clone, Copy)]
pub struct Details {
    pub open: bool,
    pub flipped: bool,
    pub parent: Option<usize>,
    pub anim: Smooth,
}

pub struct Block {
    pub kind: Kind,
    /// Source line it starts at, for following the cursor.
    pub line: usize,
    /// List depth and quote depth it sits in, and the alert around it.
    pub indent: u8,
    pub quote: u8,
    pub alert: Option<Alert>,
    /// The list item it starts.
    pub marker: Option<Marker>,
    /// Which outermost list or quote it is in (0: none), so two quotes in a row stay apart.
    pub group: u32,
    /// Centered (HTML `align="center"`).
    pub center: bool,
    /// The innermost `<details>` it is in, and the anchor a `#…` link finds it by (footnotes).
    pub details: Option<usize>,
    pub anchor: Option<String>,
}

/// What `/` looks for in a preview.
pub struct Find {
    re: regex::Regex,
    /// The match the search is at: its block, and which of the block's matches.
    pub at: (usize, usize),
    /// The UI is to bring it into view.
    pub seek: bool,
}

impl Find {
    /// The matches in `text`, one of the pieces `pieces` gives.
    pub fn hits(&self, text: &str) -> Vec<std::ops::Range<usize>> {
        self.re.find_iter(text).map(|m| m.range()).filter(|r| !r.is_empty()).collect()
    }
}

/// The text of a block in the pieces it is drawn in, each with what follows it when copied: a
/// paragraph, a code block's lines, a table's cells (those without a picture).
fn texts(kind: &Kind) -> Vec<(String, char)> {
    let join = |s: &[Span]| s.iter().map(|s| s.text.as_str()).collect::<String>();
    match kind {
        Kind::Heading(_, s) | Kind::Text(s) | Kind::Summary(_, _, s) => vec![(join(s), '\n')],
        Kind::Code(t, _) => t.split('\n').map(|l| (l.to_string(), '\n')).collect(),
        Kind::Table(_, rows, _) => rows
            .iter()
            .flat_map(|r| {
                let mut row: Vec<_> = r.iter().filter(|c| c.iter().all(|s| s.pic.is_none())).map(|c| (join(c), '\t')).collect();
                row.iter_mut().last().into_iter().for_each(|c| c.1 = '\n');
                row
            })
            .collect(),
        Kind::Rule | Kind::Image(_) | Kind::AlertTitle(_) => Vec::new(),
    }
}

/// `texts` as searched and drawn: a code block's tabs as spaces.
fn pieces(kind: &Kind) -> Vec<String> {
    let code = matches!(kind, Kind::Code(..));
    texts(kind).into_iter().map(|(t, _)| if code { untab(&t).into_owned() } else { t }).collect()
}

/// Tabs as the 4 spaces the UI draws them as.
pub fn untab(s: &str) -> std::borrow::Cow<'_, str> {
    if s.contains('\t') { s.replace('\t', "    ").into() } else { s.into() }
}

/// Char `col` of the code line `s` counted in `untab(s)`.
pub fn drawn_col(s: &str, col: usize) -> usize {
    s.chars().take(col).map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// The char of the code line `s` drawn at `col` of `untab(s)`.
fn raw_col(s: impl Iterator<Item = char>, col: usize) -> usize {
    let mut at = 0;
    s.take_while(|c| {
        at += if *c == '\t' { 4 } else { 1 };
        at <= col
    })
    .count()
}

pub struct Preview {
    /// The Markdown buffer shown; None once it closed (the last rendering stays).
    pub source: Option<usize>,
    /// The source's version last parsed.
    pub version: Option<u64>,
    pub title: String,
    pub blocks: Vec<Block>,
    pub links: Vec<String>,
    /// Decoded local images by path, kept while the text changes around them.
    pub images: HashMap<PathBuf, Image>,
    /// Each block's height as last drawn, and the width and font size it was drawn at (set by the UI,
    /// which lays out only what is in view).
    pub heights: Vec<f32>,
    pub laid: (f32, f32),
    /// Scroll from the top (points), content height and the pane's, and a line's height, all
    /// set by the UI; the commands move the target.
    pub scroll: Smooth,
    pub height: f32,
    pub page: f32,
    pub line: f32,
    /// The block last scrolled to for the source's cursor, and the fade in when opened.
    pub followed: Option<usize>,
    pub fade: Smooth,
    /// A block to scroll to (a `#heading` link), taken by the UI.
    pub goto: Option<usize>,
    pub details: Vec<Details>,
    /// Fading out before its pane closes (`markdown.preview` again).
    pub closing: bool,
    /// A docs page (docs.rs), not a file's rendering.
    pub doc: Option<crate::docs::Page>,
    /// Prowl's own help (`help.open`).
    pub help: bool,
    pub find: Option<Find>,
    /// The first block in view, set by the UI: where a new search starts.
    pub top: usize,
    /// Where each block's pieces (`texts`) start in the buffer's text (chars), which `plain` made.
    pub starts: Vec<Vec<usize>>,
    /// The part of that text in view, set by the UI: where a selection by keys starts.
    pub view: std::ops::Range<usize>,
    /// The UI is to bring the selection's moving end into view.
    pub reveal: bool,
}

impl Preview {
    fn new(source: Option<usize>, title: String) -> Self {
        Self { source, version: None, title, blocks: Vec::new(), links: Vec::new(), images: HashMap::new(), heights: Vec::new(), laid: (0.0, 0.0), scroll: Smooth::default(), height: 0.0, page: 0.0, line: 0.0, followed: None, fade: Smooth::default(), goto: None, details: Vec::new(), closing: false, doc: None, help: false, find: None, top: 0, starts: Vec::new(), view: 0..0, reveal: false }
    }

    /// A docs or man page from its HTML, at `anchor` or scrolled to `scroll`.
    pub(crate) fn page(title: String, html: &str, doc: Option<crate::docs::Page>, anchor: &str, scroll: f32, languages: &mut crate::syntax::Languages) -> Self {
        let mut p = Parsing { doc: true, ..Default::default() };
        p.html(html, 0, Path::new(""), &mut |_| Image::default());
        p.flush();
        for (i, lang) in std::mem::take(&mut p.langs) {
            if let Kind::Code(code, hl) = &mut p.blocks[i].kind {
                *hl = highlight(languages, &lang, code);
            }
        }
        for (id, b) in &p.ids {
            if let Some(b) = p.blocks.get_mut(*b) {
                b.anchor.get_or_insert_with(|| id.clone());
            }
        }
        let goto = p.ids.get(anchor).map(|b| (*b).min(p.blocks.len().saturating_sub(1)));
        Self { blocks: p.blocks, links: p.links, details: p.details, goto, doc, scroll: Smooth { value: scroll, target: scroll }, ..Self::new(None, title) }
    }

    /// Prowl's help, from its Markdown.
    pub(crate) fn help(text: &str, languages: &mut crate::syntax::Languages) -> Self {
        Self { help: true, ..Self::text("Help".into(), text, languages) }
    }

    /// A page Prowl writes itself, from its Markdown.
    pub(crate) fn text(title: String, text: &str, languages: &mut crate::syntax::Languages) -> Self {
        let mut p = Self::new(None, title);
        p.parse(text, Path::new(""), languages, &None);
        p
    }

    /// Goes to the next match of `re` (or the one before), wrapping around; from the first block in
    /// view when nothing was found yet. Returns the match's number, how many there are, and whether
    /// it wrapped; None when there is none.
    pub(crate) fn find_next(&mut self, re: &regex::Regex, forward: bool) -> Option<(usize, usize, bool)> {
        let from = self.find.as_ref().filter(|f| f.re.as_str() == re.as_str()).map(|f| f.at);
        let mut find = Find { re: re.clone(), at: (0, 0), seek: true };
        let all: Vec<_> = self.blocks.iter().enumerate().flat_map(|(i, b)| (0..pieces(&b.kind).iter().map(|t| find.hits(t).len()).sum()).map(move |n| (i, n))).collect();
        let next = match (from, forward) {
            (Some(at), true) => all.iter().position(|m| *m > at),
            (None, true) => all.iter().position(|m| m.0 >= self.top),
            (at, false) => all.iter().rposition(|m| *m < at.unwrap_or((self.top, 0))),
        };
        let i = next.or(if forward { Some(0) } else { all.len().checked_sub(1) })?;
        find.at = *all.get(i)?;
        self.open_details(find.at.0);
        self.find = Some(find);
        Some((i + 1, all.len(), next.is_none()))
    }

    /// Opens the closed `<details>` block `i` may be in.
    fn open_details(&mut self, i: usize) {
        let mut d = self.blocks[i].details;
        while let Some(j) = d {
            self.details[j].flipped = !self.details[j].open;
            d = self.details[j].parent;
        }
    }

    /// The page's text, as it is selected and copied: a blank line between blocks, none between a
    /// list's items, tabs between a table's cells. Fills `starts`.
    pub(crate) fn plain(&mut self) -> String {
        let (mut out, mut n) = (String::new(), 0);
        self.starts.clear();
        let mut before: Option<&Block> = None;
        for b in &self.blocks {
            let texts = texts(&b.kind);
            if !texts.is_empty() {
                if before.is_some_and(|p| p.indent == 0 || b.indent == 0 || p.group != b.group) {
                    out.push('\n');
                    n += 1;
                }
                before = Some(b);
            }
            let mut starts = Vec::with_capacity(texts.len());
            for (t, after) in texts {
                starts.push(n);
                n += t.chars().count() + 1;
                out += &t;
                out.push(after);
            }
            self.starts.push(starts);
        }
        out
    }

    /// The block holding char `at` of the text.
    pub fn block_of(&self, at: usize) -> Option<usize> {
        self.starts.iter().rposition(|s| s.first().is_some_and(|s| *s <= at))
    }

    /// The selection's moving end is at char `at`: into view, out of closed `<details>`.
    pub(crate) fn reveal(&mut self, at: usize) {
        if let Some(b) = self.block_of(at) {
            self.open_details(b);
            self.reveal = true;
        }
    }

    /// Where the match the search is at starts in the text.
    pub(crate) fn found_at(&self) -> Option<usize> {
        let f = self.find.as_ref()?;
        let block = self.blocks.get(f.at.0)?;
        let all = pieces(&block.kind).into_iter().enumerate().flat_map(|(i, t)| f.hits(&t).into_iter().map(|h| (i, t[..h.start].chars().count())).collect::<Vec<_>>());
        let (piece, col) = all.into_iter().nth(f.at.1)?;
        let col = if matches!(block.kind, Kind::Code(..)) { raw_col(texts(&block.kind)[piece].0.chars(), col) } else { col };
        Some(self.starts.get(f.at.0)?.get(piece)? + col)
    }

    /// The block holding source line `line`: the last one starting at or before it.
    pub fn block_at(&self, line: usize) -> Option<usize> {
        self.blocks.iter().rposition(|b| b.line <= line)
    }

    /// How far block `i` is shown (0 to 1): the product of the openings of the details it is in.
    pub fn shown(&self, i: usize) -> f32 {
        let mut k = 1.0;
        let mut d = self.blocks[i].details;
        while let Some(j) = d {
            k *= self.details[j].anim.value;
            d = self.details[j].parent;
        }
        k
    }

    fn scroll_by(&mut self, d: f32) {
        self.scroll.target = (self.scroll.target + d).clamp(0.0, (self.height - self.page).max(0.0));
    }

    /// Parses `text` (from the file in `dir`), highlighting code with `languages`, decoding new
    /// local images on threads that call `wake` when done.
    pub fn parse(&mut self, text: &str, dir: &Path, languages: &mut crate::syntax::Languages, wake: &Option<Arc<dyn Fn() + Send + Sync>>) {
        let mut images = std::mem::take(&mut self.images);
        let mut image = |path: PathBuf| -> Image {
            let new = || {
                let cell: Image = Arc::new(OnceLock::new());
                let (out, path, wake) = (cell.clone(), path.clone(), wake.clone());
                std::thread::spawn(move || {
                    let _ = out.set(crate::picture::thumbnail(&path, IMAGE_MAX));
                    if let Some(w) = wake {
                        w();
                    }
                });
                cell
            };
            images.entry(path.clone()).or_insert_with(new).clone()
        };
        let (blocks, links, details) = parse(text, dir, languages, &mut image);
        // Details the reader opened or closed stay so while the text around them changes.
        let same = details.len() == self.details.len();
        self.details = details.into_iter().zip(self.details.iter().map(Some).chain(std::iter::repeat(None))).map(|(d, old)| match old.filter(|_| same) {
            Some(o) => Details { flipped: o.flipped, anim: o.anim, ..d },
            None => Details { anim: Smooth { value: d.open as u8 as f32, target: d.open as u8 as f32 }, ..d },
        }).collect();
        // Images no longer in the text are dropped.
        let in_cell = |b: &Block| match &b.kind {
            Kind::Table(_, rows, _) => rows.iter().flatten().flatten().filter_map(|s| s.pic.as_ref()).map(|p| p.image.clone()).collect(),
            Kind::Image(p) => vec![p.image.clone()],
            _ => Vec::new(),
        };
        let used: Vec<Image> = blocks.iter().flat_map(in_cell).collect();
        images.retain(|_, i| used.iter().any(|j| Arc::ptr_eq(i, j)));
        (self.blocks, self.links, self.images) = (blocks, links, images);
        self.heights.clear();
    }
}

/// A code block's syntax colors, when its language is known.
fn highlight(languages: &mut crate::syntax::Languages, lang: &str, code: &str) -> Option<Highlighted> {
    let lang = languages.for_name(match lang.to_ascii_lowercase().as_str() { "c++" => "cpp", l => l })?.ok()?;
    let lines: Vec<String> = code.lines().map(str::to_string).collect();
    Some(crate::syntax::highlight_lines(lang, &lines))
}

/// The blocks and link targets of `text`; `image` gives a local picture's decode.
fn parse(text: &str, dir: &Path, languages: &mut crate::syntax::Languages, image: &mut dyn FnMut(PathBuf) -> Image) -> (Vec<Block>, Vec<String>, Vec<Details>) {
    let line_starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let line_of = |byte: usize| line_starts.partition_point(|&s| s <= byte) - 1;
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_GFM | Options::ENABLE_FOOTNOTES;

    let mut p = Parsing::default();
    for (ev, range) in Parser::new_ext(text, opts).into_offset_iter() {
        let line = line_of(range.start);
        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph | Tag::Heading { .. } | Tag::CodeBlock(_) | Tag::Table(_) | Tag::Item | Tag::BlockQuote(_) | Tag::List(_) | Tag::HtmlBlock => {
                    p.flush();
                    if matches!(tag, Tag::BlockQuote(_) | Tag::List(_)) && p.lists.is_empty() && p.quotes.is_empty() {
                        p.group += 1;
                    }
                    p.line = Some(line);
                    match tag {
                        Tag::Heading { level, .. } => p.heading = Some(level as u8),
                        Tag::CodeBlock(kind) => {
                            p.code = Some(match kind {
                                CodeBlockKind::Fenced(info) => info.split(|c: char| c.is_whitespace() || c == ',').next().unwrap_or("").to_string(),
                                CodeBlockKind::Indented => String::new(),
                            });
                        }
                        Tag::Table(align) => {
                            let align = align.iter().map(|a| match a {
                                pulldown_cmark::Alignment::None => None,
                                pulldown_cmark::Alignment::Left => Some(-1),
                                pulldown_cmark::Alignment::Center => Some(0),
                                pulldown_cmark::Alignment::Right => Some(1),
                            });
                            p.table = Some((align.collect(), Vec::new(), Vec::new()));
                        }
                        Tag::Item => {
                            let marker = match p.lists.last_mut() {
                                Some(Some(n)) => {
                                    *n += 1;
                                    Marker::Number(*n - 1)
                                }
                                _ => Marker::Bullet(p.lists.len().saturating_sub(1) as u8),
                            };
                            p.marker = Some(marker);
                        }
                        Tag::BlockQuote(kind) => {
                            let alert = kind.map(|k| match k {
                                BlockQuoteKind::Note => Alert::Note,
                                BlockQuoteKind::Tip => Alert::Tip,
                                BlockQuoteKind::Important => Alert::Important,
                                BlockQuoteKind::Warning => Alert::Warning,
                                BlockQuoteKind::Caution => Alert::Caution,
                            });
                            p.quotes.push(alert);
                            if let Some(a) = alert {
                                p.push(Kind::AlertTitle(a));
                            }
                        }
                        Tag::List(start) => p.lists.push(start),
                        _ => {}
                    }
                }
                Tag::FootnoteDefinition(label) => {
                    // A numbered item of its own, after a rule above the first one (as GitHub).
                    p.flush();
                    if !p.noted {
                        p.noted = true;
                        p.line = Some(line);
                        p.push(Kind::Rule);
                    }
                    p.group += 1;
                    p.line = Some(line);
                    p.marker = Some(Marker::Number(p.note(&label) as u64));
                    p.anchor = Some(format!("fn-{label}"));
                    p.lists.push(None);
                }
                Tag::Emphasis => p.style |= EMPHASIS,
                Tag::Strong => p.style |= STRONG,
                Tag::Strikethrough => p.style |= STRIKE,
                Tag::Link { dest_url, .. } => {
                    p.links.push(dest_url.to_string());
                    p.link = Some(p.links.len() - 1);
                }
                Tag::Image { dest_url, .. } => {
                    let remote = dest_url.contains("://") || dest_url.starts_with("data:");
                    if remote {
                        // shortcut: remote images (badges) show their alt text; fetch them if wanted.
                        p.alt = Some(None);
                    } else {
                        p.line.get_or_insert(line);
                        p.alt = Some(Some((dir.join(dest_url.split('#').next().unwrap_or("")), String::new())));
                    }
                }
                _ => {}
            },
            Event::End(end) => match end {
                TagEnd::Paragraph | TagEnd::Item | TagEnd::HtmlBlock => p.flush(),
                TagEnd::Heading(_) => {
                    let spans = std::mem::take(&mut p.spans);
                    let level = p.heading.take().unwrap_or(1);
                    p.push(Kind::Heading(level, spans));
                }
                TagEnd::CodeBlock => {
                    let lang = p.code.take().unwrap_or_default();
                    let code = std::mem::take(&mut p.text);
                    let code = code.strip_suffix('\n').unwrap_or(&code).to_string();
                    let hl = highlight(languages, &lang, &code);
                    p.push(Kind::Code(code, hl));
                }
                TagEnd::BlockQuote(_) => {
                    p.flush();
                    p.quotes.pop();
                }
                TagEnd::List(_) => {
                    p.flush();
                    p.lists.pop();
                }
                TagEnd::TableCell => {
                    let cell = std::mem::take(&mut p.spans);
                    if let Some(t) = &mut p.table {
                        t.2.push(cell);
                    }
                }
                TagEnd::TableHead | TagEnd::TableRow => {
                    if let Some(t) = &mut p.table {
                        let row = std::mem::take(&mut t.2);
                        t.1.push(row);
                    }
                }
                TagEnd::Table => {
                    if let Some((align, rows, _)) = p.table.take() {
                        p.push(Kind::Table(align, rows, true));
                    }
                }
                TagEnd::FootnoteDefinition => {
                    p.flush();
                    p.lists.pop();
                }
                TagEnd::Emphasis => p.style &= !EMPHASIS,
                TagEnd::Strong => p.style &= !STRONG,
                TagEnd::Strikethrough => p.style &= !STRIKE,
                TagEnd::Link => p.link = None,
                TagEnd::Image => {
                    if let Some(Some((path, alt))) = p.alt.take() {
                        p.pic(Pic { image: image(path), alt, width: None });
                    }
                }
                _ => {}
            },
            Event::Text(t) => {
                p.line.get_or_insert(line);
                match &mut p.alt {
                    Some(Some((_, alt))) => alt.push_str(&t),
                    _ if p.code.is_some() => p.text.push_str(&t),
                    _ => p.span(&t, 0),
                }
            }
            Event::Code(t) => {
                p.line.get_or_insert(line);
                p.span(&t, CODE);
            }
            Event::FootnoteReference(label) => {
                p.line.get_or_insert(line);
                let n = p.note(&label);
                p.links.push(format!("#fn-{label}"));
                let link = p.link.replace(p.links.len() - 1);
                p.span(&n.to_string(), SUP);
                p.link = link;
            }
            Event::SoftBreak => p.span(" ", 0),
            Event::HardBreak => p.span("\n", 0),
            Event::Html(h) | Event::InlineHtml(h) => p.html(&h, line, dir, image),
            Event::Rule => {
                p.flush();
                p.line = Some(line);
                p.push(Kind::Rule);
            }
            Event::TaskListMarker(done) => {
                p.marker = Some(Marker::Task(done));
            }
            _ => {}
        }
    }
    p.flush();
    (p.blocks, p.links, p.details)
}

/// The value of attribute `name` in an HTML tag's inside (`img src="a.png"`).
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    while let Some(i) = rest.find('=') {
        let key = rest[..i].trim_end().rsplit(char::is_whitespace).next().unwrap_or("");
        let after = rest[i + 1..].trim_start();
        let (value, next) = match after.chars().next() {
            Some(q @ ('"' | '\'')) => after[1..].find(q).map_or((&after[1..], ""), |j| (&after[1..j + 1], &after[j + 2..])),
            _ => after.find(char::is_whitespace).map_or((after, ""), |j| (&after[..j], &after[j..])),
        };
        if key.eq_ignore_ascii_case(name) {
            return Some(value);
        }
        rest = next;
    }
    None
}

/// HTML entities decoded: the common named ones and numeric ones.
fn entities(s: &str) -> String {
    if !s.contains('&') {
        return s.into();
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|&e| e < 10);
        let decoded = end.and_then(|e| match &rest[1..e] {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            "middot" => Some('·'),
            "copy" => Some('©'),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            n => n.strip_prefix('#').and_then(|n| n.strip_prefix(['x', 'X']).map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok())).and_then(char::from_u32),
        });
        match (decoded, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

type Row = Vec<Vec<Span>>;

#[derive(Default)]
struct Parsing {
    blocks: Vec<Block>,
    links: Vec<String>,
    spans: Vec<Span>,
    style: u8,
    link: Option<usize>,
    /// Text of the code block being read, and its language.
    text: String,
    code: Option<String>,
    heading: Option<u8>,
    /// Open lists (the next number of a numbered one), quotes (with their alert), the marker
    /// the next block takes, the line the next block starts at.
    lists: Vec<Option<u64>>,
    quotes: Vec<Option<Alert>>,
    marker: Option<Marker>,
    line: Option<usize>,
    group: u32,
    /// Alignments, rows and the row being read.
    table: Option<(Vec<Option<i8>>, Vec<Row>, Row)>,
    /// Inside an image: a local one's path and alt text, or None for a remote one (its alt
    /// text then shows as text).
    alt: Option<Option<(PathBuf, String)>>,
    /// Open HTML elements that center what is in them (`align="center"`), and the others.
    center: Vec<bool>,
    /// All `<details>` so far, the open ones (innermost last), and the summary being read.
    details: Vec<Details>,
    inside: Vec<usize>,
    summary: bool,
    /// Footnote labels numbered by first use, a rule put before the first definition, and the
    /// anchor the next block takes.
    notes: Vec<String>,
    noted: bool,
    anchor: Option<String>,
    /// A docs page (`doc_tag`): the block each id is at, the code blocks' languages, tables open in
    /// the table's cell, and whether the first row has only `<th>` so far.
    doc: bool,
    ids: HashMap<String, usize>,
    langs: Vec<(usize, String)>,
    nested: usize,
    header: bool,
}

impl Parsing {
    /// Footnote `label`'s number (from 1), numbering it when new.
    fn note(&mut self, label: &str) -> usize {
        match self.notes.iter().position(|l| l == label) {
            Some(i) => i + 1,
            None => {
                self.notes.push(label.into());
                self.notes.len()
            }
        }
    }

    fn span(&mut self, text: &str, style: u8) {
        let style = self.style | style;
        match self.spans.last_mut() {
            Some(s) if s.style == style && s.link == self.link && s.pic.is_none() => s.text.push_str(text),
            _ => self.spans.push(Span { text: text.into(), style, link: self.link, pic: None }),
        }
    }

    /// A local picture: a block of its own, or in a table its cell's content.
    fn pic(&mut self, pic: Pic) {
        if self.table.is_some() {
            self.spans.push(Span { text: pic.alt.clone(), style: self.style, link: self.link, pic: Some(Box::new(pic)) });
        } else {
            let line = self.line;
            self.flush();
            self.line = line;
            self.push(Kind::Image(pic));
        }
    }

    /// HTML as GitHub renders it: headings, paragraphs and divs (centered with
    /// `align="center"`), bold, italic, strikethrough, code, links, line breaks and pictures.
    /// Comments and other tags are hidden, their text kept.
    fn html(&mut self, html: &str, line: usize, dir: &Path, image: &mut dyn FnMut(PathBuf) -> Image) {
        let mut rest = html;
        while !rest.is_empty() {
            if let Some(r) = rest.strip_prefix("<!--") {
                rest = r.find("-->").map_or("", |i| &r[i + 3..]);
            } else if rest.starts_with('<')
                && let Some(end) = rest.find('>')
            {
                let tag = &rest[1..end];
                // Drawings and scripts: not text.
                if self.doc && let Some(n) = ["svg", "script", "style", "annotation"].iter().find(|n| tag.split(char::is_whitespace).next() == Some(n)) {
                    let close = format!("</{n}>");
                    rest = rest.find(&close).map_or("", |i| &rest[i + close.len()..]);
                    continue;
                }
                self.tag(tag, line, dir, image);
                if self.doc && let Some(id) = attr(tag, "id") {
                    self.ids.entry(entities(id)).or_insert(self.blocks.len());
                }
                rest = &rest[end + 1..];
            } else {
                let n = rest.char_indices().skip(1).find(|c| c.1 == '<').map_or(rest.len(), |c| c.0);
                self.html_text(&rest[..n], line);
                rest = &rest[n..];
            }
        }
    }

    /// Text between tags: whitespace runs as one space, none at a line's start, entities decoded.
    fn html_text(&mut self, text: &str, line: usize) {
        if self.code.is_some() {
            return self.text.push_str(&entities(text)); // in `<pre>`
        }
        let mut t = String::new();
        for (i, word) in text.split_whitespace().enumerate() {
            if i > 0 {
                t.push(' ');
            }
            t.push_str(word);
        }
        if text.starts_with(char::is_whitespace) && !self.spans.last().is_none_or(|s| s.text.ends_with(['\n', ' '])) {
            t.insert(0, ' ');
        }
        if text.ends_with(char::is_whitespace) && !t.is_empty() && !t.ends_with(' ') {
            t.push(' ');
        }
        if !t.is_empty() {
            self.line.get_or_insert(line);
            self.span(&entities(&t), 0);
        }
    }

    fn tag(&mut self, tag: &str, line: usize, dir: &Path, image: &mut dyn FnMut(PathBuf) -> Image) {
        let (close, tag) = tag.strip_prefix('/').map_or((false, tag), |t| (true, t));
        let name = tag.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
        if self.doc && self.doc_tag(&name, close, tag) {
            return;
        }
        let style = match name.as_str() {
            "b" | "strong" => STRONG,
            "i" | "em" => EMPHASIS,
            "s" | "del" | "strike" => STRIKE,
            "code" | "kbd" | "tt" => CODE,
            "sub" => SUB,
            "sup" => SUP,
            _ => 0,
        };
        if style != 0 {
            if close { self.style &= !style } else { self.style |= style }
            return;
        }
        match (name.as_str(), close) {
            ("br", _) => self.span("\n", 0),
            ("a", false) => {
                if let Some(href) = attr(tag, "href") {
                    self.links.push(entities(href));
                    self.link = Some(self.links.len() - 1);
                }
            }
            ("a", true) => self.link = None,
            ("img", _) => {
                let (src, alt) = (attr(tag, "src").unwrap_or(""), entities(attr(tag, "alt").unwrap_or("")));
                if src.contains("://") || src.starts_with("data:") {
                    self.span(&alt, 0);
                } else if !src.is_empty() {
                    self.line.get_or_insert(line);
                    let width = attr(tag, "width").and_then(|w| w.trim_end_matches("px").parse().ok());
                    self.pic(Pic { image: image(dir.join(src)), alt, width });
                }
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "div", false) => {
                self.flush();
                self.line = Some(line);
                self.center.push(attr(tag, "align").is_some_and(|a| a.eq_ignore_ascii_case("center")));
                if let Some(level) = name.strip_prefix('h') {
                    self.heading = level.parse().ok();
                }
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => {
                let spans = std::mem::take(&mut self.spans);
                let level = self.heading.take().unwrap_or(1);
                self.push(Kind::Heading(level, spans));
                self.center.pop();
            }
            ("p" | "div", true) => {
                self.flush();
                self.center.pop();
            }
            // GitHub shows a closed `<details>` as its summary alone; a click opens it.
            ("details", false) => {
                self.flush();
                let open = attr(tag, "open").is_some() || tag.split_whitespace().any(|w| w.eq_ignore_ascii_case("open"));
                self.details.push(Details { open, flipped: false, parent: self.inside.last().copied(), anim: Smooth::default() });
                self.inside.push(self.details.len() - 1);
            }
            ("details", true) => {
                self.flush();
                self.inside.pop();
            }
            ("summary", false) => {
                self.flush();
                self.line = Some(line);
                self.summary = true;
            }
            ("summary", true) if self.summary => {
                self.summary = false;
                let spans = std::mem::take(&mut self.spans);
                if let Some(&d) = self.inside.last() {
                    self.links.push(format!("{DETAILS}{d}"));
                    let link = self.links.len() - 1;
                    self.push(Kind::Summary(d, link, spans));
                }
            }
            _ => {}
        }
    }

    /// The tags a docs page has besides those of GitHub's HTML: lists, definitions, code blocks and
    /// tables. True when it handled the tag.
    fn doc_tag(&mut self, name: &str, close: bool, tag: &str) -> bool {
        if self.code.is_some() {
            match (name, close) {
                ("pre", true) => {
                    let (lang, text) = (self.code.take().unwrap_or_default(), std::mem::take(&mut self.text));
                    let text = text.trim_start_matches('\n').trim_end();
                    if self.table.is_some() || self.summary {
                        self.span(text, CODE);
                    } else {
                        self.langs.push((self.blocks.len(), lang));
                        self.push(Kind::Code(text.into(), None));
                    }
                }
                ("br", _) => self.text.push('\n'),
                _ => {}
            }
            return true;
        }
        let block = matches!(name, "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "li" | "dl" | "dt" | "dd" | "blockquote" | "pre" | "details" | "summary" | "section" | "article" | "aside" | "header" | "footer" | "figure" | "figcaption" | "caption" | "hr");
        if name == "img" {
            self.span(&entities(attr(tag, "alt").unwrap_or("")), 0);
            return true;
        }
        if self.table.is_some() {
            // A cell is one text: blocks in it start a new line, and so do rows of a table in it.
            let nested = self.nested > 0;
            match (name, close) {
                ("table", false) => self.nested += 1,
                ("table", true) if nested => self.nested -= 1,
                ("table", true) => {
                    if let Some((align, rows, _)) = self.table.take().filter(|t| !t.1.is_empty()) {
                        self.push(Kind::Table(align, rows, self.header));
                    }
                }
                ("td" | "th", false) if !nested => {
                    self.header &= name == "th" || self.table.as_ref().is_some_and(|t| !t.1.is_empty());
                    self.style |= if name == "th" { STRONG } else { 0 };
                }
                ("td" | "th", true) if !nested => {
                    self.style &= !STRONG;
                    self.trim_end();
                    let cell = std::mem::take(&mut self.spans);
                    self.table.iter_mut().for_each(|t| t.2.push(cell.clone()));
                }
                ("tr", true) if !nested => {
                    if let Some(t) = &mut self.table {
                        let row = std::mem::take(&mut t.2);
                        if row.iter().any(|c| !c.is_empty()) {
                            t.1.push(row);
                        }
                    }
                }
                ("td" | "th", true) => self.html_text(" ", 0),
                _ if block || name == "tr" => {
                    if self.spans.last().is_some_and(|s| !s.text.ends_with('\n')) {
                        self.span("\n", 0);
                    }
                    if name == "pre" {
                        self.code = Some(String::new());
                    }
                }
                _ => return false,
            }
            return true;
        }
        // Rust's pages have `<summary>` without `<details>`; in a real one headings are its text.
        if !block && name != "table" || name == "details" || name == "summary" && !self.inside.is_empty() {
            return false;
        }
        self.flush();
        match (name, close) {
            ("p" | "div", _) => return false,
            (h, _) if h.len() == 2 && h.starts_with('h') && h != "hr" => return self.summary,
            ("table", false) => (self.table, self.header, self.nested) = (Some(Default::default()), true, 0),
            ("pre", false) => self.code = Some(attr(tag, "data-language").unwrap_or("").into()),
            ("ul" | "ol" | "dd" | "blockquote", false) => {
                if self.lists.is_empty() && self.quotes.is_empty() {
                    self.group += 1;
                }
                match name {
                    "blockquote" => self.quotes.push(None),
                    _ => self.lists.push((name == "ol").then(|| attr(tag, "start").and_then(|n| n.parse().ok()).unwrap_or(1))),
                }
            }
            ("ul" | "ol" | "dd", true) => drop(self.lists.pop()),
            ("blockquote", true) => drop(self.quotes.pop()),
            ("li", false) => {
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        Marker::Number(*n - 1)
                    }
                    _ => Marker::Bullet(self.lists.len().saturating_sub(1) as u8),
                });
            }
            ("li", true) => self.marker = None,
            ("dt", false) => self.style |= STRONG,
            ("dt", true) => self.style &= !STRONG,
            ("hr", _) => self.push(Kind::Rule),
            _ => {}
        }
        true
    }

    /// Drops trailing spaces and line breaks from the text read so far.
    fn trim_end(&mut self) {
        while let Some(s) = self.spans.last_mut() {
            let t = s.text.trim_end();
            if !t.is_empty() {
                s.text.truncate(t.len());
                break;
            }
            self.spans.pop();
        }
    }

    /// The paragraph read so far becomes a block (without trailing spaces and line breaks).
    fn flush(&mut self) {
        if self.table.is_some() || self.heading.is_some() || self.summary {
            return;
        }
        self.trim_end();
        if !self.spans.is_empty() {
            let spans = std::mem::take(&mut self.spans);
            self.push(Kind::Text(spans));
        }
    }

    fn push(&mut self, kind: Kind) {
        let line = self.line.take().unwrap_or_else(|| self.blocks.last().map_or(0, |b| b.line));
        let alert = self.quotes.iter().flatten().next().copied();
        let group = if self.lists.is_empty() && self.quotes.is_empty() { 0 } else { self.group };
        // A summary sits outside its own details.
        let details = if matches!(kind, Kind::Summary(..)) { self.inside.iter().rev().nth(1) } else { self.inside.last() }.copied();
        let block = Block { kind, line, indent: self.lists.len() as u8, quote: self.quotes.len() as u8, alert, marker: self.marker.take(), group, center: self.center.iter().any(|c| *c), details, anchor: self.anchor.take() };
        self.blocks.push(block);
    }
}

/// The last char a cursor can be on.
fn rope_end(rope: &ropey::Rope) -> usize {
    rope.len_chars().saturating_sub(1)
}

impl Editor {
    /// `markdown.preview`: opens a preview of this Markdown buffer to its right, or closes the
    /// one open (from the preview or its source).
    fn toggle_preview(&mut self) {
        let mut bi = self.view().buf;
        let mut open = if self.buffers[bi].md.is_some() { Some(bi) } else { self.buffers.iter().position(|b| b.md.as_ref().is_some_and(|p| p.source == Some(bi))) };
        if let Some(p) = open.filter(|p| !self.in_view(*p)) {
            // Its pane was closed, or another one is maximized: nothing to fade out, a new one opens.
            self.max.target = 0.0;
            self.close_preview(p);
            bi = self.view().buf;
            open = None;
        }
        if let Some(p) = open {
            let pv = self.buffers[p].md.as_deref_mut().expect("checked");
            if pv.fade.value == 0.0 {
                return self.close_preview(p); // never drawn: nothing to fade
            }
            pv.closing = !pv.closing; // again while it fades out: it stays
            return;
        }
        if !self.buf().path.as_deref().is_some_and(is_markdown) {
            self.message = "not a Markdown file".into();
            return;
        }
        self.buffers.push(Buffer::preview(Box::new(Preview::new(Some(bi), format!("Preview {}", self.buf().name())))));
        let (pi, from) = (self.buffers.len() - 1, self.focus);
        self.run(|e| e.registry.get("window.split_right").expect("builtin")(e));
        self.show_buffer(pi);
        self.views[self.focus].tabs = vec![pi];
        self.focus = from;
        self.message.clear();
        self.refresh_previews();
    }

    /// Closes the preview buffer `p` and the panes showing it (the last pane stays).
    fn close_preview(&mut self, p: usize) {
        self.close_panes(p);
        self.remove_buffer(p);
        self.message.clear();
    }

    /// Reparses previews whose source changed; true when one did. Run after a frame is shown.
    pub fn refresh_previews(&mut self) -> bool {
        let mut changed = false;
        // A preview that faded out closes with its pane.
        if let Some(p) = self.buffers.iter().position(|b| b.md.as_ref().is_some_and(|p| p.closing && p.fade.value == 0.0)) {
            self.close_preview(p);
            changed = true;
        }
        for i in 0..self.buffers.len() {
            let Some(src) = self.buffers[i].md.as_ref().and_then(|p| p.source) else { continue };
            let s = &self.buffers[src];
            if self.buffers[i].md.as_ref().is_some_and(|p| p.version == Some(s.version)) {
                continue;
            }
            // shortcut: the whole file is reparsed (code highlighted again) on every change; parse only the edited blocks if long documents lag.
            let (text, version) = (s.rope.to_string(), s.version);
            let dir = s.path.as_deref().and_then(Path::parent).unwrap_or(Path::new(".")).to_path_buf();
            let mut p = self.buffers[i].md.take().expect("checked");
            p.parse(&text, &dir, &mut self.languages, &self.lsp.wake);
            p.version = Some(version);
            self.set_preview(i, p);
            changed = true;
        }
        changed
    }

    /// Buffer `bi` shows `p`; what was selected there no longer is.
    pub(crate) fn set_preview(&mut self, bi: usize, p: Box<Preview>) {
        let b = &mut self.buffers[bi];
        let (man, label) = (b.man.take(), b.label.take());
        *b = Buffer::preview(p);
        (b.man, b.label) = (man, label);
        let len = self.buffers[bi].rope.len_chars();
        for v in self.views.iter_mut().filter(|v| v.buf == bi) {
            v.sel = Sel::at(v.sel.head.min(len));
        }
        if self.view().buf == bi && matches!(self.vim.mode, Mode::Visual | Mode::VisualLine) {
            self.vim.mode = Mode::Normal;
        }
    }

    /// `markdown.select`, `markdown.select_lines`: starts a selection where the search or the last
    /// click is, else at the top of what is in view.
    fn preview_select(&mut self, lines: bool) {
        let head = self.view().sel.head;
        let Some(p) = self.preview() else { return self.message = "no preview here".into() };
        let at = if p.view.contains(&head) { head } else { p.view.start };
        if p.starts.iter().all(Vec::is_empty) {
            return self.message = "no text to select here".into();
        }
        self.vim.mode = Mode::Normal;
        self.set_sel(Sel::at(at));
        self.clamp_cursor();
        self.run_name(if lines { "mode.visual_line" } else { "mode.visual" });
    }

    /// The mouse at char `col` of the piece drawn from char `start` of view `vi`'s preview (tabs as
    /// spaces in `code`): a press puts the cursor there, a drag selects up to it.
    pub fn preview_click(&mut self, vi: usize, (start, col, code): (usize, usize, bool), drag: bool) {
        let rope = &self.buffers[self.views[vi].buf].rope;
        let start = start.min(rope.len_chars());
        let at = start + if code { raw_col(rope.chars_at(start), col) } else { col };
        if drag && self.vim.mode.is_typing() {
            self.vim.mode = Mode::Normal; // typing goes on in the code's pane, not here
        }
        self.click(vi, at.min(rope_end(rope)), drag);
    }

    /// `markdown.toggle_details`: opens or closes the `<details>` at the source's cursor (the
    /// summary's, else the innermost one the cursor is in), from the source or its preview.
    fn toggle_details(&mut self) {
        let bi = self.view().buf;
        let (src, pv) = match self.buffers[bi].md.as_deref() {
            Some(p) => (p.source, Some(bi)),
            None => (Some(bi), self.buffers.iter().position(|b| b.md.as_ref().is_some_and(|p| p.source == Some(bi)))),
        };
        let (Some(src), Some(pv)) = (src, pv) else {
            self.message = "no Markdown preview open".into();
            return;
        };
        let view = if self.view().buf == src { Some(self.view()) } else { self.views.iter().find(|v| v.buf == src) };
        let Some(head) = view.map(|v| v.sel.head) else { return };
        let line = self.buffers[src].rope.char_to_line(head);
        let p = self.buffers[pv].md.as_deref_mut().expect("checked");
        let d = p.block_at(line).and_then(|i| match p.blocks[i].kind {
            Kind::Summary(d, ..) => Some(d),
            _ => p.blocks[i].details,
        });
        match d.and_then(|d| p.details.get_mut(d)) {
            Some(d) => d.flipped = !d.flipped,
            None => self.message = "not in a <details>".into(),
        }
    }

    pub(crate) fn preview(&mut self) -> Option<&mut Preview> {
        let bi = self.view().buf;
        self.buffers[bi].md.as_deref_mut()
    }

    /// Opens link `i` of preview buffer `buf`: a web address in the browser, `#heading` in the
    /// preview, a file in Prowl (in the source's pane).
    pub fn open_link(&mut self, buf: usize, i: usize) {
        let Some(p) = self.buffers[buf].md.as_deref() else { return };
        let Some(url) = p.links.get(i).cloned() else { return };
        if url.contains("://") || url.starts_with("mailto:") {
            match std::process::Command::new("xdg-open").arg(&url).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
                Ok(_) => self.message = format!("opening {url}"),
                Err(e) => self.message = format!("xdg-open: {e}"),
            }
            return;
        }
        if let Some(d) = url.strip_prefix(DETAILS).and_then(|d| d.parse::<usize>().ok()) {
            if let Some(d) = self.buffers[buf].md.as_deref_mut().and_then(|p| p.details.get_mut(d)) {
                d.flipped = !d.flipped;
            }
            return;
        }
        if p.doc.is_some() {
            return self.docs_follow(buf, &url);
        }
        if let Some(page) = url.strip_prefix(crate::man::LINK) {
            return self.man_ex(page);
        }
        let (file, anchor) = url.split_once('#').unwrap_or((&url, ""));
        if file.is_empty() {
            // GitHub's heading ids: lowercase, spaces to dashes, punctuation dropped.
            let slug = |spans: &[Span]| {
                let t: String = spans.iter().map(|s| s.text.as_str()).collect();
                t.trim().to_lowercase().chars().filter_map(|c| if c == ' ' { Some('-') } else { (c.is_alphanumeric() || c == '-' || c == '_').then_some(c) }).collect::<String>()
            };
            match p.blocks.iter().position(|b| b.anchor.as_deref() == Some(anchor) || matches!(&b.kind, Kind::Heading(_, s) if slug(s) == anchor)) {
                Some(b) => self.buffers[buf].md.as_deref_mut().expect("checked").goto = Some(b),
                None => self.message = format!("no heading #{anchor}"),
            }
            return;
        }
        let dir = p.source.and_then(|s| self.buffers[s].path.as_deref()?.parent().map(Path::to_path_buf)).unwrap_or_default();
        let path = dir.join(file);
        if let Some(src) = p.source
            && let Some(vi) = self.views.iter().position(|v| v.buf == src)
        {
            self.focus = vi;
        }
        self.open_path(&path.to_string_lossy());
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("markdown.preview", Editor::toggle_preview),
        ("markdown.toggle_details", Editor::toggle_details),
        ("markdown.select", |e| e.preview_select(false)),
        ("markdown.select_lines", |e| e.preview_select(true)),
        ("markdown.scroll_down", |e| e.preview().into_iter().for_each(|p| p.scroll_by(3.0 * p.line))),
        ("markdown.scroll_up", |e| e.preview().into_iter().for_each(|p| p.scroll_by(-3.0 * p.line))),
        ("markdown.half_page_down", |e| e.preview().into_iter().for_each(|p| p.scroll_by(p.page / 2.0))),
        ("markdown.half_page_up", |e| e.preview().into_iter().for_each(|p| p.scroll_by(-p.page / 2.0))),
        ("markdown.page_down", |e| e.preview().into_iter().for_each(|p| p.scroll_by(p.page))),
        ("markdown.page_up", |e| e.preview().into_iter().for_each(|p| p.scroll_by(-p.page))),
        ("markdown.top", |e| e.preview().into_iter().for_each(|p| p.scroll.target = 0.0)),
        ("markdown.bottom", |e| e.preview().into_iter().for_each(|p| p.scroll.target = (p.height - p.page).max(0.0))),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_markdown() {
        let text = "# Title\n\nSome **bold** and [a link](https://x.y) ![badge](https://b/c.svg).\n\n> [!WARNING]\n> Careful.\n\n- one\n  - [x] done\n1. first\n2. second\n\n```rust\nfn main() {}\n```\n\n| a | b |\n|:-|-:|\n| 1 | 2 |\n\n![pic](img/p.png)\n\n---\n";
        let mut images = Vec::new();
        let (blocks, links, _) = parse(text, Path::new("/doc"), &mut Default::default(), &mut |p| {
            images.push(p);
            Arc::new(OnceLock::new())
        });
        let kinds: Vec<String> = blocks
            .iter()
            .map(|b| {
                let k = match &b.kind {
                    Kind::Heading(l, s) => format!("h{l} {}", s[0].text),
                    Kind::Text(s) => s.iter().map(|s| format!("{}:{}", s.style, s.text)).collect::<Vec<_>>().join("|"),
                    Kind::Code(c, _) => format!("code {c}"),
                    Kind::Rule => "rule".into(),
                    Kind::Table(a, rows, _) => format!("table {a:?} {}x{}", rows.len(), rows[0].len()),
                    Kind::Image(p) => format!("image {} {:?}", p.alt, p.width),
                    Kind::AlertTitle(a) => format!("alert {}", a.title()),
                    Kind::Summary(..) => "summary".into(),
                };
                format!("{} {}{} {:?} {:?}", b.line, b.indent, b.quote, b.marker, b.alert).to_string() + " " + &k
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "0 00 None None h1 Title",
                "2 00 None None 0:Some |1:bold|0: and |0:a link|0: badge.",
                "4 01 None Some(Warning) alert Warning",
                "5 01 None Some(Warning) 0:Careful.",
                "7 10 Some(Bullet(0)) None 0:one",
                "8 20 Some(Task(true)) None 0:done",
                "9 10 Some(Number(1)) None 0:first",
                "10 10 Some(Number(2)) None 0:second",
                "12 00 None None code fn main() {}",
                "16 00 None None table [Some(-1), Some(1)] 2x2",
                "20 00 None None image pic None",
                "22 00 None None rule",
            ]
        );
        assert_eq!(links, ["https://x.y"]);
        assert_eq!(images, [PathBuf::from("/doc/img/p.png")]);
    }

    struct NoClip;
    impl crate::editor::Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    /// Draws as the UI does: the panes in view fade, then what faded out closes.
    fn frames(e: &mut Editor) {
        let area = crate::layout::Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        for _ in 0..200 {
            let mut panes = Vec::new();
            e.step_panes(1.0 / 60.0, 100.0, area, 0.0, &mut panes);
            for (v, _) in panes {
                let b = e.views[v].buf;
                if let Some(p) = &mut e.buffers[b].md {
                    p.fade.target = if p.closing { 0.0 } else { 1.0 };
                    p.fade.step(1.0 / 60.0, 100.0);
                }
            }
            e.refresh_previews();
        }
    }

    #[test]
    fn a_closed_preview_opens_again_however_it_was_closed() {
        for close in ["space m p", "C-w l q", "C-w l C-w q", "C-w l space b d", "click x", "C-w l :", "C-w m"] {
            let mut e = Editor::new(vec![Buffer::new("# a\n", Some("/nonexistent/a.md".into()))], Box::new(NoClip));
            let keys = |e: &mut Editor, ks: &str| ks.split(' ').for_each(|k| e.key(k, None));
            let shown = |e: &Editor| e.views.iter().filter(|v| e.buffers[v.buf].md.is_some()).count();
            keys(&mut e, "space m p");
            frames(&mut e);
            assert_eq!(shown(&e), 1);
            match close {
                "click x" => e.close_tab(1, 1),
                "C-w l :" => {
                    keys(&mut e, "C-w l :");
                    e.key("q", Some("q"));
                    keys(&mut e, "enter");
                }
                _ => keys(&mut e, close),
            }
            frames(&mut e);
            if close != "C-w m" {
                assert_eq!(shown(&e), 0, "closed by {close}");
            }
            keys(&mut e, "space m p");
            frames(&mut e);
            let want = if close.ends_with("b d") { 3 } else { 2 }; // it closes the tab, and leaves the pane to the file
            let mut panes = Vec::new();
            e.step_panes(0.0, 100.0, crate::layout::Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 }, 0.0, &mut panes);
            assert_eq!((shown(&e), panes.len(), e.buffers.iter().filter(|b| b.md.is_some()).count()), (1, want, 1), "after {close}: {}", e.message);
        }
    }

    #[test]
    fn find_goes_around_and_opens_details() {
        let mut p = Preview::new(None, String::new());
        p.parse("# a word\n\n| word | x |\n|-|-|\n| no | `word` word |\n\n<details><summary>s</summary>\n\nword\n\n</details>\n\n```\n\tx\n\tword\n```\n", Path::new(""), &mut Default::default(), &None);
        let re = regex::Regex::new("word").unwrap();
        p.top = 1;
        let mut go = |forward| (p.find_next(&re, forward), p.find.as_ref().unwrap().at, p.details[0].flipped);
        assert_eq!(go(true), (Some((2, 6, false)), (1, 0), false), "from the first block in view");
        assert_eq!(go(true).1, (1, 1));
        assert_eq!(go(true).1, (1, 2));
        assert_eq!(go(true), (Some((5, 6, false)), (3, 0), true), "its details open");
        assert_eq!(go(true).1, (4, 0));
        assert_eq!(go(true), (Some((1, 6, true)), (0, 0), true));
        assert_eq!(go(false).0, Some((6, 6, true)));
        assert_eq!(p.find_next(&regex::Regex::new("zzz").unwrap(), true), None);
    }

    #[test]
    fn a_previews_text_is_selected_and_copied_not_edited() {
        let src = "# Title\n\nSome **bold** [link](x).\n\n- one\n- two\n\n```\n\tif x:\n\t\ty\n```\n\n| a | b |\n|-|-|\n| 1 | word |\n\n<details><summary>s</summary>\n\nhidden\n\n</details>\n";
        let mut e = Editor::new(vec![Buffer::new(src, Some("/nonexistent/a.md".into()))], Box::new(NoClip));
        let keys = |e: &mut Editor, ks: &str| ks.split(' ').for_each(|k| e.key(k, None));
        let yanked = |e: &Editor| e.vim.registers[&'"'].text.clone();
        keys(&mut e, "space m p");
        keys(&mut e, "C-w l");
        let text = "Title\n\nSome bold link.\n\none\ntwo\n\n\tif x:\n\t\ty\n\na\tb\n1\tword\n\ns\n\nhidden\n";
        assert_eq!(e.buf().rope.to_string(), text);
        assert!(!e.buf().dirty());
        let at = |s: &str| text.find(s).unwrap();
        e.preview().unwrap().view = at("Some")..at("one");
        keys(&mut e, "v e w e y");
        assert_eq!((yanked(&e).as_str(), e.vim.mode), ("Some bold", Mode::Normal), "from the top of the view");
        keys(&mut e, "V 2 j y");
        assert_eq!(yanked(&e), "Some bold link.\n\none\n", "from where the cursor is; counts work");
        // A drag over code, its tabs drawn as 4 spaces: from `x` to `y` on the next line.
        let line = at("\tif");
        e.preview_click(1, (line, 7, true), false);
        assert_eq!((e.view().sel.head, e.vim.mode), (line + 4, Mode::Normal));
        e.preview_click(1, (line + 7, 8, true), true);
        assert_eq!(e.mode_name(), "VISUAL");
        keys(&mut e, "y");
        assert_eq!(yanked(&e), "x:\n\t\ty");
        // The search's match, in code too, is where a selection starts.
        for (pat, word) in [("if", "if"), ("word", "word"), ("hidden", "hidden")] {
            keys(&mut e, "/");
            e.key("", Some(pat));
            keys(&mut e, "enter");
            assert_eq!(e.view().sel.head, at(word));
        }
        assert!(e.preview().unwrap().details[0].flipped, "the search opened them");
        e.preview().unwrap().view = 0..text.len();
        keys(&mut e, "v i w y");
        assert_eq!(yanked(&e), "hidden");
        // No key edits, and a command that would is undone.
        for k in ["v d escape", "v x escape", "v p escape", "v ~ escape", "i a escape"] {
            keys(&mut e, k);
            assert_eq!(e.buf().rope.to_string(), text, "{k}");
        }
        keys(&mut e, "v");
        e.run_name("op.delete");
        assert_eq!((e.buf().rope.to_string().as_str(), e.message.as_str()), (text, "a preview is not edited"));
        // The source changing under a selection ends it.
        keys(&mut e, "V");
        e.buffers[0].edit(0..src.len(), "x\n", Sel::default(), Sel::default(), None);
        assert!(e.refresh_previews());
        assert_eq!((e.buf().rope.to_string().as_str(), e.view().sel, e.vim.mode), ("x\n", Sel::at(2), Mode::Normal));
        keys(&mut e, "v escape j");
    }

    #[test]
    fn renders_github_html() {
        let text = "<h1 align=\"center\">R U P</h1>\n\n<p align=\"center\">\n  <b>Bold &amp; red.</b><br>\n  plain <a href=\"https://x.y\">link</a>\n</p>\n<!-- hidden -->\n\n<p align=\"center\">\n  <img src=\"a.webp\" alt=\"Title\" width=\"760\">\n</p>\n\n| A |\n| - |\n| <img src='b.png' alt=\"B\" width=420> |\n";
        let mut images = Vec::new();
        let (blocks, links, _) = parse(text, Path::new("/d"), &mut Default::default(), &mut |p| {
            images.push(p);
            Arc::new(OnceLock::new())
        });
        let text_of = |s: &[Span]| s.iter().map(|s| format!("{}:{}", s.style, s.text)).collect::<Vec<_>>().join("|");
        match &blocks[0].kind {
            Kind::Heading(1, s) => assert_eq!((text_of(s).as_str(), blocks[0].center), ("0:R U P", true)),
            _ => panic!("not a heading"),
        }
        match &blocks[1].kind {
            Kind::Text(s) => assert_eq!((text_of(s).as_str(), blocks[1].line, s[2].link), ("1:Bold & red.|0:\nplain |0:link", 2, Some(0))),
            _ => panic!("not text"),
        }
        match &blocks[2].kind {
            Kind::Image(p) => assert_eq!((p.alt.as_str(), p.width, blocks[2].center), ("Title", Some(760.0), true)),
            _ => panic!("not an image"),
        }
        match &blocks[3].kind {
            Kind::Table(_, rows, _) => assert_eq!(rows[1][0][0].pic.as_ref().map(|p| (p.alt.as_str(), p.width)), Some(("B", Some(420.0)))),
            _ => panic!("not a table"),
        }
        assert_eq!((blocks.len(), links.as_slice()), (4, &["https://x.y".to_string()][..]));
        assert_eq!(images, [PathBuf::from("/d/a.webp"), PathBuf::from("/d/b.png")]);
        assert_eq!(entities("a &lt;b&gt; &#65;&#x42; & c"), "a <b> AB & c");
    }

    #[test]
    fn reads_docs_pages() {
        let html = "<h1 id=\"t\">printf</h1> <table><tr><th>\n<b>Header</b> <a href=\"../x\">x</a></th></tr> <tr><td>\n<pre data-language=\"c\">int f(\n  a );\n</pre>\n</td><td><table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table></td></tr></table>\
            <ol><li><p>one</p><ul><li>in</li></ul></li><li id=\"two\">two</li></ol><dl><dt><code>k</code></dt><dd>def</dd></dl><svg><text>no</text></svg>\
            <details><summary><h3>More</h3></summary><pre data-language=\"c\"><span>a</span> &lt; b;\n\n  c</pre></details><summary id=\"s\">’quoted’</summary><img src=\"x.png\" alt=\"pic\">";
        let page = |anchor| Preview::page("t".into(), html, None, anchor, 0.0, &mut Default::default());
        let p = page("two");
        let show: Vec<String> = p
            .blocks
            .iter()
            .map(|b| {
                let spans = |s: &[Span]| s.iter().map(|s| format!("{}:{}", s.style, s.text)).collect::<Vec<_>>().join("|");
                let k = match &b.kind {
                    Kind::Heading(l, s) => format!("h{l} {}", spans(s)),
                    Kind::Text(s) => spans(s),
                    Kind::Code(c, _) => format!("code {c}"),
                    Kind::Table(_, rows, header) => format!("table {header} {}", rows.iter().map(|r| r.iter().map(|c| spans(c)).collect::<Vec<_>>().join(" || ")).collect::<Vec<_>>().join(" // ")),
                    Kind::Summary(_, _, s) => format!("summary {}", spans(s)),
                    _ => "other".into(),
                };
                format!("{} {:?} {k}", b.indent, b.marker)
            })
            .collect();
        assert_eq!(
            show,
            [
                "0 None h1 0:printf",
                "0 None table true 1:Header|0: |0:x // 4:int f(\n  a ); || 0:a b \nc",
                "1 Some(Number(1)) 0:one",
                "2 Some(Bullet(1)) 0:in",
                "1 Some(Number(2)) 0:two",
                "0 None 5:k",
                "1 None 0:def",
                "0 None summary 0:More",
                "0 None code a < b;\n\n  c",
                "0 None 0:’quoted’",
                "0 None 0:pic",
            ]
        );
        assert_eq!((p.goto, page("s").goto, p.links.first().map(String::as_str)), (Some(4), Some(9), Some("../x")));
    }

    #[test]
    fn reads_details_sub_sup_and_footnotes() {
        let text = "<details>\n<summary>More <b>info</b></summary>\n\nHidden.\n\n<details open><summary>Inner</summary>\n\nDeep.\n\n</details>\n</details>\n\nH<sub>2</sub>O x<sup>2</sup> note[^a].\n\n<div align=\"center\">\n\n| a |\n| - |\n| 1 |\n\n</div>\n\n[^a]: The note.\n";
        let (blocks, links, details) = parse(text, Path::new("/d"), &mut Default::default(), &mut |_| Arc::new(OnceLock::new()));
        let show: Vec<String> = blocks
            .iter()
            .map(|b| {
                let spans = |s: &[Span]| s.iter().map(|s| format!("{}:{}", s.style, s.text)).collect::<Vec<_>>().join("|");
                let k = match &b.kind {
                    Kind::Summary(d, l, s) => format!("summary {d} {} {}", links[*l].replace('\0', "NUL"), spans(s)),
                    Kind::Text(s) => spans(s),
                    Kind::Table(..) => format!("table centered {}", b.center),
                    Kind::Rule => "rule".into(),
                    _ => "other".into(),
                };
                format!("{:?} {:?} {:?} {k}", b.details, b.marker, b.anchor)
            })
            .collect();
        assert_eq!(
            show,
            [
                "None None None summary 0 NULdetails:0 0:More |1:info",
                "Some(0) None None 0:Hidden.",
                "Some(0) None None summary 1 NULdetails:1 0:Inner",
                "Some(1) None None 0:Deep.",
                "None None None 0:H|16:2|0:O x|32:2|0: note|32:1|0:.",
                "None None None table centered true",
                "None None None rule",
                "None Some(Number(1)) Some(\"fn-a\") 0:The note.",
            ]
        );
        assert_eq!(details.iter().map(|d| (d.open, d.parent)).collect::<Vec<_>>(), [(false, None), (true, Some(0))]);
        assert_eq!(links[2], "#fn-a");
    }

    #[test]
    fn preview_toggles_beside_its_source() {
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let mut e = Editor::new(vec![Buffer::new("# Hi\n\n[x](#two-words-ok)\n\n## Two words, OK\n", Some(PathBuf::from("/nonexistent/a.md")))], Box::new(NoClip));
        let toggle = e.registry.get("markdown.preview").unwrap();
        e.run(toggle);
        assert_eq!((e.views.len(), e.focus, e.views[1].buf, e.views[1].tabs.as_slice()), (2, 0, 1, &[1][..]), "opens to the right, focus stays");
        let p = e.buffers[1].md.as_deref().unwrap();
        assert_eq!((p.source, p.blocks.len(), e.buffers[1].name().as_str()), (Some(0), 3, "Preview a.md"));
        e.open_link(1, 0);
        e.run(e.registry.get("markdown.toggle_details").unwrap());
        assert_eq!(e.message, "not in a <details>");
        assert_eq!(e.buffers[1].md.as_ref().unwrap().goto, Some(2), "a #heading link scrolls to its heading");
        e.buffers[1].md.as_mut().unwrap().fade.value = 1.0; // drawn
        e.run(toggle);
        assert!(e.buffers[1].md.as_ref().unwrap().closing && e.views.len() == 2, "fades out first");
        e.buffers[1].md.as_mut().unwrap().fade.value = 0.0;
        assert!(e.refresh_previews());
        assert_eq!((e.views.len(), e.buffers.len(), e.focus), (1, 1, 0), "closes from the source once faded");
        e.buffers[0].path = Some(PathBuf::from("a.rs"));
        e.run(toggle);
        assert_eq!((e.views.len(), e.message.as_str()), (1, "not a Markdown file"));
    }

    #[test]
    fn toggles_details_at_the_cursor() {
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let text = "<details>\n<summary>More</summary>\n\nHidden.\n\n</details>\n";
        let mut e = Editor::new(vec![Buffer::new(text, Some(PathBuf::from("/nonexistent/a.md")))], Box::new(NoClip));
        e.run(e.registry.get("markdown.preview").unwrap());
        e.views[0].sel = crate::buffer::Sel::at(text.find("Hidden").unwrap());
        e.run(e.registry.get("markdown.toggle_details").unwrap());
        assert!(e.buffers[1].md.as_ref().unwrap().details[0].flipped, "from the source, inside");
        e.focus = 1;
        e.run(e.registry.get("markdown.toggle_details").unwrap());
        assert!(!e.buffers[1].md.as_ref().unwrap().details[0].flipped, "from the preview, again");
    }
}
