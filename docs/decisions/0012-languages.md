# 0012: Languages from init.lua

Date: 2026-12-19. Status: done (M8).

- **One function, flat fields** (owner): `prowl.language.set(name, { ext, files, grammar, commit, server,
  root, id, options })`, `set` like every other one. The server is a command line, as in `cc.set`. Nothing nested,
  so an override is simply "these fields are replaced"; lists and `options` are not merged.
- **Built in** (owner): Rust, C, C++, Lua, Markdown (`builtin()` in language.rs, the same `Spec` init.lua
  fills). CSS, JSON, Nix, Bash and QML went, with their queries; their file icons stay.
- **Order:** init.lua's extensions win over the built-in ones, the last call over earlier ones. Calls for one
  name add up. `server = false` is no server; there is no way to remove a language (owner).
- **Files without an extension** (owner): `files` lists whole names (`.zshrc`) and wins over extensions. The
  first line (`#!/bin/bash`) is not looked at.
- **C and C++** are two languages that ask for the same server, so they share one clangd as long as command,
  root markers and options are equal. The C23 fallback for lone `.c` files is sent only with the built-in options.
- **Queries:** the config's own, else the shipped ones (only with the grammar they were written for), else the
  repository's, copied beside the library when it is built (`grammars/<name>.<kind>.scm`).
- **Neovim's predicates** (`#lua-match?`) are unknown to tree-sitter's library, which then lets every node
  pass. Such a pattern is switched off; negated ones (`#not-…?`) are ignored as before.
- **Pattern order differs between repositories:** Prowl lets the last match win, but some repositories
  (Go, JSON) were written for the first. Nothing tells them apart; a reordered copy in
  `<config>/queries/` fixes the colors.
- **Reload:** a saved init.lua reaches open files: changed servers start, unused ones stop, failed ones are
  tried again. A grammar that is loaded stays until a restart (0005).
- **Missing server:** "… is not installed", once, until init.lua's languages change.

Tried in the app with Python (grammar built from the palette, a stand-in server). Built and loaded too: Zig, Go,
Bash, TypeScript, CSS, JSON. Not tried: a real server for a declared language.
