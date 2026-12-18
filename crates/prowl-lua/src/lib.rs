//! Lua 5.4 through mlua: theme files and the user's init.lua (key configuration and the theme).

use mlua::{Lua, LuaOptions, StdLib, Table, Value};
use prowl_core::theme::{Token, Tokens};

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
}

/// The API init.lua sees. It only records calls; Rust applies them after the file ran.
const PRELUDE: &str = r#"
prowl = { keymap = { _binds = {} }, theme = {}, option = { _set = {} }, cc = { _set = {} } }
function prowl.cc.set(ext, cmd, flags)
  assert(type(ext) == "string" and type(cmd) == "string", "cc.set(ext, command [, flags])")
  assert(flags == nil or type(flags) == "string", "cc.set: flags must be a string")
  table.insert(prowl.cc._set, { ext, cmd, flags })
end
function prowl.keymap.set(layer, keys, command)
  assert(type(layer) == "string" and type(keys) == "string", "keymap.set(layer, keys, command)")
  assert(command == nil or type(command) == "string", "keymap.set: command must be a string or nil")
  table.insert(prowl.keymap._binds, { layer, keys, command })
end
function prowl.keymap.del(layer, keys) prowl.keymap.set(layer, keys, nil) end
function prowl.option.set(name, value)
  assert(type(name) == "string" and value ~= nil, "option.set(name, value)")
  table.insert(prowl.option._set, { name, tostring(value) })
end
function prowl.theme.set(name) assert(type(name) == "string", "theme.set(name)"); prowl.theme._name = name end
"#;

/// Runs init.lua (the user's own file, so the full standard library is available).
pub fn load_config(src: &str, name: &str) -> Result<Config, String> {
    let lua = Lua::new();
    let err = |e: mlua::Error| e.to_string();
    lua.load(PRELUDE).exec().map_err(err)?;
    lua.load(src).set_name(name).exec().map_err(err)?;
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
    Ok(config)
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
    fn light_theme_layers_on_dark() {
        let mut t = Tokens::new();
        load_theme(include_str!("../../../themes/dark.lua"), "dark.lua", &mut t).unwrap();
        let dark = Theme::from_tokens(&t).unwrap();
        load_theme(include_str!("../../../themes/light.lua"), "light.lua", &mut t).unwrap();
        let light = Theme::from_tokens(&t).unwrap();
        assert_ne!(light.bg, dark.bg);
        assert_eq!(light.font_size, dark.font_size);
    }

    #[test]
    fn config_records_compile_commands() {
        let c = load_config(r#"prowl.cc.set("cpp", "clang++", "-Wall -O0 -g"); prowl.cc.set(".py", "python3")"#, "init.lua").unwrap();
        assert_eq!(c.compile, [("cpp".to_string(), "clang++ -Wall -O0 -g {file} -o {out}".to_string()), ("py".to_string(), "python3 {file}".to_string())]);
        assert!(load_config(r#"prowl.cc.set("c")"#, "init.lua").is_err());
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
