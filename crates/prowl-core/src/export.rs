//! The configuration in effect as Lua, in a scratch buffer to read, edit and save (M7,
//! `config.export` and one command per category). Everything is written, defaults too, so it
//! gives the same configuration on its own.

use std::{collections::HashMap, fmt::Write, path::Path};

use serde_json::Value;

use crate::{
    buffer::Buffer,
    editor::{Command, Editor},
    keymap::{Keymaps, LAYERS},
    palette::tilde,
    syntax::Syntax,
    theme::{FALLBACKS, Token, Tokens},
    vimregex::{OPTIONS, Takes},
};

/// Every key binding, by layer; a default key init.lua unbound is unbound here too.
pub fn keymap(k: &Keymaps) -> String {
    let defaults = Keymaps::default();
    let mut s = String::from("-- Keys: layer, keys, command\n");
    // The scripts' layers last.
    let mut layers = LAYERS.to_vec();
    let mut more: Vec<&str> = k.0.keys().map(String::as_str).filter(|l| !LAYERS.contains(l)).collect();
    more.sort();
    layers.extend(more);
    for layer in layers {
        let (now, was) = (k.0.get(layer), defaults.0.get(layer));
        let mut lines: Vec<(&String, String)> = now.into_iter().flatten().map(|(keys, cmd)| (keys, format!("prowl.keymap.set({layer:?}, {keys:?}, {cmd:?})\n"))).collect();
        let gone = was.into_iter().flatten().filter(|(keys, _)| !now.is_some_and(|m| m.contains_key(*keys)));
        lines.extend(gone.map(|(keys, _)| (keys, format!("prowl.keymap.del({layer:?}, {keys:?})\n"))));
        lines.sort();
        if !lines.is_empty() {
            s.push('\n');
        }
        s.extend(lines.into_iter().map(|l| l.1));
    }
    s
}

/// A whole theme file: every token, the roles the theme leaves to their fallbacks included.
pub fn theme(t: &Tokens) -> String {
    let mut lines: Vec<String> = t.iter().map(|(k, v)| match v {
        Token::Str(v) => format!("  [{k:?}] = {v:?},\n"),
        Token::Num(v) => format!("  [{k:?}] = {v},\n"),
    }).collect();
    lines.extend(FALLBACKS.iter().filter(|(k, _)| !t.contains_key(*k)).map(|(k, v)| format!("  [{k:?}] = {v:?},\n")));
    lines.sort();
    format!("return {{\n{}}}\n", lines.concat())
}

/// A JSON value as a Lua one; null, which init.lua cannot give, is nil.
fn lua(v: &Value) -> String {
    match v {
        Value::Null => "nil".into(),
        Value::String(s) => format!("{s:?}"),
        Value::Array(a) => format!("{{ {} }}", a.iter().map(lua).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!("{{ {} }}", o.iter().map(|(k, v)| format!("[{k:?}] = {}", lua(v))).collect::<Vec<_>>().join(", ")),
        v => v.to_string(),
    }
}

impl Editor {
    /// What `prowl.language.set` gave; the built-in languages need no line.
    fn export_languages(&self) -> String {
        let mut s = String::from("-- Languages, on top of the built-in ones\n");
        for l in &self.languages.declared {
            let list = |l: &Vec<String>| lua(&l.clone().into());
            let text = |t: &String| format!("{t:?}");
            let fields = [
                ("ext", l.ext.as_ref().map(list)),
                ("files", l.files.as_ref().map(list)),
                ("grammar", l.grammar.as_ref().map(text)),
                ("commit", l.commit.as_ref().map(text)),
                ("server", l.server.as_ref().map(|s| if s.is_empty() { "false".into() } else { text(s) })),
                ("root", l.root.as_ref().map(list)),
                ("comment", l.comment.as_ref().map(text)),
                ("id", l.id.as_ref().map(text)),
                ("options", l.options.as_ref().map(lua)),
            ];
            let fields: String = fields.into_iter().filter_map(|(k, v)| Some(format!("  {k} = {},\n", v?))).collect();
            let _ = writeln!(s, "prowl.language.set({:?}, {{\n{fields}}})", l.name);
        }
        s
    }

    fn export_options(&self) -> String {
        let mut s = String::from("-- Options\n");
        for (name, takes) in &OPTIONS {
            let value = self.search.opts.value(name);
            // init.lua's true and false read better without quotes.
            let _ = if *takes == Takes::Flag { writeln!(s, "prowl.option.set({name:?}, {value})") } else { writeln!(s, "prowl.option.set({name:?}, {value:?})") };
        }
        s
    }

    fn export_compile(&self) -> String {
        let c = &self.compile;
        let mut all = c.commands.clone();
        // One without `{file}` cannot be said in init.lua, which would add it.
        all.extend(c.overrides.iter().filter(|(_, cmd)| cmd.contains("{file}")).map(|(e, c)| (e.clone(), c.clone())));
        let mut lines: Vec<_> = all.iter().map(|(ext, cmd)| format!("prowl.cc.set({ext:?}, {cmd:?})\n")).collect();
        lines.sort();
        if lines.is_empty() {
            lines.push("-- none set; for example: prowl.cc.set(\"cpp\", \"clang++\", \"-Wall -O0 -g\")\n".into());
        }
        format!("-- Compile commands, by file extension\n{}", lines.concat())
    }

    /// Everything init.lua can say.
    pub fn export_config(&self) -> String {
        format!("-- Theme (its colors, fonts and sizes: \"Export Theme\")\nprowl.theme.set({:?})\n\n{}\n{}\n{}\n{}", self.theme_name, self.export_options(), self.export_compile(), self.export_languages(), keymap(&self.keymaps))
    }

    /// `text` in a new scratch buffer, highlighted as Lua, under `note` on how to keep it
    /// (`DIR`: the config directory).
    fn show_export(&mut self, note: &str, text: &str) {
        let dir = self.languages.dir.as_deref().map_or("~/.config/prowl".into(), tilde);
        let mut b = Buffer::new(&format!("{}\n\n{text}", note.replace("DIR", &dir)), None);
        b.syntax = self.languages.for_path(Path::new("init.lua")).and_then(Result::ok).and_then(|l| Syntax::new(l).ok());
        self.buffers.push(b);
        self.vim.mode = crate::modal::Mode::Normal;
        self.show_buffer(self.buffers.len() - 1);
        self.message = "exported, not saved".into();
    }
}

const PART: &str = "-- Exported by Prowl: copy what you want into DIR/init.lua.";

pub(crate) fn commands(m: &mut HashMap<&'static str, Command>) {
    let cmds: &[(&'static str, Command)] = &[
        ("config.export", |e| e.show_export("-- Exported by Prowl. `:w DIR/init.lua` saves it there. If that file exists,\n-- `:w!` replaces it: comments, loops and functions you wrote in it are not in here.", &e.export_config())),
        ("config.export_compile", |e| e.show_export(PART, &e.export_compile())),
        ("config.export_keymap", |e| e.show_export(PART, &keymap(&e.keymaps))),
        ("config.export_options", |e| e.show_export(PART, &e.export_options())),
        ("config.export_theme", |e| e.show_export("-- Exported by Prowl. `:w DIR/themes/my-theme.lua` saves it as a theme of yours,\n-- which \"Change Theme\" then lists. Your theme.lua is already in it.", &theme(&e.theme_tokens))),
    ];
    m.extend(cmds.iter().copied());
}
