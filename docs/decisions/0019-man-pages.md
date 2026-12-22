# 0019: Man pages (M9)

2026-12-21, owner's request: man pages in Prowl, `man 3` included, and copying from them into code.

- **List:** "Man Page" (`man.open`, `SPC f m`) lists every page under `manpath -q`'s folders (their
  `man*` subfolders, not the translations), as `printf(3)` with what the section holds on the right
  ("Library Functions"). Read from the folders, not `apropos`: its index may be empty (it is on the
  owner's machine). No one-line descriptions: they would mean reading every page.
- **Word and `:Man`:** "Man Page for Word" (`SPC f M`) and `:Man printf` open the one page of that
  name; with several (`printf(1)`, `printf(3)`) the list opens with the name typed. `:Man 3 printf`
  and `:Man printf(3)` open that page.
- **A text buffer, not the docs pane** (owner): the docs pane cannot select text, so the page is
  `man`'s own plain text (`MANWIDTH=80`, overstrikes and color codes taken out) in an ordinary text
  buffer on the right, layer `man`: Vim's keys move, search and yank in it, `p` puts it in the code.
  `man` renders on a thread (`bash(1)` takes 0.3 s). Enter on a `name(section)` opens that page in
  the same pane, Backspace goes back to where the cursor was, `q` closes page and pane. It is a
  scratch buffer: typing in it is possible and never saved.
- **Later** (owner): render pages in the docs pane (bold, links) once that pane can select text.
