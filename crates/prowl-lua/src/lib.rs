//! Lua 5.4 through mlua: theme files and the user's init.lua (key configuration and the theme).

use std::path::Path;

use mlua::{LuaOptions, StdLib, Table, Value};
use prowl_core::{language::Spec, theme::{Token, Tokens}};
use serde_json::Value as Json;

mod plugins;
pub use mlua::Lua;
pub use plugins::Plugins;

/// Evaluates a theme file (a Lua chunk returning a table) and flattens nested tables into
/// dotted token names: `statusline = { bg = "surface" }` becomes `statusline.bg`.
pub fn load_theme(src: &str, name: &str, into: &mut Tokens) -> Result<(), String> {
    // Theme files are data: no io, os or package access.
    let lua = Lua::new_with(StdLib::STRING | StdLib::TABLE | StdLib::MATH, LuaOptions::default()).map_err(|e| e.to_string())?;
    let table: Table = lua.load(src).set_name(name).eval().map_err(|e| e.to_string())?;
    flatten(&table, "", into)
}

/// What init.lua asked for. The app validates it against the registry and keymap layers.
#[derive(Debug, Default, PartialEq)]
pub struct Config {
    /// (layer, keys, command); no command unbinds the keys.
    pub binds: Vec<(String, String, Option<String>)>,
    pub theme: Option<String>,
    /// (name, value as a string: booleans become "true"/"false").
    pub options: Vec<(String, String)>,
    /// `prowl.cc.set`: (extension, command template with `{file}` and `{out}`).
    pub compile: Vec<(String, String)>,
    /// `prowl.language.set`, in order; only the fields given are there.
    pub languages: Vec<Spec>,
}

/// The API init.lua sees. It only records calls; Rust applies them after the file ran.
/// The types after a function (here and in api.lua) are its arguments', for completion (`functions`).
const PRELUDE: &str = r#"
prowl = { keymap = { _binds = {} }, theme = {}, option = { _set = {} }, cc = { _set = {} }, language = { _set = {} } }
function prowl.cc.set(ext, cmd, flags) -- string, string, string?
  assert(type(ext) == "string" and type(cmd) == "string", "cc.set(ext, command [, flags])")
  assert(flags == nil or type(flags) == "string", "cc.set: flags must be a string")
  table.insert(prowl.cc._set, { ext, cmd, flags })
end
function prowl.keymap.set(layer, keys, command) -- string, string, string
  assert(type(layer) == "string" and type(keys) == "string", "keymap.set(layer, keys, command)")
  assert(command == nil or type(command) == "string", "keymap.set: command must be a string or nil")
  table.insert(prowl.keymap._binds, { layer, keys, command })
end
function prowl.keymap.del(layer, keys) prowl.keymap.set(layer, keys, nil) end -- string, string
function prowl.option.set(name, value) -- string, any
  assert(type(name) == "string" and value ~= nil, "option.set(name, value)")
  table.insert(prowl.option._set, { name, tostring(value) })
end
function prowl.theme.set(name) assert(type(name) == "string", "theme.set(name)"); prowl.theme._name = name end -- string
local fields, names = {}, {} -- FIELDS in language.rs
for i, f in ipairs(_fields) do fields[f[1]], names[i] = f[2], f[1] end
names, _fields = table.concat(names, ", "), nil
function prowl.language.set(name, language) -- string, table
  if type(name) ~= "string" or type(language) ~= "table" then error("usage: prowl.language.set(name, { " .. names .. " })", 2) end
  local function wrong(what) error("language.set: " .. name .. ": " .. what, 3) end
  if not name:match("^[%w_]+$") then wrong("a name has only letters, digits and _") end
  for field, value in pairs(language) do
    local want = fields[field]
    if not want then wrong("no field " .. tostring(field) .. " (" .. names .. ")") end
    if field == "server" and value == false then
      -- no server
    elseif want == "list" then
      if type(value) ~= "table" then wrong(field .. ' is a list: { "' .. tostring(value) .. '" }') end
      for k, v in pairs(value) do
        if math.type(k) ~= "integer" or type(v) ~= "string" then wrong(field .. " is a list of strings") end
      end
    elseif type(value) ~= want then
      wrong(field .. " is a " .. want)
    end
  end
  local grammar, commit = language.grammar, language.commit
  if grammar and not grammar:match("^[%w_.-]+/[%w_./-]+$") then wrong('grammar is a GitHub repository: "owner/repo"') end
  if grammar and not commit then wrong("grammar needs its commit") end
  if commit and not (#commit == 40 and commit:match("^%x+$")) then wrong("commit is the full hash, 40 characters") end
  table.insert(prowl.language._set, { name, language })
end
"#;

/// Runs init.lua (the user's own file, so the full standard library is available).
pub fn load_config(src: &str, name: &str) -> Result<Config, String> {
    load_init(src, name, None).map(|(config, _)| config)
}

/// The same, with the state it ran in, for `Plugins::set_init`: its commands, events and timers
/// live there. `state` is the directory `prowl.store` keeps its files in.
pub fn load_init(src: &str, name: &str, state: Option<&Path>) -> Result<(Config, Lua), String> {
    let lua = plugins::new_state(state).map_err(|e| e.to_string())?;
    lua.load(src).set_name(name).exec().map_err(|e| e.to_string())?;
    Ok((recorded(&lua)?, lua))
}

/// Every function of the `prowl` table, sorted, with its arguments: `option.set`, `name: string, value: any`.
pub fn functions() -> Vec<(String, String)> {
    // `function prowl.option.set(name, value) -- string, any`
    let written = |name: &str| {
        let line = PRELUDE.lines().chain(plugins::API.lines()).find_map(|l| l.strip_prefix("function prowl.")?.strip_prefix(name)?.strip_prefix('('))?;
        let (args, types) = (line.split_once(')')?.0, line.rsplit_once("-- ")?.1);
        Some(args.split(", ").zip(types.split(", ")).map(|(a, t)| format!("{a}: {t}")).collect::<Vec<_>>().join(", "))
    };
    let mut all = Vec::new();
    let Ok(lua) = plugins::new_state(None) else { return all };
    let Ok(prowl) = lua.globals().get::<Table>("prowl") else { return all };
    let listed = prowl.get::<Table>("_args").ok();
    // As plain values: `pairs` ends at the first one that is not of the type asked for.
    for (domain, actions) in prowl.pairs::<String, Value>().flatten() {
        let Value::Table(actions) = actions else { continue };
        for (action, f) in actions.pairs::<String, Value>().flatten() {
            if f.is_function() && !action.starts_with('_') {
                let name = format!("{domain}.{action}");
                let args = written(&name).or_else(|| listed.as_ref()?.get(name.as_str()).ok()).unwrap_or_default();
                all.push((name, args));
            }
        }
    }
    all.sort();
    all
}

/// What the script that ran in `lua` asked for.
fn recorded(lua: &Lua) -> Result<Config, String> {
    let err = |e: mlua::Error| e.to_string();
    let prowl: Table = lua.globals().get("prowl").map_err(err)?;
    let keymap: Table = prowl.get("keymap").map_err(err)?;
    let theme: Table = prowl.get("theme").map_err(err)?;
    let mut config = Config { theme: theme.get("_name").map_err(err)?, ..Default::default() };
    for b in keymap.get::<Table>("_binds").map_err(err)?.sequence_values::<Table>() {
        let b = b.map_err(err)?;
        config.binds.push((b.get(1).map_err(err)?, b.get(2).map_err(err)?, b.get(3).map_err(err)?));
    }
    let option: Table = prowl.get("option").map_err(err)?;
    for o in option.get::<Table>("_set").map_err(err)?.sequence_values::<Table>() {
        let o = o.map_err(err)?;
        config.options.push((o.get(1).map_err(err)?, o.get(2).map_err(err)?));
    }
    let cc: Table = prowl.get("cc").map_err(err)?;
    for c in cc.get::<Table>("_set").map_err(err)?.sequence_values::<Table>() {
        let c = c.map_err(err)?;
        let (cmd, flags): (String, Option<String>) = (c.get(2).map_err(err)?, c.get(3).map_err(err)?);
        config.compile.push((c.get::<String>(1).map_err(err)?.trim_start_matches('.').to_string(), prowl_core::compile::template(&cmd, flags.as_deref())));
    }
    let language: Table = prowl.get("language").map_err(err)?;
    for l in language.get::<Table>("_set").map_err(err)?.sequence_values::<Table>() {
        let l = l.map_err(err)?;
        let (name, t): (String, Table) = (l.get(1).map_err(err)?, l.get(2).map_err(err)?);
        let text = |k: &str| t.get::<Option<String>>(k).map_err(err);
        let list = |k: &str| t.get::<Option<Vec<String>>>(k).map_err(err);
        let options = match t.get("options").map_err(err)? {
            Value::Nil => None,
            v => Some(json(&v, 0).map_err(|e| format!("language.set: {name}: options: {e}"))?),
        };
        let server = match t.get("server").map_err(err)? {
            Value::Boolean(_) => Some(String::new()), // false: none
            _ => text("server")?,
        };
        let ext = list("ext")?.map(|l| l.iter().map(|e| e.trim_start_matches('.').to_string()).collect());
        config.languages.push(Spec { ext, files: list("files")?, grammar: text("grammar")?, commit: text("commit")?, server, comment: text("comment")?, id: text("id")?, root: list("root")?, options, name });
    }
    Ok(config)
}

/// A Lua value as JSON: a table with a first item is a list, any other an object.
fn json(v: &Value, depth: usize) -> Result<Json, String> {
    if depth > 32 {
        return Err("too deep".into()); // or a table that holds itself
    }
    let text = |s: &mlua::String| s.to_str().map(|s| s.to_string()).map_err(|e| e.to_string());
    Ok(match v {
        Value::Boolean(b) => (*b).into(),
        Value::Integer(n) => (*n).into(),
        Value::Number(n) => (*n).into(),
        Value::String(s) => text(s)?.into(),
        Value::Table(t) if t.raw_len() > 0 => {
            let items: Vec<Json> = t.sequence_values::<Value>().map(|v| json(&v.map_err(|e| e.to_string())?, depth + 1)).collect::<Result<_, _>>()?;
            if t.pairs::<Value, Value>().count() != items.len() {
                return Err("a table is either a list or has names, not both".into());
            }
            items.into()
        }
        Value::Table(t) => {
            let mut object = serde_json::Map::new();
            for pair in t.pairs::<Value, Value>() {
                let (k, v) = pair.map_err(|e| e.to_string())?;
                let Value::String(k) = k else { return Err("names are strings".into()) };
                object.insert(text(&k)?, json(&v, depth + 1)?);
            }
            object.into()
        }
        other => return Err(format!("cannot send a {}", other.type_name())),
    })
}

fn flatten(t: &Table, prefix: &str, into: &mut Tokens) -> Result<(), String> {
    for pair in t.pairs::<String, Value>() {
        let (k, v) = pair.map_err(|e| e.to_string())?;
        let key = if prefix.is_empty() { k } else { format!("{prefix}.{k}") };
        match v {
            Value::String(s) => {
                into.insert(key, Token::Str(s.to_str().map_err(|e| e.to_string())?.to_string()));
            }
            Value::Integer(n) => {
                into.insert(key, Token::Num(n as f64));
            }
            Value::Number(n) => {
                into.insert(key, Token::Num(n));
            }
            Value::Boolean(b) => {
                into.insert(key, Token::Num(if b { 1.0 } else { 0.0 }));
            }
            Value::Table(t) => flatten(&t, &key, into)?,
            other => return Err(format!("{key}: unsupported value {}", other.type_name())),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use prowl_core::theme::Theme;

    #[test]
    fn shipped_theme_loads_and_overrides_layer() {
        let mut t = Tokens::new();
        load_theme(include_str!("../../../themes/dark.lua"), "dark.lua", &mut t).unwrap();
        let dark = Theme::from_tokens(&t).unwrap();
        load_theme(r##"return { accent = "#010203", font = { size = 20.5 } }"##, "user", &mut t).unwrap();
        let user = Theme::from_tokens(&t).unwrap();
        assert_eq!(user.cursor, 0x010203, "cursor role follows the overridden accent");
        assert_eq!(user.font_size, 20.5);
        assert_eq!(user.bg, dark.bg);
        assert!(dark.syntax_color("keyword").is_some());
        assert_eq!(dark.syntax_color("function.method.call"), dark.syntax_color("function"), "falls back by dots");
        assert_eq!(dark.syntax_color("no.such.role"), None);
    }

    #[test]
    fn lists_the_functions_there_are() {
        let all = functions();
        for f in ["buffer.new", "command.run", "event.on", "keymap.del", "option.set", "store.get", "timer.every"] {
            assert!(all.iter().any(|a| a.0 == f), "{f} in {all:?}");
        }
        assert!(all.len() >= 22 && !all.iter().any(|f| f.0.contains('_')), "{all:?}");
        let none: Vec<&str> = all.iter().filter(|f| f.1.is_empty()).map(|f| f.0.as_str()).collect();
        assert_eq!(none, ["buffer.path", "buffer.text", "editor.focused", "editor.idle"], "the others say what they take");
        let args = |name: &str| all.iter().find(|f| f.0 == name).unwrap().1.as_str();
        assert_eq!(args("cc.set"), "ext: string, cmd: string, flags: string?");
        assert_eq!(args("keymap.del"), "layer: string, keys: string");
        assert_eq!(args("palette.open"), "name: string, items: table, fn: function");
    }

    #[test]
    fn other_shipped_themes_layer_on_dark() {
        for src in [include_str!("../../../themes/light.lua"), include_str!("../../../themes/dark-legacy.lua")] {
            let mut t = Tokens::new();
            load_theme(include_str!("../../../themes/dark.lua"), "dark.lua", &mut t).unwrap();
            let dark = Theme::from_tokens(&t).unwrap();
            load_theme(src, "other", &mut t).unwrap();
            let other = Theme::from_tokens(&t).unwrap();
            assert_ne!(other.bg, dark.bg);
            assert_eq!(other.font_size, dark.font_size);
        }
    }

    #[test]
    fn config_records_compile_commands() {
        let c = load_config(r#"prowl.cc.set("cpp", "clang++", "-Wall -O0 -g"); prowl.cc.set(".py", "python3")"#, "init.lua").unwrap();
        assert_eq!(c.compile, [("cpp".to_string(), "clang++ -Wall -O0 -g {file} -o {out}".to_string()), ("py".to_string(), "python3 {file}".to_string())]);
        assert!(load_config(r#"prowl.cc.set("c")"#, "init.lua").is_err());
    }

    #[test]
    fn config_records_languages() {
        let c = load_config(r#"prowl.language.set("python", { ext = { ".py" }, server = "pyright-langserver --stdio", options = { a = { 1, "b" }, c = { d = false }, e = {} } })
            prowl.language.set("lua", { server = false })"#, "init.lua").unwrap();
        assert_eq!(c.languages, [
            Spec { name: "python".into(), ext: Some(vec!["py".into()]), server: Some("pyright-langserver --stdio".into()), options: Some(serde_json::json!({ "a": [1, "b"], "c": { "d": false }, "e": {} })), ..Default::default() },
            Spec { name: "lua".into(), server: Some(String::new()), ..Default::default() },
        ]);
        for (bad, says) in [
            (r#""x""#, "usage"),
            (r#""../x", {}"#, "only letters"),
            (r#""x", { exts = { "x" } }"#, "no field exts"),
            (r#""x", { ext = "x" }"#, "ext is a list"),
            (r#""x", { ext = { 1 } }"#, "list of strings"),
            (r#""x", { server = true }"#, "server is a string"),
            (r#""x", { grammar = "a/b" }"#, "needs its commit"),
            (r#""x", { grammar = "https://github.com/a/b", commit = "1" }"#, "owner/repo"),
            (r#""x", { commit = "v1.0" }"#, "full hash"),
            (r#""x", { options = { f = print } }"#, "cannot send a function"),
            (r#""x", { options = { 1, a = 2 } }"#, "either a list"),
            (r#""x", (function() local t = {}; t.t = t; return { options = t } end)()"#, "too deep"),
        ] {
            let e = load_config(&format!("prowl.language.set({bad})"), "init.lua").unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    #[test]
    fn exported_config_and_theme_load_back_the_same() {
        use prowl_core::{editor::{Clipboard, Editor}, export, keymap::Keymaps, vimregex::Opts};
        struct NoClip;
        impl Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let mut e = Editor::new(Vec::new(), Box::new(NoClip));
        e.theme_name = "light".into();
        e.keymaps.set("text.normal", "x", None).unwrap();
        e.keymaps.set("text.normal", "space \"", Some("buffer.save")).unwrap();
        e.keymaps.set("text.insert", "\\", Some("buffer.save")).unwrap();
        e.search.opts.set("regex.flavor", "rust").unwrap();
        e.search.opts.set("startup.dashboard", "false").unwrap();
        e.search.opts.set("build.env", "CXX='ccache clang++'").unwrap();
        e.search.opts.set("debug.adapter", "gdb").unwrap();
        e.search.opts.set("files.show", "size").unwrap();
        e.compile.commands.insert("c".into(), "cc {file} -o {out}".into());
        e.compile.overrides.insert("c".into(), "cc -DX='\"a\"' {file} -o {out}".into());
        e.compile.overrides.insert("h".into(), "make".into());
        let languages = load_config(r#"prowl.language.set("zig", { ext = { "zig" }, files = { ".zigrc" }, root = { "build.zig" }, id = "zig", options = { ["a-b"] = { 1, 2.5, "c\"" }, f = false, e = {} } })
            prowl.language.set("cpp", { server = false })"#, "x").unwrap().languages;
        assert!(e.set_languages(languages.clone()).is_empty());
        let c = load_config(&e.export_config(), "export").unwrap();
        assert_eq!(c.languages, languages);
        assert_eq!(c.theme.as_deref(), Some("light"));
        assert_eq!(c.compile, [("c".to_string(), e.compile.overrides["c"].clone())]);
        let mut opts = Opts::default();
        for (n, v) in &c.options {
            opts.set(n, v).unwrap();
        }
        assert_eq!(opts, e.search.opts);
        let mut k = Keymaps::default();
        for (layer, keys, cmd) in &c.binds {
            k.set(layer, keys, cmd.as_deref()).unwrap();
        }
        assert_eq!(export::keymap(&k), export::keymap(&e.keymaps));
        assert!(c.binds.contains(&("text.normal".into(), "x".into(), None)), "an unbound default stays unbound");

        // A saved theme over the dark one, as the app layers it, is the theme it came from.
        let mut t = Tokens::new();
        load_theme(include_str!("../../../themes/dark.lua"), "dark.lua", &mut t).unwrap();
        let mut again = t.clone();
        load_theme(include_str!("../../../themes/light.lua"), "light.lua", &mut t).unwrap();
        load_theme(&export::theme(&t), "export", &mut again).unwrap();
        let (a, mut b) = (Theme::from_tokens(&t).unwrap(), Theme::from_tokens(&again).unwrap());
        b.tokens = a.tokens.clone(); // it names the fallbacks too
        assert!(a == b);

        // Saving: a failed save is not taken for one, a missing themes/ is made, no silent overwrite.
        let dir = std::env::temp_dir().join(format!("prowl-export-{}", std::process::id()));
        e.languages.dir = Some(dir.join("config"));
        e.theme_tokens = t;
        let run = |e: &mut Editor, line: String| {
            e.key(":", Some(":"));
            for c in line.chars() {
                e.key(&c.to_string(), Some(&c.to_string()));
            }
            e.key("enter", None);
        };
        run(&mut e, "config.export_theme".into());
        assert!(e.buf().path.is_none() && !dir.exists(), "only a buffer");
        run(&mut e, format!("w {}/no/x.lua", dir.display()));
        assert!(e.buf().path.is_none() && e.message.contains("failed"), "{}", e.message);
        let file = dir.join("config/themes/mine.lua");
        run(&mut e, format!("w {}", file.display()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), e.buf().rope.to_string(), "{}", e.message);
        run(&mut e, "config.export".into());
        run(&mut e, format!("w {}", file.display()));
        assert!(e.message.contains("exists"), "{}", e.message);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn config_records_binds_and_theme() {
        let c = load_config(r#"prowl.keymap.set("text.normal", "space f f", "buffer.open")
            prowl.keymap.del("text.normal", "x")
            prowl.theme.set("light")
            prowl.option.set("regex.smartcase", false)"#, "init.lua").unwrap();
        assert_eq!(c.options, vec![("regex.smartcase".into(), "false".into())]);
        assert_eq!(c.binds, vec![
            ("text.normal".into(), "space f f".into(), Some("buffer.open".into())),
            ("text.normal".into(), "x".into(), None),
        ]);
        assert_eq!(c.theme.as_deref(), Some("light"));
        assert!(load_config("prowl.keymap.set(1)", "init.lua").unwrap_err().contains("init.lua"));
    }

    #[test]
    fn errors_are_reported_and_sandboxed() {
        let mut t = Tokens::new();
        assert!(load_theme("return {", "bad", &mut t).is_err());
        assert!(load_theme("return { x = print }", "bad", &mut t).unwrap_err().contains("x"));
        assert!(load_theme("os.execute('true') return {}", "bad", &mut t).is_err());
    }
}
