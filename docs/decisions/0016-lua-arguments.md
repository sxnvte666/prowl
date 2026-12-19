# 0016: completion of what `prowl.*` functions take

Date: 2026-12-19 (owner asked). Status: done.

- **In Prowl, not in definitions for lua-language-server.** Tried first: a generated `---@meta` file with an
  overload per option. The server offers every option's values for any option (`vim` and `rust` for
  `debug.adapter`), so the choice could not depend on the option. Prowl answers itself, as for paths; it
  needs no server, and the server is not asked where Prowl knows the answer.
- **The choices are the editor's own lists**, read when asked: the command registry (scripts' commands too), key
  layers, themes, languages, keys bound. Two lists were copied around and are one now: `OPTIONS`
  (vimregex.rs: names and what each takes; checks, errors, export and completion use it, `debug.adapter` is an
  option like the others) and `EVENTS` (plugin.rs: `prowl.event.on` gets its names from there).
- **Function names** come from the `prowl` table itself (`prowl_lua::functions`). The server is told that `prowl` is a
  global, so it no longer warns at every call.
- **Arguments:** an accepted function is a snippet (0013) with a placeholder per argument. Their names are read from
  the functions as written in the Lua prelude and api.lua, their types from a comment on the same line or api.lua's
  checks; a test fails when a function has none. `language.set`'s fields are one list, `FIELDS` (language.rs), which the
  prelude checks with too. Their menu waits for a letter: after `{`, Enter has to be a new line.
- **What is written by hand** is which argument takes which list: one `match` in api.rs.
- **The call is found by a small scanner** from the nearest `prowl.` before the cursor, not by the syntax tree: a
  call being typed is broken syntax, and the grammar may not be built.
