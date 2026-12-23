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
pub(crate) const FALLBACKS: &[(&str, &str)] = &[
    ("cursor", "accent"),
    ("cursorline", "surface"),
    ("cursor_extra", "cursor"),
    ("selection", "surface_alt"),
    ("split.border", "line"),
    ("statusline.bg", "surface"),
    ("statusline.text", "text_muted"),
    ("statusline.accent", "accent"),
    ("statusline.mode.normal", "accent"),
    ("statusline.mode.insert", "ok"),
    ("statusline.mode.visual", "info"),
    ("statusline.mode.command", "warn"),
    ("statusline.mode.replace", "error"),
    ("cursor_text", "bg"),
    ("popup.bg", "surface"),
    ("popup.border", "line"),
    ("popup.shadow", "bg"),
    ("popup.text", "text"),
    ("popup.muted", "text_muted"),
    ("popup.doc", "popup.text"),
    ("popup.selected", "selection"),
    ("popup.match", "accent"),
    ("popup.accent", "accent"),
    ("popup.chip", "surface_alt"),
    ("popup.strip", "surface_alt"),
    ("popup.key", "line"),
    ("files.dir", "info"),
    ("image.bg", "bg"),
    ("tabbar.bg", "surface"),
    ("tabbar.text", "text_muted"),
    ("tabbar.active", "bg"),
    ("tabbar.active_text", "text"),
    ("tabbar.accent", "accent"),
    ("tabbar.unfocused", "text_muted"),
    ("tabbar.close", "tabbar.text"),
    ("tabbar.close_hover", "surface_alt"),
    ("search.match", "surface_alt"),
    ("search.current", "selection"),
    ("fold", "surface_alt"),
    ("fold_text", "text_muted"),
    ("scrollbar", "text_muted"),
    ("link", "accent"),
    ("snippet", "accent"),
    ("gutter.number", "text_muted"),
    ("gutter.number_current", "accent"),
    ("gutter.diff.add", "ok"),
    ("gutter.diff.change", "warn"),
    ("gutter.diff.delete", "error"),
    ("git.blame", "text_muted"),
    ("git.modified", "warn"),
    ("git.conflict", "error"),
    ("git.untracked", "info"),
    ("git.ignored", "text_muted"),
    ("diagnostic.error", "error"),
    ("diagnostic.warn", "warn"),
    ("diagnostic.info", "info"),
    ("diagnostic.hint", "text_muted"),
    ("diagnostic.error_bg", "surface"),
    ("diagnostic.warn_bg", "surface"),
    ("diagnostic.info_bg", "surface"),
    ("diagnostic.hint_bg", "surface"),
    ("markdown.bg", "bg"),
    ("markdown.text", "text"),
    ("markdown.heading", "markdown.text"),
    ("markdown.muted", "text_muted"),
    ("markdown.link", "info"),
    ("markdown.code", "markdown.text"),
    ("markdown.code_bg", "surface"),
    ("markdown.border", "line"),
    ("markdown.quote", "line"),
    ("markdown.check", "accent"),
    ("markdown.table_header", "surface"),
    ("markdown.note", "info"),
    ("markdown.tip", "ok"),
    ("markdown.important", "accent"),
    ("markdown.warning", "warn"),
    ("markdown.caution", "error"),
    ("build.bg", "bg"),
    ("build.panel", "surface"),
    ("build.border", "line"),
    ("build.key_bg", "line"),
    ("build.text", "text"),
    ("build.muted", "text_muted"),
    ("build.accent", "accent"),
    ("build.on_accent", "bg"),
    ("build.link", "info"),
    ("build.ok", "ok"),
    ("build.warn", "warn"),
    ("build.error", "error"),
    ("build.problem_bg", "surface_alt"),
    ("build.executable", "info"),
    ("build.library", "syntax.keyword"),
    ("build.test", "warn"),
    ("git.bg", "bg"),
    ("git.panel", "surface"),
    ("git.border", "line"),
    ("git.key_bg", "line"),
    ("git.text", "text"),
    ("git.muted", "text_muted"),
    ("git.accent", "accent"),
    ("git.selected", "surface_alt"),
    ("git.popup", "surface_alt"),
    ("git.staged", "ok"),
    ("git.unstaged", "warn"),
    ("git.added", "ok"),
    ("git.removed", "error"),
    ("git.hash", "syntax.property"),
    ("dashboard.bg", "bg"),
    ("dashboard.panel", "surface"),
    ("dashboard.border", "line"),
    ("dashboard.input_border", "selection"),
    ("dashboard.key_bg", "line"),
    ("dashboard.key_text", "popup.doc"),
    ("dashboard.text", "text"),
    ("dashboard.muted", "text_muted"),
    ("dashboard.accent", "accent"),
    ("dashboard.selected", "popup.chip"),
    ("terminal.bg", "bg"),
    ("terminal.fg", "text"),
    ("terminal.cursor", "cursor"),
    ("terminal.black", "surface_alt"),
    ("terminal.red", "error"),
    ("terminal.green", "ok"),
    ("terminal.yellow", "warn"),
    ("terminal.blue", "info"),
    ("terminal.magenta", "accent"),
    ("terminal.cyan", "info"),
    ("terminal.white", "text"),
    ("terminal.bright_black", "text_muted"),
    ("terminal.bright_red", "terminal.red"),
    ("terminal.bright_green", "terminal.green"),
    ("terminal.bright_yellow", "terminal.yellow"),
    ("terminal.bright_blue", "terminal.blue"),
    ("terminal.bright_magenta", "terminal.magenta"),
    ("terminal.bright_cyan", "terminal.cyan"),
    ("terminal.bright_white", "terminal.white"),
];

/// The 16 ANSI colors' token names, in their order (`terminal.black` is color 0).
const ANSI: [&str; 16] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white", "bright_black", "bright_red", "bright_green", "bright_yellow", "bright_blue", "bright_magenta", "bright_cyan", "bright_white"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
}

/// `ui.line_numbers`: relative shows the cursor's line number and every other line's distance
/// from it in screen rows (a closed fold counts as one, as `j` moves).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineNumbers {
    Off,
    Absolute,
    Relative,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// The tokens it was made from (`config.export_theme`).
    pub tokens: Tokens,
    pub bg: Rgb,
    pub text: Rgb,
    pub cursor: Rgb,
    pub cursorline: Rgb,
    /// Multiple cursors besides the main one.
    pub cursor_extra: Rgb,
    pub selection: Rgb,
    pub split_border: Rgb,
    pub statusline_bg: Rgb,
    pub statusline_text: Rgb,
    pub statusline_accent: Rgb,
    pub mode_normal: Rgb,
    pub mode_insert: Rgb,
    pub mode_visual: Rgb,
    pub mode_command: Rgb,
    pub mode_replace: Rgb,
    /// The char under a block cursor.
    pub cursor_text: Rgb,
    pub popup_bg: Rgb,
    pub popup_border: Rgb,
    /// `popup.shadow`, and `ui.shadow_*`: the soft shadow under everything that floats.
    pub popup_shadow: Rgb,
    pub shadow_opacity: f32,
    pub shadow_size: f32,
    pub shadow_y: f32,
    pub popup_text: Rgb,
    pub popup_muted: Rgb,
    /// Body text of documentation (hover), a little softer than headings and code.
    pub popup_doc: Rgb,
    pub popup_selected: Rgb,
    pub popup_match: Rgb,
    /// Picker: the selected row's bar and active chip's underline, inactive filter chips, the
    /// preview strip under the list, and key caps in the hints.
    pub popup_accent: Rgb,
    pub popup_chip: Rgb,
    pub popup_strip: Rgb,
    pub popup_key: Rgb,
    /// Directory names in the file manager.
    pub files_dir: Rgb,
    /// Behind a picture in an image buffer.
    pub image_bg: Rgb,
    /// Tab bar: its background and tab names, the shown buffer's tab and name, its underline.
    pub tabbar_bg: Rgb,
    pub tabbar_text: Rgb,
    pub tabbar_active: Rgb,
    pub tabbar_active_text: Rgb,
    pub tabbar_accent: Rgb,
    /// The underline in panes without focus.
    pub tabbar_unfocused: Rgb,
    /// The × on the tab under the pointer, and behind it while the pointer is on it.
    pub tabbar_close: Rgb,
    pub tabbar_close_hover: Rgb,
    /// Background of search matches, and of the one under the cursor.
    pub search_match: Rgb,
    pub search_current: Rgb,
    /// Background of a closed fold's line, and the color of its `…}` marker.
    pub fold: Rgb,
    pub fold_text: Rgb,
    /// Diagnostic text and underline, then the end-of-line label's background, by LSP severity - 1.
    pub diagnostic: [Rgb; 4],
    /// Text that Ctrl+click goes to the definition of, while Ctrl is held.
    pub link: Rgb,
    /// The line under placeholders still to fill in.
    pub snippet: Rgb,
    /// The bar at a pane's right edge while the wheel scrolls it: color, opacity (0..1), width
    /// (logical pixels; 0: none), and how long it stays after the last turn of the wheel.
    pub scrollbar: Rgb,
    pub scrollbar_opacity: f32,
    pub scrollbar_width: f32,
    pub scrollbar_ms: f32,
    /// Line numbers in the gutter, and the cursor line's.
    pub gutter_number: Rgb,
    pub gutter_number_current: Rgb,
    /// Gutter marks of lines added, changed and removed since the git index.
    pub gutter_diff: [Rgb; 3],
    /// The cursor line's blame, after its text.
    pub git_blame: Rgb,
    /// Tab names and file manager entries by git state: modified, staged, untracked, ignored.
    pub git_modified: Rgb,
    pub git_untracked: Rgb,
    pub git_ignored: Rgb,
    pub git_conflict: Rgb,
    pub line_numbers: LineNumbers,
    pub diagnostic_bg: [Rgb; 4],
    /// Terminal buffers: the 16 ANSI colors (programs pick from them), default text and background, cursor.
    pub terminal: [Rgb; 16],
    pub terminal_fg: Rgb,
    pub terminal_bg: Rgb,
    pub terminal_cursor: Rgb,
    /// Text whose contrast with its background is under this (WCAG ratio; 1 is off) is pushed
    /// toward readable, for programs that bring their own colors.
    pub terminal_min_contrast: f32,
    /// Markdown preview: background, body text, headings, quotes' text, links, inline code and
    /// code blocks' background, rules and table lines, quote bars, task checkboxes, table header.
    pub md_bg: Rgb,
    pub md_text: Rgb,
    pub md_heading: Rgb,
    pub md_muted: Rgb,
    pub md_link: Rgb,
    pub md_code: Rgb,
    pub md_code_bg: Rgb,
    pub md_border: Rgb,
    pub md_quote: Rgb,
    pub md_check: Rgb,
    pub md_table_header: Rgb,
    /// GitHub alerts' colors: note, tip, important, warning, caution.
    pub md_alert: [Rgb; 5],
    /// Body text size, h1 to h6 sizes, and the widest the text column gets (logical pixels).
    pub md_font_size: f32,
    pub md_headings: [f32; 6],
    pub md_max_width: f32,
    /// Build buffer: background, panels, borders, key caps, text, dim text, accent and the text
    /// on it, paths, passed/warning/failed, a problem's background, target kinds (executable,
    /// library, test).
    pub build_bg: Rgb,
    pub build_panel: Rgb,
    pub build_border: Rgb,
    pub build_key_bg: Rgb,
    pub build_text: Rgb,
    pub build_muted: Rgb,
    pub build_accent: Rgb,
    pub build_on_accent: Rgb,
    pub build_link: Rgb,
    pub build_ok: Rgb,
    pub build_warn: Rgb,
    pub build_error: Rgb,
    pub build_problem_bg: Rgb,
    pub build_kinds: [Rgb; 3],
    /// Git buffer: background, panels, borders, key caps, text, dim text, accent, the selected file's row, the
    /// key menu, staged and unstaged status letters, added and removed diff lines, commit hashes.
    pub git_bg: Rgb,
    pub git_panel: Rgb,
    pub git_border: Rgb,
    pub git_key_bg: Rgb,
    pub git_text: Rgb,
    pub git_muted: Rgb,
    pub git_accent: Rgb,
    pub git_selected: Rgb,
    pub git_popup: Rgb,
    pub git_staged: Rgb,
    pub git_unstaged: Rgb,
    pub git_added: Rgb,
    pub git_removed: Rgb,
    pub git_hash: Rgb,
    /// Start page: background, cards, borders, the palette bar's border, key caps and their text,
    /// text, dim text, accent, the selected file and the card under the pointer; the widest it
    /// gets, the icon's and the name's size (logical pixels).
    pub dash_bg: Rgb,
    pub dash_panel: Rgb,
    pub dash_border: Rgb,
    pub dash_input_border: Rgb,
    pub dash_key_bg: Rgb,
    pub dash_key_text: Rgb,
    pub dash_text: Rgb,
    pub dash_muted: Rgb,
    pub dash_accent: Rgb,
    pub dash_selected: Rgb,
    pub dash_max_width: f32,
    pub dash_icon_size: f32,
    pub dash_title_size: f32,
    pub debug_bg: Rgb,
    pub debug_panel: Rgb,
    pub debug_border: Rgb,
    pub debug_key_bg: Rgb,
    pub debug_text: Rgb,
    pub debug_muted: Rgb,
    pub debug_accent: Rgb,
    pub debug_selected: Rgb,
    pub debug_line: Rgb,
    pub debug_breakpoint: Rgb,
    pub debug_condition: Rgb,
    pub debug_name: Rgb,
    pub debug_value: Rgb,
    pub debug_type: Rgb,
    pub debug_error: Rgb,
    pub debug_go: Rgb,
    /// Drawn in the gutter on a line with a breakpoint.
    pub breakpoint: String,
    /// Drawn after a closed fold's first line, before its last line when that is short (`{…}`).
    pub fold_ellipsis: String,
    pub cursor_normal: CursorShape,
    pub cursor_insert: CursorShape,
    pub cursor_replace: CursorShape,
    pub font_family: String,
    /// Font of the chrome (status line, palette, popups); code in popups uses `font_family`.
    pub ui_font_family: String,
    /// Part of the name of the font with the file icons (a Nerd Font): the first installed
    /// family containing it backs the chrome's fonts up.
    pub icon_font: String,
    /// Part of the name of the color emoji font the chrome falls back to last.
    pub emoji_font: String,
    /// Logical pixels.
    pub font_size: f32,
    pub line_height: f32,
    pub ui_font_size: f32,
    pub padding: f32,
    pub statusline_height: f32,
    /// The tab bar over each pane; 0 hides it.
    pub tabbar_height: f32,
    pub border_width: f32,
    pub cursor_width: f32,
    /// `ui.cursor_radius`: corner radius of the block cursor (0 when `ui.rounded` is false).
    pub cursor_radius: f32,
    pub popup_width: f32,
    pub popup_rows: f32,
    /// Lines of code in the picker's preview strip.
    pub preview_rows: f32,
    /// The file manager's column widths, in parts: parent, current, preview.
    pub files_columns: [f32; 3],
    pub row_height: f32,
    pub radius: f32,
    /// Corners of what floats (popups, the palette, the file manager), and of the selected row in it.
    pub sheet_radius: f32,
    pub row_radius: f32,
    /// `ui.rounded`: false makes every corner square (radius 0, gutter marks too).
    pub rounded: bool,
    pub cursor_anim_ms: f32,
    /// How long what floats takes to rise in, and to sink out.
    pub popup_anim_ms: f32,
    pub popup_out_ms: f32,
    pub scroll_anim_ms: f32,
    /// `icon.*` tokens: file icon colors by the name `fm::icon` gives (`rust`, `cpp`, `dir`).
    pub icons: HashMap<String, Rgb>,
    /// `syntax.*` tokens by capture name (`keyword`, `function.method`); see `syntax_color`.
    pub syntax: HashMap<String, Rgb>,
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

fn shape(t: &Tokens, name: &str) -> Result<CursorShape, String> {
    match t.get(name) {
        Some(Token::Str(s)) if s == "block" => Ok(CursorShape::Block),
        Some(Token::Str(s)) if s == "bar" => Ok(CursorShape::Bar),
        Some(Token::Str(s)) if s == "underline" => Ok(CursorShape::Underline),
        _ => Err(format!("{name}: expected \"block\", \"bar\" or \"underline\"")),
    }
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
            tokens: t.clone(),
            bg: color(t, "bg")?,
            text: color(t, "text")?,
            cursor: color(t, "cursor")?,
            cursorline: color(t, "cursorline")?,
            cursor_extra: color(t, "cursor_extra")?,
            selection: color(t, "selection")?,
            split_border: color(t, "split.border")?,
            statusline_bg: color(t, "statusline.bg")?,
            statusline_text: color(t, "statusline.text")?,
            statusline_accent: color(t, "statusline.accent")?,
            mode_normal: color(t, "statusline.mode.normal")?,
            mode_insert: color(t, "statusline.mode.insert")?,
            mode_visual: color(t, "statusline.mode.visual")?,
            mode_command: color(t, "statusline.mode.command")?,
            mode_replace: color(t, "statusline.mode.replace")?,
            cursor_text: color(t, "cursor_text")?,
            popup_bg: color(t, "popup.bg")?,
            popup_border: color(t, "popup.border")?,
            popup_shadow: color(t, "popup.shadow")?,
            shadow_opacity: num(t, "ui.shadow_opacity")?,
            shadow_size: num(t, "ui.shadow_size")?,
            shadow_y: num(t, "ui.shadow_y")?,
            popup_text: color(t, "popup.text")?,
            popup_muted: color(t, "popup.muted")?,
            popup_doc: color(t, "popup.doc")?,
            popup_selected: color(t, "popup.selected")?,
            popup_match: color(t, "popup.match")?,
            popup_accent: color(t, "popup.accent")?,
            popup_chip: color(t, "popup.chip")?,
            popup_strip: color(t, "popup.strip")?,
            popup_key: color(t, "popup.key")?,
            files_dir: color(t, "files.dir")?,
            image_bg: color(t, "image.bg")?,
            tabbar_bg: color(t, "tabbar.bg")?,
            tabbar_text: color(t, "tabbar.text")?,
            tabbar_active: color(t, "tabbar.active")?,
            tabbar_active_text: color(t, "tabbar.active_text")?,
            tabbar_accent: color(t, "tabbar.accent")?,
            tabbar_unfocused: color(t, "tabbar.unfocused")?,
            tabbar_close: color(t, "tabbar.close")?,
            tabbar_close_hover: color(t, "tabbar.close_hover")?,
            search_match: color(t, "search.match")?,
            search_current: color(t, "search.current")?,
            fold: color(t, "fold")?,
            fold_text: color(t, "fold_text")?,
            link: color(t, "link")?,
            snippet: color(t, "snippet")?,
            scrollbar: color(t, "scrollbar")?,
            scrollbar_opacity: num(t, "ui.scrollbar_opacity")?.clamp(0.0, 1.0),
            scrollbar_width: num(t, "ui.scrollbar_width")?,
            scrollbar_ms: num(t, "anim.scrollbar_ms")?.max(0.0),
            gutter_number: color(t, "gutter.number")?,
            gutter_number_current: color(t, "gutter.number_current")?,
            gutter_diff: [color(t, "gutter.diff.add")?, color(t, "gutter.diff.change")?, color(t, "gutter.diff.delete")?],
            git_blame: color(t, "git.blame")?,
            git_modified: color(t, "git.modified")?,
            git_untracked: color(t, "git.untracked")?,
            git_ignored: color(t, "git.ignored")?,
            git_conflict: color(t, "git.conflict")?,
            line_numbers: match t.get("ui.line_numbers") {
                Some(Token::Str(s)) if s == "off" => LineNumbers::Off,
                Some(Token::Str(s)) if s == "absolute" => LineNumbers::Absolute,
                Some(Token::Str(s)) if s == "relative" => LineNumbers::Relative,
                _ => return Err("ui.line_numbers: expected \"off\", \"absolute\" or \"relative\"".into()),
            },
            diagnostic: [color(t, "diagnostic.error")?, color(t, "diagnostic.warn")?, color(t, "diagnostic.info")?, color(t, "diagnostic.hint")?],
            diagnostic_bg: [color(t, "diagnostic.error_bg")?, color(t, "diagnostic.warn_bg")?, color(t, "diagnostic.info_bg")?, color(t, "diagnostic.hint_bg")?],
            terminal: {
                let mut c = [0; 16];
                for (c, name) in c.iter_mut().zip(ANSI) {
                    *c = color(t, &format!("terminal.{name}"))?;
                }
                c
            },
            md_bg: color(t, "markdown.bg")?,
            md_text: color(t, "markdown.text")?,
            md_heading: color(t, "markdown.heading")?,
            md_muted: color(t, "markdown.muted")?,
            md_link: color(t, "markdown.link")?,
            md_code: color(t, "markdown.code")?,
            md_code_bg: color(t, "markdown.code_bg")?,
            md_border: color(t, "markdown.border")?,
            md_quote: color(t, "markdown.quote")?,
            md_check: color(t, "markdown.check")?,
            md_table_header: color(t, "markdown.table_header")?,
            md_alert: [color(t, "markdown.note")?, color(t, "markdown.tip")?, color(t, "markdown.important")?, color(t, "markdown.warning")?, color(t, "markdown.caution")?],
            md_font_size: num(t, "markdown.font_size")?,
            md_headings: [num(t, "markdown.h1")?, num(t, "markdown.h2")?, num(t, "markdown.h3")?, num(t, "markdown.h4")?, num(t, "markdown.h5")?, num(t, "markdown.h6")?],
            md_max_width: num(t, "markdown.max_width")?,
            build_bg: color(t, "build.bg")?,
            build_panel: color(t, "build.panel")?,
            build_border: color(t, "build.border")?,
            build_key_bg: color(t, "build.key_bg")?,
            build_text: color(t, "build.text")?,
            build_muted: color(t, "build.muted")?,
            build_accent: color(t, "build.accent")?,
            build_on_accent: color(t, "build.on_accent")?,
            build_link: color(t, "build.link")?,
            build_ok: color(t, "build.ok")?,
            build_warn: color(t, "build.warn")?,
            build_error: color(t, "build.error")?,
            build_problem_bg: color(t, "build.problem_bg")?,
            build_kinds: [color(t, "build.executable")?, color(t, "build.library")?, color(t, "build.test")?],
            git_bg: color(t, "git.bg")?,
            git_panel: color(t, "git.panel")?,
            git_border: color(t, "git.border")?,
            git_key_bg: color(t, "git.key_bg")?,
            git_text: color(t, "git.text")?,
            git_muted: color(t, "git.muted")?,
            git_accent: color(t, "git.accent")?,
            git_selected: color(t, "git.selected")?,
            git_popup: color(t, "git.popup")?,
            git_staged: color(t, "git.staged")?,
            git_unstaged: color(t, "git.unstaged")?,
            git_added: color(t, "git.added")?,
            git_removed: color(t, "git.removed")?,
            git_hash: color(t, "git.hash")?,
            dash_bg: color(t, "dashboard.bg")?,
            dash_panel: color(t, "dashboard.panel")?,
            dash_border: color(t, "dashboard.border")?,
            dash_input_border: color(t, "dashboard.input_border")?,
            dash_key_bg: color(t, "dashboard.key_bg")?,
            dash_key_text: color(t, "dashboard.key_text")?,
            dash_text: color(t, "dashboard.text")?,
            dash_muted: color(t, "dashboard.muted")?,
            dash_accent: color(t, "dashboard.accent")?,
            dash_selected: color(t, "dashboard.selected")?,
            dash_max_width: num(t, "dashboard.max_width")?,
            dash_icon_size: num(t, "dashboard.icon_size")?,
            dash_title_size: num(t, "dashboard.title_size")?,
            debug_bg: color(t, "debug.bg")?,
            debug_panel: color(t, "debug.panel")?,
            debug_border: color(t, "debug.border")?,
            debug_key_bg: color(t, "debug.key_bg")?,
            debug_text: color(t, "debug.text")?,
            debug_muted: color(t, "debug.muted")?,
            debug_accent: color(t, "debug.accent")?,
            debug_selected: color(t, "debug.selected")?,
            debug_line: color(t, "debug.line")?,
            debug_breakpoint: color(t, "debug.breakpoint")?,
            debug_condition: color(t, "debug.condition")?,
            debug_name: color(t, "debug.name")?,
            debug_value: color(t, "debug.value")?,
            debug_type: color(t, "debug.type")?,
            debug_error: color(t, "debug.error")?,
            debug_go: color(t, "debug.go")?,
            breakpoint: match t.get("ui.breakpoint") {
                Some(Token::Str(s)) => s.clone(),
                _ => return Err("ui.breakpoint: expected a string".into()),
            },
            terminal_fg: color(t, "terminal.fg")?,
            terminal_bg: color(t, "terminal.bg")?,
            terminal_cursor: color(t, "terminal.cursor")?,
            terminal_min_contrast: num(t, "terminal.min_contrast")?,
            fold_ellipsis: match t.get("ui.fold_ellipsis") {
                Some(Token::Str(s)) => s.clone(),
                _ => return Err("ui.fold_ellipsis: expected a string".into()),
            },
            cursor_normal: shape(t, "ui.cursor_normal")?,
            cursor_insert: shape(t, "ui.cursor_insert")?,
            cursor_replace: shape(t, "ui.cursor_replace")?,
            font_family: match t.get("font.family") {
                Some(Token::Str(s)) => s.clone(),
                _ => return Err("font.family: expected a string".into()),
            },
            ui_font_family: match t.get("ui.font_family") {
                Some(Token::Str(s)) => s.clone(),
                _ => return Err("ui.font_family: expected a string".into()),
            },
            icon_font: match t.get("ui.icon_font") {
                Some(Token::Str(s)) => s.clone(),
                _ => return Err("ui.icon_font: expected a string".into()),
            },
            emoji_font: match t.get("ui.emoji_font") {
                Some(Token::Str(s)) => s.clone(),
                _ => return Err("ui.emoji_font: expected a string".into()),
            },
            font_size: num(t, "font.size")?,
            line_height: num(t, "font.line_height")?,
            ui_font_size: num(t, "ui.font_size")?,
            padding: num(t, "ui.padding")?,
            statusline_height: num(t, "ui.statusline_height")?,
            tabbar_height: num(t, "ui.tabbar_height")?,
            border_width: num(t, "ui.border_width")?,
            cursor_width: num(t, "ui.cursor_width")?,
            cursor_radius: if num(t, "ui.rounded")? != 0.0 { num(t, "ui.cursor_radius")? } else { 0.0 },
            popup_width: num(t, "ui.popup_width")?,
            popup_rows: num(t, "ui.popup_rows")?,
            preview_rows: num(t, "ui.preview_rows")?,
            files_columns: [num(t, "ui.files_parent")?, num(t, "ui.files_current")?, num(t, "ui.files_preview")?],
            row_height: num(t, "ui.row_height")?,
            radius: if num(t, "ui.rounded")? != 0.0 { num(t, "ui.radius")? } else { 0.0 },
            sheet_radius: if num(t, "ui.rounded")? != 0.0 { num(t, "ui.sheet_radius")? } else { 0.0 },
            row_radius: if num(t, "ui.rounded")? != 0.0 { num(t, "ui.row_radius")? } else { 0.0 },
            rounded: num(t, "ui.rounded")? != 0.0,
            cursor_anim_ms: num(t, "anim.cursor_ms")?,
            popup_anim_ms: num(t, "anim.popup_ms")?,
            popup_out_ms: num(t, "anim.popup_out_ms")?,
            scroll_anim_ms: num(t, "anim.scroll_ms")?,
            icons: t.keys().filter_map(|k| Some((k.strip_prefix("icon.")?.to_string(), color(t, k)))).map(|(k, c)| c.map(|c| (k, c))).collect::<Result<_, _>>()?,
            syntax: t.keys().filter_map(|k| Some((k.strip_prefix("syntax.")?.to_string(), color(t, k)))).map(|(k, c)| c.map(|c| (k, c))).collect::<Result<_, _>>()?,
        })
    }

    /// The duration of a popup's fade: in when it heads for 1, else out.
    pub fn fade_ms(&self, fade: &crate::anim::Smooth) -> f32 {
        if fade.target > 0.0 { self.popup_anim_ms } else { self.popup_out_ms }
    }

    /// Color of a tree-sitter capture: `function.method.call` falls back to `function.method`, then
    /// `function`. None: drawn in the text color.
    pub fn syntax_color(&self, capture: &str) -> Option<Rgb> {
        let mut name = capture;
        loop {
            if let Some(c) = self.syntax.get(name) {
                return Some(*c);
            }
            name = name.rsplit_once('.')?.0;
        }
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
