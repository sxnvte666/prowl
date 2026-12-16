# Prowl

A personal, native code editor: Rust core, GPU rendering (wgpu), Lua for configuration.
Spec: [PROWL-SPEC.md](PROWL-SPEC.md). Decisions: [docs/decisions/](docs/decisions/).

Status: M4 done (LSP: diagnostics, completion, go to definition, hover, rename, code actions, format on save, mouse hover and Ctrl+click). Next: M5 (search and files).

## Build and run

```
cargo build --release
cargo test
./target/release/prowl [files...]     # or: cargo run --release -p prowl -- [files...]
```

Syntax highlighting needs the tree-sitter grammars (rust c cpp css json lua nix). Build or update
them with `syntax.update_grammars` in the palette (Ctrl+P); it needs git, a C compiler and the
`tree-sitter` CLI, runs in the background and puts them in `~/.config/prowl/grammars/`. Grammars
that were already loaded are replaced after a restart.

Language servers come from the system and start when a file of their type opens: `rust-analyzer`
(with clippy), `clangd`, `lua-language-server`, `bash-language-server`, `nil`, `qmlls`. A server
that is not installed is reported once in the status line. Diagnostics show as an underline and
as text at the end of the line. Saving formats the file first when the server can (up to 1 s,
then it saves unformatted). See [decision 0006](docs/decisions/0006-m4-lsp.md).

A missing file opens empty and is created on save. With no files you get a scratch buffer.
Open files with `:e path`, Ctrl+O or `buffer.open` in the palette.

## Keys (text buffer)

Prowl starts in Normal mode. Every key runs a named command; the palette (Ctrl+P) lists them all.

| Mode | Keys |
|---|---|
| Normal motions (with counts) | `h j k l`, arrows, `w b e W B E`, `0 ^ $`, Home/End, `gg G` (`5G` = line 5), `f t F T ; ,`, `{ }`, `%` (matching bracket), Ctrl+D/U (half page), Ctrl+F/B, PageUp/PageDown |
| Operators | `d c y` + motion or text object (`dw`, `c3e`, `yi(`), `dd cc yy`, `x X D C Y s S`, `r<char>`, `J`, `~` (toggle case), `p P` |
| Text objects | `iw aw iW aW`, `i" a" i' a' i` a``, `i( a( ib`, `i[ a[`, `i{ a{ iB`, `i< a<`; tree-sitter: `af if` function, `ac ic` class/struct/impl, `aa ia` argument (at or after the cursor; one covering whole lines acts on lines) |
| Registers | `"a`-`"z` (`"A` appends), `"0` last yank, `"1`-`"9` line deletes, `"-` small deletes, `"+` system clipboard, `"_` discard |
| Folds (tree-sitter) | `za` toggle, `zo` open, `zc` close (again: the enclosing one), `zO`/`zC` open/close recursively, `zR` open all, `zM` close all; `j k` step over a closed fold |
| Other Normal | `R` or Insert: Replace mode (typing overwrites, Backspace restores; Insert toggles Insert/Replace), `i a I A o O` insert (`3ix<Esc>`, `2o` repeat the typed text), `v V` visual, `u` undo, Ctrl+R redo, `.` repeat (`3.` with a new count), `:` command line |
| Visual | motions and text objects extend; `d x Delete c s y p ~`, `o` swaps ends, `v V` switch or leave, Esc |
| Insert | Enter, `o`, `O` indent from the syntax tree (a closer typed first on a line dedents; Enter between `{}` opens the pair); in files with a language brackets and quotes pair and closers step over, Backspace in `()` takes both (no `'` pairs in Rust, none inside strings or comments); typing, arrows, Shift+arrows select, Ctrl+Z/Y undo/redo, Ctrl+X/C/V clipboard, Tab indents to 4, Esc to Normal |
| LSP (Normal) | `K` hover, `gd` definition, `gri` implementation, `grt` type definition, `grn` rename, `gra` code actions (also in Visual), `[d` `]d` previous/next diagnostic |
| Completion (Insert) | opens as you type a word or after `.`/`::`; Down/Up or Ctrl+N/P select, Tab, Enter or Ctrl+Y accept, Ctrl+E close, Ctrl+Space open; layer `completion` |
| Any mode | Ctrl+S save, Ctrl+P palette, Ctrl+O open file, Ctrl+PageDown/PageUp buffers, Ctrl+W close buffer, Alt+V/Alt+S split, Alt+Q close window, Ctrl+Tab focus, F5 reload config and theme, Ctrl+Q quit |

Search: `/pattern` and `?pattern` (Enter; empty reuses the last), `n N` (with counts, wrapping),
`* #` (word under the cursor), also as motions (`d/foo`) and in Visual mode. Matches stay
highlighted until `:noh`. Patterns use Vim syntax (magic, or `\v` very magic) translated to the
`regex` crate; backreferences and lookaround in patterns, `\zs`/`\ze` and `\%` items are not
supported and say so. See [decision 0004](docs/decisions/0004-vim-regex-flavour.md).

Substitute: `:[range]s/pat/rep/[gniI]` with any delimiter (`:s#a#b#`), ranges `% N . $ 'X,'Y +N -N`
(`:` from Visual mode starts with `'<,'>`), `&`/`\0` `\1`-`\9` `\r` `\t` in the replacement. With `c` (`:%s/a/b/gc`) each match asks:
`y` replace, `n` skip, `a` replace the rest, `l` replace and stop, `q`/Esc stop (layer `confirm`).
`:&` / `:s` repeat without flags, `:&&` with them, `&` in Normal mode. One `:s` is one undo step.

Command line: `:w`, `:q`, `:q!`, `:wq`/`:x`, `:qa`, `:e path`, `:<line>`, `:theme [name]`, or any
command name (`:window.split_right`).

Palette: type to fuzzy-filter, Up/Down or Tab/Ctrl+N/Ctrl+P to move, Enter to run, Esc to close.
In the file picker, Enter on a directory goes into it; with no match, Enter opens the typed path.

The status line shows the keys of an unfinished command (`"a2d`) left of the position.

Keyboard trouble: `PROWL_KEYLOG=1 prowl ... 2> keys.txt` logs every key event and what the editor made of it.

Mouse: click to place the cursor and focus a window, drag to select (Visual mode), wheel to scroll.
Resting the pointer on code for half a second opens its hover card there: diagnostics under the
pointer in full, then the server's documentation. The card stays while the pointer is on the word
or the card, and the wheel scrolls it; it fades in and out (`anim.popup_ms`). Holding Ctrl over
a name whose definition is elsewhere draws it as a link (not at the declaration itself) (`link` token) with a hand pointer; Ctrl+click goes
there. Click a completion item to accept it.

## Configuration: `~/.config/prowl/init.lua`

Reloaded when it changes. Key strings: `"C-s"`, `"A-v"`, `"S-tab"`, `"space"`, `"escape"`, or the
typed character (`"x"`, `"$"`); a sequence is keys separated by spaces.

```lua
prowl.keymap.set("text.normal", "space f f", "buffer.open")
prowl.keymap.set("text.insert", "C-s", "buffer.save")
prowl.keymap.del("text.normal", "s")            -- unbind
prowl.theme.set("light")                          -- startup theme
prowl.option.set("regex.ignorecase", true)        -- default false
prowl.option.set("regex.smartcase", false)        -- default true: an uppercase letter matches case
prowl.option.set("regex.flavor", "rust")          -- default "vim"; "rust" passes patterns untouched
```

Layers: `text` (all modes of a text buffer), `text.normal`, `text.visual`, `text.operator`
(after `d`/`c`/`y`), `text.motion` (Normal, Visual and after an operator), `text.insert`,
`completion` (Insert mode while the completion menu is open), `palette`.
Earlier layers in a mode's chain win; see [keymap.rs](crates/prowl-core/src/keymap.rs) for the defaults.

## Theme

Built in: [themes/dark.lua](themes/dark.lua) and [themes/light.lua](themes/light.lua). Switch with
`theme.set` in the palette or `:theme light`. Your own themes go in `~/.config/prowl/themes/<name>.lua`
(copy a built-in one; any token you leave out comes from the dark theme). Small tweaks go in
`~/.config/prowl/theme.lua` (or `PROWL_THEME`), which layers on whichever theme is active. All of
these apply while Prowl runs. Syntax colors are `syntax.<capture>` tokens (`syntax.keyword`,
`syntax["function.method"]`); a capture without its own token uses its parent's (`function`).
To change a language's highlight or fold query, put your own in `~/.config/prowl/queries/<lang>/`
(`highlights.scm`, `folds.scm`; start from [queries/](queries/)). Set `font.family` to your font, for example `"JetBrainsMono Nerd Font"`.

## Measuring latency (Hyprland)

```
cargo build --release
scripts/bench.sh [files...]
```

Env: `KEYS`, `GAP`, `KEY=page` (the bench types `i` first), `PROWL_PRESENT=fifo|mailbox|immediate`, `PROWL_FRAME_LATENCY`.
Prowl also prints its timings to stderr when it quits.

## Layout

- `crates/prowl-core`: buffer (rope, undo tree), motions and text objects, editor and command registry, modal editing, palette, keymaps, layout, theme
- `crates/prowl-render`: own wgpu text renderer
- `crates/prowl-ui`: egui chrome (status line, palette)
- `crates/prowl-lua`: Lua 5.4; loads theme files and init.lua
- `crates/prowl`: binary, winit event loop
- `themes/`: shipped themes
