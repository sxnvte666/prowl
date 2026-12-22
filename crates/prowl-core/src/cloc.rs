//! `project.count` (decision 0021): the project's lines of code by language, counted by `cloc` on a
//! thread and shown as a table in the preview's pane.

use std::{path::Path, process::Command, sync::mpsc};

use crate::{editor::Editor, markdown::Preview, project::repository};

/// Its buffer's name, by which counting again finds it.
const LABEL: &str = "cloc";

/// `1234567` as `1,234,567`.
fn thousands(n: u64) -> String {
    let s = n.to_string();
    let first = s.len() % 3;
    s.char_indices().flat_map(|(i, c)| (i > 0 && i % 3 == first).then_some(',').into_iter().chain([c])).collect()
}

/// `cloc --json`'s answer for `name` as the Markdown the pane shows: the most code first.
fn table(json: &[u8], name: &str) -> Result<String, String> {
    let all: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(json).map_err(|e| format!("cloc: {e}"))?;
    let n = |v: &serde_json::Value, k: &str| v[k].as_u64().unwrap_or(0);
    let Some(sum) = all.get("SUM") else { return Err(format!("no code to count in {name}")) };
    let total = n(sum, "code");
    let mut langs: Vec<_> = all.iter().filter(|(k, _)| !["header", "SUM"].contains(&k.as_str())).collect();
    langs.sort_by_key(|(_, v)| std::cmp::Reverse(n(v, "code")));
    let mut out = format!("# {name}\n\n**{}** lines of code in **{}** files\n\n| Language | Code | Share | Comments | Blank | Files |\n|:-|-:|-:|-:|-:|-:|\n", thousands(total), thousands(n(sum, "nFiles")));
    for (lang, v) in langs.into_iter().map(|(k, v)| (k.as_str(), v)).chain([("**Total**", sum)]) {
        let share = 100.0 * n(v, "code") as f32 / total.max(1) as f32;
        out += &format!("| {lang} | {} | {share:.1}% | {} | {} | {} |\n", thousands(n(v, "code")), thousands(n(v, "comment")), thousands(n(v, "blank")), thousands(n(v, "nFiles")));
    }
    Ok(out)
}

/// Counts what git knows of in the repository `root`: not what it ignores.
fn count(root: &Path) -> Result<String, String> {
    let out = Command::new("cloc").args(["--json", "--quiet", "--vcs=git", "."]).current_dir(root).output().map_err(|e| format!("cloc: {e} (is it installed?)"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("cloc: {}", err.lines().find(|l| !l.is_empty()).unwrap_or("failed")));
    }
    table(&out.stdout, &root.file_name().unwrap_or(root.as_os_str()).to_string_lossy())
}

impl Editor {
    /// `project.count`: the open project's lines of code, else those of the file's repository.
    pub(crate) fn count_code(&mut self) {
        let root = self.project.clone().or_else(|| repository(crate::lsp::abs(self.buf().path.as_deref()?).parent()?));
        let Some(root) = root else { return self.message = "no project to count (project.open opens one)".into() };
        let (tx, rx) = mpsc::channel();
        self.cloc = Some(rx);
        self.message = "counting lines of code…".into();
        let wake = self.lsp.wake.clone();
        std::thread::spawn(move || {
            let _ = tx.send(count(&root));
            if let Some(w) = wake {
                w();
            }
        });
    }

    /// Shows what the counting thread sent. True when there was something.
    pub fn cloc_poll(&mut self) -> bool {
        let Some(done) = self.cloc.as_ref().and_then(|rx| rx.try_recv().ok()) else { return false };
        self.cloc = None;
        let text = match done {
            Ok(t) => t,
            Err(e) => {
                self.message = e;
                return true;
            }
        };
        let page = Box::new(Preview::text("Lines of code".into(), &text, &mut self.languages));
        match self.buffers.iter().position(|b| b.md.is_some() && b.label.as_deref() == Some(LABEL)) {
            Some(bi) => {
                self.set_preview(bi, page);
                self.beside(bi);
            }
            None => {
                self.side_page(page);
                let bi = self.view().buf;
                self.buffers[bi].label = Some(LABEL.into());
            }
        }
        self.message.clear();
        true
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

    const JSON: &[u8] = br#"{"header":{"n_files":4},"Lua":{"nFiles":1,"blank":0,"comment":2,"code":250},"Rust":{"nFiles":3,"blank":10,"comment":5,"code":1234750},"SUM":{"blank":10,"comment":7,"code":1235000,"nFiles":4}}"#;

    #[test]
    fn clocs_answer_as_a_table() {
        assert_eq!([0, 999, 1000, 12345, 1234567].map(thousands), ["0", "999", "1,000", "12,345", "1,234,567"]);
        let t = table(JSON, "x").unwrap();
        assert!(t.starts_with("# x\n\n**1,235,000** lines of code in **4** files\n"), "{t}");
        assert!(t.ends_with("| Rust | 1,234,750 | 100.0% | 5 | 10 | 3 |\n| Lua | 250 | 0.0% | 2 | 0 | 1 |\n| **Total** | 1,235,000 | 100.0% | 7 | 10 | 4 |\n"), "{t}");
        assert_eq!(table(b"{}", "x").unwrap_err(), "no code to count in x");
        assert!(table(b"", "x").is_err());
    }

    #[test]
    fn counting_again_uses_the_same_pane() {
        let mut e = Editor::new(vec![Buffer::new("x", None)], Box::new(NoClip));
        e.count_code();
        assert!(e.message.contains("no project"), "{}", e.message);
        let mut counted = |answer: Result<String, String>| {
            let (tx, rx) = mpsc::channel();
            tx.send(answer).unwrap();
            e.cloc = Some(rx);
            assert!(e.cloc_poll() && !e.cloc_poll());
            (e.views.len(), e.buffers.len(), e.focus, e.message.clone())
        };
        for _ in 0..2 {
            assert_eq!(counted(table(JSON, "x")), (2, 2, 1, String::new()));
        }
        assert_eq!(counted(Err("cloc: no".into())).3, "cloc: no");
        e.key("q", None);
        assert_eq!((e.views.len(), e.buffers.len()), (1, 1));
    }
}
