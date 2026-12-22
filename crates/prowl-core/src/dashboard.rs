//! The start page (M7, design artboard "Dashboard"): recent files and the first things to do,
//! shown when Prowl starts without files (option `startup.dashboard`) and by `dashboard.open`.
//! A buffer like the others, but its tab goes as soon as its pane shows something else.

use std::{collections::HashMap, path::PathBuf};

use crate::{anim::Smooth, buffer::Buffer, editor::{Command, Editor}};

/// Recent files listed, opened with the keys 1 to 6.
pub const RECENT: usize = 6;
/// The cards: icon (Nerd Font glyph), label, command.
pub const CARDS: [(&str, &str, &str); 8] = [
    ("\u{ea7f}", "New file", "buffer.new"),
    ("\u{f07b}", "Browse files", "files.open_cwd"),
    ("\u{f02d}", "Open project", "project.open"),
    ("\u{f067}", "Create project", "project.new"),
    ("\u{e725}", "Git", "git.status"),
    ("\u{f120}", "Terminal", "terminal.open"),
    ("\u{f042}", "Themes", "theme.set"),
    ("\u{f013}", "Config", "config.open"),
];
/// What a click hits: a recent file by its row, card `i` as `CARD + i`, then the palette's bar.
pub const CARD: usize = RECENT;
pub const PALETTE: usize = CARD + CARDS.len();

pub struct Recent {
    pub path: PathBuf,
    pub name: String,
    pub dir: String,
    /// When it was last opened, as `2 hours ago`; empty when not known.
    pub when: String,
}

#[derive(Default)]
pub struct Dashboard {
    pub recent: Vec<Recent>,
    pub selected: usize,
    /// The key of each card, then the palette's, as hints show them; empty when unbound.
    /// shortcut: read when the page is shown, so it keeps the old keys while init.lua reloads under it.
    pub keys: Vec<String>,
    /// The keys under the page, for the status line.
    pub hints: String,
    /// Its fade in, the selection's glide (in rows), and the pointer's highlight on each card and the bar.
    pub fade: Smooth,
    pub glide: Smooth,
    pub hover: [Smooth; CARDS.len() + 1],
    /// In a pane too short for the page: its scroll, and how far it goes (points, set by the UI).
    pub scroll: Smooth,
    pub max: f32,
}

impl Editor {
    fn dashboard(&mut self) -> Option<&mut Dashboard> {
        let bi = self.view().buf;
        self.buffers[bi].dashboard.as_deref_mut()
    }

    /// Shows the start page in place of the first buffer: for a start without files.
    pub fn start_dashboard(&mut self) {
        self.buffers[0] = Buffer::new("", None);
        self.buffers[0].dashboard = Some(Default::default());
        self.refresh_dashboard(0);
    }

    /// Reads the recent files and the keys again, when buffer `bi` is the start page.
    pub(crate) fn refresh_dashboard(&mut self, bi: usize) {
        if self.buffers[bi].dashboard.is_none() {
            return;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let recent = self.recent().into_iter().filter(|(p, _)| p.exists()).take(RECENT).map(|(path, at)| Recent {
            name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            dir: path.parent().map(crate::palette::tilde).unwrap_or_default(),
            when: at.map(|t| crate::vcs::ago(now.saturating_sub(t))).unwrap_or_default(),
            path,
        }).collect();
        let key = |c: &str| self.keymaps.hint_for(&["dashboard", "text"], c);
        let keys = CARDS.iter().map(|c| c.2).chain(["palette.open"]).map(|c| key(c).unwrap_or_default()).collect();
        let hints: [(&[&str], &str); 5] = [
            (&["dashboard.next", "dashboard.previous"], "move"),
            (&["dashboard.accept"], "open"),
            (&["dashboard.recent_1", "dashboard.recent_6"], "jump"),
            (&["find.files"], "find file"),
            (&["help.keymap"], "keys"),
        ];
        let hints = hints.iter().filter_map(|(cs, what)| Some(format!("{} {what}", cs.iter().map(|c| key(c)).collect::<Option<Vec<_>>>()?.join(if *what == "jump" { "-" } else { " / " })))).collect::<Vec<_>>().join("   ");
        let d = self.buffers[bi].dashboard.as_deref_mut().expect("checked");
        (d.recent, d.keys, d.hints, d.selected, d.glide) = (recent, keys, hints, 0, Smooth::default());
    }

    /// `dashboard.open`: the start page in this pane, its recent files read again.
    fn open_dashboard(&mut self) {
        let i = self.buffers.iter().position(|b| b.dashboard.is_some()).unwrap_or_else(|| {
            let mut b = Buffer::new("", None);
            b.dashboard = Some(Default::default());
            self.buffers.push(b);
            self.buffers.len() - 1
        });
        if self.view().buf != i {
            self.vim.mode = crate::modal::Mode::Normal;
            self.show_buffer(i);
            self.message.clear();
        }
    }

    fn dashboard_step(&mut self, down: bool) {
        if let Some(d) = self.dashboard() {
            d.scroll.target = 0.0; // the files are at the top
            d.selected = if down { (d.selected + 1).min(d.recent.len().saturating_sub(1)) } else { d.selected.saturating_sub(1) };
        }
    }

    fn dashboard_recent(&mut self, row: usize) {
        if let Some(path) = self.dashboard().and_then(|d| d.recent.get(row)).map(|r| r.path.clone()) {
            self.open_path(&path.to_string_lossy());
        }
    }

    /// A click on the start page, on `at` (a row, `CARD + i` or `PALETTE`).
    pub fn dashboard_click(&mut self, at: usize) {
        if at < CARD {
            return self.dashboard_recent(at);
        }
        let name = CARDS.get(at - CARD).map_or("palette.open", |c| c.2);
        if let Some(c) = self.registry.get(name) {
            self.run(c);
        }
    }

    /// `config.open`: init.lua, empty until it is first saved.
    fn open_config(&mut self) {
        match &self.languages.dir {
            Some(d) => self.open_path(&d.join("init.lua").to_string_lossy()),
            None => self.message = "no config dir".into(),
        }
    }
}

pub(crate) fn commands(m: &mut HashMap<&'static str, Command>) {
    let cmds: &[(&'static str, Command)] = &[
        ("config.open", Editor::open_config),
        ("dashboard.open", Editor::open_dashboard),
        ("dashboard.next", |e| e.dashboard_step(true)),
        ("dashboard.previous", |e| e.dashboard_step(false)),
        ("dashboard.accept", |e| {
            if let Some(i) = e.dashboard().map(|d| d.selected) {
                e.dashboard_recent(i);
            }
        }),
        ("dashboard.recent_1", |e| e.dashboard_recent(0)),
        ("dashboard.recent_2", |e| e.dashboard_recent(1)),
        ("dashboard.recent_3", |e| e.dashboard_recent(2)),
        ("dashboard.recent_4", |e| e.dashboard_recent(3)),
        ("dashboard.recent_5", |e| e.dashboard_recent(4)),
        ("dashboard.recent_6", |e| e.dashboard_recent(5)),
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
    fn start_page_opens_recent_files_and_gives_up_its_tab() {
        let dir = std::env::temp_dir().join(format!("prowl-dashboard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |n: &str| dir.join(n);
        for n in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(file(n), n).unwrap();
        }
        let mut e = Editor::new(Vec::new(), Box::new(NoClip));
        e.recent_file = Some(file("recent"));
        // a.txt as older versions wrote it, without a time; one file is gone.
        std::fs::write(file("recent"), format!("{}\n{}\t5\n", file("a.txt").display(), file("gone.txt").display())).unwrap();
        e.remember(&file("b.txt"));
        e.remember(&file("c.txt"));
        e.start_dashboard();
        assert_eq!(e.mode_name(), "START");
        let d = e.buf().dashboard.as_ref().unwrap();
        assert_eq!(d.recent.iter().map(|r| (r.name.as_str(), r.when.as_str())).collect::<Vec<_>>(), [("c.txt", "just now"), ("b.txt", "just now"), ("a.txt", "")]);
        assert_eq!(d.keys, ["n", "f", "p", "P", "g", "t", "T", "c", "Ctrl+P"]);
        assert!(d.hints.starts_with("j / k move"), "{}", d.hints);

        e.key("?", Some("?"));
        assert_eq!(e.palette.take().map(|p| p.kind), Some(crate::palette::Kind::Keymap));

        for _ in 0..5 {
            e.key("j", Some("j"));
        }
        assert_eq!(e.buf().dashboard.as_ref().unwrap().selected, 2, "stops at the last file");
        e.key("k", Some("k"));
        e.key("enter", None);
        assert_eq!(e.buf().name(), "b.txt");
        assert_eq!(e.view().tabs, [1], "the page's tab is gone");

        e.run(e.registry.get("dashboard.open").unwrap());
        assert_eq!((e.buffers.len(), e.view().tabs.len()), (2, 2), "the same page again");
        assert_eq!(e.buf().dashboard.as_ref().unwrap().recent[0].name, "b.txt", "read again");
        e.key("3", Some("3"));
        assert_eq!(e.buf().name(), "a.txt", "a digit opens that file, it is no count");

        // × on another tab leaves the page shown.
        e.run(e.registry.get("dashboard.open").unwrap());
        e.close_tab(0, 1);
        assert!(e.buf().dashboard.is_some());
        e.dashboard_click(CARD);
        assert_eq!(e.buf().name(), "[scratch]", "the New file card");
        e.run(e.registry.get("dashboard.open").unwrap());
        e.key("q", Some("q"));
        assert!(e.buffers.iter().all(|b| b.dashboard.is_none()), "q closes it");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
