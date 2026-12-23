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
- **Tabs do not scroll:** what does not fit is behind "6 more", which opens the buffer list. Which ones are in view
  moves as little as it can. Tab names have no git color any more (the boards; the gutter and the file manager show it).
- **Panes without the focus are dimmed** by a sheet of the background color over them, in the UI: the text renderer
  knows nothing of it. A preview and its source, and the debugger's panes with the code, count as one.
