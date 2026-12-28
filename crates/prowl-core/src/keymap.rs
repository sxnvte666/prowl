//! Keymaps belong to buffer types (spec 3.2). A layer maps key sequences to command names; a mode
//! looks keys up through a chain of layers, and the first layer that knows the sequence wins.
//! Key strings: optional "C-", "A-", "S-" prefixes, then a lowercase key name ("left", "pagedown",
//! "space", "escape") or the typed character ("z", "Z", "$"). Shift is spelled out only for named
//! keys. A sequence is key strings separated by spaces: "g g", "i (".

use std::collections::HashMap;

/// Text buffer layers (`text` is shared by all its modes; `completion` comes first in Insert mode
/// while the completion menu is open, `snippet` while placeholders are filled in), then the palette buffer type (`picker` first for pickers
/// that take no typing, like diagnostics), yes or no questions, the `:s///c` confirm prompt, the file manager (with
/// `files.search` while its search is typed; `files.legacy` instead of `files` with that option; `files.names` in a buffer of names, before the text layers) and context menus. `terminal` holds the keys Prowl
/// keeps while a terminal sends the rest to its shell; `terminal.normal` is after Esc. `markdown` is the preview's,
/// `build` the build buffer's, `git` the git buffer's, `git.message` a commit message buffer's
/// (before the text layers), `dashboard` the start page's.
pub const LAYERS: [&str; 36] = ["resize", "grab", "color", "cmdline", "image", "markdown", "markdown.visual", "man", "build", "git", "git.message", "debug", "debug.console", "dashboard", "terminal", "terminal.normal", "keymap", "keymap.search", "text", "text.normal", "text.visual", "text.operator", "text.comment", "text.motion", "text.insert", "completion", "snippet", "palette", "picker", "question", "confirm", "files", "files.legacy", "files.search", "files.names", "menu"];

/// A key hint: the keys as shown, what they do, and the command a click on it runs.
pub type Hint = (String, &'static str, &'static str);

/// By layer: the built-in `LAYERS`, and one for each domain of the scripts' commands (`add_layer`).
pub struct Keymaps(pub(crate) HashMap<String, HashMap<String, String>>);

pub enum Lookup<'a> {
    Command(&'a str),
    /// The sequence starts a longer binding: wait for the next key.
    Prefix,
    None,
}

impl Keymaps {
    pub fn lookup(&self, chain: &[&str], seq: &str) -> Lookup<'_> {
        for layer in chain {
            let Some(map) = self.0.get(*layer) else { continue };
            if let Some(cmd) = map.get(seq) {
                return Lookup::Command(cmd);
            }
            // shortcut: a linear scan per key; index prefixes if keymaps ever grow to thousands.
            if map.keys().any(|k| k.len() > seq.len() && k.starts_with(seq) && k.as_bytes()[seq.len()] == b' ') {
                return Lookup::Prefix;
            }
        }
        Lookup::None
    }

    /// Binds `keys` in `layer`, or unbinds them when `cmd` is None.
    pub fn set(&mut self, layer: &str, keys: &str, cmd: Option<&str>) -> Result<(), String> {
        if !LAYERS.contains(&layer) && !self.0.contains_key(layer) {
            return Err(format!("unknown keymap layer {layer:?} (layers: {})", LAYERS.join(", ")));
        }
        let keys = keys.split_whitespace().collect::<Vec<_>>().join(" ");
        if keys.is_empty() {
            return Err("empty key sequence".into());
        }
        let map = self.0.entry(layer.to_string()).or_default();
        match cmd {
            Some(c) => map.insert(keys, c.into()),
            None => map.remove(&keys),
        };
        Ok(())
    }

    /// Every layer keys can be bound in, the scripts' last.
    pub fn layers(&self) -> Vec<String> {
        let mut own: Vec<String> = self.0.keys().filter(|l| !LAYERS.contains(&l.as_str())).cloned().collect();
        own.sort();
        LAYERS.iter().map(|l| l.to_string()).chain(own).collect()
    }

    /// Lets keys be bound in `layer`: a script with `doctor.open` gets the layer `doctor`.
    pub fn add_layer(&mut self, layer: &str) {
        self.0.entry(layer.to_string()).or_default();
    }

    /// The key that runs `cmd` in the first of `chain`'s layers that binds it, as a key hint shows
    /// it (`j`, `↓`, `Esc`, `Ctrl+D`): a single key before a sequence, a typed char before a named key.
    pub fn hint_for(&self, chain: &[&str], cmd: &str) -> Option<String> {
        let map = chain.iter().filter_map(|l| self.0.get(*l)).find(|m| m.values().any(|c| c == cmd))?;
        let class = |k: &str| match k {
            _ if k.chars().count() == 1 => 0,
            "up" | "down" | "left" | "right" => 1,
            _ if k.len() > 2 && k.as_bytes()[1] == b'-' && k[2..].chars().count() == 1 => 2,
            _ => 3,
        };
        let rank = |k: &str| (k.contains(' '), class(k), k.to_string());
        let key = map.iter().filter(|(_, c)| *c == cmd).map(|(k, _)| k.as_str()).min_by_key(|k| rank(k))?;
        Some(display(key))
    }

    /// Every binding `chain` reaches, as (keys shown as hints show them, command): a key bound in
    /// an earlier layer hides the same key in later ones, as `lookup` does.
    pub fn bindings(&self, chain: &[&str]) -> Vec<(String, String)> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for map in chain.iter().filter_map(|l| self.0.get(*l)) {
            for (k, c) in map {
                if seen.insert(k.as_str()) {
                    out.push((display(k), c.clone()));
                }
            }
        }
        out
    }

    /// The key menu for the prefix `seq` in `layer`: `menus`' title for it, and what each key after
    /// it does (titles without `group`, which the menu makes clear). None for other prefixes.
    pub fn menu(&self, layer: &str, seq: &str, menus: &[(&str, &'static str)], group: &str) -> Option<KeyMenu> {
        let title = menus.iter().find(|m| m.0 == seq)?.1;
        let mut items: Vec<(String, String)> = self
            .0
            .get(layer)?
            .iter()
            .filter_map(|(k, c)| Some((display(k.strip_prefix(seq)?.strip_prefix(' ')?), crate::titles::title(c).trim_start_matches(group).to_string())))
            .collect();
        items.sort_by_key(|(k, _)| (k.to_lowercase(), k.clone()));
        Some((title, items))
    }

    /// Every key of `layer`, a row per command; the prefixes in `menus` as the menus they open.
    pub fn overview(&self, layer: &str, title: &'static str, menus: &[(&str, &'static str)], group: &str) -> KeyMenu {
        let commands: std::collections::BTreeSet<&String> = self.0.get(layer).into_iter().flat_map(|m| m.values()).collect();
        let mut items: Vec<(String, String)> = commands
            .into_iter()
            .filter(|c| *c != "help.keys")
            .filter_map(|c| Some((self.hint_for(&[layer], c)?, crate::titles::title(c).trim_start_matches(group).to_string())))
            .filter(|(k, _)| !menus.iter().any(|(p, _)| k.strip_prefix(p).is_some_and(|r| r.starts_with(' '))))
            .collect();
        items.extend(menus.iter().map(|(p, title)| (display(p), format!("{title}…"))));
        items.sort_by_key(|(k, _)| (k.to_lowercase(), k.clone()));
        (title, items)
    }

    pub fn commands(&self) -> impl Iterator<Item = &str> {
        self.0.values().flat_map(|m| m.values().map(String::as_str))
    }
}

/// A key menu: its title and (key, what it does) for each item.
pub type KeyMenu = (&'static str, Vec<(String, String)>);

/// A key sequence as hints show it: `C-w v` reads `Ctrl+W v`, `space f f` reads `Space f f`.
pub fn display(keys: &str) -> String {
    keys.split(' ')
        .map(|k| {
            let (mods, name) = [("C-", "Ctrl+"), ("A-", "Alt+"), ("S-", "Shift+")].iter().fold((String::new(), k), |(m, k), (p, w)| match k.strip_prefix(p) {
                Some(rest) => (m + w, rest),
                None => (m, k),
            });
            let name = match name {
                "escape" => "Esc".into(),
                "enter" => "Enter".into(),
                "tab" => "Tab".into(),
                "space" => "Space".into(),
                "backspace" => "⌫".into(),
                "down" => "↓".into(),
                "up" => "↑".into(),
                "left" => "←".into(),
                "right" => "→".into(),
                n if !mods.is_empty() && n.chars().count() == 1 => n.to_uppercase(),
                n => n.to_string(),
            };
            mods + &name
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Default for Keymaps {
    fn default() -> Self {
        let mut k = Keymaps(HashMap::new());
        let mut bind = |layer: &str, pairs: &[(&str, &str)]| {
            for (keys, cmd) in pairs {
                k.set(layer, keys, Some(cmd)).unwrap();
            }
        };
        bind("text", &[
            ("C-s", "buffer.save"),
            ("C-g", "status.show"),
            ("C-C", "edit.copy"),
            ("C-V", "edit.paste"),
            ("S-insert", "edit.paste"),
            ("C-pagedown", "buffer.next"),
            ("C-pageup", "buffer.prev"),
            // Windows as in Vim: Ctrl+W, then a key.
            ("C-w v", "window.split_right"),
            ("C-w s", "window.split_down"),
            ("C-w q", "window.close"),
            ("C-w c", "window.close"),
            ("C-w m", "window.maximize"),
            ("C-w w", "window.focus_next"),
            ("C-w C-w", "window.focus_next"),
            ("C-w W", "window.focus_prev"),
            ("C-w h", "window.focus_left"),
            ("C-w j", "window.focus_down"),
            ("C-w k", "window.focus_up"),
            ("C-w l", "window.focus_right"),
            ("C-w left", "window.focus_left"),
            ("C-w down", "window.focus_down"),
            ("C-w up", "window.focus_up"),
            ("C-w right", "window.focus_right"),
            ("C-tab", "buffer.next"),
            ("C-S-tab", "buffer.prev"),
            ("C-p", "palette.open"),
            ("C-P", "palette.open"),
            ("C-o", "buffer.open"),
            ("C-+", "font.bigger"),
            ("C-=", "font.bigger"),
            ("C--", "font.smaller"),
            ("C-0", "font.reset"),
            // The debugger, as in the design (and VS Code): from any buffer.
            ("f5", "debug.continue"),
            ("S-f5", "debug.stop"),
            ("C-S-f5", "debug.restart"),
            ("f6", "debug.pause"),
            ("f9", "debug.toggle_breakpoint"),
            ("f10", "debug.next"),
            ("f11", "debug.step_in"),
            ("S-f11", "debug.step_out"),
            ("C-q", "editor.quit"),
        ]);
        bind("resize", &[
            ("left", "window.resize_left"),
            ("h", "window.resize_left"),
            ("right", "window.resize_right"),
            ("l", "window.resize_right"),
            ("up", "window.resize_up"),
            ("k", "window.resize_up"),
            ("down", "window.resize_down"),
            ("j", "window.resize_down"),
            ("=", "window.equalize"),
            ("escape", "window.resize_done"),
            ("enter", "window.resize_done"),
        ]);
        bind("grab", &[
            ("j", "grab.down"),
            ("down", "grab.down"),
            ("k", "grab.up"),
            ("up", "grab.up"),
            ("enter", "grab.drop"),
            ("escape", "grab.cancel"),
        ]);
        bind("cmdline", &[
            ("up", "cmdline.history_back"),
            ("C-p", "cmdline.history_back"),
            ("down", "cmdline.history_forward"),
            ("C-n", "cmdline.history_forward"),
            ("tab", "cmdline.complete"),
            ("S-tab", "cmdline.complete_prev"),
        ]);
        bind("keymap", &[
            ("j", "palette.next"),
            ("k", "palette.prev"),
            ("q", "palette.close"),
            ("/", "keymap.search"),
        ]);
        bind("color", &[
            ("j", "palette.next"),
            ("k", "palette.prev"),
            ("h", "color.decrease"),
            ("l", "color.increase"),
            ("left", "color.decrease"),
            ("right", "color.increase"),
            ("H", "color.decrease_more"),
            ("L", "color.increase_more"),
            ("tab", "color.format"),
            ("q", "palette.close"),
        ]);
        bind("keymap.search", &[
            ("enter", "keymap.search_done"),
            ("escape", "keymap.search_cancel"),
        ]);
        bind("image", &[
            ("+", "image.zoom_in"),
            ("=", "image.zoom_in"),
            ("-", "image.zoom_out"),
            ("0", "image.fit"),
            ("1", "image.actual_size"),
            ("h", "image.pan_left"),
            ("left", "image.pan_left"),
            ("l", "image.pan_right"),
            ("right", "image.pan_right"),
            ("k", "image.pan_up"),
            ("up", "image.pan_up"),
            ("j", "image.pan_down"),
            ("down", "image.pan_down"),
            (":", "command.line"),
            ("q", "buffer.close"),
        ]);
        bind("markdown", &[
            ("j", "markdown.scroll_down"),
            ("down", "markdown.scroll_down"),
            ("k", "markdown.scroll_up"),
            ("up", "markdown.scroll_up"),
            ("C-d", "markdown.half_page_down"),
            ("C-u", "markdown.half_page_up"),
            ("C-f", "markdown.page_down"),
            ("pagedown", "markdown.page_down"),
            ("C-b", "markdown.page_up"),
            ("pageup", "markdown.page_up"),
            ("g g", "markdown.top"),
            ("home", "markdown.top"),
            ("G", "markdown.bottom"),
            ("end", "markdown.bottom"),
            ("q", "markdown.preview"),
            ("/", "search.forward"),
            ("?", "search.backward"),
            ("n", "search.next"),
            ("N", "search.prev"),
            ("tab", "markdown.toggle_details"),
            ("backspace", "docs.back"),
            ("v", "markdown.select"),
            ("V", "markdown.select_lines"),
            (":", "command.line"),
        ]);
        bind("man", &[
            ("enter", "man.follow"),
            ("backspace", "man.back"),
            ("q", "man.close"),
        ]);
        bind("debug", &[
            (":", "command.line"),
            ("?", "help.keys"),
            ("j", "debug.down"),
            ("down", "debug.down"),
            ("k", "debug.up"),
            ("up", "debug.up"),
            ("tab", "debug.panel_next"),
            ("l", "debug.panel_next"),
            ("S-tab", "debug.panel_previous"),
            ("h", "debug.panel_previous"),
            ("enter", "debug.open"),
            ("x", "debug.delete"),
            ("a", "debug.watch"),
            ("e", "debug.evaluate"),
            ("c", "debug.continue"),
            ("n", "debug.next"),
            ("s", "debug.step_in"),
            ("o", "debug.step_out"),
            ("q", "debug.panes"),
        ]);
        bind("debug.console", &[
            (":", "command.line"),
            ("?", "help.keys"),
            ("e", "debug.evaluate"),
            ("i", "debug.evaluate"),
            ("j", "debug.scroll_down"),
            ("down", "debug.scroll_down"),
            ("k", "debug.scroll_up"),
            ("up", "debug.scroll_up"),
            ("C-d", "debug.half_page_down"),
            ("C-u", "debug.half_page_up"),
            ("G", "debug.bottom"),
            ("end", "debug.bottom"),
            ("q", "debug.panes"),
        ]);
        bind("git", &[
            (":", "command.line"),
            ("?", "help.keys"),
            ("j", "git.next"),
            ("down", "git.next"),
            ("k", "git.previous"),
            ("up", "git.previous"),
            ("h", "git.panel_previous"),
            ("left", "git.panel_previous"),
            ("l", "git.panel_next"),
            ("right", "git.panel_next"),
            ("s", "git.stage"),
            ("u", "git.unstage"),
            ("S", "git.stage_all"),
            ("U", "git.unstage_all"),
            ("v", "git.select_lines"),
            ("escape", "git.select_lines_end"),
            ("n", "git.next_hunk"),
            ("p", "git.previous_hunk"),
            ("d s", "git.stage_hunk"),
            ("d u", "git.unstage_hunk"),
            ("d r", "git.reset_hunk"),
            ("d t", "git.toggle_staged"),
            ("c c", "git.commit"),
            ("c a", "git.amend"),
            ("c e", "git.extend"),
            ("c w", "git.reword"),
            ("c f", "git.fixup"),
            ("c s", "git.squash"),
            ("c F", "git.instant_fixup"),
            ("R i", "git.rebase_interactive"),
            ("R b", "git.rebase_branch"),
            ("R u", "git.rebase_upstream"),
            ("R c", "git.rebase_continue"),
            ("R s", "git.rebase_skip"),
            ("R a", "git.rebase_abort"),
            ("b b", "git.checkout"),
            ("b c", "git.branch_new"),
            ("b d", "git.branch_delete"),
            ("b D", "git.branch_delete_force"),
            ("z z", "git.stash"),
            ("z p", "git.stash_pop"),
            ("z a", "git.stash_apply"),
            ("z d", "git.stash_drop"),
            ("P p", "git.push"),
            ("P u", "git.push_upstream"),
            ("F p", "git.pull"),
            ("F f", "git.fetch"),
            ("m a", "git.submodule_add"),
            ("m u", "git.submodule_update"),
            ("m U", "git.submodule_update_all"),
            ("m l", "git.submodule_latest"),
            ("m s", "git.submodule_sync"),
            ("m k", "git.submodule_remove"),
            ("enter", "git.open"),
            ("r", "git.refresh"),
            ("o", "git.browse"),
            ("C-e", "git.scroll_down"),
            ("C-y", "git.scroll_up"),
            ("C-d", "git.half_page_down"),
            ("C-u", "git.half_page_up"),
        ]);
        bind("git.message", &[
            ("C-c C-c", "git.commit_finish"),
            ("C-c C-k", "git.commit_abort"),
        ]);
        bind("build", &[
            ("?", "help.keys"),
            ("c", "build.configure"),
            ("b", "build.build"),
            ("t", "build.test"),
            ("r", "build.run"),
            ("x", "build.clean"),
            ("C-c", "build.stop"),
            ("e", "build.edit"),
            ("s", "build.switch_system"),
            ("d", "build.switch_dir"),
            ("n", "build.next_problem"),
            ("p", "build.previous_problem"),
            ("enter", "build.jump"),
            ("j", "build.scroll_down"),
            ("down", "build.scroll_down"),
            ("k", "build.scroll_up"),
            ("up", "build.scroll_up"),
            ("C-d", "build.half_page_down"),
            ("C-u", "build.half_page_up"),
            ("g g", "build.top"),
            ("home", "build.top"),
            ("G", "build.bottom"),
            ("end", "build.bottom"),
            (":", "command.line"),
        ]);
        bind("dashboard", &[
            ("j", "dashboard.next"),
            ("down", "dashboard.next"),
            ("k", "dashboard.previous"),
            ("up", "dashboard.previous"),
            ("enter", "dashboard.accept"),
            ("1", "dashboard.recent_1"),
            ("2", "dashboard.recent_2"),
            ("3", "dashboard.recent_3"),
            ("4", "dashboard.recent_4"),
            ("5", "dashboard.recent_5"),
            ("n", "buffer.new"),
            ("f", "files.open_cwd"),
            ("p", "project.open"),
            ("P", "project.new"),
            ("g", "git.status"),
            ("t", "terminal.open"),
            ("T", "theme.set"),
            ("c", "config.open"),
            ("/", "find.files"),
            ("?", "help.keymap"),
            ("q", "buffer.close"),
            (":", "command.line"),
        ]);
        bind("terminal", &[
            ("escape", "terminal.normal"),
            ("C-tab", "buffer.next"),
            ("C-S-tab", "buffer.prev"),
            ("C-V", "terminal.paste"),
            ("C-C", "terminal.copy"),
            ("S-insert", "terminal.paste"),
        ]);
        bind("terminal.normal", &[
            ("C-V", "terminal.paste"),
            ("C-C", "terminal.copy"),
            ("S-insert", "terminal.paste"),
            ("i", "terminal.input"),
            ("a", "terminal.input"),
            ("I", "terminal.input"),
            ("A", "terminal.input"),
            ("enter", "terminal.input"),
            ("insert", "terminal.input"),
            ("escape", "terminal.send_escape"),
            ("j", "terminal.scroll_down"),
            ("down", "terminal.scroll_down"),
            ("k", "terminal.scroll_up"),
            ("up", "terminal.scroll_up"),
            ("C-d", "terminal.half_page_down"),
            ("C-u", "terminal.half_page_up"),
            ("C-f", "terminal.page_down"),
            ("pagedown", "terminal.page_down"),
            ("C-b", "terminal.page_up"),
            ("pageup", "terminal.page_up"),
            ("g g", "terminal.scroll_top"),
            ("G", "terminal.scroll_bottom"),
            ("y", "terminal.copy"),
            ("p", "terminal.paste_yank"),
            ("P", "terminal.paste_yank"),
            (":", "command.line"),
        ]);
        bind("text.insert", &[
            ("escape", "mode.normal"),
            ("insert", "mode.toggle_replace"),
            ("left", "cursor.left"),
            ("right", "cursor.right"),
            ("up", "cursor.up"),
            ("down", "cursor.down"),
            ("C-left", "cursor.word_left"),
            ("C-right", "cursor.word_right"),
            ("home", "cursor.line_start"),
            ("end", "cursor.line_end"),
            ("A-down", "edit.move_lines_down"),
            ("A-up", "edit.move_lines_up"),
            // Normal mode's motions, still typing.
            ("A-h", "cursor.left"),
            ("A-j", "cursor.down"),
            ("A-k", "cursor.up"),
            ("A-l", "cursor.right"),
            ("A-w", "motion.word_next"),
            ("A-b", "motion.word_prev"),
            ("A-e", "cursor.word_end"),
            ("A-0", "motion.line_start"),
            ("A-^", "motion.first_non_blank"),
            ("A-$", "cursor.line_end"),
            ("C-home", "cursor.buffer_start"),
            ("C-end", "cursor.buffer_end"),
            ("pageup", "cursor.page_up"),
            ("pagedown", "cursor.page_down"),
            ("S-left", "select.left"),
            ("S-right", "select.right"),
            ("S-up", "select.up"),
            ("S-down", "select.down"),
            ("C-S-left", "select.word_left"),
            ("C-S-right", "select.word_right"),
            ("S-home", "select.line_start"),
            ("S-end", "select.line_end"),
            ("C-S-home", "select.buffer_start"),
            ("C-S-end", "select.buffer_end"),
            ("S-pageup", "select.page_up"),
            ("S-pagedown", "select.page_down"),
            ("C-a", "select.all"),
            ("backspace", "edit.backspace"),
            ("S-backspace", "edit.backspace"),
            ("delete", "edit.delete"),
            ("enter", "edit.newline"),
            ("S-enter", "edit.newline"),
            ("tab", "edit.indent"),
            ("C-z", "edit.undo"),
            ("C-Z", "edit.redo"),
            ("C-y", "edit.redo"),
            ("C-x", "edit.cut"),
            ("C-c", "edit.copy"),
            ("C-v", "edit.paste"),
            ("C-space", "completion.open"),
            ("C-w", "edit.delete_word_back"),
            ("C-backspace", "edit.delete_word_back"),
            ("C-delete", "edit.delete_word_forward"),
            ("C-u", "edit.delete_to_line_start"),
            ("C-h", "edit.backspace"),
            ("C-r", "edit.insert_register"),
            ("C-o", "mode.normal_once"),
            ("C-t", "edit.indent_line"),
            ("C-d", "edit.outdent_line"),
            ("C-[", "mode.normal"),
        ]);
        bind("completion", &[
            ("down", "completion.next"),
            ("C-n", "completion.next"),
            ("C-j", "completion.next"),
            ("up", "completion.prev"),
            ("C-k", "completion.prev"),
            ("C-p", "completion.prev"),
            ("tab", "completion.accept"),
            ("enter", "completion.accept"),
            ("C-y", "completion.accept"),
            ("C-e", "completion.close"),
        ]);
        bind("snippet", &[("tab", "snippet.next"), ("S-tab", "snippet.prev")]);
        bind("text.motion", &[
            ("h", "motion.left"),
            ("left", "motion.left"),
            ("l", "motion.right"),
            ("right", "motion.right"),
            ("j", "motion.down"),
            ("down", "motion.down"),
            ("k", "motion.up"),
            ("up", "motion.up"),
            ("w", "motion.word_next"),
            ("W", "motion.big_word_next"),
            ("e", "motion.word_end"),
            ("E", "motion.big_word_end"),
            ("b", "motion.word_prev"),
            ("B", "motion.big_word_prev"),
            ("0", "motion.line_start"),
            ("home", "motion.line_start"),
            ("^", "motion.first_non_blank"),
            ("$", "motion.line_end"),
            ("end", "motion.line_end"),
            ("g g", "motion.first_line"),
            ("G", "motion.last_line"),
            ("}", "motion.paragraph_next"),
            ("{", "motion.paragraph_prev"),
            ("%", "motion.match_pair"),
            ("f", "motion.find_next"),
            ("t", "motion.till_next"),
            ("F", "motion.find_prev"),
            ("T", "motion.till_prev"),
            (";", "motion.repeat_find"),
            (",", "motion.repeat_find_back"),
            ("C-d", "motion.half_page_down"),
            ("C-u", "motion.half_page_up"),
            ("C-f", "motion.page_down"),
            ("pagedown", "motion.page_down"),
            ("C-b", "motion.page_up"),
            ("pageup", "motion.page_up"),
            ("/", "search.forward"),
            ("?", "search.backward"),
            ("n", "search.next"),
            ("N", "search.prev"),
            ("*", "search.word_next"),
            ("#", "search.word_prev"),
            ("g e", "motion.word_end_prev"),
            ("g E", "motion.big_word_end_prev"),
            ("g _", "motion.last_non_blank"),
            ("_", "motion.line_first_non_blank"),
            ("+", "motion.next_line"),
            ("enter", "motion.next_line"),
            ("-", "motion.prev_line"),
            ("|", "motion.column"),
            ("backspace", "motion.back"),
            ("H", "motion.screen_top"),
            ("M", "motion.screen_middle"),
            ("L", "motion.screen_bottom"),
            ("'", "motion.mark_line"),
            ("`", "motion.mark"),
        ]);
        bind("text.normal", &[
            ("g j", "cursor.row_down"),
            ("g C-g", "buffer.count"),
            ("g k", "cursor.row_up"),
            ("escape", "mode.normal"),
            ("i", "mode.insert"),
            ("insert", "mode.insert"),
            ("R", "mode.replace"),
            ("a", "mode.append"),
            ("I", "mode.insert_line_start"),
            ("A", "mode.append_line_end"),
            ("o", "edit.open_below"),
            ("O", "edit.open_above"),
            ("v", "mode.visual"),
            ("V", "mode.visual_line"),
            (":", "command.line"),
            ("d", "op.delete"),
            ("c", "op.change"),
            ("y", "op.yank"),
            ("g c", "op.comment"),
            (">", "op.indent"),
            ("<", "op.outdent"),
            ("x", "edit.delete_char"),
            ("delete", "edit.delete_char"),
            ("X", "edit.delete_char_back"),
            ("D", "edit.delete_to_line_end"),
            ("C", "edit.change_to_line_end"),
            ("Y", "edit.yank_to_line_end"),
            ("s", "edit.substitute_char"),
            ("S", "edit.substitute_line"),
            ("r", "edit.replace_char"),
            ("J", "edit.join_lines"),
            ("~", "edit.toggle_case"),
            ("p", "edit.paste_after"),
            ("P", "edit.paste_before"),
            ("u", "edit.undo"),
            ("C-r", "edit.redo"),
            (".", "edit.repeat"),
            ("q", "macro.record"),
            ("z z", "view.center"),
            ("C-n", "mc.add_next"),
            ("g z d", "mc.add_next"),
            ("g z m", "mc.add_all"),
            ("g z j", "mc.add_below"),
            ("g z k", "mc.add_above"),
            ("g z q", "mc.clear"),
            ("@", "macro.play"),
            ("&", "edit.substitute_repeat"),
            ("z a", "fold.toggle"),
            ("] d", "diagnostic.next"),
            ("[ d", "diagnostic.prev"),
            ("g d", "lsp.definition"),
            ("g r i", "lsp.implementation"),
            ("g r t", "lsp.type_definition"),
            ("g r n", "lsp.rename"),
            ("g r a", "lsp.code_action"),
            ("g m", "grab.function"),
            ("K", "lsp.hover"),
            ("g r r", "lsp.references"),
            ("g O", "lsp.symbols"),
            ("space e", "diagnostic.list"),
            ("space f f", "find.files"),
            ("space f g", "find.grep"),
            ("space f o", "find.recent"),
            ("space f h", "help.open"),
            ("space f d", "docs.open"),
            ("space f D", "docs.open_word"),
            ("space f m", "man.open"),
            ("space f M", "man.open_word"),
            ("space b l", "buffer.list"),
            ("space p o", "project.open"),
            ("space p l", "project.list"),
            ("space p n", "project.new"),
            ("space p c", "project.count"),
            ("space b d", "buffer.close"),
            ("space k m", "help.keymap"),
            ("space .", "files.open_here"),
            ("space c w", "files.open_cwd"),
            ("space t", "terminal.open"),
            ("space l s", "git.stage_hunk_here"),
            ("space l r", "git.reset_hunk_here"),
            ("space l b", "git.blame"),
            ("space left", "window.resize_left"),
            ("space right", "window.resize_right"),
            ("space up", "window.resize_up"),
            ("space down", "window.resize_down"),
            ("space m p", "markdown.preview"),
            ("space m d", "markdown.toggle_details"),
            ("space c b", "build.open"),
            ("space c c", "compile.run"),
            ("space c r", "compile.again"),
            ("space i c", "color.pick"),
            ("space d d", "debug.start"),
            ("space d g", "debug.start_gdb"),
            ("space d p", "debug.panes"),
            ("space d b", "debug.toggle_breakpoint"),
            ("space d c", "debug.condition"),
            ("space d B", "debug.clear_breakpoints"),
            ("space d e", "debug.evaluate"),
            ("space d w", "debug.watch"),
            ("space d q", "debug.stop"),
            ("space d r", "debug.restart"),
            ("space l g", "git.status"),
            ("space a c", "ai.toggle"),
            ("space a f", "ai.focus"),
            ("space a s", "ai.send"),
            ("space a b", "ai.add_buffer"),
            ("space a m", "ai.model"),
            ("A-down", "edit.move_lines_down"),
            ("A-up", "edit.move_lines_up"),
            ("space a x", "ai.fix"),
            ("g s", "terminal.send"),
            ("z o", "fold.open"),
            ("z c", "fold.close"),
            ("z R", "fold.open_all"),
            ("z M", "fold.close_all"),
            ("z O", "fold.open_recursive"),
            ("z C", "fold.close_recursive"),
            ("g u", "op.lowercase"),
            ("g U", "op.uppercase"),
            ("g ~", "op.toggle_case"),
            ("g v", "visual.reselect"),
            ("z t", "view.top"),
            ("z b", "view.bottom"),
            ("C-e", "view.scroll_down"),
            ("C-y", "view.scroll_up"),
            ("m", "mark.set"),
            ("C-o", "jump.back"),
            ("C-i", "jump.forward"),
            ("tab", "jump.forward"),
            ("C-[", "mode.normal"),
            ("C-v", "mode.visual_block"),
            ("=", "op.reindent"),
            ("C-a", "edit.increment"),
            ("C-x", "edit.decrement"),
        ]);
        // Operators and visual mode share the text objects.
        let objects: &[(&str, &str)] = &[
            ("i p", "textobj.inner_paragraph"),
            ("a p", "textobj.a_paragraph"),
            ("i w", "textobj.inner_word"),
            ("a w", "textobj.a_word"),
            ("i W", "textobj.inner_big_word"),
            ("a W", "textobj.a_big_word"),
            ("i \"", "textobj.inner_double_quote"),
            ("a \"", "textobj.a_double_quote"),
            ("i '", "textobj.inner_single_quote"),
            ("a '", "textobj.a_single_quote"),
            ("i `", "textobj.inner_backtick"),
            ("a `", "textobj.a_backtick"),
            ("i (", "textobj.inner_paren"),
            ("i )", "textobj.inner_paren"),
            ("i b", "textobj.inner_paren"),
            ("a (", "textobj.a_paren"),
            ("a )", "textobj.a_paren"),
            ("a b", "textobj.a_paren"),
            ("i [", "textobj.inner_bracket"),
            ("i ]", "textobj.inner_bracket"),
            ("a [", "textobj.a_bracket"),
            ("a ]", "textobj.a_bracket"),
            ("i {", "textobj.inner_brace"),
            ("i }", "textobj.inner_brace"),
            ("i B", "textobj.inner_brace"),
            ("a {", "textobj.a_brace"),
            ("a }", "textobj.a_brace"),
            ("a B", "textobj.a_brace"),
            ("i <", "textobj.inner_angle"),
            ("i >", "textobj.inner_angle"),
            ("a <", "textobj.a_angle"),
            ("a >", "textobj.a_angle"),
            ("a f", "textobj.a_function"),
            ("i f", "textobj.inner_function"),
            ("a c", "textobj.a_class"),
            ("i c", "textobj.inner_class"),
            ("a a", "textobj.a_parameter"),
            ("i a", "textobj.inner_parameter"),
        ];
        bind("text.operator", objects);
        bind("text.operator", &[("escape", "mode.normal"), ("d", "op.delete"), ("c", "op.change"), ("y", "op.yank"), (">", "op.indent"), ("<", "op.outdent")]);
        // `guu` and `gugu`; under another operator they cancel it.
        bind("text.operator", &[("=", "op.reindent"), ("u", "op.lowercase"), ("U", "op.uppercase"), ("~", "op.toggle_case"), ("g u", "op.lowercase"), ("g U", "op.uppercase"), ("g ~", "op.toggle_case")]);
        bind("text.comment", &[("c", "op.comment")]); // while `gc` waits: `gcc`
        bind("text.visual", objects);
        bind("markdown.visual", objects);
        bind("markdown.visual", &[
            ("C-d", "markdown.half_page_down"),
            ("C-u", "markdown.half_page_up"),
            ("C-f", "markdown.page_down"),
            ("pagedown", "markdown.page_down"),
            ("C-b", "markdown.page_up"),
            ("pageup", "markdown.page_up"),
            ("escape", "mode.normal"),
            ("v", "mode.visual"),
            ("V", "mode.visual_line"),
            ("o", "visual.swap_ends"),
            ("y", "op.yank"),
            (":", "command.line"),
        ]);
        bind("text.visual", &[
            ("g j", "cursor.row_down"),
            ("g C-g", "buffer.count"),
            ("g k", "cursor.row_up"),
            ("C-n", "mc.add_next"),
            ("g z d", "mc.add_next"),
            ("g z m", "mc.add_all"),
            ("g z I", "mc.add_line_starts"),
            ("g z A", "mc.add_line_ends"),
            ("g s", "terminal.send"),
            ("space a s", "ai.send"),
            ("A-down", "edit.move_lines_down"),
            ("A-up", "edit.move_lines_up"),
            ("g r a", "lsp.code_action"),
            ("escape", "mode.normal"),
            ("v", "mode.visual"),
            ("V", "mode.visual_line"),
            ("o", "visual.swap_ends"),
            ("~", "edit.toggle_case"),
            (":", "command.line"),
            ("d", "op.delete"),
            ("x", "op.delete"),
            ("delete", "op.delete"),
            ("c", "op.change"),
            ("s", "op.change"),
            ("y", "op.yank"),
            ("g c", "op.comment"),
            (">", "op.indent"),
            ("<", "op.outdent"),
            ("p", "edit.paste_after"),
            ("P", "edit.paste_before"),
            ("g u", "op.lowercase"),
            ("g U", "op.uppercase"),
            ("g ~", "op.toggle_case"),
            ("g v", "visual.reselect"),
            ("u", "op.lowercase"),
            ("U", "op.uppercase"),
            ("J", "edit.join_lines"),
            ("r", "edit.replace_char"),
            ("D", "visual.delete_to_end"),
            ("X", "visual.delete_lines"),
            ("C", "visual.change_to_end"),
            ("S", "visual.change_lines"),
            ("R", "visual.change_lines"),
            ("Y", "visual.yank_lines"),
            ("I", "visual.insert"),
            ("A", "visual.append"),
            ("z z", "view.center"),
            ("z t", "view.top"),
            ("z b", "view.bottom"),
            ("C-e", "view.scroll_down"),
            ("C-y", "view.scroll_up"),
            ("m", "mark.set"),
            ("C-[", "mode.normal"),
            ("C-v", "mode.visual_block"),
            ("O", "visual.swap_corners"),
            ("=", "op.reindent"),
            ("C-a", "edit.increment"),
            ("C-x", "edit.decrement"),
            ("g C-a", "visual.increment_each"),
            ("g C-x", "visual.decrement_each"),
        ]);
        bind("palette", &[
            ("C-V", "edit.paste"),
            ("S-insert", "edit.paste"),
            ("escape", "palette.close"),
            ("left", "palette.left"),
            ("right", "palette.right"),
            ("C-h", "palette.left"),
            ("C-l", "palette.right"),
            ("C-left", "palette.word_left"),
            ("C-right", "palette.word_right"),
            ("enter", "palette.accept"),
            ("down", "palette.next"),
            ("tab", "palette.complete"),
            ("C-n", "palette.next"),
            ("C-j", "palette.next"),
            ("up", "palette.prev"),
            ("S-tab", "palette.prev"),
            ("C-p", "palette.prev"),
            ("C-k", "palette.prev"),
            ("backspace", "palette.backspace"),
            ("S-backspace", "palette.backspace"),
            ("A-backspace", "palette.delete_word"),
            ("A-delete", "palette.delete_word"),
            ("C-backspace", "palette.delete_word"),
            ("C-delete", "palette.delete_word_forward"),
            ("C-[", "palette.close"),
        ]);
        bind("question", &[
            ("y", "palette.accept"),
            ("n", "palette.close"),
            ("escape", "palette.close"),
        ]);
        bind("picker", &[
            ("j", "palette.next"),
            ("k", "palette.prev"),
            ("e", "picker.only_errors"),
            ("w", "picker.only_warnings"),
            ("i", "picker.only_info"),
            ("h", "picker.only_hints"),
            ("tab", "picker.scope"),
            ("a", "picker.quick_fix"),
            ("c", "picker.ask_agent"),
        ]);
        for layer in ["files", "files.legacy"] {
            bind(layer, &[
                ("j", "files.down"),
                ("down", "files.down"),
                ("k", "files.up"),
                ("up", "files.up"),
                ("h", "files.parent"),
                ("left", "files.parent"),
                ("backspace", "files.parent"),
                ("l", "files.enter"),
                ("right", "files.enter"),
                ("enter", "files.enter"),
                ("pagedown", "files.page_down"),
                ("pageup", "files.page_up"),
                ("G", "files.bottom"),
                (".", "files.toggle_hidden"),
                ("M", "files.maximize"),
                ("space", "files.mark"),
                ("a", "files.new"),
                ("r", "files.rename"),
                ("R", "files.git_move"),
                ("X", "files.git_remove"),
                ("d", "files.trash"),
                ("D", "files.delete"),
                ("y", "files.copy"),
                ("x", "files.cut"),
                ("p", "files.paste"),
                ("escape", "files.close"),
                ("q", "files.close"),
                ("?", "help.keymap"),
                ("C-p", "palette.open"),
                ("C-q", "editor.quit"),
            ]);
        }
        // yazi's default keys; `X` stays git's, `Y` alone forgets what was copied.
        bind("files", &[
            ("o", "files.enter"),
            ("g g", "files.top"),
            ("home", "files.top"),
            ("end", "files.bottom"),
            ("C-d", "files.half_page_down"),
            ("C-u", "files.half_page_up"),
            ("C-f", "files.page_down"),
            ("C-b", "files.page_up"),
            ("/", "files.find"),
            ("n", "files.find_next"),
            ("N", "files.find_prev"),
            ("f", "files.search"),
            ("Y", "files.copy_cancel"),
            ("P", "files.paste_over"),
            ("A", "files.bulk_create"),
            ("C-c", "files.stop"),
            ("s", "files.search_names"),
            ("S", "files.search_text"),
            ("z", "files.jump"),
            ("Z", "files.jump_visited"),
            ("g space", "files.go_to"),
            ("g h", "files.go_home"),
            ("g c", "files.go_config"),
            ("g d", "files.go_downloads"),
            ("g t", "files.go_trash"),
            ("g f", "files.follow_link"),
            ("H", "files.history_back"),
            ("L", "files.history_forward"),
            ("J", "files.preview_down"),
            ("K", "files.preview_up"),
            ("C-a", "files.mark_all"),
            ("C-r", "files.mark_invert"),
            ("v", "files.mark_range"),
            ("V", "files.unmark_range"),
            ("c c", "files.copy_path"),
            ("c d", "files.copy_folder"),
            ("c f", "files.copy_name"),
            ("c n", "files.copy_stem"),
            ("-", "files.link"),
            ("_", "files.link_relative"),
            ("C--", "files.link_hard"),
            (", l", "files.sort_name"),
            (", L", "files.sort_name_reverse"),
            (", n", "files.sort_natural"),
            (", N", "files.sort_natural_reverse"),
            (", e", "files.sort_extension"),
            (", E", "files.sort_extension_reverse"),
            (", s", "files.sort_size"),
            (", S", "files.sort_size_reverse"),
            (", m", "files.sort_modified"),
            (", M", "files.sort_modified_reverse"),
            (", b", "files.sort_created"),
            (", B", "files.sort_created_reverse"),
            ("m s", "files.show_size"),
            ("m p", "files.show_permissions"),
            ("m m", "files.show_modified"),
            ("m b", "files.show_created"),
            ("m n", "files.show_none"),
        ]);
        bind("files.legacy", &[
            ("C-d", "files.page_down"),
            ("C-u", "files.page_up"),
            ("g", "files.top"),
            ("/", "files.search"),
        ]);
        bind("files.names", &[
            ("C-c C-c", "files.names_finish"),
            ("C-c C-k", "files.names_cancel"),
        ]);
        bind("files.search", &[
            ("C-V", "edit.paste"),
            ("S-insert", "edit.paste"),
            ("escape", "files.search_cancel"),
            ("enter", "files.search_done"),
            ("backspace", "files.search_backspace"),
            ("A-backspace", "palette.delete_word"),
            ("A-delete", "palette.delete_word"),
            ("C-backspace", "palette.delete_word"),
            ("down", "files.down"),
            ("up", "files.up"),
        ]);
        bind("menu", &[
            ("j", "menu.next"),
            ("down", "menu.next"),
            ("k", "menu.prev"),
            ("up", "menu.prev"),
            ("enter", "menu.accept"),
            ("escape", "menu.close"),
        ]);
        bind("confirm", &[
            ("y", "substitute.yes"),
            ("n", "substitute.no"),
            ("a", "substitute.all"),
            ("l", "substitute.last"),
            ("q", "substitute.quit"),
            ("escape", "substitute.quit"),
        ]);
        k
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chains_prefixes_and_overrides() {
        let mut k = Keymaps::default();
        let normal = ["text.normal", "text.motion", "text"];
        assert!(matches!(k.lookup(&normal, "g"), Lookup::Prefix));
        assert!(matches!(k.lookup(&normal, "g g"), Lookup::Command("motion.first_line")));
        assert!(matches!(k.lookup(&normal, "C-s"), Lookup::Command("buffer.save")), "falls through to the shared layer");
        assert!(matches!(k.lookup(&normal, "Q"), Lookup::None));
        k.set("text.normal", "  space   f ", Some("buffer.open")).unwrap();
        assert!(matches!(k.lookup(&normal, "space"), Lookup::Prefix));
        assert!(matches!(k.lookup(&normal, "space f"), Lookup::Command("buffer.open")));
        assert_eq!(k.hint_for(&["picker", "palette"], "palette.next").as_deref(), Some("j"));
        assert_eq!(k.hint_for(&["palette"], "palette.next").as_deref(), Some("↓"));
        assert_eq!(k.hint_for(&["files"], "files.half_page_down").as_deref(), Some("Ctrl+D"));
        assert_eq!(k.hint_for(&["files"], "nope"), None);
        k.set("text.normal", "x", None).unwrap();
        assert!(matches!(k.lookup(&normal, "x"), Lookup::None));
        assert!(k.set("nope", "x", Some("a")).is_err());
    }
}
