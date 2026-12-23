//! Search and substitute for the text buffer type (decision 0004): `/ ? n N * #`, `:s`, `:&`.
//! Patterns go through `vimregex`; the renderer highlights the last pattern's matches.

use regex::Regex;

use crate::{
    buffer::{Group, Sel},
    editor::Editor,
    modal::Kind,
    motion::{self, line_len},
    vimregex::{self, Opts},
};

/// First and last line of an Ex range.
type Lines = Option<(usize, usize)>;

#[derive(Default)]
pub struct Search {
    pub opts: Opts,
    /// The last pattern as typed, and whether `n` goes backward (`?`, `#`).
    pub(crate) last: Option<String>,
    /// Substitutions and lines of the last `:s`, or of all those one `:g` runs.
    pub(crate) total: (usize, usize),
    backward: bool,
    /// The count typed before the `/` or `?` being typed (`2/foo`).
    count: Option<usize>,
    /// The last pattern compiled; its matches are highlighted while `highlight` is set.
    pub regex: Option<Regex>,
    pub highlight: bool,
    /// While `/` or `?` is typed.
    live: Option<Live>,
    /// The last `:s`: pattern, replacement, flags.
    last_sub: Option<(String, String, String)>,
    /// A `:s///c` waiting for y/n/a/q/l; it takes all keys while set.
    pub confirm: Option<Confirm>,
}

/// The search as it is typed: the pattern so far and the match it leads to, and where the view was
/// before (a preview's block at the top and its last search too), put back when it ends.
struct Live {
    regex: Option<Regex>,
    at: Option<usize>,
    view: usize,
    scroll: f32,
    preview: Option<(usize, Option<crate::markdown::Find>)>,
}

impl Search {
    /// What to highlight in text buffers: the pattern being typed, else the last one searched for.
    pub fn highlighted(&self) -> Option<&Regex> {
        self.live.as_ref().and_then(|l| l.regex.as_ref()).or(self.regex.as_ref().filter(|_| self.highlight))
    }

    /// Where the match is that the `/` or `?` being typed leads to (a char, in view `vi`).
    pub fn leads_to(&self, vi: usize) -> Option<usize> {
        self.live.as_ref().filter(|l| l.view == vi).and_then(|l| l.at)
    }
}

/// `:s` with the `c` flag: the matches found up front, asked about one by one.
pub struct Confirm {
    /// Start and end byte in the text before any replacement, its expansion, its line.
    todo: Vec<(usize, usize, String, usize)>,
    next: usize,
    /// Bytes added by the replacements made so far.
    delta: isize,
    rep: String,
    done: usize,
    lines: usize,
    last_line: Option<usize>,
    /// After the last replacement (chars), and where the cursor was before the command.
    cursor: Option<usize>,
    home: usize,
}

/// Splits at the first `d` not escaped by a backslash; `\d` becomes `d`, other escapes stay.
pub(crate) fn split(s: &str, d: char) -> (String, Option<&str>) {
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some((_, n)) if n == d => out.push(d),
                Some((_, n)) => {
                    out.push('\\');
                    out.push(n);
                }
                None => out.push('\\'),
            },
            c if c == d => return (out, Some(&s[i + c.len_utf8()..])),
            c => out.push(c),
        }
    }
    (out, None)
}

/// Start byte of the next match after `at` (or the last one before it), and whether it wrapped.
fn find(re: &Regex, text: &str, at: usize, forward: bool) -> Option<(usize, bool)> {
    if forward {
        let start = text[at..].chars().next().map_or(text.len(), |c| at + c.len_utf8());
        re.find_at(text, start).map(|m| (m.start(), false)).or_else(|| re.find(text).map(|m| (m.start(), true)))
    } else {
        let before = re.find_iter(text).take_while(|m| m.start() < at).last();
        before.map(|m| (m.start(), false)).or_else(|| re.find_iter(text).last().map(|m| (m.start(), true)))
    }
}

/// Which match of `re` starts at byte `at` of `text`, and how many there are.
fn count(re: &Regex, text: &str, at: usize) -> (usize, usize) {
    re.find_iter(text).fold((0, 0), |(i, n), m| (i + (m.start() <= at) as usize, n + 1))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Editor {
    /// Makes `pat` the last search pattern; reports a bad one and returns false.
    pub(crate) fn set_pattern(&mut self, pat: &str, smart: bool) -> bool {
        match vimregex::compile(pat, &self.search.opts, None, smart) {
            Ok(re) => {
                self.search.regex = Some(re);
                self.search.last = Some(pat.into());
                self.search.highlight = true;
                true
            }
            Err(e) => {
                self.message = format!("bad pattern: {e}");
                false
            }
        }
    }

    /// The `/` or `?` prompt's text changed: highlights its matches and shows the one Enter would
    /// go to. The cursor stays.
    pub(crate) fn search_typed(&mut self) {
        let Some(p) = self.palette.as_ref().filter(|p| matches!(p.kind, crate::palette::Kind::Search | crate::palette::Kind::SearchBack)) else { return };
        if self.vim.replaying || self.vim.mc_replaying {
            return;
        }
        let forward = p.kind == crate::palette::Kind::Search;
        let (pat, _) = split(&p.input, if forward { '/' } else { '?' });
        // Half typed patterns may be wrong: the last good one stays until they are right.
        let regex = match vimregex::compile(&pat, &self.search.opts, None, true) {
            _ if pat.is_empty() => None,
            Ok(re) => Some(re),
            Err(_) => return,
        };
        self.search_typed_end(); // from where it started
        let view = self.focus;
        let mut note = String::new();
        let mut live = Live { regex, at: None, view, scroll: self.view().scroll_y.target, preview: None };
        if let Some(p) = self.preview() {
            (live.scroll, live.preview) = (p.scroll.target, Some((p.top, p.find.take())));
            if let Some(re) = &live.regex {
                p.find_next(re, forward);
            }
        } else if let Some(re) = &live.regex {
            // shortcut: copies the buffer for each letter, as `search_go` does for each search.
            let rope = &self.buf().rope;
            let text = rope.to_string();
            live.at = find(re, &text, rope.char_to_byte(self.view().sel.head), forward).map(|m| {
                let (i, n) = count(re, &text, m.0);
                note = format!("{i} of {n}");
                rope.byte_to_char(m.0)
            });
            if live.at.is_none() {
                note = "no matches".into();
            }
            if let Some(at) = live.at {
                let row = self.buf().srow_at(at);
                self.views[view].show_row(row);
            }
        }
        self.search.live = Some(live);
        if let Some(p) = &mut self.palette {
            p.note = note;
        }
    }

    /// The `:` line changed: a `:s` in it says how many matches its lines have.
    pub(crate) fn substitute_typed(&mut self) {
        let Some(line) = self.palette.as_ref().filter(|p| p.kind == crate::palette::Kind::Ex).map(|p| p.input.clone()) else { return };
        let matches = || {
            let (range, rest) = self.ex_range(&line).ok()?;
            let body = rest.strip_prefix('s')?;
            let d = body.chars().next().filter(|d| d.is_ascii_punctuation() && !"\\\"|&".contains(*d))?;
            let (pat, _) = split(&body[d.len_utf8()..], d);
            let re = vimregex::compile(&pat, &self.search.opts, None, true).ok().filter(|_| !pat.is_empty())?;
            let rope = &self.buf().rope;
            let l = rope.char_to_line(self.view().sel.head).min(motion::last_line(rope));
            let (a, b) = range.unwrap_or((l, l));
            // shortcut: copies the buffer for each letter, as `search_typed` does.
            let (lo, hi) = (rope.line_to_byte(a), rope.line_to_byte(b + 1));
            let n = re.find_iter(&rope.to_string()).skip_while(|m| m.start() < lo).take_while(|m| m.start() < hi).count();
            Some(plural(n, "match", "matches"))
        };
        let note = matches().unwrap_or_default();
        if let Some(p) = &mut self.palette {
            p.note = note;
        }
    }

    /// The `/` or `?` prompt closed (Enter searches from there): the view goes back.
    pub(crate) fn search_typed_end(&mut self) {
        let Some(l) = self.search.live.take() else { return };
        let Some(v) = self.views.get_mut(l.view) else { return };
        match (l.preview, self.buffers[v.buf].md.as_deref_mut()) {
            (Some((top, find)), Some(p)) => (p.top, p.find, p.scroll.target) = (top, find, l.scroll),
            (None, None) => v.scroll_y.target = l.scroll,
            _ => {} // another buffer is shown by now
        }
    }

    /// Enter in the `/` or `?` prompt. An empty pattern reuses the last one.
    pub(crate) fn search_prompt(&mut self, input: &str, forward: bool) {
        let (pat, rest) = split(input, if forward { '/' } else { '?' });
        if rest.is_some_and(|r| !r.is_empty()) {
            self.message = "search offsets are not supported".into();
            return self.cancel();
        }
        if !pat.is_empty() && !self.set_pattern(&pat, true) {
            return self.cancel();
        }
        self.search.backward = !forward;
        self.vim.count = self.search.count.take();
        if let Some(p) = self.preview() {
            p.find = None; // a new search starts at what is in view
        }
        self.search_go(false, None);
        self.settle();
    }

    /// `n` (or `N` with `reverse`) as a motion: count times, wrapping around the buffer. `from`
    /// replaces the cursor as the start (`*` starts at the word's beginning).
    fn search_go(&mut self, reverse: bool, from: Option<usize>) {
        let Some(re) = self.search.regex.clone() else {
            self.message = "no previous pattern".into();
            return self.fail();
        };
        self.search.highlight = true;
        let forward = self.search.backward == reverse;
        if let Some(p) = self.preview() {
            let found = p.find_next(&re, forward);
            let at = found.and_then(|_| p.found_at());
            let pat = self.search.last.as_deref().unwrap_or_default();
            self.message = match found {
                None => format!("Pattern not found: {pat}"),
                Some((i, n, wrapped)) => format!("{}{pat}   {i} of {n}{}", if forward { '/' } else { '?' }, if wrapped { ", from the other end" } else { "" }),
            };
            // The cursor goes along: a selection starts there, or grows up to it.
            if let Some(at) = at {
                let anchor = if self.vim.mode == crate::modal::Mode::Normal { at } else { self.view().sel.anchor };
                self.set_sel(Sel { anchor, head: at });
            }
            return;
        }
        // shortcut: copies the buffer for each search; search the rope's chunks if huge files make it slow.
        let text = self.buf().rope.to_string();
        let (mut found, mut wrapped) = (false, false);
        self.jump(|e| e.go(|c| {
            let mut at = c.rope.char_to_byte(from.unwrap_or(c.head));
            for _ in 0..c.n {
                let (next, w) = find(&re, &text, at, forward)?;
                (at, wrapped) = (next, wrapped | w);
            }
            found = true;
            Some((c.rope.byte_to_char(at), None, Kind::Exclusive))
        }));
        let pat = self.search.last.as_deref().unwrap_or_default();
        self.message = if found {
            let rope = &self.buf().rope;
            let (i, n) = count(&re, &text, rope.char_to_byte(self.view().sel.head));
            format!("{}{pat}   {i} of {n}{}", if forward { '/' } else { '?' }, if wrapped { ", from the other end" } else { "" })
        } else {
            format!("Pattern not found: {pat}")
        };
    }

    /// `:noh`: matches are no longer highlighted.
    pub(crate) fn search_clear(&mut self) {
        self.search.highlight = false;
        self.buffers.iter_mut().filter_map(|b| b.md.as_mut()).for_each(|p| p.find = None);
    }

    /// `*` and `#`: the keyword under or after the cursor, as a whole word.
    fn search_word(&mut self, forward: bool) {
        let rope = &self.buf().rope;
        let Some(std::ops::Range { start: s, end: e }) = word_at(rope, self.view().sel.head) else {
            self.message = "no identifier under cursor".into();
            return self.fail();
        };
        let pat = format!(r"\<{}\>", rope.slice(s..e));
        if !self.set_pattern(&pat, false) {
            return self.cancel();
        }
        self.search.backward = !forward;
        self.search_go(false, Some(s));
    }

    /// Parses an Ex range (`%`, `N`, `.`, `$`, marks (`'a`, `'<`), `+N`/`-N` offsets, `a,b`) into
    /// 0-based lines, and returns the rest of the line.
    pub(crate) fn ex_range<'a>(&self, s: &'a str) -> Result<(Lines, &'a str), String> {
        let rope = &self.buf().rope;
        let last = motion::last_line(rope);
        if let Some(rest) = s.strip_prefix('%') {
            return Ok((Some((0, last)), rest));
        }
        let cur = rope.char_to_line(self.view().sel.head).min(last);
        // Line 0 is the first one here.
        let address = |s: &mut &'a str| Ok::<_, String>(self.ex_address(s)?.map(|l| l.max(0) as usize));
        let mut rest = s;
        let Some(a) = address(&mut rest)? else { return Ok((None, s)) };
        let b = match rest.strip_prefix(',') {
            Some(r) => {
                rest = r;
                address(&mut rest)?.unwrap_or(cur)
            }
            None => a,
        };
        Ok((Some((a.min(b), a.max(b))), rest))
    }

    /// One address of a range, taken off `s`, as a 0-based line; -1 is Vim's line 0, above the first.
    pub(crate) fn ex_address(&self, s: &mut &str) -> Result<Option<isize>, String> {
        let rope = &self.buf().rope;
        let last = motion::last_line(rope) as isize;
        let cur = (rope.char_to_line(self.view().sel.head) as isize).min(last);
        let digits = |s: &mut &str| {
            let n = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
            let (d, rest) = s.split_at(n);
            *s = rest;
            d.parse::<u32>().ok().map(|n| n as isize)
        };
        let mut line = if let Some(r) = s.strip_prefix('.') {
            *s = r;
            Some(cur)
        } else if let Some(r) = s.strip_prefix('$') {
            *s = r;
            Some(last)
        } else if let Some(r) = s.strip_prefix('\'') {
            let c = r.chars().next().ok_or("a mark is missing after '")?;
            *s = &r[c.len_utf8()..];
            Some((self.mark(c).ok_or("mark not set")?.0 as isize).min(last))
        } else {
            digits(s).map(|n| n - 1)
        };
        while let Some(sign) = s.strip_prefix(['+', '-']).map(|r| {
            let sign = if s.starts_with('+') { 1 } else { -1 };
            *s = r;
            sign
        }) {
            line = Some(line.unwrap_or(cur) + sign * digits(s).unwrap_or(1));
        }
        match line {
            Some(l) if !(-1..=last).contains(&l) => Err("invalid range".into()),
            l => Ok(l),
        }
    }

    /// `:s/pattern/replacement/flags`, `:s` and `:&` (repeat without flags), `:&&` (with them).
    /// Returns false when `cmd` is not a substitute command.
    pub(crate) fn substitute(&mut self, range: Lines, cmd: &str) -> bool {
        let last = self.search.last_sub.clone();
        let (pat, rep, flags) = if let Some(more) = cmd.strip_prefix("&&") {
            let Some((p, r, f)) = last else { return self.no_sub() };
            (p, r, f + more)
        } else if let Some(body) = cmd.strip_prefix('&').or((cmd == "s").then_some("")) {
            let Some((p, r, _)) = last else { return self.no_sub() };
            (p, r, body.to_string())
        } else if let Some(body) = cmd.strip_prefix('s')
            && let Some(d) = body.chars().next().filter(|d| !d.is_alphanumeric() && !d.is_whitespace() && !"\\\"|".contains(*d))
        {
            let (pat, rest) = split(&body[d.len_utf8()..], d);
            let (rep, flags) = rest.map_or((String::new(), ""), |r| {
                let (rep, f) = split(r, d);
                (rep, f.unwrap_or(""))
            });
            (pat, rep, flags.to_string())
        } else {
            return false;
        };
        let (mut all, mut case, mut count_only, mut confirm) = (false, None, false, false);
        for f in flags.chars().filter(|c| !c.is_whitespace()) {
            match f {
                'g' => all = true,
                'i' => case = Some(true),
                'I' => case = Some(false),
                'n' => count_only = true,
                'c' => confirm = true,
                f => {
                    self.message = format!("unknown flag {f}");
                    return true;
                }
            }
        }
        let pat = if pat.is_empty() {
            match self.search.last.clone() {
                Some(p) => p,
                None => {
                    self.message = "no previous pattern".into();
                    return true;
                }
            }
        } else {
            pat
        };
        if !self.set_pattern(&pat, true) {
            return true;
        }
        let re = match vimregex::compile(&pat, &self.search.opts, case, true) {
            Ok(re) => re,
            Err(e) => {
                self.message = format!("bad pattern: {e}");
                return true;
            }
        };
        self.search.last_sub = Some((pat.clone(), rep.clone(), flags.replace(['n', ' '], "")));
        let rope = &self.buf().rope;
        let (a, b) = range.unwrap_or_else(|| {
            let l = rope.char_to_line(self.view().sel.head).min(motion::last_line(rope));
            (l, l)
        });
        let text = rope.to_string();
        let lo = rope.line_to_byte(a);
        let mut todo = Vec::new();
        let (mut lines, mut last_line) = (0, None);
        for caps in re.captures_iter(&text) {
            let m = caps.get(0).expect("group 0 always matches");
            if m.start() < lo {
                continue;
            }
            let line = rope.byte_to_line(m.start());
            if line > b {
                break;
            }
            // As in Vim, after other matches on the line its end is no empty match (`:s/x*/-/g`).
            let empty_end = m.is_empty() && text.as_bytes().get(m.end()).is_none_or(|c| *c == b'\n');
            if last_line == Some(line) && (!all || empty_end) {
                continue;
            }
            lines += (last_line != Some(line)) as usize;
            last_line = Some(line);
            let mut exp = String::new();
            vimregex::replace(&rep, &caps, &mut exp);
            // The file's last line break stays, whatever matches it.
            todo.push((m.start(), m.end().min(text.len() - text.ends_with('\n') as usize), exp, line));
        }
        let count = todo.len();
        if count == 0 || count_only {
            self.message = if count == 0 { format!("Pattern not found: {pat}") } else { format!("{} on {}", plural(count, "match", "matches"), plural(lines, "line", "lines")) };
            return true;
        }
        let bi = self.view().buf;
        if confirm {
            self.buffers[bi].seal();
            // shortcut: matches are found once, before any replacement; a pattern whose context (^, \<) a replacement changes may differ from Vim.
            let home = self.view().sel.head;
            self.search.confirm = Some(Confirm { todo, next: 0, delta: 0, rep, done: 0, lines: 0, last_line: None, cursor: None, home });
            self.confirm_ask();
            return true;
        }
        let mut out = String::new();
        let mut copied = todo[0].0;
        for (s, e, exp, _) in &todo {
            out.push_str(&text[copied..*s]);
            out.push_str(exp);
            copied = *e;
        }
        let last_at = out.len() - (copied - todo[count - 1].1);
        let (start, end) = (rope.byte_to_char(todo[0].0), rope.byte_to_char(copied));
        let cursor = start + out[..last_at].chars().count();
        self.buffers[bi].seal();
        self.edit_at(start..end, &out, cursor, None);
        self.buffers[bi].seal();
        let rope = &self.buf().rope;
        self.set_sel(Sel::at(motion::first_non_blank(rope, rope.char_to_line(cursor))));
        let t = &mut self.search.total;
        *t = if self.vim.each.is_some() { (t.0 + count, t.1 + lines) } else { (count, lines) };
        self.message = format!("{} on {}", plural(t.0, "substitution", "substitutions"), plural(t.1, "line", "lines"));
        true
    }

    /// Moves to the next match of a confirmed `:s` and asks, or ends it when none is left.
    fn confirm_ask(&mut self) {
        let Some(c) = &self.search.confirm else { return };
        match c.todo.get(c.next) {
            Some((s, ..)) => {
                let at = self.buf().rope.byte_to_char((*s as isize + c.delta) as usize);
                self.message = format!("replace with {} (y/n/a/q/l)?", c.rep);
                self.set_sel(Sel::at(at));
            }
            None => self.confirm_answer('q'),
        }
    }

    /// y: replace and go on, n: skip, a: replace this and the rest, l: replace this and stop, q: stop.
    fn confirm_answer(&mut self, answer: char) {
        let Some(mut c) = self.search.confirm.take() else { return };
        let n = match answer {
            'y' | 'l' => 1,
            'a' => c.todo.len() - c.next,
            _ => 0,
        };
        for _ in 0..n {
            let (s, e, exp, line) = &c.todo[c.next];
            let rope = &self.buf().rope;
            let (cs, ce) = (rope.byte_to_char((*s as isize + c.delta) as usize), rope.byte_to_char((*e as isize + c.delta) as usize));
            let after = cs + exp.chars().count();
            self.edit_at(cs..ce, exp, after, Some(Group::Substitute));
            c.delta += exp.len() as isize - (e - s) as isize;
            c.lines += (c.last_line != Some(*line)) as usize;
            (c.last_line, c.cursor, c.done, c.next) = (Some(*line), Some(after), c.done + 1, c.next + 1);
        }
        c.next += (answer == 'n') as usize;
        if answer == 'y' || answer == 'n' {
            self.search.confirm = Some(c);
            return self.confirm_ask();
        }
        let bi = self.view().buf;
        self.buffers[bi].seal();
        let rope = &self.buf().rope;
        let to = c.cursor.map_or(c.home, |at| motion::first_non_blank(rope, rope.char_to_line(at)));
        self.set_sel(Sel::at(to));
        self.message = format!("{} on {}", plural(c.done, "substitution", "substitutions"), plural(c.lines, "line", "lines"));
    }

    fn no_sub(&mut self) -> bool {
        self.message = "no previous substitute".into();
        true
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    use crate::palette::Kind as P;
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("search.forward", |e| {
            e.search.count = e.vim.count.take();
            e.open_palette(P::Search);
        }),
        ("search.backward", |e| {
            e.search.count = e.vim.count.take();
            e.open_palette(P::SearchBack);
        }),
        ("search.next", |e| e.search_go(false, None)),
        ("search.prev", |e| e.search_go(true, None)),
        ("search.word_next", |e| e.search_word(true)),
        ("search.word_prev", |e| e.search_word(false)),
        ("search.clear", Editor::search_clear),
        ("edit.substitute", |e| e.command_line("s/")),
        ("substitute.yes", |e| e.confirm_answer('y')),
        ("substitute.no", |e| e.confirm_answer('n')),
        ("substitute.all", |e| e.confirm_answer('a')),
        ("substitute.last", |e| e.confirm_answer('l')),
        ("substitute.quit", |e| e.confirm_answer('q')),
        ("edit.substitute_repeat", |e| {
            e.substitute(None, "&");
        }),
    ];
    m.extend(cmds.iter().copied());
}

/// The identifier under or after `head` on its line, as `*` takes it.
pub(crate) fn word_at(rope: &ropey::Rope, head: usize) -> Option<std::ops::Range<usize>> {
    let l = rope.char_to_line(head);
    let (start, end) = (rope.line_to_char(l), rope.line_to_char(l) + line_len(rope, l));
    let kw = |i: usize| rope.char(i).is_alphanumeric() || rope.char(i) == '_';
    let mut s = (head..end).find(|&i| kw(i))?;
    while s > start && kw(s - 1) {
        s -= 1;
    }
    Some(s..(s..end).find(|&i| !kw(i)).unwrap_or(end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{buffer::Buffer, editor::Clipboard};

    struct Mem;
    impl Clipboard for Mem {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    fn ed(text: &str) -> Editor {
        let mut e = Editor::new(vec![Buffer::new(text, None)], Box::new(Mem));
        e.views[0].rows = 10;
        e
    }

    /// One char per key, `<cr>`/`<esc>` for Enter/Escape (as in modal.rs tests).
    fn keys(e: &mut Editor, s: &str) {
        let mut rest = s;
        while let Some(c) = rest.chars().next() {
            let (key, text, n) = match rest {
                r if r.starts_with("<cr>") => ("enter".to_string(), None, 4),
                r if r.starts_with("<esc>") => ("escape".to_string(), None, 5),
                _ => (if c == ' ' { "space".into() } else { c.to_string() }, Some(c.to_string()), c.len_utf8()),
            };
            e.key(&key, text.as_deref());
            rest = &rest[n..];
        }
    }

    fn text(e: &Editor) -> String {
        e.buf().rope.to_string()
    }

    fn cursor(e: &Editor) -> (usize, usize) {
        motion::line_col(&e.buf().rope, e.view().sel.head)
    }

    #[test]
    fn search_next_prev_wrap_and_reuse() {
        let mut e = ed("foo bar\nbar foo\nfoo\n");
        keys(&mut e, "/bar<cr>");
        assert_eq!(cursor(&e), (0, 4));
        keys(&mut e, "n");
        assert_eq!(cursor(&e), (1, 0));
        keys(&mut e, "n");
        assert_eq!(cursor(&e), (0, 4));
        assert_eq!(e.message, "/bar   1 of 2, from the other end");
        keys(&mut e, "N");
        assert_eq!(cursor(&e), (1, 0));
        keys(&mut e, "?foo<cr>");
        assert_eq!(cursor(&e), (0, 0));
        keys(&mut e, "n");
        assert_eq!(cursor(&e), (2, 0), "? wraps to the bottom, n keeps going backward");
        keys(&mut e, "gg/<cr>");
        assert_eq!(cursor(&e), (1, 4), "empty pattern reuses the last one, forward this time");
        keys(&mut e, "gg2n");
        assert_eq!(cursor(&e), (2, 0), "count");
        keys(&mut e, "/nope<cr>");
        assert_eq!((cursor(&e), e.message.as_str()), ((2, 0), "Pattern not found: nope"));
        keys(&mut e, r"/\1<cr>");
        assert!(e.message.contains("backreferences"));
    }

    #[test]
    fn a_prompt_counts_matches_as_it_is_typed() {
        let mut e = ed("foo bar\nbar foo\nfoo\n");
        let note = |e: &Editor| e.palette.as_ref().unwrap().note.clone();
        keys(&mut e, "/foo");
        assert_eq!(note(&e), "2 of 3");
        keys(&mut e, "x");
        assert_eq!(note(&e), "no matches");
        keys(&mut e, "<esc>:%s/foo");
        assert_eq!(note(&e), "3 matches");
        keys(&mut e, "<esc>:s/foo/x/g");
        assert_eq!(note(&e), "1 match", "this line only");
        keys(&mut e, "<esc>:set");
        assert_eq!(note(&e), "");
    }

    #[test]
    fn matches_show_while_typing() {
        let mut e = ed(&format!("foo\n{}bar foo\n", "x\n".repeat(50)));
        e.views[0].rows = 10;
        let state = |e: &Editor| (e.search.highlighted().map(|r| r.as_str().to_string()).is_some(), e.search.leads_to(0).map(|c| e.buf().rope.char_to_line(c)), e.view().scroll_y.target, cursor(e));
        keys(&mut e, "/bar");
        assert_eq!(state(&e), (true, Some(51), 42.0, (0, 0)), "in view, the cursor still where it was");
        keys(&mut e, r"\(");
        assert_eq!(state(&e), (true, Some(51), 42.0, (0, 0)), "half typed: the last good pattern");
        keys(&mut e, "<esc>");
        assert_eq!(state(&e), (false, None, 0.0, (0, 0)), "Esc: as it was");
        keys(&mut e, "/barx");
        assert_eq!(state(&e), (true, None, 0.0, (0, 0)), "no match: nothing moves");
        e.run_name("palette.backspace");
        assert_eq!(state(&e).1, Some(51));
        keys(&mut e, "<cr>");
        assert_eq!((state(&e), e.search.live.is_none()), ((true, None, 42.0, (51, 0)), true), "Enter goes there");
        keys(&mut e, "d?foo<cr>");
        assert!(e.search.live.is_none() && cursor(&e) == (0, 0), "as an operator's motion too");
    }

    #[test]
    fn smartcase_star_and_operators() {
        let mut e = ed("Foo foo\nfoo.bar foobar\n");
        e.search.opts.ignorecase = true;
        keys(&mut e, "/foo<cr>");
        assert_eq!(cursor(&e), (0, 4), "ignorecase");
        keys(&mut e, "gg/Foo<cr>");
        assert_eq!(cursor(&e), (0, 0), "smartcase: uppercase matches case (wraps to the only match)");
        keys(&mut e, "j*");
        assert_eq!(cursor(&e), (0, 0), "* finds whole words only, ignorecase without smartcase");
        keys(&mut e, "#");
        assert_eq!(cursor(&e), (1, 0));
        keys(&mut e, "ggd/bar<cr>");
        assert_eq!(text(&e), "bar foobar\n", "search as a motion, exclusive");
        keys(&mut e, "u");
        keys(&mut e, "ggd/x<cr>");
        assert_eq!(text(&e), "Foo foo\nfoo.bar foobar\n", "operator with no match does nothing");
        assert!(e.vim.pending.is_empty() && e.message.contains("not found"));
    }

    #[test]
    fn substitute_ranges_and_flags() {
        let src = "a a\na a\na a\na a\n";
        let mut e = ed(src);
        keys(&mut e, ":%s/a/b/g<cr>");
        assert_eq!(text(&e), "b b\nb b\nb b\nb b\n");
        assert_eq!(e.message, "8 substitutions on 4 lines");
        assert_eq!(cursor(&e), (3, 0));
        keys(&mut e, "u");
        assert_eq!(text(&e), src, "one undo step");
        keys(&mut e, "gg:s/a/b/<cr>");
        assert_eq!(text(&e), "b a\na a\na a\na a\n", "first match only");
        keys(&mut e, ":2,3s/a/c/g<cr>");
        assert_eq!(text(&e), "b a\nc c\nc c\na a\n");
        keys(&mut e, ":.,$s/c/d/<cr>");
        assert_eq!(text(&e), "b a\nc c\nd c\na a\n", "from the cursor line (3) to the end");
        keys(&mut e, "ggjVj:s/c/e/g<cr>");
        assert_eq!(text(&e), "b a\ne e\nd e\na a\n", "'<,'> from Visual mode");
        keys(&mut e, "G:'<,'>s/e/f/<cr>");
        assert_eq!(text(&e), "b a\nf e\nd f\na a\n", "the marks outlive Visual mode");
        keys(&mut e, "G:-1,.s/[da]/x<cr>");
        assert_eq!(text(&e), "b a\nf e\nx f\nx a\n", "offsets, no closing delimiter");
        keys(&mut e, ":%s/X/y/gn<cr>");
        assert_eq!((text(&e).as_str(), e.message.as_str()), ("b a\nf e\nx f\nx a\n", "Pattern not found: X"));
        keys(&mut e, ":%s/X/y/gi<cr>");
        assert_eq!(text(&e), "b a\nf e\ny f\ny a\n", "i flag");
        keys(&mut e, ":%s/a\\C/y/gI<cr>");
        assert_eq!(text(&e), "b y\nf e\ny f\ny y\n");
        keys(&mut e, ":%s/y/z/gn<cr>");
        assert_eq!((text(&e).as_str(), e.message.as_str()), ("b y\nf e\ny f\ny y\n", "4 matches on 3 lines"));
        keys(&mut e, ":9s/y/z/<cr>");
        assert_eq!(e.message, "invalid range");
    }

    #[test]
    fn substitute_with_confirm() {
        let src = "a a\na a\na\n";
        let mut e = ed(src);
        keys(&mut e, ":%s/a/bb/gc<cr>");
        assert_eq!((cursor(&e), e.message.as_str()), ((0, 0), "replace with bb (y/n/a/q/l)?"));
        keys(&mut e, "xy");
        assert_eq!((text(&e).as_str(), cursor(&e)), ("bb a\na a\na\n", (0, 3)), "other keys do nothing");
        keys(&mut e, "ny");
        assert_eq!((text(&e).as_str(), cursor(&e)), ("bb a\nbb a\na\n", (1, 3)));
        keys(&mut e, "ny");
        assert_eq!(text(&e), "bb a\nbb a\nbb\n");
        assert!(e.search.confirm.is_none(), "ends after the last match");
        assert_eq!(e.message, "3 substitutions on 3 lines");
        keys(&mut e, "u");
        assert_eq!(text(&e), src, "one undo step");
        keys(&mut e, ":%s/a/c/c<cr>nl");
        assert_eq!(text(&e), "a a\nc a\na\n", "without g: one match per line; l replaces and stops");
        keys(&mut e, "gg:%s/a/d/gc<cr>ya");
        assert_eq!(text(&e), "d d\nc d\nd\n", "a replaces the rest");
        keys(&mut e, ":%s/d/e/gc<cr>y<esc>");
        assert_eq!((text(&e).as_str(), e.message.as_str()), ("e d\nc d\nd\n", "1 substitution on 1 line"), "Esc stops");
    }

    #[test]
    fn substitute_delimiters_groups_and_repeat() {
        let mut e = ed("path/to/file x=1\n");
        keys(&mut e, r":s#/#\\#g<cr>");
        assert_eq!(text(&e), "path\\to\\file x=1\n", "alternate delimiter");
        keys(&mut e, r":s/\\/\//<cr>");
        assert_eq!(text(&e), "path/to\\file x=1\n", "escaped delimiter");
        keys(&mut e, r":s/\(\w\)=\(\d\)/\2=\1 [&]/<cr>");
        assert_eq!(text(&e), "path/to\\file 1=x [x=1]\n");
        keys(&mut e, r":s/ /\r\t/g<cr>");
        assert_eq!(text(&e), "path/to\\file\n\t1=x\n\t[x=1]\n");
        assert_eq!(cursor(&e), (2, 1), "cursor on the last substituted line");
        let mut e = ed("ab ab\nab ab\n");
        keys(&mut e, ":s/ab/X/g<cr>j:&<cr>");
        assert_eq!(text(&e), "X X\nX ab\n", ":& drops the flags");
        keys(&mut e, ":&&<cr>");
        assert_eq!(text(&e), "X X\nX X\n", ":&& keeps them");
        let mut e = ed("foo foo\nfoo\n");
        keys(&mut e, "/foo<cr>:%s//bar/<cr>");
        assert_eq!(text(&e), "bar foo\nbar\n", "empty pattern reuses the last search");
        keys(&mut e, "gg0&");
        assert_eq!(text(&e), "bar bar\nbar\n", "& in Normal mode repeats :s on the line");
    }

    #[test]
    fn classes_stay_on_their_line() {
        for (cmd, want) in [
            (r":%s/\s\+$//", "one\n\n\ntwo\n"),
            (r":%s/\W\+$//", "one\n\n\ntwo\n"),
            (r":%s/[^e]\+$/X/", "oneX\n\n\nX\n"),
            (r":%s/x*/-/g", "-o-n-e- - \n-\n-\n-t-w-o\n"),
            (r":%s/\n//", "one  two\n"),
        ] {
            let mut e = ed("one  \n\n\ntwo\n");
            keys(&mut e, &format!("{cmd}<cr>"));
            assert_eq!(text(&e), want, "{cmd}");
        }
    }

    #[test]
    fn unicode_matches_and_replaces() {
        let mut e = ed("zażółć gęślą jaźń\n🦀 ok 🦀\n");
        keys(&mut e, "/gęś<cr>");
        assert_eq!(cursor(&e), (0, 7));
        keys(&mut e, ":%s/ź\\|🦀/Ž/g<cr>");
        assert_eq!(text(&e), "zażółć gęślą jaŽń\nŽ ok Ž\n");
        keys(&mut e, "gg/ń<cr>");
        assert_eq!(cursor(&e), (0, 16));
    }
}
