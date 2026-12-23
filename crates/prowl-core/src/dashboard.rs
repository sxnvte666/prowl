//! The start page (M7, decision 0025): recent files and the first things to do,
//! shown when Prowl starts without files (option `startup.dashboard`) and by `dashboard.open`.
//! A buffer like the others, but its tab goes as soon as its pane shows something else.

use std::{collections::HashMap, path::PathBuf};

use crate::{anim::Smooth, buffer::Buffer, editor::{Command, Editor}};

/// Recent files listed, opened with the keys 1 to 5.
pub const RECENT: usize = 5;
/// The line of keys: what each does, in a word, and its command.
pub const KEYS: [(&str, &str); 6] =
    [("new", "buffer.new"), ("files", "files.open_cwd"), ("project", "project.open"), ("git", "git.status"), ("terminal", "terminal.open"), ("config", "config.open")];
/// What a click hits: a recent file by its row, key `i` of the line as `KEY + i`.
pub const KEY: usize = RECENT;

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
    /// The key of each of `KEYS`, as hints show them; empty when unbound.
    /// shortcut: read when the page is shown, so it keeps the old keys while init.lua reloads under it.
    pub keys: Vec<String>,
    /// Its fade in, the selection's glide (in rows), and the pointer's highlight on each key.
    pub fade: Smooth,
    pub glide: Smooth,
    pub hover: [Smooth; KEYS.len()],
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
        let keys = KEYS.iter().map(|k| self.keymaps.hint_for(&["dashboard", "text"], k.1).unwrap_or_default()).collect();
        let d = self.buffers[bi].dashboard.as_deref_mut().expect("checked");
        (d.recent, d.keys, d.selected, d.glide) = (recent, keys, 0, Smooth::default());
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

    /// A click on the start page, on `at` (a row or `KEY + i`).
    pub fn dashboard_click(&mut self, at: usize) {
        if at < KEY {
            return self.dashboard_recent(at);
        }
        if let Some(c) = KEYS.get(at - KEY).and_then(|k| self.registry.get(k.1)) {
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
        assert_eq!(d.keys, ["n", "f", "p", "g", "t", "c"]);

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
        e.dashboard_click(KEY);
        assert_eq!(e.buf().name(), "[scratch]", "the key for a new file");
        e.run(e.registry.get("dashboard.open").unwrap());
        e.key("q", Some("q"));
        assert!(e.buffers.iter().all(|b| b.dashboard.is_none()), "q closes it");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
