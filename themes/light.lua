-- Prowl default light theme: colors and a lighter shadow; sizes, fonts and animation come from the
-- dark theme underneath. Copy to ~/.config/prowl/themes/<name>.lua to make your own.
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
  popup = { bg = "#FBFAF7", border = "line", shadow = "#3A3428", text = "text", muted = "text_muted", selected = "surface_alt", match = "accent", doc = "#45424C",
    accent = "accent", chip = "surface", strip = "bg", key = "line" },
  ui = { shadow_opacity = 0.18 },
  search = { match = "#F1E2C4", current = "#E6C48A" },
  debug = { line = "#F3E3CF" }, -- the line the program stopped at
  fold = "#E6E2D8",
  diagnostic = { error_bg = "#EFDEDC", warn_bg = "#EBE4D5", info_bg = "#DFE4E8", hint_bg = "surface" },
  syntax = {
    keyword = "#7A3FB0", ["function"] = "info", type = "warn", constructor = "warn",
    string = "ok", escape = "#A23C7A", comment = "text_muted", ["comment.documentation"] = "#6A6675",
    ["comment.todo"] = "info", ["comment.fix"] = "error", ["comment.note"] = "ok", ["comment.warn"] = "warn",
    ["comment.hack"] = "warn", ["comment.perf"] = "accent",
    ["markup.heading"] = "accent", ["markup.strong"] = "warn", ["markup.italic"] = "info", ["markup.strikethrough"] = "text_muted",
    ["markup.raw"] = "ok", ["markup.link.label"] = "info", ["markup.link.url"] = "text_muted", ["markup.list"] = "accent", ["markup.quote"] = "text_muted",
    constant = "accent", number = "accent", boolean = "accent", operator = "#5A5663",
    punctuation = "text_muted", property = "#1F7A86", attribute = "warn", label = "accent",
    tag = "error", module = "#1F7A86", ["variable.builtin"] = "error", ["variable.parameter"] = "#8A5A1E",
  },
}
