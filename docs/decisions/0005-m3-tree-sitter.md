# 0005: M3 tree-sitter

Date: 2026-12-16. Status: accepted (grammar source chosen by the owner).

- **Grammars** are shared libraries in `<state>/grammars/<lang>.so` (`<config>/` until 0009), loaded at runtime with
  `libloading` (approved) and wrapped with `tree-sitter-language`'s `LanguageFn`.
  The command `syntax.update_grammars` clones each grammar at its pinned commit (`GRAMMARS` in
  syntax.rs) into `~/.cache/prowl/grammars` and builds it with the tree-sitter CLI, on a thread,
  with progress in the status line. The new `.so` is renamed over the old one, never written into
  it, because a running Prowl has the old one mapped; a grammar that was already loaded is replaced
  after a restart (a loaded library cannot be swapped), one that was missing loads at once. Prowl
  does not use nvim's parsers. A file whose grammar is missing opens without colors and names the command.
- **Languages**: rust, c, cpp, css, json, lua, nix (the owner's nvim set), chosen by file extension.
- **Queries ship with Prowl** in `queries/<lang>/{highlights,folds}.scm` and are compiled into
  the binary; a file of the same name in `<config>/queries/<lang>/` replaces one. Highlights are
  the upstream grammars' queries at the pinned commits; Lua's old capture names were renamed to
  standard ones (`@keyword.repeat`, `@function.method`, ...). Folds come from nvim-treesitter
  (plain node patterns, Apache-2.0); the grammars ship none. C++ is C's query followed by C++'s.
  A test compiles every shipped query against the built grammars.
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

- **Folding** (`za zo zc zR zM`, commands `fold.*`): fold ranges are computed from the fold
  query when a `z` command runs, not kept up to date. Closed folds are line ranges on the buffer;
  edits shift them, and an edit that only partly overlaps a fold opens it. A closed fold shows as
  its first line on the `fold` background, followed by `ui.fold_ellipsis` and the fold's last line
  when that is a short closer (`fn f() {…}`, `if x then … end`), in `fold_text`. Scrolling, the cursor's row and the vertical motions
  (`j k`, Ctrl+D/U/F/B, PageUp/Down) count screen rows, so a closed fold is one row. A cursor
  that lands inside a closed fold by any other move (search, `G`, `:N`, Insert-mode arrows)
  opens it (Vim's `foldopen` default covers most of these). `zc` closes the innermost open fold
  at the cursor, or the next one out when the cursor is on a closed fold, and puts the cursor on
  the fold's first line; `zo` opens one level. Not done: operators on a closed fold acting on all
  its lines (`dd` on a fold deletes only its first line here), a line count in the fold text. `zO` opens the fold at the cursor and all inside it; `zC` closes every fold around the cursor's line.
- **Text objects** `af if ac ic aa ia` (`textobj.*_function`, `_class`, `_parameter`) come from
  nvim-treesitter-textobjects' queries (`queries/<lang>/textobjects.scm`, Apache-2.0); several
  captures of one name in a match form one object, `#offset!` is not applied. The smallest object
  containing the cursor wins, else the next one after it anywhere in the buffer. An object that
  covers whole lines (only blanks around it) acts linewise, so `daf` takes the function's lines.
- **Indentation** for Enter, `o`, `O` and a closer typed first on a line uses nvim-treesitter's
  `indents.scm` with an own, smaller rule: one step per `@indent.begin` node around the position
  that started on an earlier row (one per row; an unclosed node with a MISSING closer counts), one
  step less when the line starts with an `@indent.branch` (`}`, `end`, `else`). Inside
  `@indent.ignore`/`@indent.auto` (strings, comments) or code that does not parse, the current
  indentation is kept, plus a step after an opening bracket. Other captures and nvim-only
  predicates are not applied. A step is 4 spaces, or a tab on a tab-indented line. Enter removes
  spaces after the cursor; between a pair (`{|}`) it opens the pair onto three lines.
- **Autopairs** only in buffers with a language: `( [ {` and quotes pair before whitespace, a line
  end or a closer, not inside string or comment nodes (by node kind), quotes not after a word char;
  in Rust `'` never pairs (lifetimes). A closer typed in front of the same char steps over it;
  Backspace inside an empty pair deletes both. Not done: an option to turn it off.
- **Later (finishing touches):** languages declared in init.lua (`prowl.language.add(name,
  { extensions, repo, rev })`), so a new language needs no Rust change; queries from
  `<config>/queries/<lang>/`, falling back to the grammar repo's own. Scheduled as M8 (owner,
  2026-12-16), together with each language's server: done, see 0012.

## Measurements (release, `scripts/bench.sh` on a copy of modal.rs, 1300 lines)

| run | no grammar: key->present p50 / p95 | rust highlighting |
|---|---|---|
| typing from idle (`KEYS=40 GAP=0.5`) | 2.95 / 3.33 | 3.71 / 4.21 |
| typing every 50 ms | 10.70 / 14.02 | 10.64 / 14.63 |
| PageDown/Up (`KEY=page KEYS=60 GAP=0.25`) | 9.86 / 13.57 | 11.63 / 14.93 |

Reparsing in the frame instead (the first version) gave 4.7 / 8.8 ms from idle. The remaining cost
is the query over the visible lines (~0.6 ms on a key frame, CPU clocked down). A full parse of
that file takes ~10 ms, once, after the first frame.
