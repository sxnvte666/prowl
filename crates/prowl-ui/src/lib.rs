//! UI chrome drawn with egui (decision 0001): the status line and the palette. Prowl owns the event
//! loop and the keys; egui is called once per frame and draws over the text view with theme colors.

use std::sync::Arc;

use egui::{
    Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2,
    epaint::ClippedPrimitive,
    text::{LayoutJob, TextFormat},
};
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use prowl_core::{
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

fn color(c: Rgb) -> Color32 {
    let [r, g, b] = rgb_bytes(c);
    Color32::from_rgb(r, g, b)
}

impl StatusBar {
    pub fn new(window: &Arc<Window>, device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let ctx = egui::Context::default();
        let state = egui_winit::State::new(ctx.clone(), egui::ViewportId::ROOT, window, Some(window.scale_factor() as f32), None, None);
        Self { ctx, state, renderer: Renderer::new(device, format, RendererOptions::default()), jobs: Vec::new() }
    }

    /// Only size and scale events go to egui: keyboard and mouse belong to the text view.
    pub fn on_window_event(&mut self, window: &Window, event: &winit::event::WindowEvent) {
        if matches!(event, winit::event::WindowEvent::Resized(_) | winit::event::WindowEvent::ScaleFactorChanged { .. }) {
            let _ = self.state.on_window_event(window, event);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, window: &Window, device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::TextureView, size: [u32; 2], theme: &Theme, s: &Status, palette: Option<&Palette>) {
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
    }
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
