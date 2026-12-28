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
    /// The card's quick fix label, and its fade.
    hover_fix: Option<Rect>,
    fix_fade: Smooth,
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
    /// It is a palette, in the pill's place.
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
    /// The quick fix label's fade.
    fix: Smooth,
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
    /// How far the file manager is maximized.
    max: Smooth,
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
    /// Where the word being completed starts, physical pixels.
    pub word: f32,
    /// Where the mouse rested to open a mouse hover, physical pixels.
    pub pointer: Option<[f32; 2]>,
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
        Self { ctx, state, renderer: Renderer::new(device, format, RendererOptions::default()), jobs: Vec::new(), pill: Default::default(), hover_rect: None, hover_fix: None, fix_fade: Smooth::default(), hover_area: None, hover_scroll: Smooth::default(), shown: None, fade: Smooth::default(), comp: Glide::default(), comp_w: Smooth::default(), comp_hits: Hits::default(), comp_shown: CompletionRows::default(), pal: Glide::default(), fm: Glide::default(), fm_dir: None, fm_image: None, pal_hits: Hits::default(), fm_hits: Hits::default(), ctx_menu: Glide::default(), menu_hits: Hits::default(), tab_bars: Vec::new(), tab_hits: Vec::new(), more_hits: Vec::new(), dims: Vec::new(), md: PreviewState::default() }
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
        self.fm_hits.rows.map(|(r, rh, _)| (r.height() / rh).round() as usize)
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
        if self.hover_fix.is_some_and(|r| r.contains(p)) {
            return Some("hover.quick_fix");
        }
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
            let word = Rect::from_min_size(Pos2::new(popups.word / ppp - theme.padding, line.top()), line.size()); // its text under the word's
            animating |= draw_completion(p, room, word, theme, &font, popups.completion.filter(|c| clear && !c.menu.matches.is_empty()), &mut self.comp, &mut self.comp_w, &mut self.comp_shown, &mut self.comp_hits, dt);
            // A new hover starts unscrolled, anchored where it opened; a closed one fades out.
            match popups.hover.filter(|_| clear) {
                Some(h) => {
                    if self.shown.as_ref().is_none_or(|s| s.0.id != h.id) {
                        let line = match popups.pointer.filter(|_| h.mouse) {
                            Some([x, y]) => Rect::from_center_size(Pos2::new(x, y) / ppp, Vec2::new(0.0, popups.line_h / ppp)),
                            None => line,
                        };
                        self.shown = Some((h.clone(), line));
                        (self.hover_scroll, self.fix_fade) = Default::default();
                    }
                    // Its quick fix is known later.
                    if let Some(s) = self.shown.as_mut().filter(|s| s.0.fix.is_none() && h.fix.is_some()) {
                        s.0.fix = h.fix.clone();
                        self.fix_fade.target = 1.0;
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
                let (card, fix, moving) = draw_hover(&fp, room, line, theme, &font, h, &mut self.hover_scroll, &mut self.fix_fade, dt);
                self.hover_fix = fix.filter(|_| open);
                animating |= moving;
                (card, card.union(Rect::from_x_y_ranges(card.x_range(), line.y_range())))
            });
            // A fading-out card takes no clicks.
            self.hover_rect = hover.filter(|_| open).map(|h| h.0);
            self.hover_area = hover.filter(|_| open).map(|h| h.1);
            if !open && self.fade.value == 0.0 {
                (self.shown, self.hover_fix) = (None, None);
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
    faded(p, at, len, vertical, &[(0.0, 1.0), (0.55, 1.0), (1.0, 0.0)], c, theme);
}

/// The same line with its own `stops`: how far along (0..1), and how opaque there.
fn faded(p: &egui::Painter, at: Pos2, len: f32, vertical: bool, stops: &[(f32, f32)], c: Color32, theme: &Theme) {
    let mut mesh = egui::Mesh::default();
    for (i, (along, opacity)) in stops.iter().enumerate() {
        for across in [0.0, theme.border_width] {
            let d = Vec2::new(along * len, across);
            mesh.colored_vertex(at + if vertical { d.yx() } else { d }, c.gamma_multiply(*opacity));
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

/// What the completion menu showed last: the line it hangs on, and the laid out rows
/// around the visible ones (the first one's number, then label and detail).
#[derive(Default)]
struct CompletionRows {
    line: Option<Rect>,
    first: usize,
    rows: Vec<(std::sync::Arc<egui::Galley>, Option<std::sync::Arc<egui::Galley>>)>,
}

/// Where the completion menu of `size` goes. The most rows it can have pick the side, so it never
/// changes sides while typing; the edge at the line stays put while the height glides.
fn menu_rect(room: Rect, line: Rect, size: Vec2, theme: &Theme) -> Rect {
    let full = place(room, line, Vec2::new(size.x, theme.row_height * theme.popup_rows.max(1.0).floor() + theme.padding));
    let top = if full.top() < line.top() { full.bottom() - size.y } else { full.top() };
    Rect::from_min_size(Pos2::new(full.left(), top), size)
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
        (shown.line, shown.first) = (Some(line), (g.scroll.value as usize).min(n - 1));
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
    let r = menu_rect(room, line, Vec2::new(width.value, g.height.value), theme);
    let r = r.translate(Vec2::new(0.0, (1.0 - g.fade.value) * pad / 2.0));
    let mut p = p.clone();
    p.multiply_opacity(g.fade.value);
    sheet(&p, r, theme);
    let p = p.with_clip_rect(r.shrink(theme.border_width).intersect(p.clip_rect()));
    let list = r.shrink2(Vec2::new(0.0, pad / 2.0));
    let p = p.with_clip_rect(list.intersect(p.clip_rect()));
    let row_y = |i: f32| list.top() + rh * (i - g.scroll.value);
    if c.is_some() {
        let rows = Rect::from_min_size(list.min, Vec2::new(r.width(), list.height().min(g.height.target - pad)));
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
/// `scroll` (clamped here). Returns where it was drawn, its quick fix label (which fades in by
/// `fix`), and whether it still moves.
#[allow(clippy::too_many_arguments)]
fn draw_hover(p: &egui::Painter, room: Rect, line: Rect, theme: &Theme, font: &FontId, h: &Hover, scroll: &mut Smooth, fix: &mut Smooth, dt: f32) -> (Rect, Option<Rect>, bool) {
    let (pad, side) = (theme.padding, inset(theme));
    let w = theme.popup_width.min(room.width());
    let inner = w - 2.0 * side;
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
    let moving = scroll.step(dt, theme.scroll_anim_ms) | fix.step(dt, theme.fade_ms(fix));
    let p = p.with_clip_rect(r.shrink(theme.border_width));
    let mut label = None;
    let mut y = r.top() + pad - scroll.value;
    let last = blocks.len() - 1;
    for (i, b) in blocks.into_iter().enumerate() {
        if i == last {
            y += pad / 2.0; // the server's name stands off the text
        }
        match b {
            Some(g) => {
                let gh = g.size().y;
                p.galley(Pos2::new(r.left() + side, y), g, color(theme.popup_text));
                if let Some(t) = h.fix.as_ref().filter(|_| i == last) {
                    let g = p.layout_no_wrap(t.clone(), font.clone(), color(theme.popup_accent).gamma_multiply(fix.value));
                    let at = Pos2::new(r.right() - side - g.size().x, y);
                    label = Some(Rect::from_min_size(at, g.size()).expand(pad / 2.0).intersect(r));
                    p.galley(at, g, Color32::PLACEHOLDER);
                }
                y += gh;
            }
            None => {
                hairline(&p, Pos2::new(r.left() + side, y + pad / 2.0), inner, false, color(theme.popup_border), theme);
                y += rule_h;
            }
        }
    }
    (r, label, moving)
}

/// The palette: what is typed at the bottom, the visible window of rows over it, the best match
/// next to it. Wide ones show the code around the selected row beside them.
/// True while it moves (see `Glide`).
#[allow(clippy::too_many_arguments)]
fn draw_palette(p: &egui::Painter, screen: Rect, theme: &Theme, font: &FontId, pal: &Palette, g: &mut Glide, hits: &mut Hits, dt: f32) -> bool {
    let (pad, rh, line, side, bw) = (theme.padding, theme.row_height, theme.pill_height, 1.5 * theme.padding, theme.border_width);
    let low = matches!(pal.kind, Kind::Ex | Kind::Search | Kind::SearchBack);
    let (wide, rises) = (pal.previews(), pal.rises());
    let most = if wide { theme.files_width } else { theme.popup_width }.min(screen.width() - 2.0 * pill::margin(theme));
    let room = ((screen.height() - 2.0 * pill::margin(theme) - line - pad) / rh).max(1.0) as usize;
    let shown = (if wide { theme.files_rows } else { theme.popup_rows }.max(1.0) as usize).min(room);
    let rows = if wide { shown } else { shown.min(pal.matches.len()) };
    if g.fade.value == 0.0 {
        g.pose.reset();
    }
    let mut moving = g.pose.step(&pal.poke, g.fade.target > 0.0, theme, dt);

    // The foot: a title or the prompt's label, what is typed, and asides at the right.
    let text = |t: &str, c: Rgb| p.layout_no_wrap(t.into(), font.clone(), color(c));
    let muted = |t: &str| text(t, theme.popup_muted);
    let titled = pal.titled();
    // A prompt is the pill, typed in: as wide as the text until there are rows.
    let fits = !titled && !pal.is_picker();
    let label = text(if titled { "" } else { pal.prompt() }, if pal.typed() { theme.popup_muted } else { theme.popup_text });
    let gap = if low || titled { 0.0 } else { pad / 2.0 };
    let mut asides: Vec<(std::sync::Arc<egui::Galley>, Option<&'static str>)> = Vec::new(); // from the right
    if pal.kind == Kind::Diagnostics {
        asides.push((muted(if pal.project { "project" } else { "this file" }), Some("picker.scope")));
        // The quick fix last, so that nothing moves when it comes; while it fades out a click does nothing.
        g.fix.target = pal.fixable() as u8 as f32;
        moving |= g.fix.step(dt, theme.fade_ms(&g.fix));
        for (keys, what, cmd) in &pal.hints {
            let fix = *cmd == "picker.quick_fix";
            let c = if fix { color(theme.popup_accent).gamma_multiply(g.fix.value) } else { color(theme.popup_muted) };
            asides.push((p.layout_no_wrap(format!("{keys} {what}"), font.clone(), c), (!fix || pal.fixable()).then_some(*cmd)));
        }
    } else if !pal.hints.is_empty() {
        for (keys, what, cmd) in pal.hints.iter().rev() {
            asides.push((muted(&format!("{keys} {what}")), Some(cmd)));
        }
    } else if low {
        asides.extend((!pal.note.is_empty()).then(|| (muted(&pal.note), None)));
    } else if pal.typed() && (titled || !pal.is_empty()) {
        asides.push((muted(&pal.matches.len().to_string()), None));
        asides.push((p.layout_job(clipped(pal.about_row(), font, theme.popup_muted, most / 2.0)), None));
    }
    asides.retain(|a| a.0.size().x > 0.0);
    let asides_w: f32 = asides.iter().map(|a| a.0.size().x + pad).sum();
    let lead = side + label.size().x + gap;
    let input = pal.pick.is_none().then(|| prompt_line(p, pal, font, theme, most - lead - asides_w - side));
    let natural = lead + input.as_ref().map_or(0.0, |(t, _)| t.size().x) + theme.cursor_width + asides_w + side;
    g.width.target = if fits && rows == 0 { natural.min(most) } else { most };
    if g.fade.value == 0.0 || !fits {
        g.width.value = g.width.target;
    }
    moving |= g.width.step(dt, theme.popup_anim_ms);
    let w = g.width.value;
    let line_h = label.size().y;
    g.head.target = line + input.as_ref().map_or(0.0, |(t, _)| (t.size().y - line_h).max(0.0));
    if g.fade.value == 0.0 || g.snap {
        g.head.value = g.head.target;
    }
    moving |= g.head.step(dt, theme.popup_anim_ms);
    moving |= g.to(g.head.target + if rows > 0 { rh * rows as f32 + pad } else { 0.0 }, pal.selected.saturating_sub(shown - 1), pal.selected, dt, theme);

    let size = Vec2::new(w, g.height.value);
    let frame = Rect::from_min_size(Pos2::new(screen.center().x - w / 2.0, screen.bottom() - pill::margin(theme) - size.y), size);
    let head = frame.with_min_y(frame.bottom() - g.head.value);
    let poked = g.pose.draw(p, frame, theme, dt);
    sheet(p, frame, theme);
    g.pose.draw_paws(p, frame, theme);
    *hits = Hits { card: Some(frame), poked, prompt: true, ..Hits::default() };

    let y = head.top() + line / 2.0;
    let mid = |g: &egui::Galley, x: f32| Pos2::new(x, y - g.size().y / 2.0);
    let left = frame.left() + side;
    if rows > 0 {
        p.rect_filled(Rect::from_min_size(Pos2::new(left, head.top()), Vec2::new(w - 2.0 * side, bw)), 0.0, color(theme.popup_border));
    }
    let mut x = left + label.size().x;
    p.galley(mid(&label, left), label, Color32::PLACEHOLDER);
    let mut right = frame.right() - side;
    for (g, cmd) in asides {
        let at = mid(&g, right - g.size().x);
        hits.buttons.extend(cmd.map(|c| (Rect::from_min_size(at, g.size()).expand2(Vec2::new(pad / 2.0, line / 4.0)), c)));
        right = at.x - pad;
        p.galley(at, g, Color32::PLACEHOLDER);
    }
    if pal.kind == Kind::Diagnostics {
        // How many of each: a click shows only those.
        for (i, what) in ["error", "warning", "info", "hint"].into_iter().enumerate() {
            let n = pal.counts[i + 1];
            if n == 0 {
                continue;
            }
            let t = format!("{n} {what}{}", if n == 1 || what == "info" { "" } else { "s" });
            let g = text(&t, if pal.severity as usize == i + 1 { theme.popup_accent } else { theme.popup_muted });
            let at = mid(&g, x + pad);
            x = at.x + g.size().x;
            hits.buttons.push((Rect::from_min_size(at, g.size()).expand2(Vec2::new(pad / 2.0, line / 4.0)), ["picker.only_errors", "picker.only_warnings", "picker.only_info", "picker.only_hints"][i]));
            p.galley(at, g, Color32::PLACEHOLDER);
        }
        if pal.counts[0] == 0 {
            p.galley(Pos2::new(x + pad, y - line_h / 2.0), muted("none"), Color32::PLACEHOLDER);
        }
    }
    let input_x = x + gap;
    if let Some(c) = &pal.pick {
        // The color picker: a swatch and the color as it will be written, in place of the input.
        let sw = theme.ui_font_size * 1.2;
        let r = Rect::from_min_size(Pos2::new(input_x, y - sw / 2.0), Vec2::splat(sw));
        p.rect_filled(r, theme.radius / 2.0, picked(c.rgba()));
        p.rect_stroke(r, theme.radius / 2.0, Stroke::new(bw, color(theme.popup_border)), StrokeKind::Inside);
        p.text(Pos2::new(r.right() + pad / 2.0, y), Align2::LEFT_CENTER, c.text(), font.clone(), color(theme.popup_text));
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
    if rows == 0 {
        return moving;
    }

    let split = if wide { frame.center().x } else { frame.right() };
    let list = Rect::from_min_max(Pos2::new(frame.left(), frame.top() + pad / 2.0), Pos2::new(split, (head.top() - pad / 2.0).max(frame.top() + pad / 2.0)));
    if wide {
        let area = Rect::from_min_max(Pos2::new(split, list.top()), Pos2::new(frame.right(), list.bottom()));
        faded(p, area.min, area.height(), true, &[(0.0, 0.0), (0.14, 1.0), (0.86, 1.0), (1.0, 0.0)], color(theme.popup_border), theme);
        draw_code(p, area.shrink2(Vec2::new(side, 0.0)), theme, pal);
    }
    let p = p.with_clip_rect(list.intersect(p.clip_rect()));
    let row_y = |i: f32| if rises { list.bottom() - rh * (i + 1.0 - g.scroll.value) } else { list.top() + rh * (i - g.scroll.value) };
    hits.rows = Some(if rises { (list, -rh, row_y(-1.0)) } else { (list, rh, row_y(0.0)) });
    // The color picker's bars run between the widest channel name and the widest value.
    let bar = pal.pick.as_ref().map(|_| (left + muted("Saturation").size().x + pad, frame.right() - side - muted("100%").size().x - pad));
    hits.bar = bar;
    if !pal.matches.is_empty() {
        selected_row(&p, Rect::from_min_size(Pos2::new(list.left(), row_y(g.sel.value)), Vec2::new(list.width(), rh)), theme);
    }
    let first = g.scroll.value.floor() as usize;
    for (i, (item, matched)) in pal.matches.iter().enumerate().skip(first).take(rows + 1) {
        let row_top = row_y(i as f32);
        let cy = row_top + rh / 2.0;
        let mut right = list.right() - side;
        // Rows line up with what is typed under them.
        let mut x = if low { input_x } else { left };
        let loc = pal.locs.get(*item);
        if let Some(l) = loc.filter(|l| l.sev > 0) {
            let dot = theme.ui_font_size * 0.25;
            p.circle_filled(Pos2::new(x + dot, cy), dot, color(theme.diagnostic[(l.sev as usize).min(4) - 1]));
            x += 2.0 * dot + 0.7 * pad;
        } else if matches!(pal.kind, Kind::Files | Kind::Recent | Kind::Buffers | Kind::FilesFind | Kind::FilesJump | Kind::FilesVisited) {
            let path = pal.item(*item);
            let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
            x = draw_icon(&p, Pos2::new(x, cy), name, path.ends_with('/') || pal.kind == Kind::FilesVisited, theme, font);
        }
        let poke = pal.poke.says().filter(|_| pal.dated(*item));
        let aside = poke.map_or_else(|| pal.aside(*item), |s| s.into());
        if !aside.is_empty() {
            let g = p.layout_job(clipped(&aside, font, theme.popup_muted, (right - x) / 2.0));
            right -= g.size().x;
            p.galley(Pos2::new(right, cy - g.size().y / 2.0), g, Color32::PLACEHOLDER);
            right -= pad;
        }
        let mut job = LayoutJob::default();
        for (ci, ch) in pal.item(*item).chars().enumerate() {
            let c = if matched.binary_search(&(ci as u32)).is_ok() { theme.popup_match } else { theme.popup_text };
            job.append(ch.encode_utf8(&mut [0; 4]), 0.0, TextFormat::simple(font.clone(), color(c)));
        }
        job.wrap = TextWrapping { max_width: (right - x).max(0.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let galley = p.layout_job(job);
        p.galley(Pos2::new(x, cy - galley.size().y / 2.0), galley, color(theme.popup_text));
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
    }
    moving
}

/// How high a previewed line of code is, in its text's heights.
const CODE_LINE: f32 = 1.25;

/// The code around a picker's selected row, that line on the selection's color, in the middle.
fn draw_code(p: &egui::Painter, area: Rect, theme: &Theme, pal: &Palette) {
    let p = &p.with_clip_rect(area.expand2(Vec2::new(theme.padding, 0.0)).intersect(p.clip_rect()));
    let mono = FontId::monospace(theme.ui_font_size);
    let line_h = p.layout_no_wrap(" ".into(), mono.clone(), Color32::PLACEHOLDER).size().y * CODE_LINE;
    let n = ((area.height() / line_h) as usize).min(pal.preview.len());
    let first = pal.preview_line.map_or(0, |l| l.saturating_sub(n / 2).min(pal.preview.len() - n));
    for (i, line) in pal.preview[first..first + n].iter().enumerate() {
        let r = Rect::from_min_size(area.min + Vec2::new(0.0, line_h * i as f32), Vec2::new(area.width(), line_h));
        if pal.preview_line == Some(first + i) {
            p.rect_filled(r.expand2(Vec2::new(theme.padding / 2.0, 0.0)), theme.row_radius.min(line_h / 3.0), color(theme.popup_selected));
        }
        let g = p.layout_job(code_line(line, pal.preview_hl.as_ref().map(|h| (h, first + i)), &mono, theme.popup_doc, theme, area.width()));
        p.galley(Pos2::new(r.left(), r.center().y - g.size().y / 2.0), g, Color32::PLACEHOLDER);
    }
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

/// The file manager (yazi-style): a sheet with three columns (parent, current, preview), the folder
/// and the find or filter under them. The current column's selection and scroll glide.
#[allow(clippy::too_many_arguments)]
fn draw_files(p: &egui::Painter, room: Rect, theme: &Theme, font: &FontId, fm: &FileManager, g: &mut Glide, hits: &mut Hits, image: &mut Option<(usize, egui::TextureHandle, Smooth)>, dt: f32) -> bool {
    let (pad, rh, bw, side) = (theme.padding, theme.row_height, theme.border_width, 1.5 * theme.padding);
    let mono = FontId::monospace(theme.ui_font_size);
    let r = room.shrink(pill::margin(theme));
    g.max.target = fm.look.max as u8 as f32;
    if g.fade.value == 0.0 {
        g.max.value = g.max.target;
    }
    let growing = g.max.step(dt, theme.popup_anim_ms);
    let fits = ((r.height() - pad - theme.pill_height) / rh) as usize;
    let few = (theme.files_rows as usize).min(fits).max(1);
    let small = Vec2::new(theme.files_width.min(r.width()), rh * few as f32 + pad + theme.pill_height);
    let size = small + (r.size().max(small) - small) * g.max.value;
    // Where the lists scroll to; while it shrinks more rows are still on screen.
    let rows = if fm.look.max { fits.max(1) } else { few };
    let drawn = ((size.y - pad - theme.pill_height) / rh).ceil() as usize + 1;
    let r = Rect::from_min_size(Pos2::new(r.center().x - size.x / 2.0, r.bottom() - size.y), size);
    sheet(p, r, theme);
    let p = &p.with_clip_rect(r.shrink(bw).intersect(p.clip_rect()));

    // The foot: the folder, what is typed after it, and how many entries.
    let foot = r.with_min_y(r.bottom() - theme.pill_height);
    p.rect_filled(Rect::from_min_size(foot.min + Vec2::new(side, 0.0), Vec2::new(r.width() - 2.0 * side, bw)), 0.0, color(theme.popup_border));
    let y = foot.center().y;
    let mut notes = vec![format!("{} items", fm.entries.len())];
    if fm.entries.len() == 1 {
        notes[0].pop();
    }
    notes.extend(fm.hidden.then(|| "hidden shown".into()));
    notes.extend((!fm.marked.is_empty()).then(|| format!("{} marked", fm.marked.len())));
    notes.extend((!fm.task.is_empty()).then(|| fm.task.clone()));
    let mut right = foot.right() - side;
    for n in notes {
        right = p.text(Pos2::new(right, y), Align2::RIGHT_CENTER, n, font.clone(), color(theme.popup_muted)).left() - pad;
    }
    let dir = prowl_core::palette::tilde(&fm.dir);
    let name = dir.rfind('/').map_or(0, |i| i + 1);
    let mut job = clipped(&dir[..name], font, theme.popup_muted, (right - r.left() - side).max(0.0));
    job.append(&dir[name..], 0.0, TextFormat::simple(font.clone(), color(theme.popup_text)));
    let g_dir = p.layout_job(job);
    let x = r.left() + side + g_dir.size().x + pad;
    p.galley(Pos2::new(r.left() + side, y - g_dir.size().y / 2.0), g_dir, Color32::PLACEHOLDER);
    let query = fm.query();
    if let Some((what, text)) = query {
        let s = p.text(Pos2::new(x, y), Align2::LEFT_CENTER, format!("{what}{text}"), font.clone(), color(theme.popup_match));
        if fm.typing {
            p.rect_filled(Rect::from_min_size(Pos2::new(s.right(), y - theme.ui_font_size / 2.0), Vec2::new(theme.cursor_width, theme.ui_font_size)), 0.0, color(theme.cursor));
        }
    }

    // Columns.
    let body = Rect::from_min_max(r.min + Vec2::new(0.0, pad / 2.0), Pos2::new(r.right(), foot.top() - pad / 2.0));
    let parts: f32 = theme.files_columns.iter().map(|c| c.max(0.0)).sum::<f32>().max(1.0);
    let mut x = body.left();
    let cols = theme.files_columns.map(|c| {
        let col = Rect::from_x_y_ranges(x..=x + body.width() * c.max(0.0) / parts, body.y_range());
        x = col.right();
        col
    });
    for c in &cols[1..] {
        faded(p, c.min, c.height(), true, &[(0.0, 0.0), (0.14, 1.0), (0.86, 1.0), (1.0, 0.0)], color(theme.popup_border), theme);
    }
    // What is shown of each entry fades in when it changes; the git signs keep their own place.
    if g.detail.1 != fm.look.detail {
        g.detail = (Smooth { target: 1.0, ..Smooth::default() }, fm.look.detail);
    }
    let fading = g.detail.0.step(dt, theme.popup_anim_ms);
    let shown = g.detail.0.value;
    // The selected row stays near the middle once the list is longer than the column.
    let first = |sel: usize, n: usize| sel.saturating_sub(rows / 2).min(n.saturating_sub(rows));
    // `here`: the current folder's column; `base`: the name's color.
    let entry = |p: &egui::Painter, col: Rect, top: f32, e: &prowl_core::fm::Entry, detail: Detail, base: Rgb| {
        let here = col == cols[1];
        let cy = top + rh / 2.0;
        // Marked (Space): the name in the accent color, a dot before it.
        let marked = here && fm.marked.contains(&fm.dir.join(&e.name));
        let sign = if fm.legacy || !here { "" } else { e.git.sign() };
        let c = if marked { theme.popup_accent } else if sign == "!" { e.git.color(theme).unwrap_or(base) } else { base };
        if marked {
            p.circle_filled(Pos2::new(col.left() + pad, cy), pad / 6.0, color(c));
        }
        let x = draw_icon(p, Pos2::new(col.left() + side, cy), &e.name, e.dir, theme, font);
        let sign = p.layout_no_wrap(sign.into(), font.clone(), color(e.git.color(theme).unwrap_or(c)));
        let sign_w = if sign.size().x > 0.0 { sign.size().x + pad } else { 0.0 };
        let mut right = col.right() - side;
        let text = e.detail(detail);
        if !text.is_empty() {
            let faint = color(theme.popup_muted).gamma_multiply(if here { shown } else { 1.0 });
            let d = p.layout_no_wrap(text, font.clone(), faint);
            // Too narrow for both: the name matters more.
            if d.size().x < (right - x) / 2.0 {
                right -= d.size().x;
                p.galley(Pos2::new(right, cy - d.size().y / 2.0), d, faint);
                right -= pad;
            }
        }
        // The query's match in the current column in the match color.
        let mut job = clipped(&e.name, font, c, (right - x - sign_w).max(0.0));
        if let Some(m) = query.filter(|q| here && !q.1.is_empty()).and_then(|q| prowl_core::fm::filter_match(&e.name, q.1)) {
            let wrap = job.wrap;
            job = LayoutJob::default();
            for (range, sc) in [(0..m.start, c), (m.clone(), theme.popup_match), (m.end..e.name.len(), c)] {
                job.append(&e.name[range], 0.0, TextFormat::simple(font.clone(), color(sc)));
            }
            job.wrap = wrap;
        }
        let g = p.layout_job(job);
        p.galley(Pos2::new(x + g.size().x + pad, cy - sign.size().y / 2.0), sign, Color32::PLACEHOLDER);
        p.galley(Pos2::new(x, cy - g.size().y / 2.0), g, Color32::PLACEHOLDER);
    };
    let base = |e: &prowl_core::fm::Entry| if e.dir { theme.files_dir } else { theme.popup_text };
    let top = body.top();

    // Parent, muted but for the current directory.
    let pc = &p.with_clip_rect(cols[0].intersect(p.clip_rect()));
    let pf = first(fm.parent_sel.unwrap_or(0), fm.parent.len());
    for (i, e) in fm.parent.iter().enumerate().skip(pf).take(drawn) {
        let row_top = top + rh * (i - pf) as f32;
        entry(pc, cols[0], row_top, e, Detail::None, if Some(i) == fm.parent_sel { theme.popup_text } else { theme.popup_muted });
    }

    // Current, the selection and scroll gliding.
    let same = g.sel.target == fm.selected as f32 && !g.snap;
    let mut moving = fading | growing | g.to(0.0, first(fm.selected, fm.entries.len()), fm.selected, dt, theme);
    let cc = &p.with_clip_rect(cols[1].intersect(p.clip_rect()));
    let row_y = |i: f32| top + rh * (i - g.scroll.value);
    *hits = Hits { card: Some(r), rows: Some((cols[1], rh, row_y(0.0))), cols: Some(cols), ..Hits::default() };
    if !fm.entries.is_empty() {
        let bar = Rect::from_min_size(Pos2::new(cols[1].left() + bw, row_y(g.sel.value)), Vec2::new(cols[1].width() - bw, rh));
        selected_row(cc, bar, theme);
    }
    let cf = g.scroll.value.floor().max(0.0) as usize;
    for (i, e) in fm.entries.iter().enumerate().skip(cf).take(drawn + 1) {
        entry(cc, cols[1], row_y(i as f32), e, fm.look.detail, base(e));
    }
    if fm.entries.is_empty() {
        cc.text(Pos2::new(cols[1].left() + side, top + rh / 2.0), Align2::LEFT_CENTER, "empty", font.clone(), color(theme.popup_muted));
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
            for (i, e) in es.iter().enumerate().skip(vf).take(drawn + 1) {
                entry(vc, cols[2], top + rh * (i as f32 - from), e, Detail::None, base(e));
            }
        }
        Preview::Text(lines) => {
            let mut y = top + pad / 4.0;
            for (i, l) in lines.iter().enumerate().skip(vf) {
                if y > body.bottom() {
                    break;
                }
                let g = vc.layout_job(code_line(l, fm.preview_hl.as_ref().map(|h| (h, i)), &mono, theme.popup_doc, theme, (cols[2].width() - 2.0 * side).max(0.0)));
                let gh = g.size().y * CODE_LINE;
                if i == vf {
                    y -= gh * from.fract();
                }
                vc.galley(Pos2::new(cols[2].left() + side, y), g, color(theme.popup_doc));
                y += gh;
            }
        }
        Preview::Note(n) => {
            vc.text(Pos2::new(cols[2].left() + side, top + rh / 2.0), Align2::LEFT_CENTER, n, font.clone(), color(theme.popup_muted));
        }
        Preview::Archive(listing) => match listing.found.get() {
            Some(Ok(es)) => {
                for (i, (depth, e)) in es.iter().enumerate().skip(vf).take(drawn + 1) {
                    let col = cols[2].with_min_x(cols[2].left() + pad * *depth as f32);
                    entry(vc, col, top + rh * (i as f32 - from), e, Detail::Size, base(e));
                }
            }
            found => {
                let note = found.and_then(|r| r.as_ref().err()).map_or("loading…", |e| e);
                vc.text(Pos2::new(cols[2].left() + side, top + rh / 2.0), Align2::LEFT_CENTER, note, font.clone(), color(theme.popup_muted));
            }
        },
        Preview::Image(cell) => match cell.get() {
            None => {
                vc.text(Pos2::new(cols[2].left() + side, top + rh / 2.0), Align2::LEFT_CENTER, "loading…", font.clone(), color(theme.popup_muted));
            }
            Some(Err(e)) => {
                vc.text(Pos2::new(cols[2].left() + side, top + rh / 2.0), Align2::LEFT_CENTER, e, font.clone(), color(theme.popup_muted));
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
                    let area = Rect::from_min_max(Pos2::new(cols[2].left() + side, top + pad / 2.0), Pos2::new(cols[2].right() - side, body.bottom() - pad / 2.0));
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
        if strip.height() == 0.0 {
            *bar = TabBar::default(); // one tab: no bar
            continue;
        }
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

        // At the bottom of the strip, so that the tabs slide in with it.
        let full = theme.tabbar_height;
        let (h, cy) = ((2.0 * fs).min(full), strip.bottom() - full / 2.0);
        let top = cy - h / 2.0;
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
                    hairline(&p, Pos2::new(x, ty + h), w, false, color(theme.md_border), theme);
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
                    p.rect_filled(Rect::from_min_size(Pos2::new(x, ty), Vec2::new(w, h)), theme.row_radius, color(theme.md_code_bg));
                    for (ly, g) in rows {
                        p.galley(Pos2::new(x + pad, ly), g, Color32::PLACEHOLDER);
                    }
                }
            }
            Kind::Rule => {
                h = (fs * 0.25).round().max(1.0);
                hairline(&p, Pos2::new(x, ty + h / 2.0), w, false, color(theme.md_border), theme);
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
                        if r + 1 < rows.len() {
                            p.rect_filled(Rect::from_min_size(Pos2::new(x, ry + rh), Vec2::new(cx - x, theme.border_width)), 0.0, color(theme.md_border));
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

/// A pane of lists beside what they are about, without boxes: the lists' column, the other one, and
/// the line between them. The last pane down ends above the pill.
fn two_columns(p: &egui::Painter, area: Rect, width: f32, rise: f32, theme: &Theme, line: Rgb) -> (Rect, Rect) {
    let area = area.with_max_y(above_pill(p, area, theme)).translate(Vec2::new(0.0, rise * theme.padding / 2.0));
    let (gap, top) = (2.0 * theme.padding, area.top() + theme.padding);
    let left = Rect::from_min_max(Pos2::new(area.left() + inset(theme) + theme.padding / 2.0, top), Pos2::new(area.left() + inset(theme) + width, area.bottom()));
    let right = Rect::from_min_max(Pos2::new(left.right() + 2.0 * gap, top), Pos2::new((area.right() - gap).max(left.right() + 2.0 * gap), area.bottom()));
    faded(p, Pos2::new(left.right() + gap, top), left.height(), true, &[(0.0, 0.0), (0.14, 1.0), (0.86, 1.0), (1.0, 0.0)], color(line), theme);
    (left, right)
}

/// Where a pane's content ends: its bottom, or above the pill when that is over it.
fn above_pill(p: &egui::Painter, area: Rect, theme: &Theme) -> f32 {
    area.bottom().min(p.ctx().content_rect().bottom() - pill::margin(theme) - theme.pill_height - theme.padding / 2.0)
}

/// A list's title and at the right how many it has, on the row at the top of `r`.
fn heading(p: &egui::Painter, r: Rect, title: &str, count: &str, theme: &Theme, [title_c, count_c]: [Rgb; 2]) {
    let (font, y) = (FontId::proportional(theme.ui_font_size), r.top() + theme.row_height / 2.0);
    let n = p.text(Pos2::new(r.right(), y), Align2::RIGHT_CENTER, count, font.clone(), color(count_c));
    cut_at(p, r.left(), n.left() - theme.padding, y, title, &font, title_c);
}

/// `s` with an "s" unless `n` is 1.
fn many(n: usize, s: &str) -> String {
    format!("{n} {s}{}", if n == 1 { "" } else { "s" })
}

/// A build buffer: the project, its targets, options and tests on the left, the step's output on the
/// right, problems with their paths clickable. The pill says what the keys do. Fades and rises in
/// like the preview. True while anything moves.
fn draw_build(p: &egui::Painter, area: Rect, theme: &Theme, buf: usize, b: &mut prowl_core::build::Build, links: &mut Vec<(Rect, usize, usize)>, dt: f32) -> bool {
    use prowl_core::build::{BUTTON, FILE};
    b.fade.target = 1.0;
    let mut moving = b.fade.step(dt, theme.popup_anim_ms);
    let mut p = p.with_clip_rect(area.intersect(p.clip_rect()));
    p.multiply_opacity(b.fade.value);
    let (pad, fs, rh) = (theme.padding, theme.ui_font_size, theme.row_height);
    let font = FontId::proportional(fs);
    let mono = FontId::monospace(fs);
    let (left, right) = two_columns(&p, area, (area.width() * 0.25).clamp(fs * 14.0, fs * 24.0), 1.0 - b.fade.value, theme, theme.build_border);

    // The project, then what it is built with: a click on the system switches it, on the build
    // directory lists the others.
    let mut y = left.top();
    let cy = y + rh / 2.0;
    let mut x = cut_at(&p, left.left(), left.right(), cy, &b.root.file_name().unwrap_or_default().to_string_lossy(), &font, theme.build_text) + pad;
    let kind = b.options.iter().find(|o| o.0 == "buildtype" || o.0 == "CMAKE_BUILD_TYPE").map(|o| o.1.clone()).filter(|v| !v.is_empty() && v != "none");
    let dir = format!("{}/", b.dir.file_name().unwrap_or_default().to_string_lossy());
    let about = [Some((b.system.name().to_string(), b.switchable.then_some(6))), b.compiler.clone().map(|c| (c, None)), Some((dir, (b.system == prowl_core::build::System::Meson).then_some(8))), prowl_core::build::standard(&b.options).map(|s| (s, None)), kind.map(|k| (k, None))];
    for (what, button) in about.into_iter().flatten() {
        let end = cut_at(&p, x, left.right(), cy, &what, &font, theme.build_muted);
        links.extend(button.map(|k| (Rect::from_x_y_ranges(x..=end, y..=y + rh), buf, BUTTON + k)));
        x = end + pad / 2.0;
    }
    y += rh;
    // The build file changed since configuring: a click configures.
    if b.stale {
        let r = Rect::from_x_y_ranges(left.x_range(), y..=y + rh);
        cut_at(&p, r.left(), r.right(), r.center().y, &format!("{} changed: configure again", b.system.file()), &font, theme.build_warn);
        links.push((r, buf, BUTTON));
        y = r.bottom();
    }

    let configured = !b.targets.is_empty() || !b.options.is_empty();
    let passed = b.tests.iter().filter(|t| t.1 == Some(true)).count();
    let ran = b.tests.iter().any(|t| t.1.is_some());
    let counts = [b.targets.len().to_string(), String::new(), if ran { format!("{passed} of {}", b.tests.len()) } else { b.tests.len().to_string() }];
    let lp = p.with_clip_rect(Rect::from_x_y_ranges(area.x_range(), left.y_range()).intersect(p.clip_rect()));
    for (k, (title, n)) in [("Targets", b.targets.len()), ("Options", b.options.len()), ("Tests", b.tests.len())].into_iter().enumerate() {
        y += pad / 2.0;
        hairline(&lp, Pos2::new(left.left(), y), left.width(), false, color(theme.build_border), theme);
        y += pad / 2.0;
        heading(&lp, left.with_min_y(y), title, if n > 0 { &counts[k] } else { "" }, theme, [theme.build_text, theme.build_muted]);
        y += rh;
        if n == 0 {
            cut_at(&lp, left.left(), left.right(), y + rh / 2.0, if configured || k > 0 { "none" } else { "not configured yet" }, &font, theme.build_muted);
            y += rh;
        }
        for i in 0..n {
            let cy = y + rh / 2.0;
            y += rh;
            // Name and value; the tests' dots.
            let (name, value, dot) = match k {
                0 => (&b.targets[i].0, b.targets[i].1.as_str(), None),
                1 => (&b.options[i].0, b.options[i].1.as_str(), None),
                _ => (&b.tests[i].0, "", Some(match b.tests[i].1 {
                    Some(true) => theme.build_ok,
                    Some(false) => theme.build_error,
                    None => theme.build_muted,
                })),
            };
            let mut x = left.left();
            if let Some(c) = dot {
                lp.circle_filled(Pos2::new(x + fs / 4.0, cy), fs / 4.0, color(c));
                x += fs / 2.0 + 0.7 * pad;
            }
            let (nc, vc) = if k == 1 { (theme.build_muted, theme.build_text) } else { (theme.build_text, theme.build_muted) };
            let v = cut(&lp, value, &font, vc, left.width() * 0.6);
            let vx = left.right() - v.size().x;
            cut_at(&lp, x, vx - pad, cy, name, &font, nc);
            lp.galley(Pos2::new(vx, cy - v.size().y / 2.0), v, Color32::PLACEHOLDER);
        }
    }

    // Right: how the step stands, then its output.
    let done = b.output.lock().expect("build output").done;
    let (status, sc) = match (b.step, done) {
        (None, _) => ("Ready".to_string(), theme.build_muted),
        (Some(s), None) => (format!("{}…", s.doing()), theme.build_accent),
        (Some(s), Some((Some(0), _))) => (format!("{} finished", s.name()), theme.build_ok),
        (Some(s), Some((Some(c), _))) => (format!("{} failed (exit {c})", s.name()), theme.build_error),
        (Some(s), Some((None, _))) => (format!("{} stopped", s.name()), theme.build_warn),
    };
    let cy = right.top() + rh / 2.0;
    let end = cut_at(&p, right.left(), right.right(), cy, &status, &font, sc);
    if let Some((_, secs)) = done {
        cut_at(&p, end + pad, right.right(), cy, &format!("{secs:.1} s"), &font, theme.build_muted);
    }

    // The output, scrolled; the current problem on the selection's color.
    let view = right.with_min_y(right.top() + rh + pad / 2.0);
    let lh = (fs * 1.7).round();
    let o = b.output.lock().expect("build output");
    let tx = view.left();
    // Long lines wrap at a character count: the output font is monospace.
    // shortcut: a tab or a wide character counts as one column, so such a line may wrap a row later than counted; measure rows by layout if compiler output shows it.
    let cw = p.layout_no_wrap("0".into(), mono.clone(), Color32::PLACEHOLDER).size().x.max(1.0);
    let cols = (((view.right() - tx) / cw).floor() as usize).max(8);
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
    let pv = p.with_clip_rect(view.expand2(Vec2::new(pad, 0.0)).intersect(p.clip_rect()));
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
        let link = || TextFormat { underline: Stroke::new(theme.border_width, color(theme.build_link)), ..fmt(theme.build_link) };
        match pi.map(|i| &b.problems[i]) {
            Some(pr) => {
                let c = if pr.error { theme.build_error } else { theme.build_warn };
                if b.current == pi {
                    pv.rect_filled(Rect::from_min_size(Pos2::new(view.left(), ly), Vec2::new(view.width(), h)).expand2(Vec2::new(0.7 * pad, 0.0)), theme.row_radius.min(lh / 2.5), color(theme.build_problem_bg));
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
        pv.text(Pos2::new(tx, view.top() + lh / 2.0), Align2::LEFT_CENTER, "no output yet", font.clone(), color(theme.build_muted));
    }
    moving
}

/// The start page: Prowl's icon and name, the recent files with the selected one lit, and one line of
/// keys (two in a narrow pane), hairlines between them. Fades and rises in. True while anything moves.
/// The wheel scrolls it in a pane too short for the page.
#[allow(clippy::too_many_arguments)]
fn draw_dashboard(p: &egui::Painter, area: Rect, theme: &Theme, buf: usize, d: &mut prowl_core::dashboard::Dashboard, st: &mut PreviewState, pointer: Pos2, dt: f32) -> bool {
    use prowl_core::dashboard::{KEY, KEYS, RECENT};
    d.fade.target = 1.0;
    d.glide.target = d.selected as f32;
    let mut moving = d.fade.step(dt, theme.popup_anim_ms) | d.glide.step(dt, theme.popup_anim_ms);
    let mut p = p.with_clip_rect(area.intersect(p.clip_rect()));
    p.multiply_opacity(d.fade.value);
    let (pad, fs) = (theme.padding, theme.ui_font_size);
    let font = FontId::proportional(fs);
    let (muted, text) = (color(theme.dash_muted), color(theme.dash_text));
    let w = theme.dash_max_width.min(area.width() - 4.0 * pad);
    if w <= 0.0 {
        return moving;
    }
    let row_h = (theme.row_height * 1.17).round();
    // The keys as wide as they are, spread over the line; three in a row where six do not fit.
    let keys: Vec<_> = KEYS
        .iter()
        .zip(&d.keys)
        .enumerate()
        .filter(|(_, (_, key))| !key.is_empty())
        .map(|(i, ((label, _), key))| (i, p.layout_no_wrap(key.clone(), font.clone(), text), p.layout_no_wrap((*label).into(), font.clone(), Color32::PLACEHOLDER)))
        .collect();
    let gap = pad / 2.0;
    let wide = |k: &(usize, std::sync::Arc<egui::Galley>, std::sync::Arc<egui::Galley>)| k.1.size().x + gap + k.2.size().x;
    let per_line = if keys.iter().map(|k| wide(k) + pad).sum::<f32>() - pad > w - pad { 3 } else { KEYS.len() };
    let space = 2.0 * pad;
    let side = theme.dash_icon_size;
    let h = side + 2.0 * space + row_h * (RECENT + keys.len().div_ceil(per_line)) as f32 + 2.0 * pad;
    let left = (area.center().x - w / 2.0).round();
    let right = left + w;
    d.max = (h + 2.0 * pad - area.height()).max(0.0);
    d.scroll.target = d.scroll.target.min(d.max);
    moving |= d.scroll.step(dt, theme.scroll_anim_ms);
    let mut y = (area.top() + ((area.height() - h) * 0.38).max(pad) + (1.0 - d.fade.value) * pad / 2.0 - d.scroll.value).round();
    let mut hit = |r: Rect, at: usize| {
        let r = r.intersect(area);
        if r.is_positive() {
            st.links.push((r, buf, at));
        }
        r.contains(pointer)
    };

    let px = (side * p.ctx().pixels_per_point()).round().max(1.0) as u32;
    if st.icon.as_ref().is_none_or(|i| i.0 != px) {
        // A broken icon file leaves the space empty.
        st.icon = prowl_core::picture::app_icon(px).ok().map(|img| (px, p.ctx().load_texture("app icon", egui::ColorImage::from_rgba_unmultiplied([px as usize; 2], img.as_raw()), egui::TextureOptions::LINEAR)));
    }
    if let Some((_, tex)) = &st.icon {
        p.image(tex.id(), Rect::from_min_size(Pos2::new(left, y), Vec2::splat(side)), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
    p.text(Pos2::new(left + side + 1.8 * pad, y + side / 2.0), Align2::LEFT_CENTER, "Prowl", FontId::new(theme.dash_title_size, egui::FontFamily::Name(BOLD.into())), text);
    y += side + space;

    let rule = |y: f32| hairline(&p, Pos2::new(left, y), w, false, color(theme.dash_border), theme);
    rule(y);
    y += pad / 2.0;
    if d.recent.is_empty() {
        p.text(Pos2::new(left + pad, y + row_h / 2.0), Align2::LEFT_CENTER, "Files you open show up here", font.clone(), muted);
    } else {
        let sel = Rect::from_min_size(Pos2::new(left, y + d.glide.value * row_h), Vec2::new(w, row_h));
        p.rect_filled(sel, theme.row_radius, color(theme.dash_selected));
    }
    for (i, f) in d.recent.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(left, y + i as f32 * row_h), Vec2::new(w, row_h));
        hit(r, i);
        let m = r.center().y;
        let end = p.text(Pos2::new(right - pad, m), Align2::RIGHT_CENTER, &f.when, font.clone(), muted).left() - pad;
        // The name first, its directory in what is left.
        let x = cut_at(&p, left + pad, end, m, &f.name, &font, theme.dash_text) + pad;
        cut_at(&p, x, end, m, &f.dir, &font, theme.dash_muted);
    }
    y += RECENT as f32 * row_h + pad / 2.0;
    rule(y);
    y += pad / 2.0;
    for line in keys.chunks(per_line) {
        let free = w - 2.0 * pad - line.iter().map(wide).sum::<f32>();
        let mut x = left + pad;
        for k in line {
            let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(wide(k), row_h));
            let g = &mut d.hover[k.0];
            g.target = hit(r.expand2(Vec2::new(gap, 0.0)), KEY + k.0) as u8 as f32;
            moving |= g.step(dt, theme.popup_anim_ms);
            let at = |x: f32, g: &egui::Galley| Pos2::new(x, r.center().y - g.size().y / 2.0);
            p.galley(at(x, &k.1), k.1.clone(), text);
            p.galley(at(x + k.1.size().x + gap, &k.2), k.2.clone(), muted.lerp_to_gamma(text, g.value));
            x += r.width() + (free / (line.len().max(2) - 1) as f32).max(gap);
        }
        y += row_h;
    }
    moving
}

/// A git buffer: the branch, then files, branches, stashes, submodules and commits on the left, the
/// selected item's diff on the right. Branches, stashes and submodules are folded to their titles until
/// they get the focus. A click on a row selects it. Fades and rises in. True while anything moves.
#[allow(clippy::too_many_arguments)]
fn draw_git(p: &egui::Painter, area: Rect, theme: &Theme, buf: usize, g: &mut prowl_core::git::Git, st: &mut PreviewState, dt: f32) -> bool {
    use prowl_core::git::{BRANCHES, COMMITS, FILES, STASHES, SUBMODULES};
    let fresh = g.fade.value == 0.0;
    g.fade.target = 1.0;
    let mut moving = g.fade.step(dt, theme.popup_anim_ms);
    let mut p = p.with_clip_rect(area.intersect(p.clip_rect()));
    p.multiply_opacity(g.fade.value);
    let (pad, fs, rh) = (theme.padding, theme.ui_font_size, theme.row_height);
    let font = FontId::proportional(fs);
    let mono = FontId::monospace(fs);
    let (left, right) = two_columns(&p, area, (area.width() * 0.29).clamp(fs * 16.0, fs * 28.0), 1.0 - g.fade.value, theme, theme.git_border);

    // The branch and how it stands to its upstream.
    let cy = left.top() + rh / 2.0;
    let end = cut_at(&p, left.left(), left.right(), cy, &g.branch, &font, theme.git_text);
    let note = g.job.as_ref().map(|(what, _)| format!("{what}…"));
    cut_at(&p, end + pad, left.right(), cy, note.as_deref().unwrap_or(&g.upstream), &font, if note.is_some() { theme.git_accent } else { theme.git_muted });

    // How many rows each list gets: folded ones unfold with the focus, the files take at most half of
    // what the others leave, the commits the rest.
    let shown = [FILES, BRANCHES, STASHES, SUBMODULES, COMMITS].map(|k| k != SUBMODULES || !g.submodules.is_empty());
    let mut rows = [0, g.len(BRANCHES).clamp(1, 8), g.len(STASHES).clamp(1, 5), g.len(SUBMODULES).min(5), 0];
    let folds = |k: usize| matches!(k, BRANCHES | STASHES | SUBMODULES);
    for (k, open) in g.open.iter_mut().enumerate() {
        open.target = (!folds(k) || k == g.panel) as u8 as f32;
        if fresh {
            open.value = open.target;
        }
        moving |= open.step(dt, theme.popup_anim_ms);
    }
    let lists = shown.iter().filter(|s| **s).count() as f32;
    let unfolded = |rows: &[usize; 5]| [BRANCHES, STASHES, SUBMODULES].map(|k| if shown[k] { rows[k] as f32 * g.open[k].target } else { 0.0 }).iter().sum::<f32>();
    let room = (left.height() - rh - lists * (rh + pad)) / rh - unfolded(&rows);
    rows[FILES] = g.len(FILES).clamp(1, (room / 2.0).max(1.0) as usize);
    rows[COMMITS] = (room - rows[FILES] as f32).max(1.0) as usize;

    let mut y = left.top() + rh;
    for k in [FILES, BRANCHES, STASHES, SUBMODULES, COMMITS].into_iter().filter(|k| shown[*k]) {
        let (n, on) = (g.len(k), g.panel == k);
        y += pad / 2.0;
        hairline(&p, Pos2::new(left.left(), y), left.width(), false, color(theme.git_border), theme);
        y += pad / 2.0;
        let head = Rect::from_min_size(Pos2::new(left.left(), y), Vec2::new(left.width(), rh));
        heading(&p, head, ["Files", "Branches", "Stash", "Submodules", "Commits"][k], &if k == COMMITS { String::new() } else { n.to_string() }, theme, [if on { theme.git_accent } else { theme.git_text }, theme.git_muted]);
        st.links.push((head, buf, k << 20 | g.sel[k]));
        y = head.bottom();
        let area = Rect::from_min_size(Pos2::new(left.left(), y), Vec2::new(left.width(), rh * rows[k] as f32)).expand2(Vec2::new(0.7 * pad, 0.0));
        y += area.height() * g.open[k].value;
        if g.open[k].value == 0.0 {
            continue;
        }
        let mut lp = p.with_clip_rect(area.with_max_y(y).intersect(p.clip_rect()));
        lp.multiply_opacity(g.open[k].value);
        if n == 0 {
            let none = if k == FILES { "nothing to commit" } else { "none" };
            cut_at(&lp, left.left(), left.right(), area.top() + rh / 2.0, none, &font, theme.git_muted);
            continue;
        }
        // A list without the focus keeps its selection, fainter.
        let fill = color(theme.git_selected).gamma_multiply(if on { 1.0 } else { 0.45 });
        let list = PanelRows::new(&lp, area, rh, n, g.sel[k], fill, &mut g.glide[k], fresh, dt, theme);
        moving |= list.moving;
        let pc = &list.p;
        for i in (list.first..n).take(rows[k] + 1) {
            let cy = list.row(i, buf, k, &mut st.links);
            let (x, end) = (left.left(), left.right());
            let hash = |h: &str| pc.text(Pos2::new(x, cy), Align2::LEFT_CENTER, h, mono.clone(), color(theme.git_hash)).right() + pad;
            match k {
                FILES => {
                    // Its state in the index, then in the worktree.
                    let f = &g.files[i];
                    let mut sx = x;
                    for (c, staged) in [(f.x, true), (f.y, false)] {
                        let c_color = if c == '?' { theme.git_muted } else if staged { theme.git_staged } else { theme.git_unstaged };
                        if c != ' ' && (c != '?' || staged) {
                            sx = pc.text(Pos2::new(sx, cy), Align2::LEFT_CENTER, c, mono.clone(), color(c_color)).right();
                        }
                    }
                    let (dir, name) = f.path.trim_end_matches('/').rsplit_once('/').unwrap_or(("", &f.path));
                    let end_name = cut_at(pc, x + 2.0 * fs, end, cy, name, &font, theme.git_text);
                    let d = cut(pc, dir, &font, theme.git_muted, (end - end_name - pad).max(0.0));
                    if end - end_name - pad > 2.0 * fs {
                        pc.galley(Pos2::new(end - d.size().x, cy - d.size().y / 2.0), d, Color32::PLACEHOLDER);
                    }
                }
                BRANCHES => {
                    let (current, name) = &g.branches[i];
                    cut_at(pc, x, end, cy, name, &font, if *current { theme.git_accent } else { theme.git_text });
                }
                STASHES => {
                    let (name, subject) = &g.stashes[i];
                    cut_at(pc, hash(name), end, cy, subject, &font, theme.git_text);
                }
                SUBMODULES => {
                    let s = &g.submodules[i];
                    let c = if s.other || s.changed { theme.git_unstaged } else { theme.git_muted };
                    let state = pc.text(Pos2::new(end, cy), Align2::RIGHT_CENTER, s.state(), font.clone(), color(c));
                    cut_at(pc, hash(&s.hash), state.left() - pad, cy, &s.path, &font, theme.git_text);
                }
                _ => {
                    let (h, subject) = &g.commits[i];
                    cut_at(pc, hash(h), end, cy, subject, &font, if i == 0 || (on && i == g.sel[k]) { theme.git_text } else { theme.popup_doc });
                }
            }
        }
    }

    // The diff: the file and which side, then its lines, scrolled.
    let cy = right.top() + rh / 2.0;
    let hunks = g.hunks();
    let filed = g.panel == FILES;
    if !g.title.is_empty() {
        let end = cut_at(&p, right.left(), right.right(), cy, &g.title, &font, theme.git_text);
        let side = match g.lines {
            _ if hunks == 0 || !filed => g.side.to_string(),
            Some((a, c)) => format!("hunk {} of {hunks}, {}, {} picked", g.hunk + 1, g.side, many(a.abs_diff(c) + 1, "line")),
            None => format!("hunk {} of {hunks}, {}", g.hunk + 1, g.side),
        };
        cut_at(&p, end + pad, right.right(), cy, &side, &font, theme.git_muted);
    }
    let view = right.with_min_y(right.top() + rh + pad / 2.0);
    let lh = (fs * 1.7).round();
    g.height = g.diff.len() as f32 * lh + pad;
    (g.page, g.line) = (view.height(), lh);
    g.scroll.target = g.scroll.target.clamp(0.0, (g.height - g.page).max(0.0));
    moving |= g.scroll.step(dt, theme.scroll_anim_ms);
    let wide = view.expand2(Vec2::new(0.7 * pad, 0.0));
    let pv = p.with_clip_rect(wide.intersect(p.clip_rect()));
    // The selected hunk of a file's diff (the one `d s`/`d u`/`d r` act on): the others fade back.
    let hunk = g.hunk_range().filter(|_| filed).unwrap_or_default();
    for (i, l) in g.diff.iter().enumerate().skip((g.scroll.value / lh).max(0.0) as usize) {
        let ly = view.top() + i as f32 * lh - g.scroll.value;
        if ly > view.bottom() {
            break;
        }
        let row = Rect::from_min_size(Pos2::new(wide.left(), ly), Vec2::new(wide.width(), lh));
        let mut pv = pv.clone();
        if !hunk.is_empty() && !hunk.contains(&i) {
            pv.multiply_opacity(theme.inactive_opacity);
        }
        // Lines picked with `v`: an accent tint, the cursor's line outlined.
        if let Some((a, c)) = g.lines
            && (a.min(c)..=a.max(c)).contains(&i)
        {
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
            pv.rect_filled(row, 0.0, color(c).gamma_multiply(0.12));
        }
        // `@@ -1,2 +3,4 @@ fn name`: the function, and the line it is at now.
        if let Some((at, name)) = l.strip_prefix("@@ ").and_then(|l| l.split_once(" @@")) {
            if i > 0 {
                hairline(&pv, Pos2::new(view.left(), ly), view.width(), false, color(theme.git_border), theme);
            }
            let line = at.rsplit('+').next().and_then(|n| n.split(',').next()).unwrap_or_default();
            let c = if hunk.start == i && !hunk.is_empty() { theme.git_accent } else { theme.git_muted };
            let mut x = view.left();
            if !name.trim().is_empty() {
                x = cut_at(&pv, x, view.right() - 6.0 * fs, row.center().y, name.trim(), &mono, c) + pad;
            }
            cut_at(&pv, x, view.right(), row.center().y, &format!("line {line}"), &font, if name.trim().is_empty() { c } else { theme.git_muted });
            continue;
        }
        // shortcut: long diff lines are cut with "…"; wrap them as the build output does if that hides too much.
        cut_at(&pv, view.left(), view.right(), row.center().y, l, &mono, c.unwrap_or(if l.starts_with('\\') { theme.git_muted } else { theme.git_text }));
    }
    if g.diff.is_empty() {
        cut_at(&pv, view.left(), view.right(), view.top() + lh / 2.0, if g.len(g.panel) == 0 { "nothing here" } else { "no diff" }, &font, theme.git_muted);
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
            p.rect_filled(row, theme.row_radius, fill);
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
    let side = inset(theme) + theme.padding / 2.0;
    let inner = Rect::from_min_max(area.min + Vec2::new(side, theme.padding), Pos2::new((area.right() - side).max(area.left() + side), above_pill(&p, area, theme)));
    (p, inner.translate(Vec2::new(0.0, (1.0 - fade.value) * theme.padding / 2.0)), moving)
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

/// The debugger's side pane: the program, then the call stack, the variables tree, watches and
/// breakpoints, rows clickable. The buttons are in the pill. True while anything moves.
#[allow(clippy::too_many_arguments)]
fn draw_debug(p: &egui::Painter, area: Rect, theme: &Theme, buf: usize, d: &prowl_core::debug::Debug, dp: &mut prowl_core::debug::Pane, links: &mut Vec<(Rect, usize, usize)>, dt: f32) -> bool {
    use prowl_core::debug::{BREAKPOINTS, STACK, VARS, WATCH};
    let fresh = dp.fade.value == 0.0;
    let (p, inner, mut moving) = fade_in(p, area, theme, &mut dp.fade, dt);
    let (pad, fs, rh) = (theme.padding, theme.ui_font_size, theme.row_height);
    let font = FontId::proportional(fs);
    let mono = FontId::monospace(fs);

    let s = d.session.as_ref();
    let cy = inner.top() + rh / 2.0;
    let name = d.program().map_or("Debugger", |p| p.rsplit('/').next().unwrap_or(p));
    let end = cut_at(&p, inner.left(), inner.right(), cy, name, &font, theme.debug_text);
    let about = s.map_or("no session".into(), |s| s.thread.map_or(String::new(), |t| format!("thread {t}")));
    cut_at(&p, end + pad, inner.right(), cy, &about, &font, theme.debug_muted);

    // Call stack (up to 8 rows), watches (4), breakpoints (5); variables what they need of the rest.
    let mut n = [d.len(STACK).clamp(1, 8), 0, d.len(WATCH).clamp(1, 4), d.len(BREAKPOINTS).clamp(1, 5)];
    let rest = (inner.height() - rh - 4.0 * (rh + pad)) / rh - n.iter().sum::<usize>() as f32;
    n[VARS] = d.len(VARS).clamp(1, rest.max(1.0) as usize);
    let mut y = inner.top() + rh;
    for panel in [STACK, VARS, WATCH, BREAKPOINTS] {
        let on = d.panel == panel;
        let count = d.len(panel);
        y += pad / 2.0;
        hairline(&p, Pos2::new(inner.left(), y), inner.width(), false, color(theme.debug_border), theme);
        y += pad / 2.0;
        let title = ["Call stack", "Variables", "Watch", "Breakpoints"][panel];
        heading(&p, inner.with_min_y(y), title, "", theme, [if on { theme.debug_accent } else { theme.debug_text }, theme.debug_muted]);
        y += rh;
        let (left, right) = (inner.left(), inner.right());
        // Fainter in a panel without the focus.
        let list = Rect::from_min_size(Pos2::new(left, y), Vec2::new(inner.width(), rh * n[panel] as f32)).expand2(Vec2::new(0.7 * pad, 0.0));
        y = list.bottom();
        let fill = color(theme.debug_selected).gamma_multiply(if on { 1.0 } else { 0.45 });
        let rows = PanelRows::new(&p, list, rh, count, d.sel[panel], fill, &mut dp.glide[panel], fresh, dt, theme);
        moving |= rows.moving;
        let pc = &rows.p;
        // A row's right-hand text, then its left-hand text in what is left.
        let pair = |cy: f32, x: f32, l: &str, lc: Rgb, rt: &str, rc: Rgb| {
            let g = cut(pc, rt, &mono, rc, (right - x) * 0.5);
            let rx = right - g.size().x;
            pc.galley(Pos2::new(rx, cy - g.size().y / 2.0), g, Color32::PLACEHOLDER);
            cut_at(pc, x, rx - pad, cy, l, &mono, lc);
        };
        if count == 0 {
            let empty = ["not paused", "not paused", "a adds one", "F9 sets one on the cursor's line"][panel];
            cut_at(pc, left, right, list.top() + rh / 2.0, empty, &font, theme.debug_muted);
        }
        let place = |path: &std::path::Path, line: usize| format!("{}:{}", path.file_name().unwrap_or_default().to_string_lossy(), line + 1);
        for i in (rows.first..count).take(n[panel] + 1) {
            let cy = rows.row(i, buf, panel, links);
            match panel {
                STACK => {
                    let Some(f) = s.and_then(|s| s.frames.get(i)) else { continue };
                    let at = f.path.as_ref().map_or(String::new(), |p| place(p, f.line));
                    // The frame shown in the accent color.
                    pair(cy, left, &f.name, if i == d.frame { theme.debug_accent } else { theme.debug_text }, &at, theme.debug_muted);
                }
                VARS => {
                    let v = &d.vars[i];
                    let x = left + v.depth.saturating_sub(1) as f32 * fs;
                    if v.reference > 0 {
                        pc.text(Pos2::new(x, cy), Align2::LEFT_CENTER, if v.open { "▾" } else { "▸" }, mono.clone(), color(theme.debug_muted));
                    }
                    let x = x + fs;
                    if v.depth == 0 {
                        cut_at(pc, x, right, cy, &v.name, &font, theme.debug_muted);
                        continue;
                    }
                    let end = cut_at(pc, x, right, cy, &v.name, &mono, theme.debug_name) + pad / 2.0;
                    let end = cut_at(pc, end, end + (right - end) * 0.4, cy, &v.ty, &font, theme.debug_type) + pad;
                    let g = cut(pc, &v.value, &mono, theme.debug_value, (right - end).max(0.0));
                    pc.galley(Pos2::new(right - g.size().x, cy - g.size().y / 2.0), g, Color32::PLACEHOLDER);
                }
                WATCH => {
                    let (expr, value) = &d.watches[i];
                    pair(cy, left, expr, theme.debug_text, value, theme.debug_value);
                }
                _ => {
                    let Some((path, b)) = d.breakpoint_rows().nth(i) else { continue };
                    let c = if b.condition.is_some() { theme.debug_condition } else { theme.debug_breakpoint };
                    pc.circle_filled(Pos2::new(left + fs / 4.0, cy), fs / 4.0, color(c).gamma_multiply(if b.verified || s.is_none() { 1.0 } else { 0.5 }));
                    pair(cy, left + fs / 2.0 + 0.7 * pad, &place(path, b.line), theme.debug_text, b.condition.as_deref().unwrap_or(""), theme.debug_muted);
                }
            }
        }
    }
    moving
}

/// The debug console: what the program and the adapter printed, and expressions evaluated with
/// their results, the newest at the bottom (followed unless scrolled up). True while anything moves.
fn draw_debug_console(p: &egui::Painter, area: Rect, theme: &Theme, d: &prowl_core::debug::Debug, dp: &mut prowl_core::debug::Pane, dt: f32) -> bool {
    use prowl_core::debug::Line;
    let (p, inner, mut moving) = fade_in(p, area, theme, &mut dp.fade, dt);
    let (fs, rh) = (theme.ui_font_size, theme.row_height);
    let font = FontId::proportional(fs);
    let mono = FontId::monospace(fs);
    let frame = d.session.as_ref().and_then(|s| s.frames.get(d.frame)).map_or("", |f| &f.name);
    heading(&p, inner, "Console", frame, theme, [theme.debug_muted; 2]);
    let view = inner.with_min_y(inner.top() + rh);
    let lh = (fs * 1.7).round();
    dp.height = d.console.len() as f32 * lh;
    (dp.page, dp.line) = (view.height(), lh);
    let max = (dp.height - dp.page).max(0.0);
    dp.scroll.target = if dp.follow { max } else { dp.scroll.target.clamp(0.0, max) };
    moving |= dp.scroll.step(dt, theme.scroll_anim_ms);
    let pv = p.with_clip_rect(view.intersect(p.clip_rect()));
    let tx = view.left();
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
        let g = cut(&pv, text, &mono, c, (view.right() - x).max(fs));
        pv.galley(Pos2::new(x, ly + (lh - g.size().y) / 2.0), g, Color32::PLACEHOLDER);
    }
    if d.console.is_empty() {
        pv.text(Pos2::new(tx, view.top() + lh / 2.0), Align2::LEFT_CENTER, "no output yet", font.clone(), color(theme.debug_muted));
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
    fn the_completion_menu_keeps_its_place() {
        let mut t = Default::default();
        prowl_lua::load_theme(include_str!("../../../themes/dark.lua"), "dark.lua", &mut t).unwrap();
        let theme = Theme::from_tokens(&t).unwrap();
        let room = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0));
        let rect = |y: f32, rows: f32| {
            let line = Rect::from_min_size(Pos2::new(300.0, y), Vec2::new(0.0, theme.row_height));
            menu_rect(room, line, Vec2::new(200.0, rows * theme.row_height + theme.padding), &theme)
        };
        // Below this line there is room for two rows, not for all of them.
        let low = 800.0 - 4.0 * theme.row_height;
        for rows in [theme.popup_rows, 2.0, 1.0] {
            assert!((rect(low, rows).bottom() - low).abs() < 0.01, "{rows} rows: above, on the line");
            assert!((rect(100.0, rows).top() - 100.0 - theme.row_height).abs() < 0.01, "{rows} rows: below, on the line");
        }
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
        assert_eq!(one, theme.pill_height);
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
