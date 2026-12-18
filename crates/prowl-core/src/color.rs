//! The color picker (`color.pick`): a palette whose rows are hue, saturation, value and alpha;
//! Enter writes the color as `#rrggbb` or `rgba(r, g, b, a)` at the cursor, or over the color
//! literal the cursor was on.

use regex::Regex;
use std::sync::LazyLock;

/// The rows, in order.
pub const CHANNELS: [&str; 4] = ["Hue", "Saturation", "Value", "Alpha"];

#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    /// Hue in degrees (0..360), saturation, value and alpha (0..1).
    pub hsva: [f32; 4],
    /// Written as `rgba(…)` instead of `#rrggbb`.
    pub rgba: bool,
    /// Chars of the literal it was opened on, replaced on Enter.
    pub replace: Option<std::ops::Range<usize>>,
}

/// `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(…)` or `rgba(…)` (alpha 0..1).
static LITERAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3})\b|rgba?\(\s*\d+\s*,\s*\d+\s*,\s*\d+\s*(?:,\s*[\d.]+\s*)?\)").unwrap());

impl Pick {
    pub fn from_rgba(c: [f32; 4]) -> Self {
        let [r, g, b, a] = c;
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let d = max - min;
        let h = if d == 0.0 {
            0.0
        } else if max == r {
            60.0 * ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / d + 2.0)
        } else {
            60.0 * ((r - g) / d + 4.0)
        };
        Self { hsva: [h, if max == 0.0 { 0.0 } else { d / max }, max, a], rgba: false, replace: None }
    }

    /// Red, green, blue and alpha, 0..1.
    pub fn rgba(&self) -> [f32; 4] {
        let [h, s, v, a] = self.hsva;
        let c = v * s;
        let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
        let (r, g, b) = match (h / 60.0) as u32 % 6 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = v - c;
        [r + m, g + m, b + m, a]
    }

    /// The color as it will be written.
    pub fn text(&self) -> String {
        let [r, g, b, a] = self.rgba().map(|c| (c * 255.0).round() as u8);
        if self.rgba {
            format!("rgba({r}, {g}, {b}, {})", (self.hsva[3] * 100.0).round() / 100.0)
        } else {
            format!("#{r:02x}{g:02x}{b:02x}{}", if a < 255 { format!("{a:02x}") } else { String::new() })
        }
    }

    /// Channel `i` as the row shows it.
    pub fn value(&self, i: usize) -> String {
        match i {
            0 => format!("{:.0}°", self.hsva[0]),
            _ => format!("{:.0}%", self.hsva[i] * 100.0),
        }
    }

    /// Channel `i` from 0 to 1.
    pub fn fraction(&self, i: usize) -> f32 {
        if i == 0 { self.hsva[0] / 360.0 } else { self.hsva[i] }
    }

    pub fn set_fraction(&mut self, i: usize, f: f32) {
        let f = f.clamp(0.0, 1.0);
        self.hsva[i] = if i == 0 { (f * 360.0).min(359.0) } else { f };
    }

    /// Channel `i` by `steps` hundredths of its range.
    /// Hue goes round the circle; the others stop at their ends.
    pub fn nudge(&mut self, i: usize, steps: f32) {
        if i == 0 {
            self.hsva[0] = (self.hsva[0] + steps * 3.6).rem_euclid(360.0);
        } else {
            self.set_fraction(i, self.fraction(i) + steps / 100.0);
        }
    }

    /// The row's gradient at `f`: channel `i` there, the others as they are; the hue row at full
    /// saturation, value and alpha, so it shows every hue whatever the color.
    pub fn with(&self, i: usize, f: f32) -> [f32; 4] {
        let mut p = self.clone();
        if i == 0 {
            p.hsva = [0.0, 1.0, 1.0, 1.0];
        }
        p.set_fraction(i, f);
        p.rgba()
    }
}

/// A color literal (see `LITERAL`) as red, green, blue, alpha from 0 to 1.
pub fn parse(s: &str) -> Option<[f32; 4]> {
    if let Some(hex) = s.strip_prefix('#') {
        let hex: String = if hex.len() == 3 { hex.chars().flat_map(|c| [c, c]).collect() } else { hex.to_string() };
        let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok().map(|b| b as f32 / 255.0);
        return Some([byte(0)?, byte(2)?, byte(4)?, if hex.len() == 8 { byte(6)? } else { 1.0 }]);
    }
    let inner = s.strip_prefix("rgba(").or_else(|| s.strip_prefix("rgb("))?.strip_suffix(')')?;
    let n: Vec<f32> = inner.split(',').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    match n[..] {
        [r, g, b] => Some([r / 255.0, g / 255.0, b / 255.0, 1.0]),
        [r, g, b, a] => Some([r / 255.0, g / 255.0, b / 255.0, a]),
        _ => None,
    }
}

/// Every color literal in `text`: its byte range and color (code buffers paint them in it).
pub fn literals(text: &str) -> impl Iterator<Item = (std::ops::Range<usize>, [f32; 4])> + '_ {
    LITERAL.find_iter(text).filter_map(|m| Some((m.range(), parse(m.as_str())?)))
}

/// The color literal in `line` under byte `col`, as its byte range and color, and whether it is `rgb(…)`.
pub fn literal_at(line: &str, col: usize) -> Option<(std::ops::Range<usize>, [f32; 4], bool)> {
    let (r, c) = literals(line).find(|(r, _)| r.start <= col && col < r.end)?;
    Some((r.clone(), c, line[r].starts_with("rgb")))
}

use crate::{editor::Editor, palette::Palette};

impl Editor {
    /// Opens the picker on the color literal under the cursor, else on a warm orange.
    fn color_pick(&mut self) {
        if self.buf().special() {
            return self.message = "not a text buffer".into();
        }
        let rope = &self.buf().rope;
        let head = self.view().sel.head;
        let l = rope.char_to_line(head);
        let (start, line) = (rope.line_to_char(l), rope.line(l).to_string());
        let col = line.char_indices().nth(head - start).map_or(line.len(), |(i, _)| i);
        let chars = |b: usize| start + line[..b].chars().count();
        let pick = match literal_at(&line, col) {
            Some((r, c, rgba)) => Pick { rgba, replace: Some(chars(r.start)..chars(r.end)), ..Pick::from_rgba(c) },
            None => Pick { hsva: [30.0, 0.6, 0.95, 1.0], rgba: false, replace: None },
        };
        self.palette = Some(Palette::color(pick));
    }

    /// Writes the picked color over the literal it was opened on, else at the cursor.
    pub(crate) fn color_insert(&mut self, p: &Pick) {
        let at = self.view().sel.head;
        let r = p.replace.clone().unwrap_or(at..at);
        self.edit_at(r.clone(), &p.text(), r.start, None);
    }

    fn color_nudge(&mut self, steps: f32) {
        if let Some(p) = &mut self.palette
            && let Some(c) = &mut p.pick
        {
            c.nudge(p.selected, steps);
            p.color_rows();
        }
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("color.pick", Editor::color_pick),
        ("color.decrease", |e| e.color_nudge(-1.0)),
        ("color.increase", |e| e.color_nudge(1.0)),
        ("color.decrease_more", |e| e.color_nudge(-10.0)),
        ("color.increase_more", |e| e.color_nudge(10.0)),
        ("color.format", |e| {
            if let Some(c) = e.palette.as_mut().and_then(|p| p.pick.as_mut()) {
                c.rgba = !c.rgba;
            }
        }),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_hsv() {
        for s in ["#f0a45d", "#15141a", "#ffffff", "#000000", "#8cb4f0"] {
            let p = Pick::from_rgba(parse(s).unwrap());
            assert_eq!(p.text(), s);
        }
        let mut p = Pick::from_rgba(parse("rgba(240, 164, 93, 0.5)").unwrap());
        assert_eq!(p.text(), "#f0a45d80", "hex keeps alpha below 1");
        p.rgba = true;
        assert_eq!(p.text(), "rgba(240, 164, 93, 0.5)");
        assert_eq!(parse("#abc"), parse("#aabbcc"));
    }

    #[test]
    fn finds_the_literal_under_the_cursor() {
        let line = r##"  accent = "#F0A45D", shade = rgba(1, 2, 3, 0.4),"##;
        let (r, c, rgba) = literal_at(line, 14).unwrap();
        assert_eq!((&line[r], rgba), ("#F0A45D", false));
        assert_eq!(c[3], 1.0);
        assert_eq!(&line[literal_at(line, 35).unwrap().0], "rgba(1, 2, 3, 0.4)");
        assert!(literal_at(line, 2).is_none());
        assert!(literal_at("x = #12345", 5).is_none(), "five digits is no color");
    }

    #[test]
    fn lists_every_literal_on_a_line() {
        let found: Vec<_> = literals("a = '#fff', b = rgb(0, 0, 0), #define, fixes #12345 ok #abcdef80").map(|(r, c)| (r, c[3])).collect();
        assert_eq!(found, [(5..9, 1.0), (16..28, 1.0), (55..64, 128.0 / 255.0)], "not #define, not five digits");
    }

    #[test]
    fn nudges_stay_in_range() {
        let mut p = Pick::from_rgba([1.0, 0.0, 0.0, 1.0]);
        p.nudge(0, -10.0);
        assert!((p.hsva[0] - 324.0).abs() < 1e-3, "hue goes round: {}", p.hsva[0]);
        p.nudge(3, 10.0);
        assert_eq!(p.hsva[3], 1.0, "alpha stops at 1");
        p.nudge(1, -200.0);
        assert_eq!(p.hsva[1], 0.0, "saturation stops at 0");
    }
}
