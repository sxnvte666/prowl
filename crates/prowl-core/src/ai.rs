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
        let visual = self.vim.mode.is_visual();
        let rope = &self.buf().rope;
        let r = if visual { self.sel_range(self.focus) } else { let l = rope.char_to_line(self.view().sel.head); rope.line_to_char(l)..rope.line_to_char((l + 1).min(rope.len_lines())) };
        let code = self.ai_code(r);
        self.ai_paste(&code);
        if visual && let Some(normal) = self.registry.get("mode.normal") {
            normal(self);
        }
    }

    /// Chars `r` of this buffer with their file and lines, as a fenced block.
    fn ai_code(&self, r: std::ops::Range<usize>) -> String {
        let rope = &self.buf().rope;
        let (a, b) = (rope.char_to_line(r.start), rope.char_to_line(r.end.saturating_sub(1).max(r.start)));
        let text = String::from(rope.slice(r));
        let lang = self.buf().path.as_deref().and_then(Path::extension).map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        let lines = if a == b { format!("{}", a + 1) } else { format!("{}-{}", a + 1, b + 1) };
        let at = self.ai_path().unwrap_or_else(|| self.buf().name());
        fenced(&at, &lines, &lang, &text)
    }

    /// `ai.fix`: the problem at the cursor (else the line's first), with its code, at the agent's prompt.
    fn ai_fix(&mut self) {
        let b = self.buf();
        let head = self.view().sel.head;
        let l = b.rope.char_to_line(head);
        let at = b.diagnostics.iter().filter(|d| d.start <= head && head < d.end.max(d.start + 1)).min_by_key(|d| d.severity);
        let Some(d) = at.or_else(|| b.diagnostics.iter().find(|d| b.rope.char_to_line(d.start) == l)).cloned() else {
            return self.message = "no problem on this line".into();
        };
        self.ai_ask_fix(d.severity, &d.message, d.start..d.end);
    }

    /// `picker.ask_agent`: goes to the selected problem and does the same with it.
    fn ai_fix_picked(&mut self) {
        let Some(p) = self.palette.take_if(|p| p.kind == crate::palette::Kind::Diagnostics && !p.matches.is_empty()) else { return };
        self.picker_accept(&p);
        if let (Some(l), Some(row)) = (p.selected_loc(), p.selected_item())
            && self.buf().path.as_deref().is_some_and(|b| crate::lsp::abs(b) == l.path)
        {
            // A file opened just now has no diagnostics yet: the row's own text then.
            let head = self.view().sel.head;
            let (message, r) = self.buf().diagnostics.iter().find(|d| d.message.lines().next().unwrap_or_default() == row && self.buf().rope.char_to_line(d.start) == l.line).map_or((row.to_string(), head..head), |d| (d.message.clone(), d.start..d.end));
            self.ai_ask_fix(l.sev, &message, r);
        }
        self.fade_out(p);
    }

    fn ai_ask_fix(&mut self, severity: u8, message: &str, r: std::ops::Range<usize>) {
        let what = ["error", "warning", "note", "hint"][(severity as usize).clamp(1, 4) - 1];
        let rope = &self.buf().rope;
        let last = rope.char_to_line(r.end.saturating_sub(1).max(r.start));
        let lines = rope.line_to_char(rope.char_to_line(r.start))..rope.line_to_char((last + 1).min(rope.len_lines()));
        self.ai_paste(&format!("Fix this {what}: {message}\n{}", self.ai_code(lines)));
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
        ("ai.fix", Editor::ai_fix),
        ("picker.ask_agent", Editor::ai_fix_picked),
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
    fn asks_the_agent_to_fix_a_problem() {
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let path = std::env::temp_dir().join("prowl-ask.rs");
        let mut b = crate::buffer::Buffer::new("fn main() {\n    foo(\n    1);\n}\n", Some(path.clone()));
        b.diagnostics = vec![
            crate::lsp::Diagnostic { start: 16, end: 28, severity: 2, message: "wide".into(), raw: serde_json::Value::Null },
            crate::lsp::Diagnostic { start: 16, end: 19, severity: 1, message: "no foo\nmore".into(), raw: serde_json::Value::Null },
        ];
        let mut e = Editor::new(vec![b], Box::new(NoClip));
        let press = |e: &mut Editor, ks: &[&str]| ks.iter().for_each(|k| e.key(k, Some(k)));
        press(&mut e, &["space", "a", "x"]);
        assert_eq!(e.message, "no problem on this line");
        press(&mut e, &["j", "space", "a", "x"]);
        assert!(e.message.starts_with("no agent running"), "{}", e.message);
        // `cat` stands in for the agent, keeping what is pasted.
        let got = std::env::temp_dir().join(format!("prowl-ask-{}", std::process::id()));
        let mut t = Terminal::spawn(None, Some(("sh".into(), vec!["-c".into(), format!("cat > {}", got.display())])), None).unwrap();
        t.agent = Some(("claude", std::env::temp_dir()));
        let mut b = crate::buffer::Buffer::new("", None);
        b.term = Some(Box::new(t));
        e.buffers.push(b);
        let asked = |e: &mut Editor, keys: &[&str], want: &str| {
            press(e, keys);
            assert_eq!(e.message, "sent to claude");
            assert_eq!((e.view().buf, e.palette.is_some()), (0, false), "the code keeps the focus");
            let t = std::time::Instant::now();
            let shown = || std::fs::read_to_string(&got).unwrap_or_default();
            while !shown().contains(want) {
                assert!(t.elapsed().as_secs() < 5, "{want:?} not in {:?}", shown());
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        asked(&mut e, &["w", "space", "a", "x"], "Fix this error: no foo\nmore\nprowl-ask.rs:2\n```rs\n    foo(\n```");
        asked(&mut e, &["g", "g", "space", "e", "j", "c"], "Fix this warning: wide\nprowl-ask.rs:2-3\n```rs\n    foo(\n    1);\n```");
        assert_eq!(e.view().sel.head, 16, "at the problem");
        let _ = std::fs::remove_file(&got);
    }

    #[test]
    fn fences_code_with_its_place() {
        assert_eq!(fenced("src/a.rs", "3", "rs", "let x = 1;\n"), "src/a.rs:3\n```rs\nlet x = 1;\n```\n");
        assert_eq!(fenced("a.md", "1-2", "md", "````\nx\n"), "a.md:1-2\n`````md\n````\nx\n`````\n");
    }
}
