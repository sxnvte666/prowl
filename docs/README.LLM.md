# Prowl: reference

Every key, option, token and Lua function, kept in step with the code. The friendly one is [README.md](../README.md).

A personal, native code editor: Rust core, GPU rendering (wgpu), Lua for configuration.
Spec: [PROWL-SPEC.md](../PROWL-SPEC.md). Decisions: [docs/decisions/](decisions/).

Status: M8 done (languages from init.lua, decision [0012](decisions/0012-languages.md)). Next: M9, the leftovers. Grep and the file finder need `rg`; the file manager's trash needs `gio`, its searches `fd` and `fzf`, its archives `7z`.

## Build and run

```
cargo build --release
cargo test
./target/release/prowl [files...]     # or: cargo run --release -p prowl -- [files...]
```

Options: `--version` (`-V`: version, commit, build date), `--help` (`-h`), `--bench` (below), `--` (what follows are files, also
when they start with a dash), `--wait` (`-w`) and `--new`. An unknown one ends with exit code 2.

Only one Prowl runs per display (decision [0026](decisions/0026-one-instance.md)): `prowl file` with one already open opens
the file there (in a pane with text when there is one, so a terminal keeps its pane), brings its window to the front and
returns at once; without files it only does the latter. `--wait` returns when the files are closed again, for programs that
wait for their editor: `export VISUAL="prowl --wait"`, `git config --global core.editor "prowl --wait"`. `:q`, `:q!` and `:wq` in
such a file close only the file. `--new` starts another Prowl anyway.

Syntax highlighting needs the tree-sitter grammars (Rust, C, C++, Lua and Markdown, and the languages init.lua adds). Build or update
them with `syntax.update_grammars` in the palette (Ctrl+P); it needs git, a C compiler and the
`tree-sitter` CLI, runs in the background and puts them in `~/.local/state/prowl/grammars/` (not
in the config, which can be a dotfiles repository; build them again on another machine). Grammars an older
Prowl left in `~/.config/prowl/grammars/` move there by themselves. Grammars
that were already loaded are replaced after a restart.

Language servers come from the system and start when a file of their type opens: `rust-analyzer`
(with clippy), `clangd`, `lua-language-server`, `marksman` (Markdown: links,
headings, completion in links; `grn` on a heading changes the links to it too). A server
that is not installed is reported once in the pill. Diagnostics show as an underline and
as text at the end of the line. Saving formats the file first when the server can (up to 1 s,
then it saves unformatted). See [decision 0006](decisions/0006-m4-lsp.md).

A missing file opens empty and is created on save. With no files Prowl opens its start page
(recent files, and cards for a new file, the file manager, git, a terminal, themes and init.lua).
Open files with `:e path`, `SPC f f` or `buffer.open` in the palette.

## Keys (text buffer)

Prowl starts in Normal mode. Every key runs a named command; the palette (Ctrl+P) lists them all, titled for people
("Save File", "Split Window Right") with the command's own name dimmed on the right; typing
either finds it.

| Mode | Keys |
|---|---|
| Normal motions (with counts) | `h j k l`, arrows, `w b e W B E`, `ge gE` (end of the word before), `0 ^ $`, `g_` (last non-blank), `|` (`20|` = column 20), Home/End, `gg G` (`5G` = line 5, `50%` = halfway), `+` or Enter, `-`, `_` (first non-blank of the next, previous, this line), Backspace (`h` across lines), `H M L` (top, middle, bottom of the window), `f t F T ; ,`, `{ }`, `%` (matching bracket), Ctrl+D/U (half page; with a count that many lines), Ctrl+F/B, PageUp/PageDown |
| Operators | `d c y` + motion or text object (`dw`, `c3e`, `yi(`), `dd cc yy`, `x X D C s S`, `Y` (to the line's end, as in Neovim: `edit.yank_to_line_end`; whole lines: `edit.yank_line`), `r<char>`, `J`, `~` (toggle case), `Ctrl+A` `Ctrl+X` (the number at or after the cursor up or down by the count: decimal, `0x`, `0b`; Visual: the first number of each line, `g Ctrl+A` / `g Ctrl+X` one more for each line, so a column of zeros becomes 1 2 3), `=` (reindent by the syntax tree: `==`, `=ip`, `gg=G`, Visual `=`; needs the file's grammar; a step is 4 spaces, or a tab where the file has tabs, as with Enter; strings, comments and code that does not parse stay), `gu gU g~` + motion or text object: lower, upper, other case (`gUiw`, `guu`; Visual `u U`; `op.lowercase`, `op.uppercase`, `op.toggle_case`), `p P`; `>` `<` + motion or text object move whole lines a step right or left (`>>`, `3>>`, `>3>`; Visual: the count is the steps, `2>`; a step is 4 spaces, or a tab in tab-indented lines and files; `op.indent`, `op.outdent`); `gc` + motion or text object comments whole lines out or back in (`gcc`, `3gcc`, `gcaf`, Visual `gc`; `op.comment`, layer `text.comment` while it waits): back in when all have the marker, doc comments (`///`) counting as text; the marker is the language's `comment`, else known by file name or extension |
| Text objects | `iw aw iW aW`, `ip ap` (paragraph, whole lines), `i" a" i' a' i` a``, `i( a( ib`, `i[ a[`, `i{ a{ iB`, `i< a<`; tree-sitter: `af if` function, `ac ic` class/struct/impl, `aa ia` argument (at or after the cursor; one covering whole lines acts on lines). Brackets and words take counts (`d2i(`, `d3aw`), and again in Visual they take the next one out or on (`vi(i(`); what is in braces on lines of its own is those lines: `ci{` leaves the braces where they are |
| Registers | `"a`-`"z` (`"A` appends), `"0` last yank, `"1`-`"9` line deletes, `"-` small deletes, `"+` system clipboard, `"_` discard |
| Macros | `qa` records into `a` (`a`-`z`, `0`-`9`; `qA` appends), `q` stops (the pill shows `Recording @a`), `@a` plays (`3@a`), `@@` the last one; a motion that fails (`j` on the last line, `fx` without an x) stops it, so `100@a` ends with the file; every key is recorded, palettes and `/` included; `.` afterwards repeats the macro's last change |
| Multiple cursors | `Ctrl+N` or `gzd` keep a cursor here and go to the next match of the word (in Visual: of the selection), `gzm` a cursor at every match, `gzj`/`gzk` keep one here and go down/up (`3gzj`: one on each of three lines), Visual `gzI`/`gzA` one at each line's start/end; then every motion, operator, Insert-mode key, `.` and `@a` runs at each cursor (one undo step); undo, `:s`, pickers and LSP act at the main cursor only; Alt+click adds a cursor there (again: removes it); `gzq` or Esc in Normal drop them. Token `cursor_extra` |
| Marks and jumps | `ma` marks the cursor's place (`a`-`z` in the file, `A`-`Z` over the open files; `mark.set`), `'a` goes to its line, `` `a `` to the very place, also after an operator (`d'a`) and in ranges (`:'a,'bs/x/y/`); `''` the place before the last jump, `'.` the last change, `'[` `']` the text changed or yanked last, `'<` `'>` the last selection. Ctrl+O goes back to where the cursor was before a jump (`gg G { } % H M L`, a search, a mark, `:N`, `gd`, a picker, another file), Ctrl+I or Tab forward again (`jump.back`, `jump.forward`; counts; one list for all panes, 100 places). Marks and jumps are gone with their file's tab |
| Folds (tree-sitter) | `za` toggle, `zo` open, `zc` close (again: the enclosing one), `zO`/`zC` open/close recursively, `zR` open all, `zM` close all; `j k` step over a closed fold |
| Other Normal | `R` or Insert: Replace mode (typing overwrites, Backspace restores; Insert toggles Insert/Replace), `i a I A o O` insert (`3ix<Esc>`, `2o` repeat the typed text), `v V` visual, `u` undo, Ctrl+R redo (`3u`), `.` repeat (`3.` with a new count), `zz` `zt` `zb` the cursor line to the middle, top or bottom of the window (`view.center`, `view.top`, `view.bottom`), Ctrl+E/Ctrl+Y scroll a line (`view.scroll_down`, `view.scroll_up`; counts), `:` command line |
| Moving code | Alt+Down/Up (`edit.move_lines_down`, `edit.move_lines_up`) move the cursor's line, or the selected ones, in Normal, Insert and Visual mode (a count: that many lines; a closed fold counts as one line). They go a step in or out where the syntax tree says so, the cursor stays on its text, the lines slide (`anim.cursor_ms`). `gm` (`grab.function`) grabs the function under the cursor with the comments and attributes right above it, shown selected: `j k` (arrows, counts) carry it past the item next to it, inside its `impl`, class or file only; Enter drops it, Esc puts it back. Presses in a row are one undo step. Extra cursors stay out of it. Layer `grab` |
| Wrapping | Long lines continue on the rows below (word wrap; option `text.wrap`, on by default): the wrapped rows have no line number, relative numbers count lines, `j`/`k` move by lines, `gj`/`gk` by screen rows (Normal and Visual) |
| Clear history | "Clear History" in the palette (`history.clear`) forgets the commands run, the `:` lines, the compile commands, the recent files and the projects opened. It asks twice; only `y` is a yes. What plugins keep (playtime's hours) stays |
| Projects | A project is a folder with a git repository. `SPC p o` (Open Project; also `SPC p l`) lists the ones opened before, the last one first, then "Find another folder…", which asks for a path (with none opened yet it says so above that row), `SPC p n` (Create Project) asks "initialize a git repository? y/n", a name and a path (Tab completes folders), makes the folder and runs `git init`. The open one shows in the file manager and in the full pill (Ctrl+G); the file finder, grep, the file manager, new terminals and the agent work in it. Started inside a repository, that is the project; `prowl file` asks when the file is in another one |
| Lines of code | `SPC p c` ("Count Lines of Code (cloc)", `project.count`) counts the open project's lines by language (without one: those of the repository the file is in) with `cloc`, off the UI thread: code, its share, comments, blank lines and files, the most code first, in a pane to the right with the Markdown preview's keys. Files as saved, and only those git tracks: a new file counts once it is added. Again: counts anew in the same pane; `q` closes. Needs `cloc` |
| System clipboard | Ctrl+Shift+V or Shift+Insert pastes text from other programs, in every mode, prompt and the terminal (over a Visual selection, in Normal mode after the cursor; a prompt takes the first line); Ctrl+Shift+C copies the selection, or the line. Insert mode has Ctrl+V and Ctrl+C too. `y` and `p` stay inside Prowl |
| Count | `g Ctrl+G` (Count Lines, Words and Characters in the palette): of the buffer, or of the Visual selection, in the pill |
| Visual | motions and text objects extend; `d x Delete c s y p ~`, `P` (pastes and keeps the register), `$` takes the line break, `J` joins the lines, `r<char>` replaces every character, `u U` lower and upper case, `D X C S R Y` act on whole lines, `I A` type before or after the selection, `o` swaps ends, `v V Ctrl+V` switch or leave, Esc; `gv` (Normal) selects the last selection again, also after `>` |
| Visual block | `Ctrl+V` selects a rectangle, by cells (a tab counts whole). `d x c y r ~ u U` act on it; `I` and `A` type before or after it on every line, seen while you type (`I` leaves shorter lines out, `A` fills them with spaces, `$A` types at each line's end), Esc ends it as one undo step; `D C` go on to the lines' ends, `S R J gc` take whole lines, `>` `<` move what is right of its left side, `o` and `O` go to the other corners. `p` puts a yanked block beside the text from the cursor's line down; over a block, one copied piece goes to every line. `.` acts on as many lines and cells. Extra cursors end when a block starts |
| Insert | Enter, `o`, `O` indent from the syntax tree, and the indentation goes again when nothing is typed on the line (a closer typed first on a line dedents; Enter between `{}` opens the pair); in files with a language brackets and quotes pair and closers step over, Backspace in `()` takes both (no `'` pairs in Rust, none inside strings or comments); typing, arrows, Shift+arrows select, Ctrl+Z/Y undo/redo, Ctrl+X/C/V clipboard, Tab indents to 4, Esc (or Ctrl+[) to Normal. Ctrl+Backspace deletes the word before the cursor, Ctrl+Delete to the end of the one after it (`edit.delete_word_forward`; at the line's end the break). Alt with `h j k l w b e 0 ^ $` moves as in Normal mode, still typing (`e` and `$` go after the last character; a move starts a new undo step, as the arrows do). As in Vim: Ctrl+W deletes the word before the cursor, Ctrl+U what was typed in the line (else all before the cursor), Ctrl+H a character, Ctrl+T/D move the line a step right/left, Ctrl+R and a register types what is in it (`Ctrl+R 0`), Ctrl+O runs one Normal mode command. So window keys (Ctrl+W `v` ...) need Normal mode |
| LSP (Normal) | `K` hover, `gd` definition (at a declaration: its references), `grr` references, `gri` implementation, `grt` type definition, `grn` rename, `gra` code actions (also in Visual), `[d` `]d` previous/next diagnostic, `gO` the symbols the file defines (`lsp.symbols`, "Symbols in File"; needs a language server): a picker in the file's order, indented by what they are in, with their kind and place; typing filters, Enter jumps; several results open a picker |
| Start page | Shown when Prowl starts without files (option `startup.dashboard`), by "Open Start Page" (`dashboard.open`), and when the last file closes. `j k` (arrows) move, Enter opens, `1`-`5` open that recent file (the five opened last are listed), `n` new file, `f` file manager, `p` open project, `P` create project, `g` git, `t` terminal, `T` themes, `c` init.lua (`config.open`), `/` file finder, `?` keys, `q` closes it (an empty buffer), `:`, `SPC` leader; the files and the line of keys are clickable, the wheel scrolls it in a pane too short for it. Its tab goes when the pane shows something else. Layer `dashboard` |
| Pickers (Normal) | `SPC e` diagnostics, `SPC f f` files, `SPC f g` grep (needs `rg`), `SPC f o` recent files, `SPC b l` buffers (a buffer another pane shows or has a tab for opens there, and that pane takes the focus). In the diagnostics and references lists: `j k` move, `e w i h` show only errors/warnings/info/hints (again: all), `Tab` buffer/project, `a` quick fix (code actions at it; `a quick fix` shows at the bottom right, clickable, when the server has one for the selected problem; for files that are not open it does not know), `c` goes to it and asks the agent to fix it (as `SPC a x`), Enter jump, Esc close; the others filter as you type (grep searches as you type). Files, grep, recent files, references and symbols show the code at the selected row beside the list. Mouse: click a row to open it, `1 error` or `2 hints` to show only those, `this file` for the whole project; the wheel moves; a click outside closes. `PROWL_KEYLOG=1` also logs what each click hit |
| File manager | `SPC .` at the current file, `SPC c w` in the working directory, a sheet at the bottom: parent, current and preview columns, the folder's path and how many items it has under them, with yazi's keys: `j k` move, `h` parent, `l`/`o`/Enter open, `g g`/`G` top/bottom, Ctrl+D/U half a page, Ctrl+F/B a page, `?` lists its keys, `g`, `,`, `c` and `m` show a menu of the keys that can follow (as in the git buffer), `/` find (the selection jumps to a name holding the text, `n N` go on down and up; backwards from the start: `files.find_back`, no key), `f` filter (narrows the list as you type; Enter keeps it, Esc clears it), `s` finds names under this folder by regex (`fd`), `z` fuzzily (`fd` through `fzf`), `S` text (`rg`), `Z` lists the folders `zoxide` knows (read only), `g Space` asks for a path; a file picked is selected in its folder (`S` opens it), dotfiles are searched when they are shown; `g h` home, `g c` ~/.config, `g d` ~/Downloads, `g t` the trash, `g f` a symlink's target, `H` `L` back and forward through the folders shown, `J` `K` (or the wheel over it) scroll the preview, `.` dotfiles, `M` makes it fill the window and back (`files.maximize`, kept until Prowl quits), git signs after the names (`?` untracked, `M` modified, `S` staged, `A` added, `D` deleted, `U` conflict, `!` ignored; a folder shows the strongest of its files), read on a thread, images previewed in the preview column (decoded off the UI thread, fading in), archives previewed as the tree they hold, Enter on one twice extracts it here (`files.extract` in the palette: all marked ones; several entries go in a folder named after it, a taken name gets `_1`; not ones with a password), `,` sorts: `, l` name, `, n` name with numbers by value, `, e` extension, `, s` size, `, m` modified, `, b` created, with a capital reversed, folders always first (their sizes are the files in them, counted on a thread while sizes show or sort: each appears when it is known, links are not followed and other mounted disks inside are left out), `m` shows at the right: `m s` size, `m p` permissions, `m m` modified, `m b` created, `m n` nothing (both kept until Prowl quits; what it starts with: options `files.show`, `files.sort`, `files.sort_reverse`, `files.hidden`), Space marks (several entries: `y x d` act on the marked ones), Ctrl+A marks all, Ctrl+R the others instead, `v` marks (`V` unmarks) from here to where you move, until `v` or Esc, `c c` copies the path, `c d` the folder's, `c f` the name, `c n` the name without extension, `a` new (`name/` a folder), `A` several at once (a buffer with a name on each line), `r` rename (with marked entries: all their names in a buffer; `C-c C-c` or saving lists the changes and asks, `C-c C-k` cancels; swaps work, nothing is overwritten, and after an error every name is put back; layer `files.names`), `d d` trash (gio), `D D` delete for good (no trash), `R` `git mv` (a new name, or a path from the folder shown; marked entries go into a folder together), `X X` `git rm` (git refuses untracked files and uncommitted changes), `y`/`x` then `p` copy/move here, `P` pastes over what has the name (asks: `P` again; folders are merged), `-` makes a symlink here to what was copied, `_` a relative one, Ctrl+- a hard link, `Y` forgets what was copied; copying, moving, extracting, trashing and deleting run on a thread, one after another, with progress at the bottom, and Ctrl+C stops them (a half-copied file is removed, originals stay), Esc or `q` close; mouse: click selects (again: opens), right click opens a menu of these actions, wheel moves, a click outside closes; Nerd Font icons from the first installed font matching `ui.icon_font`; layer `files`. Option `files.legacy` brings back the file manager from before yazi's keys (`g` top, `/` filters, Ctrl+D/U ten rows; layer `files.legacy`) |
| Image buffers | PNG, JPEG, GIF (first frame), WebP and SVG open as images (from the command line, `:e`, pickers or the file manager), fitted to the pane: `+`/`=` and `-` zoom, `0` fit, `1` actual size, `h j k l` or arrows pan, the wheel zooms around the pointer and dragging pans (all smooth); `:` command line, `q` close, `SPC` leader keys as in Normal mode; never saved; layer `image`; token `image.bg` |
| Completion (Insert) | opens as you type a word or after `.`/`::` (language server), and in a path starting with `/`, `~/`, `./` or `../` (`./`: from the file's folder), in any file; Down/Up, Ctrl+J/K or Ctrl+N/P select, Tab, Enter or Ctrl+Y accept, Ctrl+E close, Ctrl+Space open; it stays under the start of the word, on one side of the line while you type; it fades in and out and its selection glides (`anim`); layer `completion` |
| Placeholders (Insert) | accepting a function puts in the whole call, its parameters underlined (`snippet` token) and the first one selected: typing replaces it, Tab goes to the next (`snippet.next`), Shift+Tab back (`snippet.prev`), Tab after the last one leaves the call, Esc ends it; moving the cursor away does not. With the completion menu open Tab accepts, or goes on when the whole word is typed. Also the server's other snippets (`for`); layer `snippet` |
| Compile | `SPC c c` (`compile.run`) asks for the command, the file type's from `prowl.cc.set` filled in with this file's names (`clang++ -Wall -O0 -g main.cpp -o ./main`; empty for a type without one): Enter saves the file and runs it in its folder, in a terminal pane below; when the command builds `./main` (also `-o main`) and succeeds, the program runs after it; add `&& ./main one two` to give it arguments. An edited command is kept for that file type until Prowl quits, the file's name and the program's replaced for other files; emptied, init.lua's is back. Up and Down (Ctrl+P/N) go through init.lua's command and those typed before for that file type, also in earlier sessions, and back to what you were typing (`~/.local/state/prowl/compile`). `SPC c r` ("Recompile", `compile.again`) runs it without asking. In the pane `i` types to the program, Ctrl+C stops it |
| Markdown preview | `SPC m p` (Markdown Preview in the palette) on a `.md` file opens it rendered in a pane to the right, fading in, or closes it (also from the preview, or `q` there). Rendered as on GitHub: headings, bold, italic, strikethrough, inline code, links, lists, task lists, quotes, the five alerts (`> [!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, `[!WARNING]`, `[!CAUTION]`) with their icons and colors, tables, rules, local images (decoded off the UI thread; web images show their alt text), the HTML READMEs use (`<h1>`…`<h6>`, `<p>`/`<div>` with `align="center"`, `<b>`, `<i>`, `<s>`, `<code>`, `<kbd>`, `<a href>`, `<br>`, `<img src alt width>`, `<sub>`, `<sup>`, `<details>`/`<summary>` (closed unless `open`; a click on the summary, or `Tab` in the preview / `SPC m d` in the source with the cursor in it, opens or closes it), images in table cells, tables inside a centered `<div>`; comments and other tags hidden), footnotes (`[^1]`: numbered, the number scrolls to the note), emoji in color (from the first installed font matching `ui.emoji_font`, default `"Color Emoji"`), code blocks in syntax colors (for languages Prowl has a grammar for; long lines wrap). It updates as you type and scrolls so the block under the source's cursor stays in view. Keys: `j k` (arrows) scroll, Ctrl+D/U half a page, Ctrl+F/B (PageDown/Up) a page, `g g`/`G` (Home/End) top/bottom, `/` `?` search (Vim patterns, `n` `N` go on and wrap, the pill counts; opens the `<details>` a match is in; `:noh` stops highlighting; also in docs and help), `:`, `SPC` leader; the wheel scrolls (all smooth). A click on a link opens it: a web address in the browser (`xdg-open`), `#heading` scrolls there, a file opens in Prowl. Text can be selected and copied, not edited (also in docs and help): drag with the mouse (Shift+click grows it), or `v`/`V` (`markdown.select`, `markdown.select_lines`) from the search's match or the last click when it is in view, else from the top of the view; then Vim's motions, counts and text objects (`iw`, `i"`), `o`, `y` copies to the register (`"+y` or Ctrl+Shift+C to the system clipboard), Esc cancels. A paragraph is one line to `j` and `V`; blocks are copied with a blank line between them, code as it is written (tabs too), table cells with tabs between, without bullets and numbers. Closing fades it out. Never saved; layer `markdown`, while selecting `markdown.visual` and `text.motion` |
| Build | `SPC c b` (Open Build Buffer) opens the Meson or CMake project around the current file (the outermost directory with `meson.build`, else `CMakeLists.txt`). Meson build directory: one already configured in the project's root, whatever its name: the one picked last, else the one `.clangd` names (`CompilationDatabase`), else the last configured. With none, `c` asks for a name first (empty: `build`). `d` (or a click on the line at the top) lists them with compiler and build type, Enter switches and remembers it for the project (`~/.local/state/prowl/builds`; "Clear History" leaves it); the last row, "New configuration…", asks for a name and configures another one. CMake always uses `build/`. Keys: `c` configure (again: reconfigure), `b` build, `t` test, `r` build and run the first executable that is not a test, `x` clean, Ctrl+C stop. Targets, options and tests (green passed, red failed) on the left; the step's output on the right with its status, progress, error and warning counts and time. Compiler errors and warnings are marked: `n`/`p` step through them, Enter or a click on the path opens the source there. Any other text file or image the output names (a test log, a failed test's `test.cpp:42`, `meson.build:61`) is a link too: a click opens it, at its line. A note says when the build file changed since configuring. `e` (Config) opens `meson.build` or `CMakeLists.txt`; with both in the project, `s` switches between Meson and CMake. The pill shows how many errors or warnings there are and the keys used most, clickable; `?` lists all of them. The line at the top left names the project, build system, compiler, build directory, standard and build type. Long output lines wrap. `j k`, Ctrl+D/U, `g g`/`G` and the wheel scroll the output (it follows new output while at the bottom). Never saved; layer `build` |
| Git | `SPC l g` (Git Status) opens the repository around the current file, else around the working directory; "Git Status: Other Repository" (`git.status_other`, no key), or being outside a repository, asks for a path first (starting beside the current repository: folders complete as in Ctrl+O, Enter goes into a folder or opens it when it is a repository, `./` opens the one typed so far): branch and upstream, changed files (index and worktree letters), branches, stashes and commits on the left (branches, stashes and submodules folded to a line with their number, unfolding when entered), the selected item's diff on the right (a file's changes, a branch's log, a stash's or commit's patch). `h l` (arrows) move between the panels, `j k` (or a click, which also focuses the panel) select, `s`/`u` stage/unstage the file, `S`/`U` all, Enter opens the file (on a branch: checks it out), `r` refresh (also whenever the buffer is shown), Ctrl+D/U, Ctrl+E/Y and the wheel scroll the diff. Hunks: `n`/`p` pick one (a band behind it), `d` menu: `s` stage, `u` unstage, `r` throw away (asks: `d r` again), `t` show the file's staged side instead of the unstaged one. Single lines: `v` starts a line selection in the hunk, `j k` move its end, the `d` keys then act on those lines only, Esc ends it. The pill shows the keys used most, clickable; `?` lists all of them. A prefix key shows its menu (Esc closes it): `c` commit: `c` commit, `a` amend, `w` reword, `e` extend (amend, keep the message), `f` fixup and `s` squash of the commit selected in Commits, `F` instant fixup (fixup, then folded in by an autosquash rebase). `b` branch: `b` check out the selected, `c` new (a name prompt; switches to it), `d` delete (`git branch -d`), `D` delete even unmerged (asks). `R` rebase: `i` interactively from the commit selected in Commits (the todo opens as a text buffer: change `pick` to `drop`, `fixup`, ..., move lines; `C-c C-c` runs it, `C-c C-k` aborts), `b` onto the selected branch, `u` onto the upstream, and while one is stopped (the status panel says so) `c` continue, `s` skip, `a` abort; uncommitted changes are stashed and put back (`--autostash`). `z` stash: `z` stash, `p` pop, `a` apply, `d` drop (asks) the selected. `P` push: `p` push, `u` push and set the upstream (first remote); without a remote either asks for a URL, adds it as `origin` when it answers, and pushes there with the upstream set. `F` pull: `p` pull, `f` fetch all. A Submodules panel (between Stash and Commits) shows when there are any: the commit each is on and how it stands to the recorded one (up to date, not downloaded, other commit, changed), on the right its commits since and changed files, or its log; Enter opens its own git buffer. `m` submodule: `a` add (asks for the URL, then the folder), `u` update the selected one to the recorded commit (downloads it when needed), `U` all of them and those inside, `l` move it to the latest commit of its remote, `s` sync its URL from `.gitmodules`, `k` remove (asks; refuses while it has changes that are not committed; its history stays in `.git/modules`, and adding the same URL there again takes it up). Push, pull, fetch and submodule downloads run off the UI thread (the status panel shows them running). Commit, amend and reword open `COMMIT_EDITMSG` as a text buffer, as magit does (Insert mode when empty; the old message for amend/reword; `#` lines list what goes in and are left out): `C-c C-c` commits, `C-c C-k` aborts, both go back to the git buffer. Never saved; `o` opens the selected file, branch or commit on the remote's website (GitHub, GitLab, Gitea; `xdg-open`). In code buffers: a bar in the gutter on lines added or changed since the index and a mark below removed ones (from the saved file: they move on save), `SPC l s` stages the hunk at the cursor, `SPC l r` throws it away (asks), `SPC l b` shows the cursor line's blame after it (toggle), "Git: Open on Remote" opens the file at the cursor's line; file manager entries are colored by git state (modified, staged, untracked; ignored greyed out). Layers `git`, `git.message` |
| Help | `SPC f h` (Help in the palette, `help.open`) opens `docs/HELP.md`, built into Prowl: the default keys by what you want to do, in a pane to the right with the Markdown preview's keys (layer `markdown`); again: goes to the one open; `q` closes. A test checks every key it shows against the default keymap, so update it when a key changes |
| Man pages | `SPC f m` ("Man Page", `man.open`) lists every page of the man path as `printf(3)`, with what its section holds on the right (User Commands, System Calls, Library Functions, ...); typing filters, Enter opens it. `SPC f M` (`man.open_word`) and `:Man printf` open the page of that name, or list them when there are several (`printf(1)` and `printf(3)`); `:Man 3 printf` or `:Man printf(3)` opens that one. The page is rendered in a pane on the right, with the Markdown preview's keys, colors and selection (`v` … `y` or a drag, then `p` in the code): bold, italic, tables, code (C in sections 2 and 3, Perl in 3pm). References like `feature_test_macros(7)` are links: a click opens one there, and so does Enter on the one the search (`/`) is at or the selection ends in; Backspace goes back to where you were, `q` closes. Layer `man`, then `markdown`. Needs `man` and `mandoc`; without `mandoc`, and for the few pages it cannot show whole (they include another page), it is `man`'s plain text in a text buffer, where all Vim keys work and Enter follows the reference under the cursor |
| Docs | Offline, from devdocs.io; none come with Prowl. "Download Docs (DevDocs)" (`docs.download`) lists every set with its size: Enter downloads one (again: its newest version; needs `curl`), "Remove Downloaded Docs" (`docs.remove`) deletes one. `SPC f d` (`docs.open`) searches the downloaded ones (with none it opens the list to download from), `SPC f D` (`docs.open_word`) for the word under the cursor; the buffer's language comes first. The page opens in a pane to the right, with the Markdown preview's keys and colors (layer `markdown`): links follow on click, Backspace goes back (`docs.back`), `q` closes. Kept in `~/.local/state/prowl/docs/` |
| Debugger | A DAP client: `lldb-dap` (C, C++, Rust) or GDB's own (`gdb -i dap`). F9 or `SPC d b` toggles a breakpoint on the cursor line (a red mark in the gutter; works without a session), `SPC d c` sets its condition (yellow mark), `SPC d B` removes them all. F5 (or `SPC d d`) starts the adapter set by `debug.adapter` (lldb by default, see Configuration; `SPC d g` starts GDB once): it asks for `program args` (the last one, else a guess: `target/debug/<dir>` or `build/<dir>` of the working directory) and starts: a side pane opens left of the code and a console under it, fading in. When the program stops, the code pane goes to the line (a band and the number in the accent) and the pill shows the state and buttons (continue, over, into, out, restart, stop) and the side pane the program and its thread, the call stack, the variables (the first scope open, globals and registers folded), watches and breakpoints. From anywhere: F5 continue, F10 step over, F11 into, Shift+F11 out, F6 pause, Shift+F5 (`SPC d q`) stop (again: kill the adapter), Ctrl+Shift+F5 (`SPC d r`) restart, `SPC d e` evaluate in the console (the adapter's own: `p expr` works in both), `SPC d w` add a watch, `SPC d p` hide or show the panes. Side pane: `Tab`/`S-Tab` or `h l` panels, `j k` (or a click) rows, Enter: show a frame (its line, variables and watches), open or close a variable, go to a breakpoint; `x` removes a watch or breakpoint, `a` watch, `e` evaluate, `c n s o` continue, over, into, out, `q` hides the panes, `?` lists the keys (in the console too). Console: program output, adapter notes, evaluations; `e`/`i` evaluate, `j k`, Ctrl+D/U and the wheel scroll, `G` follows. Layers `debug`, `debug.console` |
| Claude Code / Codex | `SPC a c` toggles the agent's pane on the right; with none running, a palette picks one: Claude Code or Codex, new, resume a session or continue the last one (run in the git repository around the current file). It is the agent's own TUI in a terminal (keys as in the terminal below). `SPC a f` focuses it, `SPC a s` puts the cursor's line (Visual: the selection) at its prompt as `path:lines` and a fenced block, `SPC a b` puts `@path` of this buffer there, `SPC a x` (`ai.fix`) the problem at the cursor, else the line's first: "Fix this error: …", its place and its lines, all without sending; `SPC a m` runs `/model` (with an empty prompt). Hiding the pane keeps the agent running; when it exits, its pane closes. Open files the agent (or anything in a terminal, or git) changes reload by themselves; a buffer with unsaved changes keeps them and the message says so |
| Terminal | `SPC t` opens the terminal (a tab named `terminal`; the shell's title is in the full pill, a long one cut at its start) (your login shell in Prowl's directory; the existing one if there is one, never the compile pane), "New Terminal" in the palette starts another. Keys go to the shell, except Esc, which leaves them to Prowl: `j k` (arrows) and Ctrl+D/U, Ctrl+F/B (PageDown/Up) scroll back, `g g`/`G` top/prompt, `y` copy the selection, `p` paste the last yank (from any buffer; the clipboard when nothing is yanked yet), `:`, `SPC` leader and Ctrl+W window keys; `i`, `a` or Enter type again, Esc sends Esc to the shell (so Esc Esc reaches a program like vim). Ctrl+Shift+V or Shift+Insert paste (bracketed when the program asks). From a code buffer, `g s` puts the cursor's line (Visual: the selection) at the terminal's prompt without running it. Drag with the mouse to select (double click: a word, triple click: lines), Ctrl+Shift+C (or `y` after Esc) copies; a program that uses the mouse (htop, vim with `mouse=a`) gets clicks (all three buttons), drags and the wheel instead (hold Shift to select anyway). Otherwise the wheel scrolls back (in less: arrow keys); scroll and cursor glide. Programs can copy to the clipboard (OSC 52) and ask for the colors (vim's light/dark detection). Bold and italic use the font's faces. Shown in several panes, the focused one sizes it and the others show its bottom. `exit` closes the buffer; closing the buffer ends the shell. Layers `terminal`, `terminal.normal` |
| Keymap | `SPC k m` or "Show Keymap" in the palette: every key in effect for the current buffer and mode, by title with its keys; `j k` move, `/` search (titles and keys, e.g. `split` or `ctrl+w`; Enter keeps it, Esc clears it), `q`/Esc, a click outside or the window losing focus close it (the keys are at its bottom and can be clicked); layers `keymap`, `keymap.search` |
| Any mode | Ctrl+S save, Ctrl+P palette, Ctrl+O open file (not in Normal mode: jump back), Ctrl+Tab/Ctrl+Shift+Tab (or Ctrl+PageDown/PageUp) this pane's next/previous tab (Ctrl+Tab also while typing in a terminal), `SPC b d` close the tab (the buffer too when no other pane has it; Normal), drag the line between two panes to resize them, windows as in Vim: Ctrl+W then `v` split right, `s` split down, `q`/`c` close, `m` maximize the focused one (`window.maximize`; again, or focusing, opening, closing or resizing a window: all back as they were), `h j k l` (or arrows) focus that way, `w`/Ctrl+W next, `W` previous; Ctrl+Q quit (config and theme reload by themselves; "Reload Config and Theme" in the palette forces it), `Ctrl +`/`Ctrl -`/`Ctrl 0` code font bigger/smaller/back, as Ctrl+wheel does over any pane but an image (the UI keeps its size); Normal: `SPC` + arrow resizes the window and enters resize mode (status `RESIZE`): arrows or `h j k l` move its dividers (gliding), `=` makes all equal, Esc or Enter leaves |

Search: `/pattern` and `?pattern` (matches show as you type, the view goes to the first; Enter goes
there, Esc back; empty reuses the last), `n N` (with counts, wrapping),
`* #` (word under the cursor), also as motions (`d/foo`) and in Visual mode. Matches stay
highlighted until `:noh`. Patterns use Vim syntax (magic, or `\v` very magic) translated to the
`regex` crate; backreferences and lookaround in patterns, `\zs`/`\ze` and `\%` items are not
supported and say so. See [decision 0004](decisions/0004-vim-regex-flavour.md).

Substitute: `:[range]s/pat/rep/[gniI]` with any delimiter (`:s#a#b#`), ranges `% N . $ 'X,'Y +N -N` (`'X`: any mark)
(`:` from Visual mode starts with `'<,'>`), `&`/`\0` `\1`-`\9` `\r` `\t` in the replacement. With `c` (`:%s/a/b/gc`) each match asks:
`y` replace, `n` skip, `a` replace the rest, `l` replace and stop, `q`/Esc stop (layer `confirm`).
`:&` / `:s` repeat without flags, `:&&` with them, `&` in Normal mode. One `:s` is one undo step.

Lines (`:[range]…`, the cursor's line when left out; full names and Vim's short forms): `:d [x] [count]`, `:y [x] [count]` (register `x`),
`:m {line}` move and `:t {line}` / `:co` copy below that line (`:m0` to the top, `:m$`, `:m+1`, `:t.`), `:j` join, `:>` `:<` (`:>>` two steps),
`:pu [x]` a register on lines of its own below (`:pu!` above), `:sort[!] [n][i][u]` (whole buffer by default; `!` reversed, `n` by the first
number, `i` ignoring case, `u` each once). `:g/pat/cmd` runs any `:` command at each matching line, `:v/pat/cmd` or `:g!` at the others
(`:g/TODO/d`, `:g/^use/normal A;`; without a command it counts them), `:[range]normal keys` presses keys on each line (they end in Normal
mode by themselves). Each is one undo step. No `|` between commands, no `/pat/` as a range.

Command line: `:w`, `:w path` (a scratch buffer gets that file; a buffer with a file writes a copy; `:w!` overwrites), `:enew` (new empty buffer, also `buffer.new`), `:bd` (close the buffer, as `SPC b d`; `:bd!` drops unsaved changes), `:q`, `:q!`, `:wq`/`:x`, `:wq!`/`:x!` (quit even with other buffers unsaved), `:qa`, `:e path`, `:<line>`, `:theme [name]`, or any
command name (`:window.split_right`). Up/Down (Ctrl+P/N) go through the history (lines starting
with what is typed; kept across restarts), Tab/Shift+Tab complete the word from the list over the line (command names;
theme names after `:theme `, paths after `:e `/`:w `); Enter runs the line as typed. The palette
lists the commands you ran last first.

Palette: type at the bottom to fuzzy-filter, the best match is the row just above. Up/Down (Ctrl+P/Ctrl+N) move up and down
on screen, Enter runs, Esc closes. A command shows its keys, the selected one its name for keymaps and Lua under the list.
Every palette and picker works this way; the keymap, a file's symbols and what a rename will do start at the top. When the selected row
starts with what is typed, the rest of it shows dimmed after the caret (`Open co` + `nfig (init.lua)`, `~/dev/pr` + `owl/`),
also on the `:` line: Tab takes it (`palette.complete`), typing on ignores it. With nothing to take, Tab moves to the next best row.
In every prompt Ctrl+Backspace (or Alt+Backspace, Alt+Delete, as in Emacs) deletes the word before the caret, Ctrl+Delete the one after it.
In the file picker, Enter on a directory goes into it; with no match, Enter opens the typed path.

There is no status bar. What there is to say rises at the bottom as a pill and goes again; a short
handle marks its place (in the error color while the project has errors). It shows a message (longer
ones stay longer), a new mode for `anim.status_ms` (option `status.autohide`), the keys of an
unfinished command (`"a2d`) after a moment, `Recording @a`, a running build with its progress, and a
debug session with its buttons (continue or pause, over, into, out, restart, stop). Ctrl+G
(`status.show`, "Show Status") until the next key, or the mouse at the bottom edge, shows everything:
mode, file, position, errors and warnings, project, plugins' texts, which buffer of how many. `:`, `/`
and `?` are typed in the pill, with a count of the matches (`2 of 9`; for `:s`, `9 matches`) and the
rows above the text, the best one nearest. A key menu (git, file manager) takes its place. The pill
moves up when the text cursor is where it would be.

Keyboard trouble: `PROWL_KEYLOG=1 prowl ... 2> keys.txt` logs every key event and what the editor made of it.

Mouse: click to place the cursor and focus a window, drag to select (Visual mode), wheel to scroll
(a scroll bar shows meanwhile, and when the pointer reaches the pane's right edge: drag it, or click beside it to jump; theme: `scrollbar`, `ui.scrollbar_width`, 0 for none, `ui.scrollbar_opacity`, `anim.scrollbar_ms`).
Resting the pointer on code for half a second opens its hover card there: diagnostics under the
pointer in full, then the server's documentation. The card stays while the pointer is on the word
or the card, and the wheel scrolls it. When the problem has a quick fix the card's foot says so,
with the key (`gra`); a click on that lists them (`hover.quick_fix`). It fades in and out (`anim.popup_ms`). Holding Ctrl over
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
prowl.cc.set("cpp", "clang++", "-Wall -O0 -g")    -- what SPC c c starts from on a .cpp: compile, then run; or a whole command with {file} and {out}
prowl.option.set("regex.ignorecase", true)        -- default false
prowl.option.set("regex.smartcase", false)        -- default true: an uppercase letter matches case
prowl.option.set("regex.flavor", "rust")          -- default "vim"; "rust" passes patterns untouched
prowl.option.set("debug.adapter", "gdb")          -- default "lldb" (lldb-dap); what F5 and SPC d d start
prowl.option.set("build.env", "CXX=clang++")      -- default "": variables for the first configure in the build buffer (Meson and CMake; a configured directory keeps its compiler); several: "CC=clang CXX='ccache clang++'"
prowl.option.set("cmdline.completion", false)     -- default true: the `:` line lists what Tab completes
prowl.option.set("text.wrap", false)              -- default true: long lines continue on the next rows
prowl.option.set("files.legacy", true)            -- default false: the file manager with its keys and look from before yazi's
prowl.option.set("files.show", "size")            -- default "none"; also "permissions", "modified", "created": what the file manager shows of each entry
prowl.option.set("files.sort", "modified")        -- default "name"; also "natural" (a2 before a10), "extension", "size", "created"
prowl.option.set("files.sort_reverse", true)      -- default false
prowl.option.set("files.hidden", true)            -- default false: the file manager opens with dotfiles shown
prowl.option.set("startup.dashboard", false)      -- default true: the start page when started without files; false: an empty buffer
prowl.option.set("status.autohide", false)        -- default true: a new mode (Insert, Visual) shows in the pill and hides after a while; false: it stays with the mode
prowl.option.set("text.colors", false)            -- default true: #rrggbb, rgba(…) shown on their own color
```

In a Lua file the completion menu lists the functions after `prowl.`, and what an argument can be, as soon as its quote is typed: option
names (with what each takes and its default) and then that option's values, also without a quote
(`true`, `"rust"`); commands with their titles, a plugin's too; key layers; the keys bound in a layer
for `keymap.del`; events, themes, languages, and file extensions for `cc.set`. Accepting a function puts in the call with its arguments (those that may be
left out only show in the menu): Tab goes through them, and each one with known values opens its list. In
`language.set`'s table the field names complete from their first letter. No language server needed.

`prowl.language.set` adds a language, or changes a built-in one (Rust, C, C++, Lua, Markdown):

```lua
prowl.language.set("python", {
  ext     = { "py", "pyi" },
  grammar = "tree-sitter/tree-sitter-python",   -- on GitHub; owner/repo/folder when it holds several
  commit  = "26855eabccb19c6abf499fbc5b8dc7cc9ab8bc64",
  server  = "pyright-langserver --stdio",       -- installed by you; false: none
  root    = { "pyproject.toml", ".git" },       -- marks the project's folder; default { ".git" }
})
prowl.language.set("cpp", { server = "clangd --background-index" })   -- the rest stays built in
```

`files = { ".zshrc", "Makefile" }` lists whole file names, for files without an extension; they win over
extensions. Three more fields: `comment`, what `gc` puts before a line (`"//"`) or around it (`"/* */"`; left out: known for common file types), `id`, the language id the server expects (default: the name), and `options`, its
initializationOptions. A field given replaces the built-in one whole. The name is the grammar's own
(`c_sharp`). After adding a grammar, run Update Tree-sitter Grammars in the palette. Its queries come from
`~/.config/prowl/queries/<name>/` (`highlights.scm`, `folds.scm`, `indents.scm`, `textobjects.scm`), else from the
grammar's repository.

Export Config in the palette (`config.export`) writes the configuration in effect, every option, key
and default included, as Lua into a scratch buffer: `:w ~/.config/prowl/init.lua` saves it (`:w!` over an
existing file). Export Keymap, Export Options and Export Compile Commands give one part; Export Theme
gives the active theme, `theme.lua` included, as a theme file for `~/.config/prowl/themes/`.

Layers: `text` (all modes of a text buffer), `text.normal`, `text.visual`, `text.operator`
(after `d`/`c`/`y`), `text.motion` (Normal, Visual and after an operator), `text.insert`,
`completion` (Insert mode while the completion menu is open), `snippet` (Insert mode while a call's parameters are filled in), `palette`, `picker` (before
`palette` in pickers that take no typing: diagnostics, references), `files` (the file manager; `files.legacy` instead with that option),
`dashboard` (the start page).
Earlier layers in a mode's chain win; see [keymap.rs](../crates/prowl-core/src/keymap.rs) for the defaults.

## Plugins

A plugin is a Lua file. Yours go in `~/.config/prowl/plugins/<name>.lua`: read when Prowl starts, and
again when saved, nothing to build. [doctor](../plugins/doctor.lua) (the psychotherapist, `doctor.open`) and
[playtime](../plugins/playtime.lua) (hours on record: `playtime.report`, `playtime.show`, `playtime.forget`)
are built in; a file of yours with the same name replaces one. "Plugins" in the palette (`plugin.list`)
lists them all, Enter switches one on or off, and Prowl remembers it.

```lua
-- Word of the day            (the first line is what the plugin list shows)
prowl.command.set("hello.say", function() prowl.message.show("hello") end)
prowl.keymap.set("text.normal", "space h", "hello.say")
```

| Function | |
|---|---|
| `prowl.command.set(name, fn)` | a new command, `<domain>.<action>`, for the palette, `:` and keys |
| `prowl.command.run(name)` | runs any command (a script's own after the function that asked returns) |
| `prowl.event.on(name, fn)` | `fn` after `buffer.open`, `buffer.save`, or before `editor.quit` (also when the plugin is switched off) |
| `prowl.timer.every(seconds, fn)` | `fn` again and again |
| `prowl.buffer.new(name, text)` | a new scratch buffer; keys set in the layer `name` work in it, in every mode |
| `prowl.buffer.open(path)` | opens a file |
| `prowl.buffer.path()` `.text()` `.append(text)` | of the buffer shown: its file (or nil), its text, text added at the end |
| `prowl.palette.open(name, items, fn)` | a list; `fn(item, i)` gets the row picked |
| `prowl.status.set(name, text)` | text at the right of the full pill (Ctrl+G); nil takes it away |
| `prowl.message.show(text)` | a message, until the next command |
| `prowl.store.set(name, value)` `.get(name)` | keeps text, numbers, booleans and tables of them between sessions |
| `prowl.editor.idle()` `.focused()` | seconds since the last key, click or wheel; whether the window has the focus |

The functions above this section (`prowl.keymap.set`, `prowl.option.set`, `prowl.cc.set`, `prowl.language.set`) work in plugins too,
while the file loads; `prowl.theme.set` is init.lua's. init.lua can use everything here, the ones that act on
the editor inside a command, event or timer. A plugin that fails says so in the pill; one that
runs longer than 2 seconds at once is stopped. Plugins are programs with access to your files: only use ones you trust.

## Theme

Built in: [themes/dark.lua](../themes/dark.lua), [themes/dark-legacy.lua](../themes/dark-legacy.lua) (the old dark colors) and [themes/light.lua](../themes/light.lua). Switch with
`theme.set` in the palette or `:theme light`. Your own themes go in `~/.config/prowl/themes/<name>.lua`
(copy a built-in one; any token you leave out comes from the dark theme). Small tweaks go in
`~/.config/prowl/theme.lua` (or `PROWL_THEME`), which layers on whichever theme is active. All of
these apply while Prowl runs. Syntax colors are `syntax.<capture>` tokens (`syntax.keyword`,
`syntax["function.method"]`); a capture without its own token uses its parent's (`function`).
To change a language's highlight or fold query, put your own in `~/.config/prowl/queries/<lang>/`
(`highlights.scm`, `folds.scm`; start from [queries/](../queries/)). `font.family` is the code font (default `"JetBrainsMono Nerd Font"`, which has ligatures; one not installed falls back to the system's monospace).
Tab bar: over a pane with more than one tab (it slides in and out), each pane's own tabs, a buffer with its file icon each, the first over the text it names (click one to show it; a split starts with its pane's tabs). The shown one is on a pill that glides to it, a thin line stands between two that rest, a dot after the name marks unsaved changes, and the one under the pointer shows a `×` that closes it, as `SPC b d` does. Two files of one name show the folder that tells them apart (`prowl-ui/lib.rs`). Tabs that do not fit are behind "6 more" at the end, which opens the list of buffers (`SPC b l`); the shown one is always in view. `ui.tabbar_height = 0` hides the bar; colors `tabbar.bg`, `tabbar.text`, `tabbar.active` (the pill), `tabbar.active_text`, `tabbar.hover` (the tab under the pointer), `tabbar.accent` (the dot), `tabbar.close` and `tabbar.close_hover` (the `×` and the circle behind it).

Splits: the panes without the focus are dimmed to `ui.inactive_opacity` (0.6; 1 turns it off), but not a Markdown preview beside its source, nor the debugger's panes and the code. The lines between panes and under tabs fade out at their end (`split.border`).
Line numbers: `ui.line_numbers = "relative"` (the default: the cursor line's number, distances
elsewhere), `"absolute"` or `"off"`; colors `gutter.number` and `gutter.number_current`; git marks
`gutter.diff.add`, `gutter.diff.change`, `gutter.diff.delete`.
Palettes are `ui.popup_width` (640) wide and show `ui.popup_rows` (12) rows; the file manager and the pickers with a
preview `ui.files_width` (1120) and `ui.files_rows` (14); its columns are `ui.files_parent`, `ui.files_current` and
`ui.files_preview` (3, 7, 10: parts of the width).
What floats (palette, popups, file manager) is a sheet: `ui.sheet_radius` (18), its selected row
`ui.row_radius` (10), a soft shadow of `popup.shadow` with `ui.shadow_size` (blur, 40),
`ui.shadow_y` (14) and `ui.shadow_opacity` (0.45; 0: none). It rises in for `anim.popup_ms` (160)
and sinks out for `anim.popup_out_ms` (240). The pill: `ui.pill_height` (36), `statusline.handle`,
`statusline.mode.*` (its dot: `normal`, `insert`, `visual`, `command`, `replace`), and `anim.status_ms`
(1600), how long a message or a new mode stays.
Start page: `dashboard.bg`, `dashboard.border` (hairlines), `dashboard.text`, `dashboard.muted`, `dashboard.selected`,
`dashboard.max_width` (560), `dashboard.icon_size` (64), `dashboard.title_size` (34).
Corners: `ui.radius` (default 6) for small things (swatches, inline code, check boxes); `ui.rounded = false` makes
every corner square, the gutter's git marks included.
Terminal: `terminal.black` … `terminal.white` and `terminal.bright_black` … `terminal.bright_white`
(the 16 colors programs pick from; bright ones fall back to the plain ones), `terminal.fg`,
`terminal.bg`, `terminal.cursor`. A program's own RGB colors and the 256-color palette beyond the 16
come from the program; `terminal.min_contrast` (default 3, a WCAG ratio; 1 turns it off) pushes text
that close to its background toward readable, so a prompt colored for dark terminals reads in a light theme.
Markdown preview: `markdown.bg`, `markdown.text`, `markdown.heading`, `markdown.muted` (quote text),
`markdown.link`, `markdown.code` and `markdown.code_bg` (inline code and code blocks), `markdown.border`
(rules, heading underlines, the lines between table rows), `markdown.quote` (quote bars), `markdown.check` (done tasks),
alerts `markdown.note`, `markdown.tip`, `markdown.important`, `markdown.warning`,
`markdown.caution`; sizes `markdown.font_size`, `markdown.h1` … `markdown.h6`, `markdown.max_width` (the text column).

Build buffer: `build.bg`, `build.border` (hairlines), `build.text`, `build.muted`, `build.accent`,
`build.link` (problem paths), `build.ok`, `build.warn`, `build.error`, `build.problem_bg` (an error's
line).

Git buffer: `git.bg`, `git.border` (hairlines), `git.text`, `git.muted`, `git.accent`,
`git.selected` (the selected row, fainter in panels without the focus, and the selected hunk), `git.staged` and `git.unstaged`
(status letters), `git.added` and `git.removed` (diff lines; with `git.modified`, `git.staged`, `git.untracked`, `git.ignored` and `git.conflict` also the file manager's names and signs), `git.hash` (commit hashes).

Debugger: `debug.bg`, `debug.border` (hairlines), `debug.text`, `debug.muted`,
`debug.accent` (the focused panel, the shown frame, the stopped line's number), `debug.selected`, `debug.line` (the
stopped line's band), `debug.breakpoint` and `debug.condition` (marks), `debug.name`, `debug.value`, `debug.type` (variables),
`debug.error`, `debug.go` (Continue); `ui.breakpoint` is the gutter mark (default `●`).

## Measuring latency

```
cargo build --release
target/release/prowl --bench [files...]
```

Takes about 30 s and prints three runs: typing a key every 50 ms, typing from idle, paging. Each gives the time from a key to
the screen, the CPU work per frame and the time between frames while something moves (median, 95th percentile, worst).
Prowl sends itself the keys (the keyboard does nothing meanwhile), in a sample text that is the same in every version, or in
the files given, which are never saved. The window must stay visible: hidden or covered it says so and ends with exit code 1.
`legacy/bench.sh [files...]` is the older one, its keys sent through Hyprland; its env: `KEYS`, `GAP`, `KEY=page` (it types
`i` first). Both take `PROWL_PRESENT=fifo|mailbox|immediate` and `PROWL_FRAME_LATENCY`.
Prowl also prints its timings to stderr when it quits.

## Layout

- `crates/prowl-core`: buffer (rope, undo tree), motions and text objects, editor and command registry, modal editing, palette, keymaps, layout, theme
- `crates/prowl-render`: own wgpu text renderer
- `crates/prowl-ui`: egui chrome (tabs, the pill, palette, popups)
- `crates/prowl-lua`: Lua 5.4; loads theme files and init.lua
- `crates/prowl`: binary, winit event loop
- `themes/`: shipped themes
