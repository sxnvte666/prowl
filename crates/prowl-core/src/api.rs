//! Completion of what the `prowl.*` functions take, in a Lua file (decision 0016): option names and
//! their values, commands, key layers, events, themes, languages. The choices are the editor's own
//! lists, so a plugin's commands are there too; only which argument takes what is said here.

use crate::{editor::Editor, keymap::display, language::FIELDS, plugin::EVENTS, titles::title, vimregex::{OPTIONS, Opts, Takes}};

/// The argument the end of a text is in.
#[derive(Debug, PartialEq)]
struct Arg<'a> {
    /// `option.set`.
    func: &'a str,
    /// The arguments before it, strings without their quotes.
    before: Vec<&'a str>,
    /// In a string, and the byte where what is typed starts.
    quoted: bool,
    start: usize,
    /// In the table that is the argument, where a field's name goes.
    field: bool,
}

/// A row of the menu: the name, a note, and the snippet to put in when it is not just the name.
pub(crate) type Row = (String, String, Option<String>);

/// The `prowl.*` call `text` ends in, the innermost one.
fn arg_at(text: &str) -> Option<Arg<'_>> {
    text.rmatch_indices("prowl.").filter(|(i, _)| !text[..*i].ends_with(|c: char| c.is_alphanumeric() || "_.:".contains(c))).find_map(|(i, name)| open_call(text, i + name.len()))
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// For a text that ends in `prowl.` or `prowl.option.` and a part of the next name: the domain (none
/// yet: empty), and the byte where that name starts.
fn name_at(text: &str) -> Option<(&str, usize)> {
    let start = text.trim_end_matches(is_name).len();
    let before = text[..start].strip_suffix('.')?;
    let prowl = |t: &str| t.strip_suffix("prowl").is_some_and(|t| !t.ends_with(|c: char| c.is_alphanumeric() || "_.:".contains(c)));
    if prowl(before) {
        return Some(("", start));
    }
    let domain = before.trim_end_matches(is_name).len();
    before[..domain].strip_suffix('.').is_some_and(prowl).then(|| (&before[domain..], start))
}

/// The call whose function's name starts at `at`, when `text` ends in one of its arguments and not
/// in another call, deeper in a table or in a comment there.
fn open_call(text: &str, at: usize) -> Option<Arg<'_>> {
    let end = at + text[at..].find(|c: char| !(is_name(c) || c == '.'))?;
    let open = end + text[end..].find(|c: char| !c.is_whitespace())?;
    let parens = text[open..].starts_with('(');
    if !parens && !text[open..].starts_with(['"', '\'']) {
        return None; // `prowl.theme.set "dark"` is a call too
    }
    let from = open + parens as usize;
    let (mut arg, mut before, mut depth, mut quote) = (from, Vec::new(), 0, None);
    let mut item = None; // where a field of the argument's table starts
    let mut chars = text[from..].char_indices().map(|(i, c)| (from + i, c));
    while let Some((i, c)) = chars.next() {
        match (quote, c) {
            (Some(_), '\\') => _ = chars.next(),
            (Some((q, _)), _) if c == q => {
                quote = None;
                if !parens {
                    return None;
                }
            }
            (Some(_), '\n') => return None, // never closed
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some((c, i)),
            (None, '-') if text[i..].starts_with("--") => {
                let (end, _) = chars.find(|c| c.1 == '\n')?;
                if text[arg..i].trim().is_empty() {
                    arg = end;
                }
                item = item.map(|f: usize| if text[f..i].trim().is_empty() { end } else { f });
            }
            (None, '[') if text[i..].starts_with("[[") => {
                let close = i + text[i..].find("]]")?;
                chars.find(|c| c.0 == close + 1)?;
            }
            (None, '(' | '{' | '[') => {
                depth += 1;
                if depth == 1 {
                    item = (c == '{').then_some(i + 1);
                }
            }
            (None, ',' | ';') if depth == 1 => item = item.map(|_| i + 1),
            (None, ')' | '}' | ']') if depth == 0 => return None,
            (None, ')' | '}' | ']') => depth -= 1,
            (None, ',') if depth == 0 => {
                before.push(text[arg..i].trim().trim_matches(['"', '\'']));
                arg = i + 1;
            }
            _ => {}
        }
    }
    if let (1, None, Some(f)) = (depth, quote, item) {
        let start = text.len() - text[f..].trim_start().len();
        return text[start..].chars().all(is_name).then_some(Arg { func: &text[at..end], before, quoted: false, start, field: true });
    }
    let (start, quoted) = match quote {
        Some((_, q)) if text[arg..q].trim().is_empty() => (q + 1, true),
        None => (text.len() - text[arg..].trim_start().len(), false),
        _ => return None,
    };
    (depth == 0 && (quoted || text[start..].chars().all(is_name))).then_some(Arg { func: &text[at..end], before, quoted, start, field: false })
}

/// `set("${1:name}", ${2:value})`: a call with its arguments to fill in, those that may be left out
/// left out. `args` as `Editor::api` has them.
fn call(name: &str, args: &str) -> String {
    let args = args.split(", ").filter_map(|a| a.split_once(": ")).filter(|a| !a.1.ends_with('?')).zip(1..).map(|((arg, kind), n)| match kind {
        "string" => format!("\"${{{n}:{arg}}}\""),
        "function" => format!("function()\n\t${n}\nend"),
        "table" => format!("{{ ${n} }}"),
        _ => format!("${{{n}:{arg}}}"),
    });
    format!("{name}({})", args.collect::<Vec<_>>().join(", "))
}

/// `"vim" or "rust", default "vim"`.
fn describe(name: &str, takes: &Takes, defaults: &Opts) -> String {
    let default = defaults.value(name);
    match takes {
        Takes::Flag => format!("true or false, default {default}"),
        Takes::OneOf(all) => format!("{}, default {default:?}", all.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>().join(" or ")),
        Takes::Text(like) => format!("string, like {like:?}"),
    }
}

impl Editor {
    /// The text a `prowl.*` call could be in, up to the cursor (or a selected placeholder) of a Lua
    /// buffer, and its first char.
    fn api_text(&self) -> Option<(usize, String)> {
        let b = self.buf();
        let lua = b.path.as_deref().and_then(|p| self.languages.spec(p)).is_some_and(|s| s.name == "lua") || b.syntax.as_ref().is_some_and(|s| s.lang.name == "lua");
        let head = self.view().sel.range().start;
        // shortcut: a call that began more than 20 lines above is not seen, look further back if one is ever written
        let first = b.rope.line_to_char(b.rope.char_to_line(head).saturating_sub(20));
        lua.then(|| (first, b.rope.slice(first..head).into()))
    }

    /// The char where the `prowl.*` name or argument at the cursor starts.
    pub(crate) fn api_start(&self) -> Option<usize> {
        let (first, text) = self.api_text()?;
        let start = name_at(&text).map(|n| n.1).or_else(|| Some(arg_at(&text)?.start))?;
        Some(first + text[..start].chars().count())
    }

    /// For the `prowl.*` name or argument being typed at the cursor of a Lua buffer: the char where it
    /// starts, and what it can be, each with a note. None when that is anything.
    pub(crate) fn api_values(&self) -> Option<(usize, Vec<Row>)> {
        let (first, text) = self.api_text()?;
        if let Some((domain, start)) = name_at(&text) {
            let called = self.buf().rope.get_char(self.view().sel.head) == Some('(');
            let mut names: Vec<Row> = Vec::new();
            for (f, args) in &self.api {
                let Some((d, action)) = f.split_once('.') else { continue };
                match names.last_mut() {
                    _ if !domain.is_empty() => names.extend((d == domain).then(|| (action.into(), format!("({args})"), (!called).then(|| call(action, args))))),
                    Some((last, actions, _)) if last == d => *actions += &format!(", {action}"),
                    _ => names.push((d.into(), action.into(), None)),
                }
            }
            return (!names.is_empty()).then(|| (first + text[..start].chars().count(), names));
        }
        let arg = arg_at(&text)?;
        if arg.field {
            let field = |(name, kind): (&str, &str)| match kind {
                "list" => (name.into(), "list of strings".into(), Some(format!("{name} = {{ \"$1\" }}"))),
                "table" => (name.into(), kind.into(), Some(format!("{name} = {{ $1 }}"))),
                _ => (name.into(), kind.into(), Some(format!("{name} = \"$1\""))),
            };
            return (arg.func == "language.set" && arg.before.len() == 1).then(|| (first + text[..arg.start].chars().count(), FIELDS.map(field).to_vec()));
        }
        let plain = |names: Vec<String>| names.into_iter().map(|n| (n, String::new())).collect();
        let values: Vec<(String, String)> = match (arg.func, arg.before.len()) {
            ("option.set", 1) => {
                let (name, takes) = OPTIONS.iter().find(|o| o.0 == arg.before[0])?;
                let all: &[&str] = match takes {
                    Takes::Flag => &["true", "false"],
                    Takes::OneOf(all) => all,
                    Takes::Text(_) => return None,
                };
                let quotes = !arg.quoted && matches!(takes, Takes::OneOf(_));
                let defaults = Opts::default();
                all.iter().map(|v| (if quotes { format!("{v:?}") } else { v.to_string() }, if *v == defaults.value(name) { "default".into() } else { String::new() })).collect()
            }
            _ if !arg.quoted => return None,
            ("option.set", 0) => {
                let defaults = Opts::default();
                OPTIONS.iter().map(|(n, t)| (n.to_string(), describe(n, t, &defaults))).collect()
            }
            ("keymap.set" | "keymap.del", 0) => plain(self.keymaps.layers()),
            ("keymap.del", 1) => {
                let mut keys: Vec<_> = self.keymaps.0.get(arg.before[0])?.iter().map(|(k, c)| (k.clone(), format!("{}  {}", display(k), title(c)))).collect();
                keys.sort();
                keys
            }
            ("keymap.set", 2) | ("command.run", 0) => {
                let mut names: Vec<_> = self.registry.names().map(|n| (n.to_string(), title(n).into_owned())).collect();
                names.sort();
                names
            }
            ("event.on", 0) => EVENTS.iter().map(|e| (e.0.into(), e.1.into())).collect(),
            ("theme.set", 0) => plain(self.themes.clone()),
            ("language.set", 0) => self.languages.specs.iter().map(|s| (s.name.clone(), s.ext.iter().flatten().map(|e| format!(".{e}")).collect::<Vec<_>>().join(" "))).collect(),
            ("cc.set", 0) => self.languages.specs.iter().flat_map(|s| s.ext.iter().flatten().map(|e| (e.clone(), s.name.clone()))).collect(),
            _ => return None,
        };
        Some((first + text[..arg.start].chars().count(), values.into_iter().map(|(name, note)| (name, note, None)).collect()))
    }

    /// At a field of a table: its names wait for a letter, so that Enter after `{` is a new line.
    pub(crate) fn api_in_table(&self) -> bool {
        self.api_text().is_some_and(|(_, text)| arg_at(&text).is_some_and(|a| a.field))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;

    #[test]
    fn finds_the_argument_being_typed() {
        let at = |t: &'static str| arg_at(t).map(|a| (a.func, a.before, a.quoted, &t[a.start..]));
        assert_eq!(at("prowl.option.set(\"reg"), Some(("option.set", vec![], true, "reg")));
        assert_eq!(at("x()\nprowl.option.set('text.wrap', t"), Some(("option.set", vec!["text.wrap"], false, "t")));
        assert_eq!(at("prowl.keymap.set(\"text\", -- a, b\n  \"g \\\" ,\", \"buffer."), Some(("keymap.set", vec!["text", "g \\\" ,"], true, "buffer.")));
        assert_eq!(at("prowl.cc.set([[a,]], "), Some(("cc.set", vec!["[[a,]]"], false, "")));
        assert_eq!(at("prowl.theme.set \"da"), Some(("theme.set", vec![], true, "da")));
        assert_eq!(at("prowl.command.set(\"a.b\", function() prowl.command.run(\""), Some(("command.run", vec![], true, "")), "the inner call");
        assert_eq!(at("prowl.command.set(\"a.b\", function() prowl.buffer.text() end, \"").map(|a| a.0), Some("command.set"), "the inner one is closed");
        let field = |t: &'static str| arg_at(t).filter(|a| a.field).map(|a| &t[a.start..]);
        assert_eq!(field("prowl.language.set(\"c\", {\n  ext = { \"c\", \"h\" }, -- x\n  gr"), Some("gr"));
        assert_eq!(field("prowl.language.set(\"c\", { -- x\n"), Some(""));
        for none in ["prowl.language.set(\"c\", { ext = ", "prowl.language.set(\"c\", { ext = { a", "prowl.language.set(\"c\", f(a", "prowl.option.set(\"a\", true) \"", "prowl.language.set(\"c\", { \"", "prowl.option.set(\"a\" .. \"", "prowl.option.set( -- \"", "myprowl.option.set(\"", "prowl.theme.set \"dark\" \"", "option.set(\""] {
            assert_eq!(at(none), None, "{none}");
        }
    }

    #[test]
    fn completes_what_the_functions_take() {
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let mut e = Editor::new(vec![Buffer::new("", Some("/nowhere/init.lua".into()))], Box::new(NoClip));
        e.registry.set_scripts(vec!["mine.open".into()]);
        e.keymaps.add_layer("mine");
        e.themes = vec!["dark".into(), "miasma".into()];
        let api = [("command.set", "name: string, fn: function"), ("keymap.del", "layer: string, keys: string"), ("keymap.set", "layer: string, keys: string, command: string"), ("option.set", "name: string, value: any")];
        e.api = api.map(|(f, args)| (f.into(), args.into())).to_vec();
        let typed = |e: &mut Editor, keys: &str| {
            for c in keys.chars() {
                let key = if c == ' ' { "space".to_string() } else { c.to_string() };
                e.key(&key, Some(&c.to_string()));
                e.sync_lsp();
            }
        };
        let shown = |e: &Editor| e.lsp.completion.as_ref().map(|c| c.menu.matches.iter().map(|m| c.items[m.0].label.clone()).collect::<Vec<_>>()).unwrap_or_default();
        // A new line, the keys, then what the menu offers.
        let mut after = |keys: &str| {
            e.key("escape", None);
            e.key("escape", None);
            typed(&mut e, &format!("o{keys}"));
            shown(&e)
        };
        assert_eq!(after("prowl."), ["command", "keymap", "option"]);
        assert_eq!(after("prowl.keymap."), ["del", "set"]);
        assert_eq!(after("f(prowl.keymap.s"), ["set"]);
        assert!(after("prowl.nope.").is_empty() && after("x.prowl.").is_empty());
        assert_eq!(after("prowl.option.set(\"").len(), OPTIONS.len());
        assert_eq!(after("prowl.option.set(\"regex.fl"), ["regex.flavor"]);
        assert_eq!(after("prowl.option.set(\"regex.flavor\", \""), ["vim", "rust"]);
        assert_eq!(after("prowl.option.set(\"debug.adapter\", \""), ["lldb", "gdb"], "that option's only");
        assert_eq!(after("prowl.option.set(\"debug.adapter\", "), ["\"lldb\"", "\"gdb\""]);
        assert_eq!(after("prowl.option.set(\"text.wrap\", "), ["true", "false"]);
        assert_eq!(after("prowl.option.set(\"text.wrap\", f"), ["false"]);
        assert!(after("prowl.option.set(\"text.wrap\", true").is_empty(), "typed out: Enter is a new line");
        assert!(after("prowl.option.set(\"build.env\", \"").is_empty() && after("prowl.option.set(\"nope\", \"").is_empty());
        assert_eq!(after("prowl.event.on(\""), EVENTS.map(|v| v.0));
        assert_eq!(after("prowl.theme.set(\"mi"), ["miasma"]);
        assert_eq!(after("prowl.keymap.set(\"min")[0], "mine", "a plugin's layer");
        assert_eq!(after("prowl.keymap.set(\"text\", \"x\", \"mine.")[0], "mine.open", "and its command");
        assert!(after("prowl.keymap.del(\"build\", \"C-").contains(&"C-c".to_string()));
        assert!(after("prowl.language.set(\"").contains(&"cpp".to_string()) && after("prowl.cc.set(\"").contains(&"hpp".to_string()));

        after("prowl.keymap.set(\"text.nor");
        e.key("tab", None);
        let line = e.buf().rope.line(e.buf().rope.char_to_line(e.view().sel.head)).to_string();
        assert_eq!(line.trim_end(), "prowl.keymap.set(\"text.normal");
        // A function comes with its arguments, each with its values.
        assert_eq!(call("new", "name: string, text: string?"), "new(\"${1:name}\")");
        let line = |e: &Editor| e.buf().rope.line(e.buf().rope.len_lines() - 2).to_string();
        let press = |e: &mut Editor, key: &str| {
            e.key(key, None);
            e.sync_lsp();
        };
        let mut e2 = Editor::new(vec![Buffer::new("\n", Some("/nowhere/init.lua".into()))], Box::new(NoClip));
        e2.api = e.api.clone();
        let e = &mut e2;
        typed(e, "iprowl.option.set");
        press(e, "tab");
        assert_eq!((line(e).trim_end(), shown(e).len()), ("prowl.option.set(\"name\", value)", OPTIONS.len()));
        typed(e, "deb");
        press(e, "tab");
        press(e, "tab");
        assert_eq!((line(e).trim_end(), shown(e)), ("prowl.option.set(\"debug.adapter\", value)", vec!["\"lldb\"".to_string(), "\"gdb\"".into()]));
        press(e, "down");
        press(e, "tab");
        press(e, "tab");
        typed(e, " prowl.language.set(\"zig\", { ");
        assert!(shown(e).is_empty(), "Enter is a new line here");
        typed(e, "gr");
        press(e, "tab");
        assert!(line(e).starts_with("prowl.option.set(\"debug.adapter\", \"gdb\") prowl.language.set(\"zig\", { grammar = \"\""), "{}", line(e));

        // Not in other files.
        let mut e = Editor::new(vec![Buffer::new("", Some("/nowhere/a.txt".into()))], Box::new(NoClip));
        typed(&mut e, "iprowl.option.set(\"");
        assert!(shown(&e).is_empty());
    }
}
