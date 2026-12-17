# Prowl

A personal, native code editor: Rust core, GPU rendering (wgpu), Lua for configuration.
Spec: [PROWL-SPEC.md](PROWL-SPEC.md). Decisions: [docs/decisions/](docs/decisions/).

Status: M5 done (search and files: one picker for diagnostics, references, files, grep, recent files and buffers; a yazi-style file manager). Next: M6. Grep and the file finder need `rg`; the file manager's trash needs `gio`.

## Build and run

```
cargo build --release
cargo test
./target/release/prowl [files...]     # or: cargo run --release -p prowl -- [files...]
```

Syntax highlighting needs the tree-sitter grammars (rust c cpp css json lua nix markdown markdown_inline). Build or update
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

Prowl starts in Normal mode. Every key runs a named command; the palette (Ctrl+P) lists them all, titled for people
("Save File", "Split Window Right") with the command's own name dimmed on the right; typing
either finds it.

| Mode | Keys |
|---|---|
| Normal motions (with counts) | `h j k l`, arrows, `w b e W B E`, `0 ^ $`, Home/End, `gg G` (`5G` = line 5), `f t F T ; ,`, `{ }`, `%` (matching bracket), Ctrl+D/U (half page), Ctrl+F/B, PageUp/PageDown |
| Operators | `d c y` + motion or text object (`dw`, `c3e`, `yi(`), `dd cc yy`, `x X D C Y s S`, `r<char>`, `J`, `~` (toggle case), `p P` |
| Text objects | `iw aw iW aW`, `i" a" i' a' i` a``, `i( a( ib`, `i[ a[`, `i{ a{ iB`, `i< a<`; tree-sitter: `af if` function, `ac ic` class/struct/impl, `aa ia` argument (at or after the cursor; one covering whole lines acts on lines) |
| Registers | `"a`-`"z` (`"A` appends), `"0` last yank, `"1`-`"9` line deletes, `"-` small deletes, `"+` system clipboard, `"_` discard |
| Macros | `qa` records into `a` (`a`-`z`, `0`-`9`; `qA` appends), `q` stops (the status line shows `recording @a`), `@a` plays (`3@a`), `@@` the last one; every key is recorded, palettes and `/` included; `.` afterwards repeats the macro's last change |
| Multiple cursors | `Ctrl+N` or `gzd` keep a cursor here and go to the next match of the word (in Visual: of the selection), `gzm` a cursor at every match, `gzj`/`gzk` keep one here and go down/up, Visual `gzI`/`gzA` one at each line's start/end; then every motion, operator, Insert-mode key, `.` and `@a` runs at each cursor (one undo step); undo, `:s`, pickers and LSP act at the main cursor only; Alt+click adds a cursor there (again: removes it); `gzq` or Esc in Normal drop them. Token `cursor_extra` |
| Folds (tree-sitter) | `za` toggle, `zo` open, `zc` close (again: the enclosing one), `zO`/`zC` open/close recursively, `zR` open all, `zM` close all; `j k` step over a closed fold |
| Other Normal | `R` or Insert: Replace mode (typing overwrites, Backspace restores; Insert toggles Insert/Replace), `i a I A o O` insert (`3ix<Esc>`, `2o` repeat the typed text), `v V` visual, `u` undo, Ctrl+R redo, `.` repeat (`3.` with a new count), `zz` center the cursor line (`view.center`), `:` command line |
| Visual | motions and text objects extend; `d x Delete c s y p ~`, `o` swaps ends, `v V` switch or leave, Esc |
| Insert | Enter, `o`, `O` indent from the syntax tree (a closer typed first on a line dedents; Enter between `{}` opens the pair); in files with a language brackets and quotes pair and closers step over, Backspace in `()` takes both (no `'` pairs in Rust, none inside strings or comments); typing, arrows, Shift+arrows select, Ctrl+Z/Y undo/redo, Ctrl+X/C/V clipboard, Tab indents to 4, Esc to Normal |
| LSP (Normal) | `K` hover, `gd` definition (at a declaration: its references), `grr` references, `gri` implementation, `grt` type definition, `grn` rename, `gra` code actions (also in Visual), `[d` `]d` previous/next diagnostic; several results open a picker |
| Pickers (Normal) | `SPC e` diagnostics, `SPC f f` files, `SPC f g` grep (needs `rg`), `SPC f o` recent files, `SPC b l` buffers (a buffer another pane shows or has a tab for opens there, and that pane takes the focus). In the diagnostics and references lists: `j k` move, `e w i h` show only errors/warnings/info/hints (again: all), `Tab` buffer/project, `a` quick fix (code actions at it), Enter jump, Esc close; the others filter as you type (grep searches as you type). Mouse: click a row to open it, the filter chips, the Buffer/Project switch or a key hint to run it; the wheel moves; a click outside closes. `PROWL_KEYLOG=1` also logs what each click hit |
| File manager | `SPC .` at the current file, `SPC c w` in the working directory: parent, current and preview columns; `j k` move, `h` parent, `l`/Enter open, `g G` top/bottom, Ctrl+D/U page, `.` dotfiles, images previewed in the preview column (decoded off the UI thread, fading in), `/` search (narrows the list as you type; Enter keeps it, Esc clears it), Space marks (several entries: `y x d` act on the marked ones), `a` new (`name/` a folder), `r` rename, `d d` trash (gio), `D D` delete for good (no trash), `y`/`x` then `p` copy/move here, Esc or `q` close; mouse: click selects (again: opens), right click opens a menu of these actions, wheel moves, a click outside closes; Nerd Font icons from the first installed font matching `ui.icon_font`; layer `files` |
| Image buffers | PNG, JPEG, GIF (first frame), WebP and SVG open as images (from the command line, `:e`, pickers or the file manager), fitted to the pane: `+`/`=` and `-` zoom, `0` fit, `1` actual size, `h j k l` or arrows pan, the wheel zooms around the pointer and dragging pans (all smooth); `:` command line, `q` close, `SPC` leader keys as in Normal mode; never saved; layer `image`; token `image.bg` |
| Completion (Insert) | opens as you type a word or after `.`/`::`; Down/Up or Ctrl+N/P select, Tab, Enter or Ctrl+Y accept, Ctrl+E close, Ctrl+Space open; layer `completion` |
| Terminal | `SPC t` opens the terminal (a tab named `terminal`; the shell's title is at the right of the status line) (your login shell in Prowl's directory; the existing one if there is one), "New Terminal" in the palette starts another. Keys go to the shell, except Esc, which leaves them to Prowl (status `NORMAL`): `j k` (arrows) and Ctrl+D/U, Ctrl+F/B (PageDown/Up) scroll back, `g g`/`G` top/prompt, `p` paste, `:`, `SPC` leader and Ctrl+W window keys; `i`, `a` or Enter type again, Esc sends Esc to the shell (so Esc Esc reaches a program like vim). Ctrl+Shift+V or Shift+Insert paste (bracketed when the program asks). From a code buffer, `g s` puts the cursor's line (Visual: the selection) at the terminal's prompt without running it. Drag with the mouse to select (double click: a word, triple click: lines), Ctrl+Shift+C (or `y` after Esc) copies; a program that uses the mouse (htop, vim with `mouse=a`) gets clicks (all three buttons), drags and the wheel instead (hold Shift to select anyway). Otherwise the wheel scrolls back (in less: arrow keys); scroll and cursor glide. Programs can copy to the clipboard (OSC 52) and ask for the colors (vim's light/dark detection). Bold and italic use the font's faces. Shown in several panes, the focused one sizes it and the others show its bottom. `exit` closes the buffer; closing the buffer ends the shell. Layers `terminal`, `terminal.normal` |
| Keymap | `SPC k m` or "Show Keymap" in the palette: every key in effect for the current buffer and mode, by title with its keys; `j k` move, `/` search (titles and keys, e.g. `split` or `ctrl+w`; Enter keeps it, Esc clears it), `q`/Esc, a click outside or the window losing focus close it; layers `keymap`, `keymap.search` |
| Any mode | Ctrl+S save, Ctrl+P palette, Ctrl+O open file, Ctrl+PageDown/PageUp this pane's tabs, `SPC b d` close the tab (the buffer too when no other pane has it; Normal), drag the line between two panes to resize them, windows as in Vim: Ctrl+W then `v` split right, `s` split down, `q`/`c` close, `h j k l` (or arrows) focus that way, `w`/Ctrl+W next, `W` previous; Ctrl+Tab/Ctrl+Shift+Tab focus next/previous, Ctrl+Q quit (config and theme reload by themselves; "Reload Config and Theme" in the palette forces it), `Ctrl +`/`Ctrl -`/`Ctrl 0` code font bigger/smaller/back (the UI keeps its size); Normal: `SPC` + arrow resizes the window and enters resize mode (status `RESIZE`): arrows or `h j k l` move its dividers (gliding), `=` makes all equal, Esc or Enter leaves |

Search: `/pattern` and `?pattern` (Enter; empty reuses the last), `n N` (with counts, wrapping),
`* #` (word under the cursor), also as motions (`d/foo`) and in Visual mode. Matches stay
highlighted until `:noh`. Patterns use Vim syntax (magic, or `\v` very magic) translated to the
`regex` crate; backreferences and lookaround in patterns, `\zs`/`\ze` and `\%` items are not
supported and say so. See [decision 0004](docs/decisions/0004-vim-regex-flavour.md).

Substitute: `:[range]s/pat/rep/[gniI]` with any delimiter (`:s#a#b#`), ranges `% N . $ 'X,'Y +N -N`
(`:` from Visual mode starts with `'<,'>`), `&`/`\0` `\1`-`\9` `\r` `\t` in the replacement. With `c` (`:%s/a/b/gc`) each match asks:
`y` replace, `n` skip, `a` replace the rest, `l` replace and stop, `q`/Esc stop (layer `confirm`).
`:&` / `:s` repeat without flags, `:&&` with them, `&` in Normal mode. One `:s` is one undo step.

Command line: `:w`, `:w path` (a scratch buffer gets that file; a buffer with a file writes a copy; `:w!` overwrites), `:enew` (new empty buffer, also `buffer.new`), `:bd` (close the buffer, as `SPC b d`; `:bd!` drops unsaved changes), `:q`, `:q!`, `:wq`/`:x`, `:wq!`/`:x!` (quit even with other buffers unsaved), `:qa`, `:e path`, `:<line>`, `:theme [name]`, or any
command name (`:window.split_right`). Up/Down (Ctrl+P/N) go through the history (lines starting
with what is typed; kept across restarts), Tab/Shift+Tab complete the word from the list under the line (command names;
theme names after `:theme `, paths after `:e `/`:w `); Enter runs the line as typed. The palette
lists the commands you ran last first.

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
prowl.option.set("debug.adapter", "gdb")          -- default "lldb" (lldb-dap); what F5 and SPC d d start
prowl.option.set("cmdline.completion", false)     -- default true: the `:` line lists what Tab completes
```

Layers: `text` (all modes of a text buffer), `text.normal`, `text.visual`, `text.operator`
(after `d`/`c`/`y`), `text.motion` (Normal, Visual and after an operator), `text.insert`,
`completion` (Insert mode while the completion menu is open), `palette`, `picker` (before
`palette` in pickers that take no typing: diagnostics, references), `files` (the file manager).
Earlier layers in a mode's chain win; see [keymap.rs](crates/prowl-core/src/keymap.rs) for the defaults.

## Theme

Built in: [themes/dark.lua](themes/dark.lua) and [themes/light.lua](themes/light.lua). Switch with
`theme.set` in the palette or `:theme light`. Your own themes go in `~/.config/prowl/themes/<name>.lua`
(copy a built-in one; any token you leave out comes from the dark theme). Small tweaks go in
`~/.config/prowl/theme.lua` (or `PROWL_THEME`), which layers on whichever theme is active. All of
these apply while Prowl runs. Syntax colors are `syntax.<capture>` tokens (`syntax.keyword`,
`syntax["function.method"]`); a capture without its own token uses its parent's (`function`).
To change a language's highlight or fold query, put your own in `~/.config/prowl/queries/<lang>/`
(`highlights.scm`, `folds.scm`; start from [queries/](queries/)). `font.family` is the code font (default `"JetBrainsMono Nerd Font"`, which has ligatures; one not installed falls back to the system's monospace).
Tab bar: each pane's own tabs, every buffer shown in it with its file icon (click one to show it; on the tab under the pointer the file icon fades into a `×` that closes it, as `SPC b d` does, colors `tabbar.close` and `tabbar.close_hover`; `•` marks unsaved ones; a split starts with its pane's tabs);
`ui.tabbar_height = 0` hides it; colors `tabbar.bg`, `tabbar.text`, `tabbar.active`,
`tabbar.active_text`, `tabbar.accent` (the underline, which glides to the shown tab), `tabbar.unfocused`
(the underline in panes without focus; it fades between the two when focus moves).
Line numbers: `ui.line_numbers = "relative"` (the default: the cursor line's number, distances
elsewhere), `"absolute"` or `"off"`; colors `gutter.number` and `gutter.number_current`.
Terminal: `terminal.black` … `terminal.white` and `terminal.bright_black` … `terminal.bright_white`
(the 16 colors programs pick from; bright ones fall back to the plain ones), `terminal.fg`,
`terminal.bg`, `terminal.cursor`. A program's own RGB colors and the 256-color palette beyond the 16
come from the program; `terminal.min_contrast` (default 3, a WCAG ratio; 1 turns it off) pushes text
that close to its background toward readable, so a prompt colored for dark terminals reads in a light theme.
Markdown preview: `markdown.bg`, `markdown.text`, `markdown.heading`, `markdown.muted` (quote text),
`markdown.link`, `markdown.code` and `markdown.code_bg` (inline code and code blocks), `markdown.border`
(rules, heading underlines, table lines), `markdown.quote` (quote bars), `markdown.check` (done tasks),
`markdown.table_header`, alerts `markdown.note`, `markdown.tip`, `markdown.important`, `markdown.warning`,
`markdown.caution`; sizes `markdown.font_size`, `markdown.h1` … `markdown.h6`, `markdown.max_width` (the text column).

Build buffer: `build.bg`, `build.panel`, `build.border`, `build.key_bg` (key caps, option values),
`build.text`, `build.muted`, `build.accent` and `build.on_accent` (the active step and build system),
`build.link` (problem paths), `build.ok`, `build.warn`, `build.error`, `build.problem_bg` (an error's
line), target kinds `build.executable`, `build.library`, `build.test`.

Git buffer: `git.bg`, `git.panel`, `git.border`, `git.key_bg`, `git.text`, `git.muted`, `git.accent`,
`git.selected` (the selected row, fainter in panels without the focus, and the selected hunk), `git.popup` (the key menu), `git.staged` and `git.unstaged`
(status letters), `git.added` and `git.removed` (diff lines), `git.hash` (commit hashes).

Debugger: `debug.bg`, `debug.panel`, `debug.border`, `debug.key_bg` (buttons, key caps), `debug.text`, `debug.muted`,
`debug.accent` (the focused panel, the shown frame, the stopped line's number and bar), `debug.selected`, `debug.line` (the
stopped line's band), `debug.breakpoint` and `debug.condition` (marks), `debug.name`, `debug.value`, `debug.type` (variables),
`debug.error`, `debug.go` (Continue); `ui.breakpoint` is the gutter mark (default `●`).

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
