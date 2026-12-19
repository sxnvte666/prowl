# 0014: suggestions in prompts

Owner, 2026-12-19: prompts show the rest of what is being typed after the caret, dimmed; Tab takes it, typing on
dismisses it.

- **It is always the selected row**, so what is shown is what Enter runs and what Tab writes. Only a row that starts
  with the typed text (in any case) can be shown, so those rows come first, before better fuzzy matches.
- **Where:** the lists of the palette, path prompts and the `:` line (there Tab already completed; it now shows with
  what). Not in pickers (files, grep): they match anywhere in a path.
- **Tab** runs `palette.complete`: the suggestion, else the next row as before. Down and Ctrl+N only move.
- Folders sort without their `/`, so `prowl/` comes before `prowl-git-test/`.
