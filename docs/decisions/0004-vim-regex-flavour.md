# 0004: Regex flavor for search and substitute

Status: accepted (decided by the project owner)
Applies to: M2 (`/`, `?`, `n`, `N`, `:s`, `:&`), and everything that later reuses the search engine
Related: PROWL-SPEC.md section 3.3 (modal editing)

## Context

Prowl is modal and Vim-like, so `:%s/foo/bar/g` and `/pattern` must work the way the owner's muscle memory expects. The natural Rust choice is the `regex` crate, but its syntax differs from Vim's, and it deliberately lacks backreferences inside patterns and lookaround.

Options considered:

1. **Rust `regex` syntax only.** Simplest, but common Vim patterns do not work as typed.
2. **Rust `regex` engine plus a translation layer for the common parts of Vim regex syntax.** Chosen.
3. **Full Vim compatibility with an own regex engine.** Most work, high risk, not needed now.

## Decision

Use the `regex` crate as the engine. Put a small translation layer in front of it that converts Vim pattern syntax to `regex` syntax. Keep the layer in its own module with its own tests, so it can be extended or replaced later without touching the editor.

### Flavor setting

A config option selects the flavor, default `vim`:

- `vim`: Vim "magic" mode (the Vim default). Translate as listed below.
- `rust`: pass the pattern to `regex` untouched.

In `vim` flavor a pattern may start with `\v` ("very magic"). Then the pattern is already close to `regex` syntax and is passed through with only the Vim-specific atoms below translated.

### Pattern translation (`vim` flavor, magic mode)

| Vim | Meaning | `regex` output |
|---|---|---|
| `\(` `\)` | capture group | `(` `)` |
| `(` `)` | literal parentheses | `\(` `\)` |
| `\|` | alternation | `|` |
| `\+` | one or more | `+` |
| `\?` or `\=` | zero or one | `?` |
| `+` `?` `|` `{` `}` unescaped | literal characters | escaped literal (`\+`, `\?`, `\|`, `\{`, `\}`) |
| `\{n,m}` | repeat n to m | `{n,m}` |
| `\{-n,m}` or `\{-}` | lazy repeat | lazy `{n,m}?` / `*?` |
| `*` | zero or more | `*` |
| `\<` | start of word | `\b{start}` |
| `\>` | end of word | `\b{end}` |
| `\n` | newline | `\n` |
| `\c` / `\C` | force ignore case / match case | flag `(?i)` / no flag |
| `\d \w \s \D \W \S` | classes | same |

Notes:

- `\<` and `\>` use the `regex` crate's `\b{start}` and `\b{end}` assertions. Check that the crate version in use supports them; if not, fall back to `\b` and document the difference.
- A pattern that uses a backreference (`\1` inside the pattern) or lookaround is **not supported**. Return a clear error message such as: `pattern uses backreferences, which this regex engine does not support`. Do not fail silently or match wrongly.
- Vim features not listed here (`\zs`, `\ze`, `\%V`, `\{-}` edge cases, equivalence classes) are out of scope for now. Unknown escapes return a clear error.

### Search behavior

- `/` searches forward, `?` backward, `n` and `N` repeat. An empty pattern reuses the last search pattern.
- Options: `regex.ignorecase` (default false), `regex.smartcase` (default true: a pattern with an uppercase letter is case sensitive). `\c` and `\C` override.
- Wrap around the end of the buffer, with a short message when it wraps.
- Match highlighting uses theme tokens (`search.match`, `search.current`), never hardcoded colors.

### `:s` command

Form: `:[range]s/pattern/replacement/[flags]`

- **Delimiter:** any non-alphanumeric character after `s` (for example `:s#a#b#`). A delimiter inside the pattern or replacement is escaped with a backslash.
- **Ranges:** `%` (whole buffer), `N`, `N,M`, `.` (current line), `$` (last line), `+N` and `-N` offsets, `'<,'>` (last visual selection). No range means the current line.
- **Flags:** `g` (all matches in each line), `i` (ignore case), `I` (match case), `n` (count matches, change nothing), `c` (confirm each, may land after the first version).
- **Replacement syntax:**
  - `&` or `\0`: the whole match, `\&`: a literal `&`
  - `\1` to `\9`: capture groups
  - `\r`: line break, `\t`: tab, `\\`: backslash
  - Case modifiers (`\u`, `\U`, `\l`, `\L`, `\e`, `\E`) are optional and may come later.
- **Empty pattern** (`:s//new/`) reuses the last search pattern.
- **Undo:** a whole `:s` over a range is one undo step.
- **Feedback:** after a substitute show a short message, for example `12 substitutions on 5 lines`. If nothing matches, show `Pattern not found: <pattern>`.
- The command is registered in the command registry like everything else (for example `edit.substitute`), so it is also reachable from the palette and Lua.

### Out of scope for now

- Live preview of substitutions (spec says "ideally"; add later).
- `:g` and `:v` (global commands) and `:normal` (built since: decision 0024).
- Substitute across multiple cursors.
- Full Vim regex compatibility.

## Tests required

Unit tests for the translation layer and for `:s`, at minimum:

- Pattern translation: each row of the table above, including literal `(`, `+`, `?` and `|` in magic mode, and `\v` mode.
- Unsupported constructs return the documented error (backreference in pattern, unknown escape).
- `:%s/foo/bar/g`, `:s/foo/bar/` (first match only), `:2,4s/a/b/g`, `:'<,'>s/a/b/`, `:.,$s/a/b/`.
- Alternate delimiters, and an escaped delimiter inside the pattern.
- Capture groups in the replacement (`\1`, `&`), `\r` and `\t`.
- Flags `i`, `I`, `n`, and smartcase behavior for `/`.
- Empty pattern reuses the last search.
- One `:s` over many lines is a single undo step.
- Unicode text (multi-byte characters) matches and replaces correctly.

## Consequences

- Most everyday Vim patterns work as typed; a small, documented set of advanced ones does not.
- The engine stays fast and safe (the `regex` crate has no catastrophic backtracking).
- The translation layer is the one place to extend if more Vim syntax is wanted later.
