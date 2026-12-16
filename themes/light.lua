-- Prowl default light theme: colors only; sizes, fonts and animation come from the dark theme
-- underneath. Copy to ~/.config/prowl/themes/<name>.lua to make your own.
return {
  -- base palette
  bg = "#F7F5F0",
  surface = "#ECE9E1",
  surface_alt = "#DEDAD0",
  line = "#D6D1C5",
  text = "#2A2930",
  text_muted = "#75717D",
  accent = "#B85E17",
  error = "#B8364C",
  warn = "#946A0C",
  info = "#2C66AA",
  ok = "#3A7D37",

  -- UI roles
  cursor = "accent",
  cursor_text = "bg",
  cursorline = "#EFECE5",
  selection = "#DCD5C6",
  split = { border = "line" },
  statusline = {
    bg = "surface", text = "text_muted", accent = "accent",
    mode = { normal = "accent", insert = "ok", visual = "info", command = "warn", replace = "error" },
  },
  popup = { bg = "#FBFAF7", border = "line", text = "text", muted = "text_muted", selected = "surface_alt", match = "accent" },
  search = { match = "#F1E2C4", current = "#E6C48A" },
}
