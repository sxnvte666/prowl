//! UI chrome drawn with egui (decision 0001). In M1: the status line. Prowl owns the event loop;
//! egui is called once per frame and draws over the text view with colors from the theme.

use std::sync::Arc;

use egui::{Align2, Color32, FontId, Pos2, Rect, epaint::ClippedPrimitive};
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use prowl_core::theme::{Rgb, Theme, rgb_bytes};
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
    pub name: &'a str,
    pub dirty: bool,
    pub message: &'a str,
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
    pub fn draw(&mut self, window: &Window, device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::TextureView, size: [u32; 2], theme: &Theme, s: &Status) {
        let raw = self.state.take_egui_input(window);
        let out = self.ctx.run_ui(raw, |ui| {
            let screen = ui.ctx().content_rect();
            let bar = Rect::from_min_max(Pos2::new(screen.left(), screen.bottom() - theme.statusline_height), screen.max);
            let font = FontId::proportional(theme.ui_font_size);
            let p = ui.painter();
            p.rect_filled(bar, 0.0, color(theme.statusline_bg));
            let y = bar.center().y;
            let left = p.text(Pos2::new(bar.left() + theme.padding, y), Align2::LEFT_CENTER, s.name, font.clone(), color(theme.statusline_text));
            let mut x = left.right() + theme.padding;
            if s.dirty {
                x = p.text(Pos2::new(x, y), Align2::LEFT_CENTER, "[+]", font.clone(), color(theme.statusline_accent)).right() + theme.padding;
            }
            p.text(Pos2::new(x, y), Align2::LEFT_CENTER, s.message, font.clone(), color(theme.statusline_accent));
            p.text(Pos2::new(bar.right() - theme.padding, y), Align2::RIGHT_CENTER, s.position, font, color(theme.statusline_text));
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
