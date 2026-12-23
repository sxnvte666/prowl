# 0025: Calm UI

2026-12-23, owner's request, after the boards on the design canvas' "Calm redesign" page (drawn over the owner's
miasma theme; the shapes are for every theme, each keeps its colors and fonts).

- **No boxes:** what floats is a rounded sheet on a soft shadow; what does not float has no frame, only hairlines
  that fade out. No background blur (the boards have none).
- **Steps, a commit each:** theme values and shadows; the pill; tabs and splits; palette and pickers; file manager;
  git, build and debugger; start page and the rest.
- **Kept against the boards (owner):** file icons, commit hashes in the git buffer, the debugger's watches, globals
  and registers. Build's configure, clean and config move into the `?` menu.
- **The pill** replaces the status bar. `prowl_core::pill` decides what it says and until when, `prowl_ui`'s `pill`
  draws it. A new mode shows for `anim.status_ms` and hides (option `status.autohide`, on by default: owner); a
  message stays at least that long, 60 ms per letter when that is more; keys of an unfinished command show after
  400 ms, so `dw` typed at once shows nothing. Everything else is on Ctrl+G and at the window's bottom edge.
- **It never covers the text cursor:** it moves up above the cursor's line instead.
- **`:`, `/` and `?` are the pill, typed in;** a key menu grows in its place.
- **Tabs do not scroll:** what does not fit is behind "6 more", which opens the buffer list. One tab alone shows no bar
  (owner); its file's name is on Ctrl+G. Which ones are in view
  moves as little as it can. Tab names have no git color any more (the boards; the gutter and the file manager show it).
- **Panes without the focus are dimmed** by a sheet of the background color over them, in the UI: the text renderer
  knows nothing of it. A preview and its source, and the debugger's panes with the code, count as one.
- **One palette for every list:** the picker of decision 0007 (header, filter chips, strip, key hints) is gone. The
  input is at the bottom, the first row just above it, so Up and Down (`palette.prev`, `palette.next`) mean up and
  down on screen. Lists with an order of their own (keymap, symbols, renames, colors) start at the top. Those about
  places in code are as big as the file manager and show it beside them (`ui.files_width`, `ui.files_rows`; gone:
  `ui.preview_rows`, `popup.strip`). Command rows show their keys; the selected one's name is under the list.
- **The file manager** is a sheet at the bottom too, not a card over the whole window. Its key hints are gone (`?`
  lists the keys). `M` lets it fill the window. Git marks stand after the name and color only themselves; the parent folder's column is muted.
- **Git, build and debugger** have two columns without boxes, a fading line between them. Their own keys are in the
  pill: the ones used most, then `?` (`help.keys`), a menu of all of them made from the keymap, so it cannot fall
  behind. The build toolbar and the debugger's button row are gone. Branches, stashes and submodules are folded to a
  line with their number until entered. Gone: `panel` and `key_bg` of `build`, `git` and `debug`, `build.on_accent`,
  `build.executable`, `build.library`, `build.test`.
- **The start page** is one column: icon and name, the five files opened last, a line of keys. Gone: the cards, the
  palette's bar, `dashboard.recent_6`, and of `dashboard` the tokens `panel`, `input_border`, `key_bg`, `key_text`,
  `accent`. Shown in several panes, it is drawn in the one with the focus, like every buffer the UI draws.
- **The rest:** the completion menu hangs where the word starts, its text under the word's. Markdown tables have lines
  between rows and no grid (gone: `markdown.table_header`); rules fade out like every hairline.
