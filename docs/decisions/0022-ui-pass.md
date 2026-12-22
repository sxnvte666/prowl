# 0022: UI pass (M9)

2026-12-22, owner's request: look for rough edges and things that jump, then fix them.

- **The UI is drawn through a non-sRGB view of the surface.** egui blends in gamma space; on the sRGB surface
  anything see-through came out too dark (popups flashed grey while fading in the light theme). The text renderer
  keeps the sRGB view, which its linear blending wants.
- **The completion list fades out from what it showed last** (its laid out rows), as the editor has dropped the
  list by then. Keys act at once; only the drawing eases.
- **Git's and the debugger's panels share `PanelRows`**: one place for their scroll, highlight glide and clicks.
- **Table columns** never get narrower than their longest word while the table has room for that.
- **Left out:** search while typing (`incsearch`), and colors of the owner's own theme.
