# Prowl

A personal, native code editor: Rust core, GPU rendering (wgpu), Lua for configuration.
Spec: [PROWL-SPEC.md](PROWL-SPEC.md). Decisions: [docs/decisions/](docs/decisions/).

Status: M1 (basic editing). Not modal yet: that is M2.

## Build and run

```
cargo build --release
cargo test
./target/release/prowl [files...]     # or: cargo run --release -p prowl -- [files...]
```

A missing file opens empty and is created on save. With no files you get a scratch buffer,
which cannot be saved (no file-open prompt until the palette in M2).

## Keys (text buffer, M1)

| Keys | Command |
|---|---|
| arrows, Home, End, PageUp/PageDown, Ctrl+arrows, Ctrl+Home/End | cursor.* (Home toggles first non-blank / column 0) |
| the same with Shift, Ctrl+A | select.* |
| Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y | edit.undo, edit.redo (undo tree, redo follows the newest branch) |
| Ctrl+X / Ctrl+C / Ctrl+V | cut / copy / paste (no selection: whole line) |
| Enter, Tab, Backspace, Delete | newline with indent, indent to 4, delete |
| Ctrl+S | buffer.save |
| Ctrl+PageDown / Ctrl+PageUp, Ctrl+W | next / previous buffer, close buffer |
| Alt+V, Alt+S, Alt+Q | split right, split down, close window |
| Ctrl+Tab, Ctrl+Shift+Tab | focus next / previous window |
| F5 | theme.reload |
| Ctrl+Q or closing the window | quit (asks again if anything is unsaved) |

Mouse: click to place the cursor and focus a window, drag or Shift+click to select, wheel to scroll.

## Theme

Built in: [themes/dark.lua](themes/dark.lua). Copy it to `~/.config/prowl/theme.lua` (or point
`PROWL_THEME` at a file) and edit it: changes apply while Prowl runs. A file with only a few keys
works too; it layers on the built-in theme. Set `font.family` to your font, for example
`"JetBrainsMono Nerd Font"`.

## Measuring latency (Hyprland)

```
cargo build --release
scripts/bench.sh [files...]
```

Env: `KEYS`, `GAP`, `KEY=page`, `PROWL_PRESENT=fifo|mailbox|immediate`, `PROWL_FRAME_LATENCY`.
Prowl also prints its timings to stderr when it quits.

## Layout

- `crates/prowl-core`: buffer (rope, undo tree), motions, editor and command registry, keymaps, layout, theme
- `crates/prowl-render`: own wgpu text renderer
- `crates/prowl-ui`: egui chrome (status line)
- `crates/prowl-lua`: Lua 5.4; loads theme files
- `crates/prowl`: binary, winit event loop
- `themes/`: shipped themes
