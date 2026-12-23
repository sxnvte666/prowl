# 0024: Keys after Neovim

2026-12-23. The owner's answers to a comparison of 820 key sequences typed into Prowl and into `nvim --clean` (0.12).

- **Where Vim and Neovim differ, Neovim:** `Y` yanks to the line's end, Visual `P` keeps the register.
- **A failed motion stops a macro,** which replaces decision 0008's "nothing fails mid-macro": `Vim::failed`, set by
  `Editor::go`, text objects, searches and empty registers, read only by `play_macro`.
- **`.` after a Visual command** acts on as much text as was selected (`Input::Select`), not on the same motions.
- **`as_nvim` tables in modal.rs** hold what Neovim leaves; each row was run through it. Check new rows the same way.
- **Kept as they are:** `gg`, `G`, `>>` and Ctrl+D go to the first non-blank (Vim's `startofline`; Neovim keeps the
  column); `5dd` near the end deletes what is there; `dw` on an empty line deletes nothing; `3Rab` types once.
- **Ctrl+O and Ctrl+I are the jump list's** in Normal mode (owner); Ctrl+O still opens a file from other modes and
  buffers. One list for all panes, kept in memory (`jump.rs`). Places are (line, column), as Vim's.
- **Visual block is its own file** (`block.rs`) and its own commit, so it can be taken out again (owner). It types through
  the multiple cursors, so every line changes at once, Enter and arrows too, and a count (`3I`) types once. A tab half
  in the block is in it whole; Neovim splits it into spaces.
- **`:g`, `:v` and `:normal` are in** (`exlines.rs`), which decision 0004 had left for later. `:g` runs a command line at a
  time, so its lines are followed through each edit like marks (`Splice::line_kept`). Still out: `|`, `/pat/` ranges, `:sort /pat/`.
- **`=` uses the tree Enter indents by,** never `equalprg`: over Prowl's own sources it changes 4 lines in 1000, nearly all
  `&& let`. What starts inside a string or a comment stays, whatever the grammar's indent queries say.
- **Insert mode has Vim's Ctrl+W, U, H, T, D, R, O** (owner), so the window prefix does not work while typing. Ctrl+Y,
  Ctrl+V, Ctrl+C and Ctrl+A stay redo, paste, copy and select all; no Ctrl+K digraphs, Ctrl+E, Ctrl+J.
