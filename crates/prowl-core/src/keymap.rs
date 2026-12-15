//! Keymaps belong to buffer types (spec 3.2): key string -> command name.
//! Key strings: optional "C-", "A-", "S-" prefixes, then a lowercase key name ("left", "pagedown",
//! "tab") or the typed character ("z", "Z", "\\"). Shift is spelled out only for named keys.

use std::collections::HashMap;

pub struct Keymap(pub(crate) HashMap<&'static str, &'static str>);

impl Keymap {
    pub fn get(&self, key: &str) -> Option<&'static str> {
        self.0.get(key).copied()
    }
}

/// Text buffer type. Non-modal until M2 adds Normal/Insert/Visual; Lua configuration comes in M2 too.
pub fn text() -> Keymap {
    Keymap(HashMap::from([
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
        ("C-s", "buffer.save"),
        ("C-pagedown", "buffer.next"),
        ("C-pageup", "buffer.prev"),
        ("C-w", "buffer.close"),
        ("A-v", "window.split_right"),
        ("A-s", "window.split_down"),
        ("A-q", "window.close"),
        ("C-tab", "window.focus_next"),
        ("C-S-tab", "window.focus_prev"),
        ("f5", "theme.reload"),
        ("C-q", "editor.quit"),
    ]))
}
