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
- **Rendered** (owner, 2026-12-22, once previews could select text, decision 0020): `man -w` finds the file,
  `gzip`, `bzip2`, `xz` or `zstd` unpacks it, `mandoc -T html -O fragment` renders it (`bash(1)`: 75 ms, on the
  thread) and `man.rs` tidies the HTML for the preview's pane: `name(section)` becomes a link (mandoc makes none), the
  links of headings to themselves go, code in sections 2 and 3 is colored as C (a code block's own bold is lost). The
  text buffer above stays for when `mandoc` is missing or a page includes another one (`.so`), which it only names: 11
  of the owner's 14,400. Of 747 pages tried none failed.
