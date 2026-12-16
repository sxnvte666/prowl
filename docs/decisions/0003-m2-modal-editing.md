# 0003: M2 modal editing, palette, Lua keys

Date: 2026-12-15. Status: accepted.

- **Keymap layers.** The text buffer type has layers `text` (shared), `text.normal`,
  `text.visual`, `text.operator`, `text.motion`, `text.insert`; the palette buffer type has
  `palette`. A mode looks a key sequence up through a chain (Normal: normal, motion, text;
  operator-pending: operator, motion; Insert: insert, text) and the first layer that knows it wins.
  Sequences are key strings separated by spaces (`"g g"`, `"i ("`). A sequence that is a prefix
  of a longer binding waits for the next key: no timeout, so do not bind both `g` and `g g`.
- **Grammar outside the keymap.** Counts, `"x` register prefixes and the char after `f`/`t`/`r`
  are parsed by `Editor::key`, not bound: they are input, not actions. Everything else is a
  registered command (`op.delete`, `motion.word_next`, `textobj.inner_paren`, ...). An operator
  command sets a pending operator; the next motion or text object applies it. The same operator
  twice (`dd`) works on lines.
- **Modes live on the editor**, not per view; only text buffers have modes (spec 3.2), and the
  palette takes all keys while open.
- **Registers** follow Vim: unnamed, `"0` last yank, `"1`-`"9` line deletes (shifted), `"-` small
  deletes, `"a`-`"z` (`"A` appends), `"_` black hole, `"+`/`"*` the system clipboard. Plain `y`
  and `p` do not touch the system clipboard; Ctrl+C/Ctrl+V in Insert mode still do.
- **`.` repeat** records the inputs (keys and typed text) from an idle Normal state until the next
  idle Normal state, and keeps the recording when the buffer changed. Replay feeds the same inputs
  back; a count given to `.` replaces the recorded leading count. Undo, redo and `.` itself cancel
  the recording.
- **Undo**: an Insert session (including the delete of `c` and the new line of `o`) is one undo
  step (`Group::Insert`); every Normal-mode change is its own step.
- **Palette**: one buffer type for the command list, theme picker, file open (lists the directory
  typed so far) and the `:` line. Fuzzy matching with `nucleo-matcher` (approved). Drawn by egui.
- **Themes by name**: `themes/dark.lua` always loads first (it defines every token), then the
  named theme (built-in `light`, or `<config>/themes/<name>.lua`), then `theme.lua` overrides.
  `theme.set` opens the picker; `:theme <name>` and `prowl.theme.set(name)` in init.lua also work.
  A palette choice stands until init.lua's theme changes. Cursor shape per mode is a theme token
  (`ui.cursor_normal`, `ui.cursor_insert`: `"block"` or `"bar"`).
- **init.lua** (`<config>/init.lua`, reloaded live) gets a `prowl` table whose functions only
  record calls (`prowl.keymap.set(layer, keys, command)`, `prowl.keymap.del`, `prowl.theme.set`);
  Rust validates and applies them afterwards. A file that fails to run keeps the previous keys.
  Lua-defined commands are not in M2.
- **Counted insert** (`3ix<Esc>`, `3o`, `3O`) copies the typed text when Esc is pressed, in the
  same undo step. `%` jumps to the matching `()[]{}` (a count, as in `50%`, is not supported).
- **Bracket text objects look ahead** like quote objects: `ci(` outside any `()` works on the
  next pair that opens later on the cursor's line (as Neovim's `targets`-style plugins do; plain
  Vim fails there). Inside a pair, the innermost enclosing one wins.
- **Replace mode** (`R`, the Insert key; Insert toggles Insert/Replace) shares Insert's keymap
  layer; only typed text and Backspace differ. Backspace restores what this session overwrote.
  Its cursor shape is the theme token `ui.cursor_replace` (`"underline"` by default).
- **Line endings**: a file whose every line break is CRLF is edited as LF and saved as CRLF, so
  new lines match the file. Files with mixed endings are kept byte for byte.
- **Color emoji**: the glyph atlas is RGBA (sRGB); mask glyphs are stored white and tinted, color
  glyphs are drawn as they are.
- **Modifier keys** (Shift, Ctrl, Alt, Super, ...) pressed alone are not keys: they used to cancel
  pending sequences like `di"` typed with Shift held.
- **The Vim "lines"**: the empty line after a final newline is not a line for Vim motions
  (`motion::last_line`).
- **Search and substitute** follow decision 0004 (`vimregex.rs` translates, `search.rs` runs
  `/ ? n N * #`, `:s`, `:&`). Choices it left open: the `/` and `?` prompts are palette kinds like
  the `:` line (no list); search is an exclusive motion, so `d/foo` works and `.` repeats it (keys
  typed into the palette are recorded); `.` does not repeat command lines (`&` does repeat). Matches
  stay highlighted (`search.match`, and `search.current` for the one at the cursor) until `:noh` or
  `search.clear`; the renderer searches only the visible lines each frame, into reused buffers.
  `'<,'>` are the first and last line of the last Visual selection. In a replacement `\n` is a
  line break like `\r` (Vim inserts NUL), and `~` stays literal in patterns and replacements.
  Options come from init.lua: `prowl.option.set("regex.smartcase", false)`.
- **`:s///c`** finds every match first, then asks per match (`y n a l q`, Esc = `q`) through its
  own keymap layer `confirm`, which takes all keys while it waits. Matches are not searched again
  after each replacement, so a pattern whose context (`^`, `\<`) a replacement changes can differ
  from Vim. All confirmed replacements are one undo step (`Group::Substitute`).

## Measurements after M2 (release build, same machine, `scripts/bench.sh`)

The bench now sends `i` first so `j` is typed in Insert mode.

| run | key->present p50 / p95 / max | frame CPU p50 / p95 / max | frame interval p50 |
|---|---|---|---|
| typing `j` every 50 ms (`KEYS=200`) | 8.78 / 13.50 / 14.61 | 0.96 / 1.67 / 4.18 | 13.35 |
| typing from idle (`KEYS=40 GAP=0.5`) | 1.73 / 2.19 / 2.35 | 1.13 / 1.58 / 4.19 | 13.30 |
| PageDown/Up in PROWL-SPEC.md (`KEY=page KEYS=60 GAP=0.25`) | 4.32 / 13.55 / 22.71 | 3.07 / 4.64 / 10.12 | 13.32 |
