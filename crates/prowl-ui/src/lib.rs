//! UI chrome drawn with egui (decision 0001): the status line, the palette and the LSP popups. Prowl owns the event
//! loop and the keys; egui is called once per frame and draws over the text view with theme colors.

mod pill;
mod poke;

use std::sync::Arc;

use egui::{
    Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2,
    epaint::ClippedPrimitive,
    text::{LayoutJob, TextFormat, TextWrapping},
};
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use prowl_core::{
    keymap::KeyMenu,
    pill::Pill,
    anim::Smooth,
    lsp::{Completion, Hover, HoverLine, Inline},
    markdown::untab,
    fm::{Detail, FileManager, Menu, Preview},
    palette::{Kind, Palette},
    theme::{Rgb, Theme, rgb_bytes},
};
use winit::window::Window;

pub use egui_winit::{clipboard::Clipboard, winit};

pub struct StatusBar {
    ctx: egui::Context,
    state: egui_winit::State,
    renderer: Renderer,
    jobs: Vec<ClippedPrimitive>,
    /// Where the last frame drew the hover card and the completion menu (points), for the mouse.
    hover_rect: Option<Rect>,
    /// The card and the strip between it and the hovered line: the pointer may cross it.
    hover_area: Option<Rect>,
    /// How far the hover card is scrolled (points).
    hover_scroll: Smooth,
    /// The hover card being shown, kept to fade it out after the editor closed it, with the line
    /// it is anchored to (points) and how far it faded in (0..1).
    shown: Option<(Hover, Rect)>,
    fade: Smooth,
    /// The completion menu: its fade and gliding selection, scroll and height; its gliding width;
    /// where its rows were drawn (none while closing); and what it showed, to fade that out.
    comp: Glide,
    comp_w: Smooth,
    comp_hits: Hits,
    comp_shown: CompletionRows,
    /// The palette's fade, and its gliding selection, list scroll and height.
    pal: Glide,
    /// The file manager's fade and gliding selection, and the directory it showed last (a new
    /// one places the selection at once).
    fm: Glide,
    fm_dir: Option<std::path::PathBuf>,
    /// The file manager's image preview: which decoded picture (its address), its texture, its fade in.
    fm_image: Option<(usize, egui::TextureHandle, Smooth)>,
    /// Where the open palette and file manager were drawn, for the mouse (none while closing).
    pal_hits: Hits,
    fm_hits: Hits,
    /// The context menu's fade and gliding selection, and where it was drawn.
    ctx_menu: Glide,
    menu_hits: Hits,
    pill: pill::Shown,
    /// One per pane.
    tab_bars: Vec<TabBar>,
    /// Each tab (rect, view, buffer) and its close button, and the "6 more" of a view.
    tab_hits: Vec<(Rect, usize, usize, Rect)>,
    more_hits: Vec<(Rect, usize)>,
    /// How far each pane is dimmed.
    dims: Vec<Smooth>,
    md: PreviewState,
}

/// A buffer's tab: its name, whether it has unsaved changes, and its icon (glyph, `icon.*` color).
pub type TabName = (String, bool, (&'static str, &'static str));

/// A pane with tabs: its view, the buffer it shows, its strip (physical pixels: x, y, w, h), where
/// its tabs (buffer numbers) are in `Tabs::bufs`, and how far in the text under them starts (0: a
/// pane without line numbers).
pub type TabPane = (usize, usize, [f32; 4], std::ops::Range<usize>, f32);

/// Tab bars, one at the top of each pane: every buffer's name, the one the pane shows on a pill.
#[derive(Clone, Copy)]
pub struct Tabs<'a> {
    pub names: &'a [TabName],
    pub panes: &'a [TabPane],
    pub bufs: &'a [usize],
    /// The mouse pointer (physical pixels): the tab under it shows its close button. egui is
    /// not given pointer events, so the app passes it.
    pub pointer: [f32; 2],
}

/// An overlay's card and rows for the mouse: the card, then the rows' area with the row height
/// and where row 0 would sit (scrolled; a negative height counts them from the bottom up), and
/// for the file manager its three columns.
#[derive(Default)]
struct Hits {
    card: Option<Rect>,
    rows: Option<(Rect, f32, f32)>,
    cols: Option<[Rect; 3]>,
    /// The color picker's bars, left and right x.
    bar: Option<(f32, f32)>,
    poked: Option<Rect>,
    /// It is the `:`, `/` or `?` prompt, in the pill's place.
    prompt: bool,
    /// Things a click runs a command on: key hints, filter chips, the Buffer/Project switch.
    buttons: Vec<(Rect, &'static str)>,
}

impl Hits {
    fn button(&self, p: Pos2) -> Option<&'static str> {
        self.buttons.iter().find(|b| b.0.contains(p)).map(|b| b.1)
    }

    fn row(&self, p: Pos2) -> Option<usize> {
        let (area, rh, base) = self.rows?;
        let i = (p.y - base) / rh;
        (area.contains(p) && i >= 0.0).then_some(i as usize)
    }
}

/// Palette motion: fade (0..1) and rise in and out, the selected row and the list's first row
/// (in rows) easing to their places, the frame's height (points) following the rows.
#[derive(Default)]
struct Glide {
    fade: Smooth,
    sel: Smooth,
    scroll: Smooth,
    height: Smooth,
    /// The `:` and `/` prompts': as wide as their text.
    width: Smooth,
    /// The palette's input row, taller when a long line wraps.
    head: Smooth,
    /// The file manager's: its preview's scroll, and its details fading in (which ones).
    seek: Smooth,
    detail: (Smooth, Detail),
    /// Place everything at once on the next frame.
    snap: bool,
    pose: poke::Pose,
}

impl Glide {
    /// Eases toward a frame of height `h` scrolled to `first` with `sel` selected (on the first
    /// frame of a palette: placed at once). True while anything moves.
    fn to(&mut self, h: f32, first: usize, sel: usize, dt: f32, theme: &Theme) -> bool {
        (self.height.target, self.scroll.target, self.sel.target) = (h, first as f32, sel as f32);
        if self.fade.value == 0.0 || std::mem::take(&mut self.snap) {
            for s in [&mut self.height, &mut self.scroll, &mut self.sel] {
                s.value = s.target;
            }
        }
        self.height.step(dt, theme.popup_anim_ms) | self.scroll.step(dt, theme.cursor_anim_ms) | self.sel.step(dt, theme.cursor_anim_ms)
    }
}

/// The pill, the scroll bar and the tabs.
pub struct Status<'a> {
    /// What the pill shows (None: hidden), or the key menu in its place.
    pub pill: Option<&'a Pill>,
    pub keys: Option<&'a KeyMenu>,
    /// There are errors: the hidden pill's handle says so.
    pub errors: bool,
    /// The text cursor is on screen: the pill stays off it.
    pub cursor: bool,
    /// The scroll bar's thumb (physical pixels: x, y, w, h) and its opacity.
    pub scrollbar: Option<([f32; 4], f32)>,
    pub tabs: Tabs<'a>,
    /// Every pane with its tabs (physical pixels), and whether it is dimmed.
    pub panes: &'a [([f32; 4], bool)],
    /// The lines between panes (physical pixels, and whether it is between two side by side), and
    /// their opacity.
    pub dividers: (&'a [(prowl_core::layout::Rect, usize, bool, prowl_core::layout::Rect)], f32),
}

/// What is drawn over the text: the open palette and one closing (fading out), the same for
/// the file manager.
#[derive(Clone, Copy)]
pub struct Overlays<'a> {
    pub palette: Option<&'a Palette>,
    pub closing: Option<&'a Palette>,
    pub files: Option<&'a FileManager>,
    pub files_closing: Option<&'a FileManager>,
    pub menu: Option<&'a Menu>,
    pub menu_closing: Option<&'a Menu>,
}

/// LSP popups, anchored at the focused cursor.
pub struct Popups<'a> {
    pub completion: Option<&'a Completion>,
    pub hover: Option<&'a Hover>,
    /// The cursor's top left and the text line height, physical pixels.
    pub cursor: [f32; 2],
    pub line_h: f32,
    /// Where the mouse rested to open a mouse hover, physical pixels.
    pub pointer: Option<[f32; 2]>,
}

/// Where a palette's caret goes: after the input's text up to it, which starts at `left`.
fn caret_x(p: &egui::Painter, left: f32, pal: &Palette, font: &FontId) -> f32 {
    left + p.layout_no_wrap(pal.input[..pal.caret()].to_string(), font.clone(), Color32::PLACEHOLDER).size().x
}

/// A prompt's input (its suggestion dimmed behind it) wrapped to `width`, and its caret's place in it.
/// shortcut: a line of more rows than the window is cut off at its end; scroll it when one gets that long.
fn prompt_line(p: &egui::Painter, pal: &Palette, font: &FontId, theme: &Theme, width: f32) -> (std::sync::Arc<egui::Galley>, Pos2) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width.max(theme.ui_font_size);
    job.append(&pal.input, 0.0, TextFormat::simple(font.clone(), color(theme.popup_text)));
    if let Some(rest) = pal.suggestion() {
        job.append(rest, 0.0, TextFormat::simple(font.clone(), color(theme.popup_muted)));
    }
    let galley = p.layout_job(job);
    // Where a line wraps, the caret is before what comes next, not after what was.
    let caret = egui::text::CCursor { index: pal.input[..pal.caret()].chars().count().into(), prefer_next_row: true };
    let at = galley.pos_from_cursor(caret).center();
    (galley, at)
}

/// Segments of a color picker bar's gradient.
const GRADIENT_STEPS: usize = 36;

/// A picked color (0..1 channels, alpha too): data, not a theme value.
fn picked(c: [f32; 4]) -> Color32 {
    let [r, g, b, a] = c.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn color(c: Rgb) -> Color32 {
    let [r, g, b] = rgb_bytes(c);
    Color32::from_rgb(r, g, b)
}

impl StatusBar {
    pub fn new(window: &Arc<Window>, device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let ctx = egui::Context::default();
        // Sub-pixel offsets blur small text (egui's own note); whole pixels match the text view.
        ctx.all_styles_mut(|s| s.visuals.text_options.subpixel_binning = false);
        let state = egui_winit::State::new(ctx.clone(), egui::ViewportId::ROOT, window, Some(window.scale_factor() as f32), None, None);
        Self { ctx, state, renderer: Renderer::new(device, format, RendererOptions::default()), jobs: Vec::new(), pill: Default::default(), hover_rect: None, hover_area: None, hover_scroll: Smooth::default(), shown: None, fade: Smooth::default(), comp: Glide::default(), comp_w: Smooth::default(), comp_hits: Hits::default(), comp_shown: CompletionRows::default(), pal: Glide::default(), fm: Glide::default(), fm_dir: None, fm_image: None, pal_hits: Hits::default(), fm_hits: Hits::default(), ctx_menu: Glide::default(), menu_hits: Hits::default(), tab_bars: Vec::new(), tab_hits: Vec::new(), more_hits: Vec::new(), dims: Vec::new(), md: PreviewState::default() }
    }

    /// Draws the chrome with the theme's fonts: `ui` for text, `mono` (the code font) for code.
    /// Each falls back to the other, then to `icons` (file icons), then to egui's own. `bold`
    /// and `italic` are `ui`'s faces, for the Markdown preview (falling back to `ui`). `emoji`
    /// comes last in every family.
    pub fn set_fonts(&self, mono: Option<(Vec<u8>, u32)>, ui: Option<(Vec<u8>, u32)>, icons: Option<(Vec<u8>, u32)>, bold: Option<(Vec<u8>, u32)>, italic: Option<(Vec<u8>, u32)>, emoji: Option<(Vec<u8>, u32)>) {
        use egui::{FontData, FontDefinitions, FontFamily};
        let mut defs = FontDefinitions::default();
        let mut add = |name: &str, file: Option<(Vec<u8>, u32)>| {
            let (bytes, index) = file?;
            let mut data = FontData::from_owned(bytes);
            data.index = index;
            defs.font_data.insert(name.into(), Arc::new(data));
            Some(name.to_string())
        };
        let (mono, ui, icons, bold, italic) = (add("prowl-mono", mono), add("prowl-ui", ui), add("prowl-icons", icons), add(BOLD, bold), add(ITALIC, italic));
        for (family, first, second) in [(FontFamily::Proportional, &ui, &mono), (FontFamily::Monospace, &mono, &ui)] {
            let list = defs.families.entry(family).or_default();
            for name in [&icons, second, first].into_iter().flatten() {
                list.insert(0, name.clone());
            }
        }
        if let Some(e) = add("prowl-emoji", emoji) {
            for list in defs.families.values_mut() {
                list.push(e.clone());
            }
        }
        let proportional = defs.families[&FontFamily::Proportional].clone();
        for (name, face) in [(BOLD, bold), (ITALIC, italic)] {
            defs.families.insert(FontFamily::Name(name.into()), face.into_iter().chain(proportional.iter().cloned()).collect());
        }
        self.ctx.set_fonts(defs);
    }

    fn point(&self, x: f32, y: f32) -> Pos2 {
        Pos2::new(x, y) / self.ctx.pixels_per_point()
    }

    /// A palette is on screen, open or fading out: the app keeps a closed one until this is false.
    pub fn palette_visible(&self) -> bool {
        self.pal.fade.value > 0.0
    }

    /// The same for the file manager.
    pub fn files_visible(&self) -> bool {
        self.fm.fade.value > 0.0
    }

    /// Rows the file manager's current column shows.
    pub fn files_rows(&self) -> Option<usize> {
        self.fm_hits.rows.map(|(r, rh, _)| (r.height() / rh) as usize)
    }

    /// The physical point (x, y) is on the open palette, file manager or menu: the text under it takes no mouse.
    pub fn over_overlay(&self, x: f32, y: f32) -> bool {
        let p = self.point(x, y);
        [&self.pal_hits, &self.fm_hits, &self.menu_hits].iter().any(|h| h.card.is_some_and(|r| r.contains(p)))
    }

    /// The context menu is on screen, open or fading out.
    pub fn menu_visible(&self) -> bool {
        self.ctx_menu.fade.value > 0.0
    }

    /// The context menu item at (x, y), and whether (x, y) is on the menu at all.
    pub fn menu_item(&self, x: f32, y: f32) -> (Option<usize>, bool) {
        let p = self.point(x, y);
        (self.menu_hits.row(p), self.menu_hits.card.is_some_and(|r| r.contains(p)))
    }

    /// The command of the button (key hint, filter chip, switch) at (x, y) on the topmost overlay.
    pub fn button_at(&self, x: f32, y: f32) -> Option<&'static str> {
        let p = self.point(x, y);
        if let Some(b) = self.pill.hits.button(p) {
            return Some(b);
        }
        if self.pal_hits.card.is_some_and(|r| r.contains(p)) {
            return self.pal_hits.button(p);
        }
        self.fm_hits.button(p)
    }

    /// The physical point (x, y) is on the pill, or under it.
    pub fn on_pill(&self, x: f32, y: f32) -> bool {
        let p = self.point(x, y);
        self.pill.hits.card.is_some_and(|r| r.x_range().contains(p.x) && p.y >= r.top())
    }

    /// The palette row (index into its matches) at the physical point (x, y).
    pub fn palette_row(&self, x: f32, y: f32) -> Option<usize> {
        self.pal_hits.row(self.point(x, y))
    }

    /// (x, y) is on who `help.about` woke up.
    pub fn on_poked(&self, x: f32, y: f32) -> bool {
        self.pal_hits.poked.is_some_and(|r| r.contains(self.point(x, y)))
    }

    /// Where x is along the color picker's bars: 0 to 1 on them, less or more beside them.
    pub fn color_bar(&self, x: f32) -> Option<f32> {
        let (l, r) = self.pal_hits.bar?;
        Some((self.point(x, 0.0).x - l) / (r - l))
    }

    /// The file manager column (0 parent, 1 current, 2 preview) at (x, y), and in the current
    /// column the entry there. None under an open palette.
    pub fn files_hit(&self, x: f32, y: f32) -> Option<(usize, Option<usize>)> {
        let p = self.point(x, y);
        if self.pal_hits.card.is_some_and(|r| r.contains(p)) {
            return None;
        }
        let col = self.fm_hits.cols?.iter().position(|c| c.contains(p))?;
        Some((col, if col == 1 { self.fm_hits.row(p) } else { None }))
    }

    /// The view and buffer of the tab at the physical point (x, y).
    pub fn tab_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let p = self.point(x, y);
        self.tab_hits.iter().find(|t| t.0.contains(p)).map(|t| (t.1, t.2))
    }

    /// The view whose "6 more" is at the physical point (x, y).
    pub fn more_tabs_at(&self, x: f32, y: f32) -> Option<usize> {
        let p = self.point(x, y);
        self.more_hits.iter().find(|m| m.0.contains(p)).map(|m| m.1)
    }

    /// The view and buffer of the tab whose close button is at the physical point (x, y).
    pub fn tab_close_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let p = Pos2::new(x, y) / self.ctx.pixels_per_point();
        self.tab_hits.iter().find(|t| t.0.contains(p) && t.3.contains(p)).map(|t| (t.1, t.2))
    }

    /// The preview buffer and link index of the Markdown link at the physical point (x, y).
    pub fn link_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let p = self.point(x, y);
        self.md.links.iter().find(|l| l.0.contains(p)).map(|l| (l.1, l.2))
    }

    /// The char of preview `buf`'s text nearest the physical point (x, y): where the piece it is in
    /// starts, the char in it as drawn, and whether that is code (`Editor::preview_click`).
    pub fn text_at(&self, buf: usize, x: f32, y: f32) -> Option<(usize, usize, bool)> {
        let p = self.point(x, y);
        let far = |l: &Laid| {
            let r = l.galley.rect.translate(l.at.to_vec2());
            ((r.top() - p.y).max(p.y - r.bottom()).max(0.0), (r.left() - p.x).max(p.x - r.right()).max(0.0))
        };
        let near = |a: &&Laid, b: &&Laid| {
            let (a, b) = (far(a), far(b));
            a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
        };
        let l = self.md.texts.iter().filter(|l| l.buf == buf).min_by(near)?;
        let c = l.galley.cursor_from_pos(p - l.at);
        // The char under the point, not the nearest gap between two.
        let at = l.galley.pos_from_cursor(c).left() + l.at.x;
        Some((l.start, c.index.0 - (at > p.x && c.index.0 > 0) as usize, l.code))
    }

    /// The physical point (x, y) is on the hover card.
    pub fn over_hover(&self, x: f32, y: f32) -> bool {
        self.hover_rect.is_some_and(|r| r.contains(self.point(x, y)))
    }

    /// The physical point (x, y) is on the hover card or between it and its line.
    pub fn near_hover(&self, x: f32, y: f32) -> bool {
        self.hover_area.is_some_and(|r| r.contains(self.point(x, y)))
    }

    /// Scrolls the hover card by `dy` physical pixels when (x, y) is on it; true when it was.
    pub fn scroll_hover(&mut self, x: f32, y: f32, dy: f32) -> bool {
        let over = self.over_hover(x, y);
        if over {
            self.hover_scroll.target -= dy / self.ctx.pixels_per_point();
        }
        over
    }

    /// The completion match (index into its matches) at the physical point (x, y).
    pub fn menu_row(&self, x: f32, y: f32) -> Option<usize> {
        self.comp_hits.row(self.point(x, y))
    }

    /// Only size and scale events go to egui: keyboard and mouse belong to the text view.
    pub fn on_window_event(&mut self, window: &Window, event: &winit::event::WindowEvent) {
        if matches!(event, winit::event::WindowEvent::Resized(_) | winit::event::WindowEvent::ScaleFactorChanged { .. }) {
            let _ = self.state.on_window_event(window, event);
        }
    }

    /// Draws the chrome; `dt` (seconds) advances the hover card's fade. True while it fades.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, window: &Window, device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::TextureView, size: [u32; 2], theme: &Theme, s: &Status, overlays: &Overlays, popups: &Popups, previews: &mut [PreviewPane], dt: f32) -> bool {
        let Overlays { palette, closing, files, files_closing, menu, menu_closing } = *overlays;
        let mut animating = false;
        let raw = self.state.take_egui_input(window);
        let mut out = self.ctx.run_ui(raw, |ui| {
            let screen = ui.ctx().content_rect();
            let font = FontId::proportional(theme.ui_font_size);
            let p = ui.painter();
            self.md.links.clear();
            self.md.texts.clear();
            self.md.seen.clear();
            for pane in previews.iter_mut() {
                let [x, y, w, h] = pane.rect;
                let area = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h)) / ui.ctx().pixels_per_point();
                animating |= match &mut pane.kind {
                    PaneKind::Preview(_) => draw_preview(p, area, theme, pane, &mut self.md, dt),
                    PaneKind::Build(b) => draw_build(p, area, theme, pane.buf, b, &mut self.md.links, dt),
                    PaneKind::Git(g) => draw_git(p, area, theme, pane.buf, g, &mut self.md, dt),
                    PaneKind::Dashboard(d) => {
                        // Under an overlay the pointer lights nothing.
                        let at = if palette.is_none() && files.is_none() { s.tabs.pointer } else { [-1.0; 2] };
                        let at = Pos2::new(at[0], at[1]) / ui.ctx().pixels_per_point();
                        draw_dashboard(p, area, theme, pane.buf, d, &mut self.md, at, dt)
                    }
                    PaneKind::Debug(d, dp) if dp.console => draw_debug_console(p, area, theme, d, dp, dt),
                    PaneKind::Debug(d, dp) => draw_debug(p, area, theme, pane.buf, d, dp, &mut self.md.links, dt),
                };
            }
            let seen = &self.md.seen;
            self.md.images.retain(|k, _| seen.contains(k)); // pictures no longer in any preview
            if let Some(([x, y, w, h], opacity)) = s.scrollbar {
                let thumb = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h)) / ui.ctx().pixels_per_point();
                p.rect_filled(thumb, if theme.rounded { thumb.width() / 2.0 } else { 0.0 }, color(theme.scrollbar).gamma_multiply(opacity));
            }
            animating |= draw_tabs(&mut self.tab_bars, &mut self.tab_hits, &mut self.more_hits, p, ui.ctx().pixels_per_point(), theme, s.tabs, dt);
            animating |= draw_panes(&mut self.dims, p, theme, s, dt);
            let room = screen;
            // Next to the cursor's line. An open overlay fades them out under it.
            let ppp = ui.ctx().pixels_per_point();
            let clear = palette.is_none() && files.is_none();
            let line = Rect::from_min_size(Pos2::new(popups.cursor[0], popups.cursor[1]) / ppp, Vec2::new(0.0, popups.line_h / ppp));
            animating |= draw_completion(p, room, line, theme, &font, popups.completion.filter(|c| clear && !c.menu.matches.is_empty()), &mut self.comp, &mut self.comp_w, &mut self.comp_shown, &mut self.comp_hits, dt);
            // A new hover starts unscrolled, anchored where it opened; a closed one fades out.
            match popups.hover.filter(|_| clear) {
                Some(h) => {
                    if self.shown.as_ref().is_none_or(|s| s.0.id != h.id) {
                        let line = match popups.pointer.filter(|_| h.mouse) {
                            Some([x, y]) => Rect::from_center_size(Pos2::new(x, y) / ppp, Vec2::new(0.0, popups.line_h / ppp)),
                            None => line,
                        };
                        self.shown = Some((h.clone(), line));
                        self.hover_scroll = Smooth::default();
                    }
                    self.fade.target = 1.0;
                }
                None => self.fade.target = 0.0,
            }
            animating |= self.fade.step(dt, theme.fade_ms(&self.fade)); // not `=`: that dropped the tab bar's glide
            let open = self.fade.target == 1.0;
            let hover = self.shown.as_ref().map(|(h, line)| {
                let mut fp = p.clone();
                fp.multiply_opacity(self.fade.value);
                // Rises into place as it fades in, sinks as it fades out.
                let line = line.translate(Vec2::new(0.0, (1.0 - self.fade.value) * theme.padding / 2.0));
                let (card, moving) = draw_hover(&fp, room, line, theme, &font, h, &mut self.hover_scroll, dt);
                animating |= moving;
                (card, card.union(Rect::from_x_y_ranges(card.x_range(), line.y_range())))
            });
            // A fading-out card takes no clicks.
            self.hover_rect = hover.filter(|_| open).map(|h| h.0);
            self.hover_area = hover.filter(|_| open).map(|h| h.1);
            if !open && self.fade.value == 0.0 {
                self.shown = None;
            }
            // The file manager and palettes fade and rise in like the hover card, and fade out after they closed.
            self.fm.fade.target = if files.is_some() { 1.0 } else { 0.0 };
            let fm_shown = files.or(files_closing);
            if let Some(fm) = fm_shown {
                if self.fm_dir.as_ref() != Some(&fm.dir) {
                    self.fm_dir = Some(fm.dir.clone());
                    self.fm.snap = true; // another directory: its selection does not glide from the last one's
                }
                let mut fp = p.clone();
                fp.multiply_opacity(self.fm.fade.value);
                let room = room.translate(Vec2::new(0.0, (1.0 - self.fm.fade.value) * theme.padding / 2.0));
                animating |= draw_files(&fp, room, theme, &font, fm, &mut self.fm, &mut self.fm_hits, &mut self.fm_image, dt);
                if files.is_none() {
                    self.fm_hits = Hits::default();
                }
                animating |= self.fm.fade.step(dt, theme.fade_ms(&self.fm.fade));
            } else {
                (self.fm_dir, self.fm_hits) = (None, Hits::default());
            }
            self.pal.fade.target = if palette.is_some() { 1.0 } else { 0.0 };
            if let Some(pal) = palette.or(closing) {
                let mut fp = p.clone();
                fp.multiply_opacity(self.pal.fade.value);
                let screen = screen.translate(Vec2::new(0.0, (1.0 - self.pal.fade.value) * theme.padding / 2.0));
                self.pal.pose.pointer = Pos2::new(s.tabs.pointer[0], s.tabs.pointer[1]) / ui.ctx().pixels_per_point();
                animating |= draw_palette(&fp, screen, theme, &font, pal, &mut self.pal, &mut self.pal_hits, dt);
                if palette.is_none() {
                    self.pal_hits = Hits::default();
                }
                animating |= self.pal.fade.step(dt, theme.fade_ms(&self.pal.fade));
            } else {
                self.pal_hits = Hits::default();
            }
            // The context menu, over everything, fading like the rest.
            self.ctx_menu.fade.target = if menu.is_some() { 1.0 } else { 0.0 };
            match menu.or(menu_closing) {
                Some(m) => {
                    let mut fp = p.clone();
                    fp.multiply_opacity(self.ctx_menu.fade.value);
                    let ppp = ui.ctx().pixels_per_point();
                    let at = Pos2::new(m.at[0], m.at[1]) / ppp + Vec2::new(0.0, (1.0 - self.ctx_menu.fade.value) * theme.padding / 2.0);
                    animating |= draw_menu(&fp, room, at, theme, &font, m, &mut self.ctx_menu, &mut self.menu_hits, dt);
                    animating |= self.ctx_menu.fade.step(dt, theme.fade_ms(&self.ctx_menu.fade));
                    if menu.is_none() {
                        self.menu_hits = Hits::default();
                    }
                }
                None => self.menu_hits = Hits::default(),
            }
            let prompt = self.pal_hits.prompt;
            let cursor = s.cursor.then(|| line.with_max_x(line.left() + line.height() / 2.0));
            animating |= self.pill.draw(p, screen, theme, &font, s, cursor, prompt || files.is_some(), dt);
        });
        self.jobs = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        let screen = ScreenDescriptor { size_in_pixels: size, pixels_per_point: out.pixels_per_point };
        for (id, deltas) in &out.textures_delta.set {
            for delta in deltas {
                self.renderer.update_texture(device, queue, *id, delta);
            }
        }
        let mut encoder = device.create_command_encoder(&Default::default());
        let extra = self.renderer.update_buffers(device, queue, &mut encoder, &self.jobs, &screen);
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui chrome"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            self.renderer.render(&mut pass, &self.jobs, &screen);
        }
        queue.submit(extra.into_iter().chain([encoder.finish()]));
        for id in &out.textures_delta.free {
            self.renderer.free_texture(id);
        }
        out.textures_delta.clear(); // applied above; a debug build asserts on dropping them unapplied
        animating
    }
}

/// The panes without the focus fade back (`ui.inactive_opacity`), and the lines between panes.
/// True while a pane fades.
fn draw_panes(dims: &mut Vec<Smooth>, p: &egui::Painter, theme: &Theme, s: &Status, dt: f32) -> bool {
    let ppp = p.ctx().pixels_per_point();
    let mut moving = false;
    dims.resize(s.panes.len(), Smooth::default());
    for (([x, y, w, h], dim), fade) in s.panes.iter().zip(dims) {
        fade.target = *dim as u8 as f32;
        moving |= fade.step(dt, theme.popup_anim_ms);
        if fade.value > 0.0 {
            let r = Rect::from_min_size(Pos2::new(*x, *y), Vec2::new(*w, *h)) / ppp;
            p.rect_filled(r, 0.0, color(theme.bg).gamma_multiply((1.0 - theme.inactive_opacity) * fade.value));
        }
    }
    for (d, _, vertical, _) in s.dividers.0 {
        hairline(p, Pos2::new(d.x, d.y) / ppp, if *vertical { d.h } else { d.w } / ppp, *vertical, color(theme.split_border).gamma_multiply(s.dividers.1), theme);
    }
    moving
}

/// A line of `len` from `at` to the right (or down), fading out over its second half: what separates
/// things that do not float.
fn hairline(p: &egui::Painter, at: Pos2, len: f32, vertical: bool, c: Color32, theme: &Theme) {
    let mut mesh = egui::Mesh::default();
    for (i, (along, c)) in [(0.0, c), (0.55, c), (1.0, Color32::TRANSPARENT)].into_iter().enumerate() {
        for across in [0.0, theme.border_width] {
            let d = Vec2::new(along * len, across);
            mesh.colored_vertex(at + if vertical { d.yx() } else { d }, c);
        }
        if i > 0 {
            let v = 2 * i as u32;
            mesh.add_triangle(v - 2, v - 1, v);
            mesh.add_triangle(v - 1, v + 1, v);
        }
    }
    p.add(egui::Shape::mesh(mesh));
}

/// How far in from its pane's edge a view without line numbers starts.
fn inset(theme: &Theme) -> f32 {
    1.5 * theme.padding
}

/// A popup of `size` next to the cursor's `line`: below it when it fits in `room`, else above.
/// Touching it: a gap would show slivers of the next line's letters.
fn place(room: Rect, line: Rect, size: Vec2) -> Rect {
    let below = line.bottom();
    let y = if below + size.y <= room.bottom() || line.top() - room.top() < room.bottom() - below { below } else { line.top() - size.y };
    let x = line.left().min(room.right() - size.x).max(room.left());
    Rect::from_min_size(Pos2::new(x, y), size)
}

/// What floats over the text: a rounded sheet on a soft shadow (a low one, like the pill, rounds
/// to half its height).
fn sheet(p: &egui::Painter, r: Rect, theme: &Theme) {
    let radius = theme.sheet_radius.min(r.height() / 2.0);
    if theme.shadow_opacity > 0.0 {
        let shadow = egui::Shadow { offset: [0, theme.shadow_y as i8], blur: theme.shadow_size as u8, spread: 0, color: color(theme.popup_shadow).gamma_multiply(theme.shadow_opacity) };
        p.add(shadow.as_shape(r, radius));
    }
    p.rect_filled(r, radius, color(theme.popup_bg));
    p.rect_stroke(r, radius, Stroke::new(theme.border_width, color(theme.popup_border)), StrokeKind::Inside);
}

/// The highlight of the selected row `r` of a sheet, off its edges.
fn selected_row(p: &egui::Painter, r: Rect, theme: &Theme) {
    p.rect_filled(r.shrink2(Vec2::new(theme.padding / 2.0, 0.0)), theme.row_radius, color(theme.popup_selected));
}

/// One line of text cut to `width` with an ellipsis.
fn clipped(text: &str, font: &FontId, c: Rgb, width: f32) -> LayoutJob {
    let mut job = LayoutJob::simple_singleline(text.to_string(), font.clone(), color(c));
    job.wrap = TextWrapping { max_width: width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    job
}

/// What the completion menu showed last: the line it hangs on, its size, and the laid out rows
/// around the visible ones (the first one's number, then label and detail).
#[derive(Default)]
struct CompletionRows {
    line: Option<Rect>,
    size: Vec2,
    first: usize,
    rows: Vec<(std::sync::Arc<egui::Galley>, Option<std::sync::Arc<egui::Galley>>)>,
}

/// The completion menu: label (matched chars highlighted) and the detail, muted, on the right.
/// Closed (`c` None), what it showed last fades out. True while anything moves.
#[allow(clippy::too_many_arguments)]
fn draw_completion(p: &egui::Painter, room: Rect, line: Rect, theme: &Theme, font: &FontId, c: Option<&Completion>, g: &mut Glide, width: &mut Smooth, shown: &mut CompletionRows, hits: &mut Hits, dt: f32) -> bool {
    let (pad, rh) = (theme.padding, theme.row_height);
    *hits = Hits::default();
    let mut moving = false;
    if let Some(c) = c {
        g.snap |= g.fade.target == 0.0; // opened again while it faded out
        g.fade.target = 1.0;
        let n = c.menu.matches.len();
        let rows = (theme.popup_rows.max(1.0) as usize).min(n);
        let first = c.menu.selected.saturating_sub(rows - 1);
        let measure = |t: &str| p.layout_no_wrap(t.to_string(), font.clone(), Color32::PLACEHOLDER).size().x;
        let widest = |f: fn(&prowl_core::lsp::Item) -> &str| c.menu.matches[first..first + rows].iter().map(|(i, _)| measure(f(&c.items[*i]))).fold(0.0, f32::max);
        let w = (widest(|i| &i.label) + widest(|i| &i.detail) + 3.0 * pad).min(theme.popup_width).min(room.width());
        width.target = w;
        if g.fade.value == 0.0 || g.snap {
            width.value = w;
        }
        moving = g.to(rh * rows as f32 + pad, first, c.menu.selected, dt, theme) | width.step(dt, theme.popup_anim_ms);
        (shown.line, shown.size, shown.first) = (Some(line), Vec2::new(w, rh * rows as f32 + pad), (g.scroll.value as usize).min(n - 1));
        shown.rows.clear();
        shown.rows.extend(c.menu.matches[shown.first..].iter().take(rows + 1).map(|(i, matched)| {
            let item = &c.items[*i];
            // Matched positions index the filter text; they mark the label only when it is the same.
            let marks = c.menu.item(*i) == item.label;
            let mut job = LayoutJob::default();
            for (ci, ch) in item.label.chars().enumerate() {
                let col = if marks && matched.binary_search(&(ci as u32)).is_ok() { theme.popup_match } else { theme.popup_text };
                job.append(ch.encode_utf8(&mut [0; 4]), 0.0, TextFormat::simple(font.clone(), color(col)));
            }
            job.wrap = TextWrapping { max_width: w - 2.0 * pad, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            let label = p.layout_job(job);
            let left = w - 3.0 * pad - label.size().x;
            let detail = (left > 0.0 && !item.detail.is_empty()).then(|| p.layout_job(clipped(&item.detail, font, theme.popup_muted, left)));
            (label, detail)
        }));
    } else {
        g.fade.target = 0.0;
    }
    moving |= g.fade.step(dt, theme.fade_ms(&g.fade));
    let Some(line) = shown.line else { return moving };
    if g.fade.value == 0.0 && c.is_none() {
        *shown = CompletionRows::default();
        return moving;
    }
    // Its full size picks the side; there the edge at the line stays put while the height glides.
    let full = place(room, line, shown.size);
    let mut r = Rect::from_min_size(full.min, Vec2::new(width.value, g.height.value));
    if full.top() < line.top() {
        r = r.translate(Vec2::new(0.0, full.bottom() - r.bottom()));
    }
    let r = r.translate(Vec2::new(0.0, (1.0 - g.fade.value) * pad / 2.0));
    let mut p = p.clone();
    p.multiply_opacity(g.fade.value);
    sheet(&p, r, theme);
    let p = p.with_clip_rect(r.shrink(theme.border_width).intersect(p.clip_rect()));
    let list = r.shrink2(Vec2::new(0.0, pad / 2.0));
    let p = p.with_clip_rect(list.intersect(p.clip_rect()));
    let row_y = |i: f32| list.top() + rh * (i - g.scroll.value);
    if c.is_some() {
        let rows = Rect::from_min_size(list.min, Vec2::new(r.width(), list.height().min(shown.size.y - pad)));
        hits.rows = Some((rows, rh, row_y(0.0)));
    }
    selected_row(&p, Rect::from_min_size(Pos2::new(r.left(), row_y(g.sel.value)), Vec2::new(r.width(), rh)), theme);
    for (k, (label, detail)) in shown.rows.iter().enumerate() {
        let cy = row_y((shown.first + k) as f32) + rh / 2.0;
        p.galley(Pos2::new(r.left() + pad, cy - label.size().y / 2.0), label.clone(), color(theme.popup_text));
        if let Some(d) = detail {
            p.galley(Pos2::new(r.right() - pad - d.size().x, cy - d.size().y / 2.0), d.clone(), color(theme.popup_muted));
        }
    }
    moving
}

/// Hover documentation: diagnostics in their colors, code in the monospace font, text wrapped,
/// rules as lines, the server's name at the bottom. As tall as the room allows, scrolled by
/// `scroll` (clamped here). Returns where it was drawn, and whether it still scrolls.
#[allow(clippy::too_many_arguments)]
fn draw_hover(p: &egui::Painter, room: Rect, line: Rect, theme: &Theme, font: &FontId, h: &Hover, scroll: &mut Smooth, dt: f32) -> (Rect, bool) {
    let pad = theme.padding;
    let w = theme.popup_width.min(room.width());
    let inner = w - 2.0 * pad;
    let mono = FontId::monospace(theme.ui_font_size);
    let mut blocks = Vec::with_capacity(h.lines.len() + 1);
    for (kind, text) in &h.lines {
        blocks.push(match kind {
            HoverLine::Diagnostic(s) => Some(p.layout(text.clone(), font.clone(), color(theme.diagnostic[(*s as usize).clamp(1, 4) - 1]), inner)),
            HoverLine::Code => Some(p.layout(text.clone(), mono.clone(), color(theme.popup_text), inner)),
            HoverLine::Text | HoverLine::Heading => {
                // Headings and **strong** in the text color, `code` in monospace, the rest softer.
                let base = if *kind == HoverLine::Heading { theme.popup_text } else { theme.popup_doc };
                let mut job = LayoutJob::default();
                for (k, s) in prowl_core::lsp::inline(text) {
                    let (f, c) = match k {
                        Inline::Plain => (font, base),
                        Inline::Strong => (font, theme.popup_text),
                        Inline::Code => (&mono, theme.popup_text),
                    };
                    job.append(&s, 0.0, TextFormat::simple(f.clone(), color(c)));
                }
                job.wrap.max_width = inner;
                Some(p.layout_job(job))
            }
            HoverLine::Rule => None,
        });
    }
    blocks.push(Some(p.layout_no_wrap(h.server.to_string(), font.clone(), color(theme.popup_muted))));
    let rule_h = pad + theme.border_width;
    let height = 2.5 * pad + blocks.iter().map(|b| b.as_ref().map_or(rule_h, |g| g.size().y)).sum::<f32>();
    let space = (room.bottom() - line.bottom()).max(line.top() - room.top()) - pad / 2.0;
    let r = place(room, line, Vec2::new(w, height.min(space)));
    sheet(p, r, theme);
    scroll.target = scroll.target.clamp(0.0, (height - r.height()).max(0.0));
    let moving = scroll.step(dt, theme.scroll_anim_ms);
    let p = p.with_clip_rect(r.shrink(theme.border_width));
    let mut y = r.top() + pad - scroll.value;
    let last = blocks.len() - 1;
    for (i, b) in blocks.into_iter().enumerate() {
        if i == last {
            y += pad / 2.0; // the server's name stands off the text
        }
        match b {
            Some(g) => {
                let gh = g.size().y;
                p.galley(Pos2::new(r.left() + pad, y), g, color(theme.popup_text));
                y += gh;
            }
            None => {
                p.rect_filled(Rect::from_min_size(Pos2::new(r.left() + pad, y + pad / 2.0), Vec2::new(inner, theme.border_width)), 0.0, color(theme.popup_border));
                y += rule_h;
            }
        }
    }
    (r, moving)
}

/// The palette: an input row, then the visible window of matches around the selected one.
/// True while it moves (see `Glide`).
#[allow(clippy::too_many_arguments)]
fn draw_palette(p: &egui::Painter, screen: Rect, theme: &Theme, font: &FontId, pal: &Palette, g: &mut Glide, hits: &mut Hits, dt: f32) -> bool {
    if pal.is_picker() {
        return draw_picker(p, screen, theme, font, pal, g, hits, dt);
    }
    let rows = (theme.popup_rows.max(0.0) as usize).min(pal.matches.len());
    let rh = theme.row_height;
    // The `:`, `/` and `?` prompts are the pill, typed in: at the bottom, as wide as the text until
    // there are rows, which go up from it.
    let low = matches!(pal.kind, Kind::Ex | Kind::Search | Kind::SearchBack);
    let most = theme.popup_width.min(screen.width() - 2.0 * theme.padding);
    let (side, gap, line) = if low { (1.5 * theme.padding, 0.0, theme.pill_height) } else { (theme.padding, theme.padding / 2.0, rh) };
    if g.fade.value == 0.0 {
        g.pose.reset();
    }
    let up = g.pose.step(&pal.poke, g.fade.target > 0.0, theme, dt);
    let hints_h = if pal.hints.is_empty() { 0.0 } else { rh };
    let foot = if rows > 0 { theme.padding / 2.0 } else { 0.0 } + hints_h; // keeps the last row off the rounded corners
    let above = if low { foot } else { 0.0 }; // and the prompt's rows off the input
    let prompt = p.layout_no_wrap(pal.prompt().into(), font.clone(), color(theme.popup_muted));
    let note = p.layout_no_wrap(pal.note.clone(), font.clone(), color(theme.popup_muted));
    let note_w = if pal.note.is_empty() { 0.0 } else { note.size().x + side };
    let lead = side + prompt.size().x + gap;
    let input = pal.pick.is_none().then(|| prompt_line(p, pal, font, theme, most - lead - note_w - side));
    let natural = lead + input.as_ref().map_or(0.0, |(t, _)| t.size().x) + theme.cursor_width + note_w + side;
    g.width.target = if low && rows == 0 { natural.min(most) } else { most };
    if g.fade.value == 0.0 || !low {
        g.width.value = g.width.target;
    }
    let up = g.width.step(dt, theme.popup_anim_ms) | up;
    let w = g.width.value;
    let line_h = prompt.size().y;
    g.head.target = line + input.as_ref().map_or(0.0, |(t, _)| (t.size().y - line_h).max(0.0));
    if g.fade.value == 0.0 || g.snap {
        g.head.value = g.head.target;
    }
    let up = g.head.step(dt, theme.popup_anim_ms) | up;
    let moving = g.to(g.head.target + rh * rows as f32 + foot + above, pal.selected.saturating_sub(rows.saturating_sub(1)), pal.selected, dt, theme) | up;
    let size = Vec2::new(w, g.height.value);
    let y = if low { screen.bottom() - pill::margin(theme) - size.y } else { screen.top() + theme.padding + g.pose.room(theme) };
    let top = Pos2::new(screen.center().x - w / 2.0, y);
    let input_x = top.x + lead;
    let frame = Rect::from_min_size(top, size);
    let head = Rect::from_min_size(if low { Pos2::new(top.x, frame.bottom() - g.head.value) } else { top }, Vec2::new(w, g.head.value));
    let poked = g.pose.draw(p, frame, theme, dt);
    sheet(p, frame, theme);
    g.pose.draw_paws(p, frame, theme);

    let y = head.top() + line / 2.0;
    p.galley(Pos2::new(top.x + side, y - line_h / 2.0), prompt, Color32::PLACEHOLDER);
    p.galley(Pos2::new(frame.right() - side - note.size().x, y - line_h / 2.0), note, Color32::PLACEHOLDER);
    if low && rows > 0 {
        p.rect_filled(Rect::from_min_size(Pos2::new(top.x + side, head.top()), Vec2::new(w - 2.0 * side, theme.border_width)), 0.0, color(theme.popup_border));
    }
    if let Some(c) = &pal.pick {
        // The color picker: a swatch and the color as it will be written, in place of the input.
        let sw = theme.ui_font_size * 1.2;
        let r = Rect::from_min_size(Pos2::new(input_x, y - sw / 2.0), Vec2::splat(sw));
        p.rect_filled(r, theme.radius / 2.0, picked(c.rgba()));
        p.rect_stroke(r, theme.radius / 2.0, Stroke::new(theme.border_width, color(theme.popup_border)), StrokeKind::Inside);
        p.text(Pos2::new(r.right() + theme.padding / 2.0, y), Align2::LEFT_CENTER, c.text(), font.clone(), color(theme.popup_text));
    } else if let Some((text, caret)) = input {
        // Cut to the rows the card has grown to so far.
        let p = p.with_clip_rect(head.intersect(p.clip_rect()));
        let at = Pos2::new(input_x, y - line_h / 2.0);
        p.galley(at, text, Color32::PLACEHOLDER);
        if pal.typed() {
            let caret = at + caret.to_vec2();
            p.rect_filled(Rect::from_min_size(Pos2::new(caret.x, caret.y - theme.ui_font_size / 2.0), Vec2::new(theme.cursor_width, theme.ui_font_size)), 0.0, color(theme.cursor));
        }
    }

    let (first_y, last_y) = if low { (top.y + foot, head.top() - above) } else { (head.bottom(), frame.bottom() - foot) };
    let list = Rect::from_min_max(Pos2::new(top.x + theme.border_width, first_y), Pos2::new(frame.right() - theme.border_width, last_y.max(first_y)));
    let mut buttons = Vec::new();
    if !pal.hints.is_empty() {
        let y = frame.bottom() - hints_h;
        let p = p.with_clip_rect(frame.intersect(p.clip_rect()));
        p.rect_filled(Rect::from_min_size(Pos2::new(top.x, y), Vec2::new(w, theme.border_width)), 0.0, color(theme.popup_border));
        hints_row(&p, frame.x_range(), y + rh / 2.0, &pal.hints, theme, font, &mut buttons);
    }
    let p = p.with_clip_rect(list.intersect(p.clip_rect()));
    let row_y = |i: f32| if low { list.bottom() - rh * (i + 1.0 - g.scroll.value) } else { list.top() + rh * (i - g.scroll.value) };
    let from = if low { (list, -rh, row_y(-1.0)) } else { (list, rh, row_y(0.0)) };
    *hits = Hits { card: Some(frame), rows: Some(from), poked, prompt: low, buttons, ..Hits::default() };
    // The color picker's bars run between the widest channel name and the widest value.
    let bar = pal.pick.as_ref().map(|_| {
        let width = |t: &str| p.layout_no_wrap(t.to_string(), font.clone(), Color32::PLACEHOLDER).size().x;
        (top.x + 2.0 * theme.padding + width("Saturation"), top.x + w - 2.0 * theme.padding - width("100%"))
    });
    hits.bar = bar;
    if !pal.matches.is_empty() {
        selected_row(&p, Rect::from_min_size(Pos2::new(top.x, row_y(g.sel.value)), Vec2::new(w, rh)), theme);
    }
    let first = g.scroll.value.floor() as usize;
    for (i, (item, matched)) in pal.matches.iter().enumerate().skip(first).take(rows + 1) {
        let row_top = row_y(i as f32);
        let mut job = LayoutJob::default();
        for (ci, ch) in pal.item(*item).chars().enumerate() {
            let c = if matched.binary_search(&(ci as u32)).is_ok() { theme.popup_match } else { theme.popup_text };
            job.append(ch.encode_utf8(&mut [0; 4]), 0.0, TextFormat::simple(font.clone(), color(c)));
        }
        let galley = p.layout_job(job);
        let pos = Pos2::new(top.x + theme.padding, row_top + (rh - galley.size().y) / 2.0);
        p.galley(pos, galley, color(theme.popup_text));
        if let (Some(c), Some((l, r))) = (&pal.pick, bar) {
            // The channel's gradient, the others as they are, and a knob where it stands.
            let (t, b) = (row_top + rh * 0.35, row_top + rh * 0.65);
            let mut mesh = egui::Mesh::default();
            for k in 0..=GRADIENT_STEPS {
                let f = k as f32 / GRADIENT_STEPS as f32;
                let col = picked(c.with(*item, f));
                let x = l + f * (r - l);
                mesh.colored_vertex(Pos2::new(x, t), col);
                mesh.colored_vertex(Pos2::new(x, b), col);
                if k > 0 {
                    let v = 2 * k as u32;
                    mesh.add_triangle(v - 2, v - 1, v);
                    mesh.add_triangle(v - 1, v + 1, v);
                }
            }
            p.add(egui::Shape::mesh(mesh));
            let knob = Rect::from_center_size(Pos2::new(l + c.fraction(*item) * (r - l), row_top + rh / 2.0), Vec2::new(theme.cursor_width * 3.0, rh * 0.6));
            p.rect_filled(knob, theme.radius / 3.0, color(theme.popup_text));
            p.rect_stroke(knob, theme.radius / 3.0, Stroke::new(theme.border_width, color(theme.popup_bg)), StrokeKind::Outside);
        }
        // The command's own name, for keymaps and Lua.
        if let Some(id) = pal.ids.get(*item) {
            let id = if *item == 2 { pal.poke.says().unwrap_or(id) } else { id };
            p.text(Pos2::new(top.x + w - theme.padding, row_top + rh / 2.0), Align2::RIGHT_CENTER, id, font.clone(), color(theme.popup_muted));
        }
    }
    moving
}

/// An icon, its ink centered in a square cell as wide as the line is high (icon fonts differ in how
/// wide their glyphs are and where they sit in them), from `left` around `y`; returns the cell's right.
fn icon_cell(p: &egui::Painter, left: f32, y: f32, glyph: &str, font: &FontId, c: Rgb) -> f32 {
    let g = p.layout_no_wrap(glyph.into(), font.clone(), color(c));
    let side = g.size().x.max(g.size().y);
    p.galley(Pos2::new(left + side / 2.0, y) - g.mesh_bounds.center().to_vec2(), g, Color32::PLACEHOLDER);
    left + side
}

/// A file's Nerd Font icon at `at` (left, vertical centre) in its `icon.*` color; returns where
/// the name goes.
fn draw_icon(p: &egui::Painter, at: Pos2, name: &str, dir: bool, theme: &Theme, font: &FontId) -> f32 {
    let (glyph, kind) = prowl_core::fm::icon(name, dir);
    let c = theme.icons.get(kind).copied().unwrap_or(theme.popup_text);
    icon_cell(p, at.x, at.y, glyph, font, c) + theme.padding / 3.0
}

/// A line of code in syntax colors (`hl`: the highlighted lines and which one this is), the rest
/// in `base`, cut to `width`.
fn code_line(text: &str, hl: Option<(&prowl_core::syntax::Highlighted, usize)>, mono: &FontId, base: Rgb, theme: &Theme, width: f32) -> LayoutJob {
    let runs = hl.and_then(|(h, i)| Some((h, h.lines.get(i)?)));
    let mut job = LayoutJob::default();
    match runs {
        Some((h, runs)) if !runs.is_empty() => {
            for &(s, e, cap) in runs {
                let c = cap.and_then(|i| theme.syntax_color(h.lang.highlights.capture_names()[i as usize])).unwrap_or(theme.popup_text);
                job.append(&untab(text.get(s..e).unwrap_or_default()), 0.0, TextFormat::simple(mono.clone(), color(c)));
            }
        }
        _ => job.append(&untab(text), 0.0, TextFormat::simple(mono.clone(), color(base))),
    }
    job.wrap = TextWrapping { max_width: width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    job
}

/// A context menu at `at` (moved left or up to stay in `room`): rows of label and keys, the
/// selection gliding.
#[allow(clippy::too_many_arguments)]
fn draw_menu(p: &egui::Painter, room: Rect, at: Pos2, theme: &Theme, font: &FontId, m: &Menu, g: &mut Glide, hits: &mut Hits, dt: f32) -> bool {
    let (pad, rh) = (theme.padding, theme.row_height);
    let mono = FontId::monospace(theme.ui_font_size);
    let width = |t: &str, f: &FontId| p.layout_no_wrap(t.to_string(), f.clone(), Color32::PLACEHOLDER).size().x;
    let label_w = m.items.iter().map(|i| width(i.0, font)).fold(0.0, f32::max);
    let keys_w = m.items.iter().map(|i| width(&i.2, &mono)).fold(0.0, f32::max);
    let size = Vec2::new(label_w + keys_w + 3.0 * pad, rh * m.items.len() as f32 + pad);
    let x = if at.x + size.x > room.right() { at.x - size.x } else { at.x };
    let y = if at.y + size.y > room.bottom() { at.y - size.y } else { at.y };
    let r = Rect::from_min_size(Pos2::new(x.max(room.left()), y.max(room.top())), size);
    sheet(p, r, theme);
    let moving = g.to(size.y, 0, m.selected, dt, theme);
    let top = r.top() + pad / 2.0;
    *hits = Hits { card: Some(r), rows: Some((r, rh, top)), ..Hits::default() };
    let p = p.with_clip_rect(r.shrink(theme.border_width).intersect(p.clip_rect()));
    selected_row(&p, Rect::from_min_size(Pos2::new(r.left(), top + rh * g.sel.value), Vec2::new(r.width(), rh)), theme);
    for (i, (label, _, keys)) in m.items.iter().enumerate() {
        let cy = top + rh * (i as f32 + 0.5);
        p.text(Pos2::new(r.left() + pad, cy), Align2::LEFT_CENTER, *label, font.clone(), color(theme.popup_text));
        p.text(Pos2::new(r.right() - pad, cy), Align2::RIGHT_CENTER, keys, mono.clone(), color(theme.popup_muted));
    }
    moving
}

/// A rounded key cap with `keys` in it, then `label`, from `x`; returns where it ended.
fn hint(p: &egui::Painter, x: f32, y: f32, keys: &str, label: &str, theme: &Theme, font: &FontId) -> f32 {
    let g = p.layout_no_wrap(keys.to_string(), FontId::monospace(theme.ui_font_size), color(theme.popup_text));
    let cap = Rect::from_min_size(Pos2::new(x, y - g.size().y / 2.0), g.size() + Vec2::new(theme.padding / 2.0, 0.0));
    p.rect_filled(cap, theme.radius / 2.0, color(theme.popup_key));
    p.galley(cap.min + Vec2::new(theme.padding / 4.0, 0.0), g, color(theme.popup_text));
    p.text(Pos2::new(cap.right() + theme.padding / 3.0, y), Align2::LEFT_CENTER, label, font.clone(), color(theme.popup_muted)).right()
}

/// The picker (spec M5, the design's Diagnostics artboard): a header (the title with filter chips
/// and the Buffer/Project switch, or the input), rows of icon, text, dim file and line:col with
/// the selected one barred, a strip previewing the code around the selected row, key hints.
#[allow(clippy::too_many_arguments)]
fn draw_picker(p: &egui::Painter, screen: Rect, theme: &Theme, font: &FontId, pal: &Palette, g: &mut Glide, hits: &mut Hits, dt: f32) -> bool {
    hits.buttons.clear();
    let (pad, rh, bw) = (theme.padding, theme.row_height, theme.border_width);
    let mono = FontId::monospace(theme.ui_font_size);
    let w = theme.popup_width.min(screen.width() - 2.0 * pad);
    let rows = (theme.popup_rows.max(1.0) as usize).min(pal.matches.len()).max(1);
    let line_h = p.layout_no_wrap(" ".into(), mono.clone(), Color32::PLACEHOLDER).size().y;
    let prev_n = (theme.preview_rows.max(0.0) as usize).min(pal.preview.len());
    let prev_first = pal.preview_line.map_or(0, |l| l.saturating_sub(prev_n / 2).min(pal.preview.len() - prev_n));
    let strip_h = if prev_n > 0 { prev_n as f32 * line_h + pad } else { 0.0 };
    let head_h = rh + pad / 2.0;
    let h = head_h + rh * rows as f32 + pad / 2.0 + strip_h + rh;
    let moving = g.to(h, pal.selected.saturating_sub(rows - 1), pal.selected, dt, theme);
    // The list takes what the gliding height leaves between the header and the strip and hints.
    let r = Rect::from_min_size(Pos2::new(screen.center().x - w / 2.0, screen.top() + pad), Vec2::new(w, g.height.value));
    sheet(p, r, theme);
    let p = &p.with_clip_rect(r.shrink(bw));
    let rule = |y: f32| p.rect_filled(Rect::from_min_size(Pos2::new(r.left(), y), Vec2::new(w, bw)), 0.0, color(theme.popup_border));

    // Header.
    let y = r.top() + head_h / 2.0;
    let mut x = r.left() + pad;
    let chip_h = rh - pad / 3.0;
    match pal.kind {
        Kind::Diagnostics | Kind::Locations(_) => {
            x = p.text(Pos2::new(x, y), Align2::LEFT_CENTER, pal.prompt(), font.clone(), color(theme.popup_text)).right() + pad / 2.0;
            let chips: &[(&str, usize)] = if pal.kind == Kind::Diagnostics { &[("All", 0), ("Errors", 1), ("Warnings", 2), ("Info", 3), ("Hints", 4)] } else { &[("All", 0)] };
            for &(label, sev) in chips {
                let text = p.layout_no_wrap(label.into(), font.clone(), color(theme.popup_text));
                let count = p.layout_no_wrap(pal.counts[sev].to_string(), mono.clone(), color(theme.popup_muted));
                let gap = pad / 3.0;
                let dot = if sev > 0 { theme.ui_font_size * 0.55 } else { 0.0 }; // drawn: a font's `●` may be wider than its cell
                let inner = if sev > 0 { dot + gap } else { 0.0 } + text.size().x + gap + count.size().x;
                let chip = Rect::from_min_size(Pos2::new(x, y - chip_h / 2.0), Vec2::new(inner + pad, chip_h));
                let active = pal.severity as usize == sev;
                p.rect_filled(chip, theme.radius, color(if active { theme.popup_selected } else { theme.popup_chip }));
                if active {
                    p.rect_filled(Rect::from_min_max(Pos2::new(chip.left() + theme.radius, chip.bottom() - 2.0 * bw), Pos2::new(chip.right() - theme.radius, chip.bottom())), 0.0, color(theme.popup_accent));
                }
                let mut cx = chip.left() + pad / 2.0;
                if sev > 0 {
                    p.circle_filled(Pos2::new(cx + dot / 2.0, y), dot / 2.0, color(theme.diagnostic[sev - 1]));
                    cx += dot + gap;
                }
                for g in [text, count] {
                    let gw = g.size().x;
                    p.galley(Pos2::new(cx, y - g.size().y / 2.0), g, color(theme.popup_text));
                    cx += gw + gap;
                }
                if pal.kind == Kind::Diagnostics {
                    hits.buttons.push((chip, ["picker.show_all", "picker.only_errors", "picker.only_warnings", "picker.only_info", "picker.only_hints"][sev]));
                }
                x = chip.right() + pad / 3.0;
            }
            if pal.kind == Kind::Diagnostics {
                // Buffer / Project, the current one filled with the accent.
                let segs = ["Buffer", "Project"].map(|s| p.layout_no_wrap(s.into(), font.clone(), Color32::PLACEHOLDER));
                let seg_w: Vec<f32> = segs.iter().map(|g| g.size().x + pad).collect();
                let sw = Rect::from_min_size(Pos2::new(r.right() - pad - seg_w[0] - seg_w[1] - 2.0 * bw, y - chip_h / 2.0), Vec2::new(seg_w[0] + seg_w[1] + 2.0 * bw, chip_h));
                p.rect_filled(sw, theme.radius, color(theme.bg));
                let mut sx = sw.left() + bw;
                for (i, g) in segs.into_iter().enumerate() {
                    let on = (i == 1) == pal.project;
                    let seg = Rect::from_min_size(Pos2::new(sx, sw.top() + bw), Vec2::new(seg_w[i], chip_h - 2.0 * bw));
                    if on {
                        p.rect_filled(seg, theme.radius, color(theme.popup_accent));
                    } else {
                        hits.buttons.push((seg, "picker.scope"));
                    }
                    p.galley(seg.center() - g.size() / 2.0, g, color(if on { theme.bg } else { theme.popup_muted }));
                    sx += seg_w[i];
                }
            }
        }
        _ => {
            let prompt = p.text(Pos2::new(x, y), Align2::LEFT_CENTER, pal.prompt(), font.clone(), color(theme.popup_muted));
            let input = p.text(Pos2::new(prompt.right() + pad / 2.0, y), Align2::LEFT_CENTER, &pal.input, font.clone(), color(theme.popup_text));
            p.rect_filled(Rect::from_min_size(Pos2::new(caret_x(p, input.left(), pal, font), y - theme.ui_font_size / 2.0), Vec2::new(theme.cursor_width, theme.ui_font_size)), 0.0, color(theme.cursor));
            let count = if matches!(pal.kind, Kind::Grep | Kind::FilesFind | Kind::FilesJump) { pal.matches.len().to_string() } else { format!("{} / {}", pal.matches.len(), pal.locs.len()) };
            p.text(Pos2::new(r.right() - pad, y), Align2::RIGHT_CENTER, count, mono.clone(), color(theme.popup_muted));
        }
    }
    rule(r.top() + head_h);

    // Rows.
    let top = r.top() + head_h + pad / 4.0;
    let foot = r.bottom() - rh;
    let list_bottom = foot - strip_h - pad / 4.0;
    let outer = p;
    let p = &p.with_clip_rect(Rect::from_x_y_ranges(r.x_range(), r.top() + head_h + bw..=list_bottom).intersect(p.clip_rect()));
    let row_y = |i: f32| top + rh * (i - g.scroll.value);
    (hits.card, hits.rows) = (Some(r), Some((Rect::from_x_y_ranges(r.x_range(), top..=list_bottom), rh, row_y(0.0))));
    if !pal.matches.is_empty() {
        let bar = Rect::from_min_size(Pos2::new(r.left(), row_y(g.sel.value)), Vec2::new(w, rh));
        selected_row(p, bar, theme);
    }
    let first = g.scroll.value.floor() as usize;
    for (i, (item, matched)) in pal.matches.iter().enumerate().skip(first).take(rows + 1) {
        let row_r = Rect::from_min_size(Pos2::new(r.left(), row_y(i as f32)), Vec2::new(w, rh));
        let cy = row_r.center().y;
        let loc = pal.locs.get(*item);
        let mut left = row_r.left() + pad;
        if let Some(l) = loc.filter(|l| l.sev > 0) {
            let dot = theme.ui_font_size * 0.55;
            p.circle_filled(Pos2::new(left + dot / 2.0, cy), dot / 2.0, color(theme.diagnostic[(l.sev as usize).min(4) - 1]));
            left += dot + pad / 2.0;
        } else if matches!(pal.kind, Kind::Files | Kind::Recent | Kind::Buffers | Kind::FilesFind | Kind::FilesJump | Kind::FilesVisited) {
            let path = pal.item(*item);
            let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
            left = draw_icon(p, Pos2::new(left, cy), name, path.ends_with('/') || pal.kind == Kind::FilesVisited, theme, font);
        }
        let mut right = row_r.right() - pad;
        if let Some(l) = loc {
            let cw = p.layout_no_wrap("0".into(), mono.clone(), Color32::PLACEHOLDER).size().x.max(1.0);
            let fit = (w * 0.4 / cw) as usize;
            for s in [&l.pos, &l.file] {
                if !s.is_empty() {
                    let over = (s.chars().count() + 1).saturating_sub(fit);
                    let s = if over > 1 { format!("…{}", s.chars().skip(over).collect::<String>()) } else { s.clone() };
                    right = p.text(Pos2::new(right, cy), Align2::RIGHT_CENTER, s, mono.clone(), color(theme.popup_muted)).left() - pad;
                }
            }
        }
        let mut job = LayoutJob::default();
        for (ci, ch) in pal.item(*item).chars().enumerate() {
            let c = if matched.binary_search(&(ci as u32)).is_ok() { theme.popup_match } else { theme.popup_text };
            job.append(ch.encode_utf8(&mut [0; 4]), 0.0, TextFormat::simple(font.clone(), color(c)));
        }
        job.wrap = TextWrapping { max_width: (right - left).max(0.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let g = p.layout_job(job);
        p.galley(Pos2::new(left, cy - g.size().y / 2.0), g, color(theme.popup_text));
    }

    if pal.matches.is_empty() && pal.kind == Kind::Diagnostics {
        p.text(Pos2::new(r.left() + pad, top + rh / 2.0), Align2::LEFT_CENTER, "no problems", font.clone(), color(theme.popup_muted));
    }

    // Preview strip: the code around the selected row in syntax colors (else dim), its own line
    // on the selection color.
    let p = outer;
    let mut y = list_bottom + pad / 4.0;
    if prev_n > 0 {
        rule(y);
        p.rect_filled(Rect::from_min_size(Pos2::new(r.left(), y + bw), Vec2::new(w, strip_h - bw)), 0.0, color(theme.popup_strip));
        for (i, line) in pal.preview[prev_first..prev_first + prev_n].iter().enumerate() {
            let ly = y + pad / 2.0 + line_h * i as f32;
            let at = pal.preview_line == Some(prev_first + i);
            if at {
                p.rect_filled(Rect::from_min_size(Pos2::new(r.left(), ly), Vec2::new(w, line_h)), 0.0, color(theme.popup_selected));
            }
            let base = if at || pal.preview_line.is_none() { theme.popup_text } else { theme.popup_muted };
            let g = p.layout_job(code_line(line, pal.preview_hl.as_ref().map(|h| (h, prev_first + i)), &mono, base, theme, w - 2.0 * pad));
            p.galley(Pos2::new(r.left() + pad, ly), g, color(base));
        }
        y += strip_h;
    }

    // Key hints.
    rule(y);
    hints_row(p, r.x_range(), y + rh / 2.0, &pal.hints, theme, font, &mut hits.buttons);
    moving
}

/// Key hints across `xs` centred on `y`, the last one (close) at the right; those that do not fit
/// before it are left out.
fn hints_row(p: &egui::Painter, xs: egui::Rangef, y: f32, hints: &[prowl_core::keymap::Hint], theme: &Theme, font: &FontId, buttons: &mut Vec<(Rect, &'static str)>) {
    let pad = theme.padding;
    let Some(((esc_keys, esc_label, esc_cmd), hints)) = hints.split_last() else { return };
    let ys = y - theme.row_height / 2.0..=y + theme.row_height / 2.0;
    let mono = FontId::monospace(theme.ui_font_size);
    let esc = p.layout_no_wrap(esc_label.to_string(), font.clone(), Color32::PLACEHOLDER).size().x + p.layout_no_wrap(esc_keys.clone(), mono.clone(), Color32::PLACEHOLDER).size().x + pad / 2.0 + pad / 3.0;
    let esc_x = xs.max - pad - esc;
    let end = hint(p, esc_x, y, esc_keys, esc_label, theme, font);
    buttons.push((Rect::from_x_y_ranges(esc_x..=end, ys.clone()), esc_cmd));
    let mut hx = xs.min + pad;
    for (keys, label, cmd) in hints {
        let width = p.layout_no_wrap(label.to_string(), font.clone(), Color32::PLACEHOLDER).size().x + p.layout_no_wrap(keys.clone(), mono.clone(), Color32::PLACEHOLDER).size().x + pad / 2.0 + pad / 3.0;
        if hx + width > esc_x - pad {
            break;
        }
        let end = hint(p, hx, y, keys, label, theme, font);
        buttons.push((Rect::from_x_y_ranges(hx..=end, ys.clone()), cmd));
        hx = end + pad;
    }
}

/// The file manager (yazi-style): over the whole editor with the path, then three columns
/// (parent, current, preview), then key hints. The current column's selection and scroll glide.
#[allow(clippy::too_many_arguments)]
fn draw_files(p: &egui::Painter, room: Rect, theme: &Theme, font: &FontId, fm: &FileManager, g: &mut Glide, hits: &mut Hits, image: &mut Option<(usize, egui::TextureHandle, Smooth)>, dt: f32) -> bool {
    hits.buttons.clear();
    let (pad, rh, bw) = (theme.padding, theme.row_height, theme.border_width);
    let mono = FontId::monospace(theme.ui_font_size);
    let mut r = room.shrink(2.0 * pad);
    r.min.y = room.top() + theme.tabbar_height + pad; // under the tabs, not across them
    sheet(p, r, theme);
    let p = &p.with_clip_rect(r.shrink(bw).intersect(p.clip_rect()));
    let rule_h = |y: f32| p.rect_filled(Rect::from_min_size(Pos2::new(r.left(), y), Vec2::new(r.width(), bw)), 0.0, color(theme.popup_border));

    // Header: the directory, and how many entries.
    let y = r.top() + rh / 2.0;
    let dir = prowl_core::palette::tilde(&fm.dir);
    let right = p.text(Pos2::new(r.right() - pad, y), Align2::RIGHT_CENTER, format!("{}{}{}{}", if fm.task.is_empty() { String::new() } else { format!("{}  ", fm.task) }, if fm.marked.is_empty() { String::new() } else { format!("{} marked  ", fm.marked.len()) }, fm.entries.len(), if fm.hidden { "  hidden shown" } else { "" }), mono.clone(), color(theme.popup_muted)).left();
    let head = p.layout_job(clipped(&dir, font, theme.popup_text, (right - r.left() - 3.0 * pad).max(0.0)));
    let head_right = r.left() + pad + head.size().x;
    p.galley(Pos2::new(r.left() + pad, y - head.size().y / 2.0), head, color(theme.popup_text));
    // The find or filter, after the path, with a cursor while it is typed.
    let query = fm.query();
    if let Some((what, text)) = query {
        let s = p.text(Pos2::new(head_right + pad, y), Align2::LEFT_CENTER, format!("{what}{text}"), font.clone(), color(theme.popup_match));
        if fm.typing {
            p.rect_filled(Rect::from_min_size(Pos2::new(s.right(), y - theme.ui_font_size / 2.0), Vec2::new(theme.cursor_width, theme.ui_font_size)), 0.0, color(theme.cursor));
        }
    }
    rule_h(r.top() + rh);
    let foot = r.bottom() - rh;
    rule_h(foot);
    hints_row(p, r.x_range(), foot + rh / 2.0, &fm.hints, theme, font, &mut hits.buttons);

    // Columns.
    let body = Rect::from_x_y_ranges(r.x_range(), r.top() + rh + bw..=foot);
    let parts: f32 = theme.files_columns.iter().map(|c| c.max(0.0)).sum::<f32>().max(1.0);
    let mut x = body.left();
    let cols: Vec<Rect> = theme
        .files_columns
        .iter()
        .map(|c| {
            let w = body.width() * c.max(0.0) / parts;
            let col = Rect::from_x_y_ranges(x..=x + w, body.y_range());
            x += w;
            col
        })
        .collect();
    for c in &cols[1..] {
        p.rect_filled(Rect::from_min_size(Pos2::new(c.left(), body.top()), Vec2::new(bw, body.height())), 0.0, color(theme.popup_border));
    }
    let rows = ((body.height() - pad / 2.0) / rh).floor().max(1.0) as usize;
    // What is shown of each entry fades in when it changes; the git signs keep their own place.
    if g.detail.1 != fm.look.detail {
        g.detail = (Smooth { target: 1.0, ..Smooth::default() }, fm.look.detail);
    }
    let fading = g.detail.0.step(dt, theme.popup_anim_ms);
    let shown = g.detail.0.value;
    let sign_w = p.layout_no_wrap("M".into(), mono.clone(), Color32::PLACEHOLDER).size().x + pad;
    // The selected row stays near the middle once the list is longer than the column.
    let first = |sel: usize, n: usize| sel.saturating_sub(rows / 2).min(n.saturating_sub(rows));
    let entry = |p: &egui::Painter, col: Rect, top: f32, e: &prowl_core::fm::Entry, detail: Detail| {
        let c = e.git.color(theme).unwrap_or(if e.dir { theme.files_dir } else { theme.popup_text });
        // Marked (Space): the name in the accent color, a bar at the column's right edge.
        let marked = col == cols[1] && !fm.marked.is_empty() && fm.marked.contains(&fm.dir.join(&e.name));
        let c = if marked {
            p.rect_filled(Rect::from_min_size(Pos2::new(col.right() - theme.cursor_width, top), Vec2::new(theme.cursor_width, rh)), 0.0, color(theme.popup_accent));
            theme.popup_accent
        } else {
            c
        };
        let x = draw_icon(p, Pos2::new(col.left() + pad, top + rh / 2.0), &e.name, e.dir, theme, font);
        // Its git sign, at the right.
        let sign = if col == cols[1] && !fm.legacy { e.git.sign() } else { "" };
        let mut right = col.right() - pad;
        if !sign.is_empty() {
            right = p.text(Pos2::new(right, top + rh / 2.0), Align2::RIGHT_CENTER, sign, mono.clone(), color(e.git.color(theme).unwrap_or(c))).left() - pad;
        }
        let text = e.detail(detail);
        if !text.is_empty() {
            let edge = if col == cols[1] { right.min(col.right() - pad - sign_w) } else { right };
            let faint = if col == cols[1] { color(theme.popup_muted).gamma_multiply(shown) } else { color(theme.popup_muted) };
            let d = p.layout_no_wrap(text, mono.clone(), faint);
            // Too narrow for both: the name matters more.
            if d.size().x < (edge - x) / 2.0 {
                right = edge - d.size().x;
                p.galley(Pos2::new(right, top + (rh - d.size().y) / 2.0), d, faint);
                right -= pad;
            }
        }
        // The query's match in the current column in the match color.
        let mut job = clipped(&e.name, font, c, (right - x).max(0.0));
        if let Some(m) = query.filter(|q| col == cols[1] && !q.1.is_empty()).and_then(|q| prowl_core::fm::filter_match(&e.name, q.1)) {
            let wrap = job.wrap;
            job = LayoutJob::default();
            for (range, sc) in [(0..m.start, c), (m.clone(), theme.popup_match), (m.end..e.name.len(), c)] {
                job.append(&e.name[range], 0.0, TextFormat::simple(font.clone(), color(sc)));
            }
            job.wrap = wrap;
        }
        let g = p.layout_job(job);
        p.galley(Pos2::new(x, top + (rh - g.size().y) / 2.0), g, color(c));
    };
    let top = body.top() + pad / 4.0;

    // Parent, with the current directory marked.
    let pc = &p.with_clip_rect(cols[0].intersect(p.clip_rect()));
    let pf = first(fm.parent_sel.unwrap_or(0), fm.parent.len());
    for (i, e) in fm.parent.iter().enumerate().skip(pf).take(rows + 1) {
        let row_top = top + rh * (i - pf) as f32;
        if Some(i) == fm.parent_sel {
            pc.rect_filled(Rect::from_min_size(Pos2::new(cols[0].left(), row_top), Vec2::new(cols[0].width(), rh)).shrink2(Vec2::new(pad / 2.0, 0.0)), theme.row_radius, color(theme.popup_chip));
        }
        entry(pc, cols[0], row_top, e, Detail::None);
    }

    // Current, the selection and scroll gliding.
    let same = g.sel.target == fm.selected as f32 && !g.snap;
    let mut moving = fading | g.to(0.0, first(fm.selected, fm.entries.len()), fm.selected, dt, theme);
    let cc = &p.with_clip_rect(cols[1].intersect(p.clip_rect()));
    let row_y = |i: f32| top + rh * (i - g.scroll.value);
    (hits.card, hits.rows, hits.cols) = (Some(r), Some((cols[1], rh, row_y(0.0))), Some([cols[0], cols[1], cols[2]]));
    if !fm.entries.is_empty() {
        let bar = Rect::from_min_size(Pos2::new(cols[1].left() + bw, row_y(g.sel.value)), Vec2::new(cols[1].width() - bw, rh));
        selected_row(cc, bar, theme);
    }
    let cf = g.scroll.value.floor().max(0.0) as usize;
    for (i, e) in fm.entries.iter().enumerate().skip(cf).take(rows + 2) {
        entry(cc, cols[1], row_y(i as f32), e, fm.look.detail);
    }
    if fm.entries.is_empty() {
        cc.text(Pos2::new(cols[1].left() + pad, top + rh / 2.0), Align2::LEFT_CENTER, "empty", font.clone(), color(theme.popup_muted));
    }

    // Preview.
    let vc = &p.with_clip_rect(cols[2].intersect(p.clip_rect()));
    g.seek.target = fm.scroll as f32;
    if !same {
        g.seek.value = g.seek.target; // another entry's
    }
    moving |= g.seek.step(dt, theme.cursor_anim_ms);
    let from = g.seek.value.max(0.0);
    let vf = from as usize;
    match &fm.preview {
        Preview::Dir(es) => {
            for (i, e) in es.iter().enumerate().skip(vf).take(rows + 2) {
                entry(vc, cols[2], top + rh * (i as f32 - from), e, Detail::None);
            }
        }
        Preview::Text(lines) => {
            let mut y = top + pad / 4.0;
            for (i, l) in lines.iter().enumerate().skip(vf) {
                if y > body.bottom() {
                    break;
                }
                let g = vc.layout_job(code_line(l, fm.preview_hl.as_ref().map(|h| (h, i)), &mono, theme.popup_doc, theme, (cols[2].width() - 2.0 * pad).max(0.0)));
                let gh = g.size().y;
                if i == vf {
                    y -= gh * from.fract();
                }
                vc.galley(Pos2::new(cols[2].left() + pad, y), g, color(theme.popup_doc));
                y += gh;
            }
        }
        Preview::Note(n) => {
            vc.text(Pos2::new(cols[2].left() + pad, top + rh / 2.0), Align2::LEFT_CENTER, n, font.clone(), color(theme.popup_muted));
        }
        Preview::Archive(listing) => match listing.found.get() {
            Some(Ok(es)) => {
                for (i, (depth, e)) in es.iter().enumerate().skip(vf).take(rows + 2) {
                    let col = cols[2].with_min_x(cols[2].left() + pad * *depth as f32);
                    entry(vc, col, top + rh * (i as f32 - from), e, Detail::Size);
                }
            }
            found => {
                let note = found.and_then(|r| r.as_ref().err()).map_or("loading…", |e| e);
                vc.text(Pos2::new(cols[2].left() + pad, top + rh / 2.0), Align2::LEFT_CENTER, note, font.clone(), color(theme.popup_muted));
            }
        },
        Preview::Image(cell) => match cell.get() {
            None => {
                vc.text(Pos2::new(cols[2].left() + pad, top + rh / 2.0), Align2::LEFT_CENTER, "loading…", font.clone(), color(theme.popup_muted));
            }
            Some(Err(e)) => {
                vc.text(Pos2::new(cols[2].left() + pad, top + rh / 2.0), Align2::LEFT_CENTER, e, font.clone(), color(theme.popup_muted));
            }
            Some(Ok(img)) => {
                // Uploaded once per picture, then it fades in.
                let key = std::sync::Arc::as_ptr(cell) as usize;
                if image.as_ref().is_none_or(|i| i.0 != key) {
                    let size = [img.width() as usize, img.height() as usize];
                    let opts = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
                    *image = Some((key, vc.ctx().load_texture("files preview", egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), opts), Smooth::default()));
                }
                if let Some((_, tex, fade)) = image {
                    fade.target = 1.0;
                    moving |= fade.step(dt, theme.popup_anim_ms);
                    // Fitted to the column, never past its own pixels.
                    let area = Rect::from_min_max(Pos2::new(cols[2].left() + pad, top + pad / 2.0), Pos2::new(cols[2].right() - pad, body.bottom() - pad / 2.0));
                    let size = Vec2::new(img.width() as f32, img.height() as f32) / vc.ctx().pixels_per_point();
                    let s = (area.width() / size.x).min(area.height() / size.y).clamp(0.0, 1.0);
                    let rect = Rect::from_min_size(Pos2::new(area.center().x - size.x * s / 2.0, area.top()), size * s);
                    vc.image(tex.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE.gamma_multiply(fade.value));
                }
            }
        },
    }
    moving
}

/// A pane's tab bar between frames.
#[derive(Clone, Default)]
struct TabBar {
    /// The shown tab's pill: its left (from the first tab's) and width.
    pill: [Smooth; 2],
    /// Where the first tab starts.
    inset: Smooth,
    /// The first tab in view, and how far the tabs moved to the left for it (points).
    first: usize,
    scroll: Smooth,
    tabs: Vec<TabFade>,
    /// "6 more": how many, its fade and its x (from the strip's left).
    more: (usize, Smooth, Smooth),
    drawn: bool,
}

/// A tab's fades: in view (one that does not fit is not), under the pointer, unsaved.
#[derive(Clone, Default)]
struct TabFade {
    buf: usize,
    seen: Smooth,
    lit: Smooth,
    dirty: Smooth,
}

/// Which tabs are in view, `shown` among them, moving the least from `first`: all when they fit in
/// `room` (`gap` apart), else as many as leave `more` free after them.
fn tabs_in_view(widths: &[f32], gap: f32, first: usize, shown: usize, room: f32, more: f32) -> std::ops::Range<usize> {
    let n = widths.len();
    let span = |a: usize, b: usize| widths[a..b].iter().map(|w| w + gap).sum::<f32>();
    if span(0, n) <= room + gap {
        return 0..n;
    }
    let room = room - more;
    let mut first = first.min(shown);
    while first < shown && span(first, shown + 1) > room {
        first += 1;
    }
    let mut end = (shown + 1).min(n);
    while end < n && span(first, end + 1) <= room {
        end += 1;
    }
    while end == n && first > 0 && span(first - 1, end) <= room {
        first -= 1;
    }
    first..end
}

/// Each pane's tab bar: names, the shown one on a pill that glides to it, a tick between two that
/// rest, a dot after an unsaved one, a × on the one under the pointer. Those that do not fit are
/// behind "6 more". True while anything moves.
#[allow(clippy::too_many_arguments)]
fn draw_tabs(bars: &mut Vec<TabBar>, hits: &mut Vec<(Rect, usize, usize, Rect)>, more_hits: &mut Vec<(Rect, usize)>, p: &egui::Painter, ppp: f32, theme: &Theme, tabs: Tabs, dt: f32) -> bool {
    hits.clear();
    more_hits.clear();
    bars.resize(tabs.panes.len(), Default::default());
    let pointer = Pos2::new(tabs.pointer[0], tabs.pointer[1]) / ppp;
    let (pad, fs, bw) = (theme.padding, theme.ui_font_size, theme.border_width);
    let font = FontId::proportional(fs);
    let gap = pad / 2.0;
    let (cross, dot) = (1.4 * fs, fs); // the room the × and the dot take after the name
    let mut moving = false;
    for ((vi, buf, r, range, text_x), bar) in tabs.panes.iter().zip(bars) {
        let list = &tabs.bufs[range.clone()];
        let Some(shown) = list.iter().position(|b| b == buf) else { continue };
        let strip = Rect::from_min_size(Pos2::new(r[0], r[1]) / ppp, Vec2::new(r[2], r[3]) / ppp);
        p.rect_filled(strip, 0.0, color(theme.tabbar_bg));
        hairline(p, Pos2::new(strip.left(), strip.bottom() - bw), strip.width(), false, color(theme.split_border), theme);
        let p = p.with_clip_rect(strip);
        // A tab's name is over the text it names.
        bar.inset.target = if *text_x > 0.0 { text_x / ppp - pad } else { inset(theme) };
        let snap = !std::mem::replace(&mut bar.drawn, true);
        let glide = |s: &mut Smooth, ms: f32| {
            if snap {
                s.value = s.target;
            }
            s.step(dt, ms)
        };
        moving |= glide(&mut bar.inset, theme.cursor_anim_ms);

        let old = std::mem::take(&mut bar.tabs);
        bar.tabs.extend(list.iter().map(|&b| old.iter().find(|t| t.buf == b).cloned().unwrap_or(TabFade { buf: b, ..Default::default() })));
        // The icon in a square cell (icon fonts differ in width), as `draw_icon` does.
        let galleys: Vec<_> = list
            .iter()
            .map(|&b| {
                let (name, _, (glyph, kind)) = &tabs.names[b];
                let icon = p.layout_no_wrap(glyph.to_string(), font.clone(), color(theme.icons.get(*kind).copied().unwrap_or(theme.tabbar_text)));
                (icon, p.layout_no_wrap(name.clone(), font.clone(), Color32::PLACEHOLDER))
            })
            .collect();
        let side = |icon: &egui::Galley| icon.size().x.max(icon.size().y);
        let rest: Vec<f32> = galleys.iter().zip(list).map(|((icon, text), &b)| side(icon) + pad / 3.0 + text.size().x + 2.0 * pad + if tabs.names[b].1 { dot } else { 0.0 }).collect();
        let room = strip.width() - bar.inset.target - pad - cross;
        let more_w = |n: usize| p.layout_no_wrap(format!("{n} more"), font.clone(), color(theme.tabbar_text));
        let view = tabs_in_view(&rest, gap, bar.first, shown, room, more_w(list.len()).size().x + 2.0 * pad);
        bar.first = view.start;
        bar.scroll.target = rest[..view.start].iter().map(|w| w + gap).sum();
        moving |= glide(&mut bar.scroll, theme.scroll_anim_ms);

        let h = (2.0 * fs).min(strip.height());
        let (top, cy) = (strip.center().y - h / 2.0, strip.center().y);
        let radius = if theme.rounded { h / 2.0 } else { 0.0 };
        let start = strip.left() + bar.inset.value - bar.scroll.value;
        let rects: Vec<Rect> = rest
            .iter()
            .enumerate()
            .scan(start, |x, (i, w)| {
                let t = &mut bar.tabs[i];
                let dirty = tabs.names[list[i]].1;
                let at = *x;
                let after = |t: &TabFade| (dot * t.dirty.value).max(cross * t.lit.value);
                let base = w - if dirty { dot } else { 0.0 };
                let under = Rect::from_min_size(Pos2::new(at, strip.top()), Vec2::new(base + after(t), strip.height())).contains(pointer);
                t.lit.target = (under && view.contains(&i)) as u8 as f32;
                (t.seen.target, t.dirty.target) = (view.contains(&i) as u8 as f32, dirty as u8 as f32);
                for s in [&mut t.seen, &mut t.lit, &mut t.dirty] {
                    moving |= glide(s, theme.popup_anim_ms);
                }
                let r = Rect::from_min_size(Pos2::new(at, top), Vec2::new(base + after(t), h));
                *x = r.right() + gap;
                Some(r)
            })
            .collect();
        [bar.pill[0].target, bar.pill[1].target] = [rects[shown].left() - start, rects[shown].width()];
        moving |= glide(&mut bar.pill[0], theme.cursor_anim_ms) | glide(&mut bar.pill[1], theme.cursor_anim_ms);
        let pill = Rect::from_min_size(Pos2::new(start + bar.pill[0].value, top), Vec2::new(bar.pill[1].value, h));
        p.rect_filled(pill, radius, color(theme.tabbar_active).gamma_multiply(bar.tabs[shown].seen.value));
        // A tick fades as the pill or the pointer comes to one of its sides.
        let tick = |x: f32, a: f32| {
            let off = (pill.left() - x).max(x - pill.right());
            let a = a * ((off - gap / 2.0) / gap).clamp(0.0, 1.0);
            p.rect_filled(Rect::from_center_size(Pos2::new(x, cy), Vec2::new(bw, h * 0.44)), 0.0, color(theme.split_border).gamma_multiply(a));
        };

        for (i, (icon, text)) in galleys.into_iter().enumerate() {
            let (r, t) = (rects[i], &bar.tabs[i]);
            if t.seen.value == 0.0 {
                continue;
            }
            let mut p = p.clone();
            p.multiply_opacity(t.seen.value);
            let on = ((pill.right().min(r.right()) - pill.left().max(r.left())) / r.width()).clamp(0.0, 1.0);
            p.rect_filled(r, radius, color(theme.tabbar_hover).gamma_multiply(t.lit.value * (1.0 - on)));
            let c = color(theme.tabbar_text).lerp_to_gamma(color(theme.tabbar_active_text), on.max(t.lit.value));
            let cell = side(&icon);
            let x = r.left() + pad + cell + pad / 3.0;
            p.galley(Pos2::new(r.left() + pad + cell / 2.0, cy) - icon.mesh_bounds.center().to_vec2(), icon, Color32::PLACEHOLDER);
            let end = x + text.size().x;
            p.galley(Pos2::new(x, cy - text.size().y / 2.0), text, c);
            let d = 0.2 * fs;
            p.circle_filled(Pos2::new(end + dot - d, cy), d, color(theme.tabbar_accent).gamma_multiply(t.dirty.value * (1.0 - t.lit.value)));
            let close = Rect::from_center_size(Pos2::new(r.right() - pad + 0.35 * fs - 0.6 * fs, cy), Vec2::splat(1.2 * fs));
            if t.lit.value > 0.0 {
                p.rect_filled(close, if theme.rounded { close.height() / 2.0 } else { 0.0 }, color(theme.tabbar_close_hover).gamma_multiply(t.lit.value));
                let a = Vec2::splat(0.2 * fs);
                for a in [a, Vec2::new(a.x, -a.y)] {
                    p.line_segment([close.center() - a, close.center() + a], Stroke::new(1.5 * bw, color(theme.tabbar_close).gamma_multiply(t.lit.value)));
                }
            }
            if i + 1 < view.end {
                let next = &bar.tabs[i + 1];
                tick(r.right() + gap / 2.0, t.seen.value * (1.0 - t.lit.value.max(next.lit.value)));
            }
            if view.contains(&i) {
                // Up to the next tab, so that the pointer is always on one.
                hits.push((r.with_max_x(r.right() + gap).with_min_y(strip.top()).with_max_y(strip.bottom()).intersect(strip), *vi, list[i], close));
            }
        }

        let hidden = list.len() - view.len();
        let (count, fade, x) = &mut bar.more;
        if hidden > 0 {
            *count = hidden;
            x.target = rects[view.end - 1].right() + gap - strip.left() + bar.scroll.value - bar.scroll.target;
        }
        fade.target = (hidden > 0) as u8 as f32;
        if fade.value == 0.0 {
            x.value = x.target;
        }
        moving |= glide(x, theme.scroll_anim_ms) | glide(fade, theme.popup_anim_ms);
        if fade.value > 0.0 {
            let g = more_w(*count);
            let r = Rect::from_min_size(Pos2::new(strip.left() + x.value, top), Vec2::new(g.size().x + 2.0 * pad, h));
            let lit = r.contains(pointer);
            tick(r.left() - gap / 2.0, fade.value * (1.0 - bar.tabs[view.end - 1].lit.value));
            if lit {
                p.rect_filled(r, radius, color(theme.tabbar_hover).gamma_multiply(fade.value));
            }
            p.galley_with_override_text_color(r.center() - g.size() / 2.0, g, color(if lit { theme.tabbar_active_text } else { theme.tabbar_text }).gamma_multiply(fade.value));
            if hidden > 0 {
                more_hits.push((r, *vi));
            }
        }
    }
    moving
}

/// A pane the chrome draws whole, a Markdown preview or a build buffer: its buffer, where
/// (physical pixels: x, y, w, h), what it shows, and for a preview the line of its source's
/// cursor (the preview follows it).
pub struct PreviewPane<'a> {
    pub buf: usize,
    pub rect: [f32; 4],
    pub kind: PaneKind<'a>,
    pub cursor: Option<usize>,
    /// What is selected of a preview's text (chars), and its moving end.
    pub sel: Option<(std::ops::Range<usize>, usize)>,
}

pub enum PaneKind<'a> {
    Preview(&'a mut prowl_core::markdown::Preview),
    Build(&'a mut prowl_core::build::Build),
    /// The git buffer, and the key menu waiting for its next key.
    Git(&'a mut prowl_core::git::Git),
    /// A debug pane (side or console), and the session it shows.
    Debug(&'a prowl_core::debug::Debug, &'a mut prowl_core::debug::Pane),
    Dashboard(&'a mut prowl_core::dashboard::Dashboard),
}

/// The preview's own text state: textures of its pictures (by decode, with their fade), the
/// links drawn (rect, buffer, link), and each block's top, reused between frames.
#[derive(Default)]
struct PreviewState {
    images: std::collections::HashMap<usize, (egui::TextureHandle, Smooth)>,
    seen: Vec<usize>,
    links: Vec<(Rect, usize, usize)>,
    /// The texts of previews as laid out, for the mouse and the selection's cursor.
    texts: Vec<Laid>,
    /// The selection's cursor, gliding: the preview it is in, and where on its page.
    caret: Option<(usize, Smooth, Smooth)>,
    /// Prowl's icon on the start page, and the size it was drawn at (physical pixels).
    icon: Option<(u32, egui::TextureHandle)>,
    tops: Vec<f32>,
}

/// A piece of a preview's text as drawn: its buffer, where it starts in the buffer's text (its tabs
/// are drawn as spaces when it is `code`), and its galley drawn at `at`.
struct Laid {
    buf: usize,
    start: usize,
    code: bool,
    at: Pos2,
    galley: std::sync::Arc<egui::Galley>,
}

const BOLD: &str = "prowl-bold";
const ITALIC: &str = "prowl-italic";

fn md_font(size: f32, style: u8) -> FontId {
    use prowl_core::markdown::{CODE, EMPHASIS, STRONG, SUB, SUP};
    let size = if style & (SUB | SUP) != 0 { size * 0.75 } else { size };
    match style {
        s if s & CODE != 0 => FontId::monospace(size * 0.875),
        s if s & STRONG != 0 => FontId::new(size, egui::FontFamily::Name(BOLD.into())),
        s if s & EMPHASIS != 0 => FontId::new(size, egui::FontFamily::Name(ITALIC.into())),
        _ => FontId::proportional(size),
    }
}

/// Spans as one wrapped paragraph `width` wide in `base` (or bold, for headings), with the char
/// range of each link added to `links`.
fn spans_job(spans: &[prowl_core::markdown::Span], size: f32, style: u8, base: Rgb, theme: &Theme, width: f32, links: &mut Vec<(std::ops::Range<usize>, usize)>) -> LayoutJob {
    use prowl_core::markdown::{CODE, EMPHASIS, STRIKE, STRONG, SUB, SUP};
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let mut at = 0;
    for s in spans {
        let st = s.style | style;
        let c = if s.link.is_some() { theme.md_link } else if st & CODE != 0 { theme.md_code } else { base };
        let mut f = TextFormat::simple(md_font(size, st), color(c));
        f.line_height = Some((size * 1.5).round());
        f.valign = if st & SUP != 0 { egui::Align::TOP } else if st & SUB != 0 { egui::Align::BOTTOM } else { egui::Align::Center };
        // Bold and italic: the bold face slanted.
        f.italics = st & STRONG != 0 && st & EMPHASIS != 0;
        if st & CODE != 0 {
            (f.background, f.background_corner_radius) = (color(theme.md_code_bg), egui::CornerRadius::same((theme.radius / 2.0) as u8));
            f.background_margin = egui::Margin::symmetric(3, 0);
        }
        if st & STRIKE != 0 {
            f.strikethrough = Stroke::new(1.0, color(c));
        }
        let n = s.text.chars().count();
        if let Some(l) = s.link {
            links.push((at..at + n, l));
        }
        at += n;
        job.append(&s.text, 0.0, f);
    }
    job
}

/// Where the links of a galley drawn at `origin` are: a rect per link per row.
fn link_rects(g: &egui::Galley, origin: Pos2, links: &[(std::ops::Range<usize>, usize)], buf: usize, out: &mut Vec<(Rect, usize, usize)>) {
    if links.is_empty() {
        return;
    }
    let mut ci = 0;
    for row in &g.rows {
        let mut cur: Option<(Rect, usize)> = None;
        for gl in &row.glyphs {
            let r = Rect::from_min_size(origin + row.pos.to_vec2() + Vec2::new(gl.pos.x, 0.0), Vec2::new(gl.advance_width, row.size.y));
            match (links.iter().find(|l| l.0.contains(&ci)).map(|l| l.1), &mut cur) {
                (Some(l), Some((acc, cl))) if *cl == l => *acc = acc.union(r),
                (Some(l), _) => {
                    if let Some((acc, cl)) = cur.take() {
                        out.push((acc, buf, cl));
                    }
                    cur = Some((r, l));
                }
                (None, _) => {
                    if let Some((acc, cl)) = cur.take() {
                        out.push((acc, buf, cl));
                    }
                }
            }
            ci += 1;
        }
        if let Some((acc, cl)) = cur {
            out.push((acc, buf, cl));
        }
        ci += row.ends_with_newline as usize;
    }
}

/// The job centered on its wrap width (HTML `align="center"`): drawn at the column's middle.
fn centered(mut job: LayoutJob, center: bool) -> LayoutJob {
    if center {
        job.halign = egui::Align::Center;
    }
    job
}

/// A picture's size, the width it asked for (else its own pixels) fitted to `max`; or, while it
/// has no pixels, a note with its alt text (loading, or the error).
fn pic_layout(p: &egui::Painter, pic: &prowl_core::markdown::Pic, max: f32, ppp: f32, theme: &Theme) -> Result<Vec2, std::sync::Arc<egui::Galley>> {
    if let Some(Ok(img)) = pic.image.get() {
        let own = Vec2::new(img.width() as f32, img.height() as f32) / ppp;
        let w = pic.width.unwrap_or(own.x).min(max).max(1.0);
        return Ok(own * (w / own.x));
    }
    let note = match pic.image.get() {
        Some(Err(e)) => format!("{} ({e})", pic.alt),
        _ => format!("{} (loading…)", pic.alt),
    };
    Err(p.layout(note, FontId::proportional(theme.md_font_size), color(theme.md_muted), max.max(1.0)))
}

/// Draws a picture laid out by `pic_layout` at `at`: uploaded once, then fading in. True while it fades.
fn draw_pic(p: &egui::Painter, st: &mut PreviewState, pic: &prowl_core::markdown::Pic, l: Result<Vec2, std::sync::Arc<egui::Galley>>, at: Pos2, theme: &Theme, dt: f32) -> bool {
    let (size, img) = match (l, pic.image.get()) {
        (Ok(size), Some(Ok(img))) => (size, img),
        (Err(note), _) => {
            p.galley(at, note, Color32::PLACEHOLDER);
            return false;
        }
        _ => return false,
    };
    let key = std::sync::Arc::as_ptr(&pic.image) as usize;
    st.seen.push(key);
    let (tex, fade) = st.images.entry(key).or_insert_with(|| {
        let opts = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
        let px = [img.width() as usize, img.height() as usize];
        (p.ctx().load_texture("markdown image", egui::ColorImage::from_rgba_unmultiplied(px, img.as_raw()), opts), Smooth::default())
    });
    fade.target = 1.0;
    let moving = fade.step(dt, theme.popup_anim_ms);
    p.image(tex.id(), Rect::from_min_size(at, size), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE.gamma_multiply(fade.value));
    moving
}

/// Column widths that fit in `room`: columns narrower than an equal share of it keep their width,
/// the wider ones share what is left equally.
fn fit_columns(natural: &[f32], words: &[f32], room: f32) -> Vec<f32> {
    let words = if words.iter().sum::<f32>() <= room { words } else { &[] };
    let mut fixed = vec![None; natural.len()];
    loop {
        let mut rest: Vec<f32> = natural.iter().zip(&fixed).filter(|(_, f)| f.is_none()).map(|(w, _)| *w).collect();
        rest.sort_by(f32::total_cmp);
        let mut left = room - fixed.iter().flatten().sum::<f32>();
        let mut share = f32::INFINITY;
        for (i, w) in rest.iter().enumerate() {
            let even = left / (rest.len() - i) as f32;
            if *w > even {
                share = even;
                break;
            }
            left -= w;
        }
        // A column its share would break inside a word keeps the word's width; the others share again.
        let Some((c, w)) = words.iter().enumerate().find(|(c, w)| fixed[*c].is_none() && **w > share) else {
            return natural.iter().zip(&fixed).map(|(w, f)| f.unwrap_or(w.min(share))).collect();
        };
        fixed[c] = Some(*w);
    }
}

/// `job` with the matches of a preview's search behind its text, the one the search is at (block
/// `block`, counted on in `nth`) in its own color; and the char that one starts at.
fn mark_found(job: LayoutJob, find: Option<&prowl_core::markdown::Find>, block: usize, nth: &mut usize, theme: &Theme) -> (LayoutJob, Option<usize>) {
    let hits = find.map(|f| f.hits(&job.text)).unwrap_or_default();
    if hits.is_empty() {
        return (job, None);
    }
    let first = std::mem::replace(nth, *nth + hits.len());
    let current = find.filter(|f| f.at.0 == block).and_then(|f| f.at.1.checked_sub(first)).filter(|i| *i < hits.len());
    let at = current.map(|i| job.text[..hits[i].start].chars().count());
    (marked(job, &hits, |i| if Some(i) == current { theme.search_current } else { theme.search_match }), at)
}

/// `job` with a background behind the byte ranges `hits`, each in the color `c` gives it.
fn marked(job: LayoutJob, hits: &[std::ops::Range<usize>], c: impl Fn(usize) -> Rgb) -> LayoutJob {
    let mut out = LayoutJob { wrap: job.wrap, halign: job.halign, ..Default::default() };
    for s in &job.sections {
        let (mut at, end) = (s.byte_range.start.0, s.byte_range.end.0);
        while at < end {
            // Up to where a match starts or ends.
            let hit = hits.iter().position(|h| h.contains(&at));
            let to = hit.map_or_else(|| hits.iter().map(|h| h.start).find(|h| *h > at).unwrap_or(end), |i| hits[i].end).min(end);
            let mut f = s.format.clone();
            if let Some(i) = hit {
                f.background = color(c(i));
            }
            out.append(&job.text[at..to], 0.0, f);
            at = to;
        }
    }
    out
}

/// `job`, the piece of a preview's text that starts at char `start`, with the part of it that is
/// in `sel` marked. `raw` is a code line as the text has it: with its tabs.
fn mark_selected(job: LayoutJob, start: usize, raw: Option<&str>, sel: &std::ops::Range<usize>, theme: &Theme) -> LayoutJob {
    let byte = |c: usize| {
        let c = c.saturating_sub(start);
        let c = raw.map_or(c, |r| prowl_core::markdown::drawn_col(r, c));
        job.text.char_indices().nth(c).map_or(job.text.len(), |(b, _)| b)
    };
    let r = byte(sel.start)..byte(sel.end);
    if sel.end <= start || r.is_empty() { job } else { marked(job, &[r], |_| theme.selection) }
}

/// A Markdown preview (GitHub's look): blocks in a column at most `markdown.max_width` wide,
/// scrolled smoothly, following the source's cursor; fades and rises in when opened. True
/// while anything moves.
fn draw_preview(p: &egui::Painter, area: Rect, theme: &Theme, pane: &mut PreviewPane, st: &mut PreviewState, dt: f32) -> bool {
    use prowl_core::markdown::{Alert, Kind, Marker, STRONG};
    let PaneKind::Preview(pv) = &mut pane.kind else { return false };
    let (fs, pad) = (theme.md_font_size, theme.padding);
    let line_h = (fs * 1.5).round();
    let first = pv.fade.value == 0.0 && !pv.closing;
    pv.fade.target = if pv.closing { 0.0 } else { 1.0 };
    let mut moving = pv.fade.step(dt, theme.popup_anim_ms);
    for d in &mut pv.details {
        d.anim.target = (d.open != d.flipped) as u8 as f32;
        moving |= d.anim.step(dt, theme.popup_anim_ms);
    }
    let mut p = p.with_clip_rect(area.intersect(p.clip_rect()));
    p.multiply_opacity(pv.fade.value);
    let width = (area.width() - 4.0 * pad).min(theme.md_max_width).max(fs * 4.0);
    let left = area.center().x - width / 2.0;
    let top = area.top() + 2.0 * pad - pv.scroll.value + (1.0 - pv.fade.value) * pad / 2.0;
    let visible = |y: f32, h: f32| y + h >= area.top() && y <= area.bottom();
    let step = fs * 1.8; // a list level's indent
    let bar = (3.0 * theme.border_width).max(3.0);
    let ppp = p.ctx().pixels_per_point();
    let mut links = Vec::new();
    // The block the selection's moving end is in is laid out even out of view, to scroll to it.
    let moving_end = pane.sel.as_ref().map(|s| s.1);
    let end_in = moving_end.filter(|_| pv.reveal).and_then(|h| pv.block_of(h));
    let from = st.texts.len();
    // The search's match it is at, and how far down it is.
    let mut seek = pv.find.as_ref().filter(|f| f.seek).map(|f| (f.at.0, None));
    let mut in_view = None;
    let mut y = 0.0;
    st.tops.clear();
    let mut heights = std::mem::take(&mut pv.heights);
    if std::mem::replace(&mut pv.laid, (width, fs)) != (width, fs) {
        heights.clear();
    }
    heights.resize(pv.blocks.len(), -1.0); // not drawn yet
    for (i, b) in pv.blocks.iter().enumerate() {
        // Inside a closed `<details>`: nothing; inside one opening: space and opacity growing,
        // the block cut to that space.
        let k = pv.shown(i);
        if k == 0.0 {
            st.tops.push(y);
            continue;
        }
        if let Some(prev) = i.checked_sub(1).map(|j| &pv.blocks[j]) {
            y += k * match (&prev.kind, &b.kind) {
                (_, Kind::Heading(..)) => fs * 1.5,
                (Kind::AlertTitle(_), _) => fs * 0.4,
                _ if b.indent > 0 && prev.indent > 0 && b.group == prev.group => fs * 0.25,
                _ => fs,
            };
        }
        st.tops.push(y);
        let x = left + b.quote as f32 * (bar + pad) + b.indent as f32 * step;
        let w = (left + width - x).max(fs);
        let (ty, mut h) = (top + y, line_h);
        // Out of view and drawn before: only its height counts. Pictures still change theirs.
        let pictures = !pv.images.is_empty() && matches!(b.kind, Kind::Image(_) | Kind::Table(..));
        if heights[i] >= 0.0 && seek.is_none_or(|s| s.0 != i) && end_in != Some(i) && !pictures && !visible(ty, heights[i]) {
            y += k * heights[i];
            continue;
        }
        let mut nth = 0;
        let mut starts = pv.starts.get(i).into_iter().flatten().copied();
        // A piece's job with the search's matches and the selection marked, and where it starts.
        let mut mark = |job: LayoutJob, raw: Option<&str>| {
            let (mut job, hit) = mark_found(job, pv.find.as_ref(), i, &mut nth, theme);
            let start = starts.next().unwrap_or(0);
            if let Some((sel, _)) = &pane.sel {
                job = mark_selected(job, start, raw, sel, theme);
            }
            (job, hit, start)
        };
        let laid = |start: usize, code: bool, at: Pos2, galley: &std::sync::Arc<egui::Galley>| Laid { buf: pane.buf, start, code, at, galley: galley.clone() };
        let mut found = |g: &egui::Galley, at: f32, c: Option<usize>| {
            if let (Some(c), Some(s)) = (c, &mut seek) {
                s.1 = Some(at - top + g.pos_from_cursor(egui::text::CCursor::new(c)).top());
            }
        };
        let mut p = p.clone();
        if k < 1.0 {
            p.set_clip_rect(p.clip_rect().intersect(Rect::everything_above(ty + k * heights[i].max(0.0))));
            p.multiply_opacity(k);
        }
        let alert_color = |a: Alert| theme.md_alert[a as usize];
        let base = if b.quote > 0 && b.alert.is_none() { theme.md_muted } else { theme.md_text };
        links.clear();
        match &b.kind {
            Kind::Heading(level, spans) => {
                let size = theme.md_headings[(*level as usize).clamp(1, 6) - 1];
                let (job, hit, start) = mark(spans_job(spans, size, STRONG, theme.md_heading, theme, w, &mut links), None);
                let g = p.layout_job(centered(job, b.center));
                found(&g, ty, hit);
                h = g.size().y;
                let at = Pos2::new(if b.center { x + w / 2.0 } else { x }, ty);
                st.texts.push(laid(start, false, at, &g));
                if visible(ty, h) {
                    link_rects(&g, at, &links, pane.buf, &mut st.links);
                    p.galley(at, g, Color32::PLACEHOLDER);
                }
                if *level <= 2 {
                    h += fs * 0.3;
                    p.rect_filled(Rect::from_min_size(Pos2::new(x, ty + h), Vec2::new(w, theme.border_width)), 0.0, color(theme.md_border));
                    h += theme.border_width;
                }
            }
            Kind::Text(spans) => {
                let (job, hit, start) = mark(spans_job(spans, fs, 0, base, theme, w, &mut links), None);
                let g = p.layout_job(centered(job, b.center));
                found(&g, ty, hit);
                h = g.size().y;
                let at = Pos2::new(if b.center { x + w / 2.0 } else { x }, ty);
                st.texts.push(laid(start, false, at, &g));
                if visible(ty, h) {
                    link_rects(&g, at, &links, pane.buf, &mut st.links);
                    p.galley(at, g, Color32::PLACEHOLDER);
                }
            }
            Kind::Code(text, hl) => {
                // Long lines wrap (decision 0008), anywhere, each row `lh` high.
                let mono = FontId::monospace(fs * 0.875);
                let lh = (fs * 1.35).round();
                let inner = (w - 2.0 * pad).max(fs);
                let mut ly = ty + pad;
                let mut rows = Vec::new();
                for (li, l) in text.split('\n').enumerate() {
                    let (mut job, hit, start) = mark(code_line(l, hl.as_ref().map(|h| (h, li)), &mono, theme.md_code, theme, inner), Some(l));
                    job.wrap = egui::text::TextWrapping { max_width: inner, break_anywhere: true, ..Default::default() };
                    job.sections.iter_mut().for_each(|s| s.format.line_height = Some(lh));
                    let g = p.layout_job(job);
                    found(&g, ly, hit);
                    let gh = g.size().y.max(lh);
                    st.texts.push(laid(start, true, Pos2::new(x + pad, ly), &g));
                    if visible(ly, gh) {
                        rows.push((ly, g));
                    }
                    ly += gh;
                }
                h = ly + pad - ty;
                if visible(ty, h) {
                    p.rect_filled(Rect::from_min_size(Pos2::new(x, ty), Vec2::new(w, h)), theme.radius, color(theme.md_code_bg));
                    for (ly, g) in rows {
                        p.galley(Pos2::new(x + pad, ly), g, Color32::PLACEHOLDER);
                    }
                }
            }
            Kind::Rule => {
                h = (fs * 0.25).round().max(1.0);
                p.rect_filled(Rect::from_min_size(Pos2::new(x, ty), Vec2::new(w, h)), 0.0, color(theme.md_border));
            }
            Kind::Table(align, rows, header) => {
                // Columns as wide as their widest cell; when the table is too wide the widest wrap (`fit_columns`).
                let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
                let cell_job = |spans: &[_], r: usize, wrap: f32, links: &mut Vec<_>| spans_job(spans, fs, if r == 0 && *header { STRONG } else { 0 }, base, theme, wrap, links);
                // A cell holding a picture shows it instead of text.
                fn pic(cell: &[prowl_core::markdown::Span]) -> Option<&prowl_core::markdown::Pic> {
                    cell.iter().find_map(|s| s.pic.as_deref())
                }
                let (mut natural, mut words) = (vec![0.0f32; cols], vec![0.0f32; cols]); // and each column's widest word
                for (r, row) in rows.iter().enumerate() {
                    for (c, cell) in row.iter().enumerate() {
                        let cw = match pic(cell) {
                            Some(pc) => pic_layout(&p, pc, f32::INFINITY, ppp, theme).map_or_else(|g| g.size().x, |s| s.x),
                            None => {
                                let g = p.layout_job(cell_job(cell, r, f32::INFINITY, &mut Vec::new()));
                                for word in g.rows.iter().flat_map(|row| row.glyphs.split(|g| g.chr.is_whitespace())) {
                                    if let [a, ..] = word {
                                        words[c] = words[c].max(word[word.len() - 1].max_x() - a.pos.x + 2.0 * pad);
                                    }
                                }
                                g.size().x
                            }
                        };
                        natural[c] = natural[c].max(cw + 2.0 * pad);
                    }
                }
                let widths = fit_columns(&natural, &words, w);
                let x = if b.center { x + (w - widths.iter().sum::<f32>()) / 2.0 } else { x };
                let mut ry = ty;
                for (r, row) in rows.iter().enumerate() {
                    let mut cell_links: Vec<Vec<_>> = vec![Vec::new(); row.len()];
                    let gs: Vec<_> = row
                        .iter()
                        .enumerate()
                        .map(|(c, cell)| {
                            let inner = (widths[c] - 2.0 * pad).max(1.0);
                            match pic(cell) {
                                Some(pc) => Err((pc, pic_layout(&p, pc, inner, ppp, theme))),
                                None => {
                                    let (job, hit, start) = mark(cell_job(cell, r, inner, &mut cell_links[c]), None);
                                    let g = p.layout_job(job);
                                    found(&g, ry, hit);
                                    Ok((g, start))
                                }
                            }
                        })
                        .collect();
                    type Text = std::sync::Arc<egui::Galley>;
                    let size = |g: &Result<(Text, usize), (_, Result<Vec2, Text>)>| match g {
                        Ok((g, _)) => g.size(),
                        Err((_, l)) => l.as_ref().map_or_else(|g| g.size(), |s| *s),
                    };
                    let rh = gs.iter().map(|g| size(g).y).fold(line_h, f32::max) + pad / 2.0;
                    if visible(ry, rh) || end_in == Some(i) {
                        let mut cx = x;
                        for (c, g) in gs.into_iter().enumerate() {
                            let gsize = size(&g);
                            let cw = widths[c];
                            let cell = Rect::from_min_size(Pos2::new(cx, ry), Vec2::new(cw, rh));
                            if r == 0 && *header {
                                p.rect_filled(cell, 0.0, color(theme.md_table_header));
                            }
                            p.rect_stroke(cell, 0.0, Stroke::new(theme.border_width, color(theme.md_border)), StrokeKind::Middle);
                            let gx = match align.get(c).copied().flatten() {
                                Some(1) => cell.right() - pad - gsize.x,
                                Some(0) => cell.center().x - gsize.x / 2.0,
                                _ => cell.left() + pad,
                            };
                            let at = Pos2::new(gx, ry + (rh - gsize.y) / 2.0);
                            match g {
                                Ok((g, start)) => {
                                    st.texts.push(laid(start, false, at, &g));
                                    link_rects(&g, at, &cell_links[c], pane.buf, &mut st.links);
                                    p.galley(at, g, Color32::PLACEHOLDER);
                                }
                                Err((pc, l)) => moving |= draw_pic(&p, st, pc, l, at, theme, dt),
                            }
                            cx += cw;
                        }
                    }
                    ry += rh;
                }
                h = ry - ty;
            }
            Kind::Image(pic) => {
                let l = pic_layout(&p, pic, w, ppp, theme);
                let size = l.as_ref().map_or_else(|g| g.size(), |s| *s);
                h = size.y;
                if visible(ty, h) {
                    let px = if b.center { x + (w - size.x) / 2.0 } else { x };
                    moving |= draw_pic(&p, st, pic, l, Pos2::new(px, ty), theme, dt);
                } else {
                    st.seen.push(std::sync::Arc::as_ptr(&pic.image) as usize); // keep its texture while scrolled away
                }
            }
            Kind::AlertTitle(a) => {
                let c = color(alert_color(*a));
                let font = FontId::new(fs, egui::FontFamily::Name(BOLD.into()));
                let icon = match a {
                    Alert::Note => "\u{f05a}",
                    Alert::Tip => "\u{f0eb}",
                    Alert::Important => "\u{f075}",
                    Alert::Warning => "\u{f071}",
                    Alert::Caution => "\u{f06a}",
                };
                let r = p.text(Pos2::new(x, ty + line_h / 2.0), Align2::LEFT_CENTER, icon, font.clone(), c);
                p.text(Pos2::new(x + r.width().max(r.height()) + pad / 2.0, ty + line_h / 2.0), Align2::LEFT_CENTER, a.title(), font, c);
            }
            Kind::Summary(d, link, spans) => {
                // A triangle that turns as it opens, then the summary; the whole row is clickable.
                let open = pv.details.get(*d).map_or(1.0, |d| d.anim.value);
                let tri = fs * 0.35;
                let c = Pos2::new(x + tri, ty + line_h / 2.0);
                let rot = egui::emath::Rot2::from_angle(open * std::f32::consts::FRAC_PI_2);
                let pts = [Vec2::new(-0.5, -0.8), Vec2::new(0.9, 0.0), Vec2::new(-0.5, 0.8)].map(|v| c + rot * v * tri);
                p.add(egui::Shape::convex_polygon(pts.to_vec(), color(base), Stroke::NONE));
                let tx = x + 3.0 * tri;
                let (job, hit, start) = mark(spans_job(spans, fs, 0, base, theme, (w - 3.0 * tri).max(fs), &mut links), None);
                let g = p.layout_job(job);
                found(&g, ty, hit);
                h = g.size().y.max(line_h);
                st.links.push((Rect::from_min_size(Pos2::new(x, ty), Vec2::new(3.0 * tri + g.size().x, h)), pane.buf, *link));
                st.texts.push(laid(start, false, Pos2::new(tx, ty), &g));
                p.galley(Pos2::new(tx, ty), g, Color32::PLACEHOLDER);
            }
        }
        // Quote bars, joined to the block above when it is in the same quote.
        for q in 0..b.quote {
            let joined = i > 0 && pv.blocks[i - 1].quote > q && pv.blocks[i - 1].group == b.group;
            let y0 = if joined { st.tops[i - 1] } else { y };
            let bx = left + q as f32 * (bar + pad);
            let c = b.alert.map_or(theme.md_quote, alert_color);
            p.rect_filled(Rect::from_min_max(Pos2::new(bx, top + y0), Pos2::new(bx + bar, ty + h)), 0.0, color(c));
        }
        // The list item's bullet, number or checkbox, left of its first line.
        if let Some(m) = b.marker
            && visible(ty, line_h)
        {
            let cy = ty + line_h / 2.0;
            let font = FontId::proportional(fs);
            match m {
                Marker::Bullet(d) => {
                    p.text(Pos2::new(x - step / 2.0, cy), Align2::CENTER_CENTER, ["•", "◦", "▪"][(d as usize).min(2)], font, color(base));
                }
                Marker::Number(n) => {
                    p.text(Pos2::new(x - fs * 0.4, cy), Align2::RIGHT_CENTER, format!("{n}."), font, color(base));
                }
                Marker::Task(done) => {
                    let r = Rect::from_center_size(Pos2::new(x - step / 2.0, cy), Vec2::splat((fs * 0.85).round()));
                    if done {
                        p.rect_filled(r, theme.radius / 2.0, color(theme.md_check));
                        let s = r.width();
                        let pts = [r.left_top() + Vec2::new(0.22, 0.52) * s, r.left_top() + Vec2::new(0.42, 0.72) * s, r.left_top() + Vec2::new(0.78, 0.3) * s];
                        p.line(pts.to_vec(), Stroke::new(theme.border_width * 2.0, color(theme.md_bg)));
                    } else {
                        p.rect_stroke(r, theme.radius / 2.0, Stroke::new(theme.border_width, color(theme.md_muted)), StrokeKind::Inside);
                    }
                }
            }
        }
        if in_view.is_none() && ty + h > area.top() {
            in_view = Some(i);
        }
        heights[i] = h;
        y += k * h;
    }
    pv.heights = heights;
    pv.top = in_view.unwrap_or(0);
    pv.height = y + 4.0 * pad;
    pv.page = area.height();
    pv.line = line_h;
    // The text in view, from the first piece that starts there.
    let shown = |l: &&Laid| visible(l.at.y, l.galley.size().y);
    let texts = &st.texts[from..];
    let begin = texts.iter().filter(shown).find(|l| l.at.y >= area.top()).or_else(|| texts.iter().find(shown)).map_or(0, |l| l.start);
    let end = texts.iter().rfind(shown).map_or(begin, |l| l.start + l.galley.job.text.chars().count() + 1);
    pv.view = begin..end;
    // The selection's cursor, at the edge of its moving end.
    let caret = pane.sel.as_ref().zip(moving_end).and_then(|((sel, _), head)| {
        let after = head + 1 == sel.end && sel.len() > 1;
        let l = texts.iter().rfind(|l| l.start <= head)?;
        let col = head - l.start;
        let col = match pv.blocks.iter().zip(&pv.starts).find_map(|(b, s)| s.iter().position(|s| *s == l.start).map(|i| (b, i))) {
            Some((b, i)) if l.code => match &b.kind {
                Kind::Code(t, _) => prowl_core::markdown::drawn_col(t.split('\n').nth(i)?, col + after as usize),
                _ => col,
            },
            _ => col + after as usize,
        };
        let r = l.galley.pos_from_cursor(egui::text::CCursor { index: egui::text::CharIndex(col), prefer_next_row: !after });
        Some(r.translate(l.at.to_vec2()))
    });
    match caret {
        Some(r) => {
            let to = [r.left() - left, r.top() - top];
            let (_, cx, cy) = match &mut st.caret {
                Some(c) if c.0 == pane.buf => c,
                c => c.insert((pane.buf, Smooth { value: to[0], target: to[0] }, Smooth { value: to[1], target: to[1] })),
            };
            (cx.target, cy.target) = (to[0], to[1]);
            moving |= cx.step(dt, theme.cursor_anim_ms) | cy.step(dt, theme.cursor_anim_ms);
            p.rect_filled(Rect::from_min_size(Pos2::new(left + cx.value, top + cy.value), Vec2::new(theme.cursor_width, r.height())), 0.0, color(theme.cursor));
            if pv.reveal {
                let (t, b) = (to[1] + 2.0 * pad, to[1] + r.height() + 2.0 * pad); // on the page, as `scroll` counts
                if t < pv.scroll.target + line_h {
                    pv.scroll.target = t - line_h;
                } else if b > pv.scroll.target + pv.page - line_h {
                    pv.scroll.target = b + line_h - pv.page;
                }
                pv.reveal = end_in.is_some_and(|b| pv.shown(b) < 1.0); // its details may still be opening
            }
        }
        None if st.caret.as_ref().is_some_and(|c| c.0 == pane.buf) => st.caret = None,
        None => {}
    }
    // A `#heading` link scrolls to its heading; the source's cursor moving to another block
    // brings that block into view (a third down the pane) when it is out of it.
    let follow = pane.cursor.and_then(|l| pv.block_at(l));
    let target = match pv.goto.take() {
        Some(b) => st.tops.get(b).map(|t| t - pad),
        None if follow != pv.followed => {
            pv.followed = follow;
            follow.and_then(|b| st.tops.get(b)).filter(|&&t| first || t < pv.scroll.target || t > pv.scroll.target + pv.page - 4.0 * line_h).map(|t| t - pv.page / 3.0)
        }
        None => None,
    };
    if let Some(t) = target {
        pv.scroll.target = t;
    }
    if let Some((b, Some(t))) = seek {
        if t < pv.scroll.target || t > pv.scroll.target + pv.page - 4.0 * line_h {
            pv.scroll.target = t - pv.page / 3.0;
        }
        let open = pv.shown(b) == 1.0; // its details may still be opening above it
        pv.find.iter_mut().for_each(|f| f.seek = !open);
    }
    pv.scroll.target = pv.scroll.target.clamp(0.0, (pv.height - pv.page).max(0.0));
    if first {
        pv.scroll.value = pv.scroll.target;
    }
    moving | pv.scroll.step(dt, theme.scroll_anim_ms)
}

/// A key cap: `key` in mono, colors `[bg, fg]`, its left edge at `x`, centered on `y`. Its width.
fn key_cap(p: &egui::Painter, x: f32, y: f32, key: &str, theme: &Theme, [bg, fg]: [Rgb; 2]) -> f32 {
    let g = p.layout_no_wrap(key.to_string(), FontId::monospace(theme.ui_font_size * 0.85), color(fg));
    let r = Rect::from_min_size(Pos2::new(x, y - g.size().y / 2.0 - 1.0), g.size() + Vec2::new(theme.padding, 2.0));
    p.rect_filled(r, theme.radius / 2.0, color(bg));
    p.galley(Pos2::new(x + theme.padding / 2.0, r.top() + 1.0), g, Color32::PLACEHOLDER);
    r.width()
}

/// Key caps with what they do, from `x`, `gap` apart; one that would not end before `right` is
/// left out with the rest. Returns where the last one ended.
#[allow(clippy::too_many_arguments)]
fn key_hints(p: &egui::Painter, mut x: f32, right: f32, y: f32, hints: &[(&str, &str)], gap: f32, theme: &Theme, [bg, fg]: [Rgb; 2]) -> f32 {
    let mut end = x;
    for (key, what) in hints {
        let label = p.layout_no_wrap(what.to_string(), FontId::proportional((theme.ui_font_size * 0.85).round()), color(fg));
        let cap = p.layout_no_wrap(key.to_string(), FontId::monospace(theme.ui_font_size * 0.85), Color32::PLACEHOLDER).size().x + theme.padding;
        let lx = x + cap + theme.padding / 3.0;
        if lx + label.size().x > right {
            break;
        }
        key_cap(p, x, y, key, theme, [bg, fg]);
        end = lx + label.size().x;
        p.galley(Pos2::new(lx, y - label.size().y / 2.0), label, Color32::PLACEHOLDER);
        x = end + gap;
    }
    end
}

/// A build buffer (design artboard "Build"): the build system and the five steps with their
/// keys, a note when the build file changed since configuring, targets, options and tests on the
/// left, and the step's output on the right under its status and progress, problems marked and
/// their paths clickable. Fades and rises in like the preview. True while anything moves.
fn draw_build(p: &egui::Painter, area: Rect, theme: &Theme, buf: usize, b: &mut prowl_core::build::Build, links: &mut Vec<(Rect, usize, usize)>, dt: f32) -> bool {
    use prowl_core::build::{BUTTON, FILE, Step, System};
    b.fade.target = 1.0;
    let mut moving = b.fade.step(dt, theme.popup_anim_ms);
    let mut p = p.with_clip_rect(area.intersect(p.clip_rect()));
    p.multiply_opacity(b.fade.value);
    let (pad, fs, rad) = (theme.padding, theme.ui_font_size, theme.radius);
    let font = FontId::proportional(fs);
    let mono = FontId::monospace(fs);
    let small = FontId::proportional((fs * 0.85).round());
    let stroke = Stroke::new(theme.border_width, color(theme.build_border));
    let inner = area.shrink(pad).translate(Vec2::new(0.0, (1.0 - b.fade.value) * pad / 2.0));

    // Toolbar: the build system, then the steps as buttons with their keys.
    let bh = (fs * 2.4).round();
    let mid = inner.top() + bh / 2.0;
    let names = [System::Meson, System::Cmake].map(|s| (s, p.layout_no_wrap(s.name().into(), font.clone(), Color32::PLACEHOLDER).size().x + 2.0 * pad));
    let seg = Rect::from_min_size(inner.min, Vec2::new(names.iter().map(|n| n.1).sum::<f32>() + 6.0, bh));
    p.rect_filled(seg, rad, color(theme.build_panel));
    p.rect_stroke(seg, rad, stroke, StrokeKind::Inside);
    let mut x = seg.left() + 3.0;
    for (k, (s, w)) in names.into_iter().enumerate() {
        let on = s == b.system;
        if !on && b.switchable {
            links.push((Rect::from_min_size(Pos2::new(x, seg.top()), Vec2::new(w, bh)), buf, BUTTON + 6 + k));
        }
        if on {
            p.rect_filled(Rect::from_min_size(Pos2::new(x, seg.top() + 3.0), Vec2::new(w, bh - 6.0)), rad * 0.75, color(theme.build_accent));
        }
        let f = if on { FontId::new(fs, egui::FontFamily::Name(BOLD.into())) } else { font.clone() };
        p.text(Pos2::new(x + w / 2.0, mid), Align2::CENTER_CENTER, s.name(), f, color(if on { theme.build_on_accent } else { theme.build_muted }));
        x += w;
    }
    x = seg.right() + pad;
    // The steps, then Config (`build.edit`); button i runs `BUTTONS[i]` when clicked.
    let keys = ["c", "b", "t", "r", "x", "e"];
    let icons = ["\u{f013}", "\u{f0ad}", "\u{f0c3}", "\u{f04b}", "\u{f1f8}", "\u{f044}"];
    let names = Step::ALL.map(Step::name);
    let side = p.layout_no_wrap(icons[0].into(), font.clone(), Color32::PLACEHOLDER).size().y;
    let key_w = |k: &str| p.layout_no_wrap(k.into(), FontId::monospace(fs * 0.85), Color32::PLACEHOLDER).size().x + pad;
    // Without the icons when the pane is too narrow for them.
    let need: f32 = (0..keys.len()).map(|i| p.layout_no_wrap(names.get(i).copied().unwrap_or("Config").into(), font.clone(), Color32::PLACEHOLDER).size().x + key_w(keys[i]) + side + 3.0 * pad).sum();
    let iw = if x + need - pad / 2.0 <= inner.right() { side + pad / 3.0 } else { 0.0 };
    for i in 0..keys.len() {
        let label = p.layout_no_wrap(names.get(i).copied().unwrap_or("Config").into(), font.clone(), color(theme.build_text));
        let w = iw + label.size().x + key_w(keys[i]) + 2.0 * pad;
        let r = Rect::from_min_size(Pos2::new(x, inner.top()), Vec2::new(w, bh));
        let on = b.step.is_some_and(|s| s as usize == i);
        links.push((r, buf, BUTTON + i));
        p.rect_filled(r, rad, color(if on { theme.build_key_bg } else { theme.build_panel }));
        p.rect_stroke(r, rad, stroke, StrokeKind::Inside);
        if on {
            p.rect_filled(Rect::from_min_max(Pos2::new(r.left() + rad, r.bottom() - 2.0), Pos2::new(r.right() - rad, r.bottom())), 0.0, color(theme.build_accent));
        }
        let mut cx = r.left() + pad * 0.75;
        if iw > 0.0 {
            icon_cell(&p, cx, mid, icons[i], &font, theme.build_accent);
        }
        cx += iw;
        let lw = label.size().x;
        p.galley(Pos2::new(cx, mid - label.size().y / 2.0), label, Color32::PLACEHOLDER);
        cx += lw + pad / 2.0;
        key_cap(&p, cx, mid, keys[i], theme, [if on { theme.build_panel } else { theme.build_key_bg }, theme.build_muted]);
        x = r.right() + pad / 2.0;
    }
    // Chips from the right, the last left out first: the build directory (a click lists the
    // others), build type, standard, compiler.
    let mut cx = inner.right();
    let dir = format!("{}/", b.dir.file_name().unwrap_or_default().to_string_lossy());
    let kind = b.options.iter().find(|o| o.0 == "buildtype" || o.0 == "CMAKE_BUILD_TYPE").map(|o| o.1.clone()).filter(|v| !v.is_empty() && v != "none");
    let chips = [(Some(dir), b.system == System::Meson), (kind, false), (prowl_core::build::standard(&b.options), false), (b.compiler.clone(), false)];
    for (chip, click) in chips.iter().filter_map(|(c, click)| Some((c.as_ref()?, *click))) {
        let g = p.layout_no_wrap(chip.clone(), small.clone(), color(theme.build_muted));
        let w = g.size().x + 2.0 * pad;
        if cx - w < x {
            break;
        }
        let r = Rect::from_min_size(Pos2::new(cx - w, mid - fs * 0.85), Vec2::new(w, fs * 1.7));
        if click {
            links.push((r, buf, BUTTON + 8));
        }
        p.rect_filled(r, if theme.rounded { r.height() / 2.0 } else { 0.0 }, color(theme.build_panel));
        p.galley(Pos2::new(r.left() + pad, mid - g.size().y / 2.0), g, Color32::PLACEHOLDER);
        cx = r.left() - pad / 2.0;
    }
    let mut y = inner.top() + bh + pad;

    // The build file changed since configuring.
    if b.stale {
        let h = (fs * 2.4).round();
        let r = Rect::from_min_size(Pos2::new(inner.left(), y), Vec2::new(inner.width(), h));
        p.rect_filled(r, rad, color(theme.build_warn).gamma_multiply(0.08));
        p.rect_stroke(r, rad, Stroke::new(theme.border_width, color(theme.build_warn).gamma_multiply(0.3)), StrokeKind::Inside);
        let file = match b.system {
            System::Meson => "meson.build",
            System::Cmake => "CMakeLists.txt",
        };
        let f = p.text(Pos2::new(r.left() + pad, r.center().y), Align2::LEFT_CENTER, file, font.clone(), color(theme.build_warn));
        p.text(Pos2::new(f.right() + pad / 2.0, r.center().y), Align2::LEFT_CENTER, "changed since the last configure.", font.clone(), color(theme.build_muted));
        let mut kx = r.right() - pad;
        for (k, what) in [("e", "edit"), ("c", "reconfigure")] {
            let g = p.layout_no_wrap(what.into(), small.clone(), color(theme.build_muted));
            let g_w = g.size().x;
            kx -= g_w;
            p.galley(Pos2::new(kx, r.center().y - g.size().y / 2.0), g, Color32::PLACEHOLDER);
            let kw = p.layout_no_wrap(k.into(), FontId::monospace(fs * 0.85), Color32::PLACEHOLDER).size().x + pad;
            kx -= kw + pad / 3.0;
            key_cap(&p, kx, r.center().y, k, theme, [theme.build_key_bg, theme.build_muted]);
            links.push((Rect::from_min_max(Pos2::new(kx, r.top()), Pos2::new(kx + kw + pad / 3.0 + g_w, r.bottom())), buf, BUTTON + if k == "e" { 5 } else { 0 }));
            kx -= pad;
        }
        y = r.bottom() + pad;
    }

    // Left column: targets, options, tests.
    let rh = (fs * 2.0).round();
    let lw = (inner.width() * 0.28).clamp(fs * 12.0, fs * 24.0);
    let bottom = inner.bottom();
    let panel = |p: &egui::Painter, top: f32, rows: usize, fill: bool, title: &str| {
        let h = if fill { bottom - top } else { pad * 1.5 + rh * (rows.max(1) as f32 + 0.8) };
        let r = Rect::from_min_size(Pos2::new(inner.left(), top), Vec2::new(lw, h.max(rh)));
        p.rect_filled(r, rad, color(theme.build_panel));
        p.text(Pos2::new(r.left() + pad, r.top() + pad), Align2::LEFT_TOP, title.to_uppercase(), small.clone(), color(theme.build_muted));
        r
    };
    let row_y = |r: &Rect, i: usize| r.top() + pad + rh * (i as f32 + 0.8) + rh / 2.0;
    let none = |p: &egui::Painter, r: &Rect, what: &str| {
        p.text(Pos2::new(r.left() + pad, row_y(r, 0)), Align2::LEFT_CENTER, what, small.clone(), color(theme.build_muted));
    };
    let configured = !b.targets.is_empty() || !b.options.is_empty();
    let r = panel(&p, y, b.targets.len(), false, "Targets");
    let pc = p.with_clip_rect(r.intersect(p.clip_rect()));
    for (i, (name, kind, _)) in b.targets.iter().enumerate() {
        let cy = row_y(&r, i);
        let k = match kind.as_str() {
            "executable" => theme.build_kinds[0],
            "test" => theme.build_kinds[2],
            _ => theme.build_kinds[1],
        };
        pc.rect_filled(Rect::from_center_size(Pos2::new(r.left() + pad + 4.0, cy), Vec2::splat(8.0)), theme.radius / 3.0, color(k));
        let end = pc.text(Pos2::new(r.right() - pad, cy), Align2::RIGHT_CENTER, kind, small.clone(), color(theme.build_muted)).left();
        cut_at(&pc, r.left() + pad + 16.0, end - pad, cy, name, &mono, theme.build_text);
    }
    if b.targets.is_empty() {
        none(&pc, &r, if configured { "none" } else { "not configured: press c" });
    }
    let r = panel(&p, r.bottom() + pad, b.options.len(), false, "Options");
    let pc = p.with_clip_rect(r.intersect(p.clip_rect()));
    for (i, (name, value)) in b.options.iter().enumerate() {
        let cy = row_y(&r, i);
        let g = pc.layout_no_wrap(value.clone(), FontId::monospace(fs * 0.9), color(theme.build_text));
        let vr = Rect::from_min_size(Pos2::new(r.right() - pad - g.size().x - pad, cy - g.size().y / 2.0 - 2.0), g.size() + Vec2::new(pad, 4.0));
        cut_at(&pc, r.left() + pad, vr.left() - pad / 2.0, cy, name, &font, theme.build_muted);
        pc.rect_filled(vr, rad / 2.0, color(theme.build_key_bg));
        pc.galley(vr.min + Vec2::new(pad / 2.0, 2.0), g, Color32::PLACEHOLDER);
    }
    if b.options.is_empty() {
        none(&pc, &r, "none");
    }
    let r = panel(&p, r.bottom() + pad, b.tests.len(), true, "Tests");
    let pc = p.with_clip_rect(r.intersect(p.clip_rect()));
    for (i, (name, pass)) in b.tests.iter().enumerate() {
        let cy = row_y(&r, i);
        let c = match pass {
            Some(true) => theme.build_ok,
            Some(false) => theme.build_error,
            None => theme.build_muted,
        };
        pc.circle_filled(Pos2::new(r.left() + pad + 4.0, cy), 4.0, color(c));
        cut_at(&pc, r.left() + pad + 16.0, r.right() - pad, cy, name, &mono, theme.build_text);
    }
    if b.tests.is_empty() {
        none(&pc, &r, "none");
    }

    // Right: the step's status, progress and output.
    let out_r = Rect::from_min_max(Pos2::new(inner.left() + lw + pad, y), inner.max);
    p.rect_filled(out_r, rad, color(theme.build_panel));
    let (status, sc) = {
        let o = b.output.lock().expect("build output");
        match (b.step, o.done) {
            (None, _) => ("Ready".to_string(), theme.build_muted),
            (Some(s), None) => (["Configuring…", "Building…", "Testing…", "Running…", "Cleaning…"][s as usize].to_string(), theme.build_accent),
            (Some(s), Some((Some(0), _))) => (format!("{} finished", s.name()), theme.build_ok),
            (Some(s), Some((Some(c), _))) => (format!("{} failed (exit {c})", s.name()), theme.build_error),
            (Some(s), Some((None, _))) => (format!("{} stopped", s.name()), theme.build_warn),
        }
    };
    let ty = out_r.top() + pad * 1.2;
    let st = p.text(Pos2::new(out_r.left() + 1.5 * pad, ty), Align2::LEFT_TOP, &status, FontId::new(fs, egui::FontFamily::Name(BOLD.into())), color(sc));
    let done = b.output.lock().expect("build output").done;
    if let Some((d, t)) = b.progress {
        let pct = 100 * d / t.max(1);
        let text = if t == 100 { format!("{pct}%") } else { format!("[{d}/{t}] {pct}%") }; // Make gives a percentage only
        p.text(Pos2::new(st.right() + pad, ty), Align2::LEFT_TOP, text, font.clone(), color(theme.build_muted));
    }
    let (errors, warnings) = (b.problems.iter().filter(|p| p.error).count(), b.problems.iter().filter(|p| !p.error).count());
    let mut right = format!("{errors} error{}   {warnings} warning{}", if errors == 1 { "" } else { "s" }, if warnings == 1 { "" } else { "s" });
    if let Some((_, secs)) = done {
        right += &format!("   {secs:.1} s");
    }
    p.text(Pos2::new(out_r.right() - 1.5 * pad, ty), Align2::RIGHT_TOP, right, font.clone(), color(theme.build_muted));
    // The bar: ninja's progress, full when done, in the status color.
    let bar = Rect::from_min_size(Pos2::new(out_r.left() + 1.5 * pad, ty + (fs * 1.8).round()), Vec2::new(out_r.width() - 3.0 * pad, 6.0));
    p.rect_filled(bar, theme.radius / 2.0, color(theme.build_key_bg));
    let frac = match (done, b.progress) {
        (Some(_), _) if b.step.is_some() => 1.0,
        (_, Some((d, t))) => d as f32 / t.max(1) as f32,
        _ => 0.0,
    };
    if frac > 0.0 {
        p.rect_filled(Rect::from_min_size(bar.min, Vec2::new(bar.width() * frac, bar.height())), theme.radius / 2.0, color(sc));
    }
    let sep = bar.bottom() + pad;
    p.rect_filled(Rect::from_min_size(Pos2::new(out_r.left(), sep), Vec2::new(out_r.width(), theme.border_width)), 0.0, color(theme.build_border));
    let foot_h = (fs * 2.4).round();
    let foot = out_r.bottom() - foot_h;
    p.rect_filled(Rect::from_min_size(Pos2::new(out_r.left(), foot), Vec2::new(out_r.width(), theme.border_width)), 0.0, color(theme.build_border));
    let (fy, fr) = (foot + foot_h / 2.0, out_r.right() - 1.5 * pad);
    let end = key_hints(&p, out_r.left() + 1.5 * pad, fr, fy, &[("n", "next problem"), ("p", "previous"), ("Enter", "jump to source"), ("C-c", "stop")], 1.5 * pad, theme, [theme.build_key_bg, theme.build_muted]);
    let note = p.layout_no_wrap("click a path to open it".into(), small.clone(), color(theme.build_muted));
    if fr - note.size().x > end + 1.5 * pad {
        p.galley(Pos2::new(fr - note.size().x, fy - note.size().y / 2.0), note, Color32::PLACEHOLDER);
    }

    // The output, scrolled; problems on a tinted strip with a bar (the current one's in the accent).
    let view = Rect::from_min_max(Pos2::new(out_r.left(), sep + pad / 2.0), Pos2::new(out_r.right(), foot - pad / 2.0));
    let lh = (fs * 1.55).round();
    let o = b.output.lock().expect("build output");
    let tx = view.left() + 1.5 * pad;
    // Long lines wrap at a character count: the output font is monospace.
    // shortcut: a tab or a wide character counts as one column, so such a line may wrap a row later than counted; measure rows by layout if compiler output shows it.
    let cw = p.layout_no_wrap("0".into(), mono.clone(), Color32::PLACEHOLDER).size().x.max(1.0);
    let cols = (((view.right() - 1.5 * pad - tx) / cw).floor() as usize).max(8);
    if cols != b.cols || b.rows.len() > o.lines.len() {
        (b.cols, b.rows) = (cols, Vec::new());
    }
    for l in &o.lines[b.rows.len()..] {
        let end = b.rows.last().copied().unwrap_or(0) + l.chars().count().div_ceil(cols).max(1);
        b.rows.push(end);
    }
    let start = |rows: &[usize], i: usize| if i == 0 { 0 } else { rows[i - 1] };
    b.height = b.rows.last().copied().unwrap_or(0) as f32 * lh + pad;
    b.page = view.height();
    b.line = lh;
    let max = (b.height - b.page).max(0.0);
    if let Some(l) = b.goto.take() {
        let t = start(&b.rows, l.min(b.rows.len())) as f32 * lh;
        if t < b.scroll.target || t > b.scroll.target + b.page - 2.0 * lh {
            b.scroll.target = t - b.page / 3.0;
        }
    }
    if b.follow {
        b.scroll.target = max;
    }
    b.scroll.target = b.scroll.target.clamp(0.0, max);
    moving |= b.scroll.step(dt, theme.scroll_anim_ms);
    let pv = p.with_clip_rect(view.intersect(p.clip_rect()));
    let first = b.rows.partition_point(|&r| r as f32 * lh <= b.scroll.value);
    for (li, text) in o.lines.iter().enumerate().skip(first) {
        let ly = view.top() + start(&b.rows, li) as f32 * lh - b.scroll.value;
        let h = (b.rows[li] - start(&b.rows, li)) as f32 * lh;
        if ly > view.bottom() {
            break;
        }
        let pi = b.problems.binary_search_by_key(&li, |p| p.at).ok();
        let mut job = LayoutJob::default();
        let fmt = |c: Rgb| TextFormat::simple(mono.clone(), color(c));
        let mut linked = Vec::new(); // characters, and the link
        let link = || TextFormat { underline: Stroke::new(1.0, color(theme.build_link)), ..fmt(theme.build_link) };
        match pi.map(|i| &b.problems[i]) {
            Some(pr) => {
                let strip = Rect::from_min_size(Pos2::new(view.left() + pad, ly), Vec2::new(view.width() - 2.0 * pad, h));
                let c = if pr.error { theme.build_error } else { theme.build_warn };
                pv.rect_filled(strip, rad / 2.0, color(if pr.error { theme.build_problem_bg } else { theme.build_panel }));
                pv.rect_filled(Rect::from_min_size(strip.min, Vec2::new(3.0, h)), theme.radius / 6.0, color(c));
                if b.current == pi {
                    pv.rect_stroke(strip, rad / 2.0, Stroke::new(theme.border_width, color(theme.build_accent)), StrokeKind::Inside);
                }
                // `path:line:col:` as a link, then `error:` in its color, then the message.
                let (head, rest) = text.split_once(": ").unwrap_or((text, ""));
                job.append(head, 0.0, link());
                linked.extend(pi.map(|i| (0..head.chars().count(), i)));
                job.append(": ", 0.0, fmt(theme.build_muted));
                let (word, msg) = rest.split_once(':').map_or((rest, ""), |(w, m)| (w, m));
                job.append(word, 0.0, fmt(c));
                if !msg.is_empty() {
                    job.append(":", 0.0, fmt(c));
                    job.append(msg, 0.0, fmt(theme.build_text));
                }
            }
            None => {
                let c = if li == 0 || text.starts_with('[') || text.starts_with("ninja:") {
                    theme.build_muted
                } else if text.starts_with("FAILED") {
                    theme.build_error
                } else {
                    theme.build_text
                };
                let byte = |n: usize| text.char_indices().nth(n).map_or(text.len(), |c| c.0);
                let mut done = 0;
                let from = b.files.partition_point(|f| f.at < li);
                for (k, f) in b.files.iter().enumerate().skip(from).take_while(|(_, f)| f.at == li) {
                    let (s, e) = (byte(f.chars.start), byte(f.chars.end));
                    job.append(&text[done..s], 0.0, fmt(c));
                    job.append(&text[s..e], 0.0, link());
                    linked.push((f.chars.clone(), FILE + k));
                    done = e;
                }
                job.append(&text[done..], 0.0, fmt(c));
            }
        }
        job.sections.iter_mut().for_each(|s| s.format.line_height = Some(lh));
        job.wrap = TextWrapping { max_width: cols as f32 * cw + 0.5, break_anywhere: true, ..Default::default() };
        let g = pv.layout_job(job);
        let at = Pos2::new(tx, ly);
        if !linked.is_empty() {
            let mut rects = Vec::new();
            link_rects(&g, at, &linked, buf, &mut rects);
            links.extend(rects.into_iter().filter(|r| view.contains(r.0.center())));
        }
        pv.galley(at, g, Color32::PLACEHOLDER);
    }
    if o.lines.is_empty() {
        pv.text(view.center(), Align2::CENTER_CENTER, "c configure   b build   t test   r run   x clean", font.clone(), color(theme.build_muted));
    }
    moving
}

/// The start page (design artboard "Dashboard"): Prowl's icon and name, a bar that opens the
/// palette, the recent files with the selected one lit, and cards for the first things to do,
/// side by side, or stacked in a narrow pane. Fades and rises in. True while anything moves.
/// The wheel scrolls it in a pane too short for the page.
#[allow(clippy::too_many_arguments)]
fn draw_dashboard(p: &egui::Painter, area: Rect, theme: &Theme, buf: usize, d: &mut prowl_core::dashboard::Dashboard, st: &mut PreviewState, pointer: Pos2, dt: f32) -> bool {
    use prowl_core::dashboard::{CARD, CARDS, PALETTE};
    d.fade.target = 1.0;
    d.glide.target = d.selected as f32;
    let mut moving = d.fade.step(dt, theme.popup_anim_ms) | d.glide.step(dt, theme.popup_anim_ms);
    let mut p = p.with_clip_rect(area.intersect(p.clip_rect()));
    p.multiply_opacity(d.fade.value);
    let (pad, fs, rad) = (theme.padding, theme.ui_font_size, theme.radius);
    let (font, mono) = (FontId::proportional(fs), FontId::monospace(fs));
    let big = FontId::proportional((fs * 1.15).round());
    let small = FontId::proportional((fs * 0.9).round());
    let (muted, text, accent) = (color(theme.dash_muted), color(theme.dash_text), color(theme.dash_accent));
    let w = theme.dash_max_width.min(area.width() - 4.0 * pad);
    if w <= 0.0 {
        return moving;
    }
    let stacked = w < fs * 48.0;
    let (bar_h, row_h, card_h) = ((fs * 4.0).round(), (fs * 3.5).round(), (fs * 5.6).round());
    let head_h = fs * 0.9 + pad * 1.5;
    let lines = CARDS.len().div_ceil(2) as f32;
    let cards_h = lines * card_h + (lines - 1.0) * pad;
    let list_h = row_h * d.recent.len().max(1) as f32;
    let top_h = theme.dash_icon_size + 3.0 * pad + bar_h + 2.5 * pad;
    let notes_h = fs * 4.0;
    let h = top_h + head_h + if stacked { list_h + 2.0 * pad + head_h + cards_h } else { list_h.max(cards_h + notes_h) };
    let left = (area.center().x - w / 2.0).round();
    let right = left + w;
    d.max = (h + 2.0 * pad - area.height()).max(0.0);
    d.scroll.target = d.scroll.target.min(d.max);
    moving |= d.scroll.step(dt, theme.scroll_anim_ms);
    let mut y = (area.top() + ((area.height() - h) / 2.0).clamp(pad, 4.5 * pad) + (1.0 - d.fade.value) * pad / 2.0 - d.scroll.value).round();
    let cap = |right: f32, y: f32, key: &str| -> f32 {
        if key.is_empty() {
            return right;
        }
        let kw = p.layout_no_wrap(key.into(), FontId::monospace(fs * 0.85), Color32::PLACEHOLDER).size().x + pad;
        key_cap(&p, right - kw, y, key, theme, [theme.dash_key_bg, theme.dash_key_text]);
        right - kw
    };
    let mut hit = |r: Rect, at: usize| {
        let r = r.intersect(area);
        if r.is_positive() {
            st.links.push((r, buf, at));
        }
        r.contains(pointer)
    };

    // Icon, name, what it is.
    let side = theme.dash_icon_size;
    let px = (side * p.ctx().pixels_per_point()).round().max(1.0) as u32;
    if st.icon.as_ref().is_none_or(|i| i.0 != px) {
        // A broken icon file leaves the space empty.
        st.icon = prowl_core::picture::app_icon(px).ok().map(|img| (px, p.ctx().load_texture("app icon", egui::ColorImage::from_rgba_unmultiplied([px as usize; 2], img.as_raw()), egui::TextureOptions::LINEAR)));
    }
    if let Some((_, tex)) = &st.icon {
        p.image(tex.id(), Rect::from_min_size(Pos2::new(left, y), Vec2::splat(side)), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
    let mid = y + side / 2.0;
    let tx = left + side + 1.8 * pad;
    let title = p.layout_no_wrap("Prowl".into(), FontId::new(theme.dash_title_size, egui::FontFamily::Name(BOLD.into())), text);
    let sub = p.layout_job(clipped("A quiet, fast, tweakable editor.", &big, theme.dash_muted, (right - tx).max(1.0)));
    let ty = mid - (title.size().y + sub.size().y) / 2.0;
    let title_right = tx + title.size().x;
    p.galley(Pos2::new(tx, ty + title.size().y), sub, muted);
    p.galley(Pos2::new(tx, ty), title, text);
    let tag = p.layout_no_wrap("pre-alpha".into(), small.clone(), muted);
    let r = Rect::from_center_size(Pos2::new(right - tag.size().x / 2.0 - pad, mid), tag.size() + Vec2::new(2.0 * pad, pad * 0.7));
    if r.left() > title_right + pad && !stacked {
        p.rect_stroke(r, if theme.rounded { r.height() / 2.0 } else { 0.0 }, Stroke::new(theme.border_width, color(theme.dash_border)), StrokeKind::Inside);
        p.galley(r.min + Vec2::new(pad, pad * 0.35), tag, muted);
    }
    y += side + 3.0 * pad;

    // The palette's bar, then the two columns. Highlights fade with the pointer.
    let mut lit = |p: &egui::Painter, r: Rect, i: usize, border: Rgb| {
        let g = &mut d.hover[i - CARD];
        g.target = hit(r, i) as u8 as f32;
        moving |= g.step(dt, theme.popup_anim_ms);
        p.rect_filled(r, rad * 1.5, color(theme.dash_panel).lerp_to_gamma(color(theme.dash_selected), g.value));
        p.rect_stroke(r, rad * 1.5, Stroke::new(theme.border_width, color(border).lerp_to_gamma(accent, 0.5 * g.value)), StrokeKind::Inside);
    };
    let key = |i: usize| d.keys.get(i).map_or("", String::as_str);
    let bar = Rect::from_min_size(Pos2::new(left, y), Vec2::new(w, bar_h));
    lit(&p, bar, PALETTE, theme.dash_input_border);
    let by = bar.center().y;
    let bx = p.text(Pos2::new(left + 1.5 * pad, by), Align2::LEFT_CENTER, ">", FontId::monospace((fs * 1.2).round()), accent).right() + pad;
    p.text(Pos2::new(bx, by), Align2::LEFT_CENTER, "Type a command", big.clone(), muted);
    cap(right - 1.5 * pad, by, key(CARDS.len()));
    y += bar_h + 2.5 * pad;

    let gap = 2.5 * pad;
    let col = if stacked { w } else { ((w - gap) / 2.0).floor() };
    let heading = |x: f32, y: f32, s: &str| {
        p.text(Pos2::new(x, y), Align2::LEFT_TOP, s, small.clone(), muted);
    };
    heading(left, y, "RECENT");
    let rows = y + head_h;
    let (cx, cy) = if stacked { (left, rows + list_h + 2.0 * pad) } else { (left + col + gap, y) };
    heading(cx, cy, "START");
    let cards = cy + head_h;
    let cw = ((col - pad) / 2.0).floor();
    for (i, (icon, label, _)) in CARDS.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(cx + (i % 2) as f32 * (cw + pad), cards + (i / 2) as f32 * (card_h + pad)), Vec2::new(cw, card_h));
        lit(&p, r, CARD + i, theme.dash_border);
        let m = r.center().y;
        icon_cell(&p, r.left() + 1.2 * pad, m, icon, &FontId::proportional((fs * 1.5).round()), theme.dash_accent);
        let end = cap(r.right() - 1.3 * pad, m, key(i));
        let lx = r.left() + 4.0 * pad;
        let g = p.layout_job(clipped(label, &font, theme.dash_text, (end - pad / 2.0 - lx).max(1.0)));
        p.galley(Pos2::new(lx, m - g.size().y / 2.0), g, text);
    }
    if !stacked {
        let mut note = "Click anything, or just press its key.".to_string();
        if !key(CARDS.len()).is_empty() {
            note += &format!(" The palette is always one {} away.", key(CARDS.len()));
        }
        p.galley(Pos2::new(cx, cards + cards_h + 1.5 * pad), p.layout(note, font.clone(), muted, col), muted);
    }

    if d.recent.is_empty() {
        p.text(Pos2::new(left + pad, rows + row_h / 2.0), Align2::LEFT_CENTER, "Files you open show up here", font.clone(), muted);
        return moving;
    }
    let sel = Rect::from_min_size(Pos2::new(left, rows + d.glide.value * row_h), Vec2::new(col, row_h));
    // The accent bar follows the rounded corners: the row in the accent (its left half, so none
    // shows at the right corners), then the row again without its first 3 points.
    let half = Rect::from_min_max(sel.min, Pos2::new(sel.center().x, sel.bottom()));
    p.with_clip_rect(half.intersect(p.clip_rect())).rect_filled(sel, rad * 1.5, accent);
    p.rect_filled(Rect::from_min_max(sel.min + Vec2::new(3.0, 0.0), sel.max), rad * 1.5, color(theme.dash_selected));
    for (i, f) in d.recent.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(left, rows + i as f32 * row_h), Vec2::new(col, row_h));
        hit(r, i);
        let m = r.center().y;
        p.text(Pos2::new(left + 1.2 * pad, m), Align2::LEFT_CENTER, i + 1, FontId::monospace(fs * 0.9), muted);
        let end = p.text(Pos2::new(r.right() - 1.2 * pad, m), Align2::RIGHT_CENTER, &f.when, small.clone(), muted).left() - pad;
        // The name first, its directory in what is left.
        let mut x = left + 4.0 * pad;
        for (s, font, c) in [(&f.name, &mono, theme.dash_text), (&f.dir, &small, theme.dash_muted)] {
            if end - x > fs {
                let g = p.layout_job(clipped(s, font, c, end - x));
                let gw = g.size().x;
                p.galley(Pos2::new(x, m - g.size().y / 2.0), g, text);
                x += gw + pad;
            }
        }
    }
    moving
}

/// A git buffer (design artboard "Git"): lazygit-style panels on the left (branch, files with
/// their index and worktree status, branches, commits), the selected file's diff on the right,
/// and magit's key menu over them while a sequence like `c` waits for its next key. A click on a
/// file selects it. Fades and rises in like the build buffer. True while anything moves.
#[allow(clippy::too_many_arguments)]
fn draw_git(p: &egui::Painter, area: Rect, theme: &Theme, buf: usize, g: &mut prowl_core::git::Git, st: &mut PreviewState, dt: f32) -> bool {
    let fresh = g.fade.value == 0.0;
    g.fade.target = 1.0;
    let mut moving = g.fade.step(dt, theme.popup_anim_ms);
    let mut p = p.with_clip_rect(area.intersect(p.clip_rect()));
    p.multiply_opacity(g.fade.value);
    let (pad, fs, rad) = (theme.padding, theme.ui_font_size, theme.radius);
    let font = FontId::proportional(fs);
    let mono = FontId::monospace(fs);
    let small = FontId::proportional((fs * 0.85).round());
    let inner = area.shrink(pad).translate(Vec2::new(0.0, (1.0 - g.fade.value) * pad / 2.0));
    let rh = (fs * 2.0).round();
    let lw = (inner.width() * 0.32).clamp(fs * 16.0, fs * 32.0);
    let panel = |top: f32, h: f32, title: &str, on: bool| {
        let r = Rect::from_min_size(Pos2::new(inner.left(), top), Vec2::new(lw, h.max(rh * 1.8)));
        p.rect_filled(r, rad, color(theme.git_panel));
        if on {
            p.rect_stroke(r, rad, Stroke::new(theme.border_width, color(theme.git_accent).gamma_multiply(0.35)), StrokeKind::Inside);
        }
        p.text(Pos2::new(r.left() + pad, r.top() + pad), Align2::LEFT_TOP, title.to_uppercase(), small.clone(), color(if on { theme.git_accent } else { theme.git_muted }));
        r
    };
    let head = pad + rh * 0.8;
    let row_y = |r: &Rect, i: usize| r.top() + head + rh * i as f32 + rh / 2.0;
    let height = |rows: usize| head + rh * rows.max(1) as f32 + pad / 2.0;

    // Status: the branch and how it stands to its upstream.
    let r = panel(inner.top(), height(1), "Status", false);
    let b = p.text(Pos2::new(r.left() + pad, row_y(&r, 0)), Align2::LEFT_CENTER, &g.branch, font.clone(), color(theme.git_accent));
    let end = cut_at(&p, b.right() + pad, r.right() - pad, row_y(&r, 0), &g.upstream, &font, theme.git_muted);
    if let Some((what, _)) = &g.job {
        cut_at(&p, end + pad, r.right() - pad, row_y(&r, 0), &format!("{what}…"), &font, theme.git_accent);
    }

    // Files, at most half of what is left, scrolled to keep the selected one in view.
    let left = inner.bottom() - r.bottom() - 3.0 * pad;
    let fit = (((left / 2.0 - head - pad / 2.0) / rh).floor() as usize).max(1);
    use prowl_core::git::{BRANCHES, COMMITS, FILES, STASHES, SUBMODULES};
    let (focus, sel) = (g.panel, g.sel);
    // A panel's rows, `fit` at a time: panels without the focus keep their selection, fainter.
    let mut list = |r: &Rect, panel: usize, count: usize, fit: usize| {
        let area = Rect::from_min_size(Pos2::new(r.left(), r.top() + head), Vec2::new(r.width(), rh * fit as f32));
        let fill = color(theme.git_selected).gamma_multiply(if panel == focus { 1.0 } else { 0.45 });
        let rows = PanelRows::new(&p, area, rh, count, sel[panel], fill, &mut g.glide[panel], fresh, dt, theme);
        moving |= rows.moving;
        rows
    };
    let r = panel(r.bottom() + pad, height(g.files.len().min(fit)), "Files", g.panel == FILES);
    let rows = list(&r, FILES, g.files.len(), fit);
    let pc = &rows.p;
    for (i, f) in g.files.iter().enumerate().skip(rows.first).take(fit + 1) {
        let cy = rows.row(i, buf, FILES, &mut st.links);
        let code = |c: char, staged: bool| match c {
            '?' => theme.git_muted,
            _ if staged => theme.git_staged,
            _ => theme.git_unstaged,
        };
        let x = r.left() + pad;
        let a = pc.text(Pos2::new(x, cy), Align2::LEFT_CENTER, f.x, mono.clone(), color(code(f.x, true)));
        pc.text(Pos2::new(a.right(), cy), Align2::LEFT_CENTER, f.y, mono.clone(), color(code(f.y, false)));
        cut_at(pc, x + 3.0 * a.width(), r.right() - pad, cy, &f.path, &font, theme.git_text);
    }
    if g.files.is_empty() {
        p.text(Pos2::new(r.left() + pad, row_y(&r, 0)), Align2::LEFT_CENTER, "nothing to commit, working tree clean", small.clone(), color(theme.git_muted));
    }

    // Branches (up to five rows) and stashes (up to three), then commits to the bottom.
    let nb = g.branches.len().min(5);
    let r = panel(r.bottom() + pad, height(nb), "Branches", g.panel == BRANCHES);
    let rows = list(&r, BRANCHES, g.branches.len(), nb);
    let pc = &rows.p;
    for (i, (on, name)) in g.branches.iter().enumerate().skip(rows.first).take(nb + 1) {
        let cy = rows.row(i, buf, BRANCHES, &mut st.links);
        if *on {
            pc.text(Pos2::new(r.left() + pad, cy), Align2::LEFT_CENTER, "*", mono.clone(), color(theme.git_accent));
        }
        cut_at(pc, r.left() + pad + 2.0 * fs, r.right() - pad, cy, name, &font, theme.git_text);
    }
    let ns = g.stashes.len().min(3);
    let r = panel(r.bottom() + pad, height(ns), "Stash", g.panel == STASHES);
    let rows = list(&r, STASHES, g.stashes.len(), ns);
    let pc = &rows.p;
    for (i, (name, subject)) in g.stashes.iter().enumerate().skip(rows.first).take(ns + 1) {
        let cy = rows.row(i, buf, STASHES, &mut st.links);
        let h = pc.text(Pos2::new(r.left() + pad, cy), Align2::LEFT_CENTER, name, mono.clone(), color(theme.git_hash));
        cut_at(pc, h.right() + pad, r.right() - pad, cy, subject, &font, theme.git_text);
    }
    if g.stashes.is_empty() {
        p.text(Pos2::new(r.left() + pad, row_y(&r, 0)), Align2::LEFT_CENTER, "no stashes", small.clone(), color(theme.git_muted));
    }
    let mut r = r;
    if !g.submodules.is_empty() {
        let n = g.submodules.len().min(4);
        r = panel(r.bottom() + pad, height(n), "Submodules", g.panel == SUBMODULES);
        let rows = list(&r, SUBMODULES, g.submodules.len(), n);
        let pc = &rows.p;
        for (i, s) in g.submodules.iter().enumerate().skip(rows.first).take(n + 1) {
            let cy = rows.row(i, buf, SUBMODULES, &mut st.links);
            let h = pc.text(Pos2::new(r.left() + pad, cy), Align2::LEFT_CENTER, &s.hash, mono.clone(), color(theme.git_hash));
            let c = if s.other || s.changed { theme.git_unstaged } else { theme.git_muted };
            let state = pc.text(Pos2::new(r.right() - pad, cy), Align2::RIGHT_CENTER, s.state(), small.clone(), color(c));
            cut_at(pc, h.right() + pad, state.left() - pad, cy, &s.path, &font, theme.git_text);
        }
    }
    let top = r.bottom() + pad;
    let r = panel(top, inner.bottom() - top, "Commits", g.panel == COMMITS);
    let fit = (((r.height() - head - pad / 2.0) / rh).floor() as usize).max(1);
    let rows = list(&r, COMMITS, g.commits.len(), fit);
    let pc = &rows.p;
    for (i, (hash, subject)) in g.commits.iter().enumerate().skip(rows.first).take(fit + 1) {
        let cy = rows.row(i, buf, COMMITS, &mut st.links);
        let h = pc.text(Pos2::new(r.left() + pad, cy), Align2::LEFT_CENTER, hash, mono.clone(), color(theme.git_hash));
        cut_at(pc, h.right() + pad, r.right() - pad, cy, subject, &font, theme.git_text);
    }

    // The diff: the file and which side, then its lines, scrolled.
    let dr = Rect::from_min_max(Pos2::new(inner.left() + lw + pad, inner.top()), inner.max);
    p.rect_filled(dr, rad, color(theme.git_panel));
    let head_h = (fs * 3.2).round();
    let ty = dr.top() + head_h / 2.0;
    let hunks = g.hunks();
    if !g.title.is_empty() {
        let end = cut_at(&p, dr.left() + 1.5 * pad, dr.right() - 1.5 * pad, ty, &g.title, &font, theme.git_text);
        let side = match g.lines {
            _ if hunks == 0 || g.panel != prowl_core::git::FILES => g.side.to_string(),
            Some((a, c)) => format!("{}, hunk {} of {hunks}, {} lines picked (j k, Esc ends)", g.side, g.hunk + 1, a.abs_diff(c) + 1),
            None => format!("{}, hunk {} of {hunks}", g.side, g.hunk + 1),
        };
        cut_at(&p, end + pad, dr.right() - 1.5 * pad, ty, &side, &font, theme.git_muted);
    }
    let sep = dr.top() + head_h;
    p.rect_filled(Rect::from_min_size(Pos2::new(dr.left(), sep), Vec2::new(dr.width(), theme.border_width)), 0.0, color(theme.git_border));
    let foot_h = (fs * 2.4).round();
    let foot = dr.bottom() - foot_h;
    p.rect_filled(Rect::from_min_size(Pos2::new(dr.left(), foot), Vec2::new(dr.width(), theme.border_width)), 0.0, color(theme.git_border));
    let keys = [("s", "stage"), ("d", "hunk…"), ("c", "commit…"), ("b", "branch…"), ("z", "stash…"), ("R", "rebase…"), ("P", "push…"), ("F", "pull…"), ("o", "on remote"), ("m", "submodule…")];
    key_hints(&p, dr.left() + 1.5 * pad, dr.right() - 1.5 * pad, foot + foot_h / 2.0, &keys, 1.5 * pad, theme, [theme.git_key_bg, theme.git_muted]);
    let view = Rect::from_min_max(Pos2::new(dr.left(), sep + pad / 2.0), Pos2::new(dr.right(), foot - pad / 2.0));
    let lh = (fs * 1.6).round();
    g.height = g.diff.len() as f32 * lh + pad;
    (g.page, g.line) = (view.height(), lh);
    g.scroll.target = g.scroll.target.clamp(0.0, (g.height - g.page).max(0.0));
    moving |= g.scroll.step(dt, theme.scroll_anim_ms);
    let pv = p.with_clip_rect(view.intersect(p.clip_rect()));
    let tx = view.left() + 1.5 * pad;
    // The selected hunk of a file's diff (the one `d s`/`d u`/`d r` act on): a band behind it.
    let hunk = g.hunk_range().filter(|_| g.panel == FILES).unwrap_or_default();
    for (i, l) in g.diff.iter().enumerate().skip((g.scroll.value / lh).max(0.0) as usize) {
        let ly = view.top() + i as f32 * lh - g.scroll.value;
        if ly > view.bottom() {
            break;
        }
        if hunk.contains(&i) {
            pv.rect_filled(Rect::from_min_size(Pos2::new(view.left(), ly), Vec2::new(view.width(), lh)), 0.0, color(theme.git_selected));
        }
        // Lines picked with `v`: an accent tint, the cursor's line outlined.
        if let Some((a, c)) = g.lines
            && (a.min(c)..=a.max(c)).contains(&i)
        {
            let row = Rect::from_min_size(Pos2::new(view.left(), ly), Vec2::new(view.width(), lh));
            pv.rect_filled(row, 0.0, color(theme.git_accent).gamma_multiply(0.16));
            if i == c {
                pv.rect_stroke(row, 0.0, Stroke::new(theme.border_width, color(theme.git_accent)), StrokeKind::Inside);
            }
        }
        let c = match l.as_bytes().first() {
            _ if l.starts_with("+++ ") || l.starts_with("--- ") => None, // a commit's file headers
            Some(b'+') => Some(theme.git_added),
            Some(b'-') => Some(theme.git_removed),
            _ => None,
        };
        if let Some(c) = c {
            let row = Rect::from_min_size(Pos2::new(view.left(), ly), Vec2::new(view.width(), lh));
            pv.rect_filled(row, 0.0, color(c).gamma_multiply(0.12));
            pv.rect_filled(Rect::from_min_size(row.min, Vec2::new(3.0, lh)), 0.0, color(c));
        }
        let fg = c.unwrap_or(if hunk.start == i && !hunk.is_empty() { theme.git_accent } else if l.starts_with("@@") || l.starts_with('\\') { theme.git_muted } else { theme.git_text });
        // shortcut: long diff lines are cut with "…"; wrap them as the build output does if that hides too much.
        let mut job = LayoutJob::single_section(l.clone(), TextFormat::simple(mono.clone(), color(fg)));
        job.wrap = TextWrapping { max_width: (view.right() - pad - tx).max(fs), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let gal = pv.layout_job(job);
        pv.galley(Pos2::new(tx, ly + (lh - gal.size().y) / 2.0), gal, Color32::PLACEHOLDER);
    }
    if g.diff.is_empty() {
        pv.text(view.center(), Align2::CENTER_CENTER, if g.len(g.panel) == 0 { "nothing here" } else { "no diff" }, font.clone(), color(theme.git_muted));
    }

    moving
}

/// The rows of a git or debugger panel in `area`: scrolled so the selected one is in view, that
/// and its highlight easing to their places (`glide`; at once when `snap`).
struct PanelRows {
    p: egui::Painter,
    /// The first row to draw (one more than fits is in view while it scrolls).
    first: usize,
    /// Row 0's center line.
    base: f32,
    area: Rect,
    rh: f32,
    moving: bool,
}

impl PanelRows {
    #[allow(clippy::too_many_arguments)]
    fn new(p: &egui::Painter, area: Rect, rh: f32, count: usize, sel: usize, fill: Color32, glide: &mut [Smooth; 2], snap: bool, dt: f32, theme: &Theme) -> Self {
        let fit = (area.height() / rh + 0.01) as usize; // + 0.01: rounding must not drop the last row
        let targets = [sel as f32, (sel + 1).saturating_sub(fit) as f32];
        let mut moving = false;
        for (g, target) in glide.iter_mut().zip(targets) {
            g.target = target;
            if snap {
                g.value = target;
            }
            moving |= g.step(dt, theme.cursor_anim_ms);
        }
        let p = p.with_clip_rect(area.intersect(p.clip_rect()));
        let base = area.top() + rh * (0.5 - glide[1].value);
        if sel < count {
            let row = Rect::from_center_size(Pos2::new(area.center().x, base + rh * glide[0].value), Vec2::new(area.width(), rh));
            p.rect_filled(row.shrink2(Vec2::new(theme.border_width, 0.0)), 0.0, fill);
        }
        Self { p, first: glide[1].value as usize, base, area, rh, moving }
    }

    /// Row `i`'s center line; makes it clickable.
    fn row(&self, i: usize, buf: usize, panel: usize, links: &mut Vec<(Rect, usize, usize)>) -> f32 {
        let cy = self.base + self.rh * i as f32;
        let r = Rect::from_center_size(Pos2::new(self.area.center().x, cy), Vec2::new(self.area.width(), self.rh)).intersect(self.area);
        if r.is_positive() {
            links.push((r, buf, panel << 20 | i));
        }
        cy
    }
}

/// Fades a pane's painter in and returns it clipped to `area`, with the inner rect (risen while
/// fading) and whether the fade still moves.
fn fade_in(p: &egui::Painter, area: Rect, theme: &Theme, fade: &mut Smooth, dt: f32) -> (egui::Painter, Rect, bool) {
    fade.target = 1.0;
    let moving = fade.step(dt, theme.popup_anim_ms);
    let mut p = p.with_clip_rect(area.intersect(p.clip_rect()));
    p.multiply_opacity(fade.value);
    (p, area.shrink(theme.padding).translate(Vec2::new(0.0, (1.0 - fade.value) * theme.padding / 2.0)), moving)
}

/// `text` cut with "…" to `width`.
fn cut(p: &egui::Painter, text: &str, font: &FontId, c: Rgb, width: f32) -> std::sync::Arc<egui::Galley> {
    p.layout_job(clipped(text, font, c, width))
}

/// `text` on one line from `x`, centered on `y`, cut with "…" before `right`; returns where it ended.
/// Nothing where not even a letter fits.
fn cut_at(p: &egui::Painter, x: f32, right: f32, y: f32, text: &str, font: &FontId, c: Rgb) -> f32 {
    if right - x < font.size {
        return x;
    }
    let g = cut(p, text, font, c, right - x);
    let end = x + g.size().x;
    p.galley(Pos2::new(x, y - g.size().y / 2.0), g, Color32::PLACEHOLDER);
    end
}

/// The debugger's side pane (design artboard "Debugger"): the session's state and buttons, then
/// panels for the call stack, the variables tree, watches and breakpoints, the focused one
/// outlined, rows clickable. True while anything moves.
#[allow(clippy::too_many_arguments)]
fn draw_debug(p: &egui::Painter, area: Rect, theme: &Theme, buf: usize, d: &prowl_core::debug::Debug, dp: &mut prowl_core::debug::Pane, links: &mut Vec<(Rect, usize, usize)>, dt: f32) -> bool {
    use prowl_core::debug::{BREAKPOINTS, BUTTON, BUTTONS, STACK, VARS, WATCH};
    let fresh = dp.fade.value == 0.0;
    let (p, inner, mut moving) = fade_in(p, area, theme, &mut dp.fade, dt);
    let (pad, fs, rad) = (theme.padding, theme.ui_font_size, theme.radius);
    let font = FontId::proportional(fs);
    let mono = FontId::monospace(fs);
    let small = FontId::proportional((fs * 0.85).round());
    let rh = (fs * 2.0).round();
    let w = inner.width();

    // State: a dot (paused, running, none), the adapter and what it does; the buttons under it.
    let s = d.session.as_ref();
    let dot = match s {
        Some(s) if s.stopped => theme.debug_condition,
        Some(_) => theme.debug_go,
        None => theme.debug_muted,
    };
    let cy = inner.top() + rh / 2.0;
    p.circle_filled(Pos2::new(inner.left() + fs / 2.0, cy), fs * 0.3, color(dot));
    let (state, thread) = s.map_or(("no session · F5 starts one · q closes", String::new()), |s| (s.state.as_str(), s.thread.map_or(String::new(), |t| format!("  thread {t}"))));
    let g = cut(&p, state, &font, theme.debug_text, w - 1.5 * fs);
    let tx = inner.left() + 1.5 * fs + g.size().x;
    p.galley(Pos2::new(inner.left() + 1.5 * fs, cy - g.size().y / 2.0), g, Color32::PLACEHOLDER);
    let g = cut(&p, &thread, &small, theme.debug_muted, (inner.right() - tx).max(0.0));
    p.galley(Pos2::new(tx, cy - g.size().y / 2.0), g, Color32::PLACEHOLDER);
    // The buttons, on as many rows as the pane's width needs.
    let mut x = inner.left();
    let mut by = inner.top() + rh + pad / 2.0;
    for (k, (_, label)) in BUTTONS.iter().enumerate() {
        let c = match k {
            0 => theme.debug_go,
            5 => theme.debug_error,
            _ => theme.debug_text,
        };
        let g = p.layout_no_wrap(label.to_string(), small.clone(), color(c));
        let mut r = Rect::from_min_size(Pos2::new(x, by), Vec2::new(g.size().x + pad, rh * 0.9));
        if r.right() > inner.right() && x > inner.left() {
            by += rh;
            r = r.translate(Vec2::new(inner.left() - x, rh));
        }
        p.rect_filled(r, rad, color(theme.debug_key_bg));
        p.galley(r.center() - g.size() / 2.0, g, Color32::PLACEHOLDER);
        links.push((r, buf, BUTTON + k));
        x = r.right() + pad / 3.0;
    }

    // The panels: call stack (up to 8 rows), watches (4), breakpoints (5); variables get the rest.
    let head = pad + rh * 0.8;
    let foot = (fs * 2.4).round();
    let height = |rows: usize| head + rh * rows.max(1) as f32 + pad / 2.0;
    let top = by + rh * 0.9 + pad;
    let n = [d.len(STACK).min(8), 0, d.len(WATCH).min(4), d.len(BREAKPOINTS).min(5)];
    let vars_h = (inner.bottom() - foot - top - height(n[0]) - height(n[2]) - height(n[3]) - 4.0 * pad).max(height(1));
    let mut y = top;
    for panel in [STACK, VARS, WATCH, BREAKPOINTS] {
        let h = if panel == VARS { vars_h } else { height(n[panel]) };
        let r = Rect::from_min_size(Pos2::new(inner.left(), y), Vec2::new(w, h));
        y = r.bottom() + pad;
        let on = d.panel == panel;
        p.rect_filled(r, rad, color(theme.debug_panel));
        if on {
            p.rect_stroke(r, rad, Stroke::new(theme.border_width, color(theme.debug_accent).gamma_multiply(0.35)), StrokeKind::Inside);
        }
        let title = ["Call stack", "Variables", "Watch", "Breakpoints"][panel];
        let t = p.text(Pos2::new(r.left() + pad, r.top() + pad), Align2::LEFT_TOP, title.to_uppercase(), small.clone(), color(if on { theme.debug_accent } else { theme.debug_muted }));
        let count = d.len(panel);
        if count > 0 {
            key_cap(&p, t.right() + pad / 2.0, t.center().y, &count.to_string(), theme, [theme.debug_key_bg, theme.debug_muted]);
        }
        let fit = (((r.height() - head - pad / 2.0) / rh + 0.01).floor() as usize).max(1); // + 0.01: rounding must not drop the last row
        let (left, right) = (r.left() + pad, r.right() - pad);
        // Fainter in a panel without the focus.
        let list = Rect::from_min_size(Pos2::new(r.left(), r.top() + head), Vec2::new(w, rh * fit as f32));
        let fill = color(theme.debug_selected).gamma_multiply(if on { 1.0 } else { 0.45 });
        let rows = PanelRows::new(&p, list, rh, count, d.sel[panel], fill, &mut dp.glide[panel], fresh, dt, theme);
        moving |= rows.moving;
        let (pc, first) = (&rows.p, rows.first);
        let mut row = |i: usize| rows.row(i, buf, panel, links);
        // A row's right-hand text, then its left-hand text in what is left.
        let pair = |cy: f32, x: f32, l: &str, lc: Rgb, rt: &str, rc: Rgb| {
            let g = cut(pc, rt, &mono, rc, (right - x) * 0.5);
            let rx = right - g.size().x;
            pc.galley(Pos2::new(rx, cy - g.size().y / 2.0), g, Color32::PLACEHOLDER);
            let g = cut(pc, l, &mono, lc, (rx - pad - x).max(fs));
            pc.galley(Pos2::new(x, cy - g.size().y / 2.0), g, Color32::PLACEHOLDER);
        };
        let empty = match panel {
            STACK => "not paused",
            VARS => "not paused",
            WATCH => "a adds a watch",
            _ => "F9 sets one on the cursor line",
        };
        if count == 0 {
            pc.text(Pos2::new(left, r.top() + head + rh / 2.0), Align2::LEFT_CENTER, empty, small.clone(), color(theme.debug_muted));
        }
        match panel {
            STACK => {
                let frames = s.map_or(&[][..], |s| s.frames.as_slice());
                for (i, f) in frames.iter().enumerate().skip(first).take(fit + 1) {
                    let cy = row(i);
                    if i == d.frame {
                        pc.rect_filled(Rect::from_min_size(Pos2::new(r.left(), cy - rh / 2.0), Vec2::new(3.0, rh)), 0.0, color(theme.debug_accent));
                    }
                    let at = f.path.as_ref().map_or(String::new(), |p| format!("{}:{}", p.file_name().unwrap_or_default().to_string_lossy(), f.line + 1));
                    let n = pc.text(Pos2::new(left, cy), Align2::LEFT_CENTER, i.to_string(), mono.clone(), color(theme.debug_muted));
                    pair(cy, n.right() + pad, &f.name, theme.debug_text, &at, theme.debug_muted);
                }
            }
            VARS => {
                for (i, v) in d.vars.iter().enumerate().skip(first).take(fit + 1) {
                    let cy = row(i);
                    let x = left + v.depth.saturating_sub(1) as f32 * fs;
                    if v.reference > 0 {
                        pc.text(Pos2::new(x, cy), Align2::LEFT_CENTER, if v.open { "▾" } else { "▸" }, mono.clone(), color(theme.debug_muted));
                    }
                    let x = x + fs;
                    if v.depth == 0 {
                        pc.text(Pos2::new(x, cy), Align2::LEFT_CENTER, &v.name, small.clone(), color(theme.debug_muted));
                        continue;
                    }
                    let name = pc.text(Pos2::new(x, cy), Align2::LEFT_CENTER, &v.name, mono.clone(), color(theme.debug_name));
                    let ty = cut(pc, &v.ty, &small, theme.debug_type, (right - name.right()) * 0.3);
                    let tx = name.right() + pad / 2.0;
                    let tw = ty.size().x;
                    pc.galley(Pos2::new(tx, cy - ty.size().y / 2.0), ty, Color32::PLACEHOLDER);
                    let g = cut(pc, &v.value, &mono, theme.debug_value, right - tx - tw - pad);
                    pc.galley(Pos2::new(right - g.size().x, cy - g.size().y / 2.0), g, Color32::PLACEHOLDER);
                }
            }
            WATCH => {
                for (i, (expr, value)) in d.watches.iter().enumerate().skip(first).take(fit + 1) {
                    let cy = row(i);
                    pair(cy, left, expr, theme.debug_text, value, theme.debug_value);
                }
            }
            _ => {
                for (i, (path, b)) in d.breakpoint_rows().enumerate().skip(first).take(fit + 1) {
                    let cy = row(i);
                    let c = if b.condition.is_some() { theme.debug_condition } else { theme.debug_breakpoint };
                    let m = pc.text(Pos2::new(left, cy), Align2::LEFT_CENTER, &theme.breakpoint, mono.clone(), color(c).gamma_multiply(if b.verified || s.is_none() { 1.0 } else { 0.5 }));
                    let at = format!("{}:{}", path.file_name().unwrap_or_default().to_string_lossy(), b.line + 1);
                    pair(cy, m.right() + pad / 2.0, &at, theme.debug_text, b.condition.as_deref().unwrap_or(""), theme.debug_muted);
                }
            }
        }
    }

    // The keys of this pane.
    let fy = inner.bottom() - foot / 2.0;
    key_hints(&p, inner.left(), inner.right(), fy, &[("Tab", "panel"), ("Enter", "open"), ("x", "remove"), ("a", "watch"), ("e", "eval")], pad, theme, [theme.debug_key_bg, theme.debug_muted]);
    moving
}

/// The debug console: what the program and the adapter printed, and expressions evaluated with
/// their results, the newest at the bottom (followed unless scrolled up). True while anything moves.
fn draw_debug_console(p: &egui::Painter, area: Rect, theme: &Theme, d: &prowl_core::debug::Debug, dp: &mut prowl_core::debug::Pane, dt: f32) -> bool {
    use prowl_core::debug::Line;
    let (p, inner, mut moving) = fade_in(p, area, theme, &mut dp.fade, dt);
    let (pad, fs, rad) = (theme.padding, theme.ui_font_size, theme.radius);
    let font = FontId::proportional(fs);
    let mono = FontId::monospace(fs);
    let small = FontId::proportional((fs * 0.85).round());
    p.rect_filled(inner, rad, color(theme.debug_panel));
    let head_h = (fs * 2.6).round();
    let ty = inner.top() + head_h / 2.0;
    let t = p.text(Pos2::new(inner.left() + pad, ty), Align2::LEFT_CENTER, "DEBUG CONSOLE", small.clone(), color(theme.debug_muted));
    let keys = [("e", "evaluate (the adapter's console: p expr)"), ("j k", "scroll"), ("G", "follow")];
    let hx = key_hints(&p, t.right() + 1.5 * pad, inner.right() - pad, ty, &keys, pad, theme, [theme.debug_key_bg, theme.debug_muted]) + pad;
    if let Some(f) = d.session.as_ref().and_then(|s| s.frames.get(d.frame)) {
        let g = cut(&p, &format!("frame {} · {}", d.frame, f.name), &font, theme.debug_muted, (inner.right() - hx - pad).max(0.0));
        p.galley(Pos2::new(inner.right() - pad - g.size().x, ty - g.size().y / 2.0), g, Color32::PLACEHOLDER);
    }
    let sep = inner.top() + head_h;
    p.rect_filled(Rect::from_min_size(Pos2::new(inner.left(), sep), Vec2::new(inner.width(), theme.border_width)), 0.0, color(theme.debug_border));
    let view = Rect::from_min_max(Pos2::new(inner.left(), sep + pad / 2.0), Pos2::new(inner.right(), inner.bottom() - pad / 2.0));
    let lh = (fs * 1.6).round();
    dp.height = d.console.len() as f32 * lh;
    (dp.page, dp.line) = (view.height(), lh);
    let max = (dp.height - dp.page).max(0.0);
    dp.scroll.target = if dp.follow { max } else { dp.scroll.target.clamp(0.0, max) };
    moving |= dp.scroll.step(dt, theme.scroll_anim_ms);
    let pv = p.with_clip_rect(view.intersect(p.clip_rect()));
    let tx = view.left() + pad;
    for (i, (kind, text)) in d.console.iter().enumerate().skip((dp.scroll.value / lh).max(0.0) as usize) {
        let ly = view.top() + i as f32 * lh - dp.scroll.value;
        if ly > view.bottom() {
            break;
        }
        let mut x = tx;
        if *kind == Line::Input {
            x = pv.text(Pos2::new(x, ly + lh / 2.0), Align2::LEFT_CENTER, "> ", mono.clone(), color(theme.debug_accent)).right();
        }
        let c = match kind {
            Line::Program | Line::Input => theme.debug_text,
            Line::Error => theme.debug_error,
            Line::Info => theme.debug_muted,
            Line::Result => theme.debug_value,
        };
        // shortcut: long console lines are cut with "…"; wrap them as the build output does if that hides too much.
        let g = cut(&pv, text, &mono, c, (view.right() - pad - x).max(fs));
        pv.galley(Pos2::new(x, ly + (lh - g.size().y) / 2.0), g, Color32::PLACEHOLDER);
    }
    if d.console.is_empty() {
        pv.text(view.center(), Align2::CENTER_CENTER, "no output yet", font, color(theme.debug_muted));
    }
    moving
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_column_leaves_short_ones_their_width() {
        assert_eq!(fit_columns(&[80.0, 5000.0], &[], 400.0), [80.0, 320.0]);
        assert_eq!(fit_columns(&[900.0, 60.0, 900.0], &[], 460.0), [200.0, 60.0, 200.0]);
        assert_eq!(fit_columns(&[100.0, 200.0], &[], 400.0), [100.0, 200.0], "it fits: left alone");
        assert_eq!(fit_columns(&[300.0, 300.0], &[], 200.0), [100.0, 100.0]);
        assert_eq!(fit_columns(&[300.0, 300.0], &[150.0, 40.0], 200.0), [150.0, 50.0], "a long word keeps its width");
        assert_eq!(fit_columns(&[300.0, 300.0], &[150.0, 90.0], 200.0), [100.0, 100.0], "no room for both words");
        assert_eq!(fit_columns(&[90.0, 300.0], &[90.0, 40.0], 150.0), [90.0, 60.0]);
    }

    #[test]
    fn a_long_prompt_wraps_and_its_window_grows() {
        let mut t = Default::default();
        prowl_lua::load_theme(include_str!("../../../themes/dark.lua"), "dark.lua", &mut t).unwrap();
        let theme = Theme::from_tokens(&t).unwrap();
        let (ctx, font) = (egui::Context::default(), FontId::proportional(theme.ui_font_size));
        let (mut g, mut hits) = (Glide::default(), Hits::default());
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0));
        let mut draw = |input: &str, frames: usize| {
            let pal = Palette::new(Kind::Compile, Vec::new(), input.into());
            for _ in 0..frames {
                ctx.run_ui(Default::default(), |ui| {
                    g.fade.target = 1.0;
                    draw_palette(ui.painter(), screen, &theme, &font, &pal, &mut g, &mut hits, 0.02);
                    g.fade.value = 1.0;
                    let (text, caret) = prompt_line(ui.painter(), &pal, &font, &theme, 300.0);
                    assert!(text.size().x <= 300.0 && caret.x <= 300.0, "{:?} {caret:?}", text.size());
                    assert!(caret.y > text.size().y - theme.row_height, "the caret is on the last row");
                })
                .textures_delta
                .clear();
            }
            hits.card.unwrap().height()
        };
        let one = draw("cc a.c", 100);
        assert_eq!(one, theme.row_height);
        let growing = draw(&"-Wall -Wextra ".repeat(20), 1);
        let grown = draw(&"-Wall -Wextra ".repeat(20), 100);
        assert!(one < growing && growing < grown, "{one} {growing} {grown}");
        assert!(draw(&"x".repeat(400), 100) > one, "a word without spaces breaks too");
        assert_eq!(draw("cc a.c", 100), one);
    }

    #[test]
    fn a_tab_bar_too_narrow_keeps_the_tab_shown_and_counts_the_rest() {
        let w = [50.0; 10];
        assert_eq!(tabs_in_view(&w, 10.0, 0, 9, 590.0, 40.0), 0..10, "all fit");
        assert_eq!(tabs_in_view(&w, 10.0, 0, 0, 300.0, 40.0), 0..4);
        assert_eq!(tabs_in_view(&w, 10.0, 0, 3, 300.0, 40.0), 0..4, "in view already: nothing moves");
        assert_eq!(tabs_in_view(&w, 10.0, 0, 7, 300.0, 40.0), 4..8);
        assert_eq!(tabs_in_view(&w, 10.0, 4, 5, 300.0, 40.0), 4..8);
        assert_eq!(tabs_in_view(&w, 10.0, 4, 1, 300.0, 40.0), 1..5);
        assert_eq!(tabs_in_view(&w, 10.0, 9, 9, 300.0, 40.0), 6..10, "room left is used");
        assert_eq!(tabs_in_view(&w, 10.0, 0, 5, 30.0, 40.0), 5..6, "the shown one always");
    }
}
