# Prowl

Prowl is a personal, native code editor with a GUI: Rust core, GPU rendering (wgpu), Lua for configuration and extensions. Built for one person's daily use on Linux (Wayland). Not for publication.

## Source of truth

`PROWL-SPEC.md` in the repository root. Read it before any task. If code and spec disagree, stop and ask, then update the spec if the decision changes.

`docs/README.LLM.md` is the reference: every key, option, theme token and Lua function. Read it to learn what exists, and update it with every change a user can see. `README.md` is the showcase for people: keep its loose tone, and touch it only when something worth showing there changes.

## Current focus

Work milestone by milestone (M0, M1, ...), as listed in the spec. Do not start a later milestone until the current one works and is tested.

## Rules (full list in section 6 of the spec)

- Every action is a named command in one registry. Never bind an action directly to a key.
- Keymaps belong to buffer types. Modal editing applies only to code and text buffers.
- Never hardcode a color or other appearance value. Everything comes from theme tokens (spec section 3.5). No hex literals outside theme files.
- Performance is a feature: measure key-to-screen latency, keep rendering off the editing critical path, do not allocate in the render loop.
- Use existing crates for solved problems; write own code for the renderer, modal editing and the UI.
- Lua API: ridiculously simple, intuitive, consistent and reusable; nothing hardcoded for one plugin. Keep the `prowl.<domain>.<action>()` convention and the `<domain>.<action>` command names. No needless abstractions, nesting or boilerplate: what a function does, its arguments and how to use it must be predictable from its name and the existing API, without documentation. Extend it, never rewrite it: what exists keeps its name, arguments and behavior.
- Make only the changes the current milestone needs. No extra features, abstractions or dependencies.
- Record architectural decisions briefly in `docs/decisions/`.

## Commands

- Build: `cargo build` (prowl-core's `build.rs` runs `git` and `date` for the About popup)
- Test: `cargo test`
- Run: `cargo run -p prowl -- --new [files...]` (without `--new` the files go to the Prowl already running)
- Install to ~/.local (binary, .desktop file, icon): `make install`; `make update` copies `target/release/prowl` over the installed binary without building; `make uninstall`
- Build tree-sitter grammars into ~/.local/state/prowl/grammars: run `syntax.update_grammars` in Prowl's palette (needs git, a C compiler, the tree-sitter CLI)
- Compile (`SPC c c`) runs `sh -c` with the extension's command from init.lua (`prowl.cc.set`), then the program, in a terminal pane
- The build buffer (`SPC c b`) runs `meson` (configure, compile, test, introspect) or `cmake`/`ctest` through `sh`
- The git buffer (`SPC l g`) runs `git` (status, diff, add, reset, apply, commit, branch, switch, log, show, stash, push, pull, fetch, remote, rebase, submodule, config, rm)
- The debugger (`F5`, `SPC d`) runs `lldb-dap` or `gdb -i dap` (GDB 14+)
- `SPC a c` runs `claude` or `codex` (picked in the palette) in a terminal pane
- Offline docs ("Download Docs" in the palette) are fetched from devdocs.io with `curl`
- "Count Lines of Code" (`SPC p c`) runs `cloc`
- Grep and the file finder run `rg`; the file manager's searches run `fd`, `fzf --filter`, `rg` and `zoxide query`; its archives are listed and extracted with `7z`; its trash runs `gio trash` (needs a trash on that mount; it never deletes for good); its `R` and `X` run `git mv` and `git rm`; links in the Markdown preview open with `xdg-open`
- Git test repository for manual-tests/checklists/git.md: `manual-tests/fixtures/git-repo.sh [part2|part3]` (rebuilds ~/dev/prowl-git-test, no remote)
- Code buffers run `git` too (gutter marks, blame, hunks, states) when a buffer is shown or saved; "Git: Open on Remote" opens with `xdg-open`
- Version bump: `scripts/bump.sh [patch|minor|major|X.Y.Z]` (minor when left out) raises every crate and Cargo.lock and commits "Version X.Y.Z"; needs a clean tree, never pushes
- Latency bench (needs `cargo build --release`, window must stay visible, about 30 s): `target/release/prowl --bench [files...]`; `legacy/bench.sh [files...]` is the older one, with keys sent through Hyprland

Keep this section up to date.

## Handoff

`/handoff` (in `.claude/commands/handoff.md`) prints a prompt for a fresh session and saves it to `.claude/handoffs/`. Sessions start with: read CLAUDE.md and AGENTS.md, then run `/ponytail full`.
