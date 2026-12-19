//! What Lua scripts (plugins and init.lua) need from the editor (decision 0010). prowl-core knows
//! no Lua: a script's command, a picked row or an event waits in `Editor::calls`, and the app
//! has prowl-lua run them right after the key or click that made them.

use crate::{
    buffer::{Buffer, Sel},
    editor::Editor,
    palette::{Kind, Palette},
};

/// What `prowl.event.on` listens to, and when it happens.
pub const EVENTS: [(&str, &str); 3] = [("buffer.open", "after a file opens"), ("buffer.save", "after a file is saved"), ("editor.quit", "before Prowl closes or the plugin stops")];

/// Something a script has to do, in the order it came up.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    /// A command a script made.
    Command(String),
    /// The row picked in a script's list: the script, the row and its number (from 1).
    Pick(String, String, usize),
    /// One of `EVENTS` happened.
    Event(&'static str),
    /// The plugin palette switches this plugin on or off.
    Toggle(String),
}

/// A row of the plugin palette.
#[derive(Clone, Debug, PartialEq)]
pub struct Plugin {
    pub name: String,
    /// The first comment line of its file.
    pub about: String,
    /// "on", "off" or "error".
    pub state: &'static str,
}

impl Editor {
    /// Runs any command by name; false when there is none.
    pub fn run_name(&mut self, name: &str) -> bool {
        match self.registry.get(name) {
            Some(c) => {
                self.run(c);
                self.settle();
            }
            None if self.registry.has(name) => self.call_command(name),
            None => return false,
        }
        true
    }

    /// A script's command: waits for the app to run it.
    pub(crate) fn call_command(&mut self, name: &str) {
        self.message.clear();
        self.calls.push(Call::Command(name.into()));
    }

    /// A new text buffer called `name`, whose keys come from the layer of that name first. It is
    /// a scratch buffer: closing it asks nothing.
    pub fn new_named_buffer(&mut self, name: &str, text: &str) {
        let mut b = Buffer::new(text, None);
        b.label = Some(name.into());
        self.buffers.push(b);
        self.vim.mode = crate::modal::Mode::Normal;
        self.show_buffer(self.buffers.len() - 1);
        self.message.clear();
    }

    /// Adds `text` at the end of the buffer and puts the cursor after it.
    pub fn append_text(&mut self, text: &str) -> Result<(), String> {
        if self.buf().special() {
            return Err(format!("{} has no text", self.buf().name()));
        }
        let len = self.buf().rope.len_chars();
        self.set_sel(Sel::at(len));
        self.edit_at(len..len, text, len + text.chars().count(), None);
        Ok(())
    }

    /// A list called `name` of script `owner`.
    pub fn open_list(&mut self, owner: &str, name: &str, items: Vec<String>) {
        let mut p = Palette::new(Kind::List, items, String::new());
        p.list = (owner.into(), name.into());
        self.palette = Some(p);
    }

    /// `plugin.list`: every plugin, what it is and whether it is on; Enter switches it.
    pub fn open_plugins(&mut self, selected: usize) {
        let row = |p: &Plugin| {
            let row = if p.about.is_empty() { p.name.clone() } else { format!("{}: {}", p.name, p.about) };
            // Short of the state on the right.
            if row.chars().count() > 60 { row.chars().take(59).chain(['…']).collect() } else { row }
        };
        let mut p = Palette::new(Kind::Plugins, self.plugins.iter().map(row).collect(), String::new());
        p.ids = self.plugins.iter().map(|p| p.state.to_string()).collect();
        p.selected = selected.min(self.plugins.len().saturating_sub(1));
        self.palette = Some(p);
    }
}
