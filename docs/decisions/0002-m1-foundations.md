# 0002: M1 foundations

Date: 2026-12-15. Status: accepted.

- **Lua 5.4** (mlua, `vendored`): builds from source with no system package, integers and
  `<const>`, and config/theme code is not hot. LuaJIT stays possible behind mlua if profiling ever
  asks for it.
- **Theme files are Lua tables** (`themes/dark.lua`): no extra parser dependency, and the same
  language as the config. Nested tables flatten to dotted tokens (`statusline = { bg = ... }` is
  `statusline.bg`). Values: `"#rrggbb"`, the name of another token, or a number. Missing roles
  fall back to base-palette tokens (`prowl_core::theme::FALLBACKS`). Theme files run with only
  the string, table and math libraries.
- **Theme location**: the built-in dark theme, then `$PROWL_THEME` or
  `$XDG_CONFIG_HOME/prowl/theme.lua` (default `~/.config/prowl/theme.lua`) layered on top.
  `init.lua` arrives with Lua configuration in M2.
- **Live reload**: a thread stats the user theme file every 300 ms and wakes the event loop
  through an `EventLoopProxy`. No file-watcher dependency; the idle loop stays asleep. A broken
  file keeps the previous theme and shows the error in the status line.
- **Command registry and text keymap now, not in M2**: rule 6 forbids binding actions straight
  to keys, and M1 editing needs keys. So M1 has the registry (`prowl_core::editor::Registry`) and
  a non-modal keymap for the text buffer type (`prowl_core::keymap::text`). M2 still adds modes,
  the palette, and key configuration in Lua. Typed text goes to the buffer type's text input,
  and mouse clicks and the wheel call editor methods directly: they are pointer input, not keys.
- **Clipboard**: egui-winit's `clipboard` feature (smithay-clipboard on Wayland), already a
  dependency of the chrome. No new crate.
- **Font family**: `font.family = "monospace"` is resolved to the fontconfig family once per
  theme load. cosmic-text shapes about 100x slower with the generic family: a throwaway timing
  test over PROWL-SPEC.md measured 89-154 ms per 40-line page with `Family::Monospace` and
  0.9-1.5 ms with the resolved name ("Liberation Mono" here). Before the fix, the first
  PageDown into unseen text took a ~109 ms frame.
- **Saving** writes a temp file next to the target, fsyncs, copies permissions and renames, so a
  failed save never truncates the file; symlinks are written through. Non-UTF-8 files are refused.

## Measurements after M1 (release build, same machine as 0001, `scripts/bench.sh`)

| run | key->present p50 / p95 / max | frame CPU p50 / p95 / max | frame interval p50 |
|---|---|---|---|
| typing `j` every 50 ms (`KEYS=200`) | 9.47 / 13.73 / 25.38 | 1.20 / 1.72 / 6.77 | 13.34 |
| typing from idle (`KEYS=40 GAP=0.5`) | 0.55 / 2.03 / 3.27 | 1.01 / 1.41 / 4.02 | 13.34 |
| PageDown/Up in PROWL-SPEC.md (`KEY=page KEYS=60 GAP=0.25`) | 3.47 / 15.88 / 24.18 | 3.17 / 4.22 / 13.64 | 13.34 |

Frame CPU includes the egui status line. The window must stay visible while measuring: a hidden
window gets no frame callbacks from the compositor, so it does not present.
