//! The pill at the bottom (decision 0025): hidden unless there is something to say. What it says and
//! for how long is decided here; the UI draws it.

use std::time::{Duration, Instant};

use crate::{editor::Editor, keymap::{Hint, KeyMenu}, palette::Kind};

/// How long the keys of an unfinished command wait before they show: `dw` typed at once never does.
const PENDING: Duration = Duration::from_millis(400);
/// A message longer than the usual time is enough for stays this long for each of its letters.
const READING: Duration = Duration::from_millis(60);

/// What a dot or a piece of text is, for its color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    Text,
    Muted,
    Accent,
    Ok,
    Warn,
    Error,
    Normal,
    Insert,
    Visual,
    Command,
    Replace,
    /// Not text: a thin line between what is on its sides.
    Tick,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pill {
    pub dot: Option<Tone>,
    pub parts: Vec<(Tone, String)>,
    /// How much of a build is done, 0..1.
    pub progress: Option<f32>,
    /// The debugger's buttons, and whether the program runs (the first one pauses it).
    pub debugger: Option<bool>,
    /// A buffer's own keys, and what they run ("" for one that opens a menu: only its key does).
    pub keys: Vec<Hint>,
}

impl Pill {
    fn new(dot: Tone, text: impl Into<String>) -> Self {
        Self { dot: Some(dot), parts: vec![(Tone::Text, text.into())], ..Self::default() }
    }

    fn muted(mut self, text: impl Into<String>) -> Self {
        self.parts.push((Tone::Muted, text.into()));
        self
    }
}

/// A key or command and what it is called.
type Named = (&'static str, &'static str);

enum Said {
    Message(String),
    Mode,
}

#[derive(Default)]
pub struct Status {
    /// `status.show`: everything, until the next key.
    pub all: bool,
    /// `help.keys`: the menu of this buffer's keys, until the next key.
    pub keys: bool,
    /// The message shown last; cleared when a command starts, so the same one again is news.
    pub(crate) seen: String,
    /// The newest of a message and a change of mode, and until when it shows.
    said: Option<(Said, Instant)>,
    mode: &'static str,
    pending: Option<Instant>,
}

/// A mode as the pill writes it: its color and name.
fn mode(name: &str) -> (Tone, String) {
    let tone = match name {
        "INSERT" | "TERMINAL" => Tone::Insert,
        "VISUAL" | "V-LINE" | "V-BLOCK" => Tone::Visual,
        "COMMAND" | "RESIZE" | "CONFIRM" => Tone::Command,
        "REPLACE" => Tone::Replace,
        _ => Tone::Normal,
    };
    let text = match name {
        "V-LINE" => "Visual line".into(),
        "V-BLOCK" => "Visual block".into(),
        _ => capital(&name.to_lowercase()),
    };
    (tone, text)
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

impl Editor {
    /// What the pill shows at `now`, and when that changes by itself. `edge`: the mouse is at the
    /// window's bottom edge; `error`: a broken theme or init.lua; `position`: where the cursor is, as
    /// the buffer counts it; `hold`: how long a message or a new mode stays.
    pub fn pill(&mut self, now: Instant, edge: bool, error: Option<&str>, position: &str, hold: Duration) -> (Option<Pill>, Option<Instant>) {
        let name = self.mode_name();
        let typed = matches!(name, "INSERT" | "REPLACE" | "VISUAL" | "V-LINE" | "V-BLOCK");
        if self.message.is_empty() {
            self.status.seen.clear();
        } else if self.message != self.status.seen {
            self.status.seen.clone_from(&self.message);
            let stay = hold.max(READING * self.message.chars().count() as u32);
            self.status.said = Some((Said::Message(self.message.clone()), now + stay));
        }
        if name != self.status.mode {
            self.status.mode = name;
            if typed {
                self.status.said = Some((Said::Mode, now + hold));
            } else if matches!(self.status.said, Some((Said::Mode, _))) {
                self.status.said = None;
            }
        }
        self.status.said.take_if(|s| s.1 <= now);
        if self.vim.pending.is_empty() {
            self.status.pending = None;
        } else {
            self.status.pending.get_or_insert(now + PENDING);
        }
        let due = [self.status.said.as_ref().map(|s| s.1), self.status.pending.filter(|p| *p > now)].into_iter().flatten().min();
        (self.pill_now(now, edge, error, position, typed), due)
    }

    fn pill_now(&self, now: Instant, edge: bool, error: Option<&str>, position: &str, typed: bool) -> Option<Pill> {
        // A prompt or a key menu takes the pill's place.
        if self.palette.as_ref().is_some_and(|p| matches!(p.kind, Kind::Ex | Kind::Search | Kind::SearchBack)) || self.key_menu().is_some() || self.files_keys().is_some() {
            return None;
        }
        let covered = self.palette.is_some() || self.files.is_some();
        if (edge || self.status.all) && !covered {
            return Some(self.pill_all(position));
        }
        if let Some(e) = error {
            return Some(Pill::new(Tone::Error, e));
        }
        if self.search.confirm.is_some() {
            return Some(Pill::new(Tone::Command, &self.message));
        }
        match &self.status.said {
            // `/foo   3 of 12`: what comes after the gap is an aside.
            Some((Said::Message(m), _)) => {
                let mut parts = m.split("   ").map(str::trim).filter(|p| !p.is_empty());
                let mut p = Pill::new(Tone::Accent, parts.next().unwrap_or_default());
                p.dot = p.dot.filter(|_| !m.starts_with(['/', '?']));
                return Some(parts.fold(p, |p, aside| p.muted(aside)));
            }
            Some((Said::Mode, _)) => return Some(self.pill_mode()),
            None => {}
        }
        if covered {
            return None;
        }
        if self.resize_mode {
            return Some(self.pill_mode());
        }
        if let Some(r) = self.vim.recording.strip_prefix("recording ") {
            return Some(Pill::new(Tone::Error, format!("Recording {r}")));
        }
        if self.status.pending.is_some_and(|p| p <= now) {
            return Some(Pill { parts: vec![(Tone::Text, self.vim.pending.clone())], ..Pill::default() });
        }
        if typed && !self.search.opts.status_autohide {
            return Some(self.pill_mode());
        }
        if let Some(b) = self.buffers.iter().filter_map(|b| b.build.as_deref()).find(|b| b.running()) {
            let doing = b.step.map_or("Building", |s| s.doing());
            let name = b.root.file_name().unwrap_or_default().to_string_lossy();
            let p = Pill { dot: None, ..Pill::new(Tone::Text, format!("{doing} {name}")) };
            return Some(match b.progress.filter(|p| p.1 > 0) {
                Some((done, all)) => Pill { progress: Some(done as f32 / all as f32), ..p.muted(format!("{done} of {all}")) },
                None => p,
            });
        }
        if let Some(s) = &self.debug.session {
            // `paused · breakpoint` says why too; the panes do that.
            let state = capital(s.state.split(" · ").next().unwrap_or_default());
            let keys = if self.buf().debug.is_some() { self.keys(&[("help.keys", "more")]) } else { Vec::new() };
            return Some(Pill { debugger: Some(!s.stopped), keys, ..Pill::new(if s.stopped { Tone::Warn } else { Tone::Ok }, state) });
        }
        if let Some(p) = self.pill_buffer() {
            return Some(p);
        }
        // shortcut: the start page's keys, until it is redrawn with them on the page (step 7 of decision 0025).
        let hints = self.buf().dashboard.as_ref().map(|d| d.hints.clone()).filter(|h| !h.is_empty())?;
        Some(Pill { parts: vec![(Tone::Muted, hints)], ..Pill::default() })
    }

    /// The layer of a buffer that is no text, its name, the menus its keys open and what their titles start with.
    fn own_keys(&self) -> Option<(&'static str, &'static str, &'static [Named], &'static str)> {
        let b = self.buf();
        match &b.debug {
            Some(p) => Some((if p.console { "debug.console" } else { "debug" }, "Debugger", &[], "Debug: ")),
            None if b.git.is_some() => Some(("git", "Git", &crate::git::MENUS, "Git: ")),
            None if b.build.is_some() => Some(("build", "Build", &[], "Build: ")),
            None => None,
        }
    }

    /// The key menu to show: all keys of this buffer (`help.keys`), or those that can follow the one
    /// typed (magit's transient).
    pub fn key_menu(&self) -> Option<KeyMenu> {
        let (layer, title, menus, group) = self.own_keys()?;
        if self.status.keys {
            return Some(self.keymaps.overview(layer, title, menus, group));
        }
        self.keymaps.menu(layer, &self.vim.seq, menus, group)
    }

    fn keys(&self, commands: &[Named]) -> Vec<Hint> {
        let layer = self.own_keys().map_or("text", |k| k.0);
        let hint = |(cmd, what): &Named| {
            let key = self.keymaps.hint_for(&[layer, "text"], cmd)?;
            Some(match key.split_once(' ') {
                Some((first, _)) => (first.into(), *what, ""),
                None => (key, *what, *cmd),
            })
        };
        commands.iter().filter_map(hint).collect()
    }

    /// What a git, build or debugger buffer says while nothing else does.
    fn pill_buffer(&self) -> Option<Pill> {
        let b = self.buf();
        if b.git.is_some() {
            return Some(Pill { keys: self.keys(&[("git.stage", "stage"), ("git.commit", "commit"), ("git.push", "push"), ("help.keys", "more")]), ..Pill::new(Tone::Accent, "Git") });
        }
        if let Some(b) = &b.build {
            let errors = b.problems.iter().filter(|p| p.error).count();
            let (n, what, tone) = if errors > 0 { (errors, "error", Tone::Error) } else { (b.problems.len(), "warning", Tone::Warn) };
            let p = if n > 0 { Pill::new(tone, format!("{n} {what}{}", if n == 1 { "" } else { "s" })) } else { Pill::new(Tone::Accent, "Build") };
            let first = if n > 0 { ("build.next_problem", "next") } else { ("build.configure", "configure") };
            return Some(Pill { keys: self.keys(&[first, ("build.build", "build"), ("build.test", "test"), ("build.run", "run"), ("help.keys", "more")]), ..p });
        }
        b.debug.as_ref()?;
        Some(Pill { keys: self.keys(&[("debug.continue", "start"), ("debug.panes", "close"), ("help.keys", "more")]), ..Pill::new(Tone::Muted, "No session") })
    }

    fn pill_mode(&self) -> Pill {
        let (tone, text) = mode(self.mode_name());
        let p = Pill::new(tone, text);
        if self.vim.mode != crate::modal::Mode::VisualLine || self.resize_mode {
            return p;
        }
        let (rope, s) = (&self.buf().rope, self.view().sel);
        let n = rope.char_to_line(s.head).abs_diff(rope.char_to_line(s.anchor)) + 1;
        p.muted(if n == 1 { "1 line".into() } else { format!("{n} lines") })
    }

    fn pill_all(&self, position: &str) -> Pill {
        let mut p = self.pill_mode();
        let tick = (Tone::Tick, String::new());
        p.parts.extend([tick.clone(), (Tone::Text, self.buf().name())]);
        if self.buf().dirty() {
            p.parts.push((Tone::Accent, "unsaved".into()));
        }
        if !position.is_empty() {
            p.parts.push((Tone::Muted, position.into()));
        }
        let [errors, warnings] = self.diagnostic_counts();
        if errors + warnings > 0 {
            p.parts.push(tick.clone());
        }
        for (n, what, tone) in [(errors, "error", Tone::Error), (warnings, "warning", Tone::Warn)] {
            if n > 0 {
                p.parts.push((tone, format!("{n} {what}{}", if n == 1 { "" } else { "s" })));
            }
        }
        p.parts.push(tick);
        let buffer = format!("{} of {}", self.view().buf + 1, self.buffers.len());
        p.parts.extend(self.project_name().into_iter().chain(self.script_status.values().cloned()).chain([buffer]).map(|t| (Tone::Muted, t)));
        p
    }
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

    const HOLD: Duration = Duration::from_millis(1600);

    fn show(e: &mut Editor, at: Instant) -> Option<String> {
        let texts = |p: Pill| p.parts.into_iter().map(|p| p.1).collect::<Vec<_>>().join(" ");
        e.pill(at, false, None, "28:9", HOLD).0.map(texts)
    }

    #[test]
    fn it_shows_what_is_new_and_hides_again() {
        let mut e = Editor::new(vec![Buffer::new("one\ntwo\nthree\n", None)], Box::new(NoClip));
        let t = Instant::now();
        let after = |ms| t + Duration::from_millis(ms);
        assert_eq!(show(&mut e, t), None, "nothing to say");
        e.key("i", Some("i"));
        assert_eq!(show(&mut e, t).as_deref(), Some("Insert"));
        assert_eq!(show(&mut e, after(1601)), None, "a mode hides after a while");
        e.search.opts.status_autohide = false;
        assert_eq!(show(&mut e, after(1700)).as_deref(), Some("Insert"), "status.autohide = false keeps it");
        e.search.opts.status_autohide = true;
        e.key("escape", None);

        // The same message again is news, also right after it went.
        let undo = |e: &mut Editor| e.key("u", Some("u"));
        undo(&mut e);
        let said = show(&mut e, after(2000)).expect("nothing to undo");
        assert_eq!(show(&mut e, after(9000)), None);
        undo(&mut e);
        assert_eq!(show(&mut e, after(9100)), Some(said));

        // A command's keys show only when one waits for the next.
        e.key("d", Some("d"));
        assert_eq!(show(&mut e, after(20_000)), None);
        assert_eq!(show(&mut e, after(20_500)).as_deref(), Some("d"));
        e.key("escape", None);
        for k in ["V", "j"] {
            e.key(k, Some(k));
        }
        assert_eq!(show(&mut e, after(30_000)).as_deref(), Some("Visual line 2 lines"));
        e.key("escape", None);

        e.key("C-g", None);
        assert_eq!(show(&mut e, after(30_100)).as_deref(), Some("Normal  [scratch] 28:9  1 of 1"));
        e.key("l", Some("l"));
        assert_eq!(show(&mut e, after(30_200)), None, "the next key hides it");
    }
}
