//! `:` commands on lines, as Vim's: `:d :y :m :t :j :> :< :pu :sort`, and `:g`, `:v` and `:normal`,
//! which run a command or keys at each of many lines.

use crate::{
    buffer::{Group, Sel},
    editor::Editor,
    modal::{Mode, Op, Reg},
    motion::{first_non_blank, last_line, line_len},
    vimregex,
};

/// Each command's name and the shortest form Vim takes.
const COMMANDS: [(&str, usize); 11] =
    [("copy", 2), ("delete", 1), ("global", 1), ("join", 1), ("move", 1), ("normal", 4), ("put", 2), ("sort", 3), ("t", 1), ("vglobal", 1), ("yank", 1)];

/// A register's letter and a count, each optional: `a 3`.
fn register_and_count(arg: &str) -> Option<(Option<char>, Option<usize>)> {
    let first = arg.chars().next().filter(|c| c.is_ascii_alphabetic() || "\"-+*_".contains(*c));
    let rest = arg[first.map_or(0, char::len_utf8)..].trim();
    let count = if rest.is_empty() { None } else { Some(rest.parse().ok().filter(|n| *n > 0)?) };
    Some((first, count))
}

impl Editor {
    /// Runs `line` when it is one of these commands. `range`: the lines typed before it; `top`: the
    /// range was line 0, which only `:put` takes.
    pub(crate) fn ex_lines(&mut self, range: Option<(usize, usize)>, line: &str, top: bool) -> bool {
        let word = line.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(line.len());
        let (word, mut arg) = line.split_at(word);
        let shift = line.chars().next().filter(|c| matches!(c, '<' | '>'));
        let name = match COMMANDS.iter().find(|(name, min)| word.len() >= *min && name.starts_with(word)) {
            Some((name, _)) => *name,
            None if shift.is_some() => "",
            None => return false,
        };
        let bang = matches!(name, "global" | "normal" | "put" | "sort") && arg.starts_with('!');
        arg = &arg[bang as usize..];
        if self.buf().special() {
            self.message = "no lines to change here".into();
            return true;
        }
        let rope = &self.buf().rope;
        let last = last_line(rope);
        let cur = rope.char_to_line(self.view().sel.head).min(last);
        let (a, b) = range.unwrap_or((cur, cur));
        let done = match name {
            "global" | "vglobal" => self.ex_global(range.unwrap_or((0, last)), arg, bang || name == "vglobal"),
            // What follows is keys: a blank before them is no part of them.
            "normal" => match (arg.strip_prefix(' '), range) {
                (None | Some(""), _) => Err("keys are missing: :normal A;".into()),
                (Some(keys), None) => {
                    self.play(keys);
                    Ok(())
                }
                (Some(keys), Some(_)) => self.each_line((a..=b).collect(), |e| e.play(keys)),
            },
            "delete" | "yank" => match register_and_count(arg.trim()) {
                None => Err(format!("not a register or a count: {}", arg.trim())),
                Some((register, count)) => {
                    let (a, b) = count.map_or((a, b), |n| (b, (b + n - 1).min(last)));
                    let sel = self.view().sel;
                    self.select_line(a);
                    self.vim.register = register;
                    self.apply_op(if name == "yank" { Op::Yank } else { Op::Delete }, self.lines(a, b), true);
                    if name == "yank" {
                        self.set_sel(sel);
                    }
                    Ok(())
                }
            },
            "put" => self.ex_put(b, arg.trim(), bang || top),
            "join" if arg.trim().is_empty() => {
                self.select_line(a);
                self.vim.count = Some(b - a + 1);
                self.join();
                Ok(())
            }
            "sort" => self.ex_sort(range.unwrap_or((0, last)), arg.trim(), bang),
            "" if line.trim_end().chars().all(|c| Some(c) == shift) => {
                self.shift_lines(self.lines(a, b), shift == Some('<'), line.trim_end().len());
                self.select_line(b);
                Ok(())
            }
            "move" | "t" | "copy" => self.ex_move((a, b), arg.trim(), name == "move"),
            _ => Err(format!("not a command: {}", line.trim())),
        };
        if let Err(e) = done {
            self.vim.failed = true;
            self.message = e;
        }
        self.clamp_cursor();
        true
    }

    /// Chars of lines `a..=b`, with the last one's break.
    fn lines(&self, a: usize, b: usize) -> std::ops::Range<usize> {
        let rope = &self.buf().rope;
        rope.line_to_char(a)..rope.line_to_char((b + 1).min(rope.len_lines()))
    }

    /// The cursor to line `l`'s first non-blank.
    fn select_line(&mut self, l: usize) {
        let to = first_non_blank(&self.buf().rope, l.min(last_line(&self.buf().rope)));
        self.set_sel(Sel::at(to));
    }

    /// `:m` and `:t`: lines `a..=b` below the line `to` names, line 0 being above the first.
    fn ex_move(&mut self, (a, b): (usize, usize), to: &str, cut: bool) -> Result<(), String> {
        let mut rest = to;
        let to = self.ex_address(&mut rest)?.filter(|_| rest.is_empty()).ok_or("where to? a line is missing: :m0 :m$ :m+1")?;
        let mut at = (to + 1) as usize; // the line they go before
        if cut && (a + 1..=b).contains(&at) {
            return Err("the lines cannot go between themselves".into());
        }
        let n = b - a + 1;
        if cut && (at == a || at == b + 1) {
            self.select_line(b);
            return Ok(());
        }
        let r = self.lines(a, b);
        let mut text = self.buf().rope.slice(r.clone()).to_string();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let bi = self.view().buf;
        let step = self.buf().step();
        self.buffers[bi].seal();
        // Two edits, so that marks on the other lines stay with them.
        if cut {
            self.cut_lines(a, b, None);
            at -= if at > b { n } else { 0 };
        }
        self.insert_lines(at, &text, None);
        self.buffers[bi].join_since(step);
        self.select_line(at + n - 1);
        Ok(())
    }

    /// Deletes lines `a..=b`; the last ones with the break before them.
    pub(crate) fn cut_lines(&mut self, a: usize, b: usize, group: Option<Group>) {
        let mut r = self.lines(a, b);
        if r.start > 0 && !self.buf().rope.slice(r.clone()).to_string().ends_with('\n') {
            r.start -= 1;
        }
        self.edit_at(r.clone(), "", r.start, group);
    }

    /// Puts whole lines `text` before line `at`.
    pub(crate) fn insert_lines(&mut self, at: usize, text: &str, group: Option<Group>) {
        let rope = &self.buf().rope;
        if at > last_line(rope) && rope.len_chars() > 0 && rope.char(rope.len_chars() - 1) != '\n' {
            let end = rope.len_chars();
            return self.edit_at(end..end, &format!("\n{}", text.trim_end_matches('\n')), end, group);
        }
        let to = rope.line_to_char(at.min(rope.len_lines()));
        self.edit_at(to..to, text, to, group);
    }

    /// `:pu x`: a register's text on lines of its own below line `l`, or above it.
    fn ex_put(&mut self, l: usize, arg: &str, above: bool) -> Result<(), String> {
        let Some((register, None)) = register_and_count(arg) else { return Err(format!("not a register: {arg}")) };
        let name = register.unwrap_or('"');
        let reg = self.read_register(name).filter(|r| !r.text.is_empty()).ok_or(format!("register {name} is empty"))?;
        let mut text = reg.text;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let n = text.matches('\n').count();
        let bi = self.view().buf;
        self.buffers[bi].seal();
        self.select_line(l);
        self.put(Reg { text, linewise: true, ..Reg::default() }, 1, above);
        self.select_line(if above { l } else { l + 1 } + n - 1);
        Ok(())
    }

    /// `:sort`: `!` the other way round, `n` by the first number in each line, `i` ignoring case, `u` each once.
    fn ex_sort(&mut self, (a, b): (usize, usize), flags: &str, reverse: bool) -> Result<(), String> {
        if let Some(c) = flags.chars().find(|c| !"niu ".contains(*c)) {
            return Err(format!("unknown flag {c} (:sort takes n, i and u)"));
        }
        let has = |c| flags.contains(c);
        let rope = &self.buf().rope;
        let r = rope.line_to_char(a)..rope.line_to_char(b) + line_len(rope, b);
        let old = rope.slice(r.clone()).to_string();
        // A line's number, those without one first, and what it is compared by.
        let key = |l: &str| {
            let number = has('n').then(|| {
                let at = l.find(|c: char| c.is_ascii_digit())?;
                let digits = l[at..].find(|c: char| !c.is_ascii_digit()).map_or(l.len(), |n| at + n);
                l[at - l[..at].ends_with('-') as usize..digits].parse::<i128>().ok()
            });
            let text = if has('n') { String::new() } else if has('i') { l.to_lowercase() } else { l.to_string() };
            (number, text)
        };
        let mut lines: Vec<_> = old.split('\n').map(|l| (key(l), l)).collect();
        lines.sort_by(|x, y| if reverse { y.0.cmp(&x.0) } else { x.0.cmp(&y.0) });
        if has('u') {
            lines.dedup_by(|x, y| x.0 == y.0);
        }
        let new = lines.iter().map(|l| l.1).collect::<Vec<_>>().join("\n");
        if new != old {
            let bi = self.view().buf;
            self.buffers[bi].seal();
            self.edit_at(r.clone(), &new, r.start, None);
        }
        self.select_line(a);
        Ok(())
    }

    /// `:g/pattern/command`: the command at each line that matches, or (`:v`, `:g!`) that does not.
    fn ex_global(&mut self, (a, b): (usize, usize), arg: &str, not: bool) -> Result<(), String> {
        let d = arg.chars().next().filter(|d| !d.is_alphanumeric() && !d.is_whitespace() && !"\\\"|".contains(*d)).ok_or("a pattern is missing: :g/pattern/command")?;
        let (pat, cmd) = crate::search::split(&arg[d.len_utf8()..], d);
        let pat = if pat.is_empty() { self.search.last.clone().ok_or("no previous pattern")? } else { pat };
        if !self.set_pattern(&pat, true) {
            return Err(std::mem::take(&mut self.message));
        }
        let re = vimregex::compile(&pat, &self.search.opts, None, true)?;
        let rope = &self.buf().rope;
        let lines: Vec<usize> = (a..=b).filter(|&l| re.is_match(&rope.slice(rope.line_to_char(l)..rope.line_to_char(l) + line_len(rope, l)).to_string()) != not).collect();
        if lines.is_empty() {
            return Err(if not { format!("every line has it: {pat}") } else { format!("Pattern not found: {pat}") });
        }
        let cmd = cmd.unwrap_or("").trim_start();
        if cmd.is_empty() {
            self.message = format!("{} line{} found", lines.len(), if lines.len() == 1 { "" } else { "s" });
            return Ok(());
        }
        self.search.total = (0, 0);
        self.each_line(lines, |e| e.ex(cmd))
    }

    /// Runs `f` with the cursor on each of `lines`, as one undo step. Lines an earlier run deleted
    /// are left out, the others are found where they moved to (`Editor::move_places`).
    fn each_line(&mut self, lines: Vec<usize>, f: impl Fn(&mut Self)) -> Result<(), String> {
        if self.vim.each.is_some() {
            return Err(":g and :normal over lines do not go inside :g".into());
        }
        let (bi, step, buffers) = (self.view().buf, self.buf().step(), self.buffers.len());
        self.vim.each = Some(lines.into_iter().rev().map(Some).collect());
        while let Some(l) = self.vim.each.as_mut().and_then(Vec::pop) {
            let Some(l) = l else { continue };
            let to = self.buf().rope.line_to_char(l);
            self.set_sel(Sel::at(to));
            f(self);
            // It asks something, or went to another buffer: that is as far as it goes.
            if self.view().buf != bi || self.buffers.len() != buffers || self.palette.is_some() || self.search.confirm.is_some() {
                break;
            }
        }
        self.vim.each = None;
        if self.buffers.len() == buffers {
            self.buffers[bi].join_since(step);
        }
        Ok(())
    }

    /// `:normal`: presses `keys` until one fails, and ends in Normal mode.
    fn play(&mut self, keys: &str) {
        if self.vim.macro_depth >= 100 {
            self.message = "macros nested over 100 deep: stopped".into();
            return self.vim.failed = true;
        }
        let (bi, step) = (self.view().buf, self.buf().step());
        self.vim.macro_depth += 1; // typed by nobody: not recorded, and only at this cursor
        for c in keys.chars() {
            self.vim.failed = false;
            let text = c.to_string();
            self.key(if c == ' ' { "space" } else { &text }, Some(&text));
            if self.vim.failed {
                break;
            }
        }
        self.vim.macro_depth -= 1;
        if self.vim.mode != Mode::Normal || !self.idle() {
            self.key("escape", None);
        }
        if self.view().buf == bi {
            self.buffers[bi].join_since(step);
        }
    }
}
