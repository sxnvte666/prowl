//! Keymaps belong to buffer types (spec 3.2). A layer maps key sequences to command names; a mode
//! looks keys up through a chain of layers, and the first layer that knows the sequence wins.
//! Key strings: optional "C-", "A-", "S-" prefixes, then a lowercase key name ("left", "pagedown",
//! "space", "escape") or the typed character ("z", "Z", "$"). Shift is spelled out only for named
//! keys. A sequence is key strings separated by spaces: "g g", "i (".

use std::collections::HashMap;

/// Text buffer layers (`text` is shared by all its modes; `completion` comes first in Insert mode
/// while the completion menu is open), then the palette buffer type and the `:s///c` confirm prompt.
pub const LAYERS: [&str; 9] = ["text", "text.normal", "text.visual", "text.operator", "text.motion", "text.insert", "completion", "palette", "confirm"];

pub struct Keymaps(pub(crate) HashMap<&'static str, HashMap<String, String>>);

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
        let name = LAYERS.iter().find(|l| **l == layer).ok_or_else(|| format!("unknown keymap layer {layer:?} (layers: {})", LAYERS.join(", ")))?;
        let keys = keys.split_whitespace().collect::<Vec<_>>().join(" ");
        if keys.is_empty() {
            return Err("empty key sequence".into());
        }
        let map = self.0.entry(name).or_default();
        match cmd {
            Some(c) => map.insert(keys, c.into()),
            None => map.remove(&keys),
        };
        Ok(())
    }

    pub fn commands(&self) -> impl Iterator<Item = &str> {
        self.0.values().flat_map(|m| m.values().map(String::as_str))
    }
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
            ("C-pagedown", "buffer.next"),
            ("C-pageup", "buffer.prev"),
            ("C-w", "buffer.close"),
            ("A-v", "window.split_right"),
            ("A-s", "window.split_down"),
            ("A-q", "window.close"),
            ("C-tab", "window.focus_next"),
            ("C-S-tab", "window.focus_prev"),
            ("C-p", "palette.open"),
            ("C-P", "palette.open"),
            ("C-o", "buffer.open"),
            ("f5", "theme.reload"),
            ("C-q", "editor.quit"),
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
        ]);
        bind("completion", &[
            ("down", "completion.next"),
            ("C-n", "completion.next"),
            ("up", "completion.prev"),
            ("C-p", "completion.prev"),
            ("tab", "completion.accept"),
            ("enter", "completion.accept"),
            ("C-y", "completion.accept"),
            ("C-e", "completion.close"),
        ]);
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
        ]);
        bind("text.normal", &[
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
            ("x", "edit.delete_char"),
            ("delete", "edit.delete_char"),
            ("X", "edit.delete_char_back"),
            ("D", "edit.delete_to_line_end"),
            ("C", "edit.change_to_line_end"),
            ("Y", "edit.yank_line"),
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
            ("&", "edit.substitute_repeat"),
            ("z a", "fold.toggle"),
            ("] d", "diagnostic.next"),
            ("[ d", "diagnostic.prev"),
            ("g d", "lsp.definition"),
            ("g r i", "lsp.implementation"),
            ("g r t", "lsp.type_definition"),
            ("g r n", "lsp.rename"),
            ("g r a", "lsp.code_action"),
            ("K", "lsp.hover"),
            ("z o", "fold.open"),
            ("z c", "fold.close"),
            ("z R", "fold.open_all"),
            ("z M", "fold.close_all"),
            ("z O", "fold.open_recursive"),
            ("z C", "fold.close_recursive"),
        ]);
        // Operators and visual mode share the text objects.
        let objects: &[(&str, &str)] = &[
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
        bind("text.operator", &[("escape", "mode.normal"), ("d", "op.delete"), ("c", "op.change"), ("y", "op.yank")]);
        bind("text.visual", objects);
        bind("text.visual", &[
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
            ("p", "edit.paste_after"),
            ("P", "edit.paste_after"),
        ]);
        bind("palette", &[
            ("escape", "palette.close"),
            ("enter", "palette.accept"),
            ("down", "palette.next"),
            ("tab", "palette.next"),
            ("C-n", "palette.next"),
            ("C-j", "palette.next"),
            ("up", "palette.prev"),
            ("S-tab", "palette.prev"),
            ("C-p", "palette.prev"),
            ("C-k", "palette.prev"),
            ("backspace", "palette.backspace"),
            ("S-backspace", "palette.backspace"),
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
        assert!(matches!(k.lookup(&normal, "q"), Lookup::None));
        k.set("text.normal", "  space   f ", Some("buffer.open")).unwrap();
        assert!(matches!(k.lookup(&normal, "space"), Lookup::Prefix));
        assert!(matches!(k.lookup(&normal, "space f"), Lookup::Command("buffer.open")));
        k.set("text.normal", "x", None).unwrap();
        assert!(matches!(k.lookup(&normal, "x"), Lookup::None));
        assert!(k.set("nope", "x", Some("a")).is_err());
    }
}
