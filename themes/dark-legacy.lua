-- Prowl's dark theme before the redesign: only the colors that differ from the default dark theme
-- underneath.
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
  cursorline = "#1E1D26",
  selection = "#34333F",
  popup = { selected = "selection", doc = "#B9B6C6", chip = "#23222B", strip = "#1F1E27" },
  fold = "#23222C",
  diagnostic = { error_bg = "#302229", warn_bg = "#312C27", info_bg = "#252936" },
  debug = { line = "#2B2320" }, -- the line the program stopped at
  syntax = {
    keyword = "#C49BE8", escape = "#E5A0C8", ["comment.documentation"] = "#A19DB3",
    constant = "accent", number = "accent", boolean = "accent", operator = "#A9A5B8",
    punctuation = "text_muted", property = "#9DCBD6", attribute = "warn", module = "#9DCBD6",
    ["variable.builtin"] = "error", ["variable.parameter"] = "#E3CDA8",
  },
}
