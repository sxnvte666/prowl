# 0005: M3 tree-sitter

Date: 2026-12-16. Status: accepted (grammar source chosen by the owner).

- **Grammars** are shared libraries in `<config>/grammars/<lang>.so`, loaded at runtime with
  `libloading` (approved) and wrapped with `tree-sitter-language`'s `LanguageFn`.
  The command `syntax.update_grammars` clones each grammar at its pinned commit (`GRAMMARS` in
  syntax.rs) into `~/.cache/prowl/grammars` and builds it with the tree-sitter CLI, on a thread,
  with progress in the status line. The new `.so` is renamed over the old one, never written into
  it, because a running Prowl has the old one mapped; a grammar that was already loaded is replaced
  after a restart (a loaded library cannot be swapped), one that was missing loads at once. Prowl
  does not use nvim's parsers. A file whose grammar is missing opens without colors and names the command.
- **Languages**: rust, c, cpp, css, json, lua, nix (the owner's nvim set), chosen by file extension.
- **Queries ship with Prowl** in `queries/<lang>/highlights.scm` and are compiled into the
  binary; `<config>/queries/<lang>/highlights.scm` replaces one. They are the upstream grammars'
  queries at the pinned commits. The Lua and CSS ones were renamed to standard capture names
  (`@keyword.repeat`, `@function.method`, ...). C++ is C's query followed by C++'s.
- **Precedence**: when several patterns capture the same node, the last one wins (as in
  tree-sitter's own highlighter and in nvim). Nested nodes: the innermost colors the text.
- **Colors** come from `syntax.<capture>` theme tokens. A capture falls back by dropping its last
  segment (`function.method.call`, `function.method`, `function`); with no token it is drawn in
  `text`. Prowl does not keep a fixed list of captures.
- **Parsing off the key path**: an edit shifts the tree at once (`Tree::edit`), and the frame
  showing the edit is drawn from that shifted tree (only the edited token can be stale). The
  reparse runs after the frame is presented (`Editor::parse_syntax`), followed by one more frame.
  The renderer queries only the visible lines, and only when the buffer, tree, view or visible
  lines changed.

## Measurements (release, `scripts/bench.sh` on a copy of modal.rs, 1300 lines)

| run | no grammar: key->present p50 / p95 | rust highlighting |
|---|---|---|
| typing from idle (`KEYS=40 GAP=0.5`) | 2.95 / 3.33 | 3.71 / 4.21 |
| typing every 50 ms | 10.70 / 14.02 | 10.64 / 14.63 |
| PageDown/Up (`KEY=page KEYS=60 GAP=0.25`) | 9.86 / 13.57 | 11.63 / 14.93 |

Reparsing in the frame instead (the first version) gave 4.7 / 8.8 ms from idle. The remaining cost
is the query over the visible lines (~0.6 ms on a key frame, CPU clocked down). A full parse of
that file takes ~10 ms, once, after the first frame.
