//! The `:` line's history (Up/Down, Vim's: entries starting with what is typed; kept in the state
//! directory next to the recent files) and completion (Tab lists and fills, as Vim's wildmenu),
//! and the command palette's recent commands.

use std::path::PathBuf;

use crate::{editor::Editor, palette::Kind};

/// Entries kept per list.
const MAX: usize = 200;

/// `:` commands that are not registry names (those work on the `:` line too).
const EX: [&str; 26] = ["bd", "bd!", "bdelete", "copy", "delete", "e", "enew", "global", "join", "move", "noh", "nohlsearch", "normal", "put", "q", "q!", "qa", "qa!", "sort", "t", "theme", "vglobal", "w", "wq", "x", "yank"];

impl Editor {
    /// A list in the state directory (where the recent files are), oldest entry first.
    pub(crate) fn state_file(&self, name: &str) -> Option<PathBuf> {
        self.recent_file.as_ref().map(|f| f.with_file_name(name))
    }

    pub(crate) fn read_list(&self, name: &str) -> Vec<String> {
        let Some(f) = self.state_file(name) else { return Vec::new() };
        std::fs::read_to_string(f).unwrap_or_default().lines().filter(|l| !l.is_empty()).map(String::from).collect()
    }

    /// `y` to `history.clear`'s question: asks again, then (`sure`) forgets the commands run, the `:`
    /// lines, the compile commands, the recent files and the projects. What plugins keep (playtime's hours) stays.
    pub(crate) fn clear_history(&mut self, sure: bool) {
        if !sure {
            return self.ask(Kind::ClearHistory(true), "really clear it? this cannot be undone. y/n".into(), "");
        }
        self.message = "history cleared".into();
        for name in ["commands", "history", "compile", "recent", "projects"] {
            let Some(f) = self.state_file(name) else { continue };
            if let Err(e) = std::fs::remove_file(&f)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                self.message = format!("{}: {e}", f.display());
            }
        }
        for bi in 0..self.buffers.len() {
            self.refresh_dashboard(bi);
        }
    }

    /// Moves `entry` to the end of list `name` (adding it), keeping the last `MAX`.
    pub(crate) fn push_list(&mut self, name: &str, entry: &str) {
        let Some(f) = self.state_file(name) else { return };
        let entry = entry.trim();
        if entry.is_empty() || entry.contains('\n') {
            return;
        }
        let mut list = self.read_list(name);
        list.retain(|e| e != entry);
        list.push(entry.to_string());
        let text: String = list[list.len().saturating_sub(MAX)..].iter().map(|e| format!("{e}\n")).collect();
        if let Err(e) = f.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&f, text)) {
            self.message = format!("{}: {e}", f.display());
        }
    }

    /// After the `:` line's input changed: what Tab completes for the word being typed: command
    /// names, then theme names after `theme `, paths after `e `/`w `.
    pub(crate) fn ex_candidates(&mut self) {
        let on = self.search.opts.cmdline_completion;
        let names = || {
            let mut v: Vec<String> = EX.iter().map(|s| s.to_string()).chain(self.registry.names().map(String::from)).collect();
            v.sort_by(|a, b| (a.len(), a).cmp(&(b.len(), b))); // the shortest first: `w` before `wq`
            v
        };
        let themes = self.themes.clone();
        let Some(p) = self.palette.as_mut().filter(|p| p.kind == Kind::Ex) else { return };
        if !on {
            return;
        }
        // A range (`'<,'>`, `3,5`, `%`) comes first.
        let start = p.input.find(|c: char| !"0123456789,.$'<>%+-: ".contains(c)).unwrap_or(p.input.len());
        let (skip, items) = match p.input[start..].split_once(' ') {
            None if p.input.len() == start => (start, Vec::new()), // nothing typed: no list yet
            None => (start, names()),
            Some((cmd, arg)) => {
                let at = p.input.len() - arg.len();
                match cmd {
                    "theme" => (at, themes),
                    "e" | "w" | "w!" => {
                        let dir = &arg[..arg.rfind('/').map_or(0, |i| i + 1)];
                        (at + dir.len(), crate::palette::list_dir(dir))
                    }
                    _ => (p.input.len(), Vec::new()),
                }
            }
        };
        p.skip = skip;
        p.set_items(items);
    }

    /// Tab (Shift+Tab): the word becomes the selected candidate; again, the next (previous) one.
    fn ex_complete(&mut self, forward: bool) {
        let Some(p) = self.palette.as_mut().filter(|p| matches!(p.kind, Kind::Ex | Kind::ProjectPath) && !p.matches.is_empty()) else { return };
        if p.input.get(p.skip..) == Some(p.item(p.matches[p.selected].0)) {
            p.step(forward);
        }
        let item = p.item(p.matches[p.selected].0).to_string();
        p.input.truncate(p.skip);
        p.input.push_str(&item);
        p.back = 0;
    }

    /// Up (`back`) / Down: the previous (next) history entry starting with what was typed before
    /// the first Up; past the newest, that typed text again. In the compile prompt, every other
    /// command of the file type, as the prompt starts filled in.
    fn ex_history(&mut self, back: bool) {
        let compile = self.palette.as_ref().is_some_and(|p| p.kind == Kind::Compile);
        let hist = if compile { self.compile_history() } else { self.read_list("history") };
        let Some(p) = self.palette.as_mut().filter(|p| matches!(p.kind, Kind::Ex | Kind::Compile)) else { return };
        let (prefix, i) = self.ex_nav.get_or_insert_with(|| (p.input.clone(), hist.len()));
        let fits = |h: &String| if compile { h != prefix } else { h.starts_with(prefix.as_str()) };
        let found = if back { hist[..*i].iter().rposition(fits) } else { hist.iter().skip(*i + 1).position(fits).map(|k| *i + 1 + k) };
        match found {
            Some(k) => {
                *i = k;
                p.input.clone_from(&hist[k]);
                p.back = 0;
            }
            None if !back => {
                *i = hist.len();
                p.input.clone_from(prefix);
                p.back = 0;
            }
            None => return,
        }
        self.ex_candidates();
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("cmdline.complete", |e| e.ex_complete(true)),
        ("cmdline.complete_prev", |e| e.ex_complete(false)),
        ("history.clear", |e| e.ask(Kind::ClearHistory(false), "clear the history of commands, files and projects? y/n".into(), "")),
        ("cmdline.history_back", |e| e.ex_history(true)),
        ("cmdline.history_forward", |e| e.ex_history(false)),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use crate::{buffer::Buffer, editor::Editor};

    struct NoClip;
    impl crate::editor::Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    fn typed(e: &mut Editor, keys: &str) {
        for c in keys.chars() {
            let s = c.to_string();
            e.key(&s, Some(&s));
        }
    }

    #[test]
    fn history_and_completion() {
        let dir = std::env::temp_dir().join(format!("prowl-cmdline-{}", std::process::id()));
        let mut e = Editor::new(vec![Buffer::new("x", None)], Box::new(NoClip));
        e.recent_file = Some(dir.join("recent"));
        e.themes = vec!["dark".into(), "light".into()];
        for line in ["noh", "theme light", "nohlsearch"] {
            typed(&mut e, ":");
            typed(&mut e, line);
            e.key("enter", None);
        }
        assert_eq!(e.read_list("history"), ["noh", "theme light", "nohlsearch"]);
        // Up walks back through entries starting with what was typed; Down comes back to it.
        typed(&mut e, ":no");
        e.key("up", None);
        assert_eq!(e.palette.as_ref().unwrap().input, "nohlsearch");
        e.key("up", None);
        assert_eq!(e.palette.as_ref().unwrap().input, "noh");
        e.key("down", None);
        e.key("down", None);
        assert_eq!(e.palette.as_ref().unwrap().input, "no");
        // Tab fills the word with the best candidate, again the next one.
        e.key("escape", None);
        typed(&mut e, ":theme li");
        assert_eq!(e.palette.as_ref().unwrap().suggestion(), Some("ght"), "shown after the caret");
        e.key("tab", None);
        assert_eq!(e.palette.as_ref().unwrap().input, "theme light");
        e.key("escape", None);
        typed(&mut e, ":");
        assert!(e.palette.as_ref().unwrap().matches.is_empty(), "no list before typing");
        typed(&mut e, "wq");
        e.key("tab", None);
        assert_eq!(e.palette.as_ref().unwrap().input, "wq");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn history_clears_after_two_yeses() {
        let dir = std::env::temp_dir().join(format!("prowl-clear-history-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("store")).unwrap();
        let mut e = Editor::new(vec![Buffer::new("x", None)], Box::new(NoClip));
        e.recent_file = Some(dir.join("recent"));
        let lists = ["commands", "history", "compile", "recent", "projects"];
        for n in lists.iter().chain(&["store/playtime.lua"]) {
            std::fs::write(dir.join(n), "x\n").unwrap();
        }
        let left = || lists.iter().filter(|n| dir.join(n).exists()).count();
        for keys in [&["n"][..], &["escape"], &["enter", "enter", "n"], &["y", "n"], &["y", "enter", "escape"]] {
            e.run_name("history.clear");
            keys.iter().for_each(|k| e.key(k, None));
            assert!(left() == lists.len() && e.palette.is_none(), "{keys:?}");
        }
        e.run_name("history.clear");
        e.key("y", Some("y"));
        e.key("y", Some("y"));
        assert_eq!((left(), e.message.as_str(), e.palette.is_none()), (0, "history cleared", true));
        assert!(dir.join("store/playtime.lua").exists(), "plugins keep theirs");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
