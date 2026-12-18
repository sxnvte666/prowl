//! Claude Code and Codex (spec 4 `SPC a`, decision 0008): the agent's own TUI in a terminal pane
//! to the right, picked in the palette, plus keys that put code at its prompt. Files the agent
//! changes reload in their buffers (`Editor::check_disk`). The IDE protocol (Claude seeing the
//! selection live, its diffs shown here to accept or deny) is a later step.

use std::path::{Path, PathBuf};

use crate::{editor::Editor, modal::Mode, palette::Palette, terminal::Terminal};

/// What the palette offers: its row, the program and its arguments.
pub const AGENTS: [(&str, &str, &[&str]); 6] = [
    ("Claude Code", "claude", &[]),
    ("Claude Code: resume a session", "claude", &["--resume"]),
    ("Claude Code: continue the last session", "claude", &["--continue"]),
    ("Codex", "codex", &[]),
    ("Codex: resume a session", "codex", &["resume"]),
    ("Codex: continue the last session", "codex", &["resume", "--last"]),
];

impl Editor {
    /// The agent's terminal buffer.
    fn agent(&self) -> Option<usize> {
        self.buffers.iter().position(|b| b.term.as_ref().is_some_and(|t| t.agent.is_some()))
    }

    /// `ai.toggle`: hides the agent's pane, or shows it again (focused); with no agent running,
    /// the palette asks which one to start.
    fn ai_toggle(&mut self) {
        let Some(a) = self.agent() else { return self.ai_pick() };
        if self.views.iter().any(|v| v.buf == a) {
            self.close_panes(a); // the agent keeps running; the toggle brings it back
        } else {
            self.ai_show(a, true);
        }
    }

    fn ai_pick(&mut self) {
        self.palette = Some(Palette::new(crate::palette::Kind::Agent, AGENTS.iter().map(|a| a.0.to_string()).collect(), String::new()));
    }

    /// The palette's choice: starts that agent in the open project (else the git repository
    /// around this file, else the working directory) and shows it.
    pub(crate) fn ai_start(&mut self, row: &str) {
        let Some(&(_, prog, args)) = AGENTS.iter().find(|a| a.0 == row) else { return };
        if let Some(a) = self.agent() {
            return self.message = format!("{} is running already (SPC a c shows it)", self.buffers[a].name());
        }
        let file = self.buf().path.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        let dir = self.project.clone().or(file).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
        let root = std::process::Command::new("git").arg("-C").arg(&dir).args(["rev-parse", "--show-toplevel"]).output().ok().filter(|o| o.status.success()).map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim_end())).unwrap_or(dir);
        let shell = (prog.to_string(), args.iter().map(|a| a.to_string()).collect());
        match Terminal::spawn(Some(root.clone()), Some(shell), self.lsp.wake.clone()) {
            Ok(mut t) => {
                t.agent = Some((prog, root));
                let mut b = crate::buffer::Buffer::new("", None);
                b.term = Some(Box::new(t));
                self.buffers.push(b);
                self.ai_show(self.buffers.len() - 1, true);
            }
            Err(e) => self.message = format!("{prog}: {e}"),
        }
    }

    /// Shows agent buffer `a` in a pane split off to the right (its only tab), focused or not.
    fn ai_show(&mut self, a: usize, focus: bool) {
        if let Some(vi) = self.views.iter().position(|v| v.buf == a) {
            if focus {
                self.focus = vi;
            }
        } else {
            let from = self.focus;
            self.run(|e| e.registry.get("window.split_right").expect("builtin")(e));
            self.show_buffer(a);
            self.views[self.focus].tabs = vec![a];
            if !focus {
                self.focus = from;
            }
        }
        if focus && let Some(t) = self.buffers[a].term.as_deref_mut() {
            t.input = true;
            self.vim.mode = Mode::Normal;
        }
        self.message.clear();
    }

    /// `ai.focus`: the agent's pane, shown and focused, its keys going to the agent.
    fn ai_focus(&mut self) {
        match self.agent() {
            Some(a) => self.ai_show(a, true),
            None => self.ai_pick(),
        }
    }

    /// Pastes `text` at the agent's prompt (not sent: Enter there sends it), showing its pane
    /// without taking the focus.
    fn ai_paste(&mut self, text: &str) {
        let Some(a) = self.agent() else { return self.message = "no agent running (SPC a c starts one)".into() };
        let name = self.buffers[a].name();
        if let Some(t) = self.buffers[a].term.as_deref() {
            t.paste(text);
        }
        self.ai_show(a, false);
        self.message = format!("sent to {name}");
    }

    /// This buffer's file relative to the agent's directory.
    fn ai_path(&self) -> Option<String> {
        let root = self.agent().and_then(|a| self.buffers[a].term.as_ref()?.agent.as_ref().map(|a| a.1.clone()))?;
        let p = self.buf().path.as_deref()?;
        let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        Some(p.strip_prefix(&root).unwrap_or(&p).display().to_string())
    }

    /// `ai.send`: the cursor's line (Normal) or the selection (Visual) with its file and lines, as
    /// a fenced block at the agent's prompt.
    fn ai_send(&mut self) {
        let visual = matches!(self.vim.mode, Mode::Visual | Mode::VisualLine);
        let rope = &self.buf().rope;
        let r = if visual { self.sel_range(self.focus) } else { let l = rope.char_to_line(self.view().sel.head); rope.line_to_char(l)..rope.line_to_char((l + 1).min(rope.len_lines())) };
        let (a, b) = (rope.char_to_line(r.start), rope.char_to_line(r.end.saturating_sub(1).max(r.start)));
        let text = String::from(rope.slice(r));
        let lang = self.buf().path.as_deref().and_then(Path::extension).map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        let lines = if a == b { format!("{}", a + 1) } else { format!("{}-{}", a + 1, b + 1) };
        let at = self.ai_path().unwrap_or_else(|| self.buf().name());
        self.ai_paste(&fenced(&at, &lines, &lang, &text));
        if visual && let Some(normal) = self.registry.get("mode.normal") {
            normal(self);
        }
    }
}

/// `path:lines`, then the code in a fence long enough for any backticks inside it.
fn fenced(path: &str, lines: &str, lang: &str, text: &str) -> String {
    let ticks = "`".repeat(3.max(text.split(|c| c != '`').map(str::len).max().unwrap_or(0) + 1));
    format!("{path}:{lines}\n{ticks}{lang}\n{}\n{ticks}\n", text.trim_end_matches(['\n', '\r']))
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("ai.toggle", Editor::ai_toggle),
        ("ai.focus", Editor::ai_focus),
        ("ai.send", Editor::ai_send),
        ("ai.add_buffer", |e| match e.ai_path() {
            Some(p) => e.ai_paste(&format!("@{p} ")),
            None => e.message = "no agent running, or this buffer has no file".into(),
        }),
        // Both agents have `/model`; typed, then Enter, as keys (a paste would not run it).
        ("ai.model", |e| {
            let Some(a) = e.agent() else { return e.ai_pick() };
            if let Some(t) = e.buffers[a].term.as_deref() {
                t.write(&b"/model"[..]);
                t.write(&b"\r"[..]);
            }
            e.ai_show(a, true);
        }),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences_code_with_its_place() {
        assert_eq!(fenced("src/a.rs", "3", "rs", "let x = 1;\n"), "src/a.rs:3\n```rs\nlet x = 1;\n```\n");
        assert_eq!(fenced("a.md", "1-2", "md", "````\nx\n"), "a.md:1-2\n`````md\n````\nx\n`````\n");
    }
}
