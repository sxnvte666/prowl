# 0013: M9, snippets

Owner, 2026-12-19: accepting a function from completion puts in the call with its parameters as placeholders.

- **Source:** only what the language servers send (`snippetSupport`), so also `for` and the like. The owner's own
  snippets are not part of it.
- **Keys:** the `snippet` layer, only while placeholders are left: Tab next, Shift+Tab back. It ends with Tab after the
  last one, with Esc, or when its text is deleted; not when the cursor moves away (owner).
- **With the completion menu open** its layer comes first, so Tab accepts, unless the whole word is typed already:
  then Tab goes on.
- **A placeholder is a selection:** Insert mode already replaces one with what is typed. The ranges live on the buffer
  and move in `Buffer::splice`, like diagnostics. Text typed at an edge belongs to the current one.
- **A call inside a parameter** puts its placeholders before the outer ones left: one flat list, no stack.
- **lua-language-server** sends parameters only with `Lua.completion.callSnippet`, and reads its options only through
  `workspace/configuration`. Prowl answers that from the language's `options`, by section, and announces it to this server
  alone: others take initializationOptions, and an empty answer could reset theirs. `options` for `lua` in init.lua
  replace the built-in ones, `callSnippet` included.
- **An answer for a word the cursor has left** is dropped, or the menu would open on the next placeholder.
