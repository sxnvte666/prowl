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
    palette::Palette,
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
    pub position: &'a str,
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
        Self { ctx, state, renderer: Renderer::new(device, format, RendererOptions::default()), jobs: Vec::new(), hover_rect: None, hover_area: None, hover_scroll: 0.0, shown: None, fade: Smooth::default(), menu: None }
    }

    /// Draws the chrome with the theme's fonts: `ui` for text, `mono` (the code font) for code.
    /// Each falls back to the other, then to egui's own, for glyphs it lacks.
    pub fn set_fonts(&self, mono: Option<(Vec<u8>, u32)>, ui: Option<(Vec<u8>, u32)>) {
        use egui::{FontData, FontDefinitions, FontFamily};
        let mut defs = FontDefinitions::default();
        let mut add = |name: &str, file: Option<(Vec<u8>, u32)>| {
            let (bytes, index) = file?;
            let mut data = FontData::from_owned(bytes);
            data.index = index;
            defs.font_data.insert(name.into(), Arc::new(data));
            Some(name.to_string())
        };
        let (mono, ui) = (add("prowl-mono", mono), add("prowl-ui", ui));
        for (family, first, second) in [(FontFamily::Proportional, &ui, &mono), (FontFamily::Monospace, &mono, &ui)] {
            let list = defs.families.entry(family).or_default();
            for name in [second, first].into_iter().flatten() {
                list.insert(0, name.clone());
            }
        }
        self.ctx.set_fonts(defs);
    }

    fn point(&self, x: f32, y: f32) -> Pos2 {
        Pos2::new(x, y) / self.ctx.pixels_per_point()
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
    pub fn draw(&mut self, window: &Window, device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::TextureView, size: [u32; 2], theme: &Theme, s: &Status, palette: Option<&Palette>, popups: &Popups, dt: f32) -> bool {
        let mut animating = false;
        let raw = self.state.take_egui_input(window);
        let out = self.ctx.run_ui(raw, |ui| {
            let screen = ui.ctx().content_rect();
            let bar = Rect::from_min_max(Pos2::new(screen.left(), screen.bottom() - theme.statusline_height), screen.max);
            let font = FontId::proportional(theme.ui_font_size);
            let p = ui.painter();
            p.rect_filled(bar, 0.0, color(theme.statusline_bg));
            let y = bar.center().y;
            let mode = p.text(Pos2::new(bar.left() + theme.padding, y), Align2::LEFT_CENTER, s.mode, font.clone(), color(s.mode_color));
            let left = p.text(Pos2::new(mode.right() + theme.padding, y), Align2::LEFT_CENTER, s.name, font.clone(), color(theme.statusline_text));
            let mut x = left.right() + theme.padding;
            if s.dirty {
                x = p.text(Pos2::new(x, y), Align2::LEFT_CENTER, "[+]", font.clone(), color(theme.statusline_accent)).right() + theme.padding;
            }
            p.text(Pos2::new(x, y), Align2::LEFT_CENTER, s.message, font.clone(), color(theme.statusline_accent));
            let pos = p.text(Pos2::new(bar.right() - theme.padding, y), Align2::RIGHT_CENTER, s.position, font.clone(), color(theme.statusline_text));
            p.text(Pos2::new(pos.left() - theme.padding, y), Align2::RIGHT_CENTER, s.pending, font.clone(), color(theme.statusline_accent));
            if let Some(pal) = palette {
                draw_palette(p, screen, theme, &font, pal);
                (self.menu, self.hover_rect, self.hover_area) = (None, None, None);
            } else {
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
                animating = self.fade.step(dt, theme.popup_anim_ms);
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
fn draw_palette(p: &egui::Painter, screen: Rect, theme: &Theme, font: &FontId, pal: &Palette) {
    let rows = (theme.popup_rows.max(0.0) as usize).min(pal.matches.len());
    let rh = theme.row_height;
    let w = theme.popup_width.min(screen.width() - 2.0 * theme.padding);
    let top = Pos2::new(screen.center().x - w / 2.0, screen.top() + theme.padding);
    let frame = Rect::from_min_size(top, Vec2::new(w, rh * (1 + rows) as f32));
    p.rect_filled(frame, theme.radius, color(theme.popup_bg));
    p.rect_stroke(frame, theme.radius, Stroke::new(theme.border_width, color(theme.popup_border)), StrokeKind::Inside);

    let y = top.y + rh / 2.0;
    let prompt = p.text(Pos2::new(top.x + theme.padding, y), Align2::LEFT_CENTER, pal.prompt(), font.clone(), color(theme.popup_muted));
    let input = p.text(Pos2::new(prompt.right() + theme.padding / 2.0, y), Align2::LEFT_CENTER, &pal.input, font.clone(), color(theme.popup_text));
    p.rect_filled(Rect::from_min_size(Pos2::new(input.right(), y - theme.ui_font_size / 2.0), Vec2::new(theme.cursor_width, theme.ui_font_size)), 0.0, color(theme.cursor));

    let first = pal.selected.saturating_sub(rows.saturating_sub(1));
    for (row, (item, matched)) in pal.matches.iter().enumerate().skip(first).take(rows).map(|(i, m)| (i - first, m)) {
        let row_top = top.y + rh * (1 + row) as f32;
        if first + row == pal.selected {
            p.rect_filled(Rect::from_min_size(Pos2::new(top.x, row_top), Vec2::new(w, rh)), 0.0, color(theme.popup_selected));
        }
        let mut job = LayoutJob::default();
        for (ci, ch) in pal.item(*item).chars().enumerate() {
            let c = if matched.binary_search(&(ci as u32)).is_ok() { theme.popup_match } else { theme.popup_text };
            job.append(ch.encode_utf8(&mut [0; 4]), 0.0, TextFormat::simple(font.clone(), color(c)));
        }
        let galley = p.layout_job(job);
        let pos = Pos2::new(top.x + theme.padding, row_top + (rh - galley.size().y) / 2.0);
        p.galley(pos, galley, color(theme.popup_text));
    }
}
