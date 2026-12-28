# 0027: Moving code

2026-12-28, owner's request: moving instead of cutting and pasting, the cursor as a handle.

- **Lines go directly, functions are grabbed.** Alt+Down/Up move lines in every mode, as in VS Code. Alt+j/k are
  motions in Insert mode, so they do not move lines in Normal mode either: one key, one meaning. A function can jump
  far, so `gm` shows what is held first, and Esc puts it back.
- **The neighbours move, not the lines held** (`carry.rs`, `swap_lines`): marks, problems and folds stay on what is
  carried.
- **Indentation changes by as many steps as the syntax tree's level does,** not to what the tree says. A file with
  steps of its own, or a line aligned by hand, stays as it was where the level does not change.
- **`gm` takes the whole statement** around the function (`M.f = function() … end`, a `template <…>` line) and the
  comments and attributes right above it. It swaps with whatever stands next to it, a struct too, but never leaves
  its parent: another `impl` is another feature.
- **Its neighbours' lines are worked out once,** when it is grabbed; any other change to the buffer ends the carry.
- **Presses in a row are one undo step** (`Group::Move`), apart from what was typed before and after.
