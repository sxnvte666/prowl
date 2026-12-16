# 0007: M5 search and files

Date: 2026-12-16. Status: accepted (grep backend and file manager layout chosen with the owner).

- **One picker.** The palette is the picker's simplest form: a `Palette` whose rows carry a `Loc`
  (file, line, char column, severity, the dim file and `line:col` shown) is drawn after the
  design's Diagnostics artboard: a header (title, filter chips with counts, Buffer/Project switch;
  or the input for pickers that take typing), rows of severity dot, text, file and line:col, the
  selected row barred in `popup.accent`, a strip previewing the code around the selected row
  (`ui.preview_rows` lines, read from the open buffer or the file when the selection moves), key
  hints. New tokens: `popup.accent`, `popup.chip`, `popup.strip`, `popup.key`, `ui.preview_rows`.
  The plain palette (commands, themes, `:e`, `:`) is unchanged.
- **Lists:** `SPC e` diagnostics (buffer by default, `Tab` project; most severe first; `e w i h`
  filter by severity), `grr` references, several definitions/implementations/type definitions,
  `SPC f f` files, `SPC f g` grep, `SPC f o` recent files, `SPC b l` buffers. Diagnostics and
  references take no typing (`picker` keymap layer: `j k`, filters, `Tab`, `a`); the others are
  fuzzy-filtered as you type, except grep, whose input is rg's pattern.
- **Project diagnostics:** what servers publish for files that are not open is kept (`Lsp::files`)
  for the project list and the status line's error/warning counts (every file).
- **References at a declaration:** `gd` or Ctrl+click on a name at its own declaration lists its
  references (as VS Code, Zed and JetBrains do), replacing 0006's "this is the definition". The
  Ctrl-held link still lights only names with a definition elsewhere.
- **Quick fix:** `a` in the diagnostics list jumps to the diagnostic and lists its code actions
  (`gra`). The design's strip naming the first fix would need a code action request per selected
  row; the strip previews code instead.
- **Grep and files use the `rg` command** (owner's choice over ripgrep's crates: no new
  dependencies). A thread reads `rg --vimgrep` / `rg --files` (hidden files included, `.git`
  excluded, `.gitignore` respected) and sends rows in batches, waking the loop like the LSP
  threads; at most 10 000 rows. Grep reruns on every input change; dropping the picker kills rg.
  Searches run in the working directory.
- **Recent files** are kept in `$XDG_STATE_HOME/prowl/recent` (or `~/.local/state`), newest first,
  200 at most: files opened from the command line or in Prowl.
- **File manager:** yazi-style columns (owner's choice over a dirvish list), parent | current |
  preview, widths in parts from `ui.files_parent/current/preview` (yazi's 1:4:3), on `SPC .`
  (the focused file's directory, the file selected) and `SPC c w` (working directory). A card
  over the editor like the picker, its own keymap layer `files` (`j k`, `h` parent, `l`/Enter
  into a directory or open a file, `g G`, Ctrl+D/U, `.` dotfiles, Esc/`q`). Directories first,
  sorted ignoring case; coming back to a directory selects the entry last selected there. The
  preview lists a directory or shows a file's first 200 lines (a NUL in the first 8 KiB means
  binary: its size instead), read on the UI thread when the selection moves.
- **Multi-select:** Space marks the selected entry (any directory) and moves down; `y`, `x` and
  `d` act on the marked entries, else on the selected one. Esc unmarks first, then closes.
- **File operations** in the manager: `a` new (a name ending in `/` makes a directory, nested
  names make their parents), `r` rename, `d` trash (asks: `d` again), `D` delete for good, no trash (asks: `D` again), `y`/`x` then `p` copy or
  move the selected entry here (a taken name gets `_1`, `_2`; a move across file systems copies
  then removes). Deleting goes through `gio trash`, never a permanent delete: where gio refuses
  (no trash on that mount, like /tmp), the entry stays and the message says why. Buffers of moved
  or renamed files follow them (their server gets didClose, then didOpen at the new path).
- **Icons:** Nerd Font glyphs by file name or extension (`fm::icon`) in the file manager and the
  file, recent and buffer pickers, colored by `icon.<kind>` tokens (references to the base
  palette, so every theme gets them). The glyphs come from the first installed font whose name
  contains `ui.icon_font` ("Nerd Font"), added behind the chrome's fonts.
- **Syntax colors in previews:** the picker's strip and the file manager's text preview use the
  same colors as the text view: from the buffer's tree when the file is open, else from the file
  parsed whole (up to 256 KiB, on the UI thread when the selection moves). Only bigger files have
  just the previewed lines parsed, which may color code cut mid-construct a little wrong.
- **Key hints come from the keymap** (`Keymaps::hint_for`: a single key, then arrows, then
  Ctrl+key, then named keys), so rebinding shows in the hints. Read when the overlay opens.
- **File manager search:** `/` narrows the listing to names containing the typed text (smart
  case, like the pickers), the match highlighted and the header showing `/text`; Enter keeps it
  and gives the keys back, Esc (or leaving the directory) clears it. Its keys are the
  `files.search` layer.
- **Context menu:** a right click in the file manager selects the entry under the pointer and
  opens a menu of its actions (open, new, rename, copy, cut, paste, mark, search, trash, hidden)
  with their keys, at the pointer; j/k, Enter, Esc (layer `menu`), the pointer selects, a click
  runs or closes. It fades like the other overlays.
- **Mouse:** key hints, the diagnostics filter chips and the Buffer/Project switch are buttons
  (a click runs their command); a click outside an open palette or file manager closes it; a
  click on a palette or picker row opens it; in the file manager a click selects an
  entry (again: opens it), the parent column goes up, the preview opens; the wheel moves the
  selection. Clicks and hovers on an overlay do not reach the text under it.
- **Everything moves smoothly** (owner's rule): palettes, pickers and the file manager fade and
  rise in and out like the hover card (`anim.popup_ms`; the editor keeps a closed one in
  `closing`/`files_closing` until the UI has faded it), the selected row and the list scroll glide
  (`anim.cursor_ms`), a picker's height follows its rows (`anim.popup_ms`).

## Not done, not tested

- The diagnostics strip previews code rather than naming the first quick fix (`a` lists them):
  dropped, as naming it costs a code action request per selection move. The key hints show the default keys, not rebound ones.
- Tested by hand (debug build, rust-analyzer, Hyprland-injected keys): `SPC e` with Buffer and
  Project, `grr`, `SPC f f`, `SPC f g`, the file manager. File operations by unit test; trash by
  hand (gio).

## Measurements (release, `scripts/bench.sh`, `KEYS=40 GAP=0.5`, no server)

| run | key->present p50 / p95 |
|---|---|
| typing from idle | 2.65 / 4.94 (M4: 2.75 / 4.19) |
