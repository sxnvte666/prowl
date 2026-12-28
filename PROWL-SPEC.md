# Prowl: Project Specification

Prowl is a personal, native code editor with a GUI. It is written in Rust, uses GPU rendering, and is configured and extended in Lua. It is built for daily use by one person (the repository is public under the WTFPL, but it is not a product: no releases, no support).

Motto: **a fast, quiet core (Focus), smooth like Neovide, edited like Neovim, with the rich GUI of Emacs.**

## 1. Goals

| Source | What we take |
|---|---|
| Neovide | smoothness: animated cursor, smooth scrolling |
| Neovim | modal editing, regexes, text objects, tree-sitter, `SPC` leader |
| Emacs | a GUI with different buffer types (images without terminal protocols), deep customizability, a magit-style git UI |
| Focus (focus-editor) | minimalism, low input latency, fast startup, no bloat |
| VS Code / Zed | command palette |

Non-goals: Elisp, "Emacs pinky" chord-heavy control as the main input model, a terminal host (this is a GUI), a heavy UI framework that limits control over the text view.

## 2. Technology stack

- **Core language:** Rust (latest stable edition).
- **Window and input:** `winit`.
- **Rendering:** `wgpu`. Text via `cosmic-text`, or `swash` + `rustybuzz`. Target: steady 60+ FPS and the lowest achievable key-to-screen latency.
- **Text buffer:** rope (`ropey`), undo history as a tree.
- **Syntax:** `tree-sitter` (Rust crate), grammars loaded dynamically, queries for highlight, fold and textobjects.
- **LSP:** own client on `lsp-types`, asynchronous: a reader and a writer thread per server, no async runtime (decision 0006).
- **Configuration and extensions:** Lua via `mlua` (Lua 5.4 or LuaJIT, decide in M1).
- **Platform:** Linux (Wayland, Hyprland) is the primary target. Do not tie code to one platform (winit + wgpu), so macOS can be added later.

### 2.1 UI toolkit: decision delegated to the implementer

A ready-made UI toolkit is acceptable **only if it does not limit us**. Claude Code decides, by evidence, in M0.

There are two kinds of UI in this editor:

1. **The text view** (code, cursor, selections, gutter, diagnostics). This is the heart of the editor and the place where a toolkit is most likely to constrain us (latency, animated cursor, custom text rendering). Default: **own code** on `wgpu`.
2. **The rest of the chrome** (command palette, panels, file manager, git panels, settings, lists). Standard widgets are fine here, and a toolkit saves a lot of work.

Candidates: **egui** (immediate mode on wgpu; free custom painting; full control of keyboard input; weak built-in text-editing widgets, which we do not need because the text view is ours), **iced** (retained, Elm-style, wgpu; less freedom for custom drawing), **Slint** (declarative, but a separate UI language, which conflicts with "everything in Rust and Lua"), and less stable options tied to their parent projects (Xilem/Masonry, Floem, GPUI).

Suggested default: **hybrid, toolkit for the chrome, own text view**.

**M0 spike (required before locking the choice).** Build a small prototype of the text view with an animated cursor and smooth scrolling, once inside the candidate toolkit (start with egui) and once with raw `wgpu`. Measure key-to-screen latency and frame time on the same machine. Check these concerns explicitly:
- Can per-buffer-type keymap layers be implemented without fighting the toolkit's focus and key handling?
- Can the toolkit's event loop be bypassed or fully controlled for the text view?
- Can cursor and scroll animations run at the display refresh rate?

Record the result and the decision in `docs/decisions/0001-ui-toolkit.md`. If the toolkit fails any of these, fall back to own rendering on `wgpu`.

## 3. Architecture

### 3.1 Core principle: palette-first
Every action in the editor is a **named command** in a single registry (for example `buffer.save`, `window.split_right`, `lsp.rename`, `git.status`). Keybindings, the command palette, menus and Lua all invoke the same commands. Built-in commands written in Rust and commands registered from Lua use the same API. The command palette (fuzzy search over commands, files, buffers, symbols) is a foundation, not an add-on.

### 3.2 Buffers of different types
The editor is built from **buffers**, and a buffer has a type. Each type has its own renderer, its own keymap layer and its own set of commands:

| Buffer type | Input model | Stage |
|---|---|---|
| Text/code | **modal** (Normal/Insert/Visual/Command, motions, operators, text objects, registers, macros, regex) | M2 |
| Palette / minibuffer / search | ordinary shortcuts (Ctrl+P etc.), no modes | M2 |
| Image | ordinary shortcuts, GPU render (no terminal protocols) | later |
| File manager | ordinary shortcuts, yazi style (columns + preview) | M5 |
| Terminal | ordinary shortcuts, separate PTY process; Esc leaves the shell's keys for scrollback and the leader | M6 |
| Git | hybrid of lazygit and magit (see 3.4) | later |
| Build | ordinary shortcuts: Meson or CMake; configure, build, test, run, clean on single keys; targets, options and tests listed; output where `n`/`p` step through problems and Enter or a click on a path jumps to the source (design artboard "Build") | later (M6) |
| Start page | ordinary shortcuts: recent files and the first things to do, shown when started without files (decision 0025) | M7 |
| Markdown / preview | ordinary shortcuts; a rendered preview in a side pane (GitHub's look, alerts and highlighted code), toggled by `markdown.preview` (decision 0008) | M6 |

**Modality applies only to code and text buffers.** Every other type uses ordinary shortcuts. The keymap layer is a property of the buffer type, not a patch on top (in Emacs this had to be worked around with a `cfg-native-buffer-p` function).

### 3.3 Modal editing
Goal: Vim-compatible behavior where it makes sense.
- Motions, operators, text objects (including tree-sitter based ones, like `evil-textobj-tree-sitter`), counts, `.`, registers, macros, `gc` as comment toggle.
- Moving code with keys: lines with Alt and an arrow, a function grabbed with `gm` and carried by `j k` (decision 0027).
- Regex search and replace (`/`, `?`, `:s`), ideally with live preview.
- Multiple cursors (like `evil-mc`): add a cursor at the next match, at all matches, in a selection.
- Code folding based on tree-sitter (`za`, `zo`, `zc`, `zR`, `zM`).

### 3.4 Git (later stage)
A hybrid: lazygit-style panels (status, diff, commits, branches, stash) combined with magit-style (transient) key hint menus shown after a keypress, so shortcuts do not have to be memorized. In the code buffer itself: diff gutter, blame, stage/reset hunk. Implementation by running the `git` command (decision 0008: complete for hunks, stash and blame, no new dependency, like `rg` for grep).

### 3.5 Theming and ricing (hard requirement)

Ricing is a first-class feature. The owner cares about customizing how the editor looks and feels, so appearance must never be baked into code.

- **No hardcoded colors, anywhere.** Not in the renderer, the UI chrome, the text view, overlays, the cursor, diagnostics or the pill. Every color comes from a theme token resolved at runtime. A hex literal outside a theme file is a bug.
- **Token-based themes.** A theme is a data file (TOML or Lua table, decide in M1) that defines named tokens in layers: a small base palette (`bg`, `surface`, `surface_alt`, `line`, `text`, `text_muted`, `accent`, plus semantic `error`, `warn`, `info`, `ok`), then UI roles (`tab.active`, `statusline.mode.normal`, `cursor`, `selection`, `popup.border`, `gutter.diff.add`, ...), then syntax roles (`syntax.keyword`, `syntax.function`, `syntax.type`, ...) that map tree-sitter captures. Roles fall back to the base palette, so a minimal theme can be ten colors.
- **Other appearance values are configurable too, not only colors:** fonts and sizes (separate for code and UI), line height, padding and spacing, corner radius, border width, shadows, cursor shape and its animation (duration, easing, trail length), scroll animation, layout density, which UI elements are shown (tab bar, gutter parts) and in what order.
- **Live reload.** Changing a theme or any appearance value applies immediately without restarting the editor. Themes can be switched with a command (`theme.set`) from the palette.
- **Lua API:** `prowl.theme.set(name)`, `prowl.theme.override({ accent = "#..." })`, `prowl.ui.set(...)`. Overrides layer on top of the active theme. Extensions and custom buffer types must read colors from tokens too, never hardcode them.
- **Shipped defaults:** at least one dark and one light theme, themselves plain theme files that can be copied and edited. They are the reference for the token list.
- **Optional, later:** follow a system or external theme source (for example a file or command that provides a palette), so the editor can sync with the rest of a rice.

### 3.6 Extensions in Lua
Lua is for configuration and light extensions. The Rust core does everything that must be fast or heavy (rendering, buffer, tree-sitter, LSP, git). Lua can: register commands, map keys, set options, define themes, hook events (file open, save), run timers, keep data, add simple buffer types, and declare languages with their grammars and language servers (M8). Configuration reloads without restarting. Example own extensions to port: `playtime` (a Steam-style hours counter, per file and global) and the yazi integration.

## 4. Features to port from the existing configurations

Collected from the user's `~/.config/nvim` and `~/.config/emacs`.

**Options:** relative line numbers plus current-line highlight (cursorline), 4-space indentation, no backup or lock files, remember cursor position per file, recent files, auto-reload of changed files, autopairs, command history, smooth scrolling, font scaling (`Ctrl +/-`), Ctrl+S save, Ctrl+C/V clipboard.

**Leader `SPC`** (same suffixes as the current configs):
- `SPC f f` files, `SPC f g` grep (ripgrep), `SPC f h` help, `SPC f o` recent files, `SPC b l` buffers, `SPC k m` keymaps
- `SPC e` diagnostics, `SPC .` file manager at the current file, `SPC c w` file manager in cwd
- `SPC l g` git, `SPC g b` open in browser (browse at remote)
- `SPC a *` Claude Code or Codex (toggle with an agent picker that also resumes or continues, focus, model, add buffer, send line or selection, ask to fix a problem; accept/deny diff later, with the IDE protocol: decision 0008)
- `SPC t` terminal, `SPC <arrows>` resize splits
- `gr n/a/r/i/t` (rename, code action, references, implementation, type definition), `gd`, `gO` document symbols, `K` documentation, `[d` / `]d` diagnostics, `zR zM za zo zc` fold
- Esc in a terminal returns to Normal mode

**LSP (servers from the system, no mason-like manager):**
- C/C++: `clangd --background-index --clang-tidy --header-insertion=iwyu --completion-style=detailed`, `fallbackFlags: -std=c++23`
- Rust: `rust-analyzer` with `check.command = clippy`
- Lua: `lua-language-server`; Markdown: `marksman`; any other from init.lua (M8)
- Diagnostics also shown as text at the end of the line; no inlay hints; format on save (no on-type formatting); semantic tokens without modifiers (token types only; not done yet, see decision 0006).

**Other:** command palette with preview, code completion (blink.cmp / corfu style), snippets, debugger (DAP, like `dape`), offline docs (devdocs), highlighting of `TODO/FIX/NOTE/WARN/HACK/PERF` comments, color preview (`#rrggbb`), startup dashboard, the pill (status), buffer bar.

**Font:** monospace Nerd Font (currently JetBrainsMono NFP and Iosevka Nerd Font Mono), ligatures via HarfBuzz.

**Theme:** a custom default theme, **not** Pistachio Noir. Its colors are those of redesign proposal A (decision 0009); the dark colors from before stay as `dark-legacy`. All colors and appearance values come from the theme system in 3.5, never from code.

## 5. Milestones

Principle: a minimal, very fast core first. The editor should be usable as early as possible.

- **M0, skeleton and toolkit spike:** Cargo workspace (`prowl-core`, `prowl-render`, `prowl-ui`, `prowl-lua`, `prowl`), `winit` + `wgpu` window, monospace text rendering, event loop, latency measurement, and the UI toolkit spike from 2.1 with a recorded decision.
- **M1, basic editing:** theme system from 3.5 (token loading, base palette, live reload, one dark default theme), rope buffer, open and save files, cursor, selection, undo/redo, clipboard, multiple buffers and splits, scrolling. Animated cursor and smooth scroll. Choose the Lua version and set up `mlua`. The command registry and a non-modal text-buffer keymap also start here, because rule 6 forbids binding keys directly (decision 0002).
- **M2, modality and palette:** Normal/Insert/Visual/Command modes, motions and operators, basic text objects, registers and `.` repeat, command palette, keymap layers per buffer type, key configuration in Lua, a shipped light theme and `theme.set` (decision 0003), regex search and `:s` with a Vim-syntax layer (decision 0004).
- **M3, tree-sitter:** highlighting, folding, text objects, indentation, autopairs (insert and skip over closing pairs, language-aware).
- **M4, LSP:** diagnostics, completion, go-to-definition, rename, hover, code actions, format on save, and the same through the mouse: hover by resting the pointer, Ctrl+click to the definition (decision 0006). Semantic tokens are left for later. References and the diagnostics list need the M5 picker.
- **M5, search and files:** grep, fuzzy file finder, file manager with preview. All lists use one palette (decision 0025): at the bottom, what is typed in its last line, the best match just above it, and for files, grep and references the code around the selected row beside the list. The diagnostics list opens with `SPC e`. Carried over from M4: references (`grr`, and Ctrl+click on a declaration), choosing between several definitions, error/warning counts in the status bar. Done (decision 0007): also file operations in the file manager, Nerd Font file icons, syntax colors in previews, and every overlay animated.
- **M6, the rest:** git (hybrid), terminal, images, markdown, debugger, multiple cursors, macros, Claude Code integration, build buffer. Done so far (decision 0008): macros, multiple cursors, images, the terminal, the markdown preview, the build buffer, the git buffer (status panels with focus, stage/unstage files and hunks, commit menu with a magit-style message buffer, fixup/squash, branches, stash, push/pull, rebase, line staging), Claude Code and Codex in a terminal pane (`SPC a`), the debugger (DAP: `lldb-dap` and `gdb -i dap`, side pane and console around the code), auto-reload of changed files, git in code buffers (gutter marks, blame, stage/reset hunk, git colors on tabs and in the file manager, open on the remote), and from section 4 line numbers (relative), the buffer bar (a tab bar per pane), `:wq!`, `SPC <arrows>` (a resize mode), TODO/FIX/NOTE highlighting, command history (the `:` line, with completion, and the palette), font scaling (the code font) and Markdown syntax. Left for later (owner): the Claude IDE protocol, `gO`, devdocs, semantic tokens, snippets, `SPC f h`: M9.
- **M7, polish and extras:** the startup dashboard (design artboard "Dashboard"; shown by default, can be turned off); a `.desktop` file with install and uninstall scripts, and the Prowl icon (design artboard "Icon"), made prettier than the first draft in `packaging/prowl.svg`; with it, an About command (`help.about`, "About Prowl", from the palette and `:`) that shows Prowl's version, commit hash and build date in a palette-style popup; a color picker that inserts the chosen color as `#rrggbb` or RGBA; font ligatures (lines are already shaped HarfBuzz-style: check them with a font that has ligatures); a slightly rounded block cursor in Normal mode (a theme value); command palette entries named for people ("Open Files") rather than by command (`files.open`). Two extensions written in Lua against the Lua API (3.6), extended where they need it, so they work like plugins: `doctor` from Emacs, and `playtime` (port of `~/emacs-nvim/emacs/custom/playtime.el`). A compile command like Emacs's, configured from Lua by file extension (`prowl.cc.set("cpp", "clang++", "-Wall -O0 -g")`): on `file.cpp` it runs `clang++ -Wall -O0 -g file.cpp -o file` and shows the output in a split buffer. The command can also be written in full with `{file}` and `{out}` placeholders. After a successful compile the program runs, its output in the same buffer; as in Emacs, the buffer ends each step with a status line: "Compilation finished" or "Compilation failed" with the exit code and time taken. Those lines use the theme's `ok` and `error` colors. The buffer is built on the terminal, so output streams live, the program can read input and `Ctrl+C` stops it. A command with nothing to compile (`python {file}`) just runs and reports "Program finished". Compiling asks first, as Emacs does (owner, 2026-12-20): a prompt with the extension's command filled in for this file, to edit; Enter runs it, and an edited one is used for that extension until Prowl quits (the Lua config is not changed). "Recompile" (`compile.again`) runs it without asking. Exporting the configuration: a command ("Export Config" in the palette) writes the configuration in effect (theme, options, key bindings, compile commands) as init.lua code into a new scratch buffer, to read and edit first, every setting and key with its default, or one category (the theme as a theme file); nothing is written to disk until the owner saves it, and an existing init.lua is never overwritten without asking. Projects: a project is a folder with a git repository (owner). Opening one (`project.open`, `project.list` for the recent ones) makes it the place the file finder, grep, the file manager, new terminals and the agent work in, and shows it in the file manager; open files stay. Creating one (`project.new`) asks "initialize a git repository? y/n" (no: nothing happens), its name and its path, makes the folder when it is not there and opens it. One project at a time, changed only by the user; `prowl file` asks first when the file is in another repository than the one Prowl was started in. One Prowl runs per display: a later `prowl file` opens the file in it and asks nothing (owner, 2026-12-25, decision 0026). **The last step of M7, started only after everything else in M7 is done and tested, has two parts. First, redesign the UI in the design artifact, with no code: every artboard, for a look that is modern but still simple, with no bloat and no popups that jump into the owner's face. The owner approves the artboards before any code. Then, on a branch of its own, make Prowl look exactly like the approved artboards.** **Outcome (owner, 2026-12-18): two proposals were drawn; Prowl keeps its UI and takes only proposal A's colors and icon.** The original plan was: compare every artboard with Prowl and close every difference: the default theme's colors, fonts, sizes, spacing, radii, bars, panels and layout. This step answers the open questions on the exact look and default theme and on the layout (section 7); the dark theme is changed to match, and the decisions are recorded. Done so far (decision 0009): palette titles, font ligatures, the rounded block cursor, the flaky `lldb_dap_session` test, the `.desktop` file, install scripts and icon, the About command, a first pass over the `shortcut:` comments, the color picker, the compile command, the startup dashboard, git asking for a repository, the configuration export, the plugins `doctor` and `playtime` with the Lua API they need (decision 0010), projects (decision 0011), the doctor as a port of Emacs's own, a Markdown language server. The `shortcut:` comments got a first pass; the rest is in M9 (owner, 2026-12-19). And the flaky `lldb_dap_session` test (lldb sometimes loses its connection after a restart).
- **M8, languages from Lua** (decision 0012): `prowl.language.set(name, { ... })` in init.lua declares a language without a Rust change: its file extensions (`ext`) or whole file names (`files`), its tree-sitter grammar (`grammar`, `commit`; built by `syntax.update_grammars`), its queries (`<config>/queries/<lang>/`, else the grammar repo's own), and optionally its language server (`server`, the LSP language id `id`, project root markers `root`, initializationOptions `options`). Rust, C, C++, Lua and Markdown are built in, with their servers, and need no declaration; naming one changes only the fields given (owner). Nix, CSS, JSON, Bash and QML are no longer built in (owner). `server = false` switches a server off. Servers are not installed by Prowl: the user installs them on their machine first (no mason-like manager, as in section 4); a declared server that is not installed gives a clear message, not an error loop.
- **M9, leftovers (the last milestone):** from M6: accepting and rejecting an agent's changes in Prowl (the Claude IDE protocol), `gO` (symbols of the file), offline docs (devdocs), semantic tokens, snippets, `SPC f h` (help). From M7 (owner, 2026-12-19): the `shortcut:` comments in the code (`/ponytail-debt` lists them; 50 on that day), fixing what bothers the owner. Most noticeable: work on the UI thread (parsing, git, directory listing) that can make keys lag on huge files, folders or repositories; git marks that move only on save; long git diff and debug console lines cut with "…" instead of wrapped; touchpad scrolling; `3Rab` replacing once; no completion with several cursors. Done so far: snippets from the language servers (decision 0013), offline docs from DevDocs, downloaded on request (decision 0015), `gO` (decision 0006), `SPC f h` help and `Ctrl+W m` maximize, search in the previews (decision 0017), submodules in the git buffer (decision 0018), `gc` comment toggle (3.3), man pages (decision 0019), selecting and copying text in previews, docs and help (decision 0020), counting lines of code with `cloc` (decision 0021), a pass over the UI's jumps and rough edges (decision 0022), and of the file manager after yazi (owner, decision 0023): its keys with today's as option `files.legacy`, file operations on a thread, git signs, bulk rename and create, searching with fd, fzf, rg and zoxide, sorting, details, back and forward, ranges, copying paths, links, scrolling the preview, and archives (preview and extracting with 7z).

## 6. Rules for Claude Code

- Work milestone by milestone (M0, M1, ...). Do not jump ahead until the current milestone works and is tested.
- Performance is a product feature: measure key-to-screen latency, keep rendering off the editing critical path, do not allocate in the render loop.
- Every feature is a command in the registry (3.1). Never bind an action directly to a key.
- Keymaps are per buffer type (3.2). Do not add global modality.
- Use existing crates for solved problems (tree-sitter, rope, lsp-types, cosmic-text). Write own code where it differentiates: the renderer, modal editing, the UI.
- Tests: unit tests for the buffer, motions and operators (the easiest things to break), snapshot tests for text rendering where practical.
- Record architectural decisions briefly in `docs/decisions/`.
- Never hardcode a color or other appearance value (3.5). From M0 on, even throwaway spike code must read colors from a theme token or a single `Theme` struct; no hex literals outside theme files.
- Make only the changes the current milestone needs. Do not add features, abstractions or dependencies beyond it.

## 7. Open questions

- ~~Lua 5.4 or LuaJIT.~~ Lua 5.4 (decision 0002).
- ~~UI toolkit.~~ Hybrid: egui for the chrome, own text view (decision 0001).
- Layout: windows and splits only, or also tabs; bars and panels. Splits with a tab bar per pane and the status line so far (decision 0008); the layout stays as it is: the owner kept the current UI over both redesign proposals (decision 0009). Since 2026-12-23 the look is the calm redesign (decision 0025): no status bar, a pill at the bottom instead that shows when there is something to say; panes without the focus are dimmed.
- ~~Exact look and default theme.~~ The current UI with the colors and icon of redesign proposal A (decision 0009). Theme file format: Lua tables (decision 0002).
- ~~Configuration location and format.~~ `~/.config/prowl/init.lua`, Lua (decision 0003). The theme override file is `~/.config/prowl/theme.lua`, own themes go in `~/.config/prowl/themes/` (decisions 0002, 0003).
- ~~Git via `gix` or via the CLI.~~ The `git` command (decision 0008).
