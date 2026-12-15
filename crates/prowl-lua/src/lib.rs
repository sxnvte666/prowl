//! Lua 5.4 through mlua. In M1 only theme files; commands, keys and hooks come in M2.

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
    }

    #[test]
    fn errors_are_reported_and_sandboxed() {
        let mut t = Tokens::new();
        assert!(load_theme("return {", "bad", &mut t).is_err());
        assert!(load_theme("return { x = true }", "bad", &mut t).unwrap_err().contains("x"));
        assert!(load_theme("os.execute('true') return {}", "bad", &mut t).is_err());
    }
}
