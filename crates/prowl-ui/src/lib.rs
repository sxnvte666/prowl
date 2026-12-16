//! UI chrome drawn with egui (decision 0001): the status line, the palette and the LSP popups. Prowl owns the event
//! loop and the keys; egui is called once per frame and draws over the text view with theme colors.

use std::sync::Arc;

use egui::{
    Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2,
    epaint::ClippedPrimitive,
    text::{LayoutJob, TextFormat, TextWrapping},
};
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use prowl_core::{
    anim::Smooth,
    lsp::{Completion, Hover, HoverLine, Inline},
    fm::{FileManager, Menu, Preview},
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
    hover_scroll: f32,
    /// The hover card being shown, kept to fade it out after the editor closed it, with the line
    /// it is anchored to (points) and how far it faded in (0..1).
    shown: Option<(Hover, Rect)>,
    fade: Smooth,
    /// The completion menu: its rect, row height and the first match shown.
    menu: Option<(Rect, f32, usize)>,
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
    /// Each pane's tab underline, gliding: x and width (points). Where each tab was drawn, with
    /// its view and buffer.
    /// Per pane also the close button's fade and the buffer whose tab shows it.
    tab_glide: Vec<([Smooth; 4], usize)>,
    /// Each tab (rect, view, buffer) and its close button.
    tab_hits: Vec<(Rect, usize, usize, Rect)>,
}

/// Tab bars, one at the top of each pane: every buffer's name, the one the pane shows lit.
#[derive(Clone, Copy)]
pub struct Tabs<'a> {
    /// Buffer names, and whether each has unsaved changes.
    pub names: &'a [(String, bool)],
    /// Each pane: its view, the buffer it shows, its strip (physical pixels: x, y, w, h), and
    /// where its tabs (buffer numbers) are in `bufs`.
    pub panes: &'a [(usize, usize, [f32; 4], std::ops::Range<usize>)],
    pub bufs: &'a [usize],
    /// The focused view: the other panes' underlines are `tabbar.unfocused`.
    pub focus: usize,
    /// The mouse pointer (physical pixels): the tab under it shows its close button. egui is
    /// not given pointer events, so the app passes it.
    pub pointer: [f32; 2],
}

/// An overlay's card and rows for the mouse: the card, then the rows' area with the row height
/// and where row 0 would sit (scrolled), and for the file manager its three columns.
#[derive(Default)]
struct Hits {
    card: Option<Rect>,
    rows: Option<(Rect, f32, f32)>,
    cols: Option<[Rect; 3]>,
    /// Things a click runs a command on: key hints, filter chips, the Buffer/Project switch.
    buttons: Vec<(Rect, &'static str)>,
}

impl Hits {
    fn button(&self, p: Pos2) -> Option<&'static str> {
        self.buttons.iter().find(|b| b.0.contains(p)).map(|b| b.1)
    }

    fn row(&self, p: Pos2) -> Option<usize> {
        let (area, rh, base) = self.rows?;
        (area.contains(p) && p.y >= base).then(|| ((p.y - base) / rh) as usize)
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
    /// Place everything at once on the next frame.
    snap: bool,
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

/// Text shown in the status line.
pub struct Status<'a> {
    pub mode: &'a str,
    pub mode_color: Rgb,
    pub name: &'a str,
    pub dirty: bool,
    pub message: &'a str,
    /// Keys of an unfinished command.
    pub pending: &'a str,
    /// "recording @a" while a macro records.
    pub recording: &'a str,
    pub position: &'a str,
    pub tabs: Tabs<'a>,
    /// Diagnostics in every file.
    pub errors: usize,
    pub warnings: usize,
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
        Self { ctx, state, renderer: Renderer::new(device, format, RendererOptions::default()), jobs: Vec::new(), hover_rect: None, hover_area: None, hover_scroll: 0.0, shown: None, fade: Smooth::default(), menu: None, pal: Glide::default(), fm: Glide::default(), fm_dir: None, fm_image: None, pal_hits: Hits::default(), fm_hits: Hits::default(), ctx_menu: Glide::default(), menu_hits: Hits::default(), tab_glide: Vec::new(), tab_hits: Vec::new() }
    }

    /// Draws the chrome with the theme's fonts: `ui` for text, `mono` (the code font) for code.
    /// Each falls back to the other, then to `icons` (file icons), then to egui's own.
    pub fn set_fonts(&self, mono: Option<(Vec<u8>, u32)>, ui: Option<(Vec<u8>, u32)>, icons: Option<(Vec<u8>, u32)>) {
        use egui::{FontData, FontDefinitions, FontFamily};
        let mut defs = FontDefinitions::default();
        let mut add = |name: &str, file: Option<(Vec<u8>, u32)>| {
            let (bytes, index) = file?;
            let mut data = FontData::from_owned(bytes);
            data.index = index;
            defs.font_data.insert(name.into(), Arc::new(data));
            Some(name.to_string())
        };
        let (mono, ui, icons) = (add("prowl-mono", mono), add("prowl-ui", ui), add("prowl-icons", icons));
        for (family, first, second) in [(FontFamily::Proportional, &ui, &mono), (FontFamily::Monospace, &mono, &ui)] {
            let list = defs.families.entry(family).or_default();
            for name in [&icons, second, first].into_iter().flatten() {
                list.insert(0, name.clone());
            }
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
        if self.pal_hits.card.is_some_and(|r| r.contains(p)) {
            return self.pal_hits.button(p);
        }
        self.fm_hits.button(p)
    }

    /// The palette row (index into its matches) at the physical point (x, y).
    pub fn palette_row(&self, x: f32, y: f32) -> Option<usize> {
        self.pal_hits.row(self.point(x, y))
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

    /// The view and buffer of the tab whose close button is at the physical point (x, y).
    pub fn tab_close_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let p = Pos2::new(x, y) / self.ctx.pixels_per_point();
        self.tab_hits.iter().find(|t| t.0.contains(p) && t.3.contains(p)).map(|t| (t.1, t.2))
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
            self.hover_scroll -= dy / self.ctx.pixels_per_point();
        }
        over
    }

    /// The completion match (index into its matches) at the physical point (x, y).
    pub fn menu_row(&self, x: f32, y: f32) -> Option<usize> {
        let (r, rh, first) = self.menu?;
        let p = self.point(x, y);
        r.contains(p).then(|| first + ((p.y - r.top()) / rh) as usize)
    }

    /// Only size and scale events go to egui: keyboard and mouse belong to the text view.
    pub fn on_window_event(&mut self, window: &Window, event: &winit::event::WindowEvent) {
        if matches!(event, winit::event::WindowEvent::Resized(_) | winit::event::WindowEvent::ScaleFactorChanged { .. }) {
            let _ = self.state.on_window_event(window, event);
        }
    }

    /// Draws the chrome; `dt` (seconds) advances the hover card's fade. True while it fades.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, window: &Window, device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::TextureView, size: [u32; 2], theme: &Theme, s: &Status, overlays: &Overlays, popups: &Popups, dt: f32) -> bool {
        let Overlays { palette, closing, files, files_closing, menu, menu_closing } = *overlays;
        let mut animating = false;
        let raw = self.state.take_egui_input(window);
        let mut out = self.ctx.run_ui(raw, |ui| {
            let screen = ui.ctx().content_rect();
            let bar = Rect::from_min_max(Pos2::new(screen.left(), screen.bottom() - theme.statusline_height), screen.max);
            let font = FontId::proportional(theme.ui_font_size);
            let p = ui.painter();
            p.rect_filled(bar, 0.0, color(theme.statusline_bg));
            let y = bar.center().y;
            let mode = p.text(Pos2::new(bar.left() + theme.padding, y), Align2::LEFT_CENTER, s.mode, font.clone(), color(s.mode_color));
            let mut x = mode.right() + theme.padding;
            if !s.recording.is_empty() {
                x = p.text(Pos2::new(x, y), Align2::LEFT_CENTER, s.recording, font.clone(), color(theme.statusline_accent)).right() + theme.padding;
            }
            let left = p.text(Pos2::new(x, y), Align2::LEFT_CENTER, s.name, font.clone(), color(theme.statusline_text));
            let mut x = left.right() + theme.padding;
            if s.dirty {
                x = p.text(Pos2::new(x, y), Align2::LEFT_CENTER, "[+]", font.clone(), color(theme.statusline_accent)).right() + theme.padding;
            }
            p.text(Pos2::new(x, y), Align2::LEFT_CENTER, s.message, font.clone(), color(theme.statusline_accent));
            let mut right = p.text(Pos2::new(bar.right() - theme.padding, y), Align2::RIGHT_CENTER, s.position, font.clone(), color(theme.statusline_text)).left();
            for (n, what, c) in [(s.warnings, "warning", theme.diagnostic[1]), (s.errors, "error", theme.diagnostic[0])] {
                if n > 0 {
                    let text = format!("{n} {what}{}", if n == 1 { "" } else { "s" });
                    right = p.text(Pos2::new(right - theme.padding, y), Align2::RIGHT_CENTER, text, font.clone(), color(c)).left();
                }
            }
            p.text(Pos2::new(right - theme.padding, y), Align2::RIGHT_CENTER, s.pending, font.clone(), color(theme.statusline_accent));
            animating |= draw_tabs(&mut self.tab_glide, &mut self.tab_hits, p, ui.ctx().pixels_per_point(), theme, s.tabs, dt);
            // The file manager and palettes fade and rise in like the hover card, and fade out after they closed.
            let room = Rect::from_min_max(screen.min, Pos2::new(screen.right(), bar.top()));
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
                animating |= self.fm.fade.step(dt, theme.popup_anim_ms);
            } else {
                (self.fm_dir, self.fm_hits) = (None, Hits::default());
            }
            self.pal.fade.target = if palette.is_some() { 1.0 } else { 0.0 };
            if let Some(pal) = palette.or(closing) {
                let mut fp = p.clone();
                fp.multiply_opacity(self.pal.fade.value);
                let screen = screen.translate(Vec2::new(0.0, (1.0 - self.pal.fade.value) * theme.padding / 2.0));
                animating |= draw_palette(&fp, screen, theme, &font, pal, &mut self.pal, &mut self.pal_hits, dt);
                if palette.is_none() {
                    self.pal_hits = Hits::default();
                }
                animating |= self.pal.fade.step(dt, theme.popup_anim_ms);
                (self.menu, self.hover_rect, self.hover_area) = (None, None, None);
            } else if fm_shown.is_some() {
                (self.menu, self.hover_rect, self.hover_area, self.pal_hits) = (None, None, None, Hits::default());
            } else {
                self.pal_hits = Hits::default();
                // Above the status line, below or above the cursor's line, whichever fits.
                let ppp = ui.ctx().pixels_per_point();
                let room = Rect::from_min_max(screen.min, Pos2::new(screen.right(), bar.top()));
                let line = Rect::from_min_size(Pos2::new(popups.cursor[0], popups.cursor[1]) / ppp, Vec2::new(0.0, popups.line_h / ppp));
                self.menu = popups.completion.map(|c| draw_completion(p, room, line, theme, &font, c));
                // A new hover starts unscrolled, anchored where it opened; a closed one fades out.
                match popups.hover {
                    Some(h) => {
                        if self.shown.as_ref().is_none_or(|s| s.0.id != h.id) {
                            let line = match popups.pointer.filter(|_| h.mouse) {
                                Some([x, y]) => Rect::from_center_size(Pos2::new(x, y) / ppp, Vec2::new(0.0, popups.line_h / ppp)),
                                None => line,
                            };
                            self.shown = Some((h.clone(), line));
                            self.hover_scroll = 0.0;
                        }
                        self.fade.target = 1.0;
                    }
                    None => self.fade.target = 0.0,
                }
                animating |= self.fade.step(dt, theme.popup_anim_ms); // not `=`: that dropped the tab bar's glide
                let open = self.fade.target == 1.0;
                let hover = self.shown.as_ref().map(|(h, line)| {
                    let mut fp = p.clone();
                    fp.multiply_opacity(self.fade.value);
                    // Rises into place as it fades in, sinks as it fades out.
                    let line = line.translate(Vec2::new(0.0, (1.0 - self.fade.value) * theme.padding / 2.0));
                    let card = draw_hover(&fp, room, line, theme, &font, h, &mut self.hover_scroll);
                    (card, card.union(Rect::from_x_y_ranges(card.x_range(), line.y_range())))
                });
                // A fading-out card takes no clicks.
                self.hover_rect = hover.filter(|_| open).map(|h| h.0);
                self.hover_area = hover.filter(|_| open).map(|h| h.1);
                if !open && self.fade.value == 0.0 {
                    self.shown = None;
                }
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
                    animating |= self.ctx_menu.fade.step(dt, theme.popup_anim_ms);
                    if menu.is_none() {
                        self.menu_hits = Hits::default();
                    }
                }
                None => self.menu_hits = Hits::default(),
            }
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

/// A popup of `size` next to the cursor's `line`: below it when it fits in `room`, else above.
fn place(room: Rect, line: Rect, size: Vec2, gap: f32) -> Rect {
    let below = line.bottom() + gap;
    let y = if below + size.y <= room.bottom() || line.top() - room.top() < room.bottom() - below { below } else { line.top() - gap - size.y };
    let x = line.left().min(room.right() - size.x).max(room.left());
    Rect::from_min_size(Pos2::new(x, y), size)
}

fn frame(p: &egui::Painter, r: Rect, theme: &Theme) {
    p.rect_filled(r, theme.radius, color(theme.popup_bg));
    p.rect_stroke(r, theme.radius, Stroke::new(theme.border_width, color(theme.popup_border)), StrokeKind::Inside);
}

/// One line of text cut to `width` with an ellipsis.
fn clipped(text: &str, font: &FontId, c: Rgb, width: f32) -> LayoutJob {
    let mut job = LayoutJob::simple_singleline(text.to_string(), font.clone(), color(c));
    job.wrap = TextWrapping { max_width: width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    job
}

/// The completion menu: label (matched chars highlighted) and the detail, muted, on the right.
fn draw_completion(p: &egui::Painter, room: Rect, line: Rect, theme: &Theme, font: &FontId, c: &Completion) -> (Rect, f32, usize) {
    let rows = (theme.popup_rows.max(1.0) as usize).min(c.menu.matches.len());
    let first = c.menu.selected.saturating_sub(rows - 1);
    let shown = &c.menu.matches[first..first + rows];
    let pad = theme.padding;
    let width = |t: &str| p.layout_no_wrap(t.to_string(), font.clone(), Color32::PLACEHOLDER).size().x;
    let label_w = shown.iter().map(|(i, _)| width(&c.items[*i].label)).fold(0.0, f32::max);
    let detail_w = shown.iter().map(|(i, _)| width(&c.items[*i].detail)).fold(0.0, f32::max);
    let w = (label_w + detail_w + 3.0 * pad).min(theme.popup_width).min(room.width());
    let rh = theme.row_height;
    let r = place(room, line, Vec2::new(w, rh * rows as f32), pad / 2.0);
    frame(p, r, theme);
    for (row, (i, matched)) in shown.iter().enumerate() {
        let item = &c.items[*i];
        let top = r.top() + rh * row as f32;
        if first + row == c.menu.selected {
            p.rect_filled(Rect::from_min_size(Pos2::new(r.left(), top), Vec2::new(w, rh)), theme.radius, color(theme.popup_selected));
        }
        // Matched positions index the filter text; they mark the label only when it is the same.
        let marks = c.menu.item(*i) == item.label;
        let mut job = LayoutJob::default();
        for (ci, ch) in item.label.chars().enumerate() {
            let col = if marks && matched.binary_search(&(ci as u32)).is_ok() { theme.popup_match } else { theme.popup_text };
            job.append(ch.encode_utf8(&mut [0; 4]), 0.0, TextFormat::simple(font.clone(), color(col)));
        }
        job.wrap = TextWrapping { max_width: w - 2.0 * pad, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let label = p.layout_job(job);
        let label_right = r.left() + pad + label.size().x;
        p.galley(Pos2::new(r.left() + pad, top + (rh - label.size().y) / 2.0), label, color(theme.popup_text));
        let room_w = r.right() - pad - (label_right + pad);
        if room_w > 0.0 && !item.detail.is_empty() {
            let detail = p.layout_job(clipped(&item.detail, font, theme.popup_muted, room_w));
            p.galley(Pos2::new(r.right() - pad - detail.size().x, top + (rh - detail.size().y) / 2.0), detail, color(theme.popup_muted));
        }
    }
    (r, rh, first)
}

/// Hover documentation: diagnostics in their colors, code in the monospace font, text wrapped,
/// rules as lines, the server's name at the bottom. As tall as the room allows, scrolled by
/// `scroll` (clamped here). Returns where it was drawn.
fn draw_hover(p: &egui::Painter, room: Rect, line: Rect, theme: &Theme, font: &FontId, h: &Hover, scroll: &mut f32) -> Rect {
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
    let height = 2.0 * pad + blocks.iter().map(|b| b.as_ref().map_or(rule_h, |g| g.size().y)).sum::<f32>();
    let space = (room.bottom() - line.bottom()).max(line.top() - room.top()) - pad;
    let r = place(room, line, Vec2::new(w, height.min(space)), pad / 2.0);
    frame(p, r, theme);
    *scroll = scroll.clamp(0.0, (height - r.height()).max(0.0));
    let p = p.with_clip_rect(r.shrink(theme.border_width));
    let mut y = r.top() + pad - *scroll;
    for b in blocks {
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
    r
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
    let w = theme.popup_width.min(screen.width() - 2.0 * theme.padding);
    let top = Pos2::new(screen.center().x - w / 2.0, screen.top() + theme.padding);
    let moving = g.to(rh * (1 + rows) as f32, pal.selected.saturating_sub(rows.saturating_sub(1)), pal.selected, dt, theme);
    let frame = Rect::from_min_size(top, Vec2::new(w, g.height.value));
    p.rect_filled(frame, theme.radius, color(theme.popup_bg));
    p.rect_stroke(frame, theme.radius, Stroke::new(theme.border_width, color(theme.popup_border)), StrokeKind::Inside);

    let y = top.y + rh / 2.0;
    let prompt = p.text(Pos2::new(top.x + theme.padding, y), Align2::LEFT_CENTER, pal.prompt(), font.clone(), color(theme.popup_muted));
    let input = p.text(Pos2::new(prompt.right() + theme.padding / 2.0, y), Align2::LEFT_CENTER, &pal.input, font.clone(), color(theme.popup_text));
    p.rect_filled(Rect::from_min_size(Pos2::new(input.right(), y - theme.ui_font_size / 2.0), Vec2::new(theme.cursor_width, theme.ui_font_size)), 0.0, color(theme.cursor));

    let list = Rect::from_min_max(Pos2::new(top.x, top.y + rh), frame.max);
    let p = p.with_clip_rect(list.intersect(p.clip_rect()));
    let row_y = |i: f32| list.top() + rh * (i - g.scroll.value);
    *hits = Hits { card: Some(frame), rows: Some((list, rh, row_y(0.0))), ..Hits::default() };
    if !pal.matches.is_empty() {
        p.rect_filled(Rect::from_min_size(Pos2::new(top.x, row_y(g.sel.value)), Vec2::new(w, rh)), 0.0, color(theme.popup_selected));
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
        // The command's own name, for keymaps and Lua.
        if let Some(id) = pal.ids.get(*item) {
            p.text(Pos2::new(top.x + w - theme.padding, row_top + rh / 2.0), Align2::RIGHT_CENTER, id, font.clone(), color(theme.popup_muted));
        }
    }
    moving
}

/// A file's Nerd Font icon at `at` (left, vertical centre) in its `icon.*` color; returns where
/// the name goes.
fn draw_icon(p: &egui::Painter, at: Pos2, name: &str, dir: bool, theme: &Theme, font: &FontId) -> f32 {
    let (glyph, kind) = prowl_core::fm::icon(name, dir);
    let c = theme.icons.get(kind).copied().unwrap_or(theme.popup_text);
    // A square cell, as wide as the line is high: icon fonts differ in how wide their glyphs are.
    let r = p.text(at, Align2::LEFT_CENTER, glyph, font.clone(), color(c));
    at.x + r.width().max(r.height()) + theme.padding / 3.0
}

/// A line of code in syntax colors (`hl`: the highlighted lines and which one this is), the rest
/// in `base`, cut to `width`.
fn code_line(text: &str, hl: Option<(&prowl_core::syntax::Highlighted, usize)>, mono: &FontId, base: Rgb, theme: &Theme, width: f32) -> LayoutJob {
    let runs = hl.and_then(|(h, i)| Some((h, h.lines.get(i)?)));
    let mut job = LayoutJob::default();
    match runs {
        Some((h, runs)) if !runs.is_empty() => {
            for &(s, e, cap) in runs {
                let c = cap.and_then(|i| theme.syntax_color(h.lang.highlights.capture_names()[i as usize])).unwrap_or(base);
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
    let size = Vec2::new(label_w + keys_w + 3.0 * pad, rh * m.items.len() as f32 + pad / 2.0);
    let x = if at.x + size.x > room.right() { at.x - size.x } else { at.x };
    let y = if at.y + size.y > room.bottom() { at.y - size.y } else { at.y };
    let r = Rect::from_min_size(Pos2::new(x.max(room.left()), y.max(room.top())), size);
    frame(p, r, theme);
    let moving = g.to(size.y, 0, m.selected, dt, theme);
    let top = r.top() + pad / 4.0;
    *hits = Hits { card: Some(r), rows: Some((r, rh, top)), ..Hits::default() };
    let p = p.with_clip_rect(r.intersect(p.clip_rect()));
    p.rect_filled(Rect::from_min_size(Pos2::new(r.left(), top + rh * g.sel.value), Vec2::new(r.width(), rh)), 0.0, color(theme.popup_selected));
    for (i, (label, _, keys)) in m.items.iter().enumerate() {
        let cy = top + rh * (i as f32 + 0.5);
        p.text(Pos2::new(r.left() + pad, cy), Align2::LEFT_CENTER, *label, font.clone(), color(theme.popup_text));
        p.text(Pos2::new(r.right() - pad, cy), Align2::RIGHT_CENTER, keys, mono.clone(), color(theme.popup_muted));
    }
    moving
}

/// Tabs as 4 spaces (egui draws no tab stops).
fn untab(s: &str) -> std::borrow::Cow<'_, str> {
    if s.contains('\t') { s.replace('\t', "    ").into() } else { s.into() }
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
    frame(p, r, theme);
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
                let dot = (sev > 0).then(|| p.layout_no_wrap("●".into(), font.clone(), color(theme.diagnostic[sev - 1])));
                let text = p.layout_no_wrap(label.into(), font.clone(), color(theme.popup_text));
                let count = p.layout_no_wrap(pal.counts[sev].to_string(), mono.clone(), color(theme.popup_muted));
                let gap = pad / 3.0;
                let inner = dot.as_ref().map_or(0.0, |d| d.size().x + gap) + text.size().x + gap + count.size().x;
                let chip = Rect::from_min_size(Pos2::new(x, y - chip_h / 2.0), Vec2::new(inner + pad, chip_h));
                let active = pal.severity as usize == sev;
                p.rect_filled(chip, theme.radius, color(if active { theme.popup_selected } else { theme.popup_chip }));
                if active {
                    p.rect_filled(Rect::from_min_max(Pos2::new(chip.left() + theme.radius, chip.bottom() - 2.0 * bw), Pos2::new(chip.right() - theme.radius, chip.bottom())), 0.0, color(theme.popup_accent));
                }
                let mut cx = chip.left() + pad / 2.0;
                for g in [dot, Some(text), Some(count)].into_iter().flatten() {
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
            p.rect_filled(Rect::from_min_size(Pos2::new(input.right(), y - theme.ui_font_size / 2.0), Vec2::new(theme.cursor_width, theme.ui_font_size)), 0.0, color(theme.cursor));
            let count = if pal.kind == Kind::Grep { pal.matches.len().to_string() } else { format!("{} / {}", pal.matches.len(), pal.locs.len()) };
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
        p.rect_filled(bar, 0.0, color(theme.popup_selected));
        p.rect_filled(Rect::from_min_size(bar.min, Vec2::new(theme.cursor_width, rh)), 0.0, color(theme.popup_accent));
    }
    let first = g.scroll.value.floor() as usize;
    for (i, (item, matched)) in pal.matches.iter().enumerate().skip(first).take(rows + 1) {
        let row_r = Rect::from_min_size(Pos2::new(r.left(), row_y(i as f32)), Vec2::new(w, rh));
        let cy = row_r.center().y;
        let loc = pal.locs.get(*item);
        let mut left = row_r.left() + pad;
        if let Some(l) = loc.filter(|l| l.sev > 0) {
            left = p.text(Pos2::new(left, cy), Align2::LEFT_CENTER, "●", font.clone(), color(theme.diagnostic[(l.sev as usize).min(4) - 1])).right() + pad / 2.0;
        } else if matches!(pal.kind, Kind::Files | Kind::Recent | Kind::Buffers) {
            let name = pal.item(*item).rsplit('/').next().unwrap_or_default();
            left = draw_icon(p, Pos2::new(left, cy), name, false, theme, font);
        }
        let mut right = row_r.right() - pad;
        if let Some(l) = loc {
            for s in [&l.pos, &l.file] {
                if !s.is_empty() {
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
/// before it are cut off.
fn hints_row(p: &egui::Painter, xs: egui::Rangef, y: f32, hints: &[prowl_core::keymap::Hint], theme: &Theme, font: &FontId, buttons: &mut Vec<(Rect, &'static str)>) {
    let pad = theme.padding;
    let Some(((esc_keys, esc_label, esc_cmd), hints)) = hints.split_last() else { return };
    let ys = y - theme.row_height / 2.0..=y + theme.row_height / 2.0;
    let mono = FontId::monospace(theme.ui_font_size);
    let esc = p.layout_no_wrap(esc_label.to_string(), font.clone(), Color32::PLACEHOLDER).size().x + p.layout_no_wrap(esc_keys.clone(), mono, Color32::PLACEHOLDER).size().x + pad / 2.0 + pad / 3.0;
    let esc_x = xs.max - pad - esc;
    let end = hint(p, esc_x, y, esc_keys, esc_label, theme, font);
    buttons.push((Rect::from_x_y_ranges(esc_x..=end, ys.clone()), esc_cmd));
    let p = p.with_clip_rect(Rect::from_x_y_ranges(xs.min..=esc_x - pad, p.clip_rect().y_range()));
    let mut hx = xs.min + pad;
    for (keys, label, cmd) in hints {
        let end = hint(&p, hx, y, keys, label, theme, font);
        if end <= esc_x - pad {
            buttons.push((Rect::from_x_y_ranges(hx..=end, ys.clone()), cmd));
        }
        hx = end + pad;
    }
}

/// The file manager (yazi-style): a card over the editor with the path, then three columns
/// (parent, current, preview), then key hints. The current column's selection and scroll glide.
#[allow(clippy::too_many_arguments)]
fn draw_files(p: &egui::Painter, room: Rect, theme: &Theme, font: &FontId, fm: &FileManager, g: &mut Glide, hits: &mut Hits, image: &mut Option<(usize, egui::TextureHandle, Smooth)>, dt: f32) -> bool {
    hits.buttons.clear();
    let (pad, rh, bw) = (theme.padding, theme.row_height, theme.border_width);
    let mono = FontId::monospace(theme.ui_font_size);
    let r = room.shrink(2.0 * pad);
    frame(p, r, theme);
    let p = &p.with_clip_rect(r.shrink(bw).intersect(p.clip_rect()));
    let rule_h = |y: f32| p.rect_filled(Rect::from_min_size(Pos2::new(r.left(), y), Vec2::new(r.width(), bw)), 0.0, color(theme.popup_border));

    // Header: the directory, and how many entries.
    let y = r.top() + rh / 2.0;
    let dir = prowl_core::palette::tilde(&fm.dir);
    let right = p.text(Pos2::new(r.right() - pad, y), Align2::RIGHT_CENTER, format!("{}{}{}", if fm.marked.is_empty() { String::new() } else { format!("{} marked  ", fm.marked.len()) }, fm.entries.len(), if fm.hidden { "  hidden shown" } else { "" }), mono.clone(), color(theme.popup_muted)).left();
    let head = p.layout_job(clipped(&dir, font, theme.popup_text, (right - r.left() - 3.0 * pad).max(0.0)));
    let head_right = r.left() + pad + head.size().x;
    p.galley(Pos2::new(r.left() + pad, y - head.size().y / 2.0), head, color(theme.popup_text));
    // The search (`/`), after the path, with a cursor while it is typed.
    if fm.typing || !fm.filter.is_empty() {
        let s = p.text(Pos2::new(head_right + pad, y), Align2::LEFT_CENTER, format!("/{}", fm.filter), font.clone(), color(theme.popup_match));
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
    // The selected row stays near the middle once the list is longer than the column.
    let first = |sel: usize, n: usize| sel.saturating_sub(rows / 2).min(n.saturating_sub(rows));
    let entry = |p: &egui::Painter, col: Rect, top: f32, e: &prowl_core::fm::Entry| {
        let c = if e.dir { theme.files_dir } else { theme.popup_text };
        // Marked (Space): the name in the accent color, a bar at the column's right edge.
        let marked = fm.marked.iter().any(|m| m.parent() == Some(fm.dir.as_path()) && m.file_name().is_some_and(|n| *n == *e.name));
        let c = if marked && col == cols[1] {
            p.rect_filled(Rect::from_min_size(Pos2::new(col.right() - theme.cursor_width, top), Vec2::new(theme.cursor_width, rh)), 0.0, color(theme.popup_accent));
            theme.popup_accent
        } else {
            c
        };
        let x = draw_icon(p, Pos2::new(col.left() + pad, top + rh / 2.0), &e.name, e.dir, theme, font);
        // The search's match in the current column in the match color.
        let mut job = clipped(&e.name, font, c, (col.right() - pad - x).max(0.0));
        if let Some(m) = (col == cols[1] && !fm.filter.is_empty()).then(|| prowl_core::fm::filter_match(&e.name, &fm.filter)).flatten() {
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
            pc.rect_filled(Rect::from_min_size(Pos2::new(cols[0].left(), row_top), Vec2::new(cols[0].width(), rh)), 0.0, color(theme.popup_chip));
        }
        entry(pc, cols[0], row_top, e);
    }

    // Current, the selection and scroll gliding.
    let mut moving = g.to(0.0, first(fm.selected, fm.entries.len()), fm.selected, dt, theme);
    let cc = &p.with_clip_rect(cols[1].intersect(p.clip_rect()));
    let row_y = |i: f32| top + rh * (i - g.scroll.value);
    (hits.card, hits.rows, hits.cols) = (Some(r), Some((cols[1], rh, row_y(0.0))), Some([cols[0], cols[1], cols[2]]));
    if !fm.entries.is_empty() {
        let bar = Rect::from_min_size(Pos2::new(cols[1].left() + bw, row_y(g.sel.value)), Vec2::new(cols[1].width() - bw, rh));
        cc.rect_filled(bar, 0.0, color(theme.popup_selected));
        cc.rect_filled(Rect::from_min_size(bar.min, Vec2::new(theme.cursor_width, rh)), 0.0, color(theme.popup_accent));
    }
    let cf = g.scroll.value.floor().max(0.0) as usize;
    for (i, e) in fm.entries.iter().enumerate().skip(cf).take(rows + 2) {
        entry(cc, cols[1], row_y(i as f32), e);
    }
    if fm.entries.is_empty() {
        cc.text(Pos2::new(cols[1].left() + pad, top + rh / 2.0), Align2::LEFT_CENTER, "empty", font.clone(), color(theme.popup_muted));
    }

    // Preview.
    let vc = &p.with_clip_rect(cols[2].intersect(p.clip_rect()));
    match &fm.preview {
        Preview::Dir(es) => {
            for (i, e) in es.iter().take(rows + 1).enumerate() {
                entry(vc, cols[2], top + rh * i as f32, e);
            }
        }
        Preview::Text(lines) => {
            let mut y = top + pad / 4.0;
            for (i, l) in lines.iter().enumerate() {
                if y > body.bottom() {
                    break;
                }
                let g = vc.layout_job(code_line(l, fm.preview_hl.as_ref().map(|h| (h, i)), &mono, theme.popup_doc, theme, (cols[2].width() - 2.0 * pad).max(0.0)));
                let gh = g.size().y;
                vc.galley(Pos2::new(cols[2].left() + pad, y), g, color(theme.popup_doc));
                y += gh;
            }
        }
        Preview::Note(n) => {
            vc.text(Pos2::new(cols[2].left() + pad, top + rh / 2.0), Align2::LEFT_CENTER, n, font.clone(), color(theme.popup_muted));
        }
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

/// Each pane's tab bar (design: Main), the shown buffer's tab scrolled into view, its
/// underline gliding to it. True while an underline moves.
fn draw_tabs(glides: &mut Vec<([Smooth; 4], usize)>, hits: &mut Vec<(Rect, usize, usize, Rect)>, p: &egui::Painter, ppp: f32, theme: &Theme, tabs: Tabs, dt: f32) -> bool {
    hits.clear();
    glides.resize(tabs.panes.len(), Default::default());
    let pointer = Some(Pos2::new(tabs.pointer[0], tabs.pointer[1]) / ppp);
    let font = FontId::proportional(theme.ui_font_size);
    let pad = theme.padding;
    let mut moving = false;
    for ((vi, buf, r, range), (glide, closing)) in tabs.panes.iter().zip(glides) {
        let (vi, r, list) = (*vi, *r, &tabs.bufs[range.clone()]);
        let shown = list.iter().position(|b| b == buf).unwrap_or(0);
        let strip = Rect::from_min_size(Pos2::new(r[0], r[1]) / ppp, Vec2::new(r[2], r[3]) / ppp);
        p.rect_filled(strip, 0.0, color(theme.tabbar_bg));
        let p = p.with_clip_rect(strip);
        // Each tab: its file's icon (as in the file manager) and its name.
        let galleys: Vec<_> = list.iter().map(|&b| &tabs.names[b]).enumerate().map(|(i, (name, dirty))| {
            let c = if i == shown { theme.tabbar_active_text } else { theme.tabbar_text };
            let (glyph, kind) = prowl_core::fm::icon(name, false);
            let icon = p.layout_no_wrap(glyph.into(), font.clone(), color(theme.icons.get(kind).copied().unwrap_or(c)));
            (icon, p.layout_no_wrap(if *dirty { format!("{name} •") } else { name.clone() }, font.clone(), color(c)))
        }).collect();
        // The icon in a square cell (icon fonts differ in width), as `draw_icon` does.
        let icon_w = |g: &egui::Galley| g.size().x.max(g.size().y) + pad / 3.0;
        let width = |(icon, text): &(std::sync::Arc<egui::Galley>, std::sync::Arc<egui::Galley>)| icon_w(icon) + text.size().x + 2.0 * pad;
        let mut hovered = false;
        let right = |i: usize| galleys[..=i].iter().map(width).sum::<f32>();
        // Scrolled left just enough that the shown tab ends inside the strip.
        let mut x = strip.left() - (right(shown.min(galleys.len().saturating_sub(1))) - strip.width()).max(0.0);
        for (i, g) in galleys.into_iter().enumerate() {
            let tab = Rect::from_min_size(Pos2::new(x, strip.top()), Vec2::new(width(&g), strip.height()));
            if i == shown {
                p.rect_filled(tab, 0.0, color(theme.tabbar_active));
                [glide[0].target, glide[1].target] = [tab.left(), tab.width()];
            }
            let (icon, g) = g;
            let text_x = tab.left() + pad + icon_w(&icon);
            // The close button takes the icon's square on the tab under the pointer: the icon
            // fades out as the × fades in, so tabs need no room of their own for it.
            let side = icon.size().x.max(icon.size().y);
            let close = Rect::from_min_size(Pos2::new(tab.left() + pad, tab.center().y - side / 2.0), Vec2::splat(side));
            if pointer.is_some_and(|pt| tab.intersect(strip).contains(pt)) {
                (hovered, *closing) = (true, list[i]);
            }
            let a = if *closing == list[i] { glide[3].value } else { 0.0 };
            let icon_pos = Pos2::new(close.left(), tab.center().y - icon.size().y / 2.0);
            // Where the icon's ink is: the × is centered on it (fonts differ in where glyphs sit in the line).
            let ink = icon.mesh_bounds.translate(icon_pos.to_vec2());
            p.add(egui::epaint::TextShape::new(icon_pos, icon, Color32::PLACEHOLDER).with_opacity_factor(1.0 - a));
            if a > 0.0 {
                if pointer.is_some_and(|pt| close.contains(pt)) {
                    p.rect_filled(Rect::from_center_size(ink.center(), Vec2::splat(side)).expand(2.0), theme.radius, color(theme.tabbar_close_hover).gamma_multiply(a));
                }
                let x = p.layout_no_wrap("×".into(), FontId::proportional(theme.ui_font_size * 1.2), color(theme.tabbar_close).gamma_multiply(a));
                let at = ink.center() - x.mesh_bounds.center().to_vec2();
                p.galley(at, x, Color32::PLACEHOLDER);
            }
            p.galley(Pos2::new(text_x, tab.center().y - g.size().y / 2.0), g, Color32::PLACEHOLDER);
            hits.push((tab.intersect(strip), vi, list[i], close));
            x = tab.right();
        }
        // glide[2]: 1 in the focused pane, 0 elsewhere; the underline's color fades between them.
        glide[2].target = if vi == tabs.focus { 1.0 } else { 0.0 };
        if glide[1].value == 0.0 {
            [glide[0].value, glide[1].value, glide[2].value] = [glide[0].target, glide[1].target, glide[2].target];
        }
        glide[3].target = if hovered { 1.0 } else { 0.0 };
        moving |= glide[0].step(dt, theme.cursor_anim_ms) | glide[1].step(dt, theme.cursor_anim_ms) | glide[2].step(dt, theme.popup_anim_ms) | glide[3].step(dt, theme.popup_anim_ms);
        let accent = color(theme.tabbar_unfocused).lerp_to_gamma(color(theme.tabbar_accent), glide[2].value);
        let line = 2.0 * theme.border_width;
        p.rect_filled(Rect::from_min_size(Pos2::new(glide[0].value, strip.bottom() - line), Vec2::new(glide[1].value, line)), 0.0, accent);
    }
    moving
}



