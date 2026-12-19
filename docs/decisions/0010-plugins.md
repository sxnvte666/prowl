# 0010: Lua plugins and the API they use

Date: 2026-12-18. Status: done (M7).

- **The rule** (owner, in CLAUDE.md): `prowl.<domain>.<action>()`, the words of the commands, plain
  values, what is named comes first, nothing made for one plugin. Extended, not rewritten:
  `keymap.set/del`, `option.set`, `theme.set`, `cc.set` and every command are as they were, their
  tests untouched. The list is in docs/README.LLM.md, "Plugins".
- **prowl-core knows no Lua.** `Registry` also holds the names of scripts' commands; running one,
  picking a row of a script's list, and the events put a `plugin::Call` in `Editor::calls`. The
  app has `prowl_lua::Plugins` run them right after the key, before the next one. So a script's
  command run by `command.run` runs after the function that asked; a built-in one runs at once.
- **One Lua state per script** (init.lua too): switching one off drops it whole, and one cannot
  break another. `prowl._call` acts on the editor only while Rust runs a function of the script
  (`Lua::scope`), so nothing of the editor is kept between calls.
- **What is set up is settled at load:** `command.set`, `event.on`, `timer.every` and the old
  `*.set` fail in a running command, rather than do nothing.
- **Safe to get wrong:** an error names the script and line, a script over 2 s is stopped by an
  instruction hook, a timer that fails stops, commands that run each other for ever are cut off.
  A built-in command cannot be replaced, nor another script's. Not a sandbox: plugins have all
  of Lua's library, like init.lua.
- **Built in or yours:** `plugins/*.lua` of the repository are in the binary; `<config>/plugins/*.lua`
  are read at run time, reload when saved, and replace a built-in one of the same name. On by
  default; what is switched off is in `<state>/plugins_off`. Keys init.lua sets for a plugin that
  is off wait, without an error.
- **Keys of a script's buffer:** `buffer.new("doctor")` looks in the layer `doctor` first. A layer is
  there for the domain of every script command, so a typo in a layer name is still an error.
- **`prowl.store`** writes a Lua table to `<state>/store/<name>.lua` (no new dependency), beside and
  renamed over; one that does not read back is an error, so it is never written over.
- **playtime** starts from zero (owner). The sorting by last use and the time formats of the Emacs
  one are left out.
- **doctor is a port of Emacs's `doctor.el`** (owner, brought forward from M8): lists and answers taken
  from it by a script, the grammar by hand, compared with Emacs on about 3000 sentences (made
  ones, random ones; chance switched off) without a difference. On purpose: Enter once (owner);
  where Emacs asks "to what ?" in the minibuffer, the next line of the buffer is the answer (the
  grammar runs in a coroutine that waits for it); "rape" is no word about sex; "craves" does not
  fail. The file carries Emacs's GPL notice; the rest of Prowl is not derived from it.
- An error in init.lua at start is now shown; it was lost before.
