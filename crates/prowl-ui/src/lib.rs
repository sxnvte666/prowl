//! UI chrome. In M0: the egui half of the toolkit spike (spec 2.1), the same text view as
//! prowl-render's, drawn with egui's painter and fed by egui's input.

use std::sync::Arc;

use egui::{Align2, Color32, Event, FontId, Key, Pos2, Rect, Vec2, epaint::ClippedPrimitive};
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use prowl_core::{spike::{Move, SpikeView}, theme::{Rgb, Theme, linear, rgb_bytes}};
use winit::window::Window;

pub use egui_winit::winit;

pub struct EguiView {
    ctx: egui::Context,
    pub state: egui_winit::State,
    renderer: Renderer,
    lines: Vec<String>,
    jobs: Vec<ClippedPrimitive>,
}

fn color(c: Rgb) -> Color32 {
    let [r, g, b] = rgb_bytes(c);
    Color32::from_rgb(r, g, b)
}

/// Throwaway spike keys, read from egui's event list. Not commands (those arrive in M2).
fn spike_move(key: Key) -> Option<Move> {
    Some(match key {
        Key::ArrowUp | Key::K => Move::Up,
        Key::ArrowDown | Key::J => Move::Down,
        Key::ArrowLeft | Key::H => Move::Left,
        Key::ArrowRight | Key::L => Move::Right,
        Key::PageUp => Move::PageUp,
        Key::PageDown => Move::PageDown,
        _ => return None,
    })
}

impl EguiView {
    pub fn new(window: &Arc<Window>, device: &wgpu::Device, format: wgpu::TextureFormat, text: &str) -> Self {
        let ctx = egui::Context::default();
        let state = egui_winit::State::new(ctx.clone(), egui::ViewportId::ROOT, window, Some(window.scale_factor() as f32), None, None);
        let renderer = Renderer::new(device, format, RendererOptions::default());
        Self { ctx, state, renderer, lines: text.lines().map(String::from).collect(), jobs: Vec::new() }
    }

    /// Runs one egui pass, applies its key events to `view`, draws and submits.
    /// Returns true while animations still move.
    pub fn frame(&mut self, window: &Window, device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::TextureView, size: [u32; 2], view: &mut SpikeView, theme: &Theme, dt: f32) -> bool {
        let raw = self.state.take_egui_input(window);
        let mut animating = false;
        let lines = &self.lines;
        let out = self.ctx.run_ui(raw, |ui| {
            let font = FontId::monospace(theme.font_size);
            let cell_w = ui.ctx().fonts_mut(|f| f.glyph_width(&font, 'M'));
            let row_h = ui.ctx().fonts_mut(|f| f.row_height(&font));
            let screen = ui.ctx().content_rect();
            let pad = theme.padding;
            let lh = theme.line_height;
            view.visible_rows = ((screen.height() - pad) / lh).max(1.0) as usize;
            ui.input(|i| {
                for e in &i.events {
                    if let Event::Key { key, pressed: true, .. } = e
                        && let Some(m) = spike_move(*key)
                    {
                        view.apply(m);
                    }
                }
            });
            animating = view.tick(dt, theme);

            let p = ui.painter();
            let scroll_px = view.scroll.value * lh;
            let row_y = |r: f32| screen.top() + pad + r * lh - scroll_px;
            p.rect_filled(Rect::from_min_size(Pos2::new(screen.left(), row_y(view.row as f32)), Vec2::new(screen.width(), lh)), theme.radius, color(theme.cursorline));
            let cursor = Pos2::new(screen.left() + pad + view.cursor_x.value * cell_w, row_y(view.cursor_y.value));
            p.rect_filled(Rect::from_min_size(cursor, Vec2::new(cell_w, lh)), theme.radius, color(theme.cursor));
            let first = view.scroll.value as usize;
            for (i, line) in lines.iter().enumerate().skip(first).take(view.visible_rows + 2) {
                let pos = Pos2::new(screen.left() + pad, row_y(i as f32) + (lh - row_h) / 2.0);
                p.text(pos, Align2::LEFT_TOP, line, font.clone(), color(theme.text));
            }
        });
        self.state.handle_platform_output(window, out.platform_output);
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
            let bg = linear(theme.bg);
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui text view"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color { r: bg[0] as f64, g: bg[1] as f64, b: bg[2] as f64, a: 1.0 }),
                            store: wgpu::StoreOp::Store,
                        },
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
