-- Prowl default dark theme. Copy to ~/.config/prowl/theme.lua and edit: changes apply live.
-- Values: "#rrggbb", the name of another token, or a number. Missing roles fall back to the base palette.
return {
  -- base palette
  bg = "#15141A",
  surface = "#1C1B23",
  surface_alt = "#2B2A35",
  line = "#2B2A35",
  text = "#D8D5E2",
  text_muted = "#8A879A",
  accent = "#F0A45D",
  error = "#E27C8D",
  warn = "#E5C77B",
  info = "#8CB4F0",
  ok = "#8FCB8B",

  -- UI roles
  cursor = "accent",
  cursorline = "#1E1D26",
  selection = "#34333F",
  split = { border = "line" },
  statusline = { bg = "surface", text = "text_muted", accent = "accent" },

  -- appearance (logical pixels, milliseconds)
  font = { family = "monospace", size = 15, line_height = 24 },
  ui = { font_size = 13, padding = 12, statusline_height = 28, border_width = 1, cursor_width = 2 },
  anim = { cursor_ms = 80, scroll_ms = 120 },
}
