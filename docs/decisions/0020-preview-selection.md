# 0020: Selecting text in previews (M9)

2026-12-22, owner's request: select and copy text in the Markdown preview, docs and help.

- **The buffer holds the page's text.** A preview's rope was empty; it is now the page as plain text
  (`Preview::plain`), with where each drawn piece (paragraph, code line, table cell) starts. So Visual mode,
  motions, text objects, counts, registers and the clipboard are the ones text buffers have; the UI only draws the
  selection over the rendering and turns the mouse into chars.
- **Nothing edits it.** The layer `markdown.visual` has no editing keys; a command run from the palette that
  changes the text anyway is undone (`Editor::run`).
- **Scrolling keys stay** when nothing is selected: there is no cursor to see until `v` or a drag. A press on a
  link opens it when the button goes up without a drag.
- **Known limit:** a paragraph is one line, so `j` and `V` go by paragraphs, not by the rows it wraps into.
