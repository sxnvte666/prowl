//! Theme tokens (spec 3.5), resolved into the values renderers read. Colors only come from theme files.

use std::collections::HashMap;

/// sRGB color as 0xRRGGBB.
pub type Rgb = u32;

/// A raw value from a theme file: a color, a reference to another token, a font name or a number.
#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Str(String),
    Num(f64),
}

pub type Tokens = HashMap<String, Token>;

/// Roles that may be omitted from a theme, and the token they fall back to.
const FALLBACKS: &[(&str, &str)] = &[
    ("cursor", "accent"),
    ("cursorline", "surface"),
    ("selection", "surface_alt"),
    ("split.border", "line"),
    ("statusline.bg", "surface"),
    ("statusline.text", "text_muted"),
    ("statusline.accent", "accent"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub bg: Rgb,
    pub text: Rgb,
    pub cursor: Rgb,
    pub cursorline: Rgb,
    pub selection: Rgb,
    pub split_border: Rgb,
    pub statusline_bg: Rgb,
    pub statusline_text: Rgb,
    pub statusline_accent: Rgb,
    pub font_family: String,
    /// Logical pixels.
    pub font_size: f32,
    pub line_height: f32,
    pub ui_font_size: f32,
    pub padding: f32,
    pub statusline_height: f32,
    pub border_width: f32,
    pub cursor_width: f32,
    pub cursor_anim_ms: f32,
    pub scroll_anim_ms: f32,
}

fn parse_hex(s: &str) -> Option<Rgb> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    u32::from_str_radix(h, 16).ok()
}

fn color(t: &Tokens, name: &str) -> Result<Rgb, String> {
    let mut cur = name;
    for _ in 0..16 {
        match t.get(cur) {
            Some(Token::Str(s)) if s.starts_with('#') => return parse_hex(s).ok_or(format!("{cur}: bad color {s:?}")),
            Some(Token::Str(s)) => cur = s,
            Some(Token::Num(_)) => return Err(format!("{cur}: expected a color")),
            None => match FALLBACKS.iter().find(|(role, _)| *role == cur) {
                Some((_, base)) => cur = base,
                None => return Err(format!("missing token {cur:?}")),
            },
        }
    }
    Err(format!("{name}: reference loop"))
}

fn num(t: &Tokens, name: &str) -> Result<f32, String> {
    match t.get(name) {
        Some(Token::Num(n)) => Ok(*n as f32),
        _ => Err(format!("{name}: expected a number")),
    }
}

impl Theme {
    pub fn from_tokens(t: &Tokens) -> Result<Self, String> {
        Ok(Self {
            bg: color(t, "bg")?,
            text: color(t, "text")?,
            cursor: color(t, "cursor")?,
            cursorline: color(t, "cursorline")?,
            selection: color(t, "selection")?,
            split_border: color(t, "split.border")?,
            statusline_bg: color(t, "statusline.bg")?,
            statusline_text: color(t, "statusline.text")?,
            statusline_accent: color(t, "statusline.accent")?,
            font_family: match t.get("font.family") {
                Some(Token::Str(s)) => s.clone(),
                _ => return Err("font.family: expected a string".into()),
            },
            font_size: num(t, "font.size")?,
            line_height: num(t, "font.line_height")?,
            ui_font_size: num(t, "ui.font_size")?,
            padding: num(t, "ui.padding")?,
            statusline_height: num(t, "ui.statusline_height")?,
            border_width: num(t, "ui.border_width")?,
            cursor_width: num(t, "ui.cursor_width")?,
            cursor_anim_ms: num(t, "anim.cursor_ms")?,
            scroll_anim_ms: num(t, "anim.scroll_ms")?,
        })
    }
}

pub fn rgb_bytes(c: Rgb) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Linear RGBA for a shader writing to an sRGB surface.
pub fn linear(c: Rgb) -> [f32; 4] {
    let f = |b: u8| {
        let s = b as f32 / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    let [r, g, b] = rgb_bytes(c);
    [f(r), f(g), f(b), 1.0]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Token {
        Token::Str(v.into())
    }

    #[test]
    fn references_and_fallbacks_resolve() {
        let t: Tokens = [("accent", s("#102030")), ("cursorline", s("accent")), ("bg", s("#000000"))]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        assert_eq!(color(&t, "cursor"), Ok(0x102030)); // missing role -> fallback -> accent
        assert_eq!(color(&t, "cursorline"), Ok(0x102030)); // explicit reference
        assert!(color(&t, "split.border").unwrap_err().contains("line"));
    }

    #[test]
    fn rejects_bad_values_and_loops() {
        let t: Tokens = [("a", s("b")), ("b", s("a")), ("c", s("#12345")), ("n", Token::Num(1.0))]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        assert!(color(&t, "a").unwrap_err().contains("loop"));
        assert!(color(&t, "c").is_err());
        assert!(color(&t, "n").is_err());
    }
}
