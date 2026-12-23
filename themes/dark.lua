-- Prowl default dark theme. To make your own, copy it to ~/.config/prowl/themes/<name>.lua and
-- pick it with `theme.set` (or `:theme <name>`); put small tweaks in ~/.config/prowl/theme.lua,
-- which layers on top of whichever theme is active. Changes apply live.
-- Values: "#rrggbb", the name of another token, or a number. Missing roles fall back to the base
-- palette, and every theme layers on this one, so a theme can be just the base colors.
return {
  -- base palette
  bg = "#131214",
  surface = "#1B1A1D",
  surface_alt = "#2C2A2E",
  line = "#2C2A2F",
  text = "#E0DDD8",
  text_muted = "#938F8C",
  accent = "#F2A65A",
  error = "#EE8088",
  warn = "#E3C27A",
  info = "#92B8F2",
  ok = "#98CB90",

  -- UI roles
  cursor = "accent",
  cursor_text = "bg",
  cursorline = "#1A191B",
  selection = "#38353A",
  split = { border = "line" },
  -- the pill at the bottom takes the popup colors; its dot is the mode's
  statusline = {
    handle = "#4A474D", -- the small bar at the bottom edge while the pill is hidden
    mode = { normal = "accent", insert = "ok", visual = "info", command = "warn", replace = "error" },
  },
  popup = { bg = "surface", border = "line", shadow = "#000000", text = "text", muted = "text_muted", selected = "surface_alt", match = "accent", doc = "#B8B4AF",
    -- marks and the shown filter, faint rows, key caps in the hints
    accent = "accent", chip = "#232225", key = "line" },
  files = { dir = "info" }, -- directory names in the file manager
  -- Nerd Font file icons (file manager, file pickers), by kind; a kind left out is drawn in `text`
  icon = {
    dir = "files.dir", rust = "accent", c = "info", cpp = "info", python = "warn", lua = "info",
    javascript = "warn", typescript = "info", json = "warn", config = "text_muted", markdown = "text",
    shell = "ok", nix = "info", qml = "ok", go = "info", html = "error", css = "info", scheme = "error",
    image = "syntax.keyword", pdf = "error", archive = "warn", text = "text_muted", binary = "text_muted",
    build = "text_muted", debug = "error", start = "accent", lock = "text_muted", git = "error", file = "text_muted", terminal = "ok",
  },
  search = { match = "#3D3326", current = "#6A4B24" },
  fold = "#222124", fold_text = "text_muted",
  scrollbar = "text_muted", -- shown while the wheel scrolls
  snippet = "accent", -- under a completed call's parameters still to fill in
  link = "accent", -- Ctrl held over something Ctrl+click can go to
  -- LSP diagnostics: underline and end-of-line text, and that text's background
  diagnostic = {
    error = "error", warn = "warn", info = "info", hint = "text_muted",
    error_bg = "#322124", warn_bg = "#302B22", info_bg = "#252933", hint_bg = "surface",
  },
  -- Markdown preview: body text, headings, quote text, links, inline code, code block background,
  -- rules and table lines, quote bars, task checkboxes, table header; GitHub alerts by kind;
  -- sizes (logical pixels): body text, h1 to h6, the widest the text column gets
  markdown = {
    bg = "bg", text = "text", heading = "text", muted = "text_muted", link = "info", code = "text",
    code_bg = "surface", border = "line", quote = "line", check = "accent", table_header = "surface",
    note = "info", tip = "ok", important = "syntax.keyword", warning = "warn", caution = "error",
    font_size = 15, h1 = 30, h2 = 23, h3 = 19, h4 = 15, h5 = 13, h6 = 13, max_width = 880,
  },
  -- build buffer: background, panels, borders, key caps, text, dim text, accent and text on it,
  -- paths, passed/warning/failed, a problem's background, target kinds
  build = {
    bg = "bg", panel = "surface", border = "line", key_bg = "line", text = "text", muted = "text_muted",
    accent = "accent", on_accent = "bg", link = "info", ok = "ok", warn = "warn", error = "error",
    problem_bg = "diagnostic.error_bg", executable = "syntax.property", library = "syntax.keyword", test = "warn",
  },
  -- git buffer: background, panels, borders, key caps, text, dim text, accent, the selected file's row, the key
  -- menu, staged and unstaged status letters, added and removed diff lines, commit hashes; in code buffers:
  -- the cursor line's blame, and tab names and file manager entries by state (staged as above; ignored greyed out)
  git = {
    bg = "bg", panel = "surface", border = "line", key_bg = "line", text = "text", muted = "text_muted", accent = "accent",
    selected = "surface_alt", staged = "ok", unstaged = "warn", added = "ok", removed = "error",
    hash = "syntax.property", blame = "text_muted", modified = "warn", untracked = "info", ignored = "text_muted",
  },
  -- gutter marks of lines added, changed and removed since the git index
  gutter = { diff = { add = "ok", change = "warn", delete = "error" } },
  -- debugger: pane background, panels, borders, key caps, text, dim text, accent, the selected
  -- row, the line the program stopped at, breakpoints and conditional ones (gutter and list),
  -- variable names, values and types, errors, the continue button
  debug = {
    bg = "bg", panel = "surface", border = "line", key_bg = "line", text = "text", muted = "text_muted", accent = "accent",
    selected = "surface_alt", line = "#2F251D", breakpoint = "error", condition = "warn", name = "info",
    value = "syntax.number", type = "text_muted", error = "error", go = "ok",
  },
  -- start page: background, cards, borders, the palette bar's border, key caps and their text, text,
  -- dim text, accent, the selected file and the card under the pointer; sizes (logical pixels):
  -- the widest the page gets, the icon, the name
  dashboard = {
    bg = "bg", panel = "surface", border = "line", input_border = "selection", key_bg = "line", key_text = "popup.doc",
    text = "text", muted = "text_muted", accent = "accent", selected = "popup.chip",
    max_width = 960, icon_size = 88, title_size = 44,
  },
  -- terminal buffers: the 16 colors programs choose from (bright_* fall back to the plain ones),
  -- default text, background and cursor
  terminal = {
    black = "surface_alt", red = "error", green = "ok", yellow = "warn", blue = "info",
    magenta = "syntax.keyword", cyan = "syntax.property", white = "text", bright_black = "text_muted",
    fg = "text", bg = "bg", cursor = "cursor",
    -- text this close to its background (contrast ratio, 1 = off) is pushed toward readable, so a
    -- prompt with its own colors made for dark terminals still reads in a light theme
    min_contrast = 3,
  },
  -- syntax roles, by tree-sitter capture name; `function.method` falls back to `function`, and a
  -- capture with no role at all (like plain `variable`) is drawn in `text`.
  syntax = {
    keyword = "#C6A7EA", ["function"] = "info", type = "warn", constructor = "warn",
    string = "ok", escape = "#D9A0B4", comment = "text_muted", ["comment.documentation"] = "#A8A39F",
    ["comment.todo"] = "info", ["comment.fix"] = "error", ["comment.note"] = "ok", ["comment.warn"] = "warn",
    ["comment.hack"] = "warn", ["comment.perf"] = "accent",
    ["markup.heading"] = "accent", ["markup.strong"] = "warn", ["markup.italic"] = "info", ["markup.strikethrough"] = "text_muted",
    ["markup.raw"] = "ok", ["markup.link.label"] = "info", ["markup.link.url"] = "text_muted", ["markup.list"] = "accent", ["markup.quote"] = "text_muted",
    constant = "#F0A37A", number = "#F0A37A", boolean = "#F0A37A", operator = "text",
    punctuation = "text", property = "#A9CFD3", attribute = "#D9A0B4", label = "accent",
    tag = "error", module = "#A9CFD3", ["variable.builtin"] = "#C6A7EA", ["variable.parameter"] = "text",
  },

  -- appearance (logical pixels, milliseconds)
  -- code font: a font with ligatures (`->`, `!=`) shows them; one not installed falls back to the
  -- system's monospace (which may have none)
  font = { family = "JetBrainsMono Nerd Font", size = 15, line_height = 24 },
  ui = {
    font_family = "sans-serif", font_size = 13, padding = 12, pill_height = 36, border_width = 1, radius = 6,
    sheet_radius = 18, row_radius = 10, -- what floats (palette, popups, file manager), and its selected row
    shadow_size = 40, shadow_y = 14, shadow_opacity = 0.45, -- under what floats: blur, how far down, strength (0: none)
    rounded = true, -- false: square corners everywhere (popups, panels, chips, gutter marks)
    cursor_width = 2, cursor_radius = 2, -- the block cursor's corners (0: square)
    cursor_normal = "block", cursor_insert = "bar", cursor_replace = "underline",
    popup_width = 640, popup_rows = 12, row_height = 26,
    files_width = 1120, files_rows = 14, -- the file manager, and the pickers that show the code beside their rows
    files_parent = 3, files_current = 7, files_preview = 10, -- file manager column widths, in parts
    icon_font = "Nerd Font", -- file icons come from the first installed font whose name has this
    emoji_font = "Color Emoji", -- emoji in the chrome and the Markdown preview, likewise
    scrollbar_width = 6, scrollbar_opacity = 0.5, -- width 0: no scroll bar
    tabbar_height = 42, -- a tab per buffer over each pane; 0 hides it
    inactive_opacity = 0.6, -- panes without the focus are dimmed to this; 1: not at all
    line_numbers = "relative", -- "off", "absolute", or "relative" (the cursor line's number, distances elsewhere)
    fold_ellipsis = "…", -- a closed fold reads `fn f() {…}`, `if x then … end`
    breakpoint = "●", -- in the gutter of a line with a debugger breakpoint
  },
  anim = { cursor_ms = 80, scroll_ms = 120, popup_ms = 160, popup_out_ms = 240, -- popups rise in, sink out
    status_ms = 1600, -- how long the pill shows a message or a new mode
    scrollbar_ms = 800, -- how long the scroll bar stays after the last turn of the wheel
  },
}
